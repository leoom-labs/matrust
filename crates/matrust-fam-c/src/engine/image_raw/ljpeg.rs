//! Lossless JPEG (ITU-T T.81 Annex H, SOF3, Huffman coding) decoder for DNG
//! tiles and strips. Written from the standard: predictors 1-7, 2-16 bit
//! precision, interleaved components, point transform and restart intervals.
use std::sync::atomic::AtomicBool;

use crate::Result;

struct Table {
    /// Codes of at most 8 bits: (length, symbol) by the next 8 bits; length 0 = longer code.
    fast: [(u8, u8); 256],
    max_code: [i32; 17],
    min_code: [i32; 17],
    first: [usize; 17],
    values: Vec<u8>,
}

impl Table {
    fn new(counts: &[u8], values: &[u8]) -> Result<Self> {
        let mut t = Self {
            fast: [(0, 0); 256],
            max_code: [-1; 17],
            min_code: [0; 17],
            first: [0; 17],
            values: values.to_vec(),
        };
        let (mut code, mut k) = (0i32, 0usize);
        for len in 1..=16usize {
            let n = usize::from(counts[len - 1]);
            t.first[len] = k;
            t.min_code[len] = code;
            if n > 0 {
                if code + n as i32 > 1 << len {
                    return Err("invalid Huffman table".into());
                }
                if len <= 8 {
                    for i in 0..n {
                        let base = ((code as usize) + i) << (8 - len);
                        for slot in &mut t.fast[base..base + (1 << (8 - len))] {
                            *slot = (len as u8, values[k + i]);
                        }
                    }
                }
                code += n as i32;
                k += n;
                t.max_code[len] = code - 1;
            }
            code <<= 1;
        }
        Ok(t)
    }
}

/// MSB-first bit reader over entropy-coded data (FF00 unstuffed). At a marker
/// or the end of the data it supplies zero bits and counts them as `fake`.
struct Bits<'a> {
    b: &'a [u8],
    pos: usize,
    acc: u64,
    n: u32,
    fake: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.n <= 56 {
            let byte = match self.b.get(self.pos) {
                Some(&0xFF) => {
                    if self.b.get(self.pos + 1) == Some(&0) {
                        self.pos += 2;
                        0xFF
                    } else {
                        self.fake += 8;
                        0
                    }
                }
                Some(&x) => {
                    self.pos += 1;
                    x
                }
                None => {
                    self.fake += 8;
                    0
                }
            };
            self.acc = (self.acc << 8) | u64::from(byte);
            self.n += 8;
        }
    }
    fn peek(&mut self, n: u32) -> u32 {
        if self.n < n {
            self.fill();
        }
        ((self.acc >> (self.n - n)) & ((1 << n) - 1)) as u32
    }
    fn skip(&mut self, n: u32) -> Result<()> {
        self.n -= n;
        if self.n < self.fake {
            return Err("truncated lossless JPEG data".into());
        }
        Ok(())
    }
    fn get(&mut self, n: u32) -> Result<u32> {
        let v = self.peek(n);
        self.skip(n)?;
        Ok(v)
    }
    fn symbol(&mut self, t: &Table) -> Result<u8> {
        let (len, value) = t.fast[self.peek(8) as usize];
        if len > 0 {
            self.skip(u32::from(len))?;
            return Ok(value);
        }
        let bits = self.peek(16) as i32;
        for len in 9..=16usize {
            let code = bits >> (16 - len);
            if code <= t.max_code[len] && code >= t.min_code[len] {
                self.skip(len as u32)?;
                return t
                    .values
                    .get(t.first[len] + (code - t.min_code[len]) as usize)
                    .copied()
                    .ok_or_else(|| "invalid Huffman code".into());
            }
        }
        Err("invalid Huffman code in lossless JPEG data".into())
    }
    /// Discards padding and consumes the expected RSTn marker.
    fn restart(&mut self, index: usize) -> Result<()> {
        let marker = 0xD0 + (index % 8) as u8;
        if self.b.get(self.pos) == Some(&0xFF) && self.b.get(self.pos + 1) == Some(&marker) {
            self.pos += 2;
            (self.acc, self.n, self.fake) = (0, 0, 0);
            Ok(())
        } else {
            Err("missing restart marker in lossless JPEG data".into())
        }
    }
}

pub(super) struct Frame {
    /// Samples per decoded line: frame width times components.
    pub row: usize,
    pub lines: usize,
    /// Line by line, components interleaved.
    pub samples: Vec<u16>,
}

fn be16(b: &[u8], at: usize) -> Result<usize> {
    b.get(at..at + 2)
        .map(|x| usize::from(x[0]) << 8 | usize::from(x[1]))
        .ok_or_else(|| "truncated JPEG header".into())
}

/// Decodes one stream holding at most `max_samples` samples.
pub(super) fn decode(b: &[u8], max_samples: usize, cancel: &AtomicBool) -> Result<Frame> {
    if b.get(..2) != Some(&[0xFF, 0xD8]) {
        return Err("the compressed data are not a JPEG stream".into());
    }
    let mut pos = 2;
    let mut tables: [Option<Table>; 4] = [None, None, None, None];
    let mut restart = 0usize;
    // precision, lines, width, component ids
    let mut frame: Option<(u32, usize, usize, Vec<u8>)> = None;
    loop {
        while b.get(pos) == Some(&0xFF) && b.get(pos + 1) == Some(&0xFF) {
            pos += 1;
        }
        if b.get(pos) != Some(&0xFF) {
            return Err("invalid JPEG marker".into());
        }
        let marker = *b.get(pos + 1).ok_or("truncated JPEG header")?;
        pos += 2;
        if marker == 0xD9 {
            return Err("the JPEG stream has no scan".into());
        }
        let len = be16(b, pos)?;
        let seg = b
            .get(pos + 2..pos + len.max(2))
            .ok_or("truncated JPEG header")?;
        pos += len.max(2);
        match marker {
            0xC3 => {
                if seg.len() < 6 || seg.len() != 6 + 3 * usize::from(seg[5]) {
                    return Err("invalid lossless JPEG frame header".into());
                }
                let precision = u32::from(seg[0]);
                let (lines, width) = (be16(seg, 1)?, be16(seg, 3)?);
                let comps = &seg[6..];
                if !(2..=16).contains(&precision) || lines == 0 || width == 0 {
                    return Err("invalid lossless JPEG frame header".into());
                }
                if comps.is_empty() || comps.len() > 12 {
                    return Err("lossless JPEG frames need 1 to 4 components".into());
                }
                if comps.chunks(3).any(|c| c[1] != 0x11) {
                    return Err("subsampled lossless JPEG components are not supported".into());
                }
                frame = Some((
                    precision,
                    lines,
                    width,
                    comps.chunks(3).map(|c| c[0]).collect(),
                ));
            }
            0xC0..=0xC2 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(if matches!(marker, 0xC0..=0xC2) {
                    "the JPEG stream is DCT (lossy) coded, not lossless JPEG".into()
                } else {
                    format!("JPEG process SOF{} is not supported", marker - 0xC0)
                });
            }
            0xC4 => {
                let mut s = seg;
                while !s.is_empty() {
                    if s.len() < 17 || s[0] > 3 {
                        return Err("invalid Huffman table".into());
                    }
                    let n: usize = s[1..17].iter().map(|&x| usize::from(x)).sum();
                    if s.len() < 17 + n {
                        return Err("invalid Huffman table".into());
                    }
                    tables[usize::from(s[0])] = Some(Table::new(&s[1..17], &s[17..17 + n])?);
                    s = &s[17 + n..];
                }
            }
            0xDD => restart = be16(seg, 0)?,
            0xDA => {
                let (precision, lines, width, ids) =
                    frame.ok_or("the JPEG scan precedes its frame header")?;
                let nc = ids.len();
                if seg.len() != 4 + 2 * nc || usize::from(seg[0]) != nc {
                    return Err("lossless JPEG scans must interleave every component".into());
                }
                let mut scan = Vec::with_capacity(nc);
                for (c, id) in ids.iter().enumerate() {
                    if seg[1 + 2 * c] != *id {
                        return Err("invalid lossless JPEG scan header".into());
                    }
                    let table = usize::from(seg[2 + 2 * c] >> 4);
                    scan.push(
                        tables
                            .get(table)
                            .and_then(Option::as_ref)
                            .ok_or("the JPEG scan uses an undefined Huffman table")?,
                    );
                }
                let predictor = seg[1 + 2 * nc];
                let transform = u32::from(seg[3 + 2 * nc] & 15);
                if !(1..=7).contains(&predictor) || transform >= precision {
                    return Err("invalid lossless JPEG predictor or point transform".into());
                }
                if !restart.is_multiple_of(width) {
                    return Err("lossless JPEG restart intervals must be whole lines".into());
                }
                let row = width * nc;
                let total = row
                    .checked_mul(lines)
                    .filter(|&n| n <= max_samples)
                    .ok_or("the JPEG frame is larger than its tile or strip")?;
                let mut out = Vec::new();
                out.try_reserve_exact(total)
                    .map_err(|_| "unable to allocate the decoded tile")?;
                out.resize(total, 0u16);
                let mut bits = Bits {
                    b,
                    pos,
                    acc: 0,
                    n: 0,
                    fake: 0,
                };
                let origin = 1i32 << (precision - transform - 1);
                let restart_lines = restart / width;
                let (mut first, mut restarts) = (0usize, 0usize);
                for y in 0..lines {
                    if y % 64 == 0 {
                        crate::dsp::check_cancel(cancel)?;
                    }
                    if restart_lines > 0 && y > 0 && y % restart_lines == 0 {
                        bits.restart(restarts)?;
                        restarts += 1;
                        first = y;
                    }
                    for x in 0..width {
                        for (c, table) in scan.iter().enumerate() {
                            let i = y * row + x * nc + c;
                            let prediction = if y == first {
                                if x == 0 {
                                    origin
                                } else {
                                    i32::from(out[i - nc])
                                }
                            } else if x == 0 {
                                i32::from(out[i - row])
                            } else {
                                let ra = i32::from(out[i - nc]);
                                let rb = i32::from(out[i - row]);
                                let rc = i32::from(out[i - row - nc]);
                                match predictor {
                                    1 => ra,
                                    2 => rb,
                                    3 => rc,
                                    4 => ra + rb - rc,
                                    5 => ra + ((rb - rc) >> 1),
                                    6 => rb + ((ra - rc) >> 1),
                                    _ => (ra + rb) >> 1,
                                }
                            };
                            let size = u32::from(bits.symbol(table)?);
                            let difference = match size {
                                0 => 0,
                                1..=15 => {
                                    let v = bits.get(size)? as i32;
                                    if v < 1 << (size - 1) {
                                        v - (1 << size) + 1
                                    } else {
                                        v
                                    }
                                }
                                16 => 32768,
                                _ => return Err("invalid lossless JPEG difference size".into()),
                            };
                            out[i] = ((prediction + difference) & 0xFFFF) as u16;
                        }
                    }
                }
                if transform > 0 {
                    for v in &mut out {
                        *v <<= transform;
                    }
                }
                return Ok(Frame {
                    row,
                    lines,
                    samples: out,
                });
            }
            _ => {}
        }
    }
}
