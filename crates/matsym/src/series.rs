//! t1 `taylor` and `series` (MathWorks taylor / series doc pages for behaviour and printed shapes;
//! values checked with SymPy's series in tests/cases/series.tsv).
//!
//! taylor: coefficients f^(k)(a)/k! from diff.rs `derivative`, evaluated by substitution or, at a
//! removable singularity, by the Gruntz limit (limit.rs). Order n keeps (x - a)^k for k < n
//! (multivariate: total degree < n, through x_i = a_i + t*u_i and a univariate expansion in t).
//! series: Puiseux expansion at a finite point or at +-Inf. Rational powers x^(p/q) are rewritten
//! in s = x^(1/q); a pole of order m is removed by s^m (found with one-sided limits); the Order is
//! relative to the leading term (exponents below lead + n), like the doc page `1/x + x/6 + ...`.

use std::sync::Arc;

use dashu_int::IBig;
use dashu_ratio::RBig;

use crate::array::SymArray;
use crate::diff::derivative;
use crate::eval::Context;
use crate::expr::{Expr, Node, try_add, try_add_all, try_div, try_mul, try_pow, try_sub};
use crate::funcs::{Arg, Out, to_sym};
use crate::integrate::{free_of, replace};
use crate::limit::{finite_value, limit_expr, limit_one_sided, subs_finite};
use crate::num::Number;
use crate::poly::{ExpandOpts, expand_expr};
use crate::simplify::{SimplifyOpts, simplify_expr};
use crate::{SymError, subs};

type R = Result<Expr, SymError>;

/// Max expansion order (number of terms) accepted from the user.
const MAX_ORDER: usize = 40;
/// Max pole order searched by `series`.
const MAX_POLE: usize = 12;
/// Max node count of one derivative before the expansion gives up.
const MAX_DERIV_NODES: usize = 200_000;
/// Largest leading exponent searched when the first Order coefficients all vanish.
const VAL_CAP: usize = 200;
/// Largest valuation searched (flat functions such as exp(-1/x^2) are zero through it).
const VAL_MAX: usize = 1 << 16;
const S: &str = "_ser_s";
const S2: &str = "_ser_r";
const TV: &str = "_ser_t";

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn int(v: i64) -> Expr {
    Expr::int(v)
}

fn tidy(c: &Expr, ctx: &Context) -> R {
    if c.as_number().is_some() || c.size() > 300 {
        return Ok(c.clone());
    }
    let s = simplify_expr(c, &SimplifyOpts::default(), ctx)?;
    Ok(if s.size() <= c.size() { s } else { c.clone() })
}

/// Value of `e` at x = a: substitution when finite, else the two-sided (dir 0) or one-sided limit.
/// dir 2: from the right, and sign/heaviside/floor take their one-sided value (an explicit
/// 'Direction': series(1 + abs(x), x, 0, 'Order', 2, 'Direction', 'right') = x + 1, SymPy).
fn value_at(e: &Expr, x: &str, a: &Expr, dir: i8, ctx: &Context) -> Result<Option<Expr>, SymError> {
    if free_of(e, x) {
        return Ok(Some(e.clone()));
    }
    if dir == 2
        && crate::limit::has_jump(e)
        && let Some(v) = limit_one_sided(e, x, a, 1, ctx)?.filter(finite_value)
    {
        return Ok(Some(v));
    }
    let dir = dir.min(1);
    if let Some(v) = subs_finite(e, x, a, ctx, 0)? {
        return Ok(Some(v));
    }
    let v = if dir == 0 {
        limit_expr(e, x, a, 0, ctx)?
    } else {
        limit_one_sided(e, x, a, dir, ctx)?
    };
    Ok(v.filter(finite_value))
}

enum Val {
    /// zero through exponent VAL_MAX (identically zero for every practical purpose)
    Zero,
    At(usize),
}

/// Leading exponent v >= lo of e in (x - a) from the right: lim e/(x - a)^j is 0 for j < v,
/// finite nonzero at j = v and infinite beyond (binary search up to VAL_CAP).
fn valuation(e: &Expr, x: &str, a: &Expr, lo: usize, ctx: &Context) -> Result<Val, SymError> {
    let lim = &ctx.limits;
    let base = try_sub(&Expr::sym(x), a, lim)?;
    // -1 below, 0 at, 1 above the valuation
    let side = |j: usize| -> Result<i8, SymError> {
        ctx.check_cancel()?;
        let g = try_div(e, &try_pow(&base, &int(j as i64), lim)?, lim)?;
        Ok(match limit_one_sided(&g, x, a, 1, ctx)? {
            Some(v) if v.is_zero() => -1,
            Some(v) if finite_value(&v) => 0,
            _ => 1,
        })
    };
    let fail = || invalid("Unable to compute a series expansion.");
    // widen the bracket past VAL_CAP (x^201 has valuation 201: stopping at the cap returned 0)
    let mut cap = VAL_CAP.max(lo);
    let mut below = lo.saturating_sub(1);
    loop {
        match side(cap)? {
            -1 if cap >= VAL_MAX => return Ok(Val::Zero),
            -1 => {
                below = cap;
                cap = (cap * 4).min(VAL_MAX);
            }
            0 => return Ok(Val::At(cap)),
            _ => break,
        }
    }
    let (mut l, mut h) = (below, cap);
    while h - l > 1 {
        let mid = l + (h - l) / 2;
        match side(mid)? {
            -1 => l = mid,
            0 => return Ok(Val::At(mid)),
            _ => h = mid,
        }
    }
    if lo == 0 && side(0)? == 0 {
        return Ok(Val::At(0));
    }
    Err(fail())
}

/// Taylor coefficients c_0..c_{n-1} of e in x at a (`None` when one is not finite).
fn coefficients(
    e: &Expr,
    x: &str,
    a: &Expr,
    n: usize,
    dir: i8,
    ctx: &Context,
) -> Result<Option<Vec<Expr>>, SymError> {
    let lim = &ctx.limits;
    let mut d = e.clone();
    let mut fact = IBig::ONE;
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        ctx.check_cancel()?;
        if k > 0 {
            fact *= IBig::from(k);
            d = derivative(&d, x, ctx)?;
            if d.size() > 300 {
                let s = expand_expr(
                    &d,
                    ExpandOpts {
                        arithmetic_only: true,
                        ignore_analytic: false,
                    },
                    ctx,
                )?;
                if s.size() < d.size() {
                    d = s;
                }
            }
            if d.size() > MAX_DERIV_NODES {
                return Err(SymError::TooManyNodes {
                    limit: MAX_DERIV_NODES,
                });
            }
        }
        let Some(v) = value_at(&d, x, a, dir, ctx)? else {
            return Ok(None);
        };
        let c = try_div(&v, &Expr::num(Number::from_ibig(fact.clone())), lim)?;
        out.push(tidy(&c, ctx)?);
    }
    Ok(Some(out))
}

/// Univariate Taylor polynomial of f in x at a with terms (x - a)^k, k < n.
pub fn taylor_expr(f: &Expr, x: &str, a: &Expr, n: usize, ctx: &Context) -> R {
    if a.inf_sign().is_some() || a.is_nan() {
        return Err(invalid(
            "Unable to compute a Taylor expansion at infinity. Use 'series' instead.",
        ));
    }
    if free_of(f, x) {
        return Ok(if n == 0 { int(0) } else { f.clone() });
    }
    let cs = coefficients(f, x, a, n, 0, ctx)?
        .ok_or_else(|| invalid("Unable to compute a Taylor expansion."))?;
    taylor_sum(&cs, x, a, ctx)
}

fn taylor_sum(cs: &[Expr], x: &str, a: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let n = cs.len();
    let base = try_sub(&Expr::sym(x), a, lim)?;
    let mut terms = Vec::with_capacity(n);
    for (k, c) in cs.iter().enumerate() {
        if c.is_zero() {
            continue;
        }
        terms.push(try_mul(c, &try_pow(&base, &int(k as i64), lim)?, lim)?);
    }
    try_add_all(&terms, lim)
}

/// Taylor polynomial with 'OrderMode' 'relative': terms (x - a)^k for k < k0 + n, where k0 is the
/// order of the first nonzero term.
pub fn taylor_relative(f: &Expr, x: &str, a: &Expr, n: usize, ctx: &Context) -> R {
    if a.inf_sign().is_some() || a.is_nan() {
        return Err(invalid(
            "Unable to compute a Taylor expansion at infinity. Use 'series' instead.",
        ));
    }
    if free_of(f, x) || n == 0 {
        return Ok(if n == 0 { int(0) } else { f.clone() });
    }
    let mut count = n;
    loop {
        let cs = coefficients(f, x, a, count, 0, ctx)?
            .ok_or_else(|| invalid("Unable to compute a Taylor expansion."))?;
        match cs.iter().position(|c| !c.is_zero()) {
            Some(j0) if count >= j0 + n => return taylor_sum(&cs[..j0 + n], x, a, ctx),
            Some(j0) => count = j0 + n,
            None if count >= n + MAX_ORDER => match valuation(f, x, a, count, ctx)? {
                Val::Zero => return Ok(int(0)),
                Val::At(v) if v >= count => count = v + n,
                Val::At(_) => return Err(invalid("Unable to compute a Taylor expansion.")),
            },
            None => count += n,
        }
    }
}

/// Multivariate Taylor polynomial (total degree < n) in the variables `xs` at the points `pts`.
pub fn taylor_multi(f: &Expr, xs: &[Arc<str>], pts: &[Expr], n: usize, ctx: &Context) -> R {
    if xs.len() == 1 {
        return taylor_expr(f, &xs[0], &pts[0], n, ctx);
    }
    let lim = &ctx.limits;
    let t = Expr::sym(TV);
    let us: Vec<Expr> = (0..xs.len())
        .map(|i| Expr::sym(&format!("_ser_u{i}")))
        .collect();
    let mut g = f.clone();
    for (i, x) in xs.iter().enumerate() {
        if pts[i].inf_sign().is_some() {
            return Err(invalid(
                "Unable to compute a Taylor expansion at infinity. Use 'series' instead.",
            ));
        }
        let new = try_add(&pts[i], &try_mul(&t, &us[i], lim)?, lim)?;
        g = replace(&g, &Expr::sym(x), &new, ctx)?;
    }
    let cs = coefficients(&g, TV, &int(0), n, 0, ctx)?
        .ok_or_else(|| invalid("Unable to compute a Taylor expansion."))?;
    let mut pairs = Vec::with_capacity(xs.len());
    for (i, x) in xs.iter().enumerate() {
        pairs.push((us[i].clone(), try_sub(&Expr::sym(x), &pts[i], lim)?));
    }
    let names: Vec<String> = (0..xs.len()).map(|i| format!("_ser_u{i}")).collect();
    let mut terms = Vec::new();
    for c in cs {
        if c.is_zero() {
            continue;
        }
        let e = expand_expr(&c, ExpandOpts::default(), ctx)?;
        // x/y gives the t-free u0/u1: not a Taylor polynomial
        if !poly_in(&e, &names) {
            return Err(invalid("Unable to compute a Taylor expansion."));
        }
        terms.push(subs::subs_map(&e, &pairs)?);
    }
    try_add_all(&terms, lim)
}

/// e is a polynomial in the variables `vs` (coefficients free of them).
fn poly_in(e: &Expr, vs: &[String]) -> bool {
    if vs.iter().all(|v| free_of(e, v)) {
        return true;
    }
    match e.node() {
        Node::Sym(_) => true,
        Node::Add(v) | Node::Mul(v) => v.iter().all(|c| poly_in(c, vs)),
        Node::Pow(b, p) => {
            p.as_number()
                .is_some_and(|n| n.is_integer() && n.re >= RBig::ZERO)
                && poly_in(b, vs)
        }
        _ => false,
    }
}

fn lcm_u64(a: u64, b: u64) -> u64 {
    let (mut p, mut q) = (a, b);
    while q != 0 {
        (p, q) = (q, p % q);
    }
    a / p * b
}

/// Denominator lcm of rational exponents on powers of the bare variable, plus those powers.
fn puiseux_powers(e: &Expr, x: &str) -> Result<(u64, Vec<(Expr, RBig)>), SymError> {
    let mut q = 1u64;
    let mut found: Vec<(Expr, RBig)> = Vec::new();
    let mut stack = vec![e.clone()];
    while let Some(t) = stack.pop() {
        if let Node::Pow(b, p) = t.node()
            && let Some(inner) = match b.node() {
                Node::Sym(n) if &**n == x => Some(RBig::ONE),
                Node::Pow(bb, kk) if matches!(bb.node(), Node::Sym(n) if &**n == x) => kk
                    .as_number()
                    .filter(|k| k.is_integer() && k.is_real())
                    .map(|k| k.re.clone()),
                _ => None,
            }
            && let Some(num) = p.as_number()
            && num.is_real()
            && !num.is_integer()
        {
            let r = num.re.clone() * inner;
            let d = u64::try_from(r.denominator())
                .ok()
                .filter(|d| *d <= 12)
                .ok_or_else(|| invalid("Unable to compute a series expansion."))?;
            q = lcm_u64(q, d);
            if !found.iter().any(|(f, _)| *f == t) {
                found.push((t.clone(), r));
            }
            continue;
        }
        stack.extend(t.node().children().cloned());
    }
    Ok((q, found))
}

/// Puiseux series of f in x at a (finite or +-Inf); `dir` 1 right, -1 left, 0 two-sided.
pub fn series_expr(f: &Expr, x: &str, a: &Expr, n: usize, dir: i8, ctx: &Context) -> R {
    if free_of(f, x) || n == 0 {
        return Ok(if n == 0 { int(0) } else { f.clone() });
    }
    if a.is_nan() {
        return Ok(Expr::nan());
    }
    let lim = &ctx.limits;
    let xs = Expr::sym(x);
    let s = Expr::sym(S);
    // h(s) with x = a + s (right / two-sided), a - s (left), 1/s (+Inf), -1/s (-Inf)
    let (mut h, back): (Expr, Expr) = match a.inf_sign() {
        Some(sg) => {
            let sub = try_div(&int(sg as i64), &s, lim)?;
            let back = try_div(&int(sg as i64), &xs, lim)?;
            (replace(f, &xs, &sub, ctx)?, back)
        }
        None => {
            let (sub, back) = if dir < 0 {
                (try_sub(a, &s, lim)?, try_sub(a, &xs, lim)?)
            } else {
                (try_add(a, &s, lim)?, try_sub(&xs, a, lim)?)
            };
            (replace(f, &xs, &sub, ctx)?, back)
        }
    };
    // fractional powers of s in h(s) (x^(1/2) at 0, (x - 1)^(1/2) at 1, (1/s)^(1/2) at Inf):
    // rewrite in r = s^(1/q), then rename r back to s
    let mut q = 1u64;
    let (qq, pw) = puiseux_powers(&h, S)?;
    if qq > 1 {
        q = qq;
        let r = Expr::sym(S2);
        let mut g = h.clone();
        for (p, e) in &pw {
            let e = e * RBig::from(q);
            g = replace(&g, p, &try_pow(&r, &Expr::num(Number::real(e)), lim)?, ctx)?;
        }
        g = replace(&g, &s, &try_pow(&r, &int(q as i64), lim)?, ctx)?;
        h = replace(&g, &r, &s, ctx)?;
    }
    // pole order m: s^m*h(s) has a finite limit at 0+
    let mut m = 0usize;
    loop {
        let g = try_mul(&try_pow(&s, &int(m as i64), lim)?, &h, lim)?;
        let v = limit_one_sided(&g, S, &int(0), 1, ctx)?
            .ok_or_else(|| invalid("Unable to compute a series expansion."))?;
        if finite_value(&v) {
            break;
        }
        if v.is_nan() || m >= MAX_POLE {
            return Err(invalid("Unable to compute a series expansion."));
        }
        m += 1;
    }
    let g = tidy(&try_mul(&try_pow(&s, &int(m as i64), lim)?, &h, lim)?, ctx)?;
    // exponents (in s) j - m; keep j < j0 + n*q where j0 is the first nonzero coefficient
    let width = n.saturating_mul(q as usize).min(MAX_ORDER * 12);
    let mut count = width.max(1);
    let cs = loop {
        let cs = coefficients(&g, S, &int(0), count, if dir == 0 { 1 } else { 2 }, ctx)?
            .ok_or_else(|| invalid("Unable to compute a series expansion."))?;
        match cs.iter().position(|c| !c.is_zero()) {
            Some(j0) if count >= j0 + width => break cs[..j0 + width].to_vec(),
            Some(j0) => count = j0 + width,
            None if count >= width + 2 * MAX_POLE => match valuation(&g, S, &int(0), count, ctx)? {
                Val::Zero => return Ok(int(0)),
                Val::At(v) if v >= count => count = v + width,
                Val::At(_) => return Err(invalid("Unable to compute a series expansion.")),
            },
            None => count += width,
        }
    };
    let mut terms = Vec::new();
    for (j, c) in cs.iter().enumerate() {
        if c.is_zero() {
            continue;
        }
        let ex = RBig::from(IBig::from(j) - IBig::from(m)) / RBig::from(q);
        let p = if a.inf_sign() == Some(1) {
            try_pow(&xs, &Expr::num(Number::real(-ex)), lim)?
        } else {
            try_pow(&back, &Expr::num(Number::real(ex)), lim)?
        };
        terms.push(try_mul(c, &p, lim)?);
    }
    if n == 0 {
        return Ok(int(0));
    }
    try_add_all(&terms, lim)
}

// ---------------------------------------------------------------- builtins

fn default_var(s: &SymArray) -> Arc<str> {
    match subs::symvar_n(s, 1).first().map(|e| e.node()) {
        Some(Node::Sym(n)) => n.clone(),
        _ => Arc::from("x"),
    }
}

fn vars_of(a: &SymArray) -> Result<Vec<Arc<str>>, SymError> {
    a.data
        .iter()
        .map(|e| match e.node() {
            Node::Sym(n) => Ok(n.clone()),
            _ => Err(invalid("Expansion variable must be a symbolic variable.")),
        })
        .collect()
}

fn order_of(a: &Arg, ctx: &Context) -> Result<usize, SymError> {
    let s = to_sym(a, ctx)?;
    let n = s
        .data
        .first()
        .filter(|_| s.is_scalar())
        .and_then(|e| e.as_number())
        .filter(|n| n.is_integer())
        .and_then(|n| n.to_ibig())
        .and_then(|v| usize::try_from(&v).ok())
        .ok_or_else(|| invalid("Order must be a nonnegative integer."))?;
    if n > MAX_ORDER {
        return Err(invalid(&format!(
            "Order must not exceed {MAX_ORDER} (expansion size bound)."
        )));
    }
    Ok(n)
}

struct Opts {
    f: SymArray,
    vars: Vec<Arc<str>>,
    pts: Vec<Expr>,
    order: usize,
    dir: i8,
    relative: bool,
}

fn parse_opts(args: &[Arg], ctx: &Context, series: bool) -> Result<Opts, SymError> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    let k = args
        .iter()
        .position(|a| matches!(a, Arg::Text(_)))
        .unwrap_or(args.len());
    if k == 0 {
        return Err(invalid("First argument must be a symbolic expression."));
    }
    let pos = &args[..k];
    if pos.len() > 3 {
        return Err(invalid("Too many input arguments."));
    }
    let f = to_sym(&pos[0], ctx)?;
    let f = match crate::symfun::SymFun::of(&f) {
        Some(sf) => sf.body,
        None => f,
    };
    let mut vars = match pos.get(1) {
        Some(v) => vars_of(&to_sym(v, ctx)?)?,
        None => vec![default_var(&f)],
    };
    if vars.is_empty() {
        vars.push(default_var(&f));
    }
    let mut pts: Option<SymArray> = match pos.get(2) {
        Some(p) => Some(to_sym(p, ctx)?),
        None => None,
    };
    let mut order = 6usize;
    let mut dir = 0i8;
    let mut relative = false;
    let rest = &args[k..];
    if !rest.len().is_multiple_of(2) {
        return Err(invalid("Name-value arguments must come in pairs."));
    }
    for pair in rest.chunks(2) {
        let Arg::Text(name) = &pair[0] else {
            return Err(invalid("Name-value arguments must come in pairs."));
        };
        match name.to_ascii_lowercase().as_str() {
            "order" => order = order_of(&pair[1], ctx)?,
            "expansionpoint" => pts = Some(to_sym(&pair[1], ctx)?),
            "ordermode" if !series => match &pair[1] {
                Arg::Text(t) if t.eq_ignore_ascii_case("absolute") => relative = false,
                Arg::Text(t) if t.eq_ignore_ascii_case("relative") => relative = true,
                _ => return Err(invalid("OrderMode must be 'absolute' or 'relative'.")),
            },
            "direction" if series => {
                let Arg::Text(t) = &pair[1] else {
                    return Err(invalid(
                        "Direction must be 'left', 'right', 'realAxis' or 'complexPlane'.",
                    ));
                };
                dir = match t.to_ascii_lowercase().as_str() {
                    "left" => -1,
                    "right" => 1,
                    "realaxis" | "complexplane" => 0,
                    _ => {
                        return Err(invalid(
                            "Direction must be 'left', 'right', 'realAxis' or 'complexPlane'.",
                        ));
                    }
                };
            }
            _ => return Err(invalid(&format!("Invalid argument '{name}'."))),
        }
    }
    let pts: Vec<Expr> = match pts {
        None => vec![int(0); vars.len()],
        Some(p) if p.is_scalar() => vec![p.data[0].clone(); vars.len()],
        Some(p) if p.data.len() == vars.len() => p.data.to_vec(),
        Some(_) => {
            return Err(invalid(
                "Expansion point must be a scalar or have one entry per variable.",
            ));
        }
    };
    Ok(Opts {
        f,
        vars,
        pts,
        order,
        dir,
        relative,
    })
}

/// `taylor(f)`, `taylor(f, var)`, `taylor(f, var, a)`, name-value 'Order', 'ExpansionPoint',
/// 'OrderMode' ('absolute' | 'relative'); `var` may be a vector (multivariate, total degree <
/// Order; absolute only).
pub fn taylor_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    let o = parse_opts(args, ctx, false)?;
    if o.relative && o.vars.len() != 1 {
        return Err(invalid(
            "'OrderMode' 'relative' with several variables is not supported yet.",
        ));
    }
    let c: &Context = ctx;
    let out = o.f.map(|e| {
        c.check_cancel()?;
        if o.relative {
            taylor_relative(e, &o.vars[0], &o.pts[0], o.order, c)
        } else {
            taylor_multi(e, &o.vars, &o.pts, o.order, c)
        }
    })?;
    Ok(vec![Arg::Sym(out)])
}

/// `series(f)`, `series(f, var)`, `series(f, var, a)`, name-value 'Order', 'ExpansionPoint',
/// 'Direction'.
pub fn series_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    let o = parse_opts(args, ctx, true)?;
    if o.vars.len() != 1 {
        return Err(invalid(
            "series expands in one variable; use taylor for several.",
        ));
    }
    let c: &Context = ctx;
    let out = o.f.map(|e| {
        c.check_cancel()?;
        series_expr(e, &o.vars[0], &o.pts[0], o.order, o.dir, c)
    })?;
    Ok(vec![Arg::Sym(out)])
}
