//! imregdemons: non-rigid registration of two grayscale images or volumes by
//! Thirion's demons. Arguments, defaults and outputs follow the public
//! MathWorks imregdemons reference page; the algorithm is written from the
//! papers. No MathWorks code.
//!
//! - J.-P. Thirion, "Image matching as a diffusion process: an analogy with
//!   Maxwell's demons", Medical Image Analysis 2(3), 1998 (the force, eq. 4).
//! - T. Vercauteren, X. Pennec, A. Perchant, N. Ayache, "Diffeomorphic
//!   demons: efficient non-parametric image registration", NeuroImage 45
//!   (2009) S61-S72 (Algorithm 1, the additive demons, with eq. 4).
//!
//! The field s maps a fixed-grid point p to the moving-image point p + s(p):
//! the registered image is M(p + s(p)), the inverse mapping imwarp(moving, D)
//! uses, with D(:,:,1) the x (column) and D(:,:,2) the y (row) part (and
//! D(:,:,:,3) the z (plane) part of a volume). One iteration:
//!
//! 1. Mw(p) = M(p + s(p)) by linear interpolation;
//! 2. u(p) = (F - Mw) grad F / (|grad F|^2 + (F - Mw)^2), Thirion's force
//!    from the fixed-image gradient (Vercauteren's eq. 4 with J = -grad F and
//!    sigma_x = 1, so a step is at most half a pixel); u = 0 where the
//!    denominator is 0 (flat and already equal);
//! 3. s = G * (s + u): the accumulated field is smoothed by a Gaussian of
//!    standard deviation AccumulatedFieldSmoothing (diffusion-like
//!    regularisation; there is no fluid-like smoothing of u).
//!
//! Choices the reference page and the papers leave open:
//! - intensities are used as stored (no rescaling): the force does not change
//!   when both images are multiplied by one factor;
//! - gradient: central differences, one-sided at the border, unit spacing at
//!   every level;
//! - a point p + s(p) outside the voxel-centre hull of the moving image
//!   ([1, n] per axis, 1e-9 snap: imwarp's rule) gets no force; in the result
//!   such voxels are 0, as in imwarp(moving, D);
//! - Gaussian: imgaussfilt's (samples at |x| <= ceil(2 sigma), normalised,
//!   separable, border replicated), run by its filter (`filter_image`);
//! - pyramid: each level halves every axis with the [1 3 3 1]/8 filter over
//!   pixel pairs (imregister's: coarse pixel i covers fine pixels 2i and
//!   2i+1, an odd last pixel repeats the edge), sizes ceil(n / 2); every axis
//!   keeps at least 2 pixels at the coarsest level; the field goes to the
//!   next finer level by linear interpolation at the fine pixel centres
//!   (coarse coordinate j/2 - 1/4, clamped to the grid) and is doubled;
//! - iterations: a scalar N runs at every level; a vector gives the levels
//!   coarsest first and, without PyramidLevels, also their number; every
//!   level runs all its iterations (no convergence test).
//!
//! The loops run on the calling thread (the Gaussian filter uses the worker
//! pool above its own measured threshold) and poll the cancel flag.
use super::super::image_basic::{
    self, Img, Kind as ImageKind,
    filters::{self, Boundary},
};
use super::geo_of;
use crate::engine::{Engine, Value};
use crate::{Array, Matrix, NumericClass, Result};
use std::sync::atomic::AtomicBool;

const WHO: &str = "imregdemons";

const USAGE: &str = "imregdemons: expected [D, movingReg] = imregdemons(moving, fixed) or imregdemons(moving, fixed, N), then name-value pairs 'AccumulatedFieldSmoothing', 'PyramidLevels', 'DisplayWaitbar'";

const OPTIONS: [&str; 3] = [
    "AccumulatedFieldSmoothing",
    "PyramidLevels",
    "DisplayWaitbar",
];

const DEFAULT_ITERATIONS: usize = 100;
const DEFAULT_LEVELS: usize = 3;
/// Most iterations per pyramid level.
const MAX_ITERATIONS: f64 = 1e6;
/// Largest AccumulatedFieldSmoothing (a 4001-tap kernel).
const MAX_SIGMA: f64 = 1000.;
/// Distance in pixels within which a sample point snaps onto the hull
/// (imwarp's).
const SNAP: f64 = 1e-9;
/// Voxels per cancellation poll of the force loop.
const BLOCK: usize = 1 << 14;

/// Rows, columns, planes (1 for an image).
type Dims = [usize; 3];

fn count(d: Dims) -> usize {
    d[0] * d[1] * d[2]
}

fn size_text(d: Dims) -> String {
    if d[2] == 1 {
        format!("{}-by-{}", d[0], d[1])
    } else {
        format!("{}-by-{}-by-{}", d[0], d[1], d[2])
    }
}

/// Element step along an axis of a column-major array.
fn stride(d: Dims, axis: usize) -> usize {
    [1, d[0], d[0] * d[1]][axis]
}

/// The image axes: rows and columns, and planes for a volume.
fn axes(d: Dims) -> std::ops::Range<usize> {
    0..if d[2] > 1 { 3 } else { 2 }
}

fn class_name(e: &Engine, v: &Value) -> String {
    match geo_of(e, v) {
        Some(g) => g.class().into(),
        None => v
            .clone()
            .array(&e.cancel)
            .map(|a| a.class().to_owned())
            .unwrap_or_else(|_| "unknown".into()),
    }
}

/// `moving` or `fixed`: a real, finite, non-empty 2-D or 3-D array of one of
/// the documented classes.
fn input(e: &Engine, what: &str, v: &Value) -> Result<Img> {
    const CLASSES: &str = "single, double, int8, int16, int32, uint8, uint16, uint32 or logical";
    let complex = matches!(v, Value::Complex(_) | Value::Container(Array::Complex(_)));
    let numeric = matches!(
        v,
        Value::Matrix(_)
            | Value::Logical(_)
            | Value::Container(Array::Numeric(_) | Array::Logical(_) | Array::Typed(_))
    );
    if complex {
        return Err(format!("{WHO}: {what} must be real, not complex"));
    }
    if !numeric || geo_of(e, v).is_some() {
        return Err(format!(
            "{WHO}: {what} must be a grayscale image or volume of class {CLASSES}, not {}",
            class_name(e, v)
        ));
    }
    let dims = v.dims();
    if dims.len() > 3 {
        return Err(format!(
            "{WHO}: {what} must be a 2-D or 3-D grayscale image, not a {}-D array",
            dims.len()
        ));
    }
    let img = image_basic::image(e, WHO, v)?;
    if matches!(
        img.kind,
        ImageKind::Typed(NumericClass::Int64 | NumericClass::Uint64)
    ) {
        return Err(format!(
            "{WHO}: {what} must be of class {CLASSES}, not {}",
            class_name(e, v)
        ));
    }
    if img.data.is_empty() {
        return Err(format!("{WHO}: {what} must not be empty"));
    }
    if img.data.iter().any(|x| !x.is_finite()) {
        return Err(format!(
            "{WHO}: {what} must be finite (it has NaN or Inf values)"
        ));
    }
    Ok(img)
}

/// A parameter name: exact or a unique prefix, any case.
fn option(name: &str) -> Result<&'static str> {
    if let Some(found) = OPTIONS.iter().find(|o| o.eq_ignore_ascii_case(name)) {
        return Ok(found);
    }
    let lower = name.to_ascii_lowercase();
    let matches: Vec<_> = OPTIONS
        .iter()
        .filter(|o| !lower.is_empty() && o.to_ascii_lowercase().starts_with(&lower))
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        _ => Err(format!(
            "{WHO}: unknown parameter '{name}' (expected 'AccumulatedFieldSmoothing', 'PyramidLevels' or 'DisplayWaitbar')"
        )),
    }
}

/// The values of a real numeric (not logical, not text) argument.
fn numeric(v: &Value) -> Option<Vec<f64>> {
    match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => Some(m.data().to_vec()),
        Value::Container(Array::Typed(t)) => t.to_f64_vec().ok(),
        _ => None,
    }
}

/// N: the iterations, one count or one per pyramid level.
fn iterations(v: &Value) -> Result<Vec<usize>> {
    let dims = v.dims();
    let vector = dims.len() == 2 && (dims[0] == 1 || dims[1] == 1);
    let integer = |x: &f64| x.is_finite() && *x >= 1. && x.fract() == 0. && *x <= MAX_ITERATIONS;
    numeric(v)
        .filter(|n| vector && !n.is_empty() && n.iter().all(integer))
        .map(|n| n.into_iter().map(|x| x as usize).collect())
        .ok_or_else(|| {
            format!(
                "{WHO}: N must be a positive integer or a vector of positive integers (one per pyramid level, coarsest first), each at most {MAX_ITERATIONS}"
            )
        })
}

/// What the arguments after `moving` and `fixed` say.
struct Settings {
    /// Iterations per level, coarsest first.
    iterations: Vec<usize>,
    sigma: f64,
}

fn settings(e: &Engine, args: &[Value]) -> Result<Settings> {
    let mut rest = args;
    let mut counts: Option<Vec<usize>> = None;
    if let Some(first) = rest.first()
        && image_basic::text(e, first).is_none()
    {
        counts = Some(iterations(first)?);
        rest = &rest[1..];
    }
    let mut sigma = 1.;
    let mut levels: Option<usize> = None;
    while let Some(first) = rest.first() {
        let key = image_basic::text(e, first).ok_or_else(|| {
            format!(
                "{WHO}: expected a parameter name ('AccumulatedFieldSmoothing', 'PyramidLevels' or 'DisplayWaitbar'), not a {} input",
                class_name(e, first)
            )
        })?;
        let name = option(&key)?;
        let value = rest
            .get(1)
            .ok_or_else(|| format!("{WHO}: the parameter '{name}' needs a value"))?;
        match name {
            "AccumulatedFieldSmoothing" => {
                sigma = numeric(value)
                    .filter(|v| v.len() == 1 && v[0] > 0. && v[0] <= MAX_SIGMA)
                    .ok_or_else(|| {
                        format!(
                            "{WHO}: AccumulatedFieldSmoothing must be a positive number (the standard deviation of the Gaussian in pixels, at most {MAX_SIGMA})"
                        )
                    })?[0];
            }
            "PyramidLevels" => {
                let v = numeric(value)
                    .filter(|v| {
                        v.len() == 1 && v[0] >= 1. && v[0].fract() == 0. && v[0].is_finite()
                    })
                    .ok_or_else(|| format!("{WHO}: PyramidLevels must be a positive integer"))?;
                levels = Some(v[0].min(1e6) as usize);
            }
            _ => {
                // No waitbar is shown; the flag is checked and otherwise unused.
                image_basic::numbers(value)
                    .filter(|v| v.len() == 1 && (v[0] == 0. || v[0] == 1.))
                    .ok_or_else(|| {
                        format!("{WHO}: DisplayWaitbar must be a logical scalar (true or false)")
                    })?;
            }
        }
        rest = &rest[2..];
    }
    let iterations = match (counts, levels) {
        (None, levels) => vec![DEFAULT_ITERATIONS; levels.unwrap_or(DEFAULT_LEVELS)],
        (Some(n), None) if n.len() == 1 => vec![n[0]; DEFAULT_LEVELS],
        (Some(n), Some(levels)) if n.len() == 1 => vec![n[0]; levels],
        (Some(n), None) => n,
        (Some(n), Some(levels)) if n.len() == levels => n,
        (Some(n), Some(levels)) => {
            return Err(format!(
                "{WHO}: N has {} elements but PyramidLevels is {levels}; a vector N needs one iteration count per pyramid level",
                n.len()
            ));
        }
    };
    Ok(Settings { iterations, sigma })
}

/// The sizes of the pyramid levels, full size first: every image axis halves
/// (ceil) per level and keeps at least 2 pixels.
fn level_sizes(full: Dims, levels: usize) -> Result<Vec<Dims>> {
    let fits = |d: Dims| axes(full).all(|a| d[a] >= 2);
    if !fits(full) {
        return Err(format!(
            "{WHO}: the images need at least 2 pixels in every dimension; they are {}",
            size_text(full)
        ));
    }
    let mut sizes = vec![full];
    for _ in 1..levels {
        let mut next = sizes[sizes.len() - 1];
        for a in axes(full) {
            next[a] = next[a].div_ceil(2);
        }
        if !fits(next) {
            let need = u32::try_from(levels - 1)
                .ok()
                .and_then(|s| 1usize.checked_shl(s))
                .map_or("more".into(), |v| (v + 1).to_string());
            let rgb = if full[2] == 3 {
                "; an M-by-N-by-3 array is a volume of 3 planes here, not an RGB image (convert it with rgb2gray)"
            } else {
                ""
            };
            return Err(format!(
                "{WHO}: the images are too small for PyramidLevels = {levels}: every dimension needs at least 2 pixels at the coarsest level ({need} at full size), and they are {}. Use fewer pyramid levels{rgb}",
                size_text(full)
            ));
        }
        sizes.push(next);
    }
    Ok(sizes)
}

/// imgaussfilt's kernel: 2 ceil(2 sigma) + 1 normalised samples.
fn gaussian_kernel(sigma: f64) -> Vec<f64> {
    let side = 2 * (2. * sigma).ceil() as usize + 1;
    let g = filters::gaussian_grid(side, 1, sigma, sigma);
    let sum: f64 = g.iter().sum();
    g.into_iter().map(|v| v / sum).collect()
}

/// The padded copies the Gaussian filter makes must fit its limit: checked
/// before any level runs, not when the full-size level is reached.
fn check_smoothing(full: Dims, taps: usize) -> Result<()> {
    let [m, n, p] = full;
    let pad = taps - 1;
    let mut largest = (m + pad).saturating_mul(n).max(m.saturating_mul(n + pad));
    if p > 1 {
        largest = largest.max((m * n).saturating_mul(p + pad));
    }
    if largest > filters::PAD_LIMIT {
        return Err(format!(
            "{WHO}: the {} input is too large for the {taps}-tap field smoothing (its padded copy would exceed {} elements); use smaller images or a smaller AccumulatedFieldSmoothing",
            size_text(full),
            filters::PAD_LIMIT
        ));
    }
    Ok(())
}

/// One field component smoothed along every image axis, border replicated.
fn smooth(e: &Engine, data: Vec<f64>, d: Dims, kernel: &[f64]) -> Result<Vec<f64>> {
    let taps = kernel.len();
    let img = Img {
        h: d[0],
        w: d[1],
        c: d[2],
        kind: ImageKind::Double,
        data,
    };
    let rule = Boundary::Replicate;
    let img = filters::filter_image(e, WHO, &img, kernel, (taps, 1), rule, false)?;
    let img = filters::filter_image(e, WHO, &img, kernel, (1, taps), rule, false)?;
    if d[2] == 1 {
        return Ok(img.data);
    }
    // Along the planes: the column-major volume is an (m n)-by-p matrix.
    let planes = Img {
        h: d[0] * d[1],
        w: d[2],
        c: 1,
        kind: ImageKind::Double,
        data: img.data,
    };
    Ok(filters::filter_image(e, WHO, &planes, kernel, (1, taps), rule, false)?.data)
}

/// Visits every element of a `d` array in storage order with its position
/// along `axis` and the index of the first element of its line.
fn for_lines(d: Dims, axis: usize, mut f: impl FnMut(usize, usize)) {
    let step = stride(d, axis);
    for k in 0..d[2] {
        for j in 0..d[1] {
            for i in 0..d[0] {
                let along = [i, j, k][axis];
                f(along, i + d[0] * (j + d[1] * k) - along * step);
            }
        }
    }
}

/// Half-size copy along one axis: [1 3 3 1]/8 over elements 2c-1 .. 2c+2.
fn reduce_axis(src: &[f64], d: Dims, axis: usize) -> (Vec<f64>, Dims) {
    let (len, step) = (d[axis], stride(d, axis));
    let mut small = d;
    small[axis] = len.div_ceil(2);
    let mut out = Vec::with_capacity(count(small));
    for_lines(small, axis, |c, line| {
        // `line` is in the small array; the same line of `src`:
        let base = source_line(line, small, d, axis);
        let at = |t: usize| src[base + t.min(len - 1) * step];
        let before = at((2 * c).saturating_sub(1));
        out.push((before + 3. * at(2 * c) + 3. * at(2 * c + 1) + at(2 * c + 2)) / 8.);
    });
    (out, small)
}

/// The index in an array of size `to` of the line start that has index
/// `line` in an array of size `from` (they differ along `axis` only).
fn source_line(line: usize, from: Dims, to: Dims, axis: usize) -> usize {
    let (i, j, k) = (
        line % from[0],
        (line / from[0]) % from[1],
        line / (from[0] * from[1]),
    );
    debug_assert_eq!([i, j, k][axis], 0, "a line start");
    i + to[0] * (j + to[1] * k)
}

/// One pyramid step: every image axis halved.
fn reduce(src: &[f64], d: Dims) -> Vec<f64> {
    let mut data = src.to_vec();
    let mut size = d;
    for axis in axes(d) {
        (data, size) = reduce_axis(&data, size, axis);
    }
    data
}

/// A coarse field component resampled along one axis to `len` elements: the
/// fine element j reads the coarse coordinate j/2 - 1/4 (clamped), linearly.
fn expand_axis(src: &[f64], d: Dims, axis: usize, len: usize) -> (Vec<f64>, Dims) {
    let (coarse, step) = (d[axis], stride(d, axis));
    let mut large = d;
    large[axis] = len;
    let mut out = Vec::with_capacity(count(large));
    for_lines(large, axis, |j, line| {
        let base = source_line(line, large, d, axis);
        let t = (0.5 * j as f64 - 0.25).clamp(0., (coarse - 1) as f64);
        let i0 = t.floor() as usize;
        let f = t - i0 as f64;
        let i1 = (i0 + 1).min(coarse - 1);
        out.push((1. - f) * src[base + i0 * step] + f * src[base + i1 * step]);
    });
    (out, large)
}

/// A field component of level size `from` on the next finer size `to`, in
/// that level's pixels (doubled).
fn expand(src: &[f64], from: Dims, to: Dims) -> Vec<f64> {
    let mut data = src.to_vec();
    let mut size = from;
    for axis in axes(to) {
        (data, size) = expand_axis(&data, size, axis, to[axis]);
    }
    for v in &mut data {
        *v *= 2.;
    }
    data
}

/// The derivative of `f` along `axis`: central differences, one-sided at the
/// two ends (0 along an axis of one element).
fn gradient(f: &[f64], d: Dims, axis: usize) -> Vec<f64> {
    let (len, step) = (d[axis], stride(d, axis));
    let mut out = Vec::with_capacity(f.len());
    for_lines(d, axis, |c, line| {
        let at = |t: usize| f[line + t * step];
        out.push(if len == 1 {
            0.
        } else if c == 0 {
            at(1) - at(0)
        } else if c == len - 1 {
            at(c) - at(c - 1)
        } else {
            (at(c + 1) - at(c - 1)) / 2.
        });
    });
    out
}

/// A column-major image or volume sampled by linear interpolation with
/// imwarp's edge rule (warp.rs): points inside the voxel-centre hull only.
struct Sampler<'a> {
    data: &'a [f64],
    d: Dims,
}

impl Sampler<'_> {
    /// `v` snapped onto [1, n] from within SNAP; None outside (and for NaN).
    fn inside(v: f64, n: usize) -> Option<f64> {
        let hi = n as f64;
        let v = if (1. - SNAP..1.).contains(&v) {
            1.
        } else if v > hi && v <= hi + SNAP {
            hi
        } else {
            v
        };
        (1. <= v && v <= hi).then_some(v)
    }

    /// The value at the 1-based point (x, y, z) = (column, row, plane); None
    /// outside the hull. Zero weights are skipped, as in imwarp, so the sums
    /// are the ones `imwarp(moving, D)` forms.
    fn value(&self, x: f64, y: f64, z: f64) -> Option<f64> {
        let [m, n, p] = self.d;
        let (x, y, z) = (
            Self::inside(x, n)?,
            Self::inside(y, m)?,
            Self::inside(z, p)?,
        );
        let (x0, y0, z0) = (x.floor(), y.floor(), z.floor());
        let (fx, fy, fz) = (x - x0, y - y0, z - z0);
        let (c0, r0, k0) = (x0 as usize - 1, y0 as usize - 1, z0 as usize - 1);
        let mut total = 0.;
        for (a, wz) in [1. - fz, fz].into_iter().enumerate() {
            if wz == 0. {
                continue;
            }
            let k = (k0 + a).min(p - 1);
            let mut plane = 0.;
            for (b, wy) in [1. - fy, fy].into_iter().enumerate() {
                if wy == 0. {
                    continue;
                }
                let r = (r0 + b).min(m - 1);
                let mut row = 0.;
                for (c, wx) in [1. - fx, fx].into_iter().enumerate() {
                    if wx != 0. {
                        row += wx * self.data[(k * n + (c0 + c).min(n - 1)) * m + r];
                    }
                }
                plane += wy * row;
            }
            total += wz * plane;
        }
        Some(total)
    }
}

/// The moving-image point of every fixed voxel, in storage order: the
/// voxel's own (column, row, plane) plus the displacement there.
fn for_points(
    cancel: &AtomicBool,
    d: Dims,
    field: &[Vec<f64>],
    mut f: impl FnMut(usize, f64, f64, f64),
) -> Result<()> {
    let [m, n, p] = d;
    let depth = field.get(2);
    let mut index = 0;
    for k in 0..p {
        for j in 0..n {
            if (k * n + j).is_multiple_of((BLOCK / m).max(1)) {
                image_basic::cancelled(cancel)?;
            }
            for i in 0..m {
                let x = (j + 1) as f64 + field[0][index];
                let y = (i + 1) as f64 + field[1][index];
                let z = depth.map_or(1., |dz| (k + 1) as f64 + dz[index]);
                f(index, x, y, z);
                index += 1;
            }
        }
    }
    Ok(())
}

/// The demons iterations of one pyramid level: `field` (x, y and for a
/// volume z components, in pixels of this level) is updated in place.
fn run_level(
    e: &Engine,
    fixed: &[f64],
    moving: &[f64],
    d: Dims,
    field: &mut [Vec<f64>],
    iterations: usize,
    kernel: &[f64],
) -> Result<()> {
    // Field components are x (columns, axis 1), y (rows, axis 0), z (planes).
    let grad: Vec<Vec<f64>> = [1, 0, 2][..field.len()]
        .iter()
        .map(|&axis| gradient(fixed, d, axis))
        .collect();
    let sampler = Sampler { data: moving, d };
    let mut force = vec![[0.; 3]; fixed.len()];
    for _ in 0..iterations {
        e.check_cancel()?;
        for_points(&e.cancel, d, field, |i, x, y, z| {
            force[i] = [0.; 3];
            let Some(warped) = sampler.value(x, y, z) else {
                return;
            };
            let diff = fixed[i] - warped;
            let mut den = 0.;
            for g in &grad {
                den += g[i] * g[i];
            }
            den += diff * diff;
            if den > 0. && den.is_finite() {
                for (u, g) in force[i].iter_mut().zip(&grad) {
                    *u = diff * g[i] / den;
                }
            }
        })?;
        for (c, component) in field.iter_mut().enumerate() {
            let mut sum = std::mem::take(component);
            for (s, u) in sum.iter_mut().zip(&force) {
                *s += u[c];
            }
            *component = smooth(e, sum, d, kernel)?;
        }
    }
    Ok(())
}

/// `[D, movingReg] = imregdemons(moving, fixed, ...)`.
pub(in crate::engine) fn imregdemons(
    e: &mut Engine,
    args: &[Value],
    nargout: usize,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if nargout > 2 {
        return Err("Too many output arguments.".into());
    }
    if args.len() < 2 {
        return Err(format!("{WHO}: not enough input arguments. {USAGE}"));
    }
    let moving = input(e, "moving", &args[0])?;
    let fixed = input(e, "fixed", &args[1])?;
    let full: Dims = [fixed.h, fixed.w, fixed.c];
    let moving_size: Dims = [moving.h, moving.w, moving.c];
    if moving_size != full {
        return Err(format!(
            "{WHO}: moving and fixed must have the same size; moving is {}, fixed is {}",
            size_text(moving_size),
            size_text(full)
        ));
    }
    if moving.kind != fixed.kind {
        return Err(format!(
            "{WHO}: moving and fixed must have the same class; moving is {}, fixed is {}",
            class_name(e, &args[0]),
            class_name(e, &args[1])
        ));
    }
    let Settings { iterations, sigma } = settings(e, &args[2..])?;
    let levels = iterations.len();
    let sizes = level_sizes(full, levels)?;
    let parts = axes(full).len();
    let kernel = gaussian_kernel(sigma);
    check_smoothing(full, kernel.len())?;
    // D and movingReg, then the working copies (two pyramids, the gradient,
    // the field, the force and the filter's temporaries).
    let voxels = count(full);
    image_basic::admit(WHO, full[0], full[1], full[2].saturating_mul(parts))?;
    e.preflight_elements(voxels.saturating_mul(parts + 1))?;
    let max = super::super::limits::memory_units(&e.limits);
    if voxels.saturating_mul(3 * parts + 9) > max {
        return Err(super::super::limits::memory_error(
            &format!("{WHO}: registering {} images", size_text(full)),
            &e.limits,
        ));
    }

    let mut pyramid_f = vec![fixed.data];
    let mut pyramid_m = vec![moving.data];
    for level in 1..levels {
        e.check_cancel()?;
        pyramid_f.push(reduce(&pyramid_f[level - 1], sizes[level - 1]));
        pyramid_m.push(reduce(&pyramid_m[level - 1], sizes[level - 1]));
    }
    let mut field = vec![vec![0.; count(sizes[levels - 1])]; parts];
    for level in (0..levels).rev() {
        run_level(
            e,
            &pyramid_f[level],
            &pyramid_m[level],
            sizes[level],
            &mut field,
            iterations[levels - 1 - level],
            &kernel,
        )?;
        if level > 0 {
            e.check_cancel()?;
            for component in &mut field {
                *component = expand(component, sizes[level], sizes[level - 1]);
            }
        }
    }

    let mut outputs = Vec::with_capacity(2);
    if nargout > 1 {
        let sampler = Sampler {
            data: &pyramid_m[0],
            d: full,
        };
        let mut data = vec![0.; voxels];
        for_points(&e.cancel, full, &field, |i, x, y, z| {
            data[i] = sampler.value(x, y, z).unwrap_or(0.);
        })?;
        if moving.kind == ImageKind::Logical {
            for v in &mut data {
                *v = f64::from(u8::from(*v > 0.5));
            }
        }
        let registered = Img {
            h: full[0],
            w: full[1],
            c: full[2],
            kind: moving.kind,
            data,
        };
        outputs.push(image_basic::to_value(e, registered)?);
    }
    let dims: Vec<usize> = if parts == 2 {
        vec![full[0], full[1], 2]
    } else {
        vec![full[0], full[1], full[2], 3]
    };
    let d = Matrix::from_column_vec(full[0], voxels / full[0] * parts, field.concat())?
        .with_dims(&dims)?;
    outputs.insert(0, Value::Matrix(d));
    Ok(outputs)
}

/// The volume displacement form needed to apply an imregdemons result.
/// Transformation and 2-D field calls continue through warp.rs.
pub(super) fn is_volume_field(args: &[Value]) -> bool {
    args.get(1).is_some_and(|v| {
        let d = v.dims();
        d.len() == 4 && d[3] == 3
    })
}

pub(super) fn warp_volume_field(
    e: &mut Engine,
    args: &[Value],
    nargout: usize,
) -> Result<Vec<Value>> {
    use super::warp::{Interp, Sampling};

    e.check_cancel()?;
    if nargout > 1 {
        return Err("imwarp: a displacement field gives one output, B (no RB)".into());
    }
    let img = image_basic::image(e, "imwarp", &args[0])?;
    if img.data.is_empty() {
        return Err("imwarp: A must not be empty".into());
    }
    let dims = args[1].dims();
    let d = [dims[0], dims[1], dims[2]];
    image_basic::admit("imwarp", d[0], d[1], d[2])?;
    let voxels = count(d);
    e.preflight_elements(voxels)?;
    // Admit the double field copy and output before extracting the field.
    if voxels.saturating_mul(4) > super::super::limits::memory_units(&e.limits) {
        return Err(super::super::limits::memory_error(
            "imwarp: volume field",
            &e.limits,
        ));
    }
    let field = numeric(&args[1]).ok_or("imwarp: D must be a real numeric displacement field")?;
    let mut sampling = Sampling {
        interp: Interp::Linear,
        fill: 0.,
        smooth: false,
    };
    let mut rest = &args[2..];
    while let Some(first) = rest.first() {
        let key = image_basic::text(e, first)
            .ok_or("imwarp: expected an interpolation method or a parameter name")?;
        if let Some(interp) = Interp::parse(&key) {
            sampling.interp = interp;
            rest = &rest[1..];
            continue;
        }
        let lower = key.to_ascii_lowercase();
        let options = [
            "outputview",
            "fillvalues",
            "smoothedges",
            "interpolationmethod",
        ];
        let names: Vec<_> = options
            .iter()
            .filter(|name| !lower.is_empty() && name.starts_with(&lower))
            .collect();
        let [name] = names.as_slice() else {
            return Err(format!("imwarp: unknown parameter '{key}'"));
        };
        let value = rest
            .get(1)
            .ok_or_else(|| format!("imwarp: '{key}' needs a value"))?;
        match **name {
            "outputview" => return Err("imwarp: OutputView is not used with a displacement field (the output has the size of D)".into()),
            "fillvalues" => sampling.fill = image_basic::numbers(value)
                .filter(|v| v.len() == 1).ok_or("imwarp: FillValues of a volume warp must be a scalar")?[0],
            "smoothedges" => sampling.smooth = image_basic::numbers(value)
                .filter(|v| v.len() == 1 && !v[0].is_nan())
                .ok_or("imwarp: SmoothEdges must be a logical scalar (true or false)")?[0] != 0.,
            _ => sampling.interp = image_basic::text(e, value).and_then(|s| Interp::parse(&s))
                .ok_or("imwarp: InterpolationMethod must be 'nearest', 'linear' or 'cubic'")?,
        }
        rest = &rest[2..];
    }
    let pad = if sampling.smooth { 2. } else { 0. };
    let sampler = super::warp3d::Sampler {
        vol: &img.data,
        size: [img.h as i64, img.w as i64, img.c as i64],
        s: sampling,
        lo: 1. - pad,
        hi: [img.w as f64 + pad, img.h as f64 + pad, img.c as f64 + pad],
    };
    let mut data = vec![0.; voxels];
    for (i, value) in data.iter_mut().enumerate() {
        if i.is_multiple_of(BLOCK) {
            e.check_cancel()?;
        }
        *value = sampler.value([
            (i / d[0] % d[1] + 1) as f64 + field[i],
            (i % d[0] + 1) as f64 + field[voxels + i],
            (i / (d[0] * d[1]) + 1) as f64 + field[2 * voxels + i],
        ]);
        if img.kind == ImageKind::Logical {
            *value = f64::from(u8::from(*value > 0.5));
        }
    }
    Ok(vec![image_basic::to_value(
        e,
        Img {
            h: d[0],
            w: d[1],
            c: d[2],
            kind: img.kind,
            data,
        },
    )?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduce_and_expand_follow_the_pixel_pair_geometry() {
        // [1 3 3 1]/8 over pixel pairs, the odd last pixel repeating the edge.
        let (half, size) = reduce_axis(&[0., 8., 16., 24., 32.], [5, 1, 1], 0);
        assert_eq!(size, [3, 1, 1]);
        assert_eq!(half, vec![5., 20., 31.]);
        // A linear ramp over coarse centres (fine 0.5, 2.5) comes back linear
        // inside and clamped outside the outer centres.
        let (fine, size) = expand_axis(&[1., 5.], [1, 2, 1], 1, 4);
        assert_eq!(size, [1, 4, 1]);
        assert_eq!(fine, vec![1., 2., 4., 5.]);
    }

    #[test]
    fn gradient_is_central_inside_and_one_sided_at_the_ends() {
        // 2-by-3, column-major: rows differ by 1, columns by 10 then 30.
        let f = [0., 1., 10., 11., 40., 41.];
        assert_eq!(gradient(&f, [2, 3, 1], 0), vec![1.; 6]);
        assert_eq!(
            gradient(&f, [2, 3, 1], 1),
            vec![10., 10., 20., 20., 30., 30.]
        );
    }

    #[test]
    fn sampler_uses_the_imwarp_hull_rule() {
        let s = Sampler {
            data: &[1., 2., 3., 4.],
            d: [2, 2, 1],
        };
        assert_eq!(s.value(1., 1., 1.), Some(1.));
        assert_eq!(s.value(1.5, 1.5, 1.), Some(2.5));
        assert_eq!(s.value(2., 2. + 1e-10, 1.), Some(4.));
        assert_eq!(s.value(2.01, 1., 1.), None);
        assert_eq!(s.value(f64::NAN, 1., 1.), None);
    }
}
