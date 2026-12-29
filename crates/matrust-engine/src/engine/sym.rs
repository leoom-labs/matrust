//! Glue between the interpreter and crates/matsym (docs/ref/symbolic-engine.md "Glue").
//! All maths lives in the crate; this module only converts values, dispatches and stores.

use super::{Engine, Execution, Value};
use crate::syntax::{Expr, Token};
use crate::{Array, CellArray, CharacterRow, ComplexMatrix, LogicalMatrix, Matrix, Result};
use matsym::{Arg, SymArray};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

fn sym_err(e: matsym::SymError) -> String {
    e.to_string()
}

pub(super) fn is_sym(v: &Value) -> bool {
    matches!(v, Value::Container(Array::Sym(_)))
}

/// `x(k) = s` with `x` an existing non-empty numeric array: MATLAB converts the sym right side to
/// the target class (`x = 1; x(2) = sym(3)` stays double; a free variable errors as `double(s)`
/// does). Only `[]` or a new name take the sym class. `None` = not this case.
pub(super) fn into_numeric_target(
    engine: &mut Engine,
    name: &str,
    value: &Value,
) -> Result<Option<Value>> {
    let Value::Container(Array::Sym(s)) = value else {
        return Ok(None);
    };
    let numeric = match engine.array(name) {
        Some(Array::Numeric(m)) => !m.is_empty(),
        Some(Array::Complex(m)) => !m.is_empty(),
        Some(Array::Typed(m)) => !m.is_empty(),
        _ => false,
    };
    if !numeric {
        return Ok(None);
    }
    one(engine, "double", &[Arg::Sym(s.clone())], None).map(Some)
}

fn check_display_size(text: String, fmt: &crate::display_format::DisplayFormat) -> Result<String> {
    if text.len() > fmt.max_bytes {
        if fmt.max_bytes == 2 * 1024 * 1024 {
            return Err(
                "Execution output exceeds 2000 entries or 2 MiB; use semicolons to suppress output"
                    .into(),
            );
        }
        return Err(format!(
            "Displayed value exceeds {} MiB; use semicolons to suppress output",
            fmt.max_bytes / (1024 * 1024)
        ));
    }
    Ok(text)
}

/// Echo (`name = value`) for a `SymArray`, honoring `engine.sym_ctx.prefs` and `digits`.
pub(super) fn echo_sym(engine: &Engine, name: &str, s: &SymArray) -> Result<String> {
    let label = crate::display_format::sym_display_name(name, s);
    let body =
        crate::display_format::sym_body_with_prefs(s, &engine.sym_ctx.prefs, engine.sym_ctx.digits);
    let text = crate::display_format::wrap(&label, false, &body, &engine.display);
    check_display_size(text, &engine.display)
}

/// `disp(s)` for a `SymArray`, honoring `engine.sym_ctx.prefs` and `digits`.
fn disp_sym(engine: &Engine, s: &SymArray) -> Result<Option<String>> {
    if s.is_empty() {
        return Ok(None);
    }
    let mut full =
        crate::display_format::sym_body_with_prefs(s, &engine.sym_ctx.prefs, engine.sym_ctx.digits);
    if !engine.display.compact {
        full.push('\n');
    }
    full.truncate(full.len() - 1);
    check_display_size(full, &engine.display).map(Some)
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(Array::Character(c)) if c.is_text_row() => {
            c.to_utf8(&AtomicBool::new(false)).ok()
        }
        Value::Container(Array::Str(s)) if s.len() == 1 => {
            s.data()[0].as_deref().map(str::to_owned)
        }
        _ => None,
    }
}

fn to_arg(v: &Value, cancel: &AtomicBool) -> Result<Arg> {
    if let Some(t) = text_of(v) {
        return Ok(Arg::Text(t));
    }
    match v {
        Value::Container(Array::Sym(s)) => Ok(Arg::Sym(s.clone())),
        Value::Matrix(m) => Ok(Arg::Double {
            dims: m.dims().to_vec(),
            re: m.data().to_vec(),
            im: None,
        }),
        Value::Logical(l) => Ok(Arg::Logical {
            dims: l.dims().to_vec(),
            data: l.data().iter().map(|&b| b != 0).collect(),
        }),
        Value::Complex(c) | Value::Container(Array::Complex(c)) => Ok(Arg::Double {
            dims: c.dims().to_vec(),
            re: c.data().iter().map(|z| z.re).collect(),
            im: Some(c.data().iter().map(|z| z.im).collect()),
        }),
        Value::Container(Array::Character(_)) => {
            Err("Character arrays cannot be combined with sym values; use str2sym".into())
        }
        // int64/uint64 above 2^53 lose digits through f64: exact sym integers instead.
        Value::Container(Array::Typed(t))
            if matches!(
                t.data(),
                crate::typed_array::TypedData::Int64(_) | crate::typed_array::TypedData::Uint64(_)
            ) =>
        {
            let data: Vec<matsym::Expr> = match t.data() {
                crate::typed_array::TypedData::Int64(v) => {
                    v.iter().map(|&x| matsym::Expr::int(x)).collect()
                }
                crate::typed_array::TypedData::Uint64(v) => v
                    .iter()
                    .map(|&x| match i64::try_from(x) {
                        Ok(i) => matsym::Expr::int(i),
                        // x = 2*(x >> 1) + (x & 1), both halves fit i64.
                        Err(_) => matsym::Expr::num(
                            matsym::Number::int((x >> 1) as i64)
                                .mul(&matsym::Number::int(2))
                                .add(&matsym::Number::int((x & 1) as i64)),
                        ),
                    })
                    .collect(),
                _ => Vec::new(),
            };
            SymArray::from_vec(data, &t.dims())
                .map(Arg::Sym)
                .map_err(sym_err)
        }
        Value::Container(a @ (Array::Typed(_) | Array::Numeric(_) | Array::Logical(_))) => {
            let m = a.to_numeric(cancel)?;
            Ok(Arg::Double {
                dims: m.dims().to_vec(),
                re: m.data().to_vec(),
                im: None,
            })
        }
        // A cell (subs(s, {x, y}, {1, 2}), has(s, {x, y})) arrives as `Arg::List`.
        Value::Container(Array::Cell(c)) => (0..c.len())
            .map(|k| to_arg(&Value::Container((**c.get_linear(k)?).clone()), cancel))
            .collect::<Result<Vec<_>>>()
            .map(Arg::List),
        Value::Container(a) => Err(format!("Unable to convert a {} value to sym", a.class())),
        Value::Text(t) | Value::QuotedString(t) => Ok(Arg::Text(t.clone())),
        Value::Void => Err("Expression produced no value".into()),
    }
}

fn dims2(dims: &[usize]) -> (usize, usize) {
    let r = dims.first().copied().unwrap_or(1);
    let c = dims.iter().skip(1).product::<usize>();
    (r, c)
}

fn from_out(o: Arg, cancel: &AtomicBool) -> Result<Value> {
    Ok(match o {
        Arg::Sym(s) => Value::Container(Array::Sym(s)),
        Arg::Double { dims, re, im } => {
            let (r, c) = dims2(&dims);
            let real = Matrix::from_column_vec(r, c, re)?;
            let real = if dims.len() > 2 {
                real.with_dims(&dims)?
            } else {
                real
            };
            match im {
                None => Value::Matrix(real),
                Some(im) => {
                    let imag = Matrix::from_column_vec(r, c, im)?;
                    let imag = if dims.len() > 2 {
                        imag.with_dims(&dims)?
                    } else {
                        imag
                    };
                    Value::Complex(ComplexMatrix::from_parts(&real, &imag, cancel)?)
                }
            }
        }
        Arg::Logical { dims, data } => {
            let (r, c) = dims2(&dims);
            Value::Logical(LogicalMatrix::from_column_vec(
                r,
                c,
                data.into_iter().map(u8::from).collect(),
                cancel,
            )?)
        }
        Arg::Text(t) => Value::Text(t),
        // A cell of results (children of an array, symType of an array): a 1-by-n cell row.
        Arg::List(items) => {
            let slots = items
                .into_iter()
                .map(|a| from_out(a, cancel)?.array(cancel).map(Arc::new))
                .collect::<Result<Vec<_>>>()?;
            let n = slots.len();
            Value::Container(Array::Cell(CellArray::from_shared(1, n, slots, cancel)?))
        }
        // s1: a scalar struct (solve with several variables, one output); fields keep order.
        Arg::Struct(fields) => {
            let (names, slots): (Vec<String>, Vec<Arc<Array>>) = fields
                .into_iter()
                .map(|(n, a)| Ok((n, Arc::new(from_out(a, cancel)?.array(cancel)?))))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .unzip();
            Value::Container(Array::Struct(crate::StructArray::from_slots(
                1, 1, names, slots, cancel,
            )?))
        }
    })
}

fn op_name(op: &Token) -> Option<&'static str> {
    Some(match op {
        Token::Plus => "plus",
        Token::Minus => "minus",
        Token::Star => "mtimes",
        Token::DotStar => "times",
        Token::Slash => "mrdivide",
        Token::Backslash => "mldivide",
        Token::DotSlash => "rdivide",
        Token::DotBackslash => "ldivide",
        Token::Power => "mpower",
        Token::DotPower => "power",
        Token::Equal => "eq",
        Token::NotEqual => "ne",
        Token::Less => "lt",
        Token::LessEqual => "le",
        Token::Greater => "gt",
        Token::GreaterEqual => "ge",
        Token::And => "and",
        Token::Or => "or",
        _ => return None,
    })
}

fn flush_warnings(engine: &mut Engine, out: Option<&mut Execution>) -> Result<()> {
    let warnings = std::mem::take(&mut engine.sym_ctx.warnings);
    if warnings.is_empty() {
        return Ok(());
    }
    match out {
        Some(out) => {
            for msg in warnings {
                let args = [Value::Text("%s".into()), Value::Text(msg)];
                engine.langx_warning(&args, false, out)?;
            }
        }
        None => {
            for msg in warnings {
                engine.functions.lng.last_warning = (msg, String::new());
            }
        }
    }
    Ok(())
}

fn crate_call(
    engine: &mut Engine,
    name: &str,
    args: &[Arg],
    nargout: usize,
    out: Option<&mut Execution>,
) -> Option<Result<Vec<Arg>>> {
    engine.sym_ctx.cancel = engine.cancel.clone();
    let res =
        matsym::funcs::call(name, args, nargout, &mut engine.sym_ctx).map(|r| r.map_err(sym_err));
    match flush_warnings(engine, out) {
        Ok(()) => res,
        Err(e) => match res {
            Some(Err(primary)) => Some(Err(primary)),
            _ => Some(Err(e)),
        },
    }
}

fn one(
    engine: &mut Engine,
    name: &str,
    args: &[Arg],
    out: Option<&mut Execution>,
) -> Result<Value> {
    match crate_call(engine, name, args, 1, out) {
        Some(r) => {
            let mut outs = r?;
            if outs.is_empty() {
                return Ok(Value::Void);
            }
            from_out(outs.remove(0), &engine.cancel)
        }
        None => Err(format!(
            "Undefined function '{name}' for input arguments of type 'sym'."
        )),
    }
}

/// `a op b` with at least one sym operand.
pub(super) fn binary(
    engine: &mut Engine,
    op: &Token,
    a: &Value,
    b: &Value,
    out: &mut Execution,
) -> Result<Value> {
    let name = op_name(op).ok_or("Operator is not supported for sym values")?;
    let args = [to_arg(a, &engine.cancel)?, to_arg(b, &engine.cancel)?];
    for x in &args {
        if matches!(x, Arg::Text(_)) {
            return Err("Character arrays cannot be combined with sym values; use str2sym".into());
        }
    }
    let fa = symfun_of(a);
    let fb = symfun_of(b);
    let r = one(engine, name, &args, Some(out))?;
    keep_symfun(r, fa.as_ref(), fb.as_ref())
}

fn symfun_of(v: &Value) -> Option<matsym::symfun::SymFun> {
    match v {
        Value::Container(Array::Sym(s)) => matsym::symfun::SymFun::of(s),
        _ => None,
    }
}

/// An operator result with a symfun operand is a symfun of the same arguments (symfun doc).
fn keep_symfun(
    r: Value,
    a: Option<&matsym::symfun::SymFun>,
    b: Option<&matsym::symfun::SymFun>,
) -> Result<Value> {
    let Some(args) = matsym::symfun::common_args(a, b).map_err(sym_err)? else {
        return Ok(r);
    };
    match r {
        Value::Container(Array::Sym(body)) => Ok(Value::Container(Array::Sym(
            matsym::symfun::SymFun { args, body }.into_value(),
        ))),
        other => Ok(other),
    }
}

/// Unary minus, transpose (`.'`) and ctranspose (`'`).
pub(super) fn unary(engine: &mut Engine, name: &str, a: &Value) -> Result<Value> {
    let args = [to_arg(a, &engine.cancel)?];
    let f = symfun_of(a);
    let r = one(engine, name, &args, None)?;
    keep_symfun(r, f.as_ref(), None)
}

/// Truth of a sym condition (`if`, `while`): the crate's one literal-truth implementation
/// (`matsym::logic::logical`); undecidable relations give the doc "Unable to prove" error.
pub(crate) fn truth(a: &SymArray) -> Result<bool> {
    let ctx = matsym::Context::default();
    let mut all = true;
    for e in a.data.iter() {
        all &= matsym::logic::logical(e, &ctx).map_err(sym_err)?;
    }
    Ok(all && !a.is_empty())
}

fn is_identifier(t: &str) -> bool {
    let mut c = t.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic())
        && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_number_text(t: &str) -> bool {
    let t = t.trim();
    !t.is_empty() && t.parse::<f64>().is_ok()
}

const ASSUMPTIONS: &[&str] = &["real", "positive", "integer", "rational", "clear"];

fn store_assumption(engine: &mut Engine, name: &str, kind: &str) -> Result<()> {
    // `syms x positive` / `sym('x', 'real')` replace the assumptions on x like assume(x, kind);
    // `syms x clear` removes them (matsym::assume store).
    matsym::assume::assume_type(&matsym::Expr::sym(name), kind, false, &mut engine.sym_ctx)
        .map_err(sym_err)
}

fn size_arg(v: &Value, cancel: &AtomicBool) -> Result<Vec<usize>> {
    let m = v.clone().matrix(cancel)?;
    let d: Vec<usize> = m
        .data()
        .iter()
        .map(|&x| {
            if x >= 0. && x.fract() == 0. && x <= 1e6 {
                Ok(x as usize)
            } else {
                Err("Size must be a vector of nonnegative integers.".to_string())
            }
        })
        .collect::<Result<_>>()?;
    Ok(match d.len() {
        0 => vec![0, 0],
        1 => vec![d[0], d[0]],
        _ => d,
    })
}

/// `sym('a', [2 3])` = [a1_1, a1_2, a1_3; a2_1, ...]; a vector `sym('a', [1 3])` = [a1, a2, a3].
fn named_matrix(base: &str, dims: &[usize]) -> Result<SymArray> {
    let n: usize = dims.iter().product();
    if n > 65_536 {
        return Err("Symbolic matrix is too large".into());
    }
    let vector = dims.len() == 2 && (dims[0] == 1 || dims[1] == 1);
    let mut data = Vec::with_capacity(n);
    for k in 0..n {
        let mut subs = Vec::with_capacity(dims.len());
        let mut rest = k;
        for &d in dims {
            subs.push(rest % d.max(1) + 1);
            rest /= d.max(1);
        }
        let name = if vector {
            format!("{base}{}", k + 1)
        } else {
            let s: Vec<String> = subs.iter().map(|v| v.to_string()).collect();
            format!("{base}{}", s.join("_"))
        };
        data.push(matsym::Expr::sym(&name));
    }
    SymArray::from_vec(data, dims).map_err(sym_err)
}

fn sym_text(engine: &mut Engine, t: &str, rest: &[Value], out: &mut Execution) -> Result<Value> {
    let t = t.trim();
    if !is_identifier(t) && !is_number_text(t) {
        return Err("Character vectors and strings in the first argument can only specify a variable or number. To evaluate character vectors and strings representing symbolic expressions, use 'str2sym'.".into());
    }
    if let Some(second) = rest.first() {
        if let Some(kind) = text_of(second) {
            if !is_identifier(t) {
                return Err("Assumptions apply to variables only".into());
            }
            if ASSUMPTIONS.contains(&kind.as_str()) {
                store_assumption(engine, t, &kind)?;
                return Ok(Value::Container(Array::Sym(SymArray::scalar(
                    matsym::Expr::sym(t),
                ))));
            }
            let args = [Arg::Text(t.to_owned()), Arg::Text(kind)];
            return one(engine, "sym", &args, Some(out));
        }
        if is_identifier(t) {
            let dims = size_arg(second, &engine.cancel)?;
            return Ok(Value::Container(Array::Sym(named_matrix(t, &dims)?)));
        }
    }
    if is_identifier(t) {
        return Ok(Value::Container(Array::Sym(SymArray::scalar(
            matsym::Expr::sym(t),
        ))));
    }
    one(engine, "sym", &[Arg::Text(t.to_owned())], Some(out))
}

/// `syms x y real`, `syms a [1 3]`, `syms`, `S = syms`.
/// `syms ...` as a statement: a bare `syms` prints the list instead of returning it.
pub(super) fn syms_statement(
    engine: &mut Engine,
    args: &[Value],
    out: &mut Execution,
) -> Result<()> {
    syms(engine, args, out, true).map(|_| ())
}

fn syms(
    engine: &mut Engine,
    args: &[Value],
    out: &mut Execution,
    statement: bool,
) -> Result<Value> {
    let mut words = Vec::with_capacity(args.len());
    let mut size: Option<Vec<usize>> = None;
    // Command syntax splits `[1 3]` into `[1` and `3]`: rejoin bracketed words first.
    let mut joined: Vec<Value> = Vec::with_capacity(args.len());
    let mut open: Option<String> = None;
    for a in args {
        match (text_of(a), open.take()) {
            (Some(t), Some(mut acc)) => {
                acc.push(' ');
                acc.push_str(&t);
                if t.trim_end().ends_with(']') {
                    joined.push(Value::Text(acc));
                } else {
                    open = Some(acc);
                }
            }
            (Some(t), None) if t.trim_start().starts_with('[') && !t.trim_end().ends_with(']') => {
                open = Some(t);
            }
            (_, Some(acc)) => {
                joined.push(Value::Text(acc));
                joined.push(a.clone());
            }
            _ => joined.push(a.clone()),
        }
    }
    if let Some(acc) = open {
        joined.push(Value::Text(acc));
    }
    for a in &joined {
        if let Some(t) = text_of(a) {
            let t = t.trim().to_owned();
            if t.starts_with('[') {
                let inner = t.trim_start_matches('[').trim_end_matches(']');
                let d: Vec<usize> = inner
                    .split([' ', ','])
                    .filter(|w| !w.is_empty())
                    .map(|w| {
                        w.parse::<usize>()
                            .map_err(|_| "Size must be nonnegative integers")
                    })
                    .collect::<std::result::Result<_, _>>()?;
                size = Some(match d.len() {
                    1 => vec![d[0], d[0]],
                    _ => d,
                });
            } else {
                words.push(t);
            }
        } else {
            size = Some(size_arg(a, &engine.cancel)?);
        }
    }
    if words.is_empty() {
        let mut names: Vec<String> = engine
            .container_variables
            .iter()
            .filter(|(_, a)| matches!(a, Array::Sym(_)))
            .map(|(n, _)| n.clone())
            .collect();
        names.sort();
        if !statement {
            // `S = syms`: a column cell of the names.
            let items = names
                .iter()
                .map(|t| {
                    CharacterRow::from_text(t, &engine.cancel)
                        .map(|c| Arc::new(Array::Character(c)))
                })
                .collect::<Result<Vec<_>>>()?;
            let n = items.len();
            return Ok(Value::Container(Array::Cell(CellArray::from_shared(
                n,
                1,
                items,
                &engine.cancel,
            )?)));
        }
        if !names.is_empty() {
            let text = format!("Your symbolic variables are:\n\n{}\n\n", names.join("  "));
            engine.emit(out, text)?;
        }
        return Ok(Value::Void);
    }
    let kind = words
        .last()
        .filter(|w| ASSUMPTIONS.contains(&w.as_str()))
        .cloned();
    if kind.is_some() {
        words.pop();
    }
    // `syms f(x, y)`: command syntax splits at spaces, so rejoin up to the closing paren.
    let mut merged: Vec<String> = Vec::with_capacity(words.len());
    for w in words {
        match merged.last_mut() {
            Some(last) if last.contains('(') && !last.contains(')') => last.push_str(&w),
            _ => merged.push(w),
        }
    }
    let (funs, words): (Vec<String>, Vec<String>) =
        merged.into_iter().partition(|w| w.contains('('));
    // Validate every name before anything is assigned (a bad name changes nothing).
    for w in &words {
        if !is_identifier(w) {
            return Err(format!("Invalid variable name '{w}'."));
        }
    }
    if !funs.is_empty() && size.is_some() {
        return Err("syms f(x) [n m] (symbolic matrix functions) is not supported yet".into());
    }
    for f in &funs {
        symfun_declare(engine, f, out)?;
    }
    for w in &words {
        let array = match &size {
            Some(d) => named_matrix(w, d)?,
            None => SymArray::scalar(matsym::Expr::sym(w)),
        };
        // `syms a [1 2] positive` assumes on the elements a1, a2 (syms doc page), not on `a`.
        let names: Vec<String> = match &size {
            Some(_) => array.data.iter().map(matsym::to_matlab).collect(),
            None => vec![w.clone()],
        };
        for n in &names {
            match &kind {
                Some(k) => store_assumption(engine, n, k)?,
                // `syms x` re-declaration clears the assumptions on x (syms doc page).
                None => engine.sym_ctx.assumptions.clear(n),
            }
        }
        engine.assign_workspace_array(w, Array::Sym(array), true, out)?;
    }
    Ok(Value::Void)
}

/// `syms f(x, y)`: x and y become sym variables, f the abstract function f(x, y).
fn symfun_declare(engine: &mut Engine, text: &str, out: &mut Execution) -> Result<()> {
    let (name, rest) = text.split_once('(').ok_or("Invalid symbolic function")?;
    let inner = rest.strip_suffix(')').ok_or("Invalid symbolic function")?;
    let args: Vec<Arc<str>> = inner.split(',').map(|a| Arc::from(a.trim())).collect();
    if !is_identifier(name) || args.iter().any(|a| !is_identifier(a)) {
        return Err(format!("Invalid variable name '{text}'."));
    }
    let body = matsym::Expr::call(name, args.iter().map(|a| matsym::Expr::sym(a)).collect());
    let f = matsym::symfun::SymFun::new(args.clone(), SymArray::scalar(body)).map_err(sym_err)?;
    for a in &args {
        engine.sym_ctx.assumptions.clear(a);
        let v = SymArray::scalar(matsym::Expr::sym(a));
        engine.assign_workspace_array(a, Array::Sym(v), true, out)?;
    }
    engine.assign_workspace_array(name, Array::Sym(f.into_value()), true, out)
}

/// `f(x, y) = body` where every index is a sym variable named like itself (symfun doc);
/// a double `f` keeps normal indexed assignment.
fn symfun_assign(
    engine: &mut Engine,
    name: &str,
    args: &[Expr],
    value: &Value,
    quiet: bool,
    out: &mut Execution,
) -> Result<bool> {
    if args.is_empty() || !matches!(engine.array(name), None | Some(Array::Sym(_))) {
        return Ok(false);
    }
    let mut names: Vec<Arc<str>> = Vec::with_capacity(args.len());
    for a in args {
        let Expr::Name(n) = a else { return Ok(false) };
        match engine.array(n) {
            Some(Array::Sym(v)) if v.is_scalar() && v.data[0] == matsym::Expr::sym(n) => {
                names.push(Arc::from(n.as_str()))
            }
            _ => return Ok(false),
        }
    }
    let a = to_arg(value, &engine.cancel)?;
    if matches!(a, Arg::Text(_)) {
        return Err("Character arrays cannot define symbolic functions; use str2sym".into());
    }
    let body = matsym::funcs::to_sym(&a, &engine.sym_ctx).map_err(sym_err)?;
    let f = matsym::symfun::SymFun::new(names, body).map_err(sym_err)?;
    engine.assign_workspace_array(name, Array::Sym(f.into_value()), quiet, out)?;
    Ok(true)
}

/// `f(2)`, `f(x)`, `f([1 2 3])` on a symfun value: the body with the arguments substituted.
pub(super) fn symfun_index(
    engine: &mut Engine,
    s: &SymArray,
    args: &[Expr],
    out: &mut Execution,
) -> Result<Option<Value>> {
    let Some(f) = matsym::symfun::SymFun::of(s) else {
        return Ok(None);
    };
    let mut values = Vec::with_capacity(args.len());
    for v in engine.function_arguments(args, None, out)? {
        values.push(to_arg(&v, &engine.cancel)?);
    }
    engine.sym_ctx.cancel = engine.cancel.clone();
    let res = f.call(&values, &mut engine.sym_ctx).map_err(sym_err);
    flush_warnings(engine, Some(out))?;
    let r = res?;
    Ok(Some(Value::Container(Array::Sym(r))))
}

fn pref_value(a: Arg, cancel: &AtomicBool) -> Result<Value> {
    from_out(a, cancel)
}

/// `sympref()`, `sympref('default')`, `sympref(name)`, `sympref(name, value)` (sympref doc).
fn sympref_call(engine: &mut Engine, args: &[Value]) -> Result<Value> {
    let listing = |engine: &mut Engine| -> Result<Value> {
        let mut st = crate::StructArray::scalar_empty(&engine.cancel)?;
        for (n, v) in engine.sym_ctx.prefs.entries() {
            let v = pref_value(v, &engine.cancel)?.array(&engine.cancel)?;
            st = st.with_field(n, v, &engine.cancel)?;
        }
        Ok(Value::Container(Array::Struct(st)))
    };
    match args {
        [] => listing(engine),
        [a] if text_of(a).is_some_and(|t| t.eq_ignore_ascii_case("default")) => {
            let old = listing(engine)?;
            engine.sym_ctx.prefs = Default::default();
            Ok(old)
        }
        [a] => {
            let n = text_of(a).ok_or("Preference name must be text")?;
            let v = engine.sym_ctx.prefs.get(&n).map_err(sym_err)?;
            pref_value(v, &engine.cancel)
        }
        [a, b] => {
            let n = text_of(a).ok_or("Preference name must be text")?;
            let v = to_arg(b, &engine.cancel)?;
            let ctx = engine.sym_ctx.clone();
            let old = engine.sym_ctx.prefs.set(&n, &v, &ctx).map_err(sym_err)?;
            pref_value(old, &engine.cancel)
        }
        _ => Err("Too many input arguments.".into()),
    }
}

/// `cell2sym(c)`: a sym array of the same shape (each cell a sym-convertible scalar or block).
fn cell2sym(engine: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    let [Value::Container(Array::Cell(c))] = args else {
        return Err("cell2sym requires one cell array argument".into());
    };
    let (r, k) = (c.rows(), c.cols());
    let mut rows = Vec::with_capacity(r);
    for i in 0..r {
        let mut row = Vec::with_capacity(k);
        for j in 0..k {
            let v = Value::Container((**c.get_linear(i + j * r)?).clone());
            // Each cell goes through `sym(...)`: text names become symbols, logicals symtrue/false.
            let a = to_arg(&v, &engine.cancel)?;
            let mut r = crate_call(engine, "sym", &[a], 1, Some(out))
                .ok_or("cell2sym: sym is not available")??;
            let Some(Arg::Sym(s)) = r.pop() else {
                return Err("cell2sym: each cell must convert to sym".into());
            };
            row.push(Value::Container(Array::Sym(s)));
        }
        rows.push(row);
    }
    concatenate(engine, rows)
}

/// `str2sym(text)`: the value of one expression.
fn str2sym(engine: &mut Engine, text: &str, out: &mut Execution) -> Result<Value> {
    engine.sym_ctx.cancel = engine.cancel.clone();
    let res = matsym::eval_str(text, &mut engine.sym_ctx)
        .map(|s| Value::Container(Array::Sym(s)))
        .map_err(sym_err);
    match flush_warnings(engine, Some(out)) {
        Ok(()) => res,
        Err(e) => match res {
            Err(primary) => Err(primary),
            Ok(_) => Err(e),
        },
    }
}

/// `str2sym` of several texts: an array of the same shape.
fn str2sym_list(engine: &mut Engine, list: &Value, out: &mut Execution) -> Result<Value> {
    let texts = engine.str_convert(list)?;
    let (r, k) = (texts.rows(), texts.cols());
    let mut rows = Vec::with_capacity(r);
    for i in 0..r {
        let mut row = Vec::with_capacity(k);
        for j in 0..k {
            engine.check_cancel()?;
            let text = texts.data()[i + j * r]
                .as_deref()
                .ok_or("str2sym: a missing string has no text to use")?;
            row.push(str2sym(engine, text, out)?);
        }
        rows.push(row);
    }
    concatenate(engine, rows)
}

/// `sym2cell(s)`: a cell of the same shape holding the scalar elements.
fn sym2cell(engine: &mut Engine, s: &SymArray) -> Result<Value> {
    let (r, c) = dims2(&s.dims);
    let slots = s
        .data
        .iter()
        .map(|e| Arc::new(Array::Sym(SymArray::scalar(e.clone()))))
        .collect();
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        r,
        c,
        slots,
        &engine.cancel,
    )?)))
}

fn print_text(a: &SymArray, prefs: &matsym::symfun::Prefs, digits: u32) -> String {
    let mut p = prefs.clone();
    p.abbreviate_output = false;
    if a.is_scalar() {
        return matsym::print::to_matlab_with_prefs(&a.data[0], &p, digits);
    }
    let (r, c) = dims2(&a.dims);
    let rows: Vec<String> = (0..r)
        .map(|i| {
            (0..c)
                .map(|j| matsym::print::to_matlab_with_prefs(&a.data[i + j * r], &p, digits))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect();
    format!("[{}]", rows.join("; "))
}

fn logical_of(engine: &mut Engine, a: &SymArray) -> Result<Value> {
    let mut data = Vec::with_capacity(a.numel());
    for e in a.data.iter() {
        data.push(u8::from(
            matsym::logic::logical(e, &engine.sym_ctx).map_err(sym_err)?,
        ));
    }
    let (r, c) = dims2(&a.dims);
    Ok(Value::Logical(LogicalMatrix::from_column_vec(
        r,
        c,
        data,
        &engine.cancel,
    )?))
}

const NUMERIC_TO_DOUBLE: &[&str] = &[
    "charpoly",
    "adjoint",
    "heaviside",
    "dirac",
    "kroneckerDelta",
    "rectangularPulse",
    "triangularPulse",
    "igamma",
    "pochhammer",
    "erfi",
    "dawson",
];

/// Whether `call_hook` may take this call (checked before the user-function lookup).
pub(super) fn wants(name: &str, args: &[Value]) -> bool {
    if args.iter().any(is_sym) {
        return true;
    }
    if args.iter().any(super::classdef::is_object_value) {
        return false;
    }
    matches!(name, "syms" | "str2sym" | "sym")
        || (name == "assumptions" && args.is_empty())
        || NUMERIC_TO_DOUBLE.contains(&name)
        || MULTI_SYM_ONLY.contains(&name)
        || matches!(
            (name, args.len()),
            ("digits", 0 | 1)
                | ("vpa" | "poly2sym" | "sympref" | "cell2sym" | "texlabel", _)
                | ("symtrue" | "symfalse", 0)
        )
}

/// The one hook in `fn call`: `None` continues normal dispatch.
pub(super) fn call_hook(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    arg_names: &[String],
    out: &mut Execution,
) -> Option<Result<Value>> {
    let any_sym = args.iter().any(is_sym);
    match name {
        "syms" => return Some(syms(engine, args, out, false)),
        "str2sym" => {
            return Some(match args {
                [list @ Value::Container(Array::Cell(_) | Array::Str(_))]
                    if text_of(list).is_none() =>
                {
                    str2sym_list(engine, list, out)
                }
                [a] => match text_of(a) {
                    Some(t) => str2sym(engine, &t, out),
                    None => one_or_err(engine, "sym", args, Some(out)),
                },
                _ => Err("str2sym requires one text argument".into()),
            });
        }
        "sym" => {
            if let Some(t) = args.first().and_then(text_of) {
                return Some(sym_text(engine, &t, &args[1..], out));
            }
        }
        "assumptions" if args.is_empty() => return Some(one(engine, name, &[], Some(out))),
        "sympref" => return Some(sympref_call(engine, args)),
        "cell2sym" => return Some(cell2sym(engine, args, out)),
        _ if !any_sym && NUMERIC_TO_DOUBLE.contains(&name) => {
            return Some(
                one_or_err(engine, name, args, Some(out)).and_then(|v| match v {
                    Value::Container(Array::Sym(s)) => {
                        one(engine, "double", &[Arg::Sym(s)], Some(out))
                    }
                    other => Ok(other),
                }),
            );
        }
        _ if !any_sym && MULTI_SYM_ONLY.contains(&name) => {
            return Some(one_or_err(engine, name, args, Some(out)));
        }
        "digits" | "vpa" | "poly2sym" | "symtrue" | "symfalse" | "texlabel" if !any_sym => {
            return Some(one_or_err(engine, name, args, Some(out)));
        }
        _ if !any_sym => return None,
        "subs" if args.len() == 1 => return Some(subs_workspace(engine, args, out)),
        // g1 stage 2: generated function handles; fplot draws through one.
        "matlabFunction" => return Some(matlab_function(engine, args, arg_names, out)),
        "num2str" | "mat2str" | "sprintf" | "fprintf" => {
            return Some(print_call(engine, name, args, out));
        }
        _ => {}
    }
    let a0 = match args.first() {
        Some(Value::Container(Array::Sym(s))) => Some(s.clone()),
        _ => None,
    };
    if let (Some(s), 1) = (&a0, args.len()) {
        match name {
            "char" => {
                return Some(Ok(Value::Text(print_text(
                    s,
                    &engine.sym_ctx.prefs,
                    engine.sym_ctx.digits,
                ))));
            }
            "string" => {
                return Some(
                    crate::StringArray::scalar(print_text(
                        s,
                        &engine.sym_ctx.prefs,
                        engine.sym_ctx.digits,
                    ))
                    .map(|v| Value::Container(Array::Str(v))),
                );
            }
            "logical" => return Some(logical_of(engine, s)),
            "sym2cell" => return Some(sym2cell(engine, s)),
            "class" if matsym::symfun::SymFun::of(s).is_some() => {
                return Some(Ok(Value::Text("symfun".into())));
            }
            "pretty" => {
                return Some(
                    one_or_err(engine, name, args, Some(out)).and_then(|t| match t {
                        Value::Text(t) => engine.emit(out, t).map(|_| Value::Void),
                        other => Ok(other),
                    }),
                );
            }
            "disp" => {
                return Some(match disp_sym(engine, s) {
                    Ok(Some(text)) => engine.emit(out, text).map(|_| Value::Void),
                    Ok(None) => Ok(Value::Void),
                    Err(e) => Err(e),
                });
            }
            "display" => return None,
            _ => {}
        }
    }
    if let (Some(s), "isa", [_, kind]) = (&a0, name, args)
        && text_of(kind).as_deref() == Some("symfun")
    {
        let yes = matsym::symfun::SymFun::of(s).is_some();
        return Some(
            LogicalMatrix::from_column_vec(1, 1, vec![u8::from(yes)], &engine.cancel)
                .map(Value::Logical),
        );
    }
    let converted: Result<Vec<Arg>> = args.iter().map(|v| to_arg(v, &engine.cancel)).collect();
    let converted = match converted {
        Ok(c) => c,
        Err(e)
            if e.to_string()
                .contains("Unable to convert a struct value to sym") =>
        {
            return Some(Err(e));
        }
        Err(_) => return None,
    };
    match crate_call(engine, name, &converted, 1, Some(out)) {
        None => None,
        Some(Err(e)) => Some(Err(e)),
        Some(Ok(mut outs)) => Some(if outs.is_empty() {
            Ok(Value::Void)
        } else {
            from_out(outs.remove(0), &engine.cancel).and_then(|r| keep_symfun_call(name, args, r))
        }),
    }
}

/// Element-wise and simplify-family functions whose result on a symfun is a symfun of the same
/// arguments (`sin(f)`, `plus(f, 2)`, `simplify(f)`), as the operators do (`keep_symfun`).
const SYMFUN_KEEP: &[&str] = &[
    "plus",
    "minus",
    "times",
    "rdivide",
    "ldivide",
    "power",
    "mtimes",
    "mrdivide",
    "mldivide",
    "mpower",
    "uminus",
    "uplus",
    "sin",
    "cos",
    "tan",
    "cot",
    "sec",
    "csc",
    "asin",
    "acos",
    "atan",
    "acot",
    "asec",
    "acsc",
    "sinh",
    "cosh",
    "tanh",
    "coth",
    "sech",
    "csch",
    "asinh",
    "acosh",
    "atanh",
    "acoth",
    "asech",
    "acsch",
    "exp",
    "log",
    "log2",
    "log10",
    "sqrt",
    "nthroot",
    "abs",
    "sign",
    "real",
    "imag",
    "conj",
    "angle",
    "floor",
    "ceil",
    "round",
    "fix",
    "mod",
    "rem",
    "sinc",
    "factorial",
    "gamma",
    "heaviside",
    "dirac",
    "kroneckerDelta",
    "rectangularPulse",
    "triangularPulse",
    "gammaln",
    "igamma",
    "pochhammer",
    "beta",
    "erf",
    "erfc",
    "erfi",
    "erfinv",
    "erfcinv",
    "dawson",
    "simplify",
    "expand",
    "collect",
    "combine",
    "rewrite",
    "simplifyFraction",
    "horner",
];

fn keep_symfun_call(name: &str, args: &[Value], r: Value) -> Result<Value> {
    if !SYMFUN_KEEP.contains(&name) {
        return Ok(r);
    }
    let funs: Vec<matsym::symfun::SymFun> = args.iter().filter_map(symfun_of).collect();
    let Some(first) = funs.first() else {
        return Ok(r);
    };
    for g in &funs[1..] {
        matsym::symfun::common_args(Some(first), Some(g)).map_err(sym_err)?;
    }
    keep_symfun(r, Some(first), None)
}

const MULTI_SYM_ONLY: &[&str] = &[
    "coeffs",
    "numden",
    "equationsToMatrix",
    "solve",
    "vpasolve",
    "poles",
    "quorem",
    "dsolve",
    "odeToVectorField",
];

const MULTI_OVERLOAD: &[&str] = &["eig", "lu", "qr", "chol", "rref", "linsolve"];

const SYM_TMP_PREFIX: &str = "__matrust_sym_tmp_";

/// `[c, t] = coeffs(p)`, `[n, d] = numden(e)`, `[V, D] = eig(sym(A))`: multi-output sym calls
/// (family_registry OUTPUTS_RUN_1). A variable or user function of the name wins.
pub fn eval_outputs_branch(
    engine: &mut Engine,
    expression: &Expr,
    targets: &[Option<String>],
    out: &mut Execution,
) -> Result<Option<Vec<Value>>> {
    let count = targets.len();
    let Expr::Call(name, args) = expression else {
        return Ok(None);
    };
    if count == 0 || engine.contains_array(name) || engine.resolve_function(name)?.is_some() {
        return Ok(None);
    }
    let sym_only = MULTI_SYM_ONLY.contains(&name.as_str());
    let overload = !sym_only && MULTI_OVERLOAD.contains(&name.as_str());
    if !sym_only && !overload {
        return Ok(None);
    }
    // Hidden-argument call re-entering eval_outputs for a non-sym fallback (or empty / literal-text
    // args that cannot yield sym): let normal dispatch run.
    if overload
        && args.iter().all(|a| {
            matches!(a, Expr::String(_) | Expr::DoubleQuoted(_))
                || matches!(a, Expr::Name(n) if n.starts_with(SYM_TMP_PREFIX))
        })
    {
        return Ok(None);
    }
    let values = super::string_class::arguments(engine, name, args, out)?;
    if overload && !values.iter().any(is_sym) {
        let mut temps = Vec::with_capacity(values.len());
        let mut temp_exprs = Vec::with_capacity(values.len());
        for value in values {
            match value {
                Value::Text(s) => temp_exprs.push(Expr::String(s)),
                Value::QuotedString(s) => temp_exprs.push(Expr::DoubleQuoted(s)),
                other => {
                    let array = engine.assigned_array(other)?;
                    let tmp = (0usize..)
                        .map(|n| format!("{SYM_TMP_PREFIX}{n}"))
                        .find(|n| !engine.contains_array(n))
                        .unwrap_or_else(|| format!("{SYM_TMP_PREFIX}x"));
                    engine.publish_array(tmp.clone(), array);
                    temp_exprs.push(Expr::Name(tmp.clone()));
                    temps.push(tmp);
                }
            }
        }
        let call = Expr::Call(name.clone(), temp_exprs);
        let res = engine.eval_outputs(&call, targets, out);
        for tmp in temps {
            engine.remove_array(&tmp);
        }
        return res.map(Some);
    }
    let converted = values
        .iter()
        .map(|v| to_arg(v, &engine.cancel))
        .collect::<Result<Vec<_>>>()?;
    let outs = match crate_call(engine, name, &converted, count, Some(out)) {
        Some(r) => r?,
        None => return Err(format!("Undefined function or variable '{name}'.")),
    };
    if outs.len() < count {
        return Err("Too many output arguments.".into());
    }
    let values = outs
        .into_iter()
        .take(count)
        .map(|o| from_out(o, &engine.cancel))
        .collect::<Result<Vec<_>>>()?;
    engine.charge_function_outputs(&values)?;
    Ok(Some(values))
}

fn one_or_err(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    out: Option<&mut Execution>,
) -> Result<Value> {
    let converted: Vec<Arg> = args
        .iter()
        .map(|v| to_arg(v, &engine.cancel))
        .collect::<Result<_>>()?;
    one(engine, name, &converted, out)
}

/// Indexed assignment into or with a sym array: indices resolve through a numeric proxy (the
/// datetime pattern), so masks, `end`, growth and deletion follow the double rules exactly.
pub(super) fn assign_indexed(
    engine: &mut Engine,
    name: &str,
    args: &[Expr],
    value: &Value,
    deletion: bool,
    quiet: bool,
    out: &mut Execution,
) -> Result<bool> {
    if !deletion && symfun_assign(engine, name, args, value, quiet, out)? {
        return Ok(true);
    }
    let current = engine.array(name);
    let target_sym = matches!(current, Some(Array::Sym(_)));
    if !target_sym && !is_sym(value) {
        return Ok(false);
    }
    let base: SymArray = match &current {
        Some(Array::Sym(s)) => s.clone(),
        Some(other) => {
            let v = Value::Container(other.clone());
            let a = to_arg(&v, &engine.cancel)?;
            matsym::funcs::to_sym(&a, &engine.sym_ctx).map_err(sym_err)?
        }
        None => SymArray::empty(0, 0),
    };
    let incoming: Option<SymArray> = if deletion {
        None
    } else {
        let a = to_arg(value, &engine.cancel)?;
        if matches!(a, Arg::Text(_)) {
            return Err("Character arrays cannot be assigned into sym arrays; use str2sym".into());
        }
        Some(matsym::funcs::to_sym(&a, &engine.sym_ctx).map_err(sym_err)?)
    };
    let existing = base.numel();
    let (br, bc) = dims2(&base.dims);
    // N-D sym arrays keep their dims: the proxy carries them (`dims2` alone folds 2x2x2 to 2x4).
    let mut proxy =
        Matrix::from_column_vec(br, bc, (0..existing).map(|k| (k + 1) as f64).collect())?;
    if base.dims.len() > 2 {
        proxy = proxy.with_dims(&base.dims)?;
    }
    let rhs = match &incoming {
        None => Value::Matrix(Matrix::from_column_vec(0, 0, vec![])?),
        Some(a) => {
            let (r, c) = dims2(&a.dims);
            let m = Matrix::from_column_vec(
                r,
                c,
                (0..a.numel()).map(|k| (existing + 1 + k) as f64).collect(),
            )?;
            Value::Matrix(if a.dims.len() > 2 {
                m.with_dims(&a.dims)?
            } else {
                m
            })
        }
    };
    let temp = (0usize..)
        .map(|n| format!("Zq_sym_{n}"))
        .find(|n| !engine.contains_array(n))
        .unwrap_or_else(|| "Zq_sym".to_owned());
    engine.variables.insert(temp.clone(), proxy);
    let result = engine.assign_indexed_value(&temp, args, rhs, deletion, true, out);
    let mapped = engine.variables.remove(&temp);
    engine.logical_variables.remove(&temp);
    engine.complex_variables.remove(&temp);
    engine.container_variables.remove(&temp);
    result?;
    let mapped = mapped.ok_or("Indexed assignment did not produce a result")?;
    let extra: &[matsym::Expr] = incoming.as_ref().map_or(&[], |a| &a.data[..]);
    let zero = matsym::Expr::int(0);
    let data: Vec<matsym::Expr> = mapped
        .data()
        .iter()
        .map(|&k| {
            let i = if k >= 1.0 { k as usize - 1 } else { usize::MAX };
            if i < existing {
                base.data[i].clone()
            } else {
                extra
                    .get(i.wrapping_sub(existing))
                    .cloned()
                    .unwrap_or_else(|| zero.clone())
            }
        })
        .collect();
    let updated = SymArray::from_vec(data, &mapped.dims()).map_err(sym_err)?;
    engine.assign_workspace_array(name, Array::Sym(updated), quiet, out)?;
    Ok(true)
}

/// `[a, b; c, d]` with at least one sym element: rows horzcat, then vertcat.
pub(super) fn concatenate(engine: &mut Engine, rows: Vec<Vec<Value>>) -> Result<Value> {
    let mut row_values = Vec::with_capacity(rows.len());
    for row in rows {
        let mut parts = Vec::with_capacity(row.len());
        for v in &row {
            let a = to_arg(v, &engine.cancel)?;
            if matches!(a, Arg::Text(_)) {
                return Err(
                    "Character arrays cannot be concatenated with sym values; use str2sym".into(),
                );
            }
            parts.push(matsym::funcs::to_sym(&a, &engine.sym_ctx).map_err(sym_err)?);
        }
        let parts: Vec<SymArray> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        row_values.push(matsym::array::horzcat(&parts).map_err(sym_err)?);
    }
    if row_values.is_empty() {
        return Ok(Value::Container(Array::Sym(SymArray::empty(0, 0))));
    }
    Ok(Value::Container(Array::Sym(
        matsym::array::vertcat(&row_values).map_err(sym_err)?,
    )))
}

/// Selection `a(positions)` shaped `shape`.
pub(super) fn select(a: &SymArray, shape: (usize, usize), positions: &[usize]) -> Result<Value> {
    let data: Vec<matsym::Expr> = positions
        .iter()
        .map(|&p| {
            a.data
                .get(p)
                .cloned()
                .ok_or("Index exceeds the number of array elements.")
        })
        .collect::<std::result::Result<_, _>>()?;
    Ok(Value::Container(Array::Sym(
        SymArray::from_vec(data, &[shape.0, shape.1]).map_err(sym_err)?,
    )))
}

// ---- g2 glue: subs(s), printing builtins, colon, clear

/// `subs(s)`: every symbol of s with a value in the caller workspace is replaced (subs doc page).
fn subs_workspace(engine: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    let Value::Container(Array::Sym(s)) = &args[0] else {
        return one_or_err(engine, "subs", args, Some(out));
    };
    let vars = match one(engine, "symvar", &[Arg::Sym(s.clone())], Some(out))? {
        Value::Container(Array::Sym(v)) => v,
        _ => return Ok(args[0].clone()),
    };
    let (mut olds, mut news, mut pairs, mut scalar) = (vec![], vec![], vec![], true);
    for v in vars.data.iter() {
        let matsym::Node::Sym(n) = v.node() else {
            continue;
        };
        let Some(value) = engine.array(n) else {
            continue;
        };
        let a = to_arg(&Value::Container(value), &engine.cancel)?;
        let t = matsym::funcs::to_sym(&a, &engine.sym_ctx).map_err(sym_err)?;
        if t.is_scalar() && t.data[0] == *v {
            continue;
        }
        scalar &= t.is_scalar();
        if t.is_scalar() {
            pairs.push((v.clone(), t.data[0].clone()));
        }
        olds.push(Arg::Sym(SymArray::scalar(v.clone())));
        news.push(Arg::Sym(t));
    }
    if !scalar {
        let call = [Arg::Sym(s.clone()), Arg::List(olds), Arg::List(news)];
        return one(engine, "subs", &call, Some(out));
    }
    engine.sym_ctx.cancel = engine.cancel.clone();
    let ctx = &mut engine.sym_ctx;
    let data = s
        .data
        .iter()
        .map(|e| matsym::subs::subs_map_ctx(e, &pairs, ctx))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(sym_err)?;
    let r = SymArray::from_vec(data, &s.dims).map_err(sym_err)?;
    Ok(Value::Container(Array::Sym(r)))
}

/// A sym array of constants (numbers, pi, sqrt(2)) as double; `None` if any element is symbolic.
fn exact_double(engine: &mut Engine, s: &SymArray) -> Result<Option<Value>> {
    if !s.data.iter().all(matsym::array::is_constant_expr) {
        return Ok(None);
    }
    one(engine, "double", &[Arg::Sym(s.clone())], None).map(Some)
}

/// Conversion characters of a printf format in argument order (`*` widths included).
fn conversions(f: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut it = f.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            continue;
        }
        if it.peek() == Some(&'%') {
            it.next();
            continue;
        }
        while let Some(&d) = it.peek() {
            if d == '*' {
                out.push('*');
            } else if !(d.is_ascii_digit() || "-+ #.$lh".contains(d)) {
                break;
            }
            it.next();
        }
        if let Some(d) = it.next() {
            out.push(d);
        }
    }
    out
}

/// num2str, mat2str, sprintf, fprintf with sym arguments: exact numbers print as doubles,
/// symbolic elements (and every element under `%s`/`%c`) as their printed form.
fn print_call(
    engine: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    let mut values: Vec<Value> = Vec::with_capacity(args.len());
    if matches!(name, "num2str" | "mat2str") {
        let Value::Container(Array::Sym(s)) = &args[0] else {
            return Err(format!("{name}: a sym format argument is not supported"));
        };
        match exact_double(engine, s)? {
            Some(d) => values.push(d),
            None if name == "num2str" || s.is_scalar() => {
                return Ok(Value::Text(print_text(
                    s,
                    &engine.sym_ctx.prefs,
                    engine.sym_ctx.digits,
                )));
            }
            None => {
                let mut p = engine.sym_ctx.prefs.clone();
                p.abbreviate_output = false;
                let digits = engine.sym_ctx.digits;
                let (r, c) = dims2(&s.dims);
                let rows: Vec<String> = (0..r)
                    .map(|i| {
                        let e = (0..c).map(|j| {
                            matsym::print::to_matlab_with_prefs(&s.data[i + j * r], &p, digits)
                        });
                        e.collect::<Vec<_>>().join(" ")
                    })
                    .collect();
                return Ok(Value::Text(format!("[{}]", rows.join(";"))));
            }
        }
        values.extend(args[1..].iter().cloned());
        return engine.call(name, values, out);
    }
    // fprintf(fid, format, ...) takes the format second.
    let at = usize::from(name == "fprintf" && args.len() > 1 && text_of(&args[0]).is_none());
    // A sym file id would come back to this hook through engine.call and recurse forever.
    if at == 1 && matches!(args[0], Value::Container(Array::Sym(_))) {
        return Err(
            "Invalid file identifier. Use fopen to generate a valid file identifier.".into(),
        );
    }
    let mut convs = Vec::new();
    let (mut slot, mut force) = (0usize, Vec::new());
    for (k, v) in args.iter().enumerate() {
        if k == at {
            match v {
                Value::Container(Array::Sym(s)) => values.push(Value::Text(print_text(
                    s,
                    &engine.sym_ctx.prefs,
                    engine.sym_ctx.digits,
                ))),
                _ => values.push(v.clone()),
            }
            convs = conversions(&text_of(v).unwrap_or_default());
            continue;
        }
        if k < at {
            values.push(v.clone());
            continue;
        }
        let Value::Container(Array::Sym(s)) = v else {
            slot += match text_of(v) {
                Some(_) => 1,
                None => v.clone().array(&engine.cancel).map_or(1, |a| a.len()),
            };
            values.push(v.clone());
            continue;
        };
        for e in s.data.iter() {
            let c = convs.get(slot % convs.len().max(1)).copied().unwrap_or('s');
            let one_elem = SymArray::scalar(e.clone());
            let num = if matches!(c, 's' | 'c') {
                None
            } else {
                exact_double(engine, &one_elem)?
            };
            if num.is_none() && !matches!(c, 's' | 'c') {
                force.push(slot);
            }
            slot += 1;
            let mut p = engine.sym_ctx.prefs.clone();
            p.abbreviate_output = false;
            let digits = engine.sym_ctx.digits;
            values.push(num.unwrap_or_else(|| {
                Value::Text(matsym::print::to_matlab_with_prefs(e, &p, digits))
            }));
        }
    }
    // A symbolic element under %d/%f prints its form: that slot's conversion becomes %s.
    if !force.is_empty()
        && let Some(f) = text_of(&values[at])
        && let Some(f) = force_text_slots(&f, slot, &force)
    {
        // Same text class as the caller's format, so escapes are handled the same way.
        values[at] = match &values[at] {
            Value::Container(Array::Character(_)) => Value::Container(Array::Character(
                CharacterRow::from_text(&f, &engine.cancel)?,
            )),
            Value::QuotedString(_) => Value::QuotedString(f),
            _ => Value::Text(f),
        };
    }
    engine.call(name, values, out)
}

/// The format repeated once per cycle of `slots` arguments, with the conversions of the
/// `force` slots turned into `%s` (flags and width kept). `None` for `*` widths or huge output.
fn force_text_slots(f: &str, slots: usize, force: &[usize]) -> Option<String> {
    let chars: Vec<char> = f.chars().collect();
    // (start, flags-and-width end, end) of each conversion.
    let mut specs = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '%' {
            i += 1;
            continue;
        }
        if chars.get(i + 1) == Some(&'%') {
            i += 2;
            continue;
        }
        let start = i;
        i += 1;
        while i < chars.len() && (chars[i].is_ascii_digit() || "-+ #$".contains(chars[i])) {
            i += 1;
        }
        let width_end = i;
        while i < chars.len() && (chars[i].is_ascii_digit() || ".lh*".contains(chars[i])) {
            i += 1;
        }
        if chars[start..i].contains(&'*') || i >= chars.len() {
            return None;
        }
        i += 1;
        specs.push((start, width_end, i));
    }
    let n = specs.len();
    if n == 0 || slots.div_ceil(n).saturating_mul(chars.len()) > 1 << 20 {
        return None;
    }
    let mut out = String::new();
    for copy in 0..slots.div_ceil(n) {
        let mut pos = 0;
        for (k, &(start, width_end, end)) in specs.iter().enumerate() {
            out.extend(&chars[pos..start]);
            if force.binary_search(&(copy * n + k)).is_ok() {
                out.extend(&chars[start..width_end]);
                out.push('s');
            } else {
                out.extend(&chars[start..end]);
            }
            pos = end;
        }
        out.extend(&chars[pos..]);
    }
    Some(out)
}

/// `a:b` / `a:s:b` with a sym operand (crate `colon`).
pub(super) fn range(
    engine: &mut Engine,
    first: &Value,
    step: Option<&Value>,
    last: &Value,
) -> Result<Value> {
    let mut args = vec![to_arg(first, &engine.cancel)?];
    if let Some(s) = step {
        args.push(to_arg(s, &engine.cancel)?);
    }
    args.push(to_arg(last, &engine.cancel)?);
    one(engine, "colon", &args, None)
}

/// `clear all` closes the symbolic engine: every assumption goes (assume doc page).
pub(super) fn clear_all_assumptions(engine: &mut Engine) {
    engine.sym_ctx.assumptions.clear_all();
}

// ---- g1 stage 2: matlabFunction, fplot on sym (code text from matsym::mcode)

/// One input of a generated function: a variable, or a vector argument `inK` of variables.
enum McInput {
    Named(String),
    Vector {
        arg: String,
        dims: Vec<usize>,
        elems: Vec<String>,
    },
}

fn mc_symbol_name(e: &matsym::Expr) -> Result<String> {
    match e.node() {
        matsym::Node::Sym(n) => Ok(n.to_string()),
        _ => Err("Variables must be symbolic variables (the 'Vars' value).".into()),
    }
}

fn mc_inputs(spec: Arg) -> Result<Vec<McInput>> {
    let items = match spec {
        Arg::List(items) => items,
        Arg::Sym(s) => {
            return s
                .data
                .iter()
                .map(|e| mc_symbol_name(e).map(McInput::Named))
                .collect();
        }
        Arg::Text(t) => vec![Arg::Text(t)],
        _ => return Err("'Vars' must be a sym vector, a cell array or text.".into()),
    };
    let mut out = Vec::with_capacity(items.len());
    for (k, it) in items.into_iter().enumerate() {
        match it {
            Arg::Text(t) if is_identifier(&t) => out.push(McInput::Named(t)),
            Arg::Sym(s) if s.is_scalar() => out.push(McInput::Named(mc_symbol_name(&s.data[0])?)),
            Arg::Sym(s) => out.push(McInput::Vector {
                arg: format!("in{}", k + 1),
                dims: s.dims.clone(),
                elems: s.data.iter().map(mc_symbol_name).collect::<Result<_>>()?,
            }),
            _ => return Err("'Vars' must contain symbolic variables or vectors of them.".into()),
        }
    }
    Ok(out)
}

fn mc_text_list(v: &Value, cancel: &AtomicBool) -> Result<Vec<String>> {
    match to_arg(v, cancel)? {
        Arg::Text(t) if is_identifier(&t) => Ok(vec![t]),
        Arg::Text(t) => Err(format!("Invalid output variable name '{t}' in 'Outputs'.")),
        Arg::List(items) => items
            .into_iter()
            .map(|a| match a {
                Arg::Text(t) if is_identifier(&t) => Ok(t),
                _ => Err("'Outputs' must be a cell array of variable names.".to_string()),
            })
            .collect(),
        _ => Err("'Outputs' must be a cell array of variable names.".into()),
    }
}

fn mc_bool_flag(v: &Value, key: &str, cancel: &AtomicBool) -> Result<bool> {
    match to_arg(v, cancel)? {
        Arg::Logical { data, .. } if data.len() == 1 => Ok(data[0]),
        Arg::Double { re, im: None, .. } if re.len() == 1 && (re[0] == 0.0 || re[0] == 1.0) => {
            Ok(re[0] != 0.0)
        }
        _ => Err(format!(
            "Value of '{key}' must be a logical scalar (true or false)."
        )),
    }
}

/// Split an odeToVectorField indexed state name like `Y[1]` into `("Y", "1")`.
fn indexed_state(name: &str) -> Option<(&str, &str)> {
    let (base, rest) = name.split_once('[')?;
    let idx = rest.strip_suffix(']')?;
    if is_identifier(base) && !idx.is_empty() && idx.bytes().all(|b| b.is_ascii_digit()) {
        Some((base, idx))
    } else {
        None
    }
}

/// `matlabFunction(f, g, ..., 'Vars', v, 'Outputs', o, 'File', name)` (doc page): an anonymous
/// handle `@(x,y)...` (several outputs through `deal`), or a function file and `@name`.
pub(super) fn matlab_function(
    engine: &mut Engine,
    args: &[Value],
    arg_names: &[String],
    out: &mut Execution,
) -> Result<Value> {
    let cancel = engine.cancel.clone();
    let mut exprs: Vec<SymArray> = Vec::new();
    let mut fun_args: Option<Vec<String>> = None;
    let mut k = 0;
    while k < args.len() && text_of(&args[k]).is_none() {
        let s = match to_arg(&args[k], &cancel)? {
            Arg::Sym(s) => s,
            a @ (Arg::Double { .. } | Arg::Logical { .. }) => {
                match crate_call(engine, "sym", &[a], 1, Some(out)) {
                    Some(Ok(mut o)) if !o.is_empty() => match o.remove(0) {
                        Arg::Sym(s) => s,
                        _ => return Err("matlabFunction: expected sym input".into()),
                    },
                    Some(Err(e)) => return Err(e),
                    _ => return Err("matlabFunction: expected sym input".into()),
                }
            }
            _ => return Err("matlabFunction: expressions must be sym values".into()),
        };
        match matsym::symfun::SymFun::of(&s) {
            Some(f) => {
                if fun_args.is_none() {
                    fun_args = Some(f.args.iter().map(|a| a.to_string()).collect());
                }
                exprs.push(f.body);
            }
            None => exprs.push(s),
        }
        k += 1;
    }
    if exprs.is_empty() {
        return Err("Not enough input arguments.".into());
    }
    let (mut vars, mut outputs, mut file, mut optimize) = (None, None, None, None);
    while k < args.len() {
        let key =
            text_of(&args[k]).ok_or("Name-value arguments must be names followed by values.")?;
        let val = args
            .get(k + 1)
            .ok_or("Name-value arguments must come in pairs.")?;
        match key.to_ascii_lowercase().as_str() {
            "vars" => vars = Some(mc_inputs(to_arg(val, &cancel)?)?),
            "outputs" => outputs = Some(mc_text_list(val, &cancel)?),
            "file" => file = Some(text_of(val).ok_or("'File' must be a file name.")?),
            "optimize" => optimize = Some(mc_bool_flag(val, "Optimize", &cancel)?),
            "comments" => {}
            "sparse" => {
                if val
                    .clone()
                    .matrix(&cancel)?
                    .data()
                    .iter()
                    .any(|&v| v != 0.0)
                {
                    return Err("matlabFunction 'Sparse' output is not supported yet".into());
                }
            }
            _ => return Err(format!("Invalid parameter name '{key}'.")),
        }
        k += 2;
    }
    let mut free: Vec<String> = exprs
        .iter()
        .flat_map(|a| {
            a.data
                .iter()
                .flat_map(matsym::assume::symbols)
                .collect::<Vec<_>>()
        })
        .map(|n| n.to_string())
        .collect();
    free.sort();
    free.dedup();
    let inputs = match vars {
        Some(v) => v,
        None => fun_args
            .clone()
            .unwrap_or_else(|| {
                let mut names: Vec<String> = free
                    .iter()
                    .map(|v| match indexed_state(v) {
                        Some((base, _)) => base.to_string(),
                        None => v.clone(),
                    })
                    .collect();
                names.sort();
                names.dedup();
                names
            })
            .into_iter()
            .map(McInput::Named)
            .collect(),
    };
    let mut known: Vec<&str> = Vec::new();
    let mut seen_vars = std::collections::HashSet::new();
    for i in &inputs {
        match i {
            McInput::Named(n) => {
                if !seen_vars.insert(n.as_str()) {
                    return Err(format!("Duplicate variable name '{n}' in 'Vars'."));
                }
                known.push(n);
            }
            McInput::Vector { elems, .. } => {
                for e in elems {
                    if !seen_vars.insert(e.as_str()) {
                        return Err(format!("Duplicate variable name '{e}' in 'Vars'."));
                    }
                    known.push(e.as_str());
                }
            }
        }
    }
    if let Some(v) = free.iter().find(|v| {
        !known.contains(&v.as_str())
            && !indexed_state(v).is_some_and(|(base, _)| known.contains(&base))
    }) {
        return Err(format!(
            "The free variable '{v}' must be included in the 'Vars' value."
        ));
    }
    let outputs = match outputs {
        Some(o) if o.len() != exprs.len() => {
            return Err("The number of output names must match the number of expressions.".into());
        }
        Some(o) => {
            let mut seen_out = std::collections::HashSet::new();
            for n in &o {
                if !seen_out.insert(n.as_str()) {
                    return Err(format!(
                        "Duplicate output variable name '{n}' in 'Outputs'."
                    ));
                }
            }
            o
        }
        None => {
            let mut used = std::collections::HashSet::new();
            let mut list = Vec::with_capacity(exprs.len());
            for i in 0..exprs.len() {
                let candidate = match arg_names.get(i) {
                    Some(n) if is_identifier(n) && !used.contains(n.as_str()) => n.clone(),
                    _ => {
                        let mut k = i + 1;
                        loop {
                            let name = format!("out{k}");
                            if !used.contains(name.as_str()) {
                                break name;
                            }
                            k += 1;
                        }
                    }
                };
                used.insert(candidate.clone());
                list.push(candidate);
            }
            list
        }
    };
    let lim = engine.sym_ctx.limits.clone();
    let in_names: Vec<String> = inputs
        .iter()
        .map(|i| match i {
            McInput::Named(n) => n.clone(),
            McInput::Vector { arg, .. } => arg.clone(),
        })
        .collect();
    {
        let mut seen_in = std::collections::HashSet::new();
        for n in &in_names {
            if !seen_in.insert(n.as_str()) {
                return Err(format!("Duplicate input argument name '{n}' in 'Vars'."));
            }
        }
    }
    let mut inline = std::collections::HashMap::new();
    let mut indexed_map = std::collections::HashMap::new();
    let mut prelude = Vec::new();
    for i in &inputs {
        if let McInput::Vector { arg, dims, elems } = i {
            for (j, e) in elems.iter().enumerate() {
                let r = matsym::mcode::element_ref(arg, dims, j);
                prelude.push(format!("{e} = {r};"));
                inline.insert(e.clone(), r);
            }
        }
    }
    for v in &free {
        if let Some((base, idx)) = indexed_state(v)
            && known.contains(&base)
        {
            let target = format!("{base}({idx})");
            inline.insert(v.clone(), target.clone());
            indexed_map.insert(v.clone(), target);
        }
    }
    let opts = matsym::mcode::CodeOpts {
        heaviside_at_origin: engine.sym_ctx.prefs.heaviside_at_origin.clone(),
        max_bytes: matsym::mcode::DEFAULT_MAX_CODE_BYTES,
        cancel: Some(&cancel),
    };
    let text = match file {
        Some(path) => {
            let path = if path.to_ascii_lowercase().ends_with(".m") {
                path
            } else {
                format!("{path}.m")
            };
            let stem = std::path::Path::new(&path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_owned();
            if !is_identifier(&stem) {
                return Err(format!(
                    "Invalid function name '{stem}' for the 'File' value."
                ));
            }
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let date = matsym::mcode::date_text(secs);
            let use_opt = optimize.unwrap_or(true);
            let content = if use_opt {
                let mut taken = std::collections::HashSet::new();
                taken.insert(stem.clone());
                taken.extend(in_names.iter().cloned());
                taken.extend(known.iter().map(|s| (*s).to_owned()));
                taken.extend(outputs.iter().cloned());
                taken.extend(free.iter().cloned());
                let opt = matsym::mcode::optimize_code_list_with_opts(
                    &exprs,
                    &indexed_map,
                    &taken,
                    &lim,
                    &opts,
                )
                .map_err(sym_err)?;
                matsym::mcode::function_file_optimized(
                    &stem, &outputs, &in_names, &prelude, &opt, &date,
                )
            } else {
                let bodies = matsym::mcode::code_list_with_opts(&exprs, &indexed_map, &lim, &opts)
                    .map_err(sym_err)?;
                matsym::mcode::function_file(&stem, &outputs, &in_names, &prelude, &bodies, &date)
            };
            let content = content.trim_end_matches('\n').to_owned();
            engine.call(
                "writelines",
                vec![Value::Text(content), Value::Text(path)],
                out,
            )?;
            format!("@{stem}")
        }
        None => {
            let codes = matsym::mcode::code_list_with_opts(&exprs, &inline, &lim, &opts)
                .map_err(sym_err)?;
            let body = if codes.len() == 1 {
                codes[0].clone()
            } else {
                format!("deal({})", codes.join(","))
            };
            format!("@({}){body}", in_names.join(","))
        }
    };
    engine.call("str2func", vec![Value::Text(text)], out)
}

/// `fplot(f)`, `fplot(f, [a b])`, `fplot(symfun)`: the arguments of the handle fplot, each sym
/// function replaced by its generated handle and a sym interval by its double value.
pub(super) fn fplot_args(
    engine: &mut Engine,
    args: &[Value],
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let mut new_args = Vec::with_capacity(args.len());
    for (k, a) in args.iter().enumerate() {
        let Value::Container(Array::Sym(s)) = a else {
            new_args.push(a.clone());
            continue;
        };
        let fun = matsym::symfun::SymFun::of(s);
        let constant = s.data.iter().all(|e| matsym::assume::symbols(e).is_empty());
        if k > 0 && fun.is_none() && constant {
            new_args.push(one(engine, "double", &[Arg::Sym(s.clone())], Some(out))?);
            continue;
        }
        let body = fun.as_ref().map_or_else(|| s.clone(), |f| f.body.clone());
        if !body.is_scalar() {
            return Err("fplot of a sym array is not supported yet".into());
        }
        let h = if fun.is_some() || !constant {
            matlab_function(engine, std::slice::from_ref(a), &[], out)?
        } else {
            let lim = engine.sym_ctx.limits.clone();
            let empty = std::collections::HashMap::new();
            let opts = matsym::mcode::CodeOpts {
                heaviside_at_origin: engine.sym_ctx.prefs.heaviside_at_origin.clone(),
                max_bytes: matsym::mcode::DEFAULT_MAX_CODE_BYTES,
                cancel: Some(&engine.cancel),
            };
            let c = matsym::mcode::expr_code_with_opts(&body.data[0], &empty, &lim, &opts)
                .map_err(sym_err)?;
            let text = format!("@(x){c}.*ones(size(x))");
            engine.call("str2func", vec![Value::Text(text)], out)?
        };
        new_args.push(h);
    }
    Ok(new_args)
}
