//! Standard Hough transform, peak detection and line segment extraction.
//!
//! Clean room: implements the documented behaviour of `hough`, `houghpeaks`,
//! and `houghlines` (Duda & Hart, "Use of the Hough transformation to detect
//! lines and curves in pictures", CACM 15(1), 1972):
//! - `hough`: `rho = x*cos(theta) + y*sin(theta)` with `x = col - 1`,
//!   `y = row - 1`, `theta` in degrees `[-90, 90)`, and `rho` in `-D:res:D`
//!   where `D = res * ceil(norm(size(BW) - 1) / res)`.
//! - `houghpeaks`: greedy maximum selection with neighbourhood suppression
//!   and antisymmetric wrap-around at the `theta` boundaries.
//! - `houghlines`: groups nonzero pixels mapping to each peak bin, orders
//!   them along the line, splits at gaps `>= FillGap`, and keeps segments of
//!   length `>= MinLength`.

use std::sync::Arc;

use super::{Cx, check_elements, double, image_2d, mask_2d, numbers, scalar, text_of};
use crate::engine::Value;
use crate::{Array, Matrix, Result, StructArray};

/// `[H, theta, rho] = hough(BW, 'RhoResolution', r, 'Theta', t)`.
pub(super) fn hough(cx: &Cx, args: &[Value]) -> Result<Vec<Value>> {
    if !(args.len() - 1).is_multiple_of(2) {
        return cx.err("name-value arguments must come in pairs");
    }
    let (rows, cols, mask) = mask_2d(cx, &args[0])?;
    let mut rho_res = 1.0_f64;
    let mut theta: Option<Vec<f64>> = None;

    for pair in args[1..].as_chunks::<2>().0 {
        let key = option_name(cx, &pair[0])?;
        if key.eq_ignore_ascii_case("RhoResolution") {
            rho_res = scalar(cx, &pair[1], "RhoResolution")?;
        } else if key.eq_ignore_ascii_case("Theta") {
            theta = Some(theta_vector(cx, &pair[1])?);
        } else {
            return cx.err(format!("unknown option '{key}'"));
        }
    }

    let size_norm = (rows as f64).hypot(cols as f64);
    if !rho_res.is_finite() || rho_res <= 0.0 || rho_res >= size_norm {
        return cx.err("RhoResolution must be > 0 and < norm(size(BW))");
    }

    let theta = match theta {
        Some(t) => t,
        None => (-90..=89).map(f64::from).collect(),
    };

    let diag = ((rows.saturating_sub(1)) as f64).hypot((cols.saturating_sub(1)) as f64);
    let m_f = (diag / rho_res).ceil();
    if !m_f.is_finite() || m_f > (usize::MAX / 2) as f64 {
        check_elements(cx, usize::MAX)?;
    }
    let m = m_f as usize;
    let d = rho_res * (m as f64);
    let nrho = match m.checked_mul(2).and_then(|v| v.checked_add(1)) {
        Some(n) => n,
        None => {
            check_elements(cx, usize::MAX)?;
            unreachable!();
        }
    };
    let ntheta = theta.len();
    check_elements(cx, nrho)?;
    check_elements(cx, nrho.saturating_mul(ntheta))?;

    let rho: Vec<f64> = (0..nrho)
        .map(|k| {
            if k == m {
                0.0
            } else {
                -d + (k as f64) * rho_res
            }
        })
        .collect();

    let mut fg = Vec::new();
    for c in 0..cols {
        for r in 0..rows {
            if mask[c * rows + r] {
                fg.push((c as f64, r as f64));
            }
        }
    }

    let mut h = vec![0.0_f64; nrho * ntheta];
    let rho_min = -d;
    for (ti, &t_deg) in theta.iter().enumerate() {
        cx.poll(ti)?;
        let (sin_t, cos_t) = t_deg.to_radians().sin_cos();
        let col_offset = ti * nrho;
        for &(x, y) in &fg {
            let bin = quantize_rho(x * cos_t + y * sin_t, rho_min, rho_res, nrho);
            h[col_offset + bin] += 1.0;
        }
    }

    Ok(vec![
        double(nrho, ntheta, h)?,
        double(1, ntheta, theta)?,
        double(1, nrho, rho)?,
    ])
}

/// `P = houghpeaks(H, numpeaks, 'Threshold', t, 'NHoodSize', sz, 'Theta', theta)`.
pub(super) fn houghpeaks(cx: &Cx, args: &[Value]) -> Result<Value> {
    let img = image_2d(cx, &args[0])?;
    let rows = img.rows();
    let cols = img.cols();

    let mut numpeaks = 1_usize;
    let mut opt_start = 1_usize;
    if args.len() > 1 && text_of(&args[1]).is_none() {
        let n = scalar(cx, &args[1], "numpeaks")?;
        if !n.is_finite() || n < 1.0 || n.fract() != 0.0 {
            return cx.err("numpeaks must be a positive integer");
        }
        numpeaks = n as usize;
        opt_start = 2;
    }

    if !(args.len() - opt_start).is_multiple_of(2) {
        return cx.err("name-value arguments must come in pairs");
    }

    let max_h = img
        .data
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(f64::NEG_INFINITY, f64::max);
    let mut threshold = if max_h.is_finite() { 0.5 * max_h } else { 0.0 };
    let mut nhood = [default_nhood(rows), default_nhood(cols)];

    for pair in args[opt_start..].as_chunks::<2>().0 {
        let key = option_name(cx, &pair[0])?;
        if key.eq_ignore_ascii_case("Threshold") {
            let t = scalar(cx, &pair[1], "Threshold")?;
            if !t.is_finite() || t < 0.0 {
                return cx.err("Threshold must be a nonnegative scalar");
            }
            threshold = t;
        } else if key.eq_ignore_ascii_case("NHoodSize") {
            let v = vector_1d(cx, &pair[1], "NHoodSize")?;
            if v.len() != 2
                || v.iter().any(|&x| {
                    !x.is_finite()
                        || x < 1.0
                        || x.fract() != 0.0
                        || x >= 9_007_199_254_740_992.0
                        || (x as usize).is_multiple_of(2)
                })
            {
                return cx.err("NHoodSize must be a 2-element vector of positive odd integers");
            }
            let sz = [v[0] as usize, v[1] as usize];
            if sz[0] > rows || sz[1] > cols {
                return cx.err("NHoodSize must not exceed size(H)");
            }
            nhood = sz;
        } else if key.eq_ignore_ascii_case("Theta") {
            let t = theta_vector(cx, &pair[1])?;
            if t.len() != cols {
                return cx.err("Theta length must match size(H, 2)");
            }
        } else {
            return cx.err(format!("unknown option '{key}'"));
        }
    }

    if rows == 0 || cols == 0 {
        return double(0, 2, Vec::new());
    }

    let mut work = img.data;
    let hr = (nhood[0] - 1) / 2;
    let hc = (nhood[1] - 1) / 2;
    let mut peak_rows = Vec::new();
    let mut peak_cols = Vec::new();

    for step in 0..numpeaks {
        cx.poll(step)?;
        let mut best_idx = None;
        let mut best_val = f64::NEG_INFINITY;
        for (i, &v) in work.iter().enumerate() {
            if v.is_finite() && v > best_val {
                best_val = v;
                best_idx = Some(i);
            }
        }
        let Some(idx) = best_idx else {
            break;
        };
        if best_val < threshold {
            break;
        }
        let r = idx % rows;
        let c = idx / rows;
        peak_rows.push((r + 1) as f64);
        peak_cols.push((c + 1) as f64);

        // Suppress neighbourhood; wrapping across theta boundaries flips rho.
        for (dc_i, dc) in (-(hc as isize)..=(hc as isize)).enumerate() {
            cx.poll(dc_i)?;
            let cc_raw = c as isize + dc;
            let wraps = cc_raw.div_euclid(cols as isize);
            let cc = cc_raw.rem_euclid(cols as isize) as usize;
            let flip_rho = wraps.rem_euclid(2) != 0;
            for dr in -(hr as isize)..=(hr as isize) {
                let rr_raw = r as isize + dr;
                let rr = if flip_rho {
                    (rows as isize - 1) - rr_raw
                } else {
                    rr_raw
                };
                if rr >= 0 && rr < rows as isize {
                    work[cc * rows + rr as usize] = f64::NEG_INFINITY;
                }
            }
        }
    }

    let q = peak_rows.len();
    let mut out = peak_rows;
    out.extend(peak_cols);
    double(q, 2, out)
}

/// `lines = houghlines(BW, theta, rho, peaks, 'FillGap', g, 'MinLength', l)`.
pub(super) fn houghlines(cx: &Cx, args: &[Value]) -> Result<Value> {
    if args.len() < 4 || !(args.len() - 4).is_multiple_of(2) {
        return cx.err("expected houghlines(BW, theta, rho, peaks, ...)");
    }
    let (rows, cols, mask) = mask_2d(cx, &args[0])?;
    let theta = theta_vector(cx, &args[1])?;
    let rho = vector_1d(cx, &args[2], "rho")?;
    if rho.is_empty() || rho.iter().any(|v| !v.is_finite()) {
        return cx.err("rho must be a non-empty finite vector");
    }
    let peaks_img = image_2d(cx, &args[3])?;
    let q = peaks_img.rows();
    if !(peaks_img.data.is_empty() || peaks_img.cols() == 2) {
        return cx.err("peaks must be a Q-by-2 matrix");
    }

    let mut fill_gap = 20.0_f64;
    let mut min_length = 40.0_f64;
    for pair in args[4..].as_chunks::<2>().0 {
        let key = option_name(cx, &pair[0])?;
        if key.eq_ignore_ascii_case("FillGap") {
            fill_gap = scalar(cx, &pair[1], "FillGap")?;
            if !fill_gap.is_finite() || fill_gap <= 0.0 {
                return cx.err("FillGap must be a positive scalar");
            }
        } else if key.eq_ignore_ascii_case("MinLength") {
            min_length = scalar(cx, &pair[1], "MinLength")?;
            if !min_length.is_finite() || min_length <= 0.0 {
                return cx.err("MinLength must be a positive scalar");
            }
        } else {
            return cx.err(format!("unknown option '{key}'"));
        }
    }

    let names = vec![
        "point1".to_string(),
        "point2".to_string(),
        "theta".to_string(),
        "rho".to_string(),
    ];
    if peaks_img.data.is_empty() || rows == 0 || cols == 0 {
        return Ok(Value::Container(Array::Struct(StructArray::from_slots(
            0,
            0,
            names,
            Vec::new(),
            cx.cancel,
        )?)));
    }

    let mut peak_pairs = Vec::with_capacity(q);
    for i in 0..q {
        let rv = peaks_img.data[i];
        let tv = peaks_img.data[q + i];
        if !rv.is_finite()
            || !tv.is_finite()
            || rv.fract() != 0.0
            || tv.fract() != 0.0
            || rv < 1.0
            || tv < 1.0
            || (rv as usize) > rho.len()
            || (tv as usize) > theta.len()
        {
            return cx.err("peaks indices must be valid 1-based integers into rho and theta");
        }
        peak_pairs.push((rv as usize - 1, tv as usize - 1));
    }

    let rho_res = if rho.len() > 1 {
        let step = (rho[rho.len() - 1] - rho[0]) / (rho.len() - 1) as f64;
        if !step.is_finite() || step <= 0.0 {
            return cx.err("rho must be strictly increasing");
        }
        step
    } else {
        1.0
    };
    let rho_min = rho[0];

    let mut fg = Vec::new();
    for c in 0..cols {
        for r in 0..rows {
            if mask[c * rows + r] {
                fg.push((c, r));
            }
        }
    }

    let mut slots: Vec<Arc<Array>> = Vec::new();
    let mut seg_count = 0_usize;

    for (pi, &(r_idx, t_idx)) in peak_pairs.iter().enumerate() {
        cx.poll(pi)?;
        let t_deg = theta[t_idx];
        let r_val = rho[r_idx];
        let (sin_t, cos_t) = t_deg.to_radians().sin_cos();

        let mut pts: Vec<(usize, usize)> = fg
            .iter()
            .copied()
            .filter(|&(x, y)| {
                quantize_rho(
                    (x as f64) * cos_t + (y as f64) * sin_t,
                    rho_min,
                    rho_res,
                    rho.len(),
                ) == r_idx
            })
            .collect();
        if pts.is_empty() {
            continue;
        }

        if t_deg.abs() <= 45.0 {
            pts.sort_unstable_by_key(|&(x, y)| (y, x));
        } else {
            pts.sort_unstable_by_key(|&(x, y)| (x, y));
        }

        let mut start = 0_usize;
        for i in 1..=pts.len() {
            let split = if i == pts.len() {
                true
            } else {
                let dx = pts[i].0 as f64 - pts[i - 1].0 as f64;
                let dy = pts[i].1 as f64 - pts[i - 1].1 as f64;
                dx.hypot(dy) >= fill_gap
            };
            if split {
                let p1 = pts[start];
                let p2 = pts[i - 1];
                let len = (p2.0 as f64 - p1.0 as f64).hypot(p2.1 as f64 - p1.1 as f64);
                if len >= min_length {
                    slots.push(Arc::new(Array::Numeric(Matrix::from_column_vec(
                        1,
                        2,
                        vec![(p1.0 + 1) as f64, (p1.1 + 1) as f64],
                    )?)));
                    slots.push(Arc::new(Array::Numeric(Matrix::from_column_vec(
                        1,
                        2,
                        vec![(p2.0 + 1) as f64, (p2.1 + 1) as f64],
                    )?)));
                    slots.push(Arc::new(Array::Numeric(Matrix::scalar(t_deg))));
                    slots.push(Arc::new(Array::Numeric(Matrix::scalar(r_val))));
                    seg_count += 1;
                }
                start = i;
            }
        }
    }

    let (out_r, out_c) = if seg_count == 0 {
        (0, 0)
    } else {
        (1, seg_count)
    };
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        out_r, out_c, names, slots, cx.cancel,
    )?)))
}

fn option_name(cx: &Cx, v: &Value) -> Result<String> {
    text_of(v).ok_or_else(|| format!("{}: expected option name", cx.name))
}

fn vector_1d(cx: &Cx, v: &Value, what: &str) -> Result<Vec<f64>> {
    let img = image_2d(cx, v)?;
    if img.rows() > 1 && img.cols() > 1 {
        return cx.err(format!("{what} must be a vector"));
    }
    numbers(cx, v, what)
}

fn theta_vector(cx: &Cx, v: &Value) -> Result<Vec<f64>> {
    let t = vector_1d(cx, v, "Theta")?;
    if t.is_empty()
        || t.iter()
            .any(|&x| !x.is_finite() || !(-90.0..90.0).contains(&x))
    {
        return cx.err("Theta values must be in [-90, 90)");
    }
    Ok(t)
}

fn quantize_rho(r: f64, rho_min: f64, rho_res: f64, nrho: usize) -> usize {
    let bin = ((r - rho_min) / rho_res).round() as isize;
    bin.clamp(0, (nrho - 1) as isize) as usize
}

fn default_nhood(dim: usize) -> usize {
    let d = (dim as f64 / 50.0).ceil() as usize;
    if d == 0 {
        1
    } else if d.is_multiple_of(2) {
        d + 1
    } else {
        d
    }
}
