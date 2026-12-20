//! niftiinfo, niftiread and niftiwrite, implemented from the public MathWorks function
//! pages and the NIfTI-1 / NIfTI-2 format specifications (nifti1.h, nifti2.h). Single
//! .nii files, .hdr/.img pairs and gzip-compressed variants of both (flate2), either
//! byte order. Data comes back in file order (x fastest), unscaled, as the doc says.
//! References for the tests: nibabel-written fixtures (tool/refs/image/image_nifti.py).
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::image_basic as basic;
use super::{Engine, Execution, Value};
use crate::{
    Array, CharacterRow, Complex64, ComplexMatrix, LogicalMatrix, Matrix, NumericClass, Result,
    StructArray, TypedArray,
};

mod header;
use header::{Header, Kind, Mat4};

/// Largest file read, compressed or not (bytes).
const MAX_FILE: u64 = 4 * 1024 * 1024 * 1024;
const MAX_VOX_OFFSET: u64 = 64 * 1024 * 1024;

pub fn handles(name: &str) -> bool {
    matches!(name, "niftiinfo" | "niftiread" | "niftiwrite")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let value = match name {
        "niftiinfo" => info(e, a, out)?,
        "niftiread" => read(e, a)?,
        "niftiwrite" => {
            write(e, a)?;
            Value::Void
        }
        _ => return Err(format!("{name}: not a NIfTI function")),
    };
    Ok(vec![value])
}

fn clip(s: &str) -> String {
    match s.char_indices().nth(64) {
        Some((at, _)) => format!("{}...", &s[..at]),
        None => s.into(),
    }
}

/// The name without a NIfTI extension (.nii, .hdr, .img, each optionally .gz).
fn strip_ext(name: &str) -> &str {
    let low = name.to_ascii_lowercase();
    for ext in [".nii.gz", ".hdr.gz", ".img.gz", ".nii", ".hdr", ".img"] {
        if low.ends_with(ext) {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

fn filename(e: &Engine, f: &str, v: &Value) -> Result<String> {
    basic::text(e, v).filter(|s| !s.is_empty()).ok_or_else(|| {
        format!("{f}: FILENAME must be a nonempty character vector or string scalar")
    })
}

/// The header file a read names: the file itself, a .img's .hdr, or the name with
/// .nii, .nii.gz, .hdr or .hdr.gz appended.
fn find_header(e: &Engine, f: &str, name: &str) -> Result<PathBuf> {
    let low = name.to_ascii_lowercase();
    let base = strip_ext(name);
    let mut tries = vec![];
    if low.ends_with(".img") || low.ends_with(".img.gz") {
        tries.push(format!("{base}.hdr"));
        tries.push(format!("{base}.hdr.gz"));
    } else {
        tries.push(name.to_owned());
        if base == name {
            for ext in [".nii", ".nii.gz", ".hdr", ".hdr.gz"] {
                tries.push(format!("{name}{ext}"));
            }
        }
    }
    for t in &tries {
        let p = e.files_read_path(t, "")?;
        if p.is_file() {
            return Ok(p);
        }
    }
    Err(format!("{f}: file \"{}\" does not exist", clip(name)))
}

/// The data file next to a .hdr: same base name with .img or .img.gz.
fn find_image(f: &str, hdr: &Path) -> Result<PathBuf> {
    let text = hdr.to_string_lossy();
    let base = strip_ext(&text);
    for ext in [".img", ".img.gz", ".IMG", ".IMG.GZ"] {
        let p = PathBuf::from(format!("{base}{ext}"));
        if p.is_file() {
            return Ok(p);
        }
    }
    Err(format!(
        "{f}: the image file \"{}.img\" for this header does not exist",
        clip(base)
    ))
}

/// A stream over the file's bytes, gunzipped when it starts with the gzip magic.
fn open(f: &str, path: &Path) -> Result<Box<dyn Read>> {
    let mut file = fs::File::open(path).map_err(|err| {
        format!(
            "{f}: unable to open \"{}\": {err}",
            clip(&path.to_string_lossy())
        )
    })?;
    let mut magic = [0u8; 2];
    let n = file.read(&mut magic).map_err(|err| format!("{f}: {err}"))?;
    let head = std::io::Cursor::new(magic[..n].to_vec());
    let stream = head.chain(file);
    Ok(if n == 2 && magic == [0x1f, 0x8b] {
        Box::new(flate2::read::MultiGzDecoder::new(stream).take(MAX_FILE))
    } else {
        Box::new(stream.take(MAX_FILE))
    })
}

/// Whether the file starts with the gzip magic (the test `open` uses).
fn is_gzip(path: &Path) -> bool {
    let mut magic = [0u8; 2];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && magic == [0x1f, 0x8b]
}

/// Read until `buf` is full or the stream ends; the byte count read.
fn fill(f: &str, r: &mut dyn Read, buf: &mut [u8]) -> Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(k) => got += k,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(format!("{f}: {err}")),
        }
    }
    Ok(got)
}

/// Parse the header at the start of `path`; the stream stays open after the
/// bytes already read (`head`).
fn load_header(f: &str, path: &Path) -> Result<(Header, Box<dyn Read>, Vec<u8>)> {
    let mut r = open(f, path)?;
    let mut head = vec![0u8; header::V2_OFFSET];
    let n = fill(f, &mut r, &mut head)?;
    head.truncate(n);
    let h = header::parse(&head).map_err(|err| format!("{f}: {err}"))?;
    Ok((h, r, head))
}

// ---- niftiinfo ---------------------------------------------------------------------

fn chars(e: &Engine, s: &str) -> Result<Array> {
    Ok(Array::Character(CharacterRow::from_text(s, &e.cancel)?))
}

fn bytes_text(e: &Engine, b: &[u8]) -> Result<Array> {
    chars(e, &String::from_utf8_lossy(b))
}

fn num(x: f64) -> Array {
    Array::Numeric(Matrix::scalar(x))
}

fn row(v: &[f64]) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_vec(
        1,
        v.len(),
        v.to_vec(),
    )?))
}

fn typed(class: NumericClass, v: &[f64]) -> Result<Array> {
    Ok(Array::Typed(TypedArray::from_reals(
        class,
        1,
        v.len(),
        v.iter().copied(),
    )?))
}

fn record(e: &Engine, fields: Vec<(&str, Array)>) -> Result<Value> {
    let (names, slots): (Vec<String>, Vec<Arc<Array>>) = fields
        .into_iter()
        .map(|(n, a)| (n.to_owned(), Arc::new(a)))
        .unzip();
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?)))
}

/// The header fields as stored, in file order, with their C types as classes.
fn raw(e: &Engine, h: &Header) -> Result<Value> {
    use NumericClass::{Int16, Int32, Int64, Single, Uint8};
    let dim: Vec<f64> = h.dim.iter().map(|&d| d as f64).collect();
    let srow = |k: usize| h.srow[k];
    let fields = if h.version == 1 {
        let f = |v: f64| typed(Single, &[v]);
        vec![
            ("sizeof_hdr", typed(Int32, &[348.])?),
            ("data_type", bytes_text(e, &h.data_type)?),
            ("db_name", bytes_text(e, &h.db_name)?),
            ("extents", typed(Int32, &[f64::from(h.extents)])?),
            (
                "session_error",
                typed(Int16, &[f64::from(h.session_error)])?,
            ),
            (
                "regular",
                bytes_text(e, &[h.regular][..usize::from(h.regular != 0)])?,
            ),
            ("dim_info", typed(Uint8, &[f64::from(h.dim_info)])?),
            ("dim", typed(Int16, &dim)?),
            ("intent_p1", f(h.intent_p[0])?),
            ("intent_p2", f(h.intent_p[1])?),
            ("intent_p3", f(h.intent_p[2])?),
            ("intent_code", typed(Int16, &[f64::from(h.intent_code)])?),
            ("datatype", typed(Int16, &[f64::from(h.datatype)])?),
            ("bitpix", typed(Int16, &[f64::from(h.bitpix)])?),
            ("slice_start", typed(Int16, &[h.slice_start as f64])?),
            ("pixdim", typed(Single, &h.pixdim)?),
            ("vox_offset", f(h.vox_offset)?),
            ("scl_slope", f(h.scl_slope)?),
            ("scl_inter", f(h.scl_inter)?),
            ("slice_end", typed(Int16, &[h.slice_end as f64])?),
            ("slice_code", typed(Uint8, &[f64::from(h.slice_code)])?),
            ("xyzt_units", typed(Uint8, &[f64::from(h.xyzt_units)])?),
            ("cal_max", f(h.cal_max)?),
            ("cal_min", f(h.cal_min)?),
            ("slice_duration", f(h.slice_duration)?),
            ("toffset", f(h.toffset)?),
            ("glmax", typed(Int32, &[f64::from(h.glmax)])?),
            ("glmin", typed(Int32, &[f64::from(h.glmin)])?),
            ("descrip", bytes_text(e, &h.descrip)?),
            ("aux_file", bytes_text(e, &h.aux_file)?),
            ("qform_code", typed(Int16, &[f64::from(h.qform_code)])?),
            ("sform_code", typed(Int16, &[f64::from(h.sform_code)])?),
            ("quatern_b", f(h.quatern[0])?),
            ("quatern_c", f(h.quatern[1])?),
            ("quatern_d", f(h.quatern[2])?),
            ("qoffset_x", f(h.qoffset[0])?),
            ("qoffset_y", f(h.qoffset[1])?),
            ("qoffset_z", f(h.qoffset[2])?),
            ("srow_x", typed(Single, &srow(0))?),
            ("srow_y", typed(Single, &srow(1))?),
            ("srow_z", typed(Single, &srow(2))?),
            ("intent_name", bytes_text(e, &h.intent_name)?),
            ("magic", chars(e, if h.pair { "ni1" } else { "n+1" })?),
        ]
    } else {
        let f = |v: f64| Ok::<_, String>(num(v));
        vec![
            ("sizeof_hdr", typed(Int32, &[540.])?),
            ("magic", chars(e, if h.pair { "ni2" } else { "n+2" })?),
            ("datatype", typed(Int16, &[f64::from(h.datatype)])?),
            ("bitpix", typed(Int16, &[f64::from(h.bitpix)])?),
            ("dim", typed(Int64, &dim)?),
            ("intent_p1", f(h.intent_p[0])?),
            ("intent_p2", f(h.intent_p[1])?),
            ("intent_p3", f(h.intent_p[2])?),
            ("pixdim", row(&h.pixdim)?),
            ("vox_offset", typed(Int64, &[h.vox_offset])?),
            ("scl_slope", f(h.scl_slope)?),
            ("scl_inter", f(h.scl_inter)?),
            ("cal_max", f(h.cal_max)?),
            ("cal_min", f(h.cal_min)?),
            ("slice_duration", f(h.slice_duration)?),
            ("toffset", f(h.toffset)?),
            ("slice_start", typed(Int64, &[h.slice_start as f64])?),
            ("slice_end", typed(Int64, &[h.slice_end as f64])?),
            ("descrip", bytes_text(e, &h.descrip)?),
            ("aux_file", bytes_text(e, &h.aux_file)?),
            ("qform_code", typed(Int32, &[f64::from(h.qform_code)])?),
            ("sform_code", typed(Int32, &[f64::from(h.sform_code)])?),
            ("quatern_b", f(h.quatern[0])?),
            ("quatern_c", f(h.quatern[1])?),
            ("quatern_d", f(h.quatern[2])?),
            ("qoffset_x", f(h.qoffset[0])?),
            ("qoffset_y", f(h.qoffset[1])?),
            ("qoffset_z", f(h.qoffset[2])?),
            ("srow_x", row(&srow(0))?),
            ("srow_y", row(&srow(1))?),
            ("srow_z", row(&srow(2))?),
            ("slice_code", typed(Int32, &[f64::from(h.slice_code)])?),
            ("xyzt_units", typed(Int32, &[f64::from(h.xyzt_units)])?),
            ("intent_code", typed(Int32, &[f64::from(h.intent_code)])?),
            ("intent_name", bytes_text(e, &h.intent_name)?),
            ("dim_info", typed(Uint8, &[f64::from(h.dim_info)])?),
        ]
    };
    record(e, fields)
}

/// TransformName and the 4-by-4 affine nifti1.h prescribes: sform when its code is
/// set, else qform, else the pixdim-only "Old" method.
fn transform(h: &Header) -> (&'static str, Mat4) {
    if h.sform_code > 0 {
        ("Sform", header::sform(h))
    } else if h.qform_code > 0 {
        ("Qform", header::qform(h))
    } else {
        ("Old", header::old(h))
    }
}

/// An affine3d object with T = A' (row-vector convention).
fn affine3d(e: &mut Engine, a: &Mat4, out: &mut Execution) -> Result<Array> {
    let mut t = Vec::with_capacity(16);
    // Column-major T = A': T(i, j) = A(j, i), so column j of T is row j of A.
    for r in a {
        t.extend_from_slice(r);
    }
    let m = Matrix::from_column_vec(4, 4, t)?;
    let made = super::registration::call(e, "affine3d", &[Value::Matrix(m)], 1, out)?
        .and_then(|mut v| (!v.is_empty()).then(|| v.remove(0)));
    match made {
        Some(Value::Container(a)) => Ok(a),
        _ => Err("niftiinfo: unable to create the affine3d Transform".into()),
    }
}

fn info(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    const F: &str = "niftiinfo";
    let [file] = a else {
        return Err("niftiinfo: expected one input argument, niftiinfo(filename)".into());
    };
    let name = filename(e, F, file)?;
    let path = find_header(e, F, &name)?;
    let (h, _, _) = load_header(F, &path)?;
    let Some((_, class, _, _)) = header::datatype(h.datatype) else {
        return Err(format!(
            "{F}: NIfTI datatype {} is not supported",
            h.datatype
        ));
    };
    let text = super::env_files::envx_path_text(&path);
    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0) as f64;
    let date = mod_date(e, &text, out)?;
    let dims = h.image_size();
    let nd = dims.len();
    let space = h.xyzt_units & 0x07;
    let time = h.xyzt_units & 0x38;
    let unit = |table: &[(i32, &'static str)], code: i32| {
        table
            .iter()
            .find(|(c, _)| *c == code)
            .map_or("Unknown", |(_, n)| n)
    };
    let slice = usize::try_from(h.slice_code)
        .ok()
        .and_then(|k| header::SLICE_CODES.get(k))
        .copied()
        .unwrap_or("Unknown");
    let (tname, affine) = transform(&h);
    let tform = affine3d(e, &affine, out)?;
    let raw = match raw(e, &h)? {
        Value::Container(a) => a,
        _ => unreachable!("record returns a struct"),
    };
    let fields = vec![
        ("Filename", chars(e, &text)?),
        ("Filemoddate", date),
        ("Filesize", num(size)),
        (
            "Version",
            chars(e, if h.version == 1 { "NIfTI1" } else { "NIfTI2" })?,
        ),
        ("Description", bytes_text(e, &h.descrip)?),
        (
            "ImageSize",
            row(&dims.iter().map(|&d| d as f64).collect::<Vec<_>>())?,
        ),
        ("PixelDimensions", row(&h.pixdim[1..=nd])?),
        ("Datatype", chars(e, class)?),
        ("BitsPerPixel", num(f64::from(h.bitpix))),
        ("SpaceUnits", chars(e, unit(&header::SPACE_UNITS, space))?),
        ("TimeUnits", chars(e, unit(&header::TIME_UNITS, time))?),
        ("AdditiveOffset", num(h.scl_inter)),
        ("MultiplicativeScaling", num(h.scl_slope)),
        ("TimeOffset", num(h.toffset)),
        ("SliceCode", chars(e, slice)?),
        ("FrequencyDimension", num(f64::from(h.dim_info & 3))),
        ("PhaseDimension", num(f64::from((h.dim_info >> 2) & 3))),
        ("SpatialDimension", num(f64::from((h.dim_info >> 4) & 3))),
        ("DisplayIntensityRange", row(&[h.cal_min, h.cal_max])?),
        ("TransformName", chars(e, tname)?),
        ("Transform", tform),
        ("Qfactor", num(h.pixdim[0])),
        ("raw", raw),
    ];
    record(e, fields)
}

fn mod_date(e: &mut Engine, path: &str, out: &mut Execution) -> Result<Array> {
    let listing = e
        .envx_call("dir", &[Value::Text(path.to_owned())], out)?
        .ok_or("niftiinfo: dir is unavailable")?;
    if let Value::Container(Array::Struct(s)) = &listing
        && s.len() == 1
        && let Some(field) = s.field_index("date")
    {
        return Ok(s.get(field, 0)?.as_ref().clone());
    }
    Err("niftiinfo: unable to read the file date".into())
}

// ---- niftiread ---------------------------------------------------------------------

fn struct_field<'a>(s: &'a StructArray, name: &str) -> Option<&'a Arc<Array>> {
    if s.len() != 1 {
        return None;
    }
    s.field_index(name).and_then(|i| s.get(i, 0).ok())
}

fn read(e: &Engine, a: &[Value]) -> Result<Value> {
    const F: &str = "niftiread";
    let (hdr_path, img_path) = match a {
        [Value::Container(Array::Struct(s))] => {
            let name = struct_field(s, "Filename")
                .and_then(|v| basic::text(e, &Value::Container(v.as_ref().clone())))
                .ok_or("niftiread: INFO must be a structure returned by niftiinfo, with a Filename field")?;
            (find_header(e, F, &name)?, None)
        }
        [file] => (find_header(e, F, &filename(e, F, file)?)?, None),
        [h, i] => {
            let hdr = filename(e, F, h)?;
            let img = filename(e, F, i)?;
            let hp = e.files_read_path(&hdr, "")?;
            if !hp.is_file() {
                return Err(format!("{F}: file \"{}\" does not exist", clip(&hdr)));
            }
            let ip = e.files_read_path(&img, "")?;
            if !ip.is_file() {
                return Err(format!("{F}: file \"{}\" does not exist", clip(&img)));
            }
            (hp, Some(ip))
        }
        _ => {
            return Err(
                "niftiread: expected niftiread(filename), niftiread(info) or niftiread(hdrfile, imgfile)"
                    .into(),
            );
        }
    };
    let (h, stream, head) = load_header(F, &hdr_path)?;
    let Some((kind, _, bytes, _)) = header::datatype(h.datatype) else {
        return Err(format!(
            "{F}: NIfTI datatype {} is not supported (supported: 1 2 4 8 16 32 64 128 256 512 768 1024 1280 1792 2304)",
            h.datatype
        ));
    };
    let packed = kind == Kind::Logical && h.bitpix == 1;
    let dims = h.image_size();
    let mut n = 1usize;
    for &d in &dims {
        n = n
            .checked_mul(d)
            .ok_or_else(|| format!("{F}: the image size overflows"))?;
    }
    let channels = match kind {
        Kind::Rgb => 3,
        Kind::Rgba => 4,
        Kind::Complex64 | Kind::Complex128 => 2,
        _ => 1,
    };
    // The result's element limit before any voxel is read: a small gzip file
    // can declare a volume that inflates gigabytes before decode refuses it.
    let cols = n / dims[0];
    match kind {
        Kind::Complex64 | Kind::Complex128 => ComplexMatrix::checked_len(dims[0], cols),
        Kind::Rgb | Kind::Rgba => Matrix::checked_len(dims[0], cols.saturating_mul(channels)),
        _ => Matrix::checked_len(dims[0], cols),
    }
    .map_err(|err| format!("{F}: {err}"))?;
    super::image_color::bounded(e, F, n.saturating_mul(channels), 2)?;
    let need = if packed {
        n.div_ceil(8)
    } else {
        n.checked_mul(bytes)
            .ok_or_else(|| format!("{F}: the image size overflows"))?
    };
    if !h.vox_offset.is_finite() || h.vox_offset < 0. {
        return Err(format!("{F}: invalid vox_offset {}", h.vox_offset));
    }
    let offset_u64 = h.vox_offset as u64;
    let separate = img_path.is_some() || h.pair;
    let img = match (separate, img_path) {
        (false, _) => None,
        (true, Some(p)) => Some(p),
        (true, None) => Some(find_image(F, &hdr_path)?),
    };
    // Skipping a large offset in a plain file only reads what the file holds; inside gzip it
    // inflates every byte, so the 64 MiB header/extension budget applies to gzip data only.
    let gz = is_gzip(img.as_deref().unwrap_or(&hdr_path));
    if (gz && offset_u64 > MAX_VOX_OFFSET) || offset_u64.saturating_add(need as u64) > MAX_FILE {
        return Err(format!(
            "{F}: vox_offset {offset_u64} exceeds the maximum header and extension budget"
        ));
    }
    let offset = offset_u64 as usize;
    let mut raw = Vec::new();
    raw.try_reserve_exact(need)
        .map_err(|_| format!("{F}: unable to allocate the image buffer"))?;
    if let Some(img) = img {
        let mut r = open(F, &img)?;
        skip(e, F, &mut r, offset as u64)?;
        append(e, F, &mut r, &mut raw, need)?;
    } else {
        if offset < h.size() {
            return Err(format!(
                "{F}: vox_offset {offset} lies inside the {}-byte header",
                h.size()
            ));
        }
        let mut r = stream;
        if offset < head.len() {
            raw.extend_from_slice(&head[offset..head.len().min(offset + need)]);
        } else {
            skip(e, F, &mut r, (offset - head.len()) as u64)?;
        }
        let rest = need - raw.len();
        append(e, F, &mut r, &mut raw, rest)?;
    }
    if raw.len() < need {
        return Err(format!(
            "{F}: the image data is truncated: {need} bytes needed from byte {offset}, {} found",
            raw.len()
        ));
    }
    e.check_cancel()?;
    decode(e, kind, bytes, packed, h.big, &dims, n, raw)
}

/// Appends up to `k` bytes of `r` to `raw` (fewer when the data ends), looking
/// at the cancel flag between 1 MiB pieces: gzip data inflates as it is read.
fn append(e: &Engine, f: &str, r: &mut dyn Read, raw: &mut Vec<u8>, k: usize) -> Result<()> {
    let end = raw.len() + k;
    while raw.len() < end {
        e.check_cancel()?;
        let piece = (end - raw.len()).min(1 << 20);
        let got = Read::take(&mut *r, piece as u64)
            .read_to_end(raw)
            .map_err(|err| format!("{f}: {err}"))?;
        if got < piece {
            break;
        }
    }
    Ok(())
}

fn skip(e: &Engine, f: &str, r: &mut dyn Read, mut k: u64) -> Result<()> {
    let mut buf = [0u8; 64 * 1024];
    while k > 0 {
        e.check_cancel()?;
        let want = (k as usize).min(buf.len());
        match r.read(&mut buf[..want]) {
            Ok(0) => return Err(format!("{f}: the image data is truncated")),
            Ok(n) => k -= n as u64,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(format!("{f}: {err}")),
        }
    }
    Ok(())
}

/// MATLAB shape: ImageSize, with a trailing 1 for one-dimensional images.
fn shape(dims: &[usize]) -> Vec<usize> {
    let mut d = dims.to_vec();
    if d.len() == 1 {
        d.push(1);
    }
    d
}

#[allow(clippy::too_many_arguments)]
fn decode(
    e: &Engine,
    kind: Kind,
    bytes: usize,
    packed: bool,
    big: bool,
    dims: &[usize],
    n: usize,
    mut raw: Vec<u8>,
) -> Result<Value> {
    let swap = |raw: &mut Vec<u8>, w: usize| {
        if big && w > 1 {
            for c in raw.chunks_exact_mut(w) {
                c.reverse();
            }
        }
    };
    let rows = dims[0];
    let cols = n / rows;
    let shape = shape(dims);
    Ok(match kind {
        Kind::Logical => {
            let data: Vec<u8> = if packed {
                (0..n).map(|i| (raw[i / 8] >> (i % 8)) & 1).collect()
            } else {
                raw.iter().map(|&b| u8::from(b != 0)).collect()
            };
            Value::Logical(
                LogicalMatrix::from_column_vec(rows, cols, data, &e.cancel)?.with_dims(&shape)?,
            )
        }
        Kind::Real(Some(class)) => {
            swap(&mut raw, bytes);
            Value::Container(Array::Typed(
                TypedArray::from_le_bytes(class, rows, cols, &raw)?.with_dims(&shape)?,
            ))
        }
        Kind::Real(None) => {
            swap(&mut raw, 8);
            let v: Vec<f64> = raw
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| f64::from_le_bytes(*c))
                .collect();
            Value::Matrix(Matrix::from_column_vec(rows, cols, v)?.with_dims(&shape)?)
        }
        Kind::Complex64 | Kind::Complex128 => {
            let w = bytes / 2;
            swap(&mut raw, w);
            let part = |c: &[u8]| {
                if w == 4 {
                    f64::from(f32::from_le_bytes(c.try_into().unwrap_or_default()))
                } else {
                    f64::from_le_bytes(c.try_into().unwrap_or_default())
                }
            };
            let v: Vec<Complex64> = raw
                .chunks_exact(bytes)
                .map(|c| Complex64::new(part(&c[..w]), part(&c[w..])))
                .collect();
            Value::Complex(
                ComplexMatrix::from_column_vec(rows, cols, v, &e.cancel)?.with_dims(&shape)?,
            )
        }
        Kind::Rgb | Kind::Rgba => {
            // Voxel-interleaved channels become a trailing dimension.
            let k = bytes;
            let mut v = Vec::with_capacity(n * k);
            for c in 0..k {
                v.extend((0..n).map(|i| raw[i * k + c]));
            }
            let mut d = dims.to_vec();
            d.push(k);
            Value::Container(Array::Typed(
                TypedArray::from_le_bytes(NumericClass::Uint8, rows, cols * k, &v)?
                    .with_dims(&d)?,
            ))
        }
    })
}

// ---- niftiwrite --------------------------------------------------------------------

struct Options {
    compressed: Option<bool>,
    big: Option<bool>,
    version: Option<u8>,
    combined: Option<bool>,
}

fn flag(e: &Engine, name: &str, v: &Value) -> Result<bool> {
    let x = match v {
        Value::Logical(l) if l.len() == 1 => Some(l.data()[0] != 0),
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) if m.len() == 1 => {
            Some(m.data()[0] != 0.)
        }
        Value::Container(Array::Logical(l)) if l.len() == 1 => Some(l.data()[0] != 0),
        Value::Container(Array::Typed(t)) if t.len() == 1 => Some(t.is_nonzero(0)),
        _ => None,
    };
    let _ = e;
    x.ok_or_else(|| format!("niftiwrite: '{name}' must be a logical scalar (true or false)"))
}

fn options(e: &Engine, a: &[Value]) -> Result<Options> {
    let mut o = Options {
        compressed: None,
        big: None,
        version: None,
        combined: None,
    };
    if !a.len().is_multiple_of(2) {
        return Err("niftiwrite: name-value arguments must come in pairs".into());
    }
    for pair in a.chunks(2) {
        let key = basic::text(e, &pair[0])
            .ok_or("niftiwrite: option names must be character vectors or string scalars")?;
        let v = &pair[1];
        match key.to_ascii_lowercase().as_str() {
            "compressed" => o.compressed = Some(flag(e, "Compressed", v)?),
            "combined" => o.combined = Some(flag(e, "Combined", v)?),
            "endian" => {
                o.big = Some(
                    match basic::text(e, v).map(|s| s.to_ascii_lowercase()).as_deref() {
                        Some("little") => false,
                        Some("big") => true,
                        _ => return Err("niftiwrite: 'Endian' must be 'little' or 'big'".into()),
                    },
                );
            }
            "version" => {
                o.version = Some(
                    match basic::text(e, v).map(|s| s.to_ascii_lowercase()).as_deref() {
                        Some("nifti1") => 1,
                        Some("nifti2") => 2,
                        _ => {
                            return Err("niftiwrite: 'Version' must be 'NIfTI1' or 'NIfTI2'".into());
                        }
                    },
                );
            }
            _ => {
                return Err(format!(
                    "niftiwrite: unknown option '{}'; expected Compressed, Endian, Version or Combined",
                    clip(&key)
                ));
            }
        }
    }
    Ok(o)
}

/// The class name of V and its little-endian voxel bytes.
fn voxels(e: &Engine, v: &Value) -> Result<(&'static str, bool, Vec<u8>, usize)> {
    const BAD: &str = "niftiwrite: V must be a nonempty numeric or logical array";
    let (class, complex, bytes, width): (&'static str, bool, Vec<u8>, usize) = match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => (
            "double",
            false,
            m.data().iter().flat_map(|x| x.to_le_bytes()).collect(),
            8,
        ),
        Value::Logical(l) | Value::Container(Array::Logical(l)) => {
            ("logical", false, l.data().to_vec(), 1)
        }
        Value::Complex(c) | Value::Container(Array::Complex(c)) => (
            "double",
            true,
            c.data()
                .iter()
                .flat_map(|z| z.re.to_le_bytes().into_iter().chain(z.im.to_le_bytes()))
                .collect(),
            8,
        ),
        Value::Container(Array::Typed(t)) => {
            (t.class().name(), false, t.to_le_bytes(), t.class().size())
        }
        _ => return Err(BAD.into()),
    };
    if bytes.is_empty() {
        return Err(BAD.into());
    }
    let _ = e;
    Ok((class, complex, bytes, width))
}

fn info_num(e: &Engine, s: &StructArray, name: &str) -> Result<Option<Vec<f64>>> {
    let Some(a) = struct_field(s, name) else {
        return Ok(None);
    };
    let v = match a.as_ref() {
        Array::Numeric(m) => m.data().to_vec(),
        Array::Typed(t) => t.to_f64_vec()?,
        Array::Logical(l) => l.data().iter().map(|&b| f64::from(b)).collect(),
        _ => {
            let _ = e;
            return Err(format!("niftiwrite: info.{name} must be numeric"));
        }
    };
    Ok(Some(v))
}

fn info_scalar(e: &Engine, s: &StructArray, name: &str) -> Result<Option<f64>> {
    match info_num(e, s, name)? {
        None => Ok(None),
        Some(v) if v.len() == 1 => Ok(Some(v[0])),
        Some(_) => Err(format!("niftiwrite: info.{name} must be a scalar")),
    }
}

fn info_text(e: &Engine, s: &StructArray, name: &str) -> Result<Option<String>> {
    let Some(a) = struct_field(s, name) else {
        return Ok(None);
    };
    if let Array::Character(c) = a.as_ref()
        && c.is_empty()
    {
        return Ok(Some(String::new()));
    }
    basic::text(e, &Value::Container(a.as_ref().clone()))
        .map(Some)
        .ok_or_else(|| format!("niftiwrite: info.{name} must be a character vector"))
}

/// The 4-by-4 premultiply affine held by info.Transform (an affine3d / affinetform3d
/// object, a struct with field T, or a 4-by-4 T matrix).
fn info_affine(e: &Engine, s: &StructArray) -> Result<Option<Mat4>> {
    let Some(a) = struct_field(s, "Transform") else {
        return Ok(None);
    };
    let value = Value::Container(a.as_ref().clone());
    let (m, transpose) = if let Some(g) = super::registration::geo_of(e, &value) {
        match g.class() {
            "affine3d" | "rigid3d" => (super::registration::property(&g, "T")?, true),
            "affinetform3d" | "rigidtform3d" | "simtform3d" | "transltform3d" => {
                (super::registration::property(&g, "A")?, false)
            }
            other => {
                return Err(format!(
                    "niftiwrite: info.Transform must be a 3-D affine transformation, not a {other}"
                ));
            }
        }
    } else if let Array::Struct(t) = a.as_ref()
        && let Some(tt) = struct_field(t, "T")
    {
        (Value::Container(tt.as_ref().clone()), true)
    } else {
        (value, true)
    };
    let data = match &m {
        Value::Matrix(x) | Value::Container(Array::Numeric(x))
            if x.rows() == 4 && x.cols() == 4 =>
        {
            x.data().to_vec()
        }
        _ => return Err("niftiwrite: info.Transform must hold a 4-by-4 matrix T".into()),
    };
    let mut out = [[0.; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            // Column-major data: element (i, j) at j*4 + i.
            out[i][j] = if transpose {
                data[i * 4 + j]
            } else {
                data[j * 4 + i]
            };
        }
    }
    Ok(Some(out))
}

fn find_code(table: &[(i32, &str)], text: &str, what: &str) -> Result<i32> {
    table
        .iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(text))
        .map(|(c, _)| *c)
        .ok_or_else(|| {
            let names: Vec<_> = table.iter().map(|(_, n)| *n).collect();
            format!(
                "niftiwrite: info.{what} must be one of {}",
                names.join(", ")
            )
        })
}

/// Apply the niftiinfo fields (and raw fields not shown at the top level).
fn apply_info(
    e: &Engine,
    h: &mut Header,
    s: &StructArray,
    class: &str,
    dims: &[usize],
) -> Result<()> {
    if let Some(d) = info_text(e, s, "Datatype")?
        && d != class
    {
        return Err(format!(
            "niftiwrite: info.Datatype '{}' does not match the class of V ({class})",
            clip(&d)
        ));
    }
    if let Some(size) = info_num(e, s, "ImageSize")? {
        let mut want: Vec<usize> = size.iter().map(|&x| x.max(0.) as usize).collect();
        let mut have = dims.to_vec();
        while want.len() > 1 && want.last() == Some(&1) {
            want.pop();
        }
        while have.len() > 1 && have.last() == Some(&1) {
            have.pop();
        }
        if want != have {
            return Err(format!(
                "niftiwrite: info.ImageSize [{}] does not match the size of V [{}]",
                size.iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>()
                    .join(" "),
                dims.iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        if !size.is_empty() && size.len() <= 7 && size.len() >= have.len() {
            h.dim = [1; 8];
            h.dim[0] = size.len() as i64;
            for (k, &x) in size.iter().enumerate() {
                h.dim[k + 1] = x as i64;
            }
        }
    }
    let raw = match struct_field(s, "raw").map(|a| a.as_ref()) {
        Some(Array::Struct(r)) if r.len() == 1 => Some(r),
        _ => None,
    };
    if let Some(r) = raw {
        let one = |name: &str| info_scalar(e, r, name);
        if let Some(v) = one("intent_code")? {
            h.intent_code = v as i32;
        }
        for (k, n) in ["intent_p1", "intent_p2", "intent_p3"].iter().enumerate() {
            if let Some(v) = one(n)? {
                h.intent_p[k] = v;
            }
        }
        if let Some(v) = one("slice_start")? {
            h.slice_start = v as i64;
        }
        if let Some(v) = one("slice_end")? {
            h.slice_end = v as i64;
        }
        if let Some(v) = one("slice_duration")? {
            h.slice_duration = v;
        }
        if let Some(v) = one("qform_code")? {
            h.qform_code = v as i32;
        }
        if let Some(v) = one("sform_code")? {
            h.sform_code = v as i32;
        }
        for (k, n) in ["quatern_b", "quatern_c", "quatern_d"].iter().enumerate() {
            if let Some(v) = one(n)? {
                h.quatern[k] = v;
            }
        }
        for (k, n) in ["qoffset_x", "qoffset_y", "qoffset_z"].iter().enumerate() {
            if let Some(v) = one(n)? {
                h.qoffset[k] = v;
            }
        }
        for (k, n) in ["srow_x", "srow_y", "srow_z"].iter().enumerate() {
            if let Some(v) = info_num(e, r, n)? {
                if v.len() != 4 {
                    return Err(format!("niftiwrite: info.raw.{n} must have 4 elements"));
                }
                h.srow[k].copy_from_slice(&v);
            }
        }
        if let Some(t) = info_text(e, r, "aux_file")? {
            h.aux_file = t.into_bytes();
        }
        if let Some(t) = info_text(e, r, "intent_name")? {
            h.intent_name = t.into_bytes();
        }
    }
    if let Some(t) = info_text(e, s, "Description")? {
        if t.len() > 79 {
            return Err("niftiwrite: info.Description must be at most 79 characters".into());
        }
        h.descrip = t.into_bytes();
    }
    let nd = h.dim[0] as usize;
    if let Some(p) = info_num(e, s, "PixelDimensions")? {
        if p.len() != nd {
            return Err(format!(
                "niftiwrite: info.PixelDimensions must have {nd} elements, one per image dimension"
            ));
        }
        h.pixdim[1..=nd].copy_from_slice(&p);
    }
    if let Some(q) = info_scalar(e, s, "Qfactor")? {
        h.pixdim[0] = q;
    }
    let space = match info_text(e, s, "SpaceUnits")? {
        Some(t) => find_code(&header::SPACE_UNITS, &t, "SpaceUnits")?,
        None => h.xyzt_units & 7,
    };
    let time = match info_text(e, s, "TimeUnits")? {
        Some(t) => find_code(&header::TIME_UNITS, &t, "TimeUnits")?,
        None => h.xyzt_units & 0x38,
    };
    h.xyzt_units = space | time;
    if let Some(v) = info_scalar(e, s, "AdditiveOffset")? {
        h.scl_inter = v;
    }
    if let Some(v) = info_scalar(e, s, "MultiplicativeScaling")? {
        h.scl_slope = v;
    }
    if let Some(v) = info_scalar(e, s, "TimeOffset")? {
        h.toffset = v;
    }
    if let Some(t) = info_text(e, s, "SliceCode")? {
        h.slice_code = header::SLICE_CODES
            .iter()
            .position(|n| n.eq_ignore_ascii_case(&t))
            .ok_or_else(|| {
                format!(
                    "niftiwrite: info.SliceCode must be one of {}",
                    header::SLICE_CODES.join(", ")
                )
            })? as i32;
    }
    let mut dim_info = h.dim_info;
    for (shift, name) in [
        (0, "FrequencyDimension"),
        (2, "PhaseDimension"),
        (4, "SpatialDimension"),
    ] {
        if let Some(v) = info_scalar(e, s, name)? {
            if !(0. ..=3.).contains(&v) || v.fract() != 0. {
                return Err(format!("niftiwrite: info.{name} must be 0, 1, 2 or 3"));
            }
            dim_info = (dim_info & !(3 << shift)) | ((v as u8) << shift);
        }
    }
    h.dim_info = dim_info;
    if let Some(r) = info_num(e, s, "DisplayIntensityRange")? {
        if r.len() != 2 {
            return Err("niftiwrite: info.DisplayIntensityRange must be [min max]".into());
        }
        h.cal_min = r[0];
        h.cal_max = r[1];
    }
    let affine = info_affine(e, s)?;
    match info_text(e, s, "TransformName")?.as_deref() {
        Some(t) if t.eq_ignore_ascii_case("sform") => {
            if let Some(m) = affine {
                h.srow.copy_from_slice(&m[..3]);
            }
            if h.sform_code <= 0 {
                h.sform_code = 2;
            }
        }
        Some(t) if t.eq_ignore_ascii_case("qform") => {
            if let Some(m) = affine {
                let (q, off, qfac) = header::quaternion(&m);
                h.quatern = q;
                h.qoffset = off;
                h.pixdim[0] = qfac;
            }
            if h.qform_code <= 0 {
                h.qform_code = 1;
            }
            if raw.is_none() {
                h.sform_code = 0;
            }
        }
        Some(t) if t.eq_ignore_ascii_case("old") => {
            h.qform_code = 0;
            h.sform_code = 0;
        }
        Some(t) => {
            return Err(format!(
                "niftiwrite: info.TransformName must be 'Sform', 'Qform' or 'Old', not '{}'",
                clip(t)
            ));
        }
        None => {}
    }
    Ok(())
}

fn gzip(f: &str, data: &[u8]) -> Result<Vec<u8>> {
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(data).map_err(|err| format!("{f}: {err}"))?;
    z.finish().map_err(|err| format!("{f}: {err}"))
}

fn write(e: &Engine, a: &[Value]) -> Result<()> {
    const F: &str = "niftiwrite";
    if a.len() < 2 {
        return Err("niftiwrite: expected niftiwrite(V, filename), niftiwrite(V, filename, info) or name-value options".into());
    }
    let (class, complex, mut data, width) = voxels(e, &a[0])?;
    let name = filename(e, F, &a[1])?;
    let (info, rest) = match a.get(2) {
        Some(Value::Container(Array::Struct(s))) => (Some(s), &a[3..]),
        _ => (None, &a[2..]),
    };
    if let Some(s) = info
        && s.len() != 1
    {
        return Err("niftiwrite: INFO must be a scalar structure returned by niftiinfo".into());
    }
    let o = options(e, rest)?;
    let mut dims = a[0].dims().to_vec();
    while dims.len() > 2 && dims.last() == Some(&1) {
        dims.pop();
    }
    if dims.len() > 7 {
        return Err("niftiwrite: V can have at most 7 dimensions".into());
    }
    let (code, bitpix) = header::code_for(class, complex)
        .ok_or_else(|| format!("niftiwrite: V of class {class} cannot be written"))?;
    let info_version = match info
        .map(|s| info_text(e, s, "Version"))
        .transpose()?
        .flatten()
    {
        Some(v) if v.eq_ignore_ascii_case("nifti1") => Some(1),
        Some(v) if v.eq_ignore_ascii_case("nifti2") => Some(2),
        Some(v) => {
            return Err(format!(
                "niftiwrite: info.Version must be 'NIfTI1' or 'NIfTI2', not '{}'",
                clip(&v)
            ));
        }
        None => None,
    };
    let version = o.version.or(info_version).unwrap_or(1);
    let mut h = Header::new(version, &dims, code, bitpix);
    if let Some(s) = info {
        apply_info(e, &mut h, s, class, &dims)?;
    }
    if version == 1 && h.dim.iter().any(|&d| d > i64::from(i16::MAX)) {
        return Err(
            "niftiwrite: an image dimension exceeds 32767, the NIfTI-1 limit; use 'Version','NIfTI2'"
                .into(),
        );
    }
    let big = o.big.unwrap_or(false);
    let combined = o.combined.unwrap_or(true);
    let compressed = o.compressed.unwrap_or(false);
    h.big = big;
    h.pair = !combined;
    if big && width > 1 {
        for c in data.chunks_exact_mut(width) {
            c.reverse();
        }
    }
    e.check_cancel()?;
    let base = strip_ext(&name).to_owned();
    let gz = if compressed { ".gz" } else { "" };
    let save = |path: &str, bytes: Vec<u8>| -> Result<()> {
        let bytes = if compressed { gzip(F, &bytes)? } else { bytes };
        let p = e.file_path(path, "")?;
        crate::files::atomic_write_with_cancel(&p, &bytes, &e.cancel)
            .map_err(|err| format!("{F}: {err}"))
    };
    if combined {
        h.vox_offset = (if version == 1 {
            header::V1_OFFSET
        } else {
            header::V2_OFFSET
        }) as f64;
        let mut bytes = header::encode(&h);
        bytes
            .try_reserve_exact(data.len())
            .map_err(|_| format!("{F}: unable to allocate the file buffer"))?;
        bytes.extend_from_slice(&data);
        save(&format!("{base}.nii{gz}"), bytes)
    } else {
        h.vox_offset = 0.;
        save(&format!("{base}.hdr{gz}"), header::encode(&h))?;
        save(&format!("{base}.img{gz}"), data)
    }
}
