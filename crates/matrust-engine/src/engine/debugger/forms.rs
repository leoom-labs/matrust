//! Breakpoint commands and the public dbstatus interchange format. File/line
//! resolution stays off the statement hook; every mutation is transactional.
use super::*;
use crate::{
    Array, CellArray, Matrix, StructArray,
    syntax::{Statement, StatementKind},
};
use std::{io::Read, path::Path};

pub(super) const MAX_EXPRESSIONS: usize = 1_000_000;
const FIELDS: [&str; 7] = [
    "name",
    "file",
    "line",
    "anonymous",
    "expression",
    "cond",
    "identifier",
];

fn text(engine: &Engine, value: &Value) -> Result<String> {
    match value {
        Value::Text(s) | Value::QuotedString(s) => Ok(s.clone()),
        Value::Container(Array::Character(c)) if c.is_text_row() || c.is_empty() => {
            c.to_utf8(&engine.cancel)
        }
        _ => Err("Debugger argument must be a character vector or string scalar.".into()),
    }
}

fn line(engine: &Engine, value: &Value) -> Result<usize> {
    let number = match value {
        Value::Matrix(m) if m.len() == 1 => m.data()[0],
        _ => {
            let s = text(engine, value)?;
            if s.contains('@') {
                return Err(
                    "Anonymous-function breakpoints (LINE@N) are not supported yet.".into(),
                );
            }
            s.parse::<f64>()
                .map_err(|_| "Breakpoint line must be a positive integer.")?
        }
    };
    if !number.is_finite() || number < 1. || number.fract() != 0. || number > 1_000_001. {
        return Err("Breakpoint line must be a positive integer within the source limit.".into());
    }
    Ok(number as usize)
}

/// The explicit extension is a binding, not just a hint to the path search.
fn resolve(engine: &Engine, file: &str) -> Result<(PathBuf, String)> {
    resolve_with_label(engine, file, Some("Breakpoint"))
}

fn resolve_with_label(
    engine: &Engine,
    file: &str,
    label: Option<&str>,
) -> Result<(PathBuf, String)> {
    let noun = match label {
        Some(prefix) => format!("{prefix} file"),
        None => "File".to_owned(),
    };
    let invalid_noun = match label {
        Some(prefix) => format!("{} file", prefix.to_ascii_lowercase()),
        None => "file".to_owned(),
    };
    if file.is_empty() || file.len() > 32768 || file.contains('\0') {
        return Err(format!("Invalid {invalid_noun}."));
    }
    let mut parts = file.split('>');
    let file = parts.next().unwrap();
    let local = parts.collect::<Vec<_>>();
    if file.is_empty() || local.iter().any(|n| !crate::files::valid_name(n)) {
        return Err(format!("Invalid {invalid_noun} or local function."));
    }
    let input = Path::new(file);
    let explicit = input
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| matches!(*e, "m" | "mr"));
    let path = if input.is_absolute() {
        input.to_owned()
    } else if input.components().count() > 1 {
        engine
            .spath_folders()
            .into_iter()
            .map(|folder| folder.join(input))
            .find(|path| {
                path.is_file()
                    || path.with_extension("mr").is_file()
                    || path.with_extension("m").is_file()
            })
            .ok_or_else(|| format!("{noun} '{file}' not found."))?
    } else {
        let lookup = if explicit.is_some() {
            input.file_stem().and_then(|s| s.to_str()).unwrap_or(file)
        } else {
            file
        };
        engine
            .spath_files(lookup, true)
            .into_iter()
            .find(|path| {
                explicit.is_none_or(|extension| path.extension().is_some_and(|e| e == extension))
            })
            .ok_or_else(|| format!("{noun} '{file}' not found."))?
    };
    let path = if path.extension().is_none() && !path.is_file() {
        ["mr", "m"]
            .into_iter()
            .map(|e| path.with_extension(e))
            .find(|p| p.is_file())
            .unwrap_or(path)
    } else {
        path
    };
    let path = std::fs::canonicalize(path).map_err(|e| format!("{noun} '{file}': {e}"))?;
    Ok((path, local.join(">")))
}

/// Byte locations and their owning function. Function headers and closing
/// labels are excluded; branch/case headers match the general executor hooks.
fn points(statements: &[Statement], name: &str, root: &str, result: &mut BTreeMap<usize, String>) {
    for s in statements {
        match &s.kind {
            StatementKind::Function(f) => {
                let child = if name == root && f.name == root {
                    root.to_owned()
                } else {
                    format!("{name}>{}", f.name)
                };
                points(&f.body, &child, root, result);
            }
            _ => {
                result.insert(s.span.start, name.into());
            }
        }
        match &s.kind {
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for b in branches {
                    result.insert(b.byte, name.into());
                    points(&b.body, name, root, result);
                }
                points(otherwise, name, root, result);
            }
            StatementKind::Switch {
                cases, otherwise, ..
            } => {
                for c in cases {
                    result.insert(c.byte, name.into());
                    points(&c.body, name, root, result);
                }
                points(otherwise, name, root, result);
            }
            StatementKind::While { body, .. }
            | StatementKind::For { body, .. }
            | StatementKind::ParFor { body, .. }
            | StatementKind::SerialBlock { body, .. } => points(body, name, root, result),
            StatementKind::Try { body, handler, .. } => {
                points(body, name, root, result);
                points(handler, name, root, result);
            }
            _ => (),
        }
    }
}

fn read_source_file(engine: &Engine, path: &Path, label: &str) -> Result<String> {
    let mut opened = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let metadata = opened.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > 1_000_000 {
        return Err(format!(
            "{label} source must be a regular file of at most 1 MB."
        ));
    }
    let mut bytes = Vec::new();
    opened
        .by_ref()
        .take(1_000_001)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1_000_000 {
        return Err(format!("{label} source exceeds 1 MB."));
    }
    let source = crate::files::decode_script_source(path, bytes).map_err(|e| e.to_string())?;
    if source.len() > 1_000_000 {
        return Err(format!("{label} source exceeds 1 MB."));
    }
    engine.check_cancel()?;
    Ok(source
        .strip_prefix('\u{feff}')
        .unwrap_or(&source)
        .to_owned())
}

pub(super) fn source_points(engine: &Engine, path: &Path) -> Result<BTreeMap<usize, String>> {
    let source = read_source_file(engine, path, "Breakpoint")?;
    let root = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Invalid breakpoint file name.")?;
    let mut bytes = BTreeMap::new();
    if syntax::is_class_file(&source) {
        let class = syntax::parse_class_file(&source)
            .map_err(|e| e.message(&path.to_string_lossy(), &source))?;
        for block in class.methods {
            points(&block.methods, root, root, &mut bytes);
        }
        points(&class.functions, root, root, &mut bytes);
    } else {
        let statements = syntax::parse_detailed(&source).map_err(|e| e.to_string())?;
        points(&statements, root, root, &mut bytes);
    }
    let starts = debug_line_starts(&source);
    Ok(bytes
        .into_iter()
        .map(|(byte, name)| (starts.partition_point(|&start| start <= byte), name))
        .collect())
}

fn set(engine: &mut Engine, file: &str, requested: usize, expression: &str) -> Result<()> {
    let (path, local) = resolve(engine, file)?;
    let root = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Invalid breakpoint file name.")?;
    let selected = format!("{root}>{local}");
    let points = source_points(engine, &path)?;
    let (&line, name) = points
        .range(requested..)
        .find(|(_, name)| local.is_empty() || **name == selected)
        .ok_or(
            "No executable line at or after the requested breakpoint in the selected function.",
        )?;
    let condition = if expression.is_empty() {
        None
    } else {
        Some(syntax::parse_expression(expression)?)
    };
    if engine.debug.breakpoints.len() >= MAX_BREAKPOINTS
        && !engine.debug.breakpoints.contains_key(&(path.clone(), line))
    {
        return Err("At most 4096 breakpoints can be set.".into());
    }
    engine.debug.breakpoints.insert(
        (path, line),
        Breakpoint {
            name: name.clone(),
            expression: expression.into(),
            condition,
            enabled: true,
        },
    );
    Ok(())
}

fn event(engine: &Engine, args: &[Value]) -> Result<(String, Option<String>)> {
    let words = args
        .iter()
        .map(|v| text(engine, v))
        .collect::<Result<Vec<_>>>()?;
    let (kind, used) = match words.first().map(String::as_str) {
        Some("caught") if words.get(1).is_some_and(|s| s == "error") => ("caught error", 2),
        Some("caught error") => ("caught error", 1),
        Some("error") => ("error", 1),
        Some("warning") => ("warning", 1),
        Some("naninf") => ("naninf", 1),
        _ => return Err("Supported debugger events: error, caught error, warning, naninf.".into()),
    };
    if words.len() > used + 1 || (kind == "naninf" && words.len() != used) {
        return Err(
            "Only error, caught error and warning accept a single message identifier.".into(),
        );
    }
    let id = words.get(used).cloned();
    if id.as_ref().is_some_and(|s| {
        s.is_empty() || s.len() > 1024 || s.chars().any(char::is_whitespace) || s.contains('\0')
    }) {
        return Err("Invalid debugger message identifier.".into());
    }
    Ok((kind.into(), id))
}

fn change_inner(engine: &mut Engine, stop: bool, args: &[Value]) -> Result<()> {
    if stop && let [Value::Container(Array::Struct(s))] = args {
        return restore(engine, s);
    }
    let first = args
        .first()
        .map(|v| text(engine, v))
        .transpose()?
        .unwrap_or_default();
    if !stop && first == "all" && args.len() == 1 {
        engine.debug.breakpoints.clear();
        engine.debug.events.clear();
        return Ok(());
    }
    if first == "if" {
        let (kind, id) = event(engine, &args[1..])?;
        if stop {
            match id {
                None => {
                    engine.debug.events.insert(kind, BTreeSet::new());
                }
                Some(id) => {
                    // An unrestricted state already covers every identifier.
                    if let Some(ids) = engine.debug.events.get_mut(&kind) {
                        if !ids.is_empty() {
                            ids.insert(id);
                        }
                    } else {
                        engine.debug.events.insert(kind, BTreeSet::from([id]));
                    }
                }
            }
        } else if let Some(id) = id {
            if let Some(ids) = engine.debug.events.get_mut(&kind) {
                // Removing one ID cannot narrow an unrestricted state.
                if !ids.is_empty() {
                    ids.remove(&id);
                    if ids.is_empty() {
                        engine.debug.events.remove(&kind);
                    }
                }
            }
        } else {
            engine.debug.events.remove(&kind);
        }
        return Ok(());
    }
    let mut args = args;
    if first == "in" {
        args = &args[1..];
    }
    let file = text(
        engine,
        args.first()
            .ok_or("Expected a breakpoint file or if CONDITION.")?,
    )?;
    let mut rest = &args[1..];
    if rest
        .first()
        .is_some_and(|v| text(engine, v).is_ok_and(|s| s == "at"))
    {
        rest = &rest[1..];
        if rest.is_empty() {
            return Err("Expected a breakpoint line after at.".into());
        }
    }
    let requested = if rest
        .first()
        .is_some_and(|v| text(engine, v).is_ok_and(|s| s == "if"))
        || rest.is_empty()
    {
        None
    } else {
        let n = line(engine, &rest[0])?;
        rest = &rest[1..];
        Some(n)
    };
    let expression = if rest.is_empty() {
        String::new()
    } else if stop && text(engine, &rest[0])? == "if" && rest.len() > 1 {
        let expression = rest[1..]
            .iter()
            .map(|v| text(engine, v))
            .collect::<Result<Vec<_>>>()?
            .join(" ");
        if expression.trim().is_empty() {
            return Err("Expected a nonempty breakpoint condition.".into());
        }
        expression
    } else {
        return Err("Expected FILE [at LINE] [if EXPR].".into());
    };
    if stop {
        return set(engine, &file, requested.unwrap_or(1), &expression);
    }
    let (path, local) = resolve(engine, &file)?;
    let root = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let selected = format!("{root}>{local}");
    engine.debug.breakpoints.retain(|(p, l), b| {
        !(p == &path
            && (local.is_empty()
                || b.name == selected
                || b.name.starts_with(&format!("{selected}>")))
            && requested.is_none_or(|n| n == *l))
    });
    Ok(())
}

pub(super) fn debug_change(engine: &mut Engine, name: &str, args: &[Value]) -> Result<()> {
    let saved = engine.debug.clone();
    let result = change_inner(engine, name == "dbstop", args).and_then(|()| {
        engine.check_cancel()?;
        let count = engine.debug.breakpoints.len()
            + engine
                .debug
                .events
                .values()
                .map(|ids| ids.len().max(1))
                .sum::<usize>();
        let bytes: usize = engine
            .debug
            .breakpoints
            .values()
            .map(|b| b.expression.len())
            .sum();
        if count > MAX_BREAKPOINTS || bytes > MAX_EXPRESSIONS {
            return Err("Debugger state exceeds 4096 breakpoints or 1 MB of expressions.".into());
        }
        Ok(())
    });
    if result.is_err() {
        engine.debug = saved;
    } else {
        engine.debug.bp_generation = engine.debug.bp_generation.wrapping_add(1);
    }
    engine.debug_refresh_frame();
    result
}

fn char_array(engine: &Engine, s: &str) -> Result<Array> {
    Value::Text(s.into()).array(&engine.cancel)
}
fn numbers(values: impl IntoIterator<Item = f64>) -> Result<Array> {
    let data: Vec<_> = values.into_iter().collect();
    Ok(Matrix::from_column_vec(1, data.len(), data)?.into())
}
fn cells(engine: &Engine, values: &[String]) -> Result<Array> {
    let slots = values
        .iter()
        .map(|s| char_array(engine, s).map(Arc::new))
        .collect::<Result<Vec<_>>>()?;
    Ok(CellArray::from_shared(1, slots.len(), slots, &engine.cancel)?.into())
}

/// One row per function, with parallel line/anonymous/expression vectors, then
/// one row per event, whose identifier cell is empty for an unrestricted event.
pub(in super::super) fn debug_status(
    engine: &mut Engine,
    args: &[Value],
    display: bool,
    out: &mut Execution,
) -> Result<Value> {
    if debug_is_browser(engine) {
        if display {
            return Ok(Value::Void);
        }
        return Ok(Value::Container(
            StructArray::from_slots(
                0,
                1,
                FIELDS.iter().map(|s| (*s).into()).collect(),
                Vec::new(),
                &engine.cancel,
            )?
            .into(),
        ));
    }
    let mut complete = false;
    let mut filter = None;
    for arg in args {
        let s = text(engine, arg)?;
        if s == "-completenames" {
            if complete {
                return Err("Duplicate -completenames.".into());
            }
            complete = true;
        } else if filter.is_none() {
            filter = Some(resolve(engine, &s)?);
        } else {
            return Err("dbstatus accepts FILE and -completenames.".into());
        }
    }
    let mut groups: BTreeMap<(PathBuf, String), Vec<(usize, String)>> = BTreeMap::new();
    for ((path, line), b) in &engine.debug.breakpoints {
        if !b.enabled {
            continue;
        }
        if let Some((file, local)) = &filter {
            let root = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let selected = format!("{root}>{local}");
            if file != path
                || (!local.is_empty()
                    && b.name != selected
                    && !b.name.starts_with(&format!("{selected}>")))
            {
                continue;
            }
        }
        groups
            .entry((path.clone(), b.name.clone()))
            .or_default()
            .push((*line, b.expression.clone()));
    }
    let mut slots = Vec::new();
    let mut output = Vec::new();
    for ((path, name), entries) in &groups {
        let full_name = format!("{}>{name}", path.display());
        let shown = if complete { &full_name } else { name };
        let unconditional: Vec<_> = entries
            .iter()
            .filter(|(_, e)| e.is_empty())
            .map(|(l, _)| l.to_string())
            .collect();
        if unconditional.len() == 1 {
            output.push(format!(
                "Breakpoint for {shown} is on line {}.",
                unconditional[0]
            ));
        } else if !unconditional.is_empty() {
            output.push(format!(
                "Breakpoints for {shown} are on lines {}.",
                unconditional.join(", ")
            ));
        }
        for (line, expr) in entries.iter().filter(|(_, e)| !e.is_empty()) {
            output.push(format!(
                "Breakpoint for {shown} is on line {line} if {expr}."
            ));
        }
        slots.extend(
            [
                char_array(engine, shown)?,
                char_array(engine, &path.to_string_lossy())?,
                numbers(entries.iter().map(|(l, _)| *l as f64))?,
                numbers(entries.iter().map(|_| 0.))?,
                cells(
                    engine,
                    &entries.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>(),
                )?,
                char_array(engine, "")?,
                cells(engine, &[])?,
            ]
            .into_iter()
            .map(Arc::new),
        );
    }
    if filter.is_none() {
        for (kind, ids) in &engine.debug.events {
            if ids.is_empty() {
                output.push(format!("Stop if {kind}."));
            } else {
                for id in ids {
                    output.push(format!("Stop if {kind} {id}."));
                }
            }
            slots.extend(
                [
                    char_array(engine, "")?,
                    char_array(engine, "")?,
                    numbers([])?,
                    numbers([])?,
                    cells(engine, &[])?,
                    char_array(engine, kind)?,
                    cells(engine, &ids.iter().cloned().collect::<Vec<_>>())?,
                ]
                .into_iter()
                .map(Arc::new),
            );
        }
    }
    if display {
        for message in output {
            engine.emit(out, message)?;
        }
        return Ok(Value::Void);
    }
    let count = slots.len() / FIELDS.len();
    Ok(Value::Container(
        StructArray::from_slots(
            count,
            1,
            FIELDS.iter().map(|s| (*s).into()).collect(),
            slots,
            &engine.cancel,
        )?
        .into(),
    ))
}

fn restore(engine: &mut Engine, s: &StructArray) -> Result<()> {
    if s.len() > MAX_BREAKPOINTS {
        return Err("At most 4096 breakpoint records can be restored.".into());
    }
    let fields = FIELDS
        .iter()
        .map(|name| {
            s.field_index(name)
                .ok_or_else(|| format!("Breakpoint structure is missing {name}."))
        })
        .collect::<Result<Vec<_>>>()?;
    for row in 0..s.len() {
        engine.check_cancel()?;
        let get = |i: usize| s.get(fields[i], row).map(|a| a.as_ref());
        let txt = |i| text(engine, &Value::Container(get(i)?.clone()));
        let name = txt(0)?;
        let file = txt(1)?;
        let kind = txt(5)?;
        let vec = |i| -> Result<Vec<f64>> {
            match get(i)? {
                Array::Numeric(m) if m.rows() <= 1 || m.cols() <= 1 => Ok(m.data().to_vec()),
                _ => Err("Breakpoint line and anonymous fields must be numeric vectors.".into()),
            }
        };
        let strings = |i| -> Result<Vec<String>> {
            let Array::Cell(c) = get(i)? else {
                return Err(
                    "Breakpoint expression and identifier fields must be cell vectors.".into(),
                );
            };
            if c.rows() > 1 && c.cols() > 1 {
                return Err("Breakpoint field must be a cell vector.".into());
            }
            (0..c.len())
                .map(|i| text(engine, &Value::Container(c.get_linear(i)?.as_ref().clone())))
                .collect()
        };
        let lines = vec(2)?;
        let anonymous = vec(3)?;
        let expressions = strings(4)?;
        let ids = strings(6)?;
        if !kind.is_empty() {
            if !file.is_empty()
                || !name.is_empty()
                || !lines.is_empty()
                || !anonymous.is_empty()
                || !expressions.is_empty()
            {
                return Err("Event breakpoint has file-specific fields.".into());
            }
            let mut args = vec![Value::Text(kind.clone())];
            if ids.is_empty() {
                event(engine, &args)?;
                engine.debug.events.insert(kind, BTreeSet::new());
            } else {
                for id in &ids {
                    args.truncate(1);
                    args.push(Value::Text(id.clone()));
                    event(engine, &args)?;
                }
                engine.debug.events.insert(kind, ids.into_iter().collect());
            }
        } else {
            if lines.len() != anonymous.len() || lines.len() != expressions.len() || !ids.is_empty()
            {
                return Err(
                    "Breakpoint vectors must have matching lengths and no event identifiers."
                        .into(),
                );
            }
            if anonymous.iter().any(|n| *n != 0.) {
                return Err(
                    "Anonymous-function breakpoints (LINE@N) are not supported yet.".into(),
                );
            }
            let root = Path::new(&file)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let local = name.strip_prefix(&format!("{file}>")).unwrap_or(&name);
            let suffix = local
                .strip_prefix(root)
                .filter(|s| s.is_empty() || s.starts_with('>'))
                .ok_or("Breakpoint name does not match its file.")?;
            let target = format!("{file}{suffix}");
            for (n, expression) in lines.into_iter().zip(expressions) {
                let n = line(engine, &Value::Matrix(Matrix::scalar(n)))?;
                set(engine, &target, n, &expression)?;
            }
        }
    }
    Ok(())
}

fn parse_positive_line(s: &str) -> Result<usize> {
    let invalid = || "Line range must contain positive integer line numbers.".to_owned();
    let trimmed = s.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let n = trimmed.parse::<usize>().map_err(|_| invalid())?;
    if n == 0 {
        return Err(invalid());
    }
    Ok(n)
}

fn parse_dbtype_range(engine: &Engine, value: &Value) -> Result<(usize, usize)> {
    let invalid = || "Invalid line range: expected START or START:END.".to_owned();
    match value {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) if !m.is_empty() => {
            let data = m.data();
            let mut prev: Option<usize> = None;
            let mut first = 0usize;
            for (idx, &v) in data.iter().enumerate() {
                if !v.is_finite() || v < 1. || v.fract() != 0. || v >= usize::MAX as f64 {
                    return Err(invalid());
                }
                let n = v as usize;
                if idx == 0 {
                    first = n;
                } else if prev != Some(n.saturating_sub(1)) {
                    return Err(invalid());
                }
                prev = Some(n);
            }
            Ok((first, prev.unwrap()))
        }
        Value::Container(Array::Typed(a)) if a.len() == 1 => {
            let v = a.to_matrix()?.data()[0];
            if !v.is_finite() || v < 1. || v.fract() != 0. || v >= usize::MAX as f64 {
                return Err(invalid());
            }
            let n = v as usize;
            Ok((n, n))
        }
        _ => {
            let s = text(engine, value)?;
            let mut parts = s.split(':');
            let start = parse_positive_line(parts.next().ok_or_else(invalid)?)?;
            match parts.next() {
                None => Ok((start, start)),
                Some(end_str) if parts.next().is_none() => {
                    let end = parse_positive_line(end_str)?;
                    if start > end {
                        return Err("Invalid line range: start line exceeds end line.".into());
                    }
                    Ok((start, end))
                }
                Some(_) => Err(invalid()),
            }
        }
    }
}

fn find_function_span(
    statements: &[Statement],
    prefix: &str,
    target: &str,
    sibling_next_start: Option<usize>,
    source_len: usize,
) -> Option<(usize, usize)> {
    for (i, s) in statements.iter().enumerate() {
        let StatementKind::Function(f) = &s.kind else {
            continue;
        };
        let full = if prefix.is_empty() {
            f.name.clone()
        } else {
            format!("{prefix}>{}", f.name)
        };
        if full == target {
            let end_byte = if f.explicit_end {
                s.span.end
            } else {
                statements[i + 1..]
                    .iter()
                    .find_map(|next| {
                        matches!(next.kind, StatementKind::Function(_)).then_some(next.span.start)
                    })
                    .or(sibling_next_start)
                    .unwrap_or(source_len)
            };
            return Some((s.span.start, end_byte));
        }
        if target.starts_with(&format!("{full}>"))
            && let Some(found) = find_function_span(&f.body, &full, target, None, source_len)
        {
            return Some(found);
        }
    }
    None
}

/// Display source file lines with 1-based line numbers (`dbtype`).
pub(in super::super) fn debug_type(
    engine: &mut Engine,
    args: &[Value],
    out: &mut Execution,
) -> Result<()> {
    let (file_val, range_val) = match args {
        [file] => (file, None),
        [file, range] => (file, Some(range)),
        [] => return Err("dbtype requires a file name.".into()),
        _ => return Err("dbtype accepts at most two arguments.".into()),
    };
    let file = text(engine, file_val)?;
    let (path, local) = resolve_with_label(engine, &file, None)?;
    let source = read_source_file(engine, &path, "File")?;
    let starts = debug_line_starts(&source);
    let total_lines = if source.is_empty() {
        0
    } else if starts.last() == Some(&source.len()) {
        starts.len() - 1
    } else {
        starts.len()
    };

    let (fn_start, fn_end) = if local.is_empty() {
        (1usize, total_lines)
    } else {
        let span = if syntax::is_class_file(&source) {
            let class = syntax::parse_class_file(&source)
                .map_err(|e| e.message(&path.to_string_lossy(), &source))?;
            class
                .methods
                .iter()
                .find_map(|block| {
                    find_function_span(&block.methods, "", &local, None, source.len())
                })
                .or_else(|| find_function_span(&class.functions, "", &local, None, source.len()))
        } else {
            let statements = syntax::parse_detailed(&source).map_err(|e| e.to_string())?;
            find_function_span(&statements, "", &local, None, source.len())
        };
        let (start_byte, end_byte) = span.ok_or_else(|| {
            format!(
                "Local function '{local}' not found in '{}'.",
                path.display()
            )
        })?;
        let start_line = starts.partition_point(|&start| start <= start_byte).max(1);
        let end_line = if end_byte > start_byte {
            starts
                .partition_point(|&start| start <= end_byte.saturating_sub(1))
                .max(start_line)
        } else {
            start_line
        }
        .min(total_lines);
        (start_line, end_line)
    };

    let (start_line, end_line) = if let Some(range) = range_val {
        let (s, e) = parse_dbtype_range(engine, range)?;
        if total_lines == 0 || s > total_lines || e > total_lines {
            return Err(format!(
                "Line range {s}:{e} extends past the end of the file ({total_lines} lines)."
            ));
        }
        (s.max(fn_start), e.min(fn_end))
    } else {
        (fn_start, fn_end)
    };

    if total_lines == 0 || start_line > end_line {
        return Ok(());
    }
    for line_no in start_line..=end_line {
        let start_byte = starts[line_no - 1];
        let text = source[start_byte..]
            .split(['\r', '\n'])
            .next()
            .unwrap_or("");
        engine.emit(out, format!("{line_no:<5} {text}"))?;
    }
    Ok(())
}

/// Configure source-line echoing for scripts and functions (`echo`).
pub(in super::super) fn debug_echo(engine: &mut Engine, args: &[Value]) -> Result<()> {
    match args {
        [] => {
            engine.debug.echo_scripts = !engine.debug.echo_scripts;
        }
        [arg] => {
            let word = text(engine, arg)?;
            match word.as_str() {
                "on" => engine.debug.echo_scripts = true,
                "off" => engine.debug.echo_scripts = false,
                "all" => return Err("Expected 'echo on all' or 'echo off all'.".into()),
                _ => {
                    let (path, local) = resolve_with_label(engine, &word, Some("Echo"))?;
                    if !local.is_empty() {
                        return Err("echo applies to a file, not a local function.".into());
                    }
                    let current = engine
                        .debug
                        .echo_files
                        .get(&path)
                        .copied()
                        .unwrap_or(engine.debug.echo_all_functions);
                    engine.debug.echo_files.insert(path, !current);
                }
            }
        }
        [first, second] => {
            let a = text(engine, first)?;
            let b = text(engine, second)?;
            match (a.as_str(), b.as_str()) {
                ("on", "all") => {
                    engine.debug.echo_all_functions = true;
                    engine.debug.echo_files.clear();
                }
                ("off", "all") => {
                    engine.debug.echo_all_functions = false;
                    engine.debug.echo_files.clear();
                }
                (_, "on" | "off") => {
                    let (path, local) = resolve_with_label(engine, &a, Some("Echo"))?;
                    if !local.is_empty() {
                        return Err("echo applies to a file, not a local function.".into());
                    }
                    engine.debug.echo_files.insert(path, b == "on");
                }
                _ => {
                    return Err(
                        "Expected echo [on|off], echo [on|off] all, or echo FILE [on|off].".into(),
                    );
                }
            }
        }
        _ => return Err("echo accepts at most two arguments.".into()),
    }
    engine.debug_refresh_frame();
    Ok(())
}
