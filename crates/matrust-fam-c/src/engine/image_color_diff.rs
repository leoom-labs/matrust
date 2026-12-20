//! Colour differences and illuminant estimation. Behaviour comes from public
//! MathWorks documentation only; numerical oracles are NumPy/scikit-image.
//! See tool/refs/image/image_color_diff.py and the task notes for conventions.
use super::image_basic::{self as basic, Kind};
use super::image_color::{
    ADOBE, BRADFORD, D65, NATIVE_WHITE, SRGB, arity, bounded, encode, kind, lab_f, linearize, nums,
    pairs, range, scalar, store, text, unit,
};
use super::{Engine, Execution, Value};
use crate::{Array, NumericClass, Result};
use nalgebra::{Matrix3, Vector3};
use std::cmp::Ordering;

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "deltaE"
            | "imcolordiff"
            | "colorangle"
            | "chromadapt"
            | "illumgray"
            | "illumpca"
            | "illumwhite"
    )
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let value = match name {
        "deltaE" | "imcolordiff" => difference(e, name, a)?,
        "colorangle" => angle(e, a)?,
        "chromadapt" => adapt(e, a)?,
        _ => estimate(e, name, a)?,
    };
    e.check_cancel()?;
    Ok(vec![value])
}

fn real_class(v: &Value, lab: bool) -> bool {
    matches!(v, Value::Matrix(_) | Value::Container(Array::Numeric(_)))
        || matches!(v, Value::Container(Array::Typed(t)) if
            t.class() == NumericClass::Single || (!lab && matches!(t.class(),
                NumericClass::Uint8 | NumericClass::Uint16)))
}

fn numeric_scalar(name: &str, v: &Value) -> Result<f64> {
    if !real_numeric(v) || v.dims().iter().product::<usize>() != 1 {
        return Err(format!("{name}: expected a finite numeric scalar"));
    }
    scalar(name, v)
}

// Validate dimensions, class, workspace and output before materializing data.
fn colors(
    e: &Engine,
    name: &str,
    v: &Value,
    lab: bool,
    batches: bool,
) -> Result<Vec<Vector3<f64>>> {
    let d = v.dims();
    if !(d.len() == 2 && d[1] == 3 || d.len() >= 3 && d[2] == 3 && (batches || d.len() == 3)) {
        return Err(format!(
            "{name}: expected an M-by-3 colour list or M-by-N-by-3 image{}",
            if batches {
                " (including image batches)"
            } else {
                ""
            }
        ));
    }
    if !real_class(v, lab) {
        return Err(format!(
            "{name}: unsupported input class; expected real {}",
            if lab {
                "single or double Lab"
            } else {
                "single, double, uint8 or uint16 RGB"
            }
        ));
    }
    let len = d
        .iter()
        .try_fold(1usize, |p, &x| p.checked_mul(x))
        .ok_or_else(|| format!("{name}: dimensions overflow"))?;
    bounded(e, name, len, 10)?;
    e.preflight_elements(len)?;
    let data = nums(name, v)?;
    let plane = if d.len() == 2 { d[0] } else { d[0] * d[1] };
    let mut result = Vec::with_capacity(len / 3);
    for i in 0..len / 3 {
        basic::poll(e, i)?;
        let p = Vector3::from_fn(|k, _| {
            let x = data[(i / plane * 3 + k) * plane + i % plane];
            if lab { x } else { unit(kind(v), x) }
        });
        if p.iter().any(|x| !x.is_finite()) {
            return Err(format!("{name}: colour values must be finite"));
        }
        result.push(p);
    }
    Ok(result)
}

#[derive(Clone, Copy)]
struct Weights {
    kl: f64,
    kc: f64,
    kh: f64,
    k1: f64,
    k2: f64,
}

fn difference(e: &Engine, name: &str, a: &[Value]) -> Result<Value> {
    arity(name, a, 2, if name == "deltaE" { 4 } else { 16 })?;
    let mut lab = false;
    let mut standard = "cie94".to_owned();
    let mut w = Weights {
        kl: 1.,
        kc: 1.,
        kh: 1.,
        k1: 0.045,
        k2: 0.015,
    };
    for (key, v) in pairs(e, name, &a[2..])? {
        match key.as_str() {
            "isinputlab" => {
                if v.dims().iter().product::<usize>() != 1 {
                    return Err(format!("{name}: isInputLab must be logical 0 or 1"));
                }
                let x = nums(name, v)?;
                if x.len() != 1 || !matches!(x[0], 0. | 1.) {
                    return Err(format!("{name}: isInputLab must be logical 0 or 1"));
                }
                lab = x[0] == 1.;
            }
            "standard" if name == "imcolordiff" => {
                standard = text(e, name, v)?;
                if !matches!(standard.as_str(), "cie94" | "ciede2000") {
                    return Err(format!("{name}: Standard must be CIE94 or CIEDE2000"));
                }
            }
            "kl" | "kc" | "kh" | "k1" | "k2" if name == "imcolordiff" => {
                let x = numeric_scalar(name, v)?;
                if !real_numeric(v)
                    || x < 0.
                    || (x == 0. && matches!(key.as_str(), "kl" | "kc" | "kh"))
                {
                    return Err(format!(
                        "{name}: invalid positive weighting coefficient '{key}'"
                    ));
                }
                match key.as_str() {
                    "kl" => w.kl = x,
                    "kc" => w.kc = x,
                    "kh" => w.kh = x,
                    "k1" => w.k1 = x,
                    _ => w.k2 = x,
                }
            }
            _ => return Err(format!("{name}: unknown option '{key}'")),
        }
    }
    let d1 = a[0].dims();
    let d2 = a[1].dims();
    let ref1 = d1.as_ref() == [1, 3];
    let ref2 = d2.as_ref() == [1, 3];
    if !ref1 && !ref2 && d1 != d2 {
        return Err(format!(
            "{name}: inputs must have the same size or one must be a 1-by-3 reference colour"
        ));
    }
    let mut x = colors(e, name, &a[0], lab, true)?;
    let mut y = colors(e, name, &a[1], lab, true)?;
    if !lab {
        // The same D65 sRGB->XYZ->Lab kernels as rgb2lab, including its native
        // matrix white to documented D65 adaptation. No duplicate RGB matrices.
        let rgb = Matrix3::from_row_slice(&SRGB);
        let cone = Matrix3::from_row_slice(&BRADFORD);
        let solve = cone.lu();
        let white = Vector3::from_row_slice(&D65);
        let ratio = (cone * white).component_div(&(cone * Vector3::from_row_slice(&NATIVE_WHITE)));
        for (i, p) in x.iter_mut().chain(y.iter_mut()).enumerate() {
            basic::poll(e, i)?;
            let xyz = solve
                .solve(&(cone * rgb * p.map(|v| linearize(v, "srgb"))).component_mul(&ratio))
                .expect("nonsingular Bradford matrix");
            let f = xyz.component_div(&white).map(lab_f);
            *p = Vector3::new(
                116. * f[1] - 16.,
                500. * (f[0] - f[1]),
                200. * (f[1] - f[2]),
            );
        }
    }
    let mut dims = if ref1 { d2.to_vec() } else { d1.to_vec() };
    let channel = if dims.len() == 2 { 1 } else { 2 };
    dims[channel] = 1;
    let n = dims.iter().product();
    let mut data = Vec::with_capacity(n);
    for i in 0..n {
        basic::poll(e, i)?;
        let p = &x[if ref1 { 0 } else { i }];
        let q = &y[if ref2 { 0 } else { i }];
        data.push(if name == "deltaE" {
            (p - q).norm()
        } else if standard == "cie94" {
            cie94(p, q, w)
        } else {
            ciede2000(p, q, w)
        });
    }
    let output = if kind(&a[0]) == Kind::Double || kind(&a[1]) == Kind::Double {
        Kind::Double
    } else {
        Kind::Typed(NumericClass::Single)
    };
    store(e, &dims, data, output)
}

fn cie94(p: &Vector3<f64>, q: &Vector3<f64>, w: Weights) -> f64 {
    let c1 = p[1].hypot(p[2]);
    let c2 = q[1].hypot(q[2]);
    let dc = c1 - c2;
    let dh2 = ((p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2) - dc * dc).max(0.);
    (((p[0] - q[0]) / w.kl).powi(2)
        + (dc / (w.kc * (1. + w.k1 * c1))).powi(2)
        + dh2 / (w.kh * (1. + w.k2 * c1)).powi(2))
    .sqrt()
}

fn ciede2000(p: &Vector3<f64>, q: &Vector3<f64>, w: Weights) -> f64 {
    // CIEDE2000, Sharma/Wu/Dalal (2005), equations 2-22. Angles in degrees.
    let cbar = (p[1].hypot(p[2]) + q[1].hypot(q[2])) / 2.;
    let g = (1. - seventh_ratio(cbar).sqrt()) / 2.;
    let ap = p[1] * (1. + g);
    let aq = q[1] * (1. + g);
    let cp = ap.hypot(p[2]);
    let cq = aq.hypot(q[2]);
    let hp = if cp == 0. {
        0.
    } else {
        p[2].atan2(ap).to_degrees().rem_euclid(360.)
    };
    let hq = if cq == 0. {
        0.
    } else {
        q[2].atan2(aq).to_degrees().rem_euclid(360.)
    };
    let delta_h = if cp * cq == 0. {
        0.
    } else if hq - hp > 180. {
        hq - hp - 360.
    } else if hq - hp < -180. {
        hq - hp + 360.
    } else {
        hq - hp
    };
    let hbar = if cp * cq == 0. {
        hp + hq
    } else if (hp - hq).abs() <= 180. {
        (hp + hq) / 2.
    } else if hp + hq < 360. {
        (hp + hq + 360.) / 2.
    } else {
        (hp + hq - 360.) / 2.
    };
    let cb = (cp + cq) / 2.;
    let lb = (p[0] + q[0]) / 2.;
    let cos = |d: f64| d.to_radians().cos();
    let t = 1. - 0.17 * cos(hbar - 30.) + 0.24 * cos(2. * hbar) + 0.32 * cos(3. * hbar + 6.)
        - 0.20 * cos(4. * hbar - 63.);
    let sl = 1. + 0.015 * (lb - 50.).powi(2) / (20. + (lb - 50.).powi(2)).sqrt();
    let dl = (q[0] - p[0]) / (w.kl * sl);
    let dc = (cq - cp) / (w.kc * (1. + 0.045 * cb));
    let dh = 2. * cp.sqrt() * cq.sqrt() * (delta_h / 2.).to_radians().sin()
        / (w.kh * (1. + 0.015 * cb * t));
    let rt = -2.
        * seventh_ratio(cb).sqrt()
        * (60. * (-((hbar - 275.) / 25.).powi(2)).exp())
            .to_radians()
            .sin();
    (dl * dl + dc * dc + dh * dh + rt * dc * dh).max(0.).sqrt()
}

fn seventh_ratio(c: f64) -> f64 {
    if c > 25. {
        1. / (1. + (25. / c).powi(7))
    } else {
        let x = (c / 25.).powi(7);
        x / (1. + x)
    }
}

fn rgb_vector(e: &Engine, name: &str, v: &Value) -> Result<Vector3<f64>> {
    let d = v.dims();
    if d.len() != 2 || !(d.as_ref() == [1, 3] || d.as_ref() == [3, 1]) || !real_class(v, false) {
        return Err(format!(
            "{name}: expected a real single, double, uint8 or uint16 3-element vector"
        ));
    }
    bounded(e, name, 3, 2)?;
    let data = nums(name, v)?;
    if data.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: vector must be finite"));
    }
    Ok(Vector3::from_fn(|k, _| unit(kind(v), data[k])))
}

fn angle(e: &Engine, a: &[Value]) -> Result<Value> {
    arity("colorangle", a, 2, 2)?;
    let mut x = rgb_vector(e, "colorangle", &a[0])?;
    let mut y = rgb_vector(e, "colorangle", &a[1])?;
    let sx = x.abs().max();
    let sy = y.abs().max();
    let value = if sx == 0. || sy == 0. {
        f64::NAN
    } else {
        x /= sx;
        y /= sy;
        (x.dot(&y) / (x.norm() * y.norm()))
            .clamp(-1., 1.)
            .acos()
            .to_degrees()
    };
    store(e, &[1, 1], vec![value], Kind::Double)
}

fn adapt(e: &Engine, a: &[Value]) -> Result<Value> {
    let name = "chromadapt";
    arity(name, a, 2, 6)?;
    let mut space = "srgb".to_owned();
    let mut method = "bradford".to_owned();
    for (key, v) in pairs(e, name, &a[2..])? {
        match key.as_str() {
            "colorspace" => {
                space = text(e, name, v)?;
                if !matches!(space.as_str(), "srgb" | "adobe-rgb-1998" | "linear-rgb") {
                    return Err(format!("{name}: unsupported ColorSpace '{space}'"));
                }
            }
            "method" => {
                method = text(e, name, v)?;
                if !matches!(method.as_str(), "bradford" | "vonkries" | "simple") {
                    return Err(format!("{name}: unknown Method '{method}'"));
                }
            }
            _ => return Err(format!("{name}: unknown option '{key}'")),
        }
    }
    let light = rgb_vector(e, name, &a[1])?;
    if light.iter().any(|&x| x <= 0.) {
        return Err(format!("{name}: illuminant components must be positive"));
    }
    let pixels = colors(e, name, &a[0], false, false)?;
    let rgb = Matrix3::from_row_slice(if space == "adobe-rgb-1998" {
        &ADOBE
    } else {
        &SRGB
    });
    let solve_rgb = rgb.lu();
    let cone = match method.as_str() {
        "vonkries" => Matrix3::from_row_slice(&[
            0.40024, 0.70760, -0.08081, -0.22630, 1.16532, 0.04570, 0., 0., 0.91822,
        ]),
        "simple" => Matrix3::identity(),
        _ => Matrix3::from_row_slice(&BRADFORD),
    };
    let solve_cone = cone.lu();
    let mut source = rgb * light.map(|x| linearize(x, &space));
    // Adapt chromaticity, retaining luminance, so scaling a linear illuminant
    // does not change the answer. 'simple' is XYZ diagonal scaling (Lindbloom).
    source = source / source[1];
    let ratio = (cone * Vector3::from_row_slice(&D65)).component_div(&(cone * source));
    if ratio.iter().any(|x| !x.is_finite() || *x <= 0.) {
        return Err(format!("{name}: illuminant has an invalid cone response"));
    }
    let dims = a[0].dims();
    let plane = if dims.len() == 2 {
        dims[0]
    } else {
        dims[0] * dims[1]
    };
    let mut data = vec![0.; pixels.len() * 3];
    for (i, p) in pixels.iter().enumerate() {
        basic::poll(e, i)?;
        let xyz = rgb * p.map(|x| linearize(x, &space));
        let adapted = solve_cone
            .solve(&(cone * xyz).component_mul(&ratio))
            .expect("nonsingular cone matrix");
        let result = solve_rgb.solve(&adapted).expect("nonsingular RGB matrix");
        for k in 0..3 {
            // Images are clipped to the display gamut for every output class.
            data[k * plane + i] = encode(result[k], &space).clamp(0., 1.) * range(kind(&a[0])).1;
        }
    }
    store(e, &dims, data, kind(&a[0]))
}

fn real_numeric(v: &Value) -> bool {
    matches!(
        v,
        Value::Matrix(_) | Value::Container(Array::Numeric(_) | Array::Typed(_))
    )
}

// Percentiles use the midpoint (Hazen/type 5) convention: samples have ranks
// (i+0.5)/n. This also makes percentile 0 and 100 the observed extrema.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    let rank = (sorted.len() as f64 * p / 100. - 0.5).clamp(0., (sorted.len() - 1) as f64);
    let i = rank.floor() as usize;
    let j = (i + 1).min(sorted.len() - 1);
    sorted[i] + (sorted[j] - sorted[i]) * rank.fract()
}

// Bounded chunks and merges keep sorting cancellable, including masked PCA.
fn sort_by<T: Copy>(
    e: &Engine,
    data: &mut [T],
    cmp: impl Fn(&T, &T) -> Ordering + Copy,
) -> Result<()> {
    const CHUNK: usize = 4096;
    for chunk in data.chunks_mut(CHUNK) {
        e.check_cancel()?;
        chunk.sort_unstable_by(cmp);
    }
    if data.len() <= CHUNK {
        return e.check_cancel();
    }
    let mut buffer = data.to_vec();
    let mut width = CHUNK;
    while width < data.len() {
        for start in (0..data.len()).step_by(width * 2) {
            let mid = (start + width).min(data.len());
            let end = (mid + width).min(data.len());
            let (mut i, mut j) = (start, mid);
            for (offset, dest) in buffer[start..end].iter_mut().enumerate() {
                basic::poll(e, offset)?;
                if i < mid && (j == end || cmp(&data[i], &data[j]) != Ordering::Greater) {
                    *dest = data[i];
                    i += 1;
                } else {
                    *dest = data[j];
                    j += 1;
                }
            }
        }
        data.copy_from_slice(&buffer);
        width *= 2;
    }
    e.check_cancel()
}

fn estimate(e: &Engine, name: &str, a: &[Value]) -> Result<Value> {
    arity(name, a, 1, if name == "illumgray" { 6 } else { 4 })?;
    let mut trim = if name == "illumpca" {
        vec![3.5]
    } else {
        vec![1.]
    };
    let mut start = 1;
    if a.len() > 1 && basic::text(e, &a[1]).is_none() {
        if !real_numeric(&a[1])
            || a[1].ndims() != 2
            || !a[1].dims().contains(&1)
            || a[1].dims().iter().product::<usize>() > if name == "illumgray" { 2 } else { 1 }
        {
            return Err(format!(
                "{name}: percentile must be a numeric scalar or vector"
            ));
        }
        trim = nums(name, &a[1])?;
        start = 2;
    }
    if trim.is_empty() || trim.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: percentile must be finite"));
    }
    if name == "illumgray" {
        if trim.len() == 1 {
            if !(0. ..=50.).contains(&trim[0]) {
                return Err(format!("{name}: scalar percentile must be in [0,50]"));
            }
            trim.push(trim[0]);
        }
        if trim.len() != 2
            || trim.iter().any(|x| !(0. ..100.).contains(x))
            || trim[0] + trim[1] > 100.
        {
            return Err(format!(
                "{name}: expected [bottom top] in [0,100), sum at most 100"
            ));
        }
    } else if trim.len() != 1
        || if name == "illumpca" {
            trim[0] <= 0. || trim[0] > 50.
        } else {
            !(0. ..100.).contains(&trim[0])
        }
    {
        return Err(format!("{name}: percentile outside the supported range"));
    }
    let mut mask = None;
    let mut norm = 1.;
    for (key, v) in pairs(e, name, &a[start..])? {
        match key.as_str() {
            "mask" => mask = Some(v),
            "norm" if name == "illumgray" => {
                norm = numeric_scalar(name, v)?;
                if !real_numeric(v) || norm <= 0. {
                    return Err(format!("{name}: Norm must be positive and finite"));
                }
            }
            _ => return Err(format!("{name}: unknown option '{key}'")),
        }
    }
    let pixels = colors(e, name, &a[0], false, false)?;
    let d = a[0].dims();
    let mask_dims = if d.len() == 2 {
        vec![d[0], 1]
    } else {
        vec![d[0], d[1]]
    };
    let mask_data = if let Some(v) = mask {
        if v.dims().as_ref() != mask_dims
            || !(real_numeric(v)
                || matches!(v, Value::Logical(_) | Value::Container(Array::Logical(_))))
        {
            return Err(format!(
                "{name}: Mask must be a real numeric or logical image-sized matrix"
            ));
        }
        let values = nums(name, v)?;
        if values.iter().any(|x| !x.is_finite()) {
            return Err(format!("{name}: Mask must be finite"));
        }
        Some(values)
    } else {
        None
    };
    let mut selected = Vec::with_capacity(pixels.len());
    for (i, p) in pixels.into_iter().enumerate() {
        basic::poll(e, i)?;
        if mask_data.as_ref().is_none_or(|m| m[i] != 0.) {
            selected.push(p);
        }
    }
    if selected.is_empty() {
        return Err(format!("{name}: no pixels selected by Mask"));
    }
    let result = if name == "illumpca" {
        pca(e, &selected, trim[0])?
    } else {
        let mut result = Vector3::zeros();
        for k in 0..3 {
            let mut channel = Vec::with_capacity(selected.len());
            for (i, p) in selected.iter().enumerate() {
                basic::poll(e, i)?;
                channel.push(p[k]);
            }
            sort_by(e, &mut channel, f64::total_cmp)?;
            if name == "illumwhite" {
                result[k] = percentile(&channel, 100. - trim[0]);
            } else {
                let lo = percentile(&channel, trim[0]);
                let hi = percentile(&channel, 100. - trim[1]);
                if lo == hi {
                    result[k] = lo.abs();
                    continue;
                }
                let mut kept = 0usize;
                let scale = channel.iter().fold(0f64, |v, x| v.max(x.abs()));
                let mut sum = 0.;
                for (i, &x) in channel.iter().enumerate() {
                    basic::poll(e, i)?;
                    if (trim[0] == 0. || x > lo) && (trim[1] == 0. || x < hi) {
                        kept += 1;
                        if scale > 0. {
                            sum += (x.abs() / scale).powf(norm);
                        }
                    }
                }
                if kept == 0 {
                    return Err(format!("{name}: percentile clipping selected no pixels"));
                }
                result[k] = if scale == 0. {
                    0.
                } else {
                    scale * (sum / kept as f64).powf(1. / norm)
                };
            }
        }
        result
    };
    store(e, &[1, 3], result.as_slice().to_vec(), Kind::Double)
}

fn pca(e: &Engine, pixels: &[Vector3<f64>], percent: f64) -> Result<Vector3<f64>> {
    // Scale to avoid overflow; PCA directions are invariant to uniform scale.
    let mut scale = 0f64;
    for (i, p) in pixels.iter().enumerate() {
        basic::poll(e, i)?;
        scale = scale.max(p.abs().max());
    }
    if scale == 0. {
        return Ok(Vector3::zeros());
    }
    let mut mean = Vector3::zeros();
    for (i, p) in pixels.iter().enumerate() {
        basic::poll(e, i)?;
        mean += p / scale / pixels.len() as f64;
    }
    let mut order = Vec::with_capacity(pixels.len());
    for (i, p) in pixels.iter().enumerate() {
        basic::poll(e, i)?;
        order.push(((p / scale).dot(&mean), i));
    }
    sort_by(e, &mut order, |x, y| {
        x.0.total_cmp(&y.0).then(x.1.cmp(&y.1))
    })?;
    let take = ((pixels.len() as f64 * percent / 100.).ceil() as usize)
        .max(1)
        .min(pixels.len());
    // Select each sample once if the tails overlap (odd n at 50%).
    let mut indices = Vec::with_capacity((take * 2).min(pixels.len()));
    for (rank, &(_, i)) in order.iter().enumerate() {
        basic::poll(e, rank)?;
        if rank < take || rank >= pixels.len() - take {
            indices.push(i);
        }
    }
    let mut center = Vector3::zeros();
    for (j, &i) in indices.iter().enumerate() {
        basic::poll(e, j)?;
        center += pixels[i] / scale / indices.len() as f64;
    }
    let mut covariance = Matrix3::zeros();
    for (j, &i) in indices.iter().enumerate() {
        basic::poll(e, j)?;
        let x = pixels[i] / scale - center;
        covariance += x * x.transpose();
    }
    if covariance.norm() <= f64::MIN_POSITIVE {
        return Ok(if mean.norm() > 0. {
            mean.normalize().abs()
        } else {
            Vector3::zeros()
        });
    }
    let eig = covariance.symmetric_eigen();
    let largest = (0..3)
        .max_by(|&i, &j| eig.eigenvalues[i].total_cmp(&eig.eigenvalues[j]))
        .unwrap();
    Ok(eig
        .eigenvectors
        .column(largest)
        .into_owned()
        .abs()
        .normalize())
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_color_diff` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_color_diff, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_color_diff::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_color_diff::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
