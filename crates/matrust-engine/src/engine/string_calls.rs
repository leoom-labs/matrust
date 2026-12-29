//! Strings in calls of functions that were written for character text: which
//! inputs become character text before the function runs (`admit`), which calls
//! are answered here, string by string (`outputs`), and what a refusal says.
use super::string_class::{is_string, value, view};
use super::{Engine, Execution, Value};
use crate::{
    Array, CellArray, CharacterRow, LogicalMatrix, Matrix, Result, StringArray, syntax::Token,
};
use std::sync::Arc;

type Text = Option<Arc<str>>;

/// A string array that is not one text: several strings, none, or a missing one.
fn is_list(v: &Value) -> bool {
    matches!(v, Value::Container(Array::Str(s)) if s.len() != 1 || s.data()[0].is_none())
}
fn is_cell(v: &Value) -> bool {
    matches!(v, Value::Container(Array::Cell(_)))
}
fn is_text(v: &Value) -> bool {
    is_string(v) || v.is_character()
}
/// Whether a call has an input this module may have to look at.
pub(super) fn concerns(name: &str, args: &[Value]) -> bool {
    args.iter().any(|v| is_string(v) || is_cell(v))
        || name == "append" && args.first().is_some_and(is_text)
}

// ------------------------------------------------------------ inputs as text

/// How a function that knows character text only gets the strings of an input.
#[derive(Clone, Copy, PartialEq)]
enum Reads {
    /// One text: a string becomes a character vector.
    Text,
    /// One text or a list: a string array becomes a cell array of character
    /// vectors, and so do the strings inside a cell array.
    List,
    /// A list, also when it has one text only.
    Cells,
}

fn reads(name: &str, args: &[Value], place: usize) -> Option<Reads> {
    Some(match name {
        // Code, formats, names, messages and options.
        "eval" | "evalc" | "evalin" | "sscanf" | "strread" | "str2mat" | "findstr"
        | "vectorize" | "who" | "lasterr" | "lastwarn" | "MException" | "properties"
        | "substruct" | "integral" | "integral2" | "integral3" | "quadgk" | "ploterrhist" => {
            Reads::Text
        }
        "assignin" if place < 2 => Reads::Text,
        "regexptranslate" if place == 0 => Reads::Text,
        "strtok" if place == 1 && !args.first().is_some_and(is_string) => Reads::Text,
        "issymmetric" | "ishermitian" if place > 0 => Reads::Text,
        // Lists of names, labels, files and formulas.
        "legend" | "xline" | "yline" | "annotation" | "strvcat" | "zip" | "tar" | "gzip"
        | "gunzip" | "listdlg" | "strmatch" | "perfcurve" => Reads::List,
        "char" if args.len() > 1 => Reads::List,
        "boxplot" | "setvartype" | "setvaropts" | "getvaropts" if place > 0 => Reads::List,
        "cell2struct" | "orderfields" if place == 1 => Reads::List,
        "strsplit" | "genvarname" if place > 0 => Reads::List,
        "regexp" | "regexpi" if place == 1 && !args.first().is_some_and(is_string) => Reads::List,
        "pie" if place > 0 => Reads::Cells,
        "validateattributes" if place == 1 => Reads::Cells,
        "validateattributes" if place == 2 => Reads::List,
        "validateattributes" if place > 2 => Reads::Text,
        "validatestring" if place == 1 => Reads::Cells,
        _ => return None,
    })
}

/// Hands the strings of a call to a function that knows character text only.
/// Everything else stays as it is, for the function itself or `refusal`.
pub(super) fn admit(engine: &Engine, name: &str, args: &mut [Value]) -> Result<()> {
    for place in 0..args.len() {
        if !is_string(&args[place]) && !is_cell(&args[place]) {
            continue;
        }
        let Some(reads) = reads(name, args, place) else {
            continue;
        };
        // The answer below still has to know that these were strings.
        if name == "validatestring" && is_string(&args[place]) {
            continue;
        }
        let admitted = match &args[place] {
            Value::QuotedString(text) if reads != Reads::Cells => Value::Text(text.clone()),
            Value::Container(Array::Cell(cell)) if reads != Reads::Text => {
                match plain_cell(engine, cell)? {
                    Some(cell) => cell,
                    None => continue,
                }
            }
            list if is_string(list) && (reads != Reads::Text) => cell_text(engine, name, list)?,
            _ => continue,
        };
        args[place] = admitted;
    }
    Ok(())
}

/// The strings as a cell array of character vectors.
fn cell_text(engine: &Engine, name: &str, strings: &Value) -> Result<Value> {
    let strings = view(strings)?;
    let mut items = Vec::with_capacity(strings.len());
    for text in strings.data() {
        engine.check_cancel()?;
        let text = text
            .as_ref()
            .ok_or_else(|| format!("{name}: a missing string has no text to use"))?;
        items.push(Arc::new(Array::Character(CharacterRow::from_text(
            text,
            &engine.cancel,
        )?)));
    }
    cell(engine, strings.rows(), strings.cols(), items)
}

/// A cell array with its strings as character vectors; `None` without strings.
fn plain_cell(engine: &Engine, cell_array: &CellArray) -> Result<Option<Value>> {
    let mut items = Vec::with_capacity(cell_array.len());
    let mut changed = false;
    for i in 0..cell_array.len() {
        if i.is_multiple_of(1024) {
            engine.check_cancel()?;
        }
        let item = cell_array.get_linear(i)?;
        items.push(match item.as_ref() {
            Array::Str(s) if s.len() == 1 && s.data()[0].is_some() => {
                changed = true;
                let text = s.data()[0].as_deref().unwrap_or_default();
                Arc::new(CharacterRow::from_text(text, &engine.cancel)?.into())
            }
            _ => item.clone(),
        });
    }
    if !changed {
        return Ok(None);
    }
    cell(engine, cell_array.rows(), cell_array.cols(), items).map(Some)
}

fn cell(engine: &Engine, rows: usize, cols: usize, items: Vec<Arc<Array>>) -> Result<Value> {
    Ok(Value::Container(if items.is_empty() {
        CellArray::empty(rows, cols, &engine.cancel)?.into()
    } else {
        CellArray::from_shared(rows, cols, items, &engine.cancel)?.into()
    }))
}

/// The strings that `writematrix` writes, for the writer of cell arrays: a
/// missing string is an empty field.
pub(super) fn written_cells(engine: &Engine, strings: &Value) -> Result<Value> {
    let strings = view(strings)?;
    let mut items = Vec::with_capacity(strings.len());
    for text in strings.data() {
        engine.check_cancel()?;
        let text = text.as_deref().unwrap_or_default();
        items.push(Arc::new(
            CharacterRow::from_text(text, &engine.cancel)?.into(),
        ));
    }
    cell(engine, strings.rows(), strings.cols(), items)
}

// ------------------------------------------------------------- string answers

fn comparison(name: &str) -> Option<Token> {
    Some(match name {
        "eq" => Token::Equal,
        "ne" => Token::NotEqual,
        "lt" => Token::Less,
        "le" => Token::LessEqual,
        "gt" => Token::Greater,
        "ge" => Token::GreaterEqual,
        "plus" => Token::Plus,
        _ => return None,
    })
}

/// Where `bar` and `barh` have a list of names for x, with the heights after it.
fn bar_names(args: &[Value]) -> Option<usize> {
    let place = usize::from(matches!(
        args.first(),
        Some(Value::Container(Array::Graphics(_)))
    ));
    let names = args.get(place)?;
    let heights = matches!(
        args.get(place + 1)?,
        Value::Matrix(_) | Value::Logical(_) | Value::Container(Array::Typed(_))
    );
    ((is_string(names) || is_cell(names)) && heights).then_some(place)
}

/// Whether `outputs` answers this call.
pub(super) fn answers(name: &str, args: &[Value]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    let string = is_string(first);
    match name {
        // Questions about the class of a value.
        "isnumeric" | "islogical" | "isstruct" | "isfloat" | "isinteger" | "iscellstr"
        | "is_function_handle" | "isjava" | "isenum" | "isobject" | "isdistributed"
        | "iscategorical" | "isdatetime" | "isduration" | "iscalendarduration" | "istable"
        | "istimetable" | "issparse" => is_list(first) && args.len() == 1,
        // Questions that a list of strings answers with "no".
        "isletter" | "isvarname" => is_list(first) && args.len() == 1,
        "ishandle" | "isgraphics" | "ishghandle" => is_list(first),
        "isstrprop" | "strfind" => is_list(first) && args.len() > 1,
        "eq" | "ne" | "lt" | "le" | "gt" | "ge" | "plus" => {
            args.len() == 2
                && args.iter().any(is_string)
                && args.iter().all(|v| {
                    is_text(v)
                        || is_cell(v)
                        || matches!(
                            v,
                            Value::Matrix(_)
                                | Value::Logical(_)
                                | Value::Complex(_)
                                | Value::Container(Array::Typed(_))
                        )
                })
        }
        "transpose" | "ctranspose" => string && args.len() == 1,
        "squeeze" => string && args.len() == 1,
        "strtok" | "deblank" | "strjust" | "strsplit" | "num2cell" | "hex2num" | "genvarname" => {
            string
        }
        "regexptranslate" => args.len() == 2 && is_string(&args[1]),
        "fileparts" | "hex2dec" | "bin2dec" | "base2dec" => string || is_cell(first),
        "fullfile" | "append" => {
            args.iter()
                .any(|v| is_string(v) || is_cell(v) || name == "append")
                && args.iter().all(|v| is_text(v) || is_cell(v))
        }
        "validatestring" => args.get(1).is_some_and(is_string),
        "bar" | "barh" => bar_names(args).is_some(),
        _ => false,
    }
}

/// The outputs of a call that is answered string by string; `None` for every
/// other call.
pub(super) fn outputs(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Option<Vec<Value>>> {
    if !answers(name, args) {
        return Ok(None);
    }
    engine.check_cancel()?;
    let most = match name {
        "strtok" | "strsplit" => 2,
        "fileparts" => 3,
        _ => 1,
    };
    if count > most {
        return Err("Too many output arguments.".into());
    }
    if let Some(operation) = comparison(name) {
        return Ok(Some(vec![
            engine.str_binary(&operation, &args[0], &args[1])?,
        ]));
    }
    let answer = match name {
        "isletter" | "ishandle" | "isgraphics" | "ishghandle" => {
            let strings = view(&args[0])?;
            Value::Logical(LogicalMatrix::from_column_vec(
                strings.rows(),
                strings.cols(),
                vec![0; strings.len()],
                &engine.cancel,
            )?)
        }
        "transpose" | "ctranspose" => engine.str_transpose(&args[0])?,
        "squeeze" => args[0].clone(),
        "strtok" => {
            let mut args = args.to_vec();
            if let Some(delimiters) = args.get_mut(1)
                && (is_string(delimiters) || is_cell(delimiters))
            {
                // Every character of every text is a delimiter.
                let texts = engine.str_convert(delimiters)?;
                *delimiters = Value::Text(texts.data().iter().flatten().map(|s| &**s).collect());
            }
            return each_text(engine, name, &args, 0, count, out).map(Some);
        }
        "fileparts" if is_cell(&args[0]) => {
            let paths = value(engine.str_convert(&args[0])?);
            return each_text(engine, name, &[paths], 0, count, out)?
                .iter()
                .map(|parts| cell_text(engine, name, parts))
                .collect::<Result<_>>()
                .map(Some);
        }
        "fileparts" | "deblank" | "strjust" => {
            return each_text(engine, name, args, 0, count, out).map(Some);
        }
        "regexptranslate" => return each_text(engine, name, args, 1, count, out).map(Some),
        "strsplit" => {
            let Value::QuotedString(text) = &args[0] else {
                return Err(refusal(name));
            };
            let mut args = args.to_vec();
            args[0] = Value::Text(text.clone());
            let mut lists = Vec::with_capacity(count);
            for list in engine.call_builtin(name, args, count, None, out)? {
                lists.push(value(engine.str_convert(&list)?));
            }
            return Ok(Some(lists));
        }
        "strfind" | "isstrprop" => {
            let (strings, answers) = each(engine, name, args, 0, 1, out)?;
            let mut items = Vec::with_capacity(strings.len());
            for answer in answers {
                items.push(Arc::new(match answer {
                    Some(mut answer) => answer.remove(0).array(&engine.cancel)?,
                    None if name == "strfind" => Array::Numeric(Matrix::filled(0, 0, 0.)?),
                    None => Array::Logical(LogicalMatrix::from_column_vec(
                        0,
                        0,
                        Vec::new(),
                        &engine.cancel,
                    )?),
                }));
            }
            cell(engine, strings.rows(), strings.cols(), items)?
        }
        "hex2num" | "hex2dec" | "bin2dec" | "base2dec" => {
            let mut args = args.to_vec();
            let listed = is_cell(&args[0]);
            if listed {
                args[0] = value(engine.str_convert(&args[0])?);
            }
            let (strings, answers) = each(engine, name, &args, 0, 1, out)?;
            let mut numbers = Vec::with_capacity(strings.len());
            for answer in answers {
                numbers.push(match answer {
                    Some(mut answer) => {
                        let number = answer.remove(0).matrix(&engine.cancel)?;
                        number.data().first().copied().unwrap_or(f64::NAN)
                    }
                    None => f64::NAN,
                });
            }
            // A cell array gives a column, a string array its own shape.
            let (rows, cols) = if listed {
                (numbers.len(), 1)
            } else {
                (strings.rows(), strings.cols())
            };
            Value::Matrix(Matrix::from_column_vec(rows, cols, numbers)?)
        }
        "num2cell" => num2cell(engine, args, out)?,
        "fullfile" => full_file(engine, args)?,
        "append" => append(engine, args)?,
        "genvarname" => {
            let mut args = args.to_vec();
            args[0] = cell_text(engine, name, &args[0])?;
            let names = engine.call_builtin(name, args, 1, None, out)?.remove(0);
            value(engine.str_convert(&names)?)
        }
        "validatestring" => {
            let mut args = args.to_vec();
            args[1] = cell_text(engine, name, &args[1])?;
            let choice = engine.call_builtin(name, args, 1, None, out)?.remove(0);
            value(engine.str_convert(&choice)?)
        }
        "bar" | "barh" => named_bars(engine, name, args, out)?,
        // The class questions and isvarname.
        _ => Value::Logical(LogicalMatrix::scalar(false)),
    };
    Ok(Some(vec![answer]))
}

/// The answers of the character form of `name`, one list of outputs per string
/// of input `place`; `None` for a missing string.
#[allow(clippy::type_complexity)]
fn each(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    place: usize,
    count: usize,
    out: &mut Execution,
) -> Result<(StringArray, Vec<Option<Vec<Value>>>)> {
    let strings = view(&args[place])?;
    let mut call = args.to_vec();
    let mut answers = Vec::with_capacity(strings.len());
    for text in strings.data() {
        engine.check_cancel()?;
        answers.push(match text {
            Some(text) => {
                call[place] = Value::Text(text.to_string());
                Some(engine.call_builtin(name, call.clone(), count, None, out)?)
            }
            None => None,
        });
    }
    Ok((strings, answers))
}

/// `each` for functions that answer with text: one string array per output.
fn each_text(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    place: usize,
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let count = count.max(1);
    let (strings, answers) = each(engine, name, args, place, count, out)?;
    let mut columns = vec![Vec::<Text>::with_capacity(strings.len()); count];
    for answer in answers {
        match answer {
            Some(values) => {
                for (column, text) in columns.iter_mut().zip(values) {
                    column.push(Some(Arc::from(engine.text_value(text)?)));
                }
            }
            None => columns.iter_mut().for_each(|column| column.push(None)),
        }
    }
    columns
        .into_iter()
        .map(|column| {
            Ok(value(StringArray::new(
                strings.rows(),
                strings.cols(),
                column,
            )?))
        })
        .collect()
}

/// num2cell of strings: the places of the strings are put into cells, then
/// every place is replaced by its string.
fn num2cell(engine: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    let strings = view(&args[0])?;
    let mut args = args.to_vec();
    args[0] = Value::Matrix(Matrix::from_column_vec(
        strings.rows(),
        strings.cols(),
        (0..strings.len()).map(|place| place as f64).collect(),
    )?);
    let places = engine
        .call_builtin("num2cell", args, 1, None, out)?
        .remove(0);
    let Value::Container(Array::Cell(places)) = places else {
        return Err("num2cell: expected a cell array".into());
    };
    let mut items = Vec::with_capacity(places.len());
    for i in 0..places.len() {
        engine.check_cancel()?;
        let Array::Numeric(group) = places.get_linear(i)?.as_ref() else {
            return Err("num2cell: expected numeric cells".into());
        };
        let texts = group
            .data()
            .iter()
            .map(|&place| strings.data()[place as usize].clone())
            .collect();
        items.push(Arc::new(Array::Str(StringArray::new(
            group.rows(),
            group.cols(),
            texts,
        )?)));
    }
    cell(engine, places.rows(), places.cols(), items)
}

/// The class of a result made of several texts: strings if one input has
/// strings, else a cell array if one input is a cell array, else characters.
fn joined_class(engine: &Engine, name: &str, args: &[Value], texts: StringArray) -> Result<Value> {
    let texts = value(texts);
    if args.iter().any(is_string) {
        Ok(texts)
    } else if args.iter().any(is_cell) {
        cell_text(engine, name, &texts)
    } else {
        Ok(match texts {
            Value::QuotedString(text) => Value::Text(text),
            other => cell_text(engine, name, &other)?,
        })
    }
}

fn full_file(engine: &mut Engine, args: &[Value]) -> Result<Value> {
    let name = "fullfile";
    let mut parts = Vec::with_capacity(args.len());
    let (mut rows, mut cols) = (1, 1);
    for part in args {
        let part = engine.str_convert(part)?;
        if part.len() != 1 {
            if (rows, cols) != (1, 1) && (rows, cols) != (part.rows(), part.cols()) {
                return Err(
                    "fullfile: string arrays and cell arrays must have the same size".into(),
                );
            }
            (rows, cols) = (part.rows(), part.cols());
        }
        parts.push(part);
    }
    let mut paths: Vec<Text> = Vec::with_capacity(rows * cols);
    for k in 0..rows * cols {
        engine.check_cancel()?;
        let pieces: Option<Vec<Value>> = parts
            .iter()
            .map(|part| {
                let text = &part.data()[if part.len() == 1 { 0 } else { k }];
                text.as_ref().map(|text| Value::Text(text.to_string()))
            })
            .collect();
        paths.push(match pieces {
            Some(pieces) => {
                let path = engine
                    .script_path_call(name, &pieces)?
                    .ok_or("fullfile: expected a path")?;
                Some(Arc::from(engine.text_value(path)?))
            }
            None => None,
        });
    }
    joined_class(engine, name, args, StringArray::new(rows, cols, paths)?)
}

fn append(engine: &mut Engine, args: &[Value]) -> Result<Value> {
    let mut joined = value(engine.str_convert(&args[0])?);
    for part in &args[1..] {
        joined = engine.str_binary(&Token::Plus, &joined, part)?;
    }
    joined_class(engine, "append", args, view(&joined)?)
}

/// `bar` and `barh` over names: the bars stand at 1, 2, ... in the order of
/// the list, and the names are the tick labels.
fn named_bars(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    let place = bar_names(args).ok_or("bar: expected names")?;
    let names = engine.str_convert(&args[place])?;
    let labels = cell_text(engine, name, &value(names.clone()))?;
    let mut seen = std::collections::BTreeSet::new();
    if !names.data().iter().flatten().all(|text| seen.insert(text)) {
        return Err(format!("{name}: the names on the x-axis must be unique"));
    }
    let places = Value::Matrix(Matrix::from_column_vec(
        1,
        names.len(),
        (1..=names.len()).map(|n| n as f64).collect(),
    )?);
    let mut call = args.to_vec();
    call[place] = places.clone();
    let bars = engine.call(name, call, out)?;
    let (ticks, tick_labels) = if name == "bar" {
        ("xticks", "xticklabels")
    } else {
        ("yticks", "yticklabels")
    };
    for (command, setting) in [(ticks, places), (tick_labels, labels)] {
        let mut call = args[..place].to_vec();
        call.push(setting);
        engine.call(command, call, out)?;
    }
    Ok(bars)
}

// ------------------------------------------------------------------ refusals

/// What a function takes instead of strings, for the functions people try.
fn takes(name: &str) -> Option<&'static str> {
    const NUMBERS: &str =
        "numeric or logical arrays, not strings; double(...) reads the numbers in text";
    const ONE_TEXT: &str =
        "one text at a time (a character vector or one string), not a string array";
    Some(match name {
        "max" | "min" | "maxk" | "mink" | "sum" | "prod" | "cumsum" | "cumprod" | "cummax"
        | "cummin" | "mean" | "median" | "mode" | "std" | "var" | "range" | "bounds" | "diff"
        | "nnz" | "nonzeros" | "find" | "any" | "all" | "kron" | "cross" | "dot" | "trace"
        | "det" | "inv" | "pinv" | "rank" | "norm" | "eig" | "svd" | "lu" | "qr" | "chol"
        | "expm" | "logm" | "sqrtm" | "triu" | "tril" | "diag" | "blkdiag" | "isdiag"
        | "istril" | "istriu" | "isbanded" | "bandwidth" | "issymmetric" | "ishermitian"
        | "full" | "sparse" | "isprime" | "primes" | "factor" | "factorial" | "gcd" | "lcm"
        | "nchoosek" | "perms" | "abs" | "sign" | "round" | "floor" | "ceil" | "fix" | "mod"
        | "rem" | "hypot" | "sqrt" | "nthroot" | "exp" | "log" | "log2" | "log10" | "sin"
        | "cos" | "tan" | "power" | "mpower" | "times" | "mtimes" | "minus" | "rdivide"
        | "ldivide" | "mrdivide" | "mldivide" | "uminus" | "uplus" | "and" | "or" | "not"
        | "xor" | "accumarray" | "histcounts" | "histogram" | "interp1" | "polyfit" | "polyval"
        | "trapz" | "cumtrapz" | "linspace" | "logspace" | "colon" | "meshgrid" | "ndgrid"
        | "bsxfun" | "complex" | "real" | "imag" | "conj" | "angle" | "logical" | "typecast"
        | "idivide" | "bitand" | "bitor" | "bitxor" | "bitshift" | "dec2bin" | "dec2hex"
        | "dec2base" | "rats" | "rat" | "uniquetol" | "ismembertol" | "filter" | "filter2"
        | "conv" | "conv2" | "fft" | "ifft" | "cov" | "corrcoef" | "quantile" | "prctile"
        | "dlmwrite" | "csvwrite" | "plot" | "scatter" | "plot3" | "surf" | "mesh" | "contour"
        | "area" | "stairs" | "stem" | "histfit" => NUMBERS,
        "double" | "single" | "cast" | "int8" | "int16" | "int32" | "int64" | "uint8"
        | "uint16" | "uint32" | "uint64" => {
            "numeric, logical or character arrays, not strings; double(...) reads the numbers in text"
        }
        "num2str" | "int2str" | "mat2str" => {
            "numeric or logical arrays, not strings, which are text already; char(...) makes characters of them"
        }
        "isnan" | "isinf" | "isfinite" => {
            "numbers, dates and durations, not strings; ismissing(...) finds missing strings"
        }
        "isspace" => {
            "characters or one string, not a string array; isstrprop(..., 'wspace') answers for every string"
        }
        "iskeyword" | "exist" | "which" | "eval" | "evalc" | "evalin" | "sscanf" | "strread"
        | "str2num" | "str2func" | "symvar" | "vectorize" | "fopen" | "fileread" | "importdata"
        | "load" | "cd" | "mkdir" | "rmdir" | "dir" | "ls" | "system" | "getenv" | "setenv"
        | "error" | "warning" | "MException" | "copyfile" | "movefile" | "delete" | "addpath"
        | "rmpath" | "genpath" | "who" | "whos" | "clearvars" | "lasterr" | "lastwarn"
        | "properties" | "nargin" | "nargout" | "getfield" | "setfield" | "getappdata"
        | "isappdata" | "rmappdata" | "assert" | "str2mat" | "optimget" | "print" | "saveas"
        | "strsplit" | "textscan" | "strtok" | "findstr" => ONE_TEXT,
        "fieldnames" => "a structure or an object, not strings",
        "numfields" | "struct2cell" | "struct2table" | "structfun" => "a structure, not strings",
        "isundefined" | "categories" | "countcats" => {
            "a categorical array, not strings; categorical(...) makes one"
        }
        "cell2mat" | "celldisp" | "writecell" | "cell2table" => {
            "a cell array, not a string array; num2cell(...) makes one"
        }
        "remove" => "one key or a cell array of keys, not a string array; use cellstr(...)",
        "func2str" | "functions" | "onCleanup" => "a function handle, not strings",
        _ => return None,
    })
}

/// The error of a call with strings that `name` does not take.
pub(super) fn refusal(name: &str) -> String {
    takes(name).map_or_else(
        || {
            format!(
                "{name} does not take a string array here. help {name} shows its inputs; char(...), cellstr(...) and double(...) convert strings"
            )
        },
        |takes| format!("{name} takes {takes}"),
    )
}
