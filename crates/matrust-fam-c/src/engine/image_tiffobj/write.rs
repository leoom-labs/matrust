//! TIFF 6.0 / BigTIFF container writer of the Tiff object: pending tags,
//! strip and tile encoding (none, PackBits, LZW, Deflate), directories
//! appended to the file and relinked in place.
//!
//! Clean-room: TIFF 6.0 (sections 2, 9, 13, 14), the BigTIFF layout and the
//! Adobe Deflate technical note. The file is opened per operation, so the
//! state stays plain data that copies of the engine can share.
use std::{
    collections::{BTreeMap, HashMap},
    fs::OpenOptions,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::atomic::AtomicBool,
};

use super::file::{MAX_VALUE, Pace};
use crate::Result;

/// One tag value, stored in the byte order of the file.
#[derive(Clone)]
pub(super) struct Field {
    pub typ: u16,
    pub count: u64,
    pub data: Vec<u8>,
}

/// The directory being built and where it goes in the file.
#[derive(Clone, Default)]
pub(super) struct Writer {
    /// BigTIFF: 64-bit offsets.
    pub big: bool,
    pub big_endian: bool,
    pub tags: BTreeMap<u16, Field>,
    /// Offsets and byte counts of the strips or tiles written so far.
    pub offsets: Vec<u64>,
    pub counts: Vec<u64>,
    /// Per strip or tile: its slot in the file may be overwritten in place
    /// (checked by `reusable`, or appended by this writer).
    pub reuse: Vec<bool>,
    /// File position of the offset field that points at this directory.
    pub link: u64,
    /// Offset of the directory that follows this one (kept by a rewrite).
    pub next: u64,
    /// The directory holds changes the file does not.
    pub dirty: bool,
    /// Image data was written: the layout tags are fixed.
    pub frozen: bool,
    /// The tags come from a directory of the file (mode 'r+'): tags the
    /// file leaves out take their TIFF 6.0 defaults.
    pub loaded: bool,
}

/// Summary of a complete guard walk whose nonempty ranges are disjoint
/// and inside the file. Every stored strip/tile of these directories is
/// reusable. Overlapping or incomplete files keep the full range guard.
/// Kept on the object, so selecting another directory does not walk again.
#[derive(Clone)]
pub(super) struct Structure {
    directories: Vec<u64>,
    len: u64,
    /// The main-chain link at which an ordinary append can extend this
    /// summary. Zero for a walk of an existing file (rewrites invalidate).
    tail: u64,
}

impl Structure {
    pub(super) fn empty(big: bool) -> Self {
        Self {
            directories: Vec::new(),
            len: if big { 16 } else { 8 },
            tail: if big { 8 } else { 4 },
        }
    }

    pub(super) fn bytes(&self) -> usize {
        self.directories.capacity() * size_of::<u64>()
    }

    /// Appended directories and their freshly stored values/data are past
    /// all old ranges. Grow only within the remaining workspace budget.
    fn append(&mut self, at: u64, next: u64, word: u64, limit: usize) -> bool {
        if self.directories.len() >= MAX_WALKED {
            return false;
        }
        if self.directories.len() == self.directories.capacity() {
            let extra = self.directories.len().max(4);
            if extra.saturating_mul(size_of::<u64>()) > limit
                || self.directories.try_reserve_exact(extra).is_err()
            {
                return false;
            }
        }
        self.directories.push(at);
        self.tail = next;
        self.len = next + word;
        true
    }
}

struct Walk {
    ranges: Vec<(u64, u64)>,
    /// Empty when another reachable directory could not be fully read.
    directories: Vec<u64>,
}

/// Layout of the image the pending tags describe.
pub(super) struct Geometry {
    pub width: usize,
    pub height: usize,
    pub bits: u32,
    pub samples: usize,
    pub format: u32,
    pub compression: u32,
    pub predictor: u32,
    pub separate: bool,
    pub tiled: bool,
    pub chunk_w: usize,
    pub chunk_h: usize,
    pub across: usize,
    pub down: usize,
}

impl Geometry {
    /// Strips or tiles of one plane; `geometry` checked that it fits.
    pub(super) fn per_plane(&self) -> usize {
        self.across * self.down
    }
    /// Strips or tiles of the image; `geometry` checked that it fits.
    pub(super) fn chunks(&self) -> usize {
        self.per_plane() * if self.separate { self.samples } else { 1 }
    }
    /// Strips or tiles of the image, `None` past `usize`.
    fn checked_chunks(&self) -> Option<usize> {
        self.across
            .checked_mul(self.down)?
            .checked_mul(if self.separate { self.samples } else { 1 })
    }
    /// Samples of one pixel inside a strip or tile.
    pub(super) fn chunk_samples(&self) -> usize {
        if self.separate { 1 } else { self.samples }
    }
    /// Bytes of one stored row of a strip or tile.
    pub(super) fn row_bytes(&self) -> usize {
        let n = self.chunk_w * self.chunk_samples();
        if self.bits == 1 {
            n.div_ceil(8)
        } else {
            n * (self.bits as usize / 8)
        }
    }
}

/// Image data handed to a write: column-major samples in native byte order.
pub(super) struct Samples<'a> {
    pub class: &'static str,
    pub h: usize,
    pub w: usize,
    pub c: usize,
    /// Bytes per element.
    pub size: usize,
    pub raw: &'a [u8],
}

const NATIVE_BIG: bool = cfg!(target_endian = "big");

impl Writer {
    pub(super) fn new(big: bool, big_endian: bool, link: u64) -> Self {
        Self {
            big,
            big_endian,
            link,
            ..Self::default()
        }
    }

    /// Bytes a tag takes besides its value.
    pub(super) const FIELD_BYTES: usize = size_of::<Field>() + 16;

    pub(super) fn bytes(&self) -> usize {
        self.tags
            .values()
            .map(|f| f.data.capacity() + Self::FIELD_BYTES)
            .sum::<usize>()
            + (self.offsets.capacity() + self.counts.capacity()) * size_of::<u64>()
            + self.reuse.capacity()
    }

    fn u16s(&self, v: &[u16]) -> Vec<u8> {
        v.iter()
            .flat_map(|x| {
                if self.big_endian {
                    x.to_be_bytes()
                } else {
                    x.to_le_bytes()
                }
            })
            .collect()
    }
    fn u32s(&self, v: &[u32]) -> Vec<u8> {
        v.iter()
            .flat_map(|x| {
                if self.big_endian {
                    x.to_be_bytes()
                } else {
                    x.to_le_bytes()
                }
            })
            .collect()
    }
    fn u64s(&self, v: &[u64]) -> Vec<u8> {
        v.iter()
            .flat_map(|x| {
                if self.big_endian {
                    x.to_be_bytes()
                } else {
                    x.to_le_bytes()
                }
            })
            .collect()
    }

    pub(super) fn shorts(&self, v: &[u16]) -> Field {
        Field {
            typ: 3,
            count: v.len() as u64,
            data: self.u16s(v),
        }
    }
    pub(super) fn longs(&self, v: &[u32]) -> Field {
        Field {
            typ: 4,
            count: v.len() as u64,
            data: self.u32s(v),
        }
    }
    pub(super) fn rationals(&self, v: &[(u32, u32)]) -> Field {
        let flat: Vec<u32> = v.iter().flat_map(|&(n, d)| [n, d]).collect();
        Field {
            typ: 5,
            count: v.len() as u64,
            data: self.u32s(&flat),
        }
    }
    pub(super) fn doubles(&self, v: &[f64]) -> Field {
        let bits: Vec<u64> = v.iter().map(|x| x.to_bits()).collect();
        Field {
            typ: 12,
            count: v.len() as u64,
            data: self.u64s(&bits),
        }
    }

    /// Bytes of one value of a whole-number tag type, `None` for others.
    fn number_size(typ: u16) -> Option<usize> {
        match typ {
            1 => Some(1),
            3 => Some(2),
            4 | 13 => Some(4),
            16 | 18 => Some(8),
            _ => None,
        }
    }

    /// How many values `numbers` would return, without decoding them.
    fn number_count(&self, tag: u16) -> Option<usize> {
        let f = self.tags.get(&tag)?;
        Some(f.data.len() / Self::number_size(f.typ)?)
    }

    /// Whole numbers of a SHORT, LONG or LONG8 tag.
    pub(super) fn numbers(&self, tag: u16) -> Option<Vec<u64>> {
        let f = self.tags.get(&tag)?;
        let be = self.big_endian;
        let size = Self::number_size(f.typ)?;
        Some(
            f.data
                .chunks_exact(size)
                .map(|c| {
                    let mut b = [0u8; 8];
                    if be {
                        b[8 - size..].copy_from_slice(c);
                        u64::from_be_bytes(b)
                    } else {
                        b[..size].copy_from_slice(c);
                        u64::from_le_bytes(b)
                    }
                })
                .collect(),
        )
    }

    fn one(&self, tag: u16) -> Option<u64> {
        self.numbers(tag).and_then(|v| v.first().copied())
    }

    /// The first value of a layout tag, with the TIFF 6.0 default of the
    /// tags a directory read from the file may leave out (FillOrder's
    /// applies to new directories too).
    pub(super) fn layout_value(&self, tag: u16) -> Option<u64> {
        self.one(tag).or(match tag {
            // FillOrder: the bit order the data were packed in.
            266 => Some(1),
            _ if !self.loaded => None,
            258 | 259 | 277 | 284 | 317 | 339 => Some(1),
            278 => Some(u64::from(u32::MAX)),
            _ => None,
        })
    }

    /// The layout the tags describe; names the first required tag that is
    /// missing and the settings the writer does not support.
    pub(super) fn geometry(&self) -> Result<Geometry> {
        let need = |tag: u16, name: &str| -> Result<u64> {
            match self.one(tag) {
                Some(x) => Ok(x),
                // BitsPerSample, SamplesPerPixel and PlanarConfiguration.
                None if self.loaded && matches!(tag, 258 | 277 | 284) => Ok(1),
                None => Err(format!(
                    "the {name} tag is required: set it with setTag(t, '{name}', value) before writing image data"
                )),
            }
        };
        let height = need(257, "ImageLength")? as usize;
        let width = need(256, "ImageWidth")? as usize;
        let photometric = need(262, "Photometric")?;
        let bits = need(258, "BitsPerSample")? as u32;
        let samples = need(277, "SamplesPerPixel")? as usize;
        let planar = need(284, "PlanarConfiguration")?;
        let compression = self.one(259).unwrap_or(1) as u32;
        let format = self.one(339).unwrap_or(1) as u32;
        let predictor = self.one(317).unwrap_or(1) as u32;
        if height == 0 || width == 0 {
            return Err("ImageLength and ImageWidth must be positive".into());
        }
        if self
            .numbers(258)
            .is_some_and(|v| v.iter().any(|&b| b != u64::from(bits)))
        {
            return Err("BitsPerSample must be the same for every sample".into());
        }
        if !matches!(bits, 1 | 8 | 16 | 32 | 64) {
            return Err(format!(
                "BitsPerSample {bits} is not supported for writing; the sizes are 1, 8, 16, 32 and 64"
            ));
        }
        if !matches!(format, 1..=3)
            || (format == 3 && bits < 32)
            || (bits == 1 && format != 1)
            || self
                .numbers(339)
                .is_some_and(|v| v.iter().any(|&f| f != u64::from(format)))
        {
            return Err(format!(
                "SampleFormat {format} with BitsPerSample {bits} is not supported for writing"
            ));
        }
        if !matches!(compression, 1 | 5 | 8 | 32773 | 32946) {
            return Err(format!(
                "Compression {} is not supported for writing; None, LZW, PackBits, Deflate and AdobeDeflate are",
                super::tags::compression_name(compression)
            ));
        }
        if predictor != 1 && (predictor != 2 || bits < 8 || format == 3) {
            return Err(format!(
                "Predictor {predictor} is not supported for writing this image; 1 (none) and 2 (horizontal, integer samples of 8 bits or more) are"
            ));
        }
        if photometric == 6 && self.numbers(530).is_none_or(|v| v != [1, 1]) {
            return Err(
                "writing a YCbCr image needs YCbCrSubSampling [1 1]; subsampled chroma is not supported for writing"
                    .into(),
            );
        }
        // Colour channels the photometric interpretation implies.
        let colour = match photometric {
            0 | 1 | 3 | 4 => 1,
            2 | 6 | 8 => 3,
            5 => 4,
            _ => {
                return Err(format!(
                    "Photometric {photometric} is not supported for writing"
                ));
            }
        };
        let extra = self.tags.get(&338).map_or(0, |f| f.count as usize);
        if samples == 0 || samples > 4096 || (samples != colour + extra && !self.loaded) {
            return Err(format!(
                "SamplesPerPixel is {samples}, but {} has {colour} colour channel{} and ExtraSamples lists {extra}; SamplesPerPixel must be their sum",
                super::tags::constant_label("Photometric", photometric as u32)
                    .unwrap_or_else(|| format!("Photometric {photometric}")),
                if colour == 1 { "" } else { "s" }
            ));
        }
        if !matches!(planar, 1 | 2) {
            return Err("PlanarConfiguration must be Chunky (1) or Separate (2)".into());
        }
        let tile = (self.one(322), self.one(323));
        let (tiled, chunk_w, chunk_h) = match tile {
            (Some(tw), Some(th)) => {
                if self.tags.contains_key(&278) {
                    return Err(
                        "RowsPerStrip and TileWidth/TileLength are both set; an image has strips or tiles, not both"
                            .into(),
                    );
                }
                if tw == 0 || th == 0 || tw % 16 != 0 || th % 16 != 0 {
                    return Err("TileWidth and TileLength must be positive multiples of 16".into());
                }
                (true, tw as usize, th as usize)
            }
            (None, None) => {
                // TIFF 6.0: RowsPerStrip defaults to 2^32-1 (one strip) in a
                // directory read from the file.
                let rows = self.layout_value(278).ok_or(
                    "the RowsPerStrip tag (strips) or the TileWidth and TileLength tags (tiles) are required: set them with setTag before writing image data",
                )?;
                if rows == 0 {
                    return Err("RowsPerStrip must be positive".into());
                }
                (false, width, (rows as usize).min(height))
            }
            (Some(_), None) => {
                return Err(
                    "the TileLength tag is required with TileWidth: set it with setTag before writing image data"
                        .into(),
                );
            }
            (None, Some(_)) => {
                return Err(
                    "the TileWidth tag is required with TileLength: set it with setTag before writing image data"
                        .into(),
                );
            }
        };
        let across = if tiled { width.div_ceil(chunk_w) } else { 1 };
        let down = height.div_ceil(chunk_h);
        let g = Geometry {
            width,
            height,
            bits,
            samples,
            format,
            compression,
            predictor,
            separate: planar == 2 && samples > 1,
            tiled,
            chunk_w,
            chunk_h,
            across,
            down,
        };
        match g.checked_chunks() {
            // Each of the two tables is one tag value, read back only up
            // to file::MAX_VALUE bytes: 8-byte BigTIFF entries halve the count.
            Some(n) if n <= MAX_CHUNKS && n * if self.big { 8 } else { 4 } > MAX_VALUE => {
                return Err(format!(
                    "the image would have {n} strips or tiles; a BigTIFF image holds at most {} (its offset table would pass {MAX_VALUE} bytes)",
                    MAX_VALUE / 8
                ));
            }
            Some(n) if n <= MAX_CHUNKS => {}
            Some(n) => {
                return Err(format!(
                    "the image would have {n} strips or tiles; at most {MAX_CHUNKS} are written"
                ));
            }
            None => {
                return Err(format!(
                    "the image would have more strips or tiles than can be counted; at most {MAX_CHUNKS} are written"
                ));
            }
        }
        // One stored row (row_bytes) must be countable as well.
        if chunk_w
            .checked_mul(g.chunk_samples())
            .and_then(|n| n.checked_mul(8))
            .is_none()
        {
            return Err("a row of a strip or tile of the image is too large to write".into());
        }
        Ok(g)
    }

    /// The MATLAB class image data must have for these tags.
    pub(super) fn class(g: &Geometry) -> &'static str {
        match (g.bits, g.format) {
            (1, _) => "logical",
            (8, 2) => "int8",
            (8, _) => "uint8",
            (16, 2) => "int16",
            (16, _) => "uint16",
            (32, 2) => "int32",
            (32, 3) => "single",
            (32, _) => "uint32",
            (64, 2) => "int64",
            (64, 3) => "double",
            _ => "uint64",
        }
    }

    /// The stored bytes of strip or tile `index` (zero-based) taken from
    /// `data`: the whole image (`whole`), or the pixels of the strip or
    /// tile alone, where missing rows and columns are stored as zeros and
    /// extra ones are left out. `limit`: the bytes the chunk may take.
    pub(super) fn encode(
        &self,
        g: &Geometry,
        index: usize,
        data: &Samples,
        whole: bool,
        limit: usize,
        cancel: &AtomicBool,
    ) -> Result<Vec<u8>> {
        let (plane, k) = (index / g.per_plane(), index % g.per_plane());
        let (top, left) = (k / g.across * g.chunk_h, k % g.across * g.chunk_w);
        // The part of the chunk inside the image.
        let rows = g.chunk_h.min(g.height - top);
        let cols = g.chunk_w.min(g.width - left);
        // Strips hold only the rows of the image; tiles are padded.
        let stored_rows = if g.tiled { g.chunk_h } else { rows };
        let (r0, c0, p0) = if whole {
            (top, left, if g.separate { plane } else { 0 })
        } else {
            (0, 0, 0)
        };
        // A tile given on its own is stored as given, edge padding included.
        let (rows, cols) = if whole {
            (rows, cols)
        } else if g.tiled {
            (g.chunk_h.min(data.h), g.chunk_w.min(data.w))
        } else {
            (rows.min(data.h), cols.min(data.w))
        };
        let np = g.chunk_samples();
        let row_bytes = g.row_bytes();
        // The raw chunk, the compressed one and the compressor's working
        // state are alive together; the output buffer is sized for
        // incompressible data up front.
        let total = stored_rows
            .checked_mul(row_bytes)
            .ok_or("a strip or tile of the image exceeds the workspace memory limit")?;
        let out_cap = compressed_bound(g.compression, total, row_bytes)
            .filter(|&n| {
                total
                    .checked_add(n)
                    .and_then(|all| all.checked_add(codec_state(g.compression)))
                    .is_some_and(|all| all <= limit)
            })
            .ok_or("a strip or tile of the image exceeds the workspace memory limit")?;
        // FillOrder 2: the first pixel goes in the low-order bit of a byte.
        let low_bit_first = g.bits == 1 && self.one(266) == Some(2);
        let mut raw = Vec::new();
        raw.try_reserve_exact(total)
            .map_err(|_| "unable to allocate the strip or tile")?;
        raw.resize(total, 0u8);
        let mut pace = Pace::new(cancel);
        let size = data.size;
        let swap = size > 1 && self.big_endian != NATIVE_BIG;
        for r in 0..rows {
            pace.at(r * row_bytes)?;
            let out = &mut raw[r * row_bytes..(r + 1) * row_bytes];
            for c in 0..cols {
                // Inside a row too: one row of a wide strip may be large.
                if c % 4096 == 0 {
                    pace.at(r * row_bytes + c * np * g.bits as usize / 8)?;
                }
                for p in 0..np {
                    let at = ((p0 + p) * data.w + c0 + c) * data.h + r0 + r;
                    if g.bits == 1 {
                        if data.raw[at] != 0 {
                            let bit = c * np + p;
                            out[bit / 8] |= if low_bit_first {
                                1 << (bit % 8)
                            } else {
                                0x80 >> (bit % 8)
                            };
                        }
                    } else {
                        let o = (c * np + p) * size;
                        out[o..o + size].copy_from_slice(&data.raw[at * size..(at + 1) * size]);
                        if swap {
                            out[o..o + size].reverse();
                        }
                    }
                }
            }
            if g.predictor == 2 {
                difference(out, size, np, self.big_endian);
            }
        }
        if g.compression == 1 {
            return Ok(raw);
        }
        let mut out = Vec::new();
        out.try_reserve_exact(out_cap)
            .map_err(|_| "unable to allocate the strip or tile")?;
        match g.compression {
            32773 => packbits(&raw, row_bytes, out, cancel),
            5 => lzw(&raw, out, cancel),
            _ => deflate(&raw, out, cancel),
        }
    }

    /// Appends the bytes of chunk `index` to the file, or overwrites the
    /// old ones in place when the new data are not longer. `limit`: the
    /// bytes the strip or tile tables may take when they are made.
    pub(super) fn place(
        &mut self,
        path: &Path,
        cache: &mut Option<Structure>,
        g: &Geometry,
        index: usize,
        bytes: &[u8],
        limit: usize,
    ) -> Result<()> {
        let n = g.chunks();
        if self.offsets.is_empty() {
            // Two tables of 8-byte values, plus the copies being read (or
            // the reuse flags and the sort order of `reusable`).
            if n.saturating_mul(32) > limit {
                return Err(
                    "the strip or tile tables of the image exceed the workspace memory limit"
                        .into(),
                );
            }
            // The tables of a directory read from the file, or a new image.
            let (offsets, counts) = if g.tiled { (324, 325) } else { (273, 279) };
            // Lengths first: stored tables of another length are refused
            // before they are decoded.
            match (self.number_count(offsets), self.number_count(counts)) {
                (Some(o), Some(c)) if o == n && c == n => {
                    self.offsets = self.numbers(offsets).unwrap_or_default();
                    self.counts = self.numbers(counts).unwrap_or_default();
                    self.reuse = self.reusable(path, cache, limit.saturating_sub(n * 16))?;
                }
                (None, None) => {
                    self.offsets = vec![0; n];
                    self.counts = vec![0; n];
                    self.reuse = vec![false; n];
                }
                _ => {
                    return Err(
                        "the strip or tile tables of the image directory do not match its layout tags"
                            .into(),
                    );
                }
            }
        }
        let mut file = open(path)?;
        let end = file
            .seek(SeekFrom::End(0))
            .map_err(|x| format!("write error: {x}"))?;
        let old = (self.offsets[index], self.counts[index]);
        let len = bytes.len() as u64;
        // The old slot only when it is clear of the structure of the file
        // and of the other strips or tiles (`reuse`) and still inside it.
        let at = if old.0 != 0
            && len <= old.1
            && self.reuse.get(index) == Some(&true)
            && old.0.checked_add(len).is_some_and(|x| x <= end)
        {
            old.0
        } else {
            // Data start on a word boundary.
            end + (end & 1)
        };
        self.check_offset(at + len)?;
        put(&mut file, at, bytes)?;
        if (at, len) != old {
            self.offsets[index] = at;
            self.counts[index] = len;
            self.dirty = true;
        }
        // A slot appended by this writer is its own.
        if let Some(reuse) = self.reuse.get_mut(index) {
            *reuse = true;
        }
        self.frozen = true;
        Ok(())
    }

    /// Which strips or tiles of the stored tables may be overwritten in
    /// place: those lying inside the file after its header, clear of every
    /// other one and of this directory (the field that points at it, its
    /// entries and next field, its values stored apart). A crafted offset
    /// elsewhere would make a write overwrite the structure of the file or
    /// grow it far past its end; such strips and tiles move to the end of
    /// the file when written. `limit`: the bytes the flags and the sort may
    /// take.
    fn reusable(
        &self,
        path: &Path,
        cache: &mut Option<Structure>,
        limit: usize,
    ) -> Result<Vec<bool>> {
        let n = self.offsets.len();
        // The flags and a sort slot per strip or tile.
        let held = n.saturating_mul(1 + size_of::<usize>());
        if held > limit {
            return Err(TABLES_TOO_BIG.into());
        }
        let mut file = open(path)?;
        let len = file
            .seek(SeekFrom::End(0))
            .map_err(|x| format!("write error: {x}"))?;
        let mut keep = Vec::new();
        keep.try_reserve_exact(n).map_err(|_| TABLES_TOO_BIG)?;
        keep.resize(n, false);
        if let Some(known) = cache.as_ref().filter(|c| c.len == len) {
            // Resolve the selection through its link, as the full guard
            // does. A new selection must belong to the walked graph.
            let word = if self.big { 8 } else { 4 };
            let mut pointer = [0; 8];
            let field = if self.big_endian {
                &mut pointer[8 - word..]
            } else {
                &mut pointer[..word]
            };
            if file.seek(SeekFrom::Start(self.link)).is_ok() && file.read_exact(field).is_ok() {
                let at = if self.big_endian {
                    u64::from_be_bytes(pointer)
                } else {
                    u64::from_le_bytes(pointer)
                };
                if known.directories.binary_search(&at).is_ok() {
                    for ((&from, &count), flag) in
                        self.offsets.iter().zip(&self.counts).zip(&mut keep)
                    {
                        let end = from.saturating_add(count);
                        *flag = count != 0
                            && from >= if self.big { 16 } else { 8 }
                            && end <= len
                            && (end <= self.link || from >= self.link + word as u64);
                    }
                    return Ok(keep);
                }
            }
        }
        *cache = None;
        // A directory that cannot be read back keeps no slot.
        let Some(Walk {
            ranges: fixed,
            directories,
        }) = self.structure(&mut file, len, limit - held)?
        else {
            return Ok(keep);
        };
        let m = fixed.len();
        let range = |k: usize| {
            if k < n {
                let at = self.offsets[k];
                (at, at.saturating_add(self.counts[k]))
            } else {
                fixed[k - n]
            }
        };
        let mut order = Vec::new();
        order.try_reserve_exact(n + m).map_err(|_| TABLES_TOO_BIG)?;
        order.extend((0..n + m).filter(|&k| range(k).0 < range(k).1));
        order.sort_unstable_by_key(|&k| range(k).0);
        let head = if self.big { 16 } else { 8 };
        // The furthest end of the ranges that start before.
        let mut reach = 0;
        let mut cache_reach = 0;
        let mut disjoint = !directories.is_empty();
        for (j, &k) in order.iter().enumerate() {
            let (a, b) = range(k);
            let alone = reach <= a && order.get(j + 1).is_none_or(|&next| range(next).0 >= b);
            reach = reach.max(b);
            if k < n {
                keep[k] = alone && a >= head && b <= len;
            }
            // fixed[0] is this directory's incoming link, already inside
            // the header or another IFD. Count that structure only once
            // when validating the whole graph for future selections.
            if k != n {
                disjoint &= a >= head && b <= len && cache_reach <= a;
                cache_reach = cache_reach.max(b);
            }
        }
        if disjoint {
            *cache = Some(Structure {
                directories,
                len,
                tail: 0,
            });
        }
        Ok(keep)
    }

    /// File ranges no strip or tile of this directory may be rewritten
    /// over: the field that points at it, and of every directory reachable
    /// from the header chain, from the SubIFDs (tag 330) and from `link`,
    /// its entry count, entries and next field and its values stored apart;
    /// of every directory but this one also its strips or tiles. `None`
    /// when this directory cannot be read back, when more than
    /// `MAX_WALKED` directories are reachable, or when the ranges would
    /// take more than `limit` bytes (entries read, values read, each range
    /// with a sort slot): then no slot is reused. Cycle-safe: each
    /// directory is walked once.
    fn structure(&self, file: &mut std::fs::File, len: u64, limit: usize) -> Result<Option<Walk>> {
        let (word, count_size, entry_size) = if self.big { (8, 8, 20) } else { (4, 2, 12) };
        let be = self.big_endian;
        let number = |b: &[u8]| {
            let mut x = [0u8; 8];
            if be {
                x[8 - b.len()..].copy_from_slice(b);
                u64::from_be_bytes(x)
            } else {
                x[..b.len()].copy_from_slice(b);
                u64::from_le_bytes(x)
            }
        };
        let mut read = |at: u64, n: usize| -> Option<Vec<u8>> {
            if at.checked_add(n as u64)? > len {
                return None;
            }
            let mut b = vec![0u8; n];
            file.seek(SeekFrom::Start(at)).ok()?;
            file.read_exact(&mut b).ok()?;
            Some(b)
        };
        let Some(at) = read(self.link, word)
            .map(|b| number(&b))
            .filter(|&at| at != 0)
        else {
            return Ok(None);
        };
        let first = read(word as u64, word).map_or(0, |b| number(&b));
        // Each range with its sort slot in `reusable`.
        let slot = size_of::<(u64, u64)>() + size_of::<usize>();
        let mut budget = limit;
        let mut charge = |n: usize| -> bool {
            match budget.checked_sub(n) {
                Some(rest) => {
                    budget = rest;
                    true
                }
                None => false,
            }
        };
        if !charge(slot) {
            return Ok(None);
        }
        let mut ranges = vec![(self.link, self.link + word as u64)];
        let mut seen = std::collections::HashSet::new();
        let mut todo = vec![first, at];
        let mut complete = true;
        while let Some(ifd) = todo.pop() {
            if ifd == 0 || !seen.insert(ifd) {
                continue;
            }
            // Walk bookkeeping plus one retained directory-cache slot.
            if seen.len() > MAX_WALKED || !charge(3 * size_of::<u64>()) {
                return Ok(None);
            }
            let mine = ifd == at;
            // Another directory that cannot be read is no directory any
            // reader decodes; this one keeps no slot.
            let entries = match read(ifd, count_size).map(|b| number(&b)) {
                Some(n) if n > 0 && n <= 4096 => n as usize,
                _ if mine => return Ok(None),
                _ => {
                    complete = false;
                    continue;
                }
            };
            let table_len = entries * entry_size + word;
            if !charge(table_len + (entries + 1) * slot) {
                return Ok(None);
            }
            let Some(table) = read(ifd + count_size as u64, table_len) else {
                if mine {
                    return Ok(None);
                }
                complete = false;
                continue;
            };
            ranges.push((ifd, ifd + (count_size + table_len) as u64));
            // The strip or tile offsets and byte counts of another directory.
            let mut data: [Vec<u64>; 2] = [Vec::new(), Vec::new()];
            let mut pixel_tags = 0;
            for x in table[..entries * entry_size].chunks_exact(entry_size) {
                let tag = number(&x[0..2]) as u16;
                let typ = number(&x[2..4]) as u16;
                pixel_tags |= match tag {
                    273 => 1,
                    279 => 2,
                    324 => 4,
                    325 => 8,
                    _ => 0,
                };
                if matches!(tag, 273 | 279 | 324 | 325) && !matches!(typ, 3 | 4 | 13 | 16 | 18) {
                    complete = false;
                }
                let (count, value) = if self.big {
                    (number(&x[4..12]), &x[12..20])
                } else {
                    (number(&x[4..8]), &x[8..12])
                };
                // Types without a size are values no reader decodes.
                let Some(size) = value_size(typ) else {
                    continue;
                };
                let bytes = count.saturating_mul(size);
                let apart = bytes > word as u64;
                let from = number(value);
                if apart {
                    ranges.push((from, from.saturating_add(bytes)));
                }
                let into = match tag {
                    330 => None,
                    273 | 324 if !mine => Some(0),
                    279 | 325 if !mine => Some(1),
                    _ => continue,
                };
                // Unsigned integers (and IFD offsets) only.
                if !matches!(typ, 3 | 4 | 13 | 16 | 18) {
                    continue;
                }
                let n = count as usize;
                let size = size as usize;
                if !charge(n.saturating_mul(size + size_of::<u64>() + slot)) {
                    return Ok(None);
                }
                let raw = if apart {
                    match read(from, n * size) {
                        Some(b) => b,
                        None => {
                            complete = false;
                            continue;
                        }
                    }
                } else {
                    value[..n * size].to_vec()
                };
                let list = raw.chunks_exact(size).map(&number);
                match into {
                    Some(k) => data[k] = list.collect(),
                    None => todo.extend(list),
                }
            }
            // Ambiguous/malformed tables keep the original per-selection
            // guard rather than claiming that every directory is reusable.
            if !matches!(pixel_tags, 0 | 3 | 12) || data[0].len() != data[1].len() {
                complete = false;
            }
            for (&from, &n) in data[0].iter().zip(&data[1]) {
                ranges.push((from, from.saturating_add(n)));
            }
            todo.push(number(&table[entries * entry_size..]));
        }
        let mut directories = if complete {
            seen.into_iter().collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        directories.sort_unstable();
        Ok(Some(Walk {
            ranges,
            directories,
        }))
    }

    fn check_offset(&self, end: u64) -> Result<()> {
        if !self.big && end > u64::from(u32::MAX) {
            return Err(
                "the file would grow past 4 GiB, the limit of the TIFF format; open it with mode 'w8' to write a BigTIFF file"
                    .into(),
            );
        }
        Ok(())
    }

    /// Writes the directory at the end of the file and points `link` at
    /// it. Returns the offset of the directory and the file position of its
    /// next-directory field. `limit`: the bytes the copies made meanwhile
    /// may take.
    pub(super) fn directory(
        &mut self,
        path: &Path,
        cache: &mut Option<Structure>,
        limit: usize,
    ) -> Result<(u64, u64)> {
        // A directory read from the file whose image data were not touched
        // keeps its tables as stored; only its other tags changed.
        let kept = self.offsets.is_empty()
            && (self.tags.contains_key(&273) || self.tags.contains_key(&324));
        if self.directory_bytes(kept) > limit {
            return Err(
                "writing the image directory would exceed the workspace memory limit".into(),
            );
        }
        let mut tags = self.tags.clone();
        if !kept {
            self.tables(&mut tags)?;
        }
        // A replacement can remove old protected ranges or change the
        // reachable SubIFDs. Invalidate before any file mutation/error.
        if cache.as_ref().is_some_and(|c| c.tail != self.link) || self.loaded {
            *cache = None;
        }
        let result = self.store(path, &tags);
        match result {
            Ok((at, next)) => {
                let room = limit.saturating_sub(self.directory_bytes(kept));
                if let Some(c) = cache
                    && !c.append(at, next, if self.big { 8 } else { 4 }, room)
                {
                    *cache = None;
                }
            }
            Err(_) => *cache = None,
        }
        result
    }

    /// Bytes `directory` holds at once besides the writer, an upper bound:
    /// the copied tags, the block (values, padding, entries; `store`
    /// reserves it at its exact size), the entries
    /// made before they move into it, and for new tables their two 8-byte
    /// copies, 4-byte copies and two serialized forms (in the tags and in
    /// the block).
    fn directory_bytes(&self, kept: bool) -> usize {
        let data: usize = self.tags.values().map(|f| f.data.len()).sum();
        // The table tags, BitsPerSample, SampleFormat and Compression.
        let count = self.tags.len() + 5;
        let entry = if self.big { 20 } else { 12 };
        let n = if kept {
            0
        } else {
            self.geometry().map_or(0, |g| g.chunks())
        };
        data.saturating_mul(2)
            .saturating_add(n.saturating_mul(64))
            .saturating_add(count.saturating_mul(Self::FIELD_BYTES + 2 * entry + 16))
            .saturating_add(64)
    }

    /// Completes the tags of an image this writer holds the data tables of.
    fn tables(&self, tags: &mut BTreeMap<u16, Field>) -> Result<()> {
        let g = self.geometry()?;
        // One BitsPerSample and SampleFormat value per sample.
        for tag in [258u16, 339] {
            if let Some(v) = self.numbers(tag)
                && v.len() != g.samples
            {
                // The value geometry() checked (a zero-count field reads as the default).
                let value = if tag == 258 { g.bits } else { g.format };
                tags.insert(tag, self.shorts(&vec![value as u16; g.samples]));
            }
        }
        tags.entry(259).or_insert_with(|| self.shorts(&[1]));
        let n = g.chunks();
        let mut offsets = self.offsets.clone();
        let mut counts = self.counts.clone();
        offsets.resize(n, 0);
        counts.resize(n, 0);
        let table = |v: &[u64]| -> Field {
            if self.big {
                Field {
                    typ: 16,
                    count: v.len() as u64,
                    data: self.u64s(v),
                }
            } else {
                self.longs(&v.iter().map(|&x| x as u32).collect::<Vec<_>>())
            }
        };
        let (offset_tag, count_tag) = if g.tiled { (324, 325) } else { (273, 279) };
        for stale in [273u16, 279, 324, 325] {
            tags.remove(&stale);
        }
        tags.insert(offset_tag, table(&offsets));
        tags.insert(count_tag, table(&counts));
        Ok(())
    }

    /// Bytes `store` writes at file offset `end`: padding, the values that
    /// do not fit an entry (each padded), the count, entries and next field.
    fn block_len(&self, end: u64, tags: &BTreeMap<u16, Field>) -> usize {
        let (inline, entry_size, count_size, next_size, align) = if self.big {
            (8, 20, 8, 8, 8)
        } else {
            (4, 12, 2, 4, 2)
        };
        let pad = |at: u64| (align - at % align) % align;
        let mut at = end + pad(end);
        for f in tags.values().filter(|f| f.data.len() > inline) {
            at += f.data.len() as u64;
            at += pad(at);
        }
        (at - end) as usize + count_size + tags.len() * entry_size + next_size
    }

    fn store(&mut self, path: &Path, tags: &BTreeMap<u16, Field>) -> Result<(u64, u64)> {
        let mut file = open(path)?;
        let end = file
            .seek(SeekFrom::End(0))
            .map_err(|x| format!("write error: {x}"))?;
        let (inline, entry_size, count_size, next_size) = if self.big {
            (8, 20, 8, 8)
        } else {
            (4, 12, 2, 4)
        };
        // Values that do not fit an entry go first, each on a word boundary
        // (TIFF 6.0), on an 8-byte boundary in a BigTIFF file.
        let align = if self.big { 8 } else { 2 };
        let pad = |at: u64| (align - at % align) % align;
        let mut at = end + pad(end);
        // Reserved at its exact size: no amortized growth past the charge.
        let size = self.block_len(end, tags);
        let mut block = Vec::new();
        block
            .try_reserve_exact(size)
            .map_err(|_| "unable to allocate the image directory")?;
        block.resize((at - end) as usize, 0u8);
        let mut entries = Vec::with_capacity(tags.len() * entry_size);
        for (&tag, f) in tags {
            entries.extend(self.u16s(&[tag, f.typ]));
            if self.big {
                entries.extend(self.u64s(&[f.count]));
            } else {
                entries.extend(self.u32s(&[f.count as u32]));
            }
            if f.data.len() <= inline {
                let mut field = f.data.clone();
                field.resize(inline, 0);
                entries.extend(field);
            } else {
                if self.big {
                    entries.extend(self.u64s(&[at]));
                } else {
                    entries.extend(self.u32s(&[at as u32]));
                }
                block.extend(&f.data);
                at += f.data.len() as u64;
                let gap = pad(at);
                block.resize(block.len() + gap as usize, 0);
                at += gap;
            }
        }
        let next_at = at + (count_size + entries.len()) as u64;
        self.check_offset(next_at + next_size as u64)?;
        if self.big {
            block.extend(self.u64s(&[tags.len() as u64]));
            block.extend(entries);
            block.extend(self.u64s(&[self.next]));
        } else {
            block.extend(self.u16s(&[tags.len() as u16]));
            block.extend(entries);
            block.extend(self.u32s(&[self.next as u32]));
        }
        put(&mut file, end, &block)?;
        // The link goes last: until then the file still shows its old chain.
        let pointer = if self.big {
            self.u64s(&[at])
        } else {
            self.u32s(&[at as u32])
        };
        put(&mut file, self.link, &pointer)?;
        file.flush().map_err(|x| format!("write error: {x}"))?;
        self.dirty = false;
        Ok((at, next_at))
    }
}

/// Strips or tiles of one written image.
const MAX_CHUNKS: usize = 1 << 22;

/// Directories `Writer::structure` walks at most (main chain and SubIFDs).
const MAX_WALKED: usize = 1 << 16;

const TABLES_TOO_BIG: &str =
    "the strip or tile tables of the image exceed the workspace memory limit";

/// Bytes of one value of a TIFF 6.0 or BigTIFF field type, `None` for others.
fn value_size(typ: u16) -> Option<u64> {
    Some(match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => return None,
    })
}

fn open(path: &Path) -> Result<std::fs::File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|x| format!("unable to open '{}' for writing: {x}", path.display()))
}

fn put(file: &mut std::fs::File, at: u64, bytes: &[u8]) -> Result<()> {
    file.seek(SeekFrom::Start(at))
        .and_then(|_| file.write_all(bytes))
        .map_err(|x| format!("write error: {x}"))
}

/// Creates (or empties) the file and writes a little-endian header with no
/// directory yet. Returns the position of the first-directory field.
pub(super) fn create(path: &Path, big: bool) -> Result<u64> {
    let head: &[u8] = if big {
        &[b'I', b'I', 43, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    } else {
        &[b'I', b'I', 42, 0, 0, 0, 0, 0]
    };
    std::fs::write(path, head)
        .map_err(|x| format!("unable to create '{}': {x}", path.display()))?;
    Ok(if big { 8 } else { 4 })
}

/// Bytes the compressed form of `n` raw bytes (rows of `row_bytes`) may take
/// at most; 0 uncompressed. The compressor's own memory is `codec_state`.
fn compressed_bound(compression: u32, n: usize, row_bytes: usize) -> Option<usize> {
    match compression {
        1 => Some(0),
        // A literal packet of at most 128 bytes per header byte, per row.
        32773 => {
            let rows = n.div_ceil(row_bytes.max(1));
            n.checked_add(rows.checked_mul(row_bytes.max(1).div_ceil(128))?)
        }
        // At most one code of at most 12 bits per input byte, a ClearCode
        // every 3836 codes, the first ClearCode and EndOfInformation.
        5 => {
            let codes = n.checked_add(n / 3836 + 4)?;
            Some(codes.checked_mul(12)?.div_ceil(8))
        }
        // Stored deflate blocks, with room to spare (zlib's compressBound
        // is n + n/4096 + n/16384 + n/2^25 + 13).
        _ => n.checked_add(n / 1024 + 64),
    }
}

/// Working memory the compressor allocates besides its output.
fn codec_state(compression: u32) -> usize {
    match compression {
        1 | 32773 => 0,
        5 => LZW_TABLE_BYTES,
        _ => DEFLATE_STATE_BYTES,
    }
}
/// Memory of the LZW string table (4096 entries of a hash map).
const LZW_TABLE_BYTES: usize = 128 << 10;
/// Memory of a zlib level-6 compressor (window, hash chains, buffers).
const DEFLATE_STATE_BYTES: usize = 384 << 10;

/// Horizontal differencing of one row (TIFF 6.0 section 14).
fn difference(row: &mut [u8], size: usize, stride: usize, big_endian: bool) {
    let n = row.len() / size;
    let get = |row: &[u8], i: usize| -> u64 {
        let mut b = [0u8; 8];
        let s = &row[i * size..(i + 1) * size];
        if big_endian {
            b[8 - size..].copy_from_slice(s);
            u64::from_be_bytes(b)
        } else {
            b[..size].copy_from_slice(s);
            u64::from_le_bytes(b)
        }
    };
    for i in (stride..n).rev() {
        let d = get(row, i).wrapping_sub(get(row, i - stride));
        let s = &mut row[i * size..(i + 1) * size];
        if big_endian {
            s.copy_from_slice(&d.to_be_bytes()[8 - size..]);
        } else {
            s.copy_from_slice(&d.to_le_bytes()[..size]);
        }
    }
}

/// PackBits (TIFF 6.0 section 9); every row is packed on its own.
fn packbits(
    src: &[u8],
    row_bytes: usize,
    mut out: Vec<u8>,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    let mut pace = Pace::new(cancel);
    let mut done = 0;
    for row in src.chunks(row_bytes.max(1)) {
        pace.at(done)?;
        done += row.len();
        let mut i = 0;
        while i < row.len() {
            // Inside a row too: one row of a wide strip may be large.
            pace.at(done - row.len() + i)?;
            // Length of the run of equal bytes at i.
            let mut run = 1;
            while i + run < row.len() && run < 128 && row[i + run] == row[i] {
                run += 1;
            }
            if run >= 2 {
                out.push((257 - run) as u8);
                out.push(row[i]);
                i += run;
                continue;
            }
            // Literal bytes up to the next run of three or more.
            let start = i;
            i += 1;
            while i < row.len() && i - start < 128 {
                if i + 2 < row.len() && row[i] == row[i + 1] && row[i] == row[i + 2] {
                    break;
                }
                i += 1;
            }
            out.push((i - start - 1) as u8);
            out.extend_from_slice(&row[start..i]);
        }
    }
    Ok(out)
}

/// TIFF LZW (TIFF 6.0 section 13): codes from 9 to 12 bits, high bit
/// first, the width growing one code early, ClearCode 256 and
/// EndOfInformation 257.
fn lzw(src: &[u8], out: Vec<u8>, cancel: &AtomicBool) -> Result<Vec<u8>> {
    const CLEAR: u32 = 256;
    const END: u32 = 257;
    struct Bits {
        out: Vec<u8>,
        acc: u64,
        held: u32,
    }
    impl Bits {
        fn code(&mut self, code: u32, width: u32) {
            self.acc = (self.acc << width) | u64::from(code);
            self.held += width;
            while self.held >= 8 {
                self.held -= 8;
                self.out.push((self.acc >> self.held) as u8);
            }
        }
    }
    let mut bits = Bits {
        out,
        acc: 0,
        held: 0,
    };
    let mut table: HashMap<u32, u32> = HashMap::with_capacity(4096);
    let (mut width, mut free) = (9u32, 258u32);
    bits.code(CLEAR, width);
    let mut pace = Pace::new(cancel);
    let mut prefix: Option<u32> = None;
    // After a code is written the table gains one string; the width grows
    // when the next string no longer fits, and a full table is cleared.
    let grow = |bits: &mut Bits, table: &mut HashMap<u32, u32>, width: &mut u32, free: &mut u32| {
        *free += 1;
        if *free == 4094 {
            bits.code(CLEAR, *width);
            table.clear();
            *width = 9;
            *free = 258;
        } else if *free > (1 << *width) - 1 {
            *width += 1;
        }
    };
    for (i, &byte) in src.iter().enumerate() {
        if i % 4096 == 0 {
            pace.at(i)?;
        }
        let Some(p) = prefix else {
            prefix = Some(u32::from(byte));
            continue;
        };
        let key = (p << 8) | u32::from(byte);
        if let Some(&code) = table.get(&key) {
            prefix = Some(code);
        } else {
            bits.code(p, width);
            table.insert(key, free);
            grow(&mut bits, &mut table, &mut width, &mut free);
            prefix = Some(u32::from(byte));
        }
    }
    if let Some(p) = prefix {
        bits.code(p, width);
        grow(&mut bits, &mut table, &mut width, &mut free);
    }
    bits.code(END, width);
    if bits.held > 0 {
        let rest = (bits.acc << (8 - bits.held)) as u8;
        bits.out.push(rest);
    }
    Ok(bits.out)
}

/// A zlib stream (Adobe Deflate).
fn deflate(src: &[u8], out: Vec<u8>, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let mut encoder = flate2::write::ZlibEncoder::new(out, flate2::Compression::default());
    let mut pace = Pace::new(cancel);
    let mut done = 0;
    for part in src.chunks(super::file::POLL_STEP) {
        pace.at(done)?;
        done += part.len();
        encoder
            .write_all(part)
            .map_err(|x| format!("Deflate error: {x}"))?;
    }
    encoder.finish().map_err(|x| format!("Deflate error: {x}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[test]
    fn packbits_packs_runs_and_literals_row_by_row() {
        // TIFF 6.0 section 9: a run of n bytes is (257 - n, byte), n literal
        // bytes are (n - 1, bytes); rows never share a packet.
        assert_eq!(
            packbits(&[7, 7, 7, 7, 1, 2, 3, 3, 3, 9], 10, Vec::new(), &idle()).unwrap(),
            [253, 7, 1, 1, 2, 254, 3, 0, 9]
        );
        assert_eq!(
            packbits(&[5, 5, 5, 5], 2, Vec::new(), &idle()).unwrap(),
            [255, 5, 255, 5]
        );
    }

    #[test]
    fn incompressible_data_fit_the_preallocated_output() {
        // xorshift noise: no runs, no repeated strings worth a code.
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let noise: Vec<u8> = (0..300_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        for (compression, row_bytes) in [(32773, 1000), (32773, 1), (5, 1000), (8, 1000)] {
            for n in [0, 1, 2, 3, 127, 129, 4097, noise.len()] {
                let src = &noise[..n];
                let cap = compressed_bound(compression, n, row_bytes).unwrap();
                // The output bound only: the coder's state is charged apart.
                assert!(
                    compression == 32773 || cap <= n + n / 2 + n / 1000 + 64,
                    "{compression}, {n}: {cap}"
                );
                let mut out = Vec::new();
                out.try_reserve_exact(cap).unwrap();
                let held = out.capacity();
                let out = match compression {
                    32773 => packbits(src, row_bytes, out, &idle()),
                    5 => lzw(src, out, &idle()),
                    _ => deflate(src, out, &idle()),
                }
                .unwrap();
                assert!(
                    out.len() <= cap && out.capacity() == held,
                    "compression {compression}, {n} bytes: {} > {cap}",
                    out.len()
                );
            }
        }
    }

    #[test]
    fn zero_count_sample_fields_take_the_default_instead_of_panicking() {
        // A malformed r+ directory: BitsPerSample and SampleFormat hold no values.
        let mut w = Writer::new(false, false, 0);
        w.loaded = true;
        w.tags.insert(256, w.longs(&[4]));
        w.tags.insert(257, w.longs(&[2]));
        w.tags.insert(262, w.shorts(&[2]));
        w.tags.insert(277, w.shorts(&[3]));
        for tag in [258u16, 339] {
            w.tags.insert(
                tag,
                Field {
                    typ: 3,
                    count: 0,
                    data: Vec::new(),
                },
            );
        }
        let mut tags = w.tags.clone();
        w.tables(&mut tags).unwrap();
        assert_eq!(w.tags.len(), 6);
        assert_eq!(tags[&258].data, w.shorts(&[1, 1, 1]).data);
        assert_eq!(tags[&339].data, w.shorts(&[1, 1, 1]).data);
    }

    #[test]
    fn lzw_writes_the_tiff_6_example() {
        // TIFF 6.0 section 13: 7 7 7 8 8 7 7 6 6 packs to the codes
        // 256 7 258 8 8 258 6 6 257, nine bits each, high bit first.
        let codes = [256u32, 7, 258, 8, 8, 258, 6, 6, 257];
        let (mut acc, mut held, mut want) = (0u32, 0, Vec::new());
        for c in codes {
            acc = (acc << 9) | c;
            held += 9;
            while held >= 8 {
                held -= 8;
                want.push((acc >> held) as u8);
            }
        }
        if held > 0 {
            want.push((acc << (8 - held)) as u8);
        }
        assert_eq!(
            lzw(&[7, 7, 7, 8, 8, 7, 7, 6, 6], Vec::new(), &idle()).unwrap(),
            want
        );
    }

    #[test]
    fn the_directory_block_is_reserved_at_its_exact_size_and_charged() {
        // Review 26b4 item 2: an odd 4 MB value, an out-of-line text and an
        // inline one, after an odd file end (padding before the values).
        let dir = tempfile::tempdir().unwrap();
        for big in [false, true] {
            let path = dir.path().join(format!("block{big}.tif"));
            let link = create(&path, big).unwrap();
            let mut file = open(&path).unwrap();
            put(&mut file, if big { 16 } else { 8 }, &[0]).unwrap();
            drop(file);
            let end = std::fs::metadata(&path).unwrap().len();
            let mut w = Writer::new(big, false, link);
            let text = |s: &str| Field {
                typ: 2,
                count: s.len() as u64,
                data: s.as_bytes().to_vec(),
            };
            w.tags.insert(
                700,
                Field {
                    typ: 1,
                    count: 4_000_001,
                    data: vec![7; 4_000_001],
                },
            );
            w.tags.insert(305, text("x\0"));
            w.tags.insert(270, text("abcdefghijk\0"));
            let tags = w.tags.clone();
            let size = w.block_len(end, &tags);
            w.store(&path, &tags).unwrap();
            let len = std::fs::metadata(&path).unwrap().len();
            assert_eq!(len, end + size as u64, "BigTIFF {big}");
            // The charge covers the copied tags, the block and the entries.
            let data: usize = tags.values().map(|f| f.data.len()).sum();
            let entries = tags.len() * if big { 20 } else { 12 };
            assert!(
                w.directory_bytes(true) >= data + size + entries,
                "BigTIFF {big}: {} < {}",
                w.directory_bytes(true),
                data + size + entries
            );
        }
    }

    #[test]
    fn stored_tables_of_another_length_are_refused_before_decoding() {
        // Review 26b4 item 6: one strip, but 10^6 stored offsets.
        let mut w = Writer::new(false, false, 0);
        w.loaded = true;
        w.tags.insert(256, w.longs(&[2]));
        w.tags.insert(257, w.longs(&[2]));
        w.tags.insert(262, w.shorts(&[1]));
        w.tags.insert(273, w.longs(&vec![0; 1_000_000]));
        w.tags.insert(279, w.longs(&[4]));
        let g = w.geometry().unwrap();
        assert_eq!(g.chunks(), 1);
        assert_eq!(w.number_count(273), Some(1_000_000));
        assert_eq!(w.number_count(279), Some(1));
        assert_eq!(w.number_count(270), None);
        let err = w
            .place(
                Path::new("/nonexistent/x.tif"),
                &mut None,
                &g,
                0,
                &[1, 2, 3, 4],
                64,
            )
            .unwrap_err();
        assert!(err.contains("do not match its layout tags"), "{err}");
        assert!(w.offsets.is_empty() && w.counts.is_empty());
    }

    #[test]
    fn only_slots_clear_of_the_directory_and_each_other_are_reused() {
        // Review 12-07: a classic file of 200 bytes whose header points at a
        // one-entry directory at 8 (ImageDescription, 6 bytes at 26).
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slots.tif");
        let mut b = vec![b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0];
        for x in [
            &270u16.to_le_bytes()[..],
            &2u16.to_le_bytes(),
            &6u32.to_le_bytes(),
        ] {
            b.extend(x);
        }
        b.extend(26u32.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(b"text\0\0");
        b.resize(200, 0);
        std::fs::write(&path, &b).unwrap();
        let slots: [(u64, u64, bool); 15] = [
            (0, 4, false),
            // The header and the field that points at the directory.
            (2, 2, false),
            (4, 4, false),
            // The directory (8..26) and its value stored apart (26..32).
            (8, 4, false),
            (22, 4, false),
            (30, 2, false),
            (32, 8, true),
            // Nested and overlapping strips: the third overlaps only the
            // first, which ends past the second.
            (40, 20, false),
            (41, 2, false),
            (50, 4, false),
            (60, 10, true),
            (70, 0, false),
            // Past the end of the file.
            (195, 10, false),
            (1_000_000_000, 4, false),
            (u64::MAX - 1, 4, false),
        ];
        let mut w = Writer::new(false, false, 4);
        w.offsets = slots.iter().map(|x| x.0).collect();
        w.counts = slots.iter().map(|x| x.1).collect();
        let want: Vec<bool> = slots.iter().map(|x| x.2).collect();
        let mut cache = None;
        assert_eq!(w.reusable(&path, &mut cache, usize::MAX).unwrap(), want);
        assert!(
            cache.is_none(),
            "overlapping ranges must keep the full guard"
        );
        // Not enough room for the flags and the sort.
        let err = w.reusable(&path, &mut cache, 15 * 9 - 1).unwrap_err();
        assert!(err.contains("exceed the workspace memory limit"), "{err}");
        // A directory that cannot be read back keeps no slot.
        let mut w = Writer::new(false, false, 196);
        w.offsets = vec![32];
        w.counts = vec![8];
        assert_eq!(w.reusable(&path, &mut cache, usize::MAX).unwrap(), [false]);
    }

    #[test]
    fn structure_cache_extends_appends_and_drops_rewrites() {
        for big in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("cache.tif");
            let link = create(&path, big).unwrap();
            let mut cache = Some(Structure::empty(big));
            let mut w = Writer::new(big, false, link);
            w.tags.insert(256, w.longs(&[4]));
            w.tags.insert(257, w.longs(&[4]));
            w.tags.insert(258, w.shorts(&[8]));
            w.tags.insert(262, w.shorts(&[1]));
            w.tags.insert(277, w.shorts(&[1]));
            w.tags.insert(278, w.longs(&[4]));
            w.tags.insert(284, w.shorts(&[1]));
            let (first, next) = w.directory(&path, &mut cache, usize::MAX).unwrap();
            assert_eq!(cache.as_ref().unwrap().directories, [first]);
            assert_eq!(
                cache.as_ref().unwrap().len,
                std::fs::metadata(&path).unwrap().len()
            );
            w.link = next;
            let (second, _) = w.directory(&path, &mut cache, usize::MAX).unwrap();
            assert_eq!(cache.as_ref().unwrap().directories, [first, second]);
            // Rewriting the same selection replaces reachable structure.
            w.directory(&path, &mut cache, usize::MAX).unwrap();
            assert!(cache.is_none());
            let mut empty = Structure::empty(big);
            assert!(!empty.append(first, next, if big { 8 } else { 4 }, 0));
            assert_eq!(empty.bytes(), 0);
        }
    }

    #[test]
    fn disjoint_walk_is_cached_and_file_growth_is_rechecked() {
        for big in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("slots.tif");
            let link = create(&path, big).unwrap();
            let mut w = Writer::new(big, false, link);
            w.tags.insert(256, w.longs(&[4]));
            w.tags.insert(257, w.longs(&[4]));
            w.tags.insert(258, w.shorts(&[8]));
            w.tags.insert(262, w.shorts(&[1]));
            w.tags.insert(277, w.shorts(&[1]));
            w.tags.insert(278, w.longs(&[4]));
            w.tags.insert(284, w.shorts(&[1]));
            let g = w.geometry().unwrap();
            w.place(&path, &mut None, &g, 0, &[3; 16], usize::MAX)
                .unwrap();
            let (at, _) = w.directory(&path, &mut None, usize::MAX).unwrap();
            let mut cache = None;
            assert_eq!(w.reusable(&path, &mut cache, usize::MAX).unwrap(), [true]);
            assert_eq!(cache.as_ref().unwrap().directories, [at]);
            // This budget cannot hold a walk but can hold the cached flags.
            assert_eq!(w.reusable(&path, &mut cache, 9).unwrap(), [true]);
            let mut file = open(&path).unwrap();
            file.seek(SeekFrom::End(0)).unwrap();
            file.write_all(&[0, 0]).unwrap();
            // A size change invalidates the proof; with no walk budget the
            // guard conservatively returns false, as it did before caching.
            assert_eq!(w.reusable(&path, &mut cache, 9).unwrap(), [false]);
            assert!(cache.is_none());
        }
    }

    #[test]
    fn one_wide_row_is_cancellable_inside_the_row() {
        // Review 26b4 item 7: a single row of 300000 samples looks at the
        // cancel flag more than once; the second look reads it set.
        use super::super::file::LOOKS;
        let n = 300_000;
        let g = Geometry {
            width: n,
            height: 1,
            bits: 8,
            samples: 1,
            format: 1,
            compression: 1,
            predictor: 1,
            separate: false,
            tiled: false,
            chunk_w: n,
            chunk_h: 1,
            across: 1,
            down: 1,
        };
        let raw = vec![3u8; n];
        let data = Samples {
            class: "uint8",
            h: 1,
            w: n,
            c: 1,
            size: 1,
            raw: &raw,
        };
        let w = Writer::new(false, false, 0);
        LOOKS.with(|looks| looks.set((0, Some(1))));
        assert!(w.encode(&g, 0, &data, true, usize::MAX, &idle()).is_err());
        LOOKS.with(|looks| looks.set((0, Some(1))));
        assert!(packbits(&raw, n, Vec::new(), &idle()).is_err());
        // Not cancelled: both run to the end.
        LOOKS.with(|looks| looks.set((0, None)));
        assert_eq!(
            w.encode(&g, 0, &data, true, usize::MAX, &idle()).unwrap(),
            raw
        );
        assert_eq!(
            packbits(&raw, n, Vec::new(), &idle()).unwrap().len(),
            2 * n.div_ceil(128)
        );
        assert!(LOOKS.with(|looks| looks.get().0) >= 2 * (n / (64 << 10)));
    }
}
