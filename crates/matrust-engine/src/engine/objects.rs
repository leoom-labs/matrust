//! containers.Map and inputParser. Both are handle objects: a value
//! is a one-field struct whose shared slot names an engine-owned state, so
//! every copy (`m2 = m`, a function argument, a cell element) sees the same
//! state. Unreachable states, including cycles, are collected at safe workspace
//! boundaries; active evaluations retain their temporary handles.
use super::{Engine, Execution, Value, audio};
use crate::{
    Array, CellArray, CharacterRow, FunctionHandle, LogicalMatrix, Matrix, NumericClass, Result,
    StructArray, TypedArray,
    struct_array::valid_field_name,
    syntax::{Evaluation, Expr, PathStep, Token},
};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
};

/// Syntactic root only: do not evaluate a setter receiver to recognize a statement.
fn mpc_set_root(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) | Expr::Call(name, _) | Expr::CellContents(name, _) => Some(name),
        Expr::Field(base, _)
        | Expr::DynamicField(base, _)
        | Expr::Index(base, _)
        | Expr::Brace(base, _) => mpc_set_root(base),
        _ => None,
    }
}

/// Resolve existing scalar struct/cell lvalues once, freezing side-effecting
/// subscripts and dynamic fields before reusing assign_step for the writeback.
fn mpc_set_target(
    e: &mut Engine,
    expr: &Expr,
    out: &mut Execution,
) -> Result<(String, Vec<PathStep>, Value)> {
    if let Expr::Name(name) = expr {
        let value = e.array(name).ok_or("mpc: set target must be assignable")?;
        return Ok((name.clone(), Vec::new(), Value::from(value)));
    }
    let (base, step) = match expr {
        Expr::Field(base, name) => (base.as_ref().clone(), PathStep::Field(name.clone())),
        Expr::DynamicField(base, key) => (
            base.as_ref().clone(),
            PathStep::Dynamic(key.as_ref().clone()),
        ),
        Expr::Index(base, args) => (base.as_ref().clone(), PathStep::Paren(args.clone())),
        Expr::Brace(base, args) => (base.as_ref().clone(), PathStep::Brace(args.clone())),
        Expr::Call(name, args) => (Expr::Name(name.clone()), PathStep::Paren(args.clone())),
        Expr::CellContents(name, args) => (Expr::Name(name.clone()), PathStep::Brace(args.clone())),
        _ => return Err("mpc: no-output set target must be assignable".into()),
    };
    let (root, mut path, value) = mpc_set_target(e, &base, out)?;
    let step = match step {
        PathStep::Dynamic(key) => PathStep::Field(e.dynamic_field_name(&key, out)?),
        step => step,
    };
    let (step, value) = match step {
        PathStep::Field(name) => {
            let mut values = e.obj_field_values_resolved(value, &name, out)?;
            if values.len() != 1 {
                return Err("mpc: set target must select one assignable controller".into());
            }
            (PathStep::Field(name), values.remove(0))
        }
        PathStep::Paren(args) | PathStep::Brace(args) => {
            let array = value.array(&e.cancel)?;
            let (_, positions) = e.container_positions(&array, &args, out)?;
            if positions.len() != 1 {
                return Err("mpc: set target must select one assignable controller".into());
            }
            let frozen = vec![Expr::Number((positions[0] + 1) as f64)];
            if matches!(expr, Expr::Brace(..) | Expr::CellContents(..)) {
                let mut values = e.brace_values(Value::from(array), &frozen, out)?;
                (PathStep::Brace(frozen), values.remove(0))
            } else {
                let value = e.index_value(Value::from(array), &frozen, out)?;
                (PathStep::Paren(frozen), value)
            }
        }
        PathStep::Dynamic(_) => unreachable!(),
    };
    path.push(step);
    Ok((root, path, value))
}

const TAG: &str = "MatRustHandle";
pub(super) const OBJ_REPORT_HEADER: &str = "MatRustReportHeader";
const MAX_OBJECTS: usize = 65536;
const MAX_KEYS: usize = crate::script_containers::MAX_CELL_SLOTS;
const MAX_PARAMETERS: usize = 4096;
const MAP: &str = "containers.Map";
const PARSER: &str = "inputParser";
const GRIDDED: &str = "griddedInterpolant";
const SCATTERED: &str = "scatteredInterpolant";
pub const FEW: &str = "Not enough input arguments.";
pub const MANY: &str = "Too many input arguments.";
const NO_KEY: &str = "The specified key is not present in this container.";
const NO_KEY_ID: &str = "MATLAB:Containers:Map:NoKey";
const KEY_TYPE: &str = "Specified key type does not match the type expected for this container.";
const VALUE_TYPE: &str =
    "Specified value type does not match the type expected for this container.";
const MISMATCH_ID: &str = "MATLAB:Containers:TypeMismatch";
const MAP_DELETED: &str = "Invalid or deleted containers.Map.";
pub const PARSER_DELETED: &str = "Invalid or deleted object.";
const SUBSREF: &str = "containers.Map/subsref";
const KEY_TYPES: [&str; 7] = [
    "char", "double", "single", "int32", "uint32", "int64", "uint64",
];
const VALUE_TYPES: [&str; 13] = [
    "any", "char", "double", "single", "int8", "uint8", "int16", "uint16", "int32", "uint32",
    "int64", "uint64", "logical",
];
const MAP_METHODS: [&str; 11] = [
    "keys", "values", "isKey", "remove", "length", "size", "numel", "isempty", "delete", "disp",
    "isvalid",
];
const MAP_ONLY: [&str; 4] = ["keys", "values", "isKey", "remove"];
const PARSER_ONLY: [&str; 6] = [
    "addRequired",
    "addOptional",
    "addParameter",
    "addParamValue",
    "parse",
    "copy",
];
const PARSER_METHODS: [&str; 9] = [
    "addRequired",
    "addOptional",
    "addParameter",
    "addParamValue",
    "parse",
    "copy",
    "delete",
    "disp",
    "isvalid",
];
const PARSER_PROPERTIES: [&str; 9] = [
    "FunctionName",
    "CaseSensitive",
    "KeepUnmatched",
    "PartialMatching",
    "StructExpand",
    "Parameters",
    "Results",
    "Unmatched",
    "UsingDefaults",
];
const EMPTY_CELL: &str = "{1x0 cell}";
const MASK_PREFIX: char = '\u{e000}';
const MASK_DIGITS: usize = 7;

/// Replaces objects with display-only char rows of the same quoted width.
/// The marker prefix and its hex digits must be absent from user text.
#[derive(Default)]
struct ObjMasker {
    used_codes: BTreeSet<u32>,
    next_code: u32,
    by_label: Vec<(String, String)>,
    replacements: Vec<(String, String)>,
}

impl ObjMasker {
    fn scan_codes(&mut self, units: impl Iterator<Item = u32>) {
        let mut remaining = 0;
        let mut code = 0;
        for unit in units {
            if unit == u32::from(MASK_PREFIX) {
                remaining = MASK_DIGITS;
                code = 0;
            } else if remaining != 0 {
                if let Some(digit) = char::from_u32(unit).and_then(|ch| ch.to_digit(16)) {
                    remaining -= 1;
                    code = (code << 4) | digit;
                    if remaining == 0 {
                        self.used_codes.insert(code);
                    }
                } else {
                    remaining = 0;
                }
            }
        }
    }

    fn scan(&mut self, a: &Array, depth: usize) {
        if depth > 8 {
            return;
        }
        match a {
            Array::Character(c) => self.scan_codes(c.units().iter().copied().map(u32::from)),
            Array::Str(s) => {
                for item in s.data().iter().flatten() {
                    self.scan_codes(item.chars().map(u32::from));
                }
            }
            Array::Handle(handle) => self.scan_codes(handle.func2str().chars().map(u32::from)),
            Array::Cell(c) => {
                for i in 0..c.len() {
                    if let Ok(slot) = c.get_linear(i) {
                        self.scan(slot, depth + 1);
                    }
                }
            }
            Array::Struct(s) => {
                for i in 0..s.len() * s.field_count() {
                    if let Ok(slot) = s.get(i % s.field_count(), i / s.field_count()) {
                        self.scan(slot, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }

    fn mask_for(&mut self, label: &str) -> Result<String> {
        if let Some((_, inner)) = self.by_label.iter().find(|(l, _)| l == label) {
            return Ok(inner.clone());
        }
        while self.used_codes.contains(&self.next_code) {
            self.next_code += 1;
        }
        if self.next_code >= 1 << (4 * MASK_DIGITS) {
            return Err("No object display markers are available".into());
        }
        // Struct field summaries use the quoted marker to decide whether a
        // row cell fits inline, so account for the quotes when padding.
        let padding = label.chars().count().saturating_sub(MASK_DIGITS + 3);
        let inner = format!(
            "{MASK_PREFIX}{:0MASK_DIGITS$x}{}",
            self.next_code,
            " ".repeat(padding)
        );
        self.next_code += 1;
        self.by_label.push((label.to_owned(), inner.clone()));
        self.replacements
            .push((format!("'{inner}'"), label.to_owned()));
        Ok(inner)
    }

    fn unmask(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (needle, label) in &self.replacements {
            out = out.replace(needle, label);
        }
        out
    }
}
/// Kept in sync with sci_more::MAX_POINTS, the shared triangulation bound.
const MAX_SCATTERED_POINTS: usize = 200_000;

fn obj_barycentric(q: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> [f64; 3] {
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let u = ((b[1] - c[1]) * (q[0] - c[0]) + (c[0] - b[0]) * (q[1] - c[1])) / area;
    let v = ((c[1] - a[1]) * (q[0] - c[0]) + (a[0] - c[0]) * (q[1] - c[1])) / area;
    [u, v, 1. - u - v]
}

/// Map keys as text with their values (obj_map_text_entries).
pub(super) type ObjMapEntries = Vec<(String, Arc<Array>)>;

#[derive(Clone, Default)]
pub(super) struct ObjTable {
    entries: BTreeMap<u64, ObjEntry>,
    next: u64,
    sweep_at: usize,
    sweep_bytes_at: usize,
    bytes: usize,
    #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
    audio_entries: usize,
}
#[derive(Clone)]
struct ObjEntry {
    slot: Weak<Array>,
    deleted: bool,
    bytes: usize,
    state: ObjState,
}
#[derive(Clone)]
enum ObjState {
    /// Family-owned object state (ObjectState): delaunayTriangulation, the 2-D PDE
    /// objects, the image-family objects (registration, camera, viewers, video, ...)
    /// and the stats objects (distributions, regression and classifier models,
    /// cvpartition, econometric models, network, fuzzy inference systems).
    Ext(Box<dyn ObjectState>),
    Map(MapState),
    Parser(ParserState),
    Interpolant(InterpolantState),
    Parallel(super::parallel::ParObj),
    /// Import options (import_options/): value semantics, see obj_statement.
    Import(super::import_options::IoObject),
    /// java.security.MessageDigest (java_digest.rs): mutable handle semantics.
    Digest(super::java_digest::Hasher),
    /// timeseries (timeseries.rs): value semantics, see obj_statement.
    Timeseries(Arc<super::timeseries::Timeseries>),
}
/// `obj.name(rest...)` for a family object: a plain fn copied out of the state,
/// so the object-table borrow ends before it runs; it finds its state by id.
/// `Ok(None)` falls through to the generic object methods; `Ok(Some(v))` is
/// obj_method's result.
pub type ObjExtMethod =
    fn(&mut Engine, &Value, u64, &str, &[Value], &mut Execution) -> Result<Option<Option<Value>>>;
/// `obj.name... = value` for a live family object (after the deleted check).
pub type ObjExtAssign =
    fn(&mut Engine, u64, &str, &[PathStep], Array, &mut Execution) -> Result<()>;
/// `obj.name` or `obj.name(args)` handled whole by the family (obj_member).
pub type ObjExtMember =
    fn(&mut Engine, u64, &str, Option<&[Expr]>, &mut Execution) -> Result<Value>;
/// `isequal` of object `id` and object `other` when it needs the engine;
/// `Ok(None)` falls through (obj_equal).
pub type ObjExtEqual = fn(&mut Engine, u64, u64) -> Result<Option<bool>>;
/// Right side of a value-semantics property assignment.
pub enum ObjRhs<'a> {
    /// `root.path = expr` statement: not evaluated yet (obj_statement).
    Expr(&'a Expr),
    /// Value already evaluated (obj_assign_nested).
    Array(&'a Array),
}
/// Value-semantics `obj.path = rhs` on object `id`: the changed copy as a new
/// object; `Ok(None)` falls through (obj_statement, obj_assign_nested).
pub type ObjExtValueAssign =
    fn(&mut Engine, u64, &[PathStep], ObjRhs<'_>, &mut Execution) -> Result<Option<Value>>;
/// `obj(args)` handled by the family (obj_subsref).
pub type ObjExtSubsref = fn(&mut Engine, u64, &[Expr], &mut Execution) -> Result<Value>;
/// Multi-output `[y1, y2, ...] = obj(args)` handled by the family (obj_statement).
pub type ObjExtSubsrefOutputs =
    fn(&mut Engine, u64, &[Expr], usize, &mut Execution) -> Result<Vec<Value>>;
/// Multi-output `predict` / `kfoldPredict` (obj_predict_outputs); `Ok(None)`
/// falls through to the unsupported model type error.
pub type ObjExtPredict = fn(&mut Engine, &Value, u64, &str, &[Value]) -> Result<Option<Vec<Value>>>;
/// `obj{args}` brace indexing handled by the family (obj_brace).
pub type ObjExtBrace = fn(&mut Engine, u64, &[Expr], &mut Execution) -> Result<Value>;

/// State of a family-owned object (`ObjState::Ext`). One method per decision
/// the obj_* functions make; each default is what their fallback arm does, so a
/// family overrides only what it needs. Implemented on the exact type the
/// family stores (an `Arc` stays an `Arc`: clone cost and semantics unchanged).
pub trait ObjectState: std::any::Any + Send + Sync {
    /// `class(obj)` (obj_class_name).
    fn class_name(&self) -> &'static str;
    /// Bytes charged to the workspace (obj_state_bytes).
    fn bytes(&self) -> usize;
    /// `ObjState` is Clone: the same clone as the stored type.
    fn clone_box(&self) -> Box<dyn ObjectState>;
    fn as_any(&self) -> &dyn std::any::Any;
    /// For families that change their state in place (no user in this piece yet).
    #[allow(dead_code)]
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
    /// Arrays the collector traces inside the object (obj_children).
    fn push_children<'a>(&'a self, _pending: &mut Vec<&'a Array>) {}
    /// Function handles the collector traces through the nested-function table (obj_children).
    fn push_handles<'a>(&'a self, _pending: &mut Vec<&'a FunctionHandle>) {}
    /// `numel(obj)` (obj_size).
    fn numel(&self) -> f64 {
        1.
    }
    /// `size(obj)` rows and columns when not `[numel 1]` (obj_size_value, obj_size_outputs).
    fn dims(&self) -> Option<(usize, usize)> {
        None
    }
    /// `isequal` of two objects of one family; `None` falls through (obj_equal).
    fn equal(&self, _other: &dyn ObjectState) -> Option<bool> {
        None
    }
    /// `obj.name` (obj_property).
    fn property(&self, _e: &Engine, name: &str) -> Result<Value> {
        Err(format!(
            "No appropriate method, property, or field '{name}' for class '{}'.",
            self.class_name()
        ))
    }
    /// Names `obj.name` calls as methods; `None` uses the generic list (obj_member).
    fn methods(&self) -> Option<&'static [&'static str]> {
        None
    }
    /// Method calls (obj_method).
    fn method(&self) -> Option<ObjExtMethod> {
        None
    }
    /// What `obj(args)` indexes; `None` falls through (obj_subsref).
    fn index_source(&self) -> Option<Value> {
        None
    }
    /// Error for any property assignment, even on a deleted handle (obj_set_property).
    fn assign_rejected(&self, _name: &str) -> Option<String> {
        None
    }
    /// Property assignment after the deleted check (obj_set_property).
    fn assign(&self) -> Option<ObjExtAssign> {
        None
    }
    /// Display body (obj_body).
    fn body(&self, _e: &Engine) -> String {
        format!("  {}\n", self.class_name())
    }
    /// Class in `[1x1 class]` stand-ins when it is not `class_name` (obj_mask_label).
    fn mask_class(&self) -> Option<&'static str> {
        None
    }
    /// Value class without eq/ne: `==` raises for it (obj_equality).
    fn value_class(&self) -> Option<&'static str> {
        None
    }
    /// Noun in "concatenation is not supported by ..."; `None`: the class name (obj_eval).
    fn concat_noun(&self) -> Option<String> {
        None
    }
    /// `obj.name` / `obj.name(args)` handled whole by the family; `None` uses
    /// `methods` and `property` (obj_member).
    fn member(&self) -> Option<ObjExtMember> {
        None
    }
    /// `isequal` that needs the engine; checked after `equal` unless
    /// `equal_before_identity` is true (obj_equal).
    fn equal_engine(&self) -> Option<ObjExtEqual> {
        None
    }
    /// True when `equal_engine` must run before the `id == other` shortcut
    /// (e.g. NaN fields break reflexivity for `isequal(x, x)`).
    fn equal_before_identity(&self) -> bool {
        false
    }
    /// `obj(args)` handled by the family; `None` falls through to `index_source` (obj_subsref).
    fn subsref(&self) -> Option<ObjExtSubsref> {
        None
    }
    /// Multi-output `[y1, y2, ...] = obj(args)` (obj_statement).
    fn subsref_outputs(&self) -> Option<ObjExtSubsrefOutputs> {
        None
    }
    /// Multi-output `predict` / `kfoldPredict` (obj_predict_outputs).
    fn predict_outputs(&self) -> Option<ObjExtPredict> {
        None
    }
    /// True when `[a b]` / `[a; b]` matrix concatenation is allowed (obj_eval).
    fn allows_concat(&self) -> bool {
        false
    }
    /// Value-semantics `obj.path = rhs`; `None`: the generic in-place
    /// assignment (obj_statement, obj_assign_nested).
    fn value_assign(&self) -> Option<ObjExtValueAssign> {
        None
    }
    /// True when `obj(args) = rhs` routes through `value_assign` with a single
    /// `PathStep::Paren(args)` step (obj_statement).
    fn value_assign_indexed(&self) -> bool {
        false
    }
    /// True when no-output `set(obj, ...)` resolves an assignable root target (obj_statement).
    fn has_value_set(&self) -> bool {
        false
    }
    /// `obj{args}` brace indexing handled by the family (obj_brace).
    fn brace(&self) -> Option<ObjExtBrace> {
        None
    }
    /// True when a homogeneous multi-element array of this object type has
    /// array-level `class`/`isa`/`isobject`/`disp`/echo and scalar array
    /// indexing (`Simulink.SimulationOutput`, `Simulink.SimulationInput`).
    fn is_sim_array_element(&self) -> bool {
        false
    }
    /// True when this object represents logged simulation data for timeseries
    /// routing (`Simulink.SimulationData.*`).
    fn is_logged_data(&self) -> bool {
        false
    }
    /// True when method calls on this object skip the ND / string-class
    /// argument guards (`Simulink.ModelWorkspace`).
    fn skip_method_arg_guards(&self) -> bool {
        false
    }
    /// True when `inputParser`-only methods must raise `MATLAB:UndefinedFunction`
    /// instead of falling through to the `inputParser` fallback.
    fn rejects_parser_methods(&self) -> bool {
        false
    }
}
/// Object state stored behind an [`std::sync::Arc`], allowing family crates to
/// implement object behavior on their local `T` while `ObjState::Ext` holds
/// `Arc<T>` (preserving O(1) `Arc::clone` and `ext::<Arc<T>>()` downcasts).
pub trait SharedObjectState: std::any::Any + Send + Sync {
    fn class_name(&self) -> &'static str;
    fn bytes(&self) -> usize;
    fn push_children<'a>(&'a self, _pending: &mut Vec<&'a Array>) {}
    fn push_handles<'a>(&'a self, _pending: &mut Vec<&'a FunctionHandle>) {}
    fn numel(&self) -> f64 {
        1.
    }
    fn dims(&self) -> Option<(usize, usize)> {
        None
    }
    fn equal_shared(&self, _other: &Self) -> Option<bool> {
        None
    }
    fn property(&self, _e: &Engine, name: &str) -> Result<Value> {
        Err(format!(
            "No appropriate method, property, or field '{name}' for class '{}'.",
            self.class_name()
        ))
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        None
    }
    fn method(&self) -> Option<ObjExtMethod> {
        None
    }
    fn index_source(&self) -> Option<Value> {
        None
    }
    fn assign_rejected(&self, _name: &str) -> Option<String> {
        None
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        None
    }
    fn body(&self, _e: &Engine) -> String {
        format!("  {}\n", self.class_name())
    }
    fn mask_class(&self) -> Option<&'static str> {
        None
    }
    fn value_class(&self) -> Option<&'static str> {
        None
    }
    fn concat_noun(&self) -> Option<String> {
        None
    }
    fn member(&self) -> Option<ObjExtMember> {
        None
    }
    fn equal_engine(&self) -> Option<ObjExtEqual> {
        None
    }
    fn equal_before_identity(&self) -> bool {
        false
    }
    fn subsref(&self) -> Option<ObjExtSubsref> {
        None
    }
    fn subsref_outputs(&self) -> Option<ObjExtSubsrefOutputs> {
        None
    }
    fn predict_outputs(&self) -> Option<ObjExtPredict> {
        None
    }
    fn allows_concat(&self) -> bool {
        false
    }
    fn value_assign(&self) -> Option<ObjExtValueAssign> {
        None
    }
    fn value_assign_indexed(&self) -> bool {
        false
    }
    fn has_value_set(&self) -> bool {
        false
    }
    fn brace(&self) -> Option<ObjExtBrace> {
        None
    }
    fn is_sim_array_element(&self) -> bool {
        false
    }
    fn is_logged_data(&self) -> bool {
        false
    }
    fn skip_method_arg_guards(&self) -> bool {
        false
    }
    fn rejects_parser_methods(&self) -> bool {
        false
    }
}
impl<T: SharedObjectState> ObjectState for Arc<T> {
    fn class_name(&self) -> &'static str {
        (**self).class_name()
    }
    fn bytes(&self) -> usize {
        (**self).bytes()
    }
    fn clone_box(&self) -> Box<dyn ObjectState> {
        Box::new(Arc::clone(self))
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn push_children<'a>(&'a self, pending: &mut Vec<&'a Array>) {
        (**self).push_children(pending)
    }
    fn push_handles<'a>(&'a self, pending: &mut Vec<&'a FunctionHandle>) {
        (**self).push_handles(pending)
    }
    fn numel(&self) -> f64 {
        (**self).numel()
    }
    fn dims(&self) -> Option<(usize, usize)> {
        (**self).dims()
    }
    fn equal(&self, other: &dyn ObjectState) -> Option<bool> {
        let other = other.as_any().downcast_ref::<Self>()?;
        (**self).equal_shared(other)
    }
    fn property(&self, e: &Engine, name: &str) -> Result<Value> {
        (**self).property(e, name)
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        (**self).methods()
    }
    fn method(&self) -> Option<ObjExtMethod> {
        (**self).method()
    }
    fn index_source(&self) -> Option<Value> {
        (**self).index_source()
    }
    fn assign_rejected(&self, name: &str) -> Option<String> {
        (**self).assign_rejected(name)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        (**self).assign()
    }
    fn body(&self, e: &Engine) -> String {
        (**self).body(e)
    }
    fn mask_class(&self) -> Option<&'static str> {
        (**self).mask_class()
    }
    fn value_class(&self) -> Option<&'static str> {
        (**self).value_class()
    }
    fn concat_noun(&self) -> Option<String> {
        (**self).concat_noun()
    }
    fn member(&self) -> Option<ObjExtMember> {
        (**self).member()
    }
    fn equal_engine(&self) -> Option<ObjExtEqual> {
        (**self).equal_engine()
    }
    fn equal_before_identity(&self) -> bool {
        (**self).equal_before_identity()
    }
    fn subsref(&self) -> Option<ObjExtSubsref> {
        (**self).subsref()
    }
    fn subsref_outputs(&self) -> Option<ObjExtSubsrefOutputs> {
        (**self).subsref_outputs()
    }
    fn predict_outputs(&self) -> Option<ObjExtPredict> {
        (**self).predict_outputs()
    }
    fn allows_concat(&self) -> bool {
        (**self).allows_concat()
    }
    fn value_assign(&self) -> Option<ObjExtValueAssign> {
        (**self).value_assign()
    }
    fn value_assign_indexed(&self) -> bool {
        (**self).value_assign_indexed()
    }
    fn has_value_set(&self) -> bool {
        (**self).has_value_set()
    }
    fn brace(&self) -> Option<ObjExtBrace> {
        (**self).brace()
    }
    fn is_sim_array_element(&self) -> bool {
        (**self).is_sim_array_element()
    }
    fn is_logged_data(&self) -> bool {
        (**self).is_logged_data()
    }
    fn skip_method_arg_guards(&self) -> bool {
        (**self).skip_method_arg_guards()
    }
    fn rejects_parser_methods(&self) -> bool {
        (**self).rejects_parser_methods()
    }
}
impl Clone for Box<dyn ObjectState> {
    fn clone(&self) -> Self {
        (**self).clone_box()
    }
}
impl ObjState {
    fn ext<T: 'static>(&self) -> Option<&T> {
        match self {
            ObjState::Ext(s) => (**s).as_any().downcast_ref::<T>(),
            _ => None,
        }
    }
}
/// A new family object.
pub fn obj_new_ext(e: &mut Engine, s: Box<dyn ObjectState>) -> Result<Value> {
    e.obj_new(ObjState::Ext(s))
}
/// The `T` an evaluated argument holds, deleted or not.
pub fn obj_ext<'e, T: 'static>(e: &'e Engine, v: &Value) -> Option<&'e T> {
    let id = e.obj_value_id(v)?;
    e.objects.entries.get(&id)?.state.ext::<T>()
}
/// The `T` a live (not deleted) argument holds.
pub fn obj_ext_live<'e, T: 'static>(e: &'e Engine, v: &Value) -> Option<&'e T> {
    let id = e.obj_value_id(v)?;
    let entry = e.objects.entries.get(&id)?;
    if entry.deleted {
        return None;
    }
    entry.state.ext::<T>()
}
/// The `T` object `id` holds, deleted or not.
pub fn obj_ext_any<T: 'static>(e: &Engine, id: u64) -> Option<&T> {
    e.objects.entries.get(&id)?.state.ext::<T>()
}
/// The live `T` object `id` holds.
pub fn obj_ext_id<T: 'static>(e: &Engine, id: u64) -> Option<&T> {
    let entry = e.objects.entries.get(&id)?;
    if entry.deleted {
        return None;
    }
    entry.state.ext::<T>()
}
/// ID and deleted flag of a `T` object an argument refers to.
pub fn obj_ext_entry<T: 'static>(e: &Engine, v: &Value) -> Option<(u64, bool)> {
    let id = e.obj_value_id(v)?;
    let entry = &e.objects.entries[&id];
    entry.state.ext::<T>().map(|_| (id, entry.deleted))
}
/// ID and deleted flag of a `T` object a workspace variable holds.
pub fn obj_ext_var<T: 'static>(e: &Engine, name: &str) -> Option<(u64, bool)> {
    let (id, _) = e.obj_var(name)?;
    let entry = &e.objects.entries[&id];
    entry.state.ext::<T>().map(|_| (id, entry.deleted))
}
/// Change a copy of the `T` object `id` holds and store it, updating tracked
/// object bytes. `Ok(None)` when `id` holds no `T`.
pub fn obj_ext_update<T, F, R>(e: &mut Engine, id: u64, f: F) -> Result<Option<R>>
where
    T: ObjectState + Clone,
    F: FnOnce(&mut T) -> Result<R>,
{
    let Some(current) = e.objects.entries[&id].state.ext::<T>() else {
        return Ok(None);
    };
    let mut next = current.clone();
    let res = f(&mut next)?;
    let changed = ObjState::Ext(Box::new(next));
    let added = Engine::obj_state_bytes(&changed);
    let removed = e.objects.entries[&id].bytes;
    e.obj_check_bytes(removed, added)?;
    let entry = e.objects.entries.get_mut(&id).unwrap();
    entry.state = changed;
    entry.bytes = added;
    e.objects.bytes = e.objects.bytes - removed + added;
    Ok(Some(res))
}
/// Store `s` as the state of object `id`, updating tracked object bytes.
pub fn obj_ext_replace(e: &mut Engine, id: u64, s: Box<dyn ObjectState>) -> Result<()> {
    let changed = ObjState::Ext(s);
    let added = Engine::obj_state_bytes(&changed);
    let removed = e.objects.entries[&id].bytes;
    e.obj_check_bytes(removed, added)?;
    let entry = e.objects.entries.get_mut(&id).unwrap();
    entry.state = changed;
    entry.bytes = added;
    e.objects.bytes = e.objects.bytes - removed + added;
    Ok(())
}
/// Store `s` as the state of object `id`; tracked bytes stay as they are.
pub fn obj_ext_set(e: &mut Engine, id: u64, s: Box<dyn ObjectState>) {
    e.objects.entries.get_mut(&id).unwrap().state = ObjState::Ext(s);
}
/// Set the tracked bytes of object `id` (its state changed inside).
pub fn obj_ext_set_bytes(e: &mut Engine, id: u64, bytes: usize) {
    let entry = e.objects.entries.get_mut(&id).unwrap();
    e.objects.bytes = e.objects.bytes - entry.bytes + bytes;
    entry.bytes = bytes;
}
/// True when object `id` is deleted.
pub fn obj_ext_deleted(e: &Engine, id: u64) -> bool {
    e.objects.entries[&id].deleted
}
/// Invalidate object `id` (delete, close).
pub fn obj_ext_delete(e: &mut Engine, id: u64) {
    if let Some(entry) = e.objects.entries.get_mut(&id) {
        entry.deleted = true;
    }
}
/// Finds an existing live `T` object matching `pred` and returns a handle
/// struct pointing to the same shared slot.
pub fn obj_ext_find<T: 'static>(e: &Engine, pred: impl Fn(&T) -> bool) -> Result<Option<Value>> {
    for entry in e.objects.entries.values() {
        if !entry.deleted
            && entry.state.ext::<T>().is_some_and(&pred)
            && let Some(slot) = entry.slot.upgrade()
        {
            return Ok(Some(Value::Container(Array::Struct(
                StructArray::from_slots(1, 1, vec![TAG.into()], vec![slot], &e.cancel)?,
            ))));
        }
    }
    Ok(None)
}
/// Extracts all `T` states from a scalar or homogeneous array of `T` objects,
/// returning `(items, rows, cols)`.
pub fn obj_ext_array<T: Clone + 'static>(e: &Engine, v: &Value) -> Option<(Vec<T>, usize, usize)> {
    let Value::Container(Array::Struct(s)) = v else {
        return None;
    };
    if e.objects.entries.is_empty()
        || s.field_count() != 1
        || s.field_names()[0] != TAG
        || s.is_empty()
    {
        return None;
    }
    let items = (0..s.len())
        .map(|i| {
            let id = e.obj_slot_id(s.get(0, i).ok()?)?;
            e.objects.entries[&id].state.ext::<T>().cloned()
        })
        .collect::<Option<Vec<_>>>()?;
    Some((items, s.rows(), s.cols()))
}
/// True when `x` and `y` are handles to the same object id or to equal
/// `timeseries` objects.
pub fn obj_same_timeseries_or_id(e: &Engine, x: &Array, y: &Array) -> bool {
    match (e.obj_id(x), e.obj_id(y)) {
        (Some(i), Some(j)) => {
            i == j
                || matches!(
                    (&e.objects.entries[&i].state, &e.objects.entries[&j].state),
                    (ObjState::Timeseries(p), ObjState::Timeseries(q)) if p.same(q)
                )
        }
        _ => false,
    }
}
/// Fills empty gap slots in an object handle struct array created by indexed
/// assignment with freshly constructed placeholder objects.
pub fn obj_fill_handle_gaps(
    e: &mut Engine,
    updated: Array,
    mut make_placeholder: impl FnMut(&mut Engine) -> Result<Value>,
) -> Result<Array> {
    let Array::Struct(s) = updated else {
        return Ok(updated);
    };
    let mut slots = Vec::with_capacity(s.len());
    for i in 0..s.len() {
        let slot = s.get(0, i)?.clone();
        if e.obj_slot_id(&slot).is_some() {
            slots.push(slot);
        } else {
            let placeholder = make_placeholder(e)?;
            let Value::Container(Array::Struct(ps)) = placeholder else {
                unreachable!("objects are structs");
            };
            slots.push(ps.get(0, 0)?.clone());
        }
    }
    Ok(Array::Struct(StructArray::from_slots(
        s.rows(),
        s.cols(),
        vec![TAG.into()],
        slots,
        &e.cancel,
    )?))
}
/// One object (one item) or a rows-by-cols array of objects.
pub fn object_array(e: &Engine, objects: Vec<Value>, rows: usize, cols: usize) -> Result<Value> {
    if objects.len() == 1 {
        return Ok(objects.into_iter().next().unwrap());
    }
    let mut slots = Vec::with_capacity(objects.len());
    for o in &objects {
        let Value::Container(Array::Struct(s)) = o else {
            return Err("An array of objects needs objects.".into());
        };
        slots.push(s.get(0, 0)?.clone());
    }
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        rows,
        cols,
        vec![TAG.into()],
        slots,
        &e.cancel,
    )?)))
}
/// The timeseries a value holds, if it is one.
pub fn timeseries_value(e: &Engine, v: &Value) -> Option<Arc<super::timeseries::Timeseries>> {
    let id = e.obj_value_id(v)?;
    match &e.objects.entries[&id].state {
        ObjState::Timeseries(ts) => Some(ts.clone()),
        _ => None,
    }
}
/// True when `s` is an internal handle-wrapper struct (`MatRustHandle`).
pub fn is_handle_struct(s: &StructArray) -> bool {
    s.field_count() == 1 && s.field_names()[0] == TAG
}
/// Static object class name of `a` if it is a registered object or homogeneous
/// `SimulationOutput`/`SimulationInput` array.
pub fn obj_static_class(e: &Engine, a: &Array) -> Option<&'static str> {
    if let Some(id) = e.obj_id(a) {
        return Some(e.obj_class_name(id));
    }
    sim_array_info(e, a).map(|(c, ..)| c)
}
/// Class name and `(rows, cols)` when `a` is a multi-element homogeneous array
/// of `Simulink.SimulationOutput` or `Simulink.SimulationInput` objects.
fn sim_array_info(e: &Engine, a: &Array) -> Option<(&'static str, usize, usize)> {
    let Array::Struct(s) = a else {
        return None;
    };
    if e.objects.entries.is_empty()
        || s.len() <= 1
        || s.field_count() != 1
        || s.field_names()[0] != TAG
    {
        return None;
    }
    let first_id = e.obj_slot_id(s.get(0, 0).ok()?)?;
    if !matches!(
        &e.objects.entries[&first_id].state,
        ObjState::Ext(st) if st.is_sim_array_element()
    ) {
        return None;
    }
    let first_class = e.obj_class_name(first_id);
    for i in 1..s.len() {
        let id = e.obj_slot_id(s.get(0, i).ok()?)?;
        if e.obj_class_name(id) != first_class {
            return None;
        }
    }
    Some((first_class, s.rows(), s.cols()))
}
/// Display body for a multi-element `SimulationOutput` or `SimulationInput` array.
fn sim_array_body(class: &str, rows: usize, cols: usize) -> String {
    let short = class.rsplit('.').next().unwrap_or(class);
    format!("  {rows}\u{00d7}{cols} {short} array\n")
}
/// A new timeseries object.
pub fn timeseries_new(e: &mut Engine, ts: super::timeseries::Timeseries) -> Result<Value> {
    e.obj_new(ObjState::Timeseries(Arc::new(ts)))
}
/// True when `v` is a timeseries or a Simulink.SimulationData object.
pub(super) fn is_logged_data(e: &Engine, v: &Value) -> bool {
    !e.objects.entries.is_empty()
        && e.obj_value_id(v)
            .is_some_and(|id| match &e.objects.entries[&id].state {
                ObjState::Timeseries(_) => true,
                ObjState::Ext(s) => s.is_logged_data(),
                _ => false,
            })
}

#[derive(Clone)]
enum InterpolantState {
    Gridded(GriddedState),
    Scattered(ScatteredState),
}
#[derive(Clone)]
struct GriddedState {
    grids: Vec<Arc<Array>>,
    values: Arc<Array>,
    method: String,
    extrapolation: String,
}
#[derive(Clone)]
enum ScatteredPoints {
    D2(Vec<[f64; 2]>),
    D3 {
        points: Vec<[f64; 3]>,
        mesh: Option<Arc<super::sci_more::delaunay3::Delaunay3>>,
        kdtree: Arc<std::sync::OnceLock<super::sci_more::delaunay3::KdTree3>>,
    },
}

impl ScatteredPoints {
    fn len(&self) -> usize {
        match self {
            Self::D2(p) => p.len(),
            Self::D3 { points, .. } => points.len(),
        }
    }

    fn dim(&self) -> usize {
        match self {
            Self::D2(_) => 2,
            Self::D3 { .. } => 3,
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Self::D2(p) => p.len() * std::mem::size_of::<[f64; 2]>(),
            Self::D3 {
                points,
                mesh,
                kdtree,
            } => {
                points.len() * std::mem::size_of::<[f64; 3]>()
                    + mesh.as_ref().map_or(0, |m| m.bytes())
                    + kdtree.get().map_or(0, |k| k.bytes())
            }
        }
    }
}

#[derive(Clone)]
struct ScatteredState {
    points: ScatteredPoints,
    values: Arc<Array>,
    method: String,
    extrapolation: String,
}
#[derive(Clone)]
struct MapState {
    key: &'static str,
    value: &'static str,
    entries: BTreeMap<MapKey, (Arc<Array>, Arc<Array>)>,
}
/// Keys order as the reference lists them: UTF-16 code units, or numeric value.
#[derive(Clone, Debug)]
enum MapKey {
    Text(Vec<u16>),
    Number(f64),
    Integer(i128),
}
impl Ord for MapKey {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Integer(a), Self::Integer(b)) => a.cmp(b),
            (Self::Text(_), _) | (Self::Number(_), Self::Integer(_)) => Ordering::Less,
            (_, Self::Text(_)) | (Self::Integer(_), Self::Number(_)) => Ordering::Greater,
        }
    }
}
impl PartialOrd for MapKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for MapKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for MapKey {}

#[derive(Clone, Copy, PartialEq)]
enum ArgKind {
    Required,
    Optional,
    Parameter,
}
#[derive(Clone)]
struct ParserArg {
    name: String,
    kind: ArgKind,
    default: Option<Arc<Array>>,
    validator: Option<FunctionHandle>,
    priority: f64,
}
#[derive(Clone)]
struct ParserState {
    function_name: String,
    case_sensitive: bool,
    keep_unmatched: bool,
    partial_matching: bool,
    struct_expand: bool,
    /// Definition order.
    args: Vec<ParserArg>,
    /// Sorted by name, as Results shows them.
    results: Vec<(String, Arc<Array>)>,
    using_defaults: Vec<String>,
    unmatched: Vec<(String, Arc<Array>)>,
}
impl ParserState {
    fn new() -> Self {
        Self {
            function_name: String::new(),
            case_sensitive: false,
            keep_unmatched: false,
            partial_matching: true,
            struct_expand: true,
            args: Vec::new(),
            results: Vec::new(),
            using_defaults: Vec::new(),
            unmatched: Vec::new(),
        }
    }
}
/// A name-value argument resolved against the defined parameters.
enum ObjMatch {
    One(usize, Option<String>),
    Ambiguous(String),
}

/// The reference's order for Parameters and Results: case-insensitive, then exact.
fn obj_sort_key(name: &str) -> (String, String) {
    (name.to_ascii_lowercase(), name.to_owned())
}
pub fn obj_text(a: &Array) -> Option<String> {
    match a {
        Array::Character(c) if c.rows() <= 1 => Some(String::from_utf16_lossy(c.units())),
        Array::Str(s) if s.len() == 1 => s.data()[0].as_deref().map(str::to_owned),
        _ => None,
    }
}
/// Strings as map keys or options: one string is a character row, several are
/// a cell array of them. A missing string stays and matches no key type.
fn obj_string_keys(engine: &Engine, a: Array) -> Result<Array> {
    let Array::Str(texts) = &a else {
        return Ok(a);
    };
    let Some(rows) = texts
        .data()
        .iter()
        .map(|text| {
            text.as_ref()
                .map(|text| engine.obj_char(text).map(Arc::new))
        })
        .collect::<Option<Result<Vec<_>>>>()
        .transpose()?
    else {
        return Ok(a);
    };
    match rows.as_slice() {
        [one] => Ok(one.as_ref().clone()),
        _ => engine.obj_cell(texts.rows(), texts.cols(), rows),
    }
}
/// Numeric, logical or integer/single scalar class, if `a` is one.
fn obj_scalar_class(a: &Array) -> Option<&'static str> {
    match a {
        Array::Numeric(m) if m.len() == 1 => Some("double"),
        Array::Logical(m) if m.len() == 1 => Some("logical"),
        Array::Typed(t) if t.len() == 1 => Some(t.class().name()),
        _ => None,
    }
}
pub fn obj_scalar_real(a: &Array) -> Option<f64> {
    match a {
        Array::Numeric(m) if m.len() == 1 => Some(m.data()[0]),
        Array::Logical(m) if m.len() == 1 => Some(f64::from(m.data()[0])),
        Array::Typed(t) if t.len() == 1 => Some(t.real(0)),
        _ => None,
    }
}
fn obj_numeric(a: &Array) -> bool {
    matches!(a, Array::Numeric(_) | Array::Logical(_) | Array::Typed(_))
}
/// A validator result passes when it is a nonzero real or logical scalar.
fn obj_truthy(v: &Value) -> bool {
    match v {
        Value::Matrix(m) => m.len() == 1 && m.data()[0] != 0. && !m.data()[0].is_nan(),
        Value::Logical(m) => m.len() == 1 && m.data()[0] != 0,
        Value::Container(Array::Typed(t)) => t.len() == 1 && t.is_nonzero(0),
        _ => false,
    }
}
fn obj_operator(op: &Token) -> &'static str {
    match op {
        Token::Plus => "plus",
        Token::Minus => "minus",
        Token::Star => "mtimes",
        Token::DotStar => "times",
        Token::Slash => "mrdivide",
        Token::DotSlash => "rdivide",
        Token::DotBackslash => "ldivide",
        Token::Backslash => "mldivide",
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
        _ => "operator",
    }
}
fn obj_is_containers(e: &Expr) -> bool {
    matches!(e, Expr::Name(n) if n == "containers")
}
fn obj_is_dfilt(e: &Expr) -> bool {
    matches!(e, Expr::Name(n) if n == "dfilt")
}
/// The digitalFilter an evaluated argument refers to, if any.
pub(super) fn filter_value(
    e: &Engine,
    v: &Value,
) -> Option<Arc<super::digital_filter::DigitalFilter>> {
    obj_ext::<Arc<super::digital_filter::DigitalFilter>>(e, v).cloned()
}
/// The import-options object an evaluated argument refers to, if any.
pub fn import_value(e: &Engine, v: &Value) -> Option<super::import_options::IoObject> {
    let id = e.obj_value_id(v)?;
    match &e.objects.entries.get(&id)?.state {
        ObjState::Import(o) => Some(o.clone()),
        _ => None,
    }
}
/// A new import-options object.
pub(super) fn import_new(e: &mut Engine, o: super::import_options::IoObject) -> Result<Value> {
    e.obj_new(ObjState::Import(o))
}
/// Import-options objects as one object (one item) or a 1-by-N array of
/// object handles (a struct array whose elements are objects).
pub(super) fn import_array(
    e: &mut Engine,
    objects: Vec<super::import_options::IoObject>,
) -> Result<Value> {
    if objects.len() == 1 {
        return import_new(e, objects.into_iter().next().unwrap());
    }
    let mut slots = Vec::with_capacity(objects.len());
    for o in objects {
        let Value::Container(Array::Struct(s)) = e.obj_new(ObjState::Import(o))? else {
            unreachable!("objects are structs");
        };
        slots.push(s.get(0, 0)?.clone());
    }
    let n = slots.len();
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1,
        n,
        vec![TAG.into()],
        slots,
        &e.cancel,
    )?)))
}
/// The import-options objects of one object or of an array of them.
pub(super) fn import_values(e: &Engine, a: &Array) -> Option<Vec<super::import_options::IoObject>> {
    let Array::Struct(s) = a else { return None };
    if s.field_count() != 1 || s.field_names()[0] != TAG || s.is_empty() {
        return None;
    }
    (0..s.len())
        .map(|i| {
            let id = e.obj_slot_id(s.get(0, i).ok()?)?;
            match &e.objects.entries[&id].state {
                ObjState::Import(o) => Some(o.clone()),
                _ => None,
            }
        })
        .collect()
}
/// Live identity slot for a viewer2d or imageshow handle.
pub fn image_viewer_slot(e: &Engine, id: u64) -> Option<Arc<Array>> {
    e.objects.entries.get(&id)?.slot.upgrade()
}
/// Wrap one or more live viewer2d/imageshow identity slots as a column object array.
pub fn image_viewer_handle_array(e: &Engine, slots: Vec<Arc<Array>>) -> Result<Value> {
    let rows = slots.len();
    let s = StructArray::from_slots(rows, 1, vec![TAG.into()], slots, &e.cancel)?;
    Ok(Value::Container(Array::Struct(s)))
}
/// Invalidate a viewer2d or imageshow handle (delete, close).
pub fn image_viewer_delete(e: &mut Engine, id: u64) {
    if let Some(entry) = e.objects.entries.get_mut(&id) {
        entry.deleted = true;
    }
}

/// Plain structs can resemble handles; only live slot identity identifies an object.
pub(super) fn save_object_class(engine: &Engine, value: &Array) -> Option<&'static str> {
    let Array::Struct(st) = value else {
        return None;
    };
    if st.field_count() != 1 || st.field_names()[0] != TAG {
        return None;
    }
    (0..st.len()).find_map(|i| {
        let id = engine.obj_slot_id(st.get(0, i).ok()?)?;
        Some(engine.obj_class_name(id))
    })
}

#[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
pub(super) fn audio_receiver(engine: &Engine, value: &Value) -> bool {
    engine.obj_value_id(value).is_some_and(|id| {
        engine.objects.entries[&id]
            .state
            .ext::<audio::Handle>()
            .is_some()
    })
}

#[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
fn audio_replace(engine: &mut Engine, id: u64, handle: audio::Handle) -> Result<()> {
    let added = handle.bytes();
    let removed = engine.objects.entries[&id].bytes;
    if engine.workspace_bytes() - removed + added > engine.limits.memory_bytes {
        return Err(super::limits::workspace_error(&engine.limits));
    }
    engine.obj_check_bytes(removed, added)?;
    let entry = engine.objects.entries.get_mut(&id).unwrap();
    entry.state = ObjState::Ext(Box::new(handle));
    entry.bytes = added;
    engine.objects.bytes = engine.objects.bytes - removed + added;
    Ok(())
}

impl Engine {
    /// Any containers.Map or inputParser alive (cheap guard for object-only paths).
    pub fn obj_live(&self) -> bool {
        !self.objects.entries.is_empty()
    }
    /// class() of any value. Objects are stored as tagged structs, so the array
    /// alone cannot tell a containers.Map from a struct.
    pub fn value_class(&self, a: &Array) -> std::borrow::Cow<'static, str> {
        if let Some(id) = self.obj_id(a) {
            self.obj_class_name(id).into()
        } else if let Some((class, ..)) = sim_array_info(self, a) {
            class.into()
        } else {
            super::lang_more::lng_class(a)
        }
    }
    /// The class of every variable that is stored as a struct but is not one.
    pub fn object_classes(&self) -> BTreeMap<String, String> {
        self.container_variables
            .iter()
            .filter(|(name, a)| {
                matches!(a, Array::Struct(_)) && !super::sparse_fns::is_hidden_name(name)
            })
            .map(|(name, a)| (name.clone(), self.value_class(a).into_owned()))
            .filter(|(_, class)| class != "struct")
            .collect()
    }
    fn obj_id(&self, a: &Array) -> Option<u64> {
        let Array::Struct(s) = a else { return None };
        if s.len() != 1 || s.field_count() != 1 || s.field_names()[0] != TAG {
            return None;
        }
        self.obj_slot_id(s.get(0, 0).ok()?)
    }
    /// The live object whose identity slot is `slot`.
    fn obj_slot_id(&self, slot: &Arc<Array>) -> Option<u64> {
        let Array::Numeric(m) = slot.as_ref() else {
            return None;
        };
        let id = *m.data().first()? as u64;
        let entry = self.objects.entries.get(&id)?;
        (Weak::as_ptr(&entry.slot) == Arc::as_ptr(slot)).then_some(id)
    }
    pub(super) fn obj_value_id(&self, v: &Value) -> Option<u64> {
        match v {
            Value::Container(a) => self.obj_id(a),
            _ => None,
        }
    }
    fn obj_var(&self, name: &str) -> Option<(u64, Value)> {
        if self.objects.entries.is_empty() {
            return None;
        }
        let a = self.container_variables.get(name)?;
        self.obj_id(a).map(|id| (id, Value::Container(a.clone())))
    }
    fn obj_expr_var(&self, e: &Expr) -> Option<(u64, Value)> {
        match e {
            Expr::Name(n) => self.obj_var(n),
            _ => None,
        }
    }
    fn obj_is_map(&self, id: u64) -> bool {
        matches!(self.objects.entries[&id].state, ObjState::Map(_))
    }
    fn obj_is_interpolant(&self, id: u64) -> bool {
        matches!(self.objects.entries[&id].state, ObjState::Interpolant(_))
    }
    pub fn obj_class_name(&self, id: u64) -> &'static str {
        match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.class_name(),
            ObjState::Map(_) => MAP,
            ObjState::Parser(_) => PARSER,
            ObjState::Interpolant(InterpolantState::Gridded(_)) => GRIDDED,
            ObjState::Interpolant(InterpolantState::Scattered(_)) => SCATTERED,
            ObjState::Parallel(p) => p.class(),
            ObjState::Import(o) => o.class(),
            ObjState::Digest(_) => super::java_digest::CLASS,
            ObjState::Timeseries(_) => super::timeseries::CLASS,
        }
    }
    pub(super) fn par_new(&mut self, p: super::parallel::ParObj) -> Result<Value> {
        self.obj_new(ObjState::Parallel(p))
    }
    /// Ids of the parallel objects in `v`: one object or a struct array of them.
    pub(super) fn par_ids(&self, v: &Value) -> Option<Vec<u64>> {
        let Value::Container(Array::Struct(s)) = v else {
            return None;
        };
        if s.field_count() != 1 || s.field_names()[0] != TAG {
            return None;
        }
        (0..s.len())
            .map(|k| {
                let slot = s.get(0, k).ok()?;
                let Array::Numeric(m) = slot.as_ref() else {
                    return None;
                };
                let id = *m.data().first()? as u64;
                let entry = self.objects.entries.get(&id)?;
                (Weak::as_ptr(&entry.slot) == Arc::as_ptr(slot)
                    && matches!(entry.state, ObjState::Parallel(_)))
                .then_some(id)
            })
            .collect()
    }
    /// The parallel object `id` and whether it was deleted.
    pub(super) fn par_get(&self, id: u64) -> Option<(&super::parallel::ParObj, bool)> {
        let entry = self.objects.entries.get(&id)?;
        match &entry.state {
            ObjState::Parallel(p) => Some((p, entry.deleted)),
            _ => None,
        }
    }
    pub(super) fn par_set_read(&mut self, id: u64) {
        if let Some(ObjEntry {
            state: ObjState::Parallel(p),
            ..
        }) = self.objects.entries.get_mut(&id)
        {
            p.read = true;
        }
    }
    pub(super) fn filter_new(&mut self, f: super::digital_filter::DigitalFilter) -> Result<Value> {
        self.obj_new(ObjState::Ext(Box::new(Arc::new(f))))
    }
    /// The digitalFilter held in variable `name`, for multi-output calls like `[b,a] = tf(d)`.
    pub(super) fn filter_var(
        &self,
        name: &str,
    ) -> Option<Arc<super::digital_filter::DigitalFilter>> {
        let (id, _) = self.obj_var(name)?;
        self.objects.entries[&id]
            .state
            .ext::<Arc<super::digital_filter::DigitalFilter>>()
            .cloned()
    }
    pub(super) fn obj_predict_outputs(
        &mut self,
        name: &str,
        model: &Value,
        rest: &[Value],
    ) -> Result<Option<Vec<Value>>> {
        let Some(id) = self.obj_value_id(model) else {
            return Err(format!(
                "{name}: unsupported model type {}",
                self.obj_class(model)
            ));
        };
        if let Some(predict) = match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.predict_outputs(),
            _ => None,
        } && let Some(outputs) = predict(self, model, id, name, rest)?
        {
            return Ok(Some(outputs));
        }
        Err(format!(
            "{name}: unsupported model type {}",
            self.obj_class_name(id)
        ))
    }
    /// class() of any value, naming these objects.
    pub fn obj_class(&self, v: &Value) -> String {
        if let Some(id) = self.obj_value_id(v) {
            return self.obj_class_name(id).into();
        }
        if let Value::Container(a) = v
            && let Some((class, ..)) = sim_array_info(self, a)
        {
            return class.into();
        }
        match v {
            Value::Matrix(_) | Value::Complex(_) | Value::Void => "double".into(),
            Value::Logical(_) => "logical".into(),
            Value::Text(_) => "char".into(),
            Value::QuotedString(_) => "string".into(),
            Value::Container(a) => a.class().into(),
        }
    }
    /// Charge each retained object state once, independently of handle aliases.
    pub(super) fn obj_workspace_bytes(&self) -> usize {
        let bytes = self.objects.bytes + self.cls_handle_bytes() + self.nested.bytes;
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        let bytes = bytes + self.audio.bytes();
        bytes
    }
    /// Marks and sweeps these objects and the handle objects of user
    /// classes (classdef/handles.rs) together: either can hold the other.
    fn obj_collect(&mut self) {
        self.nested.sweep_unowned();
        (super::hooks::hooks().sweep_tiff_objects)(self);
        if self.objects.entries.is_empty()
            && !self.cls_handles_live()
            && self.nested.roots().next().is_none()
        {
            self.obj_reset_sweep_thresholds();
            return;
        }
        // Expression temporaries are Rust locals, not workspace roots. Do not
        // trace while an expression or a function invocation can own them
        // (evalin('base', ...) inside a function clears `arguments`).
        if self.evaluation_depth != 0
            || self.functions.arguments.is_some()
            || self.cls_in_function()
        {
            self.obj_collect_unowned();
            // Between two statements of a user function: handle-object
            // cycles made since it was entered (classdef/handles.rs).
            self.cls_collect_function_cycles();
            self.cls_reset_sweep_threshold();
            self.obj_reset_sweep_thresholds();
            return;
        }
        let mut marked = BTreeSet::new();
        let mut marked_handles = BTreeSet::new();
        let mut slots = BTreeSet::new();
        if !self.obj_mark(
            self.obj_workspace_roots().collect(),
            &mut marked,
            &mut marked_handles,
            &mut slots,
        ) {
            return; // Never sweep a partially marked graph.
        }
        let mut bytes = self.objects.bytes;
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        let mut audio_entries = self.objects.audio_entries;
        self.objects.entries.retain(|id, entry| {
            let keep = marked.contains(id);
            if !keep {
                bytes -= entry.bytes;
                #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
                if let Some(handle) = entry.state.ext::<audio::Handle>() {
                    handle.stop();
                    audio_entries -= 1;
                }
            }
            keep
        });
        self.objects.bytes = bytes;
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        {
            self.objects.audio_entries = audio_entries;
        }
        self.cls_retain_marked(&marked_handles);
        self.nested.retain_marked(&slots);
        self.obj_reset_sweep_thresholds();
    }
    /// Workspace roots of the shared mark phase: every workspace, globals,
    /// persistents, cleanup tasks, the class registry and the current pool.
    pub(super) fn obj_roots(&self) -> impl Iterator<Item = &Array> {
        self.obj_workspace_roots().chain(self.nested.roots())
    }

    fn obj_workspace_roots(&self) -> impl Iterator<Item = &Array> {
        self.container_variables
            .values()
            .chain(self.functions.lng.obj_roots())
            .chain(self.cls_roots())
            .chain(self.par.roots())
            .chain(self.ui.roots())
    }
    /// Mark phase shared by [`Self::obj_collect`] and the handle-cycle
    /// collection inside functions (classdef/handles.rs): adds every object
    /// and handle object reachable from `pending` to `marked` /
    /// `marked_handles` (entries already there count as traced). False when
    /// cancelled: the marks are then incomplete.
    pub(super) fn obj_mark<'a>(
        &'a self,
        mut pending: Vec<&'a Array>,
        marked: &mut BTreeSet<u64>,
        marked_handles: &mut BTreeSet<u64>,
        slots: &mut BTreeSet<usize>,
    ) -> bool {
        let mut arrays = BTreeSet::new();
        while let Some(a) = pending.pop() {
            if self.check_cancel().is_err() {
                return false;
            }
            if !matches!(
                a,
                Array::Cell(_) | Array::Struct(_) | Array::Handle(_) | Array::Table(_)
            ) {
                continue;
            }
            if !arrays.insert(a as *const Array as usize) {
                continue;
            }
            if let Some((id, storage)) = self.cls_mark(a) {
                if marked_handles.insert(id) {
                    pending.extend(storage);
                }
            } else if let Some(id) = self.obj_id(a) {
                if marked.insert(id) {
                    self.obj_children(id, &mut pending, slots);
                }
            } else {
                match a {
                    Array::Cell(c) => pending.extend(
                        (0..c.len())
                            .filter_map(|i| c.get_linear(i).ok())
                            .map(AsRef::as_ref),
                    ),
                    // A 1-by-N array of objects (import_array): mark each.
                    Array::Struct(s) if s.field_count() == 1 && s.field_names()[0] == TAG => {
                        for i in 0..s.slot_count() {
                            if let Some(id) = s.slot(i).ok().and_then(|x| self.obj_slot_id(x))
                                && marked.insert(id)
                            {
                                self.obj_children(id, &mut pending, slots);
                            }
                        }
                    }
                    Array::Struct(s) => pending.extend(
                        (0..s.slot_count())
                            .filter_map(|i| s.slot(i).ok())
                            .map(AsRef::as_ref),
                    ),
                    Array::Handle(h) => {
                        self.nested.mark_handle(h, slots, &mut pending);
                        if let Some((app, cb, _)) = h.app_callback_parts() {
                            pending.push(app);
                            self.nested.mark_handle(cb, slots, &mut pending);
                        }
                    }
                    Array::Table(t) => pending.extend(t.columns()),
                    _ => {}
                }
            }
        }
        true
    }
    /// What the mark phase traces inside object `id`.
    fn obj_children<'a>(
        &'a self,
        id: u64,
        pending: &mut Vec<&'a Array>,
        slots: &mut BTreeSet<usize>,
    ) {
        match &self.objects.entries[&id].state {
            ObjState::Parallel(p) => pending.extend(p.outputs.iter().map(AsRef::as_ref)),
            ObjState::Import(_) | ObjState::Digest(_) | ObjState::Timeseries(_) => {}
            ObjState::Ext(s) => {
                let mut handles = Vec::new();
                s.push_handles(&mut handles);
                for h in handles {
                    self.nested.mark_handle(h, slots, pending);
                }
                s.push_children(pending);
            }
            ObjState::Map(m) => {
                pending.extend(m.entries.values().map(|(_, v)| v.as_ref()));
            }
            ObjState::Parser(p) => {
                for arg in &p.args {
                    pending.extend(arg.default.as_deref());
                    if let Some(h) = &arg.validator {
                        self.nested.mark_handle(h, slots, pending);
                    }
                }
                pending.extend(
                    p.results
                        .iter()
                        .chain(&p.unmatched)
                        .map(|(_, a)| a.as_ref()),
                );
            }
            ObjState::Interpolant(InterpolantState::Gridded(g)) => {
                pending.extend(g.grids.iter().map(AsRef::as_ref));
                pending.push(g.values.as_ref());
            }
            ObjState::Interpolant(InterpolantState::Scattered(s)) => {
                pending.push(s.values.as_ref())
            }
        }
    }
    /// For the handle-cycle collection inside functions: every object still
    /// referenced anywhere counts as reachable (an expression of a caller may
    /// hold it), with its contents.
    pub(super) fn obj_mark_referenced<'a>(
        &'a self,
        marked: &mut BTreeSet<u64>,
        pending: &mut Vec<&'a Array>,
    ) {
        for (id, entry) in &self.objects.entries {
            if entry.slot.strong_count() > 0 && marked.insert(*id) {
                self.obj_children(*id, pending, &mut BTreeSet::new());
            }
        }
    }
    fn obj_reset_sweep_thresholds(&mut self) {
        self.objects.sweep_at = self.objects.entries.len().saturating_mul(2).max(1024);
        self.objects.sweep_bytes_at = self.objects.bytes.saturating_mul(2).max(64 * 1024 * 1024);
    }
    /// Only call where no active assignment or expression can own a temporary.
    pub(super) fn obj_collect_at_statement(&mut self, force: bool) {
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        if self.objects.audio_entries > 0 {
            self.obj_collect_unowned_audio();
        }
        if force
            || self.objects.entries.len() >= self.objects.sweep_at.max(1024)
            || self.objects.bytes >= self.objects.sweep_bytes_at.max(64 * 1024 * 1024)
            || self.cls_sweep_due()
            || self.nested.sweep_due()
                && self.evaluation_depth == 0
                && self.functions.arguments.is_none()
        {
            self.obj_collect();
        }
    }
    #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
    fn obj_collect_unowned_audio(&mut self) {
        let mut bytes = self.objects.bytes;
        let mut audio_entries = self.objects.audio_entries;
        let mut maybe_cycle = false;
        self.objects.entries.retain(|_, e| {
            if let Some(handle) = e.state.ext::<audio::Handle>() {
                if e.slot.strong_count() == 0 {
                    handle.stop();
                    bytes -= e.bytes;
                    audio_entries -= 1;
                    return false;
                }
                if handle.active()
                    && matches!(
                        handle.user.as_ref(),
                        Array::Cell(_) | Array::Struct(_) | Array::Handle(_)
                    )
                {
                    maybe_cycle = true;
                }
            }
            true
        });
        self.objects.bytes = bytes;
        self.objects.audio_entries = audio_entries;
        if maybe_cycle {
            self.obj_collect();
        }
    }
    pub(super) fn obj_collect_unowned(&mut self) {
        self.nested.sweep_unowned();
        (super::hooks::hooks().sweep_tiff_objects)(self);
        self.cls_sweep_unowned();
        let mut bytes = self.objects.bytes;
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        let mut audio_entries = self.objects.audio_entries;
        self.objects.entries.retain(|_, e| {
            let keep = e.slot.strong_count() > 0;
            if !keep {
                bytes -= e.bytes;
                #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
                if let Some(handle) = e.state.ext::<audio::Handle>() {
                    handle.stop();
                    audio_entries -= 1;
                }
            }
            keep
        });
        self.objects.bytes = bytes;
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        {
            self.objects.audio_entries = audio_entries;
        }
    }
    fn obj_check_bytes(&mut self, removed: usize, added: usize) -> Result<()> {
        let limit = super::limits::memory_bytes(&self.limits);
        let projected = |engine: &Self| {
            engine
                .workspace_bytes()
                .checked_sub(removed)
                .and_then(|n| n.checked_add(added))
                .ok_or("Workspace byte accounting overflow")
        };
        if projected(self)? > limit {
            // Weak ownership remains safe even when Rust locals hold handles.
            self.obj_collect_unowned();
            if projected(self)? > limit {
                return Err(super::limits::workspace_error(&self.limits));
            }
        }
        Ok(())
    }
    fn obj_state_bytes(state: &ObjState) -> usize {
        match state {
            ObjState::Ext(s) => s.bytes(),
            ObjState::Parallel(p) => {
                64 + p.outputs.iter().map(|a| a.retained_bytes()).sum::<usize>()
            }
            ObjState::Import(o) => o.bytes(),
            ObjState::Digest(h) => h.bytes(),
            ObjState::Timeseries(ts) => ts.bytes(),
            ObjState::Map(m) => m
                .entries
                .iter()
                .map(|(k, (a, v))| Self::obj_entry_bytes(k, a, v))
                .sum(),
            ObjState::Parser(p) => {
                p.function_name.len()
                    + p.using_defaults.iter().map(String::len).sum::<usize>()
                    + p.args
                        .iter()
                        .map(|a| {
                            a.name.len()
                                + a.default.as_ref().map_or(0, |v| v.retained_bytes())
                                + a.validator.as_ref().map_or(0, FunctionHandle::bytes)
                        })
                        .sum::<usize>()
                    + Self::obj_result_bytes(&p.results)
                    + Self::obj_result_bytes(&p.unmatched)
            }
            ObjState::Interpolant(InterpolantState::Gridded(g)) => {
                g.grids.iter().map(|a| a.retained_bytes()).sum::<usize>()
                    + g.values.retained_bytes()
                    + g.method.len()
                    + g.extrapolation.len()
            }
            ObjState::Interpolant(InterpolantState::Scattered(s)) => {
                s.points.bytes()
                    + s.values.retained_bytes()
                    + s.method.len()
                    + s.extrapolation.len()
            }
        }
    }
    fn obj_entry_bytes(key: &MapKey, a: &Array, v: &Array) -> usize {
        a.retained_bytes()
            + v.retained_bytes()
            + match key {
                MapKey::Text(t) => t.len() * 2,
                _ => 0,
            }
    }
    fn obj_result_bytes(values: &[(String, Arc<Array>)]) -> usize {
        values
            .iter()
            .map(|(n, v)| n.len() + v.retained_bytes())
            .sum()
    }
    fn obj_new(&mut self, state: ObjState) -> Result<Value> {
        let bytes = Self::obj_state_bytes(&state);
        self.obj_check_bytes(0, bytes)?;
        if self.objects.entries.len() >= MAX_OBJECTS {
            self.obj_collect_unowned();
        }
        let table = &mut self.objects;
        if table.entries.len() >= MAX_OBJECTS {
            return Err(format!("At most {MAX_OBJECTS} handle objects can exist"));
        }
        table.next += 1;
        let id = table.next;
        let slot = Arc::new(Array::Numeric(Matrix::scalar(id as f64)));
        let object =
            StructArray::from_slots(1, 1, vec![TAG.into()], vec![slot.clone()], &self.cancel)?;
        self.objects.bytes += bytes;
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        if state.ext::<audio::Handle>().is_some() {
            self.objects.audio_entries += 1;
        }
        self.objects.entries.insert(
            id,
            ObjEntry {
                slot: Arc::downgrade(&slot),
                deleted: false,
                bytes,
                state,
            },
        );
        Ok(Value::Container(Array::Struct(object)))
    }
    /// Raise `message`, remembering the getReport header: None reports the
    /// calling function from the stack, Some(None) the message alone.
    fn obj_fail(&mut self, message: String, id: &str, header: Option<Option<String>>) -> String {
        let message = self.raise(message, id.to_owned());
        self.raised.as_mut().unwrap().object_report = header;
        self.raised.as_mut().unwrap().object_error = true;
        message
    }
    fn obj_warn(&mut self, id: &str, message: &str, out: &mut Execution) -> Result<()> {
        let args = [id, "%s", message].map(|s| Value::Text(s.into())).to_vec();
        self.call("warning", args, out).map(drop)
    }
    fn obj_char(&self, text: &str) -> Result<Array> {
        Ok(Array::Character(CharacterRow::from_text(
            text,
            &self.cancel,
        )?))
    }
    fn obj_cell(&self, rows: usize, cols: usize, items: Vec<Arc<Array>>) -> Result<Array> {
        Ok(Array::Cell(CellArray::from_shared(
            rows,
            cols,
            items,
            &self.cancel,
        )?))
    }
    pub fn obj_names(&self, names: &[String]) -> Result<Array> {
        let items = names
            .iter()
            .map(|n| self.obj_char(n).map(Arc::new))
            .collect::<Result<Vec<_>>>()?;
        self.obj_cell(1, items.len(), items)
    }
    fn obj_struct(&self, fields: &[(String, Arc<Array>)]) -> Result<Array> {
        let names = fields.iter().map(|(n, _)| n.clone()).collect();
        let slots = fields.iter().map(|(_, v)| v.clone()).collect();
        Ok(Array::Struct(StructArray::from_slots(
            1,
            1,
            names,
            slots,
            &self.cancel,
        )?))
    }
    pub fn obj_undefined(&self, name: &str, v: Option<&Value>) -> String {
        match v {
            None => FEW.into(),
            Some(v) => format!(
                "Undefined function '{name}' for input arguments of type '{}'.",
                self.obj_class(v)
            ),
        }
    }

    /// Builtin calls: constructors, getReport with options, and every call
    /// whose first argument is one of these objects. None leaves the call to
    /// the other builtins.
    pub fn obj_call(
        &mut self,
        name: &str,
        args: &[Value],
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        match name {
            "sound" | "soundsc" => {
                return audio::sound(self, args, name == "soundsc", out).map(Some);
            }
            "audioplayer" | "audiorecorder" => {
                let handle = if name == "audioplayer" {
                    audio::Handle::player(self, args)?
                } else {
                    audio::Handle::recorder(self, args)?
                };
                return self.obj_new(ObjState::Ext(Box::new(handle))).map(Some);
            }
            _ if args.first().is_some_and(|v| audio_receiver(self, v)) => {
                return self.obj_method(
                    &args[0],
                    self.obj_value_id(&args[0]).unwrap(),
                    name,
                    &args[1..],
                    out,
                );
            }
            _ => {}
        }
        #[cfg(not(all(feature = "audio", not(target_arch = "wasm32"))))]
        if let Some(value) = audio::call(self, name, args, out)? {
            return Ok(Some(value));
        }
        if let Some(id) = args.first().and_then(|v| self.obj_value_id(v))
            && let Some(method) = match &self.objects.entries[&id].state {
                ObjState::Ext(s)
                    if s.skip_method_arg_guards()
                        && s.methods().is_some_and(|m| m.contains(&name)) =>
                {
                    s.method()
                }
                _ => None,
            }
        {
            return Ok(method(self, &args[0], id, name, &args[1..], out)?.flatten());
        }
        if name != "writeVideo" {
            super::nd::guard(name, args)?;
        }
        if !matches!(name, "VideoWriter" | "writeVideo") {
            super::string_class::guard(name, args)?;
        }
        if matches!(name, "triangulation" | "delaunayTriangulation") {
            return super::sci_more::delaunay_object_new(self, name, args, out).map(Some);
        }
        if let Some(value) = (super::hooks::hooks().obj_call_constructors)(self, name, args, out)? {
            return Ok(Some(value));
        }
        match name {
            GRIDDED => return self.obj_gridded_new(args).map(Some),
            SCATTERED => return self.obj_scattered_new(args).map(Some),
            "inputParser" => {
                if !args.is_empty() {
                    return Err(MANY.into());
                }
                return self.obj_new(ObjState::Parser(ParserState::new())).map(Some);
            }
            "getReport"
                if args.len() > 1
                    && matches!(args.first(),
                Some(Value::Container(Array::Struct(s))) if s.field_index(OBJ_REPORT_HEADER).is_some()) =>
            {
                return self.obj_report(args).map(Some);
            }
            _ => {}
        }
        let first = args.first().and_then(|v| self.obj_value_id(v));
        if let Some(id) = first {
            return self.obj_method(&args[0], id, name, &args[1..], out);
        }
        if let Some(Value::Container(a)) = args.first()
            && let Some((class, rows, cols)) = sim_array_info(self, a)
        {
            let rest = &args[1..];
            let logical = |b: bool| -> Result<Option<Value>> {
                Ok(Some(Value::Logical(LogicalMatrix::scalar(b))))
            };
            match name {
                "class" if rest.is_empty() => return Ok(Some(Value::Text(class.into()))),
                "isa" => {
                    let [kind] = rest else {
                        return Err(if rest.is_empty() { FEW } else { MANY }.into());
                    };
                    let kind = kind.clone().array(&self.cancel)?;
                    let kind = obj_text(&kind).unwrap_or_default();
                    return logical(kind == class);
                }
                "isobject" if rest.is_empty() => return logical(true),
                "isstruct" | "iscell" | "isnumeric" | "ischar" | "islogical" | "isfloat"
                    if rest.is_empty() =>
                {
                    return logical(false);
                }
                "disp" | "display" if rest.is_empty() => {
                    self.emit(out, sim_array_body(class, rows, cols))?;
                    return Ok(Some(Value::Void));
                }
                _ => {}
            }
        }
        if matches!(
            name,
            "keys"
                | "values"
                | "isKey"
                | "remove"
                | "addRequired"
                | "addOptional"
                | "addParameter"
                | "addParamValue"
                | "parse"
        ) {
            return Err(self.raise(
                self.obj_undefined(name, args.first()),
                "MATLAB:UndefinedFunction".into(),
            ));
        }
        if self.objects.entries.is_empty() || !args.iter().any(|v| self.obj_value_id(v).is_some()) {
            return Ok(None);
        }
        match name {
            "isequal" => Ok(Some(Value::Logical(LogicalMatrix::scalar(false)))),
            "eq" | "ne" => Ok(Some(Value::Logical(LogicalMatrix::scalar(name == "ne")))),
            _ => Ok(None),
        }
    }
    /// `name(object, rest...)`, for builtins and for `object.name(rest...)`.
    fn obj_method(
        &mut self,
        this: &Value,
        id: u64,
        name: &str,
        rest: &[Value],
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        self.check_cancel()?;
        if let Some(method) = match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.method(),
            _ => None,
        } && let Some(value) = method(self, this, id, name, rest, out)?
        {
            return Ok(value);
        }
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        if let Some(handle) = self.objects.entries[&id].state.ext::<audio::Handle>()
            && (matches!(
                name,
                "properties" | "fieldnames" | "get" | "set" | "getplayer" | "delete"
            ) || (audio::Handle::methods(handle).contains(&name)
                && !matches!(name, "disp" | "isvalid")))
        {
            if self.objects.entries[&id].deleted {
                return Err(PARSER_DELETED.into());
            }
            let mut handle = handle.clone();
            let value = match (name, rest) {
                ("properties" | "fieldnames", []) => {
                    let names: Vec<_> = handle.properties().iter().map(|&n| n.to_owned()).collect();
                    self.obj_names(&names)?.into()
                }
                ("get", []) => {
                    let fields = handle
                        .properties()
                        .iter()
                        .map(|&n| {
                            let value = handle.property(n)?.array(&self.cancel)?;
                            Ok((n.to_owned(), Arc::new(value)))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    self.obj_struct(&fields)?.into()
                }
                ("get", [property]) => handle.property(&audio::text(self, property)?)?,
                ("set", pairs) if !pairs.is_empty() && pairs.len().is_multiple_of(2) => {
                    for [property, value] in pairs.as_chunks::<2>().0 {
                        audio::Handle::assign(
                            &mut handle,
                            self,
                            &audio::text(self, property)?,
                            value.clone(),
                        )?;
                    }
                    audio_replace(self, id, handle)?;
                    Value::Void
                }
                ("getplayer", []) if handle.class() == "audiorecorder" => {
                    let player = handle.getplayer(self)?;
                    self.obj_new(ObjState::Ext(Box::new(player)))?
                }
                ("delete", []) => {
                    handle.stop();
                    self.objects.entries.get_mut(&id).unwrap().deleted = true;
                    Value::Void
                }
                ("record" | "recordblocking", _) => {
                    let result = handle.operate(self, name, rest, out);
                    // A cancelled or failed blocking capture may still retain samples.
                    let entry = self.objects.entries.get_mut(&id).unwrap();
                    let bytes = handle.bytes();
                    self.objects.bytes = self.objects.bytes - entry.bytes + bytes;
                    entry.bytes = bytes;
                    entry.state = ObjState::Ext(Box::new(handle));
                    result?
                }
                _ => handle.operate(self, name, rest, out)?,
            };
            return Ok(Some(value));
        }
        if let ObjState::Timeseries(ts) = &self.objects.entries[&id].state {
            let ts = ts.clone();
            if let Some(value) = super::timeseries::method(self, &ts, name, rest, out)? {
                return Ok(Some(value));
            }
        }
        // The inputParser methods at the end of this function are not theirs.
        if PARSER_ONLY.contains(&name)
            && match &self.objects.entries[&id].state {
                ObjState::Timeseries(_) => true,
                ObjState::Ext(s) => s.rejects_parser_methods(),
                _ => false,
            }
        {
            return Err(self.raise(
                self.obj_undefined(name, Some(this)),
                "MATLAB:UndefinedFunction".into(),
            ));
        }
        if let ObjState::Import(o) = &self.objects.entries[&id].state {
            let o = o.clone();
            if let Some(v) = super::import_options::method(self, &o, name, rest, out)? {
                return Ok(Some(v));
            }
        }
        if matches!(name, "predict" | "kfoldPredict") {
            return Err(format!(
                "{name}: unsupported model type {}",
                self.obj_class_name(id)
            ));
        }
        if let Some(f) = self.objects.entries[&id]
            .state
            .ext::<Arc<super::digital_filter::DigitalFilter>>()
        {
            let f = f.clone();
            if super::digital_filter::FILTER_FUNCTIONS.contains(&name) {
                let (callee, args) = super::digital_filter::route(&f, name, rest)?;
                let handle = crate::FunctionHandle::named(callee);
                let mut v = self.call_handle(&handle, args, 1, None, out)?;
                return Ok(Some(if v.is_empty() {
                    Value::Void
                } else {
                    v.remove(0)
                }));
            }
            match name {
                "isfir" => {
                    if !rest.is_empty() {
                        return Err("isfir: too many input arguments".into());
                    }
                    return Ok(Some(Value::Logical(LogicalMatrix::scalar(
                        super::digital_filter::is_fir(&f),
                    ))));
                }
                "tf" if rest.is_empty() => {
                    return Ok(Some(Value::Matrix(crate::Matrix::from_column_vec(
                        1,
                        f.b.len(),
                        f.b.clone(),
                    )?)));
                }
                "filtord" | "order" if rest.is_empty() => {
                    return Ok(Some(Value::Matrix(crate::Matrix::scalar(f.order as f64))));
                }
                "isa" => {
                    let [kind] = rest else {
                        return Err("isa: expected one class name".into());
                    };
                    let kind = self.text_value(kind.clone())?;
                    return Ok(Some(Value::Logical(LogicalMatrix::scalar(
                        kind == "digitalFilter",
                    ))));
                }
                "properties" | "fieldnames" => {
                    return Ok(Some(self.obj_names(&f.property_names())?.into()));
                }
                "class" | "isobject" | "isstruct" | "iscell" | "isnumeric" | "ischar"
                | "islogical" | "isfloat" | "isequal" | "disp" | "display" | "length" | "size"
                | "isempty" | "numel" | "ndims" => {}
                _ => return Err(format!("{name}: unsupported operation on digitalFilter")),
            }
        }
        let class = self.obj_class_name(id);
        let is_map = self.obj_is_map(id);
        let deleted = self.objects.entries[&id].deleted;
        let logical = |b: bool| -> Result<Option<Value>> {
            Ok(Some(Value::Logical(LogicalMatrix::scalar(b))))
        };
        match name {
            "class" => return Ok(Some(Value::Text(class.into()))),
            "isa" => {
                let [kind] = rest else {
                    return Err(if rest.is_empty() { FEW } else { MANY }.into());
                };
                let kind = kind.clone().array(&self.cancel)?;
                let kind = obj_text(&kind).unwrap_or_default();
                return logical(kind == class || kind == "handle");
            }
            "isobject" => return logical(true),
            "isvalid" => return logical(!deleted),
            "isstruct" | "iscell" | "isnumeric" | "ischar" | "islogical" | "isfloat" => {
                return logical(false);
            }
            "delete" => {
                if !rest.is_empty() {
                    return Err(MANY.into());
                }
                self.objects.entries.get_mut(&id).unwrap().deleted = true;
                return Ok(Some(Value::Void));
            }
            "eq" | "ne" => {
                let [other] = rest else {
                    return Err(if rest.is_empty() { FEW } else { MANY }.into());
                };
                let same = self.obj_value_id(other) == Some(id);
                return logical(same == (name == "eq"));
            }
            "isequal" => {
                if rest.is_empty() {
                    return Err(FEW.into());
                }
                for other in rest {
                    if !self.obj_equal(id, other)? {
                        return logical(false);
                    }
                }
                return logical(true);
            }
            "disp" | "display" => {
                let text = self.obj_body(id);
                self.emit(out, text)?;
                return Ok(Some(Value::Void));
            }
            "plus" | "minus" | "times" | "mtimes" | "rdivide" | "ldivide" | "mrdivide"
            | "mldivide" | "power" | "mpower" | "uminus" | "uplus" | "lt" | "gt" | "le" | "ge"
            | "and" | "or" | "not" | "horzcat" | "vertcat" | "struct2cell" | "rmfield"
            | "setfield" | "getfield" | "cell2mat" | "sum" | "abs" => {
                return Err(self.raise(
                    self.obj_undefined(name, Some(this)),
                    "MATLAB:UndefinedFunction".into(),
                ));
            }
            _ => {}
        }
        if self.obj_is_interpolant(id) {
            return self.obj_interpolant_method(this, id, name, rest, out);
        }
        let (own, other): (&[&str], &[&str]) = if is_map {
            (&MAP_ONLY, &PARSER_ONLY)
        } else {
            (&PARSER_ONLY, &MAP_ONLY)
        };
        if other.contains(&name) {
            return Err(self.raise(
                self.obj_undefined(name, Some(this)),
                "MATLAB:UndefinedFunction".into(),
            ));
        }
        let common = matches!(
            name,
            "fieldnames" | "properties" | "length" | "size" | "isempty" | "numel" | "ndims"
        );
        if !own.contains(&name) && !common {
            return Ok(None);
        }
        if deleted && name != "numel" && name != "ndims" {
            return Err(if is_map { MAP_DELETED } else { PARSER_DELETED }.into());
        }
        let rest = rest
            .iter()
            .map(|v| v.clone().array(&self.cancel))
            .collect::<Result<Vec<_>>>()?;
        let count = self.obj_size(id);
        match name {
            "fieldnames" | "properties" => {
                let names: Vec<String> = if is_map {
                    ["Count", "KeyType", "ValueType"].map(String::from).to_vec()
                } else {
                    PARSER_PROPERTIES.map(String::from).to_vec()
                };
                let items = names
                    .iter()
                    .map(|n| self.obj_char(n).map(Arc::new))
                    .collect::<Result<Vec<_>>>()?;
                return self.obj_cell(items.len(), 1, items).map(|a| Some(a.into()));
            }
            "length" => {
                return Ok(Some(if is_map && count != 0. {
                    Array::Typed(TypedArray::scalar_int(NumericClass::Uint64, count as i128)).into()
                } else {
                    Value::Matrix(Matrix::scalar(count))
                }));
            }
            "numel" => return Ok(Some(Value::Matrix(Matrix::scalar(1.)))),
            "ndims" => return Ok(Some(Value::Matrix(Matrix::scalar(2.)))),
            "isempty" => return logical(is_map && count == 0.),
            "size" => return self.obj_size_value(id, &rest).map(Some),
            _ => {}
        }
        if is_map {
            self.obj_map_method(this, id, name, &rest, out).map(Some)
        } else {
            self.obj_parser_method(id, name, &rest, out).map(Some)
        }
    }
    pub fn obj_equal(&mut self, id: u64, other: &Value) -> Result<bool> {
        let Some(other) = self.obj_value_id(other) else {
            return Ok(false);
        };
        if let (ObjState::Timeseries(a), ObjState::Timeseries(b)) = (
            &self.objects.entries[&id].state,
            &self.objects.entries[&other].state,
        ) {
            return Ok(a.same(b));
        }
        if let Some(equal) = match &self.objects.entries[&id].state {
            ObjState::Ext(s) if s.equal_before_identity() => s.equal_engine(),
            _ => None,
        } && let Some(same) = equal(self, id, other)?
        {
            return Ok(same);
        }
        if other == id {
            return Ok(true);
        }
        if let (ObjState::Ext(a), ObjState::Ext(b)) = (
            &self.objects.entries[&id].state,
            &self.objects.entries[&other].state,
        ) && let Some(same) = a.equal(&**b)
        {
            return Ok(same);
        }
        if let Some(equal) = match &self.objects.entries[&id].state {
            ObjState::Ext(s) if !s.equal_before_identity() => s.equal_engine(),
            _ => None,
        } && let Some(same) = equal(self, id, other)?
        {
            return Ok(same);
        }
        let (ObjState::Map(a), ObjState::Map(b)) = (
            &self.objects.entries[&id].state,
            &self.objects.entries[&other].state,
        ) else {
            return Ok(false);
        };
        if a.key != b.key || a.value != b.value || a.entries.len() != b.entries.len() {
            return Ok(false);
        }
        let pairs: Vec<_> = a
            .entries
            .iter()
            .zip(&b.entries)
            .map(|((ka, (_, va)), (kb, (_, vb)))| (ka == kb, va.clone(), vb.clone()))
            .collect();
        for (same_key, va, vb) in pairs {
            self.check_cancel()?;
            let equal = self.isequal_call(&[
                Value::from(va.as_ref().clone()),
                Value::from(vb.as_ref().clone()),
            ])?;
            if !same_key || !matches!(equal, Value::Logical(m) if m.data() == [1]) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `[a, b, ...] = size(object)`: only size has several outputs here.
    fn obj_size(&self, id: u64) -> f64 {
        match &self.objects.entries[&id].state {
            ObjState::Map(m) => m.entries.len() as f64,
            ObjState::Ext(s) => s.numel(),
            ObjState::Parser(_)
            | ObjState::Interpolant(_)
            | ObjState::Parallel(_)
            | ObjState::Import(_)
            | ObjState::Digest(_)
            | ObjState::Timeseries(_) => 1.,
        }
    }
    fn obj_count(&self, id: u64) -> Result<f64> {
        let entry = &self.objects.entries[&id];
        if entry.deleted {
            return Err(MAP_DELETED.into());
        }
        Ok(self.obj_size(id))
    }

    // ----- containers.Map -----

    /// Keys as text (numeric keys in shortest round-trip form) and values of a
    /// live containers.Map, in key order; None when `v` is not a map. Used by
    /// jsonencode (src/engine/readers.rs).
    pub fn obj_map_text_entries(&self, v: &Value) -> Option<Result<ObjMapEntries>> {
        let id = self.obj_value_id(v)?;
        if !self.obj_is_map(id) {
            return None;
        }
        if self.objects.entries[&id].deleted {
            return Some(Err(MAP_DELETED.into()));
        }
        let entries = self
            .obj_map(id)
            .entries
            .iter()
            .map(|(key, (_, value))| {
                let text = match key {
                    MapKey::Text(units) => String::from_utf16_lossy(units),
                    MapKey::Number(n) => format!("{n}"),
                    MapKey::Integer(i) => i.to_string(),
                };
                (text, value.clone())
            })
            .collect();
        Some(Ok(entries))
    }

    fn obj_map(&self, id: u64) -> &MapState {
        match &self.objects.entries[&id].state {
            ObjState::Map(m) => m,
            _ => unreachable!("map state"),
        }
    }
    fn obj_map_mut(&mut self, id: u64) -> &mut MapState {
        match &mut self.objects.entries.get_mut(&id).unwrap().state {
            ObjState::Map(m) => m,
            _ => unreachable!("map state"),
        }
    }
    /// The stored key for `a` in a map of `key_type`; None if the type differs.
    fn obj_key(&self, key_type: &str, a: &Array) -> Result<Option<(MapKey, Array)>> {
        if key_type == "char" {
            return Ok(match obj_string_keys(self, a.clone())? {
                Array::Character(c) if c.rows() <= 1 => {
                    Some((MapKey::Text(c.units().to_vec()), Array::Character(c)))
                }
                _ => None,
            });
        }
        let Some(v) = obj_scalar_real(a) else {
            return Ok(None);
        };
        if v.is_nan() {
            return Err("NaN-valued key is not allowed for this container.".into());
        }
        let (number, array) = match NumericClass::parse(key_type) {
            None => (v, Array::Numeric(Matrix::scalar(v))),
            Some(NumericClass::Single) => {
                let s = f64::from(v as f32);
                (s, TypedArray::scalar_real(NumericClass::Single, s).into())
            }
            Some(class) => {
                let i = match a {
                    Array::Typed(t) if t.is_integer() => class.saturate(t.int(0)),
                    _ => class.from_f64(v),
                };
                return Ok(Some((
                    MapKey::Integer(i),
                    TypedArray::scalar_int(class, i).into(),
                )));
            }
        };
        Ok(Some((MapKey::Number(number + 0.), array)))
    }
    fn obj_map_new(&mut self, args: Vec<Value>, out: &mut Execution) -> Result<Value> {
        let mut args = args
            .into_iter()
            .map(|v| v.array(&self.cancel))
            .collect::<Result<Vec<_>>>()?;
        for (at, arg) in args.iter_mut().enumerate() {
            // The second input is the values, unless the first is an option.
            if at != 1 {
                *arg = obj_string_keys(self, arg.clone())?;
            }
        }
        let mut state = MapState {
            key: "char",
            value: "any",
            entries: BTreeMap::new(),
        };
        if args.len() % 2 == 1 {
            return Err(self.raise(
                "Incorrect number of inputs specified.".into(),
                "MATLAB:Containers:Map:IncorrectNumberInputs".into(),
            ));
        }
        let option = |a: &Array| {
            obj_text(a).is_some_and(|t| {
                ["KeyType", "ValueType", "UniformValues"]
                    .iter()
                    .any(|o| o.eq_ignore_ascii_case(&t))
            })
        };
        let options = args.len() >= 4 && option(&args[0]);
        let pairs = if options || args.is_empty() {
            &args[..]
        } else {
            &args[2..]
        };
        let mut uniform = None;
        for pair in pairs.chunks(2) {
            let Some(name) = obj_text(&pair[0]) else {
                return Err("Parameter names must be character vectors.".into());
            };
            let value = obj_text(&obj_string_keys(self, pair[1].clone())?);
            match name.to_ascii_lowercase().as_str() {
                "keytype" if options => {
                    let value = value.unwrap_or_default();
                    let Some(key) = KEY_TYPES.iter().find(|k| **k == value).copied() else {
                        return Err(self.raise(
                            format!("Unsupported KeyType '{value}' specified.  See documentation for valid key types."),
                            "MATLAB:Containers:Map:KeyUnsupportedType".into(),
                        ));
                    };
                    state.key = key;
                }
                "valuetype" if options => {
                    let value = value.unwrap_or_default();
                    let Some(kind) = VALUE_TYPES.iter().find(|k| **k == value).copied() else {
                        return Err(self.raise(
                            format!("Unsupported ValueType '{value}' specified.  See documentation for valid value types."),
                            "MATLAB:Containers:Map:ValueUnsupportedType".into(),
                        ));
                    };
                    state.value = kind;
                }
                "uniformvalues" => {
                    let Some(flag) = obj_scalar_real(&pair[1]) else {
                        return Err("'UniformValues' must be a logical scalar.".into());
                    };
                    uniform = Some(flag != 0.);
                }
                _ => self.obj_warn(
                    "MATLAB:Containers:Map:UnknownParameter",
                    &format!("Unknown parameter name {name} will be ignored.  Check documentation for list of known parameters."),
                    out,
                )?,
            }
        }
        if !options && !args.is_empty() {
            self.obj_map_fill(&mut state, &args[0], &args[1], uniform)?;
        }
        self.obj_new(ObjState::Map(state))
    }
    /// Keys and values of the constructor's `containers.Map(keys, values)`.
    fn obj_map_fill(
        &mut self,
        state: &mut MapState,
        keys: &Array,
        values: &Array,
        uniform: Option<bool>,
    ) -> Result<()> {
        self.check_cancel()?;
        let element_count = |a: &Array| match a {
            Array::Cell(c) => c.len(),
            Array::Numeric(m) => m.len(),
            Array::Logical(m) => m.len(),
            Array::Typed(t) => t.len(),
            _ => 1,
        };
        if element_count(keys) > MAX_KEYS {
            return Err(format!("containers.Map holds at most {MAX_KEYS} keys"));
        }
        let elements = |a: &Array| -> Result<Vec<Array>> {
            self.check_cancel()?;
            let mut result = Vec::with_capacity(element_count(a));
            for i in 0..element_count(a) {
                if i % 1024 == 0 {
                    #[cfg(test)]
                    tests::obj_expansion_checkpoint(i, &self.cancel);
                    self.check_cancel()?;
                }
                result.push(match a {
                    Array::Cell(c) => c.get_linear(i)?.as_ref().clone(),
                    Array::Numeric(m) => Array::Numeric(Matrix::scalar(m.data()[i])),
                    Array::Logical(m) => Array::Logical(LogicalMatrix::scalar(m.data()[i] != 0)),
                    Array::Typed(t) => Array::Typed(t.select(1, 1, &[i])?),
                    other => other.clone(),
                });
            }
            Ok(result)
        };
        let key_class = |a: &Array| match a {
            Array::Character(_) => Some("char"),
            Array::Logical(_) => Some("double"),
            a => obj_scalar_class(a),
        };
        let (key_type, key_list) = match keys {
            Array::Cell(c) => {
                if c.is_empty() {
                    return Err(self.raise(
                        "Empty keys are not allowed in this container.".into(),
                        "MATLAB:Containers:Map:EmptyKey".into(),
                    ));
                }
                let list = elements(keys)?
                    .into_iter()
                    .map(|key| obj_string_keys(self, key))
                    .collect::<Result<Vec<_>>>()?;
                let class = key_class(&list[0]);
                if list.iter().any(|k| key_class(k) != class) {
                    return Err(self.raise(
                        "The specified keys must all be of the same data type.".into(),
                        "MATLAB:Containers:Map:KeyTypeMismatch".into(),
                    ));
                }
                (class, list)
            }
            Array::Character(_) => (Some("char"), vec![keys.clone()]),
            a if obj_numeric(a) => {
                if a.rows() * a.cols() == 0 {
                    return Err(self.raise(
                        "When keys are specified, values must also be specified.".into(),
                        "MATLAB:Containers:Map:NoValues".into(),
                    ));
                }
                let list = elements(a)?;
                (key_class(&list[0]), list)
            }
            _ => (None, Vec::new()),
        };
        let Some(key_type) = key_type else {
            return Err(self.raise(KEY_TYPE.into(), MISMATCH_ID.into()));
        };
        let Some(key_type) = KEY_TYPES.iter().find(|k| **k == key_type).copied() else {
            return Err(self.raise(
                format!("Unsupported KeyType '{key_type}' specified.  See documentation for valid key types."),
                "MATLAB:Containers:Map:KeyUnsupportedType".into(),
            ));
        };
        let value_count = match values {
            Array::Cell(_) => element_count(values),
            v if key_list.len() == 1 || !obj_numeric(v) => 1,
            v => element_count(v),
        };
        if value_count != key_list.len() {
            return Err(self.raise(
                "The number of keys and values must be the same.".into(),
                "MATLAB:Containers:Map:NumberKeysValuesMismatch".into(),
            ));
        }
        let value_list = match values {
            Array::Cell(_) => elements(values)?,
            v if key_list.len() == 1 || !obj_numeric(v) => vec![v.clone()],
            v => elements(v)?,
        };
        let chars = value_list.iter().all(|v| matches!(v, Array::Character(_)));
        let class = obj_scalar_class(&value_list[0]);
        let inferred = if chars {
            "char"
        } else if class.is_some() && value_list.iter().all(|v| obj_scalar_class(v) == class) {
            VALUE_TYPES
                .iter()
                .find(|t| Some(**t) == class)
                .copied()
                .unwrap_or("any")
        } else {
            "any"
        };
        state.value = match uniform {
            Some(false) => "any",
            Some(true) if inferred == "any" => {
                return Err(self.raise(
                    "When 'UniformValues' is true, values must be all character arrays or all scalars of matching type.".into(),
                    "MATLAB:Containers:Map:NonUniformValues".into(),
                ));
            }
            _ => inferred,
        };
        state.key = key_type;
        for (i, (k, v)) in key_list.iter().zip(value_list).enumerate() {
            if i % 1024 == 0 {
                self.check_cancel()?;
            }
            let (key, array) = self.obj_key(key_type, k)?.ok_or(KEY_TYPE)?;
            state.entries.insert(key, (Arc::new(array), Arc::new(v)));
        }
        Ok(())
    }
    fn obj_map_method(
        &mut self,
        this: &Value,
        id: u64,
        name: &str,
        rest: &[Array],
        out: &mut Execution,
    ) -> Result<Value> {
        let signature = || {
            format!("No method '{name}' with matching signature found for class 'containers.Map'.")
        };
        let count = self.obj_map(id).entries.len();
        let rest = rest
            .iter()
            .map(|key| obj_string_keys(self, key.clone()))
            .collect::<Result<Vec<_>>>()?;
        let rest = rest.as_slice();
        match name {
            "keys" | "values" if rest.is_empty() => {
                let map = self.obj_map(id);
                let items = map
                    .entries
                    .values()
                    .map(|(k, v)| if name == "keys" { k.clone() } else { v.clone() })
                    .collect();
                self.obj_cell(1, count, items).map(Value::from)
            }
            "keys" => Err(signature()),
            "values" => {
                if rest.len() > 1 {
                    return Err(signature());
                }
                let Array::Cell(c) = &rest[0] else {
                    return Err(
                        "Invalid input for argument 2 (keySet):\nValue must be 'cell'.".into(),
                    );
                };
                let mut items = Vec::with_capacity(c.len());
                for i in 0..c.len() {
                    if i % 1024 == 0 {
                        self.check_cancel()?;
                    }
                    let key = c.get_linear(i)?.clone();
                    items.push(self.obj_lookup(id, &key)?);
                }
                self.obj_cell(c.rows(), c.cols(), items).map(Value::from)
            }
            "isKey" => {
                let [key] = rest else {
                    return Err(signature());
                };
                let key_type = self.obj_map(id).key;
                let found = |k: &Array| -> Result<u8> {
                    // A key of another type, or a non-scalar number, is absent.
                    let key = self.obj_key(key_type, k).unwrap_or(None);
                    Ok(u8::from(key.is_some_and(|(key, _)| {
                        self.obj_map(id).entries.contains_key(&key)
                    })))
                };
                let (rows, cols, data) = match key {
                    Array::Cell(c) => {
                        let mut data = Vec::with_capacity(c.len());
                        for i in 0..c.len() {
                            data.push(found(c.get_linear(i)?)?);
                        }
                        (c.rows(), c.cols(), data)
                    }
                    k => (1, 1, vec![found(k)?]),
                };
                Ok(Value::Logical(LogicalMatrix::from_column_vec(
                    rows,
                    cols,
                    data,
                    &self.cancel,
                )?))
            }
            "remove" => {
                let [key] = rest else {
                    return Err(if rest.is_empty() {
                        FEW.into()
                    } else {
                        signature()
                    });
                };
                let list = match key {
                    Array::Cell(c) => (0..c.len())
                        .map(|i| c.get_linear(i).map(|a| a.as_ref().clone()))
                        .collect::<Result<Vec<_>>>()?,
                    k => vec![k.clone()],
                };
                let key_type = self.obj_map(id).key;
                let mut missing = false;
                let mut found = Vec::new();
                for k in &list {
                    self.check_cancel()?;
                    match self.obj_key(key_type, k).unwrap_or(None) {
                        Some((key, _)) if self.obj_map(id).entries.contains_key(&key) => {
                            found.push(key);
                        }
                        _ => missing = true,
                    }
                }
                if missing {
                    self.obj_warn(NO_KEY_ID, NO_KEY, out)?;
                }
                let mut removed = 0;
                let map = self.obj_map_mut(id);
                for key in found {
                    if let Some((a, v)) = map.entries.remove(&key) {
                        removed += Self::obj_entry_bytes(&key, &a, &v);
                    }
                }
                self.objects.entries.get_mut(&id).unwrap().bytes -= removed;
                self.objects.bytes -= removed;
                Ok(this.clone())
            }
            _ => Err(signature()),
        }
    }
    fn obj_size_value(&self, id: u64, rest: &[Array]) -> Result<Value> {
        let (rows, cols) = match &self.objects.entries[&id].state {
            ObjState::Ext(s) if s.dims().is_some() => {
                let (rows, cols) = s.dims().unwrap_or_default();
                (rows as f64, cols as f64)
            }
            _ => (self.obj_size(id), 1.),
        };
        match rest {
            [] => Ok(Value::Matrix(Matrix::from_column_vec(
                1,
                2,
                vec![rows, cols],
            )?)),
            [dim] => {
                let d = obj_scalar_real(dim)
                    .filter(|d| *d >= 1. && d.fract() == 0.)
                    .ok_or("Dimension argument must be a positive integer scalar within indexing range.")?;
                Ok(Value::Matrix(Matrix::scalar(match d {
                    1. => rows,
                    2. => cols,
                    _ => 1.,
                })))
            }
            _ => Err(MANY.into()),
        }
    }
    /// `object(key)`: the value stored under key.
    fn obj_lookup(&mut self, id: u64, key: &Array) -> Result<Arc<Array>> {
        let key_type = self.obj_map(id).key;
        let header = Some(Some(SUBSREF.to_owned()));
        let Some((key, _)) = self.obj_key(key_type, key)? else {
            return Err(self.obj_fail(KEY_TYPE.into(), MISMATCH_ID, header));
        };
        match self.obj_map(id).entries.get(&key) {
            Some((_, v)) => Ok(v.clone()),
            None => Err(self.obj_fail(NO_KEY.into(), NO_KEY_ID, header)),
        }
    }
    fn obj_subsref(&mut self, id: u64, args: &[Expr], out: &mut Execution) -> Result<Value> {
        if self.objects.entries[&id].deleted {
            return Err(if self.obj_is_map(id) {
                MAP_DELETED
            } else {
                PARSER_DELETED
            }
            .into());
        }
        if let Some(subsref) = match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.subsref(),
            _ => None,
        } {
            return subsref(self, id, args, out);
        }
        if let ObjState::Ext(s) = &self.objects.entries[&id].state
            && let Some(source) = s.index_source()
        {
            return self.index_value(source, args, out);
        }
        if self.obj_is_interpolant(id) {
            let values = self.function_arguments(args, None, out)?;
            return self.obj_interpolant_value(id, &values);
        }
        if matches!(
            &self.objects.entries[&id].state,
            ObjState::Ext(s) if s.is_sim_array_element()
        ) {
            let slot = self.objects.entries[&id]
                .slot
                .upgrade()
                .ok_or("Object handle is no longer valid.")?;
            let one = Array::Struct(StructArray::from_slots(
                1,
                1,
                vec![TAG.into()],
                vec![slot],
                &self.cancel,
            )?);
            return self.index_container(&one, args, false, out);
        }
        if !self.obj_is_map(id) {
            return Err(format!(
                "Array indexing of a {} is not supported",
                self.obj_class_name(id)
            ));
        }
        let values = self.function_arguments(args, None, out)?;
        let [key] = values.as_slice() else {
            return Err("Only one-dimensional indexing is supported.".into());
        };
        let key = key.clone().array(&self.cancel)?;
        let value = self.obj_lookup(id, &key)?;
        Ok(Value::from(value.as_ref().clone()))
    }
    /// `object(key) = value`.
    fn obj_assign_key(
        &mut self,
        id: u64,
        args: &[Expr],
        rhs: &Expr,
        out: &mut Execution,
    ) -> Result<()> {
        if !self.obj_is_map(id) {
            return Err(format!(
                "Indexed assignment into a {} is not supported",
                self.obj_class_name(id)
            ));
        }
        let value = self.eval(rhs, None, out)?;
        if matches!(value, Value::Void) {
            return Err("This command does not return a value".into());
        }
        let value = value.array(&self.cancel)?;
        self.obj_assign_key_value(id, args, value, out)
    }
    fn obj_assign_key_value(
        &mut self,
        id: u64,
        args: &[Expr],
        value: Array,
        out: &mut Execution,
    ) -> Result<()> {
        let keys = self.function_arguments(args, None, out)?;
        if self.objects.entries[&id].deleted {
            return Err(MAP_DELETED.into());
        }
        let [key] = keys.as_slice() else {
            return Err("Only one-dimensional indexing is supported.".into());
        };
        let key = key.clone().array(&self.cancel)?;
        let (key_type, value_type) = {
            let map = self.obj_map(id);
            (map.key, map.value)
        };
        let header = Some(Some("containers.Map/subsasgn".to_owned()));
        let Some((key, key_array)) = self.obj_key(key_type, &key)? else {
            return Err(self.obj_fail(KEY_TYPE.into(), MISMATCH_ID, header));
        };
        let value = match value_type {
            "any" => value,
            "char" if matches!(value, Array::Character(_)) => value,
            "char" => return Err(self.obj_fail(VALUE_TYPE.into(), MISMATCH_ID, header)),
            kind => {
                if obj_scalar_class(&value).is_none() {
                    return Err(self.obj_fail(VALUE_TYPE.into(), MISMATCH_ID, header));
                }
                self.call(kind, vec![Value::from(value)], out)?
                    .array(&self.cancel)?
            }
        };
        let added = Self::obj_entry_bytes(&key, &key_array, &value);
        let removed = self
            .obj_map(id)
            .entries
            .get(&key)
            .map_or(0, |(a, v)| Self::obj_entry_bytes(&key, a, v));
        self.obj_check_bytes(removed, added)?;
        let map = self.obj_map_mut(id);
        if map.entries.len() >= MAX_KEYS && !map.entries.contains_key(&key) {
            return Err(format!("containers.Map holds at most {MAX_KEYS} keys"));
        }
        map.entries
            .insert(key, (Arc::new(key_array), Arc::new(value)));
        self.objects.entries.get_mut(&id).unwrap().bytes += added;
        self.objects.bytes += added;
        self.objects.entries.get_mut(&id).unwrap().bytes -= removed;
        self.objects.bytes -= removed;
        Ok(())
    }

    // ----- interpolation handle objects -----

    fn obj_real_vector(a: &Array, who: &str) -> Result<Vec<f64>> {
        match a {
            Array::Numeric(m) if m.rows() == 1 || m.cols() == 1 => {
                if m.len() < 2 || m.data().iter().any(|v| !v.is_finite()) {
                    Err(format!(
                        "{who}: grid vectors must contain at least two finite values"
                    ))
                } else {
                    Ok(m.data().to_vec())
                }
            }
            _ => Err(format!("{who}: grid vectors must be real double vectors")),
        }
    }
    fn obj_method_name(a: &Array, who: &str, allowed: &[&str]) -> Result<String> {
        let Some(name) = obj_text(a) else {
            return Err(format!("{who}: method must be character text"));
        };
        let name = name.to_ascii_lowercase();
        if allowed.contains(&name.as_str()) {
            Ok(name)
        } else {
            Err(format!("{who}: unsupported interpolation method '{name}'"))
        }
    }
    fn obj_gridded_new(&mut self, args: &[Value]) -> Result<Value> {
        if !(2..=5).contains(&args.len()) {
            return Err("griddedInterpolant: expected grid vectors, values, and optional method/extrapolation".into());
        }
        let arrays = args
            .iter()
            .map(|v| v.clone().array(&self.cancel))
            .collect::<Result<Vec<_>>>()?;
        let mut first_text = arrays.len();
        for (i, a) in arrays.iter().enumerate() {
            if obj_text(a).is_some() {
                first_text = i;
                break;
            }
        }
        let (grid_args, options) = arrays.split_at(first_text);
        if grid_args.len() < 2 {
            return Err("griddedInterpolant: values are required".into());
        }
        let values = Arc::new(grid_args.last().unwrap().clone());
        let grids: Vec<Arc<Array>> = if grid_args.len() == 2 {
            if let Array::Cell(c) = &grid_args[0] {
                if c.len() != 2 {
                    return Err(
                        "griddedInterpolant: GridVectors cell must contain one or two vectors"
                            .into(),
                    );
                }
                (0..c.len())
                    .map(|i| Ok(c.get_linear(i)?.clone()))
                    .collect::<Result<_>>()?
            } else {
                vec![Arc::new(grid_args[0].clone())]
            }
        } else if grid_args.len() == 3 {
            vec![
                Arc::new(grid_args[0].clone()),
                Arc::new(grid_args[1].clone()),
            ]
        } else {
            return Err("griddedInterpolant supports one or two dimensions".into());
        };
        if grids.len() == 1 {
            let x = Self::obj_real_vector(&grids[0], GRIDDED)?;
            let Array::Numeric(v) = values.as_ref() else {
                return Err("griddedInterpolant: Values must be a real double array".into());
            };
            if v.len() != x.len() {
                return Err(
                    "griddedInterpolant: grid vector and Values must have matching length".into(),
                );
            }
        } else {
            let x = Self::obj_real_vector(&grids[0], GRIDDED)?;
            let y = Self::obj_real_vector(&grids[1], GRIDDED)?;
            let Array::Numeric(v) = values.as_ref() else {
                return Err("griddedInterpolant: Values must be a real double array".into());
            };
            if v.rows() != x.len() || v.cols() != y.len() {
                return Err("griddedInterpolant: Values must have ndgrid dimensions length(x1)-by-length(x2)".into());
            }
        }
        if options.len() > 2 {
            return Err("Too many input arguments.".into());
        }
        let method = options
            .first()
            .map(|a| {
                Self::obj_method_name(
                    a,
                    GRIDDED,
                    &["linear", "nearest", "pchip", "spline", "makima"],
                )
            })
            .transpose()?
            .unwrap_or_else(|| "linear".into());
        if grids.len() == 2 && !matches!(method.as_str(), "linear" | "nearest") {
            return Err(
                "griddedInterpolant: 2-D supports only 'linear' and 'nearest' methods".into(),
            );
        }
        let extrapolation = options
            .get(1)
            .map(|a| Self::obj_method_name(a, GRIDDED, &["linear", "nearest", "none"]))
            .transpose()?
            .unwrap_or_else(|| method.clone());
        self.obj_new(ObjState::Interpolant(InterpolantState::Gridded(
            GriddedState {
                grids,
                values,
                method,
                extrapolation,
            },
        )))
    }
    fn obj_scattered_new(&mut self, args: &[Value]) -> Result<Value> {
        if !(2..=6).contains(&args.len()) {
            return Err(
                "scatteredInterpolant: expected (P, values), (x, y, values), or (x, y, z, values), and optional method/extrapolation"
                    .into(),
            );
        }
        let arrays = args
            .iter()
            .map(|v| v.clone().array(&self.cancel))
            .collect::<Result<Vec<_>>>()?;
        let is_text = |a: &Array| matches!(a, Array::Character(_));
        let num_args = arrays.iter().take_while(|a| !is_text(a)).count();
        let text_args = &arrays[num_args..];
        if text_args.len() > 2 {
            return Err("Too many input arguments.".into());
        }
        let (points, val_idx) = match num_args {
            2 => {
                let Array::Numeric(p) = &arrays[0] else {
                    return Err("scatteredInterpolant: Points must be a real double matrix".into());
                };
                if !matches!(p.cols(), 2 | 3) {
                    return Err(
                        "scatteredInterpolant: Points must have two or three columns".into(),
                    );
                }
                let n = p.rows();
                if n > MAX_SCATTERED_POINTS {
                    return Err(format!(
                        "scatteredInterpolant supports up to {} points",
                        MAX_SCATTERED_POINTS
                    ));
                }
                if p.cols() == 2 {
                    if n < 3 {
                        return Err("scatteredInterpolant: at least three points are required for 2-D interpolation".into());
                    }
                    let pts: Vec<[f64; 2]> = (0..n).map(|i| [p.get(i, 0), p.get(i, 1)]).collect();
                    (ScatteredPoints::D2(pts), 1)
                } else {
                    if n < 4 {
                        return Err("scatteredInterpolant: at least four points are required for 3-D interpolation".into());
                    }
                    let pts: Vec<[f64; 3]> = (0..n)
                        .map(|i| [p.get(i, 0), p.get(i, 1), p.get(i, 2)])
                        .collect();
                    let mesh = self.sc2_triangulate3(&pts)?.map(Arc::new);
                    (
                        ScatteredPoints::D3 {
                            points: pts,
                            mesh,
                            kdtree: Arc::new(std::sync::OnceLock::new()),
                        },
                        1,
                    )
                }
            }
            3 => {
                let x = Self::obj_real_vector(&arrays[0], SCATTERED)?;
                let y = Self::obj_real_vector(&arrays[1], SCATTERED)?;
                if x.len() != y.len() || x.len() < 3 {
                    return Err("scatteredInterpolant: x, y, and values must be equal-length vectors with at least three points".into());
                }
                if x.len() > MAX_SCATTERED_POINTS {
                    return Err(format!(
                        "scatteredInterpolant supports up to {} points",
                        MAX_SCATTERED_POINTS
                    ));
                }
                let pts: Vec<[f64; 2]> = x.into_iter().zip(y).map(|(a, b)| [a, b]).collect();
                (ScatteredPoints::D2(pts), 2)
            }
            4 => {
                let x = Self::obj_real_vector(&arrays[0], SCATTERED)?;
                let y = Self::obj_real_vector(&arrays[1], SCATTERED)?;
                let z = Self::obj_real_vector(&arrays[2], SCATTERED)?;
                if x.len() != y.len() || x.len() != z.len() || x.len() < 4 {
                    return Err("scatteredInterpolant: x, y, z, and values must be equal-length vectors with at least four points".into());
                }
                if x.len() > MAX_SCATTERED_POINTS {
                    return Err(format!(
                        "scatteredInterpolant supports up to {} points",
                        MAX_SCATTERED_POINTS
                    ));
                }
                let pts: Vec<[f64; 3]> = (0..x.len()).map(|i| [x[i], y[i], z[i]]).collect();
                let mesh = self.sc2_triangulate3(&pts)?.map(Arc::new);
                (
                    ScatteredPoints::D3 {
                        points: pts,
                        mesh,
                        kdtree: Arc::new(std::sync::OnceLock::new()),
                    },
                    3,
                )
            }
            _ => {
                return Err(
                    "scatteredInterpolant: expected (P, values), (x, y, values), or (x, y, z, values), and optional method/extrapolation"
                        .into(),
                );
            }
        };
        let values = Arc::new(arrays[val_idx].clone());
        let Array::Numeric(v) = values.as_ref() else {
            return Err("scatteredInterpolant: Values must be a real double vector".into());
        };
        if v.len() != points.len() {
            return Err(match points.dim() {
                2 => "scatteredInterpolant: x, y, and values must be equal-length vectors with at least three points".into(),
                _ => "scatteredInterpolant: Values must have one value per point".into(),
            });
        }
        let method = text_args
            .first()
            .map(|a| Self::obj_method_name(a, SCATTERED, &["linear", "nearest", "natural"]))
            .transpose()?
            .unwrap_or_else(|| "linear".into());
        if method == "natural" {
            return Err("scatteredInterpolant: the 'natural' method is not supported yet".into());
        }
        let extrapolation = text_args
            .get(1)
            .map(|a| Self::obj_method_name(a, SCATTERED, &["linear", "nearest", "none"]))
            .transpose()?
            .unwrap_or_else(|| "linear".into());
        self.obj_new(ObjState::Interpolant(InterpolantState::Scattered(
            ScatteredState {
                points,
                values,
                method,
                extrapolation,
            },
        )))
    }
    fn obj_interpolant_method(
        &mut self,
        _this: &Value,
        id: u64,
        name: &str,
        rest: &[Value],
        _out: &mut Execution,
    ) -> Result<Option<Value>> {
        if self.objects.entries[&id].deleted {
            return Err("Invalid or deleted interpolant object.".into());
        }
        let class = self.obj_class_name(id);
        match name {
            "properties" | "fieldnames" => {
                let names: Vec<String> = match &self.objects.entries[&id].state {
                    ObjState::Interpolant(InterpolantState::Gridded(_)) => {
                        ["GridVectors", "Values", "Method", "ExtrapolationMethod"]
                            .map(String::from)
                            .to_vec()
                    }
                    ObjState::Interpolant(InterpolantState::Scattered(_)) => {
                        ["Points", "Values", "Method", "ExtrapolationMethod"]
                            .map(String::from)
                            .to_vec()
                    }
                    _ => unreachable!(),
                };
                return self.obj_names(&names).map(|a| Some(a.into()));
            }
            "numel" => return Ok(Some(Value::Matrix(Matrix::scalar(1.)))),
            "ndims" => return Ok(Some(Value::Matrix(Matrix::scalar(2.)))),
            "size" => return self.obj_size_value(id, &[]).map(Some),
            "length" => return Ok(Some(Value::Matrix(Matrix::scalar(1.)))),
            "isempty" => return Ok(Some(Value::Logical(LogicalMatrix::scalar(false)))),
            _ => {}
        }
        if !rest.is_empty() {
            return Err(format!(
                "No method '{name}' with matching signature found for class '{class}'."
            ));
        }
        Ok(None)
    }
    fn obj_interpolant_value(&mut self, id: u64, args: &[Value]) -> Result<Value> {
        let state = match &self.objects.entries[&id].state {
            ObjState::Interpolant(s) => s.clone(),
            _ => unreachable!(),
        };
        match state {
            InterpolantState::Gridded(g) => self.obj_gridded_eval(&g, args),
            InterpolantState::Scattered(s) => self.obj_scattered_eval(&s, args),
        }
    }
    fn obj_gridded_eval(&mut self, g: &GriddedState, args: &[Value]) -> Result<Value> {
        let cell_grid_query =
            args.len() == 1 && matches!(args[0].clone().array(&self.cancel)?, Array::Cell(_));
        let mut queries: Vec<Value> = if args.len() == 1 {
            match args[0].clone().array(&self.cancel)? {
                Array::Cell(c) => (0..c.len())
                    .map(|i| Ok(Value::from(c.get_linear(i)?.as_ref().clone())))
                    .collect::<Result<_>>()?,
                _ => args.to_vec(),
            }
        } else {
            args.to_vec()
        };
        if queries.len() != g.grids.len() {
            return Err(format!(
                "griddedInterpolant: expected {} query arguments",
                g.grids.len()
            ));
        }
        // A GridVectors cell query is an ndgrid query, even when both input
        // vectors are row vectors. interp2 recognizes this as a row/column
        // pair, so normalize its first (dimension-one) query to a column.
        if cell_grid_query && g.grids.len() == 2 {
            if let Value::Matrix(q) = &queries[0]
                && (q.rows() == 1 || q.cols() == 1)
            {
                queries[0] = Value::Matrix(Matrix::from_column_vec(q.len(), 1, q.data().to_vec())?);
            }
            if let Value::Matrix(q) = &queries[1]
                && (q.rows() == 1 || q.cols() == 1)
            {
                queries[1] = Value::Matrix(Matrix::from_column_vec(1, q.len(), q.data().to_vec())?);
            }
        }
        if g.grids.len() == 1 {
            let interpolate = |engine: &Self, method: &str, extrapolate: bool| {
                let mut call = vec![
                    Value::from(g.grids[0].as_ref().clone()),
                    Value::from(g.values.as_ref().clone()),
                    queries[0].clone(),
                    Value::Text(method.into()),
                ];
                if extrapolate {
                    call.push(Value::Text("extrap".into()));
                } else {
                    call.push(Value::Matrix(Matrix::scalar(f64::NAN)));
                }
                engine.polyopt_interp1(&call)
            };
            if g.extrapolation == "none" {
                return interpolate(self, &g.method, false);
            }
            if g.extrapolation == g.method {
                return interpolate(self, &g.method, true);
            }
            let Value::Matrix(inside) = interpolate(self, &g.method, false)? else {
                unreachable!()
            };
            let Value::Matrix(outside) = interpolate(self, &g.extrapolation, true)? else {
                unreachable!()
            };
            let Value::Matrix(q) = &queries[0] else {
                return Err("griddedInterpolant: query points must be real double arrays".into());
            };
            let grid = Self::obj_real_vector(&g.grids[0], GRIDDED)?;
            let lo = grid.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = grid.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let mut result = inside.data().to_vec();
            for (i, &x) in q.data().iter().enumerate() {
                if x < lo || x > hi {
                    result[i] = outside.data()[i];
                }
            }
            return Ok(Value::Matrix(Matrix::from_column_vec(
                inside.rows(),
                inside.cols(),
                result,
            )?));
        }
        let interpolate = |engine: &Self, method: &str, extrapolate: bool| {
            let mut call = vec![
                Value::from(g.grids[1].as_ref().clone()),
                Value::from(g.grids[0].as_ref().clone()),
                Value::from(g.values.as_ref().clone()),
                queries[1].clone(),
                queries[0].clone(),
                Value::Text(method.into()),
            ];
            if extrapolate {
                call.push(Value::Text("extrap".into()));
            } else {
                call.push(Value::Matrix(Matrix::scalar(f64::NAN)));
            }
            engine.polyopt_interp2(&call)
        };
        if g.extrapolation == "none" {
            return interpolate(self, &g.method, false);
        }
        if g.extrapolation == g.method {
            return interpolate(self, &g.method, true);
        }
        let Value::Matrix(inside) = interpolate(self, &g.method, false)? else {
            unreachable!()
        };
        let Value::Matrix(outside) = interpolate(self, &g.extrapolation, true)? else {
            unreachable!()
        };
        let (Value::Matrix(q0), Value::Matrix(q1)) = (&queries[0], &queries[1]) else {
            return Err("griddedInterpolant: query points must be real double arrays".into());
        };
        let x = Self::obj_real_vector(&g.grids[0], GRIDDED)?;
        let y = Self::obj_real_vector(&g.grids[1], GRIDDED)?;
        let (xlo, xhi) = (
            x.iter().copied().fold(f64::INFINITY, f64::min),
            x.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        let (ylo, yhi) = (
            y.iter().copied().fold(f64::INFINITY, f64::min),
            y.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        let grid = (q1.rows() == 1
            && q0.cols() == 1
            && q1.cols() > 0
            && q0.rows() > 0
            && q1.len() * q0.len() != 1)
            || (q1.cols() == 1
                && q0.rows() == 1
                && q1.len() * q0.len() != 1
                && !q1.is_empty()
                && !q0.is_empty());
        let mut result = inside.data().to_vec();
        for (i, value) in result.iter_mut().enumerate() {
            let (qx, qy) = if grid {
                (q1.data()[i / inside.rows()], q0.data()[i % inside.rows()])
            } else {
                (q1.data()[i], q0.data()[i])
            };
            if qx < ylo || qx > yhi || qy < xlo || qy > xhi {
                *value = outside.data()[i];
            }
        }
        Ok(Value::Matrix(Matrix::from_column_vec(
            inside.rows(),
            inside.cols(),
            result,
        )?))
    }
    fn obj_scattered_eval(&self, s: &ScatteredState, args: &[Value]) -> Result<Value> {
        let Array::Numeric(values) = s.values.as_ref() else {
            unreachable!()
        };
        match &s.points {
            ScatteredPoints::D2(points) => {
                let (queries, out_rows, out_cols): (Vec<[f64; 2]>, usize, usize) = match args {
                    [pq] => {
                        let Value::Matrix(pq) = pq else {
                            return Err(
                                "scatteredInterpolant: query points must be real double arrays"
                                    .into(),
                            );
                        };
                        if pq.cols() != 2 && !(pq.rows() == 0 && pq.cols() == 0) {
                            return Err(
                                "scatteredInterpolant: expected an M-by-2 query matrix".into()
                            );
                        }
                        let q = (0..pq.rows())
                            .map(|i| [pq.get(i, 0), pq.get(i, 1)])
                            .collect();
                        (q, pq.rows(), 1)
                    }
                    [xq, yq] => {
                        let (Value::Matrix(xq), Value::Matrix(yq)) = (xq, yq) else {
                            return Err(
                                "scatteredInterpolant: query points must be real double arrays"
                                    .into(),
                            );
                        };
                        if xq.rows() != yq.rows() || xq.cols() != yq.cols() {
                            return Err(
                                "scatteredInterpolant: xq and yq must have the same size".into()
                            );
                        }
                        let q = (0..xq.len())
                            .map(|i| [xq.data()[i], yq.data()[i]])
                            .collect();
                        (q, xq.rows(), xq.cols())
                    }
                    _ => {
                        return Err(
                            "scatteredInterpolant: expected xq and yq, or an M-by-2 query matrix"
                                .into(),
                        );
                    }
                };
                let Some((delaunay, _)) = self.sc2_triangulate(points)? else {
                    return Err("scatteredInterpolant: data points must not be collinear".into());
                };
                let mut out = Vec::with_capacity(queries.len());
                for q in queries {
                    let value = if !q[0].is_finite() || !q[1].is_finite() {
                        f64::NAN
                    } else {
                        let triangle = delaunay.locate(q);
                        if !delaunay.is_ghost(triangle) {
                            let [a, b, c] = delaunay.tris[triangle].v;
                            if s.method == "nearest" {
                                let k = points
                                    .iter()
                                    .enumerate()
                                    .min_by(|(_, a), (_, b)| {
                                        let da = (a[0] - q[0]).powi(2) + (a[1] - q[1]).powi(2);
                                        let db = (b[0] - q[0]).powi(2) + (b[1] - q[1]).powi(2);
                                        da.total_cmp(&db)
                                    })
                                    .map(|(k, _)| k)
                                    .expect("at least three points");
                                values.data()[k]
                            } else {
                                let w = obj_barycentric(q, points[a], points[b], points[c]);
                                w[0] * values.data()[a]
                                    + w[1] * values.data()[b]
                                    + w[2] * values.data()[c]
                            }
                        } else {
                            match s.extrapolation.as_str() {
                                "linear" => {
                                    let distance_to_segment = |a: [f64; 2], b: [f64; 2]| {
                                        let dx = b[0] - a[0];
                                        let dy = b[1] - a[1];
                                        let length2 = dx * dx + dy * dy;
                                        let u = if length2 == 0. {
                                            0.
                                        } else {
                                            ((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / length2
                                        }
                                        .clamp(0., 1.);
                                        let ex = q[0] - (a[0] + u * dx);
                                        let ey = q[1] - (a[1] + u * dy);
                                        ex * ex + ey * ey
                                    };
                                    let edge = (0..delaunay.tris.len())
                                        .filter(|&i| delaunay.alive[i] && delaunay.is_ghost(i))
                                        .min_by(|&i, &j| {
                                            let [ai, bi, _] = delaunay.tris[i].v;
                                            let [aj, bj, _] = delaunay.tris[j].v;
                                            distance_to_segment(points[ai], points[bi]).total_cmp(
                                                &distance_to_segment(points[aj], points[bj]),
                                            )
                                        });
                                    let Some(edge) = edge else {
                                        return Err(
                                            "scatteredInterpolant: no hull edge found".into()
                                        );
                                    };
                                    let real = delaunay.tris[edge].n[2];
                                    let [a, b, c] = delaunay.tris[real].v;
                                    let w = obj_barycentric(q, points[a], points[b], points[c]);
                                    w[0] * values.data()[a]
                                        + w[1] * values.data()[b]
                                        + w[2] * values.data()[c]
                                }
                                "nearest" => points
                                    .iter()
                                    .enumerate()
                                    .min_by(|(_, a), (_, b)| {
                                        let da = (a[0] - q[0]).powi(2) + (a[1] - q[1]).powi(2);
                                        let db = (b[0] - q[0]).powi(2) + (b[1] - q[1]).powi(2);
                                        da.total_cmp(&db)
                                    })
                                    .map(|(k, _)| values.data()[k])
                                    .expect("at least three points"),
                                "none" => f64::NAN,
                                _ => unreachable!(),
                            }
                        }
                    };
                    out.push(value);
                }
                Ok(Value::Matrix(Matrix::from_column_vec(
                    out_rows, out_cols, out,
                )?))
            }
            ScatteredPoints::D3 {
                points,
                mesh,
                kdtree,
            } => {
                let (queries, out_rows, out_cols): (Vec<[f64; 3]>, usize, usize) = match args {
                    [pq] => {
                        let Value::Matrix(pq) = pq else {
                            return Err(
                                "scatteredInterpolant: query points must be real double arrays"
                                    .into(),
                            );
                        };
                        if pq.cols() != 3 && !(pq.rows() == 0 && pq.cols() == 0) {
                            return Err(
                                "scatteredInterpolant: expected an M-by-3 query matrix".into()
                            );
                        }
                        let q = (0..pq.rows())
                            .map(|i| [pq.get(i, 0), pq.get(i, 1), pq.get(i, 2)])
                            .collect();
                        (q, pq.rows(), 1)
                    }
                    [xq, yq, zq] => {
                        let (Value::Matrix(xq), Value::Matrix(yq), Value::Matrix(zq)) =
                            (xq, yq, zq)
                        else {
                            return Err(
                                "scatteredInterpolant: query points must be real double arrays"
                                    .into(),
                            );
                        };
                        if xq.rows() != yq.rows()
                            || xq.cols() != yq.cols()
                            || xq.rows() != zq.rows()
                            || xq.cols() != zq.cols()
                        {
                            return Err(
                                "scatteredInterpolant: xq, yq, and zq must have the same size"
                                    .into(),
                            );
                        }
                        let q = (0..xq.len())
                            .map(|i| [xq.data()[i], yq.data()[i], zq.data()[i]])
                            .collect();
                        (q, xq.rows(), xq.cols())
                    }
                    _ => return Err(
                        "scatteredInterpolant: expected xq, yq, and zq, or an M-by-3 query matrix"
                            .into(),
                    ),
                };
                let nearest_val = |q: [f64; 3]| -> f64 {
                    let tree =
                        kdtree.get_or_init(|| super::sci_more::delaunay3::KdTree3::build(points));
                    tree.nearest(q)
                        .map_or(f64::NAN, |(idx, _)| values.data()[idx])
                };
                if s.method == "nearest" && s.extrapolation == "nearest" {
                    let mut out = Vec::with_capacity(queries.len());
                    for (i, q) in queries.into_iter().enumerate() {
                        if i & 1023 == 0 {
                            self.check_cancel()?;
                        }
                        out.push(if q.iter().any(|x| !x.is_finite()) {
                            f64::NAN
                        } else {
                            nearest_val(q)
                        });
                    }
                    return Ok(Value::Matrix(Matrix::from_column_vec(
                        out_rows, out_cols, out,
                    )?));
                }
                let Some(d) = mesh.as_deref() else {
                    return Err("scatteredInterpolant: data points must not be coplanar".into());
                };
                let mut out = Vec::with_capacity(queries.len());
                for (i, q) in queries.into_iter().enumerate() {
                    if i & 1023 == 0 {
                        self.check_cancel()?;
                    }
                    let value = if q.iter().any(|x| !x.is_finite()) {
                        f64::NAN
                    } else {
                        let tet = d.locate(q);
                        if !d.is_ghost(tet) && d.contains(tet, q) {
                            if s.method == "nearest" {
                                nearest_val(q)
                            } else {
                                let [a, b, c, dd] = d.tets[tet].v;
                                let w = d.barycentric(tet, q);
                                w[0] * values.data()[a as usize]
                                    + w[1] * values.data()[b as usize]
                                    + w[2] * values.data()[c as usize]
                                    + w[3] * values.data()[dd as usize]
                            }
                        } else {
                            match s.extrapolation.as_str() {
                                "linear" => {
                                    let ghosts = d.ghost_tets();
                                    let best_ghost = ghosts.iter().min_by(|g1, g2| {
                                        let d1 = super::sci_more::delaunay3::point_triangle_dist2(
                                            q,
                                            d.pts[g1.v[0] as usize],
                                            d.pts[g1.v[1] as usize],
                                            d.pts[g1.v[2] as usize],
                                        );
                                        let d2 = super::sci_more::delaunay3::point_triangle_dist2(
                                            q,
                                            d.pts[g2.v[0] as usize],
                                            d.pts[g2.v[1] as usize],
                                            d.pts[g2.v[2] as usize],
                                        );
                                        d1.total_cmp(&d2)
                                    });
                                    let Some(ghost) = best_ghost else {
                                        return Err(
                                            "scatteredInterpolant: no hull face found".into()
                                        );
                                    };
                                    let real = ghost.n[3] as usize;
                                    let [a, b, c, dd] = d.tets[real].v;
                                    let w = d.barycentric(real, q);
                                    w[0] * values.data()[a as usize]
                                        + w[1] * values.data()[b as usize]
                                        + w[2] * values.data()[c as usize]
                                        + w[3] * values.data()[dd as usize]
                                }
                                "nearest" => nearest_val(q),
                                "none" => f64::NAN,
                                _ => unreachable!(),
                            }
                        }
                    };
                    out.push(value);
                }
                Ok(Value::Matrix(Matrix::from_column_vec(
                    out_rows, out_cols, out,
                )?))
            }
        }
    }
    fn obj_set_interpolant_property(&mut self, id: u64, name: &str, value: Array) -> Result<()> {
        match &mut self.objects.entries.get_mut(&id).unwrap().state {
            ObjState::Interpolant(InterpolantState::Gridded(g)) => match name {
                "Values" => {
                    let Array::Numeric(v) = &value else {
                        return Err("griddedInterpolant: Values must be a real double array".into());
                    };
                    let dims: Vec<usize> = g
                        .grids
                        .iter()
                        .map(|a| Self::obj_real_vector(a, GRIDDED).map(|x| x.len()))
                        .collect::<Result<_>>()?;
                    if (dims.len() == 1 && v.len() != dims[0])
                        || (dims.len() == 2 && (v.rows() != dims[0] || v.cols() != dims[1]))
                    {
                        return Err("griddedInterpolant: Values has incompatible dimensions".into());
                    }
                    g.values = Arc::new(value);
                }
                "Method" => {
                    g.method = Self::obj_method_name(
                        &value,
                        GRIDDED,
                        &["linear", "nearest", "pchip", "spline", "makima"],
                    )?;
                    if g.grids.len() == 2 && !matches!(g.method.as_str(), "linear" | "nearest") {
                        return Err(
                            "griddedInterpolant: 2-D supports only 'linear' and 'nearest' methods"
                                .into(),
                        );
                    }
                }
                "ExtrapolationMethod" => {
                    g.extrapolation =
                        Self::obj_method_name(&value, GRIDDED, &["linear", "nearest", "none"])?
                }
                "GridVectors" => return Err("griddedInterpolant: GridVectors is read-only".into()),
                _ => {
                    return Err(format!(
                        "No public property {name} exists for class {GRIDDED}."
                    ));
                }
            },
            ObjState::Interpolant(InterpolantState::Scattered(s)) => match name {
                "Values" | "V" => {
                    let Array::Numeric(v) = &value else {
                        return Err(
                            "scatteredInterpolant: Values must be a real double vector".into()
                        );
                    };
                    if v.len() != s.points.len() {
                        return Err(
                            "scatteredInterpolant: Values must have one value per point".into()
                        );
                    }
                    s.values = Arc::new(value);
                }
                "Method" => {
                    s.method = Self::obj_method_name(&value, SCATTERED, &["linear", "nearest"])?;
                }
                "ExtrapolationMethod" => {
                    s.extrapolation =
                        Self::obj_method_name(&value, SCATTERED, &["linear", "nearest", "none"])?
                }
                "Points" => return Err("scatteredInterpolant: Points is read-only".into()),
                _ => {
                    return Err(format!(
                        "No public property {name} exists for class {SCATTERED}."
                    ));
                }
            },
            _ => unreachable!(),
        }
        Ok(())
    }

    // ----- inputParser -----

    fn obj_parser(&self, id: u64) -> &ParserState {
        match &self.objects.entries[&id].state {
            ObjState::Parser(p) => p,
            _ => unreachable!("parser state"),
        }
    }
    fn obj_parser_mut(&mut self, id: u64) -> &mut ParserState {
        match &mut self.objects.entries.get_mut(&id).unwrap().state {
            ObjState::Parser(p) => p,
            _ => unreachable!("parser state"),
        }
    }
    fn obj_parser_method(
        &mut self,
        id: u64,
        name: &str,
        rest: &[Array],
        out: &mut Execution,
    ) -> Result<Value> {
        match name {
            "copy" => {
                if !rest.is_empty() {
                    return Err(MANY.into());
                }
                let state = self.objects.entries[&id].state.clone();
                self.obj_new(state)
            }
            "parse" => {
                self.obj_parse(id, rest, out)?;
                Ok(Value::Void)
            }
            _ => {
                self.obj_add(id, name, rest)?;
                Ok(Value::Void)
            }
        }
    }
    /// addRequired / addOptional / addParameter / addParamValue.
    fn obj_add(&mut self, id: u64, method: &str, rest: &[Array]) -> Result<()> {
        let kind = match method {
            "addRequired" => ArgKind::Required,
            "addOptional" => ArgKind::Optional,
            _ => ArgKind::Parameter,
        };
        let needed = if kind == ArgKind::Required { 1 } else { 2 };
        if rest.len() < needed {
            return Err(FEW.into());
        }
        if kind != ArgKind::Parameter && rest.len() > needed + 1 {
            return Err(MANY.into());
        }
        let name = obj_text(&rest[0])
            .filter(|n| valid_field_name(n))
            .ok_or_else(|| {
                self.raise(
                    "First argument must be a string that can represent a field name.".into(),
                    "MATLAB:InputParser:ArgumentMustBeValidFieldName".into(),
                )
            })?;
        let mut options = &rest[needed..];
        let validator = match options.first() {
            Some(Array::Handle(h)) => {
                options = &options[1..];
                Some(h.clone())
            }
            Some(_) if kind != ArgKind::Parameter || options.len() == 1 => {
                return Err(self.raise(
                    "Validator must be a function handle.".into(),
                    "MATLAB:InputParser:ValidatorMustBeFunctionHandle".into(),
                ));
            }
            _ => None,
        };
        let mut priority = 1.;
        for pair in options.chunks(2) {
            let option = obj_text(&pair[0]).unwrap_or_default();
            if !option.eq_ignore_ascii_case("PartialMatchPriority") {
                return Err(self.raise(
                    format!("'{option}' is not a recognized parameter. Expected: 'PartialMatchPriority'."),
                    "MATLAB:InputParser:UnrecognizedParameter".into(),
                ));
            }
            priority = pair
                .get(1)
                .and_then(obj_scalar_real)
                .filter(|p| *p >= 1. && p.fract() == 0.)
                .ok_or("PartialMatchPriority must be a positive integer.")?;
        }
        let parser = self.obj_parser(id);
        let same = |n: &str| {
            if parser.case_sensitive {
                n == name
            } else {
                n.eq_ignore_ascii_case(&name)
            }
        };
        if parser.args.iter().any(|a| same(&a.name)) {
            return Err(self.raise(
                format!("A parameter name equivalent to '{name}' already exists in the input parser. Redefining a parameter is not allowed."),
                "MATLAB:InputParser:ParamAlreadyExists".into(),
            ));
        }
        if parser.args.len() >= MAX_PARAMETERS {
            return Err(format!(
                "inputParser holds at most {MAX_PARAMETERS} arguments"
            ));
        }
        let default = (kind != ArgKind::Required).then(|| Arc::new(rest[1].clone()));
        let added = name.len()
            + default.as_ref().map_or(0, |v| v.retained_bytes())
            + validator.as_ref().map_or(0, FunctionHandle::bytes);
        self.obj_check_bytes(0, added)?;
        self.objects.entries.get_mut(&id).unwrap().bytes += added;
        self.objects.bytes += added;
        self.obj_parser_mut(id).args.push(ParserArg {
            name,
            kind,
            default,
            validator,
            priority,
        });
        Ok(())
    }
    fn obj_match(p: &ParserState, given: &str) -> Option<ObjMatch> {
        let mut params: Vec<(usize, &ParserArg)> = p
            .args
            .iter()
            .enumerate()
            .filter(|(_, a)| a.kind == ArgKind::Parameter)
            .collect();
        params.sort_by_key(|(_, a)| obj_sort_key(&a.name));
        let same = |a: &str, b: &str| {
            if p.case_sensitive {
                a == b
            } else {
                a.eq_ignore_ascii_case(b)
            }
        };
        if let Some((i, _)) = params.iter().find(|(_, a)| same(&a.name, given)) {
            return Some(ObjMatch::One(*i, None));
        }
        if !p.partial_matching {
            return None;
        }
        let candidates: Vec<_> = params
            .into_iter()
            .filter(|(_, a)| a.name.get(..given.len()).is_some_and(|s| same(s, given)))
            .collect();
        match candidates.as_slice() {
            [] => None,
            [(i, _)] => Some(ObjMatch::One(*i, None)),
            _ => {
                let list = candidates
                    .iter()
                    .map(|(_, a)| format!("'{}'", a.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                let best = candidates
                    .iter()
                    .map(|(_, a)| a.priority)
                    .fold(f64::INFINITY, f64::min);
                let first: Vec<_> = candidates
                    .iter()
                    .filter(|(_, a)| a.priority == best)
                    .collect();
                if let [(i, a)] = first.as_slice() {
                    Some(ObjMatch::One(
                        *i,
                        Some(format!(
                            "'{given}' matches multiple parameter names: {list}. Assuming the intended name is '{}'.",
                            a.name
                        )),
                    ))
                } else {
                    Some(ObjMatch::Ambiguous(list))
                }
            }
        }
    }
    /// Run a validator: Ok(None) passes, Ok(Some(reason)) fails.
    fn obj_validator(
        &mut self,
        validator: &FunctionHandle,
        value: &Array,
        out: &mut Execution,
    ) -> Result<Option<String>> {
        let result = self.call_handle(validator, vec![Value::from(value.clone())], 1, None, out);
        match result {
            Ok(values) => Ok(match values.first() {
                Some(v) if !obj_truthy(v) => Some(format!(
                    "It must satisfy the function: {}.",
                    validator.func2str()
                )),
                _ => None,
            }),
            Err(error) => {
                if !self.is_catchable(&error) {
                    return Err(error);
                }
                let (message, _) = self.failure_text(&error);
                self.raised = None;
                self.functions.lng.thrown_stack = None;
                self.functions.lng.thrown_object = None;
                Ok(Some(message))
            }
        }
    }
    fn obj_parse_fail(
        &mut self,
        header: &Option<Option<String>>,
        message: String,
        id: &str,
    ) -> String {
        self.obj_fail(message, &format!("MATLAB:InputParser:{id}"), header.clone())
    }
    fn obj_check(
        &mut self,
        arg: &ParserArg,
        header: &Option<Option<String>>,
        value: &Array,
        out: &mut Execution,
    ) -> Result<()> {
        if let Some(validator) = &arg.validator
            && let Some(reason) = self.obj_validator(validator, value, out)?
        {
            return Err(self.obj_parse_fail(
                header,
                format!("The value of '{}' is invalid. {reason}", arg.name),
                "ArgumentFailedValidation",
            ));
        }
        Ok(())
    }
    fn obj_parse(&mut self, id: u64, args: &[Array], out: &mut Execution) -> Result<()> {
        let p = self.obj_parser(id).clone();
        let header = (!p.function_name.is_empty()).then(|| Some(p.function_name.clone()));
        let header = &header;
        let mut values: Vec<Option<Arc<Array>>> = vec![None; p.args.len()];
        let mut next = 0;
        for i in (0..p.args.len()).filter(|i| p.args[*i].kind == ArgKind::Required) {
            let Some(value) = args.get(next) else {
                return Err(self.obj_parse_fail(header, FEW.into(), "notEnoughInputs"));
            };
            self.obj_check(&p.args[i], header, value, out)?;
            values[i] = Some(Arc::new(value.clone()));
            next += 1;
        }
        let has_parameters = p.args.iter().any(|a| a.kind == ArgKind::Parameter);
        for i in (0..p.args.len()).filter(|i| p.args[*i].kind == ArgKind::Optional) {
            let Some(value) = args.get(next) else { break };
            if has_parameters && let Some(text) = obj_text(value) {
                // A string goes to the optional argument only if its validator
                // accepts it; otherwise it must start the name-value pairs.
                let accepted = match &p.args[i].validator {
                    Some(validator) => self.obj_validator(validator, value, out)?.is_none(),
                    None => false,
                };
                if !accepted {
                    if Self::obj_match(&p, &text).is_some() {
                        break;
                    }
                    return Err(self.obj_parse_fail(
                        header,
                        format!("The argument '{text}' is a string and does not match any parameter names. It failed validation for the argument '{}'.", p.args[i].name),
                        "ArgumentFailedValidation",
                    ));
                }
            } else if has_parameters
                && p.struct_expand
                && matches!(value, Array::Struct(_))
                && self.obj_id(value).is_none()
            {
                // A struct goes to the optional argument only if its validator
                // accepts it; otherwise (no validator, false, or catchable error)
                // it expands into name-value pairs.
                let accepted = match &p.args[i].validator {
                    Some(validator) => self.obj_validator(validator, value, out)?.is_none(),
                    None => false,
                };
                if !accepted {
                    break;
                }
            } else {
                self.obj_check(&p.args[i], header, value, out)?;
            }
            values[i] = Some(Arc::new(value.clone()));
            next += 1;
        }
        let mut unmatched: BTreeMap<(String, String), (String, Arc<Array>)> = BTreeMap::new();
        let mut pairs: Vec<(String, Array)> = Vec::new();
        while next < args.len() {
            self.check_cancel()?;
            let value = &args[next];
            if p.struct_expand
                && let Array::Struct(s) = value
                && self.obj_id(value).is_none()
            {
                if s.len() != 1 {
                    return Err(self.obj_parse_fail(
                        header,
                        "Input structure to a function must be scalar.".into(),
                        "StructMustBeScalar",
                    ));
                }
                for (f, name) in s.field_names().iter().enumerate() {
                    pairs.push((name.clone(), s.get(f, 0)?.as_ref().clone()));
                }
                next += 1;
                continue;
            }
            let Some(name) = obj_text(value) else {
                let class = self.obj_class(&Value::from(value.clone()));
                return Err(self.obj_parse_fail(
                    header,
                    format!("Expected a string for the parameter name, instead the input type was '{class}'."),
                    "ParamMustBeChar",
                ));
            };
            let Some(value) = args.get(next + 1) else {
                return Err(self.obj_parse_fail(
                    header,
                    format!("No value was given for '{name}'. Name-value pair arguments require a name followed by a value."),
                    "ParamMissingValue",
                ));
            };
            pairs.push((name, value.clone()));
            next += 2;
        }
        for (name, value) in pairs {
            match Self::obj_match(&p, &name) {
                Some(ObjMatch::One(i, warning)) => {
                    if let Some(warning) = warning {
                        self.obj_warn(
                            "MATLAB:InputParser:AmbiguousParameterWithPriority",
                            &warning,
                            out,
                        )?;
                    }
                    self.obj_check(&p.args[i], header, &value, out)?;
                    values[i] = Some(Arc::new(value));
                }
                Some(ObjMatch::Ambiguous(list)) => {
                    return Err(self.obj_parse_fail(
                        header,
                        format!("'{name}' matches multiple parameter names: {list}. To avoid ambiguity, specify the complete name of the parameter."),
                        "AmbiguousParameter",
                    ));
                }
                None if p.keep_unmatched => {
                    unmatched.insert(obj_sort_key(&name), (name, Arc::new(value)));
                }
                None => {
                    let doc = if p.function_name.is_empty() {
                        "this function"
                    } else {
                        &p.function_name
                    };
                    return Err(self.obj_parse_fail(
                        header,
                        format!("'{name}' is not a recognized parameter. For a list of valid name-value pair arguments, see the documentation for {doc}."),
                        "UnmatchedParameter",
                    ));
                }
            }
        }
        let mut results: Vec<_> = p
            .args
            .iter()
            .zip(&values)
            .map(|(a, v)| {
                let value = v.clone().or_else(|| a.default.clone()).unwrap();
                (a.name.clone(), value)
            })
            .collect();
        results.sort_by_key(|(n, _)| obj_sort_key(n));
        let using_defaults: Vec<String> = p
            .args
            .iter()
            .zip(&values)
            .filter(|(_, v)| v.is_none())
            .map(|(a, _)| a.name.clone())
            .collect();
        // Struct field rules apply to Results and Unmatched as built here.
        let unmatched: Vec<_> = unmatched.into_values().collect();
        self.obj_struct(&results)?;
        self.obj_struct(&unmatched)?;
        let removed = Self::obj_result_bytes(&self.obj_parser(id).results)
            + Self::obj_result_bytes(&self.obj_parser(id).unmatched)
            + self
                .obj_parser(id)
                .using_defaults
                .iter()
                .map(String::len)
                .sum::<usize>();
        let added = Self::obj_result_bytes(&results)
            + Self::obj_result_bytes(&unmatched)
            + using_defaults.iter().map(String::len).sum::<usize>();
        self.obj_check_bytes(removed, added)?;
        self.objects.entries.get_mut(&id).unwrap().bytes += added;
        self.objects.bytes += added;
        self.objects.entries.get_mut(&id).unwrap().bytes -= removed;
        self.objects.bytes -= removed;
        let state = self.obj_parser_mut(id);
        state.results = results;
        state.using_defaults = using_defaults;
        state.unmatched = unmatched;
        Ok(())
    }
    fn obj_property(&self, id: u64, name: &str) -> Result<Value> {
        if self.objects.entries[&id].deleted {
            return Err(if self.obj_is_map(id) {
                MAP_DELETED
            } else {
                PARSER_DELETED
            }
            .into());
        }
        match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.property(self, name),
            ObjState::Parallel(p) => p.property(self, name),
            ObjState::Import(o) => super::import_options::property_ref(self, o, name),
            ObjState::Digest(_) => Err(format!(
                "No appropriate method, property, or field '{name}' for class '{}'.",
                super::java_digest::CLASS
            )),
            ObjState::Timeseries(ts) => ts.property(name, &self.cancel).map(Value::from),
            ObjState::Map(m) => match name {
                "Count" => Ok(Value::Container(
                    TypedArray::scalar_int(NumericClass::Uint64, m.entries.len() as i128).into(),
                )),
                "KeyType" => Ok(Value::Text(m.key.into())),
                "ValueType" => Ok(Value::Text(m.value.into())),
                _ => Err(format!(
                    "The name '{name}' is not an accessible property for an instance of class 'containers.Map'."
                )),
            },
            ObjState::Parser(p) => {
                let flag = |b: bool| Ok(Value::Logical(LogicalMatrix::scalar(b)));
                match name {
                    "FunctionName" => Ok(Value::Container(self.obj_char(&p.function_name)?)),
                    "CaseSensitive" => flag(p.case_sensitive),
                    "KeepUnmatched" => flag(p.keep_unmatched),
                    "PartialMatching" => flag(p.partial_matching),
                    "StructExpand" => flag(p.struct_expand),
                    "Parameters" => {
                        let mut names: Vec<_> = p.args.iter().map(|a| a.name.clone()).collect();
                        names.sort_by_key(|n| obj_sort_key(n));
                        Ok(self.obj_names(&names)?.into())
                    }
                    "Results" => Ok(self.obj_struct(&p.results)?.into()),
                    "Unmatched" => Ok(self.obj_struct(&p.unmatched)?.into()),
                    "UsingDefaults" => Ok(self.obj_names(&p.using_defaults)?.into()),
                    _ => Err(format!(
                        "No appropriate method, property, or field '{name}' for class 'inputParser'."
                    )),
                }
            }
            ObjState::Interpolant(InterpolantState::Gridded(g)) => match name {
                "GridVectors" => self
                    .obj_cell(1, g.grids.len(), g.grids.clone())
                    .map(Value::from),
                "Values" => Ok(Value::from(g.values.as_ref().clone())),
                "Method" => Ok(Value::Text(g.method.clone())),
                "ExtrapolationMethod" => Ok(Value::Text(g.extrapolation.clone())),
                _ => Err(format!(
                    "No appropriate method, property, or field '{name}' for class '{GRIDDED}'."
                )),
            },
            ObjState::Interpolant(InterpolantState::Scattered(s)) => match name {
                "Points" => match &s.points {
                    ScatteredPoints::D2(pts) => {
                        let mut data = Vec::with_capacity(pts.len() * 2);
                        data.extend(pts.iter().map(|p| p[0]));
                        data.extend(pts.iter().map(|p| p[1]));
                        Ok(Value::Matrix(Matrix::from_column_vec(pts.len(), 2, data)?))
                    }
                    ScatteredPoints::D3 { points, .. } => {
                        let mut data = Vec::with_capacity(points.len() * 3);
                        data.extend(points.iter().map(|p| p[0]));
                        data.extend(points.iter().map(|p| p[1]));
                        data.extend(points.iter().map(|p| p[2]));
                        Ok(Value::Matrix(Matrix::from_column_vec(
                            points.len(),
                            3,
                            data,
                        )?))
                    }
                },
                "Values" | "V" => Ok(Value::from(s.values.as_ref().clone())),
                "Method" => Ok(Value::Text(s.method.clone())),
                "ExtrapolationMethod" => Ok(Value::Text(s.extrapolation.clone())),
                _ => Err(format!(
                    "No appropriate method, property, or field '{name}' for class '{SCATTERED}'."
                )),
            },
        }
    }
    /// `object.name` or `object.name(args)`: a method call or a property.
    fn obj_member(
        &mut self,
        this: Value,
        id: u64,
        name: &str,
        args: Option<&[Expr]>,
        out: &mut Execution,
    ) -> Result<Value> {
        if let Some(member) = match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.member(),
            _ => None,
        } {
            return member(self, id, name, args, out);
        }
        if let ObjState::Import(o) = &self.objects.entries[&id].state {
            let o = o.clone();
            let value = super::import_options::property(self, &o, name)?;
            return match args {
                Some(args) if !args.is_empty() => self.index_value(value, args, out),
                _ => Ok(value),
            };
        }
        if matches!(&self.objects.entries[&id].state, ObjState::Digest(_)) {
            return self.obj_digest_member(id, name, args, out);
        }
        let methods: &[&str] = if let Some(methods) = match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.methods(),
            _ => None,
        } {
            methods
        } else if matches!(&self.objects.entries[&id].state, ObjState::Timeseries(_)) {
            &super::timeseries::METHODS
        } else if self.obj_is_interpolant(id) {
            &[]
        } else if self.obj_is_map(id) {
            &MAP_METHODS
        } else {
            &PARSER_METHODS
        };
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        let methods = match self.objects.entries[&id].state.ext::<audio::Handle>() {
            Some(a) => a.methods(),
            _ => methods,
        };
        if methods.contains(&name) {
            let rest = match args {
                Some(args) => self.function_arguments(args, None, out)?,
                None => Vec::new(),
            };
            #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
            let is_audio = audio_receiver(self, &this);
            #[cfg(not(all(feature = "audio", not(target_arch = "wasm32"))))]
            let is_audio = false;
            let skip_guards = matches!(
                &self.objects.entries[&id].state,
                ObjState::Ext(s) if s.skip_method_arg_guards()
            );
            if name != "writeVideo" && !is_audio && !skip_guards {
                super::nd::guard(name, &rest)?;
                super::string_class::guard(name, &rest)?;
            }
            return Ok(self
                .obj_method(&this, id, name, &rest, out)?
                .unwrap_or(Value::Void));
        }
        let value = self.obj_property(id, name)?;
        match args {
            Some(args) if !args.is_empty() => self.index_value(value, args, out),
            _ => Ok(value),
        }
    }
    /// `md.update(bytes)`, `md.digest`/`md.digest()`, `md.reset()`,
    /// `md.getAlgorithm()` on a java.security.MessageDigest (java_digest.rs).
    fn obj_digest_member(
        &mut self,
        id: u64,
        name: &str,
        args: Option<&[Expr]>,
        out: &mut Execution,
    ) -> Result<Value> {
        if !super::java_digest::METHODS.contains(&name) {
            return Err(format!(
                "No appropriate method, property, or field '{name}' for class '{}'.",
                super::java_digest::CLASS
            ));
        }
        let values = match args {
            Some(args) => self.function_arguments(args, None, out)?,
            None => Vec::new(),
        };
        let expected = usize::from(name == "update");
        if values.len() != expected {
            return Err(format!(
                "MessageDigest.{name} expects {expected} argument{}",
                if expected == 1 { "" } else { "s" }
            ));
        }
        let ObjState::Digest(hasher) = &mut self
            .objects
            .entries
            .get_mut(&id)
            .ok_or("Invalid or deleted object.")?
            .state
        else {
            unreachable!("checked by obj_member")
        };
        match name {
            "update" => hasher.update(&values[0]).map(|()| Value::Void),
            "digest" => hasher.digest(),
            "reset" => {
                hasher.reset();
                Ok(Value::Void)
            }
            _ => Ok(Value::Text(hasher.algorithm().into())),
        }
    }
    /// `object.name = value`.
    fn obj_assign_property(
        &mut self,
        id: u64,
        steps: &[PathStep],
        rhs: &Expr,
        out: &mut Execution,
    ) -> Result<()> {
        let value = self.eval(rhs, None, out)?;
        if matches!(value, Value::Void) {
            return Err("This command does not return a value".into());
        }
        let value = value.array(&self.cancel)?;
        self.obj_set_property(id, steps, value, out)
    }
    fn obj_set_property(
        &mut self,
        id: u64,
        steps: &[PathStep],
        value: Array,
        out: &mut Execution,
    ) -> Result<()> {
        let name = match steps.first() {
            Some(PathStep::Field(name)) => name.clone(),
            Some(PathStep::Dynamic(e)) => {
                let v = self.eval(e, None, out)?.array(&self.cancel)?;
                obj_text(&v).ok_or("Dynamic structure field names must be character text")?
            }
            _ => {
                if self.obj_is_map(id) && matches!(steps.first(), Some(PathStep::Paren(_))) {
                    return Err("Assignment into a field of a containers.Map value is not supported; assign the value to a variable first".into());
                }
                return Err(format!(
                    "Indexed assignment into a {} is not supported",
                    self.obj_class_name(id)
                ));
            }
        };
        if let ObjState::Ext(s) = &self.objects.entries[&id].state
            && let Some(message) = s.assign_rejected(&name)
        {
            return Err(message);
        }
        if self.objects.entries[&id].deleted {
            return Err(if self.obj_is_map(id) {
                MAP_DELETED
            } else {
                PARSER_DELETED
            }
            .into());
        }
        #[cfg(all(feature = "audio", not(target_arch = "wasm32")))]
        if let Some(handle) = self.objects.entries[&id].state.ext::<audio::Handle>() {
            if steps.len() != 1 {
                return Err("Assign the complete audio property value.".into());
            }
            let mut handle = handle.clone();
            audio::Handle::assign(&mut handle, self, &name, Value::from(value))?;
            return audio_replace(self, id, handle);
        }
        if matches!(&self.objects.entries[&id].state, ObjState::Timeseries(_)) {
            // Value objects change through obj_statement / obj_assign_nested only.
            return Err(format!(
                "{}: assign the changed object to a variable (obj.{name} = value).",
                self.obj_class_name(id)
            ));
        }
        if let ObjState::Import(o) = &self.objects.entries[&id].state {
            // Reached through another value (s.opts.DataLines = ...): the
            // object changes in place.
            let o = o.clone();
            let changed =
                ObjState::Import(super::import_options::assign(self, &o, steps, value, out)?);
            let added = Self::obj_state_bytes(&changed);
            let removed = self.objects.entries[&id].bytes;
            self.obj_check_bytes(removed, added)?;
            let entry = self.objects.entries.get_mut(&id).unwrap();
            entry.state = changed;
            entry.bytes = added;
            self.objects.bytes = self.objects.bytes - removed + added;
            return Ok(());
        }
        if let Some(assign) = match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.assign(),
            _ => None,
        } {
            return assign(self, id, &name, steps, value, out);
        }
        if self.obj_is_interpolant(id) {
            if steps.len() != 1 {
                return Err(
                    "Indexed assignment into an interpolant property is not supported".into(),
                );
            }
            return self.obj_set_interpolant_property(id, &name, value);
        }
        if self.objects.entries[&id]
            .state
            .ext::<Arc<super::digital_filter::DigitalFilter>>()
            .is_some()
        {
            return Err(format!(
                "digitalFilter property '{name}' is read-only; design a new filter to change it"
            ));
        }
        if matches!(&self.objects.entries[&id].state, ObjState::Parallel(_)) {
            return Err(format!(
                "{} property '{name}' is read-only.",
                self.obj_class_name(id)
            ));
        }
        let no_header = Some(None);
        if self.obj_is_map(id) {
            let message = if ["Count", "KeyType", "ValueType"].contains(&name.as_str()) {
                format!("You cannot set the read-only property '{name}' of Map.")
            } else {
                format!(
                    "The name '{name}' is not an accessible property for an instance of class 'containers.Map'."
                )
            };
            return Err(self.obj_fail(message, "MATLAB:class:SetProhibited", no_header));
        }
        if steps.len() > 1 && PARSER_PROPERTIES.contains(&name.as_str()) {
            return Err("Indexed assignment into an inputParser property is not supported".into());
        }
        match name.as_str() {
            "FunctionName" => {
                let Some(text) = obj_text(&value) else {
                    return Err(self.obj_fail(
                        "While setting the 'FunctionName' property of 'inputParser':\nValue must be a string.".into(),
                        "MATLAB:class:RequireString",
                        no_header,
                    ));
                };
                let removed = self.obj_parser(id).function_name.len();
                self.obj_check_bytes(removed, text.len())?;
                self.objects.entries.get_mut(&id).unwrap().bytes += text.len();
                self.objects.bytes += text.len();
                self.objects.entries.get_mut(&id).unwrap().bytes -= removed;
                self.objects.bytes -= removed;
                self.obj_parser_mut(id).function_name = text;
            }
            "CaseSensitive" | "KeepUnmatched" | "PartialMatching" | "StructExpand" => {
                let flag = match &value {
                    Array::Character(c) if c.len() == 1 => Some(c.units()[0] != 0),
                    v => obj_scalar_real(v).map(|x| x != 0.),
                };
                let Some(flag) = flag else {
                    return Err(self.obj_fail(
                        format!("While setting the '{name}' property of 'inputParser':\nValue must be a scalar."),
                        "MATLAB:class:RequireScalar",
                        no_header,
                    ));
                };
                let p = self.obj_parser_mut(id);
                match name.as_str() {
                    "CaseSensitive" => p.case_sensitive = flag,
                    "KeepUnmatched" => p.keep_unmatched = flag,
                    "PartialMatching" => p.partial_matching = flag,
                    _ => p.struct_expand = flag,
                }
            }
            "Parameters" | "Results" | "Unmatched" | "UsingDefaults" => {
                return Err(self.obj_fail(
                    format!("You cannot set the read-only property '{name}' of inputParser."),
                    "MATLAB:class:SetProhibited",
                    no_header,
                ));
            }
            _ => {
                return Err(format!(
                    "No public property {name} exists for class inputParser."
                ));
            }
        }
        Ok(())
    }

    // ----- display and reports -----

    fn obj_body(&self, id: u64) -> String {
        let entry = &self.objects.entries[&id];
        let short = if self.obj_is_map(id) {
            "Map"
        } else {
            self.obj_class_name(id)
        };
        if entry.deleted {
            return format!("  handle to deleted {short}\n");
        }
        match &entry.state {
            ObjState::Ext(s) => s.body(self),
            ObjState::Parallel(p) => p.body(),
            ObjState::Import(o) => super::import_options::body(self, o),
            ObjState::Digest(h) => format!("{} Message Digest\n", h.algorithm()),
            ObjState::Timeseries(ts) => ts.body(),
            ObjState::Map(m) => format!(
                "  Map with properties:\n\n{:>13}: {}\n{:>13}: {}\n{:>13}: {}\n",
                "Count",
                m.entries.len(),
                "KeyType",
                m.key,
                "ValueType",
                m.value
            ),
            ObjState::Parser(_) => {
                let mut masker = ObjMasker::default();
                let fields = self.obj_parser_fields(id, &mut masker);
                let body = fields
                    .ok()
                    .and_then(|f| {
                        crate::display_format::disp(&f, &self.display)
                            .ok()
                            .flatten()
                    })
                    .unwrap_or_default();
                format!("  inputParser with properties:\n\n{}", masker.unmask(&body))
            }
            ObjState::Interpolant(InterpolantState::Gridded(g)) => format!(
                "  griddedInterpolant with properties:\n\n{:>23}: {}\n{:>23}: {}\n{:>23}: {}\n",
                "GridVectors",
                g.grids.len(),
                "Method",
                g.method,
                "ExtrapolationMethod",
                g.extrapolation
            ),
            ObjState::Interpolant(InterpolantState::Scattered(s)) => format!(
                "  scatteredInterpolant with properties:\n\n{:>23}: {}-by-{}\n{:>23}: {}\n{:>23}: {}\n",
                "Points",
                s.points.len(),
                s.points.dim(),
                "Method",
                s.method,
                "ExtrapolationMethod",
                s.extrapolation
            ),
        }
    }
    /// The public properties as a struct; an empty cell is a stand-in that
    /// `masker.unmask` shows as `{1x0 cell}`.
    fn obj_parser_fields(&self, id: u64, masker: &mut ObjMasker) -> Result<Array> {
        let mut raw = Vec::with_capacity(PARSER_PROPERTIES.len());
        for n in PARSER_PROPERTIES {
            let a = self.obj_property(id, n)?.array(&self.cancel)?;
            masker.scan(&a, 0);
            raw.push(((*n).to_owned(), a));
        }
        let empty = self.obj_char(&masker.mask_for(EMPTY_CELL)?)?;
        let fields = raw
            .into_iter()
            .map(|(n, a)| {
                let a = match a {
                    Array::Cell(c) if c.is_empty() => empty.clone(),
                    other => self.obj_mask(&other, 0, masker)?.unwrap_or(other),
                };
                Ok((n, Arc::new(a)))
            })
            .collect::<Result<Vec<_>>>()?;
        self.obj_struct(&fields)
    }
    /// `name = value` text for an object, or for a cell or struct holding
    /// objects, where each shows as `[1x1 class]`. None for other values.
    pub(super) fn obj_display(&self, name: &str, a: &Array) -> Result<Option<String>> {
        if self.objects.entries.is_empty() {
            return Ok(None);
        }
        let marker = if self.display.compact {
            format!("{name} =\n")
        } else {
            format!("\n{name} = \n\n")
        };
        if let Some(id) = self.obj_id(a) {
            let entry = &self.objects.entries[&id];
            if !entry.deleted && matches!(&entry.state, ObjState::Parser(_)) {
                let mut masker = ObjMasker::default();
                let fields = self.obj_parser_fields(id, &mut masker)?;
                let text = crate::display_format::echo(name, &fields, &self.display)?;
                let header = "  inputParser with properties:\n\n";
                let text = text.replacen(&marker, &(marker.clone() + header), 1);
                return Ok(Some(masker.unmask(&text)));
            }
            return Ok(Some(marker + &self.obj_body(id)));
        }
        if let Some(objects) = import_values(self, a)
            && objects.len() > 1
        {
            return Ok(Some(marker + &super::import_options::array_body(&objects)));
        }
        if let Some((class, rows, cols)) = sim_array_info(self, a) {
            return Ok(Some(marker + &sim_array_body(class, rows, cols)));
        }
        let mut masker = ObjMasker::default();
        masker.scan(a, 0);
        let Some(masked) = self.obj_mask(a, 0, &mut masker)? else {
            return Ok(None);
        };
        if let Array::Cell(c) = &masked {
            return crate::display_format::echo_cell_with_stand_ins(
                name,
                c,
                &self.display,
                &masker.replacements,
            )
            .map(Some);
        }
        let text = crate::display_format::echo(name, &masked, &self.display)?;
        Ok(Some(masker.unmask(&text)))
    }
    fn obj_mask_label(&self, id: u64) -> String {
        let class = match &self.objects.entries[&id].state {
            ObjState::Import(o) => o.class(),
            ObjState::Ext(s) => s.mask_class().unwrap_or_else(|| s.class_name()),
            ObjState::Digest(_) => super::java_digest::CLASS,
            ObjState::Timeseries(_) => super::timeseries::CLASS,
            _ if self.obj_is_map(id) => MAP,
            _ if self.obj_is_interpolant(id) => {
                return format!("[1x1 {}]", self.obj_class_name(id));
            }
            _ => PARSER,
        };
        format!("[1x1 {class}]")
    }
    /// A copy of `a` with every object replaced by its display stand-in.
    fn obj_mask(&self, a: &Array, depth: usize, masker: &mut ObjMasker) -> Result<Option<Array>> {
        if depth > 8 {
            return Ok(None);
        }
        if let Some(id) = self.obj_id(a) {
            let label = self.obj_mask_label(id);
            return Ok(Some(self.obj_char(&masker.mask_for(&label)?)?));
        }
        let slots: Vec<Arc<Array>> = match a {
            Array::Cell(c) => (0..c.len())
                .map(|i| c.get_linear(i).cloned())
                .collect::<Result<_>>()?,
            Array::Struct(s) => (0..s.len() * s.field_count())
                .map(|i| s.get(i % s.field_count(), i / s.field_count()).cloned())
                .collect::<Result<_>>()?,
            _ => return Ok(None),
        };
        let mut changed = false;
        let mut masked = Vec::with_capacity(slots.len());
        for slot in slots {
            self.check_cancel()?;
            match self.obj_mask(&slot, depth + 1, masker)? {
                Some(m) => {
                    changed = true;
                    masked.push(Arc::new(m));
                }
                None => masked.push(slot),
            }
        }
        if !changed {
            return Ok(None);
        }
        Ok(Some(match a {
            Array::Cell(c) => self.obj_cell(c.rows(), c.cols(), masked)?,
            Array::Struct(s) => Array::Struct(StructArray::from_slots(
                s.rows(),
                s.cols(),
                s.field_names().to_vec(),
                masked,
                &self.cancel,
            )?),
            _ => unreachable!(),
        }))
    }
    /// getReport(exception, 'basic', ...): "Error using NAME" and the message.
    fn obj_report(&self, args: &[Value]) -> Result<Value> {
        let Value::Container(Array::Struct(s)) = &args[0] else {
            return Err("Input must be an MException.".into());
        };
        let field = |name: &str| -> Option<Arc<Array>> {
            s.field_index(name).and_then(|f| s.get(f, 0).ok()).cloned()
        };
        let text = |name: &str| field(name).and_then(|a| obj_text(&a));
        let (Some(message), Some(_)) = (text("message"), text("identifier")) else {
            return Err("Input must be an MException.".into());
        };
        let header = match text(OBJ_REPORT_HEADER) {
            Some(h) => (!h.is_empty()).then_some(h),
            _ => field("stack").and_then(|stack| match stack.as_ref() {
                Array::Struct(st) if !st.is_empty() => st
                    .field_index("name")
                    .and_then(|f| st.get(f, 0).ok())
                    .and_then(|a| obj_text(a)),
                _ => None,
            }),
        };
        Ok(Value::Text(match header {
            Some(name) => format!("Error using {name}\n{message}\n"),
            None => format!("{message}\n"),
        }))
    }

    // ----- hooks from expression evaluation and statements -----

    /// Expressions that reach these objects: `containers.Map(...)`,
    /// `object(key)`, `object.name(...)`, operators and concatenation.
    pub(super) fn obj_eval(&mut self, e: &Expr, out: &mut Execution) -> Result<Option<Value>> {
        if let Some(value) = self.dtm_static(e, out)? {
            return Ok(Some(value));
        }
        for entry in super::hooks::hooks().obj_eval_hooks {
            if let Some(value) = (entry.call)(self, e, out)? {
                return Ok(Some(value));
            }
        }
        match e {
            Expr::Index(base, args) => {
                let Expr::Field(inner, member) = base.as_ref() else {
                    return Ok(None);
                };
                if member == "Map" && obj_is_containers(inner) && !self.contains_array("containers")
                {
                    let values = self.function_arguments(args, None, out)?;
                    return self.obj_map_new(values, out).map(Some);
                }
                if super::java_digest::is_get_instance(base) && !self.contains_array("java") {
                    let values = self.function_arguments(args, None, out)?;
                    let [algorithm] = values.as_slice() else {
                        return Err("MessageDigest.getInstance expects one algorithm name".into());
                    };
                    let algorithm = self.text_value(algorithm.clone()).map_err(|_| {
                        String::from("MessageDigest.getInstance: the algorithm must be text")
                    })?;
                    let hasher = super::java_digest::new(&algorithm)?;
                    return self.obj_new(ObjState::Digest(hasher)).map(Some);
                }
                // A workspace variable named dfilt wins, as containers.Map does.
                if member == "df1" && obj_is_dfilt(inner) && !self.contains_array("dfilt") {
                    let values = self.function_arguments(args, None, out)?;
                    let filter = super::digital_filter::df1(&values)?;
                    return self.filter_new(filter).map(Some);
                }
                if member == "makeValidName"
                    && let Expr::Field(root, lang) = inner.as_ref()
                    && lang == "lang"
                    && matches!(root.as_ref(), Expr::Name(n) if n == "matlab")
                    && !self.contains_array("matlab")
                {
                    let values = self.function_arguments(args, None, out)?;
                    return self.make_valid_name_call(&values).map(Some);
                }
                if member == "empty"
                    && let Expr::Field(root, map) = inner.as_ref()
                    && map == "Map"
                    && obj_is_containers(root)
                    && !self.contains_array("containers")
                {
                    if !args.is_empty() {
                        return Err("containers.Map.empty takes no arguments".into());
                    }
                    return self.obj_map_new(Vec::new(), out).map(Some);
                }
                let Some((id, this)) = self.obj_expr_var(inner) else {
                    return Ok(None);
                };
                self.obj_member(this, id, member, Some(args), out).map(Some)
            }
            Expr::Field(inner, member) => {
                if member == "Map" && obj_is_containers(inner) && !self.contains_array("containers")
                {
                    return self.obj_map_new(Vec::new(), out).map(Some);
                }
                if member == "empty"
                    && let Expr::Field(root, map) = inner.as_ref()
                    && map == "Map"
                    && obj_is_containers(root)
                    && !self.contains_array("containers")
                {
                    return self.obj_map_new(Vec::new(), out).map(Some);
                }
                let Some((id, this)) = self.obj_expr_var(inner) else {
                    return Ok(None);
                };
                self.obj_member(this, id, member, None, out).map(Some)
            }
            Expr::Name(name)
                if name == PARSER
                    && !self.contains_array(name)
                    && self.resolve_function(name)?.is_none() =>
            {
                self.obj_new(ObjState::Parser(ParserState::new())).map(Some)
            }
            Expr::Call(name, args) => {
                let Some((id, _alive)) = self.obj_var(name) else {
                    return Ok(None);
                };
                self.obj_subsref(id, args, out).map(Some)
            }
            Expr::Binary(
                Token::ShortAnd | Token::ShortOr | Token::Equal | Token::NotEqual,
                _,
                _,
            ) => Ok(None),
            Expr::Binary(op, a, b) => {
                let (left, right) = (self.obj_expr_var(a), self.obj_expr_var(b));
                let Some((id, _)) = left.as_ref().or(right.as_ref()) else {
                    return Ok(None);
                };
                let id = *id;
                let class = self.obj_class_name(id);
                Err(self.raise(
                    format!(
                        "Undefined function '{}' for input arguments of type '{class}'.",
                        obj_operator(op)
                    ),
                    "MATLAB:UndefinedFunction".into(),
                ))
            }
            Expr::Matrix(rows) => {
                if self.objects.entries.is_empty() || rows.iter().map(Vec::len).sum::<usize>() < 2 {
                    return Ok(None);
                }
                let Some((id, _alive)) = rows.iter().flatten().find_map(|e| self.obj_expr_var(e))
                else {
                    return Ok(None);
                };
                // Futures and jobs concatenate into arrays, as fetchNext expects.
                // So do simulation inputs: sim runs an array of them.
                if matches!(self.objects.entries[&id].state, ObjState::Parallel(_))
                    || matches!(
                        &self.objects.entries[&id].state,
                        ObjState::Ext(s) if s.allows_concat()
                    )
                {
                    return Ok(None);
                }
                let direction = if rows.len() > 1 {
                    "Vertical"
                } else {
                    "Horizontal"
                };
                let geo_class;
                let class = if self.obj_is_map(id) {
                    "a containers.Map"
                } else if let ObjState::Ext(s) = &self.objects.entries[&id].state {
                    geo_class = s.concat_noun().unwrap_or_else(|| {
                        let class = s.class_name();
                        let vowel = class.starts_with(['a', 'e', 'i', 'o', 'A', 'E', 'I', 'O']);
                        format!("{} {class}", if vowel { "an" } else { "a" })
                    });
                    geo_class.as_str()
                } else if matches!(&self.objects.entries[&id].state, ObjState::Timeseries(_)) {
                    geo_class = format!("a {}", self.obj_class_name(id));
                    geo_class.as_str()
                } else {
                    "an inputParser"
                };
                Err(format!(
                    "{direction} concatenation is not supported by {class}."
                ))
            }
            _ => Ok(None),
        }
    }
    /// Identity comparison after ordinary operand evaluation, including fields,
    /// cells and function results. Never evaluates an operand a second time.
    pub(super) fn obj_equality(
        &mut self,
        op: &Token,
        left: &Value,
        right: &Value,
    ) -> Result<Option<Value>> {
        // Handle objects and enumerations of user classes compare here.
        if let Some(value) = self.cls_equality(op, left, right)? {
            return Ok(Some(value));
        }
        if !matches!(op, Token::Equal | Token::NotEqual) {
            return Ok(None);
        }
        let (left, right) = (self.obj_value_id(left), self.obj_value_id(right));
        // Registration objects are value classes without eq/ne.
        let value_class = |id: u64| match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.value_class(),
            ObjState::Timeseries(_) => Some(super::timeseries::CLASS),
            _ => None,
        };
        if let Some(class) = left.or(right).and_then(value_class) {
            return Err(self.raise(
                format!(
                    "Undefined function '{}' for input arguments of type '{class}'.",
                    obj_operator(op)
                ),
                "MATLAB:UndefinedFunction".into(),
            ));
        }
        if let (Some(x), Some(y)) = (left, right) {
            return Ok(Some(Value::Logical(LogicalMatrix::scalar(
                (x == y) == (*op == Token::Equal),
            ))));
        }
        if let Some(id) = left.or(right) {
            return Err(self.raise(
                format!(
                    "Undefined function '{}' for input arguments of type '{}'.",
                    obj_operator(op),
                    self.obj_class_name(id)
                ),
                "MATLAB:UndefinedFunction".into(),
            ));
        }
        Ok(None)
    }
    /// Statements on these objects: `object(key) = v`, `object.name = v`,
    /// `[r, c] = size(object)` and a bare `object` echo. True if handled.
    pub(super) fn obj_statement(&mut self, st: &Evaluation, out: &mut Execution) -> Result<bool> {
        if self.objects.entries.is_empty()
            && !matches!(&st.expr, Expr::Call(name, _) if name == "set")
        {
            return Ok(false);
        }
        if st.targets.len() > 1
            && let Expr::Call(name, args) = &st.expr
            && let Some((id, _)) = self.obj_var(name)
            && let Some(subsref) = match &self.objects.entries[&id].state {
                ObjState::Ext(s) => s.subsref_outputs(),
                _ => None,
            }
        {
            let values = subsref(self, id, args, st.targets.len(), out)?;
            self.charge_function_outputs(&values)?;
            for (target, value) in st.targets.iter().zip(values) {
                if let Some(target) = target {
                    let a = value.array(&self.cancel)?;
                    self.assign_workspace_array(target, a, st.quiet, out)?;
                }
            }
            return Ok(true);
        }
        if let Some((root, steps)) = &st.path_target
            && let Some((id, _alive)) = self.obj_var(root)
            && let Some(assign) = match &self.objects.entries[&id].state {
                ObjState::Ext(s) => s.value_assign(),
                _ => None,
            }
            && let Some(object) = assign(self, id, steps, ObjRhs::Expr(&st.expr), out)?
        {
            // Value semantics: the variable gets a changed copy.
            let object = object.array(&self.cancel)?;
            self.assign_workspace_array(root, object, true, out)?;
            self.obj_echo(root, st.quiet, out)?;
            return Ok(true);
        }
        if let Some((root, steps)) = &st.path_target
            && let Some((id, _alive)) = self.obj_var(root)
            && let ObjState::Timeseries(ts) = &self.objects.entries[&id].state
        {
            // Value semantics: the variable gets a changed copy.
            let ts = ts.clone();
            let value = self.eval(&st.expr, None, out)?;
            if matches!(value, Value::Void) {
                return Err("This command does not return a value".into());
            }
            let value = value.array(&self.cancel)?;
            let changed = super::timeseries::assign(self, &ts, steps, &value, out)?;
            let object = timeseries_new(self, changed)?.array(&self.cancel)?;
            self.assign_workspace_array(root, object, true, out)?;
            self.obj_echo(root, st.quiet, out)?;
            return Ok(true);
        }
        if let Some((root, steps)) = &st.path_target
            && let Some((id, _alive)) = self.obj_var(root)
            && let ObjState::Import(o) = &self.objects.entries[&id].state
        {
            // Value semantics: the variable gets a changed copy; other
            // copies of the object keep their values.
            let o = o.clone();
            let value = self.eval(&st.expr, None, out)?;
            if matches!(value, Value::Void) {
                return Err("This command does not return a value".into());
            }
            let value = value.array(&self.cancel)?;
            let changed = super::import_options::assign(self, &o, steps, value, out)?;
            let object = self
                .obj_new(ObjState::Import(changed))?
                .array(&self.cancel)?;
            self.assign_workspace_array(root, object, true, out)?;
            self.obj_echo(root, st.quiet, out)?;
            return Ok(true);
        }
        if let Some((root, steps)) = &st.path_target
            && let Some((id, _alive)) = self.obj_var(root)
        {
            self.obj_assign_property(id, steps, &st.expr, out)?;
            self.obj_echo(root, st.quiet, out)?;
            return Ok(true);
        }
        if let Some((name, args)) = &st.indexed_target
            && !st.cell_content_target
            && let Some((id, _alive)) = self.obj_var(name)
            && let Some(assign) = match &self.objects.entries[&id].state {
                ObjState::Ext(s) if s.value_assign_indexed() => s.value_assign(),
                _ => None,
            }
            && let Some(object) = assign(
                self,
                id,
                &[PathStep::Paren(args.clone())],
                ObjRhs::Expr(&st.expr),
                out,
            )?
        {
            let object = object.array(&self.cancel)?;
            self.assign_workspace_array(name, object, true, out)?;
            self.obj_echo(name, st.quiet, out)?;
            return Ok(true);
        }
        if let Some((name, args)) = &st.indexed_target
            && !st.cell_content_target
            && (super::hooks::hooks().is_sim_input_var)(self, name)
        {
            let rhs = self.eval(&st.expr, None, out)?;
            let deletion = matches!(st.expr, Expr::Matrix(ref rows) if rows.is_empty());
            if (super::hooks::hooks().assign_sim_indexed)(
                self, name, args, rhs, deletion, st.quiet, out,
            )? {
                return Ok(true);
            }
        }
        if let Some((name, args)) = &st.indexed_target
            && !st.cell_content_target
            && let Some((id, _alive)) = self.obj_var(name)
        {
            self.obj_assign_key(id, args, &st.expr, out)?;
            self.obj_echo(name, st.quiet, out)?;
            return Ok(true);
        }
        if !st.targets.is_empty() || st.indexed_target.is_some() || st.path_target.is_some() {
            return Ok(false);
        }
        if let Expr::Name(name) = &st.expr
            && self.obj_var(name).is_some()
        {
            self.obj_echo(name, st.quiet, out)?;
            return Ok(true);
        }
        // `object.method(...)` and `f(object, ...)` run once, with nargout=0.
        let value = match &st.expr {
            Expr::Index(base, _) | Expr::Field(base, _)
                if matches!(base.as_ref(), Expr::Field(root, _) if self.obj_expr_var(root).is_some())
                    || self.obj_expr_var(base).is_some() =>
            {
                match self.obj_eval(&st.expr, out)? {
                    Some(value) => value,
                    None => return Ok(false),
                }
            }
            Expr::Call(name, args)
                if (args.first().is_some_and(|a| self.obj_expr_var(a).is_some())
                    || name == "set")
                    && super::app_launchers::Launch::for_name(name).is_none()
                    && !self.contains_array(name)
                    && self.resolve_function(name)?.is_none() =>
            {
                // Fuzzy plots distinguish data outputs from no-output plots.
                // Let their statement dispatcher below select nargout=0.
                if matches!(
                    name.as_str(),
                    "plotmf"
                        | "gensurf"
                        | "plotfis"
                        | "writefis"
                        | "fuzzyLogicDesigner"
                        | "appdesigner"
                        | "mpcDesigner"
                        | "pdegplot"
                        | "pdemesh"
                        | "pdeplot"
                ) {
                    return Ok(false);
                }
                let mut target_path = None;
                let values = if name == "set"
                    && args.len() > 1
                    && let Some(root) = args.first().and_then(mpc_set_root)
                    && let Some(array) = self.array(root)
                    && (self.obj_id(&array).is_some_and(|id| {
                        let entry = &self.objects.entries[&id];
                        !entry.deleted
                            && matches!(&entry.state, ObjState::Ext(s) if s.has_value_set())
                    }) || (matches!(array, Array::Cell(_) | Array::Struct(_))
                        && self.obj_id(&array).is_none()
                        && !super::classdef::is_object(&array)))
                {
                    let (root, steps, first) = mpc_set_target(self, &args[0], out)?;
                    target_path = Some((root, steps));
                    let mut values = vec![first];
                    values.extend(self.function_arguments(&args[1..], None, out)?);
                    values
                } else {
                    self.function_arguments(args, None, out)?
                };
                if (super::hooks::hooks().obj_stmt_setter)(
                    self,
                    name,
                    args,
                    &values,
                    target_path,
                    st.quiet,
                    out,
                )? {
                    return Ok(true);
                }
                match self.obj_call(name, &values, out)? {
                    Some(value) => value,
                    None => self.call(name, values, out)?,
                }
            }
            _ => return Ok(false),
        };
        if !matches!(value, Value::Void) {
            let value = value.array(&self.cancel)?;
            self.assign_workspace_array("ans", value, st.quiet, out)?;
        }
        Ok(true)
    }
    pub(super) fn obj_size_outputs(
        &self,
        values: &[Value],
        count: usize,
    ) -> Result<Option<Vec<Value>>> {
        let Some(id) = values.first().and_then(|v| self.obj_value_id(v)) else {
            return Ok(None);
        };
        if values.len() != 1 {
            return Err(MANY.into());
        }
        if self.obj_is_map(id) {
            self.obj_count(id)?;
        }
        let mut outputs = match &self.objects.entries[&id].state {
            ObjState::Ext(s) if s.dims().is_some() => {
                let (rows, cols) = s.dims().unwrap_or_default();
                vec![
                    Value::Matrix(Matrix::scalar(rows as f64)),
                    Value::Matrix(Matrix::scalar(cols as f64)),
                ]
            }
            _ => vec![Value::Matrix(Matrix::scalar(self.obj_size(id)))],
        };
        outputs.truncate(count);
        outputs.resize(count, Value::Matrix(Matrix::scalar(1.)));
        Ok(Some(outputs))
    }
    pub(super) fn obj_assign_nested(
        &mut self,
        current: &Array,
        steps: &[PathStep],
        value: &Array,
        out: &mut Execution,
    ) -> Result<Option<Array>> {
        let Some(id) = self.obj_id(current) else {
            return Ok(None);
        };
        if let Some(assign) = match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.value_assign(),
            _ => None,
        } && let Some(object) = assign(self, id, steps, ObjRhs::Array(value), out)?
        {
            return Ok(Some(object.array(&self.cancel)?));
        }
        match self.objects.entries[&id].state.clone() {
            ObjState::Import(o) => {
                let changed = super::import_options::assign(self, &o, steps, value.clone(), out)?;
                Ok(Some(
                    self.obj_new(ObjState::Import(changed))?
                        .array(&self.cancel)?,
                ))
            }
            ObjState::Timeseries(ts) => {
                let changed = super::timeseries::assign(self, &ts, steps, value, out)?;
                Ok(Some(timeseries_new(self, changed)?.array(&self.cancel)?))
            }
            _ => {
                if self.obj_is_map(id)
                    && let [PathStep::Paren(args)] = steps
                {
                    self.obj_assign_key_value(id, args, value.clone(), out)?;
                } else {
                    self.obj_set_property(id, steps, value.clone(), out)?;
                }
                Ok(Some(current.clone()))
            }
        }
    }
    pub(super) fn obj_member_value(
        &mut self,
        base: &Value,
        member: &str,
        args: &[Expr],
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        let Some(id) = self.obj_value_id(base) else {
            return Ok(None);
        };
        self.obj_member(base.clone(), id, member, Some(args), out)
            .map(Some)
    }
    /// `value.name` where value is an object reached through another value.
    pub(super) fn obj_field(
        &mut self,
        base: &Value,
        name: &str,
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        let Some(id) = self.obj_value_id(base) else {
            return Ok(None);
        };
        self.obj_member(base.clone(), id, name, None, out).map(Some)
    }
    /// `value(args)` where value is an object reached through another value.
    pub(super) fn obj_index(
        &mut self,
        base: &Value,
        args: &[Expr],
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        let Some(id) = self.obj_value_id(base) else {
            return Ok(None);
        };
        self.obj_subsref(id, args, out).map(Some)
    }
    /// `value{index}` where value is a Simulink.SimulationData.Dataset: its
    /// element `index`. None for every other value.
    pub(super) fn obj_brace(
        &mut self,
        base: &Array,
        args: &[Expr],
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        if self.objects.entries.is_empty() {
            return Ok(None);
        }
        let Some(id) = self.obj_id(base) else {
            return Ok(None);
        };
        let brace = match &self.objects.entries[&id].state {
            ObjState::Ext(s) => s.brace(),
            _ => None,
        };
        let Some(brace) = brace else {
            return Ok(None);
        };
        brace(self, id, args, out).map(Some)
    }
    pub fn obj_echo(&mut self, name: &str, quiet: bool, out: &mut Execution) -> Result<()> {
        if quiet {
            return Ok(());
        }
        let Some(a) = self.container_variables.get(name).cloned() else {
            return Ok(());
        };
        let text = self.display_text(name, &a)?;
        self.emit(out, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        sync::atomic::{AtomicBool, Ordering},
    };

    thread_local! {
        static STOP_EXPANSION_AT: Cell<Option<usize>> = const { Cell::new(None) };
        static EXPANSION_CHECKS: Cell<usize> = const { Cell::new(0) };
    }
    pub(super) fn obj_expansion_checkpoint(index: usize, cancel: &AtomicBool) {
        EXPANSION_CHECKS.set(EXPANSION_CHECKS.get() + 1);
        if STOP_EXPANSION_AT.get() == Some(index) {
            STOP_EXPANSION_AT.set(None);
            cancel.store(true, Ordering::Relaxed);
        }
    }

    #[test]
    fn sweep_hysteresis_and_cached_bytes_follow_state_changes() {
        let mut e = Engine::default();
        let check = |e: &Engine| {
            assert_eq!(
                e.obj_workspace_bytes(),
                e.objects.entries.values().map(|e| e.bytes).sum::<usize>()
            );
            for entry in e.objects.entries.values() {
                assert_eq!(entry.bytes, Engine::obj_state_bytes(&entry.state));
            }
        };
        for source in [
            "m=containers.Map(); m('data')=zeros(1,9000000);",
            "m('other')=1; m('other')=2; remove(m,'other');",
            "p=inputParser; p.FunctionName='longName'; p.FunctionName='x'; addOptional(p,'a',42); parse(p); parse(p,7);",
            "p.KeepUnmatched=true; parse(p,8,'extra',9); delete(p);",
        ] {
            e.execute(source).unwrap();
            check(&e);
        }
        assert_eq!(e.objects.sweep_bytes_at, 2 * e.objects.bytes);
        assert_eq!(e.objects.sweep_at, (2 * e.objects.entries.len()).max(1024));
        // Below the new byte threshold, a statement must not retrace the graph.
        e.execute("orphan=containers.Map(); orphan('self')=orphan;")
            .unwrap();
        e.remove_array("orphan");
        let retained = e.objects.entries.len();
        for _ in 0..100 {
            e.obj_collect_at_statement(false);
        }
        assert_eq!(e.objects.entries.len(), retained);
        e.obj_collect_at_statement(true);
        assert_eq!(e.objects.entries.len(), retained - 1);
        check(&e);
        e.execute("clear").unwrap();
        assert_eq!(e.objects.bytes, 0);
        assert_eq!(e.objects.sweep_bytes_at, 64 * 1024 * 1024);
        check(&e);
        // Deferred tracing in functions must advance its thresholds as well.
        e.functions.arguments = Some((0, 0));
        e.obj_collect_at_statement(true);
        assert_eq!(e.objects.sweep_at, 1024);
    }

    #[test]
    fn numeric_constructor_checks_limits_before_expansion_and_cancels_during_it() {
        let mut e = Engine::default();
        let mut state = MapState {
            key: "char",
            value: "any",
            entries: BTreeMap::new(),
        };
        let oversized = Array::Numeric(Matrix::filled(1, 8000000, 0.).unwrap());
        EXPANSION_CHECKS.set(0);
        assert!(
            e.obj_map_fill(&mut state, &oversized, &oversized, None)
                .unwrap_err()
                .contains("65536 keys")
        );
        assert_eq!(EXPANSION_CHECKS.get(), 0);
        e.cancel.store(true, Ordering::Relaxed);
        assert_eq!(
            e.obj_map_fill(&mut state, &oversized, &oversized, None)
                .unwrap_err(),
            "Calculation cancelled"
        );
        assert_eq!(EXPANSION_CHECKS.get(), 0);
        e.cancel.store(false, Ordering::Relaxed);
        let small = Array::Numeric(Matrix::filled(1, 2048, 1.).unwrap());
        STOP_EXPANSION_AT.set(Some(1024));
        assert_eq!(
            e.obj_map_fill(&mut state, &small, &small, None)
                .unwrap_err(),
            "Calculation cancelled"
        );
        assert_eq!(EXPANSION_CHECKS.get(), 2);
        assert!(state.entries.is_empty());
        assert!(e.objects.entries.is_empty());
        e.cancel.store(false, Ordering::Relaxed);
        e.execute("m=containers.Map([1 2],[3 4]);").unwrap();
    }
}
