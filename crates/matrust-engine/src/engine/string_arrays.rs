//! Array functions of string arrays. Every string gets a number, the numeric
//! function does the work, and the numbers in its answer pick the strings.
use super::string_class::{is_string, value};
use super::{Engine, Execution, Value};
use crate::{Array, Matrix, Result, StringArray};
use std::sync::Arc;

type Text = Option<Arc<str>>;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Put arrays side by side: the same as square brackets.
    Join,
    /// Move or repeat elements, whatever their text is.
    Move,
    /// Put the elements in order.
    Order,
    /// Compare the elements of two arrays.
    Sets,
}

fn kind(name: &str, args: &[Value]) -> Option<Kind> {
    let first = args.first().is_some_and(is_string);
    let joins = |parts: &[Value]| {
        parts.iter().any(is_string)
            && parts.iter().all(|part| {
                is_string(part)
                    || part.is_character()
                    || matches!(
                        part,
                        Value::Matrix(_)
                            | Value::Logical(_)
                            | Value::Complex(_)
                            | Value::Container(Array::Typed(_))
                    )
            })
    };
    let text = |part: &Value| {
        is_string(part) || part.is_character() || matches!(part, Value::Container(Array::Cell(_)))
    };
    match name {
        "horzcat" | "vertcat" => joins(args).then_some(Kind::Join),
        "cat" => (args.len() > 1 && joins(&args[1..])).then_some(Kind::Join),
        "repmat" | "reshape" | "flip" | "fliplr" | "flipud" | "flipdim" | "permute" | "rot90"
        | "repelem" | "ipermute" | "shiftdim" => first.then_some(Kind::Move),
        "sort" | "sortrows" | "issorted" | "unique" => first.then_some(Kind::Order),
        "ismember" | "union" | "intersect" | "setdiff" | "setxor" => {
            (args.len() > 1 && args[..2].iter().any(is_string) && args[..2].iter().all(text))
                .then_some(Kind::Sets)
        }
        _ => None,
    }
}

/// Whether `outputs` answers this call.
pub(super) fn handles(name: &str, args: &[Value]) -> bool {
    kind(name, args).is_some()
}

/// The outputs of a call with string arrays; `None` when the call has none or
/// the function is not one of these.
pub(super) fn outputs(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Option<Vec<Value>>> {
    let Some(kind) = kind(name, args) else {
        return Ok(None);
    };
    engine.check_cancel()?;
    if kind == Kind::Join {
        if count > 1 {
            return Err("Too many output arguments.".into());
        }
        return join(engine, name, args).map(|joined| Some(vec![joined]));
    }
    let given = if kind == Kind::Sets { 2 } else { 1 };
    let arrays = args[..given]
        .iter()
        .map(|part| engine.str_convert(part))
        .collect::<Result<Vec<_>>>()?;
    let (numbers, texts) = if kind == Kind::Move {
        let places = (1..=arrays[0].len()).map(|place| place as f64).collect();
        (vec![places], arrays[0].data().to_vec())
    } else {
        ranks(engine, &arrays)?
    };
    let mut values = args.to_vec();
    for ((array, numbers), slot) in arrays.iter().zip(numbers).zip(&mut values) {
        *slot = Value::Matrix(Matrix::from_column_vec(
            array.rows(),
            array.cols(),
            numbers,
        )?);
    }
    let mut results = engine.call_builtin(name, values, count, None, out)?;
    if !matches!(name, "ismember" | "issorted")
        && let Some(first) = results.first_mut()
    {
        *first = pick(engine, name, first, &texts)?;
    }
    Ok(Some(results))
}

fn join(engine: &mut Engine, name: &str, args: &[Value]) -> Result<Value> {
    let (vertical, parts) = match name {
        "horzcat" => (false, args),
        "vertcat" => (true, args),
        _ => {
            let dim = engine.real_arg(name, &args[0])?.as_scalar()?;
            if dim != 1. && dim != 2. {
                return Err("cat: string arrays have two dimensions only".into());
            }
            (dim == 1., &args[1..])
        }
    };
    engine.concatenate_values(if vertical {
        parts.iter().map(|part| vec![part.clone()]).collect()
    } else {
        vec![parts.to_vec()]
    })
}

/// The place of every string in the sorted list of different strings, for each
/// array, and that list. A missing string is NaN: both sort to the end and
/// equal nothing.
fn ranks(engine: &Engine, arrays: &[StringArray]) -> Result<(Vec<Vec<f64>>, Vec<Text>)> {
    let mut texts: Vec<Arc<str>> = arrays
        .iter()
        .flat_map(|array| array.data().iter().flatten().cloned())
        .collect();
    engine.check_cancel()?;
    texts.sort_unstable();
    texts.dedup();
    engine.check_cancel()?;
    let ranks = arrays
        .iter()
        .map(|array| {
            array
                .data()
                .iter()
                .map(|text| match text {
                    Some(text) => {
                        texts.partition_point(|other| other.as_ref() < text.as_ref()) as f64 + 1.
                    }
                    None => f64::NAN,
                })
                .collect()
        })
        .collect();
    Ok((ranks, texts.into_iter().map(Some).collect()))
}

/// The strings whose numbers are in `result`, in its shape.
fn pick(engine: &Engine, name: &str, result: &Value, texts: &[Text]) -> Result<Value> {
    let numbers = result.clone().matrix(&engine.cancel)?;
    if numbers.is_nd() {
        return Err(format!("{name}: string arrays have two dimensions only"));
    }
    StringArray::checked_len(numbers.rows(), numbers.cols())?;
    let data = numbers
        .data()
        .iter()
        .map(|&number| {
            (!number.is_nan())
                .then(|| texts.get(number as usize - 1).cloned().flatten())
                .flatten()
        })
        .collect();
    Ok(value(StringArray::new(
        numbers.rows(),
        numbers.cols(),
        data,
    )?))
}
