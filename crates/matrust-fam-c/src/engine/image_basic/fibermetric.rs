//! 2-D scale-normalised Hessian vesselness, Frangi et al., MICCAI 1998.
//! The public API fixes polarity, class and sensitivity, but does not specify
//! sampling/truncation: sigma=thickness/2, radius=ceil(4*sigma), beta=0.5.
//! Sampled Gaussian derivatives have zero DC (including the second derivative).
use super::filters::{Boundary, filter_image, gaussian_grid};
use super::{Img, Kind, image, numbers, poll, text, to_value};
use crate::engine::{Engine, Value, limits};
use crate::{NumericClass, Result};

const MAX_THICKNESS: f64 = 512.;
const MAX_SCALES: usize = 128;
const MAX_WORK: usize = 256_000_000;

pub(super) fn call(engine: &Engine, args: &[Value]) -> Result<Value> {
    engine.check_cancel()?;
    let value = args
        .first()
        .ok_or("fibermetric: not enough input arguments")?;
    if value.ndims() > 2 {
        return Err(
            "fibermetric: 3-D volumes are not supported yet; expected a 2-D grayscale image".into(),
        );
    }
    let n = value.dims().iter().product::<usize>();
    if n.saturating_mul(9) > limits::memory_units(&engine.limits) {
        return Err(limits::memory_error(
            "fibermetric: workspace",
            &engine.limits,
        ));
    }
    let img = image(engine, "fibermetric", value)?;
    let range = match img.kind {
        Kind::Double | Kind::Typed(NumericClass::Single) => 1.,
        Kind::Typed(NumericClass::Uint8 | NumericClass::Int8) => 255.,
        Kind::Typed(NumericClass::Uint16 | NumericClass::Int16) => 65535.,
        Kind::Typed(NumericClass::Uint32 | NumericClass::Int32) => 4294967295.,
        _ => {
            return Err(
                "fibermetric: unsupported image class; expected a numeric grayscale image".into(),
            );
        }
    };
    if img.data.iter().any(|v| !v.is_finite()) {
        return Err("fibermetric: image must contain finite values".into());
    }
    let mut rest = &args[1..];
    let mut scales = vec![4., 6., 8., 10., 12., 14.];
    if let Some(first) = rest.first()
        && text(engine, first).is_none()
    {
        scales = numbers(first).ok_or(
            "fibermetric: thickness must be a positive integer or vector of positive integers",
        )?;
        if first.ndims() > 2 || first.dims().iter().filter(|&&d| d > 1).count() > 1 {
            return Err("fibermetric: thickness must be a vector of positive integers".into());
        }
        rest = &rest[1..];
    }
    if scales.is_empty()
        || scales.len() > MAX_SCALES
        || scales
            .iter()
            .any(|&t| !t.is_finite() || t < 1. || t.fract() != 0. || t > MAX_THICKNESS)
    {
        return Err(
            "fibermetric: thickness must contain 1 to 128 positive integers up to 512".into(),
        );
    }
    if !rest.len().is_multiple_of(2) {
        return Err("fibermetric: options must be name-value pairs".into());
    }
    let mut sensitivity = 0.01 * range;
    let mut dark = false;
    for pair in rest.as_chunks::<2>().0 {
        let key = text(engine, &pair[0]).ok_or("fibermetric: option name must be text")?;
        match key.to_ascii_lowercase().as_str() {
            "structuresensitivity" => {
                sensitivity = numbers(&pair[1])
                    .filter(|v| v.len() == 1 && v[0].is_finite() && v[0] > 0.)
                    .ok_or("fibermetric: StructureSensitivity must be a positive finite scalar")?
                    [0];
            }
            "objectpolarity" => {
                let s = text(engine, &pair[1])
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                dark = match s.as_str() {
                    "bright" => false,
                    "dark" => true,
                    _ => {
                        return Err("fibermetric: ObjectPolarity must be 'bright' or 'dark'".into());
                    }
                };
            }
            _ => return Err(format!("fibermetric: unknown option '{key}'")),
        }
    }
    let work = scales
        .iter()
        .map(|t| n.saturating_mul(6).saturating_mul(4 * *t as usize + 1))
        .fold(0usize, usize::saturating_add);
    if work > MAX_WORK {
        return Err(format!(
            "fibermetric: requested scales exceed the {MAX_WORK} tap workspace/work limit"
        ));
    }
    let max_len = 4 * scales.iter().copied().fold(0_f64, f64::max) as usize + 1;
    let padded = img
        .h
        .saturating_add(max_len - 1)
        .saturating_mul(img.w)
        .max(img.h.saturating_mul(img.w.saturating_add(max_len - 1)));
    if n.saturating_mul(9)
        .saturating_add(padded)
        .saturating_add(6 * max_len)
        > limits::memory_units(&engine.limits)
    {
        return Err(limits::memory_error(
            "fibermetric: padded workspace",
            &engine.limits,
        ));
    }
    let mut result = vec![0_f64; n];
    for thickness in scales {
        engine.check_cancel()?;
        let sigma = thickness / 2.;
        let radius = (4. * sigma).ceil() as usize;
        let len = 2 * radius + 1;
        let mut g = gaussian_grid(len, 1, sigma, sigma);
        let sum: f64 = g.iter().sum();
        for v in &mut g {
            *v /= sum;
        }
        let mut d = Vec::with_capacity(len);
        let mut dd = Vec::with_capacity(len);
        for (i, &v) in g.iter().enumerate() {
            let x = i as f64 - radius as f64;
            // Normalise each derivative by sigma; two axes give sigma^2.
            d.push(-x / sigma * v);
            dd.push((x * x / (sigma * sigma) - 1.) * v);
        }
        let bias = dd.iter().sum::<f64>() / len as f64;
        for v in &mut dd {
            *v -= bias;
        }
        let pass = |a: &Img, k: &[f64], size| {
            filter_image(
                engine,
                "fibermetric",
                a,
                k,
                size,
                Boundary::Replicate,
                false,
            )
        };
        // Six separable passes; old scale data is dropped before the next one.
        let hessian = |row: &[f64], col: &[f64]| -> Result<Img> {
            let tmp = pass(&img, col, (len, 1))?;
            pass(&tmp, row, (1, len))
        };
        let xx = hessian(&dd, &g)?;
        let yy = hessian(&g, &dd)?;
        let xy = hessian(&d, &d)?;
        for (i, out) in result.iter_mut().enumerate() {
            poll(engine, i)?;
            let (a, b, c) = (xx.data[i], xy.data[i], yy.data[i]);
            let mid = a / 2. + c / 2.;
            let gap = (a / 2. - c / 2.).hypot(b);
            let (mut small, mut large) = (mid - gap, mid + gap);
            if small.abs() > large.abs() {
                std::mem::swap(&mut small, &mut large);
            }
            if large == 0. || (large > 0.) != dark {
                continue;
            }
            let ratio = small / large;
            let norm = small.hypot(large) / sensitivity;
            let response = (-2. * ratio * ratio).exp() * -(-0.5 * norm * norm).exp_m1();
            *out = out.max(response);
        }
    }
    let kind = if img.kind == Kind::Double {
        Kind::Double
    } else {
        Kind::Typed(NumericClass::Single)
    };
    to_value(
        engine,
        Img {
            kind,
            data: result,
            ..img
        },
    )
}
