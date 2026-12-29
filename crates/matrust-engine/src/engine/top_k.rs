//! The k largest or smallest elements: maxk and mink. `sort` orders the
//! elements; this module takes the first k places of every column, row or page.
use super::{Engine, Execution, Expr, Value};
use crate::syntax::AnonymousFunction;
use crate::{Array, Complex64, ComplexMatrix, Matrix, Result, matrix::MAX_ELEMENTS};

#[derive(Clone, Copy, PartialEq)]
enum Method {
    Auto,
    Real,
    Abs,
}

pub(super) fn handles(name: &str) -> bool {
    matches!(name, "maxk" | "mink")
}

/// [B, I] = maxk(A, k, dim, 'ComparisonMethod', method), and mink.
pub(super) fn outputs(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Option<Vec<Value>>> {
    if !handles(name) {
        return Ok(None);
    }
    if count > 2 {
        return Err("Too many output arguments.".into());
    }
    let is_text = |value: &Value| {
        value.is_character() || matches!(value, Value::Text(_) | Value::QuotedString(_))
    };
    let places = 1 + args.iter().skip(1).take_while(|a| !is_text(a)).count();
    let (given, options) = args.split_at(places.min(args.len()));
    if given.len() < 2 {
        return Err("Not enough input arguments.".into());
    }
    if given.len() > 3 {
        return Err("Too many input arguments.".into());
    }
    let method = method(engine, name, options)?;
    let source = &given[0];
    let dims = source.dims().into_owned();
    let whole = |engine: &Engine, value: &Value, what: &str, least: f64| {
        let number = engine.real_arg(name, value)?.as_scalar()?;
        if number.is_nan() || number < least || (number.is_finite() && number.fract() != 0.) {
            return Err(format!("{name}: {what}"));
        }
        Ok(number.min(MAX_ELEMENTS as f64) as usize)
    };
    let k = whole(
        engine,
        &given[1],
        "the number of elements must be a whole number, zero or more",
        0.,
    )?;
    let dim = match given.get(2) {
        Some(value) => whole(
            engine,
            value,
            "the dimension must be a positive whole number",
            1.,
        )?,
        None => dims.iter().position(|&d| d != 1).map_or(1, |at| at + 1),
    };
    let keys = keys(engine, name, source, method)?;
    let order = Value::Text(if name == "maxk" { "descend" } else { "ascend" }.into());
    let direction = Value::Matrix(Matrix::scalar(dim as f64));
    let mut sorted = engine.call_builtin("sort", vec![keys, direction, order], 2, None, out)?;
    let (Some(Value::Matrix(ranks)), 2) = (sorted.pop(), sorted.len() + 1) else {
        return Err(format!("{name}: this type of input is not supported"));
    };
    // Missing values (NaN, NaT, <undefined>) come first in a descending order,
    // but they are taken only when nothing else is left.
    let missing = missing(engine, sorted.remove(0), out)?;
    let len = dims.get(dim - 1).copied().unwrap_or(1);
    let step: usize = dims.iter().take(dim - 1).product();
    let lanes = ranks.data().len().checked_div(len).unwrap_or(0);
    let kept = k.min(len);
    let total = lanes * kept;
    engine.preflight_elements(total.saturating_mul(2))?;
    let mut places = vec![0.; total];
    let mut ranked = vec![0.; total];
    for lane in 0..lanes {
        if lane % 4096 == 0 {
            engine.check_cancel()?;
        }
        let (block, offset) = (lane / step, lane % step);
        let at = |rank: usize| block * step * len + rank * step + offset;
        let present = (0..len).filter(|&rank| !missing[at(rank)]);
        let absent = (0..len).filter(|&rank| missing[at(rank)]);
        for (slot, rank) in present.chain(absent).take(kept).enumerate() {
            let position = ranks.data()[at(rank)];
            let target = block * step * kept + slot * step + offset;
            ranked[target] = position;
            places[target] = at(position as usize - 1) as f64 + 1.;
        }
    }
    let mut shape = dims;
    if let Some(size) = shape.get_mut(dim - 1) {
        *size = kept;
    }
    let shaped = |data: Vec<f64>| -> Result<Value> {
        let rows = shape[0];
        let cols = shape[1..].iter().product();
        let matrix = Matrix::from_column_vec(rows, cols, data)?;
        Ok(Value::Matrix(matrix.with_dims(&shape)?))
    };
    let picked = pick(engine, source.clone(), shaped(places)?, out)?;
    let mut results = vec![picked];
    if count > 1 {
        results.push(shaped(ranked)?);
    }
    Ok(Some(results))
}

fn missing(engine: &mut Engine, values: Value, out: &mut Execution) -> Result<Vec<bool>> {
    let count = values.dims().iter().product();
    Ok(match &values {
        Value::Matrix(numbers) => numbers.data().iter().map(|x| x.is_nan()).collect(),
        Value::Complex(numbers) => numbers
            .data()
            .iter()
            .map(|z| z.re.is_nan() || z.im.is_nan())
            .collect(),
        Value::Container(Array::Complex(numbers)) => numbers
            .data()
            .iter()
            .map(|z| z.re.is_nan() || z.im.is_nan())
            .collect(),
        Value::Container(Array::Typed(_)) => {
            let numbers = values.matrix(&engine.cancel)?;
            numbers.data().iter().map(|x| x.is_nan()).collect()
        }
        Value::Container(Array::Datetime(_) | Array::Duration(_) | Array::Categorical(_)) => {
            let flags = engine.call_builtin("ismissing", vec![values], 1, None, out)?;
            match flags.first() {
                Some(Value::Logical(flags)) if flags.data().len() == count => {
                    flags.data().iter().map(|&flag| flag != 0).collect()
                }
                _ => vec![false; count],
            }
        }
        _ => vec![false; count],
    })
}

fn method(engine: &Engine, name: &str, options: &[Value]) -> Result<Method> {
    let [option, value] = options else {
        return if options.is_empty() {
            Ok(Method::Auto)
        } else {
            Err(format!(
                "{name}: after the numbers only 'ComparisonMethod' with a value is allowed"
            ))
        };
    };
    let option = engine.text_value(option.clone())?;
    if !option.eq_ignore_ascii_case("ComparisonMethod") {
        return Err(format!("{name}: unknown option '{option}'"));
    }
    match engine
        .text_value(value.clone())?
        .to_ascii_lowercase()
        .as_str()
    {
        "auto" => Ok(Method::Auto),
        "real" => Ok(Method::Real),
        "abs" => Ok(Method::Abs),
        other => Err(format!(
            "{name}: unknown comparison method '{other}'; use 'auto', 'real' or 'abs'"
        )),
    }
}

/// The values to sort in place of `source`.
fn keys(engine: &Engine, name: &str, source: &Value, method: Method) -> Result<Value> {
    let complex = |data: Vec<Complex64>, dims: &[usize]| -> Result<Value> {
        let matrix = ComplexMatrix::from_column_vec(
            dims[0],
            dims[1..].iter().product(),
            data,
            &engine.cancel,
        )?;
        Ok(Value::Complex(matrix.with_dims(dims)?))
    };
    match source {
        Value::Complex(numbers) => match method {
            Method::Auto | Method::Abs => Ok(source.clone()),
            // Real parts first and equal ones by the imaginary part, as places
            // in that order.
            Method::Real => {
                let data = numbers.data();
                let mut order: Vec<usize> = (0..data.len()).collect();
                // Adding zero makes -0 the same as 0.
                let key = |at: usize| (data[at].re + 0., data[at].im + 0.);
                let compare = |a: usize, b: usize| {
                    let (a, b) = (key(a), key(b));
                    a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
                };
                engine.cxr_sort_by(&mut order, compare)?;
                let mut ranks = vec![0.; data.len()];
                let mut rank = 0.;
                for (at, &place) in order.iter().enumerate() {
                    if at == 0 || compare(order[at - 1], place).is_ne() {
                        rank += 1.;
                    }
                    let number = data[place];
                    ranks[place] = if number.re.is_nan() || number.im.is_nan() {
                        f64::NAN
                    } else {
                        rank
                    };
                }
                let dims = numbers.dims();
                let matrix = Matrix::from_column_vec(dims[0], dims[1..].iter().product(), ranks)?;
                Ok(Value::Matrix(matrix.with_dims(&dims)?))
            }
        },
        Value::Matrix(_)
        | Value::Logical(_)
        | Value::Text(_)
        | Value::Container(Array::Typed(_) | Array::Character(_))
            if method == Method::Abs
                || source.is_character()
                || matches!(source, Value::Text(_)) =>
        {
            let numbers = source.clone().matrix(&engine.cancel)?;
            if method != Method::Abs {
                return Ok(Value::Matrix(numbers));
            }
            let data = numbers
                .data()
                .iter()
                .map(|&x| Complex64::new(x, 0.))
                .collect();
            complex(data, &source.dims())
        }
        Value::Matrix(_)
        | Value::Logical(_)
        | Value::Container(
            Array::Typed(_) | Array::Datetime(_) | Array::Duration(_) | Array::Complex(_),
        ) => Ok(source.clone()),
        Value::Container(Array::Categorical(list)) if list.is_ordinal() => Ok(source.clone()),
        Value::Container(Array::Categorical(_)) => Err(format!(
            "{name}: the categories have no order; make the array ordinal"
        )),
        _ => Err(format!(
            "{name}: the first input must be numbers, characters, dates, durations or ordinal categories"
        )),
    }
}

/// source(places)
fn pick(engine: &mut Engine, source: Value, places: Value, out: &mut Execution) -> Result<Value> {
    let call = AnonymousFunction {
        params: vec!["source".into(), "places".into()],
        body: Expr::Call("source".into(), vec![Expr::Name("places".into())]),
        text: String::new(),
    };
    let mut values =
        engine.call_anonymous(&call, &[], None, vec![source, places], 1, None, false, out)?;
    Ok(values.remove(0))
}
