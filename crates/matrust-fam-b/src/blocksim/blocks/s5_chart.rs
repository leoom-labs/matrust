//! Stage 5 pieces `s5a` & `s5c`: the Stateflow `Chart` block (`sflib/Chart`),
//! the private per-chart MATLAB interpreter API ([`ChartEngine`]), and chart
//! runtime stepping (`Discrete` and `Inherited` updates, held outputs, state
//! reset on each `sim`, and live active-state reporting).
use super::super::block::ZcControl;
use super::super::block::{Ctx, Ports, R, RunInfo, SampleTime, SimBlock};
use super::super::compile::MAX_SIGNAL_VALUES;
use super::super::live::ActiveState;
use super::super::signal::{DType, Dims, Signal};
use super::super::stateflow::continuous::Continuous;
use super::super::stateflow::label::{
    StateLabel, TransitionLabel, parse_state_label, parse_transition_label,
};
use super::super::stateflow::model::{
    ActionLanguage, ChartModel, ChartUpdate, DataScope, EventTrigger, SfData, SfId,
};
use super::super::stateflow::runtime::{ChartRuntime, StepContext};
use super::Params;
use crate::engine::Value;
use crate::syntax::{Expr, Statement};
use crate::{Array, Engine, LogicalMatrix, Matrix};

// --------------------------------------------------------------- ChartEngine

/// Private MATLAB interpreter owned by one compiled Stateflow chart instance
/// (coord decision 2: one action-language implementation on the existing
/// interpreter, no second MATLAB-subset evaluator).
///
/// Runtime pieces (`s5c`..`s5i`) use this small API to:
/// - load/read chart data (`set_data`, `set_signal`, `set_scalar`, `get_data`,
///   `get_signal`, `get_scalar`),
/// - run pre-parsed state/transition actions (`run_action`), and
/// - evaluate pre-parsed guard conditions (`eval_guard`) or expressions
///   (`eval_expr`).
pub struct ChartEngine {
    engine: Engine,
}

impl Default for ChartEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ChartEngine {
    /// Creates a fresh private interpreter for a chart.
    pub fn new() -> Self {
        Self {
            engine: Engine::default(),
        }
    }

    /// Resets the interpreter workspace for a new simulation run.
    pub fn reset(&mut self) {
        self.engine = Engine::default();
    }

    /// Inserts a MATLAB [`Array`] under `name` in the chart workspace.
    pub fn set_data(&mut self, name: &str, value: Array) -> R<()> {
        self.engine
            .insert_array(name, value)
            .map_err(|e| format!("Stateflow data '{name}': {e}"))
    }

    /// Writes a real double [`Signal`] (with its [`Dims`]) into `name`.
    pub fn set_signal(&mut self, name: &str, dims: Dims, data: &[f64]) -> R<()> {
        let m = Matrix::from_column_vec(dims.rows(), dims.cols(), data.to_vec())
            .map_err(|e| format!("Stateflow data '{name}': {e}"))?;
        self.set_data(name, Array::Numeric(m))
    }

    /// Writes a typed signal (`DType::Boolean` -> `Logical`, else real double)
    /// into `name`.
    pub fn set_typed_signal(
        &mut self,
        name: &str,
        dims: Dims,
        dtype: DType,
        data: &[f64],
    ) -> R<()> {
        let array = match dtype {
            DType::Boolean => {
                let bits: Vec<u8> = data.iter().map(|&x| u8::from(x != 0.0)).collect();
                let cancel = self.engine.cancellation();
                let l = LogicalMatrix::from_column_vec(dims.rows(), dims.cols(), bits, &cancel)
                    .map_err(|e| format!("Stateflow data '{name}': {e}"))?;
                Array::Logical(l)
            }
            DType::Double => {
                let m = Matrix::from_column_vec(dims.rows(), dims.cols(), data.to_vec())
                    .map_err(|e| format!("Stateflow data '{name}': {e}"))?;
                Array::Numeric(m)
            }
            DType::Typed(class) => {
                let m = Matrix::from_column_vec(dims.rows(), dims.cols(), data.to_vec())
                    .map_err(|e| format!("Stateflow data '{name}': {e}"))?;
                let t = crate::TypedArray::from_matrix(class, &m)
                    .map_err(|e| format!("Stateflow data '{name}': {e}"))?;
                Array::Typed(t)
            }
        };
        self.set_data(name, array)
    }

    /// Writes a scalar double value into `name`.
    pub fn set_scalar(&mut self, name: &str, value: f64) -> R<()> {
        self.set_data(name, Array::Numeric(Matrix::scalar(value)))
    }

    /// Reads the raw MATLAB [`Array`] stored in `name`, if assigned.
    pub fn get_data(&self, name: &str) -> Option<Array> {
        self.engine.array(name)
    }

    /// Reads `name` as a real numeric [`Signal`] (accepts double, logical, and
    /// real typed numeric arrays; rejects complex and non-numeric values).
    pub fn get_signal(&self, name: &str) -> R<Signal> {
        match self.engine.array(name) {
            Some(Array::Numeric(m)) => Ok(Signal {
                rows: m.rows(),
                cols: m.cols(),
                data: m.data().to_vec(),
                im: Vec::new(),
            }),
            Some(Array::Logical(l)) => Ok(Signal {
                rows: l.rows(),
                cols: l.cols(),
                data: l.data().iter().map(|&b| f64::from(b)).collect(),
                im: Vec::new(),
            }),
            Some(Array::Typed(t)) => {
                let data = t
                    .to_f64_vec()
                    .map_err(|e| format!("Stateflow data '{name}': {e}"))?;
                Ok(Signal {
                    rows: t.rows(),
                    cols: t.cols(),
                    data,
                    im: Vec::new(),
                })
            }
            Some(Array::Complex(_)) => Err(format!(
                "Stateflow data '{name}' is complex; only real values are supported"
            )),
            Some(other) => Err(format!(
                "Stateflow data '{name}' must be numeric or logical, not {}",
                other.class()
            )),
            None => Err(format!("Stateflow data '{name}' is not assigned")),
        }
    }

    /// Reads `name` as a scalar `f64`.
    pub fn get_scalar(&self, name: &str) -> R<f64> {
        let sig = self.get_signal(name)?;
        match sig.data.as_slice() {
            [x] => Ok(*x),
            _ => Err(format!(
                "Stateflow data '{name}' must be a scalar (got {}x{})",
                sig.rows, sig.cols
            )),
        }
    }

    /// Executes pre-parsed MATLAB action statements in the chart workspace.
    pub fn run_action(&mut self, stmts: &[Statement]) -> R<()> {
        if stmts.is_empty() {
            return Ok(());
        }
        self.engine
            .sf_execute_statements(stmts)
            .map(|_| ())
            .map_err(|e| format!("Stateflow action error: {e}"))
    }

    /// Evaluates a pre-parsed MATLAB guard expression to `bool`.
    pub fn eval_guard(&mut self, expr: &Expr) -> R<bool> {
        self.engine
            .sf_eval_guard(expr)
            .map_err(|e| format!("Stateflow guard error: {e}"))
    }

    /// Evaluates a pre-parsed MATLAB expression and returns its [`Value`].
    pub fn eval_expr(&mut self, expr: &Expr) -> R<Value> {
        self.engine
            .sf_eval_expr(expr)
            .map_err(|e| format!("Stateflow expression error: {e}"))
    }

    /// Direct read-only access to the underlying private [`Engine`].
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Direct mutable access to the underlying private [`Engine`] (for `s5h`
    /// MATLAB functions and advanced runtime helpers).
    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }
}

// ------------------------------------------------------------- ResolvedData

/// One chart-level data item resolved at compile time.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedData {
    pub id: SfId,
    pub name: String,
    pub scope: DataScope,
    pub dims: Dims,
    pub dtype: DType,
    pub initial: Signal,
    pub explicit_dims: Option<Dims>,
    pub explicit_dtype: Option<DType>,
}

fn parse_dtype_spec(text: &str, name: &str) -> R<Option<DType>> {
    let t = text.trim();
    if t.is_empty() || t.starts_with("Inherit") || t.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    DType::parse(t).map(Some).ok_or_else(|| {
        format!(
            "Stateflow data '{name}': unsupported DataType '{t}' (use 'double', 'single', 'boolean', 'int8'..'uint64', or 'Inherit: Same as Simulink')"
        )
    })
}

fn parse_size_spec(p: &mut Params, text: &str, name: &str) -> R<Option<Dims>> {
    let t = text.trim();
    if t.is_empty() || t == "-1" {
        return Ok(None);
    }
    let m = (p.eval)(t)
        .map_err(|e| format!("Stateflow data '{name}': Size '{t}' cannot be evaluated: {e}"))?;
    let limit = MAX_SIGNAL_VALUES as f64;
    if m.data().iter().any(|x| !x.is_finite()) {
        return Err(format!(
            "Stateflow data '{name}': Size '{t}' must be finite"
        ));
    }
    match m.data() {
        [d] if *d == -1.0 => Ok(None),
        [n] if n.fract() == 0.0 && *n >= 1.0 && *n <= limit => Ok(Some(Dims::Vector(*n as usize))),
        [r, c]
            if r.fract() == 0.0
                && c.fract() == 0.0
                && *r >= 1.0
                && *c >= 1.0
                && (*r) * (*c) <= limit =>
        {
            Ok(Some(Dims::Matrix(*r as usize, *c as usize)))
        }
        _ => Err(format!(
            "Stateflow data '{name}': invalid Size '{t}' (use -1, a positive length, or [rows cols])"
        )),
    }
}

fn eval_data_value(p: &mut Params, expr: &str, what: &str) -> R<Signal> {
    let m = (p.eval)(expr).map_err(|e| format!("{what} ('{expr}') cannot be evaluated: {e}"))?;
    if m.is_nd() {
        return Err(format!(
            "{what} ('{expr}') must have at most two dimensions"
        ));
    }
    if m.data().is_empty() {
        return Err(format!("{what} ('{expr}') must not be empty"));
    }
    if m.data().len() > MAX_SIGNAL_VALUES {
        return Err(format!(
            "{what} exceeds the limit of {MAX_SIGNAL_VALUES} elements"
        ));
    }
    Ok(Signal {
        rows: m.rows(),
        cols: m.cols(),
        data: m.data().to_vec(),
        im: Vec::new(),
    })
}

fn fit_to_size(sig: Signal, explicit: Option<Dims>, name: &str) -> R<(Dims, Signal)> {
    let sig_dims = Dims::of_param(sig.rows, sig.cols, true);
    let Some(want) = explicit else {
        return Ok((sig_dims, sig));
    };
    if sig.data.len() == 1 && want.len() > 1 {
        return Ok((
            want,
            Signal {
                rows: want.rows(),
                cols: want.cols(),
                data: vec![sig.data[0]; want.len()],
                im: Vec::new(),
            },
        ));
    }
    if sig.data.len() != want.len()
        || (matches!(want, Dims::Matrix(r, c) if !(sig.rows == r && sig.cols == c) && sig.rows * sig.cols != want.len()))
    {
        return Err(format!(
            "Stateflow data '{name}': value dimensions {} do not match declared Size {want}",
            sig_dims
        ));
    }
    Ok((
        want,
        Signal {
            rows: want.rows(),
            cols: want.cols(),
            data: sig.data,
            im: Vec::new(),
        },
    ))
}

fn resolve_data_item(p: &mut Params, d: &SfData) -> R<ResolvedData> {
    let explicit_dtype = parse_dtype_spec(&d.data_type, &d.name)?;
    let explicit_dims = parse_size_spec(p, &d.size, &d.name)?;
    let dtype = explicit_dtype.unwrap_or(DType::Double);
    match d.scope {
        DataScope::Input => {
            let dims = explicit_dims.unwrap_or(Dims::SCALAR);
            Ok(ResolvedData {
                id: d.id,
                name: d.name.clone(),
                scope: d.scope,
                dims,
                dtype,
                initial: Signal::zeros(dims),
                explicit_dims,
                explicit_dtype,
            })
        }
        DataScope::Output | DataScope::Local => {
            let init_text = d.initial_value.trim();
            let (dims, initial) = if init_text.is_empty() {
                let dims = explicit_dims.unwrap_or(Dims::SCALAR);
                (dims, Signal::zeros(dims))
            } else {
                let val = eval_data_value(
                    p,
                    init_text,
                    &format!("Stateflow {} '{}' InitialValue", d.scope.as_str(), d.name),
                )?;
                fit_to_size(val, explicit_dims, &d.name)?
            };
            Ok(ResolvedData {
                id: d.id,
                name: d.name.clone(),
                scope: d.scope,
                dims,
                dtype,
                initial,
                explicit_dims,
                explicit_dtype,
            })
        }
        DataScope::Parameter => {
            let val = eval_data_value(
                p,
                &d.name,
                &format!("Stateflow Parameter '{}'", d.name),
            )
            .map_err(|e| {
                format!(
                    "Stateflow Parameter '{}' could not be resolved from model or base workspace: {e}",
                    d.name
                )
            })?;
            let (dims, initial) = fit_to_size(val, explicit_dims, &d.name)?;
            Ok(ResolvedData {
                id: d.id,
                name: d.name.clone(),
                scope: d.scope,
                dims,
                dtype,
                initial,
                explicit_dims,
                explicit_dtype,
            })
        }
        DataScope::Constant => {
            let init_text = d.initial_value.trim();
            let (dims, initial) = if init_text.is_empty() {
                let dims = explicit_dims.unwrap_or(Dims::SCALAR);
                (dims, Signal::zeros(dims))
            } else {
                let val =
                    eval_data_value(p, init_text, &format!("Stateflow Constant '{}'", d.name))?;
                fit_to_size(val, explicit_dims, &d.name)?
            };
            Ok(ResolvedData {
                id: d.id,
                name: d.name.clone(),
                scope: d.scope,
                dims,
                dtype,
                initial,
                explicit_dims,
                explicit_dtype,
            })
        }
        DataScope::Temporary => Err(format!(
            "Stateflow data '{}': Temporary scope is only valid inside a function",
            d.name
        )),
    }
}

// --------------------------------------------------------------- ChartBlock

/// Compiled runtime block for `sflib/Chart`.
pub struct ChartBlock {
    chart: ChartModel,
    parsed_states: Vec<StateLabel>,
    parsed_transitions: Vec<TransitionLabel>,
    runtime: ChartRuntime,
    continuous: Continuous,
    inputs: Vec<ResolvedData>,
    outputs: Vec<ResolvedData>,
    locals: Vec<ResolvedData>,
    parameters: Vec<ResolvedData>,
    constants: Vec<ResolvedData>,
    input_dims: Vec<Dims>,
    sample_time: SampleTime,
    resolved_rate: SampleTime,
    run_start: f64,
    held: Vec<Vec<f64>>,
    triggers: Vec<(String, EventTrigger, Option<f64>)>,
    calls: Vec<Option<u64>>,
    last_step_t: Option<f64>,
    engine: ChartEngine,
}

impl ChartBlock {
    /// Compiles a Chart `BlockRec` into a runtime [`ChartBlock`].
    pub fn new(p: &mut Params) -> R<Self> {
        let chart = p
            .rec
            .chart
            .as_deref()
            .cloned()
            .ok_or_else(|| "Chart block is missing its Stateflow chart model".to_string())?;
        chart.validate()?;
        if chart.action_language != ActionLanguage::Matlab {
            return Err("only MATLAB action language is supported in Stateflow charts".into());
        }

        // Parse every state and transition label ONCE at compile time.
        let mut parsed_states = Vec::with_capacity(chart.states.len());
        for st in &chart.states {
            let label_src = if st.label_string.trim().is_empty() {
                st.name.as_str()
            } else {
                st.label_string.as_str()
            };
            let parsed = parse_state_label(label_src).map_err(|e| e.to_string())?;
            parsed_states.push(parsed);
        }
        let mut parsed_transitions = Vec::with_capacity(chart.transitions.len());
        for tr in &chart.transitions {
            let parsed = parse_transition_label(&tr.label_string).map_err(|e| e.to_string())?;
            parsed_transitions.push(parsed);
        }

        // Compile the executable chart runtime and reject unsupported stage-5
        // features up front with explicit "not supported yet" errors.
        let runtime = ChartRuntime::compile(&chart, &parsed_states, &parsed_transitions)?;

        // Sample time from ChartUpdate + SampleTime dialog parameter.
        let sample_time = match chart.chart_update {
            ChartUpdate::Inherited => SampleTime::Inherited,
            ChartUpdate::Continuous => SampleTime::Continuous,
            ChartUpdate::Discrete => {
                let st = p.sample_time("SampleTime")?;
                match st {
                    SampleTime::Discrete { .. } | SampleTime::Inherited => st,
                    other => {
                        return Err(format!(
                            "ChartUpdate 'Discrete' requires a positive discrete SampleTime or -1, not {other:?}"
                        ));
                    }
                }
            }
        };

        // Resolve all chart-level data items in port / declaration order.
        let mut inputs = Vec::new();
        for d in chart.input_data() {
            inputs.push(resolve_data_item(p, d)?);
        }
        let mut outputs = Vec::new();
        for d in chart.output_data() {
            outputs.push(resolve_data_item(p, d)?);
        }
        let mut locals = Vec::new();
        for d in chart.local_data() {
            locals.push(resolve_data_item(p, d)?);
        }
        let mut parameters = Vec::new();
        for d in chart.parameter_data() {
            parameters.push(resolve_data_item(p, d)?);
        }
        let mut constants = Vec::new();
        for d in chart.constant_data() {
            constants.push(resolve_data_item(p, d)?);
        }

        let input_dims = inputs.iter().map(|d| d.dims).collect();
        let held = outputs.iter().map(|o| o.initial.data.clone()).collect();
        let triggers = chart
            .input_events()
            .into_iter()
            .map(|e| (e.name.clone(), e.trigger, None))
            .collect();
        let continuous = Continuous::compile(&chart, &runtime, &locals)?;
        let mut block = Self {
            continuous,
            triggers,
            calls: chart
                .output_events()
                .iter()
                .map(|e| (e.trigger == EventTrigger::FunctionCall).then_some(0))
                .collect(),
            chart,
            parsed_states,
            parsed_transitions,
            runtime,
            inputs,
            outputs,
            locals,
            parameters,
            constants,
            input_dims,
            sample_time,
            resolved_rate: sample_time,
            run_start: 0.0,
            held,
            last_step_t: None,
            engine: ChartEngine::new(),
        };
        block.init_engine()?;
        Ok(block)
    }

    /// True when `t` falls on a sample hit of this chart's resolved rate.
    fn is_sample_hit(&self, t: f64) -> bool {
        match self.resolved_rate {
            SampleTime::Discrete { period, offset } => {
                let k = ((t - offset) / period).round();
                if k < 0.0 {
                    return false;
                }
                let hit = offset + k * period;
                let scale = t.abs().max(hit.abs()).max(period);
                let tol = (1e-12 * scale)
                    .min(1e-3 * period)
                    .max(8.0 * f64::EPSILON * scale);
                (hit - t).abs() <= tol
            }
            SampleTime::Constant => {
                (t - self.run_start).abs() <= 1e-12 * self.run_start.abs().max(1.0)
            }
            SampleTime::Continuous | SampleTime::FixedInMinorStep | SampleTime::Inherited => true,
        }
    }

    /// Copies all Simulink Input port values into the private [`ChartEngine`].
    fn copy_inputs_to_engine(&mut self, c: &Ctx) -> R<()> {
        for (i, inp) in self.inputs.iter().enumerate() {
            let dims = self.input_dims.get(i).copied().unwrap_or(inp.dims);
            let raw = c.u(i);
            let need = dims.len();
            if raw.len() == need {
                self.engine
                    .set_typed_signal(&inp.name, dims, inp.dtype, raw)?;
            } else {
                let fill = raw.first().copied().unwrap_or(0.0);
                let buf = vec![fill; need];
                self.engine
                    .set_typed_signal(&inp.name, dims, inp.dtype, &buf)?;
            }
        }
        Ok(())
    }

    /// Reads all Output data variables back from [`ChartEngine`] into `self.held`.
    fn read_outputs_from_engine(&mut self) -> R<()> {
        for (k, o) in self.outputs.iter().enumerate() {
            let sig = self.engine.get_signal(&o.name)?;
            if sig.data.len() != o.dims.len() {
                return Err(format!(
                    "Stateflow Output '{}': action assigned {} elements, expected {} ({})",
                    o.name,
                    sig.data.len(),
                    o.dims.len(),
                    o.dims
                ));
            }
            self.held[k].copy_from_slice(&sig.data);
        }
        Ok(())
    }

    pub fn runtime(&self) -> &ChartRuntime {
        &self.runtime
    }

    /// Initializes the private [`ChartEngine`] with all resolved Parameter,
    /// Constant, Local, and Output data values.
    fn init_engine(&mut self) -> R<()> {
        self.engine.reset();
        for item in self
            .parameters
            .iter()
            .chain(self.constants.iter())
            .chain(self.locals.iter())
            .chain(self.outputs.iter())
        {
            self.engine
                .set_typed_signal(&item.name, item.dims, item.dtype, &item.initial.data)?;
        }
        Ok(())
    }

    pub fn chart(&self) -> &ChartModel {
        &self.chart
    }

    pub fn parsed_states(&self) -> &[StateLabel] {
        &self.parsed_states
    }

    pub fn parsed_transitions(&self) -> &[TransitionLabel] {
        &self.parsed_transitions
    }

    pub fn resolved_inputs(&self) -> &[ResolvedData] {
        &self.inputs
    }

    pub fn resolved_outputs(&self) -> &[ResolvedData] {
        &self.outputs
    }

    pub fn resolved_locals(&self) -> &[ResolvedData] {
        &self.locals
    }

    pub fn resolved_parameters(&self) -> &[ResolvedData] {
        &self.parameters
    }

    pub fn resolved_constants(&self) -> &[ResolvedData] {
        &self.constants
    }

    pub fn engine(&self) -> &ChartEngine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut ChartEngine {
        &mut self.engine
    }
}

impl SimBlock for ChartBlock {
    fn ports(&self) -> Ports {
        let counts = self.chart.port_counts();
        Ports::new(&vec![true; counts.inputs], counts.outputs)
    }

    fn sample_time(&self) -> SampleTime {
        self.sample_time
    }

    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.input_dims.clear();
        if !self.triggers.is_empty()
            && inputs
                .get(self.inputs.len())
                .is_none_or(|d| d.len() != self.triggers.len())
        {
            return Err(format!(
                "Chart input event port requires {} signal elements",
                self.triggers.len()
            ));
        }
        for (i, inp) in self.inputs.iter().enumerate() {
            let got = inputs.get(i).copied().unwrap_or(Dims::SCALAR);
            if let Some(want) = inp.explicit_dims
                && got != want
                && !(want.len() == got.len()
                    && matches!(
                        (got, want),
                        (Dims::Vector(_), Dims::Matrix(1, _) | Dims::Matrix(_, 1))
                            | (Dims::Matrix(1, _) | Dims::Matrix(_, 1), Dims::Vector(_))
                    ))
            {
                return Err(format!(
                    "Stateflow Input '{}': input signal has dimensions {got}, expected {want}",
                    inp.name
                ));
            }
            self.input_dims.push(got);
        }
        let mut out_dims: Vec<Dims> = self.outputs.iter().map(|o| o.dims).collect();
        // Output events (handled in s5f) occupy scalar ports after Output data.
        for _ in self.chart.output_events() {
            out_dims.push(Dims::SCALAR);
        }
        Ok(out_dims)
    }

    fn out_types(&self, inputs: &[DType]) -> Option<R<Vec<DType>>> {
        let mut out_types = Vec::with_capacity(self.outputs.len());
        for o in &self.outputs {
            let dt = match o.explicit_dtype {
                Some(dt) => dt,
                None if o.dtype == DType::Double => {
                    // Explicit default double unless Output explicitly asked to inherit.
                    let raw = self
                        .chart
                        .data_by_id(o.id)
                        .map_or("", |d| d.data_type.trim());
                    if raw.starts_with("Inherit") {
                        inputs.first().copied().unwrap_or(DType::Double)
                    } else {
                        DType::Double
                    }
                }
                None => o.dtype,
            };
            out_types.push(dt);
        }
        for _ in self.chart.output_events() {
            out_types.push(DType::Double);
        }
        Some(Ok(out_types))
    }

    fn n_cstates(&self) -> usize {
        self.continuous.len()
    }
    fn init(&mut self, xc: &mut [f64], _: &mut [f64]) {
        self.continuous.init(xc);
    }
    fn n_zc(&self) -> usize {
        self.continuous.n_zc()
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.continuous.locate = control.applies(self.chart.enable_zero_crossing);
    }
    fn time_hits(&self, after: f64) -> Option<f64> {
        if self.chart.chart_update == ChartUpdate::Continuous {
            self.runtime.next_time_hit(after)
        } else {
            None
        }
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        self.copy_inputs_to_engine(c)?;
        self.continuous.load(&mut self.engine, c.xc)?;
        self.continuous.crossings(&mut self.engine, z)
    }
    fn derivatives(&mut self, _: &mut Ctx, dx: &mut [f64]) -> R<()> {
        self.continuous.derivatives(&self.engine, dx)
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        self.continuous.reset(c.xc_reset());
        Ok(())
    }
    fn n_dstates(&self) -> usize {
        if self.chart.chart_update == ChartUpdate::Continuous {
            return 0;
        }
        // Stateful discrete/inherited charts declare one discrete state marker
        // so rate resolution never collapses an Inherited chart to Constant or
        // runs it during minor ODE steps, and t0 outputs initialize cleanly.
        usize::from(!self.runtime.is_empty())
    }

    fn set_resolved_sample_time(&mut self, own: SampleTime, _inputs: &[SampleTime]) {
        self.resolved_rate = own;
    }

    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.run_start = run.start;
        self.runtime.reset();
        for (_, _, previous) in &mut self.triggers {
            *previous = None;
        }
        for count in self.calls.iter_mut().flatten() {
            *count = 0;
        }
        self.last_step_t = None;
        self.held = self
            .outputs
            .iter()
            .map(|o| o.initial.data.clone())
            .collect();
        self.init_engine()
    }

    fn active_chart_states(&self) -> Option<&[ActiveState]> {
        Some(self.runtime.active_states())
    }

    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        if self.runtime.is_empty() {
            for (k, o) in self.outputs.iter().enumerate() {
                c.y(k).copy_from_slice(&o.initial.data);
            }
            return Ok(());
        }
        if self.chart.chart_update == ChartUpdate::Continuous {
            self.copy_inputs_to_engine(c)?;
            self.continuous.load(&mut self.engine, c.xc)?;
            if c.major && self.last_step_t != Some(c.t) {
                self.runtime
                    .step(&mut self.engine, StepContext::implicit(c.t))?;
                self.continuous.save(&self.engine)?;
                self.last_step_t = Some(c.t);
            }
            self.continuous
                .evaluate_mode(&self.runtime, &mut self.engine)?;
            self.read_outputs_from_engine()?;
        } else if c.major && self.last_step_t != Some(c.t) {
            let is_hit = self.is_sample_hit(c.t);
            let init_at_t0 = !self.runtime.is_initialized()
                && self.chart.execute_at_initialization
                && (c.t - self.run_start).abs() <= 1e-12 * self.run_start.abs().max(1.0);
            if is_hit || init_at_t0 {
                self.copy_inputs_to_engine(c)?;
                let ctx = StepContext::implicit(c.t);
                self.runtime.clear_outputs();
                if !self.triggers.is_empty() {
                    if init_at_t0 {
                        self.runtime.initialize(&mut self.engine, ctx)?;
                    }
                    if is_hit {
                        let values = c.u(self.inputs.len());
                        if values.len() != self.triggers.len() {
                            return Err("Chart event port width mismatch".into());
                        }
                        for ((name, trigger, previous), &value) in
                            self.triggers.iter_mut().zip(values)
                        {
                            let fire = if *trigger == EventTrigger::FunctionCall {
                                let changed = value > 0. && *previous != Some(value);
                                if changed {
                                    *previous = Some(value);
                                }
                                changed
                            } else {
                                previous.replace(value).is_some_and(|old| {
                                    let rising =
                                        (old < 0. && value >= 0.) || (old == 0. && value > 0.);
                                    let falling =
                                        (old > 0. && value <= 0.) || (old == 0. && value < 0.);
                                    match trigger {
                                        EventTrigger::Rising => rising,
                                        EventTrigger::Falling => falling,
                                        EventTrigger::Either => rising || falling,
                                        EventTrigger::FunctionCall => unreachable!(),
                                    }
                                })
                            };
                            if fire {
                                self.runtime.step(
                                    &mut self.engine,
                                    StepContext {
                                        active_event: Some(name),
                                        ..ctx
                                    },
                                )?;
                            }
                        }
                    }
                } else if init_at_t0 && !is_hit {
                    self.runtime.initialize(&mut self.engine, ctx)?;
                } else {
                    self.runtime.step(&mut self.engine, ctx)?;
                }
                for (call, &emitted) in self.calls.iter_mut().zip(self.runtime.output_events()) {
                    if let Some(count) = call
                        && emitted
                    {
                        *count = count.saturating_add(1);
                    }
                }
                self.read_outputs_from_engine()?;
                self.last_step_t = Some(c.t);
            }
        }
        for (port, &emitted) in self.runtime.output_events().iter().enumerate() {
            c.y(self.held.len() + port)[0] =
                self.calls[port].map_or(f64::from(emitted), |n| n as f64);
        }
        for (k, vals) in self.held.iter().enumerate() {
            c.y(k).copy_from_slice(vals);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocksim::stateflow::label::{parse_state_label, parse_transition_label};

    #[test]
    fn chart_engine_sets_gets_data_runs_actions_and_evaluates_guards() {
        let mut eng = ChartEngine::new();
        eng.set_scalar("x", 3.0).unwrap();
        eng.set_scalar("k", 4.0).unwrap();
        let st = parse_state_label("S\nen: y = x * k + 1;").unwrap();
        let en_stmts: Vec<Statement> = st.entry_stmts().cloned().collect();
        eng.run_action(&en_stmts).unwrap();
        assert_eq!(eng.get_scalar("y").unwrap(), 13.0);

        let tr = parse_transition_label("[y > 10 && x == 3]{y = y - 3;}/z = y * 2;").unwrap();
        assert!(eng.eval_guard(tr.condition.as_ref().unwrap()).unwrap());
        eng.run_action(&tr.condition_action).unwrap();
        assert_eq!(eng.get_scalar("y").unwrap(), 10.0);
        assert!(!eng.eval_guard(tr.condition.as_ref().unwrap()).unwrap());
        eng.run_action(&tr.transition_action).unwrap();
        assert_eq!(eng.get_scalar("z").unwrap(), 20.0);

        // NaN guard evaluates to false.
        eng.set_scalar("bad", f64::NAN).unwrap();
        let tr_nan = parse_transition_label("[bad]").unwrap();
        assert!(!eng.eval_guard(tr_nan.condition.as_ref().unwrap()).unwrap());
    }
}
