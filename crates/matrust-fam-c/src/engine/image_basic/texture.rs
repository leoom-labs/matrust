//! Image texture and summary statistics: mean2, std2, corr2, entropy,
//! graycomatrix, graycoprops.
//!
//! Behaviour follows the public MathWorks reference pages and Haralick,
//! Shanmugam, Dinstein, "Textural Features for Image Classification" (IEEE SMC
//! 1973). No MathWorks code.
use super::{Kind, admit, arity, numbers, poll, text};
use crate::engine::{Engine, Value, limits};
use crate::{Array, Matrix, NumericClass, Result, StructArray, TypedArray};
use std::sync::Arc;

fn input_kind(name: &str, value: &Value) -> Result<Kind> {
    match value {
        Value::Matrix(_) | Value::Container(Array::Numeric(_)) => Ok(Kind::Double),
        Value::Logical(_) | Value::Container(Array::Logical(_)) => Ok(Kind::Logical),
        Value::Container(Array::Typed(t)) => Ok(Kind::Typed(t.class())),
        Value::Complex(_) | Value::Container(Array::Complex(_)) => {
            Err(format!("{name}: complex arrays are not supported"))
        }
        _ => Err(format!("{name}: expected a real numeric or logical array")),
    }
}

fn read_reals(engine: &Engine, name: &str, value: &Value) -> Result<(Kind, Vec<usize>, Vec<f64>)> {
    let kind = input_kind(name, value)?;
    let dims = value.dims().into_owned();
    let count = dims
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))
        .ok_or_else(|| format!("{name}: array size overflows"))?;
    let max = limits::memory_units(&engine.limits);
    if count > max {
        return Err(limits::memory_error(
            &format!("{name}: workspace"),
            &engine.limits,
        ));
    }
    let data = numbers(value).ok_or_else(|| format!("{name}: expected a numeric array"))?;
    Ok((kind, dims, data))
}

fn scalar_out(val: f64, single: bool) -> Result<Value> {
    if single {
        Ok(Value::Container(Array::Typed(TypedArray::from_reals(
            NumericClass::Single,
            1,
            1,
            [val].into_iter(),
        )?)))
    } else {
        Ok(Value::Matrix(Matrix::scalar(val)))
    }
}

fn mean_of(engine: &Engine, data: &[f64]) -> Result<f64> {
    if data.is_empty() {
        return Ok(f64::NAN);
    }
    let mut sum = 0.0;
    for (i, &x) in data.iter().enumerate() {
        poll(engine, i)?;
        sum += x;
    }
    Ok(sum / data.len() as f64)
}

// ----------------------------------------------------------------- mean2/std2

pub(super) fn mean2(engine: &Engine, args: &[Value]) -> Result<Value> {
    arity("mean2", args, 1, 1)?;
    let (kind, _, data) = read_reals(engine, "mean2", &args[0])?;
    let m = mean_of(engine, &data)?;
    scalar_out(m, kind == Kind::Typed(NumericClass::Single))
}

pub(super) fn std2(engine: &Engine, args: &[Value]) -> Result<Value> {
    arity("std2", args, 1, 1)?;
    let (kind, _, data) = read_reals(engine, "std2", &args[0])?;
    let n = data.len();
    let s = if n == 0 {
        f64::NAN
    } else if n == 1 {
        if data[0].is_finite() { 0.0 } else { f64::NAN }
    } else {
        let m = mean_of(engine, &data)?;
        let mut ss = 0.0;
        for (i, &x) in data.iter().enumerate() {
            poll(engine, i)?;
            let d = x - m;
            ss += d * d;
        }
        (ss / (n - 1) as f64).sqrt()
    };
    scalar_out(s, kind == Kind::Typed(NumericClass::Single))
}

// ----------------------------------------------------------------------- corr2

pub(super) fn corr2(engine: &Engine, args: &[Value]) -> Result<Value> {
    arity("corr2", args, 2, 2)?;
    let (ka, da, a) = read_reals(engine, "corr2", &args[0])?;
    let (kb, db, b) = read_reals(engine, "corr2", &args[1])?;
    if da != db {
        return Err("corr2: A and B must have the same size".into());
    }
    let single = ka == Kind::Typed(NumericClass::Single) && kb == Kind::Typed(NumericClass::Single);
    if a.is_empty() {
        return scalar_out(f64::NAN, single);
    }
    let ma = mean_of(engine, &a)?;
    let mb = mean_of(engine, &b)?;
    let (mut num, mut sa, mut sb) = (0.0, 0.0, 0.0);
    for (i, (&xa, &xb)) in a.iter().zip(&b).enumerate() {
        poll(engine, i)?;
        let da = xa - ma;
        let db = xb - mb;
        num += da * db;
        sa += da * da;
        sb += db * db;
    }
    let r = if sa == 0.0 || sb == 0.0 {
        f64::NAN
    } else {
        num / (sa * sb).sqrt()
    };
    scalar_out(r, single)
}

// --------------------------------------------------------------------- entropy

pub(super) fn entropy(engine: &Engine, args: &[Value]) -> Result<Value> {
    arity("entropy", args, 1, 1)?;
    let (kind, _, data) = read_reals(engine, "entropy", &args[0])?;
    if !matches!(
        kind,
        Kind::Double | Kind::Logical | Kind::Typed(NumericClass::Uint8 | NumericClass::Uint16)
    ) {
        return Err("entropy: I must be double, uint8, uint16, or logical".into());
    }
    if data.is_empty() {
        return Ok(Value::Matrix(Matrix::scalar(f64::NAN)));
    }
    let nbins = if kind == Kind::Logical { 2 } else { 256 };
    let mut hist = [0usize; 256];
    for (i, &v) in data.iter().enumerate() {
        poll(engine, i)?;
        let bin = match kind {
            Kind::Logical => usize::from(v != 0.0),
            Kind::Typed(NumericClass::Uint8) => v.round().clamp(0.0, 255.0) as usize,
            Kind::Typed(NumericClass::Uint16) => {
                (v * 255.0 / 65535.0).round().clamp(0.0, 255.0) as usize
            }
            Kind::Double => {
                if v.is_nan() {
                    0
                } else {
                    (v * 255.0).round().clamp(0.0, 255.0) as usize
                }
            }
            _ => unreachable!("checked class"),
        };
        hist[bin] += 1;
    }
    let total = data.len() as f64;
    let e: f64 = hist[..nbins]
        .iter()
        .filter(|&&n| n > 0)
        .map(|&n| {
            let p = n as f64 / total;
            -p * p.log2()
        })
        .sum();
    Ok(Value::Matrix(Matrix::scalar(e)))
}

// ---------------------------------------------------------------- graycomatrix

fn default_gray_limits(kind: Kind) -> (f64, f64) {
    match kind {
        Kind::Logical => (0.0, 1.0),
        Kind::Typed(NumericClass::Uint8) => (0.0, 255.0),
        Kind::Typed(NumericClass::Uint16) => (0.0, 65535.0),
        Kind::Typed(NumericClass::Uint32) => (0.0, 4294967295.0),
        Kind::Typed(NumericClass::Uint64) => (0.0, 18446744073709551615.0),
        Kind::Typed(NumericClass::Int8) => (-128.0, 127.0),
        Kind::Typed(NumericClass::Int16) => (-32768.0, 32767.0),
        Kind::Typed(NumericClass::Int32) => (-2147483648.0, 2147483647.0),
        Kind::Typed(NumericClass::Int64) => (-9223372036854775808.0, 9223372036854775807.0),
        Kind::Double | Kind::Typed(NumericClass::Single) => (0.0, 1.0),
    }
}

fn parse_scalar_bool(v: &Value, name: &str) -> Result<bool> {
    let vals = numbers(v)
        .ok_or_else(|| format!("graycomatrix: {name} must be a logical or numeric scalar"))?;
    if vals.len() != 1 || !vals[0].is_finite() || (vals[0] != 0.0 && vals[0] != 1.0) {
        return Err(format!("graycomatrix: {name} must be a logical scalar"));
    }
    Ok(vals[0] == 1.0)
}

fn parse_num_levels(v: &Value) -> Result<usize> {
    let vals = numbers(v).ok_or("graycomatrix: NumLevels must be a positive integer scalar")?;
    if vals.len() != 1 || !vals[0].is_finite() || vals[0] < 1.0 || vals[0].fract() != 0.0 {
        return Err("graycomatrix: NumLevels must be a positive integer scalar".into());
    }
    if vals[0] > usize::MAX as f64 {
        return Err("graycomatrix: NumLevels overflows".into());
    }
    Ok(vals[0] as usize)
}

fn parse_offsets(v: &Value) -> Result<Vec<(i64, i64)>> {
    let dims = v.dims();
    if dims.len() != 2 || dims[1] != 2 || dims[0] == 0 {
        return Err("graycomatrix: Offset must be a nonempty p-by-2 integer matrix".into());
    }
    let vals = numbers(v).ok_or("graycomatrix: Offset must be a numeric matrix")?;
    let p = dims[0];
    let mut out = Vec::with_capacity(p);
    for r in 0..p {
        let dr = vals[r];
        let dc = vals[p + r];
        if !dr.is_finite()
            || !dc.is_finite()
            || dr.fract() != 0.0
            || dc.fract() != 0.0
            || dr.abs() > i32::MAX as f64
            || dc.abs() > i32::MAX as f64
        {
            return Err("graycomatrix: Offset entries must be finite integers".into());
        }
        out.push((dr as i64, dc as i64));
    }
    Ok(out)
}

pub(super) fn graycomatrix(engine: &Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    engine.check_cancel()?;
    if count > 2 {
        return Err("graycomatrix: at most two outputs are supported".into());
    }
    arity("graycomatrix", args, 1, 9)?;
    if !(args.len() - 1).is_multiple_of(2) {
        return Err("graycomatrix: Name-Value arguments must come in pairs".into());
    }
    let (kind, dims, data) = read_reals(engine, "graycomatrix", &args[0])?;
    if dims.len() != 2 {
        return Err("graycomatrix: I must be a 2-D image".into());
    }
    let (h, w) = (dims[0], dims[1]);

    let mut num_levels = if kind == Kind::Logical {
        2usize
    } else {
        8usize
    };
    let mut gray_limits: Option<(f64, f64)> = None;
    let mut auto_limits = false;
    let mut offsets = vec![(0i64, 1i64)];
    let mut symmetric = false;

    for pair in args[1..].as_chunks::<2>().0 {
        let key = text(engine, &pair[0])
            .ok_or("graycomatrix: parameter name must be text")?
            .to_ascii_lowercase();
        match key.as_str() {
            "numlevels" => num_levels = parse_num_levels(&pair[1])?,
            "graylimits" => {
                let ldims = pair[1].dims();
                let len: usize = ldims.iter().product();
                if len == 0 {
                    auto_limits = true;
                    gray_limits = None;
                } else {
                    let vals = numbers(&pair[1])
                        .ok_or("graycomatrix: GrayLimits must be a 2-element numeric vector")?;
                    if vals.len() != 2
                        || !vals[0].is_finite()
                        || !vals[1].is_finite()
                        || vals[0] > vals[1]
                    {
                        return Err(
                            "graycomatrix: GrayLimits must be a 2-element vector [low high] with low <= high"
                                .into(),
                        );
                    }
                    auto_limits = false;
                    gray_limits = Some((vals[0], vals[1]));
                }
            }
            "offset" => offsets = parse_offsets(&pair[1])?,
            "symmetric" => symmetric = parse_scalar_bool(&pair[1], "Symmetric")?,
            other => return Err(format!("graycomatrix: unknown parameter '{other}'")),
        }
    }

    let (low, high) = if let Some(gl) = gray_limits {
        gl
    } else if auto_limits {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for &v in &data {
            if !v.is_nan() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        if lo.is_finite() && hi.is_finite() {
            (lo, hi)
        } else {
            (0.0, 0.0)
        }
    } else {
        default_gray_limits(kind)
    };

    let p = offsets.len();
    admit("graycomatrix", num_levels, num_levels, p)?;
    let glcm_len = num_levels
        .checked_mul(num_levels)
        .and_then(|n| n.checked_mul(p))
        .ok_or("graycomatrix: output size overflows")?;
    let max_units = limits::memory_units(&engine.limits);
    if glcm_len.saturating_add(data.len()) > max_units {
        return Err(limits::memory_error(
            "graycomatrix: workspace",
            &engine.limits,
        ));
    }

    // Scale I into 1..=NumLevels using floor partitioning over [low, high].
    let mut si = Vec::with_capacity(data.len());
    if high == low {
        for (i, &v) in data.iter().enumerate() {
            poll(engine, i)?;
            si.push(if v.is_nan() { f64::NAN } else { 1.0 });
        }
    } else {
        let slope = num_levels as f64 / (high - low);
        let intercept = 1.0 - slope * low;
        let nl_f = num_levels as f64;
        for (i, &v) in data.iter().enumerate() {
            poll(engine, i)?;
            if v.is_nan() {
                si.push(f64::NAN);
            } else {
                si.push((slope * v + intercept).floor().clamp(1.0, nl_f));
            }
        }
    }

    let mut glcm = vec![0.0; glcm_len];
    let slice_stride = num_levels * num_levels;
    for (k, &(dr, dc)) in offsets.iter().enumerate() {
        engine.check_cancel()?;
        let base = k * slice_stride;
        for c in 0..w {
            let nc = c as i64 + dc;
            if nc < 0 || nc >= w as i64 {
                continue;
            }
            let nc = nc as usize;
            for r in 0..h {
                let nr = r as i64 + dr;
                if nr < 0 || nr >= h as i64 {
                    continue;
                }
                let nr = nr as usize;
                let v1 = si[c * h + r];
                let v2 = si[nc * h + nr];
                if v1.is_nan() || v2.is_nan() {
                    continue;
                }
                let i1 = v1 as usize - 1;
                let i2 = v2 as usize - 1;
                glcm[base + i2 * num_levels + i1] += 1.0;
                if symmetric {
                    glcm[base + i1 * num_levels + i2] += 1.0;
                }
            }
        }
    }

    let g_dims = if p == 1 {
        vec![num_levels, num_levels]
    } else {
        vec![num_levels, num_levels, p]
    };
    let glcm_val = Value::Matrix(
        Matrix::from_column_vec(num_levels, num_levels * p, glcm)?.with_dims(&g_dims)?,
    );
    if count <= 1 {
        Ok(vec![glcm_val])
    } else {
        let si_val = Value::Matrix(Matrix::from_column_vec(h, w, si)?);
        Ok(vec![glcm_val, si_val])
    }
}

// ----------------------------------------------------------------- graycoprops

const ALL_PROPS: [&str; 4] = ["Contrast", "Correlation", "Energy", "Homogeneity"];

fn parse_prop_list(engine: &Engine, args: &[Value]) -> Result<Vec<&'static str>> {
    let mut raw_tokens = Vec::new();
    if let Some(arg) = args.get(1) {
        if let Some(s) = text(engine, arg) {
            for tok in s.split_ascii_whitespace() {
                raw_tokens.push(tok.to_owned());
            }
        } else if let Value::Container(Array::Cell(cell)) = arg {
            for i in 0..cell.len() {
                let elem = Value::from(cell.get_linear(i)?.as_ref().clone());
                let s = text(engine, &elem)
                    .ok_or("graycoprops: property cell elements must be text")?;
                raw_tokens.push(s);
            }
        } else {
            return Err("graycoprops: properties must be text or a cell array of text".into());
        }
    } else {
        raw_tokens.push("all".into());
    }

    if raw_tokens.is_empty() {
        return Err("graycoprops: properties must not be empty".into());
    }

    let mut out: Vec<&'static str> = Vec::new();
    let push = |p: &'static str, out: &mut Vec<&'static str>| {
        if !out.contains(&p) {
            out.push(p);
        }
    };
    for tok in raw_tokens {
        if tok.eq_ignore_ascii_case("all") {
            for p in ALL_PROPS {
                push(p, &mut out);
            }
        } else if let Some(&p) = ALL_PROPS.iter().find(|p| p.eq_ignore_ascii_case(&tok)) {
            push(p, &mut out);
        } else {
            return Err(format!("graycoprops: unknown property '{tok}'"));
        }
    }
    Ok(out)
}

pub(super) fn graycoprops(engine: &Engine, args: &[Value]) -> Result<Value> {
    arity("graycoprops", args, 1, 2)?;
    let (_, dims, data) = read_reals(engine, "graycoprops", &args[0])?;
    if dims.len() > 3 {
        return Err("graycoprops: glcm must be a 2-D or 3-D array".into());
    }
    let (m, n, p) = (dims[0], dims[1], dims.get(2).copied().unwrap_or(1));
    if m == 0 || n == 0 || p == 0 {
        return Err("graycoprops: glcm must be non-empty".into());
    }
    for (i, &v) in data.iter().enumerate() {
        poll(engine, i)?;
        if !v.is_finite() || v < 0.0 {
            return Err("graycoprops: glcm entries must be finite and nonnegative".into());
        }
    }

    let props = parse_prop_list(engine, args)?;
    let mut contrast = vec![0.0; p];
    let mut correlation = vec![0.0; p];
    let mut energy = vec![0.0; p];
    let mut homogeneity = vec![0.0; p];

    let stride = m * n;
    for k in 0..p {
        engine.check_cancel()?;
        let slice = &data[k * stride..(k + 1) * stride];
        let total: f64 = slice.iter().sum();
        if total == 0.0 {
            correlation[k] = f64::NAN;
            continue;
        }
        let mut pr = vec![0.0; m];
        let mut pc = vec![0.0; n];
        let (mut con, mut ene, mut hom) = (0.0, 0.0, 0.0);
        for j in 0..n {
            for i in 0..m {
                let prob = slice[j * m + i] / total;
                if prob == 0.0 {
                    continue;
                }
                pr[i] += prob;
                pc[j] += prob;
                let diff = (i as f64 - j as f64).abs();
                con += diff * diff * prob;
                ene += prob * prob;
                hom += prob / (1.0 + diff);
            }
        }
        contrast[k] = con;
        energy[k] = ene;
        homogeneity[k] = hom;

        let mr: f64 = pr
            .iter()
            .enumerate()
            .map(|(i, &v)| (i + 1) as f64 * v)
            .sum();
        let mc: f64 = pc
            .iter()
            .enumerate()
            .map(|(j, &v)| (j + 1) as f64 * v)
            .sum();
        let sr: f64 = pr
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let d = (i + 1) as f64 - mr;
                d * d * v
            })
            .sum::<f64>()
            .sqrt();
        let sc: f64 = pc
            .iter()
            .enumerate()
            .map(|(j, &v)| {
                let d = (j + 1) as f64 - mc;
                d * d * v
            })
            .sum::<f64>()
            .sqrt();
        if sr == 0.0 || sc == 0.0 {
            correlation[k] = f64::NAN;
        } else {
            let mut cov = 0.0;
            for j in 0..n {
                for i in 0..m {
                    let prob = slice[j * m + i] / total;
                    if prob != 0.0 {
                        cov += ((i + 1) as f64 - mr) * ((j + 1) as f64 - mc) * prob;
                    }
                }
            }
            correlation[k] = cov / (sr * sc);
        }
    }

    let names: Vec<String> = props.iter().map(|&s| s.to_owned()).collect();
    let mut slots = Vec::with_capacity(props.len());
    for &prop in &props {
        let vals = match prop {
            "Contrast" => contrast.clone(),
            "Correlation" => correlation.clone(),
            "Energy" => energy.clone(),
            "Homogeneity" => homogeneity.clone(),
            _ => unreachable!("checked property"),
        };
        slots.push(Arc::new(Array::Numeric(Matrix::from_column_vec(
            1, p, vals,
        )?)));
    }
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1,
        1,
        names,
        slots,
        &engine.cancel,
    )?)))
}
