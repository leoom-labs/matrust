//! Signal values and dimensions. A signal is a real double array stored
//! column-major; a 1-D signal of width n (a scalar is width 1) is kept as an
//! n-by-1 buffer and told apart from an n-by-1 matrix signal by its [`Dims`].
//! Data types (stage 2 e2) are a per-port tag, [`DType`]: the values stay
//! `f64` and are quantized into the type after their block runs.
use std::fmt;

/// Dimensions of a signal: a 1-D vector of `width` elements or a matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dims {
    Vector(usize),
    Matrix(usize, usize),
}

impl Dims {
    pub const SCALAR: Dims = Dims::Vector(1);

    pub fn len(self) -> usize {
        match self {
            Dims::Vector(n) => n,
            Dims::Matrix(r, c) => r * c,
        }
    }
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
    /// One element (a 1-D scalar or a 1-by-1 matrix).
    pub fn is_scalar(self) -> bool {
        self.len() == 1
    }
    pub fn rows(self) -> usize {
        match self {
            Dims::Vector(n) => n,
            Dims::Matrix(r, _) => r,
        }
    }
    pub fn cols(self) -> usize {
        match self {
            Dims::Vector(_) => 1,
            Dims::Matrix(_, c) => c,
        }
    }
    /// Dimensions of a parameter value: a row or column vector is a 1-D
    /// signal when `vector_1d` is set (the "Interpret vector parameters as
    /// 1-D" rule); a scalar is always 1-D.
    pub fn of_param(rows: usize, cols: usize, vector_1d: bool) -> Dims {
        if rows * cols == 1 || (vector_1d && (rows == 1 || cols == 1)) {
            Dims::Vector(rows * cols)
        } else {
            Dims::Matrix(rows, cols)
        }
    }
}

impl fmt::Display for Dims {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Dims::Vector(n) => write!(f, "[{n}]"),
            Dims::Matrix(r, c) => write!(f, "[{r}x{c}]"),
        }
    }
}

/// The common dimensions of two operands after scalar expansion: a scalar
/// takes the other operand's dimensions, equal dimensions stay, and a 1-D
/// vector of n elements combines with an n-by-1 or 1-by-n matrix (the vector
/// is converted, as the vector/matrix input conversion does).
pub fn expand(a: Dims, b: Dims) -> Result<Dims, String> {
    if a == b {
        return Ok(a);
    }
    if a.is_scalar() {
        return Ok(b);
    }
    if b.is_scalar() {
        return Ok(a);
    }
    match (a, b) {
        (Dims::Vector(n), Dims::Matrix(r, c)) | (Dims::Matrix(r, c), Dims::Vector(n))
            if (r == 1 || c == 1) && r * c == n =>
        {
            Ok(Dims::Matrix(r, c))
        }
        _ => Err(format!("signal dimensions {a} and {b} do not match")),
    }
}

/// [`expand`] over a list; a scalar when the list is empty.
pub fn expand_all(dims: impl IntoIterator<Item = Dims>) -> Result<Dims, String> {
    dims.into_iter().try_fold(Dims::SCALAR, expand)
}

/// Element `i` of a buffer with scalar expansion: a one-element buffer gives
/// its element for every `i`. An empty buffer reads as 0.
#[inline]
pub fn at(data: &[f64], i: usize) -> f64 {
    match data.len() {
        1 => data[0],
        _ => data.get(i).copied().unwrap_or(0.),
    }
}

/// One signal value. A complex signal (stage 2 q4) keeps its imaginary
/// parts in `im`, of the length of `data`; `im` is empty for a real signal,
/// so real models keep their single buffer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signal {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<f64>,
    pub im: Vec<f64>,
}

impl Signal {
    pub fn zeros(dims: Dims) -> Self {
        Self {
            rows: dims.rows(),
            cols: dims.cols(),
            data: vec![0.; dims.len()],
            im: Vec::new(),
        }
    }
    /// A complex signal of zeros (both parts).
    pub fn complex_zeros(dims: Dims) -> Self {
        Self {
            im: vec![0.; dims.len()],
            ..Self::zeros(dims)
        }
    }
    pub fn is_complex(&self) -> bool {
        !self.im.is_empty()
    }
    pub fn len(&self) -> usize {
        self.data.len()
    }
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

/// The data type of a signal (stage 2 e2). Values stay `f64` in the store;
/// a non-double port is quantized after its block runs, so a value is always
/// one the type can hold (int64/uint64 exactly up to 2^53).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DType {
    #[default]
    Double,
    Boolean,
    /// `single` or an integer class.
    Typed(crate::typed_array::NumericClass),
}

impl DType {
    /// A built-in Simulink data type name: 'double', 'single', 'boolean',
    /// 'int8' .. 'uint64', and fixdt('double') / fixdt('single') (the
    /// block default of some rows). None for anything else ('Inherit: ...',
    /// other 'fixdt(...)', bus and enum types).
    pub fn parse(text: &str) -> Option<DType> {
        let text = text.trim();
        let inner = text
            .strip_prefix("fixdt(")
            .and_then(|r| r.strip_suffix(')'))
            .map(|r| r.trim().trim_matches(|c| c == '\'' || c == '"'));
        match inner.unwrap_or(text) {
            "double" => Some(DType::Double),
            "single" if inner.is_some() => {
                crate::typed_array::NumericClass::parse("single").map(DType::Typed)
            }
            _ if inner.is_some() => None,
            "boolean" | "logical" => Some(DType::Boolean),
            t => crate::typed_array::NumericClass::parse(t).map(DType::Typed),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            DType::Double => "double",
            DType::Boolean => "boolean",
            DType::Typed(c) => c.name(),
        }
    }
    pub fn is_integer(self) -> bool {
        matches!(self, DType::Typed(c) if c.is_integer())
    }
    /// The type of an operation on two types, as MATLAB combines classes:
    /// double (and boolean) take the other type, single gives way to an
    /// integer, two different integer classes are refused.
    pub fn combine(a: DType, b: DType) -> Result<DType, String> {
        Ok(match (a, b) {
            _ if a == b => a,
            (DType::Double | DType::Boolean, x) | (x, DType::Double | DType::Boolean) => x,
            (DType::Typed(x), DType::Typed(y)) if !x.is_integer() => DType::Typed(y),
            (DType::Typed(x), DType::Typed(y)) if !y.is_integer() => DType::Typed(x),
            _ => {
                return Err(format!(
                    "inputs of data types {} and {} cannot be combined (integer types must match)",
                    a.name(),
                    b.name()
                ));
            }
        })
    }
}

/// How a block rounds a value into an integer type (its 'Integer rounding
/// mode' parameter).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    Ceiling,
    /// Half to even.
    Convergent,
    Floor,
    /// Half towards +inf.
    Nearest,
    /// Half away from zero (MATLAB's integer conversion).
    Round,
    /// Towards zero ('Zero'; 'Simplest' rounds like it for built-in types).
    Zero,
}

impl Rounding {
    pub fn parse(text: &str) -> Option<Rounding> {
        Some(match text.trim().to_ascii_lowercase().as_str() {
            "ceiling" => Rounding::Ceiling,
            "convergent" => Rounding::Convergent,
            "floor" => Rounding::Floor,
            "nearest" => Rounding::Nearest,
            "round" => Rounding::Round,
            "zero" | "simplest" => Rounding::Zero,
            _ => return None,
        })
    }
    pub fn apply(self, v: f64) -> f64 {
        match self {
            Rounding::Ceiling => v.ceil(),
            Rounding::Convergent => {
                let r = v.round();
                if (v - v.trunc()).abs() == 0.5 && r % 2. != 0. {
                    r - v.signum()
                } else {
                    r
                }
            }
            Rounding::Floor => v.floor(),
            Rounding::Nearest => (v + 0.5).floor(),
            Rounding::Round => v.round(),
            Rounding::Zero => v.trunc(),
        }
    }
}

/// How a port's values are brought into its data type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quantize {
    pub dtype: DType,
    pub rounding: Rounding,
    /// Saturate on integer overflow; off: wrap (two's complement).
    pub saturate: bool,
}

impl Quantize {
    /// No change (double).
    pub const NONE: Quantize = Quantize {
        dtype: DType::Double,
        rounding: Rounding::Round,
        saturate: true,
    };
    pub fn is_none(&self) -> bool {
        self.dtype == DType::Double
    }
    /// Brings every value into the type: single rounds to the nearest
    /// `f32`, boolean is 1 for nonzero, an integer rounds by the mode and
    /// then saturates or wraps.
    pub fn apply(&self, data: &mut [f64]) {
        match self.dtype {
            DType::Double => {}
            DType::Boolean => data
                .iter_mut()
                .for_each(|v| *v = f64::from(u8::from(*v != 0.))),
            DType::Typed(c) if !c.is_integer() => {
                data.iter_mut().for_each(|v| *v = f64::from(*v as f32))
            }
            DType::Typed(c) => {
                let (lo, hi) = (c.min(), c.max());
                let span = hi - lo + 1;
                for v in data.iter_mut() {
                    if v.is_nan() {
                        *v = 0.;
                        continue;
                    }
                    // Values beyond i128 saturate in the cast; wrapping them
                    // is meaningless anyway.
                    let r = self.rounding.apply(*v) as i128;
                    let q = if self.saturate {
                        r.clamp(lo, hi)
                    } else {
                        (r - lo).rem_euclid(span) + lo
                    };
                    *v = q as f64;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixdt_double_and_single_are_the_built_in_types() {
        assert_eq!(DType::parse("fixdt('double')"), Some(DType::Double));
        assert_eq!(DType::parse(" fixdt( \"double\" ) "), Some(DType::Double));
        assert_eq!(DType::parse("fixdt('single')"), DType::parse("single"));
        assert_eq!(DType::parse("fixdt(1,16,2)"), None);
        assert_eq!(DType::parse("fixdt('boolean')"), None);
    }

    #[test]
    fn scalars_expand_and_mismatches_are_named() {
        let v3 = Dims::Vector(3);
        assert_eq!(expand(Dims::SCALAR, v3), Ok(v3));
        assert_eq!(expand(v3, Dims::Matrix(1, 1)), Ok(v3));
        assert_eq!(expand(v3, Dims::Matrix(3, 1)), Ok(Dims::Matrix(3, 1)));
        assert_eq!(expand(Dims::Matrix(1, 3), v3), Ok(Dims::Matrix(1, 3)));
        let e = expand(v3, Dims::Matrix(2, 2)).unwrap_err();
        assert!(e.contains("[3]") && e.contains("[2x2]"), "{e}");
        assert_eq!(expand_all([]), Ok(Dims::SCALAR));
        assert_eq!(expand_all([Dims::SCALAR, v3, v3]), Ok(v3));
    }

    #[test]
    fn parameter_vectors_are_one_dimensional_on_request() {
        assert_eq!(Dims::of_param(1, 3, true), Dims::Vector(3));
        assert_eq!(Dims::of_param(3, 1, false), Dims::Matrix(3, 1));
        assert_eq!(Dims::of_param(1, 1, false), Dims::SCALAR);
        assert_eq!(Dims::of_param(2, 2, true), Dims::Matrix(2, 2));
        assert_eq!(at(&[7.], 5), 7.);
        assert_eq!(at(&[1., 2.], 1), 2.);
        assert_eq!(at(&[], 0), 0.);
    }
}
