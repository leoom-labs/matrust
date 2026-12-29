//! JPEG beyond the 8-bit baseline process, for imwrite and imread (called
//! from image_basic::codecs; imfinfo reads the frame header there).
//!
//! * 12-bit extended sequential DCT, Huffman coded (SOF1; ITU-T T.81 Annex F
//!   with the 12-bit ranges of F.1.2.1.1 and F.1.2.2.1): written for
//!   'BitDepth' 12, read for any sampling factors of one interleaved scan.
//! * Lossless, Huffman coded (SOF3; T.81 Annex H): written for 'Mode'
//!   'lossless' at 8, 12 or 16 bits with predictor 1, read for 2 to 16 bits,
//!   predictors 1 to 7, a point transform and restart intervals.
//!
//! Written files: grayscale has one component and a JFIF header; 12-bit lossy
//! colour is YCbCr (JFIF, no chroma subsampling, as the 8-bit files); lossless
//! colour stores R, G and B unchanged (component identifiers 'R', 'G', 'B' and
//! an Adobe marker with transform 0). The quantization tables are those of
//! T.81 Annex K.1 scaled by 'Quality' as for the 8-bit files; the Huffman
//! tables are built for the image (T.81 Annex K.2), since the Annex K.3 tables
//! do not hold the 12-bit categories.
//!
//! The DCT is a fixed-point matrix product in 64-bit integers, so the bytes
//! written do not depend on the platform's floating point.
//! Reference: tool/refs/image/image_jpeg_ext.py (libjpeg-turbo via imagecodecs).
use super::image_basic::{Img, Kind};
use super::{Engine, Value};
use crate::{Matrix, NumericClass, Result};

const SOF1: u8 = 0xC1;
const SOF3: u8 = 0xC3;

/// Natural (row-major) index of the k-th coefficient of the zigzag sequence.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// T.81 Table K.1 (luminance) and Table K.2 (chrominance), row-major.
const LUMA_QUANT: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const CHROMA_QUANT: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

/// round(2^16 * cos(k pi / 16) / 2) for k = 0..=8.
const HALF_COS: [i64; 9] = [32768, 32138, 30274, 27246, 23170, 18205, 12540, 6393, 0];

/// BASIS[u][x] = 2^16 * (C(u) / 2) * cos((2x + 1) u pi / 16): the 1-D
/// transform of T.81 A.3.3 (C(0) = 1/sqrt(2), else 1).
const BASIS: [[i64; 8]; 8] = basis();

const fn basis() -> [[i64; 8]; 8] {
    let mut m = [[0i64; 8]; 8];
    let mut u = 0;
    while u < 8 {
        let mut x = 0;
        while x < 8 {
            m[u][x] = if u == 0 {
                HALF_COS[4]
            } else {
                let mut k = ((2 * x + 1) * u) % 32;
                if k > 16 {
                    k = 32 - k;
                }
                if k > 8 {
                    -HALF_COS[16 - k]
                } else {
                    HALF_COS[k]
                }
            };
            x += 1;
        }
        u += 1;
    }
    m
}

/// Forward DCT of a level-shifted row-major block, scaled by 2^32.
fn forward_dct(block: &[i32; 64]) -> [i64; 64] {
    let mut rows = [0i64; 64];
    for (line, out) in block
        .as_chunks::<8>()
        .0
        .iter()
        .zip(rows.as_chunks_mut::<8>().0.iter_mut())
    {
        for (o, basis) in out.iter_mut().zip(&BASIS) {
            *o = line
                .iter()
                .zip(basis)
                .map(|(&s, &b)| i64::from(s) * b)
                .sum();
        }
    }
    let mut out = [0i64; 64];
    for (v, basis) in BASIS.iter().enumerate() {
        for u in 0..8 {
            out[v * 8 + u] = (0..8).map(|y| rows[y * 8 + u] * basis[y]).sum();
        }
    }
    out
}

/// Samples (before the level shift, rounded) of a row-major block of
/// dequantized coefficients, each within +-2^20.
fn inverse_dct(coef: &[i64; 64]) -> [i64; 64] {
    const HALF: i64 = 1 << 31;
    let mut out = [0i64; 64];
    if coef[1..].iter().all(|&c| c == 0) {
        // DC only: every sample is coef / 8.
        out.fill((coef[0] * HALF_COS[4] * HALF_COS[4] + HALF) >> 32);
        return out;
    }
    let mut rows = [0i64; 64];
    for (line, o) in coef
        .as_chunks::<8>()
        .0
        .iter()
        .zip(rows.as_chunks_mut::<8>().0.iter_mut())
    {
        for (x, value) in o.iter_mut().enumerate() {
            *value = (0..8).map(|u| line[u] * BASIS[u][x]).sum();
        }
    }
    for y in 0..8 {
        for x in 0..8 {
            let s: i64 = (0..8).map(|v| rows[v * 8 + x] * BASIS[v][y]).sum();
            out[y * 8 + x] = (s + HALF) >> 32;
        }
    }
    out
}

/// An Annex K table scaled by 'Quality' (the scaling of the 8-bit files:
/// 5000/q below 50, 200 - 2q from 50), entries 1 to 255 as there.
fn quant_table(base: &[u16; 64], quality: f64) -> [u16; 64] {
    let q = quality.round().clamp(1., 100.) as u32;
    let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
    let mut table = [0u16; 64];
    for (t, &b) in table.iter_mut().zip(base) {
        *t = ((u32::from(b) * scale + 50) / 100).clamp(1, 255) as u16;
    }
    table
}

// ------------------------------------------------------------ entropy coder

/// Where the coder's symbols go: counted first, then written.
trait Sink {
    fn symbol(&mut self, table: usize, symbol: u8);
    fn bits(&mut self, value: u32, count: u32);
}

struct Tally(Vec<[u32; 256]>);

impl Sink for Tally {
    fn symbol(&mut self, table: usize, symbol: u8) {
        let n = &mut self.0[table][usize::from(symbol)];
        *n = n.saturating_add(1);
    }
    fn bits(&mut self, _: u32, _: u32) {}
}

/// Huffman codes of one table, by symbol.
struct Codes {
    code: [u16; 256],
    len: [u8; 256],
    /// Codes per length 1..=16 and the symbols in code order (the DHT body).
    counts: [u8; 16],
    symbols: Vec<u8>,
}

struct Stream<'a> {
    codes: &'a [Codes],
    out: Vec<u8>,
    acc: u64,
    held: u32,
}

impl Stream<'_> {
    fn flush(&mut self) {
        while self.held >= 8 {
            let byte = (self.acc >> (self.held - 8)) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0);
            }
            self.held -= 8;
        }
    }
    /// Pads the last byte with 1 bits (T.81 F.1.2.3).
    fn finish(mut self) -> Vec<u8> {
        let pad = (8 - self.held % 8) % 8;
        self.bits((1 << pad) - 1, pad);
        self.out
    }
}

impl Sink for Stream<'_> {
    fn symbol(&mut self, table: usize, symbol: u8) {
        let c = &self.codes[table];
        let s = usize::from(symbol);
        self.bits(u32::from(c.code[s]), u32::from(c.len[s]));
    }
    fn bits(&mut self, value: u32, count: u32) {
        self.acc = (self.acc << count) | u64::from(value);
        self.held += count;
        self.flush();
    }
}

/// The size category of `v` with `high` in the upper nibble, then the
/// additional bits (T.81 F.1.2.1: negative values as v - 1 in `size` bits).
fn magnitude<S: Sink>(sink: &mut S, table: usize, high: u8, v: i32) {
    let size = 32 - v.unsigned_abs().leading_zeros();
    sink.symbol(table, high | size as u8);
    if size > 0 {
        let bits = if v < 0 { v + (1 << size) - 1 } else { v };
        sink.bits(bits as u32, size);
    }
}

/// One block of quantized coefficients in zigzag order (T.81 F.1.2).
fn code_block<S: Sink>(sink: &mut S, block: &[i16], pred: &mut i32, dc: usize, ac: usize) {
    let value = i32::from(block[0]);
    magnitude(sink, dc, 0, value - *pred);
    *pred = value;
    let mut run = 0u8;
    for &c in &block[1..] {
        if c == 0 {
            run += 1;
            continue;
        }
        while run > 15 {
            sink.symbol(ac, 0xF0);
            run -= 16;
        }
        magnitude(sink, ac, run << 4, i32::from(c));
        run = 0;
    }
    if run > 0 {
        sink.symbol(ac, 0);
    }
}

/// Lossless coding with predictor 1 (T.81 H.1.2): the left sample, the
/// sample above in the first column, 2^(P-1) for the first sample;
/// differences modulo 2^16, category 16 (-32768) without additional bits.
fn code_lossless<S: Sink>(
    engine: &Engine,
    sink: &mut S,
    planes: &[Vec<u16>],
    w: usize,
    h: usize,
    precision: u32,
) -> Result<()> {
    for r in 0..h {
        if r.is_multiple_of(64) {
            engine.check_cancel()?;
        }
        for c in 0..w {
            let i = r * w + c;
            for (k, p) in planes.iter().enumerate() {
                let pred = if c > 0 {
                    i32::from(p[i - 1])
                } else if r > 0 {
                    i32::from(p[i - w])
                } else {
                    1 << (precision - 1)
                };
                let d = (i32::from(p[i]) - pred) as i16;
                if d == i16::MIN {
                    sink.symbol(k, 16);
                } else {
                    magnitude(sink, k, 0, i32::from(d));
                }
            }
        }
    }
    Ok(())
}

/// Huffman code lengths for the symbol counts, at most 16 bits and without
/// the all-ones code: the procedure of T.81 Annex K.2 (Figures K.1 to K.4).
fn build_codes(freq: &[u32; 256]) -> Codes {
    const NONE: usize = usize::MAX;
    let mut f = [0u64; 257];
    for (a, &b) in f.iter_mut().zip(freq) {
        *a = u64::from(b);
    }
    // A reserved symbol takes the all-ones code.
    f[256] = 1;
    let mut size = [0usize; 257];
    let mut others = [NONE; 257];
    loop {
        // The two least frequent entries; ties take the larger index.
        let (mut v1, mut v2) = (NONE, NONE);
        for i in 0..257 {
            if f[i] != 0 && (v1 == NONE || f[i] <= f[v1]) {
                v1 = i;
            }
        }
        for i in 0..257 {
            if f[i] != 0 && i != v1 && (v2 == NONE || f[i] <= f[v2]) {
                v2 = i;
            }
        }
        if v2 == NONE {
            break;
        }
        f[v1] += f[v2];
        f[v2] = 0;
        size[v1] += 1;
        while others[v1] != NONE {
            v1 = others[v1];
            size[v1] += 1;
        }
        others[v1] = v2;
        size[v2] += 1;
        while others[v2] != NONE {
            v2 = others[v2];
            size[v2] += 1;
        }
    }
    let longest = size.iter().copied().max().unwrap_or(0);
    let mut bits = [0u32; 258];
    for &s in &size {
        if s > 0 {
            bits[s] += 1;
        }
    }
    // Shorten the codes over 16 bits (Figure K.3), from the longest down.
    let mut i = longest;
    while i > 16 {
        while bits[i] > 0 {
            let mut j = i - 2;
            while bits[j] == 0 {
                j -= 1;
            }
            bits[i] -= 2;
            bits[i - 1] += 1;
            bits[j + 1] += 2;
            bits[j] -= 1;
        }
        i -= 1;
    }
    // Drop the reserved symbol: it holds the last code of the longest length.
    while i > 0 && bits[i] == 0 {
        i -= 1;
    }
    if i > 0 {
        bits[i] -= 1;
    }
    let mut codes = Codes {
        code: [0; 256],
        len: [0; 256],
        counts: [0; 16],
        symbols: Vec::new(),
    };
    let mut ordered_symbols = size[..256]
        .iter()
        .enumerate()
        .filter_map(|(s, &symbol_len)| {
            (symbol_len != 0 && symbol_len <= longest).then_some((symbol_len, s))
        })
        .collect::<Vec<_>>();
    ordered_symbols.sort_unstable();
    for (_, symbol) in ordered_symbols {
        codes.symbols.push(symbol as u8);
    }
    let mut code = 0u32;
    let mut k = 0;
    for (len, &bit_count) in bits.iter().enumerate().take(17).skip(1) {
        codes.counts[len - 1] = bit_count as u8;
        for _ in 0..bit_count {
            let s = usize::from(codes.symbols[k]);
            codes.code[s] = code as u16;
            codes.len[s] = len as u8;
            code += 1;
            k += 1;
        }
        code <<= 1;
    }
    codes
}

// ------------------------------------------------------------------ imwrite

fn segment(out: &mut Vec<u8>, marker: u8, body: &[u8]) {
    out.extend_from_slice(&[0xFF, marker]);
    out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(body);
}

fn huffman_segment(out: &mut Vec<u8>, class: u8, id: usize, codes: &Codes) {
    let mut body = vec![(class << 4) | id as u8];
    body.extend_from_slice(&codes.counts);
    body.extend_from_slice(&codes.symbols);
    segment(out, 0xC4, &body);
}

/// SOI and the application marker of the colour space: JFIF for grayscale
/// and YCbCr, Adobe with transform 0 for stored RGB.
fn file_start(rgb: bool) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    if rgb {
        segment(&mut out, 0xEE, b"Adobe\0\x64\0\0\0\0\0");
    } else {
        segment(&mut out, 0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    }
    out
}

/// Frame header: precision, size and the components (identifier, 1x1
/// sampling, quantization table).
fn frame_segment(out: &mut Vec<u8>, marker: u8, precision: u32, w: usize, h: usize, ids: &[u8]) {
    let mut body = vec![precision as u8];
    body.extend_from_slice(&(h as u16).to_be_bytes());
    body.extend_from_slice(&(w as u16).to_be_bytes());
    body.push(ids.len() as u8);
    for (k, &id) in ids.iter().enumerate() {
        let table = u8::from(marker == SOF1 && k > 0);
        body.extend_from_slice(&[id, 0x11, table]);
    }
    segment(out, marker, &body);
}

/// The samples of `img` as row-major planes of `depth`-bit integers.
fn sample_planes(img: &Img, depth: u32) -> Result<Vec<Vec<u16>>> {
    let top = f64::from((1u32 << depth) - 1);
    match img.kind {
        Kind::Typed(NumericClass::Uint8) if depth != 8 => {
            return Err(format!(
                "imwrite: JPEG BitDepth {depth} needs uint16, single, double or logical image data; uint8 data is written with BitDepth 8"
            ));
        }
        Kind::Typed(NumericClass::Uint16) if depth == 8 => {
            return Err(
                "imwrite: a lossless JPEG of uint16 image data needs BitDepth 12 or 16; BitDepth 8 holds uint8 data"
                    .into(),
            );
        }
        Kind::Typed(NumericClass::Uint16) if img.data.iter().any(|&v| v > top) => {
            return Err(format!(
                "imwrite: JPEG BitDepth {depth} needs uint16 values in the range [0, {top}]"
            ));
        }
        _ => {}
    }
    let (h, w) = (img.h, img.w);
    let n = h * w;
    let mut planes = Vec::with_capacity(img.c);
    for k in 0..img.c {
        let source = &img.data[k * n..(k + 1) * n];
        let mut plane = vec![0u16; n];
        for r in 0..h {
            for c in 0..w {
                let v = source[c * h + r];
                plane[r * w + c] = match img.kind {
                    Kind::Typed(NumericClass::Uint8 | NumericClass::Uint16) => v,
                    Kind::Logical => v * top,
                    // Floating data: [0, 1] scaled, NaN as the top level (as PNG).
                    _ if v.is_nan() => top,
                    _ => (v.clamp(0., 1.) * top).round(),
                } as u16;
            }
        }
        planes.push(plane);
    }
    Ok(planes)
}

/// R, G, B planes to Y, Cb, Cr of the same precision (JFIF 1.02 matrix in
/// 16-bit fixed point; the chroma offset is half the range).
fn rgb_to_ycc(planes: &mut [Vec<u16>], precision: u32) {
    let (top, center) = ((1i64 << precision) - 1, 1i64 << (precision - 1));
    let [red, green, blue] = planes else { return };
    for ((r, g), b) in red.iter_mut().zip(green.iter_mut()).zip(blue.iter_mut()) {
        let (x, y, z) = (i64::from(*r), i64::from(*g), i64::from(*b));
        let luma = (19595 * x + 38470 * y + 7471 * z + 32768) >> 16;
        let cb = ((-11059 * x - 21709 * y + 32768 * z + 32767) >> 16) + center;
        let cr = ((32768 * x - 27439 * y - 5329 * z + 32767) >> 16) + center;
        *r = luma.clamp(0, top) as u16;
        *g = cb.clamp(0, top) as u16;
        *b = cr.clamp(0, top) as u16;
    }
}

/// Y, Cb, Cr planes back to R, G, B.
fn ycc_to_rgb(planes: &mut [Vec<u16>], precision: u32) {
    let (top, center) = ((1i64 << precision) - 1, 1i64 << (precision - 1));
    let [luma, cb, cr] = planes else { return };
    for ((y, b), r) in luma.iter_mut().zip(cb.iter_mut()).zip(cr.iter_mut()) {
        let (l, u, v) = (
            i64::from(*y) << 16,
            i64::from(*b) - center,
            i64::from(*r) - center,
        );
        let red = (l + 91881 * v + 32768) >> 16;
        let green = (l - 22554 * u - 46802 * v + 32768) >> 16;
        let blue = (l + 116130 * u + 32768) >> 16;
        *y = red.clamp(0, top) as u16;
        *b = green.clamp(0, top) as u16;
        *r = blue.clamp(0, top) as u16;
    }
}

/// The 12-bit extended sequential file of row-major planes (gray, or R, G, B
/// that become Y, Cb, Cr).
fn encode_sequential(
    engine: &Engine,
    mut planes: Vec<Vec<u16>>,
    w: usize,
    h: usize,
    quality: f64,
) -> Result<Vec<u8>> {
    const PRECISION: u32 = 12;
    rgb_to_ycc(&mut planes, PRECISION);
    let tables = [
        quant_table(&LUMA_QUANT, quality),
        quant_table(&CHROMA_QUANT, quality),
    ];
    let used = if planes.len() == 1 { 1 } else { 2 };
    let (bw, bh) = (w.div_ceil(8), h.div_ceil(8));
    // Quantized coefficients, zigzag order: plane, block row, block column.
    let mut coefs = vec![0i16; planes.len() * bw * bh * 64];
    for (k, plane) in planes.iter().enumerate() {
        let quant = &tables[usize::from(k > 0)];
        for by in 0..bh {
            engine.check_cancel()?;
            for bx in 0..bw {
                // The edge samples repeat into the padding of the last blocks.
                let mut block = [0i32; 64];
                for y in 0..8 {
                    let row = (by * 8 + y).min(h - 1) * w;
                    for x in 0..8 {
                        let col = (bx * 8 + x).min(w - 1);
                        block[y * 8 + x] = i32::from(plane[row + col]) - (1 << (PRECISION - 1));
                    }
                }
                let transformed = forward_dct(&block);
                let at = ((k * bh + by) * bw + bx) * 64;
                for (z, out) in coefs[at..at + 64].iter_mut().enumerate() {
                    let step = i64::from(quant[ZIGZAG[z]]) << 32;
                    let value = transformed[ZIGZAG[z]];
                    let level = (value.abs() + step / 2) / step;
                    // 15 bits of DC difference and 14 of AC: F.1.2.1.1, F.1.2.2.1.
                    *out = (level.min(16383) * value.signum()) as i16;
                }
            }
        }
    }
    drop(planes);
    // Tables 0/1: DC and AC of the first component; 2/3: of the others.
    let walk = |sink: &mut dyn FnMut(&[i16], &mut i32, usize)| -> Result<()> {
        let mut pred = [0i32; 3];
        let count = coefs.len() / (bw * bh * 64);
        for by in 0..bh {
            engine.check_cancel()?;
            for bx in 0..bw {
                for (k, p) in pred.iter_mut().enumerate().take(count) {
                    let at = ((k * bh + by) * bw + bx) * 64;
                    sink(&coefs[at..at + 64], p, usize::from(k > 0));
                }
            }
        }
        Ok(())
    };
    let mut tally = Tally(vec![[0; 256]; 4]);
    walk(&mut |block, pred, set| code_block(&mut tally, block, pred, 2 * set, 2 * set + 1))?;
    let codes: Vec<Codes> = tally.0.iter().map(build_codes).collect();

    let mut out = file_start(false);
    for (id, table) in tables.iter().enumerate().take(used) {
        let mut body = vec![id as u8];
        body.extend(ZIGZAG.iter().map(|&z| table[z] as u8));
        segment(&mut out, 0xDB, &body);
    }
    let ids: &[u8] = if used == 1 { &[1] } else { &[1, 2, 3] };
    frame_segment(&mut out, SOF1, PRECISION, w, h, ids);
    for set in 0..used {
        huffman_segment(&mut out, 0, set, &codes[2 * set]);
        huffman_segment(&mut out, 1, set, &codes[2 * set + 1]);
    }
    let mut scan = vec![ids.len() as u8];
    for (k, &id) in ids.iter().enumerate() {
        scan.extend_from_slice(&[id, if k > 0 { 0x11 } else { 0 }]);
    }
    scan.extend_from_slice(&[0, 63, 0]);
    segment(&mut out, 0xDA, &scan);
    let mut stream = Stream {
        codes: &codes,
        out,
        acc: 0,
        held: 0,
    };
    walk(&mut |block, pred, set| code_block(&mut stream, block, pred, 2 * set, 2 * set + 1))?;
    let mut out = stream.finish();
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}

/// The lossless file of row-major planes (gray, or R, G, B stored as such).
fn encode_lossless(
    engine: &Engine,
    planes: &[Vec<u16>],
    w: usize,
    h: usize,
    precision: u32,
) -> Result<Vec<u8>> {
    let rgb = planes.len() == 3;
    let mut tally = Tally(vec![[0; 256]; planes.len()]);
    code_lossless(engine, &mut tally, planes, w, h, precision)?;
    let codes: Vec<Codes> = tally.0.iter().map(build_codes).collect();
    let mut out = file_start(rgb);
    let ids: &[u8] = if rgb { b"RGB" } else { &[1] };
    frame_segment(&mut out, SOF3, precision, w, h, ids);
    for (id, table) in codes.iter().enumerate() {
        huffman_segment(&mut out, 0, id, table);
    }
    let mut scan = vec![ids.len() as u8];
    for (k, &id) in ids.iter().enumerate() {
        scan.extend_from_slice(&[id, (k as u8) << 4]);
    }
    // Predictor 1, no point transform.
    scan.extend_from_slice(&[1, 0, 0]);
    segment(&mut out, 0xDA, &scan);
    let mut stream = Stream {
        codes: &codes,
        out,
        acc: 0,
        held: 0,
    };
    code_lossless(engine, &mut stream, planes, w, h, precision)?;
    let mut out = stream.finish();
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}

/// imwrite of a JPEG with 'BitDepth' 12 or 16 or 'Mode' 'lossless': the bytes
/// of the file. `None` for the 8-bit lossy file, which the general encoder
/// writes.
pub(super) fn write(
    engine: &Engine,
    img: &Img,
    depth: u32,
    lossless: bool,
    quality: f64,
    limit: u64,
) -> Result<Option<Vec<u8>>> {
    if depth == 8 && !lossless {
        return Ok(None);
    }
    if depth == 16 && !lossless {
        return Err(
            "imwrite: JPEG BitDepth 16 needs 'Mode', 'lossless'; a lossy JPEG holds 8 or 12 bits per sample"
                .into(),
        );
    }
    if depth == 16 && img.c != 1 {
        return Err("imwrite: JPEG BitDepth for color images must be 8 or 12".into());
    }
    if img.w > 65535 || img.h > 65535 {
        return Err("imwrite: a JPEG image has at most 65535 rows and columns".into());
    }
    let planes = sample_planes(img, depth)?;
    engine.check_cancel()?;
    let bytes = if lossless {
        encode_lossless(engine, &planes, img.w, img.h, depth)?
    } else {
        encode_sequential(engine, planes, img.w, img.h, quality)?
    };
    if bytes.len() as u64 > limit {
        return Err(format!("Output exceeds the {limit}-byte limit"));
    }
    Ok(Some(bytes))
}

// ------------------------------------------------------------------- imread

const BAD: &str = "imread: cannot decode the JPEG file: it is truncated or damaged";

fn refuse<T>(what: &str) -> Result<T> {
    Err(format!("imread: cannot decode the JPEG file: {what}"))
}

/// The marker at `pos` (fill bytes skipped); `pos` moves past it.
fn next_marker(bytes: &[u8], pos: &mut usize) -> Option<u8> {
    if *bytes.get(*pos)? != 0xFF {
        return None;
    }
    let mut marker = *bytes.get(*pos + 1)?;
    while marker == 0xFF {
        *pos += 1;
        marker = *bytes.get(*pos + 1)?;
    }
    *pos += 2;
    Some(marker)
}

/// The body of the marker segment whose length field is at `pos`.
fn segment_body<'a>(bytes: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let length = usize::from(u16::from_be_bytes([
        *bytes.get(*pos)?,
        *bytes.get(*pos + 1)?,
    ]));
    let body = bytes.get(*pos + 2..pos.checked_add(length)?)?;
    *pos += length;
    Some(body)
}

/// Whether the file ends before its end-of-image marker. A decoder makes up
/// the rest of such a picture. Bytes that are no JPEG are not judged.
pub fn cut_off(bytes: &[u8]) -> bool {
    if bytes.get(..2) != Some(&[0xFF, 0xD8]) {
        return false;
    }
    let mut pos = 2;
    loop {
        let Some(marker) = next_marker(bytes, &mut pos) else {
            return pos + 1 >= bytes.len();
        };
        match marker {
            0xD9 => return false,
            0x01 | 0xD0..=0xD8 => continue,
            _ => {}
        }
        if segment_body(bytes, &mut pos).is_none() {
            return true;
        }
        if marker == 0xDA {
            // Entropy-coded data: a stuffed zero byte, a restart marker or a
            // fill byte after 0xFF does not end it.
            let end = bytes[pos..]
                .windows(2)
                .position(|pair| pair[0] == 0xFF && !matches!(pair[1], 0x00 | 0xFF | 0xD0..=0xD7));
            match end {
                Some(n) => pos += n,
                None => return true,
            }
        }
    }
}

/// Frame marker and sample precision of the first frame header; `None` when
/// the file is not a JPEG that gets as far as one.
fn first_frame(bytes: &[u8]) -> Option<(u8, u8)> {
    if bytes.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut pos = 2;
    loop {
        let marker = next_marker(bytes, &mut pos)?;
        match marker {
            0xD8..=0xDA => return None,
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let body = segment_body(bytes, &mut pos)?;
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            return Some((marker, *body.first()?));
        }
    }
}

/// A Huffman table for decoding: codes up to 9 bits by lookup, longer ones
/// by the canonical ranges of T.81 F.2.2.3.
struct Huffman {
    /// By the next 9 bits: (length << 8) | symbol, 0 when the code is longer.
    look: Vec<u16>,
    /// Largest code of each length (-1: none) and what to add to a code of
    /// that length for its place in `symbols`.
    maxcode: [i32; 17],
    offset: [i32; 17],
    symbols: Vec<u8>,
}

impl Huffman {
    const LOOK: u32 = 9;

    /// `None` when the lengths describe more codes than fit.
    fn new(counts: &[u8], symbols: &[u8]) -> Option<Self> {
        let mut table = Self {
            look: vec![0; 1 << Self::LOOK],
            maxcode: [-1; 17],
            offset: [0; 17],
            symbols: symbols.to_vec(),
        };
        let (mut code, mut k) = (0u32, 0usize);
        for len in 1..=16u32 {
            let n = usize::from(counts[len as usize - 1]);
            table.offset[len as usize] = k as i32 - code as i32;
            for _ in 0..n {
                if len <= Self::LOOK {
                    let low = (code << (Self::LOOK - len)) as usize;
                    let entry = ((len as u16) << 8) | u16::from(*symbols.get(k)?);
                    table
                        .look
                        .get_mut(low..low + (1 << (Self::LOOK - len)))?
                        .fill(entry);
                }
                code += 1;
                k += 1;
            }
            if code > 1 << len {
                return None;
            }
            if n > 0 {
                table.maxcode[len as usize] = code as i32 - 1;
            }
            code <<= 1;
        }
        (k == symbols.len()).then_some(table)
    }

    fn decode(&self, bits: &mut BitReader) -> Result<u8> {
        let entry = self.look[bits.peek(Self::LOOK) as usize];
        if entry != 0 {
            bits.skip(u32::from(entry >> 8))?;
            return Ok(entry as u8);
        }
        let ahead = bits.peek(16) as i32;
        for len in Self::LOOK + 1..=16 {
            let code = ahead >> (16 - len);
            if code <= self.maxcode[len as usize] {
                bits.skip(len)?;
                return Ok(self.symbols[(code + self.offset[len as usize]) as usize]);
            }
        }
        Err(BAD.into())
    }
}

/// The bits of an entropy-coded segment: stuffed zero bytes removed; the
/// segment ends at a marker or at the end of the file, and reading past that
/// end is an error.
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    /// Bits held in `acc`, of which the last `filler` are zeros past the end.
    held: u32,
    filler: u32,
}

impl BitReader<'_> {
    fn fill(&mut self) {
        while self.held <= 56 {
            let byte = match (self.filler, self.data.get(self.pos)) {
                (0, Some(&0xFF)) if self.data.get(self.pos + 1) == Some(&0) => {
                    self.pos += 2;
                    0xFF
                }
                (0, Some(&b)) if b != 0xFF => {
                    self.pos += 1;
                    b
                }
                _ => {
                    self.filler += 8;
                    0
                }
            };
            self.acc = (self.acc << 8) | u64::from(byte);
            self.held += 8;
        }
    }
    /// The next `n` (at most 16) bits without consuming them.
    fn peek(&mut self, n: u32) -> u32 {
        if self.held < n {
            self.fill();
        }
        ((self.acc >> (self.held - n)) & ((1 << n) - 1)) as u32
    }
    fn skip(&mut self, n: u32) -> Result<()> {
        self.held -= n;
        if self.held < self.filler {
            return Err(BAD.into());
        }
        Ok(())
    }
    /// A value of `size` additional bits, sign-extended (T.81 F.2.2.1).
    fn extend(&mut self, size: u32) -> Result<i32> {
        if size == 0 {
            return Ok(0);
        }
        let v = self.peek(size) as i32;
        self.skip(size)?;
        Ok(if v < 1 << (size - 1) {
            v - (1 << size) + 1
        } else {
            v
        })
    }
    /// Ends the scan. As libjpeg (a warning there), a missing EOI or extra
    /// bytes before it are accepted; a further scan is refused, not skipped.
    fn end(&self) -> Result<()> {
        let rest = self.data.get(self.pos..).unwrap_or_default();
        let marker = rest
            .windows(2)
            .find(|w| w[0] == 0xFF && !matches!(w[1], 0x00 | 0xFF | 0xD0..=0xD7));
        if marker.is_some_and(|w| w[1] == 0xDA) {
            return refuse("files with more than one scan are not supported");
        }
        Ok(())
    }
    /// Ends a restart interval: only padding may be left, and RST`number`
    /// follows.
    fn restart(&mut self, number: usize) -> Result<()> {
        if self.held - self.filler >= 8 {
            return Err(BAD.into());
        }
        let mut pos = self.pos;
        if next_marker(self.data, &mut pos) != Some(0xD0 + (number % 8) as u8) {
            return Err(BAD.into());
        }
        (self.pos, self.acc, self.held, self.filler) = (pos, 0, 0, 0);
        Ok(())
    }
}

struct Component {
    id: u8,
    h: usize,
    v: usize,
    quant: usize,
}

struct Frame {
    lossless: bool,
    precision: u32,
    width: usize,
    height: usize,
    components: Vec<Component>,
}

fn parse_frame(engine: &Engine, marker: u8, body: &[u8]) -> Result<Frame> {
    let count = usize::from(*body.get(5).ok_or(BAD)?);
    if body.len() != 6 + 3 * count {
        return Err(BAD.into());
    }
    let lossless = marker == SOF3;
    let precision = u32::from(body[0]);
    if !(lossless && (2..=16).contains(&precision) || !lossless && precision == 12) {
        return Err(BAD.into());
    }
    let height = usize::from(u16::from_be_bytes([body[1], body[2]]));
    let width = usize::from(u16::from_be_bytes([body[3], body[4]]));
    if width == 0 {
        return Err("JPEG image has no pixels.".into());
    }
    if height == 0 {
        return refuse("the number of lines is not in the frame header (DNL marker)");
    }
    match count {
        1 | 3 => {}
        4 => {
            return refuse(
                "CMYK JPEG files with more than 8 bits or lossless coding are not supported",
            );
        }
        _ => return refuse("only grayscale and three-component colour images are supported"),
    }
    let mut components = Vec::with_capacity(count);
    for c in body[6..].as_chunks::<3>().0 {
        let (h, v) = (usize::from(c[1] >> 4), usize::from(c[1] & 15));
        if !(1..=4).contains(&h) || !(1..=4).contains(&v) || c[2] > 3 {
            return Err(BAD.into());
        }
        if components.iter().any(|o: &Component| o.id == c[0]) {
            return Err(BAD.into());
        }
        components.push(Component {
            id: c[0],
            h,
            v,
            quant: usize::from(c[2]),
        });
    }
    // The size guard of the other decoders (dense element limit, memory).
    let n = Matrix::checked_len(
        height,
        width.checked_mul(count).ok_or("Image is too large.")?,
    )?;
    if n > super::limits::memory_units(&engine.limits) {
        return Err(super::limits::memory_error(
            &format!("imread: the {height}-by-{width}-by-{count} image"),
            &engine.limits,
        ));
    }
    Ok(Frame {
        lossless,
        precision,
        width,
        height,
        components,
    })
}

/// Marker state ahead of the scan.
struct Tables {
    quant: [Option<[u16; 64]>; 4],
    dc: [Option<Huffman>; 4],
    ac: [Option<Huffman>; 4],
    restart: usize,
    jfif: bool,
    adobe: Option<u8>,
}

fn parse_quant(tables: &mut Tables, mut body: &[u8]) -> Option<()> {
    while let Some((&first, rest)) = body.split_first() {
        let (wide, id) = (first >> 4, usize::from(first & 15));
        if wide > 1 || id > 3 {
            return None;
        }
        let size = 64 << wide;
        let raw = rest.get(..size)?;
        let mut table = [0u16; 64];
        for (k, &z) in ZIGZAG.iter().enumerate() {
            table[z] = if wide == 1 {
                u16::from_be_bytes([raw[2 * k], raw[2 * k + 1]])
            } else {
                u16::from(raw[k])
            };
        }
        if table.contains(&0) {
            return None;
        }
        tables.quant[id] = Some(table);
        body = &rest[size..];
    }
    Some(())
}

fn parse_huffman(tables: &mut Tables, mut body: &[u8]) -> Option<()> {
    while let Some((&first, rest)) = body.split_first() {
        let (class, id) = (first >> 4, usize::from(first & 15));
        if class > 1 || id > 3 {
            return None;
        }
        let counts = rest.get(..16)?;
        let total: usize = counts.iter().map(|&c| usize::from(c)).sum();
        if total > 256 {
            return None;
        }
        let symbols = rest.get(16..16 + total)?;
        let table = Huffman::new(counts, symbols)?;
        if class == 0 {
            tables.dc[id] = Some(table);
        } else {
            tables.ac[id] = Some(table);
        }
        body = &rest[16 + total..];
    }
    Some(())
}

/// The components of a scan header with their DC and AC table numbers, and
/// the three parameter bytes after them. The scan must hold every component
/// of the frame, in frame order.
type ScanSelectors = Vec<(usize, usize)>;
type ScanParameters = [u8; 3];

fn parse_scan(frame: &Frame, body: &[u8]) -> Result<(ScanSelectors, ScanParameters)> {
    let count = usize::from(*body.first().ok_or(BAD)?);
    if !(1..=4).contains(&count) || body.len() != 4 + 2 * count {
        return Err(BAD.into());
    }
    if count != frame.components.len() {
        return refuse("scans that hold only some of the components are not supported");
    }
    let mut selectors = Vec::with_capacity(count);
    for (entry, component) in body[1..].as_chunks::<2>().0.iter().zip(&frame.components) {
        if entry[0] != component.id {
            return Err(BAD.into());
        }
        let (dc, ac) = (usize::from(entry[1] >> 4), usize::from(entry[1] & 15));
        if dc > 3 || ac > 3 {
            return Err(BAD.into());
        }
        selectors.push((dc, ac));
    }
    let tail = &body[1 + 2 * count..];
    Ok((selectors, [tail[0], tail[1], tail[2]]))
}

/// Decoded component planes, row-major, `stride[k]` samples per row.
struct Planes {
    data: Vec<Vec<u16>>,
    stride: Vec<usize>,
}

fn new_plane(len: usize) -> Result<Vec<u16>> {
    let mut plane = Vec::new();
    plane
        .try_reserve_exact(len)
        .map_err(|_| "imread: unable to allocate the image")?;
    plane.resize(len, 0);
    Ok(plane)
}

/// One interleaved scan of a 12-bit sequential DCT frame (T.81 F.2.2): the
/// planes padded to whole MCUs.
fn decode_sequential(
    engine: &Engine,
    frame: &Frame,
    tables: &Tables,
    selectors: &[(usize, usize)],
    data: &[u8],
) -> Result<Planes> {
    // A single component is not interleaved: one block per MCU.
    let single = frame.components.len() == 1;
    let factors: Vec<(usize, usize)> = frame
        .components
        .iter()
        .map(|c| if single { (1, 1) } else { (c.h, c.v) })
        .collect();
    let hmax = factors.iter().map(|f| f.0).max().unwrap_or(1);
    let vmax = factors.iter().map(|f| f.1).max().unwrap_or(1);
    let (across, down) = (
        frame.width.div_ceil(8 * hmax),
        frame.height.div_ceil(8 * vmax),
    );
    let mut coders = Vec::with_capacity(selectors.len());
    for (component, &(dc, ac)) in frame.components.iter().zip(selectors) {
        coders.push((
            tables.dc[dc].as_ref().ok_or(BAD)?,
            tables.ac[ac].as_ref().ok_or(BAD)?,
            tables.quant[component.quant].as_ref().ok_or(BAD)?,
        ));
    }
    let mut planes = Planes {
        data: Vec::new(),
        stride: Vec::new(),
    };
    for &(h, v) in &factors {
        planes.stride.push(across * h * 8);
        planes.data.push(new_plane(across * h * 8 * down * v * 8)?);
    }
    let mut bits = BitReader {
        data,
        pos: 0,
        acc: 0,
        held: 0,
        filler: 0,
    };
    let mut pred = [0i64; 4];
    let mut done = 0usize;
    for my in 0..down {
        engine.check_cancel()?;
        for mx in 0..across {
            if tables.restart > 0 && done > 0 && done.is_multiple_of(tables.restart) {
                bits.restart(done / tables.restart - 1)?;
                pred = [0; 4];
            }
            done += 1;
            for (k, &(h, v)) in factors.iter().enumerate() {
                let (dc, ac, quant) = coders[k];
                for by in 0..v {
                    for bx in 0..h {
                        let mut coef = [0i64; 64];
                        let size = u32::from(dc.decode(&mut bits)?);
                        if size > 15 {
                            return Err(BAD.into());
                        }
                        pred[k] += i64::from(bits.extend(size)?);
                        let limit = 1i64 << 20;
                        coef[0] = (pred[k] * i64::from(quant[0])).clamp(-limit, limit);
                        let mut z = 1;
                        while z < 64 {
                            let symbol = ac.decode(&mut bits)?;
                            let (run, size) = (usize::from(symbol >> 4), u32::from(symbol & 15));
                            if size == 0 {
                                if run == 0 {
                                    break;
                                }
                                if run != 15 {
                                    return Err(BAD.into());
                                }
                                z += 16;
                                continue;
                            }
                            z += run;
                            if z > 63 {
                                return Err(BAD.into());
                            }
                            let level = i64::from(bits.extend(size)?);
                            let at = ZIGZAG[z];
                            coef[at] = (level * i64::from(quant[at])).clamp(-limit, limit);
                            z += 1;
                        }
                        let block = inverse_dct(&coef);
                        let stride = planes.stride[k];
                        let origin = (my * v + by) * 8 * stride + (mx * h + bx) * 8;
                        for (y, line) in block.as_chunks::<8>().0.iter().enumerate() {
                            let row = &mut planes.data[k][origin + y * stride..][..8];
                            for (out, &s) in row.iter_mut().zip(line) {
                                *out = (s + 2048).clamp(0, 4095) as u16;
                            }
                        }
                    }
                }
            }
        }
    }
    bits.end()?;
    Ok(planes)
}

/// The full-size (`w` by `h`) plane of a component stored at 1/`fx` by
/// 1/`fy` of the image, `dw` by `dh` samples of it being image data. A
/// factor of 2 interpolates with weights 3/4 and 1/4 (the edge sample
/// repeats); other factors repeat the samples.
fn upsample(
    source: &[u16],
    stride: usize,
    (dw, dh): (usize, usize),
    (fx, fy): (usize, usize),
    w: usize,
    h: usize,
) -> Result<Vec<u16>> {
    let mut out = new_plane(w * h)?;
    let mut line = vec![0u32; dw];
    for y in 0..h {
        // Vertical step into `line`, scaled by 4 when it interpolates.
        let near = (y / fy).min(dh - 1);
        let row = &source[near * stride..][..dw];
        if fy == 2 {
            let far = if y % 2 == 0 {
                near.saturating_sub(1)
            } else {
                (near + 1).min(dh - 1)
            };
            let other = &source[far * stride..][..dw];
            for ((l, &a), &b) in line.iter_mut().zip(row).zip(other) {
                *l = 3 * u32::from(a) + u32::from(b);
            }
        } else {
            for (l, &a) in line.iter_mut().zip(row) {
                *l = u32::from(a);
            }
        }
        for (x, o) in out[y * w..][..w].iter_mut().enumerate() {
            let near = (x / fx).min(dw - 1);
            let value = if fx == 2 {
                let far = if x % 2 == 0 {
                    near.saturating_sub(1)
                } else {
                    (near + 1).min(dw - 1)
                };
                3 * line[near] + line[far]
            } else {
                line[near]
            };
            *o = match (fx == 2, fy == 2) {
                (true, true) => (value + 8 - (x % 2) as u32) >> 4,
                (true, false) => (value + 1 + (x % 2) as u32) >> 2,
                (false, true) => (value + 1 + (y % 2) as u32) >> 2,
                (false, false) => value,
            } as u16;
        }
    }
    Ok(out)
}

/// One interleaved scan of a lossless frame (T.81 H.2): full-size planes of
/// the values before the point transform is undone.
fn decode_lossless(
    engine: &Engine,
    frame: &Frame,
    tables: &Tables,
    selectors: &[(usize, usize)],
    predictor: u8,
    point: u32,
    data: &[u8],
) -> Result<Planes> {
    let (w, h) = (frame.width, frame.height);
    let count = frame.components.len();
    if count > 1 && frame.components.iter().any(|c| c.h != 1 || c.v != 1) {
        return refuse("lossless JPEG files with subsampled components are not supported");
    }
    if tables.restart > 0 && !tables.restart.is_multiple_of(w) {
        return refuse("a lossless restart interval must be a whole number of lines");
    }
    let interval = tables.restart / w;
    let mut coders = Vec::with_capacity(count);
    for &(dc, _) in selectors {
        coders.push(tables.dc[dc].as_ref().ok_or(BAD)?);
    }
    let mut planes = Planes {
        data: Vec::new(),
        stride: vec![w; count],
    };
    for _ in 0..count {
        planes.data.push(new_plane(w * h)?);
    }
    let mut bits = BitReader {
        data,
        pos: 0,
        acc: 0,
        held: 0,
        filler: 0,
    };
    let bound = 1i32 << (frame.precision - point);
    for r in 0..h {
        if r.is_multiple_of(64) {
            engine.check_cancel()?;
        }
        // A restart interval starts like the scan: no line above it.
        let restarted = interval > 0 && r > 0 && r.is_multiple_of(interval);
        if restarted {
            bits.restart(r / interval - 1)?;
        }
        let first = r == 0 || restarted;
        for c in 0..w {
            let i = r * w + c;
            for (plane, coder) in planes.data.iter_mut().zip(&coders) {
                let pred = if first {
                    if c == 0 {
                        bound / 2
                    } else {
                        i32::from(plane[i - 1])
                    }
                } else if c == 0 {
                    i32::from(plane[i - w])
                } else {
                    let (ra, rb, rc) = (
                        i32::from(plane[i - 1]),
                        i32::from(plane[i - w]),
                        i32::from(plane[i - w - 1]),
                    );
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
                let diff = match u32::from(coder.decode(&mut bits)?) {
                    16 => 32768,
                    size if size < 16 => bits.extend(size)?,
                    _ => return Err(BAD.into()),
                };
                // Modulo 2^16 (H.1.2.1); a sample over the precision is damage.
                let value = (pred + diff) & 0xFFFF;
                if value >= bound {
                    return Err(BAD.into());
                }
                plane[i] = value as u16;
            }
        }
    }
    bits.end()?;
    Ok(planes)
}

/// A decoded file: full-size row-major planes (gray or R, G, B).
struct Picture {
    width: usize,
    height: usize,
    precision: u32,
    planes: Vec<Vec<u16>>,
}

fn decode(engine: &Engine, bytes: &[u8]) -> Result<Picture> {
    let mut tables = Tables {
        quant: [None; 4],
        dc: [None, None, None, None],
        ac: [None, None, None, None],
        restart: 0,
        jfif: false,
        adobe: None,
    };
    let mut frame: Option<Frame> = None;
    let mut pos = 2;
    let (frame, selectors, parameters) = loop {
        let marker = next_marker(bytes, &mut pos).ok_or(BAD)?;
        match marker {
            0xD8 | 0xD9 => return Err(BAD.into()),
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let body = segment_body(bytes, &mut pos).ok_or(BAD)?;
        match marker {
            0xE0 if body.starts_with(b"JFIF\0") => tables.jfif = true,
            0xEE if body.starts_with(b"Adobe") && body.len() >= 12 => {
                tables.adobe = Some(body[11]);
            }
            0xDB => parse_quant(&mut tables, body).ok_or(BAD)?,
            0xC4 => parse_huffman(&mut tables, body).ok_or(BAD)?,
            0xDD => {
                let &[high, low] = body else {
                    return Err(BAD.into());
                };
                tables.restart = usize::from(u16::from_be_bytes([high, low]));
            }
            SOF1 | SOF3 if frame.is_none() => frame = Some(parse_frame(engine, marker, body)?),
            0xC0..=0xCF if !matches!(marker, 0xC8 | 0xCC) => return Err(BAD.into()),
            0xCC => return refuse("arithmetic coding is not supported"),
            0xDC => return refuse("the DNL marker is not supported"),
            0xDA => {
                let frame = frame.take().ok_or(BAD)?;
                let (selectors, parameters) = parse_scan(&frame, body)?;
                break (frame, selectors, parameters);
            }
            _ => {}
        }
    };
    let data = &bytes[pos..];
    let [start, end, approximation] = parameters;
    let count = frame.components.len();
    let (w, h) = (frame.width, frame.height);
    let mut planes = if frame.lossless {
        let point = u32::from(approximation & 15);
        if !(1..=7).contains(&start) || end != 0 || approximation >> 4 != 0 {
            return Err(BAD.into());
        }
        if point >= frame.precision {
            return Err(BAD.into());
        }
        let mut planes = decode_lossless(engine, &frame, &tables, &selectors, start, point, data)?;
        if point > 0 {
            for plane in &mut planes.data {
                for v in plane.iter_mut() {
                    *v <<= point;
                }
            }
        }
        planes.data
    } else {
        if start != 0 || end != 63 || approximation != 0 {
            return Err(BAD.into());
        }
        let planes = decode_sequential(engine, &frame, &tables, &selectors, data)?;
        engine.check_cancel()?;
        let single = count == 1;
        let hmax = frame.components.iter().map(|c| c.h).max().unwrap_or(1);
        let vmax = frame.components.iter().map(|c| c.v).max().unwrap_or(1);
        let mut full = Vec::with_capacity(count);
        for (k, component) in frame.components.iter().enumerate() {
            let (ch, cv, hmax, vmax) = if single {
                (1, 1, 1, 1)
            } else {
                (component.h, component.v, hmax, vmax)
            };
            if !hmax.is_multiple_of(ch) || !vmax.is_multiple_of(cv) {
                return refuse("fractional sampling ratios are not supported");
            }
            let stored = ((w * ch).div_ceil(hmax), (h * cv).div_ceil(vmax));
            full.push(upsample(
                &planes.data[k],
                planes.stride[k],
                stored,
                (hmax / ch, vmax / cv),
                w,
                h,
            )?);
        }
        full
    };
    if count == 3 {
        // Colour space as libjpeg documents its guess: JFIF means YCbCr, an
        // Adobe marker says it, else the component identifiers; lossless
        // data without a marker is taken as stored RGB.
        let ids = [
            frame.components[0].id,
            frame.components[1].id,
            frame.components[2].id,
        ];
        let ycc = if tables.jfif {
            true
        } else if let Some(transform) = tables.adobe {
            transform != 0
        } else {
            &ids != b"RGB" && !frame.lossless
        };
        if ycc {
            ycc_to_rgb(&mut planes, frame.precision);
        }
    }
    Ok(Picture {
        width: w,
        height: h,
        precision: frame.precision,
        planes,
    })
}

/// imread of a 12-bit sequential (SOF1) or a lossless (SOF3) JPEG: the image
/// (uint8 up to 8 bits per sample, else uint16, the stored values) and empty
/// colormap and alpha outputs. `None` for every other JPEG, which the
/// general decoder reads.
pub(super) fn read(engine: &Engine, bytes: &[u8], count: usize) -> Result<Option<Vec<Value>>> {
    if !matches!(first_frame(bytes), Some((SOF3, _) | (SOF1, 12))) {
        return Ok(None);
    }
    let picture = decode(engine, bytes)?;
    engine.check_cancel()?;
    let (h, w) = (picture.height, picture.width);
    let n = h * w;
    let mut data = vec![0.; n * picture.planes.len()];
    for (k, plane) in picture.planes.iter().enumerate() {
        let out = &mut data[k * n..(k + 1) * n];
        for r in 0..h {
            for c in 0..w {
                out[c * h + r] = f64::from(plane[r * w + c]);
            }
        }
    }
    let class = if picture.precision <= 8 {
        NumericClass::Uint8
    } else {
        NumericClass::Uint16
    };
    let image = Img {
        h,
        w,
        c: picture.planes.len(),
        kind: Kind::Typed(class),
        data,
    };
    let mut values = vec![super::image_basic::to_value(engine, image)?];
    while values.len() < count.min(3) {
        values.push(Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new())?));
    }
    Ok(Some(values))
}
