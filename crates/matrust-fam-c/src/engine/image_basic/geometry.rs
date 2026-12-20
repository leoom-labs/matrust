//! imresize, imrotate, imcrop, imtranslate and impyramid. Every function works
//! plane by plane on 2-D and H-by-W-by-C images (impyramid: N-D pages) and
//! keeps the input class.
use super::{Img, Kind, POLL, admit, cancelled, image, numbers, poll_column, text, to_value};
use crate::engine::{Engine, Execution, Value};
use crate::{Array, FunctionHandle, Matrix, NumericClass, Result};
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

/// Multiply-adds above which a resize pass uses the worker pool. 4 workers
/// gave no gain on 2048x2048 doubles (4-vCPU VM, 2026-11-03: 0.5x bicubic
/// 42-47 ms, 2x bilinear 300-334 ms either way; memory and conversion bound),
/// so only very large passes are split.
const PAR_WORK: usize = 1 << 28;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Method {
    Nearest,
    Bilinear,
    Bicubic,
    Box,
    Lanczos2,
    Lanczos3,
}

/// A method name; 'triangle' is the bilinear kernel and 'cubic' the bicubic one.
fn method(text: &str) -> Option<Method> {
    Some(match text.to_ascii_lowercase().as_str() {
        "nearest" => Method::Nearest,
        "bilinear" | "linear" | "triangle" => Method::Bilinear,
        "bicubic" | "cubic" => Method::Bicubic,
        "box" => Method::Box,
        "lanczos2" => Method::Lanczos2,
        "lanczos3" => Method::Lanczos3,
        _ => return None,
    })
}

/// The point-sampling methods of imrotate and imtranslate.
fn warp_method(name: &str, text: &str) -> Result<Option<Method>> {
    let lower = text.to_ascii_lowercase();
    match method(&lower) {
        Some(m @ (Method::Nearest | Method::Bilinear | Method::Bicubic)) if lower != "triangle" => {
            Ok(Some(m))
        }
        Some(_) => Err(format!(
            "{name}: '{text}' is an imresize kernel; use 'nearest', 'bilinear' or 'bicubic'"
        )),
        None => Ok(None),
    }
}

/// Logical images are resampled as 0/1 doubles and thresholded at 0.5.
fn finish_logical(img: &mut Img) {
    if img.kind == Kind::Logical {
        for v in &mut img.data {
            *v = f64::from(u8::from(*v > 0.5));
        }
    }
}

// ------------------------------------------------------------------ imresize

/// Keys (1981) cubic convolution kernel with a = -0.5.
fn cubic(x: f64) -> f64 {
    let a = x.abs();
    if a <= 1. {
        (1.5 * a - 2.5) * a * a + 1.
    } else if a < 2. {
        ((-0.5 * a + 2.5) * a - 4.) * a + 2.
    } else {
        0.
    }
}
fn triangle(x: f64) -> f64 {
    (1. - x.abs()).max(0.)
}
fn boxed(x: f64) -> f64 {
    if (-0.5..0.5).contains(&x) { 1. } else { 0. }
}
/// Lanczos window of order `a`: sinc(x) sinc(x/a) for |x| < a, else 0.
fn lanczos(x: f64, a: f64) -> f64 {
    if x == 0. {
        1.
    } else if x.abs() < a {
        let px = std::f64::consts::PI * x;
        a * libm::sin(px) * libm::sin(px / a) / (px * px)
    } else {
        0.
    }
}
fn lanczos2(x: f64) -> f64 {
    lanczos(x, 2.)
}
fn lanczos3(x: f64) -> f64 {
    lanczos(x, 3.)
}

/// A built-in kernel and its width (support at scale 1, in input pixels).
fn kernel(method: Method) -> (fn(f64) -> f64, f64) {
    match method {
        Method::Nearest | Method::Box => (boxed, 1.),
        Method::Bilinear => (triangle, 2.),
        Method::Bicubic => (cubic, 4.),
        Method::Lanczos2 => (lanczos2, 4.),
        Method::Lanczos3 => (lanczos3, 6.),
    }
}

/// The imresize interpolation: a built-in method or a custom {f, width} kernel.
enum Interp {
    Fixed(Method),
    Custom(FunctionHandle, f64),
}

/// Sample weights of one axis: for each output index the input indices
/// (0-based, edges replicated) and their normalised weights.
struct Weights {
    index: Vec<Vec<usize>>,
    weight: Vec<Vec<f64>>,
}

/// One output pixel's taps: a lone replicated edge pixel, or the first input
/// index (1-based, may lie outside) and one value per tap (first the kernel
/// argument, then the kernel value).
enum Taps {
    Edge(usize),
    Run(i64, Vec<f64>),
}

/// Fewest kernel taps per output pixel that are always allowed. Every scale
/// of at least 1/size needs at most 4*size + 3 (bicubic), so the cap only
/// rejects scales that shrink an axis far below one pixel.
const MIN_TAP_CAP: usize = 1 << 20;

/// Tap positions and kernel arguments of every output pixel.
fn taps(
    cancel: &AtomicBool,
    input: usize,
    output: usize,
    scale: f64,
    base: f64,
    widen: bool,
) -> Result<Vec<Taps>> {
    // Shrinking with antialiasing widens the kernel by 1/scale: h(x) = s k(s x).
    let width = if widen { base / scale } else { base };
    // The tap count is bounded before any cast or allocation (a tiny scale
    // would otherwise ask for O(1/scale) weights per pixel or overflow i64).
    let cap = input.saturating_mul(4).saturating_add(8).max(MIN_TAP_CAP);
    let taps = width.ceil() + 2.;
    if taps.is_nan() || taps > cap as f64 {
        return Err(format!(
            "imresize: the scale is too small to antialias (the kernel would span more than {cap} samples); use 'Antialiasing', false"
        ));
    }
    let taps = taps as i64;
    let mut rows = Vec::with_capacity(output);
    // One poll per block of output pixels that together build >= POLL taps.
    let stride = (POLL / taps as usize).max(1);
    for x in 1..=output {
        if (x - 1).is_multiple_of(stride) {
            cancelled(cancel)?;
        }
        // Output pixel x (1-based) centres on input coordinate u.
        let u = x as f64 / scale + 0.5 * (1. - 1. / scale);
        let left = (u - width / 2.).floor();
        // A kernel wholly past one edge reads only the replicated edge pixel
        // (also keeps a far-away u, as from a tiny scale, out of the i64 cast).
        if left >= input as f64 || left + (taps - 1) as f64 <= 1. {
            rows.push(Taps::Edge(if left >= input as f64 { input - 1 } else { 0 }));
            continue;
        }
        let left = left as i64;
        let args = (0..taps)
            .map(|j| {
                let d = u - (left + j) as f64;
                if widen { scale * d } else { d }
            })
            .collect();
        rows.push(Taps::Run(left, args));
    }
    Ok(rows)
}

/// Weights from taps whose values already hold kernel values: zero weights
/// are dropped and each pixel's weights are normalised to sum 1.
fn assemble(rows: Vec<Taps>, input: usize, scale: f64, widen: bool) -> Weights {
    let mut index = Vec::with_capacity(rows.len());
    let mut weight = Vec::with_capacity(rows.len());
    for row in rows {
        let (left, values) = match row {
            Taps::Edge(i) => {
                index.push(vec![i]);
                weight.push(vec![1.]);
                continue;
            }
            Taps::Run(left, values) => (left, values),
        };
        let mut idx = Vec::with_capacity(values.len());
        let mut wts = Vec::with_capacity(values.len());
        let mut sum = 0.;
        for (j, k) in values.into_iter().enumerate() {
            let w = if widen { scale * k } else { k };
            if w != 0. {
                let at = left + j as i64;
                idx.push((at.clamp(1, input as i64) - 1) as usize);
                wts.push(w);
                sum += w;
            }
        }
        if sum != 0. {
            for w in &mut wts {
                *w /= sum;
            }
        }
        index.push(idx);
        weight.push(wts);
    }
    Weights { index, weight }
}

fn weights(
    cancel: &AtomicBool,
    input: usize,
    output: usize,
    scale: f64,
    method: Method,
    antialias: bool,
) -> Result<Weights> {
    let (k, base) = kernel(method);
    let widen = antialias && scale < 1. && method != Method::Nearest;
    let mut rows = taps(cancel, input, output, scale, base, widen)?;
    for row in &mut rows {
        if let Taps::Run(_, values) = row {
            for v in values.iter_mut() {
                *v = k(*v);
            }
        }
    }
    Ok(assemble(rows, input, scale, widen))
}

/// Weights of a custom kernel: the handle is called once on a column of all
/// kernel arguments and must return one finite real value per argument.
fn custom_weights(
    engine: &mut Engine,
    f: &FunctionHandle,
    width: f64,
    input: usize,
    output: usize,
    scale: f64,
    antialias: bool,
) -> Result<Weights> {
    let widen = antialias && scale < 1.;
    // Both the per-pixel arguments and their flattened copy coexist.
    let effective_width = if widen { width / scale } else { width };
    let tap_count = (effective_width.ceil() + 2.) as usize;
    let workspace = tap_count
        .checked_mul(output)
        .and_then(|n| n.checked_mul(2))
        .ok_or("imresize: tap workspace size overflows")?;
    engine.preflight_elements(workspace)?;
    let mut rows = taps(&engine.cancel, input, output, scale, width, widen)?;
    let args: Vec<f64> = rows
        .iter()
        .flat_map(|row| match row {
            Taps::Run(_, values) => values.as_slice(),
            Taps::Edge(_) => &[],
        })
        .copied()
        .collect();
    if !args.is_empty() {
        let n = args.len();
        engine.preflight_elements(n)?;
        let x = Value::Matrix(Matrix::from_column_vec(n, 1, args)?);
        let mut out = Execution::default();
        let y = engine.call_handle(f, vec![x], 1, None, &mut out)?;
        let values = y
            .first()
            .and_then(numbers)
            .filter(|v| v.len() == n && v.iter().all(|k| k.is_finite()))
            .ok_or("imresize: the custom kernel must return one finite real value per input")?;
        let mut next = values.into_iter();
        for row in &mut rows {
            if let Taps::Run(_, values) = row {
                for v in values.iter_mut() {
                    *v = next.next().unwrap_or(0.);
                }
            }
        }
    }
    Ok(assemble(rows, input, scale, widen))
}

fn parallel(work: usize) -> bool {
    work >= PAR_WORK && crate::parallel::current_worker_count() > 1
}

/// Resamples the rows (first axis) of every column of a plane. Each column
/// (also on a pool worker) polls the shared cancel flag first.
fn resize_rows(
    cancel: &AtomicBool,
    src: &[f64],
    h: usize,
    w: usize,
    oh: usize,
    wt: &Weights,
) -> Result<Vec<f64>> {
    let mut out = vec![0.; oh * w];
    let column = |(j, dst): (usize, &mut [f64])| -> Result<()> {
        cancelled(cancel)?;
        let col = &src[j * h..(j + 1) * h];
        for (i, d) in dst.iter_mut().enumerate() {
            *d = wt.index[i]
                .iter()
                .zip(&wt.weight[i])
                .map(|(&k, &v)| v * col[k])
                .sum();
        }
        Ok(())
    };
    if parallel(oh * w * 4) {
        out.par_chunks_mut(oh.max(1))
            .enumerate()
            .try_for_each(column)?;
    } else {
        out.chunks_mut(oh.max(1)).enumerate().try_for_each(column)?;
    }
    Ok(out)
}

/// Resamples the columns (second axis) of a plane; each output column polls
/// the cancel flag before every block of taps worth at least `POLL` elements.
fn resize_cols(
    cancel: &AtomicBool,
    src: &[f64],
    h: usize,
    ow: usize,
    wt: &Weights,
) -> Result<Vec<f64>> {
    let mut out = vec![0.; h * ow];
    let stride = (POLL / h.max(1)).max(1);
    let column = |(j, dst): (usize, &mut [f64])| -> Result<()> {
        let (index, weight) = (&wt.index[j], &wt.weight[j]);
        for (ks, vs) in index.chunks(stride).zip(weight.chunks(stride)) {
            cancelled(cancel)?;
            for (&k, &v) in ks.iter().zip(vs) {
                let col = &src[k * h..(k + 1) * h];
                for (d, s) in dst.iter_mut().zip(col) {
                    *d += v * s;
                }
            }
        }
        Ok(())
    };
    if parallel(h * ow * 4) {
        out.par_chunks_mut(h.max(1))
            .enumerate()
            .try_for_each(column)?;
    } else {
        out.chunks_mut(h.max(1)).enumerate().try_for_each(column)?;
    }
    Ok(out)
}

/// Resizes every plane of `img` to oh-by-ow with row and column scales sr, sc.
#[allow(clippy::too_many_arguments)]
fn resize(
    engine: &mut Engine,
    img: &mut Img,
    oh: usize,
    ow: usize,
    sr: f64,
    sc: f64,
    interp: &Interp,
    antialias: bool,
) -> Result<()> {
    let (h, w) = (img.h, img.w);
    // Output, one resized plane and the intermediate pass must fit the budgets
    // before the weights and buffers are allocated.
    let scratch = oh
        .checked_mul(ow)
        .and_then(|plane| {
            let pass = oh.checked_mul(w)?.max(h.checked_mul(ow)?);
            plane
                .checked_mul(img.c)?
                .checked_add(plane)?
                .checked_add(pass)
        })
        .ok_or("imresize: output size overflows")?;
    engine.preflight_elements(scratch)?;
    let (rows, cols) = match interp {
        Interp::Fixed(m) => (
            weights(&engine.cancel, h, oh, sr, *m, antialias)?,
            weights(&engine.cancel, w, ow, sc, *m, antialias)?,
        ),
        Interp::Custom(f, width) => (
            custom_weights(engine, f, *width, h, oh, sr, antialias)?,
            custom_weights(engine, f, *width, w, ow, sc, antialias)?,
        ),
    };
    let mut data = Vec::with_capacity(oh * ow * img.c);
    for k in 0..img.c {
        engine.check_cancel()?;
        let plane = img.plane(k);
        // The axis with the smaller scale goes first (less work).
        let cancel = &engine.cancel;
        let out = if sr <= sc {
            let t = resize_rows(cancel, plane, h, w, oh, &rows)?;
            engine.check_cancel()?;
            resize_cols(cancel, &t, oh, ow, &cols)?
        } else {
            let t = resize_cols(cancel, plane, h, ow, &cols)?;
            engine.check_cancel()?;
            resize_rows(cancel, &t, h, ow, oh, &rows)?
        };
        data.extend(out);
    }
    img.h = oh;
    img.w = ow;
    img.data = data;
    finish_logical(img);
    Ok(())
}

/// A custom kernel {f, width}: None when `value` is not a cell.
fn custom_kernel(value: &Value) -> Result<Option<Interp>> {
    let Value::Container(Array::Cell(cell)) = value else {
        return Ok(None);
    };
    const MSG: &str = "imresize: a custom kernel must be a cell {f, width} with a function handle f and a positive width";
    if cell.len() != 2 {
        return Err(MSG.into());
    }
    let f = match cell.get_linear(0)?.as_ref() {
        Array::Handle(f) => f.clone(),
        _ => return Err(MSG.into()),
    };
    let width = match cell.get_linear(1)?.as_ref() {
        Array::Numeric(m) if m.data().len() == 1 => m.data()[0],
        _ => return Err(MSG.into()),
    };
    if !(width.is_finite() && width > 0.) {
        return Err(MSG.into());
    }
    Ok(Some(Interp::Custom(f, width)))
}

/// A scale: a positive finite scalar (both axes) or [row column] pair.
fn scale_pair(v: &[f64]) -> Option<(f64, f64)> {
    let ok = |s: f64| s.is_finite() && s > 0.;
    match *v {
        [s] if ok(s) => Some((s, s)),
        [r, c] if ok(r) && ok(c) => Some((r, c)),
        _ => None,
    }
}

/// An output size [rows cols] of positive integers, one of which may be NaN.
fn size_pair(v: &[f64]) -> Result<(f64, f64)> {
    let [r, c] = *v else {
        return Err("imresize: the output size must be a [rows cols] vector".into());
    };
    if r.is_nan() && c.is_nan() {
        return Err("imresize: at most one entry of the output size may be NaN".into());
    }
    let valid = |v: f64| v.is_nan() || (v.is_finite() && v > 0. && v.fract() == 0.);
    if !valid(r) || !valid(c) {
        return Err("imresize: the output size must be positive integers (one may be NaN)".into());
    }
    Ok((r, c))
}

/// An n-by-3 numeric (non-text) second argument: the colormap of an indexed image.
fn is_colormap(value: &Value) -> bool {
    matches!(
        value,
        Value::Matrix(_) | Value::Container(Array::Numeric(_))
    ) && value.ndims() == 2
        && value.dims()[1] == 3
        && value.dims()[0] >= 1
}

pub(super) fn imresize(engine: &mut Engine, args: &[Value]) -> Result<Value> {
    Ok(imresize_outputs(engine, args, 1)?.remove(0))
}

/// `B = imresize(A, ...)` and `[Y, newmap] = imresize(X, map, ...)`.
pub(in crate::engine) fn imresize_outputs(
    engine: &mut Engine,
    args: &[Value],
    count: usize,
) -> Result<Vec<Value>> {
    const NAME: &str = "imresize";
    if args.len() < 2 {
        return Err(
            "imresize: not enough input arguments (imresize(A, scale) or imresize(A, [rows cols]))"
                .into(),
        );
    }
    let mut img = image(engine, NAME, &args[0])?;
    let map = is_colormap(&args[1]).then(|| args[1].clone());
    if count > 2 {
        return Err("imresize: too many output arguments".into());
    }
    if count == 2 && map.is_none() {
        return Err(
            "imresize: two outputs need an indexed image: [Y, newmap] = imresize(X, map, ...)"
                .into(),
        );
    }
    let mut rest = &args[1 + usize::from(map.is_some())..];
    let mut scale = None;
    let mut out_size = None;
    if let Some(first) = rest.first()
        && let Some(v) = numbers(first)
    {
        match v.len() {
            1 => {
                scale =
                    Some(scale_pair(&v).ok_or(
                        "imresize: the scale must be a positive scalar or a [rows cols] size",
                    )?)
            }
            2 => out_size = Some(size_pair(&v)?),
            _ => {
                return Err(
                    "imresize: the scale must be a positive scalar or a [rows cols] size".into(),
                );
            }
        }
        rest = &rest[1..];
    }
    let mut interp = Interp::Fixed(Method::Bicubic);
    let mut antialias = true;
    let mut original_map = false;
    let mut dither = true;
    while let Some(first) = rest.first() {
        if let Some(custom) = custom_kernel(first)? {
            interp = custom;
            rest = &rest[1..];
            continue;
        }
        let key = text(engine, first)
            .ok_or("imresize: options must be method names or name-value pairs")?;
        if let Some(m) = method(&key) {
            interp = Interp::Fixed(m);
            rest = &rest[1..];
            continue;
        }
        let value = rest
            .get(1)
            .ok_or_else(|| format!("imresize: the option '{key}' needs a value"))?;
        match key.to_ascii_lowercase().as_str() {
            "method" => {
                interp = match custom_kernel(value)? {
                    Some(custom) => custom,
                    None => {
                        let m = text(engine, value)
                            .ok_or("imresize: Method must be a method name or a {f, width} cell")?;
                        Interp::Fixed(
                            method(&m).ok_or_else(|| format!("imresize: unknown method '{m}'"))?,
                        )
                    }
                };
            }
            "antialiasing" => {
                let v = numbers(value)
                    .filter(|v| v.len() == 1)
                    .ok_or("imresize: Antialiasing must be true or false")?;
                antialias = v[0] != 0.;
            }
            "scale" => {
                scale = Some(
                    numbers(value)
                        .as_deref()
                        .and_then(scale_pair)
                        .ok_or("imresize: Scale must be a positive scalar or a 1-by-2 vector")?,
                );
            }
            "outputsize" => {
                let v =
                    numbers(value).ok_or("imresize: OutputSize must be a [rows cols] vector")?;
                out_size = Some(size_pair(&v)?);
            }
            "colormap" => {
                let v = text(engine, value).unwrap_or_default().to_ascii_lowercase();
                original_map = match v.as_str() {
                    "original" => true,
                    "optimized" => false,
                    _ => return Err("imresize: Colormap must be 'optimized' or 'original'".into()),
                };
            }
            "dither" => {
                let v = numbers(value)
                    .filter(|v| v.len() == 1)
                    .ok_or("imresize: Dither must be true or false")?;
                dither = v[0] != 0.;
            }
            _ => return Err(format!("imresize: unknown option '{key}'")),
        }
        rest = &rest[2..];
    }
    let (h, w) = (img.h, img.w);
    let (oh, ow, sr, sc) = match (out_size, scale) {
        (Some((r, c)), scale) => {
            // NaN keeps the aspect ratio: the other axis scales by the same factor.
            let (oh, ow) = if r.is_nan() {
                ((c / w as f64 * h as f64).ceil(), c)
            } else if c.is_nan() {
                (r, (r / h as f64 * w as f64).ceil())
            } else {
                (r, c)
            };
            // With both, OutputSize sets the size and Scale the kernel scale.
            let (sr, sc) = scale.unwrap_or((oh / h as f64, ow / w as f64));
            (oh as usize, ow as usize, sr, sc)
        }
        (None, Some((sr, sc))) => (
            (sr * h as f64).ceil() as usize,
            (sc * w as f64).ceil() as usize,
            sr,
            sc,
        ),
        (None, None) => {
            return Err(
                "imresize: give a scale or an output size (or 'Scale' / 'OutputSize')".into(),
            );
        }
    };
    admit(NAME, oh, ow, img.c)?;
    if h == 0 || w == 0 {
        return Err("imresize: the image must not be empty".into());
    }
    let identity = oh == h && ow == w && sr == 1. && sc == 1.;
    let Some(map) = map else {
        if !identity {
            resize(engine, &mut img, oh, ow, sr, sc, &interp, antialias)?;
        }
        return Ok(vec![to_value(engine, img)?]);
    };
    indexed(
        engine,
        img,
        &args[0],
        map,
        (oh, ow, sr, sc),
        &interp,
        antialias,
        original_map,
        dither,
    )
}

/// The indexed form. 'nearest' resizes the indices and keeps the map; other
/// methods resize the RGB image and quantize it again with rgb2ind (to the
/// original map, or to an optimized map of at most as many colours).
#[allow(clippy::too_many_arguments)]
fn indexed(
    engine: &mut Engine,
    x: Img,
    xv: &Value,
    map: Value,
    (oh, ow, sr, sc): (usize, usize, f64, f64),
    interp: &Interp,
    antialias: bool,
    original_map: bool,
    dither: bool,
) -> Result<Vec<Value>> {
    if x.c != 1 {
        return Err("imresize: an indexed image X must be 2-D".into());
    }
    let floating = match x.kind {
        Kind::Double | Kind::Typed(NumericClass::Single) => true,
        Kind::Typed(NumericClass::Uint8 | NumericClass::Uint16) => false,
        other => {
            return Err(format!(
                "imresize: an indexed image must be single, double, uint8 or uint16, not {}",
                other.name()
            ));
        }
    };
    let colors = map.dims()[0];
    if matches!(interp, Interp::Fixed(Method::Nearest)) {
        let mut y = x;
        if (oh, ow, sr, sc) != (y.h, y.w, 1., 1.) {
            resize(engine, &mut y, oh, ow, sr, sc, interp, false)?;
        }
        return Ok(vec![to_value(engine, y)?, map]);
    }
    let rgb = super::ind2rgb(engine, &[xv.clone(), map.clone()])?;
    let mut rgb = image(engine, "imresize", &rgb)?;
    if (oh, ow, sr, sc) != (rgb.h, rgb.w, 1., 1.) {
        resize(engine, &mut rgb, oh, ow, sr, sc, interp, antialias)?;
    }
    for v in &mut rgb.data {
        *v = v.clamp(0., 1.);
    }
    let rgb = to_value(engine, rgb)?;
    let target = if original_map {
        map.clone()
    } else {
        Value::Matrix(Matrix::scalar(colors as f64))
    };
    let option = Value::Text(if dither { "dither" } else { "nodither" }.into());
    let mut out = super::rgb2ind::rgb2ind(engine, &[rgb, target, option], 2)?;
    let newmap = if original_map { map } else { out.remove(1) };
    let mut y = out.remove(0);
    if floating {
        // Floating indices are 1-based like the input.
        let v = numbers(&y).ok_or("imresize: internal index conversion failed")?;
        y = Value::Matrix(Matrix::from_column_vec(
            oh,
            ow,
            v.into_iter().map(|i| i + 1.).collect(),
        )?);
    }
    Ok(vec![y, newmap])
}

// ------------------------------------------------------------------ imrotate

/// Counterclockwise quarter turns of one plane (rot90 rule).
fn rot90(src: &[f64], h: usize, w: usize, turns: usize) -> (Vec<f64>, usize, usize) {
    if turns.is_multiple_of(4) {
        return (src.to_vec(), h, w);
    }
    let mut out = vec![0.; h * w];
    match turns % 4 {
        // B(i, j) = A(j, w-1-i), size w x h.
        1 => {
            for j in 0..h {
                for i in 0..w {
                    out[j * w + i] = src[(w - 1 - i) * h + j];
                }
            }
            (out, w, h)
        }
        // B(i, j) = A(h-1-i, w-1-j).
        2 => {
            for (k, v) in out.iter_mut().enumerate() {
                *v = src[h * w - 1 - k];
            }
            (out, h, w)
        }
        // B(i, j) = A(h-1-j, i), size w x h.
        _ => {
            for j in 0..h {
                for i in 0..w {
                    out[j * w + i] = src[i * h + (h - 1 - j)];
                }
            }
            (out, w, h)
        }
    }
}

/// The h-by-w window centred on an a-by-b plane; positions outside it read 0.
/// When the sizes differ by an odd number the window starts at the floor of
/// the half difference: the extra row or column is cut from the bottom or
/// right, or padded at the top or left (the plane sits half a pixel down and
/// right of the exact centre).
fn centred_window(src: &[f64], a: usize, b: usize, h: usize, w: usize) -> Vec<f64> {
    let offset = |big: usize, small: usize| (big as i64 - small as i64).div_euclid(2);
    let (ro, co) = (offset(a, h), offset(b, w));
    let mut out = vec![0.; h * w];
    for (x, dst) in out.chunks_mut(h.max(1)).enumerate() {
        let c = x as i64 + co;
        if c < 0 || c >= b as i64 {
            continue;
        }
        let col = &src[c as usize * a..(c as usize + 1) * a];
        for (y, d) in dst.iter_mut().enumerate() {
            let r = y as i64 + ro;
            if r >= 0 && r < a as i64 {
                *d = col[r as usize];
            }
        }
    }
    out
}

/// One sample at 1-based input coordinates (row y, column x); outside points
/// and missing neighbours read `fill`.
fn sample(plane: &[f64], h: usize, w: usize, y: f64, x: f64, method: Method, fill: f64) -> f64 {
    let at = |r: i64, c: i64| -> f64 {
        if r >= 1 && c >= 1 && r <= h as i64 && c <= w as i64 {
            plane[(c as usize - 1) * h + r as usize - 1]
        } else {
            fill
        }
    };
    match method {
        Method::Nearest => at(y.round() as i64, x.round() as i64),
        Method::Bicubic => {
            // Keys cubic (a = -0.5) on the 4-by-4 neighbourhood; taps of
            // weight 0 (as at exact grid points) are skipped so they never
            // blend in the fill value.
            let (r0, c0) = (y.floor(), x.floor());
            let (fy, fx) = (y - r0, x - c0);
            let (r0, c0) = (r0 as i64, c0 as i64);
            let wy = [cubic(fy + 1.), cubic(fy), cubic(1. - fy), cubic(2. - fy)];
            let wx = [cubic(fx + 1.), cubic(fx), cubic(1. - fx), cubic(2. - fx)];
            let mut sum = 0.;
            for (j, &cx) in wx.iter().enumerate() {
                if cx == 0. {
                    continue;
                }
                let mut col = 0.;
                for (i, &cy) in wy.iter().enumerate() {
                    if cy != 0. {
                        col += cy * at(r0 - 1 + i as i64, c0 - 1 + j as i64);
                    }
                }
                sum += cx * col;
            }
            sum
        }
        _ => {
            let (r0, c0) = (y.floor(), x.floor());
            let (fy, fx) = (y - r0, x - c0);
            let (r0, c0) = (r0 as i64, c0 as i64);
            // Exact grid points read one pixel (no blend with the fill value).
            let v00 = at(r0, c0);
            let v10 = if fy == 0. { 0. } else { at(r0 + 1, c0) };
            let v01 = if fx == 0. { 0. } else { at(r0, c0 + 1) };
            let v11 = if fy == 0. || fx == 0. {
                0.
            } else {
                at(r0 + 1, c0 + 1)
            };
            (1. - fy) * ((1. - fx) * v00 + fx * v01) + fy * ((1. - fx) * v10 + fx * v11)
        }
    }
}

pub(super) fn imrotate(engine: &Engine, args: &[Value]) -> Result<Value> {
    const NAME: &str = "imrotate";
    if args.len() < 2 {
        return Err("imrotate: not enough input arguments (imrotate(A, angle))".into());
    }
    if args.len() > 4 {
        return Err("imrotate: too many input arguments".into());
    }
    let mut img = image(engine, NAME, &args[0])?;
    let angle = numbers(&args[1])
        .filter(|v| v.len() == 1 && v[0].is_finite())
        .ok_or("imrotate: the angle must be a finite real scalar")?[0];
    let mut chosen = Method::Nearest;
    let mut crop = false;
    for arg in &args[2..] {
        let key = text(engine, arg).ok_or("imrotate: options must be text")?;
        match key.to_ascii_lowercase().as_str() {
            "loose" => crop = false,
            "crop" => crop = true,
            _ => {
                chosen = match warp_method(NAME, &key)? {
                    Some(m) => m,
                    None => return Err(format!("imrotate: unknown option '{key}'")),
                }
            }
        }
    }
    let (h, w) = (img.h, img.w);
    let quarter = angle / 90.;
    if quarter.fract() == 0. {
        // Exact quarter turns: rot90 without interpolation; 'crop' then cuts
        // or pads (with 0) the turned image to the input size, centred.
        let turns = (quarter as i64).rem_euclid(4) as usize;
        let mut data = Vec::with_capacity(img.data.len());
        let (mut nh, mut nw) = (h, w);
        for k in 0..img.c {
            engine.check_cancel()?;
            let (plane, a, b) = rot90(img.plane(k), h, w, turns);
            if crop && (a, b) != (h, w) {
                data.extend(centred_window(&plane, a, b, h, w));
            } else {
                (nh, nw) = (a, b);
                data.extend(plane);
            }
        }
        img.h = nh;
        img.w = nw;
        img.data = data;
        return to_value(engine, img);
    }
    let theta = angle.to_radians();
    let (sin, cos) = (libm::sin(theta), libm::cos(theta));
    let (oh, ow) = if crop {
        (h, w)
    } else {
        // The rotated pixel-edge rectangle, rounded up (a tolerance keeps
        // exact sizes from gaining a row through rounding noise).
        let extent = |a: f64| (a - 1e-9).ceil().max(1.) as usize;
        (
            extent(w as f64 * sin.abs() + h as f64 * cos.abs()),
            extent(w as f64 * cos.abs() + h as f64 * sin.abs()),
        )
    };
    admit(NAME, oh, ow, img.c)?;
    // admit bounds the product, so it cannot overflow here.
    engine.preflight_elements(oh * ow * img.c)?;
    let (cyi, cxi) = ((h as f64 + 1.) / 2., (w as f64 + 1.) / 2.);
    let (cyo, cxo) = ((oh as f64 + 1.) / 2., (ow as f64 + 1.) / 2.);
    let mut data = Vec::with_capacity(oh * ow * img.c);
    for k in 0..img.c {
        let plane = img.plane(k);
        for x in 1..=ow {
            poll_column(engine, x, oh)?;
            let dx = x as f64 - cxo;
            for y in 1..=oh {
                let dy = y as f64 - cyo;
                // Output to input: the inverse of a counterclockwise turn on
                // screen (rows grow downwards).
                let xi = cxi + dx * cos - dy * sin;
                let yi = cyi + dx * sin + dy * cos;
                data.push(sample(plane, h, w, yi, xi, chosen, 0.));
            }
        }
    }
    img.h = oh;
    img.w = ow;
    img.data = data;
    finish_logical(&mut img);
    to_value(engine, img)
}

// -------------------------------------------------------------------- imcrop

pub(super) fn imcrop(engine: &Engine, args: &[Value]) -> Result<Value> {
    if args.len() != 2 {
        return Err("imcrop needs a rectangle: imcrop(A, [xmin ymin width height])".into());
    }
    let mut img = image(engine, "imcrop", &args[0])?;
    let rect = numbers(&args[1])
        .filter(|r| r.len() == 4 && r.iter().all(|v| v.is_finite()))
        .ok_or("imcrop needs a rectangle: imcrop(A, [xmin ymin width height])")?;
    let (x, y, width, height) = (rect[0], rect[1], rect[2], rect[3]);
    if width < 0. || height < 0. {
        return Err("imcrop: the rectangle width and height must not be negative".into());
    }
    // Pixel k covers [k-0.5, k+0.5]: keep every pixel the rectangle touches.
    let first = |lo: f64| ((lo - 0.5).floor() + 1.).max(1.);
    let last = |hi: f64, n: usize| ((hi + 0.5).ceil() - 1.).min(n as f64);
    let (c1, c2) = (first(x), last(x + width, img.w));
    let (r1, r2) = (first(y), last(y + height, img.h));
    let (nr, nc) = if r2 >= r1 && c2 >= c1 {
        ((r2 - r1) as usize + 1, (c2 - c1) as usize + 1)
    } else {
        (0, 0)
    };
    let (r1, c1) = (r1 as usize - 1, c1 as usize - 1);
    let mut data = Vec::with_capacity(nr * nc * img.c);
    for k in 0..img.c {
        let plane = img.plane(k);
        for j in 0..nc {
            let start = (c1 + j) * img.h + r1;
            data.extend_from_slice(&plane[start..start + nr]);
        }
    }
    img.h = nr;
    img.w = nc;
    img.data = data;
    to_value(engine, img)
}

// --------------------------------------------------------------- imtranslate

pub(super) fn imtranslate(engine: &Engine, args: &[Value]) -> Result<Value> {
    const NAME: &str = "imtranslate";
    if args.len() < 2 {
        return Err("imtranslate: not enough input arguments (imtranslate(A, [tx ty]))".into());
    }
    let mut img = image(engine, NAME, &args[0])?;
    let shift = numbers(&args[1])
        .filter(|v| v.len() == 2 && v.iter().all(|t| t.is_finite()))
        .ok_or("imtranslate: the translation must be a finite [tx ty] vector")?;
    let (tx, ty) = (shift[0], shift[1]);
    let mut chosen = Method::Bilinear;
    let mut fill = vec![0.];
    let mut full = false;
    let mut rest = &args[2..];
    while let Some(first) = rest.first() {
        let key = text(engine, first).ok_or("imtranslate: options must be text")?;
        if let Some(m) = warp_method(NAME, &key)? {
            chosen = m;
            rest = &rest[1..];
            continue;
        }
        let value = rest
            .get(1)
            .ok_or_else(|| format!("imtranslate: the option '{key}' needs a value"))?;
        match key.to_ascii_lowercase().as_str() {
            "fillvalues" => {
                fill = numbers(value)
                    .filter(|v| v.len() == 1 || (v.len() == img.c && img.c > 1))
                    .ok_or(
                        "imtranslate: FillValues must be a numeric scalar or one value per channel",
                    )?;
            }
            "outputview" => {
                let view = text(engine, value).unwrap_or_default();
                full = match view.to_ascii_lowercase().as_str() {
                    "same" => false,
                    "full" => true,
                    _ => return Err("imtranslate: OutputView must be 'same' or 'full'".into()),
                };
            }
            _ => return Err(format!("imtranslate: unknown option '{key}'")),
        }
        rest = &rest[2..];
    }
    let (h, w) = (img.h, img.w);
    // 'full' keeps the input pixel grid and extends it to hold both the
    // input frame and every translated pixel: columns min(1, floor(1 + tx))
    // to max(w, ceil(w + tx)), rows likewise with ty.
    let span = |n: usize, t: f64| -> Result<(f64, usize)> {
        if !full {
            return Ok((1., n));
        }
        let first = (1. + t).floor().min(1.);
        let last = (n as f64 + t).ceil().max(n as f64);
        let count = last - first + 1.;
        if count > crate::matrix::MAX_ELEMENTS as f64 {
            return Err("imtranslate: the 'full' output is too large".into());
        }
        Ok((first, count as usize))
    };
    let ((y0, oh), (x0, ow)) = (span(h, ty)?, span(w, tx)?);
    admit(NAME, oh, ow, img.c)?;
    engine.preflight_elements(oh * ow * img.c)?;
    let mut data = Vec::with_capacity(oh * ow * img.c);
    for k in 0..img.c {
        let plane = img.plane(k);
        let fill = fill.get(k).copied().unwrap_or(fill[0]);
        for x in 0..ow {
            poll_column(engine, x, oh)?;
            for y in 0..oh {
                // Positive tx moves the image right, positive ty down.
                data.push(sample(
                    plane,
                    h,
                    w,
                    y0 + y as f64 - ty,
                    x0 + x as f64 - tx,
                    chosen,
                    fill,
                ));
            }
        }
    }
    img.h = oh;
    img.w = ow;
    img.data = data;
    finish_logical(&mut img);
    to_value(engine, img)
}

// ----------------------------------------------------------------- impyramid

/// Burt and Adelson (1983) generating kernel with a = 0.375.
const PYRAMID: [f64; 5] = [0.0625, 0.25, 0.375, 0.25, 0.0625];

/// Index `i` of a length-`n` signal extended by mirror symmetry with the edge
/// sample repeated (..., x1, x0 | x0, x1, ... | x_{n-1}, x_{n-1}, ...).
fn mirror(i: i64, n: usize) -> usize {
    let n = n as i64;
    let k = i.rem_euclid(2 * n);
    (if k < n { k } else { 2 * n - 1 - k }) as usize
}

/// One impyramid pass along the first (`first`) or second axis of a plane.
/// Reduce: y(p) = sum_m w(m) x(2p + m), ceil(n/2) samples. Expand:
/// y(p) = 2 sum_m w(m) x((p - m)/2) over even p - m, 2n - 1 samples.
fn pyramid_pass(
    engine: &Engine,
    src: &[f64],
    h: usize,
    w: usize,
    first: bool,
    expand: bool,
) -> Result<(Vec<f64>, usize, usize)> {
    let (n, lines) = if first { (h, w) } else { (w, h) };
    let m = if expand { 2 * n - 1 } else { n.div_ceil(2) };
    let (nh, nw) = if first { (m, w) } else { (h, m) };
    let get = |line: usize, k: usize| {
        if first {
            src[line * h + k]
        } else {
            src[k * h + line]
        }
    };
    let mut out = vec![0.; nh * nw];
    for line in 0..lines {
        poll_column(engine, line, m)?;
        for p in 0..m {
            let mut v = 0.;
            for (t, &k) in PYRAMID.iter().enumerate() {
                let t = t as i64 - 2;
                if expand {
                    let q = p as i64 - t;
                    if q.rem_euclid(2) == 0 {
                        v += 2. * k * get(line, mirror(q / 2, n));
                    }
                } else {
                    v += k * get(line, mirror(2 * p as i64 + t, n));
                }
            }
            out[if first { line * nh + p } else { p * nh + line }] = v;
        }
    }
    Ok((out, nh, nw))
}

pub(super) fn impyramid(engine: &Engine, args: &[Value]) -> Result<Value> {
    const NAME: &str = "impyramid";
    if args.len() != 2 {
        return Err("impyramid: use impyramid(A, 'reduce') or impyramid(A, 'expand')".into());
    }
    let expand = match text(engine, &args[1])
        .map(|t| t.to_ascii_lowercase())
        .as_deref()
    {
        Some("reduce") => false,
        Some("expand") => true,
        _ => return Err("impyramid: the direction must be 'reduce' or 'expand'".into()),
    };
    // Pages beyond the second dimension are filtered one by one.
    let dims = args[0].dims().into_owned();
    let pages: usize = dims[2..].iter().product();
    let flat = if dims.len() > 3 {
        args[0].with_dims(&[dims[0], dims[1], pages])?
    } else {
        args[0].clone()
    };
    let mut img = image(engine, NAME, &flat)?;
    let (h, w) = (img.h, img.w);
    let size = |n: usize| {
        if expand {
            (2 * n).saturating_sub(1)
        } else {
            n.div_ceil(2)
        }
    };
    let (oh, ow) = (size(h), size(w));
    admit(NAME, oh, ow, img.c)?;
    let mut data = Vec::new();
    if h > 0 && w > 0 {
        engine.preflight_elements((oh * ow).saturating_mul(img.c).saturating_add(oh * w))?;
        data.reserve(oh * ow * img.c);
        for k in 0..img.c {
            let (t, th, tw) = pyramid_pass(engine, img.plane(k), h, w, true, expand)?;
            let (out, _, _) = pyramid_pass(engine, &t, th, tw, false, expand)?;
            data.extend(out);
        }
    }
    img.h = oh;
    img.w = ow;
    img.data = data;
    finish_logical(&mut img);
    let mut out_dims = vec![oh, ow];
    out_dims.extend_from_slice(&dims[2..]);
    to_value(engine, img)?.with_dims(&out_dims)
}

#[cfg(test)]
mod tests {
    use super::super::tests::cancel_at;
    use super::*;

    fn is_cancelled<T>(result: Result<T>) -> bool {
        matches!(result, Err(message) if message == "Calculation cancelled")
    }

    #[test]
    fn weights_and_both_resize_passes_poll_the_cancel_flag() {
        let quiet = AtomicBool::new(false);
        let wt = weights(&quiet, 64, 32, 0.5, Method::Bicubic, true).unwrap();
        let src = vec![1.; 64 * 64];
        // Unregistered flag: both passes finish (and keep their sizes).
        assert_eq!(
            resize_rows(&quiet, &src, 64, 64, 32, &wt).unwrap().len(),
            32 * 64
        );
        assert_eq!(
            resize_cols(&quiet, &src, 64, 32, &wt).unwrap().len(),
            64 * 32
        );
        // The weights poll before their first output pixel.
        let flag = AtomicBool::new(false);
        let _weights = cancel_at(&flag, 0);
        assert!(is_cancelled(weights(
            &flag,
            64,
            32,
            0.5,
            Method::Bicubic,
            true
        )));
        // Each pass polls once per column: the fourth poll stops the 64 columns.
        let flag = AtomicBool::new(false);
        let _rows = cancel_at(&flag, 3);
        assert!(is_cancelled(resize_rows(&flag, &src, 64, 64, 32, &wt)));
        let flag = AtomicBool::new(false);
        let _cols = cancel_at(&flag, 3);
        assert!(is_cancelled(resize_cols(&flag, &src, 64, 32, &wt)));
    }
}
