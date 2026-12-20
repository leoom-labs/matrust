//! Relations and logic (c8): `isAlways`, `logical`, `in`, three-valued decisions on c1's
//! `Rel`/`Logic`/`Bool` nodes. Decides by exact numbers, the sign of lhs - rhs and assumptions.

use crate::SymError;
use crate::assume::{self, in_cond};
use crate::eval::Context;
use crate::expr::{Expr, LogicOp, Node, RelOp, try_add_all, try_mul};
use crate::print::to_matlab;

/// What `isAlways` does when a condition cannot be decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unknown {
    /// The default: false, with the "Unable to prove" warning.
    Warn,
    /// An explicit `'Unknown', 'false'`: false without a warning.
    False,
    True,
    Error,
}

impl Unknown {
    pub fn from_text(t: &str) -> Option<Unknown> {
        match t.to_ascii_lowercase().as_str() {
            "false" => Some(Unknown::False),
            "true" => Some(Unknown::True),
            "error" => Some(Unknown::Error),
            _ => None,
        }
    }
}

fn not3(a: Option<bool>) -> Option<bool> {
    a.map(|b| !b)
}

/// Three-valued truth of a condition under the session assumptions.
pub fn decide(e: &Expr, ctx: &Context) -> Result<Option<bool>, SymError> {
    decide_at(e, ctx, 0)
}

fn decide_at(e: &Expr, ctx: &Context, depth: usize) -> Result<Option<bool>, SymError> {
    if depth > ctx.limits.max_depth {
        return Err(SymError::TooDeep {
            limit: ctx.limits.max_depth,
        });
    }
    ctx.check_cancel()?;
    match e.node() {
        Node::Bool(b) => Ok(Some(*b)),
        Node::Rel(op, a, b) => decide_rel(*op, a, b, ctx),
        Node::Logic(op, args) => {
            let vals: Vec<Option<bool>> = args
                .iter()
                .map(|a| decide_at(a, ctx, depth + 1))
                .collect::<Result<_, _>>()?;
            Ok(match op {
                LogicOp::Not => not3(vals.first().copied().flatten()),
                LogicOp::And => {
                    if vals.contains(&Some(false)) {
                        Some(false)
                    } else if vals.iter().all(|v| *v == Some(true)) {
                        Some(true)
                    } else {
                        None
                    }
                }
                LogicOp::Or => {
                    if vals.contains(&Some(true)) {
                        Some(true)
                    } else if vals.iter().all(|v| *v == Some(false)) {
                        Some(false)
                    } else {
                        None
                    }
                }
                LogicOp::Xor => {
                    let mut acc = Some(false);
                    for v in vals {
                        acc = match (acc, v) {
                            (Some(a), Some(b)) => Some(a ^ b),
                            _ => None,
                        };
                    }
                    acc
                }
            })
        }
        _ => {
            if let Some((x, ty)) = assume::as_in(e) {
                return Ok(match ty {
                    "integer" => assume::is_integer(x, ctx),
                    "rational" => assume::is_rational(x, ctx),
                    "real" => assume::is_real(x, ctx),
                    "positive" => assume::is_positive(x, ctx),
                    _ => None,
                });
            }
            // A non-condition value is true when nonzero.
            Ok(not3(assume::is_zero(e, ctx)))
        }
    }
}

fn decide_rel(op: RelOp, a: &Expr, b: &Expr, ctx: &Context) -> Result<Option<bool>, SymError> {
    if a.is_nan() || b.is_nan() {
        return Ok(Some(op == RelOp::Ne));
    }
    if a == b {
        return Ok(Some(matches!(op, RelOp::Eq | RelOp::Le | RelOp::Ge)));
    }
    if let (Some(sa), Some(sb)) = (a.inf_sign(), b.inf_sign()) {
        let c = sa.cmp(&sb);
        return Ok(Some(cmp_holds(op, c)));
    }
    if let Some(s) = a.inf_sign().or(b.inf_sign().map(|s| -s))
        && (assume::is_real(a, ctx) == Some(true) || assume::is_real(b, ctx) == Some(true))
    {
        let c = if s > 0 {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Less
        };
        return Ok(Some(cmp_holds(op, c)));
    }
    let d = difference(a, b, ctx)?;
    if let Some(n) = d.as_number()
        && let Some(c) = n.cmp_real(&crate::num::Number::zero())
    {
        // Exact rational comparison.
        return Ok(Some(cmp_holds(op, c)));
    }
    if let Some(c) = numeric_sign(&d, ctx) {
        return Ok(Some(cmp_holds(op, c)));
    }
    let r = match op {
        RelOp::Eq => not3(assume::is_zero(&d, ctx)),
        RelOp::Ne => assume::is_zero(&d, ctx).map(|z| !z),
        RelOp::Gt => assume::is_positive(&d, ctx),
        RelOp::Ge => assume::is_nonnegative(&d, ctx),
        RelOp::Lt => assume::is_negative(&d, ctx),
        RelOp::Le => assume::is_nonpositive(&d, ctx),
    };
    let r = match op {
        RelOp::Eq => r.map(|nz| !nz),
        _ => r,
    };
    // Order relations on non-real values are false like MATLAB's isAlways.
    Ok(r)
}

/// `a - b` with the terms of `b` negated one by one, so like terms cancel (x - (x + 1) = -1).
fn difference(a: &Expr, b: &Expr, ctx: &Context) -> Result<Expr, SymError> {
    let lim = &ctx.limits;
    let terms = |e: &Expr| -> Vec<Expr> {
        match e.node() {
            Node::Add(v) => v.clone(),
            _ => vec![e.clone()],
        }
    };
    let mut all = terms(a);
    for t in terms(b) {
        all.push(try_mul(&Expr::int(-1), &t, lim)?);
    }
    try_add_all(&all, lim)
}

/// Largest magnitude of a number inside `e` (huge arguments make double evaluation unreliable).
fn max_number(e: &Expr) -> f64 {
    let mut m: f64 = 0.0;
    let mut stack = vec![e.clone()];
    while let Some(x) = stack.pop() {
        match x.node() {
            Node::Num(_) => {
                let (re, im) = crate::convert::to_complex(&x, &crate::Limits::default())
                    .unwrap_or((f64::INFINITY, 0.0));
                m = m.max(re.abs()).max(im.abs());
            }
            n => stack.extend(n.children().cloned()),
        }
    }
    m
}

/// Sign of a constant, non-number expression (pi - 3, sqrt(2) - 1) decided in double precision
/// only with a safe margin: every number inside has magnitude <= 1e6 (so trigonometric argument
/// reduction and cancellation lose at most ~1e-10 absolute), and the value is at least 1e-6 away
/// from zero. Anything closer, or with larger numbers inside, stays undecided.
pub fn numeric_sign(d: &Expr, ctx: &Context) -> Option<std::cmp::Ordering> {
    if d.as_number().is_some() || !crate::array::is_constant_expr(d) || max_number(d) > 1e6 {
        return None;
    }
    let (re, im) = crate::convert::to_complex(d, &ctx.limits).ok()?;
    if im != 0.0 || !re.is_finite() || re.abs() < 1e-6 {
        return None;
    }
    Some(if re > 0.0 {
        std::cmp::Ordering::Greater
    } else {
        std::cmp::Ordering::Less
    })
}

fn cmp_holds(op: RelOp, c: std::cmp::Ordering) -> bool {
    use std::cmp::Ordering::*;
    match op {
        RelOp::Eq => c == Equal,
        RelOp::Ne => c != Equal,
        RelOp::Lt => c == Less,
        RelOp::Le => c != Greater,
        RelOp::Gt => c == Greater,
        RelOp::Ge => c != Less,
    }
}

/// `isAlways(cond)`: undecided conditions follow `unknown` ('false' also records the doc warning).
pub fn is_always(e: &Expr, unknown: Unknown, ctx: &mut Context) -> Result<bool, SymError> {
    match decide(e, ctx)? {
        Some(b) => Ok(b),
        None => {
            let msg = format!("Unable to prove '{}'.", to_matlab(e));
            match unknown {
                Unknown::Warn => {
                    ctx.warnings.push(msg);
                    Ok(false)
                }
                Unknown::False => Ok(false),
                Unknown::True => Ok(true),
                Unknown::Error => Err(SymError::Invalid(msg)),
            }
        }
    }
}

fn unprovable(e: &Expr) -> SymError {
    SymError::Invalid(format!(
        "Unable to prove '{}' literally. Use 'isAlways' to test the statement mathematically.",
        to_matlab(e)
    ))
}

fn nan_error() -> SymError {
    SymError::Invalid("NaN's cannot be converted to logicals.".into())
}

/// `logical(cond)`, `if`/`while` conditions, `all`/`any`: the one literal-truth implementation.
/// Relations decide only between values without variables: exact numbers compare exactly,
/// other constants (pi > 3) through `numeric_sign` and its safe margin; `x == x` holds literally.
/// Anything with variables, or too close to call, is the doc "Unable to prove" error.
pub fn logical(e: &Expr, ctx: &Context) -> Result<bool, SymError> {
    logical_at(e, ctx, 0)
}

fn logical_at(e: &Expr, ctx: &Context, depth: usize) -> Result<bool, SymError> {
    if depth > ctx.limits.max_depth {
        return Err(SymError::TooDeep {
            limit: ctx.limits.max_depth,
        });
    }
    match e.node() {
        Node::Bool(b) => Ok(*b),
        Node::Num(n) => Ok(!n.is_zero()),
        _ if e.is_nan() => Err(nan_error()),
        _ if e.inf_sign().is_some() => Ok(true),
        Node::Rel(op, a, b) => {
            if a.is_nan() || b.is_nan() {
                return Ok(*op == RelOp::Ne);
            }
            if a == b {
                return Ok(matches!(op, RelOp::Eq | RelOp::Le | RelOp::Ge));
            }
            if !assume::symbols(e).is_empty() {
                return Err(unprovable(e));
            }
            let free = Context {
                assumptions: Default::default(),
                ..ctx.clone()
            };
            decide_rel(*op, a, b, &free)?.ok_or_else(|| unprovable(e))
        }
        Node::Logic(op, v) => {
            let vals: Vec<bool> = v
                .iter()
                .map(|x| logical_at(x, ctx, depth + 1))
                .collect::<Result<_, _>>()?;
            Ok(match op {
                LogicOp::Not => !vals.first().copied().unwrap_or(false),
                LogicOp::And => vals.iter().all(|b| *b),
                LogicOp::Or => vals.iter().any(|b| *b),
                LogicOp::Xor => vals.iter().fold(false, |a, b| a ^ b),
            })
        }
        _ if crate::array::is_constant_expr(e) => {
            match crate::convert::to_complex(e, &ctx.limits) {
                Ok((re, im)) if re.is_nan() || im.is_nan() => Err(nan_error()),
                // A constant like pi or sqrt(2) is true when safely away from zero.
                Ok((re, im)) if re.hypot(im) >= 1e-6 && max_number(e) <= 1e6 => Ok(true),
                Ok(_) => Err(unprovable(e)),
                Err(_) => Err(unprovable(e)),
            }
        }
        _ => Err(unprovable(e)),
    }
}

/// `in(x, type)` condition.
pub fn in_type(x: &Expr, ty: &str) -> Result<Expr, SymError> {
    let lower = ty.to_ascii_lowercase();
    if !assume::TYPES.contains(&lower.as_str()) {
        return Err(SymError::Invalid(format!(
            "Invalid set '{ty}'. Use 'integer', 'rational', 'real' or 'positive'."
        )));
    }
    Ok(in_cond(x, &lower))
}
