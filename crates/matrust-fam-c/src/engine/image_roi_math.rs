//! ROI mask math from the public MathWorks pages: poly2mask, roipoly (forms
//! with coordinates and desktop selection), roicolor, roifilt2, regionfill and axes2pix.
//!
//! poly2mask follows the documented pixel rule ("Classify Pixels That Are
//! Partially Enclosed by ROI"): each pixel is split into a 5-by-5 subpixel
//! grid, vertices snap to the nearest grid intersection, the edges become
//! paths along subpixel grid lines, and a pixel is in the mask when its
//! central subpixel lies inside that path. Ties (a coordinate exactly halfway
//! between two grid lines, which includes every integer coordinate) snap to
//! the upper line, so pixel centres on a right or bottom edge are inside and
//! those on a left or top edge are outside. regionfill solves the 4-neighbour
//! discrete Laplace equation over the masked pixels (Dirichlet values from the
//! neighbouring unmasked pixels) with a sparse Cholesky factorization.
//! References: tool/refs/image/image_roi_math.py.
use super::image_basic::{self as basic, Img, Kind};
use super::image_color::{arity, bounded, nums};
use super::{Engine, Execution, Value};
use crate::{Array, FunctionHandle, LogicalMatrix, Matrix, NumericClass, Result, TypedArray};

mod improfile;

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "poly2mask" | "roipoly" | "roicolor" | "roifilt2" | "regionfill" | "axes2pix" | "improfile"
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
    let max = if matches!(name, "roipoly" | "improfile") {
        5
    } else {
        1
    };
    if count > max {
        return Err(format!("{name}: too many output arguments"));
    }
    Ok(match name {
        "poly2mask" => vec![poly2mask(e, a)?],
        "roipoly"
            if a.len() <= 1
                || (a.len() == 3
                    && (a[1].dims().iter().product::<usize>()
                        != a[2].dims().iter().product::<usize>()
                        || (is_vector(&a[0])
                            && a[0].dims().iter().product::<usize>() == 2
                            && is_vector(&a[1])
                            && a[1].dims().iter().product::<usize>() == 2))) =>
        {
            super::figure_pointer::image::polygon(e, a, count, out)?
        }
        "roipoly" => roipoly(e, a, count)?,
        "roicolor" => vec![roicolor(e, a)?],
        "roifilt2" => vec![roifilt2(e, a, out)?],
        "regionfill" => vec![regionfill(e, a)?],
        "axes2pix" => vec![axes2pix(a)?],
        "improfile" => improfile::improfile(e, a, count, out)?,
        _ => return Err(format!("{name}: not an ROI function")),
    })
}

/// Largest coordinate magnitude accepted (keeps the exact integer edge math in range).
const MAX_COORD: f64 = 1e12;

fn is_vector(v: &Value) -> bool {
    let d = v.dims();
    d.len() == 2 && (d[0] <= 1 || d[1] <= 1)
}

/// A real numeric vector of polygon coordinates (empty allowed).
fn coords(name: &str, what: &str, v: &Value) -> Result<Vec<f64>> {
    if matches!(v, Value::Logical(_) | Value::Container(Array::Logical(_))) || !is_vector(v) {
        return Err(format!("{name}: {what} must be a numeric vector"));
    }
    let x = basic::numbers(v).ok_or_else(|| format!("{name}: {what} must be a numeric vector"))?;
    if x.iter().any(|c| !c.is_finite()) {
        return Err(format!(
            "{name}: {what} must contain finite values (no NaN or Inf)"
        ));
    }
    if x.iter().any(|c| c.abs() > MAX_COORD) {
        return Err(format!("{name}: {what} values must lie within +-1e12"));
    }
    Ok(x)
}

fn polygon(name: &str, a: &Value, b: &Value) -> Result<(Vec<f64>, Vec<f64>)> {
    let x = coords(name, "the x-coordinates", a)?;
    let y = coords(name, "the y-coordinates", b)?;
    if x.len() != y.len() {
        return Err(format!(
            "{name}: the x- and y-coordinate vectors must have the same length"
        ));
    }
    Ok((x, y))
}

fn size_arg(name: &str, what: &str, v: &Value) -> Result<usize> {
    let n = nums(name, v)?;
    if n.len() != 1 || !n[0].is_finite() || n[0] < 0. || n[0].fract() != 0. {
        return Err(format!("{name}: {what} must be a nonnegative integer"));
    }
    Ok(n[0] as usize)
}

fn logical(e: &Engine, dims: &[usize], bits: Vec<u8>) -> Result<Value> {
    let rows = dims[0];
    let cols = dims[1..].iter().product();
    Ok(Value::Logical(
        LogicalMatrix::from_column_vec(rows, cols, bits, &e.cancel)?.with_dims(dims)?,
    ))
}

fn column(values: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        values.len(),
        1,
        values,
    )?))
}

fn row(values: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        1,
        values.len(),
        values,
    )?))
}

// ------------------------------------------------------------------ poly2mask

fn poly2mask(e: &Engine, a: &[Value]) -> Result<Value> {
    let name = "poly2mask";
    arity(name, a, 4, 4)?;
    let (x, y) = polygon(name, &a[0], &a[1])?;
    let m = size_arg(name, "the number of rows m", &a[2])?;
    let n = size_arg(name, "the number of columns n", &a[3])?;
    mask_value(e, name, &x, &y, m, n)
}

fn mask_value(e: &Engine, name: &str, x: &[f64], y: &[f64], m: usize, n: usize) -> Result<Value> {
    basic::admit(name, m, n, 1)?;
    bounded(e, name, m.saturating_mul(n), 1)?;
    let bits = polygon_mask(e, name, x, y, m, n)?;
    logical(e, &[m, n], bits)
}

/// Subpixel grid units: pixel k (one-based) spans [5k, 5k+5] and its central
/// subpixel is [5k+2, 5k+3]. Coordinate v sits at 5v+2.5; a vertex snaps to the
/// nearest integer, halves going up. A value within rounding noise of a half
/// (1.2 is 8.5 here, but 5*1.2 may land one ulp off) counts as a half.
fn snap(v: f64) -> i64 {
    let s = 5. * v + 2.5;
    let f = s.floor();
    let tolerance = 1e-12 * s.abs().max(1.);
    if s - f >= 0.5 - tolerance {
        f as i64 + 1
    } else {
        f as i64
    }
}

/// Ceiling of a / b for b > 0.
fn ceil_div(a: i128, b: i128) -> i128 {
    -(-a).div_euclid(b)
}

/// Column-major m-by-n mask (0/1) of the documented subpixel polygon rule.
pub(super) fn polygon_mask(
    e: &Engine,
    name: &str,
    x: &[f64],
    y: &[f64],
    m: usize,
    n: usize,
) -> Result<Vec<u8>> {
    let mut bits = vec![0u8; m * n];
    if x.len() < 3 || m == 0 || n == 0 {
        return Ok(bits);
    }
    let px: Vec<i64> = x.iter().map(|&v| snap(v)).collect();
    let py: Vec<i64> = y.iter().map(|&v| snap(v)).collect();
    // Levels of the horizontal path pieces in each pixel column's central
    // subpixel column (x = 5c+2.5 in grid units, c = 1..n).
    let mut levels: Vec<Vec<i64>> = vec![Vec::new(); n];
    let mut total = 0usize;
    let k = px.len();
    for i in 0..k {
        let j = (i + 1) % k;
        let (mut x1, mut y1, mut x2, mut y2) = (px[i], py[i], px[j], py[j]);
        if x1 == x2 {
            continue;
        }
        if x1 > x2 {
            std::mem::swap(&mut x1, &mut x2);
            std::mem::swap(&mut y1, &mut y2);
        }
        // Columns c with x1 < 5c+2.5 < x2.
        let lo = (2 * x1 - 5).div_euclid(10) + 1;
        let hi = ceil_div((2 * x2 - 5) as i128, 10) as i64 - 1;
        let (lo, hi) = (lo.max(1), hi.min(n as i64));
        if lo > hi {
            continue;
        }
        total += (hi - lo + 1) as usize;
        bounded(e, name, total, 2)?;
        let d = 2 * (x2 - x1) as i128;
        let dy = (y2 - y1) as i128;
        for c in lo..=hi {
            // y * d at x = 5c+2.5, exactly: d*y1 + (2x - 2x1)*(y2-y1).
            let num = d * y1 as i128 + ((10 * c + 5) as i128 - 2 * x1 as i128) * dy;
            // Nearest grid line, halves going up: floor(y + 1/2).
            let level = (2 * num + d).div_euclid(2 * d);
            levels[(c - 1) as usize].push(level as i64);
        }
        basic::poll(e, i)?;
    }
    for (c, col) in levels.iter_mut().enumerate() {
        if col.is_empty() {
            continue;
        }
        col.sort_unstable();
        let mut k = 0;
        for r in 0..m {
            // Central subpixel of row r+1 spans [5(r+1)+2, 5(r+1)+3]: count
            // the path pieces above it (levels at or before its top line).
            let top = 5 * (r as i64 + 1) + 2;
            while k < col.len() && col[k] <= top {
                k += 1;
            }
            if k % 2 == 1 {
                bits[c * m + r] = 1;
            }
        }
        basic::poll_column(e, c, m)?;
    }
    Ok(bits)
}

// -------------------------------------------------------------------- roipoly

pub fn roipoly(e: &Engine, a: &[Value], count: usize) -> Result<Vec<Value>> {
    let name = "roipoly";
    // The interactive dispatcher supplies the same five arguments as a world
    // coordinate call, so every mask and closure rule stays in this kernel.
    let (m, n, refs, xi, yi) = match a.len() {
        3 => {
            let (m, n) = image_size(name, &a[0])?;
            let (x, y) = polygon(name, &a[1], &a[2])?;
            (m, n, None, x, y)
        }
        4 => {
            let m = size_arg(name, "the number of rows m", &a[0])?;
            let n = size_arg(name, "the number of columns n", &a[1])?;
            let (x, y) = polygon(name, &a[2], &a[3])?;
            (m, n, None, x, y)
        }
        5 => {
            let (m, n) = image_size(name, &a[2])?;
            let xr = limits(name, "xref", &a[0])?;
            let yr = limits(name, "yref", &a[1])?;
            let (x, y) = polygon(name, &a[3], &a[4])?;
            (m, n, Some((xr, yr)), x, y)
        }
        2 => {
            return Err(format!(
                "{name}: expected roipoly(I, xi, yi), roipoly(m, n, xi, yi) or \
                 roipoly(xref, yref, I, xi, yi)"
            ));
        }
        _ => return Err(format!("{name}: too many input arguments")),
    };
    let (cx, cy): (Vec<f64>, Vec<f64>) = match &refs {
        Some((xr, yr)) => (
            xi.iter().map(|&v| to_pixel(n, xr, v)).collect(),
            yi.iter().map(|&v| to_pixel(m, yr, v)).collect(),
        ),
        None => (xi.clone(), yi.clone()),
    };
    if cx
        .iter()
        .chain(&cy)
        .any(|v| !v.is_finite() || v.abs() > MAX_COORD)
    {
        return Err(format!(
            "{name}: the world limits map the vertices outside the pixel range"
        ));
    }
    let bw = mask_value(e, name, &cx, &cy, m, n)?;
    if count <= 1 {
        return Ok(vec![bw]);
    }
    // The returned polygon is always closed.
    let (mut xo, mut yo) = (xi, yi);
    if let (Some(&x0), Some(&y0)) = (xo.first(), yo.first())
        && (xo[xo.len() - 1] != x0 || yo[yo.len() - 1] != y0)
    {
        xo.push(x0);
        yo.push(y0);
    }
    if count <= 3 {
        return Ok(vec![bw, column(xo)?, column(yo)?]);
    }
    let (xr, yr) = refs.unwrap_or_else(|| (vec![1., n as f64], vec![1., m as f64]));
    let mut values = vec![row(xr)?, row(yr)?, bw, column(xo)?, column(yo)?];
    values.truncate(count);
    Ok(values)
}

fn image_size(name: &str, v: &Value) -> Result<(usize, usize)> {
    let d = v.dims();
    if d.len() > 3 || basic_kind(v).is_none() {
        return Err(format!(
            "{name}: I must be a numeric or logical m-by-n or m-by-n-by-3 image"
        ));
    }
    Ok((d[0], d[1]))
}

/// World limits [first last] (a scalar means first = last).
fn limits(name: &str, what: &str, v: &Value) -> Result<Vec<f64>> {
    let x = coords(name, what, v)?;
    match x.len() {
        1 => Ok(vec![x[0], x[0]]),
        2 => Ok(x),
        _ => Err(format!("{name}: {what} must be a 2-element vector")),
    }
}

// ------------------------------------------------------------------- axes2pix

/// Intrinsic coordinate of axes coordinate v for `dim` pixels spanning
/// extent[0]..extent[last]; a scalar extent (or one pixel) means unit spacing.
fn to_pixel(dim: usize, extent: &[f64], v: f64) -> f64 {
    let (first, last) = (extent[0], extent[extent.len() - 1]);
    if dim == 1 || extent.len() == 1 {
        v - first + 1.
    } else {
        (v - first) * (dim as f64 - 1.) / (last - first) + 1.
    }
}

fn axes2pix(a: &[Value]) -> Result<Value> {
    let name = "axes2pix";
    arity(name, a, 3, 3)?;
    let dim = nums(name, &a[0])?;
    if dim.len() != 1 || !dim[0].is_finite() || dim[0] < 1. || dim[0].fract() != 0. {
        return Err(format!("{name}: n must be a positive integer"));
    }
    let extent = nums(name, &a[1])?;
    if extent.is_empty() || !is_vector(&a[1]) {
        return Err(format!("{name}: extent must be a nonempty numeric vector"));
    }
    let values = nums(name, &a[2])?;
    let dim = dim[0] as usize;
    let pix: Vec<f64> = values.iter().map(|&v| to_pixel(dim, &extent, v)).collect();
    let single = a.iter().all(is_single);
    let dims = a[2].dims().into_owned();
    if single {
        let rows = dims[0];
        let cols = dims[1..].iter().product();
        return Ok(Value::Container(Array::Typed(
            TypedArray::from_reals(NumericClass::Single, rows, cols, pix.into_iter())?
                .with_dims(&dims)?,
        )));
    }
    let rows = dims[0];
    let cols = dims[1..].iter().product();
    Ok(Value::Matrix(
        Matrix::from_column_vec(rows, cols, pix)?.with_dims(&dims)?,
    ))
}

fn is_single(v: &Value) -> bool {
    matches!(v, Value::Container(Array::Typed(t)) if t.class() == NumericClass::Single)
}

// ------------------------------------------------------------------- roicolor

fn roicolor(e: &Engine, a: &[Value]) -> Result<Value> {
    let name = "roicolor";
    arity(name, a, 2, 3)?;
    let dims = a[0].dims().into_owned();
    bounded(e, name, dims.iter().product(), 2)?;
    let data = basic::numbers(&a[0])
        .ok_or_else(|| format!("{name}: the image must be a real numeric or logical array"))?;
    let bits: Vec<u8> = if a.len() == 3 {
        let low = scalar_value(name, "low", &a[1])?;
        let high = scalar_value(name, "high", &a[2])?;
        data.iter()
            .map(|&x| u8::from(x >= low && x <= high))
            .collect()
    } else {
        if !is_vector(&a[1]) {
            return Err(format!("{name}: v must be a numeric vector"));
        }
        // ismember: NaN matches nothing and -0 equals 0.
        let unsigned_zero = |x: f64| if x == 0. { 0. } else { x };
        let mut v: Vec<f64> = nums(name, &a[1])?.into_iter().map(unsigned_zero).collect();
        v.retain(|x| !x.is_nan());
        v.sort_unstable_by(f64::total_cmp);
        data.iter()
            .map(|&x| {
                let x = unsigned_zero(x);
                u8::from(v.binary_search_by(|p| p.total_cmp(&x)).is_ok())
            })
            .collect()
    };
    logical(e, &dims, bits)
}

fn scalar_value(name: &str, what: &str, v: &Value) -> Result<f64> {
    let x = nums(name, v)?;
    if x.len() != 1 {
        return Err(format!("{name}: {what} must be a numeric scalar"));
    }
    Ok(x[0])
}

// ------------------------------------------------------------------- roifilt2

fn roifilt2(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let name = "roifilt2";
    arity(name, a, 3, 3)?;
    if let Value::Container(Array::Handle(fun)) = &a[2] {
        return roifilt2_fun(e, a, &fun.clone(), out);
    }
    if basic::text(e, &a[2]).is_some() {
        return Err(format!("{name}: fun must be a function handle"));
    }
    let h = gray(e, name, "the filter h", &a[0])?;
    let img = gray(e, name, "I", &a[1])?;
    let mask = mask_of(e, name, &a[2], img.h, img.w)?;
    if h.h == 0 || h.w == 0 {
        return Err(format!("{name}: the filter h must not be empty"));
    }
    let (m, n) = (img.h, img.w);
    let (kh, kw) = (h.h, h.w);
    const ROIFILT2_WORK_LIMIT: usize = 200_000_000;
    const ROIFILT2_POLL_STEP: usize = 1 << 16;
    let active = mask.iter().filter(|&&v| v != 0).count();
    let kernel_ops = kh
        .checked_mul(kw)
        .ok_or_else(|| format!("{name}: work limit exceeded"))?;
    if active
        .checked_mul(kernel_ops)
        .is_none_or(|work| work > ROIFILT2_WORK_LIMIT)
    {
        return Err(format!("{name}: work limit exceeded"));
    }
    // imfilter defaults: correlation, zero padding, output the size of I.
    let (ch, cw) = ((kh - 1) / 2, (kw - 1) / 2);
    let mut data = img.data.clone();
    let mut ops = 0usize;
    for c in 0..n {
        for r in 0..m {
            if mask[c * m + r] == 0 {
                continue;
            }
            let mut s = 0.;
            for q in 0..kw {
                let cc = c as isize + q as isize - cw as isize;
                if cc < 0 || cc >= n as isize {
                    continue;
                }
                for p in 0..kh {
                    let rr = r as isize + p as isize - ch as isize;
                    if rr < 0 || rr >= m as isize {
                        continue;
                    }
                    s += h.data[q * kh + p] * img.data[cc as usize * m + rr as usize];
                }
                ops += kh;
                if ops >= ROIFILT2_POLL_STEP {
                    ops = 0;
                    e.check_cancel()?;
                }
            }
            data[c * m + r] = s;
        }
        basic::poll_column(e, c, m)?;
    }
    basic::to_value(e, Img { data, ..img })
}

fn roifilt2_fun(
    e: &mut Engine,
    a: &[Value],
    fun: &FunctionHandle,
    out: &mut Execution,
) -> Result<Value> {
    let name = "roifilt2";
    let img = gray(e, name, "I", &a[0])?;
    let mask = mask_of(e, name, &a[1], img.h, img.w)?;
    let result = e
        .call_handle(fun, vec![a[0].clone()], 1, None, out)?
        .into_iter()
        .next()
        .ok_or_else(|| format!("{name}: fun returned no value"))?;
    let d = result.dims();
    if d.len() != 2 || d[0] != img.h || d[1] != img.w {
        return Err(format!(
            "{name}: fun must return an image the same size as I ({}-by-{})",
            img.h, img.w
        ));
    }
    let y = basic::image(e, name, &result)
        .map_err(|_| format!("{name}: fun must return a real numeric or logical image"))?;
    // J takes the class of fun's output: fun(I) inside the mask, I elsewhere.
    let data = (0..img.data.len())
        .map(|i| if mask[i] != 0 { y.data[i] } else { img.data[i] })
        .collect();
    basic::to_value(e, Img { data, ..y })
}

/// A real 2-D numeric or logical array.
fn gray(e: &Engine, name: &str, what: &str, v: &Value) -> Result<Img> {
    bounded(e, name, v.dims().iter().product(), 3)?;
    let img = basic::image(e, name, v)?;
    if img.c != 1 || v.dims().len() != 2 {
        return Err(format!("{name}: {what} must be a 2-D matrix"));
    }
    Ok(img)
}

/// Mask of the given size; nonzero entries count as true.
fn mask_of(e: &Engine, name: &str, v: &Value, m: usize, n: usize) -> Result<Vec<u8>> {
    let d = v.dims();
    if d.len() != 2 || d[0] != m || d[1] != n {
        return Err(format!(
            "{name}: the mask must be the same size as I ({m}-by-{n})"
        ));
    }
    bounded(e, name, m.saturating_mul(n), 1)?;
    let x = basic::numbers(v)
        .ok_or_else(|| format!("{name}: the mask must be a real numeric or logical matrix"))?;
    Ok(x.iter().map(|&b| u8::from(b != 0.)).collect())
}

// ----------------------------------------------------------------- regionfill

fn regionfill(e: &Engine, a: &[Value]) -> Result<Value> {
    let name = "regionfill";
    arity(name, a, 2, 3)?;
    let kind = basic_kind(&a[0]);
    let allowed = match kind {
        Some(Kind::Double) => true,
        Some(Kind::Typed(c)) => !matches!(c, NumericClass::Int64 | NumericClass::Uint64),
        _ => false,
    };
    if !allowed || a[0].dims().len() != 2 {
        return Err(format!(
            "{name}: I must be a 2-D single, double, int8, int16, int32, uint8, uint16 or \
             uint32 matrix"
        ));
    }
    let img = gray(e, name, "I", &a[0])?;
    let (m, n) = (img.h, img.w);
    let mask = if a.len() == 2 {
        mask_of(e, name, &a[1], m, n)?
    } else {
        let (x, y) = polygon(name, &a[1], &a[2])?;
        polygon_mask(e, name, &x, &y, m, n)?
    };
    let data = laplace_fill(e, name, &img.data, &mask, m, n)?;
    basic::to_value(e, Img { data, ..img })
}

fn basic_kind(v: &Value) -> Option<Kind> {
    match v {
        Value::Matrix(_) | Value::Container(Array::Numeric(_)) => Some(Kind::Double),
        Value::Container(Array::Typed(t)) => Some(Kind::Typed(t.class())),
        Value::Logical(_) | Value::Container(Array::Logical(_)) => Some(Kind::Logical),
        _ => None,
    }
}

/// Solves deg(p) u_p - sum of in-image 4-neighbours = 0 for the masked pixels,
/// with the unmasked neighbours as known values. With no unmasked pixel the
/// system has no boundary and the image is returned unchanged.
fn laplace_fill(
    e: &Engine,
    name: &str,
    data: &[f64],
    mask: &[u8],
    m: usize,
    n: usize,
) -> Result<Vec<f64>> {
    use faer::Side;
    use faer::linalg::solvers::Solve;
    use faer::sparse::{SparseColMatRef, SymbolicSparseColMatRef};
    let mut out = data.to_vec();
    let unknowns = mask.iter().filter(|&&b| b != 0).count();
    if unknowns == 0 || unknowns == mask.len() {
        return Ok(out);
    }
    // Sparse Cholesky fill on a grid Laplacian stays near N log N; budget it.
    bounded(e, name, unknowns, 64)?;
    let mut index = vec![usize::MAX; mask.len()];
    let mut next = 0;
    for (i, &b) in mask.iter().enumerate() {
        if b != 0 {
            index[i] = next;
            next += 1;
        }
    }
    let mut col_ptr = Vec::with_capacity(unknowns + 1);
    let mut row_idx = Vec::with_capacity(unknowns * 5);
    let mut vals = Vec::with_capacity(unknowns * 5);
    let mut rhs = vec![0.; unknowns];
    col_ptr.push(0);
    for (i, &b) in mask.iter().enumerate() {
        if b == 0 {
            continue;
        }
        basic::poll(e, i)?;
        let (r, c) = (i % m, i / m);
        let k = index[i];
        let mut neighbours = [usize::MAX; 4];
        if c > 0 {
            neighbours[0] = i - m;
        }
        if r > 0 {
            neighbours[1] = i - 1;
        }
        if r + 1 < m {
            neighbours[2] = i + 1;
        }
        if c + 1 < n {
            neighbours[3] = i + m;
        }
        let mut degree = 0.;
        let mut entries: Vec<(usize, f64)> = Vec::with_capacity(5);
        for &q in &neighbours {
            if q == usize::MAX {
                continue;
            }
            degree += 1.;
            if mask[q] != 0 {
                entries.push((index[q], -1.));
            } else {
                rhs[k] += data[q];
            }
        }
        entries.push((k, degree));
        // Lower triangle only (the factorization reads Side::Lower).
        entries.retain(|p| p.0 >= k);
        entries.sort_unstable_by_key(|p| p.0);
        for (row, v) in entries {
            row_idx.push(row);
            vals.push(v);
        }
        col_ptr.push(row_idx.len());
    }
    let symbolic =
        SymbolicSparseColMatRef::new_checked(unknowns, unknowns, &col_ptr, None, &row_idx);
    let matrix = SparseColMatRef::new(symbolic, &vals);
    e.check_cancel()?;
    let llt = matrix
        .sp_cholesky(Side::Lower)
        .map_err(|_| format!("{name}: the Laplace system could not be factorized"))?;
    e.check_cancel()?;
    llt.solve_in_place(faer::MatMut::from_column_major_slice_mut(
        &mut rhs, unknowns, 1,
    ));
    for (i, &b) in mask.iter().enumerate() {
        if b != 0 {
            out[i] = rhs[index[i]];
        }
    }
    Ok(out)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_roi_math` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_roi_math, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_roi_math::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_roi_math::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
