//! s1 stage 3: `solve` for one equation (polynomials, rational equations, inverse-function
//! isolation), `isolate` and `finverse`. Systems of equations arrive in piece s2.
//!
//! Polynomials are factored over Q first; linear and quadratic factors give closed forms,
//! cubic factors give Cardano radicals when 'MaxDegree' >= 3, quartic factors with numeric
//! coefficients Ferrari radicals when 'MaxDegree' is 4, other factors of degree >= 3 give
//! `root(p, z, k)` objects in a fresh variable z (rootof.rs). Non-polynomial equations are reduced to a
//! polynomial in one generator g(x) (exp, log, power, trig, hyperbolic, abs), solved for g and
//! inverted on the principal branch ('ReturnConditions' adds the periodic families with an
//! integer parameter k). Candidates are checked by substitution (denominators, branches) and
//! filtered by the assumptions on the variable.

use crate::array::SymArray;
use crate::eval::Context;
use crate::expr::{
    Expr, Func, LogicOp, Node, RelOp, neg, try_add, try_div, try_mul, try_pow, try_sub,
};
use crate::funcs::{Arg, Out, to_sym};
use crate::logic::{Unknown, is_always};
use crate::poly::{Gens, numden_expr, simplify_fraction, to_poly};
use crate::ratfun::{coeffs_in, has_sym, symbol_name};
use crate::simplify::apply_fn;
use crate::subs::{subs_map, symvar_n};
use crate::symfun::SymFun;
use crate::{SymError, convert};

type R<T> = Result<T, SymError>;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

/// Largest recursion depth of the isolation steps.
const MAX_DEPTH: usize = 24;

/// Name-value options of `solve`.
#[derive(Clone, Debug)]
pub struct SolveOpts {
    pub return_conditions: bool,
    pub real: bool,
    pub principal: bool,
    pub ignore_analytic: bool,
    pub max_degree: usize,
    pub ignore_properties: bool,
}

impl Default for SolveOpts {
    fn default() -> SolveOpts {
        SolveOpts {
            return_conditions: false,
            real: false,
            principal: false,
            ignore_analytic: false,
            max_degree: 2,
            ignore_properties: false,
        }
    }
}

/// One solution with its condition (`symtrue` when none).
#[derive(Clone, Debug)]
struct Sol {
    val: Expr,
    cond: Expr,
}

impl Sol {
    fn plain(val: Expr) -> Sol {
        Sol {
            val,
            cond: Expr::boolean(true),
        }
    }
}

/// Solver state: options and the integer parameters introduced so far.
struct St<'a> {
    opts: SolveOpts,
    params: Vec<Expr>,
    avoid: Vec<String>,
    ctx: &'a Context,
}

impl St<'_> {
    /// A fresh integer parameter `k` (`k1`, `k2`, ... when taken).
    fn param(&mut self) -> Expr {
        let mut n = 0;
        loop {
            let name = if n == 0 {
                "k".to_string()
            } else {
                format!("k{n}")
            };
            if !self.avoid.contains(&name) {
                self.avoid.push(name.clone());
                let k = Expr::sym(&name);
                self.params.push(k.clone());
                return k;
            }
            n += 1;
        }
    }
}

fn int_cond(k: &Expr) -> Expr {
    crate::assume::in_cond(k, "integer")
}

fn and_cond(a: &Expr, b: &Expr) -> Expr {
    match (a.node(), b.node()) {
        (Node::Bool(true), _) => b.clone(),
        (_, Node::Bool(true)) => a.clone(),
        (Node::Logic(LogicOp::And, xs), _) => {
            let mut v = xs.to_vec();
            v.push(b.clone());
            Expr::logic(LogicOp::And, v)
        }
        _ => Expr::logic(LogicOp::And, vec![a.clone(), b.clone()]),
    }
}

/// Substitutes `k = kv` into `cond` and reduces conjuncts; `None` if any conjunct becomes false.
fn specialize_cond(cond: &Expr, k: &Expr, kv: &Expr, ctx: &Context) -> R<Option<Expr>> {
    let parts: Vec<Expr> = match cond.node() {
        Node::Logic(LogicOp::And, xs) => xs.to_vec(),
        _ => vec![cond.clone()],
    };
    let mut keep = Vec::new();
    let mut cx = ctx.clone();
    for p in parts {
        let sub = subs_map(&p, &[(k.clone(), kv.clone())])?;
        if let Node::Bool(b) = sub.node() {
            if !*b {
                return Ok(None);
            }
            continue;
        }
        if let Ok(b) = is_always(&sub, Unknown::Error, &mut cx) {
            if !b {
                return Ok(None);
            }
            continue;
        }
        keep.push(sub);
    }
    let mut out = Expr::boolean(true);
    for c in keep {
        out = and_cond(&out, &c);
    }
    Ok(Some(out))
}

/// `lhs - rhs` of an equation, the expression itself otherwise.
fn equation_expr(e: &Expr, ctx: &Context) -> R<Expr> {
    match e.node() {
        Node::Rel(RelOp::Eq, a, b) => try_sub(a, b, &ctx.limits),
        Node::Rel(..) => Err(invalid(
            "Solving inequalities is not supported yet. Use an equation with '=='.",
        )),
        Node::Logic(..) | Node::Bool(_) => Err(invalid(
            "Input argument must be an equation or a symbolic expression.",
        )),
        _ => Ok(e.clone()),
    }
}

fn free_symbols(e: &Expr) -> Vec<String> {
    let mut out: Vec<String> = crate::assume::symbols(e)
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    out.sort();
    out.dedup();
    out
}

fn tidy(e: &Expr, ctx: &Context) -> R<Expr> {
    if e.as_number().is_some() || matches!(e.node(), Node::Sym(_) | Node::Const(_)) {
        return Ok(e.clone());
    }
    simplify_fraction(e, false, ctx)
}

/// -(a + b) -> -a - b at the top (c*(a + b) for a number c).
fn distribute_neg(e: &Expr, ctx: &Context) -> R<Expr> {
    if let Node::Mul(fs) = e.node()
        && fs.len() == 2
        && let (Some(c), Node::Add(ts)) = (fs[0].as_number(), fs[1].node())
        && *c == crate::num::Number::int(-1)
    {
        let terms: Vec<Expr> = ts.iter().map(neg).collect();
        return crate::expr::try_add_all(&terms, &ctx.limits);
    }
    Ok(e.clone())
}

/// Final form of a solution: constants expanded (-1 - 3^(1/2)*1i), others as built, then
/// the simpler of the value and its `simplify` (log(8)/log(2) -> 3).
fn finish(e: &Expr, family: bool, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let mut v = e.clone();
    if free_symbols(&v).is_empty() && crate::rootof::root_objects(&v).is_empty() {
        let o = crate::poly::ExpandOpts {
            arithmetic_only: true,
            ignore_analytic: false,
        };
        v = crate::poly::expand_expr(&v, o, ctx)?;
    }
    if !family && crate::rootof::root_objects(&v).is_empty() && v.size() < 200 {
        let s = crate::simplify::simplify_expr(&v, &Default::default(), ctx)?;
        if crate::simplify::complexity(&s) < crate::simplify::complexity(&v) {
            v = s;
        }
    }
    let _ = lim;
    distribute_neg(&v, ctx)
}

/// `e` with its root objects replaced by their values at `digits` (`None`: no value).
fn root_values_in(e: &Expr, digits: u32, ctx: &Context) -> Option<Expr> {
    let objs = crate::rootof::root_objects(e);
    if objs.is_empty() {
        return Some(e.clone());
    }
    let bits = crate::rootof::bits_for_digits(digits);
    let mut pairs = Vec::new();
    for r in objs {
        let v = crate::rootof::root_value(&r, bits, ctx).ok()??;
        pairs.push((r, Expr::num(v)));
    }
    subs_map(e, &pairs).ok()
}

/// Numeric value of a constant expression (`None` with free symbols or no value).
fn value_of(e: &Expr, ctx: &Context) -> Option<(f64, f64)> {
    let e = root_values_in(e, 20, ctx)?;
    if !free_symbols(&e).is_empty() {
        return None;
    }
    let (a, b) = convert::to_complex(&e, &ctx.limits).ok()?;
    (a.is_finite() && b.is_finite()).then_some((a, b))
}

/// An exact (non-float) number.
fn exact_number(e: &Expr) -> Option<&crate::num::Number> {
    e.as_number().filter(|n| n.float.is_none())
}

/// Does `e` contain Inf or NaN (a non-finite candidate such as atanh(1))?
fn non_finite(e: &Expr, ctx: &Context) -> bool {
    let mut stack = vec![e.clone()];
    while let Some(t) = stack.pop() {
        if t.is_nan() || t.inf_sign().is_some() {
            return true;
        }
        stack.extend(t.node().children().cloned());
    }
    if free_symbols(e).is_empty()
        && crate::rootof::root_objects(e).is_empty()
        && let Ok((a, b)) = convert::to_complex(e, &ctx.limits)
    {
        return !(a.is_finite() && b.is_finite());
    }
    false
}

/// Working digits of the residual check.
const RESIDUAL_DIGITS: u32 = 30;

/// Sum/product of the term magnitudes of `f` at x = v (the scale of its residual).
fn magnitude(f: &Expr, x: &str, v: &Expr, ctx: &Context, depth: usize) -> Option<f64> {
    if depth < 8 {
        match f.node() {
            Node::Add(ts) => {
                let mut s = 0.0;
                for t in ts.iter() {
                    s += magnitude(t, x, v, ctx, depth + 1)?;
                }
                return Some(s);
            }
            Node::Mul(fs) => {
                let mut s = 1.0;
                for t in fs.iter() {
                    s *= magnitude(t, x, v, ctx, depth + 1)?;
                }
                return Some(s);
            }
            _ => {}
        }
    }
    let fv = subs_map(f, &[(Expr::sym(x), v.clone())]).ok()?;
    value_of(&fv, ctx).map(|(a, b)| a.hypot(b))
}

/// Some(true) = surely zero, Some(false) = surely nonzero, None = undecided. Exact zero first,
/// then the residual at 30 digits (vpa re-evaluates cancelling sums) against the term scale.
fn zero_at(f: &Expr, x: &str, v: &Expr, ctx: &Context) -> Option<bool> {
    let fv = subs_map(f, &[(Expr::sym(x), v.clone())]).ok()?;
    if fv.is_zero() {
        return Some(true);
    }
    if fv.is_nan() || fv.inf_sign().is_some() {
        return Some(false);
    }
    if let Some(n) = exact_number(&fv) {
        return Some(n.is_zero());
    }
    let scale = magnitude(f, x, v, ctx, 0)
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or_else(|| value_of(v, ctx).map_or(1.0, |(p, q)| 1.0 + p.hypot(q)));
    // A nonzero residual at 30 digits is confirmed at 60 (nested radicals near a branch cut).
    let mut last = None;
    for d in [RESIDUAL_DIGITS, 2 * RESIDUAL_DIGITS] {
        let hi = root_values_in(&fv, d + 10, ctx)
            .filter(|e| free_symbols(e).is_empty())
            .and_then(|e| crate::float::vpa_expr(&e, d, ctx).ok())
            .filter(|r| r.as_number().is_some())
            .and_then(|r| convert::to_complex(&r, &ctx.limits).ok());
        let Some((a, b)) = hi else {
            break;
        };
        if !(a.is_finite() && b.is_finite()) {
            return Some(false);
        }
        if a.hypot(b) <= 1e-20 * scale {
            return Some(true);
        }
        last = Some(false);
    }
    if last.is_some() {
        return last;
    }
    let (a, b) = value_of(&fv, ctx)?;
    Some(a.hypot(b) <= 1e-9 * scale)
}

fn is_real_value(v: &Expr, ctx: &Context) -> Option<bool> {
    if let Some(n) = exact_number(v) {
        return Some(n.is_real());
    }
    if let Some((a, b)) = value_of(v, ctx) {
        return Some(b.abs() <= 1e-12 * (1.0 + a.abs()));
    }
    crate::assume::is_real(v, ctx)
}

/// `a op b` for numeric a, b (complex values satisfy no order relation).
fn rel_numeric(op: RelOp, a: (f64, f64), b: (f64, f64)) -> bool {
    let tol = 1e-12 * (1.0 + a.0.hypot(a.1) + b.0.hypot(b.1));
    let close = (a.0 - b.0).hypot(a.1 - b.1) <= tol;
    let real = a.1.abs() <= tol && b.1.abs() <= tol;
    match op {
        RelOp::Eq => close,
        RelOp::Ne => !close,
        RelOp::Lt => real && a.0 < b.0 && !close,
        RelOp::Le => real && (a.0 < b.0 || close),
        RelOp::Gt => real && a.0 > b.0 && !close,
        RelOp::Ge => real && (a.0 > b.0 || close),
    }
}

/// Does `cond` (a condition on x) hold at x = v? `None` = undecided.
fn holds_at(cond: &Expr, x: &str, v: &Expr, ctx: &Context) -> Option<bool> {
    if let Some((ex, ty)) = crate::assume::as_in(cond)
        && symbol_name(ex).as_deref() == Some(x)
    {
        return match ty {
            "real" => is_real_value(v, ctx),
            "integer" if exact_number(v).is_some() => exact_number(v).map(|n| n.is_integer()),
            "integer" => match value_of(v, ctx) {
                Some((a, b)) => Some(b.abs() < 1e-12 && (a - a.round()).abs() < 1e-9),
                None => crate::assume::is_integer(v, ctx),
            },
            "positive" if exact_number(v).is_some() => {
                exact_number(v).map(|n| n.is_real() && n.re > dashu_ratio::RBig::ZERO)
            }
            "positive" => match value_of(v, ctx) {
                Some((a, b)) => Some(b.abs() < 1e-12 && a > 0.0),
                None => crate::assume::is_positive(v, ctx),
            },
            "rational" => crate::assume::is_rational(v, ctx),
            _ => None,
        };
    }
    let c = subs_map(cond, &[(Expr::sym(x), v.clone())]).ok()?;
    if let Node::Bool(b) = c.node() {
        return Some(*b);
    }
    let mut cx = ctx.clone();
    if let Ok(b) = is_always(&c, Unknown::Error, &mut cx) {
        return Some(b);
    }
    // Relations on root objects and other numeric values: compare the values.
    if let Node::Rel(op, a, b) = c.node()
        && let (Some(va), Some(vb)) = (value_of(a, ctx), value_of(b, ctx))
    {
        return Some(rel_numeric(*op, va, vb));
    }
    None
}

// ---------------------------------------------------------------- polynomials

/// Roots of a cubic a*x^3 + b*x^2 + c*x + d by Cardano's formula.
// Port of SymPy polys.polyroots.roots_cubic (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
fn cubic_roots(c: &[Expr], ctx: &Context) -> R<Vec<Expr>> {
    let lim = &ctx.limits;
    let a = &c[3];
    let (b, cc, d) = (
        try_div(&c[2], a, lim)?,
        try_div(&c[1], a, lim)?,
        try_div(&c[0], a, lim)?,
    );
    // x = y - b/3: y^3 + p*y + q
    let three = Expr::int(3);
    let b2 = try_pow(&b, &Expr::int(2), lim)?;
    let p = tidy(&try_sub(&cc, &try_div(&b2, &three, lim)?, lim)?, ctx)?;
    let q = tidy(
        &try_add(
            &try_sub(&d, &try_div(&try_mul(&b, &cc, lim)?, &three, lim)?, lim)?,
            &try_div(
                &try_mul(&Expr::int(2), &try_pow(&b, &three, lim)?, lim)?,
                &Expr::int(27),
                lim,
            )?,
            lim,
        )?,
        ctx,
    )?;
    let shift = try_div(&b, &three, lim)?;
    if p.is_zero() {
        // y^3 = -q
        let u = try_pow(&neg(&q), &Expr::rational(1, 3), lim)?;
        return cube_family(&u, &Expr::int(0), &shift, ctx);
    }
    let disc = tidy(
        &try_add(
            &try_div(&try_pow(&q, &Expr::int(2), lim)?, &Expr::int(4), lim)?,
            &try_div(&try_pow(&p, &three, lim)?, &Expr::int(27), lim)?,
            lim,
        )?,
        ctx,
    )?;
    let u3 = try_add(
        &neg(&try_div(&q, &Expr::int(2), lim)?),
        &try_pow(&disc, &Expr::rational(1, 2), lim)?,
        lim,
    )?;
    let u = try_pow(&u3, &Expr::rational(1, 3), lim)?;
    cube_family(&u, &p, &shift, ctx)
}

/// Roots of a quartic with exact numeric coefficients c[0] + ... + c[4]*x^4 (Ferrari).
// Port of SymPy polys.polyroots.roots_quartic (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
fn quartic_roots(c: &[Expr], ctx: &Context) -> R<Vec<Expr>> {
    let lim = &ctx.limits;
    let n = |v: i64| Expr::int(v);
    let r = |p: i64, q: i64| Expr::rational(p, q);
    let sqrt = |v: &Expr| try_pow(v, &Expr::rational(1, 2), lim);
    let lead = &c[4];
    let (a, b, cc, d) = (
        try_div(&c[3], lead, lim)?,
        try_div(&c[2], lead, lim)?,
        try_div(&c[1], lead, lim)?,
        try_div(&c[0], lead, lim)?,
    );
    if d.is_zero() {
        let mut out = vec![n(0)];
        out.extend(cubic_roots(&[cc, b, a, n(1)], ctx)?);
        return Ok(out);
    }
    if !a.is_zero() {
        let m = try_div(&cc, &a, lim)?;
        if try_pow(&m, &n(2), lim)? == d {
            // (x^2 - z1*x + m)*(x^2 - z2*x + m) with z1, z2 roots of z^2 + a*z + b - 2*m
            let zs = crate::rootof::quadratic_roots(
                &n(1),
                &a,
                &try_sub(&b, &try_mul(&n(2), &m, lim)?, lim)?,
                ctx,
            )?;
            let mut out = Vec::new();
            for z in zs {
                out.extend(crate::rootof::quadratic_roots(&n(1), &neg(&z), &m, ctx)?);
            }
            return Ok(out);
        }
    }
    let a2 = try_pow(&a, &n(2), lim)?;
    let e = try_sub(&b, &try_mul(&r(3, 8), &a2, lim)?, lim)?;
    let f = try_add(
        &cc,
        &try_mul(
            &a,
            &try_sub(&try_div(&a2, &n(8), lim)?, &try_div(&b, &n(2), lim)?, lim)?,
            lim,
        )?,
        lim,
    )?;
    let aon4 = try_div(&a, &n(4), lim)?;
    let inner = try_add(
        &try_mul(
            &a,
            &try_sub(
                &try_mul(&r(3, 64), &a2, lim)?,
                &try_div(&b, &n(4), lim)?,
                lim,
            )?,
            lim,
        )?,
        &cc,
        lim,
    )?;
    let g = try_sub(&d, &try_mul(&aon4, &inner, lim)?, lim)?;
    let shift = |v: Expr| try_sub(&v, &aon4, lim);
    if f.is_zero() {
        let mut ys = Vec::new();
        for t in crate::rootof::quadratic_roots(&n(1), &e, &g, ctx)? {
            ys.push(sqrt(&t)?);
        }
        let mut out = Vec::new();
        for y in [neg(&ys[0]), neg(&ys[1]), ys[0].clone(), ys[1].clone()] {
            out.push(shift(y)?);
        }
        return Ok(out);
    }
    if g.is_zero() {
        let mut out = vec![shift(n(0))?];
        for y in cubic_roots(&[f, e, n(0), n(1)], ctx)? {
            out.push(shift(y)?);
        }
        return Ok(out);
    }
    let e2 = try_pow(&e, &n(2), lim)?;
    let p = try_sub(&neg(&try_div(&e2, &n(12), lim)?), &g, lim)?;
    let q = try_sub(
        &try_add(
            &neg(&try_div(&try_mul(&e2, &e, lim)?, &n(108), lim)?),
            &try_div(&try_mul(&e, &g, lim)?, &n(3), lim)?,
            lim,
        )?,
        &try_div(&try_pow(&f, &n(2), lim)?, &n(8), lim)?,
        lim,
    )?;
    let th = r(1, 3);
    let e56 = try_mul(&r(-5, 6), &e, lim)?;
    let y = if p.is_zero() {
        try_sub(&e56, &try_pow(&q, &th, lim)?, lim)?
    } else {
        let root = sqrt(&try_add(
            &try_div(&try_pow(&q, &n(2), lim)?, &n(4), lim)?,
            &try_div(&try_pow(&p, &n(3), lim)?, &n(27), lim)?,
            lim,
        )?)?;
        let rr = try_add(&neg(&try_div(&q, &n(2), lim)?), &root, lim)?;
        let u = try_pow(&rr, &th, lim)?;
        try_sub(
            &try_add(&e56, &u, lim)?,
            &try_div(&try_div(&p, &u, lim)?, &n(3), lim)?,
            lim,
        )?
    };
    let w = sqrt(&try_add(&e, &try_mul(&n(2), &y, lim)?, lim)?)?;
    let arg1 = try_add(&try_mul(&n(3), &e, lim)?, &try_mul(&n(2), &y, lim)?, lim)?;
    let arg2 = try_div(&try_mul(&n(2), &f, lim)?, &w, lim)?;
    let mut out = Vec::new();
    for sgn in [-1i64, 1] {
        let rt = sqrt(&neg(&try_add(&arg1, &try_mul(&n(sgn), &arg2, lim)?, lim)?))?;
        for t in [-1i64, 1] {
            let v = try_div(
                &try_sub(&try_mul(&n(sgn), &w, lim)?, &try_mul(&n(t), &rt, lim)?, lim)?,
                &n(2),
                lim,
            )?;
            out.push(shift(v)?);
        }
    }
    Ok(out)
}

/// y_j = w^j*u - p/(3*w^j*u) - shift for the cube roots of unity w^j.
fn cube_family(u: &Expr, p: &Expr, shift: &Expr, ctx: &Context) -> R<Vec<Expr>> {
    let lim = &ctx.limits;
    let s3 = try_mul(
        &try_pow(&Expr::int(3), &Expr::rational(1, 2), lim)?,
        &Expr::i(),
        lim,
    )?;
    let w1 = try_div(&try_add(&Expr::int(-1), &s3, lim)?, &Expr::int(2), lim)?;
    let w2 = try_div(&try_sub(&Expr::int(-1), &s3, lim)?, &Expr::int(2), lim)?;
    let mut out = Vec::new();
    for w in [Expr::int(1), w1, w2] {
        let wu = try_mul(&w, u, lim)?;
        let mut y = wu.clone();
        if !p.is_zero() {
            y = try_sub(
                &y,
                &try_div(p, &try_mul(&Expr::int(3), &wu, lim)?, lim)?,
                lim,
            )?;
        }
        out.push(try_sub(&y, shift, lim)?);
    }
    Ok(out)
}

/// Roots of c_n*x^n + c_0: r*w^k with r = (-c_0/c_n)^(1/n), w = exp(2*pi*1i/n), k = 0..n-1.
fn binomial_roots(c0: &Expr, cn: &Expr, n: usize, ctx: &Context) -> R<Vec<Expr>> {
    let lim = &ctx.limits;
    let rad = distribute_neg(&neg(&try_div(c0, cn, lim)?), ctx)?;
    let r = try_pow(&rad, &Expr::rational(1, n as i64), lim)?;
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let ang = try_mul(&Expr::rational(2 * k as i64, n as i64), &Expr::pi(), lim)?;
        let w = try_add(
            &apply_fn(&Func::Cos, std::slice::from_ref(&ang), lim)?,
            &try_mul(&Expr::i(), &apply_fn(&Func::Sin, &[ang], lim)?, lim)?,
            lim,
        )?;
        out.push(try_mul(&w, &r, lim)?);
    }
    Ok(out)
}

/// `p` in the bound symbol of root objects: z (z1, z2, ... when z is free in p).
fn root_poly(p: &Expr, x: &str) -> R<(Expr, Expr)> {
    let used = free_symbols(p);
    let mut n = 0;
    let name = loop {
        let c = if n == 0 {
            "z".to_string()
        } else {
            format!("z{n}")
        };
        if c == x || !used.contains(&c) {
            break c;
        }
        n += 1;
    };
    let z = Expr::sym(&name);
    Ok((subs_map(p, &[(Expr::sym(x), z.clone())])?, z))
}

/// Distinct roots of the polynomial `p` in x (None: not a polynomial in x).
fn poly_roots(p: &Expr, x: &str, st: &St<'_>) -> R<Option<Vec<Expr>>> {
    let ctx = st.ctx;
    let lim = &ctx.limits;
    let Some(c) = coeffs_in(p, x, ctx)? else {
        return Ok(None);
    };
    if c.len() <= 1 {
        return Ok(Some(Vec::new()));
    }
    if c.len() - 1 > crate::rootof::MAX_ROOT_DEGREE {
        return Err(invalid("Polynomial degree is too large for solve."));
    }
    let names = [x.to_string()];
    let fs = crate::factor::factor_expr(p, Some(&names), ctx)?;
    let mut out: Vec<Expr> = Vec::new();
    for f in &fs {
        ctx.check_cancel()?;
        let base = match f.node() {
            Node::Pow(b, e) if e.as_number().and_then(|n| n.to_ibig()).is_some() => b.clone(),
            _ => f.clone(),
        };
        if !has_sym(&base, x) {
            continue;
        }
        let Some(fc) = coeffs_in(&base, x, ctx)? else {
            return Ok(None);
        };
        let deg = fc.len() - 1;
        let rs = match deg {
            1 if fc[1].is_one() => vec![distribute_neg(&neg(&fc[0]), ctx)?],
            1 => vec![tidy(&neg(&try_div(&fc[0], &fc[1], lim)?), ctx)?],
            2 if fc[1].is_zero() => {
                let rad = distribute_neg(&neg(&try_div(&fc[0], &fc[2], lim)?), ctx)?;
                let s = try_pow(&rad, &Expr::rational(1, 2), lim)?;
                vec![neg(&s), s]
            }
            2 => crate::rootof::quadratic_roots(&fc[2], &fc[1], &fc[0], ctx)?,
            _ if deg >= 3
                && fc[1..deg].iter().all(Expr::is_zero)
                && !(fc[0].as_number().is_some() && fc[deg].as_number().is_some()) =>
            {
                binomial_roots(&fc[0], &fc[deg], deg, ctx)?
            }
            3 if st.opts.max_degree >= 3 => cubic_roots(&fc, ctx)?,
            4 if st.opts.max_degree >= 4 && fc.iter().all(|c| exact_number(c).is_some()) => {
                quartic_roots(&fc, ctx)?
            }
            _ if deg > crate::rootof::MAX_ROOT_DEGREE => {
                return Err(invalid("Polynomial degree is too large for solve."));
            }
            _ => {
                let (pz, z) = root_poly(&base, x)?;
                (1..=deg)
                    .map(|k| Expr::call("root", vec![pz.clone(), z.clone(), Expr::int(k as i64)]))
                    .collect()
            }
        };
        for r in rs {
            if !out.contains(&r) {
                out.push(r);
            }
        }
    }
    // Constant roots in ascending (real, imaginary) order; others keep the factor order.
    let keyed: Option<Vec<(f64, f64)>> = out
        .iter()
        .map(|r| match crate::rootof::root_objects(r).is_empty() {
            true => value_of(r, ctx),
            false => None,
        })
        .collect();
    if let Some(keys) = keyed {
        let mut pairs: Vec<_> = keys.into_iter().zip(out).collect();
        pairs.sort_by(|a, b| {
            let ka = (a.0.1.abs() > 1e-12, a.0.0, a.0.1);
            let kb = (b.0.1.abs() > 1e-12, b.0.0, b.0.1);
            ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
        });
        out = pairs.into_iter().map(|(_, r)| r).collect();
    }
    Ok(Some(out))
}

// ---------------------------------------------------------------- isolation

/// Generators of `f` (as a polynomial) that contain x.
fn x_generators(f: &Expr, x: &str, ctx: &Context) -> R<Vec<Expr>> {
    let mut gens = Gens::new();
    to_poly(f, &mut gens, ctx)?;
    Ok(gens.list.into_iter().filter(|g| has_sym(g, x)).collect())
}

fn rat_of(e: &Expr) -> Option<(i64, i64)> {
    let n = e.as_number()?;
    if !n.is_real() {
        return None;
    }
    let p = i64::try_from(n.re.numerator()).ok()?;
    let q = i64::try_from(&dashu_int::IBig::from(n.re.denominator().clone())).ok()?;
    Some((p, q))
}

fn gcd(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Largest exponent of the base generator in `common_base` (larger: UNABLE, no huge polynomial).
const MAX_BASE_EXP: i128 = 4096;

/// p*l/q as an exponent of the base generator, bounded (`UNABLE` on overflow).
fn base_exp(p: i64, l: i128, q: i64, div: i128) -> R<i64> {
    let k = (p as i128)
        .checked_mul(l)
        .map(|v| v / q as i128 / div)
        .filter(|k| k.abs() <= MAX_BASE_EXP)
        .ok_or_else(|| invalid(UNABLE))?;
    i64::try_from(k).map_err(|_| invalid(UNABLE))
}

/// Least common multiple of the denominators, `None` past 64 or on overflow.
fn lcm_den<'a>(qs: impl Iterator<Item = &'a i64>) -> Option<i128> {
    let mut acc: i128 = 1;
    for q in qs {
        let q = *q as i128;
        acc = (acc / gcd(acc, q)).checked_mul(q)?.abs();
        if acc > 64 {
            return None;
        }
    }
    Some(acc)
}

/// Split `u` = a*x + b with rational a (None otherwise).
fn linear_in(u: &Expr, x: &str, ctx: &Context) -> R<Option<((i64, i64), Expr)>> {
    let Some(c) = coeffs_in(u, x, ctx)? else {
        return Ok(None);
    };
    if c.len() != 2 {
        return Ok(None);
    }
    Ok(rat_of(&c[1]).map(|a| (a, c[0].clone())))
}

/// Rewrite generators that are powers of one base generator: x^(p/q) -> t^(p*L/q) for
/// x = t^L, exp(a*x + b) -> exp(b)*t^(a*L) for exp(x/L) = t. Returns (polynomial in t, base).
fn common_base(
    f: &Expr,
    gens: &[Expr],
    x: &str,
    t: &Expr,
    ctx: &Context,
) -> R<Option<(Expr, Expr)>> {
    let lim = &ctx.limits;
    let xe = Expr::sym(x);
    // Powers of x.
    let mut qs: Vec<(Expr, i64, i64)> = Vec::new();
    let mut all_pow = true;
    for g in gens {
        match g.node() {
            Node::Sym(_) => qs.push((g.clone(), 1, 1)),
            Node::Pow(b, e) if *b == xe => match rat_of(e) {
                Some((p, q)) => qs.push((g.clone(), p, q)),
                None => all_pow = false,
            },
            _ => all_pow = false,
        }
    }
    if all_pow && !qs.is_empty() {
        let Some(l) = lcm_den(qs.iter().map(|(_, _, q)| q)) else {
            return Ok(None);
        };
        let mut pairs = Vec::new();
        for (g, p, q) in &qs {
            pairs.push((
                g.clone(),
                try_pow(t, &Expr::int(base_exp(*p, l, *q, 1)?), lim)?,
            ));
        }
        let base = try_pow(&xe, &Expr::rational(1, l as i64), lim)?;
        return Ok(Some((subs_map(f, &pairs)?, base)));
    }
    // exp(a*x + b) with rational a.
    let mut lin: Vec<(Expr, (i64, i64), Expr)> = Vec::new();
    for g in gens {
        let Node::Fn(Func::Exp, a) = g.node() else {
            return Ok(None);
        };
        let Some((r, b)) = linear_in(&a[0], x, ctx)? else {
            return Ok(None);
        };
        lin.push((g.clone(), r, b));
    }
    let Some(l) = lcm_den(lin.iter().map(|(_, (_, q), _)| q)) else {
        return Ok(None);
    };
    let mut num_gcd: i128 = 0;
    for (_, (p, q), _) in &lin {
        let m = (*p as i128).checked_mul(l).ok_or_else(|| invalid(UNABLE))? / *q as i128;
        num_gcd = gcd(num_gcd, m);
    }
    if num_gcd == 0 {
        return Ok(None);
    }
    let mut pairs = Vec::new();
    for (g, (p, q), b) in &lin {
        let k = base_exp(*p, l, *q, num_gcd)?;
        let eb = apply_fn(&Func::Exp, std::slice::from_ref(b), lim)?;
        pairs.push((
            g.clone(),
            try_mul(&eb, &try_pow(t, &Expr::int(k), lim)?, lim)?,
        ));
    }
    let base = apply_fn(
        &Func::Exp,
        &[try_mul(
            &Expr::rational(
                i64::try_from(num_gcd).map_err(|_| invalid(UNABLE))?,
                l as i64,
            ),
            &xe,
            lim,
        )?],
        lim,
    )?;
    Ok(Some((subs_map(f, &pairs)?, base)))
}

/// A*u^(1/q) + B = 0 with A, B free of radicals in x: u*A^q - (-B)^q = 0 (candidates are
/// checked against the original equation afterwards).
fn radical_square(f: &Expr, gens: &[Expr], x: &str, t: &Expr, ctx: &Context) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let xe = Expr::sym(x);
    let rads: Vec<&Expr> = gens.iter().filter(|g| **g != xe).collect();
    if rads.len() != 1 || gens.len() != 2 {
        return Ok(None);
    }
    let g = rads[0];
    let Node::Pow(u, e) = g.node() else {
        return Ok(None);
    };
    let Some((1, q)) = rat_of(e) else {
        return Ok(None);
    };
    if !(2..=4).contains(&q) || *u == xe {
        return Ok(None);
    }
    let tn = "'t";
    let p = subs_map(f, &[(g.clone(), t.clone())])?;
    let Some(c) = coeffs_in(&p, tn, ctx)? else {
        return Ok(None);
    };
    if c.len() != 2 {
        return Ok(None);
    }
    let lhs = try_mul(u, &try_pow(&c[1], &Expr::int(q), lim)?, lim)?;
    let rhs = try_pow(&neg(&c[0]), &Expr::int(q), lim)?;
    let r = crate::poly::expand_expr(&try_sub(&lhs, &rhs, lim)?, Default::default(), ctx)?;
    Ok(Some(r))
}

/// sin/cos pairs: cos(2u) with sin(u) or cos(u); a*sin(u) + b*cos(u) = 0 as tan(u) = -b/a.
fn trig_rewrite(f: &Expr, gens: &[Expr], ctx: &Context) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    if gens.len() != 2 {
        return Ok(None);
    }
    let arg = |g: &Expr| match g.node() {
        Node::Fn(fu @ (Func::Sin | Func::Cos), a) => Some((fu.clone(), a[0].clone())),
        _ => None,
    };
    let (Some((f0, a0)), Some((f1, a1))) = (arg(&gens[0]), arg(&gens[1])) else {
        return Ok(None);
    };
    // cos(2u) with sin(u)/cos(u)
    for (fs, us, fd, ud, gd) in [
        (&f0, &a0, &f1, &a1, &gens[1]),
        (&f1, &a1, &f0, &a0, &gens[0]),
    ] {
        if *fd == Func::Cos && *ud == try_mul(&Expr::int(2), us, lim)? {
            let g = apply_fn(fs, std::slice::from_ref(us), lim)?;
            let g2 = try_pow(&g, &Expr::int(2), lim)?;
            let rep = match fs {
                Func::Sin => try_sub(&Expr::int(1), &try_mul(&Expr::int(2), &g2, lim)?, lim)?,
                _ => try_sub(&try_mul(&Expr::int(2), &g2, lim)?, &Expr::int(1), lim)?,
            };
            return Ok(Some(subs_map(f, &[(gd.clone(), rep)])?));
        }
    }
    // a*sin(u) + b*cos(u) (homogeneous, linear)
    if a0 == a1 && f0 != f1 {
        let mut g = Gens::with(gens);
        let p = to_poly(f, &mut g, ctx)?;
        let linear = p
            .terms
            .keys()
            .all(|m| m.iter().sum::<u32>() == 1 && m.iter().all(|&e| e <= 1));
        if linear && g.list.len() == 2 {
            let (s, c) = if f0 == Func::Sin {
                (&gens[0], &gens[1])
            } else {
                (&gens[1], &gens[0])
            };
            let tan = apply_fn(&Func::Tan, std::slice::from_ref(&a0), lim)?;
            // f = a*s + b*c -> a*tan + b
            let r = subs_map(f, &[(s.clone(), tan), (c.clone(), Expr::int(1))])?;
            return Ok(Some(r));
        }
    }
    Ok(None)
}

/// Solutions of f(x) = 0 (no verification yet).
fn solve_rec(f: &Expr, x: &str, st: &mut St<'_>, depth: usize) -> R<Vec<Sol>> {
    let ctx = st.ctx;
    if depth > MAX_DEPTH {
        return Err(SymError::TooDeep { limit: MAX_DEPTH });
    }
    ctx.check_cancel()?;
    if !has_sym(f, x) {
        return Ok(Vec::new());
    }
    let (num, _) = numden_expr(f, ctx)?;
    if let Some(rs) = poly_roots(&num, x, st)? {
        let mut out = Vec::new();
        for r in rs {
            let cond = linear_condition(&num, x, ctx)?;
            out.push(Sol { val: r, cond });
        }
        return Ok(out);
    }
    let gens = x_generators(&num, x, ctx)?;
    let t = Expr::sym("'t");
    if gens.len() == 1 {
        let g = &gens[0];
        let p = subs_map(&num, &[(g.clone(), t.clone())])?;
        return solve_via(&p, &t, g, x, st, depth);
    }
    if let Some(r) = radical_square(&num, &gens, x, &t, ctx)? {
        return solve_rec(&r, x, st, depth + 1);
    }
    if let Some((p, base)) = common_base(&num, &gens, x, &t, ctx)?
        && !has_sym(&p, x)
    {
        return solve_via(&p, &t, &base, x, st, depth);
    }
    if let Some(g) = trig_rewrite(&num, &gens, ctx)?
        && x_generators(&g, x, ctx)?.len() == 1
    {
        return solve_rec(&g, x, st, depth + 1);
    }
    Err(invalid(UNABLE))
}

const UNABLE: &str = "Unable to find explicit solution.";

/// The coefficient condition of a linear equation with symbolic leading coefficient.
fn linear_condition(num: &Expr, x: &str, ctx: &Context) -> R<Expr> {
    if let Some(c) = coeffs_in(num, x, ctx)?
        && c.len() == 2
        && c[1].as_number().is_none()
    {
        return Ok(Expr::rel(RelOp::Ne, &c[1], &Expr::int(0)));
    }
    Ok(Expr::boolean(true))
}

/// Solve p(t) = 0 for t, then g(x) = t_k for x.
fn solve_via(p: &Expr, t: &Expr, g: &Expr, x: &str, st: &mut St<'_>, depth: usize) -> R<Vec<Sol>> {
    let tn = symbol_name(t).unwrap_or_else(|| "'t".to_string());
    let (p, _) = numden_expr(p, st.ctx)?;
    let Some(ts) = poly_roots(&p, &tn, st)? else {
        return Err(invalid(UNABLE));
    };
    let mut out = Vec::new();
    for tk in ts {
        for s in invert(g, &tk, x, st, depth)? {
            out.push(s);
        }
    }
    Ok(out)
}

/// Principal range of the inverse function `fu` (Re for asin/acos/atan/acosh, Im for asinh/atanh).
fn in_principal_range(fu: &Func, re: f64, im: f64) -> bool {
    use std::f64::consts::{FRAC_PI_2, PI};
    let eps = 1e-12;
    match fu {
        Func::Asin | Func::Atan => re.abs() <= FRAC_PI_2 + eps,
        Func::Acos => (-eps..=PI + eps).contains(&re),
        Func::Asinh | Func::Atanh => im.abs() <= FRAC_PI_2 + eps,
        Func::Acosh => re >= -eps && (-PI - eps..=PI + eps).contains(&im),
        _ => true,
    }
}

/// Largest numerator p whose p branches of v^(q/p) are enumerated.
const MAX_POWER_BRANCHES: i64 = 16;

/// Candidates of b^e = v: v^(1/e) and, for a rational e = p/q and a constant v, all
/// (v^(1/p)*w^j)^q with w = exp(2*pi*1i/p) (the residual check keeps the true ones).
fn power_branches(v: &Expr, e: &Expr, ctx: &Context) -> R<Vec<Expr>> {
    let lim = &ctx.limits;
    let principal = try_pow(v, &try_div(&Expr::int(1), e, lim)?, lim)?;
    let Some((p, q)) = rat_of(e) else {
        return Ok(vec![principal]);
    };
    let np = p.unsigned_abs() as i64;
    if q == 1 || np <= 1 || np > MAX_POWER_BRANCHES || !free_symbols(v).is_empty() {
        return Ok(vec![principal]);
    }
    // (v^(1/p)*w^j)^q = v^(q/p)*exp(pi*1i*m/p) with m = 2*j*q reduced to (-p, p].
    let qs = if p < 0 { -q } else { q };
    let rq = try_pow(
        &try_pow(v, &Expr::rational(1, np), lim)?,
        &Expr::int(qs),
        lim,
    )?;
    let mut out = vec![principal];
    for j in 1..np {
        let mut m = (2 * j * qs).rem_euclid(2 * np);
        if m > np {
            m -= 2 * np;
        }
        let ang = try_mul(&Expr::rational(m, np), &Expr::pi(), lim)?;
        let w = apply_fn(&Func::Exp, &[try_mul(&Expr::i(), &ang, lim)?], lim)?;
        let c = try_mul(&rq, &w, lim)?;
        if !out.contains(&c) {
            out.push(c);
        }
    }
    Ok(out)
}

fn pi_k(k: &Expr, factor: i64, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    try_mul(&try_mul(&Expr::int(factor), &Expr::pi(), lim)?, k, lim)
}

/// Solutions of g(x) = v.
fn invert(g: &Expr, v: &Expr, x: &str, st: &mut St<'_>, depth: usize) -> R<Vec<Sol>> {
    let ctx = st.ctx;
    let lim = &ctx.limits;
    let rc = st.opts.return_conditions;
    let xe = Expr::sym(x);
    if *g == xe {
        return Ok(vec![Sol::plain(v.clone())]);
    }
    // Inner argument u and the candidate values of u (with conditions).
    let mut targets: Vec<(Expr, Sol)> = Vec::new();
    let f1 = |f: Func, a: &Expr| apply_fn(&f, std::slice::from_ref(a), lim);
    match g.node() {
        Node::Pow(b, e) if !has_sym(e, x) => {
            if v.is_zero() && matches!(e.as_number(), Some(n) if n.re < dashu_ratio::RBig::ZERO) {
                return Ok(Vec::new());
            }
            for c in power_branches(v, e, ctx)? {
                targets.push((b.clone(), Sol::plain(c)));
            }
        }
        Node::Pow(b, e) if !has_sym(b, x) => {
            if v.is_zero() {
                return Ok(Vec::new());
            }
            if !rc
                && let (Some(bn), Some(_)) = (b.as_number(), v.as_number())
                && bn.is_real()
            {
                for n in std::iter::once(0i64).chain((1..=64).flat_map(|k| [k, -k])) {
                    if try_pow(b, &Expr::int(n), lim)? == *v {
                        let eq = try_sub(e, &Expr::int(n), lim)?;
                        return solve_rec(&eq, x, st, depth + 1);
                    }
                }
            }
            let lb = if b.is_const(crate::expr::Const::E) {
                Expr::int(1)
            } else {
                f1(Func::Log, b)?
            };
            let mut lv = f1(Func::Log, v)?;
            let mut cond = Expr::boolean(true);
            if rc {
                let k = st.param();
                lv = try_add(&lv, &try_mul(&pi_k(&k, 2, ctx)?, &Expr::i(), lim)?, lim)?;
                cond = int_cond(&k);
            }
            targets.push((
                e.clone(),
                Sol {
                    val: try_div(&lv, &lb, lim)?,
                    cond,
                },
            ));
        }
        Node::Fn(fu, a) if a.len() == 1 => {
            let u = a[0].clone();
            let mut push = |val: Expr, cond: Expr| targets.push((u.clone(), Sol { val, cond }));
            match fu {
                Func::Exp => {
                    if v.is_zero() {
                        return Ok(Vec::new());
                    }
                    let lv = f1(Func::Log, v)?;
                    if rc {
                        let k = st.param();
                        let val =
                            try_add(&lv, &try_mul(&pi_k(&k, 2, ctx)?, &Expr::i(), lim)?, lim)?;
                        push(val, int_cond(&k));
                    } else {
                        push(lv, Expr::boolean(true));
                    }
                }
                Func::Log => push(f1(Func::Exp, v)?, Expr::boolean(true)),
                Func::Abs => {
                    let c = if rc && !free_symbols(v).is_empty() {
                        let ge = Expr::rel(RelOp::Ge, v, &Expr::int(0));
                        let mut probe = ctx.clone();
                        if crate::logic::is_always(&ge, crate::logic::Unknown::False, &mut probe)
                            .unwrap_or(false)
                        {
                            Expr::boolean(true)
                        } else {
                            ge
                        }
                    } else {
                        Expr::boolean(true)
                    };
                    push(v.clone(), c.clone());
                    if !v.is_zero() {
                        push(neg(v), c);
                    }
                }
                Func::Sin | Func::Cos | Func::Sinh | Func::Cosh => {
                    let hyper = matches!(fu, Func::Sinh | Func::Cosh);
                    let is_sin = matches!(fu, Func::Sin | Func::Sinh);
                    let inv = match fu {
                        Func::Sin => Func::Asin,
                        Func::Cos => Func::Acos,
                        Func::Sinh => Func::Asinh,
                        _ => Func::Acosh,
                    };
                    let a0 = f1(inv, v)?;
                    // second branch: pi - asin(v) (pi*i - asinh(v)), -acos(v) (-acosh(v))
                    let pi = if hyper {
                        try_mul(&Expr::pi(), &Expr::i(), lim)?
                    } else {
                        Expr::pi()
                    };
                    let a1 = if is_sin {
                        try_sub(&pi, &a0, lim)?
                    } else {
                        neg(&a0)
                    };
                    let unit = if hyper { Expr::i() } else { Expr::int(1) };
                    let special = v.is_zero() || v.is_one() || *v == Expr::int(-1);
                    if rc {
                        let k = st.param();
                        let c = int_cond(&k);
                        let per = |m: i64| -> R<Expr> { try_mul(&pi_k(&k, m, ctx)?, &unit, lim) };
                        if v.is_zero() {
                            push(try_add(&a0, &per(1)?, lim)?, c);
                        } else if special && !(hyper && is_sin) {
                            push(try_add(&a0, &per(2)?, lim)?, c);
                        } else {
                            push(try_add(&a0, &per(2)?, lim)?, c.clone());
                            push(try_add(&a1, &per(2)?, lim)?, c);
                        }
                    } else if (hyper && is_sin) || special {
                        push(a0, Expr::boolean(true));
                    } else {
                        push(a0, Expr::boolean(true));
                        push(a1, Expr::boolean(true));
                    }
                }
                Func::Tan | Func::Tanh => {
                    // tanh(u) = +-1 and tan(u) = +-1i have no solution (atanh(+-1) is infinite).
                    let pole = match fu {
                        Func::Tan => Expr::i(),
                        _ => Expr::int(1),
                    };
                    if *v == pole || *v == neg(&pole) {
                        return Ok(Vec::new());
                    }
                    let inv = if *fu == Func::Tan {
                        Func::Atan
                    } else {
                        Func::Atanh
                    };
                    let a0 = f1(inv, v)?;
                    if rc {
                        let k = st.param();
                        let mut per = pi_k(&k, 1, ctx)?;
                        if *fu == Func::Tanh {
                            per = try_mul(&per, &Expr::i(), lim)?;
                        }
                        push(try_add(&a0, &per, lim)?, int_cond(&k));
                    } else {
                        push(a0, Expr::boolean(true));
                    }
                }
                Func::Cot | Func::Sec | Func::Csc | Func::Coth | Func::Sech | Func::Csch => {
                    if v.is_zero() && !matches!(fu, Func::Cot | Func::Coth) {
                        return Ok(Vec::new());
                    }
                    let base = match fu {
                        Func::Cot => Func::Tan,
                        Func::Sec => Func::Cos,
                        Func::Csc => Func::Sin,
                        Func::Coth => Func::Tanh,
                        Func::Sech => Func::Cosh,
                        _ => Func::Sinh,
                    };
                    if v.is_zero() {
                        // cot(u) = 0: u = pi/2 (+ pi*k)
                        let half = if *fu == Func::Cot {
                            try_div(&Expr::pi(), &Expr::int(2), lim)?
                        } else {
                            try_div(&try_mul(&Expr::pi(), &Expr::i(), lim)?, &Expr::int(2), lim)?
                        };
                        if rc {
                            // pi/2 + pi*k, (pi/2 + pi*k)*1i
                            let k = st.param();
                            let fam = try_add(
                                &try_div(&Expr::pi(), &Expr::int(2), lim)?,
                                &pi_k(&k, 1, ctx)?,
                                lim,
                            )?;
                            let fam = match fu {
                                Func::Cot => fam,
                                _ => try_mul(&fam, &Expr::i(), lim)?,
                            };
                            push(fam, int_cond(&k));
                        } else {
                            push(half, Expr::boolean(true));
                        }
                    } else {
                        let g2 = f1(base, &u)?;
                        let inv_v = try_div(&Expr::int(1), v, lim)?;
                        return invert(&g2, &inv_v, x, st, depth + 1);
                    }
                }
                Func::Asin | Func::Acos | Func::Atan | Func::Asinh | Func::Acosh | Func::Atanh => {
                    if let Some((re, im)) = value_of(v, ctx)
                        && !in_principal_range(fu, re, im)
                    {
                        return Ok(Vec::new());
                    }
                    let fwd = match fu {
                        Func::Asin => Func::Sin,
                        Func::Acos => Func::Cos,
                        Func::Atan => Func::Tan,
                        Func::Asinh => Func::Sinh,
                        Func::Acosh => Func::Cosh,
                        _ => Func::Tanh,
                    };
                    push(f1(fwd, v)?, Expr::boolean(true));
                }
                _ => return Err(invalid(UNABLE)),
            }
        }
        _ => return Err(invalid(UNABLE)),
    }
    let mut out = Vec::new();
    for (u, s) in targets {
        if u == xe {
            out.push(s);
            continue;
        }
        let eq = try_sub(&u, &s.val, lim)?;
        for r in solve_rec(&eq, x, st, depth + 1)? {
            out.push(Sol {
                val: r.val,
                cond: and_cond(&s.cond, &r.cond),
            });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- driver

/// Bases b (containing x) of the negative powers b^-n in `e` (iterative walk).
pub(crate) fn pole_bases(e: &Expr, x: &str) -> Vec<Expr> {
    let mut out: Vec<Expr> = Vec::new();
    let mut stack = vec![e.clone()];
    while let Some(t) = stack.pop() {
        if let Node::Pow(b, ex) = t.node()
            && has_sym(b, x)
            && matches!(ex.as_number(), Some(n) if n.re < dashu_ratio::RBig::ZERO)
            && !out.contains(b)
        {
            out.push(b.clone());
        }
        stack.extend(t.node().children().cloned());
    }
    out
}

/// Is the value `v` of the unknown `x` excluded by an assumption on `x` (s2 systems)?
pub(crate) fn violates_assumptions(x: &str, v: &Expr, ctx: &Context) -> bool {
    ctx.assumptions
        .of(x)
        .iter()
        .any(|a| holds_at(a, x, v, ctx) == Some(false))
}

/// Strips an outer positive integer power (and numeric factors around it) so `(x + 1)^5000 == 0`
/// reduces to `x + 1 == 0` without expanding.
fn strip_outer_power(e: &Expr, x: &str) -> Expr {
    let mut cur = e.clone();
    loop {
        match cur.node() {
            Node::Pow(b, exp)
                if has_sym(b, x)
                    && exp
                        .as_number()
                        .and_then(|n| n.to_ibig())
                        .is_some_and(|k| k > dashu_int::IBig::ZERO) =>
            {
                cur = b.clone();
            }
            Node::Mul(fs) => {
                let mut with_x = fs.iter().filter(|f| has_sym(f, x));
                if let (Some(only), None) = (with_x.next(), with_x.next())
                    && matches!(only.node(), Node::Pow(..))
                    && fs.iter().all(|f| f == only || f.as_number().is_some())
                {
                    cur = only.clone();
                    continue;
                }
                break;
            }
            _ => break,
        }
    }
    cur
}

/// Solutions of `eqn` (an expression = 0 or an `==` equation) for `x`, checked and filtered.
/// Returns (solutions, conditions, parameters).
pub fn solve_expr(
    eqn: &Expr,
    x: &str,
    opts: &SolveOpts,
    ctx: &Context,
) -> R<(Vec<Expr>, Vec<Expr>, Vec<Expr>)> {
    let lim = &ctx.limits;
    let f0 = strip_outer_power(&equation_expr(eqn, ctx)?, x);
    if crate::ratfun::poly_degree_bound(&f0, x).is_some_and(|d| d > crate::rootof::MAX_ROOT_DEGREE)
    {
        return Err(invalid("Polynomial degree is too large for solve."));
    }
    let f = tidy(&f0, ctx)?;
    if f.is_zero() {
        // Every x solves the equation except any poles of f0.
        let mut cond = Expr::boolean(true);
        if opts.return_conditions {
            let mut dens = pole_bases(&f0, x);
            let (_, den) = numden_expr(&f0, ctx)?;
            if has_sym(&den, x) && !dens.contains(&den) {
                dens.push(den);
            }
            for d in dens {
                let ne = match coeffs_in(&d, x, ctx)? {
                    Some(cs) if cs.len() == 2 => {
                        let root = try_div(&try_mul(&Expr::int(-1), &cs[0], lim)?, &cs[1], lim)?;
                        Expr::rel(RelOp::Ne, &Expr::sym(x), &root)
                    }
                    _ => Expr::rel(RelOp::Ne, &d, &Expr::int(0)),
                };
                cond = and_cond(&cond, &ne);
            }
        }
        return Ok((vec![Expr::sym(x)], vec![cond], Vec::new()));
    }
    let mut st = St {
        opts: opts.clone(),
        params: Vec::new(),
        avoid: free_symbols(&f),
        ctx,
    };
    let raw = solve_rec(&f, x, &mut st, 0)?;
    // Roots of a polynomial numerator are exact by construction (no branch check; vpa of
    // nested quartic radicals can lose the residual's digits).
    let poly_eq = coeffs_in(&numden_expr(&f, ctx)?.0, x, ctx)?.is_some();
    // Denominators of the equation as given: tidying (and numden) cancel poles
    // ((x - 1)^2/(x - 1)), so the bases of negative powers are checked one by one.
    let (_, den) = numden_expr(&f0, ctx)?;
    let mut dens: Vec<Expr> = pole_bases(&f0, x);
    if has_sym(&den, x) && !dens.contains(&den) {
        dens.push(den);
    }
    let assumptions = match opts.ignore_properties {
        true => Vec::new(),
        false => ctx.assumptions.of(x),
    };
    let mut sols: Vec<Sol> = Vec::new();
    for s in raw {
        ctx.check_cancel()?;
        let val = finish(&s.val, !st.params.is_empty(), ctx)?;
        if non_finite(&val, ctx) {
            continue;
        }
        let mut cond = s.cond;
        let fam: Vec<&Expr> = st
            .params
            .iter()
            .filter(|k| has_sym(&val, &symbol_name(k).unwrap_or_default()))
            .collect();
        let at = |kv: i64| -> R<Expr> {
            let ks: Vec<(Expr, Expr)> = st
                .params
                .iter()
                .map(|k| (k.clone(), Expr::int(kv)))
                .collect();
            subs_map(&val, &ks)
        };
        let pole = |v: &Expr| dens.iter().any(|d| zero_at(d, x, v, ctx) == Some(true));
        let branch_ok =
            |v: &Expr| poly_eq || opts.ignore_analytic || zero_at(&f, x, v, ctx) != Some(false);
        if fam.len() == 1 {
            // One family: branch check at k = 0, 1, 2 (any member solving the equation keeps
            // it); members k = -2..2 at a pole are excluded in the conditions.
            let mut good = false;
            let mut bad: Vec<i64> = Vec::new();
            for kv in [0, 1, 2, -1, -2] {
                let vk = at(kv)?;
                if pole(&vk) {
                    bad.push(kv);
                } else if kv >= 0 && !good && branch_ok(&vk) {
                    good = true;
                }
            }
            if !good {
                continue;
            }
            bad.sort_unstable();
            for b in bad {
                cond = and_cond(&cond, &Expr::rel(RelOp::Ne, fam[0], &Expr::int(b)));
            }
        } else {
            // Branch check on the principal value (k = 0).
            let v0 = at(0)?;
            if !branch_ok(&v0) || pole(&v0) {
                continue;
            }
        }
        let want_real = opts.real
            || (!opts.ignore_properties
                && crate::assume::is_real(&Expr::sym(x), ctx) == Some(true));
        let mut val = val;
        if fam.is_empty() {
            if assumptions
                .iter()
                .any(|a| holds_at(a, x, &val, ctx) == Some(false))
            {
                continue;
            }
            if opts.real && is_real_value(&val, ctx) == Some(false) {
                continue;
            }
        } else {
            let mut specialized = false;
            if want_real
                && fam.len() == 1
                && let Some(kn) = symbol_name(fam[0])
                && let Some(c) = coeffs_in(&val, &kn, ctx)?
                && c.len() == 2
                && let (Some((br, bi)), Some((ar, ai))) =
                    (value_of(&c[0], ctx), value_of(&c[1], ctx))
            {
                let tol_a = 1e-12 * (1.0 + ar.hypot(ai));
                let tol_b = 1e-12 * (1.0 + br.hypot(bi));
                if ai.abs() <= tol_a {
                    if bi.abs() > tol_b {
                        continue;
                    }
                } else {
                    let kr = -bi / ai;
                    let ki = kr.round();
                    if (kr - ki).abs() > 1e-9 || !ki.is_finite() || ki.abs() > 1e15 {
                        continue;
                    }
                    let kv = Expr::int(ki as i64);
                    let sv = finish(
                        &subs_map(&val, &[(fam[0].clone(), kv.clone())])?,
                        false,
                        ctx,
                    )?;
                    if non_finite(&sv, ctx)
                        || pole(&sv)
                        || !branch_ok(&sv)
                        || is_real_value(&sv, ctx) == Some(false)
                        || assumptions
                            .iter()
                            .any(|a| holds_at(a, x, &sv, ctx) == Some(false))
                    {
                        continue;
                    }
                    // Specialize cond at k = kv; drop if cond becomes false.
                    let Some(sc) = specialize_cond(&cond, fam[0], &kv, ctx)? else {
                        continue;
                    };
                    val = sv;
                    cond = sc;
                    specialized = true;
                }
            }
            if !specialized {
                let mut ctx_k = ctx.clone();
                for k in &fam {
                    let _ = crate::assume::assume_type(k, "integer", true, &mut ctx_k);
                }
                if assumptions
                    .iter()
                    .any(|a| holds_at(a, x, &val, &ctx_k) == Some(false))
                {
                    continue;
                }
                if opts.real && is_real_value(&val, &ctx_k) == Some(false) {
                    continue;
                }
            }
        }
        if sols.iter().any(|t| t.val == val) {
            continue;
        }
        sols.push(Sol { val, cond });
    }
    if opts.principal {
        sols.truncate(1);
    }
    let _ = lim;
    let used: Vec<Expr> = st
        .params
        .iter()
        .filter(|k| {
            let n = symbol_name(k).unwrap_or_default();
            sols.iter().any(|s| has_sym(&s.val, &n))
        })
        .cloned()
        .collect();
    Ok((
        sols.iter().map(|s| s.val.clone()).collect(),
        sols.into_iter().map(|s| s.cond).collect(),
        used,
    ))
}

fn column(v: Vec<Expr>) -> R<SymArray> {
    if v.is_empty() {
        return Ok(SymArray::empty(0, 1));
    }
    let n = v.len();
    SymArray::from_vec(v, &[n, 1])
}

fn row(v: Vec<Expr>) -> R<SymArray> {
    if v.is_empty() {
        return Ok(SymArray::empty(1, 0));
    }
    let n = v.len();
    SymArray::from_vec(v, &[1, n])
}

fn flag_value(a: &Arg, name: &str) -> R<bool> {
    let bad = || invalid(&format!("Value of '{name}' must be true or false."));
    match a {
        Arg::Logical { data, .. } if data.len() == 1 => Ok(data[0]),
        Arg::Double { re, im: None, .. } if re.len() == 1 && (re[0] == 0.0 || re[0] == 1.0) => {
            Ok(re[0] == 1.0)
        }
        Arg::Sym(s) if s.is_scalar() => match s.data[0].node() {
            Node::Bool(b) => Ok(*b),
            _ if s.data[0].is_zero() => Ok(false),
            _ if s.data[0].is_one() => Ok(true),
            _ => Err(bad()),
        },
        Arg::Text(t) if t.eq_ignore_ascii_case("true") => Ok(true),
        Arg::Text(t) if t.eq_ignore_ascii_case("false") => Ok(false),
        _ => Err(bad()),
    }
}

/// Split `solve` arguments into equations, variables and options.
fn parse_args(args: &[Arg], ctx: &Context) -> R<(Vec<Expr>, Vec<String>, SolveOpts)> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    let mut opts = SolveOpts::default();
    let mut eqns: Vec<Expr> = Vec::new();
    let mut vars: Vec<String> = Vec::new();
    let mut k = 0;
    let mut seen_var = false;
    while k < args.len() {
        if let Arg::Text(name) = &args[k] {
            let Some(val) = args.get(k + 1) else {
                return Err(invalid(&format!(
                    "Name '{name}' must be followed by a value."
                )));
            };
            match name.to_ascii_lowercase().as_str() {
                "returnconditions" => opts.return_conditions = flag_value(val, name)?,
                "real" => opts.real = flag_value(val, name)?,
                "principalvalue" => opts.principal = flag_value(val, name)?,
                "ignoreanalyticconstraints" => opts.ignore_analytic = flag_value(val, name)?,
                "ignoreproperties" => opts.ignore_properties = flag_value(val, name)?,
                "maxdegree" => {
                    let d = match val {
                        Arg::Double { re, .. } if re.len() == 1 => re[0],
                        Arg::Sym(s) if s.is_scalar() => {
                            convert::to_complex(&s.data[0], &ctx.limits)?.0
                        }
                        _ => f64::NAN,
                    };
                    if !(1.0..=4.0).contains(&d) || d.fract() != 0.0 {
                        return Err(invalid(
                            "Value of 'MaxDegree' must be a positive integer from 1 to 4.",
                        ));
                    }
                    opts.max_degree = d as usize;
                }
                _ => {
                    return Err(invalid(&format!(
                        "Invalid argument '{name}'. Valid names are 'ReturnConditions', 'IgnoreAnalyticConstraints', 'IgnoreProperties', 'MaxDegree', 'PrincipalValue', 'Real'."
                    )));
                }
            }
            k += 2;
            continue;
        }
        let s = to_sym(&args[k], ctx)?;
        if k == 0 {
            eqns.extend(s.data.iter().cloned());
        } else {
            seen_var = true;
            for e in s.data.iter() {
                let Some(n) = symbol_name(e) else {
                    return Err(invalid("Solution variables must be symbolic variables."));
                };
                if !vars.contains(&n) {
                    vars.push(n);
                }
            }
        }
        k += 1;
    }
    let _ = seen_var;
    Ok((eqns, vars, opts))
}

/// `solve(eqn[, vars], Name, Value)`.
pub fn solve_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    let (eqns, mut vars, opts) = parse_args(args, ctx)?;
    let eqns: Vec<Expr> = eqns.into_iter().filter(|e| !e.is_zero()).collect();
    if eqns.len() > 1 {
        // s2: systems of equations
        return crate::solve_sys::solve_system_fn(eqns, vars, &opts, nargout, ctx);
    }
    let eqn = eqns.into_iter().next().unwrap_or_else(|| Expr::int(0));
    if vars.is_empty() {
        let s = SymArray::scalar(eqn.clone());
        vars = symvar_n(&s, 1).iter().filter_map(symbol_name).collect();
        if vars.is_empty() {
            // No variable: a constant equation has no solution variable.
            equation_expr(&eqn, ctx)?;
            return Ok((0..nargout.max(1))
                .map(|_| Arg::Sym(SymArray::empty(0, 0)))
                .collect());
        }
    }
    let x = vars[0].clone();
    let (sols, conds, params) = solve_expr(&eqn, &x, &opts, ctx)?;
    let n = sols.len();
    let others: Vec<(String, SymArray)> = vars[1..]
        .iter()
        .map(|v| Ok((v.clone(), column(vec![Expr::sym(v); n])?)))
        .collect::<R<_>>()?;
    let sol_col = column(sols)?;
    let par_row = row(params)?;
    let cond_col = column(conds)?;
    let rc = opts.return_conditions;
    let nv = vars.len();
    if nv == 1 {
        if rc && nargout <= 1 {
            // doc: one output with 'ReturnConditions' is a structure (x, parameters, conditions).
            return Ok(vec![Arg::Struct(vec![
                (x.clone(), Arg::Sym(sol_col)),
                ("parameters".to_string(), Arg::Sym(par_row)),
                ("conditions".to_string(), Arg::Sym(cond_col)),
            ])]);
        }
        if rc && nargout == 2 {
            return Err(invalid(
                "Number of output arguments must match the number of variables plus 2 for parameters and conditions.",
            ));
        }
        let mut out = vec![Arg::Sym(sol_col)];
        if rc {
            out.push(Arg::Sym(par_row));
            out.push(Arg::Sym(cond_col));
        } else if nargout > 1 {
            return Err(invalid(
                "Too many output arguments. Use 'ReturnConditions', true for parameters and conditions.",
            ));
        }
        return Ok(out);
    }
    if nargout <= 1 {
        let mut fields = vec![(x.clone(), Arg::Sym(sol_col))];
        fields.extend(others.into_iter().map(|(n, a)| (n, Arg::Sym(a))));
        if rc {
            fields.push(("parameters".to_string(), Arg::Sym(par_row)));
            fields.push(("conditions".to_string(), Arg::Sym(cond_col)));
        }
        return Ok(vec![Arg::Struct(fields)]);
    }
    let need = nv + if rc { 2 } else { 0 };
    if nargout != need && nargout > nv {
        return Err(invalid(
            "Number of output arguments must match the number of variables.",
        ));
    }
    let mut out = vec![Arg::Sym(sol_col)];
    out.extend(others.into_iter().map(|(_, a)| Arg::Sym(a)));
    if rc {
        out.push(Arg::Sym(par_row));
        out.push(Arg::Sym(cond_col));
    }
    Ok(out)
}

/// Complexity with negative numbers counted (isolate's "simplest solution": 1 before -1).
fn iso_cost(e: &Expr) -> usize {
    let mut neg_count = 0;
    let mut stack = vec![e.clone()];
    while let Some(t) = stack.pop() {
        if let Some(n) = t.as_number()
            && (n.re < dashu_ratio::RBig::ZERO
                || (n.re == dashu_ratio::RBig::ZERO && n.im < dashu_ratio::RBig::ZERO))
        {
            neg_count += 1;
        }
        stack.extend(t.node().children().cloned());
    }
    crate::simplify::complexity(e) * 4 + neg_count
}

/// eqn with `target` replaced by w. A product target c*g that is not found as a whole (inside
/// powers: a*y(t)^2 for a*y(t)) is replaced through its main factor, g = w/c.
fn iso_substitute(eqn: &Expr, target: &Expr, w: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let e = subs_map(eqn, &[(target.clone(), w.clone())])?;
    let Node::Mul(fs) = target.node() else {
        return Ok(e);
    };
    let main = fs
        .iter()
        .rev()
        .find(|f| f.as_number().is_none() && symbol_name(f).is_none())
        .or_else(|| fs.iter().rev().find(|f| f.as_number().is_none()));
    let Some(g) = main else {
        return Ok(e);
    };
    let probe = Expr::sym("'isoprobe");
    if subs_map(&e, &[(g.clone(), probe.clone())])? == e {
        return Ok(e);
    }
    let rest = try_div(target, g, lim)?;
    let gv = try_div(w, &rest, lim)?;
    subs_map(eqn, &[(g.clone(), gv)])
}

/// `isolate(eqn, expr)`: `expr == value` with the simplest solution.
pub fn isolate_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    if args.len() != 2 {
        return Err(invalid(if args.len() < 2 {
            "Not enough input arguments."
        } else {
            "Too many input arguments."
        }));
    }
    let e = to_sym(&args[0], ctx)?;
    let t = to_sym(&args[1], ctx)?;
    let (Some(eqn), Some(target)) = (
        e.data.first().filter(|_| e.is_scalar()).cloned(),
        t.data.first().filter(|_| t.is_scalar()).cloned(),
    ) else {
        return Err(invalid(
            "Input arguments must be a scalar equation and a scalar expression.",
        ));
    };
    let (eqn, x) = match symbol_name(&target) {
        Some(n) => (eqn, n),
        None => {
            if target.as_number().is_some() {
                return Err(invalid(
                    "Second argument must be a variable or an expression.",
                ));
            }
            let w = "'iso".to_string();
            (iso_substitute(&eqn, &target, &Expr::sym(&w), ctx)?, w)
        }
    };
    let (sols, _, _) = solve_expr(&eqn, &x, &SolveOpts::default(), ctx)?;
    let mut best: Option<(usize, Expr)> = None;
    for s in sols {
        let c = iso_cost(&s);
        if best.as_ref().is_none_or(|(b, _)| c < *b) {
            best = Some((c, s));
        }
    }
    let Some((_, s)) = best else {
        let name = crate::print::to_matlab(&target);
        return Err(invalid(&format!(
            "Unable to isolate '{name}' because the equation has no solution."
        )));
    };
    if has_sym(&s, &x) || x.starts_with('\'') && has_sym(&s, &x) {
        return Err(invalid(UNABLE));
    }
    Ok(vec![Arg::Sym(SymArray::scalar(Expr::rel(
        RelOp::Eq,
        &target,
        &s,
    )))])
}

/// `finverse(f[, var])`: the functional inverse g with g(f(x)) = x, in the same variable.
pub fn finverse_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    if args.is_empty() || args.len() > 2 {
        return Err(invalid(if args.is_empty() {
            "Not enough input arguments."
        } else {
            "Too many input arguments."
        }));
    }
    let s = to_sym(&args[0], ctx)?;
    let fun = SymFun::of(&s);
    let x = match args.get(1) {
        Some(a) => {
            let v = to_sym(a, ctx)?;
            v.data
                .first()
                .filter(|_| v.is_scalar())
                .and_then(symbol_name)
                .ok_or_else(|| invalid("Second argument must be a symbolic variable."))?
        }
        None => match &fun {
            Some(f) if f.args.len() == 1 => f.args[0].to_string(),
            _ => symvar_n(&s, 1)
                .first()
                .and_then(symbol_name)
                .ok_or_else(|| invalid("Input must contain a symbolic variable."))?,
        },
    };
    let y = Expr::sym("'y");
    let mut out = Vec::with_capacity(s.numel());
    for f in s.data.iter() {
        let eq = try_sub(f, &y, &ctx.limits)?;
        let sols = match solve_expr(&eq, &x, &SolveOpts::default(), ctx) {
            Ok((v, _, _)) => v,
            Err(SymError::Invalid(_)) => Vec::new(),
            Err(e) => return Err(e),
        };
        let pick = sols
            .into_iter()
            .filter(|v| !has_sym(v, &x))
            .min_by_key(iso_cost);
        match pick {
            Some(g) => out.push(subs_map(&g, &[(y.clone(), Expr::sym(&x))])?),
            None => {
                ctx.warnings
                    .push("Unable to find functional inverse.".to_string());
                return Ok(vec![Arg::Sym(SymArray::empty(0, 0))]);
            }
        }
    }
    let body = SymArray::from_vec(out, &s.dims)?;
    match fun {
        Some(f) => Ok(vec![Arg::Sym(
            SymFun::new(f.args.clone(), body)?.into_value(),
        )]),
        None => Ok(vec![Arg::Sym(body)]),
    }
}

/// s2: final form of one solution value of a system (numeric expansion, `simplify` when
/// shorter, `-(a + b)` -> `-a - b`), as for one equation.
pub(crate) fn finish_value(e: &Expr, ctx: &Context) -> R<Expr> {
    finish(e, false, ctx)
}
