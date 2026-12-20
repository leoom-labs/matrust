//! t1 `symsum` and `symprod` (MathWorks symsum / symprod doc pages for behaviour and printed
//! shapes; values checked with SymPy's summation / product in tests/cases/series.tsv).
//!
//! symsum(f, k) is the antidifference F with F(k+1) - F(k) = f(k) (doc page); symsum(f, k, a, b)
//! = F(b+1) - F(a), or the direct sum for at most `DIRECT` numeric terms. Closed forms: terms
//! c*k^m*r^k (polynomial: Faulhaber with Bernoulli numbers; r != 1: q(k)*r^k from a triangular
//! system), c/(k + b)^p (psi), and the infinite sums zeta(p) (closed form for even p),
//! g^k/factorial(k) = exp(g), r^k/k = -log(1 - r) (numeric |r| <= 1, r != 1). Anything else stays
//! the unevaluated `symsum(f, k, a, b)`.
//! symprod(f, k) is the product from k = 1 to k; symprod(f, k, a, b) handles constants, r^(linear),
//! and products of linear factors (k + c)^m through factorials; infinite products of linear
//! factors with integer shifts whose factorials cancel are limits of rational functions.

use std::sync::Arc;

use dashu_int::IBig;
use dashu_ratio::RBig;

use crate::array::SymArray;
use crate::diff::derivative;
use crate::eval::Context;
use crate::expr::{
    Expr, Func, Node, try_add, try_add_all, try_div, try_mul, try_mul_all, try_pow, try_sub,
};
use crate::funcs::{Arg, Out, to_sym};
use crate::integrate::{free_of, replace};
use crate::limit::{finite_value, limit_expr};
use crate::num::Number;
use crate::poly::{ExpandOpts, expand_expr, numden_expr};
use crate::simplify::{SimplifyOpts, simplify_expr};
use crate::{SymError, subs};

type R = Result<Expr, SymError>;

/// Max terms (or factors) evaluated one by one for numeric bounds.
const DIRECT: i64 = 1000;
/// Largest even p with zeta(p) in closed form (B_p by the O(p^2) recurrence).
const MAX_ZETA: i64 = 1000;
/// Max polynomial degree for Faulhaber / the r^k system.
const MAX_DEG: i64 = 200;
const NB: &str = "_sum_n";

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn int(v: i64) -> Expr {
    Expr::int(v)
}

fn rat(r: RBig) -> Expr {
    Expr::num(Number::real(r))
}

/// Does `e` apply floor/ceil/round/fix/mod/rem/sign/abs/heaviside to an argument depending on k?
fn has_piecewise_fn(e: &Expr, k: &str) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if let Node::Fn(f, v) = t.node()
            && matches!(
                f,
                Func::Floor
                    | Func::Ceil
                    | Func::Round
                    | Func::Fix
                    | Func::Mod
                    | Func::Rem
                    | Func::Sign
                    | Func::Abs
                    | Func::Heaviside
                    | Func::Dirac
            )
            && v.iter().any(|a| !free_of(a, k))
        {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

fn small_int(e: &Expr) -> Option<i64> {
    let n = e.as_number().filter(|n| n.is_integer())?;
    i64::try_from(&n.to_ibig()?).ok()
}

fn tidy(c: &Expr, ctx: &Context) -> R {
    if c.as_number().is_some() || c.size() > 400 {
        return Ok(c.clone());
    }
    let s = simplify_expr(c, &SimplifyOpts::default(), ctx)?;
    Ok(if s.size() <= c.size() { s } else { c.clone() })
}

fn at(f: &Expr, k: &str, v: &Expr, ctx: &Context) -> R {
    let e = replace(f, &Expr::sym(k), v, ctx)?;
    eval_factorials(&e, ctx, 0)
}

/// Evaluate factorial(c) for numeric c left after a substitution (factorial(0) -> 1).
fn eval_factorials(e: &Expr, ctx: &Context, depth: usize) -> R {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    let has = {
        let mut st = vec![e.clone()];
        let mut found = false;
        while let Some(t) = st.pop() {
            if matches!(
                t.node(),
                Node::Fn(
                    Func::Factorial | Func::Floor | Func::Ceil | Func::Round | Func::Fix,
                    _
                )
            ) {
                found = true;
                break;
            }
            st.extend(t.node().children().cloned());
        }
        found
    };
    if !has {
        return Ok(e.clone());
    }
    let kids = |v: &[Expr]| -> Result<Vec<Expr>, SymError> {
        v.iter()
            .map(|c| eval_factorials(c, ctx, depth + 1))
            .collect()
    };
    Ok(match e.node() {
        Node::Add(v) => try_add_all(&kids(v)?, lim)?,
        Node::Mul(v) => try_mul_all(&kids(v)?, lim)?,
        Node::Pow(b, p) => try_pow(
            &eval_factorials(b, ctx, depth + 1)?,
            &eval_factorials(p, ctx, depth + 1)?,
            lim,
        )?,
        Node::Fn(Func::Factorial, v) if v.len() == 1 => {
            let a = eval_factorials(&v[0], ctx, depth + 1)?;
            if a.as_number().is_some() {
                factorial_of(&a, ctx)?
            } else {
                Expr::func(Func::Factorial, vec![a])
            }
        }
        // floor(2/2) -> 1 after a substitution (direct sums of floor(k/2)/(k*(k - 1)))
        Node::Fn(f @ (Func::Floor | Func::Ceil | Func::Round | Func::Fix), v) if v.len() == 1 => {
            let a = eval_factorials(&v[0], ctx, depth + 1)?;
            let m = match f {
                Func::Floor => crate::elem::Rounding::Floor,
                Func::Ceil => crate::elem::Rounding::Ceil,
                Func::Round => crate::elem::Rounding::Round,
                _ => crate::elem::Rounding::Fix,
            };
            crate::elem::rounding_ctx(m, &a, ctx)?
        }
        _ => e.clone(),
    })
}

/// Bernoulli numbers B_0..B_n with B_1 = -1/2.
fn bernoulli(n: usize) -> Vec<RBig> {
    let mut b: Vec<RBig> = Vec::with_capacity(n + 1);
    for m in 0..=n {
        if m == 0 {
            b.push(RBig::ONE);
            continue;
        }
        let mut s = RBig::ZERO;
        let mut c = IBig::ONE; // C(m+1, j)
        for (j, bj) in b.iter().enumerate() {
            s += RBig::from(c.clone()) * bj;
            c = c * IBig::from(m + 1 - j) / IBig::from(j + 1);
        }
        b.push(-s / RBig::from(m + 1));
    }
    b
}

fn binom(n: i64, k: i64) -> IBig {
    let mut c = IBig::ONE;
    for j in 0..k {
        c = c * IBig::from(n - j) / IBig::from(j + 1);
    }
    c
}

/// One term c * k^m * r^k (m may be negative only for the special infinite sums).
struct Term {
    c: Expr,
    m: i64,
    r: Expr,
    /// a 1/factorial(k) factor
    fact: bool,
}

fn split_term(t: &Expr, k: &str, ctx: &Context) -> Result<Option<Term>, SymError> {
    let lim = &ctx.limits;
    let factors: Vec<Expr> = match t.node() {
        Node::Mul(v) => v.clone(),
        _ => vec![t.clone()],
    };
    let mut out = Term {
        c: int(1),
        m: 0,
        r: int(1),
        fact: false,
    };
    for f in &factors {
        if free_of(f, k) {
            out.c = try_mul(&out.c, f, lim)?;
            continue;
        }
        match f.node() {
            Node::Sym(_) => out.m += 1,
            Node::Pow(b, e) if matches!(b.node(), Node::Sym(n) if &**n == k) => {
                match small_int(e) {
                    Some(p) => out.m += p,
                    None => return Ok(None),
                }
            }
            Node::Pow(b, e) if free_of(b, k) => {
                let alpha = derivative(e, k, ctx)?;
                if !free_of(&alpha, k) {
                    return Ok(None);
                }
                let beta = expand_expr(
                    &try_sub(e, &try_mul(&alpha, &Expr::sym(k), lim)?, lim)?,
                    ExpandOpts::default(),
                    ctx,
                )?;
                if !free_of(&beta, k) {
                    return Ok(None);
                }
                out.r = try_mul(&out.r, &try_pow(b, &alpha, lim)?, lim)?;
                out.c = try_mul(&out.c, &try_pow(b, &beta, lim)?, lim)?;
            }
            Node::Fn(Func::Exp, a) => {
                let alpha = derivative(&a[0], k, ctx)?;
                if !free_of(&alpha, k) {
                    return Ok(None);
                }
                let beta = try_sub(&a[0], &try_mul(&alpha, &Expr::sym(k), lim)?, lim)?;
                let beta = expand_expr(&beta, ExpandOpts::default(), ctx)?;
                if !free_of(&beta, k) {
                    return Ok(None);
                }
                out.r = try_mul(&out.r, &crate::elem::exp(&alpha, lim)?, lim)?;
                out.c = try_mul(&out.c, &crate::elem::exp(&beta, lim)?, lim)?;
            }
            Node::Pow(b, e)
                if e.as_number().is_some_and(|n| n.is_minus_one())
                    && matches!(b.node(), Node::Fn(Func::Factorial, a) if matches!(a[0].node(), Node::Sym(n) if &**n == k))
                    && !out.fact =>
            {
                out.fact = true
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(out))
}

fn terms_of(f: &Expr, k: &str, ctx: &Context) -> Result<Option<Vec<Term>>, SymError> {
    let e = expand_expr(f, ExpandOpts::default(), ctx)?;
    let ts: Vec<Expr> = match e.node() {
        Node::Add(v) => v.clone(),
        _ => vec![e.clone()],
    };
    let mut out = Vec::with_capacity(ts.len());
    for t in &ts {
        match split_term(t, k, ctx)? {
            Some(term) => out.push(term),
            None => return Ok(None),
        }
    }
    Ok(Some(out))
}

/// Antidifference of k^m (F(k+1) - F(k) = k^m, F(0) = 0), m >= 0.
fn faulhaber(m: i64, k: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let b = bernoulli(m as usize);
    let mut terms = Vec::with_capacity(m as usize + 1);
    for (i, bi) in b.iter().enumerate() {
        if *bi == RBig::ZERO {
            continue;
        }
        let c = RBig::from(binom(m + 1, i as i64)) * bi / RBig::from(m + 1);
        let p = try_pow(k, &int(m + 1 - i as i64), lim)?;
        terms.push(try_mul(&rat(c), &p, lim)?);
    }
    try_add_all(&terms, lim)
}

/// Antidifference of k^m * r^k for r != 1: q(k)*r^k with r*q(k+1) - q(k) = k^m.
fn geometric(m: i64, r: &Expr, k: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let rm1 = try_sub(r, &int(1), lim)?;
    let mut q: Vec<Expr> = vec![int(0); m as usize + 1];
    for j in (0..=m).rev() {
        let mut rhs = if j == m { int(1) } else { int(0) };
        for i in (j + 1)..=m {
            let c = try_mul(
                &Expr::num(Number::from_ibig(binom(i, j))),
                &q[i as usize],
                lim,
            )?;
            rhs = try_sub(&rhs, &try_mul(r, &c, lim)?, lim)?;
        }
        let v = try_div(&rhs, &rm1, lim)?;
        q[j as usize] = crate::poly::simplify_fraction(&v, false, ctx)?;
    }
    let mut terms = Vec::new();
    for (j, c) in q.iter().enumerate() {
        terms.push(try_mul(c, &try_pow(k, &int(j as i64), lim)?, lim)?);
    }
    let poly = try_add_all(&terms, lim)?;
    try_mul(&poly, &try_pow(r, k, lim)?, lim)
}

fn is_one(e: &Expr) -> bool {
    e.is_one()
}

/// c/(k + b)^p as (c, b, p) with p >= 1.
fn inverse_power(f: &Expr, k: &str, ctx: &Context) -> Result<Option<(Expr, Expr, i64)>, SymError> {
    let lim = &ctx.limits;
    let factors: Vec<Expr> = match f.node() {
        Node::Mul(v) => v.clone(),
        _ => vec![f.clone()],
    };
    let mut c = int(1);
    let mut found: Option<(Expr, i64)> = None;
    for g in &factors {
        if free_of(g, k) {
            c = try_mul(&c, g, lim)?;
            continue;
        }
        let (base, p) = match g.node() {
            Node::Pow(b, e) => match small_int(e) {
                Some(p) if p < 0 => (b.clone(), -p),
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        if found.is_some() {
            return Ok(None);
        }
        let alpha = derivative(&base, k, ctx)?;
        if !alpha.is_one() {
            return Ok(None);
        }
        let shift = expand_expr(
            &try_sub(&base, &Expr::sym(k), lim)?,
            ExpandOpts::default(),
            ctx,
        )?;
        if !free_of(&shift, k) {
            return Ok(None);
        }
        found = Some((shift, p));
    }
    Ok(found.map(|(b, p)| (c, b, p)))
}

fn psi_n(n: i64, u: &Expr) -> Expr {
    if n == 0 {
        Expr::call("psi", vec![u.clone()])
    } else {
        Expr::call("psi", vec![int(n), u.clone()])
    }
}

/// Partial fractions of a proper rational f with distinct linear denominator factors:
/// f = sum A_i/(k + c_i) as (A_i, c_i).
fn simple_fractions(
    f: &Expr,
    k: &str,
    ctx: &Context,
) -> Result<Option<Vec<(Expr, Expr)>>, SymError> {
    let lim = &ctx.limits;
    let (num, den) = numden_expr(f, ctx)?;
    if free_of(&den, k) {
        return Ok(None);
    }
    let Some(fp) = factor_product(&den, k, ctx)? else {
        return Ok(None);
    };
    if !fp.exps.is_empty() || fp.lin.iter().any(|(_, m)| *m != 1) || fp.lin.len() < 2 {
        return Ok(None);
    }
    // proper: numerator degree below the number of linear factors
    let mut nd = num.clone();
    for _ in 0..fp.lin.len() {
        nd = derivative(&nd, k, ctx)?;
    }
    if !expand_expr(&nd, ExpandOpts::default(), ctx)?.is_zero() {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(fp.lin.len());
    for (i, (ci, _)) in fp.lin.iter().enumerate() {
        let root = try_mul(&int(-1), ci, lim)?;
        let mut d = fp.konst.clone();
        for (j, (cj, _)) in fp.lin.iter().enumerate() {
            if j != i {
                d = try_mul(&d, &try_sub(cj, ci, lim)?, lim)?;
            }
        }
        let a = try_div(&at(&num, k, &root, ctx)?, &d, lim)?;
        out.push((tidy(&a, ctx)?, ci.clone()));
    }
    Ok(Some(out))
}

/// psi(u + d) - psi(u) for an integer d: sum_{j=0}^{d-1} 1/(u + j), or -sum_{j=d}^{-1} 1/(u + j).
fn psi_shift(u: &Expr, d: i64, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let (lo, hi, sg) = if d >= 0 { (0, d - 1, 1) } else { (d, -1, -1) };
    let mut tail = Vec::new();
    for j in lo..=hi {
        ctx.check_cancel()?;
        tail.push(try_div(&int(sg), &try_add(u, &int(j), lim)?, lim)?);
    }
    try_add_all(&tail, lim)
}

/// sum_{k=a}^{b} of sum A_i/(k + c_i) with sum A_i = 0 and integer differences d_i = c_i - c_0
/// (b symbolic or Inf): sum A_i (psi(b + 1 + c_i) - psi(a + c_i)) with every psi shifted to c_0,
/// where the psi(.. + c_0) terms cancel (and psi(b + 1 + c_i) - psi(b + 1 + c_0) -> 0 at Inf).
fn telescoping(
    fr: &[(Expr, Expr)],
    a: &Expr,
    b: &Expr,
    ctx: &Context,
) -> Result<Option<Expr>, SymError> {
    let lim = &ctx.limits;
    let total = try_add_all(&fr.iter().map(|(x, _)| x.clone()).collect::<Vec<_>>(), lim)?;
    if !tidy(&total, ctx)?.is_zero() {
        return Ok(None);
    }
    let inf = b.inf_sign() == Some(1);
    // a pole k = -c_i inside [a, b] leaves the sum unevaluated
    if let Some(ai) = small_int(a) {
        for (_, c) in fr {
            if let Some(ci) = small_int(c)
                && -ci >= ai
                && small_int(b).is_none_or(|bi| -ci <= bi)
            {
                return Ok(None);
            }
        }
    }
    let c0 = fr[0].1.clone();
    let lo = try_add(a, &c0, lim)?;
    let hi = try_add(&try_add(b, &int(1), lim)?, &c0, lim)?;
    let mut acc = Vec::new();
    for (ai, c) in fr {
        let d = expand_expr(&try_sub(c, &c0, lim)?, ExpandOpts::default(), ctx)?;
        let Some(di) = small_int(&d).filter(|v| v.abs() <= DIRECT) else {
            return Ok(None);
        };
        let mut part = try_mul(&int(-1), &psi_shift(&lo, di, ctx)?, lim)?;
        if !inf {
            part = try_add(&part, &psi_shift(&hi, di, ctx)?, lim)?;
        }
        acc.push(try_mul(ai, &part, lim)?);
    }
    let v = try_add_all(&acc, lim)?;
    if !finite_value(&v) {
        return Ok(None);
    }
    let v = crate::poly::simplify_fraction(&v, false, ctx)?;
    Ok(Some(tidy(&v, ctx)?))
}

/// Gosper case p(k)*factorial(k + c) (p a polynomial, c an integer): F = Q(k)*factorial(k + c)
/// with Q(k+1)*(k + c + 1) - Q(k) = p(k), solved top-down (deg Q = deg p - 1).
fn gosper_factorial(f: &Expr, k: &str, ctx: &Context) -> Result<Option<Expr>, SymError> {
    let lim = &ctx.limits;
    let factors: Vec<Expr> = match f.node() {
        Node::Mul(v) => v.clone(),
        _ => vec![f.clone()],
    };
    let mut fact: Option<(Expr, i64)> = None;
    let mut rest = Vec::with_capacity(factors.len());
    for g in &factors {
        if let Node::Fn(Func::Factorial, a) = g.node()
            && !free_of(g, k)
        {
            if fact.is_some() || !derivative(&a[0], k, ctx)?.is_one() {
                return Ok(None);
            }
            let sh = expand_expr(
                &try_sub(&a[0], &Expr::sym(k), lim)?,
                ExpandOpts::default(),
                ctx,
            )?;
            let Some(c) = small_int(&sh) else {
                return Ok(None);
            };
            fact = Some((a[0].clone(), c));
        } else {
            rest.push(g.clone());
        }
    }
    let Some((arg, c)) = fact else {
        return Ok(None);
    };
    let Some(ts) = terms_of(&try_mul_all(&rest, lim)?, k, ctx)? else {
        return Ok(None);
    };
    let mut deg = 0i64;
    for t in &ts {
        if t.fact || t.m < 0 || t.m > MAX_DEG || !tidy(&t.r, ctx)?.is_one() {
            return Ok(None);
        }
        deg = deg.max(t.m);
    }
    if deg == 0 {
        return Ok(None);
    }
    let mut p = vec![int(0); deg as usize + 1];
    for t in &ts {
        p[t.m as usize] = try_add(&p[t.m as usize], &t.c, lim)?;
    }
    let d = deg - 1;
    let c1 = int(c + 1);
    let mut q = vec![int(0); deg as usize + 1]; // q[d + 1] = 0
    // coefficient of k^j: sum_i q_i (C(i, j-1) + c1 C(i, j)) - q_j
    let coef = |q: &[Expr], j: i64, from: i64| -> R {
        let mut acc = Vec::new();
        for i in from.max(0)..=d {
            let w = RBig::from(binom(i, j - 1)) * RBig::ONE;
            let w = if j >= 1 { w } else { RBig::ZERO };
            let cw = try_add(
                &rat(w),
                &try_mul(&c1, &Expr::num(Number::from_ibig(binom(i, j))), lim)?,
                lim,
            )?;
            acc.push(try_mul(&q[i as usize], &cw, lim)?);
        }
        try_add_all(&acc, lim)
    };
    for j in (1..=deg).rev() {
        ctx.check_cancel()?;
        // q_{j-1} has weight 1 in equation j
        let others = coef(&q, j, j)?;
        let v = try_add(&try_sub(&p[j as usize], &others, lim)?, &q[j as usize], lim)?;
        q[(j - 1) as usize] = tidy(&v, ctx)?;
    }
    let lhs0 = try_sub(&coef(&q, 0, 0)?, &q[0], lim)?;
    if !tidy(&try_sub(&lhs0, &p[0], lim)?, ctx)?.is_zero() {
        return Ok(None);
    }
    let kx = Expr::sym(k);
    let mut terms = Vec::new();
    for (j, cj) in q.iter().enumerate().take(deg as usize) {
        terms.push(try_mul(cj, &try_pow(&kx, &int(j as i64), lim)?, lim)?);
    }
    let poly = try_add_all(&terms, lim)?;
    let fk = Expr::func(Func::Factorial, vec![arg]);
    Ok(Some(try_mul(&poly, &fk, lim)?))
}

/// Indefinite sum (antidifference) of f in k, `None` when no closed form is known.
pub fn antidifference(f: &Expr, k: &str, ctx: &Context) -> Result<Option<Expr>, SymError> {
    let lim = &ctx.limits;
    let kx = Expr::sym(k);
    if free_of(f, k) {
        return Ok(Some(try_mul(f, &kx, lim)?));
    }
    if has_piecewise_fn(f, k) {
        // floor(k/2) has vanishing derivatives but is no polynomial: leave the sum unevaluated
        return Ok(None);
    }
    if let Some((c, b, p)) = inverse_power(f, k, ctx)? {
        if p > MAX_ZETA {
            // (p - 1)! for p = 2^60 is out of reach: leave the sum unevaluated
            return Ok(None);
        }
        // psi(n, k+1) - psi(n, k) = (-1)^n n!/k^(n+1)
        let n = p - 1;
        let mut fact = IBig::ONE;
        for j in 1..=n {
            fact *= IBig::from(j);
        }
        let sign = if n % 2 == 0 { RBig::ONE } else { -RBig::ONE };
        let coef = try_mul(&c, &rat(sign / RBig::from(fact)), lim)?;
        let u = try_add(&kx, &b, lim)?;
        return Ok(Some(try_mul(&coef, &psi_n(n, &u), lim)?));
    }
    if let Some(v) = gosper_factorial(f, k, ctx)? {
        return Ok(Some(v));
    }
    let Some(ts) = terms_of(f, k, ctx)? else {
        if let Some(fr) = simple_fractions(f, k, ctx)? {
            let mut out = Vec::with_capacity(fr.len());
            for (a, c) in &fr {
                out.push(try_mul(a, &psi_n(0, &try_add(&kx, c, lim)?), lim)?);
            }
            return Ok(Some(try_add_all(&out, lim)?));
        }
        return Ok(None);
    };
    let mut out = Vec::with_capacity(ts.len());
    for t in &ts {
        ctx.check_cancel()?;
        if t.fact || t.m < 0 || t.m > MAX_DEG {
            return Ok(None);
        }
        let r = tidy(&t.r, ctx)?;
        let a = if is_one(&r) {
            faulhaber(t.m, &kx, ctx)?
        } else {
            geometric(t.m, &r, &kx, ctx)?
        };
        out.push(try_mul(&t.c, &a, lim)?);
    }
    Ok(Some(try_add_all(&out, lim)?))
}

/// zeta(p) for an integer p >= 2: closed form for even p.
fn zeta_int(p: i64, ctx: &Context) -> R {
    let lim = &ctx.limits;
    // zeta(2^60) stays zeta(2^60): B_p for huge p is out of reach (was a capacity-overflow panic)
    if p % 2 != 0 || p > MAX_ZETA {
        return Ok(Expr::call("zeta", vec![int(p)]));
    }
    // zeta(2n) = (-1)^(n+1) B_2n (2 pi)^(2n) / (2 (2n)!)
    let b = bernoulli(p as usize);
    let mut fact = IBig::ONE;
    for j in 1..=p {
        fact *= IBig::from(j);
    }
    let sign = if (p / 2) % 2 == 1 {
        RBig::ONE
    } else {
        -RBig::ONE
    };
    let two_p = RBig::from(IBig::from(2).pow(p as usize));
    let c = sign * &b[p as usize] * two_p / (RBig::from(2) * RBig::from(fact));
    try_mul(&rat(c), &try_pow(&Expr::pi(), &int(p), lim)?, lim)
}

fn direct_sum(f: &Expr, k: &str, a: i64, b: i64, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let mut acc = int(0);
    for j in a..=b {
        ctx.check_cancel()?;
        acc = try_add(&acc, &at(f, k, &int(j), ctx)?, lim)?;
    }
    tidy(&acc, ctx)
}

fn num_abs_lt_one(r: &Expr, le: bool) -> bool {
    let Some(n) = r.as_number().filter(|n| n.is_real()) else {
        return false;
    };
    let a = if n.re < RBig::ZERO {
        -n.re.clone()
    } else {
        n.re.clone()
    };
    a < RBig::ONE || (le && a == RBig::ONE && n.re != RBig::ONE)
}

/// sum_{k=a}^{Inf} of the special series, `None` when none applies.
fn infinite_special(f: &Expr, k: &str, a: i64, ctx: &Context) -> Result<Option<Expr>, SymError> {
    let lim = &ctx.limits;
    if let Some((c, b, p)) = inverse_power(f, k, ctx)?
        && let Some(bi) = small_int(&b)
        && a + bi >= 1
        && p >= 1
    {
        if p == 1 {
            return Ok(Some(try_mul(&c, &Expr::inf(), lim)?));
        }
        let start = a + bi;
        if start == 1 {
            return Ok(Some(try_mul(&c, &zeta_int(p, ctx)?, lim)?));
        }
        if start > DIRECT || p > MAX_ZETA {
            // zeta(p, n) = (-1)^p*psi(p - 1, n)/(p - 1)! without a long exact prefix
            // (symsum(k^(-2), k, 10^12, Inf) = psi(1, 10^12); mpmath zeta(2, 10^12) ~ 1e-12)
            if p > MAX_ZETA {
                return Ok(None);
            }
            let fact = factorial_of(&int(p - 1), ctx)?;
            let sg = if p % 2 == 0 { 1 } else { -1 };
            let z = try_div(
                &try_mul(&int(sg), &psi_n(p - 1, &int(start)), lim)?,
                &fact,
                lim,
            )?;
            return Ok(Some(try_mul(&c, &z, lim)?));
        }
        // c * (zeta(p) - sum_{j=1}^{a+b-1} 1/j^p)
        let mut head = RBig::ZERO;
        for j in 1..start {
            ctx.check_cancel()?;
            head += RBig::ONE / RBig::from(IBig::from(j).pow(p as usize));
        }
        let z = try_sub(&zeta_int(p, ctx)?, &rat(head), lim)?;
        return Ok(Some(try_mul(&c, &z, lim)?));
    }
    let Some(ts) = terms_of(f, k, ctx)? else {
        return Ok(None);
    };
    if ts.len() != 1 {
        return Ok(None);
    }
    let t = &ts[0];
    let r = tidy(&t.r, ctx)?;
    let kx = Expr::sym(k);
    if t.fact && t.m == 0 && (0..=DIRECT).contains(&a) {
        // c * (exp(r) - sum_{j<a} r^j/j!)
        let mut head = exp_of(&r, ctx)?;
        let term = try_div(
            &try_pow(&r, &kx, lim)?,
            &Expr::func(Func::Factorial, vec![kx.clone()]),
            lim,
        )?;
        if a > 0 {
            head = try_sub(&head, &direct_sum(&term, k, 0, a - 1, ctx)?, lim)?;
        }
        return Ok(Some(try_mul(&t.c, &head, lim)?));
    }
    if !t.fact && t.m == -1 && (1..=DIRECT).contains(&a) && num_abs_lt_one(&r, true) {
        let one_minus = try_sub(&int(1), &r, lim)?;
        let mut v = try_mul(&int(-1), &crate::elem::log(&one_minus, lim)?, lim)?;
        if a > 1 {
            let term = try_div(&try_pow(&r, &kx, lim)?, &kx, lim)?;
            v = try_sub(&v, &direct_sum(&term, k, 1, a - 1, ctx)?, lim)?;
        }
        return Ok(Some(try_mul(&t.c, &v, lim)?));
    }
    Ok(None)
}

fn exp_of(e: &Expr, ctx: &Context) -> R {
    crate::elem::exp(e, &ctx.limits)
}

/// Definite sum of f for k from a to b; `None` when no closed form is known.
pub fn sum_definite(
    f: &Expr,
    k: &str,
    a: &Expr,
    b: &Expr,
    ctx: &Context,
) -> Result<Option<Expr>, SymError> {
    let lim = &ctx.limits;
    if a.is_nan() || b.is_nan() {
        return Ok(Some(Expr::nan()));
    }
    if let (Some(ai), Some(bi)) = (small_int(a), small_int(b)) {
        if bi < ai {
            // Karr convention: sum_{a}^{b} = -sum_{b+1}^{a-1}
            if bi == ai - 1 {
                return Ok(Some(int(0)));
            }
            return sum_definite(f, k, &int(bi + 1), &int(ai - 1), ctx)?
                .map(|v| try_mul(&int(-1), &v, lim))
                .transpose();
        }
        if bi - ai < DIRECT {
            return Ok(Some(direct_sum(f, k, ai, bi, ctx)?));
        }
    }
    if b.inf_sign() == Some(1)
        && let Some(ai) = small_int(a)
        && let Some(v) = infinite_special(f, k, ai, ctx)?
    {
        return Ok(Some(tidy(&v, ctx)?));
    }
    if a.inf_sign().is_some() {
        return Ok(None);
    }
    if b.inf_sign() != Some(-1)
        && let Some(fr) = simple_fractions(f, k, ctx)?
        && let Some(v) = telescoping(&fr, a, b, ctx)?
    {
        return Ok(Some(v));
    }
    let Some(fa) = antidifference(f, k, ctx)? else {
        return Ok(None);
    };
    let lower = at(&fa, k, a, ctx)?;
    let upper = if b.inf_sign() == Some(1) {
        let n = Expr::sym(NB);
        let g = at(&fa, k, &try_add(&n, &int(1), lim)?, ctx)?;
        match limit_expr(&g, NB, &Expr::inf(), 0, ctx)? {
            Some(v) if !v.is_nan() => v,
            _ => return Ok(None),
        }
    } else if b.inf_sign().is_some() {
        return Ok(None);
    } else {
        at(&fa, k, &try_add(b, &int(1), lim)?, ctx)?
    };
    if !finite_value(&lower) {
        return Ok(None);
    }
    let v = try_sub(&upper, &lower, lim)?;
    Ok(Some(tidy(&v, ctx)?))
}

// ---------------------------------------------------------------- products

/// Linear factor (k + c)^m: (c, m); constant factors multiply `konst`; r^(linear) factors
/// collect their exponents in `exps` as (base, exponent).
struct Factored {
    konst: Expr,
    lin: Vec<(Expr, i64)>,
    exps: Vec<(Expr, Expr)>,
}

fn factor_product(f: &Expr, k: &str, ctx: &Context) -> Result<Option<Factored>, SymError> {
    let lim = &ctx.limits;
    let (num, den) = numden_expr(f, ctx)?;
    let mut out = Factored {
        konst: int(1),
        lin: Vec::new(),
        exps: Vec::new(),
    };
    let vars = [k.to_string()];
    for (part, sign) in [(num, 1i64), (den, -1i64)] {
        let fs = crate::factor::factor_expr(&part, Some(&vars), ctx)?;
        for g in &fs {
            let (base, m) = match g.node() {
                Node::Pow(b, e) if small_int(e).is_some() => (b.clone(), small_int(e).unwrap_or(1)),
                _ => (g.clone(), 1),
            };
            let m = m * sign;
            if free_of(&base, k) {
                out.konst = try_mul(&out.konst, &try_pow(&base, &int(m), lim)?, lim)?;
                continue;
            }
            if let Node::Pow(b, e) = base.node()
                && free_of(b, k)
            {
                let e2 = try_mul(e, &int(m), lim)?;
                if !free_of(&derivative(&derivative(&e2, k, ctx)?, k, ctx)?, k) {
                    return Ok(None);
                }
                out.exps.push((b.clone(), e2));
                continue;
            }
            if let Node::Fn(Func::Exp, a) = base.node() {
                out.exps.push((Expr::e(), try_mul(&a[0], &int(m), lim)?));
                continue;
            }
            let alpha = derivative(&base, k, ctx)?;
            if !free_of(&alpha, k) {
                return Ok(None);
            }
            let c = expand_expr(
                &try_div(
                    &try_sub(&base, &try_mul(&alpha, &Expr::sym(k), lim)?, lim)?,
                    &alpha,
                    lim,
                )?,
                ExpandOpts::default(),
                ctx,
            )?;
            if !free_of(&c, k) {
                return Ok(None);
            }
            out.konst = try_mul(&out.konst, &try_pow(&alpha, &int(m), lim)?, lim)?;
            // repeated factors (k*k from factor_expr) merge into one (k + c)^m
            match out.lin.iter_mut().find(|(c2, _)| *c2 == c) {
                Some(entry) => entry.1 += m,
                None => out.lin.push((c, m)),
            }
        }
    }
    out.lin.retain(|(_, m)| *m != 0);
    Ok(Some(out))
}

fn factorial_of(e: &Expr, ctx: &Context) -> R {
    crate::elem::factorial(e, ctx)
}

/// prod_{j=1}^{c} (n + j) for c >= 0, 1/prod_{j=c+1}^{0} (n + j) for c < 0.
fn rising(n: &Expr, c: i64, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if c.unsigned_abs() > 100_000 {
        return Err(SymError::Invalid(
            "Product shift is too large to expand.".to_string(),
        ));
    }
    ctx.check_cancel()?;
    let mut fs = Vec::new();
    if c >= 0 {
        for j in 1..=c {
            fs.push(try_add(n, &int(j), lim)?);
        }
        try_mul_all(&fs, lim)
    } else {
        for j in (c + 1)..=0 {
            fs.push(try_add(n, &int(j), lim)?);
        }
        try_div(&int(1), &try_mul_all(&fs, lim)?, lim)
    }
}

/// Definite product of f for k from a to b; `None` when no closed form is known.
pub fn prod_definite(
    f: &Expr,
    k: &str,
    a: &Expr,
    b: &Expr,
    ctx: &Context,
) -> Result<Option<Expr>, SymError> {
    let lim = &ctx.limits;
    if a.is_nan() || b.is_nan() {
        return Ok(Some(Expr::nan()));
    }
    if let (Some(ai), Some(bi)) = (small_int(a), small_int(b)) {
        if bi < ai {
            return Ok(Some(int(1)));
        }
        if bi - ai < DIRECT {
            let mut acc = int(1);
            for j in ai..=bi {
                ctx.check_cancel()?;
                acc = try_mul(&acc, &at(f, k, &int(j), ctx)?, lim)?;
            }
            return Ok(Some(tidy(&acc, ctx)?));
        }
    }
    if a.inf_sign().is_some() {
        return Ok(None);
    }
    let Some(fp) = factor_product(f, k, ctx)? else {
        return Ok(None);
    };
    if b.inf_sign() == Some(1) {
        // factorials cancel only when the multiplicities add to 0 and the constant is 1
        let total: i64 = fp.lin.iter().map(|(_, m)| m).sum();
        if total != 0 || !fp.konst.is_one() || !fp.exps.is_empty() {
            return Ok(None);
        }
        let Some(ai) = small_int(a) else {
            return Ok(None);
        };
        let n = Expr::sym(NB);
        let mut parts = Vec::new();
        for (c, m) in &fp.lin {
            let Some(ci) = small_int(c) else {
                return Ok(None);
            };
            if ci.abs() > DIRECT || ai.checked_add(ci).is_none_or(|v| v < 1) {
                return Ok(None);
            }
            let head = factorial_of(&int(ai + ci - 1), ctx)?;
            let v = try_div(&rising(&n, ci, ctx)?, &head, lim)?;
            parts.push(try_pow(&v, &int(*m), lim)?);
        }
        let g = try_mul_all(&parts, lim)?;
        let g = crate::poly::simplify_fraction(&g, false, ctx)?;
        return Ok(limit_expr(&g, NB, &Expr::inf(), 0, ctx)?.filter(|v| !v.is_nan()));
    }
    if b.inf_sign().is_some() {
        return Ok(None);
    }
    let count = try_add(&try_sub(b, a, lim)?, &int(1), lim)?;
    let mut parts = vec![try_pow(&fp.konst, &count, lim)?];
    if fp.lin.len() > 1
        && let Some(ai) = small_int(a)
        && fp
            .lin
            .iter()
            .all(|(c, _)| small_int(c).is_some_and(|ci| ai + ci >= 1 && ci.abs() <= DIRECT))
    {
        // (b + c)! = b! * rising(b, c): the b! powers collect into one factor
        let total: i64 = fp.lin.iter().map(|(_, m)| m).sum();
        let mut rat_parts = Vec::new();
        for (c, m) in &fp.lin {
            let ci = small_int(c).unwrap_or(0);
            let head = factorial_of(&int(ai + ci - 1), ctx)?;
            let v = try_div(&rising(b, ci, ctx)?, &head, lim)?;
            rat_parts.push(try_pow(&v, &int(*m), lim)?);
        }
        let g = crate::poly::simplify_fraction(&try_mul_all(&rat_parts, lim)?, false, ctx)?;
        parts.push(g);
        if total != 0 {
            parts.push(try_pow(&factorial_of(b, ctx)?, &int(total), lim)?);
        }
        for (base, e) in &fp.exps {
            let Some(s) = sum_definite(e, k, a, b, ctx)? else {
                return Ok(None);
            };
            parts.push(try_pow(base, &tidy(&s, ctx)?, lim)?);
        }
        return Ok(Some(try_mul_all(&parts, lim)?));
    }
    for (c, m) in &fp.lin {
        // k + c over a range of negative integers: (-1)^n*(-(a + c))!/(-(b + c) - 1)!, not
        // factorial(-1)/factorial(-1002) = Inf/Inf (symprod(k, k, -1001, -1) = -factorial(1001))
        if let (Some(ai), Some(bi), Some(ci)) = (small_int(a), small_int(b), small_int(c))
            && ai <= bi
            && ai.checked_add(ci).is_some_and(|l| l <= 0)
        {
            let (lo, hi) = (ai + ci, bi.saturating_add(ci));
            if hi >= 0 {
                parts.push(int(0));
                continue;
            }
            let top = factorial_of(&int(-lo), ctx)?;
            let bot = factorial_of(&int(-hi - 1), ctx)?;
            let sg = if (hi - lo + 1) % 2 == 0 { 1 } else { -1 };
            let v = try_mul(&int(sg), &try_div(&top, &bot, lim)?, lim)?;
            parts.push(try_pow(&v, &int(*m), lim)?);
            continue;
        }
        let top = factorial_of(&try_add(b, c, lim)?, ctx)?;
        let bot = factorial_of(&try_sub(&try_add(a, c, lim)?, &int(1), lim)?, ctx)?;
        parts.push(try_pow(&try_div(&top, &bot, lim)?, &int(*m), lim)?);
    }
    for (base, e) in &fp.exps {
        let Some(s) = sum_definite(e, k, a, b, ctx)? else {
            return Ok(None);
        };
        parts.push(try_pow(base, &tidy(&s, ctx)?, lim)?);
    }
    Ok(Some(try_mul_all(&parts, lim)?))
}

// ---------------------------------------------------------------- builtins

fn default_var(s: &SymArray) -> Arc<str> {
    match subs::symvar_n(s, 1).first().map(|e| e.node()) {
        Some(Node::Sym(n)) => n.clone(),
        _ => Arc::from("k"),
    }
}

fn scalar_of(a: &Arg, ctx: &Context, what: &str) -> R {
    let s = to_sym(a, ctx)?;
    if !s.is_scalar() {
        return Err(invalid(&format!("{what} must be a scalar.")));
    }
    Ok(s.data[0].clone())
}

/// symsum/symprod arguments: (f, k, bounds).
type Parsed = (SymArray, Arc<str>, Option<(Expr, Expr)>);

/// (f, k, Some((a, b))) from symsum/symprod arguments: (f), (f, k), (f, a, b), (f, k, a, b);
/// a two-element vector [a b] may replace a, b.
fn parse_args(args: &[Arg], ctx: &Context) -> Result<Parsed, SymError> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if args.iter().any(|a| matches!(a, Arg::Text(_))) {
        return Err(invalid("Text arguments are not supported."));
    }
    let f = to_sym(&args[0], ctx)?;
    let f = match crate::symfun::SymFun::of(&f) {
        Some(sf) => sf.body,
        None => f,
    };
    let var = |a: &Arg| -> Result<Arc<str>, SymError> {
        match scalar_of(a, ctx, "Summation variable")?.node() {
            Node::Sym(n) => Ok(n.clone()),
            _ => Err(invalid("Summation variable must be a symbolic variable.")),
        }
    };
    let bounds = |a: &Arg| -> Result<(Expr, Expr), SymError> {
        let s = to_sym(a, ctx)?;
        if s.data.len() != 2 {
            return Err(invalid("Bounds must be a vector of two elements."));
        }
        Ok((s.data[0].clone(), s.data[1].clone()))
    };
    Ok(match args.len() {
        1 => (f.clone(), default_var(&f), None),
        2 => {
            let s = to_sym(&args[1], ctx)?;
            if s.data.len() == 2 {
                (f.clone(), default_var(&f), Some(bounds(&args[1])?))
            } else {
                (f, var(&args[1])?, None)
            }
        }
        3 => {
            let s = to_sym(&args[1], ctx)?;
            let is_var = s.is_scalar() && matches!(s.data[0].node(), Node::Sym(_));
            let t = to_sym(&args[2], ctx)?;
            if is_var && t.data.len() == 2 {
                (f, var(&args[1])?, Some(bounds(&args[2])?))
            } else {
                let a = scalar_of(&args[1], ctx, "Lower bound")?;
                let b = scalar_of(&args[2], ctx, "Upper bound")?;
                (f.clone(), default_var(&f), Some((a, b)))
            }
        }
        4 => {
            let a = scalar_of(&args[2], ctx, "Lower bound")?;
            let b = scalar_of(&args[3], ctx, "Upper bound")?;
            (f, var(&args[1])?, Some((a, b)))
        }
        _ => return Err(invalid("Too many input arguments.")),
    })
}

fn unevaluated(name: &str, f: &Expr, k: &str, ab: &Option<(Expr, Expr)>) -> Expr {
    let mut v = vec![f.clone(), Expr::sym(k)];
    if let Some((a, b)) = ab {
        v.push(a.clone());
        v.push(b.clone());
    }
    Expr::call(name, v)
}

/// `symsum(f)`, `symsum(f, k)`, `symsum(f, a, b)`, `symsum(f, k, a, b)`; elementwise on arrays.
pub fn symsum_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    let (f, k, ab) = parse_args(args, ctx)?;
    let c: &Context = ctx;
    let out = f.map(|e| {
        c.check_cancel()?;
        let r = match &ab {
            None => antidifference(e, &k, c)?,
            Some((a, b)) => sum_definite(e, &k, a, b, c)?,
        };
        Ok(r.unwrap_or_else(|| unevaluated("symsum", e, &k, &ab)))
    })?;
    Ok(vec![Arg::Sym(out)])
}

/// `symprod(f)`, `symprod(f, k)` (product from k = 1 to k), `symprod(f, a, b)`,
/// `symprod(f, k, a, b)`; elementwise on arrays.
pub fn symprod_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    let (f, k, ab) = parse_args(args, ctx)?;
    let c: &Context = ctx;
    let out = f.map(|e| {
        c.check_cancel()?;
        let r = match &ab {
            None => {
                let kx = Expr::sym(&k);
                // product from 1 to k: rename the bound away from the product variable
                let n = Expr::sym(NB);
                let fe = at(e, &k, &n, c)?;
                prod_definite(&fe, NB, &int(1), &kx, c)?
            }
            Some((a, b)) => prod_definite(e, &k, a, b, c)?,
        };
        Ok(match r {
            Some(v) => tidy(&v, c)?,
            None => unevaluated("symprod", e, &k, &ab),
        })
    })?;
    Ok(vec![Arg::Sym(out)])
}
