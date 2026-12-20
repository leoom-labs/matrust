//! Bounded TIFF 6.0 / BigTIFF container reader and the strip decompressors.
//!
//! Every read is checked against the file size, a per-value cap and the
//! workspace budget, and polls the cancel flag. Decompressors stop at the
//! number of bytes the strip or tile must hold, so a crafted stream cannot
//! expand past it, and look at the cancel flag every 64 KiB of input and
//! output, so a stream that decodes to nothing cannot hold a read either.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    sync::{Mutex, atomic::AtomicBool},
};

use super::super::Engine;
use crate::Result;

/// Entries per directory.
const MAX_ENTRIES: u64 = 4096;
/// Largest single tag value that is ever materialized.
pub(super) const MAX_VALUE: usize = 16 << 20;
/// Bytes of work (input read plus output written) between two looks at the
/// cancel flag.
pub(super) const POLL_STEP: usize = 64 << 10;
/// Entries of the LZW string table; a decoded string is shorter than this.
const LZW_TABLE: usize = 4096;

pub(super) fn budget(e: &Engine) -> usize {
    super::super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes())
}

#[cfg(test)]
thread_local! {
    /// Looks at a cancel flag made on this thread, and the look (0 = the
    /// first) from which a test wants the flag set.
    pub(super) static LOOKS: std::cell::Cell<(usize, Option<usize>)> =
        const { std::cell::Cell::new((0, None)) };
}

/// Looks at the cancel flag once per `POLL_STEP` bytes of work.
pub(super) struct Pace<'a> {
    cancel: &'a AtomicBool,
    next: usize,
}

impl<'a> Pace<'a> {
    pub(super) fn new(cancel: &'a AtomicBool) -> Self {
        Self { cancel, next: 0 }
    }

    /// `done`: the bytes of work so far; it never decreases.
    #[inline]
    pub(super) fn at(&mut self, done: usize) -> Result<()> {
        if done < self.next {
            return Ok(());
        }
        self.next = done.saturating_add(POLL_STEP);
        #[cfg(test)]
        LOOKS.with(|looks| {
            let (count, trip) = looks.get();
            if trip.is_some_and(|n| count >= n) {
                self.cancel
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            looks.set((count + 1, trip));
        });
        crate::dsp::check_cancel(self.cancel)
    }
}

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub tag: u16,
    pub typ: u16,
    pub count: u64,
    field: [u8; 8],
}

#[derive(Clone, Debug, Default)]
pub(super) struct Ifd {
    pub entries: Vec<Entry>,
    /// Offset of the next directory in the chain; 0 at the end.
    pub next: u64,
}

impl Ifd {
    pub(super) fn get(&self, tag: u32) -> Option<&Entry> {
        self.entries.iter().find(|x| u32::from(x.tag) == tag)
    }
}

/// A decoded tag value.
pub(super) enum Val {
    Text(String),
    /// UNDEFINED payloads.
    Bytes(Vec<u8>),
    Nums(Vec<f64>),
}

/// An open TIFF file. The handle sits behind a mutex because copies of the
/// engine share it.
pub(super) struct Source {
    file: Mutex<File>,
    pub size: u64,
    pub big_endian: bool,
    /// BigTIFF: 64-bit offsets and counts.
    pub big: bool,
    /// Offset of the first directory.
    pub first: u64,
}

/// Bytes of the stored value of an entry; `None` for unknown types and
/// values over the value cap.
pub(super) fn raw_len(x: &Entry) -> Option<usize> {
    type_size(x.typ)
        .and_then(|size| usize::try_from(x.count).ok()?.checked_mul(size))
        .filter(|&n| n <= MAX_VALUE)
}

fn type_size(typ: u16) -> Option<usize> {
    Some(match typ {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => return None,
    })
}

fn u16_at(be: bool, b: &[u8]) -> u16 {
    let b = [b[0], b[1]];
    if be {
        u16::from_be_bytes(b)
    } else {
        u16::from_le_bytes(b)
    }
}

fn u32_at(be: bool, b: &[u8]) -> u32 {
    let b = [b[0], b[1], b[2], b[3]];
    if be {
        u32::from_be_bytes(b)
    } else {
        u32::from_le_bytes(b)
    }
}

fn u64_at(be: bool, b: &[u8]) -> u64 {
    let b = [b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]];
    if be {
        u64::from_be_bytes(b)
    } else {
        u64::from_le_bytes(b)
    }
}

impl Source {
    /// Reads the header; `None` when the file has no TIFF signature.
    pub(super) fn new(mut file: File, size: u64) -> Result<Option<Self>> {
        let mut head = [0u8; 16];
        let mut n = 0;
        while n < head.len() {
            match file.read(&mut head[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(err) => return Err(format!("read error: {err}")),
            }
        }
        let big_endian = match head.get(..2) {
            Some(b"II") => false,
            Some(b"MM") => true,
            _ => return Ok(None),
        };
        if n < 8 {
            return Ok(None);
        }
        let (big, first) = match u16_at(big_endian, &head[2..]) {
            42 => (false, u64::from(u32_at(big_endian, &head[4..]))),
            43 if n == 16
                && u16_at(big_endian, &head[4..]) == 8
                && u16_at(big_endian, &head[6..]) == 0 =>
            {
                (true, u64_at(big_endian, &head[8..]))
            }
            _ => return Ok(None),
        };
        Ok(Some(Self {
            file: Mutex::new(file),
            size,
            big_endian,
            big,
            first,
        }))
    }

    /// `n` bytes at `at`, read in cancellable chunks.
    pub(super) fn bytes(&self, e: &Engine, at: u64, n: usize) -> Result<Vec<u8>> {
        e.check_cancel()?;
        if at.checked_add(n as u64).is_none_or(|end| end > self.size) {
            return Err(
                "truncated file: a directory, tag value, strip or tile lies outside it".into(),
            );
        }
        if n > budget(e) {
            return Err("the data exceed the workspace memory limit".into());
        }
        let mut b = Vec::new();
        b.try_reserve_exact(n)
            .map_err(|_| "unable to allocate a read buffer")?;
        b.resize(n, 0);
        let mut file = self
            .file
            .lock()
            .map_err(|_| "the file handle is unusable after an earlier failure")?;
        file.seek(SeekFrom::Start(at))
            .map_err(|x| format!("read error: {x}"))?;
        for chunk in b.chunks_mut(1 << 20) {
            e.check_cancel()?;
            file.read_exact(chunk)
                .map_err(|x| format!("read error: {x}"))?;
        }
        Ok(b)
    }

    /// The directory at offset `at`.
    pub(super) fn ifd(&self, e: &Engine, at: u64) -> Result<Ifd> {
        let be = self.big_endian;
        let (count_size, entry_size, next_size) = if self.big { (8, 20, 8) } else { (2, 12, 4) };
        let head = self.bytes(e, at, count_size)?;
        let n = if self.big {
            u64_at(be, &head)
        } else {
            u64::from(u16_at(be, &head))
        };
        if n == 0 || n > MAX_ENTRIES {
            return Err(format!("invalid image directory with {n} entries"));
        }
        let n = n as usize;
        let b = self.bytes(e, at + count_size as u64, n * entry_size + next_size)?;
        let entries = b[..n * entry_size]
            .chunks_exact(entry_size)
            .map(|x| {
                let mut field = [0u8; 8];
                if self.big {
                    field.copy_from_slice(&x[12..20]);
                    Entry {
                        tag: u16_at(be, x),
                        typ: u16_at(be, &x[2..]),
                        count: u64_at(be, &x[4..]),
                        field,
                    }
                } else {
                    field[..4].copy_from_slice(&x[8..12]);
                    Entry {
                        tag: u16_at(be, x),
                        typ: u16_at(be, &x[2..]),
                        count: u64::from(u32_at(be, &x[4..])),
                        field,
                    }
                }
            })
            .collect();
        let tail = &b[n * entry_size..];
        Ok(Ifd {
            entries,
            next: if self.big {
                u64_at(be, tail)
            } else {
                u64::from(u32_at(be, tail))
            },
        })
    }

    /// The value of an entry; `None` for unknown types and values over `cap` bytes.
    pub(super) fn value(&self, e: &Engine, x: &Entry, cap: usize) -> Result<Option<Val>> {
        let Some(size) = type_size(x.typ) else {
            return Ok(None);
        };
        let Some(total) = usize::try_from(x.count)
            .ok()
            .and_then(|n| n.checked_mul(size))
            .filter(|&n| n <= cap)
        else {
            return Ok(None);
        };
        let inline = if self.big { 8 } else { 4 };
        let b = if total <= inline {
            x.field[..total].to_vec()
        } else {
            // The stored bytes and what they decode to are alive together:
            // numbers become one f64 each, text may be copied once.
            let decoded = match x.typ {
                7 => 0,
                2 => total,
                _ => (total / size).saturating_mul(8),
            };
            if total.saturating_add(decoded) > budget(e) {
                return Err("the data exceed the workspace memory limit".into());
            }
            self.bytes(e, self.value_offset(x), total)?
        };
        let be = self.big_endian;
        Ok(Some(match x.typ {
            2 => {
                // Trailing NULs end the text; bytes map to code points 0-255.
                let end = b.iter().rposition(|&c| c != 0).map_or(0, |i| i + 1);
                Val::Text(match std::str::from_utf8(&b[..end]) {
                    Ok(s) => s.to_owned(),
                    Err(_) => b[..end].iter().map(|&c| char::from(c)).collect(),
                })
            }
            7 => Val::Bytes(b),
            1 => Val::Nums(b.iter().map(|&c| f64::from(c)).collect()),
            6 => Val::Nums(b.iter().map(|&c| f64::from(c as i8)).collect()),
            3 => Val::Nums(
                b.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| f64::from(u16_at(be, c)))
                    .collect(),
            ),
            8 => Val::Nums(
                b.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| f64::from(u16_at(be, c) as i16))
                    .collect(),
            ),
            4 | 13 => Val::Nums(
                b.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f64::from(u32_at(be, c)))
                    .collect(),
            ),
            9 => Val::Nums(
                b.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f64::from(u32_at(be, c) as i32))
                    .collect(),
            ),
            5 => Val::Nums(
                b.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| f64::from(u32_at(be, c)) / f64::from(u32_at(be, &c[4..])))
                    .collect(),
            ),
            10 => Val::Nums(
                b.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| {
                        f64::from(u32_at(be, c) as i32) / f64::from(u32_at(be, &c[4..]) as i32)
                    })
                    .collect(),
            ),
            11 => Val::Nums(
                b.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f64::from(f32::from_bits(u32_at(be, c))))
                    .collect(),
            ),
            12 => Val::Nums(
                b.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| f64::from_bits(u64_at(be, c)))
                    .collect(),
            ),
            17 => Val::Nums(
                b.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| u64_at(be, c) as i64 as f64)
                    .collect(),
            ),
            // LONG8 and IFD8.
            _ => Val::Nums(
                b.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| u64_at(be, c) as f64)
                    .collect(),
            ),
        }))
    }

    /// Numeric values of a tag (UNDEFINED bytes count as numbers), if present.
    pub(super) fn nums(&self, e: &Engine, ifd: &Ifd, tag: u32) -> Result<Option<Vec<f64>>> {
        let Some(x) = ifd.get(tag) else {
            return Ok(None);
        };
        Ok(match self.value(e, x, MAX_VALUE)? {
            Some(Val::Nums(v)) => Some(v),
            Some(Val::Bytes(b)) => Some(b.iter().map(|&c| f64::from(c)).collect()),
            _ => None,
        })
    }

    /// The stored bytes of an entry's value, in the byte order of the file;
    /// `None` for unknown types and values over the value cap.
    pub(super) fn raw(&self, e: &Engine, x: &Entry) -> Result<Option<Vec<u8>>> {
        let Some(total) = raw_len(x) else {
            return Ok(None);
        };
        let inline = if self.big { 8 } else { 4 };
        Ok(Some(if total <= inline {
            x.field[..total].to_vec()
        } else {
            self.bytes(e, self.value_offset(x), total)?
        }))
    }

    /// File offset of a value that does not fit the entry itself.
    fn value_offset(&self, x: &Entry) -> u64 {
        if self.big {
            u64_at(self.big_endian, &x.field)
        } else {
            u64::from(u32_at(self.big_endian, &x.field))
        }
    }

    /// The first `n` values of an offset or byte-count tag, exact. `None`
    /// when the tag is absent, of another type or over the value cap; a tag
    /// that lists fewer values gives them all. Only the values asked for are
    /// read, so a directory that lists more costs nothing. `held`: bytes the
    /// caller keeps outside the workspace meanwhile.
    pub(super) fn offsets(
        &self,
        e: &Engine,
        ifd: &Ifd,
        tag: u32,
        n: usize,
        held: usize,
    ) -> Result<Option<Vec<u64>>> {
        let Some(x) = ifd.get(tag) else {
            return Ok(None);
        };
        let size = match x.typ {
            3 => 2,
            4 | 13 => 4,
            16 | 18 => 8,
            _ => return Ok(None),
        };
        let Some(count) = usize::try_from(x.count)
            .ok()
            .filter(|&count| count.checked_mul(size).is_some_and(|b| b <= MAX_VALUE))
        else {
            return Ok(None);
        };
        let n = n.min(count);
        // The stored bytes and the 8-byte values are alive together.
        if n.saturating_mul(size + 8).saturating_add(held) > budget(e) {
            return Err("the data exceed the workspace memory limit".into());
        }
        let inline = if self.big { 8 } else { 4 };
        let b = if count * size <= inline {
            x.field[..n * size].to_vec()
        } else {
            self.bytes(e, self.value_offset(x), n * size)?
        };
        let be = self.big_endian;
        let mut v = Vec::new();
        v.try_reserve_exact(n)
            .map_err(|_| "unable to allocate the strip or tile table")?;
        v.extend(b.chunks_exact(size).map(|c| match size {
            2 => u64::from(u16_at(be, c)),
            4 => u64::from(u32_at(be, c)),
            _ => u64_at(be, c),
        }));
        Ok(Some(v))
    }
}

/// PackBits (TIFF 6.0 section 9), stopping at `expected` bytes.
fn packbits(src: &[u8], expected: usize, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(expected)
        .map_err(|_| "unable to allocate a decoding buffer")?;
    let mut pace = Pace::new(cancel);
    let mut i = 0;
    while i < src.len() && out.len() < expected {
        // No-op bytes use input only, runs mostly output: both count.
        pace.at(i + out.len())?;
        let n = src[i] as i8;
        i += 1;
        // Runs are cut at `expected`, so the buffer never grows past it.
        let room = expected - out.len();
        if n >= 0 {
            let k = (n as usize + 1).min(src.len() - i);
            out.extend_from_slice(&src[i..i + k.min(room)]);
            i += k;
        } else if n != -128 {
            let Some(&value) = src.get(i) else { break };
            i += 1;
            let k = (1 - isize::from(n)) as usize;
            out.resize(out.len() + k.min(room), value);
        }
    }
    Ok(out)
}

/// TIFF LZW (TIFF 6.0 section 13): codes of 9 to 12 bits packed most
/// significant bit first, ClearCode 256, EndOfInformation 257, and the code
/// width growing one code early (at 511, 1023 and 2047 table entries).
fn lzw(src: &[u8], expected: usize, cancel: &AtomicBool) -> Result<Vec<u8>> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    const SIZE: usize = LZW_TABLE;
    let corrupt = || String::from("corrupt LZW data in a strip or tile");
    let mut prefix = vec![0u16; SIZE];
    let mut suffix = vec![0u8; SIZE];
    let mut length = vec![1u32; SIZE];
    for (i, s) in suffix.iter_mut().enumerate().take(256) {
        *s = i as u8;
    }
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(expected.saturating_add(SIZE))
        .map_err(|_| "unable to allocate a decoding buffer")?;
    let (mut next, mut width) = (258usize, 9u32);
    let (mut acc, mut bits) = (0u32, 0u32);
    let mut previous: Option<usize> = None;
    let mut pos = 0;
    let mut pace = Pace::new(cancel);
    // Appends the string of `code`; returns its first byte.
    let emit = |out: &mut Vec<u8>, prefix: &[u16], suffix: &[u8], length: &[u32], code: usize| {
        let n = length[code] as usize;
        let start = out.len();
        out.resize(start + n, 0);
        let mut c = code;
        for slot in out[start..].iter_mut().rev() {
            *slot = suffix[c];
            c = usize::from(prefix[c]);
        }
        out[start]
    };
    while out.len() < expected {
        // ClearCodes use input only, strings mostly output: both count.
        pace.at(pos + out.len())?;
        while bits < width {
            let Some(&byte) = src.get(pos) else {
                // Streams without an EndOfInformation code end here.
                return Ok(out);
            };
            pos += 1;
            acc = (acc << 8) | u32::from(byte);
            bits += 8;
        }
        bits -= width;
        let code = ((acc >> bits) & ((1 << width) - 1)) as usize;
        if code == END {
            break;
        }
        if code == CLEAR {
            (next, width, previous) = (258, 9, None);
            continue;
        }
        match previous {
            None => {
                if code >= 256 {
                    return Err(corrupt());
                }
                out.push(code as u8);
            }
            Some(p) => {
                let first = if code < next {
                    emit(&mut out, &prefix, &suffix, &length, code)
                } else if code == next {
                    let first = emit(&mut out, &prefix, &suffix, &length, p);
                    out.push(first);
                    first
                } else {
                    return Err(corrupt());
                };
                if next < SIZE {
                    prefix[next] = p as u16;
                    suffix[next] = first;
                    length[next] = length[p] + 1;
                    next += 1;
                    if next + 1 >= (1 << width) && width < 12 {
                        width += 1;
                    }
                }
            }
        }
        previous = Some(code);
    }
    out.truncate(expected);
    Ok(out)
}

/// zlib-wrapped Deflate, fed and drained in pieces of `POLL_STEP` bytes so
/// that neither a long run of empty blocks nor a highly compressed strip
/// keeps the decoder away from the cancel flag.
fn inflate(src: &[u8], expected: usize, cancel: &AtomicBool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(expected)
        .map_err(|_| "unable to allocate a decoding buffer")?;
    let mut z = flate2::Decompress::new(true);
    let mut pace = Pace::new(cancel);
    loop {
        let (read, written) = (z.total_in() as usize, z.total_out() as usize);
        if written >= expected {
            break;
        }
        pace.at(read + written)?;
        let input = &src[read..src.len().min(read + POLL_STEP)];
        // The next piece of the buffer reserved above, zeroed as it is reached.
        out.resize(expected.min(written + POLL_STEP), 0);
        let status = z
            .decompress(input, &mut out[written..], flate2::FlushDecompress::None)
            .map_err(|_| "corrupt Deflate data in a strip or tile: corrupt deflate stream")?;
        // The end of the stream, or of a truncated one: nothing moves any more.
        if matches!(status, flate2::Status::StreamEnd)
            || (z.total_in() as usize == read && z.total_out() as usize == written)
        {
            break;
        }
    }
    out.truncate(z.total_out() as usize);
    Ok(out)
}

/// Most bytes `decompress` holds for a strip or tile of `expected` bytes,
/// the stored bytes not counted: the LZW decoder keeps room for one table
/// string past the end.
pub(super) fn decoded_bytes(compression: u32, expected: usize) -> usize {
    if compression == 5 {
        expected.saturating_add(LZW_TABLE)
    } else {
        expected
    }
}

/// The `expected` bytes of a strip or tile stored with `compression`
/// (1 none, 5 LZW, 8 and 32946 Deflate, 32773 PackBits). `cancel` stops the
/// decoder within `POLL_STEP` bytes of input or output.
pub(super) fn decompress(
    compression: u32,
    src: &[u8],
    expected: usize,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    let out = match compression {
        5 => lzw(src, expected, cancel)?,
        8 | 32946 => inflate(src, expected, cancel)?,
        32773 => packbits(src, expected, cancel)?,
        _ => {
            return Err(format!(
                "compression {} is not supported; None, LZW, AdobeDeflate, Deflate and PackBits are",
                super::tags::compression_name(compression)
            ));
        }
    };
    if out.len() < expected {
        return Err(format!(
            "a strip or tile decodes to {} bytes where {expected} are needed",
            out.len()
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    /// A flag nobody sets.
    fn idle() -> AtomicBool {
        AtomicBool::new(false)
    }

    /// Restarts this thread's count of looks at a cancel flag; `trip` is the
    /// look (0 = the first) from which the flag reads true.
    fn watch(trip: Option<usize>) {
        LOOKS.with(|looks| looks.set((0, trip)));
    }

    fn looks() -> usize {
        LOOKS.with(|looks| looks.get().0)
    }

    /// Codes of 9 bits packed most significant bit first.
    fn pack9(codes: impl Iterator<Item = u32>) -> Vec<u8> {
        let (mut bits, mut n) = (0u64, 0);
        let mut src = Vec::new();
        for c in codes {
            bits = (bits << 9) | u64::from(c);
            n += 9;
            while n >= 8 {
                n -= 8;
                src.push((bits >> n) as u8);
            }
        }
        if n > 0 {
            src.push((bits << (8 - n)) as u8);
        }
        src
    }

    #[test]
    fn packbits_literal_and_replicate_runs() {
        // TIFF 6.0 section 9 example.
        let src = [
            0xFE, 0xAA, 0x02, 0x80, 0x00, 0x2A, 0xFD, 0xAA, 0x03, 0x80, 0x00, 0x2A, 0x22, 0xF7,
            0xAA,
        ];
        let expected = [
            0xAA, 0xAA, 0xAA, 0x80, 0x00, 0x2A, 0xAA, 0xAA, 0xAA, 0xAA, 0x80, 0x00, 0x2A, 0x22,
            0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA,
        ];
        let flag = idle();
        assert_eq!(packbits(&src, expected.len(), &flag).unwrap(), expected);
        assert_eq!(packbits(&src, 5, &flag).unwrap(), expected[..5]);
        // A run that passes the end is cut there: the buffer keeps its size.
        for n in 0..expected.len() {
            let out = packbits(&src, n, &flag).unwrap();
            assert_eq!(out, expected[..n]);
            assert_eq!(out.capacity(), n);
        }
        // A truncated run yields what is there.
        assert_eq!(packbits(&[0x02, 1, 2], 3, &flag).unwrap(), [1, 2]);
    }

    #[test]
    fn lzw_spec_example_and_repeated_string() {
        // TIFF 6.0 section 13: 7 7 7 8 8 7 7 6 6 -> codes 256 7 258 8 8 258 6 6 257.
        let src = pack9([256u32, 7, 258, 8, 8, 258, 6, 6, 257].into_iter());
        let flag = idle();
        assert_eq!(lzw(&src, 9, &flag).unwrap(), [7, 7, 7, 8, 8, 7, 7, 6, 6]);
        assert_eq!(lzw(&src, 4, &flag).unwrap(), [7, 7, 7, 8]);
        // A code beyond the table is corrupt.
        assert!(lzw(&[0x80, 0x00, 0xFF, 0xFF], 8, &flag).is_err());
    }

    #[test]
    fn inflate_reads_whole_cut_and_corrupt_streams() {
        // Reference: the zlib stream flate2 (zlib-rs) writes for these bytes.
        use std::io::Write;
        let data: Vec<u8> = (0..200_000u32)
            .map(|i| (i.wrapping_mul(i) >> 7) as u8)
            .collect();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&data).unwrap();
        let packed = z.finish().unwrap();
        let flag = idle();
        assert_eq!(inflate(&packed, data.len(), &flag).unwrap(), data);
        // More is never produced than the strip holds.
        assert_eq!(inflate(&packed, 70_000, &flag).unwrap(), data[..70_000]);
        // A stream that stops early gives what it holds; `decompress` names the shortfall.
        let cut = inflate(&packed[..packed.len() / 2], data.len(), &flag).unwrap();
        assert!(!cut.is_empty() && cut.len() < data.len());
        assert_eq!(cut, data[..cut.len()]);
        let err = decompress(8, &packed[..packed.len() / 2], data.len(), &flag).unwrap_err();
        assert!(
            err.starts_with("a strip or tile decodes to ") && err.ends_with(" are needed"),
            "{err}"
        );
        assert_eq!(
            inflate(&[0x78, 0x9C, 0xFF, 0xFF, 0xFF, 0xFF], 16, &flag).unwrap_err(),
            "corrupt Deflate data in a strip or tile: corrupt deflate stream"
        );
    }

    /// Streams of `MIB` bytes that decode to nothing, and streams that decode
    /// to `MIB` zero bytes: (name, compression, stored bytes, bytes asked for).
    fn long_streams() -> Vec<(&'static str, u32, Vec<u8>, usize)> {
        use std::io::Write;
        const MIB: usize = 1 << 20;
        // Deflate: non-final stored blocks of length 0 after the zlib header.
        let mut empty_blocks = vec![0x78, 0x01];
        while empty_blocks.len() < MIB {
            empty_blocks.extend([0x00, 0x00, 0x00, 0xFF, 0xFF]);
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(&vec![0u8; MIB]).unwrap();
        vec![
            // PackBits: -128 is the no-op code.
            ("PackBits no-ops", 32773, vec![0x80; MIB], 1),
            // PackBits: runs of 128 zero bytes.
            ("PackBits runs", 32773, [0x81, 0x00].repeat(MIB / 128), MIB),
            ("LZW ClearCodes", 5, pack9((0..MIB * 8 / 9).map(|_| 256)), 1),
            ("Deflate empty blocks", 8, empty_blocks, 1),
            ("Deflate zeros", 8, z.finish().unwrap(), MIB),
        ]
    }

    #[test]
    fn decoders_look_at_the_cancel_flag_every_64_kib() {
        for (what, compression, src, expected) in long_streams() {
            let work = src.len().max(expected);
            // Uncancelled: at least one look per POLL_STEP of the larger side,
            // at most one per POLL_STEP of both sides together.
            watch(None);
            let flag = idle();
            let out = match compression {
                5 => lzw(&src, expected, &flag),
                8 => inflate(&src, expected, &flag),
                _ => packbits(&src, expected, &flag),
            }
            .unwrap_or_else(|err| panic!("{what}: {err}"));
            let seen = looks();
            assert!(seen >= work / POLL_STEP, "{what}: {seen} looks");
            assert!(
                seen <= (src.len() + expected) / POLL_STEP + 1,
                "{what}: {seen} looks"
            );
            if expected > 1 {
                assert!(
                    out.len() == expected && out.iter().all(|&b| b == 0),
                    "{what}"
                );
            } else {
                // Nothing decodes: the caller reports the shortfall.
                assert!(out.is_empty(), "{what}");
                assert_eq!(
                    decompress(compression, &src, expected, &flag).unwrap_err(),
                    "a strip or tile decodes to 0 bytes where 1 are needed",
                    "{what}"
                );
            }
            // The flag set before the call: stopped at the first look.
            watch(None);
            let set = AtomicBool::new(true);
            assert_eq!(
                decompress(compression, &src, expected, &set).unwrap_err(),
                "Calculation cancelled",
                "{what}"
            );
            assert_eq!(looks(), 1, "{what}");
            // The flag set while the decoder runs (from its fourth look on):
            // the decoder stops there, well before the end of the stream.
            watch(Some(3));
            let flag = idle();
            assert_eq!(
                decompress(compression, &src, expected, &flag).unwrap_err(),
                "Calculation cancelled",
                "{what}"
            );
            assert_eq!(looks(), 4, "{what}");
            assert!(flag.load(Ordering::Relaxed), "{what}");
            watch(None);
        }
    }
}
