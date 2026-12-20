//! Structuring elements: `strel` and `offsetstrel` objects and plain
//! neighbourhood matrices, flat or non-flat, 2-D or 3-D.
use super::{Cx, numbers, scalar, text_of};
use crate::engine::Value;
use crate::{Array, LogicalMatrix, Matrix, Result, StructArray};
use std::sync::Arc;

/// Value of the language-object tag that marks a `strel` object.
pub(in crate::engine) const STREL_TAG: f64 = 5.;
/// Value of the language-object tag that marks an `offsetstrel` object.
pub const OFFSETSTREL_TAG: f64 = 6.;
/// Hidden field of a non-flat `strel` (heights of its members).
pub const HEIGHT_FIELD: &str = "NonflatHeight__";
/// Neighbourhood side limit (a 2001-by-2001 element).
const MAX_SIDE: usize = 2001;
/// Element count limit of an N-D neighbourhood (that of a 2001-by-2001 one).
const MAX_ELEMS: usize = MAX_SIDE * MAX_SIDE;

/// A flat 2-D neighbourhood in column-major order; the origin is element
/// (floor((rows+1)/2), floor((cols+1)/2)) (1-based).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Se {
    pub rows: usize,
    pub cols: usize,
    pub mask: Vec<bool>,
}
impl Se {
    fn from_points(points: &[(i64, i64)]) -> Self {
        // (dx, dy) with y pointing up; the result is centred on the origin.
        let hx = points.iter().map(|p| p.0.abs()).max().unwrap_or(0);
        let hy = points.iter().map(|p| p.1.abs()).max().unwrap_or(0);
        let rows = (2 * hy + 1) as usize;
        let cols = (2 * hx + 1) as usize;
        let mut mask = vec![false; rows * cols];
        for &(x, y) in points {
            let r = (hy - y) as usize;
            let c = (hx + x) as usize;
            mask[c * rows + r] = true;
        }
        Self { rows, cols, mask }
    }
    fn from_fn(half_rows: usize, half_cols: usize, f: impl Fn(i64, i64) -> bool) -> Self {
        let rows = 2 * half_rows + 1;
        let cols = 2 * half_cols + 1;
        let mut mask = Vec::with_capacity(rows * cols);
        for c in 0..cols {
            for r in 0..rows {
                mask.push(f(r as i64 - half_rows as i64, c as i64 - half_cols as i64));
            }
        }
        Self { rows, cols, mask }
    }
    fn filled(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            mask: vec![true; rows * cols],
        }
    }
    /// 0-based origin (row, col).
    pub fn origin(&self) -> (usize, usize) {
        (
            self.rows.saturating_sub(1) / 2,
            self.cols.saturating_sub(1) / 2,
        )
    }
    /// Member offsets (drow, dcol) from the origin, column-major order.
    pub fn offsets(&self) -> Vec<(isize, isize)> {
        let (r0, c0) = self.origin();
        let mut v = Vec::new();
        for c in 0..self.cols {
            for r in 0..self.rows {
                if self.mask[c * self.rows + r] {
                    v.push((r as isize - r0 as isize, c as isize - c0 as isize));
                }
            }
        }
        v
    }
    pub fn is_full(&self) -> bool {
        self.mask.iter().all(|&b| b)
    }
    /// The 3-by-3 square bwmorph uses.
    pub fn square3() -> Self {
        Self::filled(3, 3)
    }
}

fn integer(cx: &Cx, v: &Value, what: &str, min: f64) -> Result<usize> {
    let x = scalar(cx, v, what)?;
    if !(x >= min && x.fract() == 0. && x <= ((MAX_SIDE - 1) / 2) as f64) {
        return cx.err(format!(
            "{what} must be an integer from {min} to {}",
            (MAX_SIDE - 1) / 2
        ));
    }
    Ok(x as usize)
}

fn arity(cx: &Cx, shape: &str, args: &[Value], min: usize, max: usize) -> Result<()> {
    let n = args.len() - 1;
    if n < min || n > max {
        return cx.err(format!(
            "the '{shape}' shape takes {}",
            if min == max {
                format!("{min} argument{}", if min == 1 { "" } else { "s" })
            } else {
                format!("{min} to {max} arguments")
            }
        ));
    }
    Ok(())
}

/// The exact digital disk x^2 + y^2 <= r^2.
pub(super) fn exact_disk(r: usize) -> Se {
    let r2 = (r * r) as i64;
    Se::from_fn(r, r, |y, x| x * x + y * y <= r2)
}

/// Lattice directions (dx, dy) of the periodic lines for n = 4, 6, 8: the
/// direction sets are closed under 90-degree rotation and both flips.
fn directions(n: usize) -> &'static [(i64, i64)] {
    match n {
        4 => &[(1, 0), (1, 1), (0, 1), (-1, 1)],
        6 => &[(1, 0), (2, 1), (1, 2), (0, 1), (-1, 2), (-2, 1)],
        _ => &[
            (1, 0),
            (2, 1),
            (1, 1),
            (1, 2),
            (0, 1),
            (-1, 2),
            (-1, 1),
            (-2, 1),
        ],
    }
}

/// Inradius of the zonogon sum of segments of half-length `len[q]` in the
/// directions `theta[q]`: the support function sum len*|cos(theta - phi)| is
/// concave between its breakpoints, so its minimum is at a normal of one of
/// the segments.
fn inradius(theta: &[f64], len: &[f64]) -> f64 {
    theta
        .iter()
        .map(|t| {
            let phi = t + std::f64::consts::FRAC_PI_2;
            theta
                .iter()
                .zip(len)
                .map(|(u, l)| l * (u - phi).cos().abs())
                .sum::<f64>()
        })
        .fold(f64::INFINITY, f64::min)
}

/// Disk approximated by n periodic lines (Adams 1993; Jones & Soille 1996):
/// lines k*v, |k| <= p_v, in n lattice directions whose Minkowski sum is a
/// 2n-sided polygon of inradius a <= r, then dilated by the exact disk of
/// radius floor(r - a) so that the result reaches radius r.
pub(super) fn line_disk(r: usize, n: usize) -> Se {
    let dirs = directions(n);
    let theta: Vec<f64> = dirs
        .iter()
        .map(|&(x, y)| (y as f64).atan2(x as f64))
        .collect();
    let norm: Vec<f64> = dirs
        .iter()
        .map(|&(x, y)| ((x * x + y * y) as f64).sqrt())
        .collect();
    let unit = inradius(&theta, &vec![1.; n]);
    let half = r as f64 / unit;
    let reps: Vec<i64> = norm
        .iter()
        .map(|v| (half / v + 1e-9).floor() as i64)
        .collect();
    let lens: Vec<f64> = reps.iter().zip(&norm).map(|(k, v)| *k as f64 * v).collect();
    let a = inradius(&theta, &lens);
    let rest = (r as f64 - a + 1e-9).floor().max(0.) as i64;
    let mut points: std::collections::BTreeSet<(i64, i64)> = [(0, 0)].into();
    for (&(dx, dy), &k) in dirs.iter().zip(&reps) {
        if k == 0 {
            continue;
        }
        let mut next = std::collections::BTreeSet::new();
        for &(x, y) in &points {
            for i in -k..=k {
                next.insert((x + i * dx, y + i * dy));
            }
        }
        points = next;
    }
    let mut disk = Vec::new();
    for y in -rest..=rest {
        for x in -rest..=rest {
            if x * x + y * y <= rest * rest {
                disk.push((x, y));
            }
        }
    }
    let mut all = std::collections::BTreeSet::new();
    for &(x, y) in &points {
        for &(p, q) in &disk {
            all.insert((x + p, y + q));
        }
    }
    Se::from_points(&all.into_iter().collect::<Vec<_>>())
}

fn round_half_away(v: f64) -> i64 {
    (v.abs() + 0.5).floor().copysign(v) as i64
}

/// Digital line through the origin: along the major axis every integer t
/// with |t| <= round(((len-1)/2)*|cos| (or |sin|)), the minor coordinate
/// rounded half away from zero, so the element is symmetric about its centre.
pub(super) fn line(len: f64, deg: f64) -> Se {
    let ray = (len - 1.) / 2.;
    let t = deg.to_radians();
    let (s, c) = (t.sin(), t.cos());
    let mut points = Vec::new();
    if c.abs() >= s.abs() {
        let n = round_half_away(ray * c.abs());
        for i in -n..=n {
            points.push((i, round_half_away(i as f64 * s / c)));
        }
    } else {
        let n = round_half_away(ray * s.abs());
        for i in -n..=n {
            points.push((round_half_away(i as f64 * c / s), i));
        }
    }
    Se::from_points(&points)
}

/// Octagon of apothem r (a multiple of 3): |x|, |y| <= r and |x| + |y| <= 4r/3.
pub(super) fn octagon(r: usize) -> Se {
    let cut = (4 * r / 3) as i64;
    Se::from_fn(r, r, |y, x| x.abs() + y.abs() <= cut)
}

fn nhood_from(cx: &Cx, v: &Value) -> Result<Se> {
    let dims = v.dims();
    if dims.len() > 2 {
        return cx.err("only 2-D neighborhoods are supported");
    }
    let values = numbers(cx, v, "the neighborhood")?;
    if values.iter().any(|x| x.is_nan()) {
        return cx.err("the neighborhood must not contain NaN");
    }
    if dims[0] > MAX_SIDE || dims[1] > MAX_SIDE {
        return cx.err(format!("neighborhood sides are limited to {MAX_SIDE}"));
    }
    Ok(Se {
        rows: dims[0],
        cols: dims[1],
        mask: values.iter().map(|&x| x != 0.).collect(),
    })
}

/// A strel object, or a plain logical/numeric neighbourhood, as an element.
pub(super) fn se_arg(cx: &Cx, v: &Value) -> Result<Se> {
    if let Value::Container(Array::Struct(s)) = v {
        if !is_strel(s) {
            return cx
                .err("the structuring element must be a strel object or a neighborhood matrix");
        }
        let f = s
            .field_index("Neighborhood")
            .ok_or("strel without Neighborhood")?;
        return nhood_from(cx, &Value::from(s.get(f, 0)?.as_ref().clone()));
    }
    nhood_from(cx, v)
}

pub(super) fn is_strel(s: &StructArray) -> bool {
    s.len() == 1
        && s.field_index(crate::engine::lang_more::TAG)
            .and_then(|f| s.get(f, 0).ok())
            .is_some_and(|v| matches!(v.as_ref(), Array::Numeric(m) if m.data() == [STREL_TAG]))
}

/// An N-D (at most 3-D) structuring element in column-major order; flat when
/// `height` is None. The origin is element floor((size + 1)/2) (1-based)
/// along every axis, as for `Se`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Elem {
    pub dims: [usize; 3],
    pub mask: Vec<bool>,
    /// Height of every element (members only are read).
    pub height: Option<Vec<f64>>,
    /// Number of dimensions it reports (2 or 3).
    pub ndims: usize,
}
/// One member of an element: offset from the origin (row, col, page) and height.
pub(super) type Member = ([isize; 3], f64);
impl Elem {
    fn from_fn(dims: [usize; 3], f: impl Fn([i64; 3]) -> bool) -> Self {
        let mut mask = Vec::with_capacity(dims.iter().product());
        for p in 0..dims[2] {
            for c in 0..dims[1] {
                for r in 0..dims[0] {
                    mask.push(f([r as i64, c as i64, p as i64]));
                }
            }
        }
        Self::flat(dims, mask)
    }
    fn filled(dims: [usize; 3]) -> Self {
        Self::flat(dims, vec![true; dims.iter().product()])
    }
    fn flat(dims: [usize; 3], mask: Vec<bool>) -> Self {
        Self {
            dims,
            mask,
            height: None,
            ndims: if dims[2] == 1 { 2 } else { 3 },
        }
    }
    pub fn from_se(se: Se) -> Self {
        Self::flat([se.rows, se.cols, 1], se.mask)
    }
    /// 0-based origin along each axis.
    pub fn origin(&self) -> [usize; 3] {
        self.dims.map(|s| s.saturating_sub(1) / 2)
    }
    /// Members in column-major order with their heights (0 when flat).
    pub fn members(&self) -> Vec<Member> {
        let o = self.origin();
        let [rows, cols, _] = self.dims;
        let mut v = Vec::new();
        for (k, &m) in self.mask.iter().enumerate() {
            if m {
                let (r, c, p) = (k % rows, (k / rows) % cols, k / (rows * cols));
                let h = self.height.as_ref().map_or(0., |h| h[k]);
                v.push((
                    [
                        r as isize - o[0] as isize,
                        c as isize - o[1] as isize,
                        p as isize - o[2] as isize,
                    ],
                    h,
                ));
            }
        }
        v
    }
    pub fn is_flat(&self) -> bool {
        self.height.is_none()
    }
    /// The element as a flat 2-D `Se` when it is one.
    pub fn flat_2d(&self) -> Option<Se> {
        (self.is_flat() && self.dims[2] == 1).then(|| Se {
            rows: self.dims[0],
            cols: self.dims[1],
            mask: self.mask.clone(),
        })
    }
}

/// Refuses neighbourhoods above MAX_SIDE per side or MAX_ELEMS elements.
fn limit(cx: &Cx, dims: &[usize]) -> Result<()> {
    let n = dims.iter().try_fold(1usize, |a, &d| a.checked_mul(d));
    if dims.iter().any(|&d| d > MAX_SIDE) || n.is_none_or(|n| n > MAX_ELEMS) {
        return cx.err(format!(
            "structuring elements are limited to {MAX_SIDE} per side and {MAX_ELEMS} elements"
        ));
    }
    Ok(())
}

/// Two integers [row col] (an offset vector).
fn offset_pair(cx: &Cx, v: &Value, what: &str) -> Result<(i64, i64)> {
    let x = numbers(cx, v, what)?;
    let ok = |v: f64| v.fract() == 0. && v.abs() <= ((MAX_SIDE - 1) / 2) as f64;
    match x.as_slice() {
        [r, c] if ok(*r) && ok(*c) => Ok((*r as i64, *c as i64)),
        _ => cx.err(format!(
            "{what} must be a two-element integer vector [row col] (entries at most {} in size)",
            (MAX_SIDE - 1) / 2
        )),
    }
}

/// A numeric array of at most 3 dimensions: its padded size and values.
fn nd_values(cx: &Cx, v: &Value, what: &str) -> Result<([usize; 3], Vec<f64>)> {
    let dims = v.dims();
    if dims.len() > 3 {
        return cx.err(format!("{what} must have at most 3 dimensions"));
    }
    limit(cx, &dims)?;
    let values = numbers(cx, v, what)?;
    if values.iter().any(|x| x.is_nan()) {
        return cx.err(format!("{what} must not contain NaN"));
    }
    Ok((
        [dims[0], dims[1], dims.get(2).copied().unwrap_or(1)],
        values,
    ))
}

fn nd_from(cx: &Cx, v: &Value, what: &str) -> Result<Elem> {
    let (dims, values) = nd_values(cx, v, what)?;
    Ok(Elem::flat(dims, values.iter().map(|&x| x != 0.).collect()))
}

/// Offsets of an offsetstrel: -Inf marks a non-member.
fn offsets_from(cx: &Cx, v: &Value) -> Result<Elem> {
    let (dims, values) = nd_values(cx, v, "the offset")?;
    if values.contains(&f64::INFINITY) {
        return cx.err("the offset must not contain Inf (use -Inf outside the element)");
    }
    let mut el = Elem::flat(
        dims,
        values.iter().map(|&x| x > f64::NEG_INFINITY).collect(),
    );
    el.height = Some(
        values
            .iter()
            .map(|&x| if x.is_finite() { x } else { 0. })
            .collect(),
    );
    Ok(el)
}

/// ('ball', R, H[, N]) of strel and offsetstrel: the exact disk x^2 + y^2 <=
/// R^2 with the ellipsoid heights H*sqrt(1 - (x^2 + y^2)/R^2). N (default 8,
/// even) only selects how MATLAB approximates the ball; every N gives the
/// exact ball here.
fn ball(cx: &Cx, args: &[Value]) -> Result<Elem> {
    let r = integer(cx, &args[1], "the radius", 0.)?;
    let h = scalar(cx, &args[2], "the height")?;
    if !h.is_finite() {
        return cx.err("the height must be finite");
    }
    if let Some(n) = args.get(3) {
        let n = scalar(cx, n, "n")?;
        if !(n >= 0. && n.fract() == 0. && n % 2. == 0. && n <= 1e6) {
            return cx.err("n must be a nonnegative even integer");
        }
    }
    let disk = exact_disk(r);
    let ri = r as i64;
    let rf = r as f64;
    let mut height = Vec::with_capacity(disk.mask.len());
    for c in 0..disk.cols as i64 {
        for row in 0..disk.rows as i64 {
            let (x, y) = ((c - ri) as f64, (row - ri) as f64);
            height.push(if r == 0 {
                h
            } else {
                h * (1. - (x * x + y * y) / (rf * rf)).max(0.).sqrt()
            });
        }
    }
    let mut el = Elem::from_se(disk);
    el.height = Some(height);
    Ok(el)
}

fn tag_of(s: &StructArray) -> Option<f64> {
    if s.len() != 1 {
        return None;
    }
    match s
        .get(s.field_index(crate::engine::lang_more::TAG)?, 0)
        .ok()?
        .as_ref()
    {
        Array::Numeric(m) if m.data().len() == 1 => Some(m.data()[0]),
        _ => None,
    }
}

fn field(s: &StructArray, name: &str) -> Result<Value> {
    let f = s
        .field_index(name)
        .ok_or_else(|| format!("structuring element without {name}"))?;
    Ok(Value::from(s.get(f, 0)?.as_ref().clone()))
}

/// Any structuring element: a strel or offsetstrel object, or a plain
/// logical/numeric neighbourhood of up to 3 dimensions.
pub(super) fn elem_arg(cx: &Cx, v: &Value) -> Result<Elem> {
    if let Value::Container(Array::Struct(s)) = v {
        match tag_of(s) {
            Some(STREL_TAG) => {
                let mut el = nd_from(cx, &field(s, "Neighborhood")?, "the neighborhood")?;
                if s.field_index(HEIGHT_FIELD).is_some() {
                    el.height = Some(numbers(cx, &field(s, HEIGHT_FIELD)?, "the height")?);
                }
                return Ok(el);
            }
            Some(OFFSETSTREL_TAG) => return offsets_from(cx, &field(s, "Offset")?),
            _ => {
                return cx.err(
                    "the structuring element must be a strel or offsetstrel object or a neighborhood array",
                );
            }
        }
    }
    nd_from(cx, v, "the neighborhood")
}

fn dims_of(el: &Elem) -> Vec<usize> {
    if el.dims[2] == 1 {
        el.dims[..2].to_vec()
    } else {
        el.dims.to_vec()
    }
}

/// A strel object of any element: Neighborhood, Dimensionality and, when
/// non-flat, the hidden heights.
fn elem_object(cx: &Cx, el: &Elem) -> Result<Value> {
    let dims = dims_of(el);
    let bytes = el.mask.iter().map(|&b| u8::from(b)).collect();
    let nhood =
        LogicalMatrix::from_column_vec(el.dims[0], el.dims[1] * el.dims[2], bytes, cx.cancel)?
            .with_dims(&dims)?;
    let mut names = vec!["Neighborhood".to_string(), "Dimensionality".to_string()];
    let mut slots = vec![
        Arc::new(Array::Logical(nhood)),
        Arc::new(Array::Numeric(Matrix::scalar(el.ndims as f64))),
    ];
    if let Some(h) = &el.height {
        let m = Matrix::from_column_vec(el.dims[0], el.dims[1] * el.dims[2], h.clone())?
            .with_dims(&dims)?;
        names.push(HEIGHT_FIELD.to_string());
        slots.push(Arc::new(Array::Numeric(m)));
    }
    names.push(crate::engine::lang_more::TAG.to_string());
    slots.push(Arc::new(Array::Numeric(Matrix::scalar(STREL_TAG))));
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, cx.cancel,
    )?)))
}

/// An offsetstrel object: Offset (heights, -Inf outside) and Dimensionality.
fn offset_object(cx: &Cx, el: &Elem) -> Result<Value> {
    let dims = dims_of(el);
    let data = el
        .mask
        .iter()
        .enumerate()
        .map(|(k, &m)| {
            if m {
                el.height.as_ref().map_or(0., |h| h[k])
            } else {
                f64::NEG_INFINITY
            }
        })
        .collect();
    let offset =
        Matrix::from_column_vec(el.dims[0], el.dims[1] * el.dims[2], data)?.with_dims(&dims)?;
    let names = vec![
        "Offset".to_string(),
        "Dimensionality".to_string(),
        crate::engine::lang_more::TAG.to_string(),
    ];
    let slots = vec![
        Arc::new(Array::Numeric(offset)),
        Arc::new(Array::Numeric(Matrix::scalar(el.ndims as f64))),
        Arc::new(Array::Numeric(Matrix::scalar(OFFSETSTREL_TAG))),
    ];
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, cx.cancel,
    )?)))
}

/// `offsetstrel('ball', R, H[, N])`, `offsetstrel(OFFSET)` or
/// `offsetstrel('arbitrary', OFFSET)`.
pub(super) fn offsetstrel(cx: &Cx, args: &[Value]) -> Result<Value> {
    let Some(shape) = text_of(&args[0]) else {
        if args.len() > 1 {
            return cx.err("expected offsetstrel(offset) or offsetstrel(shape, parameters)");
        }
        if let Value::Container(Array::Struct(s)) = &args[0]
            && tag_of(s) == Some(OFFSETSTREL_TAG)
        {
            return Ok(args[0].clone());
        }
        return offset_object(cx, &offsets_from(cx, &args[0])?);
    };
    let lower = shape.to_ascii_lowercase();
    let el = match lower.as_str() {
        "ball" => {
            arity(cx, &lower, args, 2, 3)?;
            ball(cx, args)?
        }
        "arbitrary" => {
            arity(cx, &lower, args, 1, 1)?;
            offsets_from(cx, &args[1])?
        }
        _ => {
            return cx.err(format!(
                "unknown shape '{shape}' (expected 'ball' or 'arbitrary')"
            ));
        }
    };
    offset_object(cx, &el)
}

pub(super) fn strel(cx: &Cx, args: &[Value]) -> Result<Value> {
    let Some(shape) = text_of(&args[0]) else {
        if args.len() > 1 {
            return cx.err("expected strel(nhood) or strel(shape, parameters)");
        }
        if let Value::Container(Array::Struct(s)) = &args[0]
            && is_strel(s)
        {
            return Ok(args[0].clone());
        }
        let el = nd_from(cx, &args[0], "the neighborhood")?;
        return elem_object(cx, &el);
    };
    let lower = shape.to_ascii_lowercase();
    let se = match lower.as_str() {
        "arbitrary" => {
            arity(cx, &lower, args, 1, 2)?;
            let mut el = nd_from(cx, &args[1], "the neighborhood")?;
            if let Some(h) = args.get(2) {
                if h.dims() != args[1].dims() {
                    return cx.err("the height must have the size of the neighborhood");
                }
                let h = numbers(cx, h, "the height")?;
                if h.iter().any(|x| !x.is_finite()) {
                    return cx.err("the height must be finite");
                }
                el.height = Some(h);
            }
            return elem_object(cx, &el);
        }
        "square" => {
            arity(cx, &lower, args, 1, 1)?;
            let w = integer(cx, &args[1], "the width", 0.)?;
            let w = w.min(MAX_SIDE);
            Se::filled(w, w)
        }
        "rectangle" => {
            arity(cx, &lower, args, 1, 1)?;
            let mn = numbers(cx, &args[1], "the size")?;
            let ok = |v: f64| v >= 0. && v.fract() == 0. && v <= MAX_SIDE as f64;
            match mn.as_slice() {
                [m, n] if ok(*m) && ok(*n) => Se::filled(*m as usize, *n as usize),
                _ => return cx.err("the size must be [m n] with nonnegative integers"),
            }
        }
        "diamond" => {
            arity(cx, &lower, args, 1, 1)?;
            let r = integer(cx, &args[1], "the radius", 0.)? as i64;
            Se::from_fn(r as usize, r as usize, |y, x| x.abs() + y.abs() <= r)
        }
        "disk" => {
            arity(cx, &lower, args, 1, 2)?;
            let r = integer(cx, &args[1], "the radius", 0.)?;
            let n = match args.get(2) {
                None => 4.,
                Some(v) => scalar(cx, v, "n")?,
            };
            match n {
                0. => exact_disk(r),
                4. | 6. | 8. if r == 0 => exact_disk(0),
                4. | 6. | 8. => line_disk(r, n as usize),
                _ => return cx.err("n must be 0, 4, 6 or 8"),
            }
        }
        "line" => {
            arity(cx, &lower, args, 2, 2)?;
            let len = scalar(cx, &args[1], "the length")?;
            let deg = scalar(cx, &args[2], "the angle")?;
            if !(len > 0. && len <= MAX_SIDE as f64) || !deg.is_finite() {
                return cx.err(format!(
                    "the length must be positive (at most {MAX_SIDE}) and the angle finite"
                ));
            }
            line(len, deg)
        }
        "octagon" => {
            arity(cx, &lower, args, 1, 1)?;
            let r = integer(cx, &args[1], "the size", 0.)?;
            if r % 3 != 0 {
                return cx.err("the octagon size must be a nonnegative multiple of 3");
            }
            octagon(r)
        }
        "sphere" => {
            arity(cx, &lower, args, 1, 1)?;
            let r = integer(cx, &args[1], "the radius", 0.)?;
            let side = 2 * r + 1;
            limit(cx, &[side, side, side])?;
            let r = r as i64;
            let el = Elem::from_fn([side; 3], |p| {
                let (x, y, z) = (p[0] - r, p[1] - r, p[2] - r);
                x * x + y * y + z * z <= r * r
            });
            return elem_object(cx, &el);
        }
        "cube" => {
            arity(cx, &lower, args, 1, 1)?;
            let w = integer(cx, &args[1], "the width", 0.)?;
            limit(cx, &[w, w, w])?;
            return elem_object(cx, &Elem::filled([w, w, w]));
        }
        "cuboid" => {
            arity(cx, &lower, args, 1, 1)?;
            let v = numbers(cx, &args[1], "the size")?;
            let ok = |v: f64| v >= 0. && v.fract() == 0. && v <= MAX_SIDE as f64;
            let [m, n, p] = v.as_slice() else {
                return cx.err("the size must be [m n p] with nonnegative integers");
            };
            if !(ok(*m) && ok(*n) && ok(*p)) {
                return cx.err("the size must be [m n p] with nonnegative integers");
            }
            let dims = [*m as usize, *n as usize, *p as usize];
            limit(cx, &dims)?;
            return elem_object(cx, &Elem::filled(dims));
        }
        "periodicline" => {
            arity(cx, &lower, args, 2, 2)?;
            let p = integer(cx, &args[1], "P", 0.)? as i64;
            let (vr, vc) = offset_pair(cx, &args[2], "V")?;
            limit(
                cx,
                &[
                    (2 * p * vr.abs() + 1) as usize,
                    (2 * p * vc.abs() + 1) as usize,
                ],
            )?;
            let points: Vec<(i64, i64)> = (-p..=p).map(|k| (k * vc, -k * vr)).collect();
            Se::from_points(&points)
        }
        "pair" => {
            arity(cx, &lower, args, 1, 1)?;
            let (r, c) = offset_pair(cx, &args[1], "the offset")?;
            limit(
                cx,
                &[(2 * r.abs() + 1) as usize, (2 * c.abs() + 1) as usize],
            )?;
            Se::from_points(&[(0, 0), (c, -r)])
        }
        "ball" => {
            arity(cx, &lower, args, 2, 3)?;
            return elem_object(cx, &ball(cx, args)?);
        }
        _ => return cx.err(format!("unknown shape '{shape}'")),
    };
    elem_object(cx, &Elem::from_se(se))
}
