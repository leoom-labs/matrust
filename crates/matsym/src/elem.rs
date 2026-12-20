//! Elementary functions with SymPy-like automatic evaluation (c3): exact values at table points,
//! parity, exp/log rules, rounding, factorial/gamma, comparisons. Anything else stays unevaluated.
//! Every entry point works on one element; `funcs.rs` maps them over `SymArray`.

use std::cmp::Ordering;
use std::sync::Arc;

use dashu_int::IBig;
use dashu_int::ops::UnsignedAbs;
use dashu_ratio::RBig;

use crate::array::{self, SymArray};
use crate::convert;
use crate::eval::Context;
use crate::expr::{
    Const, Expr, Func, Node, try_add, try_div, try_mul, try_mul_all, try_pow, try_sub,
};
use crate::num::Number;
use crate::{Limits, SymError};

type R = Result<Expr, SymError>;

fn fun(f: Func, x: &Expr) -> Expr {
    Expr::func(f, vec![x.clone()])
}

fn named(name: &str, args: Vec<Expr>) -> Expr {
    Expr::func(Func::Named(Arc::from(name)), args)
}

fn rat(p: i64, q: i64) -> Expr {
    Expr::rational(p, q)
}

fn sqrt_int(n: i64, lim: &Limits) -> R {
    try_pow(&Expr::int(n), &rat(1, 2), lim)
}

fn negate(x: &Expr, lim: &Limits) -> R {
    if let Node::Add(v) = x.node() {
        let mut acc = Expr::int(0);
        for t in v {
            acc = try_add(&acc, &try_mul(&Expr::int(-1), t, lim)?, lim)?;
        }
        return Ok(acc);
    }
    try_mul(&Expr::int(-1), x, lim)
}

fn real_num(x: &Expr) -> Option<&RBig> {
    x.as_number().filter(|n| n.is_real()).map(|n| &n.re)
}

/// SymPy `could_extract_minus_sign` for the cases stage 1 needs: a negative real number or a
/// product whose leading numeric coefficient is negative real; a sum whose terms all are.
pub fn could_extract_minus(x: &Expr) -> bool {
    match x.node() {
        Node::Num(n) => n.is_real() && n.is_negative(),
        Node::Const(Const::Inf) => false,
        Node::Mul(v) => v
            .first()
            .and_then(Expr::as_number)
            .is_some_and(|n| n.is_real() && n.is_negative()),
        Node::Add(v) => v.iter().all(could_extract_minus),
        _ => false,
    }
}

/// `c` when `x == c*pi` for a real rational `c` (0 counts as `0*pi`).
fn pi_coeff(x: &Expr) -> Option<RBig> {
    match x.node() {
        Node::Num(n) if n.is_zero() => Some(RBig::ZERO),
        Node::Const(Const::Pi) => Some(RBig::ONE),
        Node::Mul(v) if v.len() == 2 && v[1].is_const(Const::Pi) => real_num(&v[0]).cloned(),
        _ => None,
    }
}

/// `c` when `x == c*pi*1i` for a real rational `c`.
fn pi_i_coeff(x: &Expr) -> Option<RBig> {
    if let Node::Mul(v) = x.node()
        && v.len() == 2
        && v[1].is_const(Const::Pi)
        && let Some(n) = v[0].as_number()
        && n.re == RBig::ZERO
    {
        return Some(n.im.clone());
    }
    None
}

/// `sin(k*pi/12)` for `k` in 0..24.
fn sin_twelfths(k: i64, lim: &Limits) -> R {
    let k = k.rem_euclid(24);
    if k >= 12 {
        return negate(&sin_twelfths(k - 12, lim)?, lim);
    }
    let k = if k > 6 { 12 - k } else { k };
    let s6 = sqrt_int(6, lim)?;
    let s2 = sqrt_int(2, lim)?;
    Ok(match k {
        0 => Expr::int(0),
        1 => try_div(&try_sub(&s6, &s2, lim)?, &Expr::int(4), lim)?,
        2 => rat(1, 2),
        3 => try_div(&s2, &Expr::int(2), lim)?,
        4 => try_div(&sqrt_int(3, lim)?, &Expr::int(2), lim)?,
        5 => try_div(&try_add(&s6, &s2, lim)?, &Expr::int(4), lim)?,
        _ => Expr::int(1),
    })
}

/// Exact `(sin, cos)` of `c*pi` when the reduced denominator divides 12.
fn sin_cos_pi(c: &RBig, lim: &Limits) -> Result<Option<(Expr, Expr)>, SymError> {
    let twelve = RBig::from(12);
    let t = c * &twelve;
    if t.denominator() != &dashu_int::UBig::ONE {
        return Ok(None);
    }
    // Periodicity first: k mod 24.
    let k = t.numerator() % IBig::from(24);
    let Ok(k) = i64::try_from(&k) else {
        return Ok(None);
    };
    Ok(Some((sin_twelfths(k, lim)?, sin_twelfths(k + 6, lim)?)))
}

/// `tan(k*pi/12)` for odd `k` as `+-(2 -+ 3^(1/2))` (SymPy's form), else `None`.
fn tan_odd_twelfths(c: &RBig, lim: &Limits) -> Result<Option<Expr>, SymError> {
    let t = c * RBig::from(12);
    if t.denominator() != &dashu_int::UBig::ONE {
        return Ok(None);
    }
    let Ok(k) = i64::try_from(&(t.numerator() % IBig::from(12))) else {
        return Ok(None);
    };
    let s3 = sqrt_int(3, lim)?;
    let two = Expr::int(2);
    Ok(match k.rem_euclid(12) {
        1 => Some(try_sub(&two, &s3, lim)?),
        5 => Some(try_add(&two, &s3, lim)?),
        7 => Some(negate(&try_add(&two, &s3, lim)?, lim)?),
        11 => Some(negate(&try_sub(&two, &s3, lim)?, lim)?),
        _ => None,
    })
}

fn odd(
    f: Func,
    x: &Expr,
    lim: &Limits,
    eval: impl Fn(&Expr) -> Result<Option<Expr>, SymError>,
) -> R {
    if could_extract_minus(x) {
        let nx = negate(x, lim)?;
        let v = eval(&nx)?.unwrap_or_else(|| fun(f, &nx));
        return negate(&v, lim);
    }
    Ok(eval(x)?.unwrap_or_else(|| fun(f, x)))
}

fn even(
    f: Func,
    x: &Expr,
    lim: &Limits,
    eval: impl Fn(&Expr) -> Result<Option<Expr>, SymError>,
) -> R {
    let x = if could_extract_minus(x) {
        negate(x, lim)?
    } else {
        x.clone()
    };
    Ok(eval(&x)?.unwrap_or_else(|| fun(f, &x)))
}

/// Trig function of `x`: table values at rational multiples of pi, Inf/NaN -> NaN, parity.
pub fn trig(f: Func, x: &Expr, lim: &Limits) -> R {
    // c7: a function of a vpa float evaluates at the float's precision.
    if let Some(v) = crate::float::apply_float(&f, x, lim)? {
        return Ok(v);
    }
    let eval = |x: &Expr| -> Result<Option<Expr>, SymError> {
        if x.is_nan() || x.inf_sign().is_some() {
            return Ok(Some(Expr::nan()));
        }
        let Some(c) = pi_coeff(x) else {
            return Ok(None);
        };
        let Some((s, co)) = sin_cos_pi(&c, lim)? else {
            return Ok(None);
        };
        let one = Expr::int(1);
        Ok(Some(match f {
            Func::Sin => s,
            Func::Cos => co,
            Func::Tan => match tan_odd_twelfths(&c, lim)? {
                Some(t) => t,
                None => try_div(&s, &co, lim)?,
            },
            Func::Cot => match tan_odd_twelfths(&(RBig::ONE / RBig::from(2) - &c), lim)? {
                Some(t) => t,
                None => try_div(&co, &s, lim)?,
            },
            Func::Sec => try_div(&one, &co, lim)?,
            _ => try_div(&one, &s, lim)?,
        }))
    };
    match f {
        Func::Cos | Func::Sec => even(f.clone(), x, lim, eval),
        _ => odd(f.clone(), x, lim, eval),
    }
}

/// `asin` table on `[0, 1]`: value -> multiple of pi.
fn asin_table(x: &Expr, lim: &Limits) -> Result<Option<Expr>, SymError> {
    let pi = Expr::pi();
    let cands = [
        (Expr::int(0), rat(0, 1)),
        (rat(1, 2), rat(1, 6)),
        (try_div(&sqrt_int(2, lim)?, &Expr::int(2), lim)?, rat(1, 4)),
        (try_div(&sqrt_int(3, lim)?, &Expr::int(2), lim)?, rat(1, 3)),
        (Expr::int(1), rat(1, 2)),
        (sin_twelfths(1, lim)?, rat(1, 12)),
        (sin_twelfths(5, lim)?, rat(5, 12)),
    ];
    for (v, c) in cands {
        if &v == x {
            return Ok(Some(try_mul(&c, &pi, lim)?));
        }
    }
    Ok(None)
}

/// `atan` table on `[0, Inf]`.
fn atan_table(x: &Expr, lim: &Limits) -> Result<Option<Expr>, SymError> {
    if x.inf_sign() == Some(1) {
        return Ok(Some(try_div(&Expr::pi(), &Expr::int(2), lim)?));
    }
    let s3 = sqrt_int(3, lim)?;
    let cands = [
        (Expr::int(0), rat(0, 1)),
        (Expr::int(1), rat(1, 4)),
        (s3.clone(), rat(1, 3)),
        (try_div(&Expr::int(1), &s3, lim)?, rat(1, 6)),
        (try_sub(&Expr::int(2), &s3, lim)?, rat(1, 12)),
        (try_add(&Expr::int(2), &s3, lim)?, rat(5, 12)),
    ];
    for (v, c) in cands {
        if &v == x {
            return Ok(Some(try_mul(&c, &Expr::pi(), lim)?));
        }
    }
    Ok(None)
}

fn half_pi(lim: &Limits) -> R {
    try_div(&Expr::pi(), &Expr::int(2), lim)
}

/// Inverse trig: table values, odd rules (asin, atan, acot, acsc), `acos(-x) = pi - acos(x)`.
pub fn inv_trig(f: Func, x: &Expr, lim: &Limits) -> R {
    // c7: a function of a vpa float evaluates at the float's precision.
    if let Some(v) = crate::float::apply_float(&f, x, lim)? {
        return Ok(v);
    }
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    let recip = |x: &Expr| try_div(&Expr::int(1), x, lim);
    match f {
        Func::Asin => odd(f, x, lim, |x| asin_table(x, lim)),
        Func::Acsc => odd(f, x, lim, |x| {
            if x.is_zero() {
                return Ok(None);
            }
            asin_table(&recip(x)?, lim)
        }),
        Func::Atan => odd(f, x, lim, |x| atan_table(x, lim)),
        Func::Acot => odd(f, x, lim, |x| {
            if x.is_zero() {
                return Ok(Some(half_pi(lim)?));
            }
            if x.inf_sign() == Some(1) {
                return Ok(Some(Expr::int(0)));
            }
            atan_table(&recip(x)?, lim)
        }),
        _ => {
            // acos / asec: acos(y) = pi/2 - asin(y), y = x or 1/x.
            let y = if f == Func::Asec {
                if x.is_zero() {
                    return Ok(fun(f, x));
                }
                recip(x)?
            } else {
                x.clone()
            };
            let neg = could_extract_minus(&y);
            let ay = if neg { negate(&y, lim)? } else { y.clone() };
            match asin_table(&ay, lim)? {
                Some(a) => {
                    let a = if neg { negate(&a, lim)? } else { a };
                    try_sub(&half_pi(lim)?, &a, lim)
                }
                None if could_extract_minus(x) => {
                    try_sub(&Expr::pi(), &fun(f, &negate(x, lim)?), lim)
                }
                None => Ok(fun(f, x)),
            }
        }
    }
}

/// Hyperbolic and inverse hyperbolic functions: values at 0 (and 1 for acosh/asech), parity.
pub fn hyp(f: Func, x: &Expr, lim: &Limits) -> R {
    // c7: a function of a vpa float evaluates at the float's precision.
    if let Some(v) = crate::float::apply_float(&f, x, lim)? {
        return Ok(v);
    }
    let eval = |x: &Expr| -> Result<Option<Expr>, SymError> {
        if x.is_nan() {
            return Ok(Some(Expr::nan()));
        }
        Ok(match f {
            Func::Sinh | Func::Tanh | Func::Asinh | Func::Atanh if x.is_zero() => {
                Some(Expr::int(0))
            }
            Func::Cosh | Func::Sech if x.is_zero() => Some(Expr::int(1)),
            Func::Acosh | Func::Asech if x.is_one() => Some(Expr::int(0)),
            // Poles at 0 give Inf like MATLAB doubles; branch values at 0 as SymPy.
            Func::Coth | Func::Csch | Func::Asech | Func::Acsch if x.is_zero() => Some(Expr::inf()),
            Func::Acosh | Func::Acoth if x.is_zero() => Some(try_div(
                &try_mul(&Expr::pi(), &Expr::i(), lim)?,
                &Expr::int(2),
                lim,
            )?),
            _ => None,
        })
    };
    match f {
        Func::Cosh | Func::Sech => even(f.clone(), x, lim, eval),
        Func::Acosh | Func::Asech => Ok(eval(x)?.unwrap_or_else(|| fun(f, x))),
        _ => odd(f.clone(), x, lim, eval),
    }
}

/// `exp(x)`: 0, 1, +-Inf, `exp(log(y)) = y`, `exp(k*pi*1i)` for half-integer `k`.
pub fn exp(x: &Expr, lim: &Limits) -> R {
    // c7: a function of a vpa float evaluates at the float's precision.
    if let Some(v) = crate::float::apply_float(&Func::Exp, x, lim)? {
        return Ok(v);
    }
    if x.is_zero() {
        return Ok(Expr::int(1));
    }
    if x.is_one() {
        return Ok(Expr::e());
    }
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    match x.inf_sign() {
        Some(1) => return Ok(Expr::inf()),
        Some(-1) => return Ok(Expr::int(0)),
        _ => {}
    }
    if let Node::Fn(Func::Log, a) = x.node()
        && a.len() == 1
    {
        return Ok(a[0].clone());
    }
    if let Some(c) = pi_i_coeff(x)
        && (&c * RBig::from(2)).denominator() == &dashu_int::UBig::ONE
        && let Some((s, co)) = sin_cos_pi(&c, lim)?
    {
        return try_add(&co, &try_mul(&s, &Expr::i(), lim)?, lim);
    }
    Ok(fun(Func::Exp, x))
}

/// `log(x)`: 1, e, 0, Inf, -1, i, negative reals, `log(1/n) = -log(n)`.
pub fn log(x: &Expr, lim: &Limits) -> R {
    // c7: a function of a vpa float evaluates at the float's precision.
    if let Some(v) = crate::float::apply_float(&Func::Log, x, lim)? {
        return Ok(v);
    }
    if x.is_one() {
        return Ok(Expr::int(0));
    }
    if x.is_const(Const::E) {
        return Ok(Expr::int(1));
    }
    if x.is_zero() {
        return Ok(Expr::neg_inf());
    }
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if x.inf_sign() == Some(1) {
        return Ok(Expr::inf());
    }
    let pi_i = try_mul(&Expr::pi(), &Expr::i(), lim)?;
    if let Some(n) = x.as_number() {
        if n.re == RBig::ZERO {
            // log(b*i) = log(|b|) +- pi*i/2.
            let half = try_div(&pi_i, &Expr::int(2), lim)?;
            let b = Expr::num(Number::real(n.im.clone()));
            let (mag, sgn) = if n.im < RBig::ZERO {
                (negate(&b, lim)?, -1)
            } else {
                (b, 1)
            };
            return try_add(
                &log(&mag, lim)?,
                &try_mul(&Expr::int(sgn), &half, lim)?,
                lim,
            );
        }
        if n.is_real() {
            if n.is_negative() {
                let m = Expr::num(n.neg());
                return try_add(&log(&m, lim)?, &pi_i, lim);
            }
            if n.re.numerator() == &IBig::ONE && n.re.denominator() != &dashu_int::UBig::ONE {
                let d = Expr::num(Number::from_ibig(IBig::from(n.re.denominator().clone())));
                return negate(&fun(Func::Log, &d), lim);
            }
        }
    }
    Ok(fun(Func::Log, x))
}

/// Exact integer `k` with `x == b^k` for a positive rational `x` and integer base `b >= 2`.
fn exact_log(x: &Number, b: u32) -> Option<i64> {
    if !x.is_real() || x.re <= RBig::ZERO {
        return None;
    }
    let (num, den) = (
        x.re.numerator().clone(),
        IBig::from(x.re.denominator().clone()),
    );
    let (mut m, sign) = if den == IBig::ONE {
        (num, 1)
    } else if num == IBig::ONE {
        (den, -1)
    } else {
        return None;
    };
    let b = IBig::from(b);
    let mut k = 0i64;
    while m > IBig::ONE {
        if &m % &b != IBig::ZERO {
            return None;
        }
        m /= &b;
        k += 1;
    }
    Some(sign * k)
}

/// `log2`/`log10`: exact powers give integers, else `log(x)/log(b)`.
pub fn log_base(x: &Expr, b: u32, lim: &Limits) -> R {
    if let Some(k) = x.as_number().and_then(|n| exact_log(n, b)) {
        return Ok(Expr::int(k));
    }
    try_div(&log(x, lim)?, &log(&Expr::int(i64::from(b)), lim)?, lim)
}

/// `nthroot(x, n)`: real root for odd `n` and negative real `x`.
pub fn nthroot(x: &Expr, n: &Expr, lim: &Limits) -> R {
    let Some(k) = n.as_number().filter(|v| v.is_integer() && !v.is_zero()) else {
        return Err(SymError::Invalid(
            "Second argument must be a nonzero integer.".into(),
        ));
    };
    if x.as_number().is_none() && !x.is_nan() && x.inf_sign().is_none() {
        // Real-root semantics differ from x^(1/n) for negative x: keep the call.
        return Ok(named("nthroot", vec![x.clone(), n.clone()]));
    }
    let k_odd = k.re.numerator() % IBig::from(2) != IBig::ZERO;
    let e = try_div(&Expr::int(1), n, lim)?;
    if real_num(x).is_some_and(|r| r < &RBig::ZERO) {
        if !k_odd {
            return Err(SymError::Invalid(
                "If X is negative, N must be an odd integer.".into(),
            ));
        }
        return negate(&try_pow(&negate(x, lim)?, &e, lim)?, lim);
    }
    try_pow(x, &e, lim)
}

fn is_real_const(x: &Expr) -> bool {
    matches!(x.node(), Node::Const(Const::Pi | Const::E | Const::Inf))
}

/// `abs(x)`: numbers exactly (complex through the square root), real constants, `abs(-x) = abs(x)`,
/// `abs(c*x) = |c|*abs(x)` for a real number `c`.
pub fn abs(x: &Expr, lim: &Limits) -> R {
    // c7: a function of a vpa float evaluates at the float's precision.
    if let Some(v) = crate::float::apply_float(&Func::Abs, x, lim)? {
        return Ok(v);
    }
    if let Some(n) = x.as_number() {
        if n.is_real() {
            return Ok(Expr::num(Number::real(if n.is_negative() {
                -n.re.clone()
            } else {
                n.re.clone()
            })));
        }
        let sq = Number::real(&n.re * &n.re + &n.im * &n.im);
        return try_pow(&Expr::num(sq), &rat(1, 2), lim);
    }
    if x.inf_sign().is_some() {
        return Ok(Expr::inf());
    }
    if is_real_const(x) || x.is_nan() {
        return Ok(x.clone());
    }
    if let Node::Fn(Func::Abs, _) = x.node() {
        return Ok(x.clone());
    }
    if let Node::Mul(v) = x.node()
        && let Some(c) = v.first().and_then(Expr::as_number)
        && c.is_real()
    {
        // The rest is the remaining factors (dividing by a rounded float coefficient would leave
        // a residual like 1-10^-42 and recurse without end).
        let rest = try_mul_all(&v[1..], lim)?;
        let ac = Expr::num(Number {
            re: if c.is_negative() {
                -c.re.clone()
            } else {
                c.re.clone()
            },
            im: RBig::ZERO,
            float: c.float,
        });
        return try_mul(&ac, &abs(&rest, lim)?, lim);
    }
    if could_extract_minus(x) {
        return Ok(fun(Func::Abs, &negate(x, lim)?));
    }
    Ok(fun(Func::Abs, x))
}

/// `sign(x)`: numbers (`z/abs(z)` for complex), real constants, `sign(-x) = -sign(x)`.
pub fn sign(x: &Expr, lim: &Limits) -> R {
    if let Some(n) = x.as_number() {
        if n.is_real() {
            return Ok(Expr::int(i64::from(n.sign().unwrap_or(0))));
        }
        return try_div(x, &abs(x, lim)?, lim);
    }
    if let Some(s) = x.inf_sign() {
        return Ok(Expr::int(i64::from(s)));
    }
    if is_real_const(x) {
        return Ok(Expr::int(1));
    }
    if x.is_nan() {
        return Ok(Expr::nan());
    }
    if could_extract_minus(x) {
        return negate(&fun(Func::Sign, &negate(x, lim)?), lim);
    }
    Ok(fun(Func::Sign, x))
}

/// `real`/`imag`: numbers, real constants, sums distribute, real coefficients factor out.
pub fn re_im(imag: bool, x: &Expr, lim: &Limits) -> R {
    let f = if imag { Func::Imag } else { Func::Real };
    if let Some(n) = x.as_number() {
        // Keep the float tag: the stored parts carry hidden digits (`real(vpa(pi,5))`).
        return Ok(Expr::num(Number {
            re: if imag { n.im.clone() } else { n.re.clone() },
            im: RBig::ZERO,
            float: n.float,
        }));
    }
    if is_real_const(x) || x.inf_sign().is_some() {
        return Ok(if imag { Expr::int(0) } else { x.clone() });
    }
    if x.is_nan() {
        return Ok(x.clone());
    }
    match x.node() {
        Node::Add(v) => {
            let mut acc = Expr::int(0);
            for t in v {
                acc = try_add(&acc, &re_im(imag, t, lim)?, lim)?;
            }
            Ok(acc)
        }
        Node::Mul(v)
            if v.first()
                .and_then(Expr::as_number)
                .is_some_and(Number::is_real) =>
        {
            let rest = try_mul_all(&v[1..], lim)?;
            try_mul(&v[0], &re_im(imag, &rest, lim)?, lim)
        }
        Node::Mul(v)
            if v.first()
                .and_then(Expr::as_number)
                .is_some_and(|n| n.re == RBig::ZERO) =>
        {
            // (b*i)*rest: real = -b*imag(rest), imag = b*real(rest).
            let c = v[0].as_number();
            let b = Expr::num(Number {
                re: c.map(|n| n.im.clone()).unwrap_or_default(),
                im: RBig::ZERO,
                float: c.and_then(|n| n.float),
            });
            let rest = try_mul_all(&v[1..], lim)?;
            let part = re_im(!imag, &rest, lim)?;
            let r = try_mul(&b, &part, lim)?;
            if imag { Ok(r) } else { negate(&r, lim) }
        }
        _ => Ok(fun(f, x)),
    }
}

/// `atan2(y, x)` for real numbers and real constants where `atan(y/x)` is in the table.
pub fn atan2(y: &Expr, x: &Expr, lim: &Limits) -> R {
    let keep = || named("atan2", vec![y.clone(), x.clone()]);
    let (Some(sy), Some(sx)) = (real_sign(y, lim), real_sign(x, lim)) else {
        return Ok(keep());
    };
    if sx == 0 {
        return Ok(match sy {
            0 => Expr::int(0),
            s => try_mul(&Expr::int(i64::from(s)), &half_pi(lim)?, lim)?,
        });
    }
    let a = inv_trig(Func::Atan, &try_div(y, x, lim)?, lim)?;
    if matches!(a.node(), Node::Fn(Func::Atan, _)) || could_extract_minus_atan(&a) {
        return Ok(keep());
    }
    if sx > 0 {
        return Ok(a);
    }
    if sy >= 0 {
        try_add(&a, &Expr::pi(), lim)
    } else {
        try_sub(&a, &Expr::pi(), lim)
    }
}

fn could_extract_minus_atan(a: &Expr) -> bool {
    if let Node::Mul(v) = a.node() {
        return v
            .iter()
            .any(|f| matches!(f.node(), Node::Fn(Func::Atan, _)));
    }
    false
}

/// Sign of a real number or real constant expression (through f64 away from 0).
fn real_sign(x: &Expr, lim: &Limits) -> Option<i8> {
    if let Some(n) = x.as_number() {
        return n.sign();
    }
    if !array::is_constant_expr(x) {
        return None;
    }
    let (r, i) = convert::to_complex(x, lim).ok()?;
    if i != 0.0 || !r.is_finite() || r.abs() < 1e-9 {
        return None;
    }
    Some(if r > 0.0 { 1 } else { -1 })
}

/// `angle(z)`: `atan2(imag(z), real(z))` for numbers.
pub fn angle(x: &Expr, lim: &Limits) -> R {
    if let Some(n) = x.as_number() {
        let r = atan2(
            &Expr::num(Number::real(n.im.clone())),
            &Expr::num(Number::real(n.re.clone())),
            lim,
        )?;
        if !matches!(r.node(), Node::Fn(Func::Named(_), _)) {
            return Ok(r);
        }
    }
    if is_real_const(x) {
        return Ok(Expr::int(0));
    }
    Ok(named("angle", vec![x.clone()]))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Rounding {
    Floor,
    Ceil,
    Round,
    Fix,
}

fn round_rat(r: &RBig, m: Rounding) -> IBig {
    match m {
        Rounding::Floor => r.floor(),
        Rounding::Ceil => r.ceil(),
        Rounding::Fix => r.trunc(),
        Rounding::Round => {
            let half = RBig::from_parts(IBig::ONE, dashu_int::UBig::from(2u8));
            if r < &RBig::ZERO {
                -((-r) + &half).floor()
            } else {
                (r + &half).floor()
            }
        }
    }
}

/// floor/ceil/round/fix: exact rationals (complex parts separately); constants via f64 when at
/// least 1e-9 from an integer; Inf/NaN pass through; anything else stays.
pub fn rounding(m: Rounding, x: &Expr, lim: &Limits) -> R {
    let f = match m {
        Rounding::Floor => Func::Floor,
        Rounding::Ceil => Func::Ceil,
        Rounding::Round => Func::Round,
        Rounding::Fix => Func::Fix,
    };
    if let Some(n) = x.as_number() {
        return Ok(Expr::num(Number::new(
            RBig::from(round_rat(&n.re, m)),
            RBig::from(round_rat(&n.im, m)),
        )));
    }
    if x.is_nan() || x.inf_sign().is_some() {
        return Ok(x.clone());
    }
    if array::is_constant_expr(x)
        && let Ok((r, i)) = convert::to_complex(x, lim)
        && i == 0.0
        && r.is_finite()
        && r.abs() < 1e15
        && let Some(tol) = rounding_tolerance(x, lim)
        && (r - r.round()).abs() >= tol
        && (m != Rounding::Round || (r.abs().fract() - 0.5).abs() >= tol)
    {
        let v = match m {
            Rounding::Floor => r.floor(),
            Rounding::Ceil => r.ceil(),
            Rounding::Fix => r.trunc(),
            Rounding::Round => r.round(),
        };
        return Ok(Expr::int(v as i64));
    }
    Ok(fun(f, x))
}

/// How far the f64 value of a constant expression may be from the true value: a few ulps of the
/// largest subexpression magnitude per node (cancellation in big sums loses digits), never below
/// 1e-9. None when the expression is too large to bound cheaply or a subexpression is not finite.
fn rounding_tolerance(x: &Expr, lim: &Limits) -> Option<f64> {
    const MAX_NODES: usize = 256;
    let mut stack = vec![x.clone()];
    let (mut nodes, mut scale) = (0usize, 0f64);
    while let Some(e) = stack.pop() {
        nodes += 1;
        if nodes > MAX_NODES {
            return None;
        }
        let (re, im) = convert::to_complex(&e, lim).ok()?;
        let mag = re.hypot(im);
        if !mag.is_finite() {
            return None;
        }
        scale = scale.max(mag);
        stack.extend(e.node().children().cloned());
    }
    Some((scale * nodes as f64 * 16.0 * f64::EPSILON).max(1e-9))
}

/// `mod(a, b)` / `rem(a, b)` for real rationals; anything else stays.
pub fn mod_rem(is_rem: bool, a: &Expr, b: &Expr, lim: &Limits) -> R {
    let f = if is_rem { Func::Rem } else { Func::Mod };
    let (Some(ra), Some(rb)) = (real_num(a), real_num(b)) else {
        return Ok(Expr::func(f, vec![a.clone(), b.clone()]));
    };
    if rb == &RBig::ZERO {
        return Ok(if is_rem { Expr::nan() } else { a.clone() });
    }
    let q = ra / rb;
    let k = if is_rem { q.trunc() } else { q.floor() };
    let r = ra - RBig::from(k) * rb;
    let _ = lim;
    Ok(Expr::num(Number::real(r)))
}

/// `sinc(x) = sin(pi*x)/(pi*x)`: 1 at 0, 0 at nonzero integers, else unevaluated.
pub fn sinc(x: &Expr) -> R {
    if let Some(n) = x.as_number()
        && n.is_integer()
    {
        return Ok(Expr::int(if n.is_zero() { 1 } else { 0 }));
    }
    Ok(named("sinc", vec![x.clone()]))
}

fn bits_estimate_factorial(n: u64) -> f64 {
    if n < 2 {
        return 1.0;
    }
    let nf = n as f64;
    nf * nf.log2() - nf * std::f64::consts::LOG2_E + 1.0
}

/// Exact `n!` for a nonnegative integer, bounded by `Limits::max_bits` and the cancel flag.
pub fn factorial_int(n: u64, ctx: &Context) -> Result<IBig, SymError> {
    if bits_estimate_factorial(n) > ctx.limits.max_bits as f64 {
        return Err(SymError::NumberTooLarge {
            limit_bits: ctx.limits.max_bits,
        });
    }
    let mut acc = IBig::ONE;
    for k in 2..=n {
        if k % 4096 == 0 {
            ctx.check_cancel()?;
        }
        acc *= IBig::from(k);
    }
    Ok(acc)
}

fn small_nonneg(x: &Expr) -> Option<Result<u64, ()>> {
    let n = x.as_number().filter(|n| n.is_integer())?;
    let i = n.to_ibig()?;
    if i < IBig::ZERO {
        return Some(Err(()));
    }
    Some(u64::try_from(&i).map_err(|_| ()))
}

fn too_large(ctx: &Context) -> SymError {
    SymError::NumberTooLarge {
        limit_bits: ctx.limits.max_bits,
    }
}

/// `factorial(n)`: exact for nonnegative integers, Inf for negative integers, float -> vpa, else stays.
pub fn factorial(x: &Expr, ctx: &Context) -> R {
    if let Some(v) = crate::specfn::apply_float_ctx(&Func::Factorial, x, ctx)? {
        return Ok(v);
    }
    match small_nonneg(x) {
        Some(Ok(n)) => Ok(Expr::num(Number::from_ibig(factorial_int(n, ctx)?))),
        Some(Err(())) if x.as_number().is_some_and(Number::is_negative) => Ok(Expr::inf()),
        Some(Err(())) => Err(too_large(ctx)),
        None if x.inf_sign() == Some(1) => Ok(Expr::inf()),
        None => Ok(fun(Func::Factorial, x)),
    }
}

/// `nchoosek(n, k)` for integers `n >= 0`, `k >= 0` (0 when k > n), else stays.
pub fn nchoosek(n: &Expr, k: &Expr, ctx: &Context) -> R {
    if let (Some(Ok(nv)), Some(Ok(kv))) = (small_nonneg(n), small_nonneg(k)) {
        if kv > nv {
            return Ok(Expr::int(0));
        }
        let kk = kv.min(nv - kv);
        if bits_estimate_factorial(nv)
            - bits_estimate_factorial(nv - kk)
            - bits_estimate_factorial(kk)
            > ctx.limits.max_bits as f64
        {
            return Err(too_large(ctx));
        }
        let mut acc = IBig::ONE;
        for j in 0..kk {
            if j % 4096 == 0 {
                ctx.check_cancel()?;
            }
            acc *= IBig::from(nv - j);
            acc /= IBig::from(j + 1);
        }
        return Ok(Expr::num(Number::from_ibig(acc)));
    }
    if k.is_zero() {
        return Ok(Expr::int(1));
    }
    Ok(Expr::func(Func::Nchoosek, vec![n.clone(), k.clone()]))
}

/// `gamma(x)`: positive integers -> factorial, half-integers -> rational*pi^(1/2),
/// nonpositive integers -> Inf (MATLAB double convention), float -> vpa kernel, else stays.
pub fn gamma(x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if x.is_nan() || x.inf_sign() == Some(-1) {
        return Ok(Expr::nan());
    }
    if x.inf_sign() == Some(1) {
        return Ok(Expr::inf());
    }
    if let Some(v) = crate::specfn::apply_float_ctx(&Func::Gamma, x, ctx)? {
        return Ok(v);
    }
    if let Some(n) = x.as_number().filter(|n| n.is_real()) {
        if n.is_integer() {
            if n.is_negative() || n.is_zero() {
                return Ok(Expr::inf());
            }
            return match small_nonneg(x) {
                Some(Ok(v)) => Ok(Expr::num(Number::from_ibig(factorial_int(v - 1, ctx)?))),
                _ => Err(too_large(ctx)),
            };
        }
        let two = RBig::from(2);
        let t = &n.re * &two;
        if t.denominator() == &dashu_int::UBig::ONE {
            // x = m + 1/2.
            let m = (&n.re - RBig::from_parts(IBig::ONE, dashu_int::UBig::from(2u8))).floor();
            let sp = try_pow(&Expr::pi(), &rat(1, 2), lim)?;
            let Ok(mm) = i64::try_from(&m) else {
                return Err(too_large(ctx));
            };
            let k = mm.unsigned_abs();
            let Some(k2) = k.checked_mul(2) else {
                return Err(too_large(ctx));
            };
            let f2 = factorial_int(k2, ctx)?;
            let f1 = factorial_int(k, ctx)?;
            let four = IBig::from(4).pow(k as usize);
            let c = if mm >= 0 {
                RBig::from_parts(f2, (four * f1).unsigned_abs())
            } else {
                let sgn = if k % 2 == 1 { -IBig::ONE } else { IBig::ONE };
                RBig::from_parts(sgn * four * f1, f2.unsigned_abs())
            };
            return try_mul(&Expr::num(Number::real(c)), &sp, lim);
        }
    }
    if x.inf_sign() == Some(1) {
        return Ok(Expr::inf());
    }
    Ok(fun(Func::Gamma, x))
}

/// Value of `x` for comparisons: exact real number or f64 of a real constant expression.
enum Key {
    Exact(RBig),
    Approx(f64),
}

fn cmp_error() -> SymError {
    SymError::Invalid("Input arguments must be convertible to floating-point numbers.".into())
}

fn key(x: &Expr, lim: &Limits) -> Result<Key, SymError> {
    if let Some(r) = real_num(x) {
        return Ok(Key::Exact(r.clone()));
    }
    if let Some(s) = x.inf_sign() {
        return Ok(Key::Approx(if s > 0 {
            f64::INFINITY
        } else {
            f64::NEG_INFINITY
        }));
    }
    if array::is_constant_expr(x)
        && let Ok((r, i)) = convert::to_complex(x, lim)
        && i == 0.0
        && !r.is_nan()
    {
        return Ok(Key::Approx(r));
    }
    Err(cmp_error())
}

/// Order of two comparable elements; constants must be well separated (1e-9 relative).
pub fn compare(a: &Expr, b: &Expr, lim: &Limits) -> Result<Ordering, SymError> {
    if a == b {
        return Ok(Ordering::Equal);
    }
    match (key(a, lim)?, key(b, lim)?) {
        (Key::Exact(x), Key::Exact(y)) => Ok(x.cmp(&y)),
        (ka, kb) => {
            let f = |k: Key| match k {
                Key::Exact(r) => r.to_f64().value(),
                Key::Approx(v) => v,
            };
            let (x, y) = (f(ka), f(kb));
            if x == y
                || (x.is_finite()
                    && y.is_finite()
                    && (x - y).abs() <= 1e-9 * (1.0 + x.abs().max(y.abs())))
            {
                return Err(cmp_error());
            }
            Ok(x.partial_cmp(&y).unwrap_or(Ordering::Equal))
        }
    }
}

/// Elementwise `max(a, b)` / `min(a, b)` with NaN ignored like MATLAB.
pub fn max_min2(is_max: bool, a: &Expr, b: &Expr, lim: &Limits) -> R {
    if a.is_nan() {
        return Ok(b.clone());
    }
    if b.is_nan() {
        return Ok(a.clone());
    }
    let o = compare(a, b, lim)?;
    let take_a = if is_max {
        o != Ordering::Less
    } else {
        o != Ordering::Greater
    };
    Ok(if take_a { a.clone() } else { b.clone() })
}

/// `max(A)` / `min(A)` along the first non-singleton dimension of a vector or matrix.
pub fn max_min1(is_max: bool, a: &SymArray, ctx: &Context) -> Result<SymArray, SymError> {
    if a.dims.len() > 2 {
        return Err(SymError::Invalid(
            "max and min of N-D symbolic arrays are not supported yet.".into(),
        ));
    }
    if a.is_empty() {
        return Ok(SymArray::empty(0, 0));
    }
    let (r, c) = (a.rows(), a.cols());
    let (groups, len, row) = if r == 1 { (1, c, true) } else { (c, r, false) };
    let mut out = Vec::with_capacity(groups);
    for g in 0..groups {
        ctx.check_cancel()?;
        let mut best = a.data[g * len].clone();
        for k in 1..len {
            best = max_min2(is_max, &best, &a.data[g * len + k], &ctx.limits)?;
        }
        out.push(best);
    }
    if row {
        SymArray::from_vec(out, &[1, 1])
    } else {
        SymArray::from_vec(out, &[1, groups])
    }
}

/// `sort(v)`: ascending sort of a vector (matrices by column) of comparable elements.
pub fn sort(a: &SymArray, descend: bool, ctx: &Context) -> Result<SymArray, SymError> {
    if a.dims.len() > 2 {
        return Err(SymError::Invalid(
            "sort of N-D symbolic arrays is not supported yet.".into(),
        ));
    }
    let (r, c) = (a.rows(), a.cols());
    let (groups, len) = if r == 1 { (1, c) } else { (c, r) };
    let mut data: Vec<Expr> = a.data.iter().cloned().collect();
    for g in 0..groups {
        ctx.check_cancel()?;
        let seg = &mut data[g * len..(g + 1) * len];
        for e in seg.iter() {
            if !e.is_nan() {
                key(e, &ctx.limits)?;
            }
        }
        let mut err = None;
        seg.sort_by(|x, y| {
            let o = match (x.is_nan(), y.is_nan()) {
                (true, true) => Ordering::Equal,
                (true, false) => return Ordering::Greater,
                (false, true) => return Ordering::Less,
                _ => compare(x, y, &ctx.limits).unwrap_or_else(|e| {
                    err = Some(e);
                    Ordering::Equal
                }),
            };
            if descend { o.reverse() } else { o }
        });
        if let Some(e) = err {
            return Err(e);
        }
    }
    SymArray::from_vec(data, &a.dims)
}

/// Literal truth of a condition or value (`if`, `while`, `all`, `any`): one implementation,
/// `crate::logic::logical`.
pub fn truth(x: &Expr) -> Result<bool, SymError> {
    crate::logic::logical(x, &Context::default())
}

/// True when the tree holds a `Const::Inf` or `Const::NaN` node (iterative walk).
fn has_inf_or_nan(x: &Expr) -> bool {
    let mut stack = vec![x];
    while let Some(e) = stack.pop() {
        if e.is_const(crate::expr::Const::Inf) || e.is_nan() {
            return true;
        }
        stack.extend(e.node().children());
    }
    false
}

/// `isnan`/`isinf`/`isfinite` of one element (symbolic non-constant expressions are not finite).
pub fn class_test(which: u8, x: &Expr) -> bool {
    let mut nan = x.is_nan();
    let mut inf = x.inf_sign().is_some();
    // Constant sums like sym(Inf) + 1i: judge by the value of each part.
    // Exact numbers are finite (sym(10)^400 overflows f64 but is an exact integer): without an
    // Inf/NaN node anywhere in the tree a constant is finite, so f64 overflow is not consulted.
    if !nan && !inf && array::is_constant_expr(x) && !has_inf_or_nan(x) {
        return which > 1;
    }
    if !nan
        && !inf
        && array::is_constant_expr(x)
        && let Ok((re, im)) = convert::to_complex(x, &Limits::default())
    {
        // C99 Annex G: any infinite part makes the value infinite, even with a NaN partner
        // (Inf*1i evaluates to NaN + Inf*1i in f64).
        inf = re.is_infinite() || im.is_infinite();
        nan = !inf && (re.is_nan() || im.is_nan());
    }
    match which {
        0 => nan,
        1 => inf,
        _ => !nan && !inf && array::is_constant_expr(x),
    }
}

// ---- c8 assumption-sensitive branches (query API in crate::assume); everything else falls
// through to the assumption-free c3 functions above.

/// `abs` with assumptions: x for x >= 0, -x for x <= 0.
pub fn abs_ctx(x: &Expr, ctx: &Context) -> R {
    if x.as_number().is_none() {
        if crate::assume::is_nonnegative(x, ctx) == Some(true) {
            return Ok(x.clone());
        }
        if crate::assume::is_nonpositive(x, ctx) == Some(true) {
            return negate(x, &ctx.limits);
        }
    }
    abs(x, &ctx.limits)
}

/// `sign` with assumptions: 1, -1 or 0 when the sign is known.
pub fn sign_ctx(x: &Expr, ctx: &Context) -> R {
    if x.as_number().is_none() {
        if crate::assume::is_positive(x, ctx) == Some(true) {
            return Ok(Expr::int(1));
        }
        if crate::assume::is_negative(x, ctx) == Some(true) {
            return Ok(Expr::int(-1));
        }
        if crate::assume::is_zero(x, ctx) == Some(true) {
            return Ok(Expr::int(0));
        }
    }
    sign(x, &ctx.limits)
}

/// `real`/`imag` of real values: x and 0.
pub fn re_im_ctx(imag: bool, x: &Expr, ctx: &Context) -> R {
    if x.as_number().is_none() && crate::assume::is_real(x, ctx) == Some(true) {
        return Ok(if imag { Expr::int(0) } else { x.clone() });
    }
    re_im(imag, x, &ctx.limits)
}

/// `conj` of a real value is the value (also used by `'`).
pub fn conj_ctx(x: &Expr, ctx: &Context) -> R {
    if x.as_number().is_none() && crate::assume::is_real(x, ctx) == Some(true) {
        return Ok(x.clone());
    }
    array::conj(x, &ctx.limits)
}

/// `log(exp(x)) = x` for real x.
pub fn log_ctx(x: &Expr, ctx: &Context) -> R {
    if let Node::Fn(Func::Exp, a) = x.node()
        && a.len() == 1
        && crate::assume::is_real(&a[0], ctx) == Some(true)
    {
        return Ok(a[0].clone());
    }
    log(x, &ctx.limits)
}

/// `sqrt(x^2) = x` for x >= 0, `abs(x)` for real x (even powers likewise).
pub fn sqrt_ctx(x: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if let Node::Pow(b, e) = x.node()
        && let Some(n) = e.as_number()
        && n.is_integer()
        && !n.is_negative()
        && let Some(k) = n.to_ibig()
        && let Ok(k) = i64::try_from(&k)
        && k % 2 == 0
        && k > 0
    {
        // Only for real bases: sqrt(x^4) stays unevaluated for complex x (x = i gives 1, not -1).
        let half = Expr::int(k / 2);
        if crate::assume::is_nonnegative(b, ctx) == Some(true) {
            return try_pow(b, &half, lim);
        }
        if crate::assume::is_real(b, ctx) == Some(true) {
            if k % 4 == 0 {
                return try_pow(b, &half, lim);
            }
            return try_pow(&abs_ctx(b, ctx)?, &half, lim);
        }
    }
    try_pow(x, &rat(1, 2), lim)
}

/// Rounding of integer-valued expressions is the identity.
pub fn rounding_ctx(m: Rounding, x: &Expr, ctx: &Context) -> R {
    if x.as_number().is_none() && crate::assume::is_integer(x, ctx) == Some(true) {
        return Ok(x.clone());
    }
    rounding(m, x, &ctx.limits)
}
