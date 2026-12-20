//! Contrast limited adaptive histogram equalization (Zuiderveld, Graphics Gems IV).
use super::{Cx, Kind, check_elements, image_2d, numbers, scalar, text_of, value};
use crate::engine::Value;
use crate::{NumericClass, Result};

pub(super) fn adapthisteq(cx: &Cx, args: &[Value]) -> Result<Value> {
    let img = image_2d(cx, &args[0])?;
    if !matches!(
        img.kind,
        Kind::Double
            | Kind::Single
            | Kind::Int(NumericClass::Uint8 | NumericClass::Uint16 | NumericClass::Int16)
    ) {
        return cx.err("image class must be uint8, uint16, int16, single or double");
    }
    if args.len().is_multiple_of(2) {
        return cx.err("options must be name-value pairs");
    }
    let (mut tr, mut tc, mut bins) = (8usize, 8usize, 256usize);
    let (mut clip, mut alpha) = (0.01, 0.4);
    let mut range = String::from("full");
    let mut dist = String::from("uniform");
    for pair in args[1..].as_chunks::<2>().0 {
        let name = text_of(&pair[0])
            .ok_or("adapthisteq: option name must be text")?
            .to_ascii_lowercase();
        match name.as_str() {
            "numtiles" => {
                let v = numbers(cx, &pair[1], "NumTiles")?;
                if v.len() != 2
                    || v.iter()
                        .any(|x| !x.is_finite() || *x < 2. || x.fract() != 0. || *x > 65536.)
                {
                    return cx.err("NumTiles must contain two integers at least 2");
                }
                tr = v[0] as usize;
                tc = v[1] as usize;
            }
            "cliplimit" => {
                clip = scalar(cx, &pair[1], "ClipLimit")?;
                if !(0. ..=1.).contains(&clip) {
                    return cx.err("ClipLimit must be in [0, 1]");
                }
            }
            "nbins" => {
                let n = scalar(cx, &pair[1], "NBins")?;
                if !n.is_finite() || n < 1. || n > 65536. || n.fract() != 0. {
                    return cx.err("NBins must be a positive integer at most 65536");
                }
                bins = n as usize;
            }
            "alpha" => {
                alpha = scalar(cx, &pair[1], "Alpha")?;
                if !alpha.is_finite() || alpha < 0. {
                    return cx.err("Alpha must be nonnegative and finite");
                }
            }
            "range" => {
                range = text_of(&pair[1])
                    .ok_or("adapthisteq: Range must be full or original")?
                    .to_ascii_lowercase();
                if range != "full" && range != "original" {
                    return cx.err("Range must be full or original");
                }
            }
            "distribution" => {
                dist = text_of(&pair[1])
                    .ok_or("adapthisteq: Distribution must be uniform, rayleigh or exponential")?
                    .to_ascii_lowercase();
                if !["uniform", "rayleigh", "exponential"].contains(&dist.as_str()) {
                    return cx.err("Distribution must be uniform, rayleigh or exponential");
                }
            }
            _ => return cx.err(format!("unknown option '{name}'")),
        }
    }
    let (rows, cols) = (img.rows(), img.cols());
    if rows < tr || cols < tc {
        return cx.err("NumTiles cannot exceed the image dimensions");
    }
    if img.data.iter().any(|x| !x.is_finite()) {
        return cx.err("image must contain finite values");
    }
    let (rh, cw) = (rows.div_ceil(tr), cols.div_ceil(tc));
    let tile_area = rh.checked_mul(cw).ok_or("adapthisteq: size overflow")?;
    let maps_len = tr
        .checked_mul(tc)
        .and_then(|n| n.checked_mul(bins))
        .ok_or("adapthisteq: size overflow")?;
    check_elements(
        cx,
        img.len()
            .saturating_mul(2)
            .saturating_add(maps_len)
            .saturating_add(bins),
    )?;
    let (low, width) = img.kind.range();
    let (outlow, outwidth) = if range == "original" {
        let lo = img.data.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = img.data.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        (lo, hi - lo)
    } else {
        (low, width)
    };
    let index = |v: f64| (((v - low) / width).clamp(0., 1.) * (bins - 1) as f64).round() as usize;
    // Reflect the trailing edge to fill partial tiles.
    let reflect = |x: usize, n: usize| -> usize {
        let p = x % (2 * n);
        if p < n { p } else { 2 * n - 1 - p }
    };
    let mut maps = vec![0.; maps_len];
    for c in 0..tc {
        for r in 0..tr {
            cx.poll(r + c * tr)?;
            let mut hist = vec![0usize; bins];
            for x in 0..cw {
                for y in 0..rh {
                    cx.poll(y + x * rh)?;
                    let rr = reflect(r * rh + y, rows);
                    let cc = reflect(c * cw + x, cols);
                    hist[index(img.data[rr + cc * rows])] += 1;
                }
            }
            let limit = ((tile_area as f64 / bins as f64
                + clip * (tile_area as f64 - tile_area as f64 / bins as f64))
                .floor() as usize)
                .max(1);
            let mut excess = 0;
            for h in &mut hist {
                if *h > limit {
                    excess += *h - limit;
                    *h = limit;
                }
            }
            let each = excess / bins;
            let rem = excess % bins;
            for (i, h) in hist.iter_mut().enumerate() {
                *h += each + usize::from(i < rem);
            }
            let mut cum = 0usize;
            for (k, h) in hist.iter().enumerate() {
                cum += h;
                let p = cum as f64 / tile_area as f64;
                let v = match dist.as_str() {
                    "rayleigh" if alpha > 0. => {
                        alpha
                            * (-2. * (1. - p * (1. - (-1. / (2. * alpha * alpha)).exp())).ln())
                                .sqrt()
                    }
                    "exponential" if alpha > 0. => -(1. - p * (1. - (-alpha).exp())).ln() / alpha,
                    _ => p,
                };
                maps[(r + c * tr) * bins + k] = v.clamp(0., 1.);
            }
        }
    }
    let mut result = vec![0.; img.len()];
    for c in 0..cols {
        for r in 0..rows {
            let i = r + c * rows;
            cx.poll(i)?;
            let fy = ((r as f64 + 0.5) / rh as f64 - 0.5).clamp(0., (tr - 1) as f64);
            let fx = ((c as f64 + 0.5) / cw as f64 - 0.5).clamp(0., (tc - 1) as f64);
            let r0 = fy.floor() as usize;
            let c0 = fx.floor() as usize;
            let r1 = (r0 + 1).min(tr - 1);
            let c1 = (c0 + 1).min(tc - 1);
            let (dy, dx) = (fy - r0 as f64, fx - c0 as f64);
            let k = index(img.data[i]);
            let m = |y: usize, x: usize| maps[(y + x * tr) * bins + k];
            let v = (1. - dx) * ((1. - dy) * m(r0, c0) + dy * m(r1, c0))
                + dx * ((1. - dy) * m(r0, c1) + dy * m(r1, c1));
            result[i] = outlow + outwidth * v;
        }
    }
    value(cx, img.with(result, img.kind))
}
