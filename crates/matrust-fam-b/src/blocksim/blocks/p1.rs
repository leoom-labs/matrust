//! Stage 2 piece p1: subsystems and their ports (Subsystem, Atomic
//! Subsystem, Enabled / Triggered / Enabled and Triggered Subsystem, Enable,
//! Trigger, Action Port) and masked parameters. Behaviour follows the public
//! reference pages (https://www.mathworks.com/help/simulink/slref/subsystem.html,
//! enabledsubsystem.html, triggeredsubsystem.html, enable.html, trigger.html).
//!
//! A subsystem's blocks live in the model's flat block list with `parent` set
//! to the subsystem's path. [`flatten`] removes the subsystems and their port
//! blocks before a run and rewires the lines. Blocks inside a conditional
//! subsystem are wrapped in a [`Gate`] that runs them only while the
//! subsystem is enabled / at a trigger edge; the subsystem's Outports become
//! [`CondOut`] blocks that hold or reset their value while disabled.
use super::super::block::{Ctx, Ports, R, RunInfo, SampleTime, SimBlock, SinkLog, ZcControl};
use super::super::diagram::{
    BlockRec, BorderSignal, Diagram, Handles, Line, PortKind, PortRef, Result,
};
use super::super::library;
use super::super::signal::Dims;
use super::{Eval, Params, ScopedEval};
use std::borrow::Cow;
use std::collections::HashMap;

/// A user subsystem (not a masked library block such as PID Controller).
pub fn is_subsystem(b: &BlockRec) -> bool {
    b.block_type == "SubSystem" && b.mask_type.is_empty()
}

/// Fills a subsystem just copied from the library `row`: In1 wired to Out1,
/// plus the Enable / Trigger block of the conditional variants.
pub fn populate(d: &mut Diagram, s: usize, row: &str, h: &mut Handles) -> Result<()> {
    if !is_subsystem(&d.blocks[s]) {
        return Ok(());
    }
    let scope = d.inner_path(s);
    // Every block has a place of its own: blocks that share one are shown
    // elsewhere, and all of them would move as soon as one is moved. The
    // choices of a variant stand between its ports, so the layout places them.
    // They have the size of a block from the library: with another height the
    // middles could never be level, and every line to them would keep a bend.
    let placed = !row.contains("Variant");
    let mut add = |d: &mut Diagram, path: &str, name: &str, at: [f64; 2]| -> Result<usize> {
        let mut rec = BlockRec::from_library(library::lookup(path)?, name);
        rec.parent = scope.clone();
        if placed {
            rec.position = [at[0], at[1], at[0] + 64., at[1] + 40.];
        }
        d.insert_block(rec, h)
    };
    let i = add(d, "simulink/Sources/In1", "In1", [104., 104.])?;
    let o = add(d, "simulink/Sinks/Out1", "Out1", [360., 104.])?;
    if row.contains("Enabled") {
        add(
            d,
            "simulink/Ports & Subsystems/Enable",
            "Enable",
            [184., 32.],
        )?;
    }
    if row.contains("Triggered") {
        add(
            d,
            "simulink/Ports & Subsystems/Trigger",
            "Trigger",
            [264., 32.],
        )?;
    }
    let src = PortRef {
        block: i,
        port: 1,
        kind: PortKind::Outport,
    };
    let dst = PortRef {
        block: o,
        port: 1,
        kind: PortKind::Inport,
    };
    d.connect(src, dst, h)?;
    Ok(())
}

fn children<'a>(d: &'a Diagram, scope: &'a str, kind: &'a str) -> impl Iterator<Item = usize> + 'a {
    (0..d.blocks.len())
        .filter(move |&i| d.blocks[i].parent == scope && d.blocks[i].block_type == kind)
}

/// The input number of the 'Enable' / 'Trigger' port of subsystem `b` (the
/// ports after the data inputs), for add_line('sys','Src/1','Sub/Enable').
pub fn control_port(d: &Diagram, b: usize, port: &str) -> Option<usize> {
    if !is_subsystem(&d.blocks[b]) {
        return None;
    }
    let scope = d.inner_path(b);
    let data = children(d, &scope, "Inport").count();
    let enable = children(d, &scope, "EnablePort").count();
    let trigger = children(d, &scope, "TriggerPort").count();
    if port.trim().eq_ignore_ascii_case("enable") && enable > 0 {
        Some(data + 1)
    } else if port.trim().eq_ignore_ascii_case("trigger") && trigger > 0 {
        Some(data + enable + 1)
    } else {
        None
    }
}

/// Stage 2 q3: a Merge (not itself in a conditional subsystem) whose input
/// comes from the Outport of a conditional subsystem also reads that
/// subsystem's control signals, so it knows when the subsystem ran.
fn merge_controls(out: &mut Diagram) {
    let ins = |b: usize, port: usize| PortRef {
        block: b,
        port,
        kind: PortKind::Inport,
    };
    for m in 0..out.blocks.len() {
        let rec = &out.blocks[m];
        if rec.block_type != "Merge" || rec.attrs.iter().any(|(a, _)| a == GATE_ATTR) {
            continue;
        }
        let mut list = Vec::new();
        let mut srcs = Vec::new();
        for k in 1..=rec.ports.inport.len() {
            let Some(l) = out.line_into(ins(m, k)) else {
                continue;
            };
            let co = out.lines[l].src.block;
            let cb = &out.blocks[co];
            if cb.block_type != "p1.CondOut" {
                continue;
            }
            let Some((_, spec)) = cb.attrs.iter().find(|(a, _)| a == GATE_ATTR) else {
                continue;
            };
            list.push(format!("{k}={spec}"));
            for j in 2..=cb.ports.inport.len() {
                srcs.push(
                    out.line_into(ins(co, j))
                        .map(|l| out.lines[l].src)
                        .ok_or_else(|| out.borders.open.get(&(co, j)).cloned()),
                );
            }
        }
        if list.is_empty() {
            continue;
        }
        let base = out.blocks[m].ports.inport.len();
        out.blocks[m]
            .ports
            .inport
            .extend(std::iter::repeat_n(f64::NAN, srcs.len()));
        out.blocks[m]
            .attrs
            .push((MERGE_GATE_ATTR.into(), list.join(";")));
        for (j, src) in srcs.into_iter().enumerate() {
            match src {
                Ok(src) => out.lines.push(Line {
                    src,
                    dsts: vec![ins(m, base + j + 1)],
                    handle: f64::NAN,
                }),
                Err(Some(open)) => {
                    out.borders.open.insert((m, base + j + 1), open);
                }
                Err(None) => {}
            }
        }
    }
}

/// Stage 2 q3: where the Enable, Trigger and Action inputs of block `b` sit
/// in its input list (0-based ranges after the data inputs; empty when the
/// block has none), so PortHandles lists them under .Enable, .Trigger and
/// .Ifaction instead of .Inport.
pub fn control_ranges(d: &Diagram, b: usize) -> [std::ops::Range<usize>; 3] {
    let n = d.blocks[b].ports.inport.len();
    if !is_subsystem(&d.blocks[b]) {
        return [n..n, n..n, n..n];
    }
    let scope = d.inner_path(b);
    let data = children(d, &scope, "Inport").count().min(n);
    let e = (data + children(d, &scope, "EnablePort").count()).min(n);
    let t = (e + children(d, &scope, "TriggerPort").count()).min(n);
    let a = (t + children(d, &scope, "ActionPort").count()).min(n);
    [data..e, e..t, t..a]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Edge {
    Rising,
    Falling,
    Either,
}

impl Edge {
    /// The trigger edges of the Trigger block reference page: rising is a
    /// change from negative to zero or positive, or from zero to positive.
    fn fires(self, p: f64, v: f64) -> bool {
        let rise = (p < 0. && v >= 0.) || (p == 0. && v > 0.);
        let fall = (p > 0. && v <= 0.) || (p == 0. && v < 0.);
        match self {
            Edge::Rising => rise,
            Edge::Falling => fall,
            Edge::Either => rise || fall,
        }
    }
}

/// What makes a conditional subsystem run, with its edge / enable memory.
#[derive(Clone, Debug)]
pub struct Control {
    enable: bool,
    /// StatesWhenEnabling 'reset'.
    reset_states: bool,
    /// Step-end review R18: a function-call subsystem runs only at a new
    /// call: its Function-Call Generator's hit count changed.
    call: bool,
    last_call: Option<f64>,
    called_at: Option<f64>,
    trigger: Option<Edge>,
    /// Index of the first control input of the wrapped block.
    first: usize,
    /// The enable state latched at the last major step.
    on: bool,
    prev: Option<f64>,
    fired_at: Option<f64>,
}

const GATE_ATTR: &str = "p1.Gate";

/// Stage 2 q3: on a Merge, "k=spec;k=spec": input k is the Outport of a
/// conditional subsystem with that control spec; the control signals follow
/// the data inputs, in this order.
pub const MERGE_GATE_ATTR: &str = "q3.MergeGate";

/// Stage 2 q3: the inputs of a Merge driven by conditional subsystems, each
/// with the control of its subsystem (first control input after the `n`
/// data inputs). Returns the (0-based input, control) pairs and the number
/// of control inputs.
pub fn merge_gates(rec: &BlockRec, n: usize) -> R<(Vec<(usize, Control)>, usize)> {
    let Some((_, list)) = rec.attrs.iter().find(|(a, _)| a == MERGE_GATE_ATTR) else {
        return Ok((Vec::new(), 0));
    };
    let mut gates = Vec::new();
    let mut first = n;
    for item in list.split(';').filter(|x| !x.is_empty()) {
        let (k, spec) = item
            .split_once('=')
            .ok_or_else(|| format!("bad Merge control '{item}'"))?;
        let k: usize = k
            .parse()
            .map_err(|_| format!("bad Merge control '{item}'"))?;
        let c = Control::parse(spec, first)?;
        first += c.inputs();
        gates.push((k - 1, c));
    }
    Ok((gates, first - n))
}

impl Control {
    /// Stage 2 q3: whether the subsystem runs at this step (see `active`).
    pub fn ran(&mut self, c: &Ctx) -> bool {
        self.active(c)
    }
}

impl Control {
    fn parse(spec: &str, first: usize) -> R<Self> {
        let mut c = Control {
            enable: false,
            reset_states: false,
            call: false,
            last_call: None,
            called_at: None,
            trigger: None,
            first,
            on: false,
            prev: None,
            fired_at: None,
        };
        for part in spec.split(',') {
            match part {
                "enable:held" => c.enable = true,
                "enable:reset" => (c.enable, c.reset_states) = (true, true),
                "enable:call" => (c.enable, c.call) = (true, true),
                "enable:call-reset" => (c.enable, c.call, c.reset_states) = (true, true, true),
                "trigger:rising" => c.trigger = Some(Edge::Rising),
                "trigger:falling" => c.trigger = Some(Edge::Falling),
                "trigger:either" => c.trigger = Some(Edge::Either),
                other => return Err(format!("unknown subsystem control '{other}'")),
            }
        }
        Ok(c)
    }
    fn inputs(&self) -> usize {
        usize::from(self.enable) + usize::from(self.trigger.is_some())
    }
    /// Whether the contents run now. The enable state and the trigger edge
    /// change at major steps only; a trigger runs the contents at the major
    /// step of its edge only.
    fn active(&mut self, c: &Ctx) -> bool {
        let mut k = self.first;
        if self.enable {
            if c.major && self.call {
                let v = c.u(k).first().copied().unwrap_or(0.);
                if v > 0. && self.last_call != Some(v) {
                    (self.last_call, self.called_at) = (Some(v), Some(c.t));
                }
                self.on = self.called_at == Some(c.t);
            } else if c.major {
                self.on = c.u(k).iter().any(|v| *v > 0.);
            }
            k += 1;
        }
        let en = !self.enable || self.on;
        let Some(edge) = self.trigger else {
            return en;
        };
        if c.major {
            let v = c.u(k).first().copied().unwrap_or(0.);
            if self.fired_at != Some(c.t) && self.prev.is_some_and(|p| edge.fires(p, v)) && en {
                self.fired_at = Some(c.t);
            }
            self.prev = Some(v);
        }
        self.fired_at == Some(c.t)
    }
}

/// A block inside a conditional subsystem.
pub struct Gate {
    inner: Box<dyn SimBlock>,
    ctl: Control,
    /// Enabled at the previous major step (for StatesWhenEnabling 'reset').
    was_on: bool,
}

/// Wraps `block` when the flattened diagram marked `rec` as inside a
/// conditional subsystem.
pub fn gate(rec: &BlockRec, block: Box<dyn SimBlock>) -> R<Box<dyn SimBlock>> {
    let Some((_, spec)) = rec.attrs.iter().find(|(n, _)| n == GATE_ATTR) else {
        return Ok(block);
    };
    if rec.block_type == "p1.CondOut" {
        return Ok(block);
    }
    let ctl = Control::parse(spec, block.ports().inputs.len())?;
    Ok(Box::new(Gate {
        inner: block,
        ctl,
        was_on: false,
    }))
}

impl Gate {
    /// The initial continuous and discrete states of the wrapped block.
    fn initial(&mut self) -> (Vec<f64>, Vec<f64>) {
        let mut xc = vec![0.; self.inner.n_cstates()];
        let mut xd = vec![0.; self.inner.n_dstates()];
        self.inner.init(&mut xc, &mut xd);
        (xc, xd)
    }
}

impl SimBlock for Gate {
    fn ports(&self) -> Ports {
        let mut p = self.inner.ports();
        p.inputs
            .extend(std::iter::repeat_n(true, self.ctl.inputs()));
        p
    }
    fn sample_time(&self) -> SampleTime {
        self.inner.sample_time()
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let n = inputs.len().saturating_sub(self.ctl.inputs());
        self.inner.dims(&inputs[..n])
    }
    fn n_cstates(&self) -> usize {
        self.inner.n_cstates()
    }
    fn n_dstates(&self) -> usize {
        self.inner.n_dstates()
    }
    fn n_zc(&self) -> usize {
        self.inner.n_zc()
    }
    fn zc_direction(&self, i: usize) -> i8 {
        self.inner.zc_direction(i)
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.inner.locate_zero_crossings(control);
    }
    fn time_hits(&self, after: f64) -> Option<f64> {
        self.inner.time_hits(after)
    }
    // Step-end review R20: the wrapped block needs its resolved rate (a
    // Rate Limiter's Ts); the control inputs are not its inputs.
    fn set_resolved_sample_time(&mut self, own: SampleTime, inputs: &[SampleTime]) {
        let n = inputs.len().saturating_sub(self.ctl.inputs());
        self.inner.set_resolved_sample_time(own, &inputs[..n]);
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        if self.ctl.trigger.is_some() && self.inner.n_cstates() > 0 {
            return Err(
                "a block with continuous states cannot run inside a triggered subsystem".into(),
            );
        }
        self.inner.start(run)
    }
    fn init(&mut self, xc: &mut [f64], xd: &mut [f64]) {
        self.inner.init(xc, xd);
    }
    fn state_outputs(&mut self, c: &mut Ctx) -> R<()> {
        self.inner.state_outputs(c)
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        // Step-end review R19: a constant-rate block runs only at the start,
        // when the subsystem may still be off; its value does not depend on
        // the control, so it is computed then (the Outport gates it).
        let constant = matches!(self.inner.sample_time(), SampleTime::Constant);
        if !self.ctl.active(c) && !constant {
            return Ok(());
        }
        // StatesWhenEnabling 'reset': the states restart at their initial
        // conditions at the re-enable instant, before that step's outputs
        // (Enabled Subsystem reference page). The discrete states reset
        // here; the continuous ones in `update`, and until then the outputs
        // read the initial conditions.
        if self.ctl.reset_states && !self.was_on && c.major {
            let (xc, xd) = self.initial();
            if c.xd.len() == xd.len() {
                c.xd.copy_from_slice(&xd);
            }
            if !xc.is_empty() && xc.len() == c.xc.len() {
                return self.inner.outputs(&mut c.with_xc(&xc));
            }
        }
        self.inner.outputs(c)
    }
    fn stop_requested(&self) -> bool {
        self.inner.stop_requested()
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let on = self.ctl.active(c);
        if on {
            self.inner.update(c)?;
            // The discrete states were reset in `outputs` and updated from
            // there; the continuous ones restart now.
            if self.ctl.reset_states && !self.was_on {
                let (xc, _) = self.initial();
                let reset = c.xc_reset();
                if reset.len() == xc.len() {
                    reset.copy_from_slice(&xc);
                }
            }
        }
        self.was_on = on;
        Ok(())
    }
    fn derivatives(&mut self, c: &mut Ctx, dx: &mut [f64]) -> R<()> {
        if self.ctl.enable && !self.ctl.on {
            dx.fill(0.);
            return Ok(());
        }
        self.inner.derivatives(c, dx)
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        self.inner.zero_crossings(c, z)
    }
    fn take_log(&mut self) -> Option<SinkLog> {
        self.inner.take_log()
    }
    /// The value the wrapped Display block shows (stage 3 a): a Display
    /// inside a conditional subsystem reports through the Gate.
    fn displayed(&self) -> Option<&[f64]> {
        self.inner.displayed()
    }
    fn displayed_with_time(&self) -> Option<(Option<f64>, &[f64])> {
        self.inner.displayed_with_time()
    }
    fn active_chart_states(&self) -> Option<&[crate::blocksim::live::ActiveState]> {
        self.inner.active_chart_states()
    }
    fn tune(&mut self, tune: &crate::blocksim::live::Tune) -> R<Option<String>> {
        self.inner.tune(tune)
    }
}

/// The Outport of a conditional subsystem: its input while the subsystem
/// runs; while disabled the last value ('held') or InitialOutput ('reset');
/// InitialOutput before the subsystem first runs.
pub struct CondOut {
    ctl: Control,
    reset: bool,
    initial: Vec<f64>,
    expanded: Vec<f64>,
    /// The output of the last major step at which the subsystem ran.
    held: Vec<f64>,
    ran: bool,
    /// Step-end review R21: the trigger signal is a located zero crossing
    /// of a variable-step run, so the major step lands on the edge.
    trigger_zc: bool,
}

impl CondOut {
    pub fn new(p: &mut Params) -> R<Self> {
        let spec = p
            .rec
            .attrs
            .iter()
            .find(|(n, _)| n == GATE_ATTR)
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        let ctl = Control::parse(&spec, 1)?;
        let reset = match p.text("OutputWhenDisabled")?.trim() {
            "held" => false,
            "reset" => true,
            other => {
                return Err(format!(
                    "OutputWhenDisabled must be 'held' or 'reset', not '{other}'"
                ));
            }
        };
        let initial = p.value("InitialOutput")?.data;
        if initial.iter().any(|v| !v.is_finite()) {
            return Err("parameter 'InitialOutput' must be finite".into());
        }
        Ok(Self {
            ctl,
            reset,
            initial,
            expanded: Vec::new(),
            held: Vec::new(),
            ran: false,
            trigger_zc: false,
        })
    }
}

impl SimBlock for CondOut {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; 1 + self.ctl.inputs()], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let d = inputs.first().copied().unwrap_or(Dims::SCALAR);
        let n = d.len();
        self.expanded = match self.initial.len() {
            0 => vec![0.; n],
            1 => vec![self.initial[0]; n],
            k if k == n => self.initial.clone(),
            k => {
                return Err(format!(
                    "InitialOutput has {k} elements; the signal has {n}"
                ));
            }
        };
        Ok(vec![d])
    }
    fn n_zc(&self) -> usize {
        usize::from(self.trigger_zc)
    }
    fn zc_direction(&self, _i: usize) -> i8 {
        match self.ctl.trigger {
            Some(Edge::Rising) => 1,
            Some(Edge::Falling) => -1,
            _ => 0,
        }
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.trigger_zc = self.ctl.trigger.is_some() && control.applies(true);
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let k = self.ctl.first + usize::from(self.ctl.enable);
        if let Some(z0) = z.first_mut() {
            *z0 = c.u(k).first().copied().unwrap_or(0.);
        }
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        // Minor steps also copy the input while enabled (the solver's stages
        // read it), so a disabled major step restores the last major value.
        let on = self.ctl.active(c);
        let shown = if on {
            let u = c.u(0).to_vec();
            if c.major {
                self.ran = true;
                self.held.clone_from(&u);
            }
            u
        } else if !self.ran || (self.reset && self.ctl.enable && !self.ctl.call && !self.ctl.on) {
            self.expanded.clone()
        } else {
            self.held.clone()
        };
        let y = c.y(0);
        let n = y.len().min(shown.len());
        y[..n].copy_from_slice(&shown[..n]);
        Ok(())
    }
}

/// Mask workspace of one subsystem: (name, value as an expression).
pub type Vars = Vec<(String, String)>;

fn literal(m: &crate::Matrix) -> String {
    let (r, c) = (m.rows(), m.cols());
    let data = m.data();
    let num = |v: f64| format!("{v:?}").replace("inf", "Inf");
    if r * c == 1 {
        return format!("({})", num(data[0]));
    }
    let rows: Vec<String> = (0..r)
        .map(|i| {
            (0..c)
                .map(|j| num(data[j * r + i]))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    format!("[{}]", rows.join(";"))
}

fn char_literal(s: &str) -> String {
    if !s.contains(['\n', '\r']) {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('\'');
        for ch in s.chars() {
            if ch == '\'' {
                out.push_str("''");
            } else {
                out.push(ch);
            }
        }
        out.push('\'');
        return out;
    }
    let mut parts = Vec::new();
    let mut chunk = String::new();
    let flush = |chunk: &mut String, parts: &mut Vec<String>| {
        if !chunk.is_empty() {
            parts.push(char_literal(chunk));
            chunk.clear();
        }
    };
    for ch in s.chars() {
        if ch == '\n' {
            flush(&mut chunk, &mut parts);
            parts.push("char(10)".to_string());
        } else if ch == '\r' {
            flush(&mut chunk, &mut parts);
            parts.push("char(13)".to_string());
        } else {
            chunk.push(ch);
        }
    }
    flush(&mut chunk, &mut parts);
    format!("[{}]", parts.join(", "))
}

/// `text` with every identifier that names a mask variable replaced by its
/// value (outside quoted text; a name after '.' is a field and stays).
pub fn substitute(text: &str, vars: &Vars) -> String {
    if vars.is_empty() {
        return text.to_string();
    }
    let b: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut last = ' ';
    while i < b.len() {
        let ch = b[i];
        if ch == '\''
            && !(last.is_alphanumeric() || matches!(last, ')' | ']' | '}' | '\'' | '.' | '_'))
        {
            let start = i;
            i += 1;
            while i < b.len() {
                if b[i] == '\'' {
                    if b.get(i + 1) == Some(&'\'') {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            out.extend(&b[start..i]);
            last = '\'';
        } else if ch == '"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != '"' {
                i += 1;
            }
            i = (i + 1).min(b.len());
            out.extend(&b[start..i]);
            last = '"';
        } else if ch.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == '.' || b[i] == '_') {
                out.push(b[i]);
                i += 1;
            }
            last = '0';
        } else if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            let word: String = b[start..i].iter().collect();
            match vars.iter().rev().find(|(n, _)| *n == word) {
                Some((_, v)) if last != '.' => out.push_str(v),
                _ => out.push_str(&word),
            }
            last = 'a';
        } else {
            out.push(ch);
            if !ch.is_whitespace() {
                last = ch;
            }
            i += 1;
        }
    }
    out
}

fn mask_vars(d: &Diagram, s: usize, outer: &Vars, eval: &mut Eval) -> R<Vars> {
    let rec = &d.blocks[s];
    let mut vars = outer.clone();
    if !rec
        .param("Mask")
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("on"))
    {
        return Ok(vars);
    }
    let path = d.block_path(s);
    let values: Vec<&str> = rec
        .param("MaskValueString")
        .unwrap_or("")
        .split('|')
        .collect();
    for item in rec.param("MaskVariables").unwrap_or("").split(';') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let bad = || format!("'{path}': mask variable entry '{item}' must look like 'name=@1'");
        let (name, at) = item.split_once('=').ok_or_else(bad)?;
        let rhs_spec = at.trim();
        let (evaluate, num_str) = if let Some(rest) = rhs_spec.strip_prefix('@') {
            (true, rest)
        } else if let Some(rest) = rhs_spec.strip_prefix('&') {
            (false, rest)
        } else {
            return Err(bad());
        };
        let k: usize = num_str.parse().map_err(|_| bad())?;
        if k == 0 {
            return Err(bad());
        }
        let raw_text = values.get(k - 1).copied().unwrap_or("");
        if evaluate {
            let text = raw_text.trim();
            let m = eval(&substitute(text, outer)).map_err(|e| {
                format!(
                    "'{path}': mask parameter '{}' ('{text}') cannot be evaluated: {e}",
                    name.trim()
                )
            })?;
            vars.push((name.trim().to_string(), literal(&m)));
        } else {
            vars.push((name.trim().to_string(), char_literal(raw_text)));
        }
    }
    let init = rec.param("MaskInitialization").unwrap_or("");
    for stmt in init.split([';', '\n', '\r']) {
        let stmt = stmt.trim();
        if stmt.is_empty() || stmt.starts_with('%') {
            continue;
        }
        let assignment = stmt.split_once('=').filter(|(n, rhs)| {
            !rhs.starts_with('=') && !n.ends_with(['~', '<', '>']) && {
                let n = n.trim();
                n.chars().next().is_some_and(|c| c.is_alphabetic())
                    && n.chars().all(|c| c.is_alphanumeric() || c == '_')
            }
        });
        let Some((name, rhs)) = assignment else {
            return Err(format!(
                "'{path}': mask initialization runs assignments 'name = expression' only (not '{stmt}')"
            ));
        };
        let m = eval(&substitute(rhs, &vars))
            .map_err(|e| format!("'{path}': mask initialization '{stmt}' failed: {e}"))?;
        vars.push((name.trim().to_string(), literal(&m)));
    }
    Ok(vars)
}

/// Evaluates mask workspaces (`MaskVariables` + `MaskInitialization`) along the
/// enclosing subsystem chain of `scope`, outermost-first, stopping at any
/// expanded `ModelReference` boundary (`d.scoped_workspaces`).
pub fn ancestor_mask_vars(d: &Diagram, scope: &str, eval: &mut ScopedEval) -> R<Vars> {
    let mut chain = Vec::new();
    let mut cur = scope.to_string();
    while !cur.is_empty() {
        let Some(s) = d.subsystem_at(&cur) else {
            break;
        };
        chain.push(s);
        if d.scoped_workspaces.contains_key(&cur) {
            break;
        }
        cur = d.blocks[s].parent.clone();
    }
    chain.reverse();
    let mut vars = Vec::new();
    for s in chain {
        let ws_scope = d.workspace_scope_for(&d.blocks[s].parent);
        let mut scope_eval = |text: &str| eval(ws_scope, text);
        vars = mask_vars(d, s, &vars, &mut scope_eval)?;
    }
    Ok(vars)
}

/// Removes the subsystems: their blocks join the root, port blocks route
/// signals, conditional contents are gated. The diagram comes back as it is
/// when it has no subsystem.
pub fn flatten<'d>(d: &'d Diagram, eval: &mut Eval) -> R<Cow<'d, Diagram>> {
    flatten_scoped(d, &mut |_scope, text| eval(text))
}

/// [`flatten`] with per-subsystem workspace evaluation (stage 4 s4i): each
/// masked subsystem evaluates its mask parameters in the enclosing model
/// workspace (`d.workspace_scope_for(&parent)`), and an expanded
/// `ModelReference` boundary does not inherit outer mask variables.
pub fn flatten_scoped<'d>(d: &'d Diagram, eval: &mut ScopedEval) -> R<Cow<'d, Diagram>> {
    if !d
        .blocks
        .iter()
        .any(|b| is_subsystem(b) || !b.parent.is_empty())
    {
        return Ok(Cow::Borrowed(d));
    }
    // Subsystems, outer ones first: control spec, ports and mask workspace.
    let mut subs: Vec<usize> = (0..d.blocks.len())
        .filter(|&i| is_subsystem(&d.blocks[i]))
        .collect();
    subs.sort_by_key(|&i| {
        d.blocks[i].parent.matches('/').count() + usize::from(!d.blocks[i].parent.is_empty())
    });
    struct Sub {
        index: usize,
        spec: Option<String>,
        vars: Vars,
    }
    let mut info: HashMap<String, Sub> = HashMap::new();
    for &s in &subs {
        let scope = d.inner_path(s);
        let path = d.block_path(s);
        let outer = if d.scoped_workspaces.contains_key(&scope) {
            Vec::new()
        } else {
            info.get(&d.blocks[s].parent)
                .map(|x| x.vars.clone())
                .unwrap_or_default()
        };
        let ws_scope = d.workspace_scope_for(&d.blocks[s].parent);
        let mut scope_eval = |text: &str| eval(ws_scope, text);
        let vars = mask_vars(d, s, &outer, &mut scope_eval)?;
        if children(d, &scope, "ActionPort").next().is_some() {
            return Err(format!(
                "'{path}': an Action Port subsystem needs an If or Switch Case block (not supported yet)"
            ));
        }
        let mut spec = Vec::new();
        if let Some(e) = children(d, &scope, "EnablePort").next() {
            match d.blocks[e]
                .param("StatesWhenEnabling")
                .unwrap_or("held")
                .trim()
            {
                "held" => spec.push("enable:held"),
                "reset" => spec.push("enable:reset"),
                // Stage 2 p2: a function-call Trigger port (see p2 prepare).
                "call" => spec.push("enable:call"),
                "call-reset" => spec.push("enable:call-reset"),
                other => {
                    return Err(format!(
                        "'{}': StatesWhenEnabling must be 'held' or 'reset', not '{other}'",
                        d.block_path(e)
                    ));
                }
            }
        }
        if let Some(t) = children(d, &scope, "TriggerPort").next() {
            match d.blocks[t].param("TriggerType").unwrap_or("rising").trim() {
                "rising" => spec.push("trigger:rising"),
                "falling" => spec.push("trigger:falling"),
                "either" => spec.push("trigger:either"),
                other => {
                    return Err(format!(
                        "'{}': TriggerType must be 'rising', 'falling' or 'either', not '{other}' (function-call is not supported yet)",
                        d.block_path(t)
                    ));
                }
            }
        }
        if children(d, &scope, "EnablePort").count() > 1
            || children(d, &scope, "TriggerPort").count() > 1
        {
            return Err(format!(
                "'{path}' holds more than one Enable or Trigger block"
            ));
        }
        let spec = (!spec.is_empty()).then(|| spec.join(","));
        // Nested conditional subsystems are not supported yet.
        let mut up = d.blocks[s].parent.clone();
        while let Some(o) = info.get(&up) {
            if spec.is_some() && o.spec.is_some() {
                return Err(format!(
                    "'{path}': a conditional subsystem inside another conditional subsystem is not supported yet"
                ));
            }
            up = d.blocks[o.index].parent.clone();
        }
        info.insert(
            scope,
            Sub {
                index: s,
                spec,
                vars,
            },
        );
    }
    // The control spec of the conditional subsystem around a scope.
    let gate_of = |scope: &str| -> Option<(usize, String)> {
        let mut up = scope.to_string();
        while let Some(o) = info.get(&up) {
            if let Some(spec) = &o.spec {
                return Some((o.index, spec.clone()));
            }
            up = d.blocks[o.index].parent.clone();
        }
        None
    };
    let in_conditional = |b: &BlockRec| info.get(&b.parent).and_then(|o| o.spec.as_ref()).is_some();
    // Kept blocks: everything but subsystems and their port blocks; the
    // Outports of a conditional subsystem become CondOut blocks.
    let mut out = Diagram::new(&d.name, d.handle);
    out.config = d.config.clone();
    out.workspace = d.workspace.clone();
    out.scoped_workspaces = d.scoped_workspaces.clone();
    let mut new_index = vec![usize::MAX; d.blocks.len()];
    let mut controls: Vec<(usize, usize)> = Vec::new(); // (new block, subsystem)
    for (i, b) in d.blocks.iter().enumerate() {
        let port_block = matches!(
            b.block_type.as_str(),
            "Inport" | "Outport" | "EnablePort" | "TriggerPort"
        );
        let cond_out = b.block_type == "Outport" && !b.parent.is_empty() && in_conditional(b);
        if is_subsystem(b) || (!b.parent.is_empty() && port_block && !cond_out) {
            continue;
        }
        let mut rec = b.clone();
        if let Some(o) = info.get(&b.parent)
            && !o.vars.is_empty()
        {
            for (_, v) in &mut rec.params {
                *v = substitute(v, &o.vars);
            }
        }
        if cond_out {
            rec.block_type = "p1.CondOut".into();
            rec.ports.outport = vec![f64::NAN];
        }
        if let Some((s, spec)) = gate_of(&b.parent) {
            let n = spec.split(',').count();
            rec.ports.inport.extend(std::iter::repeat_n(f64::NAN, n));
            rec.attrs.push((GATE_ATTR.into(), spec));
            controls.push((out.blocks.len(), s));
        }
        new_index[i] = out.blocks.len();
        out.blocks.push(rec);
    }
    // Which source feeds each input port.
    let mut feeds: HashMap<(usize, usize), PortRef> = HashMap::new();
    for line in &d.lines {
        for dst in &line.dsts {
            if dst.kind == PortKind::Inport {
                feeds.insert((dst.block, dst.port), line.src);
            }
        }
    }
    let port_no = |b: usize| {
        d.blocks[b]
            .param("Port")
            .and_then(|p| p.trim().parse::<usize>().ok())
    };
    // The kept source port behind `src`, through subsystem boundaries;
    // otherwise the open input (block, port) at which the way ends.
    type Way = std::result::Result<PortRef, Option<(usize, usize)>>;
    let resolve = |mut src: PortRef| -> Way {
        for _ in 0..=d.blocks.len() {
            let b = &d.blocks[src.block];
            if new_index[src.block] != usize::MAX {
                return Ok(PortRef {
                    block: new_index[src.block],
                    ..src
                });
            }
            if is_subsystem(b) {
                let scope = d.inner_path(src.block);
                let o = children(d, &scope, "Outport")
                    .find(|&o| port_no(o) == Some(src.port))
                    .ok_or(None)?;
                if new_index[o] != usize::MAX {
                    return Ok(PortRef {
                        block: new_index[o],
                        port: 1,
                        kind: PortKind::Outport,
                    });
                }
                src = *feeds.get(&(o, 1)).ok_or(Some((o, 1)))?;
            } else if b.block_type == "Inport" && !b.parent.is_empty() {
                let s = info.get(&b.parent).ok_or(None)?.index;
                let own = (s, port_no(src.block).ok_or(None)?);
                src = *feeds.get(&own).ok_or(Some(own))?;
            } else {
                return Err(None);
            }
        }
        Err(None)
    };
    // Feeds input `port` of the kept block `block` as input `own` of the
    // diagram is fed; an open way is remembered with the place it ends at.
    let add_line = |out: &mut Diagram, own: (usize, usize), block: usize, port: usize| {
        let way = feeds
            .get(&own)
            .ok_or(Some(own))
            .and_then(|src| resolve(*src));
        match way {
            Ok(src) => out.lines.push(Line {
                src,
                dsts: vec![PortRef {
                    block,
                    port,
                    kind: PortKind::Inport,
                }],
                handle: f64::NAN,
            }),
            Err(Some((b, p))) => {
                out.borders.open.insert((block, port), (d.block_path(b), p));
            }
            Err(None) => {}
        }
    };
    for (i, b) in d.blocks.iter().enumerate() {
        let n = new_index[i];
        if n == usize::MAX {
            continue;
        }
        for k in 1..=b.ports.inport.len() {
            add_line(&mut out, (i, k), n, k);
        }
    }
    for (n, s) in controls {
        let scope = d.inner_path(s);
        let data = children(d, &scope, "Inport").count();
        let ctl =
            children(d, &scope, "EnablePort").count() + children(d, &scope, "TriggerPort").count();
        let base = out.blocks[n].ports.inport.len() - ctl;
        for j in 0..ctl {
            add_line(&mut out, (s, data + 1 + j), n, base + j + 1);
        }
    }
    // The logged signals of the blocks that are gone.
    for (i, b) in d.blocks.iter().enumerate() {
        if new_index[i] != usize::MAX || b.ports.signals.is_empty() {
            continue;
        }
        for port in 1..=b.ports.outport.len() {
            let at = PortRef {
                block: i,
                port,
                kind: PortKind::Outport,
            };
            let props = d.signal(at);
            if props.logged
                && let Ok(src) = resolve(at)
            {
                out.borders.logged.push(BorderSignal {
                    block_path: d.block_path(i),
                    port,
                    name: props.name,
                    src,
                });
            }
        }
    }
    merge_controls(&mut out);
    Ok(Cow::Owned(out))
}
