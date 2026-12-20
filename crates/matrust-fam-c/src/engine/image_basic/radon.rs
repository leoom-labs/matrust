//! Parallel projection and filtered backprojection, Kak & Slaney (1988), ch. 3.
use super::fanbeam::{Method, interpolate};
use super::{Img, Kind, admit, image, numbers, poll, text, to_value};
use crate::engine::{Engine, Value, limits};
use crate::{Matrix, NumericClass, Result};
use rustfft::{FftPlanner, num_complex::Complex};
use std::f64::consts::PI;

const WORK: usize = 256_000_000;
fn budget(e: &Engine, name: &str, elements: usize, work: usize) -> Result<()> {
    if elements.saturating_mul(8) > limits::memory_bytes(&e.limits) {
        return Err(limits::memory_error(
            &format!("{name}: workspace"),
            &e.limits,
        ));
    }
    if work > WORK {
        return Err(format!("{name}: work limit exceeded"));
    }
    Ok(())
}
fn vector(name: &str, v: &Value) -> Result<Vec<f64>> {
    if v.ndims() != 2 || (v.dims()[0] != 1 && v.dims()[1] != 1) {
        return Err(format!("{name}: theta must be a finite scalar or vector"));
    }
    let x = numbers(v).ok_or_else(|| format!("{name}: theta must be a finite scalar or vector"))?;
    if x.is_empty() || x.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: theta must be a finite scalar or vector"));
    }
    Ok(x)
}
fn scalar(name: &str, label: &str, v: &Value) -> Result<f64> {
    let x = numbers(v).ok_or_else(|| format!("{name}: invalid {label}"))?;
    if x.len() != 1 || !x[0].is_finite() {
        return Err(format!("{name}: invalid {label}"));
    }
    Ok(x[0])
}
fn present(args: &[Value], i: usize) -> bool {
    args.get(i).is_some_and(|v| !v.dims().contains(&0))
}
fn output(e: &Engine, h: usize, w: usize, data: Vec<f64>, kind: Kind) -> Result<Value> {
    to_value(
        e,
        Img {
            h,
            w,
            c: 1,
            kind,
            data,
        },
    )
}
pub(in crate::engine) fn call(
    e: &Engine,
    name: &str,
    args: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    if count > 2 {
        return Err(format!(
            "{name}: at most two output arguments are supported"
        ));
    }
    e.check_cancel()?;
    if name == "radon" {
        project(e, args, count)
    } else {
        inverse(e, args, count)
    }
}
fn project(e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    let name = "radon";
    if args.is_empty() || args.len() > 2 {
        return Err("radon: expected image and optional theta".into());
    }
    if args[0].ndims() != 2 || args[0].dims().contains(&0) {
        return Err("radon: input must be a nonempty 2-D matrix".into());
    }
    let theta = if args.len() == 2 {
        vector(name, &args[1])?
    } else {
        (0..180).map(|x| x as f64).collect()
    };
    let dims = args[0].dims();
    let (h, w) = (dims[0], dims[1]);
    let (cy, cx) = ((h - 1) / 2, (w - 1) / 2);
    let half = (((h - 1 - cy) as f64).hypot((w - 1 - cx) as f64).ceil() as usize).saturating_add(1);
    let n = half
        .checked_mul(2)
        .and_then(|n| n.checked_add(1))
        .ok_or("radon: size overflow")?;
    admit(name, n, theta.len(), 1)?;
    budget(
        e,
        name,
        h.saturating_mul(w)
            .saturating_add(n.saturating_mul(theta.len())),
        h.saturating_mul(w)
            .saturating_mul(theta.len())
            .saturating_mul(4),
    )?;
    let im = image(e, name, &args[0])?;
    if im.data.iter().any(|x| !x.is_finite()) {
        return Err("radon: input samples must be finite".into());
    }
    let mut r = vec![0.; n * theta.len()];
    for (a, t) in theta.iter().enumerate() {
        e.check_cancel()?;
        let (sn, cs) = t.to_radians().sin_cos();
        for c in 0..w {
            for row in 0..h {
                poll(e, c * h + row)?;
                let val = im.data[c * h + row] * 0.25;
                for dx in [-0.25, 0.25] {
                    for dy in [-0.25, 0.25] {
                        let q = (c as f64 - cx as f64 + dx) * cs
                            + (cy as f64 - row as f64 + dy) * sn
                            + half as f64;
                        let k = q.floor() as usize;
                        let f = q - k as f64;
                        r[a * n + k] += val * (1. - f);
                        r[a * n + k + 1] += val * f;
                    }
                }
            }
        }
    }
    let mut out = vec![Value::Matrix(Matrix::from_column_vec(n, theta.len(), r)?)];
    if count > 1 {
        out.push(Value::Matrix(Matrix::from_column_vec(
            n,
            1,
            (0..n).map(|i| i as f64 - half as f64).collect(),
        )?));
    }
    Ok(out)
}
fn inverse(e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    let name = "iradon";
    if args.len() < 2 || args.len() > 6 {
        return Err("iradon: expected projections, theta, and up to four options".into());
    }
    if args[0].ndims() != 2 || args[0].dims().contains(&0) {
        return Err("iradon: projections must be a nonempty 2-D matrix".into());
    }
    let dims = args[0].dims();
    let (n, na) = (dims[0], dims[1]);
    if n < 2 {
        return Err("iradon: at least two projection samples are required".into());
    }
    let mut theta = if present(args, 1) {
        vector(name, &args[1])?
    } else {
        vec![180. / na as f64]
    };
    if theta.len() == 1 {
        let step = theta[0];
        if step <= 0. {
            return Err("iradon: theta increment must be positive".into());
        }
        theta = (0..na).map(|i| i as f64 * step).collect();
    }
    if theta.len() != na || theta.iter().any(|x| !x.is_finite()) {
        return Err("iradon: theta length must match projection columns".into());
    }
    if theta.len() > 2 {
        let delta = theta[1] - theta[0];
        if theta
            .windows(2)
            .any(|v| ((v[1] - v[0]) - delta).abs() > 1e-9 * delta.abs().max(1.))
        {
            return Err("iradon: theta angles must be equally spaced".into());
        }
    }
    let interp = if present(args, 2) {
        text(e, &args[2]).unwrap_or_default().to_ascii_lowercase()
    } else {
        "linear".into()
    };
    let method = match interp.as_str() {
        "nearest" => Method::Nearest,
        "linear" => Method::Linear,
        "spline" => Method::Spline,
        "pchip" => Method::Pchip,
        "v5cubic" => Method::V5cubic,
        _ => return Err("iradon: invalid interpolation".into()),
    };
    let filter = if present(args, 3) {
        text(e, &args[3]).unwrap_or_default().to_ascii_lowercase()
    } else {
        "ram-lak".into()
    };
    if ![
        "ram-lak",
        "shepp-logan",
        "cosine",
        "hamming",
        "hann",
        "none",
    ]
    .contains(&filter.as_str())
    {
        return Err("iradon: invalid filter".into());
    }
    let scale = if present(args, 4) {
        scalar(name, "frequency scaling", &args[4])?
    } else {
        1.
    };
    if scale <= 0. || scale > 1. {
        return Err("iradon: frequency scaling must be in (0,1]".into());
    }
    let size = if present(args, 5) {
        let v = scalar(name, "output size", &args[5])?;
        if v < 1. || v.fract() != 0. || v > 1_000_000. {
            return Err("iradon: output size must be a positive integer".into());
        }
        v as usize
    } else {
        2 * ((n as f64 / (2. * 2_f64.sqrt())).floor() as usize)
    };
    let fftlen = n
        .checked_mul(2)
        .and_then(|v| v.checked_next_power_of_two())
        .ok_or("iradon: size overflow")?
        .max(64);
    admit(name, size, size, 1)?;
    budget(
        e,
        name,
        n.saturating_mul(na)
            .saturating_add(size.saturating_mul(size).saturating_mul(3))
            .saturating_add(fftlen.saturating_mul(10)),
        size.saturating_mul(size).saturating_mul(na).saturating_add(
            fftlen
                .saturating_mul(na)
                .saturating_mul(fftlen.ilog2() as usize),
        ),
    )?;
    let im = image(e, name, &args[0])?;
    if !matches!(im.kind, Kind::Double | Kind::Typed(NumericClass::Single)) {
        return Err("iradon: projections must be double or single".into());
    }
    if im.data.iter().any(|x| !x.is_finite()) {
        return Err("iradon: projection samples must be finite".into());
    }
    let mut planner = FftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(fftlen);
    let inverse = planner.plan_fft_inverse(fftlen);
    let mut h = vec![Complex::new(0., 0.); fftlen];
    h[0].re = 0.25;
    for k in (1..fftlen / 2).step_by(2) {
        let v = -1. / (PI * PI * (k as f64).powi(2));
        h[k].re = v;
        h[fftlen - k].re = v;
    }
    forward.process(&mut h);
    let response: Vec<f64> = (0..fftlen)
        .map(|k| {
            let f = 2. * (k.min(fftlen - k) as f64) / (fftlen as f64);
            if f > scale {
                return 0.;
            }
            let a = PI * f / (2. * scale);
            let win = match filter.as_str() {
                "shepp-logan" => {
                    if a == 0. {
                        1.
                    } else {
                        a.sin() / a
                    }
                }
                "cosine" => a.cos(),
                "hamming" => 0.54 + 0.46 * (2. * a).cos(),
                "hann" => 0.5 + 0.5 * (2. * a).cos(),
                _ => 1.,
            };
            2. * h[k].re * win
        })
        .collect();
    let x: Vec<f64> = (0..n).map(|i| i as f64).collect();
    let mut result = vec![0.; size * size];
    let centre = (size.saturating_sub(1)) / 2;
    let detector = (n - 1) / 2;
    for (a, t) in theta.iter().enumerate() {
        e.check_cancel()?;
        let mut lane = im.data[a * n..(a + 1) * n].to_vec();
        if filter != "none" {
            let mut buf = vec![Complex::new(0., 0.); fftlen];
            for i in 0..n {
                buf[i].re = lane[i];
            }
            forward.process(&mut buf);
            for i in 0..fftlen {
                buf[i] *= response[i];
            }
            inverse.process(&mut buf);
            for i in 0..n {
                lane[i] = buf[i].re / fftlen as f64;
            }
        }
        let (sn, cs) = t.to_radians().sin_cos();
        let mut q = Vec::with_capacity(size * size);
        for c in 0..size {
            for r in 0..size {
                q.push(
                    (c as f64 - centre as f64) * cs
                        + (centre as f64 - r as f64) * sn
                        + detector as f64,
                );
            }
        }
        let samples = interpolate(e, &x, &lane, &q, method)?;
        for (o, v) in result.iter_mut().zip(samples) {
            if v.is_finite() {
                *o += v;
            }
        }
    }
    for v in &mut result {
        *v *= PI / (2. * na as f64);
    }
    let mut out = vec![output(e, size, size, result, im.kind)?];
    if count > 1 {
        let v = if filter == "none" { vec![1.] } else { response };
        let h_kind = if matches!(&args[1], Value::Container(crate::Array::Typed(t)) if t.class() == NumericClass::Single)
        {
            Kind::Typed(NumericClass::Single)
        } else {
            im.kind
        };
        out.push(output(e, v.len(), 1, v, h_kind)?);
    }
    Ok(out)
}
