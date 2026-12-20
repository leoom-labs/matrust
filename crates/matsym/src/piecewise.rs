//! Stage 4 t1: `heaviside`, `dirac`, `kroneckerDelta`, `rectangularPulse`, `triangularPulse`,
//! and `piecewise` (public MathWorks doc pages for behaviour and printed shapes; expected values
//! verified with SymPy/mpmath via `tool/ref-python.sh`).

use std::cmp::Ordering;

use crate::SymError;
use crate::array::{self, SymArray};
use crate::assume;
use crate::elem;
use crate::eval::Context;
use crate::expr::{
    Expr, Func, LogicOp, Node, RelOp, try_add, try_div, try_mul, try_mul_all, try_pow, try_sub,
};
use crate::funcs::{Arg, Out, to_sym};
use crate::logic;

type R = Result<Expr, SymError>;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn nargs(args: &[Arg], min: usize, max: usize) -> Result<(), SymError> {
    if args.len() < min {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > max {
        return Err(invalid("Too many input arguments."));
    }
    Ok(())
}

/// Broadcast a list of `SymArray`s (scalars expand to the common shape) and evaluate `f` on each
/// tuple of elements.
fn broadcast_eval(
    arrays: &[SymArray],
    ctx: &Context,
    mut f: impl FnMut(&[Expr]) -> R,
) -> Result<SymArray, SymError> {
    let mut dims: Option<Vec<usize>> = None;
    for a in arrays {
        if !a.is_scalar() {
            match &dims {
                None => dims = Some(a.dims.clone()),
                Some(d) if *d != a.dims => {
                    return Err(invalid(
                        "Arrays have incompatible sizes for this operation.",
                    ));
                }
                _ => {}
            }
        }
    }
    let dims = dims.unwrap_or_else(|| vec![1, 1]);
    let n: usize = dims.iter().product();
    let mut out = Vec::with_capacity(n);
    let mut tuple = Vec::with_capacity(arrays.len());
    for k in 0..n {
        ctx.check_cancel()?;
        tuple.clear();
        for a in arrays {
            tuple.push(a.data[if a.is_scalar() { 0 } else { k }].clone());
        }
        out.push(f(&tuple)?);
    }
    SymArray::from_vec(out, &dims)
}

/// Whether `e` is a valid condition expression (`Rel`, `Logic`, `Bool`, or `in(x, type)`).
pub fn is_condition(e: &Expr) -> bool {
    matches!(e.node(), Node::Rel(..) | Node::Logic(..) | Node::Bool(_))
        || assume::as_in(e).is_some()
}

/// Split `piecewise(c1, v1, c2, v2, ..., [otherwise])` arguments into branches and optional
/// trailing `otherwise` value.
pub fn split_piecewise(args: &[Expr]) -> (Vec<(Expr, Expr)>, Option<Expr>) {
    let pairs = args.len() / 2;
    let mut branches = Vec::with_capacity(pairs);
    for i in 0..pairs {
        branches.push((args[2 * i].clone(), args[2 * i + 1].clone()));
    }
    let otherwise = if args.len() % 2 == 1 {
        Some(args[args.len() - 1].clone())
    } else {
        None
    };
    (branches, otherwise)
}

/// True when `e` is a concrete non-real constant (e.g., `1i`, `2 + 3i`, `pi + 1i`).
fn is_concrete_nonreal(e: &Expr, ctx: &Context) -> bool {
    if e.as_number().is_some_and(|n| !n.is_real()) {
        return true;
    }
    array::is_constant_expr(e) && assume::is_real(e, ctx) == Some(false)
}

// ---------------------------------------------------------------- heaviside

/// Evaluate `heaviside(x)` under `ctx` (assumptions and `ctx.prefs.heaviside_at_origin`).
pub fn eval_heaviside(x: &Expr, ctx: &Context) -> R {
    ctx.check_cancel()?;
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if let Some(s) = x.inf_sign() {
        return Ok(if s > 0 { Expr::int(1) } else { Expr::int(0) });
    }
    if is_concrete_nonreal(x, ctx) {
        return Err(invalid("heaviside is not defined for complex values."));
    }
    if let Some(n) = x.as_number() {
        if n.is_zero() {
            return Ok(ctx.prefs.heaviside_at_origin.clone());
        }
        return Ok(if n.sign() == Some(1) {
            Expr::int(1)
        } else {
            Expr::int(0)
        });
    }
    let zero = Expr::int(0);
    if logic::decide(&Expr::rel(RelOp::Gt, x, &zero), ctx)? == Some(true) {
        return Ok(Expr::int(1));
    }
    if logic::decide(&Expr::rel(RelOp::Lt, x, &zero), ctx)? == Some(true) {
        return Ok(Expr::int(0));
    }
    if logic::decide(&Expr::rel(RelOp::Eq, x, &zero), ctx)? == Some(true) {
        return Ok(ctx.prefs.heaviside_at_origin.clone());
    }
    Ok(Expr::func(Func::Heaviside, vec![x.clone()]))
}

/// `heaviside(x)` registry entry.
pub fn heaviside_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    let c: &Context = ctx;
    let out = a.map(|x| eval_heaviside(x, c))?;
    Ok(vec![Arg::Sym(out)])
}

// ---------------------------------------------------------------- dirac

/// Whether `e` is a provably nonzero real scaling factor suitable for pulling out of `dirac(a*x)`.
fn is_nonzero_real_factor(e: &Expr, ctx: &Context) -> bool {
    if let Some(n) = e.as_number() {
        return n.is_real() && !n.is_zero();
    }
    assume::is_real(e, ctx) == Some(true) && assume::is_zero(e, ctx) == Some(false)
}

/// Evaluate `dirac(x)` or `dirac(n, x)` under `ctx`.
pub fn eval_dirac(args: &[Expr], ctx: &Context) -> R {
    ctx.check_cancel()?;
    let lim = &ctx.limits;
    let (order, x): (Option<&Expr>, &Expr) = match args {
        [x] => (None, x),
        [n, x] => (Some(n), x),
        _ => return Err(invalid("dirac expects one or two arguments.")),
    };
    // Validate explicit order n (must be a nonnegative integer when concrete or provably not).
    let concrete_order: Option<u64> = if let Some(n) = order {
        if n.is_nan() || n.inf_sign().is_some() {
            return Err(invalid("Order of dirac must be a nonnegative integer."));
        }
        if let Some(num) = n.as_number() {
            if !num.is_real() || !num.is_integer() || num.is_negative() {
                return Err(invalid("Order of dirac must be a nonnegative integer."));
            }
            if num.is_zero() {
                // dirac(0, x) = dirac(x)
                return eval_dirac(std::slice::from_ref(x), ctx);
            }
            num.to_ibig().and_then(|i| u64::try_from(&i).ok())
        } else {
            if assume::is_negative(n, ctx) == Some(true)
                || assume::is_integer(n, ctx) == Some(false)
            {
                return Err(invalid("Order of dirac must be a nonnegative integer."));
            }
            if logic::decide(&Expr::rel(RelOp::Eq, n, &Expr::int(0)), ctx)? == Some(true) {
                return eval_dirac(std::slice::from_ref(x), ctx);
            }
            None
        }
    } else {
        Some(0)
    };

    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if x.inf_sign().is_some() {
        return Ok(Expr::int(0));
    }
    if is_concrete_nonreal(x, ctx) {
        return Err(invalid("dirac is not defined for complex values."));
    }
    if let Some(num) = x.as_number() {
        if num.is_zero() {
            return Ok(if let Some(n) = order {
                Expr::func(Func::Dirac, vec![n.clone(), x.clone()])
            } else {
                Expr::inf()
            });
        }
        return Ok(Expr::int(0));
    }
    let zero = Expr::int(0);
    if assume::is_real(x, ctx) != Some(false)
        && logic::decide(&Expr::rel(RelOp::Ne, x, &zero), ctx)? == Some(true)
    {
        return Ok(Expr::int(0));
    }
    if order.is_none() && logic::decide(&Expr::rel(RelOp::Eq, x, &zero), ctx)? == Some(true) {
        return Ok(Expr::inf());
    }

    // Symmetry & scaling for Mul(factors): dirac(a*u) = dirac(u)/abs(a),
    // dirac(n, a*u) = dirac(n, u) / (abs(a) * a^n) for provably nonzero real `a`.
    if let Node::Mul(fs) = x.node() {
        let mut scale_fs = Vec::new();
        let mut rest_fs = Vec::new();
        for f in fs {
            if is_nonzero_real_factor(f, ctx) {
                scale_fs.push(f.clone());
            } else {
                rest_fs.push(f.clone());
            }
        }
        if !scale_fs.is_empty() && !rest_fs.is_empty() {
            let a = try_mul_all(&scale_fs, lim)?;
            if !a.is_one() {
                let u = try_mul_all(&rest_fs, lim)?;
                let abs_a = elem::abs_ctx(&a, ctx)?;
                match order {
                    None => {
                        let inner = Expr::func(Func::Dirac, vec![u]);
                        return try_div(&inner, &abs_a, lim);
                    }
                    Some(n) => {
                        if let Some(k) = concrete_order {
                            let an = try_pow(&a, &Expr::int(k as i64), lim)?;
                            let denom = try_mul(&abs_a, &an, lim)?;
                            let inner = Expr::func(Func::Dirac, vec![n.clone(), u]);
                            return try_div(&inner, &denom, lim);
                        } else if a.as_number().is_some_and(|v| v.is_minus_one()) {
                            // dirac(n, -u) = (-1)^n * dirac(n, u)
                            let sign = try_pow(&Expr::int(-1), n, lim)?;
                            let inner = Expr::func(Func::Dirac, vec![n.clone(), u]);
                            return try_mul(&sign, &inner, lim);
                        }
                    }
                }
            }
        }
    }

    Ok(match order {
        None => Expr::func(Func::Dirac, vec![x.clone()]),
        Some(n) => Expr::func(Func::Dirac, vec![n.clone(), x.clone()]),
    })
}

/// `dirac(x)` and `dirac(n, x)` registry entry.
pub fn dirac_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let c: &Context = ctx;
    if args.len() == 1 {
        let a = to_sym(&args[0], c)?;
        let out = a.map(|x| eval_dirac(std::slice::from_ref(x), c))?;
        return Ok(vec![Arg::Sym(out)]);
    }
    let n = to_sym(&args[0], c)?;
    let x = to_sym(&args[1], c)?;
    let out = array::zip_with(&n, &x, Some(&c.cancel), |ni, xi| {
        eval_dirac(&[ni.clone(), xi.clone()], c)
    })?;
    Ok(vec![Arg::Sym(out)])
}

// ---------------------------------------------------------------- kroneckerDelta

/// Canonical argument order for symmetric `kroneckerDelta(m, n)`:
/// non-numbers before numbers (so `kroneckerDelta(x)` prints `kroneckerDelta(x, 0)`), then `Ord`.
fn kd_key(e: &Expr) -> (bool, &Expr) {
    (e.as_number().is_some(), e)
}

/// Evaluate `kroneckerDelta(m, n)` under `ctx`.
pub fn eval_kronecker_delta(m: &Expr, n: &Expr, ctx: &Context) -> R {
    ctx.check_cancel()?;
    if m.is_nan() || n.is_nan() {
        return Ok(Expr::int(0));
    }
    if m == n {
        return Ok(Expr::int(1));
    }
    match logic::decide(&Expr::rel(RelOp::Eq, m, n), ctx)? {
        Some(true) => return Ok(Expr::int(1)),
        Some(false) => return Ok(Expr::int(0)),
        None => {}
    }
    let diff = try_sub(m, n, &ctx.limits)?;
    if diff.is_zero() {
        return Ok(Expr::int(1));
    }
    if diff.as_number().is_some() {
        return Ok(Expr::int(0));
    }
    let (a, b) = if kd_key(m) <= kd_key(n) {
        (m.clone(), n.clone())
    } else {
        (n.clone(), m.clone())
    };
    Ok(Expr::func(Func::KroneckerDelta, vec![a, b]))
}

/// `kroneckerDelta(n)` and `kroneckerDelta(m, n)` registry entry.
pub fn kronecker_delta_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let c: &Context = ctx;
    if args.len() == 1 {
        let a = to_sym(&args[0], c)?;
        let zero = Expr::int(0);
        let out = a.map(|m| eval_kronecker_delta(m, &zero, c))?;
        return Ok(vec![Arg::Sym(out)]);
    }
    let m = to_sym(&args[0], c)?;
    let n = to_sym(&args[1], c)?;
    let out = array::zip_with(&m, &n, Some(&c.cancel), |mi, ni| {
        eval_kronecker_delta(mi, ni, c)
    })?;
    Ok(vec![Arg::Sym(out)])
}

// ---------------------------------------------------------------- rectangularPulse & triangularPulse

/// Evaluate `rectangularPulse(a, b, x)` under `ctx`.
pub fn eval_rectangular_pulse(a: &Expr, b: &Expr, x: &Expr, ctx: &Context) -> R {
    ctx.check_cancel()?;
    if a.is_nan() || b.is_nan() || x.is_nan() {
        return Ok(Expr::nan());
    }
    if is_concrete_nonreal(a, ctx) || is_concrete_nonreal(b, ctx) || is_concrete_nonreal(x, ctx) {
        return Err(invalid(
            "rectangularPulse is not defined for complex values.",
        ));
    }
    // a >= b -> 0
    if logic::decide(&Expr::rel(RelOp::Ge, a, b), ctx)? == Some(true) {
        return Ok(Expr::int(0));
    }
    // x < a or x > b -> 0
    if logic::decide(&Expr::rel(RelOp::Lt, x, a), ctx)? == Some(true)
        || logic::decide(&Expr::rel(RelOp::Gt, x, b), ctx)? == Some(true)
    {
        return Ok(Expr::int(0));
    }
    let a_lt_b = logic::decide(&Expr::rel(RelOp::Lt, a, b), ctx)?;
    // a < x < b -> 1
    if logic::decide(&Expr::rel(RelOp::Gt, x, a), ctx)? == Some(true)
        && logic::decide(&Expr::rel(RelOp::Lt, x, b), ctx)? == Some(true)
    {
        return Ok(Expr::int(1));
    }
    // x == a or x == b (when a < b) -> 1/2
    if a_lt_b == Some(true)
        && (logic::decide(&Expr::rel(RelOp::Eq, x, a), ctx)? == Some(true)
            || logic::decide(&Expr::rel(RelOp::Eq, x, b), ctx)? == Some(true))
    {
        return Ok(Expr::rational(1, 2));
    }
    Ok(Expr::func(
        Func::RectangularPulse,
        vec![a.clone(), b.clone(), x.clone()],
    ))
}

/// `rectangularPulse(x)` and `rectangularPulse(a, b, x)` registry entry.
pub fn rectangular_pulse_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    let c: &Context = ctx;
    match args {
        [x] => {
            let xs = to_sym(x, c)?;
            let a = Expr::rational(-1, 2);
            let b = Expr::rational(1, 2);
            let out = xs.map(|xi| eval_rectangular_pulse(&a, &b, xi, c))?;
            Ok(vec![Arg::Sym(out)])
        }
        [a, b, x] => {
            let arrs = [to_sym(a, c)?, to_sym(b, c)?, to_sym(x, c)?];
            let out = broadcast_eval(&arrs, c, |t| eval_rectangular_pulse(&t[0], &t[1], &t[2], c))?;
            Ok(vec![Arg::Sym(out)])
        }
        _ => Err(invalid("rectangularPulse requires 1 or 3 input arguments.")),
    }
}

/// Evaluate `triangularPulse(a, b, c, x)` under `ctx`.
pub fn eval_triangular_pulse(a: &Expr, b: &Expr, c: &Expr, x: &Expr, ctx: &Context) -> R {
    ctx.check_cancel()?;
    let lim = &ctx.limits;
    if a.is_nan() || b.is_nan() || c.is_nan() || x.is_nan() {
        return Ok(Expr::nan());
    }
    if is_concrete_nonreal(a, ctx)
        || is_concrete_nonreal(b, ctx)
        || is_concrete_nonreal(c, ctx)
        || is_concrete_nonreal(x, ctx)
    {
        return Err(invalid(
            "triangularPulse is not defined for complex values.",
        ));
    }
    let a_gt_b = logic::decide(&Expr::rel(RelOp::Gt, a, b), ctx)?;
    let b_gt_c = logic::decide(&Expr::rel(RelOp::Gt, b, c), ctx)?;
    let a_eq_b = logic::decide(&Expr::rel(RelOp::Eq, a, b), ctx)?;
    let b_eq_c = logic::decide(&Expr::rel(RelOp::Eq, b, c), ctx)?;
    if a_gt_b == Some(true)
        || b_gt_c == Some(true)
        || (a_eq_b == Some(true) && b_eq_c == Some(true))
    {
        return Ok(Expr::int(0));
    }
    let a_lt_b = logic::decide(&Expr::rel(RelOp::Lt, a, b), ctx)?;
    let b_lt_c = logic::decide(&Expr::rel(RelOp::Lt, b, c), ctx)?;
    let x_lt_a = logic::decide(&Expr::rel(RelOp::Lt, x, a), ctx)?;
    let x_gt_c = logic::decide(&Expr::rel(RelOp::Gt, x, c), ctx)?;
    if x_lt_a == Some(true) || x_gt_c == Some(true) {
        return Ok(Expr::int(0));
    }
    let x_eq_a = logic::decide(&Expr::rel(RelOp::Eq, x, a), ctx)?;
    let x_eq_b = logic::decide(&Expr::rel(RelOp::Eq, x, b), ctx)?;
    let x_eq_c = logic::decide(&Expr::rel(RelOp::Eq, x, c), ctx)?;
    let x_gt_a = logic::decide(&Expr::rel(RelOp::Gt, x, a), ctx)?;
    let x_lt_b = logic::decide(&Expr::rel(RelOp::Lt, x, b), ctx)?;
    let x_gt_b = logic::decide(&Expr::rel(RelOp::Gt, x, b), ctx)?;
    let x_lt_c = logic::decide(&Expr::rel(RelOp::Lt, x, c), ctx)?;

    if a_lt_b == Some(true) && b_lt_c == Some(true) {
        if x_eq_a == Some(true) || x_eq_c == Some(true) {
            return Ok(Expr::int(0));
        }
        if x_eq_b == Some(true) {
            return Ok(Expr::int(1));
        }
        if x_gt_a == Some(true) && x_lt_b == Some(true) {
            return try_div(&try_sub(x, a, lim)?, &try_sub(b, a, lim)?, lim);
        }
        if x_gt_b == Some(true) && x_lt_c == Some(true) {
            return try_div(&try_sub(c, x, lim)?, &try_sub(c, b, lim)?, lim);
        }
    } else if a_eq_b == Some(true) && b_lt_c == Some(true) {
        if x_eq_c == Some(true) {
            return Ok(Expr::int(0));
        }
        if x_eq_a == Some(true) {
            return Ok(Expr::rational(1, 2));
        }
        if x_gt_a == Some(true) && x_lt_c == Some(true) {
            return try_div(&try_sub(c, x, lim)?, &try_sub(c, a, lim)?, lim);
        }
    } else if a_lt_b == Some(true) && b_eq_c == Some(true) {
        if x_eq_a == Some(true) {
            return Ok(Expr::int(0));
        }
        if x_eq_c == Some(true) {
            return Ok(Expr::rational(1, 2));
        }
        if x_gt_a == Some(true) && x_lt_c == Some(true) {
            return try_div(&try_sub(x, a, lim)?, &try_sub(c, a, lim)?, lim);
        }
    }
    Ok(Expr::func(
        Func::TriangularPulse,
        vec![a.clone(), b.clone(), c.clone(), x.clone()],
    ))
}

/// `triangularPulse(x)`, `triangularPulse(a, c, x)`, and `triangularPulse(a, b, c, x)` registry
/// entry.
pub fn triangular_pulse_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    let c: &Context = ctx;
    let lim = &c.limits;
    match args {
        [x] => {
            let xs = to_sym(x, c)?;
            let (a, b, cc) = (Expr::int(-1), Expr::int(0), Expr::int(1));
            let out = xs.map(|xi| eval_triangular_pulse(&a, &b, &cc, xi, c))?;
            Ok(vec![Arg::Sym(out)])
        }
        [a, cc, x] => {
            let arrs = [to_sym(a, c)?, to_sym(cc, c)?, to_sym(x, c)?];
            let out = broadcast_eval(&arrs, c, |t| {
                let mid = try_div(&try_add(&t[0], &t[1], lim)?, &Expr::int(2), lim)?;
                eval_triangular_pulse(&t[0], &mid, &t[1], &t[2], c)
            })?;
            Ok(vec![Arg::Sym(out)])
        }
        [a, b, cc, x] => {
            let arrs = [to_sym(a, c)?, to_sym(b, c)?, to_sym(cc, c)?, to_sym(x, c)?];
            let out = broadcast_eval(&arrs, c, |t| {
                eval_triangular_pulse(&t[0], &t[1], &t[2], &t[3], c)
            })?;
            Ok(vec![Arg::Sym(out)])
        }
        _ => Err(invalid(
            "triangularPulse requires 1, 3, or 4 input arguments.",
        )),
    }
}

// ---------------------------------------------------------------- piecewise

/// Light boolean simplification of a condition under `ctx` (folds `Bool` operands in `Logic`).
fn simplify_cond(c: &Expr, ctx: &Context, depth: usize) -> R {
    if depth > ctx.limits.max_depth {
        return Ok(c.clone());
    }
    if let Some(b) = logic::decide(c, ctx)? {
        return Ok(Expr::boolean(b));
    }
    match c.node() {
        Node::Logic(op, args) => {
            let simplified: Vec<Expr> = args
                .iter()
                .map(|a| simplify_cond(a, ctx, depth + 1))
                .collect::<Result<_, _>>()?;
            match op {
                LogicOp::Not => {
                    if let [a] = simplified.as_slice() {
                        if let Node::Bool(b) = a.node() {
                            return Ok(Expr::boolean(!b));
                        }
                        if let Node::Logic(LogicOp::Not, inner) = a.node()
                            && inner.len() == 1
                        {
                            return Ok(inner[0].clone());
                        }
                    }
                    Ok(Expr::logic(LogicOp::Not, simplified))
                }
                LogicOp::And => {
                    let mut kept = Vec::new();
                    for a in simplified {
                        match a.node() {
                            Node::Bool(false) => return Ok(Expr::boolean(false)),
                            Node::Bool(true) => continue,
                            _ => {
                                if !kept.contains(&a) {
                                    kept.push(a);
                                }
                            }
                        }
                    }
                    Ok(match kept.len() {
                        0 => Expr::boolean(true),
                        1 => kept.pop().unwrap(),
                        _ => Expr::logic(LogicOp::And, kept),
                    })
                }
                LogicOp::Or => {
                    let mut kept = Vec::new();
                    for a in simplified {
                        match a.node() {
                            Node::Bool(true) => return Ok(Expr::boolean(true)),
                            Node::Bool(false) => continue,
                            _ => {
                                if !kept.contains(&a) {
                                    kept.push(a);
                                }
                            }
                        }
                    }
                    Ok(match kept.len() {
                        0 => Expr::boolean(false),
                        1 => kept.pop().unwrap(),
                        _ => Expr::logic(LogicOp::Or, kept),
                    })
                }
                LogicOp::Xor => Ok(Expr::logic(LogicOp::Xor, simplified)),
            }
        }
        _ => Ok(c.clone()),
    }
}

/// Normalize a relation `(op, lhs, rhs)` so the same pair `(a, b)` can be compared cleanly.
fn flip_op(op: RelOp) -> RelOp {
    match op {
        RelOp::Lt => RelOp::Gt,
        RelOp::Le => RelOp::Ge,
        RelOp::Gt => RelOp::Lt,
        RelOp::Ge => RelOp::Le,
        o => o,
    }
}

/// Try to merge `c1 | c2` into a single simple `Rel` or `Bool(true)` when they share operands
/// and the replacement preserves unordered (`NaN`) truth values (`x < b | x > b` is false for
/// `NaN`, whereas `x ~= b` is true, so `(Lt, Gt)` is intentionally NOT merged to `Ne`).
fn merge_adjacent_conds(c1: &Expr, c2: &Expr) -> Option<Expr> {
    if c1 == c2 {
        return Some(c1.clone());
    }
    let (Node::Rel(op1, a1, b1), Node::Rel(op2, a2, b2)) = (c1.node(), c2.node()) else {
        return None;
    };
    let (op1, op2, a, b) = if a1 == a2 && b1 == b2 {
        (*op1, *op2, a1, b1)
    } else if a1 == b2 && b1 == a2 {
        (*op1, flip_op(*op2), a1, b1)
    } else {
        return None;
    };
    use RelOp::*;
    let merged = match (op1, op2) {
        (Lt, Eq) | (Eq, Lt) | (Lt, Le) | (Le, Lt) | (Le, Eq) | (Eq, Le) => Expr::rel(Le, a, b),
        (Gt, Eq) | (Eq, Gt) | (Gt, Ge) | (Ge, Gt) | (Ge, Eq) | (Eq, Ge) => Expr::rel(Ge, a, b),
        (Lt, Ne) | (Ne, Lt) | (Gt, Ne) | (Ne, Gt) => Expr::rel(Ne, a, b),
        (Eq, Ne) | (Ne, Eq) | (Le, Ne) | (Ne, Le) | (Ge, Ne) | (Ne, Ge) => Expr::boolean(true),
        _ => return None,
    };
    Some(merged)
}

/// Build a temporary context with `cond` assumed (when consistent); returns `None` if `cond`
/// cannot be assumed cleanly.
fn with_assumed(cond: &Expr, ctx: &Context) -> Option<Context> {
    let mut sub = ctx.clone();
    if assume::assume(cond, true, &mut sub).is_ok() {
        Some(sub)
    } else {
        None
    }
}

/// Evaluate and simplify `piecewise(c1, v1, c2, v2, ..., [otherwise])` under `ctx`.
pub fn eval_piecewise(args: &[Expr], ctx: &Context) -> R {
    eval_piecewise_depth(args, ctx, 0)
}

fn eval_piecewise_depth(args: &[Expr], ctx: &Context, depth: usize) -> R {
    if depth > ctx.limits.max_depth {
        return Err(SymError::TooDeep {
            limit: ctx.limits.max_depth,
        });
    }
    ctx.check_cancel()?;
    if args.len() < 2 {
        return Err(invalid("piecewise requires at least two input arguments."));
    }
    let (branches, otherwise) = split_piecewise(args);
    for (c, _) in &branches {
        if !is_condition(c) {
            return Err(invalid(
                "piecewise conditions must be symbolic equations, inequalities, or logical expressions.",
            ));
        }
    }

    let mut kept: Vec<(Expr, Expr)> = Vec::with_capacity(branches.len());
    let mut final_otherwise: Option<Expr> = None;
    let mut hit_true = false;

    for (cond, val) in branches {
        let sc = simplify_cond(&cond, ctx, 0)?;
        match sc.node() {
            Node::Bool(false) => continue,
            Node::Bool(true) => {
                // Re-evaluate nested piecewise if present
                let v = match val.node() {
                    Node::Fn(Func::Piecewise, inner) => {
                        eval_piecewise_depth(inner, ctx, depth + 1)?
                    }
                    _ => val,
                };
                if kept.is_empty() {
                    return Ok(v);
                }
                final_otherwise = Some(v);
                hit_true = true;
                break;
            }
            _ => {
                // Drop exact duplicate conditions already covered by an earlier branch
                if kept.iter().any(|(prev, _)| *prev == sc) {
                    continue;
                }
                // If val is a nested piecewise, simplify it under `sc` as an assumption
                let v = if let Node::Fn(Func::Piecewise, inner) = val.node() {
                    if let Some(sub_ctx) = with_assumed(&sc, ctx) {
                        eval_piecewise_depth(inner, &sub_ctx, depth + 1)?
                    } else {
                        eval_piecewise_depth(inner, ctx, depth + 1)?
                    }
                } else {
                    val
                };
                kept.push((sc, v));
            }
        }
    }

    if !hit_true && let Some(ow) = otherwise {
        if let Node::Fn(Func::Piecewise, inner) = ow.node() {
            // Unambiguously flatten nested piecewise in the `otherwise` slot
            let flat = eval_piecewise_depth(inner, ctx, depth + 1)?;
            if let Node::Fn(Func::Piecewise, flat_args) = flat.node() {
                let (inner_b, inner_ow) = split_piecewise(flat_args);
                for (ic, iv) in inner_b {
                    if !kept.iter().any(|(prev, _)| *prev == ic) {
                        kept.push((ic, iv));
                    }
                }
                final_otherwise = inner_ow;
            } else {
                final_otherwise = Some(flat);
            }
        } else {
            final_otherwise = Some(ow);
        }
    }

    if kept.is_empty() {
        return Ok(final_otherwise.unwrap_or_else(Expr::nan));
    }

    // Collapse adjacent branches with identical values when their conditions merge cleanly.
    let mut i = 0;
    while i + 1 < kept.len() {
        if kept[i].1 == kept[i + 1].1
            && let Some(merged) = merge_adjacent_conds(&kept[i].0, &kept[i + 1].0)
        {
            if matches!(merged.node(), Node::Bool(true)) {
                let val = kept[i].1.clone();
                kept.truncate(i);
                final_otherwise = Some(val);
                break;
            }
            kept[i].0 = merged;
            kept.remove(i + 1);
            continue;
        }
        i += 1;
    }

    // Drop trailing branches whose value equals `otherwise`.
    if let Some(ow) = &final_otherwise {
        while kept.last().is_some_and(|(_, v)| v == ow) {
            kept.pop();
        }
    }

    if kept.is_empty() {
        return Ok(final_otherwise.unwrap_or_else(Expr::nan));
    }

    let mut out_args = Vec::with_capacity(kept.len() * 2 + usize::from(final_otherwise.is_some()));
    for (c, v) in kept {
        out_args.push(c);
        out_args.push(v);
    }
    if let Some(ow) = final_otherwise {
        out_args.push(ow);
    }
    Ok(Expr::func(Func::Piecewise, out_args))
}

/// Convert a condition argument (`Arg::Logical` stays `Expr::boolean`, not `Expr::int`).
fn cond_arg_to_sym(a: &Arg, ctx: &Context) -> Result<SymArray, SymError> {
    match a {
        Arg::Logical { dims, data } => {
            SymArray::from_vec(data.iter().map(|&b| Expr::boolean(b)).collect(), dims)
        }
        _ => to_sym(a, ctx),
    }
}

/// `piecewise(c1, v1, ..., [otherwise])` registry entry.
pub fn piecewise_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    if args.len() < 2 {
        return Err(invalid("piecewise requires at least two input arguments."));
    }
    let c: &Context = ctx;
    let pairs = args.len() / 2;
    let mut arrs = Vec::with_capacity(args.len());
    for (k, a) in args.iter().enumerate() {
        if k < pairs * 2 && k % 2 == 0 {
            arrs.push(cond_arg_to_sym(a, c)?);
        } else {
            arrs.push(to_sym(a, c)?);
        }
    }
    let out = broadcast_eval(&arrs, c, |tuple| eval_piecewise(tuple, c))?;
    Ok(vec![Arg::Sym(out)])
}

// ---------------------------------------------------------------- rewrite helpers

/// Rewrite `abs`, `sign`, `rectangularPulse`, `triangularPulse` to `heaviside` form.
pub fn rewrite_to_heaviside(e: &Expr, ctx: &Context) -> Result<Option<Expr>, SymError> {
    let lim = &ctx.limits;
    let Node::Fn(f, args) = e.node() else {
        return Ok(None);
    };
    let h = |u: Expr| Expr::func(Func::Heaviside, vec![u]);
    match (f, args.as_slice()) {
        (Func::Abs, [x]) => {
            // x * (2*heaviside(x) - 1)
            let two_h = try_mul(&Expr::int(2), &h(x.clone()), lim)?;
            let sgn = try_sub(&two_h, &Expr::int(1), lim)?;
            Ok(Some(try_mul(x, &sgn, lim)?))
        }
        (Func::Sign, [x]) => {
            let two_h = try_mul(&Expr::int(2), &h(x.clone()), lim)?;
            Ok(Some(try_sub(&two_h, &Expr::int(1), lim)?))
        }
        (Func::RectangularPulse, [a, b, x]) => {
            let ha = h(try_sub(x, a, lim)?);
            let hb = h(try_sub(x, b, lim)?);
            Ok(Some(try_sub(&ha, &hb, lim)?))
        }
        (Func::TriangularPulse, [a, b, c, x]) => {
            let xma = try_sub(x, a, lim)?;
            let xmb = try_sub(x, b, lim)?;
            let xmc = try_sub(x, c, lim)?;
            let ha = h(xma.clone());
            let hb = h(xmb);
            let hc = h(xmc);
            if logic::decide(&Expr::rel(RelOp::Eq, a, b), ctx)? == Some(true)
                && logic::decide(&Expr::rel(RelOp::Lt, b, c), ctx)? == Some(true)
            {
                let slope = try_div(&try_sub(c, x, lim)?, &try_sub(c, a, lim)?, lim)?;
                let rect = try_sub(&ha, &hc, lim)?;
                return Ok(Some(try_mul(&slope, &rect, lim)?));
            }
            if logic::decide(&Expr::rel(RelOp::Eq, b, c), ctx)? == Some(true)
                && logic::decide(&Expr::rel(RelOp::Lt, a, b), ctx)? == Some(true)
            {
                let slope = try_div(&xma, &try_sub(c, a, lim)?, lim)?;
                let rect = try_sub(&ha, &hc, lim)?;
                return Ok(Some(try_mul(&slope, &rect, lim)?));
            }
            let left_slope = try_div(&xma, &try_sub(b, a, lim)?, lim)?;
            let left_rect = try_sub(&ha, &hb, lim)?;
            let left = try_mul(&left_slope, &left_rect, lim)?;
            let right_slope = try_div(&try_sub(c, x, lim)?, &try_sub(c, b, lim)?, lim)?;
            let right_rect = try_sub(&hb, &hc, lim)?;
            let right = try_mul(&right_slope, &right_rect, lim)?;
            Ok(Some(try_add(&left, &right, lim)?))
        }
        _ => Ok(None),
    }
}

/// Rewrite `abs`, `sign`, `heaviside`, `rectangularPulse`, `triangularPulse` to `piecewise` form.
pub fn rewrite_to_piecewise(e: &Expr, ctx: &Context) -> Result<Option<Expr>, SymError> {
    let lim = &ctx.limits;
    let Node::Fn(f, args) = e.node() else {
        return Ok(None);
    };
    let zero = Expr::int(0);
    let one = Expr::int(1);
    let half = Expr::rational(1, 2);
    match (f, args.as_slice()) {
        (Func::Abs, [x]) => {
            let neg_x = try_mul(&Expr::int(-1), x, lim)?;
            let pw = eval_piecewise(
                &[
                    Expr::rel(RelOp::Lt, x, &zero),
                    neg_x,
                    Expr::rel(RelOp::Ge, x, &zero),
                    x.clone(),
                ],
                ctx,
            )?;
            Ok(Some(pw))
        }
        (Func::Sign, [x]) => {
            let pw = eval_piecewise(
                &[
                    Expr::rel(RelOp::Lt, x, &zero),
                    Expr::int(-1),
                    Expr::rel(RelOp::Eq, x, &zero),
                    zero.clone(),
                    Expr::rel(RelOp::Gt, x, &zero),
                    one,
                ],
                ctx,
            )?;
            Ok(Some(pw))
        }
        (Func::Heaviside, [x]) => {
            let pw = eval_piecewise(
                &[
                    Expr::rel(RelOp::Lt, x, &zero),
                    zero.clone(),
                    Expr::rel(RelOp::Eq, x, &zero),
                    ctx.prefs.heaviside_at_origin.clone(),
                    Expr::rel(RelOp::Gt, x, &zero),
                    one,
                ],
                ctx,
            )?;
            Ok(Some(pw))
        }
        (Func::RectangularPulse, [a, b, x]) => {
            let between = Expr::logic(
                LogicOp::And,
                vec![Expr::rel(RelOp::Lt, a, x), Expr::rel(RelOp::Lt, x, b)],
            );
            let mut pw_args = Vec::new();
            if logic::decide(&Expr::rel(RelOp::Lt, a, b), ctx)? != Some(true) {
                pw_args.push(Expr::rel(RelOp::Ge, a, b));
                pw_args.push(zero.clone());
            }
            pw_args.extend([
                Expr::rel(RelOp::Lt, x, a),
                zero.clone(),
                Expr::rel(RelOp::Eq, x, a),
                half.clone(),
                between,
                one,
                Expr::rel(RelOp::Eq, x, b),
                half,
                Expr::rel(RelOp::Gt, x, b),
                zero,
            ]);
            Ok(Some(eval_piecewise(&pw_args, ctx)?))
        }
        (Func::TriangularPulse, [a, b, c, x]) => {
            if logic::decide(&Expr::rel(RelOp::Eq, a, b), ctx)? == Some(true)
                && logic::decide(&Expr::rel(RelOp::Lt, b, c), ctx)? == Some(true)
            {
                let between = Expr::logic(
                    LogicOp::And,
                    vec![Expr::rel(RelOp::Lt, a, x), Expr::rel(RelOp::Lt, x, c)],
                );
                let slope = try_div(&try_sub(c, x, lim)?, &try_sub(c, a, lim)?, lim)?;
                let pw = eval_piecewise(
                    &[
                        Expr::rel(RelOp::Lt, x, a),
                        zero.clone(),
                        Expr::rel(RelOp::Eq, x, a),
                        half,
                        between,
                        slope,
                        Expr::rel(RelOp::Ge, x, c),
                        zero,
                    ],
                    ctx,
                )?;
                return Ok(Some(pw));
            }
            if logic::decide(&Expr::rel(RelOp::Eq, b, c), ctx)? == Some(true)
                && logic::decide(&Expr::rel(RelOp::Lt, a, b), ctx)? == Some(true)
            {
                let between = Expr::logic(
                    LogicOp::And,
                    vec![Expr::rel(RelOp::Lt, a, x), Expr::rel(RelOp::Lt, x, c)],
                );
                let slope = try_div(&try_sub(x, a, lim)?, &try_sub(c, a, lim)?, lim)?;
                let pw = eval_piecewise(
                    &[
                        Expr::rel(RelOp::Le, x, a),
                        zero.clone(),
                        between,
                        slope,
                        Expr::rel(RelOp::Eq, x, c),
                        half,
                        Expr::rel(RelOp::Gt, x, c),
                        zero,
                    ],
                    ctx,
                )?;
                return Ok(Some(pw));
            }
            let ab = Expr::logic(
                LogicOp::And,
                vec![Expr::rel(RelOp::Lt, a, x), Expr::rel(RelOp::Lt, x, b)],
            );
            let bc = Expr::logic(
                LogicOp::And,
                vec![Expr::rel(RelOp::Lt, b, x), Expr::rel(RelOp::Lt, x, c)],
            );
            let left = try_div(&try_sub(x, a, lim)?, &try_sub(b, a, lim)?, lim)?;
            let right = try_div(&try_sub(c, x, lim)?, &try_sub(c, b, lim)?, lim)?;
            let pw = eval_piecewise(
                &[
                    Expr::rel(RelOp::Le, x, a),
                    zero.clone(),
                    ab,
                    left,
                    Expr::rel(RelOp::Eq, x, b),
                    one,
                    bc,
                    right,
                    Expr::rel(RelOp::Ge, x, c),
                    zero,
                ],
                ctx,
            )?;
            Ok(Some(pw))
        }
        _ => Ok(None),
    }
}

/// Compare two real expressions using `logic::decide` (for sorting breakpoints).
pub(crate) fn cmp_real_expr(a: &Expr, b: &Expr, ctx: &Context) -> Option<Ordering> {
    if a == b {
        return Some(Ordering::Equal);
    }
    if logic::decide(&Expr::rel(RelOp::Lt, a, b), ctx).ok()? == Some(true) {
        return Some(Ordering::Less);
    }
    if logic::decide(&Expr::rel(RelOp::Gt, a, b), ctx).ok()? == Some(true) {
        return Some(Ordering::Greater);
    }
    if logic::decide(&Expr::rel(RelOp::Eq, a, b), ctx).ok()? == Some(true) {
        return Some(Ordering::Equal);
    }
    None
}
