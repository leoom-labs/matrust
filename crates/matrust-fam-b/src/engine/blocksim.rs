//! Model-building functions of block simulation: new_system, close_system,
//! bdclose, add_block, delete_block, add_line, delete_line, set_param,
//! get_param, bdroot, gcs, gcb and find_system, and `sim` for a model with
//! the methods of the Simulink.SimulationOutput it returns and of the
//! Simulink.SimulationData.Dataset objects in it. The diagrams and the
//! simulation itself live in `crate::blocksim`; this file converts between
//! them and MATLAB values. Simulation inputs (Simulink.SimulationInput,
//! workspace data for From Workspace and root Inport blocks) and model files
//! (save_system, load_system, open_system) are in `blocksim_input.rs`.
use super::{Engine, Execution, Value};
use crate::blocksim::diagram::{BlockRec, BlockTree, Diagram, PortKind, PortRef};
use crate::blocksim::library;
use crate::blocksim::output::{self, ElementKind, Logged, SimulationOutput};
use crate::blocksim::registry::{Obj, Registry, invalid_name, split_path};
use crate::syntax::Expr;
use crate::{Array, CellArray, CharacterRow, Matrix, Result, StructArray};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// The functions of this file.
pub(super) const NAMES: &[&str] = &[
    "new_system",
    "close_system",
    "bdclose",
    "bdIsLoaded",
    "add_block",
    "delete_block",
    "add_line",
    "delete_line",
    "set_param",
    "get_param",
    "bdroot",
    "gcs",
    "gcb",
    "find_system",
    "save_system",
    "load_system",
    "open_system",
];

/// Functions whose handle (or file name) output is not produced (and `ans`
/// not set) when they are called as a statement.
pub fn statement(name: &str) -> bool {
    matches!(
        name,
        "new_system"
            | "add_block"
            | "add_line"
            | "save_system"
            | "load_system"
            | "open_system"
            | "sfnew"
    )
}

/// Largest place of a value in MaskValueString (the dialog has the same limit).
const MAX_MASK_SLOTS: usize = 65_536;

/// Upper bound on objects named in one call.
const MAX_OBJECTS: usize = 65_536;

/// One logged signal read from the last finished run's `logsout` Dataset.
///
/// `dims` preserves the real Simulink signal shape (`Dims::Vector(w)` for a
/// 1-D signal, where scalars are `Dims::Vector(1)`, or `Dims::Matrix(r, c)`
/// for a 2-D matrix signal).
///
/// `values` stores every recorded sample contiguously, sample-major: sample
/// `k` (`0..times.len()`) occupies `values[k * width .. (k + 1) * width]`
/// where `width = dims.len()`. Within each sample, elements are in MATLAB
/// column-major order (`col * rows + row`), matching `blocksim::signal::Signal`
/// and `Live::Trace`.
#[derive(Clone, Debug, PartialEq)]
pub struct LoggedSignal {
    /// Signal name from the Dataset element (`Name` property; empty if unnamed).
    pub name: String,
    /// Full Simulink block path (e.g. `"m/Gain"`).
    pub block_path: String,
    /// 1-based port index on the block.
    pub port: usize,
    /// Real signal dimensions (`Dims::Vector(w)` or `Dims::Matrix(rows, cols)`).
    pub dims: crate::blocksim::signal::Dims,
    /// Sample timestamps in seconds.
    pub times: Vec<f64>,
    /// Flattened sample values (`dims.len()` values per timestamp, column-major
    /// within each sample).
    pub values: Vec<f64>,
}

// ---------------------------------------------------------------- values

pub(super) fn chars(s: &str, cancel: &AtomicBool) -> Result<Array> {
    Ok(Array::Character(CharacterRow::from_text(s, cancel)?))
}
fn num(x: f64) -> Array {
    Array::Numeric(Matrix::scalar(x))
}
/// 1 x n row; 0 x 0 when empty (`[]`, as PortHandles lists show it).
fn row_or_empty(v: &[f64]) -> Result<Array> {
    if v.is_empty() {
        return Ok(Array::Numeric(Matrix::filled(0, 0, 0.)?));
    }
    Ok(Array::Numeric(Matrix::from_column_slice(1, v.len(), v)?))
}
/// 1 x n row, also when empty (1 x 0).
fn row(v: &[f64]) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_slice(1, v.len(), v)?))
}
fn column(v: &[f64]) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_slice(v.len(), 1, v)?))
}
pub(super) fn cell(
    rows: usize,
    cols: usize,
    items: Vec<Array>,
    cancel: &AtomicBool,
) -> Result<Array> {
    Ok(Array::Cell(CellArray::from_shared(
        rows,
        cols,
        items.into_iter().map(Arc::new).collect(),
        cancel,
    )?))
}
fn structure(fields: Vec<(String, Array)>, cancel: &AtomicBool) -> Result<Array> {
    let (names, slots): (Vec<_>, Vec<_>) =
        fields.into_iter().map(|(n, v)| (n, Arc::new(v))).unzip();
    Ok(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, cancel,
    )?))
}
fn on_off(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}
pub(super) fn into_value(a: Array) -> Value {
    match a {
        Array::Numeric(m) => Value::Matrix(m),
        Array::Logical(l) => Value::Logical(l),
        Array::Complex(c) => Value::Complex(c),
        other => Value::Container(other),
    }
}

fn text_of_array(a: &Array, cancel: &AtomicBool) -> Option<String> {
    match a {
        Array::Character(c) if c.rows() <= 1 => c.to_utf8(cancel).ok(),
        Array::Str(s) if s.len() == 1 => s.data()[0].as_deref().map(str::to_string),
        _ => None,
    }
}

/// Public block-diagram engine API used by the desktop UI and integration tests.
pub trait BlocksimExt {
    /// The desktop Block Diagram tool's read of the loaded block diagrams:
    /// model names, a copy of model `name` (skipped when `since` is the
    /// current revision) and the Registry revision.
    fn blocksim_snapshot(
        &mut self,
        name: Option<&str>,
        since: u64,
    ) -> crate::blocksim::registry::Snapshot;
    fn blocksim_registry_mut(&mut self) -> &mut crate::blocksim::Registry;
    fn blocksim_live(&mut self, model: &str) -> Result<Arc<crate::blocksim::live::Live>>;
    fn blocksim_run_live(&mut self, model: &str) -> Result<()>;
    fn blocksim_adopt_loaded(
        &mut self,
        diagram: crate::blocksim::Diagram,
        note_open: bool,
    ) -> Result<(usize, f64)>;
    fn blocksim_close_handle(&mut self, handle: f64) -> Result<()>;
    fn blocksim_discard_handle(&mut self, handle: f64) -> bool;
    fn blocksim_last_logs(&self, model: &str) -> Option<Vec<LoggedSignal>>;
}

pub trait BlocksimOpsExt {
    fn blocksim_reg(&self) -> &crate::blocksim::Registry;
    fn blocksim_reg_mut(&mut self) -> &mut crate::blocksim::Registry;
    fn bs_text(&self, v: &Value) -> Option<String>;
    fn bs_text_arg(&self, who: &str, what: &str, v: &Value) -> Result<String>;
    fn bs_numbers(&self, v: &Value) -> Option<Vec<f64>>;
    fn bs_object(&self, who: &str, v: &Value) -> Result<Obj>;
    fn blocksim_call(
        &mut self,
        name: &str,
        args: &[Value],
        nargout: usize,
        out: &mut Execution,
    ) -> Result<Option<Value>>;
    fn bs_close_handles(&mut self, handles: &[f64], out: &mut Execution) -> Result<()>;
    fn bs_model_arg(&self, who: &str, v: &Value) -> Result<usize>;
    fn bs_resolve_modelref_ports(&self, raw_name: &str, canonical: &str) -> library::PortCounts;
    fn bs_run_callback(
        &mut self,
        model: &str,
        callback: &str,
        code: &str,
        out: &mut Execution,
    ) -> Result<()>;
    fn bs_eval_value(&mut self, text: &str, out: &mut Execution) -> Result<Value>;
    fn bs_eval_base(&mut self, text: &str, out: &mut Execution) -> Result<Matrix>;
    fn bs_run(&mut self, m: usize, changes: RunChanges, out: &mut Execution) -> Result<Value>;
}

trait BlocksimPrivateExt {
    fn bs_objects(&self, who: &str, v: &Value) -> Result<(Vec<Obj>, usize, usize, bool)>;
    fn bs_new_system(&mut self, args: &[Value], nargout: usize) -> Result<Value>;
    fn bs_close_targets(&self, who: &str, v: &Value) -> Result<Vec<Obj>>;
    fn bs_close_system(&mut self, args: &[Value], out: &mut Execution) -> Result<Value>;
    fn bs_bdclose(&mut self, args: &[Value], out: &mut Execution) -> Result<Value>;
    fn bs_add_block(&mut self, args: &[Value], nargout: usize) -> Result<Value>;
    fn bs_on_off(&self, who: &str, key: &str, v: &Value) -> Result<bool>;
    fn bs_position(&self, v: &Value) -> Result<[f64; 4]>;
    fn bs_delete_block(&mut self, args: &[Value]) -> Result<Value>;
    fn bs_port_spec(&self, m: usize, scope: &str, spec: &str, source: bool) -> Result<PortRef>;
    fn bs_port_pairs(
        &self,
        who: &str,
        scope: (usize, &str),
        a: &Value,
        b: &Value,
    ) -> Result<Vec<(PortRef, PortRef)>>;
    fn bs_system_arg(&self, who: &str, v: &Value) -> Result<(usize, String)>;
    fn bs_add_line(&mut self, args: &[Value], nargout: usize) -> Result<Value>;
    fn bs_delete_line(&mut self, args: &[Value]) -> Result<Value>;
    fn bs_set_param(&mut self, args: &[Value], out: &mut Execution) -> Result<Value>;
    fn bs_set_one(&mut self, obj: Obj, key: &str, value: &Value) -> Result<()>;
    fn bs_get_param(&mut self, args: &[Value]) -> Result<Value>;
    fn bs_bdroot(&self, args: &[Value]) -> Result<Value>;
    fn bs_gcb(&self, args: &[Value]) -> Result<Value>;
    fn bs_find_system(&self, args: &[Value]) -> Result<Value>;
    fn bs_matches(
        &self,
        obj: Obj,
        key: &str,
        want: &Value,
        pattern: Option<&regex::Regex>,
        case: bool,
    ) -> bool;
    fn bs_shadow(
        &mut self,
        variables: &[(String, Array)],
        out: &mut Execution,
    ) -> Result<Vec<ShadowedVar>>;
    fn bs_unshadow(&mut self, saved: Vec<ShadowedVar>);
    fn bs_simulation_command(&mut self, m: usize, command: &str, out: &mut Execution)
    -> Result<()>;
    fn bs_logged_signal_from_element(&self, el: &Element) -> Option<LoggedSignal>;
    fn bs_sim(&mut self, args: &[Value], out: &mut Execution) -> Result<Value>;
    fn bs_run_with(
        &mut self,
        m: usize,
        changes: RunChanges,
        out: &mut Execution,
        mode: RunMode,
    ) -> Result<Value>;
    fn bs_run_inner(
        &mut self,
        m: usize,
        changes: RunChanges,
        out: &mut Execution,
        mode: RunMode,
    ) -> Result<Value>;
    fn bs_timeseries(&mut self, ts: super::timeseries::Timeseries) -> Result<Array>;
    fn bs_dataset(&mut self, d: output::Dataset) -> Result<Array>;
}

impl BlocksimExt for Engine {
    fn blocksim_snapshot(
        &mut self,
        name: Option<&str>,
        since: u64,
    ) -> crate::blocksim::registry::Snapshot {
        self.blocksim_reg_mut().snapshot(name, since)
    }

    /// Mutable access to the loaded block diagrams registry (desktop file
    /// open / legacy model conversion on the worker thread).
    fn blocksim_registry_mut(&mut self) -> &mut crate::blocksim::Registry {
        self.blocksim_reg_mut()
    }

    /// The Live of model `model` (made on first use): the desktop holds the
    /// `Arc`, reads status, time and traces from it each frame and sets its
    /// pause / stop flags, while its worker thread runs
    /// `set_param(model,'SimulationCommand','start')` (or
    /// [`Engine::blocksim_run_live`]).
    fn blocksim_live(&mut self, model: &str) -> Result<Arc<crate::blocksim::live::Live>> {
        if self.blocksim_reg().model_index(model).is_none() {
            return Err(format!("There is no model named '{model}' loaded."));
        }
        Ok(self.blocksim_reg_mut().live.attach(model))
    }

    /// Runs model `model` to the end with its Live attached, like
    /// set_param(model,'SimulationCommand','start'), for a worker thread.
    fn blocksim_run_live(&mut self, model: &str) -> Result<()> {
        let Some(m) = self.blocksim_reg().model_index(model) else {
            return Err(format!("There is no model named '{model}' loaded."));
        };
        let mut out = Execution::default();
        self.bs_simulation_command(m, "start", &mut out)
    }

    /// Adopts a loaded `Diagram` through the model load callback lifecycle
    /// (`PreLoadFcn` before adopt, `PostLoadFcn` after adopt), returning the
    /// adopted registry index and handle. If `PostLoadFcn` fails or cancels,
    /// the newly adopted handle is rolled back so no hidden model remains.
    fn blocksim_adopt_loaded(
        &mut self,
        mut diagram: crate::blocksim::Diagram,
        note_open: bool,
    ) -> Result<(usize, f64)> {
        self.check_cancel()?;
        super::blocksim_input::refresh_model_block_ports(self, &mut diagram, None)?;
        let name = diagram.name.clone();
        let preload = diagram
            .config
            .get("PreLoadFcn")
            .cloned()
            .unwrap_or_default();
        let postload = diagram
            .config
            .get("PostLoadFcn")
            .cloned()
            .unwrap_or_default();
        let mut out = Execution::default();
        self.bs_run_callback(&name, "PreLoadFcn", &preload, &mut out)?;
        self.check_cancel()?;
        let m = self.blocksim_reg_mut().adopt(diagram)?;
        let handle = self.blocksim_reg().diagrams[m].handle;
        if note_open {
            self.blocksim_reg_mut().note_open(m);
        }
        if let Err(err) = self.bs_run_callback(&name, "PostLoadFcn", &postload, &mut out) {
            self.blocksim_discard_handle(handle);
            return Err(err);
        }
        let Some(m) = self
            .blocksim_reg()
            .diagrams
            .iter()
            .position(|d| d.handle == handle)
        else {
            return Err(format!(
                "load_system: the block diagram '{name}' was closed while 'PostLoadFcn' ran."
            ));
        };
        if note_open {
            self.blocksim_reg_mut().note_open(m);
        }
        Ok((m, handle))
    }

    /// Closes a loaded model by handle through the normal close lifecycle
    /// (`CloseFcn`, live detach, and registry removal).
    fn blocksim_close_handle(&mut self, handle: f64) -> Result<()> {
        let mut out = Execution::default();
        self.bs_close_handles(&[handle], &mut out)
    }

    /// Silently unloads a model by handle without running `CloseFcn` (used to
    /// roll back a cancelled desktop open after worker adoption).
    fn blocksim_discard_handle(&mut self, handle: f64) -> bool {
        if let Some(m) = self
            .blocksim_reg()
            .diagrams
            .iter()
            .position(|d| d.handle == handle)
        {
            let name = self.blocksim_reg().diagrams[m].name.clone();
            self.blocksim_reg_mut().live.detach(&name);
            self.blocksim_reg_mut().close(m);
            true
        } else {
            false
        }
    }

    /// Reads the logged signals from the last finished run's `logsout` Dataset
    /// for `model`, returning `None` if `model` is not loaded or has no
    /// matching finished run output in the workspace.
    ///
    /// Reads the `SimulationOutput` placed in `out` by
    /// `set_param(model, 'SimulationCommand', 'start')` (or the
    /// `SignalLoggingName` workspace variable when `ReturnWorkspaceOutputs` is
    /// `'off'`) without changing solver or simulation state.
    fn blocksim_last_logs(&self, model: &str) -> Option<Vec<LoggedSignal>> {
        let m = self.blocksim_reg().model_index(model)?;
        let d = &self.blocksim_reg().diagrams[m];
        // Require that this model has been compiled/run at least once so a
        // never-run model cannot pick up another model's empty SimulationOutput.
        self.blocksim_reg().sorted_list(d.handle)?;
        let logging_name = d
            .config_key("SignalLoggingName")
            .map(|k| d.config[k].trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("logsout");
        let return_ws = d
            .config_key("ReturnWorkspaceOutputs")
            .map(|k| d.config[k].trim())
            .is_none_or(|v| !v.eq_ignore_ascii_case("off"));
        let prefix = format!("{model}/");
        let dataset_for_other_model = |sd: &SimData| -> bool {
            matches!(
                sd,
                SimData::Dataset { elements, .. }
                    if !elements.is_empty()
                        && elements.iter().all(|el| !el.block_path.starts_with(&prefix))
            )
        };
        let extract_dataset = |ds_arr: &Array| -> Option<Vec<LoggedSignal>> {
            let sd = sim_data_value(self, &Value::from(ds_arr.clone()))?;
            if dataset_for_other_model(&sd) {
                return None;
            }
            let SimData::Dataset { elements, .. } = sd.as_ref() else {
                return None;
            };
            let mut out = Vec::with_capacity(elements.len());
            for el in elements {
                if el.block_path.starts_with(&prefix)
                    && let Some(sig) = self.bs_logged_signal_from_element(el)
                {
                    out.push(sig);
                }
            }
            Some(out)
        };

        if return_ws {
            let out_arr = self.array("out")?;
            let sim_out =
                super::objects::obj_ext::<Arc<SimulationOutput>>(self, &Value::from(out_arr))?;
            if let Some(ds_arr) = sim_out.get(logging_name) {
                return extract_dataset(ds_arr);
            }
            // No logsout in SimulationOutput (either 0 logged signals or
            // SignalLogging 'off'). Ensure `out` did not come from another model.
            let other = sim_out.vars().iter().any(|(_, arr)| {
                sim_data_value(self, &Value::from(arr.clone()))
                    .is_some_and(|sd| dataset_for_other_model(&sd))
            });
            if other {
                return None;
            }
            return Some(Vec::new());
        }

        // ReturnWorkspaceOutputs is 'off': `logsout` lives directly in the base
        // workspace. Guard against returning a stale Dataset after logging is
        // disabled or cleared on all ports.
        let logging_on = d
            .config_key("SignalLogging")
            .map(|k| d.config[k].trim())
            .is_none_or(|v| v.eq_ignore_ascii_case("on"));
        let has_logged_port = logging_on
            && d.blocks
                .iter()
                .any(|b| b.ports.signals.iter().any(|(_, p)| p.logged));
        if !has_logged_port {
            return Some(Vec::new());
        }
        let ds_arr = self.array(logging_name)?;
        extract_dataset(&ds_arr)
    }
}

impl BlocksimOpsExt for Engine {
    fn blocksim_reg(&self) -> &crate::blocksim::Registry {
        self.ext_ref::<crate::blocksim::Registry>()
    }
    fn blocksim_reg_mut(&mut self) -> &mut crate::blocksim::Registry {
        self.ext_or_default::<crate::blocksim::Registry>()
    }

    fn bs_text(&self, v: &Value) -> Option<String> {
        match v {
            Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
            Value::Container(a) => text_of_array(a, &self.cancel),
            _ => None,
        }
    }

    fn bs_text_arg(&self, who: &str, what: &str, v: &Value) -> Result<String> {
        self.bs_text(v)
            .ok_or_else(|| format!("{who}: {what} must be a character vector or a string scalar."))
    }

    fn bs_numbers(&self, v: &Value) -> Option<Vec<f64>> {
        match v {
            Value::Matrix(m) => Some(m.data().to_vec()),
            Value::Logical(l) => l.to_numeric(&self.cancel).ok().map(|m| m.data().to_vec()),
            _ => None,
        }
    }

    fn bs_object(&self, who: &str, v: &Value) -> Result<Obj> {
        let (objs, ..) = self.bs_objects(who, v)?;
        match objs.as_slice() {
            [one] => Ok(*one),
            _ => Err(format!("{who}: expected one object.")),
        }
    }

    fn blocksim_call(
        &mut self,
        name: &str,
        args: &[Value],
        nargout: usize,
        out: &mut Execution,
    ) -> Result<Option<Value>> {
        // `sim` also simulates identified models, networks and MPC objects
        // (claimed before this point): a model name or handle comes here.
        if name == "sim"
            && args
                .first()
                .is_some_and(|v| self.bs_text(v).is_some() || matches!(v, Value::Matrix(_)))
        {
            self.check_cancel()?;
            let result = self.bs_sim(args, out);
            if result.is_err() {
                // The message of this error, not of an inner one it quotes.
                self.raised = None;
            }
            return result.map(Some);
        }
        // An array of Simulink.SimulationInput objects (one object comes
        // through its `sim` method).
        if name == "sim"
            && let Some(first) = args.first()
            && let Some((inputs, rows, cols)) = super::blocksim_input::sim_input_values(self, first)
        {
            self.check_cancel()?;
            let result = super::blocksim_input::sim(self, &inputs, rows, cols, &args[1..], out);
            if result.is_err() {
                self.raised = None;
            }
            return result.map(Some);
        }
        // stage 2 a1
        if super::blocksim_a1::NAMES.contains(&name) {
            self.check_cancel()?;
            return super::blocksim_a1::call(self, name, args, nargout).map(Some);
        }
        // stage 5 s5b: Stateflow API (`sfnew`, `sfroot`, `sfclose` and handle arrays)
        if super::blocksim_sf::NAMES.contains(&name) {
            self.check_cancel()?;
            return super::blocksim_sf::call(self, name, args, nargout, out).map(Some);
        }
        if let Some(value) = super::blocksim_sf::array_call(self, name, args)? {
            self.check_cancel()?;
            return Ok(Some(value));
        }
        if !NAMES.contains(&name) {
            return Ok(None);
        }
        self.check_cancel()?;
        let value = match name {
            "new_system" => self.bs_new_system(args, nargout)?,
            "close_system" => self.bs_close_system(args, out)?,
            "bdclose" => self.bs_bdclose(args, out)?,
            "bdIsLoaded" => bd_is_loaded(self, args)?,
            "add_block" => self.bs_add_block(args, nargout)?,
            "delete_block" => self.bs_delete_block(args)?,
            "add_line" => self.bs_add_line(args, nargout)?,
            "delete_line" => self.bs_delete_line(args)?,
            "set_param" => self.bs_set_param(args, out)?,
            "get_param" => self.bs_get_param(args)?,
            "bdroot" => self.bs_bdroot(args)?,
            "gcs" => {
                Engine::arity_check(name, args, &[0])?;
                let reg = self.blocksim_reg();
                Value::Text(
                    reg.current_system()
                        .map(|m| reg.diagrams[m].name.clone())
                        .unwrap_or_default(),
                )
            }
            "gcb" => self.bs_gcb(args)?,
            "save_system" => super::blocksim_input::save_system(self, args, nargout, out)?,
            "load_system" | "open_system" => {
                super::blocksim_input::load_system(self, name, args, nargout, out)?
            }
            _ => self.bs_find_system(args)?,
        };
        Ok(Some(value))
    }

    fn bs_close_handles(&mut self, handles: &[f64], out: &mut Execution) -> Result<()> {
        for h in handles {
            if let Some(m) = self
                .blocksim_reg()
                .diagrams
                .iter()
                .position(|d| d.handle == *h)
            {
                let name = self.blocksim_reg().diagrams[m].name.clone();
                let close_code = self.blocksim_reg().diagrams[m]
                    .config
                    .get("CloseFcn")
                    .cloned()
                    .unwrap_or_default();
                self.bs_run_callback(&name, "CloseFcn", &close_code, out)?;
                // Re-resolve by handle in case CloseFcn loaded or closed models.
                if let Some(m) = self
                    .blocksim_reg()
                    .diagrams
                    .iter()
                    .position(|d| d.handle == *h)
                {
                    // A model loaded again under this name starts without the
                    // old Live and Display values (holders keep their Arc).
                    let name = self.blocksim_reg().diagrams[m].name.clone();
                    self.blocksim_reg_mut().live.detach(&name);
                    self.blocksim_reg_mut().close(m);
                }
            }
        }
        Ok(())
    }

    fn bs_model_arg(&self, who: &str, v: &Value) -> Result<usize> {
        match self.bs_object(who, v)? {
            Obj::Model(m) => Ok(m),
            other => Err(format!(
                "{who}: '{}' is not a model (subsystems are not supported yet).",
                self.blocksim_reg().full_path(other)
            )),
        }
    }

    /// Resolves the root Inport and Outport counts of a referenced model
    /// (loaded in `self.blocksim` or on `self.file_directory` / search path)
    /// without mutating `self.blocksim`. Returns `(0, 0)` if not found.
    fn bs_resolve_modelref_ports(&self, raw_name: &str, canonical: &str) -> library::PortCounts {
        if canonical.is_empty() {
            return library::PortCounts::default();
        }
        match super::blocksim_input::resolve_modelref(self, raw_name, canonical) {
            Some(super::blocksim_input::ResolvedModelRef::Loaded(idx)) => {
                let d = &self.blocksim_reg().diagrams[idx];
                library::PortCounts {
                    inputs: d.inports().len(),
                    outputs: d.outports().len(),
                    state: 0,
                }
            }
            Some(super::blocksim_input::ResolvedModelRef::File(path)) => {
                let mut temp_handles = crate::blocksim::diagram::Handles::default();
                if let Ok(d) =
                    crate::blocksim::file::load_with_cancel(&path, &mut temp_handles, &self.cancel)
                {
                    library::PortCounts {
                        inputs: d.inports().len(),
                        outputs: d.outports().len(),
                        state: 0,
                    }
                } else {
                    library::PortCounts::default()
                }
            }
            None => library::PortCounts::default(),
        }
    }

    /// Evaluates a model callback (`PreLoadFcn`, `InitFcn`, `StopFcn`, ...) in
    /// the base workspace, bounded by [`MAX_CALLBACK_DEPTH`] and cancellation.
    fn bs_run_callback(
        &mut self,
        model: &str,
        callback: &str,
        code: &str,
        out: &mut Execution,
    ) -> Result<()> {
        if code.trim().is_empty() {
            return Ok(());
        }
        self.check_cancel()?;
        let _guard = match CallbackDepthGuard::enter(model, callback) {
            Ok(g) => g,
            Err(err) => {
                self.raised = None;
                return Err(err);
            }
        };
        let prev_current = self
            .blocksim_reg()
            .current_system()
            .map(|i| self.blocksim_reg().diagrams[i].handle);
        let model_handle = self
            .blocksim_reg()
            .model_index(model)
            .map(|i| self.blocksim_reg().diagrams[i].handle);
        if let (Some(mh), Some(m)) = (model_handle, self.blocksim_reg().model_index(model))
            && prev_current != Some(mh)
        {
            self.blocksim_reg_mut().set_current_system(m);
        }
        let result = self.eval_in_base(code, out);
        if let (Some(prev_h), Some(mh)) = (prev_current, model_handle)
            && prev_h != mh
            && self
                .blocksim_reg()
                .current_system()
                .is_some_and(|i| self.blocksim_reg().diagrams[i].handle == mh)
            && let Some(prev_m) = self
                .blocksim_reg()
                .diagrams
                .iter()
                .position(|d| d.handle == prev_h)
        {
            self.blocksim_reg_mut().set_current_system(prev_m);
        }
        if let Err(err) = result {
            self.raised = None;
            return Err(format!(
                "Error evaluating '{callback}' callback of block_diagram '{model}': {err}"
            ));
        }
        Ok(())
    }

    /// Evaluates text in the base workspace to a value of any class.
    fn bs_eval_value(&mut self, text: &str, out: &mut Execution) -> Result<Value> {
        let text = text.trim();
        if text.is_empty() {
            return Err("the value is empty".into());
        }
        let args = [Value::Text("base".into()), Value::Text(text.into())];
        match self.lng_call("evalin", &args, out)? {
            Some(Value::Void) | None => Err("the expression gives no value".into()),
            Some(value) => Ok(value),
        }
    }

    /// Evaluates dialog text in the base workspace to a real double array.
    fn bs_eval_base(&mut self, text: &str, out: &mut Execution) -> Result<Matrix> {
        if let Some(x) = plain_number(text.trim()) {
            return Ok(Matrix::scalar(x));
        }
        match self.bs_eval_value(text, out)? {
            Value::Matrix(m) => Ok(m),
            Value::Logical(l) => l.to_numeric(&self.cancel),
            Value::Complex(_) => Err("complex values are not supported yet".into()),
            _ => Err(
                "the value must be a real double or logical array (other data types are not supported yet)"
                    .into(),
            ),
        }
    }

    /// One run of model `m` with the changes of this run.
    fn bs_run(&mut self, m: usize, changes: RunChanges, out: &mut Execution) -> Result<Value> {
        self.bs_run_with(m, changes, out, RunMode::Sim)
    }
}

/// The masked subsystems `find_system` looks into (LookUnderMasks).
#[derive(Clone, Copy, PartialEq)]
enum LookUnderMasks {
    None,
    /// Masks that only draw an icon (the default).
    Graphical,
    /// Those, and masks that only run initialization commands.
    Functional,
    All,
}

impl LookUnderMasks {
    fn from_text(text: &str) -> Result<Self> {
        Ok(match text.to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "graphical" | "off" => Self::Graphical,
            "functional" => Self::Functional,
            "all" | "on" => Self::All,
            _ => {
                return Err(format!(
                    "find_system: LookUnderMasks must be 'none', 'graphical', 'functional' or 'all', not '{text}'."
                ));
            }
        })
    }
    /// Whether the search goes into the subsystem `b`.
    fn opens(self, b: &BlockRec) -> bool {
        let text = |name: &str| b.param(name).unwrap_or("").trim();
        if !text("Mask").eq_ignore_ascii_case("on") {
            return true;
        }
        let dialog = !text("MaskVariables").is_empty() || !text("MaskPromptString").is_empty();
        let commands = !text("MaskInitialization").is_empty();
        match self {
            Self::None => false,
            Self::Graphical => !dialog && !commands,
            Self::Functional => !dialog,
            Self::All => true,
        }
    }
}

/// Appends what lies below `root`, down to `depth` levels (the blocks of a
/// system are one level below it): the blocks in the order of the diagram,
/// then the lines of the same systems if `lines` is set.
fn objects_below(
    reg: &Registry,
    root: Obj,
    depth: usize,
    masks: LookUnderMasks,
    lines: bool,
    found: &mut Vec<Obj>,
) {
    let opens = |b: &BlockRec| crate::blocksim::blocks::p1::is_subsystem(b) && masks.opens(b);
    let (m, start) = match root {
        Obj::Model(m) => (m, String::new()),
        Obj::Block(m, b) if opens(&reg.diagrams[m].blocks[b]) => (m, reg.diagrams[m].inner_path(b)),
        _ => return,
    };
    let d = &reg.diagrams[m];
    let mut children: std::collections::HashMap<&str, Vec<usize>> = Default::default();
    for (b, block) in d.blocks.iter().enumerate() {
        children.entry(&block.parent).or_default().push(b);
    }
    let mut inside = vec![false; d.blocks.len()];
    let mut systems = vec![start];
    for _ in 0..depth {
        let mut next = Vec::new();
        for system in &systems {
            // Taken out, so no system is visited twice.
            for b in children.remove(system.as_str()).unwrap_or_default() {
                inside[b] = true;
                if opens(&d.blocks[b]) {
                    next.push(d.inner_path(b));
                }
            }
        }
        if next.is_empty() {
            break;
        }
        systems = next;
    }
    found.extend(
        (0..d.blocks.len())
            .filter(|&b| inside[b])
            .map(|b| Obj::Block(m, b)),
    );
    if lines {
        let shown = |l: &usize| inside[d.lines[*l].src.block];
        found.extend((0..d.lines.len()).filter(shown).map(|l| Obj::Line(m, l)));
    }
}

impl BlocksimPrivateExt for Engine {
    /// Objects named by a path, a cell array of paths or an array of handles,
    /// with the shape of the argument.
    fn bs_objects(&self, who: &str, v: &Value) -> Result<(Vec<Obj>, usize, usize, bool)> {
        let reg = self.blocksim_reg();
        if let Some(path) = self.bs_text(v) {
            return Ok((vec![reg.resolve_path(&path)?], 1, 1, false));
        }
        if let Some(handles) = self.bs_numbers(v) {
            if handles.len() > MAX_OBJECTS {
                return Err(format!("{who}: too many handles."));
            }
            let (r, c) = match v {
                Value::Matrix(m) => (m.rows(), m.cols()),
                _ => (1, handles.len()),
            };
            let objs = handles
                .iter()
                .map(|&h| reg.resolve_handle(h))
                .collect::<Result<Vec<_>>>()?;
            return Ok((objs, r, c, true));
        }
        if let Value::Container(Array::Cell(c)) = v {
            let mut objs = Vec::with_capacity(c.len());
            for i in 0..c.len() {
                let path = text_of_array(c.get_linear(i)?, &self.cancel)
                    .ok_or_else(|| format!("{who}: each cell must hold a block or model path."))?;
                objs.push(reg.resolve_path(&path)?);
            }
            return Ok((objs, c.rows(), c.cols(), false));
        }
        Err(format!(
            "{who}: the object must be a path, a cell array of paths or a handle."
        ))
    }

    fn bs_new_system(&mut self, args: &[Value], nargout: usize) -> Result<Value> {
        if args.len() > 2 {
            return Err(
                "new_system: use new_system, new_system(name) or new_system(name, 'Model').".into(),
            );
        }
        let name = match args.first() {
            Some(v) => self.bs_text_arg("new_system", "the model name", v)?,
            None => self.blocksim_reg().untitled_name(),
        };
        if let Some(v) = args.get(1) {
            let kind = self.bs_text_arg("new_system", "the system type", v)?;
            if !kind.eq_ignore_ascii_case("model") {
                return Err(format!(
                    "new_system: system type '{kind}' is not supported yet; use 'Model'."
                ));
            }
        }
        let m = self.blocksim_reg_mut().new_model(&name)?;
        Ok(if nargout > 0 {
            Value::Matrix(Matrix::scalar(self.blocksim_reg().diagrams[m].handle))
        } else {
            Value::Void
        })
    }

    /// Model indices named by close_system/bdclose arguments (blocks name
    /// their model only for bdclose).
    fn bs_close_targets(&self, who: &str, v: &Value) -> Result<Vec<Obj>> {
        let (objs, ..) = self.bs_objects(who, v)?;
        Ok(objs)
    }

    fn bs_close_system(&mut self, args: &[Value], out: &mut Execution) -> Result<Value> {
        let targets = match args.first() {
            None => match self.blocksim_reg().current_system() {
                Some(m) => vec![Obj::Model(m)],
                None => return Ok(Value::Void),
            },
            Some(v) => self.bs_close_targets("close_system", v)?,
        };
        // The save flag, or the name or file to save the model as.
        let mut save_as = None;
        let save = match args.get(1) {
            None => None,
            Some(v) => {
                if let Some(name) = self.bs_text(v) {
                    save_as = Some(name);
                    Some(true)
                } else {
                    match self.bs_numbers(v).as_deref() {
                        Some([x]) if *x == 0. => Some(false),
                        Some([x]) if *x == 1. => Some(true),
                        _ => return Err("close_system: the save flag must be 0 or 1.".into()),
                    }
                }
            }
        };
        if args.len() > 2 && !args.len().is_multiple_of(2) {
            return Err("close_system: options must be name-value pairs.".into());
        }
        let mut handles = Vec::new();
        for obj in &targets {
            // Closing a block closes its dialog box: nothing to do here.
            let Obj::Model(m) = *obj else { continue };
            let d = &self.blocksim_reg().diagrams[m];
            if save.is_none() && d.dirty {
                return Err(format!(
                    "The model '{}' has unsaved changes. Use close_system('{}', 1) to save it first, or close_system('{}', 0) to close it without saving.",
                    d.name, d.name, d.name
                ));
            }
            handles.push(d.handle);
        }
        if save == Some(true) {
            if save_as.is_some() && handles.len() != 1 {
                return Err("close_system: a new name saves one model.".into());
            }
            // Every model is saved before the first one closes.
            for h in &handles {
                super::blocksim_input::save_model(self, *h, save_as.as_deref(), out)?;
            }
        }
        self.bs_close_handles(&handles, out)?;
        Ok(Value::Void)
    }

    fn bs_bdclose(&mut self, args: &[Value], out: &mut Execution) -> Result<Value> {
        Engine::arity_check("bdclose", args, &[0, 1])?;
        let handles: Vec<f64> = match args.first() {
            None => self
                .blocksim_reg()
                .current_system()
                .map(|m| vec![self.blocksim_reg().diagrams[m].handle])
                .unwrap_or_default(),
            Some(v)
                if self
                    .bs_text(v)
                    .is_some_and(|t| t.eq_ignore_ascii_case("all")) =>
            {
                self.blocksim_reg()
                    .diagrams
                    .iter()
                    .map(|d| d.handle)
                    .collect()
            }
            Some(v) => self
                .bs_close_targets("bdclose", v)?
                .into_iter()
                .map(|o| self.blocksim_reg().diagrams[o.model()].handle)
                .collect(),
        };
        self.bs_close_handles(&handles, out)?;
        Ok(Value::Void)
    }

    fn bs_add_block(&mut self, args: &[Value], nargout: usize) -> Result<Value> {
        if args.len() < 2 || !args.len().is_multiple_of(2) {
            return Err(
                "add_block: use add_block(source, destination) followed by name-value pairs."
                    .into(),
            );
        }
        // The source: a library path, a block in a loaded model, or its handle.
        let mut from_row = None;
        let mut copy = if let Some(src) = self.bs_text(&args[0]) {
            if src.starts_with("simulink/")
                || src.starts_with("built-in/")
                || src.starts_with("sflib/")
            {
                let row = library::lookup(&src)?;
                from_row = Some(row.name);
                BlockTree::from(BlockRec::from_library(row, row.name))
            } else {
                match self.blocksim_reg().resolve_path(&src) {
                    Ok(Obj::Block(m, b)) => self.blocksim_reg().diagrams[m].copy_tree(b),
                    Ok(_) => return Err(format!("add_block: the source '{src}' is not a block.")),
                    Err(_) => {
                        return Err(format!(
                            "There is no block named '{src}' in the library or in a loaded model."
                        ));
                    }
                }
            }
        } else {
            match self.bs_object("add_block", &args[0])? {
                Obj::Block(m, b) => self.blocksim_reg().diagrams[m].copy_tree(b),
                _ => return Err("add_block: the source handle is not a block.".into()),
            }
        };
        let dest = self.bs_text_arg("add_block", "the destination", &args[1])?;
        let parts = split_path(&dest);
        if parts.len() < 2 {
            return Err(format!(
                "add_block: the destination '{dest}' must be a path such as 'model/Block name'."
            ));
        }
        let m = self
            .blocksim_reg()
            .model_index(&parts[0])
            .ok_or_else(|| invalid_name(&parts[0]))?;
        let mut scope = String::new();
        if parts.len() > 2 {
            let parent = dest[..dest.len() - escape_len(&parts[parts.len() - 1]) - 1].to_string();
            match self.blocksim_reg().resolve_path(&parent) {
                Ok(Obj::Block(pm, s))
                    if pm == m
                        && crate::blocksim::blocks::p1::is_subsystem(
                            &self.blocksim_reg().diagrams[m].blocks[s],
                        ) =>
                {
                    scope = self.blocksim_reg().diagrams[m].inner_path(s);
                }
                _ => {
                    return Err(format!(
                        "add_block: '{parent}' is not a system that can hold blocks."
                    ));
                }
            }
        }
        let leaf = parts[parts.len() - 1].clone();
        let mut unique = false;
        let mut position = None;
        let mut rest = Vec::new();
        for pair in args[2..].chunks(2) {
            let key = self.bs_text_arg("add_block", "a parameter name", &pair[0])?;
            if key.eq_ignore_ascii_case("MakeNameUnique") {
                unique = self.bs_on_off("add_block", &key, &pair[1])?;
            } else if key.eq_ignore_ascii_case("CopyOption") {
                self.bs_text_arg("add_block", "CopyOption", &pair[1])?;
            } else if key.eq_ignore_ascii_case("Position") {
                position = Some(self.bs_position(&pair[1])?);
            } else {
                rest.push((key, pair[1].clone()));
            }
        }
        let d = &self.blocksim_reg().diagrams[m];
        let name = if unique {
            d.unique_name_in(&scope, &leaf)
        } else {
            leaf
        };
        let was_dirty = d.dirty;
        let rec = copy.top_mut();
        rec.name = name;
        rec.parent = scope;
        if let Some(p) = position {
            rec.position = p;
        }
        let reg = self.blocksim_reg_mut();
        let b = reg.diagrams[m].insert_tree(copy, &mut reg.handles)?;
        if let Some(row) = from_row {
            let h = reg.diagrams[m].blocks[b].handle;
            if let Err(e) = crate::blocksim::blocks::p1::populate(
                &mut reg.diagrams[m],
                b,
                row,
                &mut reg.handles,
            ) {
                if let Some(b) = reg.diagrams[m].block_by_handle(h) {
                    reg.diagrams[m].delete_block(b);
                }
                return Err(e);
            }
        }
        for (key, value) in &rest {
            if let Err(e) = self.bs_set_one(Obj::Block(m, b), key, value) {
                let d = &mut self.blocksim_reg_mut().diagrams[m];
                d.delete_block(b);
                d.dirty = was_dirty;
                return Err(e);
            }
        }
        self.blocksim_reg_mut().set_current_block(m, b);
        Ok(if nargout > 0 {
            Value::Matrix(Matrix::scalar(
                self.blocksim_reg().diagrams[m].blocks[b].handle,
            ))
        } else {
            Value::Void
        })
    }

    fn bs_on_off(&self, who: &str, key: &str, v: &Value) -> Result<bool> {
        match self.bs_text(v).as_deref() {
            Some(t) if t.eq_ignore_ascii_case("on") => Ok(true),
            Some(t) if t.eq_ignore_ascii_case("off") => Ok(false),
            _ => Err(format!("{who}: '{key}' must be 'on' or 'off'.")),
        }
    }

    fn bs_position(&self, v: &Value) -> Result<[f64; 4]> {
        match self.bs_numbers(v).as_deref() {
            Some(&[a, b, c, d]) if [a, b, c, d].iter().all(|x| x.abs() <= 32767.) => {
                Ok([a, b, c, d])
            }
            _ => Err("Position must be a vector [left top right bottom] of finite values within +-32767.".into()),
        }
    }

    fn bs_delete_block(&mut self, args: &[Value]) -> Result<Value> {
        Engine::arity_check("delete_block", args, &[1])?;
        let (objs, ..) = self.bs_objects("delete_block", &args[0])?;
        let mut handles = Vec::new();
        for obj in objs {
            match obj {
                Obj::Block(m, b) => handles.push(self.blocksim_reg().diagrams[m].blocks[b].handle),
                other => {
                    return Err(format!(
                        "delete_block: '{}' is not a block.",
                        self.blocksim_reg().full_path(other)
                    ));
                }
            }
        }
        for h in handles {
            if let Ok(Obj::Block(m, b)) = self.blocksim_reg().resolve_handle(h) {
                self.blocksim_reg_mut().diagrams[m].delete_block(b);
            }
        }
        Ok(Value::Void)
    }

    /// `Block/1` (or `Block/State` for a source) inside model `m`.
    fn bs_port_spec(&self, m: usize, scope: &str, spec: &str, source: bool) -> Result<PortRef> {
        let d = &self.blocksim_reg().diagrams[m];
        let bad = || {
            format!(
                "Invalid port '{spec}' in '{}': use 'Block name/port number'.",
                d.name
            )
        };
        let (block, port) = spec.rsplit_once('/').ok_or_else(bad)?;
        let parts = split_path(block);
        let [block] = parts.as_slice() else {
            return Err(bad());
        };
        let b = d.block_in(scope, block).ok_or_else(|| {
            let system = if scope.is_empty() {
                d.name.clone()
            } else {
                format!("{}/{scope}", d.name)
            };
            invalid_name(&format!("{system}/{}", block.replace('/', "//")))
        })?;
        if !source && let Some(n) = crate::blocksim::blocks::p1::control_port(d, b, port) {
            return Ok(PortRef {
                block: b,
                port: n,
                kind: PortKind::Inport,
            });
        }
        if source && port.eq_ignore_ascii_case("state") {
            return Ok(PortRef {
                block: b,
                port: 1,
                kind: PortKind::State,
            });
        }
        let n: usize = port
            .trim()
            .parse()
            .map_err(|_| format!("'{}' has no port '{port}'.", d.block_path(b)))?;
        Ok(PortRef {
            block: b,
            port: n,
            kind: if source {
                PortKind::Outport
            } else {
                PortKind::Inport
            },
        })
    }

    /// The port pairs of add_line/delete_line: text specs, cells of text
    /// specs, or port handles.
    fn bs_port_pairs(
        &self,
        who: &str,
        (m, scope): (usize, &str),
        a: &Value,
        b: &Value,
    ) -> Result<Vec<(PortRef, PortRef)>> {
        let texts = |v: &Value| -> Option<Vec<String>> {
            if let Some(t) = self.bs_text(v) {
                return Some(vec![t]);
            }
            let Value::Container(Array::Cell(c)) = v else {
                return None;
            };
            (0..c.len())
                .map(|i| {
                    c.get_linear(i)
                        .ok()
                        .and_then(|x| text_of_array(x, &self.cancel))
                })
                .collect()
        };
        if let (Some(src), Some(dst)) = (texts(a), texts(b)) {
            if src.len() != dst.len() {
                return Err(format!("{who}: give as many sources as destinations."));
            }
            return src
                .iter()
                .zip(&dst)
                .map(|(s, d)| {
                    Ok((
                        self.bs_port_spec(m, scope, s, true)?,
                        self.bs_port_spec(m, scope, d, false)?,
                    ))
                })
                .collect();
        }
        if let (Some(src), Some(dst)) = (self.bs_numbers(a), self.bs_numbers(b)) {
            if src.len() != dst.len() {
                return Err(format!(
                    "{who}: give as many source ports as destination ports."
                ));
            }
            let d = &self.blocksim_reg().diagrams[m];
            let port = |h: f64| {
                d.port_by_handle(h)
                    .ok_or_else(|| format!("{who}: {h} is not a port handle in '{}'.", d.name))
            };
            return src
                .iter()
                .zip(&dst)
                .map(|(s, t)| Ok((port(*s)?, port(*t)?)))
                .collect();
        }
        Err(format!(
            "{who}: name the ports as 'Block/1' text or give port handles (line points are not supported yet)."
        ))
    }

    /// A model or a subsystem in it: (model, path of the subsystem inside
    /// the model, "" for the model).
    fn bs_system_arg(&self, who: &str, v: &Value) -> Result<(usize, String)> {
        match self.bs_object(who, v)? {
            Obj::Model(m) => Ok((m, String::new())),
            Obj::Block(m, b)
                if crate::blocksim::blocks::p1::is_subsystem(
                    &self.blocksim_reg().diagrams[m].blocks[b],
                ) =>
            {
                Ok((m, self.blocksim_reg().diagrams[m].inner_path(b)))
            }
            other => Err(format!(
                "{who}: '{}' is not a model or a subsystem.",
                self.blocksim_reg().full_path(other)
            )),
        }
    }

    fn bs_add_line(&mut self, args: &[Value], nargout: usize) -> Result<Value> {
        if args.len() < 3 || args.len().is_multiple_of(2) {
            return Err("add_line: use add_line(sys, 'Out/1', 'In/1') or add_line(sys, outPort, inPort), then name-value pairs.".into());
        }
        let (m, scope) = self.bs_system_arg("add_line", &args[0])?;
        for pair in args[3..].chunks(2) {
            let key = self.bs_text_arg("add_line", "an option name", &pair[0])?;
            if !key.eq_ignore_ascii_case("autorouting") {
                return Err(format!("add_line: unknown option '{key}'."));
            }
            self.bs_text_arg("add_line", "autorouting", &pair[1])?;
        }
        let pairs = self.bs_port_pairs("add_line", (m, &scope), &args[1], &args[2])?;
        let mut handles = Vec::with_capacity(pairs.len());
        for (src, dst) in pairs {
            let reg = self.blocksim_reg_mut();
            handles.push(reg.diagrams[m].connect(src, dst, &mut reg.handles)?);
        }
        if nargout == 0 {
            return Ok(Value::Void);
        }
        Ok(into_value(column(&handles)?))
    }

    fn bs_delete_line(&mut self, args: &[Value]) -> Result<Value> {
        Engine::arity_check("delete_line", args, &[1, 3])?;
        if args.len() == 1 {
            let (objs, ..) = self.bs_objects("delete_line", &args[0])?;
            let mut handles = Vec::new();
            for obj in objs {
                match obj {
                    Obj::Line(..) => handles.push(self.blocksim_reg().handle_of(obj)),
                    _ => return Err("delete_line: the handle is not a line.".into()),
                }
            }
            for h in handles {
                if let Ok(Obj::Line(m, l)) = self.blocksim_reg().resolve_handle(h) {
                    self.blocksim_reg_mut().diagrams[m].delete_line(l);
                }
            }
            return Ok(Value::Void);
        }
        let (m, scope) = self.bs_system_arg("delete_line", &args[0])?;
        for (src, dst) in self.bs_port_pairs("delete_line", (m, &scope), &args[1], &args[2])? {
            self.blocksim_reg_mut().diagrams[m].disconnect(src, dst)?;
        }
        Ok(Value::Void)
    }

    fn bs_set_param(&mut self, args: &[Value], out: &mut Execution) -> Result<Value> {
        if args.len() < 3 || args.len().is_multiple_of(2) {
            return Err("set_param: use set_param(object, name, value, ...).".into());
        }
        let mut obj = self.bs_object("set_param", &args[0])?;
        // Several pairs are all or nothing: a bad later pair puts the model
        // back as it was, so the earlier pairs are not left half applied.
        // A SimulationCommand pair runs MATLAB and may load or close models,
        // so calls with one keep the pair-by-pair behaviour.
        let has_command = args[1..].chunks(2).any(|pair| {
            self.bs_text(&pair[0])
                .is_some_and(|k| k.eq_ignore_ascii_case("SimulationCommand"))
        });
        if args.len() > 3 && !has_command {
            let m = obj.model();
            let saved = (
                self.blocksim_reg().diagrams[m].clone(),
                self.blocksim_reg().handles.clone(),
            );
            for pair in args[1..].chunks(2) {
                let applied = self
                    .bs_text_arg("set_param", "a parameter name", &pair[0])
                    .and_then(|key| self.bs_set_one(obj, &key, &pair[1]));
                if let Err(err) = applied {
                    {
                        let reg = self.blocksim_reg_mut();
                        (reg.diagrams[m], reg.handles) = saved;
                    }
                    return Err(err);
                }
            }
            if let Obj::Block(m, b) = obj {
                self.blocksim_reg_mut().set_current_block(m, b);
            }
            return Ok(Value::Void);
        }
        for pair in args[1..].chunks(2) {
            let key = self.bs_text_arg("set_param", "a parameter name", &pair[0])?;
            if key.eq_ignore_ascii_case("SimulationCommand") {
                let Obj::Model(m) = obj else {
                    return Err(format!(
                        "set_param: SimulationCommand is a parameter of a block diagram, not of '{}'.",
                        self.blocksim_reg().full_path(obj)
                    ));
                };
                let name = self.blocksim_reg().diagrams[m].name.clone();
                let command = self.bs_text(&pair[1]).ok_or_else(|| {
                    format!(
                        "set_param: the SimulationCommand value for block diagram '{name}' must be a character vector or a string scalar."
                    )
                })?;
                if let Err(err) = self.bs_simulation_command(m, &command, out) {
                    // The message of this error, as sim reports it.
                    self.raised = None;
                    return Err(err);
                }
                // start and update evaluate dialog functions, which run
                // MATLAB and may close this model (bdclose in a callback)
                // or load another one: the diagram indices move, so
                // resolve this model by name again for the next pair. A
                // closed model is an error, not a panic on a stale index
                // or the edit of whatever model now sits at it.
                let Some(m) = self.blocksim_reg().model_index(&name) else {
                    return Err(format!(
                        "set_param: the block diagram '{name}' was closed while '{command}' ran; it can no longer be set."
                    ));
                };
                obj = Obj::Model(m);
                continue;
            }
            self.bs_set_one(obj, &key, &pair[1])?;
        }
        if let Obj::Block(m, b) = obj {
            self.blocksim_reg_mut().set_current_block(m, b);
        }
        Ok(Value::Void)
    }

    fn bs_set_one(&mut self, obj: Obj, key: &str, value: &Value) -> Result<()> {
        let path = self.blocksim_reg().full_path(obj);
        let text = |e: &Engine, what: &str| {
            e.bs_text(value).ok_or_else(|| {
                format!("Invalid setting for '{what}' of '{path}': the value must be a character vector or a string scalar.")
            })
        };
        match obj {
            Obj::Model(m) => {
                if key.eq_ignore_ascii_case("Dirty") {
                    let on = self.bs_on_off("set_param", "Dirty", value)?;
                    self.blocksim_reg_mut().diagrams[m].dirty = on;
                    return Ok(());
                }
                if key.eq_ignore_ascii_case("SortedOrder") {
                    let on = self.bs_on_off("set_param", "SortedOrder", value)?;
                    return self.blocksim_reg_mut().diagrams[m]
                        .set_config("SortedOrder", on_off(on));
                }
                if let Some(k) = self.blocksim_reg().diagrams[m].config_key(key) {
                    let k = k.to_string();
                    let v = text(self, &k)?;
                    return self.blocksim_reg_mut().diagrams[m].set_config(&k, &v);
                }
                if let Some(k) = MODEL_OBJECT
                    .iter()
                    .find(|(n, ..)| n.eq_ignore_ascii_case(key))
                {
                    return Err(format!("'{}' of block diagram '{path}' is read-only.", k.0));
                }
                Err(format!(
                    "block diagram '{path}' does not have a parameter named '{key}'."
                ))
            }
            Obj::Block(m, b) => {
                let block = &self.blocksim_reg().diagrams[m].blocks[b];
                if key.eq_ignore_ascii_case("Name") {
                    let v = text(self, "Name")?;
                    return self.blocksim_reg_mut().diagrams[m].rename_block(b, &v);
                }
                if key.eq_ignore_ascii_case("Position") {
                    let p = self
                        .bs_position(value)
                        .map_err(|e| format!("'{path}': {e}"))?;
                    self.blocksim_reg_mut().diagrams[m].set_position(b, p);
                    return Ok(());
                }
                if let Some(k) = block.param_index(key) {
                    let name = block.params[k].0.clone();
                    let is_modelref = block.block_type == "ModelReference";
                    let is_msfcn = block.block_type == "M-S-Function";
                    let v = if name == "VariantControls"
                        && let Value::Container(Array::Cell(c)) = value
                    {
                        let mut entries = Vec::with_capacity(c.len());
                        for i in 0..c.len() {
                            let item = text_of_array(c.get_linear(i)?, &self.cancel).ok_or_else(
                                || {
                                    format!(
                                        "Invalid setting for 'VariantControls' of '{path}': each cell must be a character vector or a string scalar."
                                    )
                                },
                            )?;
                            entries.push(item);
                        }
                        crate::blocksim::blocks::s4_variant::format_variant_controls(&entries)
                    } else if is_modelref
                        && name == "ParameterArgumentValues"
                        && let Value::Container(Array::Struct(s)) = value
                    {
                        format_param_arg_struct(self, &path, s)?
                    } else {
                        text(self, &name)?
                    };
                    if is_modelref && matches!(name.as_str(), "ModelName" | "ModelNameDialog") {
                        let trimmed = v.trim();
                        let canonical =
                            crate::blocksim::blocks::s4_modelref::normalize_model_name(trimmed);
                        let counts = self.bs_resolve_modelref_ports(trimmed, &canonical);
                        let reg = self.blocksim_reg_mut();
                        reg.diagrams[m].set_block_param(
                            b,
                            "ModelName",
                            &canonical,
                            &mut reg.handles,
                        )?;
                        reg.diagrams[m].set_block_param(
                            b,
                            "ModelNameDialog",
                            trimmed,
                            &mut reg.handles,
                        )?;
                        reg.diagrams[m].set_block_port_counts(b, counts, &mut reg.handles);
                        return Ok(());
                    }
                    let reg = self.blocksim_reg_mut();
                    reg.diagrams[m].set_block_param(b, &name, &v, &mut reg.handles)?;
                    if is_msfcn && matches!(name.as_str(), "FunctionName" | "Parameters") {
                        sync_msfcn_ports(self, m, b);
                    }
                    return Ok(());
                }
                if let Some(k) = block.attr_index(key) {
                    let name = block.attrs[k].0.clone();
                    let v = text(self, &name)?;
                    return self.blocksim_reg_mut().diagrams[m].set_block_attr(b, k, &v);
                }
                if let Some(k) = BLOCK_OBJECT
                    .iter()
                    .find(|(n, ..)| n.eq_ignore_ascii_case(key))
                {
                    return Err(format!("'{}' of block '{path}' is read-only.", k.0));
                }
                if let Some((name, slot)) = mask_slot(block, key) {
                    let mut values: Vec<String> = block
                        .param("MaskValueString")
                        .unwrap_or("")
                        .split('|')
                        .map(str::to_string)
                        .collect();
                    let v = text(self, &name)?;
                    if v.contains('|') {
                        return Err(format!(
                            "Invalid setting for '{name}' of '{path}': the value of a mask parameter cannot contain '|', which separates the values in MaskValueString."
                        ));
                    }
                    if values.len() < slot {
                        values.resize(slot, String::new());
                    }
                    values[slot - 1] = v;
                    let reg = self.blocksim_reg_mut();
                    reg.diagrams[m].set_block_param(
                        b,
                        "MaskValueString",
                        &values.join("|"),
                        &mut reg.handles,
                    )?;
                    return Ok(());
                }
                Err(format!(
                    "'{path}' ({} block) does not have a parameter named '{key}'.",
                    block.block_type
                ))
            }
            Obj::Line(m, l) => {
                let src = self.blocksim_reg().diagrams[m].lines[l].src;
                if key.eq_ignore_ascii_case("Name") {
                    let v = text(self, "Name")?;
                    return self.blocksim_reg_mut().diagrams[m].set_signal(src, |p| p.name = v);
                }
                Err(format!(
                    "set_param: a line of '{path}' has no settable parameter named '{key}'; a line has Name (the signal name)."
                ))
            }
            Obj::Port(m, p) => {
                if key.eq_ignore_ascii_case("DataLogging") {
                    let on = self.bs_on_off("set_param", "DataLogging", value)?;
                    return self.blocksim_reg_mut().diagrams[m].set_signal(p, |s| s.logged = on);
                }
                if key.eq_ignore_ascii_case("Name") {
                    let v = text(self, "Name")?;
                    return self.blocksim_reg_mut().diagrams[m].set_signal(p, |s| s.name = v);
                }
                Err(format!(
                    "set_param: a port of '{path}' has no settable parameter named '{key}'; an output port has DataLogging and Name (the signal name)."
                ))
            }
        }
    }

    fn bs_get_param(&mut self, args: &[Value]) -> Result<Value> {
        Engine::arity_check("get_param", args, &[2])?;
        let key = self.bs_text_arg("get_param", "the parameter name", &args[1])?;
        if key.eq_ignore_ascii_case("ModelWorkspace") {
            let Obj::Model(m) = self.bs_object("get_param", &args[0])? else {
                return Err("get_param: ModelWorkspace is a model parameter.".into());
            };
            let handle = self.blocksim_reg().diagrams[m].handle;
            return model_workspace_new(self, handle);
        }
        let as_cell = matches!(args[0], Value::Container(Array::Cell(_)));
        let (objs, r, c, _) = self.bs_objects("get_param", &args[0])?;
        let values = objs
            .iter()
            .map(|&o| get_value(self.blocksim_reg(), o, &key, &self.cancel))
            .collect::<Result<Vec<_>>>()?;
        if !as_cell && values.len() == 1 {
            return Ok(into_value(values.into_iter().next().unwrap()));
        }
        Ok(into_value(cell(r, c, values, &self.cancel)?))
    }

    fn bs_bdroot(&self, args: &[Value]) -> Result<Value> {
        Engine::arity_check("bdroot", args, &[0, 1])?;
        let reg = self.blocksim_reg();
        let Some(v) = args.first() else {
            return Ok(Value::Text(
                reg.current_system()
                    .map(|m| reg.diagrams[m].name.clone())
                    .unwrap_or_default(),
            ));
        };
        let (objs, r, c, handles) = self.bs_objects("bdroot", v)?;
        if handles {
            let hs: Vec<f64> = objs
                .iter()
                .map(|o| reg.diagrams[o.model()].handle)
                .collect();
            return Ok(Value::Matrix(Matrix::from_column_slice(r, c, &hs)?));
        }
        let names = objs
            .iter()
            .map(|o| chars(&reg.diagrams[o.model()].name, &self.cancel))
            .collect::<Result<Vec<_>>>()?;
        if matches!(v, Value::Container(Array::Cell(_))) {
            return Ok(into_value(cell(r, c, names, &self.cancel)?));
        }
        Ok(into_value(names.into_iter().next().unwrap()))
    }

    fn bs_gcb(&self, args: &[Value]) -> Result<Value> {
        Engine::arity_check("gcb", args, &[0, 1])?;
        let reg = self.blocksim_reg();
        let within = match args.first() {
            Some(v) => Some(self.bs_object("gcb", v)?.model()),
            None => None,
        };
        Ok(Value::Text(match reg.current_block() {
            Some((m, b)) if within.is_none_or(|w| w == m) => reg.diagrams[m].block_path(b),
            _ => String::new(),
        }))
    }

    fn bs_find_system(&self, args: &[Value]) -> Result<Value> {
        let reg = self.blocksim_reg();
        let (roots, pairs, by_handle) = if args.len() % 2 == 1 {
            let (objs, _, _, handles) = self.bs_objects("find_system", &args[0])?;
            (objs, &args[1..], handles)
        } else {
            (
                (0..reg.diagrams.len()).map(Obj::Model).collect(),
                args,
                false,
            )
        };
        let mut depth = usize::MAX;
        let mut regexp = false;
        let mut case = true;
        let mut find_all = false;
        let mut masks = LookUnderMasks::Graphical;
        let mut filters = Vec::new();
        for pair in pairs.chunks(2) {
            let key = self.bs_text_arg("find_system", "a parameter name", &pair[0])?;
            let lower = key.to_ascii_lowercase();
            match lower.as_str() {
                "searchdepth" => {
                    let n = match (self.bs_numbers(&pair[1]), self.bs_text(&pair[1])) {
                        (Some(v), _) if v.len() == 1 => v[0],
                        (_, Some(t)) => t.trim().parse().unwrap_or(f64::NAN),
                        _ => f64::NAN,
                    };
                    if n.is_nan() || n < 0. {
                        return Err("find_system: SearchDepth must be a nonnegative number.".into());
                    }
                    depth = if n.is_finite() {
                        n as usize
                    } else {
                        usize::MAX
                    };
                }
                "regexp" => regexp = self.bs_on_off("find_system", &key, &pair[1])?,
                "casesensitive" => case = self.bs_on_off("find_system", &key, &pair[1])?,
                "findall" => find_all = self.bs_on_off("find_system", &key, &pair[1])?,
                "lookundermasks" => {
                    let text = self.bs_text_arg("find_system", &key, &pair[1])?;
                    masks = LookUnderMasks::from_text(&text)?;
                }
                "followlinks"
                | "includecommented"
                | "loadfullyifneeded"
                | "variants"
                | "lookinsidesubsystemreference"
                | "skiplinks" => {}
                "matchfilter" => {
                    return Err("find_system: MatchFilter is not supported yet.".into());
                }
                _ => {
                    let pattern = if regexp {
                        let text = self.bs_text(&pair[1]).ok_or_else(|| {
                            format!(
                                "find_system: with RegExp 'on' the value of '{key}' must be text."
                            )
                        })?;
                        Some(
                            regex::RegexBuilder::new(&text)
                                .case_insensitive(!case)
                                .size_limit(1 << 20)
                                .build()
                                .map_err(|e| {
                                    format!("find_system: invalid expression '{text}': {e}")
                                })?,
                        )
                    } else {
                        None
                    };
                    filters.push((key, pair[1].clone(), pattern));
                }
            }
        }
        let mut found = Vec::new();
        for root in roots {
            found.push(root);
            objects_below(reg, root, depth, masks, find_all, &mut found);
        }
        let mut kept = Vec::new();
        for obj in found {
            if filters
                .iter()
                .all(|(key, want, pattern)| self.bs_matches(obj, key, want, pattern.as_ref(), case))
            {
                kept.push(obj);
            }
        }
        if find_all || by_handle {
            let hs: Vec<f64> = kept.iter().map(|&o| reg.handle_of(o)).collect();
            return Ok(into_value(column(&hs)?));
        }
        let names = kept
            .iter()
            .map(|&o| chars(&reg.full_path(o), &self.cancel))
            .collect::<Result<Vec<_>>>()?;
        let n = names.len();
        Ok(into_value(cell(n, 1, names, &self.cancel)?))
    }

    fn bs_matches(
        &self,
        obj: Obj,
        key: &str,
        want: &Value,
        pattern: Option<&regex::Regex>,
        case: bool,
    ) -> bool {
        let Ok(got) = get_value(self.blocksim_reg(), obj, key, &self.cancel) else {
            return false;
        };
        if let Some(text) = text_of_array(&got, &self.cancel) {
            return match (pattern, self.bs_text(want)) {
                (Some(re), _) => re.is_match(&text),
                (None, Some(w)) if case => text == w,
                (None, Some(w)) => text.eq_ignore_ascii_case(&w),
                _ => false,
            };
        }
        match (&got, self.bs_numbers(want)) {
            (Array::Numeric(m), Some(w)) => m.data() == w.as_slice(),
            _ => false,
        }
    }

    /// Assigns the variables of one run in the base workspace and returns
    /// what [`Engine::bs_unshadow`] needs to put the workspace back.
    fn bs_shadow(
        &mut self,
        variables: &[(String, Array)],
        out: &mut Execution,
    ) -> Result<Vec<ShadowedVar>> {
        self.lng_sync()?;
        let parked = self.functions.lng.frame_count() > 0;
        if parked {
            self.lng_swap_frame(0);
            self.lng_refresh_active_globals_and_persistents();
        }
        let mut saved = Vec::with_capacity(variables.len());
        let assigned = (|| {
            for (name, value) in variables {
                // array() reads all four workspace maps without interpreting
                // helper names, and preserves typed/shared array storage.
                saved.push((
                    name.clone(),
                    self.array(name),
                    super::lang_more::lng_global_get(self, name),
                ));
                self.assign_workspace_array(name, value.clone(), true, out)?;
            }
            self.lng_sync()
        })();
        if parked {
            self.lng_swap_frame(0);
            self.lng_refresh_active_globals_and_persistents();
        }
        if let Err(err) = assigned {
            self.bs_unshadow(saved);
            return Err(err);
        }
        Ok(saved)
    }

    /// Puts back the base workspace variables [`Engine::bs_shadow`] replaced.
    fn bs_unshadow(&mut self, saved: Vec<ShadowedVar>) {
        let parked = self.functions.lng.frame_count() > 0;
        if parked {
            self.lng_swap_frame(0);
        }
        for (name, old_ws, old_global) in saved.into_iter().rev() {
            self.remove_array(&name);
            if let Some(value) = old_ws {
                // Restore directly: cleanup must survive cancellation and
                // must not convert the value or depend on helper names.
                self.publish_array(name.clone(), value);
            }
            // Write globals directly instead of calling cancellable lng_sync
            // so a cancelled sim cannot leave a setVariable temp in globals.
            super::lang_more::lng_global_restore(self, name, old_global);
        }
        if parked {
            self.lng_swap_frame(0);
            self.lng_refresh_active_globals_and_persistents();
        }
    }

    /// set_param(m,'SimulationCommand',command) (stage 3 a). Headless, 'start'
    /// runs the whole simulation here with the model's Live attached and
    /// leaves the output as `sim(m)` would with the model's output settings
    /// (a Simulink.SimulationOutput goes to `out`). 'pause', 'continue' and
    /// 'stop' act on a Live run (the desktop sets the same flags directly).
    fn bs_simulation_command(
        &mut self,
        m: usize,
        command: &str,
        out: &mut Execution,
    ) -> Result<()> {
        use crate::blocksim::live::Status;
        let name = self.blocksim_reg().diagrams[m].name.clone();
        let live = self.blocksim_reg().live.get(&name);
        let status = live.as_ref().map_or(Status::Stopped, |l| l.status());
        let not_running = |what: &str| {
            format!(
                "set_param: cannot {what} the simulation of '{name}' because it is not running (SimulationStatus is '{}').",
                status.name()
            )
        };
        let busy = |what: &str| {
            format!(
                "set_param: cannot {what} '{name}' while it is simulating (SimulationStatus is '{}'); stop the simulation first.",
                status.name()
            )
        };
        match command.to_ascii_lowercase().as_str() {
            "start" => {
                if status != Status::Stopped {
                    return Err(busy("start"));
                }
                let live = self.blocksim_reg_mut().live.attach(&name);
                let value = self.bs_run_with(m, RunChanges::default(), out, RunMode::Live(&live))?;
                if !matches!(value, Value::Void) {
                    let array = value.array(&self.cancel)?;
                    self.assign_workspace_array("out", array, true, out)?;
                }
                Ok(())
            }
            "update" => {
                if status != Status::Stopped {
                    return Err(busy("update"));
                }
                self.bs_run_with(m, RunChanges::default(), out, RunMode::Update)
                    .map(|_| ())
            }
            "pause" => match (status, live) {
                (Status::Running | Status::Initializing, Some(l)) => {
                    l.pause.store(true, std::sync::atomic::Ordering::Release);
                    if !l.is_in_solver() && l.begin_pause_callback() {
                        let code = self.blocksim_reg().diagrams[m]
                            .config
                            .get("PauseFcn")
                            .cloned()
                            .unwrap_or_default();
                        if let Err(err) = self.bs_run_callback(&name, "PauseFcn", &code, out) {
                            l.clear_pause_callback();
                            return Err(err);
                        }
                    }
                    Ok(())
                }
                (Status::Paused, _) => Ok(()),
                _ => Err(not_running("pause")),
            },
            "continue" => match (status, live) {
                (Status::Paused, Some(l)) => {
                    if !l.is_in_solver() {
                        let code = self.blocksim_reg().diagrams[m]
                            .config
                            .get("ContinueFcn")
                            .cloned()
                            .unwrap_or_default();
                        self.bs_run_callback(&name, "ContinueFcn", &code, out)?;
                        l.clear_pause_callback();
                    }
                    l.pause.store(false, std::sync::atomic::Ordering::Release);
                    Ok(())
                }
                (Status::Running | Status::Initializing, _) => Ok(()),
                _ => Err(not_running("continue")),
            },
            "stop" => {
                if let Some(l) = live
                    && status != Status::Stopped
                {
                    l.stop.store(true, std::sync::atomic::Ordering::Release);
                    l.pause.store(false, std::sync::atomic::Ordering::Release);
                }
                Ok(())
            }
            "writedatalogs" => Err(
                "set_param: SimulationCommand 'WriteDataLogs' is not supported yet (logged data reaches the workspace when the run ends)."
                    .into(),
            ),
            _ => Err(format!(
                "set_param: invalid SimulationCommand '{command}' for block diagram '{name}': use 'start', 'stop', 'pause', 'continue', 'update' or 'WriteDataLogs'."
            )),
        }
    }

    fn bs_logged_signal_from_element(&self, el: &Element) -> Option<LoggedSignal> {
        if el.kind != ElementKind::Signal {
            return None;
        }
        let ts = super::objects::timeseries_value(self, &Value::from(el.values.clone()))?;
        let times = ts.time().to_vec();
        let n = times.len();
        let Array::Numeric(data) = ts.property("Data", &self.cancel).ok()? else {
            return None;
        };
        let raw = data.data();
        let (dims, values) = if ts.is_time_first() {
            // 1-D signal (scalar or vector): `data` is n-by-w column-major.
            let w = data.cols();
            if raw.len() != n.saturating_mul(w) {
                return None;
            }
            let values = if w <= 1 {
                raw.to_vec()
            } else {
                let mut out = Vec::with_capacity(n * w);
                for k in 0..n {
                    for j in 0..w {
                        out.push(raw[j * n + k]);
                    }
                }
                out
            };
            (crate::blocksim::signal::Dims::Vector(w), values)
        } else {
            // 2-D matrix signal: `data` is rows-by-cols-by-n (or rows-by-cols
            // when n == 1), stored sample-major with column-major order within
            // each sample.
            let md = data.dims();
            let (rows, cols) = (md[0], md[1]);
            let w = rows.saturating_mul(cols);
            if raw.len() != n.saturating_mul(w) {
                return None;
            }
            (
                crate::blocksim::signal::Dims::Matrix(rows, cols),
                raw.to_vec(),
            )
        };
        Some(LoggedSignal {
            name: el.name.clone(),
            block_path: el.block_path.clone(),
            port: el.port_index,
            dims,
            times,
            values,
        })
    }

    /// `sim(model)` and `sim(model, name, value, ...)`: compiles and runs
    /// the model. Returns a Simulink.SimulationOutput, or assigns the logged
    /// variables in the current workspace when ReturnWorkspaceOutputs is
    /// 'off' for this run.
    fn bs_sim(&mut self, args: &[Value], out: &mut Execution) -> Result<Value> {
        let m = match self.bs_text(&args[0]) {
            Some(name) => super::blocksim_input::model_for_sim(self, &name, out)?,
            None => self.bs_model_arg("sim", &args[0])?,
        };
        if args.len().is_multiple_of(2) {
            return Err(
                "sim: use sim(model) or sim(model, name, value, ...) with model parameters such as 'StopTime', or sim(simIn) with a Simulink.SimulationInput (parameter structures are not supported yet)."
                    .into(),
            );
        }
        let mut overrides = Vec::new();
        for pair in args[1..].chunks(2) {
            let key = self.bs_text_arg("sim", "a parameter name", &pair[0])?;
            let value = parameter_text(self, "sim", &key, &pair[1])?;
            overrides.push((key, value));
        }
        let changes = RunChanges {
            overrides,
            ..RunChanges::default()
        };
        self.bs_run(m, changes, out)
    }

    /// [`Self::bs_run`] as `mode` asks: a plain run, a compile check
    /// ('update') or a run that feeds `live` (status initializing, then
    /// running, stopped at the end, also on an error).
    fn bs_run_with(
        &mut self,
        m: usize,
        changes: RunChanges,
        out: &mut Execution,
        mode: RunMode,
    ) -> Result<Value> {
        let live = match mode {
            RunMode::Live(l) => Some(l.clone()),
            _ => None,
        };
        if let Some(l) = &live {
            if !l.take_armed() {
                // Run entry, before the status says initializing: stop and
                // cancel left from the last run are cleared here, not after
                // the compile, where a request raised while the model was
                // initializing would be discarded. `pause` is the viewer's
                // (a run can be started paused) and is cleared when a run
                // that waited on it ends. When the desktop worker pre-armed
                // `l` before publishing it, any stop/cancel raised since
                // belongs to this run and must be preserved.
                l.stop.store(false, std::sync::atomic::Ordering::Release);
                l.cancel.store(false, std::sync::atomic::Ordering::Release);
                l.clear_pause_callback();
                l.clear_tunes();
            }
            l.set_status(crate::blocksim::live::Status::Initializing);
        }
        let result = self.bs_run_inner(m, changes, out, mode);
        if let Some(l) = &live {
            l.set_status(crate::blocksim::live::Status::Stopped);
        }
        result
    }

    fn bs_run_inner(
        &mut self,
        m: usize,
        changes: RunChanges,
        out: &mut Execution,
        mode: RunMode,
    ) -> Result<Value> {
        // Run InitFcn in the base workspace before resolving inputs and
        // compiling so variables it defines feed dialogs, From Workspace,
        // and LoadExternalInput (and any model edits it makes take effect).
        let model_handle = self.blocksim_reg().diagrams[m].handle;
        let model_name = self.blocksim_reg().diagrams[m].name.clone();
        let init_code = callback_code(
            &self.blocksim_reg().diagrams[m],
            &changes.overrides,
            "InitFcn",
        );
        self.bs_run_callback(&model_name, "InitFcn", &init_code, out)?;
        let Some(m) = self
            .blocksim_reg()
            .diagrams
            .iter()
            .position(|d| d.handle == model_handle)
        else {
            return Err(format!(
                "sim: the block diagram '{model_name}' was closed while 'InitFcn' ran."
            ));
        };
        // A copy: evaluating the dialogs runs the interpreter, and the
        // block parameters and the input data of this run go on the copy.
        let mut diagram = self.blocksim_reg().diagrams[m].clone();
        let mut handles = self.blocksim_reg().handles.clone();
        for (path, param, value) in changes.block_params {
            let parts = split_path(path);
            let block = match parts.as_slice() {
                [model, block] if *model == diagram.name => diagram.block_index(block),
                _ => None,
            };
            let b = block.ok_or_else(|| {
                format!(
                    "sim: the block '{path}' named by setBlockParameter is not in the model '{}'.",
                    diagram.name
                )
            })?;
            diagram.set_block_param(b, param, value, &mut handles)?;
            if diagram.blocks[b].block_type == "ModelReference"
                && (param.eq_ignore_ascii_case("ModelNameDialog")
                    || param.eq_ignore_ascii_case("ModelName"))
            {
                let trimmed = value.trim();
                let canonical = crate::blocksim::blocks::s4_modelref::normalize_model_name(trimmed);
                diagram.set_block_param(b, "ModelName", &canonical, &mut handles)?;
                diagram.set_block_param(b, "ModelNameDialog", trimmed, &mut handles)?;
            }
        }
        // Precedence: base workspace < model workspace < SimulationInput
        // global-workspace overrides < SimulationInput model-workspace
        // overrides (`setVariable(..., 'Workspace', modelName)`).
        let mut variables: Vec<_> = diagram
            .workspace
            .iter()
            .map(|(n, a)| (n.clone(), a.clone()))
            .collect();
        variables.extend_from_slice(changes.variables);
        variables.extend_from_slice(changes.model_variables);
        // stage 2 a1: Simulink.Parameter objects give their Values.
        let variables = super::blocksim_a1::run_variables(self, variables)?;
        let root_ws: std::collections::BTreeMap<String, Array> = variables.into_iter().collect();

        // stage 4 s4i: expand referenced models before input resolution and
        // compilation so referenced models' InitFcn, FromWorkspace, FromFile,
        // EnumeratedConstant, Variants, and isolated workspaces all resolve.
        let visited_refs = {
            let mut host = ModelRefEngineHost {
                e: self,
                global_vars: changes.variables,
                ref_model_vars: changes.ref_model_variables,
                out,
            };
            crate::blocksim::blocks::s4_modelref::expand_model_references(
                &mut diagram,
                &root_ws,
                &mut handles,
                &mut host,
            )?
        };
        if let Some(ref_vars) = changes.ref_model_variables {
            for ws_name in ref_vars.keys() {
                if !visited_refs.contains(ws_name) {
                    return Err(format!(
                        "sim: setVariable Workspace '{ws_name}' does not match model '{}' or any referenced model.",
                        diagram.name
                    ));
                }
            }
        }

        let scoped_ws = diagram.scoped_workspaces.clone();
        let mut scope_cache = ScopeCache::new(&root_ws, &scoped_ws);
        // stage 4 fx1: prune inactive variant branches before resolving
        // From Workspace / From File / Enumerated Constant inputs so inactive
        // choices with unset variables, files, or enum types do not error.
        let compiled = {
            let mut eval = |scope: &str, text: &str| {
                if let Some(x) = plain_number(text.trim()) {
                    return Ok(Matrix::scalar(x));
                }
                scope_cache.ensure(self, scope, out)?;
                self.bs_eval_base(text, out)
            };
            crate::blocksim::blocks::s4_variant::resolve_variants_scoped(&diagram, &mut eval).map(
                |pruned| match pruned {
                    std::borrow::Cow::Owned(d) => Some(d),
                    std::borrow::Cow::Borrowed(_) => None,
                },
            )
        }
        .and_then(|pruned| {
            if let Some(d) = pruned {
                diagram = d;
            }
            super::blocksim_input::resolve_inputs(
                self,
                &mut diagram,
                &changes.overrides,
                changes.external,
                &mut |e, scope, out| scope_cache.ensure(e, scope, out),
                out,
            )
        })
        .and_then(|()| {
            let mut eval = |scope: &str, text: &str| {
                if let Some(x) = plain_number(text.trim()) {
                    return Ok(Matrix::scalar(x));
                }
                scope_cache.ensure(self, scope, out)?;
                self.bs_eval_base(text, out)
            };
            crate::blocksim::compile::compile_scoped(&diagram, &changes.overrides, &mut eval)
        });
        scope_cache.clear(self);
        let mut compiled = compiled?;
        super::blocksim_a1::check_signals(
            self,
            compiled.flat.as_ref().unwrap_or(&diagram),
            &compiled,
        )?;
        let overrides = changes.overrides;
        let warning_ids = std::mem::take(&mut compiled.warning_ids);
        let warnings = std::mem::take(&mut compiled.warnings);
        for (i, warning) in warnings.into_iter().enumerate() {
            let id = warning_ids
                .get(i)
                .copied()
                .unwrap_or(crate::blocksim::compile::WARN_UNCONNECTED_INPUT);
            let args = [id, "%s", &warning].map(|s| Value::Text(s.into())).to_vec();
            self.call("warning", args, out)?;
        }
        let max_log_values =
            crate::matrix::MAX_ELEMENTS.min(super::limits::memory_bytes(&self.limits) / 32);
        let setup = output::setup(
            compiled.flat.as_ref().unwrap_or(&diagram),
            &overrides,
            &compiled,
        )?;
        output::check_to_file_targets(compiled.flat.as_ref().unwrap_or(&diagram), |name| {
            self.file_path(name, ".mat")
        })?;
        let live = match mode {
            RunMode::Update => {
                // The validation a run makes before its first step, so
                // 'update' rejects what sim rejects (e.g. a two-element
                // Bias fed by a three-element signal) without running.
                crate::blocksim::solve::start_check(&mut compiled, max_log_values)?;
                record_sorted_order(self.blocksim_reg_mut(), diagram.handle, &compiled);
                return Ok(Value::Void);
            }
            RunMode::Sim => {
                record_sorted_order(self.blocksim_reg_mut(), diagram.handle, &compiled);
                let start_code = callback_code(&diagram, &overrides, "StartFcn");
                self.bs_run_callback(&diagram.name, "StartFcn", &start_code, out)?;
                None
            }
            RunMode::Live(l) => {
                record_sorted_order(self.blocksim_reg_mut(), diagram.handle, &compiled);
                let start_code = callback_code(&diagram, &overrides, "StartFcn");
                self.bs_run_callback(&diagram.name, "StartFcn", &start_code, out)?;
                let total_budget = self.blocksim_reg().live.total_trace_budget();
                if l.trace_budget() > total_budget {
                    l.set_trace_budget(total_budget);
                }
                let specs = crate::blocksim::live::trace_specs(&compiled, &diagram, setup.logged());
                l.begin(specs, compiled.config.start);
                self.blocksim_reg_mut()
                    .live
                    .enforce_budget(Some(&diagram.name));
                Some(&**l)
            }
        };
        let cancel = Arc::clone(&self.cancel);
        let result = if let Some(l) = live {
            let mut on_pause = |event: crate::blocksim::live::PauseTransition| -> Result<()> {
                let (cb_name, code) = {
                    let live_diagram = self
                        .blocksim_reg()
                        .diagrams
                        .iter()
                        .find(|d| d.handle == model_handle)
                        .unwrap_or(&diagram);
                    let cb_name = match event {
                        crate::blocksim::live::PauseTransition::Paused => "PauseFcn",
                        crate::blocksim::live::PauseTransition::Continued => "ContinueFcn",
                    };
                    (cb_name, callback_code(live_diagram, &overrides, cb_name))
                };
                self.bs_run_callback(&diagram.name, cb_name, &code, out)
            };
            crate::blocksim::solve::run_live_with_callbacks(
                &mut compiled,
                &setup.probes,
                &cancel,
                max_log_values,
                l,
                &mut on_pause,
            )
        } else {
            crate::blocksim::solve::run_live(
                &mut compiled,
                &setup.probes,
                &cancel,
                max_log_values,
                None,
            )
        };
        // Write back the last successfully live-tuned parameter values to the
        // diagram so get_param returns them after the run (stage 3 g). Keep
        // applied_tunes readable on `Live` until the next run clears them so
        // open parameter dialogs can acknowledge/reconcile on run completion.
        if let Some(l) = live {
            let applied = l.applied_tunes_snapshot();
            if !applied.is_empty()
                && let Some(dm) = self.blocksim_reg().model_index(&diagram.name)
            {
                for (block_path, param, text) in applied {
                    if let Ok(Obj::Block(bm, b)) = self.blocksim_reg().resolve_path(&block_path)
                        && bm == dm
                    {
                        let reg = self.blocksim_reg_mut();
                        let _ =
                            reg.diagrams[bm].set_block_param(b, &param, &text, &mut reg.handles);
                    }
                }
            }
            self.blocksim_reg_mut()
                .live
                .enforce_budget(Some(&diagram.name));
        }
        // The values the Display blocks show (stage 3 a), also after a
        // stopped or failed run; a conditional subsystem's Gate forwards
        // its wrapped block's value. Skip allocation when no Display block is
        // present.
        if compiled.nodes.iter().any(|n| n.block.displayed().is_some()) {
            let shown: Vec<(String, Vec<f64>)> = compiled
                .nodes
                .iter()
                .filter_map(|n| n.block.displayed().map(|v| (n.path.clone(), v.to_vec())))
                .collect();
            self.blocksim_reg_mut()
                .live
                .set_displayed(&diagram.name, shown);
        } else if self.blocksim_reg().live.has_displayed(&diagram.name) {
            self.blocksim_reg_mut().live.clear_displayed(&diagram.name);
        }
        let result = result?;
        output::write_to_files(&result, |name| self.file_path(name, ".mat"), &self.cancel)?;
        let logged = output::collect(&compiled.config, &setup, &result, &self.cancel)?;
        // Datasets and timeseries become objects; the output (or the
        // workspace) holds them.
        let mut vars = Vec::with_capacity(logged.len());
        for (name, value) in logged {
            let (value, class) = match value {
                Logged::Value(a) => (a, None),
                Logged::Timeseries(ts) => (self.bs_timeseries(ts)?, Some(super::timeseries::CLASS)),
                Logged::Dataset(d) => (self.bs_dataset(d)?, Some(output::DATASET_CLASS)),
            };
            vars.push((name, value, class));
        }
        let live_diagram = self
            .blocksim_reg()
            .diagrams
            .iter()
            .find(|d| d.handle == model_handle)
            .unwrap_or(&diagram);
        let stop_code = callback_code(live_diagram, &overrides, "StopFcn");
        if compiled.config.return_workspace_outputs {
            self.bs_run_callback(&diagram.name, "StopFcn", &stop_code, out)?;
            return sim_output_new(self, SimulationOutput::new(vars));
        }
        for (name, value, _) in vars {
            self.assign_workspace_array(&name, value, true, out)?;
        }
        self.bs_run_callback(&diagram.name, "StopFcn", &stop_code, out)?;
        Ok(Value::Void)
    }

    /// A timeseries object for logged samples.
    fn bs_timeseries(&mut self, ts: super::timeseries::Timeseries) -> Result<Array> {
        super::objects::timeseries_new(self, ts)?.array(&self.cancel)
    }

    /// A Simulink.SimulationData.Dataset object for a logged dataset.
    fn bs_dataset(&mut self, d: output::Dataset) -> Result<Array> {
        let mut elements = Vec::with_capacity(d.elements.len());
        for element in d.elements {
            elements.push(Arc::new(Element {
                kind: element.kind,
                name: element.name,
                block_path: element.block_path,
                port_type: element.port_type,
                port_index: element.port_index,
                values: self.bs_timeseries(element.values)?,
            }));
        }
        let dataset = SimData::Dataset {
            name: d.name,
            elements,
        };
        sim_data_new(self, dataset)?.array(&self.cancel)
    }
}

/// Length of a path segment once its slashes are doubled.
fn escape_len(name: &str) -> usize {
    name.len() + name.matches('/').count()
}

// ------------------------------------------------------------------- sim

/// A plain decimal number ("2", "-0.5", "1e-3"): evaluated without the
/// interpreter. Names such as inf or pi go through it (they can be shadowed).
fn plain_number(text: &str) -> Option<f64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let ok = digits.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        && digits.bytes().any(|b| b.is_ascii_digit())
        && digits
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'));
    if ok { text.parse().ok() } else { None }
}

/// What [`Engine::bs_run_with`] does after compiling.
#[derive(Clone, Copy)]
enum RunMode<'l> {
    /// Run (sim).
    Sim,
    /// Stop after the compile checks (SimulationCommand 'update').
    Update,
    /// Run with this Live attached (SimulationCommand 'start').
    Live(&'l Arc<crate::blocksim::live::Live>),
}

/// What one run changes; nothing of it stays in the model or the workspace.
#[derive(Default)]
pub struct RunChanges<'a> {
    /// Model parameters (name, value text); a later one wins.
    pub overrides: Vec<(String, String)>,
    /// Block parameters (block path, parameter, value text).
    pub block_params: &'a [(String, String, String)],
    /// Variables that shadow the base workspace while the dialogs are
    /// evaluated (`setVariable(..., 'Workspace', 'global-workspace')`).
    pub variables: &'a [(String, Array)],
    /// Variables that override the model workspace for this run only
    /// (`setVariable(..., 'Workspace', modelName)`).
    pub model_variables: &'a [(String, Array)],
    /// Variables that override referenced models' workspaces for this run only
    /// (`setVariable(..., 'Workspace', refModelName)`).
    pub ref_model_variables: Option<&'a std::collections::BTreeMap<String, Vec<(String, Array)>>>,
    /// External input data given as a value: used instead of the model's
    /// ExternalInput text, with LoadExternalInput 'on'.
    pub external: Option<&'a Array>,
}

/// Records the compiled sorted execution order `(block_path, handle)` on the
/// registry so `get_param(blk, 'SortedOrder')` and `get_param(m, 'SortedList')`
/// can read it after `'update'` or `sim`.
fn record_sorted_order(
    reg: &mut Registry,
    model_handle: f64,
    compiled: &crate::blocksim::compile::Compiled,
) {
    let Some(m) = reg.diagrams.iter().position(|d| d.handle == model_handle) else {
        return;
    };
    let d = &reg.diagrams[m];
    if let Some(existing) = reg.sorted_list(model_handle) {
        let mut cur = 0usize;
        let mut all_match = true;
        for &idx in &compiled.order {
            let h = compiled.node_handles[idx];
            if !h.is_finite() || h == 0.0 {
                continue;
            }
            let path = &compiled.nodes[idx].path;
            if let Some((ep, eh)) = existing.get(cur)
                && eh.to_bits() == h.to_bits()
                && ep == path
            {
                cur += 1;
            } else {
                all_match = false;
                break;
            }
        }
        if all_match && cur == existing.len() {
            return;
        }
    }
    let mut entries = Vec::with_capacity(compiled.order.len());
    for &idx in &compiled.order {
        let h = compiled.node_handles[idx];
        let path = &compiled.nodes[idx].path;
        if h.is_finite()
            && h != 0.0
            && d.blocks
                .iter()
                .position(|b| b.handle.to_bits() == h.to_bits())
                .is_some_and(|b| d.block_path(b) == *path)
        {
            entries.push((path.clone(), h));
        }
    }
    reg.set_sorted_order(model_handle, entries);
}

/// The value of a `sim` name-value argument as dialog text.
pub(super) fn parameter_text(e: &Engine, who: &str, key: &str, v: &Value) -> Result<String> {
    match (e.bs_text(v), e.bs_numbers(v).as_deref()) {
        (Some(text), _) => Ok(text),
        (None, Some([x])) => Ok(x.to_string()),
        _ => Err(format!(
            "{who}: the value of '{key}' must be a character vector, a string scalar or a numeric scalar."
        )),
    }
}

/// Maximum nested model callback invocations allowed before aborting.
const MAX_CALLBACK_DEPTH: usize = 16;

thread_local! {
    static CALLBACK_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct CallbackDepthGuard;

impl CallbackDepthGuard {
    fn enter(model: &str, callback: &str) -> Result<Self> {
        CALLBACK_DEPTH.with(|depth| {
            let current = depth.get();
            if current >= MAX_CALLBACK_DEPTH {
                return Err(format!(
                    "Error evaluating '{callback}' callback of block_diagram '{model}': maximum callback recursion depth ({MAX_CALLBACK_DEPTH}) exceeded."
                ));
            }
            depth.set(current + 1);
            Ok(Self)
        })
    }
}

impl Drop for CallbackDepthGuard {
    fn drop(&mut self) {
        CALLBACK_DEPTH.with(|depth| {
            depth.set(depth.get().saturating_sub(1));
        });
    }
}

/// Resolves a model callback's code from per-run overrides (last match wins) or
/// the diagram configuration.
fn callback_code(d: &Diagram, overrides: &[(String, String)], name: &str) -> String {
    overrides
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
        .or_else(|| d.config_key(name).map(|k| d.config[k].clone()))
        .unwrap_or_default()
}

/// Formats a 1-by-1 MATLAB struct passed to `ParameterArgumentValues` as a
/// `"name=expr, ..."` string (stage 4 s4i).
pub(super) fn format_param_arg_struct(e: &Engine, path: &str, s: &StructArray) -> Result<String> {
    if s.len() != 1 || super::objects::is_handle_struct(s) {
        return Err(format!(
            "Invalid setting for 'ParameterArgumentValues' of '{path}': struct value must be a 1-by-1 structure."
        ));
    }
    let mut pairs = Vec::with_capacity(s.field_count());
    for (f, field) in s.field_names().iter().enumerate() {
        let val = s.get(f, 0)?;
        let expr = format_param_arg_array(e, path, field, val)?;
        pairs.push(format!("{field}={expr}"));
    }
    Ok(pairs.join(", "))
}

fn format_param_arg_array(e: &Engine, path: &str, field: &str, a: &Array) -> Result<String> {
    if let Some(text) = text_of_array(a, &e.cancel) {
        return Ok(text);
    }
    if let Some(inner) = super::blocksim_a1::parameter_value(e, &Value::Container(a.clone()))? {
        return format_param_arg_array(e, path, field, &inner);
    }
    match a {
        Array::Numeric(m) => crate::blocksim::blocks::s4_modelref::format_matrix_literal(m)
            .map_err(|err| {
                format!("Invalid setting for 'ParameterArgumentValues.{field}' of '{path}': {err}")
            }),
        Array::Logical(l) => {
            let m = l.to_numeric(&e.cancel)?;
            if m.len() == 1 {
                Ok(if m.data()[0] != 0.0 {
                    "true".to_string()
                } else {
                    "false".to_string()
                })
            } else {
                let lit = crate::blocksim::blocks::s4_modelref::format_matrix_literal(&m).map_err(
                    |err| {
                        format!(
                            "Invalid setting for 'ParameterArgumentValues.{field}' of '{path}': {err}"
                        )
                    },
                )?;
                Ok(format!("logical({lit})"))
            }
        }
        Array::Typed(t) => {
            let m = t.to_matrix()?;
            let lit =
                crate::blocksim::blocks::s4_modelref::format_matrix_literal(&m).map_err(|err| {
                    format!(
                        "Invalid setting for 'ParameterArgumentValues.{field}' of '{path}': {err}"
                    )
                })?;
            Ok(format!("{}({lit})", t.class().name()))
        }
        other => Err(format!(
            "Invalid setting for 'ParameterArgumentValues.{field}' of '{path}': field class '{}' is not supported; use a numeric/logical array or expression text.",
            other.class()
        )),
    }
}

/// Caches the currently shadowed workspace scope (`""` for root or a key in
/// `Diagram::scoped_workspaces`) so switching only occurs when crossing model
/// reference boundaries.
struct ScopeCache<'a> {
    root_ws: &'a std::collections::BTreeMap<String, Array>,
    scoped: &'a std::collections::BTreeMap<String, std::collections::BTreeMap<String, Array>>,
    active: Option<(String, Vec<ShadowedVar>)>,
}

impl<'a> ScopeCache<'a> {
    fn new(
        root_ws: &'a std::collections::BTreeMap<String, Array>,
        scoped: &'a std::collections::BTreeMap<String, std::collections::BTreeMap<String, Array>>,
    ) -> Self {
        Self {
            root_ws,
            scoped,
            active: None,
        }
    }

    fn ensure(&mut self, e: &mut Engine, scope: &str, out: &mut Execution) -> Result<()> {
        if self.active.as_ref().is_some_and(|(cur, _)| cur == scope) {
            return Ok(());
        }
        self.clear(e);
        let map = if scope.is_empty() {
            self.root_ws
        } else {
            self.scoped.get(scope).unwrap_or(self.root_ws)
        };
        let pairs: Vec<(String, Array)> = map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let saved = e.bs_shadow(&pairs, out)?;
        self.active = Some((scope.to_string(), saved));
        Ok(())
    }

    fn clear(&mut self, e: &mut Engine) {
        if let Some((_, saved)) = self.active.take() {
            e.bs_unshadow(saved);
        }
    }
}

struct ModelRefEngineHost<'a> {
    e: &'a mut Engine,
    global_vars: &'a [(String, Array)],
    ref_model_vars: Option<&'a std::collections::BTreeMap<String, Vec<(String, Array)>>>,
    out: &'a mut Execution,
}

impl crate::blocksim::blocks::s4_modelref::ModelRefHost for ModelRefEngineHost<'_> {
    fn check_cancel(&self) -> Result<()> {
        self.e.check_cancel()
    }

    fn load_model(&mut self, raw_name: &str, canonical: &str) -> Result<Option<(Diagram, bool)>> {
        match super::blocksim_input::resolve_modelref(self.e, raw_name, canonical) {
            Some(super::blocksim_input::ResolvedModelRef::Loaded(idx)) => {
                Ok(Some((self.e.blocksim_reg().diagrams[idx].clone(), true)))
            }
            Some(super::blocksim_input::ResolvedModelRef::File(path)) => {
                let mut temp_handles = crate::blocksim::diagram::Handles::default();
                let mut d = crate::blocksim::file::load_with_cancel(
                    &path,
                    &mut temp_handles,
                    &self.e.cancel,
                )?;
                d.name = canonical.to_string();
                Ok(Some((d, false)))
            }
            None => Ok(None),
        }
    }

    fn run_init_fcn(&mut self, model_name: &str, code: &str) -> Result<()> {
        self.e
            .bs_run_callback(model_name, "InitFcn", code, self.out)
    }

    fn prepare_child_workspace(
        &mut self,
        model_name: &str,
        ws: &std::collections::BTreeMap<String, Array>,
    ) -> Result<std::collections::BTreeMap<String, Array>> {
        let mut vars: Vec<(String, Array)> =
            ws.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        vars.extend_from_slice(self.global_vars);
        if let Some(extra) = self.ref_model_vars.and_then(|m| m.get(model_name)) {
            vars.extend_from_slice(extra);
        }
        let unwrapped = super::blocksim_a1::run_variables(self.e, vars)?;
        Ok(unwrapped.into_iter().collect())
    }

    fn eval_numeric_in(
        &mut self,
        scope_ws: &std::collections::BTreeMap<String, Array>,
        expr: &str,
    ) -> Result<Matrix> {
        let pairs: Vec<(String, Array)> = scope_ws
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let saved = self.e.bs_shadow(&pairs, self.out)?;
        let res = self.e.bs_eval_base(expr, self.out);
        self.e.bs_unshadow(saved);
        res
    }

    fn eval_arg_in(
        &mut self,
        scope_ws: &std::collections::BTreeMap<String, Array>,
        expr: &str,
    ) -> Result<Array> {
        let pairs: Vec<(String, Array)> = scope_ws
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let saved = self.e.bs_shadow(&pairs, self.out)?;
        let res = self.e.bs_eval_value(expr, self.out).and_then(|value| {
            match super::blocksim_a1::parameter_value(self.e, &value)? {
                Some(inner) => Ok(inner),
                None => value.array(&self.e.cancel),
            }
        });
        self.e.bs_unshadow(saved);
        res
    }
}

/// A run variable's previous base-workspace value and previous global value.
type ShadowedVar = (String, Option<Array>, Option<Array>);

// ------------------------------------------------ Simulink.SimulationData

/// One element of a dataset: a signal or the states of a block. Its values
/// are a timeseries object.
#[derive(Clone, Debug)]
pub(super) struct Element {
    kind: ElementKind,
    name: String,
    block_path: String,
    port_type: &'static str,
    port_index: usize,
    values: Array,
}

/// A Simulink.SimulationData.Dataset, or one element taken out of one (a
/// Simulink.SimulationData.Signal or State): read-only value objects in the
/// object registry.
#[derive(Clone, Debug)]
pub(super) enum SimData {
    Dataset {
        name: String,
        elements: Vec<Arc<Element>>,
    },
    Element(Arc<Element>),
}

/// Methods of a dataset callable as `ds.name(...)`.
const DATASET_METHODS: [&str; 10] = [
    "getElement",
    "get",
    "find",
    "getElementNames",
    "numElements",
    "disp",
    "display",
    "properties",
    "fieldnames",
    "isa",
];
const ELEMENT_METHODS: [&str; 5] = ["disp", "display", "properties", "fieldnames", "isa"];
const SIGNAL_PROPERTIES: [&str; 5] = ["Name", "BlockPath", "PortType", "PortIndex", "Values"];
const STATE_PROPERTIES: [&str; 4] = ["Name", "Label", "BlockPath", "Values"];

impl Element {
    fn properties(&self) -> &'static [&'static str] {
        match self.kind {
            ElementKind::Signal => &SIGNAL_PROPERTIES,
            ElementKind::State => &STATE_PROPERTIES,
        }
    }
    fn bytes(&self) -> usize {
        64 + self.name.len() + self.block_path.len()
    }
}

impl SimData {
    /// The timeseries objects of the elements, in order (one for an
    /// element taken out of a dataset).
    pub(super) fn values(&self) -> Vec<&Array> {
        match self {
            SimData::Dataset { elements, .. } => elements.iter().map(|e| &e.values).collect(),
            SimData::Element(e) => vec![&e.values],
        }
    }
    pub(super) fn class(&self) -> &'static str {
        match self {
            SimData::Dataset { .. } => output::DATASET_CLASS,
            SimData::Element(e) => e.kind.class(),
        }
    }
    pub(super) fn methods(&self) -> &'static [&'static str] {
        match self {
            SimData::Dataset { .. } => &DATASET_METHODS,
            SimData::Element(_) => &ELEMENT_METHODS,
        }
    }
    fn properties(&self) -> &'static [&'static str] {
        match self {
            SimData::Dataset { .. } => &["Name"],
            SimData::Element(e) => e.properties(),
        }
    }
    /// The timeseries hold the samples and are charged on their own.
    pub(super) fn bytes(&self) -> usize {
        match self {
            SimData::Dataset { name, elements } => {
                64 + name.len() + elements.iter().map(|e| e.bytes()).sum::<usize>()
            }
            SimData::Element(e) => e.bytes(),
        }
    }
    /// Equal classes, names and elements; `values` compares the timeseries
    /// of two elements.
    pub(super) fn same(&self, other: &Self, values: impl Fn(&Array, &Array) -> bool) -> bool {
        let element = |a: &Element, b: &Element| {
            a.kind == b.kind
                && a.name == b.name
                && a.block_path == b.block_path
                && a.port_type == b.port_type
                && a.port_index == b.port_index
                && values(&a.values, &b.values)
        };
        match (self, other) {
            (
                SimData::Dataset { name, elements },
                SimData::Dataset {
                    name: other_name,
                    elements: others,
                },
            ) => {
                name == other_name
                    && elements.len() == others.len()
                    && elements.iter().zip(others).all(|(a, b)| element(a, b))
            }
            (SimData::Element(a), SimData::Element(b)) => element(a, b),
            _ => false,
        }
    }
    /// The objects this one keeps alive: the timeseries of its elements.
    pub(super) fn push_children<'a>(&'a self, pending: &mut Vec<&'a Array>) {
        match self {
            SimData::Dataset { elements, .. } => pending.extend(elements.iter().map(|e| &e.values)),
            SimData::Element(e) => pending.push(&e.values),
        }
    }
    pub(super) fn property(&self, name: &str, cancel: &AtomicBool) -> Result<Array> {
        let unknown = || {
            format!(
                "Unrecognized method, property, or field '{name}' for class '{}'. Its properties are: {}.{}",
                self.class(),
                self.properties().join(", "),
                match self {
                    SimData::Dataset { .. } =>
                        " Its elements: numElements, getElement(index or name), getElementNames, find('Name', name) and braces {index}.",
                    SimData::Element(_) => "",
                }
            )
        };
        match self {
            SimData::Dataset { name: own, .. } => match name {
                "Name" => chars(own, cancel),
                _ => Err(unknown()),
            },
            SimData::Element(e) => match name {
                _ if !e.properties().contains(&name) => Err(unknown()),
                "Name" => chars(&e.name, cancel),
                "BlockPath" => chars(&e.block_path, cancel),
                "PortType" => chars(e.port_type, cancel),
                "PortIndex" => Ok(num(e.port_index as f64)),
                "Label" => chars("CSTATE", cancel),
                _ => Ok(e.values.clone()),
            },
        }
    }
    /// The display text: a dataset lists its elements.
    pub(super) fn body(&self) -> String {
        match self {
            SimData::Dataset { name, elements } => {
                let n = elements.len();
                let mut text = format!(
                    "  {} '{name}' with {n} element{}\n",
                    output::DATASET_CLASS,
                    if n == 1 { "" } else { "s" }
                );
                if n == 0 {
                    return text;
                }
                let width = |title: &str, of: fn(&Element) -> &str| {
                    elements
                        .iter()
                        .map(|e| of(e).chars().count())
                        .chain([title.len()])
                        .max()
                        .unwrap_or(0)
                };
                let digits = n.to_string().len();
                let names = width("Name", |e| &e.name);
                let paths = width("BlockPath", |e| &e.block_path);
                let row = |index: &str, name: &str, path: &str| {
                    format!("    {index:>digits$}    {name:<names$}    {path:<paths$}")
                        .trim_end()
                        .to_string()
                        + "\n"
                };
                text.push('\n');
                text.push_str(&row("", "Name", "BlockPath"));
                text.push_str(&row("", &"_".repeat(names), &"_".repeat(paths)));
                for (i, e) in elements.iter().enumerate() {
                    text.push_str(&row(&(i + 1).to_string(), &e.name, &e.block_path));
                }
                text.push_str(
                    "\n  Get an element with braces { } by index, or with getElement by index or name.\n",
                );
                text
            }
            SimData::Element(e) => {
                let mut text = format!("  {} with properties:\n\n", e.kind.class());
                for property in e.properties() {
                    let value = match *property {
                        "Name" => format!("'{}'", e.name),
                        "BlockPath" => format!("'{}'", e.block_path),
                        "PortType" => format!("'{}'", e.port_type),
                        "PortIndex" => e.port_index.to_string(),
                        "Label" => "'CSTATE'".to_string(),
                        _ => format!("[1x1 {}]", super::timeseries::CLASS),
                    };
                    text.push_str(&format!("{property:>13}: {value}\n"));
                }
                text
            }
        }
    }
}

/// A whole number from 1 to `n` out of an index value.
fn element_index(e: &Engine, who: &str, v: &Value, n: usize, dataset: &str) -> Result<usize> {
    match e.bs_numbers(v).as_deref() {
        Some([x]) if *x >= 1. && x.fract() == 0. && *x <= n as f64 => Ok(*x as usize - 1),
        _ => Err(format!(
            "{who}: the index must be a whole number from 1 to {n}, the number of elements of the dataset '{dataset}'."
        )),
    }
}

/// `getElement`, `get`, `find`, `getElementNames`, `numElements`,
/// `properties`, `fieldnames` and `isa` of a dataset or one of its elements;
/// None for the queries every object answers.
pub(super) fn sim_data_method(
    e: &mut Engine,
    d: &Arc<SimData>,
    name: &str,
    rest: &[Value],
) -> Result<Option<Value>> {
    let names = |list: Vec<&str>, cancel: &AtomicBool| -> Result<Value> {
        let items = list
            .iter()
            .map(|n| chars(n, cancel))
            .collect::<Result<Vec<_>>>()?;
        Ok(into_value(cell(items.len(), 1, items, cancel)?))
    };
    let no_more = || -> Result<()> {
        if rest.is_empty() {
            Ok(())
        } else {
            Err(format!("{name}: too many input arguments."))
        }
    };
    match name {
        "isa" => {
            let [kind] = rest else {
                return Err("isa: use isa(object, classname).".into());
            };
            let kind = e.bs_text_arg("isa", "the class name", kind)?;
            return Ok(Some(Value::Logical(crate::LogicalMatrix::scalar(
                kind == d.class(),
            ))));
        }
        "properties" | "fieldnames" => {
            no_more()?;
            return names(d.properties().to_vec(), &e.cancel).map(Some);
        }
        "delete" | "isvalid" => {
            return Err(format!("{name}: a {} is a value object.", d.class()));
        }
        _ => {}
    }
    let SimData::Dataset {
        name: dataset,
        elements,
    } = d.as_ref()
    else {
        return Ok(None);
    };
    let element =
        |e: &mut Engine, element: &Arc<Element>| sim_data_new(e, SimData::Element(element.clone()));
    let subset = |e: &mut Engine, elements: Vec<Arc<Element>>| {
        let part = SimData::Dataset {
            name: dataset.clone(),
            elements,
        };
        sim_data_new(e, part)
    };
    Ok(Some(match name {
        "numElements" => {
            no_more()?;
            Value::Matrix(Matrix::scalar(elements.len() as f64))
        }
        "getElementNames" => {
            no_more()?;
            names(
                elements.iter().map(|x| x.name.as_str()).collect(),
                &e.cancel,
            )?
        }
        "getElement" | "get" => {
            let [which] = rest else {
                return Err(format!(
                    "{name}: use {name}(dataset, index) or {name}(dataset, name)."
                ));
            };
            let Some(wanted) = e.bs_text(which) else {
                let i = element_index(e, name, which, elements.len(), dataset)?;
                return element(e, &elements[i]).map(Some);
            };
            let found: Vec<Arc<Element>> = elements
                .iter()
                .filter(|x| x.name == wanted)
                .cloned()
                .collect();
            match found.as_slice() {
                [] => {
                    return Err(format!(
                        "{name}: the dataset '{dataset}' has no element named '{wanted}'. Its elements are: {}.",
                        elements
                            .iter()
                            .map(|x| format!("'{}'", x.name))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                [one] => element(e, one)?,
                // Several elements of one name: a dataset of them.
                _ => subset(e, found)?,
            }
        }
        "find" => {
            if rest.is_empty() || !rest.len().is_multiple_of(2) {
                return Err(
                    "find: use find(dataset, 'Name', name) with property/value pairs.".into(),
                );
            }
            let mut found: Vec<Arc<Element>> = elements.clone();
            for pair in rest.chunks(2) {
                let key = e.bs_text_arg("find", "a property name", &pair[0])?;
                let want = e.bs_text_arg("find", "the value to match", &pair[1])?;
                let of: fn(&Element) -> &str = if key.eq_ignore_ascii_case("Name") {
                    |x| &x.name
                } else if key.eq_ignore_ascii_case("BlockPath") {
                    |x| &x.block_path
                } else {
                    return Err(format!(
                        "find: a dataset is searched by 'Name' or 'BlockPath'; '{key}' is not supported yet."
                    ));
                };
                found.retain(|x| of(x) == want);
            }
            subset(e, found)?
        }
        _ => return Ok(None),
    }))
}

/// `dataset{index}`: the element at `index` (`end` is the last one).
pub(super) fn sim_data_brace(
    e: &mut Engine,
    d: &Arc<SimData>,
    args: &[Expr],
    out: &mut Execution,
) -> Result<Value> {
    let SimData::Dataset { name, elements } = d.as_ref() else {
        return Err(format!(
            "Brace indexing is not supported for a {}.",
            d.class()
        ));
    };
    let values = e.function_arguments(args, Some(elements.len()), out)?;
    let [index] = values.as_slice() else {
        return Err(format!(
            "A dataset takes one index in braces: '{name}' has {} elements.",
            elements.len()
        ));
    };
    let i = element_index(e, "Dataset", index, elements.len(), name)?;
    sim_data_new(e, SimData::Element(elements[i].clone()))
}

/// Methods of a Simulink.SimulationOutput callable as `out.name(...)`.
pub(super) const SIM_OUTPUT_METHODS: [&str; 8] = [
    "get",
    "find",
    "who",
    "disp",
    "display",
    "properties",
    "fieldnames",
    "isa",
];

/// `get`, `find`, `who`, `properties`, `fieldnames` and `isa` of a
/// Simulink.SimulationOutput; None for the queries every object answers.
pub(super) fn sim_output_method(
    e: &mut Engine,
    o: &SimulationOutput,
    name: &str,
    rest: &[Value],
) -> Result<Option<Value>> {
    let names = |list: Vec<&str>, cancel: &AtomicBool| -> Result<Value> {
        let items = list
            .iter()
            .map(|n| chars(n, cancel))
            .collect::<Result<Vec<_>>>()?;
        Ok(into_value(cell(items.len(), 1, items, cancel)?))
    };
    let one_text = |e: &Engine| -> Result<String> {
        match rest {
            [v] => e.bs_text_arg(name, "the name", v),
            _ => Err(format!(
                "{name}: use {name}(out, name) with one name for a {}.",
                output::CLASS
            )),
        }
    };
    Ok(Some(match name {
        "get" | "find" => {
            let variable = one_text(e)?;
            let value = o.get(&variable).ok_or_else(|| {
                format!(
                    "{name}: this {} has no logged variable named '{variable}'. Its variables are: {}.",
                    output::CLASS,
                    o.who().join(", ")
                )
            })?;
            into_value(value.clone())
        }
        "who" if rest.is_empty() => names(o.who(), &e.cancel)?,
        "properties" | "fieldnames" if rest.is_empty() => names(o.properties(), &e.cancel)?,
        "isa" => Value::Logical(crate::LogicalMatrix::scalar(one_text(e)? == output::CLASS)),
        "who" | "properties" | "fieldnames" => {
            return Err(format!("{name}: too many input arguments."));
        }
        _ => return Ok(None),
    }))
}

// ------------------------------------------------------------- get_param

/// (name, ObjectParameters Type, read-only) of the properties every block has.
const BLOCK_OBJECT: &[(&str, &str, bool)] = &[
    ("Name", "string", false),
    ("Parent", "string", true),
    ("Path", "string", true),
    ("BlockType", "string", true),
    ("Handle", "real", true),
    ("Position", "rectangle", false),
    ("Type", "string", true),
    ("MaskType", "string", true),
    ("Mask", "boolean", true),
    ("SFBlockType", "string", true),
    ("ReferenceBlock", "string", true),
    ("Ports", "list", true),
    ("PortHandles", "list", true),
    ("PortConnectivity", "list", true),
    ("LineHandles", "list", true),
    ("DialogParameters", "list", true),
    ("ObjectParameters", "list", true),
    ("SortedOrder", "string", true),
];

const MODEL_OBJECT: &[(&str, &str, bool)] = &[
    ("Name", "string", true),
    ("Handle", "real", true),
    ("Type", "string", true),
    ("BlockDiagramType", "string", true),
    ("Dirty", "boolean", false),
    ("FileName", "string", true),
    ("Parent", "string", true),
    ("Path", "string", true),
    ("Blocks", "list", true),
    ("SortedList", "list", true),
    ("ObjectParameters", "list", true),
    // stage 3 a
    ("SimulationStatus", "string", true),
    ("SimulationTime", "real", true),
];

fn param_info(kind: &str, read_only: bool, cancel: &AtomicBool) -> Result<Array> {
    structure(
        vec![
            ("Type".into(), chars(kind, cancel)?),
            ("Enum".into(), cell(0, 0, vec![], cancel)?),
            (
                "Attributes".into(),
                cell(
                    1,
                    1,
                    vec![chars(
                        if read_only { "read-only" } else { "read-write" },
                        cancel,
                    )?],
                    cancel,
                )?,
            ),
        ],
        cancel,
    )
}

/// Struct with one field per name (names that are not valid field names are
/// left out).
fn name_struct(names: impl Iterator<Item = (String, Array)>, cancel: &AtomicBool) -> Result<Array> {
    let mut fields: Vec<(String, Array)> = Vec::new();
    for (n, v) in names {
        if crate::blocksim::registry::valid_model_name(&n) && !fields.iter().any(|(f, _)| *f == n) {
            fields.push((n, v));
        }
    }
    structure(fields, cancel)
}

fn port_xy(pos: [f64; 4], k: usize, n: usize, left: bool) -> [f64; 2] {
    let y = pos[1] + (pos[3] - pos[1]) * (2 * k + 1) as f64 / (2 * n.max(1)) as f64;
    [if left { pos[0] } else { pos[2] }, y.round()]
}

fn port_connectivity(d: &Diagram, b: usize, cancel: &AtomicBool) -> Result<Array> {
    let block = &d.blocks[b];
    let ins = block.ports.inport.len();
    let outs = block.ports.outport.len();
    let names: Vec<String> = [
        "Type", "Position", "SrcBlock", "SrcPort", "DstBlock", "DstPort",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    let mut slots = Vec::new();
    let mut count = 0;
    let mut push =
        |kind: String, xy: [f64; 2], src: (Array, Array), dst: (Array, Array)| -> Result<()> {
            slots.extend(
                [chars(&kind, cancel)?, row(&xy)?, src.0, src.1, dst.0, dst.1].map(Arc::new),
            );
            count += 1;
            Ok(())
        };
    let empty = || row_or_empty(&[]);
    for k in 0..ins {
        let dst = PortRef {
            block: b,
            port: k + 1,
            kind: PortKind::Inport,
        };
        let (sb, sp) = match d.line_into(dst) {
            Some(l) => {
                let src = d.lines[l].src;
                let p = match src.kind {
                    PortKind::State => d.blocks[src.block].ports.outport.len() + src.port - 1,
                    _ => src.port - 1,
                };
                (d.blocks[src.block].handle, p as f64)
            }
            None => (-1., -1.),
        };
        push(
            (k + 1).to_string(),
            port_xy(block.position, k, ins, true),
            (num(sb), num(sp)),
            (row(&[])?, row(&[])?),
        )?;
    }
    for (kind, n) in [
        (PortKind::Outport, outs),
        (PortKind::State, block.ports.state.len()),
    ] {
        for k in 0..n {
            let src = PortRef {
                block: b,
                port: k + 1,
                kind,
            };
            let (mut hs, mut ps) = (Vec::new(), Vec::new());
            if let Some(l) = d.line_from(src) {
                for dst in &d.lines[l].dsts {
                    hs.push(d.blocks[dst.block].handle);
                    ps.push((dst.port - 1) as f64);
                }
            }
            let label = if kind == PortKind::State {
                "state".to_string()
            } else {
                (k + 1).to_string()
            };
            push(
                label,
                port_xy(block.position, k, n, false),
                (empty()?, empty()?),
                (row(&hs)?, row(&ps)?),
            )?;
        }
    }
    Ok(Array::Struct(StructArray::from_slots(
        count, 1, names, slots, cancel,
    )?))
}

/// `ctl`: the Enable, Trigger and Action inputs within `inport` (stage 2 q3).
fn port_struct(
    lists: [&[f64]; 3],
    ctl: &[std::ops::Range<usize>; 3],
    cancel: &AtomicBool,
) -> Result<Array> {
    let [inport, outport, state] = lists;
    let data = &inport[..ctl[0].start.min(inport.len())];
    let part = |r: &std::ops::Range<usize>| inport.get(r.clone()).unwrap_or(&[]);
    let mut fields = Vec::new();
    for (name, v) in [
        ("Inport", data),
        ("Outport", outport),
        ("Enable", part(&ctl[0])),
        ("Trigger", part(&ctl[1])),
        ("State", state),
        ("LConn", &[][..]),
        ("RConn", &[][..]),
        ("Ifaction", part(&ctl[2])),
        ("Reset", &[][..]),
        ("Event", &[][..]),
    ] {
        fields.push((name.to_string(), row_or_empty(v)?));
    }
    structure(fields, cancel)
}

fn block_value(
    reg: &Registry,
    m: usize,
    b: usize,
    key: &str,
    cancel: &AtomicBool,
) -> Result<Array> {
    let d = &reg.diagrams[m];
    let block = &d.blocks[b];
    let path = d.block_path(b);
    // stage 3 a: the value a Display block showed at the end of the last
    // run (its input at the last decimated hit, as a row); [] before a run.
    if block.block_type == "Display" && key.eq_ignore_ascii_case("DisplayedValue") {
        return row_or_empty(reg.live.displayed(&d.name, &path).unwrap_or(&[]));
    }
    let canonical = BLOCK_OBJECT
        .iter()
        .find(|(n, ..)| n.eq_ignore_ascii_case(key))
        .map(|(n, ..)| *n);
    Ok(match canonical {
        Some("Name") => chars(&block.name, cancel)?,
        Some("Parent" | "Path") if block.parent.is_empty() => chars(&d.name, cancel)?,
        Some("Parent" | "Path") => chars(&format!("{}/{}", d.name, block.parent), cancel)?,
        Some("BlockType") => chars(&block.block_type, cancel)?,
        Some("Handle") => num(block.handle),
        Some("Position") => row(&block.position)?,
        Some("Type") => chars("block", cancel)?,
        Some("MaskType") => {
            let mt = if !block.mask_type.is_empty() {
                block.mask_type.as_str()
            } else {
                block.param("MaskType").unwrap_or("")
            };
            chars(mt, cancel)?
        }
        Some("Mask") => {
            let masked = !block.mask_type.is_empty()
                || block
                    .param("Mask")
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"));
            chars(on_off(masked), cancel)?
        }
        Some("SFBlockType") => {
            let sf = match (block.block_type.as_str(), block.mask_type.as_str()) {
                ("SubSystem", "Stateflow") => "Chart",
                ("SubSystem", "MATLAB Function") => "MATLAB Function",
                _ => "NONE",
            };
            chars(sf, cancel)?
        }
        Some("ReferenceBlock") => {
            let reference = match block.library_row() {
                Some(row) if !block.mask_type.is_empty() => row.path(),
                _ => String::new(),
            };
            chars(&reference, cancel)?
        }
        Some("Ports") => {
            let p = &block.ports;
            let [e, t, a] = crate::blocksim::blocks::p1::control_ranges(d, b);
            row(&[
                e.start.min(p.inport.len()) as f64,
                p.outport.len() as f64,
                e.len() as f64,
                t.len() as f64,
                p.state.len() as f64,
                0.,
                0.,
                a.len() as f64,
                0.,
            ])?
        }
        Some("PortHandles") => {
            let p = &block.ports;
            let ctl = crate::blocksim::blocks::p1::control_ranges(d, b);
            port_struct([&p.inport, &p.outport, &p.state], &ctl, cancel)?
        }
        Some("LineHandles") => {
            let p = &block.ports;
            let lines = |kind: PortKind, n: usize| -> Vec<f64> {
                (1..=n)
                    .map(|port| {
                        let r = PortRef {
                            block: b,
                            port,
                            kind,
                        };
                        let l = if kind == PortKind::Inport {
                            d.line_into(r)
                        } else {
                            d.line_from(r)
                        };
                        l.map_or(-1., |l| d.lines[l].handle)
                    })
                    .collect()
            };
            port_struct(
                [
                    &lines(PortKind::Inport, p.inport.len()),
                    &lines(PortKind::Outport, p.outport.len()),
                    &lines(PortKind::State, p.state.len()),
                ],
                &crate::blocksim::blocks::p1::control_ranges(d, b),
                cancel,
            )?
        }
        Some("PortConnectivity") => port_connectivity(d, b, cancel)?,
        Some("DialogParameters") => {
            if block.params.is_empty() {
                row_or_empty(&[])?
            } else {
                name_struct(
                    block
                        .params
                        .iter()
                        .map(|(n, _)| {
                            let info = structure(
                                vec![
                                    ("Prompt".into(), chars(n, cancel)?),
                                    ("Type".into(), chars("string", cancel)?),
                                    ("Enum".into(), cell(0, 0, vec![], cancel)?),
                                    (
                                        "Attributes".into(),
                                        cell(1, 1, vec![chars("read-write", cancel)?], cancel)?,
                                    ),
                                ],
                                cancel,
                            );
                            info.map(|i| (n.clone(), i))
                        })
                        .collect::<Result<Vec<_>>>()?
                        .into_iter(),
                    cancel,
                )?
            }
        }
        Some("ObjectParameters") => {
            let mut all = Vec::new();
            for (n, kind, ro) in BLOCK_OBJECT {
                all.push(((*n).to_string(), param_info(kind, *ro, cancel)?));
            }
            for (n, _) in block.attrs.iter().chain(&block.params) {
                all.push((n.clone(), param_info("string", false, cancel)?));
            }
            name_struct(all.into_iter(), cancel)?
        }
        Some("SortedOrder") => {
            let text = reg
                .sorted_order_of(d.handle, &path)
                .map(|k| format!("0:{k}"))
                .unwrap_or_default();
            chars(&text, cancel)?
        }
        _ => {
            if let Some(k) = block.param_index(key) {
                let (name, v) = (&block.params[k].0, block.params[k].1.as_str());
                if name == "VariantControls"
                    && let Ok(entries) =
                        crate::blocksim::blocks::s4_variant::parse_variant_controls(v)
                {
                    let items = entries
                        .iter()
                        .map(|s| chars(s, cancel))
                        .collect::<Result<Vec<_>>>()?;
                    return cell(1, items.len(), items, cancel);
                }
                return chars(v, cancel);
            }
            if let Some(k) = block.attr_index(key) {
                return chars(&block.attrs[k].1, cancel);
            }
            if let Some((_, slot)) = mask_slot(block, key) {
                let values = block.param("MaskValueString").unwrap_or("");
                return chars(values.split('|').nth(slot - 1).unwrap_or(""), cancel);
            }
            return Err(format!(
                "'{path}' ({} block) does not have a parameter named '{key}'.",
                block.block_type
            ));
        }
    })
}

/// The parameter `key` that the mask of `block` defines: its name and its
/// place (from 1) in MaskValueString.
fn mask_slot(block: &crate::blocksim::diagram::BlockRec, key: &str) -> Option<(String, usize)> {
    if !block
        .param("Mask")
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("on"))
    {
        return None;
    }
    block
        .param("MaskVariables")
        .unwrap_or("")
        .split(';')
        .find_map(|item| {
            let (name, place) = item.split_once('=')?;
            let name = name.trim();
            if !name.eq_ignore_ascii_case(key) {
                return None;
            }
            let slot = place.trim().strip_prefix(['@', '&'])?.parse().ok()?;
            (1..=MAX_MASK_SLOTS)
                .contains(&slot)
                .then(|| (name.to_string(), slot))
        })
}

/// `bdIsLoaded(names)`: for each name, whether a model of that name is loaded.
fn bd_is_loaded(e: &Engine, args: &[Value]) -> Result<Value> {
    Engine::arity_check("bdIsLoaded", args, &[1])?;
    let bad = || {
        "bdIsLoaded: the input must be the name of a block diagram, or a cell array or string array of names."
            .to_string()
    };
    let reg = e.blocksim_reg();
    let loaded = |name: &str| reg.model_index(name).is_some();
    let list = match &args[0] {
        Value::Container(Array::Cell(c)) => {
            let mut names = Vec::with_capacity(c.len());
            for i in 0..c.len() {
                names.push(text_of_array(c.get_linear(i)?, &e.cancel).ok_or_else(bad)?);
            }
            Some((c.rows(), c.cols(), names))
        }
        Value::Container(Array::Str(s)) if s.len() != 1 => {
            let names = s
                .data()
                .iter()
                .map(|t| t.as_deref().unwrap_or("").to_string())
                .collect();
            Some((s.rows(), s.cols(), names))
        }
        _ => None,
    };
    match list {
        Some((r, c, names)) => {
            let answers = names.iter().map(|n| u8::from(loaded(n))).collect();
            Ok(Value::Logical(crate::LogicalMatrix::from_canonical_vec(
                r, c, answers,
            )?))
        }
        None => {
            let name = e
                .bs_text_arg("bdIsLoaded", "the name", &args[0])
                .map_err(|_| bad())?;
            Ok(Value::Logical(crate::LogicalMatrix::scalar(loaded(&name))))
        }
    }
}

fn model_value(reg: &Registry, m: usize, key: &str, cancel: &AtomicBool) -> Result<Array> {
    let d = &reg.diagrams[m];
    let canonical = MODEL_OBJECT
        .iter()
        .find(|(n, ..)| n.eq_ignore_ascii_case(key))
        .map(|(n, ..)| *n);
    Ok(match canonical {
        Some("Name") => chars(&d.name, cancel)?,
        Some("Handle") => num(d.handle),
        Some("Type") => chars("block_diagram", cancel)?,
        Some("BlockDiagramType") => chars("model", cancel)?,
        Some("Dirty") => chars(on_off(d.dirty), cancel)?,
        Some("FileName") => chars(
            &d.file
                .as_ref()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default(),
            cancel,
        )?,
        Some("Parent" | "Path") => chars("", cancel)?,
        Some("SimulationStatus") => {
            let status = reg.live.get(&d.name).map(|l| l.status());
            chars(
                status
                    .unwrap_or(crate::blocksim::live::Status::Stopped)
                    .name(),
                cancel,
            )?
        }
        Some("SimulationTime") => num(reg.live.get(&d.name).map_or(0., |l| l.time())),
        Some("Blocks") => {
            let names = d
                .blocks
                .iter()
                .map(|b| chars(&b.name, cancel))
                .collect::<Result<Vec<_>>>()?;
            let n = names.len();
            cell(n, 1, names, cancel)?
        }
        Some("SortedList") => {
            let handles: Vec<f64> = reg
                .sorted_list(d.handle)
                .map(|list| list.iter().map(|(_, h)| *h).collect())
                .unwrap_or_default();
            if handles.is_empty() {
                row_or_empty(&[])?
            } else {
                column(&handles)?
            }
        }
        Some("ObjectParameters") => {
            let mut all = Vec::new();
            for (n, kind, ro) in MODEL_OBJECT {
                all.push(((*n).to_string(), param_info(kind, *ro, cancel)?));
            }
            for n in d.config.keys() {
                all.push((n.clone(), param_info("string", false, cancel)?));
            }
            name_struct(all.into_iter(), cancel)?
        }
        _ => match d.config_key(key) {
            Some(k) => chars(&d.config[k], cancel)?,
            None => {
                return Err(format!(
                    "block diagram '{}' does not have a parameter named '{key}'.",
                    d.name
                ));
            }
        },
    })
}

fn line_value(reg: &Registry, m: usize, l: usize, key: &str, cancel: &AtomicBool) -> Result<Array> {
    let d = &reg.diagrams[m];
    let line = &d.lines[l];
    let dst_blocks: Vec<f64> = line.dsts.iter().map(|p| d.blocks[p.block].handle).collect();
    let dst_ports: Vec<f64> = line.dsts.iter().map(|p| d.port_handle(*p)).collect();
    Ok(match key.to_ascii_lowercase().as_str() {
        "type" => chars("line", cancel)?,
        "handle" => num(line.handle),
        "parent" => chars(&d.name, cancel)?,
        "name" => chars(&d.signal(line.src).name, cancel)?,
        "srcblockhandle" => num(d.blocks[line.src.block].handle),
        "srcporthandle" => num(d.port_handle(line.src)),
        "dstblockhandle" => column(&dst_blocks)?,
        "dstporthandle" => column(&dst_ports)?,
        _ => {
            return Err(format!(
                "A line in '{}' does not have a parameter named '{key}'.",
                d.name
            ));
        }
    })
}

fn port_value(
    reg: &Registry,
    m: usize,
    p: PortRef,
    key: &str,
    cancel: &AtomicBool,
) -> Result<Array> {
    let d = &reg.diagrams[m];
    let line = if p.kind == PortKind::Inport {
        d.line_into(p)
    } else {
        d.line_from(p)
    };
    Ok(match key.to_ascii_lowercase().as_str() {
        "type" => chars("port", cancel)?,
        "handle" => num(d.port_handle(p)),
        "parent" => chars(&d.block_path(p.block), cancel)?,
        "porttype" => chars(
            match p.kind {
                PortKind::Inport => "inport",
                PortKind::Outport => "outport",
                PortKind::State => "state",
            },
            cancel,
        )?,
        "portnumber" => num(p.port as f64),
        "line" => num(line.map_or(-1., |l| d.lines[l].handle)),
        // The signal an input port reads is named and logged at its source.
        "name" => chars(&d.signal(p).name, cancel)?,
        "datalogging" => chars(on_off(d.signal(p).logged), cancel)?,
        _ => {
            return Err(format!(
                "A port of '{}' does not have a parameter named '{key}'.",
                d.block_path(p.block)
            ));
        }
    })
}

fn get_value(reg: &Registry, obj: Obj, key: &str, cancel: &AtomicBool) -> Result<Array> {
    match obj {
        Obj::Model(m) => model_value(reg, m, key, cancel),
        Obj::Block(m, b) => block_value(reg, m, b, key, cancel),
        Obj::Line(m, l) => line_value(reg, m, l, key, cancel),
        Obj::Port(m, p) => port_value(reg, m, p, key, cancel),
    }
}

// ------------------------------------------------------- model workspace
pub(super) const MODEL_WORKSPACE_CLASS: &str = "Simulink.ModelWorkspace";
pub const MODEL_WORKSPACE_METHODS: &[&str] =
    &["assignin", "getVariable", "hasVariable", "evalin", "clear"];

fn model_workspace_index(e: &Engine, handle: f64) -> Result<usize> {
    match e.blocksim_reg().resolve_handle(handle) {
        Ok(Obj::Model(m)) => Ok(m),
        _ => Err("Invalid or deleted Simulink.ModelWorkspace object.".into()),
    }
}

fn model_workspace_check(
    e: &Engine,
    m: usize,
    values: &std::collections::BTreeMap<String, Array>,
) -> Result<()> {
    crate::blocksim::workspace::validate(values, e.limits.memory_bytes)?;
    let bytes: usize = e
        .blocksim_reg()
        .diagrams
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let vars = if i == m { values } else { &d.workspace };
            vars.iter()
                .map(|(n, a)| n.len().saturating_add(a.retained_bytes()))
                .sum::<usize>()
        })
        .sum();
    if bytes > e.limits.memory_bytes {
        return Err("Model workspaces exceed the workspace memory limit.".into());
    }
    Ok(())
}

pub fn model_workspace_method(
    e: &mut Engine,
    handle: f64,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if name == "isvalid" {
        Engine::arity_check(name, args, &[0])?;
        return Ok(Some(Value::Logical(crate::LogicalMatrix::scalar(
            model_workspace_index(e, handle).is_ok(),
        ))));
    }
    if !MODEL_WORKSPACE_METHODS.contains(&name) {
        return Ok(None);
    }
    let m = model_workspace_index(e, handle)?;
    e.check_cancel()?;
    let value = match name {
        "assignin" => {
            Engine::arity_check(name, args, &[2])?;
            let var = e.bs_text_arg(name, "the variable name", &args[0])?;
            Engine::validate_workspace_name(&var)?;
            let value = match super::blocksim_a1::to_model_workspace(e, &args[1])? {
                Some(stored) => stored,
                None => args[1].clone().array(&e.cancel)?,
            };
            let mut vars = e.blocksim_reg().diagrams[m].workspace.clone();
            vars.insert(var, value);
            model_workspace_check(e, m, &vars)?;
            e.blocksim_reg_mut().diagrams[m].workspace = vars;
            e.blocksim_reg_mut().diagrams[m].dirty = true;
            Value::Void
        }
        "getVariable" | "hasVariable" => {
            Engine::arity_check(name, args, &[1])?;
            let var = e.bs_text_arg(name, "the variable name", &args[0])?;
            let value = e.blocksim_reg().diagrams[m].workspace.get(&var).cloned();
            if name == "hasVariable" {
                Value::Logical(crate::LogicalMatrix::scalar(value.is_some()))
            } else if let Some(object) = match &value {
                Some(a) => super::blocksim_a1::from_model_workspace(e, a)?,
                None => None,
            } {
                object
            } else {
                into_value(value.ok_or_else(|| {
                    format!(
                        "Unrecognized function or variable '{var}' in model workspace '{}'.",
                        e.blocksim_reg().diagrams[m].name
                    )
                })?)
            }
        }
        "clear" => {
            if args.len() > crate::blocksim::workspace::MAX_VARIABLES {
                return Err("clear: too many variable names.".into());
            }
            let names = args
                .iter()
                .map(|v| e.bs_text_arg(name, "a variable name", v))
                .collect::<Result<Vec<_>>>()?;
            let d = &mut e.blocksim_reg_mut().diagrams[m];
            if names.is_empty() {
                d.workspace.clear();
            } else {
                for n in names {
                    d.workspace.remove(&n);
                }
            }
            d.dirty = true;
            Value::Void
        }
        "evalin" => return model_workspace_eval(e, handle, args, true, out).map(Some),
        _ => unreachable!(),
    };
    Ok(Some(value))
}

/// Execute with a separate interpreter frame so assignments and clear affect
/// only the model, and restore the caller even after errors or cancellation.
pub fn model_workspace_eval(
    e: &mut Engine,
    handle: f64,
    args: &[Value],
    requested: bool,
    out: &mut Execution,
) -> Result<Value> {
    Engine::arity_check("evalin", args, &[1])?;
    let code = e.bs_text_arg("evalin", "the expression", &args[0])?;
    if code.len() > crate::blocksim::diagram::MAX_VALUE {
        return Err("evalin: model workspace expression exceeds 65536 bytes.".into());
    }
    let m = model_workspace_index(e, handle)?;
    e.lng_sync()?;
    let vars = e.blocksim_reg().diagrams[m].workspace.clone();
    let caller = super::lang_more::LngWorkspace {
        numeric: std::mem::take(&mut e.variables),
        logical: std::mem::take(&mut e.logical_variables),
        complex: std::mem::take(&mut e.complex_variables),
        containers: std::mem::take(&mut e.container_variables),
    };
    e.reset_ws_bytes_hint();
    e.lng_enter(caller, MODEL_WORKSPACE_CLASS.into(), Vec::new());
    let arguments = e.functions.arguments.take();
    for (name, a) in vars {
        e.publish_array(name, a);
    }
    let result = e.langx_run(&code, requested, out);
    let values = e.workspace();
    let keep = result.as_ref().map(std::slice::from_ref).unwrap_or(&[]);
    let (caller, cleanup) = e.lng_leave(out, keep);
    e.variables = caller.numeric;
    e.logical_variables = caller.logical;
    e.complex_variables = caller.complex;
    e.container_variables = caller.containers;
    e.functions.arguments = arguments;
    e.reset_ws_bytes_hint();
    let m = model_workspace_index(e, handle)?;
    model_workspace_check(e, m, &values)?;
    e.blocksim_reg_mut().diagrams[m].workspace = values;
    e.blocksim_reg_mut().diagrams[m].dirty = true;
    result.and_then(|v| cleanup.map(|()| v))
}

/// Handle state (`ObjState::Ext`) for `Simulink.ModelWorkspace`.
#[derive(Clone, Copy)]
pub(crate) struct ModelWorkspace(pub(crate) f64);

pub(super) fn model_workspace_new(e: &mut Engine, handle: f64) -> Result<Value> {
    if let Some(existing) = super::objects::obj_ext_find::<ModelWorkspace>(e, |m| m.0 == handle)? {
        return Ok(existing);
    }
    super::objects::obj_new_ext(e, Box::new(ModelWorkspace(handle)))
}

pub fn model_workspace_handle(e: &Engine, value: &Value) -> Option<f64> {
    super::objects::obj_ext::<ModelWorkspace>(e, value).map(|m| m.0)
}

/// The Simulink.SimulationData object a value holds, if it is one.
pub(super) fn sim_data_value(e: &Engine, v: &Value) -> Option<Arc<SimData>> {
    super::objects::obj_ext::<Arc<SimData>>(e, v).cloned()
}

/// True when `v` is a scalar `Simulink.SimulationOutput` object.
pub(super) fn is_sim_output(e: &Engine, v: &Value) -> bool {
    super::objects::obj_ext::<Arc<SimulationOutput>>(e, v).is_some()
}

/// A new Simulink.SimulationOutput holding the logged variables of a run.
pub(super) fn sim_output_new(e: &mut Engine, o: SimulationOutput) -> Result<Value> {
    super::objects::obj_new_ext(e, Box::new(Arc::new(o)))
}

/// A new Simulink.SimulationData.Dataset, or one of its elements.
pub(super) fn sim_data_new(e: &mut Engine, d: SimData) -> Result<Value> {
    super::objects::obj_new_ext(e, Box::new(Arc::new(d)))
}

pub(super) fn readonly_sim_assign(
    e: &mut Engine,
    id: u64,
    name: &str,
    _steps: &[crate::syntax::PathStep],
    _value: Array,
    _out: &mut Execution,
) -> Result<()> {
    let class = e.obj_class_name(id);
    Err(format!(
        "You cannot set the read-only property '{name}' of {class}."
    ))
}

fn sim_output_obj_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    _out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    let Some(o) = super::objects::obj_ext_any::<Arc<SimulationOutput>>(e, id).cloned() else {
        return Ok(None);
    };
    Ok(sim_output_method(e, &o, name, rest)?.map(Some))
}

fn sim_data_obj_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    _out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    let Some(d) = super::objects::obj_ext_any::<Arc<SimData>>(e, id).cloned() else {
        return Ok(None);
    };
    Ok(sim_data_method(e, &d, name, rest)?.map(Some))
}

fn sim_data_obj_equal(e: &mut Engine, id: u64, other: u64) -> Result<Option<bool>> {
    let (Some(a), Some(b)) = (
        super::objects::obj_ext_any::<Arc<SimData>>(e, id),
        super::objects::obj_ext_any::<Arc<SimData>>(e, other),
    ) else {
        return Ok(None);
    };
    Ok(Some(a.same(b, |x, y| {
        super::objects::obj_same_timeseries_or_id(e, x, y)
    })))
}

fn sim_data_obj_brace(
    e: &mut Engine,
    id: u64,
    args: &[Expr],
    out: &mut Execution,
) -> Result<Value> {
    let d = super::objects::obj_ext_any::<Arc<SimData>>(e, id)
        .expect("SimData object state")
        .clone();
    sim_data_brace(e, &d, args, out)
}

fn model_workspace_obj_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    let Some(handle) = super::objects::obj_ext_any::<ModelWorkspace>(e, id).map(|m| m.0) else {
        return Ok(None);
    };
    Ok(model_workspace_method(e, handle, name, rest, out)?.map(Some))
}

impl crate::engine::objects::ObjectState for ModelWorkspace {
    fn class_name(&self) -> &'static str {
        MODEL_WORKSPACE_CLASS
    }
    fn bytes(&self) -> usize {
        8
    }
    fn clone_box(&self) -> Box<dyn crate::engine::objects::ObjectState> {
        Box::new(*self)
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn property(&self, _e: &Engine, name: &str) -> Result<Value> {
        Err(format!(
            "Unrecognized property '{name}' for class '{MODEL_WORKSPACE_CLASS}'."
        ))
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(MODEL_WORKSPACE_METHODS)
    }
    fn method(&self) -> Option<crate::engine::objects::ObjExtMethod> {
        Some(model_workspace_obj_method)
    }
    fn assign(&self) -> Option<crate::engine::objects::ObjExtAssign> {
        Some(readonly_sim_assign)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(MODEL_WORKSPACE_CLASS)
    }
    fn skip_method_arg_guards(&self) -> bool {
        true
    }
    fn rejects_parser_methods(&self) -> bool {
        true
    }
}

/// Object state (`ObjState::Ext`): Simulink.SimulationOutput, a read-only value object.
impl crate::engine::objects::SharedObjectState for crate::blocksim::output::SimulationOutput {
    fn class_name(&self) -> &'static str {
        crate::blocksim::output::CLASS
    }
    fn bytes(&self) -> usize {
        crate::blocksim::output::SimulationOutput::bytes(self)
    }
    // The datasets and timeseries a run logged are objects themselves.
    fn push_children<'a>(&'a self, pending: &mut Vec<&'a crate::Array>) {
        pending.extend(self.vars().iter().map(|(_, v)| v))
    }
    fn property(
        &self,
        e: &crate::engine::Engine,
        name: &str,
    ) -> crate::Result<crate::engine::Value> {
        crate::blocksim::output::SimulationOutput::property(self, name, &e.cancel)
            .map(crate::engine::Value::from)
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(&SIM_OUTPUT_METHODS)
    }
    fn method(&self) -> Option<crate::engine::objects::ObjExtMethod> {
        Some(sim_output_obj_method)
    }
    fn assign(&self) -> Option<crate::engine::objects::ObjExtAssign> {
        Some(readonly_sim_assign)
    }
    fn body(&self, _e: &crate::engine::Engine) -> String {
        crate::blocksim::output::SimulationOutput::body(self)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(crate::blocksim::output::CLASS)
    }
    fn value_class(&self) -> Option<&'static str> {
        Some(crate::blocksim::output::CLASS)
    }
    fn concat_noun(&self) -> Option<String> {
        Some(format!("a {}", crate::blocksim::output::CLASS))
    }
    fn is_sim_array_element(&self) -> bool {
        true
    }
    fn rejects_parser_methods(&self) -> bool {
        true
    }
}

/// Object state (`ObjState::Ext`): Simulink.SimulationData objects, read-only values.
impl crate::engine::objects::SharedObjectState for SimData {
    fn class_name(&self) -> &'static str {
        SimData::class(self)
    }
    fn bytes(&self) -> usize {
        SimData::bytes(self)
    }
    fn push_children<'a>(&'a self, pending: &mut Vec<&'a crate::Array>) {
        SimData::push_children(self, pending)
    }
    fn property(
        &self,
        e: &crate::engine::Engine,
        name: &str,
    ) -> crate::Result<crate::engine::Value> {
        SimData::property(self, name, &e.cancel).map(crate::engine::Value::from)
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(SimData::methods(self))
    }
    fn method(&self) -> Option<crate::engine::objects::ObjExtMethod> {
        Some(sim_data_obj_method)
    }
    fn assign(&self) -> Option<crate::engine::objects::ObjExtAssign> {
        Some(readonly_sim_assign)
    }
    fn equal_engine(&self) -> Option<crate::engine::objects::ObjExtEqual> {
        Some(sim_data_obj_equal)
    }
    fn equal_before_identity(&self) -> bool {
        true
    }
    fn brace(&self) -> Option<crate::engine::objects::ObjExtBrace> {
        Some(sim_data_obj_brace)
    }
    fn body(&self, _e: &crate::engine::Engine) -> String {
        SimData::body(self)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(SimData::class(self))
    }
    fn value_class(&self) -> Option<&'static str> {
        Some(SimData::class(self))
    }
    fn concat_noun(&self) -> Option<String> {
        Some(format!("a {}", SimData::class(self)))
    }
    fn is_logged_data(&self) -> bool {
        true
    }
    fn rejects_parser_methods(&self) -> bool {
        true
    }
}

/// Runs the setup of the Level-2 MATLAB S-Function block `b` of model `m`
/// and gives the block the ports it declares. A setup that fails (the file
/// is missing, the parameters do not match yet) leaves the ports as they
/// are; the run reports the error.
fn sync_msfcn_ports(e: &mut Engine, m: usize, b: usize) {
    let rec = e.blocksim_reg().diagrams[m].blocks[b].clone();
    let mut out = Execution::default();
    let mut eval = |text: &str| {
        e.bs_eval_base(text, &mut out)
            .map_err(|err| err.to_string())
    };
    let counts = {
        let mut p = crate::blocksim::blocks::Params::new(&rec, &mut eval);
        crate::blocksim::blocks::msfcn::MSFunction::new(&mut p).map(|s| s.counts())
    };
    if let Ok(counts) = counts {
        let d = &e.blocksim_reg().diagrams[m].blocks[b];
        if d.ports.inport.len() != counts.inputs || d.ports.outport.len() != counts.outputs {
            let reg = e.blocksim_reg_mut();
            reg.diagrams[m].set_block_port_counts(b, counts, &mut reg.handles);
        }
    }
}
