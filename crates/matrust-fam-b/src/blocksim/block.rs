//! The runtime interface of a block: the documented S-function callback
//! model (ports, sample time, dimensions, states, outputs, update,
//! derivatives). The solver loop (`solve.rs`) owns the signal values and the
//! state vectors and hands each block its slices through a [`Ctx`].
use super::signal::{DType, Dims, Signal};

pub type R<T> = Result<T, String>;

/// When a block runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SampleTime {
    /// [0, 0]: every major and minor step.
    Continuous,
    /// [0, 1]: every major step; the output holds through minor steps.
    FixedInMinorStep,
    /// Hits at `offset + k * period`, k = 0, 1, ...
    Discrete { period: f64, offset: f64 },
    /// -1: taken from the blocks that drive this one.
    Inherited,
    /// inf: once, at the start.
    Constant,
}

impl SampleTime {
    /// The sample time of an evaluated `SampleTime` dialog value: -1, 0, inf,
    /// a period, or [period, offset] ([0, 1] is fixed in minor step).
    pub fn from_param(v: &[f64]) -> R<SampleTime> {
        let (period, offset) = match v {
            [p] => (*p, 0.),
            [p, o] => (*p, *o),
            _ => return Err("the sample time must be a scalar or [period, offset]".into()),
        };
        if period == -1. && (offset == 0. || offset == -1.) {
            return Ok(SampleTime::Inherited);
        }
        if period == f64::INFINITY && offset == 0. {
            return Ok(SampleTime::Constant);
        }
        if period == 0. && offset == 0. {
            return Ok(SampleTime::Continuous);
        }
        if period == 0. && offset == 1. {
            return Ok(SampleTime::FixedInMinorStep);
        }
        if period.is_finite() && period > 0. && offset >= 0. && offset < period {
            return Ok(SampleTime::Discrete { period, offset });
        }
        Err(format!(
            "invalid sample time [{period}, {offset}]: use -1 (inherited), 0 (continuous), inf (constant), a positive period, or [period, offset] with 0 <= offset < period"
        ))
    }
}

/// `x / h` when it is a whole number of steps (to a relative 1e-8), as the
/// sample times, pulse periods and delays of a fixed-step run must be.
pub fn whole_steps(x: f64, h: f64) -> Option<i64> {
    let r = x / h;
    let k = r.round();
    (r.is_finite() && k.abs() < 9e15 && (r - k).abs() <= 1e-8 * r.abs().max(1.)).then_some(k as i64)
}

/// True once time `t` has reached `at`, with a few ulps of slack so a step
/// time computed as n * h reaches a threshold written as a decimal.
pub fn reached(t: f64, at: f64) -> bool {
    t >= at - 1e-12 * at.abs().max(t.abs())
}

/// Which zero crossings a variable-step run locates (the model's
/// ZeroCrossControl setting).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZcControl {
    /// 'DisableAll': none; blocks take their modes from the current input.
    Off,
    /// 'UseLocalSettings': each block's own ZeroCross parameter.
    Local,
    /// 'EnableAll': every block that has zero crossings.
    All,
}

impl ZcControl {
    /// Whether a block whose ZeroCross parameter is `local` has its zero
    /// crossings located.
    pub fn applies(self, local: bool) -> bool {
        match self {
            ZcControl::Off => false,
            ZcControl::Local => local,
            ZcControl::All => true,
        }
    }
}

/// True when a block with zero-crossing modes chooses its modes in this
/// call: always in a major step, and in minor steps too when its crossings
/// are not located (`latched` false). A latched mode holds through the minor
/// steps and changes only at a major step, which the solver places at each
/// located crossing.
pub fn choose_modes(c: &Ctx, latched: bool) -> bool {
    c.major || !latched
}

/// The ports of a block: one flag per input (true when an output depends on
/// that input within the same step: direct feedthrough) and the number of
/// outputs. An Integrator state port counts as one more output, after the
/// ordinary ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ports {
    pub inputs: Vec<bool>,
    pub outputs: usize,
    /// How many of the outputs, counted from the last, depend on the states
    /// and the time only (a state port). They are written by
    /// [`SimBlock::state_outputs`] before any block's outputs, so a loop that
    /// closes through one of them is not algebraic.
    pub state_outputs: usize,
}

impl Ports {
    pub fn new(inputs: &[bool], outputs: usize) -> Self {
        Self {
            inputs: inputs.to_vec(),
            outputs,
            state_outputs: 0,
        }
    }
    /// The last `n` outputs are state-only outputs.
    pub fn with_state_outputs(mut self, n: usize) -> Self {
        self.state_outputs = n.min(self.outputs);
        self
    }
    /// A block without inputs.
    pub fn source() -> Self {
        Self::new(&[], 1)
    }
    /// One feedthrough input and one output.
    pub fn through() -> Self {
        Self::new(&[true], 1)
    }
    /// `n` inputs and no output.
    pub fn sink(n: usize) -> Self {
        Self::new(&vec![true; n], 0)
    }
}

/// What a block learns about the run before the first step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunInfo {
    pub start: f64,
    pub stop: f64,
    /// The step size of a fixed-step run.
    pub fixed_step: Option<f64>,
    /// Upper bound on the values one sink may log.
    pub max_log_values: usize,
}

/// One block's view of the simulation during a callback.
pub struct Ctx<'a> {
    /// Simulation time.
    pub t: f64,
    /// True in a major step, false while the solver evaluates derivatives.
    pub major: bool,
    /// The block's continuous states.
    pub xc: &'a [f64],
    /// The block's discrete states (written in `update`).
    pub xd: &'a mut [f64],
    /// Output signals of every block (and of the ground entry).
    store: &'a [Vec<Signal>],
    /// (block, output) feeding each input.
    ins: &'a [(usize, usize)],
    /// The block's own outputs (empty outside `outputs`).
    outs: &'a mut [Signal],
    /// The block's continuous states for writing (in `update` only).
    reset: Option<&'a mut [f64]>,
}

impl<'a> Ctx<'a> {
    pub fn new(
        t: f64,
        major: bool,
        xc: &'a [f64],
        xd: &'a mut [f64],
        store: &'a [Vec<Signal>],
        ins: &'a [(usize, usize)],
        outs: &'a mut [Signal],
    ) -> Self {
        Self {
            t,
            major,
            xc,
            xd,
            store,
            ins,
            outs,
            reset: None,
        }
    }
    /// The same context with the block's continuous states open for
    /// writing (the solver passes them to `update`).
    pub fn with_reset(mut self, xc: &'a mut [f64]) -> Self {
        self.reset = Some(xc);
        self
    }
    /// Values of input `i` (0-based), column-major. An input without direct
    /// feedthrough must not be read in `outputs`.
    pub fn u(&self, i: usize) -> &'a [f64] {
        self.ins
            .get(i)
            .and_then(|&(b, p)| self.store.get(b)?.get(p))
            .map_or(&[], |s| s.data.as_slice())
    }
    /// Imaginary parts of input `i`: empty when the input is real
    /// (stage 2 q4).
    pub fn u_im(&self, i: usize) -> &'a [f64] {
        self.ins
            .get(i)
            .and_then(|&(b, p)| self.store.get(b)?.get(p))
            .map_or(&[], |s| s.im.as_slice())
    }
    /// Real and imaginary parts of output `i`; the imaginary part is empty
    /// when the output is real.
    pub fn y_parts(&mut self, i: usize) -> (&mut [f64], &mut [f64]) {
        match self.outs.get_mut(i) {
            Some(s) => (s.data.as_mut_slice(), s.im.as_mut_slice()),
            None => (&mut [], &mut []),
        }
    }
    /// Values of output `i` (0-based), column-major.
    pub fn y(&mut self, i: usize) -> &mut [f64] {
        match self.outs.get_mut(i) {
            Some(s) => s.data.as_mut_slice(),
            None => &mut [],
        }
    }
    /// The block's continuous states for writing: a reset. Only `update`
    /// (a major step) may change them, and the solver continues from the
    /// new values; in every other callback this is empty. `xc` keeps the
    /// values from before the reset.
    /// The same context with continuous states `xc` in place of the
    /// block's own (outputs of a conditional subsystem at a reset).
    pub fn with_xc<'b>(&'b mut self, xc: &'b [f64]) -> Ctx<'b> {
        Ctx {
            t: self.t,
            major: self.major,
            xc,
            xd: &mut *self.xd,
            store: self.store,
            ins: self.ins,
            outs: &mut *self.outs,
            reset: None,
        }
    }

    pub fn xc_reset(&mut self) -> &mut [f64] {
        match &mut self.reset {
            Some(x) => x,
            None => &mut [],
        }
    }
}

/// How a To Workspace block saves its data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    Array,
    Structure,
    StructureWithTime,
    Timeseries,
}

/// Which sink logged.
#[derive(Clone, Debug, PartialEq)]
pub enum SinkKind {
    /// A root Outport with its port number (from 1).
    Outport { port: usize },
    ToWorkspace {
        variable: String,
        format: LogFormat,
        /// Matrix samples are stacked along the first dimension instead of
        /// the third.
        stack_rows: bool,
    },
    /// A `To File` sink (stage 4 s4f).
    ToFile {
        filename: String,
        matrix_name: String,
        timeseries: bool,
    },
}

/// The samples a sink collected: sample k is `data[k * n .. (k + 1) * n]`
/// with n = `dims.len()`, taken at `time[k]`.
#[derive(Clone, Debug, PartialEq)]
pub struct SinkLog {
    pub kind: SinkKind,
    pub dims: Dims,
    pub time: Vec<f64>,
    pub data: Vec<f64>,
    /// Data type of the logged signal (set by the solver from the sink's
    /// input; blocks leave the default double).
    pub dtype: DType,
    /// Imaginary parts of the samples, laid out as `data`; empty for a
    /// real signal (stage 2 q4).
    pub im: Vec<f64>,
}

/// A block of a compiled model.
pub trait SimBlock {
    /// Inputs (with their direct-feedthrough flags) and outputs.
    fn ports(&self) -> Ports;
    /// The sample time the dialog asks for.
    fn sample_time(&self) -> SampleTime;
    /// The output dimensions for these input dimensions. Called until the
    /// dimensions of the whole model settle; the last call has the final
    /// inputs, so the block may keep what it needs (widths, expansions).
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>>;
    /// The data type of each output for these input types (stage 2 e2).
    /// None: the engine's rule from the block's 'OutDataTypeStr' (or the
    /// inputs combined as MATLAB combines classes).
    fn out_types(&self, _inputs: &[DType]) -> Option<R<Vec<DType>>> {
        None
    }
    /// Which outputs are complex for these input complexities (stage 2
    /// q4). None: the block takes real signals only (the model refuses a
    /// complex input) and its outputs are real.
    fn out_complex(&self, _inputs: &[bool]) -> Option<R<Vec<bool>>> {
        None
    }
    /// Number of continuous states (known after `dims`).
    fn n_cstates(&self) -> usize {
        0
    }
    /// Per-state absolute tolerances for a variable-step solver: None inherits
    /// the model's AbsTol; otherwise a scalar (length 1, applied to every
    /// continuous state of this block) or one positive value per state.
    fn abs_tol(&self) -> Option<&[f64]> {
        None
    }
    /// Number of discrete states (known after `dims`).
    fn n_dstates(&self) -> usize {
        0
    }
    /// Number of zero-crossing signals (known after `dims` and
    /// `locate_zero_crossings`; 0 while they are not located).
    fn n_zc(&self) -> usize {
        0
    }
    /// Direction of zero-crossing signal `i`: +1 only rising, -1 only
    /// falling, 0 both.
    fn zc_direction(&self, _i: usize) -> i8 {
        0
    }
    /// Called before `start` in a variable-step run. A block with zero
    /// crossings that `control` enables latches its modes at major steps
    /// (see [`choose_modes`]) and reports its signals through `n_zc` and
    /// `zero_crossings`; otherwise it takes its modes from the current input.
    /// Fixed-step runs do not call this (no crossing is located there).
    fn locate_zero_crossings(&mut self, _control: ZcControl) {}
    /// The first time after `after` (strictly later) at which the output
    /// changes by itself (a Step time, a pulse edge): the variable-step
    /// solver ends a step exactly there. None: no such time.
    fn time_hits(&self, _after: f64) -> Option<f64> {
        None
    }
    /// Called once by compile after every sample time is resolved (an
    /// inherited -1 included): `own` is the block's resolved rate, `inputs`
    /// the resolved rate of each input's source (Constant when unconnected).
    fn set_resolved_sample_time(&mut self, _own: SampleTime, _inputs: &[SampleTime]) {}
    /// Checks the block against the run settings before the first step.
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        Ok(())
    }
    /// Sets the initial states.
    fn init(&mut self, _xc: &mut [f64], _xd: &mut [f64]) {}
    /// Writes the state-only outputs (`Ports::state_outputs`) from the time
    /// and the states; no input may be read. Runs before the outputs of any
    /// block in the same step.
    fn state_outputs(&mut self, _c: &mut Ctx) -> R<()> {
        Ok(())
    }
    /// Computes the outputs from the time, the states and the feedthrough
    /// inputs.
    fn outputs(&mut self, c: &mut Ctx) -> R<()>;
    /// True once the block asks the run to stop after the current major
    /// step (Stop Simulation).
    fn stop_requested(&self) -> bool {
        false
    }
    /// Advances the discrete states, logs, and may reset continuous states
    /// (`Ctx::xc_reset`); major steps with a sample hit only, after every
    /// block's outputs.
    fn update(&mut self, _c: &mut Ctx) -> R<()> {
        Ok(())
    }
    /// Derivatives of the continuous states.
    fn derivatives(&mut self, _c: &mut Ctx, _dx: &mut [f64]) -> R<()> {
        Ok(())
    }
    /// Values of the zero-crossing signals.
    fn zero_crossings(&mut self, _c: &mut Ctx, _z: &mut [f64]) -> R<()> {
        Ok(())
    }
    /// The data a sink collected; taken once, after the run.
    fn take_log(&mut self) -> Option<SinkLog> {
        None
    }
    /// The value a Display block shows after the run (piece s3 a).
    fn displayed(&self) -> Option<&[f64]> {
        None
    }
    /// The value a Display block currently shows together with the simulation
    /// time when it last updated (`None` before its first hit).
    fn displayed_with_time(&self) -> Option<(Option<f64>, &[f64])> {
        self.displayed().map(|v| (None, v))
    }
    /// Active Stateflow states of a Chart block in top-down order (stage 5
    /// `s5c`), published into [`super::live::Live`] after each major step for
    /// live editor highlight; `None` for non-chart blocks.
    fn active_chart_states(&self) -> Option<&[super::live::ActiveState]> {
        None
    }
    /// Applies a live parameter tune between major steps (stage 3 g).
    /// Returns `Ok(Some(canonical_text))` to persist a canonical dialog string
    /// after the run, `Ok(None)` to persist `tune.text`, or `Err` for
    /// non-tunable parameters or dimension / type / value errors.
    fn tune(&mut self, tune: &super::live::Tune) -> R<Option<String>> {
        Err(format!(
            "parameter '{}' cannot be tuned while the simulation is running",
            tune.param
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_time_dialog_values() {
        assert_eq!(SampleTime::from_param(&[-1.]), Ok(SampleTime::Inherited));
        assert_eq!(SampleTime::from_param(&[0.]), Ok(SampleTime::Continuous));
        assert_eq!(
            SampleTime::from_param(&[0., 1.]),
            Ok(SampleTime::FixedInMinorStep)
        );
        assert_eq!(
            SampleTime::from_param(&[f64::INFINITY]),
            Ok(SampleTime::Constant)
        );
        assert_eq!(
            SampleTime::from_param(&[0.5, 0.1]),
            Ok(SampleTime::Discrete {
                period: 0.5,
                offset: 0.1
            })
        );
        assert!(SampleTime::from_param(&[0.5, 0.5]).is_err());
        assert!(SampleTime::from_param(&[-2.]).is_err());
        assert!(SampleTime::from_param(&[]).is_err());
    }

    #[test]
    fn a_missing_input_reads_as_empty_and_a_missing_output_is_empty() {
        let store = vec![vec![Signal::zeros(Dims::Vector(2))]];
        let ins = [(0, 0), (5, 0)];
        let mut outs = [Signal::zeros(Dims::SCALAR)];
        let mut xd = [];
        let mut c = Ctx::new(0., true, &[], &mut xd, &store, &ins, &mut outs);
        assert_eq!(c.u(0), [0., 0.]);
        assert!(c.u(1).is_empty() && c.u(2).is_empty());
        let u = c.u(0);
        c.y(0)[0] = u[1] + 3.;
        assert!(c.y(1).is_empty());
        // States can be written only where the solver opens them.
        assert!(c.xc_reset().is_empty());
        assert_eq!(outs[0].data, [3.]);
        let (mut next, mut xd) = ([1., 2.], []);
        let mut c =
            Ctx::new(0., true, &[1., 2.], &mut xd, &store, &ins, &mut []).with_reset(&mut next);
        c.xc_reset()[1] = c.xc[0] + 9.;
        assert_eq!(next, [1., 10.]);
        assert_eq!(
            Ports::new(&[true], 2).with_state_outputs(5).state_outputs,
            2
        );
    }
}
