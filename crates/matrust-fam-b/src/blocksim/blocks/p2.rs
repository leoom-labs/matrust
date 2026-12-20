//! Stage 2 piece p2: Function-Call Subsystem + Function-Call Generator, If +
//! If Action Subsystem, Switch Case + Switch Case Action Subsystem, For
//! Iterator Subsystem and While Iterator Subsystem. Behaviour follows the
//! public reference pages (https://www.mathworks.com/help/simulink/slref/
//! if.html, switchcase.html, functioncallgenerator.html,
//! functioncallsubsystem.html, foriteratorsubsystem.html,
//! whileiteratorsubsystem.html).
//!
//! [`prepare`] runs before the subsystem flattening of piece p1:
//! - an Action Port (driven by an If / Switch Case output) and a Trigger port
//!   of type 'function-call' (driven by a Function-Call Generator) become an
//!   Enable port, so the subsystem runs at the steps where its action /
//!   call signal is 1 and holds its outputs otherwise (p1's gating);
//! - an iterator subsystem is cut out of the diagram into an [`Inner`] model
//!   and replaced by one [`Iterator`] block that runs its contents
//!   IterationLimit times (For) or while its condition holds (While) per
//!   time step.
use super::super::block::{Ctx, Ports, R, RunInfo, SampleTime, SimBlock};
use super::super::diagram::{BlockRec, Diagram, Line, PortKind, PortRef};
use super::super::signal::{DType, Dims, Signal};
use super::{Eval, Params};
use std::borrow::Cow;

/// BlockType of the block that stands for an iterator subsystem.
pub const ITERATOR: &str = "p2.Iterator";
const ITER_ATTR: &str = "p2.Iterator";
/// Upper bound on While iterations per time step when MaxIters is -1.
const MAX_WHILE: usize = 1_000_000;
/// Nesting depth (parentheses, unary operators) and operator count of an If
/// expression: the parser and the evaluator recurse on the tree, so a deep
/// tree is refused before it can overflow the stack.
const MAX_PARSE_DEPTH: usize = 100;
const MAX_PARSE_NODES: usize = 1000;

/// Splits `text` at the commas outside brackets; empty pieces are dropped.
pub fn split_list(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for ch in text.chars() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    parts.push(cur);
    parts
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// The entries of a Switch Case CaseConditions text such as '{1, [2 3]}'.
pub fn case_entries(text: &str) -> Vec<String> {
    let t = text.trim();
    let t = t
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(t);
    split_list(t)
}

// ---------------------------------------------------------------- If

/// An If condition: numbers, inputs u1..un (optionally indexed, u2(3)),
/// arithmetic, relational and logical operators with MATLAB precedence.
#[derive(Clone, Debug)]
enum Ex {
    Num(f64),
    In(usize, Option<usize>),
    Un(&'static str, Box<Ex>),
    Bin(&'static str, Box<Ex>, Box<Ex>),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Id(String),
    Op(&'static str),
}

const OPS: [&str; 22] = [
    "||", "&&", "==", "~=", "!=", "<=", ">=", ".*", "./", ".^", "<", ">", "|", "&", "+", "-", "*",
    "/", "^", "~", "(", ")",
];

fn tokens(text: &str) -> R<Vec<Tok>> {
    let b: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let ch = b[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch.is_ascii_digit()
            || (ch == '.' && b.get(i + 1).is_some_and(|c| c.is_ascii_digit()))
        {
            let start = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == '.') {
                i += 1;
            }
            if i < b.len() && matches!(b[i], 'e' | 'E') {
                let mut j = i + 1;
                if j < b.len() && matches!(b[j], '+' | '-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    i = j;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let s: String = b[start..i].iter().collect();
            out.push(Tok::Num(
                s.parse()
                    .map_err(|_| format!("bad number '{s}' in '{text}'"))?,
            ));
        } else if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            out.push(Tok::Id(b[start..i].iter().collect()));
        } else {
            let rest: String = b[i..b.len().min(i + 2)].iter().collect();
            let op = OPS
                .iter()
                .find(|o| rest.starts_with(**o))
                .ok_or_else(|| format!("unexpected '{ch}' in '{text}'"))?;
            out.push(Tok::Op(op));
            i += op.chars().count();
        }
    }
    Ok(out)
}

const LEVELS: [&[&str]; 7] = [
    &["||"],
    &["&&"],
    &["|"],
    &["&"],
    &["==", "~=", "!=", "<", "<=", ">", ">="],
    &["+", "-"],
    &["*", "/", ".*", "./"],
];

struct Parser<'t> {
    toks: &'t [Tok],
    pos: usize,
    text: &'t str,
    /// Current nesting depth and operators so far (MAX_PARSE_DEPTH,
    /// MAX_PARSE_NODES).
    depth: usize,
    nodes: usize,
}

impl Parser<'_> {
    fn count_node(&mut self) -> R<()> {
        self.nodes += 1;
        if self.nodes > MAX_PARSE_NODES {
            return Err(format!(
                "'{}' has more than {MAX_PARSE_NODES} operators",
                self.text
            ));
        }
        Ok(())
    }
    fn op(&self, set: &[&'static str]) -> Option<&'static str> {
        match self.toks.get(self.pos) {
            Some(Tok::Op(o)) if set.contains(o) => Some(o),
            _ => None,
        }
    }
    fn bin(&mut self, level: usize) -> R<Ex> {
        if level == LEVELS.len() {
            return self.unary();
        }
        let mut l = self.bin(level + 1)?;
        while let Some(op) = self.op(LEVELS[level]) {
            self.pos += 1;
            let r = self.bin(level + 1)?;
            self.count_node()?;
            l = Ex::Bin(op, Box::new(l), Box::new(r));
        }
        Ok(l)
    }
    fn unary(&mut self) -> R<Ex> {
        if let Some(op) = self.op(&["-", "+", "~"]) {
            self.pos += 1;
            self.depth += 1;
            if self.depth > MAX_PARSE_DEPTH {
                return Err(format!(
                    "'{}' nests more than {MAX_PARSE_DEPTH} levels of parentheses or unary operators",
                    self.text
                ));
            }
            let e = self.unary();
            self.depth -= 1;
            return Ok(Ex::Un(op, Box::new(e?)));
        }
        self.power()
    }
    fn power(&mut self) -> R<Ex> {
        let mut base = self.primary()?;
        while self.op(&["^", ".^"]).is_some() {
            self.pos += 1;
            let exp = if let Some(op) = self.op(&["-", "+", "~"]) {
                self.pos += 1;
                Ex::Un(op, Box::new(self.primary()?))
            } else {
                self.primary()?
            };
            self.count_node()?;
            base = Ex::Bin("^", Box::new(base), Box::new(exp));
        }
        Ok(base)
    }
    fn primary(&mut self) -> R<Ex> {
        let text = self.text;
        let bad = |what: &str| format!("{what} in '{text}'");
        let tok = self.toks.get(self.pos).cloned();
        self.pos += 1;
        match tok {
            Some(Tok::Num(v)) => Ok(Ex::Num(v)),
            Some(Tok::Op("(")) => {
                self.depth += 1;
                if self.depth > MAX_PARSE_DEPTH {
                    return Err(format!(
                        "'{text}' nests more than {MAX_PARSE_DEPTH} levels of parentheses or unary operators"
                    ));
                }
                let e = self.bin(0);
                self.depth -= 1;
                let e = e?;
                if self.op(&[")"]).is_none() {
                    return Err(bad("missing ')'"));
                }
                self.pos += 1;
                Ok(e)
            }
            Some(Tok::Id(id)) => {
                match id.as_str() {
                    "true" => return Ok(Ex::Num(1.)),
                    "false" => return Ok(Ex::Num(0.)),
                    "pi" => return Ok(Ex::Num(std::f64::consts::PI)),
                    "inf" | "Inf" => return Ok(Ex::Num(f64::INFINITY)),
                    _ => {}
                }
                let k = id
                    .strip_prefix('u')
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|&k| k >= 1)
                    .ok_or_else(|| bad(&format!("unknown name '{id}' (use u1, u2, ...)")))?;
                if self.op(&["("]).is_none() {
                    return Ok(Ex::In(k, None));
                }
                self.pos += 1;
                let idx = match self.toks.get(self.pos) {
                    Some(Tok::Num(v)) if *v >= 1. && v.fract() == 0. => *v as usize,
                    _ => {
                        return Err(bad(&format!(
                            "the index of '{id}' must be a positive whole number"
                        )));
                    }
                };
                self.pos += 1;
                if self.op(&[")"]).is_none() {
                    return Err(bad("missing ')'"));
                }
                self.pos += 1;
                Ok(Ex::In(k, Some(idx)))
            }
            _ => Err(bad("incomplete expression")),
        }
    }
}

fn parse(text: &str) -> R<Ex> {
    let toks = tokens(text)?;
    let mut p = Parser {
        toks: &toks,
        pos: 0,
        text,
        depth: 0,
        nodes: 0,
    };
    let e = p.bin(0)?;
    if p.pos != toks.len() {
        return Err(format!("unexpected text after the expression in '{text}'"));
    }
    Ok(e)
}

/// Inputs used by `e`: (input number, index) pairs.
fn uses(e: &Ex, out: &mut Vec<(usize, Option<usize>)>) {
    match e {
        Ex::Num(_) => {}
        Ex::In(k, i) => out.push((*k, *i)),
        Ex::Un(_, a) => uses(a, out),
        Ex::Bin(_, a, b) => {
            uses(a, out);
            uses(b, out);
        }
    }
}

fn value(e: &Ex, u: &[&[f64]]) -> R<Vec<f64>> {
    Ok(match e {
        Ex::Num(v) => vec![*v],
        Ex::In(k, None) => u.get(k - 1).map(|s| s.to_vec()).unwrap_or_default(),
        Ex::In(k, Some(i)) => vec![
            u.get(k - 1)
                .and_then(|s| s.get(i - 1))
                .copied()
                .unwrap_or(0.),
        ],
        Ex::Un(op, a) => {
            let a = value(a, u)?;
            a.iter()
                .map(|v| match *op {
                    "-" => -v,
                    "~" => f64::from(*v == 0.),
                    _ => *v,
                })
                .collect()
        }
        Ex::Bin(op, a, b) => {
            let (a, b) = (value(a, u)?, value(b, u)?);
            let n = match (a.len(), b.len()) {
                (1, n) | (n, 1) => n,
                (m, n) if m == n => n,
                (m, n) => return Err(format!("operands of '{op}' have {m} and {n} elements")),
            };
            let at = |s: &[f64], i: usize| if s.len() == 1 { s[0] } else { s[i] };
            (0..n)
                .map(|i| {
                    let (x, y) = (at(&a, i), at(&b, i));
                    match *op {
                        "||" | "|" => f64::from(x != 0. || y != 0.),
                        "&&" | "&" => f64::from(x != 0. && y != 0.),
                        "==" => f64::from(x == y),
                        "~=" | "!=" => f64::from(x != y),
                        "<" => f64::from(x < y),
                        "<=" => f64::from(x <= y),
                        ">" => f64::from(x > y),
                        ">=" => f64::from(x >= y),
                        "+" => x + y,
                        "-" => x - y,
                        "*" | ".*" => x * y,
                        "/" | "./" => x / y,
                        _ => x.powf(y),
                    }
                })
                .collect()
        }
    })
}

/// MATLAB `if` truth: nonempty and every element nonzero.
fn truthy(v: &[f64]) -> R<bool> {
    if v.iter().any(|x| x.is_nan()) {
        return Err("a condition is NaN".into());
    }
    Ok(!v.is_empty() && v.iter().all(|x| *x != 0.))
}

/// The If block: one action output per if / elseif condition plus the else
/// output; the output of the first condition that holds is 1, the others 0.
pub struct If {
    conds: Vec<(String, Ex)>,
    n_in: usize,
    has_else: bool,
    rate: SampleTime,
}

impl If {
    pub fn new(p: &mut Params) -> R<Self> {
        let n = p.scalar("NumInputs")?;
        if !(1. ..=32.).contains(&n) || n.fract() != 0. {
            return Err("parameter 'NumInputs' must be a whole number from 1 to 32".into());
        }
        let n_in = n as usize;
        let first = p.text("IfExpression")?.trim().to_string();
        if first.is_empty() {
            return Err("parameter 'IfExpression' must not be empty".into());
        }
        let mut texts = vec![first];
        texts.extend(split_list(p.text("ElseIfExpressions")?));
        let mut conds = Vec::new();
        for t in texts {
            let e = parse(&t).map_err(|e| format!("cannot parse the condition: {e}"))?;
            let mut used = Vec::new();
            uses(&e, &mut used);
            if let Some((k, _)) = used.iter().find(|(k, _)| *k > n_in) {
                return Err(format!(
                    "the condition '{t}' uses u{k}, but the block has {n_in} input(s) (NumInputs)"
                ));
            }
            conds.push((t, e));
        }
        Ok(Self {
            conds,
            n_in,
            has_else: p.flag("ShowElse")?,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for If {
    fn ports(&self) -> Ports {
        Ports::new(
            &vec![true; self.n_in],
            self.conds.len() + usize::from(self.has_else),
        )
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        for (t, e) in &self.conds {
            let mut used = Vec::new();
            uses(e, &mut used);
            for (k, i) in used {
                let w = inputs.get(k - 1).map_or(1, |d| d.len());
                if let Some(i) = i.filter(|&i| i > w) {
                    return Err(format!(
                        "the condition '{t}' reads u{k}({i}), but input {k} has {w} element(s)"
                    ));
                }
            }
        }
        Ok(vec![
            Dims::SCALAR;
            self.conds.len() + usize::from(self.has_else)
        ])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u: Vec<&[f64]> = (0..self.n_in).map(|k| c.u(k)).collect();
        let mut chosen = None;
        for (i, (t, e)) in self.conds.iter().enumerate() {
            let v = value(e, &u).map_err(|err| format!("condition '{t}': {err}"))?;
            if truthy(&v).map_err(|err| format!("condition '{t}': {err}"))? {
                chosen = Some(i);
                break;
            }
        }
        let chosen = chosen.or(self.has_else.then_some(self.conds.len()));
        for i in 0..self.conds.len() + usize::from(self.has_else) {
            if let Some(y) = c.y(i).first_mut() {
                *y = f64::from(chosen == Some(i));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------- Switch Case

/// The Switch Case block: one action output per case (plus the default);
/// the output of the first case that lists the input is 1. A non-integer
/// input is truncated toward zero, as the reference page says.
pub struct SwitchCase {
    cases: Vec<Vec<f64>>,
    default: bool,
    rate: SampleTime,
}

impl SwitchCase {
    pub fn new(p: &mut Params) -> R<Self> {
        let text = p.text("CaseConditions")?;
        let entries = case_entries(text);
        if entries.is_empty() {
            return Err(
                "parameter 'CaseConditions' must list at least one case, e.g. {1, [2 3]}".into(),
            );
        }
        let mut cases = Vec::new();
        for entry in entries {
            let m = (p.eval)(&entry)
                .map_err(|e| format!("CaseConditions entry '{entry}' cannot be evaluated: {e}"))?;
            let data = m.data().to_vec();
            if data.is_empty() || data.iter().any(|v| !v.is_finite() || v.fract() != 0.) {
                return Err(format!(
                    "CaseConditions entry '{entry}' must hold whole numbers"
                ));
            }
            cases.push(data);
        }
        Ok(Self {
            cases,
            default: p.flag("ShowDefaultCase")?,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for SwitchCase {
    fn ports(&self) -> Ports {
        Ports::new(&[true], self.cases.len() + usize::from(self.default))
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        if inputs.first().is_some_and(|d| !d.is_scalar()) {
            return Err(format!(
                "the Switch Case input must be a scalar, not {}",
                inputs[0]
            ));
        }
        Ok(vec![
            Dims::SCALAR;
            self.cases.len() + usize::from(self.default)
        ])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let v = c.u(0).first().copied().unwrap_or(0.).trunc();
        let chosen = self
            .cases
            .iter()
            .position(|case| case.contains(&v))
            .or(self.default.then_some(self.cases.len()));
        for i in 0..self.cases.len() + usize::from(self.default) {
            if let Some(y) = c.y(i).first_mut() {
                *y = f64::from(chosen == Some(i));
            }
        }
        Ok(())
    }
}

// ------------------------------------------------- Function-Call Generator

/// The Function-Call Generator: a call at each hit of its sample time, its
/// output the number of the hit (1, 2, ...: a function-call subsystem runs
/// when it changes, step-end review R18); with numberOfIterations N > 1 the
/// subsystem it drives runs N times per hit (stage 2 q3: [`prepare`] makes
/// it a For Iterator subsystem).
pub struct FunctionCallGenerator {
    rate: SampleTime,
}

impl FunctionCallGenerator {
    pub fn new(p: &mut Params) -> R<Self> {
        let rate = p.sample_time("sample_time")?;
        if !matches!(rate, SampleTime::Discrete { .. }) {
            return Err(
                "parameter 'sample_time' must be a discrete sample time (period > 0)".into(),
            );
        }
        let n = p.scalar("numberOfIterations")?;
        if n < 1. || n.fract() != 0. {
            return Err("parameter 'numberOfIterations' must be a positive whole number".into());
        }
        if n > 1e9 {
            return Err("parameter 'numberOfIterations' must be at most 1e9".into());
        }
        Ok(Self { rate })
    }
}

impl SimBlock for FunctionCallGenerator {
    fn ports(&self) -> Ports {
        Ports::new(&[], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![Dims::SCALAR])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let k = match self.rate {
            SampleTime::Discrete { period, offset } => ((c.t - offset) / period).round().max(0.),
            _ => 0.,
        };
        if let Some(y) = c.y(0).first_mut() {
            *y = k + 1.;
        }
        Ok(())
    }
}

// ------------------------------------------------------------- prepare

/// The contents of one iterator subsystem; line indices are into `blocks`.
#[derive(Clone, Debug)]
pub struct Inner {
    pub path: String,
    pub blocks: Vec<BlockRec>,
    pub lines: Vec<Line>,
}

fn is_plain_subsystem(b: &BlockRec) -> bool {
    b.block_type == "SubSystem" && b.mask_type.is_empty()
}

fn subsystem_of(d: &Diagram, scope: &str) -> Option<usize> {
    (0..d.blocks.len()).find(|&j| is_plain_subsystem(&d.blocks[j]) && d.inner_path(j) == scope)
}

fn sample_time_ok(b: &BlockRec, eval: &mut Eval) -> bool {
    let Some(text) = b.param("SampleTime").or_else(|| b.param("sample_time")) else {
        return true;
    };
    match eval(text) {
        Ok(m) => matches!(m.data(), [v] if *v == -1. || v.is_infinite()),
        Err(_) => true,
    }
}

/// Maps Action ports and function-call Trigger ports onto p1's Enable port
/// and cuts iterator subsystems out (see the module text). The diagram comes
/// back as it is when it has none of them.
pub fn prepare<'d>(d: &'d Diagram, eval: &mut Eval) -> R<(Cow<'d, Diagram>, Vec<Inner>)> {
    let mut out: Option<Diagram> = None;
    for i in 0..d.blocks.len() {
        let b = &d.blocks[i];
        if b.parent.is_empty() {
            continue;
        }
        let action = b.block_type == "ActionPort";
        let call = b.block_type == "TriggerPort"
            && b.param("TriggerType")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("function-call"));
        if !action && !call {
            continue;
        }
        let Some(s) = subsystem_of(d, &b.parent) else {
            continue;
        };
        let path = d.block_path(s);
        let data = (0..d.blocks.len())
            .filter(|&j| d.blocks[j].parent == b.parent && d.blocks[j].block_type == "Inport")
            .count();
        let source = d
            .lines
            .iter()
            .find(|l| {
                l.dsts
                    .iter()
                    .any(|t| t.block == s && t.port == data + 1 && t.kind == PortKind::Inport)
            })
            .map(|l| &l.src);
        let driver = source.map(|s| &d.blocks[s.block]);
        let states = if action {
            if !driver.is_some_and(|r| matches!(r.block_type.as_str(), "If" | "SwitchCase")) {
                return Err(format!(
                    "'{path}': the Action port must be driven by an output of an If or Switch Case block"
                ));
            }
            match b.param("InitializeStates").unwrap_or("held").trim() {
                "held" => "held",
                "reset" => "reset",
                other => {
                    return Err(format!(
                        "'{}': InitializeStates must be 'held' or 'reset', not '{other}'",
                        d.block_path(i)
                    ));
                }
            }
        } else {
            let chart_call = source.is_some_and(|s| {
                let Some(chart) = d.blocks[s.block].chart.as_deref() else {
                    return false;
                };
                s.port
                    .checked_sub(chart.output_data().len() + 1)
                    .and_then(|port| chart.output_events().get(port).copied())
                    .is_some_and(|e| {
                        e.trigger == crate::blocksim::stateflow::model::EventTrigger::FunctionCall
                    })
            });
            if !chart_call && !driver.is_some_and(|r| r.mask_type == "Function-Call Generator") {
                return Err(format!(
                    "'{path}': the function-call Trigger port must be driven by a Function-Call Generator or chart function-call event"
                ));
            }
            for j in 0..d.blocks.len() {
                let c = &d.blocks[j];
                if c.parent == b.parent
                    && !matches!(c.block_type.as_str(), "TriggerPort" | "Inport" | "Outport")
                    && !sample_time_ok(c, eval)
                {
                    return Err(format!(
                        "'{}': a block inside a function-call subsystem must inherit its sample time (-1)",
                        d.block_path(j)
                    ));
                }
            }
            // Stage 2 q3: N calls per generator hit run the contents N times
            // in that step: a For Iterator subsystem (limit N, states held)
            // whose generator input sets its rate.
            let text = driver.and_then(|r| r.param("numberOfIterations"));
            let calls = match text.map(&mut *eval) {
                None => 1.,
                Some(Ok(m)) => match m.data() {
                    [v] if *v >= 1. && v.fract() == 0. && *v <= 1e9 => *v,
                    _ => {
                        return Err(format!(
                            "'{path}': numberOfIterations of its Function-Call Generator must be a positive whole number"
                        ));
                    }
                },
                Some(Err(e)) => {
                    return Err(format!(
                        "'{path}': numberOfIterations of its Function-Call Generator: {e}"
                    ));
                }
            };
            if calls > 1. {
                let o = out.get_or_insert_with(|| d.clone());
                let r = &mut o.blocks[i];
                r.block_type = "ForIterator".into();
                r.params = [
                    ("ResetStates", "held".to_string()),
                    ("IterationSource", "internal".into()),
                    ("IterationLimit", format!("{calls}")),
                    ("ExternalIncrement", "off".into()),
                    ("ShowIterationPort", "off".into()),
                    ("IndexMode", "One-based".into()),
                ]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
                r.ports.inport.clear();
                r.ports.outport.clear();
                continue;
            }
            match b.param("StatesWhenEnabling").unwrap_or("held").trim() {
                "held" | "inherit" => "call",
                "reset" => "call-reset",
                other => {
                    return Err(format!(
                        "'{}': StatesWhenEnabling must be 'held', 'reset' or 'inherit', not '{other}'",
                        d.block_path(i)
                    ));
                }
            }
        };
        let o = out.get_or_insert_with(|| d.clone());
        o.blocks[i].block_type = "EnablePort".into();
        o.blocks[i].params = vec![("StatesWhenEnabling".into(), states.into())];
    }
    // Iterator subsystems, one at a time (indices shift as blocks go).
    let mut inners = Vec::new();
    loop {
        let cur = out.as_ref().unwrap_or(d);
        let found = (0..cur.blocks.len()).find(|&j| {
            matches!(
                cur.blocks[j].block_type.as_str(),
                "ForIterator" | "WhileIterator"
            ) && subsystem_of(cur, &cur.blocks[j].parent).is_some()
        });
        let Some(it) = found else { break };
        let s = subsystem_of(cur, &cur.blocks[it].parent).unwrap_or(0);
        let (next, inner) = extract(cur, s, inners.len())?;
        inners.push(inner);
        out = Some(next);
    }
    Ok((out.map_or(Cow::Borrowed(d), Cow::Owned), inners))
}

/// Cuts subsystem `s` out of `d` into an [`Inner`]; the subsystem itself
/// becomes an [`ITERATOR`] block numbered `k`.
fn extract(d: &Diagram, s: usize, k: usize) -> R<(Diagram, Inner)> {
    let scope = d.inner_path(s);
    let path = d.block_path(s);
    let below = format!("{scope}/");
    let inside = |b: &BlockRec| b.parent == scope || b.parent.starts_with(&below);
    let mut iterators = 0;
    for b in d.blocks.iter().filter(|b| inside(b)) {
        if b.parent != scope || is_plain_subsystem(b) {
            return Err(format!(
                "'{path}': a subsystem inside an iterator subsystem is not supported yet"
            ));
        }
        match b.block_type.as_str() {
            "ForIterator" | "WhileIterator" => iterators += 1,
            "EnablePort" | "TriggerPort" | "ActionPort" => {
                return Err(format!(
                    "'{path}': a conditional iterator subsystem ({} block inside) is not supported yet",
                    b.block_type
                ));
            }
            _ => {}
        }
    }
    if iterators != 1 {
        return Err(format!(
            "'{path}' must hold exactly one For Iterator or While Iterator block, not {iterators}"
        ));
    }
    let mut new_index = vec![usize::MAX; d.blocks.len()];
    let mut inner_index = vec![usize::MAX; d.blocks.len()];
    let mut out = d.clone();
    out.blocks.clear();
    out.lines.clear();
    let mut inner = Inner {
        path: path.clone(),
        blocks: Vec::new(),
        lines: Vec::new(),
    };
    for (i, b) in d.blocks.iter().enumerate() {
        if inside(b) {
            inner_index[i] = inner.blocks.len();
            inner.blocks.push(b.clone());
        } else {
            new_index[i] = out.blocks.len();
            let mut rec = b.clone();
            if i == s {
                rec.block_type = ITERATOR.into();
                rec.attrs.push((ITER_ATTR.into(), k.to_string()));
            }
            out.blocks.push(rec);
        }
    }
    let remap = |r: &PortRef, map: &[usize]| PortRef {
        block: map[r.block],
        ..*r
    };
    for l in &d.lines {
        let map = if inner_index[l.src.block] != usize::MAX {
            &inner_index
        } else {
            &new_index
        };
        let dsts: Vec<PortRef> = l
            .dsts
            .iter()
            .filter(|t| map[t.block] != usize::MAX)
            .map(|t| remap(t, map))
            .collect();
        if dsts.is_empty() {
            continue;
        }
        let line = Line {
            src: remap(&l.src, map),
            dsts,
            handle: l.handle,
        };
        if std::ptr::eq(map, &inner_index) {
            inner.lines.push(line);
        } else {
            out.lines.push(line);
        }
    }
    Ok((out, inner))
}

// ------------------------------------------------------------ Iterator

enum Slot {
    /// A block that runs in each iteration, its input sources (block,
    /// port from 0) and its discrete states in the iterator's state vector.
    Run {
        block: Box<dyn SimBlock>,
        ins: Vec<(usize, usize)>,
        xd: std::ops::Range<usize>,
    },
    /// The Inport of this outer input (from 0).
    Input(usize),
    /// The For / While Iterator block: the iteration number.
    Index,
    Outport,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Loop {
    For(usize),
    DoWhile(usize),
    While(usize),
}

/// One iterator subsystem: runs its contents (outputs, then updates) once
/// per iteration, every iteration within one time step.
pub struct Iterator {
    path: String,
    slots: Vec<Slot>,
    order: Vec<usize>,
    /// Source of each outer output.
    outs: Vec<(usize, usize)>,
    n_in: usize,
    kind: Loop,
    reset: bool,
    zero_based: bool,
    index: usize,
    cond: Option<(usize, usize)>,
    ic: Option<(usize, usize)>,
    /// Stage 2 q3: the external iteration limit (IterationSource
    /// 'external'): the signal into the For Iterator, read once per step.
    limit: Option<(usize, usize)>,
    store: Vec<Vec<Signal>>,
    xd: Vec<f64>,
    xd0: Vec<f64>,
    pending: Vec<f64>,
}

fn whole(p: &mut Params, name: &str, min: f64) -> R<usize> {
    let v = p.scalar(name)?;
    if v < min || v.fract() != 0. || v > 1e9 {
        return Err(format!(
            "parameter '{name}' must be a whole number >= {min}, not {v}"
        ));
    }
    Ok(v.max(0.) as usize)
}

impl Iterator {
    pub fn new(rec: &BlockRec, inners: &[Inner], eval: &mut Eval) -> R<Self> {
        let k: usize = rec
            .attrs
            .iter()
            .find(|(n, _)| n == ITER_ATTR)
            .and_then(|(_, v)| v.parse().ok())
            .ok_or("an iterator block without its contents")?;
        let inner = inners
            .get(k)
            .ok_or("an iterator block without its contents")?;
        let n = inner.blocks.len();
        let mut feeds = vec![Vec::<Option<(usize, usize)>>::new(); n];
        for (j, b) in inner.blocks.iter().enumerate() {
            feeds[j] = vec![None; b.ports.inport.len()];
        }
        for l in &inner.lines {
            for t in &l.dsts {
                if t.kind == PortKind::Inport
                    && let Some(f) = feeds[t.block].get_mut(t.port - 1)
                {
                    *f = Some((l.src.block, l.src.port - 1));
                }
            }
        }
        let name = |j: usize| format!("{}/{}", inner.path, inner.blocks[j].name);
        let port_no = |b: &BlockRec| {
            b.param("Port")
                .and_then(|p| p.trim().parse::<usize>().ok())
                .unwrap_or(1)
        };
        let mut slots = Vec::with_capacity(n);
        let mut outs = vec![None; rec.ports.outport.len()];
        let mut kind = Loop::For(1);
        let (mut reset, mut zero_based, mut index) = (false, false, 0);
        let (mut cond, mut ic, mut limit) = (None, None, None);
        for (j, b) in inner.blocks.iter().enumerate() {
            let fail = |e: String| format!("'{}': {e}", name(j));
            let slot = match b.block_type.as_str() {
                "Inport" => Slot::Input(port_no(b) - 1),
                "Outport" => {
                    if let Some(o) = outs.get_mut(port_no(b) - 1) {
                        *o = feeds[j].first().copied().flatten();
                    }
                    Slot::Outport
                }
                "ForIterator" | "WhileIterator" => {
                    let mut p = Params::new(b, eval);
                    reset = p.choice("ResetStates", &["held", "reset"]).map_err(fail)? == 1;
                    index = j;
                    if b.block_type == "ForIterator" {
                        if p.flag("ExternalIncrement").map_err(fail)? {
                            return Err(fail("an external increment is not supported yet".into()));
                        }
                        let external = p
                            .choice("IterationSource", &["internal", "external"])
                            .map_err(fail)?
                            == 1;
                        zero_based = p
                            .choice("IndexMode", &["One-based", "Zero-based"])
                            .map_err(fail)?
                            == 1;
                        if external {
                            limit = feeds[j].first().copied().flatten();
                            if limit.is_none() {
                                return Err(fail(
                                    "the iteration limit input (N) is not connected".into(),
                                ));
                            }
                            kind = Loop::For(0);
                        } else {
                            kind = Loop::For(whole(&mut p, "IterationLimit", 0.).map_err(fail)?);
                        }
                    } else {
                        let max = p.scalar("MaxIters").map_err(fail)?;
                        let max = if max == -1. {
                            MAX_WHILE
                        } else {
                            whole(&mut p, "MaxIters", 1.)
                                .map_err(|e| fail(format!("{e} (or -1 for no limit)")))?
                        };
                        let w = p
                            .choice("WhileBlockType", &["while", "do-while"])
                            .map_err(fail)?;
                        kind = if w == 0 {
                            Loop::While(max)
                        } else {
                            Loop::DoWhile(max)
                        };
                        cond = feeds[j].first().copied().flatten();
                        if cond.is_none() {
                            return Err(fail("the condition input (cond) is not connected".into()));
                        }
                        if w == 0 {
                            ic = feeds[j].get(1).copied().flatten();
                            if ic.is_none() {
                                return Err(fail(
                                    "the initial condition input (IC) is not connected".into(),
                                ));
                            }
                        }
                    }
                    Slot::Index
                }
                _ => {
                    if !sample_time_ok(b, eval) {
                        return Err(fail(
                            "a block inside an iterator subsystem must inherit its sample time (-1)"
                                .into(),
                        ));
                    }
                    // Step-end review R31: the iteration runs its blocks
                    // without the solver's data-type quantization, so a
                    // non-double output type would come out unrounded.
                    if let Some(t) = b.param("OutDataTypeStr").map(str::trim)
                        && DType::parse(t).is_some_and(|d| d != DType::Double)
                    {
                        return Err(fail(format!(
                            "Iterator subsystem: output data type '{t}' of a block inside it is not supported yet (use double)"
                        )));
                    }
                    let block = super::build(&mut Params::new(b, eval)).map_err(fail)?;
                    let mut ins = Vec::new();
                    for (q, f) in feeds[j].iter().enumerate() {
                        ins.push(
                            f.ok_or_else(|| fail(format!("input {} is not connected", q + 1)))?,
                        );
                    }
                    Slot::Run {
                        block,
                        ins,
                        xd: 0..0,
                    }
                }
            };
            slots.push(slot);
        }
        let outs = outs
            .into_iter()
            .enumerate()
            .map(|(q, o)| {
                o.ok_or_else(|| {
                    format!("'{}': output {} is not connected inside", inner.path, q + 1)
                })
            })
            .collect::<R<Vec<_>>>()?;
        // Execution order: a block runs after the blocks feeding its
        // direct-feedthrough inputs.
        let mut deps = vec![Vec::new(); n];
        for (j, s) in slots.iter().enumerate() {
            if let Slot::Run { block, ins, .. } = s {
                let ft = block.ports().inputs;
                for (q, &(src, _)) in ins.iter().enumerate() {
                    if ft.get(q).copied().unwrap_or(true) && matches!(slots[src], Slot::Run { .. })
                    {
                        deps[j].push(src);
                    }
                }
            }
        }
        let mut order = Vec::new();
        let mut placed = vec![false; n];
        loop {
            let before = order.len();
            for j in 0..n {
                if !placed[j]
                    && matches!(slots[j], Slot::Run { .. })
                    && deps[j].iter().all(|&s| placed[s])
                {
                    placed[j] = true;
                    order.push(j);
                }
            }
            if order.len() == before {
                break;
            }
        }
        let runs = slots
            .iter()
            .filter(|s| matches!(s, Slot::Run { .. }))
            .count();
        if order.len() != runs {
            return Err(format!(
                "'{}': an algebraic loop inside an iterator subsystem is not supported",
                inner.path
            ));
        }
        Ok(Self {
            path: inner.path.clone(),
            slots,
            order,
            outs,
            n_in: rec.ports.inport.len(),
            kind,
            reset,
            zero_based,
            index,
            cond,
            ic,
            limit,
            store: Vec::new(),
            xd: Vec::new(),
            xd0: Vec::new(),
            pending: Vec::new(),
        })
    }

    /// One iteration: state outputs, outputs, then updates of every block.
    fn iterate(&mut self, t: f64, k: usize, xd: &mut [f64]) -> R<()> {
        let value = if self.zero_based { k - 1 } else { k } as f64;
        if let Some(y) = self.store[self.index]
            .first_mut()
            .and_then(|s| s.data.first_mut())
        {
            *y = value;
        }
        for pass in 0..3 {
            for &j in &self.order {
                let Slot::Run { block, ins, xd: r } = &mut self.slots[j] else {
                    continue;
                };
                let mut outs = std::mem::take(&mut self.store[j]);
                let mut c = Ctx::new(
                    t,
                    true,
                    &[],
                    &mut xd[r.clone()],
                    &self.store,
                    ins,
                    &mut outs,
                );
                let res = match pass {
                    0 => block.state_outputs(&mut c),
                    1 => block.outputs(&mut c),
                    _ => block.update(&mut c),
                };
                self.store[j] = outs;
                res.map_err(|e| format!("'{}' (iteration {k}): {e}", self.path))?;
            }
        }
        Ok(())
    }

    /// Stage 2 q3: the external iteration limit of this step: a whole
    /// number >= 0 from an Inport of the subsystem.
    fn external_limit(&self, (b, p): (usize, usize)) -> R<usize> {
        if !matches!(self.slots.get(b), Some(Slot::Input(_))) {
            return Err(format!(
                "'{}': the external iteration limit must come from an Inport of the subsystem",
                self.path
            ));
        }
        let v = self
            .store
            .get(b)
            .and_then(|s| s.get(p))
            .map_or(&[][..], |s| &s.data[..]);
        match v {
            [n] if *n >= 0. && n.fract() == 0. && *n <= 1e9 => Ok(*n as usize),
            _ => Err(format!(
                "'{}': the iteration limit input must be a whole number >= 0 (scalar), not {v:?}",
                self.path
            )),
        }
    }
    fn holds(&self, src: Option<(usize, usize)>) -> R<bool> {
        let Some((b, p)) = src else { return Ok(false) };
        let v = self
            .store
            .get(b)
            .and_then(|s| s.get(p))
            .map_or(&[][..], |s| &s.data[..]);
        truthy(v).map_err(|e| format!("'{}': {e}", self.path))
    }
}

impl SimBlock for Iterator {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.n_in], self.outs.len())
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let n = self.slots.len();
        let mut dims: Vec<Vec<Dims>> = vec![Vec::new(); n];
        for (j, s) in self.slots.iter().enumerate() {
            match s {
                Slot::Input(k) => dims[j] = vec![inputs.get(*k).copied().unwrap_or(Dims::SCALAR)],
                Slot::Index => dims[j] = vec![Dims::SCALAR],
                _ => {}
            }
        }
        for _ in 0..3 {
            for &j in &self.order {
                let Slot::Run { block, ins, .. } = &mut self.slots[j] else {
                    continue;
                };
                let ind: Vec<Dims> = ins
                    .iter()
                    .map(|&(b, p)| dims[b].get(p).copied().unwrap_or(Dims::SCALAR))
                    .collect();
                dims[j] = block
                    .dims(&ind)
                    .map_err(|e| format!("'{}': {e}", self.path))?;
            }
        }
        self.store = dims
            .iter()
            .map(|d| d.iter().map(|&x| Signal::zeros(x)).collect())
            .collect();
        Ok(self
            .outs
            .iter()
            .map(|&(b, p)| dims[b].get(p).copied().unwrap_or(Dims::SCALAR))
            .collect())
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        let mut total = 0;
        for &j in &self.order {
            let Slot::Run { block, xd, .. } = &mut self.slots[j] else {
                continue;
            };
            if block.n_cstates() > 0 {
                return Err(format!(
                    "'{}': a block with continuous states cannot run inside an iterator subsystem",
                    self.path
                ));
            }
            block.start(run)?;
            *xd = total..total + block.n_dstates();
            total += block.n_dstates();
        }
        self.xd0 = vec![0.; total];
        for &j in &self.order {
            if let Slot::Run { block, xd, .. } = &mut self.slots[j] {
                block.init(&mut [], &mut self.xd0[xd.clone()]);
            }
        }
        self.xd = self.xd0.clone();
        self.pending = self.xd0.clone();
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let mut xd = if self.reset {
            self.xd0.clone()
        } else {
            self.xd.clone()
        };
        for k in 0..self.n_in {
            let u = c.u(k);
            let j = self
                .slots
                .iter()
                .position(|s| matches!(s, Slot::Input(q) if *q == k));
            if let Some(sig) = j.and_then(|j| self.store[j].first_mut()) {
                let m = sig.data.len().min(u.len());
                sig.data[..m].copy_from_slice(&u[..m]);
            }
        }
        match self.kind {
            Loop::For(n) => {
                let n = match self.limit {
                    Some(src) => self.external_limit(src)?,
                    None => n,
                };
                for k in 1..=n {
                    self.iterate(c.t, k, &mut xd)?;
                }
            }
            Loop::DoWhile(max) | Loop::While(max) => {
                let mut go = !matches!(self.kind, Loop::While(_)) || self.holds(self.ic)?;
                let mut k = 0;
                while go {
                    if k == max {
                        if max == MAX_WHILE {
                            return Err(format!(
                                "'{}': the While Iterator ran {MAX_WHILE} iterations in one step without its condition turning false",
                                self.path
                            ));
                        }
                        break;
                    }
                    k += 1;
                    self.iterate(c.t, k, &mut xd)?;
                    go = self.holds(self.cond)?;
                }
            }
        }
        for (q, &(b, p)) in self.outs.iter().enumerate() {
            let src = &self.store[b][p].data;
            let y = c.y(q);
            let m = y.len().min(src.len());
            y[..m].copy_from_slice(&src[..m]);
        }
        self.pending = xd;
        Ok(())
    }
    fn update(&mut self, _c: &mut Ctx) -> R<()> {
        self.xd.clone_from(&self.pending);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_follow_matlab_precedence() {
        let v = |t: &str, u: &[&[f64]]| value(&parse(t).unwrap(), u).unwrap();
        assert_eq!(v("-2^2", &[]), [-4.]);
        assert_eq!(v("1 + 2*3 > 6 & ~0", &[]), [1.]);
        assert_eq!(v("u1(2) >= u2", &[&[1., 5.], &[5.]]), [1.]);
        assert_eq!(
            split_list("u1 > 0, (u1 < -1, 2), u2"),
            ["u1 > 0", "(u1 < -1, 2)", "u2"]
        );
        assert_eq!(case_entries("{1, [2 3]}"), ["1", "[2 3]"]);
        assert!(parse("u1 >").is_err() && parse("x > 1").is_err());
    }
}
