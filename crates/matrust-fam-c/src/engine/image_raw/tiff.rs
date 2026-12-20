//! Bounded TIFF 6.0 directory reader for DNG, plus RAW container sniffing.
//!
//! The `tiff` crate cannot be used to walk a DNG: `Decoder::new` decodes the
//! first IFD as an image and rejects PhotometricInterpretation 32803 (CFA),
//! and it is an optional (`plot-export`) dependency. Every read here is
//! bounded by the file size, a per-value cap and the workspace budget.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

use super::super::Engine;
use crate::Result;

/// Classic TIFF offsets are 32-bit.
pub(super) const MAX_FILE: u64 = u32::MAX as u64;
/// Directories visited per file (chain plus SubIFDs).
const MAX_IFDS: usize = 64;
/// Entries per directory.
const MAX_ENTRIES: usize = 4096;
/// Largest single tag value that is ever materialized.
pub(super) const MAX_VALUE: usize = 16 << 20;
/// All metadata bytes read for one call.
const MAX_METADATA: usize = 64 << 20;

pub(super) fn budget(e: &Engine) -> usize {
    super::super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes())
}

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub tag: u16,
    pub typ: u16,
    pub count: u32,
    field: [u8; 4],
}

#[derive(Clone, Debug, Default)]
pub(super) struct Ifd {
    pub entries: Vec<Entry>,
    pub next: u32,
}

impl Ifd {
    pub(super) fn get(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|x| x.tag == tag)
    }
}

/// A decoded tag value.
pub(super) enum Val {
    Text(String),
    /// UNDEFINED payloads.
    Bytes(Vec<u8>),
    Nums(Vec<f64>),
}

pub(super) struct Tiff {
    file: File,
    pub size: u64,
    big_endian: bool,
    metadata: usize,
}

fn type_size(typ: u16) -> Option<usize> {
    Some(match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 => 8,
        _ => return None,
    })
}

impl Tiff {
    /// `head` is the first bytes of the file (at least 8 for a TIFF).
    pub(super) fn new(file: File, size: u64, head: &[u8]) -> Option<(Self, u32)> {
        let big_endian = match head.get(..4)? {
            b"II*\0" => false,
            b"MM\0*" => true,
            _ => return None,
        };
        let t = Self {
            file,
            size,
            big_endian,
            metadata: 0,
        };
        let first = t.u32(head.get(4..8)?);
        Some((t, first))
    }

    pub(super) fn big_endian(&self) -> bool {
        self.big_endian
    }

    pub(super) fn u16(&self, b: &[u8]) -> u16 {
        let b = [b[0], b[1]];
        if self.big_endian {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        }
    }

    pub(super) fn u32(&self, b: &[u8]) -> u32 {
        let b = [b[0], b[1], b[2], b[3]];
        if self.big_endian {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        }
    }

    /// `n` bytes at `at`, read in cancellable chunks.
    pub(super) fn bytes(&mut self, e: &Engine, at: u64, n: usize) -> Result<Vec<u8>> {
        e.check_cancel()?;
        if at.checked_add(n as u64).is_none_or(|end| end > self.size) {
            return Err(
                "truncated file: a directory, tag value or image strip lies outside it".into(),
            );
        }
        if n > budget(e) {
            return Err("the data exceed the workspace memory limit".into());
        }
        let mut b = Vec::new();
        b.try_reserve_exact(n)
            .map_err(|_| "unable to allocate a read buffer")?;
        b.resize(n, 0);
        self.file
            .seek(SeekFrom::Start(at))
            .map_err(|x| format!("read error: {x}"))?;
        for chunk in b.chunks_mut(1 << 20) {
            e.check_cancel()?;
            self.file
                .read_exact(chunk)
                .map_err(|x| format!("read error: {x}"))?;
        }
        Ok(b)
    }

    fn metadata(&mut self, e: &Engine, at: u64, n: usize) -> Result<Vec<u8>> {
        self.metadata = self.metadata.saturating_add(n);
        if self.metadata > MAX_METADATA {
            return Err("the metadata exceed 64 MiB".into());
        }
        self.bytes(e, at, n)
    }

    pub(super) fn ifd(&mut self, e: &Engine, at: u32) -> Result<Ifd> {
        let head = self.metadata(e, u64::from(at), 2)?;
        let n = usize::from(self.u16(&head));
        if n == 0 || n > MAX_ENTRIES {
            return Err(format!("invalid directory with {n} entries"));
        }
        let b = self.metadata(e, u64::from(at) + 2, n * 12 + 4)?;
        let entries = b[..n * 12]
            .as_chunks::<12>()
            .0
            .iter()
            .map(|x| Entry {
                tag: self.u16(x),
                typ: self.u16(&x[2..]),
                count: self.u32(&x[4..]),
                field: [x[8], x[9], x[10], x[11]],
            })
            .collect();
        Ok(Ifd {
            entries,
            next: self.u32(&b[n * 12..]),
        })
    }

    /// The directory chain from `first`, each followed by its SubIFDs (tag 330),
    /// in file order of reference. Cycles and runaway chains are cut off.
    pub(super) fn directories(&mut self, e: &Engine, first: u32) -> Result<Vec<Ifd>> {
        let mut seen = Vec::new();
        let mut out = Vec::new();
        let mut queue = vec![(first, 0usize)];
        while let Some((at, depth)) = queue.pop() {
            if at == 0 || seen.contains(&at) {
                continue;
            }
            if out.len() == MAX_IFDS {
                return Err(format!("more than {MAX_IFDS} image directories"));
            }
            seen.push(at);
            let ifd = self.ifd(e, at)?;
            // Popped last-in first-out: push the chain first, then the SubIFDs reversed.
            if depth == 0 {
                queue.push((ifd.next, 0));
            }
            if depth < 2
                && let Some(sub) = ifd.get(330)
                && matches!(sub.typ, 4 | 13)
                && sub.count <= 16
                && let Some(Val::Nums(v)) = self.value(e, sub, MAX_VALUE)?
            {
                for &x in v.iter().rev() {
                    queue.push((x as u32, depth + 1));
                }
            }
            out.push(ifd);
        }
        Ok(out)
    }

    /// The value of an entry; `None` for unknown types and values over `cap` bytes.
    pub(super) fn value(&mut self, e: &Engine, x: &Entry, cap: usize) -> Result<Option<Val>> {
        let Some(size) = type_size(x.typ) else {
            return Ok(None);
        };
        let Some(total) = (x.count as usize).checked_mul(size).filter(|&n| n <= cap) else {
            return Ok(None);
        };
        let b = if total <= 4 {
            x.field[..total].to_vec()
        } else {
            self.metadata(e, u64::from(self.u32(&x.field)), total)?
        };
        let be = self.big_endian;
        let u16_at = |c: &[u8]| {
            let c = [c[0], c[1]];
            if be {
                u16::from_be_bytes(c)
            } else {
                u16::from_le_bytes(c)
            }
        };
        let u32_at = |c: &[u8]| {
            let c = [c[0], c[1], c[2], c[3]];
            if be {
                u32::from_be_bytes(c)
            } else {
                u32::from_le_bytes(c)
            }
        };
        let u64_at = |c: &[u8]| {
            let c = [c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]];
            if be {
                u64::from_be_bytes(c)
            } else {
                u64::from_le_bytes(c)
            }
        };
        Ok(Some(match x.typ {
            2 => {
                let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
                Val::Text(String::from_utf8_lossy(&b[..end]).trim_end().to_owned())
            }
            7 => Val::Bytes(b),
            1 => Val::Nums(b.iter().map(|&c| f64::from(c)).collect()),
            6 => Val::Nums(b.iter().map(|&c| f64::from(c as i8)).collect()),
            3 => Val::Nums(
                b.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| f64::from(u16_at(c)))
                    .collect(),
            ),
            8 => Val::Nums(
                b.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| f64::from(u16_at(c) as i16))
                    .collect(),
            ),
            4 | 13 => Val::Nums(
                b.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f64::from(u32_at(c)))
                    .collect(),
            ),
            9 => Val::Nums(
                b.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f64::from(u32_at(c) as i32))
                    .collect(),
            ),
            5 => Val::Nums(
                b.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| f64::from(u32_at(c)) / f64::from(u32_at(&c[4..])))
                    .collect(),
            ),
            10 => Val::Nums(
                b.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| f64::from(u32_at(c) as i32) / f64::from(u32_at(&c[4..]) as i32))
                    .collect(),
            ),
            11 => Val::Nums(
                b.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f64::from(f32::from_bits(u32_at(c))))
                    .collect(),
            ),
            _ => Val::Nums(
                b.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| f64::from_bits(u64_at(c)))
                    .collect(),
            ),
        }))
    }

    /// Numeric values of a tag (UNDEFINED bytes count as numbers), if present.
    pub(super) fn nums(&mut self, e: &Engine, ifd: &Ifd, tag: u16) -> Result<Option<Vec<f64>>> {
        let Some(x) = ifd.get(tag) else {
            return Ok(None);
        };
        Ok(match self.value(e, x, MAX_VALUE)? {
            Some(Val::Nums(v)) => Some(v),
            Some(Val::Bytes(b)) => Some(b.iter().map(|&c| f64::from(c)).collect()),
            _ => None,
        })
    }

    pub(super) fn text(&mut self, e: &Engine, ifd: &Ifd, tag: u16) -> Result<Option<String>> {
        let Some(x) = ifd.get(tag) else {
            return Ok(None);
        };
        Ok(match self.value(e, x, MAX_VALUE)? {
            Some(Val::Text(s)) => Some(s),
            _ => None,
        })
    }

    /// Raw bytes of a BYTE/UNDEFINED/ASCII tag.
    pub(super) fn blob(&mut self, e: &Engine, ifd: &Ifd, tag: u16) -> Result<Option<Vec<u8>>> {
        let Some(x) = ifd.get(tag) else {
            return Ok(None);
        };
        if !matches!(x.typ, 1 | 2 | 7) || x.count as usize > MAX_VALUE {
            return Ok(None);
        }
        let n = x.count as usize;
        Ok(Some(if n <= 4 {
            x.field[..n].to_vec()
        } else {
            self.metadata(e, u64::from(self.u32(&x.field)), n)?
        }))
    }
}

/// The camera RAW format of a file that is not a DNG, from its signature or
/// (for TIFF-based formats and unknown signatures) its extension.
pub(super) fn foreign_format(head: &[u8], extension: &str) -> Option<&'static str> {
    let starts = |magic: &[u8]| head.starts_with(magic);
    if head.len() >= 11 && (starts(b"II*\0") || starts(b"MM\0*")) && &head[8..10] == b"CR" {
        return Some("Canon CR2");
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" && &head[8..12] == b"crx " {
        return Some("Canon CR3");
    }
    if starts(b"FUJIFILMCCD-RAW") {
        return Some("Fujifilm RAF");
    }
    if starts(b"IIRO") || starts(b"IIRS") || starts(b"MMOR") {
        return Some("Olympus ORF");
    }
    if starts(b"IIU\0") {
        return Some("Panasonic RW2");
    }
    if starts(b"FOVb") {
        return Some("Sigma X3F");
    }
    if starts(b"\0MRM") {
        return Some("Minolta MRW");
    }
    if head.len() >= 14 && starts(b"II\x1a\0\0\0") && &head[6..14] == b"HEAPCCDR" {
        return Some("Canon CRW");
    }
    Some(match extension {
        "cr2" => "Canon CR2",
        "cr3" => "Canon CR3",
        "crw" => "Canon CRW",
        "nef" => "Nikon NEF",
        "nrw" => "Nikon NRW",
        "arw" => "Sony ARW",
        "srf" => "Sony SRF",
        "sr2" => "Sony SR2",
        "raf" => "Fujifilm RAF",
        "orf" => "Olympus ORF",
        "rw2" => "Panasonic RW2",
        "pef" => "Pentax PEF",
        "srw" => "Samsung SRW",
        "x3f" => "Sigma X3F",
        "3fr" => "Hasselblad 3FR",
        "iiq" => "Phase One IIQ",
        "erf" => "Epson ERF",
        "kdc" => "Kodak KDC",
        "dcr" => "Kodak DCR",
        "mrw" => "Minolta MRW",
        "mef" => "Mamiya MEF",
        "mos" => "Leaf MOS",
        "rwl" => "Leica RWL",
        _ => return None,
    })
}
