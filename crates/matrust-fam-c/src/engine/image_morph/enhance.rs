//! histeq (histogram equalisation and matching) and edge (gradient and Canny
//! edge detection).
//!
//! Clean room: histeq follows the documented rule — pick the monotonic map T
//! that brings the cumulative target histogram closest to the cumulative input
//! histogram, never missing it by more than half the input count of the level. edge follows Sobel/Prewitt/Roberts gradient operators (Gonzalez &
//! Woods, "Digital Image Processing", 3rd ed., 2008, §10.2) with thinning to
//! one pixel along the dominant gradient axis and Canny, "A computational
//! approach to edge detection", IEEE PAMI 8(6), 1986 (Gaussian smoothing,
//! non-maximum suppression, hysteresis). Automatic thresholds: four times the
//! mean squared gradient for the gradient methods; for Canny the high threshold
//! leaves 70 % of the pixels below it and the low one is 0.4 of the high one.
use super::hist::{bin, counts};
use super::{
    Cx, Kind, check_elements, image, image_2d, mask_value, numbers, scalar, text_of, value,
};
use crate::Result;
use crate::engine::Value;

/// Input histogram bins histeq works on.
const BINS: usize = 256;

/// `[J, T] = histeq(I, n | hgram)`.
pub(super) fn histeq(cx: &Cx, args: &[Value]) -> Result<Vec<Value>> {
    if args.len() > 2 {
        return cx.err("expected histeq(I), histeq(I, n) or histeq(I, hgram)");
    }
    let img = image_2d(cx, &args[0])?;
    let target = match args.get(1) {
        None => vec![1.; 64],
        Some(v) => {
            let values = numbers(cx, v, "the second argument")?;
            match values.as_slice() {
                [n] if *n >= 2. && n.fract() == 0. && *n <= 65536. => vec![1.; *n as usize],
                [_] => return cx.err("n must be an integer from 2 to 65536"),
                h if h.iter().all(|x| x.is_finite() && *x >= 0.) && h.iter().any(|x| *x > 0.) => {
                    h.to_vec()
                }
                _ => return cx.err("hgram must be a vector of nonnegative counts, not all zero"),
            }
        }
    };
    let total = img.data.iter().filter(|v| !v.is_nan()).count() as f64;
    let h0 = counts(cx, &img, BINS)?;
    let sum: f64 = target.iter().sum();
    let mut c1 = Vec::with_capacity(target.len());
    let mut acc = 0.;
    for h in &target {
        acc += h * total / sum;
        c1.push(acc);
    }
    let map = matching_map(cx, &h0, &c1, total)?;
    let (low, width) = img.kind.range();
    let out_kind = if img.kind == Kind::Logical {
        Kind::Double
    } else {
        img.kind
    };
    let data = img
        .data
        .iter()
        .map(|&v| match bin(img.kind, BINS, v) {
            None => f64::NAN,
            Some(k) => match out_kind {
                Kind::Int(_) => (low + map[k] * width).round(),
                _ => map[k],
            },
        })
        .collect();
    let j = value(cx, img.with(data, out_kind))?;
    Ok(vec![j, super::double(1, BINS, map)?])
}

/// The cumulative-match map shared by histeq and imhistmatch's uniform mode.
fn matching_map(cx: &Cx, h0: &[f64], c1: &[f64], total: f64) -> Result<Vec<f64>> {
    let levels = (c1.len() - 1).max(1) as f64;
    let mut map = Vec::with_capacity(BINS);
    let mut c0 = 0.;
    for (k, &h) in h0.iter().enumerate() {
        cx.poll(k)?;
        c0 += h;
        let mut best = (f64::INFINITY, 0);
        for (j, &c) in c1.iter().enumerate() {
            let err = c - c0;
            // Level j may fall short of c0 by at most half the count of bin k;
            // ties keep the darker level.
            if err >= -h / 2. - 1e-9 * total.max(1.) && err.abs() < best.0 {
                best = (err.abs(), j);
            }
        }
        map.push(best.1 as f64 / levels);
    }
    Ok(map)
}

/// Histogram matching using the same cumulative matching rule as `histeq`.
pub(super) fn imhistmatch(cx: &Cx, args: &[Value]) -> Result<Vec<Value>> {
    if args.len() < 2 {
        return cx.err("expected imhistmatch(I, ref[, nbins][, Method, value])");
    }
    let ni: usize = args[0].dims().iter().product();
    let nr: usize = args[1].dims().iter().product();
    check_elements(cx, ni.saturating_mul(2).saturating_add(nr))?;
    let img = image(cx, &args[0])?;
    let reference = image(cx, &args[1])?;
    let channels = |x: &super::Img| -> Option<usize> {
        match x.dims.as_slice() {
            [_, _] => Some(1),
            [_, _, 3] => Some(3),
            _ => None,
        }
    };
    let nc =
        channels(&img).ok_or_else(|| format!("{}: image must be grayscale or RGB", cx.name))?;
    let nr = channels(&reference)
        .ok_or_else(|| format!("{}: reference must be grayscale or RGB", cx.name))?;
    if nc == 1 && nr == 3 {
        return cx.err("a grayscale image requires a grayscale reference");
    }
    let supported = |k| {
        matches!(
            k,
            Kind::Double
                | Kind::Single
                | Kind::Int(
                    crate::NumericClass::Uint8
                        | crate::NumericClass::Uint16
                        | crate::NumericClass::Int16
                )
        )
    };
    if !supported(img.kind) || !supported(reference.kind) {
        return cx.err("unsupported image class");
    }
    if img.data.is_empty() || reference.data.is_empty() {
        return cx.err("images must be nonempty");
    }
    let mut nbins = 64usize;
    let mut i = 2;
    if let Some(v) = args.get(i)
        && text_of(v).is_none()
    {
        let n = scalar(cx, v, "nbins")?;
        if !n.is_finite() || n < 1. || n > 65536. || n.fract() != 0. {
            return cx.err("nbins must be an integer from 1 to 65536");
        }
        nbins = n as usize;
        i += 1;
    }
    let mut polynomial = false;
    while i < args.len() {
        let name = text_of(&args[i]).ok_or_else(|| format!("{}: expected Method name", cx.name))?;
        let method = args
            .get(i + 1)
            .and_then(text_of)
            .ok_or_else(|| format!("{}: expected Method value", cx.name))?;
        if !name.eq_ignore_ascii_case("method") {
            return cx.err(format!("unknown option '{name}'"));
        }
        polynomial = method.eq_ignore_ascii_case("polynomial");
        if !polynomial && !method.eq_ignore_ascii_case("uniform") {
            return cx.err("Method must be uniform or polynomial");
        }
        i += 2;
    }
    check_elements(
        cx,
        img.len()
            .saturating_mul(2)
            .saturating_add(reference.len())
            .saturating_add(nbins.saturating_mul(nr + 4))
            .saturating_add(BINS * 8),
    )?;
    let ref_plane = reference.len() / nr;
    let img_plane = img.len() / nc;
    let mut hgram = vec![0.; nr * nbins];
    for channel in 0..nr {
        for (j, &v) in reference.data[channel * ref_plane..(channel + 1) * ref_plane]
            .iter()
            .enumerate()
        {
            cx.poll(j)?;
            if let Some(k) = bin(reference.kind, nbins, v) {
                hgram[channel + nr * k] += 1.;
            }
        }
    }
    let mut output = vec![0.; img.len()];
    for channel in 0..nc {
        let input = &img.data[channel * img_plane..(channel + 1) * img_plane];
        let mut h0 = [0.; BINS];
        for (j, &v) in input.iter().enumerate() {
            cx.poll(j)?;
            if let Some(k) = bin(img.kind, BINS, v) {
                h0[k] += 1.;
            }
        }
        let total: f64 = h0.iter().sum();
        if total == 0. {
            return cx.err("image must contain a histogram value");
        }
        let ref_channel = if nr == 1 { 0 } else { channel };
        let ref_total: f64 = (0..nbins).map(|k| hgram[ref_channel + nr * k]).sum();
        if ref_total == 0. {
            return cx.err("reference must contain a finite histogram value");
        }
        let mut c1 = Vec::with_capacity(nbins);
        let mut acc = 0.;
        for k in 0..nbins {
            acc += hgram[ref_channel + nr * k] * total / ref_total;
            c1.push(acc);
        }
        let map = matching_map(cx, &h0, &c1, total)?;
        let curve = if polynomial {
            Some(histmatch_curve(&h0, &c1, total))
        } else {
            None
        };
        let (low, width) = img.kind.range();
        for (j, &v) in input.iter().enumerate() {
            cx.poll(j)?;
            let level = match bin(img.kind, BINS, v) {
                None => f64::NAN,
                Some(k) => {
                    if let Some((x, y, d)) = &curve {
                        let t = histmatch_hermite(x, y, d, ((v - low) / width).clamp(0., 1.));
                        // Both documented methods have at most nbins output levels.
                        if nbins == 1 {
                            0.
                        } else {
                            // Treat floating noise within 1e-12 bin units as an exact half tie.
                            (t.clamp(0., 1.) * (nbins - 1) as f64 + 0.5 + 1e-12).floor()
                                / (nbins - 1) as f64
                        }
                    } else {
                        map[k]
                    }
                }
            };
            output[channel * img_plane + j] = if matches!(img.kind, Kind::Int(_)) {
                (low + level * width).round()
            } else {
                level
            };
        }
    }
    Ok(vec![
        value(cx, img.with(output, img.kind))?,
        super::double(nr, nbins, hgram)?,
    ])
}

/// Match occupied source CDF knots to a linearly interpolated inverse reference
/// CDF (anchored at probability/intensity zero), then use monotone PCHIP.
/// Public docs specify cubic Hermite but not the knot/tie construction; this
/// choice is recorded in help and replicated independently using SciPy PCHIP.
fn histmatch_curve(h0: &[f64], target: &[f64], total: f64) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let mut q = vec![0.];
    let mut levels = vec![0.];
    let scale = (target.len() - 1).max(1) as f64;
    for (i, &c) in target.iter().enumerate() {
        if c > *q.last().unwrap() {
            q.push(c);
            levels.push(i as f64 / scale);
        }
    }
    let mut x = Vec::new();
    let mut y = Vec::new();
    let mut cdf = 0.;
    for (i, &h) in h0.iter().enumerate() {
        cdf += h;
        if h == 0. {
            continue;
        }
        let j = q
            .partition_point(|&p| p < cdf.min(total))
            .clamp(1, q.len() - 1);
        let t = ((cdf - q[j - 1]) / (q[j] - q[j - 1])).clamp(0., 1.);
        x.push(i as f64 / (BINS - 1) as f64);
        y.push(levels[j - 1] + t * (levels[j] - levels[j - 1]));
    }
    let d = histmatch_slopes(&x, &y);
    (x, y, d)
}

fn histmatch_slopes(x: &[f64], y: &[f64]) -> Vec<f64> {
    let n = x.len();
    if n < 2 {
        return vec![0.; n];
    }
    let h: Vec<f64> = x.windows(2).map(|p| p[1] - p[0]).collect();
    let s: Vec<f64> = y
        .windows(2)
        .zip(&h)
        .map(|(p, h)| (p[1] - p[0]) / h)
        .collect();
    if n == 2 {
        return vec![s[0]; 2];
    }
    let mut d = vec![0.; n];
    for i in 1..n - 1 {
        if s[i - 1] > 0. && s[i] > 0. {
            let w1 = 2. * h[i] + h[i - 1];
            let w2 = h[i] + 2. * h[i - 1];
            d[i] = (w1 + w2) / (w1 / s[i - 1] + w2 / s[i]);
        }
    }
    let endpoint = |h0: f64, h1: f64, s0: f64, s1: f64| {
        let d = ((2. * h0 + h1) * s0 - h0 * s1) / (h0 + h1);
        if d.signum() != s0.signum() {
            0.
        } else if s0.signum() != s1.signum() && d.abs() > 3. * s0.abs() {
            3. * s0
        } else {
            d
        }
    };
    d[0] = endpoint(h[0], h[1], s[0], s[1]);
    d[n - 1] = endpoint(h[n - 2], h[n - 3], s[n - 2], s[n - 3]);
    d
}

fn histmatch_hermite(x: &[f64], y: &[f64], d: &[f64], v: f64) -> f64 {
    if x.is_empty() {
        return f64::NAN;
    }
    if x.len() == 1 || v <= x[0] {
        return y[0];
    }
    if v >= x[x.len() - 1] {
        return *y.last().unwrap();
    }
    let i = x.partition_point(|&p| p < v) - 1;
    let h = x[i + 1] - x[i];
    let t = (v - x[i]) / h;
    (2. * t.powi(3) - 3. * t.powi(2) + 1.) * y[i]
        + (t.powi(3) - 2. * t.powi(2) + t) * h * d[i]
        + (-2. * t.powi(3) + 3. * t.powi(2)) * y[i + 1]
        + (t.powi(3) - t.powi(2)) * h * d[i + 1]
}

#[derive(Clone, Copy, PartialEq)]
enum Method {
    Sobel,
    Prewitt,
    Roberts,
    Canny,
    Log,
    ZeroCross,
    ApproxCanny,
}

/// `[BW, threshOut] = edge(I, method, threshold, direction | sigma | h)`.
pub(super) fn edge(cx: &Cx, args: &[Value]) -> Result<Vec<Value>> {
    let img = image_2d(cx, &args[0])?;
    let (rows, cols) = (img.rows(), img.cols());
    check_elements(cx, rows * cols)?;
    let mut method = Method::Sobel;
    let mut rest = &args[1..];
    if let Some(name) = rest.first().and_then(text_of) {
        method = match name.to_ascii_lowercase().as_str() {
            "sobel" => Method::Sobel,
            "prewitt" => Method::Prewitt,
            "roberts" => Method::Roberts,
            "canny" => Method::Canny,
            "log" => Method::Log,
            "zerocross" => Method::ZeroCross,
            "approxcanny" => Method::ApproxCanny,
            _ => return cx.err(format!("unknown method '{name}'")),
        };
        rest = &rest[1..];
    }
    let mut threshold = None;
    let mut sigma = if method == Method::Log {
        2.0
    } else {
        std::f64::consts::SQRT_2
    };
    let mut direction = "both".to_string();
    let mut thinning = true;
    let mut filter: Option<(usize, usize, Vec<f64>)> = None;
    let is_gradient = matches!(method, Method::Sobel | Method::Prewitt | Method::Roberts);
    let is_canny = matches!(method, Method::Canny | Method::ApproxCanny);
    for (i, arg) in rest.iter().enumerate() {
        if let Some(word) = text_of(arg) {
            match word.to_ascii_lowercase().as_str() {
                d @ ("both" | "horizontal" | "vertical") if is_gradient => direction = d.into(),
                "thinning" if is_gradient => thinning = true,
                "nothinning" if is_gradient => thinning = false,
                _ => return cx.err(format!("unsupported option '{word}'")),
            }
        } else if i == 0 {
            let t = numbers(cx, arg, "threshold")?;
            threshold = match (method, t.as_slice()) {
                (_, []) => None,
                (_, [t]) if *t >= 0. => Some([f64::NAN, *t]),
                (Method::Canny | Method::ApproxCanny, [lo, hi])
                    if 0. <= *lo && lo < hi && *hi < 1. =>
                {
                    Some([*lo, *hi])
                }
                (Method::Canny | Method::ApproxCanny, _) => {
                    return cx
                        .err("threshold must be a scalar or [low high] with 0 <= low < high < 1");
                }
                _ => return cx.err("threshold must be a nonnegative scalar"),
            };
        } else if i == 1 && (is_canny || method == Method::Log) {
            sigma = scalar(cx, arg, "sigma")?;
            if !(sigma > 0. && sigma <= 64.) {
                return cx.err("sigma must be positive and at most 64");
            }
        } else if i == 1 && method == Method::ZeroCross {
            let h = image_2d(cx, arg)?;
            if h.data.is_empty() {
                return cx.err("filter h must be non-empty");
            }
            if h.data.iter().any(|v| !v.is_finite()) {
                return cx.err("filter h must be finite");
            }
            filter = Some((h.rows(), h.cols(), h.data));
        } else {
            return cx.err("too many input arguments");
        }
    }
    if method == Method::ZeroCross && filter.is_none() {
        return cx.err("'zerocross' requires a filter matrix h");
    }
    // Intensities on [0, 1] whatever the class.
    let (low, width) = img.kind.range();
    let a: Vec<f64> = img.data.iter().map(|v| (v - low) / width).collect();
    if a.iter().any(|v| !v.is_finite()) {
        return cx.err("the image must not contain NaN or Inf");
    }
    let (mask, thresh) = match method {
        Method::Canny => canny(cx, &a, rows, cols, threshold, sigma, false)?,
        Method::ApproxCanny => canny(cx, &a, rows, cols, threshold, sigma, true)?,
        Method::Log => log_edges(cx, &a, rows, cols, threshold, sigma)?,
        Method::ZeroCross => zerocross_edges(
            cx,
            &a,
            rows,
            cols,
            threshold,
            filter.as_ref().expect("checked above"),
        )?,
        _ => gradient_edges(cx, &a, rows, cols, method, threshold, &direction, thinning)?,
    };
    let thresh = super::double(1, thresh.len(), thresh)?;
    Ok(vec![mask_value(cx, rows, cols, &mask)?, thresh])
}

/// Replicated-border sample of a column-major image.
fn at(a: &[f64], rows: usize, cols: usize, r: isize, c: isize) -> f64 {
    let r = r.clamp(0, rows as isize - 1) as usize;
    let c = c.clamp(0, cols as isize - 1) as usize;
    a[r + c * rows]
}

#[allow(clippy::too_many_arguments)]
fn gradient_edges(
    cx: &Cx,
    a: &[f64],
    rows: usize,
    cols: usize,
    method: Method,
    threshold: Option<[f64; 2]>,
    direction: &str,
    thinning: bool,
) -> Result<(Vec<bool>, Vec<f64>)> {
    let n = rows * cols;
    let (mut gx, mut gy) = (vec![0.; n], vec![0.; n]);
    for c in 0..cols {
        for r in 0..rows {
            let i = r + c * rows;
            cx.poll(i)?;
            let p = |dr: isize, dc: isize| at(a, rows, cols, r as isize + dr, c as isize + dc);
            (gx[i], gy[i]) = match method {
                Method::Roberts => {
                    let d1 = p(0, 0) - p(1, 1);
                    let d2 = p(0, 1) - p(1, 0);
                    // The diagonal pair rotated onto x and y: same magnitude as
                    // the two half-scaled Roberts kernels, plus an axis for thinning.
                    use std::f64::consts::SQRT_2;
                    ((d2 - d1) / (2. * SQRT_2), (d1 + d2) / (2. * SQRT_2))
                }
                _ => {
                    let w = if method == Method::Sobel { 2. } else { 1. };
                    let scale = if method == Method::Sobel { 8. } else { 6. };
                    let x =
                        (p(-1, 1) + w * p(0, 1) + p(1, 1)) - (p(-1, -1) + w * p(0, -1) + p(1, -1));
                    let y =
                        (p(1, -1) + w * p(1, 0) + p(1, 1)) - (p(-1, -1) + w * p(-1, 0) + p(-1, 1));
                    (x / scale, y / scale)
                }
            };
        }
    }
    let (use_x, use_y) = match direction {
        "horizontal" => (false, true),
        "vertical" => (true, false),
        _ => (true, true),
    };
    let m: Vec<f64> = (0..n)
        .map(|i| {
            let x = if use_x { gx[i] * gx[i] } else { 0. };
            let y = if use_y { gy[i] * gy[i] } else { 0. };
            x + y
        })
        .collect();
    let cutoff = match threshold {
        Some([_, t]) => t * t,
        None => 4. * m.iter().sum::<f64>() / n.max(1) as f64,
    };
    let mut mask = vec![false; n];
    for c in 0..cols {
        for r in 0..rows {
            let i = r + c * rows;
            let v = m[i];
            if v <= cutoff || v == 0. {
                continue;
            }
            mask[i] = !thinning || {
                let get =
                    |dr: isize, dc: isize| at(&m, rows, cols, r as isize + dr, c as isize + dc);
                let (ax, ay) = (
                    if use_x { gx[i].abs() } else { 0. },
                    if use_y { gy[i].abs() } else { 0. },
                );
                // A local maximum across the edge; on a two-pixel plateau the
                // first pixel (left or top) wins.
                (ax >= ay && get(0, -1) < v && v >= get(0, 1))
                    || (ay >= ax && get(-1, 0) < v && v >= get(1, 0))
            };
        }
    }
    Ok((mask, vec![cutoff.sqrt()]))
}

/// Separable Gaussian smoothing with replicated borders.
fn smooth(cx: &Cx, a: &[f64], rows: usize, cols: usize, sigma: f64) -> Result<Vec<f64>> {
    let radius = (3. * sigma).ceil() as isize;
    let kernel: Vec<f64> = (-radius..=radius)
        .map(|x| (-(x * x) as f64 / (2. * sigma * sigma)).exp())
        .collect();
    let total: f64 = kernel.iter().sum();
    let pass = |src: &[f64], along_rows: bool| -> Result<Vec<f64>> {
        let mut out = vec![0.; src.len()];
        for c in 0..cols {
            for r in 0..rows {
                let i = r + c * rows;
                cx.poll(i)?;
                out[i] = kernel
                    .iter()
                    .zip(-radius..=radius)
                    .map(|(w, d)| {
                        let (rr, cc) = if along_rows {
                            (r as isize + d, c as isize)
                        } else {
                            (r as isize, c as isize + d)
                        };
                        w * at(src, rows, cols, rr, cc)
                    })
                    .sum::<f64>()
                    / total;
            }
        }
        Ok(out)
    };
    let first = pass(a, true)?;
    pass(&first, false)
}

fn canny(
    cx: &Cx,
    a: &[f64],
    rows: usize,
    cols: usize,
    threshold: Option<[f64; 2]>,
    sigma: f64,
    approx: bool,
) -> Result<(Vec<bool>, Vec<f64>)> {
    let n = rows * cols;
    let s = smooth(cx, a, rows, cols, sigma)?;
    let (mut gx, mut gy, mut mag) = (vec![0.; n], vec![0.; n], vec![0.; n]);
    for c in 0..cols {
        for r in 0..rows {
            let i = r + c * rows;
            let p = |dr: isize, dc: isize| at(&s, rows, cols, r as isize + dr, c as isize + dc);
            gx[i] = (p(0, 1) - p(0, -1)) / 2.;
            gy[i] = (p(1, 0) - p(-1, 0)) / 2.;
            mag[i] = if approx {
                gx[i].abs() + gy[i].abs()
            } else {
                gx[i].hypot(gy[i])
            };
        }
    }
    let max = mag.iter().copied().fold(0., f64::max);
    if max > 0. {
        mag.iter_mut().for_each(|v| *v /= max);
    }
    let [lo, hi] = match threshold {
        Some([lo, hi]) if !lo.is_nan() => [lo, hi],
        Some([_, hi]) => [0.4 * hi, hi],
        None => {
            // 64-bin histogram of the normalised magnitude; the high threshold
            // is the upper edge of the bin where 70 % of pixels are passed.
            let mut hist = [0usize; 64];
            for &v in &mag {
                hist[((v * 64.) as usize).min(63)] += 1;
            }
            let mut acc = 0;
            let mut k = 64;
            for (j, h) in hist.iter().enumerate() {
                acc += h;
                if acc as f64 > 0.7 * n as f64 {
                    k = j + 1;
                    break;
                }
            }
            let hi = k as f64 / 64.;
            [0.4 * hi, hi]
        }
    };
    // Non-maximum suppression along the gradient direction (four sectors).
    let mut keep = vec![false; n];
    for c in 0..cols {
        for r in 0..rows {
            let i = r + c * rows;
            cx.poll(i)?;
            let v = mag[i];
            if v <= lo {
                continue;
            }
            let angle = gy[i].atan2(gx[i]).to_degrees().rem_euclid(180.);
            let (dr, dc) = if !(22.5..157.5).contains(&angle) {
                (0, 1)
            } else if angle < 67.5 {
                (1, 1)
            } else if angle < 112.5 {
                (1, 0)
            } else {
                (1, -1)
            };
            let get = |sr: isize, sc: isize| {
                let (rr, cc) = (r as isize + sr, c as isize + sc);
                if rr < 0 || cc < 0 || rr >= rows as isize || cc >= cols as isize {
                    0.
                } else {
                    mag[rr as usize + cc as usize * rows]
                }
            };
            // The tolerance absorbs rounding on symmetric plateaus.
            keep[i] = v > get(-dr, -dc) + 1e-12 && v + 1e-12 >= get(dr, dc);
        }
    }
    // Hysteresis: weak pixels survive when 8-connected to a strong one.
    let mut mask = vec![false; n];
    let mut stack: Vec<usize> = (0..n).filter(|&i| keep[i] && mag[i] > hi).collect();
    for &i in &stack {
        mask[i] = true;
    }
    let mut steps = 0;
    while let Some(i) = stack.pop() {
        steps += 1;
        cx.poll(steps)?;
        let (r, c) = ((i % rows) as isize, (i / rows) as isize);
        for dr in -1..=1 {
            for dc in -1..=1 {
                let (rr, cc) = (r + dr, c + dc);
                if rr < 0 || cc < 0 || rr >= rows as isize || cc >= cols as isize {
                    continue;
                }
                let j = rr as usize + cc as usize * rows;
                if keep[j] && !mask[j] {
                    mask[j] = true;
                    stack.push(j);
                }
            }
        }
    }
    Ok((mask, vec![lo, hi]))
}

/// Laplacian of Gaussian edge detector (Marr-Hildreth, zero-mean LoG kernel
/// of size `2*ceil(3*sigma)+1` applied separably with replicated borders).
fn log_edges(
    cx: &Cx,
    a: &[f64],
    rows: usize,
    cols: usize,
    threshold: Option<[f64; 2]>,
    sigma: f64,
) -> Result<(Vec<bool>, Vec<f64>)> {
    let n = rows * cols;
    if n == 0 {
        let t = threshold.map(|[_, t]| t).unwrap_or(0.);
        return Ok((Vec::new(), vec![t]));
    }
    let radius = (3. * sigma).ceil() as isize;
    let klen = (2 * radius + 1) as usize;
    let s2 = sigma * sigma;
    let s4 = s2 * s2;
    let mut g1: Vec<f64> = (-radius..=radius)
        .map(|x| (-((x * x) as f64) / (2. * s2)).exp())
        .collect();
    let gsum: f64 = g1.iter().sum();
    for v in &mut g1 {
        *v /= gsum;
    }
    let k1: Vec<f64> = (-radius..=radius)
        .zip(&g1)
        .map(|(x, &g)| (((x * x) as f64 - s2) / s4) * g)
        .collect();
    let k1_sum: f64 = k1.iter().sum();
    let mean_shift = 2. * k1_sum / (klen * klen) as f64;
    let ones = vec![1.0; klen];

    let conv1d = |src: &[f64], kern: &[f64], along_rows: bool| -> Result<Vec<f64>> {
        let mut out = vec![0.; n];
        for c in 0..cols {
            for r in 0..rows {
                let i = r + c * rows;
                cx.poll(i)?;
                let mut acc = 0.;
                for (&w, d) in kern.iter().zip(-radius..=radius) {
                    let (rr, cc) = if along_rows {
                        (r as isize + d, c as isize)
                    } else {
                        (r as isize, c as isize + d)
                    };
                    acc += w * at(src, rows, cols, rr, cc);
                }
                out[i] = acc;
            }
        }
        Ok(out)
    };

    let g_rows = conv1d(a, &g1, true)?;
    let term1 = conv1d(&g_rows, &k1, false)?;
    let k_rows = conv1d(a, &k1, true)?;
    let term2 = conv1d(&k_rows, &g1, false)?;
    let box_rows = conv1d(a, &ones, true)?;
    let box_all = conv1d(&box_rows, &ones, false)?;

    let mut b = vec![0.; n];
    for i in 0..n {
        b[i] = term1[i] + term2[i] - mean_shift * box_all[i];
    }
    zero_crossings(cx, &b, rows, cols, threshold)
}

/// Zero-crossing edge detector with a user-supplied 2-D filter `h`.
fn zerocross_edges(
    cx: &Cx,
    a: &[f64],
    rows: usize,
    cols: usize,
    threshold: Option<[f64; 2]>,
    h: &(usize, usize, Vec<f64>),
) -> Result<(Vec<bool>, Vec<f64>)> {
    let n = rows * cols;
    if n == 0 {
        let t = threshold.map(|[_, t]| t).unwrap_or(0.);
        return Ok((Vec::new(), vec![t]));
    }
    let (hr, hc, ref hdata) = *h;
    if n.checked_mul(hdata.len()).is_none_or(|w| w > 100_000_000) {
        return cx.err("zerocross filter work limit exceeded");
    }
    let cr = (hr / 2) as isize;
    let cc = (hc / 2) as isize;
    let mut b = vec![0.; n];
    for c in 0..cols {
        for r in 0..rows {
            let i = r + c * rows;
            cx.poll(i)?;
            let mut acc = 0.;
            for jc in 0..hc {
                let dc = jc as isize - cc;
                for jr in 0..hr {
                    let dr = jr as isize - cr;
                    acc +=
                        hdata[jr + jc * hr] * at(a, rows, cols, r as isize + dr, c as isize + dc);
                }
            }
            b[i] = acc;
        }
    }
    zero_crossings(cx, &b, rows, cols, threshold)
}

/// Detect 1-pixel-wide zero crossings in a filtered image `b`.
fn zero_crossings(
    cx: &Cx,
    b: &[f64],
    rows: usize,
    cols: usize,
    threshold: Option<[f64; 2]>,
) -> Result<(Vec<bool>, Vec<f64>)> {
    let n = rows * cols;
    let max_abs = b.iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
    let thresh = match threshold {
        Some([_, t]) => t,
        None => {
            if n == 0 || max_abs <= 1e-14 {
                0.0
            } else {
                0.75 * b.iter().map(|v| v.abs()).sum::<f64>() / n as f64
            }
        }
    };
    let mut mask = vec![false; n];
    if max_abs <= 1e-14 {
        return Ok((mask, vec![thresh]));
    }
    let cutoff = thresh.max(1e-14);
    let in_bounds = |r: isize, c: isize| -> Option<f64> {
        if r >= 0 && c >= 0 && r < rows as isize && c < cols as isize {
            Some(b[r as usize + c as usize * rows])
        } else {
            None
        }
    };
    for c in 0..cols {
        for r in 0..rows {
            let i = r + c * rows;
            cx.poll(i)?;
            let v = b[i];
            let (ri, ci) = (r as isize, c as isize);
            mask[i] = if v > 0. {
                [(0, -1), (0, 1), (-1, 0), (1, 0)]
                    .into_iter()
                    .any(|(dr, dc)| {
                        in_bounds(ri + dr, ci + dc).is_some_and(|u| u < 0. && (v - u) > cutoff)
                    })
            } else if v == 0. {
                let pair = |d1: (isize, isize), d2: (isize, isize)| match (
                    in_bounds(ri + d1.0, ci + d1.1),
                    in_bounds(ri + d2.0, ci + d2.1),
                ) {
                    (Some(u1), Some(u2)) => u1 * u2 < 0. && (u1 - u2).abs() > cutoff,
                    _ => false,
                };
                pair((0, -1), (0, 1)) || pair((-1, 0), (1, 0))
            } else {
                false
            };
        }
    }
    Ok((mask, vec![thresh]))
}
