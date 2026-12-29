//! Clean-room NITF: public MathWorks function descriptions and MIL-STD-2500C
//! (1 May 2006), Appendix A tables A-1, A-3 and A-3(A). NITF 2.0 uses
//! MIL-STD-2500A's legacy security fields. No compressed image decoder.
#[cfg(not(target_arch = "wasm32"))]
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(not(target_arch = "wasm32"))]
use super::image_basic as basic;
use super::{Engine, Execution, Value};
use crate::Result;
#[cfg(not(target_arch = "wasm32"))]
use crate::{Array, CharacterRow, LogicalMatrix, Matrix, NumericClass, StructArray};

#[cfg(not(target_arch = "wasm32"))]
const MAX_METADATA: usize = 16 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const MAX_SUBHEADER: usize = 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const MAX_FILE: u64 = 4 * 1024 * 1024 * 1024;

pub fn handles(name: &str) -> bool {
    matches!(name, "isnitf" | "nitfinfo" | "nitfread" | "isdicom")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    _: &mut Execution,
) -> Result<Vec<Value>> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (e, name, a, count);
        return Err(super::browser::NO_FILES.into());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        e.check_cancel()?;
        if count > if name == "isnitf" { 2 } else { 1 } {
            return Err(format!("{name}: too many output arguments"));
        }
        if a.is_empty() || (name != "nitfread" && a.len() != 1) {
            return Err(format!(
                "{name}: expected {}",
                if name == "nitfread" {
                    "nitfread(filename[, idx][, 'PixelRegion', {rows, cols}])"
                } else {
                    "one filename argument"
                }
            ));
        }
        let (mut file, path, size) = open(e, name, &a[0])?;
        if name == "isnitf" {
            let b = read_at(e, &mut file, 0, size.min(9) as usize, size)?;
            let v = version(&b);
            let mut values = vec![Value::Logical(LogicalMatrix::scalar(v.is_some()))];
            if count == 2 {
                values.push(Value::Container(chars(e, v.unwrap_or("UNK"))?));
            }
            return Ok(values);
        }
        if name == "isdicom" {
            // The shared parser's production envelope requires Part 10's DICM
            // marker too; its parse() helper is cfg(test), with no raw reader.
            let yes = size >= 132 && read_at(e, &mut file, 128, 4, size)? == b"DICM";
            return Ok(vec![Value::Logical(LogicalMatrix::scalar(yes))]);
        }
        let h = header(e, &mut file, size)?;
        let v = if name == "nitfinfo" {
            info(e, &mut file, &path, size, &h)?
        } else {
            read(e, &mut file, size, &h, &a[1..])?
        };
        Ok(vec![v])
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn open(e: &Engine, f: &str, v: &Value) -> Result<(File, PathBuf, u64)> {
    let name = basic::text(e, v).filter(|x| !x.is_empty()).ok_or_else(|| {
        format!("{f}: filename must be a nonempty character vector or string scalar")
    })?;
    let path = e.files_read_path(&name, "")?;
    let stat =
        std::fs::metadata(&path).map_err(|err| format!("{f}: unable to open file: {err}"))?;
    if !stat.is_file() {
        return Err(format!("{f}: input must be a regular file"));
    }
    if stat.len() > MAX_FILE {
        return Err(format!("{f}: file exceeds the 4 GiB limit"));
    }
    let file = File::open(&path).map_err(|err| format!("{f}: unable to open file: {err}"))?;
    Ok((file, path, stat.len()))
}

#[cfg(not(target_arch = "wasm32"))]
fn budget(e: &Engine) -> usize {
    super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes())
}

#[cfg(not(target_arch = "wasm32"))]
fn read_at(e: &Engine, f: &mut File, at: u64, n: usize, size: u64) -> Result<Vec<u8>> {
    e.check_cancel()?;
    if at.checked_add(n as u64).is_none_or(|end| end > size) {
        return Err("NITF: truncated segment or offset outside file".into());
    }
    if n > budget(e) {
        return Err("NITF: workspace limit exceeded".into());
    }
    let mut b = Vec::new();
    b.try_reserve_exact(n)
        .map_err(|_| "NITF: unable to allocate read buffer")?;
    b.resize(n, 0);
    f.seek(SeekFrom::Start(at))
        .map_err(|x| format!("NITF: {x}"))?;
    for chunk in b.chunks_mut(65536) {
        e.check_cancel()?;
        f.read_exact(chunk)
            .map_err(|x| format!("NITF: truncated file: {x}"))?;
    }
    Ok(b)
}

#[cfg(not(target_arch = "wasm32"))]
fn version(b: &[u8]) -> Option<&'static str> {
    match b.get(..9)? {
        b"NITF02.00" => Some("2.0"),
        b"NITF02.10" => Some("2.1"),
        b"NSIF01.00" => Some("1.0"),
        _ => None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
enum Meta {
    Text(String),
    Number(usize),
    Bytes(Vec<u8>),
}
#[cfg(not(target_arch = "wasm32"))]
type Fields = Vec<(String, Meta)>;

#[cfg(not(target_arch = "wasm32"))]
struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
    fields: Fields,
}
#[cfg(not(target_arch = "wasm32"))]
impl<'a> Cursor<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self {
            b,
            pos: 0,
            fields: vec![],
        }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or("NITF: field length overflow")?;
        let b = self
            .b
            .get(self.pos..end)
            .ok_or("NITF: truncated header field")?;
        self.pos = end;
        Ok(b)
    }
    fn text(&mut self, code: &str, name: &str, n: usize) -> Result<String> {
        // BCS/ECS fields contain byte character codes, not UTF-8 sequences.
        let s = self
            .take(n)?
            .iter()
            .map(|&b| char::from(b))
            .collect::<String>();
        let s = s.trim_end_matches(' ').to_owned();
        self.fields.push((code.into(), Meta::Text(s.clone())));
        if code != name {
            self.fields.push((name.into(), Meta::Text(s.clone())));
        }
        Ok(s)
    }
    fn number(&mut self, code: &str, name: &str, n: usize) -> Result<usize> {
        let s = self.text(code, code, n)?;
        if s.len() != n || !s.bytes().all(|x| x.is_ascii_digit()) {
            return Err(format!("NITF: invalid numeric field {code}"));
        }
        let v = s
            .parse::<usize>()
            .map_err(|_| format!("NITF: invalid numeric field {code}"))?;
        if name != code {
            self.fields.push((name.into(), Meta::Number(v)));
        }
        Ok(v)
    }
    fn extension(&mut self, code: &str, name: &str) -> Result<()> {
        let n = self.number(code, name, 5)?;
        if n != 0 {
            if n < 3 {
                return Err(format!(
                    "NITF: invalid {code}, must include 3-byte overflow field"
                ));
            }
            let b = self.take(n)?.to_vec();
            self.fields.push((format!("{name}Data"), Meta::Bytes(b)));
        }
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn security(p: &mut Cursor<'_>, prefix: &str, old: bool) -> Result<()> {
    let table: &[(&str, usize)] = if old {
        &[
            ("CLAS", 1),
            ("CODE", 40),
            ("CTLH", 40),
            ("REL", 40),
            ("CAUT", 20),
            ("CTLN", 20),
            ("DWNG", 6),
        ]
    } else {
        &[
            ("CLAS", 1),
            ("CLSY", 2),
            ("CODE", 11),
            ("CTLH", 2),
            ("REL", 20),
            ("DCTP", 2),
            ("DCDT", 8),
            ("DCXM", 4),
            ("DG", 1),
            ("DGDT", 8),
            ("CLTX", 43),
            ("CATP", 1),
            ("CAUT", 40),
            ("CRSN", 1),
            ("SRDT", 8),
            ("CTLN", 15),
        ]
    };
    for &(suffix, n) in table {
        let code = format!("{prefix}{suffix}");
        let s = p.text(&code, &code, n)?;
        if old && suffix == "DWNG" && s == "999998" {
            let code = format!("{prefix}DEVT");
            p.text(&code, &code, 40)?;
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn prefix(p: &mut Cursor<'_>) -> Result<(bool, usize, usize)> {
    if version(p.b).is_none() {
        return Err("NITF: unsupported FHDR/FVER (expected NITF 2.0/2.1 or NSIF 1.0)".into());
    }
    let old = &p.b[..9] == b"NITF02.00";
    for (c, n, w) in [
        ("FHDR", "FileProfileName", 4),
        ("FVER", "FileVersion", 5),
        ("CLEVEL", "ComplexityLevel", 2),
        ("STYPE", "StandardType", 4),
        ("OSTAID", "OriginatingStationID", 10),
        ("FDT", "FileDateTime", 14),
        ("FTITLE", "FileTitle", 80),
    ] {
        p.text(c, n, w)?;
    }
    security(p, "FS", old)?;
    p.number("FSCOP", "FileCopyNumber", 5)?;
    p.number("FSCPYS", "FileNumberOfCopies", 5)?;
    p.text("ENCRYP", "Encryption", 1)?;
    if !old {
        let b = p.take(3)?.to_vec();
        p.fields
            .push(("FileBackgroundColor".into(), Meta::Bytes(b)));
    }
    p.text("ONAME", "OriginatorsName", if old { 27 } else { 24 })?;
    p.text("OPHONE", "OriginatorsPhoneNumber", 18)?;
    let fl = p.number("FL", "FileLength", 12)?;
    let hl = p.number("HL", "FileHeaderLength", 6)?;
    Ok((old, fl, hl))
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
struct Segment {
    kind: usize,
    sub: usize,
    len: usize,
    offset: u64,
}
#[cfg(not(target_arch = "wasm32"))]
struct Header {
    old: bool,
    length: usize,
    fields: Fields,
    segments: Vec<Segment>,
}

#[cfg(not(target_arch = "wasm32"))]
fn header(e: &Engine, file: &mut File, size: u64) -> Result<Header> {
    let b = read_at(e, file, 0, size.min(400) as usize, size)?;
    let (_, _, hl) = prefix(&mut Cursor::new(&b))?;
    if !(360..=MAX_SUBHEADER).contains(&hl) {
        return Err("NITF: invalid file header length HL".into());
    }
    if hl.saturating_mul(32) > budget(e) {
        return Err("NITF: header metadata exceeds workspace limit".into());
    }
    let b = read_at(e, file, 0, hl, size)?;
    let mut p = Cursor::new(&b);
    let (old, fl, _) = prefix(&mut p)?;
    if fl as u64 != size {
        return Err("NITF: FL file length does not match actual file size".into());
    }
    let mut segments = vec![];
    let mut offset = hl as u64;
    for (kind, code, name, sw, lw) in [
        (0, "NUMI", "NumberOfImageSegments", 6, 10),
        (1, "NUMS", "NumberOfGraphicSegments", 4, 6),
        (2, "NUMX", "NumberOfLabelSegments", 4, 3),
        (3, "NUMT", "NumberOfTextSegments", 4, 5),
        (4, "NUMDES", "NumberOfDataExtensionSegments", 4, 9),
        (5, "NUMRES", "NumberOfReservedExtensionSegments", 4, 7),
    ] {
        let n = p.number(code, name, 3)?;
        if kind == 2 && !old && n != 0 {
            return Err("NITF: NUMX reserved field must be zero".into());
        }
        for _ in 0..n {
            // Repeating lengths live on segment records, avoiding duplicate struct fields.
            let mut length = |w: usize| -> Result<usize> {
                let b = p.take(w)?;
                if !b.iter().all(u8::is_ascii_digit) {
                    return Err("NITF: invalid segment length".into());
                }
                std::str::from_utf8(b)
                    .unwrap()
                    .parse()
                    .map_err(|_| "NITF: segment length overflow".into())
            };
            let sub = length(sw)?;
            let len = length(lw)?;
            if sub == 0 || sub > MAX_SUBHEADER {
                return Err("NITF: invalid segment subheader length".into());
            }
            let end = offset
                .checked_add(sub as u64)
                .and_then(|v| v.checked_add(len as u64))
                .ok_or("NITF: segment length overflow")?;
            if end > size {
                return Err("NITF: segment lengths extend beyond file".into());
            }
            segments.push(Segment {
                kind,
                sub,
                len,
                offset,
            });
            offset = end;
        }
    }
    p.extension("UDHDL", "UserDefinedHeaderLength")?;
    p.extension("XHDL", "ExtendedHeaderLength")?;
    if p.pos != hl || offset != size {
        return Err("NITF: inconsistent header or segment lengths".into());
    }
    Ok(Header {
        old,
        length: hl,
        fields: p.fields,
        segments,
    })
}

#[cfg(not(target_arch = "wasm32"))]
struct Image {
    fields: Fields,
    bands: Vec<Fields>,
    rows: usize,
    cols: usize,
    nb: usize,
    pv: String,
    ic: String,
    mode: String,
    bits: usize,
    abpp: usize,
    left: bool,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
}

#[cfg(not(target_arch = "wasm32"))]
fn image(e: &Engine, file: &mut File, size: u64, s: &Segment, old: bool) -> Result<Image> {
    if s.sub.saturating_mul(32) > budget(e) {
        return Err("NITF: image metadata exceeds workspace limit".into());
    }
    let b = read_at(e, file, s.offset, s.sub, size)?;
    let mut p = Cursor::new(&b);
    if p.text("IM", "FilePartType", 2)? != "IM" {
        return Err("NITF: invalid image subheader IM marker".into());
    }
    for (c, n, w) in [
        ("IID1", "ImageIdentifier1", 10),
        ("IDATIM", "ImageDateTime", 14),
        ("TGTID", "TargetIdentifier", 17),
        ("IID2", "ImageIdentifier2", 80),
    ] {
        p.text(c, n, w)?;
    }
    security(&mut p, "IS", old)?;
    p.text("ENCRYP", "Encryption", 1)?;
    p.text("ISORCE", "ImageSource", 42)?;
    let rows = p.number("NROWS", "NumberOfRows", 8)?;
    let cols = p.number("NCOLS", "NumberOfColumns", 8)?;
    let pv = p.text("PVTYPE", "PixelValueType", 3)?;
    p.text("IREP", "ImageRepresentation", 8)?;
    p.text("ICAT", "ImageCategory", 8)?;
    let abpp = p.number("ABPP", "ActualBitsPerPixel", 2)?;
    let just = p.text("PJUST", "PixelJustification", 1)?;
    let coords = p.text("ICORDS", "ImageCoordinateRepresentation", 1)?;
    if !(coords.is_empty() || old && coords == "N") {
        p.text("IGEOLO", "ImageGeographicLocation", 60)?;
    }
    let comments = p.number("NICOM", "NumberOfImageComments", 1)?;
    let mut comment = String::new();
    for _ in 0..comments {
        comment.extend(p.take(80)?.iter().map(|&b| char::from(b)));
    }
    p.fields.push((
        "ImageComments".into(),
        Meta::Text(comment.trim_end_matches(' ').into()),
    ));
    let ic = p.text("IC", "ImageCompression", 2)?;
    if ic != "NC" && ic != "NM" {
        p.text("COMRAT", "CompressionRate", 4)?;
    }
    let nb0 = p.number("NBANDS", "NBANDS", 1)?;
    let nb = if nb0 == 0 && !old {
        p.number("XBANDS", "XBANDS", 5)?
    } else {
        nb0
    };
    if nb == 0 || nb > 4096 {
        return Err("NITF: invalid or excessive number of image bands (limit 4096)".into());
    }
    p.fields.push(("NumberOfBands".into(), Meta::Number(nb)));
    let mut bands = vec![];
    for _ in 0..nb {
        e.check_cancel()?;
        let mut band = Cursor::new(&b[p.pos..]);
        for (c, n, w) in [
            ("IREPBAND", "BandRepresentation", 2),
            ("ISUBCAT", "BandSubcategory", 6),
            ("IFC", "BandFilterCondition", 1),
            ("IMFLT", "BandFilterCode", 3),
        ] {
            band.text(c, n, w)?;
        }
        let nl = band.number("NLUTS", "NumberOfLookupTables", 1)?;
        let entries = if nl == 0 {
            0
        } else {
            band.number("NELUTS", "NumberOfLookupTableEntries", 5)?
        };
        let lut = band.take(nl * entries)?.to_vec();
        band.fields.push(("LookupTables".into(), Meta::Bytes(lut)));
        p.pos += band.pos;
        bands.push(band.fields);
    }
    p.text("ISYNC", "ImageSyncCode", 1)?;
    let mode = p.text("IMODE", "ImageMode", 1)?;
    let bx = p.number("NBPR", "NumberOfBlocksPerRow", 4)?;
    let by = p.number("NBPC", "NumberOfBlocksPerColumn", 4)?;
    let mut bw = p.number("NPPBH", "NumberOfPixelsPerBlockHorizontal", 4)?;
    let mut bh = p.number("NPPBV", "NumberOfPixelsPerBlockVertical", 4)?;
    let bits = p.number("NBPP", "NumberOfBitsPerPixel", 2)?;
    p.number("IDLVL", "ImageDisplayLevel", 3)?;
    p.number("IALVL", "ImageAttachmentLevel", 3)?;
    p.text("ILOC", "ImageLocation", 10)?;
    p.text("IMAG", "ImageMagnification", 4)?;
    p.extension("UDIDL", "UserDefinedImageDataLength")?;
    p.extension("IXSHDL", "ImageExtendedSubheaderDataLength")?;
    if p.pos != b.len() {
        return Err("NITF: inconsistent image subheader length".into());
    }
    if bw == 0 && bx == 1 {
        bw = cols;
    }
    if bh == 0 && by == 1 {
        bh = rows;
    }
    if rows == 0
        || cols == 0
        || bx == 0
        || by == 0
        || bw == 0
        || bh == 0
        || bx.checked_mul(bw).is_none_or(|v| v < cols)
        || by.checked_mul(bh).is_none_or(|v| v < rows)
    {
        return Err("NITF: invalid image dimensions or block geometry".into());
    }
    Ok(Image {
        fields: p.fields,
        bands,
        rows,
        cols,
        nb,
        pv,
        ic,
        mode,
        bits,
        abpp,
        left: just == "L",
        bx,
        by,
        bw,
        bh,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn chars(e: &Engine, s: &str) -> Result<Array> {
    Ok(Array::Character(CharacterRow::from_text(s, &e.cancel)?))
}
#[cfg(not(target_arch = "wasm32"))]
fn number(n: usize) -> Array {
    Array::Numeric(Matrix::scalar(n as f64))
}
#[cfg(not(target_arch = "wasm32"))]
fn structure(e: &Engine, records: Vec<Vec<(String, Array)>>) -> Result<Array> {
    let mut names = vec![];
    for r in &records {
        for (n, _) in r {
            if !names.contains(n) {
                names.push(n.clone());
            }
        }
    }
    let mut slots = vec![];
    for r in &records {
        for n in &names {
            slots.push(Arc::new(
                r.iter()
                    .find(|(k, _)| k == n)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_else(|| {
                        Array::Numeric(Matrix::from_column_vec(0, 0, vec![]).unwrap())
                    }),
            ));
        }
    }
    Ok(Array::Struct(StructArray::from_slots(
        1,
        records.len(),
        names,
        slots,
        &e.cancel,
    )?))
}
#[cfg(not(target_arch = "wasm32"))]
fn project(e: &Engine, fields: &Fields) -> Result<Vec<(String, Array)>> {
    fields
        .iter()
        .map(|(n, v)| {
            Ok((
                n.clone(),
                match v {
                    Meta::Text(s) => chars(e, s)?,
                    Meta::Number(x) => number(*x),
                    Meta::Bytes(b) => Array::Typed(crate::TypedArray::from_reals(
                        NumericClass::Uint8,
                        1,
                        b.len(),
                        b.iter().map(|&x| x as f64),
                    )?),
                },
            ))
        })
        .collect()
}
#[cfg(not(target_arch = "wasm32"))]
fn segment_fields(s: &Segment) -> Vec<(String, Array)> {
    vec![
        ("SubheaderLength".into(), number(s.sub)),
        ("DataLength".into(), number(s.len)),
        ("SubheaderOffset".into(), number(s.offset as usize)),
        ("DataOffset".into(), number(s.offset as usize + s.sub)),
    ]
}

#[cfg(not(target_arch = "wasm32"))]
fn info(e: &Engine, file: &mut File, path: &Path, size: u64, h: &Header) -> Result<Value> {
    // Projection can expand ASCII fields into UTF-16 + struct slots. Charge a
    // conservative factor before retaining any segment metadata.
    let total = h
        .segments
        .iter()
        .try_fold(h.length + 4096, |a, s| {
            a.checked_add(if s.kind == 0 { s.sub } else { 256 })
        })
        .ok_or("nitfinfo: metadata length overflow")?;
    if total > MAX_METADATA || total.saturating_mul(32) > budget(e) {
        return Err("nitfinfo: metadata exceeds workspace limit".into());
    }
    let mut top = project(e, &h.fields)?;
    top.extend([
        (
            "Filename".into(),
            chars(e, &super::env_files::envx_path_text(path))?,
        ),
        ("FileSize".into(), number(size as usize)),
        (
            "Format".into(),
            chars(
                e,
                if h.old {
                    "NITF"
                } else {
                    if h.fields
                        .iter()
                        .any(|(n, v)| n == "FHDR" && matches!(v,Meta::Text(t) if t == "NSIF"))
                    {
                        "NSIF"
                    } else {
                        "NITF"
                    }
                },
            )?,
        ),
        (
            "FormatVersion".into(),
            chars(
                e,
                if h.old {
                    "2.0"
                } else {
                    if h.fields
                        .iter()
                        .any(|(n, v)| n == "FHDR" && matches!(v,Meta::Text(t) if t == "NSIF"))
                    {
                        "1.0"
                    } else {
                        "2.1"
                    }
                },
            )?,
        ),
        (
            "FileHeaderMetadata".into(),
            structure(e, vec![project(e, &h.fields)?])?,
        ),
    ]);
    for (kind, name) in [
        (0, "ImageSubheaderMetadata"),
        (1, "GraphicsSubheaderMetadata"),
        (2, "LabelSubheaderMetadata"),
        (3, "TextSubheaderMetadata"),
        (4, "DataExtensionSubheaderMetadata"),
        (5, "ReservedExtensionSubheaderMetadata"),
    ] {
        let mut records = vec![];
        for s in h.segments.iter().filter(|s| s.kind == kind) {
            e.check_cancel()?;
            let mut fields = segment_fields(s);
            if kind == 0 {
                let im = image(e, file, size, s, h.old)?;
                fields.extend(project(e, &im.fields)?);
                let bs = im
                    .bands
                    .iter()
                    .map(|b| project(e, b))
                    .collect::<Result<Vec<_>>>()?;
                fields.push(("BandMetadata".into(), structure(e, bs)?));
            }
            records.push(fields);
        }
        top.push((name.into(), structure(e, records)?));
    }
    Ok(Value::Container(structure(e, vec![top])?))
}

#[cfg(not(target_arch = "wasm32"))]
fn reals(v: &Value) -> Result<Vec<f64>> {
    match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => Ok(m.data().to_vec()),
        Value::Container(Array::Typed(t)) => t.to_f64_vec(),
        _ => Err("nitfread: index and PixelRegion coordinates must be numeric".into()),
    }
}
#[cfg(not(target_arch = "wasm32"))]
fn index(v: &Value) -> Result<usize> {
    if v.dims().iter().product::<usize>() != 1 {
        return Err("nitfread: idx must be a positive integer image index".into());
    }
    let x = reals(v)?;
    if x.len() != 1 || !x[0].is_finite() || x[0] < 1. || x[0].fract() != 0. || x[0] > 999. {
        return Err("nitfread: idx must be a positive integer image index".into());
    }
    Ok(x[0] as usize - 1)
}
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
struct Region {
    start: usize,
    step: usize,
    len: usize,
}
#[cfg(not(target_arch = "wasm32"))]
fn region(v: &Array, end: usize) -> Result<Region> {
    if !matches!(v.len(), 2 | 3) || v.dims().iter().filter(|&&n| n > 1).count() > 1 {
        return Err("nitfread: PixelRegion requires [start stop] or [start increment stop] vectors of positive integers".into());
    }
    let v = Value::Container(v.clone());
    let x = match &v {
        Value::Container(Array::Numeric(m)) => m.data().to_vec(),
        _ => reals(&v)?,
    };
    if !matches!(x.len(), 2 | 3)
        || x.iter()
            .any(|x| !x.is_finite() || *x < 1. || x.fract() != 0. || *x > usize::MAX as f64)
        || v.dims().iter().filter(|&&x| x > 1).count() > 1
    {
        return Err("nitfread: PixelRegion requires [start stop] or [start increment stop] vectors of positive integers".into());
    }
    let start = x[0] as usize;
    let stop = x[x.len() - 1] as usize;
    let step = if x.len() == 3 { x[1] as usize } else { 1 };
    if start > stop || stop > end {
        return Err("nitfread: PixelRegion lies outside the image".into());
    }
    Ok(Region {
        start: start - 1,
        step,
        len: (stop - start) / step + 1,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn read(e: &Engine, file: &mut File, size: u64, h: &Header, args: &[Value]) -> Result<Value> {
    let mut a = args;
    let mut idx = 0;
    if let Some(v) = a.first()
        && basic::text(e, v).is_none()
    {
        idx = index(v)?;
        a = &a[1..];
    }
    let s = h
        .segments
        .iter()
        .filter(|s| s.kind == 0)
        .nth(idx)
        .ok_or("nitfread: idx exceeds the number of image segments")?;
    let im = image(e, file, size, s, h.old)?;
    if im.ic != "NC" && im.ic != "NM" {
        return Err(format!(
            "nitfread: compressed image IC={} is not supported",
            im.ic
        ));
    }
    if !matches!(im.mode.as_str(), "B" | "P" | "R" | "S") {
        return Err(format!("nitfread: unsupported IMODE={}", im.mode));
    }
    let kind = match (im.pv.as_str(), im.bits) {
        ("B", 1) | ("INT", 1) => basic::Kind::Logical,
        ("INT", 8) => basic::Kind::Typed(NumericClass::Uint8),
        ("INT", 16) => basic::Kind::Typed(NumericClass::Uint16),
        ("INT", 32) => basic::Kind::Typed(NumericClass::Uint32),
        ("SI", 8) => basic::Kind::Typed(NumericClass::Int8),
        ("SI", 16) => basic::Kind::Typed(NumericClass::Int16),
        ("SI", 32) => basic::Kind::Typed(NumericClass::Int32),
        ("R", 32) => basic::Kind::Typed(NumericClass::Single),
        _ => {
            return Err(format!(
                "nitfread: unsupported PVTYPE={} with NBPP={}",
                im.pv, im.bits
            ));
        }
    };
    if im.abpp == 0 || im.abpp > im.bits || im.pv == "R" && im.abpp != 32 {
        return Err("nitfread: invalid ABPP for NBPP/PVTYPE".into());
    }
    let (mut rows, mut cols) = (
        Region {
            start: 0,
            step: 1,
            len: im.rows,
        },
        Region {
            start: 0,
            step: 1,
            len: im.cols,
        },
    );
    if !a.is_empty() {
        let [key, Value::Container(Array::Cell(c))] = a else {
            return Err("nitfread: expected 'PixelRegion', {rows, cols}".into());
        };
        if !basic::text(e, key).is_some_and(|k| k.eq_ignore_ascii_case("PixelRegion")) {
            return Err("nitfread: unknown option (expected PixelRegion)".into());
        }
        if c.rows() != 1 || c.cols() != 2 {
            return Err("nitfread: PixelRegion must be a 1-by-2 cell array".into());
        }
        rows = region(c.get_linear(0)?.as_ref(), im.rows)?;
        cols = region(c.get_linear(1)?.as_ref(), im.cols)?;
    }
    let n = rows
        .len
        .checked_mul(cols.len)
        .and_then(|n| n.checked_mul(im.nb))
        .ok_or("nitfread: output dimensions overflow")?;
    Matrix::checked_len(
        rows.len,
        cols.len
            .checked_mul(im.nb)
            .ok_or("nitfread: output dimensions overflow")?,
    )?;
    let block_pixels = im
        .bw
        .checked_mul(im.bh)
        .ok_or("nitfread: block dimensions overflow")?;
    let per_block = block_pixels
        .checked_mul(if im.mode == "S" { 1 } else { im.nb })
        .ok_or("nitfread: block dimensions overflow")?;
    let block_bytes = per_block
        .checked_mul(im.bits)
        .and_then(|v| v.checked_add(7))
        .ok_or("nitfread: block size overflow")?
        / 8;
    let mask_count = im
        .bx
        .checked_mul(im.by)
        .and_then(|n| n.checked_mul(if im.mode == "S" { im.nb } else { 1 }))
        .ok_or("nitfread: block count overflow")?;
    if n.saturating_mul(16)
        .saturating_add(block_bytes)
        .saturating_add(if im.ic == "NM" {
            mask_count.saturating_mul(16)
        } else {
            0
        })
        .saturating_add(h.length.saturating_add(s.sub).saturating_mul(32))
        > budget(e)
    {
        return Err("nitfread: workspace limit exceeded by image output, block or mask".into());
    }
    let base = s.offset + s.sub as u64;
    let (data_start, offsets, pad) = mask(e, file, size, s, &im, mask_count, block_bytes)?;
    let mut values = vec![0.; n];
    // One block buffer is reused across bands/columns. Scan blocks in physical
    // order, keeping large regions linear and avoiding a syscall per pixel.
    let planes = if im.mode == "S" { im.nb } else { 1 };
    for plane in 0..planes {
        for by in 0..im.by {
            let r0 = by * im.bh;
            let rr = selected(rows, r0, im.bh);
            if rr.0 == rr.1 {
                continue;
            }
            for bx in 0..im.bx {
                e.check_cancel()?;
                let c0 = bx * im.bw;
                let cc = selected(cols, c0, im.bw);
                if cc.0 == cc.1 {
                    continue;
                }
                let block = plane * im.bx * im.by + by * im.bx + bx;
                let offset = offsets
                    .as_ref()
                    .map_or(Some(block as u64 * block_bytes as u64), |v| {
                        (v[block] != u32::MAX).then_some(v[block] as u64)
                    });
                let bytes = if let Some(offset) = offset {
                    let at = data_start
                        .checked_add(offset)
                        .ok_or("nitfread: block offset overflow")?;
                    if at
                        .checked_add(block_bytes as u64)
                        .is_none_or(|end| end > base + s.len as u64)
                    {
                        return Err(
                            "nitfread: truncated image block or invalid block mask offset".into(),
                        );
                    }
                    Some(read_at(e, file, at, block_bytes, size)?)
                } else {
                    None
                };
                let (first, last) = if im.mode == "S" {
                    (plane, plane + 1)
                } else {
                    (0, im.nb)
                };
                for band in first..last {
                    for oc in cc.0..cc.1 {
                        e.check_cancel()?;
                        let col = cols.start + oc * cols.step - c0;
                        for orow in rr.0..rr.1 {
                            if orow & 4095 == 0 {
                                e.check_cancel()?;
                            }
                            let row = rows.start + orow * rows.step - r0;
                            let sample = match im.mode.as_str() {
                                "P" => (row * im.bw + col) * im.nb + band,
                                "R" => (row * im.nb + band) * im.bw + col,
                                "B" => band * block_pixels + row * im.bw + col,
                                _ => row * im.bw + col,
                            };
                            values[orow + rows.len * (oc + cols.len * band)] =
                                bytes.as_ref().map_or(pad, |b| pixel(b, sample, &im));
                        }
                    }
                }
            }
        }
    }
    super::image_color::store(e, &[rows.len, cols.len, im.nb], values, kind)
}

// Half-open output-index range whose selected coordinates fall in this block.
#[cfg(not(target_arch = "wasm32"))]
fn selected(r: Region, start: usize, width: usize) -> (usize, usize) {
    let lo = start.saturating_sub(r.start).div_ceil(r.step).min(r.len);
    let hi = (start + width)
        .saturating_sub(r.start)
        .div_ceil(r.step)
        .min(r.len);
    (lo, hi)
}

#[cfg(not(target_arch = "wasm32"))]
fn pixel(b: &[u8], sample: usize, im: &Image) -> f64 {
    let mut x = match im.bits {
        1 => ((b[sample / 8] >> (7 - sample % 8)) & 1) as u32,
        8 => b[sample] as u32,
        16 => u16::from_be_bytes(b[2 * sample..2 * sample + 2].try_into().unwrap()) as u32,
        _ => u32::from_be_bytes(b[4 * sample..4 * sample + 4].try_into().unwrap()),
    };
    if im.pv == "R" {
        return f32::from_bits(x) as f64;
    }
    if im.left {
        x >>= im.bits - im.abpp;
    }
    if im.abpp < 32 {
        x &= (1u32 << im.abpp) - 1;
    }
    if im.pv == "SI" {
        ((x as i32) << (32 - im.abpp) >> (32 - im.abpp)) as f64
    } else {
        x as f64
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn mask(
    e: &Engine,
    file: &mut File,
    size: u64,
    s: &Segment,
    im: &Image,
    count: usize,
    block_bytes: usize,
) -> Result<(u64, Option<Vec<u32>>, f64)> {
    let base = s.offset + s.sub as u64;
    if im.ic == "NC" {
        if (count as u64)
            .checked_mul(block_bytes as u64)
            .is_none_or(|n| n > s.len as u64)
        {
            return Err("nitfread: truncated image data".into());
        }
        return Ok((base, None, 0.));
    }
    if s.len < 10 {
        return Err("nitfread: truncated NM image data mask".into());
    }
    let head = read_at(e, file, base, 10, size)?;
    let off = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
    let bm = u16::from_be_bytes(head[4..6].try_into().unwrap()) as usize;
    let tm = u16::from_be_bytes(head[6..8].try_into().unwrap()) as usize;
    let pad_bits = u16::from_be_bytes(head[8..10].try_into().unwrap()) as usize;
    if !matches!(bm, 0 | 4) || !matches!(tm, 0 | 4) || pad_bits != 0 && pad_bits != im.bits {
        return Err("nitfread: invalid NM mask record or pad code length".into());
    }
    let need = 10usize
        .checked_add(pad_bits.div_ceil(8))
        .and_then(|n| n.checked_add(count.checked_mul(bm + tm)?))
        .ok_or("nitfread: NM mask length overflow")?;
    if need > off || off > s.len || need > MAX_METADATA || need > budget(e) / 2 {
        return Err("nitfread: invalid IMDATOFF or excessive NM mask length".into());
    }
    let data = read_at(e, file, base, need, size)?;
    let pad = if pad_bits == 0 {
        0.
    } else {
        pixel(&data[10..10 + pad_bits.div_ceil(8)], 0, im)
    };
    let at = 10 + pad_bits.div_ceil(8);
    let offsets = if bm == 0 {
        None
    } else {
        Some(
            data[at..at + count * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| u32::from_be_bytes(*b))
                .collect(),
        )
    };
    if bm == 0 && (count as u64 * block_bytes as u64) > s.len as u64 - off as u64 {
        return Err("nitfread: truncated NM image blocks".into());
    }
    Ok((base + off as u64, offsets, pad))
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_nitf` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_nitf, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_nitf::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_nitf::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
