//! Diagram -> [`Compiled`]: evaluates the dialog parameters, builds the
//! runtime blocks, wires the ports, sorts the blocks by direct feedthrough,
//! finds the algebraic loops and their loop-breaking blocks, propagates
//! signal dimensions and sample times, and fixes the solver, the step size
//! and each block's sample hits. Errors of a block read
//! "Error in 'model/Block': ...".
use super::algloop::{Break, Constraint, Loop, MAX_VARIABLES};
use super::block::{R, SampleTime, SimBlock, ZcControl, whole_steps};
use super::blocks::{self, Eval, Params, ScopedEval};
use super::diagram::BlockRec;
use super::diagram::{Diagram, PortKind};
use super::registry::valid_model_name;
use super::signal::{DType, Dims, Quantize, Rounding};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

/// Upper bound on the major steps of one run.
pub const MAX_STEPS: u64 = 50_000_000;
/// Upper bound on the values of all signals and states of a model.
pub const MAX_SIGNAL_VALUES: usize = 1 << 24;
/// Steps of a run whose FixedStep is 'auto' and that has no discrete rate.
const AUTO_STEPS: f64 = 50.;

/// The major steps a block runs in. Step n is at StartTime + n * step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Every,
    /// The first step only.
    Once,
    Never,
    /// Steps n with n + `phase` a nonnegative multiple of `every`.
    Periodic {
        every: i64,
        phase: i64,
    },
}

impl Hit {
    pub fn at(self, n: u64) -> bool {
        match self {
            Hit::Every => true,
            Hit::Once => n == 0,
            Hit::Never => false,
            Hit::Periodic { every, phase } => {
                let k = n as i64 + phase;
                k >= 0 && k % every == 0
            }
        }
    }
}

/// One block of a compiled model.
pub struct Node {
    /// Full path, as errors name it.
    pub path: String,
    pub block: Box<dyn SimBlock>,
    /// (node, output) feeding each input; node == number of nodes is the
    /// ground (an unconnected input).
    pub inputs: Vec<(usize, usize)>,
    pub out_dims: Vec<Dims>,
    /// Data type of each output (stage 2 e2).
    pub out_types: Vec<DType>,
    /// Which outputs are complex (stage 2 q4).
    pub out_complex: Vec<bool>,
    /// How each output is brought into its type; empty while every output
    /// is double (nothing to do).
    pub quantize: Vec<Quantize>,
    /// The rule giving the output types (from 'OutDataTypeStr').
    pub type_rule: TypeRule,
    /// The block's 'Integer rounding mode' and 'Saturate on integer
    /// overflow' (MATLAB's round and saturate where it has none).
    pub int_rule: (Rounding, bool),
    /// The resolved sample time (never `Inherited`).
    pub rate: SampleTime,
    pub hit: Hit,
    /// The block's part of the continuous and of the discrete state vector.
    pub xc: Range<usize>,
    pub xd: Range<usize>,
    /// True for a root Outport (skipped on non-output major steps under
    /// OutputOption 'SpecifiedOutputTimes').
    pub is_outport: bool,
    /// True when a major step of this block (without continuous-state reset)
    /// cannot change any signal or derivative seen by subsequent minor steps.
    pub major_preserves_f: bool,
}

/// How the root Outports are saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveFormat {
    Array,
    Structure,
    StructureWithTime,
    Dataset,
}

/// The evaluated model configuration of one run.
#[derive(Clone, Debug, PartialEq)]
pub struct RunConfig {
    pub start: f64,
    pub stop: f64,
    /// The solver in use: "ode1".."ode5", "FixedStepDiscrete", one of the
    /// variable-step solvers of `engine::ode_api::SOLVERS` or
    /// "VariableStepDiscrete".
    pub solver: String,
    /// Order of the fixed-step method; 0 for the discrete and the
    /// variable-step solvers.
    pub order: u8,
    pub step: f64,
    /// Major steps after the first one.
    pub steps: u64,
    pub save_time: bool,
    pub time_name: String,
    pub save_output: bool,
    pub output_name: String,
    pub save_format: SaveFormat,
    pub return_workspace_outputs: bool,
    /// LoadInitialState 'on': the continuous states at the start (one value
    /// per state, in block order as xout lists them), replacing the blocks'
    /// own initial conditions.
    pub initial_state: Option<Vec<f64>>,
}

/// How a variable-step run produces its output time points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputOption {
    /// Natural solver steps refined by `Refine`.
    RefineOutputTimes,
    /// Natural solver steps plus `OutputTimes`.
    AdditionalOutputTimes,
    /// Output recorded only at `OutputTimes`.
    SpecifiedOutputTimes,
}

/// The settings of a variable-step run.
#[derive(Clone, Debug, PartialEq)]
pub struct VarStep {
    pub rtol: f64,
    /// One value, or one per continuous state (initial value when `auto_atol`
    /// is true).
    pub atol: Vec<f64>,
    /// True when AbsTol was 'auto' (scales with max|x| * RelTol during the run).
    pub auto_atol: bool,
    /// Upper bound on a step.
    pub max_step: f64,
    /// The first step size; None: the solver's estimate.
    pub initial_step: Option<f64>,
    /// Output points per step (1: the step ends only).
    pub refine: usize,
    pub output_option: OutputOption,
    /// Sorted unique finite output times within [StartTime, StopTime].
    pub output_times: Vec<f64>,
    pub zero_cross: ZcControl,
}

/// Warning id for an unconnected block input port (public Simulink doc).
pub const WARN_UNCONNECTED_INPUT: &str = "Simulink:Engine:InputNotConnected";
/// Warning id for a detected algebraic loop (public Simulink docs do not
/// publish a warning id for algebraic loops, so MatRust uses its own namespace).
pub const WARN_ALGEBRAIC_LOOP: &str = "MatRust:blocksim:AlgebraicLoop";

pub struct Compiled {
    pub name: String,
    /// In diagram order.
    pub nodes: Vec<Node>,
    /// Execution order: every block after the blocks its outputs depend on,
    /// the outputs of the loop-breaking blocks aside.
    pub order: Vec<usize>,
    /// The algebraic loops; the blocks of each are consecutive in `order`.
    pub loops: Vec<Loop>,
    pub n_xc: usize,
    pub n_xd: usize,
    pub config: RunConfig,
    /// Set for a variable-step solver.
    pub var: Option<VarStep>,
    /// After a variable-step run: accepted steps, failed attempts and
    /// derivative evaluations over all its intervals.
    pub stats: [usize; 3],
    pub warnings: Vec<String>,
    /// Warning identifier paired 1:1 with `warnings`.
    pub warning_ids: Vec<&'static str>,
    /// Original diagram block handles parallel to [`Self::nodes`] (`NaN` or `0.0`
    /// for synthetic blocks introduced during flattening).
    pub node_handles: Vec<f64>,
    /// The diagram that ran when [`flatten`] changed it (subsystems
    /// expanded); node indices refer to its blocks.
    pub flat: Option<Diagram>,
}

fn in_block(path: &str, e: String) -> String {
    if e.starts_with("Error in '") {
        e
    } else {
        format!("Error in '{path}': {e}")
    }
}

/// The model configuration with the overrides of this run applied.
fn settings(d: &Diagram, overrides: &[(String, String)]) -> R<BTreeMap<String, String>> {
    let mut config = d.config.clone();
    for (name, value) in overrides {
        let key = d.config_key(name).ok_or_else(|| {
            format!(
                "block diagram '{}' does not have a parameter named '{name}'.",
                d.name
            )
        })?;
        config.insert(key.to_string(), value.clone());
    }
    Ok(config)
}

struct Settings<'a> {
    model: &'a str,
    config: BTreeMap<String, String>,
}

impl Settings<'_> {
    fn text(&self, name: &str) -> &str {
        self.config.get(name).map_or("", |v| v.trim())
    }
    fn invalid(&self, name: &str, why: &str) -> String {
        format!(
            "Invalid setting '{}' for parameter '{name}' of model '{}': {why}",
            self.text(name),
            self.model
        )
    }
    fn flag(&self, name: &str) -> R<bool> {
        let t = self.text(name);
        if t.eq_ignore_ascii_case("on") {
            Ok(true)
        } else if t.eq_ignore_ascii_case("off") {
            Ok(false)
        } else {
            Err(self.invalid(name, "use 'on' or 'off'."))
        }
    }
    fn scalar(&self, name: &str, eval: &mut Eval) -> R<f64> {
        let m = eval(self.text(name)).map_err(|e| self.invalid(name, &e))?;
        match m.data() {
            [x] if x.is_finite() => Ok(*x),
            _ => Err(self.invalid(name, "the value must be a finite real scalar.")),
        }
    }
    /// StopTime: a finite real scalar or +inf (run until stopped).
    fn stop_time(&self, eval: &mut Eval) -> R<f64> {
        let m = eval(self.text("StopTime")).map_err(|e| self.invalid("StopTime", &e))?;
        match m.data() {
            [x] if x.is_finite() || *x == f64::INFINITY => Ok(*x),
            _ => Err(self.invalid("StopTime", "the value must be a finite real scalar or inf.")),
        }
    }
    fn variable(&self, name: &str) -> R<String> {
        let t = self.text(name);
        if valid_model_name(t) {
            Ok(t.to_string())
        } else {
            Err(self.invalid(name, "use a valid variable name."))
        }
    }
}

/// The InitialState values with LoadInitialState 'on': `n_xc` finite values.
fn initial_state(s: &Settings, eval: &mut Eval, n_xc: usize) -> R<Option<Vec<f64>>> {
    if !s.flag("LoadInitialState")? {
        return Ok(None);
    }
    let m = eval(s.text("InitialState")).map_err(|e| s.invalid("InitialState", &e))?;
    let x0 = m.data().to_vec();
    if x0.len() != n_xc || x0.iter().any(|v| !v.is_finite()) {
        return Err(s.invalid(
            "InitialState",
            &format!("the initial state must be {n_xc} finite values, one per continuous state."),
        ));
    }
    Ok(Some(x0))
}

/// Virtual-block flattening, the first step of [`compile`]: the diagram whose
/// blocks all run. Virtual blocks (a virtual Subsystem and its Inport /
/// Outport, Goto / From, Bus Creator ...) only route signals, so the
/// subsystem pieces expand them here into their contents and rewire the
/// lines before the execution order is sorted. A diagram without
/// subsystems comes back as it is; masked subsystems evaluate their mask
/// workspace with `eval` (see [`blocks::p1::flatten`]). Goto / From are
/// rewired after that, on the one-level diagram (stage 2 r2); a model
/// without them is returned as it is.
pub fn flatten<'d>(d: &'d Diagram, eval: &mut Eval) -> R<Cow<'d, Diagram>> {
    Ok(flatten_marked(d, eval)?.0)
}

/// [`flatten`], and whether subsystems were expanded (the block list
/// changed; Goto / From rewiring only moves lines).
fn flatten_marked<'d>(d: &'d Diagram, eval: &mut Eval) -> R<(Cow<'d, Diagram>, bool)> {
    let (flat, changed, _) = flatten_iterators(d, eval)?;
    Ok((flat, changed))
}

/// [`flatten_marked`], and the contents of the iterator subsystems that
/// [`blocks::p2::prepare`] cut out first (stage 2 p2).
#[allow(clippy::type_complexity)]
fn flatten_iterators<'d>(
    d: &'d Diagram,
    eval: &mut Eval,
) -> R<(Cow<'d, Diagram>, bool, Vec<blocks::p2::Inner>)> {
    flatten_iterators_scoped(d, &mut |_scope, text| eval(text))
}

#[allow(clippy::type_complexity)]
fn flatten_iterators_scoped<'d>(
    d: &'d Diagram,
    eval: &mut ScopedEval,
) -> R<(Cow<'d, Diagram>, bool, Vec<blocks::p2::Inner>)> {
    // stage 4 s4h: resolve compile-time variants before iterator prep,
    // subsystem flattening, Goto/From resolution, and block compilation.
    let variants = blocks::s4_variant::resolve_variants_scoped(d, eval)?;
    let (prepared, inners) = {
        let mut root_eval = |text: &str| eval("", text);
        match variants {
            Cow::Borrowed(d) => blocks::p2::prepare(d, &mut root_eval)?,
            Cow::Owned(o) => {
                let (p, inners) = blocks::p2::prepare(&o, &mut root_eval)?;
                (Cow::Owned(p.into_owned()), inners)
            }
        }
    };
    let expanded = match prepared {
        Cow::Borrowed(d) => blocks::p1::flatten_scoped(d, eval)?,
        Cow::Owned(o) => Cow::Owned(blocks::p1::flatten_scoped(&o, eval)?.into_owned()),
    };
    let changed = matches!(expanded, Cow::Owned(_));
    let tagged = match blocks::r2::resolve_tags(&expanded)? {
        Some(rewired) => Cow::Owned(rewired),
        None => expanded,
    };
    // stage 2 b1: Bus Selectors are wired to the elements they select (the
    // block list stays as it is).
    Ok(match blocks::b1::resolve_buses(&tagged)? {
        Some(rewired) => (Cow::Owned(rewired), changed, inners),
        None => (tagged, changed, inners),
    })
}

/// Solvers named in the configuration reference that do not run yet.
const LATER_SOLVERS: [&str; 5] = ["oden", "daessc", "ode8", "ode14x", "ode1be"];

/// (solver name, order) for the Solver setting and the number of continuous
/// states; order 0 with a variable-step name is a variable-step run.
///
/// Solver 'auto' follows SolverType: 'Variable-step' (the default) picks
/// ode45 for a model with continuous states and VariableStepDiscrete
/// otherwise; 'Fixed-step' picks ode4 or FixedStepDiscrete. A model whose
/// FixedStep is set (not 'auto') asks for a fixed step, so 'auto' then picks
/// the fixed-step solvers whatever SolverType says.
fn solver(s: &Settings, continuous_states: usize) -> R<(String, u8)> {
    let name = s.text("Solver").to_ascii_lowercase();
    let fixed_auto = if continuous_states > 0 {
        ("ode4".to_string(), 4)
    } else {
        ("FixedStepDiscrete".to_string(), 0)
    };
    let variable_auto = if continuous_states > 0 {
        ("ode45".to_string(), 0)
    } else {
        ("VariableStepDiscrete".to_string(), 0)
    };
    let fixed_type = match s.text("SolverType").to_ascii_lowercase().as_str() {
        "variable-step" | "" => false,
        "fixed-step" => true,
        _ => return Err(s.invalid("SolverType", "use 'Variable-step' or 'Fixed-step'.")),
    };
    let discrete_with_states = |solver: &str| {
        format!(
            "The model '{}' has continuous states, which the solver '{solver}' cannot integrate; set Solver to 'auto', to 'ode45' (or another variable-step solver) or to 'ode1' ... 'ode5'.",
            s.model
        )
    };
    match name.as_str() {
        "auto" if fixed_type || !s.text("FixedStep").eq_ignore_ascii_case("auto") => Ok(fixed_auto),
        "auto" | "variablestepauto" => Ok(variable_auto),
        "fixedstepauto" => Ok(fixed_auto),
        "ode1" | "ode2" | "ode3" | "ode4" | "ode5" => Ok((name.clone(), name.as_bytes()[3] - b'0')),
        "fixedstepdiscrete" if continuous_states > 0 => Err(discrete_with_states("FixedStepDiscrete")),
        "fixedstepdiscrete" => Ok(("FixedStepDiscrete".to_string(), 0)),
        "variablestepdiscrete" if continuous_states > 0 => {
            Err(discrete_with_states("VariableStepDiscrete"))
        }
        "variablestepdiscrete" => Ok(("VariableStepDiscrete".to_string(), 0)),
        n if crate::engine::ode_api::SOLVERS.contains(&n) => Ok((n.to_string(), 0)),
        n if LATER_SOLVERS.contains(&n) => Err(s.invalid(
            "Solver",
            "this solver is not supported yet; use 'auto', 'ode45', 'ode23', 'ode113', 'ode15s', 'ode23s', 'ode23t', 'ode23tb', 'ode1' ... 'ode5' or a discrete solver.",
        )),
        _ => Err(s.invalid(
            "Solver",
            "use 'auto', 'ode45', 'ode23', 'ode113', 'ode15s', 'ode23s', 'ode23t', 'ode23tb', 'ode1' ... 'ode5', 'FixedStepDiscrete' or 'VariableStepDiscrete'.",
        )),
    }
}

/// True for the solvers of a variable-step run.
fn is_variable(solver: &str) -> bool {
    solver == "VariableStepDiscrete" || crate::engine::ode_api::SOLVERS.contains(&solver)
}

/// The variable-step settings: RelTol, AbsTol, MaxStep, MinStep,
/// InitialStep, Refine, OutputOption, OutputTimes and ZeroCrossControl.
fn var_step(s: &Settings, eval: &mut Eval, start: f64, stop: f64, n_xc: usize) -> R<VarStep> {
    let span = stop - start;
    let auto = |name: &str| s.text(name).eq_ignore_ascii_case("auto");
    let positive = |name: &str, eval: &mut Eval| -> R<f64> {
        let x = s.scalar(name, eval)?;
        if x > 0. {
            Ok(x)
        } else {
            Err(s.invalid(name, "the value must be positive."))
        }
    };
    let rtol = positive("RelTol", eval)?;
    // AbsTol 'auto': per the public Simulink solver doc, initial value is
    // RelTol * 1e-3 when RelTol <= 1e-3 (else 1e-6), and scales dynamically
    // to max(init, max|x| * RelTol) during the run.
    let auto_atol = auto("AbsTol");
    let atol = if auto_atol {
        vec![rtol.min(1e-3) * 1e-3]
    } else {
        let m = eval(s.text("AbsTol")).map_err(|e| s.invalid("AbsTol", &e))?;
        let v = m.data().to_vec();
        if v.is_empty() || v.iter().any(|x| !(x.is_finite() && *x > 0.)) {
            return Err(s.invalid("AbsTol", "the values must be positive and finite."));
        }
        if v.len() != 1 && v.len() != n_xc {
            return Err(s.invalid(
                "AbsTol",
                &format!("use a scalar or one value per continuous state ({n_xc})."),
            ));
        }
        v
    };
    // MaxStep 'auto': (StopTime - StartTime) / 50 (floored at 16*eps*|t| up
    // to the span so short nonzero-start runs never step below 1 ulp), or 0.2
    // for a run of zero length or one without a stop time (inf).
    let max_step = if auto("MaxStep") {
        if span > 0. && span.is_finite() {
            let scale = start.abs().max(stop.abs());
            (span / AUTO_STEPS)
                .max(16. * f64::EPSILON * scale)
                .min(span)
        } else {
            0.2
        }
    } else {
        positive("MaxStep", eval)?
    };
    if !auto("MinStep") {
        return Err(s.invalid(
            "MinStep",
            "only 'auto' is supported yet (the solver's own minimum step).",
        ));
    }
    let initial_step = if auto("InitialStep") {
        None
    } else {
        Some(positive("InitialStep", eval)?)
    };
    let refine = s.scalar("Refine", eval)?;
    if !(refine >= 1. && refine.fract() == 0. && refine <= 1e6) {
        return Err(s.invalid(
            "Refine",
            "the value must be a whole number from 1 to 1000000.",
        ));
    }
    let output_option = match s.text("OutputOption").to_ascii_lowercase().as_str() {
        "refineoutputtimes" | "" => OutputOption::RefineOutputTimes,
        "additionaloutputtimes" => OutputOption::AdditionalOutputTimes,
        "specifiedoutputtimes" => OutputOption::SpecifiedOutputTimes,
        _ => {
            return Err(s.invalid(
                "OutputOption",
                "use 'RefineOutputTimes', 'AdditionalOutputTimes' or 'SpecifiedOutputTimes'.",
            ));
        }
    };
    let output_times = if output_option == OutputOption::RefineOutputTimes {
        Vec::new()
    } else {
        let text = s.text("OutputTimes");
        let mut times = if text.is_empty() || text == "[]" {
            Vec::new()
        } else {
            let m = eval(text).map_err(|e| s.invalid("OutputTimes", &e))?;
            let v = m.data().to_vec();
            if v.iter().any(|t| !t.is_finite()) {
                return Err(s.invalid("OutputTimes", "the values must be finite real numbers."));
            }
            v
        };
        times.retain(|&t| t >= start && t <= stop);
        times.sort_by(f64::total_cmp);
        times.dedup();
        times
    };
    let zero_cross = match s.text("ZeroCrossControl").to_ascii_lowercase().as_str() {
        "uselocalsettings" => ZcControl::Local,
        "enableall" => ZcControl::All,
        "disableall" => ZcControl::Off,
        _ => {
            return Err(s.invalid(
                "ZeroCrossControl",
                "use 'UseLocalSettings', 'EnableAll' or 'DisableAll'.",
            ));
        }
    };
    Ok(VarStep {
        rtol,
        atol,
        auto_atol,
        max_step,
        initial_step,
        refine: refine as usize,
        output_option,
        output_times,
        zero_cross,
    })
}

/// Greatest common divisor of positive reals that are whole multiples of a
/// common step (to rounding), snapped so the first one is a whole multiple.
fn common_step(values: &[f64]) -> f64 {
    let mut g = 0.;
    for &v in values {
        let (mut a, mut b) = (v.max(g), v.min(g));
        while b > 1e-9 * a {
            (a, b) = (b, a % b);
            // A remainder a rounding error short of the divisor is zero.
            if (a - b).abs() <= 1e-9 * a {
                b = 0.;
            }
        }
        g = a;
    }
    match values.first() {
        Some(first) if g > 0. => first / (first / g).round().max(1.),
        _ => g,
    }
}

/// The direct-feedthrough graph: block b needs the blocks `needs[b]` in the
/// same step, and the blocks `feeds[b]` need b.
#[derive(Clone)]
struct Graph {
    needs: Vec<Vec<usize>>,
    feeds: Vec<Vec<usize>>,
    /// Stage 2 q3: the ready block with the lowest key runs first: (block
    /// Priority, unset after every set one; diagram index).
    key: Vec<(i64, usize)>,
    /// Stage 2 q3: the first block of the outermost atomic subsystem
    /// (TreatAsAtomicUnit 'on') around each block, or the block itself.
    unit: Vec<usize>,
    /// The key of the unit whose first block is b (its subsystem's Priority).
    unit_key: Vec<(i64, usize)>,
}

impl Graph {
    /// An input of an Algebraic Constraint block counts as needed: the loop
    /// solver reads it once the blocks behind it ran. An edge that starts at
    /// a state-only output (an Integrator state port) is no dependency:
    /// those outputs are written before any block runs.
    fn new(nodes: &[Node], feedthrough: &[Vec<bool>], constraints: &[Option<Constraint>]) -> Self {
        let n = nodes.len();
        let from_state = |src: usize, port: usize| {
            let ports = nodes[src].block.ports();
            port >= ports.outputs - ports.state_outputs
        };
        let mut g = Graph {
            needs: vec![Vec::new(); n],
            feeds: vec![Vec::new(); n],
            key: (0..n).map(|b| (i64::MAX, b)).collect(),
            unit: (0..n).collect(),
            unit_key: (0..n).map(|b| (i64::MAX, b)).collect(),
        };
        for (b, node) in nodes.iter().enumerate() {
            for (k, &(src, port)) in node.inputs.iter().enumerate() {
                let needed = feedthrough[b][k] || constraints[b].is_some();
                if src < n && needed && !from_state(src, port) {
                    g.needs[b].push(src);
                    g.feeds[src].push(b);
                }
            }
        }
        g
    }

    /// The strongly connected components among the blocks `roots` with
    /// `on` set, each in ascending order (Tarjan, "Depth-first search and
    /// linear graph algorithms", SIAM J. Comput. 1 (1972); iterative).
    fn components(&self, roots: &[usize], on: &[bool]) -> Vec<Vec<usize>> {
        const UNSEEN: usize = usize::MAX;
        let n = self.feeds.len();
        let mut index = vec![UNSEEN; n];
        let mut low = vec![0usize; n];
        let mut stacked = vec![false; n];
        let (mut stack, mut found, mut next) = (Vec::new(), Vec::new(), 0usize);
        // (block, how many of the blocks it feeds are done).
        let mut walk: Vec<(usize, usize)> = Vec::new();
        for &root in roots {
            if !on[root] || index[root] != UNSEEN {
                continue;
            }
            walk.push((root, 0));
            while let Some(&(v, done)) = walk.last() {
                if done == 0 {
                    (index[v], low[v]) = (next, next);
                    next += 1;
                    stack.push(v);
                    stacked[v] = true;
                }
                if let Some(&w) = self.feeds[v].get(done) {
                    if let Some(top) = walk.last_mut() {
                        top.1 += 1;
                    }
                    if !on[w] {
                        continue;
                    }
                    if index[w] == UNSEEN {
                        walk.push((w, 0));
                    } else if stacked[w] {
                        low[v] = low[v].min(index[w]);
                    }
                    continue;
                }
                walk.pop();
                if let Some(&(parent, _)) = walk.last() {
                    low[parent] = low[parent].min(low[v]);
                }
                if low[v] == index[v] {
                    let mut component = Vec::new();
                    while let Some(w) = stack.pop() {
                        stacked[w] = false;
                        component.push(w);
                        if w == v {
                            break;
                        }
                    }
                    component.sort_unstable();
                    found.push(component);
                }
            }
        }
        found
    }

    /// True when the blocks of `component` form a loop: more than one block,
    /// or one that feeds itself.
    fn cyclic(&self, component: &[usize]) -> bool {
        component.len() > 1 || component.iter().any(|b| self.feeds[*b].contains(b))
    }

    /// The blocks with `on` set, all of them listed in `blocks`, each after
    /// the ones among them it needs, the lowest ready one first: by Priority,
    /// then diagram order where the wiring allows. The blocks of an atomic
    /// unit run together, sorted among themselves, once every block outside
    /// it that they need ran (stage 2 q3). Blocks on a loop are left out.
    fn sorted(&self, blocks: &[usize], on: &[bool]) -> Vec<usize> {
        use std::cmp::Reverse;
        let n = self.needs.len();
        let unit = |b: usize| self.unit[b];
        let mut waiting = vec![0usize; n];
        let mut members: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut items = Vec::new();
        for &b in blocks.iter().filter(|b| on[**b]) {
            let u = unit(b);
            if members[u].is_empty() {
                items.push(u);
            }
            members[u].push(b);
            waiting[u] += self.needs[b]
                .iter()
                .filter(|src| on[**src] && unit(**src) != u)
                .count();
        }
        let item_key = |u: usize| {
            if members[u].len() > 1 || self.unit_key[u].0 != i64::MAX {
                self.unit_key[u]
            } else {
                self.key[u]
            }
        };
        let mut ready: std::collections::BinaryHeap<Reverse<((i64, usize), usize)>> = items
            .iter()
            .filter(|u| waiting[**u] == 0)
            .map(|u| Reverse((item_key(*u), *u)))
            .collect();
        let mut order = Vec::with_capacity(blocks.len());
        let mut inner_wait = vec![0usize; n];
        while let Some(Reverse((_, u))) = ready.pop() {
            // The unit's blocks among themselves (one block: just it).
            let list = &members[u];
            for &b in list {
                inner_wait[b] = self.needs[b]
                    .iter()
                    .filter(|src| on[**src] && unit(**src) == u)
                    .count();
            }
            let mut inner: std::collections::BinaryHeap<Reverse<((i64, usize), usize)>> = list
                .iter()
                .filter(|b| inner_wait[**b] == 0)
                .map(|b| Reverse((self.key[*b], *b)))
                .collect();
            while let Some(Reverse((_, b))) = inner.pop() {
                order.push(b);
                for &r in &self.feeds[b] {
                    if !on[r] {
                        continue;
                    }
                    if unit(r) == u {
                        inner_wait[r] -= 1;
                        if inner_wait[r] == 0 {
                            inner.push(Reverse((self.key[r], r)));
                        }
                    } else {
                        let v = unit(r);
                        waiting[v] -= 1;
                        if waiting[v] == 0 {
                            ready.push(Reverse((item_key(v), v)));
                        }
                    }
                }
            }
        }
        order
    }

    /// A walk round a loop inside `component` (a cyclic one), in signal
    /// direction, starting at its first block in diagram order.
    fn cycle(&self, component: &[usize]) -> Vec<usize> {
        let inside = |b: usize| component.binary_search(&b).is_ok();
        let mut at = component[0];
        let mut seen = std::collections::BTreeMap::new();
        let mut walk = Vec::new();
        // Every block of the component needs another one of it: walk back
        // until a block repeats; the walk from there is a loop.
        while !seen.contains_key(&at) {
            seen.insert(at, walk.len());
            walk.push(at);
            at = self.needs[at]
                .iter()
                .copied()
                .find(|src| inside(*src))
                .unwrap_or(at);
        }
        let mut cycle = walk.split_off(seen[&at]);
        cycle.reverse();
        let first = (0..cycle.len()).min_by_key(|i| cycle[*i]).unwrap_or(0);
        cycle.rotate_left(first);
        cycle
    }
}

/// Components up to this size are searched for one block that breaks every
/// loop in them (a search quadratic in the size).
const SINGLE_BREAK_SEARCH: usize = 256;

/// The loop-breaking blocks of the cyclic component `members`: `forced`
/// (its Algebraic Constraint blocks), then, while loops remain, per
/// remaining cyclic component one block: the narrowest one (by `width`, the
/// number of values of its outputs; then the first in diagram order) that
/// alone breaks every loop of the component, or else the block on the most
/// paths (needed-by count times needs count). A small set, not always the
/// smallest (that is NP-hard: Karp 1972, feedback vertex set).
fn loop_breakers(
    g: &Graph,
    members: &[usize],
    forced: &[usize],
    width: &dyn Fn(usize) -> usize,
) -> Vec<usize> {
    let mut on = vec![false; g.needs.len()];
    for &b in members {
        on[b] = true;
    }
    let mut breakers = forced.to_vec();
    for &b in forced {
        on[b] = false;
    }
    loop {
        let cyclic: Vec<Vec<usize>> = g
            .components(members, &on)
            .into_iter()
            .filter(|c| g.cyclic(c))
            .collect();
        if cyclic.is_empty() {
            break;
        }
        for component in cyclic {
            let mut inside = vec![false; on.len()];
            for &b in &component {
                inside[b] = true;
            }
            let mut candidates = component.clone();
            candidates.sort_by_key(|b| (width(*b), *b));
            let mut alone = None;
            if component.len() <= SINGLE_BREAK_SEARCH {
                for &v in &candidates {
                    inside[v] = false;
                    let open = g.sorted(&component, &inside).len() == component.len() - 1;
                    inside[v] = true;
                    if open {
                        alone = Some(v);
                        break;
                    }
                }
            }
            let pick = alone.or_else(|| {
                let count = |list: &[usize]| list.iter().filter(|b| inside[**b]).count();
                candidates.iter().copied().max_by_key(|b| {
                    (
                        count(&g.needs[*b]) * count(&g.feeds[*b]),
                        std::cmp::Reverse((width(*b), *b)),
                    )
                })
            });
            if let Some(v) = pick {
                on[v] = false;
                breakers.push(v);
            }
        }
    }
    breakers.sort_unstable();
    breakers
}

/// The execution order and the algebraic loops of a model.
struct Sorted {
    order: Vec<usize>,
    loops: Vec<Loop>,
    /// A walk round the first loop, for the error that names it.
    cycle: Vec<usize>,
}

/// Execution order by direct feedthrough. A strongly connected component of
/// the feedthrough graph that holds a loop is an algebraic loop: it takes
/// one place in the order (its blocks consecutive: the ones between the
/// loop-breaking blocks sorted among themselves, then the loop-breaking
/// ones). `width` is the number of values of a block's outputs.
fn sort(g: &Graph, constraints: &[Option<Constraint>], width: &dyn Fn(usize) -> usize) -> Sorted {
    let n = g.needs.len();
    if (0..n).any(|b| g.unit[b] != b) {
        // Stage 2 q3: an atomic unit on an algebraic loop, or one that
        // closes a loop only when drawn together, is sorted like a virtual
        // subsystem (block by block).
        let all: Vec<usize> = (0..n).collect();
        let on = vec![true; n];
        let mut size = vec![0usize; n];
        for &u in &g.unit {
            size[u] += 1;
        }
        // Step-end review R22: only the units on a loop are taken apart;
        // the others still run as one unit each.
        let mut looped = vec![false; n];
        for c in g.components(&all, &on).into_iter().filter(|c| g.cyclic(c)) {
            for &b in &c {
                if size[g.unit[b]] > 1 {
                    looped[g.unit[b]] = true;
                }
            }
        }
        let mut flat = g.clone();
        for b in 0..n {
            if looped[g.unit[b]] {
                flat.unit[b] = b;
            }
        }
        let s = sort_blocks(&flat, constraints, width);
        if s.order.len() == n {
            return s;
        }
        flat.unit = (0..n).collect();
        return sort_blocks(&flat, constraints, width);
    }
    sort_blocks(g, constraints, width)
}

fn sort_blocks(
    g: &Graph,
    constraints: &[Option<Constraint>],
    width: &dyn Fn(usize) -> usize,
) -> Sorted {
    let n = g.needs.len();
    let all: Vec<usize> = (0..n).collect();
    let mut on = vec![true; n];
    let cyclic: Vec<Vec<usize>> = g
        .components(&all, &on)
        .into_iter()
        .filter(|c| g.cyclic(c))
        .collect();
    if cyclic.is_empty() {
        return Sorted {
            order: g.sorted(&all, &on),
            loops: Vec::new(),
            cycle: Vec::new(),
        };
    }
    // Each loop takes the place of its first block; the order of the rest
    // follows from the graph with the loop drawn together into that block.
    let mut cyclic = cyclic;
    cyclic.sort();
    let mut place: Vec<usize> = all.clone();
    for component in &cyclic {
        for &b in component {
            place[b] = component[0];
        }
    }
    let mut merged = Graph {
        needs: vec![Vec::new(); n],
        feeds: vec![Vec::new(); n],
        key: g.key.clone(),
        unit: g.unit.clone(),
        unit_key: g.unit_key.clone(),
    };
    for b in 0..n {
        for &src in &g.needs[b] {
            if place[src] != place[b] {
                merged.needs[place[b]].push(place[src]);
                merged.feeds[place[src]].push(place[b]);
            }
        }
    }
    for component in &cyclic {
        for &b in &component[1..] {
            on[b] = false;
        }
    }
    let places: Vec<usize> = all.iter().copied().filter(|b| on[*b]).collect();
    let outer = merged.sorted(&places, &on);
    let mut loops = Vec::with_capacity(cyclic.len());
    let mut loop_at = vec![usize::MAX; n];
    for component in &cyclic {
        let forced: Vec<usize> = component
            .iter()
            .copied()
            .filter(|b| constraints[*b].is_some())
            .collect();
        let breakers = loop_breakers(g, component, &forced, width);
        let mut inside = vec![false; n];
        for &b in component {
            inside[b] = true;
        }
        for &b in &breakers {
            inside[b] = false;
        }
        loop_at[component[0]] = loops.len();
        loops.push(Loop {
            inner: g.sorted(component, &inside),
            breaks: breakers
                .iter()
                .map(|b| Break {
                    block: *b,
                    constraint: constraints[*b],
                })
                .collect(),
        });
    }
    let mut order = Vec::with_capacity(n);
    for b in outer {
        match loops.get(loop_at[b]) {
            Some(l) => {
                order.extend_from_slice(&l.inner);
                order.extend(l.breaks.iter().map(|b| b.block));
            }
            None => order.push(b),
        }
    }
    Sorted {
        order,
        loops,
        cycle: g.cycle(&cyclic[0]),
    }
}

/// Stage 2 q3: the block Priority ('' = none; an integer, lower runs first).
fn priority(rec: &BlockRec, path: &str) -> R<Option<i64>> {
    let Some((_, v)) = rec.attrs.iter().find(|(k, _)| k == "Priority") else {
        return Ok(None);
    };
    let v = v.trim();
    if v.is_empty() {
        return Ok(None);
    }
    match v.parse::<f64>() {
        Ok(x) if x.is_finite() && x.fract() == 0.0 && x.abs() < 1e15 => Ok(Some(x as i64)),
        _ => Err(in_block(
            path,
            format!("Priority must be an integer, not '{v}'"),
        )),
    }
}

/// Stage 2 q3: the sort keys of `g` (block Priority) and its atomic units:
/// the blocks of the outermost subsystem with TreatAsAtomicUnit 'on' (in
/// `orig`, the diagram before flattening) run as one unit, at the place of
/// the subsystem (its own Priority) in the parent's order.
fn order_keys(orig: &Diagram, flat: &Diagram, g: &mut Graph) -> R<()> {
    let n = g.needs.len().min(flat.blocks.len());
    for b in 0..n {
        if let Some(p) = priority(&flat.blocks[b], &flat.block_path(b))? {
            g.key[b] = (p, b);
        }
    }
    if !flat.blocks.iter().any(|b| !b.parent.is_empty()) {
        return Ok(());
    }
    // scope -> (atomic, parent scope, Priority) of the subsystem it is in.
    let mut scopes: HashMap<String, (bool, String, Option<i64>)> = HashMap::new();
    for (i, rec) in orig.blocks.iter().enumerate() {
        if blocks::p1::is_subsystem(rec) {
            let atomic = rec
                .param("TreatAsAtomicUnit")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("on"));
            let p = priority(rec, &orig.block_path(i))?;
            scopes.insert(orig.inner_path(i), (atomic, rec.parent.clone(), p));
        }
    }
    let mut rep: HashMap<String, usize> = HashMap::new();
    for b in 0..n {
        let mut scope = flat.blocks[b].parent.as_str();
        let mut outer = None;
        let mut depth = 0;
        while let Some((atomic, parent, p)) = scopes.get(scope) {
            if *atomic {
                outer = Some((scope, *p));
            }
            scope = parent.as_str();
            depth += 1;
            if scope.is_empty() || depth > MAX_DEPTH {
                break;
            }
        }
        if let Some((scope, p)) = outer {
            let u = *rep.entry(scope.to_string()).or_insert(b);
            g.unit[b] = u;
            if u == b {
                g.unit_key[b] = (p.unwrap_or(i64::MAX), b);
            }
        }
    }
    Ok(())
}

/// Nesting bound for the atomic-unit walk (a diagram has fewer levels).
const MAX_DEPTH: usize = 10_000;

/// What the model does about its algebraic loops (AlgebraicLoopMsg).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoopMsg {
    None,
    Warning,
    Error,
}

/// "'m/A', 'm/B' and 'm/C'".
fn name_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The blocks of a loop, quoted, in diagram order.
pub fn loop_names(nodes: &[Node], l: &Loop) -> String {
    let names: Vec<String> = l
        .blocks()
        .iter()
        .map(|b| format!("'{}'", nodes[*b].path))
        .collect();
    name_list(&names)
}

/// The warning that names the algebraic loops of a model, in lines that fit
/// into the Command Window.
fn loops_warning(model: &str, nodes: &[Node], loops: &[Loop]) -> String {
    let mut text = format!(
        "Block diagram '{model}' contains {} algebraic loop(s).",
        loops.len()
    );
    for l in loops {
        let names: Vec<String> = l
            .blocks()
            .iter()
            .map(|b| {
                let variable = if l.breaks_at(*b) {
                    " (algebraic variable)"
                } else {
                    ""
                };
                format!("'{}'{variable}", nodes[*b].path)
            })
            .collect();
        text.push_str(&format!(
            "\nFound algebraic loop containing: {}.",
            name_list(&names)
        ));
    }
    text.push_str(
        "\nIn such a loop the blocks need each other's outputs in the same step.\n\
         To open it, put a block with a state or a delay into the loop,\n\
         for example a Transfer Fcn, a Unit Delay or a Memory block.\n\
         As it is, the loop is solved by Newton's method in every step;\n\
         if that is intended, set the model parameter AlgebraicLoopMsg to 'none'.",
    );
    text
}

/// The sample time an inherited block takes from the blocks driving it.
fn inherit(inputs: &[SampleTime], n_inputs: usize, must_run: bool) -> SampleTime {
    let rates: Vec<SampleTime> = inputs
        .iter()
        .copied()
        .filter(|r| *r != SampleTime::Constant)
        .collect();
    if rates.is_empty() {
        // A source runs at the base rate; so does a block that logs or has
        // states even when everything driving it is constant.
        return if n_inputs == 0 || must_run {
            SampleTime::Continuous
        } else {
            SampleTime::Constant
        };
    }
    if rates.contains(&SampleTime::Continuous) {
        return SampleTime::Continuous;
    }
    let mut fastest: Option<(f64, f64)> = None;
    for r in &rates {
        match r {
            SampleTime::Discrete { period, offset } => {
                if fastest.is_none_or(|(p, _)| *period < p) {
                    fastest = Some((*period, *offset));
                }
            }
            _ => return SampleTime::FixedInMinorStep,
        }
    }
    let Some((period, offset)) = fastest else {
        return SampleTime::FixedInMinorStep;
    };
    // The fastest rate serves when every other hit falls on one of its hits.
    let fits = rates.iter().all(|r| match r {
        SampleTime::Discrete {
            period: p,
            offset: o,
        } => whole_steps(*p, period).is_some() && whole_steps(o - offset, period).is_some(),
        _ => false,
    });
    if fits {
        SampleTime::Discrete { period, offset }
    } else {
        SampleTime::FixedInMinorStep
    }
}

/// Resolves every `Inherited` sample time, in execution order; a loop of
/// inherited blocks takes what its resolved inputs give, or the base rate.
fn resolve_rates(nodes: &mut [Node], order: &[usize]) {
    let n = nodes.len();
    let mut rate: Vec<Option<SampleTime>> = nodes
        .iter()
        .map(|node| (node.rate != SampleTime::Inherited).then_some(node.rate))
        .collect();
    let must_run = |node: &Node| node.block.ports().outputs == 0 || node.block.n_dstates() > 0;
    let settle = |node: &Node, r: SampleTime| {
        // A block with discrete states cannot run in minor steps.
        if r == SampleTime::Continuous && node.block.n_dstates() > 0 {
            SampleTime::FixedInMinorStep
        } else {
            r
        }
    };
    loop {
        let mut progress = false;
        for &b in order {
            if rate[b].is_some() {
                continue;
            }
            let node = &nodes[b];
            let ins: Option<Vec<SampleTime>> = node
                .inputs
                .iter()
                .map(|&(src, _)| {
                    if src < n {
                        rate[src]
                    } else {
                        Some(SampleTime::Constant)
                    }
                })
                .collect();
            if let Some(ins) = ins {
                rate[b] = Some(settle(node, inherit(&ins, ins.len(), must_run(node))));
                progress = true;
            }
        }
        if progress {
            continue;
        }
        let known = |b: usize| -> Vec<SampleTime> {
            nodes[b]
                .inputs
                .iter()
                .filter_map(|&(src, _)| if src < n { rate[src] } else { None })
                .filter(|r| *r != SampleTime::Constant)
                .collect()
        };
        let open: Vec<usize> = order
            .iter()
            .copied()
            .filter(|b| rate[*b].is_none())
            .collect();
        let Some(&first) = open.first() else { break };
        let pick = open
            .iter()
            .copied()
            .find(|b| !known(*b).is_empty())
            .unwrap_or(first);
        let ins = known(pick);
        let r = if ins.is_empty() {
            SampleTime::Continuous
        } else {
            inherit(&ins, ins.len(), true)
        };
        rate[pick] = Some(settle(&nodes[pick], r));
    }
    // Revisit all inherited rates: a loop-opening guess can affect every
    // downstream block, including the inputs that close the loop.
    for _ in 0..n {
        let mut changed = false;
        for &b in order {
            let node = &nodes[b];
            if node.rate != SampleTime::Inherited {
                continue;
            }
            let ins: Vec<SampleTime> = node
                .inputs
                .iter()
                .map(|&(src, _)| {
                    if src < n {
                        rate[src].unwrap_or(SampleTime::Continuous)
                    } else {
                        SampleTime::Constant
                    }
                })
                .collect();
            let resolved = settle(node, inherit(&ins, ins.len(), must_run(node)));
            if rate[b] != Some(resolved) {
                rate[b] = Some(resolved);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for (node, r) in nodes.iter_mut().zip(rate) {
        node.rate = r.unwrap_or(SampleTime::Continuous);
    }
}

/// Propagates dimensions until they settle. A feedthrough input is known
/// when its block runs (execution order); an input closing a loop through a
/// state is taken as scalar first and corrected in the next round.
/// How a block's output data types follow from its inputs (stage 2 e2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeRule {
    /// A data type the dialog names.
    Fixed(DType),
    /// 'Inherit: Same as (first) input'.
    SameAsFirst,
    /// The inputs combined as MATLAB combines classes ('Inherit via internal
    /// rule', 'auto', 'back propagation', blocks without the setting); a
    /// block with continuous states and a block without inputs give double.
    Combine,
    /// Combine over the inputs after the first: Multiport Switch, whose
    /// data ports alone give the output type (the control port does not).
    CombineData,
}

/// The classes `class_index` tells apart, in its order (from 1).
const CLASSES: [&str; 11] = [
    "double", "single", "logical", "int8", "uint8", "int16", "uint16", "int32", "uint32", "int64",
    "uint64",
];

/// The data type of the value of dialog text `text`; None when the class is
/// not a numeric one (or the text cannot be evaluated).
fn class_of(text: &str, eval: &mut Eval) -> Option<DType> {
    let list = CLASSES.map(|c| format!("'{c}'")).join(",");
    let m = eval(&format!("find(strcmp(class({text}), {{{list}}}))")).ok()?;
    let i = *m.data().first()? as usize;
    DType::parse(CLASSES.get(i.checked_sub(1)?)?)
}

/// The output-type rule and the integer rules of a diagram block.
fn type_rules(rec: &BlockRec, eval: &mut Eval) -> R<(TypeRule, (Rounding, bool))> {
    let rounding = match rec.param("RndMeth") {
        None => Rounding::Round,
        Some(t) => Rounding::parse(t).ok_or_else(|| {
            format!(
                "invalid setting '{t}' for parameter 'RndMeth': use 'Ceiling', 'Convergent', 'Floor', 'Nearest', 'Round', 'Simplest' or 'Zero'"
            )
        })?,
    };
    let saturate = match rec.param("SaturateOnIntegerOverflow").map(str::trim) {
        None => true,
        Some(t) if t.eq_ignore_ascii_case("on") => true,
        Some(t) if t.eq_ignore_ascii_case("off") => false,
        Some(t) => {
            return Err(format!(
                "parameter 'SaturateOnIntegerOverflow' must be 'on' or 'off', not '{t}'"
            ));
        }
    };
    let rule = if rec.block_type == "SubSystem" && rec.mask_type == "Enumerated Constant" {
        let dtype = rec.loaded.as_ref().and_then(|l| l.dtype).ok_or_else(|| {
            "Enumerated Constant: enumeration value was not resolved before compilation".to_string()
        })?;
        TypeRule::Fixed(dtype)
    } else {
        match rec.param("OutDataTypeStr").map(str::trim) {
            None => TypeRule::Combine,
            Some(t) => match DType::parse(t) {
                Some(d) => TypeRule::Fixed(d),
                None if t.contains("Same as") => TypeRule::SameAsFirst,
                None if t.contains("'Constant value'") => TypeRule::Fixed(
                    rec.param("Value")
                        .and_then(|v| class_of(v, eval))
                        .unwrap_or(DType::Double),
                ),
                None if t.starts_with("Inherit") && rec.block_type == "MultiPortSwitch" => {
                    TypeRule::CombineData
                }
                None if t.starts_with("Inherit") => TypeRule::Combine,
                // Logical / Relational Operator default 'Logical (see Configuration
                // Parameters: ...)': boolean under the default configuration.
                None if t.starts_with("Logical (see") => TypeRule::Fixed(DType::Boolean),
                None => {
                    return Err(format!(
                        "data type '{t}' is not supported: use 'double', 'single', 'boolean', 'int8' .. 'uint64' or an 'Inherit: ...' rule"
                    ));
                }
            },
        }
    };
    Ok((rule, (rounding, saturate)))
}

/// Dialog evaluation that also takes `single` and integer values (their
/// values are exact in double up to 2^53): the base evaluator accepts real
/// double and logical values only.
fn typed_eval<'a>(
    eval: &'a mut Eval<'_>,
) -> impl FnMut(&str) -> Result<crate::Matrix, String> + 'a {
    move |text: &str| {
        eval(text).or_else(|e| match class_of(text, eval) {
            Some(DType::Typed(_)) => eval(&format!("double({text})")),
            _ => Err(e),
        })
    }
}

/// Gives every output its data type, in execution order until the types
/// settle (an input not known yet reads as double).
fn propagate_types(nodes: &mut [Node], order: &[usize]) -> R<()> {
    let n = nodes.len();
    for _round in 0..n + 2 {
        let mut changed = false;
        for &b in order {
            let ins: Vec<DType> = nodes[b]
                .inputs
                .iter()
                .map(|&(src, port)| {
                    nodes
                        .get(src)
                        .and_then(|s| s.out_types.get(port))
                        .copied()
                        .unwrap_or_default()
                })
                .collect();
            let node = &nodes[b];
            let ports = node.block.ports();
            let out = match node.block.out_types(&ins) {
                Some(t) => t.map_err(|e| in_block(&node.path, e))?,
                None => {
                    let t = match node.type_rule {
                        TypeRule::Fixed(d) => d,
                        TypeRule::SameAsFirst => ins.first().copied().unwrap_or_default(),
                        TypeRule::Combine if ins.is_empty() || node.block.n_cstates() > 0 => {
                            DType::Double
                        }
                        TypeRule::Combine => ins
                            .iter()
                            .try_fold(ins[0], |a, b| DType::combine(a, *b))
                            .map_err(|e| in_block(&node.path, e))?,
                        TypeRule::CombineData => match ins.get(1..) {
                            Some([first, rest @ ..]) => rest
                                .iter()
                                .try_fold(*first, |a, b| DType::combine(a, *b))
                                .map_err(|e| in_block(&node.path, e))?,
                            _ => DType::Double,
                        },
                    };
                    vec![t; ports.outputs]
                }
            };
            if out != node.out_types {
                nodes[b].out_types = out;
                changed = true;
            }
        }
        if !changed {
            for node in nodes.iter_mut() {
                let (rounding, saturate) = node.int_rule;
                node.quantize = if node.out_types.iter().all(|t| *t == DType::Double) {
                    Vec::new()
                } else {
                    node.out_types
                        .iter()
                        .map(|&dtype| Quantize {
                            dtype,
                            rounding,
                            saturate,
                        })
                        .collect()
                };
            }
            return Ok(());
        }
    }
    Err("The data types of the model do not settle: a loop keeps changing them.".into())
}

/// Marks the complex outputs (stage 2 q4), in execution order until they
/// settle. A block without `out_complex` takes real signals only: a complex
/// input is refused there, by the block's type.
fn propagate_complex(nodes: &mut [Node], order: &[usize], types: &[String]) -> R<()> {
    let n = nodes.len();
    for _round in 0..n + 2 {
        let mut changed = false;
        for &b in order {
            let ins: Vec<bool> = nodes[b]
                .inputs
                .iter()
                .map(|&(src, port)| {
                    nodes
                        .get(src)
                        .and_then(|s| s.out_complex.get(port))
                        .copied()
                        .unwrap_or(false)
                })
                .collect();
            let node = &nodes[b];
            let out = match node.block.out_complex(&ins) {
                Some(c) => c.map_err(|e| in_block(&node.path, e))?,
                None if ins.iter().any(|&c| c) => {
                    let kind = types.get(b).map_or("The block", |t| t.as_str());
                    return Err(in_block(
                        &node.path,
                        format!("{kind} does not accept complex signals yet"),
                    ));
                }
                None => vec![false; node.block.ports().outputs],
            };
            if out != node.out_complex {
                nodes[b].out_complex = out;
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
    }
    Err("The signal complexity of the model does not settle: a loop keeps changing it.".into())
}

fn propagate_dims(nodes: &mut [Node], order: &[usize]) -> R<()> {
    let n = nodes.len();
    let mut known: Vec<Option<Vec<Dims>>> = vec![None; n];
    // A block with an unknown input waits. When no block can move, one block
    // starts with its unknown inputs taken as scalar: preferably one that
    // already has a known input (a loop needs a start, and a guess made
    // from nothing gives e.g. a matrix gain the gain's own size).
    let mut start: Option<usize> = None;
    for _round in 0..3 * n + 8 {
        let mut changed = false;
        for &b in order {
            let unknown = |&(src, _): &(usize, usize)| src < n && known[src].is_none();
            if Some(b) != start && nodes[b].inputs.iter().any(unknown) {
                continue;
            }
            let ins: Vec<Dims> = nodes[b]
                .inputs
                .iter()
                .map(|&(src, port)| {
                    known
                        .get(src)
                        .and_then(|k| k.as_ref())
                        .and_then(|k| k.get(port))
                        .copied()
                        .unwrap_or(Dims::SCALAR)
                })
                .collect();
            let node = &mut nodes[b];
            let out = node.block.dims(&ins).map_err(|e| in_block(&node.path, e))?;
            if out.len() != node.block.ports().outputs || out.iter().any(|d| d.is_empty()) {
                return Err(in_block(
                    &node.path,
                    "the block cannot give its output dimensions".into(),
                ));
            }
            if known[b].as_ref() != Some(&out) {
                known[b] = Some(out);
                changed = true;
            }
        }
        start = None;
        if !changed {
            let waiting = |b: &&usize| known[**b].is_none();
            let some_known = |b: &&usize| {
                nodes[**b]
                    .inputs
                    .iter()
                    .any(|&(src, _)| src < n && known[src].is_some())
            };
            start = order
                .iter()
                .filter(waiting)
                .find(some_known)
                .or_else(|| order.iter().find(waiting))
                .copied();
            if start.is_some() {
                continue;
            }
            for (node, dims) in nodes.iter_mut().zip(known) {
                node.out_dims = dims.unwrap_or_default();
            }
            return Ok(());
        }
    }
    Err("The signal dimensions of the model do not settle: a loop keeps changing them.".into())
}

/// True when a block's major-step `outputs` and `update` (without a continuous
/// state reset) cannot alter any signal, mode, or derivative seen by subsequent
/// minor steps. Conservative: returns false for any block with major-only
/// latching, history buffers, conditional gating, or masked implementations.
fn is_major_transparent(rec: &BlockRec) -> bool {
    if !rec.mask_type.is_empty() || rec.attrs.iter().any(|(n, _)| n.starts_with("p1.")) {
        return false;
    }
    match rec.block_type.as_str() {
        "Outport" | "ToWorkspace" | "ToFile" | "Scope" | "Terminator" | "Display" | "XYGraph"
        | "Stop" | "Constant" | "Clock" | "Gain" | "Sum" | "Product" | "Trigonometry" | "Math"
        | "Bias" | "UnaryMinus" | "Mux" | "Demux" | "TransferFcn" | "StateSpace" | "ZeroPole" => {
            true
        }
        "Integrator" => {
            rec.param("ExternalReset")
                .is_none_or(|v| v.trim().eq_ignore_ascii_case("none"))
                && rec
                    .param("LimitOutput")
                    .is_none_or(|v| v.trim().eq_ignore_ascii_case("off"))
                && rec
                    .param("InitialConditionSource")
                    .is_none_or(|v| v.trim().eq_ignore_ascii_case("internal"))
        }
        _ => false,
    }
}

/// Compiles `d` for one run. `overrides` are model parameters for this run
/// only; `eval` evaluates dialog text in the base workspace.
pub fn compile(d: &Diagram, overrides: &[(String, String)], eval: &mut Eval) -> R<Compiled> {
    compile_scoped(d, overrides, &mut |_scope, text| eval(text))
}

/// Compiles `d` for one run with per-subsystem isolated workspaces (stage 4
/// s4i): blocks inside expanded `ModelReference` subsystems evaluate their
/// dialog expressions in that instance's workspace scope while root blocks and
/// model configuration parameters evaluate in the root scope (`""`).
pub fn compile_scoped(
    d: &Diagram,
    overrides: &[(String, String)],
    eval: &mut ScopedEval,
) -> R<Compiled> {
    let orig = d;
    let (flat, expanded, inners) = flatten_iterators_scoped(d, eval)?;
    let d: &Diagram = &flat;
    let s = Settings {
        model: &d.name,
        config: settings(d, overrides)?,
    };
    let n = d.blocks.len();
    let mut warnings = Vec::new();
    let mut warning_ids: Vec<&'static str> = Vec::new();

    // Blocks.
    let mut nodes = Vec::with_capacity(n);
    let mut node_handles = Vec::with_capacity(n);
    let mut feedthrough = Vec::with_capacity(n);
    let mut constraints = Vec::with_capacity(n);
    let mut links = {
        let mut scoped_typed = |scope: &str, text: &str| {
            let mut scope_eval = |expr: &str| eval(scope, expr);
            typed_eval(&mut scope_eval)(text)
        };
        blocks::r2::Links::new_scoped(d, &mut scoped_typed)?
    };
    for (i, rec) in d.blocks.iter().enumerate() {
        let path = d.block_path(i);
        let ws_scope = d.workspace_scope_for(&rec.parent);
        let mut scope_eval = |text: &str| eval(ws_scope, text);
        let linked = links
            .build(
                i,
                ws_scope,
                &mut Params::new(rec, &mut typed_eval(&mut scope_eval)),
            )
            .map_err(|e| in_block(&path, e))?;
        let block = match linked {
            Some(block) => block,
            None if rec.block_type == blocks::p2::ITERATOR => Box::new(
                blocks::p2::Iterator::new(rec, &inners, &mut typed_eval(&mut scope_eval))
                    .map_err(|e| in_block(&path, e))?,
            ),
            None => blocks::build(&mut Params::new(rec, &mut typed_eval(&mut scope_eval)))
                .map_err(|e| in_block(&path, e))?,
        };
        let block = blocks::p1::gate(rec, block).map_err(|e| in_block(&path, e))?;
        let (type_rule, int_rule) =
            type_rules(rec, &mut scope_eval).map_err(|e| in_block(&path, e))?;
        constraints.push(blocks::math::constraint(rec).map_err(|e| in_block(&path, e))?);
        let ports = block.ports();
        if ports.inputs.len() != rec.ports.inport.len()
            || ports.outputs != rec.ports.outport.len() + rec.ports.state.len()
        {
            return Err(in_block(
                &path,
                format!(
                    "the diagram block has {} input and {} output ports, its simulation {} and {}",
                    rec.ports.inport.len(),
                    rec.ports.outport.len() + rec.ports.state.len(),
                    ports.inputs.len(),
                    ports.outputs
                ),
            ));
        }
        nodes.push(Node {
            path,
            inputs: vec![(n, 0); ports.inputs.len()],
            out_dims: Vec::new(),
            out_types: Vec::new(),
            out_complex: Vec::new(),
            quantize: Vec::new(),
            type_rule,
            int_rule,
            rate: block.sample_time(),
            hit: Hit::Every,
            xc: 0..0,
            xd: 0..0,
            is_outport: rec.block_type == "Outport",
            major_preserves_f: is_major_transparent(rec),
            block,
        });
        node_handles.push(rec.handle);
        feedthrough.push(ports.inputs);
    }

    // Wiring: a state port is the output after the ordinary ones.
    let mut connected: Vec<Vec<bool>> = nodes
        .iter()
        .map(|node| vec![false; node.inputs.len()])
        .collect();
    for line in &d.lines {
        let src = line.src;
        let port = match src.kind {
            PortKind::State => d.blocks[src.block].ports.outport.len() + src.port - 1,
            _ => src.port - 1,
        };
        for dst in &line.dsts {
            if let Some(slot) = nodes[dst.block].inputs.get_mut(dst.port - 1) {
                *slot = (src.block, port);
                connected[dst.block][dst.port - 1] = true;
            }
        }
    }
    // An open input inside a subsystem (or at its border) is reported where it
    // is open, once, and not at each block that reads it.
    let mut reported = BTreeSet::new();
    for (i, (node, connected)) in nodes.iter().zip(&connected).enumerate() {
        for (k, on) in connected.iter().enumerate() {
            let (path, port) = match d.borders.open.get(&(i, k + 1)) {
                Some((path, port)) => (path.as_str(), *port),
                None => (node.path.as_str(), k + 1),
            };
            if !on && reported.insert((path.to_string(), port)) {
                warnings.push(format!(
                    "Input port {port} of '{path}' is not connected; it reads 0."
                ));
                warning_ids.push(WARN_UNCONNECTED_INPUT);
            }
        }
    }

    // Root Outports are saved by port number.
    let mut outports: Vec<usize> = d
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.block_type == "Outport")
        .map(|(i, _)| i)
        .collect();
    let save_output = s.flag("SaveOutput")?;
    let save_format = match s.text("SaveFormat").to_ascii_lowercase().as_str() {
        "array" => SaveFormat::Array,
        "structure" => SaveFormat::Structure,
        "structurewithtime" => SaveFormat::StructureWithTime,
        "dataset" => SaveFormat::Dataset,
        _ => {
            return Err(s.invalid(
                "SaveFormat",
                "use 'Array', 'Structure', 'StructureWithTime' or 'Dataset'.",
            ));
        }
    };
    outports.sort_by_key(|i| {
        d.blocks[*i]
            .param("Port")
            .and_then(|p| p.trim().parse::<usize>().ok())
    });
    for pair in outports.windows(2) {
        let port = |i: usize| d.blocks[i].param("Port").map(str::trim);
        if port(pair[0]) == port(pair[1]) {
            return Err(in_block(
                &nodes[pair[1]].path,
                format!(
                    "port number {} is already used by '{}'",
                    port(pair[1]).unwrap_or(""),
                    nodes[pair[0]].path
                ),
            ));
        }
    }

    // Execution order and algebraic loops.
    let loop_msg = match s.text("AlgebraicLoopMsg").to_ascii_lowercase().as_str() {
        "none" => LoopMsg::None,
        "warning" => LoopMsg::Warning,
        "error" => LoopMsg::Error,
        _ => return Err(s.invalid("AlgebraicLoopMsg", "use 'none', 'warning' or 'error'.")),
    };
    let mut graph = Graph::new(&nodes, &feedthrough, &constraints);
    order_keys(orig, d, &mut graph)?;
    let ordinary = |nodes: &[Node], b: usize| {
        let ports = nodes[b].block.ports();
        ports.outputs - ports.state_outputs
    };
    let sorted = sort(&graph, &constraints, &|b| ordinary(&nodes, b));
    if loop_msg == LoopMsg::Error && !sorted.loops.is_empty() {
        let mut names: Vec<String> = sorted
            .cycle
            .iter()
            .map(|b| format!("'{}'", nodes[*b].path))
            .collect();
        names.push(names[0].clone());
        return Err(format!(
            "Algebraic loop in '{}': {}. Each of these blocks needs the output of the one before it in the same step, and AlgebraicLoopMsg is 'error'. Set AlgebraicLoopMsg to 'warning' or 'none' to have the loop solved in every step, or break it with a block without direct feedthrough (Unit Delay, Integrator).",
            d.name,
            names.join(" -> ")
        ));
    }
    for (b, constraint) in constraints.iter().enumerate() {
        if constraint.is_some() && !sorted.loops.iter().any(|l| l.breaks_at(b)) {
            return Err(in_block(
                &nodes[b].path,
                "the input f(z) does not depend on the output z in the same step; the output must reach the input through blocks with direct feedthrough".into(),
            ));
        }
    }

    // Dimensions, then states.
    propagate_dims(&mut nodes, &sorted.order)?;
    propagate_types(&mut nodes, &sorted.order)?;
    let types: Vec<String> = d.blocks.iter().map(|r| r.block_type.clone()).collect();
    propagate_complex(&mut nodes, &sorted.order, &types)?;
    // With the widths known the loops are broken where the fewest values
    // become unknowns.
    let unknowns = |nodes: &[Node], b: usize| -> usize {
        nodes[b]
            .out_dims
            .iter()
            .take(ordinary(nodes, b))
            .map(|d| d.len())
            .sum()
    };
    let Sorted { order, loops, .. } = if sorted.loops.is_empty() {
        sorted
    } else {
        sort(&graph, &constraints, &|b| unknowns(&nodes, b))
    };
    if order.len() != n {
        return Err(format!(
            "The blocks of '{}' cannot be put in an execution order ({} of {n} placed).",
            d.name,
            order.len()
        ));
    }
    for l in &loops {
        let count: usize = l.breaks.iter().map(|b| unknowns(&nodes, b.block)).sum();
        if count > MAX_VARIABLES {
            return Err(format!(
                "The algebraic loop of {} has {count} unknowns (the values of the outputs of its loop-breaking blocks); the limit is {MAX_VARIABLES}. Break the loop with a block without direct feedthrough (Unit Delay, Integrator).",
                loop_names(&nodes, l)
            ));
        }
    }
    // The loop solver iterates on real values: a complex unknown would lose
    // its imaginary part without an error (stage 2 step-end review).
    for l in &loops {
        let complex = l.breaks.iter().map(|b| b.block).find(|&b| {
            let k = ordinary(&nodes, b);
            nodes[b].out_complex.iter().take(k).any(|&c| c)
        });
        if let Some(b) = complex {
            return Err(format!(
                "The algebraic loop of {} carries a complex signal at '{}'; algebraic loops take real signals only. Break the loop with a block without direct feedthrough (Unit Delay, Integrator).",
                loop_names(&nodes, l),
                nodes[b].path
            ));
        }
    }
    if loop_msg == LoopMsg::Warning && !loops.is_empty() {
        warnings.push(loops_warning(&d.name, &nodes, &loops));
        warning_ids.push(WARN_ALGEBRAIC_LOOP);
    }
    let (mut n_xc, mut n_xd, mut values) = (0usize, 0usize, 0usize);
    for node in &mut nodes {
        let (c, dn) = (node.block.n_cstates(), node.block.n_dstates());
        node.xc = n_xc..n_xc + c;
        node.xd = n_xd..n_xd + dn;
        n_xc += c;
        n_xd += dn;
        values = values
            .saturating_add(c + dn)
            .saturating_add(node.out_dims.iter().map(|d| d.len()).sum::<usize>());
    }
    if values > MAX_SIGNAL_VALUES {
        return Err(format!(
            "The signals and states of '{}' hold {values} values; the limit is {MAX_SIGNAL_VALUES}.",
            d.name
        ));
    }

    // Sample times.
    resolve_rates(&mut nodes, &order);
    for b in 0..n {
        let ins: Vec<SampleTime> = nodes[b]
            .inputs
            .iter()
            .map(|&(src, _)| {
                if src < n {
                    nodes[src].rate
                } else {
                    SampleTime::Constant
                }
            })
            .collect();
        let own = nodes[b].rate;
        nodes[b].block.set_resolved_sample_time(own, &ins);
    }
    links.set_rates(&|b| nodes[b].rate, &|b| {
        nodes[b].inputs.first().map(|i| i.0).filter(|src| *src < n)
    });

    // Run settings (evaluated in the root model's workspace).
    let mut root_eval = |text: &str| eval("", text);
    let start = s.scalar("StartTime", &mut root_eval)?;
    // StopTime inf runs until the run is stopped (Stop, a Stop Simulation
    // block) or reaches the step or log limit.
    let stop = s.stop_time(&mut root_eval)?;
    if stop < start {
        return Err(s.invalid(
            "StopTime",
            &format!("the stop time must not be less than the start time ({start})."),
        ));
    }
    let (solver, order_of_method) = solver(&s, n_xc)?;
    let initial_state = initial_state(&s, &mut root_eval, n_xc)?;
    let span = stop - start;
    let variable = is_variable(&solver);
    let var = if variable {
        Some(var_step(&s, &mut root_eval, start, stop, n_xc)?)
    } else {
        None
    };
    let discrete: Vec<f64> = nodes
        .iter()
        .filter_map(|node| match node.rate {
            SampleTime::Discrete { period, offset } => Some([period, offset]),
            _ => None,
        })
        .flatten()
        .filter(|x| *x > 0.)
        .collect();
    let step = if let Some(v) = &var {
        // Unused by a variable-step run (its steps are the solver's).
        v.max_step
    } else if s.text("FixedStep").eq_ignore_ascii_case("auto") {
        if discrete.is_empty() {
            // StopTime inf: the 0.2 s step Simulink documents for this case.
            if span.is_finite() {
                span / AUTO_STEPS
            } else {
                0.2
            }
        } else {
            common_step(&discrete)
        }
    } else {
        let h = s.scalar("FixedStep", &mut root_eval)?;
        if h <= 0. {
            return Err(s.invalid("FixedStep", "the step size must be positive."));
        }
        h
    };
    let steps = if variable {
        0
    } else if span.is_infinite() {
        // Until stopped; the run ends early at its log limit (solve.rs).
        MAX_STEPS
    } else if span > 0. && step > 0. {
        let r = span / step;
        // The last step lands on the stop time when the span is a whole
        // number of steps; otherwise the run ends one partial step short.
        let whole = whole_steps(span, step).map_or(r.floor(), |k| k as f64);
        if whole > MAX_STEPS as f64 {
            return Err(format!(
                "The run of '{}' from {start} to {stop} with step {step} needs more than {MAX_STEPS} steps; raise FixedStep or shorten the run.",
                d.name
            ));
        }
        whole as u64
    } else {
        0
    };
    for node in &mut nodes {
        node.hit = match node.rate {
            SampleTime::Constant => Hit::Once,
            // A variable-step run finds the hits of a rate by time.
            SampleTime::Discrete { .. } if variable => Hit::Every,
            SampleTime::Discrete { period, offset } if step > 0. => {
                let every = whole_steps(period, step).filter(|k| *k > 0).ok_or_else(|| {
                    in_block(
                        &node.path,
                        format!(
                            "the sample time period ({period}) is not an integer multiple of the fixed step size ({step}) of the model"
                        ),
                    )
                })?;
                let phase = whole_steps(start - offset, step).ok_or_else(|| {
                    in_block(
                        &node.path,
                        format!(
                            "the sample time offset ({offset}) is not on the step grid of the model (start time {start}, fixed step size {step})"
                        ),
                    )
                })?;
                Hit::Periodic { every, phase }
            }
            // A run of zero length: only its start time can be a hit.
            SampleTime::Discrete { period, offset } => {
                if whole_steps(start - offset, period).is_some_and(|k| k >= 0) {
                    Hit::Once
                } else {
                    Hit::Never
                }
            }
            _ => Hit::Every,
        };
    }

    let flat_copy = expanded.then(|| d.clone());
    Ok(Compiled {
        flat: flat_copy,
        name: d.name.clone(),
        nodes,
        order,
        loops,
        n_xc,
        n_xd,
        config: RunConfig {
            start,
            stop,
            solver,
            order: order_of_method,
            step,
            steps,
            save_time: s.flag("SaveTime")?,
            time_name: s.variable("TimeSaveName")?,
            save_output,
            output_name: s.variable("OutputSaveName")?,
            save_format,
            return_workspace_outputs: s.flag("ReturnWorkspaceOutputs")?,
            initial_state,
        },
        var,
        stats: [0; 3],
        warnings,
        warning_ids,
        node_handles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocksim::blocks::testing::literal;
    use crate::blocksim::diagram::{BlockRec, Handles, PortRef};
    use crate::blocksim::library;

    struct Model {
        d: Diagram,
        h: Handles,
    }

    impl Model {
        fn new() -> Self {
            let mut h = Handles::default();
            let mut d = Diagram::new("m", h.next());
            // The fixed-step rules unless a test picks another solver.
            d.config.insert("SolverType".into(), "Fixed-step".into());
            Self { d, h }
        }
        fn add(&mut self, path: &str, name: &str, set: &[(&str, &str)]) -> usize {
            let row = library::lookup(path).unwrap();
            let b = self
                .d
                .insert_block(BlockRec::from_library(row, name), &mut self.h)
                .unwrap();
            for (key, value) in set {
                self.d.set_block_param(b, key, value, &mut self.h).unwrap();
            }
            b
        }
        fn line(&mut self, src: usize, dst: usize, port: usize) {
            let p = |block, port, kind| PortRef { block, port, kind };
            self.d
                .connect(
                    p(src, 1, PortKind::Outport),
                    p(dst, port, PortKind::Inport),
                    &mut self.h,
                )
                .unwrap();
        }
        fn compile(&self) -> R<Compiled> {
            compile(&self.d, &[], &mut literal)
        }
    }

    const GAIN: &str = "simulink/Math Operations/Gain";
    const SUM: &str = "simulink/Math Operations/Sum";
    const DELAY: &str = "simulink/Discrete/Unit Delay";
    const CONSTANT: &str = "simulink/Sources/Constant";
    const INTEGRATOR: &str = "simulink/Continuous/Integrator";
    const CONSTRAINT: &str = "simulink/Math Operations/Algebraic Constraint";

    #[test]
    fn blocks_sort_after_what_they_read_and_states_break_loops() {
        // Sum (added first) reads Gain reads Constant; the Unit Delay closes
        // a loop through its state.
        let mut m = Model::new();
        let sum = m.add(SUM, "Sum", &[]);
        let gain = m.add(GAIN, "Gain", &[]);
        let c = m.add(CONSTANT, "C", &[("Value", "[1 2]")]);
        let delay = m.add(DELAY, "Delay", &[("SampleTime", "0.2")]);
        m.line(c, gain, 1);
        m.line(gain, sum, 1);
        m.line(delay, sum, 2);
        m.line(sum, delay, 1);
        let out = m.compile().unwrap();
        assert_eq!(out.order, [c, gain, delay, sum]);
        // The scalar initial condition of the delay expands to the loop width.
        assert_eq!(out.nodes[delay].out_dims, [Dims::Vector(2)]);
        assert_eq!(out.nodes[sum].out_dims, [Dims::Vector(2)]);
        assert_eq!((out.n_xc, out.n_xd), (0, 2));
        // Constant -> Gain is constant; the Sum inherits the delay's rate.
        assert_eq!(out.nodes[gain].rate, SampleTime::Constant);
        assert_eq!(out.nodes[gain].hit, Hit::Once);
        let discrete = SampleTime::Discrete {
            period: 0.2,
            offset: 0.,
        };
        assert_eq!(out.nodes[sum].rate, discrete);
        // FixedStep 'auto': the common step of the discrete rates.
        assert_eq!(out.config.step, 0.2);
        assert_eq!(out.config.steps, 50);
        assert_eq!(out.config.solver, "FixedStepDiscrete");
        assert_eq!(out.nodes[delay].hit, Hit::Periodic { every: 1, phase: 0 });
        assert!(out.warnings.is_empty());
    }

    /// The loop-breaking blocks of each loop, without their constraints.
    fn breaks(out: &Compiled) -> Vec<Vec<usize>> {
        out.loops
            .iter()
            .map(|l| l.breaks.iter().map(|b| b.block).collect())
            .collect()
    }

    fn with(m: &Model, name: &str, value: &str) -> R<Compiled> {
        compile(&m.d, &[(name.into(), value.into())], &mut literal)
    }

    #[test]
    fn an_algebraic_loop_is_found_and_broken_at_one_block() {
        let mut m = Model::new();
        let c = m.add(CONSTANT, "C", &[]);
        let sum = m.add(SUM, "Sum", &[]);
        let gain = m.add(GAIN, "Gain", &[]);
        m.line(c, sum, 1);
        m.line(sum, gain, 1);
        m.line(gain, sum, 2);
        // AlgebraicLoopMsg 'warning' (the default): one warning, the loop
        // in one piece of the order with its loop-breaking block last.
        let out = m.compile().unwrap();
        assert_eq!(
            out.loops,
            [Loop {
                inner: vec![gain],
                breaks: vec![Break {
                    block: sum,
                    constraint: None
                }]
            }]
        );
        assert_eq!(out.order, [c, gain, sum]);
        assert_eq!(
            out.warnings,
            [
                "Block diagram 'm' contains 1 algebraic loop(s).\nFound algebraic loop containing: 'm/Sum' (algebraic variable) and 'm/Gain'.\nIn such a loop the blocks need each other's outputs in the same step.\nTo open it, put a block with a state or a delay into the loop,\nfor example a Transfer Fcn, a Unit Delay or a Memory block.\nAs it is, the loop is solved by Newton's method in every step;\nif that is intended, set the model parameter AlgebraicLoopMsg to 'none'."
            ]
        );
        // The loop takes its rate from what drives it: nothing but a
        // constant, so the base rate.
        assert_eq!(out.nodes[sum].rate, SampleTime::Continuous);
        let quiet = with(&m, "AlgebraicLoopMsg", "none").unwrap();
        assert!(quiet.warnings.is_empty() && quiet.loops == out.loops);
        let e = with(&m, "AlgebraicLoopMsg", "error").err().unwrap();
        assert!(
            e.contains("Algebraic loop in 'm': 'm/Sum' -> 'm/Gain' -> 'm/Sum'"),
            "{e}"
        );
        let e = with(&m, "AlgebraicLoopMsg", "maybe").err().unwrap();
        assert!(e.contains("'AlgebraicLoopMsg'"), "{e}");
        // A block that feeds itself is a loop of its own.
        let mut m = Model::new();
        let gain = m.add(GAIN, "Gain", &[]);
        m.line(gain, gain, 1);
        let out = m.compile().unwrap();
        assert_eq!(breaks(&out), [[gain]]);
        assert!(out.loops[0].inner.is_empty());
        assert!(out.warnings[0].contains("containing: 'm/Gain' (algebraic variable)."));
    }

    #[test]
    fn loops_break_at_the_fewest_and_narrowest_blocks() {
        // Two loops through B (A <-> B through Q, B <-> C): B alone breaks
        // both, although A and Q come first.
        let mut m = Model::new();
        let one = m.add(CONSTANT, "One", &[]);
        let a = m.add(SUM, "A", &[]);
        let q = m.add(GAIN, "Q", &[]);
        let b = m.add(SUM, "B", &[]);
        let c = m.add(GAIN, "C", &[]);
        m.line(one, a, 1);
        m.line(b, a, 2);
        m.line(a, q, 1);
        m.line(q, b, 1);
        m.line(c, b, 2);
        m.line(b, c, 1);
        let out = m.compile().unwrap();
        assert_eq!(breaks(&out), [[b]]);
        assert_eq!(out.loops[0].inner, [a, q, c]);
        assert_eq!(out.order, [one, a, q, c, b]);
        // A <-> B and C <-> D joined both ways (B -> C, D -> A): no single
        // block breaks both small loops, so two do.
        let mut m = Model::new();
        let a = m.add(SUM, "A", &[]);
        let b = m.add(SUM, "B", &[]);
        let c = m.add(SUM, "C", &[]);
        let d = m.add(GAIN, "D", &[]);
        let one = m.add(CONSTANT, "One", &[]);
        m.line(b, a, 1);
        m.line(d, a, 2);
        m.line(a, b, 1);
        m.line(one, b, 2);
        m.line(b, c, 1);
        m.line(d, c, 2);
        m.line(c, d, 1);
        let out = m.compile().unwrap();
        assert_eq!(breaks(&out), [[a, c]]);
        assert_eq!(out.loops[0].inner, [b, d]);
        assert_eq!(out.order, [one, b, d, a, c]);
        assert!(out.warnings[0].contains("contains 1 algebraic loop(s)"));
        // Gain (a vector out of a scalar) -> sum of elements -> Gain: the
        // scalar signal is the unknown, not the vector that comes first.
        let mut m = Model::new();
        let gain = m.add(GAIN, "Gain", &[("Gain", "[1 2 3]")]);
        let total = m.add(SUM, "Total", &[("Inputs", "+")]);
        m.line(gain, total, 1);
        m.line(total, gain, 1);
        let out = m.compile().unwrap();
        assert_eq!(out.nodes[gain].out_dims, [Dims::Vector(3)]);
        assert_eq!(breaks(&out), [[total]]);
        assert_eq!(out.order, [gain, total]);
        // Two separate loops, the second fed by the first: in that order.
        let mut m = Model::new();
        let s2 = m.add(SUM, "S2", &[]);
        let g2 = m.add(GAIN, "G2", &[]);
        let s1 = m.add(SUM, "S1", &[]);
        let g1 = m.add(GAIN, "G1", &[]);
        m.line(s1, g1, 1);
        m.line(g1, s1, 1);
        m.line(s1, s2, 1);
        m.line(s2, g2, 1);
        m.line(g2, s2, 2);
        let out = m.compile().unwrap();
        assert_eq!(breaks(&out), [[s2], [s1]]);
        assert_eq!(out.order, [g1, s1, g2, s2]);
        assert!(
            out.warnings
                .iter()
                .any(|w| w.contains("contains 2 algebraic loop(s)"))
        );
    }

    #[test]
    fn a_loop_through_a_state_or_a_state_port_is_not_algebraic() {
        // Integrator -> Gain -> Integrator: the state breaks the loop.
        let mut m = Model::new();
        let i = m.add(INTEGRATOR, "I", &[]);
        let gain = m.add(GAIN, "Gain", &[]);
        m.line(i, gain, 1);
        m.line(gain, i, 1);
        let out = m.compile().unwrap();
        assert!(out.loops.is_empty() && out.warnings.is_empty());
        // The state port of an Integrator into its own initial condition
        // (through a Gain): x0 has direct feedthrough, the state port does
        // not depend on it.
        let mut m = Model::new();
        let i = m.add(
            INTEGRATOR,
            "I",
            &[
                ("InitialConditionSource", "external"),
                ("ShowStatePort", "on"),
            ],
        );
        let gain = m.add(GAIN, "Gain", &[]);
        let c = m.add(CONSTANT, "C", &[]);
        m.line(c, i, 1);
        m.d.connect(
            PortRef {
                block: i,
                port: 1,
                kind: PortKind::State,
            },
            PortRef {
                block: gain,
                port: 1,
                kind: PortKind::Inport,
            },
            &mut m.h,
        )
        .unwrap();
        m.line(gain, i, 2);
        let out = with(&m, "AlgebraicLoopMsg", "error").unwrap();
        assert!(out.loops.is_empty());
        assert_eq!(out.order, [gain, i, c]);
    }

    #[test]
    fn an_algebraic_constraint_is_the_unknown_of_its_loop() {
        // z -> z * z -> + C -> f(z): the constraint block has no direct
        // feedthrough, yet its input closes the loop it solves.
        let mut m = Model::new();
        let ac = m.add(CONSTRAINT, "AC", &[("InitialGuess", "[1 2]")]);
        let square = m.add("simulink/Math Operations/Product", "Sq", &[]);
        let c = m.add(CONSTANT, "C", &[]);
        let sum = m.add(SUM, "Sum", &[]);
        m.line(ac, square, 1);
        m.line(ac, square, 2);
        m.line(square, sum, 1);
        m.line(c, sum, 2);
        m.line(sum, ac, 1);
        let out = m.compile().unwrap();
        assert_eq!(
            out.loops,
            [Loop {
                inner: vec![square, sum],
                breaks: vec![Break {
                    block: ac,
                    constraint: Some(Constraint::Zero)
                }]
            }]
        );
        assert_eq!(out.order, [c, square, sum, ac]);
        assert_eq!(out.nodes[sum].out_dims, [Dims::Vector(2)]);
        assert!(out.warnings[0].contains("'m/AC' (algebraic variable), 'm/Sq' and 'm/Sum'"));
        let e = with(&m, "AlgebraicLoopMsg", "error").err().unwrap();
        assert!(e.contains("'m/AC' -> 'm/Sq' -> 'm/Sum' -> 'm/AC'"), "{e}");
        // The constraint block breaks its loop even when a narrower block
        // could (here every signal is as wide), and 'f(z) = z' is kept.
        m.d.set_block_param(ac, "Constraint", "f(z) = z", &mut m.h)
            .unwrap();
        let out = m.compile().unwrap();
        assert_eq!(out.loops[0].breaks[0].constraint, Some(Constraint::Z));
        // An input that does not depend on the output: nothing to solve.
        let mut m = Model::new();
        let c = m.add(CONSTANT, "C", &[]);
        let ac = m.add(CONSTRAINT, "AC", &[]);
        m.line(c, ac, 1);
        let e = m.compile().err().unwrap();
        assert!(
            e.starts_with("Error in 'm/AC': the input f(z) does not depend on the output z"),
            "{e}"
        );
    }

    #[test]
    fn unconnected_inputs_warn_and_unknown_blocks_are_refused() {
        let mut m = Model::new();
        m.add(GAIN, "Gain", &[]);
        let out = m.compile().unwrap();
        assert_eq!(
            out.warnings,
            ["Input port 1 of 'm/Gain' is not connected; it reads 0."]
        );
        assert_eq!(out.nodes[0].inputs, [(1, 0)]);
        assert_eq!(out.nodes[0].rate, SampleTime::Constant);
        // 50 steps over the default 10 s.
        assert_eq!((out.config.step, out.config.steps), (0.2, 50));
    }

    #[test]
    fn solver_step_and_sample_time_rules() {
        let mut m = Model::new();
        let c = m.add(CONSTANT, "C", &[]);
        let i = m.add(INTEGRATOR, "I", &[]);
        m.line(c, i, 1);
        let out = m.compile().unwrap();
        assert_eq!((out.config.solver.as_str(), out.config.order), ("ode4", 4));
        assert_eq!(out.n_xc, 1);
        let run = |m: &Model, set: &[(&str, &str)]| {
            let set: Vec<(String, String)> = set
                .iter()
                .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
                .collect();
            compile(&m.d, &set, &mut literal)
        };
        let out = run(
            &m,
            &[("solver", "ode1"), ("FixedStep", "0.3"), ("StopTime", "1")],
        )
        .unwrap();
        // 1 / 0.3 is not whole: three steps, ending at 0.9.
        assert_eq!((out.config.order, out.config.steps), (1, 3));
        let out = run(&m, &[("Solver", "ode45")]).unwrap();
        assert_eq!((out.config.solver.as_str(), out.config.order), ("ode45", 0));
        let v = out.var.unwrap();
        // MaxStep 'auto' is a fiftieth of the default 10 s; AbsTol 'auto' 1e-6.
        assert_eq!((v.rtol, v.atol, v.max_step), (1e-3, vec![1e-6], 0.2));
        assert_eq!(
            (v.initial_step, v.refine, v.zero_cross),
            (None, 1, ZcControl::Local)
        );
        // 'auto' follows SolverType unless FixedStep is set.
        let auto = |set: &[(&str, &str)]| run(&m, set).unwrap().config.solver;
        assert_eq!(auto(&[("SolverType", "Variable-step")]), "ode45");
        assert_eq!(auto(&[("SolverType", "Fixed-step")]), "ode4");
        assert_eq!(auto(&[("FixedStep", "0.1")]), "ode4");
        let e = run(&m, &[("Solver", "VariableStepDiscrete")])
            .err()
            .unwrap();
        assert!(e.contains("continuous states"), "{e}");
        let e = run(&m, &[("Solver", "ode45"), ("ZeroCrossControl", "x")]).err();
        assert!(e.unwrap().contains("'ZeroCrossControl'"));
        let e = run(&m, &[("Solver", "ode45"), ("AbsTol", "[1 2]")]).err();
        assert!(e.unwrap().contains("'AbsTol'"));
        let e = run(&m, &[("Solver", "daessc")]).err().unwrap();
        assert!(e.contains("not supported yet"), "{e}");
        let e = run(&m, &[("Solver", "FixedStepDiscrete")]).err().unwrap();
        assert!(e.contains("continuous states"), "{e}");
        let e = run(&m, &[("StopTime", "-1")]).err().unwrap();
        assert!(e.contains("'StopTime'"), "{e}");
        let e = run(&m, &[("NoSuchParameter", "1")]).err().unwrap();
        assert!(e.contains("NoSuchParameter"), "{e}");
        // A discrete rate that the fixed step does not divide.
        let d = m.add(DELAY, "D", &[("SampleTime", "0.25")]);
        m.line(i, d, 1);
        let e = run(&m, &[("FixedStep", "0.1")]).err().unwrap();
        assert!(
            e.contains("Error in 'm/D'") && e.contains("not an integer multiple"),
            "{e}"
        );
        // 'auto' takes the discrete rate as the step.
        assert_eq!(run(&m, &[]).unwrap().config.step, 0.25);
    }

    #[test]
    fn common_step_of_rates() {
        assert_eq!(common_step(&[0.2, 0.3]), 0.1);
        assert_eq!(common_step(&[0.5]), 0.5);
        assert_eq!(common_step(&[0.1, 0.25, 0.05]), 0.05);
        assert!(
            Hit::Periodic {
                every: 2,
                phase: -1
            }
            .at(1)
        );
        assert!(
            !Hit::Periodic {
                every: 2,
                phase: -1
            }
            .at(0)
        );
        assert!(
            Hit::Periodic {
                every: 2,
                phase: -1
            }
            .at(3)
        );
    }
}
