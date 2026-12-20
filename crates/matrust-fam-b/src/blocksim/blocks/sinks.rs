//! Sinks: root Outport (logged to yout), To Workspace, Scope and Terminator.
//! A logging sink keeps its own samples and hands them over after the run.
use super::Params;
use crate::blocksim::block::{
    Ctx, LogFormat, Ports, R, RunInfo, SampleTime, SimBlock, SinkKind, SinkLog,
};
use crate::blocksim::registry::valid_model_name;
use crate::blocksim::signal::{Dims, at};

/// Collects the samples of one signal.
struct Logger {
    /// Values per sample.
    width: usize,
    time: Vec<f64>,
    data: Vec<f64>,
    /// Imaginary parts of a complex signal (stage 2 q4), laid out as `data`.
    im: Vec<f64>,
    /// Every `decimation`-th sample hit is kept, starting with the first.
    decimation: usize,
    hits: usize,
    /// Keep only the most recent samples.
    keep: Option<usize>,
    /// Upper bound on the stored values.
    limit: usize,
}

impl Logger {
    fn new(decimation: usize, keep: Option<usize>) -> Self {
        Self {
            width: 1,
            time: Vec::new(),
            data: Vec::new(),
            im: Vec::new(),
            decimation: decimation.max(1),
            hits: 0,
            keep,
            limit: usize::MAX,
        }
    }

    /// Logs one sample; `u_im` is empty for a real signal.
    fn push(&mut self, t: f64, u: &[f64], u_im: &[f64]) -> R<()> {
        let take = self.hits.is_multiple_of(self.decimation);
        self.hits += 1;
        if !take {
            return Ok(());
        }
        // The oldest half goes once twice the kept count is stored.
        if let Some(keep) = self.keep
            && self.time.len() >= 2 * keep
        {
            self.trim(keep);
        }
        let parts = if u_im.is_empty() { 1 } else { 2 };
        if (self.time.len() + 1).saturating_mul(self.width.max(1) * parts) > self.limit {
            return Err(format!(
                "the logged data exceeds {} values; shorten the run, raise the step size or limit the data points",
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

    fn trim(&mut self, keep: usize) {
        let drop = self.time.len().saturating_sub(keep);
        self.time.drain(..drop);
        self.data.drain(..drop * self.width);
        if !self.im.is_empty() {
            self.im.drain(..drop * self.width);
        }
    }

    fn take(&mut self, kind: SinkKind, dims: Dims) -> SinkLog {
        if let Some(keep) = self.keep {
            self.trim(keep);
        }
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

/// A positive whole number.
fn count(p: &mut Params, name: &str) -> R<usize> {
    let x = p.scalar(name)?;
    if x >= 1. && x.fract() == 0. && x <= 1e9 {
        Ok(x as usize)
    } else {
        Err(format!(
            "parameter '{name}' must be a positive whole number"
        ))
    }
}

/// Root Outport: its input is logged at every major step as column(s) of
/// yout.
pub struct Outport {
    port: usize,
    dims: Dims,
    log: Logger,
}

impl Outport {
    pub fn new(p: &mut Params) -> R<Self> {
        Ok(Self {
            port: count(p, "Port")?,
            dims: Dims::SCALAR,
            log: Logger::new(1, None),
        })
    }
}

impl SimBlock for Outport {
    fn ports(&self) -> Ports {
        Ports::sink(1)
    }
    fn sample_time(&self) -> SampleTime {
        // One sample per row of tout, whatever drives the port.
        SampleTime::FixedInMinorStep
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.dims = inputs[0];
        self.log.width = self.dims.len();
        Ok(Vec::new())
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.log.limit = run.max_log_values;
        Ok(())
    }
    fn outputs(&mut self, _c: &mut Ctx) -> R<()> {
        Ok(())
    }
    fn out_complex(&self, _inputs: &[bool]) -> Option<R<Vec<bool>>> {
        // Logs both parts of a complex input (stage 2 q4).
        Some(Ok(Vec::new()))
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        self.log.push(c.t, c.u(0), c.u_im(0))
    }
    fn take_log(&mut self) -> Option<SinkLog> {
        Some(
            self.log
                .take(SinkKind::Outport { port: self.port }, self.dims),
        )
    }
}

/// To Workspace: logs its input at its sample hits into a variable.
pub struct ToWorkspace {
    variable: String,
    format: LogFormat,
    stack_rows: bool,
    rate: SampleTime,
    dims: Dims,
    log: Logger,
}

impl ToWorkspace {
    pub fn new(p: &mut Params) -> R<Self> {
        let variable = p.text("VariableName")?.trim().to_string();
        if !valid_model_name(&variable) {
            return Err(format!(
                "parameter 'VariableName' ('{variable}') must be a valid variable name"
            ));
        }
        let format = match p.choice(
            "SaveFormat",
            &["Timeseries", "Structure With Time", "Structure", "Array"],
        )? {
            0 => LogFormat::Timeseries,
            1 => LogFormat::StructureWithTime,
            2 => LogFormat::Structure,
            _ => LogFormat::Array,
        };
        let stack_rows = p.choice(
            "Save2DSignal",
            &[
                "3-D array (concatenate along third dimension)",
                "2-D array (concatenate along first dimension)",
            ],
        )? == 1;
        let limit = p.scalar("MaxDataPoints")?;
        let keep = if limit == f64::INFINITY {
            None
        } else if limit >= 1. && limit.fract() == 0. && limit <= 1e9 {
            Some(limit as usize)
        } else {
            return Err("parameter 'MaxDataPoints' must be inf or a positive whole number".into());
        };
        Ok(Self {
            variable,
            format,
            stack_rows,
            rate: p.sample_time("SampleTime")?,
            dims: Dims::SCALAR,
            log: Logger::new(count(p, "Decimation")?, keep),
        })
    }
}

impl SimBlock for ToWorkspace {
    fn ports(&self) -> Ports {
        Ports::sink(1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.dims = inputs[0];
        self.log.width = self.dims.len();
        Ok(Vec::new())
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.log.limit = run.max_log_values;
        Ok(())
    }
    fn outputs(&mut self, _c: &mut Ctx) -> R<()> {
        Ok(())
    }
    fn out_complex(&self, _inputs: &[bool]) -> Option<R<Vec<bool>>> {
        // Logs both parts of a complex input (stage 2 q4).
        Some(Ok(Vec::new()))
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        self.log.push(c.t, c.u(0), c.u_im(0))
    }
    fn take_log(&mut self) -> Option<SinkLog> {
        Some(self.log.take(
            SinkKind::ToWorkspace {
                variable: self.variable.clone(),
                format: self.format,
                stack_rows: self.stack_rows,
            },
            self.dims,
        ))
    }
}

/// Scope and Terminator: accept their inputs and keep nothing.
pub struct Ignore {
    inputs: usize,
    rate: SampleTime,
}

impl Ignore {
    pub fn scope(p: &mut Params) -> R<Self> {
        Ok(Self {
            inputs: p.rec.counts()?.inputs,
            rate: p.sample_time("SampleTime")?,
        })
    }
    pub fn terminator() -> Self {
        Self {
            inputs: 1,
            rate: SampleTime::Inherited,
        }
    }
}

impl SimBlock for Ignore {
    fn ports(&self) -> Ports {
        Ports::sink(self.inputs)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(Vec::new())
    }
    fn outputs(&mut self, _c: &mut Ctx) -> R<()> {
        Ok(())
    }
}

/// XY Graph sink: two scalar inputs (port 1 = X, port 2 = Y); validates its
/// axis limits and sample time while Live captures both inputs for plotting.
pub struct XyGraph {
    rate: SampleTime,
}

impl XyGraph {
    pub fn new(p: &mut Params) -> R<Self> {
        let xmin = p.scalar("xmin")?;
        let xmax = p.scalar("xmax")?;
        if !xmin.is_finite() || !xmax.is_finite() || xmin >= xmax {
            return Err("XY Graph requires finite xmin < xmax".into());
        }
        let ymin = p.scalar("ymin")?;
        let ymax = p.scalar("ymax")?;
        if !ymin.is_finite() || !ymax.is_finite() || ymin >= ymax {
            return Err("XY Graph requires finite ymin < ymax".into());
        }
        Ok(Self {
            rate: p.sample_time("st")?,
        })
    }
}

impl SimBlock for XyGraph {
    fn ports(&self) -> Ports {
        Ports::sink(2)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        if inputs.len() != 2 || inputs[0].len() != 1 || inputs[1].len() != 1 {
            return Err("XY Graph inputs must be scalar".into());
        }
        Ok(Vec::new())
    }
    fn outputs(&mut self, _c: &mut Ctx) -> R<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::block;
    use super::*;

    // To Workspace page: Decimation n keeps every n-th sample; "Limit data
    // points to last" keeps the most recent ones.
    #[test]
    fn the_logger_decimates_and_keeps_the_last_points() {
        let mut log = Logger::new(2, Some(3));
        log.width = 2;
        for k in 0..20 {
            log.push(f64::from(k), &[f64::from(k), -f64::from(k)], &[])
                .unwrap();
        }
        let out = log.take(SinkKind::Outport { port: 1 }, Dims::Vector(2));
        assert_eq!(out.time, [14., 16., 18.]);
        assert_eq!(out.data, [14., -14., 16., -16., 18., -18.]);
        let mut log = Logger::new(1, None);
        log.limit = 2;
        log.push(0., &[1.], &[]).unwrap();
        log.push(1., &[1.], &[]).unwrap();
        assert!(
            log.push(2., &[1.], &[])
                .unwrap_err()
                .contains("exceeds 2 values")
        );
    }

    #[test]
    fn to_workspace_formats() {
        let path = "simulink/Sinks/To Workspace";
        // The default: a timeseries named simout.
        let mut b = block(path, &[]).unwrap();
        assert_eq!(
            b.take_log().unwrap().kind,
            SinkKind::ToWorkspace {
                variable: "simout".into(),
                format: LogFormat::Timeseries,
                stack_rows: false
            }
        );
        let mut b = block(path, &[("SaveFormat", "Array"), ("VariableName", "v")]).unwrap();
        b.dims(&[Dims::Vector(2)]).unwrap();
        let log = b.take_log().unwrap();
        assert_eq!(
            log.kind,
            SinkKind::ToWorkspace {
                variable: "v".into(),
                format: LogFormat::Array,
                stack_rows: false
            }
        );
        assert_eq!(log.dims, Dims::Vector(2));
        let e = block(path, &[("SaveFormat", "Array"), ("VariableName", "1x")]).err();
        assert!(e.unwrap().contains("valid variable name"));
        let e = block(path, &[("SaveFormat", "Array"), ("Decimation", "0")]).err();
        assert!(e.unwrap().contains("'Decimation'"));
    }
}
