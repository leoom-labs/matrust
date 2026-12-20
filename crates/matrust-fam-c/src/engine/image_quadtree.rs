//! Quadtree decomposition: qtdecomp, qtgetblk and qtsetblk. Behaviour follows
//! the public MathWorks reference pages (split rule, threshold scaling for
//! uint8/uint16, mindim/maxdim, function-handle form on stacked blocks, block
//! order of find(S==dim)); no MathWorks code. Expected values: GNU Octave image
//! package outputs (tool/refs/image/image_quadtree.m) and an independent NumPy
//! recursion (tool/refs/image/image_quadtree.py).
//!
//! Blocks whose side is odd (or 1) cannot be split further; they stay whole, as
//! the reference page describes for sizes that are not powers of two. A
//! non-square image is first tiled by squares of its smaller side, which must
//! divide the larger one. All outputs are admitted against the element limits
//! before allocation and the loops poll the cancellation flag.
use super::image_basic::{self as basic, Img, Kind};
use super::image_blocks::{first_output, handle};
use super::{Engine, Execution, Value};
use crate::sparse::SparseMatrix;
use crate::{Array, FunctionHandle, Matrix, NumericClass, Result};

pub fn handles(name: &str) -> bool {
    matches!(name, "qtdecomp" | "qtgetblk" | "qtsetblk")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let max = if name == "qtgetblk" { 3 } else { 1 };
    if count > max {
        return Err(format!("{name}: too many output arguments"));
    }
    let values = match name {
        "qtdecomp" => vec![qtdecomp(e, a, out)?],
        "qtgetblk" => qtgetblk(e, a, count)?,
        "qtsetblk" => vec![qtsetblk(e, a)?],
        _ => unreachable!("claimed name"),
    };
    e.check_cancel()?;
    Ok(values)
}

// ------------------------------------------------------------------ helpers

fn arity(name: &str, a: &[Value], lo: usize, hi: usize) -> Result<()> {
    if a.len() < lo {
        return Err(format!("{name}: not enough input arguments"));
    }
    if a.len() > hi {
        return Err(format!("{name}: too many input arguments"));
    }
    Ok(())
}

/// A 2-D numeric or logical image (not sparse, not text).
fn plane(e: &Engine, name: &str, v: &Value) -> Result<Img> {
    if v.dims().len() > 2 {
        return Err(format!("{name}: I must be a 2-D matrix"));
    }
    if basic::text(e, v).is_some() {
        return Err(format!("{name}: I must be a numeric or logical matrix"));
    }
    if matches!(v, Value::Container(Array::Sparse(_))) {
        return Err(format!("{name}: I must be a full (not sparse) matrix"));
    }
    basic::image(e, name, v)
}

/// A positive integer scalar.
fn positive_int(name: &str, what: &str, v: &Value) -> Result<usize> {
    match basic::numbers(v).as_deref() {
        Some([x]) if *x >= 1. && x.fract() == 0. && *x <= 1e15 => Ok(*x as usize),
        _ => Err(format!("{name}: {what} must be a positive integer scalar")),
    }
}

fn column(values: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        values.len(),
        1,
        values,
    )?))
}

fn admit(e: &Engine, name: &str, h: usize, w: usize, c: usize) -> Result<()> {
    basic::admit(name, h, w, c)?;
    e.preflight_elements(h * w * c)
}

// ----------------------------------------------------------------- qtdecomp

enum Rule {
    /// Split when max - min > threshold; never below mindim, always above maxdim.
    Threshold { t: f64, min: usize, max: usize },
    Fun {
        fun: FunctionHandle,
        extra: Vec<Value>,
    },
}

fn rule(e: &Engine, image: &Img, a: &[Value]) -> Result<Rule> {
    let name = "qtdecomp";
    let Some(second) = a.get(1) else {
        return Ok(Rule::Threshold {
            t: 0.,
            min: 1,
            max: usize::MAX,
        });
    };
    if matches!(second, Value::Container(Array::Handle(_))) || basic::text(e, second).is_some() {
        return Ok(Rule::Fun {
            fun: handle(e, name, second)?,
            extra: a[2..].to_vec(),
        });
    }
    arity(name, a, 1, 3)?;
    let t = match basic::numbers(second).as_deref() {
        Some([x]) if x.is_finite() && *x >= 0. => *x,
        _ => {
            return Err(format!(
                "{name}: threshold must be a nonnegative finite scalar"
            ));
        }
    };
    // The reference page scales the [0,1] threshold to the integer range.
    let t = match image.kind {
        Kind::Typed(NumericClass::Uint8) => t * 255.,
        Kind::Typed(NumericClass::Uint16) => t * 65535.,
        _ => t,
    };
    let (min, max) = match a.get(2) {
        None => (1, usize::MAX),
        Some(v) => {
            let n = basic::numbers(v).unwrap_or_default();
            let ok = |x: f64| x >= 1. && x.fract() == 0. && x <= 1e15;
            match n.as_slice() {
                [m] if ok(*m) => (*m as usize, usize::MAX),
                [m, x] if ok(*m) && ok(*x) && m <= x => {
                    let (min, max) = (*m as usize, *x as usize);
                    let side = image.h.min(image.w);
                    if side > 0
                        && (!side.is_multiple_of(min)
                            || !side.is_multiple_of(max)
                            || max % min != 0
                            || !(max / min).is_power_of_two()
                            || !(side / max).is_power_of_two())
                    {
                        return Err(format!(
                            "{name}: mindim and maxdim must divide the image side and be reachable by halving"
                        ));
                    }
                    (min, max)
                }
                _ => {
                    return Err(format!(
                        "{name}: the third argument must be mindim or [mindim maxdim] (positive integers, mindim <= maxdim)"
                    ));
                }
            }
        }
    };
    Ok(Rule::Threshold { t, min, max })
}

/// The range test of one m-by-m block with its upper-left corner at (r, c).
fn spread(image: &Img, r: usize, c: usize, m: usize) -> f64 {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for j in c..c + m {
        for &x in &image.data[r + j * image.h..r + m + j * image.h] {
            lo = lo.min(x);
            hi = hi.max(x);
        }
    }
    if hi >= lo { hi - lo } else { 0. }
}

/// The m-by-m-by-k stack of blocks passed to the split function.
fn stack(e: &Engine, image: &Img, blocks: &[(usize, usize)], m: usize) -> Result<Value> {
    let k = blocks.len();
    admit(e, "qtdecomp", m, m, k)?;
    let mut data = Vec::with_capacity(m * m * k);
    for (i, &(r, c)) in blocks.iter().enumerate() {
        basic::poll_column(e, i, m * m)?;
        for j in c..c + m {
            data.extend_from_slice(&image.data[r + j * image.h..r + m + j * image.h]);
        }
    }
    basic::to_value(
        e,
        Img {
            h: m,
            w: m,
            c: k,
            kind: image.kind,
            data,
        },
    )
}

fn qtdecomp(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let name = "qtdecomp";
    if a.is_empty() {
        return Err(format!("{name}: not enough input arguments"));
    }
    let image = plane(e, name, &a[0])?;
    let rule = rule(e, &image, a)?;
    let (h, w) = (image.h, image.w);
    // In the worst case every pixel contributes a three-word corner. Check
    // before constructing the decomposition's work lists or sparse output.
    if h.checked_mul(w)
        .and_then(|n| n.checked_mul(std::mem::size_of::<(usize, usize, f64)>()))
        .is_none_or(|bytes| bytes > super::limits::memory_bytes(&e.limits))
    {
        return Err(super::limits::memory_error(
            "qtdecomp: corner workspace",
            &e.limits,
        ));
    }
    let mut corners: Vec<(usize, usize, f64)> = Vec::new();
    if h > 0 && w > 0 {
        let mut m = h.min(w);
        if h % m != 0 || w % m != 0 {
            return Err(format!(
                "{name}: a {h}-by-{w} image cannot be tiled by square blocks of its smaller side {m}"
            ));
        }
        // Blocks of the current side m, upper-left corners in column-major order.
        let mut current: Vec<(usize, usize)> = (0..w / m)
            .flat_map(|bc| (0..h / m).map(move |br| (br * m, bc * m)))
            .collect();
        while !current.is_empty() {
            e.check_cancel()?;
            let divisible = m >= 2 && m.is_multiple_of(2);
            let split: Vec<bool> = match &rule {
                Rule::Threshold { t, min, max } => {
                    if !divisible || m / 2 < *min {
                        vec![false; current.len()]
                    } else {
                        let mut s = Vec::with_capacity(current.len());
                        for (i, &(r, c)) in current.iter().enumerate() {
                            basic::poll_column(e, i, m * m)?;
                            s.push(m > *max || spread(&image, r, c, m) > *t);
                        }
                        s
                    }
                }
                Rule::Fun { fun, extra } => {
                    if !divisible {
                        vec![false; current.len()]
                    } else {
                        let mut args = Vec::with_capacity(1 + extra.len());
                        args.push(stack(e, &image, &current, m)?);
                        args.extend_from_slice(extra);
                        let v = first_output(name, e.call_handle(fun, args, 1, None, out)?)?;
                        let flags = match basic::numbers(&v) {
                            Some(x) if x.len() == current.len() => x,
                            _ => {
                                return Err(format!(
                                    "{name}: fun must return a logical vector with one element per block ({})",
                                    current.len()
                                ));
                            }
                        };
                        flags.iter().map(|&x| x != 0. && !x.is_nan()).collect()
                    }
                }
            };
            let half = m / 2;
            let mut next = Vec::new();
            for (&(r, c), s) in current.iter().zip(split) {
                if s {
                    next.extend([(r, c), (r + half, c), (r, c + half), (r + half, c + half)]);
                } else {
                    corners.push((r, c, m as f64));
                }
            }
            next.sort_unstable_by_key(|&(r, c)| (c, r));
            current = next;
            m = half;
        }
    }
    let s = SparseMatrix::from_triplets(h, w, &corners, false, &e.cancel)?;
    Ok(Value::Container(Array::Sparse(s)))
}

// ------------------------------------------------------- qtgetblk / qtsetblk

/// Upper-left corners (row, column; 0-based) of the dim-by-dim blocks in S,
/// in column-major order (the order of find(S == dim)).
fn blocks(
    e: &Engine,
    name: &str,
    s: &Value,
    h: usize,
    w: usize,
    dim: usize,
) -> Result<Vec<(usize, usize)>> {
    let dims = s.dims();
    if dims.len() != 2 || dims[0] != h || dims[1] != w {
        return Err(format!(
            "{name}: S must be a {h}-by-{w} matrix (the size of I) returned by qtdecomp"
        ));
    }
    let target = dim as f64;
    let mut found: Vec<(usize, usize)> = match s {
        Value::Container(Array::Sparse(m)) => m
            .entries()
            .filter(|&(_, _, v)| v == target)
            .map(|(r, c, _)| (r, c))
            .collect(),
        other => {
            if basic::text(e, other).is_some() {
                return Err(format!("{name}: S must be numeric"));
            }
            let data = basic::numbers(other).ok_or_else(|| {
                format!("{name}: S must be a numeric matrix returned by qtdecomp")
            })?;
            data.iter()
                .enumerate()
                .filter(|&(_, &v)| v == target)
                .map(|(k, _)| (k % h.max(1), k / h.max(1)))
                .collect()
        }
    };
    found.sort_unstable_by_key(|&(r, c)| (c, r));
    for &(r, c) in &found {
        if r + dim > h || c + dim > w {
            return Err(format!(
                "{name}: the {dim}-by-{dim} block at ({}, {}) extends past the image",
                r + 1,
                c + 1
            ));
        }
    }
    Ok(found)
}

fn qtgetblk(e: &mut Engine, a: &[Value], count: usize) -> Result<Vec<Value>> {
    let name = "qtgetblk";
    arity(name, a, 3, 3)?;
    let image = plane(e, name, &a[0])?;
    let dim = positive_int(name, "dim", &a[2])?;
    let found = blocks(e, name, &a[1], image.h, image.w, dim)?;
    let k = found.len();
    if k == 0 {
        let vals = basic::to_value(
            e,
            Img {
                h: 0,
                w: 0,
                c: 1,
                kind: image.kind,
                data: Vec::new(),
            },
        )?;
        let empty =
            || -> Result<Value> { Ok(Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new())?)) };
        return Ok(match count {
            0 | 1 => vec![vals],
            2 => vec![vals, empty()?],
            _ => vec![vals, empty()?, empty()?],
        });
    }
    admit(e, name, dim, dim, k)?;
    let mut data = Vec::with_capacity(dim * dim * k);
    for (i, &(r, c)) in found.iter().enumerate() {
        basic::poll_column(e, i, dim * dim)?;
        for j in c..c + dim {
            data.extend_from_slice(&image.data[r + j * image.h..r + dim + j * image.h]);
        }
    }
    let vals = basic::to_value(
        e,
        Img {
            h: dim,
            w: dim,
            c: k,
            kind: image.kind,
            data,
        },
    )?;
    Ok(match count {
        0 | 1 => vec![vals],
        2 => vec![
            vals,
            column(
                found
                    .iter()
                    .map(|&(r, c)| (r + c * image.h + 1) as f64)
                    .collect(),
            )?,
        ],
        _ => vec![
            vals,
            column(found.iter().map(|&(r, _)| (r + 1) as f64).collect())?,
            column(found.iter().map(|&(_, c)| (c + 1) as f64).collect())?,
        ],
    })
}

fn qtsetblk(e: &mut Engine, a: &[Value]) -> Result<Value> {
    let name = "qtsetblk";
    arity(name, a, 4, 4)?;
    let mut image = plane(e, name, &a[0])?;
    let dim = positive_int(name, "dim", &a[2])?;
    let found = blocks(e, name, &a[1], image.h, image.w, dim)?;
    let k = found.len();
    if basic::text(e, &a[3]).is_some() {
        return Err(format!("{name}: vals must be numeric or logical"));
    }
    let vals = basic::image(e, name, &a[3])?;
    let empty = k == 0 && vals.data.is_empty();
    if !empty && (vals.h != dim || vals.w != dim || vals.c != k) {
        return Err(format!(
            "{name}: vals must be a {dim}-by-{dim}-by-{k} array (one block per {dim}-by-{dim} block in S)"
        ));
    }
    for (i, &(r, c)) in found.iter().enumerate() {
        basic::poll_column(e, i, dim * dim)?;
        let block = &vals.data[i * dim * dim..(i + 1) * dim * dim];
        for j in 0..dim {
            let dst = r + (c + j) * image.h;
            image.data[dst..dst + dim].copy_from_slice(&block[j * dim..(j + 1) * dim]);
        }
    }
    // J keeps the class of I (integers rounded and saturated).
    basic::to_value(e, image)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_quadtree` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_quadtree, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_quadtree::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_quadtree::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
