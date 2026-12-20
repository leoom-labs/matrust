//! Variable-precision arithmetic (c7): `vpa(x)`, `vpa(x, d)`, `digits`.
//!
//! A float is a `Number` with `float = Some(d)`: the value stays exact in `re`/`im`, rounded to
//! `d + GUARD` significant decimal digits, and prints with `d` digits (public `vpa` doc page:
//! `vpa(pi)` = `3.1415926535897932384626433832795`, `vpa(1/3)` = `0.33333333333333333333333333333333`).
//! Kernels run on dashu `FBig` (base 10, round half to even) at `d + GUARD + WORK` digits: pi, e,
//! exp, log, sqrt, power (real and complex), sin/cos/tan with argument reduction by a pi of
//! `p + log10|x|` digits, atan/asin/acos, sinh/cosh/tanh and their inverses. `gamma` and the other
//! functions of floats stay symbolic (`gamma(2.5)` keeps the float argument).

use dashu_float::FBig;
use dashu_float::round::mode::HalfEven;
use dashu_int::ops::{Abs, BitTest, UnsignedAbs};
use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::array::SymArray;
use crate::eval::Context;
use crate::expr::{Const, Expr, Func, Node, try_add_all, try_mul_all, try_pow};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;
use crate::{Limits, SymError};

pub(crate) type D = FBig<HalfEven, 10>;

/// Hidden digits kept beyond the displayed ones.
pub const GUARD: u32 = 10;
/// Extra digits for kernel evaluation on top of `d + GUARD`.
pub(crate) const WORK: usize = 10;
/// Largest `digits` value of the public doc page.
pub const MAX_DIGITS: u32 = 1 << 29;
/// MATLAB default `digits`.
pub const DEFAULT_DIGITS: u32 = 32;

/// Largest precision allowed by `lim` (stored digits must fit `max_bits`).
pub fn max_digits(lim: &Limits) -> u32 {
    let by_bits = (lim.max_bits as f64 * std::f64::consts::LOG10_2) as u64;
    let by_bits = by_bits.saturating_sub(GUARD as u64).max(1);
    by_bits.min(MAX_DIGITS as u64) as u32
}

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn digits_error() -> SymError {
    invalid("Number of digits must be a positive integer not greater than 2^29.")
}

/// Validate a requested number of digits.
pub fn check_digits(v: f64, lim: &Limits) -> Result<u32, SymError> {
    if !(v.is_finite() && v.fract() == 0.0 && v >= 1.0 && v <= MAX_DIGITS as f64) {
        return Err(digits_error());
    }
    let d = v as u32;
    let m = max_digits(lim);
    if d > m {
        return Err(SymError::Invalid(format!(
            "Number of digits is too large. The maximum is {m}."
        )));
    }
    Ok(d)
}

fn pow10(k: usize) -> UBig {
    UBig::from(10u8).pow(k)
}

/// `n * 10^a >= m * 10^b` with the smaller exponent moved over.
fn ge_scaled(n: &UBig, m: &UBig, e: i64) -> bool {
    if e >= 0 {
        *n >= m * pow10(e as usize)
    } else {
        n * pow10(e.unsigned_abs() as usize) >= *m
    }
}

/// A nonzero rational rounded (half to even) to `sig` significant digits:
/// `(negative, N, E)` with `10^(sig-1) <= N < 10^sig` and value `N * 10^(E + 1 - sig)`.
fn round_sig(r: &RBig, sig: usize) -> Option<(bool, UBig, i64)> {
    let neg = *r < RBig::ZERO;
    let n: UBig = r.numerator().clone().unsigned_abs();
    let m: UBig = r.denominator().clone();
    if n == UBig::ZERO {
        return None;
    }
    let mut e = ((n.bit_len() as f64 - m.bit_len() as f64) * std::f64::consts::LOG10_2) as i64;
    while !ge_scaled(&n, &m, e) {
        e -= 1;
    }
    while ge_scaled(&n, &m, e + 1) {
        e += 1;
    }
    let k = sig as i64 - 1 - e;
    let (num, den) = if k >= 0 {
        (n * pow10(k as usize), m)
    } else {
        (n, m * pow10(k.unsigned_abs() as usize))
    };
    let (mut q, rem) = (&num / &den, &num % &den);
    let twice = rem * UBig::from(2u8);
    if twice > den || (twice == den && q.bit(0)) {
        q += UBig::ONE;
    }
    if q == pow10(sig) {
        q = pow10(sig - 1);
        e += 1;
    }
    Some((neg, q, e))
}

fn from_sig(neg: bool, q: UBig, e: i64, sig: usize) -> RBig {
    let t = e + 1 - sig as i64;
    let mag = if t >= 0 {
        RBig::from(q * pow10(t as usize))
    } else {
        RBig::from_parts(IBig::from(q), pow10(t.unsigned_abs() as usize))
    };
    if neg { -mag } else { mag }
}

fn round_rbig(r: &RBig, sig: usize) -> RBig {
    match round_sig(r, sig) {
        Some((neg, q, e)) => from_sig(neg, q, e, sig),
        None => RBig::ZERO,
    }
}

/// `n` as a float with `d` displayed digits (value rounded to `d + GUARD` digits).
pub fn round_number(n: Number, d: u32) -> Number {
    let sig = (d + GUARD) as usize;
    Number {
        re: round_rbig(&n.re, sig),
        im: round_rbig(&n.im, sig),
        float: Some(d),
    }
}

/// Canonical test form `-DDDD...eE` (exactly `d` digits, no point) of a real value; `0` for zero.
pub fn sci_text(r: &RBig, d: u32) -> String {
    match round_sig(r, d as usize) {
        None => "0".into(),
        Some((neg, q, e)) => format!("{}{}e{}", if neg { "-" } else { "" }, q, e),
    }
}

fn real_text(r: &RBig, d: u32) -> String {
    let Some((neg, q, e)) = round_sig(r, d as usize) else {
        return "0.0".into();
    };
    let digits = q.to_string();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if neg { "-" } else { "" };
    if e >= d as i64 || e < -5 {
        let (lead, rest) = digits.split_at(1);
        let rest = if rest.is_empty() { "0" } else { rest };
        let es = if e < 0 { "-" } else { "+" };
        return format!("{sign}{lead}.{rest}e{es}{}", e.unsigned_abs());
    }
    if e >= 0 {
        let int_len = e as usize + 1;
        if digits.len() <= int_len {
            let zeros = "0".repeat(int_len - digits.len());
            format!("{sign}{digits}{zeros}.0")
        } else {
            let (a, b) = digits.split_at(int_len);
            format!("{sign}{a}.{b}")
        }
    } else {
        let zeros = "0".repeat(e.unsigned_abs() as usize - 1);
        format!("{sign}0.{zeros}{digits}")
    }
}

/// MATLAB display of a float with `d` digits: `3.14...`, `2.0`, `1.0e+40`, `1.0 + 2.0i`, `-3.0i`.
pub fn float_to_matlab(n: &Number, d: u32) -> String {
    if n.im == RBig::ZERO {
        return real_text(&n.re, d);
    }
    let im = real_text(&n.im, d);
    if n.re == RBig::ZERO {
        return format!("{im}i");
    }
    let re = real_text(&n.re, d);
    match im.strip_prefix('-') {
        Some(rest) => format!("{re} - {rest}i"),
        None => format!("{re} + {im}i"),
    }
}

// ---- conversions between exact rationals and FBig

pub(crate) fn dint(v: i64) -> D {
    D::from_parts(IBig::from(v), 0)
}

pub(crate) fn to_d(r: &RBig, p: usize) -> D {
    let num = D::from_parts(r.numerator().clone(), 0)
        .with_precision(p)
        .value();
    if *r.denominator() == UBig::ONE {
        return num;
    }
    let den = D::from_parts(IBig::from(r.denominator().clone()), 0)
        .with_precision(p)
        .value();
    num / den
}

pub(crate) fn too_large(lim: &Limits) -> SymError {
    SymError::NumberTooLarge {
        limit_bits: lim.max_bits,
    }
}

pub(crate) fn from_d(x: &D, lim: &Limits) -> Result<RBig, SymError> {
    let repr = x.repr();
    if repr.is_infinite() {
        return Err(too_large(lim));
    }
    let s = repr.significand().clone();
    let e = repr.exponent();
    if (e.unsigned_abs() as f64) * std::f64::consts::LOG2_10 > lim.max_bits as f64 {
        return Err(too_large(lim));
    }
    Ok(if e >= 0 {
        RBig::from(s * IBig::from(pow10(e as usize)))
    } else {
        RBig::from_parts(s, pow10(e.unsigned_abs()))
    })
}

pub(crate) fn is_zero(x: &D) -> bool {
    *x.repr().significand() == IBig::ZERO
}

pub(crate) fn is_neg(x: &D) -> bool {
    x.repr().significand() < &IBig::ZERO
}

/// Decimal exponent of the leading digit (+1) of a nonzero value: `|x| < 10^mag10(x)`.
pub(crate) fn mag10(x: &D) -> isize {
    let r = x.repr();
    r.exponent() + r.digits() as isize
}

pub(crate) fn to_f64(x: &D) -> f64 {
    x.to_f64().value()
}

// ---- complex helpers on (re, im)

pub(crate) type Cx = (D, D);

pub(crate) fn cx_real(x: D) -> Cx {
    (x, D::ZERO)
}

pub(crate) fn cadd(a: &Cx, b: &Cx) -> Cx {
    (&a.0 + &b.0, &a.1 + &b.1)
}

pub(crate) fn csub(a: &Cx, b: &Cx) -> Cx {
    (&a.0 - &b.0, &a.1 - &b.1)
}

pub(crate) fn cmul(a: &Cx, b: &Cx) -> Cx {
    (&a.0 * &b.0 - &a.1 * &b.1, &a.0 * &b.1 + &a.1 * &b.0)
}

pub(crate) fn cdiv(a: &Cx, b: &Cx) -> Option<Cx> {
    if is_zero(&b.1) {
        if is_zero(&b.0) {
            return None;
        }
        return Some((&a.0 / &b.0, &a.1 / &b.0));
    }
    let den = &b.0 * &b.0 + &b.1 * &b.1;
    Some((
        (&a.0 * &b.0 + &a.1 * &b.1) / &den,
        (&a.1 * &b.0 - &a.0 * &b.1) / &den,
    ))
}

pub(crate) fn is_real_cx(z: &Cx) -> bool {
    is_zero(&z.1)
}

/// `x - 2*pi*round(x/(2*pi))` with a pi of `p + log10|x|` digits.
fn reduce_2pi(x: &D, p: usize) -> D {
    if is_zero(x) {
        return x.clone();
    }
    let mag = mag10(x);
    if mag <= 1 {
        return x.clone().with_precision(p).value();
    }
    let q = p + mag as usize + 10;
    let xq = x.clone().with_precision(q).value();
    let two_pi = D::pi(q) * dint(2);
    let half = D::from_parts(IBig::from(5), -1);
    let k = (&xq / &two_pi + half).floor();
    let r = xq - k * two_pi;
    r.with_precision(p).value()
}

pub(crate) fn sin_cos_real(x: &D, p: usize) -> (D, D) {
    if is_zero(x) {
        return (D::ZERO, dint(1).with_precision(p).value());
    }
    reduce_2pi(x, p).sin_cos()
}

pub(crate) fn exp_real(x: &D, p: usize, lim: &Limits) -> Result<D, SymError> {
    let max = lim.max_bits as f64 * std::f64::consts::LN_2;
    if to_f64(x).abs() > max {
        return Err(too_large(lim));
    }
    Ok(x.clone().with_precision(p).value().exp())
}

pub(crate) fn cexp(z: &Cx, p: usize, lim: &Limits) -> Result<Cx, SymError> {
    let m = exp_real(&z.0, p, lim)?;
    if is_zero(&z.1) {
        return Ok(cx_real(m));
    }
    let (s, c) = sin_cos_real(&z.1, p);
    Ok((&m * c, m * s))
}

/// Principal logarithm; `None` for log(0).
pub(crate) fn clog(z: &Cx, p: usize) -> Option<Cx> {
    if is_real_cx(z) {
        if is_zero(&z.0) {
            return None;
        }
        if !is_neg(&z.0) {
            return Some(cx_real(z.0.clone().with_precision(p).value().ln()));
        }
        let a = (-z.0.clone()).with_precision(p).value().ln();
        return Some((a, D::pi(p)));
    }
    let a = z.0.clone().with_precision(p).value();
    let b = z.1.clone().with_precision(p).value();
    let r2 = &a * &a + &b * &b;
    let re = r2.ln() / dint(2);
    let im = b.atan2(&a);
    Some((re, im))
}

fn csqrt(z: &Cx, p: usize) -> Cx {
    let a = z.0.clone().with_precision(p).value();
    if is_real_cx(z) {
        if is_neg(&a) {
            return (D::ZERO, (-a).sqrt());
        }
        return cx_real(a.sqrt());
    }
    let b = z.1.clone().with_precision(p).value();
    let r = (&a * &a + &b * &b).sqrt();
    let two = dint(2);
    if !is_neg(&a) {
        let t = ((r + &a) / &two).sqrt();
        let im = b / (&t * &two);
        (t, im)
    } else {
        let t = ((r - &a) / &two).sqrt();
        let re = b.clone().abs() / (&t * &two);
        let im = if is_neg(&b) { -t } else { t };
        (re, im)
    }
}

fn is_int_d(x: &D) -> bool {
    x.clone().floor() == *x
}

/// `b^e` for numbers; `None` = division by zero (Inf).
fn cpow(b: &Cx, e: &Cx, p: usize, lim: &Limits) -> Result<Option<Cx>, SymError> {
    if is_real_cx(b) && is_zero(&b.0) {
        if is_real_cx(e) && is_zero(&e.0) {
            return Ok(Some(cx_real(dint(1))));
        }
        return Ok(if is_neg(&e.0) {
            None
        } else {
            Some(cx_real(D::ZERO))
        });
    }
    if is_real_cx(b) && is_real_cx(e) {
        if !is_neg(&b.0) {
            let l = b.0.clone().with_precision(p).value().ln();
            return exp_real(&(l * &e.0), p, lim).map(|v| Some(cx_real(v)));
        }
        if is_int_d(&e.0) {
            let a = (-b.0.clone()).with_precision(p).value().ln();
            let m = exp_real(&(a * &e.0), p, lim)?;
            let odd = e.0.to_int().value().bit(0);
            return Ok(Some(cx_real(if odd { -m } else { m })));
        }
    }
    let Some(l) = clog(b, p) else {
        return Ok(None);
    };
    cexp(&cmul(e, &l), p, lim).map(Some)
}

/// Float power with an integer exponent (`num.rs` `pow_int` for floats).
pub fn pow_int_float(
    b: &Number,
    n: &IBig,
    d: u32,
    lim: &Limits,
) -> Result<Option<Number>, SymError> {
    if *n == IBig::ZERO {
        return Ok(Some(round_number(Number::one(), d)));
    }
    if b.is_zero() {
        return Ok(if *n < IBig::ZERO {
            None
        } else {
            Some(round_number(Number::zero(), d))
        });
    }
    if n.clone().unsigned_abs() > UBig::from(lim.max_pow_exp) {
        return Err(SymError::ExponentTooLarge {
            limit: lim.max_pow_exp,
        });
    }
    let p = (d + GUARD) as usize + WORK + n.bit_len() / 3;
    let z = (to_d(&b.re, p), to_d(&b.im, p));
    let nf = n.to_f64().value();
    // log10|z| without leaving the f64 range: the decimal exponent of the larger part plus the
    // log of its leading digits (|z| ~ 10^m * f).
    let lg = {
        let big = if is_zero(&z.1) || (!is_zero(&z.0) && mag10(&z.0) >= mag10(&z.1)) {
            &z.0
        } else {
            &z.1
        };
        let m = mag10(big);
        let r = big.repr();
        let lead = D::from_parts(r.significand().clone(), -(r.digits() as isize));
        let other = if std::ptr::eq(big, &z.0) { &z.1 } else { &z.0 };
        let small = D::from_parts(
            other.repr().significand().clone(),
            other.repr().exponent() - m,
        );
        let f = (to_f64(&lead).powi(2) + to_f64(&small).powi(2)).sqrt();
        m as f64 + f.log10()
    };
    let est = nf * lg;
    if !est.is_finite() || est.abs() > lim.max_bits as f64 * std::f64::consts::LOG10_2 {
        return Err(too_large(lim));
    }
    let mag = n.clone().unsigned_abs();
    let mut result: Cx = cx_real(dint(1).with_precision(p).value());
    let mut base = z;
    let bits = mag.bit_len();
    for k in 0..bits {
        if mag.bit(k) {
            result = cmul(&result, &base);
        }
        if k + 1 < bits {
            base = cmul(&base, &base);
        }
    }
    if *n < IBig::ZERO {
        match cdiv(&cx_real(dint(1)), &result) {
            Some(r) => result = r,
            None => return Ok(None),
        }
    }
    cx_to_number(&result, d, lim).map(Some)
}

pub(crate) fn cx_to_number(z: &Cx, d: u32, lim: &Limits) -> Result<Number, SymError> {
    let re = from_d(&z.0, lim)?;
    let im = from_d(&z.1, lim)?;
    Ok(round_number(Number::new(re, im), d))
}

/// Upper bound of the decimal digits before the point of `r` (0 for |r| < 1).
fn int_digits(r: &RBig) -> usize {
    let nb = r.numerator().clone().unsigned_abs().bit_len();
    let db = r.denominator().bit_len();
    ((nb.saturating_sub(db) + 1) as f64 * std::f64::consts::LOG10_2) as usize + 1
}

/// Decimal zeros after the point before the first digit of `r` (lower bound; 0 for |r| >= 0.1);
/// `usize::MAX` for zero so a `min` over the real and imaginary parts ignores it.
pub(crate) fn lead_zeros(r: &RBig) -> usize {
    if *r == RBig::ZERO {
        return usize::MAX;
    }
    let nb = r.numerator().clone().unsigned_abs().bit_len();
    let db = r.denominator().bit_len();
    (db.saturating_sub(nb + 1) as f64 * std::f64::consts::LOG10_2) as usize
}

pub(crate) fn num_cx(n: &Number, p: usize) -> Cx {
    (to_d(&n.re, p), to_d(&n.im, p))
}

/// `asin` of a real outside [-1, 1]: `-i*log(i*x + sqrt(1 - x^2))` (odd in x).
fn asin_outside(x: &D, p: usize) -> Cx {
    let ax = x.clone().abs();
    let s = (&ax * &ax - dint(1)).sqrt();
    let l = (ax + s).ln();
    let half_pi = D::pi(p) / dint(2);
    if is_neg(x) {
        (-half_pi, l)
    } else {
        (half_pi, -l)
    }
}

/// One function of one numeric argument at working precision `p`; `None` keeps it symbolic.
fn eval_func(f: &Func, z: &Cx, p: usize, lim: &Limits) -> Result<Option<Cx>, SymError> {
    let real = is_real_cx(z);
    // `full` keeps every integer digit for the trig argument reduction.
    let full = &z.0;
    let x = z.0.clone().with_precision(p).value();
    let one = dint(1).with_precision(p).value();
    let recip = |w: &Cx| cdiv(&cx_real(one.clone()), w);
    Ok(match f {
        Func::Exp => Some(cexp(z, p, lim)?),
        Func::Log => clog(z, p),
        Func::Abs => {
            let a = z.0.clone().with_precision(p).value();
            let b = z.1.clone().with_precision(p).value();
            Some(cx_real((&a * &a + &b * &b).sqrt()))
        }
        Func::Sin | Func::Cos | Func::Tan | Func::Cot | Func::Sec | Func::Csc => {
            let (s, c) = if real {
                let (s, c) = sin_cos_real(full, p);
                (cx_real(s), cx_real(c))
            } else {
                let (sa, ca) = sin_cos_real(full, p);
                let b = z.1.clone().with_precision(p).value();
                if to_f64(&b).abs() > lim.max_bits as f64 {
                    return Err(too_large(lim));
                }
                let (sh, ch) = (b.sinh(), b.cosh());
                ((&sa * &ch, &ca * &sh), (ca * ch, -(sa * sh)))
            };
            match f {
                Func::Sin => Some(s),
                Func::Cos => Some(c),
                Func::Tan => cdiv(&s, &c),
                Func::Cot => cdiv(&c, &s),
                Func::Sec => recip(&c),
                _ => recip(&s),
            }
        }
        Func::Atan | Func::Acot if real => {
            if matches!(f, Func::Acot) {
                if is_zero(&x) {
                    Some(cx_real(D::pi(p) / dint(2)))
                } else {
                    Some(cx_real((one / x).atan()))
                }
            } else {
                Some(cx_real(x.atan()))
            }
        }
        Func::Asin | Func::Acos | Func::Asec | Func::Acsc if real => {
            let v = match f {
                Func::Asec | Func::Acsc => {
                    if is_zero(&x) {
                        return Ok(None);
                    }
                    one.clone() / x
                }
                _ => x,
            };
            let inside = v.clone().abs() <= one;
            let asin = if inside {
                cx_real(v.asin())
            } else {
                asin_outside(&v, p)
            };
            if matches!(f, Func::Asin | Func::Acsc) {
                Some(asin)
            } else {
                let half_pi = cx_real(D::pi(p) / dint(2));
                Some(csub(&half_pi, &asin))
            }
        }
        Func::Sinh | Func::Cosh | Func::Tanh | Func::Coth | Func::Sech | Func::Csch => {
            let (s, c) = if real {
                if to_f64(&x).abs() > lim.max_bits as f64 {
                    return Err(too_large(lim));
                }
                (cx_real(x.sinh()), cx_real(x.cosh()))
            } else {
                let e1 = cexp(z, p, lim)?;
                let e2 = cexp(&(-z.0.clone(), -z.1.clone()), p, lim)?;
                let two = cx_real(dint(2));
                let s = cdiv(&csub(&e1, &e2), &two).unwrap_or_else(|| cx_real(D::ZERO));
                let c = cdiv(&cadd(&e1, &e2), &two).unwrap_or_else(|| cx_real(D::ZERO));
                (s, c)
            };
            match f {
                Func::Sinh => Some(s),
                Func::Cosh => Some(c),
                Func::Tanh if real => Some(cx_real(x.tanh())),
                Func::Tanh => cdiv(&s, &c),
                Func::Coth => cdiv(&c, &s),
                Func::Sech => recip(&c),
                _ => recip(&s),
            }
        }
        Func::Asinh | Func::Acsch if real => {
            let v = if matches!(f, Func::Acsch) {
                if is_zero(&x) {
                    return Ok(None);
                }
                one / x
            } else {
                x
            };
            Some(cx_real(v.asinh()))
        }
        Func::Acosh | Func::Asech if real => {
            let v = if matches!(f, Func::Asech) {
                if is_zero(&x) {
                    return Ok(None);
                }
                one.clone() / x
            } else {
                x
            };
            if v >= one {
                Some(cx_real(v.acosh()))
            } else if v <= -one.clone() {
                // Principal value for v <= -1: acosh(-v) + pi*i.
                Some((((-v).acosh()), D::pi(p)))
            } else {
                // log(v + sqrt(v^2 - 1)) with the principal complex square root.
                let s = csqrt(&cx_real(&v * &v - one), p);
                clog(&cadd(&cx_real(v), &s), p)
            }
        }
        Func::Atanh | Func::Acoth if real => {
            let v = if matches!(f, Func::Acoth) {
                if is_zero(&x) {
                    return Ok(None);
                }
                one.clone() / x
            } else {
                x
            };
            if v.clone().abs() < one {
                Some(cx_real(v.atanh()))
            } else {
                None
            }
        }
        _ => None,
    })
}

fn func_value(f: &Func, n: &Number, d: u32, lim: &Limits) -> Result<Option<Number>, SymError> {
    let p = (d + GUARD) as usize + WORK;
    // Keep every integer digit of a large argument (trig reduction needs them).
    let int = int_digits(&n.re).max(int_digits(&n.im));
    // log of an exact argument near 1 needs the digits of its distance from 1 (log(1+10^-60)).
    let near_one = match f {
        Func::Log => {
            let t = n.sub(&Number::one());
            if t.is_zero() {
                0
            } else {
                lead_zeros(&t.re).min(lead_zeros(&t.im))
            }
        }
        // Inverse trig/hyperbolic functions of an exact argument near +-1 (acos(1 - 10^-80) =
        // 2^(1/2)*10^-40) need the digits of the distance from +-1 too.
        Func::Asin
        | Func::Acos
        | Func::Asec
        | Func::Acsc
        | Func::Acosh
        | Func::Asech
        | Func::Atanh
        | Func::Acoth => {
            let lz = |t: Number| {
                if t.is_zero() {
                    0
                } else {
                    lead_zeros(&t.re).min(lead_zeros(&t.im))
                }
            };
            lz(n.sub(&Number::one())).max(lz(n.add(&Number::one())))
        }
        _ => 0,
    };
    let z = num_cx(n, p + int + near_one);
    match eval_func(f, &z, p + near_one, lim)? {
        Some(r) => cx_to_number(&r, d, lim).map(Some),
        None => Ok(None),
    }
}

fn const_value(c: Const, d: u32, lim: &Limits) -> Result<Option<Number>, SymError> {
    let p = (d + GUARD) as usize + WORK;
    let v = match c {
        Const::Pi => D::pi(p),
        Const::E => dint(1).with_precision(p).value().exp(),
        _ => return Ok(None),
    };
    cx_to_number(&cx_real(v), d, lim).map(Some)
}

fn pow_value(b: &Number, e: &Number, d: u32, lim: &Limits) -> Result<Option<Expr>, SymError> {
    if let Some(n) = e.to_ibig() {
        return Ok(Some(match round_number(b.clone(), d).pow_int(&n, lim)? {
            Some(v) => Expr::num(v),
            None => Expr::inf(),
        }));
    }
    let p = (d + GUARD) as usize + WORK;
    // (-a)^(k/2) for odd k is purely imaginary: |b|^e * (+-1i), no rounding residue in the real part.
    let two_e = &e.re * RBig::from(2);
    if b.is_negative() && e.is_real() && two_e.is_int() {
        let k = two_e.numerator().clone();
        let base = cx_real(to_d(&-b.re.clone(), p));
        if let Some((m, _)) = cpow(&base, &num_cx(e, p), p, lim)? {
            let up = (k % IBig::from(4) + IBig::from(4)) % IBig::from(4) == IBig::ONE;
            let im = if up { m } else { -m };
            return Ok(Some(Expr::num(cx_to_number(&(D::ZERO, im), d, lim)?)));
        }
    }
    Ok(Some(match cpow(&num_cx(b, p), &num_cx(e, p), p, lim)? {
        Some(z) => Expr::num(cx_to_number(&z, d, lim)?),
        None => Expr::inf(),
    }))
}

/// `b^e` for two numbers when either is a float (hook in expr.rs `try_pow`).
pub fn pow_numbers(b: &Number, e: &Number, d: u32, lim: &Limits) -> Result<Expr, SymError> {
    Ok(pow_value(b, e, d, lim)?.unwrap_or_else(Expr::inf))
}

/// `f(x)` for a float `x` (hook at the top of the elem.rs entry points); `None` = not a float or
/// no kernel (the caller goes on symbolically).
pub fn apply_float(f: &Func, x: &Expr, lim: &Limits) -> Result<Option<Expr>, SymError> {
    match x.as_number() {
        Some(n) if n.float.is_some() => {
            let d = n.float.unwrap_or(DEFAULT_DIGITS);
            Ok(func_value(f, n, d, lim)?.map(Expr::num))
        }
        _ => Ok(None),
    }
}

thread_local! {
    /// Fewest reliable digits left by a numeric sum during one `vpa_rec` pass (`i64::MAX` = no
    /// cancellation seen); read by `vpa_expr` to decide on a re-evaluation.
    static VPA_REM: std::cell::Cell<i64> = const { std::cell::Cell::new(i64::MAX) };
}

/// Approximate `floor(log10 |r|)` of a nonzero rational.
fn mag10_rat(r: &RBig) -> i64 {
    let nb = r.numerator().clone().unsigned_abs().bit_len() as i64;
    let db = r.denominator().bit_len() as i64;
    ((nb - db) as f64 * std::f64::consts::LOG10_2).floor() as i64
}

/// Record the digits a numeric sum `s` of `terms` (each with `d + GUARD` digits) keeps after
/// cancellation (`sqrt(10^60 + 1) - 10^30` at 30 digits keeps none). Tracks real and imaginary
/// parts separately so cancellation of a real or imaginary part to rounding noise (which would
/// flip a branch cut in an enclosing `sqrt`/`log`/power) is detected and cleaned at the cap.
fn note_cancellation(terms: &[Expr], s: &Expr, d: u32) -> (i64, i64) {
    let Some(sn) = s.as_number() else {
        return (i64::MAX, i64::MAX);
    };
    let part_rem = |get: fn(&Number) -> &RBig| -> i64 {
        let Some(top) = terms
            .iter()
            .filter_map(|t| t.as_number())
            .map(get)
            .filter(|r| **r != RBig::ZERO)
            .map(mag10_rat)
            .max()
        else {
            return i64::MAX;
        };
        let sr = get(sn);
        if *sr == RBig::ZERO {
            i64::MIN / 4
        } else {
            (d + GUARD) as i64 - (top - mag10_rat(sr)).max(0)
        }
    };
    let rem_re = part_rem(|n| &n.re);
    let rem_im = part_rem(|n| &n.im);
    let rem = rem_re.min(rem_im);
    VPA_REM.with(|c| c.set(c.get().min(rem)));
    (rem_re, rem_im)
}

/// `vpa(e, d)`: numbers and constants become floats bottom-up, symbols stay. When a numeric sum
/// cancels most of its digits the whole expression is evaluated again with more working digits,
/// up to `4*d + 31` (about 4x digits + 100 bits); past that cap any real or imaginary part with
/// only rounding noise left is zeroed so downstream branch cuts stay consistent.
pub fn vpa_expr(e: &Expr, d: u32, ctx: &Context) -> Result<Expr, SymError> {
    let lim = &ctx.limits;
    if e.depth() > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    let outer = VPA_REM.with(|c| c.replace(i64::MAX));
    let r = vpa_retry(e, d, ctx);
    VPA_REM.with(|c| c.set(outer));
    r
}

fn vpa_retry(e: &Expr, d: u32, ctx: &Context) -> Result<Expr, SymError> {
    let lim = &ctx.limits;
    let cap = (d as u64 * 4 + 31)
        .min(max_digits(lim) as u64)
        .max(d as u64) as u32;
    let need = d as i64 + 2;
    let mut dd = d;
    loop {
        let final_pass = dd >= cap;
        VPA_REM.with(|c| c.set(i64::MAX));
        let r = vpa_rec(e, dd, final_pass, ctx)?;
        let rem = VPA_REM.with(|c| c.get());
        if rem >= need {
            return if dd == d { Ok(r) } else { retag(&r, d, lim) };
        }
        if final_pass {
            return retag(&r, d, lim);
        }
        let deficit = (need - rem).clamp(0, cap as i64) as u32;
        dd = dd.saturating_add(deficit.max(dd / 2 + 10)).min(cap);
    }
}

fn vpa_rec(e: &Expr, d: u32, clean_noise: bool, ctx: &Context) -> Result<Expr, SymError> {
    let lim = &ctx.limits;
    ctx.check_cancel()?;
    Ok(match e.node() {
        Node::Num(n) => Expr::num(round_number(n.clone(), d)),
        Node::Const(c) => match const_value(*c, d, lim)? {
            Some(v) => Expr::num(v),
            None => e.clone(),
        },
        Node::Sym(_) | Node::Bool(_) | Node::Rel(..) | Node::Logic(..) => e.clone(),
        Node::Add(v) => {
            let t: Vec<Expr> = v
                .iter()
                .map(|x| vpa_rec(x, d, clean_noise, ctx))
                .collect::<Result<_, _>>()?;
            let s = try_add_all(&t, lim)?;
            let (rem_re, rem_im) = note_cancellation(&t, &s, d);
            if clean_noise && let Some(sn) = s.as_number() {
                let mut n = sn.clone();
                let mut changed = false;
                if rem_re <= 6 && n.re != RBig::ZERO {
                    n.re = RBig::ZERO;
                    changed = true;
                }
                if rem_im <= 6 && n.im != RBig::ZERO {
                    n.im = RBig::ZERO;
                    changed = true;
                }
                if changed {
                    return Ok(Expr::num(n));
                }
            }
            s
        }
        Node::Mul(v) => {
            let t: Vec<Expr> = v
                .iter()
                .map(|x| vpa_rec(x, d, clean_noise, ctx))
                .collect::<Result<_, _>>()?;
            try_mul_all(&t, lim)?
        }
        Node::Pow(b, x) => {
            let bv = vpa_operand(b, d, clean_noise, ctx)?;
            match bv.as_number() {
                Some(bn) => {
                    let xv = vpa_operand(x, d, clean_noise, ctx)?;
                    match xv.as_number() {
                        Some(xn) => match pow_value(bn, xn, d, lim)? {
                            Some(r) => r,
                            None => try_pow(&bv, &xv, lim)?,
                        },
                        None => try_pow(&retag(&bv, d, lim)?, &retag(&xv, d, lim)?, lim)?,
                    }
                }
                // Exponents of symbolic bases stay exact (`x^(1/2)`). The operand is reused at the
                // display precision, never evaluated twice (nested powers would cost 2^depth).
                None => try_pow(&retag(&bv, d, lim)?, x, lim)?,
            }
        }
        Node::Fn(Func::Piecewise, args) => {
            let (branches, otherwise) = crate::piecewise::split_piecewise(args);
            let mut out_args: Vec<Expr> = Vec::with_capacity(args.len());
            let mut hit_true = false;
            for (c, v) in branches {
                let cv = vpa_cond(&c, d, clean_noise, ctx)?;
                match crate::logic::decide(&cv, ctx)? {
                    Some(false) => continue,
                    Some(true) => {
                        let vv = vpa_rec(&v, d, clean_noise, ctx)?;
                        if out_args.is_empty() {
                            return Ok(vv);
                        }
                        out_args.push(vv);
                        hit_true = true;
                        break;
                    }
                    None => {
                        let vv = vpa_rec(&v, d, clean_noise, ctx)?;
                        out_args.push(cv);
                        out_args.push(vv);
                    }
                }
            }
            if !hit_true && let Some(ow) = otherwise {
                let owv = vpa_rec(&ow, d, clean_noise, ctx)?;
                if out_args.is_empty() {
                    return Ok(owv);
                }
                out_args.push(owv);
            }
            if out_args.is_empty() {
                Expr::nan()
            } else if out_args.len() == 1 {
                out_args.pop().unwrap_or_else(Expr::nan)
            } else {
                crate::piecewise::eval_piecewise(&out_args, ctx)?
            }
        }
        Node::Fn(
            f @ (Func::Heaviside
            | Func::Dirac
            | Func::KroneckerDelta
            | Func::RectangularPulse
            | Func::TriangularPulse),
            args,
        ) => {
            let evaled: Vec<Expr> = args
                .iter()
                .map(|x| vpa_operand(x, d, clean_noise, ctx))
                .collect::<Result<_, _>>()?;
            let r = match (f, evaled.as_slice()) {
                (Func::Heaviside, [x]) => crate::piecewise::eval_heaviside(x, ctx)?,
                (Func::Dirac, _) => crate::piecewise::eval_dirac(&evaled, ctx)?,
                (Func::KroneckerDelta, [m]) => {
                    crate::piecewise::eval_kronecker_delta(m, &Expr::int(0), ctx)?
                }
                (Func::KroneckerDelta, [m, n]) => {
                    crate::piecewise::eval_kronecker_delta(m, n, ctx)?
                }
                (Func::RectangularPulse, [x]) => crate::piecewise::eval_rectangular_pulse(
                    &Expr::rational(-1, 2),
                    &Expr::rational(1, 2),
                    x,
                    ctx,
                )?,
                (Func::RectangularPulse, [a, b, x]) => {
                    crate::piecewise::eval_rectangular_pulse(a, b, x, ctx)?
                }
                (Func::TriangularPulse, [x]) => crate::piecewise::eval_triangular_pulse(
                    &Expr::int(-1),
                    &Expr::int(0),
                    &Expr::int(1),
                    x,
                    ctx,
                )?,
                (Func::TriangularPulse, [a, b, c, x]) => {
                    crate::piecewise::eval_triangular_pulse(a, b, c, x, ctx)?
                }
                _ => Expr::func(f.clone(), evaled.clone()),
            };
            if matches!(r.node(), Node::Fn(g, _) if g == f) {
                let retagged: Vec<Expr> = evaled
                    .iter()
                    .map(|x| retag(x, d, lim))
                    .collect::<Result<_, _>>()?;
                Expr::func(f.clone(), retagged)
            } else {
                vpa_rec(&r, d, clean_noise, ctx)?
            }
        }
        Node::Fn(f, args) => {
            if args.len() == 1 {
                let mut a = vpa_operand(&args[0], d, clean_noise, ctx)?;
                // A large compound trig argument (sin(10^60*pi/7)) needs its integer digits on top
                // of the guard digits, or the reduction keeps only rounding noise.
                if matches!(
                    f,
                    Func::Sin | Func::Cos | Func::Tan | Func::Cot | Func::Sec | Func::Csc
                ) && !matches!(args[0].node(), Node::Num(_))
                    && let Some(n) = a.as_number()
                {
                    let k = int_digits(&n.re).max(int_digits(&n.im));
                    if k > 1 {
                        a = vpa_rec(&args[0], d + GUARD + k as u32, clean_noise, ctx)?;
                    }
                }
                if let Some(n) = a.as_number() {
                    if let Some(v) =
                        crate::specfn::eval_vpa_1_expr(f, n, d, lim, Some(&ctx.cancel))?
                    {
                        return Ok(v);
                    }
                    if let Some(v) = func_value(f, n, d, lim)? {
                        return Ok(Expr::num(v));
                    }
                }
                // Reuse the operand at the display precision (evaluating the child again would
                // cost 2^depth for nested calls like sin(sin(...x))).
                return Ok(Expr::func(f.clone(), vec![retag(&a, d, lim)?]));
            }
            if args.len() == 2
                && matches!(
                    f,
                    Func::Igamma | Func::Pochhammer | Func::Beta | Func::Nchoosek
                )
            {
                let a0 = vpa_operand(&args[0], d, clean_noise, ctx)?;
                let a1 = vpa_operand(&args[1], d, clean_noise, ctx)?;
                if let (Some(n0), Some(n1)) = (a0.as_number(), a1.as_number())
                    && let Some(v) =
                        crate::specfn::eval_vpa_2_expr(f, n0, n1, d, lim, Some(&ctx.cancel))?
                {
                    return Ok(v);
                }
                return Ok(Expr::func(
                    f.clone(),
                    vec![retag(&a0, d, lim)?, retag(&a1, d, lim)?],
                ));
            }
            let a: Vec<Expr> = args
                .iter()
                .map(|x| vpa_rec(x, d, clean_noise, ctx))
                .collect::<Result<_, _>>()?;
            Expr::func(f.clone(), a)
        }
    })
}

/// Evaluate constants inside a condition expression for `vpa(piecewise(...))`.
fn vpa_cond(e: &Expr, d: u32, clean_noise: bool, ctx: &Context) -> Result<Expr, SymError> {
    Ok(match e.node() {
        Node::Rel(op, a, b) => Expr::rel(
            *op,
            &vpa_rec(a, d, clean_noise, ctx)?,
            &vpa_rec(b, d, clean_noise, ctx)?,
        ),
        Node::Logic(op, args) => Expr::logic(
            *op,
            args.iter()
                .map(|x| vpa_cond(x, d, clean_noise, ctx))
                .collect::<Result<_, _>>()?,
        ),
        _ => e.clone(),
    })
}

/// `e` (already evaluated by `vpa_rec` at some precision) with every number shown with `d` digits.
fn retag(e: &Expr, d: u32, lim: &Limits) -> Result<Expr, SymError> {
    Ok(match e.node() {
        Node::Num(n) => Expr::num(round_number(n.clone(), d)),
        Node::Add(v) => {
            let t: Vec<Expr> = v
                .iter()
                .map(|x| retag(x, d, lim))
                .collect::<Result<_, _>>()?;
            try_add_all(&t, lim)?
        }
        Node::Mul(v) => {
            let t: Vec<Expr> = v
                .iter()
                .map(|x| retag(x, d, lim))
                .collect::<Result<_, _>>()?;
            try_mul_all(&t, lim)?
        }
        Node::Pow(b, x) => try_pow(&retag(b, d, lim)?, &retag(x, d, lim)?, lim)?,
        Node::Fn(f, args) => Expr::func(
            f.clone(),
            args.iter()
                .map(|x| retag(x, d, lim))
                .collect::<Result<_, _>>()?,
        ),
        Node::Rel(op, a, b) => Expr::rel(*op, &retag(a, d, lim)?, &retag(b, d, lim)?),
        Node::Logic(op, args) => Expr::logic(
            *op,
            args.iter()
                .map(|x| retag(x, d, lim))
                .collect::<Result<_, _>>()?,
        ),
        _ => e.clone(),
    })
}

/// Operand of a function or power: exact numbers stay exact (sin(2^200) needs every digit of the
/// argument), other numeric parts are evaluated with `GUARD` extra digits.
fn vpa_operand(e: &Expr, d: u32, clean_noise: bool, ctx: &Context) -> Result<Expr, SymError> {
    match e.node() {
        Node::Num(_) => Ok(e.clone()),
        _ => vpa_rec(e, d + GUARD, clean_noise, ctx),
    }
}

/// Digits value of an argument (double or sym integer).
pub(crate) fn digits_arg(a: &Arg, lim: &Limits) -> Result<u32, SymError> {
    let v = match a {
        Arg::Double { re, im, .. } if re.len() == 1 && im.is_none() => re[0],
        Arg::Sym(s) if s.data.len() == 1 => match s.data[0].as_number() {
            Some(n) if n.float.is_none() => match n.to_ibig() {
                Some(i) => i.to_f64().value(),
                None => return Err(digits_error()),
            },
            _ => return Err(digits_error()),
        },
        _ => return Err(digits_error()),
    };
    check_digits(v, lim)
}

/// `vpa(x)`, `vpa(x, d)`: elementwise.
pub fn vpa_fn(args: &[Arg], ctx: &Context) -> Result<Vec<Out>, SymError> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > 2 {
        return Err(invalid("Too many input arguments."));
    }
    let d = match args.get(1) {
        Some(a) => digits_arg(a, &ctx.limits)?,
        None => ctx.digits,
    };
    let s: SymArray = to_sym(&args[0], ctx)?;
    Ok(vec![Arg::Sym(s.map(|e| vpa_expr(e, d, ctx))?)])
}

/// `digits`, `digits(d)`, `old = digits(d)`.
pub fn digits_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    match args {
        [] => Ok(vec![Arg::scalar_f64(ctx.digits as f64)]),
        [a] => {
            let d = digits_arg(a, &ctx.limits)?;
            let old = ctx.digits;
            ctx.digits = d;
            Ok(if nargout > 0 {
                vec![Arg::scalar_f64(old as f64)]
            } else {
                Vec::new()
            })
        }
        _ => Err(invalid("Too many input arguments.")),
    }
}
