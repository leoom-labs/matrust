//! fspecial kernels and the imfilter, imgaussfilt and medfilt2 filters.
//! Correlation is a direct sum over the kernel on a padded copy of each plane;
//! large images split their output columns over the worker pool.
use super::{Img, Kind, POLL, cancelled, image, numbers, poll_column, text, to_value};
use crate::engine::{Engine, Value};
use crate::{Array, LogicalMatrix, Matrix, Result, TypedArray, typed_array::TypedData};
use rayon::prelude::*;
use std::cmp::Ordering;
use std::sync::atomic::AtomicBool;

/// Multiply-adds above which a correlation uses the worker pool. Measured
/// (2048x2048 double, 4-vCPU Xeon VM, 2026-11-03): the class conversion and
/// padding around the kernel dominate, so 4 workers were slower up to 9x9
/// kernels (125 vs 102 ms at 3x3) and faster only at 15x15 (187 vs 221 ms);
/// only that much work per image (about 2^28 multiply-adds) is split.
const PAR_WORK: usize = 1 << 28;
/// Comparisons above which medfilt2 uses the worker pool (selection per pixel
/// is costly: 3x3 on 1024x1024 took 27-31 ms on 1 worker, 11-13 ms on 4).
const PAR_MEDIAN: usize = 1 << 21;
/// Largest kernel side.
const MAX_SIDE: usize = 4096;
/// Elements allowed in the padded copy of one plane (the plane plus the border
/// the kernel reads): 32 Mi (256 MiB of doubles), so a 4096 x 4096 image and
/// a 16 MP photo plane both pad for their 3 x 3 filters. Fixed, not tied to
/// the (larger, native) dense element limit.
pub(in crate::engine) const PAD_LIMIT: usize = 32 * 1024 * 1024;

fn parallel(work: usize) -> bool {
    work >= PAR_WORK && crate::parallel::current_worker_count() > 1
}

/// Size of the padded plane copy for `(oh, ow)` outputs and a `(kh, kw)`
/// window (both sides at least 1), rejected before anything is allocated.
/// Only the output is bounded by `admit`; a long kernel on a small image
/// (imfilter(ones(4096), ones(1, 1e6)) would ask for 33 GB) is bounded here.
fn padded_size(
    name: &str,
    what: &str,
    (oh, ow): (usize, usize),
    (kh, kw): (usize, usize),
) -> Result<(usize, usize)> {
    match oh.checked_add(kh - 1).zip(ow.checked_add(kw - 1)) {
        Some((ph, pw)) if ph.checked_mul(pw).is_some_and(|n| n <= PAD_LIMIT) => Ok((ph, pw)),
        _ => Err(format!(
            "{name}: the {kh}-by-{kw} {what} is too large for a {oh}-by-{ow} result (its padded copy would exceed {PAD_LIMIT} elements)"
        )),
    }
}

// ------------------------------------------------------------------- fspecial

/// hsize argument: n or [rows cols], positive integers.
fn hsize(value: &Value) -> Result<(usize, usize)> {
    let v = numbers(value).ok_or("fspecial: the size must be a positive integer or [rows cols]")?;
    let ok = |x: f64| x.is_finite() && x >= 1. && x.fract() == 0. && x <= MAX_SIDE as f64;
    match v.as_slice() {
        [n] if ok(*n) => Ok((*n as usize, *n as usize)),
        [r, c] if ok(*r) && ok(*c) => Ok((*r as usize, *c as usize)),
        _ => Err("fspecial: the size must be a positive integer or [rows cols]".into()),
    }
}

fn scalar(value: &Value, what: &str) -> Result<f64> {
    numbers(value)
        .filter(|v| v.len() == 1 && v[0].is_finite())
        .map(|v| v[0])
        .ok_or_else(|| format!("fspecial: {what} must be a finite real scalar"))
}

/// Gaussian samples exp(-(x^2 + y^2) / (2 sigma^2)) on a centred rows x cols
/// grid (column-major), not normalised.
pub(in crate::engine) fn gaussian_grid(rows: usize, cols: usize, sr: f64, sc: f64) -> Vec<f64> {
    let mut g = Vec::with_capacity(rows * cols);
    for j in 0..cols {
        let x = j as f64 - (cols as f64 - 1.) / 2.;
        let u = x / sc;
        for i in 0..rows {
            let y = i as f64 - (rows as f64 - 1.) / 2.;
            let v = y / sr;
            g.push((-0.5 * (u * u + v * v)).exp());
        }
    }
    g
}

fn matrix(rows: usize, cols: usize, data: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(rows, cols, data)?))
}

pub(super) fn fspecial(engine: &Engine, args: &[Value]) -> Result<Value> {
    let kind = match args.first() {
        Some(v) => text(engine, v).ok_or("fspecial: the filter type must be text")?,
        None => return Err("fspecial: not enough input arguments (fspecial(type, ...))".into()),
    };
    let kind = kind.to_ascii_lowercase();
    let max = match kind.as_str() {
        "average" | "laplacian" | "unsharp" | "disk" => 2,
        "gaussian" | "log" | "motion" => 3,
        "prewitt" | "sobel" => 1,
        _ => return Err(format!("fspecial: unknown filter type '{kind}'")),
    };
    if args.len() > max {
        return Err(format!("fspecial: too many input arguments for '{kind}'"));
    }
    match kind.as_str() {
        "disk" => disk(engine, args),
        "motion" => motion(engine, args),
        "average" => {
            let (r, c) = args.get(1).map(hsize).transpose()?.unwrap_or((3, 3));
            let n = (r * c) as f64;
            matrix(r, c, vec![1. / n; r * c])
        }
        "gaussian" | "log" => {
            let default = if kind == "log" { (5, 5) } else { (3, 3) };
            let (r, c) = args.get(1).map(hsize).transpose()?.unwrap_or(default);
            let sigma = args
                .get(2)
                .map(|v| scalar(v, "sigma"))
                .transpose()?
                .unwrap_or(0.5);
            if sigma <= 0. {
                return Err("fspecial: sigma must be positive".into());
            }
            let g = gaussian_grid(r, c, sigma, sigma);
            let sum: f64 = g.iter().sum();
            if kind == "gaussian" {
                return matrix(r, c, g.iter().map(|v| v / sum).collect());
            }
            // (x^2 + y^2 - 2 sigma^2) hg / (sigma^4 sum hg), shifted to sum 0.
            let s2 = sigma * sigma;
            let mut h = Vec::with_capacity(r * c);
            for j in 0..c {
                let x = j as f64 - (c as f64 - 1.) / 2.;
                for i in 0..r {
                    let y = i as f64 - (r as f64 - 1.) / 2.;
                    h.push((x * x + y * y - 2. * s2) * g[j * r + i] / (s2 * s2 * sum));
                }
            }
            let mean = h.iter().sum::<f64>() / h.len() as f64;
            matrix(r, c, h.into_iter().map(|v| v - mean).collect())
        }
        "laplacian" | "unsharp" => {
            let alpha = args
                .get(1)
                .map(|v| scalar(v, "alpha"))
                .transpose()?
                .unwrap_or(0.2);
            if !(0. ..=1.).contains(&alpha) {
                return Err("fspecial: alpha must be in the range [0, 1]".into());
            }
            let a = alpha;
            let k = if kind == "laplacian" {
                let (d, e) = (a / 4., (1. - a) / 4.);
                [d, e, d, e, -1., e, d, e, d].map(|v| 4. / (a + 1.) * v)
            } else {
                [-a, a - 1., -a, a - 1., a + 5., a - 1., -a, a - 1., -a].map(|v| v / (a + 1.))
            };
            matrix(3, 3, k.to_vec())
        }
        "prewitt" => matrix(3, 3, vec![1., 0., -1., 1., 0., -1., 1., 0., -1.]),
        _ => matrix(3, 3, vec![1., 0., -1., 2., 0., -2., 1., 0., -1.]),
    }
}

// ------------------------------------------------------------------- imfilter

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Boundary {
    Constant(f64),
    Symmetric,
    Replicate,
    Circular,
}

/// Source index of padded position `s` (may be negative) on an axis of `n`;
/// None reads the constant.
pub(crate) fn source(s: i64, n: usize, boundary: Boundary) -> Option<usize> {
    let n = n as i64;
    if (0..n).contains(&s) {
        return Some(s as usize);
    }
    Some(match boundary {
        Boundary::Constant(_) => return None,
        Boundary::Replicate => s.clamp(0, n - 1) as usize,
        Boundary::Circular => s.rem_euclid(n) as usize,
        Boundary::Symmetric => {
            // Mirror including the edge pixel: ... 1 0 | 0 1 ... n-1 | n-1 n-2 ...
            let m = s.rem_euclid(2 * n);
            (if m >= n { 2 * n - 1 - m } else { m }) as usize
        }
    })
}

/// A constant integral kernel is separable. When the absolute sum bound
/// fits exactly, two sliding sums preserve every result of the direct loop.
/// Reuse the padded plane for the first pass, including the horizontal halo.
fn integer_box_correlation(
    engine: &Engine,
    padded: &mut [f64],
    kernel: &[f64],
    (kh, kw): (usize, usize),
    (oh, ow): (usize, usize),
) -> Result<Option<Vec<f64>>> {
    if kernel.len() < 81 || oh == 0 || ow == 0 {
        return Ok(None);
    }
    let weight = kernel[0];
    if weight == 0. || weight.fract() != 0. {
        return Ok(None);
    }
    for block in kernel.chunks(POLL) {
        cancelled(&engine.cancel)?;
        if block.iter().any(|&k| k != weight) {
            return Ok(None);
        }
    }
    let limit = (1u64 << 52) as f64 / kernel.len() as f64 / weight.abs();
    for block in padded.chunks(POLL) {
        cancelled(&engine.cancel)?;
        if block.iter().any(|x| x.fract() != 0. || x.abs() > limit) {
            return Ok(None);
        }
    }
    let ph = oh + kh - 1;
    for (j, col) in padded.chunks_exact_mut(ph).enumerate() {
        poll_column(engine, j, ph)?;
        let mut sum = 0.;
        for block in col[..kh].chunks(POLL) {
            cancelled(&engine.cancel)?;
            sum += block.iter().sum::<f64>();
        }
        for i in 0..oh {
            super::poll(engine, i)?;
            let leaving = col[i];
            col[i] = sum;
            if i + 1 < oh {
                sum = sum - leaving + col[i + kh];
            }
        }
    }
    let mut out = vec![0.; oh * ow];
    for (j, col) in padded.chunks_exact(ph).take(kw).enumerate() {
        poll_column(engine, j, oh)?;
        for (dst, &x) in out[..oh].iter_mut().zip(col) {
            *dst += x;
        }
    }
    for j in 1..ow {
        poll_column(engine, j, oh)?;
        let (done, next) = out.split_at_mut(j * oh);
        let prev = &done[(j - 1) * oh..];
        let leave = (j - 1) * ph;
        let enter = (j - 1 + kw) * ph;
        for i in 0..oh {
            next[i] = prev[i] - padded[leave + i] + padded[enter + i];
        }
    }
    for block in out.chunks_mut(POLL) {
        cancelled(&engine.cancel)?;
        for x in block {
            // A direct sum starts at +0, including for negative weights.
            if *x != 0. {
                *x *= weight;
            }
        }
    }
    Ok(Some(out))
}

/// Correlation of one plane with a kh x kw kernel (column-major). `top` and
/// `left` are the padding before the first pixel, so output (i, j) is
/// sum k(a, b) A(i + a - top, j + b - left) over oh x ow outputs. The caller
/// has checked the padded size (`padded_size`). Cancellation is polled in the
/// padding and, in every worker, between blocks of taps.
#[allow(clippy::too_many_arguments)]
fn correlate(
    engine: &Engine,
    plane: &[f64],
    (h, w): (usize, usize),
    kernel: &[f64],
    (kh, kw): (usize, usize),
    (top, left): (usize, usize),
    (oh, ow): (usize, usize),
    boundary: Boundary,
) -> Result<Vec<f64>> {
    let fill = match boundary {
        Boundary::Constant(v) => v,
        _ => 0.,
    };
    // Padded copy covering every position the kernel reads.
    let (ph, pw) = (oh + kh - 1, ow + kw - 1);
    let rows: Vec<Option<usize>> = (0..ph)
        .map(|p| source(p as i64 - top as i64, h, boundary))
        .collect();
    let mut padded = Vec::with_capacity(ph * pw);
    for q in 0..pw {
        poll_column(engine, q, ph)?;
        match source(q as i64 - left as i64, w, boundary) {
            Some(c) => {
                let col = &plane[c * h..(c + 1) * h];
                padded.extend(rows.iter().map(|r| r.map_or(fill, |r| col[r])));
            }
            None => padded.extend(std::iter::repeat_n(fill, ph)),
        }
    }
    engine.check_cancel()?;
    if let Some(out) = integer_box_correlation(engine, &mut padded, kernel, (kh, kw), (oh, ow))? {
        return Ok(out);
    }
    let taps: Vec<(usize, usize, f64)> = (0..kw)
        .flat_map(|b| (0..kh).map(move |a| (a, b)))
        .map(|(a, b)| (a, b, kernel[b * kh + a]))
        .filter(|t| t.2 != 0.)
        .collect();
    let mut out = vec![0.; oh * ow];
    // Work is outputs x taps (up to ~1e14), so every worker polls the shared
    // flag between blocks of taps that each cover at least POLL multiply-adds.
    let cancel: &AtomicBool = &engine.cancel;
    let stride = (POLL / oh.max(1)).max(1);
    let column = |(j, dst): (usize, &mut [f64])| -> Result<()> {
        for block in taps.chunks(stride) {
            cancelled(cancel)?;
            for &(a, b, k) in block {
                let src = &padded[(j + b) * ph + a..(j + b) * ph + a + oh];
                for (d, s) in dst.iter_mut().zip(src) {
                    *d += k * s;
                }
            }
        }
        Ok(())
    };
    if oh > 0 {
        if parallel(oh * ow * taps.len()) {
            out.par_chunks_mut(oh).enumerate().try_for_each(column)?;
        } else {
            out.chunks_mut(oh).enumerate().try_for_each(column)?;
        }
    }
    Ok(out)
}

/// Kernel centre: floor((size + 1) / 2), 0-based.
fn centre(n: usize) -> usize {
    n.div_ceil(2).max(1) - 1
}

/// Filters every plane of `img` with `kernel`; `full` gives the full output.
pub(in crate::engine) fn filter_image(
    engine: &Engine,
    name: &str,
    img: &Img,
    kernel: &[f64],
    (kh, kw): (usize, usize),
    boundary: Boundary,
    full: bool,
) -> Result<Img> {
    let (h, w) = (img.h, img.w);
    let (top, left, oh, ow) = if full {
        (kh - 1, kw - 1, h + kh - 1, w + kw - 1)
    } else {
        (centre(kh), centre(kw), h, w)
    };
    super::admit(name, oh, ow, img.c)?;
    padded_size(name, "filter", (oh, ow), (kh, kw))?;
    let mut data = Vec::with_capacity(oh * ow * img.c);
    for k in 0..img.c {
        let plane = img.plane(k);
        if h == 0 || w == 0 {
            data.extend(std::iter::repeat_n(0., oh * ow));
            continue;
        }
        data.extend(correlate(
            engine,
            plane,
            (h, w),
            kernel,
            (kh, kw),
            (top, left),
            (oh, ow),
            boundary,
        )?);
    }
    Ok(Img {
        h: oh,
        w: ow,
        c: img.c,
        kind: img.kind,
        data,
    })
}

fn boundary_name(text: &str) -> Option<Boundary> {
    Some(match text.to_ascii_lowercase().as_str() {
        "symmetric" => Boundary::Symmetric,
        "replicate" => Boundary::Replicate,
        "circular" => Boundary::Circular,
        _ => return None,
    })
}

/// Results back in the input class; logical results are true where nonzero.
fn finish(engine: &Engine, img: Img) -> Result<Value> {
    to_value(engine, img)
}

pub(super) fn imfilter(engine: &Engine, args: &[Value]) -> Result<Value> {
    if args.len() < 2 {
        return Err("imfilter: not enough input arguments (imfilter(A, h, ...))".into());
    }
    let img = image(engine, "imfilter", &args[0])?;
    let h = image(engine, "imfilter", &args[1])?;
    if h.c != 1 {
        return Err("imfilter: the filter h must be a 2-D array".into());
    }
    let mut boundary = Boundary::Constant(0.);
    let mut full = false;
    let mut convolve = false;
    for arg in &args[2..] {
        if let Some(t) = text(engine, arg) {
            if let Some(b) = boundary_name(&t) {
                boundary = b;
                continue;
            }
            match t.to_ascii_lowercase().as_str() {
                "same" => full = false,
                "full" => full = true,
                "corr" => convolve = false,
                "conv" => convolve = true,
                _ => return Err(format!("imfilter: unknown option '{t}'")),
            }
        } else {
            let v = numbers(arg)
                .filter(|v| v.len() == 1)
                .ok_or("imfilter: a boundary value must be a numeric scalar")?;
            boundary = Boundary::Constant(v[0]);
        }
    }
    let (kh, kw) = (h.h, h.w);
    if kh == 0 || kw == 0 {
        // An empty filter gives zeros of the input size.
        let n = img.data.len();
        return finish(
            engine,
            Img {
                data: vec![0.; n],
                ..img
            },
        );
    }
    let mut kernel = h.data.clone();
    if convolve {
        // Convolution is correlation with the kernel turned by 180 degrees.
        kernel.reverse();
    }
    let out = filter_image(engine, "imfilter", &img, &kernel, (kh, kw), boundary, full)?;
    finish(engine, out)
}

// ---------------------------------------------------------------- imgaussfilt

fn gauss_size_error() -> String {
    format!("imgaussfilt: FilterSize must be odd positive integers up to {MAX_SIDE}")
}

pub(super) fn imgaussfilt(engine: &Engine, args: &[Value]) -> Result<Value> {
    if args.is_empty() {
        return Err("imgaussfilt: not enough input arguments (imgaussfilt(A, sigma))".into());
    }
    let img = image(engine, "imgaussfilt", &args[0])?;
    let mut rest = &args[1..];
    let mut sigma = (0.5, 0.5);
    if let Some(first) = rest.first()
        && text(engine, first).is_none()
    {
        let v = numbers(first).ok_or("imgaussfilt: sigma must be numeric")?;
        sigma = match v.as_slice() {
            [s] => (*s, *s),
            [r, c] => (*r, *c),
            _ => {
                return Err(
                    "imgaussfilt: sigma must be a positive scalar or a two-element vector".into(),
                );
            }
        };
        if !(sigma.0 > 0. && sigma.1 > 0. && sigma.0.is_finite() && sigma.1.is_finite()) {
            return Err("imgaussfilt: sigma must be positive".into());
        }
        rest = &rest[1..];
    }
    let side = |s: f64| 2. * (2. * s).ceil() + 1.;
    let mut size = (side(sigma.0), side(sigma.1));
    let mut boundary = Boundary::Replicate;
    while let Some(first) = rest.first() {
        let key = text(engine, first).ok_or("imgaussfilt: options must be name-value pairs")?;
        let value = rest
            .get(1)
            .ok_or_else(|| format!("imgaussfilt: the option '{key}' needs a value"))?;
        match key.to_ascii_lowercase().as_str() {
            "filtersize" => {
                let v = numbers(value).ok_or("imgaussfilt: FilterSize must be numeric")?;
                size = match v.as_slice() {
                    [n] => (*n, *n),
                    [r, c] => (*r, *c),
                    _ => {
                        return Err(
                            "imgaussfilt: FilterSize must be a scalar or a two-element vector"
                                .into(),
                        );
                    }
                };
                let odd =
                    |n: f64| n.is_finite() && n >= 1. && n.fract() == 0. && (n as i64) % 2 == 1;
                if !odd(size.0) || !odd(size.1) || size.0.max(size.1) > MAX_SIDE as f64 {
                    return Err(gauss_size_error());
                }
            }
            "padding" => {
                boundary = match text(engine, value) {
                    Some(t) => boundary_name(&t)
                        .ok_or_else(|| format!("imgaussfilt: unknown padding '{t}'"))?,
                    None => Boundary::Constant(
                        numbers(value)
                            .filter(|v| v.len() == 1)
                            .ok_or("imgaussfilt: Padding must be a name or a numeric scalar")?[0],
                    ),
                };
            }
            "filterdomain" => {
                let t = text(engine, value).unwrap_or_default().to_ascii_lowercase();
                if !matches!(t.as_str(), "auto" | "spatial" | "frequency") {
                    return Err(
                        "imgaussfilt: FilterDomain must be 'auto', 'spatial' or 'frequency'".into(),
                    );
                }
            }
            _ => return Err(format!("imgaussfilt: unknown option '{key}'")),
        }
        rest = &rest[2..];
    }
    // The default 2*ceil(2*sigma)+1 meets the same bound as an explicit size.
    if size.0.max(size.1) > MAX_SIDE as f64 {
        return Err(format!(
            "{} (the default 2*ceil(2*sigma)+1 is larger)",
            gauss_size_error()
        ));
    }
    let (kh, kw) = (size.0 as usize, size.1 as usize);
    // The normalised 2-D Gaussian is the product of two normalised 1-D ones:
    // filter the columns, then the rows (same result for every padding).
    let normal = |n: usize, s: f64| {
        let g = gaussian_grid(n, 1, s, s);
        let sum: f64 = g.iter().sum();
        g.into_iter().map(|v| v / sum).collect::<Vec<_>>()
    };
    let column = normal(kh, sigma.0);
    let row = normal(kw, sigma.1);
    let kind = img.kind;
    let mut work = Img {
        kind: Kind::Double,
        ..img
    };
    work = filter_image(
        engine,
        "imgaussfilt",
        &work,
        &column,
        (kh, 1),
        boundary,
        false,
    )?;
    work = filter_image(engine, "imgaussfilt", &work, &row, (1, kw), boundary, false)?;
    work.kind = kind;
    finish(engine, work)
}

// ------------------------------------------------------------------ imboxfilt

/// Box sums by two sliding passes: O(pixels + side * image axes), with no
/// padded plane allocation and no kernel-area work per output pixel.
pub(super) fn imboxfilt(engine: &Engine, args: &[Value]) -> Result<Value> {
    let value = args
        .first()
        .ok_or("imboxfilt: not enough input arguments")?;
    let dims = value.dims().into_owned();
    let n = dims.iter().product::<usize>();
    if n.saturating_mul(4) > crate::engine::limits::memory_units(&engine.limits) {
        return Err(crate::engine::limits::memory_error(
            "imboxfilt: workspace",
            &engine.limits,
        ));
    }
    // Preserve every higher dimension; each plane is filtered independently.
    let planes = dims[2..].iter().product::<usize>();
    let flat = value.with_dims(&[dims[0], dims[1], planes])?;
    let mut img = image(engine, "imboxfilt", &flat)?;
    if !matches!(
        img.kind,
        Kind::Double
            | Kind::Typed(
                crate::NumericClass::Single
                    | crate::NumericClass::Int8
                    | crate::NumericClass::Int16
                    | crate::NumericClass::Int32
                    | crate::NumericClass::Uint8
                    | crate::NumericClass::Uint16
                    | crate::NumericClass::Uint32
            )
    ) {
        return Err("imboxfilt: unsupported image class; expected a numeric image".into());
    }
    let mut rest = &args[1..];
    let mut size = (3usize, 3usize);
    if let Some(first) = rest.first()
        && text(engine, first).is_none()
    {
        let v =
            numbers(first).ok_or("imboxfilt: filterSize must be an odd scalar or [rows cols]")?;
        let valid = |v: f64| {
            v.is_finite()
                && v >= 1.
                && v <= MAX_SIDE as f64
                && v.fract() == 0.
                && (v as usize) % 2 == 1
        };
        size = match v.as_slice() {
            [v] if valid(*v) => (*v as usize, *v as usize),
            [r, c] if valid(*r) && valid(*c) => (*r as usize, *c as usize),
            _ => return Err("imboxfilt: filterSize must be odd positive integers up to 4095 (scalar or [rows cols])".into()),
        };
        rest = &rest[1..];
    }
    if !rest.len().is_multiple_of(2) {
        return Err("imboxfilt: options must be name-value pairs".into());
    }
    let mut boundary = Boundary::Replicate;
    let mut factor = 1. / (size.0 * size.1) as f64;
    for pair in rest.as_chunks::<2>().0 {
        let key = text(engine, &pair[0]).ok_or("imboxfilt: option name must be text")?;
        match key.to_ascii_lowercase().as_str() {
            "padding" => {
                boundary = match text(engine, &pair[1]) {
                    Some(t) => boundary_name(&t)
                        .ok_or_else(|| format!("imboxfilt: unknown padding '{t}'"))?,
                    None => Boundary::Constant(
                        numbers(&pair[1])
                            .filter(|v| v.len() == 1 && v[0].is_finite())
                            .ok_or(
                                "imboxfilt: Padding must be a name or a finite numeric scalar",
                            )?[0],
                    ),
                };
            }
            "normalizationfactor" => {
                factor = numbers(&pair[1])
                    .filter(|v| v.len() == 1 && v[0].is_finite())
                    .ok_or("imboxfilt: NormalizationFactor must be a finite numeric scalar")?[0];
            }
            _ => return Err(format!("imboxfilt: unknown option '{key}'")),
        }
    }
    let (h, w) = (img.h, img.w);
    if h == 0 || w == 0 || img.c == 0 {
        return to_value(engine, img)?.with_dims(&dims);
    }
    let (kh, kw) = size;
    let (rh, rw) = ((kh / 2) as i64, (kw / 2) as i64);
    let constant = match boundary {
        Boundary::Constant(v) => v,
        _ => 0.,
    };
    let mut tmp = vec![0.; h * w];
    let mut data = vec![0.; n];
    for k in 0..img.c {
        let a = img.plane(k);
        for j in 0..w {
            super::poll_column(engine, j, h + kh)?;
            let at = |r| source(r, h, boundary).map_or(constant, |i| a[j * h + i]);
            sliding_sum(engine, h, rh, at, |i, s| tmp[j * h + i] = s)?;
        }
        for i in 0..h {
            super::poll_column(engine, i, w + kw)?;
            let at = |c| source(c, w, boundary).map_or(constant * kh as f64, |j| tmp[j * h + i]);
            sliding_sum(engine, w, rw, at, |j, s| {
                data[k * h * w + j * h + i] = s * factor;
            })?;
        }
    }
    img.data = data;
    to_value(engine, img)?.with_dims(&dims)
}

/// 1-D sliding box sum of width `2 * radius + 1` over `0..len`.
/// Tracks non-finite values separately so a NaN or Inf does not poison later windows.
fn sliding_sum(
    engine: &Engine,
    len: usize,
    radius: i64,
    at: impl Fn(i64) -> f64,
    mut write: impl FnMut(usize, f64),
) -> Result<()> {
    let mut sum = 0.0_f64;
    let mut nonfinite = 0usize;
    for t in -radius..=radius {
        let v = at(t);
        if v.is_finite() {
            sum += v;
        } else {
            nonfinite += 1;
        }
    }
    for i in 0..len {
        super::poll(engine, i)?;
        let val = if nonfinite == 0 && sum.is_finite() {
            sum
        } else {
            let mut exact = 0.0_f64;
            for (step, t) in ((i as i64 - radius)..=(i as i64 + radius)).enumerate() {
                super::poll(engine, step)?;
                exact += at(t);
            }
            if nonfinite == 0 {
                sum = exact;
            }
            exact
        };
        write(i, val);
        if i + 1 < len {
            let enter = at(i as i64 + radius + 1);
            let leave = at(i as i64 - radius);
            if enter.is_finite() {
                sum += enter;
            } else {
                nonfinite += 1;
            }
            if leave.is_finite() {
                sum -= leave;
            } else {
                nonfinite -= 1;
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------- medfilt2

/// Median order: every NaN after every number, whatever its sign bit.
/// `f64::total_cmp` orders by the sign bit, which puts a negative NaN (the
/// kind 0/0 produces on x86) before every number and abs(NaN) after them.
pub(super) fn nan_last(a: &f64, b: &f64) -> Ordering {
    match (a.is_nan(), b.is_nan()) {
        (false, false) => a.total_cmp(b),
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
    }
}

/// One histogram per output column. The second level limits a rank query to
/// 16 coarse buckets and at most 16 byte values. A 4096² window fits in u32.
struct ByteHistogram {
    groups: [u32; 16],
    values: [u32; 256],
}

impl ByteHistogram {
    fn add(&mut self, x: usize) {
        self.groups[x / 16] += 1;
        self.values[x] += 1;
    }

    fn remove(&mut self, x: usize) {
        self.groups[x / 16] -= 1;
        self.values[x] -= 1;
    }

    fn select(&self, mut rank: u32) -> usize {
        for (g, &count) in self.groups.iter().enumerate() {
            if rank < count {
                for v in g * 16..g * 16 + 16 {
                    if rank < self.values[v] {
                        return v;
                    }
                    rank -= self.values[v];
                }
            }
            rank -= count;
        }
        unreachable!("rank lies in the window")
    }
}

/// Zero-based rank in a full rectangular window of unsigned byte samples.
/// The caller supplies the padded plane and validates the output and rank.
/// For even medians, average adjacent ranks with integer truncation.
pub(super) fn byte_rank_filter(
    engine: &Engine,
    padded: &[f64],
    (h, w): (usize, usize),
    (m, n): (usize, usize),
    rank: usize,
    average_next: bool,
) -> Result<Vec<f64>> {
    debug_assert!(rank + usize::from(average_next) < m * n);
    let ph = h + m - 1;
    debug_assert_eq!(padded.len(), ph * (w + n - 1));
    let mut out = vec![0.; h * w];
    if out.is_empty() {
        return Ok(out);
    }
    let cancel: &AtomicBool = &engine.cancel;
    let rank = rank as u32;
    let stride = (POLL / (2 * n + 32)).max(1);
    let column = |(j, dst): (usize, &mut [f64])| -> Result<()> {
        let mut hist = ByteHistogram {
            groups: [0; 16],
            values: [0; 256],
        };
        for b in j..j + n {
            if (b - j).is_multiple_of((POLL / m).max(1)) {
                cancelled(cancel)?;
            }
            for block in padded[b * ph..b * ph + m].chunks(POLL) {
                if m > POLL {
                    cancelled(cancel)?;
                }
                for &x in block {
                    hist.add(x as usize);
                }
            }
        }
        for (i, d) in dst.iter_mut().enumerate() {
            if i.is_multiple_of(stride) {
                cancelled(cancel)?;
            }
            if i != 0 {
                for b in j..j + n {
                    if n > POLL && b.is_multiple_of(POLL) {
                        cancelled(cancel)?;
                    }
                    let start = b * ph + i - 1;
                    hist.remove(padded[start] as usize);
                    hist.add(padded[start + m] as usize);
                }
            }
            let lower = hist.select(rank);
            *d = if average_next {
                ((lower + hist.select(rank + 1)) / 2) as f64
            } else {
                lower as f64
            };
        }
        Ok(())
    };
    // Reuse the median pool threshold, charging only initial windows,
    // entering/leaving rows and rank lookups rather than a sort per pixel.
    let work = w.saturating_mul((m * n).saturating_add(h.saturating_mul(2 * n + 32)));
    if work >= PAR_MEDIAN && crate::parallel::current_worker_count() > 1 {
        out.par_chunks_mut(h).enumerate().try_for_each(column)?;
    } else {
        out.chunks_mut(h).enumerate().try_for_each(column)?;
    }
    Ok(out)
}

/// Pixels filtered together by the 3x3 byte median, a fixed length so that the
/// compiler can vectorise the min/max steps.
const BYTE_BLOCK: usize = 64;

/// Medians of BYTE_BLOCK vertically adjacent 3x3 windows. `starts` are the top
/// samples of the three window columns; `plane` holds at least
/// BYTE_BLOCK + 2 samples from each of them.
fn byte_median_3x3(plane: &[u8], starts: [usize; 3]) -> [u8; BYTE_BLOCK] {
    let row = |start: usize| -> &[u8; BYTE_BLOCK] {
        plane[start..start + BYTE_BLOCK].try_into().unwrap()
    };
    let [a, b, c] = starts.map(|s| [row(s), row(s + 1), row(s + 2)]);
    let middle = |x: u8, y: u8, z: u8| x.min(y).max(x.max(y).min(z));
    let mut out = [0; BYTE_BLOCK];
    for (k, d) in out.iter_mut().enumerate() {
        let sorted = |t: &[&[u8; BYTE_BLOCK]; 3]| {
            let (x, y, z) = (t[0][k], t[1][k], t[2][k]);
            (x.min(y).min(z), middle(x, y, z), x.max(y).max(z))
        };
        let (a, b, c) = (sorted(&a), sorted(&b), sorted(&c));
        // With each triple sorted, the median of nine is the middle of the
        // largest minimum, the middle median and the smallest maximum.
        *d = middle(
            a.0.max(b.0).max(c.0),
            middle(a.1, b.1, c.1),
            a.2.min(b.2).min(c.2),
        );
    }
    out
}

/// medfilt2 for 3x3 windows of byte samples (uint8 and logical images).
/// One symmetric border sample repeats the nearest edge. The only
/// other padding mode for byte images (including 'indexed') is zero.
fn byte_medfilt_3x3(
    engine: &Engine,
    data: &[u8],
    (h, w): (usize, usize),
    boundary: Boundary,
    kind: Kind,
) -> Result<Value> {
    let (ph, pw) = padded_size("medfilt2", "neighbourhood", (h, w), (3, 3))?;
    let symmetric = boundary == Boundary::Symmetric;
    // The spare tail lets the last block of every column read a full block.
    let mut padded = vec![0u8; ph * pw + BYTE_BLOCK];
    for q in 0..pw {
        poll_column(engine, q, ph)?;
        if let Some(c) = source(q as i64 - 1, w, boundary) {
            let col = &data[c * h..(c + 1) * h];
            let dst = &mut padded[q * ph..(q + 1) * ph];
            for (src, target) in col.chunks(POLL).zip(dst[1..=h].chunks_mut(POLL)) {
                if h > POLL {
                    engine.check_cancel()?;
                }
                target.copy_from_slice(src);
            }
            if symmetric {
                dst[0] = col[0];
                dst[h + 1] = col[h - 1];
            }
        }
    }
    let cancel: &AtomicBool = &engine.cancel;
    let column = |(j, dst): (usize, &mut [u8])| -> Result<()> {
        for (block, dst) in dst.chunks_mut(BYTE_BLOCK).enumerate() {
            cancelled(cancel)?;
            let start = j * ph + block * BYTE_BLOCK;
            let medians = byte_median_3x3(&padded, [start, start + ph, start + 2 * ph]);
            dst.copy_from_slice(&medians[..dst.len()]);
        }
        Ok(())
    };
    let mut out = vec![0u8; h * w];
    engine.check_cancel()?;
    // Keep this vectorised byte path serial. In full calls on an i7-12700KF
    // the 20-worker pool cost more than it saved even at 2048² pixels.
    out.chunks_mut(h).enumerate().try_for_each(column)?;
    engine.check_cancel()?;
    byte_median_output(h, w, out, kind)
}

fn byte_median_output(h: usize, w: usize, out: Vec<u8>, kind: Kind) -> Result<Value> {
    if kind == Kind::Logical {
        Ok(Value::Logical(LogicalMatrix::from_canonical_vec(
            h, w, out,
        )?))
    } else {
        Ok(Value::Container(Array::Typed(TypedArray::checked(
            h,
            w,
            TypedData::Uint8(out.into()),
        )?)))
    }
}

// Store byte counts and high-nibble counts together, so the compiler can
// vectorise adding or subtracting a whole row. Both window sides are at most
// 255 here, so even an all-equal window fits in a u16.
const BINS: usize = 256 + 16;
type RowCounts = [u16; BINS];

fn row_rank(counts: &RowCounts, mut rank: u16) -> u8 {
    for (group, &size) in counts[256..].iter().enumerate() {
        if rank < size {
            let start = group * 16;
            for (offset, &count) in counts[start..start + 16].iter().enumerate() {
                if rank < count {
                    return (start + offset) as u8;
                }
                rank -= count;
            }
        }
        rank -= size;
    }
    unreachable!("rank lies in the window")
}

const MEDIAN_TILE: usize = 256;

fn median_stripe_bytes(h: usize, m: usize) -> usize {
    (h.min(MEDIAN_TILE) + m - 1) * (size_of::<RowCounts>() + size_of::<Option<usize>>())
}

/// For wide windows, maintain a histogram of the n horizontal neighbours at
/// each row. Advancing one column replaces only one sample per row. A vertical
/// scan then adds and subtracts whole histograms instead of visiting n samples
/// on each edge per pixel. Tiling caps the scratch at 510 histograms per task.
fn wide_median_into<T: Send>(
    engine: &Engine,
    (data, out): (&[u8], &mut [T]),
    (h, w): (usize, usize),
    (m, n): (usize, usize),
    boundary: Boundary,
    scratch_budget: usize,
    decode: impl Fn(u8, Option<u8>) -> T + Sync,
) -> Result<()> {
    debug_assert_eq!(data.len(), h * w);
    debug_assert_eq!(out.len(), data.len());
    const TILE: usize = MEDIAN_TILE;
    let cancel: &AtomicBool = &engine.cancel;
    let rank = ((m * n - 1) / 2) as u16;
    let even = (m * n).is_multiple_of(2);
    let fill = match boundary {
        Boundary::Constant(code) => code as usize,
        _ => 0,
    };
    let column = |q: usize| {
        source(q as i64 - centre(n) as i64, w, boundary).map(|c| &data[c * h..(c + 1) * h])
    };
    let stripe = |(stripe, dst): (usize, &mut [T])| -> Result<()> {
        cancelled(cancel)?;
        let start = stripe * TILE;
        let mut rows = vec![[0u16; BINS]; h.min(TILE) + m - 1];
        for top in (0..h).step_by(TILE) {
            let height = TILE.min(h - top);
            let rows = &mut rows[..height + m - 1];
            let indices: Vec<_> = (0..rows.len())
                .map(|i| source((top + i) as i64 - centre(m) as i64, h, boundary))
                .collect();
            if top != 0 {
                rows.fill([0; BINS]);
            }
            for q in start..start + n {
                if q.is_multiple_of(64) {
                    cancelled(cancel)?;
                }
                let col = column(q);
                for (row, &r) in rows.iter_mut().zip(&indices) {
                    let x = col.zip(r).map_or(fill, |(col, r)| col[r] as usize);
                    row[x] += 1;
                    row[256 + x / 16] += 1;
                }
            }
            for (j, out) in dst.chunks_mut(h).enumerate() {
                cancelled(cancel)?;
                if j != 0 {
                    let old = column(start + j - 1);
                    let new = column(start + j - 1 + n);
                    for (row, &r) in rows.iter_mut().zip(&indices) {
                        let a = old.zip(r).map_or(fill, |(col, r)| col[r] as usize);
                        let b = new.zip(r).map_or(fill, |(col, r)| col[r] as usize);
                        row[a] -= 1;
                        row[256 + a / 16] -= 1;
                        row[b] += 1;
                        row[256 + b / 16] += 1;
                    }
                }
                let mut counts = [0u16; BINS];
                for row in &rows[..m] {
                    for k in 0..BINS {
                        counts[k] += row[k];
                    }
                }
                for (i, d) in out[top..top + height].iter_mut().enumerate() {
                    if i != 0 {
                        let old = &rows[i - 1];
                        let new = &rows[i - 1 + m];
                        for k in 0..BINS {
                            counts[k] = counts[k] - old[k] + new[k];
                        }
                    }
                    let lower = row_rank(&counts, rank);
                    *d = decode(lower, even.then(|| row_rank(&counts, rank + 1)));
                }
            }
        }
        Ok(())
    };
    let scratch = median_stripe_bytes(h, m);
    debug_assert!(scratch <= scratch_budget);
    let workers = crate::parallel::current_worker_count().min(w.div_ceil(TILE));
    // A 31x31 window on the i7-12700KF benefited from stripes at 512²
    // and larger. At 256x512 the serial median was faster.
    if h * w >= 512 * 512 && workers > 1 && workers * scratch <= scratch_budget {
        out.par_chunks_mut(h * TILE)
            .enumerate()
            .try_for_each(stripe)?;
    } else {
        out.chunks_mut(h * TILE).enumerate().try_for_each(stripe)?;
    }
    engine.check_cancel()
}

/// Encode finite levels in total_cmp order, keeping the signs of zero
/// distinct. Average even medians only after recovering both original values.
fn wide_double_median(
    engine: &Engine,
    img: &mut Img,
    size: (usize, usize),
    boundary: Boundary,
) -> Result<bool> {
    // Keep the ordinary selector available when the histogram would exceed
    // the budget. Account for the decoded image, level table and input codes.
    let len = img.data.len();
    let budget = crate::engine::limits::memory_bytes(&engine.limits)
        .saturating_sub((len + 256) * size_of::<f64>() + len);
    if budget < median_stripe_bytes(img.h, size.0) {
        return Ok(false);
    }
    // A double image converted directly from bytes needs no rank lookups.
    // Compare bits to exclude negative zero as well as fractional samples.
    let mut bytes = true;
    for block in img.data.chunks(POLL) {
        cancelled(&engine.cancel)?;
        if block
            .iter()
            .any(|&x| x.to_bits() != f64::from(x as u8).to_bits())
        {
            bytes = false;
            break;
        }
    }
    let mut levels = Vec::with_capacity(256);
    if bytes {
        levels.extend((0..=255).map(f64::from));
    } else {
        if let Boundary::Constant(x) = boundary {
            levels.push(x);
        }
        for block in img.data.chunks(POLL) {
            cancelled(&engine.cancel)?;
            for &x in block {
                if !x.is_finite() {
                    return Ok(false);
                }
                if let Err(index) = levels.binary_search_by(|v| v.total_cmp(&x)) {
                    if levels.len() == 256 {
                        return Ok(false);
                    }
                    levels.insert(index, x);
                }
            }
        }
    }
    let code = |x: &f64| {
        if bytes {
            return *x as u8;
        }
        levels
            .binary_search_by(|v| v.total_cmp(x))
            .expect("known level") as u8
    };
    let boundary = match boundary {
        Boundary::Constant(x) => Boundary::Constant(f64::from(code(&x))),
        other => other,
    };
    let mut input = Vec::with_capacity(len);
    for block in img.data.chunks(POLL) {
        cancelled(&engine.cancel)?;
        input.extend(block.iter().map(code));
    }
    // The input codes are complete. Reuse the decoded image as output.
    wide_median_into(
        engine,
        (&input, &mut img.data),
        (img.h, img.w),
        size,
        boundary,
        budget,
        |lower, upper| {
            let a = levels[lower as usize];
            upper.map_or(a, |b| a / 2. + levels[b as usize] / 2.)
        },
    )?;
    Ok(true)
}

/// A 256² padded tile fits in 16-bit positions. Rank positions, rather than
/// distinct values, so even a photograph with no repeated samples fits.
/// The four levels store counts for successive hexadecimal digits of a rank.
struct TileHistogram {
    counts: Vec<u16>,
}

impl TileHistogram {
    const LEVELS: [usize; 4] = [0, 16, 272, 4368];
    const BINS: usize = 4368 + 65536;

    fn change(&mut self, code: u16, add: bool) {
        for (level, shift) in Self::LEVELS.into_iter().zip([12, 8, 4, 0]) {
            let bin = &mut self.counts[level + (code as usize >> shift)];
            // At most 128² samples. Remove the outgoing row before adding
            // the incoming one so the counts never exceed the window size.
            if add {
                *bin += 1;
            } else {
                *bin -= 1;
            }
        }
    }

    fn select(&self, mut rank: u16) -> usize {
        let mut prefix = 0;
        for level in Self::LEVELS {
            prefix *= 16;
            while rank >= self.counts[level + prefix] {
                rank -= self.counts[level + prefix];
                prefix += 1;
            }
        }
        prefix
    }
}

fn tiled_double_median(
    engine: &Engine,
    img: &mut Img,
    (m, n): (usize, usize),
    boundary: Boundary,
) -> Result<bool> {
    if !(16..=128).contains(&m) || !(16..=128).contains(&n) {
        return Ok(false);
    }
    let (h, w) = (img.h, img.w);
    let (height, width) = (257 - m, 257 - n);
    let input = &img.data;
    let cancel = &engine.cancel;
    // Original and output planes, plus a bounded padded tile, two index
    // arrays and a histogram for each concurrently processed stripe.
    let budget = crate::engine::limits::memory_bytes(&engine.limits)
        .saturating_sub(input.len() * 2 * size_of::<f64>());
    let scratch =
        65536 * (size_of::<f64>() + 2 * size_of::<u16>()) + TileHistogram::BINS * size_of::<u16>();
    if budget < scratch {
        return Ok(false);
    }
    for block in input.chunks(POLL) {
        cancelled(cancel)?;
        if block.iter().any(|x| !x.is_finite()) {
            return Ok(false);
        }
    }
    let pad = if let Boundary::Constant(x) = boundary {
        x
    } else {
        0.
    };
    let stripe = |(stripe_index, dst): (usize, &mut [f64])| -> Result<()> {
        let left = stripe_index * width;
        let cols = dst.len() / h;
        let mut hist = TileHistogram {
            counts: vec![0; TileHistogram::BINS],
        };
        let mut data = Vec::with_capacity(65536);
        let mut order = Vec::with_capacity(65536);
        let mut codes = vec![0u16; 65536];
        for top in (0..h).step_by(height) {
            cancelled(cancel)?;
            let rows = height.min(h - top);
            let ph = rows + m - 1;
            data.clear();
            for col in left..left + cols + n - 1 {
                let c = source(col as i64 - centre(n) as i64, w, boundary);
                for row in top..top + ph {
                    let r = source(row as i64 - centre(m) as i64, h, boundary);
                    data.push(c.zip(r).map_or(pad, |(c, r)| input[c * h + r]));
                }
            }
            order.clear();
            order.extend((0..data.len()).map(|p| p as u16));
            order.sort_unstable_by(|&a, &b| data[a as usize].total_cmp(&data[b as usize]));
            for (rank, &p) in order.iter().enumerate() {
                codes[p as usize] = rank as u16;
            }
            let value = |rank: usize| data[order[rank] as usize];
            for (j, column) in dst.chunks_exact_mut(h).enumerate() {
                cancelled(cancel)?;
                hist.counts.fill(0);
                for col in j..j + n {
                    for &code in &codes[col * ph..col * ph + m] {
                        hist.change(code, true);
                    }
                }
                let mid = (m * n / 2) as u16;
                for (i, d) in column[top..top + rows].iter_mut().enumerate() {
                    if i > 0 {
                        for col in j..j + n {
                            let old = col * ph + i - 1;
                            hist.change(codes[old], false);
                            hist.change(codes[old + m], true);
                        }
                    }
                    let upper = value(hist.select(mid));
                    *d = if (m * n).is_multiple_of(2) {
                        value(hist.select(mid - 1)) / 2. + upper / 2.
                    } else {
                        upper
                    };
                }
            }
        }
        Ok(())
    };
    let mut out = vec![0.; input.len()];
    let workers = crate::parallel::current_worker_count().min(w.div_ceil(width));
    if h * w >= 512 * 512 && workers > 1 && workers <= budget / scratch {
        out.par_chunks_mut(h * width)
            .enumerate()
            .try_for_each(stripe)?;
    } else {
        out.chunks_mut(h * width).enumerate().try_for_each(stripe)?;
    }
    engine.check_cancel()?;
    img.data = out;
    Ok(true)
}

fn median_options(
    engine: &Engine,
    args: &[Value],
    kind: Kind,
) -> Result<((usize, usize), Boundary)> {
    let mut size = (3, 3);
    let mut boundary = Boundary::Constant(0.);
    for arg in &args[1..] {
        if let Some(t) = text(engine, arg) {
            boundary = match t.to_ascii_lowercase().as_str() {
                "zeros" => Boundary::Constant(0.),
                "symmetric" => Boundary::Symmetric,
                // 1 for double images, 0 otherwise.
                "indexed" => Boundary::Constant(if kind == Kind::Double { 1. } else { 0. }),
                _ => return Err(format!("medfilt2: unknown padding option '{t}'")),
            };
        } else {
            let v = numbers(arg).ok_or("medfilt2: the neighbourhood size must be [m n]")?;
            let ok = |x: f64| x.is_finite() && x >= 1. && x.fract() == 0. && x <= MAX_SIDE as f64;
            size = match v.as_slice() {
                [m, n] if ok(*m) && ok(*n) => (*m as usize, *n as usize),
                _ => {
                    return Err(
                        "medfilt2: the neighbourhood size must be [m n] positive integers".into(),
                    );
                }
            };
        }
    }
    Ok((size, boundary))
}

pub(super) fn medfilt2(engine: &Engine, args: &[Value]) -> Result<Value> {
    if args.is_empty() {
        return Err("medfilt2: not enough input arguments (medfilt2(A, [m n]))".into());
    }
    if args.len() > 3 {
        return Err("medfilt2: too many input arguments".into());
    }
    // Keep byte images in their native class for the specialised kernels.
    let byte_input: Option<(Kind, &[u8])> = match &args[0] {
        Value::Logical(l) | Value::Container(Array::Logical(l)) => Some((Kind::Logical, l.data())),
        Value::Container(Array::Typed(t)) => match t.data() {
            TypedData::Uint8(bytes) => Some((Kind::Typed(t.class()), bytes)),
            _ => None,
        },
        _ => None,
    };
    let (mut img, (size, boundary)) = if let Some((kind, data)) = byte_input {
        let (h, w, c) = super::image_shape(engine, "medfilt2", &args[0])?;
        if c != 1 {
            return Err("medfilt2: expected a 2-D image".into());
        }
        let options = median_options(engine, args, kind)?;
        if options.0 == (3, 3) && h != 0 && w != 0 {
            return byte_medfilt_3x3(engine, data, (h, w), options.1, kind);
        }
        if matches!(options.0, (1..=255, 24..=255)) && h >= 32 && w >= 32 {
            padded_size("medfilt2", "neighbourhood", (h, w), options.0)?;
            let budget = crate::engine::limits::memory_bytes(&engine.limits).saturating_sub(h * w);
            if budget < median_stripe_bytes(h, options.0.0) {
                return Err(crate::engine::limits::memory_error(
                    "medfilt2: workspace",
                    &engine.limits,
                ));
            }
            let mut out = vec![0; h * w];
            wide_median_into(
                engine,
                (data, &mut out),
                (h, w),
                options.0,
                options.1,
                budget,
                |lower, upper| upper.map_or(lower, |b| lower.midpoint(b)),
            )?;
            return byte_median_output(h, w, out, kind);
        }
        (image(engine, "medfilt2", &args[0])?, options)
    } else {
        let img = image(engine, "medfilt2", &args[0])?;
        if img.c != 1 {
            return Err("medfilt2: expected a 2-D image".into());
        }
        let options = median_options(engine, args, img.kind)?;
        (img, options)
    };
    let (h, w) = (img.h, img.w);
    let (m, n) = size;
    if h == 0 || w == 0 {
        return to_value(engine, img);
    }
    // Bounded before the padded copy is allocated (the window may be larger
    // than the image: medfilt2(zeros(1, 1e7), [4096 1]) would ask for 3e11).
    let (ph, pw) = padded_size("medfilt2", "neighbourhood", (h, w), (m, n))?;
    if img.kind == Kind::Double
        && h >= 32
        && w >= 32
        && matches!(size, (1..=255, 24..=255))
        && m * n >= 81
        && (wide_double_median(engine, &mut img, size, boundary)?
            || tiled_double_median(engine, &mut img, size, boundary)?)
    {
        return to_value(engine, img);
    }
    let (top, left) = (centre(m), centre(n));
    let fill = match boundary {
        Boundary::Constant(v) => v,
        _ => 0.,
    };
    let rows: Vec<Option<usize>> = (0..ph)
        .map(|p| source(p as i64 - top as i64, h, boundary))
        .collect();
    let bytes = matches!(
        img.kind,
        Kind::Logical | Kind::Typed(crate::NumericClass::Uint8)
    );
    let mut padded = Vec::with_capacity(ph * pw);
    for q in 0..pw {
        poll_column(engine, q, ph)?;
        match source(q as i64 - left as i64, w, boundary) {
            Some(c) => {
                let col = &img.data[c * h..(c + 1) * h];
                padded.extend(rows.iter().map(|r| r.map_or(fill, |r| col[r])));
            }
            None => padded.extend(std::iter::repeat_n(fill, ph)),
        }
    }
    let count = m * n;
    if count >= 81 && bytes {
        img.data = byte_rank_filter(
            engine,
            &padded,
            (h, w),
            size,
            (count - 1) / 2,
            count.is_multiple_of(2),
        )?;
        return to_value(engine, img);
    }
    let integer = matches!(img.kind, Kind::Typed(c) if c.is_integer()) || img.kind == Kind::Logical;
    // A pixel costs about `count` operations (up to ~1e7 for a 4096 x 4096
    // window): every worker polls the shared flag between blocks of pixels
    // that each cover at least POLL of them.
    let cancel: &AtomicBool = &engine.cancel;
    let stride = (POLL / count).max(1);
    let column = |(j, dst): (usize, &mut [f64])| -> Result<()> {
        let mut window = Vec::with_capacity(count);
        for (i, d) in dst.iter_mut().enumerate() {
            if i.is_multiple_of(stride) {
                cancelled(cancel)?;
            }
            window.clear();
            for b in 0..n {
                let start = (j + b) * ph + i;
                window.extend_from_slice(&padded[start..start + m]);
            }
            let half = count / 2;
            let (_, upper, _) = window.select_nth_unstable_by(half, nan_last);
            let upper = *upper;
            *d = if count % 2 == 1 {
                upper
            } else {
                // Even counts: the mean of the two middle values; integer
                // classes discard the fraction (reference page, Tips).
                let lower = window[..half]
                    .iter()
                    .copied()
                    .fold(f64::NEG_INFINITY, f64::max);
                let mean = lower / 2. + upper / 2.;
                if integer { mean.trunc() } else { mean }
            };
        }
        Ok(())
    };
    let mut out = vec![0.; h * w];
    engine.check_cancel()?;
    if h * w * count * 4 >= PAR_MEDIAN && crate::parallel::current_worker_count() > 1 {
        out.par_chunks_mut(h).enumerate().try_for_each(column)?;
    } else {
        out.chunks_mut(h).enumerate().try_for_each(column)?;
    }
    img.data = out;
    to_value(engine, img)
}

// --------------------------------------------------------- disk and motion

/// Integral of sqrt(r^2-x^2). The disk coefficient is the exact area of
/// intersection with its unit pixel square (Octave image fspecial docs).
fn disk_primitive(r: f64, x: f64) -> f64 {
    let x = x.clamp(0., r);
    0.5 * (x * (r * r - x * x).max(0.).sqrt() + r * r * (x / r).asin())
}

fn disk(engine: &Engine, args: &[Value]) -> Result<Value> {
    let r = args
        .get(1)
        .map(|v| scalar(v, "radius"))
        .transpose()?
        .unwrap_or(5.);
    if r <= 0. || r > (MAX_SIDE as f64 - 1.) / 2. {
        return Err(format!(
            "fspecial: radius must be positive and at most {}",
            (MAX_SIDE - 1) / 2
        ));
    }
    if r <= 0.5 {
        return matrix(1, 1, vec![1.]);
    }
    // Half-pixel support: omit only squares with zero intersection area.
    let extent = (r - 0.5).ceil() as usize;
    let side = 2 * extent + 1;
    super::admit("fspecial", side, side, 1)?;
    if side * side > crate::engine::limits::memory_units(&engine.limits) {
        return Err(crate::engine::limits::memory_error(
            "fspecial: disk output",
            &engine.limits,
        ));
    }
    let mut out = Vec::with_capacity(side * side);
    for j in 0..side {
        poll_column(engine, j, side)?;
        let x = j.abs_diff(extent) as f64;
        for i in 0..side {
            let y = i.abs_diff(extent) as f64;
            let (x0, x1) = ((x - 0.5).max(0.), (x + 0.5).min(r));
            let (y0, y1) = ((y - 0.5).max(0.), (y + 0.5).min(r));
            let full = (r * r - y1 * y1).max(0.).sqrt().clamp(x0, x1);
            let end = (r * r - y0 * y0).max(0.).sqrt().clamp(full, x1);
            let area = (full - x0) * (y1 - y0) + disk_primitive(r, end)
                - disk_primitive(r, full)
                - y0 * (end - full);
            let symmetry = if x == 0. { 2. } else { 1. } * if y == 0. { 2. } else { 1. };
            out.push((area * symmetry).max(0.));
        }
    }
    let sum: f64 = out.iter().sum();
    for v in &mut out {
        *v /= sum;
    }
    matrix(side, side, out)
}

/// Public fspecial algorithm: linear tent weight of distance to a centred
/// segment, then unit-sum normalisation. Coordinates use y up (CCW theta).
fn motion(engine: &Engine, args: &[Value]) -> Result<Value> {
    let len = args
        .get(1)
        .map(|v| scalar(v, "len"))
        .transpose()?
        .unwrap_or(9.);
    let theta = args
        .get(2)
        .map(|v| scalar(v, "theta"))
        .transpose()?
        .unwrap_or(0.);
    if len < 1. || len > MAX_SIDE as f64 {
        return Err(format!("fspecial: len must be between 1 and {MAX_SIDE}"));
    }
    let angle = theta.rem_euclid(180.).to_radians();
    let snap = |x: f64| if x.abs() < 1e-14 { 0. } else { x };
    let (s, c) = (snap(angle.sin()), snap(angle.cos()));
    let half = (len - 1.) / 2.;
    let ex = (half * c.abs()).ceil() as usize;
    let ey = (half * s.abs()).ceil() as usize;
    let (h, w) = (2 * ey + 1, 2 * ex + 1);
    super::admit("fspecial", h, w, 1)?;
    if h * w > crate::engine::limits::memory_units(&engine.limits) {
        return Err(crate::engine::limits::memory_error(
            "fspecial: motion output",
            &engine.limits,
        ));
    }
    let mut out = Vec::with_capacity(h * w);
    for j in 0..w {
        poll_column(engine, j, h)?;
        let x = j as f64 - ex as f64;
        for i in 0..h {
            let y = ey as f64 - i as f64;
            let t = (x * c + y * s).clamp(-half, half);
            out.push((1. - (x - t * c).hypot(y - t * s)).max(0.));
        }
    }
    let total: f64 = out.iter().sum();
    for v in &mut out {
        *v /= total;
    }
    matrix(h, w, out)
}

// --------------------------------------------------------------- entropyfilt

/// Local Shannon entropy, with an explicit 256-bin uint8 quantisation (two
/// bins for logical). Rank entropy's clipped border is deliberately not used.
pub(super) fn entropyfilt(engine: &Engine, args: &[Value]) -> Result<Value> {
    use crate::{Array, NumericClass};
    super::arity("entropyfilt", args, 1, 2)?;
    let dims = args[0].dims().into_owned();
    let count = dims
        .iter()
        .try_fold(1usize, |a, &b| a.checked_mul(b))
        .ok_or("entropyfilt: image size overflows")?;
    let kind = match &args[0] {
        Value::Matrix(_) | Value::Container(Array::Numeric(_)) => Kind::Double,
        Value::Logical(_) | Value::Container(Array::Logical(_)) => Kind::Logical,
        Value::Container(Array::Typed(t)) => Kind::Typed(t.class()),
        _ => return Err("entropyfilt: expected a real numeric or logical image".into()),
    };
    // The current public I data-type list: signed integers and single are not
    // listed (the nhood type list is wider). Do not silently cast those images.
    if !matches!(
        kind,
        Kind::Double
            | Kind::Logical
            | Kind::Typed(NumericClass::Uint8 | NumericClass::Uint16 | NumericClass::Uint32)
    ) {
        return Err("entropyfilt: I must be double, uint8, uint16, uint32 or logical".into());
    }
    let (kh, kw) = if let Some(v) = args.get(1) {
        let d = v.dims();
        if d.len() != 2 {
            return Err("entropyfilt: nhood must be a 2-D array".into());
        }
        (d[0], d[1])
    } else {
        (9, 9)
    };
    if kh == 0 || kw == 0 || kh % 2 == 0 || kw % 2 == 0 || kh.max(kw) > MAX_SIDE {
        return Err(format!(
            "entropyfilt: nhood must have odd positive dimensions up to {MAX_SIDE}"
        ));
    }
    let budget = crate::engine::limits::memory_bytes(&engine.limits);
    if count
        .saturating_mul(17)
        .saturating_add(kh.saturating_mul(kw).saturating_mul(24))
        > budget
    {
        return Err(crate::engine::limits::memory_error(
            "entropyfilt: workspace",
            &engine.limits,
        ));
    }
    let nhood = args
        .get(1)
        .map(|v| numbers(v).ok_or("entropyfilt: nhood must contain only 0 and 1"))
        .transpose()?
        .unwrap_or_else(|| vec![1.; 81]);
    if nhood.iter().any(|&x| x != 0. && x != 1.) {
        return Err("entropyfilt: nhood must contain only 0 and 1".into());
    }
    let taps: Vec<(i64, i64)> = nhood
        .iter()
        .enumerate()
        .filter(|&(_, &x)| x == 1.)
        .map(|(i, _)| {
            (
                (i % kh) as i64 - (kh / 2) as i64,
                (i / kh) as i64 - (kw / 2) as i64,
            )
        })
        .collect();
    if taps.is_empty() {
        return Err("entropyfilt: nhood must contain at least one 1".into());
    }
    if count.saturating_mul(taps.len()) > 256_000_000 {
        return Err("entropyfilt: image and nhood exceed the 256000000-sample work limit".into());
    }
    let data = numbers(&args[0]).ok_or("entropyfilt: expected a numeric image")?;
    let mut bins = Vec::with_capacity(count);
    for (i, &v) in data.iter().enumerate() {
        super::poll(engine, i)?;
        let x = match kind {
            Kind::Double => {
                if !v.is_finite() || !(0. ..=1.).contains(&v) {
                    return Err(
                        "entropyfilt: double intensities must be finite and in [0, 1]".into(),
                    );
                }
                v * 255.
            }
            Kind::Typed(NumericClass::Uint16) => v * 255. / 65535.,
            Kind::Typed(NumericClass::Uint32) => v * 255. / 4294967295.,
            _ => v,
        };
        bins.push(x.round().clamp(0., 255.) as u8);
    }
    drop(data);
    let (h, w) = (dims[0], dims[1]);
    super::admit("entropyfilt", h, w, dims[2..].iter().product())?;
    let mut out = vec![0.; count];
    let nbins = if kind == Kind::Logical { 2 } else { 256 };
    let size = taps.len() as f64;
    // Empty planes never call source (which needs a nonzero axis length).
    if let Some(planes) = count.checked_div(h * w) {
        for plane in 0..planes {
            for j in 0..w {
                for i in 0..h {
                    let mut hist = [0usize; 256];
                    engine.check_cancel()?;
                    for (t, &(di, dj)) in taps.iter().enumerate() {
                        super::poll(engine, t)?;
                        let r = source(i as i64 + di, h, Boundary::Symmetric).unwrap();
                        let c = source(j as i64 + dj, w, Boundary::Symmetric).unwrap();
                        hist[bins[plane * h * w + c * h + r] as usize] += 1;
                    }
                    out[plane * h * w + j * h + i] = hist[..nbins]
                        .iter()
                        .filter(|&&n| n > 0)
                        .map(|&n| {
                            let p = n as f64 / size;
                            -p * p.log2()
                        })
                        .sum();
                }
            }
        }
    }
    Ok(Value::Matrix(
        Matrix::from_column_vec(h, w * dims[2..].iter().product::<usize>(), out)?
            .with_dims(&dims)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::tests::cancel_at;
    use super::*;
    use std::time::{Duration, Instant};

    fn filled(rows: usize, cols: usize, v: f64) -> Value {
        Value::Matrix(Matrix::filled(rows, cols, v).unwrap())
    }

    /// Runs `call` on a fresh engine whose cancel flag is set by its 1000th
    /// poll (the class conversions and padding before the kernels poll fewer
    /// than 100 times at these sizes, so the flag is raised inside a kernel
    /// loop) and checks that the cancel error comes back long before the
    /// kernel could have finished (about a minute of work).
    fn cancelled_inside_the_kernel(call: impl Fn(&Engine) -> Result<Value>) {
        let engine = Engine::default();
        let _guard = cancel_at(&engine.cancel, 1000);
        let start = Instant::now();
        match call(&engine) {
            Err(message) => assert_eq!(message, "Calculation cancelled"),
            Ok(_) => panic!("the call finished instead of being cancelled"),
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "took {:?}",
            start.elapsed()
        );
    }

    /// The same call on the calling thread and inside a 4-worker pool, where
    /// the kernels split their columns over workers that hold only the flag.
    fn serial_and_pooled(call: impl Fn(&Engine) -> Result<Value> + Send + Sync) {
        cancelled_inside_the_kernel(&call);
        rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap()
            .install(|| cancelled_inside_the_kernel(&call));
    }

    #[test]
    fn imfilter_polls_the_cancel_flag_inside_the_kernel_loops() {
        // 1024^2 outputs x 90000 taps: 9.4e10 multiply-adds.
        serial_and_pooled(|engine| {
            imfilter(
                engine,
                &[filled(1024, 1024, 0.5), filled(300, 300, 1. / 90000.)],
            )
        });
    }

    #[test]
    fn imgaussfilt_polls_the_cancel_flag_inside_the_kernel_loops() {
        // FilterSize 4095 x 4095 passes: 2 x 1024^2 outputs x 4095 taps.
        serial_and_pooled(|engine| {
            let args = [
                filled(1024, 1024, 0.5),
                filled(1, 1, 700.),
                Value::Text("FilterSize".into()),
                filled(1, 1, 4095.),
            ];
            imgaussfilt(engine, &args)
        });
    }

    #[test]
    fn medfilt2_polls_the_cancel_flag_inside_the_pixel_loop() {
        // Exercise both the two-rank and single-rank histogram paths.
        serial_and_pooled(|engine| medfilt2(engine, &[filled(512, 512, 0.5), filled(1, 2, 150.)]));
        serial_and_pooled(|engine| medfilt2(engine, &[filled(512, 512, 0.5), filled(1, 2, 151.)]));
    }

    #[test]
    fn double_histogram_matches_sorted_windows_including_both_signs_of_zero() {
        let engine = Engine::default();
        let (h, w) = (32, 33);
        let values = [-2.25, -0., 0., 1.5, f64::from_bits(1)];
        let input: Vec<_> = (0..h * w)
            .map(|i| {
                if i % h < 8 {
                    -0.
                } else if i % h >= 24 {
                    0.
                } else {
                    values[i % values.len()]
                }
            })
            .collect();
        for boundary in [
            Boundary::Symmetric,
            Boundary::Constant(0.),
            Boundary::Constant(1.),
        ] {
            let mut img = Img {
                h,
                w,
                c: 1,
                kind: Kind::Double,
                data: input.clone(),
            };
            for (m, n) in [(5, 25), (4, 25), (5, 24), (32, 34)] {
                img.data.copy_from_slice(&input);
                assert!(wide_double_median(&engine, &mut img, (m, n), boundary).unwrap());
                let mut window = Vec::with_capacity(m * n);
                for (index, actual) in img.data.iter().enumerate() {
                    window.clear();
                    for col in 0..n {
                        for row in 0..m {
                            let dc = col as i64 - centre(n) as i64;
                            let dr = row as i64 - centre(m) as i64;
                            let r = source((index % h) as i64 + dr, h, boundary);
                            let c = source((index / h) as i64 + dc, w, boundary);
                            window.push(match (r.zip(c), boundary) {
                                (Some((r, c)), _) => input[c * h + r],
                                (None, Boundary::Constant(pad)) => pad,
                                _ => unreachable!(),
                            });
                        }
                    }
                    window.sort_unstable_by(f64::total_cmp);
                    let mid = m * n / 2;
                    let expected = if (m * n).is_multiple_of(2) {
                        window[mid - 1] / 2. + window[mid] / 2.
                    } else {
                        window[mid]
                    };
                    assert_eq!(
                        actual.to_bits(),
                        expected.to_bits(),
                        "{boundary:?} {index} {m}x{n}"
                    );
                }
            }
        }
    }

    #[test]
    fn ranked_tiles_cover_edges_full_u16_range_and_even_medians() {
        let engine = Engine::default();
        let (h, w) = (245, 247);
        let data: Vec<_> = (0..h * w)
            .map(|i| match i % 11 {
                0 => -0.,
                1 => 0.,
                _ => ((i * 7919) % 65537) as f64 / 13. - 2048.,
            })
            .collect();
        for (m, n, boundary) in [
            (16, 24, Boundary::Constant(1.)),
            (31, 31, Boundary::Symmetric),
            (128, 128, Boundary::Constant(0.)),
        ] {
            let mut img = Img {
                h,
                w,
                c: 1,
                kind: Kind::Double,
                data: data.clone(),
            };
            assert!(tiled_double_median(&engine, &mut img, (m, n), boundary).unwrap());
            let mut window = Vec::with_capacity(m * n);
            for j in [0, 256 - n, 257 - n, w - 1] {
                for i in [0, 256 - m, 257 - m, h - 1] {
                    window.clear();
                    for x in j..j + n {
                        for y in i..i + m {
                            let rc = source(y as i64 - centre(m) as i64, h, boundary).zip(source(
                                x as i64 - centre(n) as i64,
                                w,
                                boundary,
                            ));
                            window.push(match (rc, boundary) {
                                (Some((r, c)), _) => data[c * h + r],
                                (None, Boundary::Constant(v)) => v,
                                _ => unreachable!(),
                            });
                        }
                    }
                    window.sort_unstable_by(f64::total_cmp);
                    let mid = m * n / 2;
                    let expected = if (m * n).is_multiple_of(2) {
                        window[mid - 1] / 2. + window[mid] / 2.
                    } else {
                        window[mid]
                    };
                    assert_eq!(expected.to_bits(), img.data[j * h + i].to_bits());
                }
            }
        }
    }

    #[test]
    fn ranked_tiles_decline_before_mutation_and_poll_cancellation() {
        let mut engine = Engine::default();
        let mut img = Img {
            h: 32,
            w: 32,
            c: 1,
            kind: Kind::Double,
            data: (0..1024).map(f64::from).collect(),
        };
        let original = img.data.clone();
        engine.limits.memory_bytes = 65536;
        assert!(!tiled_double_median(&engine, &mut img, (32, 32), Boundary::Symmetric).unwrap());
        assert_eq!(img.data, original);
        let engine = Engine::default();
        img.data[17] = f64::INFINITY;
        assert!(!tiled_double_median(&engine, &mut img, (32, 32), Boundary::Symmetric).unwrap());
        img.data[17] = 17.;
        engine
            .cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(tiled_double_median(&engine, &mut img, (32, 32), Boundary::Symmetric).is_err());
        assert_eq!(img.data, original);
    }

    #[test]
    fn double_histogram_counts_padding_and_declines_nonfinite_samples() {
        let engine = Engine::default();
        let mut img = Img {
            h: 32,
            w: 32,
            c: 1,
            kind: Kind::Double,
            data: (0..1024).map(|i| f64::from(i % 256 + 1)).collect(),
        };
        let original = img.data.clone();
        let mut tight = Engine::default();
        tight.limits.memory_bytes = 32 * 1024;
        assert!(!wide_double_median(&tight, &mut img, (31, 31), Boundary::Symmetric).unwrap());
        assert_eq!(img.data, original);
        assert!(!wide_double_median(&engine, &mut img, (31, 31), Boundary::Constant(0.)).unwrap());
        assert_eq!(img.data, original);
        assert!(wide_double_median(&engine, &mut img, (31, 31), Boundary::Constant(1.)).unwrap());
        for nonfinite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            img.data[0] = nonfinite;
            assert!(!wide_double_median(&engine, &mut img, (31, 31), Boundary::Symmetric).unwrap());
        }
    }

    #[test]
    fn padded_copy_limit_is_checked_without_overflow() {
        // A full-size 4096 x 4096 image still takes a 3 x 3 filter ...
        assert_eq!(
            padded_size("imfilter", "filter", (4096, 4096), (3, 3)).unwrap(),
            (4098, 4098)
        );
        // ... and the padded copy may hold PAD_LIMIT elements, no more.
        assert!(padded_size("imfilter", "filter", (1, PAD_LIMIT), (1, 1)).is_ok());
        let message = padded_size("imfilter", "filter", (1, PAD_LIMIT), (2, 1)).unwrap_err();
        assert!(message.contains("imfilter: the 2-by-1 filter is too large"));
        // The foreman's case, a 1e6-tap row on a 4096 x 4096 image (33 GB).
        assert!(padded_size("imfilter", "filter", (4096, 4096), (1, 1_000_000)).is_err());
        // Sums and products that overflow usize are errors, not wraps.
        assert!(padded_size("medfilt2", "neighbourhood", (usize::MAX, 1), (2, 1)).is_err());
        assert!(padded_size("medfilt2", "neighbourhood", (usize::MAX / 2, 4), (1, 1)).is_err());
    }

    #[test]
    fn nan_ranks_after_every_number_whatever_its_sign() {
        let negative = f64::from_bits(f64::NAN.to_bits() | (1 << 63));
        let positive = f64::from_bits(f64::NAN.to_bits() & !(1 << 63));
        assert!(negative.is_sign_negative() && positive.is_sign_positive());
        let mut v = [
            negative,
            f64::INFINITY,
            2.,
            positive,
            f64::NEG_INFINITY,
            -0.5,
        ];
        v.sort_by(nan_last);
        assert_eq!(&v[..4], &[f64::NEG_INFINITY, -0.5, 2., f64::INFINITY]);
        assert!(v[4].is_nan() && v[5].is_nan());
        assert_eq!(nan_last(&negative, &positive), Ordering::Equal);
    }
}
