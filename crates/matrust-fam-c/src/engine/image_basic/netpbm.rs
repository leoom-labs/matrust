//! PBM, PGM, PPM and PNM files for imwrite, imread and imfinfo.
//!
//! Hand-written from the Netpbm format specifications (pbm(5), pgm(5),
//! ppm(5)): a magic number P1..P6, whitespace-separated width, height and
//! (PGM/PPM) maxval with `#` comments, one whitespace byte, then the raster.
//! Plain (ASCII) rasters are decimal numbers; raw rasters are bytes, two
//! big-endian bytes per sample when maxval exceeds 255, and PBM packs 8
//! pixels per byte with each row padded to a byte (bit 1 is black).
//! Behaviour ('Encoding', 'MaxValue', the class rules) follows the public
//! MathWorks imwrite page.
use super::Kind;
use super::raster_misc::{Prepared, empty, guard, image_value, prepare, scalar_param};
use crate::engine::{Engine, Value};
use crate::{Matrix, NumericClass, Result};

/// The formats of this module, by their imformats extension.
pub(in crate::engine) fn handles(format: &str) -> bool {
    matches!(format, "pbm" | "pgm" | "ppm" | "pnm")
}

/// Detects a Netpbm file (P1..P6 followed by whitespace) as pbm, pgm or ppm.
pub(in crate::engine) fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 3 || bytes[0] != b'P' || !is_space(bytes[2]) && bytes[2] != b'#' {
        return None;
    }
    match bytes[1] {
        b'1' | b'4' => Some("pbm"),
        b'2' | b'5' => Some("pgm"),
        b'3' | b'6' => Some("ppm"),
        _ => None,
    }
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C)
}

// ------------------------------------------------------------------- writing

/// Plain rasters keep lines at or under 70 characters (the spec's advice).
struct Plain {
    out: Vec<u8>,
    line: usize,
}

impl Plain {
    fn push(&mut self, token: &str) {
        if self.line > 0 && self.line + 1 + token.len() > 70 {
            self.out.push(b'\n');
            self.line = 0;
        } else if self.line > 0 {
            self.out.push(b' ');
            self.line += 1;
        }
        self.out.extend_from_slice(token.as_bytes());
        self.line += token.len();
    }
    fn end_row(&mut self) {
        if self.line > 0 {
            self.out.push(b'\n');
            self.line = 0;
        }
    }
}

pub(in crate::engine) fn write(
    engine: &Engine,
    value: &Value,
    map: Option<&Value>,
    format: &str,
    pairs: &[(String, &Value)],
    limit: u64,
) -> Result<Vec<u8>> {
    let mut ascii = false;
    let mut max_value = None;
    for (key, v) in pairs {
        match key.to_ascii_lowercase().as_str() {
            "encoding" => {
                let e = super::text(engine, v)
                    .map(|t| t.to_ascii_lowercase())
                    .ok_or("imwrite: Encoding must be 'ASCII' or 'rawbits'")?;
                ascii = match e.as_str() {
                    "ascii" => true,
                    "rawbits" => false,
                    _ => return Err("imwrite: Encoding must be 'ASCII' or 'rawbits'".into()),
                };
            }
            "maxvalue" => {
                if format == "pbm" {
                    return Err(
                        "imwrite: MaxValue is available only for PGM and PPM files (PBM is always 1)"
                            .into(),
                    );
                }
                let m = scalar_param(v)
                    .filter(|m| m.is_finite() && m.fract() == 0. && (1. ..=65535.).contains(m))
                    .ok_or("imwrite: MaxValue must be an integer scalar from 1 to 65535")?;
                max_value = Some(m as u32);
            }
            k => {
                return Err(format!(
                    "imwrite: the {} parameter '{k}' is not supported",
                    format.to_ascii_uppercase()
                ));
            }
        }
    }
    let p = prepare(engine, value, map, format)?;
    let colour = p.c == 3 || p.map.is_some();
    // The written kind: PNM picks by data; PPM also takes grayscale (replicated).
    let kind = match format {
        "pbm" | "pgm" if colour => {
            return Err(format!(
                "imwrite: {} files hold MxN {} data; write an RGB or indexed image as PPM or PNM",
                format.to_ascii_uppercase(),
                if format == "pbm" {
                    "bilevel"
                } else {
                    "grayscale"
                }
            ));
        }
        "pnm" if colour => "ppm",
        "pnm" if p.kind == Kind::Logical => "pbm",
        "pnm" => "pgm",
        other => other,
    };
    let (w, h) = (p.w, p.h);
    let channels = if kind == "ppm" { 3 } else { 1 };
    let max = if kind == "pbm" {
        1
    } else {
        max_value.unwrap_or(if p.kind == Kind::Typed(NumericClass::Uint16) {
            65535
        } else {
            255
        })
    };
    let bytes_per_sample = if max > 255 { 2 } else { 1 };
    let raw_len = if kind == "pbm" {
        w.div_ceil(8) * h
    } else {
        w * h * channels * bytes_per_sample
    };
    // ASCII takes at most 6 bytes per sample ("65535 "), 2 per PBM pixel.
    let estimate = if ascii {
        (w as u64) * (h as u64) * (channels as u64) * if kind == "pbm" { 2 } else { 6 }
    } else {
        raw_len as u64
    };
    if estimate > limit {
        return Err(format!("Output exceeds the {limit}-byte limit"));
    }
    let magic = match (kind, ascii) {
        ("pbm", true) => "P1",
        ("pgm", true) => "P2",
        ("ppm", true) => "P3",
        ("pbm", false) => "P4",
        ("pgm", false) => "P5",
        _ => "P6",
    };
    let mut header = format!("{magic}\n{w} {h}\n");
    if kind != "pbm" {
        header.push_str(&format!("{max}\n"));
    }
    let mut out = header.into_bytes();
    out.reserve(estimate as usize);
    // The sample of channel k at (r, col), as 0..=max.
    let sample = |p: &Prepared, k: usize, r: usize, col: usize| -> u32 {
        if p.map.is_some() {
            p.map_level(p.at(0, r, col) as usize, max)[k]
        } else if kind == "pbm" {
            // Bilevel: logical as is, other classes at half range; 1 is black.
            let white = if p.kind == Kind::Logical {
                p.at(0, r, col) != 0.
            } else {
                p.level(0, r, col, 255) >= 128
            };
            u32::from(!white)
        } else {
            p.level(k.min(p.c - 1), r, col, max)
        }
    };
    if ascii {
        let mut plain = Plain { out, line: 0 };
        for r in 0..h {
            super::poll(engine, r)?;
            for col in 0..w {
                for k in 0..channels {
                    plain.push(&sample(&p, k, r, col).to_string());
                }
            }
            plain.end_row();
        }
        out = plain.out;
    } else if kind == "pbm" {
        let stride = w.div_ceil(8);
        for r in 0..h {
            super::poll(engine, r)?;
            let mut line = vec![0u8; stride];
            for col in 0..w {
                if sample(&p, 0, r, col) == 1 {
                    line[col / 8] |= 0x80 >> (col % 8);
                }
            }
            out.extend(line);
        }
    } else {
        for r in 0..h {
            super::poll(engine, r)?;
            for col in 0..w {
                for k in 0..channels {
                    let v = sample(&p, k, r, col);
                    if bytes_per_sample == 2 {
                        out.extend((v as u16).to_be_bytes());
                    } else {
                        out.push(v as u8);
                    }
                }
            }
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------- reading

struct Header {
    magic: u8,
    w: usize,
    h: usize,
    max: u32,
    /// Offset of the raster.
    data: usize,
}

const BAD: &str = "PNM file is truncated or damaged.";

/// Reads the next decimal token (skipping whitespace and comments).
fn token(bytes: &[u8], pos: &mut usize) -> Result<u64> {
    loop {
        match bytes.get(*pos) {
            Some(b'#') => {
                while let Some(&b) = bytes.get(*pos) {
                    *pos += 1;
                    if b == b'\n' || b == b'\r' {
                        break;
                    }
                }
            }
            Some(&b) if is_space(b) => *pos += 1,
            Some(_) => break,
            None => return Err(BAD.into()),
        }
    }
    let start = *pos;
    let mut v: u64 = 0;
    while let Some(&b) = bytes.get(*pos) {
        if !b.is_ascii_digit() {
            break;
        }
        v = v
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(b - b'0')))
            .ok_or(BAD)?;
        *pos += 1;
    }
    if *pos == start {
        return Err(BAD.into());
    }
    Ok(v)
}

fn header(bytes: &[u8]) -> Result<Header> {
    let magic = match bytes.get(..2) {
        Some([b'P', m @ b'1'..=b'6']) => *m,
        _ => return Err(BAD.into()),
    };
    let mut pos = 2;
    let w = usize::try_from(token(bytes, &mut pos)?).map_err(|_| BAD)?;
    let h = usize::try_from(token(bytes, &mut pos)?).map_err(|_| BAD)?;
    let max = if matches!(magic, b'1' | b'4') {
        1
    } else {
        let m = token(bytes, &mut pos)?;
        if !(1..=65535).contains(&m) {
            return Err(format!("imread: PNM maxval {m} is outside 1 to 65535"));
        }
        m as u32
    };
    // Raw rasters start after exactly one whitespace byte.
    if magic >= b'4' {
        if !bytes.get(pos).is_some_and(|&b| is_space(b)) {
            return Err(BAD.into());
        }
        pos += 1;
    }
    Ok(Header {
        magic,
        w,
        h,
        max,
        data: pos,
    })
}

pub(in crate::engine) fn read(engine: &Engine, bytes: &[u8], count: usize) -> Result<Vec<Value>> {
    let hd = header(bytes)?;
    let channels = if matches!(hd.magic, b'3' | b'6') {
        3
    } else {
        1
    };
    guard("PNM", hd.h, hd.w, channels)?;
    let n = hd.w * hd.h * channels;
    let raster_len = match hd.magic {
        b'4' => hd.w.div_ceil(8).checked_mul(hd.h),
        b'5' | b'6' => n.checked_mul(if hd.max > 255 { 2 } else { 1 }),
        _ => Some(n), // At least one byte per plain sample, including packed PBM digits.
    }
    .ok_or(BAD)?;
    if bytes.len().saturating_sub(hd.data) < raster_len {
        return Err(BAD.into());
    }
    let needed = n
        .checked_mul(16)
        .and_then(|v| v.checked_add(bytes.len()))
        .ok_or(BAD)?;
    if needed
        > super::super::limits::memory_bytes(&engine.limits)
            .saturating_sub(engine.workspace_bytes())
    {
        return Err(super::super::limits::memory_error(
            "imread: PNM workspace",
            &engine.limits,
        ));
    }
    engine.preflight_elements(n)?;
    let mut samples = Vec::with_capacity(n);
    match hd.magic {
        b'1' => {
            // Plain PBM digits need not be separated.
            let mut pos = hd.data;
            while samples.len() < n {
                match bytes.get(pos) {
                    Some(b'0') => samples.push(1.),
                    Some(b'1') => samples.push(0.),
                    Some(b'#') => {
                        while bytes.get(pos).is_some_and(|&b| b != b'\n' && b != b'\r') {
                            pos += 1;
                        }
                    }
                    Some(&b) if is_space(b) => {}
                    _ => return Err(BAD.into()),
                }
                pos += 1;
                super::poll(engine, pos)?;
            }
        }
        b'2' | b'3' => {
            let mut pos = hd.data;
            while samples.len() < n {
                let v = token(bytes, &mut pos)?;
                if v > u64::from(hd.max) {
                    return Err(format!(
                        "imread: PNM sample {v} exceeds the maxval {}",
                        hd.max
                    ));
                }
                samples.push(v as f64);
                super::poll(engine, samples.len())?;
            }
        }
        b'4' => {
            let stride = hd.w.div_ceil(8);
            let body = bytes.get(hd.data..hd.data + stride * hd.h).ok_or(BAD)?;
            for r in 0..hd.h {
                super::poll(engine, r)?;
                for col in 0..hd.w {
                    let bit = (body[r * stride + col / 8] >> (7 - col % 8)) & 1;
                    samples.push(f64::from(1 - bit));
                }
            }
        }
        _ => {
            let wide = hd.max > 255;
            let len = n * if wide { 2 } else { 1 };
            let body = bytes.get(hd.data..hd.data + len).ok_or(BAD)?;
            if wide {
                samples.extend(
                    body.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| f64::from(u16::from_be_bytes(*b))),
                );
            } else {
                samples.extend(body.iter().map(|&b| f64::from(b)));
            }
            engine.check_cancel()?;
        }
    }
    let kind = if matches!(hd.magic, b'1' | b'4') {
        Kind::Logical
    } else if hd.max > 255 {
        Kind::Typed(NumericClass::Uint16)
    } else {
        Kind::Typed(NumericClass::Uint8)
    };
    let mut values = vec![image_value(engine, hd.h, hd.w, channels, kind, &samples)?];
    while values.len() < count.min(3) {
        values.push(empty());
    }
    Ok(values)
}

// ------------------------------------------------------------------- imfinfo

pub(in crate::engine) fn info(bytes: &[u8]) -> Result<(Vec<&'static str>, Vec<Value>)> {
    let hd = header(bytes)?;
    let (format, color, channels) = match hd.magic {
        b'1' | b'4' => ("PBM", "grayscale", 1),
        b'2' | b'5' => ("PGM", "grayscale", 1),
        _ => ("PPM", "truecolor", 3),
    };
    let bits = if hd.max == 1 && channels == 1 {
        1
    } else {
        32 - hd.max.leading_zeros()
    };
    let num = |v: f64| Value::Matrix(Matrix::scalar(v));
    let names = vec![
        "Format",
        "FormatVersion",
        "Width",
        "Height",
        "BitDepth",
        "ColorType",
        "FormatSignature",
        "Encoding",
        "MaxValue",
        "ImageDataOffset",
    ];
    let vals = vec![
        Value::Text(format.to_owned()),
        Value::Text(String::new()),
        num(hd.w as f64),
        num(hd.h as f64),
        num(f64::from(bits * channels)),
        Value::Text(color.to_owned()),
        Value::Text(format!("P{}", hd.magic as char)),
        Value::Text(if hd.magic <= b'3' { "ASCII" } else { "rawbits" }.to_owned()),
        num(f64::from(hd.max)),
        num(hd.data as f64),
    ];
    Ok((names, vals))
}
