//! Results of a run: tout, yout (the root Outports, saved per the model's
//! SaveFormat; a dataset by default), xout (the continuous states, with
//! SaveState 'on'), logsout (the signals with DataLogging 'on') and the To
//! Workspace variables. [`collect`] shapes what the run logged into arrays,
//! timeseries and [`Dataset`]s; the interpreter makes objects of the last
//! two and holds everything in a `Simulink.SimulationOutput`.
use super::block::{LogFormat, SinkKind, SinkLog};
use super::compile::{Compiled, RunConfig, SaveFormat};
use super::diagram::{Diagram, PortKind, PortRef};
use super::registry::valid_model_name;
use super::signal::{DType, Dims};
use super::solve::{Probes, SimResult};
use crate::engine::timeseries::Timeseries;
use crate::{Array, CharacterRow, Matrix, Result, StructArray};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub const CLASS: &str = "Simulink.SimulationOutput";
pub const DATASET_CLASS: &str = "Simulink.SimulationData.Dataset";
/// The properties every simulation output has besides its logged variables.
const ERROR_MESSAGE: &str = "ErrorMessage";

/// What an element of a dataset holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementKind {
    /// A signal: a root Outport (yout) or a logged signal (logsout).
    Signal,
    /// The continuous states of one block (xout).
    State,
}

impl ElementKind {
    pub fn class(self) -> &'static str {
        match self {
            ElementKind::Signal => "Simulink.SimulationData.Signal",
            ElementKind::State => "Simulink.SimulationData.State",
        }
    }
}

/// One element of a dataset.
#[derive(Clone, Debug)]
pub(crate) struct Element {
    pub kind: ElementKind,
    /// The signal name; for a root Outport without one, its block name.
    pub name: String,
    pub block_path: String,
    /// 'inport' for a root Outport (the port its signal enters), 'outport'
    /// for a logged signal; unused for states.
    pub port_type: &'static str,
    pub port_index: usize,
    pub values: Timeseries,
}

/// A logged dataset: yout, xout or logsout.
#[derive(Clone, Debug)]
pub(crate) struct Dataset {
    pub name: String,
    pub elements: Vec<Element>,
}

/// One logged variable of a run.
#[derive(Clone, Debug)]
pub(crate) enum Logged {
    Value(Array),
    Timeseries(Timeseries),
    Dataset(Dataset),
}

/// A signal with DataLogging 'on'.
#[derive(Clone, Debug)]
struct LoggedSignal {
    name: String,
    block_path: String,
    port_index: usize,
    dims: Dims,
    /// The output number (0-based) under which the live traces show it: the
    /// port, or past the ordinary outputs for a state port.
    output: usize,
}

/// What a run logs besides its sinks and how its datasets are named: read
/// from the diagram and the compiled model before the run.
#[derive(Clone, Debug, Default)]
pub(crate) struct LogSetup {
    /// The signals and states the solver logs at every major step.
    pub probes: Probes,
    /// One per probed signal.
    signals: Vec<LoggedSignal>,
    /// SignalLoggingName.
    logging_name: String,
    /// With SaveState 'on': (block path, its part of the state vector) of
    /// each block with continuous states.
    states: Option<Vec<(String, Range<usize>)>>,
    /// StateSaveName.
    state_name: String,
    /// (Outport block path, element name): the name of the signal entering
    /// the block, or the block name.
    outports: Vec<(String, String)>,
}

impl LogSetup {
    /// The logged signals as the live traces need them: (path of the block
    /// the signal leaves, its 0-based output, node and output of the compiled
    /// model that carry it).
    pub fn logged(&self) -> impl Iterator<Item = (&str, usize, (usize, usize))> {
        self.signals
            .iter()
            .zip(&self.probes.signals)
            .map(|(s, &at)| (s.block_path.as_str(), s.output, at))
    }

    /// Logs the signal `name` that leaves output `port` (1-based) of
    /// `block_path`, carried by `at`, if the model has that output.
    fn log(
        &mut self,
        model: &Compiled,
        (block_path, port, output): (String, usize, usize),
        name: String,
        at: (usize, usize),
    ) -> Result<()> {
        let node = model.nodes.get(at.0);
        if node.and_then(|n| n.out_complex.get(at.1)) == Some(&true) {
            return Err(format!(
                "Error in '{block_path}': logging the complex signal of output {port} (DataLogging 'on') is not supported yet; log it with a root Outport and SaveFormat 'Array'."
            ));
        }
        if let Some(dims) = node.and_then(|n| n.out_dims.get(at.1)) {
            self.probes.signals.push(at);
            self.signals.push(LoggedSignal {
                name,
                block_path,
                port_index: port,
                dims: *dims,
                output,
            });
        }
        Ok(())
    }
}

/// The node and output of the compiled model behind a source port: a state
/// port is the output after the ordinary ones.
fn node_output(d: &Diagram, p: PortRef) -> (usize, usize) {
    let first = match p.kind {
        PortKind::State => d.blocks[p.block].ports.outport.len(),
        _ => 0,
    };
    (p.block, first + p.port - 1)
}

/// [`node_output`] of the signal at `p`. A From is virtual: its signal is the
/// Goto's source (its own node only holds 0; step-end review).
fn signal_source(d: &Diagram, p: PortRef) -> (usize, usize) {
    let from = d.blocks[p.block].block_type == "From";
    let src = from.then(|| super::blocks::r2::from_source(d, p.block));
    node_output(d, src.flatten().unwrap_or(p))
}

/// Reads SignalLogging, SignalLoggingName, SaveState and StateSaveName (with
/// the overrides of this run) and lists the signals with DataLogging 'on',
/// the blocks with continuous states and the names of the root Outports.
pub(crate) fn setup(
    d: &Diagram,
    overrides: &[(String, String)],
    model: &Compiled,
) -> Result<LogSetup> {
    let text = |name: &str| -> &str {
        overrides
            .iter()
            .rev()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .or_else(|| d.config_key(name).map(|key| d.config[key].as_str()))
            .unwrap_or("")
            .trim()
    };
    let invalid = |name: &str, why: &str| {
        format!(
            "Invalid setting '{}' for parameter '{name}' of model '{}': {why}",
            text(name),
            d.name
        )
    };
    let flag = |name: &str| -> Result<bool> {
        let t = text(name);
        if t.eq_ignore_ascii_case("on") {
            Ok(true)
        } else if t.eq_ignore_ascii_case("off") {
            Ok(false)
        } else {
            Err(invalid(name, "use 'on' or 'off'."))
        }
    };
    let variable = |name: &str| -> Result<String> {
        let t = text(name);
        if valid_model_name(t) {
            Ok(t.to_string())
        } else {
            Err(invalid(name, "use a valid variable name."))
        }
    };
    let mut setup = LogSetup {
        logging_name: variable("SignalLoggingName")?,
        state_name: variable("StateSaveName")?,
        ..LogSetup::default()
    };
    let logging = flag("SignalLogging")?;
    for (b, rec) in d.blocks.iter().enumerate() {
        if rec.block_type == "Outport" && rec.parent.is_empty() {
            let into = PortRef {
                block: b,
                port: 1,
                kind: PortKind::Inport,
            };
            let signal = d
                .line_into(into)
                .map(|l| d.signal(d.lines[l].src).name)
                .filter(|name| !name.is_empty());
            setup
                .outports
                .push((d.block_path(b), signal.unwrap_or_else(|| rec.name.clone())));
        }
        if !logging || rec.ports.signals.is_empty() {
            continue;
        }
        let outputs = rec.ports.outport.len();
        for (kind, count) in [
            (PortKind::Outport, outputs),
            (PortKind::State, rec.ports.state.len()),
        ] {
            for port in 1..=count {
                let own = PortRef {
                    block: b,
                    port,
                    kind,
                };
                let props = d.signal(own);
                if props.logged {
                    let shown = (d.block_path(b), port, node_output(d, own).1);
                    setup.log(model, shown, props.name, signal_source(d, own))?;
                }
            }
        }
    }
    // The signals that leave a subsystem, whose block the run no longer has.
    if logging {
        for s in &d.borders.logged {
            let shown = (s.block_path.clone(), s.port, s.port - 1);
            setup.log(model, shown, s.name.clone(), signal_source(d, s.src))?;
        }
    }
    if flag("SaveState")? {
        if model.config.save_format != SaveFormat::Dataset {
            return Err(format!(
                "SaveState 'on' saves the states of '{0}' as a dataset: set SaveFormat to 'Dataset' (the states cannot be saved as an array or a structure yet).",
                d.name
            ));
        }
        setup.probes.states = true;
        setup.states = Some(
            model
                .nodes
                .iter()
                .filter(|node| !node.xc.is_empty())
                .map(|node| (node.path.clone(), node.xc.clone()))
                .collect(),
        );
    }
    Ok(setup)
}

/// The logged variables of one run, in the order they were created.
#[derive(Clone, Debug)]
pub struct SimulationOutput {
    vars: Vec<(String, Array)>,
    /// The class shown for each variable: an object (a dataset, a
    /// timeseries) is held as an opaque array.
    classes: Vec<&'static str>,
}

impl SimulationOutput {
    /// `vars`: (name, value, class of a value that is an object).
    pub fn new(vars: Vec<(String, Array, Option<&'static str>)>) -> Self {
        let classes = vars
            .iter()
            .map(|(_, value, class)| class.unwrap_or_else(|| value.class()))
            .collect();
        Self {
            vars: vars.into_iter().map(|(n, v, _)| (n, v)).collect(),
            classes,
        }
    }
    pub fn vars(&self) -> &[(String, Array)] {
        &self.vars
    }
    /// A logged variable.
    pub fn get(&self, name: &str) -> Option<&Array> {
        self.vars.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
    /// Names of the logged variables, sorted as `who` lists them.
    pub fn who(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.vars.iter().map(|(n, _)| n.as_str()).collect();
        names.sort_unstable();
        names
    }
    /// Property names: the logged variables, then ErrorMessage.
    pub fn properties(&self) -> Vec<&str> {
        self.vars
            .iter()
            .map(|(n, _)| n.as_str())
            .chain([ERROR_MESSAGE])
            .collect()
    }
    pub fn property(&self, name: &str, cancel: &AtomicBool) -> Result<Array> {
        if let Some(v) = self.get(name) {
            return Ok(v.clone());
        }
        if name == ERROR_MESSAGE {
            return Ok(Array::Character(CharacterRow::from_text("", cancel)?));
        }
        Err(format!(
            "Unrecognized method, property, or field '{name}' for class '{CLASS}'. The logged variables are: {}.",
            self.who().join(", ")
        ))
    }
    pub fn bytes(&self) -> usize {
        self.vars.iter().map(|(n, v)| n.len() + v.bytes()).sum()
    }
    /// The display text: one line per property with its size and class.
    pub fn body(&self) -> String {
        let line =
            |name: &str, size: String, class: &str| format!("{name:>23}: [{size} {class}] \n");
        let mut text = format!("  {CLASS}:\n\n");
        for ((name, value), class) in self.vars.iter().zip(&self.classes) {
            let size = value
                .dims()
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join("x");
            text.push_str(&line(name, size, class));
        }
        text.push('\n');
        text.push_str(&line(ERROR_MESSAGE, "0x0".into(), "char"));
        text
    }
}

fn chars(s: &str, cancel: &AtomicBool) -> Result<Array> {
    Ok(Array::Character(CharacterRow::from_text(s, cancel)?))
}

fn column(v: &[f64]) -> Result<Array> {
    Ok(Array::Numeric(Matrix::from_column_slice(v.len(), 1, v)?))
}

fn structure(
    rows: usize,
    cols: usize,
    names: &[&str],
    slots: Vec<Array>,
    cancel: &AtomicBool,
) -> Result<Array> {
    Ok(Array::Struct(StructArray::from_slots(
        rows,
        cols,
        names.iter().map(|n| (*n).to_string()).collect(),
        slots.into_iter().map(Arc::new).collect(),
        cancel,
    )?))
}

/// Appends the samples of a 1-D signal as columns: one row per sample.
fn push_columns(log: &SinkLog, data: &mut Vec<f64>) {
    let (w, n) = (log.dims.len(), log.time.len());
    for j in 0..w {
        data.extend((0..n).map(|k| log.data[k * w + j]));
    }
}

/// `n` samples of one signal, stored one after another in `samples`, as an
/// array: N-by-width for a 1-D signal; for a matrix signal rows-by-cols-by-N,
/// or (N*rows)-by-cols when `stack_rows`.
fn stacked(dims: Dims, n: usize, samples: &[f64], stack_rows: bool) -> Result<Matrix> {
    match dims {
        Dims::Vector(w) => {
            let mut data = Vec::with_capacity(n * w);
            for j in 0..w {
                data.extend((0..n).map(|k| samples[k * w + j]));
            }
            Matrix::from_column_vec(n, w, data)
        }
        Dims::Matrix(r, c) if stack_rows => {
            let mut data = Vec::with_capacity(n * r * c);
            for j in 0..c {
                for k in 0..n {
                    data.extend_from_slice(&samples[k * r * c + j * r..][..r]);
                }
            }
            Matrix::from_column_vec(n * r, c, data)
        }
        Dims::Matrix(r, c) => Matrix::from_column_slice(r, c * n, samples)?.with_dims(&[r, c, n]),
    }
}

/// The samples of one sink, see [`stacked`], in the signal's data type.
fn values(log: &SinkLog, stack_rows: bool, cancel: &AtomicBool) -> Result<Array> {
    if !log.im.is_empty() {
        // A complex signal (stage 2 q4): both parts stacked alike.
        let n = log.time.len();
        let re = stacked(log.dims, n, &log.data, stack_rows)?;
        let im = stacked(log.dims, n, &log.im, stack_rows)?;
        return Ok(Array::Complex(crate::ComplexMatrix::from_parts(
            &re, &im, cancel,
        )?));
    }
    typed(
        stacked(log.dims, log.time.len(), &log.data, stack_rows)?,
        log.dtype,
        cancel,
    )
}

/// Logged values (already in the range of `dtype`) as an array of that
/// class: logical for boolean, `single` and integer classes typed.
fn typed(m: Matrix, dtype: DType, cancel: &AtomicBool) -> Result<Array> {
    let dims = m.dims().into_owned();
    Ok(match dtype {
        DType::Double => Array::Numeric(m),
        DType::Boolean => {
            let flat = Matrix::from_column_slice(m.rows(), m.len() / m.rows().max(1), m.data())?;
            Array::Logical(crate::LogicalMatrix::from_numeric(&flat, cancel)?.with_dims(&dims)?)
        }
        DType::Typed(class) => Array::Typed(
            crate::TypedArray::from_reals(
                class,
                m.rows(),
                m.len() / m.rows().max(1),
                m.data().iter().copied(),
            )?
            .with_dims(&dims)?,
        ),
    })
}

/// Timeseries logging keeps real values only (stage 2 q4).
fn no_complex_series(path: &str, log: &SinkLog) -> Result<()> {
    if log.im.is_empty() {
        return Ok(());
    }
    Err(format!(
        "The signal at '{path}' is complex: logging it as a timeseries or a dataset is not supported yet; use SaveFormat 'Array' or 'Structure With Time'."
    ))
}

/// The timeseries of a signal sampled at `time`: one row per sample for a
/// 1-D signal, the samples of a matrix signal along the third dimension.
fn series(name: &str, time: &[f64], dims: Dims, samples: &[f64]) -> Result<Timeseries> {
    let n = time.len();
    if samples.len() != n.saturating_mul(dims.len()) {
        return Err(format!(
            "The log of '{name}' holds {} values for {n} time points.",
            samples.len()
        ));
    }
    let shape = match dims {
        Dims::Vector(_) => None,
        Dims::Matrix(r, c) => Some([r, c]),
    };
    Timeseries::logged(name, time, stacked(dims, n, samples, false)?, shape)
}

/// The `dimensions` field of a structure: the width, or [rows cols].
fn dimensions(dims: Dims) -> Result<Array> {
    Ok(Array::Numeric(match dims {
        Dims::Vector(w) => Matrix::scalar(w as f64),
        Dims::Matrix(r, c) => Matrix::from_column_slice(1, 2, &[r as f64, c as f64])?,
    }))
}

fn time_field(log_time: &[f64], with_time: bool) -> Result<Array> {
    if with_time {
        column(log_time)
    } else {
        Ok(Array::Numeric(Matrix::filled(0, 0, 0.)?))
    }
}

/// yout as a dataset: one signal element per root Outport, named after the
/// signal entering the block or, without one, after the block.
fn output_dataset(name: &str, ports: &[&(String, SinkLog)], setup: &LogSetup) -> Result<Dataset> {
    let mut elements = Vec::with_capacity(ports.len());
    for (path, log) in ports {
        let element = setup
            .outports
            .iter()
            .find(|(p, _)| p == path)
            .map_or(path.as_str(), |(_, n)| n.as_str());
        no_complex_series(path, log)?;
        elements.push(Element {
            kind: ElementKind::Signal,
            name: element.to_string(),
            block_path: path.clone(),
            port_type: "inport",
            port_index: 1,
            values: series(element, &log.time, log.dims, &log.data)?,
        });
    }
    Ok(Dataset {
        name: name.to_string(),
        elements,
    })
}

/// logsout: one signal element per signal with DataLogging 'on'.
fn signal_dataset(setup: &LogSetup, result: &SimResult) -> Result<Dataset> {
    let mut elements = Vec::with_capacity(setup.signals.len());
    for (signal, samples) in setup.signals.iter().zip(&result.signals) {
        elements.push(Element {
            kind: ElementKind::Signal,
            name: signal.name.clone(),
            block_path: signal.block_path.clone(),
            port_type: "outport",
            port_index: signal.port_index,
            values: series(&signal.name, &result.tout, signal.dims, samples)?,
        });
    }
    Ok(Dataset {
        name: setup.logging_name.clone(),
        elements,
    })
}

/// xout: one state element per block with continuous states, its states
/// side by side over the time points.
fn state_dataset(
    setup: &LogSetup,
    states: &[(String, Range<usize>)],
    result: &SimResult,
) -> Result<Dataset> {
    let n = result.tout.len();
    // Every time point logged all the states.
    let row = result.states.len().checked_div(n).unwrap_or(0);
    let mut elements = Vec::with_capacity(states.len());
    for (path, range) in states {
        let mut samples = Vec::with_capacity(n * range.len());
        for k in 0..n {
            let at = k * row;
            let part = result
                .states
                .get(at + range.start..at + range.end)
                .ok_or_else(|| format!("The state log of '{path}' is incomplete."))?;
            samples.extend_from_slice(part);
        }
        elements.push(Element {
            kind: ElementKind::State,
            name: String::new(),
            block_path: path.clone(),
            port_type: "",
            port_index: 1,
            values: series("", &result.tout, Dims::Vector(range.len()), &samples)?,
        });
    }
    Ok(Dataset {
        name: setup.state_name.clone(),
        elements,
    })
}

/// yout for the root Outports (sorted by port number) as an array or a
/// structure.
fn outputs(
    format: SaveFormat,
    ports: &[&(String, SinkLog)],
    tout: &[f64],
    cancel: &AtomicBool,
) -> Result<Array> {
    match format {
        SaveFormat::Array => {
            let n = tout.len();
            let mut data = Vec::new();
            for (path, log) in ports {
                if !matches!(log.dims, Dims::Vector(_)) {
                    return Err(format!(
                        "SaveFormat 'Array' saves scalar and vector outputs only; the signal at '{path}' has dimensions {}. Use SaveFormat 'StructureWithTime'.",
                        log.dims
                    ));
                }
                push_columns(log, &mut data);
            }
            let width = data.len().checked_div(n).unwrap_or(0);
            let m = Matrix::from_column_vec(n, width, data)?;
            if ports.iter().any(|(_, l)| !l.im.is_empty()) {
                // Complex ports (stage 2 q4): one complex array, the
                // imaginary columns of a real port 0.
                let mut im = Vec::with_capacity(n * width);
                for (_, log) in ports {
                    if log.im.is_empty() {
                        im.extend(std::iter::repeat_n(0., n * log.dims.len()));
                    } else {
                        let parts = SinkLog {
                            data: log.im.clone(),
                            ..(*log).clone()
                        };
                        push_columns(&parts, &mut im);
                    }
                }
                let im = Matrix::from_column_vec(n, width, im)?;
                return Ok(Array::Complex(crate::ComplexMatrix::from_parts(
                    &m, &im, cancel,
                )?));
            }
            // One array holds every port: typed when all ports share a type.
            let dtype = ports.first().map_or(DType::Double, |(_, l)| l.dtype);
            if ports.iter().all(|(_, l)| l.dtype == dtype) {
                typed(m, dtype, cancel)
            } else {
                Ok(Array::Numeric(m))
            }
        }
        _ => {
            let mut slots = Vec::with_capacity(ports.len() * 4);
            for (path, log) in ports {
                slots.extend([
                    values(log, false, cancel)?,
                    dimensions(log.dims)?,
                    chars("", cancel)?,
                    chars(path, cancel)?,
                ]);
            }
            let signals = structure(
                1,
                ports.len(),
                &["values", "dimensions", "label", "blockName"],
                slots,
                cancel,
            )?;
            structure(
                1,
                1,
                &["time", "signals"],
                vec![
                    time_field(tout, format == SaveFormat::StructureWithTime)?,
                    signals,
                ],
                cancel,
            )
        }
    }
}

/// The variable of one To Workspace block.
fn to_workspace(
    path: &str,
    log: &SinkLog,
    format: LogFormat,
    stack_rows: bool,
    cancel: &AtomicBool,
) -> Result<Array> {
    if format == LogFormat::Array {
        return values(log, stack_rows, cancel);
    }
    let signals = structure(
        1,
        1,
        &["values", "dimensions", "label"],
        vec![
            values(log, stack_rows, cancel)?,
            dimensions(log.dims)?,
            chars("", cancel)?,
        ],
        cancel,
    )?;
    structure(
        1,
        1,
        &["time", "signals", "blockName"],
        vec![
            time_field(&log.time, format == LogFormat::StructureWithTime)?,
            signals,
            chars(path, cancel)?,
        ],
        cancel,
    )
}

/// Builds the logged variables of a run: the time vector, the outputs of
/// the root Outports (when there are any), the states (SaveState 'on'), the
/// logged signals (when there are any) and one variable per To Workspace
/// block.
pub(crate) fn collect(
    config: &RunConfig,
    setup: &LogSetup,
    result: &SimResult,
    cancel: &AtomicBool,
) -> Result<Vec<(String, Logged)>> {
    let mut vars: Vec<(String, Logged)> = Vec::new();
    let mut add = |name: &str, value: Logged, what: &str| -> Result<()> {
        if vars.iter().any(|(n, _)| n == name) {
            return Err(format!(
                "The variable name '{name}' ({what}) is used for more than one logged variable; rename one of them."
            ));
        }
        vars.push((name.to_string(), value));
        Ok(())
    };
    if config.save_time {
        add(
            &config.time_name,
            Logged::Value(column(&result.tout)?),
            "TimeSaveName",
        )?;
    }
    let mut ports: Vec<&(String, SinkLog)> = result
        .logs
        .iter()
        .filter(|(_, log)| matches!(log.kind, SinkKind::Outport { .. }))
        .collect();
    ports.sort_by_key(|(_, log)| match log.kind {
        SinkKind::Outport { port } => port,
        SinkKind::ToWorkspace { .. } | SinkKind::ToFile { .. } => 0,
    });
    if config.save_output && !ports.is_empty() {
        let yout = if config.save_format == SaveFormat::Dataset {
            Logged::Dataset(output_dataset(&config.output_name, &ports, setup)?)
        } else {
            Logged::Value(outputs(config.save_format, &ports, &result.tout, cancel)?)
        };
        add(&config.output_name, yout, "OutputSaveName")?;
    }
    if let Some(states) = &setup.states {
        add(
            &setup.state_name,
            Logged::Dataset(state_dataset(setup, states, result)?),
            "StateSaveName",
        )?;
    }
    if !setup.signals.is_empty() {
        add(
            &setup.logging_name,
            Logged::Dataset(signal_dataset(setup, result)?),
            "SignalLoggingName",
        )?;
    }
    for (path, log) in &result.logs {
        if let SinkKind::ToWorkspace {
            variable,
            format,
            stack_rows,
        } = &log.kind
        {
            let value = if *format == LogFormat::Timeseries {
                no_complex_series(path, log)?;
                Logged::Timeseries(series("", &log.time, log.dims, &log.data)?)
            } else {
                Logged::Value(to_workspace(path, log, *format, *stack_rows, cancel)?)
            };
            add(variable, value, &format!("To Workspace block '{path}'"))?;
        }
    }
    Ok(vars)
}

/// Normalizes a resolved `To File` target path for duplicate-target detection
/// (resolving `.`/`..` lexically and canonicalizing an existing parent folder).
fn normalized_target_key(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::{Component, PathBuf};
    let mut norm = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(norm.components().next_back(), Some(Component::Normal(_))) {
                    norm.pop();
                } else {
                    norm.push(comp);
                }
            }
            other => norm.push(other),
        }
    }
    let resolved = if let (Some(parent), Some(name)) = (norm.parent(), norm.file_name()) {
        if let Ok(canon_parent) = parent.canonicalize() {
            canon_parent.join(name)
        } else {
            norm
        }
    } else {
        norm
    };
    #[cfg(windows)]
    {
        PathBuf::from(resolved.to_string_lossy().to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        resolved
    }
}

/// Validates before a run that no two `To File` blocks in `d` resolve to the
/// same output file.
pub(crate) fn check_to_file_targets(
    d: &Diagram,
    mut resolve_path: impl FnMut(&str) -> Result<std::path::PathBuf>,
) -> Result<()> {
    let mut seen: std::collections::BTreeMap<std::path::PathBuf, String> =
        std::collections::BTreeMap::new();
    for (i, rec) in d.blocks.iter().enumerate() {
        if rec.block_type != "ToFile" {
            continue;
        }
        let path = d.block_path(i);
        let filename = rec.param("Filename").unwrap_or("").trim();
        let target = resolve_path(filename)
            .map_err(|e| format!("Error in '{path}': cannot resolve To File '{filename}': {e}"))?;
        let key = normalized_target_key(&target);
        if let Some(prev) = seen.insert(key, path.clone()) {
            return Err(format!(
                "Error in '{path}': To File target '{}' is already used by '{prev}'; each To File block must write to a distinct file.",
                target.display()
            ));
        }
    }
    Ok(())
}

/// Writes the `.mat` files logged by `To File` blocks after a successful run
/// (stage 4 s4f). Relative filenames are resolved by `resolve_path` against
/// the engine's current folder (`file_directory`), rejecting duplicate targets
/// before writing any file and overwriting each existing file atomically.
pub(crate) fn write_to_files(
    result: &SimResult,
    mut resolve_path: impl FnMut(&str) -> Result<std::path::PathBuf>,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut seen: std::collections::BTreeMap<std::path::PathBuf, String> =
        std::collections::BTreeMap::new();
    let mut pending: Vec<(&str, std::path::PathBuf, &str, Array)> = Vec::new();
    for (path, log) in &result.logs {
        let SinkKind::ToFile {
            filename,
            matrix_name,
            timeseries,
        } = &log.kind
        else {
            continue;
        };
        let target = resolve_path(filename)
            .map_err(|e| format!("Error in '{path}': cannot resolve To File '{filename}': {e}"))?;
        let key = normalized_target_key(&target);
        if let Some(prev) = seen.insert(key, path.clone()) {
            return Err(format!(
                "Error in '{path}': To File target '{}' is already used by '{prev}'; each To File block must write to a distinct file.",
                target.display()
            ));
        }
        let payload = if *timeseries {
            structure(
                1,
                1,
                &["Name", "Time", "Data"],
                vec![
                    chars(matrix_name, cancel)?,
                    column(&log.time)?,
                    values(log, false, cancel)?,
                ],
                cancel,
            )
            .map_err(|e| format!("Error in '{path}': cannot build To File timeseries: {e}"))?
        } else {
            if !log.im.is_empty() {
                return Err(format!(
                    "Error in '{path}': SaveFormat 'Array' supports real signals only; use SaveFormat 'Timeseries' for complex signals."
                ));
            }
            if log.dims.rows() > 1 && log.dims.cols() > 1 {
                return Err(format!(
                    "Error in '{path}': SaveFormat 'Array' supports scalar and 1-D vector signals only; the input has dimensions {}. Use SaveFormat 'Timeseries'.",
                    log.dims
                ));
            }
            let width = log.dims.len();
            let n = log.time.len();
            let rows = 1 + width;
            let mut col_major = Vec::with_capacity(rows.saturating_mul(n));
            for k in 0..n {
                col_major.push(log.time[k]);
                col_major.extend_from_slice(&log.data[k * width..(k + 1) * width]);
            }
            let mat = Matrix::from_column_vec(rows, n, col_major)
                .map_err(|e| format!("Error in '{path}': cannot build To File array: {e}"))?;
            Array::Numeric(mat)
        };
        pending.push((path.as_str(), target, matrix_name.as_str(), payload));
    }
    for (path, target, matrix_name, payload) in pending {
        let mut variables = std::collections::BTreeMap::new();
        variables.insert(matrix_name.to_string(), payload);
        crate::files::save_array_workspace(&target, &variables, cancel).map_err(|e| {
            format!(
                "Error in '{path}': cannot write To File '{}': {e}",
                target.display()
            )
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(kind: SinkKind, dims: Dims, time: &[f64], data: &[f64]) -> (String, SinkLog) {
        (
            "m/b".to_string(),
            SinkLog {
                kind,
                dims,
                time: time.to_vec(),
                data: data.to_vec(),
                dtype: DType::Double,
                im: Vec::new(),
            },
        )
    }

    fn config(format: SaveFormat) -> RunConfig {
        RunConfig {
            start: 0.,
            stop: 1.,
            solver: "ode4".into(),
            order: 4,
            step: 0.5,
            steps: 2,
            save_time: true,
            time_name: "tout".into(),
            save_output: true,
            output_name: "yout".into(),
            save_format: format,
            return_workspace_outputs: true,
            initial_state: None,
        }
    }

    fn result(tout: &[f64], logs: Vec<(String, SinkLog)>) -> SimResult {
        SimResult {
            tout: tout.to_vec(),
            logs,
            signals: Vec::new(),
            states: Vec::new(),
        }
    }

    fn numeric(a: &Array) -> (Vec<usize>, Vec<f64>) {
        match a {
            Array::Numeric(m) => (m.dims().to_vec(), m.data().to_vec()),
            other => panic!("not numeric: {}", other.class()),
        }
    }

    /// The variables of a run without objects, as the interpreter holds them.
    fn held(vars: Vec<(String, Logged)>) -> SimulationOutput {
        SimulationOutput::new(
            vars.into_iter()
                .map(|(name, value)| match value {
                    Logged::Value(a) => (name, a, None),
                    other => panic!("{name} is an object: {other:?}"),
                })
                .collect(),
        )
    }

    fn dataset(vars: &[(String, Logged)], name: &str) -> Dataset {
        match vars.iter().find(|(n, _)| n == name) {
            Some((_, Logged::Dataset(d))) => d.clone(),
            other => panic!("{name} is not a dataset: {other:?}"),
        }
    }

    #[test]
    fn array_format_puts_the_outports_side_by_side_in_port_order() {
        let cancel = AtomicBool::new(false);
        let t = [0., 0.5, 1.];
        let result = result(
            &t,
            vec![
                // Port 2 (width 2) is listed first; port 1 still comes first.
                log(
                    SinkKind::Outport { port: 2 },
                    Dims::Vector(2),
                    &t,
                    &[1., 2., 3., 4., 5., 6.],
                ),
                log(
                    SinkKind::Outport { port: 1 },
                    Dims::SCALAR,
                    &t,
                    &[7., 8., 9.],
                ),
            ],
        );
        let setup = LogSetup::default();
        let out = held(collect(&config(SaveFormat::Array), &setup, &result, &cancel).unwrap());
        assert_eq!(out.who(), ["tout", "yout"]);
        assert_eq!(numeric(out.get("tout").unwrap()), (vec![3, 1], t.to_vec()));
        assert_eq!(
            numeric(out.get("yout").unwrap()),
            (vec![3, 3], vec![7., 8., 9., 1., 3., 5., 2., 4., 6.])
        );
        let body = out.body();
        assert!(
            body.starts_with("  Simulink.SimulationOutput:\n\n"),
            "{body}"
        );
        assert!(
            body.contains("                   tout: [3x1 double] \n"),
            "{body}"
        );
        assert!(
            body.contains("           ErrorMessage: [0x0 char] \n"),
            "{body}"
        );
        assert_eq!(out.properties(), ["tout", "yout", "ErrorMessage"]);
        assert!(
            out.property("nope", &cancel)
                .unwrap_err()
                .contains("tout, yout")
        );
    }

    #[test]
    fn matrix_signals_stack_along_the_third_or_the_first_dimension() {
        let cancel = AtomicBool::new(false);
        let setup = LogSetup::default();
        let t = [0., 1.];
        // Two samples of a 2-by-2 signal: [1 3;2 4] and [5 7;6 8].
        let data = [1., 2., 3., 4., 5., 6., 7., 8.];
        let kind = |stack_rows| SinkKind::ToWorkspace {
            variable: "v".into(),
            format: LogFormat::Array,
            stack_rows,
        };
        let run = |stack_rows| {
            result(
                &t,
                vec![log(kind(stack_rows), Dims::Matrix(2, 2), &t, &data)],
            )
        };
        let out =
            held(collect(&config(SaveFormat::Dataset), &setup, &run(false), &cancel).unwrap());
        assert_eq!(
            numeric(out.get("v").unwrap()),
            (vec![2, 2, 2], data.to_vec())
        );
        let out = held(collect(&config(SaveFormat::Dataset), &setup, &run(true), &cancel).unwrap());
        // [1 3;2 4;5 7;6 8]
        assert_eq!(
            numeric(out.get("v").unwrap()),
            (vec![4, 2], vec![1., 2., 5., 6., 3., 4., 7., 8.])
        );
        // A matrix signal cannot be a column block of an Array-format yout.
        let result = result(
            &t,
            vec![log(
                SinkKind::Outport { port: 1 },
                Dims::Matrix(2, 2),
                &t,
                &data,
            )],
        );
        let e = collect(&config(SaveFormat::Array), &setup, &result, &cancel).unwrap_err();
        assert!(
            e.contains("[2x2]") && e.contains("StructureWithTime"),
            "{e}"
        );
    }

    #[test]
    fn duplicate_variable_names_are_refused() {
        let cancel = AtomicBool::new(false);
        let kind = SinkKind::ToWorkspace {
            variable: "tout".into(),
            format: LogFormat::Array,
            stack_rows: false,
        };
        let result = result(&[0.], vec![log(kind, Dims::SCALAR, &[0.], &[1.])]);
        let e = collect(
            &config(SaveFormat::Array),
            &LogSetup::default(),
            &result,
            &cancel,
        )
        .unwrap_err();
        assert!(e.contains("'tout'") && e.contains("'m/b'"), "{e}");
    }

    // Dataset format (the default): one signal element per root Outport in
    // port order; a 1-D signal has one row per sample, a matrix signal its
    // samples along the third dimension.
    #[test]
    fn dataset_format_gives_one_element_per_outport() {
        let cancel = AtomicBool::new(false);
        let t = [0., 0.5, 1.];
        let mut second = log(
            SinkKind::Outport { port: 2 },
            Dims::Matrix(1, 2),
            &t,
            &[1., 2., 3., 4., 5., 6.],
        );
        second.0 = "m/Out2".into();
        let mut first = log(SinkKind::Outport { port: 1 }, Dims::Vector(2), &t, &[7.; 6]);
        first.0 = "m/Out1".into();
        let setup = LogSetup {
            outports: vec![
                ("m/Out1".into(), "speed".into()),
                ("m/Out2".into(), "Out2".into()),
            ],
            ..LogSetup::default()
        };
        let vars = collect(
            &config(SaveFormat::Dataset),
            &setup,
            &result(&t, vec![second, first]),
            &cancel,
        )
        .unwrap();
        let yout = dataset(&vars, "yout");
        assert_eq!(yout.name, "yout");
        let names: Vec<&str> = yout.elements.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["speed", "Out2"]);
        let (a, b) = (&yout.elements[0], &yout.elements[1]);
        assert_eq!(
            (a.block_path.as_str(), a.port_type, a.port_index),
            ("m/Out1", "inport", 1)
        );
        assert_eq!(a.kind.class(), "Simulink.SimulationData.Signal");
        assert_eq!(a.values.name(), "speed");
        assert_eq!(a.values.time(), t);
        assert_eq!(a.values.data().dims().as_ref(), [3, 2]);
        assert!(a.values.is_time_first());
        assert_eq!(b.values.data().dims().as_ref(), [1, 2, 3]);
        assert_eq!(b.values.data().data(), [1., 2., 3., 4., 5., 6.]);
        assert!(!b.values.is_time_first());
    }

    // To Workspace 'Timeseries': the block's samples at its own sample
    // times. logsout and xout: the probed signals and states over tout.
    #[test]
    fn timeseries_states_and_logged_signals() {
        let cancel = AtomicBool::new(false);
        let t = [0., 1., 2.];
        let sink = log(
            SinkKind::ToWorkspace {
                variable: "simout".into(),
                format: LogFormat::Timeseries,
                stack_rows: true,
            },
            Dims::SCALAR,
            &[0., 2.],
            &[5., 6.],
        );
        let setup = LogSetup {
            probes: Probes {
                signals: vec![(0, 0)],
                states: true,
            },
            signals: vec![LoggedSignal {
                name: "u".into(),
                block_path: "m/Gain".into(),
                port_index: 1,
                dims: Dims::Vector(2),
                output: 0,
            }],
            logging_name: "logsout".into(),
            states: Some(vec![("m/A".into(), 0..1), ("m/B".into(), 1..3)]),
            state_name: "xout".into(),
            outports: Vec::new(),
        };
        let run = SimResult {
            tout: t.to_vec(),
            logs: vec![sink],
            signals: vec![vec![1., 2., 3., 4., 5., 6.]],
            // Three states per time point: A, then the two of B.
            states: vec![1., 10., 100., 2., 20., 200., 3., 30., 300.],
        };
        let vars = collect(&config(SaveFormat::Dataset), &setup, &run, &cancel).unwrap();
        let names: Vec<&str> = vars.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["tout", "xout", "logsout", "simout"]);
        let Some((_, Logged::Timeseries(simout))) = vars.last() else {
            panic!("simout is not a timeseries");
        };
        assert_eq!(
            (simout.time(), simout.data().data()),
            (&[0., 2.][..], &[5., 6.][..])
        );
        assert_eq!(simout.name(), "");
        let xout = dataset(&vars, "xout");
        assert_eq!(xout.elements.len(), 2);
        let (a, b) = (&xout.elements[0], &xout.elements[1]);
        assert_eq!(a.kind.class(), "Simulink.SimulationData.State");
        assert_eq!(
            (a.block_path.as_str(), b.block_path.as_str()),
            ("m/A", "m/B")
        );
        assert_eq!(a.values.data().data(), [1., 2., 3.]);
        assert_eq!(b.values.data().dims().as_ref(), [3, 2]);
        assert_eq!(b.values.data().data(), [10., 20., 30., 100., 200., 300.]);
        assert_eq!(b.values.time(), t);
        let logsout = dataset(&vars, "logsout");
        let u = &logsout.elements[0];
        assert_eq!(
            (u.name.as_str(), u.block_path.as_str(), u.port_type),
            ("u", "m/Gain", "outport")
        );
        assert_eq!(u.values.data().data(), [1., 3., 5., 2., 4., 6.]);
        // A log that does not cover every time point is refused.
        let short = SimResult {
            signals: vec![vec![1., 2.]],
            ..run
        };
        assert!(collect(&config(SaveFormat::Dataset), &setup, &short, &cancel).is_err());
    }

    #[test]
    fn an_object_variable_shows_its_class() {
        let object = structure(1, 1, &[], Vec::new(), &AtomicBool::new(false)).unwrap();
        let out = SimulationOutput::new(vec![("yout".into(), object, Some(DATASET_CLASS))]);
        assert!(
            out.body()
                .contains("                   yout: [1x1 Simulink.SimulationData.Dataset] \n"),
            "{}",
            out.body()
        );
    }
}
