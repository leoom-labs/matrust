//! Local neighborhood statistics. Neighbors use column-major indexing.
use super::{Kind, arity, numbers, text};
use crate::engine::{Engine, Value};
use crate::{Array, LogicalMatrix, Matrix, NumericClass, Result, TypedArray};

fn store(e: &Engine, dims: &[usize], kind: Kind, data: Vec<f64>) -> Result<Value> {
    let rows = dims[0];
    let cols = dims[1..].iter().product();
    Ok(match kind {
        Kind::Double => Value::Matrix(Matrix::from_column_vec(rows, cols, data)?.with_dims(dims)?),
        Kind::Logical => Value::Logical(
            LogicalMatrix::from_column_vec(
                rows,
                cols,
                data.into_iter()
                    .map(|x| u8::from(x != 0. && !x.is_nan()))
                    .collect(),
                &e.cancel,
            )?
            .with_dims(dims)?,
        ),
        Kind::Typed(c) => Value::Container(Array::Typed(
            TypedArray::from_reals(c, rows, cols, data.into_iter())?.with_dims(dims)?,
        )),
    })
}
fn kind(v: &Value, name: &str) -> Result<Kind> {
    match v {
        Value::Matrix(_) | Value::Container(Array::Numeric(_)) => Ok(Kind::Double),
        Value::Logical(_) | Value::Container(Array::Logical(_)) => Ok(Kind::Logical),
        Value::Container(Array::Typed(t)) => match t.class() {
            NumericClass::Single
            | NumericClass::Int8
            | NumericClass::Int16
            | NumericClass::Int32
            | NumericClass::Uint8
            | NumericClass::Uint16
            | NumericClass::Uint32
            | NumericClass::Int64
            | NumericClass::Uint64 => Ok(Kind::Typed(t.class())),
        },
        _ => Err(format!("{name}: expected a real numeric or logical image")),
    }
}
fn mirror(p: i64, n: usize) -> usize {
    let n = n as i64;
    let q = p.rem_euclid(2 * n);
    if q < n {
        q as usize
    } else {
        (2 * n - 1 - q) as usize
    }
}

/// Slide a full rectangular window down each column. Restrict the shortcut to
/// data on a small binary grid, so removing/adding samples and their squares
/// is exact. This also avoids cancellation in the sample variance numerator.
/// General floating-point data retains its original two-pass calculation.
fn box_moments(
    e: &Engine,
    data: &[f64],
    (h, w): (usize, usize),
    (m, n): (usize, usize),
    symmetric: bool,
    mut write: impl FnMut(usize, f64, f64),
) -> Result<bool> {
    if h < 8 || w == 0 || m < 8 || m * n < 81 {
        return Ok(false);
    }
    let count = (m * n) as f64;
    let limit = (1u64 << 26) as f64 / count;
    let mut scale = 1.;
    for (i, &x) in data.iter().enumerate() {
        super::poll(e, i)?;
        if !x.is_finite() || x.abs() > limit {
            return Ok(false);
        }
        while (x * scale).fract() != 0. && scale < 65536. {
            scale *= 2.;
        }
        if (x * scale).fract() != 0. {
            return Ok(false);
        }
    }
    if scale > 1. {
        for (i, &x) in data.iter().enumerate() {
            super::poll(e, i)?;
            if x.abs() * scale > limit {
                return Ok(false);
            }
        }
    }
    let (top, left) = (((m - 1) / 2) as i64, ((n - 1) / 2) as i64);
    let sample = |r: i64, c: i64| {
        if symmetric {
            data[mirror(c, w) * h + mirror(r, h)]
        } else if (r as usize) < h && (c as usize) < w {
            data[c as usize * h + r as usize]
        } else {
            0.
        }
    };
    for j in 0..w {
        let mut sum = 0.;
        let mut sq = 0.;
        let columns = j as i64 - left..j as i64 - left + n as i64;
        for c in columns.clone() {
            e.check_cancel()?;
            for r in -top..m as i64 - top {
                let v = sample(r, c);
                sum += v;
                sq += v * v;
            }
        }
        write(j * h, sum, sq);
        for i in 1..h {
            super::poll_column(e, i, n)?;
            let row = i as i64 - 1 - top;
            for c in columns.clone() {
                let a = sample(row, c);
                let b = sample(row + m as i64, c);
                sum += b - a;
                sq += b * b - a * a;
            }
            write(j * h + i, sum, sq);
        }
    }
    Ok(true)
}

pub(super) fn call(e: &Engine, name: &str, args: &[Value]) -> Result<Value> {
    let ord = name == "ordfilt2";
    arity(name, args, if ord { 3 } else { 1 }, if ord { 5 } else { 2 })?;
    let dims = args[0].dims().into_owned();
    if ord && dims.len() != 2 {
        return Err("ordfilt2: A must be 2-D".into());
    }
    let input_kind = kind(&args[0], name)?;
    if name != "stdfilt"
        && matches!(
            input_kind,
            Kind::Typed(NumericClass::Int64 | NumericClass::Uint64)
        )
    {
        return Err(format!("{name}: unsupported image class"));
    }
    let nharg = if ord { args.get(2) } else { args.get(1) };
    let nd = nharg
        .map(|v| v.dims().into_owned())
        .unwrap_or_else(|| vec![3, 3]);
    if ord && nd.len() != 2 {
        return Err("ordfilt2: domain must be 2-D".into());
    }
    if nd
        .iter()
        .any(|&n| n == 0 || n > 4095 || (!ord && n % 2 == 0))
    {
        return Err(format!(
            "{name}: neighborhood dimensions must be positive and bounded{}",
            if ord { "" } else { " and odd" }
        ));
    }
    let count = dims
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))
        .ok_or_else(|| format!("{name}: image size overflows"))?;
    let nn = nd
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))
        .ok_or_else(|| format!("{name}: neighborhood size overflows"))?;
    let budget = crate::engine::limits::memory_bytes(&e.limits);
    if count
        .saturating_mul(24)
        .saturating_add(nn.saturating_mul(32))
        > budget
    {
        return Err(crate::engine::limits::memory_error(
            &format!("{name}: workspace"),
            &e.limits,
        ));
    }
    let neighborhood = nharg
        .map(|v| numbers(v).ok_or_else(|| format!("{name}: invalid neighborhood")))
        .transpose()?
        .unwrap_or_else(|| vec![1.; 9]);
    if neighborhood.iter().any(|&x| x != 0. && x != 1.) {
        return Err(format!("{name}: neighborhood must contain only 0 and 1"));
    }
    let taps: Vec<usize> = neighborhood
        .iter()
        .enumerate()
        .filter_map(|(i, &x)| (x != 0.).then_some(i))
        .collect();
    if taps.is_empty() {
        return Err(format!("{name}: neighborhood must contain at least one 1"));
    }
    if count
        .saturating_mul(taps.len())
        .saturating_mul(nd.len().max(dims.len()))
        > 256_000_000
    {
        return Err(format!(
            "{name}: image and neighborhood exceed the work limit"
        ));
    }
    let order = if ord {
        let v = numbers(&args[1]).ok_or("ordfilt2: order must be a positive integer")?;
        if v.len() != 1
            || !v[0].is_finite()
            || v[0] < 1.
            || v[0].fract() != 0.
            || v[0] > taps.len() as f64
        {
            return Err(
                "ordfilt2: order must be a positive integer no greater than the neighborhood size"
                    .into(),
            );
        }
        v[0] as usize - 1
    } else {
        0
    };
    let mut pad = if ord {
        "zeros".to_owned()
    } else {
        "symmetric".to_owned()
    };
    let mut offsets = vec![0.; nn];
    if ord && args.len() > 3 {
        if let Some(s) = text(e, &args[3]) {
            pad = s;
        } else {
            if args[3].dims().as_ref() != nd.as_slice() {
                return Err("ordfilt2: S must have the same size as domain".into());
            }
            offsets = numbers(&args[3]).ok_or("ordfilt2: S must be numeric")?;
            if args.len() > 4 {
                pad = text(e, &args[4]).ok_or("ordfilt2: padopt must be text")?;
            }
        }
        if args.len() == 5 && text(e, &args[3]).is_some() {
            return Err("ordfilt2: invalid arguments".into());
        }
    }
    if pad != "zeros" && pad != "symmetric" {
        return Err(format!("{name}: padopt must be zeros or symmetric"));
    }
    let data = numbers(&args[0]).ok_or_else(|| format!("{name}: invalid image"))?;
    let rank = nd.len().max(dims.len());
    let mut idims = dims.clone();
    idims.resize(rank, 1);
    let mut kdims = nd.clone();
    kdims.resize(rank, 1);
    if rank == 2 && count > 0 && taps.len() == nn && nn >= 81 {
        let (h, w) = (dims[0], dims[1]);
        let (m, n) = (nd[0], nd[1]);
        if ord
            && matches!(input_kind, Kind::Logical | Kind::Typed(NumericClass::Uint8))
            && offsets.iter().all(|&x| x == 0.)
        {
            let (ph, pw) = (h + m - 1, w + n - 1);
            let padding = ph.saturating_mul(pw);
            if count
                .saturating_mul(24)
                .saturating_add(nn.saturating_mul(32))
                .saturating_add(padding.saturating_mul(8))
                <= budget
                && padding <= crate::matrix::MAX_ELEMENTS
            {
                let mut padded = Vec::with_capacity(padding);
                let (top, left) = (((m - 1) / 2) as i64, ((n - 1) / 2) as i64);
                for c in -left..pw as i64 - left {
                    for r in -top..ph as i64 - top {
                        super::poll(e, padded.len())?;
                        padded.push(if pad == "symmetric" {
                            data[mirror(c, w) * h + mirror(r, h)]
                        } else if (c as usize) < w && (r as usize) < h {
                            data[c as usize * h + r as usize]
                        } else {
                            0.
                        });
                    }
                }
                let result =
                    super::filters::byte_rank_filter(e, &padded, (h, w), (m, n), order, false)?;
                return store(e, &dims, input_kind, result);
            }
        }
    }
    let mut result = vec![0.; count];
    if name == "stdfilt"
        && rank == 2
        && taps.len() == nn
        && box_moments(
            e,
            &data,
            (dims[0], dims[1]),
            (nd[0], nd[1]),
            true,
            |i, sum, sq| {
                let n = nn as f64;
                result[i] = ((n * sq - sum * sum) / (n * (n - 1.))).sqrt();
            },
        )?
    {
        return store(e, &dims, Kind::Double, result);
    }

    let mut values = Vec::with_capacity(taps.len());
    for (idx, slot) in result.iter_mut().enumerate() {
        super::poll(e, idx)?;
        values.clear();
        for (sample, &tap) in taps.iter().enumerate() {
            super::poll(e, sample)?;
            let (mut a, mut b, mut stride, mut src) = (idx, tap, 1usize, 0usize);
            let mut inside = true;
            for k in 0..rank {
                let x = (a % idims[k]) as i64;
                a /= idims[k];
                let y = (b % kdims[k]) as i64;
                b /= kdims[k];
                let pos = x + y - ((kdims[k] - 1) / 2) as i64;
                if (pad == "zeros" || name == "rangefilt") && (pos < 0 || pos >= idims[k] as i64) {
                    inside = false;
                    break;
                }
                src += mirror(pos, idims[k]) * stride;
                stride *= idims[k];
            }
            // Morphological range padding contributes neither a minimum nor
            // a maximum: only the selected in-bounds neighbors participate.
            if inside || name != "rangefilt" {
                values.push(if inside { data[src] } else { 0. } + offsets[tap]);
            }
        }
        *slot = if ord {
            if values.len() <= 16384 && !values.iter().any(|x| x.is_nan()) {
                values.select_nth_unstable_by(order, f64::total_cmp);
            } else {
                values.sort_by(super::filters::nan_last);
            }
            values[order]
        } else if name == "rangefilt" {
            if values.is_empty() {
                *slot = 0.;
                continue;
            }
            if values.iter().any(|v| v.is_nan()) {
                f64::NAN
            } else {
                let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
                let hi = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                hi - lo
            }
        } else if values.len() <= 1 {
            if values.first().is_some_and(|v| v.is_finite()) {
                0.
            } else {
                f64::NAN
            }
        } else {
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            (values.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>()
                / values.len().saturating_sub(1) as f64)
                .sqrt()
        };
    }
    let output_kind = if name == "stdfilt" {
        Kind::Double
    } else if name == "rangefilt" {
        match input_kind {
            Kind::Typed(NumericClass::Int8) => Kind::Typed(NumericClass::Uint8),
            Kind::Typed(NumericClass::Int16) => Kind::Typed(NumericClass::Uint16),
            Kind::Typed(NumericClass::Int32) => Kind::Typed(NumericClass::Uint32),
            x => x,
        }
    } else {
        input_kind
    };
    store(e, &dims, output_kind, result)
}

/// Local population variance, with the zero padding used by SciPy's Wiener reference.
pub(super) fn wiener(e: &Engine, args: &[Value], outputs: usize) -> Result<Vec<Value>> {
    arity("wiener2", args, 1, 3)?;
    if outputs > 2 {
        return Err("wiener2: too many output arguments".into());
    }
    let dims = args[0].dims().into_owned();
    if dims.len() != 2 {
        return Err("wiener2: I must be 2-D".into());
    }
    let k = kind(&args[0], "wiener2")?;
    if !noise_class(k) {
        return Err("wiener2: I must be double, single, int16, uint8 or uint16".into());
    }
    let shape = if let Some(v) = args.get(1) {
        numbers(v).ok_or("wiener2: neighborhood must be [m n]")?
    } else {
        vec![3., 3.]
    };
    if shape.len() != 2
        || shape
            .iter()
            .any(|&x| !x.is_finite() || x < 1. || x > 4095. || x.fract() != 0.)
    {
        return Err("wiener2: neighborhood must be [m n] positive integers".into());
    }
    let (kh, kw) = (shape[0] as usize, shape[1] as usize);
    let noise = if let Some(v) = args.get(2) {
        let n = numbers(v).ok_or("wiener2: noise must be a nonnegative scalar")?;
        if n.len() != 1 || !n[0].is_finite() || n[0] < 0. {
            return Err("wiener2: noise must be a nonnegative scalar".into());
        }
        Some(n[0])
    } else {
        None
    };
    let (h, w) = (dims[0], dims[1]);
    let count = h.checked_mul(w).ok_or("wiener2: image size overflows")?;
    if count.saturating_mul(kh).saturating_mul(kw) > 256_000_000 {
        return Err("wiener2: image and neighborhood exceed the work limit".into());
    }
    if count.saturating_mul(32) > crate::engine::limits::memory_bytes(&e.limits) {
        return Err(crate::engine::limits::memory_error(
            "wiener2: workspace",
            &e.limits,
        ));
    }
    let mut data = numbers(&args[0]).ok_or("wiener2: invalid image")?;
    let (low, span) = intensity_scale(k);
    for x in &mut data {
        *x = (*x - low) / span;
    }
    let mut means = vec![0.; count];
    let mut vars = vec![0.; count];
    let n = (kh * kw) as f64;
    if !box_moments(e, &data, (h, w), (kh, kw), false, |idx, sum, sq| {
        means[idx] = sum / n;
        vars[idx] = (sq / n - means[idx] * means[idx]).max(0.);
    })? {
        // Zero padding contributes nothing. Clip once, then keep the original
        // accumulation order on each contiguous source column.
        let (top, left) = ((kh - 1) / 2, (kw - 1) / 2);
        for j in 0..w {
            let columns = j.saturating_sub(left)..(j + kw - left).min(w);
            for i in 0..h {
                let idx = j * h + i;
                super::poll_column(e, idx, kh * kw)?;
                let (mut sum, mut sq) = (0., 0.);
                let (lo, hi) = (i.saturating_sub(top), (i + kh - top).min(h));
                for col in columns.clone() {
                    if kh * kw >= 65536 {
                        super::poll_column(e, col, kh)?;
                    }
                    for &v in &data[col * h + lo..col * h + hi] {
                        sum += v;
                        sq += v * v;
                    }
                }
                means[idx] = sum / n;
                vars[idx] = (sq / n - means[idx] * means[idx]).max(0.);
            }
        }
    }
    let nv = noise.unwrap_or_else(|| {
        if count == 0 {
            0.
        } else {
            vars.iter().sum::<f64>() / count as f64
        }
    });
    let result = (0..count)
        .map(|i| {
            if vars[i] <= nv || vars[i] == 0. {
                means[i] * span + low
            } else {
                (means[i] + (data[i] - means[i]) * (vars[i] - nv) / vars[i]) * span + low
            }
        })
        .collect();
    let mut out = vec![store(e, &dims, k, result)?];
    if outputs > 1 {
        out.push(Value::Matrix(Matrix::from_column_vec(1, 1, vec![nv])?));
    }
    Ok(out)
}

fn noise_class(k: Kind) -> bool {
    matches!(
        k,
        Kind::Double
            | Kind::Typed(
                NumericClass::Single
                    | NumericClass::Int16
                    | NumericClass::Uint8
                    | NumericClass::Uint16
            )
    )
}

/// The unit interval represents the full integer class range, including signed
/// images. Floating images already use unit intensities.
fn intensity_scale(k: Kind) -> (f64, f64) {
    match k {
        Kind::Typed(NumericClass::Uint8) => (0., 255.),
        Kind::Typed(NumericClass::Uint16) => (0., 65535.),
        Kind::Typed(NumericClass::Uint32) => (0., 4294967295.),
        Kind::Typed(NumericClass::Int8) => (-128., 255.),
        Kind::Typed(NumericClass::Int16) => (-32768., 65535.),
        Kind::Typed(NumericClass::Int32) => (-2147483648., 4294967295.),
        _ => (0., 1.),
    }
}

fn scalar(v: &Value, what: &str) -> Result<f64> {
    let a = numbers(v).ok_or_else(|| format!("{what} must be a finite real scalar"))?;
    if a.len() != 1 || !a[0].is_finite() {
        return Err(format!("{what} must be a finite real scalar"));
    }
    Ok(a[0])
}

fn workspace(e: &Engine, name: &str, count: usize, bytes: usize) -> Result<()> {
    if count.saturating_mul(bytes) > crate::engine::limits::memory_bytes(&e.limits) {
        return Err(crate::engine::limits::memory_error(
            &format!("{name}: workspace"),
            &e.limits,
        ));
    }
    Ok(())
}

/// Knuth's product method for small means; Hormann (1993), algorithm PTRS,
/// for means >= 10. Reuse the existing Loader Poisson mass for stable rejection
/// at the documented double-image scale (up to 1e12), without lgamma cancellation.
fn poisson(e: &mut Engine, lambda: f64) -> Result<f64> {
    if lambda == 0. {
        return Ok(0.);
    }
    if lambda < 10. {
        let limit = (-lambda).exp();
        let mut product = 1.;
        for k in 0..1024 {
            super::poll(e, k)?;
            product *= e.random.next_f64();
            if product <= limit {
                return Ok(k as f64);
            }
        }
    } else {
        let b = 0.931 + 2.53 * lambda.sqrt();
        let a = -0.059 + 0.02483 * b;
        let inv_alpha = 1.1239 + 1.1328 / (b - 3.4);
        let vr = 0.9277 - 3.6224 / (b - 2.);
        for attempt in 0..1024 {
            super::poll(e, attempt)?;
            let u = e.random.next_f64() - 0.5;
            let v = e.random.next_f64();
            let us = 0.5 - u.abs();
            if us == 0. {
                continue;
            }
            let k = ((2. * a / us + b) * u + lambda + 0.43).floor();
            if k < 0. || (us < 0.013 && v > us) {
                continue;
            }
            if us >= 0.07 && v <= vr {
                return Ok(k);
            }
            let mass = crate::engine::stats_dist::families::Family::Poiss.pdf(k, &[lambda]);
            if (v * inv_alpha / (a / (us * us) + b)).ln() <= mass.ln() {
                return Ok(k);
            }
        }
    }
    Err("imnoise: Poisson sampler exceeded the work limit".into())
}

pub(super) fn noise(e: &mut Engine, args: &[Value]) -> Result<Value> {
    arity("imnoise", args, 2, 4)?;
    let k = kind(&args[0], "imnoise")?;
    if !noise_class(k) {
        return Err("imnoise: I must be double, single, int16, uint8 or uint16".into());
    }
    let name = text(e, &args[1])
        .ok_or("imnoise: noise type must be text")?
        .to_ascii_lowercase();
    let dims = args[0].dims().into_owned();
    let count = args[0].dims().iter().product();
    workspace(e, "imnoise", count, 40)?;
    let mut mean = 0.;
    let mut variance = 0.;
    let mut density = 0.;
    let mut local = Vec::new();
    let mut map = Vec::new();
    match name.as_str() {
        "gaussian" => {
            mean = args
                .get(2)
                .map(|v| scalar(v, "imnoise: mean"))
                .transpose()?
                .unwrap_or(0.);
            variance = args
                .get(3)
                .map(|v| scalar(v, "imnoise: variance"))
                .transpose()?
                .unwrap_or(0.01);
        }
        "localvar" => {
            arity("imnoise localvar", args, 3, 4)?;
            let var_arg = if args.len() == 3 { &args[2] } else { &args[3] };
            if args.len() == 3 {
                if var_arg.dims() != args[0].dims() {
                    return Err("imnoise: local variance must have the same size as I".into());
                }
            } else {
                let d = args[2].dims();
                if d.len() != 2 || (d[0] != 1 && d[1] != 1) {
                    return Err("imnoise: intensity_map must be a vector".into());
                }
                let map_count: usize = args[2].dims().iter().product();
                workspace(
                    e,
                    "imnoise",
                    count
                        .saturating_mul(40)
                        .saturating_add(map_count.saturating_mul(16)),
                    1,
                )?;
                map = numbers(&args[2]).ok_or("imnoise: invalid intensity_map")?;
                let vd = var_arg.dims();
                if vd.len() != 2
                    || (vd[0] != 1 && vd[1] != 1)
                    || var_arg.dims().iter().product::<usize>() != map.len()
                {
                    return Err(
                        "imnoise: variance and intensity_map must be equal-length vectors".into(),
                    );
                }
                if map.len() < 2
                    || map.iter().any(|x| !x.is_finite() || *x < 0. || *x > 1.)
                    || map.windows(2).any(|w| w[0] >= w[1])
                    || map[0] != 0.
                    || map[map.len() - 1] != 1.
                {
                    return Err("imnoise: intensity_map must increase strictly from 0 to 1".into());
                }
            }
            local = numbers(var_arg).ok_or("imnoise: local variance must be numeric")?;
            if local.iter().any(|x| !x.is_finite() || *x < 0.) {
                return Err("imnoise: local variance must be finite and nonnegative".into());
            }
        }
        "poisson" => {
            arity("imnoise poisson", args, 2, 2)?;
            if k == Kind::Typed(NumericClass::Int16) {
                return Err("imnoise: poisson does not support int16 images".into());
            }
        }
        "salt & pepper" => {
            arity("imnoise salt & pepper", args, 2, 3)?;
            density = args
                .get(2)
                .map(|v| scalar(v, "imnoise: density"))
                .transpose()?
                .unwrap_or(0.05);
            if !(0. ..=1.).contains(&density) {
                return Err("imnoise: density must be in [0, 1]".into());
            }
        }
        "speckle" => {
            arity("imnoise speckle", args, 2, 3)?;
            variance = args
                .get(2)
                .map(|v| scalar(v, "imnoise: variance"))
                .transpose()?
                .unwrap_or(0.05);
        }
        _ => return Err(
            "imnoise: unknown noise type (gaussian, localvar, poisson, salt & pepper or speckle)"
                .into(),
        ),
    }
    if variance < 0. {
        return Err("imnoise: variance must be nonnegative".into());
    }
    let (low, span) = intensity_scale(k);
    let mut data = numbers(&args[0]).ok_or("imnoise: invalid image")?;
    if data.iter().any(|x| !x.is_finite()) {
        return Err("imnoise: image intensities must be finite".into());
    }
    let poisson_scale = match k {
        Kind::Double => 1e12,
        Kind::Typed(NumericClass::Single) => 1e6,
        _ => span,
    };
    for (i, slot) in data.iter_mut().enumerate() {
        super::poll(e, i)?;
        let x = ((*slot - low) / span).clamp(0., 1.);
        let y = match name.as_str() {
            "gaussian" => x + mean + variance.sqrt() * e.random.next_normal(),
            "localvar" => {
                let v = if map.is_empty() {
                    local[i]
                } else {
                    let j = map
                        .partition_point(|t| *t <= x)
                        .saturating_sub(1)
                        .min(map.len() - 2);
                    local[j] + (local[j + 1] - local[j]) * (x - map[j]) / (map[j + 1] - map[j])
                };
                x + v.sqrt() * e.random.next_normal()
            }
            "poisson" => poisson(e, x * poisson_scale)? / poisson_scale,
            "salt & pepper" => {
                let u = e.random.next_f64();
                if u < density / 2. {
                    0.
                } else if u < density {
                    1.
                } else {
                    x
                }
            }
            _ => x + x * 12f64.sqrt() * variance.sqrt() * (e.random.next_f64() - 0.5),
        };
        *slot = y.clamp(0., 1.) * span + low;
    }
    store(e, &dims, k, data)
}

// IEC 61966-2-1 sRGB, CIE 1976 L*a*b*, native D65 white. Only L*/100 is
// sharpened, leaving a* and b* fixed until the final RGB gamut clipping.
const SRGB_XYZ: [f64; 9] = [
    0.4124564, 0.3575761, 0.1804375, 0.2126729, 0.7151522, 0.0721750, 0.0193339, 0.1191920,
    0.9503041,
];
const D65: [f64; 3] = [0.95047, 1., 1.08883];
fn lab_f(x: f64) -> f64 {
    if x > (6f64 / 29.).powi(3) {
        x.cbrt()
    } else {
        x / (3. * (6f64 / 29.).powi(2)) + 4. / 29.
    }
}
fn lab_inv(x: f64) -> f64 {
    if x > 6. / 29. {
        x.powi(3)
    } else {
        3. * (6f64 / 29.).powi(2) * (x - 4. / 29.)
    }
}
fn linear(x: f64) -> f64 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}
fn encoded(x: f64) -> f64 {
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    }
}

pub(super) fn sharpen(e: &Engine, args: &[Value]) -> Result<Value> {
    arity("imsharpen", args, 1, 7)?;
    if args.len().is_multiple_of(2) {
        return Err("imsharpen: options must be name-value pairs".into());
    }
    let dims = args[0].dims().into_owned();
    if dims.len() > 3 || (dims.len() == 3 && dims[2] != 3) {
        return Err("imsharpen: A must be a grayscale or RGB image".into());
    }
    let k = kind(&args[0], "imsharpen")?;
    if matches!(
        k,
        Kind::Logical | Kind::Typed(NumericClass::Int64 | NumericClass::Uint64)
    ) {
        return Err("imsharpen: unsupported image class".into());
    }
    let (mut radius, mut amount, mut threshold) = (1., 0.8, 0.);
    for pair in args[1..].as_chunks::<2>().0 {
        let key = text(e, &pair[0]).ok_or("imsharpen: option name must be text")?;
        let v = scalar(&pair[1], &format!("imsharpen: {key}"))?;
        match key.to_ascii_lowercase().as_str() {
            "radius" if v > 0. && v <= 1023. => radius = v,
            "radius" => return Err("imsharpen: Radius must be positive and at most 1023".into()),
            "amount" if v >= 0. => amount = v,
            "amount" => return Err("imsharpen: Amount must be nonnegative".into()),
            "threshold" if (0. ..=1.).contains(&v) => threshold = v,
            "threshold" => return Err("imsharpen: Threshold must be in [0, 1]".into()),
            _ => return Err(format!("imsharpen: unknown option '{key}'")),
        }
    }
    let count = args[0].dims().iter().product();
    workspace(e, "imsharpen", count, 112)?;
    let (h, w) = (dims[0], dims[1]);
    let n = h * w;
    let half = (2. * radius).ceil() as usize;
    let side = 2 * half + 1;
    let padding = h
        .saturating_add(side - 1)
        .saturating_mul(w)
        .max(h.saturating_mul(w.saturating_add(side - 1)));
    workspace(
        e,
        "imsharpen",
        count
            .saturating_mul(112)
            .saturating_add(padding.saturating_mul(8))
            .saturating_add(side.saturating_mul(8)),
        1,
    )?;
    if n.saturating_mul(side).saturating_mul(2) > 256_000_000 {
        return Err("imsharpen: image and Radius exceed the work limit".into());
    }
    let (low, span) = intensity_scale(k);
    let mut data = numbers(&args[0]).ok_or("imsharpen: invalid image")?;
    if data.iter().any(|x| !x.is_finite()) {
        return Err("imsharpen: image intensities must be finite".into());
    }
    if count == 0 || amount == 0. {
        return store(e, &dims, k, data);
    }
    let rgb = dims.len() == 3;
    let xyz = nalgebra::Matrix3::from_row_slice(&SRGB_XYZ);
    let solve = xyz.lu();
    let mut lab = if rgb { vec![[0.; 3]; n] } else { Vec::new() };
    let mut light = vec![0.; n];
    for i in 0..n {
        super::poll(e, i)?;
        if rgb {
            let v = nalgebra::Vector3::from_fn(|c, _| {
                linear(((data[c * n + i] - low) / span).clamp(0., 1.))
            });
            let f = (xyz * v).zip_map(&nalgebra::Vector3::from_row_slice(&D65), |x, w| {
                lab_f(x / w)
            });
            lab[i] = [
                116. * f[1] - 16.,
                500. * (f[0] - f[1]),
                200. * (f[1] - f[2]),
            ];
            light[i] = lab[i][0] / 100.;
        } else {
            light[i] = (data[i] - low) / span;
        }
    }
    // Divide before squaring so every positive finite Radius, including
    // subnormal values, yields a well-defined central Gaussian sample.
    let mut kernel: Vec<f64> = (0..side)
        .map(|i| (-0.5 * ((i as f64 - half as f64) / radius).powi(2)).exp())
        .collect();
    let total: f64 = kernel.iter().sum();
    for x in &mut kernel {
        *x /= total;
    }
    let img = super::Img {
        h,
        w,
        c: 1,
        kind: Kind::Double,
        data: light.clone(),
    };
    let blur = super::filters::filter_image(
        e,
        "imsharpen",
        &img,
        &kernel,
        (side, 1),
        super::filters::Boundary::Replicate,
        false,
    )?;
    let blur = super::filters::filter_image(
        e,
        "imsharpen",
        &blur,
        &kernel,
        (1, side),
        super::filters::Boundary::Replicate,
        false,
    )?;
    for i in 0..n {
        super::poll(e, i)?;
        let detail = light[i] - blur.data[i];
        // A hard minimum contrast on the normalized unsharp mask. The public
        // docs specify the intent, but not the threshold transfer function.
        if detail.abs() <= threshold {
            continue;
        }
        let value = (light[i] + amount * detail).clamp(0., 1.);
        if rgb {
            let fy = (100. * value + 16.) / 116.;
            let f = [fy + lab[i][1] / 500., fy, fy - lab[i][2] / 200.];
            let target = nalgebra::Vector3::from_fn(|c, _| lab_inv(f[c]) * D65[c]);
            let v = solve.solve(&target).expect("nonsingular sRGB matrix");
            for c in 0..3 {
                data[c * n + i] = encoded(v[c]).clamp(0., 1.) * span + low;
            }
        } else {
            data[i] = value * span + low;
        }
    }
    store(e, &dims, k, data)
}
