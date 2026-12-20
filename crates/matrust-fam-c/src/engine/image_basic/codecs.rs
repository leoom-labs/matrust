//! JPEG, BMP and TIFF for imread, imwrite and imfinfo (PNG stays in
//! files_more). Pixels go through the `image` crate of the desktop build;
//! imfinfo reads the headers itself (JPEG SOF markers, the BMP info header,
//! the first TIFF IFD), so it works in every build.
#[cfg(feature = "plot-export")]
use super::{Img, Kind, image, numbers, text, text_list, to_value};
#[cfg(feature = "plot-export")]
use crate::NumericClass;
use crate::engine::{Engine, Value};
use crate::{Array, CellArray, Matrix, Result};
use std::collections::HashSet;
use std::path::Path;

/// The formats of this module, by their imformats extension.
pub(in crate::engine) fn handles(format: &str) -> bool {
    matches!(format, "jpg" | "bmp" | "tif")
}

#[cfg_attr(not(feature = "plot-export"), allow(dead_code))]
fn label(format: &str) -> &'static str {
    match format {
        "jpg" => "JPEG",
        "bmp" => "BMP",
        _ => "TIFF",
    }
}

fn empty() -> Value {
    Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new()).expect("empty matrix"))
}
fn num(v: f64) -> Value {
    Value::Matrix(Matrix::scalar(v))
}
fn row(values: &[f64]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        1,
        values.len(),
        values.to_vec(),
    )?))
}
fn text_value(s: impl Into<String>) -> Value {
    Value::Text(s.into())
}

// ------------------------------------------------------------------- imfinfo

fn u16_le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32_le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// imfinfo fields after FileSize, one row per page (1 row for JPEG/BMP, N rows for TIFF).
pub(in crate::engine) fn info_pages(
    engine: &mut Engine,
    bytes: &[u8],
    format: &str,
) -> Result<(Vec<&'static str>, Vec<Vec<Value>>)> {
    match format {
        "jpg" => {
            let (names, vals) = jpeg_info(engine, bytes)?;
            Ok((names, vec![vals]))
        }
        "bmp" => {
            let (names, vals) = bmp_info(bytes)?;
            Ok((names, vec![vals]))
        }
        _ => tiff_info_pages(engine, bytes),
    }
}

fn jpeg_info(engine: &Engine, bytes: &[u8]) -> Result<(Vec<&'static str>, Vec<Value>)> {
    const BAD: &str = "JPEG file is truncated or damaged.";
    let mut pos = 2;
    let mut frame = None;
    let mut comments = Vec::new();
    while pos + 4 <= bytes.len() {
        if bytes[pos] != 0xFF {
            return Err(BAD.into());
        }
        let marker = bytes[pos + 1];
        if marker == 0xFF {
            pos += 1;
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            pos += 2;
            continue;
        }
        let length = usize::from(u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]));
        let body = bytes.get(pos + 4..pos + 2 + length).ok_or(BAD)?;
        match marker {
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) && body.len() >= 6 => {
                let precision = body[0];
                let height = u16::from_be_bytes([body[1], body[2]]);
                let width = u16::from_be_bytes([body[3], body[4]]);
                frame = Some((marker, precision, height, width, body[5]));
            }
            0xFE => comments.push(body.iter().map(|&b| char::from(b)).collect::<String>()),
            _ => {}
        }
        pos += 2 + length;
    }
    let (marker, precision, height, width, samples) = frame.ok_or(BAD)?;
    let color = match samples {
        1 => "grayscale",
        3 => "truecolor",
        _ => "CMYK",
    };
    let method = if marker >= 0xC9 {
        "Arithmetic"
    } else {
        "Huffman"
    };
    let process = match marker & 0x03 {
        2 => "Progressive",
        3 => "Lossless",
        _ => "Sequential",
    };
    let slots = comments
        .into_iter()
        .map(|c| text_value(c).array(&engine.cancel).map(std::sync::Arc::new))
        .collect::<Result<Vec<_>>>()?;
    let n = slots.len();
    let comment = Value::Container(Array::Cell(CellArray::from_shared(
        usize::from(n > 0),
        n,
        slots,
        &engine.cancel,
    )?));
    Ok((
        vec![
            "Format",
            "FormatVersion",
            "Width",
            "Height",
            "BitDepth",
            "ColorType",
            "FormatSignature",
            "NumberOfSamples",
            "CodingMethod",
            "CodingProcess",
            "Comment",
        ],
        vec![
            text_value("jpg"),
            text_value(""),
            num(f64::from(width)),
            num(f64::from(height)),
            num(f64::from(precision) * f64::from(samples)),
            text_value(color),
            text_value(""),
            num(f64::from(samples)),
            text_value(method),
            text_value(process),
            comment,
        ],
    ))
}

fn bmp_info(bytes: &[u8]) -> Result<(Vec<&'static str>, Vec<Value>)> {
    const BAD: &str = "BMP file is truncated or damaged.";
    let header = u32_le(bytes, 14).ok_or(BAD)? as usize;
    let (width, height, depth, compression, used) = if header == 12 {
        (
            f64::from(u16_le(bytes, 18).ok_or(BAD)?),
            f64::from(u16_le(bytes, 20).ok_or(BAD)?),
            u16_le(bytes, 24).ok_or(BAD)?,
            0,
            0,
        )
    } else {
        (
            f64::from(u32_le(bytes, 18).ok_or(BAD)? as i32),
            f64::from((u32_le(bytes, 22).ok_or(BAD)? as i32).unsigned_abs()),
            u16_le(bytes, 28).ok_or(BAD)?,
            u32_le(bytes, 30).ok_or(BAD)?,
            u32_le(bytes, 46).ok_or(BAD)?,
        )
    };
    let version = match header {
        12 => "Version 2 (Microsoft Windows 2.x)",
        40 => "Version 3 (Microsoft Windows 3.x)",
        108 => "Version 4 (Microsoft Windows 95)",
        124 => "Version 5 (Microsoft Windows 2000)",
        _ => "Unknown",
    };
    let entries = if depth <= 8 {
        if used > 0 {
            used as usize
        } else {
            1usize << depth
        }
    } else {
        0
    };
    // Palette: BGR(A) entries right after the info header.
    let width_entry = if header == 12 { 3 } else { 4 };
    let start = 14 + header;
    // Bound the palette by the file size before it is allocated (the header
    // can claim up to 2^32 entries); the loop below checks each entry.
    if entries > bytes.len() / width_entry {
        return Err(BAD.into());
    }
    let mut map = vec![0.; entries * 3];
    for e in 0..entries {
        let at = start + e * width_entry;
        let entry = bytes.get(at..at + 3).ok_or(BAD)?;
        for (k, &b) in [entry[2], entry[1], entry[0]].iter().enumerate() {
            map[k * entries + e] = f64::from(b) / 255.;
        }
    }
    let colormap = if entries > 0 {
        Value::Matrix(Matrix::from_column_vec(entries, 3, map)?)
    } else {
        empty()
    };
    let compression = match compression {
        0 => "none",
        1 => "8-bit RLE",
        2 => "4-bit RLE",
        3 => "bitfields",
        _ => "unknown",
    };
    Ok((
        vec![
            "Format",
            "FormatVersion",
            "Width",
            "Height",
            "BitDepth",
            "ColorType",
            "FormatSignature",
            "NumColormapEntries",
            "Colormap",
            "CompressionType",
        ],
        vec![
            text_value("bmp"),
            text_value(version),
            num(width),
            num(height),
            num(f64::from(depth)),
            text_value(if depth <= 8 { "indexed" } else { "truecolor" }),
            text_value("BM"),
            num(entries as f64),
            colormap,
            text_value(compression),
        ],
    ))
}

fn tiff_info_pages(
    engine: &mut Engine,
    bytes: &[u8],
) -> Result<(Vec<&'static str>, Vec<Vec<Value>>)> {
    const BAD: &str = "TIFF file is truncated or damaged.";
    const MAX_PAGES: usize = 3000;
    const PAGE_OVERHEAD: usize = 1024;
    const MAX_META_BYTES: usize = 64 * 1024 * 1024;
    let budget = crate::engine::limits::memory_bytes(&engine.limits).min(MAX_META_BYTES);
    let mut kept_bytes: usize = 0;
    let little = bytes.starts_with(b"II");
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = bytes.get(at..at + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    let u64_at = |at: usize| -> Option<u64> {
        let b: [u8; 8] = bytes.get(at..at + 8)?.try_into().ok()?;
        Some(if little {
            u64::from_le_bytes(b)
        } else {
            u64::from_be_bytes(b)
        })
    };
    let big = match u16_at(2) {
        Some(42) => false,
        Some(43) => {
            if u16_at(4) != Some(8) || u16_at(6) != Some(0) {
                return Err(BAD.into());
            }
            true
        }
        _ => return Err(BAD.into()),
    };
    let signature: &[f64] = match (little, big) {
        (true, false) => &[73., 73., 42., 0.],
        (false, false) => &[77., 77., 0., 42.],
        (true, true) => &[73., 73., 43., 0.],
        (false, true) => &[77., 77., 0., 43.],
    };
    let byte_order = if little {
        "little-endian"
    } else {
        "big-endian"
    };
    let names = vec![
        "Format",
        "FormatVersion",
        "Width",
        "Height",
        "BitDepth",
        "ColorType",
        "FormatSignature",
        "ByteOrder",
        "BitsPerSample",
        "SamplesPerPixel",
        "Compression",
        "PhotometricInterpretation",
        "ImageDescription",
        "XResolution",
        "YResolution",
        "ResolutionUnit",
        "RowsPerStrip",
    ];
    let mut visited = HashSet::new();
    let mut ifd = if big {
        usize::try_from(u64_at(8).ok_or(BAD)?).map_err(|_| BAD)?
    } else {
        u32_at(4).ok_or(BAD)? as usize
    };
    let (count_len, entry_size, inline_limit, val_off) = if big {
        (8usize, 20usize, 8usize, 12usize)
    } else {
        (2usize, 12usize, 4usize, 8usize)
    };
    let mut pages = Vec::new();
    while ifd != 0 {
        engine.check_cancel()?;
        if !visited.insert(ifd) {
            return Err(BAD.into());
        }
        if pages.len() >= MAX_PAGES {
            return Err(format!(
                "imfinfo: TIFF IFD count exceeds the {MAX_PAGES}-page limit"
            ));
        }
        kept_bytes = kept_bytes
            .checked_add(PAGE_OVERHEAD)
            .ok_or("imfinfo: TIFF metadata exceeds the memory limit")?;
        if kept_bytes > budget {
            return Err("imfinfo: TIFF metadata exceeds the memory limit".into());
        }
        engine.charge(PAGE_OVERHEAD.div_ceil(8))?;
        let count = if big {
            usize::try_from(u64_at(ifd).ok_or(BAD)?).map_err(|_| BAD)?
        } else {
            usize::from(u16_at(ifd).ok_or(BAD)?)
        };
        let entries_start = ifd.checked_add(count_len).ok_or(BAD)?;
        let next_pos = entries_start
            .checked_add(entry_size.checked_mul(count).ok_or(BAD)?)
            .filter(|&end| end <= bytes.len())
            .ok_or(BAD)?;
        let (mut width, mut height, mut samples, mut photometric) = (0u32, 0u32, 1u32, 1u32);
        let mut compression = 1u32;
        let mut bits = vec![1u32];
        let mut description: Option<String> = None;
        let mut x_res: Option<f64> = None;
        let mut y_res: Option<f64> = None;
        let mut res_unit: Option<u32> = None;
        let mut rows_per_strip: Option<u32> = None;
        for e in 0..count {
            if e & 255 == 0 {
                engine.check_cancel()?;
            }
            let at = entries_start + entry_size * e;
            let tag = u16_at(at).ok_or(BAD)?;
            let kind = u16_at(at + 2).ok_or(BAD)?;
            let n = if big {
                usize::try_from(u64_at(at + 4).ok_or(BAD)?).map_err(|_| BAD)?
            } else {
                u32_at(at + 4).ok_or(BAD)? as usize
            };
            let offset_at = |at: usize| -> Option<usize> {
                if big {
                    usize::try_from(u64_at(at + val_off)?).ok()
                } else {
                    Some(u32_at(at + val_off)? as usize)
                }
            };
            let value = |k: usize| -> Option<u32> {
                let size = match kind {
                    3 => 2,
                    16 => 8,
                    _ => 4,
                };
                let base = if n.checked_mul(size)? <= inline_limit {
                    at + val_off
                } else {
                    offset_at(at)?
                };
                match kind {
                    3 => u16_at(base + k * 2).map(u32::from),
                    16 => u32::try_from(u64_at(base + k * 8)?).ok(),
                    _ => u32_at(base + k * 4),
                }
            };
            let rational = || -> Option<f64> {
                if kind != 5 || n == 0 {
                    return None;
                }
                let base = if big && n == 1 {
                    at + val_off
                } else {
                    offset_at(at)?
                };
                let num = u32_at(base)?;
                let den = u32_at(base + 4)?;
                if den == 0 {
                    None
                } else {
                    Some(f64::from(num) / f64::from(den))
                }
            };
            match tag {
                256 => width = value(0).ok_or(BAD)?,
                257 => height = value(0).ok_or(BAD)?,
                258 => {
                    bits = (0..n.min(16))
                        .map(&value)
                        .collect::<Option<Vec<_>>>()
                        .ok_or(BAD)?
                }
                259 => compression = value(0).ok_or(BAD)?,
                262 => photometric = value(0).ok_or(BAD)?,
                270 if kind == 2 => {
                    let base = if n <= inline_limit {
                        at + val_off
                    } else {
                        offset_at(at).ok_or(BAD)?
                    };
                    let slice = bytes
                        .get(base..base.checked_add(n).ok_or(BAD)?)
                        .ok_or(BAD)?;
                    let trimmed = slice.strip_suffix(&[0]).unwrap_or(slice);
                    // Account for UTF-8 String and UTF-16 CharArray conversion in fl2_imfinfo.
                    let desc_bytes = trimmed
                        .len()
                        .checked_mul(2)
                        .ok_or("imfinfo: TIFF metadata exceeds the memory limit")?;
                    kept_bytes = kept_bytes
                        .checked_add(desc_bytes)
                        .ok_or("imfinfo: TIFF metadata exceeds the memory limit")?;
                    if kept_bytes > budget {
                        return Err("imfinfo: TIFF metadata exceeds the memory limit".into());
                    }
                    engine.charge(desc_bytes.div_ceil(8))?;
                    let mut s = String::new();
                    s.try_reserve(trimmed.len())
                        .map_err(|_| "imfinfo: unable to allocate TIFF ImageDescription")?;
                    for &b in trimmed {
                        s.push(char::from(b));
                    }
                    description = Some(s);
                }
                277 => samples = value(0).ok_or(BAD)?,
                278 => rows_per_strip = value(0),
                282 => x_res = rational(),
                283 => y_res = rational(),
                296 => res_unit = value(0),
                _ => {}
            }
        }
        // A BitsPerSample tag with count 0 names no depth: the file is damaged.
        let per_sample = f64::from(*bits.first().ok_or(BAD)?);
        let color = match photometric {
            2 | 6 | 8 | 9 => "truecolor",
            3 => "indexed",
            5 => "CMYK",
            _ => "grayscale",
        };
        let comp_name = match compression {
            1 => "Uncompressed",
            2 => "CCITT",
            3 => "CCITT Group 3",
            4 => "CCITT Group 4",
            5 => "LZW",
            7 => "JPEG",
            8 | 32946 => "Deflate",
            32773 => "PackBits",
            _ => "Unknown",
        };
        let photo_name = match photometric {
            0 => "WhiteIsZero",
            1 => "BlackIsZero",
            2 => "RGB",
            3 => "RGB Palette",
            5 => "CMYK",
            6 => "YCbCr",
            8 => "CIELab",
            9 => "ICCLab",
            _ => "Unknown",
        };
        let unit_val = match res_unit {
            Some(1) => text_value("None"),
            Some(2) => text_value("Inch"),
            Some(3) => text_value("Centimeter"),
            Some(_) => text_value("Unknown"),
            None => empty(),
        };
        pages.push(vec![
            text_value("tif"),
            empty(),
            num(f64::from(width)),
            num(f64::from(height)),
            num(per_sample * f64::from(samples)),
            text_value(color),
            row(signature)?,
            text_value(byte_order),
            row(&bits.iter().map(|&b| f64::from(b)).collect::<Vec<_>>())?,
            num(f64::from(samples)),
            text_value(comp_name),
            text_value(photo_name),
            description.map_or_else(empty, text_value),
            x_res.map_or_else(empty, num),
            y_res.map_or_else(empty, num),
            unit_val,
            rows_per_strip.map_or_else(empty, |r| num(f64::from(r))),
        ]);
        ifd = if big {
            u64_at(next_pos)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(0)
        } else {
            u32_at(next_pos).unwrap_or(0) as usize
        };
    }
    if pages.is_empty() {
        return Err(BAD.into());
    }
    Ok((names, pages))
}

// -------------------------------------------------------------- imread/write

#[cfg(not(feature = "plot-export"))]
pub(in crate::engine) fn read(_: &Engine, _: &[u8], _: &str, _: usize) -> Result<Vec<Value>> {
    Err("imread: JPEG/BMP/TIFF need the desktop build".into())
}

#[cfg(not(feature = "plot-export"))]
pub(in crate::engine) fn write(
    _: &Engine,
    _: &Value,
    _: Option<&Value>,
    _: &str,
    _: &[(String, &Value)],
    _: &Path,
    _: u64,
) -> Result<Vec<u8>> {
    Err("imwrite: JPEG/BMP/TIFF need the desktop build".into())
}

/// Planes of interleaved samples (`channels` per pixel, row-major) as an
/// H-by-W(-by-C) image of `kind`.
#[cfg(feature = "plot-export")]
fn planes(h: usize, w: usize, channels: usize, keep: &[usize], kind: Kind, samples: &[f64]) -> Img {
    let n = h * w;
    let mut data = vec![0.; n * keep.len()];
    for (k, &ch) in keep.iter().enumerate() {
        for c in 0..w {
            for r in 0..h {
                data[k * n + c * h + r] = samples[(r * w + c) * channels + ch];
            }
        }
    }
    Img {
        h,
        w,
        c: keep.len(),
        kind,
        data,
    }
}

#[cfg(feature = "plot-export")]
pub(in crate::engine) fn read(
    engine: &Engine,
    bytes: &[u8],
    format: &str,
    count: usize,
) -> Result<Vec<Value>> {
    use image::{DynamicImage, ImageDecoder, codecs};
    use std::io::Cursor;
    let fail =
        |e: image::ImageError| format!("imread: cannot decode the {} file: {e}", label(format));
    // Size guard before decoding (the dense element limit, as for PNG).
    let guard = |(w, h): (u32, u32), channels: usize| -> Result<()> {
        let (w, h) = (w as usize, h as usize);
        if w == 0 || h == 0 {
            return Err(format!("{} image has no pixels.", label(format)));
        }
        Matrix::checked_len(h, w.checked_mul(channels).ok_or("Image is too large.")?)?;
        Ok(())
    };
    // CCITT-compressed (bilevel fax) TIFF pages have their own decoder.
    if format == "tif"
        && let Some(values) = crate::engine::image_ccitt::read(engine, bytes, count)?
    {
        return Ok(values);
    }
    // 12-bit sequential and lossless JPEG files have their own decoder.
    if format == "jpg"
        && let Some(values) = crate::engine::image_jpeg_ext::read(engine, bytes, count)?
    {
        return Ok(values);
    }
    let mut map = None;
    let decoded = match format {
        "jpg" => {
            let d = codecs::jpeg::JpegDecoder::new(Cursor::new(bytes)).map_err(fail)?;
            guard(d.dimensions(), usize::from(d.color_type().channel_count()))?;
            DynamicImage::from_decoder(d).map_err(fail)?
        }
        "bmp" => {
            let mut d = codecs::bmp::BmpDecoder::new(Cursor::new(bytes)).map_err(fail)?;
            if let Some(palette) = d.get_palette() {
                // Indexed BMP: the indices (0-based, uint8) and the colormap
                // of the header's colours-used count (the decoder pads to 2^bits).
                let used = u32_le(bytes, 46)
                    .filter(|_| u32_le(bytes, 14) >= Some(40))
                    .unwrap_or(0) as usize;
                let k = if used > 0 {
                    used.min(palette.len())
                } else {
                    palette.len()
                };
                let mut m = vec![0.; k * 3];
                for (e, entry) in palette.iter().take(k).enumerate() {
                    for c in 0..3 {
                        m[c * k + e] = f64::from(entry[c]) / 255.;
                    }
                }
                map = Some(Value::Matrix(Matrix::from_column_vec(k, 3, m)?));
                d.set_indexed_color(true);
            }
            guard(d.dimensions(), usize::from(d.color_type().channel_count()))?;
            DynamicImage::from_decoder(d).map_err(fail)?
        }
        _ => {
            let d = codecs::tiff::TiffDecoder::new(Cursor::new(bytes)).map_err(fail)?;
            guard(d.dimensions(), usize::from(d.color_type().channel_count()))?;
            DynamicImage::from_decoder(d).map_err(fail)?
        }
    };
    engine.check_cancel()?;
    let (w, h) = (decoded.width() as usize, decoded.height() as usize);
    let u8 = Kind::Typed(NumericClass::Uint8);
    let u16 = Kind::Typed(NumericClass::Uint16);
    let (channels, kind, samples): (usize, Kind, Vec<f64>) = match &decoded {
        DynamicImage::ImageLuma8(b) => (1, u8, b.iter().map(|&v| f64::from(v)).collect()),
        DynamicImage::ImageLumaA8(b) => (2, u8, b.iter().map(|&v| f64::from(v)).collect()),
        DynamicImage::ImageRgb8(b) => (3, u8, b.iter().map(|&v| f64::from(v)).collect()),
        DynamicImage::ImageRgba8(b) => (4, u8, b.iter().map(|&v| f64::from(v)).collect()),
        DynamicImage::ImageLuma16(b) => (1, u16, b.iter().map(|&v| f64::from(v)).collect()),
        DynamicImage::ImageLumaA16(b) => (2, u16, b.iter().map(|&v| f64::from(v)).collect()),
        DynamicImage::ImageRgb16(b) => (3, u16, b.iter().map(|&v| f64::from(v)).collect()),
        DynamicImage::ImageRgba16(b) => (4, u16, b.iter().map(|&v| f64::from(v)).collect()),
        other => {
            let b = other.to_rgba32f();
            (4, Kind::Double, b.iter().map(|&v| f64::from(v)).collect())
        }
    };
    let colour: &[usize] = if channels >= 3 { &[0, 1, 2] } else { &[0] };
    let mut values = vec![to_value(
        engine,
        planes(h, w, channels, colour, kind, &samples),
    )?];
    if count >= 2 {
        values.push(map.unwrap_or_else(empty));
    }
    if count >= 3 {
        // JPEG and BMP alpha is not returned (as for the reference); TIFF keeps it.
        values.push(if format == "tif" && (channels == 2 || channels == 4) {
            to_value(
                engine,
                planes(h, w, channels, &[channels - 1], kind, &samples),
            )?
        } else {
            empty()
        });
    }
    Ok(values)
}

/// 8-bit (or 16-bit for TIFF uint16) samples of an image for writing.
#[cfg(feature = "plot-export")]
fn levels(img: &Img, sixteen: bool) -> Vec<u16> {
    let top = if sixteen { 65535. } else { 255. };
    let (h, w, c) = (img.h, img.w, img.c);
    let n = h * w;
    let mut out = Vec::with_capacity(n * c);
    for r in 0..h {
        for col in 0..w {
            for k in 0..c {
                let v = img.data[k * n + col * h + r];
                let level = match img.kind {
                    Kind::Typed(NumericClass::Uint8) if sixteen => v * 257.,
                    Kind::Typed(NumericClass::Uint8) => v,
                    Kind::Typed(NumericClass::Uint16) if sixteen => v,
                    Kind::Typed(NumericClass::Uint16) => (v / 257.).round(),
                    Kind::Logical => v * top,
                    // Floating data: [0, 1] scaled, NaN as the top level (as PNG).
                    _ if v.is_nan() => top,
                    _ => (v.clamp(0., 1.) * top).round(),
                };
                out.push(level as u16);
            }
        }
    }
    out
}

#[cfg(feature = "plot-export")]
fn f64_to_rational(v: f64) -> tiff::encoder::Rational {
    if v.fract() == 0. && v <= f64::from(u32::MAX) {
        tiff::encoder::Rational { n: v as u32, d: 1 }
    } else {
        let d = 10_000u32;
        let n = (v * f64::from(d)).round().min(f64::from(u32::MAX)) as u32;
        tiff::encoder::Rational { n, d }
    }
}

#[cfg(feature = "plot-export")]
fn inject_jpeg_comments(bytes: &mut Vec<u8>, comments: &[String]) -> Result<()> {
    if comments.is_empty() || bytes.len() < 2 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Ok(());
    }
    let mut insert_at = 2usize;
    if bytes.len() >= 6 && bytes[2] == 0xFF && bytes[3] == 0xE0 {
        let app0_len = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        if 4 + app0_len <= bytes.len() {
            insert_at = 4 + app0_len;
        }
    }
    let mut com_bytes = Vec::new();
    for comment in comments {
        let raw: Vec<u8> = comment
            .chars()
            .map(|c| u8::try_from(c as u32).unwrap_or(b'?'))
            .collect();
        if raw.len() > 65533 {
            return Err("imwrite: JPEG Comment exceeds 65533 bytes".into());
        }
        let seg_len = (raw.len() + 2) as u16;
        com_bytes.extend_from_slice(&[0xFF, 0xFE]);
        com_bytes.extend_from_slice(&seg_len.to_be_bytes());
        com_bytes.extend_from_slice(&raw);
    }
    bytes.splice(insert_at..insert_at, com_bytes);
    Ok(())
}

#[cfg(feature = "plot-export")]
fn append_tiff_page(mut existing: Vec<u8>, new_page: &[u8], limit: u64) -> Result<Vec<u8>> {
    const BAD: &str = "imwrite: cannot append to target: it is not a valid TIFF file";
    const MAX_PAGES: usize = 3000;
    let native_le = cfg!(target_endian = "little");
    let expected_sig: &[u8] = if native_le { b"II*\0" } else { b"MM\0*" };
    if existing.len() < 8 || &existing[..4] != expected_sig {
        return Err(BAD.into());
    }
    if new_page.len() < 8 || &new_page[..4] != expected_sig {
        return Err("imwrite: internal error encoding TIFF page".into());
    }
    let read_u16 = |b: &[u8], at: usize| -> Option<u16> {
        let s: [u8; 2] = b.get(at..at + 2)?.try_into().ok()?;
        Some(if native_le {
            u16::from_le_bytes(s)
        } else {
            u16::from_be_bytes(s)
        })
    };
    let read_u32 = |b: &[u8], at: usize| -> Option<u32> {
        let s: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
        Some(if native_le {
            u32::from_le_bytes(s)
        } else {
            u32::from_be_bytes(s)
        })
    };
    let write_u32 = |b: &mut [u8], at: usize, val: u32| {
        let enc = if native_le {
            val.to_le_bytes()
        } else {
            val.to_be_bytes()
        };
        b[at..at + 4].copy_from_slice(&enc);
    };
    let mut visited = HashSet::new();
    let mut ifd = read_u32(&existing, 4).ok_or(BAD)? as usize;
    if ifd == 0 {
        return Err(BAD.into());
    }
    let last_next_slot = loop {
        if !visited.insert(ifd) || visited.len() >= MAX_PAGES {
            return Err(BAD.into());
        }
        let count = usize::from(read_u16(&existing, ifd).ok_or(BAD)?);
        let next_slot = ifd.checked_add(2 + 12 * count).ok_or(BAD)?;
        let next = read_u32(&existing, next_slot).ok_or(BAD)? as usize;
        if next == 0 {
            break next_slot;
        }
        ifd = next;
    };
    if existing.len() % 2 == 1 {
        existing.push(0);
    }
    let base = existing.len();
    let total = (base as u64).saturating_add((new_page.len() - 8) as u64);
    if total > limit || total > u64::from(u32::MAX) {
        return Err(format!("Output exceeds the {limit}-byte limit"));
    }
    let delta = u32::try_from(base - 8).map_err(|_| "TIFF file exceeds 4 GiB")?;
    let new_ifd_old = read_u32(new_page, 4).ok_or(BAD)?;
    let new_ifd_rel = usize::try_from(new_ifd_old)
        .ok()
        .and_then(|v| v.checked_sub(8))
        .ok_or(BAD)?;
    let mut relocated = new_page[8..].to_vec();
    let count = usize::from(read_u16(&relocated, new_ifd_rel).ok_or(BAD)?);
    for e in 0..count {
        let at = new_ifd_rel + 2 + 12 * e;
        let tag = read_u16(&relocated, at).ok_or(BAD)?;
        let ty = read_u16(&relocated, at + 2).ok_or(BAD)?;
        let n = read_u32(&relocated, at + 4).ok_or(BAD)? as usize;
        let elem_size: usize = match ty {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => return Err(BAD.into()),
        };
        let byte_len = n.checked_mul(elem_size).ok_or(BAD)?;
        if byte_len > 4 {
            let old_off = read_u32(&relocated, at + 8).ok_or(BAD)?;
            let new_off = old_off.checked_add(delta).ok_or("TIFF offset overflow")?;
            write_u32(&mut relocated, at + 8, new_off);
            if tag == 273 && ty == 4 {
                let arr_rel = (old_off as usize).checked_sub(8).ok_or(BAD)?;
                for k in 0..n {
                    let pos = arr_rel + 4 * k;
                    let s_old = read_u32(&relocated, pos).ok_or(BAD)?;
                    let s_new = s_old.checked_add(delta).ok_or("TIFF offset overflow")?;
                    write_u32(&mut relocated, pos, s_new);
                }
            }
        } else if tag == 273 {
            let old_off = read_u32(&relocated, at + 8).ok_or(BAD)?;
            let new_off = old_off.checked_add(delta).ok_or("TIFF offset overflow")?;
            write_u32(&mut relocated, at + 8, new_off);
        }
    }
    let linked_ifd = new_ifd_old
        .checked_add(delta)
        .ok_or("TIFF offset overflow")?;
    write_u32(&mut existing, last_next_slot, linked_ifd);
    existing.extend_from_slice(&relocated);
    Ok(existing)
}

/// Optional TIFF tags written by `write_tiff_image`.
#[cfg(feature = "plot-export")]
#[derive(Clone, Copy)]
struct TiffTags<'a> {
    description: Option<&'a str>,
    resolution: Option<[f64; 2]>,
    rows_per_strip: Option<u32>,
    photometric_override: Option<u16>,
}

#[cfg(feature = "plot-export")]
fn write_tiff_image<C: tiff::encoder::colortype::ColorType>(
    enc: &mut tiff::encoder::TiffEncoder<&mut std::io::Cursor<&mut Vec<u8>>>,
    width: u32,
    height: u32,
    data: &[C::Inner],
    tags: &TiffTags<'_>,
) -> Result<()>
where
    [C::Inner]: tiff::encoder::TiffValue,
{
    let TiffTags {
        description,
        resolution,
        rows_per_strip,
        photometric_override,
    } = *tags;
    let fail = |e: tiff::TiffError| format!("imwrite: cannot encode the TIFF file: {e}");
    let mut img = enc.new_image::<C>(width, height).map_err(fail)?;
    if let Some(rps) = rows_per_strip {
        img.rows_per_strip(rps).map_err(fail)?;
    }
    if let Some([xr, yr]) = resolution {
        img.resolution_unit(tiff::tags::ResolutionUnit::Inch);
        img.x_resolution(f64_to_rational(xr));
        img.y_resolution(f64_to_rational(yr));
    }
    if let Some(desc) = description {
        img.encoder()
            .write_tag(tiff::tags::Tag::ImageDescription, desc)
            .map_err(fail)?;
    }
    if let Some(photo) = photometric_override {
        img.encoder()
            .write_tag(tiff::tags::Tag::PhotometricInterpretation, photo)
            .map_err(fail)?;
    }
    img.write_data(data).map_err(fail)?;
    Ok(())
}

#[cfg(feature = "plot-export")]
pub(in crate::engine) fn write(
    engine: &Engine,
    value: &Value,
    map: Option<&Value>,
    format: &str,
    pairs: &[(String, &Value)],
    path: &Path,
    limit: u64,
) -> Result<Vec<u8>> {
    use image::{ExtendedColorType, ImageEncoder, codecs};
    let mut img = image(engine, "imwrite", value)?;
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
    let valid_channels = if format == "tif" {
        matches!(img.c, 1 | 3 | 4)
    } else {
        matches!(img.c, 1 | 3)
    };
    if !valid_channels {
        return Err(format!(
            "{} image data must be either MxN or MxNx3.",
            label(format)
        ));
    }
    let mut quality = 75.;
    let mut jpeg_depth = 8u32;
    let mut jpeg_lossless = false;
    let mut jpeg_comments: Vec<String> = Vec::new();
    let mut tiff_compression = tiff::encoder::Compression::Uncompressed;
    let mut tiff_ccitt = None;
    let mut tiff_colorspace: Option<String> = None;
    let mut tiff_description: Option<String> = None;
    let mut tiff_resolution: Option<[f64; 2]> = None;
    let mut tiff_rows_per_strip: Option<u32> = None;
    let mut tiff_append = false;
    for (key, v) in pairs {
        match (format, key.to_ascii_lowercase().as_str()) {
            ("jpg", "quality") => {
                let q = numbers(v)
                    .filter(|q| q.len() == 1)
                    .ok_or("Expected QUALITY to be a scalar with value <= 100.")?;
                if q[0].is_nan() || q[0] > 100. {
                    return Err("Expected QUALITY to be a scalar with value <= 100.".into());
                }
                if q[0] < 0. {
                    return Err("Expected QUALITY to be a scalar with value >= 0.".into());
                }
                quality = q[0];
            }
            ("jpg", "bitdepth") => {
                let d = numbers(v)
                    .filter(|x| x.len() == 1 && x[0].is_finite() && x[0].fract() == 0.)
                    .ok_or("imwrite: JPEG BitDepth must be 8, 12, or 16")?;
                jpeg_depth = match d[0] as i64 {
                    8 => 8,
                    12 => 12,
                    16 => 16,
                    _ => return Err("imwrite: JPEG BitDepth must be 8, 12, or 16".into()),
                };
            }
            ("jpg", "mode") => {
                let m = text(engine, v)
                    .map(|t| t.to_ascii_lowercase())
                    .ok_or("imwrite: JPEG Mode must be 'lossy' or 'lossless'")?;
                jpeg_lossless = match m.as_str() {
                    "lossy" => false,
                    "lossless" => true,
                    _ => return Err("imwrite: JPEG Mode must be 'lossy' or 'lossless'".into()),
                };
            }
            ("jpg", "comment") => {
                jpeg_comments = text_list(engine, v)
                    .ok_or("imwrite: JPEG Comment must be a string, character vector, or cell/string array of strings")?;
            }
            ("tif", "compression") => {
                let c = text(engine, v).map(|t| t.to_ascii_lowercase()).ok_or(
                    "imwrite: TIFF Compression must be 'none', 'packbits', 'lzw', 'deflate', 'ccitt', 'fax3', or 'fax4'",
                )?;
                tiff_ccitt = crate::engine::image_ccitt::scheme(&c);
                tiff_compression = match c.as_str() {
                    _ if tiff_ccitt.is_some() => tiff::encoder::Compression::Uncompressed,
                    "none" => tiff::encoder::Compression::Uncompressed,
                    "packbits" => tiff::encoder::Compression::Packbits,
                    "lzw" => tiff::encoder::Compression::Lzw,
                    "deflate" => {
                        tiff::encoder::Compression::Deflate(tiff::encoder::DeflateLevel::default())
                    }
                    "jpeg" => {
                        return Err(format!(
                            "imwrite: TIFF Compression '{c}' is not supported (supported: 'none', 'packbits', 'lzw', 'deflate', 'ccitt', 'fax3', 'fax4')"
                        ));
                    }
                    _ => {
                        return Err(format!(
                            "imwrite: invalid TIFF Compression '{c}'; expected 'none', 'packbits', 'lzw', 'deflate', 'ccitt', 'fax3', or 'fax4'"
                        ));
                    }
                };
            }
            ("tif", "colorspace") => {
                let cs = text(engine, v).map(|t| t.to_ascii_lowercase()).ok_or(
                    "imwrite: TIFF ColorSpace must be 'rgb', 'cmyk', 'cielab', or 'icclab'",
                )?;
                if !matches!(cs.as_str(), "rgb" | "cmyk" | "cielab" | "icclab") {
                    return Err(format!(
                        "imwrite: invalid TIFF ColorSpace '{cs}'; expected 'rgb', 'cmyk', 'cielab', or 'icclab'"
                    ));
                }
                tiff_colorspace = Some(cs);
            }
            ("tif", "description") => {
                tiff_description = Some(
                    text(engine, v)
                        .ok_or("imwrite: TIFF Description must be a string or character vector")?,
                );
            }
            ("tif", "resolution") => {
                let r = numbers(v)
                    .filter(|x| matches!(x.len(), 1 | 2))
                    .ok_or("imwrite: TIFF Resolution must be a positive scalar or 2-element vector [xres, yres]")?;
                if r.iter().any(|&x| !x.is_finite() || x <= 0.) {
                    return Err(
                        "imwrite: TIFF Resolution values must be finite and positive".into(),
                    );
                }
                tiff_resolution = Some(if r.len() == 1 {
                    [r[0], r[0]]
                } else {
                    [r[0], r[1]]
                });
            }
            ("tif", "rowsperstrip") => {
                let r = numbers(v)
                    .filter(|x| {
                        x.len() == 1
                            && x[0].is_finite()
                            && x[0] >= 1.
                            && x[0].fract() == 0.
                            && x[0] <= f64::from(u32::MAX)
                    })
                    .ok_or("imwrite: TIFF RowsPerStrip must be a positive integer scalar")?;
                tiff_rows_per_strip = Some(r[0] as u32);
            }
            ("tif", "writemode") => {
                let m = text(engine, v)
                    .map(|t| t.to_ascii_lowercase())
                    .ok_or("imwrite: TIFF WriteMode must be 'overwrite' or 'append'")?;
                tiff_append = match m.as_str() {
                    "overwrite" => false,
                    "append" => true,
                    _ => {
                        return Err(
                            "imwrite: TIFF WriteMode must be 'overwrite' or 'append'".into()
                        );
                    }
                };
            }
            (_, k) => {
                return Err(format!(
                    "imwrite: the {} parameter '{k}' is not supported yet",
                    label(format)
                ));
            }
        }
    }
    let (w, h) = (img.w, img.h);
    let width = u32::try_from(w).map_err(|_| "Image is too wide")?;
    let height = u32::try_from(h).map_err(|_| "Image is too tall")?;
    let mut buffer = Vec::new();
    let fail =
        |e: image::ImageError| format!("imwrite: cannot encode the {} file: {e}", label(format));
    // Indexed data with a colormap: a BMP palette; JPEG and TIFF get RGB.
    let mut palette = None;
    if let Some(map) = map {
        let m = image(engine, "imwrite", map)?;
        if m.c != 1 || m.w != 3 || m.h == 0 || m.h > 256 {
            return Err("The colormap must be a 1x3 to 256x3 array.".into());
        }
        if m.data.iter().any(|v| !(0. ..=1.).contains(v)) {
            return Err("Colormap values must be in the range [0, 1].".into());
        }
        if img.c != 1 {
            return Err("imwrite: an indexed image with a colormap must be 2-D".into());
        }
        let offset = if img.kind.is_float() { 1. } else { 0. };
        for v in &mut img.data {
            let x = *v - offset;
            if !(x >= 0. && x.fract() == 0. && x < m.h as f64) {
                return Err("Index values must be valid rows of the colormap.".into());
            }
            *v = x;
        }
        let entries: Vec<[u8; 3]> = (0..m.h)
            .map(|r| [0, 1, 2].map(|k| (m.data[k * m.h + r] * 255.).round() as u8))
            .collect();
        if format == "bmp" {
            img.kind = Kind::Typed(NumericClass::Uint8);
            palette = Some(entries);
        } else {
            let n = img.plane_len();
            let mut data = vec![0.; 3 * n];
            for i in 0..n {
                let e = entries[img.data[i] as usize];
                for k in 0..3 {
                    data[k * n + i] = f64::from(e[k]);
                }
            }
            img = Img {
                c: 3,
                kind: Kind::Typed(NumericClass::Uint8),
                data,
                ..img
            };
        }
    }
    if format == "tif"
        && let Some(cs) = tiff_colorspace.as_deref()
    {
        match cs {
            "cmyk" if img.c != 4 => {
                return Err("imwrite: TIFF ColorSpace 'cmyk' requires an MxNx4 image".into());
            }
            "rgb" | "cielab" | "icclab" if img.c != 3 => {
                return Err(format!(
                    "imwrite: TIFF ColorSpace '{cs}' requires an MxNx3 image"
                ));
            }
            _ => {}
        }
    }
    engine.check_cancel()?;
    if let Some(scheme) = tiff_ccitt {
        // Binary images only; the codec and its TIFF page are in image_ccitt.
        let options = crate::engine::image_ccitt::PageOptions {
            description: tiff_description.as_deref(),
            resolution: tiff_resolution,
            rows_per_strip: tiff_rows_per_strip,
        };
        let page = crate::engine::image_ccitt::write(engine, &img, scheme, &options, limit)?;
        return append_or_replace(page, tiff_append, path, limit);
    }
    // 'BitDepth' 12 or 16 and 'Mode' 'lossless': the codec is in image_jpeg_ext.
    if format == "jpg"
        && let Some(mut file) = crate::engine::image_jpeg_ext::write(
            engine,
            &img,
            jpeg_depth,
            jpeg_lossless,
            quality,
            limit,
        )?
    {
        inject_jpeg_comments(&mut file, &jpeg_comments)?;
        return Ok(file);
    }
    let sixteen = format == "tif" && img.kind == Kind::Typed(NumericClass::Uint16);
    let samples = levels(&img, sixteen);
    match format {
        "jpg" => {
            let color = if img.c == 1 {
                ExtendedColorType::L8
            } else {
                ExtendedColorType::Rgb8
            };
            let bytes: Vec<u8> = samples.iter().map(|&v| v as u8).collect();
            let q = quality.round().clamp(1., 100.) as u8;
            codecs::jpeg::JpegEncoder::new_with_quality(&mut buffer, q)
                .write_image(&bytes, width, height, color)
                .map_err(fail)?;
            inject_jpeg_comments(&mut buffer, &jpeg_comments)?;
        }
        "bmp" => {
            let color = if img.c == 1 {
                ExtendedColorType::L8
            } else {
                ExtendedColorType::Rgb8
            };
            let bytes: Vec<u8> = samples.iter().map(|&v| v as u8).collect();
            codecs::bmp::BmpEncoder::new(&mut buffer)
                .encode_with_palette(&bytes, width, height, color, palette.as_deref())
                .map_err(fail)?;
        }
        _ => {
            let photometric_override = match tiff_colorspace.as_deref() {
                Some("cielab") => Some(8u16),
                Some("icclab") => Some(9u16),
                _ => None,
            };
            let mut cursor = std::io::Cursor::new(&mut buffer);
            let mut encoder = tiff::encoder::TiffEncoder::new(&mut cursor)
                .map_err(|e| format!("imwrite: cannot encode the TIFF file: {e}"))?
                .with_compression(tiff_compression);
            let tags = TiffTags {
                description: tiff_description.as_deref(),
                resolution: tiff_resolution,
                rows_per_strip: tiff_rows_per_strip,
                photometric_override,
            };
            if sixteen {
                match img.c {
                    1 => write_tiff_image::<tiff::encoder::colortype::Gray16>(
                        &mut encoder,
                        width,
                        height,
                        &samples,
                        &tags,
                    )?,
                    3 => write_tiff_image::<tiff::encoder::colortype::RGB16>(
                        &mut encoder,
                        width,
                        height,
                        &samples,
                        &tags,
                    )?,
                    _ => write_tiff_image::<tiff::encoder::colortype::CMYK16>(
                        &mut encoder,
                        width,
                        height,
                        &samples,
                        &tags,
                    )?,
                }
            } else {
                let bytes: Vec<u8> = samples.iter().map(|&v| v as u8).collect();
                match img.c {
                    1 => write_tiff_image::<tiff::encoder::colortype::Gray8>(
                        &mut encoder,
                        width,
                        height,
                        &bytes,
                        &tags,
                    )?,
                    3 => write_tiff_image::<tiff::encoder::colortype::RGB8>(
                        &mut encoder,
                        width,
                        height,
                        &bytes,
                        &tags,
                    )?,
                    _ => write_tiff_image::<tiff::encoder::colortype::CMYK8>(
                        &mut encoder,
                        width,
                        height,
                        &bytes,
                        &tags,
                    )?,
                }
            }
            buffer = append_or_replace(buffer, tiff_append, path, limit)?;
        }
    }
    Ok(buffer)
}

/// A new TIFF page as the bytes of the file to write: appended to the file
/// at `path` for 'WriteMode' 'append' when that file exists, else alone.
#[cfg(feature = "plot-export")]
fn append_or_replace(page: Vec<u8>, append: bool, path: &Path, limit: u64) -> Result<Vec<u8>> {
    if !append || !path.is_file() {
        return Ok(page);
    }
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("imwrite: cannot stat '{}': {e}", path.display()))?;
    if meta.len() > limit {
        return Err(format!("Output exceeds the {limit}-byte limit"));
    }
    let existing = std::fs::read(path)
        .map_err(|e| format!("imwrite: cannot read '{}': {e}", path.display()))?;
    append_tiff_page(existing, &page, limit)
}
