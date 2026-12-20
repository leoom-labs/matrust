//! Sources: Constant, Clock, Step, Ramp, Sine Wave (time based), Pulse
//! Generator (time based), Ground, From Workspace and the root Inport.
use super::{Params, common_dims};
use crate::blocksim::block::{
    Ctx, Ports, R, RunInfo, SampleTime, SimBlock, ZcControl, reached, whole_steps,
};
use crate::blocksim::diagram::Loaded;
use crate::blocksim::signal::{Dims, Signal, at};
use std::sync::Arc;

/// Constant: outputs `Value`; a complex value (stage 2 q4) gives a complex
/// signal.
pub struct Constant {
    value: Signal,
    dims: Dims,
    rate: SampleTime,
}

impl Constant {
    pub fn new(p: &mut Params) -> R<Self> {
        let value = match p.nonempty("Value") {
            Ok(v) => v,
            Err(e) if e.contains("complex") => {
                let (re, im) = p.complex("Value")?;
                if re.is_empty() {
                    return Err(e);
                }
                Signal { im: im.data, ..re }
            }
            Err(e) => return Err(e),
        };
        Ok(Self {
            dims: Dims::of_param(value.rows, value.cols, p.vector_1d()?),
            value,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for Constant {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.dims])
    }
    fn out_complex(&self, _inputs: &[bool]) -> Option<R<Vec<bool>>> {
        Some(Ok(vec![self.value.is_complex()]))
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (y, y_im) = c.y_parts(0);
        y.copy_from_slice(&self.value.data);
        if !y_im.is_empty() {
            y_im.copy_from_slice(&self.value.im);
        }
        Ok(())
    }
    fn tune(&mut self, tune: &crate::blocksim::live::Tune) -> R<Option<String>> {
        use crate::blocksim::live::TuneValue;
        if !tune.param.eq_ignore_ascii_case("Value") {
            return Err(format!(
                "parameter '{}' of Constant cannot be tuned while the simulation is running",
                tune.param
            ));
        }
        match &tune.value {
            TuneValue::Complex { rows, cols, re, im } => {
                if !self.value.is_complex() {
                    return Err(
                        "cannot tune a real Constant 'Value' to a complex value during a run"
                            .into(),
                    );
                }
                if *rows != self.value.rows || *cols != self.value.cols {
                    return Err(format!(
                        "cannot tune 'Value' from {}x{} to {rows}x{cols}: parameter size cannot change during a run",
                        self.value.rows, self.value.cols
                    ));
                }
                if re.len() != self.value.data.len()
                    || im.len() != self.value.im.len()
                    || re.iter().chain(im).any(|x| !x.is_finite())
                {
                    return Err("tuned Constant 'Value' must be finite".into());
                }
                self.value.data.copy_from_slice(re);
                self.value.im.copy_from_slice(im);
                Ok(None)
            }
            other => {
                let (rows, cols, data) = other.as_real_numeric()?;
                if rows != self.value.rows || cols != self.value.cols {
                    return Err(format!(
                        "cannot tune 'Value' from {}x{} to {rows}x{cols}: parameter size cannot change during a run",
                        self.value.rows, self.value.cols
                    ));
                }
                self.value.data.copy_from_slice(&data);
                if self.value.is_complex() {
                    self.value.im.fill(0.0);
                }
                Ok(None)
            }
        }
    }
}

/// Clock: outputs the simulation time.
pub struct Clock;

impl SimBlock for Clock {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![Dims::SCALAR])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let t = c.t;
        c.y(0)[0] = t;
        Ok(())
    }
}

/// Ground: outputs zero.
pub struct Ground;

impl SimBlock for Ground {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Constant
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![Dims::SCALAR])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        c.y(0)[0] = 0.;
        Ok(())
    }
}

/// Step: `Before` until the step time, `After` from then on. With zero
/// crossings enabled the side is chosen at major steps and held through the
/// minor steps (a fixed step does not locate the switch inside it). A
/// variable-step run lands a step exactly on each step time (`time_hits`).
pub struct Step {
    time: Signal,
    before: Signal,
    after: Signal,
    dims: Dims,
    rate: SampleTime,
    /// The ZeroCross parameter.
    zero_cross: bool,
    latch: bool,
    on: Vec<bool>,
}

impl Step {
    pub fn new(p: &mut Params) -> R<Self> {
        let zero_cross = p.flag("ZeroCross")?;
        let s = Self {
            time: p.finite("Time")?,
            before: p.finite("Before")?,
            after: p.finite("After")?,
            dims: Dims::SCALAR,
            rate: p.sample_time("SampleTime")?,
            zero_cross,
            latch: zero_cross,
            on: Vec::new(),
        };
        let dims = common_dims(&[&s.time, &s.before, &s.after], p.vector_1d()?, &[])?;
        Ok(Self {
            on: vec![false; dims.len()],
            dims,
            ..s
        })
    }
}

impl SimBlock for Step {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.dims])
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.latch = control.applies(self.zero_cross);
    }
    fn time_hits(&self, after: f64) -> Option<f64> {
        self.time
            .data
            .iter()
            .copied()
            .filter(|t| *t > after)
            .reduce(f64::min)
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (t, choose) = (c.t, c.major || !self.latch);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            if choose {
                self.on[i] = reached(t, at(&self.time.data, i));
            }
            *y = if self.on[i] {
                at(&self.after.data, i)
            } else {
                at(&self.before.data, i)
            };
        }
        Ok(())
    }
}

/// Ramp: `InitialOutput` until the start time, then rising with `slope`.
pub struct Ramp {
    slope: Signal,
    start: Signal,
    initial: Signal,
    dims: Dims,
}

impl Ramp {
    pub fn new(p: &mut Params) -> R<Self> {
        let slope = p.finite("slope")?;
        let start = p.finite("start")?;
        let initial = p.finite("InitialOutput")?;
        Ok(Self {
            dims: common_dims(&[&slope, &start, &initial], p.vector_1d()?, &[])?,
            slope,
            start,
            initial,
        })
    }
}

impl SimBlock for Ramp {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.dims])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let t = c.t;
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let since = (t - at(&self.start.data, i)).max(0.);
            *y = at(&self.initial.data, i) + at(&self.slope.data, i) * since;
        }
        Ok(())
    }
}

/// Sine Wave, time based: Amplitude * sin(Frequency * t + Phase) + Bias,
/// with the frequency in rad/s and the phase in rad.
pub struct SineWave {
    amplitude: Signal,
    bias: Signal,
    frequency: Signal,
    phase: Signal,
    /// SineType 'Sample based': Samples per period, Number of offset samples
    /// and the sample period; y = A sin(2 pi (k + o) / p) + b at hit k.
    samples: Option<(Signal, Signal, f64, f64)>,
    dims: Dims,
    rate: SampleTime,
    /// Fix round fa (R9): the index of the first sample hit at or after the
    /// start time; the sample counter k is 0 there (Sine Wave page).
    first_hit: f64,
}

impl SineWave {
    pub fn new(p: &mut Params) -> R<Self> {
        let sample_based = p.choice("SineType", &["Time based", "Sample based"])? == 1;
        if !sample_based {
            p.default_only("TimeSource")?;
        }
        let amplitude = p.finite("Amplitude")?;
        let bias = p.finite("Bias")?;
        let rate = p.sample_time("SampleTime")?;
        let (frequency, phase, samples) = if sample_based {
            let n = p.finite("Samples")?;
            if n.data.is_empty() || n.data.iter().any(|v| !(*v >= 1. && v.fract() == 0.)) {
                return Err(format!(
                    "parameter 'Samples' (samples per period) must hold whole numbers >= 1, not {:?}",
                    n.data
                ));
            }
            let o = p.finite("Offset")?;
            if o.data.iter().any(|v| v.fract() != 0.) {
                return Err(format!(
                    "parameter 'Offset' (number of offset samples) must hold whole numbers, not {:?}",
                    o.data
                ));
            }
            let SampleTime::Discrete { period, offset } = rate else {
                return Err(
                    "SineType 'Sample based' needs a positive discrete 'SampleTime' (for example 0.1)"
                        .into(),
                );
            };
            (
                Signal::zeros(Dims::SCALAR),
                Signal::zeros(Dims::SCALAR),
                Some((n, o, period, offset)),
            )
        } else {
            (p.finite("Frequency")?, p.finite("Phase")?, None)
        };
        let mut sized: Vec<&Signal> = vec![&amplitude, &bias];
        match &samples {
            Some((n, o, ..)) => sized.extend([n, o]),
            None => sized.extend([&frequency, &phase]),
        }
        Ok(Self {
            dims: common_dims(&sized, p.vector_1d()?, &[])?,
            amplitude,
            bias,
            frequency,
            phase,
            samples,
            rate,
            first_hit: 0.,
        })
    }
}

impl SimBlock for SineWave {
    fn start(&mut self, run: &RunInfo) -> R<()> {
        if let Some((_, _, period, offset)) = &self.samples {
            self.first_hit = ((run.start - offset) / period - 1e-9).ceil().max(0.);
        }
        Ok(())
    }
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.dims])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let t = c.t;
        if let Some((n, o, period, offset)) = &self.samples {
            let k = ((t - offset) / period).round() - self.first_hit;
            for (i, y) in c.y(0).iter_mut().enumerate() {
                let p = at(&n.data, i);
                let m = (k + at(&o.data, i)).rem_euclid(p);
                *y = at(&self.amplitude.data, i) * (2. * std::f64::consts::PI * m / p).sin()
                    + at(&self.bias.data, i);
            }
            return Ok(());
        }
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = at(&self.amplitude.data, i)
                * (at(&self.frequency.data, i) * t + at(&self.phase.data, i)).sin()
                + at(&self.bias.data, i);
        }
        Ok(())
    }
}

/// Pulse Generator, time based: after the phase delay, `Amplitude` for the
/// first PulseWidth percent of every period and 0 for the rest. In a
/// fixed-step run the period, the pulse width and the delay must be whole
/// numbers of steps; the output changes at major steps only, and a
/// variable-step run lands a step on every edge (`time_hits`).
pub struct PulseGenerator {
    amplitude: Signal,
    period: Signal,
    /// Percent of the period.
    width: Signal,
    delay: Signal,
    dims: Dims,
    /// Step size of a fixed-step run (0: compare times instead).
    h: f64,
}

impl PulseGenerator {
    pub fn new(p: &mut Params) -> R<Self> {
        if p.choice("PulseType", &["Time based", "Sample based"])? != 0 {
            return Err("PulseType 'Sample based' is not supported yet (only 'Time based')".into());
        }
        p.default_only("TimeSource")?;
        let amplitude = p.finite("Amplitude")?;
        let period = p.finite("Period")?;
        let width = p.finite("PulseWidth")?;
        let delay = p.finite("PhaseDelay")?;
        if period.data.iter().any(|x| *x <= 0.) {
            return Err("parameter 'Period' must be positive".into());
        }
        if width.data.iter().any(|x| !(0. ..=100.).contains(x)) {
            return Err("parameter 'PulseWidth' is a percentage of the period: 0 to 100".into());
        }
        Ok(Self {
            dims: common_dims(&[&amplitude, &period, &width, &delay], p.vector_1d()?, &[])?,
            amplitude,
            period,
            width,
            delay,
            h: 0.,
        })
    }

    /// (period, pulse width, delay) of element `i` in seconds.
    fn timing(&self, i: usize) -> (f64, f64, f64) {
        let period = at(&self.period.data, i);
        (
            period,
            period * at(&self.width.data, i) / 100.,
            at(&self.delay.data, i),
        )
    }
}

impl SimBlock for PulseGenerator {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::FixedInMinorStep
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.dims])
    }
    fn time_hits(&self, after: f64) -> Option<f64> {
        (0..self.dims.len())
            .filter_map(|i| {
                let (period, width, delay) = self.timing(i);
                if after < delay {
                    return Some(delay);
                }
                // Edges of the current and the next period: rise, fall, rise.
                let k = ((after - delay) / period).floor();
                let rise = delay + k * period;
                [rise, rise + width, rise + period, rise + period + width]
                    .into_iter()
                    .find(|t| *t > after)
            })
            .reduce(f64::min)
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.h = run.fixed_step.filter(|h| *h > 0.).unwrap_or(0.);
        if self.h == 0. {
            return Ok(());
        }
        for i in 0..self.dims.len() {
            let (period, width, delay) = self.timing(i);
            if [period, width, delay]
                .iter()
                .any(|x| whole_steps(*x, self.h).is_none())
            {
                return Err(format!(
                    "the period ({period}), the pulse width ({width} s) and the phase delay ({delay}) must be integer multiples of the fixed step size ({})",
                    self.h
                ));
            }
        }
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let t = c.t;
        for i in 0..self.dims.len() {
            let (period, width, delay) = self.timing(i);
            let high = if self.h > 0. {
                // Whole steps since the delay ended (checked in `start`).
                let since = ((t - delay) / self.h).round() as i64;
                let per = whole_steps(period, self.h).unwrap_or(1).max(1);
                since >= 0 && since % per < whole_steps(width, self.h).unwrap_or(0)
            } else {
                reached(t, delay) && {
                    let phase = (t - delay).max(0.) % period;
                    // A time a rounding error short of a period starts the next pulse.
                    let phase = if reached(phase, period) { 0. } else { phase };
                    phase < width && !reached(phase, width)
                }
            };
            c.y(0)[i] = if high {
                at(&self.amplitude.data, i)
            } else {
                0.
            };
        }
        Ok(())
    }
}

/// How a played-back signal continues outside its data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outside {
    /// The line through the two nearest data points.
    Extrapolate,
    Zero,
    /// The nearest data value.
    Hold,
    /// From the first sample again (data without time only).
    Cyclic,
}

/// Workspace samples played back over the simulation time.
struct Table {
    data: Arc<Loaded>,
    /// The sample times: the data's own, or for data without time the
    /// sample hits of the block (set in `start`).
    time: Vec<f64>,
    /// Linear interpolation between the samples; off: each sample holds
    /// until the next one.
    interpolate: bool,
    before: Outside,
    after: Outside,
}

impl Table {
    fn new(data: Arc<Loaded>, interpolate: bool, before: Outside, after: Outside) -> Self {
        Self {
            time: data.time.clone(),
            data,
            interpolate,
            before,
            after,
        }
    }
    fn row(&self, k: usize) -> &[f64] {
        let n = self.data.dims.len();
        &self.data.data[k * n..(k + 1) * n]
    }
    /// The line through samples `a` and `b` at time `t`.
    fn line(&self, a: usize, b: usize, t: f64, y: &mut [f64]) {
        let f = (t - self.time[a]) / (self.time[b] - self.time[a]);
        for ((y, u), v) in y.iter_mut().zip(self.row(a)).zip(self.row(b)) {
            *y = u + f * (v - u);
        }
    }
    /// The signal at time `t`. Of several samples with one time the last
    /// one counts at that time (the signal is continuous from the right).
    fn value(&self, t: f64, y: &mut [f64]) {
        let n = self.time.len();
        if n == 0 {
            y.fill(0.);
            return;
        }
        let last = n - 1;
        // Samples whose time `t` has reached (a step time computed as
        // n * h reaches a data time written as a decimal).
        let reached_count = self.time.partition_point(|&at| reached(t, at));
        let Some(i) = reached_count.checked_sub(1) else {
            match self.before {
                Outside::Extrapolate => match (1..n).find(|&k| self.time[k] > self.time[0]) {
                    Some(b) => self.line(0, b, t, y),
                    None => y.copy_from_slice(self.row(0)),
                },
                Outside::Hold => y.copy_from_slice(self.row(0)),
                Outside::Zero | Outside::Cyclic => y.fill(0.),
            }
            return;
        };
        if i < last {
            if self.interpolate && self.time[i + 1] > self.time[i] {
                self.line(i, i + 1, t, y);
            } else {
                y.copy_from_slice(self.row(i));
            }
            return;
        }
        if reached(self.time[last], t) {
            // At the final data point itself.
            y.copy_from_slice(self.row(last));
            return;
        }
        match self.after {
            Outside::Extrapolate => {
                match (0..last).rev().find(|&k| self.time[k] < self.time[last]) {
                    Some(a) => self.line(a, last, t, y),
                    None => y.copy_from_slice(self.row(last)),
                }
            }
            Outside::Hold => y.copy_from_slice(self.row(last)),
            Outside::Zero => y.fill(0.),
            Outside::Cyclic => {
                // Evenly spaced samples (data without time).
                let period = if n > 1 {
                    self.time[1] - self.time[0]
                } else {
                    0.
                };
                let k = if period > 0. {
                    ((t - self.time[0]) / period).round() as usize % n
                } else {
                    0
                };
                y.copy_from_slice(self.row(k));
            }
        }
    }
    /// The first time after `after` at which the output jumps: every data
    /// time of a held signal; with interpolation the times that have two
    /// samples, and the final time when the output drops to zero after it.
    fn jump_after(&self, after: f64) -> Option<f64> {
        let from = self.time.partition_point(|&t| t <= after);
        if !self.interpolate {
            return self.time.get(from).copied();
        }
        let n = self.time.len();
        (from..n)
            .find(|&k| {
                (k + 1 < n && self.time[k + 1] == self.time[k])
                    || (k > 0 && self.time[k - 1] == self.time[k])
                    || (k + 1 == n && self.after == Outside::Zero)
            })
            .map(|k| self.time[k])
    }
}

/// A matrix `[t, u1 ... un]`: the time in the first column, one signal
/// element per further column.
pub fn matrix_data(m: &Signal) -> R<Loaded> {
    if m.rows == 0 || m.cols < 2 {
        return Err(format!(
            "the value is {}-by-{}; a matrix must hold the time in its first column and the signal in the next ones ([t, u])",
            m.rows, m.cols
        ));
    }
    let mut data = Vec::with_capacity(m.rows * (m.cols - 1));
    for k in 0..m.rows {
        for j in 1..m.cols {
            data.push(m.data[j * m.rows + k]);
        }
    }
    Ok(Loaded {
        time: m.data[..m.rows].to_vec(),
        data,
        dims: Dims::Vector(m.cols - 1),
        dtype: None,
    })
}

/// From Workspace: plays back workspace data: a matrix `[t, u]`, a
/// structure with `time` and `signals.values`, or a timeseries (the caller
/// of the compiler resolves the last two; see `BlockRec::loaded`).
///
/// Interpolate 'on': linear between the data points and, before the first
/// one, along the line through the first two. Interpolate 'off': the
/// previous data point holds (zero before the first one), the output
/// changes at major steps only, and a variable-step run lands a step on
/// every data time. After the last data point OutputAfterFinalValue
/// applies; as documented, 'Extrapolation' needs Interpolate 'on' and
/// 'Cyclic repetition' needs Interpolate 'off' with data in the
/// structure-without-time format (time `[]`, a discrete SampleTime).
pub struct FromWorkspace {
    table: Table,
    rate: SampleTime,
}

impl FromWorkspace {
    pub fn new(p: &mut Params) -> R<Self> {
        let interpolate = p.flag("Interpolate")?;
        p.flag("ZeroCross")?;
        let after = [
            Outside::Extrapolate,
            Outside::Zero,
            Outside::Hold,
            Outside::Cyclic,
        ][p.choice(
            "OutputAfterFinalValue",
            &[
                "Extrapolation",
                "Setting to zero",
                "Holding final value",
                "Cyclic repetition",
            ],
        )?];
        let rate = p.sample_time("SampleTime")?;
        let text = p.text("VariableName")?;
        let data = match &p.rec.loaded {
            Some(data) => data.clone(),
            None => Arc::new(
                matrix_data(&p.value("VariableName")?)
                    .map_err(|e| format!("parameter 'VariableName' ('{text}'): {e}"))?,
            ),
        };
        data.check()
            .map_err(|e| format!("parameter 'VariableName' ('{text}'): {e}"))?;
        let untimed = data.time.is_empty();
        if untimed {
            if !matches!(rate, SampleTime::Discrete { .. }) {
                return Err(format!(
                    "parameter 'VariableName' ('{text}') is a structure without time (time is []): the block then needs a discrete 'SampleTime', one sample period per data sample"
                ));
            }
            if interpolate {
                return Err(format!(
                    "parameter 'VariableName' ('{text}') is a structure without time: set 'Interpolate' to 'off'"
                ));
            }
        }
        match (interpolate, after) {
            (true, Outside::Cyclic) => {
                return Err("'OutputAfterFinalValue' = 'Cyclic repetition' needs 'Interpolate' = 'off' and data in the structure-without-time format".into());
            }
            (false, Outside::Extrapolate) => {
                return Err("'OutputAfterFinalValue' = 'Extrapolation' needs 'Interpolate' = 'on'; with 'Interpolate' = 'off' use 'Setting to zero' or 'Holding final value'".into());
            }
            (false, Outside::Cyclic) if !untimed => {
                return Err("'OutputAfterFinalValue' = 'Cyclic repetition' is supported only for data in the structure-without-time format (time is [])".into());
            }
            _ => {}
        }
        let before = if interpolate {
            Outside::Extrapolate
        } else {
            Outside::Zero
        };
        Ok(Self {
            table: Table::new(data, interpolate, before, after),
            rate,
        })
    }
}

impl SimBlock for FromWorkspace {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        // A held signal changes at major steps only.
        match self.rate {
            SampleTime::Continuous | SampleTime::Inherited if !self.table.interpolate => {
                SampleTime::FixedInMinorStep
            }
            rate => rate,
        }
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.table.data.dims])
    }
    fn time_hits(&self, after: f64) -> Option<f64> {
        self.table.jump_after(after)
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        if let (true, SampleTime::Discrete { period, offset }) =
            (self.table.data.time.is_empty(), self.rate)
        {
            // Data without time: one sample per sample hit of the run.
            let first = offset + ((run.start - offset) / period).ceil().max(0.) * period;
            self.table.time = (0..self.table.data.len())
                .map(|k| first + k as f64 * period)
                .collect();
        }
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        if c.major || self.table.interpolate {
            let t = c.t;
            self.table.value(t, c.y(0));
        }
        Ok(())
    }
}

/// The dimensions a PortDimensions value names: -1 (inherited), a width or
/// [rows, columns].
fn port_dimensions(v: &Signal) -> R<Option<Dims>> {
    let whole = |x: f64| x >= 1. && x.fract() == 0. && x <= (1u32 << 24) as f64;
    match v.data.as_slice() {
        [x] if *x == -1. => Ok(None),
        [n] if whole(*n) => Ok(Some(Dims::Vector(*n as usize))),
        [r, c] if whole(*r) && whole(*c) => Ok(Some(Dims::Matrix(*r as usize, *c as usize))),
        _ => Err(
            "parameter 'PortDimensions' must be -1 (inherited), a width or [rows, columns]".into(),
        ),
    }
}

/// A root Inport. Without external input data it outputs zero (ground).
/// With data (LoadExternalInput 'on'; see `BlockRec::loaded`) it plays the
/// data back: Interpolate 'on' interpolates linearly between the data
/// points and extrapolates along the first and the last two points;
/// Interpolate 'off' holds each data point until the next one and outputs
/// zero before the first and after the last point. A structure without time
/// (`time = []` or omitted) steps through the samples at the Inport's discrete
/// SampleTime or at the model's FixedStep.
pub struct Inport {
    table: Option<Table>,
    dims: Dims,
    rate: SampleTime,
    untimed: bool,
}

impl Inport {
    pub fn new(p: &mut Params) -> R<Self> {
        let interpolate = p.flag("Interpolate")?;
        let rate = p.sample_time("SampleTime")?;
        let declared = port_dimensions(&p.value("PortDimensions")?)?;
        let Some(data) = p.rec.loaded.clone() else {
            return Ok(Self {
                table: None,
                dims: declared.unwrap_or(Dims::SCALAR),
                rate,
                untimed: false,
            });
        };
        data.check()
            .map_err(|e| format!("the external input data cannot be loaded: {e}"))?;
        if let Some(d) = declared
            && d != data.dims
        {
            return Err(format!(
                "the external input data has samples of dimensions {}, but 'PortDimensions' asks for {d}",
                data.dims
            ));
        }
        let untimed = data.time.is_empty();
        let effective_interp = if untimed { false } else { interpolate };
        let outside = if effective_interp {
            Outside::Extrapolate
        } else {
            Outside::Zero
        };
        Ok(Self {
            dims: data.dims,
            table: Some(Table::new(data, effective_interp, outside, outside)),
            rate,
            untimed,
        })
    }
}

impl SimBlock for Inport {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        match (&self.table, self.rate) {
            (Some(table), SampleTime::Continuous | SampleTime::Inherited) if !table.interpolate => {
                SampleTime::FixedInMinorStep
            }
            (_, rate) => rate,
        }
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.dims])
    }
    fn time_hits(&self, after: f64) -> Option<f64> {
        self.table.as_ref()?.jump_after(after)
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        if self.untimed
            && let Some(table) = &mut self.table
        {
            let (period, offset) = match self.rate {
                SampleTime::Discrete { period, offset } => (period, offset),
                SampleTime::Inherited => match run.fixed_step {
                    Some(h) if h > 0. => (h, 0.),
                    _ => {
                        return Err("the external input is a structure without time (time is []): set a discrete 'SampleTime' on the Inport block or use a fixed-step solver".into());
                    }
                },
                _ => {
                    return Err("the external input is a structure without time (time is []): set a discrete 'SampleTime' on the Inport block or use a fixed-step solver".into());
                }
            };
            let first = offset + ((run.start - offset) / period).ceil().max(0.) * period;
            table.time = (0..table.data.len())
                .map(|k| first + k as f64 * period)
                .collect();
        }
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let t = c.t;
        match &self.table {
            Some(table) if c.major || table.interpolate => table.value(t, c.y(0)),
            Some(_) => {}
            None => c.y(0).fill(0.),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{block, output};
    use super::*;

    const RUN: RunInfo = RunInfo {
        start: 0.,
        stop: 10.,
        fixed_step: Some(0.1),
        max_log_values: 1000,
    };

    // Constant page: the output has the dimensions of Value; a vector is 1-D
    // unless "Interpret vector parameters as 1-D" is off.
    #[test]
    fn constant_dimensions_follow_the_vector_setting() {
        let mut c = block("simulink/Sources/Constant", &[("Value", "[1 2 3]")]).unwrap();
        assert_eq!(c.dims(&[]).unwrap(), [Dims::Vector(3)]);
        assert_eq!(output(c.as_mut(), 0., &[]), [1., 2., 3.]);
        let mut c = block(
            "simulink/Sources/Constant",
            &[("Value", "[1 2 3]"), ("VectorParams1D", "off")],
        )
        .unwrap();
        assert_eq!(c.dims(&[]).unwrap(), [Dims::Matrix(1, 3)]);
        let mut c = block("simulink/Sources/Constant", &[("Value", "[1 2;3 4]")]).unwrap();
        assert_eq!(c.dims(&[]).unwrap(), [Dims::Matrix(2, 2)]);
        assert_eq!(output(c.as_mut(), 0., &[]), [1., 3., 2., 4.]);
        assert_eq!(c.sample_time(), SampleTime::Constant);
        let e = block("simulink/Sources/Constant", &[("Value", "K")]).err();
        assert!(e.unwrap().contains("'Value' ('K')"));
    }

    // Step page: Initial value before Step time, Final value from it on.
    #[test]
    fn step_switches_at_its_time() {
        let mut s = block(
            "simulink/Sources/Step",
            &[("Time", "0.3"), ("Before", "-1"), ("After", "[2 5]")],
        )
        .unwrap();
        assert_eq!(output(s.as_mut(), 0.2, &[]), [-1., -1.]);
        // 3 * 0.1 is one ulp above 0.3; 0.3 - 1 ulp still counts as reached.
        assert_eq!(output(s.as_mut(), 3. * 0.1, &[]), [2., 5.]);
        assert_eq!(output(s.as_mut(), 0.3 - 5e-17, &[]), [2., 5.]);
    }

    // Ramp page: y = slope * (t - start) + initial output after the start.
    #[test]
    fn ramp_rises_after_its_start_time() {
        let mut r = block(
            "simulink/Sources/Ramp",
            &[("slope", "2"), ("start", "1"), ("InitialOutput", "0.5")],
        )
        .unwrap();
        assert_eq!(output(r.as_mut(), 0.5, &[]), [0.5]);
        assert_eq!(output(r.as_mut(), 3., &[]), [4.5]);
    }

    // Sine Wave page, time-based mode: y = amplitude * sin(frequency * t +
    // phase) + bias.
    #[test]
    fn sine_wave_is_time_based() {
        let mut s = block(
            "simulink/Sources/Sine Wave",
            &[
                ("Amplitude", "2"),
                ("Bias", "1"),
                ("Frequency", "3"),
                ("Phase", "0.5"),
            ],
        )
        .unwrap();
        let y = output(s.as_mut(), 0.7, &[]);
        assert_eq!(y, [2. * (3. * 0.7_f64 + 0.5).sin() + 1.]);
        let e = block(
            "simulink/Sources/Sine Wave",
            &[("SineType", "Sample based")],
        )
        .err();
        assert!(e.unwrap().contains("positive discrete"));
    }

    // Pulse Generator page: Period 1 s, Pulse width 30 %, Phase delay 0.2 s:
    // high on [0.2, 0.5), [1.2, 1.5), ...
    #[test]
    fn pulse_generator_counts_whole_steps() {
        let set = [
            ("Amplitude", "4"),
            ("Period", "1"),
            ("PulseWidth", "30"),
            ("PhaseDelay", "0.2"),
        ];
        let mut p = block("simulink/Sources/Pulse Generator", &set).unwrap();
        p.start(&RUN).unwrap();
        let wave: Vec<f64> = (0..16)
            .map(|n| output(p.as_mut(), f64::from(n) * 0.1, &[])[0])
            .collect();
        let want: Vec<f64> = (0..16)
            .map(|n| {
                if (2..5).contains(&n) || (12..15).contains(&n) {
                    4.
                } else {
                    0.
                }
            })
            .collect();
        assert_eq!(wave, want);
        // Without a fixed step the times are compared instead.
        let mut p = block("simulink/Sources/Pulse Generator", &set).unwrap();
        let by_time: Vec<f64> = (0..16)
            .map(|n| output(p.as_mut(), f64::from(n) * 0.1, &[])[0])
            .collect();
        assert_eq!(by_time, want);
        let mut p = block("simulink/Sources/Pulse Generator", &[("Period", "0.25")]).unwrap();
        let e = p.start(&RUN).unwrap_err();
        assert!(
            e.contains("integer multiples of the fixed step size"),
            "{e}"
        );
    }

    // Time hits: the Step time and the pulse edges, each strictly after the
    // time asked about.
    #[test]
    fn step_and_pulse_report_their_edges() {
        let s = block("simulink/Sources/Step", &[("Time", "[1.5 0.5]")]).unwrap();
        assert_eq!(s.time_hits(0.), Some(0.5));
        assert_eq!(s.time_hits(0.5), Some(1.5));
        assert_eq!(s.time_hits(1.5), None);
        let set = [("Period", "1"), ("PulseWidth", "30"), ("PhaseDelay", "0.2")];
        let p = block("simulink/Sources/Pulse Generator", &set).unwrap();
        let mut edges = Vec::new();
        let mut t = 0.;
        while let Some(h) = p.time_hits(t).filter(|h| *h < 2.6) {
            edges.push(h);
            t = h;
        }
        assert_eq!(edges, [0.2, 0.5, 1.2, 1.5, 2.2, 2.5]);
    }
    const FROM_WORKSPACE: &str = "simulink/Sources/From Workspace";

    // From Workspace page: Interpolate on gives the line between adjacent
    // data points, and before the first and (with 'Extrapolation') after
    // the last point the line through the two nearest ones. Expected values
    // by hand for the points (0,0), (1,1), (2,4).
    #[test]
    fn from_workspace_interpolates_and_extrapolates() {
        let data = ("VariableName", "[0 0; 1 1; 2 4]");
        let mut b = block(FROM_WORKSPACE, &[data]).unwrap();
        let at = |b: &mut dyn SimBlock, t: f64| output(b, t, &[])[0];
        assert_eq!(at(b.as_mut(), 0.5), 0.5);
        assert_eq!(at(b.as_mut(), 1.5), 2.5);
        assert_eq!(at(b.as_mut(), 2.), 4.);
        // Slope 3 after the last point, slope 1 before the first.
        assert_eq!(at(b.as_mut(), 3.), 7.);
        assert_eq!(at(b.as_mut(), -1.), -1.);
        assert_eq!(b.sample_time(), SampleTime::Continuous);
        assert_eq!(b.time_hits(0.), None);
        let mut hold = block(
            FROM_WORKSPACE,
            &[data, ("OutputAfterFinalValue", "Holding final value")],
        )
        .unwrap();
        assert_eq!(at(hold.as_mut(), 3.), 4.);
        let mut zero = block(
            FROM_WORKSPACE,
            &[data, ("OutputAfterFinalValue", "Setting to zero")],
        )
        .unwrap();
        assert_eq!(at(zero.as_mut(), 2.), 4.);
        assert_eq!(at(zero.as_mut(), 2.5), 0.);
        // The drop to zero after the last point is a time hit.
        assert_eq!(zero.time_hits(0.), Some(2.));
        assert_eq!(zero.time_hits(2.), None);
        // Two columns of data: a signal of width 2.
        let mut wide = block(FROM_WORKSPACE, &[("VariableName", "[0 1 10; 2 3 30]")]).unwrap();
        assert_eq!(wide.dims(&[]).unwrap(), [Dims::Vector(2)]);
        assert_eq!(output(wide.as_mut(), 1., &[]), [2., 20.]);
    }

    // From Workspace page: Interpolate off gives the previous data point
    // (zero before the first one); the table of the page makes
    // 'Extrapolation' with Interpolate off and 'Cyclic repetition' with
    // Interpolate on errors.
    #[test]
    fn from_workspace_holds_the_previous_point() {
        let set = [
            ("VariableName", "[0.5 1; 1 2; 2 4]"),
            ("Interpolate", "off"),
            ("OutputAfterFinalValue", "Holding final value"),
        ];
        let mut b = block(FROM_WORKSPACE, &set).unwrap();
        let at = |b: &mut dyn SimBlock, t: f64| output(b, t, &[])[0];
        assert_eq!(at(b.as_mut(), 0.), 0.);
        assert_eq!(at(b.as_mut(), 0.5), 1.);
        assert_eq!(at(b.as_mut(), 0.99), 1.);
        assert_eq!(at(b.as_mut(), 1.), 2.);
        assert_eq!(at(b.as_mut(), 5.), 4.);
        // The output changes at major steps only, at the data times.
        assert_eq!(b.sample_time(), SampleTime::FixedInMinorStep);
        assert_eq!(b.time_hits(0.), Some(0.5));
        assert_eq!(b.time_hits(0.5), Some(1.));
        assert_eq!(b.time_hits(2.), None);
        let e = block(
            FROM_WORKSPACE,
            &[("VariableName", "[0 0; 1 1]"), ("Interpolate", "off")],
        )
        .err()
        .unwrap();
        assert!(
            e.contains("'Extrapolation' needs 'Interpolate' = 'on'"),
            "{e}"
        );
        let e = block(
            FROM_WORKSPACE,
            &[
                ("VariableName", "[0 0; 1 1]"),
                ("OutputAfterFinalValue", "Cyclic repetition"),
            ],
        )
        .err()
        .unwrap();
        assert!(e.contains("'Cyclic repetition' needs"), "{e}");
        // A decreasing time and a value without a data column are refused.
        let e = block(FROM_WORKSPACE, &[("VariableName", "[1 0; 0 1]")]).err();
        assert!(e.unwrap().contains("must not decrease"));
        let e = block(FROM_WORKSPACE, &[("VariableName", "[1; 2]")]).err();
        assert!(e.unwrap().contains("[t, u]"));
    }

    // Two samples at one time are a jump: the later one counts from that
    // time on, and a variable-step run lands on the jump.
    #[test]
    fn from_workspace_jumps_at_a_repeated_time() {
        let mut b = block(FROM_WORKSPACE, &[("VariableName", "[0 0; 1 1; 1 5; 2 6]")]).unwrap();
        let at = |b: &mut dyn SimBlock, t: f64| output(b, t, &[])[0];
        assert_eq!(at(b.as_mut(), 0.5), 0.5);
        assert_eq!(at(b.as_mut(), 1.), 5.);
        assert_eq!(at(b.as_mut(), 1.5), 5.5);
        assert_eq!(b.time_hits(0.), Some(1.));
        assert_eq!(b.time_hits(1.), None);
    }

    // A root Inport without external input data outputs zero (ground).
    #[test]
    fn an_unloaded_inport_outputs_zero() {
        let mut b = block("simulink/Sources/In1", &[]).unwrap();
        assert_eq!(output(b.as_mut(), 3., &[]), [0.]);
        let mut b = block("simulink/Sources/In1", &[("PortDimensions", "3")]).unwrap();
        assert_eq!(output(b.as_mut(), 3., &[]), [0., 0., 0.]);
        assert!(block("simulink/Sources/In1", &[("PortDimensions", "0")]).is_err());
    }
}
