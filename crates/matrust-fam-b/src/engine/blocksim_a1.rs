//! Block simulation stage 2 piece a1: gcbh, replace_block, and the
//! Simulink.Parameter and Simulink.Signal data objects (handle objects:
//! every copy sees one state, as on their reference pages). A
//! Simulink.Parameter in the base workspace, in a model workspace or set by
//! a Simulink.SimulationInput is used by block dialogs through its Value; a
//! Simulink.Signal in the base workspace checks the dimensions of the
//! signal line of its name. The diagram side is `blocksim::blocks::a1`.
use super::blocksim::{BlocksimOpsExt, cell, chars, into_value};
use super::objects::{self, ObjExtAssign, ObjectState};
use super::{Engine, Execution, Value};
use crate::blocksim::blocks::a1 as diag;
use crate::blocksim::registry::Obj;
use crate::syntax::{Expr, PathStep};
use crate::{Array, CharacterRow, Matrix, Result};
use std::sync::atomic::AtomicBool;

/// The functions of this file.
pub(super) const NAMES: &[&str] = &["gcbh", "replace_block"];

const PARAMETER: &str = "Simulink.Parameter";
const SIGNAL: &str = "Simulink.Signal";
/// Upper bound on the elements of a property value.
const MAX_VALUE_ELEMENTS: usize = 1 << 20;

const PARAMETER_PROPS: [&str; 8] = [
    "Value",
    "DataType",
    "Min",
    "Max",
    "Unit",
    "Description",
    "Complexity",
    "Dimensions",
];
const SIGNAL_PROPS: [&str; 10] = [
    "DataType",
    "Min",
    "Max",
    "Unit",
    "Description",
    "Dimensions",
    "DimensionsMode",
    "Complexity",
    "SampleTime",
    "InitialValue",
];

/// A Simulink.Parameter or a Simulink.Signal: its properties by name
/// (Complexity and Dimensions of a parameter follow its Value).
#[derive(Clone, Debug)]
pub(super) struct DataObject {
    signal: bool,
    props: Vec<(&'static str, Array)>,
}

fn text(s: &str) -> Array {
    Array::Character(CharacterRow::from_text(s, &AtomicBool::new(false)).expect("short text"))
}
fn num(x: f64) -> Array {
    Array::Numeric(Matrix::scalar(x))
}
fn empty() -> Array {
    Array::Numeric(Matrix::filled(0, 0, 0.).expect("empty matrix"))
}
fn text_of(a: &Array) -> Option<String> {
    match a {
        Array::Character(c) if c.rows() <= 1 => c.to_utf8(&AtomicBool::new(false)).ok(),
        Array::Str(s) if s.len() == 1 => s.data()[0].as_deref().map(str::to_string),
        _ => None,
    }
}
fn reals(a: &Array) -> Option<Vec<f64>> {
    match a {
        Array::Numeric(m) => Some(m.data().to_vec()),
        Array::Logical(l) => Some(l.data().iter().map(|&b| f64::from(b)).collect()),
        Array::Typed(t) => t.to_f64_vec().ok(),
        _ => None,
    }
}

impl DataObject {
    fn parameter(value: Array) -> Self {
        Self {
            signal: false,
            props: vec![
                ("Value", value),
                ("DataType", text("auto")),
                ("Min", empty()),
                ("Max", empty()),
                ("Unit", text("")),
                ("Description", text("")),
            ],
        }
    }
    fn signal() -> Self {
        Self {
            signal: true,
            props: vec![
                ("DataType", text("auto")),
                ("Min", empty()),
                ("Max", empty()),
                ("Unit", text("")),
                ("Description", text("")),
                ("Dimensions", num(-1.)),
                ("DimensionsMode", text("auto")),
                ("Complexity", text("auto")),
                ("SampleTime", num(-1.)),
                ("InitialValue", text("")),
            ],
        }
    }
    fn class(&self) -> &'static str {
        if self.signal { SIGNAL } else { PARAMETER }
    }
    fn names(&self) -> &'static [&'static str] {
        if self.signal {
            &SIGNAL_PROPS
        } else {
            &PARAMETER_PROPS
        }
    }
    fn stored(&self, name: &str) -> Option<&Array> {
        self.props.iter().find(|(n, _)| *n == name).map(|(_, v)| v)
    }
    fn get(&self, name: &str) -> Result<Array> {
        let Some(&name) = self.names().iter().find(|n| n.eq_ignore_ascii_case(name)) else {
            return Err(format!(
                "Unrecognized property '{name}' for class '{}'.",
                self.class()
            ));
        };
        if !self.signal && matches!(name, "Complexity" | "Dimensions") {
            let value = self.stored("Value").expect("Value");
            return Ok(if name == "Complexity" {
                text(if matches!(value, Array::Complex(_)) {
                    "complex"
                } else {
                    "real"
                })
            } else {
                let dims: Vec<f64> = value.dims().iter().map(|&d| d as f64).collect();
                Array::Numeric(Matrix::from_column_slice(1, dims.len(), &dims)?)
            });
        }
        Ok(self.stored(name).expect("stored property").clone())
    }
    /// Sets one property after checking its value.
    fn set(&mut self, name: &str, value: Array) -> Result<()> {
        let class = self.class();
        let Some(&name) = self.names().iter().find(|n| n.eq_ignore_ascii_case(name)) else {
            return Err(format!(
                "Unrecognized property '{name}' for class '{class}'."
            ));
        };
        if value.len() > MAX_VALUE_ELEMENTS {
            return Err(format!("{class}: the value of '{name}' is too large."));
        }
        let bad = |why: &str| Err(format!("{class}: {name} must be {why}."));
        let value = match name {
            "Value" => match &value {
                Array::Numeric(_) | Array::Logical(_) | Array::Typed(_) | Array::Complex(_) => {
                    value
                }
                v if super::classdef::cls_enum_values(v).is_some() => value,
                _ => return bad("a numeric or logical array (or an integer enumeration)"),
            },
            "Complexity" | "Dimensions" if !self.signal => {
                return Err(format!(
                    "{class}: {name} follows the Value and cannot be set (set Value instead)."
                ));
            }
            "Min" | "Max" => match reals(&value).as_deref() {
                Some([]) => empty(),
                Some([x]) if !x.is_nan() => num(*x),
                _ => return bad("a real scalar or []"),
            },
            "Dimensions" => match reals(&value).as_deref() {
                Some(d)
                    if (1..=2).contains(&d.len())
                        && d.iter().all(|&x| x == -1. || (x >= 1. && x.fract() == 0.)) =>
                {
                    value
                }
                _ => return bad("-1 or a vector of 1 or 2 positive integers"),
            },
            "SampleTime" => match reals(&value).as_deref() {
                Some([x]) if *x == -1. || (*x > 0. && x.is_finite()) => num(*x),
                _ => return bad("-1 (inherited) or a positive finite scalar"),
            },
            "Complexity" => match text_of(&value).as_deref() {
                Some(t @ ("auto" | "real" | "complex")) => text(t),
                _ => return bad("'auto', 'real' or 'complex'"),
            },
            "DimensionsMode" => match text_of(&value).as_deref() {
                Some(t @ ("auto" | "Fixed" | "Variable")) => text(t),
                _ => return bad("'auto', 'Fixed' or 'Variable'"),
            },
            _ => match text_of(&value) {
                Some(t) => text(&t),
                None => return bad("a character vector or a string scalar"),
            },
        };
        match self.props.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = value,
            None => self.props.push((name, value)),
        }
        Ok(())
    }
    fn bytes(&self) -> usize {
        64 + self
            .props
            .iter()
            .map(|(_, a)| a.retained_bytes())
            .sum::<usize>()
    }
}

/// One line of a display: scalars, short rows and text in full, other
/// arrays as their size and class.
fn shown(a: &Array) -> String {
    if let Some(t) = text_of(a) {
        return format!("'{t}'");
    }
    let dims = a.dims();
    if a.is_empty() {
        return "[]".into();
    }
    if let (Some(v), Array::Numeric(_)) = (reals(a), a) {
        if v.len() == 1 {
            return format!("{}", v[0]);
        }
        if dims.len() == 2 && dims[0] == 1 && v.len() <= 8 {
            let items: Vec<String> = v.iter().map(|x| x.to_string()).collect();
            return format!("[{}]", items.join(" "));
        }
    }
    let size: Vec<String> = dims.iter().map(usize::to_string).collect();
    format!("[{} {}]", size.join("x"), a.class())
}

impl ObjectState for DataObject {
    fn class_name(&self) -> &'static str {
        self.class()
    }
    fn bytes(&self) -> usize {
        DataObject::bytes(self)
    }
    fn clone_box(&self) -> Box<dyn ObjectState> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn property(&self, _e: &Engine, name: &str) -> Result<Value> {
        self.get(name).map(Value::from)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        Some(assign_in_place)
    }
    fn body(&self, _e: &Engine) -> String {
        let width = self.names().iter().map(|n| n.len()).max().unwrap_or(0);
        let mut body = format!("  {} with properties:\n\n", self.class());
        for name in self.names() {
            let value = self.get(name).map(|a| shown(&a)).unwrap_or_default();
            body.push_str(&format!("    {name:>width$}: {value}\n"));
        }
        body
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(self.class())
    }
}

/// `obj.Name = value`: the one state every copy of the handle sees changes.
fn assign_in_place(
    e: &mut Engine,
    id: u64,
    name: &str,
    steps: &[PathStep],
    value: Array,
    _out: &mut Execution,
) -> Result<()> {
    let mut o = objects::obj_ext_any::<DataObject>(e, id)
        .ok_or(objects::PARSER_DELETED)?
        .clone();
    if steps.len() != 1 {
        return Err(format!(
            "{}: assign the complete value of '{name}' (indexed assignment into a property is not supported yet).",
            o.class()
        ));
    }
    o.set(name, value)?;
    objects::obj_ext_replace(e, id, Box::new(o))
}

/// The Simulink.Parameter or Simulink.Signal a value is, if it is one.
fn data_object<'e>(e: &'e Engine, v: &Value) -> Option<&'e DataObject> {
    objects::obj_ext::<DataObject>(e, v)
}

/// If `v` is a `Simulink.Parameter` object, returns its `Value` array.
pub(super) fn parameter_value(e: &Engine, v: &Value) -> Result<Option<Array>> {
    match data_object(e, v) {
        Some(o) if !o.signal => o.get("Value").map(Some),
        _ => Ok(None),
    }
}

/// `Simulink.Parameter`, `Simulink.Parameter(value)` and `Simulink.Signal`;
/// None for any other expression.
pub fn constructor(e: &mut Engine, expr: &Expr, out: &mut Execution) -> Result<Option<Value>> {
    let (base, args) = match expr {
        Expr::Index(base, args) => (base.as_ref(), Some(args)),
        other => (other, None),
    };
    let Expr::Field(root, member) = base else {
        return Ok(None);
    };
    if !matches!(member.as_str(), "Parameter" | "Signal")
        || !matches!(root.as_ref(), Expr::Name(n) if n == "Simulink")
        || e.contains_array("Simulink")
    {
        return Ok(None);
    }
    let values = match args {
        Some(args) => e.function_arguments(args, None, out)?,
        None => Vec::new(),
    };
    let object = if member == "Signal" {
        if !values.is_empty() {
            return Err(
                "Simulink.Signal: use Simulink.Signal with no arguments, then set its properties."
                    .into(),
            );
        }
        DataObject::signal()
    } else {
        let mut o = DataObject::parameter(empty());
        match values.as_slice() {
            [] => {}
            [value] => o.set("Value", value.clone().array(&e.cancel)?)?,
            _ => {
                return Err(
                    "Simulink.Parameter: use Simulink.Parameter or Simulink.Parameter(value)."
                        .into(),
                );
            }
        }
        o
    };
    objects::obj_new_ext(e, Box::new(object)).map(Some)
}

// --------------------------------------------- workspaces and one run

/// A value going into a model workspace: a Simulink.Parameter is stored as
/// the struct [`diag::stored_parameter`] reads; other values as they are.
pub(super) fn to_model_workspace(e: &Engine, v: &Value) -> Result<Option<Array>> {
    let Some(o) = data_object(e, v) else {
        return Ok(None);
    };
    if o.signal {
        return Err("A model workspace holds no Simulink.Signal objects yet; keep them in the base workspace.".into());
    }
    let value = o.get("Value")?;
    let rest = diag::STORED
        .iter()
        .map(|n| o.get(n))
        .collect::<Result<Vec<_>>>()?;
    diag::store_parameter(value, rest, &e.cancel).map(Some)
}

/// A model workspace value going out (getVariable): a stored
/// Simulink.Parameter becomes a new object again.
pub(super) fn from_model_workspace(e: &mut Engine, a: &Array) -> Result<Option<Value>> {
    let Some((value, rest)) = diag::stored_parameter(a) else {
        return Ok(None);
    };
    let mut o = DataObject::parameter(value.clone());
    for (name, v) in diag::STORED.iter().zip(rest) {
        o.set(name, v.clone())?;
    }
    objects::obj_new_ext(e, Box::new(o)).map(Some)
}

/// What a dialog sees for one variable of a run: a Simulink.Parameter
/// (object or stored struct) is its Value, after its Min / Max check.
fn run_value(e: &Engine, name: &str, a: &Array) -> Result<Option<Array>> {
    if let Some((value, rest)) = diag::stored_parameter(a) {
        diag::check_range(name, value, rest[1], rest[2])?;
        return Ok(Some(value.clone()));
    }
    if !matches!(a, Array::Struct(_)) {
        return Ok(None);
    }
    match data_object(e, &Value::Container(a.clone())) {
        Some(o) if !o.signal => {
            let value = o.get("Value")?;
            diag::check_range(name, &value, &o.get("Min")?, &o.get("Max")?)?;
            Ok(Some(value))
        }
        _ => Ok(None),
    }
}

/// The base workspace variables, also while a function runs.
fn base_containers(e: &mut Engine) -> Result<Vec<(String, Array)>> {
    e.lng_sync()?;
    let parked = e.functions.lng.frame_count() > 0;
    if parked {
        e.lng_swap_frame(0);
    }
    let found = e
        .container_variables
        .iter()
        .filter(|(_, a)| matches!(a, Array::Struct(_)))
        .map(|(n, a)| (n.clone(), a.clone()))
        .collect();
    if parked {
        e.lng_swap_frame(0);
        e.lng_refresh_active_globals_and_persistents();
    }
    Ok(found)
}

/// The variables one run evaluates its dialogs with: the Simulink.Parameter
/// objects of the base workspace as their Values, then `variables` (model
/// workspace, then the run's own) with parameters replaced by their Values.
pub(super) fn run_variables(
    e: &mut Engine,
    variables: Vec<(String, Array)>,
) -> Result<Vec<(String, Array)>> {
    let mut all = Vec::new();
    for (name, a) in base_containers(e)? {
        if let Some(value) = run_value(e, &name, &a)? {
            all.push((name, value));
        }
    }
    for (name, a) in variables {
        let value = run_value(e, &name, &a)?.unwrap_or(a);
        all.push((name, value));
    }
    Ok(all)
}

/// The Simulink.Signal objects of the base workspace with a fixed
/// Dimensions, checked against the compiled signals of their names.
pub(super) fn check_signals(
    e: &mut Engine,
    d: &crate::blocksim::diagram::Diagram,
    model: &crate::blocksim::compile::Compiled,
) -> Result<()> {
    let mut signals = Vec::new();
    for (name, a) in base_containers(e)? {
        if let Some(o) = data_object(e, &Value::Container(a))
            && o.signal
        {
            let dims = reals(&o.get("Dimensions")?).unwrap_or_default();
            signals.push(diag::SignalObject { name, dims });
        }
    }
    diag::check_signals(d, model, &signals)
}

// ------------------------------------------------- gcbh, replace_block

pub(super) fn call(e: &mut Engine, name: &str, args: &[Value], nargout: usize) -> Result<Value> {
    match name {
        "gcbh" => {
            Engine::arity_check(name, args, &[0])?;
            let reg = e.blocksim_reg();
            Ok(Value::Matrix(Matrix::scalar(match reg.current_block() {
                Some((m, b)) => reg.diagrams[m].blocks[b].handle,
                None => -1.,
            })))
        }
        _ => replace_block(e, args, nargout),
    }
}

/// `replace_block(sys, current, new)` and
/// `replace_block(sys, name, value, ..., new)`, each with an optional
/// trailing 'noprompt'. Returns the paths of the replaced blocks.
fn replace_block(e: &mut Engine, args: &[Value], _nargout: usize) -> Result<Value> {
    const USAGE: &str = "replace_block: use replace_block(sys, current, new) or replace_block(sys, name, value, ..., new), optionally followed by 'noprompt'.";
    let mut args = args;
    if let Some(last) = args.last()
        && e.bs_text(last)
            .is_some_and(|t| t.eq_ignore_ascii_case("noprompt"))
    {
        args = &args[..args.len() - 1];
    }
    // sys, then the block type or name-value pairs, then the new block.
    if args.len() < 3 || (args.len() > 3 && args.len() % 2 == 1) {
        return Err(USAGE.into());
    }
    let sys = e.bs_object("replace_block", &args[0])?;
    let new = e.bs_text_arg("replace_block", "the new block", &args[args.len() - 1])?;
    let row = crate::blocksim::library::lookup(&new)
        .map_err(|_| format!("replace_block: there is no library block '{new}'."))?;
    let middle = &args[1..args.len() - 1];
    let mut pairs = Vec::new();
    let current = if let [current] = middle {
        Some(e.bs_text_arg("replace_block", "the block type", current)?)
    } else {
        for pair in middle.chunks(2) {
            let key = e.bs_text_arg("replace_block", "a parameter name", &pair[0])?;
            let value = super::blocksim::parameter_text(e, "replace_block", &key, &pair[1])?;
            pairs.push((key, value));
        }
        None
    };
    let (m, scope) = match sys {
        Obj::Model(m) => (m, None),
        Obj::Block(m, b)
            if crate::blocksim::blocks::p1::is_subsystem(
                &e.blocksim_reg().diagrams[m].blocks[b],
            ) =>
        {
            (m, Some(e.blocksim_reg().diagrams[m].inner_path(b)))
        }
        _ => {
            return Err("replace_block: the system must be a model or a subsystem.".into());
        }
    };
    let d = &e.blocksim_reg().diagrams[m];
    let within = |parent: &str| match &scope {
        None => true,
        Some(s) => {
            parent == s
                || parent
                    .strip_prefix(s.as_str())
                    .is_some_and(|r| r.starts_with('/'))
        }
    };
    let chosen: Vec<f64> = d
        .blocks
        .iter()
        .filter(|rec| within(&rec.parent))
        .filter(|rec| match &current {
            Some(kind) => diag::is_kind(rec, kind),
            None => pairs
                .iter()
                .all(|(k, v)| diag::block_text(rec, k) == Some(v.as_str())),
        })
        .map(|rec| rec.handle)
        .collect();
    // All or none: check every block first on a copy.
    let reg = e.blocksim_reg_mut();
    let mut trial = reg.diagrams[m].clone();
    let mut handles = reg.handles.clone();
    let mut paths = Vec::with_capacity(chosen.len());
    for h in &chosen {
        let b = trial.block_by_handle(*h).expect("chosen block");
        paths.push(trial.block_path(b));
        diag::replace(&mut trial, b, row, &mut handles)?;
    }
    if !chosen.is_empty() {
        reg.diagrams[m] = trial;
        reg.handles = handles;
    }
    let items = paths
        .iter()
        .map(|p| chars(p, &e.cancel))
        .collect::<Result<Vec<_>>>()?;
    Ok(into_value(cell(items.len(), 1, items, &e.cancel)?))
}
