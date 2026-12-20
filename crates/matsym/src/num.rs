//! `Number`: exact complex rational `re + im*i` (dashu `RBig` parts).
//! Division by zero is not a `Number`: `checked_div` returns `None` and the expression layer turns it
//! into `Inf` / `-Inf` / `NaN` like MATLAB doubles.
//! Variable-precision floats (c7, `vpa`) are the same struct with `float = Some(d)`: the value stays
//! exact in `re`/`im` (rounded to `d + float::GUARD` significant decimal digits, computed with dashu
//! `FBig`) and prints with `d` digits. Arithmetic with a float gives a float at the larger precision.

use std::cmp::Ordering;

use dashu_int::ops::{Abs, BitTest, Gcd, UnsignedAbs};
use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::{Limits, SymError};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Number {
    pub re: RBig,
    pub im: RBig,
    /// `Some(d)`: variable-precision float shown with `d` significant digits (see float.rs).
    pub float: Option<u32>,
}

impl Number {
    pub fn new(re: RBig, im: RBig) -> Number {
        Number {
            re,
            im,
            float: None,
        }
    }
    pub fn real(re: RBig) -> Number {
        Number {
            re,
            im: RBig::ZERO,
            float: None,
        }
    }
    /// Float contagion: an exact result becomes a float when either operand is one.
    fn join_float(&self, o: &Number, r: Number) -> Number {
        match self.float.max(o.float) {
            Some(d) => crate::float::round_number(r, d),
            None => r,
        }
    }
    pub fn int(v: i64) -> Number {
        Number::real(RBig::from(v))
    }
    pub fn from_ibig(v: IBig) -> Number {
        Number::real(RBig::from(v))
    }
    /// `p/q`; `None` when `q == 0`.
    pub fn rational(p: i64, q: i64) -> Option<Number> {
        if q == 0 {
            return None;
        }
        Some(Number::real(RBig::from_parts_signed(
            IBig::from(p),
            IBig::from(q),
        )))
    }
    pub fn zero() -> Number {
        Number::int(0)
    }
    pub fn one() -> Number {
        Number::int(1)
    }
    pub fn i() -> Number {
        Number::new(RBig::ZERO, RBig::ONE)
    }

    pub fn is_zero(&self) -> bool {
        self.re.is_zero() && self.im.is_zero()
    }
    pub fn is_one(&self) -> bool {
        self.re.is_one() && self.im.is_zero()
    }
    pub fn is_minus_one(&self) -> bool {
        self.im.is_zero() && self.re == RBig::NEG_ONE
    }
    pub fn is_real(&self) -> bool {
        self.im.is_zero()
    }
    pub fn is_integer(&self) -> bool {
        self.im.is_zero() && self.re.is_int()
    }
    /// Sign of a real number (-1, 0, 1); `None` for non-real numbers.
    pub fn sign(&self) -> Option<i8> {
        if !self.is_real() {
            return None;
        }
        Some(match self.re.cmp(&RBig::ZERO) {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        })
    }
    /// True for real numbers < 0.
    pub fn is_negative(&self) -> bool {
        self.sign() == Some(-1)
    }
    pub fn to_ibig(&self) -> Option<IBig> {
        if self.is_integer() {
            Some(self.re.numerator().clone())
        } else {
            None
        }
    }
    /// Comparison of two real numbers; `None` if either is not real.
    pub fn cmp_real(&self, other: &Number) -> Option<Ordering> {
        if self.is_real() && other.is_real() {
            Some(self.re.cmp(&other.re))
        } else {
            None
        }
    }

    pub fn add(&self, o: &Number) -> Number {
        self.join_float(o, Number::new(&self.re + &o.re, &self.im + &o.im))
    }
    pub fn sub(&self, o: &Number) -> Number {
        self.join_float(o, Number::new(&self.re - &o.re, &self.im - &o.im))
    }
    pub fn neg(&self) -> Number {
        Number {
            re: -&self.re,
            im: -&self.im,
            float: self.float,
        }
    }
    pub fn mul(&self, o: &Number) -> Number {
        if self.is_real() && o.is_real() {
            return self.join_float(o, Number::real(&self.re * &o.re));
        }
        self.join_float(
            o,
            Number::new(
                &self.re * &o.re - &self.im * &o.im,
                &self.re * &o.im + &self.im * &o.re,
            ),
        )
    }
    /// `None` when `o` is zero.
    pub fn checked_div(&self, o: &Number) -> Option<Number> {
        if o.is_zero() {
            return None;
        }
        if o.is_real() {
            return Some(self.join_float(o, Number::new(&self.re / &o.re, &self.im / &o.re)));
        }
        let den = &o.re * &o.re + &o.im * &o.im;
        let re = (&self.re * &o.re + &self.im * &o.im) / &den;
        let im = (&self.im * &o.re - &self.re * &o.im) / &den;
        Some(self.join_float(o, Number::new(re, im)))
    }
    pub fn recip(&self) -> Option<Number> {
        Number::one().checked_div(self)
    }
    /// Bits of all numerators and denominators (size estimate).
    pub fn bits(&self) -> usize {
        self.re.numerator().bit_len()
            + self.re.denominator().bit_len()
            + self.im.numerator().bit_len()
            + self.im.denominator().bit_len()
    }

    /// `self^n` for an integer `n`. `Ok(None)` for `0^negative` (division by zero).
    /// Exponents above `limits.max_pow_exp` or results above `limits.max_bits` give `Err`.
    pub fn pow_int(&self, n: &IBig, limits: &Limits) -> Result<Option<Number>, SymError> {
        if let Some(d) = self.float {
            return crate::float::pow_int_float(self, n, d, limits);
        }
        if n.is_zero() {
            return Ok(Some(Number::one()));
        }
        let negative = *n < IBig::ZERO;
        if self.is_zero() {
            return Ok(if negative { None } else { Some(Number::zero()) });
        }
        if self.is_one() {
            return Ok(Some(Number::one()));
        }
        let mag = n.unsigned_abs();
        // Units: -1, i, -i cycle, any exponent size.
        if self.is_minus_one() || (self.re.is_zero() && self.im.clone().abs().is_one()) {
            let r = u32::try_from(&mag % UBig::from(4u8)).unwrap_or(0);
            let mut acc = Number::one();
            for _ in 0..r {
                acc = acc.mul(self);
            }
            return Ok(if negative { acc.recip() } else { Some(acc) });
        }
        let limit = UBig::from(limits.max_pow_exp);
        if mag > limit {
            return Err(SymError::ExponentTooLarge {
                limit: limits.max_pow_exp,
            });
        }
        let e = usize::try_from(&mag).unwrap_or(usize::MAX);
        if self.bits().saturating_mul(e) > limits.max_bits.saturating_mul(2) {
            return Err(SymError::NumberTooLarge {
                limit_bits: limits.max_bits,
            });
        }
        let base = if negative {
            match self.recip() {
                Some(b) => b,
                None => return Ok(None),
            }
        } else {
            self.clone()
        };
        if base.is_real() {
            let (num, den) = base.re.into_parts();
            return Ok(Some(Number::real(RBig::from_parts(num.pow(e), den.pow(e)))));
        }
        // Square and multiply for complex bases.
        let mut result = Number::one();
        let mut b = base;
        let mut k = e;
        while k > 0 {
            if k & 1 == 1 {
                result = result.mul(&b);
            }
            k >>= 1;
            if k > 0 {
                b = b.mul(&b);
            }
        }
        Ok(Some(result))
    }
}

/// gcd of two integers (non-negative result); `None` if either is not an integer.
pub fn gcd_int(a: &Number, b: &Number) -> Option<Number> {
    let x = a.to_ibig()?;
    let y = b.to_ibig()?;
    if x == IBig::ZERO && y == IBig::ZERO {
        return Some(Number::zero());
    }
    let g: UBig = (&x).gcd(&y);
    Some(Number::from_ibig(IBig::from(g)))
}

/// Exact integer `q`-th root of `n` if `n` is a perfect `q`-th power.
pub fn exact_root(n: &UBig, q: usize) -> Option<UBig> {
    let r = n.nth_root(q);
    if r.pow(q) == *n { Some(r) } else { None }
}

/// Splits `n = a^q * b`, extracting `q`-th powers of primes up to `bound` by trial division and a final
/// perfect-power test on the cofactor. `b` keeps whatever could not be extracted.
pub fn root_split(n: &UBig, q: usize, bound: u32) -> (UBig, UBig) {
    if q <= 1 || n.is_zero() {
        return (UBig::ONE, n.clone());
    }
    if let Some(r) = exact_root(n, q) {
        return (r, UBig::ONE);
    }
    let mut rest = n.clone();
    let mut a = UBig::ONE;
    let mut b = UBig::ONE;
    let mut p: u32 = 2;
    while p <= bound {
        let pb = UBig::from(p);
        if &pb * &pb > rest {
            break;
        }
        let mut count = 0usize;
        while (&rest % &pb).is_zero() {
            rest /= &pb;
            count += 1;
        }
        if count > 0 {
            a *= pb.pow(count / q);
            b *= pb.pow(count % q);
        }
        p += if p == 2 { 1 } else { 2 };
    }
    if let Some(r) = exact_root(&rest, q) {
        a *= r;
    } else {
        b *= rest;
    }
    (a, b)
}

/// MATLAB display of a number: `3`, `-1/3`, `2i`, `-1i`, `3 + 2i`, `1/2 - 1i/2`.
pub fn number_to_matlab(n: &Number) -> String {
    if let Some(d) = n.float {
        return crate::float::float_to_matlab(n, d);
    }
    if n.is_real() {
        return rbig_text(&n.re);
    }
    let im = imag_text(&n.im);
    if n.re.is_zero() {
        return im;
    }
    let re = rbig_text(&n.re);
    match im.strip_prefix('-') {
        Some(rest) => format!("{re} - {rest}"),
        None => format!("{re} + {im}"),
    }
}

fn rbig_text(r: &RBig) -> String {
    if r.is_int() {
        r.numerator().to_string()
    } else {
        format!("{}/{}", r.numerator(), r.denominator())
    }
}

fn imag_text(r: &RBig) -> String {
    let num = r.numerator().to_string();
    if r.is_int() {
        format!("{num}i")
    } else {
        format!("{num}i/{}", r.denominator())
    }
}
