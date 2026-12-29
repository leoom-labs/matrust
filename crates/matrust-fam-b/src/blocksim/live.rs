//! Live view of a running model, shared (behind `Arc`) between the solver
//! thread and a viewer (the desktop): run status, current sim time, pause /
//! stop / cancel flags, and a capped ring of (t, values) per trace. The
//! solver's Recorder pushes into it once per major step, only when a Live is
//! attached ([`super::solve::run_live`]); a detached run does no extra work.
//!
//! The engine keeps one Live per model name ([`Models`], in the Registry);
//! `set_param(m,'SimulationCommand','start')` runs with it attached, and the
//! desktop holds the same `Arc` (Engine::blocksim_live) to read it each frame
//! and to pause, continue or stop the run from its UI thread.
use super::block::SampleTime;
use super::compile::Node;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Default newest samples kept per trace.
pub const DEFAULT_CAPACITY: usize = 20_000;

/// Default retained bytes of the traces (samples x width across traces):
/// a wide signal fills 20 000 samples long before the count cap, so the
/// rings also share a byte budget and drop their oldest samples beyond it
/// (the engine's memory budget covers all arrays, not just this view).
pub const DEFAULT_TRACE_BYTES: usize = 256 << 20;

/// Retained bytes of one trace: its samples of `width` values plus the
/// times (a lower bound; the deque headers are not counted).
fn bytes_of(t: &Trace) -> usize {
    t.t.len().saturating_mul(1 + t.width).saturating_mul(8)
}

/// Run status, as `get_param(m,'SimulationStatus')` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Stopped,
    Initializing,
    Running,
    Paused,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Stopped => "stopped",
            Status::Initializing => "initializing",
            Status::Running => "running",
            Status::Paused => "paused",
        }
    }
    fn code(self) -> u8 {
        self as u8
    }
    fn from_code(c: u8) -> Self {
        match c {
            1 => Status::Initializing,
            2 => Status::Running,
            3 => Status::Paused,
            _ => Status::Stopped,
        }
    }
}

/// Live pause/resume transition acknowledged on the solver (engine worker) thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseTransition {
    Paused,
    Continued,
}

/// Default retained bytes across all models' live views combined.
pub const DEFAULT_MODELS_TRACE_BYTES: usize = DEFAULT_TRACE_BYTES;

/// Typed identity of a live trace so valid block names containing `:` (for
/// example a Scope named `S:2` alongside a two-input Scope named `S`) cannot
/// alias each other. Paths in `TraceSpec::name` are for display only.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TraceId {
    /// Sink block (`block_path` of the Scope / Display / XY Graph, 0-based input port).
    Sink {
        block_path: String,
        input_port: usize,
    },
    /// Logged output signal (`block_path` of the source block, 0-based output port).
    Logged {
        block_path: String,
        output_port: usize,
    },
}

impl Default for TraceId {
    fn default() -> Self {
        Self::Sink {
            block_path: String::new(),
            input_port: 0,
        }
    }
}

/// Decimated view of one live trace read directly under the producer lock
/// (bounded channels and points, avoiding full-ring clones on UI repaint).
#[derive(Clone, Debug, Default)]
pub struct DecimatedTrace {
    pub id: TraceId,
    pub name: String,
    pub kind: String,
    /// See [`TraceSpec::held`].
    pub held: bool,
    /// Full signal width in the trace.
    pub total_width: usize,
    pub sample_count: usize,
    pub first_t: Option<f64>,
    pub last_t: Option<f64>,
    /// Decimated `[t, y]` series for channels `0..channels.len()` (`<= total_width`).
    pub channels: Vec<Vec<[f64; 2]>>,
}

/// Peak-preserving min-max decimation of element `elem` of a `(t, values)`
/// trace ring to at most `max_points` `[t, y]` points.
pub fn decimate_deque_element(
    t: &VecDeque<f64>,
    values: &VecDeque<f64>,
    width: usize,
    elem: usize,
    max_points: usize,
) -> Vec<[f64; 2]> {
    if width == 0 || elem >= width || max_points == 0 {
        return Vec::new();
    }
    let n = t.len().min(values.len() / width);
    if n == 0 {
        return Vec::new();
    }
    let sample = |i: usize| [t[i], values[i * width + elem]];
    if n <= max_points {
        return (0..n).map(sample).collect();
    }
    if max_points == 1 {
        return vec![sample(n - 1)];
    }
    if max_points == 2 {
        return vec![sample(0), sample(n - 1)];
    }
    let buckets = ((max_points - 2) / 2).max(1);
    let mut out = Vec::with_capacity(max_points);
    out.push(sample(0));
    let interior = n - 2;
    for b in 0..buckets {
        let lo = 1 + (b * interior) / buckets;
        let hi = 1 + ((b + 1) * interior) / buckets;
        if lo >= hi {
            continue;
        }
        let mut min_i = lo;
        let mut max_i = lo;
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        let mut any_finite = false;
        for i in lo..hi {
            let v = values[i * width + elem];
            if v.is_nan() {
                continue;
            }
            if !any_finite || v < min_v {
                min_v = v;
                min_i = i;
            }
            if !any_finite || v > max_v {
                max_v = v;
                max_i = i;
            }
            any_finite = true;
        }
        if min_i == max_i {
            out.push(sample(min_i));
        } else if min_i < max_i {
            out.push(sample(min_i));
            out.push(sample(max_i));
        } else {
            out.push(sample(max_i));
            out.push(sample(min_i));
        }
    }
    out.push(sample(n - 1));
    out
}

/// Pairs scalar (or first-element) X and Y trace rings into at most
/// `max_points` `[x, y]` points, always preserving first and last samples.
pub fn decimate_xy_deques(
    xs: &VecDeque<f64>,
    xw: usize,
    ys: &VecDeque<f64>,
    yw: usize,
    max_points: usize,
) -> Vec<[f64; 2]> {
    if xw == 0 || yw == 0 || max_points == 0 {
        return Vec::new();
    }
    let n = (xs.len() / xw).min(ys.len() / yw);
    if n == 0 {
        return Vec::new();
    }
    let pair = |i: usize| [xs[i * xw], ys[i * yw]];
    if n <= max_points {
        return (0..n).map(pair).collect();
    }
    if max_points == 1 {
        return vec![pair(n - 1)];
    }
    let mut out = Vec::with_capacity(max_points);
    let denom = (max_points - 1) as f64;
    let last = (n - 1) as f64;
    for k in 0..max_points {
        let i = ((k as f64 * last) / denom).round() as usize;
        out.push(pair(i.min(n - 1)));
    }
    out
}

/// One live trace: what it shows and the (block, output) it reads.
#[derive(Clone, Debug, PartialEq)]
pub struct TraceSpec {
    /// Typed sink/logged identity (disambiguates block names containing `:`).
    pub id: TraceId,
    /// Display path of the Scope / Display / XY Graph block (with ":k" for
    /// input port k > 1), or of the block whose logged output it is.
    pub name: String,
    /// Kind: the sink's block type ("Scope", "Display", ...) or "Logged".
    pub kind: String,
    /// Index of the source block in the compiled model and its output.
    pub block: usize,
    pub port: usize,
    /// Compiled node index of a Display block (when `kind == "Display"`), so
    /// Live publishes the Display block's actual hit/decimation output and time.
    pub(crate) display_node: Option<usize>,
    /// The signal has a discrete sample time: it keeps its value from one
    /// sample to the next, so a plot of it goes in steps.
    pub held: bool,
}

/// The newest samples of one trace.
#[derive(Clone, Debug, Default)]
pub struct Trace {
    pub id: TraceId,
    pub name: String,
    pub kind: String,
    block: usize,
    port: usize,
    display_node: Option<usize>,
    /// See [`TraceSpec::held`].
    pub held: bool,
    /// Values per sample (the signal width at the first sample).
    pub width: usize,
    pub t: VecDeque<f64>,
    /// `width` values per entry of `t`.
    pub values: VecDeque<f64>,
}

fn traces_of(specs: Vec<TraceSpec>) -> Vec<Trace> {
    specs
        .into_iter()
        .map(|s| Trace {
            id: s.id,
            name: s.name,
            kind: s.kind,
            block: s.block,
            port: s.port,
            display_node: s.display_node,
            held: s.held,
            ..Trace::default()
        })
        .collect()
}

/// A live parameter value applied to a compiled block between major steps.
#[derive(Clone, Debug, PartialEq)]
pub enum TuneValue {
    /// Real numeric array in column-major order.
    Numeric {
        rows: usize,
        cols: usize,
        data: Vec<f64>,
    },
    /// Complex numeric array in column-major order.
    Complex {
        rows: usize,
        cols: usize,
        re: Vec<f64>,
        im: Vec<f64>,
    },
    /// Text parameter value (for example Manual Switch `sw`: `"0"` or `"1"`).
    Text(String),
}

impl TuneValue {
    /// Extracts a real finite numeric array (also parses simple numeric literals
    /// from [`TuneValue::Text`]).
    pub fn as_real_numeric(&self) -> Result<(usize, usize, Vec<f64>), String> {
        match self {
            Self::Numeric { rows, cols, data } => {
                if data.is_empty() || data.len() != rows.saturating_mul(*cols) {
                    return Err("tuned numeric value must be non-empty".into());
                }
                if data.iter().any(|x| !x.is_finite()) {
                    return Err("tuned numeric value must be finite".into());
                }
                Ok((*rows, *cols, data.clone()))
            }
            Self::Complex { .. } => {
                Err("cannot tune a real parameter to a complex value during a run".into())
            }
            Self::Text(s) => parse_numeric_literal(s).ok_or_else(|| {
                format!("'{s}' is not a valid finite numeric literal for live tuning")
            }),
        }
    }
}

/// Formats a finite scalar without `-0`.
pub fn format_tune_scalar(v: f64) -> String {
    if v == 0.0 {
        "0".to_string()
    } else {
        format!("{v}")
    }
}

/// Parses a plain finite real scalar or MATLAB-style bracketed numeric matrix
/// literal (`"2.5"`, `"[1 2 3]"`, `"[1, 2; 3, 4]"`) into column-major `(rows, cols, data)`.
pub fn parse_numeric_literal(text: &str) -> Option<(usize, usize, Vec<f64>)> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let parse_one = |s: &str| -> Option<f64> {
        let s = s.trim();
        let v = match s {
            "pi" => std::f64::consts::PI,
            "-pi" => -std::f64::consts::PI,
            "+pi" => std::f64::consts::PI,
            _ => s.parse::<f64>().ok()?,
        };
        v.is_finite().then_some(v)
    };
    let Some(inner) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        let v = parse_one(t)?;
        return Some((1, 1, vec![v]));
    };
    let mut rows: Vec<Vec<f64>> = Vec::new();
    for raw_row in inner.split(';') {
        let row_str = raw_row.trim();
        if row_str.is_empty() {
            continue;
        }
        let mut vals = Vec::new();
        for tok in row_str.split(|c: char| c.is_whitespace() || c == ',') {
            if tok.is_empty() {
                continue;
            }
            vals.push(parse_one(tok)?);
        }
        if !vals.is_empty() {
            rows.push(vals);
        }
    }
    if rows.is_empty() {
        return None;
    }
    let cols = rows[0].len();
    if cols == 0 || rows.iter().any(|r| r.len() != cols) {
        return None;
    }
    let nrows = rows.len();
    let mut data = Vec::with_capacity(nrows * cols);
    for c in 0..cols {
        for r in &rows {
            data.push(r[c]);
        }
    }
    Some((nrows, cols, data))
}

/// One live parameter tune queued while a model is running.
#[derive(Clone, Debug, PartialEq)]
pub struct Tune {
    /// Full block path in the model (e.g. `"m/Slider Gain"`).
    pub block_path: String,
    /// Parameter name (matched case-insensitively, e.g. `"Gain"`, `"sw"`, `"Value"`).
    pub param: String,
    /// Dialog text to write back to the Diagram after the run.
    pub text: String,
    /// Runtime value to apply to the compiled block.
    pub value: TuneValue,
}

impl Tune {
    /// A scalar numeric live tune.
    pub fn scalar(block_path: impl Into<String>, param: impl Into<String>, value: f64) -> Self {
        Self {
            block_path: block_path.into(),
            param: param.into(),
            text: format_tune_scalar(value),
            value: TuneValue::Numeric {
                rows: 1,
                cols: 1,
                data: vec![value],
            },
        }
    }

    /// A numeric array live tune (column-major `data`) with explicit dialog text.
    pub fn numeric(
        block_path: impl Into<String>,
        param: impl Into<String>,
        rows: usize,
        cols: usize,
        data: Vec<f64>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            block_path: block_path.into(),
            param: param.into(),
            text: text.into(),
            value: TuneValue::Numeric { rows, cols, data },
        }
    }

    /// A text live tune (e.g. Manual Switch `sw` `'0'` / `'1'`).
    pub fn text(
        block_path: impl Into<String>,
        param: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        let text = text.into();
        Self {
            block_path: block_path.into(),
            param: param.into(),
            value: TuneValue::Text(text.clone()),
            text,
        }
    }

    /// Parses a numeric literal when possible, otherwise keeps [`TuneValue::Text`].
    pub fn from_text(
        block_path: impl Into<String>,
        param: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        let text = text.into();
        let value = match parse_numeric_literal(&text) {
            Some((rows, cols, data)) => TuneValue::Numeric { rows, cols, data },
            None => TuneValue::Text(text.clone()),
        };
        Self {
            block_path: block_path.into(),
            param: param.into(),
            text,
            value,
        }
    }
}

/// One active Stateflow state reported by a running Chart block (stage 5 s5c).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveState {
    /// Unique `SfId` of the active state inside its `ChartModel`.
    pub id: u32,
    /// Slash-separated state path inside the chart (e.g. `"On"` or `"Parent/Child"`).
    pub path: String,
}

/// Latest active Stateflow states of one Chart block, read by the desktop
/// Stateflow chart editor (`s5k`) for live active-state highlighting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChartActivity {
    /// Full Simulink block path of the Chart block (e.g. `"m/Chart"`).
    pub chart_path: String,
    /// Active states in top-down (parent-before-child) order.
    pub states: Vec<ActiveState>,
}

const MAX_TUNE_ERRORS: usize = 256;

/// Changes the model name at the front of a block path, or of a key such as
/// `m/Gain:1`.
pub fn rename_path(path: &mut String, old: &str, new: &str) {
    if path
        .strip_prefix(old)
        .is_some_and(|rest| rest.starts_with(['/', ':']))
    {
        path.replace_range(..old.len(), new);
    }
}

/// Shared state of one run.
pub struct Live {
    status: AtomicU8,
    time: AtomicU64,
    /// Set by the viewer: the major-step loop waits while it is set.
    pub pause: AtomicBool,
    /// Set by the viewer: the run ends after the current major step and
    /// keeps what it logged (SimulationCommand 'stop').
    pub stop: AtomicBool,
    /// Set by the viewer: the run fails with "Calculation cancelled".
    pub cancel: AtomicBool,
    /// Set by the desktop worker when it pre-resets flags before publishing
    /// `Live` for a new run, so `bs_run_with` does not clear a Stop/Cancel
    /// raised after publication.
    armed: AtomicBool,
    /// True while the solver thread is actively blocked in `wait_while_paused`.
    in_pause_wait: AtomicBool,
    /// True while `solve::run_live` is active on the engine worker thread.
    in_solver: AtomicBool,
    /// True once `PauseFcn` has been dispatched for the current pause cycle.
    pause_cb_dispatched: AtomicBool,
    /// Set whenever `pending_tunes` is non-empty; checked once per major step.
    has_tunes: AtomicBool,
    pending_tunes: Mutex<Vec<Tune>>,
    /// Last successfully applied `(block_path, param, text)` pairs for write-back.
    applied_tunes: Mutex<Vec<(String, String, String)>>,
    /// Rejected live tune errors (non-tunable parameter or size change).
    tune_errors: Mutex<Vec<String>>,
    capacity: AtomicUsize,
    budget: AtomicUsize,
    traces: Mutex<Vec<Trace>>,
    /// Latest active Stateflow states per Chart block path (stage 5 s5c).
    chart_states: Mutex<Vec<ChartActivity>>,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Live")
            .field("status", &self.status())
            .field("time", &self.time())
            .field("capacity", &self.capacity())
            .finish_non_exhaustive()
    }
}

impl Live {
    /// A Live that keeps the newest `capacity` (at least 1) samples of each
    /// trace in `specs` (a run replaces them with the traces of its model).
    pub fn new(specs: Vec<TraceSpec>, capacity: usize) -> Self {
        Self {
            status: AtomicU8::new(Status::Stopped.code()),
            time: AtomicU64::new(0f64.to_bits()),
            pause: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            armed: AtomicBool::new(false),
            in_pause_wait: AtomicBool::new(false),
            in_solver: AtomicBool::new(false),
            pause_cb_dispatched: AtomicBool::new(false),
            has_tunes: AtomicBool::new(false),
            pending_tunes: Mutex::new(Vec::new()),
            applied_tunes: Mutex::new(Vec::new()),
            tune_errors: Mutex::new(Vec::new()),
            capacity: AtomicUsize::new(capacity.max(1)),
            budget: AtomicUsize::new(DEFAULT_TRACE_BYTES),
            traces: Mutex::new(traces_of(specs)),
            chart_states: Mutex::new(Vec::new()),
        }
    }

    /// Resets per-run flags before publishing this `Live` handle for a new run,
    /// and marks it armed so `bs_run_with` preserves any Stop/Cancel raised
    /// between publication and solver entry.
    pub fn arm_for_start(&self) {
        self.stop.store(false, Ordering::Release);
        self.cancel.store(false, Ordering::Release);
        self.pause.store(false, Ordering::Release);
        self.pause_cb_dispatched.store(false, Ordering::Release);
        self.clear_tunes();
        self.armed.store(true, Ordering::Release);
    }

    /// Consumes the armed mark on run entry.
    pub(crate) fn take_armed(&self) -> bool {
        self.armed.swap(false, Ordering::AcqRel)
    }

    /// Clears the armed mark if a run failed before entering `bs_run_with`.
    pub fn disarm(&self) {
        self.armed.store(false, Ordering::Release);
    }

    /// Clears pending tunes, applied tunes and tune errors at run entry.
    pub(crate) fn clear_tunes(&self) {
        if let Ok(mut pending) = self.pending_tunes.lock() {
            pending.clear();
            self.has_tunes.store(false, Ordering::Release);
        }
        if let Ok(mut applied) = self.applied_tunes.lock() {
            applied.clear();
        }
        if let Ok(mut errs) = self.tune_errors.lock() {
            errs.clear();
        }
    }

    /// Queues a live parameter tune to be applied before the next major step.
    pub fn queue_tune(&self, tune: Tune) {
        if let Ok(mut pending) = self.pending_tunes.lock() {
            pending.push(tune);
            self.has_tunes.store(true, Ordering::Release);
        }
    }

    /// Convenience: queues a live parameter tune from dialog text.
    pub fn tune(
        &self,
        block_path: impl Into<String>,
        param: impl Into<String>,
        text: impl Into<String>,
    ) {
        self.queue_tune(Tune::from_text(block_path, param, text));
    }

    /// Convenience: queues a scalar numeric live parameter tune.
    pub fn tune_scalar(&self, block_path: impl Into<String>, param: impl Into<String>, value: f64) {
        self.queue_tune(Tune::scalar(block_path, param, value));
    }

    /// Fast check (one atomic load) for pending live tunes.
    #[inline]
    pub(crate) fn has_pending_tunes(&self) -> bool {
        self.has_tunes.load(Ordering::Acquire)
    }

    /// Drains all pending live tunes; clears the flag while holding the lock.
    pub(crate) fn drain_tunes(&self) -> Vec<Tune> {
        if !self.has_pending_tunes() {
            return Vec::new();
        }
        let Ok(mut pending) = self.pending_tunes.lock() else {
            return Vec::new();
        };
        let out = std::mem::take(&mut *pending);
        self.has_tunes.store(false, Ordering::Release);
        out
    }

    /// Records the last applied dialog text for `(block_path, param)` for
    /// write-back to the Diagram after the run.
    pub(crate) fn record_applied_tune(&self, block_path: String, param: String, text: String) {
        let Ok(mut applied) = self.applied_tunes.lock() else {
            return;
        };
        if let Some(slot) = applied
            .iter_mut()
            .find(|(bp, p, _)| *bp == block_path && p.eq_ignore_ascii_case(&param))
        {
            slot.2 = text;
        } else {
            applied.push((block_path, param, text));
        }
    }

    /// The model got a new name (Save As): the stored curves, tuned values and
    /// chart states go with it.
    pub fn rename_model(&self, old: &str, new: &str) {
        if let Ok(mut traces) = self.traces.lock() {
            for trace in traces.iter_mut() {
                match &mut trace.id {
                    TraceId::Sink { block_path, .. } | TraceId::Logged { block_path, .. } => {
                        rename_path(block_path, old, new);
                    }
                }
                rename_path(&mut trace.name, old, new);
            }
        }
        if let Ok(mut applied) = self.applied_tunes.lock() {
            for (path, _, _) in applied.iter_mut() {
                rename_path(path, old, new);
            }
        }
        if let Ok(mut charts) = self.chart_states.lock() {
            for chart in charts.iter_mut() {
                rename_path(&mut chart.chart_path, old, new);
            }
        }
    }

    /// Returns a snapshot of the last applied `(block_path, param, text)` tunes
    /// (retained until the next run clears tunes so viewers can reconcile on
    /// run completion).
    pub fn applied_tunes_snapshot(&self) -> Vec<(String, String, String)> {
        self.applied_tunes
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default()
    }

    /// Records a refused live tune error (non-tunable parameter or size change).
    pub(crate) fn record_tune_error(&self, err: String) {
        let Ok(mut errs) = self.tune_errors.lock() else {
            return;
        };
        if errs.len() < MAX_TUNE_ERRORS {
            errs.push(err);
        }
    }

    /// Errors from refused live tunes during the current or last run.
    pub fn tune_errors(&self) -> Vec<String> {
        self.tune_errors
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default()
    }

    /// Drains refused live tune errors (for a viewer showing status messages).
    pub fn take_tune_errors(&self) -> Vec<String> {
        self.tune_errors
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }

    /// Start of a run: the traces of the compiled model (emptied), time
    /// `start`, status initializing. The stop and cancel flags were cleared
    /// by the caller when the run began advertising initializing, so a
    /// request raised while it initializes is not discarded here; `pause`
    /// stays, so a viewer can start a run paused.
    pub(crate) fn begin(&self, specs: Vec<TraceSpec>, start: f64) {
        if let Ok(mut traces) = self.traces.lock() {
            *traces = traces_of(specs);
        }
        if let Ok(mut charts) = self.chart_states.lock() {
            charts.clear();
        }
        self.time.store(start.to_bits(), Ordering::Release);
        self.set_status(Status::Initializing);
    }

    /// True when the viewer asked the run to stop.
    pub(crate) fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub fn status(&self) -> Status {
        let s = Status::from_code(self.status.load(Ordering::Acquire));
        if s == Status::Running && self.pause.load(Ordering::Relaxed) {
            Status::Paused
        } else {
            s
        }
    }

    pub fn set_status(&self, s: Status) {
        self.status.store(s.code(), Ordering::Release);
    }

    /// Simulation time of the last major step.
    pub fn time(&self) -> f64 {
        f64::from_bits(self.time.load(Ordering::Acquire))
    }

    /// What each trace shows.
    pub fn specs(&self) -> Vec<TraceSpec> {
        self.traces
            .lock()
            .map(|t| {
                t.iter()
                    .map(|tr| TraceSpec {
                        id: tr.id.clone(),
                        name: tr.name.clone(),
                        kind: tr.kind.clone(),
                        block: tr.block,
                        port: tr.port,
                        display_node: tr.display_node,
                        held: tr.held,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Index of the trace named `name`.
    pub fn trace_index(&self, name: &str) -> Option<usize> {
        self.traces.lock().ok()?.iter().position(|t| t.name == name)
    }

    /// Index of the trace with typed identity `id`.
    pub fn trace_index_by_id(&self, id: &TraceId) -> Option<usize> {
        self.traces.lock().ok()?.iter().position(|t| &t.id == id)
    }

    /// Total retained sample bytes across all traces in this `Live`.
    pub fn retained_bytes(&self) -> usize {
        self.traces
            .lock()
            .map(|t| t.iter().map(bytes_of).sum())
            .unwrap_or(0)
    }

    /// Trims oldest samples (or clears all samples when `max_bytes == 0`) so
    /// this `Live` holds at most `max_bytes` of trace data.
    pub fn trim_traces_to(&self, max_bytes: usize) {
        let Ok(mut traces) = self.traces.lock() else {
            return;
        };
        if max_bytes == 0 {
            for tr in traces.iter_mut() {
                tr.t.clear();
                tr.t.shrink_to_fit();
                tr.values.clear();
                tr.values.shrink_to_fit();
            }
            return;
        }
        trim_traces_vec(&mut traces, max_bytes);
    }

    /// Decimates at most `max_channels` channels of the trace matching `id`
    /// directly under the producer lock without cloning the full ring buffer.
    pub fn decimate_trace_by_id(
        &self,
        id: &TraceId,
        max_channels: usize,
        max_points: usize,
    ) -> Option<DecimatedTrace> {
        let traces = self.traces.lock().ok()?;
        let tr = traces.iter().find(|t| &t.id == id)?;
        Some(decimate_trace_ref(tr, max_channels, max_points))
    }

    /// Decimates at most `max_channels` channels of the first trace matching
    /// display `name` directly under the producer lock.
    pub fn decimate_trace_by_name(
        &self,
        name: &str,
        max_channels: usize,
        max_points: usize,
    ) -> Option<DecimatedTrace> {
        let traces = self.traces.lock().ok()?;
        let tr = traces.iter().find(|t| t.name == name)?;
        Some(decimate_trace_ref(tr, max_channels, max_points))
    }

    /// The newest sample of the trace matching `id`: `(t, values)`.
    pub fn latest_by_id(&self, id: &TraceId) -> Option<(f64, Vec<f64>)> {
        let traces = self.traces.lock().ok()?;
        let tr = traces.iter().find(|t| &t.id == id)?;
        latest_of(tr)
    }

    /// Decimates paired XY traces identified by `x_id` and `y_id` directly
    /// under the producer lock without cloning either ring buffer.
    pub fn decimate_xy_by_ids(
        &self,
        x_id: &TraceId,
        y_id: &TraceId,
        max_points: usize,
    ) -> Vec<[f64; 2]> {
        let Ok(traces) = self.traces.lock() else {
            return Vec::new();
        };
        let Some(tx) = traces.iter().find(|t| &t.id == x_id) else {
            return Vec::new();
        };
        let Some(ty) = traces.iter().find(|t| &t.id == y_id) else {
            return Vec::new();
        };
        decimate_xy_deques(&tx.values, tx.width, &ty.values, ty.width, max_points)
    }

    /// Newest samples kept per trace.
    pub fn capacity(&self) -> usize {
        self.capacity.load(Ordering::Relaxed)
    }

    /// Keeps the newest `n` (at least 1) samples per trace from the next
    /// sample on.
    pub fn set_capacity(&self, n: usize) {
        self.capacity.store(n.max(1), Ordering::Relaxed);
    }

    /// Retained bytes of the traces (samples x width, across traces).
    pub fn trace_budget(&self) -> usize {
        self.budget.load(Ordering::Relaxed)
    }

    /// Bounds the retained trace bytes (at least one sample's worth) from
    /// the next sample on; the oldest samples are dropped beyond it.
    pub fn set_trace_budget(&self, n: usize) {
        self.budget
            .store(n.max(std::mem::size_of::<f64>()), Ordering::Relaxed);
    }

    /// A copy of every trace (for a viewer frame).
    pub fn snapshot(&self) -> Vec<Trace> {
        self.traces.lock().map(|t| t.clone()).unwrap_or_default()
    }

    /// The newest sample of trace `i`: (t, values).
    pub fn latest(&self, i: usize) -> Option<(f64, Vec<f64>)> {
        let traces = self.traces.lock().ok()?;
        let tr = traces.get(i)?;
        latest_of(tr)
    }

    /// One major step: time `t`, `value(block, port)` the signal of a normal
    /// trace, and `displayed(node)` the actual hit time and displayed value of
    /// a Display block (so Display traces follow SampleTime and Decimation).
    pub(crate) fn push<'a>(
        &self,
        t: f64,
        value: impl Fn(usize, usize) -> Option<&'a [f64]>,
        displayed: impl Fn(usize) -> Option<(Option<f64>, &'a [f64])>,
    ) {
        self.time.store(t.to_bits(), Ordering::Release);
        let capacity = self.capacity();
        let budget = self.trace_budget();
        let Ok(mut traces) = self.traces.lock() else {
            return;
        };
        for tr in traces.iter_mut() {
            let (sample_t, data) = if let Some(disp_node) = tr.display_node {
                let Some((Some(hit_t), shown)) = displayed(disp_node) else {
                    continue;
                };
                if shown.is_empty() || tr.t.back() == Some(&hit_t) {
                    continue;
                }
                (hit_t, shown)
            } else {
                let Some(data) = value(tr.block, tr.port) else {
                    continue;
                };
                (t, data)
            };
            if tr.t.is_empty() {
                tr.width = data.len();
            }
            if data.len() != tr.width {
                continue;
            }
            while tr.t.len() >= capacity {
                tr.t.pop_front();
                tr.values.drain(..tr.width);
            }
            tr.t.push_back(sample_t);
            tr.values.extend(data.iter().copied());
        }
        // Byte budget across the traces: a wide signal fills its capacity
        // long before 20 000 samples, so drop the oldest sample of the
        // fullest trace until the retained bytes fit.
        trim_traces_vec(&mut traces, budget);
    }

    /// Replaces the stored active Stateflow states for `chart_path`.
    pub fn set_chart_active_states(&self, chart_path: impl Into<String>, states: Vec<ActiveState>) {
        let Ok(mut charts) = self.chart_states.lock() else {
            return;
        };
        let chart_path = chart_path.into();
        if let Some(entry) = charts.iter_mut().find(|c| c.chart_path == chart_path) {
            entry.states = states;
        } else {
            charts.push(ChartActivity { chart_path, states });
        }
    }

    /// Updates active Stateflow states for all charts present in `iter`
    /// under a single lock acquisition (called once per major step when `Live`
    /// is attached; skips locking when no Chart blocks exist).
    pub(crate) fn push_chart_states<'a>(
        &self,
        iter: impl IntoIterator<Item = (&'a str, &'a [ActiveState])>,
    ) {
        let mut iter = iter.into_iter().peekable();
        if iter.peek().is_none() {
            return;
        }
        let Ok(mut charts) = self.chart_states.lock() else {
            return;
        };
        for (path, states) in iter {
            if let Some(entry) = charts.iter_mut().find(|c| c.chart_path == path) {
                entry.states.clear();
                entry.states.extend_from_slice(states);
            } else {
                charts.push(ChartActivity {
                    chart_path: path.to_string(),
                    states: states.to_vec(),
                });
            }
        }
    }

    /// Clears all stored Stateflow active-state snapshots.
    pub fn clear_chart_states(&self) {
        if let Ok(mut charts) = self.chart_states.lock() {
            charts.clear();
        }
    }

    /// Returns the currently active Stateflow states (`id` and slash-separated
    /// `path`) for the Chart block at `chart_path`, in top-down order.
    pub fn active_chart_states(&self, chart_path: &str) -> Vec<ActiveState> {
        self.chart_states
            .lock()
            .ok()
            .and_then(|charts| {
                charts
                    .iter()
                    .find(|c| c.chart_path == chart_path)
                    .map(|c| c.states.clone())
            })
            .unwrap_or_default()
    }

    /// Returns the currently active Stateflow state IDs (`SfId`) for `chart_path`.
    pub fn active_chart_state_ids(&self, chart_path: &str) -> Vec<u32> {
        self.chart_states
            .lock()
            .ok()
            .and_then(|charts| {
                charts
                    .iter()
                    .find(|c| c.chart_path == chart_path)
                    .map(|c| c.states.iter().map(|s| s.id).collect())
            })
            .unwrap_or_default()
    }

    /// Returns the currently active Stateflow state paths for `chart_path`.
    pub fn active_chart_state_paths(&self, chart_path: &str) -> Vec<String> {
        self.chart_states
            .lock()
            .ok()
            .and_then(|charts| {
                charts
                    .iter()
                    .find(|c| c.chart_path == chart_path)
                    .map(|c| c.states.iter().map(|s| s.path.clone()).collect())
            })
            .unwrap_or_default()
    }

    /// Returns a snapshot of active states across every Chart block in the run.
    pub fn all_chart_states(&self) -> Vec<ChartActivity> {
        self.chart_states
            .lock()
            .map(|charts| charts.clone())
            .unwrap_or_default()
    }

    /// True while the solver thread is blocked inside [`Self::wait_while_paused_with`].
    pub fn is_paused_at_step(&self) -> bool {
        self.in_pause_wait.load(Ordering::Acquire)
    }

    pub(crate) fn set_in_solver(&self, active: bool) {
        self.in_solver.store(active, Ordering::Release);
    }

    pub(crate) fn is_in_solver(&self) -> bool {
        self.in_solver.load(Ordering::Acquire)
    }

    pub(crate) fn begin_pause_callback(&self) -> bool {
        !self.pause_cb_dispatched.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn end_pause_callback(&self) -> bool {
        self.pause_cb_dispatched.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn clear_pause_callback(&self) {
        self.pause_cb_dispatched.store(false, Ordering::Release);
    }

    /// Waits while paused (10 ms sleeps), invoking `on_transition` on the
    /// solver thread when entering pause (`PauseFcn`) and when resuming from
    /// pause (`ContinueFcn`, skipped when exiting due to stop or cancel).
    pub(crate) fn wait_while_paused_with<F>(
        &self,
        cancel: &AtomicBool,
        mut on_transition: F,
    ) -> Result<(), String>
    where
        F: FnMut(PauseTransition) -> Result<(), String>,
    {
        if !self.pause.load(Ordering::Acquire) {
            return Ok(());
        }
        if self.begin_pause_callback()
            && let Err(err) = on_transition(PauseTransition::Paused)
        {
            self.clear_pause_callback();
            return Err(err);
        }
        if self.pause.load(Ordering::Acquire)
            && !cancel.load(Ordering::Relaxed)
            && !self.cancel.load(Ordering::Relaxed)
            && !self.stop.load(Ordering::Relaxed)
        {
            self.in_pause_wait.store(true, Ordering::Release);
            while self.pause.load(Ordering::Acquire)
                && !cancel.load(Ordering::Relaxed)
                && !self.cancel.load(Ordering::Relaxed)
                && !self.stop.load(Ordering::Relaxed)
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            self.in_pause_wait.store(false, Ordering::Release);
        }
        let interrupted = cancel.load(Ordering::Relaxed)
            || self.cancel.load(Ordering::Relaxed)
            || self.stop.load(Ordering::Relaxed);
        if interrupted {
            self.clear_pause_callback();
            return Ok(());
        }
        if self.end_pause_callback() {
            on_transition(PauseTransition::Continued)?;
        }
        Ok(())
    }
}

fn latest_of(tr: &Trace) -> Option<(f64, Vec<f64>)> {
    let t = *tr.t.back()?;
    let w = tr.width;
    let n = tr.values.len();
    Some((t, tr.values.range(n.saturating_sub(w)..).copied().collect()))
}

fn decimate_trace_ref(tr: &Trace, max_channels: usize, max_points: usize) -> DecimatedTrace {
    let cap = tr.width.min(max_channels);
    let mut channels = Vec::with_capacity(cap);
    for elem in 0..cap {
        channels.push(decimate_deque_element(
            &tr.t, &tr.values, tr.width, elem, max_points,
        ));
    }
    DecimatedTrace {
        id: tr.id.clone(),
        name: tr.name.clone(),
        kind: tr.kind.clone(),
        held: tr.held,
        total_width: tr.width,
        sample_count: tr.t.len(),
        first_t: tr.t.front().copied(),
        last_t: tr.t.back().copied(),
        channels,
    }
}

fn trim_traces_vec(traces: &mut [Trace], budget: usize) {
    while traces.iter().map(bytes_of).sum::<usize>() > budget {
        let Some(i) = traces
            .iter()
            .enumerate()
            .max_by_key(|(.., tr)| bytes_of(tr))
            .map(|(i, ..)| i)
        else {
            break;
        };
        let tr = &mut traces[i];
        if tr.t.pop_front().is_none() {
            tr.values.clear();
            break;
        }
        tr.values.drain(..tr.width.min(tr.values.len()));
    }
}

/// The Live of each model (by name) that has one, and the values its
/// Display blocks showed at the end of the last run; in the engine's
/// Registry.
#[derive(Clone, Debug)]
pub struct Models {
    list: Vec<(String, Arc<Live>)>,
    /// (model, Display block path, shown value) of the last run.
    displayed: Vec<(String, String, Vec<f64>)>,
    /// Combined retained trace byte budget across all loaded models.
    total_budget: usize,
}

impl Default for Models {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            displayed: Vec::new(),
            total_budget: DEFAULT_MODELS_TRACE_BYTES,
        }
    }
}

impl Models {
    /// The Live of model `name`, if one was attached.
    pub fn get(&self, name: &str) -> Option<Arc<Live>> {
        self.list
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, l)| l.clone())
    }

    /// Combined retained trace byte budget across all loaded models.
    pub fn total_trace_budget(&self) -> usize {
        self.total_budget
    }

    /// Sets the combined retained trace byte budget across all loaded models
    /// and immediately trims older/inactive models to stay within it.
    pub fn set_total_trace_budget(&mut self, bytes: usize) {
        self.total_budget = bytes.max(std::mem::size_of::<f64>());
        for (_, live) in &self.list {
            if live.trace_budget() > self.total_budget {
                live.set_trace_budget(self.total_budget);
            }
        }
        self.enforce_budget(None);
    }

    /// Total retained trace bytes across every model in this registry.
    pub fn total_retained_bytes(&self) -> usize {
        self.list.iter().map(|(_, l)| l.retained_bytes()).sum()
    }

    /// Trims retained trace memory across models so the combined total fits
    /// within [`Self::total_trace_budget`], evicting inactive/stopped models
    /// before trimming `active_model`.
    pub fn enforce_budget(&self, active_model: Option<&str>) {
        let mut total = self.total_retained_bytes();
        if total <= self.total_budget {
            return;
        }
        // Evict stopped inactive models first (oldest entry in `list` first).
        for (name, live) in &self.list {
            if total <= self.total_budget {
                return;
            }
            if active_model == Some(name.as_str()) || live.status() != Status::Stopped {
                continue;
            }
            let held = live.retained_bytes();
            if held == 0 {
                continue;
            }
            let excess = total - self.total_budget;
            let keep = held.saturating_sub(excess);
            live.trim_traces_to(keep);
            let after = live.retained_bytes();
            total = total.saturating_sub(held.saturating_sub(after));
        }
        if total <= self.total_budget {
            return;
        }
        // If still over budget, trim the active model to fit.
        if let Some(active) = active_model
            && let Some((_, live)) = self.list.iter().find(|(n, _)| n == active)
        {
            let held = live.retained_bytes();
            let excess = total.saturating_sub(self.total_budget);
            live.trim_traces_to(held.saturating_sub(excess));
        }
    }

    /// The Live of model `name`, made (default capacity) on first use.
    pub fn attach(&mut self, name: &str) -> Arc<Live> {
        if let Some(l) = self.get(name) {
            return l;
        }
        let live = Arc::new(Live::new(Vec::new(), DEFAULT_CAPACITY));
        live.set_trace_budget(self.total_budget);
        self.list.push((name.to_string(), live.clone()));
        self.enforce_budget(Some(name));
        live
    }

    /// Forgets the Live and the Display values of model `name` (holders
    /// keep their `Arc`).
    pub fn detach(&mut self, name: &str) {
        self.list.retain(|(n, _)| n != name);
        self.displayed.retain(|(n, ..)| n != name);
    }

    /// Replaces the Display values of model `name` (after a run).
    pub fn set_displayed(&mut self, name: &str, values: Vec<(String, Vec<f64>)>) {
        self.displayed.retain(|(n, ..)| n != name);
        self.displayed.extend(
            values
                .into_iter()
                .map(|(path, v)| (name.to_string(), path, v)),
        );
    }

    /// True when any Display values are stored for model `name`.
    pub fn has_displayed(&self, name: &str) -> bool {
        !self.displayed.is_empty() && self.displayed.iter().any(|(n, ..)| n == name)
    }

    /// Clears stored Display values for model `name`.
    pub fn clear_displayed(&mut self, name: &str) {
        self.displayed.retain(|(n, ..)| n != name);
    }

    /// The value the Display block at `path` showed at the end of the last
    /// run of model `name`.
    pub fn displayed(&self, name: &str, path: &str) -> Option<&[f64]> {
        self.displayed
            .iter()
            .find(|(n, p, _)| n == name && p == path)
            .map(|(.., v)| &v[..])
    }
}

/// The traces of a compiled model: one per input of each Scope (also
/// Floating), Display and XY Graph block that is fed by a block output, then
/// one per logged signal (`logged`: the path of the block it leaves, its
/// 0-based output there, and the (block, output) that carries it).
pub fn trace_specs<'a>(
    model: &super::compile::Compiled,
    diagram: &super::diagram::Diagram,
    logged: impl Iterator<Item = (&'a str, usize, (usize, usize))>,
) -> Vec<TraceSpec> {
    let blocks = &model.flat.as_ref().unwrap_or(diagram).blocks;
    let n = model.nodes.len();
    let held = held_signals(&model.nodes);
    let mut specs = Vec::new();
    for (i, node) in model.nodes.iter().enumerate() {
        let Some(rec) = blocks.get(i) else { continue };
        let kind = match (rec.block_type.as_str(), rec.mask_type.as_str()) {
            ("Scope" | "Display", "") => rec.block_type.clone(),
            ("XYGraph", _) => "XY Graph".to_string(),
            _ => continue,
        };
        for (k, &(block, port)) in node.inputs.iter().enumerate() {
            if block >= n {
                continue;
            }
            let name = if k == 0 {
                node.path.clone()
            } else {
                format!("{}:{}", node.path, k + 1)
            };
            specs.push(TraceSpec {
                id: TraceId::Sink {
                    block_path: node.path.clone(),
                    input_port: k,
                },
                name,
                kind: kind.clone(),
                block,
                port,
                display_node: (kind == "Display").then_some(i),
                held: held[block],
            });
        }
    }
    for (path, output, (block, port)) in logged {
        specs.push(TraceSpec {
            id: TraceId::Logged {
                block_path: path.to_string(),
                output_port: output,
            },
            name: format!("{path}:{}", output + 1),
            kind: "Logged".to_string(),
            block,
            port,
            display_node: None,
            held: held.get(block).is_some_and(|held| *held),
        });
    }
    specs
}

/// For each block whether its outputs keep their value between two samples:
/// it has a discrete sample time, or it runs in every major step but takes
/// its values from such blocks only (discrete rates that do not fit into one
/// another).
fn held_signals(nodes: &[Node]) -> Vec<bool> {
    let mut held: Vec<bool> = nodes
        .iter()
        .map(|node| matches!(node.rate, SampleTime::Discrete { .. }))
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for (i, node) in nodes.iter().enumerate() {
            if held[i] || node.rate != SampleTime::FixedInMinorStep {
                continue;
            }
            let mut varying = node
                .inputs
                .iter()
                .map(|&(source, _)| source)
                .filter(|&s| s < nodes.len() && nodes[s].rate != SampleTime::Constant)
                .peekable();
            if varying.peek().is_some() && varying.all(|s| held[s]) {
                held[i] = true;
                changed = true;
            }
        }
    }
    held
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_chart_active_states_hook_tracks_ids_and_paths_per_chart() {
        let live = Live::new(Vec::new(), 16);
        assert!(live.active_chart_states("m/Chart").is_empty());
        assert!(live.all_chart_states().is_empty());

        let step1 = [
            ActiveState {
                id: 2,
                path: "Running".into(),
            },
            ActiveState {
                id: 3,
                path: "Running/Slow".into(),
            },
        ];
        let other = [ActiveState {
            id: 10,
            path: "Idle".into(),
        }];
        live.push_chart_states([("m/Chart", &step1[..]), ("m/Sub/Chart2", &other[..])]);

        assert_eq!(live.active_chart_state_ids("m/Chart"), vec![2, 3]);
        assert_eq!(
            live.active_chart_state_paths("m/Chart"),
            vec!["Running".to_string(), "Running/Slow".to_string()]
        );
        assert_eq!(live.active_chart_states("m/Chart"), step1);
        assert_eq!(live.active_chart_state_ids("m/Sub/Chart2"), vec![10]);
        assert_eq!(live.all_chart_states().len(), 2);

        // Subsequent step updates in place without duplicating chart entries.
        let step2 = [
            ActiveState {
                id: 2,
                path: "Running".into(),
            },
            ActiveState {
                id: 4,
                path: "Running/Fast".into(),
            },
        ];
        live.push_chart_states([("m/Chart", &step2[..])]);
        assert_eq!(live.active_chart_state_ids("m/Chart"), vec![2, 4]);
        assert_eq!(
            live.active_chart_state_paths("m/Chart"),
            vec!["Running".to_string(), "Running/Fast".to_string()]
        );
        assert_eq!(live.all_chart_states().len(), 2);

        // Starting a new run clears stale active-state highlights.
        live.begin(Vec::new(), 0.0);
        assert!(live.active_chart_states("m/Chart").is_empty());
        assert!(live.all_chart_states().is_empty());
    }
}
