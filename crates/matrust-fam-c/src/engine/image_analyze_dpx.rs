//! Analyze 7.5 (.hdr/.img, 348-byte header) and SMPTE 268M DPX readers:
//! analyze75info, analyze75read, dpxinfo, dpxread. Pure byte parsing; the
//! files_more adapter resolves paths, dates and budgets.
use super::Value;
use crate::typed_array::{NumericClass, TypedArray};
use crate::{Array, CellArray, Matrix, Result};
use std::sync::{Arc, atomic::AtomicBool};

pub(super) type Fields = Vec<(String, Value)>;

fn num(v: f64) -> Value {
    Value::Matrix(Matrix::scalar(v))
}
fn row(values: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        1,
        values.len(),
        values,
    )?))
}
fn text(v: impl Into<String>) -> Value {
    Value::Text(v.into())
}
fn cell_row(values: Vec<String>, cancel: &AtomicBool) -> Result<Value> {
    let slots = values
        .into_iter()
        .map(|s| Value::Text(s).array(cancel).map(Arc::new))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        1,
        slots.len(),
        slots,
        cancel,
    )?)))
}
/// Fixed-size text: up to the first NUL, trailing blanks removed, Latin-1.
fn latin1(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let text: String = bytes[..end].iter().map(|&b| char::from(b)).collect();
    text.trim_end_matches(' ').to_owned()
}

struct Reader<'a> {
    bytes: &'a [u8],
    little: bool,
}
impl Reader<'_> {
    fn u8(&self, at: usize) -> u8 {
        self.bytes[at]
    }
    fn u16(&self, at: usize) -> u16 {
        let b = [self.bytes[at], self.bytes[at + 1]];
        if self.little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        }
    }
    fn i16(&self, at: usize) -> i16 {
        self.u16(at) as i16
    }
    fn u32(&self, at: usize) -> u32 {
        let b: [u8; 4] = self.bytes[at..at + 4].try_into().expect("4 bytes");
        if self.little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        }
    }
    fn i32(&self, at: usize) -> i32 {
        self.u32(at) as i32
    }
    fn f32(&self, at: usize) -> f64 {
        f64::from(f32::from_bits(self.u32(at)))
    }
    fn text(&self, at: usize, len: usize) -> String {
        latin1(&self.bytes[at..at + len])
    }
}

// ------------------------------------------------------------------ Analyze 7.5

pub(super) const ANALYZE_HEADER: usize = 348;

/// Parsed header (Analyze 7.5 dbh.h layout: header_key 0..40,
/// image_dimension 40..148, data_history 148..348).
pub(super) struct AnalyzeHeader {
    bytes: Vec<u8>,
    pub(super) little: bool,
    pub(super) dims: Vec<usize>,
    pub(super) datatype: i16,
    pub(super) vox_offset: f64,
}

/// `forced`: Some(true) little endian, Some(false) big endian, None detects it
/// from sizeof_hdr = 348.
pub(super) fn analyze_header(bytes: &[u8], forced: Option<bool>) -> Result<AnalyzeHeader> {
    if bytes.len() < ANALYZE_HEADER {
        return Err(
            "analyze75info: header file is shorter than the 348-byte Analyze 7.5 header".into(),
        );
    }
    let bytes = bytes[..ANALYZE_HEADER].to_vec();
    let size = |little| {
        Reader {
            bytes: &bytes,
            little,
        }
        .i32(0)
    };
    let little = match forced {
        Some(little) => little,
        None if size(true) == 348 => true,
        None if size(false) == 348 => false,
        None => {
            return Err("analyze75info: not an Analyze 7.5 header (sizeof_hdr is not 348 in either byte order)".into());
        }
    };
    let r = Reader {
        bytes: &bytes,
        little,
    };
    let rank = r.i16(40);
    if !(1..=7).contains(&rank) {
        return Err(format!(
            "analyze75info: invalid number of dimensions {rank} (expected 1 to 7)"
        ));
    }
    let mut dims = Vec::new();
    for k in 1..=rank as usize {
        let d = r.i16(40 + 2 * k);
        if d < 1 {
            return Err(format!("analyze75info: invalid dimension {k} size {d}"));
        }
        dims.push(d as usize);
    }
    let datatype = r.i16(70);
    let vox_offset = r.f32(108);
    Ok(AnalyzeHeader {
        little,
        dims,
        datatype,
        vox_offset,
        bytes,
    })
}

fn analyze_type_name(code: i16) -> &'static str {
    match code {
        0 => "DT_UNKNOWN",
        1 => "DT_BINARY",
        2 => "DT_UNSIGNED_CHAR",
        4 => "DT_SIGNED_SHORT",
        8 => "DT_SIGNED_INT",
        16 => "DT_FLOAT",
        32 => "DT_COMPLEX",
        64 => "DT_DOUBLE",
        128 => "DT_RGB",
        255 => "DT_ALL",
        _ => "DT_UNKNOWN",
    }
}

fn analyze_orientation(code: u8) -> &'static str {
    // Binary codes per dbh.h; ASCII digits accepted from writers that store text.
    match code {
        0 | b'0' => "Transverse unflipped",
        1 | b'1' => "Coronal unflipped",
        2 | b'2' => "Sagittal unflipped",
        3 | b'3' => "Transverse flipped",
        4 | b'4' => "Coronal flipped",
        5 | b'5' => "Sagittal flipped",
        _ => "Orientation unavailable",
    }
}

pub(super) fn analyze_info(
    h: &AnalyzeHeader,
    filename: String,
    date: Value,
    hdr_size: u64,
    img_size: f64,
) -> Result<Fields> {
    let r = Reader {
        bytes: &h.bytes,
        little: h.little,
    };
    let rank = h.dims.len();
    let pixdim: Vec<f64> = (1..=rank).map(|k| r.f32(76 + 4 * k)).collect();
    let mut f: Fields = vec![
        ("Filename".into(), text(filename)),
        ("FileModDate".into(), date),
        ("HdrFileSize".into(), num(hdr_size as f64)),
        ("ImgFileSize".into(), num(img_size)),
        ("Format".into(), text("Analyze")),
        ("FormatVersion".into(), text("7.5")),
        ("Width".into(), num(h.dims[0] as f64)),
        (
            "Height".into(),
            num(h.dims.get(1).copied().unwrap_or(1) as f64),
        ),
        ("BitDepth".into(), num(f64::from(r.i16(72)))),
        (
            "ColorType".into(),
            text(if h.datatype == 128 {
                "truecolor"
            } else {
                "grayscale"
            }),
        ),
        (
            "ByteOrder".into(),
            text(if h.little { "ieee-le" } else { "ieee-be" }),
        ),
        ("HdrDataType".into(), text(r.text(4, 10))),
        ("DatabaseName".into(), text(r.text(14, 18))),
        ("Extents".into(), num(f64::from(r.i32(32)))),
        ("SessionError".into(), num(f64::from(r.i16(36)))),
        ("Regular".into(), text(r.text(38, 1))),
        (
            "Dimensions".into(),
            row(h.dims.iter().map(|&d| d as f64).collect())?,
        ),
        ("VoxelUnits".into(), text(r.text(56, 4))),
        ("CalibrationUnits".into(), text(r.text(60, 8))),
        ("ImgDataType".into(), text(analyze_type_name(h.datatype))),
        ("PixelDimensions".into(), row(pixdim)?),
        ("VoxelOffset".into(), num(h.vox_offset)),
        ("CalibrationMax".into(), num(r.f32(124))),
        ("CalibrationMin".into(), num(r.f32(128))),
        ("Compressed".into(), num(r.f32(132))),
        ("Verified".into(), num(r.f32(136))),
        ("GlobalMax".into(), num(f64::from(r.i32(140)))),
        ("GlobalMin".into(), num(f64::from(r.i32(144)))),
        ("Descriptor".into(), text(r.text(148, 80))),
        ("AuxFile".into(), text(r.text(228, 24))),
        ("Orientation".into(), text(analyze_orientation(r.u8(252)))),
        ("Originator".into(), text(r.text(253, 10))),
        ("Generated".into(), text(r.text(263, 10))),
        ("ScanNumber".into(), text(r.text(273, 10))),
        ("PatientID".into(), text(r.text(283, 10))),
        ("ExposureDate".into(), text(r.text(293, 10))),
        ("ExposureTime".into(), text(r.text(303, 10))),
    ];
    for (name, at) in [
        ("Views", 316),
        ("VolumesAdded", 320),
        ("StartField", 324),
        ("FieldSkip", 328),
        ("OMax", 332),
        ("OMin", 336),
        ("SMax", 340),
        ("SMin", 344),
    ] {
        f.push((name.into(), num(f64::from(r.i32(at)))));
    }
    Ok(f)
}

/// Element count and class of the volume; errors for data types not read.
pub(super) fn analyze_layout(h: &AnalyzeHeader) -> Result<(usize, NumericClass, usize, bool)> {
    let (class, width, double) = match h.datatype {
        2 => (NumericClass::Uint8, 1, false),
        4 => (NumericClass::Int16, 2, false),
        8 => (NumericClass::Int32, 4, false),
        16 => (NumericClass::Single, 4, false),
        64 => (NumericClass::Single, 8, true),
        1 | 32 | 128 => {
            return Err(format!(
                "analyze75read: data type {} is not supported yet",
                analyze_type_name(h.datatype)
            ));
        }
        other => return Err(format!("analyze75read: unknown Analyze data type {other}")),
    };
    let count = h
        .dims
        .iter()
        .try_fold(1usize, |n, &d| n.checked_mul(d))
        .ok_or("analyze75read: volume size overflows")?;
    Ok((count, class, width, double))
}

/// Volume in MATLAB order: the file stores x fastest, then y, z, t; each x-y
/// slice is transposed so rows follow y and columns follow x (size
/// [dim2 dim1 dim3 ...]). No flip is applied.
pub(super) fn analyze_volume(h: &AnalyzeHeader, img: &[u8], cancel: &AtomicBool) -> Result<Value> {
    let (count, class, width, double) = analyze_layout(h)?;
    if !(h.vox_offset.is_finite() && h.vox_offset >= 0.) || h.vox_offset.fract() != 0. {
        return Err("analyze75read: invalid voxel offset".into());
    }
    let start = h.vox_offset as usize;
    let end = count
        .checked_mul(width)
        .and_then(|n| n.checked_add(start))
        .ok_or("analyze75read: volume size overflows")?;
    if img.len() < end {
        return Err(format!(
            "analyze75read: image file has {} bytes; the header needs {end}",
            img.len()
        ));
    }
    let nx = h.dims[0];
    let ny = h.dims.get(1).copied().unwrap_or(1);
    let plane = nx * ny;
    let r = Reader {
        bytes: &img[start..end],
        little: h.little,
    };
    // Output position i (column-major over [ny nx rest]) -> raw index.
    let raw_index = |i: usize| {
        let y = i % ny;
        let x = (i / ny) % nx;
        let rest = i / plane;
        x + nx * y + plane * rest
    };
    let mut dims = vec![ny, nx];
    dims.extend(h.dims.iter().skip(2));
    let cols = count / ny;
    crate::dsp::check_cancel(cancel)?;
    if double {
        let data: Vec<f64> = (0..count)
            .map(|i| {
                let at = raw_index(i) * 8;
                let b: [u8; 8] = r.bytes[at..at + 8].try_into().expect("8 bytes");
                if h.little {
                    f64::from_le_bytes(b)
                } else {
                    f64::from_be_bytes(b)
                }
            })
            .collect();
        let m = Matrix::from_column_vec(ny, cols, data)?;
        let m = if dims.len() > 2 {
            m.with_dims(&dims)?
        } else {
            m
        };
        return Ok(Value::Matrix(m));
    }
    let typed = if class == NumericClass::Single {
        TypedArray::from_reals(class, ny, cols, (0..count).map(|i| r.f32(raw_index(i) * 4)))?
    } else {
        TypedArray::from_ints(
            class,
            ny,
            cols,
            (0..count).map(|i| {
                let j = raw_index(i);
                match class {
                    NumericClass::Uint8 => i128::from(r.u8(j)),
                    NumericClass::Int16 => i128::from(r.i16(j * 2)),
                    _ => i128::from(r.i32(j * 4)),
                }
            }),
        )?
    };
    let typed = if dims.len() > 2 {
        typed.with_dims(&dims)?
    } else {
        typed
    };
    Ok(Value::Container(Array::Typed(typed)))
}

// ------------------------------------------------------------------ DPX

/// Generic file + image + orientation headers (SMPTE 268M offsets 0..1664).
pub(super) const DPX_MIN_HEADER: usize = 1664;
const UNDEFINED_U32: u32 = u32::MAX;

pub(super) struct DpxHeader {
    bytes: Vec<u8>,
    little: bool,
    elements: usize,
    pub(super) width: usize,
    pub(super) height: usize,
}

pub(super) fn dpx_header(bytes: &[u8]) -> Result<DpxHeader> {
    if bytes.len() < DPX_MIN_HEADER {
        return Err("dpxinfo: file is shorter than the DPX generic header".into());
    }
    let little = match &bytes[..4] {
        b"SDPX" => false,
        b"XPDS" => true,
        _ => return Err("dpxinfo: not a DPX file (magic number is not SDPX)".into()),
    };
    let r = Reader { bytes, little };
    let elements = usize::from(r.u16(770));
    if !(1..=8).contains(&elements) {
        return Err(format!(
            "dpxinfo: invalid number of image elements {elements}"
        ));
    }
    let width = r.u32(772) as usize;
    let height = r.u32(776) as usize;
    if width == 0 || height == 0 || r.u32(772) == UNDEFINED_U32 || r.u32(776) == UNDEFINED_U32 {
        return Err("dpxinfo: image size is undefined or zero".into());
    }
    Ok(DpxHeader {
        bytes: bytes[..DPX_MIN_HEADER].to_vec(),
        little,
        elements,
        width,
        height,
    })
}

fn dpx_orientation(code: u16) -> &'static str {
    match code {
        0 => "Left-to-right, Top-to-bottom",
        1 => "Right-to-left, Top-to-bottom",
        2 => "Left-to-right, Bottom-to-top",
        3 => "Right-to-left, Bottom-to-top",
        4 => "Top-to-bottom, Left-to-right",
        5 => "Top-to-bottom, Right-to-left",
        6 => "Bottom-to-top, Left-to-right",
        7 => "Bottom-to-top, Right-to-left",
        _ => "Undefined",
    }
}

fn dpx_descriptor(code: u8) -> String {
    match code {
        0 => "User-defined".into(),
        1 => "Red".into(),
        2 => "Green".into(),
        3 => "Blue".into(),
        4 => "Alpha".into(),
        6 => "Luma (Y)".into(),
        7 => "Color difference".into(),
        8 => "Depth".into(),
        9 => "Composite video".into(),
        50 => "R,G,B".into(),
        51 => "R,G,B,A".into(),
        52 => "A,B,G,R".into(),
        100 => "CbYCrY".into(),
        101 => "CbYACrYA".into(),
        102 => "CbYCr".into(),
        103 => "CbYCrA".into(),
        other => format!("Code {other}"),
    }
}

/// Components per pixel for the descriptors dpxread reads.
fn dpx_components(code: u8) -> Option<usize> {
    match code {
        1..=4 | 6 | 8 => Some(1),
        50 => Some(3),
        51 | 52 => Some(4),
        _ => None,
    }
}

const ELEMENT: usize = 780;
const ELEMENT_SIZE: usize = 72;

fn u32_value(v: u32) -> f64 {
    if v == UNDEFINED_U32 {
        f64::NAN
    } else {
        f64::from(v)
    }
}

pub(super) fn dpx_info(
    h: &DpxHeader,
    filename: String,
    date: Value,
    file_size: u64,
    cancel: &AtomicBool,
) -> Result<Fields> {
    let r = Reader {
        bytes: &h.bytes,
        little: h.little,
    };
    let n = h.elements;
    let each_u32 = |off: usize| -> Vec<f64> {
        (0..n)
            .map(|e| u32_value(r.u32(ELEMENT + e * ELEMENT_SIZE + off)))
            .collect()
    };
    let each_f32 = |off: usize| -> Vec<f64> {
        (0..n)
            .map(|e| r.f32(ELEMENT + e * ELEMENT_SIZE + off))
            .collect()
    };
    let each_u8 = |off: usize| -> Vec<f64> {
        (0..n)
            .map(|e| f64::from(r.u8(ELEMENT + e * ELEMENT_SIZE + off)))
            .collect()
    };
    let descriptor = r.u8(ELEMENT + 20);
    let bits = r.u8(ELEMENT + 23);
    let color = match descriptor {
        50..=52 => "truecolor",
        1..=4 | 6 | 8 => "grayscale",
        _ => "unknown",
    };
    let bit_depth = f64::from(bits) * dpx_components(descriptor).unwrap_or(1) as f64;
    let signs = (0..n)
        .map(|e| {
            let sign = if r.u32(ELEMENT + e * ELEMENT_SIZE) == 1 {
                "Signed"
            } else {
                "Unsigned"
            };
            sign.to_owned()
        })
        .collect();
    let descriptors = (0..n)
        .map(|e| dpx_descriptor(r.u8(ELEMENT + e * ELEMENT_SIZE + 20)))
        .collect();
    let descriptions = (0..n)
        .map(|e| r.text(ELEMENT + e * ELEMENT_SIZE + 40, 32))
        .collect();
    let packing: Vec<f64> = (0..n)
        .map(|e| f64::from(r.u16(ELEMENT + e * ELEMENT_SIZE + 24)))
        .collect();
    let encoding: Vec<f64> = (0..n)
        .map(|e| f64::from(r.u16(ELEMENT + e * ELEMENT_SIZE + 26)))
        .collect();
    Ok(vec![
        ("Filename".into(), text(filename)),
        ("FileModDate".into(), date),
        ("FileSize".into(), num(file_size as f64)),
        ("Format".into(), text("DPX")),
        ("FormatVersion".into(), text(r.text(8, 8))),
        ("Width".into(), num(h.width as f64)),
        ("Height".into(), num(h.height as f64)),
        ("BitDepth".into(), num(bit_depth)),
        ("ColorType".into(), text(color)),
        ("FormatSignature".into(), text(latin1(&h.bytes[..4]))),
        (
            "ByteOrder".into(),
            text(if h.little {
                "Little-endian"
            } else {
                "Big-endian"
            }),
        ),
        ("Orientation".into(), text(dpx_orientation(r.u16(768)))),
        ("NumberOfImageElements".into(), num(n as f64)),
        ("DataSign".into(), cell_row(signs, cancel)?),
        ("ReferenceLowDataCode".into(), row(each_u32(4))?),
        ("ReferenceLowQuantity".into(), row(each_f32(8))?),
        ("ReferenceHighDataCode".into(), row(each_u32(12))?),
        ("ReferenceHighQuantity".into(), row(each_f32(16))?),
        ("Descriptor".into(), cell_row(descriptors, cancel)?),
        ("TransferCharacteristic".into(), row(each_u8(21))?),
        ("Colorimetry".into(), row(each_u8(22))?),
        ("BitSize".into(), row(each_u8(23))?),
        ("Packing".into(), row(packing)?),
        ("Encoding".into(), row(encoding)?),
        ("OffsetToData".into(), row(each_u32(28))?),
        ("EndOfLinePadding".into(), row(each_u32(32))?),
        ("EndOfImagePadding".into(), row(each_u32(36))?),
        (
            "ImageElementDescription".into(),
            cell_row(descriptions, cancel)?,
        ),
        ("ImageFilename".into(), text(r.text(36, 100))),
        ("CreationTime".into(), text(r.text(136, 24))),
        ("Creator".into(), text(r.text(160, 100))),
        ("Project".into(), text(r.text(260, 200))),
        ("Copyright".into(), text(r.text(460, 200))),
        ("EncryptionKey".into(), num(u32_value(r.u32(660)))),
        ("XOffset".into(), num(u32_value(r.u32(1408)))),
        ("YOffset".into(), num(u32_value(r.u32(1412)))),
        ("XCenter".into(), num(r.f32(1416))),
        ("YCenter".into(), num(r.f32(1420))),
        ("XOriginalSize".into(), num(u32_value(r.u32(1424)))),
        ("YOriginalSize".into(), num(u32_value(r.u32(1428)))),
        ("SourceImageFilename".into(), text(r.text(1432, 100))),
        ("SourceImageTime".into(), text(r.text(1532, 24))),
        ("InputDevice".into(), text(r.text(1556, 32))),
        ("InputDeviceSerialNumber".into(), text(r.text(1588, 32))),
        (
            "Border".into(),
            row((0..4).map(|k| f64::from(r.u16(1620 + 2 * k))).collect())?,
        ),
        (
            "PixelAspectRatio".into(),
            row((0..2).map(|k| u32_value(r.u32(1628 + 4 * k))).collect())?,
        ),
    ])
}

/// Layout of image element 1: (components, bit size, packing, data offset,
/// bytes per line including end-of-line padding).
pub(super) fn dpx_layout(h: &DpxHeader) -> Result<(usize, u8, u16, usize, usize)> {
    let r = Reader {
        bytes: &h.bytes,
        little: h.little,
    };
    if r.u32(ELEMENT) == 1 {
        return Err("dpxread: signed DPX image data is not supported yet".into());
    }
    let descriptor = r.u8(ELEMENT + 20);
    let components = dpx_components(descriptor).ok_or_else(|| {
        format!(
            "dpxread: image element descriptor {} ({}) is not supported yet",
            descriptor,
            dpx_descriptor(descriptor)
        )
    })?;
    let bits = r.u8(ELEMENT + 23);
    let packing = r.u16(ELEMENT + 24);
    if r.u16(ELEMENT + 26) != 0 {
        return Err("dpxread: run-length encoded DPX data is not supported yet".into());
    }
    let samples = h
        .width
        .checked_mul(components)
        .ok_or("dpxread: image size overflows")?;
    let line = match (bits, packing) {
        (8, _) => samples,
        (16, _) => samples * 2,
        (12, 1 | 2) => samples * 2,
        (10, 1 | 2) => samples.div_ceil(3) * 4,
        (10 | 12, 0) => {
            return Err(format!(
                "dpxread: {bits}-bit packed DPX data (packing 0) is not supported yet; filled methods A and B are"
            ));
        }
        _ => {
            return Err(format!(
                "dpxread: {bits}-bit DPX data with packing {packing} is not supported yet"
            ));
        }
    };
    let padding = match r.u32(ELEMENT + 32) {
        UNDEFINED_U32 => 0,
        p => p as usize,
    };
    let offset = match r.u32(ELEMENT + 28) {
        0 | UNDEFINED_U32 => r.u32(4) as usize,
        o => o as usize,
    };
    Ok((components, bits, packing, offset, line + padding))
}

/// Image element 1 as H-by-W (one component) or H-by-W-by-C, uint8 for 8-bit
/// data and uint16 otherwise, in stored order (no reorientation).
pub(super) fn dpx_read(h: &DpxHeader, file: &[u8], cancel: &AtomicBool) -> Result<Value> {
    let (c, bits, packing, offset, stride) = dpx_layout(h)?;
    let (w, ht) = (h.width, h.height);
    let end = stride
        .checked_mul(ht)
        .and_then(|n| n.checked_add(offset))
        .ok_or("dpxread: image size overflows")?;
    if file.len() < end {
        return Err(format!(
            "dpxread: file has {} bytes; the image needs {end}",
            file.len()
        ));
    }
    let r = Reader {
        bytes: file,
        little: h.little,
    };
    let count = w * ht * c;
    let mut values = vec![0u16; count];
    for y in 0..ht {
        if y % 256 == 0 {
            crate::dsp::check_cancel(cancel)?;
        }
        let base = offset + y * stride;
        for s in 0..w * c {
            let v = match bits {
                8 => u16::from(r.u8(base + s)),
                16 => r.u16(base + 2 * s),
                12 => {
                    let word = r.u16(base + 2 * s);
                    if packing == 1 {
                        word >> 4
                    } else {
                        word & 0x0FFF
                    }
                }
                _ => {
                    let word = r.u32(base + 4 * (s / 3));
                    let first: u32 = if packing == 1 { 22 } else { 20 };
                    let shift = first - 10 * (s % 3) as u32;
                    ((word >> shift) & 0x3FF) as u16
                }
            };
            let (x, k) = (s / c, s % c);
            values[y + ht * (x + w * k)] = v;
        }
    }
    let class = if bits == 8 {
        NumericClass::Uint8
    } else {
        NumericClass::Uint16
    };
    let typed = TypedArray::from_ints(class, ht, w * c, values.into_iter().map(i128::from))?;
    let typed = if c > 1 {
        typed.with_dims(&[ht, w, c])?
    } else {
        typed
    };
    Ok(Value::Container(Array::Typed(typed)))
}
