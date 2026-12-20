//! Dice, Jaccard, and boundary F1 for segmentations.
//! Numerical references: tool/refs/image/image_seg_metrics.py.
use super::{Engine, Execution, Value, image_basic as basic};
use crate::{Array, Matrix, Result};
use std::sync::Arc;

pub fn handles(name: &str) -> bool {
    matches!(name, "dice" | "jaccard" | "bfscore")
}

enum Body {
    Logical(Vec<u8>),
    Double(Vec<f64>),
    Codes(Vec<u32>, Arc<Vec<String>>),
}

struct Input {
    dims: Vec<usize>,
    body: Body,
}

struct Counts {
    inter: u64,
    na: u64,
    nb: u64,
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    let (max_in, max_out) = if name == "bfscore" { (3, 3) } else { (2, 1) };
    if a.len() < 2 {
        return Err(format!("{name}: not enough input arguments"));
    }
    if a.len() > max_in {
        return Err(format!("{name}: too many input arguments"));
    }
    if count > max_out {
        return Err(format!("{name}: too many output arguments"));
    }
    let x = read(e, name, &a[0])?;
    let y = read(e, name, &a[1])?;
    if x.dims != y.dims {
        return Err(format!("{name}: inputs must have the same size"));
    }
    if !same_kind(&x.body, &y.body) {
        return Err(format!("{name}: inputs must have the same class"));
    }
    if let (Body::Codes(_, left), Body::Codes(_, right)) = (&x.body, &y.body)
        && left.as_slice() != right.as_slice()
    {
        return Err(format!(
            "{name}: categorical inputs must have the same categories"
        ));
    }
    if name == "bfscore" && !(2..=3).contains(&x.dims.len()) {
        return Err(format!("{name}: input must be 2-D or 3-D"));
    }
    let threshold = if name == "bfscore" && a.len() == 3 {
        positive_scalar(name, &a[2])?
    } else {
        default_threshold(&x.dims)
    };
    let (left, right, n_classes) = ids(e, name, &x.body, &y.body)?;
    if n_classes == 0 {
        let nan = [f64::NAN];
        return pack(count, &[&nan, &nan, &nan]);
    }
    e.preflight_elements(n_classes)?;
    let tallies = tally(e, &left, &right, n_classes)?;
    if name == "dice" {
        return pack(count, &[&dice_of(&tallies)]);
    }
    if name == "jaccard" {
        return pack(count, &[&jaccard_of(&tallies)]);
    }
    let n = left.len();
    if n.checked_mul(n_classes)
        .is_none_or(|work| work > 256_000_000)
    {
        return Err(format!("{name}: work limit exceeded"));
    }
    let scratch = n
        .checked_mul(12)
        .ok_or_else(|| super::limits::memory_error("Statement", &e.limits))?;
    e.preflight_elements(scratch)?;
    let (score, precision, recall) = boundary_f(e, &left, &right, &x.dims, threshold, &tallies)?;
    pack(count, &[&score, &precision, &recall])
}

fn read(e: &Engine, name: &str, v: &Value) -> Result<Input> {
    let dims = v.dims().to_vec();
    let n = dims
        .iter()
        .try_fold(1usize, |acc, &dim| acc.checked_mul(dim))
        .ok_or_else(|| format!("{name}: image size overflow"))?;
    e.preflight_elements(n)?;
    let body = match v {
        Value::Logical(m) | Value::Container(Array::Logical(m)) => Body::Logical(m.data().to_vec()),
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => Body::Double(m.data().to_vec()),
        Value::Container(Array::Categorical(c)) => {
            Body::Codes(c.codes().to_vec(), Arc::clone(c.categories()))
        }
        _ => {
            return Err(format!(
                "{name}: inputs must have class logical, double, or categorical"
            ));
        }
    };
    Ok(Input { dims, body })
}

fn same_kind(a: &Body, b: &Body) -> bool {
    matches!(
        (a, b),
        (Body::Logical(_), Body::Logical(_))
            | (Body::Double(_), Body::Double(_))
            | (Body::Codes(_, _), Body::Codes(_, _))
    )
}

fn positive_scalar(name: &str, v: &Value) -> Result<f64> {
    let err = || format!("{name}: threshold must be a positive scalar");
    let x = basic::numbers(v).ok_or_else(err)?;
    if x.len() != 1 || !(x[0].is_finite() && x[0] > 0.0) {
        return Err(err());
    }
    Ok(x[0])
}

/// 0.75% of the diagonal of the dimension lengths, not of length minus one.
fn default_threshold(dims: &[usize]) -> f64 {
    let sum = dims.iter().map(|&d| (d as f64) * (d as f64)).sum::<f64>();
    0.0075 * sum.sqrt()
}

fn ids(e: &Engine, name: &str, a: &Body, b: &Body) -> Result<(Vec<u32>, Vec<u32>, usize)> {
    match (a, b) {
        (Body::Logical(x), Body::Logical(y)) => Ok((bits(e, x)?, bits(e, y)?, 1)),
        (Body::Double(x), Body::Double(y)) => {
            let (left, max_left) = label_ids(e, name, x)?;
            let (right, max_right) = label_ids(e, name, y)?;
            Ok((left, right, max_left.max(max_right)))
        }
        (Body::Codes(x, names), Body::Codes(y, _)) => Ok((x.clone(), y.clone(), names.len())),
        _ => Err(format!("{name}: inputs must have the same class")),
    }
}

fn bits(e: &Engine, data: &[u8]) -> Result<Vec<u32>> {
    let mut ids = Vec::with_capacity(data.len());
    for (i, &v) in data.iter().enumerate() {
        basic::poll(e, i)?;
        ids.push(u32::from(v != 0));
    }
    Ok(ids)
}

/// Label 0 is background. Non-finite, negative, and non-integer values are
/// rejected. A finite integer past the element budget is a memory error.
fn label_ids(e: &Engine, name: &str, data: &[f64]) -> Result<(Vec<u32>, usize)> {
    let limit = super::limits::memory_units(&e.limits) as f64;
    let mut ids = Vec::with_capacity(data.len());
    let mut max = 0u32;
    for (i, &x) in data.iter().enumerate() {
        basic::poll(e, i)?;
        if !x.is_finite() || x < 0.0 || x.fract() != 0.0 {
            return Err(format!(
                "{name}: label images must contain nonnegative integers"
            ));
        }
        if x > limit || x > u32::MAX as f64 {
            return Err(super::limits::memory_error("Statement", &e.limits));
        }
        let id = x as u32;
        max = max.max(id);
        ids.push(id);
    }
    Ok((ids, max as usize))
}

fn tally(e: &Engine, left: &[u32], right: &[u32], n_classes: usize) -> Result<Vec<Counts>> {
    let mut counts = Vec::with_capacity(n_classes);
    for _ in 0..n_classes {
        counts.push(Counts {
            inter: 0,
            na: 0,
            nb: 0,
        });
    }
    for i in 0..left.len() {
        basic::poll(e, i)?;
        let a = class_id(left[i], n_classes);
        let b = class_id(right[i], n_classes);
        if a != 0 {
            counts[a as usize - 1].na += 1;
        }
        if b != 0 {
            counts[b as usize - 1].nb += 1;
        }
        if a != 0 && a == b {
            counts[a as usize - 1].inter += 1;
        }
    }
    Ok(counts)
}

fn class_id(id: u32, n_classes: usize) -> u32 {
    if id as usize > n_classes { 0 } else { id }
}

fn dice_of(counts: &[Counts]) -> Vec<f64> {
    counts
        .iter()
        .map(|c| {
            let den = c.na + c.nb;
            if den == 0 {
                f64::NAN
            } else {
                2.0 * c.inter as f64 / den as f64
            }
        })
        .collect()
}

fn jaccard_of(counts: &[Counts]) -> Vec<f64> {
    counts
        .iter()
        .map(|c| {
            let den = c.na + c.nb - c.inter;
            if den == 0 {
                f64::NAN
            } else {
                c.inter as f64 / den as f64
            }
        })
        .collect()
}

fn boundary_f(
    e: &Engine,
    pred: &[u32],
    truth: &[u32],
    dims: &[usize],
    threshold: f64,
    counts: &[Counts],
) -> Result<(Vec<f64>, Vec<f64>, Vec<f64>)> {
    let mut score = Vec::with_capacity(counts.len());
    let mut precision = Vec::with_capacity(counts.len());
    let mut recall = Vec::with_capacity(counts.len());
    for (k, c) in counts.iter().enumerate() {
        if c.na == 0 && c.nb == 0 {
            score.push(f64::NAN);
            precision.push(f64::NAN);
            recall.push(f64::NAN);
            continue;
        }
        let class = (k + 1) as u32;
        let (s, p, r) = bf_pair(
            e,
            &class_mask(e, pred, class)?,
            &class_mask(e, truth, class)?,
            dims,
            threshold,
        )?;
        score.push(s);
        precision.push(p);
        recall.push(r);
    }
    Ok((score, precision, recall))
}

fn class_mask(e: &Engine, ids: &[u32], class: u32) -> Result<Vec<bool>> {
    let mut mask = Vec::with_capacity(ids.len());
    for (i, &id) in ids.iter().enumerate() {
        basic::poll(e, i)?;
        mask.push(id == class);
    }
    Ok(mask)
}

/// One empty boundary makes its ratio and the score NaN, and the other ratio 0.
/// Both empty is all NaN. Precision and recall both 0 score as 0.
fn bf_pair(
    e: &Engine,
    pred: &[bool],
    truth: &[bool],
    dims: &[usize],
    threshold: f64,
) -> Result<(f64, f64, f64)> {
    let pred_edge = perimeter(e, pred, dims)?;
    let truth_edge = perimeter(e, truth, dims)?;
    let pred_n = pred_edge.iter().filter(|&&on| on).count();
    let truth_n = truth_edge.iter().filter(|&&on| on).count();
    if pred_n == 0 && truth_n == 0 {
        return Ok((f64::NAN, f64::NAN, f64::NAN));
    }
    let far = sentinel(dims);
    let precision = if pred_n == 0 {
        f64::NAN
    } else if truth_n == 0 {
        0.0
    } else {
        let dist = edt(e, &truth_edge, dims)?;
        matched(e, &pred_edge, &dist, threshold, far)?
    };
    let recall = if truth_n == 0 {
        f64::NAN
    } else if pred_n == 0 {
        0.0
    } else {
        let dist = edt(e, &pred_edge, dims)?;
        matched(e, &truth_edge, &dist, threshold, far)?
    };
    Ok((f1(precision, recall), precision, recall))
}

fn f1(precision: f64, recall: f64) -> f64 {
    if precision.is_nan() || recall.is_nan() {
        f64::NAN
    } else if precision + recall == 0.0 {
        0.0
    } else {
        2.0 * precision * recall / (precision + recall)
    }
}

/// Face neighbors only: 4-connected in 2-D, 6-connected in 3-D. A voxel outside
/// the array counts as background, so every finite mask has a perimeter.
fn perimeter(e: &Engine, mask: &[bool], dims: &[usize]) -> Result<Vec<bool>> {
    let mut edge = vec![false; mask.len()];
    for i in 0..mask.len() {
        basic::poll(e, i)?;
        if !mask[i] {
            continue;
        }
        let mut stride = 1usize;
        for &dim in dims {
            let coord = (i / stride) % dim;
            if coord == 0 || coord + 1 == dim || !mask[i - stride] || !mask[i + stride] {
                edge[i] = true;
                break;
            }
            stride *= dim;
        }
    }
    Ok(edge)
}

/// Squared distance to the nearest true voxel. Empty masks are not passed here.
/// The separable parabola envelope follows Felzenszwalb and Huttenlocher (2012).
/// `far` is one past the largest squared diagonal, so a missing source stays
/// larger than every real distance without using infinity.
fn edt(e: &Engine, mask: &[bool], dims: &[usize]) -> Result<Vec<f64>> {
    let far = sentinel(dims);
    let mut dist = Vec::with_capacity(mask.len());
    for (i, &on) in mask.iter().enumerate() {
        basic::poll(e, i)?;
        dist.push(if on { 0.0 } else { far });
    }
    let max_len = dims.iter().copied().max().unwrap_or(0);
    let mut line = vec![0.0; max_len];
    let mut out = vec![0.0; max_len];
    let mut stride = 1usize;
    let mut lines = 0usize;
    for &len in dims {
        if len > 1 {
            let mut base = 0usize;
            while base < dist.len() {
                basic::poll(e, lines)?;
                lines += 1;
                for inner in 0..stride {
                    basic::poll(e, inner)?;
                    let start = base + inner;
                    for q in 0..len {
                        line[q] = dist[start + q * stride];
                    }
                    edt_1d(&line[..len], &mut out[..len]);
                    for q in 0..len {
                        dist[start + q * stride] = out[q];
                    }
                }
                base += stride * len;
            }
        }
        stride = stride.saturating_mul(len);
    }
    Ok(dist)
}

fn sentinel(dims: &[usize]) -> f64 {
    dims.iter().fold(0.0, |sum, &dim| {
        let span = dim.saturating_sub(1) as f64;
        sum + span * span
    }) + 1.0
}

fn edt_1d(f: &[f64], out: &mut [f64]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    if n == 1 {
        out[0] = f[0];
        return;
    }
    let mut v = vec![0usize; n];
    let mut z = vec![0.0; n + 1];
    let mut k = 0usize;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    for q in 1..n {
        let mut s = intersect(f, q, v[k]);
        while k > 0 && s <= z[k] {
            k -= 1;
            s = intersect(f, q, v[k]);
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f64::INFINITY;
    }
    k = 0;
    for (q, output) in out.iter_mut().enumerate().take(n) {
        while k + 1 < n && z[k + 1] < q as f64 {
            k += 1;
        }
        let delta = q as f64 - v[k] as f64;
        *output = delta * delta + f[v[k]];
    }
}

fn intersect(f: &[f64], q: usize, v: usize) -> f64 {
    let qf = q as f64;
    let vf = v as f64;
    ((f[q] + qf * qf) - (f[v] + vf * vf)) / (2.0 * qf - 2.0 * vf)
}

/// A boundary voxel matches when its Euclidean distance is strictly below
/// `threshold`. Equality does not match. `far` values are not a match.
fn matched(e: &Engine, query: &[bool], dist: &[f64], threshold: f64, far: f64) -> Result<f64> {
    let mut total = 0u64;
    let mut hits = 0u64;
    for (i, &on) in query.iter().enumerate() {
        basic::poll(e, i)?;
        if !on {
            continue;
        }
        total += 1;
        let d2 = dist[i];
        if d2 < far && d2.sqrt() < threshold {
            hits += 1;
        }
    }
    Ok(if total == 0 {
        f64::NAN
    } else {
        hits as f64 / total as f64
    })
}

fn pack(count: usize, columns: &[&[f64]]) -> Result<Vec<Value>> {
    columns
        .iter()
        .take(count.max(1))
        .map(|data| {
            Ok(Value::Matrix(Matrix::from_column_vec(
                data.len(),
                1,
                data.to_vec(),
            )?))
        })
        .collect()
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_seg_metrics` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_seg_metrics, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_seg_metrics::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_seg_metrics::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
