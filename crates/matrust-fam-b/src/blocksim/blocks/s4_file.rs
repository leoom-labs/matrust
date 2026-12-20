//! Stage 4 piece s4f: `From File` (Sources) and `To File` (Sinks) blocks
//! reading and writing `.mat` files (`Array` and `Timeseries` formats).
//!
//! Behaviour follows the public Simulink reference pages:
//! - https://www.mathworks.com/help/simulink/slref/fromfile.html
//! - https://www.mathworks.com/help/simulink/slref/tofile.html
use super::Params;
use crate::blocksim::block::{
    Ctx, Ports, R, RunInfo, SampleTime, SimBlock, SinkKind, SinkLog, ZcControl, reached,
};
use crate::blocksim::diagram::Loaded;
use crate::blocksim::registry::valid_model_name;
use crate::blocksim::signal::{Dims, at};
use std::sync::Arc;

/// How `From File` continues after the final timestamp in its `.mat` data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outside {
    Extrapolate,
    Zero,
    Hold,
    Cyclic,
}

/// Time-stamped samples loaded from a `.mat` file and played back over time.
struct FileTable {
    data: Arc<Loaded>,
    interpolate: bool,
    after: Outside,
}

impl FileTable {
    fn new(data: Arc<Loaded>, interpolate: bool, after: Outside) -> Self {
        Self {
            data,
            interpolate,
            after,
        }
    }

    fn row(&self, k: usize) -> &[f64] {
        let n = self.data.dims.len();
        &self.data.data[k * n..(k + 1) * n]
    }

    /// Linear interpolation/extrapolation along the line through samples `a` and `b`.
    fn line(&self, a: usize, b: usize, t: f64, y: &mut [f64]) {
        let time = &self.data.time;
        let f = (t - time[a]) / (time[b] - time[a]);
        for ((y, u), v) in y.iter_mut().zip(self.row(a)).zip(self.row(b)) {
            *y = u + f * (v - u);
        }
    }

    /// Evaluates the table at `t` inside `[time[0], time[last]]`.
    fn eval_in_range(&self, t: f64, y: &mut [f64]) {
        let time = &self.data.time;
        let last = time.len() - 1;
        let reached_count = time.partition_point(|&at| reached(t, at));
        let i = reached_count.saturating_sub(1).min(last);
        if i < last && self.interpolate && time[i + 1] > time[i] {
            self.line(i, i + 1, t, y);
        } else {
            y.copy_from_slice(self.row(i));
        }
    }

    /// Signal value at time `t`. Duplicate timestamps are right-continuous.
    fn value(&self, t: f64, y: &mut [f64]) {
        let time = &self.data.time;
        let n = time.len();
        if n == 0 {
            y.fill(0.);
            return;
        }
        let last = n - 1;
        let reached_count = time.partition_point(|&at| reached(t, at));
        let Some(i) = reached_count.checked_sub(1) else {
            if self.interpolate {
                match (1..n).find(|&k| time[k] > time[0]) {
                    Some(b) => self.line(0, b, t, y),
                    None => y.copy_from_slice(self.row(0)),
                }
            } else {
                y.fill(0.);
            }
            return;
        };
        if i < last {
            if self.interpolate && time[i + 1] > time[i] {
                self.line(i, i + 1, t, y);
            } else {
                y.copy_from_slice(self.row(i));
            }
            return;
        }
        if reached(time[last], t) {
            y.copy_from_slice(self.row(last));
            return;
        }
        match self.after {
            Outside::Extrapolate if self.interpolate => {
                match (0..last).rev().find(|&k| time[k] < time[last]) {
                    Some(a) => self.line(a, last, t, y),
                    None => y.copy_from_slice(self.row(last)),
                }
            }
            Outside::Extrapolate | Outside::Hold => y.copy_from_slice(self.row(last)),
            Outside::Zero => y.fill(0.),
            Outside::Cyclic => {
                let span = time[last] - time[0];
                if span > 0. {
                    let rem = (t - time[0]).rem_euclid(span);
                    let tau = if reached(rem, span) {
                        time[0]
                    } else {
                        time[0] + rem
                    };
                    self.eval_in_range(tau, y);
                } else {
                    y.copy_from_slice(self.row(last));
                }
            }
        }
    }

    /// First discontinuity inside `[time[0], time[last]]` strictly after `after_t`.
    fn local_jump_after(&self, after_t: f64, cyclic_wrap: bool) -> Option<f64> {
        let time = &self.data.time;
        let n = time.len();
        let from = time.partition_point(|&t| t <= after_t);
        if !self.interpolate {
            return time.get(from).copied();
        }
        let last = n - 1;
        (from..n)
            .find(|&k| {
                (k + 1 < n && time[k + 1] == time[k])
                    || (k > 0 && time[k - 1] == time[k])
                    || (k == last
                        && (self.after == Outside::Zero
                            || (cyclic_wrap && self.row(0) != self.row(last))))
            })
            .map(|k| time[k])
    }

    /// Next discontinuity strictly after `after`, including cyclic repetitions.
    fn jump_after(&self, after: f64) -> Option<f64> {
        let time = &self.data.time;
        let n = time.len();
        if n == 0 {
            return None;
        }
        let last = n - 1;
        let cyclic = self.after == Outside::Cyclic;
        if after < time[last]
            && let Some(hit) = self.local_jump_after(after, cyclic)
        {
            return Some(hit);
        }
        if !cyclic {
            return None;
        }
        let span = time[last] - time[0];
        if span <= 0. {
            return None;
        }
        let base = time[0];
        let k = ((after - base) / span).floor().max(0.);
        let local_after = after - k * span;
        if let Some(local_hit) = self.local_jump_after(local_after, true) {
            let hit = k * span + local_hit;
            if hit > after {
                return Some(hit);
            }
        }
        // Check the next cycle (starting from time[0]).
        let next_base = (k + 1.) * span;
        let first_in_cycle = if !self.interpolate {
            // `time[0]` of cycle k + 1 equals `time[last]` of cycle k; if `after`
            // is already there, step to the first strictly later sample in the cycle.
            if next_base + time[0] > after {
                Some(time[0])
            } else {
                self.local_jump_after(time[0], true)
            }
        } else {
            let first = self.local_jump_after(time[0] - 1.0, true);
            match first {
                Some(t0) if next_base + t0 > after => Some(t0),
                _ => self.local_jump_after(time[0], true),
            }
        };
        first_in_cycle
            .map(|local_hit| next_base + local_hit)
            .filter(|&hit| hit > after)
    }
}

/// `From File` (Sources): plays back a signal loaded from a `.mat` file
/// (`Array` or `Timeseries` format).
pub struct FromFile {
    table: FileTable,
    rate: SampleTime,
    zero_cross: bool,
    locate_zc: bool,
}

impl FromFile {
    pub fn new(p: &mut Params) -> R<Self> {
        let filename = p.text("FileName")?.trim();
        if filename.is_empty() {
            return Err("parameter 'FileName' must not be empty".into());
        }
        let interpolate = p.flag("Interpolate")?;
        let zero_cross = p.flag("ZeroCross")?;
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
        let data = p.rec.loaded.clone().ok_or_else(|| {
            format!("From File '{filename}': file data was not loaded before compilation")
        })?;
        data.check()
            .map_err(|e| format!("From File '{filename}': {e}"))?;
        if data.time.is_empty() {
            return Err(format!(
                "From File '{filename}': the loaded data must contain timestamps"
            ));
        }
        Ok(Self {
            table: FileTable::new(data, interpolate, after),
            rate,
            zero_cross,
            locate_zc: zero_cross,
        })
    }
}

impl SimBlock for FromFile {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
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
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.locate_zc = control.applies(self.zero_cross);
    }
    fn time_hits(&self, after: f64) -> Option<f64> {
        if !self.locate_zc
            || matches!(
                self.rate,
                SampleTime::Discrete { .. } | SampleTime::Constant
            )
        {
            return None;
        }
        self.table.jump_after(after)
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        if c.major || self.table.interpolate {
            let t = c.t;
            self.table.value(t, c.y(0));
        }
        Ok(())
    }
}

/// Collects decimated samples for one `To File` sink.
struct FileLogger {
    width: usize,
    time: Vec<f64>,
    data: Vec<f64>,
    im: Vec<f64>,
    decimation: usize,
    hits: usize,
    limit: usize,
}

impl FileLogger {
    fn new(decimation: usize) -> Self {
        Self {
            width: 1,
            time: Vec::new(),
            data: Vec::new(),
            im: Vec::new(),
            decimation: decimation.max(1),
            hits: 0,
            limit: usize::MAX,
        }
    }

    fn push(&mut self, t: f64, u: &[f64], u_im: &[f64]) -> R<()> {
        let take = self.hits.is_multiple_of(self.decimation);
        self.hits += 1;
        if !take {
            return Ok(());
        }
        let parts = if u_im.is_empty() { 1 } else { 2 };
        if (self.time.len() + 1).saturating_mul(self.width.max(1) * parts) > self.limit {
            return Err(format!(
                "the logged data exceeds {} values; shorten the run, raise the step size or increase Decimation",
                self.limit
            ));
        }
        self.time.push(t);
        self.data.extend((0..self.width).map(|i| at(u, i)));
        if !u_im.is_empty() {
            self.im.extend((0..self.width).map(|i| at(u_im, i)));
        }
        Ok(())
    }

    fn take(&mut self, kind: SinkKind, dims: Dims) -> SinkLog {
        SinkLog {
            kind,
            dims,
            time: std::mem::take(&mut self.time),
            data: std::mem::take(&mut self.data),
            dtype: Default::default(),
            im: std::mem::take(&mut self.im),
        }
    }
}

/// `To File` (Sinks): logs `(t, u)` samples at its sample hits (respecting
/// `Decimation`) and hands them to `output::write_to_files` after a successful
/// simulation run.
pub struct ToFile {
    filename: String,
    matrix_name: String,
    timeseries: bool,
    rate: SampleTime,
    dims: Dims,
    log: FileLogger,
}

impl ToFile {
    pub fn new(p: &mut Params) -> R<Self> {
        let filename = p.text("Filename")?.trim().to_string();
        if filename.is_empty() || filename.len() > 32768 || filename.contains('\0') {
            return Err(
                "parameter 'Filename' must be a non-empty file path without NUL characters".into(),
            );
        }
        if filename.contains("://") {
            return Err("parameter 'Filename': remote file URLs are not supported".into());
        }
        let matrix_name = p.text("MatrixName")?.trim().to_string();
        if !valid_model_name(&matrix_name) {
            return Err(format!(
                "parameter 'MatrixName' ('{matrix_name}') must be a valid variable name"
            ));
        }
        let timeseries = p.choice("SaveFormat", &["Timeseries", "Array"])? == 0;
        let decimation = {
            let x = p.scalar("Decimation")?;
            if x >= 1. && x.fract() == 0. && x <= 1e9 {
                x as usize
            } else {
                return Err("parameter 'Decimation' must be a positive whole number".into());
            }
        };
        let rate = p.sample_time("SampleTime")?;
        if matches!(rate, SampleTime::Constant) {
            return Err(
                "parameter 'SampleTime': constant (inf) sample time is not supported for To File; use -1, 0, or a positive discrete sample time"
                    .into(),
            );
        }
        Ok(Self {
            filename,
            matrix_name,
            timeseries,
            rate,
            dims: Dims::SCALAR,
            log: FileLogger::new(decimation),
        })
    }
}

impl SimBlock for ToFile {
    fn ports(&self) -> Ports {
        Ports::sink(1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        if !self.timeseries && inputs[0].rows() > 1 && inputs[0].cols() > 1 {
            return Err(format!(
                "SaveFormat 'Array' supports scalar and 1-D vector signals only; the input has dimensions {}. Use SaveFormat 'Timeseries'.",
                inputs[0]
            ));
        }
        self.dims = inputs[0];
        self.log.width = self.dims.len();
        Ok(Vec::new())
    }
    fn out_complex(&self, inputs: &[bool]) -> Option<R<Vec<bool>>> {
        if !self.timeseries && inputs.first().copied().unwrap_or(false) {
            return Some(Err(
                "SaveFormat 'Array' supports real signals only; use SaveFormat 'Timeseries' for complex signals"
                    .into(),
            ));
        }
        Some(Ok(Vec::new()))
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.log.limit = run.max_log_values;
        Ok(())
    }
    fn outputs(&mut self, _c: &mut Ctx) -> R<()> {
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        self.log.push(c.t, c.u(0), c.u_im(0))
    }
    fn take_log(&mut self) -> Option<SinkLog> {
        Some(self.log.take(
            SinkKind::ToFile {
                filename: self.filename.clone(),
                matrix_name: self.matrix_name.clone(),
                timeseries: self.timeseries,
            },
            self.dims,
        ))
    }
}
