//! Inputs of a block-diagram run and model files:
//! - the workspace data a From Workspace block or a loaded root Inport plays
//!   back (a matrix `[t, u]`, a structure with time, a timeseries, a
//!   Simulink.SimulationData.Dataset), resolved into the run's copy of the
//!   diagram before it is compiled;
//! - Simulink.SimulationInput: model parameters, block parameters,
//!   variables and external input for one run, and `sim` of one or of an
//!   array of them;
//! - save_system, load_system and open_system (`crate::blocksim::file`).
use super::blocksim::{
    BlocksimOpsExt, RunChanges, chars, format_param_arg_struct, into_value, parameter_text,
};
use super::{Engine, Execution, Value};
use crate::blocksim::diagram::{Diagram, Loaded};
use crate::blocksim::file;
use crate::blocksim::output::SimulationOutput;
use crate::blocksim::registry::{Obj, valid_model_name};
use crate::blocksim::signal::{DType, Dims};
use crate::syntax::{Expr, PathStep};
use crate::{Array, FunctionHandle, Matrix, Result, StructArray};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub(super) const CLASS: &str = "Simulink.SimulationInput";

// ------------------------------------------------------------ input data

/// What a value holds as input data.
enum Data {
    /// `[]`: no data.
    Empty,
    /// `[t, u1 ... un]`: the time and one column per signal element.
    Columns(Matrix),
    /// One signal (a timeseries), or one per port (a structure's signals,
    /// a dataset's elements).
    Signals(Vec<Loaded>),
}

const FORMS: &str = "a matrix [t, u], a structure with time and signals.values, a timeseries or a Simulink.SimulationData.Dataset";

/// The samples of `values` over `time`: 2-D values have one row per time
/// value; N-D values have the samples along the last dimension.
fn samples(time: &[f64], values: &Matrix, time_first: bool) -> Result<Loaded> {
    let dims = values.dims();
    if time_first {
        let (n, width) = (values.rows(), values.cols());
        let mut data = Vec::with_capacity(values.len());
        for k in 0..n {
            for j in 0..width {
                data.push(values.data()[j * n + k]);
            }
        }
        return Ok(Loaded {
            time: time.to_vec(),
            data,
            dims: Dims::Vector(width),
            dtype: None,
        });
    }
    if dims.len() > 3 {
        return Err(
            "samples with more than two dimensions are not supported yet (use vector or matrix samples)"
                .into(),
        );
    }
    Ok(Loaded {
        time: time.to_vec(),
        data: values.data().to_vec(),
        dims: Dims::Matrix(values.rows(), values.cols()),
        dtype: None,
    })
}

fn numeric(a: &Array, what: &str, cancel: &AtomicBool) -> Result<Matrix> {
    match a {
        Array::Numeric(m) => Ok(m.clone()),
        Array::Logical(l) => l.to_numeric(cancel),
        other => Err(format!(
            "{what} must be a real double array; it is a {} array (other data types are not supported yet)",
            other.class()
        )),
    }
}

/// A structure with `time` (a vector, or [] for a structure without time)
/// and `signals` with `values`: one signal per element of `signals`.
fn structure_signals(s: &StructArray, cancel: &AtomicBool) -> Result<Vec<Loaded>> {
    let field = |s: &StructArray, name: &str, k: usize| -> Option<Arc<Array>> {
        s.field_index(name).and_then(|f| s.get(f, k).ok()).cloned()
    };
    if s.len() != 1 {
        return Err("the structure must be 1-by-1 with the fields time and signals".into());
    }
    let Some(signals) = field(s, "signals", 0) else {
        return Err(
            "the structure needs the field signals (with the field values) and optionally time (a vector, or [] for one sample per sample period)"
                .into(),
        );
    };
    let time = match field(s, "time", 0) {
        Some(t) => numeric(&t, "the time field", cancel)?,
        None => Matrix::filled(0, 0, 0.)?,
    };
    if time.is_nd() || (time.rows() != 1 && time.cols() != 1 && !time.is_empty()) {
        return Err("the time field must be a vector".into());
    }
    let Array::Struct(signals) = signals.as_ref() else {
        return Err("the signals field must be a structure with the field values".into());
    };
    let mut found = Vec::with_capacity(signals.len());
    for k in 0..signals.len() {
        let values = field(signals, "values", k)
            .ok_or("the signals field must be a structure with the field values")?;
        let values = numeric(&values, "signals.values", cancel)?;
        if values.is_empty() {
            return Err("signals.values is empty".into());
        }
        let loaded = samples(time.data(), &values, !values.is_nd())?;
        if !time.is_empty() && time.len() != loaded.len() {
            return Err(format!(
                "signals.values has {} samples (rows; the last dimension of an N-D array) for {} time values",
                loaded.len(),
                time.len()
            ));
        }
        found.push(loaded);
    }
    Ok(found)
}

fn timeseries_signal(e: &Engine, ts: &super::timeseries::Timeseries) -> Result<Loaded> {
    let data = numeric(
        &ts.property("Data", &e.cancel)?,
        "the timeseries data",
        &e.cancel,
    )?;
    if ts.len() == 0 {
        return Err("the timeseries has no samples".into());
    }
    samples(ts.time(), &data, ts.is_time_first())
}

/// The input data a workspace value holds.
fn input_data(e: &Engine, v: &Value) -> Result<Data> {
    let columns = |m: Matrix| -> Result<Data> {
        if m.is_empty() {
            Ok(Data::Empty)
        } else if m.is_nd() || m.cols() < 2 {
            Err(format!(
                "a matrix must hold the time in its first column and the signal in the next ones ([t, u]); the value is {}",
                m.dims()
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join("-by-")
            ))
        } else {
            Ok(Data::Columns(m))
        }
    };
    match v {
        Value::Matrix(m) => return columns(m.clone()),
        Value::Logical(l) => return columns(l.to_numeric(&e.cancel)?),
        _ => {}
    }
    if let Some(ts) = super::objects::timeseries_value(e, v) {
        return Ok(Data::Signals(vec![timeseries_signal(e, &ts)?]));
    }
    if let Some(d) = super::blocksim::sim_data_value(e, v) {
        let mut found = Vec::new();
        for values in d.values() {
            let ts = super::objects::timeseries_value(e, &Value::Container(values.clone()))
                .ok_or("an element of the dataset has no timeseries Values")?;
            found.push(timeseries_signal(e, &ts)?);
        }
        return Ok(Data::Signals(found));
    }
    if let Value::Container(Array::Struct(s)) = v
        && s.field_index("signals").is_some()
    {
        return structure_signals(s, &e.cancel).map(Data::Signals);
    }
    Err(format!("the value must be {FORMS}"))
}

/// `[t, u]` columns `from..from + width` (counted after the time column)
/// as one signal.
fn columns_signal(m: &Matrix, from: usize, width: usize, dims: Dims) -> Loaded {
    let n = m.rows();
    let mut data = Vec::with_capacity(n * width);
    for k in 0..n {
        for j in from..from + width {
            data.push(m.data()[(j + 1) * n + k]);
        }
    }
    Loaded {
        time: m.data()[..n].to_vec(),
        data,
        dims,
        dtype: None,
    }
}

/// Splits a comma-separated list at its top-level commas (outside
/// brackets and quoted text).
fn split_list(text: &str) -> Vec<String> {
    let mut items = vec![String::new()];
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    // The last character that is not a space: a quote after a value is a
    // transpose, not the start of text.
    let mut before = ' ';
    for c in text.chars() {
        let item = items.last_mut().unwrap();
        if let Some(q) = quote {
            item.push(c);
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' if !(before.is_alphanumeric()
                || matches!(before, ')' | ']' | '}' | '\'' | '.' | '_')) =>
            {
                quote = Some(c);
            }
            '"' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                items.push(String::new());
                before = ' ';
                continue;
            }
            _ => {}
        }
        item.push(c);
        if !c.is_whitespace() {
            before = c;
        }
    }
    items.into_iter().map(|s| s.trim().to_string()).collect()
}

/// The dimensions a root Inport declares (None for -1, inherited).
fn declared_dims(
    e: &mut Engine,
    d: &Diagram,
    b: usize,
    out: &mut Execution,
) -> Result<Option<Dims>> {
    let text = d.blocks[b].param("PortDimensions").unwrap_or("-1");
    let bad = |why: &str| {
        format!(
            "Error in '{}': parameter 'PortDimensions' ('{text}') {why}",
            d.block_path(b)
        )
    };
    let m = e
        .bs_eval_base(text, out)
        .map_err(|err| bad(&format!("cannot be evaluated: {err}")))?;
    let whole = |x: f64| x >= 1. && x.fract() == 0. && x <= (1u32 << 24) as f64;
    match m.data() {
        [x] if *x == -1. => Ok(None),
        [n] if whole(*n) => Ok(Some(Dims::Vector(*n as usize))),
        [r, c] if whole(*r) && whole(*c) => Ok(Some(Dims::Matrix(*r as usize, *c as usize))),
        _ => Err(bad("must be -1 (inherited), a width or [rows, columns]")),
    }
}

/// Extracts signal samples from a `.mat` array-format matrix: row 1 is time,
/// rows `2..=rows` are the signal values at each sample column (stage 4 s4f).
fn from_file_matrix(m: &Matrix, var_name: &str) -> Result<Loaded> {
    if m.is_nd() {
        return Err(format!(
            "variable '{var_name}' has {} dimensions; From File array format requires a 2-D matrix (row 1 = time, rows 2..end = signal data)",
            m.dims().len()
        ));
    }
    if m.is_empty() {
        return Err(format!("variable '{var_name}' is empty"));
    }
    if m.rows() < 2 {
        return Err(format!(
            "variable '{var_name}' is {}-by-{}; From File array format requires at least 2 rows (row 1 = time, rows 2..end = signal data)",
            m.rows(),
            m.cols()
        ));
    }
    let rows = m.rows();
    let cols = m.cols();
    let width = rows - 1;
    let mut time = Vec::with_capacity(cols);
    let mut data = Vec::with_capacity(cols.saturating_mul(width));
    for k in 0..cols {
        let col = &m.data()[k * rows..(k + 1) * rows];
        time.push(col[0]);
        data.extend_from_slice(&col[1..]);
    }
    Ok(Loaded {
        time,
        data,
        dims: Dims::Vector(width),
        dtype: None,
    })
}

/// Extracts signal samples from a `.mat` Timeseries struct (`Time` and `Data`
/// fields, as written by `To File` with `SaveFormat = 'Timeseries'`).
fn from_file_struct(s: &StructArray, var_name: &str, cancel: &AtomicBool) -> Result<Loaded> {
    if s.len() != 1 {
        return Err(format!("struct variable '{var_name}' must be 1-by-1"));
    }
    let field = |name: &str| s.field_index(name).and_then(|f| s.get(f, 0).ok()).cloned();
    let Some(time_arr) = field("Time") else {
        return Err(format!(
            "struct variable '{var_name}' is missing required 'Time' field (Timeseries format)"
        ));
    };
    let Some(data_arr) = field("Data") else {
        return Err(format!(
            "struct variable '{var_name}' is missing required 'Data' field (Timeseries format)"
        ));
    };
    let time = match time_arr.as_ref() {
        Array::Numeric(m) => m.clone(),
        Array::Logical(l) => l.to_numeric(cancel)?,
        Array::Typed(t) => t.to_matrix()?,
        Array::Complex(_) => {
            return Err(format!(
                "variable '{var_name}': timeseries 'Time' must be real"
            ));
        }
        other => {
            return Err(format!(
                "variable '{var_name}': timeseries 'Time' must be numeric, not {}",
                other.class()
            ));
        }
    };
    if time.is_empty() || time.is_nd() || (time.rows() != 1 && time.cols() != 1) {
        return Err(format!(
            "variable '{var_name}': timeseries 'Time' must be a non-empty vector"
        ));
    }
    let n = time.len();
    let data = match data_arr.as_ref() {
        Array::Numeric(m) => m.clone(),
        Array::Logical(l) => l.to_numeric(cancel)?,
        Array::Typed(t) => t.to_matrix()?,
        Array::Complex(_) => {
            return Err(format!(
                "variable '{var_name}': timeseries 'Data' is complex; From File supports real signals only"
            ));
        }
        other => {
            return Err(format!(
                "variable '{var_name}': timeseries 'Data' must be numeric, not {}",
                other.class()
            ));
        }
    };
    if data.is_empty() {
        return Err(format!("variable '{var_name}': timeseries 'Data' is empty"));
    }
    let dims = data.dims();
    if dims.len() == 3 {
        if dims[2] != n {
            return Err(format!(
                "variable '{var_name}': timeseries 'Data' has {} samples along dimension 3 for {n} time values",
                dims[2]
            ));
        }
        return Ok(Loaded {
            time: time.data().to_vec(),
            data: data.data().to_vec(),
            dims: Dims::Matrix(dims[0], dims[1]),
            dtype: None,
        });
    }
    if dims.len() > 3 {
        return Err(format!(
            "variable '{var_name}': timeseries 'Data' with {} dimensions is not supported (maximum 3 dimensions)",
            dims.len()
        ));
    }
    let (r, c) = (data.rows(), data.cols());
    if n == 1 {
        return Ok(Loaded {
            time: time.data().to_vec(),
            data: data.data().to_vec(),
            dims: if r == 1 {
                Dims::Vector(c)
            } else {
                Dims::Matrix(r, c)
            },
            dtype: None,
        });
    }
    if r == n {
        return samples(time.data(), &data, true);
    }
    if r == 1 && c == n {
        return Ok(Loaded {
            time: time.data().to_vec(),
            data: data.data().to_vec(),
            dims: Dims::Vector(1),
            dtype: None,
        });
    }
    Err(format!(
        "variable '{var_name}': timeseries 'Data' has size {r}-by-{c}, which does not match {n} time values"
    ))
}

fn from_file_value(array: &Array, var_name: &str, cancel: &AtomicBool) -> Result<Loaded> {
    match array {
        Array::Numeric(m) => from_file_matrix(m, var_name),
        Array::Logical(l) => from_file_matrix(&l.to_numeric(cancel)?, var_name),
        Array::Typed(t) => from_file_matrix(&t.to_matrix()?, var_name),
        Array::Complex(_) => Err(format!(
            "variable '{var_name}' is complex; From File supports real signals only"
        )),
        Array::Struct(s) => from_file_struct(s, var_name, cancel),
        other => Err(format!(
            "variable '{var_name}' has unsupported class '{}'; From File expects a 2-D numeric array or a Timeseries struct with 'Time' and 'Data' fields",
            other.class()
        )),
    }
}

/// Resolves and loads one `From File` block's `.mat` file (stage 4 s4f).
fn load_from_file(e: &Engine, block_path: &str, raw_name: &str) -> Result<Loaded> {
    let fail = |why: String| format!("Error in '{block_path}': From File '{raw_name}': {why}");
    if raw_name.is_empty() {
        return Err(fail("parameter 'FileName' must not be empty".into()));
    }
    let path = e.files_read_path(raw_name, ".mat").map_err(fail)?;
    let catalog = crate::files::inspect_workspace(&path, &e.cancel)
        .map_err(|err| fail(format!("cannot read MAT file '{}': {err}", path.display())))?;
    let first = catalog.variables().next().ok_or_else(|| {
        fail(format!(
            "MAT file '{}' contains no variables",
            path.display()
        ))
    })?;
    let var_name = first.name.clone();
    let selected = std::collections::BTreeSet::from([var_name.clone()]);
    let mut vars = crate::files::load_selected_arrays(&catalog, &selected, &e.cancel)
        .map_err(|err| fail(format!("cannot load variable '{var_name}': {err}")))?;
    let array = vars.remove(&var_name).ok_or_else(|| {
        fail(format!(
            "MAT file '{}' contains no variables",
            path.display()
        ))
    })?;
    let loaded = from_file_value(&array, &var_name, &e.cancel).map_err(fail)?;
    loaded.check().map_err(fail)?;
    if loaded.time.is_empty() {
        return Err(fail("loaded data has no timestamps".into()));
    }
    Ok(loaded)
}

/// Resolves and validates one `Enumerated Constant` block's `OutDataTypeStr`
/// (`Enum: <ClassName>`) and `Value` expression (stage 4 s4g).
fn resolve_enumerated_constant(
    e: &mut Engine,
    block_path: &str,
    raw_dt: &str,
    raw_val: &str,
    eval_val: &str,
    out: &mut Execution,
) -> Result<Loaded> {
    let raw_dt = raw_dt.trim();
    let class_name = if raw_dt.len() >= 5 && raw_dt.as_bytes()[..5].eq_ignore_ascii_case(b"enum:") {
        raw_dt[5..].trim()
    } else {
        ""
    };
    if class_name.is_empty() {
        return Err(format!(
            "Error in '{block_path}': parameter 'OutDataTypeStr' ('{raw_dt}') must specify an enumeration data type in the form 'Enum: <ClassName>'"
        ));
    }
    if class_name == "Simulink.IntEnumType" {
        return Err(format!(
            "Error in '{block_path}': parameter 'OutDataTypeStr' ('{raw_dt}') must specify a concrete enumeration class, not 'Simulink.IntEnumType'"
        ));
    }
    let expected_dtype = DType::Typed(
        e.cls_check_int_enum(class_name, out)
            .map_err(|err| {
                format!("Error in '{block_path}': parameter 'OutDataTypeStr' ('{raw_dt}'): {err}")
            })?
            .ok_or_else(|| {
                format!(
                    "Error in '{block_path}': enumeration class '{class_name}' specified by 'OutDataTypeStr' ('{raw_dt}') was not found"
                )
            })?,
    );
    let raw_val = raw_val.trim();
    let eval_val = eval_val.trim();
    if raw_val.is_empty() {
        return Err(format!(
            "Error in '{block_path}': parameter 'Value' must specify an enumeration member of 'Enum: {class_name}'"
        ));
    }
    let value = e.bs_eval_value(eval_val, out).map_err(|err| {
        format!(
            "Error in '{block_path}': parameter 'Value' ('{raw_val}') cannot be evaluated: {err}"
        )
    })?;
    let array = match super::blocksim_a1::parameter_value(e, &value)? {
        Some(inner) => inner,
        None => value.array(&e.cancel)?,
    };
    let Some((actual_class, rows, cols, nc, data)) = super::classdef::cls_enum_values(&array)
    else {
        let actual = super::lang_more::lng_class(&array);
        return Err(format!(
            "Error in '{block_path}': parameter 'Value' ('{raw_val}') must be an enumerated value of type 'Enum: {class_name}', not '{actual}' (raw numeric values are not accepted)"
        ));
    };
    let dtype = DType::Typed(nc);
    let dims = Dims::of_param(rows, cols, true);
    if actual_class != class_name {
        return Err(format!(
            "Error in '{block_path}': parameter 'Value' ('{raw_val}') has class '{actual_class}', expected 'Enum: {class_name}'"
        ));
    }
    if dtype != expected_dtype || data.is_empty() {
        return Err(format!(
            "Error in '{block_path}': parameter 'Value' ('{raw_val}') did not produce a valid value for 'Enum: {class_name}'"
        ));
    }
    Ok(Loaded {
        time: Vec::new(),
        data,
        dims,
        dtype: Some(dtype),
    })
}

/// Evaluates the data expressions of the From Workspace blocks, loads the
/// `.mat` files of the From File blocks, resolves `Enumerated Constant`
/// blocks, and, with LoadExternalInput 'on'
/// (or external input given as a value), resolves the external input of the
/// root Inport blocks, storing the samples on the blocks of `d`, the copy
/// of the diagram this run compiles.
pub(super) fn resolve_inputs(
    e: &mut Engine,
    d: &mut Diagram,
    overrides: &[(String, String)],
    external: Option<&Array>,
    ensure_scope: &mut impl FnMut(&mut Engine, &str, &mut Execution) -> Result<()>,
    out: &mut Execution,
) -> Result<()> {
    for b in 0..d.blocks.len() {
        if d.blocks[b].block_type == "SubSystem" && d.blocks[b].mask_type == "Enumerated Constant" {
            let parent = d.blocks[b].parent.clone();
            let scope = d.workspace_scope_for(&parent).to_string();
            let mask_vars = if parent.is_empty() {
                Vec::new()
            } else {
                let mut eval_scoped = |ws_scope: &str, expr: &str| {
                    ensure_scope(e, ws_scope, out)?;
                    e.bs_eval_base(expr, out)
                };
                crate::blocksim::blocks::p1::ancestor_mask_vars(d, &parent, &mut eval_scoped)?
            };
            ensure_scope(e, &scope, out)?;
            let raw_dt = d.blocks[b]
                .param("OutDataTypeStr")
                .unwrap_or("")
                .to_string();
            let raw_val = d.blocks[b].param("Value").unwrap_or("").to_string();
            let eval_val = crate::blocksim::blocks::p1::substitute(&raw_val, &mask_vars);
            let loaded = resolve_enumerated_constant(
                e,
                &d.block_path(b),
                &raw_dt,
                &raw_val,
                &eval_val,
                out,
            )?;
            d.blocks[b].loaded = Some(Arc::new(loaded));
            continue;
        }
        if d.blocks[b].block_type == "FromFile" {
            let raw_name = d.blocks[b]
                .param("FileName")
                .unwrap_or("")
                .trim()
                .to_string();
            let loaded = load_from_file(e, &d.block_path(b), &raw_name)?;
            d.blocks[b].loaded = Some(Arc::new(loaded));
            continue;
        }
        if d.blocks[b].block_type != "FromWorkspace" {
            continue;
        }
        let parent = d.blocks[b].parent.clone();
        let scope = d.workspace_scope_for(&parent).to_string();
        let mask_vars = if parent.is_empty() {
            Vec::new()
        } else {
            let mut eval_scoped = |ws_scope: &str, expr: &str| {
                ensure_scope(e, ws_scope, out)?;
                e.bs_eval_base(expr, out)
            };
            crate::blocksim::blocks::p1::ancestor_mask_vars(d, &parent, &mut eval_scoped)?
        };
        ensure_scope(e, &scope, out)?;
        let text = d.blocks[b].param("VariableName").unwrap_or("").to_string();
        let eval_text = crate::blocksim::blocks::p1::substitute(&text, &mask_vars);
        let fail = |why: String| {
            format!(
                "Error in '{}': parameter 'VariableName' ('{text}') {why}",
                d.block_path(b)
            )
        };
        let value = e
            .bs_eval_value(&eval_text, out)
            .map_err(|err| fail(format!("cannot be evaluated: {err}")))?;
        let loaded =
            match input_data(e, &value).map_err(|err| fail(format!("cannot be loaded: {err}")))? {
                Data::Empty => return Err(fail("is empty".into())),
                Data::Columns(m) => columns_signal(&m, 0, m.cols() - 1, Dims::Vector(m.cols() - 1)),
                Data::Signals(mut list) if list.len() == 1 => list.remove(0),
                Data::Signals(list) => {
                    return Err(fail(format!(
                        "holds {} signals; a From Workspace block loads one",
                        list.len()
                    )));
                }
            };
        d.blocks[b].loaded = Some(Arc::new(loaded));
    }

    let setting = |name: &str| -> String {
        overrides
            .iter()
            .rev()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .or_else(|| d.config.get(name).cloned())
            .unwrap_or_default()
    };
    let load = setting("LoadExternalInput");
    let load = match load.trim().to_ascii_lowercase().as_str() {
        "on" => true,
        "off" | "" => false,
        _ => {
            return Err(format!(
                "Invalid setting '{}' for parameter 'LoadExternalInput' of model '{}': use 'on' or 'off'.",
                load.trim(),
                d.name
            ));
        }
    };
    let inports = d.inports();
    if inports.is_empty() || !(load || external.is_some()) {
        return Ok(());
    }
    ensure_scope(e, "", out)?;
    let n = inports.len();
    let fail = |why: String| {
        format!(
            "The external input of model '{}' cannot be loaded: {why}.",
            d.name
        )
    };
    // One value for all the ports, or one expression per port.
    let text = setting("ExternalInput");
    let mut items = match external {
        Some(_) => Vec::new(),
        None => split_list(&text),
    };
    let whole = match external {
        Some(value) => Some(into_value(value.clone())),
        None if items.len() == 1 => Some(
            e.bs_eval_value(&items.remove(0), out)
                .map_err(|err| fail(format!("'{}' cannot be evaluated: {err}", text.trim())))?,
        ),
        None => None,
    };
    let mut signals: Vec<Option<Loaded>> = Vec::with_capacity(n);
    if let Some(value) = whole {
        match input_data(e, &value).map_err(fail)? {
            Data::Empty => signals.resize(n, None),
            Data::Signals(list) => {
                if list.len() != n {
                    return Err(fail(format!(
                        "the data holds {} signal{}, and the model has {n} root Inport block{}",
                        list.len(),
                        if list.len() == 1 { "" } else { "s" },
                        if n == 1 { "" } else { "s" }
                    )));
                }
                signals.extend(list.into_iter().map(Some));
            }
            Data::Columns(m) => {
                // The columns go to the ports in port order, each port
                // taking as many as its PortDimensions say. Ports that
                // inherit their dimensions share what is left: one column
                // each, or all of it for the only such port.
                let columns = m.cols() - 1;
                let mut declared = Vec::with_capacity(n);
                for &b in &inports {
                    declared.push(declared_dims(e, d, b, out)?);
                }
                let known: usize = declared.iter().flatten().map(|d| d.len()).sum();
                let open = declared.iter().filter(|d| d.is_none()).count();
                let left = columns.checked_sub(known).filter(|left| match open {
                    0 => *left == 0,
                    1 => *left >= 1,
                    _ => *left == open,
                });
                let Some(left) = left else {
                    return Err(fail(format!(
                        "the matrix has {columns} data column{} after the time column, which do not match the {n} root Inport block{} (set PortDimensions on the Inport blocks that are not scalar)",
                        if columns == 1 { "" } else { "s" },
                        if n == 1 { "" } else { "s" }
                    )));
                };
                let mut from = 0;
                for dims in declared {
                    let dims = dims.unwrap_or(Dims::Vector(if open == 1 { left } else { 1 }));
                    signals.push(Some(columns_signal(&m, from, dims.len(), dims)));
                    from += dims.len();
                }
            }
        }
    } else {
        if items.len() != n {
            return Err(fail(format!(
                "'{}' lists {} inputs, and the model has {n} root Inport block{} (use [] for a port without data)",
                text.trim(),
                items.len(),
                if n == 1 { "" } else { "s" }
            )));
        }
        for (item, &b) in items.iter().zip(&inports) {
            let bad = |why: String| fail(format!("'{item}' for '{}': {why}", d.block_path(b)));
            let value = e
                .bs_eval_value(item, out)
                .map_err(|err| bad(format!("cannot be evaluated: {err}")))?;
            signals.push(match input_data(e, &value).map_err(bad)? {
                Data::Empty => None,
                Data::Columns(m) => {
                    let width = m.cols() - 1;
                    let dims = declared_dims(e, d, b, out)?
                        .filter(|d| d.len() == width)
                        .unwrap_or(Dims::Vector(width));
                    Some(columns_signal(&m, 0, width, dims))
                }
                Data::Signals(mut list) if list.len() == 1 => Some(list.remove(0)),
                Data::Signals(list) => {
                    return Err(bad(format!(
                        "the value holds {} signals; give one per port",
                        list.len()
                    )));
                }
            });
        }
    }
    for (b, signal) in inports.into_iter().zip(signals) {
        d.blocks[b].loaded = signal.map(Arc::new);
    }
    Ok(())
}

// ---------------------------------------------- Simulink.SimulationInput

/// External input of one run: an expression for the base workspace, or a
/// value with its display text.
#[derive(Clone, Debug)]
enum External {
    Text(String),
    Value(Array, String),
}

/// Default workspace name for `SimulationInput.setVariable`.
const GLOBAL_WORKSPACE: &str = "global-workspace";

/// One variable entry on a `Simulink.SimulationInput`.
#[derive(Clone, Debug)]
struct SimVariable {
    name: String,
    value: Array,
    shown: String,
    workspace: String,
}

/// A Simulink.SimulationInput: what one run of a model changes.
#[derive(Clone, Debug)]
pub(super) struct SimInput {
    model: String,
    /// (name, value text).
    model_params: Vec<(String, String)>,
    /// (block path, parameter, value text).
    block_params: Vec<(String, String, String)>,
    variables: Vec<SimVariable>,
    external: Option<External>,
    pre_sim_fcn: Option<FunctionHandle>,
    post_sim_fcn: Option<FunctionHandle>,
}

/// Upper bound on the entries of each list of one object.
const MAX_ENTRIES: usize = 10_000;

pub(super) const METHODS: [&str; 13] = [
    "setModelParameter",
    "setBlockParameter",
    "setVariable",
    "setExternalInput",
    "removeVariable",
    "setPreSimFcn",
    "setPostSimFcn",
    "sim",
    "disp",
    "display",
    "properties",
    "fieldnames",
    "isa",
];
const PROPERTIES: [&str; 7] = [
    "ModelName",
    "ExternalInput",
    "ModelParameters",
    "BlockParameters",
    "Variables",
    "PreSimFcn",
    "PostSimFcn",
];

fn struct_rows(names: &[&str], rows: Vec<Vec<Array>>, cancel: &AtomicBool) -> Result<Array> {
    let count = rows.len();
    let slots = rows.into_iter().flatten().map(Arc::new).collect();
    Ok(Array::Struct(StructArray::from_slots(
        1,
        count,
        names.iter().map(|n| (*n).to_string()).collect(),
        slots,
        cancel,
    )?))
}

impl SimInput {
    fn new(model: String) -> Self {
        Self {
            model,
            model_params: Vec::new(),
            block_params: Vec::new(),
            variables: Vec::new(),
            external: None,
            pre_sim_fcn: None,
            post_sim_fcn: None,
        }
    }
    /// Empty placeholder used only to fill preallocated array gaps (e.g.
    /// `in(2) = Simulink.SimulationInput('m')`); the 0-arg constructor stays refused.
    pub(super) fn empty() -> Self {
        Self::new(String::new())
    }
    pub(super) fn bytes(&self) -> usize {
        let text = |s: &String| s.len() + 16;
        64 + self.model.len()
            + self
                .model_params
                .iter()
                .map(|(n, v)| text(n) + text(v))
                .sum::<usize>()
            + self
                .block_params
                .iter()
                .map(|(b, n, v)| text(b) + text(n) + text(v))
                .sum::<usize>()
            + self
                .variables
                .iter()
                .map(|v| text(&v.name) + v.value.bytes() + text(&v.shown) + text(&v.workspace))
                .sum::<usize>()
            + match &self.external {
                Some(External::Text(t)) => text(t),
                Some(External::Value(v, s)) => v.bytes() + text(s),
                None => 0,
            }
            + self.pre_sim_fcn.as_ref().map_or(0, FunctionHandle::bytes)
            + self.post_sim_fcn.as_ref().map_or(0, FunctionHandle::bytes)
    }
    /// The objects this one keeps alive: variable values and external
    /// input that are objects (timeseries, datasets).
    pub(super) fn push_children<'a>(&'a self, pending: &mut Vec<&'a Array>) {
        pending.extend(self.variables.iter().map(|v| &v.value));
        if let Some(External::Value(v, _)) = &self.external {
            pending.push(v);
        }
    }
    pub(super) fn property(&self, name: &str, cancel: &AtomicBool) -> Result<Array> {
        match name {
            "ModelName" => chars(&self.model, cancel),
            "ExternalInput" => match &self.external {
                None => Ok(Array::Numeric(Matrix::filled(0, 0, 0.)?)),
                Some(External::Text(t)) => chars(t, cancel),
                Some(External::Value(v, _)) => Ok(v.clone()),
            },
            "ModelParameters" => {
                let mut rows = Vec::new();
                for (n, v) in &self.model_params {
                    rows.push(vec![chars(n, cancel)?, chars(v, cancel)?]);
                }
                struct_rows(&["Name", "Value"], rows, cancel)
            }
            "BlockParameters" => {
                let mut rows = Vec::new();
                for (b, n, v) in &self.block_params {
                    rows.push(vec![
                        chars(b, cancel)?,
                        chars(n, cancel)?,
                        chars(v, cancel)?,
                    ]);
                }
                struct_rows(&["BlockPath", "Name", "Value"], rows, cancel)
            }
            "Variables" => {
                let mut rows = Vec::new();
                for v in &self.variables {
                    rows.push(vec![
                        chars(&v.name, cancel)?,
                        v.value.clone(),
                        chars(&v.workspace, cancel)?,
                    ]);
                }
                struct_rows(&["Name", "Value", "Workspace"], rows, cancel)
            }
            "PreSimFcn" => match &self.pre_sim_fcn {
                Some(h) => Ok(Array::Handle(h.clone())),
                None => Ok(Array::Numeric(Matrix::filled(0, 0, 0.)?)),
            },
            "PostSimFcn" => match &self.post_sim_fcn {
                Some(h) => Ok(Array::Handle(h.clone())),
                None => Ok(Array::Numeric(Matrix::filled(0, 0, 0.)?)),
            },
            _ => Err(format!(
                "Unrecognized method, property, or field '{name}' for class '{CLASS}'. Its properties are: {}. Change them with setModelParameter, setBlockParameter, setVariable, setExternalInput, setPreSimFcn and setPostSimFcn.",
                PROPERTIES.join(", ")
            )),
        }
    }
    /// The display text: the model name and what was set.
    pub(super) fn body(&self) -> String {
        let mut text = format!("  {CLASS} with properties:\n\n");
        let mut list = |name: &str, lines: Vec<String>| {
            let mut lines = lines.into_iter();
            let first = lines.next().unwrap_or_else(|| "(none)".into());
            text.push_str(&format!("{name:>19}: {first}\n"));
            for line in lines {
                text.push_str(&format!("{:>19}  {line}\n", ""));
            }
        };
        list("ModelName", vec![format!("'{}'", self.model)]);
        list(
            "ExternalInput",
            vec![match &self.external {
                None => "[]".to_string(),
                Some(External::Text(t)) => format!("'{t}'"),
                Some(External::Value(_, shown)) => shown.clone(),
            }],
        );
        list(
            "ModelParameters",
            self.model_params
                .iter()
                .map(|(n, v)| format!("{n} = '{v}'"))
                .collect(),
        );
        list(
            "BlockParameters",
            self.block_params
                .iter()
                .map(|(b, n, v)| format!("{b}: {n} = '{v}'"))
                .collect(),
        );
        list(
            "Variables",
            self.variables
                .iter()
                .map(|v| {
                    if v.workspace == GLOBAL_WORKSPACE {
                        format!("{} = {}", v.name, v.shown)
                    } else {
                        format!("{} = {} (Workspace: '{}')", v.name, v.shown, v.workspace)
                    }
                })
                .collect(),
        );
        list(
            "PreSimFcn",
            vec![match &self.pre_sim_fcn {
                None => "[]".to_string(),
                Some(h) => h.display(),
            }],
        );
        list(
            "PostSimFcn",
            vec![match &self.post_sim_fcn {
                None => "[]".to_string(),
                Some(h) => h.display(),
            }],
        );
        text
    }
}

/// How a value is shown in the display of a simulation input: a real
/// scalar and short text as written, everything else as [size class].
fn shown(e: &mut Engine, v: &Value, out: &mut Execution) -> Result<String> {
    if let Value::Matrix(m) = v
        && let [x] = m.data()
    {
        return Ok(x.to_string());
    }
    if let Some(text) = e.bs_text(v)
        && text.chars().count() <= 60
    {
        return Ok(format!("'{text}'"));
    }
    let class = match e.call("class", vec![v.clone()], out)? {
        Value::Text(t) | Value::QuotedString(t) => t,
        _ => "value".to_string(),
    };
    let array = v.clone().array(&e.cancel)?;
    let size = if class == "struct" || !matches!(array, Array::Struct(_)) {
        array
            .dims()
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join("x")
    } else {
        // An object.
        "1x1".to_string()
    };
    Ok(format!("[{size} {class}]"))
}

/// `Simulink.SimulationInput(model)`; None for any other expression.
pub fn constructor(e: &mut Engine, expr: &Expr, out: &mut Execution) -> Result<Option<Value>> {
    let (base, args) = match expr {
        Expr::Index(base, args) => (base.as_ref(), Some(args)),
        other => (other, None),
    };
    let Expr::Field(root, member) = base else {
        return Ok(None);
    };
    if member != "SimulationInput"
        || !matches!(root.as_ref(), Expr::Name(n) if n == "Simulink")
        || e.contains_array("Simulink")
    {
        return Ok(None);
    }
    let values = match args {
        Some(args) => e.function_arguments(args, None, out)?,
        None => Vec::new(),
    };
    let usage =
        "Simulink.SimulationInput: use Simulink.SimulationInput(model) with the name of a model.";
    let [model] = values.as_slice() else {
        return Err(usage.into());
    };
    let model = e.bs_text(model).ok_or(usage)?;
    if !valid_model_name(&model) {
        return Err(format!(
            "Simulink.SimulationInput: '{model}' is not a valid model name (give the name without a folder or an extension)."
        ));
    }
    sim_input_new(e, SimInput::new(model)).map(Some)
}

/// `name(simIn, rest...)` and `simIn.name(rest...)`; None for the queries
/// every object answers (class, disp, isobject, ...).
pub(super) fn method(
    e: &mut Engine,
    s: &Arc<SimInput>,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    let full = |list_len: usize| -> Result<()> {
        if list_len >= MAX_ENTRIES {
            Err(format!(
                "{name}: a {CLASS} holds at most {MAX_ENTRIES} entries of one kind."
            ))
        } else {
            Ok(())
        }
    };
    let changed = match name {
        "sim" => {
            let result = sim(e, std::slice::from_ref(s), 1, 1, rest, out);
            if result.is_err() {
                // The message of this error, not of an inner one it quotes.
                e.raised = None;
            }
            return result.map(Some);
        }
        "isa" => {
            let [kind] = rest else {
                return Err("isa: use isa(object, classname).".into());
            };
            let kind = e.bs_text_arg("isa", "the class name", kind)?;
            return Ok(Some(Value::Logical(crate::LogicalMatrix::scalar(
                kind == CLASS,
            ))));
        }
        "properties" | "fieldnames" => {
            if !rest.is_empty() {
                return Err(format!("{name}: too many input arguments."));
            }
            let items = PROPERTIES
                .iter()
                .map(|n| chars(n, &e.cancel))
                .collect::<Result<Vec<_>>>()?;
            let names = super::blocksim::cell(items.len(), 1, items, &e.cancel)?;
            return Ok(Some(into_value(names)));
        }
        "delete" | "isvalid" => {
            return Err(format!("{name}: a {CLASS} is a value object."));
        }
        "setModelParameter" => {
            if rest.is_empty() || !rest.len().is_multiple_of(2) {
                return Err(
                    "setModelParameter: use setModelParameter(simIn, name, value, ...).".into(),
                );
            }
            let mut next = s.as_ref().clone();
            for pair in rest.chunks(2) {
                let key = e.bs_text_arg(name, "a parameter name", &pair[0])?;
                let value = parameter_text(e, name, &key, &pair[1])?;
                next.model_params
                    .retain(|(n, _)| !n.eq_ignore_ascii_case(&key));
                full(next.model_params.len())?;
                next.model_params.push((key, value));
            }
            next
        }
        "setBlockParameter" => {
            if rest.is_empty() || !rest.len().is_multiple_of(3) {
                return Err(
                    "setBlockParameter: use setBlockParameter(simIn, blockPath, name, value, ...)."
                        .into(),
                );
            }
            let mut next = s.as_ref().clone();
            for triple in rest.chunks(3) {
                let block = e.bs_text_arg(name, "the block path", &triple[0])?;
                let key = e.bs_text_arg(name, "a parameter name", &triple[1])?;
                let value = if key.eq_ignore_ascii_case("ParameterArgumentValues")
                    && let Value::Container(Array::Struct(st)) = &triple[2]
                {
                    format_param_arg_struct(e, &block, st)?
                } else {
                    parameter_text(e, name, &key, &triple[2])?
                };
                next.block_params
                    .retain(|(b, n, _)| !(*b == block && n.eq_ignore_ascii_case(&key)));
                full(next.block_params.len())?;
                next.block_params.push((block, key, value));
            }
            next
        }
        "setVariable" => {
            let (variable, value, workspace) = match rest {
                [variable, value] => (variable, value, GLOBAL_WORKSPACE.to_string()),
                [variable, value, key, ws] => {
                    let key = e.bs_text_arg(name, "an option name", key)?;
                    if !key.eq_ignore_ascii_case("Workspace") {
                        return Err(format!(
                            "setVariable: unknown option '{key}'; use 'Workspace'."
                        ));
                    }
                    let ws = parse_workspace(name, e, ws)?;
                    (variable, value, ws)
                }
                _ => {
                    return Err(
                        "setVariable: use setVariable(simIn, name, value) or setVariable(simIn, name, value, 'Workspace', workspace)."
                            .into(),
                    );
                }
            };
            let variable = e.bs_text_arg(name, "the variable name", variable)?;
            if !crate::files::valid_name(&variable) || crate::syntax::keyword(&variable) {
                return Err(format!(
                    "setVariable: '{variable}' is not a valid variable name."
                ));
            }
            if matches!(value, Value::Void) {
                return Err("setVariable: the value is missing.".into());
            }
            let text = shown(e, value, out)?;
            let mut next = s.as_ref().clone();
            next.variables
                .retain(|v| !(v.name == variable && v.workspace == workspace));
            full(next.variables.len())?;
            next.variables.push(SimVariable {
                name: variable,
                value: value.clone().array(&e.cancel)?,
                shown: text,
                workspace,
            });
            next
        }
        "removeVariable" => {
            let (variable, workspace) = match rest {
                [variable] => (variable, GLOBAL_WORKSPACE.to_string()),
                [variable, key, ws] => {
                    let key = e.bs_text_arg(name, "an option name", key)?;
                    if !key.eq_ignore_ascii_case("Workspace") {
                        return Err(format!(
                            "removeVariable: unknown option '{key}'; use 'Workspace'."
                        ));
                    }
                    (variable, parse_workspace(name, e, ws)?)
                }
                _ => {
                    return Err(
                        "removeVariable: use removeVariable(simIn, name) or removeVariable(simIn, name, 'Workspace', workspace)."
                            .into(),
                    );
                }
            };
            let variable = e.bs_text_arg(name, "the variable name", variable)?;
            let mut next = s.as_ref().clone();
            next.variables
                .retain(|v| !(v.name == variable && v.workspace == workspace));
            next
        }
        "setPreSimFcn" => {
            let [fcn] = rest else {
                return Err(
                    "setPreSimFcn: use setPreSimFcn(simIn, fcn) with a function handle or []."
                        .into(),
                );
            };
            let mut next = s.as_ref().clone();
            next.pre_sim_fcn = parse_sim_fcn("setPreSimFcn", fcn)?;
            next
        }
        "setPostSimFcn" => {
            let [fcn] = rest else {
                return Err(
                    "setPostSimFcn: use setPostSimFcn(simIn, fcn) with a function handle or []."
                        .into(),
                );
            };
            let mut next = s.as_ref().clone();
            next.post_sim_fcn = parse_sim_fcn("setPostSimFcn", fcn)?;
            next
        }
        "setExternalInput" => {
            let [input] = rest else {
                return Err(
                    "setExternalInput: use setExternalInput(simIn, input) with a matrix [t, u], a timeseries, a structure, a Simulink.SimulationData.Dataset or an expression as text."
                        .into(),
                );
            };
            let mut next = s.as_ref().clone();
            next.external = Some(match e.bs_text(input) {
                Some(text) => External::Text(text),
                None => {
                    // Refused here, not when the run starts.
                    input_data(e, input).map_err(|err| format!("setExternalInput: {err}."))?;
                    let text = shown(e, input, out)?;
                    External::Value(input.clone().array(&e.cancel)?, text)
                }
            });
            next
        }
        _ => return Ok(None),
    };
    sim_input_new(e, changed).map(Some)
}

/// `sim(simIn)` for one simulation input or an array of them, run one
/// after the other: a Simulink.SimulationOutput for each, in the shape of
/// the array.
pub(super) fn sim(
    e: &mut Engine,
    inputs: &[Arc<SimInput>],
    rows: usize,
    cols: usize,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    if !rest.is_empty() {
        return Err(
            "sim: use sim(simIn) with a Simulink.SimulationInput or an array of them; set model parameters with setModelParameter (name-value options of sim(simIn, ...) are not supported yet)."
                .into(),
        );
    }
    let mut outputs = Vec::with_capacity(inputs.len());
    for input in inputs {
        e.check_cancel()?;
        let effective = if let Some(pre) = &input.pre_sim_fcn {
            let arg = sim_input_new(e, input.as_ref().clone())?;
            let mut returned = e.call_handle(pre, vec![arg], 1, None, out)?;
            let ret = returned.pop().unwrap_or(Value::Void);
            match sim_input_values(e, &ret) {
                Some((mut list, 1, 1)) if list.len() == 1 => list.remove(0),
                _ => {
                    return Err(format!(
                        "sim: PreSimFcn must return a scalar {CLASS} object."
                    ));
                }
            }
        } else {
            input.clone()
        };
        let m = model_for_sim(e, &effective.model, out)?;
        let mut overrides = effective.model_params.clone();
        let external = match &effective.external {
            Some(External::Text(text)) => {
                overrides.push(("LoadExternalInput".into(), "on".into()));
                overrides.push(("ExternalInput".into(), text.clone()));
                None
            }
            Some(External::Value(value, _)) => Some(value),
            None => None,
        };
        // A simulation input always gives a simulation output.
        overrides.push(("ReturnWorkspaceOutputs".into(), "on".into()));
        let mut global_vars = Vec::new();
        let mut model_vars = Vec::new();
        let mut ref_model_vars: std::collections::BTreeMap<String, Vec<(String, Array)>> =
            std::collections::BTreeMap::new();
        for v in &effective.variables {
            if v.workspace == GLOBAL_WORKSPACE {
                global_vars.push((v.name.clone(), v.value.clone()));
            } else if v.workspace == effective.model {
                model_vars.push((v.name.clone(), v.value.clone()));
            } else {
                ref_model_vars
                    .entry(v.workspace.clone())
                    .or_default()
                    .push((v.name.clone(), v.value.clone()));
            }
        }
        let changes = RunChanges {
            overrides,
            block_params: &effective.block_params,
            variables: &global_vars,
            model_variables: &model_vars,
            ref_model_variables: (!ref_model_vars.is_empty()).then_some(&ref_model_vars),
            external,
        };
        let mut sim_out = e.bs_run(m, changes, out)?;
        if let Some(post) = &effective.post_sim_fcn {
            let mut returned = e.call_handle(post, vec![sim_out], 1, None, out)?;
            let ret = returned.pop().unwrap_or(Value::Void);
            sim_out = post_sim_output(e, ret)?;
        }
        outputs.push(sim_out);
    }
    super::objects::object_array(e, outputs, rows, cols)
}

// ------------------------------------------------------------ model files

/// The file `file_name` in the current folder or on the search path.
fn find_on_path(e: &Engine, file_name: &Path) -> Option<PathBuf> {
    e.file_directory
        .iter()
        .cloned()
        .chain(e.spath_folders())
        .map(|folder| folder.join(file_name))
        .find(|p| p.is_file())
}

/// Searches [`file::LOAD_EXTENSIONS`] in order for `<name>.<ext>` on the path.
fn find_model_on_path(e: &Engine, name: &str) -> Option<PathBuf> {
    for ext in file::LOAD_EXTENSIONS {
        let candidate = PathBuf::from(format!("{name}.{ext}"));
        if let Some(found) = find_on_path(e, &candidate) {
            return Some(found);
        }
    }
    None
}

/// Single target resolved for a `ModelReference` block, shared by port
/// discovery and runtime expansion.
pub(super) enum ResolvedModelRef {
    Loaded(usize),
    File(PathBuf),
}

fn modelref_has_file_selector(raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    if raw.contains('/') || raw.contains('\\') {
        return true;
    }
    Path::new(raw)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            file::LOAD_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

fn same_file_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// Resolves a referenced model using a single rule for both port discovery and
/// runtime expansion. When `raw_name` carries an explicit model extension or
/// path qualifier, that exact file is resolved first (reusing a loaded diagram
/// only if it backs the same file). Otherwise, a loaded model named `canonical`
/// takes precedence over path lookup.
pub(super) fn resolve_modelref(
    e: &Engine,
    raw_name: &str,
    canonical: &str,
) -> Option<ResolvedModelRef> {
    let raw = raw_name.trim();
    if modelref_has_file_selector(raw) {
        let path = find_modelref_file(e, raw, canonical)?;
        if let Some(idx) = e.blocksim_reg().model_index(canonical)
            && e.blocksim_reg().diagrams[idx]
                .file
                .as_deref()
                .is_some_and(|loaded| same_file_path(loaded, &path))
        {
            return Some(ResolvedModelRef::Loaded(idx));
        }
        return Some(ResolvedModelRef::File(path));
    }
    if !canonical.is_empty()
        && let Some(idx) = e.blocksim_reg().model_index(canonical)
    {
        return Some(ResolvedModelRef::Loaded(idx));
    }
    find_modelref_file(e, raw, canonical).map(ResolvedModelRef::File)
}

/// Locates a referenced model file on `e.file_directory` or the search path.
/// If `raw_name` carries a supported model extension (`.mrsim`, `.slx`, `.mdl`)
/// or a path separator, only that selector is resolved (never falling back to
/// an unrelated extension or directory).
pub(super) fn find_modelref_file(e: &Engine, raw_name: &str, canonical: &str) -> Option<PathBuf> {
    let raw = raw_name.trim();
    if !raw.is_empty() {
        let p = Path::new(raw);
        let has_known_ext = p.extension().and_then(|s| s.to_str()).is_some_and(|ext| {
            file::LOAD_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        });
        let has_path_sep = raw.contains('/') || raw.contains('\\');
        if has_known_ext {
            if p.is_absolute() {
                return p.is_file().then(|| p.to_path_buf());
            }
            return find_on_path(e, p);
        }
        if has_path_sep {
            for ext in file::LOAD_EXTENSIONS {
                let candidate = PathBuf::from(format!("{raw}.{ext}"));
                if candidate.is_absolute() {
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                } else if let Some(found) = find_on_path(e, &candidate) {
                    return Some(found);
                }
            }
            return None;
        }
    }
    if valid_model_name(canonical) {
        find_model_on_path(e, canonical)
    } else {
        None
    }
}

/// Resolves a referenced model's `(inputs, outputs)` interface if the model is
/// loaded in memory or found on disk, distinguishing a resolved zero-port model
/// (`Some(PortCounts::default())`) from an unresolved reference (`None`).
fn resolve_modelref_ports_if_found(
    e: &Engine,
    raw_name: &str,
    canonical: &str,
) -> Option<crate::blocksim::library::PortCounts> {
    if canonical.is_empty() {
        return None;
    }
    if let Some(idx) = e.blocksim_reg().model_index(canonical) {
        let child = &e.blocksim_reg().diagrams[idx];
        return Some(crate::blocksim::library::PortCounts {
            inputs: child.inports().len(),
            outputs: child.outports().len(),
            state: 0,
        });
    }
    if let Some(path) = find_modelref_file(e, raw_name, canonical) {
        let mut temp_handles = crate::blocksim::diagram::Handles::default();
        if let Ok(child) = file::load_with_cancel(&path, &mut temp_handles, &e.cancel) {
            return Some(crate::blocksim::library::PortCounts {
                inputs: child.inports().len(),
                outputs: child.outports().len(),
                state: 0,
            });
        }
    }
    None
}

/// Reads a model file and adds the model, named after the file.
fn load_file(e: &mut Engine, path: &Path, out: &mut Execution) -> Result<usize> {
    let cancel = e.cancellation();
    let mut d = file::load_with_cancel(path, &mut e.blocksim_reg_mut().handles, &cancel)?;
    // The file name is the model name (a copied or renamed file loads as
    // a model of the new name).
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        && stem != d.name
    {
        if !valid_model_name(stem) {
            return Err(format!(
                "Cannot load the model file {}: its name is not a valid model name (a letter followed by letters, digits or underscores).",
                path.display()
            ));
        }
        d.name = stem.to_string();
    }
    // Refresh ModelReference port counts if a loaded file omitted explicit
    // Ports metadata while the referenced model is available, verifying any
    // endpoints temporarily inferred during import against the child interface.
    let inferred: std::collections::BTreeSet<usize> =
        std::mem::take(&mut d.inferred_modelref_ports)
            .into_iter()
            .collect();
    for b in 0..d.blocks.len() {
        if d.blocks[b].block_type != "ModelReference" {
            continue;
        }
        let was_inferred = inferred.contains(&b);
        let zero_ports =
            d.blocks[b].ports.inport.is_empty() && d.blocks[b].ports.outport.is_empty();
        if !was_inferred && !zero_ports {
            continue;
        }
        let (raw, canonical) = crate::blocksim::blocks::s4_modelref::model_name_of(&d.blocks[b]);
        let Some(actual) = resolve_modelref_ports_if_found(e, &raw, &canonical) else {
            continue;
        };
        if was_inferred {
            let max_in = d
                .lines
                .iter()
                .flat_map(|l| l.dsts.iter())
                .filter(|p| p.block == b && p.kind == crate::blocksim::PortKind::Inport)
                .map(|p| p.port)
                .max()
                .unwrap_or(0);
            let max_out_line = d
                .lines
                .iter()
                .filter(|l| l.src.block == b && l.src.kind == crate::blocksim::PortKind::Outport)
                .map(|l| l.src.port)
                .max()
                .unwrap_or(0);
            let max_out_sig = d.blocks[b]
                .ports
                .outport
                .iter()
                .enumerate()
                .filter(|(_, h)| d.blocks[b].ports.signals.iter().any(|(sh, _)| sh == *h))
                .map(|(i, _)| i + 1)
                .max()
                .unwrap_or(0);
            let max_out = max_out_line.max(max_out_sig);
            if max_in > actual.inputs {
                return Err(format!(
                    "Cannot load the model file {}: '{}' has no input port {} (referenced model '{}' has {} input port(s)).",
                    path.display(),
                    d.block_path(b),
                    max_in,
                    canonical,
                    actual.inputs
                ));
            }
            if max_out > actual.outputs {
                return Err(format!(
                    "Cannot load the model file {}: '{}' has no output port {} (referenced model '{}' has {} output port(s)).",
                    path.display(),
                    d.block_path(b),
                    max_out,
                    canonical,
                    actual.outputs
                ));
            }
        }
        if d.blocks[b].ports.inport.len() != actual.inputs
            || d.blocks[b].ports.outport.len() != actual.outputs
        {
            d.set_block_port_counts(b, actual, &mut e.blocksim_reg_mut().handles);
            d.dirty = false;
        }
    }
    let name = d.name.clone();
    let preload = d.config.get("PreLoadFcn").cloned().unwrap_or_default();
    let postload = d.config.get("PostLoadFcn").cloned().unwrap_or_default();
    e.bs_run_callback(&name, "PreLoadFcn", &preload, out)?;
    let m = e.blocksim_reg_mut().adopt(d)?;
    let handle = e.blocksim_reg().diagrams[m].handle;
    e.bs_run_callback(&name, "PostLoadFcn", &postload, out)?;
    e.blocksim_reg()
        .diagrams
        .iter()
        .position(|d| d.handle == handle)
        .ok_or_else(|| {
            format!("load_system: the block diagram '{name}' was closed while 'PostLoadFcn' ran.")
        })
}

/// The loaded model named `name` for `sim`; a model that is not loaded is
/// read from `<name>.<ext>` (`file::LOAD_EXTENSIONS`) in the current folder
/// or on the path.
pub(super) fn model_for_sim(e: &mut Engine, name: &str, out: &mut Execution) -> Result<usize> {
    match e.blocksim_reg().resolve_path(name) {
        Ok(Obj::Model(m)) => Ok(m),
        Ok(_) => Err(format!(
            "sim: '{name}' is a block; give the name of a model."
        )),
        Err(_) => match valid_model_name(name)
            .then(|| find_model_on_path(e, name))
            .flatten()
        {
            Some(path) => load_file(e, &path, out),
            None => {
                let candidates = file::LOAD_EXTENSIONS
                    .iter()
                    .map(|ext| format!("{name}.{ext}"))
                    .collect::<Vec<_>>()
                    .join(" or ");
                Err(format!(
                    "sim: the model '{name}' is not loaded, and there is no file {candidates} in the current folder or on the path. Build the model with new_system and add_block, or load it with load_system."
                ))
            }
        },
    }
}

/// Saves the model with handle `handle` to its file, or as `target`: a new
/// model name, a file path (with or without .mrsim) or an existing folder.
/// Returns the file path.
pub(super) fn save_model(
    e: &mut Engine,
    handle: f64,
    target: Option<&str>,
    out: &mut Execution,
) -> Result<PathBuf> {
    let m = e
        .blocksim_reg()
        .diagrams
        .iter()
        .position(|d| d.handle == handle)
        .ok_or("save_system: the model is not loaded.")?;
    let model_name = e.blocksim_reg().diagrams[m].name.clone();
    let pre_save = e.blocksim_reg().diagrams[m]
        .config
        .get("PreSaveFcn")
        .cloned()
        .unwrap_or_default();
    e.bs_run_callback(&model_name, "PreSaveFcn", &pre_save, out)?;
    let reg = e.blocksim_reg();
    let m = reg
        .diagrams
        .iter()
        .position(|d| d.handle == handle)
        .ok_or_else(|| {
            format!(
                "save_system: the block diagram '{model_name}' was closed while 'PreSaveFcn' ran."
            )
        })?;
    let d = &reg.diagrams[m];
    let default_name = format!("{}.{}", d.name, file::EXTENSION);
    let path = match target {
        None => match &d.file {
            Some(path) => path.clone(),
            None => e.file_path(&default_name, "")?,
        },
        Some(target) => {
            let path = e.file_path(target, "")?;
            if path.is_dir() {
                path.join(&default_name)
            } else {
                file::with_extension(&path)?
            }
        }
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    if !valid_model_name(&stem) {
        return Err(format!(
            "save_system: '{stem}' is not a valid model name; the file name must be a letter followed by letters, digits or underscores (at most 63 characters)."
        ));
    }
    let renaming = d.name != stem;
    if renaming && reg.model_index(&stem).is_some() {
        return Err(format!("A model named '{stem}' is already loaded."));
    }
    if renaming {
        let mut prospective = d.clone();
        prospective.name = stem.clone();
        file::save(&prospective, &path)?;
    } else {
        file::save(d, &path)?;
    }
    // Publish the rename, path, and clean state only after the file commit succeeds.
    if renaming {
        e.blocksim_reg_mut().rename(m, &stem)?;
    }
    let d = &mut e.blocksim_reg_mut().diagrams[m];
    d.file = Some(path.clone());
    d.dirty = false;
    let final_name = d.name.clone();
    let post_save = d.config.get("PostSaveFcn").cloned().unwrap_or_default();
    e.bs_run_callback(&final_name, "PostSaveFcn", &post_save, out)?;
    Ok(path)
}

/// `save_system`, `save_system(sys)` and `save_system(sys, newName)`.
pub(super) fn save_system(
    e: &mut Engine,
    args: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Value> {
    if args.len() > 2 {
        return Err(
            "save_system: use save_system, save_system(sys) or save_system(sys, newName); options are not supported yet."
                .into(),
        );
    }
    let m = match args.first() {
        Some(v) => e.bs_model_arg("save_system", v)?,
        None => e
            .blocksim_reg()
            .current_system()
            .ok_or("save_system: no model is loaded.")?,
    };
    let target = match args.get(1) {
        Some(v) => Some(e.bs_text_arg("save_system", "the new name", v)?),
        None => None,
    };
    let handle = e.blocksim_reg().diagrams[m].handle;
    let path = save_model(e, handle, target.as_deref(), out)?;
    Ok(if nargout > 0 {
        Value::Text(path.to_string_lossy().into_owned())
    } else {
        Value::Void
    })
}

/// `load_system(sys)` and `open_system(sys)` (the same without a window):
/// loads the model named by a model name or a file path unless it is
/// loaded already. Returns its handle.
pub(super) fn load_system(
    e: &mut Engine,
    who: &str,
    args: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Value> {
    let [sys] = args else {
        return Err(format!(
            "{who}: use {who}(sys) with a model name or a model file; options are not supported yet."
        ));
    };
    let handle = |e: &Engine, m: usize| {
        Ok(if nargout > 0 {
            Value::Matrix(Matrix::scalar(e.blocksim_reg().diagrams[m].handle))
        } else {
            Value::Void
        })
    };
    let Some(text) = e.bs_text(sys) else {
        // A handle names something that is loaded.
        let obj = e.bs_object(who, sys)?;
        if matches!(obj, Obj::Model(_)) {
            let m = obj.model();
            e.blocksim_reg_mut().set_current_system(m);
            if who == "open_system" {
                e.blocksim_reg_mut().note_open(m);
            }
        }
        return handle(e, obj.model());
    };
    if let Ok(obj) = e.blocksim_reg().resolve_path(&text) {
        // Loaded already; opening a block opens its dialog: nothing here.
        if matches!(obj, Obj::Model(_)) {
            let m = obj.model();
            e.blocksim_reg_mut().set_current_system(m);
            // Only an explicit open_system changes the model the Block
            // Diagram shows. load_system leaves that choice alone.
            if who == "open_system" {
                e.blocksim_reg_mut().note_open(m);
            }
        }
        return handle(e, obj.model());
    }
    let raw_path = Path::new(&text);
    let plain = raw_path.components().count() == 1;
    let path = if raw_path.extension().is_some() {
        let named = file::with_load_extension(raw_path)?;
        if plain {
            find_on_path(e, &named).ok_or_else(|| {
                format!(
                    "{who}: there is no model '{text}': no model of this name is loaded and no file {} is in the current folder or on the path.",
                    named.display()
                )
            })?
        } else {
            e.file_path(&named.to_string_lossy(), "")?
        }
    } else if plain {
        find_model_on_path(e, &text).ok_or_else(|| {
            let candidates = file::LOAD_EXTENSIONS
                .iter()
                .map(|ext| format!("{text}.{ext}"))
                .collect::<Vec<_>>()
                .join(" or ");
            format!(
                "{who}: there is no model '{text}': no model of this name is loaded and no file {candidates} is in the current folder or on the path."
            )
        })?
    } else {
        let mut found = None;
        for ext in file::LOAD_EXTENSIONS {
            let candidate = raw_path.with_extension(ext);
            let resolved = e.file_path(&candidate.to_string_lossy(), "")?;
            if resolved.is_file() {
                found = Some(resolved);
                break;
            }
        }
        match found {
            Some(p) => p,
            None => {
                let named = file::with_load_extension(raw_path)?;
                e.file_path(&named.to_string_lossy(), "")?
            }
        }
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if let Some(m) = e.blocksim_reg().model_index(stem) {
        // The file of a model that is loaded: the loaded one stays.
        e.blocksim_reg_mut().set_current_system(m);
        if who == "open_system" {
            e.blocksim_reg_mut().note_open(m);
        }
        return handle(e, m);
    }
    let m = load_file(e, &path, out)?;
    if who == "open_system" {
        e.blocksim_reg_mut().note_open(m);
    }
    handle(e, m)
}

/// A new Simulink.SimulationInput.
pub(super) fn sim_input_new(e: &mut Engine, s: SimInput) -> Result<Value> {
    super::objects::obj_new_ext(e, Box::new(Arc::new(s)))
}

/// The Simulink.SimulationInput objects of one object or of an array of
/// them, with the array's rows and columns.
pub(super) fn sim_input_values(
    e: &Engine,
    v: &Value,
) -> Option<(Vec<Arc<SimInput>>, usize, usize)> {
    super::objects::obj_ext_array::<Arc<SimInput>>(e, v)
}

pub fn is_sim_input_var(e: &Engine, name: &str) -> bool {
    let Some(a) = e.container_variables.get(name) else {
        return false;
    };
    sim_input_values(e, &Value::Container(a.clone())).is_some()
}

/// Indexed assignment `in(k) = rhs` for `Simulink.SimulationInput` scalars
/// and arrays (including creating a new array on an undefined variable and
/// filling reverse-preallocated gaps with placeholder `SimInput` handles).
pub fn assign_sim_indexed(
    e: &mut Engine,
    name: &str,
    args: &[Expr],
    rhs: Value,
    deletion: bool,
    quiet: bool,
    out: &mut Execution,
) -> Result<bool> {
    let existing = e.array(name);
    let target_is_sim = existing
        .as_ref()
        .is_some_and(|a| sim_input_values(e, &Value::Container(a.clone())).is_some());
    let rhs_is_sim = !deletion && sim_input_values(e, &rhs).is_some();
    if !target_is_sim && !(existing.is_none() && rhs_is_sim) {
        return Ok(false);
    }
    if !deletion && !rhs_is_sim {
        return Err(format!(
            "Cannot assign a value of type '{}' into a {} array.",
            e.obj_class(&rhs),
            CLASS
        ));
    }
    let rhs_array = rhs.array(&e.cancel)?;
    let updated = e.cel_assign(existing, args, false, rhs_array, deletion, out)?;
    let updated =
        super::objects::obj_fill_handle_gaps(e, updated, |e| sim_input_new(e, SimInput::empty()))?;
    e.assign_workspace_array(name, updated, true, out)?;
    e.obj_echo(name, quiet, out)?;
    Ok(true)
}

fn sim_input_obj_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    let Some(s) = super::objects::obj_ext_any::<Arc<SimInput>>(e, id).cloned() else {
        return Ok(None);
    };
    Ok(method(e, &s, name, rest, out)?.map(Some))
}

/// Object state (`ObjState::Ext`): Simulink.SimulationInput, a value object.
impl crate::engine::objects::SharedObjectState for SimInput {
    fn class_name(&self) -> &'static str {
        CLASS
    }
    fn bytes(&self) -> usize {
        SimInput::bytes(self)
    }
    fn push_children<'a>(&'a self, pending: &mut Vec<&'a crate::Array>) {
        SimInput::push_children(self, pending)
    }
    fn property(
        &self,
        e: &crate::engine::Engine,
        name: &str,
    ) -> crate::Result<crate::engine::Value> {
        SimInput::property(self, name, &e.cancel).map(crate::engine::Value::from)
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(&METHODS)
    }
    fn method(&self) -> Option<crate::engine::objects::ObjExtMethod> {
        Some(sim_input_obj_method)
    }
    fn assign(&self) -> Option<crate::engine::objects::ObjExtAssign> {
        Some(super::blocksim::readonly_sim_assign)
    }
    fn body(&self, _e: &crate::engine::Engine) -> String {
        SimInput::body(self)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(CLASS)
    }
    fn value_class(&self) -> Option<&'static str> {
        Some(CLASS)
    }
    fn allows_concat(&self) -> bool {
        true
    }
    fn value_assign(&self) -> Option<crate::engine::objects::ObjExtValueAssign> {
        Some(sim_input_value_assign)
    }
    fn is_sim_array_element(&self) -> bool {
        true
    }
    fn rejects_parser_methods(&self) -> bool {
        true
    }
}

fn parse_workspace(who: &str, e: &Engine, v: &Value) -> Result<String> {
    let ws = e.bs_text_arg(who, "the Workspace option", v)?;
    let ws = ws.trim();
    if ws.to_ascii_lowercase().ends_with(".sldd") {
        return Err(format!(
            "{who}: data dictionary workspaces ('{ws}', .sldd) are not supported yet; use '{GLOBAL_WORKSPACE}' or a model name."
        ));
    }
    if ws.eq_ignore_ascii_case(GLOBAL_WORKSPACE) {
        return Ok(GLOBAL_WORKSPACE.to_string());
    }
    if !valid_model_name(ws) {
        return Err(format!(
            "{who}: invalid Workspace '{ws}'; use '{GLOBAL_WORKSPACE}' or a model name."
        ));
    }
    Ok(ws.to_string())
}

fn parse_sim_fcn(who: &str, v: &Value) -> Result<Option<FunctionHandle>> {
    match v {
        Value::Container(Array::Handle(h)) => Ok(Some(h.clone())),
        Value::Matrix(m) if m.is_empty() => Ok(None),
        _ => Err(format!("{who}: expected a function handle or [] to clear.")),
    }
}

/// Converts the return value of `PostSimFcn` into a `Simulink.SimulationOutput`:
/// accepts either a `Simulink.SimulationOutput` or a 1x1 plain `struct` whose
/// fields become the output's logged variables.
fn post_sim_output(e: &mut Engine, ret: Value) -> Result<Value> {
    if super::blocksim::is_sim_output(e, &ret) {
        return Ok(ret);
    }
    if let Value::Container(Array::Struct(s)) = &ret
        && s.len() == 1
        && !super::objects::is_handle_struct(s)
    {
        let mut vars = Vec::with_capacity(s.field_count());
        for (f, name) in s.field_names().iter().enumerate() {
            let val = s.get(f, 0)?.as_ref().clone();
            let class = super::objects::obj_static_class(e, &val);
            vars.push((name.clone(), val, class));
        }
        return super::blocksim::sim_output_new(e, SimulationOutput::new(vars));
    }
    Err(format!(
        "sim: PostSimFcn must return a {} object or a scalar struct.",
        crate::blocksim::output::CLASS
    ))
}

fn sim_input_value_assign(
    e: &mut Engine,
    id: u64,
    steps: &[PathStep],
    rhs: super::objects::ObjRhs<'_>,
    out: &mut Execution,
) -> Result<Option<Value>> {
    let Some(s) = super::objects::obj_ext_any::<Arc<SimInput>>(e, id).cloned() else {
        return Ok(None);
    };
    let [PathStep::Field(field)] = steps else {
        return Err(format!(
            "Nested property assignment is not supported for class '{CLASS}'."
        ));
    };
    let value = match rhs {
        super::objects::ObjRhs::Expr(expr) => e.eval(expr, None, out)?,
        super::objects::ObjRhs::Array(a) => Value::from(a.clone()),
    };
    let mut next = s.as_ref().clone();
    match field.as_str() {
        "PreSimFcn" => next.pre_sim_fcn = parse_sim_fcn("PreSimFcn", &value)?,
        "PostSimFcn" => next.post_sim_fcn = parse_sim_fcn("PostSimFcn", &value)?,
        name if PROPERTIES.contains(&name) => {
            return Err(format!(
                "Property '{name}' of class '{CLASS}' is read-only."
            ));
        }
        name => {
            return Err(format!(
                "Unrecognized property '{name}' for class '{CLASS}'."
            ));
        }
    }
    sim_input_new(e, next).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_split_at_top_level_commas() {
        assert_eq!(split_list("[t, u]"), ["[t, u]"]);
        assert_eq!(split_list("a, [], c"), ["a", "[]", "c"]);
        assert_eq!(split_list("f(1, 2), g{3, 4}"), ["f(1, 2)", "g{3, 4}"]);
        // A quote after a value is a transpose; elsewhere it starts text.
        assert_eq!(split_list("t', u'"), ["t'", "u'"]);
        assert_eq!(split_list("f('a,b'), \"c,d\""), ["f('a,b')", "\"c,d\""]);
        assert_eq!(split_list("ts"), ["ts"]);
    }

    #[test]
    fn samples_are_stored_one_after_the_other() {
        // 3 time values, 2 columns: rows are samples.
        let values = Matrix::from_column_vec(3, 2, vec![1., 2., 3., 10., 20., 30.]).unwrap();
        let loaded = samples(&[0., 1., 2.], &values, true).unwrap();
        assert_eq!(loaded.dims, Dims::Vector(2));
        assert_eq!(loaded.data, [1., 10., 2., 20., 3., 30.]);
        assert_eq!(loaded.len(), 3);
        let m = Matrix::from_column_vec(2, 3, vec![0., 1., 5., 6., 7., 8.]).unwrap();
        let second = columns_signal(&m, 1, 1, Dims::Vector(1));
        assert_eq!((second.time, second.data), (vec![0., 1.], vec![7., 8.]));
    }
}
