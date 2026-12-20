//! Clean-room HDR tone mapping. See tool/refs/image/image_tonemap.py for the
//! independent NumPy/skimage/SciPy references and the documented parameter choices.
use super::image_basic::ImageBasicExt;
use super::image_basic::{self as basic, Img, Kind};
use super::image_color::{nums, pairs, scalar};
use super::{Engine, Execution, Value};
use crate::{Matrix, NumericClass, Result};

const LUMA: [f64; 3] = [0.2126, 0.7152, 0.0722];
const MAX_PIXELS: usize = 1_048_576;
const MAX_WORK: usize = 256_000_000;
const EPS: f64 = 1e-6;

pub fn handles(name: &str) -> bool {
    matches!(name, "tonemap" | "tonemapfarbman" | "localtonemap")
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
    let v = a
        .first()
        .ok_or_else(|| format!("{name}: not enough input arguments"))?;
    // Admit all working arrays before making the floating image copy.
    let dims = v.dims();
    let len = dims
        .iter()
        .try_fold(1usize, |n, &d| n.checked_mul(d))
        .ok_or_else(|| format!("{name}: image size overflow"))?;
    if len.saturating_mul(32) > super::limits::memory_units(&e.limits)
        || dims[0].saturating_mul(dims[1]) > MAX_PIXELS
    {
        return Err(format!("{name}: workspace or image size limit exceeded"));
    }
    let img = basic::image(e, name, v)?;
    let floating = matches!(img.kind, Kind::Double | Kind::Typed(NumericClass::Single));
    if !floating || (name == "localtonemap" && img.kind != Kind::Typed(NumericClass::Single)) {
        return Err(format!(
            "{name}: HDR must be {}",
            if name == "localtonemap" {
                "single"
            } else {
                "single or double"
            }
        ));
    }
    if img.h == 0 || img.w == 0 || (img.c != 1 && img.c != 3) || (name == "tonemap" && img.c != 3) {
        return Err(format!(
            "{name}: expected a nonempty {}image",
            if name == "tonemap" {
                "RGB "
            } else {
                "grayscale or RGB "
            }
        ));
    }
    for (i, &x) in img.data.iter().enumerate() {
        basic::poll(e, i)?;
        if !x.is_finite() || x < 0.0 {
            return Err(format!(
                "{name}: HDR must contain finite nonnegative values"
            ));
        }
    }
    let result = match name {
        "tonemap" => tonemap(e, img, &a[1..])?,
        "tonemapfarbman" => farbman(e, img, &a[1..])?,
        "localtonemap" => local(e, img, &a[1..])?,
        _ => unreachable!(),
    };
    e.check_cancel()?;
    Ok(vec![result])
}

fn vector(name: &str, value: &Value) -> Result<Vec<f64>> {
    let d = value.dims();
    if d.len() != 2 || (d[0] != 1 && d[1] != 1) {
        return Err(format!("{name}: option must be a vector"));
    }
    nums(name, value)
}
fn unit(name: &str, value: &Value) -> Result<f64> {
    let s = scalar(name, value)?;
    if !(0.0..=1.0).contains(&s) {
        return Err(format!("{name}: option must be in [0,1]"));
    }
    Ok(s)
}
fn positive(name: &str, value: &Value) -> Result<f64> {
    let s = scalar(name, value)?;
    if s <= 0.0 {
        return Err(format!("{name}: option must be positive"));
    }
    Ok(s)
}
fn luminance(e: &Engine, img: &Img) -> Result<Vec<f64>> {
    let n = img.h * img.w;
    let mut lum = Vec::with_capacity(n);
    for i in 0..n {
        basic::poll(e, i)?;
        lum.push(if img.c == 1 {
            img.data[i]
        } else {
            LUMA[0] * img.data[i] + LUMA[1] * img.data[n + i] + LUMA[2] * img.data[2 * n + i]
        });
    }
    Ok(lum)
}
fn bounds(x: &[f64]) -> (f64, f64) {
    x.iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        })
}
fn normalize(x: &mut [f64]) {
    let (lo, hi) = bounds(x);
    if hi > lo {
        for v in x {
            *v = (*v - lo) / (hi - lo);
        }
    } else {
        x.fill(0.0);
    }
}
fn percentile(sorted: &[f64], p: f64) -> f64 {
    let q = p * (sorted.len() - 1) as f64;
    let i = q.floor() as usize;
    sorted[i] + (q - i as f64) * (sorted[(i + 1).min(sorted.len() - 1)] - sorted[i])
}
fn restore(
    e: &Engine,
    mut img: Img,
    lum: &[f64],
    mapped: &[f64],
    sat: f64,
    kind: Kind,
) -> Result<Value> {
    let n = lum.len();
    for c in 0..img.c {
        for i in 0..n {
            basic::poll(e, i)?;
            let ratio = if img.c == 1 || sat == 0.0 {
                1.0
            } else if lum[i] > 0.0 {
                (img.data[c * n + i] / lum[i]).powf(sat)
            } else {
                0.0
            };
            // Comparing before multiplying also avoids 0 * inf for very large saturation.
            let y = if mapped[i] <= 0.0 {
                0.0
            } else {
                (mapped[i] * ratio).clamp(0.0, 1.0)
            };
            img.data[c * n + i] = if kind == Kind::Typed(NumericClass::Uint8) {
                (255.0 * y).round()
            } else {
                y
            };
        }
    }
    img.kind = kind;
    basic::to_value(e, img)
}

fn tonemap(e: &Engine, img: Img, a: &[Value]) -> Result<Value> {
    let name = "tonemap";
    let (mut light, mut sat, mut tiles) = (None, 1.0, [4usize, 4usize]);
    for (key, v) in pairs(e, name, a)? {
        match key.as_str() {
            "adjustlightness" => {
                let x = vector(name, v)?;
                if x.len() != 2
                    || x.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
                    || x[0] >= x[1]
                {
                    return Err(
                        "tonemap: AdjustLightness must be [low high], 0 <= low < high <= 1".into(),
                    );
                }
                light = Some([x[0], x[1]]);
            }
            "adjustsaturation" => sat = positive(name, v)?,
            "numberoftiles" => {
                let x = vector(name, v)?;
                if x.len() != 2
                    || x.iter()
                        .any(|v| !v.is_finite() || *v < 2.0 || *v > 65536.0 || v.fract() != 0.0)
                {
                    return Err("tonemap: NumberOfTiles must be two integers at least 2".into());
                }
                tiles = [x[0] as usize, x[1] as usize];
            }
            _ => return Err(format!("tonemap: unknown option '{key}'")),
        }
    }
    if tiles[0] > img.h || tiles[1] > img.w {
        return Err("tonemap: NumberOfTiles exceeds image dimensions".into());
    }
    let lum = luminance(e, &img)?;
    let mut log: Vec<_> = lum.iter().map(|v| v.max(EPS).ln()).collect();
    normalize(&mut log);
    let mut mapped = clahe(e, &log, img.h, img.w, tiles)?;
    let [low, high] = light.unwrap_or_else(|| {
        let mut sorted = mapped.clone();
        sorted.sort_by(f64::total_cmp);
        [percentile(&sorted, 0.01), percentile(&sorted, 0.99)]
    });
    if high > low {
        for v in &mut mapped {
            *v = ((*v - low) / (high - low)).clamp(0.0, 1.0);
        }
    }
    restore(e, img, &lum, &mapped, sat, Kind::Typed(NumericClass::Uint8))
}

// CLAHE with reflected partial tiles, 256 bins, a 14-bit intensity map and
// bilinear interpolation between tile centres. Deliberately local to tone mapping:
// existing adapthisteq has its own documented bin/clip conventions.
fn reflect(i: usize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let p = i % (2 * n - 2);
    if p < n { p } else { 2 * n - 2 - p }
}
fn clahe(e: &Engine, x: &[f64], h: usize, w: usize, tiles: [usize; 2]) -> Result<Vec<f64>> {
    let (kh, kw) = (h.div_ceil(tiles[0]), w.div_ceil(tiles[1]));
    let (tr, tc) = (h.div_ceil(kh), w.div_ceil(kw));
    let maplen = tr.saturating_mul(tc).saturating_mul(256);
    if maplen.saturating_add(x.len() * 4) > super::limits::memory_units(&e.limits) {
        return Err("tonemap: tile histogram workspace limit exceeded".into());
    }
    let area = kh * kw;
    let limit = ((0.01 * area as f64) as usize).max(1);
    // skimage's float -> uint16 conversion and subsequent 14-bit rescaling.
    let mut encoded: Vec<_> = x.iter().map(|v| (v * 65535.0).round_ties_even()).collect();
    normalize(&mut encoded);
    let indices: Vec<_> = encoded
        .iter()
        .map(|v| ((v * 16383.0).round_ties_even() as usize) / 65)
        .collect();
    let mut maps = vec![0.0; maplen];
    for c in 0..tc {
        for r in 0..tr {
            e.check_cancel()?;
            let mut hist = [0usize; 256];
            for dx in 0..kw {
                for dy in 0..kh {
                    hist[indices[reflect(r * kh + dy, h) + h * reflect(c * kw + dx, w)]] += 1;
                }
            }
            let mut excess = 0usize;
            for v in &mut hist {
                if *v > limit {
                    excess += *v - limit;
                    *v = limit;
                }
            }
            let each = excess / 256;
            let upper = limit.saturating_sub(each);
            for v in &mut hist {
                if *v < upper {
                    *v += each;
                    excess = excess.saturating_sub(each);
                } else if *v < limit {
                    excess = excess.saturating_sub(limit - *v);
                    *v = limit;
                }
            }
            while excess > 0 {
                let old = excess;
                for start in 0..256 {
                    let step = (hist.iter().filter(|&&v| v < limit).count() / excess.max(1)).max(1);
                    for i in (start..256).step_by(step) {
                        if hist[i] < limit {
                            hist[i] += 1;
                            excess = excess.saturating_sub(1);
                        }
                    }
                    if excess == 0 {
                        break;
                    }
                }
                if old == excess {
                    break;
                }
            }
            let mut sum = 0;
            for (b, &v) in hist.iter().enumerate() {
                sum += v;
                maps[(r + c * tr) * 256 + b] =
                    (sum as f64 * 16383.0 / area as f64).min(16383.0).floor();
            }
        }
    }
    let mut out = vec![0.0; x.len()];
    for c in 0..w {
        for r in 0..h {
            let i = r + c * h;
            basic::poll(e, i)?;
            let fy = ((r + kh / 2) as f64 / kh as f64 - 1.0).clamp(-1.0, tr as f64);
            let fx = ((c + kw / 2) as f64 / kw as f64 - 1.0).clamp(-1.0, tc as f64);
            let (ry, cx) = (fy.floor() as isize, fx.floor() as isize);
            let (dy, dx) = (fy - fy.floor(), fx - fx.floor());
            let m = |y: isize, z: isize| {
                maps[(y.clamp(0, tr as isize - 1) as usize
                    + z.clamp(0, tc as isize - 1) as usize * tr)
                    * 256
                    + indices[i]]
            };
            out[i] = ((1.0 - dx) * ((1.0 - dy) * m(ry, cx) + dy * m(ry + 1, cx))
                + dx * ((1.0 - dy) * m(ry, cx + 1) + dy * m(ry + 1, cx + 1)))
            .floor();
        }
    }
    normalize(&mut out);
    Ok(out)
}

struct FarbmanOptions {
    compression: f64,
    saturation: f64,
    exposure: f64,
    weights: Vec<f64>,
}
fn farbman(e: &Engine, img: Img, a: &[Value]) -> Result<Value> {
    let name = "tonemapfarbman";
    let (mut compression, mut saturation, mut exposure) = (0.3, 1.6, 3.0);
    let (mut scales, mut weights) = (None, None);
    for (key, v) in pairs(e, name, a)? {
        match key.as_str() {
            "rangecompression" => compression = unit(name, v)?,
            "saturation" => {
                saturation = scalar(name, v)?;
                if saturation < 0.0 {
                    return Err("tonemapfarbman: Saturation must be nonnegative".into());
                }
            }
            "exposure" => exposure = positive(name, v)?,
            "numberofscales" => {
                let n = positive(name, v)?;
                if n.fract() != 0.0 || n > 16.0 {
                    return Err(
                        "tonemapfarbman: NumberOfScales must be an integer in [1,16]".into(),
                    );
                }
                scales = Some(n as usize);
            }
            "weights" => {
                let x = vector(name, v)?;
                if x.is_empty() || x.len() > 16 || x.iter().any(|v| !v.is_finite() || *v <= 0.0) {
                    return Err("tonemapfarbman: Weights must be a positive finite vector of at most 16 elements".into());
                }
                weights = Some(x);
            }
            _ => return Err(format!("tonemapfarbman: unknown option '{key}'")),
        }
    }
    let scales = scales.unwrap_or_else(|| weights.as_ref().map_or(3, Vec::len));
    let weights = weights.unwrap_or_else(|| vec![1.5; scales]);
    if weights.len() != scales {
        return Err("tonemapfarbman: Weights length must equal NumberOfScales".into());
    }
    let options = FarbmanOptions {
        compression,
        saturation,
        exposure,
        weights,
    };
    let lum = luminance(e, &img)?;
    let mapped = farbman_luminance(e, &lum, img.h, img.w, &options)?;
    restore(
        e,
        img,
        &lum,
        &mapped,
        options.saturation,
        Kind::Typed(NumericClass::Uint8),
    )
}

// The SPD WLS system is I + lambda D' diag(1/(|D log L|^1.2+1e-4)) D.
// Matrix-free Jacobi-preconditioned conjugate gradients keeps storage linear,
// checks its residual, and polls cancellation on every stencil application.
fn wls(
    e: &Engine,
    log: &[f64],
    h: usize,
    w: usize,
    lambda: f64,
    work: &mut usize,
) -> Result<Vec<f64>> {
    let n = log.len();
    let (mut wy, mut wx, mut diag) = (vec![0.0; n], vec![0.0; n], vec![1.0; n]);
    for c in 0..w {
        for r in 0..h {
            let i = r + c * h;
            basic::poll(e, i)?;
            for (j, edge) in [
                (if r + 1 < h { i + 1 } else { i }, &mut wy[i]),
                (if c + 1 < w { i + h } else { i }, &mut wx[i]),
            ] {
                if j != i {
                    *edge = lambda / ((log[i] - log[j]).abs().powf(1.2) + 1e-4);
                    diag[i] += *edge;
                    diag[j] += *edge;
                }
            }
        }
    }
    let mut apply = |v: &[f64], out: &mut [f64]| -> Result<()> {
        *work = work.saturating_add(n);
        if *work > MAX_WORK {
            return Err("tonemapfarbman: WLS work limit exceeded".into());
        }
        e.check_cancel()?;
        out.copy_from_slice(v);
        for c in 0..w {
            for r in 0..h {
                let i = r + c * h;
                basic::poll(e, i)?;
                if r + 1 < h {
                    let d = wy[i] * (v[i] - v[i + 1]);
                    out[i] += d;
                    out[i + 1] -= d;
                }
                if c + 1 < w {
                    let d = wx[i] * (v[i] - v[i + h]);
                    out[i] += d;
                    out[i + h] -= d;
                }
            }
        }
        Ok(())
    };
    let mut x = log.to_vec();
    let mut ap = vec![0.0; n];
    apply(&x, &mut ap)?;
    let mut r: Vec<_> = log.iter().zip(&ap).map(|(b, a)| b - a).collect();
    let mut z: Vec<_> = r.iter().zip(&diag).map(|(r, d)| r / d).collect();
    let mut p = z.clone();
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    let tolerance = 1e-22 * dot(log, log).max(1.0);
    let mut rz = dot(&r, &z);
    // Finite precision can require more than n steps even for an n-by-n SPD
    // system. The independent stencil-work cap still bounds large images.
    for _ in 0..4096 {
        if dot(&r, &r) <= tolerance {
            return Ok(x);
        }
        apply(&p, &mut ap)?;
        let alpha = rz / dot(&p, &ap);
        if !alpha.is_finite() {
            return Err("tonemapfarbman: WLS solver breakdown".into());
        }
        for i in 0..n {
            x[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
            z[i] = r[i] / diag[i];
        }
        let next = dot(&r, &z);
        let beta = next / rz;
        for i in 0..n {
            p[i] = z[i] + beta * p[i];
        }
        rz = next;
    }
    apply(&x, &mut ap)?;
    if ap
        .iter()
        .zip(log)
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f64>()
        <= tolerance * 100.0
    {
        Ok(x)
    } else {
        Err("tonemapfarbman: WLS did not converge within the bounded work budget".into())
    }
}
fn farbman_luminance(
    e: &Engine,
    lum: &[f64],
    h: usize,
    w: usize,
    o: &FarbmanOptions,
) -> Result<Vec<f64>> {
    let log: Vec<_> = lum.iter().map(|v| v.max(EPS).ln()).collect();
    let mut previous = log.clone();
    let mut details = vec![0.0; log.len()];
    let mut work = 0;
    for (k, &weight) in o.weights.iter().enumerate() {
        let smooth = wls(e, &log, h, w, 0.1 * 4.0_f64.powi(k as i32), &mut work)?;
        for i in 0..log.len() {
            details[i] += weight * (previous[i] - smooth[i]);
        }
        previous = smooth;
    }
    let (lo, hi) = bounds(&previous);
    let scale =
        (1.0 - o.compression) + o.compression * (100.0_f64.ln() / (hi - lo).max(100.0_f64.ln()));
    let mut out = Vec::with_capacity(log.len());
    for i in 0..log.len() {
        basic::poll(e, i)?;
        let value = scale * (previous[i] - hi) + details[i];
        out.push((value.exp() * o.exposure).powf(1.0 / 2.2).clamp(0.0, 1.0));
    }
    if out.iter().any(|x| !x.is_finite()) {
        return Err("tonemapfarbman: parameters overflow the finite working range".into());
    }
    // Absolute black remains black even when the log floor is active.
    for (v, &l) in out.iter_mut().zip(lum) {
        if l == 0.0 {
            *v = 0.0;
        }
    }
    Ok(out)
}

fn local(e: &mut Engine, img: Img, a: &[Value]) -> Result<Value> {
    let (mut compression, mut enhance) = (1.0, 0.0);
    for (key, v) in pairs(e, "localtonemap", a)? {
        match key.as_str() {
            "rangecompression" => compression = unit("localtonemap", v)?,
            "enhancecontrast" => enhance = unit("localtonemap", v)?,
            _ => return Err(format!("localtonemap: unknown option '{key}'")),
        }
    }
    let lum = luminance(e, &img)?;
    let log: Vec<_> = lum.iter().map(|v| v.max(EPS).ln()).collect();
    // Reuse the existing Paris/Aubry pyramid filter on an unquantized log plane.
    let filtered = if compression == 0.0 && enhance == 0.0 {
        log.clone()
    } else {
        let plane = Value::Matrix(Matrix::from_column_vec(img.h, img.w, log.clone())?);
        let scalar_value =
            |v| Value::Matrix(Matrix::from_column_vec(1, 1, vec![v]).expect("scalar"));
        let args = [
            plane,
            scalar_value(0.4),
            scalar_value(2.0_f64.powf(-enhance)),
            scalar_value(1.0 - 0.9 * compression),
            Value::Text("NumIntensityLevels".into()),
            scalar_value(128.0),
        ];
        let result = e
            .image_basic_call("locallapfilt", &args)?
            .expect("known builtin");
        nums("localtonemap", &result)?
    };
    let mut sorted = filtered.clone();
    sorted.sort_by(f64::total_cmp);
    let low = percentile(&sorted, 0.005);
    let high = percentile(&sorted, 0.995);
    let mut mapped = Vec::with_capacity(lum.len());
    for (i, &v) in filtered.iter().enumerate() {
        basic::poll(e, i)?;
        let u = if high > low {
            ((v - low) / (high - low)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        mapped.push(if lum[i] == 0.0 {
            0.0
        } else {
            ((u - 1.0) * 100.0_f64.ln() / 2.2).exp()
        });
    }
    restore(
        e,
        img,
        &lum,
        &mapped,
        1.0,
        Kind::Typed(NumericClass::Single),
    )
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_tonemap` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_tonemap, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_tonemap::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_tonemap::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_tonemap_wls_scipy_before_quantization() {
        let f: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/image/image_tonemap.json"
        ))
        .unwrap();
        let list = |key: &str| {
            f[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_f64().unwrap())
                .collect::<Vec<_>>()
        };
        let lum = list("luminance");
        let e = Engine::default();
        let actual = farbman_luminance(
            &e,
            &lum,
            16,
            16,
            &FarbmanOptions {
                compression: 0.3,
                saturation: 1.6,
                exposure: 3.0,
                weights: vec![1.5; 3],
            },
        )
        .unwrap();
        for (i, (a, b)) in actual.iter().zip(list("farbman_prequant")).enumerate() {
            assert!((a - b).abs() < 1e-6, "SciPy spsolve at {i}: {a} != {b}");
        }
        for (k, expected) in f["wls"].as_array().unwrap().iter().enumerate() {
            let log: Vec<_> = lum.iter().map(|x| x.max(EPS).ln()).collect();
            let actual = wls(&e, &log, 16, 16, 0.1 * 4.0_f64.powi(k as i32), &mut 0).unwrap();
            for (a, b) in actual.iter().zip(expected.as_array().unwrap()) {
                assert!(
                    (a - b.as_f64().unwrap()).abs() < 1e-6,
                    "SciPy spsolve WLS scale {k}"
                );
            }
        }
    }
}
