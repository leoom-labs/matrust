//! Sun raster (RAS), PCX and X Window Dump (XWD) files for imwrite, imread
//! and imfinfo, plus the image preparation shared with `netpbm`.
//!
//! Hand-written from the published layouts: the Sun raster header and
//! byte-encoded (RLE) scheme as described in the Encyclopedia of Graphics File
//! Formats (O'Reilly) and Netpbm's rasttopnm notes; ZSoft's "PCX Technical
//! Reference Manual" (version 5, 8-bit palette after a 0x0C marker); the X11
//! XWDFileHeader (X11/XWDFile.h, file version 7). Behaviour (classes, the
//! 'Type' and 'Alpha' parameters) follows the public MathWorks imwrite page.
use super::{Img, Kind, image, numbers, text, to_value};
use crate::engine::{Engine, Value};
use crate::{Matrix, NumericClass, Result};

/// The formats of this module, by their imformats extension.
pub(in crate::engine) fn handles(format: &str) -> bool {
    matches!(format, "ras" | "pcx" | "xwd")
}

fn label(format: &str) -> &'static str {
    match format {
        "ras" => "RAS",
        "pcx" => "PCX",
        "xwd" => "XWD",
        "pbm" => "PBM",
        "pgm" => "PGM",
        "ppm" => "PPM",
        _ => "PNM",
    }
}

/// Detects RAS, PCX and XWD from the first bytes (8 are enough).
pub(in crate::engine) fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x59, 0xA6, 0x6A, 0x95]) {
        return Some("ras");
    }
    if bytes.len() >= 4
        && bytes[0] == 0x0A
        && matches!(bytes[1], 0 | 2 | 3 | 4 | 5)
        && bytes[2] <= 1
        && matches!(bytes[3], 1 | 2 | 4 | 8)
    {
        return Some("pcx");
    }
    if bytes.len() >= 8 {
        let size_be = u32::from_be_bytes(bytes[0..4].try_into().ok()?);
        let size_le = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
        let be = (100..1 << 16).contains(&size_be) && bytes[4..8] == [0, 0, 0, 7];
        let le = (100..1 << 16).contains(&size_le) && bytes[4..8] == [7, 0, 0, 0];
        if be || le {
            return Some("xwd");
        }
    }
    None
}

// ------------------------------------------------------------ shared helpers

/// Image data checked for imwrite: column-major planes (1 or 3), or 0-based
/// indices (one plane) with a colormap of fractions.
pub(super) struct Prepared {
    pub h: usize,
    pub w: usize,
    pub c: usize,
    pub kind: Kind,
    pub data: Vec<f64>,
    pub map: Option<Vec<[f64; 3]>>,
}

impl Prepared {
    /// Sample of plane `k` at row `r`, column `col`.
    pub fn at(&self, k: usize, r: usize, col: usize) -> f64 {
        self.data[k * self.h * self.w + col * self.h + r]
    }
    /// Sample scaled to 0..=max by the class range ([0, 1] for floating
    /// point and logical; NaN as the top level), rounded.
    pub fn level(&self, k: usize, r: usize, col: usize, max: u32) -> u32 {
        scale(self.kind, self.at(k, r, col), max)
    }
    /// Colormap entry `i` as 0..=max levels.
    pub fn map_level(&self, i: usize, max: u32) -> [u32; 3] {
        let e = self.map.as_ref().expect("indexed image")[i];
        e.map(|f| (f * f64::from(max)).round() as u32)
    }
}

pub(super) fn scale(kind: Kind, v: f64, max: u32) -> u32 {
    let m = f64::from(max);
    let level = match kind {
        Kind::Typed(NumericClass::Uint8) => (v * m / 255.).round(),
        Kind::Typed(NumericClass::Uint16) => (v * m / 65535.).round(),
        Kind::Logical => v * m,
        _ if v.is_nan() => m,
        _ => (v.clamp(0., 1.) * m).round(),
    };
    level as u32
}

/// Checks the class, shape and colormap of imwrite data for `format`.
pub(super) fn prepare(
    engine: &Engine,
    value: &Value,
    map: Option<&Value>,
    format: &str,
) -> Result<Prepared> {
    let img = image(engine, "imwrite", value)?;
    if !matches!(
        img.kind,
        Kind::Double
            | Kind::Logical
            | Kind::Typed(NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16)
    ) {
        return Err(format!(
            "Expected input to be one of these types:\n\ndouble, single, logical, uint8, uint16\n\nInstead its type was {}.",
            img.kind.name()
        ));
    }
    if img.data.is_empty() {
        return Err("Expected DATA to be nonempty.".into());
    }
    if !matches!(img.c, 1 | 3) {
        return Err(format!(
            "{} image data must be either MxN or MxNx3.",
            label(format)
        ));
    }
    let Img {
        h,
        w,
        c,
        kind,
        mut data,
    } = img;
    let mut entries = None;
    if let Some(map) = map {
        let m = image(engine, "imwrite", map)?;
        if m.c != 1 || m.w != 3 || m.h == 0 || m.h > 256 {
            return Err("The colormap must be a 1x3 to 256x3 array.".into());
        }
        if m.data.iter().any(|v| !(0. ..=1.).contains(v)) {
            return Err("Colormap values must be in the range [0, 1].".into());
        }
        if c != 1 {
            return Err("imwrite: an indexed image with a colormap must be 2-D".into());
        }
        let offset = if kind.is_float() { 1. } else { 0. };
        for v in &mut data {
            let x = *v - offset;
            if !(x >= 0. && x.fract() == 0. && x < m.h as f64) {
                return Err("Index values must be valid rows of the colormap.".into());
            }
            *v = x;
        }
        entries = Some(
            (0..m.h)
                .map(|r| [0, 1, 2].map(|k| m.data[k * m.h + r]))
                .collect(),
        );
    }
    Ok(Prepared {
        h,
        w,
        c,
        kind,
        data,
        map: entries,
    })
}

/// Width and height as u32 for headers.
fn dims32(p: &Prepared, limit: u64) -> Result<(u32, u32)> {
    let w = u32::try_from(p.w).map_err(|_| "Image is too wide")?;
    let h = u32::try_from(p.h).map_err(|_| "Image is too tall")?;
    // Output size guard before encoding (4 bytes per pixel is the most any writer here needs).
    if (p.h as u64).saturating_mul(p.w as u64).saturating_mul(4) > limit {
        return Err(format!("Output exceeds the {limit}-byte limit"));
    }
    Ok((w, h))
}

fn param_text(engine: &Engine, v: &Value, err: &str) -> Result<String> {
    text(engine, v)
        .map(|t| t.to_ascii_lowercase())
        .ok_or_else(|| err.to_owned())
}

fn unsupported(format: &str, key: &str) -> String {
    format!(
        "imwrite: the {} parameter '{key}' is not supported",
        label(format)
    )
}

/// Builds an imread output: uint8/uint16/logical image from row-major samples.
pub(super) fn image_value(
    engine: &Engine,
    h: usize,
    w: usize,
    c: usize,
    kind: Kind,
    row_major: &[f64],
) -> Result<Value> {
    let n = h * w;
    let mut data = vec![0.; n * c];
    for r in 0..h {
        for col in 0..w {
            for k in 0..c {
                data[k * n + col * h + r] = row_major[(r * w + col) * c + k];
            }
        }
    }
    to_value(
        engine,
        Img {
            h,
            w,
            c,
            kind,
            data,
        },
    )
}

fn map_value(entries: &[[f64; 3]]) -> Result<Value> {
    let k = entries.len();
    let mut m = vec![0.; k * 3];
    for (i, e) in entries.iter().enumerate() {
        for c in 0..3 {
            m[c * k + i] = e[c];
        }
    }
    Ok(Value::Matrix(Matrix::from_column_vec(k, 3, m)?))
}

pub(super) fn empty() -> Value {
    Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new()).expect("empty matrix"))
}

/// Checks decoded dimensions against the dense element limit.
pub(super) fn guard(name: &str, h: usize, w: usize, c: usize) -> Result<()> {
    if h == 0 || w == 0 {
        return Err(format!("{name} image has no pixels."));
    }
    super::admit("imread", h, w, c)?;
    Matrix::checked_len(h, w.checked_mul(c).ok_or("Image is too large.")?)?;
    Ok(())
}

fn num(v: f64) -> Value {
    Value::Matrix(Matrix::scalar(v))
}
fn txt(s: &str) -> Value {
    Value::Text(s.to_owned())
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

// ------------------------------------------------------------------- writing

pub(in crate::engine) fn write(
    engine: &Engine,
    value: &Value,
    map: Option<&Value>,
    format: &str,
    pairs: &[(String, &Value)],
    limit: u64,
) -> Result<Vec<u8>> {
    match format {
        "ras" => write_ras(engine, value, map, pairs, limit),
        "pcx" => {
            if let Some((key, _)) = pairs.first() {
                return Err(unsupported(format, &key.to_ascii_lowercase()));
            }
            write_pcx(engine, &prepare(engine, value, map, format)?, limit)
        }
        _ => {
            if let Some((key, _)) = pairs.first() {
                return Err(unsupported(format, &key.to_ascii_lowercase()));
            }
            write_xwd(engine, &prepare(engine, value, map, format)?, limit)
        }
    }
}

/// 8-bit levels of a one-plane (non-indexed) image, row-major.
fn gray8(engine: &Engine, p: &Prepared) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(p.h * p.w);
    for r in 0..p.h {
        super::poll(engine, r)?;
        for col in 0..p.w {
            out.push(p.level(0, r, col, 255) as u8);
        }
    }
    Ok(out)
}

/// Indices of an indexed image, row-major.
fn indices8(p: &Prepared) -> Vec<u8> {
    let mut out = Vec::with_capacity(p.h * p.w);
    for r in 0..p.h {
        for col in 0..p.w {
            out.push(p.at(0, r, col) as u8);
        }
    }
    out
}

fn gray_ramp() -> Vec<[u8; 3]> {
    (0..=255u8).map(|v| [v, v, v]).collect()
}

fn map8(p: &Prepared) -> Vec<[u8; 3]> {
    (0..p.map.as_ref().map_or(0, Vec::len))
        .map(|i| p.map_level(i, 255).map(|v| v as u8))
        .collect()
}

/// Sun raster byte-encoding: 0x80 n v is n+1 copies of v; 0x80 0 is one 0x80.
fn ras_rle(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let v = data[i];
        let mut run = 1;
        while run < 256 && i + run < data.len() && data[i + run] == v {
            run += 1;
        }
        if run >= 3 || (v == 0x80 && run >= 2) {
            out.extend([0x80, (run - 1) as u8, v]);
        } else if v == 0x80 {
            out.extend([0x80, 0]);
        } else {
            out.extend(std::iter::repeat_n(v, run));
        }
        i += run;
    }
    out
}

fn write_ras(
    engine: &Engine,
    value: &Value,
    map: Option<&Value>,
    pairs: &[(String, &Value)],
    limit: u64,
) -> Result<Vec<u8>> {
    let mut kind_type = "standard".to_owned();
    let mut alpha = None;
    for (key, v) in pairs {
        match key.to_ascii_lowercase().as_str() {
            "type" => {
                kind_type = param_text(
                    engine,
                    v,
                    "imwrite: RAS Type must be 'standard', 'rgb', or 'rle'",
                )?;
                if !matches!(kind_type.as_str(), "standard" | "rgb" | "rle") {
                    return Err("imwrite: RAS Type must be 'standard', 'rgb', or 'rle'".into());
                }
            }
            "alpha" => alpha = Some(*v),
            k => return Err(unsupported("ras", k)),
        }
    }
    let p = prepare(engine, value, map, "ras")?;
    let (w32, h32) = dims32(&p, limit)?;
    let alpha = match alpha {
        None => None,
        Some(a) => {
            let a = image(engine, "imwrite", a)?;
            if a.data.is_empty() {
                None
            } else {
                if a.c != 1 || a.h != p.h || a.w != p.w {
                    return Err(
                        "imwrite: RAS Alpha must be an MxN array the size of the image".into(),
                    );
                }
                if p.c != 3 {
                    return Err("imwrite: RAS Alpha needs an MxNx3 truecolor image".into());
                }
                Some(a)
            }
        }
    };
    let depth: u32 = if p.map.is_some() {
        8
    } else if p.c == 3 {
        if alpha.is_some() { 32 } else { 24 }
    } else if p.kind == Kind::Logical {
        1
    } else {
        8
    };
    let rle = kind_type == "rle";
    if rle && depth > 8 {
        return Err(
            "imwrite: RAS Type 'rle' encodes only 1-bit and 8-bit images; use 'standard' or 'rgb'"
                .into(),
        );
    }
    let rgb_order = kind_type == "rgb";
    // Rows padded to 16 bits.
    let stride = (p.w * depth as usize).div_ceil(16) * 2;
    let mut body = vec![0u8; stride * p.h];
    for r in 0..p.h {
        super::poll(engine, r)?;
        let line = &mut body[r * stride..(r + 1) * stride];
        for col in 0..p.w {
            match depth {
                1 => {
                    // Bit 1 is black when there is no colormap.
                    if p.at(0, r, col) == 0. {
                        line[col / 8] |= 0x80 >> (col % 8);
                    }
                }
                8 => {
                    line[col] = if p.map.is_some() {
                        p.at(0, r, col) as u8
                    } else {
                        p.level(0, r, col, 255) as u8
                    };
                }
                _ => {
                    let [red, green, blue] = [0, 1, 2].map(|k| p.level(k, r, col, 255) as u8);
                    let px: &[u8] = if rgb_order {
                        &[red, green, blue]
                    } else {
                        &[blue, green, red]
                    };
                    let bpp = depth as usize / 8;
                    let at = col * bpp;
                    if let Some(a) = &alpha {
                        // 32-bit pixels: the alpha (pad) byte comes first (XBGR / XRGB).
                        line[at] = scale(a.kind, a.data[col * a.h + r], 255) as u8;
                        line[at + 1..at + 4].copy_from_slice(px);
                    } else {
                        line[at..at + 3].copy_from_slice(px);
                    }
                }
            }
        }
    }
    let body = if rle { ras_rle(&body) } else { body };
    let palette = map8(&p);
    let mut out = Vec::with_capacity(32 + palette.len() * 3 + body.len());
    let maplength = (palette.len() * 3) as u32;
    let file_type: u32 = match kind_type.as_str() {
        "rle" => 2,
        "rgb" => 3,
        _ => 1,
    };
    for v in [
        0x59A6_6A95u32,
        w32,
        h32,
        depth,
        u32::try_from(body.len()).map_err(|_| "Image is too large.")?,
        file_type,
        u32::from(maplength > 0),
        maplength,
    ] {
        out.extend(v.to_be_bytes());
    }
    for k in 0..3 {
        out.extend(palette.iter().map(|e| e[k]));
    }
    out.extend(body);
    Ok(out)
}

/// PCX run-length encoding of one plane line (runs of at most 63).
fn pcx_rle(line: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    while i < line.len() {
        let v = line[i];
        let mut run = 1;
        while run < 63 && i + run < line.len() && line[i + run] == v {
            run += 1;
        }
        if run > 1 || v >= 0xC0 {
            out.push(0xC0 | run as u8);
        }
        out.push(v);
        i += run;
    }
}

fn write_pcx(engine: &Engine, p: &Prepared, limit: u64) -> Result<Vec<u8>> {
    let (w32, h32) = dims32(p, limit)?;
    if w32 > 65535 || h32 > 65535 {
        return Err("imwrite: PCX images are limited to 65535 rows and columns".into());
    }
    let planes = if p.c == 3 { 3 } else { 1 };
    let bpl = p.w.div_ceil(2) * 2;
    let mut header = [0u8; 128];
    header[0] = 0x0A;
    header[1] = 5;
    header[2] = 1;
    header[3] = 8;
    header[8..10].copy_from_slice(&((w32 - 1) as u16).to_le_bytes());
    header[10..12].copy_from_slice(&((h32 - 1) as u16).to_le_bytes());
    header[12..14].copy_from_slice(&72u16.to_le_bytes());
    header[14..16].copy_from_slice(&72u16.to_le_bytes());
    header[65] = planes as u8;
    header[66..68].copy_from_slice(&(bpl as u16).to_le_bytes());
    // Palette info: 1 colour, 2 grayscale.
    let gray = p.c == 1 && p.map.is_none();
    header[68] = if gray { 2 } else { 1 };
    let mut out = header.to_vec();
    let samples = match (p.c, &p.map) {
        (1, Some(_)) => indices8(p),
        (1, None) => gray8(engine, p)?,
        _ => Vec::new(),
    };
    let mut line = vec![0u8; bpl];
    for r in 0..p.h {
        super::poll(engine, r)?;
        for k in 0..planes {
            for (col, slot) in line.iter_mut().enumerate().take(p.w) {
                *slot = if planes == 1 {
                    samples[r * p.w + col]
                } else {
                    p.level(k, r, col, 255) as u8
                };
            }
            pcx_rle(&line, &mut out);
        }
    }
    if planes == 1 {
        let mut palette = if gray { gray_ramp() } else { map8(p) };
        palette.resize(256, [0, 0, 0]);
        out.push(0x0C);
        for e in palette {
            out.extend(e);
        }
    }
    Ok(out)
}

fn write_xwd(engine: &Engine, p: &Prepared, limit: u64) -> Result<Vec<u8>> {
    let (w32, h32) = dims32(p, limit)?;
    const NAME: &[u8] = b"matrust\0";
    let header_size = 100 + NAME.len() as u32;
    let truecolor = p.c == 3;
    let (depth, bpp, bytes_per_line) = if truecolor {
        (24u32, 32u32, p.w * 4)
    } else {
        (8, 8, p.w.div_ceil(4) * 4)
    };
    let colors = match (truecolor, &p.map) {
        (true, _) => Vec::new(),
        (false, Some(_)) => map8(p),
        (false, None) => gray_ramp(),
    };
    // Visual class: 1 GrayScale, 3 PseudoColor, 4 TrueColor.
    let (visual, masks) = if truecolor {
        (4u32, [0xFF_0000u32, 0xFF00, 0xFF])
    } else if p.map.is_some() {
        (3, [0, 0, 0])
    } else {
        (1, [0, 0, 0])
    };
    let colormap_entries = if truecolor { 256 } else { colors.len() as u32 };
    let fields = [
        header_size,
        7, // file version
        2, // ZPixmap
        depth,
        w32,
        h32,
        0, // xoffset
        1, // byte order: MSBFirst
        32,
        1, // bitmap bit order: MSBFirst
        32,
        bpp,
        u32::try_from(bytes_per_line).map_err(|_| "Image is too wide")?,
        visual,
        masks[0],
        masks[1],
        masks[2],
        8, // bits per rgb
        colormap_entries,
        colors.len() as u32,
        w32,
        h32,
        0,
        0,
        0,
    ];
    let mut out =
        Vec::with_capacity(header_size as usize + colors.len() * 12 + bytes_per_line * p.h);
    for v in fields {
        out.extend(v.to_be_bytes());
    }
    out.extend(NAME);
    for (i, e) in colors.iter().enumerate() {
        out.extend((i as u32).to_be_bytes());
        for &c in e {
            out.extend((u16::from(c) * 257).to_be_bytes());
        }
        out.extend([7, 0]); // DoRed | DoGreen | DoBlue, pad
    }
    let samples = match (truecolor, &p.map) {
        (true, _) => Vec::new(),
        (false, Some(_)) => indices8(p),
        (false, None) => gray8(engine, p)?,
    };
    let mut line = vec![0u8; bytes_per_line];
    for r in 0..p.h {
        super::poll(engine, r)?;
        for col in 0..p.w {
            if truecolor {
                line[col * 4] = 0;
                for k in 0..3 {
                    line[col * 4 + 1 + k] = p.level(k, r, col, 255) as u8;
                }
            } else {
                line[col] = samples[r * p.w + col];
            }
        }
        out.extend_from_slice(&line);
    }
    Ok(out)
}

// ------------------------------------------------------------------- reading

pub(in crate::engine) fn read(
    engine: &Engine,
    bytes: &[u8],
    format: &str,
    count: usize,
) -> Result<Vec<Value>> {
    let (image, map, alpha) = match format {
        "ras" => read_ras(engine, bytes)?,
        "pcx" => read_pcx(engine, bytes)?,
        _ => read_xwd(engine, bytes)?,
    };
    let mut values = vec![image];
    if count >= 2 {
        values.push(map.unwrap_or_else(empty));
    }
    if count >= 3 {
        values.push(alpha.unwrap_or_else(empty));
    }
    Ok(values)
}

type Decoded = (Value, Option<Value>, Option<Value>);

struct RasHeader {
    w: usize,
    h: usize,
    depth: u32,
    file_type: u32,
    maptype: u32,
    maplength: usize,
}

fn ras_header(bytes: &[u8]) -> Result<RasHeader> {
    const BAD: &str = "RAS file is truncated or damaged.";
    let f = |i: usize| be32(bytes, 4 * i).ok_or(BAD);
    Ok(RasHeader {
        w: f(1)? as usize,
        h: f(2)? as usize,
        depth: f(3)?,
        file_type: f(5)?,
        maptype: f(6)?,
        maplength: f(7)? as usize,
    })
}

fn read_ras(engine: &Engine, bytes: &[u8]) -> Result<Decoded> {
    const BAD: &str = "RAS file is truncated or damaged.";
    let hd = ras_header(bytes)?;
    if !matches!(hd.depth, 1 | 8 | 24 | 32) {
        return Err(format!(
            "imread: {}-bit RAS images are not supported",
            hd.depth
        ));
    }
    if !matches!(hd.file_type, 0..=3) {
        return Err(format!(
            "imread: RAS type {} is not supported",
            hd.file_type
        ));
    }
    let channels = if hd.depth >= 24 { 3 } else { 1 };
    guard("RAS", hd.h, hd.w, channels)?;
    let map_end = 32usize.checked_add(hd.maplength).ok_or(BAD)?;
    let map_bytes = bytes.get(32..map_end).ok_or(BAD)?;
    let stride = (hd.w * hd.depth as usize).div_ceil(16) * 2;
    let need = stride.checked_mul(hd.h).ok_or(BAD)?;
    let raw = &bytes[map_end..];
    let body: Vec<u8> = if hd.file_type == 2 {
        let mut out = Vec::with_capacity(need);
        let mut i = 0;
        while out.len() < need {
            engine.check_cancel()?;
            let v = *raw.get(i).ok_or(BAD)?;
            if v == 0x80 {
                let n = *raw.get(i + 1).ok_or(BAD)? as usize;
                if n == 0 {
                    out.push(0x80);
                    i += 2;
                } else {
                    let b = *raw.get(i + 2).ok_or(BAD)?;
                    out.extend(std::iter::repeat_n(b, n + 1));
                    i += 3;
                }
            } else {
                out.push(v);
                i += 1;
            }
        }
        out.truncate(need);
        out
    } else {
        raw.get(..need).ok_or(BAD)?.to_vec()
    };
    let k = hd.maplength / 3;
    let palette: Option<Vec<[f64; 3]>> = (hd.maptype == 1 && k > 0).then(|| {
        (0..k)
            .map(|i| [0, 1, 2].map(|c| f64::from(map_bytes[c * k + i]) / 255.))
            .collect()
    });
    let (h, w) = (hd.h, hd.w);
    let u8k = Kind::Typed(NumericClass::Uint8);
    let mut samples = Vec::with_capacity(h * w * channels);
    let mut alpha = Vec::new();
    for r in 0..h {
        super::poll(engine, r)?;
        let line = &body[r * stride..(r + 1) * stride];
        for col in 0..w {
            match hd.depth {
                1 => {
                    let bit = (line[col / 8] >> (7 - col % 8)) & 1;
                    samples.push(f64::from(bit));
                }
                8 => samples.push(f64::from(line[col])),
                24 => {
                    let px = &line[col * 3..col * 3 + 3];
                    let rgb = if hd.file_type == 3 {
                        [px[0], px[1], px[2]]
                    } else {
                        [px[2], px[1], px[0]]
                    };
                    samples.extend(rgb.map(f64::from));
                }
                _ => {
                    let px = &line[col * 4..col * 4 + 4];
                    alpha.push(f64::from(px[0]));
                    let rgb = if hd.file_type == 3 {
                        [px[1], px[2], px[3]]
                    } else {
                        [px[3], px[2], px[1]]
                    };
                    samples.extend(rgb.map(f64::from));
                }
            }
        }
    }
    if hd.depth == 1 {
        if let Some(pal) = &palette {
            // A two-entry colormap: return the indices and the map.
            let x = image_value(engine, h, w, 1, u8k, &samples)?;
            return Ok((x, Some(map_value(pal)?), None));
        }
        // Without a colormap bit 1 is black.
        for s in &mut samples {
            *s = 1. - *s;
        }
        let bw = image_value(engine, h, w, 1, Kind::Logical, &samples)?;
        return Ok((bw, None, None));
    }
    let img = image_value(engine, h, w, channels, u8k, &samples)?;
    let map = match (&palette, hd.depth) {
        (Some(pal), 8) => Some(map_value(pal)?),
        _ => None,
    };
    let alpha = if hd.depth == 32 {
        Some(image_value(engine, h, w, 1, u8k, &alpha)?)
    } else {
        None
    };
    Ok((img, map, alpha))
}

struct PcxHeader {
    w: usize,
    h: usize,
    bits: u8,
    planes: usize,
    bpl: usize,
    encoded: bool,
    version: u8,
}

fn pcx_header(bytes: &[u8]) -> Result<PcxHeader> {
    const BAD: &str = "PCX file is truncated or damaged.";
    if bytes.len() < 128 {
        return Err(BAD.into());
    }
    let xmin = le16(bytes, 4).ok_or(BAD)?;
    let ymin = le16(bytes, 6).ok_or(BAD)?;
    let xmax = le16(bytes, 8).ok_or(BAD)?;
    let ymax = le16(bytes, 10).ok_or(BAD)?;
    if xmax < xmin || ymax < ymin {
        return Err(BAD.into());
    }
    Ok(PcxHeader {
        w: usize::from(xmax - xmin) + 1,
        h: usize::from(ymax - ymin) + 1,
        bits: bytes[3],
        planes: usize::from(bytes[65]),
        bpl: usize::from(le16(bytes, 66).ok_or(BAD)?),
        encoded: bytes[2] == 1,
        version: bytes[1],
    })
}

fn read_pcx(engine: &Engine, bytes: &[u8]) -> Result<Decoded> {
    const BAD: &str = "PCX file is truncated or damaged.";
    let hd = pcx_header(bytes)?;
    if hd.bits != 8 || !matches!(hd.planes, 1 | 3) {
        return Err(format!(
            "imread: PCX images with {} bits per pixel and {} planes are not supported",
            hd.bits, hd.planes
        ));
    }
    if hd.bpl < hd.w {
        return Err(BAD.into());
    }
    guard("PCX", hd.h, hd.w, hd.planes)?;
    let line_len = hd.bpl * hd.planes;
    let need = line_len.checked_mul(hd.h).ok_or(BAD)?;
    let raw = &bytes[128..];
    // An RLE byte can represent at most 63 decoded bytes.
    let minimum = if hd.encoded { need.div_ceil(63) } else { need };
    if raw.len() < minimum {
        return Err(BAD.into());
    }
    engine.preflight_elements(need.div_ceil(std::mem::size_of::<f64>()))?;
    let mut body = Vec::with_capacity(need);
    if hd.encoded {
        let mut i = 0;
        while body.len() < need {
            engine.check_cancel()?;
            let v = *raw.get(i).ok_or(BAD)?;
            if v >= 0xC0 {
                let b = *raw.get(i + 1).ok_or(BAD)?;
                body.extend(std::iter::repeat_n(b, usize::from(v & 0x3F)));
                i += 2;
            } else {
                body.push(v);
                i += 1;
            }
        }
        body.truncate(need);
    } else {
        body.extend_from_slice(raw.get(..need).ok_or(BAD)?);
    }
    let (h, w) = (hd.h, hd.w);
    let u8k = Kind::Typed(NumericClass::Uint8);
    let mut samples = Vec::with_capacity(h * w * hd.planes);
    for r in 0..h {
        super::poll(engine, r)?;
        let line = &body[r * line_len..(r + 1) * line_len];
        for col in 0..w {
            for k in 0..hd.planes {
                samples.push(f64::from(line[k * hd.bpl + col]));
            }
        }
    }
    let img = image_value(engine, h, w, hd.planes, u8k, &samples)?;
    if hd.planes == 3 {
        return Ok((img, None, None));
    }
    let n = bytes.len();
    if hd.version < 5 || n < 128 + 769 || bytes[n - 769] != 0x0C {
        return Err("imread: the 8-bit PCX file has no 256-colour palette".into());
    }
    let pal: Vec<[f64; 3]> = bytes[n - 768..]
        .as_chunks::<3>()
        .0
        .iter()
        .map(|e| [0, 1, 2].map(|c| f64::from(e[c]) / 255.))
        .collect();
    Ok((img, Some(map_value(&pal)?), None))
}

struct XwdHeader {
    f: [u32; 25],
    big: bool,
}

impl XwdHeader {
    fn header_size(&self) -> usize {
        self.f[0] as usize
    }
    fn format(&self) -> u32 {
        self.f[2]
    }
    fn depth(&self) -> u32 {
        self.f[3]
    }
    fn w(&self) -> usize {
        self.f[4] as usize
    }
    fn h(&self) -> usize {
        self.f[5] as usize
    }
    fn byte_order(&self) -> u32 {
        self.f[7]
    }
    fn bpp(&self) -> u32 {
        self.f[11]
    }
    fn bytes_per_line(&self) -> usize {
        self.f[12] as usize
    }
    fn visual(&self) -> u32 {
        self.f[13]
    }
    fn masks(&self) -> [u32; 3] {
        [self.f[14], self.f[15], self.f[16]]
    }
    fn ncolors(&self) -> usize {
        self.f[19] as usize
    }
}

fn xwd_header(bytes: &[u8]) -> Result<XwdHeader> {
    const BAD: &str = "XWD file is truncated or damaged.";
    let big = bytes.get(4..8).ok_or(BAD)? == [0, 0, 0, 7];
    let mut f = [0u32; 25];
    for (i, slot) in f.iter_mut().enumerate() {
        let b: [u8; 4] = bytes
            .get(4 * i..4 * i + 4)
            .ok_or(BAD)?
            .try_into()
            .map_err(|_| BAD)?;
        *slot = if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        };
    }
    if f[1] != 7 || (f[0] as usize) < 100 {
        return Err(BAD.into());
    }
    Ok(XwdHeader { f, big })
}

fn read_xwd(engine: &Engine, bytes: &[u8]) -> Result<Decoded> {
    const BAD: &str = "XWD file is truncated or damaged.";
    let hd = xwd_header(bytes)?;
    if hd.format() != 2 || !matches!(hd.bpp(), 8 | 24 | 32) {
        return Err(format!(
            "imread: XWD images with pixmap format {} and {} bits per pixel are not supported",
            hd.format(),
            hd.bpp()
        ));
    }
    let truecolor = matches!(hd.visual(), 4 | 5);
    if truecolor == (hd.bpp() == 8) {
        return Err("imread: this XWD visual class and pixel size are not supported".into());
    }
    let (h, w) = (hd.h(), hd.w());
    guard("XWD", h, w, if truecolor { 3 } else { 1 })?;
    let read16 = |at: usize| -> Result<u16> {
        let b: [u8; 2] = bytes
            .get(at..at + 2)
            .ok_or(BAD)?
            .try_into()
            .map_err(|_| BAD)?;
        Ok(if hd.big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let mut colors = Vec::with_capacity(hd.ncolors().min(65536));
    let cmap_at = hd.header_size();
    for i in 0..hd.ncolors() {
        let at = cmap_at + 12 * i;
        let rgb = [read16(at + 4)?, read16(at + 6)?, read16(at + 8)?];
        colors.push(rgb.map(|c| f64::from(c) / 65535.));
    }
    let data_at = cmap_at
        .checked_add(12usize.checked_mul(hd.ncolors()).ok_or(BAD)?)
        .ok_or(BAD)?;
    let bpl = hd.bytes_per_line();
    let bytes_pp = hd.bpp() as usize / 8;
    if bpl < w * bytes_pp {
        return Err(BAD.into());
    }
    let need = bpl.checked_mul(h).ok_or(BAD)?;
    let body = bytes
        .get(data_at..data_at.checked_add(need).ok_or(BAD)?)
        .ok_or(BAD)?;
    let u8k = Kind::Typed(NumericClass::Uint8);
    let channels = if truecolor { 3 } else { 1 };
    let mut samples = Vec::with_capacity(h * w * channels);
    let masks = hd.masks();
    for r in 0..h {
        super::poll(engine, r)?;
        let line = &body[r * bpl..(r + 1) * bpl];
        for col in 0..w {
            let px = &line[col * bytes_pp..(col + 1) * bytes_pp];
            if !truecolor {
                samples.push(f64::from(px[0]));
                continue;
            }
            // LSBFirst (0) stores the least significant byte first.
            let v = if hd.byte_order() == 0 {
                px.iter()
                    .rev()
                    .fold(0u32, |acc, &b| (acc << 8) | u32::from(b))
            } else {
                px.iter().fold(0u32, |acc, &b| (acc << 8) | u32::from(b))
            };
            for m in masks {
                if m == 0 {
                    samples.push(0.);
                    continue;
                }
                let shift = m.trailing_zeros();
                let top = m >> shift;
                let level = (v & m) >> shift;
                samples.push((f64::from(level) * 255. / f64::from(top)).round());
            }
        }
    }
    let img = image_value(engine, h, w, channels, u8k, &samples)?;
    if hd.visual() == 3 || (hd.visual() == 2 && !colors.is_empty()) {
        return Ok((img, Some(map_value(&colors)?), None));
    }
    Ok((img, None, None))
}

// ------------------------------------------------------------------- imfinfo

/// imfinfo fields after FileSize.
pub(in crate::engine) fn info(
    bytes: &[u8],
    format: &str,
) -> Result<(Vec<&'static str>, Vec<Value>)> {
    let names = vec![
        "Format",
        "FormatVersion",
        "Width",
        "Height",
        "BitDepth",
        "ColorType",
        "FormatSignature",
    ];
    let (version, w, h, depth, color, signature): (Value, usize, usize, u32, &str, Value) =
        match format {
            "ras" => {
                let hd = ras_header(bytes)?;
                let color = match hd.depth {
                    1 if hd.maptype == 0 => "grayscale",
                    8 if hd.maptype == 0 => "grayscale",
                    1 | 8 => "indexed",
                    _ => "truecolor",
                };
                let sig =
                    Value::Matrix(Matrix::from_column_vec(1, 4, vec![89., 166., 106., 149.])?);
                (
                    num(f64::from(hd.file_type)),
                    hd.w,
                    hd.h,
                    hd.depth,
                    color,
                    sig,
                )
            }
            "pcx" => {
                let hd = pcx_header(bytes)?;
                let color = if hd.planes == 3 {
                    "truecolor"
                } else {
                    "indexed"
                };
                (
                    num(f64::from(hd.version)),
                    hd.w,
                    hd.h,
                    u32::from(hd.bits) * hd.planes as u32,
                    color,
                    num(10.),
                )
            }
            _ => {
                let hd = xwd_header(bytes)?;
                let color = match hd.visual() {
                    0 | 1 => "grayscale",
                    2 | 3 => "indexed",
                    _ => "truecolor",
                };
                (num(7.), hd.w(), hd.h(), hd.depth(), color, empty())
            }
        };
    let vals = vec![
        txt(&format.to_ascii_lowercase()),
        version,
        num(w as f64),
        num(h as f64),
        num(f64::from(depth)),
        txt(color),
        signature,
    ];
    Ok((names, vals))
}

/// Numbers parameter helper shared with netpbm.
pub(super) fn scalar_param(value: &Value) -> Option<f64> {
    numbers(value).filter(|v| v.len() == 1).map(|v| v[0])
}
