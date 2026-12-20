//! Corner detection and pixel-weight functions: `cornermetric`, `corner`,
//! `gradientweight`, and `graydiffweight`.
//!
//! Clean room:
//! - `cornermetric` / `corner`: Harris & Stephens (1988) and Shi & Tomasi (1994)
//!   structure-tensor corner metrics using `[-1 0 1]` central differences with
//!   replicated borders, separable smoothing (default `fspecial('gaussian', [5 1], 1.5)`),
//!   and 8-connected local-maximum peak extraction.
//! - `gradientweight`: weights from Gaussian-derivative gradient magnitude
//!   `W = max((1 - Gmag / maxG)^RolloffFactor, WeightCutoff)`.
//! - `graydiffweight`: weights from intensity difference `|I - ref|`
//!   `W = max(1 - (min(|I - ref|, GrayDifferenceCutoff) / scale)^RolloffFactor, WeightCutoff)`.

use super::{Cx, Img, check_elements, double, image_2d, numbers, scalar, text_of};
use crate::Result;
use crate::engine::Value;

#[derive(Clone, Copy, PartialEq)]
enum CornerMethod {
    Harris,
    MinimumEigenvalue,
}

/// Replicated-border sample of a column-major 2-D image.
fn at(a: &[f64], rows: usize, cols: usize, r: isize, c: isize) -> f64 {
    let r = r.clamp(0, rows as isize - 1) as usize;
    let c = c.clamp(0, cols as isize - 1) as usize;
    a[r + c * rows]
}

/// Separable 1-D correlation/filter with replicated borders.
/// Center element matches MATLAB `imfilter`: 0-based index `(kernel.len() - 1) / 2`.
fn filter_1d(
    cx: &Cx,
    src: &[f64],
    rows: usize,
    cols: usize,
    kernel: &[f64],
    along_rows: bool,
) -> Result<Vec<f64>> {
    let center = ((kernel.len() - 1) / 2) as isize;
    let mut out = vec![0.0; src.len()];
    for c in 0..cols {
        for r in 0..rows {
            let i = r + c * rows;
            cx.poll(i)?;
            let mut acc = 0.0;
            for (k, &w) in kernel.iter().enumerate() {
                let d = k as isize - center;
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
}

/// Normalized 1-D Gaussian kernel of length `len` and standard deviation `sigma`.
fn gaussian_1d(len: usize, sigma: f64) -> Vec<f64> {
    let half = (len as f64 - 1.0) / 2.0;
    let mut g: Vec<f64> = (0..len)
        .map(|i| {
            let x = i as f64 - half;
            (-(x * x) / (2.0 * sigma * sigma)).exp()
        })
        .collect();
    let sum: f64 = g.iter().sum();
    if sum > 0.0 {
        g.iter_mut().for_each(|v| *v /= sum);
    }
    g
}

/// Convert an image to `[0, 1]` double intensities (`im2double` convention).
fn im2double(cx: &Cx, img: &Img) -> Result<Vec<f64>> {
    let (low, width) = img.kind.range();
    let a: Vec<f64> = img.data.iter().map(|&v| (v - low) / width).collect();
    if a.iter().any(|v| !v.is_finite()) {
        return cx.err("the image must not contain NaN or Inf");
    }
    Ok(a)
}

/// Parse a 1-D finite numeric vector for `FilterCoefficients`.
fn parse_filter_coefficients(cx: &Cx, value: &Value) -> Result<Vec<f64>> {
    let dims_ok = match value {
        Value::Matrix(m) => m.dims().len() <= 2 && (m.rows() == 1 || m.cols() == 1),
        Value::Logical(l) => l.dims().len() <= 2 && (l.rows() == 1 || l.cols() == 1),
        Value::Container(crate::Array::Typed(t)) => {
            t.dims().len() <= 2 && (t.rows() == 1 || t.cols() == 1)
        }
        _ => false,
    };
    if !dims_ok {
        return cx.err("FilterCoefficients must be a non-empty 1-D vector");
    }
    let coeffs = numbers(cx, value, "FilterCoefficients")?;
    if coeffs.is_empty() || coeffs.iter().any(|v| !v.is_finite()) {
        return cx.err("FilterCoefficients must be a non-empty vector of finite values");
    }
    Ok(coeffs)
}

fn parse_sensitivity(cx: &Cx, value: &Value) -> Result<f64> {
    let k = scalar(cx, value, "SensitivityFactor")?;
    if !(k > 0.0 && k < 0.25) {
        return cx.err("SensitivityFactor must be a scalar in (0, 0.25)");
    }
    Ok(k)
}

fn parse_quality_level(cx: &Cx, value: &Value) -> Result<f64> {
    let q = scalar(cx, value, "QualityLevel")?;
    if !(q > 0.0 && q < 1.0) {
        return cx.err("QualityLevel must be a scalar in (0, 1)");
    }
    Ok(q)
}

fn parse_corner_method(cx: &Cx, name: &str) -> Result<CornerMethod> {
    match name.to_ascii_lowercase().as_str() {
        "harris" => Ok(CornerMethod::Harris),
        "minimumeigenvalue" => Ok(CornerMethod::MinimumEigenvalue),
        _ => cx.err(format!(
            "unknown method '{name}'; expected 'Harris' or 'MinimumEigenvalue'"
        )),
    }
}

fn is_corner_nv_key(s: &str, allow_quality: bool) -> bool {
    let low = s.to_ascii_lowercase();
    low == "filtercoefficients"
        || low == "sensitivityfactor"
        || (allow_quality && low == "qualitylevel")
}

/// Core structure-tensor corner response calculation.
fn compute_corner_metric(
    cx: &Cx,
    img: &Img,
    method: CornerMethod,
    filter_coeffs: &[f64],
    sensitivity: f64,
) -> Result<Vec<f64>> {
    let (rows, cols) = (img.rows(), img.cols());
    if rows == 0 || cols == 0 {
        return Ok(Vec::new());
    }
    check_elements(cx, rows * cols)?;
    let a = im2double(cx, img)?;
    let diff = [-1.0, 0.0, 1.0];
    let ix = filter_1d(cx, &a, rows, cols, &diff, false)?;
    let iy = filter_1d(cx, &a, rows, cols, &diff, true)?;
    let n = rows * cols;
    let mut ix2 = Vec::with_capacity(n);
    let mut iy2 = Vec::with_capacity(n);
    let mut ixy = Vec::with_capacity(n);
    for i in 0..n {
        ix2.push(ix[i] * ix[i]);
        iy2.push(iy[i] * iy[i]);
        ixy.push(ix[i] * iy[i]);
    }
    let smooth_2d = |v: Vec<f64>| -> Result<Vec<f64>> {
        let h = filter_1d(cx, &v, rows, cols, filter_coeffs, false)?;
        filter_1d(cx, &h, rows, cols, filter_coeffs, true)
    };
    let sxx = smooth_2d(ix2)?;
    let syy = smooth_2d(iy2)?;
    let sxy = smooth_2d(ixy)?;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        cx.poll(i)?;
        let (a_val, b_val, c_val) = (sxx[i], syy[i], sxy[i]);
        let r = match method {
            CornerMethod::Harris => {
                let det = a_val * b_val - c_val * c_val;
                let trace = a_val + b_val;
                det - sensitivity * trace * trace
            }
            CornerMethod::MinimumEigenvalue => {
                0.5 * ((a_val + b_val) - (a_val - b_val).hypot(2.0 * c_val))
            }
        };
        out.push(r);
    }
    Ok(out)
}

/// `C = cornermetric(I, ...)`
pub(super) fn cornermetric(cx: &Cx, args: &[Value]) -> Result<Value> {
    let img = image_2d(cx, &args[0])?;
    let mut method = CornerMethod::Harris;
    let mut filter_coeffs = gaussian_1d(5, 1.5);
    let mut sensitivity = 0.04;
    let mut rest = &args[1..];
    if let Some(first) = rest.first().and_then(text_of)
        && !is_corner_nv_key(&first, false)
    {
        method = parse_corner_method(cx, &first)?;
        rest = &rest[1..];
    }
    if !rest.len().is_multiple_of(2) {
        return cx.err("name-value arguments must come in pairs");
    }
    for pair in rest.as_chunks::<2>().0 {
        let Some(key) = text_of(&pair[0]) else {
            return cx.err("expected a parameter name");
        };
        match key.to_ascii_lowercase().as_str() {
            "filtercoefficients" => {
                filter_coeffs = parse_filter_coefficients(cx, &pair[1])?;
            }
            "sensitivityfactor" => {
                sensitivity = parse_sensitivity(cx, &pair[1])?;
            }
            _ => return cx.err(format!("unknown parameter '{key}'")),
        }
    }
    let metric = compute_corner_metric(cx, &img, method, &filter_coeffs, sensitivity)?;
    double(img.rows(), img.cols(), metric)
}

/// `C = corner(I, ...)`
pub(super) fn corner(cx: &Cx, args: &[Value]) -> Result<Value> {
    let img = image_2d(cx, &args[0])?;
    let mut method = CornerMethod::Harris;
    let mut n_max: usize = 200;
    let mut filter_coeffs = gaussian_1d(5, 1.5);
    let mut quality_level = 0.01;
    let mut sensitivity = 0.04;
    let mut rest = &args[1..];
    if let Some(first) = rest.first().and_then(text_of)
        && !is_corner_nv_key(&first, true)
    {
        method = parse_corner_method(cx, &first)?;
        rest = &rest[1..];
    }
    if let Some(next) = rest.first()
        && text_of(next).is_none()
    {
        let n = scalar(cx, next, "N")?;
        if !(n >= 1.0 && n.is_finite() && n.fract() == 0.0) {
            return cx.err("N must be a positive integer scalar");
        }
        n_max = (n as u64).min(usize::MAX as u64) as usize;
        rest = &rest[1..];
    }
    if !rest.len().is_multiple_of(2) {
        return cx.err("name-value arguments must come in pairs");
    }
    for pair in rest.as_chunks::<2>().0 {
        let Some(key) = text_of(&pair[0]) else {
            return cx.err("expected a parameter name");
        };
        match key.to_ascii_lowercase().as_str() {
            "filtercoefficients" => {
                filter_coeffs = parse_filter_coefficients(cx, &pair[1])?;
            }
            "qualitylevel" => {
                quality_level = parse_quality_level(cx, &pair[1])?;
            }
            "sensitivityfactor" => {
                sensitivity = parse_sensitivity(cx, &pair[1])?;
            }
            _ => return cx.err(format!("unknown parameter '{key}'")),
        }
    }
    let (rows, cols) = (img.rows(), img.cols());
    let metric = compute_corner_metric(cx, &img, method, &filter_coeffs, sensitivity)?;
    if rows == 0 || cols == 0 {
        return double(0, 2, Vec::new());
    }
    let max_m = metric.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if max_m <= 0.0 || !max_m.is_finite() {
        return double(0, 2, Vec::new());
    }
    let thresh = quality_level * max_m;
    let mut peaks: Vec<(f64, usize, usize)> = Vec::new();
    for c in 0..cols {
        for r in 0..rows {
            let idx = r + c * rows;
            cx.poll(idx)?;
            let v = metric[idx];
            if v <= thresh {
                continue;
            }
            let mut is_max = true;
            'nbr: for dc in -1isize..=1 {
                for dr in -1isize..=1 {
                    if dr == 0 && dc == 0 {
                        continue;
                    }
                    let rr = r as isize + dr;
                    let cc = c as isize + dc;
                    if rr >= 0
                        && cc >= 0
                        && rr < rows as isize
                        && cc < cols as isize
                        && metric[rr as usize + cc as usize * rows] > v
                    {
                        is_max = false;
                        break 'nbr;
                    }
                }
            }
            if is_max {
                peaks.push((v, c + 1, r + 1));
            }
        }
    }
    peaks.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    peaks.truncate(n_max);
    let q = peaks.len();
    let mut out = Vec::with_capacity(2 * q);
    out.extend(peaks.iter().map(|p| p.1 as f64));
    out.extend(peaks.iter().map(|p| p.2 as f64));
    double(q, 2, out)
}

/// `W = gradientweight(I, ...)`
pub(super) fn gradientweight(cx: &Cx, args: &[Value]) -> Result<Value> {
    let img = image_2d(cx, &args[0])?;
    let (rows, cols) = (img.rows(), img.cols());
    let mut sigma = 1.5;
    let mut rolloff = 3.0;
    let mut weight_cutoff = 0.25;
    let mut rest = &args[1..];
    if let Some(next) = rest.first()
        && text_of(next).is_none()
    {
        sigma = scalar(cx, next, "sigma")?;
        if !(sigma > 0.0 && sigma.is_finite() && sigma <= 64.0) {
            return cx.err("sigma must be a positive finite scalar at most 64");
        }
        rest = &rest[1..];
    }
    if !rest.len().is_multiple_of(2) {
        return cx.err("name-value arguments must come in pairs");
    }
    for pair in rest.as_chunks::<2>().0 {
        let Some(key) = text_of(&pair[0]) else {
            return cx.err("expected a parameter name");
        };
        match key.to_ascii_lowercase().as_str() {
            "rollofffactor" => {
                rolloff = scalar(cx, &pair[1], "RolloffFactor")?;
                if !(rolloff > 0.0 && rolloff.is_finite()) {
                    return cx.err("RolloffFactor must be a positive finite scalar");
                }
            }
            "weightcutoff" => {
                weight_cutoff = scalar(cx, &pair[1], "WeightCutoff")?;
                if !((0.0..1.0).contains(&weight_cutoff) && weight_cutoff.is_finite()) {
                    return cx.err("WeightCutoff must be a scalar in [0, 1)");
                }
            }
            _ => return cx.err(format!("unknown parameter '{key}'")),
        }
    }
    if rows == 0 || cols == 0 {
        return double(rows, cols, Vec::new());
    }
    check_elements(cx, rows * cols)?;
    let a = im2double(cx, &img)?;
    let radius = (3.0 * sigma).ceil().max(1.0) as isize;
    let len = (2 * radius + 1) as usize;
    let g = gaussian_1d(len, sigma);
    let dg: Vec<f64> = g
        .iter()
        .enumerate()
        .map(|(i, &gv)| {
            let x = i as isize - radius;
            -(x as f64) / (sigma * sigma) * gv
        })
        .collect();
    let gx_h = filter_1d(cx, &a, rows, cols, &dg, false)?;
    let gx = filter_1d(cx, &gx_h, rows, cols, &g, true)?;
    let gy_h = filter_1d(cx, &a, rows, cols, &g, false)?;
    let gy = filter_1d(cx, &gy_h, rows, cols, &dg, true)?;

    let n = rows * cols;
    let mut gmag = Vec::with_capacity(n);
    let mut max_g = 0.0_f64;
    for i in 0..n {
        let m = gx[i].hypot(gy[i]);
        max_g = max_g.max(m);
        gmag.push(m);
    }
    if max_g <= 1e-12 {
        return double(rows, cols, vec![1.0; n]);
    }
    let weights = gmag
        .into_iter()
        .map(|m| (1.0 - m / max_g).powf(rolloff).max(weight_cutoff))
        .collect();
    double(rows, cols, weights)
}

/// `W = graydiffweight(I, refGrayVal | mask | (C, R), ...)`
pub(super) fn graydiffweight(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.len() < 2 {
        return cx.err("expected graydiffweight(I, refGrayVal | mask | C, R, ...)");
    }
    let img = image_2d(cx, &args[0])?;
    let (rows, cols) = (img.rows(), img.cols());
    if img.data.iter().any(|v| !v.is_finite()) {
        return cx.err("the image must not contain NaN or Inf");
    }

    let (ref_val, rest) = match &args[1] {
        Value::Logical(l) => {
            if l.dims() != img.dims.as_slice() {
                return cx.err("mask must be the same size as I");
            }
            let mut sum = 0.0;
            let mut count = 0usize;
            for (&b, &v) in l.data().iter().zip(img.data.iter()) {
                if b != 0 {
                    sum += v;
                    count += 1;
                }
            }
            if count == 0 {
                return cx.err("mask must contain at least one true pixel");
            }
            (sum / count as f64, &args[2..])
        }
        second => {
            if let Some(third) = args.get(2)
                && text_of(third).is_none()
            {
                // (I, C, R, ...) form: 1-based column and row vectors.
                let c_vals = numbers(cx, second, "C")?;
                let r_vals = numbers(cx, third, "R")?;
                if c_vals.is_empty() || c_vals.len() != r_vals.len() {
                    return cx.err("C and R must be non-empty vectors of the same length");
                }
                let mut sum = 0.0;
                for (&c_f, &r_f) in c_vals.iter().zip(r_vals.iter()) {
                    if !c_f.is_finite()
                        || !r_f.is_finite()
                        || c_f.fract() != 0.0
                        || r_f.fract() != 0.0
                        || c_f < 1.0
                        || r_f < 1.0
                        || c_f > cols as f64
                        || r_f > rows as f64
                    {
                        return cx.err("C and R must contain valid 1-based pixel coordinates");
                    }
                    let c_idx = c_f as usize - 1;
                    let r_idx = r_f as usize - 1;
                    sum += img.data[r_idx + c_idx * rows];
                }
                (sum / c_vals.len() as f64, &args[3..])
            } else {
                let rv = scalar(cx, second, "refGrayVal")?;
                if !rv.is_finite() {
                    return cx.err("refGrayVal must be a finite scalar");
                }
                (rv, &args[2..])
            }
        }
    };

    let mut rolloff = 0.5;
    let mut weight_cutoff = 1e-4;
    let mut gray_diff_cutoff = f64::INFINITY;
    if !rest.len().is_multiple_of(2) {
        return cx.err("name-value arguments must come in pairs");
    }
    for pair in rest.as_chunks::<2>().0 {
        let Some(key) = text_of(&pair[0]) else {
            return cx.err("expected a parameter name");
        };
        match key.to_ascii_lowercase().as_str() {
            "rollofffactor" => {
                rolloff = scalar(cx, &pair[1], "RolloffFactor")?;
                if !(rolloff > 0.0 && rolloff.is_finite()) {
                    return cx.err("RolloffFactor must be a positive finite scalar");
                }
            }
            "weightcutoff" => {
                weight_cutoff = scalar(cx, &pair[1], "WeightCutoff")?;
                if !((0.0..1.0).contains(&weight_cutoff) && weight_cutoff.is_finite()) {
                    return cx.err("WeightCutoff must be a scalar in [0, 1)");
                }
            }
            "graydifferencecutoff" => {
                gray_diff_cutoff = scalar(cx, &pair[1], "GrayDifferenceCutoff")?;
                if !(gray_diff_cutoff > 0.0 && !gray_diff_cutoff.is_nan()) {
                    return cx.err("GrayDifferenceCutoff must be positive");
                }
            }
            _ => return cx.err(format!("unknown parameter '{key}'")),
        }
    }

    if rows == 0 || cols == 0 {
        return double(rows, cols, Vec::new());
    }
    check_elements(cx, rows * cols)?;
    let n = rows * cols;
    let mut diffs = Vec::with_capacity(n);
    let mut max_d = 0.0_f64;
    for (i, &v) in img.data.iter().enumerate() {
        cx.poll(i)?;
        let d = (v - ref_val).abs().min(gray_diff_cutoff);
        max_d = max_d.max(d);
        diffs.push(d);
    }
    let scale = if gray_diff_cutoff.is_finite() {
        gray_diff_cutoff
    } else if max_d > 0.0 {
        max_d
    } else {
        return double(rows, cols, vec![1.0; n]);
    };
    let weights = diffs
        .into_iter()
        .map(|d| (1.0 - (d / scale).powf(rolloff)).max(weight_cutoff))
        .collect();
    double(rows, cols, weights)
}
