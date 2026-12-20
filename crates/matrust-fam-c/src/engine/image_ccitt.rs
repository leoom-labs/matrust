//! CCITT bilevel compression for TIFF files: the codec behind imwrite's
//! 'Compression' values 'ccitt', 'fax3' and 'fax4' and behind imread of such
//! files (called from image_basic::codecs; imfinfo reads the tags there).
//!
//! * Compression 2 ('ccitt'): ITU-T T.4 one-dimensional coding (Modified
//!   Huffman) as TIFF 6.0 section 10 stores it: no EOL, every row starts on a
//!   byte boundary.
//! * Compression 3 ('fax3'): ITU-T T.4 (Group 3). Written one-dimensional with
//!   an EOL before every row, no fill bits and no return-to-control (TIFF 6.0
//!   section 11, T4Options 0); read also with fill bits, two-dimensional rows
//!   (T4Options bit 0) and a trailing return-to-control.
//! * Compression 4 ('fax4'): ITU-T T.6 (Group 4): every row coded
//!   two-dimensionally, EOFB after the last row of each strip.
//!
//! Code tables: ITU-T T.4 (07/2003) Table 2 (terminating codes), Tables 3a and
//! 3b (make-up codes) and Table 4 (two-dimensional codes); the same codes are
//! Tables 1 to 3 of ITU-T T.6 (11/1988). A decoded 0 bit belongs to a white
//! run; PhotometricInterpretation says which bit value is white.
//! Reference: tool/refs/image/image_ccitt.py (Pillow + libtiff).
use super::image_basic::{Img, Kind};
use super::{Engine, Value};
use crate::{LogicalMatrix, Matrix, Result};
use std::sync::OnceLock;

/// The three CCITT schemes of TIFF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scheme {
    /// Compression 2: T.4 one-dimensional, byte-aligned rows.
    ModifiedHuffman,
    /// Compression 3: T.4 with EOL codes.
    Group3,
    /// Compression 4: T.6.
    Group4,
}

impl Scheme {
    fn tag(self) -> u16 {
        match self {
            Self::ModifiedHuffman => 2,
            Self::Group3 => 3,
            Self::Group4 => 4,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::ModifiedHuffman => "ccitt",
            Self::Group3 => "fax3",
            Self::Group4 => "fax4",
        }
    }
}

/// The scheme of an imwrite 'Compression' value (lower case).
pub(super) fn scheme(name: &str) -> Option<Scheme> {
    match name {
        "ccitt" => Some(Scheme::ModifiedHuffman),
        "fax3" => Some(Scheme::Group3),
        "fax4" => Some(Scheme::Group4),
        _ => None,
    }
}

// --------------------------------------------------------------- code tables

/// White run codes: the terminating codes of runs 0..=63, then the make-up
/// codes of runs 64, 128, ..., 1728 (T.4 Tables 2 and 3a).
const WHITE: [&str; 91] = [
    "00110101",
    "000111",
    "0111",
    "1000",
    "1011",
    "1100",
    "1110",
    "1111",
    "10011",
    "10100",
    "00111",
    "01000",
    "001000",
    "000011",
    "110100",
    "110101",
    "101010",
    "101011",
    "0100111",
    "0001100",
    "0001000",
    "0010111",
    "0000011",
    "0000100",
    "0101000",
    "0101011",
    "0010011",
    "0100100",
    "0011000",
    "00000010",
    "00000011",
    "00011010",
    "00011011",
    "00010010",
    "00010011",
    "00010100",
    "00010101",
    "00010110",
    "00010111",
    "00101000",
    "00101001",
    "00101010",
    "00101011",
    "00101100",
    "00101101",
    "00000100",
    "00000101",
    "00001010",
    "00001011",
    "01010010",
    "01010011",
    "01010100",
    "01010101",
    "00100100",
    "00100101",
    "01011000",
    "01011001",
    "01011010",
    "01011011",
    "01001010",
    "01001011",
    "00110010",
    "00110011",
    "00110100",
    // Make-up codes 64..=1728.
    "11011",
    "10010",
    "010111",
    "0110111",
    "00110110",
    "00110111",
    "01100100",
    "01100101",
    "01101000",
    "01100111",
    "011001100",
    "011001101",
    "011010010",
    "011010011",
    "011010100",
    "011010101",
    "011010110",
    "011010111",
    "011011000",
    "011011001",
    "011011010",
    "011011011",
    "010011000",
    "010011001",
    "010011010",
    "011000",
    "010011011",
];

/// Black run codes, laid out as `WHITE`.
const BLACK: [&str; 91] = [
    "0000110111",
    "010",
    "11",
    "10",
    "011",
    "0011",
    "0010",
    "00011",
    "000101",
    "000100",
    "0000100",
    "0000101",
    "0000111",
    "00000100",
    "00000111",
    "000011000",
    "0000010111",
    "0000011000",
    "0000001000",
    "00001100111",
    "00001101000",
    "00001101100",
    "00000110111",
    "00000101000",
    "00000010111",
    "00000011000",
    "000011001010",
    "000011001011",
    "000011001100",
    "000011001101",
    "000001101000",
    "000001101001",
    "000001101010",
    "000001101011",
    "000011010010",
    "000011010011",
    "000011010100",
    "000011010101",
    "000011010110",
    "000011010111",
    "000001101100",
    "000001101101",
    "000011011010",
    "000011011011",
    "000001010100",
    "000001010101",
    "000001010110",
    "000001010111",
    "000001100100",
    "000001100101",
    "000001010010",
    "000001010011",
    "000000100100",
    "000000110111",
    "000000111000",
    "000000100111",
    "000000101000",
    "000001011000",
    "000001011001",
    "000000101011",
    "000000101100",
    "000001011010",
    "000001100110",
    "000001100111",
    // Make-up codes 64..=1728.
    "0000001111",
    "000011001000",
    "000011001001",
    "000001011011",
    "000000110011",
    "000000110100",
    "000000110101",
    "0000001101100",
    "0000001101101",
    "0000001001010",
    "0000001001011",
    "0000001001100",
    "0000001001101",
    "0000001110010",
    "0000001110011",
    "0000001110100",
    "0000001110101",
    "0000001110110",
    "0000001110111",
    "0000001010010",
    "0000001010011",
    "0000001010100",
    "0000001010101",
    "0000001011010",
    "0000001011011",
    "0000001100100",
    "0000001100101",
];

/// Make-up codes of runs 1792, 1856, ..., 2560, shared by both colours
/// (T.4 Table 3b).
const EXTENDED: [&str; 13] = [
    "00000001000",
    "00000001100",
    "00000001101",
    "000000010010",
    "000000010011",
    "000000010100",
    "000000010101",
    "000000010110",
    "000000010111",
    "000000011100",
    "000000011101",
    "000000011110",
    "000000011111",
];

/// Vertical mode codes for a1 - b1 = -3..=3 (T.4 Table 4: VL3, VL2, VL1, V0,
/// VR1, VR2, VR3).
const VERTICAL: [(u32, u32); 7] = [
    (0b000_0010, 7),
    (0b00_0010, 6),
    (0b010, 3),
    (0b1, 1),
    (0b011, 3),
    (0b00_0011, 6),
    (0b000_0011, 7),
];
const PASS: (u32, u32) = (0b0001, 4);
const HORIZONTAL: (u32, u32) = (0b001, 3);
/// End of line: eleven 0 bits and a 1.
const EOL: (u32, u32) = (1, 12);

/// Longest run code (a black make-up code).
const MAX_CODE_BITS: u32 = 13;
/// Codes per colour: 64 terminating and 40 make-up (64 to 2560).
const CODES: usize = 104;
/// The largest make-up run.
const MAX_MAKE_UP: u32 = 2560;

struct Tables {
    /// Per colour (white, black): (code, bits) of runs 0..=63 at their own
    /// index and of the make-up run 64 k at 63 + k.
    encode: [[(u32, u32); CODES]; 2],
    /// Per colour, by the next `MAX_CODE_BITS` bits: (run, code bits); zero
    /// bits mark a bit pattern that starts no code.
    decode: [Vec<(u16, u8)>; 2],
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut encode = [[(0u32, 0u32); CODES]; 2];
        let mut decode = [
            vec![(0u16, 0u8); 1 << MAX_CODE_BITS],
            vec![(0u16, 0u8); 1 << MAX_CODE_BITS],
        ];
        for (colour, own) in [WHITE, BLACK].iter().enumerate() {
            for (index, text) in own.iter().chain(EXTENDED.iter()).enumerate() {
                let bits = text.len() as u32;
                let code = u32::from_str_radix(text, 2).expect("binary code text");
                let run = if index < 64 { index } else { (index - 63) * 64 };
                encode[colour][index] = (code, bits);
                let free = MAX_CODE_BITS - bits;
                for low in 0..1u32 << free {
                    let slot = &mut decode[colour][((code << free) | low) as usize];
                    debug_assert_eq!(slot.1, 0, "run codes are prefix-free");
                    *slot = (run as u16, bits as u8);
                }
            }
        }
        Tables { encode, decode }
    })
}

// ---------------------------------------------------------------------- bits

/// Bits written most significant first.
#[derive(Default)]
struct BitWriter {
    out: Vec<u8>,
    pending: u32,
    count: u32,
}

impl BitWriter {
    fn put(&mut self, (code, bits): (u32, u32)) {
        self.pending = (self.pending << bits) | code;
        self.count += bits;
        while self.count >= 8 {
            self.count -= 8;
            self.out.push((self.pending >> self.count) as u8);
        }
        self.pending &= (1 << self.count) - 1;
    }
    /// Zero bits up to the next byte boundary.
    fn align(&mut self) {
        if self.count > 0 {
            self.put((0, 8 - self.count));
        }
    }
    fn run(&mut self, tables: &Tables, white: bool, mut run: u32) {
        let codes = &tables.encode[usize::from(!white)];
        while run >= MAX_MAKE_UP {
            self.put(codes[CODES - 1]);
            run -= MAX_MAKE_UP;
        }
        if run >= 64 {
            self.put(codes[63 + (run / 64) as usize]);
            run %= 64;
        }
        self.put(codes[run as usize]);
    }
}

/// Bits read most significant first; bits past the end read as 0 and are
/// reported by `overrun`.
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

enum Mode {
    Pass,
    Horizontal,
    Vertical(i32),
}

impl BitReader<'_> {
    /// The next `bits` (1..=24) bits without consuming them.
    fn peek(&self, bits: u32) -> u32 {
        let at = self.pos >> 3;
        let word = match self.data.get(at..at + 4) {
            Some(four) => u32::from_be_bytes(four.try_into().expect("four bytes")),
            None => (0..4).fold(0, |word, k| {
                (word << 8) | u32::from(self.data.get(at + k).copied().unwrap_or(0))
            }),
        };
        (word << (self.pos & 7)) >> (32 - bits)
    }
    fn align(&mut self) {
        self.pos = (self.pos + 7) & !7;
    }
    fn overrun(&self) -> bool {
        self.pos > self.data.len() * 8
    }
    /// One run of a colour: make-up codes and the terminating code. `None`
    /// for a bit pattern that is no code or a run longer than `limit`.
    fn run(&mut self, tables: &Tables, white: bool, limit: u32) -> Option<u32> {
        let decode = &tables.decode[usize::from(!white)];
        let mut total = 0u32;
        loop {
            let (run, bits) = decode[self.peek(MAX_CODE_BITS) as usize];
            if bits == 0 {
                return None;
            }
            self.pos += usize::from(bits);
            total += u32::from(run);
            if total > limit {
                return None;
            }
            if run < 64 {
                return Some(total);
            }
        }
    }
    /// The next two-dimensional mode code; `None` for the uncompressed-mode
    /// extension and for anything that is no mode code.
    fn mode(&mut self) -> Option<Mode> {
        let v = self.peek(7);
        let (mode, bits) = if v >> 6 == 1 {
            (Mode::Vertical(0), 1)
        } else if v >> 4 == 0b011 {
            (Mode::Vertical(1), 3)
        } else if v >> 4 == 0b010 {
            (Mode::Vertical(-1), 3)
        } else if v >> 4 == 0b001 {
            (Mode::Horizontal, 3)
        } else if v >> 3 == 0b0001 {
            (Mode::Pass, 4)
        } else if v >> 1 == 0b00_0011 {
            (Mode::Vertical(2), 6)
        } else if v >> 1 == 0b00_0010 {
            (Mode::Vertical(-2), 6)
        } else if v == 0b000_0011 {
            (Mode::Vertical(3), 7)
        } else if v == 0b000_0010 {
            (Mode::Vertical(-3), 7)
        } else {
            return None;
        };
        self.pos += bits;
        Some(mode)
    }
    /// Moves just past the next EOL (eleven or more 0 bits and a 1). Fill
    /// bits and stray bits in front of it are skipped, as libtiff does.
    fn sync_eol(&mut self, engine: &Engine) -> Result<bool> {
        let end = self.data.len() * 8;
        let mut zeros = 0u32;
        let mut steps = 0usize;
        while self.pos < end {
            if steps.is_multiple_of(4096) {
                engine.check_cancel()?;
            }
            steps += 1;
            let bit = self.peek(1);
            self.pos += 1;
            if bit == 0 {
                zeros += 1;
            } else if zeros >= 11 {
                return Ok(true);
            } else {
                zeros = 0;
            }
        }
        Ok(false)
    }
}

// ---------------------------------------------------------------------- rows
//
// A row is the ascending list of its changing elements: the columns whose
// colour differs from the column before (white before the first column), so
// even entries start black runs and odd entries start white runs. Complete
// rows end with three `width` entries, the imaginary changing element after
// the last column, so the searches below need no bounds tests.

const SENTINELS: usize = 3;

/// b1 and b2 of T.4 section 4.2.1.1: the first changing element of the
/// reference row to the right of a0 whose colour is opposite to a0's, and the
/// changing element after it. `hint` carries the position along the row.
fn reference_pair(reference: &[u32], a0: i64, white: bool, hint: &mut usize) -> (u32, u32) {
    let mut k = hint.saturating_sub(1);
    while i64::from(reference[k]) <= a0 {
        k += 1;
    }
    if (k & 1 == 0) != white {
        k += 1;
    }
    *hint = k;
    (reference[k], reference[k + 1])
}

/// Records a colour change at column `x`; a second change at the same column
/// (a run of length 0) cancels the first.
fn mark(row: &mut Vec<u32>, x: u32, width: u32) {
    if x < width {
        if row.last() == Some(&x) {
            row.pop();
        } else {
            row.push(x);
        }
    }
}

fn encode_1d(out: &mut BitWriter, tables: &Tables, row: &[u32], width: u32) {
    let (mut x, mut white) = (0u32, true);
    for &change in row.iter().take_while(|&&c| c < width) {
        out.run(tables, white, change - x);
        x = change;
        white = !white;
    }
    out.run(tables, white, width - x);
}

/// T.4 section 4.2.1.3 / T.6 section 2.2.4: pass mode when b2 is left of a1,
/// vertical mode when a1 is within three columns of b1, else horizontal mode.
fn encode_2d(out: &mut BitWriter, tables: &Tables, row: &[u32], reference: &[u32], width: u32) {
    let (mut a0, mut next, mut hint) = (-1i64, 0usize, 0usize);
    while a0 < i64::from(width) {
        while i64::from(row[next]) <= a0 {
            next += 1;
        }
        let white = next & 1 == 0;
        let a1 = row[next];
        let (b1, b2) = reference_pair(reference, a0, white, &mut hint);
        if b2 < a1 {
            out.put(PASS);
            a0 = i64::from(b2);
            continue;
        }
        let offset = i64::from(a1) - i64::from(b1);
        if (-3..=3).contains(&offset) {
            out.put(VERTICAL[(offset + 3) as usize]);
            a0 = i64::from(a1);
        } else {
            let a2 = row[next + 1];
            out.put(HORIZONTAL);
            out.run(tables, white, a1 - a0.max(0) as u32);
            out.run(tables, !white, a2 - a1);
            a0 = i64::from(a2);
        }
    }
}

fn decode_1d(input: &mut BitReader, tables: &Tables, width: u32, row: &mut Vec<u32>) -> Option<()> {
    let (mut x, mut white) = (0u32, true);
    let max_runs = width.saturating_add(2);
    for _ in 0..max_runs {
        if input.overrun() {
            return None;
        }
        x += input.run(tables, white, width - x)?;
        if x == width {
            return Some(());
        }
        mark(row, x, width);
        white = !white;
    }
    None
}

fn decode_2d(
    input: &mut BitReader,
    tables: &Tables,
    width: u32,
    reference: &[u32],
    row: &mut Vec<u32>,
) -> Option<()> {
    let end = i64::from(width);
    let (mut a0, mut white, mut hint) = (-1i64, true, 0usize);
    let max_modes = width.saturating_mul(2).saturating_add(2);
    for _ in 0..max_modes {
        if a0 >= end {
            return Some(());
        }
        if input.overrun() {
            return None;
        }
        let (b1, b2) = reference_pair(reference, a0, white, &mut hint);
        match input.mode()? {
            Mode::Pass => a0 = i64::from(b2),
            Mode::Vertical(offset) => {
                let a1 = i64::from(b1) + i64::from(offset);
                if a1 < a0.max(0) || a1 > end {
                    return None;
                }
                mark(row, a1 as u32, width);
                a0 = a1;
                white = !white;
            }
            Mode::Horizontal => {
                let start = a0.max(0) as u32;
                let a1 = start + input.run(tables, white, width - start)?;
                let a2 = a1 + input.run(tables, !white, width - a1)?;
                mark(row, a1, width);
                mark(row, a2, width);
                a0 = i64::from(a2);
            }
        }
    }
    (a0 >= end).then_some(())
}

/// Decodes the `rows` rows of one strip, handing each row's changing
/// elements to `emit`. `Some(row)` names the first row that cannot be decoded.
fn decode_strip(
    engine: &Engine,
    data: &[u8],
    scheme: Scheme,
    two_dimensional: bool,
    width: u32,
    rows: usize,
    emit: &mut dyn FnMut(usize, &[u32]) -> Result<()>,
) -> Result<Option<usize>> {
    let tables = tables();
    let mut input = BitReader { data, pos: 0 };
    let mut reference = vec![width; SENTINELS];
    let mut row = Vec::new();
    for r in 0..rows {
        engine.check_cancel()?;
        row.clear();
        let decoded = match scheme {
            Scheme::ModifiedHuffman => {
                let decoded = decode_1d(&mut input, tables, width, &mut row);
                input.align();
                decoded
            }
            Scheme::Group3 => {
                if !input.sync_eol(engine)? {
                    return Ok(Some(r));
                }
                // After the EOL of a two-dimensional file: 1 = this row is
                // coded one-dimensionally, 0 = against the row above.
                let one_dimensional = !two_dimensional || {
                    let tag = input.peek(1);
                    input.pos += 1;
                    tag == 1
                };
                if one_dimensional {
                    decode_1d(&mut input, tables, width, &mut row)
                } else {
                    decode_2d(&mut input, tables, width, &reference, &mut row)
                }
            }
            Scheme::Group4 => decode_2d(&mut input, tables, width, &reference, &mut row),
        };
        if decoded.is_none() || input.overrun() {
            return Ok(Some(r));
        }
        emit(r, &row)?;
        row.extend([width; SENTINELS]);
        std::mem::swap(&mut reference, &mut row);
    }
    Ok(None)
}

// ------------------------------------------------------------------- imwrite

/// Optional tags of a written page.
pub(super) struct PageOptions<'a> {
    pub description: Option<&'a str>,
    pub resolution: Option<[f64; 2]>,
    pub rows_per_strip: Option<u32>,
}

/// TIFF field types.
const ASCII: u16 = 2;
const SHORT: u16 = 3;
const LONG: u16 = 4;
const RATIONAL: u16 = 5;

fn rational(v: f64) -> Vec<u8> {
    let (n, d) = if v.fract() == 0. && v <= f64::from(u32::MAX) {
        (v as u32, 1u32)
    } else {
        (
            (v * 10_000.).round().min(f64::from(u32::MAX)) as u32,
            10_000u32,
        )
    };
    [n.to_ne_bytes(), d.to_ne_bytes()].concat()
}

/// A complete one-page TIFF (native byte order, as the other TIFF writer) of
/// a binary image. True pixels are white: PhotometricInterpretation 0
/// (WhiteIsZero, the value TIFF 6.0 names as normal for these schemes), so
/// the white runs of the codes are the true pixels.
pub(super) fn write(
    engine: &Engine,
    img: &Img,
    scheme: Scheme,
    options: &PageOptions<'_>,
    limit: u64,
) -> Result<Vec<u8>> {
    if img.kind != Kind::Logical || img.c != 1 {
        return Err(format!(
            "imwrite: TIFF Compression '{}' is not supported for this image: 'ccitt', 'fax3' and 'fax4' are for binary images only (a 2-D logical array without a colormap)",
            scheme.name()
        ));
    }
    let (h, w) = (img.h, img.w);
    let width = u32::try_from(w).map_err(|_| "Image is too wide")?;
    let height = u32::try_from(h).map_err(|_| "Image is too tall")?;
    if w == 0 || h == 0 {
        return Err("Expected DATA to be nonempty.".into());
    }
    // Default strips of about 8 KB of pixels, as documented for imwrite.
    let rows_tag = options
        .rows_per_strip
        .unwrap_or_else(|| (8192 / w.div_ceil(8)).clamp(1, h) as u32);
    let rows_per_strip = (rows_tag as usize).clamp(1, h);
    let too_big = || format!("Output exceeds the {limit}-byte limit");
    let tables = tables();
    let mut out = BitWriter::default();
    let order: &[u8; 2] = if cfg!(target_endian = "little") {
        b"II"
    } else {
        b"MM"
    };
    out.out.extend_from_slice(order);
    out.out.extend_from_slice(&42u16.to_ne_bytes());
    out.out.extend_from_slice(&[0; 4]);
    let offset_of = |len: usize| u32::try_from(len).map_err(|_| "TIFF file exceeds 4 GiB");
    let (mut offsets, mut counts) = (Vec::new(), Vec::new());
    let mut reference = vec![width; SENTINELS];
    let mut row = Vec::new();
    for r in 0..h {
        if r.is_multiple_of(64) {
            engine.check_cancel()?;
            if out.out.len() as u64 > limit {
                return Err(too_big());
            }
        }
        if r.is_multiple_of(rows_per_strip) {
            // Strips start on a word boundary with an all-white reference row.
            if !out.out.len().is_multiple_of(2) {
                out.out.push(0);
            }
            offsets.extend_from_slice(&offset_of(out.out.len())?.to_ne_bytes());
            reference.clear();
            reference.extend([width; SENTINELS]);
        }
        row.clear();
        let mut white = true;
        for (c, column) in img.data.chunks_exact(h).enumerate() {
            if (column[r] != 0.) != white {
                row.push(c as u32);
                white = !white;
            }
        }
        row.extend([width; SENTINELS]);
        match scheme {
            Scheme::ModifiedHuffman => {
                encode_1d(&mut out, tables, &row, width);
                out.align();
            }
            Scheme::Group3 => {
                out.put(EOL);
                encode_1d(&mut out, tables, &row, width);
            }
            Scheme::Group4 => {
                encode_2d(&mut out, tables, &row, &reference, width);
                std::mem::swap(&mut reference, &mut row);
            }
        }
        if (r + 1).is_multiple_of(rows_per_strip) || r + 1 == h {
            if scheme == Scheme::Group4 {
                // EOFB: two EOL codes.
                out.put(EOL);
                out.put(EOL);
            }
            out.align();
            let start = u32::from_ne_bytes(
                offsets[offsets.len() - 4..]
                    .try_into()
                    .expect("four offset bytes"),
            );
            counts.extend_from_slice(&offset_of(out.out.len() - start as usize)?.to_ne_bytes());
        }
    }
    let mut file = out.out;
    let strips = (offsets.len() / 4) as u32;
    let short = |v: u16| v.to_ne_bytes().to_vec();
    let long = |v: u32| v.to_ne_bytes().to_vec();
    // Tags in ascending order: (tag, type, count, value bytes).
    let mut fields: Vec<(u16, u16, u32, Vec<u8>)> = vec![
        (256, LONG, 1, long(width)),
        (257, LONG, 1, long(height)),
        (258, SHORT, 1, short(1)),
        (259, SHORT, 1, short(scheme.tag())),
        (262, SHORT, 1, short(0)),
        (266, SHORT, 1, short(1)),
    ];
    if let Some(description) = options.description {
        // One byte per character (as imfinfo reads it), NUL-terminated.
        let mut bytes: Vec<u8> = description
            .chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
            .collect();
        bytes.push(0);
        fields.push((270, ASCII, offset_of(bytes.len())?, bytes));
    }
    // The documented default resolution is 72 (dots per inch).
    let [x_res, y_res] = options.resolution.unwrap_or([72., 72.]);
    fields.extend([
        (273, LONG, strips, offsets),
        (277, SHORT, 1, short(1)),
        (278, LONG, 1, long(rows_tag)),
        (279, LONG, strips, counts),
        (282, RATIONAL, 1, rational(x_res)),
        (283, RATIONAL, 1, rational(y_res)),
    ]);
    match scheme {
        Scheme::ModifiedHuffman => {}
        // T4Options 0: one-dimensional rows, no fill bits. T6Options 0.
        Scheme::Group3 => fields.push((292, LONG, 1, long(0))),
        Scheme::Group4 => fields.push((293, LONG, 1, long(0))),
    }
    fields.push((296, SHORT, 1, short(2)));
    let mut directory = Vec::with_capacity(6 + 12 * fields.len());
    directory.extend_from_slice(&(fields.len() as u16).to_ne_bytes());
    for (tag, kind, count, mut value) in fields {
        directory.extend_from_slice(&tag.to_ne_bytes());
        directory.extend_from_slice(&kind.to_ne_bytes());
        directory.extend_from_slice(&count.to_ne_bytes());
        if value.len() > 4 {
            if !file.len().is_multiple_of(2) {
                file.push(0);
            }
            directory.extend_from_slice(&offset_of(file.len())?.to_ne_bytes());
            file.append(&mut value);
        } else {
            value.resize(4, 0);
            directory.extend_from_slice(&value);
        }
    }
    directory.extend_from_slice(&[0; 4]);
    if !file.len().is_multiple_of(2) {
        file.push(0);
    }
    let at = offset_of(file.len())?;
    file[4..8].copy_from_slice(&at.to_ne_bytes());
    file.append(&mut directory);
    offset_of(file.len())?;
    if file.len() as u64 > limit {
        return Err(too_big());
    }
    Ok(file)
}

// -------------------------------------------------------------------- imread

/// The fields of a TIFF directory that describe CCITT data.
struct Directory {
    width: u32,
    height: u32,
    bits: u32,
    samples: u32,
    compression: u32,
    photometric: u32,
    fill_order: u32,
    rows_per_strip: u32,
    offsets: Vec<u32>,
    counts: Vec<u32>,
    t4_options: u32,
    t6_options: u32,
    tiled: bool,
}

/// The first directory of a classic TIFF; `None` when the bytes are not one
/// or a needed field cannot be read.
/// Strip offset/count entries read per directory (16 MiB each at most).
/// The tags are parsed for every TIFF imread sees, before the compression is
/// known; a page needing more strips fails as damaged.
const MAX_STRIP_ENTRIES: usize = 1 << 22;
/// Entries per directory (as the Tiff object); more is not a TIFF this reads.
const MAX_ENTRIES: usize = 4096;

fn first_directory(bytes: &[u8]) -> Option<Directory> {
    let little = match bytes.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    let ifd = u32_at(4)? as usize;
    let entries = usize::from(u16_at(ifd)?);
    if entries > MAX_ENTRIES {
        return None;
    }
    let mut d = Directory {
        width: 0,
        height: 0,
        bits: 1,
        samples: 1,
        compression: 1,
        photometric: 0,
        fill_order: 1,
        rows_per_strip: u32::MAX,
        offsets: Vec::new(),
        counts: Vec::new(),
        t4_options: 0,
        t6_options: 0,
        tiled: false,
    };
    // BYTE, SHORT or LONG values of the entry at `at`, up to `most` of them.
    let values = |at: usize, most: usize| -> Option<Vec<u32>> {
        let (kind, count) = (u16_at(at + 2)?, u32_at(at + 4)? as usize);
        let size = match kind {
            1 => 1,
            3 => 2,
            4 => 4,
            _ => return None,
        };
        let total = count.checked_mul(size)?;
        let base = if total <= 4 {
            at + 8
        } else {
            u32_at(at + 8)? as usize
        };
        if base.checked_add(total)? > bytes.len() {
            return None;
        }
        (0..count.min(most))
            .map(|k| match size {
                1 => bytes.get(base + k).map(|&b| u32::from(b)),
                2 => u16_at(base + 2 * k).map(u32::from),
                _ => u32_at(base + 4 * k),
            })
            .collect()
    };
    // A repeated tag: the last entry counts, as in the general decoder and
    // imfinfo. Strip lists are only checked in the loop and read once after it.
    let (mut offsets_at, mut counts_at) = (None, None);
    for e in 0..entries {
        let at = ifd.checked_add(2 + 12 * e)?;
        at.checked_add(12)?;
        // Tag, type and count are in the file.
        u32_at(at + 4)?;
        let first = || values(at, 1)?.first().copied();
        match u16_at(at)? {
            256 => d.width = first()?,
            257 => d.height = first()?,
            258 => d.bits = first()?,
            259 => d.compression = first()?,
            262 => d.photometric = first()?,
            266 => d.fill_order = first()?,
            273 => offsets_at = Some(values(at, 0).map(|_| at)?),
            277 => d.samples = first()?,
            278 => d.rows_per_strip = first()?,
            279 => counts_at = Some(values(at, 0).map(|_| at)?),
            292 => d.t4_options = first()?,
            293 => d.t6_options = first()?,
            322..=325 => d.tiled = true,
            _ => {}
        }
    }
    if let Some(at) = offsets_at {
        d.offsets = values(at, MAX_STRIP_ENTRIES)?;
    }
    if let Some(at) = counts_at {
        d.counts = values(at, MAX_STRIP_ENTRIES)?;
    }
    Some(d)
}

/// imread of a TIFF whose first page is CCITT-compressed: the binary image
/// (true = white) and empty colormap and alpha outputs. `None` for every
/// other TIFF, which the general decoder reads.
pub(super) fn read(engine: &Engine, bytes: &[u8], count: usize) -> Result<Option<Vec<Value>>> {
    const BAD: &str = "imread: cannot decode the TIFF file: it is truncated or damaged";
    let Some(d) = first_directory(bytes) else {
        return Ok(None);
    };
    let scheme = match d.compression {
        2 => Scheme::ModifiedHuffman,
        3 => Scheme::Group3,
        4 => Scheme::Group4,
        _ => return Ok(None),
    };
    let refuse = |what: &str| -> Result<Option<Vec<Value>>> {
        Err(format!("imread: cannot decode the TIFF file: {what}"))
    };
    if d.tiled {
        return refuse("tiled CCITT images are not supported");
    }
    if d.bits != 1 || d.samples != 1 {
        return refuse("CCITT compression needs 1-bit pixels with one sample");
    }
    if d.photometric > 1 {
        return refuse("CCITT data needs PhotometricInterpretation 0 or 1");
    }
    if !matches!(d.fill_order, 1 | 2) {
        return refuse("FillOrder must be 1 or 2");
    }
    let uncompressed = match scheme {
        Scheme::ModifiedHuffman => false,
        Scheme::Group3 => d.t4_options & 2 != 0,
        Scheme::Group4 => d.t6_options & 2 != 0,
    };
    if uncompressed {
        return refuse("the CCITT uncompressed mode is not supported");
    }
    let two_dimensional = scheme == Scheme::Group3 && d.t4_options & 1 != 0;
    let (w, h) = (d.width as usize, d.height as usize);
    if w == 0 || h == 0 {
        return Err("TIFF image has no pixels.".into());
    }
    let n = Matrix::checked_len(h, w)?;
    if n / 8 > super::limits::memory_units(&engine.limits) {
        return Err(super::limits::memory_error(
            &format!("imread: the {h}-by-{w} image"),
            &engine.limits,
        ));
    }
    if d.rows_per_strip == 0 {
        return Err(BAD.into());
    }
    let rows_per_strip = (d.rows_per_strip as usize).min(h);
    let strips = h.div_ceil(rows_per_strip);
    if d.offsets.len() < strips {
        return Err(BAD.into());
    }
    // PhotometricInterpretation 0: the 0 bits (white runs) are white = true.
    let white = u8::from(d.photometric == 0);
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact(n)
        .map_err(|_| "imread: unable to allocate the image")?;
    out.resize(n, white);
    for s in 0..strips {
        engine.check_cancel()?;
        let start = d.offsets[s] as usize;
        let data = match d.counts.get(s) {
            Some(&len) => bytes.get(start..start.saturating_add(len as usize)),
            // A single strip without StripByteCounts runs to the end of the file.
            None if strips == 1 => bytes.get(start..),
            None => None,
        }
        .ok_or(BAD)?;
        let reversed: Vec<u8>;
        let data = if d.fill_order == 2 {
            reversed = data.iter().map(|b| b.reverse_bits()).collect();
            &reversed[..]
        } else {
            data
        };
        let top = s * rows_per_strip;
        let rows = rows_per_strip.min(h - top);
        let mut emit = |r: usize, row: &[u32]| -> Result<()> {
            if r.is_multiple_of(64) {
                engine.check_cancel()?;
            }
            for run in row.chunks(2) {
                let stop = run.get(1).map_or(w, |&c| c as usize);
                for c in run[0] as usize..stop {
                    out[c * h + top + r] = 1 - white;
                }
            }
            Ok(())
        };
        if let Some(r) = decode_strip(
            engine,
            data,
            scheme,
            two_dimensional,
            d.width,
            rows,
            &mut emit,
        )? {
            return Err(format!(
                "imread: cannot decode the TIFF file: the CCITT data of row {} is damaged",
                top + r + 1
            ));
        }
    }
    let mut values = vec![Value::Logical(LogicalMatrix::from_column_vec(
        h,
        w,
        out,
        &engine.cancel,
    )?)];
    while values.len() < count.min(3) {
        values.push(Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new())?));
    }
    Ok(Some(values))
}
