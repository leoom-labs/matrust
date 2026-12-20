//! Orthonormal separable DCT-II / DCT-III, using the existing FFT engine.
//! Behaviour/formula: public dct2/idct2/dctmtx reference pages. FFT identity:
//! the even extension has F(k) = 2 exp(i*pi*k/(2*n)) sum_j x(j) cos(...).
use super::{Kind, admit, arity, image, numbers, poll, poll_column};
use crate::dsp::{FftOptions, MAX_FFT_LENGTH, TransformDirection, fourier};
use crate::engine::{Engine, Value, limits};
use crate::{Array, Complex64, ComplexMatrix, Matrix, Result};
use std::f64::consts::PI;

fn dimension(name: &str, x: f64) -> Result<usize> {
    if !x.is_finite() || x < 1. || x.fract() != 0. || x > (MAX_FFT_LENGTH / 2) as f64 {
        return Err(format!(
            "{name}: dimensions must be positive integers up to {}",
            MAX_FFT_LENGTH / 2
        ));
    }
    Ok(x as usize)
}

pub(super) fn transform(engine: &Engine, name: &str, args: &[Value]) -> Result<Value> {
    arity(name, args, 1, 3)?;
    if args[0].ndims() > 2 {
        return Err(format!("{name}: input must be a 2-D numeric matrix"));
    }
    let dims = args[0].dims();
    let (h, w) = match &args[1..] {
        [] => (dims[0], dims[1]),
        [v] => {
            let s = numbers(v).ok_or_else(|| format!("{name}: size must be [m n]"))?;
            if s.len() != 2 || !v.dims().contains(&1) {
                return Err(format!("{name}: size must be a two-element vector [m n]"));
            }
            (dimension(name, s[0])?, dimension(name, s[1])?)
        }
        [m, n] => {
            let get = |v: &Value| -> Result<usize> {
                let s = numbers(v)
                    .ok_or_else(|| format!("{name}: dimensions must be numeric scalars"))?;
                if s.len() != 1 {
                    return Err(format!("{name}: dimensions must be numeric scalars"));
                }
                dimension(name, s[0])
            };
            (get(m)?, get(n)?)
        }
        _ => unreachable!(),
    };
    admit(name, h, w, 1)?;
    if h.max(w) > MAX_FFT_LENGTH / 2 {
        return Err(format!(
            "{name}: transform dimension exceeds the {}-point limit",
            MAX_FFT_LENGTH / 2
        ));
    }
    // Reserve the source copy, real output, 2x complex extension, FFT result,
    // and FFT planner/scratch allowance BEFORE copying the input.
    let budget = limits::memory_bytes(&engine.limits);
    let count = h.saturating_mul(w);
    let source = dims[0].saturating_mul(dims[1]);
    let working = count
        .saturating_mul(80)
        .saturating_add(source.saturating_mul(8));
    if working > budget {
        return Err(limits::memory_error(
            &format!("{name}: FFT workspace"),
            &engine.limits,
        ));
    }
    let img = image(engine, name, &args[0])?;
    if img.kind == Kind::Logical {
        return Err(format!("{name}: input must be numeric, not logical"));
    }
    let mut data = vec![0.; count];
    for c in 0..w.min(img.w) {
        poll_column(engine, c, h)?;
        let rows = h.min(img.h);
        data[c * h..c * h + rows].copy_from_slice(&img.data[c * img.h..c * img.h + rows]);
    }
    drop(img);
    if count > 0 {
        let inverse = name == "idct2";
        data = axis(engine, name, data, h, w, 1, inverse, budget)?;
        data = axis(engine, name, data, h, w, 2, inverse, budget)?;
    }
    Ok(Value::Matrix(Matrix::from_column_vec(h, w, data)?))
}

#[allow(clippy::too_many_arguments)]
fn axis(
    engine: &Engine,
    name: &str,
    data: Vec<f64>,
    h: usize,
    w: usize,
    dim: usize,
    inverse: bool,
    budget: usize,
) -> Result<Vec<f64>> {
    let (n, lanes) = if dim == 1 { (h, w) } else { (w, h) };
    if n == 1 {
        return Ok(data);
    }
    let (eh, ew) = if dim == 1 { (2 * h, w) } else { (h, 2 * w) };
    let index = |lane: usize, k: usize| {
        if dim == 1 {
            lane * eh + k
        } else {
            k * h + lane
        }
    };
    let original = |lane: usize, k: usize| if dim == 1 { lane * h + k } else { k * h + lane };
    let mut extended = vec![Complex64::new(0., 0.); 2 * data.len()];
    for lane in 0..lanes {
        engine.check_cancel()?;
        for k in 0..n {
            poll(engine, k)?;
            let x = data[original(lane, k)];
            if inverse {
                let phase = PI * k as f64 / (2 * n) as f64;
                let scale = if k == 0 {
                    2. * (n as f64).sqrt()
                } else {
                    (2. * n as f64).sqrt()
                };
                let z = Complex64::new(phase.cos(), phase.sin()) * (x * scale);
                extended[index(lane, k)] = z;
                if k > 0 {
                    extended[index(lane, 2 * n - k)] = z.conj();
                }
            } else {
                extended[index(lane, k)] = Complex64::new(x, 0.);
                extended[index(lane, 2 * n - 1 - k)] = Complex64::new(x, 0.);
            }
        }
    }
    let len = data.len();
    drop(data);
    let input = Array::Complex(ComplexMatrix::from_column_vec(
        eh,
        ew,
        extended,
        &engine.cancel,
    )?);
    let result = fourier(
        &input,
        FftOptions {
            length: None,
            dimension: Some(dim),
        },
        if inverse {
            TransformDirection::Inverse
        } else {
            TransformDirection::Forward
        },
        budget.saturating_sub(32 * len),
        &engine.cancel,
    )
    .map_err(|e| format!("{name}: {e}"))?;
    drop(input);
    let mut out = vec![0.; len];
    for lane in 0..lanes {
        engine.check_cancel()?;
        for k in 0..n {
            poll(engine, k)?;
            let z = match &result {
                Array::Complex(m) => m.data()[index(lane, k)],
                Array::Numeric(m) => Complex64::new(m.data()[index(lane, k)], 0.),
                _ => unreachable!("FFT returns real or complex"),
            };
            out[original(lane, k)] = if inverse {
                z.re
            } else {
                let phase = PI * k as f64 / (2 * n) as f64;
                let scale = if k == 0 {
                    1. / (n as f64).sqrt()
                } else {
                    (2. / n as f64).sqrt()
                };
                (z.re * phase.cos() + z.im * phase.sin()) * scale / 2.
            };
        }
    }
    Ok(out)
}

pub(super) fn dctmtx(engine: &Engine, args: &[Value]) -> Result<Value> {
    arity("dctmtx", args, 1, 1)?;
    let s = numbers(&args[0]).ok_or("dctmtx: n must be a positive integer scalar")?;
    if s.len() != 1 {
        return Err("dctmtx: n must be a positive integer scalar".into());
    }
    let n = dimension("dctmtx", s[0])?;
    admit("dctmtx", n, n, 1)?;
    if n.saturating_mul(n) > limits::memory_units(&engine.limits) {
        return Err(limits::memory_error("dctmtx: output", &engine.limits));
    }
    let mut out = Vec::with_capacity(n * n);
    for j in 0..n {
        poll_column(engine, j, n)?;
        for k in 0..n {
            let scale = if k == 0 {
                1. / (n as f64).sqrt()
            } else {
                (2. / n as f64).sqrt()
            };
            out.push(scale * (PI * (2 * j + 1) as f64 * k as f64 / (2 * n) as f64).cos());
        }
    }
    Ok(Value::Matrix(Matrix::from_column_vec(n, n, out)?))
}
