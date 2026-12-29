// Two-component arithmetic is reserved for range failures and cancellation.
// Scaling keeps products normal; FMA residuals retain terms lost near cancellation.
#[derive(Clone, Copy)]
pub(crate) struct Compensated {
    hi: f64,
    lo: f64,
    exponent: i32,
}
impl Compensated {
    pub(crate) fn new(value: f64) -> Self {
        let (hi, exponent) = libm::frexp(value);
        Self {
            hi,
            lo: 0.,
            exponent,
        }
    }
    fn normalized(hi: f64, lo: f64, exponent: i32) -> Self {
        let sum = hi + lo;
        let recovered = sum - hi;
        let tail = (hi - (sum - recovered)) + (lo - recovered);
        if sum == 0. {
            let mut result = Self::new(tail);
            result.exponent += exponent;
            return result;
        }
        let (hi, shift) = libm::frexp(sum);
        Self {
            hi,
            lo: libm::scalbn(tail, -shift),
            exponent: exponent + shift,
        }
    }
    pub(crate) fn neg(self) -> Self {
        Self {
            hi: -self.hi,
            lo: -self.lo,
            exponent: self.exponent,
        }
    }
    pub(crate) fn add(self, other: Self) -> Self {
        if self.hi == 0. {
            return other;
        }
        if other.hi == 0. {
            return self;
        }
        let exponent = self.exponent.max(other.exponent);
        let a = libm::scalbn(self.hi, self.exponent - exponent);
        let b = libm::scalbn(other.hi, other.exponent - exponent);
        let sum = a + b;
        let recovered = sum - a;
        let residual = (a - (sum - recovered)) + (b - recovered);
        let tail = residual
            + libm::scalbn(self.lo, self.exponent - exponent)
            + libm::scalbn(other.lo, other.exponent - exponent);
        Self::normalized(sum, tail, exponent)
    }
    pub(crate) fn mul(self, other: Self) -> Self {
        let product = self.hi * other.hi;
        let residual = libm::fma(self.hi, other.hi, -product)
            + self.hi * other.lo
            + self.lo * other.hi
            + self.lo * other.lo;
        Self::normalized(product, residual, self.exponent + other.exponent)
    }
    pub(crate) fn div(self, other: Self) -> Self {
        let quotient = self.hi / other.hi;
        let residual = libm::fma(-quotient, other.hi, self.hi) + self.lo - quotient * other.lo;
        Self::normalized(
            quotient,
            residual / other.hi,
            self.exponent - other.exponent,
        )
    }
    pub(crate) fn value(self) -> f64 {
        libm::scalbn(self.hi + self.lo, self.exponent)
    }
    pub(crate) fn fraction(self) -> f64 {
        if !libm::scalbn(self.hi, self.exponent).is_finite() {
            return f64::INFINITY;
        }
        let fraction = |value: f64| {
            let (_, exponent) = libm::frexp(value);
            if self.exponent + exponent >= 53 {
                0.
            } else {
                libm::scalbn(value, self.exponent) % 1.
            }
        };
        (fraction(self.hi) + fraction(self.lo)) % 1.
    }
}
