//! Encapsulated DICOM pixel encoders (PS3.5 A.4, Annex G RLE, T.81 Annex H
//! JPEG Lossless Process 14 SV1, JPEG Baseline Process 1, JPEG 2000 Part 1).
//! Independent of Engine, UI and file publication.
use super::parser::TransferSyntax;
use crate::{
    Result,
    typed_array::{TypedArray, TypedData},
};

/// Transfer syntax selected for `dicomwrite`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WriteSyntax {
    Native(TransferSyntax),
    /// RLE Lossless (`1.2.840.10008.1.2.5`).
    Rle,
    /// JPEG Baseline Process 1 (`1.2.840.10008.1.2.4.50`), 8-bit unsigned lossy.
    JpegBaseline,
    /// JPEG Lossless Process 14 (`1.2.840.10008.1.2.4.57`), encoded with SV1.
    JpegLosslessP14,
    /// JPEG Lossless Process 14 Selection Value 1 (`1.2.840.10008.1.2.4.70`).
    JpegLosslessSv1,
    /// JPEG 2000 Part 1 Lossless Only (`1.2.840.10008.1.2.4.90`).
    Jpeg2000Lossless,
    /// JPEG 2000 Part 1 Lossy/Reversible (`1.2.840.10008.1.2.4.91`).
    Jpeg2000Lossy,
}

impl WriteSyntax {
    pub(crate) fn dataset_syntax(self) -> TransferSyntax {
        match self {
            Self::Native(s) => s,
            _ => TransferSyntax::ExplicitLittle,
        }
    }

    pub(crate) fn uid(self) -> &'static str {
        match self {
            Self::Native(TransferSyntax::ImplicitLittle) => "1.2.840.10008.1.2",
            Self::Native(TransferSyntax::ExplicitLittle) => "1.2.840.10008.1.2.1",
            Self::Native(TransferSyntax::ExplicitBig) => "1.2.840.10008.1.2.2",
            Self::Rle => "1.2.840.10008.1.2.5",
            Self::JpegBaseline => "1.2.840.10008.1.2.4.50",
            Self::JpegLosslessP14 => "1.2.840.10008.1.2.4.57",
            Self::JpegLosslessSv1 => "1.2.840.10008.1.2.4.70",
            Self::Jpeg2000Lossless => "1.2.840.10008.1.2.4.90",
            Self::Jpeg2000Lossy => "1.2.840.10008.1.2.4.91",
        }
    }

    pub(crate) fn is_encapsulated(self) -> bool {
        !matches!(self, Self::Native(_))
    }

    pub(crate) fn is_lossy(self) -> bool {
        matches!(self, Self::JpegBaseline | Self::Jpeg2000Lossy)
    }

    pub(crate) fn from_uid(uid: &str) -> Result<Self> {
        match uid {
            "1.2.840.10008.1.2" => Ok(Self::Native(TransferSyntax::ImplicitLittle)),
            "1.2.840.10008.1.2.1" => Ok(Self::Native(TransferSyntax::ExplicitLittle)),
            "1.2.840.10008.1.2.2" => Ok(Self::Native(TransferSyntax::ExplicitBig)),
            "1.2.840.10008.1.2.5" => Ok(Self::Rle),
            "1.2.840.10008.1.2.4.50" => Ok(Self::JpegBaseline),
            "1.2.840.10008.1.2.4.57" => Ok(Self::JpegLosslessP14),
            "1.2.840.10008.1.2.4.70" => Ok(Self::JpegLosslessSv1),
            "1.2.840.10008.1.2.4.90" => Ok(Self::Jpeg2000Lossless),
            "1.2.840.10008.1.2.4.91" => Ok(Self::Jpeg2000Lossy),
            _ => Err(format!(
                "dicomwrite: unsupported TransferSyntax UID '{uid}'"
            )),
        }
    }

    pub(crate) fn from_compression_mode(mode: &str) -> Result<Option<Self>> {
        match mode.to_ascii_lowercase().as_str() {
            "none" => Ok(None),
            "rle" => Ok(Some(Self::Rle)),
            "jpeg lossless" => Ok(Some(Self::JpegLosslessSv1)),
            "jpeg lossy" => Ok(Some(Self::JpegBaseline)),
            "jpeg2000 lossless" => Ok(Some(Self::Jpeg2000Lossless)),
            "jpeg2000 lossy" => Ok(Some(Self::Jpeg2000Lossy)),
            _ => Err(format!(
                "dicomwrite: CompressionMode '{mode}' is not supported; use 'None', 'RLE', 'JPEG lossless', 'JPEG lossy', 'JPEG2000 lossless' or 'JPEG2000 lossy'"
            )),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct FrameInfo {
    pub(crate) rows: usize,
    pub(crate) cols: usize,
    pub(crate) samples: usize,
    pub(crate) frames: usize,
    pub(crate) width: usize,
    pub(crate) signed: bool,
    pub(crate) bits_stored: u16,
}

/// Validate that the pixel geometry and bit depth are supported by `syntax`.
pub(crate) fn validate_pixel_compat(info: FrameInfo, syntax: WriteSyntax) -> Result<()> {
    match syntax {
        WriteSyntax::Native(_) | WriteSyntax::Rle => Ok(()),
        WriteSyntax::JpegBaseline => {
            if info.width != 1 || info.signed || info.bits_stored != 8 {
                return Err(
                    "dicomwrite: JPEG Baseline (lossy, 1.2.840.10008.1.2.4.50) requires unsigned 8-bit pixels (uint8 with BitsStored 8)"
                        .into(),
                );
            }
            #[cfg(not(feature = "plot-export"))]
            {
                return Err(
                    "dicomwrite: JPEG Baseline (lossy) encoding requires the plot-export feature"
                        .into(),
                );
            }
            #[cfg(feature = "plot-export")]
            Ok(())
        }
        WriteSyntax::JpegLosslessP14 | WriteSyntax::JpegLosslessSv1 => {
            if !(2..=16).contains(&info.bits_stored) {
                return Err("dicomwrite: JPEG Lossless requires BitsStored in 2..16".into());
            }
            Ok(())
        }
        WriteSyntax::Jpeg2000Lossless | WriteSyntax::Jpeg2000Lossy => {
            if info.signed {
                return Err(
                    "dicomwrite: JPEG 2000 encoding of signed pixels (int8/int16) is not supported yet; use RLE or JPEG lossless for signed images"
                        .into(),
                );
            }
            if !(1..=16).contains(&info.bits_stored) {
                return Err("dicomwrite: JPEG 2000 requires BitsStored in 1..16".into());
            }
            Ok(())
        }
    }
}

/// Conservative peak transient + output memory (bytes) for encapsulated
/// PixelData encoding and serialization (excluding input `pixels` and metadata).
pub(crate) fn encapsulated_peak_bytes(
    frames: usize,
    samples: usize,
    width: usize,
    payload: usize,
    syntax: WriteSyntax,
) -> Result<usize> {
    // Per-frame Vec<u8> descriptor + u32 offset in encode_encapsulated.
    let per_frame_desc = std::mem::size_of::<Vec<u8>>() + std::mem::size_of::<u32>();
    // Per-frame codec header floor (RLE 64B header + >=2B/segment; JPEG/J2K headers).
    let per_frame_codec = match syntax {
        WriteSyntax::Rle => 64usize
            .checked_add(
                samples
                    .checked_mul(width)
                    .and_then(|s| s.checked_mul(2))
                    .ok_or("dicomwrite: memory accounting overflow")?,
            )
            .ok_or("dicomwrite: memory accounting overflow")?,
        WriteSyntax::Native(_) => 0,
        _ => 128,
    };
    // Per-frame encapsulation framing: 4B BOT entry + 8B fragment item header.
    let per_frame_framing = 12usize;
    // Worst-case encoded pixel payload across all frames.
    let worst_encoded = match syntax {
        WriteSyntax::Rle => payload
            .checked_add(payload.div_ceil(128))
            .ok_or("dicomwrite: memory accounting overflow")?,
        WriteSyntax::Native(_) => payload,
        _ => payload
            .checked_add(payload.div_ceil(4))
            .ok_or("dicomwrite: memory accounting overflow")?,
    };
    let frames_codec = frames
        .checked_mul(per_frame_codec)
        .ok_or("dicomwrite: memory accounting overflow")?;
    let total_fragments = worst_encoded
        .checked_add(frames_codec)
        .ok_or("dicomwrite: memory accounting overflow")?;
    let frames_framing = frames
        .checked_mul(per_frame_framing)
        .ok_or("dicomwrite: memory accounting overflow")?;
    // Serialized encapsulated PixelData element: 28B headers + BOT + fragments.
    let enc_element = 28usize
        .checked_add(frames_framing)
        .and_then(|n| n.checked_add(total_fragments))
        .ok_or("dicomwrite: memory accounting overflow")?;
    // Peak A (encode_encapsulated): descriptors + fragments + enc_element.
    let desc_bytes = frames
        .checked_mul(per_frame_desc)
        .ok_or("dicomwrite: memory accounting overflow")?;
    let peak_encode = desc_bytes
        .checked_add(total_fragments)
        .and_then(|n| n.checked_add(enc_element))
        .ok_or("dicomwrite: memory accounting overflow")?;
    // Peak B (writer::encode_checked): enc_element + final serialized output copy.
    let peak_serialize = enc_element
        .checked_mul(2)
        .ok_or("dicomwrite: memory accounting overflow")?;
    Ok(peak_encode.max(peak_serialize))
}

/// Encode all frames and wrap in a complete PS3.5 A.4 encapsulated PixelData
/// element: `(7FE0,0010) OB 00 00 FFFFFFFF`, Basic Offset Table item, one
/// fragment item per frame (even-padded), and Sequence Delimitation Item.
pub(crate) fn encode_encapsulated(
    pixels: &TypedArray,
    info: FrameInfo,
    syntax: WriteSyntax,
    cap: usize,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    validate_pixel_compat(info, syntax)?;
    let min_enc_len = info
        .frames
        .checked_mul(12)
        .and_then(|n| n.checked_add(28))
        .ok_or("dicomwrite: encapsulated PixelData length overflow")?;
    if min_enc_len > cap {
        return Err("dicomwrite: encapsulated PixelData exceeds the 256 MiB file cap".into());
    }
    let mut fragments: Vec<Vec<u8>> = Vec::new();
    fragments
        .try_reserve_exact(info.frames)
        .map_err(|_| "dicomwrite: unable to allocate fragment list")?;
    let mut offsets: Vec<u32> = Vec::new();
    offsets
        .try_reserve_exact(info.frames)
        .map_err(|_| "dicomwrite: unable to allocate Basic Offset Table")?;
    let mut running_offset: usize = 0;

    for frame in 0..info.frames {
        checkpoint()?;
        let frag = match syntax {
            WriteSyntax::Rle => encode_rle_frame(pixels, info, frame, checkpoint)?,
            WriteSyntax::JpegLosslessP14 | WriteSyntax::JpegLosslessSv1 => {
                encode_jpeg_lossless_frame(pixels, info, frame, checkpoint)?
            }
            WriteSyntax::JpegBaseline => encode_jpeg_baseline_frame(pixels, info, frame)?,
            WriteSyntax::Jpeg2000Lossless => encode_j2k_frame(pixels, info, frame, false)?,
            WriteSyntax::Jpeg2000Lossy => encode_j2k_frame(pixels, info, frame, true)?,
            WriteSyntax::Native(_) => unreachable!("native syntax is not encapsulated"),
        };
        let off = u32::try_from(running_offset)
            .map_err(|_| "dicomwrite: Basic Offset Table offset overflow")?;
        offsets.push(off);
        let padded = frag
            .len()
            .checked_add(frag.len() % 2)
            .ok_or("dicomwrite: fragment length overflow")?;
        running_offset = running_offset
            .checked_add(8)
            .and_then(|n| n.checked_add(padded))
            .ok_or("dicomwrite: encapsulated PixelData length overflow")?;
        if running_offset > cap {
            return Err("dicomwrite: encapsulated PixelData exceeds the 256 MiB file cap".into());
        }
        fragments.push(frag);
    }

    // 12 (PixelData header) + 8 (BOT header) + 4*frames (BOT) + running_offset + 8 (SeqDelim)
    let bot_bytes = info
        .frames
        .checked_mul(4)
        .ok_or("dicomwrite: Basic Offset Table length overflow")?;
    let total_len = 12usize
        .checked_add(8)
        .and_then(|n| n.checked_add(bot_bytes))
        .and_then(|n| n.checked_add(running_offset))
        .and_then(|n| n.checked_add(8))
        .ok_or("dicomwrite: encapsulated PixelData length overflow")?;
    if total_len > cap {
        return Err("dicomwrite: encapsulated PixelData exceeds the 256 MiB file cap".into());
    }

    let mut out = Vec::new();
    out.try_reserve_exact(total_len)
        .map_err(|_| "dicomwrite: unable to allocate encapsulated PixelData buffer")?;

    // (7FE0,0010) OB 00 00 FFFFFFFF (undefined length)
    out.extend_from_slice(&[0xE0, 0x7F, 0x10, 0x00, b'O', b'B', 0x00, 0x00]);
    out.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());

    // Basic Offset Table item (FFFE,E000)
    out.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0]);
    out.extend_from_slice(&(bot_bytes as u32).to_le_bytes());
    for off in &offsets {
        out.extend_from_slice(&off.to_le_bytes());
    }

    // One fragment item per frame
    for frag in &fragments {
        checkpoint()?;
        let padded = frag.len() + (frag.len() % 2);
        out.extend_from_slice(&[0xFE, 0xFF, 0x00, 0xE0]);
        out.extend_from_slice(&(padded as u32).to_le_bytes());
        out.extend_from_slice(frag);
        if frag.len() % 2 == 1 {
            out.push(0);
        }
    }

    // Sequence Delimitation Item (FFFE,E0DD) length 0
    out.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
    debug_assert_eq!(out.len(), total_len);
    Ok(out)
}

/// Extract one raw unsigned 16-bit sample pattern at `(frame, sample, row, col)`.
#[inline]
fn raw_sample_u16(
    data: &TypedData,
    info: FrameInfo,
    frame: usize,
    sample: usize,
    row: usize,
    col: usize,
) -> u16 {
    let plane = info.rows * info.cols;
    let idx = (frame * info.samples + sample) * plane + col * info.rows + row;
    match data {
        TypedData::Uint8(v) => u16::from(v[idx]),
        TypedData::Int8(v) => u16::from(v[idx] as u8),
        TypedData::Uint16(v) => v[idx],
        TypedData::Int16(v) => v[idx] as u16,
        _ => 0,
    }
}

/// PS3.5 Annex G RLE Lossless encoder (one frame -> one RLE fragment).
/// Encodes each row separately with PackBits and pads each segment to even length.
fn encode_rle_frame(
    pixels: &TypedArray,
    info: FrameInfo,
    frame: usize,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    let num_segments = info.samples * info.width;
    if num_segments == 0 || num_segments > 15 {
        return Err("dicomwrite: RLE segment count out of range (1..15)".into());
    }
    let mut header = [0u32; 16];
    header[0] = num_segments as u32;
    let mut buf = vec![0u8; 64];
    let mut row_buf = vec![0u8; info.cols];
    let data = pixels.data();

    let mut seg_idx = 0usize;
    for sample in 0..info.samples {
        // PS3.5 G.2: MSB byte segment first, then LSB.
        for byte_pos in (0..info.width).rev() {
            let seg_start = buf.len();
            header[1 + seg_idx] =
                u32::try_from(seg_start).map_err(|_| "dicomwrite: RLE segment offset overflow")?;
            seg_idx += 1;

            let shift = byte_pos * 8;
            for row in 0..info.rows {
                if row.is_multiple_of(64) {
                    checkpoint()?;
                }
                for (col, slot) in row_buf.iter_mut().enumerate() {
                    let val = raw_sample_u16(data, info, frame, sample, row, col);
                    *slot = ((val >> shift) & 0xFF) as u8;
                }
                packbits_row(&row_buf, &mut buf);
            }
            // PS3.5 G.3.1: every segment has even length.
            if !(buf.len() - seg_start).is_multiple_of(2) {
                buf.push(0);
            }
        }
    }

    for (i, word) in header.iter().enumerate() {
        buf[4 * i..4 * i + 4].copy_from_slice(&word.to_le_bytes());
    }
    Ok(buf)
}

/// PS3.5 G.3.1 PackBits encoding of a single scanline.
fn packbits_row(row: &[u8], out: &mut Vec<u8>) {
    let n = row.len();
    let mut i = 0;
    while i < n {
        // Check for a replicate run of length >= 3 (or >= 2 at end of row).
        let mut run = 1;
        while i + run < n && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 3 {
            out.push((1i32 - run as i32) as i8 as u8);
            out.push(row[i]);
            i += run;
            continue;
        }
        // Accumulate a literal run of up to 128 bytes, stopping before a run >= 3.
        let lit_start = i;
        i += 1;
        while i < n && (i - lit_start) < 128 {
            if i + 2 < n && row[i] == row[i + 1] && row[i] == row[i + 2] {
                break;
            }
            i += 1;
        }
        let lit_len = i - lit_start;
        out.push((lit_len - 1) as u8);
        out.extend_from_slice(&row[lit_start..i]);
    }
}

/// Canonical 17-symbol Huffman table for JPEG Lossless categories 0..=16.
/// Kraft sum = 511/512 < 1, so no code is all-ones.
const JL_BITS: [u8; 16] = [0, 1, 3, 4, 2, 2, 2, 2, 1, 0, 0, 0, 0, 0, 0, 0];
const JL_VALS: [u8; 17] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
/// (code, length) for each category 0..=16, matching `JL_BITS`/`JL_VALS`.
const JL_CODES: [(u16, u8); 17] = [
    (0b00, 2),        // 0
    (0b010, 3),       // 1
    (0b011, 3),       // 2
    (0b100, 3),       // 3
    (0b1010, 4),      // 4
    (0b1011, 4),      // 5
    (0b1100, 4),      // 6
    (0b1101, 4),      // 7
    (0b11100, 5),     // 8
    (0b11101, 5),     // 9
    (0b111100, 6),    // 10
    (0b111101, 6),    // 11
    (0b1111100, 7),   // 12
    (0b1111101, 7),   // 13
    (0b11111100, 8),  // 14
    (0b11111101, 8),  // 15
    (0b111111100, 9), // 16
];

struct JpegBitWriter<'a> {
    out: &'a mut Vec<u8>,
    acc: u32,
    nbits: u8,
}

impl<'a> JpegBitWriter<'a> {
    fn new(out: &'a mut Vec<u8>) -> Self {
        Self {
            out,
            acc: 0,
            nbits: 0,
        }
    }

    #[inline]
    fn write_bits(&mut self, value: u32, count: u8) {
        if count == 0 {
            return;
        }
        self.acc = (self.acc << count) | (value & ((1u32 << count) - 1));
        self.nbits += count;
        while self.nbits >= 8 {
            self.nbits -= 8;
            let byte = ((self.acc >> self.nbits) & 0xFF) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0x00);
            }
        }
    }

    fn finish(mut self) {
        if self.nbits > 0 {
            let pad = 8 - self.nbits;
            let byte = (((self.acc << pad) | ((1u32 << pad) - 1)) & 0xFF) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0x00);
            }
            self.nbits = 0;
        }
    }
}

/// ITU-T T.81 Annex H JPEG Lossless Process 14 Selection Value 1 (SV1) encoder.
fn encode_jpeg_lossless_frame(
    pixels: &TypedArray,
    info: FrameInfo,
    frame: usize,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    let p = info.bits_stored as u8;
    let c = info.samples as u8;
    let rows = u16::try_from(info.rows).map_err(|_| "dicomwrite: Rows overflow")?;
    let cols = u16::try_from(info.cols).map_err(|_| "dicomwrite: Columns overflow")?;
    let mask: u16 = if p == 16 { 0xFFFF } else { (1u16 << p) - 1 };
    let init_pred: u16 = 1u16 << (p - 1);

    let mut out = Vec::new();
    let est = 64usize
        .checked_add(
            info.rows
                .checked_mul(info.cols)
                .and_then(|n| n.checked_mul(info.samples))
                .ok_or("dicomwrite: JPEG Lossless buffer size overflow")?,
        )
        .ok_or("dicomwrite: JPEG Lossless buffer size overflow")?;
    out.try_reserve_exact(est)
        .map_err(|_| "dicomwrite: unable to allocate JPEG Lossless output buffer")?;

    // SOI
    out.extend_from_slice(&[0xFF, 0xD8]);

    // SOF3 (Lossless Huffman)
    let sof_len = 8u16 + 3 * u16::from(c);
    out.extend_from_slice(&[0xFF, 0xC3]);
    out.extend_from_slice(&sof_len.to_be_bytes());
    out.push(p);
    out.extend_from_slice(&rows.to_be_bytes());
    out.extend_from_slice(&cols.to_be_bytes());
    out.push(c);
    for comp_id in 1..=c {
        out.extend_from_slice(&[comp_id, 0x11, 0x00]);
    }

    // DHT (DC table 0 covering categories 0..=16)
    let dht_len = (2 + 1 + JL_BITS.len() + JL_VALS.len()) as u16;
    out.extend_from_slice(&[0xFF, 0xC4]);
    out.extend_from_slice(&dht_len.to_be_bytes());
    out.push(0x00); // Tc=0, Th=0
    out.extend_from_slice(&JL_BITS);
    out.extend_from_slice(&JL_VALS);

    // SOS (single interleaved scan, Ss=1 SV1, Se=0, Ah=Al=0)
    let sos_len = 6u16 + 2 * u16::from(c);
    out.extend_from_slice(&[0xFF, 0xDA]);
    out.extend_from_slice(&sos_len.to_be_bytes());
    out.push(c);
    for comp_id in 1..=c {
        out.extend_from_slice(&[comp_id, 0x00]);
    }
    out.extend_from_slice(&[1, 0, 0]);

    let data = pixels.data();
    let mut bw = JpegBitWriter::new(&mut out);
    let mut prev_row_first = [init_pred; 3];
    let mut prev_pixel = [init_pred; 3];

    for row in 0..info.rows {
        for col in 0..info.cols {
            let pixel_idx = row * info.cols + col;
            if pixel_idx != 0 && pixel_idx.is_multiple_of(4096) {
                checkpoint()?;
            }
            for s in 0..info.samples {
                let x = raw_sample_u16(data, info, frame, s, row, col) & mask;
                let pred = if row == 0 && col == 0 {
                    init_pred
                } else if col == 0 {
                    prev_row_first[s]
                } else {
                    prev_pixel[s]
                };
                if col == 0 {
                    prev_row_first[s] = x;
                }
                prev_pixel[s] = x;

                let diff = x.wrapping_sub(pred) as i16;
                if diff == 0 {
                    let (code, len) = JL_CODES[0];
                    bw.write_bits(u32::from(code), len);
                } else if diff == i16::MIN {
                    let (code, len) = JL_CODES[16];
                    bw.write_bits(u32::from(code), len);
                } else if diff > 0 {
                    let mag = diff as u16;
                    let cat = (16 - mag.leading_zeros()) as usize;
                    let (code, len) = JL_CODES[cat];
                    bw.write_bits(u32::from(code), len);
                    bw.write_bits(u32::from(mag), cat as u8);
                } else {
                    let mag = (-diff) as u16;
                    let cat = (16 - mag.leading_zeros()) as usize;
                    let (code, len) = JL_CODES[cat];
                    bw.write_bits(u32::from(code), len);
                    let extra = ((1u32 << cat) - 1) - u32::from(mag);
                    bw.write_bits(extra, cat as u8);
                }
            }
        }
    }
    bw.finish();

    // EOI
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}

/// JPEG Baseline Process 1 (`1.2.840.10008.1.2.4.50`) via the `image` crate.
#[cfg(feature = "plot-export")]
fn encode_jpeg_baseline_frame(
    pixels: &TypedArray,
    info: FrameInfo,
    frame: usize,
) -> Result<Vec<u8>> {
    let TypedData::Uint8(v) = pixels.data() else {
        return Err(
            "dicomwrite: JPEG Baseline (lossy, 1.2.840.10008.1.2.4.50) requires uint8 pixels"
                .into(),
        );
    };
    let plane = info.rows * info.cols;
    let first = frame * info.samples * plane;
    let mut row_major = Vec::new();
    let total = plane
        .checked_mul(info.samples)
        .ok_or("dicomwrite: JPEG Baseline buffer size overflow")?;
    row_major
        .try_reserve_exact(total)
        .map_err(|_| "dicomwrite: unable to allocate JPEG Baseline row buffer")?;
    for row in 0..info.rows {
        for col in 0..info.cols {
            let cell = first + col * info.rows + row;
            for s in 0..info.samples {
                row_major.push(v[cell + s * plane]);
            }
        }
    }
    let color = if info.samples == 3 {
        image::ExtendedColorType::Rgb8
    } else {
        image::ExtendedColorType::L8
    };
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
    encoder
        .encode(&row_major, info.cols as u32, info.rows as u32, color)
        .map_err(|e| format!("dicomwrite: JPEG Baseline encoding failed: {e}"))?;
    Ok(out)
}

#[cfg(not(feature = "plot-export"))]
fn encode_jpeg_baseline_frame(
    _pixels: &TypedArray,
    _info: FrameInfo,
    _frame: usize,
) -> Result<Vec<u8>> {
    Err("dicomwrite: JPEG Baseline (lossy) encoding requires the plot-export feature".into())
}

/// JPEG 2000 Part 1 raw codestream (`1.2.840.10008.1.2.4.90` lossless / `.91` lossy)
/// via `openjp2`. Uses `tcp_mct = 0` so RGB stays `RGB` and grayscale stays `MONOCHROME1/2`.
fn encode_j2k_frame(
    pixels: &TypedArray,
    info: FrameInfo,
    frame: usize,
    lossy: bool,
) -> Result<Vec<u8>> {
    let plane = info.rows * info.cols;
    let first = frame * info.samples * plane;
    let data = pixels.data();
    let mask_u = if info.bits_stored == 16 {
        0xFFFFu32
    } else {
        (1u32 << info.bits_stored) - 1
    };
    let sign_shift = 32 - u32::from(info.bits_stored);

    let mut comps = Vec::with_capacity(info.samples);
    for s in 0..info.samples {
        let mut comp_data = Vec::new();
        comp_data
            .try_reserve_exact(plane)
            .map_err(|_| "dicomwrite: unable to allocate JPEG 2000 component buffer")?;
        for row in 0..info.rows {
            for col in 0..info.cols {
                let idx = first + s * plane + col * info.rows + row;
                let sample = match data {
                    TypedData::Uint8(v) => (u32::from(v[idx]) & mask_u) as i32,
                    TypedData::Int8(v) => {
                        let raw = i32::from(v[idx]);
                        (raw << sign_shift) >> sign_shift
                    }
                    TypedData::Uint16(v) => (u32::from(v[idx]) & mask_u) as i32,
                    TypedData::Int16(v) => {
                        let raw = i32::from(v[idx]);
                        (raw << sign_shift) >> sign_shift
                    }
                    _ => return Err("dicomwrite: unsupported pixel storage for JPEG 2000".into()),
                };
                comp_data.push(sample);
            }
        }
        comps.push(openjp2::CoreImageComp {
            dx: 1,
            dy: 1,
            w: info.cols as u32,
            h: info.rows as u32,
            x0: 0,
            y0: 0,
            prec: u32::from(info.bits_stored),
            bpp: u32::from(info.bits_stored),
            sgnd: u32::from(info.signed),
            resno_decoded: 0,
            factor: 0,
            alpha: 0,
            data: comp_data,
        });
    }

    let core = openjp2::CoreImage {
        x0: 0,
        y0: 0,
        x1: info.cols as u32,
        y1: info.rows as u32,
        numcomps: info.samples as u32,
        color_space: if info.samples == 3 {
            openjp2::ColorSpace::Srgb
        } else {
            openjp2::ColorSpace::Gray
        },
        comps,
        icc_profile_buf: Vec::new(),
        icc_profile_is_cielab: false,
    };

    let min_dim = info.rows.min(info.cols).max(1);
    let num_res = (min_dim.ilog2() + 1).clamp(1, 6);
    let mut params = openjp2::EncodeParameters::new()
        .irreversible(lossy)
        .num_resolutions(num_res);
    if lossy {
        params = params.layer_rate(5.0);
    }
    params.low_level().tcp_mct = 0;

    openjp2::Image::from_core_image(core)
        .encode(params)
        .map_err(|e| format!("dicomwrite: JPEG 2000 encoding failed: {e}"))
}
