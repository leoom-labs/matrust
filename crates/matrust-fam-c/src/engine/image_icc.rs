//! Clean-room ICC v2/v4 I/O. Behaviour: public MathWorks function pages;
//! binary layouts: ICC.1:2010 (big endian), MD5: RFC 1321.
//! No colour conversion is performed. All sizes are checked before allocation.
use super::image_basic as basic;
use super::image_color::{arity, bounded};
use super::{Engine, Execution, Value};
use crate::{
    Array, CellArray, LogicalMatrix, Matrix, NumericClass, Result, StructArray, TypedArray,
};
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_TAGS: usize = 1024;
const MAX_FILES: usize = 4096;

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "iccread" | "iccwrite" | "isicc" | "iccfind" | "iccroot"
    )
}
pub fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    _: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > if name == "iccfind" { 2 } else { 1 } {
        return Err(format!("{name}: too many output arguments"));
    }
    let mut result = match name {
        "iccroot" => {
            arity(name, args, 0, 0)?;
            vec![Value::Text(
                root()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            )]
        }
        "iccread" => {
            arity(name, args, 1, 1)?;
            let filename = input_text(e, &args[0])?;
            let mut path = e.file_path(&filename, "")?;
            if !path.is_file() && Path::new(&filename).components().count() == 1 {
                for dir in e.spath_list().iter().cloned().chain(root()) {
                    let candidate = dir.join(&filename);
                    if candidate.is_file() {
                        path = candidate;
                        break;
                    }
                }
            }
            vec![Value::Container(read_profile(e, &path)?)]
        }
        "iccwrite" => {
            arity(name, args, 2, 2)?;
            let p = args[0].clone().array(&e.cancel)?;
            let bytes = encode_profile(e, &p)?;
            let path = e.file_path(&input_text(e, &args[1])?, "")?;
            let profile = parse_profile(e, &bytes, &path.to_string_lossy())?;
            crate::files::atomic_write_with_cancel(&path, &bytes, &e.cancel)
                .map_err(|err| format!("iccwrite: {err}"))?;
            vec![Value::Container(profile)]
        }
        "isicc" => {
            arity(name, args, 1, 1)?;
            let p = args[0].clone().array(&e.cancel)?;
            let valid = encode_profile(e, &p).is_ok();
            // Do not swallow cancellation as a false result.
            e.check_cancel()?;
            vec![Value::Logical(LogicalMatrix::scalar(valid))]
        }
        "iccfind" => {
            arity(name, args, 1, 2)?;
            let dir = e.file_path(&input_text(e, &args[0])?, "")?;
            let pattern = if args.len() == 2 {
                input_text(e, &args[1])?.to_lowercase()
            } else {
                String::new()
            };
            let mut files = Vec::new();
            for item in std::fs::read_dir(dir).map_err(|err| format!("iccfind: {err}"))? {
                e.check_cancel()?;
                let item = item.map_err(|err| format!("iccfind: {err}"))?;
                if files.len() >= MAX_FILES {
                    return Err("iccfind: directory exceeds 4096 profiles".into());
                }
                let p = item.path();
                if p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("icc") || s.eq_ignore_ascii_case("icm"))
                    && p.is_file()
                {
                    files.push(p);
                }
            }
            files.sort();
            let mut profiles = Vec::new();
            let mut descriptions = Vec::new();
            let mut total = 0usize;
            for path in files {
                e.check_cancel()?;
                let profile = match read_profile(e, &path) {
                    Ok(p) => p,
                    Err(_) => {
                        e.check_cancel()?;
                        continue;
                    }
                };
                let description = get(&profile, "Description")
                    .and_then(|d| get(d, "String"))
                    .ok()
                    .and_then(|v| array_text(e, v))
                    .unwrap_or_default();
                if description.to_lowercase().contains(&pattern) {
                    total = total.saturating_add(profile.retained_bytes());
                    if total > super::limits::memory_bytes(&e.limits) / 4 {
                        return Err("iccfind: output exceeds memory limit".into());
                    }
                    descriptions.push(text(e, &description)?);
                    profiles.push(profile);
                }
            }
            vec![
                Value::Container(cell(e, profiles.len(), 1, profiles)?),
                Value::Container(cell(e, descriptions.len(), 1, descriptions)?),
            ]
        }
        _ => unreachable!(),
    };
    e.check_cancel()?;
    result.truncate(count.max(1));
    Ok(result)
}
fn root() -> Option<PathBuf> {
    let path = if cfg!(target_os = "windows") {
        PathBuf::from(std::env::var_os("SystemRoot")?)
            .join("System32")
            .join("spool")
            .join("drivers")
            .join("color")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/ColorSync/Profiles")
    } else {
        PathBuf::from("/usr/share/color/icc")
    };
    path.is_dir().then_some(path)
}
fn input_text(e: &Engine, v: &Value) -> Result<String> {
    basic::text(e, v).ok_or_else(|| "ICC: expected a character vector or string scalar".into())
}
fn array_text(e: &Engine, v: &Array) -> Option<String> {
    basic::text(e, &Value::Container(v.clone()))
}
fn text(e: &Engine, s: &str) -> Result<Array> {
    Value::Text(s.into()).array(&e.cancel)
}
fn num(x: f64) -> Array {
    Array::Numeric(Matrix::scalar(x))
}
fn matrix(rows: usize, cols: usize, data: Vec<f64>) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_vec(rows, cols, data)?))
}
fn row(v: Vec<f64>) -> Result<Array> {
    matrix(1, v.len(), v)
}
fn typed(
    class: NumericClass,
    rows: usize,
    cols: usize,
    v: impl Iterator<Item = f64>,
) -> Result<Array> {
    Ok(Array::Typed(TypedArray::from_reals(class, rows, cols, v)?))
}
fn raw(bytes: &[u8]) -> Result<Array> {
    typed(
        NumericClass::Uint8,
        1,
        bytes.len(),
        bytes.iter().map(|&x| x as f64),
    )
}
fn structure(e: &Engine, fields: Vec<(&str, Array)>) -> Result<Array> {
    let (names, slots): (Vec<_>, Vec<_>) = fields
        .into_iter()
        .map(|(n, v)| (n.to_owned(), Arc::new(v)))
        .unzip();
    Ok(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?))
}
fn cell(e: &Engine, rows: usize, cols: usize, values: Vec<Array>) -> Result<Array> {
    Ok(Array::Cell(CellArray::from_shared(
        rows,
        cols,
        values.into_iter().map(Arc::new).collect(),
        &e.cancel,
    )?))
}
fn get<'a>(a: &'a Array, name: &str) -> Result<&'a Array> {
    let Array::Struct(s) = a else {
        return Err("ICC: expected scalar profile/tag structure".into());
    };
    if s.len() != 1 {
        return Err("ICC: expected scalar structure".into());
    }
    Ok(s.get(
        s.field_index(name)
            .ok_or_else(|| format!("ICC: missing field {name}"))?,
        0,
    )?
    .as_ref())
}
fn numbers(a: &Array) -> Result<Vec<f64>> {
    basic::numbers(&Value::Container(a.clone()))
        .ok_or_else(|| "ICC: expected real numeric data".into())
}
fn scalar(a: &Array) -> Result<f64> {
    let v = numbers(a)?;
    if v.len() != 1 || !v[0].is_finite() {
        return Err("ICC: expected finite scalar".into());
    }
    Ok(v[0])
}
fn integer(x: f64, max: u32) -> Result<u32> {
    if !x.is_finite() || x < 0. || x > max as f64 || x.fract() != 0. {
        return Err("ICC: integer out of range".into());
    }
    Ok(x as u32)
}
fn bytes_from(a: &Array) -> Result<Vec<u8>> {
    numbers(a)?
        .into_iter()
        .map(|x| Ok(integer(x, 255)? as u8))
        .collect()
}
fn check_size(e: &Engine, size: usize) -> Result<()> {
    if size > MAX_BYTES {
        return Err("ICC: profile/workspace exceeds 16 MiB limit".into());
    }
    bounded(e, "ICC", size, 8)
}
fn slice(b: &[u8], at: usize, n: usize) -> Result<&[u8]> {
    b.get(at..at.checked_add(n).ok_or("ICC: size overflow")?)
        .ok_or_else(|| "ICC: truncated data or invalid offset".into())
}
fn u16be(b: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(slice(b, at, 2)?.try_into().unwrap()))
}
fn u32be(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(slice(b, at, 4)?.try_into().unwrap()))
}
fn fixed(b: &[u8], at: usize) -> Result<f64> {
    Ok((u32be(b, at)? as i32) as f64 / 65536.)
}
fn signature(b: &[u8], at: usize) -> Result<String> {
    Ok(slice(b, at, 4)?
        .iter()
        .map(|&c| char::from(c))
        .collect::<String>()
        .trim_end_matches([' ', '\0'])
        .into())
}
fn put32(b: &mut [u8], at: usize, x: u32) {
    b[at..at + 4].copy_from_slice(&x.to_be_bytes());
}
fn put16(b: &mut [u8], at: usize, x: u16) {
    b[at..at + 2].copy_from_slice(&x.to_be_bytes());
}
fn put_fixed(b: &mut [u8], at: usize, x: f64) -> Result<()> {
    let x = (x * 65536.).round();
    if !x.is_finite() || x < i32::MIN as f64 || x > i32::MAX as f64 {
        return Err("ICC: s15Fixed16 out of range".into());
    }
    put32(b, at, x as i32 as u32);
    Ok(())
}
fn put_sig(b: &mut [u8], at: usize, s: &str) -> Result<()> {
    if s.len() > 4 || !s.is_ascii() {
        return Err("ICC: signature must be at most four ASCII bytes".into());
    }
    b[at..at + 4].fill(b' ');
    if s.is_empty() {
        b[at..at + 4].fill(0);
    } else {
        b[at..at + s.len()].copy_from_slice(s.as_bytes());
    }
    Ok(())
}
fn aligned(n: usize) -> usize {
    (n + 3) & !3
}
pub(super) fn read_profile(e: &Engine, path: &Path) -> Result<Array> {
    let mut f = File::open(path).map_err(|err| format!("iccread: {err}"))?;
    let size = usize::try_from(f.metadata().map_err(|err| err.to_string())?.len())
        .map_err(|_| "ICC: file too large")?;
    check_size(e, size)?;
    let mut bytes = Vec::with_capacity(size);
    let mut buf = [0u8; 65536];
    loop {
        e.check_cancel()?;
        let n = f.read(&mut buf).map_err(|err| format!("iccread: {err}"))?;
        if n == 0 {
            break;
        }
        check_size(e, bytes.len().saturating_add(n))?;
        bytes.extend_from_slice(&buf[..n]);
    }
    let profile = if bytes.starts_with(b"II") || bytes.starts_with(b"MM") {
        tiff_profile(&bytes)?
    } else {
        &bytes
    };
    parse_profile(e, profile, &path.to_string_lossy())
}
// TIFF 6.0 ICCProfile tag 34675 (UNDEFINED). BigTIFF is explicitly rejected.
fn tiff_profile(bytes: &[u8]) -> Result<&[u8]> {
    let little = bytes.starts_with(b"II");
    let r16 = |at| -> Result<u16> {
        let b = slice(bytes, at, 2)?.try_into().unwrap();
        Ok(if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let r32 = |at| -> Result<u32> {
        let b = slice(bytes, at, 4)?.try_into().unwrap();
        Ok(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    if r16(2)? != 42 {
        return Err("iccread: unsupported TIFF format (expected TIFF 6.0)".into());
    }
    let mut offset = r32(4)? as usize;
    let mut seen = HashSet::new();
    while offset != 0 {
        if seen.len() >= 1024 || !seen.insert(offset) {
            return Err("iccread: cyclic/oversized TIFF directory chain".into());
        }
        let n = r16(offset)? as usize;
        slice(bytes, offset + 2, n * 12 + 4)?;
        for i in 0..n {
            let at = offset + 2 + i * 12;
            if r16(at)? == 34675 {
                if r16(at + 2)? != 7 {
                    return Err("iccread: invalid TIFF ICCProfile tag type".into());
                }
                return slice(bytes, r32(at + 8)? as usize, r32(at + 4)? as usize);
            }
        }
        offset = r32(offset + 2 + n * 12)? as usize;
    }
    Err("iccread: TIFF contains no ICC profile".into())
}
fn parse_header(e: &Engine, b: &[u8]) -> Result<Array> {
    slice(b, 0, 128)?;
    if slice(b, 36, 4)? != b"acsp" || !matches!(b[8], 2 | 4) {
        return Err("ICC: invalid signature or unsupported profile version".into());
    }
    structure(
        e,
        vec![
            ("ProfileSize", num(u32be(b, 0)? as f64)),
            ("CMMType", text(e, &signature(b, 4)?)?),
            (
                "Version",
                num(b[8] as f64 + (b[9] >> 4) as f64 / 10. + (b[9] & 15) as f64 / 100.),
            ),
            ("DeviceClass", text(e, &signature(b, 12)?)?),
            ("ColorSpace", text(e, &signature(b, 16)?)?),
            ("ConnectionSpace", text(e, &signature(b, 20)?)?),
            (
                "CreationDate",
                row((0..6)
                    .map(|k| u16be(b, 24 + k * 2).map(|x| x as f64))
                    .collect::<Result<_>>()?)?,
            ),
            ("Signature", text(e, "acsp")?),
            ("PrimaryPlatform", text(e, &signature(b, 40)?)?),
            ("Flags", num(u32be(b, 44)? as f64)),
            ("DeviceManufacturer", text(e, &signature(b, 48)?)?),
            ("DeviceModel", text(e, &signature(b, 52)?)?),
            ("DeviceAttributes", raw(slice(b, 56, 8)?)?),
            ("RenderingIntent", num(u32be(b, 64)? as f64)),
            (
                "Illuminant",
                row((0..3)
                    .map(|k| fixed(b, 68 + k * 4))
                    .collect::<Result<_>>()?)?,
            ),
            ("Creator", text(e, &signature(b, 80)?)?),
            ("ProfileID", raw(slice(b, 84, 16)?)?),
            ("Reserved", raw(slice(b, 100, 28)?)?),
        ],
    )
}
// Public tag mappings. Unlisted signatures remain exact bytes in PrivateTags.
fn tag_field(sig: &str) -> Option<&'static str> {
    Some(match sig {
        "desc" => "Description",
        "cprt" => "Copyright",
        "wtpt" => "MediaWhitePoint",
        "bkpt" => "MediaBlackPoint",
        "dmnd" => "DeviceMfgDesc",
        "dmdd" => "DeviceModelDesc",
        "vued" => "ViewingCondDesc",
        "view" => "ViewingConditions",
        "lumi" => "Luminance",
        "meas" => "Measurement",
        "tech" => "Technology",
        "chad" => "ChromaticAdaptation",
        "rXYZ" => "RedColorant",
        "gXYZ" => "GreenColorant",
        "bXYZ" => "BlueColorant",
        "rTRC" => "RedTRC",
        "gTRC" => "GreenTRC",
        "bTRC" => "BlueTRC",
        "kTRC" => "GrayTRC",
        "A2B0" => "AToB0",
        "A2B1" => "AToB1",
        "A2B2" => "AToB2",
        "A2B3" => "AToB3",
        "B2A0" => "BToA0",
        "B2A1" => "BToA1",
        "B2A2" => "BToA2",
        "B2A3" => "BToA3",
        "pre0" => "Preview0",
        "pre1" => "Preview1",
        "pre2" => "Preview2",
        "gamt" => "Gamut",
        "pseq" => "ProfileSequence",
        "ncl2" => "NamedColor2",
        "clrt" => "ColorantTable",
        "clot" => "ColorantTableOut",
        _ => return None,
    })
}
fn mat_field(sig: &str) -> bool {
    matches!(sig, "rXYZ" | "gXYZ" | "bXYZ" | "rTRC" | "gTRC" | "bTRC")
}
fn parse_profile(e: &Engine, b: &[u8], filename: &str) -> Result<Array> {
    check_size(e, b.len())?;
    let header = parse_header(e, b)?;
    let size = u32be(b, 0)? as usize;
    if size < 132 {
        return Err("ICC: invalid profile size".into());
    }
    let b = slice(b, 0, size)?;
    let n = u32be(b, 128)? as usize;
    if n > MAX_TAGS {
        return Err("ICC: too many tags".into());
    }
    let end = 132 + n * 12;
    slice(b, 132, n * 12)?;
    let mut fields = vec![("Header", header)];
    let mut mat = Vec::new();
    let mut private_names = Vec::new();
    let mut private_values = Vec::new();
    let mut names = Vec::new();
    let mut offsets = Vec::new();
    let mut sizes = Vec::new();
    let mut seen = HashSet::new();
    let mut ranges = Vec::new();
    let mut decoded = 0usize;
    for i in 0..n {
        e.check_cancel()?;
        let at = 132 + i * 12;
        let sig: String = slice(b, at, 4)?.iter().map(|&c| char::from(c)).collect();
        let offset = u32be(b, at + 4)? as usize;
        let length = u32be(b, at + 8)? as usize;
        if sig.len() != 4
            || !sig.is_ascii()
            || !seen.insert(sig.clone())
            || offset < end
            || !offset.is_multiple_of(4)
            || length < 8
        {
            return Err("ICC: invalid or duplicate tag table entry".into());
        }
        for &(o, l) in &ranges {
            if offset < o + l && o < offset + length && (offset, length) != (o, l) {
                return Err("ICC: overlapping tag data".into());
            }
        }
        ranges.push((offset, length));
        decoded = decoded.saturating_add(length);
        check_size(e, decoded)?; // aliases must not amplify decoded storage without bound
        let data = slice(b, offset, length)?;
        names.push(text(e, &sig)?);
        offsets.push(num(offset as f64));
        sizes.push(num(length as f64));
        if let Some(field) = tag_field(&sig) {
            charge_decoded_text(e, data, &mut decoded)?;
            let value = decode_tag(e, data, field)?;
            if field == "Copyright" && matches!(value, Array::Struct(_)) {
                fields.push(("Copyright", get(&value, "String")?.clone()));
                fields.push(("CopyrightLocalized", value));
                continue;
            }
            if mat_field(&sig) {
                mat.push((field, value));
            } else {
                fields.push((field, value));
            }
        } else {
            private_names.push(text(e, &sig)?);
            private_values.push(raw(data)?);
        }
    }
    names.extend(offsets);
    names.extend(sizes);
    fields.push(("TagTable", cell(e, n, 3, names)?));
    if !mat.is_empty() {
        fields.push(("MatTRC", structure(e, mat)?));
    }
    let pn = private_names.len();
    private_names.extend(private_values);
    fields.push(("PrivateTags", cell(e, pn, 2, private_names)?));
    fields.push(("Filename", text(e, filename)?));
    structure(e, fields)
}
// Account for every materialized string, including aliases and the preferred copy.
fn charge_decoded_text(e: &Engine, b: &[u8], decoded: &mut usize) -> Result<()> {
    let mut charge = |n: usize| -> Result<()> {
        *decoded = decoded.checked_add(n).ok_or("ICC: text overflow")?;
        check_size(e, *decoded)
    };
    match slice(b, 0, 4)? {
        b"mluc" => {
            let n = u32be(b, 8)? as usize;
            if n == 0 || n > 1024 || u32be(b, 12)? != 12 {
                return Err("ICC: invalid multi-localized text records".into());
            }
            slice(b, 16, n * 12)?;
            let mut largest = 0;
            for i in 0..n {
                let at = 16 + i * 12;
                let len = u32be(b, at + 4)? as usize;
                let off = u32be(b, at + 8)? as usize;
                if !len.is_multiple_of(2) || off < 16 + n * 12 {
                    return Err("ICC: invalid localized string".into());
                }
                slice(b, off, len)?;
                // Character arrays store UTF-16 units; temporary UTF-8 can take 3 bytes per unit.
                let bytes = len.checked_mul(3).ok_or("ICC: text overflow")?;
                charge(bytes)?;
                largest = largest.max(bytes);
            }
            charge(largest)?;
        }
        b"desc" => {
            let n = u32be(b, 8)? as usize;
            slice(b, 12, n)?;
            charge(n.checked_mul(3).ok_or("ICC: text overflow")?)?;
        }
        b"text" => charge(
            b.len()
                .saturating_sub(8)
                .checked_mul(3)
                .ok_or("ICC: text overflow")?,
        )?,
        _ => {}
    }
    Ok(())
}
fn latin1(b: &[u8]) -> String {
    b.iter()
        .take_while(|&&c| c != 0)
        .map(|&c| char::from(c))
        .collect()
}
fn decode_tag(e: &Engine, b: &[u8], field: &str) -> Result<Array> {
    match slice(b, 0, 4)? {
        b"XYZ " => {
            if !(b.len() - 8).is_multiple_of(12) {
                return Err("ICC: invalid XYZ tag size".into());
            }
            let n = (b.len() - 8) / 12;
            matrix(
                n,
                3,
                (0..3)
                    .flat_map(|k| (0..n).map(move |j| fixed(b, 8 + j * 12 + k * 4)))
                    .collect::<Result<_>>()?,
            )
        }
        b"curv" | b"para" => Ok(decode_curve(e, b)?.0),
        b"text" => text(e, &latin1(slice(b, 8, b.len() - 8)?)),
        b"desc" => {
            let n = u32be(b, 8)? as usize;
            if n == 0 {
                return Err("ICC: empty textDescription count".into());
            }
            let s = latin1(slice(b, 12, n)?);
            let optional = slice(
                b,
                12 + n,
                b.len()
                    .checked_sub(12 + n)
                    .ok_or("ICC: truncated description")?,
            )?;
            // Unicode language/count plus ScriptCode fields (v2 textDescriptionType).
            let un = u32be(optional, 4)? as usize;
            slice(
                optional,
                8,
                un.checked_mul(2).ok_or("ICC: text overflow")? + 70,
            )?;
            structure(
                e,
                vec![("String", text(e, &s)?), ("Optional", raw(optional)?)],
            )
        }
        b"mluc" => {
            let n = u32be(b, 8)? as usize;
            if n == 0 || n > 1024 || u32be(b, 12)? != 12 {
                return Err("ICC: invalid multi-localized text records".into());
            }
            slice(b, 16, n * 12)?;
            let mut languages = Vec::new();
            let mut countries = Vec::new();
            let mut strings = Vec::new();
            let mut preferred = None;
            for i in 0..n {
                e.check_cancel()?;
                let at = 16 + i * 12;
                let language = String::from_utf8(slice(b, at, 2)?.to_vec())
                    .map_err(|_| "ICC: invalid language")?;
                let country = String::from_utf8(slice(b, at + 2, 2)?.to_vec())
                    .map_err(|_| "ICC: invalid country")?;
                let len = u32be(b, at + 4)? as usize;
                let off = u32be(b, at + 8)? as usize;
                if !len.is_multiple_of(2) || off < 16 + n * 12 {
                    return Err("ICC: invalid localized string".into());
                }
                let units = slice(b, off, len)?
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_be_bytes(*c))
                    .collect::<Vec<_>>();
                let s = String::from_utf16(&units).map_err(|_| "ICC: invalid UTF-16 text")?;
                if preferred.is_none() || language == "en" && country == "US" {
                    preferred = Some(s.clone());
                }
                languages.push(text(e, &language)?);
                countries.push(text(e, &country)?);
                strings.push(text(e, &s)?);
            }
            structure(
                e,
                vec![
                    ("String", text(e, &preferred.unwrap_or_default())?),
                    ("Type", text(e, "mluc")?),
                    ("Languages", cell(e, n, 1, languages)?),
                    ("Countries", cell(e, n, 1, countries)?),
                    ("Strings", cell(e, n, 1, strings)?),
                ],
            )
        }
        b"mft1" | b"mft2" => decode_lut(e, b),
        b"mAB " | b"mBA " => decode_multi(e, b),
        b"sf32" => {
            if !(b.len() - 8).is_multiple_of(4) {
                return Err("ICC: invalid fixed array size".into());
            }
            let data = (0..(b.len() - 8) / 4)
                .map(|k| fixed(b, 8 + k * 4))
                .collect::<Result<Vec<_>>>()?;
            if field == "ChromaticAdaptation" && data.len() == 9 {
                matrix(3, 3, (0..9).map(|k| data[(k % 3) * 3 + k / 3]).collect())
            } else {
                row(data)
            }
        }
        b"view" => structure(
            e,
            vec![
                (
                    "Illuminant",
                    row((0..3).map(|k| fixed(b, 8 + k * 4)).collect::<Result<_>>()?)?,
                ),
                (
                    "Surround",
                    row((0..3)
                        .map(|k| fixed(b, 20 + k * 4))
                        .collect::<Result<_>>()?)?,
                ),
                ("IlluminantType", num(u32be(b, 32)? as f64)),
            ],
        ),
        b"meas" => structure(
            e,
            vec![
                ("Observer", num(u32be(b, 8)? as f64)),
                (
                    "Backing",
                    row((0..3)
                        .map(|k| fixed(b, 12 + k * 4))
                        .collect::<Result<_>>()?)?,
                ),
                ("Geometry", num(u32be(b, 24)? as f64)),
                ("Flare", num(u32be(b, 28)? as f64 / 65536.)),
                ("IlluminantType", num(u32be(b, 32)? as f64)),
            ],
        ),
        _ => raw(b),
    }
}
fn decode_curve(e: &Engine, b: &[u8]) -> Result<(Array, usize)> {
    match slice(b, 0, 4)? {
        b"curv" => {
            let n = u32be(b, 8)? as usize;
            let len = 12 + n.checked_mul(2).ok_or("ICC: curve overflow")?;
            slice(b, 0, len)?;
            check_size(e, len)?;
            let value = if n == 1 {
                num(u16be(b, 12)? as f64 / 256.)
            } else {
                typed(
                    NumericClass::Uint16,
                    n,
                    1,
                    (0..n).map(|k| u16be(b, 12 + k * 2).unwrap() as f64),
                )?
            };
            Ok((value, len))
        }
        b"para" => {
            let f = u16be(b, 8)? as usize;
            let n = *([1, 3, 4, 5, 7]
                .get(f)
                .ok_or("ICC: unsupported parametric curve function")?);
            let len = 12 + n * 4;
            let value = structure(
                e,
                vec![
                    ("Type", text(e, "para")?),
                    ("FunctionType", num(f as f64)),
                    (
                        "Parameters",
                        row((0..n)
                            .map(|k| fixed(b, 12 + k * 4))
                            .collect::<Result<_>>()?)?,
                    ),
                ],
            )?;
            Ok((value, len))
        }
        _ => Err("ICC: expected curv or para curve".into()),
    }
}
fn channels(b: &[u8]) -> Result<(usize, usize)> {
    let h = slice(b, 8, 4)?;
    let (i, o) = (h[0] as usize, h[1] as usize);
    if i == 0 || o == 0 || i > 15 || o > 15 {
        return Err("ICC: LUT channels must be in 1..15".into());
    }
    Ok((i, o))
}
fn nodes(grid: &[usize]) -> Result<usize> {
    grid.iter().try_fold(1usize, |n, &g| {
        if (2..=255).contains(&g) {
            n.checked_mul(g)
                .filter(|&n| n <= MAX_BYTES)
                .ok_or_else(|| "ICC: CLUT size exceeds limit".into())
        } else {
            Err("ICC: CLUT grid must be in 2..255".into())
        }
    })
}
fn decode_samples(
    b: &[u8],
    at: usize,
    rows: usize,
    cols: usize,
    precision: usize,
    interleaved: bool,
) -> Result<Array> {
    let n = rows.checked_mul(cols).ok_or("ICC: LUT overflow")?;
    slice(b, at, n.checked_mul(precision).ok_or("ICC: LUT overflow")?)?;
    typed(
        if precision == 1 {
            NumericClass::Uint8
        } else {
            NumericClass::Uint16
        },
        rows,
        cols,
        (0..n).map(|k| {
            let j = if interleaved {
                (k % rows) * cols + k / rows
            } else {
                k
            };
            if precision == 1 {
                b[at + j] as f64
            } else {
                u16be(b, at + j * 2).unwrap() as f64
            }
        }),
    )
}
fn decode_lut(e: &Engine, b: &[u8]) -> Result<Array> {
    let (i, o) = channels(b)?;
    let g = b[10] as usize;
    let n = nodes(&vec![g; i])?;
    let p = if &b[..4] == b"mft1" { 1 } else { 2 };
    let (ni, no, at) = if p == 1 {
        (256, 256, 48)
    } else {
        (u16be(b, 48)? as usize, u16be(b, 50)? as usize, 52)
    };
    if ni < 2 || no < 2 {
        return Err("ICC: LUT tables require at least two entries".into());
    }
    let size = at + (i * ni + n * o + o * no) * p;
    check_size(e, size)?;
    slice(b, 0, size)?;
    structure(
        e,
        vec![
            ("Type", text(e, if p == 1 { "mft1" } else { "mft2" })?),
            ("InputChannels", num(i as f64)),
            ("OutputChannels", num(o as f64)),
            ("GridPoints", num(g as f64)),
            (
                "Matrix",
                matrix(
                    3,
                    3,
                    (0..9)
                        .map(|k| fixed(b, 12 + ((k % 3) * 3 + k / 3) * 4))
                        .collect::<Result<_>>()?,
                )?,
            ),
            ("InputTable", decode_samples(b, at, ni, i, p, false)?),
            ("CLUT", decode_samples(b, at + i * ni * p, n, o, p, true)?),
            (
                "OutputTable",
                decode_samples(b, at + (i * ni + n * o) * p, no, o, p, false)?,
            ),
        ],
    )
}
fn validate_stages(ab: bool, i: usize, o: usize, present: [bool; 5]) -> Result<()> {
    if !present[0]
        || present[1] != present[2]
        || present[3] != present[4]
        || present[1] && (if ab { o } else { i }) != 3
        || !present[3] && i != o
    {
        return Err("ICC: invalid multi-stage LUT combination/channel count".into());
    }
    Ok(())
}
fn decode_multi(e: &Engine, b: &[u8]) -> Result<Array> {
    let (i, o) = channels(b)?;
    slice(b, 0, 32)?;
    let ab = &b[..4] == b"mAB ";
    let mut present = [false; 5];
    for (k, v) in present.iter_mut().enumerate() {
        *v = u32be(b, 12 + k * 4)? != 0;
    }
    validate_stages(ab, i, o, present)?;
    let mut f = vec![
        ("Type", text(e, if ab { "mAB" } else { "mBA" })?),
        ("InputChannels", num(i as f64)),
        ("OutputChannels", num(o as f64)),
    ];
    let mut used = Vec::new();
    for (index, name, count) in [
        (0, "BCurves", if ab { o } else { i }),
        (1, "Matrix", 0),
        (2, "MCurves", if ab { o } else { i }),
        (3, "CLUT", 0),
        (4, "ACurves", if ab { i } else { o }),
    ] {
        let offset = u32be(b, 12 + index * 4)? as usize;
        if offset == 0 {
            continue;
        }
        if offset < 32 || !offset.is_multiple_of(4) {
            return Err("ICC: invalid multi-stage LUT offset".into());
        }
        let mut end = offset;
        let v = if count > 0 {
            let mut values = Vec::new();
            for _ in 0..count {
                let (value, len) = decode_curve(
                    e,
                    slice(b, end, b.len().checked_sub(end).ok_or("ICC: curve offset")?)?,
                )?;
                end = aligned(end + len);
                values.push(value);
            }
            cell(e, count, 1, values)?
        } else if name == "Matrix" {
            end += 48;
            f.push((
                "MatrixOffsets",
                row((0..3)
                    .map(|k| fixed(b, offset + 36 + k * 4))
                    .collect::<Result<_>>()?)?,
            ));
            matrix(
                3,
                3,
                (0..9)
                    .map(|k| fixed(b, offset + ((k % 3) * 3 + k / 3) * 4))
                    .collect::<Result<_>>()?,
            )?
        } else {
            let grid = slice(b, offset, i)?
                .iter()
                .map(|&x| x as usize)
                .collect::<Vec<_>>();
            let n = nodes(&grid)?;
            let precision = slice(b, offset + 16, 4)?[0] as usize;
            if !matches!(precision, 1 | 2) {
                return Err("ICC: CLUT precision must be 1 or 2".into());
            }
            end = offset + 20 + n * o * precision;
            check_size(e, end)?;
            structure(
                e,
                vec![
                    ("GridPoints", row(grid.iter().map(|&g| g as f64).collect())?),
                    ("Precision", num(precision as f64)),
                    (
                        "Table",
                        decode_samples(b, offset + 20, n, o, precision, true)?,
                    ),
                ],
            )?
        };
        slice(b, offset, end.min(b.len()).saturating_sub(offset))?;
        if end > b.len() + 3 || used.iter().any(|&(s, t)| offset < t && s < end) {
            return Err("ICC: overlapping/truncated LUT stages".into());
        }
        used.push((offset, end));
        f.push((name, v));
    }
    if !f.iter().any(|(n, _)| *n == "BCurves") {
        return Err("ICC: multi-stage LUT requires B curves".into());
    }
    structure(e, f)
}
fn encode_header(e: &Engine, p: &Array) -> Result<Vec<u8>> {
    let h = get(p, "Header")?;
    let mut b = vec![0u8; 128];
    let version = scalar(get(h, "Version")?)?;
    if !version.is_finite() || !matches!(version as u32, 2 | 4) || !(2. ..5.).contains(&version) {
        return Err("ICC: unsupported Version".into());
    }
    b[8] = version as u8;
    let minor = ((version - version.floor()) * 100.).round() as u8;
    if minor / 10 > 9 || minor % 10 > 9 {
        return Err("ICC: invalid Version".into());
    }
    b[9] = ((minor / 10) << 4) | (minor % 10);
    for (name, at) in [
        ("CMMType", 4),
        ("DeviceClass", 12),
        ("ColorSpace", 16),
        ("ConnectionSpace", 20),
        ("PrimaryPlatform", 40),
        ("DeviceManufacturer", 48),
        ("DeviceModel", 52),
        ("Creator", 80),
    ] {
        let s = array_text(e, get(h, name)?).ok_or("ICC: header signature must be text")?;
        put_sig(&mut b, at, &s)?;
    }
    b[36..40].copy_from_slice(b"acsp");
    if array_text(e, get(h, "Signature")?).as_deref() != Some("acsp") {
        return Err("ICC: invalid header Signature".into());
    }
    for (name, at, max) in [("Flags", 44, u32::MAX), ("RenderingIntent", 64, 3)] {
        put32(&mut b, at, integer(scalar(get(h, name)?)?, max)?);
    }
    let dates = numbers(get(h, "CreationDate")?)?;
    if dates.len() != 6 {
        return Err("ICC: CreationDate must have six components".into());
    }
    for (i, &x) in dates.iter().enumerate() {
        put16(&mut b, 24 + i * 2, integer(x, 65535)? as u16);
    }
    if dates[0] < 1.
        || !(1. ..=12.).contains(&dates[1])
        || !(1. ..=31.).contains(&dates[2])
        || dates[3] > 23.
        || dates[4] > 59.
        || dates[5] > 59.
    {
        return Err("ICC: invalid CreationDate".into());
    }
    let white = numbers(get(h, "Illuminant")?)?;
    if white.len() != 3 {
        return Err("ICC: Illuminant must have three components".into());
    }
    for (i, &x) in white.iter().enumerate() {
        put_fixed(&mut b, 68 + i * 4, x)?;
    }
    for (name, at, n) in [("DeviceAttributes", 56, 8), ("Reserved", 100, 28)] {
        let bytes = bytes_from(get(h, name)?)?;
        if bytes.len() != n {
            return Err(format!("ICC: {name} must contain {n} bytes"));
        }
        b[at..at + n].copy_from_slice(&bytes);
    }
    Ok(b)
}
const PUBLIC_TAGS: &[&str] = &[
    "desc", "cprt", "wtpt", "bkpt", "dmnd", "dmdd", "vued", "view", "lumi", "meas", "tech", "chad",
    "rXYZ", "gXYZ", "bXYZ", "rTRC", "gTRC", "bTRC", "kTRC", "A2B0", "A2B1", "A2B2", "A2B3", "B2A0",
    "B2A1", "B2A2", "B2A3", "pre0", "pre1", "pre2", "gamt", "pseq", "ncl2", "clrt", "clot",
];
fn profile_tag<'a>(p: &'a Array, sig: &str) -> Result<&'a Array> {
    let field = tag_field(sig).ok_or("ICC: unknown public tag")?;
    get(if mat_field(sig) { get(p, "MatTRC")? } else { p }, field)
}
fn required_tags(header: &[u8], tags: &HashSet<String>) -> Result<()> {
    let has = |s: &str| tags.contains(s);
    let all = |v: &[&str]| v.iter().all(|s| has(s));
    let class = signature(header, 12)?;
    let color = signature(header, 16)?;
    let pcs = signature(header, 20)?;
    let colors = [
        "XYZ", "Lab", "Luv", "YCbr", "Yxy", "RGB", "GRAY", "HSV", "HLS", "CMYK", "CMY",
    ];
    let xclr = |s: &str| {
        s.len() == 4
            && &s[1..] == "CLR"
            && s.as_bytes()[0].is_ascii_hexdigit()
            && !matches!(s.as_bytes()[0], b'0' | b'1')
    };
    if !(colors.contains(&color.as_str()) || xclr(&color))
        || (class != "link" && !matches!(pcs.as_str(), "XYZ" | "Lab"))
    {
        return Err("ICC: invalid colour/connection space".into());
    }
    if class == "link" && !(colors.contains(&pcs.as_str()) || xclr(&pcs)) {
        return Err("ICC: invalid device-link output space".into());
    }
    if !all(&["desc", "cprt"]) || (class != "link" && !has("wtpt")) {
        return Err("ICC: missing required description, copyright or media white point".into());
    }
    let matrix =
        color == "RGB" && pcs == "XYZ" && all(&["rXYZ", "gXYZ", "bXYZ", "rTRC", "gTRC", "bTRC"]);
    let gray = color == "GRAY" && has("kTRC");
    let ok = match class.as_str() {
        "scnr" => matrix || gray || has("A2B0"),
        "mntr" => matrix || gray || all(&["A2B0", "B2A0"]),
        "prtr" => {
            gray || all(&["A2B0", "A2B1", "A2B2", "B2A0", "B2A1", "B2A2", "gamt"])
                && (!xclr(&color) || has("clrt"))
        }
        "spac" => all(&["A2B0", "B2A0"]),
        "abst" => has("A2B0") && matches!(color.as_str(), "XYZ" | "Lab"),
        "link" => {
            all(&["A2B0", "pseq"]) && (!xclr(&color) || has("clrt")) && (!xclr(&pcs) || has("clot"))
        }
        "nmcl" => has("ncl2"),
        _ => false,
    };
    if !ok {
        return Err("ICC: incomplete tags for DeviceClass/ColorSpace".into());
    }
    Ok(())
}
fn header_version(p: &Array) -> Result<f64> {
    scalar(get(get(p, "Header")?, "Version")?)
}
fn encode_profile(e: &Engine, p: &Array) -> Result<Vec<u8>> {
    check_size(e, p.retained_bytes())?;
    let header = encode_header(e, p)?;
    let mut signatures = Vec::new();
    if let Ok(table) = get(p, "TagTable") {
        let Array::Cell(table) = table else {
            return Err("ICC: TagTable must be an n-by-3 cell array".into());
        };
        if table.cols() != 3 || table.rows() > MAX_TAGS {
            return Err("ICC: invalid TagTable shape".into());
        }
        for i in 0..table.rows() {
            signatures.push(
                array_text(e, table.get_linear(i)?).ok_or("ICC: tag signature must be text")?,
            );
        }
    }
    for &sig in PUBLIC_TAGS {
        if profile_tag(p, sig).is_ok() && !signatures.iter().any(|s| s == sig) {
            signatures.push(sig.into());
        }
    }
    let mut private = Vec::new();
    if let Ok(v) = get(p, "PrivateTags") {
        let Array::Cell(c) = v else {
            return Err("ICC: PrivateTags must be an m-by-2 cell array".into());
        };
        if !c.is_empty() && c.cols() != 2 || c.rows() > MAX_TAGS {
            return Err("ICC: invalid PrivateTags shape".into());
        }
        for i in 0..c.rows() {
            let sig =
                array_text(e, c.get_linear(i)?).ok_or("ICC: private signature must be text")?;
            if tag_field(&sig).is_some() || private.iter().any(|(s, _)| s == &sig) {
                return Err("ICC: duplicate/public signature in PrivateTags".into());
            }
            private.push((sig.clone(), c.get_linear(i + c.rows())?.as_ref()));
            if !signatures.contains(&sig) {
                signatures.push(sig);
            }
        }
    }
    if signatures.len() > MAX_TAGS {
        return Err("ICC: too many tags".into());
    }
    let set: HashSet<_> = signatures.iter().cloned().collect();
    if set.len() != signatures.len() || signatures.iter().any(|s| s.len() != 4 || !s.is_ascii()) {
        return Err("ICC: duplicate or invalid signature".into());
    }
    required_tags(&header, &set)?;
    let mut b = header;
    b.resize(132 + signatures.len() * 12, 0);
    put32(&mut b, 128, signatures.len() as u32);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (i, sig) in signatures.iter().enumerate() {
        e.check_cancel()?;
        let data = if sig == "cprt"
            && (header_version(p)? >= 4. || get(p, "CopyrightLocalized").is_ok())
        {
            let copyright =
                array_text(e, get(p, "Copyright")?).ok_or("ICC: Copyright must be text")?;
            let empty = structure(e, vec![])?;
            encode_mluc(
                e,
                get(p, "CopyrightLocalized").unwrap_or(&empty),
                &copyright,
            )?
        } else if tag_field(sig).is_some() {
            encode_tag(e, profile_tag(p, sig)?, sig)?
        } else {
            bytes_from(
                private
                    .iter()
                    .find(|(s, _)| s == sig)
                    .ok_or_else(|| format!("ICC: missing private tag {sig}"))?
                    .1,
            )?
        };
        if data.len() < 8 {
            return Err("ICC: tag data must have an eight-byte type header".into());
        }
        // Deduplicate identical tag payloads (ICC allows exact aliases).
        let shared = ranges
            .iter()
            .copied()
            .find(|&(at, n)| n == data.len() && b[at..at + n] == data);
        let offset = if let Some((at, _)) = shared {
            at
        } else {
            let at = aligned(b.len());
            check_size(e, at.saturating_add(data.len()))?;
            b.resize(at, 0);
            b.extend_from_slice(&data);
            ranges.push((at, data.len()));
            at
        };
        let at = 132 + i * 12;
        b[at..at + 4].copy_from_slice(sig.as_bytes());
        put32(&mut b, at + 4, offset as u32);
        put32(&mut b, at + 8, data.len() as u32);
    }
    b.resize(aligned(b.len()), 0);
    let size = b.len() as u32;
    put32(&mut b, 0, size);
    let id = profile_md5(e, &b)?;
    b[84..100].copy_from_slice(&id);
    // Reparse before creating/truncating the destination; invalid payloads fail here.
    parse_profile(e, &b, "")?;
    Ok(b)
}
fn encode_curve(e: &Engine, a: &Array) -> Result<Vec<u8>> {
    if matches!(a, Array::Struct(_)) {
        let f = integer(scalar(get(a, "FunctionType")?)?, 4)? as usize;
        let params = numbers(get(a, "Parameters")?)?;
        if params.len() != [1, 3, 4, 5, 7][f] {
            return Err("ICC: wrong parameter count for parametric curve".into());
        }
        let mut b = vec![0; 12 + params.len() * 4];
        b[..4].copy_from_slice(b"para");
        put16(&mut b, 8, f as u16);
        for (i, &x) in params.iter().enumerate() {
            put_fixed(&mut b, 12 + i * 4, x)?;
        }
        return Ok(b);
    }
    let v = numbers(a)?;
    check_size(e, 12 + v.len() * 2)?;
    let gamma = v.len() == 1 && !matches!(a,Array::Typed(t) if t.class()==NumericClass::Uint16);
    let mut b = vec![0; 12 + v.len() * 2];
    b[..4].copy_from_slice(b"curv");
    put32(&mut b, 8, v.len() as u32);
    for (i, &x) in v.iter().enumerate() {
        put16(
            &mut b,
            12 + i * 2,
            integer(if gamma { (x * 256.).round() } else { x }, 65535)? as u16,
        );
    }
    Ok(b)
}
fn encode_tag(e: &Engine, a: &Array, sig: &str) -> Result<Vec<u8>> {
    if matches!(sig, "rTRC" | "gTRC" | "bTRC" | "kTRC") {
        return encode_curve(e, a);
    }
    if matches!(
        sig,
        "rXYZ" | "gXYZ" | "bXYZ" | "wtpt" | "bkpt" | "lumi" | "chad"
    ) {
        let v = numbers(a)?;
        if sig == "chad" && v.len() != 9
            || sig != "chad" && (v.is_empty() || !v.len().is_multiple_of(3))
        {
            return Err("ICC: invalid XYZ/matrix shape".into());
        }
        check_size(e, 8 + v.len() * 4)?;
        let mut b = vec![0; 8 + v.len() * 4];
        b[..4].copy_from_slice(if sig == "chad" { b"sf32" } else { b"XYZ " });
        let rows = if sig == "chad" { 3 } else { v.len() / 3 };
        for i in 0..v.len() {
            let j = if sig == "chad" {
                (i % 3) * 3 + i / 3
            } else {
                (i % 3) * rows + i / 3
            };
            put_fixed(&mut b, 8 + i * 4, v[j])?;
        }
        return Ok(b);
    }
    if matches!(sig, "desc" | "dmnd" | "dmdd" | "vued") {
        let s = array_text(e, get(a, "String")?).ok_or("ICC: Description.String must be text")?;
        if get(a, "Type")
            .ok()
            .and_then(|v| array_text(e, v))
            .as_deref()
            == Some("mluc")
        {
            return encode_mluc(e, a, &s);
        }
        if s.contains('\0') || s.chars().any(|c| c as u32 > 255) {
            return Err("ICC: v2 description must be Latin-1 without NUL".into());
        }
        let chars = s.chars().map(|c| c as u8).collect::<Vec<_>>();
        let mut b = vec![0; 12];
        b[..4].copy_from_slice(b"desc");
        put32(&mut b, 8, (chars.len() + 1) as u32);
        b.extend(chars);
        b.push(0);
        let opt = if let Ok(v) = get(a, "Optional") {
            bytes_from(v)?
        } else {
            vec![0; 78]
        };
        b.extend(opt);
        check_size(e, b.len())?;
        return Ok(b);
    }
    if sig == "cprt" {
        let s = array_text(e, a).ok_or("ICC: Copyright must be text")?;
        // v4 copyright uses multiLocalizedUnicodeType; v2 ASCII remains textType.
        let mut b = vec![0; 8];
        b[..4].copy_from_slice(b"text");
        if s.chars().any(|c| c as u32 > 255) || s.contains('\0') {
            return Err("ICC: textType requires Latin-1 without NUL".into());
        }
        b.extend(s.chars().map(|c| c as u8));
        b.push(0);
        return Ok(b);
    }
    if let Ok(v) = get(a, "Type") {
        match array_text(e, v).as_deref() {
            Some("mft1" | "mft2") => return encode_lut(e, a),
            Some("mAB" | "mBA") => return encode_multi(e, a),
            _ => {}
        }
    }
    if sig == "view" || sig == "meas" {
        let mut b = vec![0; 36];
        b[..4].copy_from_slice(if sig == "view" { b"view" } else { b"meas" });
        for (name, at) in if sig == "view" {
            vec![("Illuminant", 8), ("Surround", 20)]
        } else {
            vec![("Backing", 12)]
        } {
            let v = numbers(get(a, name)?)?;
            if v.len() != 3 {
                return Err("ICC: expected XYZ triplet".into());
            }
            for (k, x) in v.into_iter().enumerate() {
                put_fixed(&mut b, at + k * 4, x)?;
            }
        }
        put32(
            &mut b,
            32,
            integer(scalar(get(a, "IlluminantType")?)?, u32::MAX)?,
        );
        if sig == "meas" {
            put32(&mut b, 8, integer(scalar(get(a, "Observer")?)?, 2)?);
            put32(&mut b, 24, integer(scalar(get(a, "Geometry")?)?, 2)?);
            put32(
                &mut b,
                28,
                integer((scalar(get(a, "Flare")?)? * 65536.).round(), u32::MAX)?,
            );
        }
        return Ok(b);
    }
    bytes_from(a)
}
fn encode_mluc(e: &Engine, a: &Array, s: &str) -> Result<Vec<u8>> {
    let mut records = Vec::new();
    if let (Ok(Array::Cell(l)), Ok(Array::Cell(c)), Ok(Array::Cell(t))) =
        (get(a, "Languages"), get(a, "Countries"), get(a, "Strings"))
    {
        if l.is_empty() || l.len() != c.len() || l.len() != t.len() || l.len() > 1024 {
            return Err("ICC: invalid localized text cells".into());
        }
        let mut preferred = 0;
        for k in 0..l.len() {
            let language = array_text(e, l.get_linear(k)?).ok_or("ICC: language must be text")?;
            let country = array_text(e, c.get_linear(k)?).ok_or("ICC: country must be text")?;
            let value =
                array_text(e, t.get_linear(k)?).ok_or("ICC: localized text must be text")?;
            if language == "en" && country == "US" {
                preferred = k;
            }
            records.push((language, country, value));
        }
        records[preferred].2 = s.into();
    } else {
        records.push(("en".into(), "US".into(), s.into()));
    }
    let mut b = vec![0; 16 + records.len() * 12];
    b[..4].copy_from_slice(b"mluc");
    put32(&mut b, 8, records.len() as u32);
    put32(&mut b, 12, 12);
    for (k, (language, country, value)) in records.into_iter().enumerate() {
        if language.len() != 2 || country.len() != 2 || !language.is_ascii() || !country.is_ascii()
        {
            return Err("ICC: language/country codes require two ASCII characters".into());
        }
        let units = value.encode_utf16().collect::<Vec<_>>();
        check_size(e, b.len() + units.len() * 2)?;
        let at = 16 + k * 12;
        b[at..at + 2].copy_from_slice(language.as_bytes());
        b[at + 2..at + 4].copy_from_slice(country.as_bytes());
        put32(&mut b, at + 4, (units.len() * 2) as u32);
        let off = b.len() as u32;
        put32(&mut b, at + 8, off);
        for u in units {
            b.extend(u.to_be_bytes());
        }
    }
    Ok(b)
}
fn write_samples(
    b: &mut Vec<u8>,
    a: &Array,
    rows: usize,
    cols: usize,
    p: usize,
    interleaved: bool,
) -> Result<()> {
    let v = numbers(a)?;
    if v.len() != rows * cols {
        return Err("ICC: LUT table dimensions do not match channels/grid".into());
    }
    for k in 0..v.len() {
        let j = if interleaved {
            (k % cols) * rows + k / cols
        } else {
            k
        };
        let x = integer(v[j], if p == 1 { 255 } else { 65535 })?;
        if p == 1 {
            b.push(x as u8);
        } else {
            b.extend((x as u16).to_be_bytes());
        }
    }
    Ok(())
}
fn encode_matrix(b: &mut [u8], at: usize, a: &Array) -> Result<()> {
    let v = numbers(a)?;
    if v.len() != 9 {
        return Err("ICC: LUT Matrix must be 3-by-3".into());
    }
    for k in 0..9 {
        put_fixed(b, at + k * 4, v[(k % 3) * 3 + k / 3])?;
    }
    Ok(())
}
fn encode_lut(e: &Engine, a: &Array) -> Result<Vec<u8>> {
    let p = if array_text(e, get(a, "Type")?).as_deref() == Some("mft1") {
        1
    } else {
        2
    };
    let i = integer(scalar(get(a, "InputChannels")?)?, 15)? as usize;
    let o = integer(scalar(get(a, "OutputChannels")?)?, 15)? as usize;
    if i == 0 || o == 0 {
        return Err("ICC: LUT channels must be nonzero".into());
    }
    let g = integer(scalar(get(a, "GridPoints")?)?, 255)? as usize;
    let n = nodes(&vec![g; i])?;
    let input = get(a, "InputTable")?;
    let output = get(a, "OutputTable")?;
    let ni = input.rows();
    let no = output.rows();
    if ni < 2 || no < 2 || ni > 65535 || no > 65535 || (p == 1 && (ni != 256 || no != 256)) {
        return Err("ICC: invalid LUT table lengths".into());
    }
    let at = if p == 1 { 48 } else { 52 };
    check_size(e, at + (i * ni + n * o + o * no) * p)?;
    let mut b = vec![0; at];
    b[..4].copy_from_slice(if p == 1 { b"mft1" } else { b"mft2" });
    b[8] = i as u8;
    b[9] = o as u8;
    b[10] = g as u8;
    encode_matrix(&mut b, 12, get(a, "Matrix")?)?;
    if p == 2 {
        put16(&mut b, 48, ni as u16);
        put16(&mut b, 50, no as u16);
    }
    write_samples(&mut b, input, ni, i, p, false)?;
    write_samples(&mut b, get(a, "CLUT")?, n, o, p, true)?;
    write_samples(&mut b, output, no, o, p, false)?;
    Ok(b)
}
fn encode_multi(e: &Engine, a: &Array) -> Result<Vec<u8>> {
    let ab = array_text(e, get(a, "Type")?).as_deref() == Some("mAB");
    let i = integer(scalar(get(a, "InputChannels")?)?, 15)? as usize;
    let o = integer(scalar(get(a, "OutputChannels")?)?, 15)? as usize;
    if i == 0 || o == 0 {
        return Err("ICC: LUT channels must be nonzero".into());
    }
    validate_stages(
        ab,
        i,
        o,
        ["BCurves", "Matrix", "MCurves", "CLUT", "ACurves"].map(|n| get(a, n).is_ok()),
    )?;
    let mut b = vec![0; 32];
    b[..4].copy_from_slice(if ab { b"mAB " } else { b"mBA " });
    b[8] = i as u8;
    b[9] = o as u8;
    for (idx, name, count) in [
        (0, "BCurves", if ab { o } else { i }),
        (1, "Matrix", 0),
        (2, "MCurves", if ab { o } else { i }),
        (3, "CLUT", 0),
        (4, "ACurves", if ab { i } else { o }),
    ] {
        let Ok(v) = get(a, name) else {
            continue;
        };
        b.resize(aligned(b.len()), 0);
        let at = b.len();
        put32(&mut b, 12 + idx * 4, at as u32);
        if count > 0 {
            let Array::Cell(c) = v else {
                return Err("ICC: LUT curves must be cells".into());
            };
            if c.len() != count {
                return Err("ICC: wrong LUT curve count".into());
            }
            for k in 0..count {
                let curve = encode_curve(e, c.get_linear(k)?)?;
                check_size(e, b.len() + curve.len())?;
                b.extend(curve);
                b.resize(aligned(b.len()), 0);
            }
        } else if name == "Matrix" {
            b.resize(at + 48, 0);
            encode_matrix(&mut b, at, v)?;
            let offsets = numbers(get(a, "MatrixOffsets")?)?;
            if offsets.len() != 3 {
                return Err("ICC: MatrixOffsets must have three values".into());
            }
            for (k, x) in offsets.into_iter().enumerate() {
                put_fixed(&mut b, at + 36 + k * 4, x)?;
            }
        } else {
            let grid = numbers(get(v, "GridPoints")?)?
                .into_iter()
                .map(|x| Ok(integer(x, 255)? as usize))
                .collect::<Result<Vec<_>>>()?;
            if grid.len() != i {
                return Err("ICC: CLUT requires one grid count per input channel".into());
            }
            let n = nodes(&grid)?;
            let p = integer(scalar(get(v, "Precision")?)?, 2)? as usize;
            if p == 0 {
                return Err("ICC: invalid CLUT precision".into());
            }
            check_size(e, b.len() + 20 + n * o * p)?;
            b.resize(at + 20, 0);
            for (k, g) in grid.into_iter().enumerate() {
                b[at + k] = g as u8;
            }
            b[at + 16] = p as u8;
            write_samples(&mut b, get(v, "Table")?, n, o, p, true)?;
        }
    }
    Ok(b)
}
// RFC 1321 compression, streamed over the profile. ICC.1:2010 7.2.18 zeros
// flags, intent and the ID field for hashing; no full profile copy is needed.
fn profile_md5(e: &Engine, b: &[u8]) -> Result<[u8; 16]> {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let total = (b.len() + 9).div_ceil(64) * 64;
    let bits = (b.len() as u64 * 8).to_le_bytes();
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    for at in (0..total).step_by(64) {
        if at.is_multiple_of(65536) {
            e.check_cancel()?;
        }
        let mut block = [0u8; 64];
        for (k, v) in block.iter_mut().enumerate() {
            let j = at + k;
            *v = if j < b.len() {
                if (44..48).contains(&j) || (64..68).contains(&j) || (84..100).contains(&j) {
                    0
                } else {
                    b[j]
                }
            } else if j == b.len() {
                128
            } else if j >= total - 8 {
                bits[j - (total - 8)]
            } else {
                0
            };
        }
        let m: [u32; 16] = std::array::from_fn(|k| {
            u32::from_le_bytes(block[k * 4..k * 4 + 4].try_into().unwrap())
        });
        let [mut a, mut c_b, mut c, mut d] = state;
        for j in 0..64 {
            let (f, g) = match j {
                0..=15 => ((c_b & c) | (!c_b & d), j),
                16..=31 => ((d & c_b) | (!d & c), (5 * j + 1) % 16),
                32..=47 => (c_b ^ c ^ d, (3 * j + 5) % 16),
                _ => (c ^ (c_b | !d), (7 * j) % 16),
            };
            let next = c_b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[j])
                    .wrapping_add(m[g])
                    .rotate_left(S[j]),
            );
            a = d;
            d = c;
            c = c_b;
            c_b = next;
        }
        for (v, x) in state.iter_mut().zip([a, c_b, c, d]) {
            *v = v.wrapping_add(x);
        }
    }
    let mut id = [0; 16];
    for (i, x) in state.into_iter().enumerate() {
        id[i * 4..i * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
    Ok(id)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_icc` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_icc, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_icc::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_icc::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
