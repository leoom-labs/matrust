//! c6 `simplify` (candidate search with a complexity measure), `combine` and `rewrite`.
//!
//! Every rewrite step keeps the value for all complex values of the symbols, except the rules marked
//! IAC, which run only with `'IgnoreAnalyticConstraints', true` (assumptions arrive with c8; until then
//! every symbol is complex). Walks are depth-capped (`Limits::max_depth`) and check the cancel flag.
//!
//! Complexity (`complexity`), SymPy `count_ops`-like weights, summed over all nodes:
//!
//! | node | weight |
//! | --- | --- |
//! | symbol, constant (pi, Inf, ...), integer, logical | 1 |
//! | non-integer real rational | 2 |
//! | complex number (pure imaginary 2, else 3) | 2 or 3 |
//! | Add / Mul with n operands | n - 1 |
//! | Pow (also sqrt and 1/x) | 1 |
//! | function call | 1 |
//! | relation / logic operator | 1 |
//! | `'Criterion', 'preferReal'`: extra per complex number | +4 |
//!
//! Ties go to the smaller tree, then the shallower one; full ties keep the earlier candidate (the input).

use std::collections::BTreeMap;

use crate::array::SymArray;
use crate::elem;
use crate::eval::Context;
use crate::expr::{
    Expr, Func, Node, split_coeff, try_add, try_add_all, try_mul, try_mul_all, try_pow, try_sub,
};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;
use crate::poly::{ExpandOpts, expand_expr, numden_expr, simplify_fraction};
use crate::{Limits, SymError};

type R<T> = Result<T, SymError>;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

// ---------------------------------------------------------------- complexity

/// Weighted node count (table in the module doc).
pub fn complexity(e: &Expr) -> usize {
    cost(e, false)
}

fn cost(e: &Expr, prefer_real: bool) -> usize {
    let mut total = 0usize;
    let mut stack: Vec<&Expr> = vec![e];
    while let Some(x) = stack.pop() {
        let w = match x.node() {
            Node::Num(n) => {
                if !n.is_real() {
                    let pure = n.re.is_zero();
                    (if pure { 2 } else { 3 }) + if prefer_real { 4 } else { 0 }
                } else if n.is_integer() {
                    1
                } else {
                    2
                }
            }
            Node::Add(v) | Node::Mul(v) => v.len().saturating_sub(1).max(1),
            _ => 1,
        };
        total = total.saturating_add(w);
        stack.extend(x.node().children());
    }
    total
}

// ---------------------------------------------------------------- tree helpers

fn depth_err(lim: &Limits) -> SymError {
    SymError::TooDeep {
        limit: lim.max_depth,
    }
}

/// Function application with exact evaluation (elem.rs / specfn.rs) for known functions.
pub fn apply_fn(f: &Func, args: &[Expr], lim: &Limits) -> R<Expr> {
    if args.len() == 1 {
        let x = &args[0];
        match f {
            Func::Sin | Func::Cos | Func::Tan | Func::Cot | Func::Sec | Func::Csc => {
                return elem::trig(f.clone(), x, lim);
            }
            Func::Asin | Func::Acos | Func::Atan | Func::Acot | Func::Asec | Func::Acsc => {
                return elem::inv_trig(f.clone(), x, lim);
            }
            Func::Sinh
            | Func::Cosh
            | Func::Tanh
            | Func::Coth
            | Func::Sech
            | Func::Csch
            | Func::Asinh
            | Func::Acosh
            | Func::Atanh
            | Func::Acoth
            | Func::Asech
            | Func::Acsch => return elem::hyp(f.clone(), x, lim),
            Func::Exp => return elem::exp(x, lim),
            Func::Log => return elem::log(x, lim),
            Func::Abs => return elem::abs(x, lim),
            Func::Gamma
            | Func::Gammaln
            | Func::Erf
            | Func::Erfc
            | Func::Erfi
            | Func::Erfinv
            | Func::Erfcinv
            | Func::Dawson => {
                let c = Context {
                    limits: lim.clone(),
                    ..Context::default()
                };
                return match f {
                    Func::Gamma => elem::gamma(x, &c),
                    Func::Gammaln => crate::specfn::eval_gammaln(x, &c),
                    Func::Erf => crate::specfn::eval_erf(x, &c),
                    Func::Erfc => crate::specfn::eval_erfc(x, &c),
                    Func::Erfi => crate::specfn::eval_erfi(x, &c),
                    Func::Erfinv => crate::specfn::eval_erfinv(x, &c),
                    Func::Erfcinv => crate::specfn::eval_erfcinv(x, &c),
                    Func::Dawson => crate::specfn::eval_dawson(x, &c),
                    _ => Ok(Expr::func(f.clone(), args.to_vec())),
                };
            }
            _ => {}
        }
    }
    if args.len() == 2 && matches!(f, Func::Igamma | Func::Pochhammer | Func::Beta) {
        let c = Context {
            limits: lim.clone(),
            ..Context::default()
        };
        return match f {
            Func::Igamma => crate::specfn::eval_igamma(&args[0], &args[1], &c),
            Func::Pochhammer => crate::specfn::eval_pochhammer(&args[0], &args[1], &c),
            Func::Beta => crate::specfn::eval_beta(&args[0], &args[1], &c),
            _ => Ok(Expr::func(f.clone(), args.to_vec())),
        };
    }
    Ok(Expr::func(f.clone(), args.to_vec()))
}

fn rebuild(e: &Expr, kids: Vec<Expr>, lim: &Limits) -> R<Expr> {
    match e.node() {
        Node::Add(_) => try_add_all(&kids, lim),
        Node::Mul(_) => try_mul_all(&kids, lim),
        Node::Pow(..) => try_pow(&kids[0], &kids[1], lim),
        Node::Fn(f, _) => apply_fn(f, &kids, lim),
        Node::Rel(op, ..) => Ok(Expr::rel(*op, &kids[0], &kids[1])),
        Node::Logic(op, _) => Ok(Expr::logic(*op, kids)),
        _ => Ok(e.clone()),
    }
}

/// Bottom-up map: children first, then `f` on the rebuilt node.
fn map_up(e: &Expr, ctx: &Context, f: &mut dyn FnMut(&Expr) -> R<Expr>) -> R<Expr> {
    map_up_d(e, ctx, 0, f)
}

fn map_up_d(e: &Expr, ctx: &Context, depth: usize, f: &mut dyn FnMut(&Expr) -> R<Expr>) -> R<Expr> {
    if depth > ctx.limits.max_depth {
        return Err(depth_err(&ctx.limits));
    }
    ctx.check_cancel()?;
    let kids: Vec<&Expr> = e.node().children().collect();
    if kids.is_empty() {
        return f(e);
    }
    let mut changed = false;
    let mut new = Vec::with_capacity(kids.len());
    for k in kids {
        let n = map_up_d(k, ctx, depth + 1, f)?;
        if !n.ptr_eq(k) && n != *k {
            changed = true;
        }
        new.push(n);
    }
    let base = if changed {
        rebuild(e, new, &ctx.limits)?
    } else {
        e.clone()
    };
    f(&base)
}

fn terms(e: &Expr) -> Vec<Expr> {
    match e.node() {
        Node::Add(v) => v.clone(),
        _ => vec![e.clone()],
    }
}

fn factors(e: &Expr) -> Vec<Expr> {
    match e.node() {
        Node::Mul(v) => v.clone(),
        _ => vec![e.clone()],
    }
}

fn int_of(e: &Expr) -> Option<i64> {
    let n = e.as_number()?;
    if !n.is_integer() {
        return None;
    }
    i64::try_from(&n.to_ibig()?).ok()
}

/// `(base, integer exponent)` of a factor (`x` is `(x, 1)`).
fn base_int_exp(f: &Expr) -> (Expr, i64) {
    if let Node::Pow(b, x) = f.node()
        && let Some(k) = int_of(x)
    {
        return (b.clone(), k);
    }
    (f.clone(), 1)
}

fn fn1(e: &Expr) -> Option<(&Func, &Expr)> {
    match e.node() {
        Node::Fn(f, a) if a.len() == 1 => Some((f, &a[0])),
        _ => None,
    }
}

fn has_fn(e: &Expr, pred: &dyn Fn(&Func) -> bool) -> bool {
    let mut stack: Vec<&Expr> = vec![e];
    while let Some(x) = stack.pop() {
        if let Node::Fn(f, _) = x.node()
            && pred(f)
        {
            return true;
        }
        stack.extend(x.node().children());
    }
    false
}

fn is_trig(f: &Func) -> bool {
    matches!(
        f,
        Func::Sin | Func::Cos | Func::Tan | Func::Cot | Func::Sec | Func::Csc
    )
}

fn num(v: i64) -> Expr {
    Expr::int(v)
}

fn half() -> Expr {
    Expr::rational(1, 2)
}

// ---------------------------------------------------------------- rules (all valid for complex values)

/// TR1/TR2: tan, cot, sec, csc in terms of sin and cos.
fn rule_sincos(e: &Expr, lim: &Limits) -> R<Expr> {
    let Some((f, x)) = fn1(e) else {
        return Ok(e.clone());
    };
    let s = || apply_fn(&Func::Sin, std::slice::from_ref(x), lim);
    let c = || apply_fn(&Func::Cos, std::slice::from_ref(x), lim);
    match f {
        Func::Tan => crate::expr::try_div(&s()?, &c()?, lim),
        Func::Cot => crate::expr::try_div(&c()?, &s()?, lim),
        Func::Sec => try_pow(&c()?, &num(-1), lim),
        Func::Csc => try_pow(&s()?, &num(-1), lim),
        _ => Ok(e.clone()),
    }
}

/// `exp(i*w) = cos(w) + i*sin(w)` (Euler) when the exponent is imaginary times a real coefficient.
fn rule_euler(e: &Expr, lim: &Limits) -> R<Expr> {
    let Some((Func::Exp, z)) = fn1(e) else {
        return Ok(e.clone());
    };
    let mut w_terms = Vec::new();
    for t in terms(z) {
        let (c, key) = split_coeff(&t);
        if !c.re.is_zero() || c.im.is_zero() {
            return Ok(e.clone());
        }
        w_terms.push(try_mul(&Expr::num(Number::real(c.im.clone())), &key, lim)?);
    }
    let w = try_add_all(&w_terms, lim)?;
    let c = apply_fn(&Func::Cos, std::slice::from_ref(&w), lim)?;
    let s = apply_fn(&Func::Sin, std::slice::from_ref(&w), lim)?;
    try_add(&c, &try_mul(&Expr::i(), &s, lim)?, lim)
}

/// exp(a)^n * exp(b) = exp(n*a + b) for integer n; exp(c*log(x)) = x^c; exp(log(x) + y) = x*exp(y).
fn rule_exp(e: &Expr, lim: &Limits) -> R<Expr> {
    match e.node() {
        Node::Mul(v) => {
            let mut args = Vec::new();
            let mut rest = Vec::new();
            for f in v {
                let (b, k) = base_int_exp(f);
                match fn1(&b) {
                    Some((Func::Exp, a)) => args.push(try_mul(&num(k), a, lim)?),
                    _ => rest.push(f.clone()),
                }
            }
            if args.len() < 2 {
                return Ok(e.clone());
            }
            let ex = elem::exp(&try_add_all(&args, lim)?, lim)?;
            rest.push(rule_exp(&ex, lim)?);
            try_mul_all(&rest, lim)
        }
        Node::Pow(b, x) => match (fn1(b), int_of(x)) {
            (Some((Func::Exp, a)), Some(k)) => elem::exp(&try_mul(&num(k), a, lim)?, lim),
            _ => Ok(e.clone()),
        },
        Node::Fn(Func::Exp, a) if a.len() == 1 => {
            let z = &a[0];
            // exp(c*log(x)) = x^c (principal power)
            let fs = factors(z);
            let logs: Vec<usize> = (0..fs.len())
                .filter(|&k| matches!(fn1(&fs[k]), Some((Func::Log, _))))
                .collect();
            if logs.len() == 1 && !matches!(z.node(), Node::Add(_)) {
                let k = logs[0];
                let base = fn1(&fs[k])
                    .map(|(_, x)| x.clone())
                    .unwrap_or_else(|| num(1));
                let mut c: Vec<Expr> = fs.clone();
                c.remove(k);
                return try_pow(&base, &try_mul_all(&c, lim)?, lim);
            }
            // exp(log(x) + y) = x*exp(y)
            if let Node::Add(ts) = z.node()
                && let Some(k) = ts
                    .iter()
                    .position(|t| matches!(fn1(t), Some((Func::Log, _))))
            {
                let x = fn1(&ts[k])
                    .map(|(_, x)| x.clone())
                    .unwrap_or_else(|| num(1));
                let mut r = ts.clone();
                r.remove(k);
                let ex = elem::exp(&try_add_all(&r, lim)?, lim)?;
                return try_mul(&x, &ex, lim);
            }
            Ok(e.clone())
        }
        _ => Ok(e.clone()),
    }
}

/// (z^a)^b = z^(a*b) for real rational a in (-1, 1] (valid for all complex z).
fn rule_pow(e: &Expr, iac: bool, lim: &Limits) -> R<Expr> {
    let Node::Pow(b, x) = e.node() else {
        return Ok(e.clone());
    };
    if let Node::Pow(z, a) = b.node() {
        let ok = iac
            || a.as_number().is_some_and(|n| {
                n.is_real()
                    && n.cmp_real(&Number::int(-1)) == Some(std::cmp::Ordering::Greater)
                    && n.cmp_real(&Number::one()) != Some(std::cmp::Ordering::Greater)
            });
        if ok {
            return try_pow(z, &try_mul(a, x, lim)?, lim);
        }
    }
    if iac && let Node::Mul(v) = b.node() {
        // IAC: (a*b)^c = a^c*b^c
        let parts: Vec<Expr> = v.iter().map(|f| try_pow(f, x, lim)).collect::<R<_>>()?;
        return try_mul_all(&parts, lim);
    }
    Ok(e.clone())
}

/// Port of SymPy simplify.sqrtdenest._sqrt_match/_sqrtdenest0 (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
/// sqrt(a + b*sqrt(c)) = sqrt((a + d)/2) + sign(b)*sqrt((a - d)/2) for rationals a > 0, c > 0 when
/// d^2 = a^2 - b^2*c is a rational square (then a + b*sqrt(c) > 0, so the root is the real one).
fn rule_denest(e: &Expr, lim: &Limits) -> R<Expr> {
    let Node::Pow(base, x) = e.node() else {
        return Ok(e.clone());
    };
    if x.as_number() != Some(&Number::rational(1, 2).unwrap_or_else(Number::one)) {
        return Ok(e.clone());
    }
    let Node::Add(v) = base.node() else {
        return Ok(e.clone());
    };
    if v.len() != 2 {
        return Ok(e.clone());
    }
    let real = |n: &Number| n.is_real().then(|| n.clone());
    let Some(a) = v[0]
        .as_number()
        .and_then(real)
        .or(v[1].as_number().and_then(real))
    else {
        return Ok(e.clone());
    };
    let other = if v[0].as_number().is_some() {
        &v[1]
    } else {
        &v[0]
    };
    let (b, root) = split_coeff(other);
    let Node::Pow(c, h) = root.node() else {
        return Ok(e.clone());
    };
    let (Some(c), Some(h)) = (c.as_number(), h.as_number()) else {
        return Ok(e.clone());
    };
    if Some(h) != Number::rational(1, 2).as_ref()
        || !b.is_real()
        || !c.is_real()
        || a.sign() != Some(1)
        || c.sign() != Some(1)
    {
        return Ok(e.clone());
    }
    let d2 = a.mul(&a).sub(&b.mul(&b).mul(c));
    if d2.sign() == Some(-1) {
        return Ok(e.clone());
    }
    let d = try_pow(&Expr::num(d2), &half(), lim)?;
    let Some(d) = d.as_number() else {
        return Ok(e.clone());
    };
    let two = Number::int(2);
    let (Some(p), Some(q)) = (a.add(d).checked_div(&two), a.sub(d).checked_div(&two)) else {
        return Ok(e.clone());
    };
    let sp = try_pow(&Expr::num(p), &half(), lim)?;
    let sq = try_pow(&Expr::num(q), &half(), lim)?;
    let sign = if b.sign() == Some(-1) { -1 } else { 1 };
    try_add(&sp, &try_mul(&num(sign), &sq, lim)?, lim)
}

/// IAC: log(a*b) = log(a) + log(b), log(a^b) = b*log(a), log(exp(x)) = x.
fn rule_log_iac(e: &Expr, lim: &Limits) -> R<Expr> {
    let Some((Func::Log, x)) = fn1(e) else {
        return Ok(e.clone());
    };
    match x.node() {
        Node::Mul(v) => {
            let parts: Vec<Expr> = v
                .iter()
                .map(|f| rule_log_iac(&elem::log(f, lim)?, lim))
                .collect::<R<_>>()?;
            try_add_all(&parts, lim)
        }
        Node::Pow(b, k) => try_mul(k, &rule_log_iac(&elem::log(b, lim)?, lim)?, lim),
        Node::Fn(Func::Exp, a) if a.len() == 1 => Ok(a[0].clone()),
        _ => Ok(e.clone()),
    }
}

/// sin(a)^p*cos(a)^q with p > 0 > q gives tan(a)^k (and cos/sin gives cot).
fn rule_tan(e: &Expr, lim: &Limits) -> R<Expr> {
    let Node::Mul(v) = e.node() else {
        return Ok(e.clone());
    };
    let mut fs: Vec<(Expr, i64)> = v.iter().map(base_int_exp).collect();
    let mut extra = Vec::new();
    let mut changed = false;
    for i in 0..fs.len() {
        for j in 0..fs.len() {
            if i == j {
                continue;
            }
            let (Some((f1, a1)), Some((f2, a2))) = (fn1(&fs[i].0), fn1(&fs[j].0)) else {
                continue;
            };
            let target = match (f1, f2) {
                (Func::Sin, Func::Cos) => Func::Tan,
                (Func::Cos, Func::Sin) => Func::Cot,
                _ => continue,
            };
            if a1 != a2 || fs[i].1 <= 0 || fs[j].1 >= 0 {
                continue;
            }
            let Some(nj) = fs[j].1.checked_neg() else {
                continue;
            };
            let k = fs[i].1.min(nj);
            let arg = a1.clone();
            fs[i].1 -= k;
            fs[j].1 += k;
            extra.push(try_pow(&apply_fn(&target, &[arg], lim)?, &num(k), lim)?);
            changed = true;
        }
    }
    if !changed {
        return Ok(e.clone());
    }
    for (b, k) in fs {
        if k != 0 {
            extra.push(try_pow(&b, &num(k), lim)?);
        }
    }
    try_mul_all(&extra, lim)
}

/// Kind of a two-factor trig term: `Mixed(sin arg, cos arg)`, `Cc(p, q)` or `Ss(p, q)`.
#[derive(Clone, PartialEq)]
enum Pair {
    Mixed(Expr, Expr),
    Cc(Expr, Expr),
    Ss(Expr, Expr),
}

/// A term as `coef * pair * rest` with exactly two sin/cos (sinh/cosh) factors of exponent 1.
fn trig_pair(t: &Expr, sin: &Func, cos: &Func) -> Option<(Number, Pair, Vec<Expr>)> {
    let (c, key) = split_coeff(t);
    let fs = factors(&key);
    let idx: Vec<usize> = (0..fs.len())
        .filter(|&k| fn1(&fs[k]).is_some_and(|(f, _)| f == sin || f == cos))
        .collect();
    if idx.len() != 2 {
        return None;
    }
    let (f1, a1) = fn1(&fs[idx[0]])?;
    let (f2, a2) = fn1(&fs[idx[1]])?;
    let pair = match (f1 == sin, f2 == sin) {
        (true, false) => Pair::Mixed(a1.clone(), a2.clone()),
        (false, true) => Pair::Mixed(a2.clone(), a1.clone()),
        (false, false) => Pair::Cc(a1.clone(), a2.clone()),
        (true, true) => Pair::Ss(a1.clone(), a2.clone()),
    };
    let rest: Vec<Expr> = (0..fs.len())
        .filter(|k| !idx.contains(k))
        .map(|k| fs[k].clone())
        .collect();
    Some((c, pair, rest))
}

fn same_set(p: &Expr, q: &Expr, r: &Expr, s: &Expr) -> bool {
    p == r && q == s || p == s && q == r
}

/// TR10i: sin(a)cos(b) + cos(a)sin(b) = sin(a + b), cos(a)cos(b) - sin(a)sin(b) = cos(a + b), the
/// difference forms, and the hyperbolic versions (cosh(a)cosh(b) + sinh(a)sinh(b) = cosh(a + b)).
fn rule_angle_sum(e: &Expr, hyp: bool, lim: &Limits) -> R<Expr> {
    let Node::Add(v) = e.node() else {
        return Ok(e.clone());
    };
    if v.len() > 40 {
        return Ok(e.clone());
    }
    let (sin, cos) = if hyp {
        (Func::Sinh, Func::Cosh)
    } else {
        (Func::Sin, Func::Cos)
    };
    let mut ts: Vec<Option<Expr>> = v.iter().cloned().map(Some).collect();
    let mut out = Vec::new();
    for i in 0..ts.len() {
        let Some(ti) = ts[i].clone() else { continue };
        let Some((ci, pi, ri)) = trig_pair(&ti, &sin, &cos) else {
            continue;
        };
        for j in (i + 1)..ts.len() {
            let Some(tj) = ts[j].clone() else { continue };
            let Some((cj, pj, rj)) = trig_pair(&tj, &sin, &cos) else {
                continue;
            };
            if ri != rj {
                continue;
            }
            let sign = if ci == cj {
                1
            } else if ci == cj.neg() {
                -1
            } else {
                continue;
            };
            // (coefficient, function, argument)
            let made = match (&pi, &pj) {
                (Pair::Mixed(s1, c1), Pair::Mixed(s2, c2)) if s1 == c2 && c1 == s2 && s1 != c1 => {
                    let arg = if sign == 1 {
                        try_add(s1, c1, lim)?
                    } else {
                        try_sub(s1, c1, lim)?
                    };
                    (ci.clone(), &sin, arg)
                }
                (Pair::Cc(p, q), Pair::Ss(r, s)) | (Pair::Ss(r, s), Pair::Cc(p, q))
                    if same_set(p, q, r, s) =>
                {
                    // k*cos*cos + sign*k*sin*sin; the cos*cos coefficient is the result coefficient
                    let k = if matches!(pi, Pair::Cc(..)) {
                        ci.clone()
                    } else {
                        cj.clone()
                    };
                    let plus = if hyp { sign == 1 } else { sign == -1 };
                    let arg = if plus {
                        try_add(p, q, lim)?
                    } else {
                        try_sub(p, q, lim)?
                    };
                    (k, &cos, arg)
                }
                _ => continue,
            };
            let rest = try_mul_all(&ri, lim)?;
            let f = apply_fn(made.1, &[made.2], lim)?;
            out.push(try_mul_all(&[Expr::num(made.0), f, rest], lim)?);
            ts[i] = None;
            ts[j] = None;
            break;
        }
    }
    if out.is_empty() {
        return Ok(e.clone());
    }
    out.extend(ts.into_iter().flatten());
    try_add_all(&out, lim)
}

/// cos(a)^n = cos(a)^(n mod 2) * (1 - sin(a)^2)^(n div 2) (or sin -> cos with `to_sin == false`).
fn rule_pyth(e: &Expr, to_sin: bool, lim: &Limits) -> R<Expr> {
    let Node::Pow(b, x) = e.node() else {
        return Ok(e.clone());
    };
    let Some(n) = int_of(x) else {
        return Ok(e.clone());
    };
    let (from, to) = if to_sin {
        (Func::Cos, Func::Sin)
    } else {
        (Func::Sin, Func::Cos)
    };
    match fn1(b) {
        Some((f, a)) if *f == from && n >= 2 => {
            let other = try_pow(&apply_fn(&to, std::slice::from_ref(a), lim)?, &num(2), lim)?;
            let q = try_pow(&try_sub(&num(1), &other, lim)?, &num(n / 2), lim)?;
            if n % 2 == 1 {
                try_mul(b, &q, lim)
            } else {
                Ok(q)
            }
        }
        _ => Ok(e.clone()),
    }
}

/// Power reduction (TR7/TR8 class): sin^2 = (1 - cos(2a))/2, cos^2 = (1 + cos(2a))/2,
/// sin(a)*cos(a) = sin(2a)/2.
fn rule_power_reduce(e: &Expr, lim: &Limits) -> R<Expr> {
    match e.node() {
        Node::Pow(b, x) if int_of(x) == Some(2) => {
            let Some((f, a)) = fn1(b) else {
                return Ok(e.clone());
            };
            let sign = match f {
                Func::Sin => -1,
                Func::Cos => 1,
                _ => return Ok(e.clone()),
            };
            let c2 = apply_fn(&Func::Cos, &[try_mul(&num(2), a, lim)?], lim)?;
            try_mul(
                &half(),
                &try_add(&num(1), &try_mul(&num(sign), &c2, lim)?, lim)?,
                lim,
            )
        }
        Node::Mul(v) => {
            let mut fs = v.clone();
            for i in 0..fs.len() {
                let Some((Func::Sin, a)) = fn1(&fs[i]) else {
                    continue;
                };
                let a = a.clone();
                if let Some(j) = fs
                    .iter()
                    .position(|g| matches!(fn1(g), Some((Func::Cos, b)) if *b == a))
                {
                    let s2 = apply_fn(&Func::Sin, &[try_mul(&num(2), &a, lim)?], lim)?;
                    fs[i] = try_mul(&half(), &s2, lim)?;
                    fs.remove(j);
                    return try_mul_all(&fs, lim);
                }
            }
            Ok(e.clone())
        }
        _ => Ok(e.clone()),
    }
}

// ---------------------------------------------------------------- simplify

#[derive(Clone, Copy, Debug)]
pub struct SimplifyOpts {
    pub steps: usize,
    pub ignore_analytic: bool,
    pub prefer_real: bool,
}

impl Default for SimplifyOpts {
    fn default() -> SimplifyOpts {
        SimplifyOpts {
            steps: 1,
            ignore_analytic: false,
            prefer_real: false,
        }
    }
}

/// Push `r` unless it failed for a reason other than cancellation.
fn keep(r: R<Expr>, out: &mut Vec<Expr>) -> R<()> {
    match r {
        Ok(e) => {
            if !out.contains(&e) {
                out.push(e);
            }
            Ok(())
        }
        Err(SymError::Cancelled) => Err(SymError::Cancelled),
        Err(_) => Ok(()),
    }
}

/// Canonicalize `beta(y, x)` -> `beta(x, y)` (sorted by `Ord`) so symmetric expressions cancel.
fn rule_beta_sym(e: &Expr) -> Expr {
    if let Node::Fn(Func::Beta, args) = e.node()
        && args.len() == 2
        && args[1] < args[0]
    {
        return Expr::func(Func::Beta, vec![args[1].clone(), args[0].clone()]);
    }
    e.clone()
}

/// Expand `gamma(u + k)` into `prod_{j=0}^{k-1} (u + j) * gamma(u)` for positive integer `k`.
fn gamma_shift_expr(anchor: &Expr, k: i64, lim: &Limits) -> R<Expr> {
    let mut parts = Vec::with_capacity(k as usize + 1);
    for j in 0..k {
        parts.push(try_add(anchor, &num(j), lim)?);
    }
    parts.push(apply_fn(&Func::Gamma, std::slice::from_ref(anchor), lim)?);
    try_mul_all(&parts, lim)
}

/// Split an already arithmetically-expanded expression into `(non_numeric_base, numeric_offset)`.
fn split_const_offset(expanded: &Expr, lim: &Limits) -> R<(Expr, Expr)> {
    if expanded.as_number().is_some() {
        return Ok((num(0), expanded.clone()));
    }
    if let Node::Add(ts) = expanded.node() {
        let mut nums = Vec::new();
        let mut rest = Vec::new();
        for t in ts {
            if t.as_number().is_some() {
                nums.push(t.clone());
            } else {
                rest.push(t.clone());
            }
        }
        let off = if nums.is_empty() {
            num(0)
        } else {
            try_add_all(&nums, lim)?
        };
        let base = if rest.is_empty() {
            num(0)
        } else if rest.len() == 1 {
            rest.pop().unwrap()
        } else {
            try_add_all(&rest, lim)?
        };
        return Ok((base, off));
    }
    Ok((expanded.clone(), num(0)))
}

/// Gamma ratio cancellation & Euler reflection inside a product (iterative, batched, cancellable):
/// - `gamma(x + 2)/gamma(x) -> x*(x + 1)` (any shifted pair with opposite exponent signs)
/// - `gamma(x)*gamma(1 - x) -> pi/sin(pi*x)` (any pair with `a + b` a small integer)
fn rule_gamma_mul(e: &Expr, ctx: &Context) -> R<Expr> {
    const MAX_PASSES: usize = 32;
    const MAX_PAIR_WORK: usize = 65_536;
    let lim = &ctx.limits;
    let mut cur = e.clone();

    struct GammaInfo {
        fs_idx: usize,
        orig: Expr,
        base: Expr,
        off: Expr,
    }

    for _pass in 0..MAX_PASSES {
        ctx.check_cancel()?;
        let Node::Mul(v) = cur.node() else {
            break;
        };
        let mut fs: Vec<(Expr, i64)> = v.iter().map(base_int_exp).collect();
        let mut g_info: Vec<GammaInfo> = Vec::new();
        let mut buckets: BTreeMap<Expr, Vec<usize>> = BTreeMap::new();
        for (idx, (b, _)) in fs.iter().enumerate() {
            if idx.is_multiple_of(64) {
                ctx.check_cancel()?;
            }
            if let Some((Func::Gamma, arg)) = fn1(b) {
                let expanded = arith_expand(arg, ctx)?;
                let (base, off) = split_const_offset(&expanded, lim)?;
                let g_pos = g_info.len();
                buckets.entry(base.clone()).or_default().push(g_pos);
                g_info.push(GammaInfo {
                    fs_idx: idx,
                    orig: arg.clone(),
                    base,
                    off,
                });
            }
        }
        if g_info.len() < 2 {
            break;
        }

        // 1. Batched ratio / opposite-sign shifted gamma pairs within each base bucket.
        let mut rewritten: Vec<Option<Expr>> = vec![None; fs.len()];
        let mut ratio_changed = false;
        let mut work = 0usize;
        for bucket in buckets.values() {
            if bucket.len() < 2 || work >= MAX_PAIR_WORK {
                continue;
            }
            for &pi in bucket {
                if work >= MAX_PAIR_WORK {
                    break;
                }
                let gi = &g_info[pi];
                let i = gi.fs_idx;
                if rewritten[i].is_some() {
                    continue;
                }
                for &pj in bucket {
                    if pi == pj {
                        continue;
                    }
                    work += 1;
                    if work.is_multiple_of(64) {
                        ctx.check_cancel()?;
                    }
                    if work >= MAX_PAIR_WORK {
                        break;
                    }
                    let gj = &g_info[pj];
                    let j = gj.fs_idx;
                    if fs[i].1.signum() == fs[j].1.signum() {
                        continue;
                    }
                    let diff = try_sub(&gi.off, &gj.off, lim)?;
                    if let Some(k) = int_of(&diff)
                        && (1..=20).contains(&k)
                    {
                        rewritten[i] = Some(gamma_shift_expr(&gj.orig, k, lim)?);
                        ratio_changed = true;
                        break;
                    }
                }
            }
        }
        if ratio_changed {
            let mut out = Vec::with_capacity(fs.len());
            for (idx, (b, p)) in fs.into_iter().enumerate() {
                let base = rewritten[idx].take().unwrap_or(b);
                out.push(try_pow(&base, &num(p), lim)?);
            }
            cur = try_mul_all(&out, lim)?;
            continue;
        }

        // 2. Batched Euler reflection: gamma(a)^p * gamma(b)^q with same sign and a + b = k in -20..=20.
        let mut extra_factors: Vec<Expr> = Vec::new();
        let mut refl_changed = false;
        for pi in 0..g_info.len() {
            if work >= MAX_PAIR_WORK {
                break;
            }
            let i = g_info[pi].fs_idx;
            if fs[i].1 == 0 {
                continue;
            }
            let neg_base = arith_expand(&try_mul(&num(-1), &g_info[pi].base, lim)?, ctx)?;
            let Some(cand_bucket) = buckets.get(&neg_base) else {
                continue;
            };
            for &pj in cand_bucket {
                if pj <= pi {
                    continue;
                }
                work += 1;
                if work.is_multiple_of(64) {
                    ctx.check_cancel()?;
                }
                if work >= MAX_PAIR_WORK {
                    break;
                }
                let j = g_info[pj].fs_idx;
                if fs[i].1 == 0 || fs[j].1 == 0 || fs[i].1.signum() != fs[j].1.signum() {
                    continue;
                }
                let sum = try_add(&g_info[pi].off, &g_info[pj].off, lim)?;
                let Some(k) = int_of(&sum) else {
                    continue;
                };
                if k.unsigned_abs() > 20 {
                    continue;
                }
                let ai = &g_info[pi].orig;
                let one_m_ai = try_sub(&num(1), ai, lim)?;
                let pi_ai = try_mul(&Expr::pi(), ai, lim)?;
                let sin_pi_ai = apply_fn(&Func::Sin, &[pi_ai], lim)?;
                let refl = crate::expr::try_div(&Expr::pi(), &sin_pi_ai, lim)?;
                let shift = k - 1;
                let mut factor = refl;
                if shift > 0 {
                    for m in 0..shift {
                        factor = try_mul(&factor, &try_add(&one_m_ai, &num(m), lim)?, lim)?;
                    }
                } else if shift < 0 {
                    for m in 1..=(-shift) {
                        factor =
                            crate::expr::try_div(&factor, &try_sub(&one_m_ai, &num(m), lim)?, lim)?;
                    }
                }
                let sgn = fs[i].1.signum();
                let mag = fs[i].1.unsigned_abs().min(fs[j].1.unsigned_abs());
                let Ok(mag_i64) = i64::try_from(mag) else {
                    continue;
                };
                let m_exp = mag_i64 * sgn;
                fs[i].1 -= m_exp;
                fs[j].1 -= m_exp;
                extra_factors.push(try_pow(&factor, &num(m_exp), lim)?);
                refl_changed = true;
                if fs[i].1 == 0 {
                    break;
                }
            }
        }
        if refl_changed {
            let mut out = Vec::with_capacity(fs.len() + extra_factors.len());
            for (b, p) in fs {
                if p != 0 {
                    out.push(try_pow(&b, &num(p), lim)?);
                }
            }
            out.extend(extra_factors);
            cur = try_mul_all(&out, lim)?;
            continue;
        }
        break;
    }
    Ok(cur)
}

/// Shift `gamma(u + k)` -> `u*(u+1)*...*(u+k-1)*gamma(u)` for positive integer offset `k <= 12`
/// (used as a candidate in `simplify` so sums like `gamma(x + 1) - x*gamma(x)` cancel to `0`).
fn gamma_expand_shifts(e: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    map_up(e, ctx, &mut |node| {
        let Some((Func::Gamma, arg)) = fn1(node) else {
            return Ok(node.clone());
        };
        if let Node::Add(ts) = arg.node()
            && let Some(pos) = ts
                .iter()
                .position(|t| int_of(t).is_some_and(|k| (1..=12).contains(&k)))
        {
            let k = int_of(&ts[pos]).unwrap_or(0);
            let mut rest = ts.clone();
            rest.remove(pos);
            let base = try_add_all(&rest, lim)?;
            return gamma_shift_expr(&base, k, lim);
        }
        Ok(node.clone())
    })
}

fn local_rules(e: &Expr, o: &SimplifyOpts, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    map_up(e, ctx, &mut |x| {
        let mut y = rule_exp(x, lim)?;
        y = rule_pow(&y, o.ignore_analytic, lim)?;
        y = rule_denest(&y, lim)?;
        if o.ignore_analytic {
            y = rule_log_iac(&y, lim)?;
        }
        y = rule_tan(&y, lim)?;
        y = rule_beta_sym(&y);
        y = rule_gamma_mul(&y, ctx)?;
        y = rule_angle_sum(&y, false, lim)?;
        rule_angle_sum(&y, true, lim)
    })
}

fn arith_expand(e: &Expr, ctx: &Context) -> R<Expr> {
    expand_expr(
        e,
        ExpandOpts {
            arithmetic_only: true,
            ignore_analytic: false,
        },
        ctx,
    )
}

/// Candidate forms of `cur` (each equal in value); `cur` itself is not included.
fn candidates(cur: &Expr, o: &SimplifyOpts, ctx: &Context) -> R<Vec<Expr>> {
    let lim = &ctx.limits;
    let mut c: Vec<Expr> = Vec::new();
    let local = local_rules(cur, o, ctx);
    let local = match local {
        Err(SymError::Cancelled) => return Err(SymError::Cancelled),
        Err(_) => cur.clone(),
        Ok(l) => l,
    };
    keep(Ok(local.clone()), &mut c)?;
    let mut seeds = vec![cur.clone()];
    if local != *cur {
        seeds.push(local);
    }
    let big = cur.size() > 4000;
    for x in &seeds {
        ctx.check_cancel()?;
        keep(simplify_fraction(x, false, ctx), &mut c)?;
        if big {
            continue;
        }
        keep(simplify_fraction(x, true, ctx), &mut c)?;
        keep(expand_expr(x, ExpandOpts::default(), ctx), &mut c)?;
        if x.size() <= 400 {
            keep(
                crate::factor::factor_expr(x, None, ctx).and_then(|f| try_mul_all(&f, lim)),
                &mut c,
            )?;
        }
        if has_fn(x, &|f| matches!(f, Func::Gamma))
            && let Ok(gs) = gamma_expand_shifts(x, ctx)
            && gs != *x
        {
            keep(Ok(gs.clone()), &mut c)?;
            keep(arith_expand(&gs, ctx), &mut c)?;
            keep(simplify_fraction(&gs, false, ctx), &mut c)?;
        }
        if has_fn(x, &|f| matches!(f, Func::Erfc))
            && let Ok(er) = rewrite_expr(x, "erf", ctx)
            && er != *x
        {
            keep(Ok(er.clone()), &mut c)?;
            keep(arith_expand(&er, ctx), &mut c)?;
        }
        let trig =
            has_fn(x, &|f| is_trig(f)) || has_fn(x, &|f| matches!(f, Func::Exp)) && has_imag(x);
        if !trig {
            continue;
        }
        let t = map_up(x, ctx, &mut |y| {
            let z = rule_sincos(y, lim)?;
            rule_euler(&z, lim)
        });
        let Ok(t) = t else {
            keep(t, &mut c)?;
            continue;
        };
        let mut bases = vec![t.clone()];
        keep(simplify_fraction(&t, false, ctx), &mut bases)?;
        for y in bases {
            ctx.check_cancel()?;
            let y1 = match expand_expr(&y, ExpandOpts::default(), ctx) {
                Ok(v) => v,
                Err(SymError::Cancelled) => return Err(SymError::Cancelled),
                Err(_) => continue,
            };
            keep(Ok(y1.clone()), &mut c)?;
            keep(simplify_fraction(&y, false, ctx), &mut c)?;
            // Pythagoras on the combined numerator and denominator: on the expanded sum every
            // term carries its own rewritten copy of the denominator, and simplify_fraction
            // then tried each copy as a factor base (188 s on optimtraj simpleWalker ddq2).
            let nd = match numden_expr(&y, ctx) {
                Ok(v) => Some(v),
                Err(SymError::Cancelled) => return Err(SymError::Cancelled),
                Err(_) => None,
            };
            for to_sin in [true, false] {
                let p = map_up(&y1, ctx, &mut |z| rule_pyth(z, to_sin, lim));
                if let Ok(p) = p {
                    keep(expand_expr(&p, ExpandOpts::default(), ctx), &mut c)?;
                }
                let Some((n, d)) = &nd else {
                    continue;
                };
                let q = map_up(n, ctx, &mut |z| rule_pyth(z, to_sin, lim)).and_then(|pn| {
                    let pd = map_up(d, ctx, &mut |z| rule_pyth(z, to_sin, lim))?;
                    crate::expr::try_div(&pn, &pd, lim)
                });
                if let Ok(q) = q {
                    keep(simplify_fraction(&q, false, ctx), &mut c)?;
                    keep(simplify_fraction(&q, true, ctx), &mut c)?;
                }
            }
            let pr = map_up(&y1, ctx, &mut |z| rule_power_reduce(z, lim))
                .and_then(|p| arith_expand(&p, ctx));
            keep(pr, &mut c)?;
        }
    }
    // tidy every candidate: tan/cot, angle sums, exp merging
    let mut out = Vec::with_capacity(c.len() * 2);
    for e in c {
        ctx.check_cancel()?;
        let t = local_rules(&e, o, ctx);
        keep(Ok(e), &mut out)?;
        keep(t, &mut out)?;
    }
    Ok(out)
}

fn has_imag(e: &Expr) -> bool {
    let mut stack: Vec<&Expr> = vec![e];
    while let Some(x) = stack.pop() {
        if let Node::Num(n) = x.node()
            && !n.is_real()
        {
            return true;
        }
        stack.extend(x.node().children());
    }
    false
}

fn better(a: &Expr, b: &Expr, o: &SimplifyOpts) -> bool {
    let (ca, cb) = (cost(a, o.prefer_real), cost(b, o.prefer_real));
    (ca, a.size(), a.depth()) < (cb, b.size(), b.depth())
}

fn search(cur: &Expr, o: &SimplifyOpts, ctx: &Context, all: &mut Option<Vec<Expr>>) -> R<Expr> {
    let mut cur = cur.clone();
    let rounds = 3 + o.steps.max(1);
    for _ in 0..rounds {
        ctx.check_cancel()?;
        let cands = candidates(&cur, o, ctx)?;
        if let Some(acc) = all.as_mut() {
            for e in &cands {
                if !acc.contains(e) {
                    acc.push(e.clone());
                }
            }
        }
        let mut best = cur.clone();
        for e in cands {
            if better(&e, &best, o) {
                best = e;
            }
        }
        if best == cur {
            break;
        }
        cur = best;
    }
    Ok(cur)
}

fn simp_rec(e: &Expr, o: &SimplifyOpts, ctx: &Context, depth: usize) -> R<Expr> {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(depth_err(lim));
    }
    ctx.check_cancel()?;
    if let Node::Fn(Func::Piecewise, args) = e.node() {
        let mut new = Vec::with_capacity(args.len());
        for a in args {
            new.push(simp_rec(a, o, ctx, depth + 1)?);
        }
        return crate::piecewise::eval_piecewise(&new, ctx);
    }
    let kids: Vec<&Expr> = e.node().children().collect();
    if kids.is_empty() {
        return Ok(e.clone());
    }
    let mut changed = false;
    let mut new = Vec::with_capacity(kids.len());
    for k in kids {
        let n = simp_rec(k, o, ctx, depth + 1)?;
        if n != *k {
            changed = true;
        }
        new.push(n);
    }
    let cur = match e.node() {
        Node::Fn(Func::Heaviside, _) if new.len() == 1 => {
            crate::piecewise::eval_heaviside(&new[0], ctx)?
        }
        Node::Fn(Func::Dirac, _) => crate::piecewise::eval_dirac(&new, ctx)?,
        Node::Fn(Func::KroneckerDelta, _) if new.len() == 2 => {
            crate::piecewise::eval_kronecker_delta(&new[0], &new[1], ctx)?
        }
        Node::Fn(Func::RectangularPulse, _) if new.len() == 3 => {
            crate::piecewise::eval_rectangular_pulse(&new[0], &new[1], &new[2], ctx)?
        }
        Node::Fn(Func::TriangularPulse, _) if new.len() == 4 => {
            crate::piecewise::eval_triangular_pulse(&new[0], &new[1], &new[2], &new[3], ctx)?
        }
        _ if changed => rebuild(e, new, lim)?,
        _ => e.clone(),
    };
    if matches!(cur.node(), Node::Rel(..) | Node::Logic(..) | Node::Bool(_)) {
        return Ok(cur);
    }
    let r = search(&cur, o, ctx, &mut None)?;
    Ok(if better(e, &r, o) { e.clone() } else { r })
}

/// simplify for one element.
pub fn simplify_expr(e: &Expr, o: &SimplifyOpts, ctx: &Context) -> R<Expr> {
    let r = simp_rec(e, o, ctx, 0)?;
    // a second pass from the result reaches the fixed point in nearly every case (idempotence)
    let r2 = simp_rec(&r, o, ctx, 0)?;
    Ok(if better(&r2, &r, o) { r2 } else { r })
}

/// `'All', true`: the result first, then the other equivalent forms found, by complexity.
pub fn simplify_all(e: &Expr, o: &SimplifyOpts, ctx: &Context) -> R<Vec<Expr>> {
    let best = simplify_expr(e, o, ctx)?;
    let mut acc = Some(vec![e.clone()]);
    search(e, o, ctx, &mut acc)?;
    let mut v = acc.unwrap_or_default();
    v.retain(|x| *x != best);
    v.sort_by_key(|x| (cost(x, o.prefer_real), x.size(), x.depth()));
    v.truncate(15);
    v.insert(0, best);
    Ok(v)
}

fn text(a: &Arg) -> Option<&str> {
    match a {
        Arg::Text(t) => Some(t),
        _ => None,
    }
}

fn truthy(a: &Arg) -> R<bool> {
    match a {
        Arg::Logical { data, .. } if data.len() == 1 => Ok(data[0]),
        Arg::Double { re, .. } if re.len() == 1 => Ok(re[0] != 0.0),
        Arg::Sym(s) if s.is_scalar() => match s.data[0].node() {
            Node::Bool(b) => Ok(*b),
            _ => Ok(!s.data[0].is_zero()),
        },
        _ => Err(invalid("Option value must be true or false.")),
    }
}

fn positive_int(a: &Arg) -> Option<usize> {
    let v = match a {
        Arg::Double { re, im: None, .. } if re.len() == 1 => re[0],
        Arg::Sym(s) if s.is_scalar() => {
            let n = int_of(&s.data[0])?;
            n as f64
        }
        _ => return None,
    };
    (v >= 1.0 && v.fract() == 0.0 && v < 1e9).then_some(v as usize)
}

/// `simplify(S)`, `simplify(S, 'Steps', n, 'IgnoreAnalyticConstraints', tf, 'Criterion', c,
/// 'All', tf, 'Seconds', t)` (Seconds is accepted and ignored: the cancel flag bounds the time).
pub fn simplify_fn(args: &[Arg], ctx: &Context) -> R<Vec<Out>> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if matches!(args[0], Arg::Text(_)) {
        return Err(invalid("First argument must be a symbolic expression."));
    }
    let mut o = SimplifyOpts::default();
    let mut all = false;
    let mut k = 1;
    while k < args.len() {
        let name = text(&args[k]).ok_or_else(|| invalid("Too many input arguments."))?;
        let v = args
            .get(k + 1)
            .ok_or_else(|| invalid(&format!("Option '{name}' needs a value.")))?;
        if name.eq_ignore_ascii_case("Steps") {
            o.steps = positive_int(v)
                .ok_or_else(|| invalid("Steps must be a positive integer."))?
                .min(1000);
        } else if name.eq_ignore_ascii_case("IgnoreAnalyticConstraints") {
            o.ignore_analytic = truthy(v)?;
        } else if name.eq_ignore_ascii_case("All") {
            all = truthy(v)?;
        } else if name.eq_ignore_ascii_case("Seconds") {
            if !matches!(v, Arg::Double { .. } | Arg::Sym(_)) {
                return Err(invalid("Seconds must be a positive number."));
            }
        } else if name.eq_ignore_ascii_case("Criterion") {
            match text(v) {
                Some(c) if c.eq_ignore_ascii_case("preferReal") => o.prefer_real = true,
                Some(c) if c.eq_ignore_ascii_case("default") => o.prefer_real = false,
                _ => return Err(invalid("Criterion must be 'default' or 'preferReal'.")),
            }
        } else {
            return Err(invalid(&format!("Invalid option '{name}'.")));
        }
        k += 2;
    }
    let a = to_sym(&args[0], ctx)?;
    if all {
        if !a.is_scalar() {
            return Err(invalid("simplify with 'All', true needs a scalar input."));
        }
        let v = simplify_all(&a.data[0], &o, ctx)?;
        let n = v.len();
        return Ok(vec![Arg::Sym(SymArray::from_vec(v, &[n, 1])?)]);
    }
    Ok(vec![Arg::Sym(a.map(|e| simplify_expr(e, &o, ctx))?)])
}

// ---------------------------------------------------------------- combine

fn is_pos_rational(e: &Expr) -> bool {
    e.as_number()
        .is_some_and(|n| n.is_real() && n.sign() == Some(1))
}

/// Powers with one exponent: p^e*q^e = (p*q)^e for positive rationals p, q (and any bases with IAC).
fn combine_pow(e: &Expr, iac: bool, lim: &Limits) -> R<Expr> {
    let Node::Mul(v) = e.node() else {
        return Ok(e.clone());
    };
    let mut groups: Vec<(Expr, Vec<Expr>)> = Vec::new();
    let mut rest = Vec::new();
    for f in v {
        if let Node::Pow(b, x) = f.node()
            && int_of(x).is_none()
            && (is_pos_rational(b) || iac)
        {
            if let Some(g) = groups.iter_mut().find(|g| g.0 == *x) {
                g.1.push(b.clone());
            } else {
                groups.push((x.clone(), vec![b.clone()]));
            }
            continue;
        }
        rest.push(f.clone());
    }
    if groups.iter().all(|g| g.1.len() < 2) {
        return Ok(e.clone());
    }
    for (x, bs) in groups {
        let b = try_mul_all(&bs, lim)?;
        rest.push(try_pow(&b, &x, lim)?);
    }
    try_mul_all(&rest, lim)
}

/// log(p) + log(q) = log(p*q), n*log(p) = log(p^n) for positive rationals p, q and integer n;
/// with IAC for any arguments and rational coefficients.
fn combine_log(e: &Expr, iac: bool, lim: &Limits) -> R<Expr> {
    let Node::Add(v) = e.node() else {
        if iac && let Node::Mul(_) = e.node() {
            let (c, key) = split_coeff(e);
            if let Some((Func::Log, x)) = fn1(&key)
                && c.is_real()
            {
                return elem::log(&try_pow(x, &Expr::num(c), lim)?, lim);
            }
        }
        return Ok(e.clone());
    };
    let mut args = Vec::new();
    let mut rest = Vec::new();
    for t in v {
        let (c, key) = split_coeff(t);
        if let Some((Func::Log, x)) = fn1(&key)
            && c.is_real()
            && (iac || is_pos_rational(x) && c.is_integer())
        {
            args.push(try_pow(x, &Expr::num(c), lim)?);
            continue;
        }
        rest.push(t.clone());
    }
    if args.len() < 2 {
        return Ok(e.clone());
    }
    rest.push(elem::log(&try_mul_all(&args, lim)?, lim)?);
    try_add_all(&rest, lim)
}

/// Product of two sin/cos (or sinh/cosh) factors as a sum (TR8), one pair per call.
fn product_to_sum(e: &Expr, hyp: bool, lim: &Limits) -> R<Option<Expr>> {
    let (sin, cos) = if hyp {
        (Func::Sinh, Func::Cosh)
    } else {
        (Func::Sin, Func::Cos)
    };
    let mut fs: Vec<Expr> = Vec::new();
    for f in factors(e) {
        let (b, k) = base_int_exp(&f);
        if k > 1 && fn1(&b).is_some_and(|(g, _)| *g == sin || *g == cos) {
            if k > 64 {
                // too many factors to expand: leave the term unchanged (never truncate)
                return Ok(None);
            }
            for _ in 0..k {
                fs.push(b.clone());
            }
        } else {
            fs.push(f);
        }
    }
    let idx: Vec<usize> = (0..fs.len())
        .filter(|&k| fn1(&fs[k]).is_some_and(|(g, _)| *g == sin || *g == cos))
        .collect();
    if idx.len() < 2 {
        return Ok(None);
    }
    let (Some((f1, a)), Some((f2, b))) = (fn1(&fs[idx[0]]), fn1(&fs[idx[1]])) else {
        return Ok(None);
    };
    let (f1, f2, a, b) = (f1.clone(), f2.clone(), a.clone(), b.clone());
    let s = |x: Expr| apply_fn(&sin, &[x], lim);
    let c = |x: Expr| apply_fn(&cos, &[x], lim);
    let apb = try_add(&a, &b, lim)?;
    let amb = try_sub(&a, &b, lim)?;
    let bma = try_sub(&b, &a, lim)?;
    let sum = if f1 == sin && f2 == cos {
        try_add(&s(apb)?, &s(amb)?, lim)?
    } else if f1 == cos && f2 == sin {
        try_add(&s(apb)?, &s(bma)?, lim)?
    } else if f1 == cos {
        try_add(&c(apb)?, &c(amb)?, lim)?
    } else if hyp {
        try_sub(&c(apb)?, &c(amb)?, lim)?
    } else {
        try_sub(&c(amb)?, &c(apb)?, lim)?
    };
    let mut rest: Vec<Expr> = (0..fs.len())
        .filter(|k| *k != idx[0] && *k != idx[1])
        .map(|k| fs[k].clone())
        .collect();
    rest.push(half());
    rest.push(sum);
    Ok(Some(try_mul_all(&rest, lim)?))
}

fn combine_sincos(e: &Expr, hyp: bool, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let mut cur = arith_expand(e, ctx)?;
    for _ in 0..64 {
        ctx.check_cancel()?;
        let mut changed = false;
        let mut out = Vec::new();
        for t in terms(&cur) {
            match product_to_sum(&t, hyp, lim)? {
                Some(n) => {
                    changed = true;
                    out.push(n);
                }
                None => out.push(t),
            }
        }
        if !changed {
            break;
        }
        cur = arith_expand(&try_add_all(&out, lim)?, ctx)?;
    }
    Ok(cur)
}

/// Pop an active index `j != skip` from `map[key]`.
fn take_other_factor(
    map: &mut BTreeMap<Expr, Vec<usize>>,
    key: &Expr,
    skip: usize,
    fs: &[Option<Expr>],
) -> Option<usize> {
    let list = map.get_mut(key)?;
    while let Some(j) = list.pop() {
        if j != skip && fs[j].is_some() {
            return Some(j);
        }
    }
    None
}

/// x*gamma(x) = gamma(x + 1), gamma(x)/(x - 1) = gamma(x - 1) (iterative, batched, cancellable).
fn combine_gamma(e: &Expr, ctx: &Context) -> R<Expr> {
    ctx.check_cancel()?;
    let lim = &ctx.limits;
    let Node::Mul(v) = e.node() else {
        return Ok(e.clone());
    };
    let mut fs: Vec<Option<Expr>> = v.iter().cloned().map(Some).collect();
    let mut plain_pos: BTreeMap<Expr, Vec<usize>> = BTreeMap::new();
    let mut inv_pos: BTreeMap<Expr, Vec<usize>> = BTreeMap::new();
    let mut gamma_indices: Vec<usize> = Vec::new();
    for (i, f) in v.iter().enumerate() {
        if i.is_multiple_of(64) {
            ctx.check_cancel()?;
        }
        if matches!(fn1(f), Some((Func::Gamma, _))) {
            gamma_indices.push(i);
        }
        plain_pos.entry(f.clone()).or_default().push(i);
        if let Node::Pow(b, x) = f.node()
            && x.as_number().is_some_and(Number::is_minus_one)
        {
            inv_pos.entry(b.clone()).or_default().push(i);
        }
    }
    if gamma_indices.is_empty() {
        return Ok(e.clone());
    }
    let max_steps = fs.len().saturating_mul(8).clamp(1024, 65_536);
    let mut steps = 0usize;
    let mut changed = false;
    for &i in &gamma_indices {
        loop {
            if steps >= max_steps {
                break;
            }
            if steps.is_multiple_of(64) {
                ctx.check_cancel()?;
            }
            let Some(cur) = fs[i].as_ref() else {
                break;
            };
            let Some((Func::Gamma, g_ref)) = fn1(cur) else {
                break;
            };
            let g = g_ref.clone();
            if let Some(j) = take_other_factor(&mut plain_pos, &g, i, &fs) {
                fs[j] = None;
                let next_arg = try_add(&g, &num(1), lim)?;
                fs[i] = Some(Expr::func(Func::Gamma, vec![next_arg]));
                changed = true;
                steps += 1;
                continue;
            }
            let gm1 = try_sub(&g, &num(1), lim)?;
            if let Some(j) = take_other_factor(&mut inv_pos, &gm1, i, &fs) {
                fs[j] = None;
                fs[i] = Some(Expr::func(Func::Gamma, vec![gm1]));
                changed = true;
                steps += 1;
                continue;
            }
            break;
        }
    }
    if !changed {
        return Ok(e.clone());
    }
    let out: Vec<Expr> = fs.into_iter().flatten().collect();
    try_mul_all(&out, lim)
}

/// atan(x) + atan(y) = atan((x + y)/(1 - x*y)) for real rationals with x*y < 1 (any args with IAC).
fn combine_atan(e: &Expr, iac: bool, lim: &Limits) -> R<Expr> {
    let Node::Add(v) = e.node() else {
        return Ok(e.clone());
    };
    let mut ts: Vec<Option<Expr>> = v.iter().cloned().map(Some).collect();
    let mut out = Vec::new();
    for i in 0..ts.len() {
        let Some(Some((Func::Atan, x))) = ts[i].as_ref().map(fn1) else {
            continue;
        };
        let x = x.clone();
        for j in (i + 1)..ts.len() {
            let Some(Some((Func::Atan, y))) = ts[j].as_ref().map(fn1) else {
                continue;
            };
            let y = y.clone();
            let xy = try_mul(&x, &y, lim)?;
            let ok = iac
                || xy.as_number().is_some_and(|n| {
                    n.is_real() && n.cmp_real(&Number::one()) == Some(std::cmp::Ordering::Less)
                }) && x.as_number().is_some_and(Number::is_real)
                    && y.as_number().is_some_and(Number::is_real);
            if !ok {
                continue;
            }
            let arg =
                crate::expr::try_div(&try_add(&x, &y, lim)?, &try_sub(&num(1), &xy, lim)?, lim)?;
            out.push(elem::inv_trig(Func::Atan, &arg, lim)?);
            ts[i] = None;
            ts[j] = None;
            break;
        }
    }
    if out.is_empty() {
        return Ok(e.clone());
    }
    out.extend(ts.into_iter().flatten());
    try_add_all(&out, lim)
}

/// combine for one element and target.
pub fn combine_expr(e: &Expr, target: &str, iac: bool, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    match target {
        "pow" => map_up(e, ctx, &mut |x| {
            let y = combine_pow(x, iac, lim)?;
            rule_exp_merge_only(&y, lim)
        }),
        "exp" => map_up(e, ctx, &mut |x| rule_exp_merge_only(x, lim)),
        "log" => map_up(e, ctx, &mut |x| combine_log(x, iac, lim)),
        "sincos" => combine_sincos(e, false, ctx),
        "sinhcosh" => combine_sincos(e, true, ctx),
        "gamma" => map_up(e, ctx, &mut |x| combine_gamma(x, ctx)),
        "atan" => map_up(e, ctx, &mut |x| combine_atan(x, iac, lim)),
        "int" => Err(invalid("combine with target 'int' is not supported yet.")),
        _ => Err(invalid(
            "Target must be one of 'atan', 'exp', 'gamma', 'int', 'log', 'pow', 'sincos', 'sinhcosh'.",
        )),
    }
}

/// exp(a)*exp(b) = exp(a + b) and exp(a)^n = exp(n*a) only (no log rules).
fn rule_exp_merge_only(e: &Expr, lim: &Limits) -> R<Expr> {
    match e.node() {
        Node::Mul(_) | Node::Pow(..) => rule_exp(e, lim),
        _ => Ok(e.clone()),
    }
}

/// `combine(S)`, `combine(S, T)`, `combine(..., 'IgnoreAnalyticConstraints', tf)`.
pub fn combine_fn(args: &[Arg], ctx: &Context) -> R<Vec<Out>> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    let mut target = "pow".to_string();
    let mut iac = false;
    let mut k = 1;
    while k < args.len() {
        let t = text(&args[k]).ok_or_else(|| invalid("Target must be text."))?;
        if t.eq_ignore_ascii_case("IgnoreAnalyticConstraints") {
            let v = args
                .get(k + 1)
                .ok_or_else(|| invalid("Option 'IgnoreAnalyticConstraints' needs a value."))?;
            iac = truthy(v)?;
            k += 2;
            continue;
        }
        if k != 1 {
            return Err(invalid(&format!("Invalid option '{t}'.")));
        }
        target = t.to_ascii_lowercase();
        k += 1;
    }
    let a = to_sym(&args[0], ctx)?;
    Ok(vec![Arg::Sym(
        a.map(|e| combine_expr(e, &target, iac, ctx))?,
    )])
}

// ---------------------------------------------------------------- rewrite

fn ii() -> Expr {
    Expr::i()
}

/// One function node rewritten for `target` (None = unchanged).
fn rewrite_node(f: &Func, x: &Expr, target: &str, lim: &Limits) -> R<Option<Expr>> {
    use crate::expr::try_div as div;
    let mul = |a: &Expr, b: &Expr| try_mul(a, b, lim);
    let add = |a: &Expr, b: &Expr| try_add(a, b, lim);
    let sub = |a: &Expr, b: &Expr| try_sub(a, b, lim);
    let pw = |a: &Expr, b: i64| try_pow(a, &num(b), lim);
    let ex = |a: &Expr| elem::exp(a, lim);
    let lg = |a: &Expr| elem::log(a, lim);
    let sq = |a: &Expr| try_pow(a, &half(), lim);
    let one = num(1);
    let r = match (target, f) {
        // ---- exp: trig and hyperbolic through exp (inverse functions through log)
        ("exp", Func::Sin) => {
            let a = mul(&ex(&mul(&ii().neg_expr(lim)?, x)?)?, &ii())?;
            let b = mul(&ex(&mul(&ii(), x)?)?, &ii())?;
            sub(&mul(&half(), &a)?, &mul(&half(), &b)?)?
        }
        ("exp", Func::Cos) => add(
            &mul(&half(), &ex(&mul(&ii().neg_expr(lim)?, x)?)?)?,
            &mul(&half(), &ex(&mul(&ii(), x)?)?)?,
        )?,
        ("exp", Func::Tan) => {
            let e2 = ex(&mul(&mul(&num(2), &ii())?, x)?)?;
            let n = mul(&num(-1), &sub(&mul(&e2, &ii())?, &ii())?)?;
            div(&n, &add(&e2, &one)?, lim)?
        }
        ("exp", Func::Cot) => {
            let e2 = ex(&mul(&mul(&num(2), &ii())?, x)?)?;
            let n = add(&mul(&e2, &ii())?, &ii())?;
            div(&n, &sub(&e2, &one)?, lim)?
        }
        ("exp", Func::Sec) | ("exp", Func::Csc) | ("exp", Func::Sech) | ("exp", Func::Csch) => {
            let g = match f {
                Func::Sec => Func::Cos,
                Func::Csc => Func::Sin,
                Func::Sech => Func::Cosh,
                _ => Func::Sinh,
            };
            let inner = rewrite_node(&g, x, "exp", lim)?.unwrap_or_else(|| num(1));
            pw(&inner, -1)?
        }
        ("exp", Func::Sinh) => sub(
            &mul(&half(), &ex(x)?)?,
            &mul(&half(), &ex(&x.neg_expr(lim)?)?)?,
        )?,
        ("exp", Func::Cosh) => add(
            &mul(&half(), &ex(x)?)?,
            &mul(&half(), &ex(&x.neg_expr(lim)?)?)?,
        )?,
        ("exp", Func::Tanh) => {
            let e2 = ex(&mul(&num(2), x)?)?;
            div(&sub(&e2, &one)?, &add(&e2, &one)?, lim)?
        }
        ("exp", Func::Coth) => {
            let e2 = ex(&mul(&num(2), x)?)?;
            div(&add(&e2, &one)?, &sub(&e2, &one)?, lim)?
        }
        ("exp", g) | ("log", g) if is_inverse(g) => match inverse_log(g, x, lim)? {
            Some(v) => v,
            None => return Ok(None),
        },
        // ---- sincos
        ("sincos", Func::Tan | Func::Cot | Func::Sec | Func::Csc) => {
            rule_sincos(&Expr::func(f.clone(), vec![x.clone()]), lim)?
        }
        ("sincos", Func::Exp) => {
            let ix = mul(&ii(), x)?;
            let c = apply_fn(&Func::Cos, std::slice::from_ref(&ix), lim)?;
            let s = apply_fn(&Func::Sin, &[ix], lim)?;
            sub(&c, &mul(&ii(), &s)?)?
        }
        ("sincos", Func::Sinh) => {
            let s = apply_fn(&Func::Sin, &[mul(&ii(), x)?], lim)?;
            mul(&ii().neg_expr(lim)?, &s)?
        }
        ("sincos", Func::Cosh) => apply_fn(&Func::Cos, &[mul(&ii(), x)?], lim)?,
        ("sincos", Func::Tanh) => {
            let ix = mul(&ii(), x)?;
            let s = apply_fn(&Func::Sin, std::slice::from_ref(&ix), lim)?;
            let c = apply_fn(&Func::Cos, &[ix], lim)?;
            mul(&ii().neg_expr(lim)?, &div(&s, &c, lim)?)?
        }
        // ---- sin: cos(x) = 1 - 2*sin(x/2)^2
        ("sin", Func::Cos) => sub(&one, &mul(&num(2), &pw(&sin_half(x, lim)?, 2)?)?)?,
        ("sin", Func::Tan | Func::Cot | Func::Sec | Func::Csc) => {
            let s = apply_fn(&Func::Sin, std::slice::from_ref(x), lim)?;
            let c = sub(&one, &mul(&num(2), &pw(&sin_half(x, lim)?, 2)?)?)?;
            match f {
                Func::Tan => div(&s, &c, lim)?,
                Func::Cot => div(&c, &s, lim)?,
                Func::Sec => pw(&c, -1)?,
                _ => pw(&s, -1)?,
            }
        }
        // ---- cos: sin(x) = -cos(x + pi/2)  (kept unevaluated)
        ("cos", Func::Sin | Func::Tan | Func::Cot | Func::Csc) => {
            let s = mul(
                &num(-1),
                &Expr::func(Func::Cos, vec![add(x, &div(&Expr::pi(), &num(2), lim)?)?]),
            )?;
            let c = apply_fn(&Func::Cos, std::slice::from_ref(x), lim)?;
            match f {
                Func::Sin => s,
                Func::Tan => div(&s, &c, lim)?,
                Func::Cot => div(&c, &s, lim)?,
                _ => pw(&s, -1)?,
            }
        }
        ("cos", Func::Sec) => pw(&apply_fn(&Func::Cos, std::slice::from_ref(x), lim)?, -1)?,
        // ---- tan / cot half-angle forms
        ("tan", Func::Sin | Func::Cos | Func::Cot | Func::Sec | Func::Csc) => {
            let t = apply_fn(&Func::Tan, &[mul(&half(), x)?], lim)?;
            let t2 = pw(&t, 2)?;
            let s = div(&mul(&num(2), &t)?, &add(&t2, &one)?, lim)?;
            let c = mul(&num(-1), &div(&sub(&t2, &one)?, &add(&t2, &one)?, lim)?)?;
            match f {
                Func::Sin => s,
                Func::Cos => c,
                Func::Cot => pw(&apply_fn(&Func::Tan, std::slice::from_ref(x), lim)?, -1)?,
                Func::Sec => div(&add(&t2, &one)?, &sub(&one, &t2)?, lim)?,
                _ => div(&add(&t2, &one)?, &mul(&num(2), &t)?, lim)?,
            }
        }
        ("cot", Func::Sin | Func::Cos | Func::Tan | Func::Sec | Func::Csc) => {
            let t = apply_fn(&Func::Cot, &[mul(&half(), x)?], lim)?;
            let t2 = pw(&t, 2)?;
            match f {
                Func::Sin => div(&mul(&num(2), &t)?, &add(&t2, &one)?, lim)?,
                Func::Cos => div(&sub(&t2, &one)?, &add(&t2, &one)?, lim)?,
                Func::Tan => pw(&apply_fn(&Func::Cot, std::slice::from_ref(x), lim)?, -1)?,
                Func::Sec => div(&add(&t2, &one)?, &sub(&t2, &one)?, lim)?,
                _ => div(&add(&t2, &one)?, &mul(&num(2), &t)?, lim)?,
            }
        }
        // ---- sinhcosh
        ("sinhcosh", Func::Exp) => add(
            &apply_fn(&Func::Cosh, std::slice::from_ref(x), lim)?,
            &apply_fn(&Func::Sinh, std::slice::from_ref(x), lim)?,
        )?,
        ("sinhcosh", Func::Tanh | Func::Coth | Func::Sech | Func::Csch) => {
            let s = apply_fn(&Func::Sinh, std::slice::from_ref(x), lim)?;
            let c = apply_fn(&Func::Cosh, std::slice::from_ref(x), lim)?;
            match f {
                Func::Tanh => div(&s, &c, lim)?,
                Func::Coth => div(&c, &s, lim)?,
                Func::Sech => pw(&c, -1)?,
                _ => pw(&s, -1)?,
            }
        }
        // ---- tanh half-argument forms
        ("tanh", Func::Sinh | Func::Cosh | Func::Coth | Func::Exp) => {
            let t = apply_fn(&Func::Tanh, &[mul(&half(), x)?], lim)?;
            let t2 = pw(&t, 2)?;
            match f {
                Func::Sinh => div(&mul(&num(2), &t)?, &sub(&one, &t2)?, lim)?,
                Func::Cosh => div(&add(&t2, &one)?, &sub(&one, &t2)?, lim)?,
                Func::Coth => pw(&apply_fn(&Func::Tanh, std::slice::from_ref(x), lim)?, -1)?,
                _ => div(&add(&t, &one)?, &sub(&one, &t)?, lim)?,
            }
        }
        // ---- inverse trig among themselves (identities valid for all complex x)
        ("asin", Func::Acos) => sub(
            &div(&Expr::pi(), &num(2), lim)?,
            &apply_fn(&Func::Asin, std::slice::from_ref(x), lim)?,
        )?,
        ("acos", Func::Asin) => sub(
            &div(&Expr::pi(), &num(2), lim)?,
            &apply_fn(&Func::Acos, std::slice::from_ref(x), lim)?,
        )?,
        ("atan", Func::Acot) => apply_fn(&Func::Atan, &[pw(x, -1)?], lim)?,
        ("acot", Func::Atan) => apply_fn(&Func::Acot, &[pw(x, -1)?], lim)?,
        // ---- sqrt: abs(x) = sqrt(x*conj(x))
        ("sqrt", Func::Abs) => sq(&mul(x, &crate::array::conj(x, lim)?)?)?,
        // ---- exp and hyperbolic through sin(i*x), cos(i*x): sinh(x) = -i*sin(i*x),
        // cosh(x) = cos(i*x); target 'sin' also writes cos(i*x) = 1 - 2*sin(i*x/2)^2
        ("sincos", Func::Coth | Func::Sech | Func::Csch)
        | (
            "sin",
            Func::Exp | Func::Sinh | Func::Cosh | Func::Tanh | Func::Coth | Func::Sech | Func::Csch,
        ) => {
            let ix = mul(&ii(), x)?;
            let s = apply_fn(&Func::Sin, std::slice::from_ref(&ix), lim)?;
            let c = if target == "sin" {
                sub(&one, &mul(&num(2), &pw(&sin_half(&ix, lim)?, 2)?)?)?
            } else {
                apply_fn(&Func::Cos, &[ix], lim)?
            };
            let sh = mul(&ii().neg_expr(lim)?, &s)?;
            match f {
                Func::Exp => sub(&c, &mul(&ii(), &s)?)?,
                Func::Sinh => sh,
                Func::Cosh => c,
                Func::Tanh => div(&sh, &c, lim)?,
                Func::Coth => div(&c, &sh, lim)?,
                Func::Sech => pw(&c, -1)?,
                _ => pw(&sh, -1)?,
            }
        }
        // ---- circular through hyperbolic: sin(x) = -i*sinh(i*x), cos(x) = cosh(i*x)
        ("sinhcosh", Func::Sin | Func::Cos | Func::Tan | Func::Cot | Func::Sec | Func::Csc) => {
            let ix = mul(&ii(), x)?;
            let sh = apply_fn(&Func::Sinh, std::slice::from_ref(&ix), lim)?;
            let s = mul(&ii().neg_expr(lim)?, &sh)?;
            let c = apply_fn(&Func::Cosh, &[ix], lim)?;
            match f {
                Func::Sin => s,
                Func::Cos => c,
                Func::Tan => div(&s, &c, lim)?,
                Func::Cot => div(&c, &s, lim)?,
                Func::Sec => pw(&c, -1)?,
                _ => pw(&s, -1)?,
            }
        }
        // ---- gamma: factorial(n) -> gamma(n + 1)
        ("gamma", Func::Factorial) => apply_fn(&Func::Gamma, &[add(x, &one)?], lim)?,
        // ---- erf / erfc / erfi / dawson rewrites
        ("erf", Func::Erfc) => sub(&one, &apply_fn(&Func::Erf, std::slice::from_ref(x), lim)?)?,
        ("erf", Func::Erfi) => {
            let ix = mul(&ii(), x)?;
            mul(&ii().neg_expr(lim)?, &apply_fn(&Func::Erf, &[ix], lim)?)?
        }
        ("erf", Func::Dawson) => {
            let ix = mul(&ii(), x)?;
            let x2 = pw(x, 2)?;
            let ex = ex(&x2.neg_expr(lim)?)?;
            let spi2 = div(&sq(&Expr::pi())?, &num(2), lim)?;
            try_mul_all(
                &[
                    ii().neg_expr(lim)?,
                    spi2,
                    ex,
                    apply_fn(&Func::Erf, &[ix], lim)?,
                ],
                lim,
            )?
        }
        ("erfc", Func::Erf) => sub(&one, &apply_fn(&Func::Erfc, std::slice::from_ref(x), lim)?)?,
        ("erfc", Func::Erfi) => {
            let ix = mul(&ii(), x)?;
            let ec = apply_fn(&Func::Erfc, &[ix], lim)?;
            mul(&ii().neg_expr(lim)?, &sub(&one, &ec)?)?
        }
        ("erfc", Func::Dawson) => {
            let ix = mul(&ii(), x)?;
            let x2 = pw(x, 2)?;
            let ex = ex(&x2.neg_expr(lim)?)?;
            let spi2 = div(&sq(&Expr::pi())?, &num(2), lim)?;
            let ec = apply_fn(&Func::Erfc, &[ix], lim)?;
            try_mul_all(&[ii().neg_expr(lim)?, spi2, ex, sub(&one, &ec)?], lim)?
        }
        ("erfi", Func::Dawson) => {
            let x2 = pw(x, 2)?;
            let ex = ex(&x2.neg_expr(lim)?)?;
            let spi2 = div(&sq(&Expr::pi())?, &num(2), lim)?;
            try_mul_all(
                &[
                    spi2,
                    ex,
                    apply_fn(&Func::Erfi, std::slice::from_ref(x), lim)?,
                ],
                lim,
            )?
        }
        ("erfi", Func::Erf) => {
            let ix = mul(&ii(), x)?;
            mul(&ii().neg_expr(lim)?, &apply_fn(&Func::Erfi, &[ix], lim)?)?
        }
        ("erfi", Func::Erfc) => {
            let ix = mul(&ii(), x)?;
            add(&one, &mul(&ii(), &apply_fn(&Func::Erfi, &[ix], lim)?)?)?
        }
        _ => {
            let _ = lg;
            return Ok(None);
        }
    };
    Ok(Some(r))
}

fn sin_half(x: &Expr, lim: &Limits) -> R<Expr> {
    apply_fn(&Func::Sin, &[try_mul(&half(), x, lim)?], lim)
}

fn is_inverse(f: &Func) -> bool {
    matches!(
        f,
        Func::Asin
            | Func::Acos
            | Func::Atan
            | Func::Acot
            | Func::Asec
            | Func::Acsc
            | Func::Asinh
            | Func::Acosh
            | Func::Atanh
            | Func::Acoth
            | Func::Asech
            | Func::Acsch
    )
}

/// Inverse trig / hyperbolic functions through log (principal branches).
fn inverse_log(f: &Func, x: &Expr, lim: &Limits) -> R<Option<Expr>> {
    let mul = |a: &Expr, b: &Expr| try_mul(a, b, lim);
    let add = |a: &Expr, b: &Expr| try_add(a, b, lim);
    let sub = |a: &Expr, b: &Expr| try_sub(a, b, lim);
    let lg = |a: &Expr| elem::log(a, lim);
    let sq = |a: &Expr| try_pow(a, &half(), lim);
    let one = num(1);
    let x2 = try_pow(x, &num(2), lim)?;
    let inv = try_pow(x, &num(-1), lim)?;
    let r = match f {
        // asin(x) = -i*log(i*x + sqrt(1 - x^2))
        Func::Asin => mul(
            &ii().neg_expr(lim)?,
            &lg(&add(&mul(&ii(), x)?, &sq(&sub(&one, &x2)?)?)?)?,
        )?,
        // acos(x) = -i*log(x + i*sqrt(1 - x^2))
        Func::Acos => mul(
            &ii().neg_expr(lim)?,
            &lg(&add(x, &mul(&ii(), &sq(&sub(&one, &x2)?)?)?)?)?,
        )?,
        // atan(x) = (i/2)*(log(1 - i*x) - log(1 + i*x))
        Func::Atan => {
            let ix = mul(&ii(), x)?;
            mul(
                &mul(&ii(), &half())?,
                &sub(&lg(&sub(&one, &ix)?)?, &lg(&add(&one, &ix)?)?)?,
            )?
        }
        Func::Acot => return inverse_log(&Func::Atan, &inv, lim),
        Func::Asec => return inverse_log(&Func::Acos, &inv, lim),
        Func::Acsc => return inverse_log(&Func::Asin, &inv, lim),
        // asinh(x) = log(x + sqrt(x^2 + 1))
        Func::Asinh => lg(&add(x, &sq(&add(&x2, &one)?)?)?)?,
        // acosh(x) = log(x + sqrt(x - 1)*sqrt(x + 1))
        Func::Acosh => lg(&add(x, &mul(&sq(&sub(x, &one)?)?, &sq(&add(x, &one)?)?)?)?)?,
        // atanh(x) = (log(1 + x) - log(1 - x))/2
        Func::Atanh => sub(
            &mul(&half(), &lg(&add(&one, x)?)?)?,
            &mul(&half(), &lg(&sub(&one, x)?)?)?,
        )?,
        Func::Acoth => return inverse_log(&Func::Atanh, &inv, lim),
        Func::Asech => return inverse_log(&Func::Acosh, &inv, lim),
        Func::Acsch => return inverse_log(&Func::Asinh, &inv, lim),
        _ => return Ok(None),
    };
    Ok(Some(r))
}

trait NegExpr {
    fn neg_expr(&self, lim: &Limits) -> R<Expr>;
}

impl NegExpr for Expr {
    fn neg_expr(&self, lim: &Limits) -> R<Expr> {
        try_mul(&num(-1), self, lim)
    }
}

const REWRITE_TARGETS: [&str; 20] = [
    "exp",
    "log",
    "sincos",
    "sin",
    "cos",
    "tan",
    "sqrt",
    "sinhcosh",
    "cot",
    "asin",
    "acos",
    "atan",
    "acot",
    "tanh",
    "heaviside",
    "piecewise",
    "gamma",
    "erf",
    "erfc",
    "erfi",
];

/// rewrite for one element.
pub fn rewrite_expr(e: &Expr, target: &str, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    map_up(e, ctx, &mut |x| {
        if let Node::Fn(Func::Piecewise, args) = x.node() {
            return crate::piecewise::eval_piecewise(args, ctx);
        }
        if target == "heaviside"
            && let Some(r) = crate::piecewise::rewrite_to_heaviside(x, ctx)?
        {
            return Ok(r);
        }
        if target == "piecewise"
            && let Some(r) = crate::piecewise::rewrite_to_piecewise(x, ctx)?
        {
            return Ok(r);
        }
        if target == "gamma"
            && let Node::Fn(f, args) = x.node()
            && args.len() == 2
        {
            let gam = |v: Expr| apply_fn(&Func::Gamma, &[v], lim);
            match f {
                Func::Beta => {
                    let gx = gam(args[0].clone())?;
                    let gy = gam(args[1].clone())?;
                    let gxy = gam(try_add(&args[0], &args[1], lim)?)?;
                    return crate::expr::try_div(&try_mul(&gx, &gy, lim)?, &gxy, lim);
                }
                Func::Pochhammer => {
                    let gxn = gam(try_add(&args[0], &args[1], lim)?)?;
                    let gx = gam(args[0].clone())?;
                    return crate::expr::try_div(&gxn, &gx, lim);
                }
                Func::Nchoosek => {
                    let one = num(1);
                    let gn = gam(try_add(&args[0], &one, lim)?)?;
                    let gk = gam(try_add(&args[1], &one, lim)?)?;
                    let gnk = gam(try_add(&try_sub(&args[0], &args[1], lim)?, &one, lim)?)?;
                    return crate::expr::try_div(&gn, &try_mul(&gk, &gnk, lim)?, lim);
                }
                _ => {}
            }
        }
        if let Some((f, a)) = fn1(x)
            && let Some(r) = rewrite_node(f, a, target, lim)?
        {
            return Ok(r);
        }
        Ok(x.clone())
    })
}

/// `rewrite(S, target)`.
pub fn rewrite_fn(args: &[Arg], ctx: &Context) -> R<Vec<Out>> {
    if args.len() < 2 {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > 2 {
        return Err(invalid("Too many input arguments."));
    }
    let t = text(&args[1]).ok_or_else(|| invalid("Target must be text."))?;
    let tl = t.to_ascii_lowercase();
    let target = REWRITE_TARGETS
        .iter()
        .find(|n| **n == tl)
        .copied()
        .ok_or_else(|| {
            if ["nchoosek", "factorial"].contains(&tl.as_str()) {
                invalid(&format!("rewrite with target '{t}' is not supported yet."))
            } else {
                invalid(&format!("Invalid target '{t}'."))
            }
        })?;
    let a = to_sym(&args[0], ctx)?;
    Ok(vec![Arg::Sym(a.map(|e| rewrite_expr(e, target, ctx))?)])
}
