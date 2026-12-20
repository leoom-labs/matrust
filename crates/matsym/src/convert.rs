//! f64 <-> Expr conversions with the MATLAB `sym` flags (public `sym` doc page):
//! - 'r' (default): values obtained by evaluating p/q, p*pi/q, sqrt(p)/q, 2^e or 10^e for modest
//!   integers become that exact form; anything else is the exact binary value (like 'f').
//! - 'd': decimal digits: a vpa float (32 digits) of the exact binary value
//!   (`sym(0.1,'d')` = `0.10000000000000000555111512312578`).
//! - 'e': the 'r' value plus `c*eps` for the rounding error (`sym(0.1,'e')` = `eps/40 + 1/10`).
//! - 'f': the exact binary rational value.
//!
//! `double`: exact numbers, constants and known functions of numbers through f64 maths.

use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::expr::{Const, Expr, Func, Node, try_add, try_mul, try_pow};
use crate::num::Number;
use crate::{Limits, SymError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    R,
    D,
    E,
    F,
}

impl Flag {
    pub fn from_text(s: &str) -> Option<Flag> {
        match s {
            "r" => Some(Flag::R),
            "d" => Some(Flag::D),
            "e" => Some(Flag::E),
            "f" => Some(Flag::F),
            _ => None,
        }
    }
}

/// Largest denominator tried for p/q and p*pi/q.
const MAX_Q: i64 = 100_000;
/// Largest denominator tried for sqrt(p)/q.
const MAX_SQRT_Q: i64 = 100;
/// Largest p for sqrt(p).
const MAX_SQRT_P: f64 = 1e9;
const TWO53: f64 = 9007199254740992.0;

/// Exact binary rational of a finite f64.
pub fn exact_rational(x: f64) -> Option<RBig> {
    if !x.is_finite() {
        return None;
    }
    if x == 0.0 {
        return Some(RBig::ZERO);
    }
    let bits = x.to_bits();
    let neg = bits >> 63 == 1;
    let exp = ((bits >> 52) & 0x7ff) as i64;
    let frac = bits & ((1u64 << 52) - 1);
    let (m, e2) = if exp == 0 {
        (frac, -1074)
    } else {
        (frac | (1u64 << 52), exp - 1075)
    };
    let mut num = IBig::from(m);
    if neg {
        num = -num;
    }
    Some(if e2 >= 0 {
        RBig::from(num << e2 as usize)
    } else {
        RBig::from_parts(num, UBig::ONE << (-e2) as usize)
    })
}

fn special(x: f64) -> Option<Expr> {
    if x.is_nan() {
        Some(Expr::nan())
    } else if x == f64::INFINITY {
        Some(Expr::inf())
    } else if x == f64::NEG_INFINITY {
        Some(Expr::neg_inf())
    } else {
        None
    }
}

/// Continued-fraction convergents p/q of `y` with q <= max_q.
fn convergents(y: f64, max_q: i64) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let (mut h0, mut h1) = (0i64, 1i64);
    let (mut k0, mut k1) = (1i64, 0i64);
    let mut r = y;
    for _ in 0..64 {
        let a = r.floor();
        if !a.is_finite() || a.abs() > TWO53 {
            break;
        }
        let a = a as i64;
        let (Some(h), Some(k)) = (
            a.checked_mul(h1).and_then(|v| v.checked_add(h0)),
            a.checked_mul(k1).and_then(|v| v.checked_add(k0)),
        ) else {
            break;
        };
        if k > max_q || h.unsigned_abs() > TWO53 as u64 {
            break;
        }
        out.push((h, k));
        (h0, h1, k0, k1) = (h1, h, k1, k);
        let f = r - a as f64;
        if f == 0.0 {
            break;
        }
        r = 1.0 / f;
    }
    out
}

fn rat(p: i64, q: i64) -> Expr {
    Expr::rational(p, q)
}

/// The 'r' form of a finite non-zero x when one of the recognised shapes matches exactly.
fn recognise(x: f64, lim: &Limits) -> Option<Expr> {
    let ax = x.abs();
    let sign = if x < 0.0 { -1 } else { 1 };
    if x.fract() == 0.0 && ax < TWO53 {
        return Some(Expr::int(x as i64));
    }
    for (p, q) in convergents(ax, MAX_Q) {
        if p != 0 && (p as f64) / (q as f64) == ax {
            return Some(rat(sign * p, q));
        }
    }
    // Exact powers of 2 and 10 come before the pi forms: sym(2^54) is 2^54, not p*pi/q.
    let bits = ax.to_bits();
    if ax.is_normal() && bits & ((1u64 << 52) - 1) == 0 {
        let e = ((bits >> 52) & 0x7ff) as i64 - 1023;
        let two = try_pow(&Expr::int(2), &Expr::int(e), lim).ok()?;
        return try_mul(&Expr::int(sign), &two, lim).ok();
    }
    if let Some(ten) = power_of_ten(ax, lim) {
        return try_mul(&Expr::int(sign), &ten?, lim).ok();
    }
    let pi = std::f64::consts::PI;
    for (p, q) in convergents(ax / pi, MAX_Q) {
        if p != 0 && ((p as f64) * pi / (q as f64) == ax || (p as f64) * (pi / q as f64) == ax) {
            return try_mul(&rat(sign * p, q), &Expr::pi(), lim).ok();
        }
    }
    for q in 1..=MAX_SQRT_Q {
        let v = ax * q as f64;
        let p = (v * v).round();
        if p < 2.0 || p > MAX_SQRT_P {
            continue;
        }
        let r = p.sqrt();
        if r.fract() == 0.0 {
            continue;
        }
        if r / q as f64 == ax {
            let root = try_pow(&Expr::int(p as i64), &rat(1, 2), lim).ok()?;
            return try_mul(&rat(sign, q), &root, lim).ok();
        }
    }
    None
}

/// `10^e` when ax is exactly the double nearest 1e<e>; the inner None means the power hit a limit.
fn power_of_ten(ax: f64, lim: &Limits) -> Option<Option<Expr>> {
    let guess = ax.log10().round() as i32;
    for e in (guess - 1).max(-323)..=(guess + 1).min(308) {
        if let Ok(v) = format!("1e{e}").parse::<f64>()
            && v == ax
        {
            return Some(try_pow(&Expr::int(10), &Expr::int(e as i64), lim).ok());
        }
    }
    None
}

/// `sym(x, flag)`.
pub fn from_f64(x: f64, flag: Flag, lim: &Limits) -> Result<Expr, SymError> {
    if let Some(s) = special(x) {
        return Ok(s);
    }
    let exact = || Expr::num(Number::real(exact_rational(x).unwrap_or(RBig::ZERO)));
    match flag {
        Flag::F => Ok(exact()),
        Flag::D => Ok(Expr::num(crate::float::round_number(
            Number::real(exact_rational(x).unwrap_or(RBig::ZERO)),
            crate::float::DEFAULT_DIGITS,
        ))),
        Flag::R => Ok(recognise(x, lim).unwrap_or_else(exact)),
        Flag::E => {
            let r = recognise(x, lim).unwrap_or_else(exact);
            let ex = exact_rational(x).unwrap_or(RBig::ZERO);
            let err = match r.as_number() {
                Some(n) => {
                    let d = &ex - &n.re;
                    Some(d * RBig::from(IBig::ONE << 52usize))
                }
                // TODO(c7): the error term of p*pi/q and sqrt(p)/q needs a high-precision value of
                // the recognised form; approximate it with f64 maths and a small rational.
                None => approx_error_coeff(x, &r, lim),
            };
            match err {
                Some(c) if c != RBig::ZERO => {
                    let term = try_mul(&Expr::num(Number::real(c)), &Expr::sym("eps"), lim)?;
                    try_add(&r, &term, lim)
                }
                _ => Ok(r),
            }
        }
    }
}

/// Error coefficient (x - r)/eps for irrational r, as the convergent of the f64 estimate with
/// denominator <= 1000 (uses a 40-digit pi for the p*pi/q forms).
fn approx_error_coeff(x: f64, r: &Expr, _lim: &Limits) -> Option<RBig> {
    const PI40: &str = "3141592653589793238462643383279502884197";
    let ex = exact_rational(x)?;
    let pi = RBig::from_parts(
        PI40.parse::<IBig>().ok()?,
        "1000000000000000000000000000000000000000"
            .parse::<UBig>()
            .ok()?,
    );
    // r = coeff * pi when the 'r' form was p*pi/q.
    let coeff = match r.node() {
        Node::Mul(v) if v.len() == 2 && v[1].is_const(Const::Pi) => v[0].as_number()?.re.clone(),
        Node::Const(Const::Pi) => RBig::ONE,
        _ => return None,
    };
    let d = (ex - coeff * pi) * RBig::from(IBig::ONE << 52usize);
    let dv = d.to_f64().value();
    let best = convergents(dv.abs(), 1000).into_iter().last()?;
    let s = if dv < 0.0 { -1 } else { 1 };
    Some(RBig::from_parts_signed(
        IBig::from(s * best.0),
        IBig::from(best.1),
    ))
}

/// Error for `double` of an expression with symbols.
pub fn symbolic_double_error() -> SymError {
    SymError::Invalid(
        "Unable to convert expression containing symbolic variables into double array.".into(),
    )
}

/// `double(e)` as (re, im).
pub fn to_complex(e: &Expr, lim: &Limits) -> Result<(f64, f64), SymError> {
    if e.depth() > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    eval_c(e, lim)
}

type C = (f64, f64);

fn cmul(a: C, b: C) -> C {
    if a.1 == 0.0 && b.1 == 0.0 {
        return (a.0 * b.0, 0.0);
    }
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

fn cexp(a: C) -> C {
    if a.1 == 0.0 {
        return (a.0.exp(), 0.0);
    }
    let m = a.0.exp();
    (m * a.1.cos(), m * a.1.sin())
}

fn clog(a: C) -> C {
    if a.1 == 0.0 && a.0 >= 0.0 {
        return (a.0.ln(), 0.0);
    }
    (a.0.hypot(a.1).ln(), a.1.atan2(a.0))
}

fn cpow(b: C, e: C) -> C {
    if b.1 == 0.0 && e.1 == 0.0 && (b.0 >= 0.0 || e.0.fract() == 0.0) {
        return (b.0.powf(e.0), 0.0);
    }
    if b == (0.0, 0.0) {
        return if e.0 > 0.0 {
            (0.0, 0.0)
        } else {
            (f64::INFINITY, 0.0)
        };
    }
    cexp(cmul(e, clog(b)))
}

fn real_only(name: &str, a: C, f: fn(f64) -> f64) -> Result<C, SymError> {
    if a.1 != 0.0 {
        return Err(SymError::Invalid(format!(
            "double of {name} with a complex argument is not supported yet."
        )));
    }
    Ok((f(a.0), 0.0))
}

/// asin/acos of a real argument; |x| > 1 gives MATLAB's complex branch values
/// (asin(1.5) = pi/2 - 0.9624i, acos(1.5) = 0.9624i, acos(-1.5) = pi - 0.9624i).
fn asin_acos(a: C, acos: bool) -> Result<C, SymError> {
    let name = if acos { "acos" } else { "asin" };
    if a.0.abs() <= 1.0 || a.0.is_nan() {
        return real_only(name, a, if acos { f64::acos } else { f64::asin });
    }
    real_only(name, a, f64::abs)?;
    let half = std::f64::consts::FRAC_PI_2;
    let t = a.0.abs().acosh();
    let (re, im) = if a.0 > 0.0 { (half, -t) } else { (-half, t) };
    Ok(if acos { (half - re, -im) } else { (re, im) })
}

fn eval_c(e: &Expr, lim: &Limits) -> Result<C, SymError> {
    Ok(match e.node() {
        Node::Num(n) => (n.re.to_f64().value(), n.im.to_f64().value()),
        Node::Const(Const::Pi) => (std::f64::consts::PI, 0.0),
        Node::Const(Const::E) => (std::f64::consts::E, 0.0),
        Node::Const(Const::Inf) => (f64::INFINITY, 0.0),
        Node::Const(Const::NaN) => (f64::NAN, 0.0),
        Node::Bool(b) => (if *b { 1.0 } else { 0.0 }, 0.0),
        Node::Sym(_) => return Err(symbolic_double_error()),
        Node::Add(v) => {
            let mut s = (0.0, 0.0);
            for t in v {
                let c = eval_c(t, lim)?;
                s = (s.0 + c.0, s.1 + c.1);
            }
            s
        }
        Node::Mul(v) => {
            let mut s = (1.0, 0.0);
            for t in v {
                s = cmul(s, eval_c(t, lim)?);
            }
            s
        }
        Node::Pow(b, x) => cpow(eval_c(b, lim)?, eval_c(x, lim)?),
        Node::Fn(Func::Piecewise, args) => {
            let (branches, otherwise) = crate::piecewise::split_piecewise(args);
            for (c, v) in branches {
                if eval_cond_c(&c, lim)? {
                    return eval_c(&v, lim);
                }
            }
            match otherwise {
                Some(ow) => eval_c(&ow, lim)?,
                None => (f64::NAN, 0.0),
            }
        }
        Node::Fn(f, args) => {
            if f.is_named() {
                return Err(symbolic_double_error());
            }
            let a: Vec<C> = args
                .iter()
                .map(|t| eval_c(t, lim))
                .collect::<Result<_, _>>()?;
            match f {
                Func::Heaviside if a.len() == 1 => real_only("heaviside", a[0], |v| {
                    if v.is_nan() {
                        f64::NAN
                    } else if v < 0.0 {
                        0.0
                    } else if v > 0.0 {
                        1.0
                    } else {
                        0.5
                    }
                })?,
                Func::Dirac if a.len() == 1 => real_only("dirac", a[0], |v| {
                    if v.is_nan() {
                        f64::NAN
                    } else if v == 0.0 {
                        f64::INFINITY
                    } else {
                        0.0
                    }
                })?,
                Func::Dirac if a.len() == 2 => {
                    let (n, x) = (a[0], a[1]);
                    if n.1 != 0.0 || !n.0.is_finite() || n.0 < 0.0 || n.0.fract() != 0.0 {
                        return Err(SymError::Invalid(
                            "Order of dirac must be a nonnegative integer.".into(),
                        ));
                    }
                    if x.1 != 0.0 {
                        return Err(SymError::Invalid(
                            "double of dirac with a complex argument is not supported yet.".into(),
                        ));
                    }
                    let v = x.0;
                    let r = if v.is_nan() {
                        f64::NAN
                    } else if v != 0.0 {
                        0.0
                    } else if n.0 == 0.0 {
                        f64::INFINITY
                    } else {
                        f64::NAN
                    };
                    (r, 0.0)
                }
                Func::KroneckerDelta if a.len() == 1 || a.len() == 2 => {
                    let m = a[0];
                    let n = if a.len() == 2 { a[1] } else { (0.0, 0.0) };
                    if m.0.is_nan() || m.1.is_nan() || n.0.is_nan() || n.1.is_nan() {
                        (0.0, 0.0)
                    } else if m == n {
                        (1.0, 0.0)
                    } else {
                        (0.0, 0.0)
                    }
                }
                Func::RectangularPulse if a.len() == 1 || a.len() == 3 => {
                    let (pa, pb, x) = if a.len() == 1 {
                        ((-0.5, 0.0), (0.5, 0.0), a[0])
                    } else {
                        (a[0], a[1], a[2])
                    };
                    if pa.1 != 0.0 || pb.1 != 0.0 || x.1 != 0.0 {
                        return Err(SymError::Invalid(
                            "rectangularPulse is not defined for complex values.".into(),
                        ));
                    }
                    let (pa, pb, x) = (pa.0, pb.0, x.0);
                    let v = if pa.is_nan() || pb.is_nan() || x.is_nan() {
                        f64::NAN
                    } else if pa >= pb || x < pa || x > pb {
                        0.0
                    } else if x > pa && x < pb {
                        1.0
                    } else {
                        0.5
                    };
                    (v, 0.0)
                }
                Func::TriangularPulse if matches!(a.len(), 1 | 3 | 4) => {
                    let (pa, pb, pc, x) = match a.len() {
                        1 => ((-1.0, 0.0), (0.0, 0.0), (1.0, 0.0), a[0]),
                        3 => (
                            a[0],
                            (0.5 * (a[0].0 + a[1].0), 0.5 * (a[0].1 + a[1].1)),
                            a[1],
                            a[2],
                        ),
                        _ => (a[0], a[1], a[2], a[3]),
                    };
                    if pa.1 != 0.0 || pb.1 != 0.0 || pc.1 != 0.0 || x.1 != 0.0 {
                        return Err(SymError::Invalid(
                            "triangularPulse is not defined for complex values.".into(),
                        ));
                    }
                    let (pa, pb, pc, x) = (pa.0, pb.0, pc.0, x.0);
                    let v = if pa.is_nan() || pb.is_nan() || pc.is_nan() || x.is_nan() {
                        f64::NAN
                    } else if pa > pb || pb > pc || (pa == pb && pb == pc) || x < pa || x > pc {
                        0.0
                    } else if pa == pb {
                        if x == pa {
                            0.5
                        } else if x < pc {
                            (pc - x) / (pc - pa)
                        } else {
                            0.0
                        }
                    } else if pb == pc {
                        if x == pc {
                            0.5
                        } else if x > pa {
                            (x - pa) / (pc - pa)
                        } else {
                            0.0
                        }
                    } else if x <= pa || x >= pc {
                        0.0
                    } else if x == pb {
                        1.0
                    } else if x < pb {
                        (x - pa) / (pb - pa)
                    } else {
                        (pc - x) / (pc - pb)
                    };
                    (v, 0.0)
                }
                _ => {
                    if a.len() == 2
                        && let Some(v) = crate::specfn::eval_f64_2(f, a[0], a[1], lim)?
                    {
                        return Ok(v);
                    }
                    if a.len() != 1 {
                        return Err(SymError::Invalid(format!(
                            "double of {} is not supported yet.",
                            f.name()
                        )));
                    }
                    let x = a[0];
                    if let Some(v) = crate::specfn::eval_f64_1(f, x, lim)? {
                        return Ok(v);
                    }
                    match f {
                        Func::Exp => cexp(x),
                        Func::Log => clog(x),
                        Func::Abs => (x.0.hypot(x.1), 0.0),
                        Func::Real => (x.0, 0.0),
                        Func::Imag => (x.1, 0.0),
                        Func::Conj => (x.0, -x.1),
                        Func::Sin => real_only("sin", x, f64::sin)?,
                        Func::Cos => real_only("cos", x, f64::cos)?,
                        Func::Tan => real_only("tan", x, f64::tan)?,
                        Func::Asin => asin_acos(x, false)?,
                        Func::Acos => asin_acos(x, true)?,
                        Func::Atan => real_only("atan", x, f64::atan)?,
                        Func::Sinh => real_only("sinh", x, f64::sinh)?,
                        Func::Cosh => real_only("cosh", x, f64::cosh)?,
                        Func::Tanh => real_only("tanh", x, f64::tanh)?,
                        Func::Floor => real_only("floor", x, f64::floor)?,
                        Func::Ceil => real_only("ceil", x, f64::ceil)?,
                        Func::Round => real_only("round", x, f64::round)?,
                        Func::Fix => real_only("fix", x, f64::trunc)?,
                        Func::Sign => real_only("sign", x, |v| {
                            if v > 0.0 {
                                1.0
                            } else if v < 0.0 {
                                -1.0
                            } else {
                                v
                            }
                        })?,
                        _ => {
                            return Err(SymError::Invalid(format!(
                                "double of {} is not supported yet.",
                                f.name()
                            )));
                        }
                    }
                }
            }
        }
        Node::Rel(..) | Node::Logic(..) => {
            return Err(SymError::Invalid(
                "Unable to convert symbolic expression to double: it is a condition.".into(),
            ));
        }
    })
}

fn eval_cond_c(e: &Expr, lim: &Limits) -> Result<bool, SymError> {
    use crate::expr::{LogicOp, RelOp};
    match e.node() {
        Node::Bool(b) => Ok(*b),
        Node::Rel(op, a, b) => {
            let ca = eval_c(a, lim)?;
            let cb = eval_c(b, lim)?;
            if ca.0.is_nan() || ca.1.is_nan() || cb.0.is_nan() || cb.1.is_nan() {
                return Ok(*op == RelOp::Ne);
            }
            match op {
                RelOp::Eq => Ok(ca == cb),
                RelOp::Ne => Ok(ca != cb),
                RelOp::Lt | RelOp::Le | RelOp::Gt | RelOp::Ge => {
                    if ca.1 != 0.0 || cb.1 != 0.0 {
                        return Ok(false);
                    }
                    Ok(match op {
                        RelOp::Lt => ca.0 < cb.0,
                        RelOp::Le => ca.0 <= cb.0,
                        RelOp::Gt => ca.0 > cb.0,
                        RelOp::Ge => ca.0 >= cb.0,
                        _ => false,
                    })
                }
            }
        }
        Node::Logic(op, args) => match op {
            LogicOp::Not => Ok(!eval_cond_c(
                args.first()
                    .ok_or_else(|| SymError::Invalid("Empty logical not.".into()))?,
                lim,
            )?),
            LogicOp::And => {
                for a in args {
                    if !eval_cond_c(a, lim)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            LogicOp::Or => {
                for a in args {
                    if eval_cond_c(a, lim)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            LogicOp::Xor => {
                let mut acc = false;
                for a in args {
                    acc ^= eval_cond_c(a, lim)?;
                }
                Ok(acc)
            }
        },
        _ => {
            let c = eval_c(e, lim)?;
            Ok(c.0 != 0.0 || c.1 != 0.0)
        }
    }
}
