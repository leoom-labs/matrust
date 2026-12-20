//! r1 stage 3: `root(p, z[, k])` objects and their numeric values.
//!
//! A root object is `Fn(Named("root"), [p, z, k])` and prints as `root(p, z, k)`. Numbering:
//! the roots of p (with multiplicity) sorted as SymPy's `CRootOf` indices: real roots first in
//! ascending order, then the non-real roots by real part, then by imaginary part. `vpa`/`double`
//! replace root objects by numeric roots (Durand-Kerner in f64, polished at the working
//! precision in exact rational arithmetic rounded to a binary grid). `simplify`/`expand` replace
//! a root object by its exact value when p factors over Q into pieces of degree <= 2.

use dashu_int::ops::{BitTest, UnsignedAbs};
use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::array::SymArray;
use crate::eval::Context;
use crate::expr::{Expr, Func, Node, try_add, try_div, try_mul, try_pow, try_sub};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;
use crate::ratfun::{coeffs_in, has_sym, symbol_name};
use crate::{SymError, convert};

type R<T> = Result<T, SymError>;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

/// Largest polynomial degree `root` and numeric root finding accept.
pub const MAX_ROOT_DEGREE: usize = 200;

/// `root(p, z)` (column of all roots) or `root(p, z, k)`.
pub fn root_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    if args.len() < 2 {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > 3 {
        return Err(invalid("Too many input arguments."));
    }
    let p = to_sym(&args[0], ctx)?;
    let z = to_sym(&args[1], ctx)?;
    let Some(p) = p.data.first().filter(|_| p.is_scalar()).cloned() else {
        return Err(invalid("First argument must be a scalar polynomial."));
    };
    let Some(zn) = z
        .data
        .first()
        .filter(|_| z.is_scalar())
        .and_then(symbol_name)
    else {
        return Err(invalid("Second argument must be a symbolic variable."));
    };
    let zx = Expr::sym(&zn);
    let Some(c) = coeffs_in(&p, &zn, ctx)? else {
        return Err(invalid(
            "First argument must be a polynomial in the second argument.",
        ));
    };
    let deg = c.len().saturating_sub(1);
    if deg > MAX_ROOT_DEGREE {
        return Err(invalid("Polynomial degree is too large for root."));
    }
    if let Some(k) = args.get(2) {
        let ks = to_sym(k, ctx)?;
        let out = ks.map(|e| {
            let ok = e
                .as_number()
                .and_then(|n| n.to_ibig())
                .and_then(|i| usize::try_from(&i).ok())
                .is_some_and(|v| v >= 1 && v <= deg);
            if ok || !e.as_number().is_some() {
                Ok(Expr::call("root", vec![p.clone(), zx.clone(), e.clone()]))
            } else {
                Err(invalid(
                    "Third argument must be a positive integer not exceeding the polynomial degree.",
                ))
            }
        })?;
        return Ok(vec![Arg::Sym(out)]);
    }
    if deg == 0 {
        return Ok(vec![Arg::Sym(SymArray::empty(0, 1))]);
    }
    let data: Vec<Expr> = (1..=deg)
        .map(|k| Expr::call("root", vec![p.clone(), zx.clone(), Expr::int(k as i64)]))
        .collect();
    Ok(vec![Arg::Sym(SymArray::from_vec(data, &[deg, 1])?)])
}

/// `(p, z, k)` of a root object.
pub fn as_root(e: &Expr) -> Option<(&Expr, String, usize)> {
    let Node::Fn(Func::Named(n), a) = e.node() else {
        return None;
    };
    if &**n != "root" || a.len() != 3 {
        return None;
    }
    let z = symbol_name(&a[1])?;
    let k = usize::try_from(&a[2].as_number()?.to_ibig()?).ok()?;
    Some((&a[0], z, k))
}

/// Root objects inside `e` (iterative walk, each once).
pub fn root_objects(e: &Expr) -> Vec<Expr> {
    let mut out: Vec<Expr> = Vec::new();
    let mut stack = vec![e.clone()];
    while let Some(x) = stack.pop() {
        if as_root(&x).is_some() {
            if !out.contains(&x) {
                out.push(x);
            }
            continue;
        }
        stack.extend(x.node().children().cloned());
    }
    out
}

// ---------------------------------------------------------------- numeric roots

/// Round `r` to the grid 2^-bits.
pub fn round_bits(r: &RBig, bits: usize) -> RBig {
    if r.denominator() == &UBig::ONE {
        return r.clone();
    }
    let n: IBig = r.numerator().clone() << bits;
    let d = IBig::from(r.denominator().clone());
    let two_n = n * IBig::from(2u8) + &d;
    let q = floor_div(&two_n, &(d * IBig::from(2u8)));
    RBig::from_parts(q, UBig::ONE << bits)
}

fn floor_div(a: &IBig, b: &IBig) -> IBig {
    let q = a / b;
    if (a % b != IBig::ZERO) && ((*a < IBig::ZERO) != (*b < IBig::ZERO)) {
        q - IBig::ONE
    } else {
        q
    }
}

pub fn round_num(n: &Number, bits: usize) -> Number {
    Number::new(round_bits(&n.re, bits), round_bits(&n.im, bits))
}

/// About log2|r| (`None` for 0).
fn mag2(r: &RBig) -> Option<isize> {
    if *r == RBig::ZERO {
        return None;
    }
    let nb = r.numerator().clone().unsigned_abs().bit_len() as isize;
    Some(nb - r.denominator().bit_len() as isize)
}

/// Round a complex number to `bits` significant bits relative to its magnitude.
pub fn round_rel(n: &Number, bits: usize) -> Number {
    let m = match (mag2(&n.re), mag2(&n.im)) {
        (None, None) => return n.clone(),
        (a, b) => a.unwrap_or(isize::MIN).max(b.unwrap_or(isize::MIN)),
    };
    let b = (bits as isize - m).max(0) as usize;
    round_num(n, b)
}

/// Is |r| below 2^-bits times the magnitude of `scale` (or exactly 0)?
fn tiny_rel(r: &RBig, scale: &Number, bits: usize) -> bool {
    let Some(e) = mag2(r) else {
        return true;
    };
    let s = mag2(&scale.re)
        .unwrap_or(isize::MIN)
        .max(mag2(&scale.im).unwrap_or(isize::MIN));
    s != isize::MIN && e + (bits as isize) < s
}

fn f64_of(r: &RBig) -> f64 {
    r.to_f64().value()
}

fn num_f64(n: &Number) -> (f64, f64) {
    (f64_of(&n.re), f64_of(&n.im))
}

fn rbig_f64(v: f64) -> RBig {
    convert::exact_rational(v).unwrap_or(RBig::ZERO)
}

fn cmul(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

fn cdiv(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let d = b.0 * b.0 + b.1 * b.1;
    if d == 0.0 {
        return (f64::NAN, f64::NAN);
    }
    ((a.0 * b.0 + a.1 * b.1) / d, (a.1 * b.0 - a.0 * b.1) / d)
}

/// Roots of a squarefree polynomial with numeric coefficients (low -> high) to about `bits`
/// binary digits, unordered.
pub fn simple_roots(c: &[Number], bits: usize, ctx: &Context) -> R<Vec<Number>> {
    if bits > ctx.limits.max_bits {
        return Err(SymError::NumberTooLarge {
            limit_bits: ctx.limits.max_bits,
        });
    }
    let n = c.len().saturating_sub(1);
    if n == 0 {
        return Ok(Vec::new());
    }
    let lead = c[n].clone();
    let Some(inv) = lead.recip() else {
        return Err(invalid("Leading coefficient is zero."));
    };
    let zeros = c.iter().take_while(|x| x.is_zero()).count();
    if zeros > 0 {
        let mut out = vec![Number::zero(); zeros];
        if zeros < n {
            out.extend(simple_roots(&c[zeros..], bits, ctx)?);
        }
        return Ok(out);
    }
    let m: Vec<Number> = c.iter().map(|x| x.mul(&inv)).collect();
    if n == 1 {
        return Ok(vec![m[0].neg()]);
    }
    // f64 Durand-Kerner start
    let mf: Vec<(f64, f64)> = m.iter().map(num_f64).collect();
    let rad = 1.0
        + mf.iter()
            .take(n)
            .map(|z| z.0.hypot(z.1))
            .fold(0.0, f64::max);
    let rad = if rad.is_finite() {
        rad.min(1e150)
    } else {
        1e150
    };
    let mut z: Vec<(f64, f64)> = (0..n)
        .map(|k| {
            let t = 2.0 * std::f64::consts::PI * k as f64 / n as f64 + 0.4;
            (rad * t.cos(), rad * t.sin())
        })
        .collect();
    let evalf = |x: (f64, f64)| {
        let mut acc = (1.0, 0.0);
        for k in (0..n).rev() {
            acc = cmul(acc, x);
            acc = (acc.0 + mf[k].0, acc.1 + mf[k].1);
        }
        acc
    };
    for _ in 0..800 {
        ctx.check_cancel()?;
        let mut moved = 0.0f64;
        for i in 0..n {
            let mut den = (1.0, 0.0);
            for j in 0..n {
                if i != j {
                    den = cmul(den, (z[i].0 - z[j].0, z[i].1 - z[j].1));
                }
            }
            let d = cdiv(evalf(z[i]), den);
            if d.0.is_finite() && d.1.is_finite() {
                z[i] = (z[i].0 - d.0, z[i].1 - d.1);
                moved = moved.max(d.0.hypot(d.1) / (1.0 + z[i].0.hypot(z[i].1)));
            }
        }
        if moved < 1e-15 {
            break;
        }
    }
    // exact polish on the 2^-bits grid
    let mut w: Vec<Number> = z
        .iter()
        .map(|&(a, b)| Number::new(rbig_f64(a), rbig_f64(b)))
        .collect();
    let peval = |x: &Number| {
        let mut acc = Number::one();
        for k in (0..n).rev() {
            acc = round_rel(&acc.mul(x).add(&m[k]), bits + 16);
        }
        acc
    };
    let mut converged = false;
    for _ in 0..200 {
        ctx.check_cancel()?;
        let mut done = true;
        for i in 0..n {
            let mut den = Number::one();
            for j in 0..n {
                if i != j {
                    den = round_rel(&den.mul(&w[i].sub(&w[j])), bits + 16);
                }
            }
            let Some(d) = peval(&w[i]).checked_div(&den) else {
                done = false;
                continue;
            };
            let d = round_rel(&d, bits + 16);
            let next = round_rel(&w[i].sub(&d), bits + 16);
            if !(tiny_rel(&d.re, &next, bits + 4) && tiny_rel(&d.im, &next, bits + 4)) {
                done = false;
            }
            w[i] = next;
        }
        if done {
            converged = true;
            break;
        }
    }
    if !converged {
        return Err(invalid(
            "Numeric root iteration did not converge for this polynomial.",
        ));
    }
    Ok(w)
}

fn poly_trim(p: &mut Vec<Number>) {
    while p.last().is_some_and(Number::is_zero) {
        p.pop();
    }
}

fn poly_monic(mut p: Vec<Number>) -> Vec<Number> {
    poly_trim(&mut p);
    if let Some(inv) = p.last().and_then(Number::recip) {
        for x in &mut p {
            *x = x.mul(&inv);
        }
    }
    p
}

fn poly_deriv(p: &[Number]) -> Vec<Number> {
    if p.len() <= 1 {
        return Vec::new();
    }
    let mut d: Vec<Number> = p
        .iter()
        .enumerate()
        .skip(1)
        .map(|(k, x)| x.mul(&Number::int(k as i64)))
        .collect();
    poly_trim(&mut d);
    d
}

fn poly_divrem(a: &[Number], b: &[Number], ctx: &Context) -> R<(Vec<Number>, Vec<Number>)> {
    let mut r = a.to_vec();
    poly_trim(&mut r);
    let mut bv = b.to_vec();
    poly_trim(&mut bv);
    let Some(lead_inv) = bv.last().and_then(Number::recip) else {
        return Err(invalid("Division by zero polynomial."));
    };
    let db = bv.len() - 1;
    if r.len() <= db {
        return Ok((Vec::new(), r));
    }
    let mut q = vec![Number::zero(); r.len() - db];
    while r.len() > db {
        ctx.check_cancel()?;
        let shift = r.len() - 1 - db;
        let coef = r.last().unwrap().mul(&lead_inv);
        q[shift] = coef.clone();
        for (i, bi) in bv.iter().enumerate() {
            r[shift + i] = r[shift + i].sub(&coef.mul(bi));
        }
        poly_trim(&mut r);
    }
    poly_trim(&mut q);
    Ok((q, r))
}

fn poly_gcd(a: &[Number], b: &[Number], ctx: &Context) -> R<Vec<Number>> {
    let mut u = poly_monic(a.to_vec());
    let mut v = poly_monic(b.to_vec());
    while !v.is_empty() {
        ctx.check_cancel()?;
        let (_, r) = poly_divrem(&u, &v, ctx)?;
        u = v;
        v = poly_monic(r);
    }
    Ok(u)
}

/// Squarefree decomposition of a polynomial over Q(i): `(f_i, i)` with `f = c * prod f_i^i`.
fn sqf_complex(c: &[Number], ctx: &Context) -> R<Vec<(Vec<Number>, usize)>> {
    let f = poly_monic(c.to_vec());
    if f.len() <= 1 {
        return Ok(Vec::new());
    }
    let df = poly_deriv(&f);
    let mut g = poly_gcd(&f, &df, ctx)?;
    let (mut w, _) = poly_divrem(&f, &g, ctx)?;
    w = poly_monic(w);
    let mut out = Vec::new();
    let mut mult = 1usize;
    while w.len() > 1 {
        ctx.check_cancel()?;
        let y = poly_gcd(&w, &g, ctx)?;
        let (z, _) = poly_divrem(&w, &y, ctx)?;
        let z = poly_monic(z);
        if z.len() > 1 {
            out.push((z, mult));
        }
        w = y;
        let (ng, _) = poly_divrem(&g, &w, ctx)?;
        g = poly_monic(ng);
        mult += 1;
    }
    Ok(out)
}

/// Numeric roots with multiplicity of a polynomial with numeric coefficients, in `CRootOf`
/// order. Both real and complex-coefficient polynomials go through squarefree decomposition first.
pub fn sorted_roots(c: &[Number], bits: usize, ctx: &Context) -> R<Vec<Number>> {
    let mut end = c.len();
    while end > 0 && c[end - 1].is_zero() {
        end -= 1;
    }
    if end.saturating_sub(1) > MAX_ROOT_DEGREE {
        return Err(invalid(
            "Polynomial degree is too large for numeric root finding.",
        ));
    }
    let c = &c[..end];
    let mut parts: Vec<(Vec<Number>, usize)> = Vec::new();
    let real: Option<Vec<RBig>> = c
        .iter()
        .map(|n| (n.im == RBig::ZERO).then(|| n.re.clone()))
        .collect();
    match real {
        Some(rc) => {
            let sq = crate::integrate_rat::dsqf(&rc, ctx)?;
            for (i, f) in sq.iter().enumerate() {
                if f.len() > 1 {
                    parts.push((f.iter().map(|r| Number::real(r.clone())).collect(), i + 1));
                }
            }
        }
        None => parts.extend(sqf_complex(c, ctx)?),
    }
    let mut all: Vec<Number> = Vec::new();
    let is_real_poly = c.iter().all(|n| n.im == RBig::ZERO);
    for (f, m) in &parts {
        for r in simple_roots(f, bits, ctx)? {
            let r = if is_real_poly && tiny_rel(&r.im, &r, bits / 2) {
                round_rel(&Number::real(r.re.clone()), bits)
            } else {
                round_rel(&r, bits)
            };
            for _ in 0..*m {
                all.push(r.clone());
            }
        }
    }
    let tol = bits / 2;
    all.sort_by(|a, b| root_order(a, b, tol));
    Ok(all)
}

/// `CRootOf` order: real roots ascending, then by real part, then imaginary part.
fn root_order(a: &Number, b: &Number, tol: usize) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let ar = a.im == RBig::ZERO;
    let br = b.im == RBig::ZERO;
    match (ar, br) {
        (true, false) => return Ordering::Less,
        (false, true) => return Ordering::Greater,
        _ => {}
    }
    let dre = &a.re - &b.re;
    if !(tiny_rel(&dre, a, tol) && tiny_rel(&dre, b, tol)) {
        return a.re.cmp(&b.re);
    }
    a.im.cmp(&b.im)
}

/// Bits for `d` decimal digits plus guard.
pub fn bits_for_digits(d: u32) -> usize {
    (d as usize + 12) * 10 / 3 + 32
}

/// Numeric value of a root object at `bits`; `None` when p has symbolic coefficients.
pub fn root_value(e: &Expr, bits: usize, ctx: &Context) -> R<Option<Number>> {
    let Some((p, z, k)) = as_root(e) else {
        return Ok(None);
    };
    let Some(c) = coeffs_in(p, &z, ctx)? else {
        return Ok(None);
    };
    if c.len() > MAX_ROOT_DEGREE + 1 {
        return Ok(None);
    }
    if c.iter().any(|x| !crate::assume::symbols(x).is_empty()) {
        return Ok(None);
    }
    let coeff_digits = ((bits * 3 / 10) as u32 + 20).min(crate::float::max_digits(&ctx.limits));
    let mut nc: Vec<Number> = Vec::with_capacity(c.len());
    for x in &c {
        if let Some(n) = x.as_number().filter(|n| n.float.is_none()) {
            nc.push(n.clone());
        } else {
            let v = crate::float::vpa_expr(x, coeff_digits, ctx)?;
            match v.as_number() {
                Some(n) => nc.push(Number::new(n.re.clone(), n.im.clone())),
                None => return Ok(None),
            }
        }
    }
    while nc.len() > 1 && nc.last().is_some_and(Number::is_zero) {
        nc.pop();
    }
    if nc.len() < 2 {
        return Ok(None);
    }
    let roots = sorted_roots(&nc, bits, ctx)?;
    Ok(k.checked_sub(1).and_then(|i| roots.get(i)).cloned())
}

/// Exact roots (with multiplicity, `CRootOf` order) when p factors over Q into pieces of
/// degree <= 2; else `None`.
pub fn exact_roots(p: &Expr, z: &str, ctx: &Context) -> R<Option<Vec<Expr>>> {
    let lim = &ctx.limits;
    if has_other_symbols(p, z) {
        return Ok(None);
    }
    let names = [z.to_string()];
    let fs = crate::factor::factor_expr(p, Some(&names), ctx)?;
    let mut out: Vec<Expr> = Vec::new();
    for f in &fs {
        let (base, mult) = match f.node() {
            Node::Pow(b, e) => match e.as_number().and_then(|n| n.to_ibig()) {
                Some(n) => (b.clone(), usize::try_from(&n).unwrap_or(1)),
                None => (f.clone(), 1),
            },
            _ => (f.clone(), 1),
        };
        if !has_sym(&base, z) {
            continue;
        }
        let Some(c) = coeffs_in(&base, z, ctx)? else {
            return Ok(None);
        };
        let rs = match c.len() {
            2 => vec![crate::expr::neg(&try_div(&c[0], &c[1], lim)?)],
            3 => quadratic_roots(&c[2], &c[1], &c[0], ctx)?,
            _ => return Ok(None),
        };
        for r in rs {
            for _ in 0..mult {
                out.push(r.clone());
            }
        }
    }
    let mut keyed: Vec<(Number, Expr)> = Vec::new();
    for r in out {
        let (a, b) = convert::to_complex(&r, lim)?;
        let key = Number::new(rbig_f64(a), rbig_f64(if b.abs() < 1e-12 { 0.0 } else { b }));
        keyed.push((key, r));
    }
    keyed.sort_by(|a, b| root_order(&a.0, &b.0, 30));
    Ok(Some(keyed.into_iter().map(|(_, r)| r).collect()))
}

fn has_other_symbols(e: &Expr, z: &str) -> bool {
    let mut stack = vec![e.clone()];
    while let Some(x) = stack.pop() {
        match x.node() {
            Node::Sym(n) if &**n != z => return true,
            n => stack.extend(n.children().cloned()),
        }
    }
    false
}

/// A square root of `d` with squared factors taken out: sqrt(-4*a^2) -> 2*a*1i. Only used where
/// both signs are returned, so the branch does not matter.
fn sqrt_pull_squares(d: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let half = Expr::rational(1, 2);
    if d.as_number().is_some() {
        return try_pow(d, &half, lim);
    }
    let fs = crate::factor::factor_expr(d, None, ctx)?;
    let mut uniq: Vec<(Expr, usize)> = Vec::new();
    for f in fs {
        let (b, m) = match f.node() {
            Node::Pow(b, e) => match e.as_number().and_then(|n| n.to_ibig()) {
                Some(n) if n > IBig::ZERO => (b.clone(), usize::try_from(&n).unwrap_or(1)),
                _ => (f.clone(), 1),
            },
            _ => (f.clone(), 1),
        };
        match uniq.iter_mut().find(|(u, _)| *u == b) {
            Some(u) => u.1 += m,
            None => uniq.push((b, m)),
        }
    }
    let mut outside = Vec::new();
    let mut inside = Vec::new();
    for (b, m) in uniq {
        if m / 2 > 0 {
            outside.push(try_pow(&b, &Expr::int((m / 2) as i64), lim)?);
        }
        if m % 2 == 1 {
            inside.push(b);
        }
    }
    let rest = crate::expr::try_mul_all(&inside, lim)?;
    let out = crate::expr::try_mul_all(&outside, lim)?;
    try_mul(&out, &try_pow(&rest, &half, lim)?, lim)
}

/// Roots of a*x^2 + b*x + c: (-b - sqrt(D))/(2a), (-b + sqrt(D))/(2a).
pub fn quadratic_roots(a: &Expr, b: &Expr, c: &Expr, ctx: &Context) -> R<Vec<Expr>> {
    let lim = &ctx.limits;
    let disc = try_sub(
        &try_pow(b, &Expr::int(2), lim)?,
        &try_mul(&Expr::int(4), &try_mul(a, c, lim)?, lim)?,
        lim,
    )?;
    let disc = crate::poly::simplify_fraction(&disc, true, ctx)?;
    let s = sqrt_pull_squares(&disc, ctx)?;
    let two_a = try_mul(&Expr::int(2), a, lim)?;
    let mb = crate::expr::neg(b);
    Ok(vec![
        try_div(&try_sub(&mb, &s, lim)?, &two_a, lim)?,
        try_div(&try_add(&mb, &s, lim)?, &two_a, lim)?,
    ])
}

// ---------------------------------------------------------------- hooks for funcs::call

fn map_roots(
    a: &SymArray,
    ctx: &Context,
    f: &dyn Fn(&Expr, &Context) -> R<Option<Expr>>,
) -> R<Option<SymArray>> {
    let mut changed = false;
    let mut out = Vec::with_capacity(a.numel());
    for e in a.data.iter() {
        let rs = root_objects(e);
        if rs.is_empty() {
            out.push(e.clone());
            continue;
        }
        let mut pairs = Vec::new();
        for r in rs {
            if let Some(v) = f(&r, ctx)? {
                pairs.push((r, v));
            }
        }
        if pairs.is_empty() {
            out.push(e.clone());
            continue;
        }
        changed = true;
        out.push(crate::subs::subs_map(e, &pairs)?);
    }
    if !changed {
        return Ok(None);
    }
    Ok(Some(SymArray::from_vec(out, &a.dims)?))
}

/// Arguments of `vpa`, `double`, `simplify`, `expand` with root objects replaced by numeric
/// (vpa, double) or exact (simplify, expand; p factors to degree <= 2) values. `None` = no
/// change.
pub fn prepare_args(name: &str, args: &[Arg], ctx: &Context) -> R<Option<Vec<Arg>>> {
    let Some(Arg::Sym(a)) = args.first() else {
        return Ok(None);
    };
    if name == "vpa" && args.len() > 2 {
        return Ok(None);
    }
    let digits = match (name, args.get(1)) {
        ("vpa", Some(d)) => crate::float::digits_arg(d, &ctx.limits)?,
        ("vpa", None) => crate::float::check_digits(ctx.digits as f64, &ctx.limits)?,
        _ => 20,
    };
    let bits = bits_for_digits(digits);
    let new = match name {
        "vpa" | "double" => map_roots(a, ctx, &|r, c| Ok(root_value(r, bits, c)?.map(Expr::num)))?,
        "simplify" | "expand" => map_roots(a, ctx, &|r, c| {
            let Some((p, z, k)) = as_root(r) else {
                return Ok(None);
            };
            Ok(exact_roots(p, &z, c)?
                .and_then(|v| k.checked_sub(1).and_then(|i| v.get(i).cloned())))
        })?,
        _ => None,
    };
    Ok(new.map(|s| {
        let mut v = args.to_vec();
        v[0] = Arg::Sym(s);
        v
    }))
}
