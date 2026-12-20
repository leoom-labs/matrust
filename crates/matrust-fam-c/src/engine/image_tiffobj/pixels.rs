//! Pixel layout of one image directory, strip and tile decoding into
//! column-major typed arrays, and the RGBA interface.
use std::ops::Range;

use super::super::{Engine, image_basic as basic};
use super::file::{self, Ifd, Source};
use super::tags;
use crate::Result;

/// Samples per pixel that are read; more is refused with a clear message.
const MAX_SAMPLES: usize = 4096;

/// How the image of a directory is stored.
pub(super) struct Layout {
    pub width: usize,
    pub height: usize,
    /// 1, 2, 4, 8, 16, 32 or 64, the same for every sample.
    pub bits: u32,
    pub samples: usize,
    /// 1 unsigned, 2 signed, 3 IEEE floating point.
    pub format: u32,
    pub compression: u32,
    pub predictor: u32,
    pub photometric: u32,
    /// PlanarConfiguration 2 with more than one sample.
    pub separate: bool,
    pub tiled: bool,
    /// Tile size, or the image width and the rows per strip.
    pub chunk_w: usize,
    pub chunk_h: usize,
    /// Strips or tiles across and down one plane.
    pub across: usize,
    pub down: usize,
    offsets: Vec<u64>,
    counts: Vec<u64>,
    /// FillOrder 2: the first pixel is in the low-order bits.
    low_bit_first: bool,
    pub extra: Vec<u32>,
    pub orientation: u32,
}

impl Layout {
    /// Strips or tiles of one plane.
    pub(super) fn per_plane(&self) -> usize {
        self.across * self.down
    }

    /// Strips or tiles of the image, every plane counted.
    pub(super) fn chunks(&self) -> usize {
        self.per_plane() * if self.separate { self.samples } else { 1 }
    }

    pub(super) fn new(e: &Engine, src: &Source, ifd: &Ifd) -> Result<Self> {
        let all = |tag: u32| src.nums(e, ifd, tag);
        let one = |tag: u32, default: f64| -> Result<usize> {
            let x = all(tag)?
                .and_then(|v| v.first().copied())
                .unwrap_or(default);
            if x >= 0. && x.fract() == 0. && x <= f64::from(u32::MAX) {
                Ok(x as usize)
            } else {
                Err(format!(
                    "invalid value of the {} tag",
                    tags::tag_name(tag).map_or_else(|| tag.to_string(), str::to_owned)
                ))
            }
        };
        let (width, height) = (one(256, 0.)?, one(257, 0.)?);
        if width == 0 || height == 0 {
            return Err("the directory has no ImageWidth or ImageLength".into());
        }
        let samples = one(277, 1.)?;
        if samples == 0 || samples > MAX_SAMPLES {
            return Err(format!(
                "SamplesPerPixel {samples} is not supported (1 to {MAX_SAMPLES})"
            ));
        }
        if one(32997, 1.)? > 1 {
            return Err("images with ImageDepth above 1 are not supported".into());
        }
        let uniform = |tag: u32, default: f64, what: &str| -> Result<u32> {
            let v = all(tag)?.unwrap_or_default();
            let first = v.first().copied().unwrap_or(default);
            if v.iter().any(|&x| x != first) {
                return Err(format!("a different {what} per sample is not supported"));
            }
            Ok(if (0. ..=65535.).contains(&first) && first.fract() == 0. {
                first as u32
            } else {
                u32::MAX
            })
        };
        let bits = uniform(258, 1., "BitsPerSample")?;
        // SampleFormat 4 (undefined) reads as unsigned, as LibTIFF treats it.
        let format = match uniform(339, 1., "SampleFormat")? {
            4 => 1,
            f => f,
        };
        let supported = match format {
            1 => matches!(bits, 1 | 2 | 4 | 8 | 16 | 32 | 64),
            2 => matches!(bits, 8 | 16 | 32 | 64),
            3 => matches!(bits, 32 | 64),
            _ => false,
        };
        if !supported {
            let kind = match format {
                1 => "unsigned integer",
                2 => "signed integer",
                3 => "floating-point",
                5 | 6 => "complex",
                _ => "unknown-format",
            };
            return Err(format!(
                "{bits}-bit {kind} samples are not supported (unsigned 1, 2, 4, 8, 16, 32, 64; signed 8, 16, 32, 64; floating point 32, 64)"
            ));
        }
        let compression = one(259, 1.)? as u32;
        let predictor = one(317, 1.)? as u32;
        match predictor {
            1 => {}
            2 if bits >= 8 => {}
            3 if format == 3 => {}
            _ => {
                return Err(format!(
                    "Predictor {predictor} with {bits}-bit samples is not supported"
                ));
            }
        }
        let photometric = one(262, 1.)? as u32;
        if photometric == 6 {
            let sub = all(530)?.unwrap_or_else(|| vec![2., 2.]);
            if sub != [1., 1.] {
                return Err(
                    "YCbCr images with subsampled chroma (YCbCrSubSampling other than [1 1]) are not supported"
                        .into(),
                );
            }
        }
        let separate = match one(284, 1.)? {
            1 => false,
            2 => samples > 1,
            p => return Err(format!("invalid PlanarConfiguration {p}")),
        };
        let tiled = ifd.get(322).is_some() || ifd.get(324).is_some();
        let (chunk_w, chunk_h) = if tiled {
            let (w, h) = (one(322, 0.)?, one(323, 0.)?);
            if w == 0 || h == 0 {
                return Err("the tiled image has no TileWidth or TileLength".into());
            }
            (w, h)
        } else {
            // The default RowsPerStrip, 2^32-1, means one strip.
            (width, one(278, f64::from(u32::MAX))?.clamp(1, height))
        };
        let (across, down) = (width.div_ceil(chunk_w), height.div_ceil(chunk_h));
        let (offset_tag, count_tag) = if tiled { (324, 325) } else { (273, 279) };
        let kind = if tiled { "tile" } else { "strip" };
        let chunks = across
            .checked_mul(down)
            .and_then(|n| n.checked_mul(if separate { samples } else { 1 }))
            .ok_or("the strip or tile count overflows")?;
        // The offsets and byte counts stay with the object, 8 bytes each per
        // strip or tile: refused here, before anything is read or allocated.
        if chunks.saturating_mul(16) > file::budget(e) {
            return Err(format!(
                "the offsets and byte counts of the {chunks} {kind}s exceed the workspace memory limit"
            ));
        }
        let offsets = src
            .offsets(e, ifd, offset_tag, chunks, 0)?
            .ok_or_else(|| format!("the directory has no usable {kind} offsets"))?;
        if offsets.len() < chunks {
            return Err(format!(
                "the directory lists {} {kind} offsets where the image needs {chunks}",
                offsets.len()
            ));
        }
        let mut l = Self {
            width,
            height,
            bits,
            samples,
            format,
            compression,
            predictor,
            photometric,
            separate,
            tiled,
            chunk_w,
            chunk_h,
            across,
            down,
            offsets,
            counts: Vec::new(),
            low_bit_first: one(266, 1.)? == 2,
            // One entry per sample at most is ever looked at.
            extra: all(338)?
                .unwrap_or_default()
                .iter()
                .take(samples)
                .map(|&x| x as u32)
                .collect(),
            orientation: one(274, 1.)? as u32,
        };
        let held = l.offsets.capacity() * size_of::<u64>();
        l.counts = match src.offsets(e, ifd, count_tag, chunks, held)? {
            Some(counts) if counts.len() >= chunks => counts,
            // Old writers leave the byte counts out of uncompressed files.
            _ if compression == 1 => {
                let mut counts = Vec::new();
                counts
                    .try_reserve_exact(chunks)
                    .map_err(|_| "unable to allocate the strip or tile table")?;
                for i in 0..chunks {
                    counts.push(l.stored(i)?.2 as u64);
                }
                counts
            }
            _ => return Err(format!("the directory has no usable {kind} byte counts")),
        };
        Ok(l)
    }

    /// Bytes this layout keeps while its object caches it.
    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>()
            + (self.offsets.capacity() + self.counts.capacity()) * size_of::<u64>()
            + self.extra.capacity() * size_of::<u32>()
    }

    /// Samples in one stored strip or tile row group: 1 for separate planes.
    fn chunk_samples(&self) -> usize {
        if self.separate { 1 } else { self.samples }
    }

    /// Stored width and height in pixels and size in bytes of chunk `index`
    /// before compression. Tiles are stored whole; the last strip is short.
    fn stored(&self, index: usize) -> Result<(usize, usize, usize)> {
        let k = index % self.per_plane();
        let (w, h) = if self.tiled {
            (self.chunk_w, self.chunk_h)
        } else {
            (self.width, self.chunk_h.min(self.height - k * self.chunk_h))
        };
        let bytes = w
            .checked_mul(self.chunk_samples())
            .and_then(|n| n.checked_mul(self.bits as usize))
            .map(|n| n.div_ceil(8))
            .and_then(|n| n.checked_mul(h))
            .ok_or("the strip or tile size overflows")?;
        Ok((w, h, bytes))
    }

    /// Bytes of one decoded sample.
    fn element(&self) -> usize {
        (self.bits as usize / 8).max(1)
    }

    /// Most bytes `chunk` holds at once for chunk `index`: the stored bytes
    /// beside the decoded ones while a decoder runs, then the decoded ones
    /// beside the copy that expands packed bits to one byte per sample or
    /// undoes the floating-point predictor.
    fn chunk_peak(&self, index: usize) -> Result<usize> {
        let (w, h, expected) = self.stored(index)?;
        let (packed, decoded) = if self.compression == 1 {
            (0, expected)
        } else {
            (
                usize::try_from(self.counts[index])
                    .map_err(|_| "a strip or tile byte count is too large")?,
                file::decoded_bytes(self.compression, expected),
            )
        };
        let expanded = if self.bits < 8 {
            w.saturating_mul(self.chunk_samples()).saturating_mul(h)
        } else if self.predictor == 3 {
            expected
        } else {
            0
        };
        Ok(decoded.saturating_add(packed.max(expanded)))
    }

    /// Samples of chunk `index` as rows of native-endian elements, the
    /// predictor undone and packed bits expanded to one byte per sample.
    /// `held`: bytes the caller has allocated for the result and not yet
    /// handed to the workspace; they count against the budget with the
    /// buffers made here.
    fn chunk(
        &self,
        e: &Engine,
        src: &Source,
        index: usize,
        held: usize,
    ) -> Result<(Vec<u8>, usize, usize)> {
        let (w, h, expected) = self.stored(index)?;
        // Refused before any buffer exists: a tile far larger than its image
        // costs its full size, however few of its pixels are asked for.
        if self.chunk_peak(index)?.saturating_add(held) > file::budget(e) {
            return Err("a strip or tile exceeds the workspace memory limit".into());
        }
        let (at, count) = (self.offsets[index], self.counts[index]);
        let mut raw = if self.compression == 1 {
            if count < expected as u64 {
                return Err(format!(
                    "a strip or tile holds {count} bytes where {expected} are needed"
                ));
            }
            src.bytes(e, at, expected)?
        } else {
            let count =
                usize::try_from(count).map_err(|_| "a strip or tile byte count is too large")?;
            let packed = src.bytes(e, at, count)?;
            e.check_cancel()?;
            file::decompress(self.compression, &packed, expected, &e.cancel)?
        };
        e.check_cancel()?;
        // The passes below look at the cancel flag every 64 KiB as well.
        let mut pace = file::Pace::new(&e.cancel);
        let mut done = 0;
        let spp = self.chunk_samples();
        let row_samples = w * spp;
        if self.bits < 8 {
            if self.low_bit_first {
                for block in raw.chunks_mut(file::POLL_STEP) {
                    pace.at(done)?;
                    done += block.len();
                    for b in block {
                        *b = b.reverse_bits();
                    }
                }
            }
            let bits = self.bits as usize;
            let row_bytes = (row_samples * bits).div_ceil(8);
            let mask = (1u8 << bits) - 1;
            let mut out = Vec::new();
            out.try_reserve_exact(row_samples * h)
                .map_err(|_| "unable to allocate a decoding buffer")?;
            for row in raw.chunks_exact(row_bytes) {
                let mut from = 0;
                while from < row_samples {
                    pace.at(done)?;
                    let to = row_samples.min(from + file::POLL_STEP);
                    out.extend((from..to).map(|i| {
                        let bit = i * bits;
                        (row[bit / 8] >> (8 - bits - bit % 8)) & mask
                    }));
                    done += to - from;
                    from = to;
                }
            }
            return Ok((out, w, h));
        }
        let size = self.element();
        let row_bytes = row_samples * size;
        if self.predictor == 3 {
            // Floating-point predictor (Adobe Photoshop TIFF Technical Note 3):
            // bytes are differenced along the row, then stored as planes of
            // equal significance, most significant first.
            let mut out = Vec::new();
            out.try_reserve_exact(raw.len())
                .map_err(|_| "unable to allocate a decoding buffer")?;
            out.resize(raw.len(), 0u8);
            for (row, dst) in raw
                .chunks_exact_mut(row_bytes)
                .zip(out.chunks_exact_mut(row_bytes))
            {
                pace.at(done)?;
                done += row_bytes;
                for i in spp..row_bytes {
                    row[i] = row[i].wrapping_add(row[i - spp]);
                }
                for (i, sample) in dst.chunks_exact_mut(size).enumerate() {
                    for (k, byte) in sample.iter_mut().enumerate() {
                        let plane = if cfg!(target_endian = "big") {
                            k
                        } else {
                            size - 1 - k
                        };
                        *byte = row[plane * row_samples + i];
                    }
                }
            }
            return Ok((out, w, h));
        }
        if size > 1 && src.big_endian != cfg!(target_endian = "big") {
            // POLL_STEP is a multiple of every sample size.
            for block in raw.chunks_mut(file::POLL_STEP) {
                pace.at(done)?;
                done += block.len();
                for sample in block.chunks_exact_mut(size) {
                    sample.reverse();
                }
            }
        }
        if self.predictor == 2 {
            for row in raw.chunks_exact_mut(row_bytes) {
                pace.at(done)?;
                done += row_bytes;
                accumulate(row, size, spp);
            }
        }
        Ok((raw, w, h))
    }

    /// The `h`-by-`w` window at zero-based (`y0`, `x0`) of samples `planes`.
    pub(super) fn window(
        &self,
        e: &Engine,
        src: &Source,
        (y0, h): (usize, usize),
        (x0, w): (usize, usize),
        planes: Range<usize>,
    ) -> Result<Pixels> {
        let c = planes.len();
        if h == 0 || w == 0 || c == 0 {
            return Err("the requested part of the image is empty".into());
        }
        basic::admit("Tiff", h, w, c)?;
        let size = self.element();
        let n = h * w * c;
        if n.saturating_mul(size) > file::budget(e) {
            return Err(format!(
                "the {h}-by-{w}-by-{c} image exceeds the workspace memory limit"
            ));
        }
        // The window is alive, outside the workspace, while its chunks decode.
        let held = n * size;
        let mut data = match (self.bits, self.format) {
            (1, _) => Data::Bool(zeros(n)?),
            (2 | 4 | 8, 1) => Data::U8(zeros(n)?),
            (8, _) => Data::I8(zeros(n)?),
            (16, 1) => Data::U16(zeros(n)?),
            (16, _) => Data::I16(zeros(n)?),
            (32, 1) => Data::U32(zeros(n)?),
            (32, 2) => Data::I32(zeros(n)?),
            (32, _) => Data::F32(zeros(n)?),
            (64, 1) => Data::U64(zeros(n)?),
            (64, 2) => Data::I64(zeros(n)?),
            _ => Data::F64(zeros(n)?),
        };
        let out = data.bytes_mut();
        let spp = self.chunk_samples();
        let per_plane = self.per_plane();
        // Separate planes are stored one after the other; chunky data holds
        // every sample in each chunk.
        let stored_planes = if self.separate { planes.clone() } else { 0..1 };
        for stored in stored_planes {
            for cy in y0 / self.chunk_h..=(y0 + h - 1) / self.chunk_h {
                for cx in x0 / self.chunk_w..=(x0 + w - 1) / self.chunk_w {
                    let index = stored * per_plane + cy * self.across + cx;
                    let (chunk, cw, ch) = self.chunk(e, src, index, held)?;
                    let (top, left) = (cy * self.chunk_h, cx * self.chunk_w);
                    let rows = y0.max(top)..(y0 + h).min(top + ch);
                    let cols = x0.max(left)..(x0 + w).min(left + cw).min(self.width);
                    let samples = if self.separate {
                        stored..stored + 1
                    } else {
                        planes.clone()
                    };
                    for sample in samples {
                        let from = if self.separate { 0 } else { sample };
                        let plane = sample - planes.start;
                        for x in cols.clone() {
                            basic::poll_column(e, x, rows.len())?;
                            let mut s =
                                (((rows.start - top) * cw + (x - left)) * spp + from) * size;
                            let mut d = ((plane * w + (x - x0)) * h + (rows.start - y0)) * size;
                            for _ in rows.clone() {
                                out[d..d + size].copy_from_slice(&chunk[s..s + size]);
                                s += cw * spp * size;
                                d += size;
                            }
                        }
                    }
                }
            }
        }
        Ok(Pixels { h, w, c, data })
    }

    /// The window through the RGBA interface: associated-alpha RGB and alpha
    /// planes of 8 bits, each `h`-by-`w` column-major, after the Orientation
    /// flips.
    pub(super) fn rgba(
        &self,
        e: &Engine,
        src: &Source,
        ifd: &Ifd,
        rows: (usize, usize),
        cols: (usize, usize),
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        let unsupported =
            |what: &str| -> String { format!("the RGBA interface does not support {what}") };
        if self.format != 1 || self.bits > 16 {
            return Err(unsupported(
                "this sample type (unsigned samples of 1 to 16 bits are converted)",
            ));
        }
        let colors = match self.photometric {
            0 | 1 | 3 => 1,
            2 => 3,
            5 => 4,
            p => {
                return Err(unsupported(&format!(
                    "the photometric interpretation {}",
                    tags::constant_label("Photometric", p).unwrap_or_else(|| p.to_string())
                )));
            }
        };
        if self.samples < colors {
            return Err(unsupported(&format!(
                "{} samples per pixel with this photometric interpretation",
                self.samples
            )));
        }
        if self.photometric >= 2 && self.bits < 8 {
            return Err(unsupported(&format!(
                "{}-bit samples with this photometric interpretation",
                self.bits
            )));
        }
        if self.photometric == 5 && self.bits != 8 {
            return Err(unsupported("separated (CMYK) images other than 8-bit"));
        }
        if self.photometric == 3 && self.bits > 8 {
            return Err(unsupported("palette images of more than 8 bits"));
        }
        // LibTIFF: an unspecified extra sample of a 4-sample image, and the
        // fourth sample of an RGB image without ExtraSamples, are associated alpha.
        let alpha = if self.samples > colors && self.photometric != 5 {
            match self.extra.first() {
                Some(1) => Alpha::Associated,
                Some(2) => Alpha::Unassociated,
                Some(_) if self.samples > 3 => Alpha::Associated,
                None if self.samples == 4 && self.photometric == 2 => Alpha::Associated,
                _ => Alpha::None,
            }
        } else {
            Alpha::None
        };
        let map = if self.photometric == 3 {
            let map = src
                .nums(e, ifd, 320)?
                .ok_or("the palette image has no ColorMap tag")?;
            let entries = 1usize << self.bits;
            if map.len() < 3 * entries {
                return Err("the ColorMap tag is too short for the bit depth".into());
            }
            // LibTIFF: a map with no value above 255 is an 8-bit map.
            let shift = if map.iter().any(|&v| v >= 256.) { 8 } else { 0 };
            map[..3 * entries]
                .iter()
                .map(|&v| ((v as u32) >> shift) as u8)
                .collect()
        } else {
            Vec::new()
        };
        let used = colors + usize::from(!matches!(alpha, Alpha::None));
        // The decoded samples plus the four 8-bit output planes.
        let n = rows.1.saturating_mul(cols.1);
        if n.saturating_mul(4 + used * self.element()) > file::budget(e) {
            return Err(format!(
                "the {}-by-{} RGBA image exceeds the workspace memory limit",
                rows.1, cols.1
            ));
        }
        let p = self.window(e, src, rows, cols, 0..used)?;
        let (h, w) = (p.h, p.w);
        let sample: Box<dyn Fn(usize) -> u32 + '_> = match &p.data {
            Data::Bool(v) | Data::U8(v) => Box::new(move |i| u32::from(v[i])),
            Data::U16(v) => Box::new(move |i| u32::from(v[i])),
            _ => return Err(unsupported("this sample type")),
        };
        // Largest sample value, and its 8-bit scaling. 16-bit samples: LibTIFF
        // rounds colour and alpha, (v + 128) / 257, and keeps the high byte of
        // grey values.
        let full = (1u32 << self.bits) - 1;
        let color8 = |v: u32| {
            if self.bits == 16 {
                (v + 128) / 257
            } else {
                v * 255 / full
            }
        };
        let gray8 = |v: u32| {
            if self.bits == 16 {
                v >> 8
            } else {
                v * 255 / full
            }
        };
        let (flip_x, flip_y) = match self.orientation {
            2 | 6 => (true, false),
            3 | 7 => (true, true),
            4 | 8 => (false, true),
            _ => (false, false),
        };
        let mut rgb = zeros::<u8>(n * 3)?;
        let mut a = zeros::<u8>(n)?;
        let entries = map.len() / 3;
        let last = map.len().saturating_sub(1);
        for x in 0..w {
            basic::poll_column(e, x, h)?;
            let tx = if flip_x { w - 1 - x } else { x };
            for y in 0..h {
                let i = x * h + y;
                let ty = if flip_y { h - 1 - y } else { y };
                let o = tx * h + ty;
                let mut color = match self.photometric {
                    0 => [gray8(full - sample(i).min(full)); 3],
                    1 => [gray8(sample(i)); 3],
                    3 => {
                        let k = sample(i) as usize;
                        [0, 1, 2].map(|c| u32::from(map[(c * entries + k).min(last)]))
                    }
                    2 => [0, 1, 2].map(|c| color8(sample(c * n + i))),
                    _ => {
                        let k = 255 - sample(3 * n + i);
                        [0, 1, 2].map(|c| k * (255 - sample(c * n + i)) / 255)
                    }
                };
                let alpha8 = match alpha {
                    Alpha::None => 255,
                    _ => color8(sample(colors * n + i)),
                };
                if matches!(alpha, Alpha::Unassociated) {
                    color = color.map(|v| (v * alpha8 + 127) / 255);
                }
                for (c, v) in color.into_iter().enumerate() {
                    rgb[c * n + o] = v as u8;
                }
                a[o] = alpha8 as u8;
            }
        }
        Ok((rgb, a))
    }
}

enum Alpha {
    None,
    Associated,
    Unassociated,
}

/// Undoes horizontal differencing on one row of native-endian samples.
fn accumulate(row: &mut [u8], size: usize, spp: usize) {
    let step = spp * size;
    match size {
        1 => {
            for i in step..row.len() {
                row[i] = row[i].wrapping_add(row[i - step]);
            }
        }
        2 => {
            for i in (step..row.len()).step_by(2) {
                let a = u16::from_ne_bytes([row[i], row[i + 1]]);
                let b = u16::from_ne_bytes([row[i - step], row[i - step + 1]]);
                row[i..i + 2].copy_from_slice(&a.wrapping_add(b).to_ne_bytes());
            }
        }
        4 => {
            for i in (step..row.len()).step_by(4) {
                let a = u32::from_ne_bytes(row[i..i + 4].try_into().unwrap());
                let b = u32::from_ne_bytes(row[i - step..i - step + 4].try_into().unwrap());
                row[i..i + 4].copy_from_slice(&a.wrapping_add(b).to_ne_bytes());
            }
        }
        _ => {
            for i in (step..row.len()).step_by(8) {
                let a = u64::from_ne_bytes(row[i..i + 8].try_into().unwrap());
                let b = u64::from_ne_bytes(row[i - step..i - step + 8].try_into().unwrap());
                row[i..i + 8].copy_from_slice(&a.wrapping_add(b).to_ne_bytes());
            }
        }
    }
}

fn zeros<T: bytemuck::Pod>(n: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)
        .map_err(|_| "unable to allocate the image")?;
    v.resize(n, T::zeroed());
    Ok(v)
}

/// A decoded window: `h`-by-`w`-by-`c`, column-major.
pub(super) struct Pixels {
    pub h: usize,
    pub w: usize,
    pub c: usize,
    pub data: Data,
}

pub(super) enum Data {
    /// One-bit samples, one byte (0 or 1) each.
    Bool(Vec<u8>),
    U8(Vec<u8>),
    I8(Vec<i8>),
    U16(Vec<u16>),
    I16(Vec<i16>),
    U32(Vec<u32>),
    I32(Vec<i32>),
    U64(Vec<u64>),
    I64(Vec<i64>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl Data {
    fn bytes_mut(&mut self) -> &mut [u8] {
        match self {
            Self::Bool(v) | Self::U8(v) => v,
            Self::I8(v) => bytemuck::cast_slice_mut(v),
            Self::U16(v) => bytemuck::cast_slice_mut(v),
            Self::I16(v) => bytemuck::cast_slice_mut(v),
            Self::U32(v) => bytemuck::cast_slice_mut(v),
            Self::I32(v) => bytemuck::cast_slice_mut(v),
            Self::U64(v) => bytemuck::cast_slice_mut(v),
            Self::I64(v) => bytemuck::cast_slice_mut(v),
            Self::F32(v) => bytemuck::cast_slice_mut(v),
            Self::F64(v) => bytemuck::cast_slice_mut(v),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One strip or tile of `chunk_w` by `chunk_h` pixels behind a one-pixel image.
    fn layout(bits: u32, compression: u32, predictor: u32, chunk: (usize, usize)) -> Layout {
        Layout {
            width: 1,
            height: 1,
            bits,
            samples: 1,
            format: if predictor == 3 { 3 } else { 1 },
            compression,
            predictor,
            photometric: 1,
            separate: false,
            tiled: true,
            chunk_w: chunk.0,
            chunk_h: chunk.1,
            across: 1,
            down: 1,
            offsets: vec![8],
            counts: vec![1000],
            low_bit_first: false,
            extra: Vec::new(),
            orientation: 1,
        }
    }

    #[test]
    fn chunk_peak_counts_stored_decoded_and_expanded_bytes() {
        const MIB: usize = 1 << 20;
        // The review case: a 32768-by-16384 one-bit tile is 64 MiB packed and
        // 512 MiB at one byte per sample; both are alive together.
        let l = layout(1, 8, 1, (32768, 16384));
        assert_eq!(l.stored(0).unwrap(), (32768, 16384, 64 * MIB));
        assert_eq!(l.chunk_peak(0).unwrap(), 64 * MIB + 512 * MIB);
        // Uncompressed: the same, there is no separate stored buffer.
        assert_eq!(
            layout(1, 1, 1, (32768, 16384)).chunk_peak(0).unwrap(),
            576 * MIB
        );
        // Two and four bits expand four and two times; rows end on a byte.
        assert_eq!(
            layout(2, 1, 1, (1001, 10)).chunk_peak(0).unwrap(),
            251 * 10 + 1001 * 10
        );
        assert_eq!(
            layout(4, 1, 1, (1001, 10)).chunk_peak(0).unwrap(),
            501 * 10 + 1001 * 10
        );
        // Whole bytes decode in place: the stored bytes beside the decoded ones.
        assert_eq!(
            layout(16, 8, 2, (100, 10)).chunk_peak(0).unwrap(),
            2000 + 1000
        );
        assert_eq!(layout(16, 1, 1, (100, 10)).chunk_peak(0).unwrap(), 2000);
        // LZW keeps room for one table string past the end.
        assert_eq!(
            layout(8, 5, 1, (100, 10)).chunk_peak(0).unwrap(),
            1000 + 4096 + 1000
        );
        // The floating-point predictor writes a second copy; the stored bytes
        // are gone by then, so the larger of the two counts.
        assert_eq!(
            layout(32, 8, 3, (100, 10)).chunk_peak(0).unwrap(),
            4000 + 4000
        );
        let mut l = layout(32, 8, 3, (100, 10));
        l.counts = vec![9000];
        assert_eq!(l.chunk_peak(0).unwrap(), 4000 + 9000);
        // Sizes past the address space are refused, not wrapped.
        let l = layout(1, 1, 1, (usize::MAX / 2, 16));
        assert!(l.chunk_peak(0).is_err() || l.chunk_peak(0).unwrap() == usize::MAX);
    }
}
