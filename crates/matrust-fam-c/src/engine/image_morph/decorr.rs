//! Decorrelation stretch using the documented covariance whitening transform.
use super::{Cx, Kind, check_elements, image, numbers, text_of, value};
use crate::engine::{Engine, Execution, Value};
use crate::{Array, Matrix, NumericClass, Result};

// index drives mean[b] plus band offsets into img.data
#[allow(clippy::needless_range_loop)]
pub(super) fn decorrstretch(
    engine: &mut Engine,
    cx: &Cx,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    let img = image(cx, &args[0])?;
    if !matches!(
        img.kind,
        Kind::Double
            | Kind::Single
            | Kind::Int(NumericClass::Uint8 | NumericClass::Uint16 | NumericClass::Int16)
    ) {
        return cx.err("image class must be uint8, uint16, int16, single or double");
    }
    if img.dims.len() > 3 {
        return cx.err("image must be M-by-N-by-nBands");
    }
    if args.len().is_multiple_of(2) {
        return cx.err("options must be name-value pairs");
    }
    let (rows, cols, bands) = (img.rows(), img.cols(), img.planes());
    let pixels = rows * cols;
    if pixels == 0 || bands == 0 {
        return cx.err("image must be nonempty");
    }
    if bands > 256 || pixels.saturating_mul(bands).saturating_mul(bands) > 100_000_000 {
        return cx.err("band work limit exceeded");
    }
    check_elements(
        cx,
        img.len()
            .saturating_mul(3)
            .saturating_add(bands.saturating_mul(bands).saturating_mul(8)),
    )?;
    if img.data.iter().any(|x| !x.is_finite()) {
        return cx.err("image must contain finite values");
    }
    let mut corr = true;
    let mut target_mean = None;
    let mut target_sigma = None;
    let mut tol = None;
    let mut samples: Vec<usize> = (0..pixels).collect();
    for pair in args[1..].as_chunks::<2>().0 {
        let name = text_of(&pair[0])
            .ok_or("decorrstretch: option name must be text")?
            .to_ascii_lowercase();
        match name.as_str() {
            "mode" => {
                let m = text_of(&pair[1])
                    .ok_or("decorrstretch: Mode must be correlation or covariance")?
                    .to_ascii_lowercase();
                corr = match m.as_str() {
                    "correlation" => true,
                    "covariance" => false,
                    _ => return cx.err("Mode must be correlation or covariance"),
                };
            }
            "targetmean" | "targetsigma" => {
                let mut v = numbers(cx, &pair[1], &name)?;
                if v.len() == 1 {
                    v = vec![v[0]; bands];
                }
                if v.len() != bands
                    || v.iter()
                        .any(|x| !x.is_finite() || (name == "targetsigma" && *x <= 0.))
                {
                    return cx.err(format!(
                        "{name} must be a finite scalar or one value per band{}",
                        if name == "targetsigma" {
                            " and positive"
                        } else {
                            ""
                        }
                    ));
                }
                if name == "targetmean" {
                    target_mean = Some(v)
                } else {
                    target_sigma = Some(v)
                }
            }
            "tol" => {
                let v = numbers(cx, &pair[1], "Tol")?;
                let (lo, hi) = match v.as_slice() {
                    [t] => (*t, 1. - *t),
                    [a, b] => (*a, *b),
                    _ => return cx.err("Tol must be a scalar or two-element vector"),
                };
                if !(0. ..=1.).contains(&lo) || !(0. ..=1.).contains(&hi) || lo > hi {
                    return cx.err("Tol must satisfy 0 <= low <= high <= 1");
                }
                tol = Some(pair[1].clone());
            }
            "samplesubs" => {
                let Value::Container(Array::Cell(cell)) = &pair[1] else {
                    return cx.err("SampleSubs must be a cell array {rowsubs, colsubs}");
                };
                if cell.len() != 2 {
                    return cx.err("SampleSubs must contain two subscript arrays");
                }
                let a = Value::from(cell.get_linear(0)?.as_ref().clone());
                let b = Value::from(cell.get_linear(1)?.as_ref().clone());
                if a.dims() != b.dims() {
                    return cx.err("SampleSubs arrays must have matching size");
                }
                let r = numbers(cx, &a, "rowsubs")?;
                let c = numbers(cx, &b, "colsubs")?;
                if r.is_empty() {
                    return cx.err("SampleSubs must not be empty");
                }
                samples.clear();
                for (&y, &x) in r.iter().zip(&c) {
                    if !(y >= 1.
                        && y <= rows as f64
                        && y.fract() == 0.
                        && x >= 1.
                        && x <= cols as f64
                        && x.fract() == 0.)
                    {
                        return cx.err("SampleSubs indices must be within the image");
                    }
                    samples.push(y as usize - 1 + (x as usize - 1) * rows);
                }
            }
            _ => return cx.err(format!("unknown option '{name}'")),
        }
    }
    let mut mean = vec![0.; bands];
    for b in 0..bands {
        for &i in &samples {
            mean[b] += img.data[i + b * pixels];
        }
        mean[b] /= samples.len() as f64;
    }
    let mut cov = vec![0.; bands * bands];
    for c in 0..bands {
        for r in 0..=c {
            let mut sum = 0.;
            for (j, &i) in samples.iter().enumerate() {
                cx.poll(j)?;
                sum += (img.data[i + r * pixels] - mean[r]) * (img.data[i + c * pixels] - mean[c]);
            }
            let v = sum / (samples.len().saturating_sub(1).max(1) as f64);
            cov[r + c * bands] = v;
            cov[c + r * bands] = v;
        }
    }
    let sigma: Vec<f64> = (0..bands)
        .map(|b| cov[b + b * bands].max(0.).sqrt())
        .collect();
    let mut mat = cov;
    if corr {
        for c in 0..bands {
            for r in 0..bands {
                mat[r + c * bands] = if sigma[r] > 0. && sigma[c] > 0. {
                    mat[r + c * bands] / (sigma[r] * sigma[c])
                } else {
                    0.
                };
            }
        }
    }
    let ev = engine.eigx_outputs(
        "eig",
        &[Value::Matrix(Matrix::from_column_vec(bands, bands, mat)?)],
        2,
        out,
    )?;
    let (v, d) = match (&ev[0], &ev[1]) {
        (Value::Matrix(v), Value::Matrix(d)) => (v.data(), d.data()),
        _ => return cx.err("eigendecomposition failed"),
    };
    let maxeig = (0..bands)
        .map(|i| d[i + i * bands].abs())
        .fold(0., f64::max);
    let mut transform = vec![0.; bands * bands];
    let target_sigma = target_sigma.unwrap_or_else(|| sigma.clone());
    let target_mean = target_mean.unwrap_or_else(|| mean.clone());
    for c in 0..bands {
        for r in 0..bands {
            if sigma[r] == 0. || sigma[c] == 0. {
                continue;
            }
            let mut x = 0.;
            for k in 0..bands {
                let e = d[k + k * bands];
                if e > maxeig * 1e-12 {
                    x += v[r + k * bands] * v[c + k * bands] / e.sqrt();
                }
            }
            transform[r + c * bands] = x * target_sigma[r] / if corr { sigma[c] } else { 1. };
        }
    }
    let mut data = vec![0.; img.len()];
    for i in 0..pixels {
        cx.poll(i)?;
        for r in 0..bands {
            let mut x = target_mean[r];
            for c in 0..bands {
                x += transform[r + c * bands] * (img.data[i + c * pixels] - mean[c]);
            }
            data[i + r * pixels] = x;
        }
    }
    if let Some(tol) = tol {
        let (low, width) = img.kind.range();
        for b in 0..bands {
            let plane = super::Img {
                dims: vec![rows, cols],
                data: data[b * pixels..(b + 1) * pixels].to_vec(),
                kind: img.kind,
            };
            let p = value(cx, plane)?;
            let limits = super::hist::stretchlim(cx, &[p, tol.clone()])?;
            let Value::Matrix(limits) = limits else {
                return cx.err("stretchlim failed");
            };
            let lo = limits.data()[0];
            let hi = limits.data()[1];
            for x in &mut data[b * pixels..(b + 1) * pixels] {
                *x = low + width * (((*x - low) / width - lo) / (hi - lo)).clamp(0., 1.);
            }
        }
    }
    value(cx, img.with(data, img.kind))
}
