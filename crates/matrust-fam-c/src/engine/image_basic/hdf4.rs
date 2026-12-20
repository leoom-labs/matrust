//! HDF4 raster reading, from the public HDF Specification and Developer's Guide:
//! https://docs.hdfgroup.org/archive/support/ftp/HDF/prev-Documentation/HDF4r15_SpecDG.pdf
//! Chapters 2 and 9 define the DD chain, RIG, ID, NT and obsolete RIS8 tags.
//! Keep the container/lookup and per-image record separate from pixel decoding:
//! RIS24/RLE and imfinfo/reference selection can reuse these without another parser.
use super::raster_misc::{empty, guard};
use crate::engine::{Engine, Value};
use crate::{Array, Matrix, NumericClass, Result, TypedArray};
use std::collections::{BTreeMap, BTreeSet};

const MAGIC: [u8; 4] = [0x0e, 0x03, 0x13, 0x01];
const BAD: &str = "imread: Invalid or truncated HDF4 file.";
// Bounds include NULL slots and blocks, not just live descriptors. The file
// reader separately caps input at 256 MiB; no allocation follows a DD length.
const MAX_DDS: usize = 65_536;

pub(in crate::engine) mod tag {
    pub const NULL: u16 = 1;
    pub const VERSION: u16 = 30;
    pub const NT: u16 = 106;
    pub const ID8: u16 = 200;
    pub const IP8: u16 = 201;
    pub const RI8: u16 = 202;
    pub const CI8: u16 = 203;
    pub const II8: u16 = 204;
    pub const ID: u16 = 300;
    pub const LUT: u16 = 301;
    pub const RI: u16 = 302;
    pub const CI: u16 = 303;
    pub const RIG: u16 = 306;
    pub const LD: u16 = 307;
    pub const SPECIAL: u16 = 0x4000;
}

pub(in crate::engine) fn sniff(bytes: &[u8]) -> Option<&'static str> {
    bytes.starts_with(&MAGIC).then_some("hdf")
}

pub(in crate::engine) fn handles(format: &str) -> bool {
    format == "hdf"
}

fn be16(bytes: &[u8], at: usize) -> Result<u16> {
    let b = bytes.get(at..at.checked_add(2).ok_or(BAD)?).ok_or(BAD)?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

fn be32(bytes: &[u8], at: usize) -> Result<usize> {
    let b = bytes.get(at..at.checked_add(4).ok_or(BAD)?).ok_or(BAD)?;
    usize::try_from(u32::from_be_bytes([b[0], b[1], b[2], b[3]])).map_err(|_| BAD.into())
}

fn budget(engine: &Engine, bytes: usize) -> Result<()> {
    if bytes
        > crate::engine::limits::memory_bytes(&engine.limits)
            .saturating_sub(engine.workspace_bytes())
    {
        return Err(crate::engine::limits::memory_error(
            "imread: HDF4 workspace",
            &engine.limits,
        ));
    }
    engine.check_cancel()
}

#[derive(Clone, Copy)]
pub(in crate::engine) struct Descriptor {
    pub tag: u16,
    pub reference: u16,
    pub offset: usize,
    pub length: usize,
}

impl Descriptor {
    fn base_tag(self) -> u16 {
        self.tag & !tag::SPECIAL
    }

    fn data(self, bytes: &[u8]) -> Result<&[u8]> {
        if self.tag & tag::SPECIAL != 0 {
            return Err("imread: HDF4 special storage elements are not supported yet.".into());
        }
        bytes
            .get(self.offset..self.offset.checked_add(self.length).ok_or(BAD)?)
            .ok_or_else(|| BAD.into())
    }
}

pub(in crate::engine) struct Container<'a> {
    bytes: &'a [u8],
    descriptors: Vec<Descriptor>,
    lookup: BTreeMap<(u16, u16), usize>,
    workspace: usize,
}

impl<'a> Container<'a> {
    pub fn parse(engine: &Engine, bytes: &'a [u8]) -> Result<Self> {
        if sniff(bytes).is_none() {
            return Err(BAD.into());
        }
        let mut container = Self {
            bytes,
            descriptors: Vec::new(),
            lookup: BTreeMap::new(),
            workspace: bytes.len(),
        };
        let mut visited = BTreeSet::new();
        let mut block = 4;
        let mut slots = 0usize;
        while block != 0 {
            if block < 4 || visited.contains(&block) {
                return Err(
                    "imread: Invalid HDF4 data descriptor chain (cycle or bad offset).".into(),
                );
            }
            let count = usize::from(be16(bytes, block)?);
            let next = be32(bytes, block.checked_add(2).ok_or(BAD)?)?;
            slots = slots.checked_add(count).ok_or(BAD)?;
            if slots > MAX_DDS || visited.len() >= MAX_DDS {
                return Err("imread: HDF4 data descriptor limit exceeded.".into());
            }
            // Conservative allowance for Vec growth, BTree nodes and image records.
            container.workspace = bytes.len() + slots * 128 + (visited.len() + 1) * 128;
            budget(engine, container.workspace)?;
            visited.insert(block);
            let start = block.checked_add(6).ok_or(BAD)?;
            let end = start.checked_add(count * 12).ok_or(BAD)?;
            let entries = bytes.get(start..end).ok_or(BAD)?;
            for (i, entry) in entries.as_chunks::<12>().0.iter().enumerate() {
                super::poll(engine, i)?;
                let dd = Descriptor {
                    tag: be16(entry, 0)?,
                    reference: be16(entry, 2)?,
                    offset: be32(entry, 4)?,
                    length: be32(entry, 8)?,
                };
                // libdf uses 0xffffffff offset/length in unused slots.
                if dd.tag == tag::NULL {
                    continue;
                }
                if dd.tag == 0
                    || dd.reference == 0
                    || dd
                        .offset
                        .checked_add(dd.length)
                        .is_none_or(|n| n > bytes.len())
                {
                    return Err(BAD.into());
                }
                let key = (dd.base_tag(), dd.reference);
                if container
                    .lookup
                    .insert(key, container.descriptors.len())
                    .is_some()
                {
                    return Err("imread: Invalid HDF4 file (duplicate tag/reference).".into());
                }
                container.descriptors.push(dd);
            }
            block = next;
        }
        Ok(container)
    }

    pub fn find(&self, tag: u16, reference: u16) -> Option<Descriptor> {
        self.lookup
            .get(&(tag, reference))
            .map(|&i| self.descriptors[i])
    }

    /// DD order is file order. Prefer RIGs globally: libdf emits a legacy alias
    /// for the same raster. Do not silently fall back when a RIG is malformed.
    pub fn images(&self) -> impl Iterator<Item = Descriptor> + '_ {
        let rigs = self.descriptors.iter().any(|d| d.base_tag() == tag::RIG);
        self.descriptors.iter().copied().filter(move |d| {
            if rigs {
                d.base_tag() == tag::RIG
            } else {
                matches!(d.base_tag(), tag::RI8 | tag::CI8 | tag::II8)
            }
        })
    }

    pub fn format_version(&self) -> Result<String> {
        let Some(dd) = self
            .descriptors
            .iter()
            .find(|d| d.base_tag() == tag::VERSION)
        else {
            return Ok(String::new());
        };
        let data = dd.data(self.bytes)?;
        if data.len() < 12 {
            return Ok(String::new());
        }
        let major = be32(data, 0)?;
        let minor = be32(data, 4)?;
        let release = be32(data, 8)?;
        Ok(format!("{major}.{minor}.{release}"))
    }

    fn uint8_type(&self, dims: &[u8]) -> Result<()> {
        if be16(dims, 8)? != tag::NT {
            return Err(BAD.into());
        }
        let nt = self
            .find(tag::NT, be16(dims, 10)?)
            .ok_or(BAD)?
            .data(self.bytes)?;
        // DFNT_UCHAR8 (3, emitted by DFR8/DF24) or DFNT_UINT8 (21).
        if nt.len() != 4 || nt[0] != 1 || !matches!(nt[1], 3 | 21) || nt[2] != 8 {
            return Err(
                "imread: HDF4 raster number types other than uint8 are not supported yet.".into(),
            );
        }
        Ok(())
    }

    pub fn image(&self, engine: &Engine, descriptor: Descriptor) -> Result<Image> {
        if descriptor.base_tag() != tag::RIG {
            let dims = self
                .find(tag::ID8, descriptor.reference)
                .ok_or(BAD)?
                .data(self.bytes)?;
            if dims.len() != 4 {
                return Err(BAD.into());
            }
            return Ok(Image {
                reference: descriptor.reference,
                width: usize::from(be16(dims, 0)?),
                height: usize::from(be16(dims, 2)?),
                components: 1,
                interlace: 0,
                compression: match descriptor.base_tag() {
                    tag::CI8 => 11,
                    tag::II8 => 12,
                    _ => 0,
                },
                raster: descriptor,
                palette: self.find(tag::IP8, descriptor.reference),
            });
        }
        let group = descriptor.data(self.bytes)?;
        if !group.len().is_multiple_of(4) || group.len() / 4 > MAX_DDS {
            return Err(BAD.into());
        }
        let (mut dims, mut raster, mut palette, mut palette_dims) = (None, None, None, None);
        for (i, pair) in group.as_chunks::<4>().0.iter().enumerate() {
            super::poll(engine, i)?;
            let member_tag = be16(pair, 0)? & !tag::SPECIAL;
            let slot = match member_tag {
                tag::ID => &mut dims,
                tag::RI | tag::CI => &mut raster,
                tag::LUT => &mut palette,
                tag::LD => &mut palette_dims,
                _ => continue,
            };
            if slot.is_some() {
                return Err("imread: Invalid HDF4 raster group (duplicate member).".into());
            }
            *slot = Some(self.find(member_tag, be16(pair, 2)?).ok_or(BAD)?);
        }
        let dims = dims.ok_or(BAD)?.data(self.bytes)?;
        if dims.len() != 20 {
            return Err(BAD.into());
        }
        self.uint8_type(dims)?;
        if let Some(ld) = palette_dims {
            let ld = ld.data(self.bytes)?;
            if ld.len() != 20 {
                return Err(BAD.into());
            }
            self.uint8_type(ld)?;
            if be32(ld, 0)? != 256
                || be32(ld, 4)? != 1
                || be16(ld, 12)? != 3
                || be16(ld, 14)? != 0
                || be16(ld, 16)? != 0
            {
                return Err("imread: This HDF4 palette layout is not supported yet.".into());
            }
        }
        Ok(Image {
            reference: descriptor.reference,
            width: be32(dims, 0)?,
            height: be32(dims, 4)?,
            components: be16(dims, 12)?,
            interlace: be16(dims, 14)?,
            compression: be16(dims, 16)?,
            raster: raster.ok_or(BAD)?,
            palette,
        })
    }
}

pub(in crate::engine) struct Image {
    pub reference: u16,
    pub width: usize,
    pub height: usize,
    pub components: u16,
    pub interlace: u16,
    pub compression: u16,
    pub raster: Descriptor,
    pub palette: Option<Descriptor>,
}

pub(in crate::engine) fn decode_rle(
    engine: &Engine,
    compressed: &[u8],
    expected_len: usize,
) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(expected_len);
    let mut pos = 0usize;
    while out.len() < expected_len {
        super::poll(engine, out.len())?;
        let control = *compressed
            .get(pos)
            .ok_or("imread: Invalid or truncated HDF4 RLE stream.")?;
        pos += 1;
        let count = usize::from(control & 0x7f);
        if count == 0 {
            return Err("imread: Invalid HDF4 RLE stream (zero-length run).".into());
        }
        if count > expected_len - out.len() {
            return Err("imread: Invalid HDF4 RLE stream (run exceeds image size).".into());
        }
        if control & 0x80 != 0 {
            let value = *compressed
                .get(pos)
                .ok_or("imread: Invalid or truncated HDF4 RLE stream.")?;
            pos += 1;
            out.resize(out.len() + count, value);
        } else {
            let end = pos
                .checked_add(count)
                .ok_or("imread: Invalid or truncated HDF4 RLE stream.")?;
            let slice = compressed
                .get(pos..end)
                .ok_or("imread: Invalid or truncated HDF4 RLE stream.")?;
            out.extend_from_slice(slice);
            pos = end;
        }
    }
    Ok(out)
}

fn num(v: f64) -> Value {
    Value::Matrix(Matrix::scalar(v))
}

fn txt(s: &str) -> Value {
    Value::Text(s.to_owned())
}

pub(in crate::engine) fn parse_ref(value: &Value) -> Result<u16> {
    let vals = super::numbers(value)
        .filter(|v| {
            v.len() == 1
                && v[0].is_finite()
                && v[0].fract() == 0.
                && v[0] >= 1.
                && v[0] <= f64::from(u16::MAX)
        })
        .ok_or("imread: HDF4 reference number must be a positive integer scalar.")?;
    Ok(vals[0] as u16)
}

pub(in crate::engine) fn info(
    engine: &Engine,
    bytes: &[u8],
) -> Result<(Vec<&'static str>, Vec<Vec<Value>>)> {
    let container = Container::parse(engine, bytes)?;
    let descriptors: Vec<Descriptor> = container.images().collect();
    if descriptors.is_empty() {
        return Err("imfinfo: HDF4 file contains no raster images.".into());
    }
    let count = descriptors.len();
    let names = vec![
        "Format",
        "FormatVersion",
        "Width",
        "Height",
        "BitDepth",
        "ColorType",
        "FormatSignature",
        "NumberOfImages",
        "Compression",
        "Interlace",
        "Reference",
    ];
    // Admit struct slots (3 base fields + 11 HDF4 fields per image) before building rows.
    let total_fields = 3 + names.len();
    let slots = count
        .checked_mul(total_fields)
        .ok_or("imfinfo: too many HDF4 images")?;
    if slots > crate::script_containers::MAX_CELL_SLOTS {
        return Err("imfinfo: HDF4 image count exceeds the struct array limit".into());
    }
    let meta_elements = count.saturating_mul(MAGIC.len());
    engine.preflight_elements(slots.saturating_add(meta_elements))?;
    let version = container.format_version()?;
    let signature = Value::Matrix(Matrix::from_column_vec(
        1,
        4,
        MAGIC.iter().map(|&b| f64::from(b)).collect(),
    )?);
    let mut rows = Vec::with_capacity(count);
    for dd in descriptors {
        super::poll(engine, rows.len())?;
        let image = container.image(engine, dd)?;
        let bit_depth = if image.components == 3 {
            24.0
        } else {
            8.0 * f64::from(image.components)
        };
        let color_type = if image.components == 1 {
            if image.palette.is_some() {
                "indexed"
            } else {
                "grayscale"
            }
        } else {
            "truecolor"
        };
        let compression = match image.compression {
            0 => "none",
            11 => "rle",
            12 => "imcomp",
            13 | 14 => "jpeg",
            _ => "unknown",
        };
        let interlace = if image.components == 3 {
            match image.interlace {
                0 => "pixel",
                1 => "line",
                2 => "plane",
                _ => return Err("imfinfo: Invalid HDF4 interlace value.".into()),
            }
        } else {
            "none"
        };
        rows.push(vec![
            txt("hdf"),
            txt(&version),
            num(image.width as f64),
            num(image.height as f64),
            num(bit_depth),
            txt(color_type),
            signature.clone(),
            num(count as f64),
            txt(compression),
            txt(interlace),
            num(f64::from(image.reference)),
        ]);
    }
    Ok((names, rows))
}

pub(in crate::engine) fn read(
    engine: &Engine,
    bytes: &[u8],
    reference: Option<u16>,
    count: usize,
) -> Result<Vec<Value>> {
    let container = Container::parse(engine, bytes)?;
    let selected = match reference {
        Some(r) => container
            .images()
            .find(|d| d.reference == r)
            .ok_or_else(|| format!("imread: HDF4 raster image with reference {r} not found."))?,
        None => container
            .images()
            .next()
            .ok_or("imread: HDF4 file contains no raster images.")?,
    };
    let image = container.image(engine, selected)?;
    if !matches!(image.components, 1 | 3) {
        return Err(format!(
            "imread: HDF4 images with {} components are not supported yet (expected 1 or 3, reference {}).",
            image.components, image.reference
        ));
    }
    if image.interlace > 2 {
        return Err("imread: Invalid HDF4 interlace value.".into());
    }
    match image.compression {
        0 => {
            if matches!(image.raster.base_tag(), tag::CI | tag::CI8 | tag::II8) {
                return Err(BAD.into());
            }
        }
        11 => {}
        12 => {
            return Err("imread: HDF4 IMCOMP-compressed images are not supported yet.".into());
        }
        13 | 14 => {
            return Err("imread: HDF4 JPEG-compressed images are not supported yet.".into());
        }
        other => {
            return Err(format!(
                "imread: HDF4 compression scheme {other} is not supported yet."
            ));
        }
    }
    let (h, w) = (image.height, image.width);
    let comps = usize::from(image.components);
    guard("HDF4", h, w, comps)?;
    let hw = h.checked_mul(w).ok_or(BAD)?;
    let n = hw.checked_mul(comps).ok_or(BAD)?;
    let raster = image.raster.data(bytes)?;
    if image.compression == 0 && raster.len() != n {
        return Err(BAD.into());
    }
    let palette = if comps == 1 {
        let pal = image.palette.map(|dd| dd.data(bytes)).transpose()?;
        if pal.is_some_and(|p| p.len() != 768) {
            return Err("imread: Invalid HDF4 palette (expected 768 bytes).".into());
        }
        pal
    } else {
        None
    };
    let palette_elements = if count >= 2 && palette.is_some() {
        768
    } else {
        0
    };
    let decode_scratch = if image.compression == 11 { n } else { 0 };
    budget(
        engine,
        container
            .workspace
            .checked_add(n)
            .and_then(|v| v.checked_add(decode_scratch))
            .and_then(|v| v.checked_add(palette_elements * 8))
            .ok_or(BAD)?,
    )?;
    engine.preflight_elements(n + palette_elements)?;
    let decoded = if image.compression == 11 {
        Some(decode_rle(engine, raster, n)?)
    } else {
        None
    };
    let raw = decoded.as_deref().unwrap_or(raster);
    // Convert directly to typed column-major storage, without a double image copy.
    let pixels = if comps == 1 {
        TypedArray::try_from_ints(
            NumericClass::Uint8,
            h,
            w,
            (0..n).map(|i| {
                super::poll(engine, i)?;
                Ok(i128::from(raw[(i % h) * w + i / h]))
            }),
        )?
    } else {
        TypedArray::try_from_ints(
            NumericClass::Uint8,
            h,
            w * 3,
            (0..n).map(|i| {
                super::poll(engine, i)?;
                let ch = i / hw;
                let rem = i % hw;
                let c = rem / h;
                let r = rem % h;
                let src = match image.interlace {
                    0 => (r * w + c) * 3 + ch,
                    1 => (r * 3 + ch) * w + c,
                    2 => ch * hw + r * w + c,
                    _ => unreachable!(),
                };
                Ok(i128::from(raw[src]))
            }),
        )?
        .with_dims(&[h, w, 3])?
    };
    let mut values = vec![Value::Container(Array::Typed(pixels))];
    if count >= 2 {
        values.push(if let Some(palette) = palette {
            let data = (0..768)
                .map(|i| f64::from(palette[(i % 256) * 3 + i / 256]) / 255.)
                .collect();
            Value::Matrix(Matrix::from_column_vec(256, 3, data)?)
        } else {
            empty()
        });
    }
    if count >= 3 {
        values.push(empty());
    }
    Ok(values)
}
