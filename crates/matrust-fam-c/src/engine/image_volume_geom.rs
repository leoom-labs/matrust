//! imresize3, imrotate3 and imcrop3: resize, rotate and crop volumes.
//!
//! Behaviour follows the public function pages. imresize3 uses the kernels and
//! sample mapping of the 2-D imresize (Keys cubic a = -0.5, triangle, box,
//! Lanczos 2/3; replicated edges; kernels widened by 1/scale when an axis
//! shrinks with antialiasing). It resamples the rows, columns and planes in
//! turn. imrotate3 maps every output voxel back through the right-handed
//! rotation R(w, angle) of (x, y, z) = (column, row, plane) about the volume
//! centre. A turn about [0 0 1] therefore matches 2-D imrotate on every plane.
//! imcrop3 keeps every voxel the cuboid touches. References:
//! tool/refs/image/image_volume_geom.py (NumPy, scipy.ndimage).
use super::{Engine, Execution, Value, image_basic as basic, image_color as common};
use crate::typed_array::TypedData;
use crate::{Array, LogicalMatrix, Matrix, NumericClass, Result, TypedArray};
use basic::Kind;

/// Multiply-adds between cancellation polls.
const POLL: usize = 1 << 16;
/// Fewest kernel taps per output sample that are always allowed (as 2-D imresize).
const MIN_TAP_CAP: usize = 1 << 20;

pub fn handles(name: &str) -> bool {
    matches!(name, "imresize3" | "imrotate3" | "imcrop3")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    e.check_cancel()?;
    let value = match name {
        "imresize3" => imresize3(e, args)?,
        "imrotate3" => imrotate3(e, args)?,
        "imcrop3" => imcrop3(e, args)?,
        _ => unreachable!(),
    };
    e.check_cancel()?;
    Ok(vec![value])
}

// ------------------------------------------------------------------ volumes

/// Storage class of a numeric or logical volume.
fn class_of(name: &str, v: &Value) -> Result<Kind> {
    match v {
        Value::Matrix(_) | Value::Container(Array::Numeric(_)) => Ok(Kind::Double),
        Value::Logical(_) | Value::Container(Array::Logical(_)) => Ok(Kind::Logical),
        Value::Container(Array::Typed(t)) => Ok(Kind::Typed(t.class())),
        Value::Complex(_) | Value::Container(Array::Complex(_)) => {
            Err(format!("{name}: complex volumes are not supported"))
        }
        _ => Err(format!("{name}: V must be a numeric or logical volume")),
    }
}

/// Size of a 2-D or 3-D array as [rows cols planes].
fn shape_of(name: &str, v: &Value) -> Result<[usize; 3]> {
    let d = v.dims();
    if d.len() > 3 {
        return Err(format!(
            "{name}: V must be a 3-D volume, not a {}-D array",
            d.len()
        ));
    }
    Ok([d[0], d[1], d.get(2).copied().unwrap_or(1)])
}

/// A volume as column-major doubles.
struct Vol {
    shape: [usize; 3],
    kind: Kind,
    data: Vec<f64>,
}

fn load(e: &Engine, name: &str, v: &Value) -> Result<Vol> {
    let kind = class_of(name, v)?;
    let shape = shape_of(name, v)?;
    let n = shape.iter().try_fold(1usize, |a, &b| a.checked_mul(b));
    let n = n.ok_or_else(|| format!("{name}: volume size overflows"))?;
    common::bounded(e, name, n, 1)?;
    let data = basic::numbers(v)
        .ok_or_else(|| format!("{name}: V must be a numeric or logical volume"))?;
    Ok(Vol { shape, kind, data })
}

/// Stores doubles in `kind`: logical thresholds at 0.5, integers round half
/// away from zero and saturate, single rounds to float32.
fn store(e: &Engine, shape: [usize; 3], mut data: Vec<f64>, kind: Kind) -> Result<Value> {
    if kind == Kind::Logical {
        for v in &mut data {
            *v = f64::from(u8::from(*v > 0.5));
        }
    }
    common::store(e, &shape, data, kind)
}

/// Output size check before any output buffer is allocated.
fn admit(name: &str, shape: [usize; 3]) -> Result<()> {
    basic::admit(name, shape[0], shape[1], shape[2])
}

// ------------------------------------------------------------------ imresize3

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Method {
    Nearest,
    Linear,
    Cubic,
    Box,
    Lanczos2,
    Lanczos3,
}

/// imresize3 method names ('triangle' is the linear kernel).
fn resize_method(text: &str) -> Option<Method> {
    Some(match text.to_ascii_lowercase().as_str() {
        "nearest" => Method::Nearest,
        "linear" | "triangle" => Method::Linear,
        "cubic" => Method::Cubic,
        "box" => Method::Box,
        "lanczos2" => Method::Lanczos2,
        "lanczos3" => Method::Lanczos3,
        _ => return None,
    })
}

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

/// A kernel value and the kernel width (support at scale 1, in samples).
fn kernel(method: Method, x: f64) -> f64 {
    match method {
        Method::Nearest | Method::Box => boxed(x),
        Method::Linear => triangle(x),
        Method::Cubic => cubic(x),
        Method::Lanczos2 => lanczos(x, 2.),
        Method::Lanczos3 => lanczos(x, 3.),
    }
}
fn width(method: Method) -> f64 {
    match method {
        Method::Nearest | Method::Box => 1.,
        Method::Linear => 2.,
        Method::Cubic | Method::Lanczos2 => 4.,
        Method::Lanczos3 => 6.,
    }
}

/// Sparse resampling weights of one axis: output sample i reads input
/// indices index[start[i]..start[i+1]] (0-based) with the matching weights.
struct Weights {
    start: Vec<usize>,
    index: Vec<usize>,
    weight: Vec<f64>,
}

/// The weights of the 2-D imresize rule: output sample x (1-based) centres on
/// u = x/scale + 0.5(1 - 1/scale); shrinking with antialiasing uses the kernel
/// s k(s x) of width w/s. Edge indices are replicated, zero weights dropped
/// and each sample's weights normalised to sum 1.
fn weights(
    e: &Engine,
    name: &str,
    input: usize,
    output: usize,
    scale: f64,
    method: Method,
    antialias: bool,
) -> Result<Weights> {
    let widen = antialias && scale < 1.;
    let span = if widen {
        width(method) / scale
    } else {
        width(method)
    };
    // The tap count is bounded before any cast or allocation.
    let cap = input.saturating_mul(4).saturating_add(8).max(MIN_TAP_CAP);
    let taps = span.ceil() + 2.;
    if taps.is_nan() || taps > cap as f64 {
        return Err(format!(
            "{name}: the scale is too small to antialias (the kernel would span more than {cap} samples); use 'Antialiasing', false"
        ));
    }
    let taps = taps as usize;
    common::bounded(e, name, output.saturating_mul(taps), 2)?;
    let mut w = Weights {
        start: Vec::with_capacity(output + 1),
        index: Vec::with_capacity(output.saturating_mul(taps.min(8))),
        weight: Vec::with_capacity(output.saturating_mul(taps.min(8))),
    };
    w.start.push(0);
    let mut work = 0usize;
    for x in 1..=output {
        work += taps;
        if work >= POLL {
            work = 0;
            basic::cancelled(&e.cancel)?;
        }
        let u = x as f64 / scale + 0.5 * (1. - 1. / scale);
        let left = (u - span / 2.).floor();
        let first = w.index.len();
        if left >= input as f64 || left + (taps - 1) as f64 <= 1. {
            // A kernel wholly past one edge reads only the replicated edge sample.
            w.index
                .push(if left >= input as f64 { input - 1 } else { 0 });
            w.weight.push(1.);
        } else {
            let left = left as i64;
            let mut sum = 0.;
            for j in 0..taps as i64 {
                let at = left + j;
                let d = u - at as f64;
                let k = if widen {
                    scale * kernel(method, scale * d)
                } else {
                    kernel(method, d)
                };
                if k != 0. {
                    w.index.push((at.clamp(1, input as i64) - 1) as usize);
                    w.weight.push(k);
                    sum += k;
                }
            }
            if sum != 0. {
                for k in &mut w.weight[first..] {
                    *k /= sum;
                }
            }
        }
        w.start.push(w.index.len());
    }
    Ok(w)
}

/// Resamples `axis` of a column-major volume: out[.., i, ..] is the weighted
/// sum of the input lines its taps name.
fn resample(
    e: &Engine,
    src: &[f64],
    shape: [usize; 3],
    axis: usize,
    w: &Weights,
) -> Result<Vec<f64>> {
    let output = w.start.len() - 1;
    let inner: usize = shape[..axis].iter().product();
    let n = shape[axis];
    let outer: usize = shape[axis + 1..].iter().product();
    let mut out = vec![0.; inner * output * outer];
    let mut work = 0usize;
    for o in 0..outer {
        let s = &src[o * inner * n..(o + 1) * inner * n];
        let d = &mut out[o * inner * output..(o + 1) * inner * output];
        for (i, dst) in d.chunks_mut(inner.max(1)).enumerate() {
            let taps = w.start[i]..w.start[i + 1];
            work += inner * taps.len();
            if work >= POLL {
                work = 0;
                basic::cancelled(&e.cancel)?;
            }
            for (&k, &v) in w.index[taps.clone()].iter().zip(&w.weight[taps]) {
                for (a, b) in dst.iter_mut().zip(&s[k * inner..(k + 1) * inner]) {
                    *a += v * b;
                }
            }
        }
    }
    Ok(out)
}

/// One positive finite scale (all axes) or three.
fn scales(v: &[f64]) -> Option<[f64; 3]> {
    let ok = |s: f64| s.is_finite() && s > 0.;
    match *v {
        [s] if ok(s) => Some([s; 3]),
        [a, b, c] if ok(a) && ok(b) && ok(c) => Some([a, b, c]),
        _ => None,
    }
}

/// An output size [rows cols planes] of positive integers; one or two entries may be NaN.
fn out_size(v: &[f64]) -> Result<[f64; 3]> {
    let [r, c, p] = *v else {
        return Err("imresize3: the output size must be a [rows cols planes] vector".into());
    };
    let size = [r, c, p];
    if size.iter().all(|x| x.is_nan()) {
        return Err("imresize3: at least one entry of the output size must be a number".into());
    }
    let valid = |x: f64| x.is_nan() || (x.is_finite() && x >= 1. && x.fract() == 0.);
    if !size.iter().all(|&x| valid(x)) {
        return Err(
            "imresize3: the output size must hold positive integers (NaN entries keep the aspect ratio)"
                .into(),
        );
    }
    Ok(size)
}

/// A whole number of samples from a positive finite count.
fn count(name: &str, x: f64) -> Result<usize> {
    if !(x.is_finite() && x <= crate::matrix::MAX_ELEMENTS as f64) {
        return Err(format!(
            "{name}: the output exceeds the {}-element limit",
            crate::matrix::MAX_ELEMENTS
        ));
    }
    Ok(x as usize)
}

fn imresize3(e: &Engine, args: &[Value]) -> Result<Value> {
    const NAME: &str = "imresize3";
    if args.len() < 2 {
        return Err(
            "imresize3: not enough input arguments (imresize3(V, scale) or imresize3(V, [rows cols planes]))"
                .into(),
        );
    }
    class_of(NAME, &args[0])?;
    let shape = shape_of(NAME, &args[0])?;
    if shape.contains(&0) {
        return Err("imresize3: the volume must not be empty".into());
    }
    let mut rest = &args[1..];
    let mut scale = None;
    let mut size = None;
    if let Some(v) = basic::numbers(&rest[0]) {
        match v.len() {
            1 => {
                scale = Some(
                    scales(&v).ok_or("imresize3: the scale must be a positive finite number")?,
                )
            }
            3 => size = Some(out_size(&v)?),
            _ => {
                return Err(
                    "imresize3: the second argument must be a scale or a [rows cols planes] size"
                        .into(),
                );
            }
        }
        rest = &rest[1..];
    }
    let mut method = Method::Cubic;
    let mut antialias = None;
    while let Some(first) = rest.first() {
        let key = basic::text(e, first)
            .ok_or("imresize3: options must be method names or name-value pairs")?;
        if let Some(m) = resize_method(&key) {
            method = m;
            rest = &rest[1..];
            continue;
        }
        let lower = key.to_ascii_lowercase();
        if !matches!(
            lower.as_str(),
            "method" | "antialiasing" | "scale" | "outputsize"
        ) {
            return Err(format!(
                "imresize3: unknown method or option '{key}' (methods nearest, linear, cubic, box, triangle, lanczos2, lanczos3; options Method, Antialiasing, OutputSize, Scale)"
            ));
        }
        let value = rest
            .get(1)
            .ok_or_else(|| format!("imresize3: the option '{key}' needs a value"))?;
        match lower.as_str() {
            "method" => {
                let m = basic::text(e, value).ok_or("imresize3: Method must be a method name")?;
                method = resize_method(&m).ok_or_else(|| {
                    format!(
                        "imresize3: unknown method '{m}' (use nearest, linear, cubic, box, triangle, lanczos2 or lanczos3)"
                    )
                })?;
            }
            "antialiasing" => {
                let v = basic::numbers(value)
                    .filter(|v| v.len() == 1 && (v[0] == 0. || v[0] == 1.))
                    .ok_or("imresize3: Antialiasing must be true or false")?;
                antialias = Some(v[0] != 0.);
            }
            "scale" => {
                scale = Some(basic::numbers(value).as_deref().and_then(scales).ok_or(
                    "imresize3: Scale must be a positive number or a 3-element vector of positive numbers",
                )?);
            }
            "outputsize" => {
                let v = basic::numbers(value)
                    .ok_or("imresize3: OutputSize must be a [rows cols planes] vector")?;
                size = Some(out_size(&v)?);
            }
            _ => unreachable!(),
        }
        rest = &rest[2..];
    }
    // The page's default: antialiasing for every method except 'nearest'.
    let antialias = antialias.unwrap_or(method != Method::Nearest);
    let n = shape.map(|k| k as f64);
    let (out, ks) = match (size, scale) {
        (Some(sz), _) => {
            // NaN entries take the ratio of the first given entry.
            let given = (0..3).find(|&k| !sz[k].is_nan()).unwrap_or(0);
            let ratio = sz[given] / n[given];
            let mut out = [0usize; 3];
            for (k, o) in out.iter_mut().enumerate() {
                let v = if sz[k].is_nan() {
                    (ratio * n[k]).ceil()
                } else {
                    sz[k]
                };
                *o = count(NAME, v)?;
            }
            // An explicit output size takes precedence over any scale.
            let ks = [0, 1, 2].map(|k| out[k] as f64 / n[k]);
            (out, ks)
        }
        (None, Some(sc)) => {
            let mut out = [0usize; 3];
            for (k, o) in out.iter_mut().enumerate() {
                *o = count(NAME, (sc[k] * n[k]).ceil())?;
            }
            (out, sc)
        }
        (None, None) => {
            return Err(
                "imresize3: give a scale or an output size (or 'Scale' / 'OutputSize')".into(),
            );
        }
    };
    admit(NAME, out)?;
    // Only axes that change are resampled, the smallest scale first (least work).
    let mut axes: Vec<usize> = (0..3)
        .filter(|&k| out[k] != shape[k] || ks[k] != 1.)
        .collect();
    if axes.is_empty() {
        return Ok(args[0].clone());
    }
    if method == Method::Nearest
        && (!antialias || ks.iter().all(|&s| s >= 1.))
        && let Value::Container(Array::Typed(t)) = &args[0]
    {
        let mut idx: [Vec<usize>; 3] = Default::default();
        for k in 0..3 {
            if out[k] == shape[k] && ks[k] == 1. {
                idx[k] = (0..shape[k]).collect();
            } else {
                let w = weights(e, NAME, shape[k], out[k], ks[k], method, antialias)?;
                debug_assert_eq!(w.index.len(), out[k]);
                idx[k] = w.index;
            }
        }
        let total = out[0] * out[1] * out[2];
        common::bounded(e, NAME, total, 2)?;
        e.preflight_elements(total)?;
        let mut positions = Vec::with_capacity(total);
        for (pi, &p) in idx[2].iter().enumerate() {
            for (ci, &c) in idx[1].iter().enumerate() {
                basic::poll_column(e, pi * out[1] + ci, out[0])?;
                let base = (p * shape[1] + c) * shape[0];
                positions.extend(idx[0].iter().map(|&r| base + r));
            }
        }
        return Ok(Value::Container(Array::Typed(
            t.select_with_cancel(out[0], out[1] * out[2], &positions, &e.cancel)?
                .with_dims(&out)?,
        )));
    }
    axes.sort_by(|&a, &b| ks[a].total_cmp(&ks[b]));
    let vol = load(e, NAME, &args[0])?;
    let mut data = vol.data;
    let mut cur = vol.shape;
    for axis in axes {
        let w = weights(e, NAME, cur[axis], out[axis], ks[axis], method, antialias)?;
        let mut next = cur;
        next[axis] = out[axis];
        let len = next.iter().product::<usize>();
        // Input and output of the pass coexist.
        common::bounded(e, NAME, len.saturating_add(data.len()), 1)?;
        e.preflight_elements(len)?;
        data = resample(e, &data, cur, axis, &w)?;
        cur = next;
    }
    store(e, cur, data, vol.kind)
}

// ------------------------------------------------------------------ imrotate3

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Interp {
    Nearest,
    Linear,
    Cubic,
}

/// Right-handed rotation by `deg` degrees about `w`, in (x, y, z) order.
/// Quarter turns use exact sines and cosines.
fn rotation(w: [f64; 3], deg: f64) -> [[f64; 3]; 3] {
    let largest = w.iter().fold(0.0_f64, |a, v| a.max(v.abs()));
    let unit = w.map(|v| v / largest);
    let norm = (unit[0] * unit[0] + unit[1] * unit[1] + unit[2] * unit[2]).sqrt();
    let [x, y, z] = unit.map(|v| v / norm);
    let deg = deg % 360.;
    let (c, s) = if deg % 90. == 0. {
        [(1., 0.), (0., 1.), (-1., 0.), (0., -1.)][((deg / 90.) as i64).rem_euclid(4) as usize]
    } else {
        let t = deg.to_radians();
        (libm::cos(t), libm::sin(t))
    };
    let t = 1. - c;
    [
        [c + t * x * x, t * x * y - s * z, t * x * z + s * y],
        [t * x * y + s * z, c + t * y * y, t * y * z - s * x],
        [t * x * z - s * y, t * y * z + s * x, c + t * z * z],
    ]
}

/// Taps of one axis at 1-based coordinate `p`: (index, weight) pairs with
/// nonzero weight. Returns how many were written.
fn axis_taps(p: f64, method: Interp, taps: &mut [(i64, f64); 4]) -> usize {
    match method {
        Interp::Nearest => {
            taps[0] = (p.round() as i64, 1.);
            1
        }
        Interp::Linear => {
            let b = p.floor();
            let f = p - b;
            let b = b as i64;
            taps[0] = (b, 1. - f);
            if f == 0. {
                1
            } else {
                taps[1] = (b + 1, f);
                2
            }
        }
        Interp::Cubic => {
            let b = p.floor();
            let f = p - b;
            let b = b as i64;
            let mut n = 0;
            for (j, w) in [cubic(f + 1.), cubic(f), cubic(1. - f), cubic(2. - f)]
                .into_iter()
                .enumerate()
            {
                if w != 0. {
                    taps[n] = (b - 1 + j as i64, w);
                    n += 1;
                }
            }
            n
        }
    }
}

/// One sample at 1-based (row, column, plane); outside taps read `fill`.
fn sample(vol: &[f64], shape: [usize; 3], p: [f64; 3], method: Interp, fill: f64) -> f64 {
    // Points well outside read the fill value directly.
    if p.iter()
        .zip(shape)
        .any(|(&x, n)| x.is_nan() || x <= -2. || x >= n as f64 + 3.)
    {
        return fill;
    }
    let mut t = [[(0i64, 0f64); 4]; 3];
    let [nr, nc, np] = [
        axis_taps(p[0], method, &mut t[0]),
        axis_taps(p[1], method, &mut t[1]),
        axis_taps(p[2], method, &mut t[2]),
    ];
    let inside = |i: i64, n: usize| i >= 1 && i <= n as i64;
    let mut sum = 0.;
    for &(z, wz) in &t[2][..np] {
        let mut plane = 0.;
        for &(x, wx) in &t[1][..nc] {
            let mut line = 0.;
            for &(y, wy) in &t[0][..nr] {
                let v = if inside(y, shape[0]) && inside(x, shape[1]) && inside(z, shape[2]) {
                    vol[((z as usize - 1) * shape[1] + x as usize - 1) * shape[0] + y as usize - 1]
                } else {
                    fill
                };
                line += wy * v;
            }
            plane += wx * line;
        }
        sum += wz * plane;
    }
    sum
}

/// Nearest 0-based linear voxel index for 1-based `(row, col, plane)`, or `None` if outside.
fn nearest_index(shape: [usize; 3], p: [f64; 3]) -> Option<usize> {
    if p.iter()
        .zip(shape)
        .any(|(&x, n)| x.is_nan() || x <= -2. || x >= n as f64 + 3.)
    {
        return None;
    }
    let [y, x, z] = [
        p[0].round() as i64,
        p[1].round() as i64,
        p[2].round() as i64,
    ];
    let inside = |i: i64, n: usize| i >= 1 && i <= n as i64;
    if inside(y, shape[0]) && inside(x, shape[1]) && inside(z, shape[2]) {
        Some(((z as usize - 1) * shape[1] + x as usize - 1) * shape[0] + y as usize - 1)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn rotate_nearest_slice<T: Copy>(
    e: &Engine,
    src: &[T],
    shape: [usize; 3],
    out: [usize; 3],
    m: [[f64; 3]; 3],
    ci: [f64; 3],
    co: [f64; 3],
    fill: T,
) -> Result<Vec<T>> {
    let mut data = Vec::with_capacity(out[0] * out[1] * out[2]);
    for z in 1..=out[2] {
        let dz = z as f64 - co[2];
        for x in 1..=out[1] {
            basic::poll_column(e, (z - 1) * out[1] + x - 1, out[0])?;
            let dx = x as f64 - co[0];
            for y in 1..=out[0] {
                let dy = y as f64 - co[1];
                let d = [dx, dy, dz];
                let at = |i: usize| ci[i] + m[i][0] * d[0] + m[i][1] * d[1] + m[i][2] * d[2];
                let (px, py, pz) = (at(0), at(1), at(2));
                data.push(nearest_index(shape, [py, px, pz]).map_or(fill, |i| src[i]));
            }
        }
    }
    Ok(data)
}

#[allow(clippy::too_many_arguments)]
fn rotate_nearest_typed(
    e: &Engine,
    t: &TypedArray,
    shape: [usize; 3],
    out: [usize; 3],
    m: [[f64; 3]; 3],
    ci: [f64; 3],
    co: [f64; 3],
    fill_arg: Option<&Value>,
    fill_f64: f64,
) -> Result<Value> {
    let class = t.class();
    let fill_int = match fill_arg {
        Some(Value::Container(Array::Typed(ft))) if ft.is_integer() => class.saturate(ft.int(0)),
        _ => class.from_f64(fill_f64),
    };
    macro_rules! run {
        ($variant:ident, $src:expr, $fill:expr) => {
            TypedData::$variant(rotate_nearest_slice(e, $src, shape, out, m, ci, co, $fill)?.into())
        };
    }
    let data = match t.data() {
        TypedData::Int8(s) => run!(Int8, s, fill_int as i8),
        TypedData::Uint8(s) => run!(Uint8, s, fill_int as u8),
        TypedData::Int16(s) => run!(Int16, s, fill_int as i16),
        TypedData::Uint16(s) => run!(Uint16, s, fill_int as u16),
        TypedData::Int32(s) => run!(Int32, s, fill_int as i32),
        TypedData::Uint32(s) => run!(Uint32, s, fill_int as u32),
        TypedData::Int64(s) => run!(Int64, s, fill_int as i64),
        TypedData::Uint64(s) => run!(Uint64, s, fill_int as u64),
        TypedData::Single(s) => run!(Single, s, fill_f64 as f32),
    };
    Ok(Value::Container(Array::Typed(
        TypedArray::checked(out[0], out[1] * out[2], data)?.with_dims(&out)?,
    )))
}

/// The fill value in the volume's class.
fn class_fill(fill: f64, kind: Kind) -> f64 {
    match kind {
        Kind::Double => fill,
        Kind::Logical => f64::from(u8::from(fill != 0. && !fill.is_nan())),
        Kind::Typed(NumericClass::Single) => f64::from(fill as f32),
        Kind::Typed(c) => {
            if fill.is_nan() {
                0.
            } else {
                fill.round().clamp(c.min() as f64, c.max() as f64)
            }
        }
    }
}

fn imrotate3(e: &Engine, args: &[Value]) -> Result<Value> {
    const NAME: &str = "imrotate3";
    if args.len() < 3 {
        return Err("imrotate3: not enough input arguments (imrotate3(V, angle, w))".into());
    }
    class_of(NAME, &args[0])?;
    let shape = shape_of(NAME, &args[0])?;
    if shape.contains(&0) {
        return Err("imrotate3: the volume must not be empty".into());
    }
    let angle = basic::numbers(&args[1])
        .filter(|v| v.len() == 1 && v[0].is_finite())
        .ok_or("imrotate3: the angle must be a finite real scalar (degrees)")?[0];
    let w = basic::numbers(&args[2])
        .filter(|v| v.len() == 3 && v.iter().all(|x| x.is_finite()) && v.iter().any(|&x| x != 0.))
        .ok_or(
            "imrotate3: the rotation axis w must be a nonzero finite 3-element vector [x y z]",
        )?;
    let mut method = Interp::Nearest;
    let mut crop = false;
    let mut fill = 0.;
    let mut fill_arg: Option<&Value> = None;
    let mut rest = &args[3..];
    while let Some(first) = rest.first() {
        let key = basic::text(e, first).ok_or("imrotate3: options must be text")?;
        match key.to_ascii_lowercase().as_str() {
            "nearest" => method = Interp::Nearest,
            "linear" => method = Interp::Linear,
            "cubic" => method = Interp::Cubic,
            "loose" => crop = false,
            "crop" => crop = true,
            "fillvalues" => {
                let value = rest
                    .get(1)
                    .ok_or("imrotate3: the option 'FillValues' needs a value")?;
                fill = basic::numbers(value)
                    .filter(|v| v.len() == 1)
                    .ok_or("imrotate3: FillValues must be a numeric scalar")?[0];
                fill_arg = Some(value);
                rest = &rest[2..];
                continue;
            }
            _ => {
                return Err(format!(
                    "imrotate3: unknown option '{key}' (methods nearest, linear, cubic; boxes loose, crop; 'FillValues')"
                ));
            }
        }
        rest = &rest[1..];
    }
    // m maps output offsets to input offsets, (x, y, z) = (column, row, plane).
    let m = rotation([w[0], w[1], w[2]], angle);
    let n = [shape[1] as f64, shape[0] as f64, shape[2] as f64];
    let out = if crop {
        shape
    } else {
        // The rotated voxel-edge box, rounded up (a tolerance keeps exact
        // sizes from gaining a voxel through rounding noise).
        let ext = |i: usize| -> Result<usize> {
            let x = (0..3).map(|j| m[j][i].abs() * n[j]).sum::<f64>();
            count(NAME, (x - 1e-9).ceil().max(1.))
        };
        [ext(1)?, ext(0)?, ext(2)?]
    };
    admit(NAME, out)?;
    let total = out[0] * out[1] * out[2];
    e.preflight_elements(total)?;
    let centre = |s: [usize; 3]| {
        [
            (s[1] as f64 + 1.) / 2.,
            (s[0] as f64 + 1.) / 2.,
            (s[2] as f64 + 1.) / 2.,
        ]
    };
    let (ci, co) = (centre(shape), centre(out));
    if method == Interp::Nearest
        && let Value::Container(Array::Typed(t)) = &args[0]
    {
        common::bounded(e, NAME, total, 1)?;
        return rotate_nearest_typed(e, t, shape, out, m, ci, co, fill_arg, fill);
    }
    let vol = load(e, NAME, &args[0])?;
    let fill = class_fill(fill, vol.kind);
    let mut data = Vec::with_capacity(total);
    for z in 1..=out[2] {
        let dz = z as f64 - co[2];
        for x in 1..=out[1] {
            basic::poll_column(e, (z - 1) * out[1] + x - 1, out[0])?;
            let dx = x as f64 - co[0];
            for y in 1..=out[0] {
                let dy = y as f64 - co[1];
                let d = [dx, dy, dz];
                let at = |i: usize| ci[i] + m[i][0] * d[0] + m[i][1] * d[1] + m[i][2] * d[2];
                let (px, py, pz) = (at(0), at(1), at(2));
                data.push(sample(&vol.data, shape, [py, px, pz], method, fill));
            }
        }
    }
    store(e, out, data, vol.kind)
}

// -------------------------------------------------------------------- imcrop3

fn imcrop3(e: &Engine, args: &[Value]) -> Result<Value> {
    const NAME: &str = "imcrop3";
    const WINDOW: &str = "imcrop3: the crop window must be a 6-element numeric vector [xmin ymin zmin width height depth] (images.roi.Cuboid objects are not supported)";
    if args.len() != 2 {
        return Err(
            "imcrop3: use imcrop3(V, cuboid) with cuboid = [xmin ymin zmin width height depth]"
                .into(),
        );
    }
    class_of(NAME, &args[0])?;
    let shape = shape_of(NAME, &args[0])?;
    let c = basic::numbers(&args[1])
        .filter(|c| c.len() == 6 && c.iter().all(|v| v.is_finite()))
        .ok_or(WINDOW)?;
    if c[3] < 0. || c[4] < 0. || c[5] < 0. {
        return Err("imcrop3: the cuboid width, height and depth must not be negative".into());
    }
    // Voxel k covers [k-0.5, k+0.5]: keep every voxel the cuboid overlaps,
    // clipped to the volume. x runs along columns, y rows, z planes.
    let range = |lo: f64, len: f64, n: usize| -> (usize, usize) {
        let first = ((lo - 0.5).floor() + 1.).max(1.);
        let last = ((lo + len + 0.5).ceil() - 1.).min(n as f64);
        if last >= first {
            (first as usize - 1, (last - first) as usize + 1)
        } else {
            (0, 0)
        }
    };
    let (r0, nr) = range(c[1], c[4], shape[0]);
    let (c0, nc) = range(c[0], c[3], shape[1]);
    let (p0, np) = range(c[2], c[5], shape[2]);
    let out = [nr, nc, np];
    let total = nr * nc * np;
    common::bounded(e, NAME, total, 2)?;
    let mut positions = Vec::with_capacity(total);
    for p in p0..p0 + np {
        basic::poll_column(e, p, nr * nc)?;
        for col in c0..c0 + nc {
            let start = (p * shape[1] + col) * shape[0] + r0;
            positions.extend(start..start + nr);
        }
    }
    let (rows, cols) = (nr, nc * np);
    // Values are copied in their own class (no double round trip).
    Ok(match &args[0] {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => {
            let d = m.data();
            Value::Matrix(
                Matrix::from_column_vec(rows, cols, positions.iter().map(|&i| d[i]).collect())?
                    .with_dims(&out)?,
            )
        }
        Value::Logical(l) | Value::Container(Array::Logical(l)) => {
            let d = l.data();
            Value::Logical(
                LogicalMatrix::from_column_vec(
                    rows,
                    cols,
                    positions.iter().map(|&i| d[i]).collect(),
                    &e.cancel,
                )?
                .with_dims(&out)?,
            )
        }
        Value::Container(Array::Typed(t)) => Value::Container(Array::Typed(
            t.select_with_cancel(rows, cols, &positions, &e.cancel)?
                .with_dims(&out)?,
        )),
        _ => return Err(format!("{NAME}: V must be a numeric or logical volume")),
    })
}
