//! Conversion helpers. Binary dithering uses left-to-right Floyd–Steinberg
//! diffusion: right 7/16, next row left 3/16, below 5/16, right 1/16.
use super::{Img, Kind, admit, arity, image, numbers, rgb2gray, to_value, unit};
use crate::engine::{Engine, Value};
use crate::{NumericClass, Result};

pub(super) fn call(e: &Engine, name: &str, a: &[Value]) -> Result<Value> {
    match name {
        "checkerboard" => checkerboard(e, a),
        "cmap2gray" => {
            arity(name, a, 1, 1)?;
            let img = image(e, name, &a[0])?;
            if a[0].ndims() != 2
                || img.w != 3
                || img.kind != Kind::Double
                || img.data.iter().any(|v| !(0.0..=1.0).contains(v))
            {
                return Err(
                    "cmap2gray: colormap must be a c-by-3 double matrix with values in [0, 1]"
                        .into(),
                );
            }
            rgb2gray(e, a)
        }
        _ => dither(e, a),
    }
}

fn checkerboard(e: &Engine, a: &[Value]) -> Result<Value> {
    if !matches!(a.len(), 0 | 1 | 3) {
        return Err("checkerboard: expected zero, one, or three input arguments".into());
    }
    let mut dims = [10usize, 4, 4];
    for (i, arg) in a.iter().enumerate() {
        let v = numbers(arg).ok_or("checkerboard: inputs must be positive integer scalars")?;
        if v.len() != 1
            || !v[0].is_finite()
            || v[0] < 1.
            || v[0].fract() != 0.
            || v[0] > usize::MAX as f64
        {
            return Err("checkerboard: inputs must be positive integer scalars".into());
        }
        dims[i] = v[0] as usize;
    }
    let [n, p, q] = dims;
    let h = n
        .checked_mul(p)
        .and_then(|x| x.checked_mul(2))
        .ok_or("checkerboard: output size overflows")?;
    let w = n
        .checked_mul(q)
        .and_then(|x| x.checked_mul(2))
        .ok_or("checkerboard: output size overflows")?;
    admit("checkerboard", h, w, 1)?;
    e.preflight_elements(h.saturating_mul(w))?;
    let mut data = vec![0.; h * w];
    for col in 0..w {
        super::poll_column(e, col, h)?;
        for row in 0..h {
            if (row / n + col / n) % 2 == 1 {
                data[col * h + row] = if col < w / 2 { 1. } else { 0.7 };
            }
        }
    }
    to_value(
        e,
        Img {
            h,
            w,
            c: 1,
            kind: Kind::Double,
            data,
        },
    )
}

fn dither(e: &Engine, a: &[Value]) -> Result<Value> {
    if a.len() == 2 || a.len() == 4 {
        return indexed(e, a);
    }
    if a.len() != 1 {
        return Err("dither: expected I, RGB and map, or RGB, map, Qm, Qe".into());
    }
    let img = image(e, "dither", &a[0])?;
    if a[0].ndims() != 2
        || !matches!(
            img.kind,
            Kind::Double
                | Kind::Typed(
                    NumericClass::Single
                        | NumericClass::Uint8
                        | NumericClass::Uint16
                        | NumericClass::Int16
                )
        )
    {
        return Err("dither: I must be a 2-D grayscale image of a supported numeric class".into());
    }
    if img.kind.is_float() && img.data.iter().any(|v| !(0.0..=1.0).contains(v)) {
        return Err("dither: grayscale values must be in [0, 1]".into());
    }
    let (h, w) = (img.h, img.w);
    e.preflight_elements(h.saturating_mul(w).saturating_mul(2))?;
    let mut work: Vec<f64> = img.data.iter().map(|&v| unit(img.kind, v)).collect();
    let mut out = vec![0.; h * w];
    for y in 0..h {
        super::poll_column(e, y, w)?;
        for x in 0..w {
            let i = x * h + y;
            let v = work[i];
            let bit = if v >= 0.5 { 1. } else { 0. };
            out[i] = bit;
            let err = v - bit;
            if x + 1 < w {
                work[i + h] += err * 7. / 16.;
            }
            if y + 1 < h {
                if x > 0 {
                    work[i - h + 1] += err * 3. / 16.;
                }
                work[i + 1] += err * 5. / 16.;
                if x + 1 < w {
                    work[i + h + 1] += err / 16.;
                }
            }
        }
    }
    to_value(
        e,
        Img {
            h,
            w,
            c: 1,
            kind: Kind::Logical,
            data: out,
        },
    )
}

/// Floyd–Steinberg indexed dithering (shared by `dither` and `rgb2ind`).
pub(super) fn floyd_steinberg_indexed(
    e: &Engine,
    img: &Img,
    map: &[[f64; 3]],
    qm: u32,
    qe: u32,
) -> Result<Vec<f64>> {
    let n = img.plane_len();
    if n.saturating_mul(map.len()) > 64_000_000 {
        return Err("dither: palette search exceeds the work limit".into());
    }
    e.preflight_elements(n.saturating_mul(4))?;
    let mut work: Vec<f64> = img.data.iter().map(|&v| unit(img.kind, v)).collect();
    let mut out = vec![0.; n];
    // Bits past 52 add nothing a double sample in [0, 1] can resolve; the
    // Qe >= Qm test below still uses the requested counts.
    let levels = 2f64.powi(qm.min(52) as i32);
    let error_levels = 2f64.powi(qe.min(52) as i32) - 1.;
    for y in 0..img.h {
        super::poll_column(e, y, img.w)?;
        for x in 0..img.w {
            let i = x * img.h + y;
            let mut sample = [0.; 3];
            for c in 0..3 {
                sample[c] = work[c * n + i].clamp(0., 1.);
            }
            let center = sample.map(|v| ((v * levels).floor().min(levels - 1.) + 0.5) / levels);
            let mut best = 0;
            let mut distance = f64::INFINITY;
            for (k, entry) in map.iter().enumerate() {
                let d: f64 = (0..3).map(|c| (center[c] - entry[c]).powi(2)).sum();
                if d < distance {
                    distance = d;
                    best = k;
                }
            }
            out[i] = best as f64;
            if qe >= qm {
                for c in 0..3 {
                    let quantized = (sample[c] * error_levels).round() / error_levels;
                    let error = quantized - map[best][c];
                    let base = c * n + i;
                    if x + 1 < img.w {
                        work[base + img.h] += error * 7. / 16.;
                    }
                    if y + 1 < img.h {
                        if x > 0 {
                            work[base - img.h + 1] += error * 3. / 16.;
                        }
                        work[base + 1] += error * 5. / 16.;
                        if x + 1 < img.w {
                            work[base + img.h + 1] += error / 16.;
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

// The reference describes bit depths but not rounding or inverse-cell lookup.
// Assumed (pinned by tool/refs/image/b03_conversion.py): a sample v in [0, 1]
// falls in cell floor(v * 2^Qm) (v = 1 in the last cell); the cell center
// (k + 1/2) / 2^Qm takes the nearest palette color, ties by map order; the
// diffused error is round(v * (2^Qe - 1)) / (2^Qe - 1) minus that color.
fn indexed(e: &Engine, a: &[Value]) -> Result<Value> {
    let img = image(e, "dither", &a[0])?;
    if a[0].ndims() != 3
        || img.c != 3
        || !matches!(
            img.kind,
            Kind::Double
                | Kind::Typed(NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16)
        )
    {
        return Err("dither: RGB must be an M-by-N-by-3 image of a supported class".into());
    }
    let map = image(e, "dither", &a[1])?;
    if a[1].ndims() != 2
        || map.kind != Kind::Double
        || map.w != 3
        || map.h == 0
        || map.h > 65536
        || map.data.iter().any(|v| !(0.0..=1.0).contains(v))
    {
        return Err(
            "dither: map must be a c-by-3 double colormap in [0, 1] with at most 65536 rows".into(),
        );
    }
    if img.kind.is_float() && img.data.iter().any(|v| !(0.0..=1.0).contains(v)) {
        return Err("dither: RGB values must be in [0, 1]".into());
    }
    // Doc: Qm and Qe are positive integers (no upper bound). The inverse map is
    // evaluated per pixel (cell center -> nearest entry), never tabulated, so
    // large Qm costs no memory.
    let bits = |v: &Value| -> Result<u32> {
        let n = numbers(v).ok_or("dither: Qm and Qe must be positive integers")?;
        if n.len() != 1
            || !n[0].is_finite()
            || n[0] < 1.
            || n[0] > f64::from(u32::MAX)
            || n[0].fract() != 0.
        {
            return Err("dither: Qm and Qe must be positive integers".into());
        }
        Ok(n[0] as u32)
    };
    let (qm, qe) = if a.len() == 4 {
        (bits(&a[2])?, bits(&a[3])?)
    } else {
        (5, 8)
    };
    let palette: Vec<[f64; 3]> = (0..map.h)
        .map(|k| [map.data[k], map.data[map.h + k], map.data[2 * map.h + k]])
        .collect();
    let out = floyd_steinberg_indexed(e, &img, &palette, qm, qe)?;
    let kind = if map.h <= 256 {
        Kind::Typed(NumericClass::Uint8)
    } else {
        Kind::Typed(NumericClass::Uint16)
    };
    to_value(
        e,
        Img {
            h: img.h,
            w: img.w,
            c: 1,
            kind,
            data: out,
        },
    )
}
