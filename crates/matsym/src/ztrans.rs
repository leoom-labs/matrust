//! Stage 4 t5: unilateral Z-transform (`ztrans`) and inverse Z-transform (`iztrans`).
//!
//! Unilateral Z-transform: `F(z) = sum_{n=0}^{Inf} f(n) * z^(-n)`.
//! Behaviour and default variables follow public MathWorks `ztrans` / `iztrans` documentation;
//! expected values are verified against SymPy / mpmath via `tool/ref-python.sh`.

use std::collections::BTreeMap;

use dashu_int::IBig;
use dashu_ratio::RBig;

use crate::array::{self, SymArray};
use crate::assume;
use crate::diff::derivative;
use crate::elem;
use crate::eval::Context;
use crate::expr::{
    Expr, Func, Node, RelOp, try_add, try_add_all, try_div, try_mul, try_mul_all, try_pow, try_sub,
};
use crate::funcs::{Arg, Out, to_sym};
use crate::integrate::free_of;
use crate::logic;
use crate::num::Number;
use crate::piecewise::{eval_heaviside, eval_kronecker_delta, eval_piecewise};
use crate::poly::{ExpandOpts, expand_expr, numden_expr, simplify_fraction};
use crate::ratfun::{
    FactorMode, coeffs_in, has_sym, kx_expr, partfrac_expr, quorem_expr, symbol_name,
};
use crate::rootof;
use crate::simplify::{SimplifyOpts, simplify_expr};
use crate::subs::{subs_map_ctx, symvar_n};
use crate::sums::sum_definite;
use crate::{Limits, SymError};

type R<T> = Result<T, SymError>;

/// Maximum integer power `k` in `n^k * g(n)` handled by `(-z * d/dz)^k`.
const MAX_POLY_DERIV_ORDER: u64 = 30;
/// Maximum shift `k` in `f(n + k)` or `f(n - k)` or finite sums.
const MAX_SHIFT: i64 = 100;
/// Maximum power in trig/hyperbolic product reduction.
const MAX_TRIG_POW: u64 = 6;
/// Maximum recursion depth inside transform rules.
const MAX_TRANSFORM_DEPTH: usize = 48;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn nargs(args: &[Arg], min: usize, max: usize) -> R<()> {
    if args.len() < min {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > max {
        return Err(invalid("Too many input arguments."));
    }
    Ok(())
}

fn check_depth(depth: usize, lim: &Limits) -> R<()> {
    let cap = lim.max_depth.min(MAX_TRANSFORM_DEPTH);
    if depth > cap {
        return Err(SymError::TooDeep { limit: cap });
    }
    Ok(())
}

fn has_sym_array(a: &SymArray, name: &str) -> bool {
    a.data.iter().any(|e| has_sym(e, name))
}

fn var_arg(a: &Arg, ctx: &Context) -> R<String> {
    let s = to_sym(a, ctx)?;
    s.data
        .first()
        .filter(|_| s.is_scalar())
        .and_then(symbol_name)
        .ok_or_else(|| invalid("Variable must be a symbolic variable."))
}

fn default_var_for(a: &SymArray, preferred: &str) -> String {
    if has_sym_array(a, preferred) {
        return preferred.to_string();
    }
    if let Some(v) = symvar_n(a, 1).first().and_then(symbol_name) {
        return v;
    }
    preferred.to_string()
}

fn fresh_sym(base: &str, avoid: &[&Expr]) -> String {
    let mut name = format!("_{base}_tmp");
    let mut k = 0usize;
    while avoid.iter().any(|e| has_sym(e, &name)) {
        k += 1;
        name = format!("_{base}_tmp{k}");
    }
    name
}

fn small_int(e: &Expr) -> Option<i64> {
    let n = e.as_number().filter(|n| n.is_real() && n.is_integer())?;
    i64::try_from(&n.to_ibig()?).ok()
}

fn small_nonneg_int(e: &Expr, max: u64) -> Option<u64> {
    let n = e.as_number().filter(|n| n.is_real() && n.is_integer())?;
    let i = n.to_ibig()?;
    if i < IBig::ZERO {
        return None;
    }
    u64::try_from(&i).ok().filter(|&v| v <= max)
}

fn real_rational(e: &Expr) -> Option<RBig> {
    let n = e.as_number().filter(|n| n.is_real())?;
    Some(n.re.clone())
}

fn subs1(e: &Expr, old: &Expr, new: &Expr, ctx: &Context) -> R<Expr> {
    if old == new {
        return Ok(e.clone());
    }
    if (has_named_call(e, "ztrans") || has_named_call(e, "iztrans"))
        && let Some(old_name) = symbol_name(old)
    {
        return replace_sym_no_eval(e, &old_name, new, &ctx.limits, 0);
    }
    let mut c = ctx.clone();
    subs_map_ctx(e, &[(old.clone(), new.clone())], &mut c)
}

/// Replace symbol `old` with `new` without re-invoking `ztrans`/`iztrans` (prevents infinite recursion
/// when substituting a non-symbol target into an unevaluated transform call).
fn replace_sym_no_eval(e: &Expr, old: &str, new: &Expr, lim: &Limits, depth: usize) -> R<Expr> {
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    match e.node() {
        Node::Sym(s) if &**s == old => Ok(new.clone()),
        Node::Num(_) | Node::Sym(_) | Node::Const(_) | Node::Bool(_) => Ok(e.clone()),
        Node::Add(v) => {
            let kids = v
                .iter()
                .map(|x| replace_sym_no_eval(x, old, new, lim, depth + 1))
                .collect::<R<Vec<_>>>()?;
            try_add_all(&kids, lim)
        }
        Node::Mul(v) => {
            let kids = v
                .iter()
                .map(|x| replace_sym_no_eval(x, old, new, lim, depth + 1))
                .collect::<R<Vec<_>>>()?;
            try_mul_all(&kids, lim)
        }
        Node::Pow(b, x) => {
            let nb = replace_sym_no_eval(b, old, new, lim, depth + 1)?;
            let nx = replace_sym_no_eval(x, old, new, lim, depth + 1)?;
            try_pow(&nb, &nx, lim)
        }
        Node::Fn(f, v) => {
            let kids = v
                .iter()
                .map(|x| replace_sym_no_eval(x, old, new, lim, depth + 1))
                .collect::<R<Vec<_>>>()?;
            Ok(Expr::func(f.clone(), kids))
        }
        Node::Rel(op, a, b) => {
            let na = replace_sym_no_eval(a, old, new, lim, depth + 1)?;
            let nb = replace_sym_no_eval(b, old, new, lim, depth + 1)?;
            Ok(Expr::rel(*op, &na, &nb))
        }
        Node::Logic(op, v) => {
            let kids = v
                .iter()
                .map(|x| replace_sym_no_eval(x, old, new, lim, depth + 1))
                .collect::<R<Vec<_>>>()?;
            Ok(Expr::logic(*op, kids))
        }
    }
}

fn simplify_light(e: &Expr, ctx: &Context) -> R<Expr> {
    if e.as_number().is_some() || e.size() > 600 {
        return Ok(e.clone());
    }
    let s = simplify_expr(e, &SimplifyOpts::default(), ctx)?;
    Ok(if s.size() <= e.size() + 4 {
        s
    } else {
        e.clone()
    })
}

/// Check if `e` contains an unevaluated `ztrans` or `iztrans` call.
fn has_named_call(e: &Expr, name: &str) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if let Node::Fn(Func::Named(n), _) = t.node()
            && &**n == name
        {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

/// Extract `(alpha, beta)` when `e == alpha * var + beta` with `alpha, beta` free of `var` and `alpha != 0`.
fn extract_linear(e: &Expr, var: &str, ctx: &Context) -> R<Option<(Expr, Expr)>> {
    let Some(cs) = coeffs_in(e, var, ctx)? else {
        return Ok(None);
    };
    if cs.len() != 2 || cs[1].is_zero() {
        return Ok(None);
    }
    Ok(Some((cs[1].clone(), cs[0].clone())))
}

/// Flatten multiplicative factors of `e`.
fn mul_factors(e: &Expr) -> Vec<Expr> {
    match e.node() {
        Node::Mul(v) => v.clone(),
        _ => vec![e.clone()],
    }
}

/// Split `e` into `(free_part, dep_factors)` with respect to `var`.
fn split_free_factors(e: &Expr, var: &str, lim: &Limits) -> R<(Expr, Vec<Expr>)> {
    let mut c = Expr::int(1);
    let mut dep = Vec::new();
    for f in mul_factors(e) {
        if free_of(&f, var) {
            c = try_mul(&c, &f, lim)?;
        } else {
            dep.push(f);
        }
    }
    Ok((c, dep))
}

/// Unevaluated `ztrans(f, var, trans)`.
fn uneval_ztrans(f: &Expr, var: &str, trans: &Expr) -> Expr {
    Expr::call("ztrans", vec![f.clone(), Expr::sym(var), trans.clone()])
}

/// Unevaluated `iztrans(F, var, trans)`.
fn uneval_iztrans(f: &Expr, var: &str, trans: &Expr) -> Expr {
    Expr::call("iztrans", vec![f.clone(), Expr::sym(var), trans.clone()])
}

// ============================================================================
// Public registry entry points: `ztrans` and `iztrans`
// ============================================================================

/// `ztrans(f)`, `ztrans(f, transVar)`, or `ztrans(f, var, transVar)`.
pub fn ztrans_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 3)?;
    let f = to_sym(&args[0], ctx)?;
    let (var, trans) = match args.len() {
        1 => {
            let v = default_var_for(&f, "n");
            let t = if v == "z" { "w" } else { "z" };
            (v, SymArray::scalar(Expr::sym(t)))
        }
        2 => {
            let v = default_var_for(&f, "n");
            let t = to_sym(&args[1], ctx)?;
            (v, t)
        }
        3 => {
            let v = var_arg(&args[1], ctx)?;
            let t = to_sym(&args[2], ctx)?;
            (v, t)
        }
        _ => unreachable!(),
    };
    let c: &Context = ctx;
    let out = array::zip_with(&f, &trans, Some(&c.cancel), |fe, te| {
        ztrans_with_target(fe, &var, te, c)
    })?;
    Ok(vec![Arg::Sym(out)])
}

/// `iztrans(F)`, `iztrans(F, transVar)`, or `iztrans(F, var, transVar)`.
pub fn iztrans_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 3)?;
    let f = to_sym(&args[0], ctx)?;
    let (var, trans) = match args.len() {
        1 => {
            let v = default_var_for(&f, "z");
            let t = if v == "n" { "k" } else { "n" };
            (v, SymArray::scalar(Expr::sym(t)))
        }
        2 => {
            let v = default_var_for(&f, "z");
            let t = to_sym(&args[1], ctx)?;
            (v, t)
        }
        3 => {
            let v = var_arg(&args[1], ctx)?;
            let t = to_sym(&args[2], ctx)?;
            (v, t)
        }
        _ => unreachable!(),
    };
    let c: &Context = ctx;
    let out = array::zip_with(&f, &trans, Some(&c.cancel), |fe, te| {
        iztrans_with_target(fe, &var, te, c)
    })?;
    Ok(vec![Arg::Sym(out)])
}

/// Compute `ztrans(f, var, target)` where `target` may be a symbol or arbitrary expression.
fn ztrans_with_target(f: &Expr, var: &str, target: &Expr, ctx: &Context) -> R<Expr> {
    if let Some(tname) = symbol_name(target)
        && tname != var
        && !has_sym(f, &tname)
    {
        return ztrans_expr(f, var, &tname, ctx);
    }
    let tmp = fresh_sym("zt", &[f, &Expr::sym(var), target]);
    let res = ztrans_expr(f, var, &tmp, ctx)?;
    subs1(&res, &Expr::sym(&tmp), target, ctx)
}

/// Compute `iztrans(F, var, target)` where `target` may be a symbol or arbitrary expression.
fn iztrans_with_target(f: &Expr, var: &str, target: &Expr, ctx: &Context) -> R<Expr> {
    if let Some(tname) = symbol_name(target)
        && tname != var
        && !has_sym(f, &tname)
    {
        return iztrans_expr(f, var, &tname, ctx);
    }
    let tmp = fresh_sym("izt", &[f, &Expr::sym(var), target]);
    let res = iztrans_expr(f, var, &tmp, ctx)?;
    subs1(&res, &Expr::sym(&tmp), target, ctx)
}

// ============================================================================
// Forward Z-transform: `ztrans_expr`
// ============================================================================

/// Compute the unilateral Z-transform `sum_{n=0}^{Inf} f(n) * z^(-n)` with respect to `var` -> `trans_var`.
pub fn ztrans_expr(f: &Expr, var: &str, trans_var: &str, ctx: &Context) -> R<Expr> {
    if var == trans_var {
        let tmp = fresh_sym("zt", &[f, &Expr::sym(var)]);
        let res = ztrans_inner(f, var, &tmp, ctx, 0, true)?;
        return subs1(&res, &Expr::sym(&tmp), &Expr::sym(trans_var), ctx);
    }
    ztrans_inner(f, var, trans_var, ctx, 0, true)
}

fn ztrans_inner(
    f: &Expr,
    n: &str,
    z: &str,
    ctx: &Context,
    depth: usize,
    allow_expand: bool,
) -> R<Expr> {
    check_depth(depth, &ctx.limits)?;
    ctx.check_cancel()?;
    let lim = &ctx.limits;
    let ze = Expr::sym(z);

    // Equations: transform both sides.
    if let Node::Rel(RelOp::Eq, lhs, rhs) = f.node() {
        let l = ztrans_inner(lhs, n, z, ctx, depth + 1, allow_expand)?;
        let r = ztrans_inner(rhs, n, z, ctx, depth + 1, allow_expand)?;
        return Ok(Expr::rel(RelOp::Eq, &l, &r));
    }

    if f.is_nan() {
        return Ok(Expr::nan());
    }
    if f.is_zero() {
        return Ok(Expr::int(0));
    }

    // Constant with respect to n: c -> c * z / (z - 1).
    if free_of(f, n) {
        let z_over_zm1 = try_div(&ze, &try_sub(&ze, &Expr::int(1), lim)?, lim)?;
        return try_mul(f, &z_over_zm1, lim);
    }

    // Inverse of unevaluated iztrans(F, z_var, n) -> F(z).
    if let Node::Fn(Func::Named(fname), args) = f.node()
        && &**fname == "iztrans"
        && args.len() == 3
        && symbol_name(&args[2]).as_deref() == Some(n)
    {
        return subs1(&args[0], &args[1], &ze, ctx);
    }

    // Linearity over sums.
    if let Node::Add(terms) = f.node() {
        let mut out = Vec::with_capacity(terms.len());
        for t in terms {
            out.push(ztrans_inner(t, n, z, ctx, depth + 1, allow_expand)?);
        }
        return try_add_all(&out, lim);
    }

    // Pull out n-independent multiplicative factors.
    let (c, dep) = split_free_factors(f, n, lim)?;
    if !c.is_one() {
        let rest = if dep.is_empty() {
            Expr::int(1)
        } else {
            try_mul_all(&dep, lim)?
        };
        let zrest = ztrans_inner(&rest, n, z, ctx, depth + 1, allow_expand)?;
        return try_mul(&c, &zrest, lim);
    }

    // Try direct pattern rules on `f` (now has no n-free scalar prefactor).
    if let Some(res) = ztrans_rules(f, n, z, ctx, depth)? {
        return Ok(res);
    }

    // Expansion fallback for products/powers of sums like (n + 1)^2, (a^n + 1)*sin(w*n), etc.
    if allow_expand {
        let expanded = expand_expr(f, ExpandOpts::default(), ctx)?;
        if expanded != *f {
            let res = ztrans_inner(&expanded, n, z, ctx, depth + 1, false)?;
            if !has_named_call(&res, "ztrans") {
                return Ok(res);
            }
        }
    }

    // Fallback to `sums.rs`: sum_{n=0}^{Inf} f * z^(-n).
    if let Some(res) = ztrans_sums_fallback(f, n, z, ctx)? {
        return Ok(res);
    }

    Ok(uneval_ztrans(f, n, &ze))
}

fn ztrans_rules(f: &Expr, n: &str, z: &str, ctx: &Context, depth: usize) -> R<Option<Expr>> {
    // 1. kroneckerDelta factor: kroneckerDelta(u, v) * rest(n)
    if let Some(res) = ztrans_kronecker(f, n, z, ctx)? {
        return Ok(Some(res));
    }

    // 2. heaviside factor: heaviside(alpha*n + beta) * rest(n)
    if let Some(res) = ztrans_heaviside(f, n, z, ctx, depth)? {
        return Ok(Some(res));
    }

    // 3. Geometric / exponential damping: a^(alpha*n + beta) * g(n) or exp(alpha*n + beta) * g(n)
    if let Some(res) = ztrans_damping(f, n, z, ctx, depth)? {
        return Ok(Some(res));
    }

    // 4. Polynomial factor: n^k * g(n) -> (-z * d/dz)^k Z{g}(z)
    if let Some(res) = ztrans_poly_mul(f, n, z, ctx, depth)? {
        return Ok(Some(res));
    }

    // 5. Trig & hyperbolic functions (and small powers / products)
    if let Some(res) = ztrans_trig_hyp(f, n, z, ctx, depth)? {
        return Ok(Some(res));
    }

    // 6. Factorials, gamma, pochhammer, binomials, 1/(n + k)
    if let Some(res) = ztrans_special_discrete(f, n, z, ctx, depth)? {
        return Ok(Some(res));
    }

    // 7. Time shifts of unknown functions: f(n + k) and f(n - k)
    if let Some(res) = ztrans_unknown_shift(f, n, z, ctx)? {
        return Ok(Some(res));
    }

    Ok(None)
}

/// Rule 1: `kroneckerDelta(u, v) * rest(n)`.
fn ztrans_kronecker(f: &Expr, n: &str, z: &str, ctx: &Context) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let factors = mul_factors(f);
    let idx = factors.iter().position(|fac| {
        matches!(fac.node(), Node::Fn(Func::KroneckerDelta, a) if a.len() == 2 && (!free_of(&a[0], n) || !free_of(&a[1], n)))
    });
    let Some(idx) = idx else {
        return Ok(None);
    };
    let Node::Fn(Func::KroneckerDelta, kd_args) = factors[idx].node() else {
        unreachable!();
    };
    let diff = expand_expr(
        &try_sub(&kd_args[0], &kd_args[1], lim)?,
        ExpandOpts::default(),
        ctx,
    )?;
    let Some((alpha, beta)) = extract_linear(&diff, n, ctx)? else {
        return Ok(None);
    };
    let n0 = simplify_fraction(
        &try_div(&try_mul(&Expr::int(-1), &beta, lim)?, &alpha, lim)?,
        false,
        ctx,
    )?;
    let mut rest_factors = Vec::with_capacity(factors.len() - 1);
    for (i, fac) in factors.iter().enumerate() {
        if i != idx {
            rest_factors.push(fac.clone());
        }
    }
    let rest = if rest_factors.is_empty() {
        Expr::int(1)
    } else {
        try_mul_all(&rest_factors, lim)?
    };
    let ne = Expr::sym(n);
    let ze = Expr::sym(z);

    if let Some(num) = n0.as_number() {
        if !num.is_real() || !num.is_integer() || num.is_negative() {
            return Ok(Some(Expr::int(0)));
        }
        let val = subs1(&rest, &ne, &n0, ctx)?;
        if num.is_zero() {
            return Ok(Some(val));
        }
        let neg_n0 = try_mul(&Expr::int(-1), &n0, lim)?;
        let zpow = try_pow(&ze, &neg_n0, lim)?;
        return Ok(Some(try_mul(&val, &zpow, lim)?));
    }

    // Symbolic n0: check assumptions.
    if assume::is_negative(&n0, ctx) == Some(true) || assume::is_integer(&n0, ctx) == Some(false) {
        return Ok(Some(Expr::int(0)));
    }
    if assume::is_integer(&n0, ctx) == Some(true) && assume::is_nonnegative(&n0, ctx) == Some(true)
    {
        let val = subs1(&rest, &ne, &n0, ctx)?;
        let neg_n0 = try_mul(&Expr::int(-1), &n0, lim)?;
        let zpow = try_pow(&ze, &neg_n0, lim)?;
        return Ok(Some(try_mul(&val, &zpow, lim)?));
    }

    Ok(None)
}

/// Rule 2: `heaviside(alpha * n + beta) * rest(n)`.
fn ztrans_heaviside(f: &Expr, n: &str, z: &str, ctx: &Context, depth: usize) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let factors = mul_factors(f);
    let idx = factors.iter().position(|fac| {
        matches!(fac.node(), Node::Fn(Func::Heaviside, a) if a.len() == 1 && !free_of(&a[0], n))
    });
    let Some(idx) = idx else {
        return Ok(None);
    };
    let Node::Fn(Func::Heaviside, h_args) = factors[idx].node() else {
        unreachable!();
    };
    let Some((alpha, beta)) = extract_linear(&h_args[0], n, ctx)? else {
        return Ok(None);
    };
    let (Some(a_rat), Some(b_rat)) = (real_rational(&alpha), real_rational(&beta)) else {
        return Ok(None);
    };
    if a_rat == RBig::ZERO {
        return Ok(None);
    }

    let mut rest_factors = Vec::with_capacity(factors.len() - 1);
    for (i, fac) in factors.iter().enumerate() {
        if i != idx {
            rest_factors.push(fac.clone());
        }
    }
    let rest = if rest_factors.is_empty() {
        Expr::int(1)
    } else {
        try_mul_all(&rest_factors, lim)?
    };

    let thresh = -&b_rat / &a_rat; // alpha * n + beta = 0 at n = thresh
    let ne = Expr::sym(n);
    let ze = Expr::sym(z);

    if a_rat > RBig::ZERO {
        // heaviside(alpha*n + beta) = 0 for n < thresh, h0 at n == thresh, 1 for n > thresh.
        if thresh < RBig::ZERO {
            // Strictly positive for all n >= 0.
            return Ok(Some(ztrans_inner(&rest, n, z, ctx, depth + 1, true)?));
        }
        let is_int = thresh.denominator() == &dashu_int::UBig::ONE;
        if is_int {
            let Some(k) = i64::try_from(thresh.numerator())
                .ok()
                .filter(|&v| v <= MAX_SHIFT)
            else {
                return Ok(None);
            };
            let rest_shifted = if k == 0 {
                rest.clone()
            } else {
                subs1(&rest, &ne, &try_add(&ne, &Expr::int(k), lim)?, ctx)?
            };
            let h0 = &ctx.prefs.heaviside_at_origin;
            // Special clean shape for plain heaviside(n - k): z^(-k) * (1/(z - 1) + h0)
            // which equals z/(z - 1) when h0 = 1, 1/(z - 1) when h0 = 0, and 1/(z - 1) + 1/2 when h0 = 1/2.
            if rest.is_one() {
                let base = if h0.is_one() {
                    try_div(&ze, &try_sub(&ze, &Expr::int(1), lim)?, lim)?
                } else if h0.is_zero() {
                    try_div(&Expr::int(1), &try_sub(&ze, &Expr::int(1), lim)?, lim)?
                } else {
                    try_add(
                        &try_div(&Expr::int(1), &try_sub(&ze, &Expr::int(1), lim)?, lim)?,
                        h0,
                        lim,
                    )?
                };
                if k == 0 {
                    return Ok(Some(base));
                }
                let zk = try_pow(&ze, &Expr::int(-k), lim)?;
                return Ok(Some(try_mul(&zk, &base, lim)?));
            }
            let zt = ztrans_inner(&rest_shifted, n, z, ctx, depth + 1, true)?;
            let gk = subs1(&rest, &ne, &Expr::int(k), ctx)?;
            let corr = try_mul(&try_sub(h0, &Expr::int(1), lim)?, &gk, lim)?;
            let inner = try_add(&zt, &corr, lim)?;
            if k == 0 {
                return Ok(Some(inner));
            }
            let zk = try_pow(&ze, &Expr::int(-k), lim)?;
            Ok(Some(try_mul(&zk, &inner, lim)?))
        } else {
            // Non-integer positive threshold: H = 0 for n < ceil(thresh), 1 for n >= ceil(thresh).
            let ceil_k = thresh.ceil();
            let Some(k) = i64::try_from(&ceil_k)
                .ok()
                .filter(|&v| (1..=MAX_SHIFT).contains(&v))
            else {
                return Ok(None);
            };
            let rest_shifted = subs1(&rest, &ne, &try_add(&ne, &Expr::int(k), lim)?, ctx)?;
            let zt = ztrans_inner(&rest_shifted, n, z, ctx, depth + 1, true)?;
            let zk = try_pow(&ze, &Expr::int(-k), lim)?;
            Ok(Some(try_mul(&zk, &zt, lim)?))
        }
    } else {
        // alpha < 0: H(alpha*n + beta) = 0 for n > thresh.
        if thresh < RBig::ZERO {
            return Ok(Some(Expr::int(0)));
        }
        let fl = thresh.floor();
        let Some(k_max) = i64::try_from(&fl)
            .ok()
            .filter(|&v| (0..=MAX_SHIFT).contains(&v))
        else {
            return Ok(None);
        };
        let mut terms = Vec::new();
        for j in 0..=k_max {
            ctx.check_cancel()?;
            let je = Expr::int(j);
            let arg_j = subs1(&h_args[0], &ne, &je, ctx)?;
            let hj = eval_heaviside(&arg_j, ctx)?;
            if hj.is_zero() {
                continue;
            }
            let rj = subs1(&rest, &ne, &je, ctx)?;
            let term = try_mul(&hj, &rj, lim)?;
            let term = if j == 0 {
                term
            } else {
                try_mul(&term, &try_pow(&ze, &Expr::int(-j), lim)?, lim)?
            };
            terms.push(term);
        }
        if terms.is_empty() {
            return Ok(Some(Expr::int(0)));
        }
        Ok(Some(try_add_all(&terms, lim)?))
    }
}

/// Whether `(exp(u))^p == exp(p*u)` holds on the principal branch:
/// true for integer `p`, or when `u` is provably real on the transform domain (`var` real).
fn can_combine_exp_pow(u: &Expr, p: &Expr, var: &str, ctx: &Context) -> bool {
    if p.as_number().is_some_and(|x| x.is_real() && x.is_integer())
        || assume::is_integer(p, ctx) == Some(true)
    {
        return true;
    }
    let ve = Expr::sym(var);
    if assume::is_real(&ve, ctx) == Some(true) {
        return assume::is_real(u, ctx) == Some(true);
    }
    let mut sub_ctx = ctx.clone();
    if assume::assume_type(&ve, "real", true, &mut sub_ctx).is_ok() {
        return assume::is_real(u, &sub_ctx) == Some(true);
    }
    false
}

/// Rule 3: Geometric and exponential damping `r^n * g(n)` (`a^(alpha*n + beta)`, `exp(alpha*n + beta)`).
fn ztrans_damping(f: &Expr, n: &str, z: &str, ctx: &Context, depth: usize) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let factors = mul_factors(f);
    let mut base_r = Expr::int(1);
    let mut const_c = Expr::int(1);
    let mut rest = Vec::new();
    let mut extracted = false;

    for fac in &factors {
        match fac.node() {
            Node::Pow(b, exp) if free_of(b, n) && !free_of(exp, n) => {
                if let Some((alpha, beta)) = extract_linear(exp, n, ctx)? {
                    let ra = try_pow(b, &alpha, lim)?;
                    let cb = try_pow(b, &beta, lim)?;
                    base_r = try_mul(&base_r, &ra, lim)?;
                    const_c = try_mul(&const_c, &cb, lim)?;
                    extracted = true;
                    continue;
                }
            }
            Node::Pow(b, exp)
                if matches!(b.node(), Node::Fn(Func::Exp, a) if a.len() == 1)
                    && free_of(exp, n) =>
            {
                let Node::Fn(Func::Exp, a) = b.node() else {
                    unreachable!();
                };
                if can_combine_exp_pow(&a[0], exp, n, ctx) {
                    let ku = try_mul(exp, &a[0], lim)?;
                    if let Some((alpha, beta)) = extract_linear(&ku, n, ctx)? {
                        let ra = elem::exp(&alpha, lim)?;
                        let cb = elem::exp(&beta, lim)?;
                        base_r = try_mul(&base_r, &ra, lim)?;
                        const_c = try_mul(&const_c, &cb, lim)?;
                        extracted = true;
                        continue;
                    }
                }
            }
            Node::Fn(Func::Exp, a) if a.len() == 1 && !free_of(&a[0], n) => {
                if let Some((alpha, beta)) = extract_linear(&a[0], n, ctx)? {
                    let ra = elem::exp(&alpha, lim)?;
                    let cb = elem::exp(&beta, lim)?;
                    base_r = try_mul(&base_r, &ra, lim)?;
                    const_c = try_mul(&const_c, &cb, lim)?;
                    extracted = true;
                    continue;
                }
            }
            _ => {}
        }
        rest.push(fac.clone());
    }

    if !extracted {
        return Ok(None);
    }

    let ze = Expr::sym(z);
    if rest.is_empty() {
        // Pure geometric: const_c * z / (z - base_r).
        let res = try_div(&ze, &try_sub(&ze, &base_r, lim)?, lim)?;
        return Ok(Some(try_mul(&const_c, &res, lim)?));
    }

    // Frequency scaling: Z{r^n * rest(n)}(z) = Z{rest(n)}(z / r).
    let rest_expr = try_mul_all(&rest, lim)?;
    let tmp = fresh_sym("zs", &[&rest_expr, &base_r, &ze, &Expr::sym(n)]);
    let g_tmp = ztrans_inner(&rest_expr, n, &tmp, ctx, depth + 1, true)?;
    let scaled_z = try_div(&ze, &base_r, lim)?;
    let subbed = subs1(&g_tmp, &Expr::sym(&tmp), &scaled_z, ctx)?;
    let cleaned = if has_named_call(&subbed, "ztrans") {
        subbed
    } else {
        clean_scaled_rational(&subbed, z, ctx)?
    };
    Ok(Some(try_mul(&const_c, &cleaned, lim)?))
}

/// Clean up a rational expression after `z -> z/a` while preserving factored powers `(z - a)^m`.
fn clean_scaled_rational(e: &Expr, z: &str, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    // Check if `e` has denominator factors like (z/a - 1)^m -> (z - a)^m / a^m, keeping powers factored.
    let factors = mul_factors(e);
    let mut num_parts = Vec::new();
    let mut den_parts: Vec<(Expr, i64)> = Vec::new();
    let mut has_pow_den = false;
    for fac in &factors {
        if let Node::Pow(b, exp) = fac.node()
            && let Some(k) = small_int(exp)
            && k < 0
            && has_sym(b, z)
        {
            let (bn, bd) = numden_expr(b, ctx)?;
            if !bd.is_one() {
                has_pow_den = true;
                num_parts.push(try_pow(&bd, &Expr::int(-k), lim)?);
                den_parts.push((bn, -k));
                continue;
            }
        }
        num_parts.push(fac.clone());
    }
    if has_pow_den {
        let num = simplify_fraction(&try_mul_all(&num_parts, lim)?, false, ctx)?;
        let mut den = Expr::int(1);
        for (b, m) in den_parts {
            let bp = try_pow(&b, &Expr::int(m), lim)?;
            den = try_mul(&den, &bp, lim)?;
        }
        return try_div(&num, &den, lim);
    }
    simplify_fraction(e, false, ctx)
}

/// Rule 4: `n^k * g(n) -> (-z * d/dz)^k Z{g}(z)` for positive integer `k`.
fn ztrans_poly_mul(f: &Expr, n: &str, z: &str, ctx: &Context, depth: usize) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let factors = mul_factors(f);
    let mut k_total: u64 = 0;
    let mut rest = Vec::new();

    for fac in &factors {
        if matches!(fac.node(), Node::Sym(s) if &**s == n) {
            k_total = k_total.saturating_add(1);
        } else if let Node::Pow(b, exp) = fac.node()
            && matches!(b.node(), Node::Sym(s) if &**s == n)
            && let Some(k) = small_nonneg_int(exp, MAX_POLY_DERIV_ORDER)
            && k >= 1
        {
            k_total = k_total.saturating_add(k);
        } else {
            rest.push(fac.clone());
        }
    }

    if k_total == 0 || k_total > MAX_POLY_DERIV_ORDER {
        return Ok(None);
    }

    let rest_expr = if rest.is_empty() {
        Expr::int(1)
    } else {
        try_mul_all(&rest, lim)?
    };
    let g_z = ztrans_inner(&rest_expr, n, z, ctx, depth + 1, true)?;
    if has_named_call(&g_z, "ztrans") {
        return Ok(None);
    }

    let mut cur = g_z;
    for _ in 0..k_total {
        ctx.check_cancel()?;
        cur = apply_neg_z_deriv(&cur, z, ctx)?;
    }
    Ok(Some(cur))
}

/// Apply `-z * d/dz(e)` while keeping a single factored polynomial denominator `base^m` intact.
fn apply_neg_z_deriv(e: &Expr, z: &str, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let ze = Expr::sym(z);
    let neg_z = try_mul(&Expr::int(-1), &ze, lim)?;

    // Check if e == num / base^m with a single z-dependent denominator power `base^m`.
    let factors = mul_factors(e);
    let mut num_parts = Vec::new();
    let mut den_base: Option<(Expr, i64)> = None;
    let mut simple_single_den = true;
    for fac in &factors {
        if let Node::Pow(b, exp) = fac.node()
            && let Some(k) = small_int(exp)
            && k < 0
            && has_sym(b, z)
        {
            if den_base.is_none() {
                den_base = Some((b.clone(), -k));
            } else {
                simple_single_den = false;
            }
        } else {
            num_parts.push(fac.clone());
        }
    }

    if simple_single_den && let Some((base, m)) = den_base {
        let num = if num_parts.is_empty() {
            Expr::int(1)
        } else {
            try_mul_all(&num_parts, lim)?
        };
        if coeffs_in(&num, z, ctx)?.is_some() && coeffs_in(&base, z, ctx)?.is_some() {
            let dnum = derivative(&num, z, ctx)?;
            let dbase = derivative(&base, z, ctx)?;
            // (-z) * (dnum * base - m * num * dbase) / base^(m + 1)
            let t1 = try_mul(&dnum, &base, lim)?;
            let t2 = try_mul(&Expr::int(m), &try_mul(&num, &dbase, lim)?, lim)?;
            let raw_num = expand_expr(&try_sub(&t1, &t2, lim)?, ExpandOpts::default(), ctx)?;
            let mut new_num =
                expand_expr(&try_mul(&neg_z, &raw_num, lim)?, ExpandOpts::default(), ctx)?;
            let mut new_m = m + 1;
            // Cancel any common factor of `base` dividing `new_num`.
            while new_m > 0 {
                let (q, r) = quorem_expr(&new_num, &base, Some(z), ctx)?;
                if r.is_zero() {
                    new_num = q;
                    new_m -= 1;
                } else {
                    break;
                }
            }
            // Factor out a leading `z` from `new_num` if divisible by `z` (for clean z*(z+1)/(z-1)^3).
            let nice_num = factor_out_z_and_sign(&new_num, z, ctx)?;
            if new_m == 0 {
                return Ok(nice_num);
            }
            let den = try_pow(&base, &Expr::int(new_m), lim)?;
            return try_div(&nice_num, &den, lim);
        }
    }

    let d = derivative(e, z, ctx)?;
    let prod = try_mul(&neg_z, &d, lim)?;
    simplify_fraction(&prod, false, ctx)
}

/// If polynomial `p` in `z` has zero constant term and degree >= 2, rewrite `p` as `z * q(z)`.
fn factor_out_z_and_sign(p: &Expr, z: &str, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let Some(cs) = coeffs_in(p, z, ctx)? else {
        return Ok(p.clone());
    };
    if cs.len() >= 3 && cs[0].is_zero() {
        let ze = Expr::sym(z);
        let q = kx_expr(&cs[1..], &ze, ctx)?;
        return try_mul(&ze, &q, lim);
    }
    Ok(p.clone())
}

/// Rule 5: Trigonometric & hyperbolic functions (and small products/powers of them).
fn ztrans_trig_hyp(f: &Expr, n: &str, z: &str, ctx: &Context, depth: usize) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let ze = Expr::sym(z);
    let z2 = try_pow(&ze, &Expr::int(2), lim)?;

    // Single trig/hyperbolic call with linear argument w*n + b.
    if let Node::Fn(func, args) = f.node()
        && args.len() == 1
        && matches!(func, Func::Sin | Func::Cos | Func::Sinh | Func::Cosh)
        && let Some((w, b)) = extract_linear(&args[0], n, ctx)?
    {
        let two_z = try_mul(&Expr::int(2), &ze, lim)?;
        match func {
            Func::Sin | Func::Cos => {
                let cw = elem::trig(Func::Cos, &w, lim)?;
                let sw = elem::trig(Func::Sin, &w, lim)?;
                let den = try_add(
                    &try_sub(&z2, &try_mul(&two_z, &cw, lim)?, lim)?,
                    &Expr::int(1),
                    lim,
                )?;
                let num = if b.is_zero() {
                    if *func == Func::Sin {
                        try_mul(&ze, &sw, lim)?
                    } else {
                        try_mul(&ze, &try_sub(&ze, &cw, lim)?, lim)?
                    }
                } else {
                    let wmb = try_sub(&w, &b, lim)?;
                    if *func == Func::Sin {
                        let sb = elem::trig(Func::Sin, &b, lim)?;
                        let swmb = elem::trig(Func::Sin, &wmb, lim)?;
                        try_mul(&ze, &try_add(&try_mul(&ze, &sb, lim)?, &swmb, lim)?, lim)?
                    } else {
                        let cb = elem::trig(Func::Cos, &b, lim)?;
                        let cwmb = elem::trig(Func::Cos, &wmb, lim)?;
                        try_mul(&ze, &try_sub(&try_mul(&ze, &cb, lim)?, &cwmb, lim)?, lim)?
                    }
                };
                let frac = try_div(&num, &den, lim)?;
                // Simplify degenerate cases like cos(pi*n) -> z*(z + 1)/(z + 1)^2 = z/(z + 1).
                if sw.is_zero() {
                    return Ok(Some(simplify_fraction(&frac, false, ctx)?));
                }
                return Ok(Some(frac));
            }
            Func::Sinh | Func::Cosh => {
                let cw = elem::hyp(Func::Cosh, &w, lim)?;
                let sw = elem::hyp(Func::Sinh, &w, lim)?;
                let den = try_add(
                    &try_sub(&z2, &try_mul(&two_z, &cw, lim)?, lim)?,
                    &Expr::int(1),
                    lim,
                )?;
                let num = if b.is_zero() {
                    if *func == Func::Sinh {
                        try_mul(&ze, &sw, lim)?
                    } else {
                        try_mul(&ze, &try_sub(&ze, &cw, lim)?, lim)?
                    }
                } else {
                    let wmb = try_sub(&w, &b, lim)?;
                    if *func == Func::Sinh {
                        let sb = elem::hyp(Func::Sinh, &b, lim)?;
                        let swmb = elem::hyp(Func::Sinh, &wmb, lim)?;
                        try_mul(&ze, &try_add(&try_mul(&ze, &sb, lim)?, &swmb, lim)?, lim)?
                    } else {
                        let cb = elem::hyp(Func::Cosh, &b, lim)?;
                        let cwmb = elem::hyp(Func::Cosh, &wmb, lim)?;
                        try_mul(&ze, &try_sub(&try_mul(&ze, &cb, lim)?, &cwmb, lim)?, lim)?
                    }
                };
                return Ok(Some(try_div(&num, &den, lim)?));
            }
            _ => unreachable!(),
        }
    }

    // Products / small integer powers of trig/hyperbolic functions with linear args in n
    // (e.g., sin(w*n)^2, cos(w*n)^2, sin(a*n)*cos(b*n)).
    let factors = mul_factors(f);
    let mut is_trig_prod = false;
    let mut total_pow = 0u64;
    for fac in &factors {
        match fac.node() {
            Node::Fn(func @ (Func::Sin | Func::Cos | Func::Sinh | Func::Cosh), a)
                if a.len() == 1 && extract_linear(&a[0], n, ctx)?.is_some() =>
            {
                is_trig_prod = true;
                total_pow += 1;
            }
            Node::Pow(base, exp) => {
                if let Some(k) = small_nonneg_int(exp, MAX_TRIG_POW)
                    && k >= 2
                    && let Node::Fn(func @ (Func::Sin | Func::Cos | Func::Sinh | Func::Cosh), a) =
                        base.node()
                    && a.len() == 1
                    && extract_linear(&a[0], n, ctx)?.is_some()
                {
                    let _ = func;
                    is_trig_prod = true;
                    total_pow += k;
                } else {
                    return Ok(None);
                }
            }
            _ => return Ok(None),
        }
    }
    if !is_trig_prod || !(2..=MAX_TRIG_POW).contains(&total_pow) {
        return Ok(None);
    }

    // Rewrite each factor to exponentials, expand, transform each term, and simplify.
    let mut rewritten = Vec::with_capacity(factors.len());
    for fac in &factors {
        rewritten.push(trig_hyp_to_exp(fac, lim)?);
    }
    let prod = try_mul_all(&rewritten, lim)?;
    let expanded = expand_expr(&prod, ExpandOpts::default(), ctx)?;
    let z_res = ztrans_inner(&expanded, n, z, ctx, depth + 1, false)?;
    if has_named_call(&z_res, "ztrans") {
        return Ok(None);
    }
    let combined = simplify_fraction(&z_res, false, ctx)?;
    Ok(Some(simplify_light(&combined, ctx)?))
}

/// Convert `sin/cos/sinh/cosh` (or a small positive power of one) to `exp` form.
fn trig_hyp_to_exp(fac: &Expr, lim: &Limits) -> R<Expr> {
    if let Node::Pow(b, e) = fac.node() {
        let base_exp = trig_hyp_to_exp(b, lim)?;
        return try_pow(&base_exp, e, lim);
    }
    let Node::Fn(func, args) = fac.node() else {
        return Ok(fac.clone());
    };
    let u = &args[0];
    let i_u = try_mul(&Expr::i(), u, lim)?;
    let neg_i_u = try_mul(&Expr::int(-1), &i_u, lim)?;
    let neg_u = try_mul(&Expr::int(-1), u, lim)?;
    match func {
        Func::Sin => {
            let num = try_sub(&elem::exp(&i_u, lim)?, &elem::exp(&neg_i_u, lim)?, lim)?;
            let den = try_mul(&Expr::int(2), &Expr::i(), lim)?;
            try_div(&num, &den, lim)
        }
        Func::Cos => {
            let num = try_add(&elem::exp(&i_u, lim)?, &elem::exp(&neg_i_u, lim)?, lim)?;
            try_div(&num, &Expr::int(2), lim)
        }
        Func::Sinh => {
            let num = try_sub(&elem::exp(u, lim)?, &elem::exp(&neg_u, lim)?, lim)?;
            try_div(&num, &Expr::int(2), lim)
        }
        Func::Cosh => {
            let num = try_add(&elem::exp(u, lim)?, &elem::exp(&neg_u, lim)?, lim)?;
            try_div(&num, &Expr::int(2), lim)
        }
        _ => Ok(fac.clone()),
    }
}

/// Rule 6: `1/factorial(n + k)`, `1/gamma(n + k)`, `1/(n + k)`, `nchoosek(n + m, k)`,
/// `pochhammer(a, n) / factorial(n)`, `pochhammer(n + m, k)`.
fn ztrans_special_discrete(
    f: &Expr,
    n: &str,
    z: &str,
    ctx: &Context,
    depth: usize,
) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let ze = Expr::sym(z);

    // 1 / factorial(n + k) or 1 / gamma(n + k) (k >= 0 for factorial, k >= 1 for gamma).
    if let Node::Pow(base, exp) = f.node()
        && exp.as_number().is_some_and(|x| x.is_minus_one())
    {
        // 1 / factorial(n + k)
        if let Node::Fn(Func::Factorial, a) = base.node()
            && a.len() == 1
            && let Some((alpha, beta)) = extract_linear(&a[0], n, ctx)?
            && alpha.is_one()
            && let Some(k) = small_nonneg_int(&beta, MAX_SHIFT as u64)
        {
            return Ok(Some(ztrans_inv_factorial(k, &ze, ctx)?));
        }
        // 1 / gamma(n + k) = 1 / factorial(n + k - 1) for integer k >= 1
        if let Node::Fn(Func::Gamma, a) = base.node()
            && a.len() == 1
            && let Some((alpha, beta)) = extract_linear(&a[0], n, ctx)?
            && alpha.is_one()
            && let Some(k) = small_nonneg_int(&beta, (MAX_SHIFT + 1) as u64)
            && k >= 1
        {
            return Ok(Some(ztrans_inv_factorial(k - 1, &ze, ctx)?));
        }
        // 1 / (n + k) for integer k >= 1
        if let Some((alpha, beta)) = extract_linear(base, n, ctx)? {
            let shift = simplify_fraction(&try_div(&beta, &alpha, lim)?, false, ctx)?;
            if let Some(k) = small_nonneg_int(&shift, MAX_SHIFT as u64)
                && k >= 1
            {
                let res = ztrans_inv_linear(k, &ze, ctx)?;
                return Ok(Some(try_div(&res, &alpha, lim)?));
            }
        }
    }

    // pochhammer(a, n) / factorial(n) -> (z / (z - 1))^a
    let factors = mul_factors(f);
    if factors.len() == 2 {
        let mut poch_a: Option<Expr> = None;
        let mut has_inv_fact = false;
        for fac in &factors {
            match fac.node() {
                Node::Fn(Func::Pochhammer, args)
                    if args.len() == 2
                        && free_of(&args[0], n)
                        && matches!(args[1].node(), Node::Sym(s) if &**s == n) =>
                {
                    poch_a = Some(args[0].clone());
                }
                Node::Pow(b, e)
                    if e.as_number().is_some_and(|x| x.is_minus_one())
                        && matches!(b.node(), Node::Fn(Func::Factorial, a) if a.len() == 1 && matches!(a[0].node(), Node::Sym(s) if &**s == n)) =>
                {
                    has_inv_fact = true;
                }
                _ => {}
            }
        }
        if has_inv_fact && let Some(a) = poch_a {
            let base = try_div(&ze, &try_sub(&ze, &Expr::int(1), lim)?, lim)?;
            return Ok(Some(try_pow(&base, &a, lim)?));
        }
    }

    // nchoosek(n + m, k) for fixed nonnegative integer k
    if let Node::Fn(Func::Nchoosek, args) = f.node()
        && args.len() == 2
        && let Some(k) = small_nonneg_int(&args[1], MAX_POLY_DERIV_ORDER)
        && let Some((alpha, beta)) = extract_linear(&args[0], n, ctx)?
        && alpha.is_one()
    {
        // Fast clean formula when beta is an integer m with 0 <= m <= k: z^(m+1) / (z - 1)^(k+1).
        if let Some(m) = small_nonneg_int(&beta, k) {
            let num = try_pow(&ze, &Expr::int((m + 1) as i64), lim)?;
            let den = try_pow(
                &try_sub(&ze, &Expr::int(1), lim)?,
                &Expr::int((k + 1) as i64),
                lim,
            )?;
            return Ok(Some(try_div(&num, &den, lim)?));
        }
        // General polynomial expansion of C(n + beta, k) = prod_{j=0}^{k-1} (n + beta - j) / k!.
        let poly = falling_factorial_over_fact(&args[0], k, ctx)?;
        let expanded = expand_expr(&poly, ExpandOpts::default(), ctx)?;
        return Ok(Some(ztrans_inner(&expanded, n, z, ctx, depth + 1, false)?));
    }

    // pochhammer(n + beta, k) for fixed nonnegative integer k -> expand polynomial in n.
    if let Node::Fn(Func::Pochhammer, args) = f.node()
        && args.len() == 2
        && let Some(k) = small_nonneg_int(&args[1], MAX_POLY_DERIV_ORDER)
        && !free_of(&args[0], n)
        && extract_linear(&args[0], n, ctx)?.is_some()
    {
        let mut prod = Expr::int(1);
        for j in 0..k {
            prod = try_mul(&prod, &try_add(&args[0], &Expr::int(j as i64), lim)?, lim)?;
        }
        let expanded = expand_expr(&prod, ExpandOpts::default(), ctx)?;
        return Ok(Some(ztrans_inner(&expanded, n, z, ctx, depth + 1, false)?));
    }

    Ok(None)
}

/// `Z{1 / factorial(n + k)} = z^k * (exp(1/z) - sum_{j=0}^{k-1} z^(-j) / j!)`.
fn ztrans_inv_factorial(k: u64, ze: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let inv_z = try_div(&Expr::int(1), ze, lim)?;
    let exp_inv_z = elem::exp(&inv_z, lim)?;
    if k == 0 {
        return Ok(exp_inv_z);
    }
    let mut head = Vec::with_capacity(k as usize);
    for j in 0..k {
        ctx.check_cancel()?;
        let fj = Expr::num(Number::from_ibig(elem::factorial_int(j, ctx)?));
        let term = if j == 0 {
            Expr::int(1)
        } else {
            try_div(&try_pow(ze, &Expr::int(-(j as i64)), lim)?, &fj, lim)?
        };
        head.push(term);
    }
    let tail = try_sub(&exp_inv_z, &try_add_all(&head, lim)?, lim)?;
    let zk = try_pow(ze, &Expr::int(k as i64), lim)?;
    try_mul(&zk, &tail, lim)
}

/// `Z{1 / (n + k)} = z^k * (-log(1 - 1/z) - sum_{j=1}^{k-1} z^(-j) / j)` for `k >= 1`.
fn ztrans_inv_linear(k: u64, ze: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let inv_z = try_div(&Expr::int(1), ze, lim)?;
    let log_term = try_mul(
        &Expr::int(-1),
        &elem::log(&try_sub(&Expr::int(1), &inv_z, lim)?, lim)?,
        lim,
    )?;
    if k == 1 {
        return try_mul(ze, &log_term, lim);
    }
    let mut head = Vec::with_capacity((k - 1) as usize);
    for j in 1..k {
        ctx.check_cancel()?;
        let term = try_div(
            &try_pow(ze, &Expr::int(-(j as i64)), lim)?,
            &Expr::int(j as i64),
            lim,
        )?;
        head.push(term);
    }
    let tail = try_sub(&log_term, &try_add_all(&head, lim)?, lim)?;
    let zk = try_pow(ze, &Expr::int(k as i64), lim)?;
    try_mul(&zk, &tail, lim)
}

/// `x * (x - 1) * ... * (x - k + 1) / k!`.
fn falling_factorial_over_fact(x: &Expr, k: u64, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let mut num = Expr::int(1);
    for j in 0..k {
        num = try_mul(&num, &try_sub(x, &Expr::int(j as i64), lim)?, lim)?;
    }
    let fk = Expr::num(Number::from_ibig(elem::factorial_int(k, ctx)?));
    try_div(&num, &fk, lim)
}

/// Rule 7: Time shifts of unknown functions `f(n + k)` and `f(n - k)`.
fn ztrans_unknown_shift(f: &Expr, n: &str, z: &str, ctx: &Context) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let Node::Fn(Func::Named(fname), args) = f.node() else {
        return Ok(None);
    };
    if args.len() != 1 || matches!(&**fname, "ztrans" | "iztrans" | "in") {
        return Ok(None);
    }
    let Some((alpha, beta)) = extract_linear(&args[0], n, ctx)? else {
        return Ok(None);
    };
    if !alpha.is_one() {
        return Ok(None);
    }
    let Some(k) = small_int(&beta) else {
        return Ok(None);
    };
    if k == 0 || k.unsigned_abs() > MAX_SHIFT as u64 {
        return Ok(None);
    }
    let ne = Expr::sym(n);
    let ze = Expr::sym(z);
    let fn_call = Expr::func(Func::Named(fname.clone()), vec![ne.clone()]);
    let zf = uneval_ztrans(&fn_call, n, &ze);

    if k > 0 {
        // Forward shift: z^k * ztrans(f(n), n, z) - sum_{j=0}^{k-1} z^(k - j) * f(j).
        let mut terms = Vec::with_capacity(k as usize + 1);
        let zk = try_pow(&ze, &Expr::int(k), lim)?;
        terms.push(try_mul(&zk, &zf, lim)?);
        for j in 0..k {
            ctx.check_cancel()?;
            let fj = Expr::func(Func::Named(fname.clone()), vec![Expr::int(j)]);
            let zpow = try_pow(&ze, &Expr::int(k - j), lim)?;
            let neg_term = try_mul(&Expr::int(-1), &try_mul(&zpow, &fj, lim)?, lim)?;
            terms.push(neg_term);
        }
        return Ok(Some(try_add_all(&terms, lim)?));
    }

    // Backward shift (k = -m, m > 0): sum_{j=0}^{m-1} f(j - m) * z^(-j) + z^(-m) * ztrans(f(n), n, z).
    let m = -k;
    let mut terms = Vec::with_capacity(m as usize + 1);
    for j in 0..m {
        ctx.check_cancel()?;
        let fval = Expr::func(Func::Named(fname.clone()), vec![Expr::int(j - m)]);
        let t = if j == 0 {
            fval
        } else {
            try_mul(&fval, &try_pow(&ze, &Expr::int(-j), lim)?, lim)?
        };
        terms.push(t);
    }
    let znegm = try_pow(&ze, &Expr::int(-m), lim)?;
    terms.push(try_mul(&znegm, &zf, lim)?);
    Ok(Some(try_add_all(&terms, lim)?))
}

/// Fallback to `sums::sum_definite` for `sum_{n=0}^{Inf} f(n) * z^(-n)`.
fn ztrans_sums_fallback(f: &Expr, n: &str, z: &str, ctx: &Context) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    // Skip unknown function calls or piecewise/dirac/heaviside that sums cannot close cleanly.
    if has_unknown_fn_of(f, n) {
        return Ok(None);
    }
    let term = try_mul(
        f,
        &try_pow(
            &Expr::sym(z),
            &try_mul(&Expr::int(-1), &Expr::sym(n), lim)?,
            lim,
        )?,
        lim,
    )?;
    let Some(res) = sum_definite(&term, n, &Expr::int(0), &Expr::inf(), ctx)? else {
        return Ok(None);
    };
    if res.is_nan()
        || res.inf_sign().is_some()
        || has_named_call(&res, "symsum")
        || has_sym(&res, n)
    {
        return Ok(None);
    }
    Ok(Some(res))
}

fn has_unknown_fn_of(e: &Expr, var: &str) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if let Node::Fn(Func::Named(_), args) = t.node()
            && args.iter().any(|a| !free_of(a, var))
        {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

// ============================================================================
// Inverse Z-transform: `iztrans_expr`
// ============================================================================

/// Compute the inverse unilateral Z-transform with respect to `var` (`z`) -> `trans_var` (`n`).
pub fn iztrans_expr(f: &Expr, var: &str, trans_var: &str, ctx: &Context) -> R<Expr> {
    if var == trans_var {
        let tmp = fresh_sym("izt", &[f, &Expr::sym(var)]);
        let res = iztrans_inner(f, var, &tmp, ctx, 0, true)?;
        return subs1(&res, &Expr::sym(&tmp), &Expr::sym(trans_var), ctx);
    }
    iztrans_inner(f, var, trans_var, ctx, 0, true)
}

fn iztrans_inner(
    f: &Expr,
    z: &str,
    n: &str,
    ctx: &Context,
    depth: usize,
    allow_expand: bool,
) -> R<Expr> {
    check_depth(depth, &ctx.limits)?;
    ctx.check_cancel()?;
    let lim = &ctx.limits;
    let ne = Expr::sym(n);

    // Equations: transform both sides.
    if let Node::Rel(RelOp::Eq, lhs, rhs) = f.node() {
        let l = iztrans_inner(lhs, z, n, ctx, depth + 1, allow_expand)?;
        let r = iztrans_inner(rhs, z, n, ctx, depth + 1, allow_expand)?;
        return Ok(Expr::rel(RelOp::Eq, &l, &r));
    }

    if f.is_nan() {
        return Ok(Expr::nan());
    }
    if f.is_zero() {
        return Ok(Expr::int(0));
    }

    // Constant with respect to z: c -> c * kroneckerDelta(n, 0).
    if free_of(f, z) {
        let kd = eval_kronecker_delta(&ne, &Expr::int(0), ctx)?;
        return try_mul(f, &kd, lim);
    }

    // Inverse of unevaluated ztrans(g, n_var, z) -> g(n).
    if let Node::Fn(Func::Named(fname), args) = f.node()
        && &**fname == "ztrans"
        && args.len() == 3
        && symbol_name(&args[2]).as_deref() == Some(z)
    {
        return subs1(&args[0], &args[1], &ne, ctx);
    }

    // Check if the entire expression is a rational function in `z` first when it's not a sum
    // (or when it's a sum of rational functions whose combination yields clean poles/cancellations).
    if let Node::Add(terms) = f.node() {
        // If all terms are rational in z AND some term has a complex coefficient or splitting is
        // worse, still linear splitting is ideal EXCEPT we should try rational decomposition on
        // the whole sum if it contains pure rational terms so cancellations like z/(z-1) - 1/2 work cleanly.
        let mut out = Vec::with_capacity(terms.len());
        let mut all_ok = true;
        for t in terms {
            let it = iztrans_inner(t, z, n, ctx, depth + 1, allow_expand)?;
            if has_named_call(&it, "iztrans") {
                all_ok = false;
            }
            out.push(it);
        }
        if all_ok {
            return try_add_all(&out, lim);
        }
        // If term-by-term left an unevaluated part (e.g. z - z^2/(z + 1) = z/(z + 1)),
        // try combining as a single rational function before giving up!
        if let Some(rat_res) = iztrans_rational(f, z, n, ctx)? {
            return Ok(rat_res);
        }
        return try_add_all(&out, lim);
    }

    // 1. Negative integer powers: z^(-k) -> kroneckerDelta(n - k, 0).
    if let Node::Pow(b, exp) = f.node()
        && matches!(b.node(), Node::Sym(s) if &**s == z)
        && let Some(n_exp) = exp.as_number()
        && n_exp.is_real()
        && n_exp.is_integer()
        && n_exp.is_negative()
        && let Some(k_ibig) = n_exp.to_ibig()
    {
        let pos_k = Expr::num(Number::from_ibig(-k_ibig));
        let shift = try_sub(&ne, &pos_k, lim)?;
        return eval_kronecker_delta(&shift, &Expr::int(0), ctx);
    }

    // 2. Rational functions in z (via F(z)/z partial fraction decomposition).
    // Run BEFORE pulling out z-free scalar prefactors so e.g. 2*z/(z - 2)^2 yields 2^n*n directly.
    if let Some(res) = iztrans_rational(f, z, n, ctx)? {
        return Ok(res);
    }

    // Pull out z-independent multiplicative factors for non-rational rules.
    let (c, dep) = split_free_factors(f, z, lim)?;
    if !c.is_one() {
        let rest = if dep.is_empty() {
            Expr::int(1)
        } else {
            try_mul_all(&dep, lim)?
        };
        let irest = iztrans_inner(&rest, z, n, ctx, depth + 1, allow_expand)?;
        return try_mul(&c, &irest, lim);
    }

    // 3. Non-rational table (exp(a/z), log(1 - a/z), log(z/(z-a)), (z/(z-a))^p, delay z^(-k)*G(z)).
    if let Some(res) = iztrans_nonrational(f, z, n, ctx, depth)? {
        return Ok(res);
    }

    // 4. Expansion fallback (e.g. (1 + 1/z)*exp(1/z)).
    if allow_expand {
        let expanded = expand_expr(f, ExpandOpts::default(), ctx)?;
        if expanded != *f {
            let res = iztrans_inner(&expanded, z, n, ctx, depth + 1, false)?;
            if !has_named_call(&res, "iztrans") {
                return Ok(res);
            }
        }
    }

    Ok(uneval_iztrans(f, z, &ne))
}

// ============================================================================
// Rational `iztrans`: decompose `F(z) / z` using `partfrac` + `quorem`
// ============================================================================

fn iztrans_rational(f: &Expr, z: &str, n: &str, ctx: &Context) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let ze = Expr::sym(z);
    let ne = Expr::sym(n);

    let (num, den) = numden_expr(f, ctx)?;
    let (Some(nc), Some(dc)) = (coeffs_in(&num, z, ctx)?, coeffs_in(&den, z, ctx)?) else {
        return Ok(None);
    };

    // Pure polynomial in z: constant term -> c0*kroneckerDelta(n, 0), positive powers stay unevaluated.
    if dc.len() <= 1 {
        let d0 = dc.first().cloned().unwrap_or_else(|| Expr::int(1));
        let mut terms = Vec::new();
        for (k, ck) in nc.iter().enumerate() {
            if ck.is_zero() {
                continue;
            }
            let coeff = simplify_fraction(&try_div(ck, &d0, lim)?, false, ctx)?;
            if k == 0 {
                let kd = eval_kronecker_delta(&ne, &Expr::int(0), ctx)?;
                terms.push(try_mul(&coeff, &kd, lim)?);
            } else {
                let zk = try_pow(&ze, &Expr::int(k as i64), lim)?;
                terms.push(try_mul(&coeff, &uneval_iztrans(&zk, z, &ne), lim)?);
            }
        }
        if terms.is_empty() {
            return Ok(Some(Expr::int(0)));
        }
        return Ok(Some(try_add_all(&terms, lim)?));
    }

    let mut out_terms: Vec<Expr> = Vec::new();

    // If improper (deg(num) > deg(den)), peel off positive powers of z from the quotient,
    // keeping the constant part q_0 inside F_proper so deg(num_proper) <= deg(den).
    let f_proper = if nc.len() > dc.len() {
        let (q, r) = quorem_expr(&num, &den, Some(z), ctx)?;
        let Some(qc) = coeffs_in(&q, z, ctx)? else {
            return Ok(None);
        };
        for (k, ck) in qc.iter().enumerate().skip(1) {
            if ck.is_zero() {
                continue;
            }
            let zk = try_pow(&ze, &Expr::int(k as i64), lim)?;
            out_terms.push(try_mul(ck, &uneval_iztrans(&zk, z, &ne), lim)?);
        }
        let q0 = qc.first().cloned().unwrap_or_else(|| Expr::int(0));
        let num_prop = try_add(&try_mul(&q0, &den, lim)?, &r, lim)?;
        simplify_fraction(&try_div(&num_prop, &den, lim)?, false, ctx)?
    } else {
        simplify_fraction(f, false, ctx)?
    };

    if f_proper.is_zero() {
        return Ok(Some(if out_terms.is_empty() {
            Expr::int(0)
        } else {
            try_add_all(&out_terms, lim)?
        }));
    }

    // Form G(z) = F_proper(z) / z, which is strictly proper: deg(num(G)) < deg(den(G)).
    let g = simplify_fraction(&try_div(&f_proper, &ze, lim)?, false, ctx)?;
    let pf = partfrac_expr(&g, z, FactorMode::Rational, ctx)?;
    let pf_terms: Vec<Expr> = match pf.node() {
        Node::Add(v) => v.clone(),
        _ => vec![pf],
    };

    // Group linear poles (z - a)^m by `a` so repeated poles combine into clean `p(n) * a^n`,
    // and handle z = 0 poles, quadratic poles, and higher-degree factors.
    let mut linear_poles: BTreeMap<Expr, Vec<(usize, Expr)>> = BTreeMap::new();
    let mut zero_poles: BTreeMap<usize, Expr> = BTreeMap::new();

    for t in &pf_terms {
        ctx.check_cancel()?;
        if t.is_zero() {
            continue;
        }
        if free_of(t, z) {
            // Shouldn't happen for strictly proper G, but z * c is unevaluated.
            out_terms.push(try_mul(t, &uneval_iztrans(&ze, z, &ne), lim)?);
            continue;
        }
        let Some((p_coeffs, q_coeffs, mult)) = split_pf_term(t, z, ctx)? else {
            // Fallback: try full mode on this single term.
            if let Some(inv) = iztrans_pf_full_term(t, z, n, ctx)? {
                out_terms.push(inv);
                continue;
            }
            return Ok(None);
        };
        let q_deg = q_coeffs.len().saturating_sub(1);
        match q_deg {
            1 => {
                // Q(z) = z - a, a = -q_coeffs[0].
                let a =
                    simplify_fraction(&try_mul(&Expr::int(-1), &q_coeffs[0], lim)?, false, ctx)?;
                let c = p_coeffs.first().cloned().unwrap_or_else(|| Expr::int(0));
                if a.is_zero() {
                    let entry = zero_poles.entry(mult).or_insert_with(|| Expr::int(0));
                    *entry = try_add(entry, &c, lim)?;
                } else {
                    linear_poles.entry(a).or_default().push((mult, c));
                }
            }
            2 => {
                let b_coeff = p_coeffs.first().cloned().unwrap_or_else(|| Expr::int(0));
                let a_coeff = p_coeffs.get(1).cloned().unwrap_or_else(|| Expr::int(0));
                let q_const = &q_coeffs[0];
                let p_lin = &q_coeffs[1];
                let inv =
                    iztrans_quadratic_term(&a_coeff, &b_coeff, p_lin, q_const, mult, t, z, n, ctx)?;
                out_terms.push(inv);
            }
            _ => {
                // Degree >= 3 irreducible factor: split via FactorMode::Full (root objects).
                let Some(inv) = iztrans_pf_full_term(t, z, n, ctx)? else {
                    return Ok(None);
                };
                out_terms.push(inv);
            }
        }
    }

    // Emit pole-at-zero terms: c * z / z^m = c / z^(m - 1) -> c * kroneckerDelta(n - (m - 1), 0).
    for (m, c) in zero_poles {
        if c.is_zero() {
            continue;
        }
        let shift = if m <= 1 {
            ne.clone()
        } else {
            try_sub(&ne, &Expr::int((m - 1) as i64), lim)?
        };
        let kd = eval_kronecker_delta(&shift, &Expr::int(0), ctx)?;
        out_terms.push(try_mul(&c, &kd, lim)?);
    }

    // Emit grouped linear-pole terms: sum_m c_m * C(n, m - 1) * a^(n - m + 1).
    for (a, entries) in linear_poles {
        out_terms.push(invert_linear_pole_group(&a, &entries, &ne, ctx)?);
    }

    if out_terms.is_empty() {
        return Ok(Some(Expr::int(0)));
    }
    let sum = try_add_all(&out_terms, lim)?;
    Ok(Some(sum))
}

type PfTermParts = (Vec<Expr>, Vec<Expr>, usize);

/// Extract `(P_coeffs, Q_coeffs, m)` from a single partial-fraction term `P(z) / Q(z)^m`
/// with `Q(z)` normalized to monic (`Q_coeffs.last() == 1`).
///
/// Inspects multiplicative factors directly BEFORE calling `numden_expr` so factored powers
/// like `2 / (z - 1)^3` keep `(z - 1, 3)` instead of expanding to `z^3 - 3*z^2 + 3*z - 1`.
fn split_pf_term(t: &Expr, z: &str, ctx: &Context) -> R<Option<PfTermParts>> {
    let lim = &ctx.limits;
    let mut num_parts = Vec::new();
    let mut const_den = Expr::int(1);
    let mut found: Option<(Expr, usize)> = None;

    for fac in mul_factors(t) {
        if free_of(&fac, z) {
            num_parts.push(fac);
            continue;
        }
        if let Node::Pow(b, e) = fac.node()
            && let Some(k) = small_int(e)
            && k < 0
        {
            let Some(m) = usize::try_from(k.unsigned_abs())
                .ok()
                .filter(|&v| v <= MAX_SHIFT as usize)
            else {
                return Ok(None);
            };
            match &mut found {
                None => found = Some((b.clone(), m)),
                Some((prev_b, prev_m)) if *prev_b == *b => *prev_m = prev_m.saturating_add(m),
                _ => return Ok(None),
            }
            continue;
        }
        num_parts.push(fac);
    }

    let (base, m, tn) = if let Some((base, m)) = found {
        let num_expr = if num_parts.is_empty() {
            Expr::int(1)
        } else {
            try_mul_all(&num_parts, lim)?
        };
        let (nn, nd) = numden_expr(&num_expr, ctx)?;
        if !free_of(&nd, z) {
            return Ok(None);
        }
        const_den = nd;
        (base, m, nn)
    } else {
        // Fallback: factor denominator from numden_expr.
        let (tn, td) = numden_expr(t, ctx)?;
        let names = [z.to_string()];
        let fs = crate::factor::factor_expr(&td, Some(&names), ctx)?;
        let mut f_found: Option<(Expr, usize)> = None;
        for fac in fs {
            if free_of(&fac, z) {
                const_den = try_mul(&const_den, &fac, lim)?;
                continue;
            }
            let (b, m) = match fac.node() {
                Node::Pow(b, e) => match small_nonneg_int(e, 200) {
                    Some(k) if k >= 1 => (b.clone(), k as usize),
                    _ => return Ok(None),
                },
                _ => (fac, 1),
            };
            match &mut f_found {
                None => f_found = Some((b, m)),
                Some((prev_b, prev_m)) if *prev_b == b => *prev_m += m,
                _ => return Ok(None),
            }
        }
        let Some((base, m)) = f_found else {
            return Ok(None);
        };
        (base, m, tn)
    };

    let Some(mut pc) = coeffs_in(&tn, z, ctx)? else {
        return Ok(None);
    };
    let Some(mut qc) = coeffs_in(&base, z, ctx)? else {
        return Ok(None);
    };
    if qc.len() < 2 {
        return Ok(None);
    }
    // Normalize Q to monic: Q = lc * Q_monic, so const_den *= lc^m.
    let lc = qc.last().cloned().unwrap_or_else(|| Expr::int(1));
    if !lc.is_one() {
        for c in &mut qc {
            *c = simplify_fraction(&try_div(c, &lc, lim)?, false, ctx)?;
        }
        let lcm = try_pow(&lc, &Expr::int(m as i64), lim)?;
        const_den = try_mul(&const_den, &lcm, lim)?;
    }
    if !const_den.is_one() {
        for c in &mut pc {
            *c = simplify_fraction(&try_div(c, &const_den, lim)?, false, ctx)?;
        }
    }
    Ok(Some((pc, qc, m)))
}

/// Invert `sum_{(m, c)} c * z / (z - a)^m` for a single nonzero pole `a`.
fn invert_linear_pole_group(
    a: &Expr,
    entries: &[(usize, Expr)],
    ne: &Expr,
    ctx: &Context,
) -> R<Expr> {
    let lim = &ctx.limits;
    // Fast path for a single simple pole `c * z / (z - a)` -> `c * a^n`.
    if entries.len() == 1 && entries[0].0 == 1 {
        let an = try_pow(a, ne, lim)?;
        return try_mul(&entries[0].1, &an, lim);
    }
    // Compute p(n) = sum (c_m / a^(m - 1)) * C(n, m - 1), then multiply by a^n.
    let mut poly_terms = Vec::with_capacity(entries.len());
    for (m, c) in entries {
        ctx.check_cancel()?;
        if c.is_zero() {
            continue;
        }
        let k = (*m - 1) as u64;
        let bin = falling_factorial_over_fact(ne, k, ctx)?;
        let scale = if k == 0 {
            c.clone()
        } else {
            let ak = try_pow(a, &Expr::int(k as i64), lim)?;
            simplify_fraction(&try_div(c, &ak, lim)?, false, ctx)?
        };
        poly_terms.push(try_mul(&scale, &bin, lim)?);
    }
    if poly_terms.is_empty() {
        return Ok(Expr::int(0));
    }
    let poly_raw = try_add_all(&poly_terms, lim)?;
    let poly = expand_expr(&poly_raw, ExpandOpts::default(), ctx)?;
    let poly = simplify_fraction(&poly, false, ctx)?;
    let an = try_pow(a, ne, lim)?;
    // If `poly` is a fraction `num / a^k` (or `num / (c * a^k)`), merge `a^(-k) * a^n -> a^(n - k)` cleanly.
    let (pn, pd) = numden_expr(&poly, ctx)?;
    if !a.is_one() && pd == *a {
        let anm1 = try_pow(a, &try_sub(ne, &Expr::int(1), lim)?, lim)?;
        return try_mul(&pn, &anm1, lim);
    }
    if let Node::Pow(b, e) = pd.node()
        && b == a
        && let Some(k) = small_nonneg_int(e, 200)
        && k >= 1
    {
        let anmk = try_pow(a, &try_sub(ne, &Expr::int(k as i64), lim)?, lim)?;
        return try_mul(&pn, &anmk, lim);
    }
    try_mul(&poly, &an, lim)
}

/// Invert `z * (A*z + B) / (z^2 + p*z + q)^m`.
#[allow(clippy::too_many_arguments)]
fn iztrans_quadratic_term(
    a_coeff: &Expr,
    b_coeff: &Expr,
    p: &Expr,
    q: &Expr,
    mult: usize,
    raw_term: &Expr,
    z: &str,
    n: &str,
    ctx: &Context,
) -> R<Expr> {
    let lim = &ctx.limits;
    let ne = Expr::sym(n);

    // Try exact polar/trig match: z^2 - 2*r*cos(theta)*z + r^2 (including p == 0 -> theta = pi/2).
    if let Some((r, theta, is_hyp)) = match_quadratic_polar(p, q, ctx)? {
        if mult == 1 {
            return invert_quadratic_polar_m1(a_coeff, b_coeff, &r, &theta, is_hyp, &ne, ctx);
        }
        if mult == 2 && !is_hyp {
            return invert_quadratic_trig_m2(a_coeff, b_coeff, &r, &theta, &ne, ctx);
        }
    }

    if mult == 1 {
        // Check discriminant Delta = p^2 - 4*q.
        let delta = simplify_light(
            &try_sub(
                &try_pow(p, &Expr::int(2), lim)?,
                &try_mul(&Expr::int(4), q, lim)?,
                lim,
            )?,
            ctx,
        )?;
        let neg_delta = delta
            .as_number()
            .is_some_and(|x| x.is_real() && x.is_negative())
            || logic::decide(&Expr::rel(RelOp::Lt, &delta, &Expr::int(0)), ctx)? == Some(true);
        let pos_q = q
            .as_number()
            .is_some_and(|x| x.is_real() && x.sign() == Some(1))
            || logic::decide(&Expr::rel(RelOp::Gt, q, &Expr::int(0)), ctx)? == Some(true);

        if neg_delta && pos_q {
            let r = elem::sqrt_ctx(q, ctx)?;
            let two_r = try_mul(&Expr::int(2), &r, lim)?;
            let cos_th = simplify_light(
                &try_div(&try_mul(&Expr::int(-1), p, lim)?, &two_r, lim)?,
                ctx,
            )?;
            let sin_th = simplify_light(
                &try_div(
                    &elem::sqrt_ctx(&try_mul(&Expr::int(-1), &delta, lim)?, ctx)?,
                    &two_r,
                    lim,
                )?,
                ctx,
            )?;
            let theta = elem::inv_trig(Func::Acos, &cos_th, lim)?;
            let r_cos = try_mul(&r, &cos_th, lim)?;
            let r_sin = try_mul(&r, &sin_th, lim)?;
            let c2 = simplify_light(
                &try_div(
                    &try_add(b_coeff, &try_mul(a_coeff, &r_cos, lim)?, lim)?,
                    &r_sin,
                    lim,
                )?,
                ctx,
            )?;
            let rn = try_pow(&r, &ne, lim)?;
            let th_n = try_mul(&theta, &ne, lim)?;
            let cos_part = try_mul(a_coeff, &elem::trig(Func::Cos, &th_n, lim)?, lim)?;
            let sin_part = try_mul(&c2, &elem::trig(Func::Sin, &th_n, lim)?, lim)?;
            return try_mul(&rn, &try_add(&cos_part, &sin_part, lim)?, lim);
        }

        // Real distinct roots or general symbolic quadratic: split over roots r1, r2.
        let roots = rootof::quadratic_roots(&Expr::int(1), p, q, ctx)?;
        if roots.len() == 2 {
            let (r1, r2) = (&roots[0], &roots[1]);
            if r1 == r2 {
                // Double root: (A*z + B) / (z - r1)^2 = A/(z - r1) + (A*r1 + B)/(z - r1)^2.
                let b_rem = try_add(&try_mul(a_coeff, r1, lim)?, b_coeff, lim)?;
                return invert_linear_pole_group(r1, &[(1, a_coeff.clone()), (2, b_rem)], &ne, ctx);
            }
            let diff = simplify_light(&try_sub(r1, r2, lim)?, ctx)?;
            let c1 = simplify_light(
                &try_div(
                    &try_add(&try_mul(a_coeff, r1, lim)?, b_coeff, lim)?,
                    &diff,
                    lim,
                )?,
                ctx,
            )?;
            let c2 = simplify_light(
                &try_div(
                    &try_add(&try_mul(a_coeff, r2, lim)?, b_coeff, lim)?,
                    &try_mul(&Expr::int(-1), &diff, lim)?,
                    lim,
                )?,
                ctx,
            )?;
            let t1 = try_mul(&c1, &try_pow(r1, &ne, lim)?, lim)?;
            let t2 = try_mul(&c2, &try_pow(r2, &ne, lim)?, lim)?;
            return try_add(&t1, &t2, lim);
        }
    }

    // Fallback for repeated quadratic (m >= 2): FactorMode::Full splits into linear powers.
    if let Some(inv) = iztrans_pf_full_term(raw_term, z, n, ctx)? {
        return Ok(inv);
    }
    Ok(uneval_iztrans(
        &try_mul(&Expr::sym(z), raw_term, lim)?,
        z,
        &ne,
    ))
}

/// Detect exact `z^2 - 2*r*cos(theta)*z + r^2` or `z^2 - 2*r*cosh(theta)*z + r^2`
/// (and `z^2 + r^2` with `p == 0`, giving `theta = pi/2`).
fn match_quadratic_polar(p: &Expr, q: &Expr, ctx: &Context) -> R<Option<(Expr, Expr, bool)>> {
    let lim = &ctx.limits;
    // Case p == 0: z^2 + q.
    if p.is_zero() {
        // Syntactic square a^2 (valid for ALL complex a != 0 because a^n*cos(pi*n/2) and a^(n-1)*sin(pi*n/2) are even in a!).
        if let Some(r) = syntactic_square_root(q, lim)? {
            let half_pi = try_div(&Expr::pi(), &Expr::int(2), lim)?;
            return Ok(Some((r, half_pi, false)));
        }
        // Positive real constant q (e.g. z^2 + 1, z^2 + 2, z^2 + 4).
        if q.as_number()
            .is_some_and(|x| x.is_real() && x.sign() == Some(1))
        {
            let r = elem::sqrt_ctx(q, ctx)?;
            let half_pi = try_div(&Expr::pi(), &Expr::int(2), lim)?;
            return Ok(Some((r, half_pi, false)));
        }
        return Ok(None);
    }

    // Case p = -2 * r * cos(theta) or -2 * r * cosh(theta), with q == r^2.
    let factors = mul_factors(p);
    for (idx, fac) in factors.iter().enumerate() {
        let (is_hyp, theta) = match fac.node() {
            Node::Fn(Func::Cos, a) if a.len() == 1 => (false, a[0].clone()),
            Node::Fn(Func::Cosh, a) if a.len() == 1 => (true, a[0].clone()),
            _ => continue,
        };
        let mut other = Vec::with_capacity(factors.len() - 1);
        for (i, x) in factors.iter().enumerate() {
            if i != idx {
                other.push(x.clone());
            }
        }
        let k = if other.is_empty() {
            Expr::int(1)
        } else {
            try_mul_all(&other, lim)?
        };
        let r_cand = simplify_fraction(&try_div(&k, &Expr::int(-2), lim)?, false, ctx)?;
        let r2 = expand_expr(
            &try_pow(&r_cand, &Expr::int(2), lim)?,
            ExpandOpts::default(),
            ctx,
        )?;
        let diff = simplify_light(&try_sub(&r2, q, lim)?, ctx)?;
        if diff.is_zero() {
            return Ok(Some((r_cand, theta, is_hyp)));
        }
    }
    Ok(None)
}

/// If `e` is syntactically `a^2` (or `c * a^2` with `c` a positive rational), return `sqrt(c) * a`.
fn syntactic_square_root(e: &Expr, lim: &Limits) -> R<Option<Expr>> {
    if let Node::Pow(b, exp) = e.node()
        && small_int(exp) == Some(2)
    {
        return Ok(Some(b.clone()));
    }
    if let Node::Mul(fs) = e.node() {
        let mut out = Vec::with_capacity(fs.len());
        let mut any_sym_sq = false;
        for f in fs {
            if let Node::Pow(b, exp) = f.node()
                && let Some(k) = small_int(exp)
                && k > 0
                && k % 2 == 0
            {
                any_sym_sq = true;
                out.push(try_pow(b, &Expr::int(k / 2), lim)?);
            } else if let Some(n) = f.as_number()
                && n.is_real()
                && n.sign() == Some(1)
            {
                out.push(try_pow(f, &Expr::rational(1, 2), lim)?);
            } else {
                return Ok(None);
            }
        }
        if any_sym_sq {
            return Ok(Some(try_mul_all(&out, lim)?));
        }
    }
    Ok(None)
}

/// Invert `z * (A*z + B) / (z^2 - 2*r*cos(theta)*z + r^2)` (or hyperbolic variant).
fn invert_quadratic_polar_m1(
    a_coeff: &Expr,
    b_coeff: &Expr,
    r: &Expr,
    theta: &Expr,
    is_hyp: bool,
    ne: &Expr,
    ctx: &Context,
) -> R<Expr> {
    let lim = &ctx.limits;
    let (cos_f, sin_f) = if is_hyp {
        (Func::Cosh, Func::Sinh)
    } else {
        (Func::Cos, Func::Sin)
    };
    let cos_th = if is_hyp {
        elem::hyp(Func::Cosh, theta, lim)?
    } else {
        elem::trig(Func::Cos, theta, lim)?
    };
    let sin_th = if is_hyp {
        elem::hyp(Func::Sinh, theta, lim)?
    } else {
        elem::trig(Func::Sin, theta, lim)?
    };
    let th_n = try_mul(theta, ne, lim)?;
    let cos_th_n = if is_hyp {
        elem::hyp(cos_f, &th_n, lim)?
    } else {
        elem::trig(cos_f, &th_n, lim)?
    };
    let sin_th_n = if is_hyp {
        elem::hyp(sin_f, &th_n, lim)?
    } else {
        elem::trig(sin_f, &th_n, lim)?
    };

    // Special clean case cos_th == 0 (i.e. theta = pi/2, z^2 + r^2):
    // A * r^n * cos(pi*n/2) + B * r^(n - 1) * sin(pi*n/2).
    if cos_th.is_zero() && sin_th.is_one() {
        let mut parts = Vec::new();
        if !a_coeff.is_zero() {
            let rn = try_pow(r, ne, lim)?;
            parts.push(try_mul(a_coeff, &try_mul(&rn, &cos_th_n, lim)?, lim)?);
        }
        if !b_coeff.is_zero() {
            let rnm1 = try_pow(r, &try_sub(ne, &Expr::int(1), lim)?, lim)?;
            parts.push(try_mul(b_coeff, &try_mul(&rnm1, &sin_th_n, lim)?, lim)?);
        }
        return if parts.is_empty() {
            Ok(Expr::int(0))
        } else {
            try_add_all(&parts, lim)
        };
    }

    let r_cos = try_mul(r, &cos_th, lim)?;
    let r_sin = try_mul(r, &sin_th, lim)?;
    let num_c2 = simplify_light(
        &try_add(b_coeff, &try_mul(a_coeff, &r_cos, lim)?, lim)?,
        ctx,
    )?;
    let c2 = if num_c2.is_zero() {
        Expr::int(0)
    } else {
        simplify_light(&try_div(&num_c2, &r_sin, lim)?, ctx)?
    };

    let rn = try_pow(r, ne, lim)?;
    let mut parts = Vec::new();
    if !a_coeff.is_zero() {
        parts.push(try_mul(a_coeff, &cos_th_n, lim)?);
    }
    if !c2.is_zero() {
        parts.push(try_mul(&c2, &sin_th_n, lim)?);
    }
    if parts.is_empty() {
        return Ok(Expr::int(0));
    }
    let combo = try_add_all(&parts, lim)?;
    try_mul(&rn, &combo, lim)
}

/// Invert `z * (A*z + B) / (z^2 - 2*r*cos(theta)*z + r^2)^2` in pure real trig form:
/// `r^n * (c1*n*cos(theta*n) + (s0 + s1*n)*sin(theta*n))` where
/// `c1 = -(A*r + B*cos(th)) / (2*r^3*sin(th)^2)`,
/// `s0 = (A*r*cos(th) + B) / (2*r^3*sin(th)^3)`,
/// `s1 = -B / (2*r^3*sin(th))`.
fn invert_quadratic_trig_m2(
    a_coeff: &Expr,
    b_coeff: &Expr,
    r: &Expr,
    theta: &Expr,
    ne: &Expr,
    ctx: &Context,
) -> R<Expr> {
    let lim = &ctx.limits;
    let cos_th = elem::trig(Func::Cos, theta, lim)?;
    let sin_th = elem::trig(Func::Sin, theta, lim)?;
    let two_r3 = try_mul(&Expr::int(2), &try_pow(r, &Expr::int(3), lim)?, lim)?;
    let sin2 = try_pow(&sin_th, &Expr::int(2), lim)?;
    let sin3 = try_pow(&sin_th, &Expr::int(3), lim)?;

    let ar = try_mul(a_coeff, r, lim)?;
    let c1 = simplify_light(
        &try_div(
            &try_mul(
                &Expr::int(-1),
                &try_add(&ar, &try_mul(b_coeff, &cos_th, lim)?, lim)?,
                lim,
            )?,
            &try_mul(&two_r3, &sin2, lim)?,
            lim,
        )?,
        ctx,
    )?;
    let s0 = simplify_light(
        &try_div(
            &try_add(&try_mul(&ar, &cos_th, lim)?, b_coeff, lim)?,
            &try_mul(&two_r3, &sin3, lim)?,
            lim,
        )?,
        ctx,
    )?;
    let s1 = simplify_light(
        &try_div(
            &try_mul(&Expr::int(-1), b_coeff, lim)?,
            &try_mul(&two_r3, &sin_th, lim)?,
            lim,
        )?,
        ctx,
    )?;

    let th_n = try_mul(theta, ne, lim)?;
    let cos_th_n = elem::trig(Func::Cos, &th_n, lim)?;
    let sin_th_n = elem::trig(Func::Sin, &th_n, lim)?;
    let rn = try_pow(r, ne, lim)?;

    let mut parts = Vec::new();
    if !c1.is_zero() {
        parts.push(try_mul(&try_mul(&c1, ne, lim)?, &cos_th_n, lim)?);
    }
    let s_poly = try_add(&s0, &try_mul(&s1, ne, lim)?, lim)?;
    if !s_poly.is_zero() {
        parts.push(try_mul(&s_poly, &sin_th_n, lim)?);
    }
    if parts.is_empty() {
        return Ok(Expr::int(0));
    }
    try_mul(&rn, &try_add_all(&parts, lim)?, lim)
}

/// Invert a single irreducible partial-fraction term `t` (representing `z * t`) via `FactorMode::Full`.
fn iztrans_pf_full_term(t: &Expr, z: &str, n: &str, ctx: &Context) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let ne = Expr::sym(n);
    let full = partfrac_expr(t, z, FactorMode::Full, ctx)?;
    let full_terms: Vec<Expr> = match full.node() {
        Node::Add(v) => v.clone(),
        _ => vec![full],
    };
    let mut linear_poles: BTreeMap<Expr, Vec<(usize, Expr)>> = BTreeMap::new();
    let mut zero_poles: BTreeMap<usize, Expr> = BTreeMap::new();
    for ft in &full_terms {
        ctx.check_cancel()?;
        if ft.is_zero() {
            continue;
        }
        let Some((pc, qc, mult)) = split_pf_term(ft, z, ctx)? else {
            return Ok(None);
        };
        if qc.len() != 2 {
            return Ok(None);
        }
        let a = simplify_fraction(&try_mul(&Expr::int(-1), &qc[0], lim)?, false, ctx)?;
        let c = pc.first().cloned().unwrap_or_else(|| Expr::int(0));
        if a.is_zero() {
            let entry = zero_poles.entry(mult).or_insert_with(|| Expr::int(0));
            *entry = try_add(entry, &c, lim)?;
        } else {
            linear_poles.entry(a).or_default().push((mult, c));
        }
    }
    let mut out = Vec::new();
    for (m, c) in zero_poles {
        if c.is_zero() {
            continue;
        }
        let shift = if m <= 1 {
            ne.clone()
        } else {
            try_sub(&ne, &Expr::int((m - 1) as i64), lim)?
        };
        let kd = eval_kronecker_delta(&shift, &Expr::int(0), ctx)?;
        out.push(try_mul(&c, &kd, lim)?);
    }
    for (a, entries) in linear_poles {
        out.push(invert_linear_pole_group(&a, &entries, &ne, ctx)?);
    }
    if out.is_empty() {
        return Ok(Some(Expr::int(0)));
    }
    Ok(Some(try_add_all(&out, lim)?))
}

// ============================================================================
// Non-rational `iztrans` table
// ============================================================================

fn iztrans_nonrational(f: &Expr, z: &str, n: &str, ctx: &Context, depth: usize) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let ne = Expr::sym(n);

    // 1. exp(a / z + b) -> exp(b) * a^n / factorial(n).
    if let Node::Fn(Func::Exp, args) = f.node()
        && args.len() == 1
        && let Some((a, b)) = extract_inv_z_linear(&args[0], z, ctx)?
    {
        let an = try_pow(&a, &ne, lim)?;
        let fn_fact = Expr::func(Func::Factorial, vec![ne.clone()]);
        let core = try_div(&an, &fn_fact, lim)?;
        if b.is_zero() {
            return Ok(Some(core));
        }
        let eb = elem::exp(&b, lim)?;
        return Ok(Some(try_mul(&eb, &core, lim)?));
    }

    // 2. Logarithms: log(1 - a/z), log(z/(z - a)), log((z - a)/(z - b)), and z * log(...).
    if let Some(res) = iztrans_log(f, z, n, ctx)? {
        return Ok(Some(res));
    }

    // 3. Binomial power (z / (z - a))^p or (1 - a/z)^q -> pochhammer(p, n) * a^n / factorial(n).
    if let Node::Pow(base, exp) = f.node()
        && free_of(exp, z)
    {
        // (1 - a/z)^q: p = -q
        if let Some((coeff_inv_z, const_part)) = extract_inv_z_linear(base, z, ctx)?
            && !const_part.is_zero()
        {
            // base = const_part * (1 - a/z) where a = -coeff_inv_z / const_part.
            let a = simplify_fraction(
                &try_div(
                    &try_mul(&Expr::int(-1), &coeff_inv_z, lim)?,
                    &const_part,
                    lim,
                )?,
                false,
                ctx,
            )?;
            let p = try_mul(&Expr::int(-1), exp, lim)?;
            let poch = Expr::func(Func::Pochhammer, vec![p, ne.clone()]);
            let an = try_pow(&a, &ne, lim)?;
            let fn_fact = Expr::func(Func::Factorial, vec![ne.clone()]);
            let core = try_div(&try_mul(&poch, &an, lim)?, &fn_fact, lim)?;
            let scale = try_pow(&const_part, exp, lim)?;
            return Ok(Some(try_mul(&scale, &core, lim)?));
        }
        // (z / (z - a))^p -> pochhammer(p, n) * a^n / factorial(n)
        if let Some((c_scale, a)) = match_z_over_z_minus_a(base, z, ctx)? {
            let poch = Expr::func(Func::Pochhammer, vec![exp.clone(), ne.clone()]);
            let an = try_pow(&a, &ne, lim)?;
            let fn_fact = Expr::func(Func::Factorial, vec![ne.clone()]);
            let core = try_div(&try_mul(&poch, &an, lim)?, &fn_fact, lim)?;
            let scale = try_pow(&c_scale, exp, lim)?;
            return Ok(Some(try_mul(&scale, &core, lim)?));
        }
    }

    // 4. Delay property: z^(-k) * G(z) (`k >= 1` integer) for non-rational G(z).
    let factors = mul_factors(f);
    let mut delay_k: u64 = 0;
    let mut rest = Vec::with_capacity(factors.len());
    for fac in &factors {
        if let Node::Pow(b, e) = fac.node()
            && matches!(b.node(), Node::Sym(s) if &**s == z)
            && let Some(p) = small_int(e)
            && p < 0
        {
            delay_k = delay_k.saturating_add(p.unsigned_abs());
        } else {
            rest.push(fac.clone());
        }
    }
    if (1..=MAX_SHIFT as u64).contains(&delay_k) && !rest.is_empty() {
        let g = try_mul_all(&rest, lim)?;
        let g_n = iztrans_inner(&g, z, n, ctx, depth + 1, true)?;
        if !has_named_call(&g_n, "iztrans") {
            let dk = delay_k as i64;
            let shifted = subs1(&g_n, &ne, &try_sub(&ne, &Expr::int(dk), lim)?, ctx)?;
            let cond = Expr::rel(RelOp::Le, &Expr::int(dk), &ne);
            return Ok(Some(eval_piecewise(&[cond, shifted, Expr::int(0)], ctx)?));
        }
    }

    Ok(None)
}

/// Extract `(a, b)` when `e == a / z + b` with `a, b` free of `z` and `a != 0`.
fn extract_inv_z_linear(e: &Expr, z: &str, ctx: &Context) -> R<Option<(Expr, Expr)>> {
    let lim = &ctx.limits;
    let (num, den) = numden_expr(e, ctx)?;
    let (Some(nc), Some(dc)) = (coeffs_in(&num, z, ctx)?, coeffs_in(&den, z, ctx)?) else {
        return Ok(None);
    };
    // den must be d1 * z (dc.len() == 2 && dc[0] == 0), num must be n0 + n1 * z (nc.len() <= 2).
    if dc.len() != 2 || !dc[0].is_zero() || nc.len() > 2 || nc.is_empty() || nc[0].is_zero() {
        return Ok(None);
    }
    let d1 = &dc[1];
    let a = simplify_fraction(&try_div(&nc[0], d1, lim)?, false, ctx)?;
    let b = if nc.len() == 2 {
        simplify_fraction(&try_div(&nc[1], d1, lim)?, false, ctx)?
    } else {
        Expr::int(0)
    };
    Ok(Some((a, b)))
}

/// Match `c * z / (z - a)` -> `Some((c, a))`.
fn match_z_over_z_minus_a(e: &Expr, z: &str, ctx: &Context) -> R<Option<(Expr, Expr)>> {
    let lim = &ctx.limits;
    let (num, den) = numden_expr(e, ctx)?;
    let (Some(nc), Some(dc)) = (coeffs_in(&num, z, ctx)?, coeffs_in(&den, z, ctx)?) else {
        return Ok(None);
    };
    if nc.len() != 2 || !nc[0].is_zero() || dc.len() != 2 || dc[0].is_zero() {
        return Ok(None);
    }
    let c = simplify_fraction(&try_div(&nc[1], &dc[1], lim)?, false, ctx)?;
    let a = simplify_fraction(
        &try_div(&try_mul(&Expr::int(-1), &dc[0], lim)?, &dc[1], lim)?,
        false,
        ctx,
    )?;
    Ok(Some((c, a)))
}

/// Match `log(arg)` or `z * log(arg)` for rational linear arguments in `z`.
fn iztrans_log(f: &Expr, z: &str, n: &str, ctx: &Context) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let ne = Expr::sym(n);

    // Check if `f` is `log(arg)` or `z * log(arg)`.
    let (has_z_mul, log_arg) = match f.node() {
        Node::Fn(Func::Log, a) if a.len() == 1 => (false, a[0].clone()),
        Node::Mul(fs) if fs.len() == 2 => {
            if matches!(fs[0].node(), Node::Sym(s) if &**s == z)
                && let Node::Fn(Func::Log, a) = fs[1].node()
                && a.len() == 1
            {
                (true, a[0].clone())
            } else if matches!(fs[1].node(), Node::Sym(s) if &**s == z)
                && let Node::Fn(Func::Log, a) = fs[0].node()
                && a.len() == 1
            {
                (true, a[0].clone())
            } else {
                return Ok(None);
            }
        }
        _ => return Ok(None),
    };

    // Analyze `log_arg` as a ratio of degree-1 polynomials in z: (c1*z + c0) / (d1*z + d0).
    let (num, den) = numden_expr(&log_arg, ctx)?;
    let (Some(nc), Some(dc)) = (coeffs_in(&num, z, ctx)?, coeffs_in(&den, z, ctx)?) else {
        return Ok(None);
    };
    if nc.len() != 2 || dc.len() != 2 {
        return Ok(None);
    }
    // log((c1*z + c0)/(d1*z + d0)) = log(c1/d1) + log(1 - a/z) - log(1 - b/z)
    // where a = -c0/c1, b = -d0/d1.
    let scale = simplify_fraction(&try_div(&nc[1], &dc[1], lim)?, false, ctx)?;
    let a = simplify_fraction(
        &try_div(&try_mul(&Expr::int(-1), &nc[0], lim)?, &nc[1], lim)?,
        false,
        ctx,
    )?;
    let b = simplify_fraction(
        &try_div(&try_mul(&Expr::int(-1), &dc[0], lim)?, &dc[1], lim)?,
        false,
        ctx,
    )?;

    if has_z_mul {
        // z * log(...) only has a causal unilateral inverse when log(scale) == 0 (i.e. scale == 1)!
        if !scale.is_one() {
            return Ok(None);
        }
        // z * (log(1 - a/z) - log(1 - b/z)) = sum_{n=0}^inf (b^(n+1) - a^(n+1)) / (n + 1) * z^(-n).
        let np1 = try_add(&ne, &Expr::int(1), lim)?;
        let term_b = if b.is_zero() {
            Expr::int(0)
        } else {
            try_pow(&b, &np1, lim)?
        };
        let term_a = if a.is_zero() {
            Expr::int(0)
        } else {
            try_pow(&a, &np1, lim)?
        };
        let diff = try_sub(&term_b, &term_a, lim)?;
        return Ok(Some(try_div(&diff, &np1, lim)?));
    }

    // Plain log(scale) + log(1 - a/z) - log(1 - b/z):
    // n = 0: log(scale) (0 if scale == 1); n >= 1: (b^n - a^n) / n.
    let term_b = if b.is_zero() {
        Expr::int(0)
    } else {
        try_pow(&b, &ne, lim)?
    };
    let term_a = if a.is_zero() {
        Expr::int(0)
    } else {
        try_pow(&a, &ne, lim)?
    };
    let body = try_div(&try_sub(&term_b, &term_a, lim)?, &ne, lim)?;
    let at_zero = if scale.is_one() {
        Expr::int(0)
    } else {
        elem::log(&scale, lim)?
    };
    let cond = Expr::rel(RelOp::Le, &Expr::int(1), &ne);
    let pw = eval_piecewise(&[cond, body, at_zero], ctx)?;
    Ok(Some(pw))
}
