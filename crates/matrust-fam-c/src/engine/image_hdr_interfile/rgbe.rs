//! Radiance RGBE (.hdr/.pic) codec, written from the Radiance file-format description
//! (G. Ward, "Real Pixels", Graphics Gems II, 1991; Radiance `refer/filefmts.pdf`).
//! Pixel conversion follows the public rgbe.c convention (B. Walter, also used by OpenCV):
//! decode `value = mantissa * 2^(exponent - 136)`, encode `mantissa = floor(value * m * 256 / v)`
//! with `v = max(r, g, b) = m * 2^e`, `0.5 <= m < 1`. No engine state: plain byte work.
use crate::Result;

/// Largest header we read before the resolution line (bounded text scan).
const MAX_HEADER: usize = 64 * 1024;
/// New-style run-length scanlines exist only for widths in this range.
const RLE_MIN: usize = 8;
const RLE_MAX: usize = 0x7fff;

/// Decoded image: rows-by-cols, column-major planes R, G, B (`3 * rows * cols` values).
pub(super) struct Decoded {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<f32>,
}

#[derive(Clone, Copy)]
struct Axis {
    /// 'X' or 'Y'.
    name: u8,
    plus: bool,
    len: usize,
}

/// Parsed Radiance header: scanline orientation axes and offset of the first scanline byte.
#[derive(Clone, Copy)]
pub(super) struct Header {
    major: Axis,
    minor: Axis,
    offset: usize,
}

impl Header {
    pub(super) fn dims(&self) -> (usize, usize) {
        if self.major.name == b'Y' {
            (self.major.len, self.minor.len)
        } else {
            (self.minor.len, self.major.len)
        }
    }
}

fn next_line<'a>(bytes: &'a [u8], pos: &mut usize) -> Result<std::borrow::Cow<'a, str>> {
    let rest = &bytes[*pos..bytes.len().min(MAX_HEADER)];
    let Some(end) = rest.iter().position(|&b| b == b'\n') else {
        return Err("hdrread: the Radiance header is truncated or too long".into());
    };
    *pos += end + 1;
    let mut slice = &rest[..end];
    while slice.last() == Some(&b'\r') {
        slice = &slice[..slice.len() - 1];
    }
    Ok(String::from_utf8_lossy(slice))
}

/// The header lines before the blank line, then the resolution string.
pub(super) fn parse_header(bytes: &[u8]) -> Result<Header> {
    if !bytes.starts_with(b"#?") {
        return Err("hdrread: not a Radiance RGBE file (the file must start with '#?')".into());
    }
    let mut pos = 0;
    next_line(bytes, &mut pos)?; // program identifier ("#?RADIANCE", "#?RGBE", ...)
    loop {
        let text = next_line(bytes, &mut pos)?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(format) = trimmed.strip_prefix("FORMAT=") {
            match format.trim() {
                "32-bit_rle_rgbe" => {}
                "32-bit_rle_xyze" => {
                    return Err("hdrread: XYZE files (FORMAT=32-bit_rle_xyze) are not supported; only RGBE files can be read".into());
                }
                other => {
                    return Err(format!(
                        "hdrread: unsupported pixel format '{}'; expected FORMAT=32-bit_rle_rgbe",
                        clip(other)
                    ));
                }
            }
        }
        // EXPOSURE, GAMMA, PRIMARIES, VIEW, comments and commands are not applied.
    }
    let resolution = next_line(bytes, &mut pos)?;
    let mut tokens = resolution.split_whitespace();
    let bad = || {
        format!(
            "hdrread: invalid resolution line '{}'; expected e.g. '-Y 480 +X 640'",
            clip(&resolution)
        )
    };
    let (Some(s1), Some(n1), Some(s2), Some(n2), None) = (
        tokens.next(),
        tokens.next(),
        tokens.next(),
        tokens.next(),
        tokens.next(),
    ) else {
        return Err(bad());
    };
    let axis = |sign: &str, n: &str| -> Option<Axis> {
        let b = sign.as_bytes();
        if b.len() != 2 || !matches!(b[0], b'+' | b'-') || !matches!(b[1], b'X' | b'Y') {
            return None;
        }
        let len = n.parse::<usize>().ok().filter(|&n| n > 0)?;
        Some(Axis {
            name: b[1],
            plus: b[0] == b'+',
            len,
        })
    };
    let (Some(major), Some(minor)) = (axis(s1, n1), axis(s2, n2)) else {
        return Err(bad());
    };
    if major.name == minor.name {
        return Err(bad());
    }
    Ok(Header {
        major,
        minor,
        offset: pos,
    })
}

fn clip(s: &str) -> String {
    match s.char_indices().nth(48) {
        Some((at, _)) => format!("{}...", &s[..at]),
        None => s.into(),
    }
}

const SHORT: &str = "hdrread: the file ends before the last scanline (truncated or corrupt data)";

/// Exact powers `2^(e - 136)` for RGBE exponent bytes `e = 1..=255` (`0.0` for `e = 0`).
const EXP_TABLE: [f64; 256] = {
    let mut t = [0.0f64; 256];
    let mut e = 1usize;
    while e < 256 {
        // IEEE-754 f64 biased exponent: (e - 136) + 1023 = e + 887 (all normal: 888..=1142).
        t[e] = f64::from_bits(((e as u64) + 887) << 52);
        e += 1;
    }
    t
};

/// One scanline of `len` pixels into four contiguous planar slices (`r`, `g`, `b`, `e`);
/// returns the next offset in `bytes`.
fn scanline_planar(
    bytes: &[u8],
    mut pos: usize,
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
    e: &mut [u8],
) -> Result<usize> {
    let len = r.len();
    if (RLE_MIN..=RLE_MAX).contains(&len)
        && bytes.len() >= pos + 4
        && bytes[pos] == 2
        && bytes[pos + 1] == 2
        && bytes[pos + 2] & 0x80 == 0
    {
        let width = (usize::from(bytes[pos + 2]) << 8) | usize::from(bytes[pos + 3]);
        if width != len {
            return Err(format!(
                "hdrread: run-length scanline width {width} does not match the image width {len}"
            ));
        }
        pos += 4;
        for plane in [r, g, b, e] {
            let mut i = 0;
            while i < len {
                let code = usize::from(*bytes.get(pos).ok_or(SHORT)?);
                pos += 1;
                if code > 128 {
                    let count = code - 128;
                    if i + count > len {
                        return Err(
                            "hdrread: a run-length run passes the end of its scanline".into()
                        );
                    }
                    let value = *bytes.get(pos).ok_or(SHORT)?;
                    pos += 1;
                    plane[i..i + count].fill(value);
                    i += count;
                } else {
                    if code == 0 || i + code > len {
                        return Err("hdrread: invalid run-length literal count".into());
                    }
                    let src = bytes.get(pos..pos + code).ok_or(SHORT)?;
                    plane[i..i + code].copy_from_slice(src);
                    pos += code;
                    i += code;
                }
            }
        }
        return Ok(pos);
    }
    // Flat pixels with old-style runs: (1,1,1,n) repeats the previous pixel n << shift times.
    let mut i = 0;
    let mut shift = 0u32;
    while i < len {
        let p = bytes.get(pos..pos + 4).ok_or(SHORT)?;
        pos += 4;
        if p[0] == 1 && p[1] == 1 && p[2] == 1 {
            if i == 0 {
                return Err("hdrread: an old-style run starts a scanline".into());
            }
            let count = usize::from(p[3])
                .checked_shl(shift)
                .filter(|_| shift < 32)
                .ok_or("hdrread: an old-style run is too long")?;
            if i + count > len {
                return Err("hdrread: an old-style run passes the end of its scanline".into());
            }
            let (pr, pg, pb, pe) = (r[i - 1], g[i - 1], b[i - 1], e[i - 1]);
            r[i..i + count].fill(pr);
            g[i..i + count].fill(pg);
            b[i..i + count].fill(pb);
            e[i..i + count].fill(pe);
            i += count;
            shift += 8;
        } else {
            r[i] = p[0];
            g[i] = p[1];
            b[i] = p[2];
            e[i] = p[3];
            i += 1;
            shift = 0;
        }
    }
    Ok(pos)
}

/// RGBE pixel to linear floats (exponent 0 is black).
#[cfg(test)]
#[inline]
pub(super) fn to_float(p: [u8; 4]) -> [f32; 3] {
    let f = EXP_TABLE[usize::from(p[3])];
    [
        (f64::from(p[0]) * f) as f32,
        (f64::from(p[1]) * f) as f32,
        (f64::from(p[2]) * f) as f32,
    ]
}

/// Decode using a pre-parsed header. `check` runs between scanlines (cancellation).
pub(super) fn decode_with_header(
    bytes: &[u8],
    header: &Header,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Decoded> {
    let (major, minor, mut pos) = (header.major, header.minor, header.offset);
    let (rows, cols) = header.dims();
    let n = rows
        .checked_mul(cols)
        .ok_or("hdrread: image size overflows")?;
    let total = n.checked_mul(3).ok_or("hdrread: image size overflows")?;
    let mut data = Vec::new();
    data.try_reserve_exact(total)
        .map_err(|_| "hdrread: unable to allocate the image buffer".to_owned())?;
    data.resize(total, 0f32);
    let (r_out, rest) = data.split_at_mut(n);
    let (g_out, b_out) = rest.split_at_mut(n);
    if major.name == b'X' {
        // Scanlines are columns: direct contiguous writes into column-major planes.
        let major_forward = major.plus;
        let minor_forward = !minor.plus;
        let mut line = vec![0u8; rows.checked_mul(4).ok_or("hdrread: image size overflows")?];
        for s in 0..cols {
            if s.is_multiple_of(64) {
                check()?;
            }
            let (sr, rest) = line.split_at_mut(rows);
            let (sg, rest) = rest.split_at_mut(rows);
            let (sb, se) = rest.split_at_mut(rows);
            pos = scanline_planar(bytes, pos, sr, sg, sb, se)?;
            let c = if major_forward { s } else { cols - 1 - s };
            let base = c * rows;
            let rc = &mut r_out[base..base + rows];
            let gc = &mut g_out[base..base + rows];
            let bc = &mut b_out[base..base + rows];
            if minor_forward {
                for p in 0..rows {
                    let f = EXP_TABLE[usize::from(se[p])];
                    rc[p] = (f64::from(sr[p]) * f) as f32;
                    gc[p] = (f64::from(sg[p]) * f) as f32;
                    bc[p] = (f64::from(sb[p]) * f) as f32;
                }
            } else {
                for p in 0..rows {
                    let f = EXP_TABLE[usize::from(se[p])];
                    let r_idx = rows - 1 - p;
                    rc[r_idx] = (f64::from(sr[p]) * f) as f32;
                    gc[r_idx] = (f64::from(sg[p]) * f) as f32;
                    bc[r_idx] = (f64::from(sb[p]) * f) as f32;
                }
            }
        }
    } else {
        // Scanlines are rows: decode small strips (<= ~256 KiB) and transpose into contiguous
        // column slices to avoid stride-`rows` cache-line and 4 KiB aliasing misses.
        let major_forward = !major.plus;
        let minor_forward = minor.plus;
        let strip = (65_536 / cols.max(1)).clamp(1, 16);
        let stride = if cols.is_multiple_of(64) {
            cols + 16
        } else {
            cols
        };
        let row_bytes = stride
            .checked_mul(4)
            .ok_or("hdrread: image size overflows")?;
        let mut buf = vec![
            0u8;
            strip
                .checked_mul(row_bytes)
                .ok_or("hdrread: image size overflows")?
        ];
        let mut s0 = 0;
        while s0 < rows {
            let count = (rows - s0).min(strip);
            for k in 0..count {
                if (s0 + k).is_multiple_of(64) {
                    check()?;
                }
                let row_buf = &mut buf[k * row_bytes..(k + 1) * row_bytes];
                let (sr, rest) = row_buf.split_at_mut(stride);
                let (sg, rest) = rest.split_at_mut(stride);
                let (sb, se) = rest.split_at_mut(stride);
                pos = scanline_planar(
                    bytes,
                    pos,
                    &mut sr[..cols],
                    &mut sg[..cols],
                    &mut sb[..cols],
                    &mut se[..cols],
                )?;
            }
            if major_forward {
                for p in 0..cols {
                    let c = if minor_forward { p } else { cols - 1 - p };
                    let col_base = c * rows + s0;
                    let rc = &mut r_out[col_base..col_base + count];
                    let gc = &mut g_out[col_base..col_base + count];
                    let bc = &mut b_out[col_base..col_base + count];
                    for k in 0..count {
                        let off = k * row_bytes + p;
                        let f = EXP_TABLE[usize::from(buf[off + 3 * stride])];
                        rc[k] = (f64::from(buf[off]) * f) as f32;
                        gc[k] = (f64::from(buf[off + stride]) * f) as f32;
                        bc[k] = (f64::from(buf[off + 2 * stride]) * f) as f32;
                    }
                }
            } else {
                let r_start = rows - s0 - count;
                for p in 0..cols {
                    let c = if minor_forward { p } else { cols - 1 - p };
                    let col_base = c * rows + r_start;
                    let rc = &mut r_out[col_base..col_base + count];
                    let gc = &mut g_out[col_base..col_base + count];
                    let bc = &mut b_out[col_base..col_base + count];
                    for k in 0..count {
                        let off = k * row_bytes + p;
                        let f = EXP_TABLE[usize::from(buf[off + 3 * stride])];
                        let dst_k = count - 1 - k;
                        rc[dst_k] = (f64::from(buf[off]) * f) as f32;
                        gc[dst_k] = (f64::from(buf[off + stride]) * f) as f32;
                        bc[dst_k] = (f64::from(buf[off + 2 * stride]) * f) as f32;
                    }
                }
            }
            s0 += count;
        }
    }
    Ok(Decoded { rows, cols, data })
}

#[cfg(test)]
pub(super) fn decode(bytes: &[u8], check: &mut dyn FnMut() -> Result<()>) -> Result<Decoded> {
    let header = parse_header(bytes)?;
    decode_with_header(bytes, &header, check)
}

/// `frexp` for finite positive values: (m, e) with v = m * 2^e and 0.5 <= m < 1.
#[cfg(test)]
fn frexp(v: f64) -> (f64, i32) {
    let bits = v.to_bits();
    let raw = ((bits >> 52) & 0x7ff) as i32;
    if raw == 0 {
        // Subnormal: scale into the normal range first.
        let (m, e) = frexp(v * 2f64.powi(64));
        return (m, e - 64);
    }
    let e = raw - 1022;
    let m = f64::from_bits((bits & !(0x7ffu64 << 52)) | (1022u64 << 52));
    (m, e)
}

/// Largest value an RGBE exponent byte can hold (2^127).
pub(super) const MAX_VALUE: f64 = 1.701_411_834_604_692_3e38;

/// Linear RGB to an RGBE pixel; values must be finite, >= 0 and < 2^127.
#[inline]
pub(super) fn to_rgbe(rgb: [f64; 3]) -> [u8; 4] {
    let v = rgb[0].max(rgb[1]).max(rgb[2]);
    if v < 1e-32 {
        return [0; 4];
    }
    // For finite 1e-32 <= v < 2^127, v is a normal f64 (raw exponent in 916..=1149).
    // With v = m * 2^e (0.5 <= m < 1, e = raw - 1022), m * 256 / v = 2^(8 - e),
    // whose exact biased f64 exponent is 1023 + (8 - (raw - 1022)) = 2053 - raw.
    let raw = (v.to_bits() >> 52) & 0x7ff;
    let scale = f64::from_bits((2053 - raw) << 52);
    let exp = (raw - 894) as u8;
    [
        (rgb[0] * scale) as u8,
        (rgb[1] * scale) as u8,
        (rgb[2] * scale) as u8,
        exp,
    ]
}

#[inline]
fn is_run4(src: &[u8], i: usize) -> bool {
    i + 3 < src.len() && src[i] == src[i + 1] && src[i] == src[i + 2] && src[i] == src[i + 3]
}

/// One component of a new-style scanline: runs of >= 4 equal bytes as (128 + n, byte),
/// everything else as literal blocks (n, bytes...), n <= 127 for runs and <= 128 for literals.
fn rle_component(src: &[u8], out: &mut Vec<u8>) {
    let len = src.len();
    let mut i = 0;
    while i < len {
        if is_run4(src, i) {
            let b = src[i];
            let max_n = (len - i).min(127);
            let mut n = 4;
            while n < max_n && src[i + n] == b {
                n += 1;
            }
            out.push(128 + n as u8);
            out.push(b);
            i += n;
        } else {
            let start = i;
            i += 1;
            let limit = len.min(start + 128);
            while i < limit && !is_run4(src, i) {
                i += 1;
            }
            out.push((i - start) as u8);
            out.extend_from_slice(&src[start..i]);
        }
    }
}

/// Encode column-major planar R, G, B data (`3 * rows * cols` elements).
/// Widths 8..=32767 use new-style run-length scanlines; other widths are written flat.
pub(super) fn encode_col_major<T: Into<f64> + Copy>(
    rows: usize,
    cols: usize,
    data: &[T],
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    let header = format!(
        "#?RADIANCE\n# Made with MatRust hdrwrite\nFORMAT=32-bit_rle_rgbe\n\n-Y {rows} +X {cols}\n"
    );
    let mut out = header.into_bytes();
    let n = rows * cols;
    let (r_plane, rest) = data.split_at(n);
    let (g_plane, b_plane) = rest.split_at(n);
    let rle = (RLE_MIN..=RLE_MAX).contains(&cols);
    if !rle {
        out.try_reserve_exact(n.saturating_mul(4))
            .map_err(|_| "hdrwrite: unable to allocate the output buffer".to_owned())?;
        for r in 0..rows {
            if r.is_multiple_of(64) {
                check()?;
            }
            for c in 0..cols {
                let at = c * rows + r;
                out.extend_from_slice(&to_rgbe([
                    r_plane[at].into(),
                    g_plane[at].into(),
                    b_plane[at].into(),
                ]));
            }
        }
        return Ok(out);
    }
    let _ = out.try_reserve(n.min(16 * 1024 * 1024));
    // Strip-transpose rows from column-major input for sequential cache-line reads.
    let strip = (65_536 / cols.max(1)).clamp(1, 16);
    let stride = if cols.is_multiple_of(64) {
        cols + 16
    } else {
        cols
    };
    let row_bytes = stride * 4;
    let mut buf = vec![0u8; strip * row_bytes];
    let marker = [2, 2, (cols >> 8) as u8, (cols & 0xff) as u8];
    let mut r0 = 0;
    while r0 < rows {
        check()?;
        let count = (rows - r0).min(strip);
        for c in 0..cols {
            let col_base = c * rows + r0;
            let rc = &r_plane[col_base..col_base + count];
            let gc = &g_plane[col_base..col_base + count];
            let bc = &b_plane[col_base..col_base + count];
            for k in 0..count {
                let p = to_rgbe([rc[k].into(), gc[k].into(), bc[k].into()]);
                let off = k * row_bytes + c;
                buf[off] = p[0];
                buf[off + stride] = p[1];
                buf[off + 2 * stride] = p[2];
                buf[off + 3 * stride] = p[3];
            }
        }
        for k in 0..count {
            out.extend_from_slice(&marker);
            let row_off = k * row_bytes;
            rle_component(&buf[row_off..row_off + cols], &mut out);
            rle_component(&buf[row_off + stride..row_off + stride + cols], &mut out);
            rle_component(
                &buf[row_off + 2 * stride..row_off + 2 * stride + cols],
                &mut out,
            );
            rle_component(
                &buf[row_off + 3 * stride..row_off + 3 * stride + cols],
                &mut out,
            );
        }
        r0 += count;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> Result<()> {
        Ok(())
    }

    #[test]
    fn frexp_matches_the_c_definition() {
        for (v, m, e) in [
            (1.0, 0.5, 1),
            (0.75, 0.75, 0),
            (3.0, 0.75, 2),
            (1e-300, 0.0, 0),
        ] {
            let (mm, ee) = frexp(v);
            if m > 0. {
                assert_eq!((mm, ee), (m, e), "{v}");
            }
            assert!((0.5..1.).contains(&mm));
            assert_eq!(mm * 2f64.powi(ee), v);
        }
    }

    #[test]
    fn to_float_and_to_rgbe_match_reference_formulas() {
        for e in 0..=255u8 {
            let expected = if e == 0 {
                [0.0f32; 3]
            } else {
                let f = 2f64.powi(i32::from(e) - 136);
                [(1.0 * f) as f32, (127.0 * f) as f32, (255.0 * f) as f32]
            };
            assert_eq!(to_float([1, 127, 255, e]), expected, "exp {e}");
        }
        let samples = [
            [0.0, 0.0, 0.0],
            [1e-40, 0.0, 0.0],
            [1e-32, 5e-33, 1e-33],
            [0.5, 0.75, 1.0],
            [f64::from_bits(0x3fef_ffff_ffff_ffff), 0.25, 0.125],
            [3.0, 1.25, 0.0],
            [1e12, 2.5e11, 7.5e10],
            [f64::from_bits(MAX_VALUE.to_bits() - 1), 1e37, 0.0],
        ];
        for rgb in samples {
            let v = rgb[0].max(rgb[1]).max(rgb[2]);
            let expected = if v < 1e-32 {
                [0u8; 4]
            } else {
                let (m, e) = frexp(v);
                let scale = m * 256.0 / v;
                let q = |x: f64| (x * scale).floor().clamp(0., 255.) as u8;
                [q(rgb[0]), q(rgb[1]), q(rgb[2]), (e + 128) as u8]
            };
            assert_eq!(to_rgbe(rgb), expected, "rgb {rgb:?}");
        }
    }

    #[test]
    fn rle_components_decode_back() {
        let width = 300;
        let src: Vec<u8> = (0..width)
            .map(|i| {
                if (40..200).contains(&i) {
                    7
                } else {
                    (i * 37 % 251) as u8
                }
            })
            .collect();
        let mut enc = vec![2, 2, (width >> 8) as u8, (width & 0xff) as u8];
        for _ in 0..4 {
            rle_component(&src, &mut enc);
        }
        assert!(enc.len() < 4 * width);
        let mut r = vec![0u8; width];
        let mut g = vec![0u8; width];
        let mut b = vec![0u8; width];
        let mut e = vec![0u8; width];
        assert_eq!(
            scanline_planar(&enc, 0, &mut r, &mut g, &mut b, &mut e).unwrap(),
            enc.len()
        );
        assert_eq!(r, src);
        assert_eq!(g, src);
        assert_eq!(b, src);
        assert_eq!(e, src);
    }

    #[test]
    fn orientations_place_pixels() {
        // 2 rows x 3 cols with distinct mantissas; written column-major X scanlines.
        let mut bytes = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n+X 3 -Y 2\n".to_vec();
        for v in 1..=6u8 {
            bytes.extend_from_slice(&[v, 0, 0, 136]);
        }
        let d = decode(&bytes, &mut none).unwrap();
        assert_eq!((d.rows, d.cols), (2, 3));
        // Scanline s = column s (left to right), pixels top to bottom.
        assert_eq!(&d.data[..6], &[1., 2., 3., 4., 5., 6.]);

        // Exercise all 8 orientations across a multi-strip size (rows = 20 > 16, cols = 18).
        let (rows, cols) = (20usize, 18usize);
        for (major, minor, y_major, m_plus, n_plus) in [
            ("-Y 20", "+X 18", true, false, true),
            ("-Y 20", "-X 18", true, false, false),
            ("+Y 20", "+X 18", true, true, true),
            ("+Y 20", "-X 18", true, true, false),
            ("+X 18", "-Y 20", false, true, false),
            ("+X 18", "+Y 20", false, true, true),
            ("-X 18", "-Y 20", false, false, false),
            ("-X 18", "+Y 20", false, false, true),
        ] {
            let mut raw =
                format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n{major} {minor}\n").into_bytes();
            let (maj_len, min_len) = if y_major { (rows, cols) } else { (cols, rows) };
            for s in 0..maj_len {
                for p in 0..min_len {
                    // A normalized red mantissa avoids both the old 1,1,1 run and the 2,2 scanline marker.
                    raw.extend_from_slice(&[(s + 128) as u8, (p + 2) as u8, 3, 136]);
                }
            }
            let d = decode(&raw, &mut none).unwrap();
            assert_eq!((d.rows, d.cols), (rows, cols));
            let n = rows * cols;
            for s in 0..maj_len {
                let a = if y_major {
                    if !m_plus { s } else { rows - 1 - s }
                } else if m_plus {
                    s
                } else {
                    cols - 1 - s
                };
                for p in 0..min_len {
                    let b = if y_major {
                        if n_plus { p } else { cols - 1 - p }
                    } else if !n_plus {
                        p
                    } else {
                        rows - 1 - p
                    };
                    let (r, c) = if y_major { (a, b) } else { (b, a) };
                    let at = c * rows + r;
                    assert_eq!(d.data[at], (s + 128) as f32, "{major} {minor} ({s},{p}) R");
                    assert_eq!(
                        d.data[n + at],
                        (p + 2) as f32,
                        "{major} {minor} ({s},{p}) G"
                    );
                    assert_eq!(d.data[2 * n + at], 3.0, "{major} {minor} ({s},{p}) B");
                }
            }
        }
    }
}
