//! Two-dimensional FIR design. The frequency transformation uses the
//! Chebyshev recurrence from the documented substitution cos(w) = T(w1,w2).
use super::{Engine, Value, image};
use crate::{Matrix, Result};

pub(super) fn ftrans2(engine: &Engine, args: &[Value]) -> Result<Value> {
    if args.is_empty() {
        return Err("ftrans2: not enough input arguments".into());
    }
    if args.len() > 2 {
        return Err("ftrans2: too many input arguments".into());
    }
    let b = image(engine, "ftrans2", &args[0])?;
    if b.c != 1
        || (b.h != 1 && b.w != 1)
        || b.data.is_empty()
        || b.data.len() % 2 == 0
        || b.data.iter().any(|v| !v.is_finite())
        || b.data.iter().zip(b.data.iter().rev()).any(|(x, y)| x != y)
    {
        return Err("ftrans2: b must be a finite, odd-length symmetric vector".into());
    }
    let (th, tw, t) = if args.len() == 2 {
        let t = image(engine, "ftrans2", &args[1])?;
        if t.c != 1
            || t.h == 0
            || t.w == 0
            || t.h % 2 == 0
            || t.w % 2 == 0
            || t.data.iter().any(|v| !v.is_finite())
        {
            return Err("ftrans2: transform must be a finite matrix with odd dimensions".into());
        }
        (t.h, t.w, t.data)
    } else {
        (
            3,
            3,
            vec![0.125, 0.25, 0.125, 0.25, -0.5, 0.25, 0.125, 0.25, 0.125],
        )
    };
    let order = b.data.len() / 2;
    let rows = (th - 1)
        .checked_mul(order)
        .and_then(|v| v.checked_add(1))
        .ok_or("ftrans2: output size overflows")?;
    let cols = (tw - 1)
        .checked_mul(order)
        .and_then(|v| v.checked_add(1))
        .ok_or("ftrans2: output size overflows")?;
    super::admit("ftrans2", rows, cols, 1)?;
    let len = rows
        .checked_mul(cols)
        .ok_or("ftrans2: output size overflows")?;
    if len.saturating_mul(4) > super::super::limits::memory_units(&engine.limits)
        || len
            .saturating_mul(th)
            .saturating_mul(tw)
            .saturating_mul(order)
            > 100_000_000
    {
        return Err("ftrans2: workspace or operation limit exceeded".into());
    }
    let mut prev = vec![0.; len];
    let center = (cols / 2) * rows + rows / 2;
    prev[center] = 1.;
    let mut result = vec![0.; len];
    result[center] = b.data[order];
    if order == 0 {
        return Ok(Value::Matrix(Matrix::from_column_vec(rows, cols, result)?));
    }
    let mut curr = vec![0.; len];
    for c in 0..tw {
        for r in 0..th {
            curr[(cols / 2 + c - tw / 2) * rows + rows / 2 + r - th / 2] = t[c * th + r];
        }
    }
    for i in 0..len {
        result[i] += 2. * b.data[order - 1] * curr[i];
    }
    for k in 2..=order {
        let mut next = vec![0.; len];
        for c in 0..cols {
            super::poll_column(engine, c, rows)?;
            for r in 0..rows {
                let v = curr[c * rows + r];
                if v == 0. {
                    continue;
                }
                for tc in 0..tw {
                    for tr in 0..th {
                        let rr = r as isize + tr as isize - (th / 2) as isize;
                        let cc = c as isize + tc as isize - (tw / 2) as isize;
                        if rr >= 0 && rr < rows as isize && cc >= 0 && cc < cols as isize {
                            next[cc as usize * rows + rr as usize] += 2. * v * t[tc * th + tr];
                        }
                    }
                }
            }
        }
        for i in 0..len {
            next[i] -= prev[i];
            result[i] += 2. * b.data[order - k] * next[i];
        }
        prev = curr;
        curr = next;
    }
    Ok(Value::Matrix(Matrix::from_column_vec(rows, cols, result)?))
}

// Definitions: public freqz2/fsamp2/fwind1/fwind2 reference pages. No vendor
// implementation is used. All transforms use the existing bounded FFT kernel.
use crate::{Array, Complex64, ComplexMatrix, NumericClass, TypedArray, dsp};
use nalgebra::DMatrix;
use std::f64::consts::PI;

const MAX_WORK: usize = 100_000_000;

fn workspace(e: &Engine, name: &str, units: usize, work: usize) -> Result<()> {
    e.check_cancel()?;
    if units > super::super::limits::memory_units(&e.limits) || work > MAX_WORK {
        return Err(format!("{name}: workspace or operation limit exceeded"));
    }
    Ok(())
}

fn shape(e: &Engine, name: &str, rows: usize, cols: usize) -> Result<usize> {
    super::admit(name, rows, cols, 1)?;
    if rows == 0 || cols == 0 || rows.max(cols) > dsp::MAX_FFT_LENGTH {
        return Err(format!("{name}: dimensions must be between 1 and 1048576"));
    }
    let len = rows * cols;
    workspace(e, name, len.saturating_mul(16), 0)?;
    Ok(len)
}

fn numeric(e: &Engine, name: &str, v: &Value) -> Result<Array> {
    let a = v.clone().array(&e.cancel)?;
    if a.ndims() != 2 || a.rows() == 0 || a.cols() == 0 {
        return Err(format!(
            "{name}: expected a nonempty finite 2-D numeric matrix"
        ));
    }
    shape(e, name, a.rows(), a.cols())?;
    let a = match a {
        Array::Numeric(_) | Array::Complex(_) => a,
        Array::Typed(ref t) => Array::Numeric(t.to_matrix()?),
        _ => {
            return Err(format!(
                "{name}: expected a nonempty finite 2-D numeric matrix"
            ));
        }
    };
    for i in 0..a.rows() * a.cols() {
        if i % super::POLL == 0 {
            e.check_cancel()?;
        }
        let z = at(&a, i);
        if !z.re.is_finite() || !z.im.is_finite() {
            return Err(format!("{name}: matrix values must be finite"));
        }
    }
    Ok(a)
}

fn at(a: &Array, i: usize) -> Complex64 {
    match a {
        Array::Numeric(m) => Complex64::new(m.data()[i], 0.),
        Array::Complex(m) => m.data()[i],
        _ => unreachable!("numeric admission"),
    }
}

fn single(v: &Value) -> bool {
    matches!(v, Value::Container(Array::Typed(t)) if t.class() == NumericClass::Single)
}

fn real_vector(e: &Engine, name: &str, v: &Value, what: &str) -> Result<Vec<f64>> {
    let m = image(e, name, v)?;
    if m.c != 1
        || (m.h != 1 && m.w != 1)
        || m.data.is_empty()
        || m.data.iter().any(|x| !x.is_finite())
    {
        return Err(format!("{name}: {what} must be a nonempty finite vector"));
    }
    Ok(m.data)
}

fn frequencies(e: &Engine, name: &str, v: &Value) -> Result<Vec<f64>> {
    let f = real_vector(e, name, v, "frequency")?;
    if f.iter().any(|x| x.abs() > 1.) {
        return Err(format!("{name}: frequencies must lie in [-1, 1]"));
    }
    Ok(f)
}

fn dimensions(e: &Engine, name: &str, v: &Value, scalar: bool) -> Result<(usize, usize)> {
    let d = real_vector(e, name, v, "size")?;
    if (d.len() != 2 && !(scalar && d.len() == 1))
        || d.iter()
            .any(|&x| x < 1. || x.fract() != 0. || x > dsp::MAX_FFT_LENGTH as f64)
    {
        return Err(format!(
            "{name}: size must contain positive integers up to 1048576"
        ));
    }
    Ok((d[0] as usize, d[d.len() - 1] as usize))
}

fn grid(n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| 2. * (i as f64 - (n / 2) as f64) / n as f64)
        .collect()
}

fn value(
    e: &Engine,
    rows: usize,
    cols: usize,
    data: Vec<Complex64>,
    as_single: bool,
) -> Result<Value> {
    e.check_cancel()?;
    let peak = data.iter().map(|z| z.norm()).fold(0., f64::max);
    if data.iter().all(|z| z.im.abs() <= 64. * f64::EPSILON * peak) {
        let data = data.into_iter().map(|z| z.re).collect::<Vec<_>>();
        if as_single {
            return Ok(Value::Container(Array::Typed(TypedArray::from_reals(
                NumericClass::Single,
                rows,
                cols,
                data.into_iter(),
            )?)));
        }
        return Ok(Value::Matrix(Matrix::from_column_vec(rows, cols, data)?));
    }
    let m = ComplexMatrix::from_column_vec(rows, cols, data, &e.cancel)?;
    Ok(Value::Complex(if as_single {
        m.cast_single(&e.cancel)?
    } else {
        m
    }))
}

fn fft2(e: &Engine, a: Array, inverse: bool) -> Result<Array> {
    let direction = if inverse {
        dsp::TransformDirection::Inverse
    } else {
        dsp::TransformDirection::Forward
    };
    // Reserve the caller's input, shifted output and conversion buffers as well
    // as the transform's own plan/output/scratch admission.
    let live = a.rows().saturating_mul(a.cols()).saturating_mul(64);
    let budget = super::super::limits::memory_bytes(&e.limits).saturating_sub(live);
    let first = dsp::fourier(
        &a,
        dsp::FftOptions {
            length: None,
            dimension: Some(1),
        },
        direction,
        budget,
        &e.cancel,
    )?;
    dsp::fourier(
        &first,
        dsp::FftOptions {
            length: None,
            dimension: Some(2),
        },
        direction,
        budget,
        &e.cancel,
    )
}

pub(super) fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut super::super::Execution,
) -> Result<Vec<Value>> {
    if name == "freqz2" {
        return freqz2(e, args, count, out);
    }
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let h = match name {
        "fsamp2" => {
            if args.len() == 4 {
                let hd = numeric(e, name, &args[2])?;
                let (m, n) = dimensions(e, name, &args[3], false)?;
                if hd.rows().saturating_mul(hd.cols()) < m.saturating_mul(n) {
                    out.output.push("Warning: fsamp2: fewer than m*n frequency points; returning a minimum-norm least-squares design".into());
                }
            }
            fsamp2(e, args)?
        }
        "fwind1" => fwind1(e, args)?,
        "fwind2" => fwind2(e, args)?,
        _ => unreachable!(),
    };
    Ok(vec![h])
}

pub(super) fn freqz2(
    e: &mut Engine,
    args: &[Value],
    count: usize,
    out: &mut super::super::Execution,
) -> Result<Vec<Value>> {
    let name = "freqz2";
    if args.is_empty() || args.len() > 4 {
        return Err(
            "freqz2: expected h, optional size or f1/f2, and optional sample spacing".into(),
        );
    }
    if count > 3 {
        return Err("freqz2: too many output arguments".into());
    }
    let h = numeric(e, name, &args[0])?;
    let mut nx = 64;
    let mut ny = 64;
    let mut specified = None;
    let mut spacing = None;
    match args.len() {
        1 => {}
        2 => {
            (nx, ny) = dimensions(e, name, &args[1], true)?;
        }
        3 | 4 => {
            let a = real_vector(e, name, &args[1], "size or frequency")?;
            let b = real_vector(e, name, &args[2], "size, frequency or spacing")?;
            let positive_int = |x: f64| x >= 1. && x.fract() == 0.;
            if a.len() == 1 && b.len() == 1 && positive_int(a[0]) && positive_int(b[0]) {
                nx = dimensions(e, name, &args[1], true)?.0;
                ny = dimensions(e, name, &args[2], true)?.0;
                spacing = args.get(3);
            } else if args.len() == 3
                && ((a.len() == 2 && a.iter().copied().all(positive_int))
                    || (a.len() == 1 && a[0] > 1. && positive_int(a[0])))
            {
                (nx, ny) = dimensions(e, name, &args[1], true)?;
                spacing = Some(&args[2]);
            } else {
                let x = frequencies(e, name, &args[1])?;
                let y = frequencies(e, name, &args[2])?;
                nx = x.len();
                ny = y.len();
                specified = Some((x, y));
                spacing = args.get(3);
            }
        }
        _ => unreachable!(),
    }
    let len = shape(e, name, ny, nx)?;
    let (dx, dy) = if let Some(v) = spacing {
        let s = real_vector(e, name, v, "sample spacing")?;
        if !(1..=2).contains(&s.len()) || s.iter().any(|&x| x <= 0.) {
            return Err("freqz2: sample spacing must be a positive scalar or [dx dy]".into());
        }
        (s[0], s[s.len() - 1])
    } else {
        (0.5, 0.5)
    };
    let (mut x, mut y, data) = if let Some((x, y)) = specified {
        workspace(
            e,
            name,
            len.saturating_mul(16)
                .saturating_add(h.rows() * h.cols() * 2),
            len.saturating_mul(h.rows()).saturating_mul(h.cols()),
        )?;
        let mut data = vec![Complex64::new(0., 0.); len];
        for (c, &fx) in x.iter().enumerate() {
            for (r, &fy) in y.iter().enumerate() {
                e.check_cancel()?;
                let mut sum = Complex64::new(0., 0.);
                for hc in 0..h.cols() {
                    for hr in 0..h.rows() {
                        if (hc * h.rows() + hr) % 4096 == 0 {
                            e.check_cancel()?;
                        }
                        let phase = PI
                            * (fx * (hc as f64 - ((h.cols() - 1) / 2) as f64)
                                + fy * (hr as f64 - ((h.rows() - 1) / 2) as f64));
                        sum += at(&h, hc * h.rows() + hr) * Complex64::from_polar(1., phase);
                    }
                }
                data[c * ny + r] = sum;
            }
        }
        (x, y, data)
    } else {
        let mut padded = vec![Complex64::new(0., 0.); len];
        for c in 0..h.cols() {
            e.check_cancel()?;
            for r in 0..h.rows() {
                let rr = (r as isize - (h.rows() / 2) as isize).rem_euclid(ny as isize) as usize;
                let cc = (c as isize - (h.cols() / 2) as isize).rem_euclid(nx as isize) as usize;
                padded[cc * ny + rr] += at(&h, (h.cols() - 1 - c) * h.rows() + h.rows() - 1 - r);
            }
        }
        let transformed = fft2(
            e,
            Array::Complex(ComplexMatrix::from_column_vec(ny, nx, padded, &e.cancel)?),
            false,
        )?;
        let mut data = vec![Complex64::new(0., 0.); len];
        for c in 0..nx {
            e.check_cancel()?;
            for r in 0..ny {
                data[c * ny + r] = at(
                    &transformed,
                    ((c + nx.div_ceil(2)) % nx) * ny + (r + ny.div_ceil(2)) % ny,
                );
            }
        }
        (grid(nx), grid(ny), data)
    };
    for f in &mut x {
        *f /= 2. * dx;
    }
    for f in &mut y {
        *f /= 2. * dy;
    }
    let h = value(e, ny, nx, data, false)?;
    let fx = Value::Matrix(Matrix::from_column_vec(1, nx, x)?);
    let fy = Value::Matrix(Matrix::from_column_vec(1, ny, y)?);
    if count == 0 {
        let magnitude = match h {
            Value::Matrix(m) => m.map(f64::abs),
            Value::Complex(m) => m.magnitude(&e.cancel)?,
            _ => unreachable!(),
        };
        super::super::graphics_handles::surface_call(
            e,
            "mesh",
            &[fx, fy, Value::Matrix(magnitude)],
            0,
            out,
        )?;
        return Ok(Vec::new());
    }
    let mut values = vec![h, fx, fy];
    values.truncate(count);
    Ok(values)
}

fn inverse_design(e: &Engine, name: &str, hd: &Array) -> Result<Vec<Complex64>> {
    let (rows, cols) = (hd.rows(), hd.cols());
    let len = shape(e, name, rows, cols)?;
    let mut data = vec![Complex64::new(0., 0.); len];
    for c in 0..cols {
        e.check_cancel()?;
        for r in 0..rows {
            data[c * rows + r] = at(hd, ((c + cols / 2) % cols) * rows + (r + rows / 2) % rows);
        }
    }
    let inverse = fft2(
        e,
        Array::Complex(ComplexMatrix::from_column_vec(rows, cols, data, &e.cancel)?),
        true,
    )?;
    let mut result = vec![Complex64::new(0., 0.); len];
    // fftshift to a centred convolution kernel, then rotate 180 degrees to
    // return the documented correlation kernel (including the even-size origin).
    for c in 0..cols {
        e.check_cancel()?;
        for r in 0..rows {
            result[c * rows + r] = at(
                &inverse,
                ((cols - 1 - c + cols.div_ceil(2)) % cols) * rows
                    + (rows - 1 - r + rows.div_ceil(2)) % rows,
            );
        }
    }
    Ok(result)
}

fn check_grid(name: &str, x: &[f64], y: &[f64], hd: &Array) -> Result<()> {
    if x.len() != hd.cols() || y.len() != hd.rows() {
        return Err(format!(
            "{name}: lengths of f1 and f2 must match Hd columns and rows"
        ));
    }
    Ok(())
}

// A Cartesian Fourier design is separable: two small SVD solves give the
// minimum-norm solution without constructing the full Kronecker design matrix.
fn least_squares(
    e: &Engine,
    name: &str,
    x: &[f64],
    y: &[f64],
    hd: &Array,
    rows: usize,
    cols: usize,
) -> Result<Vec<Complex64>> {
    shape(e, name, rows, cols)?;
    check_grid(name, x, y, hd)?;
    let axis_work = |samples: usize, taps: usize| {
        samples
            .saturating_mul(taps)
            .saturating_mul(samples.min(taps))
    };
    let units = (x.len().saturating_mul(cols)
        + y.len().saturating_mul(rows)
        + hd.rows().saturating_mul(hd.cols())
        + rows.saturating_mul(hd.cols())
        + rows.saturating_mul(cols))
    .saturating_mul(16);
    workspace(
        e,
        name,
        units,
        axis_work(x.len(), cols)
            .saturating_add(axis_work(y.len(), rows))
            .saturating_add(rows.saturating_mul(cols).saturating_mul(hd.cols()))
            .saturating_add(rows.saturating_mul(hd.rows()).saturating_mul(hd.cols())),
    )?;
    let basis = |f: &[f64], taps: usize| {
        DMatrix::from_fn(f.len(), taps, |i, j| {
            Complex64::from_polar(1., PI * f[i] * (j as f64 - ((taps - 1) / 2) as f64))
        })
    };
    let solve = |a: DMatrix<Complex64>, b: &DMatrix<Complex64>| -> Result<DMatrix<Complex64>> {
        e.check_cancel()?;
        let dim = a.nrows().max(a.ncols());
        let svd = a
            .try_svd(true, true, f64::EPSILON, 1000)
            .ok_or_else(|| format!("{name}: least-squares SVD did not converge"))?;
        e.check_cancel()?;
        let tol = dim as f64 * f64::EPSILON * svd.singular_values[0];
        svd.solve(b, tol).map_err(|s| format!("{name}: {s}"))
    };
    let target = DMatrix::from_fn(hd.rows(), hd.cols(), |r, c| at(hd, c * hd.rows() + r));
    let vertical = solve(basis(y, rows), &target)?;
    let horizontal = solve(basis(x, cols), &vertical.transpose())?;
    e.check_cancel()?;
    Ok(horizontal.transpose().as_slice().to_vec())
}

pub(super) fn fsamp2(e: &Engine, args: &[Value]) -> Result<Value> {
    let name = "fsamp2";
    let (hd, rows, cols, data, as_single) = match args.len() {
        1 => {
            let hd = numeric(e, name, &args[0])?;
            let data = inverse_design(e, name, &hd)?;
            let (r, c) = (hd.rows(), hd.cols());
            (hd, r, c, data, single(&args[0]))
        }
        4 => {
            let hd = numeric(e, name, &args[2])?;
            let x = frequencies(e, name, &args[0])?;
            let y = frequencies(e, name, &args[1])?;
            let (r, c) = dimensions(e, name, &args[3], false)?;
            let data = least_squares(e, name, &x, &y, &hd, r, c)?;
            (hd, r, c, data, single(&args[2]))
        }
        _ => return Err("fsamp2: expected Hd or f1, f2, Hd, [m n]".into()),
    };
    drop(hd);
    value(e, rows, cols, data, as_single)
}

/// Column-major `rows` x `cols` window passed to `window_design`.
struct WindowSpec<'a> {
    rows: usize,
    cols: usize,
    win: &'a [f64],
}

// Windowing uses the fsamp2 design at the window's size. Uniform, matching
// grids take the FFT path; arbitrary grids and other sizes use the separable
// least-squares Fourier fit before multiplication by the specified window.
fn window_design(
    e: &Engine,
    name: &str,
    hd: &Array,
    axes: Option<(&[f64], &[f64])>,
    window: WindowSpec<'_>,
    as_single: bool,
) -> Result<Value> {
    let WindowSpec { rows, cols, win } = window;
    shape(e, name, rows, cols)?;
    workspace(
        e,
        name,
        (hd.rows() * hd.cols())
            .saturating_add(rows * cols)
            .saturating_mul(16),
        0,
    )?;
    let mut data = if let Some((x, y)) = axes {
        least_squares(e, name, x, y, hd, rows, cols)?
    } else if rows == hd.rows() && cols == hd.cols() {
        inverse_design(e, name, hd)?
    } else {
        least_squares(e, name, &grid(hd.cols()), &grid(hd.rows()), hd, rows, cols)?
    };
    for (i, z) in data.iter_mut().enumerate() {
        if i % super::POLL == 0 {
            e.check_cancel()?;
        }
        *z *= win[i];
    }
    value(e, rows, cols, data, as_single)
}

pub(super) fn fwind1(e: &Engine, args: &[Value]) -> Result<Value> {
    let name = "fwind1";
    let (offset, two) = match args.len() {
        2 => (0, false),
        3 => (0, true),
        4 => (2, false),
        5 => (2, true),
        _ => {
            return Err(
                "fwind1: expected Hd, win or Hd, win1, win2, optionally preceded by f1, f2".into(),
            );
        }
    };
    let hd = numeric(e, name, &args[offset])?;
    let w1 = real_vector(e, name, &args[offset + 1], "window")?;
    let w2 = if two {
        Some(real_vector(e, name, &args[offset + 2], "window")?)
    } else {
        None
    };
    let cols = w1.len();
    let rows = w2.as_ref().map_or(cols, Vec::len);
    let len = shape(e, name, rows, cols)?;
    let mut win = vec![0.; len];
    if let Some(w2) = w2 {
        for c in 0..cols {
            e.check_cancel()?;
            for r in 0..rows {
                win[c * rows + r] = w1[c] * w2[r];
            }
        }
    } else {
        let center = (cols - 1) as f64 / 2.;
        for c in 0..cols {
            e.check_cancel()?;
            for r in 0..rows {
                let radius = (c as f64 - center).hypot(r as f64 - center);
                let t = center + radius;
                if t <= (cols - 1) as f64 {
                    let lo = t.floor() as usize;
                    let hi = (lo + 1).min(cols - 1);
                    let a = t - lo as f64;
                    win[c * rows + r] = w1[lo] * (1. - a) + w1[hi] * a;
                }
            }
        }
    }
    let axes = if offset == 2 {
        Some((
            frequencies(e, name, &args[0])?,
            frequencies(e, name, &args[1])?,
        ))
    } else {
        None
    };
    window_design(
        e,
        name,
        &hd,
        axes.as_ref().map(|(x, y)| (x.as_slice(), y.as_slice())),
        WindowSpec {
            rows,
            cols,
            win: &win,
        },
        single(&args[offset]),
    )
}

pub(super) fn fwind2(e: &Engine, args: &[Value]) -> Result<Value> {
    let name = "fwind2";
    let offset = match args.len() {
        2 => 0,
        4 => 2,
        _ => return Err("fwind2: expected Hd, win or f1, f2, Hd, win".into()),
    };
    let hd = numeric(e, name, &args[offset])?;
    let win = image(e, name, &args[offset + 1])?;
    if win.c != 1 || win.h == 0 || win.w == 0 || win.data.iter().any(|x| !x.is_finite()) {
        return Err("fwind2: window must be a nonempty finite 2-D matrix".into());
    }
    let axes = if offset == 2 {
        Some((
            frequencies(e, name, &args[0])?,
            frequencies(e, name, &args[1])?,
        ))
    } else {
        None
    };
    window_design(
        e,
        name,
        &hd,
        axes.as_ref().map(|(x, y)| (x.as_slice(), y.as_slice())),
        WindowSpec {
            rows: win.h,
            cols: win.w,
            win: &win.data,
        },
        false,
    )
}
