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

/// The header lines before the blank line, then the resolution string.
/// Returns (major axis, minor axis, offset of the first scanline byte).
fn header(bytes: &[u8]) -> Result<(Axis, Axis, usize)> {
    if !bytes.starts_with(b"#?") {
        return Err("hdrread: not a Radiance RGBE file (the file must start with '#?')".into());
    }
    let mut pos = 0;
    let line = |pos: &mut usize| -> Result<String> {
        let rest = &bytes[*pos..bytes.len().min(MAX_HEADER)];
        let Some(end) = rest.iter().position(|&b| b == b'\n') else {
            return Err("hdrread: the Radiance header is truncated or too long".into());
        };
        let text = String::from_utf8_lossy(&rest[..end])
            .trim_end_matches('\r')
            .to_owned();
        *pos += end + 1;
        Ok(text)
    };
    line(&mut pos)?; // program identifier ("#?RADIANCE", "#?RGBE", ...)
    loop {
        let text = line(&mut pos)?;
        if text.trim().is_empty() {
            break;
        }
        if let Some(format) = text.trim().strip_prefix("FORMAT=") {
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
    let resolution = line(&mut pos)?;
    let tokens: Vec<&str> = resolution.split_whitespace().collect();
    let bad = || {
        format!(
            "hdrread: invalid resolution line '{}'; expected e.g. '-Y 480 +X 640'",
            clip(&resolution)
        )
    };
    let [s1, n1, s2, n2] = tokens.as_slice() else {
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
    Ok((major, minor, pos))
}

fn clip(s: &str) -> String {
    match s.char_indices().nth(48) {
        Some((at, _)) => format!("{}...", &s[..at]),
        None => s.into(),
    }
}

/// Image size (rows, cols) from the header, before any pixel work.
pub(super) fn size(bytes: &[u8]) -> Result<(usize, usize)> {
    let (major, minor, _) = header(bytes)?;
    let (y, x) = if major.name == b'Y' {
        (major, minor)
    } else {
        (minor, major)
    };
    Ok((y.len, x.len))
}

const SHORT: &str = "hdrread: the file ends before the last scanline (truncated or corrupt data)";

/// One scanline of `len` pixels into `out` (`4 * len` bytes); returns the next offset.
fn scanline(bytes: &[u8], mut pos: usize, out: &mut [u8]) -> Result<usize> {
    let len = out.len() / 4;
    let byte = |pos: &mut usize| -> Result<u8> {
        let b = *bytes.get(*pos).ok_or(SHORT)?;
        *pos += 1;
        Ok(b)
    };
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
        for comp in 0..4 {
            let mut i = 0;
            while i < len {
                let code = usize::from(byte(&mut pos)?);
                if code > 128 {
                    let count = code - 128;
                    if i + count > len {
                        return Err(
                            "hdrread: a run-length run passes the end of its scanline".into()
                        );
                    }
                    let value = byte(&mut pos)?;
                    for k in i..i + count {
                        out[4 * k + comp] = value;
                    }
                    i += count;
                } else {
                    if code == 0 || i + code > len {
                        return Err("hdrread: invalid run-length literal count".into());
                    }
                    let src = bytes.get(pos..pos + code).ok_or(SHORT)?;
                    for (k, &value) in src.iter().enumerate() {
                        out[4 * (i + k) + comp] = value;
                    }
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
            let prev = [
                out[4 * i - 4],
                out[4 * i - 3],
                out[4 * i - 2],
                out[4 * i - 1],
            ];
            for k in i..i + count {
                out[4 * k..4 * k + 4].copy_from_slice(&prev);
            }
            i += count;
            shift += 8;
        } else {
            out[4 * i..4 * i + 4].copy_from_slice(p);
            i += 1;
            shift = 0;
        }
    }
    Ok(pos)
}

/// RGBE pixel to linear floats (exponent 0 is black).
pub(super) fn to_float(p: [u8; 4]) -> [f32; 3] {
    if p[3] == 0 {
        return [0.; 3];
    }
    let f = 2f64.powi(i32::from(p[3]) - 136);
    [
        (f64::from(p[0]) * f) as f32,
        (f64::from(p[1]) * f) as f32,
        (f64::from(p[2]) * f) as f32,
    ]
}

/// Decode the whole file. `check` runs between scanlines (cancellation).
pub(super) fn decode(bytes: &[u8], check: &mut dyn FnMut() -> Result<()>) -> Result<Decoded> {
    let (major, minor, mut pos) = header(bytes)?;
    let (y, x) = if major.name == b'Y' {
        (major, minor)
    } else {
        (minor, major)
    };
    let (rows, cols) = (y.len, x.len);
    let n = rows
        .checked_mul(cols)
        .ok_or("hdrread: image size overflows")?;
    let mut data = vec![0f32; n.checked_mul(3).ok_or("hdrread: image size overflows")?];
    let mut line = vec![
        0u8;
        minor
            .len
            .checked_mul(4)
            .ok_or("hdrread: image size overflows")?
    ];
    // Radiance +Y points up: "-Y" scanlines run from the top row down.
    let place = |axis: Axis, k: usize| -> usize {
        let forward = if axis.name == b'Y' {
            !axis.plus
        } else {
            axis.plus
        };
        if forward { k } else { axis.len - 1 - k }
    };
    for s in 0..major.len {
        if s % 64 == 0 {
            check()?;
        }
        pos = scanline(bytes, pos, &mut line)?;
        let a = place(major, s);
        for p in 0..minor.len {
            let b = place(minor, p);
            let (r, c) = if major.name == b'Y' { (a, b) } else { (b, a) };
            let rgb = to_float([
                line[4 * p],
                line[4 * p + 1],
                line[4 * p + 2],
                line[4 * p + 3],
            ]);
            let at = c * rows + r;
            data[at] = rgb[0];
            data[n + at] = rgb[1];
            data[2 * n + at] = rgb[2];
        }
    }
    Ok(Decoded { rows, cols, data })
}

/// `frexp` for finite positive values: (m, e) with v = m * 2^e and 0.5 <= m < 1.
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
pub(super) fn to_rgbe(rgb: [f64; 3]) -> [u8; 4] {
    let v = rgb[0].max(rgb[1]).max(rgb[2]);
    if v < 1e-32 {
        return [0; 4];
    }
    let (m, e) = frexp(v);
    let scale = m * 256.0 / v;
    let q = |x: f64| (x * scale).floor().clamp(0., 255.) as u8;
    [q(rgb[0]), q(rgb[1]), q(rgb[2]), (e + 128) as u8]
}

/// One component of a new-style scanline: runs of >= 4 equal bytes as (128 + n, byte),
/// everything else as literal blocks (n, bytes...), n <= 127 for runs and <= 128 for literals.
fn rle_component(src: &[u8], out: &mut Vec<u8>) {
    const MIN_RUN: usize = 4;
    let run_at = |i: usize| {
        let mut n = 1;
        while i + n < src.len() && n < 127 && src[i + n] == src[i] {
            n += 1;
        }
        n
    };
    let mut i = 0;
    while i < src.len() {
        let run = run_at(i);
        if run >= MIN_RUN {
            out.push(128 + run as u8);
            out.push(src[i]);
            i += run;
            continue;
        }
        let start = i;
        while i < src.len() && i - start < 128 && run_at(i) < MIN_RUN {
            i += 1;
        }
        out.push((i - start) as u8);
        out.extend_from_slice(&src[start..i]);
    }
}

/// Encode a rows-by-cols image given as a pixel callback (row, col) -> RGB.
/// Widths 8..=32767 use new-style run-length scanlines; other widths are written flat.
pub(super) fn encode(
    rows: usize,
    cols: usize,
    pixel: &dyn Fn(usize, usize) -> [f64; 3],
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    let header = format!(
        "#?RADIANCE\n# Made with MatRust hdrwrite\nFORMAT=32-bit_rle_rgbe\n\n-Y {rows} +X {cols}\n"
    );
    let mut out = header.into_bytes();
    let rle = (RLE_MIN..=RLE_MAX).contains(&cols);
    let mut comps = vec![vec![0u8; cols]; 4];
    for r in 0..rows {
        if r % 64 == 0 {
            check()?;
        }
        if !rle {
            for c in 0..cols {
                out.extend_from_slice(&to_rgbe(pixel(r, c)));
            }
            continue;
        }
        for c in 0..cols {
            let p = to_rgbe(pixel(r, c));
            for (comp, &b) in comps.iter_mut().zip(&p) {
                comp[c] = b;
            }
        }
        out.extend_from_slice(&[2, 2, (cols >> 8) as u8, (cols & 0xff) as u8]);
        for comp in &comps {
            rle_component(comp, &mut out);
        }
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
        let mut line = vec![0u8; 4 * width];
        assert_eq!(scanline(&enc, 0, &mut line).unwrap(), enc.len());
        for (i, &v) in src.iter().enumerate() {
            assert_eq!(line[4 * i..4 * i + 4], [v; 4]);
        }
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
    }
}
