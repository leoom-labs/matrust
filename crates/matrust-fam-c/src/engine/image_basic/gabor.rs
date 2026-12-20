//! Gabor value objects and FFT convolution. Clean room: public function docs;
//! Daugman, JOSA A 2 (1985), 1160-1169; Jain & Farrokhnia, Pattern Recognition
//! 24 (1991), 1167-1186. Finite support/normalisation follow task Amendment 1.
use super::{Engine, Kind, Value, image, numbers, poll, text};
use crate::{
    Array, Complex64, ComplexMatrix, Matrix, NumericClass, Result, StructArray, TypedArray, dsp,
};
use std::sync::Arc;

pub const TAG: f64 = 72.;
const PROPERTIES: [&str; 5] = [
    "Wavelength",
    "Orientation",
    "SpatialFrequencyBandwidth",
    "SpatialAspectRatio",
    "SpatialKernel",
];

#[derive(Clone)]
struct Filter {
    params: [f64; 4],
    kernel: ComplexMatrix,
}

fn vector(v: &Value, name: &str, property: &str, valid: impl Fn(f64) -> bool) -> Result<Vec<f64>> {
    if matches!(v, Value::Logical(_) | Value::Container(Array::Logical(_))) {
        return Err(format!(
            "{name}: {property} must be a real numeric scalar or vector"
        ));
    }
    let dims = v.dims();
    if dims.len() > 2 || (dims[0] != 1 && dims[1] != 1) {
        return Err(format!("{name}: {property} must be a scalar or vector"));
    }
    if dims.iter().product::<usize>() > 1024 {
        return Err(format!("{name}: parameter vector exceeds 1024 filters"));
    }
    let a = numbers(v).ok_or_else(|| format!("{name}: {property} must be real numeric"))?;
    if a.is_empty() || a.iter().any(|&x| !x.is_finite() || !valid(x)) {
        return Err(format!(
            "{name}: invalid {property} (wavelength >= 2, orientation in [0,360], bandwidth and aspect ratio positive)"
        ));
    }
    // Stable unique combinations, preserving the supplied parameter order.
    let mut unique = Vec::new();
    for x in a {
        if !unique.contains(&x) {
            unique.push(x);
        }
    }
    Ok(unique)
}

fn support(e: &Engine, p: [f64; 4]) -> Result<(usize, f64, f64)> {
    // exp_m1 avoids cancellation for narrow frequency bandwidths.
    let sx = p[0] / std::f64::consts::PI
        * (std::f64::consts::LN_2 / 2.).sqrt()
        * (1. + 2. / (p[2] * std::f64::consts::LN_2).exp_m1());
    let sy = sx / p[3];
    let r = (3.5 * sx.max(sy)).ceil();
    let max = super::super::limits::memory_units(&e.limits).min(crate::matrix::MAX_ELEMENTS);
    if !sx.is_finite() || !sy.is_finite() || !r.is_finite() || r > (max as f64 / 2.).sqrt() / 2. {
        return Err("gabor: kernel exceeds memory limit".into());
    }
    let r = r as usize;
    ComplexMatrix::checked_len(2 * r + 1, 2 * r + 1)?;
    Ok((r, sx, sy))
}

fn make_filters(e: &Engine, name: &str, args: &[Value], single: bool) -> Result<Vec<Filter>> {
    if args.len() < 2 || !(args.len() - 2).is_multiple_of(2) {
        return Err(format!(
            "{name}: expected wavelength, orientation and Name-Value pairs"
        ));
    }
    let w = vector(&args[0], name, "Wavelength", |x| x >= 2.)?;
    let o = vector(&args[1], name, "Orientation", |x| (0. ..=360.).contains(&x))?;
    let mut b = vec![1.];
    let mut a = vec![0.5];
    for pair in args[2..].as_chunks::<2>().0 {
        let key = text(e, &pair[0]).ok_or_else(|| format!("{name}: expected option name"))?;
        match key.to_ascii_lowercase().as_str() {
            "spatialfrequencybandwidth" => {
                b = vector(&pair[1], name, "SpatialFrequencyBandwidth", |x| x > 0.)?
            }
            "spatialaspectratio" => a = vector(&pair[1], name, "SpatialAspectRatio", |x| x > 0.)?,
            _ => return Err(format!("{name}: unknown option '{key}'")),
        }
    }
    if single && [w.len(), o.len(), b.len(), a.len()].iter().any(|&n| n != 1) {
        return Err(
            "imgaborfilt: numeric parameters must be scalar; use a gabor bank for vectors".into(),
        );
    }
    let count = w
        .len()
        .saturating_mul(o.len())
        .saturating_mul(b.len())
        .saturating_mul(a.len());
    if count > 1024 {
        return Err(format!("{name}: filter bank exceeds 1024 filters"));
    }
    // Admit the entire bank before allocating any kernel.
    let mut specs = Vec::with_capacity(count);
    let mut units = count.saturating_mul(64);
    for &aspect in &a {
        for &bandwidth in &b {
            for &orientation in &o {
                for &wavelength in &w {
                    e.check_cancel()?;
                    let p = [wavelength, orientation, bandwidth, aspect];
                    let (r, sx, sy) = support(e, p)?;
                    let n = 2 * r + 1;
                    units = units.saturating_add(n.saturating_mul(n).saturating_mul(2));
                    if units > super::super::limits::memory_units(&e.limits) {
                        return Err(format!("{name}: filter bank exceeds memory limit"));
                    }
                    specs.push((p, r, sx, sy));
                }
            }
        }
    }
    let mut filters = Vec::with_capacity(count);
    for (p, r, sx, sy) in specs {
        let n = 2 * r + 1;
        let (sn, cs) = p[1].to_radians().sin_cos();
        let mut data = Vec::with_capacity(n * n);
        for c in 0..n {
            for row in 0..n {
                poll(e, c * n + row)?;
                let x = c as f64 - r as f64;
                let y = r as f64 - row as f64; // image coordinates, y axis up
                let xp = x * cs + y * sn;
                let yp = -x * sn + y * cs;
                let envelope = (-0.5 * ((xp / sx).powi(2) + (yp / sy).powi(2))).exp();
                let (im, re) = (std::f64::consts::TAU * xp / p[0]).sin_cos();
                data.push(Complex64::new(envelope * re, envelope * im));
            }
        }
        filters.push(Filter {
            params: p,
            kernel: ComplexMatrix::from_column_vec(n, n, data, &e.cancel)?,
        });
    }
    Ok(filters)
}

fn object(e: &Engine, filters: Vec<Filter>) -> Result<Value> {
    let count = filters.len();
    let mut slots = Vec::with_capacity(count * 6);
    for f in filters {
        slots.extend(
            f.params
                .iter()
                .map(|&p| Arc::new(Array::Numeric(Matrix::scalar(p)))),
        );
        slots.push(Arc::new(Array::Complex(f.kernel)));
        slots.push(Arc::new(Array::Numeric(Matrix::scalar(TAG))));
    }
    let names = PROPERTIES
        .iter()
        .map(|s| s.to_string())
        .chain(std::iter::once(super::super::lang_more::TAG.to_string()))
        .collect();
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, count, names, slots, &e.cancel,
    )?)))
}

fn bank(v: &Value) -> Result<Vec<Filter>> {
    let Value::Container(Array::Struct(s)) = v else {
        return Err("imgaborfilt: expected a gabor object or bank".into());
    };
    if s.is_empty() || s.len() > 1024 {
        return Err("imgaborfilt: expected a nonempty gabor bank (at most 1024 filters)".into());
    }
    let get = |name: &str, i| -> Result<&Array> {
        let f = s
            .field_index(name)
            .ok_or("imgaborfilt: expected a gabor object or bank")?;
        Ok(s.get(f, i)?.as_ref())
    };
    let mut result = Vec::with_capacity(s.len());
    for i in 0..s.len() {
        if !matches!(get(super::super::lang_more::TAG, i)?, Array::Numeric(m) if m.data() == [TAG])
        {
            return Err("imgaborfilt: expected a gabor object or bank".into());
        }
        let mut p = [0.; 4];
        for (j, key) in PROPERTIES[..4].iter().enumerate() {
            let Array::Numeric(m) = get(key, i)? else {
                return Err("imgaborfilt: invalid gabor property".into());
            };
            if m.len() != 1 {
                return Err("imgaborfilt: invalid gabor property".into());
            }
            p[j] = m.data()[0];
        }
        let Array::Complex(k) = get("SpatialKernel", i)? else {
            return Err("imgaborfilt: invalid SpatialKernel".into());
        };
        if k.rows() == 0 || k.rows() != k.cols() || k.rows().is_multiple_of(2) {
            return Err("imgaborfilt: invalid SpatialKernel".into());
        }
        result.push(Filter {
            params: p,
            kernel: k.clone(),
        });
    }
    Ok(result)
}

fn fft2(e: &Engine, a: Array, inverse: bool, budget: usize) -> Result<ComplexMatrix> {
    let dir = if inverse {
        dsp::TransformDirection::Inverse
    } else {
        dsp::TransformDirection::Forward
    };
    let first = dsp::fourier(
        &a,
        dsp::FftOptions {
            length: None,
            dimension: Some(1),
        },
        dir,
        budget,
        &e.cancel,
    )?;
    let second = dsp::fourier(
        &first,
        dsp::FftOptions {
            length: None,
            dimension: Some(2),
        },
        dir,
        budget,
        &e.cancel,
    )?;
    match second {
        Array::Complex(z) => Ok(z),
        _ => Err("imgaborfilt: expected complex FFT result".into()),
    }
}

fn reflect(i: usize, r: usize, len: usize) -> usize {
    let k = (i as isize - r as isize).rem_euclid(2 * len as isize) as usize;
    if k < len { k } else { 2 * len - 1 - k }
}

fn apply(e: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    if args.len() < 2 {
        return Err(
            "imgaborfilt: expected an image and gabor bank or wavelength and orientation".into(),
        );
    }
    let img = image(e, "imgaborfilt", &args[0])?;
    if args[0].ndims() != 2 || img.c != 1 || img.h == 0 || img.w == 0 || img.kind == Kind::Logical {
        return Err("imgaborfilt: image must be a nonempty grayscale 2-D numeric matrix".into());
    }
    if img.data.iter().any(|x| !x.is_finite()) {
        return Err("imgaborfilt: image must be finite".into());
    }
    let filters = if args.len() == 2 {
        bank(&args[1])?
    } else {
        make_filters(e, "imgaborfilt", &args[1..], true)?
    };
    let r = filters.iter().map(|f| f.kernel.rows() / 2).max().unwrap();
    let (h, w) = (img.h + 2 * r, img.w + 2 * r);
    let n = h
        .checked_mul(w)
        .ok_or("imgaborfilt: workspace size overflow")?;
    let output_n = img.h.saturating_mul(img.w).saturating_mul(filters.len());
    super::admit("imgaborfilt", img.h, img.w, filters.len())?;
    let kernel_bytes: usize = filters.iter().map(|f| f.kernel.len() * 16).sum();
    // Retained bank, source, both output stacks, FFT input/output and scratch.
    let live = kernel_bytes
        .saturating_add(img.data.len().saturating_mul(8))
        .saturating_add(output_n.saturating_mul(16))
        .saturating_add(n.saturating_mul(128));
    let bytes = super::super::limits::memory_bytes(&e.limits);
    if n > crate::complex_matrix::MAX_COMPLEX_ELEMENTS || live > bytes {
        return Err("imgaborfilt: padded FFT workspace exceeds memory limit".into());
    }
    let budget = bytes - live + n * 64;
    let mut padded = vec![0.; n];
    for c in 0..w {
        for row in 0..h {
            poll(e, c * h + row)?;
            padded[c * h + row] = img.data[reflect(c, r, img.w) * img.h + reflect(row, r, img.h)];
        }
    }
    let spectrum = fft2(
        e,
        Array::Numeric(Matrix::from_column_vec(h, w, padded)?),
        false,
        budget,
    )?;
    let mut mag = Vec::with_capacity(output_n);
    let mut phase = if count >= 2 {
        Vec::with_capacity(output_n)
    } else {
        Vec::new()
    };
    for f in &filters {
        e.check_cancel()?;
        let kr = f.kernel.rows() / 2;
        let kn = f.kernel.rows();
        let mut shifted = vec![Complex64::new(0., 0.); n];
        for c in 0..kn {
            for row in 0..kn {
                poll(e, c * kn + row)?;
                let dest_c = (c + w - kr) % w;
                let dest_r = (row + h - kr) % h;
                shifted[dest_c * h + dest_r] = f.kernel.data()[c * kn + row];
            }
        }
        let transfer = fft2(
            e,
            Array::Complex(ComplexMatrix::from_column_vec(h, w, shifted, &e.cancel)?),
            false,
            budget,
        )?;
        let mut product = Vec::with_capacity(n);
        for i in 0..n {
            poll(e, i)?;
            product.push(spectrum.data()[i] * transfer.data()[i]);
        }
        drop(transfer);
        let response = fft2(
            e,
            Array::Complex(ComplexMatrix::from_column_vec(h, w, product, &e.cancel)?),
            true,
            budget,
        )?;
        for c in 0..img.w {
            for row in 0..img.h {
                poll(e, c * img.h + row)?;
                let z = response.data()[(c + r) * h + row + r];
                mag.push(z.norm());
                if count >= 2 {
                    phase.push(z.arg());
                }
            }
        }
    }
    let dims = if filters.len() == 1 {
        vec![img.h, img.w]
    } else {
        vec![img.h, img.w, filters.len()]
    };
    let store = |data: Vec<f64>| -> Result<Value> {
        let m = Matrix::from_column_vec(img.h, img.w * filters.len(), data)?.with_dims(&dims)?;
        Ok(if img.kind == Kind::Typed(NumericClass::Single) {
            Value::Container(Array::Typed(
                TypedArray::from_matrix(NumericClass::Single, &m)?.with_dims(&dims)?,
            ))
        } else {
            Value::Matrix(m)
        })
    };
    let mut result = vec![store(mag)?];
    if count >= 2 {
        result.push(store(phase)?);
    }
    Ok(result)
}

pub(super) fn call(e: &Engine, name: &str, args: &[Value], count: usize) -> Result<Vec<Value>> {
    if count > if name == "gabor" { 1 } else { 2 } {
        return Err(format!("{name}: too many output arguments"));
    }
    if name == "gabor" {
        Ok(vec![object(e, make_filters(e, name, args, false)?)?])
    } else {
        apply(e, args, count.max(1))
    }
}
