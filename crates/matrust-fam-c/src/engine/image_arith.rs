//! Image arithmetic (IPT batch B13): imadd, imsubtract, immultiply, imdivide,
//! imabsdiff, imlincomb, imapplymatrix and intlut, implemented from the public
//! MathWorks function pages (behaviour only). Every result is computed in
//! double and converted once to the output class: integers round half away
//! from zero and saturate (NaN to 0), single rounds to nearest. Expected values:
//! tool/refs/image/image_arith.py (NumPy).
use super::image_basic as basic;
use super::{Engine, Execution, Value};
use crate::{Array, LogicalMatrix, Matrix, NumericClass, Result, TypedArray};

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "imadd"
            | "imsubtract"
            | "immultiply"
            | "imdivide"
            | "imabsdiff"
            | "imlincomb"
            | "imapplymatrix"
            | "intlut"
    )
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let value = match name {
        "imadd" | "imsubtract" | "immultiply" | "imdivide" | "imabsdiff" => binary(e, name, a)?,
        "imlincomb" => lincomb(e, a)?,
        "imapplymatrix" => apply_matrix(e, a)?,
        "intlut" => lut(e, a)?,
        _ => unreachable!(),
    };
    e.check_cancel()?;
    Ok(vec![value])
}

/// Storage class of an argument or result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Double,
    Logical,
    Typed(NumericClass),
}

impl Class {
    fn name(self) -> &'static str {
        match self {
            Self::Double => "double",
            Self::Logical => "logical",
            Self::Typed(c) => c.name(),
        }
    }
    fn parse(text: &str) -> Option<Self> {
        match text {
            "double" => Some(Self::Double),
            _ => NumericClass::parse(text).map(Self::Typed),
        }
    }
}

/// A real numeric or logical N-D array read as doubles.
struct Arr {
    dims: Vec<usize>,
    class: Class,
    data: Vec<f64>,
}

impl Arr {
    fn is_double_scalar(&self) -> bool {
        self.class == Class::Double && self.data.len() == 1
    }
}

fn arity(name: &str, a: &[Value], lo: usize, hi: usize) -> Result<()> {
    if a.len() < lo {
        Err(format!("{name}: not enough input arguments"))
    } else if a.len() > hi {
        Err(format!("{name}: too many input arguments"))
    } else {
        Ok(())
    }
}

fn class_of(e: &Engine, value: &Value) -> String {
    value
        .clone()
        .array(&e.cancel)
        .map(|a| a.class().to_owned())
        .unwrap_or_else(|_| "unknown".into())
}

fn read(e: &Engine, name: &str, what: &str, value: &Value) -> Result<Arr> {
    let dims = value.dims().into_owned();
    let max = super::limits::memory_units(&e.limits);
    let n = dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d));
    if n.is_none_or(|n| n > max) {
        return Err(super::limits::memory_error(
            &format!("{name}: {what}"),
            &e.limits,
        ));
    }
    let (class, data) = match value {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => {
            (Class::Double, m.data().to_vec())
        }
        Value::Logical(l) | Value::Container(Array::Logical(l)) => (
            Class::Logical,
            l.data().iter().map(|&b| f64::from(b)).collect(),
        ),
        Value::Container(Array::Typed(t)) => (Class::Typed(t.class()), t.to_f64_vec_within(max)?),
        Value::Complex(_) | Value::Container(Array::Complex(_)) => {
            return Err(format!("{name}: {what} must be real"));
        }
        Value::Container(Array::Sparse(_)) => {
            return Err(format!("{name}: {what} must not be sparse"));
        }
        other => {
            return Err(format!(
                "{name}: {what} must be a numeric or logical array, not {}",
                class_of(e, other)
            ));
        }
    };
    Ok(Arr { dims, class, data })
}

/// Builds the result in `class` (one rounding/saturation for integers).
fn store(e: &Engine, class: Class, dims: &[usize], data: Vec<f64>) -> Result<Value> {
    let rows = dims.first().copied().unwrap_or(1);
    let cols = dims.iter().skip(1).product::<usize>();
    Ok(match class {
        Class::Double => Value::Matrix(Matrix::from_column_vec(rows, cols, data)?.with_dims(dims)?),
        Class::Logical => Value::Logical(
            LogicalMatrix::from_column_vec(
                rows,
                cols,
                data.iter()
                    .map(|&v| u8::from(v != 0. && !v.is_nan()))
                    .collect(),
                &e.cancel,
            )?
            .with_dims(dims)?,
        ),
        Class::Typed(c) => Value::Container(Array::Typed(
            TypedArray::from_reals(c, rows, cols, data.into_iter())?.with_dims(dims)?,
        )),
    })
}

/// Applies `f` elementwise with periodic cancellation polls.
fn map2(
    e: &Engine,
    x: &[f64],
    y: impl Fn(usize) -> f64,
    f: impl Fn(f64, f64) -> f64,
) -> Result<Vec<f64>> {
    let mut z = Vec::with_capacity(x.len());
    for (i, &v) in x.iter().enumerate() {
        basic::poll(e, i)?;
        z.push(f(v, y(i)));
    }
    Ok(z)
}

/// `v` as an exact integer when it is finite, integer-valued and within the
/// 64-bit range; otherwise None (such operands keep the double path).
fn exact_int(v: f64) -> Option<i128> {
    (v.is_finite() && v.fract() == 0. && v.abs() <= u64::MAX as f64).then_some(v as i128)
}

/// imadd / imsubtract / immultiply / imdivide / imabsdiff.
fn binary(e: &Engine, name: &str, a: &[Value]) -> Result<Value> {
    arity(name, a, 2, if name == "imadd" { 3 } else { 2 })?;
    let x = read(e, name, "X", &a[0])?;
    let y = read(e, name, "Y", &a[1])?;
    let same_size = x.dims == y.dims;
    let logical_x = x.class == Class::Logical;
    let logical_y = y.class == Class::Logical;
    // Default result class and whether the operands are compatible.
    let (ok, class) = if name == "immultiply" && (logical_x || logical_y) {
        // Logical times logical stays logical; a logical mask times numeric
        // data keeps the numeric class.
        match (logical_x, logical_y) {
            (true, true) => (same_size, Class::Logical),
            (true, false) => (same_size || y.is_double_scalar(), y.class),
            _ => (same_size, x.class),
        }
    } else {
        let ok = (x.class == y.class && same_size) || (name != "imabsdiff" && y.is_double_scalar());
        let class = if logical_x { Class::Double } else { x.class };
        (ok, class)
    };
    if !ok {
        return Err(if name == "imabsdiff" {
            format!("{name}: X and Y must have the same size and class")
        } else {
            format!(
                "{name}: X and Y must have the same size and class, or Y must be a double scalar"
            )
        });
    }
    let class = match a.get(2) {
        Some(v) => output_class(e, name, v)?,
        None => class,
    };
    // Preserve all bits of wide integer operands through arithmetic and
    // saturation when every operand is integer-valued; a fractional or
    // nonfinite Y keeps the double path.
    let ty = match &a[1] {
        Value::Container(Array::Typed(t)) if t.is_integer() => Some(t),
        _ => None,
    };
    if matches!(
        x.class,
        Class::Typed(NumericClass::Int64 | NumericClass::Uint64)
    ) && matches!(class, Class::Typed(c) if c.is_integer())
        && (ty.is_some() || y.data.iter().all(|&v| exact_int(v).is_some()))
    {
        let Value::Container(Array::Typed(tx)) = &a[0] else {
            unreachable!()
        };
        let Class::Typed(out_class) = class else {
            unreachable!()
        };
        let mut values = Vec::with_capacity(x.data.len());
        for i in 0..x.data.len() {
            basic::poll(e, i)?;
            let p = tx.int(i);
            // Y is the same size as X, or a scalar broadcast over X.
            let j = if same_size { i } else { 0 };
            let q = match ty {
                Some(t) => t.int(j),
                None => exact_int(y.data[j]).unwrap_or_default(),
            };
            let z = match name {
                "imadd" => p.saturating_add(q),
                "imsubtract" => p.saturating_sub(q),
                "immultiply" => p.saturating_mul(q),
                "imdivide" if q == 0 => {
                    if p == 0 {
                        0
                    } else if p < 0 {
                        i128::MIN
                    } else {
                        i128::MAX
                    }
                }
                "imdivide" => {
                    let d = p / q;
                    let r = p % q;
                    if r.unsigned_abs() * 2 >= q.unsigned_abs() {
                        d + if (p < 0) == (q < 0) { 1 } else { -1 }
                    } else {
                        d
                    }
                }
                _ => p.saturating_sub(q).saturating_abs(),
            };
            values.push(z);
        }
        let rows = x.dims[0];
        let cols = x.dims.iter().skip(1).product();
        return Ok(Value::Container(Array::Typed(
            TypedArray::from_ints(out_class, rows, cols, values.into_iter())?.with_dims(&x.dims)?,
        )));
    }
    let y_double = y.class;
    let mut ys = y.data;
    // Mixed single/double arithmetic happens in single: the double scalar is
    // converted first, as single(X) + Y does.
    if y_double == Class::Double && ys.len() == 1 && x.class == Class::Typed(NumericClass::Single) {
        ys[0] = ys[0] as f32 as f64;
    }
    let scalar = ys.len() == 1 && !same_size;
    let yv = |i: usize| if scalar { ys[0] } else { ys[i] };
    let z = match name {
        "imadd" => map2(e, &x.data, yv, |p, q| p + q)?,
        "imsubtract" => map2(e, &x.data, yv, |p, q| p - q)?,
        "immultiply" => map2(e, &x.data, yv, |p, q| p * q)?,
        "imdivide" => map2(e, &x.data, yv, |p, q| p / q)?,
        _ => map2(e, &x.data, yv, |p, q| (p - q).abs())?,
    };
    store(e, class, &x.dims, z)
}

/// A numeric output class name ('double', 'single' or an integer class).
fn output_class(e: &Engine, name: &str, v: &Value) -> Result<Class> {
    let text = basic::text(e, v)
        .ok_or_else(|| format!("{name}: the output class must be a class name text"))?;
    Class::parse(&text).ok_or_else(|| {
        format!("{name}: the output class must be 'double', 'single' or an integer class name, not '{text}'")
    })
}

/// imlincomb(K1,A1,...,Kn,An[,K][,outclass]).
fn lincomb(e: &Engine, a: &[Value]) -> Result<Value> {
    const NAME: &str = "imlincomb";
    let (numeric, class) = match a.last() {
        Some(v) if basic::text(e, v).is_some() => {
            (&a[..a.len() - 1], Some(output_class(e, NAME, v)?))
        }
        _ => (a, None),
    };
    if numeric.len() < 2 {
        return Err(format!("{NAME}: not enough input arguments"));
    }
    let scalar = |i: usize, v: &Value| -> Result<f64> {
        match v {
            Value::Matrix(m) | Value::Container(Array::Numeric(m)) if m.data().len() == 1 => {
                Ok(m.data()[0])
            }
            _ => Err(format!(
                "{NAME}: coefficient K{} must be a real double scalar",
                i + 1
            )),
        }
    };
    let pairs = numeric.len() / 2;
    let offset = if numeric.len() % 2 == 1 {
        let last = &numeric[numeric.len() - 1];
        Some(
            scalar(pairs, last)
                .map_err(|_| format!("{NAME}: offset K must be a real double scalar"))?,
        )
    } else {
        None
    };
    let mut ks = Vec::with_capacity(pairs);
    let mut images: Vec<Arr> = Vec::with_capacity(pairs);
    for j in 0..pairs {
        if basic::text(e, &numeric[2 * j]).is_some()
            || basic::text(e, &numeric[2 * j + 1]).is_some()
        {
            return Err(format!(
                "{NAME}: the output class must be the last argument"
            ));
        }
        ks.push(scalar(j, &numeric[2 * j])?);
        let image = read(e, NAME, &format!("A{}", j + 1), &numeric[2 * j + 1])?;
        if let Some(first) = images.first()
            && (first.class != image.class || first.dims != image.dims)
        {
            return Err(format!(
                "{NAME}: all images must have the same size and class (A{} differs from A1)",
                j + 1
            ));
        }
        images.push(image);
    }
    let first = &images[0];
    let class = class.unwrap_or(if first.class == Class::Logical {
        Class::Double
    } else {
        first.class
    });
    let n = first.data.len();
    // Exact integer sums only when every coefficient is integer-valued.
    let coeffs = ks.iter().map(|&v| exact_int(v)).collect::<Option<Vec<_>>>();
    let bias = exact_int(offset.unwrap_or(0.));
    if let (Some(coeffs), Some(bias)) = (coeffs, bias)
        && matches!(
            first.class,
            Class::Typed(NumericClass::Int64 | NumericClass::Uint64)
        )
        && matches!(class, Class::Typed(c) if c.is_integer())
    {
        let inputs = (0..pairs)
            .map(|j| match &numeric[2 * j + 1] {
                Value::Container(Array::Typed(t)) => t,
                _ => unreachable!(),
            })
            .collect::<Vec<_>>();
        let Class::Typed(out_class) = class else {
            unreachable!()
        };
        let mut result = Vec::with_capacity(n);
        for i in 0..n {
            basic::poll(e, i)?;
            let mut value = bias;
            for (k, input) in coeffs.iter().zip(&inputs) {
                value = value.saturating_add(k.saturating_mul(input.int(i)));
            }
            result.push(value);
        }
        return Ok(Value::Container(Array::Typed(
            TypedArray::from_ints(
                out_class,
                first.dims[0],
                first.dims.iter().skip(1).product(),
                result.into_iter(),
            )?
            .with_dims(&first.dims)?,
        )));
    }
    let mut z = Vec::with_capacity(n);
    for i in 0..n {
        basic::poll(e, i)?;
        let mut s = 0.;
        for (k, image) in ks.iter().zip(&images) {
            s += k * image.data[i];
        }
        if let Some(c) = offset {
            s += c;
        }
        z.push(s);
    }
    store(e, class, &first.dims, z)
}

/// imapplymatrix(M,X[,C][,outputType]): Y(i,j,:) = M*X(i,j,:) + C.
fn apply_matrix(e: &Engine, a: &[Value]) -> Result<Value> {
    const NAME: &str = "imapplymatrix";
    arity(NAME, a, 2, 4)?;
    let (rest, class) = match a.last() {
        Some(v) if a.len() > 2 && basic::text(e, v).is_some() => {
            let text = basic::text(e, v).unwrap_or_default();
            let class = match text.as_str() {
                "double" | "single" | "uint8" | "int8" | "uint16" | "int16" | "uint32" | "int32" => {
                    Class::parse(&text)
                }
                _ => None,
            }
            .ok_or_else(|| {
                format!("{NAME}: output type must be 'double', 'single', 'uint8', 'int8', 'uint16', 'int16', 'uint32' or 'int32', not '{text}'")
            })?;
            (&a[..a.len() - 1], Some(class))
        }
        _ => (a, None),
    };
    if rest.len() > 3 {
        return Err(format!("{NAME}: too many input arguments"));
    }
    let m = read(e, NAME, "M", &rest[0])?;
    if m.dims.len() != 2 || m.class == Class::Logical {
        return Err(format!("{NAME}: M must be a real numeric Q-by-P matrix"));
    }
    let x = read(e, NAME, "X", &rest[1])?;
    if x.dims.len() > 3 {
        return Err(format!(
            "{NAME}: X must be an M-by-N-by-P array, not a {}-D array",
            x.dims.len()
        ));
    }
    let (h, w) = (x.dims[0], x.dims[1]);
    let p = x.dims.get(2).copied().unwrap_or(1);
    let q = m.dims[0];
    if m.dims[1] != p {
        return Err(format!(
            "{NAME}: M must have size(X,3) = {p} columns, not {}",
            m.dims[1]
        ));
    }
    let offset = match rest.get(2) {
        Some(v) => {
            let c = read(e, NAME, "C", v)?;
            if c.class == Class::Logical
                || c.data.len() != q
                || c.dims.iter().filter(|&&d| d != 1).count() > 1
            {
                return Err(format!(
                    "{NAME}: C must be a numeric vector with size(M,1) = {q} elements"
                ));
            }
            c.data
        }
        None => vec![0.; q],
    };
    basic::admit(NAME, h, w, q)?;
    let plane = h * w;
    let max = super::limits::memory_units(&e.limits);
    if plane.saturating_mul(q) > max {
        return Err(super::limits::memory_error(
            &format!("{NAME}: the {h}-by-{w}-by-{q} output"),
            &e.limits,
        ));
    }
    let class = class.unwrap_or(if x.class == Class::Logical {
        Class::Double
    } else {
        x.class
    });
    let dims = if q == 1 { vec![h, w] } else { vec![h, w, q] };
    // Exact integer sums only when every M and C entry is integer-valued.
    let coeffs = m
        .data
        .iter()
        .map(|&v| exact_int(v))
        .collect::<Option<Vec<_>>>();
    let bias = offset
        .iter()
        .map(|&v| exact_int(v))
        .collect::<Option<Vec<_>>>();
    if let (Some(coeffs), Some(bias)) = (coeffs, bias)
        && matches!(
            x.class,
            Class::Typed(NumericClass::Int64 | NumericClass::Uint64)
        )
        && matches!(class, Class::Typed(c) if c.is_integer())
    {
        let Value::Container(Array::Typed(input)) = &rest[1] else {
            unreachable!()
        };
        let Class::Typed(out_class) = class else {
            unreachable!()
        };
        let mut result = Vec::with_capacity(plane * q);
        for r in 0..q {
            for i in 0..plane {
                basic::poll(e, i)?;
                let mut value = bias[r];
                for k in 0..p {
                    value = value
                        .saturating_add(coeffs[k * q + r].saturating_mul(input.int(k * plane + i)));
                }
                result.push(value);
            }
        }
        return Ok(Value::Container(Array::Typed(
            TypedArray::from_ints(out_class, h, w * q, result.into_iter())?.with_dims(&dims)?,
        )));
    }
    let mut out = vec![0.; plane * q];
    for r in 0..q {
        let dst = &mut out[r * plane..(r + 1) * plane];
        for k in 0..p {
            basic::poll_column(e, r * p + k, plane)?;
            let coef = m.data[k * q + r];
            let src = &x.data[k * plane..(k + 1) * plane];
            for (d, &s) in dst.iter_mut().zip(src) {
                *d += coef * s;
            }
        }
        if offset[r] != 0. {
            for d in dst.iter_mut() {
                *d += offset[r];
            }
        }
    }
    store(e, class, &dims, out)
}

/// intlut(A,LUT): B(k) = LUT(A(k) - intmin(class(A)) + 1).
fn lut(e: &Engine, a: &[Value]) -> Result<Value> {
    const NAME: &str = "intlut";
    arity(NAME, a, 2, 2)?;
    let x = read(e, NAME, "A", &a[0])?;
    let (class, offset, size) = match x.class {
        Class::Typed(NumericClass::Uint8) => (NumericClass::Uint8, 0., 256),
        Class::Typed(NumericClass::Int8) => (NumericClass::Int8, 128., 256),
        Class::Typed(NumericClass::Uint16) => (NumericClass::Uint16, 0., 65536),
        Class::Typed(NumericClass::Int16) => (NumericClass::Int16, 32768., 65536),
        other => {
            return Err(format!(
                "{NAME}: A must be of class int8, uint8, int16 or uint16, not {}",
                other.name()
            ));
        }
    };
    let table = read(e, NAME, "LUT", &a[1])?;
    if table.class != Class::Typed(class) {
        return Err(format!(
            "{NAME}: LUT must be of the same class as A ({}), not {}",
            class.name(),
            table.class.name()
        ));
    }
    let vector = table.dims.len() == 2 && table.dims.contains(&1);
    if !vector || table.data.len() != size {
        return Err(format!(
            "{NAME}: LUT must be a vector with {size} elements for {} A",
            class.name()
        ));
    }
    let mut z = Vec::with_capacity(x.data.len());
    for (i, &v) in x.data.iter().enumerate() {
        basic::poll(e, i)?;
        z.push(table.data[(v + offset) as usize]);
    }
    store(e, Class::Typed(class), &x.dims, z)
}
