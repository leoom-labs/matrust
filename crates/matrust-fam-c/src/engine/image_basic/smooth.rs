//! Bilateral, anisotropic diffusion and flat-field filters. See help for
//! choices where the public descriptions do not specify the discretisation.
use super::{Img, Kind, filters, image, numbers, poll, text, to_value};
use crate::engine::Value;
use crate::{Engine, Matrix, NumericClass, Result};

fn range(k: Kind) -> f64 {
    match k {
        Kind::Double | Kind::Typed(NumericClass::Single) | Kind::Logical => 1.,
        Kind::Typed(c) => (c.max() as f64) - (c.min() as f64),
    }
}
fn scalar(v: &Value, name: &str) -> Result<f64> {
    numbers(v)
        .filter(|a| a.len() == 1 && a[0].is_finite())
        .map(|a| a[0])
        .ok_or_else(|| format!("{name}: expected a finite numeric scalar"))
}
fn input(e: &Engine, name: &str, args: &[Value], rgb: bool) -> Result<Img> {
    let a = args
        .first()
        .ok_or_else(|| format!("{name}: not enough input arguments"))?;
    let img = image(e, name, a)?;
    if img.h == 0 || img.w == 0 || img.c == 0 {
        return Err(format!("{name}: image must be nonempty"));
    }
    if rgb && img.c != 1 && img.c != 3 {
        return Err(format!("{name}: expected a grayscale or RGB image"));
    }
    if img.kind == Kind::Logical {
        return Err(format!("{name}: image must be numeric"));
    }
    if img.data.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: image must be finite"));
    }
    Ok(img)
}
fn bound(i: isize, n: usize, mode: &str) -> Option<usize> {
    if i >= 0 && (i as usize) < n {
        return Some(i as usize);
    }
    match mode {
        "replicate" => Some(i.clamp(0, n as isize - 1) as usize),
        "symmetric" => {
            let m = i.rem_euclid(2 * n as isize);
            Some(if m >= n as isize {
                2 * n - 1 - m as usize
            } else {
                m as usize
            })
        }
        _ => None,
    }
}
// index drives vals[c] plus channel offsets into img.data
#[allow(clippy::needless_range_loop)]
pub(super) fn bilateral(e: &Engine, args: &[Value]) -> Result<Value> {
    let img = input(e, "imbilatfilt", args, true)?;
    let mut p = 1;
    let mut degree = 0.01 * range(img.kind).powi(2);
    let mut sigma = 1.;
    if p < args.len() && text(e, &args[p]).is_none() {
        degree = scalar(&args[p], "imbilatfilt")?;
        p += 1;
    }
    if p < args.len() && text(e, &args[p]).is_none() {
        sigma = scalar(&args[p], "imbilatfilt")?;
        p += 1;
    }
    if degree <= 0. || sigma <= 0. {
        return Err("imbilatfilt: degreeOfSmoothing and spatialSigma must be positive".into());
    }
    let mut side = 2. * (2. * sigma).ceil() + 1.;
    let mut mode = "replicate".to_string();
    let mut constant = 0.;
    while p < args.len() {
        let key = text(e, &args[p])
            .ok_or("imbilatfilt: expected name-value pairs")?
            .to_lowercase();
        let v = args.get(p + 1).ok_or("imbilatfilt: option needs a value")?;
        p += 2;
        match key.as_str() {
            "neighborhoodsize" => side = scalar(v, "imbilatfilt")?,
            "padding" => {
                if let Some(s) = text(e, v) {
                    mode = s.to_lowercase();
                    if !["replicate", "symmetric"].contains(&mode.as_str()) {
                        return Err("imbilatfilt: invalid Padding".into());
                    }
                } else {
                    constant = scalar(v, "imbilatfilt")?;
                    mode = "constant".into();
                }
            }
            _ => return Err(format!("imbilatfilt: unknown option '{key}'")),
        }
    }
    if side < 1. || side > 4095. || side.fract() != 0. || (side as usize).is_multiple_of(2) {
        return Err(
            "imbilatfilt: NeighborhoodSize must be an odd positive integer at most 4095".into(),
        );
    }
    let rad = side as isize / 2;
    let n = img.h * img.w;
    let mut out = vec![0.; img.data.len()];
    let mut steps = 0usize;
    for x in 0..img.w {
        for y in 0..img.h {
            let i = x * img.h + y;
            let mut sums = [0.; 3];
            let mut total = 0.;
            for dx in -rad..=rad {
                for dy in -rad..=rad {
                    poll(e, steps)?;
                    steps = steps.wrapping_add(1);
                    let yy = bound(y as isize + dy, img.h, &mode);
                    let xx = bound(x as isize + dx, img.w, &mode);
                    let mut vals = [constant; 3];
                    let mut d = 0.;
                    for c in 0..img.c {
                        if let (Some(yy), Some(xx)) = (yy, xx) {
                            vals[c] = img.data[c * n + xx * img.h + yy];
                        }
                        d += (vals[c] - img.data[c * n + i]).powi(2);
                    }
                    let ux = dx as f64 / sigma;
                    let uy = dy as f64 / sigma;
                    let w = (-0.5 * (ux * ux + uy * uy) - 0.5 * d / degree).exp();
                    total += w;
                    for c in 0..img.c {
                        sums[c] += w * vals[c];
                    }
                }
            }
            for c in 0..img.c {
                out[c * n + i] = sums[c] / total;
            }
        }
    }
    to_value(e, Img { data: out, ..img })
}
struct Options {
    minimal: bool,
    quadratic: bool,
    iterations: usize,
    threshold: Vec<f64>,
}
fn options(e: &Engine, name: &str, args: &[Value], img: &Img, est: bool) -> Result<Options> {
    let mut o = Options {
        minimal: false,
        quadratic: false,
        iterations: 5,
        threshold: vec![0.1 * range(img.kind)],
    };
    let mut p = 1;
    while p < args.len() {
        let k = text(e, &args[p])
            .ok_or_else(|| format!("{name}: expected name-value pairs"))?
            .to_lowercase();
        let v = args
            .get(p + 1)
            .ok_or_else(|| format!("{name}: option needs a value"))?;
        p += 2;
        match k.as_str() {
            "connectivity" => {
                let s = text(e, v).unwrap_or_default().to_lowercase();
                o.minimal = match s.as_str() {
                    "minimal" => true,
                    "maximal" => false,
                    _ => return Err(format!("{name}: invalid Connectivity")),
                };
            }
            "conductionmethod" => {
                let s = text(e, v).unwrap_or_default().to_lowercase();
                o.quadratic = match s.as_str() {
                    "quadratic" => true,
                    "exponential" => false,
                    _ => return Err(format!("{name}: invalid ConductionMethod")),
                };
            }
            "numberofiterations" if !est => {
                let n = scalar(v, name)?;
                if n < 1. || n > 10000. || n.fract() != 0. {
                    return Err(format!(
                        "{name}: NumberOfIterations must be a positive integer at most 10000"
                    ));
                }
                o.iterations = n as usize;
            }
            "gradientthreshold" if !est => {
                o.threshold = numbers(v)
                    .ok_or_else(|| format!("{name}: GradientThreshold must be numeric"))?;
            }
            _ => return Err(format!("{name}: unknown option '{k}'")),
        }
    }
    if (o.threshold.len() != 1 && o.threshold.len() != o.iterations)
        || o.threshold.iter().any(|v| !v.is_finite() || *v <= 0.)
    {
        return Err(format!(
            "{name}: GradientThreshold must be positive and scalar or match NumberOfIterations"
        ));
    }
    Ok(o)
}
fn step(e: &Engine, img: &Img, data: &[f64], o: &Options, k: f64) -> Result<Vec<f64>> {
    let mut out = data.to_vec();
    let plane = img.h * img.w;
    let mut work = 0usize;
    for z in 0..img.c {
        for x in 0..img.w {
            for y in 0..img.h {
                let i = z * plane + x * img.h + y;
                let mut sum = 0.;
                for dz in -1isize..=1 {
                    if img.c == 1 && dz != 0 {
                        continue;
                    }
                    for dx in -1isize..=1 {
                        for dy in -1isize..=1 {
                            let count = dx.abs() + dy.abs() + dz.abs();
                            if count == 0 || (o.minimal && count != 1) {
                                continue;
                            }
                            poll(e, work)?;
                            work = work.wrapping_add(1);
                            let (yy, xx, zz) = (y as isize + dy, x as isize + dx, z as isize + dz);
                            if yy < 0
                                || xx < 0
                                || zz < 0
                                || yy >= img.h as isize
                                || xx >= img.w as isize
                                || zz >= img.c as isize
                            {
                                continue;
                            }
                            let d = data[zz as usize * plane + xx as usize * img.h + yy as usize]
                                - data[i];
                            let q = (d / k).powi(2);
                            let conduction = if o.quadratic {
                                1. / (1. + q)
                            } else {
                                (-q).exp()
                            };
                            sum += d * conduction / (count as f64);
                        }
                    }
                }
                out[i] += sum / (if img.c == 1 { 8. } else { 26. });
            }
        }
    }
    Ok(out)
}
pub(super) fn diffuse(e: &Engine, args: &[Value]) -> Result<Value> {
    let img = input(e, "imdiffusefilt", args, false)?;
    let o = options(e, "imdiffusefilt", args, &img, false)?;
    let mut data = img.data.clone();
    for i in 0..o.iterations {
        data = step(
            e,
            &img,
            &data,
            &o,
            o.threshold[if o.threshold.len() == 1 { 0 } else { i }],
        )?;
    }
    to_value(e, Img { data, ..img })
}
pub(super) fn estimate(e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    let img = input(e, "imdiffuseest", args, false)?;
    if img.c != 1 {
        return Err("imdiffuseest: expected a 2-D grayscale image".into());
    }
    if count > 2 {
        return Err("imdiffuseest: too many output arguments".into());
    }
    let o = options(e, "imdiffuseest", args, &img, true)?;
    let mut data = img.data.clone();
    let mut thresholds = Vec::new();
    for _ in 0..5 {
        let mut diffs = Vec::new();
        for x in 0..img.w {
            for y in 0..img.h {
                let i = x * img.h + y;
                if x + 1 < img.w {
                    diffs.push((data[i + img.h] - data[i]).abs());
                }
                if y + 1 < img.h {
                    diffs.push((data[i + 1] - data[i]).abs());
                }
            }
        }
        diffs.sort_by(f64::total_cmp);
        let k = if diffs.is_empty() {
            0.
        } else {
            diffs[(diffs.len() * 9 / 10).min(diffs.len() - 1)]
        };
        thresholds.push(k);
        data = step(e, &img, &data, &o, k.max(f64::EPSILON))?;
    }
    let value = to_value(
        e,
        Img {
            h: 1,
            w: 5,
            c: 1,
            kind: img.kind,
            data: thresholds,
        },
    )?;
    let mut out = vec![value];
    if count > 1 {
        out.push(Value::Matrix(Matrix::scalar(5.)));
    }
    Ok(out)
}
pub(super) fn flat(e: &Engine, args: &[Value]) -> Result<Value> {
    let img = input(e, "imflatfield", args, true)?;
    if args.len() < 2 || args.len() > 3 {
        return Err("imflatfield: expected image, sigma and optional mask".into());
    }
    let sig = numbers(&args[1]).ok_or("imflatfield: sigma must be positive")?;
    if !(sig.len() == 1 || sig.len() == 2) || sig.iter().any(|s| !s.is_finite() || *s <= 0.) {
        return Err("imflatfield: sigma must be a positive scalar or two-element vector".into());
    }
    let n = img.h * img.w;
    let mask = if let Some(v) = args.get(2) {
        let m = image(e, "imflatfield", v)?;
        if m.h != img.h || m.w != img.w || m.c != 1 {
            return Err("imflatfield: mask must match image dimensions".into());
        }
        m.data
    } else {
        vec![1.; n]
    };
    let value: Vec<f64> = (0..n)
        .map(|i| {
            (0..img.c)
                .map(|c| img.data[c * n + i])
                .fold(f64::NEG_INFINITY, f64::max)
        })
        .collect();
    let mean = value.iter().sum::<f64>() / n as f64;
    let v = Value::Matrix(Matrix::from_column_vec(img.h, img.w, value.clone())?);
    let blurred = filters::imgaussfilt(e, &[v, args[1].clone()])?;
    let shade = image(e, "imflatfield", &blurred)?.data;
    let mut data = img.data.clone();
    for i in 0..n {
        poll(e, i)?;
        if mask[i] != 0. && shade[i] != 0. {
            let factor = mean / shade[i];
            for c in 0..img.c {
                data[c * n + i] *= factor;
            }
        }
    }
    to_value(e, Img { data, ..img })
}
