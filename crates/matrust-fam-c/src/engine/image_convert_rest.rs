//! Image conversions. Reference values: tool/refs/image/image_convert_rest.py.
use super::image_basic::{self as basic, Img, Kind};
use super::{Engine, Execution, Value};
use crate::{Array, Matrix, NumericClass, Result, TypedArray};

pub fn handles(n: &str) -> bool {
    matches!(
        n,
        "im2gray" | "im2int16" | "im2bw" | "getrangefromclass" | "imsplit"
    )
}
fn kind(v: &Value, name: &str) -> Result<Kind> {
    match v {
        Value::Matrix(_) | Value::Container(Array::Numeric(_)) => Ok(Kind::Double),
        Value::Logical(_) | Value::Container(Array::Logical(_)) => Ok(Kind::Logical),
        Value::Container(Array::Typed(t)) => Ok(Kind::Typed(t.class())),
        _ => Err(format!("{name}: expected a real numeric or logical image")),
    }
}
fn range(k: Kind) -> (f64, f64) {
    match k {
        Kind::Double | Kind::Logical | Kind::Typed(NumericClass::Single) => (0., 1.),
        Kind::Typed(c) => (c.min() as f64, c.max() as f64),
    }
}
// Floor level * span exactly, interpreting the double threshold as its binary value.
fn scaled_integer_threshold(level: f64, lo: i128, hi: i128) -> i128 {
    let bits = level.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = bits & ((1u64 << 52) - 1);
    let (significand, shift) = if exponent == 0 {
        (mantissa, 1074)
    } else {
        (mantissa | (1u64 << 52), 1075 - exponent)
    };
    let product = (hi - lo) as u128 * significand as u128;
    lo + if shift >= 128 {
        0
    } else {
        (product >> shift) as i128
    }
}
fn gray(e: &Engine, mut im: Img, name: &str) -> Result<Img> {
    if !matches!(
        im.kind,
        Kind::Double
            | Kind::Typed(NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16)
    ) {
        return Err(format!(
            "{name}: expected double, single, uint8 or uint16 image"
        ));
    }
    if im.c == 1 {
        return Ok(im);
    }
    if im.c != 3 {
        return Err(format!("{name}: expected an M-by-N-by-3 RGB image"));
    }
    let n = im.h * im.w;
    let mut data = Vec::with_capacity(n);
    for i in 0..n {
        basic::poll(e, i)?;
        data.push(
            0.298936021293775 * im.data[i]
                + 0.587043074451121 * im.data[n + i]
                + 0.114020904255103 * im.data[2 * n + i],
        );
    }
    im.c = 1;
    im.data = data;
    // rgb2gray rounds to the image class before subsequent operations.
    let v = basic::to_value(e, im)?;
    basic::image(e, name, &v)
}
pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    _out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    let max = if name == "im2bw" { 3 } else { 1 };
    if a.is_empty() {
        return Err(format!("{name}: not enough input arguments"));
    }
    if a.len() > max {
        return Err(format!("{name}: too many input arguments"));
    }
    if name != "imsplit" && count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let k = kind(&a[0], name)?;
    if name == "getrangefromclass" {
        let (lo, hi) = range(k);
        return Ok(vec![Value::Matrix(Matrix::from_column_vec(
            1,
            2,
            vec![lo, hi],
        )?)]);
    }
    if name == "im2int16" {
        if !matches!(
            k,
            Kind::Double
                | Kind::Logical
                | Kind::Typed(
                    NumericClass::Single
                        | NumericClass::Int16
                        | NumericClass::Uint8
                        | NumericClass::Uint16
                )
        ) {
            return Err("im2int16: unsupported image class".into());
        }
        if k == Kind::Typed(NumericClass::Int16) {
            return Ok(vec![a[0].clone()]);
        }
        let dims = a[0].dims().into_owned();
        let n = dims
            .iter()
            .try_fold(1usize, |x, &y| x.checked_mul(y))
            .ok_or("im2int16: image size overflow")?;
        if n > super::limits::memory_units(&e.limits) {
            return Err(super::limits::memory_error("im2int16: image", &e.limits));
        }
        let values = basic::numbers(&a[0]).ok_or("im2int16: expected numeric image")?;
        let scale = match k {
            Kind::Typed(NumericClass::Uint8) => 257.,
            Kind::Typed(NumericClass::Uint16) => 1.,
            _ => 65535.,
        };
        let mut data = Vec::with_capacity(n);
        for (i, x) in values.into_iter().enumerate() {
            basic::poll(e, i)?;
            data.push((x * scale - 32768.).clamp(-32768., 32767.));
        }
        let rows = dims[0];
        let cols = n
            .checked_div(rows)
            .unwrap_or_else(|| dims[1..].iter().product());
        return Ok(vec![Value::Container(Array::Typed(
            TypedArray::from_reals(NumericClass::Int16, rows, cols, data.into_iter())?
                .with_dims(&dims)?,
        ))]);
    }
    if name == "imsplit" {
        let dims = a[0].dims();
        if dims.len() > 3 {
            return Err("imsplit: expected an M-by-N-by-K image".into());
        }
        let (h, w, c) = (dims[0], dims[1], dims.get(2).copied().unwrap_or(1));
        if count.max(1) != c {
            return Err(format!(
                "imsplit: number of output arguments must equal the number of image channels ({c})"
            ));
        }
        let n = h.checked_mul(w).ok_or("imsplit: image size overflow")?;
        if n.saturating_mul(c) > super::limits::memory_units(&e.limits) {
            return Err(super::limits::memory_error("imsplit: image", &e.limits));
        }
        if let Value::Container(Array::Typed(t)) = &a[0] {
            let mut result = Vec::with_capacity(c);
            for j in 0..c {
                e.check_cancel()?;
                let indices: Vec<_> = (j * n..(j + 1) * n).collect();
                result.push(Value::Container(Array::Typed(
                    t.select_with_cancel(h, w, &indices, &e.cancel)?,
                )));
            }
            return Ok(result);
        }
        let im = basic::image(e, name, &a[0])?;
        let mut result = Vec::with_capacity(c);
        for j in 0..c {
            e.check_cancel()?;
            result.push(basic::to_value(
                e,
                Img {
                    h,
                    w,
                    c: 1,
                    kind: k,
                    data: im.data[j * n..(j + 1) * n].to_vec(),
                },
            )?);
        }
        return Ok(result);
    }
    let mut im = basic::image(e, name, &a[0])?;
    if name == "im2gray" {
        if im.c == 1 {
            // Still validate the documented class without copying the result.
            if !matches!(
                k,
                Kind::Double
                    | Kind::Typed(
                        NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16
                    )
            ) {
                return Err("im2gray: expected double, single, uint8 or uint16 image".into());
            }
            return Ok(vec![a[0].clone()]);
        }
        return Ok(vec![basic::to_value(e, gray(e, im, name)?)?]);
    }
    let indexed = a.len() >= 2 && a[1].dims().iter().product::<usize>() != 1;
    let level_arg = if indexed { a.get(2) } else { a.get(1) };
    if !indexed && a.len() > 2 {
        return Err("im2bw: too many input arguments".into());
    }
    let level = if let Some(v) = level_arg {
        let x = basic::numbers(v).ok_or("im2bw: level must be a scalar in [0, 1]")?;
        if x.len() != 1 || !(0. ..=1.).contains(&x[0]) {
            return Err("im2bw: level must be a scalar in [0, 1]".into());
        }
        x[0]
    } else {
        0.5
    };
    if indexed {
        if im.c != 1
            || !matches!(
                k,
                Kind::Double
                    | Kind::Typed(
                        NumericClass::Single | NumericClass::Uint8 | NumericClass::Uint16
                    )
            )
        {
            return Err("im2bw: invalid indexed image".into());
        }
        let map = basic::image(e, name, &a[1])?;
        if map.c != 1
            || map.w != 3
            || map.kind != Kind::Double
            || map.h == 0
            || map.data.iter().any(|x| !(0. ..=1.).contains(x))
        {
            return Err(
                "im2bw: colormap must be an N-by-3 double array with values in [0, 1]".into(),
            );
        }
        let offset = if matches!(k, Kind::Double | Kind::Typed(NumericClass::Single)) {
            1.
        } else {
            0.
        };
        let mut data = Vec::with_capacity(im.data.len());
        for (i, &x) in im.data.iter().enumerate() {
            basic::poll(e, i)?;
            let p = x - offset;
            if !p.is_finite() || p.fract() != 0. || p < 0. || p >= map.h as f64 {
                return Err("im2bw: indexed image contains an invalid colormap index".into());
            }
            let j = p as usize;
            data.push(
                0.299 * map.data[j] + 0.587 * map.data[map.h + j] + 0.114 * map.data[2 * map.h + j],
            );
        }
        let (_, hi) = range(k);
        im.data = data.into_iter().map(|v| v * hi).collect();
        let converted = basic::to_value(e, im)?;
        im = basic::image(e, name, &converted)?;
    } else if im.c != 1 {
        im = gray(e, im, name)?;
    }
    if !indexed
        && a[0].dims().len() <= 2
        && let Value::Container(Array::Typed(t)) = &a[0]
        && t.class().is_integer()
    {
        let threshold = scaled_integer_threshold(level, t.class().min(), t.class().max());
        for (i, x) in im.data.iter_mut().enumerate() {
            basic::poll(e, i)?;
            *x = f64::from(t.int(i) > threshold);
        }
        im.kind = Kind::Logical;
        return Ok(vec![basic::to_value(e, im)?]);
    }
    let (lo, hi) = range(im.kind);
    let threshold = lo + level * (hi - lo);
    for (i, x) in im.data.iter_mut().enumerate() {
        basic::poll(e, i)?;
        *x = f64::from(*x > threshold);
    }
    im.kind = Kind::Logical;
    Ok(vec![basic::to_value(e, im)?])
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_convert_rest` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_convert_rest, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_convert_rest::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_convert_rest::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
