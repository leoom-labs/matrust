//! `imfindcircles`: circular Hough transform on the image gradient.
//!
//! Clean room: documented behaviour only (signatures, defaults, output shapes,
//! name-values) plus published methods: Atherton & Kerbyson, "Size invariant
//! circle detection", Image and Vision Computing 17(11), 1999 (phase-coded
//! accumulator: one complex accumulator whose phase encodes log radius); and
//! Yuen, Princen, Illingworth & Kittler, "Comparative study of Hough transform
//! methods for circle finding", Image and Vision Computing 8(1), 1990 (two-stage
//! method: centres from the accumulator, then each radius from a radial
//! histogram of the edge pixels around the centre).
//!
//! Pipeline: grayscale in [0, 1] -> 5-tap Gaussian smoothing (sigma 1, replicated
//! borders) -> Sobel gradient -> edge pixels where the gradient magnitude
//! (scaled by its maximum) exceeds EdgeThreshold (default: Otsu threshold of the
//! scaled magnitude) -> each edge pixel votes along its gradient direction
//! (towards brighter pixels for 'bright', away for 'dark') at radii from Rmin to
//! Rmax in 0.5 px steps, weighted by its scaled gradient magnitude.  The vote
//! weight is normalised so a full high-contrast circle scores about 1 for any
//! radius; a partial or low-contrast circle scores proportionally less.  Peaks
//! with metric >= 1 - Sensitivity are kept, strongest first.
use super::{Cx, Img, Kind, check_elements, double, image, numbers, scalar, text_of};
use crate::Result;
use crate::engine::Value;

/// rgb2gray weights (documented coefficients of the luma transform).
const GRAY: [f64; 3] = [0.298936021293775, 0.587043074451121, 0.114020904255103];
/// Radius sampling step along each vote ray (pixels).
const STEP: f64 = 0.5;
/// Edge pixels per unit circumference times the mean scaled gradient of a
/// high-contrast step edge after smoothing (calibrated on drawn disks of radius
/// 5..45, see tool/refs/image/circles_fmm.py and the step notes).
const BAND: f64 = 1.75;

#[derive(Clone, Copy, PartialEq)]
enum Method {
    PhaseCode,
    TwoStage,
}

/// Outputs of one call: centres (x, y), radii, metrics and an optional warning.
pub(super) struct Circles {
    pub(super) values: Vec<Value>,
    pub(super) warning: Option<String>,
}

/// Half-width of the window (pixels) that gathers the scattered votes of a
/// circle of radius `r` (Sobel directions scatter by a few degrees).
fn window(r: f64) -> f64 {
    (0.12 * r).max(1.5)
}

/// `[centers, radii, metric] = imfindcircles(A, radius | [rmin rmax], Name, Value)`
pub(super) fn imfindcircles(cx: &Cx, args: &[Value]) -> Result<Circles> {
    if args.len() < 2 {
        return cx.err("expected imfindcircles(A, radiusRange)");
    }
    let (rows, cols, gray) = grayscale(cx, &args[0])?;
    let radius = numbers(cx, &args[1], "radius range")?;
    let (rmin, rmax) = match radius.as_slice() {
        [r] => (*r, *r),
        [a, b] => (*a, *b),
        _ => return cx.err("radius range must be a scalar or a 2-element vector [rmin rmax]"),
    };
    if !(rmin.is_finite() && rmax.is_finite())
        || rmin <= 0.
        || rmin.fract() != 0.
        || rmax.fract() != 0.
    {
        return cx.err("radius values must be positive integers");
    }
    if rmin > rmax {
        return cx.err("radius range must satisfy rmin <= rmax");
    }
    let mut polarity = 1.;
    let mut method = Method::PhaseCode;
    let mut sensitivity = 0.85;
    let mut edge_threshold = None;
    let rest = &args[2..];
    if !rest.len().is_multiple_of(2) {
        return cx.err("name-value arguments must come in pairs");
    }
    for pair in rest.as_chunks::<2>().0 {
        let Some(key) = text_of(&pair[0]) else {
            return cx.err("expected a parameter name");
        };
        let choice = || {
            text_of(&pair[1])
                .map(|s| s.to_ascii_lowercase())
                .ok_or_else(|| format!("{}: {key} must be text", cx.name))
        };
        match key.to_ascii_lowercase().as_str() {
            "objectpolarity" => {
                polarity = match choice()?.as_str() {
                    "bright" => 1.,
                    "dark" => -1.,
                    _ => return cx.err("ObjectPolarity must be 'bright' or 'dark'"),
                }
            }
            "method" => {
                method = match choice()?.as_str() {
                    "phasecode" => Method::PhaseCode,
                    "twostage" => Method::TwoStage,
                    _ => return cx.err("Method must be 'PhaseCode' or 'TwoStage'"),
                }
            }
            "sensitivity" => {
                sensitivity = scalar(cx, &pair[1], "Sensitivity")?;
                if !(0. ..=1.).contains(&sensitivity) {
                    return cx.err("Sensitivity must be a scalar in [0, 1]");
                }
            }
            "edgethreshold" => {
                let t = numbers(cx, &pair[1], "EdgeThreshold")?;
                match t.as_slice() {
                    [] => edge_threshold = None,
                    [t] if (0. ..=1.).contains(t) => edge_threshold = Some(*t),
                    _ => return cx.err("EdgeThreshold must be a scalar in [0, 1] or []"),
                }
            }
            _ => return cx.err(format!("unknown parameter '{key}'")),
        }
    }
    let warning = if rmax < 3. {
        Some(format!(
            "{}: radius values below 3 pixels may give inaccurate results",
            cx.name
        ))
    } else if rmax > 3. * rmin {
        Some(format!(
            "{}: a radius range with rmax > 3*rmin may reduce accuracy; split it into smaller ranges",
            cx.name
        ))
    } else {
        None
    };
    let found = detect(
        cx,
        rows,
        cols,
        &gray,
        Params {
            rmin,
            rmax,
            polarity,
            method,
            sensitivity,
            edge_threshold,
        },
    )?;
    let k = found.len();
    let mut centres = Vec::with_capacity(2 * k);
    centres.extend(found.iter().map(|c| c.x));
    centres.extend(found.iter().map(|c| c.y));
    Ok(Circles {
        values: vec![
            double(k, 2, centres)?,
            double(k, 1, found.iter().map(|c| c.r).collect())?,
            double(k, 1, found.iter().map(|c| c.metric).collect())?,
        ],
        warning,
    })
}

/// A 2-D grayscale or RGB image as [0, 1] intensities (class range scaling).
fn grayscale(cx: &Cx, value: &Value) -> Result<(usize, usize, Vec<f64>)> {
    let img: Img = image(cx, value)?;
    let (rows, cols) = (img.rows(), img.cols());
    let planes = if img.dims.len() > 2 { img.planes() } else { 1 };
    if img.dims.len() > 3 || (planes != 1 && planes != 3) {
        return cx.err("A must be a 2-D grayscale, logical or M-by-N-by-3 RGB image");
    }
    let (low, width) = match img.kind {
        Kind::Int(_) => img.kind.range(),
        _ => (0., 1.),
    };
    let n = rows * cols;
    let mut gray = vec![0.; n];
    for (p, &w) in GRAY.iter().enumerate().take(planes) {
        let weight = if planes == 1 { 1. } else { w };
        for (i, g) in gray.iter_mut().enumerate() {
            *g += weight * (img.data[p * n + i] - low) / width;
        }
    }
    if gray.iter().any(|v| !v.is_finite()) {
        return cx.err("A must not contain NaN or Inf");
    }
    Ok((rows, cols, gray))
}

struct Params {
    rmin: f64,
    rmax: f64,
    polarity: f64,
    method: Method,
    sensitivity: f64,
    edge_threshold: Option<f64>,
}

struct Circle {
    x: f64,
    y: f64,
    r: f64,
    metric: f64,
}

/// Replicated-border sample.
fn at(a: &[f64], rows: usize, cols: usize, r: isize, c: isize) -> f64 {
    let r = r.clamp(0, rows as isize - 1) as usize;
    let c = c.clamp(0, cols as isize - 1) as usize;
    a[r + c * rows]
}

/// Gaussian (sigma 1, 5 taps) smoothing then Sobel derivatives along columns
/// (x, to the right) and rows (y, downwards), both divided by 8.
fn gradient(cx: &Cx, rows: usize, cols: usize, a: &[f64]) -> Result<(Vec<f64>, Vec<f64>)> {
    let k: Vec<f64> = {
        let raw: Vec<f64> = (-2..=2)
            .map(|i: i32| (-(i * i) as f64 / 2.).exp())
            .collect();
        let s: f64 = raw.iter().sum();
        raw.iter().map(|v| v / s).collect()
    };
    let n = rows * cols;
    let mut tmp = vec![0.; n];
    let mut sm = vec![0.; n];
    for c in 0..cols {
        for r in 0..rows {
            cx.poll(r + c * rows)?;
            tmp[r + c * rows] = (0..5)
                .map(|j| k[j] * at(a, rows, cols, r as isize + j as isize - 2, c as isize))
                .sum();
        }
    }
    for c in 0..cols {
        for r in 0..rows {
            sm[r + c * rows] = (0..5)
                .map(|j| k[j] * at(&tmp, rows, cols, r as isize, c as isize + j as isize - 2))
                .sum();
        }
    }
    let mut gx = vec![0.; n];
    let mut gy = vec![0.; n];
    for c in 0..cols {
        for r in 0..rows {
            cx.poll(r + c * rows)?;
            let s = |dr: isize, dc: isize| at(&sm, rows, cols, r as isize + dr, c as isize + dc);
            gx[r + c * rows] =
                (s(-1, 1) + 2. * s(0, 1) + s(1, 1) - s(-1, -1) - 2. * s(0, -1) - s(1, -1)) / 8.;
            gy[r + c * rows] =
                (s(1, -1) + 2. * s(1, 0) + s(1, 1) - s(-1, -1) - 2. * s(-1, 0) - s(-1, 1)) / 8.;
        }
    }
    Ok((gx, gy))
}

fn detect(cx: &Cx, rows: usize, cols: usize, a: &[f64], p: Params) -> Result<Vec<Circle>> {
    let n = rows * cols;
    if n == 0 {
        return Ok(Vec::new());
    }
    check_elements(cx, 8 * n)?;
    let (gx, gy) = gradient(cx, rows, cols, a)?;
    let g: Vec<f64> = gx.iter().zip(&gy).map(|(x, y)| x.hypot(*y)).collect();
    let gmax = g.iter().copied().fold(0., f64::max);
    if gmax <= 0. {
        return Ok(Vec::new());
    }
    let gn: Vec<f64> = g.iter().map(|v| v / gmax).collect();
    let threshold = match p.edge_threshold {
        Some(t) => t,
        None => {
            let scaled = Img {
                dims: vec![rows, cols],
                data: gn.clone(),
                kind: Kind::Double,
            };
            super::hist::otsu(&super::hist::counts(cx, &scaled, 256)?).0
        }
    };
    let edge: Vec<bool> = gn.iter().map(|&v| v > threshold).collect();

    // Radius samples, widened by the gathering window so a circle at Rmin or
    // Rmax collects the same share of votes as one inside the range.
    let lo = (p.rmin - window(p.rmin)).max(1.);
    let hi = p.rmax + window(p.rmax);
    let mid = (lo * hi).sqrt();
    let span = (hi / lo).ln();
    let kappa = (1.8 * std::f64::consts::PI / span).min(5.);
    let n_samples = checked_count(cx, ((hi + 1e-9 - lo) / STEP).floor() + 1., 4)?;
    let samples: Vec<(f64, f64, f64, f64)> = (0..n_samples)
        .map(|i| lo + STEP * i as f64)
        .take_while(|r| *r <= hi + 1e-9)
        .map(|r| {
            let phase = kappa * (r / mid).ln();
            let w = STEP / (2. * std::f64::consts::PI * r * 2. * window(r) * BAND);
            (r, w * phase.cos(), w * phase.sin(), w)
        })
        .collect();
    let mut re = vec![0.; n];
    let mut im = vec![0.; n];
    for i in 0..n {
        if i.is_multiple_of(256) {
            cx.check()?;
        }
        if !edge[i] {
            continue;
        }
        let (r0, c0) = ((i % rows) as f64, (i / rows) as f64);
        let ux = p.polarity * gx[i] / g[i];
        let uy = p.polarity * gy[i] / g[i];
        for &(r, wc, ws, _) in &samples {
            let (x, y) = (c0 + r * ux, r0 + r * uy);
            let (xf, yf) = (x.floor(), y.floor());
            let (fx, fy) = (x - xf, y - yf);
            for (dy, wy) in [(0., 1. - fy), (1., fy)] {
                let rr = yf + dy;
                if rr < 0. || rr >= rows as f64 {
                    continue;
                }
                for (dx, wx) in [(0., 1. - fx), (1., fx)] {
                    let cc = xf + dx;
                    if cc < 0. || cc >= cols as f64 {
                        continue;
                    }
                    let j = rr as usize + cc as usize * rows;
                    let s = gn[i] * wx * wy;
                    re[j] += s * wc;
                    im[j] += s * ws;
                }
            }
        }
    }
    let decode = |re: f64, im: f64| (mid * (im.atan2(re) / kappa).exp()).clamp(p.rmin, p.rmax);

    // 3x3 box sums (zero outside) locate candidate peaks.
    let mut box_re = vec![0.; n];
    let mut box_im = vec![0.; n];
    for c in 0..cols {
        for r in 0..rows {
            let mut s = (0., 0.);
            for cc in c.saturating_sub(1)..(c + 2).min(cols) {
                for rr in r.saturating_sub(1)..(r + 2).min(rows) {
                    s.0 += re[rr + cc * rows];
                    s.1 += im[rr + cc * rows];
                }
            }
            box_re[r + c * rows] = s.0;
            box_im[r + c * rows] = s.1;
        }
    }
    let mag: Vec<f64> = box_re
        .iter()
        .zip(&box_im)
        .map(|(a, b)| a.hypot(*b))
        .collect();
    let floor = 1. - p.sensitivity;
    let mut found: Vec<Circle> = Vec::new();
    for c in 0..cols {
        for r in 0..rows {
            let i = r + c * rows;
            cx.poll(i)?;
            let v = mag[i];
            if v <= 1e-12 {
                continue;
            }
            let mut peak = true;
            'n: for cc in c.saturating_sub(1)..(c + 2).min(cols) {
                for rr in r.saturating_sub(1)..(r + 2).min(rows) {
                    if mag[rr + cc * rows] > v {
                        peak = false;
                        break 'n;
                    }
                }
            }
            if !peak {
                continue;
            }
            // Gather the votes of the window that matches the radius estimate.
            let rad = decode(box_re[i], box_im[i]);
            let h = window(rad);
            let reach = h.ceil() as usize;
            let mut sum = (0., 0.);
            for cc in c.saturating_sub(reach)..(c + reach + 1).min(cols) {
                for rr in r.saturating_sub(reach)..(r + reach + 1).min(rows) {
                    let (dr, dc) = (rr as f64 - r as f64, cc as f64 - c as f64);
                    if dr * dr + dc * dc <= h * h {
                        sum.0 += re[rr + cc * rows];
                        sum.1 += im[rr + cc * rows];
                    }
                }
            }
            let metric = sum.0.hypot(sum.1);
            if metric < floor || metric <= 0. {
                continue;
            }
            // Sub-pixel centre: centroid of |acc|^2 over the window, re-centred 4 times.
            let (mut x0, mut y0) = (c as f64, r as f64);
            for _ in 0..4 {
                let (mut sw, mut sx, mut sy) = (0., 0., 0.);
                let (cl, rl) = (
                    (x0 - h - 1.).max(0.) as usize,
                    (y0 - h - 1.).max(0.) as usize,
                );
                let (ch, rh) = (
                    ((x0 + h + 2.) as usize).min(cols),
                    ((y0 + h + 2.) as usize).min(rows),
                );
                for cc in cl..ch {
                    for rr in rl..rh {
                        let (dr, dc) = (rr as f64 - y0, cc as f64 - x0);
                        if dr * dr + dc * dc <= h * h {
                            let j = rr + cc * rows;
                            let m = re[j] * re[j] + im[j] * im[j];
                            sw += m;
                            sx += m * cc as f64;
                            sy += m * rr as f64;
                        }
                    }
                }
                if sw <= 0. {
                    break;
                }
                (x0, y0) = (sx / sw, sy / sw);
            }
            found.push(Circle {
                x: x0 + 1.,
                y: y0 + 1.,
                r: decode(sum.0, sum.1),
                metric,
            });
        }
    }
    found.sort_by(|a, b| b.metric.total_cmp(&a.metric));
    // Keep the strongest of peaks closer than rmin (one circle, scattered votes).
    let near = p.rmin.max(2.);
    let mut kept: Vec<Circle> = Vec::new();
    for c in found {
        if kept.iter().all(|k| (k.x - c.x).hypot(k.y - c.y) >= near) {
            kept.push(c);
        }
    }
    if p.method == Method::TwoStage {
        for c in &mut kept {
            c.r = radial_stage(cx, rows, cols, &edge, &gx, &gy, &g, gmax, c, &p, lo, hi)?;
        }
    }
    Ok(kept)
}

/// Check an `f64` item count (scaled to 8-byte units) against `cx.max_elements` before allocating.
fn checked_count(cx: &Cx, count: f64, units_per_item: usize) -> Result<usize> {
    let n = if !count.is_finite() || count < 0. || count > usize::MAX as f64 {
        usize::MAX
    } else {
        count as usize
    };
    check_elements(cx, n.saturating_mul(units_per_item))?;
    Ok(n)
}

/// Second stage of the two-stage method: weighted histogram (0.5 px bins) of
/// the distances from the centre to edge pixels whose gradient points along
/// the radius (within ~25 degrees, sign by polarity); the radius is the
/// weighted mean distance around the [1 2 1]-smoothed histogram peak.
#[allow(clippy::too_many_arguments)]
fn radial_stage(
    cx: &Cx,
    rows: usize,
    cols: usize,
    edge: &[bool],
    gx: &[f64],
    gy: &[f64],
    g: &[f64],
    gmax: f64,
    c: &Circle,
    p: &Params,
    lo: f64,
    hi: f64,
) -> Result<f64> {
    let bins = checked_count(cx, ((hi - lo) / STEP).floor() + 1., 2)?;
    let mut h = vec![0.; bins];
    let mut hs = vec![0.; bins];
    let (x, y) = (c.x - 1., c.y - 1.);
    let r0 = (y - hi).floor().max(0.) as usize;
    let r1 = ((y + hi).ceil() as usize).min(rows - 1);
    let c0 = (x - hi).floor().max(0.) as usize;
    let c1 = ((x + hi).ceil() as usize).min(cols - 1);
    for cc in c0..=c1 {
        cx.check()?;
        for rr in r0..=r1 {
            let i = rr + cc * rows;
            if !edge[i] {
                continue;
            }
            let (dx, dy) = (x - cc as f64, y - rr as f64);
            let d = dx.hypot(dy);
            if d < lo || d > hi {
                continue;
            }
            let cos = p.polarity * (gx[i] * dx + gy[i] * dy) / (g[i] * d);
            if cos < 0.9 {
                continue;
            }
            let k = ((d - lo) / STEP + 0.5).floor() as usize;
            if k >= bins {
                continue;
            }
            let w = g[i] / gmax / d;
            h[k] += w;
            hs[k] += w * d;
        }
    }
    let smooth = |k: usize| {
        let left = if k > 0 { h[k - 1] } else { 0. };
        let right = h.get(k + 1).copied().unwrap_or(0.);
        left + 2. * h[k] + right
    };
    let best = (0..bins).fold(0, |b, k| if smooth(k) > smooth(b) { k } else { b });
    let (a, b) = (best.saturating_sub(2), (best + 3).min(bins));
    let total: f64 = h[a..b].iter().sum();
    if total <= 0. {
        return Ok(c.r);
    }
    Ok((hs[a..b].iter().sum::<f64>() / total).clamp(p.rmin, p.rmax))
}
