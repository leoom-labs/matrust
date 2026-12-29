//! Allocation-free evaluation of real scalar expressions in loops.
//!
//! `s = s + (2*k+1)` used to build a heap `Matrix` (plus a coordinate proof)
//! for every literal, name and intermediate result, and to assign through the
//! general workspace path. This module evaluates an expression tree whose
//! leaves are real double or logical 1x1 workspace variables, numeric
//! literals, plain scalar struct fields `s.f` and element loads `a(i)`/`a(i,j)` from a real double 2-D
//! variable (exact in-range integer subscripts only) directly on `f64`/`bool`, and stores the result in place when the
//! target is an exclusively owned real scalar.
//!
//! The evaluator is pure: it reads the workspace and never changes it. Any
//! other operand (char, int, single, complex, containers, N-D, functions,
//! `end`, `^`) or any value whose general path could raise an error returns
//! `None`, and the caller re-evaluates the whole expression on the general
//! path from scratch. Results are the same IEEE operations the general
//! kernels apply (`Matrix::zip`, `map`, `real_divide`, `LogicalMatrix::compare`),
//! so NaN payloads, infinities and signed zeros are unchanged. Evaluation
//! accounting charges one unit per node, exactly as `Engine::eval` does.
//!
//! What differs: a scalar result carries no `CoordinateProof` (exact patch
//! coordinate facts are only kept for array expressions; dense values remain
//! authoritative), and an in-place store does not re-run the workspace size
//! scan, which a 1x1 to 1x1 replacement cannot change.
use super::{Engine, Execution};
use crate::{Array, LogicalMatrix, Matrix, Result, syntax::Expr, syntax::Token};

/// A real scalar operand: double or logical. Logical keeps its class through
/// comparisons and `~`; arithmetic converts it to double like the general path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Scalar {
    Double(f64),
    Logical(bool),
}

impl Scalar {
    pub(super) fn number(self) -> f64 {
        match self {
            Self::Double(v) => v,
            Self::Logical(b) => f64::from(u8::from(b)),
        }
    }
    /// Logical conversion; NaN raises an error on the general path.
    pub(super) fn truth(self) -> Option<bool> {
        match self {
            Self::Double(v) if v.is_nan() => None,
            Self::Double(v) => Some(v != 0.),
            Self::Logical(b) => Some(b),
        }
    }
}

/// Deepest tree the fast path walks before handing over to the general path.
/// Bounds the repeated attempt at nested `eval` calls when a deep expression
/// ends in a non-scalar leaf.
const MAX_DEPTH: usize = 32;

/// Evaluate `e` without side effects. `nodes` counts the `eval` calls the
/// general path would have made (one per evaluated node).
fn scalar(
    engine: &Engine,
    e: &Expr,
    depth: usize,
    limit: usize,
    nodes: &mut usize,
) -> Option<Scalar> {
    if depth >= limit {
        return None;
    }
    let value = match e {
        Expr::Number(v) => Scalar::Double(*v),
        Expr::Name(n) => variable(engine, n)?,
        Expr::Field(base, member) if depth + 1 < limit => {
            let Expr::Name(root) = base.as_ref() else {
                return None;
            };
            // The struct itself is a shared read of more than one unit.
            // Only the scalar result is charged, below.
            Scalar::Double(plain_scalar_field(engine, root, member)?.1)
        }
        Expr::Call(n, args) => element(engine, n, args, depth, limit, nodes)?,
        Expr::Unary(negative, x) => {
            let v = scalar(engine, x, depth + 1, limit, nodes)?.number();
            Scalar::Double(if *negative { -v } else { v })
        }
        Expr::Not(x) => Scalar::Logical(!scalar(engine, x, depth + 1, limit, nodes)?.truth()?),
        Expr::Binary(op @ (Token::ShortAnd | Token::ShortOr), a, b) => {
            let left = scalar(engine, a, depth + 1, limit, nodes)?.truth()?;
            if (op == &Token::ShortAnd && !left) || (op == &Token::ShortOr && left) {
                Scalar::Logical(left)
            } else {
                Scalar::Logical(scalar(engine, b, depth + 1, limit, nodes)?.truth()?)
            }
        }
        Expr::Binary(op, a, b) => {
            let left = scalar(engine, a, depth + 1, limit, nodes)?;
            let right = scalar(engine, b, depth + 1, limit, nodes)?;
            binary(op, left, right)?
        }
        _ => return None,
    };
    *nodes += 1;
    Some(value)
}

/// Plain struct fields only. Objects and models use reserved MatRust fields
/// and must still run their property access hooks.
pub(super) fn plain_scalar_field(
    engine: &Engine,
    root: &str,
    member: &str,
) -> Option<(usize, f64)> {
    if engine.debug.armed
        || engine.debug.event_naninf
        || engine.profiler.enabled
        || engine.probe_mode
        || matches!(root, "end" | "images" | "Tiff")
    {
        return None;
    }
    let Array::Struct(s) = engine.container_variables.get(root)? else {
        return None;
    };
    if s.len() != 1
        || s.empty_object_class().is_some()
        || s.field_names().iter().any(|n| n.starts_with("MatRust"))
    {
        return None;
    }
    let field = s.field_index(member)?;
    let Array::Numeric(m) = s.get(field, 0).ok()?.as_ref() else {
        return None;
    };
    (m.len() == 1 && !m.is_nd() && !m.is_gpu() && !m.has_coordinate_proof())
        .then(|| (field, m.data()[0]))
}

/// The workspace value of `name` if it is a real double or logical 1x1.
/// Lookup order follows `Engine::eval_inner`: containers, complex, logical,
/// then numeric; anything else (functions, constants such as `pi`) is general.
fn variable(engine: &Engine, name: &str) -> Option<Scalar> {
    if (!engine.container_variables.is_empty() && engine.container_variables.contains_key(name))
        || (!engine.complex_variables.is_empty() && engine.complex_variables.contains_key(name))
    {
        return None;
    }
    if !engine.logical_variables.is_empty()
        && let Some(m) = engine.logical_variables.get(name)
    {
        return (m.rows() == 1 && m.cols() == 1 && !m.is_nd())
            .then(|| Scalar::Logical(m.data()[0] != 0));
    }
    let m = engine.variables.get(name)?;
    (m.rows() == 1 && m.cols() == 1 && !m.is_nd()).then(|| Scalar::Double(m.data()[0]))
}

/// `name(i)` or `name(i,j)` when `name` is a real double 2-D workspace matrix
/// and every subscript is a fast scalar double that is an exact integer within
/// the dimension. Anything else (functions, `end`, `:`, logical, fractional,
/// zero, NaN or out-of-range subscripts) is left to the general path, which
/// raises MATLAB's error. The element is read from shared storage, no copy.
/// Subscripts are charged one unit per node and the load one more, as
/// `Engine::eval` charges each subscript and the 1x1 result.
fn element(
    engine: &Engine,
    name: &str,
    args: &[Expr],
    depth: usize,
    limit: usize,
    nodes: &mut usize,
) -> Option<Scalar> {
    if !(1..=2).contains(&args.len())
        || (!engine.container_variables.is_empty() && engine.container_variables.contains_key(name))
        || (!engine.complex_variables.is_empty() && engine.complex_variables.contains_key(name))
        || (!engine.logical_variables.is_empty() && engine.logical_variables.contains_key(name))
    {
        return None;
    }
    let m = engine.variables.get(name)?;
    if m.is_nd() {
        return None;
    }
    let mut subscript = |arg: &Expr, bound: usize| -> Option<usize> {
        let Scalar::Double(v) = scalar(engine, arg, depth + 1, limit, nodes)? else {
            return None;
        };
        (v >= 1. && v <= bound as f64 && v.fract() == 0.).then(|| v as usize - 1)
    };
    let offset = match args {
        [k] => subscript(k, m.len())?,
        [i, j] => {
            let row = subscript(i, m.rows())?;
            subscript(j, m.cols())? * m.rows() + row
        }
        _ => return None,
    };
    m.data().get(offset).copied().map(Scalar::Double)
}

/// Whether every node of `e` is a kind `scalar` can accept, checked without
/// workspace lookups. Rejects at once statements that can never be fast
/// (`^`, ranges, strings, `end`, cell or nested field access, ...), so the general
/// path does not pay for a walk that is bound to fail.
fn plausible(e: &Expr, depth: usize, limit: usize) -> bool {
    if depth >= limit {
        return false;
    }
    match e {
        Expr::Number(_) => true,
        Expr::Name(n) => n != "end",
        Expr::Field(base, _) => {
            depth + 1 < limit && matches!(base.as_ref(), Expr::Name(n) if n != "end")
        }
        Expr::Unary(_, x) | Expr::Not(x) => plausible(x, depth + 1, limit),
        Expr::Binary(op, a, b) => {
            !matches!(op, Token::Power | Token::DotPower)
                && plausible(a, depth + 1, limit)
                && plausible(b, depth + 1, limit)
        }
        Expr::Call(_, args) => {
            (1..=2).contains(&args.len()) && args.iter().all(|a| plausible(a, depth + 1, limit))
        }
        _ => false,
    }
}

#[cfg(test)]
thread_local! {
    /// Tests force the general path with this to compare both bit for bit.
    pub(super) static GENERAL_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// In-place indexed stores done by `store`, so tests can see it fire.
    pub(super) static FAST_STORES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One binary operator on scalars, or `None` for operators left to the general
/// path (`^`, `.^` may give complex results).
pub(super) fn binary(op: &Token, a: Scalar, b: Scalar) -> Option<Scalar> {
    let compare = |f: fn(f64, f64) -> bool| Some(Scalar::Logical(f(a.number(), b.number())));
    let (x, y) = (a.number(), b.number());
    match op {
        Token::Plus => Some(Scalar::Double(x + y)),
        Token::Minus => Some(Scalar::Double(x - y)),
        Token::Star | Token::DotStar => Some(Scalar::Double(x * y)),
        Token::Slash | Token::DotSlash => Some(Scalar::Double(x / y)),
        Token::Backslash | Token::DotBackslash => Some(Scalar::Double(y / x)),
        Token::Equal => compare(|x, y| x == y),
        Token::NotEqual => compare(|x, y| x != y),
        Token::Less => compare(|x, y| x < y),
        Token::LessEqual => compare(|x, y| x <= y),
        Token::Greater => compare(|x, y| x > y),
        Token::GreaterEqual => compare(|x, y| x >= y),
        Token::And => Some(Scalar::Logical(a.truth()? & b.truth()?)),
        Token::Or => Some(Scalar::Logical(a.truth()? | b.truth()?)),
        _ => None,
    }
}

/// Fast evaluation of an operator expression, charged as the general path
/// charges it. `Ok(None)` means: evaluate on the general path.
pub(super) fn evaluate(engine: &mut Engine, e: &Expr) -> Result<Option<Scalar>> {
    if !matches!(e, Expr::Binary(..) | Expr::Unary(..) | Expr::Not(..)) {
        return Ok(None);
    }
    operand(engine, e)
}

/// The deepest fast tree at the current evaluation depth. A node at depth d
/// runs with evaluation depth `evaluation_depth + d`; the general path fails
/// at 128, so stop before that and let it report.
fn depth_limit(engine: &Engine) -> usize {
    MAX_DEPTH.min(128usize.saturating_sub(engine.evaluation_depth))
}

/// `evaluate` for any expression shape, leaves (`x`, `3`, `a(i)`) included.
/// A leaf is charged one unit, as `Engine::eval` charges its 1x1 result.
fn operand(engine: &mut Engine, e: &Expr) -> Result<Option<Scalar>> {
    #[cfg(test)]
    if GENERAL_ONLY.with(std::cell::Cell::get) {
        return Ok(None);
    }
    let limit = depth_limit(engine);
    if !plausible(e, 0, limit) {
        return Ok(None);
    }
    let mut nodes = 0;
    let Some(value) = scalar(engine, e, 0, limit, &mut nodes) else {
        return Ok(None);
    };
    engine.check_cancel()?;
    engine.charge(nodes)?;
    Ok(Some(value))
}

/// The value form `Engine::eval` returns for a fast result.
pub(super) fn value(result: Scalar) -> super::Value {
    match result {
        Scalar::Double(v) => super::Value::Matrix(Matrix::scalar(v)),
        Scalar::Logical(b) => super::Value::Logical(LogicalMatrix::scalar(b)),
    }
}

/// `name = expression;` for a scalar expression. Writes into the existing
/// variable's storage when it is an exclusively owned real 1x1 (no allocation);
/// otherwise assigns the scalar through the ordinary workspace path.
/// Returns false when the expression needs the general path.
pub(super) fn assign(
    engine: &mut Engine,
    name: &str,
    e: &Expr,
    execution: &mut Execution,
) -> Result<bool> {
    let result = match e {
        Expr::Number(v) => {
            engine.check_cancel()?;
            engine.charge(1)?;
            Scalar::Double(*v)
        }
        _ => match evaluate(engine, e)? {
            Some(result) => result,
            None => return Ok(false),
        },
    };
    let array = match result {
        Scalar::Double(v) => {
            Engine::validate_workspace_name(name)?;
            let alone =
                engine.logical_variables.is_empty() || !engine.logical_variables.contains_key(name);
            let alone = alone
                && (engine.complex_variables.is_empty()
                    || !engine.complex_variables.contains_key(name))
                && (engine.container_variables.is_empty()
                    || !engine.container_variables.contains_key(name));
            // Reuse only an exclusively owned scalar. A captured alias, global
            // copy or desktop snapshot forces ordinary copy-on-write assignment.
            if alone
                && engine.variables.get_mut(name).is_some_and(|m| {
                    m.rows() == 1 && m.cols() == 1 && !m.is_nd() && m.write_unique(&[(0, v)])
                })
            {
                return Ok(true);
            }
            Matrix::scalar(v).into()
        }
        Scalar::Logical(b) => LogicalMatrix::scalar(b).into(),
    };
    engine.assign_workspace_array(name, array, true, execution)?;
    Ok(true)
}

/// `name(k) = expression;` or `name(i,j) = expression;` storing one real
/// double into an existing element of an exclusively owned real double 2-D
/// matrix, in place. This is the general path's short in-place commit
/// (`assign_typed`) without the value boxing and index parsing: the right
/// side is evaluated first and the subscripts after it, as `assign_indexed`
/// does, and the same units are charged (right side and subscript nodes, then
/// one write budget of the matrix length). Like `assign`, it skips the
/// workspace size scan, which an element replacement cannot change.
///
/// Returns false, having evaluated nothing, when the target or the right side
/// needs the general path. Once the right side is evaluated, any other reason
/// to leave (logical result, growth, `end`, `:`, zero, fractional, NaN or
/// out-of-range subscripts, shared storage) finishes the store on the general
/// path with that value, so nothing is evaluated or charged twice.
pub(super) fn store(
    engine: &mut Engine,
    name: &str,
    args: &[Expr],
    rhs: &Expr,
    quiet: bool,
    out: &mut Execution,
) -> Result<bool> {
    if !quiet
        || !(1..=2).contains(&args.len())
        || (!engine.container_variables.is_empty() && engine.container_variables.contains_key(name))
        || (!engine.complex_variables.is_empty() && engine.complex_variables.contains_key(name))
        || (!engine.logical_variables.is_empty() && engine.logical_variables.contains_key(name))
        || engine.variables.get(name).is_none_or(Matrix::is_nd)
    {
        return Ok(false);
    }
    let Some(result) = operand(engine, rhs)? else {
        return Ok(false);
    };
    let general = |engine: &mut Engine, out: &mut Execution| {
        engine.assign_indexed_value(name, args, value(result), false, quiet, out)?;
        Ok(true)
    };
    let Scalar::Double(v) = result else {
        return general(engine, out);
    };
    // The right side is pure, so the target is still the one checked above.
    let m = &engine.variables[name];
    let limit = depth_limit(engine);
    let mut nodes = 0;
    let mut subscript = |arg: &Expr, bound: usize| -> Option<usize> {
        if !plausible(arg, 0, limit) {
            return None;
        }
        let Scalar::Double(k) = scalar(engine, arg, 0, limit, &mut nodes)? else {
            return None;
        };
        (k >= 1. && k <= bound as f64 && k.fract() == 0.).then(|| k as usize - 1)
    };
    let offset = match args {
        [k] => subscript(k, m.len()),
        [i, j] => {
            subscript(i, m.rows()).and_then(|row| Some(subscript(j, m.cols())? * m.rows() + row))
        }
        _ => None,
    };
    let len = m.len();
    let Some(offset) = offset else {
        return general(engine, out);
    };
    if !engine
        .variables
        .get_mut(name)
        .is_some_and(Matrix::owns_storage)
    {
        return general(engine, out);
    }
    engine.check_cancel()?;
    engine.charge(nodes)?;
    engine.charge(len)?;
    engine.check_cancel()?;
    let stored = engine
        .variables
        .get_mut(name)
        .is_some_and(|m| m.write_unique(&[(offset, v)]));
    debug_assert!(stored);
    #[cfg(test)]
    FAST_STORES.set(FAST_STORES.get() + 1);
    Ok(true)
}

/// Truth of an `if`/`while` condition that is a scalar expression, as
/// `Engine::truth` decides it (any nonzero double, NaN included, is true).
pub(super) fn condition(engine: &mut Engine, e: &Expr) -> Result<Option<bool>> {
    if matches!(e, Expr::Binary(Token::And | Token::Or, ..) | Expr::Not(_)) {
        // condition_value has its own short-circuit rules for these.
        return Ok(None);
    }
    Ok(evaluate(engine, e)?.map(|result| match result {
        Scalar::Double(v) => v != 0.,
        Scalar::Logical(b) => b,
    }))
}

#[cfg(test)]
#[path = "scalar_loops_tests.rs"]
mod tests;
