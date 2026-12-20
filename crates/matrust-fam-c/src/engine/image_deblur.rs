//! Clean-room padding and FFT image restoration. Behavior: public MathWorks
//! function documentation; independent NumPy oracles: tool/refs/image/image_deblur.py.
//! Shared FFT/OTF helpers below are also intended for subsequent deconvolvers.
use super::image_basic::{
    self as basic,
    filters::{Boundary, source},
};
use super::{Engine, Execution, Value};
use crate::{
    Array, CharacterRow, Complex64 as C, ComplexMatrix, LogicalMatrix, Matrix, NumericClass,
    Result, TypedArray,
};
use rustfft::{FftDirection, FftPlanner};

mod deconv;

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "padarray"
            | "psf2otf"
            | "otf2psf"
            | "edgetaper"
            | "deconvwnr"
            | "deconvreg"
            | "deconvlucy"
            | "deconvblind"
    )
}
pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count
        > if matches!(name, "deconvreg" | "deconvblind") {
            2
        } else {
            1
        }
    {
        return Err(format!("{name}: too many output arguments"));
    }
    let (lo, hi) = match name {
        "padarray" | "deconvwnr" => (2, 4),
        "edgetaper" => (2, 2),
        "deconvreg" => (2, 5),
        "deconvlucy" => (2, 7),
        "deconvblind" => (2, 64),
        _ => (1, 2),
    };
    if a.len() < lo {
        return Err(format!("{name}: not enough input arguments"));
    }
    if a.len() > hi {
        return Err(format!("{name}: too many input arguments"));
    }
    let value = match name {
        "padarray" => padarray(e, a)?,
        "psf2otf" | "otf2psf" => convert(e, name, a)?,
        "edgetaper" => edgetaper(e, a)?,
        "deconvwnr" => deconvwnr(e, a)?,
        "deconvlucy" => deconv::deconvlucy(e, a)?,
        "deconvreg" => {
            let (j, lagra) = deconv::deconvreg(e, a)?;
            e.check_cancel()?;
            return Ok(if count > 1 {
                vec![j, Value::Matrix(Matrix::scalar(lagra))]
            } else {
                vec![j]
            });
        }
        "deconvblind" => {
            let v = deconv::deconvblind(e, a, count, out)?;
            e.check_cancel()?;
            return Ok(v);
        }
        _ => unreachable!(),
    };
    e.check_cancel()?;
    Ok(vec![value])
}
fn poll(e: &Engine, i: usize) -> Result<()> {
    if i.is_multiple_of(4096) {
        e.check_cancel()?;
    }
    Ok(())
}
fn product(d: &[usize]) -> Result<usize> {
    d.iter()
        .try_fold(1usize, |n, &x| n.checked_mul(x))
        .ok_or_else(|| "image_deblur: dimension overflow".into())
}
// Conservative simultaneous live-buffer allowance (including plans and scratch).
fn bounded(e: &Engine, name: &str, d: &[usize], bytes_per_element: usize) -> Result<usize> {
    if d.len() > 32 || d.iter().any(|&x| x > crate::matrix::MAX_ELEMENTS) {
        return Err(format!("{name}: dimension or rank limit exceeded"));
    }
    let n = product(d)?;
    if n > crate::matrix::MAX_ELEMENTS
        || n.checked_mul(bytes_per_element).is_none_or(|b| {
            b > super::limits::memory_bytes(&e.limits).saturating_sub(e.workspace_bytes())
        })
    {
        return Err(format!("{name}: output or workspace memory limit exceeded"));
    }
    if e.limits
        .evaluation_units
        .is_some_and(|b| n > b.saturating_sub(e.evaluated_elements))
    {
        return Err(format!("{name}: evaluation budget exceeded"));
    }
    e.check_cancel()?;
    Ok(n)
}
fn array(e: &Engine, name: &str, v: &Value) -> Result<Array> {
    match v {
        Value::Matrix(m) => Ok(Array::Numeric(m.clone())),
        Value::Complex(m) => Ok(Array::Complex(m.clone())),
        Value::Logical(m) => Ok(Array::Logical(m.clone())),
        Value::Container(a) => Ok(a.clone()),
        Value::Text(s) | Value::QuotedString(s) => Ok(Array::Character(CharacterRow::from_units(
            s.encode_utf16().collect(),
            &e.cancel,
        )?)),
        _ => Err(format!(
            "{name}: expected a numeric, logical or character array"
        )),
    }
}
fn real_at(a: &Array, i: usize) -> f64 {
    match a {
        Array::Numeric(m) => m.data()[i],
        Array::Typed(t) => t.real(i),
        Array::Logical(m) => f64::from(m.data()[i]),
        Array::Character(c) => f64::from(c.units()[i]),
        _ => unreachable!(),
    }
}
fn complex_at(a: &Array, i: usize) -> C {
    match a {
        Array::Complex(m) => m.data()[i],
        _ => C::new(real_at(a, i), 0.),
    }
}
fn sizes(e: &Engine, name: &str, v: &Value, positive: bool) -> Result<Vec<usize>> {
    let a = array(e, name, v)?;
    let d = a.dims();
    if !matches!(a, Array::Numeric(_))
        || d.len() > 2
        || (d[0] != 1 && d[1] != 1)
        || a.is_empty()
        || a.len() > 32
    {
        return Err(format!(
            "{name}: size must be a double vector of bounded {} integers",
            if positive { "positive" } else { "nonnegative" }
        ));
    }
    (0..a.len())
        .map(|i| {
            let x = real_at(&a, i);
            if !x.is_finite()
                || x.fract() != 0.
                || x < if positive { 1. } else { 0. }
                || x > crate::matrix::MAX_ELEMENTS as f64
            {
                Err(format!(
                    "{name}: size must contain bounded {} integers",
                    if positive { "positive" } else { "nonnegative" }
                ))
            } else {
                Ok(x as usize)
            }
        })
        .collect()
}
fn token(e: &Engine, v: &Value) -> Option<String> {
    basic::text(e, v).map(|s| s.to_ascii_lowercase())
}

// ---------------------------------------------------------------- padarray
fn padarray(e: &Engine, a: &[Value]) -> Result<Value> {
    let name = "padarray";
    let input = array(e, name, &a[0])?;
    if !matches!(
        input,
        Array::Numeric(_)
            | Array::Typed(_)
            | Array::Logical(_)
            | Array::Complex(_)
            | Array::Character(_)
    ) {
        return Err("padarray: expected a numeric, logical or character array".into());
    }
    let mut pad = sizes(e, name, &a[1], false)?;
    let mut d = input.dims().into_owned();
    let rank = d.len().max(pad.len());
    d.resize(rank, 1);
    pad.resize(rank, 0);
    let mut boundary = Boundary::Constant(0.);
    let mut fill = C::new(0., 0.);
    let mut exact_fill = None;
    let mut direction = "both".to_owned();
    if let Some(v) = a.get(2) {
        if let Some(s) = token(e, v) {
            match s.as_str() {
                "pre" | "post" | "both" if a.len() == 3 => direction = s,
                "circular" => boundary = Boundary::Circular,
                "replicate" => boundary = Boundary::Replicate,
                "symmetric" => boundary = Boundary::Symmetric,
                _ => {
                    let p = array(e, name, v)?;
                    if matches!(input, Array::Character(_))
                        && matches!(p, Array::Character(_))
                        && p.len() == 1
                    {
                        fill = C::new(real_at(&p, 0), 0.);
                    } else {
                        return Err("padarray: invalid padding method or pad value".into());
                    }
                }
            }
        } else {
            let p = array(e, name, v)?;
            if p.len() != 1
                || !matches!(
                    p,
                    Array::Numeric(_) | Array::Typed(_) | Array::Logical(_) | Array::Complex(_)
                )
            {
                return Err("padarray: pad value must be a numeric scalar".into());
            }
            fill = complex_at(&p, 0);
            if let Array::Typed(t) = &p
                && t.is_integer()
            {
                exact_fill = Some(t.int(0));
            }
        }
    }
    if let Some(v) = a.get(3) {
        direction = token(e, v).ok_or("padarray: invalid direction")?;
    }
    if !matches!(direction.as_str(), "pre" | "post" | "both") {
        return Err("padarray: invalid direction (expected both, pre or post)".into());
    }
    if fill.im != 0.
        && matches!(
            input,
            Array::Typed(_) | Array::Logical(_) | Array::Character(_)
        )
    {
        return Err("padarray: complex pad value requires floating-point input".into());
    }
    let mut out = d.clone();
    let mut before = vec![0; rank];
    for k in 0..rank {
        before[k] = if direction == "post" { 0 } else { pad[k] };
        out[k] = pad[k]
            .checked_mul(if direction == "both" { 2 } else { 1 })
            .and_then(|x| x.checked_add(d[k]))
            .ok_or("padarray: dimension overflow")?;
    }
    let n = bounded(e, name, &out, 32)?;
    if pad.iter().all(|&x| x == 0) {
        return Ok(a[0].clone());
    }
    if d.contains(&0) && !matches!(boundary, Boundary::Constant(_)) && n != 0 {
        return Err("padarray: cannot extend an empty axis with a nonconstant method".into());
    }
    let (rows, cols) = (out[0], product(&out[1..])?);
    if matches!(input, Array::Character(_)) {
        CharacterRow::checked_len(rows, cols)?;
    }
    let index = |mut i: usize| -> Option<usize> {
        let mut at = 0;
        let mut stride = 1;
        for k in 0..rank {
            let x = i % out[k];
            i /= out[k];
            let s = source(x as i64 - before[k] as i64, d[k], boundary)?;
            at += s * stride;
            stride *= d[k];
        }
        Some(at)
    };
    let value = match &input {
        Array::Typed(t) if t.is_integer() => {
            let f = exact_fill.unwrap_or_else(|| t.class().from_f64(fill.re));
            Value::Container(Array::Typed(
                TypedArray::try_from_ints(
                    t.class(),
                    rows,
                    cols,
                    (0..n).map(|i| {
                        poll(e, i)?;
                        Ok(index(i).map_or(f, |s| t.int(s)))
                    }),
                )?
                .with_dims(&out)?,
            ))
        }
        Array::Complex(m) => {
            let mut v = Vec::with_capacity(n);
            for i in 0..n {
                poll(e, i)?;
                v.push(index(i).map_or(fill, |s| m.data()[s]));
            }
            Value::Complex(
                ComplexMatrix::from_column_vec(rows, cols, v, &e.cancel)?
                    .with_dims(&out)?
                    .with_single_class(m.is_single()),
            )
        }
        _ if fill.im != 0. => {
            let mut v = Vec::with_capacity(n);
            for i in 0..n {
                poll(e, i)?;
                v.push(index(i).map_or(fill, |s| complex_at(&input, s)));
            }
            Value::Complex(
                ComplexMatrix::from_column_vec(rows, cols, v, &e.cancel)?.with_dims(&out)?,
            )
        }
        Array::Character(c) => {
            let f = NumericClass::Uint16.from_f64(fill.re) as u16;
            let mut v = Vec::with_capacity(n);
            for i in 0..n {
                poll(e, i)?;
                v.push(index(i).map_or(f, |s| c.units()[s]));
            }
            Value::Container(Array::Character(
                CharacterRow::from_column_major(rows, cols, v, &e.cancel)?.with_dims(&out)?,
            ))
        }
        Array::Logical(m) => {
            let mut v = Vec::with_capacity(n);
            for i in 0..n {
                poll(e, i)?;
                v.push(index(i).map_or(u8::from(fill.re != 0.), |s| m.data()[s]));
            }
            Value::Logical(
                LogicalMatrix::from_column_vec(rows, cols, v, &e.cancel)?.with_dims(&out)?,
            )
        }
        Array::Numeric(_) | Array::Typed(_) => {
            let mut v = Vec::with_capacity(n);
            for i in 0..n {
                poll(e, i)?;
                v.push(index(i).map_or(fill.re, |s| real_at(&input, s)));
            }
            store_real(e, &out, v, &input)?
        }
        _ => unreachable!(),
    };
    Ok(value)
}
fn store_real(e: &Engine, d: &[usize], v: Vec<f64>, like: &Array) -> Result<Value> {
    let (r, c) = (d[0], product(&d[1..])?);
    match like {
        Array::Typed(t) => Ok(Value::Container(Array::Typed(
            TypedArray::try_from_reals(
                t.class(),
                r,
                c,
                v.into_iter().enumerate().map(|(i, x)| {
                    poll(e, i)?;
                    Ok(x)
                }),
            )?
            .with_dims(d)?,
        ))),
        _ => Ok(Value::Matrix(
            Matrix::from_column_vec(r, c, v)?.with_dims(d)?,
        )),
    }
}

// ------------------------------------------------ shared N-D FFT / OTF helpers
// RustFFT is the same proven kernel used by dsp::fourier. Its public wrapper is
// 2-D only; gather each N-D axis into bounded lanes. Serial, no nested pools.
fn fft_nd(e: &Engine, data: &mut [C], d: &[usize], inverse: bool) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    if d.iter().any(|&n| n > crate::dsp::MAX_FFT_LENGTH) {
        return Err("image_deblur: FFT axis exceeds 1048576-point limit".into());
    }
    let mut planner = FftPlanner::<f64>::new();
    let mut stride = 1;
    for &n in d {
        e.check_cancel()?;
        if n > 1 {
            let plan = planner.plan_fft(
                n,
                if inverse {
                    FftDirection::Inverse
                } else {
                    FftDirection::Forward
                },
            );
            let mut lane = vec![C::new(0., 0.); n];
            let mut scratch = vec![C::new(0., 0.); plan.get_inplace_scratch_len()];
            for base in (0..data.len()).step_by(stride * n) {
                for offset in 0..stride {
                    e.check_cancel()?;
                    for (j, z) in lane.iter_mut().enumerate() {
                        poll(e, j)?;
                        *z = data[base + offset + j * stride];
                    }
                    plan.process_with_scratch(&mut lane, &mut scratch);
                    for (j, &z) in lane.iter().enumerate() {
                        poll(e, j)?;
                        data[base + offset + j * stride] = if inverse { z / n as f64 } else { z };
                    }
                }
            }
        }
        stride *= n;
    }
    e.check_cancel()
}
fn numeric(e: &Engine, name: &str, v: &Value, real: bool) -> Result<Array> {
    let a = array(e, name, v)?;
    if !matches!(a, Array::Numeric(_) | Array::Typed(_) | Array::Complex(_))
        || (real && matches!(a, Array::Complex(_)))
    {
        return Err(format!(
            "{name}: expected a {}numeric array",
            if real { "real " } else { "" }
        ));
    }
    bounded(e, name, &a.dims(), 160)?;
    for i in 0..a.len() {
        poll(e, i)?;
        let z = complex_at(&a, i);
        if !z.re.is_finite() || !z.im.is_finite() {
            return Err(format!("{name}: input must contain finite values"));
        }
    }
    Ok(a)
}
fn complex_data(e: &Engine, a: &Array) -> Result<Vec<C>> {
    (0..a.len())
        .map(|i| {
            poll(e, i)?;
            Ok(complex_at(a, i))
        })
        .collect()
}
fn extend_dims(d: &[usize], rank: usize) -> Vec<usize> {
    let mut v = d.to_vec();
    v.resize(rank, 1);
    v
}
fn ensure_fit(name: &str, small: &[usize], big: &[usize]) -> Result<()> {
    if small.len() > big.len() && small[big.len()..].iter().any(|&n| n != 1)
        || small
            .iter()
            .enumerate()
            .any(|(i, &n)| n > big.get(i).copied().unwrap_or(1))
    {
        Err(format!(
            "{name}: output size is incompatible with input size"
        ))
    } else {
        Ok(())
    }
}
fn otf(e: &Engine, psf: &Array, out: &[usize]) -> Result<Vec<C>> {
    let n = bounded(e, "psf2otf", out, 160)?;
    let pd = extend_dims(&psf.dims(), out.len());
    ensure_fit("psf2otf", &pd, out)?;
    let mut data = vec![C::new(0., 0.); n];
    for i in 0..psf.len() {
        poll(e, i)?;
        let mut q = i;
        let mut at = 0;
        let mut stride = 1;
        for k in 0..out.len() {
            let x = q % pd[k];
            q /= pd[k];
            at += ((x + out[k] - pd[k] / 2) % out[k]) * stride;
            stride *= out[k];
        }
        data[at] = complex_at(psf, i);
    }
    fft_nd(e, &mut data, out, false)?;
    Ok(data)
}
// Global relative imaginary residual versus a conservative O(N log N) rounding
// estimate. Keep meaningful complex information, including small-scale inputs.
fn store_spectrum(e: &Engine, d: &[usize], v: Vec<C>, ops_dims: &[usize]) -> Result<Value> {
    let n = product(ops_dims)? as f64;
    let tolerance = f64::EPSILON
        * n
        * ops_dims
            .iter()
            .filter(|&&n| n > 1)
            .map(|&n| (n as f64).log2())
            .sum::<f64>();
    let mut scale = 0f64;
    let mut imaginary = 0f64;
    for (i, z) in v.iter().enumerate() {
        poll(e, i)?;
        scale = scale.max(z.norm());
        imaginary = imaginary.max(z.im.abs());
    }
    if imaginary == 0. || imaginary <= tolerance * scale {
        store_real(
            e,
            d,
            v.into_iter().map(|z| z.re).collect(),
            &Array::Numeric(Matrix::scalar(0.)),
        )
    } else {
        Ok(Value::Complex(
            ComplexMatrix::from_column_vec(d[0], product(&d[1..])?, v, &e.cancel)?.with_dims(d)?,
        ))
    }
}
fn convert(e: &Engine, name: &str, a: &[Value]) -> Result<Value> {
    let input = numeric(e, name, &a[0], false)?;
    let mut d = input.dims().into_owned();
    let mut out = match a.get(1) {
        Some(v) if v.dims().iter().product::<usize>() != 0 => sizes(e, name, v, true)?,
        _ => d.clone(),
    };
    let rank = d.len().max(out.len());
    d.resize(rank, 1);
    out.resize(rank, 1);
    bounded(e, name, &out, 160)?;
    if name == "psf2otf" {
        ensure_fit(name, &d, &out)?;
        let v = otf(e, &input, &out)?;
        store_spectrum(e, &out, v, &d)
    } else {
        ensure_fit(name, &out, &d)?;
        let mut v = complex_data(e, &input)?;
        fft_nd(e, &mut v, &d, true)?;
        let mut cropped = Vec::with_capacity(product(&out)?);
        for i in 0..product(&out)? {
            poll(e, i)?;
            let mut q = i;
            let mut at = 0;
            let mut stride = 1;
            for k in 0..rank {
                let x = q % out[k];
                q /= out[k];
                at += ((x + d[k] - out[k] / 2) % d[k]) * stride;
                stride *= d[k];
            }
            cropped.push(v[at]);
        }
        store_spectrum(e, &out, cropped, &d)
    }
}

// ------------------------------------------------ image restoration classes
fn restoration_image(e: &Engine, name: &str, v: &Value) -> Result<Array> {
    let a = numeric(e, name, v, true)?;
    if a.is_empty() {
        return Err(format!("{name}: image must be nonempty"));
    }
    if let Array::Typed(t) = &a
        && !matches!(
            t.class(),
            NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16 | NumericClass::Int16
        )
    {
        return Err(format!(
            "{name}: image class must be double, single, uint8, uint16 or int16"
        ));
    }
    Ok(a)
}
fn psf_image(e: &Engine, name: &str, v: &Value, d: &[usize], taper: bool) -> Result<Array> {
    let p = numeric(e, name, v, true)?;
    if p.is_empty() {
        return Err(format!("{name}: PSF must be nonempty"));
    }
    if p.dims().len() > d.len() {
        return Err(format!(
            "{name}: PSF dimensionality exceeds image dimensionality"
        ));
    }
    ensure_fit(name, &p.dims(), d)?;
    if taper
        && p.dims()
            .iter()
            .enumerate()
            .any(|(k, &n)| n > 1 && n > d[k] / 2)
    {
        return Err("edgetaper: PSF size cannot exceed half the image size".into());
    }
    if !taper && !matches!(p, Array::Numeric(_)) {
        return Err(format!("{name}: PSF must be double"));
    }
    if taper
        && let Array::Typed(t) = &p
        && !matches!(
            t.class(),
            NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16 | NumericClass::Int16
        )
    {
        return Err("edgetaper: unsupported PSF class".into());
    }
    let mut sum = 0.;
    for i in 0..p.len() {
        poll(e, i)?;
        let x = real_at(&p, i);
        if x < 0. {
            return Err(format!("{name}: PSF must be nonnegative"));
        }
        sum += x;
    }
    if sum <= 0. || !sum.is_finite() {
        return Err(format!("{name}: PSF must have a positive finite sum"));
    }
    Ok(p)
}
fn edgetaper(e: &Engine, a: &[Value]) -> Result<Value> {
    let image = restoration_image(e, "edgetaper", &a[0])?;
    let d = image.dims().into_owned();
    let n = image.len();
    let psf = psf_image(e, "edgetaper", &a[1], &d, true)?;
    let pd = extend_dims(&psf.dims(), d.len());
    let mut h = otf(e, &psf, &d)?;
    let sum = h[0].re;
    let mut blurred = complex_data(e, &image)?;
    fft_nd(e, &mut blurred, &d, false)?;
    for i in 0..n {
        poll(e, i)?;
        blurred[i] *= h[i] / sum;
    }
    h.clear();
    drop(h);
    fft_nd(e, &mut blurred, &d, true)?;
    let mut weights = Vec::new();
    let mut ps = 1;
    for k in 0..d.len() {
        if d[k] == 1 {
            weights.push(vec![1.]);
            ps *= pd[k];
            continue;
        }
        let period = d[k] - 1;
        let mut marginal = vec![C::new(0., 0.); period];
        for i in 0..psf.len() {
            poll(e, i)?;
            marginal[(i / ps) % pd[k]].re += real_at(&psf, i);
        }
        fft_nd(e, &mut marginal, &[period], false)?;
        for z in &mut marginal {
            *z = C::new(z.norm_sqr(), 0.);
        }
        fft_nd(e, &mut marginal, &[period], true)?;
        let peak = marginal.iter().map(|z| z.re).fold(0., f64::max);
        let mut w: Vec<f64> = marginal
            .iter()
            .map(|z| (1. - z.re / peak).clamp(0., 1.))
            .collect();
        w.push(w[0]);
        weights.push(w);
        ps *= pd[k];
    }
    let mut result = Vec::with_capacity(n);
    for (i, z) in blurred.iter().enumerate() {
        poll(e, i)?;
        let mut q = i;
        let mut alpha = 1.;
        for k in 0..d.len() {
            alpha *= weights[k][q % d[k]];
            q /= d[k];
        }
        result.push(alpha * real_at(&image, i) + (1. - alpha) * z.re);
    }
    store_real(e, &d, result, &image)
}
fn power_spectrum(e: &Engine, v: &Value, d: &[usize], pd: &[usize]) -> Result<Vec<f64>> {
    let a = numeric(e, "deconvwnr", v, true)?;
    if !matches!(a, Array::Numeric(_)) || a.is_empty() {
        return Err("deconvwnr: correlations must be nonempty double arrays".into());
    }
    if a.len() == 1 {
        let x = real_at(&a, 0);
        if x < 0. {
            return Err("deconvwnr: scalar correlation power must be nonnegative".into());
        }
        return Ok(vec![x; product(d)?]);
    }
    let ad = a.dims();
    let vector = ad.iter().filter(|&&n| n > 1).count() == 1;
    if vector {
        // Symmetric separable extension of a centered 1-D autocorrelation to
        // all active PSF axes; normalize so zero-lag power is unchanged.
        let mut axes: Vec<usize> = pd
            .iter()
            .enumerate()
            .filter_map(|(k, &n)| (n > 1).then_some(k))
            .collect();
        if axes.len() <= 1 {
            axes = vec![d.iter().position(|&n| n > 1).unwrap_or(0)];
        }
        let power = real_at(&a, a.len() / 2);
        if power == 0. && (0..a.len()).all(|i| real_at(&a, i) == 0.) {
            return Ok(vec![0.; product(d)?]);
        }
        if power <= 0. {
            return Err("deconvwnr: correlation zero-lag power must be positive".into());
        }
        let mut result = vec![power; product(d)?];
        let mut stride = 1;
        for (k, &length) in d.iter().enumerate() {
            if axes.contains(&k) {
                if a.len() > length {
                    return Err("deconvwnr: correlation size exceeds image size".into());
                }
                let mut x = vec![C::new(0., 0.); length];
                for i in 0..a.len() {
                    x[(i + length - a.len() / 2) % length] = C::new(real_at(&a, i), 0.);
                }
                fft_nd(e, &mut x, &[length], false)?;
                for (i, r) in result.iter_mut().enumerate() {
                    poll(e, i)?;
                    *r *= x[(i / stride) % length].norm() / power;
                }
            }
            stride *= length;
        }
        Ok(result)
    } else {
        ensure_fit("deconvwnr: correlation", &ad, d)?;
        Ok(otf(e, &a, d)?.into_iter().map(|z| z.norm()).collect())
    }
}
fn deconvwnr(e: &Engine, a: &[Value]) -> Result<Value> {
    let image = restoration_image(e, "deconvwnr", &a[0])?;
    let d = image.dims().into_owned();
    let n = image.len();
    let psf = psf_image(e, "deconvwnr", &a[1], &d, false)?;
    let pd = extend_dims(&psf.dims(), d.len());
    let h = otf(e, &psf, &d)?;
    let ratio = if a.len() == 4 {
        let noise = power_spectrum(e, &a[2], &d, &pd)?;
        let signal = power_spectrum(e, &a[3], &d, &pd)?;
        noise
            .into_iter()
            .zip(signal)
            .map(|(n, s)| {
                if s == 0. {
                    if n == 0. { 0. } else { f64::INFINITY }
                } else {
                    n / s
                }
            })
            .collect::<Vec<_>>()
    } else if let Some(v) = a.get(2) {
        let nsr = numeric(e, "deconvwnr", v, true)?;
        if !matches!(nsr, Array::Numeric(_)) || (nsr.len() != 1 && nsr.dims() != image.dims()) {
            return Err(
                "deconvwnr: NSR must be a double scalar or array the same size as image".into(),
            );
        }
        let mut r = Vec::with_capacity(n);
        for i in 0..n {
            poll(e, i)?;
            let x = real_at(&nsr, if nsr.len() == 1 { 0 } else { i });
            if x < 0. {
                return Err("deconvwnr: NSR must be nonnegative".into());
            }
            r.push(x);
        }
        r
    } else {
        vec![0.; n]
    };
    let (offset, scale) = match &image {
        Array::Typed(t) if t.is_integer() => (
            t.class().min() as f64,
            (t.class().max() - t.class().min()) as f64,
        ),
        _ => (0., 1.),
    };
    let mut spectrum = complex_data(e, &image)?;
    for z in &mut spectrum {
        *z = (*z - C::new(offset, 0.)) / scale;
    }
    fft_nd(e, &mut spectrum, &d, false)?;
    for i in 0..n {
        poll(e, i)?;
        let denom = h[i].norm_sqr() + ratio[i];
        spectrum[i] = if denom == 0. {
            C::new(0., 0.)
        } else {
            spectrum[i] * h[i].conj() / denom
        };
    }
    fft_nd(e, &mut spectrum, &d, true)?;
    store_real(
        e,
        &d,
        spectrum
            .into_iter()
            .map(|z| z.re * scale + offset)
            .collect(),
        &image,
    )
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_deblur` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_deblur};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_deblur::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        return image_deblur::call(engine, name, &values, count, out).map(Some);
    }
    Ok(None)
}
