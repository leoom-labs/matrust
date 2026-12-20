//! JPEG 2000 for imread, imwrite and imfinfo: JP2 files (ISO/IEC 15444-1
//! Annex I; a JPX file that keeps the JP2 structure is read the same way) and
//! raw codestreams (.j2c, .j2k). Called from the image functions of
//! files_more.
//!
//! The wavelet and the entropy coding are the `openjp2` crate (a Rust port of
//! OpenJPEG, also behind dicomread). This module reads the boxes and the main
//! header itself (imfinfo, and the limits that are checked before the decoder
//! sees the file), maps imread's 'ReductionLevel' and 'PixelRegion' and
//! imwrite's parameters to the codec, and rewrites two things in the files the
//! encoder returns:
//!
//! * the comment segments (COM) of the main header: the encoder's own comment
//!   is dropped and every 'Comment' entry becomes one segment;
//! * the sign bit of the components of int8 and int16 images. The encoder of
//!   openjp2 0.7.2 reads signed 8- and 16-bit samples as unsigned, so signed
//!   images are coded as unsigned samples offset by half the range and the
//!   sign bits of SIZ (and of the JP2 image header) are set afterwards. That
//!   is the same codestream: the level shift of unsigned components (T.800
//!   G.1.2) is the only place where the sign enters the coding.
//!
//! Reference: tool/refs/image/image_jp2.py (OpenJPEG through imagecodecs and
//! Pillow).
use super::image_basic::{Img, Kind, image, numbers, text, text_list, to_value};
use super::{Engine, Value};
use crate::{Array, CellArray, Matrix, NumericClass, Result};
use std::ops::Range;
use std::sync::Arc;

const SIGNATURE: [u8; 12] = [0, 0, 0, 12, b'j', b'P', b' ', b' ', 0x0D, 0x0A, 0x87, 0x0A];
const SOC_SIZ: [u8; 4] = [0xFF, 0x4F, 0xFF, 0x51];
const SIZ: u32 = 0xFF51;
const COD: u32 = 0xFF52;
const COC: u32 = 0xFF53;
const COM: u32 = 0xFF64;
const SOT: u32 = 0xFF90;
const SOD: u32 = 0xFF93;

const BAD: &str = "JPEG 2000 file is truncated or damaged.";
/// Boxes read before the codestream, and segments of a main header.
const MAX_PARTS: usize = 65536;
/// T.800 A.5.1: Csiz is at most 16384.
const MAX_COMPONENTS: usize = 16384;
/// T.800 A.4.2: a codestream has at most 65535 tiles.
const MAX_TILES: u64 = 65535;
/// T.800 Table A.15: at most 32 decomposition levels.
const MAX_LEVELS: u32 = 32;

/// The image formats of this module: "jp2" (a JP2 or JPX file), "j2c" (a raw
/// codestream) and "jpx" (a name only: such a file is detected as "jp2").
pub(super) fn handles(format: &str) -> bool {
    matches!(format, "jp2" | "j2c" | "jpx")
}

/// The format of a file that starts with `bytes`, when it is JPEG 2000.
pub(super) fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&SIGNATURE[..8]) {
        Some("jp2")
    } else if bytes.starts_with(&SOC_SIZ) {
        Some("j2c")
    } else {
        None
    }
}

fn be16(b: &[u8], at: usize) -> Option<u32> {
    let two: [u8; 2] = b.get(at..at.checked_add(2)?)?.try_into().ok()?;
    Some(u32::from(u16::from_be_bytes(two)))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    let four: [u8; 4] = b.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(four))
}

/// The box that starts at `pos` and ends by `end`: its type and its contents.
fn next_box(data: &[u8], pos: usize, end: usize) -> Result<([u8; 4], Range<usize>)> {
    let header = pos.checked_add(8).filter(|&h| h <= end).ok_or(BAD)?;
    let length = be32(data, pos).ok_or(BAD)? as usize;
    let kind: [u8; 4] = data
        .get(pos + 4..header)
        .and_then(|k| k.try_into().ok())
        .ok_or(BAD)?;
    let (body, stop) = match length {
        // To the end of the file (or of the enclosing box).
        0 => (header, end),
        1 => {
            let long: [u8; 8] = data
                .get(header..header.checked_add(8).ok_or(BAD)?)
                .and_then(|l| l.try_into().ok())
                .ok_or(BAD)?;
            let long = usize::try_from(u64::from_be_bytes(long)).map_err(|_| BAD)?;
            (header + 8, pos.checked_add(long).ok_or(BAD)?)
        }
        n => (header, pos.checked_add(n).ok_or(BAD)?),
    };
    if stop < body || stop > end {
        return Err(BAD.into());
    }
    Ok((kind, body..stop))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    Jp2,
    Jpx,
    Codestream,
}

/// What the boxes and the main header of a file say.
struct Header {
    container: Container,
    /// The codestream within the file.
    stream: Range<usize>,
    /// Image area on the reference grid: x0, y0, x1, y1.
    area: [u32; 4],
    /// Bit depth and sign of every component.
    components: Vec<(u32, bool)>,
    /// A component is sampled more coarsely than the reference grid.
    subsampled: bool,
    /// Decomposition levels of the main COD segment.
    levels: u32,
    /// The fewest decomposition levels of a component (COD and COC).
    min_levels: u32,
    /// A bound on the bytes of the precinct and code-block records the
    /// decoder keeps for one tile (every COD and COC of the file).
    structures: u64,
    comments: Vec<String>,
    /// Enumerated colourspace of the first colr box (16 sRGB, 17 greyscale,
    /// 18 sYCC); `None` for a codestream or a colour profile.
    colour: Option<u32>,
    palette: bool,
    /// Channel definitions (cdef): channel, type, association.
    channels: Vec<[u32; 3]>,
}

impl Header {
    fn width(&self) -> u32 {
        self.area[2] - self.area[0]
    }
    fn height(&self) -> u32 {
        self.area[3] - self.area[1]
    }
}

fn parse(bytes: &[u8]) -> Result<Header> {
    let mut header = Header {
        container: Container::Codestream,
        stream: 0..bytes.len(),
        area: [0; 4],
        components: Vec::new(),
        subsampled: false,
        levels: 0,
        min_levels: 0,
        structures: 0,
        comments: Vec::new(),
        colour: None,
        palette: false,
        channels: Vec::new(),
    };
    if bytes.starts_with(&SIGNATURE) {
        header.container = Container::Jp2;
        let mut pos = SIGNATURE.len();
        let mut parts = 0;
        loop {
            let (kind, body) = next_box(bytes, pos, bytes.len())?;
            parts += 1;
            if parts > MAX_PARTS {
                return Err(BAD.into());
            }
            match &kind {
                b"ftyp" if bytes.get(body.start..body.start + 4) == Some(&b"jpx "[..]) => {
                    header.container = Container::Jpx;
                }
                b"jp2h" => jp2_header(bytes, body.clone(), &mut header)?,
                b"jp2c" => {
                    header.stream = body;
                    break;
                }
                _ => {}
            }
            pos = body.end;
        }
    } else if !bytes.starts_with(&SOC_SIZ) {
        return Err(BAD.into());
    }
    main_header(&bytes[header.stream.clone()], &mut header)?;
    Ok(header)
}

/// The colour specification, the palette flag and the channel definitions
/// of the JP2 header box.
fn jp2_header(bytes: &[u8], range: Range<usize>, header: &mut Header) -> Result<()> {
    let mut pos = range.start;
    let mut colour_seen = false;
    let mut parts = 0;
    while pos < range.end {
        let (kind, body) = next_box(bytes, pos, range.end)?;
        parts += 1;
        if parts > MAX_PARTS {
            return Err(BAD.into());
        }
        let b = &bytes[body.clone()];
        match &kind {
            // Only the first colour specification counts (T.800 I.5.3.3).
            b"colr" if !colour_seen => {
                colour_seen = true;
                if b.first() == Some(&1) {
                    header.colour = Some(be32(b, 3).ok_or(BAD)?);
                }
            }
            b"pclr" => header.palette = true,
            b"cdef" => {
                let n = be16(b, 0).ok_or(BAD)? as usize;
                for i in 0..n {
                    let at = 2 + 6 * i;
                    header.channels.push([
                        be16(b, at).ok_or(BAD)?,
                        be16(b, at + 2).ok_or(BAD)?,
                        be16(b, at + 4).ok_or(BAD)?,
                    ]);
                }
            }
            _ => {}
        }
        pos = body.end;
    }
    Ok(())
}

/// A bound on the bytes of the records the decoder allocates for one
/// component of a `tile` (width, height) coded with the style `body` (a COD
/// or COC segment from its decomposition levels on; `explicit`: it lists the
/// precinct sizes). The decoder builds one record per precinct and per
/// code-block of every resolution before it reads any data, so a header can
/// ask for far more of them than the file has bytes (T.800 B.6, B.7).
/// Bytes openjp2 0.7.2 allocates per code-block before it reads data: a
/// 120-byte `TcdCblkDec`, ten 24-byte `TcdSeg`s and its share (4/3 nodes of
/// 20 bytes in each of two tag trees) of the precinct's tag trees, rounded up.
const BLOCK_BYTES: u64 = 448;

fn structures(body: &[u8], explicit: bool, tile: [u32; 2]) -> Option<u64> {
    let levels = u32::from(*body.first()?);
    if levels > MAX_LEVELS {
        return None;
    }
    let block = [
        u32::from(body.get(1)? & 15) + 2,
        u32::from(body.get(2)? & 15) + 2,
    ];
    let mut bytes = 0u64;
    for r in 0..=levels {
        let sizes = if explicit {
            *body.get(5 + r as usize)?
        } else {
            0xFF
        };
        let mut precincts = 1u64;
        let mut blocks = 1u64;
        for (axis, exponent) in [u32::from(sizes & 15), u32::from(sizes >> 4)]
            .into_iter()
            .enumerate()
        {
            let side = reduced(tile[axis], levels - r);
            precincts = precincts.saturating_mul((side >> exponent) + 2);
            // A code-block is no larger than its precinct (half of it in the
            // sub-bands above the lowest resolution).
            let limit = exponent.saturating_sub(u32::from(r > 0));
            blocks = blocks.saturating_mul((side >> block[axis].min(limit)) + 2);
        }
        bytes = bytes
            .saturating_add(precincts.saturating_mul(1024))
            .saturating_add(blocks.saturating_mul(BLOCK_BYTES));
    }
    Some(bytes)
}

/// SIZ, COD, COC and COM of the main header (T.800 A.5, A.6, A.9.2), and the
/// COD and COC of the tile-part headers for the bound on the decoder's records.
fn main_header(cs: &[u8], header: &mut Header) -> Result<()> {
    if !cs.starts_with(&SOC_SIZ) {
        return Err(BAD.into());
    }
    let mut pos = 2;
    let mut cod = None;
    let mut coc: Vec<(usize, u32)> = Vec::new();
    let mut parts = 0;
    let mut tile = [0; 2];
    let mut worst = 0;
    loop {
        let marker = be16(cs, pos).ok_or(BAD)?;
        if marker == SOT {
            break;
        }
        parts += 1;
        if marker < 0xFF00 || parts > MAX_PARTS {
            return Err(BAD.into());
        }
        let length = be16(cs, pos + 2).ok_or(BAD)? as usize;
        if length < 2 {
            return Err(BAD.into());
        }
        let body = cs.get(pos + 4..pos + 2 + length).ok_or(BAD)?;
        match marker {
            SIZ => {
                let n = be16(body, 34).ok_or(BAD)? as usize;
                if n == 0 || n > MAX_COMPONENTS || body.len() != 36 + 3 * n {
                    return Err(BAD.into());
                }
                let word = |at: usize| be32(body, at).ok_or(BAD);
                let (x1, y1, x0, y0) = (word(2)?, word(6)?, word(10)?, word(14)?);
                let (tw, th, tx0, ty0) = (word(18)?, word(22)?, word(26)?, word(30)?);
                if x1 <= x0 || y1 <= y0 || tw == 0 || th == 0 || tx0 > x0 || ty0 > y0 {
                    return Err(BAD.into());
                }
                let tiles = u64::from((x1 - tx0).div_ceil(tw)) * u64::from((y1 - ty0).div_ceil(th));
                if tiles > MAX_TILES {
                    return Err(BAD.into());
                }
                header.area = [x0, y0, x1, y1];
                tile = [tw.min(x1 - x0), th.min(y1 - y0)];
                for c in body[36..].as_chunks::<3>().0 {
                    header
                        .components
                        .push((u32::from(c[0] & 0x7F) + 1, c[0] & 0x80 != 0));
                    header.subsampled |= c[1] != 1 || c[2] != 1;
                }
            }
            COD => {
                if body.len() < 10 {
                    return Err(BAD.into());
                }
                header.levels = u32::from(body[5]);
                worst = worst.max(structures(&body[5..], body[0] & 1 != 0, tile).ok_or(BAD)?);
                cod = Some(header.levels);
            }
            COC => {
                // The component index takes two bytes from 257 components on.
                let wide = usize::from(header.components.len() > 256);
                let component = if wide == 1 {
                    be16(body, 0).ok_or(BAD)? as usize
                } else {
                    usize::from(*body.first().ok_or(BAD)?)
                };
                let style = body.get(wide + 2..).ok_or(BAD)?;
                let explicit = body[wide + 1] & 1 != 0;
                worst = worst.max(structures(style, explicit, tile).ok_or(BAD)?);
                coc.push((component, u32::from(*style.first().ok_or(BAD)?)));
            }
            COM => {
                let data = body.get(2..).ok_or(BAD)?;
                header
                    .comments
                    .push(data.iter().map(|&b| char::from(b)).collect());
            }
            _ => {}
        }
        pos += 2 + length;
    }
    let (Some(cod), false) = (cod, header.components.is_empty()) else {
        return Err(BAD.into());
    };
    // A tile-part header may bring its own COD and COC (T.800 A.6.1, A.6.2).
    let wide = usize::from(header.components.len() > 256);
    while be16(cs, pos) == Some(SOT) {
        let Some(length) = be32(cs, pos + 6) else {
            break;
        };
        let mut at = pos + 12;
        while let (Some(marker), Some(size)) = (be16(cs, at), be16(cs, at + 2)) {
            let Some(body) = cs.get(at + 4..at + 2 + size as usize) else {
                break;
            };
            if marker == SOD || marker < 0xFF00 {
                break;
            }
            let style = match marker {
                COD => body.get(5..).map(|style| (style, body[0])),
                COC => body.get(wide + 2..).map(|style| (style, body[wide + 1])),
                _ => None,
            };
            if let Some((style, flags)) = style {
                worst = worst.max(structures(style, flags & 1 != 0, tile).ok_or(BAD)?);
            }
            at += 2 + size as usize;
        }
        // Psot 0: the last tile-part, up to the end of the codestream.
        match pos.checked_add(length as usize) {
            Some(next) if length >= 14 => pos = next,
            _ => break,
        }
    }
    header.structures = worst.saturating_mul(header.components.len() as u64);
    header.min_levels = (0..header.components.len())
        .map(|c| {
            coc.iter()
                .rev()
                .find(|(component, _)| *component == c)
                .map_or(cod, |(_, levels)| *levels)
        })
        .min()
        .unwrap_or(cod);
    Ok(())
}

// ------------------------------------------------------------------- imfinfo

fn num(v: f64) -> Value {
    Value::Matrix(Matrix::scalar(v))
}

fn empty() -> Value {
    Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new()).expect("empty matrix"))
}

fn cell(engine: &Engine, rows: usize, cols: usize, values: Vec<Value>) -> Result<Value> {
    let slots = values
        .into_iter()
        .map(|v| v.array(&engine.cancel).map(Arc::new))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        rows,
        cols,
        slots,
        &engine.cancel,
    )?)))
}

/// The ChannelDefinition rows: channel position (one-based), type and mapping.
fn channel_definition(engine: &Engine, header: &Header) -> Result<Value> {
    let n = header.components.len();
    // Without a cdef box channel i is colour i (T.800 I.5.3.6).
    let rows: Vec<[u32; 3]> = if header.channels.is_empty() {
        (0..n as u32).map(|i| [i, 0, i + 1]).collect()
    } else {
        header.channels.clone()
    };
    let colour_names: &[&str] = match header.colour {
        Some(16) => &["red", "green", "blue"],
        Some(17) => &["gray"],
        Some(18) => &["Y", "Cb", "Cr"],
        _ => &[],
    };
    let m = rows.len();
    let mut values = vec![empty(); 3 * m];
    for (i, [channel, kind, association]) in rows.into_iter().enumerate() {
        values[i] = num(f64::from(channel) + 1.);
        values[m + i] = Value::Text(
            match kind {
                0 => "color",
                1 => "opacity",
                2 => "premultiplied opacity",
                _ => "unspecified",
            }
            .into(),
        );
        values[2 * m + i] = match association {
            0 => Value::Text("whole image".into()),
            65535 => Value::Text("unspecified".into()),
            k => match colour_names.get(k as usize - 1) {
                Some(name) => Value::Text((*name).into()),
                None => num(f64::from(k)),
            },
        };
    }
    cell(engine, m, 3, values)
}

/// imfinfo fields after FileSize.
pub(super) fn info(engine: &Engine, bytes: &[u8]) -> Result<(Vec<&'static str>, Vec<Value>)> {
    let header = parse(bytes)?;
    let n = header.components.len();
    // Channels that carry colour: all of them unless the file defines others.
    let colours = if header.channels.is_empty() {
        n
    } else {
        header.channels.iter().filter(|c| c[1] == 0).count()
    };
    let color_type = match (header.colour, colours) {
        _ if header.palette => "indexed",
        (Some(17), _) | (None, 1 | 2) => "grayscale",
        (Some(16 | 18), _) | (None, 3 | 4) => "truecolor",
        _ => "unknown",
    };
    let comments = header
        .comments
        .iter()
        .map(|c| Value::Text(c.clone()))
        .collect::<Vec<_>>();
    let count = comments.len();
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
            "Comment",
            "WaveletDecompositionLevels",
            "ChannelDefinition",
        ],
        vec![
            Value::Text(
                match header.container {
                    Container::Jp2 => "jp2",
                    Container::Jpx => "jpx",
                    Container::Codestream => "j2c",
                }
                .into(),
            ),
            Value::Text(String::new()),
            num(f64::from(header.width())),
            num(f64::from(header.height())),
            num(header.components.iter().map(|c| f64::from(c.0)).sum()),
            Value::Text(color_type.into()),
            Value::Text(String::new()),
            num(n as f64),
            cell(engine, usize::from(count > 0), count, comments)?,
            num(f64::from(header.levels)),
            channel_definition(engine, &header)?,
        ],
    ))
}

// -------------------------------------------------------------------- imread

const READ_OPTIONS: [&str; 3] = ["reductionlevel", "pixelregion", "v79compatible"];

/// Splits the arguments of imread into the file name (and format) and the
/// name-value pairs of this module, which start at the second or third
/// argument.
pub(super) fn split_options<'a>(engine: &Engine, args: &'a [Value]) -> (&'a [Value], &'a [Value]) {
    for at in 1..args.len().min(3) {
        if text(engine, &args[at])
            .is_some_and(|name| READ_OPTIONS.contains(&name.to_ascii_lowercase().as_str()))
        {
            return args.split_at(at);
        }
    }
    (args, &[])
}

struct ReadOptions {
    level: u32,
    /// First and last row, first and last column (one-based).
    region: Option<[usize; 4]>,
}

/// A [first last] pair of one-based indices.
fn range_of(item: &Array) -> Option<[usize; 2]> {
    let v = numbers(&Value::Container(item.clone()))?;
    let whole = |x: f64| x.is_finite() && x.fract() == 0. && x >= 1. && x <= u32::MAX.into();
    (v.len() == 2 && whole(v[0]) && whole(v[1]) && v[0] <= v[1])
        .then(|| [v[0] as usize, v[1] as usize])
}

fn read_options(engine: &Engine, options: &[Value], header: &Header) -> Result<ReadOptions> {
    if !options.len().is_multiple_of(2) {
        return Err("imread: parameter names and values must come in pairs".into());
    }
    let mut out = ReadOptions {
        level: 0,
        region: None,
    };
    for pair in options.chunks(2) {
        let name =
            text(engine, &pair[0]).ok_or("imread: parameter names must be character vectors")?;
        match name.to_ascii_lowercase().as_str() {
            "reductionlevel" => {
                let level = numbers(&pair[1])
                    .filter(|v| v.len() == 1 && v[0] >= 0. && v[0].fract() == 0.)
                    .ok_or("imread: 'ReductionLevel' must be a nonnegative integer")?[0];
                if level > f64::from(header.min_levels) {
                    return Err(format!(
                        "imread: 'ReductionLevel' {level} is more than the {} wavelet decomposition levels of the file",
                        header.min_levels
                    ));
                }
                out.level = level as u32;
            }
            "pixelregion" => {
                const SHAPE: &str = "imread: 'PixelRegion' must be a cell array {rows, cols} of two-element vectors [first last] of one-based indices";
                let Value::Container(Array::Cell(region)) = &pair[1] else {
                    return Err(SHAPE.into());
                };
                if region.len() != 2 {
                    return Err(SHAPE.into());
                }
                let rows = range_of(region.get_linear(0)?).ok_or(SHAPE)?;
                let cols = range_of(region.get_linear(1)?).ok_or(SHAPE)?;
                out.region = Some([rows[0], rows[1], cols[0], cols[1]]);
            }
            "v79compatible" => {
                let flag = numbers(&pair[1])
                    .filter(|v| v.len() == 1 && (v[0] == 0. || v[0] == 1.))
                    .ok_or("imread: 'V79Compatible' must be true or false")?[0];
                // The channels as stored are already a grayscale or an RGB
                // image for these files; others would need the old transform.
                let plain = matches!(header.components.len(), 1 | 3)
                    && matches!(header.colour, None | Some(16 | 17))
                    && header.channels.iter().all(|c| c[1] == 0);
                if flag == 1. && !plain {
                    return Err("imread: 'V79Compatible' true is not supported for this file; its channels are returned as stored only".into());
                }
            }
            _ => {
                return Err(format!(
                    "imread: the JPEG 2000 parameter '{name}' is not supported"
                ));
            }
        }
    }
    Ok(out)
}

/// ceil(v / 2^shift).
fn reduced(v: u32, shift: u32) -> u64 {
    (u64::from(v) + (1u64 << shift) - 1) >> shift
}

/// imread of a JPEG 2000 file: the image with its channels as stored (logical
/// for 1 bit, uint8 or int8 up to 8 bits, uint16 or int16 up to 16 bits, the
/// stored values) and empty colormap and alpha outputs.
pub(super) fn read(
    engine: &Engine,
    bytes: &[u8],
    options: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    let header = parse(bytes)?;
    if header.palette {
        return Err("Indexed JPEG 2000 images are not supported.".into());
    }
    if header.subsampled {
        return Err("imread: JPEG 2000 files with subsampled components are not supported".into());
    }
    let n = header.components.len();
    let depth = header.components.iter().map(|c| c.0).max().unwrap_or(0);
    let signed = header.components[0].1;
    if header.components.iter().any(|c| c.1 != signed) {
        return Err(
            "imread: JPEG 2000 files that mix signed and unsigned components are not supported"
                .into(),
        );
    }
    let kind = match (depth, signed) {
        (1, false) => Kind::Logical,
        (..=8, false) => Kind::Typed(NumericClass::Uint8),
        (..=8, true) => Kind::Typed(NumericClass::Int8),
        (..=16, false) => Kind::Typed(NumericClass::Uint16),
        (..=16, true) => Kind::Typed(NumericClass::Int16),
        _ => {
            return Err(format!(
                "imread: JPEG 2000 samples of {depth} bits are not supported (at most 16)"
            ));
        }
    };
    let options = read_options(engine, options, &header)?;
    // The image at the reduced resolution, on its own grid (T.800 B.5).
    let level = options.level;
    let [x0, y0, x1, y1] = header.area;
    let (gx, gy) = (reduced(x0, level), reduced(y0, level));
    let full_w = (reduced(x1, level) - gx) as usize;
    let full_h = (reduced(y1, level) - gy) as usize;
    if full_w == 0 || full_h == 0 {
        return Err(format!(
            "imread: the image has no pixels at 'ReductionLevel' {level}"
        ));
    }
    let [r0, r1, c0, c1] = options.region.unwrap_or([1, full_h, 1, full_w]);
    if r1 > full_h || c1 > full_w {
        return Err(format!(
            "imread: 'PixelRegion' rows {r0} to {r1} and columns {c0} to {c1} are outside the {full_h}-by-{full_w} image"
        ));
    }
    let (h, w) = (r1 - r0 + 1, c1 - c0 + 1);
    Matrix::checked_len(h, w.checked_mul(n).ok_or("Image is too large.")?)?;
    // The decoder's records of a tile must fit the memory budget (its sample
    // buffers are bounded by the same budget inside the decoder).
    let budget = super::limits::memory_bytes(&engine.limits) as u64;
    if header.structures > budget {
        return Err(super::limits::memory_error(
            "imread: the coding structure of the JPEG 2000 file",
            &engine.limits,
        ));
    }
    // The region on the reference grid: the reduced sample g comes from the
    // grid points (g - 1) * 2^level + 1 ..= g * 2^level.
    let area = (h != full_h || w != full_w).then(|| {
        // `skip` reduced samples after the first one, which starts at `low`.
        let first = |g: u64, skip: usize, low: u32| match skip {
            0 => low,
            _ => ((g + skip as u64) << level) as u32,
        };
        let last = |g: u64, high: u32| (g << level).min(u64::from(high)) as u32;
        openjp2::DecodeArea::new(
            first(gx, c0 - 1, x0),
            first(gy, r0 - 1, y0),
            last(gx + c1 as u64, x1),
            last(gy + r1 as u64, y1),
        )
    });
    engine.check_cancel()?;
    let limits = openjp2::DecodeLimits::new().max_mem_alloc(budget);
    let params = openjp2::DecodeParameters::new()
        .reduce(level)
        .strict(true)
        .limits(limits)
        .decode_area(area)
        // The channels as stored: no reordering by the channel definitions.
        .ignore_pclr_cmap_cdef();
    let decoded = openjp2::Image::from_bytes_with(bytes, params)
        .map_err(|e| format!("imread: cannot decode the JPEG 2000 file: {e}"))?;
    engine.check_cancel()?;
    let planes = decoded.components();
    if planes.len() != n
        || planes
            .iter()
            .any(|p| p.w as usize != w || p.h as usize != h || p.data.len() != w * h)
    {
        return Err("imread: cannot decode the JPEG 2000 file: it is truncated or damaged".into());
    }
    let size = h * w;
    let mut data = vec![0.; size * n];
    for (k, plane) in planes.iter().enumerate() {
        let out = &mut data[k * size..(k + 1) * size];
        for r in 0..h {
            for c in 0..w {
                out[c * h + r] = f64::from(plane.data[r * w + c]);
            }
        }
        engine.check_cancel()?;
    }
    let image = Img {
        h,
        w,
        c: n,
        kind,
        data,
    };
    let mut values = vec![to_value(engine, image)?];
    while values.len() < count.min(3) {
        values.push(empty());
    }
    Ok(values)
}

// ------------------------------------------------------------------- imwrite

struct WriteOptions {
    lossless: bool,
    ratio: f64,
    order: openjp2::ProgressionOrder,
    layers: u32,
    levels: u32,
    /// Tile height and width.
    tile: Option<[u32; 2]>,
    comments: Vec<String>,
}

fn write_options(engine: &Engine, pairs: &[(String, &Value)]) -> Result<WriteOptions> {
    let mut out = WriteOptions {
        lossless: false,
        ratio: 1.,
        order: openjp2::ProgressionOrder::Lrcp,
        layers: 1,
        levels: 4,
        tile: None,
        comments: Vec::new(),
    };
    let mut ratio_given = false;
    let whole = |v: &Value, low: f64, high: f64| {
        numbers(v)
            .filter(|x| x.len() == 1 && x[0].fract() == 0. && x[0] >= low && x[0] <= high)
            .map(|x| x[0] as u32)
    };
    for (key, v) in pairs {
        match key.to_ascii_lowercase().as_str() {
            "mode" => {
                const MODE: &str = "imwrite: JPEG 2000 Mode must be 'lossy' or 'lossless'";
                out.lossless = match text(engine, v).ok_or(MODE)?.to_ascii_lowercase().as_str() {
                    "lossy" => false,
                    "lossless" => true,
                    _ => return Err(MODE.into()),
                };
            }
            "compressionratio" => {
                out.ratio = numbers(v)
                    .filter(|x| x.len() == 1 && x[0].is_finite() && x[0] >= 1.)
                    .ok_or(
                        "imwrite: JPEG 2000 CompressionRatio must be a scalar greater than or equal to 1",
                    )?[0];
                ratio_given = true;
            }
            "progressionorder" => {
                const ORDER: &str = "imwrite: JPEG 2000 ProgressionOrder must be 'LRCP', 'RLCP', 'RPCL', 'PCRL' or 'CPRL'";
                out.order = match text(engine, v).ok_or(ORDER)?.to_ascii_uppercase().as_str() {
                    "LRCP" => openjp2::ProgressionOrder::Lrcp,
                    "RLCP" => openjp2::ProgressionOrder::Rlcp,
                    "RPCL" => openjp2::ProgressionOrder::Rpcl,
                    "PCRL" => openjp2::ProgressionOrder::Pcrl,
                    "CPRL" => openjp2::ProgressionOrder::Cprl,
                    _ => return Err(ORDER.into()),
                };
            }
            "qualitylayers" => {
                out.layers = whole(v, 1., 20.)
                    .ok_or("imwrite: JPEG 2000 QualityLayers must be an integer from 1 to 20")?;
            }
            "reductionlevels" => {
                out.levels = whole(v, 1., 8.)
                    .ok_or("imwrite: JPEG 2000 ReductionLevels must be an integer from 1 to 8")?;
            }
            "tilesize" => {
                let size = numbers(v)
                    .filter(|x| {
                        x.len() == 2
                            && x.iter()
                                .all(|s| s.fract() == 0. && *s >= 128. && *s <= f64::from(i32::MAX))
                    })
                    .ok_or(
                        "imwrite: JPEG 2000 TileSize must be a two-element vector [height width] of integers of at least 128",
                    )?;
                out.tile = Some([size[0] as u32, size[1] as u32]);
            }
            "comment" => {
                out.comments = text_list(engine, v).ok_or(
                    "imwrite: JPEG 2000 Comment must be a string, character vector, or cell/string array of strings",
                )?;
            }
            _ => {
                return Err(format!(
                    "imwrite: the JPEG 2000 parameter '{key}' is not supported"
                ));
            }
        }
    }
    if out.lossless && ratio_given {
        return Err("imwrite: JPEG 2000 CompressionRatio is valid only with 'Mode' 'lossy'".into());
    }
    Ok(out)
}

/// An indexed image and its colormap as an RGB uint8 image (JPEG 2000 files
/// written here hold no palette).
fn apply_colormap(engine: &Engine, img: Img, map: &Value) -> Result<Img> {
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
    let offset = match img.kind {
        Kind::Double | Kind::Typed(NumericClass::Single) => 1.,
        _ => 0.,
    };
    let n = img.h * img.w;
    let mut data = vec![0.; 3 * n];
    for (i, v) in img.data.iter().enumerate() {
        let x = *v - offset;
        if !(x >= 0. && x.fract() == 0. && x < m.h as f64) {
            return Err("Index values must be valid rows of the colormap.".into());
        }
        for k in 0..3 {
            data[k * n + i] = (m.data[k * m.h + x as usize] * 255.).round();
        }
    }
    Ok(Img {
        c: 3,
        kind: Kind::Typed(NumericClass::Uint8),
        data,
        ..img
    })
}

/// The codestream `cs` with the comment segments of its main header replaced
/// by `comments` and, for `signed`, the sign bit of every component set.
fn finish_codestream(cs: &[u8], comments: &[Vec<u8>], signed: bool) -> Result<Vec<u8>> {
    const ENCODER: &str = "imwrite: the JPEG 2000 encoder returned an invalid codestream";
    if !cs.starts_with(&SOC_SIZ) {
        return Err(ENCODER.into());
    }
    let extra: usize = comments.iter().map(|c| c.len() + 6).sum();
    let mut out = Vec::with_capacity(cs.len() + extra);
    out.extend_from_slice(&cs[..2]);
    let mut pos = 2;
    loop {
        let marker = be16(cs, pos).ok_or(ENCODER)?;
        if marker == SOT {
            break;
        }
        let length = be16(cs, pos + 2).ok_or(ENCODER)? as usize;
        let segment = cs.get(pos..pos + 2 + length).ok_or(ENCODER)?;
        if length < 2 {
            return Err(ENCODER.into());
        }
        if marker != COM {
            let at = out.len();
            out.extend_from_slice(segment);
            if marker == SIZ && signed {
                // Ssiz of every component (T.800 Table A.11).
                for sign in out[at + 40..].iter_mut().step_by(3) {
                    *sign |= 0x80;
                }
            }
        }
        pos += 2 + length;
    }
    for comment in comments {
        out.extend_from_slice(&[0xFF, 0x64]);
        out.extend_from_slice(&((comment.len() + 4) as u16).to_be_bytes());
        // Rcom 1: ISO 8859-15 (Latin) text.
        out.extend_from_slice(&[0, 1]);
        out.extend_from_slice(comment);
    }
    out.extend_from_slice(&cs[pos..]);
    Ok(out)
}

/// `finish_codestream` for a JP2 file: the codestream box is rebuilt and
/// the sign bit goes into the image header box as well.
fn finish_jp2(file: &[u8], comments: &[Vec<u8>], signed: bool) -> Result<Vec<u8>> {
    const ENCODER: &str = "imwrite: the JPEG 2000 encoder returned an invalid JP2 file";
    if !file.starts_with(&SIGNATURE) {
        return Err(ENCODER.into());
    }
    let mut out = file.to_vec();
    let mut pos = SIGNATURE.len();
    loop {
        let (kind, body) = next_box(file, pos, file.len()).map_err(|_| ENCODER)?;
        match &kind {
            b"jp2h" if signed => {
                let mut at = body.start;
                while at < body.end {
                    let (kind, inner) = next_box(file, at, body.end).map_err(|_| ENCODER)?;
                    match &kind {
                        // BPC: 255 says the depths are in the bpcc box.
                        b"ihdr" if inner.len() == 14 && out[inner.start + 10] != 255 => {
                            out[inner.start + 10] |= 0x80;
                        }
                        b"bpcc" => out[inner.clone()].iter_mut().for_each(|b| *b |= 0x80),
                        _ => {}
                    }
                    at = inner.end;
                }
            }
            b"jp2c" => {
                let stream = finish_codestream(&file[body.clone()], comments, signed)?;
                out.truncate(pos);
                match u32::try_from(stream.len() + 8) {
                    Ok(length) => out.extend_from_slice(&length.to_be_bytes()),
                    Err(_) => {
                        out.extend_from_slice(&1u32.to_be_bytes());
                        out.extend_from_slice(b"jp2c");
                        out.extend_from_slice(&(stream.len() as u64 + 16).to_be_bytes());
                        out.extend_from_slice(&stream);
                        out.extend_from_slice(&file[body.end..]);
                        return Ok(out);
                    }
                }
                out.extend_from_slice(b"jp2c");
                out.extend_from_slice(&stream);
                out.extend_from_slice(&file[body.end..]);
                return Ok(out);
            }
            _ => {}
        }
        pos = body.end;
    }
}

/// imwrite of a JPEG 2000 file ("jp2": a JP2 file, "j2c": a codestream): the
/// bytes of the file.
pub(super) fn write(
    engine: &Engine,
    value: &Value,
    map: Option<&Value>,
    format: &str,
    pairs: &[(String, &Value)],
    limit: u64,
) -> Result<Vec<u8>> {
    if format == "jpx" {
        return Err(
            "imwrite: JPX files are not supported yet; write a JP2 file ('.jp2') or a codestream ('.j2c', '.j2k')"
                .into(),
        );
    }
    let mut img = image(engine, "imwrite", value)?;
    use NumericClass::{Int8, Int16, Single, Uint8, Uint16};
    if !matches!(
        img.kind,
        Kind::Double | Kind::Logical | Kind::Typed(Single | Uint8 | Int8 | Uint16 | Int16)
    ) {
        let class = match img.kind {
            Kind::Typed(c) => c.name(),
            Kind::Double => "double",
            Kind::Logical => "logical",
        };
        return Err(format!(
            "Expected input to be one of these types:\n\ndouble, single, logical, uint8, int8, uint16, int16\n\nInstead its type was {class}."
        ));
    }
    if img.data.is_empty() {
        return Err("Expected DATA to be nonempty.".into());
    }
    let options = write_options(engine, pairs)?;
    if let Some(map) = map {
        img = apply_colormap(engine, img, map)?;
    }
    if !matches!(img.c, 1 | 3) {
        return Err("JPEG 2000 image data must be either MxN or MxNx3.".into());
    }
    let width = u32::try_from(img.w).map_err(|_| "Image is too wide")?;
    let height = u32::try_from(img.h).map_err(|_| "Image is too tall")?;
    // Samples: logical as 1 bit, integers as stored (signed ones offset by
    // half the range, see the module comment), floating point scaled to 8
    // bits (NaN as the top level, as PNG).
    let (depth, signed) = match img.kind {
        Kind::Logical => (1, false),
        Kind::Typed(Uint16) => (16, false),
        Kind::Typed(Int16) => (16, true),
        Kind::Typed(Int8) => (8, true),
        _ => (8, false),
    };
    let offset = if signed {
        f64::from(1u32 << (depth - 1))
    } else {
        0.
    };
    let n = img.h * img.w;
    let mut planes = Vec::with_capacity(img.c);
    for k in 0..img.c {
        let mut plane = Vec::with_capacity(n);
        for r in 0..img.h {
            for c in 0..img.w {
                let v = img.data[k * n + c * img.h + r];
                plane.push(match img.kind {
                    Kind::Double | Kind::Typed(Single) if v.is_nan() => 255,
                    Kind::Double | Kind::Typed(Single) => (v.clamp(0., 1.) * 255.).round() as i32,
                    _ => (v + offset) as i32,
                });
            }
        }
        planes.push(plane);
        engine.check_cancel()?;
    }
    drop(img.data);
    // Tiles: the whole image unless 'TileSize' is smaller.
    let (tile_w, tile_h) = match options.tile {
        Some([th, tw]) if th < height || tw < width => (tw.min(width), th.min(height)),
        _ => (width, height),
    };
    let tiled = (tile_w, tile_h) != (width, height);
    if u64::from(width.div_ceil(tile_w)) * u64::from(height.div_ceil(tile_h)) > MAX_TILES {
        return Err(format!(
            "imwrite: 'TileSize' gives more than the {MAX_TILES} tiles of a JPEG 2000 file"
        ));
    }
    // A tile holds at most log2 of its shorter side decomposition levels.
    let levels = options.levels.min(tile_w.min(tile_h).ilog2());
    let comments = options
        .comments
        .iter()
        .map(|c| {
            let latin: Vec<u8> = c
                .chars()
                .map(|ch| u8::try_from(u32::from(ch)).unwrap_or(b'?'))
                .collect();
            if latin.len() > 65531 {
                return Err("imwrite: a JPEG 2000 comment holds at most 65531 characters".into());
            }
            Ok(latin)
        })
        .collect::<Result<Vec<_>>>()?;
    let encode = |planes: Vec<Vec<i32>>, levels: u32| {
        let mut params = openjp2::EncodeParameters::new()
            .num_resolutions(levels + 1)
            .irreversible(!options.lossless)
            .progression_order(options.order);
        // Every layer but the last halves the bytes of the one after it; the
        // last one reaches the compression ratio (0: everything).
        for layer in 0..options.layers {
            let rate = options.ratio * f64::from(1u32 << (options.layers - 1 - layer));
            params = params.layer_rate(if rate > 1. { rate as f32 } else { 0. });
        }
        if tiled {
            params = params.tile_size(tile_w, tile_h);
        }
        // The colour transform of three components (RCT or ICT).
        params.low_level().tcp_mct = (planes.len() == 3) as core::ffi::c_char;
        let core = openjp2::CoreImage {
            x0: 0,
            y0: 0,
            x1: width,
            y1: height,
            numcomps: planes.len() as u32,
            color_space: if planes.len() == 3 {
                openjp2::ColorSpace::Srgb
            } else {
                openjp2::ColorSpace::Gray
            },
            comps: planes
                .into_iter()
                .map(|data| openjp2::CoreImageComp {
                    dx: 1,
                    dy: 1,
                    w: width,
                    h: height,
                    x0: 0,
                    y0: 0,
                    prec: depth,
                    bpp: depth,
                    sgnd: 0,
                    resno_decoded: 0,
                    factor: 0,
                    alpha: 0,
                    data,
                })
                .collect(),
            icc_profile_buf: Vec::new(),
            icc_profile_is_cielab: false,
        };
        let image = openjp2::Image::from_core_image(core);
        if format == "j2c" {
            image.encode(params)
        } else {
            image.encode_jp2(params)
        }
    };
    // The encoder sizes its buffer for 1.4 times the raw samples, which
    // 1-bit noise can exceed once it is spread over wavelet levels: such an
    // image is written with fewer levels.
    let mut attempt = levels;
    let encoded = loop {
        let retry = depth == 1 && attempt > 0;
        let input = if retry {
            planes.clone()
        } else {
            std::mem::take(&mut planes)
        };
        match encode(input, attempt) {
            Ok(bytes) => break bytes,
            Err(_) if retry => attempt -= 1,
            Err(e) => return Err(format!("imwrite: cannot encode the JPEG 2000 file: {e}")),
        }
        engine.check_cancel()?;
    };
    engine.check_cancel()?;
    let file = if format == "j2c" {
        finish_codestream(&encoded, &comments, signed)?
    } else {
        finish_jp2(&encoded, &comments, signed)?
    };
    if file.len() as u64 > limit {
        return Err(format!("Output exceeds the {limit}-byte limit"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_price_the_decoder_records_of_every_code_block() {
        // Levels 0, 4-by-4 code-blocks, implicit precincts, one 4084-square tile:
        // openjp2 allocates about 431 MB of block records and tag trees.
        let bytes = structures(&[0, 0, 0, 0, 0], false, [4084, 4084]).unwrap();
        assert!(bytes > 430_000_000, "{bytes}");
    }
}
