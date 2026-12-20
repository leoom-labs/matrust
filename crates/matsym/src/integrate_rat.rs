//! i2 rational functions and height-1 exp/log towers for `int`: the fallback that
//! `Integrator::antiderivative` (integrate.rs) tries before returning "unevaluated".
//!
//! Rational functions with rational coefficients: polynomial part, Hermite reduction for the
//! rational part (Bronstein, Symbolic Integration I, alg. 2.2.1; the same reduction as SymPy's
//! ratint), then the logarithmic part over the irreducible factors of the squarefree denominator
//! (factor.rs): linear factors give logs, quadratics give log + atan (complex roots) or a log pair
//! (real irrational roots), higher-degree factors give c*log(f) when the Rothstein-Trager
//! resultant has the single rational root c (numerator = c*f' mod f); other roots need root(...)
//! and stay unevaluated. Exp/log towers of height 1: rational functions of exp(g*x) (substitute
//! t = exp(g*x)) and R(log(x))/x (substitute t = log(x)).
//!
//! Degrees are capped by `MAX_DEG`, coefficient sizes by `Limits::max_bits`, every loop checks the
//! cancel flag, and tree walks are depth-capped.

use std::collections::BTreeMap;

use dashu_int::ops::{BitTest, UnsignedAbs};
use dashu_ratio::RBig;

use crate::eval::Context;
use crate::expr::{Expr, Func, Node, try_add_all, try_div, try_mul, try_mul_all, try_pow};
use crate::num::Number;
use crate::poly::{Gens, numden_expr, to_poly};
use crate::{SymError, elem};

type R = Result<Expr, SymError>;
type O = Result<Option<Expr>, SymError>;

/// Max degree of numerator or denominator handled here.
pub const MAX_DEG: usize = 80;

/// Dense univariate polynomial over Q, low degree first, no trailing zeros (zero = empty).
pub type Dense = Vec<RBig>;

fn rzero() -> RBig {
    RBig::ZERO
}

fn rint(v: i64) -> RBig {
    RBig::from(v)
}

pub fn dtrim(mut a: Dense) -> Dense {
    while a.last().is_some_and(|c| *c == RBig::ZERO) {
        a.pop();
    }
    a
}

/// Degree (0 for the zero polynomial too; callers check `is_empty`).
pub fn ddeg(a: &[RBig]) -> usize {
    a.len().saturating_sub(1)
}

pub fn dadd(a: &[RBig], b: &[RBig]) -> Dense {
    let n = a.len().max(b.len());
    let mut r = Vec::with_capacity(n);
    for k in 0..n {
        let x = a.get(k).cloned().unwrap_or_else(rzero);
        let y = b.get(k).cloned().unwrap_or_else(rzero);
        r.push(x + y);
    }
    dtrim(r)
}

pub fn dsub(a: &[RBig], b: &[RBig]) -> Dense {
    dadd(a, &dscale(b, &rint(-1)))
}

pub fn dscale(a: &[RBig], c: &RBig) -> Dense {
    dtrim(a.iter().map(|x| x * c).collect())
}

pub fn dmul(a: &[RBig], b: &[RBig]) -> Dense {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut r = vec![rzero(); a.len() + b.len() - 1];
    for (i, x) in a.iter().enumerate() {
        if *x == RBig::ZERO {
            continue;
        }
        for (j, y) in b.iter().enumerate() {
            r[i + j] = &r[i + j] + x * y;
        }
    }
    dtrim(r)
}

pub fn dderiv(a: &[RBig]) -> Dense {
    dtrim(
        a.iter()
            .enumerate()
            .skip(1)
            .map(|(k, c)| c * rint(k as i64))
            .collect(),
    )
}

/// Division with remainder: `a = q*b + r`, deg r < deg b. `None` when b = 0.
pub fn ddivrem(a: &[RBig], b: &[RBig], ctx: &Context) -> Result<Option<(Dense, Dense)>, SymError> {
    let b = dtrim(b.to_vec());
    let Some(lb) = b.last().cloned() else {
        return Ok(None);
    };
    let mut r = dtrim(a.to_vec());
    if r.len() < b.len() {
        return Ok(Some((Vec::new(), r)));
    }
    let mut q = vec![rzero(); r.len() - b.len() + 1];
    while r.len() >= b.len() && !r.is_empty() {
        ctx.check_cancel()?;
        let k = r.len() - b.len();
        let c = r[r.len() - 1].clone() / &lb;
        for (j, bj) in b.iter().enumerate() {
            r[k + j] = &r[k + j] - &c * bj;
        }
        q[k] = c;
        r.pop();
        r = dtrim(r);
    }
    check_bits(&q, ctx)?;
    check_bits(&r, ctx)?;
    Ok(Some((dtrim(q), r)))
}

fn check_bits(a: &[RBig], ctx: &Context) -> Result<(), SymError> {
    let lim = ctx.limits.max_bits;
    for c in a {
        let bits = c.numerator().unsigned_abs().bit_len() + c.denominator().bit_len();
        if bits > lim {
            return Err(SymError::NumberTooLarge { limit_bits: lim });
        }
    }
    Ok(())
}

pub fn dmonic(a: &[RBig]) -> Dense {
    match a.last() {
        Some(l) if *l != RBig::ZERO => {
            let inv = RBig::ONE / l;
            dscale(a, &inv)
        }
        _ => Vec::new(),
    }
}

/// Monic gcd (Euclid over Q).
pub fn dgcd(a: &[RBig], b: &[RBig], ctx: &Context) -> Result<Dense, SymError> {
    let (mut x, mut y) = (dtrim(a.to_vec()), dtrim(b.to_vec()));
    while !y.is_empty() {
        ctx.check_cancel()?;
        let Some((_, r)) = ddivrem(&x, &y, ctx)? else {
            break;
        };
        x = y;
        y = dmonic(&r);
    }
    Ok(dmonic(&x))
}

/// Exact quotient a / b (`None` if b does not divide a).
pub fn dquo(a: &[RBig], b: &[RBig], ctx: &Context) -> Result<Option<Dense>, SymError> {
    Ok(match ddivrem(a, b, ctx)? {
        Some((q, r)) if r.is_empty() => Some(q),
        _ => None,
    })
}

/// Solve `s*a + t*b = c` with deg s < deg b for coprime a, b (`None` if not coprime).
pub fn dsolve(
    a: &[RBig],
    b: &[RBig],
    c: &[RBig],
    ctx: &Context,
) -> Result<Option<(Dense, Dense)>, SymError> {
    // extended Euclid on (a, b): s0*a + t0*b = g
    let (mut r0, mut r1) = (dtrim(a.to_vec()), dtrim(b.to_vec()));
    let (mut s0, mut s1): (Dense, Dense) = (vec![RBig::ONE], Vec::new());
    while !r1.is_empty() {
        ctx.check_cancel()?;
        let Some((q, r)) = ddivrem(&r0, &r1, ctx)? else {
            return Ok(None);
        };
        let s2 = dsub(&s0, &dmul(&q, &s1));
        r0 = r1;
        r1 = r;
        s0 = s1;
        s1 = s2;
    }
    if r0.len() != 1 {
        return Ok(None);
    }
    let g = r0[0].clone();
    let s = dscale(&dmul(&s0, c), &(RBig::ONE / g));
    let Some((_, s)) = ddivrem(&s, b, ctx)? else {
        return Ok(None);
    };
    let Some(t) = dquo(&dsub(c, &dmul(&s, a)), b, ctx)? else {
        return Ok(None);
    };
    Ok(Some((s, t)))
}

/// Yun's squarefree factorization: `a = lc * prod(f_i^i)`, the f_i monic (index 0 is f_1).
pub fn dsqf(a: &[RBig], ctx: &Context) -> Result<Vec<Dense>, SymError> {
    let a = dmonic(a);
    let da = dderiv(&a);
    let g = dgcd(&a, &da, ctx)?;
    let (Some(mut b), Some(c)) = (dquo(&a, &g, ctx)?, dquo(&da, &g, ctx)?) else {
        return Ok(vec![a]);
    };
    let mut d = dsub(&c, &dderiv(&b));
    let mut out = Vec::new();
    while b.len() > 1 {
        ctx.check_cancel()?;
        let f = dgcd(&b, &d, ctx)?;
        let (Some(nb), Some(cc)) = (dquo(&b, &f, ctx)?, dquo(&d, &f, ctx)?) else {
            return Ok(vec![a]);
        };
        out.push(f);
        b = nb;
        d = dsub(&cc, &dderiv(&b));
        if out.len() > MAX_DEG {
            return Err(SymError::Invalid(
                "int: squarefree factorization exceeds the degree limit".into(),
            ));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- Expr <-> Dense

fn real_rbig(n: &Number) -> Option<RBig> {
    if n.float.is_some() || n.im != RBig::ZERO {
        return None;
    }
    Some(n.re.clone())
}

/// `e` as a dense polynomial in `x` with rational coefficients.
pub fn to_dense(e: &Expr, x: &Expr, ctx: &Context) -> Result<Option<Dense>, SymError> {
    let mut gens = Gens::with(std::slice::from_ref(x));
    let p = to_poly(e, &mut gens, ctx)?;
    let mut out: Dense = Vec::new();
    for (m, c) in &p.terms {
        if m.len() > 1 {
            return Ok(None);
        }
        let k = m.first().copied().unwrap_or(0) as usize;
        if k > MAX_DEG {
            return Ok(None);
        }
        let Some(c) = real_rbig(c) else {
            return Ok(None);
        };
        if out.len() <= k {
            out.resize(k + 1, rzero());
        }
        out[k] = c;
    }
    Ok(Some(dtrim(out)))
}

fn rexpr(c: &RBig) -> Expr {
    Expr::num(Number::real(c.clone()))
}

/// Dense polynomial -> expression in `x` (highest degree first).
pub fn from_dense(a: &[RBig], x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let mut terms = Vec::with_capacity(a.len());
    for (k, c) in a.iter().enumerate().rev() {
        if *c == RBig::ZERO {
            continue;
        }
        let t = match k {
            0 => rexpr(c),
            1 => try_mul(&rexpr(c), x, lim)?,
            _ => try_mul(&rexpr(c), &try_pow(x, &Expr::int(k as i64), lim)?, lim)?,
        };
        terms.push(t);
    }
    if terms.is_empty() {
        return Ok(Expr::int(0));
    }
    try_add_all(&terms, lim)
}

/// `a = c * p` with p primitive over Z with positive leading coefficient.
fn primitive(a: &[RBig]) -> (RBig, Dense) {
    use dashu_int::IBig;
    if a.is_empty() {
        return (RBig::ONE, Vec::new());
    }
    let mut den = dashu_int::UBig::ONE;
    for c in a {
        let d = c.denominator();
        let g = gcd_u(&den, d);
        den = &den / &g * d;
    }
    let den_i = IBig::from(den.clone());
    let ints: Vec<IBig> = a
        .iter()
        .map(|c| c.numerator() * &den_i / IBig::from(c.denominator().clone()))
        .collect();
    let mut g = dashu_int::UBig::ZERO;
    for v in &ints {
        g = gcd_u(&g, &v.unsigned_abs());
    }
    if g == dashu_int::UBig::ZERO {
        g = dashu_int::UBig::ONE;
    }
    let neg = ints.last().is_some_and(|v| *v < IBig::ZERO);
    let gi = IBig::from(g.clone()) * if neg { IBig::from(-1) } else { IBig::ONE };
    let p: Dense = ints.iter().map(|v| RBig::from(v / &gi)).collect();
    let c = RBig::from_parts(gi, den);
    (c, p)
}

fn gcd_u(a: &dashu_int::UBig, b: &dashu_int::UBig) -> dashu_int::UBig {
    use dashu_int::ops::Gcd;
    // dashu's gcd panics on a zero operand
    if *a == dashu_int::UBig::ZERO {
        return b.clone();
    }
    if *b == dashu_int::UBig::ZERO {
        return a.clone();
    }
    a.gcd(b)
}

// ---------------------------------------------------------------- rational integration

/// Antiderivative of `e` in `x` by the rational and exp/log tower rules, `None` when none fits.
pub fn antiderivative(e: &Expr, x: &str, ctx: &Context) -> O {
    let xe = Expr::sym(x);
    if let Some(r) = rational(e, &xe, ctx)? {
        return Ok(Some(r));
    }
    if let Some(r) = exp_tower(e, &xe, ctx)? {
        return Ok(Some(r));
    }
    log_tower(e, &xe, ctx)
}

/// `e = A/D` with A, D in Q[x].
pub fn rational(e: &Expr, x: &Expr, ctx: &Context) -> O {
    let (n, d) = numden_expr(e, ctx)?;
    let (Some(a), Some(dd)) = (to_dense(&n, x, ctx)?, to_dense(&d, x, ctx)?) else {
        return Ok(None);
    };
    if dd.is_empty() || a.is_empty() {
        return Ok(None);
    }
    // a constant denominator (numden_expr cancelled the gcd) leaves a polynomial: ratint's
    // polynomial part handles it
    ratint(&a, &dd, x, ctx)
}

/// Port of SymPy integrals.rationaltools.ratint (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
pub fn ratint(a: &[RBig], d: &[RBig], x: &Expr, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let Some((q, r)) = ddivrem(a, d, ctx)? else {
        return Ok(None);
    };
    let mut parts = Vec::new();
    // polynomial part
    if !q.is_empty() {
        let mut iq = vec![rzero()];
        for (k, c) in q.iter().enumerate() {
            iq.push(c / rint(k as i64 + 1));
        }
        parts.push(from_dense(&dtrim(iq), x, ctx)?);
    }
    if !r.is_empty() {
        // Hermite reduction: r/d = (g_num/g_den)' + h/dstar with dstar squarefree
        let sqf = dsqf(d, ctx)?;
        let Some((g_num, d_minus0, a_cur, dstar)) = hermite(&r, d, ctx)? else {
            return Ok(None);
        };
        if !g_num.is_empty() {
            parts.push(rational_part(&g_num, &d_minus0, &sqf, x, ctx)?);
        }
        if !a_cur.is_empty() {
            match log_part(&a_cur, &dstar, x, ctx)? {
                Some(l) => parts.push(l),
                None => return Ok(None),
            }
        }
    }
    if parts.is_empty() {
        return Ok(Some(Expr::int(0)));
    }
    Ok(Some(try_add_all(&parts, lim)?))
}

/// Hermite reduction (Bronstein alg. 2.2.1, Mack's linear version) of r/d, deg r < deg d:
/// r/d = (g/d_minus0)' + h/dstar with dstar the monic squarefree part of d. Returns
/// (g, d_minus0, h, dstar).
type Hermite = (Dense, Dense, Dense, Dense);

fn hermite(r: &[RBig], d: &[RBig], ctx: &Context) -> Result<Option<Hermite>, SymError> {
    let lc = d.last().cloned().unwrap_or(RBig::ONE);
    let mut a_cur = dscale(r, &(RBig::ONE / &lc));
    let dm = dmonic(d);
    let d_minus0 = dgcd(&dm, &dderiv(&dm), ctx)?;
    let Some(dstar) = dquo(&dm, &d_minus0, ctx)? else {
        return Ok(None);
    };
    let mut d_minus = d_minus0.clone();
    let mut g_num: Dense = Vec::new();
    while d_minus.len() > 1 {
        ctx.check_cancel()?;
        let dm2 = dgcd(&d_minus, &dderiv(&d_minus), ctx)?;
        let Some(dm_star) = dquo(&d_minus, &dm2, ctx)? else {
            return Ok(None);
        };
        let Some(t) = dquo(&dmul(&dstar, &dderiv(&d_minus)), &d_minus, ctx)? else {
            return Ok(None);
        };
        let Some((b, c)) = dsolve(&dscale(&t, &rint(-1)), &dm_star, &a_cur, ctx)? else {
            return Ok(None);
        };
        let Some(t2) = dquo(&dmul(&dderiv(&b), &dstar), &dm_star, ctx)? else {
            return Ok(None);
        };
        a_cur = dsub(&c, &t2);
        // g += b/d_minus = b*(d_minus0/d_minus)/d_minus0
        let Some(co) = dquo(&d_minus0, &d_minus, ctx)? else {
            return Ok(None);
        };
        g_num = dadd(&g_num, &dmul(&b, &co));
        check_bits(&g_num, ctx)?;
        d_minus = dm2;
    }
    Ok(Some((g_num, d_minus0, a_cur, dstar)))
}

/// g_num/d_minus0 with the denominator printed as a product of powers of primitive factors.
fn rational_part(g: &[RBig], dm0: &[RBig], sqf: &[Dense], x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let common = dgcd(g, dm0, ctx)?;
    if common.len() > 1 {
        let (Some(gn), Some(gd)) = (dquo(g, &common, ctx)?, dquo(dm0, &common, ctx)?) else {
            return Err(SymError::Invalid("int: inexact division".into()));
        };
        let (cn, pn) = primitive(&gn);
        let (cd, pd) = primitive(&gd);
        let num = try_mul(&rexpr(&(cn / cd)), &from_dense(&pn, x, ctx)?, lim)?;
        return try_div(&num, &from_dense(&pd, x, ctx)?, lim);
    }
    // dm0 = prod f_i^(i-1) (monic); print each f_i primitive
    let mut den_fs = Vec::new();
    let mut scale = RBig::ONE;
    for (i, f) in sqf.iter().enumerate() {
        if i == 0 || f.len() < 2 {
            continue;
        }
        let (c, p) = primitive(f);
        let mut cp = RBig::ONE;
        for _ in 0..i {
            cp = &cp * &c;
        }
        scale = &scale * cp;
        den_fs.push(try_pow(
            &from_dense(&p, x, ctx)?,
            &Expr::int(i as i64),
            lim,
        )?);
    }
    // dm0 = scale * prod p_i^(i-1)  =>  g/dm0 = (g/scale)/prod
    let (cn, pn) = primitive(g);
    let num = try_mul(&rexpr(&(cn / scale)), &from_dense(&pn, x, ctx)?, lim)?;
    let den = try_mul_all(&den_fs, lim)?;
    try_div(&num, &den, lim)
}

/// Integral of a/d, d squarefree (monic), deg a < deg d, as logs and atans; `None` if roots are
/// needed that are not rational or quadratic surds.
fn log_part(a: &[RBig], d: &[RBig], x: &Expr, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let (a, d) = match ddivrem(a, d, ctx)? {
        Some((q, r)) if q.is_empty() => (r, d.to_vec()),
        _ => return Ok(None),
    };
    if a.is_empty() {
        return Ok(Some(Expr::int(0)));
    }
    let names = [match x.node() {
        Node::Sym(s) => s.to_string(),
        _ => return Ok(None),
    }];
    let de = from_dense(&d, x, ctx)?;
    let fs = crate::factor::factor_expr(&de, Some(&names), ctx)?;
    let mut facs: Vec<Dense> = Vec::new();
    for f in &fs {
        let Some(p) = to_dense(f, x, ctx)? else {
            return Ok(None);
        };
        if p.len() < 2 {
            continue;
        }
        let p = dmonic(&p);
        if facs.contains(&p) {
            return Ok(None);
        }
        facs.push(p);
    }
    let mut prod: Dense = vec![RBig::ONE];
    for f in &facs {
        prod = dmul(&prod, f);
    }
    if prod != d {
        return Ok(None);
    }
    let mut parts = Vec::new();
    for f in &facs {
        ctx.check_cancel()?;
        let Some(co) = dquo(&d, f, ctx)? else {
            return Ok(None);
        };
        // a_f = a * co^(-1) mod f
        let Some((s, _)) = dsolve(&co, f, &a, ctx)? else {
            return Ok(None);
        };
        if s.is_empty() {
            continue;
        }
        match simple_fraction(&s, f, x, ctx)? {
            Some(t) => parts.push(t),
            None => return Ok(None),
        }
    }
    Ok(Some(try_add_all(&parts, lim)?))
}

/// Integral of a/f for an irreducible monic f over Q, deg a < deg f.
fn simple_fraction(a: &[RBig], f: &[RBig], x: &Expr, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let n = ddeg(f);
    let logf = |p: &[RBig]| -> R {
        let (_, pp) = primitive(p);
        elem::log_ctx(&from_dense(&pp, x, ctx)?, ctx)
    };
    match n {
        1 => {
            // a0/(x + f0) = a0*log(x + f0)
            let l = elem::log_ctx(&from_dense(f, x, ctx)?, ctx)?;
            Ok(Some(try_mul(&rexpr(&a[0]), &l, lim)?))
        }
        2 => {
            // (p*x + q)/(x^2 + b*x + c) = (p/2)*log(f) + (q - p*b/2)/(x^2 + b*x + c)
            let p = a.get(1).cloned().unwrap_or_else(rzero);
            let q = a[0].clone();
            let (c, b) = (f[0].clone(), f[1].clone());
            let mut out = Vec::new();
            if p != RBig::ZERO {
                out.push(try_mul(&rexpr(&(&p / rint(2))), &logf(f)?, lim)?);
            }
            let k = &q - &p * &b / rint(2);
            if k != RBig::ZERO {
                // disc = b^2 - 4c; 1/f integrates to 2/s*atan((2x + b)/s), s = sqrt(-disc), or for
                // real roots r1,2 = (-b -+ s)/2 (s = sqrt(disc)) to (log(x - r2) - log(x - r1))/s:
                // the log form keeps the poles visible to the definite path (like i1's rule)
                let disc = &b * &b - rint(4) * &c;
                let neg = disc < RBig::ZERO;
                let s = elem::sqrt_ctx(&rexpr(&if neg { -disc } else { disc }), ctx)?;
                if neg {
                    let u = from_dense(&[b.clone(), rint(2)], x, ctx)?;
                    let arg = try_div(&u, &s, lim)?;
                    let fun = elem::inv_trig(Func::Atan, &arg, lim)?;
                    let coef = try_div(&rexpr(&(k * rint(2))), &s, lim)?;
                    out.push(try_mul(&coef, &fun, lim)?);
                } else {
                    let hb = rexpr(&(&b / rint(2)));
                    let hs = try_div(&s, &Expr::int(2), lim)?;
                    let xb = try_add_all(&[x.clone(), hb], lim)?;
                    let l2 = elem::log_ctx(&crate::expr::try_sub(&xb, &hs, lim)?, ctx)?;
                    let l1 = elem::log_ctx(&try_add_all(&[xb, hs], lim)?, ctx)?;
                    let diff = crate::expr::try_sub(&l2, &l1, lim)?;
                    let coef = try_div(&rexpr(&k), &s, lim)?;
                    out.push(try_mul(&coef, &diff, lim)?);
                }
            }
            Ok(Some(try_add_all(&out, lim)?))
        }
        _ => {
            // Rothstein-Trager: f irreducible, so a = c*f' exactly when the resultant has a
            // rational root; anything else needs root(...) (stage 3)
            let df = dderiv(f);
            if a.len() == df.len() {
                let c = a[a.len() - 1].clone() / &df[df.len() - 1];
                if dscale(&df, &c) == a {
                    return Ok(Some(try_mul(&rexpr(&c), &logf(f)?, lim)?));
                }
            }
            rothstein_trager(a, f, x, ctx)
        }
    }
}

/// Max degree of an irreducible factor for the resultant path.
const RT_MAX_DEG: usize = 24;

/// Resultant over Q by the Euclidean remainder sequence.
pub fn dres(a: &[RBig], b: &[RBig], ctx: &Context) -> Result<RBig, SymError> {
    let (mut a, mut b) = (dtrim(a.to_vec()), dtrim(b.to_vec()));
    let mut acc = RBig::ONE;
    loop {
        ctx.check_cancel()?;
        if a.is_empty() || b.is_empty() {
            return Ok(rzero());
        }
        let (m, n) = (ddeg(&a), ddeg(&b));
        let lb = b[n].clone();
        if n == 0 {
            for _ in 0..m {
                acc = &acc * &lb;
                check_bits(std::slice::from_ref(&acc), ctx)?;
            }
            return Ok(acc);
        }
        let Some((_, r)) = ddivrem(&a, &b, ctx)? else {
            return Ok(rzero());
        };
        if r.is_empty() {
            return Ok(rzero());
        }
        // res(a, b) = (-1)^(m*n) * lc(b)^(m - deg r) * res(b, r)
        if (m * n) % 2 == 1 {
            acc = -acc;
        }
        for _ in 0..(m - ddeg(&r)) {
            acc = &acc * &lb;
        }
        check_bits(std::slice::from_ref(&acc), ctx)?;
        a = b;
        b = r;
    }
}

/// R(t) = res_x(f, a - t*f') by interpolation at t = 0..=deg f.
fn rt_resultant(a: &[RBig], f: &[RBig], ctx: &Context) -> Result<Dense, SymError> {
    let n = ddeg(f);
    let df = dderiv(f);
    let mut out: Dense = Vec::new();
    for j in 0..=n {
        let tj = rint(j as i64);
        let v = dres(f, &dsub(a, &dscale(&df, &tj)), ctx)?;
        if v == RBig::ZERO {
            continue;
        }
        // Lagrange basis prod_{k != j} (t - k)/(j - k)
        let mut basis: Dense = vec![v];
        for k in 0..=n {
            if k == j {
                continue;
            }
            let inv = RBig::ONE / rint(j as i64 - k as i64);
            basis = dscale(&dmul(&basis, &[rint(-(k as i64)), RBig::ONE]), &inv);
        }
        out = dadd(&out, &basis);
        check_bits(&out, ctx)?;
    }
    Ok(out)
}

/// Gaussian-rational dense polynomial (complex `Number` coefficients).
type CDense = Vec<Number>;

fn ctrim(mut a: CDense) -> CDense {
    while a.last().is_some_and(|c| c.is_zero()) {
        a.pop();
    }
    a
}

fn cmonic(a: &[Number]) -> CDense {
    match a.last().and_then(|l| l.recip()) {
        Some(inv) => a.iter().map(|c| c.mul(&inv)).collect(),
        None => Vec::new(),
    }
}

fn crem(a: &[Number], b: &[Number], ctx: &Context) -> Result<CDense, SymError> {
    let b = ctrim(b.to_vec());
    let Some(inv) = b.last().and_then(|l| l.recip()) else {
        return Ok(Vec::new());
    };
    let mut r = ctrim(a.to_vec());
    while r.len() >= b.len() && !r.is_empty() {
        ctx.check_cancel()?;
        let k = r.len() - b.len();
        let c = r[r.len() - 1].mul(&inv);
        for (j, bj) in b.iter().enumerate() {
            r[k + j] = r[k + j].sub(&c.mul(bj));
        }
        r.pop();
        r = ctrim(r);
    }
    Ok(r)
}

fn cgcd(a: &[Number], b: &[Number], ctx: &Context) -> Result<CDense, SymError> {
    let (mut x, mut y) = (ctrim(a.to_vec()), ctrim(b.to_vec()));
    let mut steps = 0;
    while !y.is_empty() {
        steps += 1;
        if steps > 4 * MAX_DEG {
            break;
        }
        let r = crem(&x, &y, ctx)?;
        x = y;
        y = cmonic(&r);
    }
    Ok(cmonic(&x))
}

/// Rational square root of a non-negative rational, if any.
fn rsqrt(v: &RBig) -> Option<RBig> {
    use dashu_int::IBig;
    if *v < RBig::ZERO {
        return None;
    }
    let isqrt = |u: &dashu_int::UBig| -> Option<dashu_int::UBig> {
        let r = dashu_int::ops::SquareRoot::sqrt(u);
        (&r * &r == *u).then_some(r)
    };
    let n = isqrt(&v.numerator().unsigned_abs())?;
    let d = isqrt(v.denominator())?;
    Some(RBig::from_parts(IBig::from(n), d))
}

/// Extended Euclid over Q: (s, t, g) with s*a + t*b = g = monic gcd.
fn dgcdex(a: &[RBig], b: &[RBig], ctx: &Context) -> Result<(Dense, Dense, Dense), SymError> {
    let (mut r0, mut r1) = (dtrim(a.to_vec()), dtrim(b.to_vec()));
    let (mut s0, mut s1): (Dense, Dense) = (vec![RBig::ONE], Vec::new());
    let (mut t0, mut t1): (Dense, Dense) = (Vec::new(), vec![RBig::ONE]);
    while !r1.is_empty() {
        let Some((q, r)) = ddivrem(&r0, &r1, ctx)? else {
            break;
        };
        let s2 = dsub(&s0, &dmul(&q, &s1));
        let t2 = dsub(&t0, &dmul(&q, &t1));
        (r0, r1, s0, s1, t0, t1) = (r1, r, s1, s2, t1, t2);
    }
    let Some(l) = r0.last().cloned() else {
        return Ok((s0, t0, r0));
    };
    let inv = RBig::ONE / l;
    Ok((dscale(&s0, &inv), dscale(&t0, &inv), dscale(&r0, &inv)))
}

/// Port of SymPy integrals.rationaltools.log_to_atan (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
/// Terms t_k with h = 2*sum(t_k), h' = (i*log((a + i*b)/(a - i*b)))' (Rioboo: no spurious jumps).
fn log_to_atan(a: &[RBig], b: &[RBig], x: &Expr, ctx: &Context) -> Result<Vec<Expr>, SymError> {
    let lim = &ctx.limits;
    let (mut a, mut b) = (dtrim(a.to_vec()), dtrim(b.to_vec()));
    let mut out = Vec::new();
    for _ in 0..=2 * MAX_DEG {
        ctx.check_cancel()?;
        if b.is_empty() {
            return Err(SymError::Invalid("int: zero imaginary part".into()));
        }
        if let Some(q) = dquo(&a, &b, ctx)? {
            out.push(elem::inv_trig(Func::Atan, &from_dense(&q, x, ctx)?, lim)?);
            return Ok(out);
        }
        if a.len() < b.len() {
            (a, b) = (dscale(&b, &rint(-1)), a);
            continue;
        }
        // b*d - a*c = g
        let (d, c, g) = dgcdex(&b, &dscale(&a, &rint(-1)), ctx)?;
        let Some(num) = dquo(&dadd(&dmul(&a, &d), &dmul(&b, &c)), &g, ctx)? else {
            return Err(SymError::Invalid("int: inexact division".into()));
        };
        out.push(elem::inv_trig(Func::Atan, &from_dense(&num, x, ctx)?, lim)?);
        (a, b) = (d, c);
    }
    Err(SymError::TooDeep {
        limit: lim.max_depth,
    })
}

/// Rothstein-Trager / Lazard-Rioboo-Trager for a/f, f irreducible over Q of degree >= 3: roots of
/// the resultant that are rational give logs, Gaussian-rational pairs u +- i*v give
/// u*log(P^2 + Q^2) + v*log_to_atan(P, Q) with gcd(f, a - (u + i*v)*f') = P + i*Q. Other roots
/// need root(...) (stage 3): `None`.
fn rothstein_trager(a: &[RBig], f: &[RBig], x: &Expr, ctx: &Context) -> O {
    let lim = &ctx.limits;
    if ddeg(f) > RT_MAX_DEG {
        return Ok(None);
    }
    let r = rt_resultant(a, f, ctx)?;
    if r.len() < 2 {
        return Ok(None);
    }
    let tname = fresh_var(x);
    let names = [match tname.node() {
        Node::Sym(s) => s.to_string(),
        _ => return Ok(None),
    }];
    let fs = crate::factor::factor_expr(&from_dense(&r, &tname, ctx)?, Some(&names), ctx)?;
    let df = dderiv(f);
    let mut parts = Vec::new();
    let mut seen: Vec<Dense> = Vec::new();
    for g in &fs {
        ctx.check_cancel()?;
        let Some(g) = to_dense(g, &tname, ctx)? else {
            return Ok(None);
        };
        if g.len() < 2 {
            continue;
        }
        let g = dmonic(&g);
        if seen.contains(&g) {
            continue;
        }
        seen.push(g.clone());
        match ddeg(&g) {
            1 => {
                let c = -g[0].clone();
                let s = dgcd(f, &dsub(a, &dscale(&df, &c)), ctx)?;
                if s.len() < 2 {
                    return Ok(None);
                }
                let (_, ps) = primitive(&s);
                let l = elem::log_ctx(&from_dense(&ps, x, ctx)?, ctx)?;
                parts.push(try_mul(&rexpr(&c), &l, lim)?);
            }
            2 => {
                // t^2 + p*t + q, roots u +- i*v with v rational
                let (q, p) = (g[0].clone(), g[1].clone());
                let v2 = &q - &p * &p / rint(4);
                let Some(v) = rsqrt(&v2) else {
                    return Ok(None);
                };
                if v == RBig::ZERO {
                    return Ok(None);
                }
                let u = -p / rint(2);
                let alpha = Number::new(u.clone(), v.clone());
                let fa: CDense = f.iter().map(|c| Number::real(c.clone())).collect();
                let rhs: CDense = (0..a.len().max(df.len()))
                    .map(|k| {
                        let ak = Number::real(a.get(k).cloned().unwrap_or_else(rzero));
                        let dk = Number::real(df.get(k).cloned().unwrap_or_else(rzero));
                        ak.sub(&alpha.mul(&dk))
                    })
                    .collect();
                let s = cgcd(&fa, &ctrim(rhs), ctx)?;
                if s.len() < 2 {
                    return Ok(None);
                }
                let pp = dtrim(s.iter().map(|c| c.re.clone()).collect());
                let qq = dtrim(s.iter().map(|c| c.im.clone()).collect());
                if u != RBig::ZERO {
                    let n2 = dadd(&dmul(&pp, &pp), &dmul(&qq, &qq));
                    let (_, pn) = primitive(&n2);
                    let l = elem::log_ctx(&from_dense(&pn, x, ctx)?, ctx)?;
                    parts.push(try_mul(&rexpr(&u), &l, lim)?);
                }
                if qq.is_empty() {
                    return Ok(None);
                }
                let two_v = rexpr(&(&v * rint(2)));
                for t in log_to_atan(&pp, &qq, x, ctx)? {
                    parts.push(try_mul(&two_v, &t, lim)?);
                }
            }
            _ => return Ok(None),
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(try_add_all(&parts, lim)?))
}

// ---------------------------------------------------------------- exp / log towers

/// Max depth for the substitution walkers.
fn depth_cap(ctx: &Context) -> usize {
    ctx.limits.max_depth
}

/// Rational coefficient k with `arg = k*x`.
fn linear_coeff(arg: &Expr, x: &Expr, ctx: &Context) -> Result<Option<RBig>, SymError> {
    let Some(p) = to_dense(arg, x, ctx)? else {
        return Ok(None);
    };
    if p.len() == 2 && p[0] == RBig::ZERO {
        return Ok(Some(p[1].clone()));
    }
    Ok(None)
}

fn collect_exp(
    e: &Expr,
    x: &Expr,
    out: &mut Vec<RBig>,
    ctx: &Context,
    depth: usize,
) -> Result<bool, SymError> {
    if depth > depth_cap(ctx) {
        return Ok(false);
    }
    match e.node() {
        Node::Fn(Func::Exp, v) if v.len() == 1 => {
            if crate::integrate::free_of(&v[0], sym_name(x)) {
                return Ok(true);
            }
            match linear_coeff(&v[0], x, ctx)? {
                Some(k) => {
                    out.push(k);
                    Ok(true)
                }
                None => Ok(false),
            }
        }
        Node::Add(v) | Node::Mul(v) | Node::Fn(_, v) => {
            for k in v {
                if !collect_exp(k, x, out, ctx, depth + 1)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Node::Pow(b, p) => {
            Ok(collect_exp(b, x, out, ctx, depth + 1)? && collect_exp(p, x, out, ctx, depth + 1)?)
        }
        _ => Ok(true),
    }
}

fn sym_name(x: &Expr) -> &str {
    match x.node() {
        Node::Sym(s) => s,
        _ => "",
    }
}

/// Replace exp(k*x) by t^(k/g) and log(x) by t (`log_mode`).
fn subst(e: &Expr, x: &Expr, t: &Expr, g: &RBig, log_mode: bool, ctx: &Context, depth: usize) -> R {
    let lim = &ctx.limits;
    if depth > depth_cap(ctx) {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    let kids = |v: &[Expr]| -> Result<Vec<Expr>, SymError> {
        v.iter()
            .map(|k| subst(k, x, t, g, log_mode, ctx, depth + 1))
            .collect()
    };
    Ok(match e.node() {
        Node::Fn(Func::Exp, v) if !log_mode && v.len() == 1 => match linear_coeff(&v[0], x, ctx)? {
            Some(k) => try_pow(t, &rexpr(&(k / g)), lim)?,
            None => e.clone(),
        },
        Node::Fn(Func::Log, v) if log_mode && v.len() == 1 && v[0] == *x => t.clone(),
        Node::Add(v) => try_add_all(&kids(v)?, lim)?,
        Node::Mul(v) => try_mul_all(&kids(v)?, lim)?,
        Node::Pow(b, p) => try_pow(
            &subst(b, x, t, g, log_mode, ctx, depth + 1)?,
            &subst(p, x, t, g, log_mode, ctx, depth + 1)?,
            lim,
        )?,
        Node::Fn(f, v) => crate::simplify::apply_fn(f, &kids(v)?, lim)?,
        _ => e.clone(),
    })
}

fn fresh_var(e: &Expr) -> Expr {
    let mut name = String::from("t_int");
    while !crate::integrate::free_of(e, &name) {
        name.push('_');
    }
    Expr::sym(&name)
}

/// f(exp(g*x)) rational in t = exp(g*x): int f dx = int f(t)/(g*t) dt.
fn exp_tower(e: &Expr, x: &Expr, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let mut ks = Vec::new();
    if !collect_exp(e, x, &mut ks, ctx, 0)? || ks.is_empty() {
        return Ok(None);
    }
    // g = rational gcd of the k's (gcd of numerators / lcm of denominators)
    let mut gn = dashu_int::UBig::ZERO;
    let mut gd = dashu_int::UBig::ONE;
    for k in &ks {
        gn = gcd_u(&gn, &k.numerator().unsigned_abs());
        let d = k.denominator();
        let gg = gcd_u(&gd, d);
        gd = &gd / &gg * d;
    }
    if gn == dashu_int::UBig::ZERO {
        return Ok(None);
    }
    let g = RBig::from_parts(dashu_int::IBig::from(gn), gd);
    let t = fresh_var(e);
    let ft = subst(e, x, &t, &g, false, ctx, 0)?;
    if !crate::integrate::free_of(&ft, sym_name(x)) {
        return exp_poly(&ft, x, &t, &g, ctx);
    }
    let integrand = try_div(&ft, &try_mul(&rexpr(&g), &t, lim)?, lim)?;
    let Some(r) = rational(&integrand, &t, ctx)? else {
        return Ok(None);
    };
    // log(t) = g*x first, then t = exp(g*x)
    let gx = try_mul(&rexpr(&g), x, lim)?;
    let r = crate::integrate::replace(&r, &elem::log_ctx(&t, ctx)?, &gx, ctx)?;
    let back = crate::elem::exp(&gx, lim)?;
    Ok(Some(crate::integrate::replace(&r, &t, &back, ctx)?))
}

/// sum a_k(x)*t^k with t = exp(g*x), a_k in Q(x) (Laurent in t): each k != 0 term needs
/// b in Q(x) with b' + k*g*b = a_k (Risch DE, exp case); a_0 goes to the rational rules.
fn exp_poly(ft: &Expr, x: &Expr, t: &Expr, g: &RBig, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let (n, d) = numden_expr(ft, ctx)?;
    let mut gens = Gens::with(&[x.clone(), t.clone()]);
    let pn = to_poly(&n, &mut gens, ctx)?;
    let pd = to_poly(&d, &mut gens, ctx)?;
    if gens.list.len() > 2 {
        return Ok(None);
    }
    // split a poly in (x, t) into dense x-coefficients per t power
    let split = |p: &crate::poly::Poly| -> Option<BTreeMap<usize, Dense>> {
        let mut m: BTreeMap<usize, Dense> = BTreeMap::new();
        for (mono, c) in &p.terms {
            let ex = mono.first().copied().unwrap_or(0) as usize;
            let et = mono.get(1).copied().unwrap_or(0) as usize;
            if mono.len() > 2 || ex > MAX_DEG || et > MAX_DEG {
                return None;
            }
            let c = real_rbig(c)?;
            let mut mo = vec![rzero(); ex + 1];
            mo[ex] = c;
            let cur = m.remove(&et).unwrap_or_default();
            m.insert(et, dadd(&cur, &mo));
        }
        Some(m)
    };
    let (Some(nm), Some(dm)) = (split(&pn), split(&pd)) else {
        return Ok(None);
    };
    // the denominator must be t^m * D(x)
    if dm.len() != 1 {
        return Ok(None);
    }
    let Some((&tm, dx)) = dm.iter().next() else {
        return Ok(None);
    };
    if dx.is_empty() {
        return Ok(None);
    }
    let mut parts = Vec::new();
    for (&k, a) in &nm {
        ctx.check_cancel()?;
        if a.is_empty() {
            continue;
        }
        let kk = k as i64 - tm as i64;
        if kk == 0 {
            let a0 = try_div(&from_dense(a, x, ctx)?, &from_dense(dx, x, ctx)?, lim)?;
            match crate::integrate::Integrator::new(ctx, sym_name(x), false).antiderivative(&a0)? {
                Some(r) => parts.push(r),
                None => return Ok(None),
            }
            continue;
        }
        let lam = g * rint(kk);
        let Some((bp, be)) = risch_de_exp(a, dx, &lam, ctx)? else {
            return Ok(None);
        };
        if bp.is_empty() {
            continue;
        }
        let b = try_div(&from_dense(&bp, x, ctx)?, &from_dense(&be, x, ctx)?, lim)?;
        let ex = elem::exp(&try_mul(&rexpr(&lam), x, lim)?, lim)?;
        parts.push(try_mul(&b, &ex, lim)?);
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(try_add_all(&parts, lim)?))
}

/// b = P/E in Q(x) with b' + lam*b = A/D (lam a nonzero constant), `None` when there is none.
/// E = prod p_i^(e_i - 1) over the squarefree factors of D; deg P = deg A - deg D + deg E;
/// the coefficients of P come from a linear solve over Q.
fn risch_de_exp(
    a: &[RBig],
    d: &[RBig],
    lam: &RBig,
    ctx: &Context,
) -> Result<Option<(Dense, Dense)>, SymError> {
    // reduce A/D first
    let gg = dgcd(a, d, ctx)?;
    let (Some(a), Some(d)) = (dquo(a, &gg, ctx)?, dquo(d, &gg, ctx)?) else {
        return Ok(None);
    };
    let e = if d.len() > 1 {
        dgcd(&d, &dderiv(&d), ctx)?
    } else {
        vec![RBig::ONE]
    };
    let np = ddeg(&a) as i64 - ddeg(&d) as i64 + ddeg(&e) as i64;
    if np < 0 || np as usize > MAX_DEG {
        return Ok(None);
    }
    let np = np as usize + 1;
    // L(P) = (P'*E - P*E' + lam*P*E)*D = A*E^2
    let de = dderiv(&e);
    let rhs = dmul(&a, &dmul(&e, &e));
    let mut cols: Vec<Dense> = Vec::with_capacity(np);
    for j in 0..np {
        ctx.check_cancel()?;
        let mut xj = vec![rzero(); j + 1];
        xj[j] = RBig::ONE;
        let l = dadd(
            &dsub(&dmul(&dderiv(&xj), &e), &dmul(&xj, &de)),
            &dscale(&dmul(&xj, &e), lam),
        );
        cols.push(dmul(&l, &d));
    }
    let rows = cols
        .iter()
        .map(|c| c.len())
        .max()
        .unwrap_or(0)
        .max(rhs.len());
    // augmented matrix rows x (np + 1), Gaussian elimination over Q
    let mut m: Vec<Vec<RBig>> = (0..rows)
        .map(|r| {
            let mut row: Vec<RBig> = cols
                .iter()
                .map(|c| c.get(r).cloned().unwrap_or_else(rzero))
                .collect();
            row.push(rhs.get(r).cloned().unwrap_or_else(rzero));
            row
        })
        .collect();
    let mut piv = Vec::new();
    let mut r0 = 0;
    for c in 0..np {
        ctx.check_cancel()?;
        let Some(p) = (r0..rows).find(|&r| m[r][c] != RBig::ZERO) else {
            continue;
        };
        m.swap(r0, p);
        let inv = RBig::ONE / &m[r0][c];
        for v in m[r0].iter_mut() {
            *v = &*v * &inv;
        }
        check_bits(&m[r0], ctx)?;
        let prow = m[r0].clone();
        for (r, row) in m.iter_mut().enumerate() {
            if r != r0 && row[c] != RBig::ZERO {
                let f = row[c].clone();
                for (v, pv) in row.iter_mut().zip(&prow) {
                    *v = &*v - pv * &f;
                }
            }
        }
        piv.push(c);
        r0 += 1;
    }
    // consistency: rows without a pivot must have a zero right-hand side
    if (r0..rows).any(|r| m[r][np] != RBig::ZERO) {
        return Ok(None);
    }
    let mut p = vec![rzero(); np];
    for (r, &c) in piv.iter().enumerate() {
        p[c] = m[r][np].clone();
    }
    Ok(Some((dtrim(p), e)))
}

/// f = R(log(x))/x: int f dx = int R(t) dt with t = log(x).
fn log_tower(e: &Expr, x: &Expr, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let logx = elem::log_ctx(x, ctx)?;
    if crate::integrate::free_of(e, sym_name(x)) || !has_sub(e, &logx, ctx, 0) {
        return Ok(None);
    }
    let t = fresh_var(e);
    let ex = try_mul(e, x, lim)?;
    let ft = subst(&ex, x, &t, &RBig::ONE, true, ctx, 0)?;
    if !crate::integrate::free_of(&ft, sym_name(x)) {
        return log_poly(e, x, &logx, ctx);
    }
    match rational(&ft, &t, ctx)? {
        Some(r) => Ok(Some(crate::integrate::replace(&r, &t, &logx, ctx)?)),
        None => log_poly(e, x, &logx, ctx),
    }
}

/// Max power of log(x) for the parts recursion.
const MAX_LOG_POW: usize = 16;

/// Antiderivative of a/d as R + b*log(x) with R rational (num, den) and b in Q: the log part
/// may only be b/x (Risch log case, a residue at x = 0); `None` for any other log part.
type RatLogx = (Dense, Dense, RBig);

fn rational_logx(a: &[RBig], d: &[RBig], ctx: &Context) -> Result<Option<RatLogx>, SymError> {
    let Some((q, r)) = ddivrem(a, d, ctx)? else {
        return Ok(None);
    };
    let mut iq = vec![rzero()];
    for (k, c) in q.iter().enumerate() {
        iq.push(c / rint(k as i64 + 1));
    }
    let iq = dtrim(iq);
    if r.is_empty() {
        return Ok(Some((iq, vec![RBig::ONE], rzero())));
    }
    let Some((g, dm0, h, dstar)) = hermite(&r, d, ctx)? else {
        return Ok(None);
    };
    let mut b = rzero();
    if !h.is_empty() {
        // h/dstar reduced must be b/x
        let gg = dgcd(&h, &dstar, ctx)?;
        let (Some(hn), Some(hd)) = (dquo(&h, &gg, ctx)?, dquo(&dstar, &gg, ctx)?) else {
            return Ok(None);
        };
        if hn.len() != 1 || hd.len() != 2 || hd[0] != RBig::ZERO {
            return Ok(None);
        }
        b = &hn[0] / &hd[1];
    }
    Ok(Some((dadd(&dmul(&iq, &dm0), &g), dm0, b)))
}

/// a/b - c/e reduced.
fn frac_sub(
    a: &[RBig],
    b: &[RBig],
    c: &[RBig],
    e: &[RBig],
    ctx: &Context,
) -> Result<(Dense, Dense), SymError> {
    let n = dsub(&dmul(a, e), &dmul(c, b));
    let d = dmul(b, e);
    if n.is_empty() {
        return Ok((n, vec![RBig::ONE]));
    }
    let g = dgcd(&n, &d, ctx)?;
    match (dquo(&n, &g, ctx)?, dquo(&d, &g, ctx)?) {
        (Some(n2), Some(d2)) => Ok((n2, d2)),
        _ => Ok((n, d)),
    }
}

/// sum c_k(x)*log(x)^k with rational c_k: parts from the top power down,
/// int c_k*log^k = C_k*log^k - k*int (C_k/x)*log^(k-1) with C_k = int c_k rational.
fn log_poly(e: &Expr, x: &Expr, logx: &Expr, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let t = fresh_var(e);
    let ft = subst(e, x, &t, &RBig::ONE, true, ctx, 0)?;
    let (n, d) = numden_expr(&ft, ctx)?;
    let Some(dd) = to_dense(&d, x, ctx)? else {
        return Ok(None);
    };
    if dd.is_empty() {
        return Ok(None);
    }
    let mut gens = Gens::with(&[x.clone(), t.clone()]);
    let p = to_poly(&n, &mut gens, ctx)?;
    if gens.list.len() > 2 {
        return Ok(None);
    }
    let mut cs: Vec<Dense> = Vec::new();
    for (m, c) in &p.terms {
        let ex = m.first().copied().unwrap_or(0) as usize;
        let et = m.get(1).copied().unwrap_or(0) as usize;
        if m.len() > 2 || ex > MAX_DEG || et > MAX_LOG_POW {
            return Ok(None);
        }
        let Some(c) = real_rbig(c) else {
            return Ok(None);
        };
        if cs.len() <= et {
            cs.resize(et + 1, Vec::new());
        }
        let mut mono = vec![rzero(); ex + 1];
        mono[ex] = c;
        cs[et] = dadd(&cs[et], &mono);
    }
    if cs.len() < 2 {
        return Ok(None);
    }
    let mut fr: Vec<(Dense, Dense)> = cs.into_iter().map(|c| (c, dd.clone())).collect();
    let mut parts = Vec::new();
    for k in (1..fr.len()).rev() {
        ctx.check_cancel()?;
        let (cn, cd) = fr[k].clone();
        if cn.is_empty() {
            continue;
        }
        let Some((bn, bd, b)) = rational_logx(&cn, &cd, ctx)? else {
            return Ok(None);
        };
        if b != RBig::ZERO {
            // (b*log(x)^(k+1)/(k+1))' = b*log(x)^k/x: no correction to lower powers
            let lk1 = try_pow(logx, &Expr::int(k as i64 + 1), lim)?;
            let cb = rexpr(&(&b / rint(k as i64 + 1)));
            parts.push(try_mul(&cb, &lk1, lim)?);
        }
        if bn.is_empty() {
            continue;
        }
        check_bits(&bn, ctx)?;
        let big_c = try_div(&from_dense(&bn, x, ctx)?, &from_dense(&bd, x, ctx)?, lim)?;
        let lk = try_pow(logx, &Expr::int(k as i64), lim)?;
        parts.push(try_mul(&big_c, &lk, lim)?);
        // c_(k-1) -= k*C/x
        let (pn, pd) = fr[k - 1].clone();
        let kb = dscale(&bn, &rint(k as i64));
        let xb = dmul(&bd, &[rzero(), RBig::ONE]);
        fr[k - 1] = frac_sub(&pn, &pd, &kb, &xb, ctx)?;
    }
    let (c0n, c0d) = fr[0].clone();
    if !c0n.is_empty() {
        let c0 = try_div(&from_dense(&c0n, x, ctx)?, &from_dense(&c0d, x, ctx)?, lim)?;
        match crate::integrate::Integrator::new(ctx, sym_name(x), false).antiderivative(&c0)? {
            Some(r) => parts.push(r),
            None => return Ok(None),
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(try_add_all(&parts, lim)?))
}

fn has_sub(e: &Expr, s: &Expr, ctx: &Context, depth: usize) -> bool {
    if e == s {
        return true;
    }
    if depth > depth_cap(ctx) {
        return false;
    }
    match e.node() {
        Node::Add(v) | Node::Mul(v) | Node::Fn(_, v) => {
            v.iter().any(|k| has_sub(k, s, ctx, depth + 1))
        }
        Node::Pow(b, p) => has_sub(b, s, ctx, depth + 1) || has_sub(p, s, ctx, depth + 1),
        _ => false,
    }
}
