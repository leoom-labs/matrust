//! Block simulation stage 5 piece `s5b`: programmatic Stateflow API
//! (`sfnew`, `sfroot`, `sfclose`, `find`, and `Stateflow.*` handle objects).
//!
//! Every Stateflow handle is a lightweight reference `(kind, model_handle,
//! block_handle, sf_id)` whose authoritative state lives inside the model's
//! [`ChartModel`]. Mutations through any handle immediately update the chart,
//! synchronize Chart block dialog parameters and Simulink ports, and persist
//! through `get_param`, `.mrsim` `save_system`, and `sim`.
use super::blocksim::{BlocksimOpsExt, cell, chars, into_value};
use super::objects::{self, ObjExtAssign, ObjExtMember, ObjExtMethod, ObjectState};
use super::{Engine, Execution, Value};
use crate::blocksim::diagram::{BlockRec, Diagram, MAX_VALUE};
use crate::blocksim::library;
use crate::blocksim::signal::DType;
use crate::blocksim::stateflow::label::{parse_state_label, parse_transition_label};
use crate::blocksim::stateflow::model::{
    ActionLanguage, ChartModel, ChartUpdate, DataScope, DataUpdateMethod, Decomposition,
    EventScope, EventTrigger, JunctionType, MAX_HIERARCHY_DEPTH, MAX_LABEL_BYTES, SfData,
    SfEmFunction, SfEvent, SfFunction, SfId, SfJunction, SfState, SfTransition, UnstableBehavior,
    check_sf_ident,
};
use crate::syntax::{Expr, PathStep};
use crate::{Array, LogicalMatrix, Matrix, Result, StructArray};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Top-level MATLAB functions provided by this module.
pub(super) const NAMES: &[&str] = &["sfnew", "sfroot", "sfclose"];

const HANDLE_TAG: &str = "MatRustHandle";

const ROOT_CLASS: &str = "Stateflow.Root";
const MACHINE_CLASS: &str = "Stateflow.Machine";
const CHART_CLASS: &str = "Stateflow.Chart";
const STATE_CLASS: &str = "Stateflow.State";
const TRANSITION_CLASS: &str = "Stateflow.Transition";
const JUNCTION_CLASS: &str = "Stateflow.Junction";
const DATA_CLASS: &str = "Stateflow.Data";
const EVENT_CLASS: &str = "Stateflow.Event";
const FUNCTION_CLASS: &str = "Stateflow.Function";
const EM_FUNCTION_CLASS: &str = "Stateflow.EMFunction";
const DATA_PROPS_CLASS: &str = "Stateflow.DataProps";
const DATA_PROPS_ARRAY_CLASS: &str = "Stateflow.DataPropsArray";
const DATA_PROPS_TYPE_CLASS: &str = "Stateflow.DataPropsType";

const SF_METHODS: &[&str] = &[
    "find",
    "get",
    "set",
    "delete",
    "isvalid",
    "isa",
    "getParent",
    "properties",
    "fieldnames",
    "disp",
    "display",
    "class",
    "eq",
    "ne",
    "isequal",
];

const ROOT_PROPS: &[&str] = &["Name", "Id", "Path"];
const MACHINE_PROPS: &[&str] = &["Name", "Id", "Path", "Machine"];
const CHART_PROPS: &[&str] = &[
    "Name",
    "Path",
    "Id",
    "Chart",
    "Machine",
    "Decomposition",
    "ActionLanguage",
    "ChartUpdate",
    "SampleTime",
    "ExecuteAtInitialization",
    "EnableZeroCrossing",
    "EnableNonTerminalStates",
    "NonTerminalMaxIterations",
    "NonTerminalUnstableBehavior",
    "Position",
];
const STATE_PROPS: &[&str] = &[
    "Name",
    "LabelString",
    "Position",
    "ExecutionOrder",
    "Decomposition",
    "Path",
    "Id",
    "Chart",
    "Machine",
];
const TRANSITION_PROPS: &[&str] = &[
    "LabelString",
    "Source",
    "Destination",
    "ExecutionOrder",
    "SourceOClock",
    "DestinationOClock",
    "MidPoint",
    "LabelPosition",
    "Path",
    "Id",
    "Chart",
    "Machine",
];
const JUNCTION_PROPS: &[&str] = &["Type", "Position", "Path", "Id", "Chart", "Machine"];
const DATA_PROPS: &[&str] = &[
    "Name",
    "Scope",
    "Port",
    "DataType",
    "Size",
    "InitialValue",
    "UpdateMethod",
    "Props",
    "Path",
    "Id",
    "Chart",
    "Machine",
];
const EVENT_PROPS: &[&str] = &[
    "Name", "Scope", "Trigger", "Port", "Path", "Id", "Chart", "Machine",
];
const FUNCTION_PROPS: &[&str] = &[
    "Name",
    "LabelString",
    "Position",
    "Path",
    "Id",
    "Chart",
    "Machine",
];
const EM_FUNCTION_PROPS: &[&str] = &[
    "Name", "Script", "Position", "Path", "Id", "Chart", "Machine",
];
const DATA_PROPS_SUB_PROPS: &[&str] = &["InitialValue", "Array", "Type"];
const DATA_PROPS_ARRAY_PROPS: &[&str] = &["Size"];
const DATA_PROPS_TYPE_PROPS: &[&str] = &["Method"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SfKind {
    Root,
    Machine,
    Chart,
    State,
    Transition,
    Junction,
    Data,
    Event,
    Function,
    EmFunction,
    DataProps,
    DataPropsArray,
    DataPropsType,
}

impl SfKind {
    fn class_name(self) -> &'static str {
        match self {
            Self::Root => ROOT_CLASS,
            Self::Machine => MACHINE_CLASS,
            Self::Chart => CHART_CLASS,
            Self::State => STATE_CLASS,
            Self::Transition => TRANSITION_CLASS,
            Self::Junction => JUNCTION_CLASS,
            Self::Data => DATA_CLASS,
            Self::Event => EVENT_CLASS,
            Self::Function => FUNCTION_CLASS,
            Self::EmFunction => EM_FUNCTION_CLASS,
            Self::DataProps => DATA_PROPS_CLASS,
            Self::DataPropsArray => DATA_PROPS_ARRAY_CLASS,
            Self::DataPropsType => DATA_PROPS_TYPE_CLASS,
        }
    }

    fn prop_names(self) -> &'static [&'static str] {
        match self {
            Self::Root => ROOT_PROPS,
            Self::Machine => MACHINE_PROPS,
            Self::Chart => CHART_PROPS,
            Self::State => STATE_PROPS,
            Self::Transition => TRANSITION_PROPS,
            Self::Junction => JUNCTION_PROPS,
            Self::Data => DATA_PROPS,
            Self::Event => EVENT_PROPS,
            Self::Function => FUNCTION_PROPS,
            Self::EmFunction => EM_FUNCTION_PROPS,
            Self::DataProps => DATA_PROPS_SUB_PROPS,
            Self::DataPropsArray => DATA_PROPS_ARRAY_PROPS,
            Self::DataPropsType => DATA_PROPS_TYPE_PROPS,
        }
    }
}

/// Handle referencing one Stateflow object in the engine's blocksim registry.
#[derive(Clone, Copy, Debug)]
pub(super) struct SfHandle {
    kind: SfKind,
    model_handle: f64,
    block_handle: f64,
    sf_id: SfId,
}

impl PartialEq for SfHandle {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.model_handle.to_bits() == other.model_handle.to_bits()
            && self.block_handle.to_bits() == other.block_handle.to_bits()
            && self.sf_id == other.sf_id
    }
}

impl Eq for SfHandle {}

impl SfHandle {
    fn root() -> Self {
        Self {
            kind: SfKind::Root,
            model_handle: 0.0,
            block_handle: 0.0,
            sf_id: 0,
        }
    }

    fn machine(model_handle: f64) -> Self {
        Self {
            kind: SfKind::Machine,
            model_handle,
            block_handle: 0.0,
            sf_id: 0,
        }
    }

    fn chart(model_handle: f64, block_handle: f64, chart_id: SfId) -> Self {
        Self {
            kind: SfKind::Chart,
            model_handle,
            block_handle,
            sf_id: chart_id,
        }
    }

    fn in_chart(kind: SfKind, model_handle: f64, block_handle: f64, sf_id: SfId) -> Self {
        Self {
            kind,
            model_handle,
            block_handle,
            sf_id,
        }
    }

    fn class_name(&self) -> &'static str {
        self.kind.class_name()
    }
}

// ------------------------------------------------------------------ resolution

fn machine_id(model_handle: f64) -> f64 {
    ((model_handle - 1.0) * 10_000.0).round().max(1.0)
}

fn resolve_diagram(e: &Engine, h: SfHandle) -> Option<(usize, &Diagram)> {
    let reg = e.blocksim_reg();
    let m = reg.model_by_handle(h.model_handle)?;
    Some((m, &reg.diagrams[m]))
}

fn resolve_chart(
    e: &Engine,
    h: SfHandle,
) -> Option<(usize, usize, &Diagram, &BlockRec, &ChartModel)> {
    let (m, d) = resolve_diagram(e, h)?;
    let b = d.block_by_handle(h.block_handle)?;
    let block = &d.blocks[b];
    let chart = block.chart.as_deref()?;
    Some((m, b, d, block, chart))
}

fn sf_is_live(e: &Engine, h: SfHandle) -> bool {
    match h.kind {
        SfKind::Root => true,
        SfKind::Machine => resolve_diagram(e, h).is_some(),
        SfKind::Chart => resolve_chart(e, h).is_some(),
        SfKind::State => {
            resolve_chart(e, h).is_some_and(|(_, _, _, _, c)| c.state(h.sf_id).is_some())
        }
        SfKind::Transition => {
            resolve_chart(e, h).is_some_and(|(_, _, _, _, c)| c.transition(h.sf_id).is_some())
        }
        SfKind::Junction => {
            resolve_chart(e, h).is_some_and(|(_, _, _, _, c)| c.junction(h.sf_id).is_some())
        }
        SfKind::Data | SfKind::DataProps | SfKind::DataPropsArray | SfKind::DataPropsType => {
            resolve_chart(e, h).is_some_and(|(_, _, _, _, c)| c.data_by_id(h.sf_id).is_some())
        }
        SfKind::Event => {
            resolve_chart(e, h).is_some_and(|(_, _, _, _, c)| c.event_by_id(h.sf_id).is_some())
        }
        SfKind::Function => {
            resolve_chart(e, h).is_some_and(|(_, _, _, _, c)| c.function(h.sf_id).is_some())
        }
        SfKind::EmFunction => {
            resolve_chart(e, h).is_some_and(|(_, _, _, _, c)| c.em_function(h.sf_id).is_some())
        }
    }
}

fn require_live(e: &Engine, h: SfHandle) -> Result<()> {
    if sf_is_live(e, h) {
        Ok(())
    } else {
        Err(format!("Invalid or deleted {} handle.", h.class_name()))
    }
}

/// Returns an existing handle object for `h` if one is live, or creates one.
fn sf_handle_value(e: &mut Engine, h: SfHandle) -> Result<Value> {
    if let Some(existing) = objects::obj_ext_find::<SfHandle>(e, |other| *other == h)? {
        return Ok(existing);
    }
    objects::obj_new_ext(e, Box::new(h))
}

fn sf_pack_handles(e: &mut Engine, handles: Vec<SfHandle>) -> Result<Value> {
    match handles.as_slice() {
        [] => Ok(Value::Matrix(Matrix::filled(0, 0, 0.0)?)),
        [one] => sf_handle_value(e, *one),
        _ => {
            let mut slots = Vec::with_capacity(handles.len());
            for h in handles {
                let val = sf_handle_value(e, h)?;
                let Value::Container(Array::Struct(s)) = val else {
                    unreachable!("object handles are scalar structs");
                };
                slots.push(s.get(0, 0)?.clone());
            }
            let arr = Array::Struct(StructArray::from_slots(
                slots.len(),
                1,
                vec![HANDLE_TAG.into()],
                slots,
                &e.cancel,
            )?);
            Ok(Value::Container(arr))
        }
    }
}

fn sf_handle_of(e: &Engine, v: &Value) -> Option<SfHandle> {
    objects::obj_ext_live::<SfHandle>(e, v).copied()
}

fn sf_handle_of_array(e: &Engine, a: &Array) -> Option<SfHandle> {
    objects::obj_ext_live::<SfHandle>(e, &Value::Container(a.clone())).copied()
}

fn empty_numeric() -> Result<Value> {
    Ok(Value::Matrix(Matrix::filled(0, 0, 0.0)?))
}

fn row_vec(vals: &[f64]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_slice(
        1,
        vals.len(),
        vals,
    )?))
}

fn text_of_array(a: &Array, cancel: &AtomicBool) -> Option<String> {
    match a {
        Array::Character(c) if c.rows() <= 1 => c.to_utf8(cancel).ok(),
        Array::Str(s) if s.len() == 1 => s.data()[0].as_deref().map(str::to_string),
        _ => None,
    }
}

fn reals_of_array(a: &Array) -> Option<Vec<f64>> {
    match a {
        Array::Numeric(m) => Some(m.data().to_vec()),
        Array::Logical(l) => Some(l.data().iter().map(|&b| f64::from(b)).collect()),
        Array::Typed(t) => t.to_f64_vec().ok(),
        _ => None,
    }
}

fn parse_bool_prop(prop: &str, a: &Array, cancel: &AtomicBool) -> Result<bool> {
    match a {
        Array::Logical(l) if l.len() == 1 => Ok(l.data()[0] != 0),
        Array::Numeric(m) if m.data().len() == 1 && (m.data()[0] == 0.0 || m.data()[0] == 1.0) => {
            Ok(m.data()[0] != 0.0)
        }
        _ => match text_of_array(a, cancel) {
            Some(s)
                if s.trim().eq_ignore_ascii_case("on") || s.trim().eq_ignore_ascii_case("true") =>
            {
                Ok(true)
            }
            Some(s)
                if s.trim().eq_ignore_ascii_case("off")
                    || s.trim().eq_ignore_ascii_case("false") =>
            {
                Ok(false)
            }
            _ => Err(format!(
                "Property '{prop}' must be a logical scalar, 0/1, or 'on'/'off'."
            )),
        },
    }
}

fn parse_pos_u32(prop: &str, a: &Array) -> Result<u32> {
    match reals_of_array(a).as_deref() {
        Some([x]) if x.is_finite() && *x >= 1.0 && x.fract() == 0.0 && *x <= u32::MAX as f64 => {
            Ok(*x as u32)
        }
        _ => Err(format!(
            "Property '{prop}' must be a positive integer scalar."
        )),
    }
}

fn parse_finite_vec<const N: usize>(prop: &str, a: &Array) -> Result<[f64; N]> {
    let Some(vals) = reals_of_array(a) else {
        return Err(format!(
            "Property '{prop}' must be a {N}-element finite numeric vector."
        ));
    };
    if vals.len() != N || !vals.iter().all(|x| x.is_finite()) {
        return Err(format!(
            "Property '{prop}' must be a {N}-element finite numeric vector."
        ));
    }
    let mut out = [0.0; N];
    out.copy_from_slice(&vals);
    Ok(out)
}

fn parse_text_prop(prop: &str, a: &Array, cancel: &AtomicBool) -> Result<String> {
    let Some(s) = text_of_array(a, cancel) else {
        return Err(format!(
            "Property '{prop}' must be a character vector or string scalar."
        ));
    };
    if s.len() > MAX_LABEL_BYTES {
        return Err(format!(
            "Property '{prop}' exceeds the {MAX_LABEL_BYTES}-byte limit."
        ));
    }
    Ok(s)
}

fn parse_text_or_scalar_prop(prop: &str, a: &Array, cancel: &AtomicBool) -> Result<String> {
    if let Some(s) = text_of_array(a, cancel) {
        if s.len() > MAX_VALUE {
            return Err(format!(
                "Property '{prop}' exceeds the {MAX_VALUE}-byte limit."
            ));
        }
        return Ok(s);
    }
    if let Some([x]) = reals_of_array(a).as_deref()
        && x.is_finite()
    {
        return Ok(format!("{x}"));
    }
    Err(format!(
        "Property '{prop}' must be text or a finite real scalar."
    ))
}

fn validate_data_type(val: &str) -> Result<String> {
    let t = val.trim();
    if t.is_empty() {
        return Ok("double".to_string());
    }
    if t.eq_ignore_ascii_case("auto") || t.starts_with("Inherit:") {
        return Ok(t.to_string());
    }
    if DType::parse(t).is_some() {
        return Ok(t.to_string());
    }
    Err(format!(
        "Invalid DataType '{t}': use 'double', 'single', 'boolean', 'int8'..'uint64', 'auto', or 'Inherit: Same as Simulink'."
    ))
}

fn parse_function_label_name(label: &str) -> Option<String> {
    let first_line = label
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('%'))?;
    let no_comment = first_line.split('%').next().unwrap_or("").trim();
    let rhs = match no_comment.split_once('=') {
        Some((_, after)) => after.trim(),
        None => no_comment,
    };
    let ident = rhs.split('(').next().unwrap_or("").trim();
    if check_sf_ident(ident, "function").is_ok() {
        Some(ident.to_string())
    } else {
        None
    }
}

fn parse_em_function_name(script: &str) -> Option<String> {
    let first_line = script
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('%'))?;
    let rest = first_line.strip_prefix("function")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    parse_function_label_name(rest.trim_start())
}

// ------------------------------------------------------------- top-level API

/// Top-level `sfnew`, `sfroot`, `sfclose` dispatch called from `blocksim_call`.
pub(super) fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    nargout: usize,
    out: &mut Execution,
) -> Result<Value> {
    match name {
        "sfnew" => sfnew(e, args, nargout),
        "sfroot" => {
            Engine::arity_check("sfroot", args, &[0])?;
            sf_handle_value(e, SfHandle::root())
        }
        "sfclose" => sfclose(e, args, out),
        _ => unreachable!("blocksim_sf::call unexpected name '{name}'"),
    }
}

fn sfnew(e: &mut Engine, args: &[Value], nargout: usize) -> Result<Value> {
    if args.len() > 1 {
        return Err("sfnew: use sfnew or sfnew(name).".into());
    }
    let name = match args.first() {
        Some(v) => e.bs_text_arg("sfnew", "the model name", v)?,
        None => e.blocksim_reg().untitled_name(),
    };
    let row = library::lookup("sflib/Chart")
        .map_err(|_| "sfnew: Stateflow Chart library block 'sflib/Chart' is unavailable.")?;
    let reg = e.blocksim_reg_mut();
    let m = reg.new_model(&name)?;
    let mut rec = BlockRec::from_library(row, "Chart");
    rec.position = [120.0, 80.0, 220.0, 160.0];
    if let Err(err) = reg.diagrams[m].insert_block(rec, &mut reg.handles) {
        reg.close(m);
        return Err(err);
    }
    reg.diagrams[m].dirty = false;
    reg.note_open(m);
    let handle = reg.diagrams[m].handle;
    Ok(if nargout > 0 {
        Value::Matrix(Matrix::scalar(handle))
    } else {
        Value::Void
    })
}

fn sfclose(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    if let [only] = args
        && e.bs_text(only)
            .is_some_and(|t| t.eq_ignore_ascii_case("all"))
        && e.blocksim_reg().model_index("all").is_none()
    {
        return e
            .blocksim_call("bdclose", args, 0, out)?
            .ok_or_else(|| "sfclose: internal dispatch error.".to_string());
    }
    e.blocksim_call("close_system", args, 0, out)?
        .ok_or_else(|| "sfclose: internal dispatch error.".to_string())
}

/// Multi-element Stateflow handle array dispatch for `find`, `delete`, `isvalid`.
pub(super) fn array_call(e: &mut Engine, name: &str, args: &[Value]) -> Result<Option<Value>> {
    if !matches!(name, "find" | "delete" | "isvalid") {
        return Ok(None);
    }
    let Some(first) = args.first() else {
        return Ok(None);
    };
    let Some((handles, rows, cols)) = objects::obj_ext_array::<SfHandle>(e, first) else {
        return Ok(None);
    };
    let rest = &args[1..];
    match name {
        "find" => sf_find_many(e, &handles, rest).map(Some),
        "delete" => {
            if !rest.is_empty() {
                return Err("delete: too many input arguments.".into());
            }
            for h in handles {
                sf_delete_handle(e, h, None)?;
            }
            Ok(Some(Value::Void))
        }
        "isvalid" => {
            if !rest.is_empty() {
                return Err("isvalid: too many input arguments.".into());
            }
            let bits: Vec<u8> = handles
                .iter()
                .map(|&h| u8::from(sf_is_live(e, h)))
                .collect();
            let l = LogicalMatrix::from_column_vec(rows, cols, bits, &e.cancel)?;
            Ok(Some(Value::Logical(l)))
        }
        _ => Ok(None),
    }
}

// --------------------------------------------------------------- constructors

/// `Stateflow.State(parent)`, `Stateflow.Transition(parent)`,
/// `Stateflow.Junction(parent)`, `Stateflow.Data(parent)`,
/// `Stateflow.Event(parent)`, `Stateflow.Function(parent)`,
/// `Stateflow.EMFunction(parent)`, and `Stateflow.Chart` (diagnostic).
pub fn constructor(e: &mut Engine, expr: &Expr, out: &mut Execution) -> Result<Option<Value>> {
    let (base, args) = match expr {
        Expr::Index(base, args) => (base.as_ref(), Some(args)),
        other => (other, None),
    };
    let Expr::Field(root, member) = base else {
        return Ok(None);
    };
    if !matches!(root.as_ref(), Expr::Name(n) if n == "Stateflow") || e.contains_array("Stateflow")
    {
        return Ok(None);
    }
    let kind = match member.as_str() {
        "Chart" => {
            return Err(
                "Stateflow.Chart cannot be constructed directly; create a chart with sfnew or add_block('sflib/Chart', ...) and retrieve it with sfroot().find('-isa', 'Stateflow.Chart')."
                    .into(),
            );
        }
        "State" => SfKind::State,
        "Transition" => SfKind::Transition,
        "Junction" => SfKind::Junction,
        "Data" => SfKind::Data,
        "Event" => SfKind::Event,
        "Function" => SfKind::Function,
        "EMFunction" => SfKind::EmFunction,
        _ => return Ok(None),
    };
    let values = match args {
        Some(args) => e.function_arguments(args, None, out)?,
        None => Vec::new(),
    };
    let class = kind.class_name();
    let [parent_val] = values.as_slice() else {
        return Err(format!(
            "{class}: use {class}(parent) with a Stateflow chart or state handle."
        ));
    };
    let Some(parent) = sf_handle_of(e, parent_val) else {
        return Err(format!(
            "{class}: parent must be a valid Stateflow handle, not '{}'.",
            e.obj_class(parent_val)
        ));
    };
    require_live(e, parent)?;
    let valid_parent = match kind {
        SfKind::State | SfKind::Event | SfKind::Function | SfKind::EmFunction => {
            matches!(parent.kind, SfKind::Chart | SfKind::State)
        }
        SfKind::Transition | SfKind::Junction => {
            matches!(
                parent.kind,
                SfKind::Chart | SfKind::State | SfKind::Function
            )
        }
        SfKind::Data => matches!(
            parent.kind,
            SfKind::Chart | SfKind::State | SfKind::Function | SfKind::EmFunction
        ),
        _ => false,
    };
    if !valid_parent {
        return Err(format!(
            "{class}: invalid parent of class '{}'; expected a Stateflow.Chart or Stateflow.State handle.",
            parent.class_name()
        ));
    }
    let parent_id = if parent.kind == SfKind::Chart {
        None
    } else {
        Some(parent.sf_id)
    };
    let (m, b, _, _, chart) = resolve_chart(e, parent)
        .ok_or_else(|| format!("{class}: parent chart is no longer open."))?;
    let mut trial = chart.clone();
    let new_id = match kind {
        SfKind::State => trial.add_state(SfState {
            id: 0,
            parent_id,
            name: String::new(),
            label_string: String::new(),
            decomposition: Decomposition::ExclusiveOr,
            execution_order: 0,
            position: [40.0, 40.0, 140.0, 90.0],
        })?,
        SfKind::Transition => trial.add_transition(SfTransition {
            id: 0,
            parent_id,
            source: None,
            destination: None,
            label_string: String::new(),
            execution_order: 0,
            source_o_clock: 0.0,
            destination_o_clock: 0.0,
            mid_point: [0.0, 0.0],
            label_position: [0.0, 0.0, 0.0, 0.0],
        })?,
        SfKind::Junction => trial.add_junction(SfJunction {
            id: 0,
            parent_id,
            kind: JunctionType::Connective,
            position: [100.0, 100.0, 7.0],
        })?,
        SfKind::Data => {
            let name = trial.next_unique_data_name(parent_id);
            trial.add_data(SfData {
                id: 0,
                parent_id,
                name,
                scope: DataScope::Local,
                port: None,
                data_type: "double".to_string(),
                size: String::new(),
                initial_value: String::new(),
                update_method: DataUpdateMethod::Discrete,
            })?
        }
        SfKind::Event => {
            let name = trial.next_unique_event_name(parent_id);
            trial.add_event(SfEvent {
                id: 0,
                parent_id,
                name,
                scope: EventScope::Local,
                trigger: EventTrigger::Rising,
                port: None,
            })?
        }
        SfKind::Function => {
            let name = trial.next_unique_function_name(parent_id);
            let label = format!("{name}()");
            trial.add_function(SfFunction {
                id: 0,
                parent_id,
                name,
                label_string: label,
                position: [40.0, 40.0, 160.0, 100.0],
            })?
        }
        SfKind::EmFunction => {
            let name = trial.next_unique_em_function_name(parent_id);
            let script = format!("function {name}()\nend\n");
            trial.add_em_function(SfEmFunction {
                id: 0,
                parent_id,
                name,
                script,
                position: [40.0, 40.0, 160.0, 100.0],
            })?
        }
        _ => unreachable!(),
    };
    trial.validate()?;
    let reg = e.blocksim_reg_mut();
    reg.diagrams[m].blocks[b].chart = Some(Box::new(trial));
    if matches!(kind, SfKind::Data | SfKind::Event) {
        reg.diagrams[m].sync_chart_ports(b, &mut reg.handles);
    } else {
        reg.diagrams[m].dirty = true;
    }
    let handle = SfHandle::in_chart(kind, parent.model_handle, parent.block_handle, new_id);
    sf_handle_value(e, handle).map(Some)
}

// ------------------------------------------------------------ property access

/// Canonical property name lookup (case-insensitive) for a Stateflow kind.
fn canonical_prop(kind: SfKind, name: &str) -> Option<&'static str> {
    kind.prop_names()
        .iter()
        .copied()
        .find(|p| p.eq_ignore_ascii_case(name))
}

/// Property value returned for read/match without allocating object handles.
enum PropData {
    Text(String),
    Num(f64),
    OptNum(Option<f64>),
    Vec(Vec<f64>),
    Bool(bool),
    Handle(SfHandle),
    OptHandle(Option<SfHandle>),
}

impl PropData {
    fn into_value(self, e: &mut Engine) -> Result<Value> {
        match self {
            Self::Text(s) => chars(&s, &e.cancel).map(into_value),
            Self::Num(x) => Ok(Value::Matrix(Matrix::scalar(x))),
            Self::OptNum(Some(x)) => Ok(Value::Matrix(Matrix::scalar(x))),
            Self::OptNum(None) => empty_numeric(),
            Self::Vec(v) => row_vec(&v),
            Self::Bool(b) => Ok(Value::Logical(LogicalMatrix::scalar(b))),
            Self::Handle(h) => sf_handle_value(e, h),
            Self::OptHandle(Some(h)) => sf_handle_value(e, h),
            Self::OptHandle(None) => empty_numeric(),
        }
    }

    fn display_str(&self) -> String {
        match self {
            Self::Text(s) => format!("'{s}'"),
            Self::Num(x) => format!("{x}"),
            Self::OptNum(Some(x)) => format!("{x}"),
            Self::OptNum(None) | Self::OptHandle(None) => "[]".into(),
            Self::Vec(v) => {
                let items: Vec<String> = v.iter().map(|x| x.to_string()).collect();
                format!("[{}]", items.join(" "))
            }
            Self::Bool(b) => if *b { "true" } else { "false" }.into(),
            Self::Handle(h) | Self::OptHandle(Some(h)) => format!("[1x1 {}]", h.class_name()),
        }
    }

    fn matches(&self, e: &Engine, want: &Value) -> bool {
        match self {
            Self::Text(s) => e.bs_text(want).is_some_and(|w| w == *s),
            Self::Num(x) => e.bs_numbers(want).as_deref() == Some(&[*x]),
            Self::OptNum(None) => e.bs_numbers(want).as_deref() == Some(&[]),
            Self::OptNum(Some(x)) => e.bs_numbers(want).as_deref() == Some(&[*x]),
            Self::Vec(v) => e.bs_numbers(want).as_deref() == Some(v.as_slice()),
            Self::Bool(b) => match want {
                Value::Logical(l) if l.len() == 1 => (l.data()[0] != 0) == *b,
                Value::Matrix(m) if m.data().len() == 1 => {
                    (m.data()[0] != 0.0) == *b && (m.data()[0] == 0.0 || m.data()[0] == 1.0)
                }
                _ => e.bs_text(want).is_some_and(|t| {
                    (*b && (t.eq_ignore_ascii_case("on") || t.eq_ignore_ascii_case("true")))
                        || (!*b
                            && (t.eq_ignore_ascii_case("off") || t.eq_ignore_ascii_case("false")))
                }),
            },
            Self::Handle(h) => sf_handle_of(e, want) == Some(*h),
            Self::OptHandle(None) => e.bs_numbers(want).as_deref() == Some(&[]),
            Self::OptHandle(Some(h)) => sf_handle_of(e, want) == Some(*h),
        }
    }
}

fn endpoint_handle(
    chart: &ChartModel,
    model_handle: f64,
    block_handle: f64,
    id: Option<SfId>,
) -> Option<SfHandle> {
    let id = id?;
    if chart.state(id).is_some() {
        Some(SfHandle::in_chart(
            SfKind::State,
            model_handle,
            block_handle,
            id,
        ))
    } else if chart.junction(id).is_some() {
        Some(SfHandle::in_chart(
            SfKind::Junction,
            model_handle,
            block_handle,
            id,
        ))
    } else {
        None
    }
}

fn read_prop_data(e: &Engine, h: SfHandle, prop: &str) -> Result<Option<PropData>> {
    require_live(e, h)?;
    // Support dotted shorthand like `get(d, 'Props.InitialValue')`.
    if let Some((head, tail)) = prop.split_once('.') {
        let Some(sub) = read_prop_data(e, h, head)? else {
            return Ok(None);
        };
        return match sub {
            PropData::Handle(next) => read_prop_data(e, next, tail),
            PropData::OptHandle(Some(next)) => read_prop_data(e, next, tail),
            _ => Ok(None),
        };
    }
    let Some(canon) = canonical_prop(h.kind, prop) else {
        return Ok(None);
    };
    let mh = h.model_handle;
    let bh = h.block_handle;
    let val = match h.kind {
        SfKind::Root => match canon {
            "Name" => PropData::Text("Stateflow Root".into()),
            "Id" => PropData::Num(0.0),
            "Path" => PropData::Text(String::new()),
            _ => return Ok(None),
        },
        SfKind::Machine => {
            let (_, d) = resolve_diagram(e, h).unwrap();
            match canon {
                "Name" | "Path" => PropData::Text(d.name.clone()),
                "Id" => PropData::Num(machine_id(mh)),
                "Machine" => PropData::Handle(SfHandle::machine(mh)),
                _ => return Ok(None),
            }
        }
        SfKind::Chart => {
            let (_, b, d, block, chart) = resolve_chart(e, h).unwrap();
            match canon {
                "Name" => PropData::Text(block.name.clone()),
                "Path" => PropData::Text(d.block_path(b)),
                "Id" => PropData::Num(f64::from(chart.id)),
                "Chart" => PropData::Handle(SfHandle::chart(mh, bh, chart.id)),
                "Machine" => PropData::Handle(SfHandle::machine(mh)),
                "Decomposition" => PropData::Text(chart.decomposition.as_str().into()),
                "ActionLanguage" => PropData::Text(chart.action_language.as_str().into()),
                "ChartUpdate" => PropData::Text(chart.chart_update.as_str().into()),
                "SampleTime" => PropData::Text(chart.sample_time.clone()),
                "ExecuteAtInitialization" => PropData::Bool(chart.execute_at_initialization),
                "EnableZeroCrossing" => PropData::Bool(chart.enable_zero_crossing),
                "EnableNonTerminalStates" => PropData::Bool(chart.enable_non_terminal_states),
                "NonTerminalMaxIterations" => {
                    PropData::Num(f64::from(chart.non_terminal_max_iterations))
                }
                "NonTerminalUnstableBehavior" => {
                    PropData::Text(chart.non_terminal_unstable_behavior.as_str().into())
                }
                "Position" => PropData::Vec(block.position.to_vec()),
                _ => return Ok(None),
            }
        }
        SfKind::State => {
            let (_, b, d, _, chart) = resolve_chart(e, h).unwrap();
            let s = chart.state(h.sf_id).unwrap();
            let cpath = d.block_path(b);
            match canon {
                "Name" => PropData::Text(s.name.clone()),
                "LabelString" => PropData::Text(s.label_string.clone()),
                "Position" => PropData::Vec(s.position.to_vec()),
                "ExecutionOrder" => PropData::Num(f64::from(s.execution_order)),
                "Decomposition" => PropData::Text(s.decomposition.as_str().into()),
                "Path" => PropData::Text(chart.parent_path(&cpath, s.parent_id)),
                "Id" => PropData::Num(f64::from(s.id)),
                "Chart" => PropData::Handle(SfHandle::chart(mh, bh, chart.id)),
                "Machine" => PropData::Handle(SfHandle::machine(mh)),
                _ => return Ok(None),
            }
        }
        SfKind::Transition => {
            let (_, b, d, _, chart) = resolve_chart(e, h).unwrap();
            let t = chart.transition(h.sf_id).unwrap();
            let cpath = d.block_path(b);
            match canon {
                "LabelString" => PropData::Text(t.label_string.clone()),
                "Source" => PropData::OptHandle(endpoint_handle(chart, mh, bh, t.source)),
                "Destination" => PropData::OptHandle(endpoint_handle(chart, mh, bh, t.destination)),
                "ExecutionOrder" => PropData::Num(f64::from(t.execution_order)),
                "SourceOClock" => PropData::Num(t.source_o_clock),
                "DestinationOClock" => PropData::Num(t.destination_o_clock),
                "MidPoint" => PropData::Vec(t.mid_point.to_vec()),
                "LabelPosition" => PropData::Vec(t.label_position.to_vec()),
                "Path" => PropData::Text(chart.parent_path(&cpath, t.parent_id)),
                "Id" => PropData::Num(f64::from(t.id)),
                "Chart" => PropData::Handle(SfHandle::chart(mh, bh, chart.id)),
                "Machine" => PropData::Handle(SfHandle::machine(mh)),
                _ => return Ok(None),
            }
        }
        SfKind::Junction => {
            let (_, b, d, _, chart) = resolve_chart(e, h).unwrap();
            let j = chart.junction(h.sf_id).unwrap();
            let cpath = d.block_path(b);
            match canon {
                "Type" => PropData::Text(j.kind.as_str().into()),
                "Position" => PropData::Vec(j.position.to_vec()),
                "Path" => PropData::Text(chart.parent_path(&cpath, j.parent_id)),
                "Id" => PropData::Num(f64::from(j.id)),
                "Chart" => PropData::Handle(SfHandle::chart(mh, bh, chart.id)),
                "Machine" => PropData::Handle(SfHandle::machine(mh)),
                _ => return Ok(None),
            }
        }
        SfKind::Data => {
            let (_, b, d, _, chart) = resolve_chart(e, h).unwrap();
            let item = chart.data_by_id(h.sf_id).unwrap();
            let cpath = d.block_path(b);
            match canon {
                "Name" => PropData::Text(item.name.clone()),
                "Scope" => PropData::Text(item.scope.as_str().into()),
                "Port" => PropData::OptNum(item.port.map(f64::from)),
                "DataType" => PropData::Text(item.data_type.clone()),
                "Size" => PropData::Text(item.size.clone()),
                "InitialValue" => PropData::Text(item.initial_value.clone()),
                "UpdateMethod" => PropData::Text(item.update_method.as_str().into()),
                "Props" => PropData::Handle(SfHandle::in_chart(SfKind::DataProps, mh, bh, h.sf_id)),
                "Path" => PropData::Text(chart.parent_path(&cpath, item.parent_id)),
                "Id" => PropData::Num(f64::from(item.id)),
                "Chart" => PropData::Handle(SfHandle::chart(mh, bh, chart.id)),
                "Machine" => PropData::Handle(SfHandle::machine(mh)),
                _ => return Ok(None),
            }
        }
        SfKind::Event => {
            let (_, b, d, _, chart) = resolve_chart(e, h).unwrap();
            let ev = chart.event_by_id(h.sf_id).unwrap();
            let cpath = d.block_path(b);
            match canon {
                "Name" => PropData::Text(ev.name.clone()),
                "Scope" => PropData::Text(ev.scope.as_str().into()),
                "Trigger" => PropData::Text(ev.trigger.as_str().into()),
                "Port" => PropData::OptNum(ev.port.map(f64::from)),
                "Path" => PropData::Text(chart.parent_path(&cpath, ev.parent_id)),
                "Id" => PropData::Num(f64::from(ev.id)),
                "Chart" => PropData::Handle(SfHandle::chart(mh, bh, chart.id)),
                "Machine" => PropData::Handle(SfHandle::machine(mh)),
                _ => return Ok(None),
            }
        }
        SfKind::Function => {
            let (_, b, d, _, chart) = resolve_chart(e, h).unwrap();
            let f = chart.function(h.sf_id).unwrap();
            let cpath = d.block_path(b);
            match canon {
                "Name" => PropData::Text(f.name.clone()),
                "LabelString" => PropData::Text(f.label_string.clone()),
                "Position" => PropData::Vec(f.position.to_vec()),
                "Path" => PropData::Text(chart.parent_path(&cpath, f.parent_id)),
                "Id" => PropData::Num(f64::from(f.id)),
                "Chart" => PropData::Handle(SfHandle::chart(mh, bh, chart.id)),
                "Machine" => PropData::Handle(SfHandle::machine(mh)),
                _ => return Ok(None),
            }
        }
        SfKind::EmFunction => {
            let (_, b, d, _, chart) = resolve_chart(e, h).unwrap();
            let f = chart.em_function(h.sf_id).unwrap();
            let cpath = d.block_path(b);
            match canon {
                "Name" => PropData::Text(f.name.clone()),
                "Script" => PropData::Text(f.script.clone()),
                "Position" => PropData::Vec(f.position.to_vec()),
                "Path" => PropData::Text(chart.parent_path(&cpath, f.parent_id)),
                "Id" => PropData::Num(f64::from(f.id)),
                "Chart" => PropData::Handle(SfHandle::chart(mh, bh, chart.id)),
                "Machine" => PropData::Handle(SfHandle::machine(mh)),
                _ => return Ok(None),
            }
        }
        SfKind::DataProps => {
            let (_, _, _, _, chart) = resolve_chart(e, h).unwrap();
            let item = chart.data_by_id(h.sf_id).unwrap();
            match canon {
                "InitialValue" => PropData::Text(item.initial_value.clone()),
                "Array" => {
                    PropData::Handle(SfHandle::in_chart(SfKind::DataPropsArray, mh, bh, h.sf_id))
                }
                "Type" => {
                    PropData::Handle(SfHandle::in_chart(SfKind::DataPropsType, mh, bh, h.sf_id))
                }
                _ => return Ok(None),
            }
        }
        SfKind::DataPropsArray => {
            let (_, _, _, _, chart) = resolve_chart(e, h).unwrap();
            let item = chart.data_by_id(h.sf_id).unwrap();
            match canon {
                "Size" => PropData::Text(item.size.clone()),
                _ => return Ok(None),
            }
        }
        SfKind::DataPropsType => {
            let (_, _, _, _, chart) = resolve_chart(e, h).unwrap();
            let item = chart.data_by_id(h.sf_id).unwrap();
            match canon {
                "Method" => PropData::Text(item.data_type.clone()),
                _ => return Ok(None),
            }
        }
    };
    Ok(Some(val))
}

fn get_prop(e: &mut Engine, h: SfHandle, prop: &str) -> Result<Value> {
    let Some(data) = read_prop_data(e, h, prop)? else {
        return Err(format!(
            "Unrecognized property '{prop}' for class '{}'.",
            h.class_name()
        ));
    };
    data.into_value(e)
}

fn get_parent_handle(e: &Engine, h: SfHandle) -> Result<Option<SfHandle>> {
    require_live(e, h)?;
    let mh = h.model_handle;
    let bh = h.block_handle;
    let parent = match h.kind {
        SfKind::Root => None,
        SfKind::Machine => Some(SfHandle::root()),
        SfKind::Chart => Some(SfHandle::machine(mh)),
        SfKind::DataProps | SfKind::DataPropsArray | SfKind::DataPropsType => {
            Some(SfHandle::in_chart(SfKind::Data, mh, bh, h.sf_id))
        }
        _ => {
            let (_, _, _, _, chart) = resolve_chart(e, h).unwrap();
            let parent_id = match h.kind {
                SfKind::State => chart.state(h.sf_id).unwrap().parent_id,
                SfKind::Transition => chart.transition(h.sf_id).unwrap().parent_id,
                SfKind::Junction => chart.junction(h.sf_id).unwrap().parent_id,
                SfKind::Data => chart.data_by_id(h.sf_id).unwrap().parent_id,
                SfKind::Event => chart.event_by_id(h.sf_id).unwrap().parent_id,
                SfKind::Function => chart.function(h.sf_id).unwrap().parent_id,
                SfKind::EmFunction => chart.em_function(h.sf_id).unwrap().parent_id,
                _ => None,
            };
            match parent_id {
                None => Some(SfHandle::chart(mh, bh, chart.id)),
                Some(pid) if chart.state(pid).is_some() => {
                    Some(SfHandle::in_chart(SfKind::State, mh, bh, pid))
                }
                Some(pid) if chart.function(pid).is_some() => {
                    Some(SfHandle::in_chart(SfKind::Function, mh, bh, pid))
                }
                Some(pid) if chart.em_function(pid).is_some() => {
                    Some(SfHandle::in_chart(SfKind::EmFunction, mh, bh, pid))
                }
                Some(_) => Some(SfHandle::chart(mh, bh, chart.id)),
            }
        }
    };
    Ok(parent)
}

// ------------------------------------------------------------ property writes

/// Mirrors a chart property onto the Chart block's dialog parameter table.
fn mirror_block_param(block: &mut BlockRec, key: &str, value: String) {
    if let Some(idx) = block.param_index(key) {
        block.params[idx].1 = value;
    }
}

/// Applies one `(prop, value)` edit to a cloned trial `ChartModel` (and
/// optional cloned `BlockRec` when editing a `Stateflow.Chart`). Returns
/// `true` when Simulink ports need synchronization.
fn apply_one_edit(
    e: &Engine,
    h: SfHandle,
    prop: &str,
    value: &Array,
    chart: &mut ChartModel,
    chart_block: Option<&mut BlockRec>,
    rename_chart_to: &mut Option<String>,
) -> Result<bool> {
    let cancel = &e.cancel;
    // Dotted shorthand such as `set(d, 'Props.InitialValue', '5')`.
    if let Some((head, tail)) = prop.split_once('.') {
        let Some(PropData::Handle(sub)) = read_prop_data(e, h, head)? else {
            return Err(format!(
                "Unrecognized property '{prop}' for class '{}'.",
                h.class_name()
            ));
        };
        if sub.model_handle.to_bits() != h.model_handle.to_bits()
            || sub.block_handle.to_bits() != h.block_handle.to_bits()
        {
            return Err(format!(
                "Cannot set property '{prop}' across different charts in one call."
            ));
        }
        return apply_one_edit(e, sub, tail, value, chart, chart_block, rename_chart_to);
    }

    let Some(canon) = canonical_prop(h.kind, prop) else {
        return Err(format!(
            "Unrecognized property '{prop}' for class '{}'.",
            h.class_name()
        ));
    };

    // Common read-only properties across all classes.
    if matches!(
        canon,
        "Id" | "Path" | "Chart" | "Machine" | "Props" | "Array" | "Type"
    ) && !(h.kind == SfKind::Junction && canon == "Type")
    {
        return Err(format!(
            "Property '{canon}' of class '{}' is read-only.",
            h.class_name()
        ));
    }

    match h.kind {
        SfKind::Root | SfKind::Machine => Err(format!(
            "Property '{canon}' of class '{}' is read-only.",
            h.class_name()
        )),
        SfKind::Chart => {
            let block = chart_block.expect("chart block for Chart handle");
            match canon {
                "Name" => {
                    let s = parse_text_prop("Name", value, cancel)?;
                    if s.is_empty() {
                        return Err("Chart Name must not be empty.".into());
                    }
                    chart.name = s.clone();
                    *rename_chart_to = Some(s);
                }
                "Decomposition" => {
                    let s = parse_text_prop("Decomposition", value, cancel)?;
                    chart.decomposition = Decomposition::parse(&s)?;
                }
                "ActionLanguage" => {
                    let s = parse_text_prop("ActionLanguage", value, cancel)?;
                    chart.action_language = ActionLanguage::parse(&s)?;
                    mirror_block_param(
                        block,
                        "ActionLanguage",
                        chart.action_language.as_str().into(),
                    );
                }
                "ChartUpdate" => {
                    let s = parse_text_prop("ChartUpdate", value, cancel)?;
                    chart.chart_update = ChartUpdate::parse(&s)?;
                    mirror_block_param(
                        block,
                        "ChartUpdate",
                        chart.chart_update.dialog_str().into(),
                    );
                }
                "SampleTime" => {
                    let s = parse_text_or_scalar_prop("SampleTime", value, cancel)?;
                    let trimmed = s.trim().to_string();
                    if trimmed.is_empty() {
                        return Err("Property 'SampleTime' must not be empty.".into());
                    }
                    chart.sample_time = trimmed.clone();
                    mirror_block_param(block, "SampleTime", trimmed);
                }
                "ExecuteAtInitialization" => {
                    let b = parse_bool_prop("ExecuteAtInitialization", value, cancel)?;
                    chart.execute_at_initialization = b;
                    mirror_block_param(
                        block,
                        "ExecuteAtInitialization",
                        if b { "on" } else { "off" }.into(),
                    );
                }
                "EnableZeroCrossing" => {
                    let b = parse_bool_prop("EnableZeroCrossing", value, cancel)?;
                    chart.enable_zero_crossing = b;
                    mirror_block_param(
                        block,
                        "EnableZeroCrossing",
                        if b { "on" } else { "off" }.into(),
                    );
                }
                "EnableNonTerminalStates" => {
                    let b = parse_bool_prop("EnableNonTerminalStates", value, cancel)?;
                    chart.enable_non_terminal_states = b;
                    mirror_block_param(
                        block,
                        "EnableNonTerminalStates",
                        if b { "on" } else { "off" }.into(),
                    );
                }
                "NonTerminalMaxIterations" => {
                    let n = parse_pos_u32("NonTerminalMaxIterations", value)?;
                    chart.non_terminal_max_iterations = n;
                    mirror_block_param(block, "NonTerminalMaxIterations", n.to_string());
                }
                "NonTerminalUnstableBehavior" => {
                    let s = parse_text_prop("NonTerminalUnstableBehavior", value, cancel)?;
                    chart.non_terminal_unstable_behavior = UnstableBehavior::parse(&s)?;
                    mirror_block_param(
                        block,
                        "NonTerminalUnstableBehavior",
                        chart.non_terminal_unstable_behavior.as_str().into(),
                    );
                }
                "Position" => {
                    let pos = parse_finite_vec::<4>("Position", value)?;
                    block.position = pos;
                }
                _ => {
                    return Err(format!(
                        "Property '{canon}' of class '{}' is read-only.",
                        h.class_name()
                    ));
                }
            }
            Ok(false)
        }
        SfKind::State => {
            let s = chart
                .state_mut(h.sf_id)
                .ok_or("Invalid or deleted Stateflow.State handle.")?;
            match canon {
                "Name" => {
                    let name = parse_text_prop("Name", value, cancel)?;
                    check_sf_ident(&name, "state")?;
                    if s.label_string.trim().is_empty() {
                        s.label_string = name.clone();
                    } else if let Ok(parsed) = parse_state_label(&s.label_string) {
                        let mut updated = String::with_capacity(s.label_string.len() + name.len());
                        updated.push_str(&s.label_string[..parsed.name_span.start]);
                        updated.push_str(&name);
                        updated.push_str(&s.label_string[parsed.name_span.end..]);
                        s.label_string = updated;
                    } else {
                        s.label_string = name.clone();
                    }
                    s.name = name;
                }
                "LabelString" => {
                    let label = parse_text_prop("LabelString", value, cancel)?;
                    if label.trim().is_empty() {
                        s.label_string = String::new();
                        s.name = String::new();
                    } else {
                        let parsed = parse_state_label(&label).map_err(|err| err.to_string())?;
                        s.name = parsed.name;
                        s.label_string = label;
                    }
                }
                "Position" => {
                    let pos = parse_finite_vec::<4>("Position", value)?;
                    if pos[2] < 0.0 || pos[3] < 0.0 {
                        return Err("State Position width and height must be non-negative.".into());
                    }
                    s.position = pos;
                }
                "ExecutionOrder" => {
                    s.execution_order = parse_pos_u32("ExecutionOrder", value)?;
                }
                "Decomposition" => {
                    let text = parse_text_prop("Decomposition", value, cancel)?;
                    s.decomposition = Decomposition::parse(&text)?;
                }
                _ => unreachable!(),
            }
            Ok(false)
        }
        SfKind::Transition => {
            let parse_endpoint = |prop: &str, chart_ref: &ChartModel| -> Result<Option<SfId>> {
                if reals_of_array(value).as_deref() == Some(&[]) {
                    return Ok(None);
                }
                let Some(ep) = sf_handle_of_array(e, value) else {
                    return Err(format!(
                        "Transition {prop} must be a Stateflow.State, Stateflow.Junction, or []."
                    ));
                };
                if !matches!(ep.kind, SfKind::State | SfKind::Junction) {
                    return Err(format!(
                        "Transition {prop} must be a Stateflow.State, Stateflow.Junction, or [], not '{}'.",
                        ep.class_name()
                    ));
                }
                if ep.model_handle.to_bits() != h.model_handle.to_bits()
                    || ep.block_handle.to_bits() != h.block_handle.to_bits()
                {
                    return Err(format!(
                        "Transition {prop} must belong to the same Stateflow chart."
                    ));
                }
                let exists = match ep.kind {
                    SfKind::State => chart_ref.state(ep.sf_id).is_some(),
                    SfKind::Junction => chart_ref.junction(ep.sf_id).is_some(),
                    _ => false,
                };
                if !exists {
                    return Err(format!("Transition {prop} handle is invalid or deleted."));
                }
                Ok(Some(ep.sf_id))
            };
            match canon {
                "LabelString" => {
                    let label = parse_text_prop("LabelString", value, cancel)?;
                    if !label.trim().is_empty() {
                        parse_transition_label(&label).map_err(|err| err.to_string())?;
                    }
                    chart.transition_mut(h.sf_id).unwrap().label_string = label;
                }
                "Source" => {
                    let src = parse_endpoint("Source", chart)?;
                    chart.transition_mut(h.sf_id).unwrap().source = src;
                }
                "Destination" => {
                    let dst = parse_endpoint("Destination", chart)?;
                    chart.transition_mut(h.sf_id).unwrap().destination = dst;
                }
                "ExecutionOrder" => {
                    chart.transition_mut(h.sf_id).unwrap().execution_order =
                        parse_pos_u32("ExecutionOrder", value)?;
                }
                "SourceOClock" => {
                    let [clk] = parse_finite_vec::<1>("SourceOClock", value)?;
                    if !(0.0..=12.0).contains(&clk) {
                        return Err("SourceOClock must be in [0, 12].".into());
                    }
                    chart.transition_mut(h.sf_id).unwrap().source_o_clock = clk;
                }
                "DestinationOClock" => {
                    let [clk] = parse_finite_vec::<1>("DestinationOClock", value)?;
                    if !(0.0..=12.0).contains(&clk) {
                        return Err("DestinationOClock must be in [0, 12].".into());
                    }
                    chart.transition_mut(h.sf_id).unwrap().destination_o_clock = clk;
                }
                "MidPoint" => {
                    chart.transition_mut(h.sf_id).unwrap().mid_point =
                        parse_finite_vec::<2>("MidPoint", value)?;
                }
                "LabelPosition" => {
                    chart.transition_mut(h.sf_id).unwrap().label_position =
                        parse_finite_vec::<4>("LabelPosition", value)?;
                }
                _ => unreachable!(),
            }
            Ok(false)
        }
        SfKind::Junction => {
            let j = chart
                .junction_mut(h.sf_id)
                .ok_or("Invalid or deleted Stateflow.Junction handle.")?;
            match canon {
                "Type" => {
                    let text = parse_text_prop("Type", value, cancel)?;
                    j.kind = JunctionType::parse(&text)?;
                }
                "Position" => {
                    let pos = parse_finite_vec::<3>("Position", value)?;
                    if pos[2] < 0.0 {
                        return Err("Junction Position radius must be non-negative.".into());
                    }
                    j.position = pos;
                }
                _ => unreachable!(),
            }
            Ok(false)
        }
        SfKind::Data => {
            let parent_id = chart.data_by_id(h.sf_id).unwrap().parent_id;
            match canon {
                "Name" => {
                    let name = parse_text_prop("Name", value, cancel)?;
                    check_sf_ident(&name, "data")?;
                    if chart
                        .data
                        .iter()
                        .any(|d| d.id != h.sf_id && d.parent_id == parent_id && d.name == name)
                    {
                        return Err(format!(
                            "chart '{}' already has a data item named '{name}'",
                            chart.name
                        ));
                    }
                    chart.data_mut(h.sf_id).unwrap().name = name;
                    Ok(false)
                }
                "Scope" => {
                    let text = parse_text_prop("Scope", value, cancel)?;
                    let scope = DataScope::parse(&text)?;
                    chart.data_mut(h.sf_id).unwrap().scope = scope;
                    chart.renumber_ports();
                    Ok(true)
                }
                "Port" => {
                    let port = parse_pos_u32("Port", value)?;
                    chart.reorder_data_port(h.sf_id, port)?;
                    Ok(true)
                }
                "DataType" => {
                    let text = parse_text_prop("DataType", value, cancel)?;
                    let validated = validate_data_type(&text)?;
                    chart.data_mut(h.sf_id).unwrap().data_type = validated;
                    Ok(false)
                }
                "Size" => {
                    let text = parse_text_or_scalar_prop("Size", value, cancel)?;
                    chart.data_mut(h.sf_id).unwrap().size = text.trim().to_string();
                    Ok(false)
                }
                "InitialValue" => {
                    let text = parse_text_or_scalar_prop("InitialValue", value, cancel)?;
                    chart.data_mut(h.sf_id).unwrap().initial_value = text;
                    Ok(false)
                }
                "UpdateMethod" => {
                    let text = parse_text_prop("UpdateMethod", value, cancel)?;
                    chart.data_mut(h.sf_id).unwrap().update_method =
                        DataUpdateMethod::parse(&text)?;
                    Ok(false)
                }
                _ => unreachable!(),
            }
        }
        SfKind::DataProps => match canon {
            "InitialValue" => {
                let text = parse_text_or_scalar_prop("InitialValue", value, cancel)?;
                chart.data_mut(h.sf_id).unwrap().initial_value = text;
                Ok(false)
            }
            _ => unreachable!(),
        },
        SfKind::DataPropsArray => match canon {
            "Size" => {
                let text = parse_text_or_scalar_prop("Size", value, cancel)?;
                chart.data_mut(h.sf_id).unwrap().size = text.trim().to_string();
                Ok(false)
            }
            _ => unreachable!(),
        },
        SfKind::DataPropsType => match canon {
            "Method" => {
                let text = parse_text_prop("Method", value, cancel)?;
                let validated = validate_data_type(&text)?;
                chart.data_mut(h.sf_id).unwrap().data_type = validated;
                Ok(false)
            }
            _ => unreachable!(),
        },
        SfKind::Event => {
            let parent_id = chart.event_by_id(h.sf_id).unwrap().parent_id;
            match canon {
                "Name" => {
                    let name = parse_text_prop("Name", value, cancel)?;
                    check_sf_ident(&name, "event")?;
                    if chart
                        .events
                        .iter()
                        .any(|ev| ev.id != h.sf_id && ev.parent_id == parent_id && ev.name == name)
                    {
                        return Err(format!(
                            "chart '{}' already has an event named '{name}'",
                            chart.name
                        ));
                    }
                    chart.event_mut(h.sf_id).unwrap().name = name;
                    Ok(false)
                }
                "Scope" => {
                    let text = parse_text_prop("Scope", value, cancel)?;
                    let scope = EventScope::parse(&text)?;
                    chart.event_mut(h.sf_id).unwrap().scope = scope;
                    chart.renumber_ports();
                    Ok(true)
                }
                "Trigger" => {
                    let text = parse_text_prop("Trigger", value, cancel)?;
                    chart.event_mut(h.sf_id).unwrap().trigger = EventTrigger::parse(&text)?;
                    Ok(false)
                }
                "Port" => {
                    let port = parse_pos_u32("Port", value)?;
                    chart.reorder_event_port(h.sf_id, port)?;
                    Ok(true)
                }
                _ => unreachable!(),
            }
        }
        SfKind::Function => {
            let f = chart
                .function_mut(h.sf_id)
                .ok_or("Invalid or deleted Stateflow.Function handle.")?;
            match canon {
                "Name" => {
                    let name = parse_text_prop("Name", value, cancel)?;
                    check_sf_ident(&name, "function")?;
                    if f.label_string.trim().is_empty() || f.label_string == format!("{}()", f.name)
                    {
                        f.label_string = format!("{name}()");
                    }
                    f.name = name;
                }
                "LabelString" => {
                    let label = parse_text_prop("LabelString", value, cancel)?;
                    if let Some(parsed_name) = parse_function_label_name(&label) {
                        f.name = parsed_name;
                    }
                    f.label_string = label;
                }
                "Position" => {
                    let pos = parse_finite_vec::<4>("Position", value)?;
                    if pos[2] < 0.0 || pos[3] < 0.0 {
                        return Err(
                            "Function Position width and height must be non-negative.".into()
                        );
                    }
                    f.position = pos;
                }
                _ => unreachable!(),
            }
            Ok(false)
        }
        SfKind::EmFunction => {
            let f = chart
                .em_function_mut(h.sf_id)
                .ok_or("Invalid or deleted Stateflow.EMFunction handle.")?;
            match canon {
                "Name" => {
                    let name = parse_text_prop("Name", value, cancel)?;
                    check_sf_ident(&name, "MATLAB function")?;
                    f.name = name;
                }
                "Script" => {
                    let script = parse_text_prop("Script", value, cancel)?;
                    if let Some(parsed_name) = parse_em_function_name(&script) {
                        f.name = parsed_name;
                    }
                    f.script = script;
                }
                "Position" => {
                    let pos = parse_finite_vec::<4>("Position", value)?;
                    if pos[2] < 0.0 || pos[3] < 0.0 {
                        return Err(
                            "EMFunction Position width and height must be non-negative.".into()
                        );
                    }
                    f.position = pos;
                }
                _ => unreachable!(),
            }
            Ok(false)
        }
    }
}

/// Atomically applies one or more `(prop, value)` pairs onto `h`, leaving the
/// chart completely unchanged if any property name or value is invalid.
fn set_props_atomic(e: &mut Engine, h: SfHandle, pairs: &[(String, Array)]) -> Result<()> {
    require_live(e, h)?;
    if matches!(h.kind, SfKind::Root | SfKind::Machine) {
        let prop = pairs.first().map(|(k, _)| k.as_str()).unwrap_or("");
        return Err(format!(
            "Property '{prop}' of class '{}' is read-only.",
            h.class_name()
        ));
    }
    let (m, b, _, block, chart) = resolve_chart(e, h).unwrap();
    let mut trial_chart = chart.clone();
    let mut trial_block = if h.kind == SfKind::Chart {
        Some(block.clone())
    } else {
        None
    };
    let mut rename_to: Option<String> = None;
    let mut sync_ports = false;
    for (prop, val) in pairs {
        let changed_ports = apply_one_edit(
            e,
            h,
            prop,
            val,
            &mut trial_chart,
            trial_block.as_mut(),
            &mut rename_to,
        )?;
        sync_ports |= changed_ports;
    }
    trial_chart.validate()?;
    let reg = e.blocksim_reg_mut();
    if let Some(mut blk) = trial_block {
        if let Some(new_name) = rename_to {
            reg.diagrams[m].rename_block(b, &new_name)?;
        }
        blk.chart = Some(Box::new(trial_chart));
        reg.diagrams[m].blocks[b].params = blk.params;
        reg.diagrams[m].blocks[b].position = blk.position;
        reg.diagrams[m].blocks[b].chart = blk.chart;
    } else {
        reg.diagrams[m].blocks[b].chart = Some(Box::new(trial_chart));
    }
    if sync_ports {
        reg.diagrams[m].sync_chart_ports(b, &mut reg.handles);
    } else {
        reg.diagrams[m].dirty = true;
    }
    Ok(())
}

// ---------------------------------------------------------------------- delete

fn sf_delete_handle(e: &mut Engine, h: SfHandle, obj_id: Option<u64>) -> Result<()> {
    match h.kind {
        SfKind::Root => return Err("delete: Stateflow.Root cannot be deleted.".into()),
        SfKind::Machine => {
            return Err(
                "delete: Stateflow.Machine cannot be deleted directly; use sfclose or close_system."
                    .into(),
            );
        }
        SfKind::Chart => {
            return Err(
                "delete: Stateflow.Chart cannot be deleted directly; use delete_block.".into(),
            );
        }
        SfKind::DataProps | SfKind::DataPropsArray | SfKind::DataPropsType => {
            return Err(
                "delete: delete the owning Stateflow.Data handle instead of its Props object."
                    .into(),
            );
        }
        _ => {}
    }
    if !sf_is_live(e, h) {
        if let Some(id) = obj_id {
            objects::obj_ext_delete(e, id);
        }
        return Ok(());
    }
    let (m, b, _, _, chart) = resolve_chart(e, h).unwrap();
    let mut trial = chart.clone();
    let mut sync_ports = false;
    match h.kind {
        SfKind::State => {
            trial.remove_state(h.sf_id);
            sync_ports = true;
        }
        SfKind::Transition => {
            trial.remove_transition(h.sf_id);
        }
        SfKind::Junction => {
            trial.remove_junction(h.sf_id);
        }
        SfKind::Data => {
            trial.remove_data(h.sf_id);
            sync_ports = true;
        }
        SfKind::Event => {
            trial.remove_event(h.sf_id);
            sync_ports = true;
        }
        SfKind::Function => {
            trial.remove_function(h.sf_id);
            sync_ports = true;
        }
        SfKind::EmFunction => {
            trial.remove_em_function(h.sf_id);
            sync_ports = true;
        }
        _ => unreachable!(),
    }
    let reg = e.blocksim_reg_mut();
    reg.diagrams[m].blocks[b].chart = Some(Box::new(trial));
    if sync_ports {
        reg.diagrams[m].sync_chart_ports(b, &mut reg.handles);
    } else {
        reg.diagrams[m].dirty = true;
    }
    if let Some(id) = obj_id {
        objects::obj_ext_delete(e, id);
    }
    Ok(())
}

// ------------------------------------------------------------------------ find

enum FindFilter {
    Isa(String),
    Prop(String, Value),
}

fn parse_find_args(e: &Engine, rest: &[Value]) -> Result<(Option<usize>, Vec<FindFilter>)> {
    if !rest.len().is_multiple_of(2) {
        return Err(
            "find: arguments after the Stateflow object must be option/value or property/value pairs."
                .into(),
        );
    }
    let mut max_depth: Option<usize> = None;
    let mut filters = Vec::new();
    for pair in rest.chunks(2) {
        let key = e.bs_text_arg("find", "an option or property name", &pair[0])?;
        if key.eq_ignore_ascii_case("-isa") {
            let cls = e.bs_text_arg("find", "a Stateflow class name", &pair[1])?;
            filters.push(FindFilter::Isa(cls));
        } else if key.eq_ignore_ascii_case("-depth") {
            match e.bs_numbers(&pair[1]).as_deref() {
                Some([x]) if x.is_infinite() && *x > 0.0 => max_depth = None,
                Some([x])
                    if x.is_finite()
                        && *x >= 0.0
                        && x.fract() == 0.0
                        && *x <= (MAX_HIERARCHY_DEPTH + 16) as f64 =>
                {
                    max_depth = Some(*x as usize);
                }
                _ => {
                    return Err(
                        "find: '-depth' must be a non-negative integer scalar or Inf.".into(),
                    );
                }
            }
        } else if key.starts_with('-') {
            return Err(format!(
                "find: unsupported Stateflow option '{key}'; use '-isa', '-depth', or property/value pairs."
            ));
        } else {
            filters.push(FindFilter::Prop(key, pair[1].clone()));
        }
    }
    Ok((max_depth, filters))
}

fn collect_subtree(
    e: &Engine,
    h: SfHandle,
    depth: usize,
    max_depth: Option<usize>,
    out: &mut Vec<SfHandle>,
) {
    if !sf_is_live(e, h) || depth > MAX_HIERARCHY_DEPTH + 4 {
        return;
    }
    if !out.contains(&h) {
        out.push(h);
    }
    if max_depth.is_some_and(|limit| depth >= limit) {
        return;
    }
    let next_depth = depth + 1;
    let mh = h.model_handle;
    let bh = h.block_handle;
    match h.kind {
        SfKind::Root => {
            let machines: Vec<SfHandle> = e
                .blocksim_reg()
                .diagrams
                .iter()
                .map(|d| SfHandle::machine(d.handle))
                .collect();
            for m in machines {
                collect_subtree(e, m, next_depth, max_depth, out);
            }
        }
        SfKind::Machine => {
            let Some((_, d)) = resolve_diagram(e, h) else {
                return;
            };
            let charts: Vec<SfHandle> = d
                .blocks
                .iter()
                .filter_map(|b| {
                    b.chart
                        .as_deref()
                        .map(|c| SfHandle::chart(mh, b.handle, c.id))
                })
                .collect();
            for c in charts {
                collect_subtree(e, c, next_depth, max_depth, out);
            }
        }
        SfKind::Chart | SfKind::State | SfKind::Function | SfKind::EmFunction => {
            let Some((_, _, _, _, chart)) = resolve_chart(e, h) else {
                return;
            };
            let parent_id = if h.kind == SfKind::Chart {
                None
            } else {
                Some(h.sf_id)
            };
            let mut children = Vec::new();
            if matches!(h.kind, SfKind::Chart | SfKind::State) {
                for s in &chart.states {
                    if s.parent_id == parent_id {
                        children.push(SfHandle::in_chart(SfKind::State, mh, bh, s.id));
                    }
                }
            }
            if matches!(h.kind, SfKind::Chart | SfKind::State | SfKind::Function) {
                for t in &chart.transitions {
                    if t.parent_id == parent_id {
                        children.push(SfHandle::in_chart(SfKind::Transition, mh, bh, t.id));
                    }
                }
                for j in &chart.junctions {
                    if j.parent_id == parent_id {
                        children.push(SfHandle::in_chart(SfKind::Junction, mh, bh, j.id));
                    }
                }
            }
            for d in &chart.data {
                if d.parent_id == parent_id {
                    children.push(SfHandle::in_chart(SfKind::Data, mh, bh, d.id));
                }
            }
            if matches!(h.kind, SfKind::Chart | SfKind::State) {
                for ev in &chart.events {
                    if ev.parent_id == parent_id {
                        children.push(SfHandle::in_chart(SfKind::Event, mh, bh, ev.id));
                    }
                }
                for f in &chart.functions {
                    if f.parent_id == parent_id {
                        children.push(SfHandle::in_chart(SfKind::Function, mh, bh, f.id));
                    }
                }
                for f in &chart.em_functions {
                    if f.parent_id == parent_id {
                        children.push(SfHandle::in_chart(SfKind::EmFunction, mh, bh, f.id));
                    }
                }
            }
            for ch in children {
                collect_subtree(e, ch, next_depth, max_depth, out);
            }
        }
        _ => {}
    }
}

fn matches_filters(e: &Engine, h: SfHandle, filters: &[FindFilter]) -> bool {
    for f in filters {
        match f {
            FindFilter::Isa(cls) => {
                if h.class_name() != cls && cls != "Stateflow.Object" && cls != "handle" {
                    return false;
                }
            }
            FindFilter::Prop(prop, want) => {
                let Ok(Some(actual)) = read_prop_data(e, h, prop) else {
                    return false;
                };
                if !actual.matches(e, want) {
                    return false;
                }
            }
        }
    }
    true
}

fn sf_find_many(e: &mut Engine, roots: &[SfHandle], rest: &[Value]) -> Result<Value> {
    for &r in roots {
        require_live(e, r)?;
    }
    let (max_depth, filters) = parse_find_args(e, rest)?;
    let mut candidates = Vec::new();
    for &r in roots {
        collect_subtree(e, r, 0, max_depth, &mut candidates);
    }
    let matched: Vec<SfHandle> = candidates
        .into_iter()
        .filter(|&h| matches_filters(e, h, &filters))
        .collect();
    sf_pack_handles(e, matched)
}

// --------------------------------------------------------------- ObjectState

impl ObjectState for SfHandle {
    fn class_name(&self) -> &'static str {
        SfHandle::class_name(self)
    }

    fn bytes(&self) -> usize {
        32
    }

    fn clone_box(&self) -> Box<dyn ObjectState> {
        Box::new(*self)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn equal(&self, other: &dyn ObjectState) -> Option<bool> {
        other.as_any().downcast_ref::<SfHandle>().map(|o| self == o)
    }

    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(SF_METHODS)
    }

    fn method(&self) -> Option<ObjExtMethod> {
        Some(sf_obj_method)
    }

    fn member(&self) -> Option<ObjExtMember> {
        Some(sf_obj_member)
    }

    fn assign(&self) -> Option<ObjExtAssign> {
        Some(sf_obj_assign)
    }

    fn body(&self, e: &Engine) -> String {
        if !sf_is_live(e, *self) {
            return format!("  handle to deleted {}\n", self.class_name());
        }
        let props = self.kind.prop_names();
        let width = props.iter().map(|n| n.len()).max().unwrap_or(0);
        let mut out = format!("  {} with properties:\n\n", self.class_name());
        for &p in props {
            let val = read_prop_data(e, *self, p)
                .ok()
                .flatten()
                .map(|d| d.display_str())
                .unwrap_or_default();
            out.push_str(&format!("    {p:>width$}: {val}\n"));
        }
        out
    }

    fn mask_class(&self) -> Option<&'static str> {
        Some(self.class_name())
    }

    fn allows_concat(&self) -> bool {
        true
    }

    fn is_sim_array_element(&self) -> bool {
        true
    }

    fn skip_method_arg_guards(&self) -> bool {
        true
    }

    fn rejects_parser_methods(&self) -> bool {
        true
    }
}

fn sf_obj_member(
    e: &mut Engine,
    id: u64,
    name: &str,
    args: Option<&[Expr]>,
    out: &mut Execution,
) -> Result<Value> {
    let Some(&h) = objects::obj_ext_any::<SfHandle>(e, id) else {
        return Err(objects::PARSER_DELETED.into());
    };
    if SF_METHODS.contains(&name) {
        let rest = match args {
            Some(a) => e.function_arguments(a, None, out)?,
            None => Vec::new(),
        };
        if let Some(res) = sf_obj_method(e, &Value::Void, id, name, &rest, out)? {
            return Ok(res.unwrap_or(Value::Void));
        }
        return Err(format!(
            "No appropriate method '{name}' for class '{}'.",
            h.class_name()
        ));
    }
    if objects::obj_ext_deleted(e, id) {
        return Err(format!("Invalid or deleted {} handle.", h.class_name()));
    }
    let val = get_prop(e, h, name)?;
    match args {
        Some(a) if !a.is_empty() => e.index_value(val, a, out),
        _ => Ok(val),
    }
}

fn sf_obj_assign(
    e: &mut Engine,
    id: u64,
    name: &str,
    steps: &[PathStep],
    value: Array,
    out: &mut Execution,
) -> Result<()> {
    let Some(&h) = objects::obj_ext_any::<SfHandle>(e, id) else {
        return Err(objects::PARSER_DELETED.into());
    };
    require_live(e, h)?;
    let mut target = h;
    let mut prop_name = name.to_string();
    let mut idx = 0usize;
    while idx + 1 < steps.len() {
        let Some(sub) = read_prop_data(e, target, &prop_name)? else {
            return Err(format!(
                "Unrecognized property '{prop_name}' for class '{}'.",
                target.class_name()
            ));
        };
        target = match sub {
            PropData::Handle(next) | PropData::OptHandle(Some(next)) => next,
            _ => {
                return Err(format!(
                    "{}: assign the complete value of '{prop_name}' (nested assignment into this property is not supported).",
                    target.class_name()
                ));
            }
        };
        idx += 1;
        prop_name = match &steps[idx] {
            PathStep::Field(f) => f.clone(),
            PathStep::Dynamic(expr) => {
                let v = e.eval(expr, None, out)?.array(&e.cancel)?;
                text_of_array(&v, &e.cancel)
                    .ok_or("Dynamic property names must be character text.")?
            }
            _ => {
                return Err(format!(
                    "{}: indexed assignment into a property is not supported.",
                    target.class_name()
                ));
            }
        };
    }
    set_props_atomic(e, target, &[(prop_name, value)])
}

fn sf_obj_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    let Some(&h) = objects::obj_ext_any::<SfHandle>(e, id) else {
        return Ok(None);
    };
    let deleted = objects::obj_ext_deleted(e, id);
    let live = !deleted && sf_is_live(e, h);
    match name {
        "isvalid" => {
            if !rest.is_empty() {
                return Err("isvalid: too many input arguments.".into());
            }
            return Ok(Some(Some(Value::Logical(LogicalMatrix::scalar(live)))));
        }
        "delete" => {
            if !rest.is_empty() {
                return Err("delete: too many input arguments.".into());
            }
            sf_delete_handle(e, h, Some(id))?;
            return Ok(Some(Some(Value::Void)));
        }
        "isa" => {
            let [kind] = rest else {
                return Err("isa: use isa(obj, classname).".into());
            };
            let kind = e.bs_text_arg("isa", "the class name", kind)?;
            let matched = kind == h.class_name() || kind == "handle" || kind == "Stateflow.Object";
            return Ok(Some(Some(Value::Logical(LogicalMatrix::scalar(matched)))));
        }
        "eq" | "ne" => {
            let [other] = rest else {
                return Err(format!("{name}: expected two arguments."));
            };
            let same = objects::obj_ext::<SfHandle>(e, other).is_some_and(|o| *o == h);
            return Ok(Some(Some(Value::Logical(LogicalMatrix::scalar(
                same == (name == "eq"),
            )))));
        }
        "isequal" => {
            if rest.is_empty() {
                return Err("isequal: not enough input arguments.".into());
            }
            let same = rest
                .iter()
                .all(|other| objects::obj_ext::<SfHandle>(e, other).is_some_and(|o| *o == h));
            return Ok(Some(Some(Value::Logical(LogicalMatrix::scalar(same)))));
        }
        "class" => {
            if !rest.is_empty() {
                return Err("class: too many input arguments.".into());
            }
            return Ok(Some(Some(Value::Text(h.class_name().into()))));
        }
        "disp" | "display" => {
            if !rest.is_empty() {
                return Err(format!("{name}: too many input arguments."));
            }
            let text = h.body(e);
            e.emit(out, text)?;
            return Ok(Some(Some(Value::Void)));
        }
        "properties" | "fieldnames" => {
            if !rest.is_empty() {
                return Err(format!("{name}: too many input arguments."));
            }
            let items = h
                .kind
                .prop_names()
                .iter()
                .map(|p| chars(p, &e.cancel))
                .collect::<Result<Vec<_>>>()?;
            return Ok(Some(Some(into_value(cell(
                items.len(),
                1,
                items,
                &e.cancel,
            )?))));
        }
        "find" => {
            if deleted {
                return Err(format!("Invalid or deleted {} handle.", h.class_name()));
            }
            return sf_find_many(e, &[h], rest).map(|v| Some(Some(v)));
        }
        "getParent" => {
            if !rest.is_empty() {
                return Err("getParent: too many input arguments.".into());
            }
            if deleted {
                return Err(format!("Invalid or deleted {} handle.", h.class_name()));
            }
            let val = match get_parent_handle(e, h)? {
                Some(p) => sf_handle_value(e, p)?,
                None => empty_numeric()?,
            };
            return Ok(Some(Some(val)));
        }
        "get" => {
            if deleted {
                return Err(format!("Invalid or deleted {} handle.", h.class_name()));
            }
            require_live(e, h)?;
            return match rest {
                [] => {
                    let props = h.kind.prop_names();
                    let mut names = Vec::with_capacity(props.len());
                    let mut slots = Vec::with_capacity(props.len());
                    for &p in props {
                        let v = get_prop(e, h, p)?.array(&e.cancel)?;
                        names.push(p.to_string());
                        slots.push(Arc::new(v));
                    }
                    let st = Array::Struct(StructArray::from_slots(1, 1, names, slots, &e.cancel)?);
                    Ok(Some(Some(Value::Container(st))))
                }
                [prop_val] => {
                    let prop = e.bs_text_arg("get", "a property name", prop_val)?;
                    get_prop(e, h, &prop).map(|v| Some(Some(v)))
                }
                _ => Err("get: use get(h) or get(h, propertyName).".into()),
            };
        }
        "set" => {
            if deleted {
                return Err(format!("Invalid or deleted {} handle.", h.class_name()));
            }
            if rest.is_empty() || !rest.len().is_multiple_of(2) {
                return Err("set: use set(h, propertyName, value, ...).".into());
            }
            let mut pairs = Vec::with_capacity(rest.len() / 2);
            for pair in rest.chunks(2) {
                let prop = e.bs_text_arg("set", "a property name", &pair[0])?;
                let val = pair[1].clone().array(&e.cancel)?;
                pairs.push((prop, val));
            }
            set_props_atomic(e, h, &pairs)?;
            return Ok(Some(Some(Value::Void)));
        }
        _ => {}
    }
    Ok(None)
}
