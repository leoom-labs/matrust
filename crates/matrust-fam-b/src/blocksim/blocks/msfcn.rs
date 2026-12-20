//! Level-2 MATLAB S-Function (block type `M-S-Function`): a MATLAB file
//! `FunctionName.m` whose main function receives a run-time block object
//! and registers block methods on it, as described on the public reference
//! page (https://www.mathworks.com/help/simulink/slref/level2matlabsfunction.html)
//! and in "Write Level-2 MATLAB S-Functions".
//!
//! The run-time object is a MATLAB handle class (`Simulink.MSFcnRunTimeBlock`,
//! source in `msfcn_rt/`) run by a private interpreter. Supported: the setup
//! properties (ports, dialog parameters, continuous states, work vectors,
//! SampleTimes), `RegBlockMethod`, and the methods CheckParameters,
//! SetInputPortDimensions, PostPropagationSetup, InitializeConditions, Start,
//! Outputs, Update and Derivatives. Signals are real doubles. Terminate is
//! not called.
use super::super::block::{Ctx, Ports, R, RunInfo, SampleTime, SimBlock};
use super::super::library::{MAX_PORTS, PortCounts};
use super::super::signal::Dims;
use super::Params;
use super::u1::{real_result, to_array};
use crate::{Array, Engine, Matrix};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const BLOCK_CLASS: &str = include_str!("msfcn_rt/MSFcnRunTimeBlock.m");
const DATA_CLASS: &str = include_str!("msfcn_rt/BlockData.m");

/// A temporary folder holding the run-time classes (`+Simulink/*.m`),
/// removed with the block.
struct RuntimeDir(PathBuf);

impl RuntimeDir {
    fn create() -> R<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("matrust-msfcn-{}-{n}", std::process::id()));
        let package = dir.join("+Simulink");
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&package)?;
            std::fs::write(package.join("MSFcnRunTimeBlock.m"), BLOCK_CLASS)?;
            std::fs::write(package.join("BlockData.m"), DATA_CLASS)
        };
        if let Err(e) = write() {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!(
                "cannot write the S-function run-time files to {}: {e}",
                dir.display()
            ));
        }
        Ok(Self(dir))
    }
}

impl Drop for RuntimeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A MATLAB char literal of `text` ('' doubled).
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The top-level comma-separated entries of the 'Parameters' text.
fn split_parameters(text: &str) -> R<Vec<String>> {
    let mut out = Vec::new();
    let mut depth = 0i64;
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    let mut prev = ' ';
    while let Some(c) = chars.next() {
        match c {
            '\'' if !(prev.is_ascii_alphanumeric()
                || matches!(prev, '_' | ')' | ']' | '}' | '.' | '\'')) =>
            {
                current.push(c);
                for d in chars.by_ref() {
                    current.push(d);
                    if d == '\'' {
                        break;
                    }
                }
                prev = '\'';
                continue;
            }
            '"' => {
                current.push(c);
                for d in chars.by_ref() {
                    current.push(d);
                    if d == '"' {
                        break;
                    }
                }
                prev = '"';
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut current));
                prev = ',';
                continue;
            }
            _ => {}
        }
        current.push(c);
        if !c.is_whitespace() {
            prev = c;
        }
    }
    if depth != 0 {
        return Err(format!(
            "parameter 'Parameters' ('{text}') has unbalanced brackets"
        ));
    }
    out.push(current);
    let out: Vec<String> = out.into_iter().map(|s| s.trim().to_string()).collect();
    if out.len() == 1 && out[0].is_empty() {
        return Ok(Vec::new());
    }
    if out.iter().any(String::is_empty) {
        return Err(format!(
            "parameter 'Parameters' ('{text}') has an empty entry"
        ));
    }
    Ok(out)
}

/// Port dimensions as the run-time object holds them: -1 is dynamic.
fn dims_of(m: &Matrix, what: &str) -> R<Option<Dims>> {
    let whole = |x: f64| x.fract() == 0. && (1. ..=1e9).contains(&x);
    match m.data() {
        [d] if *d == -1. => Ok(None),
        [n] if whole(*n) => Ok(Some(Dims::Vector(*n as usize))),
        [r, c] if whole(*r) && whole(*c) => Ok(Some(Dims::Matrix(*r as usize, *c as usize))),
        _ => Err(format!(
            "the Dimensions of {what} must be -1, a positive width or [rows cols]"
        )),
    }
}

fn dims_text(d: Dims) -> String {
    match d {
        Dims::Vector(n) => n.to_string(),
        Dims::Matrix(r, c) => format!("[{r} {c}]"),
    }
}

fn count(m: &Matrix, what: &str, max: usize) -> R<usize> {
    match m.data() {
        [n] if n.fract() == 0. && *n >= 0. && *n <= max as f64 => Ok(*n as usize),
        _ => Err(format!("{what} must be a whole number from 0 to {max}")),
    }
}

/// Level-2 MATLAB S-Function.
pub struct MSFunction {
    name: String,
    file_dir: PathBuf,
    rt: RuntimeDir,
    prms: Vec<Matrix>,
    engine: Engine,
    n_in: usize,
    n_out: usize,
    ncs: usize,
    feedthrough: Vec<bool>,
    st: SampleTime,
    /// The input dimensions setup declared (None: dynamic).
    declared_in: Vec<Option<Dims>>,
    inputs: Vec<Dims>,
    outputs: Vec<Dims>,
    has_update: bool,
    has_derivatives: bool,
    x0: Vec<f64>,
    outputs_code: String,
    update_code: String,
    derivatives_code: String,
}

impl MSFunction {
    pub fn new(p: &mut Params) -> R<Self> {
        let name = p.text("FunctionName")?.trim().to_string();
        let valid = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(format!(
                "parameter 'FunctionName' ('{name}') must name a MATLAB file on the path"
            ));
        }
        let codes = (p.eval)(&format!("double(which({}))", quoted(&name)))
            .map_err(|e| format!("cannot look up the S-function '{name}': {e}"))?;
        let path: String = codes
            .data()
            .iter()
            .filter_map(|&c| char::from_u32(c as u32))
            .collect();
        let file = PathBuf::from(path.trim());
        let is_m = file.extension().is_some_and(|e| e == "m" || e == "mr");
        if path.trim().is_empty() || !is_m || !file.is_file() {
            return Err(format!(
                "the S-function '{name}' is not a MATLAB file on the path or in the current folder"
            ));
        }
        let file_dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut prms = Vec::new();
        for (k, text) in split_parameters(p.text("Parameters")?)?.iter().enumerate() {
            let m = (p.eval)(text).map_err(|e| {
                format!(
                    "dialog parameter {} ('{text}') of the S-function cannot be evaluated: {e}",
                    k + 1
                )
            })?;
            prms.push(m);
        }
        let mut block = Self {
            name,
            file_dir,
            rt: RuntimeDir::create()?,
            prms,
            engine: Engine::default(),
            n_in: 0,
            n_out: 0,
            ncs: 0,
            feedthrough: Vec::new(),
            st: SampleTime::Inherited,
            declared_in: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            has_update: false,
            has_derivatives: false,
            x0: Vec::new(),
            outputs_code: String::new(),
            update_code: String::new(),
            derivatives_code: String::new(),
        };
        block.engine = block.fresh()?;
        Ok(block)
    }

    /// The port counts the S-function's setup declares.
    pub fn counts(&self) -> PortCounts {
        PortCounts {
            inputs: self.n_in,
            outputs: self.n_out,
            state: 0,
        }
    }

    fn fail(&self, e: impl std::fmt::Display) -> String {
        format!("Level-2 MATLAB S-Function '{}': {e}", self.name)
    }

    fn exec(e: &mut Engine, code: &str) -> R<()> {
        e.execute(code).map(|_| ()).map_err(|err| err.to_string())
    }

    /// A numeric value of the run-time object.
    fn read(e: &mut Engine, expr: &str, what: &str) -> R<Matrix> {
        Self::exec(e, &format!("msf__v = {expr};"))?;
        real_result(e, "msf__v", what)
    }

    fn flag(e: &mut Engine, expr: &str) -> R<bool> {
        Ok(Self::read(e, &format!("double({expr})"), expr)?.data() == [1.])
    }

    /// A new interpreter with the run-time object `msf__b` after setup (and
    /// CheckParameters); the block reads what setup declared.
    fn fresh(&mut self) -> R<Engine> {
        let mut e = Engine::default();
        let name = self.name.clone();
        let fail = |err: String| format!("Level-2 MATLAB S-Function '{name}': {err}");
        let mut code = format!(
            "addpath({}); addpath({}); msf__b = Simulink.MSFcnRunTimeBlock();",
            quoted(&self.rt.0.to_string_lossy()),
            quoted(&self.file_dir.to_string_lossy())
        );
        let mut cells = Vec::new();
        for (k, m) in self.prms.iter().enumerate() {
            e.insert_array(&format!("msf__p{}", k + 1), Array::Numeric(m.clone()))
                .map_err(|err| fail(err.to_string()))?;
            code += &format!(
                "msf__q{0} = Simulink.BlockData(); msf__q{0}.Data = msf__p{0};",
                k + 1
            );
            cells.push(format!("msf__q{}", k + 1));
        }
        code += &format!("msf__b.MatRustPrm = {{{}}};", cells.join(","));
        Self::exec(&mut e, &code).map_err(fail)?;
        Self::exec(&mut e, &format!("{}(msf__b);", self.name))
            .map_err(|err| fail(format!("setup failed: {err}")))?;
        let n_prm = count(
            &Self::read(&mut e, "msf__b.NumDialogPrms", "NumDialogPrms").map_err(fail)?,
            "NumDialogPrms",
            64,
        )
        .map_err(fail)?;
        if n_prm != self.prms.len() {
            return Err(fail(format!(
                "the S-function expects {n_prm} dialog parameter(s) but 'Parameters' gives {}",
                self.prms.len()
            )));
        }
        Self::exec(&mut e, "msf__b.matrustRun('CheckParameters');")
            .map_err(|err| fail(format!("CheckParameters failed: {err}")))?;
        self.n_in = count(
            &Self::read(&mut e, "msf__b.NumInputPorts", "NumInputPorts").map_err(fail)?,
            "NumInputPorts",
            MAX_PORTS,
        )
        .map_err(fail)?;
        self.n_out = count(
            &Self::read(&mut e, "msf__b.NumOutputPorts", "NumOutputPorts").map_err(fail)?,
            "NumOutputPorts",
            MAX_PORTS,
        )
        .map_err(fail)?;
        self.ncs = count(
            &Self::read(&mut e, "msf__b.NumContStates", "NumContStates").map_err(fail)?,
            "NumContStates",
            1 << 20,
        )
        .map_err(fail)?;
        let st = Self::read(&mut e, "msf__b.SampleTimes", "SampleTimes").map_err(fail)?;
        self.st =
            SampleTime::from_param(st.data()).map_err(|err| fail(format!("SampleTimes: {err}")))?;
        self.feedthrough.clear();
        self.declared_in.clear();
        for k in 1..=self.n_in {
            let what = format!("input port {k}");
            self.feedthrough.push(
                Self::flag(&mut e, &format!("msf__b.InputPort({k}).DirectFeedthrough"))
                    .map_err(fail)?,
            );
            let d = Self::read(&mut e, &format!("msf__b.InputPort({k}).Dimensions"), &what)
                .map_err(fail)?;
            self.declared_in.push(dims_of(&d, &what).map_err(fail)?);
        }
        self.has_update = Self::flag(&mut e, "msf__b.matrustHas('Update')").map_err(fail)?;
        self.has_derivatives =
            Self::flag(&mut e, "msf__b.matrustHas('Derivatives')").map_err(fail)?;
        if !Self::flag(&mut e, "msf__b.matrustHas('Outputs')").map_err(fail)? && self.n_out > 0 {
            return Err(fail(
                "setup registers no Outputs method (RegBlockMethod('Outputs', @...))".into(),
            ));
        }
        if self.ncs > 0 && !self.has_derivatives {
            return Err(fail(format!(
                "the block has {} continuous state(s) but setup registers no Derivatives method",
                self.ncs
            )));
        }
        Ok(e)
    }

    /// Gives the run-time object the input dimensions and reads the output
    /// dimensions (a dynamic output takes the first input's).
    fn propagate(&mut self, e: &mut Engine) -> R<Vec<Dims>> {
        let custom = Self::flag(e, "msf__b.matrustHas('SetInputPortDimensions')")?;
        for (k, d) in self.inputs.iter().enumerate() {
            let port = k + 1;
            match self.declared_in.get(k).copied().flatten() {
                Some(want) if want.len() != d.len() => {
                    return Err(format!(
                        "input port {port} has dimensions {d} but the S-function declares {want}"
                    ));
                }
                Some(_) => {}
                None if custom => Self::exec(
                    e,
                    &format!(
                        "msf__b.matrustRun('SetInputPortDimensions', {port}, {});",
                        dims_text(*d)
                    ),
                )
                .map_err(|err| format!("SetInputPortDimensions failed: {err}"))?,
                None => Self::exec(
                    e,
                    &format!("msf__b.InputPort({port}).Dimensions = {};", dims_text(*d)),
                )?,
            }
        }
        let mut out = Vec::with_capacity(self.n_out);
        for k in 1..=self.n_out {
            let what = format!("output port {k}");
            let d = Self::read(e, &format!("msf__b.OutputPort({k}).Dimensions"), &what)?;
            let d = match dims_of(&d, &what)? {
                Some(d) => d,
                None => {
                    let d = self.inputs.first().copied().unwrap_or(Dims::SCALAR);
                    Self::exec(
                        e,
                        &format!("msf__b.OutputPort({k}).Dimensions = {};", dims_text(d)),
                    )?;
                    d
                }
            };
            out.push(d);
        }
        Ok(out)
    }

    /// The statements that pass the time, states and inputs in, run
    /// `method` and (for Outputs) read the outputs out.
    fn call_code(&self, method: &str, all_inputs: bool) -> String {
        let mut code =
            String::from("msf__b.CurrentTime = msf__t; msf__b.MatRustMajor = msf__major;");
        if self.ncs > 0 {
            code += "msf__b.ContStates.Data = msf__x;";
        }
        for k in 0..self.n_in {
            if all_inputs || self.feedthrough[k] {
                code += &format!("msf__b.InputPort({0}).Data = msf__u{0};", k + 1);
            }
        }
        if method == "Derivatives" {
            code += &format!("msf__b.Derivatives.Data = zeros({}, 1);", self.ncs);
        }
        code += &format!("msf__b.matrustRun('{method}');");
        match method {
            "Outputs" => {
                for k in 1..=self.n_out {
                    code += &format!("msf__y{k} = msf__b.OutputPort({k}).Data;");
                }
            }
            "Derivatives" => code += "msf__dx = msf__b.Derivatives.Data;",
            _ => {}
        }
        code
    }

    fn pass_in(&mut self, c: &Ctx, all_inputs: bool) -> R<()> {
        let e = &mut self.engine;
        let set = |e: &mut Engine, name: &str, a: Array| {
            e.insert_array(name, a).map_err(|err| err.to_string())
        };
        set(e, "msf__t", Array::Numeric(Matrix::scalar(c.t)))?;
        set(
            e,
            "msf__major",
            Array::Numeric(Matrix::scalar(f64::from(u8::from(c.major)))),
        )?;
        if self.ncs > 0 {
            set(e, "msf__x", to_array(Dims::Vector(self.ncs), c.xc)?)?;
        }
        for k in 0..self.n_in {
            if all_inputs || self.feedthrough[k] {
                set(
                    e,
                    &format!("msf__u{}", k + 1),
                    to_array(self.inputs[k], c.u(k))?,
                )?;
            }
        }
        Ok(())
    }
}

impl SimBlock for MSFunction {
    fn ports(&self) -> Ports {
        Ports::new(&self.feedthrough, self.n_out)
    }
    fn sample_time(&self) -> SampleTime {
        self.st
    }
    fn n_cstates(&self) -> usize {
        self.ncs
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.inputs = inputs.to_vec();
        let mut e = std::mem::take(&mut self.engine);
        let out = self.propagate(&mut e).map_err(|err| self.fail(err));
        self.engine = e;
        self.outputs = out?;
        Ok(self.outputs.clone())
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        // A fresh run-time object per run: setup again, then the
        // post-propagation and initialization methods.
        let mut e = self.fresh()?;
        let outputs = self.propagate(&mut e).map_err(|err| self.fail(err))?;
        if outputs != self.outputs {
            return Err(self.fail("the output dimensions changed between setup calls"));
        }
        let fail = |err: String| format!("Level-2 MATLAB S-Function '{}': {err}", self.name);
        Self::exec(&mut e, "msf__b.matrustRun('PostPropagationSetup');")
            .map_err(|err| fail(format!("PostPropagationSetup failed: {err}")))?;
        let n_dwork = count(
            &Self::read(&mut e, "msf__b.NumDworks", "NumDworks").map_err(fail)?,
            "NumDworks",
            1024,
        )
        .map_err(fail)?;
        let mut code = format!(
            "msf__b.CurrentTime = {}; msf__b.ContStates.Data = zeros({}, 1);",
            run.start, self.ncs
        );
        for k in 1..=n_dwork {
            code += &format!(
                "msf__w = msf__b.Dwork({k}); msf__w.Data = zeros(prod(msf__w.Dimensions), 1);"
            );
        }
        Self::exec(&mut e, &code).map_err(fail)?;
        Self::exec(&mut e, "msf__b.matrustRun('InitializeConditions');")
            .map_err(|err| fail(format!("InitializeConditions failed: {err}")))?;
        Self::exec(&mut e, "msf__b.matrustRun('Start');")
            .map_err(|err| fail(format!("Start failed: {err}")))?;
        self.x0 = if self.ncs > 0 {
            let x =
                Self::read(&mut e, "msf__b.ContStates.Data", "ContStates.Data").map_err(fail)?;
            if x.data().len() != self.ncs {
                return Err(fail(format!(
                    "ContStates.Data has {} element(s) but NumContStates is {}",
                    x.data().len(),
                    self.ncs
                )));
            }
            x.data().to_vec()
        } else {
            Vec::new()
        };
        self.engine = e;
        self.outputs_code = self.call_code("Outputs", false);
        self.update_code = self.call_code("Update", true);
        self.derivatives_code = self.call_code("Derivatives", true);
        Ok(())
    }
    fn init(&mut self, xc: &mut [f64], _xd: &mut [f64]) {
        if xc.len() == self.x0.len() {
            xc.copy_from_slice(&self.x0);
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        if self.n_out == 0 && self.n_in == 0 {
            return Ok(());
        }
        self.pass_in(c, false).map_err(|err| self.fail(err))?;
        Self::exec(&mut self.engine, &self.outputs_code)
            .map_err(|err| self.fail(format!("Outputs failed: {err}")))?;
        for k in 0..self.n_out {
            let what = format!("OutputPort({}).Data", k + 1);
            let m = real_result(&self.engine, &format!("msf__y{}", k + 1), &what)
                .map_err(|err| self.fail(err))?;
            if m.data().len() != self.outputs[k].len() {
                return Err(self.fail(format!(
                    "{what} has {} element(s) but the port dimensions {} need {}",
                    m.data().len(),
                    self.outputs[k],
                    self.outputs[k].len()
                )));
            }
            c.y(k).copy_from_slice(m.data());
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        if !self.has_update {
            return Ok(());
        }
        self.pass_in(c, true).map_err(|err| self.fail(err))?;
        Self::exec(&mut self.engine, &self.update_code)
            .map_err(|err| self.fail(format!("Update failed: {err}")))
    }
    fn derivatives(&mut self, c: &mut Ctx, dx: &mut [f64]) -> R<()> {
        if self.ncs == 0 {
            return Ok(());
        }
        self.pass_in(c, true).map_err(|err| self.fail(err))?;
        Self::exec(&mut self.engine, &self.derivatives_code)
            .map_err(|err| self.fail(format!("Derivatives failed: {err}")))?;
        let m = real_result(&self.engine, "msf__dx", "Derivatives.Data")
            .map_err(|err| self.fail(err))?;
        if m.data().len() != dx.len() {
            return Err(self.fail(format!(
                "Derivatives.Data has {} element(s) but NumContStates is {}",
                m.data().len(),
                dx.len()
            )));
        }
        dx.copy_from_slice(m.data());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::split_parameters;

    #[test]
    fn parameters_split_at_top_level_commas() {
        assert_eq!(split_parameters("").unwrap(), Vec::<String>::new());
        assert_eq!(
            split_parameters("2, [1,2], f(3,4), 'a,b'").unwrap(),
            ["2", "[1,2]", "f(3,4)", "'a,b'"]
        );
        assert_eq!(split_parameters("x', y").unwrap(), ["x'", "y"]);
        assert!(split_parameters("1,,2").is_err());
        assert!(split_parameters("[1,2").is_err());
    }
}
