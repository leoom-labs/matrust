//! Stage 4 t3: `laplace` and `ilaplace` (unilateral Laplace transform and inverse).
//!
//! Behaviour and call signatures follow the public MathWorks doc pages for `laplace` and
//! `ilaplace`; expected values are verified against SymPy 1.14 / mpmath 1.3 via
//! `tool/ref-python.sh`.
//!
//! Conventions:
//! - Forward Laplace transform: F(s) = int_{0^-}^{Inf} f(t)*exp(-s*t) dt.
//! - Inverse Laplace transform: omits the global `heaviside(t)` factor (valid for t >= 0),
//!   preserving shifted `heaviside(t - a)` for a > 0 and `dirac(t)` / `dirac(k, t)` impulses.
//! - All recursive walks are depth-capped and check `ctx.check_cancel()`.
//! - Unevaluated calls use `Func::Named("laplace")` / `Func::Named("ilaplace")`.

use std::sync::Arc;

use dashu_int::IBig;

use crate::SymError;
use crate::array::SymArray;
use crate::assume;
use crate::diff::{derivative, derivative_n};
use crate::elem;
use crate::eval::Context;
use crate::expr::{
    Expr, Func, LogicOp, Node, RelOp, split_coeff, try_add, try_add_all, try_div, try_mul,
    try_mul_all, try_pow, try_sub,
};
use crate::funcs::{Arg, Out, to_sym};
use crate::integrate;
use crate::logic;
use crate::num::Number;
use crate::piecewise;
use crate::poly::{ExpandOpts, expand_expr, numden_expr, simplify_fraction};
use crate::ratfun::{self, FactorMode, coeffs_in, has_sym, kx_expr, quorem_expr, symbol_name};
use crate::rootof;
use crate::simplify::{SimplifyOpts, apply_fn, simplify_expr};
use crate::specfn;
use crate::subs;
use crate::symfun::SymFun;

type R<T> = Result<T, SymError>;
type O = Result<Option<Expr>, SymError>;

/// Max recursion depth for transform rule application.
const MAX_TRANSFORM_DEPTH: usize = 40;
/// Max integer exponent `n` for t^n * g(t) differentiation rule.
const MAX_TMUL_ORDER: u64 = 16;
/// Max polynomial expansion size before giving up on expansion.
const MAX_EXPAND_NODES: usize = 2000;
/// Max multiplicity for repeated quadratic poles in `ilaplace`.
const MAX_QUAD_MULT: usize = 16;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn int(v: i64) -> Expr {
    Expr::int(v)
}

fn rat(p: i64, q: i64) -> Expr {
    Expr::rational(p, q)
}

fn free_of(e: &Expr, x: &str) -> bool {
    !has_sym(e, x)
}

/// Unevaluated `laplace(f, t, s)`.
fn uneval_laplace(f: &Expr, t: &str, s: &Expr) -> Expr {
    Expr::func(
        Func::Named(Arc::from("laplace")),
        vec![f.clone(), Expr::sym(t), s.clone()],
    )
}

/// Unevaluated `ilaplace(F, s, t)`.
fn uneval_ilaplace(f: &Expr, s: &str, t: &Expr) -> Expr {
    Expr::func(
        Func::Named(Arc::from("ilaplace")),
        vec![f.clone(), Expr::sym(s), t.clone()],
    )
}

/// True if `e` contains an unevaluated `name(...)` call.
fn contains_named(e: &Expr, name: &str) -> bool {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if let Node::Fn(Func::Named(n), _) = cur.node()
            && &**n == name
        {
            return true;
        }
        stack.extend(cur.node().children());
    }
    false
}

/// True if `e` contains `Inf`, `-Inf`, or `NaN`.
fn has_non_finite(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if cur.is_nan() || cur.inf_sign().is_some() {
            return true;
        }
        stack.extend(cur.node().children());
    }
    false
}

/// True if `e` contains any unknown user function (`Func::Named` other than known helpers).
fn has_unknown_named(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if let Node::Fn(Func::Named(n), _) = cur.node()
            && !matches!(&**n, "nthroot" | "atan2" | "angle" | "sinc" | "in" | "root")
        {
            return true;
        }
        stack.extend(cur.node().children());
    }
    false
}

/// Generate a fresh symbol name not appearing in any of `avoid` and not equal to `avoid_names`.
fn fresh_sym(base: &str, avoid: &[&Expr], avoid_names: &[&str]) -> String {
    let mut name = format!("_{base}_tr");
    let mut k = 0usize;
    while avoid_names.contains(&name.as_str()) || avoid.iter().any(|e| has_sym(e, &name)) {
        k += 1;
        name = format!("_{base}_tr{k}");
    }
    name
}

/// Substitute `old_sym -> new_expr` structurally without re-invoking `laplace`/`ilaplace`
/// (prevents infinite recursion on unevaluated transform nodes while still evaluating
/// elementary/piecewise/special functions).
fn subst_sym(e: &Expr, old_sym: &str, new_expr: &Expr, ctx: &Context) -> R<Expr> {
    subst_sym_d(e, old_sym, new_expr, ctx, 0)
}

fn subst_sym_d(e: &Expr, old_sym: &str, new_expr: &Expr, ctx: &Context, depth: usize) -> R<Expr> {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    ctx.check_cancel()?;
    if free_of(e, old_sym) {
        return Ok(e.clone());
    }
    let next = depth + 1;
    match e.node() {
        Node::Sym(n) if &**n == old_sym => Ok(new_expr.clone()),
        Node::Add(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| subst_sym_d(c, old_sym, new_expr, ctx, next))
                .collect::<R<_>>()?;
            try_add_all(&kids, lim)
        }
        Node::Mul(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| subst_sym_d(c, old_sym, new_expr, ctx, next))
                .collect::<R<_>>()?;
            try_mul_all(&kids, lim)
        }
        Node::Pow(b, p) => {
            let b = subst_sym_d(b, old_sym, new_expr, ctx, next)?;
            let p = subst_sym_d(p, old_sym, new_expr, ctx, next)?;
            if p == rat(1, 2) {
                elem::sqrt_ctx(&b, ctx)
            } else {
                try_pow(&b, &p, lim)
            }
        }
        Node::Fn(Func::Named(n), args) if matches!(&**n, "laplace" | "ilaplace") => {
            let kids: Vec<Expr> = args
                .iter()
                .map(|c| subst_sym_d(c, old_sym, new_expr, ctx, next))
                .collect::<R<_>>()?;
            Ok(Expr::func(Func::Named(n.clone()), kids))
        }
        Node::Fn(Func::Heaviside, args) if args.len() == 1 => {
            let a = subst_sym_d(&args[0], old_sym, new_expr, ctx, next)?;
            piecewise::eval_heaviside(&a, ctx)
        }
        Node::Fn(Func::Dirac, args) => {
            let kids: Vec<Expr> = args
                .iter()
                .map(|c| subst_sym_d(c, old_sym, new_expr, ctx, next))
                .collect::<R<_>>()?;
            piecewise::eval_dirac(&kids, ctx)
        }
        Node::Fn(Func::Piecewise, args) => {
            let kids: Vec<Expr> = args
                .iter()
                .map(|c| subst_sym_d(c, old_sym, new_expr, ctx, next))
                .collect::<R<_>>()?;
            piecewise::eval_piecewise(&kids, ctx)
        }
        Node::Fn(f, args) => {
            let kids: Vec<Expr> = args
                .iter()
                .map(|c| subst_sym_d(c, old_sym, new_expr, ctx, next))
                .collect::<R<_>>()?;
            apply_fn(f, &kids, lim)
        }
        Node::Rel(op, a, b) => Ok(Expr::rel(
            *op,
            &subst_sym_d(a, old_sym, new_expr, ctx, next)?,
            &subst_sym_d(b, old_sym, new_expr, ctx, next)?,
        )),
        Node::Logic(op, v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| subst_sym_d(c, old_sym, new_expr, ctx, next))
                .collect::<R<_>>()?;
            Ok(Expr::logic(*op, kids))
        }
        _ => Ok(e.clone()),
    }
}

/// Extract affine form `e = a*x + b` with `a, b` free of `x`, `a != 0`.
fn as_affine(e: &Expr, x: &str, ctx: &Context) -> R<Option<(Expr, Expr)>> {
    let lim = &ctx.limits;
    let Some(cs) = coeffs_in(e, x, ctx)? else {
        return Ok(None);
    };
    if cs.len() != 2 {
        return Ok(None);
    }
    let b = cs[0].clone();
    let a = cs[1].clone();
    if a.is_zero() || !free_of(&a, x) || !free_of(&b, x) {
        return Ok(None);
    }
    let a = simplify_fraction(&a, true, ctx)?;
    let b = simplify_fraction(&b, true, ctx)?;
    if a.is_zero() {
        return Ok(None);
    }
    let _ = lim;
    Ok(Some((a, b)))
}

/// Small nonnegative integer value of `e`.
fn as_nonneg_u64(e: &Expr) -> Option<u64> {
    let n = e.as_number()?;
    if !n.is_real() || !n.is_integer() || n.is_negative() {
        return None;
    }
    n.to_ibig().and_then(|i| u64::try_from(&i).ok())
}

/// Small positive integer value of `e`.
fn as_pos_u64(e: &Expr) -> Option<u64> {
    as_nonneg_u64(e).filter(|&k| k >= 1)
}

/// Whether `e` is syntactically positive (leading numeric coeff > 0, real) when its sign cannot
/// be proved from assumptions. E.g. `a`, `2*a`, `a + b` -> true; `-a`, `-2*a` -> false.
fn is_syntactically_positive(e: &Expr) -> bool {
    if let Some(n) = e.as_number() {
        return n.is_real() && n.sign() == Some(1);
    }
    match e.node() {
        Node::Mul(_) => {
            let (c, _) = split_coeff(e);
            c.is_real() && c.sign() == Some(1)
        }
        Node::Add(terms) => {
            // Avoid treating `-a - b` as syntactically positive
            terms.iter().any(is_syntactically_positive)
        }
        _ => true,
    }
}

/// Provably positive (`> 0`).
fn is_provably_pos(e: &Expr, ctx: &Context) -> bool {
    if let Some(n) = e.as_number() {
        return n.is_real() && n.sign() == Some(1);
    }
    if assume::is_positive(e, ctx) == Some(true) {
        return true;
    }
    logic::decide(&Expr::rel(RelOp::Gt, e, &int(0)), ctx)
        .ok()
        .flatten()
        == Some(true)
}

/// Provably nonnegative (`>= 0`).
fn is_provably_nonneg(e: &Expr, ctx: &Context) -> bool {
    if e.is_zero() {
        return true;
    }
    if let Some(n) = e.as_number() {
        return n.is_real() && !n.is_negative();
    }
    if assume::is_nonnegative(e, ctx) == Some(true) {
        return true;
    }
    logic::decide(&Expr::rel(RelOp::Ge, e, &int(0)), ctx)
        .ok()
        .flatten()
        == Some(true)
}

/// Provably negative (`< 0`).
fn is_provably_neg(e: &Expr, ctx: &Context) -> bool {
    if let Some(n) = e.as_number() {
        return n.is_real() && n.is_negative();
    }
    if assume::is_negative(e, ctx) == Some(true) {
        return true;
    }
    logic::decide(&Expr::rel(RelOp::Lt, e, &int(0)), ctx)
        .ok()
        .flatten()
        == Some(true)
}

/// Provably nonpositive (`<= 0`).
fn is_provably_nonpos(e: &Expr, ctx: &Context) -> bool {
    if e.is_zero() {
        return true;
    }
    if let Some(n) = e.as_number() {
        return n.is_real() && (n.is_zero() || n.is_negative());
    }
    if assume::is_negative(e, ctx) == Some(true) {
        return true;
    }
    logic::decide(&Expr::rel(RelOp::Le, e, &int(0)), ctx)
        .ok()
        .flatten()
        == Some(true)
}

/// True if `e` is not provably non-real (so real-branch conditional formulas are meaningful).
fn is_not_provably_nonreal(e: &Expr, ctx: &Context) -> bool {
    !e.as_number().is_some_and(|n| !n.is_real()) && assume::is_real(e, ctx) != Some(false)
}

/// True if `e > 0` provably, OR sign is unknown and `e` is syntactically positive.
fn is_pos_or_generic(e: &Expr, ctx: &Context) -> bool {
    if is_provably_pos(e, ctx) {
        return true;
    }
    if is_provably_nonpos(e, ctx) || !is_not_provably_nonreal(e, ctx) {
        return false;
    }
    is_syntactically_positive(e)
}

/// Principal square root of `e`, factoring out any positive real numeric coefficient so e.g.
/// `principal_sqrt(a^2/4)` reduces to `abs(a)/2` (for real `a`) or `-a/2` (for `a < 0`)
/// instead of choosing the negative root `a/2`.
fn principal_sqrt(e: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    if matches!(e.node(), Node::Mul(_)) {
        let (c, rest) = split_coeff(e);
        if c.is_real() && c.sign() == Some(1) && !c.is_one() {
            let sc = elem::sqrt_ctx(&Expr::num(c), ctx)?;
            let sr = elem::sqrt_ctx(&rest, ctx)?;
            return try_mul(&sc, &sr, lim);
        }
    }
    elem::sqrt_ctx(e, ctx)
}

/// Extract `u` if `e` is a syntactic perfect square `u^2` (including `c^2 * u^2` for rational square `c^2`).
/// Used in `ilaplace` for `(s^2 + w^2)` -> `sin(w*t)/w`, which is even in `w` and therefore valid
/// for all complex `w` without introducing `(w^2)^(1/2)`.
fn exact_even_sqrt(e: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    if let Some(u) = syntactic_square_root(e, ctx)? {
        return Ok(u);
    }
    elem::sqrt_ctx(e, ctx).or_else(|_| try_pow(e, &rat(1, 2), lim))
}

fn syntactic_square_root(e: &Expr, ctx: &Context) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    if let Some(n) = e.as_number() {
        if n.is_real() && !n.is_negative() {
            let s = elem::sqrt_ctx(e, ctx)?;
            if s.as_number().is_some() {
                return Ok(Some(s));
            }
        }
        return Ok(None);
    }
    match e.node() {
        Node::Pow(base, exp) => {
            if let Some(k) = exp.as_number().and_then(Number::to_ibig)
                && &k % 2 == 0
                && k != IBig::ZERO
            {
                let half_k = k / 2;
                let r = try_pow(base, &Expr::num(Number::from_ibig(half_k)), lim)?;
                return Ok(Some(r));
            }
            Ok(None)
        }
        Node::Mul(fs) => {
            let mut roots = Vec::with_capacity(fs.len());
            for f in fs {
                match syntactic_square_root(f, ctx)? {
                    Some(r) => roots.push(r),
                    None => return Ok(None),
                }
            }
            Ok(Some(try_mul_all(&roots, lim)?))
        }
        _ => Ok(None),
    }
}

/// Simplify an expression lightly (keeps rational forms tidy without mangling trig/special fns).
fn tidy(e: &Expr, ctx: &Context) -> R<Expr> {
    if e.size() > 400 {
        return Ok(e.clone());
    }
    let s = simplify_expr(e, &SimplifyOpts::default(), ctx)?;
    Ok(s)
}

// ============================================================================
// Argument parsing & variable selection (MathWorks laplace / ilaplace rules)
// ============================================================================

fn array_has_sym(a: &SymArray, name: &str) -> bool {
    a.data.iter().any(|e| has_sym(e, name))
}

/// Default independent variable for `laplace(f)`:
/// `t` if `t` appears in `f`, else `symvar(f, 1)`, else `t`.
fn default_laplace_var(f: &SymArray) -> String {
    if array_has_sym(f, "t") {
        return "t".to_string();
    }
    if let Some(v) = subs::symvar_n(f, 1).first().and_then(symbol_name) {
        return v;
    }
    "t".to_string()
}

/// Default transform variable for `laplace(f)`: `s` unless `var == "s"`, in which case `z`.
fn default_laplace_trans(var: &str) -> Expr {
    if var == "s" {
        Expr::sym("z")
    } else {
        Expr::sym("s")
    }
}

/// Default independent variable for `ilaplace(F)`:
/// `s` if `s` appears in `F`, else `symvar(F, 1)`, else `s`.
fn default_ilaplace_var(f: &SymArray) -> String {
    if array_has_sym(f, "s") {
        return "s".to_string();
    }
    if let Some(v) = subs::symvar_n(f, 1).first().and_then(symbol_name) {
        return v;
    }
    "s".to_string()
}

/// Default transform variable for `ilaplace(F)`: `t` unless `var == "t"`, in which case `x`.
fn default_ilaplace_trans(var: &str) -> Expr {
    if var == "t" {
        Expr::sym("x")
    } else {
        Expr::sym("t")
    }
}

fn broadcast_dims(arrays: &[&SymArray]) -> R<Vec<usize>> {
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
    Ok(dims.unwrap_or_else(|| vec![1, 1]))
}

fn elem_at(a: &SymArray, k: usize) -> &Expr {
    if a.is_scalar() {
        &a.data[0]
    } else {
        &a.data[k]
    }
}

// ============================================================================
// Public registry entries: laplace_fn & ilaplace_fn
// ============================================================================

/// `laplace(f)`, `laplace(f, transVar)`, `laplace(f, var, transVar)`.
pub fn laplace_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > 3 {
        return Err(invalid("Too many input arguments."));
    }
    let f_raw = to_sym(&args[0], ctx)?;
    let f = match SymFun::of(&f_raw) {
        Some(sf) => sf.body,
        None => f_raw,
    };
    let (var_arr, trans_arr) = match args.len() {
        1 => {
            let v = default_laplace_var(&f);
            let s = default_laplace_trans(&v);
            (SymArray::scalar(Expr::sym(&v)), SymArray::scalar(s))
        }
        2 => {
            let v = default_laplace_var(&f);
            let s = to_sym(&args[1], ctx)?;
            (SymArray::scalar(Expr::sym(&v)), s)
        }
        3 => (to_sym(&args[1], ctx)?, to_sym(&args[2], ctx)?),
        _ => unreachable!(),
    };
    let dims = broadcast_dims(&[&f, &var_arr, &trans_arr])?;
    let n: usize = dims.iter().product();
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        ctx.check_cancel()?;
        let fe = elem_at(&f, k);
        let ve = elem_at(&var_arr, k);
        let se = elem_at(&trans_arr, k);
        let v_name = symbol_name(ve).ok_or_else(|| {
            invalid("Independent variable for laplace must be a symbolic variable.")
        })?;
        out.push(laplace_expr(fe, &v_name, se, ctx)?);
    }
    Ok(vec![Arg::Sym(SymArray::from_vec(out, &dims)?)])
}

/// `ilaplace(F)`, `ilaplace(F, transVar)`, `ilaplace(F, var, transVar)`.
pub fn ilaplace_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > 3 {
        return Err(invalid("Too many input arguments."));
    }
    let f_raw = to_sym(&args[0], ctx)?;
    let f = match SymFun::of(&f_raw) {
        Some(sf) => sf.body,
        None => f_raw,
    };
    let (var_arr, trans_arr) = match args.len() {
        1 => {
            let v = default_ilaplace_var(&f);
            let t = default_ilaplace_trans(&v);
            (SymArray::scalar(Expr::sym(&v)), SymArray::scalar(t))
        }
        2 => {
            let v = default_ilaplace_var(&f);
            let t = to_sym(&args[1], ctx)?;
            (SymArray::scalar(Expr::sym(&v)), t)
        }
        3 => (to_sym(&args[1], ctx)?, to_sym(&args[2], ctx)?),
        _ => unreachable!(),
    };
    let dims = broadcast_dims(&[&f, &var_arr, &trans_arr])?;
    let n: usize = dims.iter().product();
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        ctx.check_cancel()?;
        let fe = elem_at(&f, k);
        let ve = elem_at(&var_arr, k);
        let te = elem_at(&trans_arr, k);
        let v_name = symbol_name(ve).ok_or_else(|| {
            invalid("Independent variable for ilaplace must be a symbolic variable.")
        })?;
        out.push(ilaplace_expr(fe, &v_name, te, ctx)?);
    }
    Ok(vec![Arg::Sym(SymArray::from_vec(out, &dims)?)])
}

// ============================================================================
// Forward Laplace transform: laplace_expr
// ============================================================================

/// Compute `laplace(f, t, trans)` for one scalar expression or equation.
pub fn laplace_expr(f: &Expr, t: &str, trans: &Expr, ctx: &Context) -> R<Expr> {
    ctx.check_cancel()?;
    match f.node() {
        Node::Rel(RelOp::Eq, a, b) => {
            let la = laplace_expr(a, t, trans, ctx)?;
            let lb = laplace_expr(b, t, trans, ctx)?;
            return Ok(Expr::rel(RelOp::Eq, &la, &lb));
        }
        Node::Rel(..) | Node::Logic(..) | Node::Bool(_) => {
            return Err(invalid(
                "Unable to compute Laplace transform of a logical expression or inequality.",
            ));
        }
        _ => {}
    }

    // If `trans` is a plain symbol that doesn't collide with symbols in `f` (or `t`),
    // transform directly into `trans`. Otherwise use a fresh dummy symbol and substitute back.
    let direct_sym = symbol_name(trans).filter(|s| s != t && free_of(f, s));
    if let Some(s_name) = direct_sym {
        let res = laplace_inner(f, t, &s_name, ctx, 0)?;
        return Ok(res.unwrap_or_else(|| uneval_laplace(f, t, trans)));
    }
    let dummy = fresh_sym("s", &[f, trans], &[t]);
    let res = laplace_inner(f, t, &dummy, ctx, 0)?;
    match res {
        Some(r) => subst_sym(&r, &dummy, trans, ctx),
        None => Ok(uneval_laplace(f, t, trans)),
    }
}

fn laplace_inner(f: &Expr, t: &str, s: &str, ctx: &Context, depth: usize) -> O {
    let lim = &ctx.limits;
    if depth > MAX_TRANSFORM_DEPTH.min(lim.max_depth) {
        return Ok(None);
    }
    ctx.check_cancel()?;

    if f.is_nan() {
        return Ok(Some(Expr::nan()));
    }
    if f.is_zero() {
        return Ok(Some(int(0)));
    }
    let se = Expr::sym(s);
    if free_of(f, t) {
        return Ok(Some(try_div(f, &se, lim)?));
    }

    let next = depth + 1;

    // 1. Derivatives of unknown functions: diff(y(t), t, n) or D(y)(t)
    if let Some(r) = laplace_unknown_deriv(f, t, s, ctx)? {
        return Ok(Some(r));
    }

    // 2. Linearity over sums
    if let Node::Add(terms) = f.node() {
        return laplace_add(f, terms, t, s, ctx, next);
    }

    // 3. Pull out t-free constant factors from products
    if let Node::Mul(fs) = f.node() {
        let (c_fs, dep_fs): (Vec<Expr>, Vec<Expr>) =
            fs.iter().cloned().partition(|x| free_of(x, t));
        if !c_fs.is_empty() {
            let c = try_mul_all(&c_fs, lim)?;
            let dep = try_mul_all(&dep_fs, lim)?;
            return match laplace_inner(&dep, t, s, ctx, next)? {
                Some(r) => Ok(Some(try_mul(&c, &r, lim)?)),
                None => Ok(None),
            };
        }
    }

    // 4. Dirac delta (standalone or multiplied by g(t))
    if let Some(r) = laplace_dirac(f, t, s, ctx)? {
        return Ok(Some(r));
    }

    // 5. rectangularPulse / triangularPulse -> rewrite to heaviside & expand
    if contains_pulse(f, t) {
        let rw = rewrite_pulses_to_heaviside(f, t, ctx)?;
        let exp = expand_expr(
            &rw,
            ExpandOpts {
                arithmetic_only: true,
                ignore_analytic: false,
            },
            ctx,
        )?;
        if exp != *f
            && exp.size() <= MAX_EXPAND_NODES
            && let Some(r) = laplace_inner(&exp, t, s, ctx, next)?
        {
            let cleaned = expand_expr(
                &r,
                ExpandOpts {
                    arithmetic_only: true,
                    ignore_analytic: false,
                },
                ctx,
            )?;
            return Ok(Some(cleaned));
        }
    }

    // 6. Piecewise (standalone or in a product)
    if contains_piecewise(f, t)
        && let Some(r) = laplace_piecewise(f, t, s, ctx, next)?
    {
        return Ok(Some(r));
    }

    // 7. Heaviside step (standalone or time-shift heaviside(a*t + b) * g(t))
    if let Some(r) = laplace_heaviside(f, t, s, ctx, next)? {
        return Ok(Some(r));
    }

    // 8. Exponential / frequency shift: exp(a*t + b) * g(t) and c^(a*t + b) * g(t)
    if let Some(r) = laplace_exp_shift(f, t, s, ctx, next)? {
        return Ok(Some(r));
    }

    // 9. Powers of t: t, t^n, t^a
    if let Some(r) = laplace_power_of_t(f, t, s, ctx)? {
        return Ok(Some(r));
    }

    // 10. Direct elementary & special function table (sin, cos, sinh, cosh, erf, erfc, ...)
    if let Some(r) = laplace_elementary_or_special(f, t, s, ctx)? {
        return Ok(Some(r));
    }

    // 11. Trig / hyperbolic powers and products (linearize to sums of sin/cos/exp)
    if let Some(lin) = linearize_trig_hyp(f, t, ctx)?
        && lin != *f
        && lin.size() <= MAX_EXPAND_NODES
        && let Some(r) = laplace_inner(&lin, t, s, ctx, next)?
    {
        return Ok(Some(simplify_fraction(&r, true, ctx)?));
    }

    // 12. t-multiplication: t^n * g(t) -> (-1)^n * diff(L(g)(s), s, n)
    if let Some(r) = laplace_t_mul(f, t, s, ctx, next)? {
        return Ok(Some(r));
    }

    // 13. t-division: g(t) / t -> int(L(g)(u), u, s, Inf)
    if let Some(r) = laplace_t_div(f, t, s, ctx, next)? {
        return Ok(Some(r));
    }

    // 14. Expand polynomials / products containing sums
    if should_expand_for_laplace(f, t) {
        let exp = expand_expr(
            f,
            ExpandOpts {
                arithmetic_only: true,
                ignore_analytic: false,
            },
            ctx,
        )?;
        if exp != *f
            && exp.size() <= MAX_EXPAND_NODES
            && let Some(r) = laplace_inner(&exp, t, s, ctx, next)?
        {
            return Ok(Some(r));
        }
    }

    // 15. Scaling: g(a*t) -> L(g)(s/a)/a for positive real a (e.g., unknown f(2*t) or general g(a*t))
    if let Some(r) = laplace_scaling(f, t, s, ctx, next)? {
        return Ok(Some(r));
    }

    // 16. Definite integral fallback for bounded/elementary expressions without unknown functions
    if depth == 0
        && !has_unknown_named(f)
        && let Some(r) = laplace_definite_fallback(f, t, s, ctx)?
    {
        return Ok(Some(r));
    }

    Ok(None)
}

/// Linearity over `Add` terms, with special handling for combined `g(t)/t` sums and partial evaluation.
fn laplace_add(f: &Expr, terms: &[Expr], t: &str, s: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    // Special case: sum of terms divisible by `1/t` (like `exp(-b*t)/t - exp(-a*t)/t` or `1/t - cos(a*t)/t`)
    if terms.iter().all(|tm| has_inv_t_factor(tm, t)) {
        let te = Expr::sym(t);
        let mut numer_terms = Vec::with_capacity(terms.len());
        for tm in terms {
            numer_terms.push(try_mul(tm, &te, lim)?);
        }
        let g = try_add_all(&numer_terms, lim)?;
        if let Some(r) = laplace_g_over_t(&g, t, s, ctx, next)? {
            return Ok(Some(r));
        }
    }

    let se = Expr::sym(s);
    let mut results = Vec::with_capacity(terms.len());
    let mut any_ok = false;
    let mut any_unknown_fn = false;
    for tm in terms {
        ctx.check_cancel()?;
        if let Some(r) = laplace_inner(tm, t, s, ctx, next)? {
            any_ok = true;
            results.push(r);
        } else {
            if has_unknown_named(tm) {
                any_unknown_fn = true;
            }
            // Pull constant factor out of unevaluated term
            let u = uneval_laplace_with_const(tm, t, &se, lim)?;
            results.push(u);
        }
    }
    if any_ok || any_unknown_fn {
        return Ok(Some(try_add_all(&results, lim)?));
    }
    // If all terms failed individually, try combining as a single fraction in case numerator/t cancels
    let combined = simplify_fraction(f, false, ctx)?;
    if combined != *f && !matches!(combined.node(), Node::Add(_)) {
        return laplace_inner(&combined, t, s, ctx, next);
    }
    Ok(None)
}

fn uneval_laplace_with_const(e: &Expr, t: &str, se: &Expr, lim: &crate::Limits) -> R<Expr> {
    if let Node::Mul(fs) = e.node() {
        let (c_fs, dep_fs): (Vec<Expr>, Vec<Expr>) =
            fs.iter().cloned().partition(|x| free_of(x, t));
        if !c_fs.is_empty() && !dep_fs.is_empty() {
            let c = try_mul_all(&c_fs, lim)?;
            let dep = try_mul_all(&dep_fs, lim)?;
            return try_mul(&c, &uneval_laplace(&dep, t, se), lim);
        }
    }
    Ok(uneval_laplace(e, t, se))
}

/// Rule for derivatives of unknown functions:
/// `laplace(diff(y(t), t, n), t, s) -> s^n * laplace(y(t), t, s) - sum_{k=0}^{n-1} s^(n-1-k) * D^k(y)(0)`.
fn laplace_unknown_deriv(f: &Expr, t: &str, s: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let Node::Fn(Func::Named(name), args) = f.node() else {
        return Ok(None);
    };
    let te = Expr::sym(t);
    let se = Expr::sym(s);

    // Case A: diff(y(...), t, t, ...) or diff(y(...), t, n)
    if &**name == "diff" && args.len() >= 2 {
        let Node::Fn(Func::Named(fn_name), fn_args) = args[0].node() else {
            return Ok(None);
        };
        if fn_name.starts_with("D(")
            || matches!(
                &**fn_name,
                "diff"
                    | "int"
                    | "in"
                    | "laplace"
                    | "ilaplace"
                    | "root"
                    | "nthroot"
                    | "atan2"
                    | "angle"
                    | "sinc"
            )
        {
            return Ok(None);
        }
        // Find where `t` occurs as a plain argument of `fn_name(...)`
        let t_positions: Vec<usize> = fn_args
            .iter()
            .enumerate()
            .filter_map(|(i, a)| (*a == te).then_some(i))
            .collect();
        if t_positions.len() != 1 {
            return Ok(None);
        }
        let t_idx = t_positions[0];
        if fn_args
            .iter()
            .enumerate()
            .any(|(i, a)| i != t_idx && !free_of(a, t))
        {
            return Ok(None);
        }
        let order: usize = if args.len() == 3
            && args[1] == te
            && let Some(k) = as_pos_u64(&args[2])
        {
            k as usize
        } else if args[1..].iter().all(|a| *a == te) {
            args.len() - 1
        } else {
            return Ok(None);
        };
        if order == 0 || order > 64 {
            return Ok(None);
        }
        return Ok(Some(build_deriv_laplace(
            fn_name, fn_args, t_idx, order, &args[0], t, &se, lim,
        )?));
    }

    // Case B: D(y)(t) or D(D(y))(t) directly
    if name.starts_with("D(") && args.len() == 1 && args[0] == te {
        let mut cur: &str = name;
        let mut order = 0usize;
        while let Some(inner) = cur.strip_prefix("D(").and_then(|u| u.strip_suffix(')')) {
            order += 1;
            cur = inner;
        }
        if order > 0 && order <= 64 && !cur.is_empty() && !cur.contains(',') {
            let base_call = Expr::func(Func::Named(Arc::from(cur)), vec![te.clone()]);
            return Ok(Some(build_deriv_laplace(
                cur,
                std::slice::from_ref(&te),
                0,
                order,
                &base_call,
                t,
                &se,
                lim,
            )?));
        }
    }

    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn build_deriv_laplace(
    fn_name: &str,
    fn_args: &[Expr],
    t_idx: usize,
    order: usize,
    base_call: &Expr,
    t: &str,
    se: &Expr,
    lim: &crate::Limits,
) -> R<Expr> {
    let sn = try_pow(se, &int(order as i64), lim)?;
    let ly = uneval_laplace(base_call, t, se);
    let mut terms = vec![try_mul(&sn, &ly, lim)?];
    let mut zero_args = fn_args.to_vec();
    zero_args[t_idx] = int(0);
    for k in 0..order {
        let s_pow = try_pow(se, &int((order - 1 - k) as i64), lim)?;
        let yk0 = if k == 0 {
            Expr::func(Func::Named(Arc::from(fn_name)), zero_args.clone())
        } else if fn_args.len() == 1 {
            let mut dname = fn_name.to_string();
            for _ in 0..k {
                dname = format!("D({dname})");
            }
            Expr::func(Func::Named(Arc::from(dname.as_str())), zero_args.clone())
        } else {
            let idx_str = (t_idx + 1).to_string();
            let list = vec![idx_str; k].join(", ");
            let dname = format!("D([{list}], {fn_name})");
            Expr::func(Func::Named(Arc::from(dname.as_str())), zero_args.clone())
        };
        let term = try_mul_all(&[int(-1), s_pow, yk0], lim)?;
        terms.push(term);
    }
    try_add_all(&terms, lim)
}

/// Dirac delta rule: `dirac(a*t + b) * g(t)` and `dirac(n, a*t + b) * g(t)`.
fn laplace_dirac(f: &Expr, t: &str, s: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    // Extract (order, arg, rest_g)
    let (order_expr, arg, g): (Option<Expr>, Expr, Expr) = match f.node() {
        Node::Fn(Func::Dirac, args) if args.len() == 1 => (None, args[0].clone(), int(1)),
        Node::Fn(Func::Dirac, args) if args.len() == 2 => {
            (Some(args[0].clone()), args[1].clone(), int(1))
        }
        Node::Mul(fs) => {
            let Some(pos) = fs
                .iter()
                .position(|x| matches!(x.node(), Node::Fn(Func::Dirac, _)) && !free_of(x, t))
            else {
                return Ok(None);
            };
            let (ord, a) = match fs[pos].node() {
                Node::Fn(Func::Dirac, args) if args.len() == 1 => (None, args[0].clone()),
                Node::Fn(Func::Dirac, args) if args.len() == 2 => {
                    (Some(args[0].clone()), args[1].clone())
                }
                _ => return Ok(None),
            };
            let rest: Vec<Expr> = fs
                .iter()
                .enumerate()
                .filter(|&(i, _)| i != pos)
                .map(|(_, x)| x.clone())
                .collect();
            let g = if rest.is_empty() {
                int(1)
            } else {
                try_mul_all(&rest, lim)?
            };
            (ord, a, g)
        }
        _ => return Ok(None),
    };

    let Some((a, b)) = as_affine(&arg, t, ctx)? else {
        return Ok(None);
    };
    let t0 = simplify_fraction(&try_div(&try_mul(&int(-1), &b, lim)?, &a, lim)?, true, ctx)?;
    if !is_not_provably_nonreal(&a, ctx) || !is_not_provably_nonreal(&t0, ctx) {
        return Ok(None);
    }
    if is_provably_neg(&t0, ctx) {
        return Ok(Some(int(0)));
    }
    let known_nonneg = is_provably_nonneg(&t0, ctx);

    let abs_a = elem::abs_ctx(&a, ctx)?;
    let se = Expr::sym(s);
    let te = Expr::sym(t);
    let val = match order_expr {
        None => {
            let g_at_t0 = subst_sym(&g, t, &t0, ctx)?;
            let exp_term = elem::exp(&try_mul_all(&[int(-1), t0.clone(), se], lim)?, lim)?;
            let num = try_mul(&g_at_t0, &exp_term, lim)?;
            try_div(&num, &abs_a, lim)?
        }
        Some(ord) => {
            let Some(n) = as_nonneg_u64(&ord) else {
                return Ok(None);
            };
            if n > 32 {
                return Ok(None);
            }
            let h = try_mul(
                &g,
                &elem::exp(&try_mul_all(&[int(-1), se, te], lim)?, lim)?,
                lim,
            )?;
            let dh = derivative_n(&h, t, n, ctx)?;
            let dh_at_t0 = subst_sym(&dh, t, &t0, ctx)?;
            let sign = if n.is_multiple_of(2) { int(1) } else { int(-1) };
            let an = try_pow(&a, &int(n as i64), lim)?;
            let denom = try_mul(&abs_a, &an, lim)?;
            let num = try_mul(&sign, &dh_at_t0, lim)?;
            try_div(&num, &denom, lim)?
        }
    };
    if known_nonneg {
        Ok(Some(val))
    } else {
        // Unilateral convention: impulse at t = 0 is counted in full (t0 >= 0).
        Ok(Some(piecewise::eval_piecewise(
            &[Expr::rel(RelOp::Ge, &t0, &int(0)), val, int(0)],
            ctx,
        )?))
    }
}

fn contains_pulse(e: &Expr, t: &str) -> bool {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if free_of(cur, t) {
            continue;
        }
        if matches!(
            cur.node(),
            Node::Fn(Func::RectangularPulse | Func::TriangularPulse, _)
        ) {
            return true;
        }
        stack.extend(cur.node().children());
    }
    false
}

fn rewrite_pulses_to_heaviside(e: &Expr, t: &str, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    if free_of(e, t) {
        return Ok(e.clone());
    }
    match e.node() {
        Node::Fn(Func::RectangularPulse | Func::TriangularPulse, _) => {
            if let Some(h) = piecewise::rewrite_to_heaviside(e, ctx)? {
                return Ok(h);
            }
            Ok(e.clone())
        }
        Node::Add(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| rewrite_pulses_to_heaviside(c, t, ctx))
                .collect::<R<_>>()?;
            try_add_all(&kids, lim)
        }
        Node::Mul(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| rewrite_pulses_to_heaviside(c, t, ctx))
                .collect::<R<_>>()?;
            try_mul_all(&kids, lim)
        }
        Node::Pow(b, p) => {
            let b = rewrite_pulses_to_heaviside(b, t, ctx)?;
            let p = rewrite_pulses_to_heaviside(p, t, ctx)?;
            try_pow(&b, &p, lim)
        }
        _ => Ok(e.clone()),
    }
}

fn contains_piecewise(e: &Expr, t: &str) -> bool {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if free_of(cur, t) {
            continue;
        }
        if matches!(cur.node(), Node::Fn(Func::Piecewise, _)) {
            return true;
        }
        stack.extend(cur.node().children());
    }
    false
}

/// Extract breakpoints in `t` from a piecewise condition.
fn collect_cond_breaks(c: &Expr, t: &str, ctx: &Context, out: &mut Vec<Expr>) -> R<bool> {
    let lim = &ctx.limits;
    if free_of(c, t) {
        return Ok(true);
    }
    match c.node() {
        Node::Rel(_, a, b) => {
            let diff = try_sub(a, b, lim)?;
            let Some((coeff, constant)) = as_affine(&diff, t, ctx)? else {
                return Ok(false);
            };
            let pt = simplify_fraction(
                &try_div(&try_mul(&int(-1), &constant, lim)?, &coeff, lim)?,
                true,
                ctx,
            )?;
            out.push(pt);
            Ok(true)
        }
        Node::Logic(_, args) => {
            for a in args {
                if !collect_cond_breaks(a, t, ctx, out)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Node::Bool(_) => Ok(true),
        _ => Ok(false),
    }
}

/// Evaluate `piecewise` on the open interval `(lo, hi)` (with `hi = None` meaning `+Inf`).
fn eval_piecewise_on_interval(
    pw_args: &[Expr],
    t: &str,
    lo: &Expr,
    hi: Option<&Expr>,
    ctx: &Context,
) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let (branches, otherwise) = piecewise::split_piecewise(pw_args);

    // Build a probe context with `t > lo` (and `t < hi` if finite).
    let mut sub_ctx = ctx.clone();
    let te = Expr::sym(t);
    let _ = assume::assume(&Expr::rel(RelOp::Gt, &te, lo), true, &mut sub_ctx);
    if let Some(h) = hi {
        let _ = assume::assume(&Expr::rel(RelOp::Lt, &te, h), true, &mut sub_ctx);
    }

    // If both endpoints are concrete numbers, also compute a concrete midpoint for exact decision.
    let midpoint: Option<Expr> = match (lo.as_number(), hi.and_then(Expr::as_number)) {
        (Some(a), Some(b)) if a.is_real() && b.is_real() => {
            Some(try_div(&try_add(lo, hi.unwrap(), lim)?, &int(2), lim)?)
        }
        (Some(a), None) if a.is_real() => Some(try_add(lo, &int(1), lim)?),
        _ => None,
    };

    for (cond, val) in branches {
        let decided = if let Some(ref mid) = midpoint {
            let c_mid = subst_sym(&cond, t, mid, ctx)?;
            logic::decide(&c_mid, ctx)?
        } else {
            decide_cond_on_interval(&cond, t, lo, hi, &sub_ctx)?
        };
        match decided {
            Some(true) => return Ok(Some(val)),
            Some(false) => continue,
            None => return Ok(None),
        }
    }
    Ok(otherwise)
}

/// Decide a condition on open interval `(lo, hi)` using interval comparisons + `logic::decide`.
fn decide_cond_on_interval(
    cond: &Expr,
    t: &str,
    lo: &Expr,
    hi: Option<&Expr>,
    sub_ctx: &Context,
) -> R<Option<bool>> {
    if let Some(b) = logic::decide(cond, sub_ctx)? {
        return Ok(Some(b));
    }
    let lim = &sub_ctx.limits;
    match cond.node() {
        Node::Rel(op, a, b) => {
            // Normalize to linear `c*t + d op 0` -> `t op_n pt`
            let diff = try_sub(a, b, lim)?;
            let Some((c, d)) = as_affine(&diff, t, sub_ctx)? else {
                return Ok(None);
            };
            let pt = simplify_fraction(
                &try_div(&try_mul(&int(-1), &d, lim)?, &c, lim)?,
                true,
                sub_ctx,
            )?;
            let c_pos = is_provably_pos(&c, sub_ctx);
            let c_neg = is_provably_neg(&c, sub_ctx);
            if !c_pos && !c_neg {
                return Ok(None);
            }
            let op_n = if c_pos {
                *op
            } else {
                match op {
                    RelOp::Lt => RelOp::Gt,
                    RelOp::Le => RelOp::Ge,
                    RelOp::Gt => RelOp::Lt,
                    RelOp::Ge => RelOp::Le,
                    other => *other,
                }
            };
            // On open interval (lo, hi):
            // t < pt or t <= pt is true iff hi <= pt, false iff lo >= pt
            // t > pt or t >= pt is true iff lo >= pt, false iff hi <= pt
            // t == pt is always false on open interval (lo, hi) when pt is not strictly inside
            let cmp_lo = piecewise::cmp_real_expr(lo, &pt, sub_ctx);
            let cmp_hi = hi.and_then(|h| piecewise::cmp_real_expr(h, &pt, sub_ctx));
            use std::cmp::Ordering::*;
            Ok(match op_n {
                RelOp::Lt | RelOp::Le => {
                    if matches!(cmp_hi, Some(Less | Equal)) {
                        Some(true)
                    } else if matches!(cmp_lo, Some(Greater | Equal)) {
                        Some(false)
                    } else {
                        None
                    }
                }
                RelOp::Gt | RelOp::Ge => {
                    if matches!(cmp_lo, Some(Greater | Equal)) {
                        Some(true)
                    } else if matches!(cmp_hi, Some(Less | Equal)) {
                        Some(false)
                    } else {
                        None
                    }
                }
                RelOp::Eq => {
                    if matches!(cmp_lo, Some(Greater | Equal))
                        || matches!(cmp_hi, Some(Less | Equal))
                    {
                        Some(false)
                    } else {
                        None
                    }
                }
                RelOp::Ne => {
                    if matches!(cmp_lo, Some(Greater | Equal))
                        || matches!(cmp_hi, Some(Less | Equal))
                    {
                        Some(true)
                    } else {
                        None
                    }
                }
            })
        }
        Node::Logic(LogicOp::And, vs) => {
            let mut all_true = true;
            for v in vs {
                match decide_cond_on_interval(v, t, lo, hi, sub_ctx)? {
                    Some(false) => return Ok(Some(false)),
                    Some(true) => {}
                    None => all_true = false,
                }
            }
            Ok(if all_true { Some(true) } else { None })
        }
        Node::Logic(LogicOp::Or, vs) => {
            let mut all_false = true;
            for v in vs {
                match decide_cond_on_interval(v, t, lo, hi, sub_ctx)? {
                    Some(true) => return Ok(Some(true)),
                    Some(false) => {}
                    None => all_false = false,
                }
            }
            Ok(if all_false { Some(false) } else { None })
        }
        Node::Logic(LogicOp::Not, vs) if vs.len() == 1 => {
            Ok(decide_cond_on_interval(&vs[0], t, lo, hi, sub_ctx)?.map(|b| !b))
        }
        _ => Ok(None),
    }
}

/// Laplace transform of `piecewise(...)` (standalone or multiplied by `g(t)`).
fn laplace_piecewise(f: &Expr, t: &str, s: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    // Extract piecewise node and multiplier `rest`
    let (pw_args, mult): (&[Expr], Expr) = match f.node() {
        Node::Fn(Func::Piecewise, args) => (args.as_slice(), int(1)),
        Node::Mul(fs) => {
            let Some(pos) = fs
                .iter()
                .position(|x| matches!(x.node(), Node::Fn(Func::Piecewise, _)) && !free_of(x, t))
            else {
                return Ok(None);
            };
            let Node::Fn(Func::Piecewise, args) = fs[pos].node() else {
                return Ok(None);
            };
            let rest: Vec<Expr> = fs
                .iter()
                .enumerate()
                .filter(|&(i, _)| i != pos)
                .map(|(_, x)| x.clone())
                .collect();
            let m = if rest.is_empty() {
                int(1)
            } else {
                try_mul_all(&rest, lim)?
            };
            (args.as_slice(), m)
        }
        _ => return Ok(None),
    };

    let (branches, _) = piecewise::split_piecewise(pw_args);
    let mut raw_breaks = Vec::new();
    for (c, _) in &branches {
        if !collect_cond_breaks(c, t, ctx, &mut raw_breaks)? {
            return Ok(None);
        }
    }

    // Keep breakpoints strictly > 0 and sort them totally
    let zero = int(0);
    let mut pts: Vec<Expr> = vec![zero.clone()];
    for bp in raw_breaks {
        match piecewise::cmp_real_expr(&bp, &zero, ctx) {
            Some(std::cmp::Ordering::Greater) => pts.push(bp),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal) => {}
            None => return Ok(None),
        }
    }
    // Insertion sort using `cmp_real_expr` (bail out if any two breakpoints are incomparable)
    for i in 1..pts.len() {
        let mut j = i;
        while j > 0 {
            let Some(ord) = piecewise::cmp_real_expr(&pts[j - 1], &pts[j], ctx) else {
                return Ok(None);
            };
            if ord == std::cmp::Ordering::Greater {
                pts.swap(j - 1, j);
                j -= 1;
            } else {
                break;
            }
        }
    }
    // Deduplicate equal breakpoints
    let mut unique_pts = Vec::with_capacity(pts.len());
    for p in pts {
        if unique_pts.last().is_none_or(|prev| {
            piecewise::cmp_real_expr(prev, &p, ctx) != Some(std::cmp::Ordering::Equal)
        }) {
            unique_pts.push(p);
        }
    }

    let se = Expr::sym(s);
    let te = Expr::sym(t);
    let mut total_terms = Vec::new();
    for i in 0..unique_pts.len() {
        ctx.check_cancel()?;
        let lo = &unique_pts[i];
        let hi = unique_pts.get(i + 1);
        let Some(branch_val) = eval_piecewise_on_interval(pw_args, t, lo, hi, ctx)? else {
            return Ok(None);
        };
        if branch_val.is_nan() {
            return Ok(None);
        }
        let g = try_mul(&mult, &branch_val, lim)?;
        if g.is_zero() {
            continue;
        }
        match hi {
            Some(h) => {
                // int_{lo}^{hi} g(t)*exp(-s*t) dt
                // Try time-shift formula first: exp(-lo*s)*L(g(t+lo)) - exp(-hi*s)*L(g(t+hi))
                let g_lo = subst_sym(&g, t, &try_add(&te, lo, lim)?, ctx)?;
                let g_hi = subst_sym(&g, t, &try_add(&te, h, lim)?, ctx)?;
                if let (Some(l_lo), Some(l_hi)) = (
                    laplace_inner(&g_lo, t, s, ctx, next)?,
                    laplace_inner(&g_hi, t, s, ctx, next)?,
                ) {
                    let e_lo =
                        elem::exp(&try_mul_all(&[int(-1), lo.clone(), se.clone()], lim)?, lim)?;
                    let e_hi =
                        elem::exp(&try_mul_all(&[int(-1), h.clone(), se.clone()], lim)?, lim)?;
                    let t1 = try_mul(&e_lo, &l_lo, lim)?;
                    let t2 = try_mul(&e_hi, &l_hi, lim)?;
                    total_terms.push(try_sub(&t1, &t2, lim)?);
                } else {
                    // Finite-interval definite integral fallback
                    let integrand = try_mul(
                        &g,
                        &elem::exp(&try_mul_all(&[int(-1), se.clone(), te.clone()], lim)?, lim)?,
                        lim,
                    )?;
                    let res = integrate::definite(&integrand, t, lo, h, false, ctx)?;
                    if contains_named(&res, "int") || has_non_finite(&res) {
                        return Ok(None);
                    }
                    total_terms.push(res);
                }
            }
            None => {
                let g_lo = subst_sym(&g, t, &try_add(&te, lo, lim)?, ctx)?;
                let Some(l_lo) = laplace_inner(&g_lo, t, s, ctx, next)? else {
                    return Ok(None);
                };
                let e_lo = elem::exp(&try_mul_all(&[int(-1), lo.clone(), se.clone()], lim)?, lim)?;
                total_terms.push(try_mul(&e_lo, &l_lo, lim)?);
            }
        }
    }

    if total_terms.is_empty() {
        return Ok(Some(int(0)));
    }
    let sum = try_add_all(&total_terms, lim)?;
    Ok(Some(sum))
}

/// Heaviside step & time-shift rule:
/// - `heaviside(t - a)` (`a >= 0`) -> `exp(-a*s)/s`; (`a <= 0`) -> `1/s`
/// - `heaviside(t - a) * g(t)` (`a >= 0`) -> `exp(-a*s) * L(g(t + a))`
/// - `heaviside(a - t) * g(t)` (`a > 0`) -> `L(g(t)) - exp(-a*s) * L(g(t + a))` (or definite int `[0, a]`)
fn laplace_heaviside(f: &Expr, t: &str, s: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    let (arg, g): (Expr, Expr) = match f.node() {
        Node::Fn(Func::Heaviside, args) if args.len() == 1 => (args[0].clone(), int(1)),
        Node::Mul(fs) => {
            let Some(pos) = fs
                .iter()
                .position(|x| matches!(x.node(), Node::Fn(Func::Heaviside, _)) && !free_of(x, t))
            else {
                return Ok(None);
            };
            let Node::Fn(Func::Heaviside, args) = fs[pos].node() else {
                return Ok(None);
            };
            if args.len() != 1 {
                return Ok(None);
            }
            let rest: Vec<Expr> = fs
                .iter()
                .enumerate()
                .filter(|&(i, _)| i != pos)
                .map(|(_, x)| x.clone())
                .collect();
            let g = if rest.is_empty() {
                int(1)
            } else {
                try_mul_all(&rest, lim)?
            };
            (args[0].clone(), g)
        }
        _ => return Ok(None),
    };

    let Some((c, d)) = as_affine(&arg, t, ctx)? else {
        return Ok(None);
    };
    // c*t + d = c*(t - a) where a = -d/c
    let a = simplify_fraction(&try_div(&try_mul(&int(-1), &d, lim)?, &c, lim)?, true, ctx)?;
    let se = Expr::sym(s);
    let te = Expr::sym(t);

    if is_provably_pos(&c, ctx) {
        // heaviside(t - a)
        if is_provably_nonpos(&a, ctx) {
            return laplace_inner(&g, t, s, ctx, next);
        }
        if is_provably_nonneg(&a, ctx) {
            let shifted = subst_sym(&g, t, &try_add(&te, &a, lim)?, ctx)?;
            let Some(lg) = laplace_inner(&shifted, t, s, ctx, next)? else {
                return Ok(None);
            };
            let exp_term = elem::exp(&try_mul_all(&[int(-1), a, se], lim)?, lim)?;
            return Ok(Some(try_mul(&exp_term, &lg, lim)?));
        }
        if is_not_provably_nonreal(&a, ctx) {
            let shifted = subst_sym(&g, t, &try_add(&te, &a, lim)?, ctx)?;
            if let (Some(l_neg), Some(lg)) = (
                laplace_inner(&g, t, s, ctx, next)?,
                laplace_inner(&shifted, t, s, ctx, next)?,
            ) {
                let exp_term = elem::exp(&try_mul_all(&[int(-1), a.clone(), se], lim)?, lim)?;
                let l_pos = try_mul(&exp_term, &lg, lim)?;
                return Ok(Some(piecewise::eval_piecewise(
                    &[Expr::rel(RelOp::Ge, &a, &int(0)), l_pos, l_neg],
                    ctx,
                )?));
            }
        }
        return Ok(None);
    }

    if is_provably_neg(&c, ctx) {
        // heaviside(a - t)
        if is_provably_nonpos(&a, ctx) {
            return Ok(Some(int(0)));
        }
        if is_provably_nonneg(&a, ctx) {
            let shifted = subst_sym(&g, t, &try_add(&te, &a, lim)?, ctx)?;
            if let (Some(l0), Some(la)) = (
                laplace_inner(&g, t, s, ctx, next)?,
                laplace_inner(&shifted, t, s, ctx, next)?,
            ) {
                let exp_term = elem::exp(&try_mul_all(&[int(-1), a, se], lim)?, lim)?;
                return Ok(Some(try_sub(&l0, &try_mul(&exp_term, &la, lim)?, lim)?));
            }
            // Fallback: definite integral on [0, a]
            let integrand = try_mul(
                &g,
                &elem::exp(&try_mul_all(&[int(-1), se, te], lim)?, lim)?,
                lim,
            )?;
            let res = integrate::definite(&integrand, t, &int(0), &a, false, ctx)?;
            if !contains_named(&res, "int") && !has_non_finite(&res) {
                return Ok(Some(res));
            }
        } else if is_not_provably_nonreal(&a, ctx) {
            let shifted = subst_sym(&g, t, &try_add(&te, &a, lim)?, ctx)?;
            if let (Some(l0), Some(la)) = (
                laplace_inner(&g, t, s, ctx, next)?,
                laplace_inner(&shifted, t, s, ctx, next)?,
            ) {
                let exp_term = elem::exp(&try_mul_all(&[int(-1), a.clone(), se], lim)?, lim)?;
                let l_pos = try_sub(&l0, &try_mul(&exp_term, &la, lim)?, lim)?;
                return Ok(Some(piecewise::eval_piecewise(
                    &[Expr::rel(RelOp::Gt, &a, &int(0)), l_pos, int(0)],
                    ctx,
                )?));
            }
        }
    }
    Ok(None)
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

/// Extract linear exponential factor `exp(a*t + b)`, `exp(a*t + b)^k`, or `base^(a*t + b)` from `e`.
fn as_linear_exp(e: &Expr, t: &str, ctx: &Context) -> R<Option<(Expr, Expr)>> {
    let lim = &ctx.limits;
    match e.node() {
        Node::Fn(Func::Exp, args) if args.len() == 1 => as_affine(&args[0], t, ctx),
        Node::Pow(base, exp) if free_of(exp, t) => {
            if let Node::Fn(Func::Exp, args) = base.node()
                && args.len() == 1
                && can_combine_exp_pow(&args[0], exp, t, ctx)
                && let Some((a, b)) = as_affine(&args[0], t, ctx)?
            {
                return Ok(Some((try_mul(&a, exp, lim)?, try_mul(&b, exp, lim)?)));
            }
            Ok(None)
        }
        Node::Pow(base, exp) if free_of(base, t) && !free_of(exp, t) => {
            if let Some((a, b)) = as_affine(exp, t, ctx)? {
                let lb = elem::log_ctx(base, ctx)?;
                return Ok(Some((try_mul(&a, &lb, lim)?, try_mul(&b, &lb, lim)?)));
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}

/// Exponential & frequency-shift rule: `exp(a*t + b) * g(t) -> exp(b) * L(g)(s - a)`.
fn laplace_exp_shift(f: &Expr, t: &str, s: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    let se = Expr::sym(s);

    // Standalone exp(a*t + b) or c^(a*t + b)
    if let Some((a, b)) = as_linear_exp(f, t, ctx)? {
        let num = elem::exp(&b, lim)?;
        let den = try_sub(&se, &a, lim)?;
        return Ok(Some(try_div(&num, &den, lim)?));
    }

    // Product containing one or more linear exp factors
    let Node::Mul(fs) = f.node() else {
        return Ok(None);
    };
    let mut a_sum = Vec::new();
    let mut b_sum = Vec::new();
    let mut rest = Vec::new();
    for factor in fs {
        if let Some((a, b)) = as_linear_exp(factor, t, ctx)? {
            a_sum.push(a);
            b_sum.push(b);
        } else {
            rest.push(factor.clone());
        }
    }
    if a_sum.is_empty() {
        return Ok(None);
    }
    let a = try_add_all(&a_sum, lim)?;
    let b = try_add_all(&b_sum, lim)?;
    let eb = elem::exp(&b, lim)?;
    if rest.is_empty() {
        let den = try_sub(&se, &a, lim)?;
        return Ok(Some(try_div(&eb, &den, lim)?));
    }
    let g = try_mul_all(&rest, lim)?;
    if a.is_zero() {
        return match laplace_inner(&g, t, s, ctx, next)? {
            Some(r) => Ok(Some(try_mul(&eb, &r, lim)?)),
            None => Ok(None),
        };
    }
    // Transform g(t) into a fresh s-variable, then substitute s_new -> s - a
    let dummy = fresh_sym("s", &[&g, &a, &se], &[t, s]);
    let Some(lg) = laplace_inner(&g, t, &dummy, ctx, next)? else {
        return Ok(None);
    };
    let shifted_s = try_sub(&se, &a, lim)?;
    let shifted = subst_sym(&lg, &dummy, &shifted_s, ctx)?;
    Ok(Some(try_mul(&eb, &shifted, lim)?))
}

/// Powers of `t`: `t -> 1/s^2`, `t^n -> n!/s^(n+1)`, `t^a -> gamma(a + 1)/s^(a + 1)`.
fn laplace_power_of_t(f: &Expr, t: &str, s: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let se = Expr::sym(s);
    if matches!(f.node(), Node::Sym(n) if &**n == t) {
        return Ok(Some(try_div(&int(1), &try_pow(&se, &int(2), lim)?, lim)?));
    }
    let Node::Pow(base, exp) = f.node() else {
        return Ok(None);
    };
    if !matches!(base.node(), Node::Sym(n) if &**n == t) || !free_of(exp, t) {
        return Ok(None);
    }
    // Check if exp <= -1 (diverges)
    let exp_p1 = try_add(exp, &int(1), lim)?;
    if is_provably_nonpos(&exp_p1, ctx) {
        return Ok(None);
    }
    if let Some(n) = as_nonneg_u64(exp) {
        if n > 1000 {
            return Ok(None);
        }
        let fact = elem::factorial(exp, ctx)?;
        let den = try_pow(&se, &int(n as i64 + 1), lim)?;
        return Ok(Some(try_div(&fact, &den, lim)?));
    }
    let gam = elem::gamma(&exp_p1, ctx)?;
    let den = try_pow(&se, &exp_p1, lim)?;
    Ok(Some(try_div(&gam, &den, lim)?))
}

/// Direct elementary & special function table:
/// - `sin(w*t + phi)`, `cos(w*t + phi)`, `sinh(a*t + phi)`, `cosh(a*t + phi)`
/// - `erf(a*t)`, `erfc(a*t)`, `erf(a*sqrt(t))`, `erfc(a/(2*sqrt(t)))`
/// - `exp(-c/t) / t^(3/2)` and `exp(-c/t) / sqrt(t)` (inverse-Laplace round-trip pairs)
fn laplace_elementary_or_special(f: &Expr, t: &str, s: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let se = Expr::sym(s);
    let s2 = try_pow(&se, &int(2), lim)?;

    match f.node() {
        Node::Fn(Func::Sin, args) if args.len() == 1 => {
            if let Some((w, phi)) = as_affine(&args[0], t, ctx)? {
                let w2 = try_pow(&w, &int(2), lim)?;
                let den = try_add(&s2, &w2, lim)?;
                let num = if phi.is_zero() {
                    w
                } else {
                    let c = elem::trig(Func::Cos, &phi, lim)?;
                    let sn = elem::trig(Func::Sin, &phi, lim)?;
                    try_add(&try_mul(&w, &c, lim)?, &try_mul(&se, &sn, lim)?, lim)?
                };
                return Ok(Some(try_div(&num, &den, lim)?));
            }
        }
        Node::Fn(Func::Cos, args) if args.len() == 1 => {
            if let Some((w, phi)) = as_affine(&args[0], t, ctx)? {
                let w2 = try_pow(&w, &int(2), lim)?;
                let den = try_add(&s2, &w2, lim)?;
                let num = if phi.is_zero() {
                    se
                } else {
                    let c = elem::trig(Func::Cos, &phi, lim)?;
                    let sn = elem::trig(Func::Sin, &phi, lim)?;
                    try_sub(&try_mul(&se, &c, lim)?, &try_mul(&w, &sn, lim)?, lim)?
                };
                return Ok(Some(try_div(&num, &den, lim)?));
            }
        }
        Node::Fn(Func::Sinh, args) if args.len() == 1 => {
            if let Some((a, phi)) = as_affine(&args[0], t, ctx)? {
                let a2 = try_pow(&a, &int(2), lim)?;
                let den = try_sub(&s2, &a2, lim)?;
                let num = if phi.is_zero() {
                    a
                } else {
                    let c = elem::hyp(Func::Cosh, &phi, lim)?;
                    let sn = elem::hyp(Func::Sinh, &phi, lim)?;
                    try_add(&try_mul(&a, &c, lim)?, &try_mul(&se, &sn, lim)?, lim)?
                };
                return Ok(Some(try_div(&num, &den, lim)?));
            }
        }
        Node::Fn(Func::Cosh, args) if args.len() == 1 => {
            if let Some((a, phi)) = as_affine(&args[0], t, ctx)? {
                let a2 = try_pow(&a, &int(2), lim)?;
                let den = try_sub(&s2, &a2, lim)?;
                let num = if phi.is_zero() {
                    se
                } else {
                    let c = elem::hyp(Func::Cosh, &phi, lim)?;
                    let sn = elem::hyp(Func::Sinh, &phi, lim)?;
                    try_add(&try_mul(&se, &c, lim)?, &try_mul(&a, &sn, lim)?, lim)?
                };
                return Ok(Some(try_div(&num, &den, lim)?));
            }
        }
        Node::Fn(Func::Erf, args) if args.len() == 1 => {
            // erf(a*t) -> sign(a) * exp(s^2/(4*a^2)) * erfc(s/(2*|a|)) / s (conditional if sign unknown)
            if let Some((a, b)) = as_affine(&args[0], t, ctx)?
                && b.is_zero()
            {
                let build_erf = |sign: i64, ap: &Expr| -> R<Expr> {
                    let four_a2 = try_mul(&int(4), &try_pow(ap, &int(2), lim)?, lim)?;
                    let exp_arg = try_div(&s2, &four_a2, lim)?;
                    let erfc_arg = try_div(&se, &try_mul(&int(2), ap, lim)?, lim)?;
                    let num = try_mul_all(
                        &[
                            int(sign),
                            elem::exp(&exp_arg, lim)?,
                            specfn::eval_erfc(&erfc_arg, ctx)?,
                        ],
                        lim,
                    )?;
                    try_div(&num, &se, lim)
                };
                if is_provably_pos(&a, ctx) {
                    return Ok(Some(build_erf(1, &a)?));
                }
                if is_provably_neg(&a, ctx) {
                    let neg_a = try_mul(&int(-1), &a, lim)?;
                    return Ok(Some(build_erf(-1, &neg_a)?));
                }
                if is_not_provably_nonreal(&a, ctx) {
                    let pos_val = build_erf(1, &a)?;
                    let neg_a = try_mul(&int(-1), &a, lim)?;
                    let neg_val = build_erf(-1, &neg_a)?;
                    return Ok(Some(piecewise::eval_piecewise(
                        &[
                            Expr::rel(RelOp::Gt, &a, &int(0)),
                            pos_val,
                            Expr::rel(RelOp::Lt, &a, &int(0)),
                            neg_val,
                            Expr::rel(RelOp::Eq, &a, &int(0)),
                            int(0),
                        ],
                        ctx,
                    )?));
                }
                return Ok(None);
            }
            // erf(a*sqrt(t)) -> a / (s * sqrt(s + a^2))
            if let Some(a) = as_coeff_times_t_pow(&args[0], t, rat(1, 2), ctx)? {
                let a2 = try_pow(&a, &int(2), lim)?;
                let root = elem::sqrt_ctx(&try_add(&se, &a2, lim)?, ctx)?;
                return Ok(Some(try_div(&a, &try_mul(&se, &root, lim)?, lim)?));
            }
        }
        Node::Fn(Func::Erfc, args) if args.len() == 1 => {
            // erfc(a*t) -> 1/s - L(erf(a*t))
            if let Some((_a, b)) = as_affine(&args[0], t, ctx)?
                && b.is_zero()
            {
                let erf_e = Expr::func(Func::Erf, vec![args[0].clone()]);
                if let Some(le) = laplace_elementary_or_special(&erf_e, t, s, ctx)? {
                    let inv_s = try_div(&int(1), &se, lim)?;
                    if let Node::Fn(Func::Piecewise, pw_args) = le.node() {
                        let (branches, otherwise) = piecewise::split_piecewise(pw_args);
                        let mut out_args = Vec::with_capacity(pw_args.len());
                        for (c, v) in branches {
                            out_args.push(c);
                            out_args.push(try_sub(&inv_s, &v, lim)?);
                        }
                        if let Some(ow) = otherwise {
                            out_args.push(try_sub(&inv_s, &ow, lim)?);
                        }
                        return Ok(Some(piecewise::eval_piecewise(&out_args, ctx)?));
                    }
                    return Ok(Some(try_sub(&inv_s, &le, lim)?));
                }
            }
            // erfc(c / sqrt(t)) -> exp(-2*c*sqrt(s)) / s  (for c > 0 or generic)
            if let Some(c) = as_coeff_times_t_pow(&args[0], t, rat(-1, 2), ctx)?
                && is_pos_or_generic(&c, ctx)
            {
                let two_c = try_mul(&int(2), &c, lim)?;
                let sqrt_s = elem::sqrt_ctx(&se, ctx)?;
                let ex = elem::exp(&try_mul_all(&[int(-1), two_c, sqrt_s], lim)?, lim)?;
                return Ok(Some(try_div(&ex, &se, lim)?));
            }
        }
        // exp(-c / t) * t^(-3/2) or exp(-c / t) * t^(-1/2)
        Node::Mul(fs) => {
            if let Some(r) = laplace_diffusion_kernel(fs, t, s, ctx)? {
                return Ok(Some(r));
            }
        }
        _ => {}
    }
    Ok(None)
}

/// Match `e == c * t^target_exp` where `c` is free of `t`.
fn as_coeff_times_t_pow(e: &Expr, t: &str, target_exp: Expr, ctx: &Context) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let te = Expr::sym(t);
    let tp = try_pow(&te, &target_exp, lim)?;
    let q = simplify_fraction(&try_div(e, &tp, lim)?, true, ctx)?;
    if free_of(&q, t) && !q.is_zero() {
        return Ok(Some(q));
    }
    Ok(None)
}

/// Match `exp(-c/t) * t^(-3/2)` -> `sqrt(pi/c) * exp(-2*sqrt(c*s))`
/// and `exp(-c/t) * t^(-1/2)` -> `sqrt(pi/s) * exp(-2*sqrt(c*s))` for `c > 0`.
fn laplace_diffusion_kernel(fs: &[Expr], t: &str, s: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    if fs.len() != 2 {
        return Ok(None);
    }
    let (exp_idx, pow_idx) = if matches!(fs[0].node(), Node::Fn(Func::Exp, _)) {
        (0, 1)
    } else if matches!(fs[1].node(), Node::Fn(Func::Exp, _)) {
        (1, 0)
    } else {
        return Ok(None);
    };
    let Node::Fn(Func::Exp, eargs) = fs[exp_idx].node() else {
        return Ok(None);
    };
    if eargs.len() != 1 {
        return Ok(None);
    }
    // Check eargs[0] == -c / t
    let Some(neg_c) = as_coeff_times_t_pow(&eargs[0], t, int(-1), ctx)? else {
        return Ok(None);
    };
    let c = try_mul(&int(-1), &neg_c, lim)?;
    if !is_pos_or_generic(&c, ctx) {
        return Ok(None);
    }
    let Node::Pow(base, exp) = fs[pow_idx].node() else {
        return Ok(None);
    };
    let (scale_c, b_const) = match as_affine(base, t, ctx)? {
        Some((a_c, b_c)) if b_c.is_zero() => (a_c, b_c),
        _ => return Ok(None),
    };
    let _ = b_const;
    let se = Expr::sym(s);
    let sqrt_c = principal_sqrt(&c, ctx)?;
    let sqrt_s = elem::sqrt_ctx(&se, ctx)?;
    let two_sqrt_cs = try_mul_all(&[int(2), sqrt_c.clone(), sqrt_s.clone()], lim)?;
    let ex = elem::exp(&try_mul(&int(-1), &two_sqrt_cs, lim)?, lim)?;
    let sqrt_pi = elem::sqrt_ctx(&Expr::pi(), ctx)?;
    let scale_factor = if scale_c.is_one() {
        int(1)
    } else {
        try_pow(&scale_c, exp, lim)?
    };
    if *exp == rat(-3, 2) {
        // L{exp(-c/t) / (scale_c*t)^(3/2)} = scale_c^(-3/2) * sqrt(pi) / sqrt(c) * exp(-2*sqrt(c)*sqrt(s))
        let pref = try_div(&sqrt_pi, &sqrt_c, lim)?;
        return Ok(Some(try_mul_all(&[scale_factor, pref, ex], lim)?));
    }
    if *exp == rat(-1, 2) {
        // L{exp(-c/t) / sqrt(scale_c*t)} = scale_c^(-1/2) * sqrt(pi) / sqrt(s) * exp(-2*sqrt(c)*sqrt(s))
        let pref = try_div(&sqrt_pi, &sqrt_s, lim)?;
        return Ok(Some(try_mul_all(&[scale_factor, pref, ex], lim)?));
    }
    Ok(None)
}

/// Linearize powers and products of `sin`/`cos`/`sinh`/`cosh` (with linear arguments in `t`)
/// into a linear combination of single trig / exp terms without introducing `i`.
fn linearize_trig_hyp(e: &Expr, t: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    // Collect factors (unfolding integer powers of sin/cos/sinh/cosh)
    enum Kind {
        Sin(Expr),
        Cos(Expr),
        Sinh(Expr),
        Cosh(Expr),
    }
    let mut trig_items: Vec<Kind> = Vec::new();
    let mut other: Vec<Expr> = Vec::new();

    let raw_factors: Vec<Expr> = match e.node() {
        Node::Mul(fs) => fs.clone(),
        Node::Pow(..) => vec![e.clone()],
        _ => return Ok(None),
    };

    for fac in raw_factors {
        let (base, pow_n) = match fac.node() {
            Node::Pow(b, p) => match as_pos_u64(p) {
                Some(n) if n <= 12 => (b.clone(), n),
                _ => {
                    other.push(fac);
                    continue;
                }
            },
            _ => (fac.clone(), 1),
        };
        let kind = match base.node() {
            Node::Fn(Func::Sin, a) if a.len() == 1 && !free_of(&a[0], t) => {
                as_affine(&a[0], t, ctx)?.map(|_| Kind::Sin(a[0].clone()))
            }
            Node::Fn(Func::Cos, a) if a.len() == 1 && !free_of(&a[0], t) => {
                as_affine(&a[0], t, ctx)?.map(|_| Kind::Cos(a[0].clone()))
            }
            Node::Fn(Func::Sinh, a) if a.len() == 1 && !free_of(&a[0], t) => {
                as_affine(&a[0], t, ctx)?.map(|_| Kind::Sinh(a[0].clone()))
            }
            Node::Fn(Func::Cosh, a) if a.len() == 1 && !free_of(&a[0], t) => {
                as_affine(&a[0], t, ctx)?.map(|_| Kind::Cosh(a[0].clone()))
            }
            _ => None,
        };
        match kind {
            Some(k) => {
                for _ in 0..pow_n {
                    match &k {
                        Kind::Sin(u) => trig_items.push(Kind::Sin(u.clone())),
                        Kind::Cos(u) => trig_items.push(Kind::Cos(u.clone())),
                        Kind::Sinh(u) => trig_items.push(Kind::Sinh(u.clone())),
                        Kind::Cosh(u) => trig_items.push(Kind::Cosh(u.clone())),
                    }
                }
            }
            None => other.push(fac),
        }
    }

    // Need at least 2 trig/hyp factors (e.g., sin^2 or sin*cos or sinh*sin) to linearize
    if trig_items.len() < 2 {
        return Ok(None);
    }

    // Separate circular (sin/cos) from hyperbolic (sinh/cosh)
    let mut circ: Vec<(bool, Expr)> = Vec::new(); // (is_sin, arg)
    let mut hyp_exps: Vec<Expr> = Vec::new();
    for item in trig_items {
        match item {
            Kind::Sin(u) => circ.push((true, u)),
            Kind::Cos(u) => circ.push((false, u)),
            Kind::Sinh(u) => {
                let ep = elem::exp(&u, lim)?;
                let em = elem::exp(&try_mul(&int(-1), &u, lim)?, lim)?;
                hyp_exps.push(try_div(&try_sub(&ep, &em, lim)?, &int(2), lim)?);
            }
            Kind::Cosh(u) => {
                let ep = elem::exp(&u, lim)?;
                let em = elem::exp(&try_mul(&int(-1), &u, lim)?, lim)?;
                hyp_exps.push(try_div(&try_add(&ep, &em, lim)?, &int(2), lim)?);
            }
        }
    }

    // Reduce circular products iteratively via product-to-sum:
    // represent sum as Vec<(coeff, Option<(is_sin, arg)>)>
    let mut acc: Vec<(Expr, Option<(bool, Expr)>)> = vec![(int(1), None)];
    for (is_sin_b, b) in circ {
        let mut next_acc = Vec::with_capacity(acc.len() * 2);
        for (c, cur) in acc {
            match cur {
                None => next_acc.push((c, Some((is_sin_b, b.clone())))),
                Some((is_sin_a, a)) => {
                    let half_c = try_div(&c, &int(2), lim)?;
                    let apb = try_add(&a, &b, lim)?;
                    let amb = try_sub(&a, &b, lim)?;
                    match (is_sin_a, is_sin_b) {
                        (true, true) => {
                            // sin(a)*sin(b) = (cos(a - b) - cos(a + b))/2
                            next_acc.push((half_c.clone(), Some((false, amb))));
                            next_acc.push((try_mul(&int(-1), &half_c, lim)?, Some((false, apb))));
                        }
                        (false, false) => {
                            // cos(a)*cos(b) = (cos(a - b) + cos(a + b))/2
                            next_acc.push((half_c.clone(), Some((false, amb))));
                            next_acc.push((half_c, Some((false, apb))));
                        }
                        (true, false) => {
                            // sin(a)*cos(b) = (sin(a + b) + sin(a - b))/2
                            next_acc.push((half_c.clone(), Some((true, apb))));
                            next_acc.push((half_c, Some((true, amb))));
                        }
                        (false, true) => {
                            // cos(a)*sin(b) = (sin(a + b) - sin(a - b))/2
                            next_acc.push((half_c.clone(), Some((true, apb))));
                            next_acc.push((try_mul(&int(-1), &half_c, lim)?, Some((true, amb))));
                        }
                    }
                }
            }
        }
        acc = next_acc;
        if acc.len() > 256 {
            return Ok(None);
        }
    }

    let mut sum_terms = Vec::with_capacity(acc.len());
    for (c, trig) in acc {
        let piece = match trig {
            None => c,
            Some((true, u)) => try_mul(&c, &elem::trig(Func::Sin, &u, lim)?, lim)?,
            Some((false, u)) => try_mul(&c, &elem::trig(Func::Cos, &u, lim)?, lim)?,
        };
        sum_terms.push(piece);
    }
    let mut result = try_add_all(&sum_terms, lim)?;
    for h in hyp_exps {
        result = try_mul(&result, &h, lim)?;
    }
    for o in other {
        result = try_mul(&result, &o, lim)?;
    }
    let expanded = expand_expr(
        &result,
        ExpandOpts {
            arithmetic_only: true,
            ignore_analytic: false,
        },
        ctx,
    )?;
    Ok(Some(expanded))
}

/// `t`-multiplication rule: `t^n * g(t) -> (-1)^n * diff(L(g)(s), s, n)`.
fn laplace_t_mul(f: &Expr, t: &str, s: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    let Node::Mul(fs) = f.node() else {
        return Ok(None);
    };
    let mut n_total: u64 = 0;
    let mut rest = Vec::with_capacity(fs.len());
    for fac in fs {
        if matches!(fac.node(), Node::Sym(nm) if &**nm == t) {
            n_total = n_total.saturating_add(1);
        } else if let Node::Pow(b, p) = fac.node()
            && matches!(b.node(), Node::Sym(nm) if &**nm == t)
            && let Some(k) = as_pos_u64(p)
        {
            n_total = n_total.saturating_add(k);
        } else {
            rest.push(fac.clone());
        }
    }
    if n_total == 0 || n_total > MAX_TMUL_ORDER || rest.is_empty() {
        return Ok(None);
    }
    let g = try_mul_all(&rest, lim)?;
    let Some(lg) = laplace_inner(&g, t, s, ctx, next)? else {
        return Ok(None);
    };
    if contains_named(&lg, "laplace") {
        return Ok(None);
    }
    let d = derivative_n(&lg, s, n_total, ctx)?;
    let signed = if n_total.is_multiple_of(2) {
        d
    } else {
        try_mul(&int(-1), &d, lim)?
    };
    Ok(Some(simplify_fraction(&signed, true, ctx)?))
}

fn has_inv_t_factor(e: &Expr, t: &str) -> bool {
    let is_inv_t = |x: &Expr| {
        matches!(
            x.node(),
            Node::Pow(b, p)
                if matches!(b.node(), Node::Sym(nm) if &**nm == t)
                    && p.as_number().is_some_and(|n| n.is_minus_one())
        )
    };
    if is_inv_t(e) {
        return true;
    }
    if let Node::Mul(fs) = e.node() {
        return fs.iter().any(is_inv_t);
    }
    false
}

/// `t`-division rule: `g(t) / t -> int(L(g)(u), u, s, Inf)`.
fn laplace_t_div(f: &Expr, t: &str, s: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    if !has_inv_t_factor(f, t) {
        return Ok(None);
    }
    let g = try_mul(f, &Expr::sym(t), lim)?;
    if has_inv_t_factor(&g, t) {
        return Ok(None);
    }
    laplace_g_over_t(&g, t, s, ctx, next)
}

fn laplace_g_over_t(g: &Expr, t: &str, s: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    let se = Expr::sym(s);
    // Check g(0) == 0 for convergence
    let g0 = tidy(&subst_sym(g, t, &int(0), ctx)?, ctx)?;
    if !g0.is_zero() {
        return Ok(None);
    }

    // Fast exact table entries for classic g(t)/t
    match g.node() {
        // sin(a*t) / t -> atan(a/s)
        Node::Fn(Func::Sin, args) if args.len() == 1 => {
            if let Some((a, b)) = as_affine(&args[0], t, ctx)?
                && b.is_zero()
            {
                return Ok(Some(elem::inv_trig(
                    Func::Atan,
                    &try_div(&a, &se, lim)?,
                    lim,
                )?));
            }
        }
        // sinh(a*t) / t -> log((s + a)/(s - a)) / 2
        Node::Fn(Func::Sinh, args) if args.len() == 1 => {
            if let Some((a, b)) = as_affine(&args[0], t, ctx)?
                && b.is_zero()
            {
                let ratio = try_div(&try_add(&se, &a, lim)?, &try_sub(&se, &a, lim)?, lim)?;
                return Ok(Some(try_div(&elem::log_ctx(&ratio, ctx)?, &int(2), lim)?));
            }
        }
        // (1 - cos(a*t)) / t, (cosh(a*t) - 1) / t, (exp(-b*t) - exp(-a*t)) / t, (1 - exp(-a*t)) / t
        Node::Add(terms) if terms.len() == 2 => {
            if let Some(r) = laplace_two_term_over_t(&terms[0], &terms[1], t, s, ctx)? {
                return Ok(Some(r));
            }
        }
        _ => {}
    }

    // General rule: int(L(g)(u), u, s, Inf)
    let u = fresh_sym("u", &[g, &se], &[t, s]);
    let Some(lg) = laplace_inner(g, t, &u, ctx, next)? else {
        return Ok(None);
    };
    if contains_named(&lg, "laplace") {
        return Ok(None);
    }
    let mut sub_ctx = ctx.clone();
    let _ = assume::assume_type(&se, "positive", true, &mut sub_ctx);
    let _ = assume::assume_type(&Expr::sym(&u), "positive", true, &mut sub_ctx);
    let res = integrate::definite(&lg, &u, &se, &Expr::inf(), false, &sub_ctx)?;
    if contains_named(&res, "int") || has_non_finite(&res) {
        return Ok(None);
    }
    Ok(Some(res))
}

/// Match classic 2-term `g(t)/t` numerators:
/// - `c * (exp(p*t) - exp(q*t)) / t` -> `c * log((s - q)/(s - p))`
/// - `c * (1 - cos(w*t)) / t` -> `c * log((s^2 + w^2)/s^2) / 2`
/// - `c * (cosh(w*t) - 1) / t` -> `c * log(s^2/(s^2 - w^2)) / 2`
fn laplace_two_term_over_t(t1: &Expr, t2: &Expr, t: &str, s: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let se = Expr::sym(s);
    let s2 = try_pow(&se, &int(2), lim)?;

    // Helper: extract (coeff, exp_rate) where term = coeff * exp(rate * t) (with rate = 0 for constant)
    let as_c_exp = |e: &Expr| -> R<Option<(Expr, Expr)>> {
        if free_of(e, t) {
            return Ok(Some((e.clone(), int(0))));
        }
        if let Some((a, b)) = as_linear_exp(e, t, ctx)? {
            return Ok(Some((elem::exp(&b, lim)?, a)));
        }
        if let Node::Mul(fs) = e.node() {
            let (cs, ds): (Vec<Expr>, Vec<Expr>) = fs.iter().cloned().partition(|x| free_of(x, t));
            if ds.len() == 1
                && let Some((a, b)) = as_linear_exp(&ds[0], t, ctx)?
            {
                let c = try_mul(&try_mul_all(&cs, lim)?, &elem::exp(&b, lim)?, lim)?;
                return Ok(Some((c, a)));
            }
        }
        Ok(None)
    };
    if let (Some((c1, p1)), Some((c2, p2))) = (as_c_exp(t1)?, as_c_exp(t2)?)
        && try_add(&c1, &c2, lim)?.is_zero()
    {
        // c1 * (exp(p1*t) - exp(p2*t)) / t -> c1 * log((s - p2)/(s - p1))
        let ratio = try_div(&try_sub(&se, &p2, lim)?, &try_sub(&se, &p1, lim)?, lim)?;
        return Ok(Some(try_mul(&c1, &elem::log_ctx(&ratio, ctx)?, lim)?));
    }

    // Check c * (1 - cos(w*t)) or c * (cos(w*t) - 1) and cosh variants
    let match_const_trig = |cst: &Expr, tr: &Expr| -> O {
        if !free_of(cst, t) {
            return Ok(None);
        }
        let (ct, func_opt): (Expr, Option<(Func, Expr)>) = match tr.node() {
            Node::Fn(f @ (Func::Cos | Func::Cosh), args) if args.len() == 1 => {
                (int(1), Some((f.clone(), args[0].clone())))
            }
            Node::Mul(fs) => {
                let (cs, ds): (Vec<Expr>, Vec<Expr>) =
                    fs.iter().cloned().partition(|x| free_of(x, t));
                if ds.len() == 1
                    && let Node::Fn(f @ (Func::Cos | Func::Cosh), args) = ds[0].node()
                    && args.len() == 1
                {
                    (try_mul_all(&cs, lim)?, Some((f.clone(), args[0].clone())))
                } else {
                    (int(1), None)
                }
            }
            _ => (int(1), None),
        };
        let Some((func, arg)) = func_opt else {
            return Ok(None);
        };
        if !try_add(cst, &ct, lim)?.is_zero() {
            return Ok(None);
        }
        let Some((w, b)) = as_affine(&arg, t, ctx)? else {
            return Ok(None);
        };
        if !b.is_zero() {
            return Ok(None);
        }
        let w2 = try_pow(&w, &int(2), lim)?;
        if func == Func::Cos {
            // cst * (1 - cos(w*t)) / t -> cst * log((s^2 + w^2)/s^2) / 2
            let ratio = try_div(&try_add(&s2, &w2, lim)?, &s2, lim)?;
            return Ok(Some(try_div(
                &try_mul(cst, &elem::log_ctx(&ratio, ctx)?, lim)?,
                &int(2),
                lim,
            )?));
        }
        // cst * (1 - cosh(w*t)) / t -> cst * log((s^2 - w^2)/s^2) / 2
        let ratio = try_div(&try_sub(&s2, &w2, lim)?, &s2, lim)?;
        Ok(Some(try_div(
            &try_mul(cst, &elem::log_ctx(&ratio, ctx)?, lim)?,
            &int(2),
            lim,
        )?))
    };

    if let Some(r) = match_const_trig(t1, t2)? {
        return Ok(Some(r));
    }
    match_const_trig(t2, t1)
}

fn should_expand_for_laplace(f: &Expr, t: &str) -> bool {
    match f.node() {
        Node::Pow(base, exp) => {
            !free_of(base, t)
                && matches!(base.node(), Node::Add(_) | Node::Mul(_))
                && as_pos_u64(exp).is_some_and(|n| (2..=20).contains(&n))
        }
        Node::Mul(fs) => fs
            .iter()
            .any(|x| matches!(x.node(), Node::Add(_)) && !free_of(x, t)),
        _ => false,
    }
}

/// Scaling rule: `g(a*t) -> L(g)(s/a)/a` for provably positive real `a != 1`.
fn laplace_scaling(f: &Expr, t: &str, s: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    // Match single-arg function `F(a*t)` with `a` provably positive real and `a != 1`
    let Node::Fn(func, args) = f.node() else {
        return Ok(None);
    };
    if args.len() != 1 || matches!(func, Func::Named(n) if &**n == "laplace" || &**n == "ilaplace")
    {
        return Ok(None);
    }
    let Some((a, b)) = as_affine(&args[0], t, ctx)? else {
        return Ok(None);
    };
    if !b.is_zero() || a.is_one() || !is_provably_pos(&a, ctx) {
        return Ok(None);
    }
    let te = Expr::sym(t);
    let se = Expr::sym(s);
    let scaled_f = Expr::func(func.clone(), vec![te]);
    let s_over_a = try_div(&se, &a, lim)?;
    if matches!(func, Func::Named(_)) {
        // Unknown function f(a*t) -> laplace(f(t), t, s/a) / a
        let lf = uneval_laplace(&scaled_f, t, &s_over_a);
        return Ok(Some(try_div(&lf, &a, lim)?));
    }
    let dummy = fresh_sym("s", &[&scaled_f, &a, &se], &[t, s]);
    let Some(lg) = laplace_inner(&scaled_f, t, &dummy, ctx, next)? else {
        return Ok(None);
    };
    let sub = subst_sym(&lg, &dummy, &s_over_a, ctx)?;
    Ok(Some(try_div(&sub, &a, lim)?))
}

/// Definite integral fallback: `int(f * exp(-s*t), t, 0, Inf)` with `s > 0`.
fn laplace_definite_fallback(f: &Expr, t: &str, s: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let se = Expr::sym(s);
    let te = Expr::sym(t);
    let integrand = try_mul(
        f,
        &elem::exp(&try_mul_all(&[int(-1), se.clone(), te], lim)?, lim)?,
        lim,
    )?;
    let mut sub_ctx = ctx.clone();
    let _ = assume::assume_type(&se, "positive", true, &mut sub_ctx);
    let res = integrate::definite(&integrand, t, &int(0), &Expr::inf(), false, &sub_ctx)?;
    if contains_named(&res, "int") || has_non_finite(&res) {
        return Ok(None);
    }
    Ok(Some(res))
}

// ============================================================================
// Inverse Laplace transform: ilaplace_expr
// ============================================================================

/// Compute `ilaplace(F, s, trans)` for one scalar expression or equation.
pub fn ilaplace_expr(f: &Expr, s: &str, trans: &Expr, ctx: &Context) -> R<Expr> {
    ctx.check_cancel()?;
    match f.node() {
        Node::Rel(RelOp::Eq, a, b) => {
            let la = ilaplace_expr(a, s, trans, ctx)?;
            let lb = ilaplace_expr(b, s, trans, ctx)?;
            return Ok(Expr::rel(RelOp::Eq, &la, &lb));
        }
        Node::Rel(..) | Node::Logic(..) | Node::Bool(_) => {
            return Err(invalid(
                "Unable to compute inverse Laplace transform of a logical expression or inequality.",
            ));
        }
        _ => {}
    }

    let direct_sym = symbol_name(trans).filter(|t| t != s && free_of(f, t));
    if let Some(t_name) = direct_sym {
        let res = ilaplace_inner(f, s, &t_name, ctx, 0)?;
        return Ok(res.unwrap_or_else(|| uneval_ilaplace(f, s, trans)));
    }
    let dummy = fresh_sym("t", &[f, trans], &[s]);
    let res = ilaplace_inner(f, s, &dummy, ctx, 0)?;
    match res {
        Some(r) => subst_sym(&r, &dummy, trans, ctx),
        None => Ok(uneval_ilaplace(f, s, trans)),
    }
}

fn ilaplace_inner(f: &Expr, s: &str, t: &str, ctx: &Context, depth: usize) -> O {
    let lim = &ctx.limits;
    if depth > MAX_TRANSFORM_DEPTH.min(lim.max_depth) {
        return Ok(None);
    }
    ctx.check_cancel()?;

    if f.is_nan() {
        return Ok(Some(Expr::nan()));
    }
    if f.is_zero() {
        return Ok(Some(int(0)));
    }
    let te = Expr::sym(t);
    if free_of(f, s) {
        let d = piecewise::eval_dirac(std::slice::from_ref(&te), ctx)?;
        return Ok(Some(try_mul(f, &d, lim)?));
    }

    let next = depth + 1;

    // 1. Inverse of unevaluated laplace(g(v), v, s) -> g(t)
    if let Node::Fn(Func::Named(n), args) = f.node()
        && &**n == "laplace"
        && args.len() == 3
        && args[2] == Expr::sym(s)
        && let Some(v_name) = symbol_name(&args[1])
    {
        return Ok(Some(subst_sym(&args[0], &v_name, &te, ctx)?));
    }

    // 1b. Piecewise with s-free parameter conditions: invert each branch under its condition.
    if let Node::Fn(Func::Piecewise, pw_args) = f.node() {
        let (branches, otherwise) = piecewise::split_piecewise(pw_args);
        if branches.iter().all(|(c, _)| free_of(c, s)) {
            let mut inv_branches = Vec::with_capacity(branches.len());
            let mut all_ok = true;
            for (c, v) in &branches {
                let mut bctx = ctx.clone();
                let _ = assume::assume(c, true, &mut bctx);
                let Some(iv) = ilaplace_inner(v, s, t, &bctx, next)? else {
                    all_ok = false;
                    break;
                };
                inv_branches.push((c.clone(), iv));
            }
            let inv_ow = if all_ok {
                match &otherwise {
                    Some(ow) => match ilaplace_inner(ow, s, t, ctx, next)? {
                        Some(v) => Some(v),
                        None => {
                            all_ok = false;
                            None
                        }
                    },
                    None => None,
                }
            } else {
                None
            };
            if all_ok {
                // Collapse a total sign partition (x > 0, v; x < 0, v; x == 0, v(0)) back to v.
                if inv_ow.is_none()
                    && inv_branches.len() == 3
                    && let Node::Rel(RelOp::Gt, x1, z1) = inv_branches[0].0.node()
                    && z1.is_zero()
                    && let Some(x_name) = symbol_name(x1)
                    && let Node::Rel(RelOp::Lt, x2, z2) = inv_branches[1].0.node()
                    && x2 == x1
                    && z2.is_zero()
                    && let Node::Rel(RelOp::Eq, x3, z3) = inv_branches[2].0.node()
                    && x3 == x1
                    && z3.is_zero()
                    && inv_branches[0].1 == inv_branches[1].1
                    && subst_sym(&inv_branches[0].1, &x_name, &int(0), ctx)? == inv_branches[2].1
                {
                    return Ok(Some(inv_branches[0].1.clone()));
                }
                let mut out_args = Vec::with_capacity(pw_args.len());
                for (c, v) in inv_branches {
                    out_args.push(c);
                    out_args.push(v);
                }
                if let Some(ow) = inv_ow {
                    out_args.push(ow);
                }
                return Ok(Some(piecewise::eval_piecewise(&out_args, ctx)?));
            }
        }
    }

    // 2. Linearity over sums (with log-difference combining and rational fallback)
    if let Node::Add(terms) = f.node() {
        return ilaplace_add(f, terms, s, t, ctx, next);
    }

    // 3. Pull out s-free constant factors from products
    if let Node::Mul(fs) = f.node() {
        let (c_fs, dep_fs): (Vec<Expr>, Vec<Expr>) =
            fs.iter().cloned().partition(|x| free_of(x, s));
        if !c_fs.is_empty() {
            let c = try_mul_all(&c_fs, lim)?;
            let dep = try_mul_all(&dep_fs, lim)?;
            return match ilaplace_inner(&dep, s, t, ctx, next)? {
                Some(r) => Ok(Some(try_mul(&c, &r, lim)?)),
                None => Ok(None),
            };
        }
    }

    // 4. Exponential delay factors: exp(-a*s) * G(s)
    if let Some(r) = ilaplace_exp_delay(f, s, t, ctx, next)? {
        return Ok(Some(r));
    }

    // 5. Distribute numerator sums containing exp(-a*s) over denominator (e.g. (1 - exp(-2*s))/s)
    if let Some(r) = ilaplace_split_exp_numerator(f, s, t, ctx, next)? {
        return Ok(Some(r));
    }

    // 6. Rational functions in s (quorem + partfrac + linear/quadratic/repeated/higher poles)
    if let Some(r) = ilaplace_rational(f, s, t, ctx)? {
        return Ok(Some(r));
    }

    // 7. Non-rational table (1/s^a, 1/(s+b)^a, atan(a/s), log((s+a)/(s+b)), exp(-a*sqrt(s)), ...)
    if let Some(r) = ilaplace_nonrational(f, s, t, ctx, next)? {
        return Ok(Some(r));
    }

    // 8. Frequency shift & scaling: G(c*s + d) -> exp(-d*t/c)/c * g(t/c)
    if let Some(r) = ilaplace_freq_shift_scale(f, s, t, ctx, next)? {
        return Ok(Some(r));
    }

    // 9. Expand products with Add factors (e.g. (1/s + 1/(s+1)) * ...)
    if matches!(f.node(), Node::Mul(fs) if fs.iter().any(|x| matches!(x.node(), Node::Add(_)) && !free_of(x, s)))
    {
        let exp = expand_expr(f, ExpandOpts::default(), ctx)?;
        if exp != *f
            && exp.size() <= MAX_EXPAND_NODES
            && let Some(r) = ilaplace_inner(&exp, s, t, ctx, next)?
        {
            return Ok(Some(r));
        }
    }

    Ok(None)
}

fn ilaplace_add(f: &Expr, terms: &[Expr], s: &str, t: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    // Check if the sum is a log difference like `log(s + a) - log(s + b)`
    if let Some(r) = ilaplace_log_sum(terms, s, t, ctx, next)? {
        return Ok(Some(r));
    }

    let te = Expr::sym(t);
    let mut results = Vec::with_capacity(terms.len());
    let mut any_ok = false;
    let mut any_fail = false;
    for tm in terms {
        ctx.check_cancel()?;
        if let Some(r) = ilaplace_inner(tm, s, t, ctx, next)? {
            any_ok = true;
            results.push(r);
        } else {
            any_fail = true;
            results.push(uneval_ilaplace_with_const(tm, s, &te, lim)?);
        }
    }
    if !any_fail {
        return Ok(Some(try_add_all(&results, lim)?));
    }
    // If some terms failed, try combining as one rational function or simplified expression
    if let Some(r) = ilaplace_rational(f, s, t, ctx)? {
        return Ok(Some(r));
    }
    if any_ok {
        return Ok(Some(try_add_all(&results, lim)?));
    }
    Ok(None)
}

fn uneval_ilaplace_with_const(e: &Expr, s: &str, te: &Expr, lim: &crate::Limits) -> R<Expr> {
    if let Node::Mul(fs) = e.node() {
        let (c_fs, dep_fs): (Vec<Expr>, Vec<Expr>) =
            fs.iter().cloned().partition(|x| free_of(x, s));
        if !c_fs.is_empty() && !dep_fs.is_empty() {
            let c = try_mul_all(&c_fs, lim)?;
            let dep = try_mul_all(&dep_fs, lim)?;
            return try_mul(&c, &uneval_ilaplace(&dep, s, te), lim);
        }
    }
    Ok(uneval_ilaplace(e, s, te))
}

/// Handle `c1*log(P1(s)) + c2*log(P2(s)) + ...` when all terms are logs of polynomials in `s`
/// and the sum vanishes as `s -> Inf` -> use `-ilaplace(F'(s)) / t`.
fn ilaplace_log_sum(terms: &[Expr], s: &str, t: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    // Check that every term is `c * log(u(s))` with `c` free of `s`
    let mut weighted_deg = int(0);
    let mut log_lc_sum_ok = true;
    let mut parts: Vec<(Expr, Expr)> = Vec::with_capacity(terms.len());
    for tm in terms {
        let (c, arg) = match tm.node() {
            Node::Fn(Func::Log, a) if a.len() == 1 => (int(1), a[0].clone()),
            Node::Mul(fs) => {
                let (cs, ds): (Vec<Expr>, Vec<Expr>) =
                    fs.iter().cloned().partition(|x| free_of(x, s));
                if ds.len() == 1
                    && let Node::Fn(Func::Log, a) = ds[0].node()
                    && a.len() == 1
                {
                    (try_mul_all(&cs, lim)?, a[0].clone())
                } else {
                    return Ok(None);
                }
            }
            _ => return Ok(None),
        };
        let (num, den) = numden_expr(&arg, ctx)?;
        let (Some(nc), Some(dc)) = (coeffs_in(&num, s, ctx)?, coeffs_in(&den, s, ctx)?) else {
            return Ok(None);
        };
        let net_deg = (nc.len() as i64 - 1) - (dc.len() as i64 - 1);
        weighted_deg = try_add(&weighted_deg, &try_mul(&c, &int(net_deg), lim)?, lim)?;
        let lc_n = nc.last().cloned().unwrap_or_else(|| int(1));
        let lc_d = dc.last().cloned().unwrap_or_else(|| int(1));
        if simplify_fraction(&try_sub(&lc_n, &lc_d, lim)?, true, ctx)?.is_zero() {
            // leading coeff ratio is 1
        } else {
            log_lc_sum_ok = false;
        }
        parts.push((c, arg));
    }
    if !simplify_fraction(&weighted_deg, true, ctx)?.is_zero() || !log_lc_sum_ok {
        return Ok(None);
    }
    // Differentiate sum w.r.t. s -> rational function
    let mut deriv_terms = Vec::with_capacity(parts.len());
    for (c, arg) in &parts {
        let da = derivative(arg, s, ctx)?;
        deriv_terms.push(try_mul(c, &try_div(&da, arg, lim)?, lim)?);
    }
    let df = simplify_fraction(&try_add_all(&deriv_terms, lim)?, true, ctx)?;
    let Some(inv_df) = ilaplace_inner(&df, s, t, ctx, next)? else {
        return Ok(None);
    };
    let te = Expr::sym(t);
    Ok(Some(try_div(&try_mul(&int(-1), &inv_df, lim)?, &te, lim)?))
}

/// Exponential delay rule:
/// - `exp(-a*s)` (`a > 0`) -> `dirac(t - a)`
/// - `exp(-a*s) * G(s)` (`a > 0`) -> shift `dirac` terms by `t -> t - a`, multiply ordinary terms by `heaviside(t - a)`.
fn ilaplace_exp_delay(f: &Expr, s: &str, t: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    let te = Expr::sym(t);

    // Standalone exp(-a*s + b)
    if let Some((p, b)) = as_linear_exp(f, s, ctx)? {
        let a = try_mul(&int(-1), &p, lim)?;
        if !is_pos_or_generic(&a, ctx) {
            return Ok(None);
        }
        let eb = elem::exp(&b, lim)?;
        let d = piecewise::eval_dirac(&[try_sub(&te, &a, lim)?], ctx)?;
        return Ok(Some(try_mul(&eb, &d, lim)?));
    }

    let Node::Mul(fs) = f.node() else {
        return Ok(None);
    };
    let mut a_sum = Vec::new();
    let mut b_sum = Vec::new();
    let mut rest = Vec::new();
    for fac in fs {
        if let Some((p, b)) = as_linear_exp(fac, s, ctx)? {
            a_sum.push(try_mul(&int(-1), &p, lim)?);
            b_sum.push(b);
        } else {
            rest.push(fac.clone());
        }
    }
    if a_sum.is_empty() {
        return Ok(None);
    }
    let a = simplify_fraction(&try_add_all(&a_sum, lim)?, true, ctx)?;
    let b = try_add_all(&b_sum, lim)?;
    let eb = elem::exp(&b, lim)?;
    if a.is_zero() {
        if rest.is_empty() {
            let d = piecewise::eval_dirac(std::slice::from_ref(&te), ctx)?;
            return Ok(Some(try_mul(&eb, &d, lim)?));
        }
        let g = try_mul_all(&rest, lim)?;
        return match ilaplace_inner(&g, s, t, ctx, next)? {
            Some(r) => Ok(Some(try_mul(&eb, &r, lim)?)),
            None => Ok(None),
        };
    }
    if !is_pos_or_generic(&a, ctx) {
        return Ok(None);
    }
    let tma = try_sub(&te, &a, lim)?;
    if rest.is_empty() {
        let d = piecewise::eval_dirac(&[tma], ctx)?;
        return Ok(Some(try_mul(&eb, &d, lim)?));
    }
    let g_expr = try_mul_all(&rest, lim)?;
    let Some(gt) = ilaplace_inner(&g_expr, s, t, ctx, next)? else {
        return Ok(None);
    };
    if contains_named(&gt, "ilaplace") {
        return Ok(None);
    }
    // Shift gt by t -> t - a; ordinary terms get * heaviside(t - a), pure dirac terms do not.
    let shifted = apply_time_delay(&gt, t, &tma, ctx)?;
    Ok(Some(try_mul(&eb, &shifted, lim)?))
}

fn is_dirac_term(e: &Expr, t: &str) -> bool {
    match e.node() {
        Node::Fn(Func::Dirac, _) => !free_of(e, t),
        Node::Mul(fs) => fs
            .iter()
            .any(|x| matches!(x.node(), Node::Fn(Func::Dirac, _)) && !free_of(x, t)),
        _ => false,
    }
}

fn apply_time_delay(gt: &Expr, t: &str, tma: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let terms: Vec<Expr> = match gt.node() {
        Node::Add(v) => v.clone(),
        _ => vec![gt.clone()],
    };
    let mut dirac_parts = Vec::new();
    let mut ord_parts = Vec::new();
    for tm in terms {
        if is_dirac_term(&tm, t) {
            dirac_parts.push(subst_sym(&tm, t, tma, ctx)?);
        } else {
            ord_parts.push(tm);
        }
    }
    let mut out = dirac_parts;
    if !ord_parts.is_empty() {
        let ord = try_add_all(&ord_parts, lim)?;
        let ord_shifted = subst_sym(&ord, t, tma, ctx)?;
        let hv = piecewise::eval_heaviside(tma, ctx)?;
        out.push(try_mul(&ord_shifted, &hv, lim)?);
    }
    if out.is_empty() {
        return Ok(int(0));
    }
    try_add_all(&out, lim)
}

/// If `f` is `Add(...) * rest` (like `(1 - exp(-2*s)) / s`), distribute and recurse.
fn ilaplace_split_exp_numerator(f: &Expr, s: &str, t: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    let Node::Mul(fs) = f.node() else {
        return Ok(None);
    };
    let Some(add_pos) = fs.iter().position(|x| {
        if let Node::Add(ts) = x.node() {
            ts.iter().any(|tm| has_exp_in_var(tm, s))
        } else {
            false
        }
    }) else {
        return Ok(None);
    };
    let Node::Add(terms) = fs[add_pos].node() else {
        return Ok(None);
    };
    let rest: Vec<Expr> = fs
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != add_pos)
        .map(|(_, x)| x.clone())
        .collect();
    let rest_prod = try_mul_all(&rest, lim)?;
    let mut split_terms = Vec::with_capacity(terms.len());
    for tm in terms {
        split_terms.push(try_mul(tm, &rest_prod, lim)?);
    }
    let expanded = try_add_all(&split_terms, lim)?;
    if expanded == *f {
        return Ok(None);
    }
    ilaplace_inner(&expanded, s, t, ctx, next)
}

fn has_exp_in_var(e: &Expr, s: &str) -> bool {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if free_of(cur, s) {
            continue;
        }
        if matches!(cur.node(), Node::Fn(Func::Exp, _)) {
            return true;
        }
        stack.extend(cur.node().children());
    }
    false
}

// ============================================================================
// Rational inverse Laplace transform (quorem + partfrac + exact real formulas)
// ============================================================================

fn ilaplace_rational(f: &Expr, s: &str, t: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let (num, den) = numden_expr(f, ctx)?;
    let (Some(nc), Some(dc)) = (coeffs_in(&num, s, ctx)?, coeffs_in(&den, s, ctx)?) else {
        return Ok(None);
    };
    if dc.is_empty() || (dc.len() == 1 && dc[0].is_zero()) {
        return Ok(None);
    }

    let te = Expr::sym(t);
    let mut out_terms = Vec::new();

    // 1. Quotient polynomial: sum c_k * s^k -> sum c_k * dirac(k, t)
    let (q, r) = quorem_expr(&num, &den, Some(s), ctx)?;
    if !q.is_zero() {
        let Some(qc) = coeffs_in(&q, s, ctx)? else {
            return Ok(None);
        };
        for (k, ck) in qc.into_iter().enumerate() {
            if ck.is_zero() {
                continue;
            }
            let d = if k == 0 {
                piecewise::eval_dirac(std::slice::from_ref(&te), ctx)?
            } else {
                piecewise::eval_dirac(&[int(k as i64), te.clone()], ctx)?
            };
            out_terms.push(try_mul(&ck, &d, lim)?);
        }
    }

    // 2. Strictly proper rational part r / den
    if !r.is_zero() {
        let proper = try_div(&r, &den, lim)?;
        let pf = ratfun::partfrac_expr(&proper, s, FactorMode::Rational, ctx)?;
        let pf_terms: Vec<Expr> = match pf.node() {
            Node::Add(v) => v.clone(),
            _ => vec![pf],
        };
        for term in pf_terms {
            ctx.check_cancel()?;
            if term.is_zero() {
                continue;
            }
            let Some(inv_t) = ilaplace_pf_term(&term, s, t, ctx)? else {
                return Ok(None);
            };
            out_terms.push(inv_t);
        }
    }

    if out_terms.is_empty() {
        return Ok(Some(int(0)));
    }
    let _ = nc;
    Ok(Some(try_add_all(&out_terms, lim)?))
}

/// Decompose a single partial-fraction term `c(s) / (k * P(s)^m)` and invert it.
fn ilaplace_pf_term(term: &Expr, s: &str, t: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    // Extract (num, const_den, base_poly, mult) directly from the unexpanded term first so
    // `partfrac`'s `c(s) / P(s)^m` preserves its power structure instead of expanding `P(s)^m`.
    let (num, const_den, base_poly, mult) = split_pf_term(term, s, ctx)?;
    let Some(nc) = coeffs_in(&num, s, ctx)? else {
        return Ok(None);
    };
    let Some(pc) = coeffs_in(&base_poly, s, ctx)? else {
        return Ok(None);
    };
    let deg = pc.len().saturating_sub(1);
    if deg == 0 {
        return Ok(None);
    }

    match deg {
        1 => {
            // c0 / (const_den * (p1*s + p0)^m)
            if nc.len() > 1 {
                return Ok(None);
            }
            let c0 = nc.first().cloned().unwrap_or_else(|| int(0));
            if c0.is_zero() {
                return Ok(Some(int(0)));
            }
            let p0 = &pc[0];
            let p1 = &pc[1];
            let a = simplify_fraction(&try_div(&try_mul(&int(-1), p0, lim)?, p1, lim)?, true, ctx)?;
            let scale_den = try_mul(&const_den, &try_pow(p1, &int(mult as i64), lim)?, lim)?;
            let coeff = simplify_fraction(&try_div(&c0, &scale_den, lim)?, true, ctx)?;
            Ok(Some(inv_linear_pole(&coeff, &a, mult, t, ctx)?))
        }
        2 => {
            // (A*s + B) / (const_den * (p2*s^2 + p1*s + p0)^m)
            let b_num = nc.first().cloned().unwrap_or_else(|| int(0));
            let a_num = nc.get(1).cloned().unwrap_or_else(|| int(0));
            let p0 = &pc[0];
            let p1 = &pc[1];
            let p2 = &pc[2];
            let scale_den = try_mul(&const_den, &try_pow(p2, &int(mult as i64), lim)?, lim)?;
            let a_p = simplify_fraction(&try_div(&a_num, &scale_den, lim)?, true, ctx)?;
            let b_p = simplify_fraction(&try_div(&b_num, &scale_den, lim)?, true, ctx)?;
            // Complete the square: s^2 + (p1/p2)*s + p0/p2 = (s - alpha)^2 + delta
            let alpha = simplify_fraction(
                &try_div(
                    &try_mul(&int(-1), p1, lim)?,
                    &try_mul(&int(2), p2, lim)?,
                    lim,
                )?,
                true,
                ctx,
            )?;
            let p0_over_p2 = try_div(p0, p2, lim)?;
            let alpha2 = try_pow(&alpha, &int(2), lim)?;
            let delta = simplify_fraction(&try_sub(&p0_over_p2, &alpha2, lim)?, true, ctx)?;
            // A'*s + B' = C*(s - alpha) + D where C = A', D = B' + A'*alpha
            let c_coef = a_p.clone();
            let d_coef = simplify_fraction(
                &try_add(&b_p, &try_mul(&a_p, &alpha, lim)?, lim)?,
                true,
                ctx,
            )?;
            inv_quadratic_pole(&c_coef, &d_coef, &alpha, &delta, mult, t, ctx)
        }
        4 if mult == 1 => {
            // Special real biquadratic split for even quartics `s^4 + b*s^2 + c` with `b^2 - 4*c < 0`
            if let Some(r) = inv_biquadratic(term, &pc, s, t, ctx)? {
                return Ok(Some(r));
            }
            inv_via_full_partfrac(term, s, t, ctx)
        }
        _ => {
            // Irreducible degree >= 3: split via FactorMode::Full (exact quadratic / root() poles)
            inv_via_full_partfrac(term, s, t, ctx)
        }
    }
}

/// Extract `(num, const_den, base_poly, mult)` from a partial-fraction term `c(s) / (k * P(s)^m)`.
fn split_pf_term(term: &Expr, s: &str, ctx: &Context) -> R<(Expr, Expr, Expr, usize)> {
    let lim = &ctx.limits;
    // Direct unexpanded factor split: positive-exponent factors -> num, negative-exponent -> den.
    let factors: Vec<Expr> = match term.node() {
        Node::Mul(fs) => fs.clone(),
        _ => vec![term.clone()],
    };
    let mut num_fs = Vec::new();
    let mut const_den_fs = Vec::new();
    let mut dep_den: Vec<(Expr, usize)> = Vec::new();
    let mut direct_ok = true;
    for fac in &factors {
        match fac.node() {
            Node::Pow(b, p)
                if p.as_number()
                    .is_some_and(|n| n.is_real() && n.is_integer() && n.is_negative()) =>
            {
                let Some(m) = as_pos_u64(&try_mul(&int(-1), p, lim)?) else {
                    direct_ok = false;
                    break;
                };
                if free_of(b, s) {
                    const_den_fs.push(try_pow(b, &int(m as i64), lim)?);
                } else {
                    dep_den.push((b.clone(), m as usize));
                }
            }
            _ => {
                if let Some(n) = fac.as_number()
                    && n.is_real()
                    && !n.is_integer()
                {
                    let (p_int, q_int) = n.re.clone().into_parts();
                    num_fs.push(Expr::num(Number::from_ibig(p_int)));
                    const_den_fs.push(Expr::num(Number::from_ibig(IBig::from(q_int))));
                } else {
                    num_fs.push(fac.clone());
                }
            }
        }
    }
    if direct_ok && dep_den.len() == 1 {
        let num = if num_fs.is_empty() {
            int(1)
        } else {
            try_mul_all(&num_fs, lim)?
        };
        let const_den = if const_den_fs.is_empty() {
            int(1)
        } else {
            try_mul_all(&const_den_fs, lim)?
        };
        let (base, mult) = dep_den.pop().unwrap();
        // Verify num and base are polynomials in s
        if coeffs_in(&num, s, ctx)?.is_some() && coeffs_in(&base, s, ctx)?.is_some() {
            return Ok((num, const_den, base, mult));
        }
    }
    // Fallback: numden_expr + factor denominator in s to recover exact base^mult
    let (num, den) = numden_expr(term, ctx)?;
    let (const_den, base_poly, mult) = extract_poly_power(&den, s, ctx)?;
    Ok((num, const_den, base_poly, mult))
}

/// Extract `(s_free_factor, base_poly, multiplicity)` from denominator `den`.
fn extract_poly_power(den: &Expr, s: &str, ctx: &Context) -> R<(Expr, Expr, usize)> {
    let lim = &ctx.limits;
    let mut const_fs = Vec::new();
    let mut dep_fs = Vec::new();
    match den.node() {
        Node::Mul(fs) => {
            for f in fs {
                if free_of(f, s) {
                    const_fs.push(f.clone());
                } else {
                    dep_fs.push(f.clone());
                }
            }
        }
        _ => dep_fs.push(den.clone()),
    }
    let c = if const_fs.is_empty() {
        int(1)
    } else {
        try_mul_all(&const_fs, lim)?
    };
    if dep_fs.len() == 1 {
        if let Node::Pow(b, p) = dep_fs[0].node()
            && let Some(m) = as_pos_u64(p)
        {
            return Ok((c, b.clone(), m as usize));
        }
        // Try factoring expanded power (e.g., s^4 + 8*s^2 + 16 -> (s^2 + 4)^2)
        let names = [s.to_string()];
        if let Ok(facs) = crate::factor::factor_expr(&dep_fs[0], Some(&names), ctx) {
            let mut f_const = Vec::new();
            let mut f_dep: Vec<(Expr, usize)> = Vec::new();
            for f in facs {
                if free_of(&f, s) {
                    f_const.push(f);
                } else if let Node::Pow(b, p) = f.node()
                    && let Some(m) = as_pos_u64(p)
                {
                    f_dep.push((b.clone(), m as usize));
                } else {
                    f_dep.push((f, 1));
                }
            }
            if f_dep.len() == 1 {
                let mut all_c = vec![c];
                all_c.extend(f_const);
                return Ok((try_mul_all(&all_c, lim)?, f_dep[0].0.clone(), f_dep[0].1));
            }
        }
        return Ok((c, dep_fs[0].clone(), 1));
    }
    let combined = try_mul_all(&dep_fs, lim)?;
    Ok((c, combined, 1))
}

/// `coeff / (s - a)^m -> coeff * t^(m-1) / (m-1)! * exp(a*t)`.
fn inv_linear_pole(coeff: &Expr, a: &Expr, m: usize, t: &str, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let te = Expr::sym(t);
    let mut factors = vec![coeff.clone()];
    if m > 1 {
        let tm = try_pow(&te, &int((m - 1) as i64), lim)?;
        let fact = elem::factorial(&int((m - 1) as i64), ctx)?;
        factors.push(try_div(&tm, &fact, lim)?);
    }
    if !a.is_zero() {
        factors.push(elem::exp(&try_mul(a, &te, lim)?, lim)?);
    }
    try_mul_all(&factors, lim)
}

/// Invert `(C*(s - alpha) + D) / ((s - alpha)^2 + delta)^m` in exact real form!
fn inv_quadratic_pole(
    c: &Expr,
    d: &Expr,
    alpha: &Expr,
    delta: &Expr,
    m: usize,
    t: &str,
    ctx: &Context,
) -> O {
    let lim = &ctx.limits;
    if m == 0 || m > MAX_QUAD_MULT {
        return Ok(None);
    }
    let te = Expr::sym(t);

    // Degenerate perfect square: delta == 0
    if delta.is_zero() {
        let mut terms = Vec::new();
        if !c.is_zero() {
            terms.push(inv_linear_pole(c, alpha, 2 * m - 1, t, ctx)?);
        }
        if !d.is_zero() {
            terms.push(inv_linear_pole(d, alpha, 2 * m, t, ctx)?);
        }
        if terms.is_empty() {
            return Ok(Some(int(0)));
        }
        return Ok(Some(try_add_all(&terms, lim)?));
    }

    // Concrete non-real delta: split via complex roots so we don't produce sin(sqrt(i)*t)
    if delta.as_number().is_some_and(|n| !n.is_real()) {
        // Only for m == 1 here; higher m falls back to full partfrac
        if m == 1 {
            let roots = rootof::quadratic_roots(
                &int(1),
                &try_mul(&int(-2), alpha, lim)?,
                &try_add(&try_pow(alpha, &int(2), lim)?, delta, lim)?,
                ctx,
            )?;
            if roots.len() == 2 {
                let (r1, r2) = (&roots[0], &roots[1]);
                let diff = try_sub(r1, r2, lim)?;
                if !diff.is_zero() {
                    // C*(s - alpha) + D = A1/(s - r1) + A2/(s - r2)
                    let num1 = try_add(&try_mul(c, &try_sub(r1, alpha, lim)?, lim)?, d, lim)?;
                    let num2 = try_add(&try_mul(c, &try_sub(r2, alpha, lim)?, lim)?, d, lim)?;
                    let a1 = try_div(&num1, &diff, lim)?;
                    let a2 = try_div(&try_mul(&int(-1), &num2, lim)?, &diff, lim)?;
                    let t1 = inv_linear_pole(&a1, r1, 1, t, ctx)?;
                    let t2 = inv_linear_pole(&a2, r2, 1, t, ctx)?;
                    return Ok(Some(try_add(&t1, &t2, lim)?));
                }
            }
        }
        return Ok(None);
    }

    let is_hyp = is_provably_neg(delta, ctx);
    let (mut i_k, mut j_k, param_sq) = if is_hyp {
        let b2 = try_mul(&int(-1), delta, lim)?;
        let beta = exact_even_sqrt(&b2, ctx)?;
        let bt = try_mul(&beta, &te, lim)?;
        let i1 = try_div(&elem::hyp(Func::Sinh, &bt, lim)?, &beta, lim)?;
        let j1 = elem::hyp(Func::Cosh, &bt, lim)?;
        (i1, j1, b2)
    } else {
        let omega = exact_even_sqrt(delta, ctx)?;
        let wt = try_mul(&omega, &te, lim)?;
        let i1 = try_div(&elem::trig(Func::Sin, &wt, lim)?, &omega, lim)?;
        let j1 = elem::trig(Func::Cos, &wt, lim)?;
        (i1, j1, delta.clone())
    };

    // Exact recurrence up to multiplicity `m`:
    // Circular (delta = w^2):
    //   J_{k+1} = t / (2*k) * I_k
    //   I_{k+1} = ((2*k - 1)*I_k - t*J_k) / (2*k*w^2)
    // Hyperbolic (delta = -b^2):
    //   J_{k+1} = t / (2*k) * I_k
    //   I_{k+1} = (t*J_k - (2*k - 1)*I_k) / (2*k*b^2)
    for k in 1..m {
        ctx.check_cancel()?;
        let two_k = int(2 * k as i64);
        let two_km1 = int(2 * k as i64 - 1);
        let next_j = try_div(&try_mul(&te, &i_k, lim)?, &two_k, lim)?;
        let num = if is_hyp {
            try_sub(
                &try_mul(&te, &j_k, lim)?,
                &try_mul(&two_km1, &i_k, lim)?,
                lim,
            )?
        } else {
            try_sub(
                &try_mul(&two_km1, &i_k, lim)?,
                &try_mul(&te, &j_k, lim)?,
                lim,
            )?
        };
        let den = try_mul(&two_k, &param_sq, lim)?;
        let next_i = try_div(&num, &den, lim)?;
        i_k = next_i;
        j_k = next_j;
    }

    let mut sum = Vec::new();
    if !c.is_zero() {
        sum.push(try_mul(c, &j_k, lim)?);
    }
    if !d.is_zero() {
        sum.push(try_mul(d, &i_k, lim)?);
    }
    if sum.is_empty() {
        return Ok(Some(int(0)));
    }
    let body = try_add_all(&sum, lim)?;
    if alpha.is_zero() {
        Ok(Some(body))
    } else {
        let ex = elem::exp(&try_mul(alpha, &te, lim)?, lim)?;
        Ok(Some(try_mul(&ex, &body, lim)?))
    }
}

/// Real quadratic factorization of an even quartic `p4*s^4 + p2*s^2 + p0` with `p2^2 - 4*p4*p0 < 0`
/// (e.g., `s^4 + 1 = (s^2 - sqrt(2)*s + 1)*(s^2 + sqrt(2)*s + 1)`).
fn inv_biquadratic(term: &Expr, pc: &[Expr], s: &str, t: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    if pc.len() != 5 || !pc[1].is_zero() || !pc[3].is_zero() {
        return Ok(None);
    }
    let (p0, p2, p4) = (&pc[0], &pc[2], &pc[4]);
    let b = try_div(p2, p4, lim)?;
    let c = try_div(p0, p4, lim)?;
    // Require c > 0 and 2*sqrt(c) - b > 0 so s^4 + b*s^2 + c = (s^2 - k*s + sqrt(c))*(s^2 + k*s + sqrt(c))
    if !is_provably_pos(&c, ctx) {
        return Ok(None);
    }
    let sc = principal_sqrt(&c, ctx)?;
    let k2 = simplify_fraction(&try_sub(&try_mul(&int(2), &sc, lim)?, &b, lim)?, true, ctx)?;
    if !is_provably_pos(&k2, ctx) {
        return Ok(None);
    }
    let k = exact_even_sqrt(&k2, ctx)?;
    let se = Expr::sym(s);
    let s2 = try_pow(&se, &int(2), lim)?;
    let ks = try_mul(&k, &se, lim)?;
    let q1 = try_add_all(&[s2.clone(), try_mul(&int(-1), &ks, lim)?, sc.clone()], lim)?;
    let q2 = try_add_all(&[s2, ks, sc.clone()], lim)?;

    // Solve (A1*s + B1)*q2 + (A2*s + B2)*q1 = num / (const_den * p4)
    let (num, den) = numden_expr(term, ctx)?;
    let (const_den, _, _) = extract_poly_power(&den, s, ctx)?;
    let scale = try_mul(&const_den, p4, lim)?;
    let Some(nc) = coeffs_in(&num, s, ctx)? else {
        return Ok(None);
    };
    let n = |idx: usize| -> R<Expr> {
        let v = nc.get(idx).cloned().unwrap_or_else(|| int(0));
        simplify_fraction(&try_div(&v, &scale, lim)?, true, ctx)
    };
    let (n0, n1, n2, n3) = (n(0)?, n(1)?, n(2)?, n(3)?);
    // Expanding (A1*s + B1)*(s^2 + k*s + sc) + (A2*s + B2)*(s^2 - k*s + sc):
    // s^3: A1 + A2 = n3
    // s^2: k*(A1 - A2) + (B1 + B2) = n2
    // s^1: sc*(A1 + A2) + k*(B1 - B2) = n1  => B1 - B2 = (n1 - sc*n3) / k
    // s^0: sc*(B1 + B2) = n0                => B1 + B2 = n0 / sc
    // => A1 - A2 = (n2 - n0/sc) / k
    let sum_a = n3.clone();
    let sum_b = try_div(&n0, &sc, lim)?;
    let diff_a = try_div(&try_sub(&n2, &sum_b, lim)?, &k, lim)?;
    let diff_b = try_div(&try_sub(&n1, &try_mul(&sc, &n3, lim)?, lim)?, &k, lim)?;
    let a1 = simplify_fraction(
        &try_div(&try_add(&sum_a, &diff_a, lim)?, &int(2), lim)?,
        true,
        ctx,
    )?;
    let a2 = simplify_fraction(
        &try_div(&try_sub(&sum_a, &diff_a, lim)?, &int(2), lim)?,
        true,
        ctx,
    )?;
    let b1 = simplify_fraction(
        &try_div(&try_add(&sum_b, &diff_b, lim)?, &int(2), lim)?,
        true,
        ctx,
    )?;
    let b2 = simplify_fraction(
        &try_div(&try_sub(&sum_b, &diff_b, lim)?, &int(2), lim)?,
        true,
        ctx,
    )?;

    let t1 = try_div(&kx_expr(&[b1, a1], &se, ctx)?, &q1, lim)?;
    let t2 = try_div(&kx_expr(&[b2, a2], &se, ctx)?, &q2, lim)?;
    let (Some(r1), Some(r2)) = (
        ilaplace_pf_term(&t1, s, t, ctx)?,
        ilaplace_pf_term(&t2, s, t, ctx)?,
    ) else {
        return Ok(None);
    };
    Ok(Some(try_add(&r1, &r2, lim)?))
}

/// Fallback for irreducible denominator of degree >= 3 using `partfrac(..., FactorMode::Full)`.
fn inv_via_full_partfrac(term: &Expr, s: &str, t: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let pf = ratfun::partfrac_expr(term, s, FactorMode::Full, ctx)?;
    let terms: Vec<Expr> = match pf.node() {
        Node::Add(v) => v.clone(),
        _ => vec![pf],
    };
    let mut out = Vec::with_capacity(terms.len());
    for tm in terms {
        ctx.check_cancel()?;
        if tm.is_zero() {
            continue;
        }
        let (num, den) = numden_expr(&tm, ctx)?;
        if !free_of(&num, s) {
            return Ok(None);
        }
        let (const_den, base, mult) = extract_poly_power(&den, s, ctx)?;
        let Some((p1, p0)) = as_affine(&base, s, ctx)? else {
            return Ok(None);
        };
        let a = simplify_fraction(
            &try_div(&try_mul(&int(-1), &p0, lim)?, &p1, lim)?,
            true,
            ctx,
        )?;
        let scale_den = try_mul(&const_den, &try_pow(&p1, &int(mult as i64), lim)?, lim)?;
        let coeff = simplify_fraction(&try_div(&num, &scale_den, lim)?, true, ctx)?;
        out.push(inv_linear_pole(&coeff, &a, mult, t, ctx)?);
    }
    if out.is_empty() {
        return Ok(Some(int(0)));
    }
    Ok(Some(try_add_all(&out, lim)?))
}

// ============================================================================
// Non-rational inverse Laplace table & frequency shift/scaling
// ============================================================================

fn ilaplace_nonrational(f: &Expr, s: &str, t: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    let te = Expr::sym(t);
    let se = Expr::sym(s);

    // 1. 1 / (c*s + d)^a  (including 1/s^a, 1/sqrt(s + a), 1/s^(3/2))
    if let Node::Pow(base, exp) = f.node()
        && free_of(exp, s)
        && let Some((c, d)) = as_affine(base, s, ctx)?
    {
        let a = try_mul(&int(-1), exp, lim)?;
        // Require a > 0 (or generic positive); non-positive integer was already handled as rational
        if is_provably_nonpos(&a, ctx) {
            return Ok(None);
        }
        if !is_pos_or_generic(&a, ctx) {
            return Ok(None);
        }
        // 1 / (c*(s + d/c))^a = c^(-a) * exp(-(d/c)*t) * t^(a - 1) / gamma(a)
        let gam = elem::gamma(&a, ctx)?;
        let am1 = try_sub(&a, &int(1), lim)?;
        let tam1 = try_pow(&te, &am1, lim)?;
        let mut factors = vec![try_div(&tam1, &gam, lim)?];
        if !c.is_one() {
            factors.push(try_pow(&c, exp, lim)?);
        }
        if !d.is_zero() {
            let shift = try_div(&try_mul(&int(-1), &d, lim)?, &c, lim)?;
            factors.push(elem::exp(&try_mul(&shift, &te, lim)?, lim)?);
        }
        return Ok(Some(try_mul_all(&factors, lim)?));
    }

    // 2. atan(a / s) -> sin(a*t)/t; acot(s / a) -> sin(a*t)/t; atanh(a / s) -> sinh(a*t)/t
    match f.node() {
        Node::Fn(Func::Atan, args) if args.len() == 1 => {
            if let Some(a) = as_coeff_times_t_pow(&args[0], s, int(-1), ctx)? {
                return Ok(Some(try_div(
                    &elem::trig(Func::Sin, &try_mul(&a, &te, lim)?, lim)?,
                    &te,
                    lim,
                )?));
            }
        }
        Node::Fn(Func::Acot, args) if args.len() == 1 => {
            if let Some((inv_a, b)) = as_affine(&args[0], s, ctx)?
                && b.is_zero()
                && is_pos_or_generic(&inv_a, ctx)
            {
                let a = try_div(&int(1), &inv_a, lim)?;
                return Ok(Some(try_div(
                    &elem::trig(Func::Sin, &try_mul(&a, &te, lim)?, lim)?,
                    &te,
                    lim,
                )?));
            }
        }
        Node::Fn(Func::Atanh, args) if args.len() == 1 => {
            if let Some(a) = as_coeff_times_t_pow(&args[0], s, int(-1), ctx)? {
                return Ok(Some(try_div(
                    &elem::hyp(Func::Sinh, &try_mul(&a, &te, lim)?, lim)?,
                    &te,
                    lim,
                )?));
            }
        }
        // 3. log(P(s) / Q(s)) where deg(P) == deg(Q) and lc(P) == lc(Q)
        //    e.g., log((s + a)/(s + b)) -> (exp(-b*t) - exp(-a*t))/t
        //          log((s^2 + a^2)/s^2) -> 2*(1 - cos(a*t))/t
        Node::Fn(Func::Log, args) if args.len() == 1 => {
            if let Some(r) = ilaplace_log(&args[0], s, t, ctx, next)? {
                return Ok(Some(r));
            }
        }
        // 4. exp(-a*sqrt(s)) -> a * exp(-a^2/(4*t)) / (2*sqrt(pi)*t^(3/2))
        Node::Fn(Func::Exp, args) if args.len() == 1 => {
            if let Some(neg_a) = as_coeff_times_t_pow(&args[0], s, rat(1, 2), ctx)? {
                let a = try_mul(&int(-1), &neg_a, lim)?;
                if is_pos_or_generic(&a, ctx) {
                    return Ok(Some(inv_exp_neg_a_sqrt_s(&a, 0, t, ctx)?));
                }
            }
        }
        _ => {}
    }

    // 5. Products involving exp(-a*sqrt(s)), erfc, or 1/(s*sqrt(s + c))
    if let Node::Mul(fs) = f.node() {
        // 5a. exp(-a*sqrt(s)) * s^p  for p in {-1, -1/2, -3/2}
        if let Some(r) = ilaplace_exp_sqrt_mul(fs, s, t, ctx)? {
            return Ok(Some(r));
        }
        // 5b. exp(s^2/(4*a^2)) * erfc(s/(2*a)) / s -> erf(a*t)
        if let Some(r) = ilaplace_erfc_prod(fs, s, t, ctx)? {
            return Ok(Some(r));
        }
        // 5c. 1 / (s * sqrt(s + c)) -> erf(sqrt(c*t)) / sqrt(c)
        if let Some(r) = ilaplace_inv_s_sqrt_shifted(fs, s, t, ctx)? {
            return Ok(Some(r));
        }
    }

    let _ = se;
    Ok(None)
}

fn ilaplace_log(arg: &Expr, s: &str, t: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    let (num, den) = numden_expr(arg, ctx)?;
    let (Some(nc), Some(dc)) = (coeffs_in(&num, s, ctx)?, coeffs_in(&den, s, ctx)?) else {
        return Ok(None);
    };
    if nc.len() != dc.len() || nc.len() < 2 {
        return Ok(None);
    }
    let lc_n = nc.last().unwrap();
    let lc_d = dc.last().unwrap();
    if !simplify_fraction(&try_sub(lc_n, lc_d, lim)?, true, ctx)?.is_zero() {
        return Ok(None);
    }
    // F'(s) = (num'/num - den'/den) -> strictly proper rational function
    let dnum = derivative(&num, s, ctx)?;
    let dden = derivative(&den, s, ctx)?;
    let df = try_sub(
        &try_div(&dnum, &num, lim)?,
        &try_div(&dden, &den, lim)?,
        lim,
    )?;
    let Some(inv_df) = ilaplace_inner(&df, s, t, ctx, next)? else {
        return Ok(None);
    };
    let te = Expr::sym(t);
    Ok(Some(try_div(&try_mul(&int(-1), &inv_df, lim)?, &te, lim)?))
}

/// Exact inverse Laplace for `exp(-a*sqrt(s)) / s^(k/2)` with `k` in `{0, 1, 2, 3}` (half-integer powers).
fn inv_exp_neg_a_sqrt_s(a: &Expr, half_power_den: u8, t: &str, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let te = Expr::sym(t);
    let sqrt_t = elem::sqrt_ctx(&te, ctx)?;
    let sqrt_pi = elem::sqrt_ctx(&Expr::pi(), ctx)?;
    let a2 = try_pow(a, &int(2), lim)?;
    let four_t = try_mul(&int(4), &te, lim)?;
    let ex = elem::exp(&try_div(&try_mul(&int(-1), &a2, lim)?, &four_t, lim)?, lim)?;
    let erfc_arg = try_div(a, &try_mul(&int(2), &sqrt_t, lim)?, lim)?;
    match half_power_den {
        0 => {
            // exp(-a*sqrt(s)) -> a * exp(-a^2/(4*t)) / (2*sqrt(pi)*t^(3/2))
            let t32 = try_pow(&te, &rat(3, 2), lim)?;
            let num = try_mul(a, &ex, lim)?;
            let den = try_mul_all(&[int(2), sqrt_pi, t32], lim)?;
            try_div(&num, &den, lim)
        }
        1 => {
            // exp(-a*sqrt(s)) / sqrt(s) -> exp(-a^2/(4*t)) / sqrt(pi*t)
            let den = try_mul(&sqrt_pi, &sqrt_t, lim)?;
            try_div(&ex, &den, lim)
        }
        2 => {
            // exp(-a*sqrt(s)) / s -> erfc(a / (2*sqrt(t)))
            specfn::eval_erfc(&erfc_arg, ctx)
        }
        3 => {
            // exp(-a*sqrt(s)) / s^(3/2) -> 2*sqrt(t/pi)*exp(-a^2/(4*t)) - a*erfc(a/(2*sqrt(t)))
            let t1 = try_div(&try_mul_all(&[int(2), sqrt_t, ex], lim)?, &sqrt_pi, lim)?;
            let t2 = try_mul(a, &specfn::eval_erfc(&erfc_arg, ctx)?, lim)?;
            try_sub(&t1, &t2, lim)
        }
        _ => unreachable!(),
    }
}

fn ilaplace_exp_sqrt_mul(fs: &[Expr], s: &str, t: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    if fs.len() != 2 {
        return Ok(None);
    }
    let (exp_idx, pow_idx) = if matches!(fs[0].node(), Node::Fn(Func::Exp, _)) {
        (0, 1)
    } else if matches!(fs[1].node(), Node::Fn(Func::Exp, _)) {
        (1, 0)
    } else {
        return Ok(None);
    };
    let Node::Fn(Func::Exp, eargs) = fs[exp_idx].node() else {
        return Ok(None);
    };
    if eargs.len() != 1 {
        return Ok(None);
    }
    let Some(neg_a) = as_coeff_times_t_pow(&eargs[0], s, rat(1, 2), ctx)? else {
        return Ok(None);
    };
    let a = try_mul(&int(-1), &neg_a, lim)?;
    if !is_pos_or_generic(&a, ctx) {
        return Ok(None);
    }
    let Node::Pow(base, exp) = fs[pow_idx].node() else {
        return Ok(None);
    };
    if !matches!(base.node(), Node::Sym(n) if &**n == s) {
        return Ok(None);
    }
    let half_den = if *exp == rat(-1, 2) {
        1
    } else if *exp == int(-1) {
        2
    } else if *exp == rat(-3, 2) {
        3
    } else {
        return Ok(None);
    };
    Ok(Some(inv_exp_neg_a_sqrt_s(&a, half_den, t, ctx)?))
}

/// Match `exp(s^2/(4*a^2)) * erfc(s/(2*a)) / s -> erf(a*t)`.
fn ilaplace_erfc_prod(fs: &[Expr], s: &str, t: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    if fs.len() != 3 {
        return Ok(None);
    }
    let mut erfc_arg = None;
    let mut exp_arg = None;
    let mut has_inv_s = false;
    for fac in fs {
        match fac.node() {
            Node::Fn(Func::Erfc, a) if a.len() == 1 => erfc_arg = Some(a[0].clone()),
            Node::Fn(Func::Exp, a) if a.len() == 1 => exp_arg = Some(a[0].clone()),
            Node::Pow(b, p) if matches!(b.node(), Node::Sym(n) if &**n == s) && *p == int(-1) => {
                has_inv_s = true;
            }
            _ => return Ok(None),
        }
    }
    let (Some(ea), Some(xa), true) = (erfc_arg, exp_arg, has_inv_s) else {
        return Ok(None);
    };
    // Check ea = k*s and xa = (k*s)^2 = k^2 * s^2, where k = 1/(2*a) => a = 1/(2*k)
    let Some((k, b)) = as_affine(&ea, s, ctx)? else {
        return Ok(None);
    };
    if !b.is_zero() || !is_pos_or_generic(&k, ctx) {
        return Ok(None);
    }
    let expected_xa = try_pow(&ea, &int(2), lim)?;
    if !simplify_fraction(&try_sub(&xa, &expected_xa, lim)?, true, ctx)?.is_zero() {
        return Ok(None);
    }
    let a = try_div(&int(1), &try_mul(&int(2), &k, lim)?, lim)?;
    let te = Expr::sym(t);
    Ok(Some(specfn::eval_erf(&try_mul(&a, &te, lim)?, ctx)?))
}

/// Match `1 / (s * sqrt(s + c))` -> `erf(sqrt(c*t)) / sqrt(c)` (for `c != 0`).
fn ilaplace_inv_s_sqrt_shifted(fs: &[Expr], s: &str, t: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    if fs.len() != 2 {
        return Ok(None);
    }
    let is_inv_s = |x: &Expr| matches!(x.node(), Node::Pow(b, p) if matches!(b.node(), Node::Sym(n) if &**n == s) && *p == int(-1));
    let other = if is_inv_s(&fs[0]) {
        &fs[1]
    } else if is_inv_s(&fs[1]) {
        &fs[0]
    } else {
        return Ok(None);
    };
    let Node::Pow(base, exp) = other.node() else {
        return Ok(None);
    };
    if *exp != rat(-1, 2) {
        return Ok(None);
    }
    let Some((a_coef, c)) = as_affine(base, s, ctx)? else {
        return Ok(None);
    };
    if !a_coef.is_one() || c.is_zero() || !is_pos_or_generic(&c, ctx) {
        return Ok(None);
    }
    let te = Expr::sym(t);
    let sc = exact_even_sqrt(&c, ctx)?;
    let sqrt_t = elem::sqrt_ctx(&te, ctx)?;
    let erf_val = specfn::eval_erf(&try_mul(&sc, &sqrt_t, lim)?, ctx)?;
    Ok(Some(try_div(&erf_val, &sc, lim)?))
}

/// Detect whether every occurrence of `s` in `f` sits inside the exact same affine subexpression
/// `c*s + d` (with `(c, d) != (1, 0)`), and if so apply frequency shift / scaling:
/// `ilaplace(G(c*s + d), s, t) = exp(-d*t/c) / c * ilaplace(G(u), u, t/c)`.
fn ilaplace_freq_shift_scale(f: &Expr, s: &str, t: &str, ctx: &Context, next: usize) -> O {
    let lim = &ctx.limits;
    let Some((c, d)) = find_common_affine_arg(f, s, ctx)? else {
        return Ok(None);
    };
    if c.is_one() && d.is_zero() {
        return Ok(None);
    }
    if !c.is_one() && !is_provably_pos(&c, ctx) {
        return Ok(None);
    }
    // Replace s -> (u - d)/c so (c*s + d) becomes u
    let u = fresh_sym("u", &[f, &c, &d], &[s, t]);
    let ue = Expr::sym(&u);
    let s_sub = try_div(&try_sub(&ue, &d, lim)?, &c, lim)?;
    let g_of_u = subst_sym(f, s, &s_sub, ctx)?;
    // Ensure we actually simplified the affine argument (otherwise avoid looping)
    if g_of_u.size() > f.size() + 8 {
        return Ok(None);
    }
    let dummy_t = fresh_sym("t", &[&g_of_u, &c, &d], &[s, t, &u]);
    let Some(gt) = ilaplace_inner(&g_of_u, &u, &dummy_t, ctx, next)? else {
        return Ok(None);
    };
    if contains_named(&gt, "ilaplace") {
        return Ok(None);
    }
    let te = Expr::sym(t);
    let t_scaled = try_div(&te, &c, lim)?;
    let mut res = subst_sym(&gt, &dummy_t, &t_scaled, ctx)?;
    if !c.is_one() {
        res = try_div(&res, &c, lim)?;
    }
    if !d.is_zero() {
        let rate = try_div(&try_mul(&int(-1), &d, lim)?, &c, lim)?;
        let ex = elem::exp(&try_mul(&rate, &te, lim)?, lim)?;
        res = try_mul(&ex, &res, lim)?;
    }
    Ok(Some(res))
}

/// Find a common non-trivial affine subexpression `c*s + d` covering every occurrence of `s` in `e`.
fn find_common_affine_arg(e: &Expr, s: &str, ctx: &Context) -> R<Option<(Expr, Expr)>> {
    let mut found: Option<(Expr, Expr)> = None;
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if free_of(cur, s) {
            continue;
        }
        // Check if `cur` is itself a non-trivial affine expression `c*s + d`
        if matches!(cur.node(), Node::Add(_) | Node::Mul(_))
            && let Some((c, d)) = as_affine(cur, s, ctx)?
            && !(c.is_one() && d.is_zero())
        {
            match &found {
                None => found = Some((c, d)),
                Some((fc, fd)) if *fc == c && *fd == d => {}
                Some(_) => return Ok(None),
            }
            continue;
        }
        // A bare `s` not inside a matching affine expression means no common shift/scale
        if matches!(cur.node(), Node::Sym(n) if &**n == s) {
            return Ok(None);
        }
        stack.extend(cur.node().children());
    }
    Ok(found)
}
