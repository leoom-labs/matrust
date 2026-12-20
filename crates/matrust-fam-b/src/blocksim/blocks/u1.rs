//! Stage 2 piece u1: the User-Defined Functions blocks Fcn, Interpreted
//! MATLAB Function and MATLAB Function. Behaviour follows the public
//! reference pages (https://www.mathworks.com/help/simulink/slref/fcn.html,
//! interpretedmatlabfunction.html, matlabfunction.html).
//!
//! Fcn parses its C-like expression once and evaluates it here. The two
//! MATLAB function blocks run their code through our interpreter: each block
//! owns a private [`Engine`] (browser limits, so a runaway loop stops), fed
//! the inputs as variables at every call. Base-workspace variables the code
//! names are copied in when the block is built.
use super::super::block::{Ctx, Ports, R, RunInfo, SampleTime, SimBlock};
use super::super::signal::Dims;
use super::Params;
use crate::{Array, Engine, Matrix};

// ------------------------------------------------------------------ Fcn

/// Upper bound on the length of a Fcn expression and on its nesting.
const MAX_EXPR: usize = 10_000;
const MAX_DEPTH: usize = 64;
/// Upper bound on the terms of a Fcn expression (bounds the tree depth the
/// evaluator recurses through).
const MAX_NODES: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Func {
    Abs,
    Acos,
    Asin,
    Atan,
    Atan2,
    Ceil,
    Cos,
    Cosh,
    Exp,
    Floor,
    Hypot,
    Log,
    Log10,
    Pow,
    Rem,
    Sgn,
    Sin,
    Sinh,
    Sqrt,
    Tan,
    Tanh,
}

impl Func {
    /// The functions of the Fcn reference page, with their argument count.
    fn named(name: &str) -> Option<(Func, usize)> {
        Some(match name {
            "abs" | "fabs" => (Func::Abs, 1),
            "acos" => (Func::Acos, 1),
            "asin" => (Func::Asin, 1),
            "atan" => (Func::Atan, 1),
            "atan2" => (Func::Atan2, 2),
            "ceil" => (Func::Ceil, 1),
            "cos" => (Func::Cos, 1),
            "cosh" => (Func::Cosh, 1),
            "exp" => (Func::Exp, 1),
            "floor" => (Func::Floor, 1),
            "hypot" => (Func::Hypot, 2),
            "ln" | "log" => (Func::Log, 1),
            "log10" => (Func::Log10, 1),
            "pow" | "power" => (Func::Pow, 2),
            "rem" => (Func::Rem, 2),
            "sgn" => (Func::Sgn, 1),
            "sin" => (Func::Sin, 1),
            "sinh" => (Func::Sinh, 1),
            "sqrt" => (Func::Sqrt, 1),
            "tan" => (Func::Tan, 1),
            "tanh" => (Func::Tanh, 1),
            _ => return None,
        })
    }
    fn apply(self, a: f64, b: f64) -> f64 {
        match self {
            Func::Abs => a.abs(),
            Func::Acos => a.acos(),
            Func::Asin => a.asin(),
            Func::Atan => a.atan(),
            Func::Atan2 => a.atan2(b),
            Func::Ceil => a.ceil(),
            Func::Cos => a.cos(),
            Func::Cosh => a.cosh(),
            Func::Exp => a.exp(),
            Func::Floor => a.floor(),
            Func::Hypot => a.hypot(b),
            Func::Log => a.ln(),
            Func::Log10 => a.log10(),
            Func::Pow => a.powf(b),
            // MATLAB rem: x - fix(x / y) * y, NaN for y = 0 (C fmod).
            Func::Rem => a % b,
            Func::Sgn => {
                if a > 0. {
                    1.
                } else if a < 0. {
                    -1.
                } else {
                    a
                }
            }
            Func::Sin => a.sin(),
            Func::Sinh => a.sinh(),
            Func::Sqrt => a.sqrt(),
            Func::Tan => a.tan(),
            Func::Tanh => a.tanh(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

#[derive(Clone, Debug)]
enum Node {
    Num(f64),
    /// u(i) with i an expression (u alone is u(1)).
    Input(Box<Node>),
    /// A workspace variable (column-major values, rows) indexed by one or
    /// two expressions.
    Var {
        name: String,
        data: Vec<f64>,
        rows: usize,
        index: Vec<Node>,
    },
    Call(Func, Vec<Node>),
    Neg(Box<Node>),
    Not(Box<Node>),
    Bin(Op, Box<Node>, Box<Node>),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Id(String),
    Sym(&'static str),
}

fn tokens(text: &str) -> R<Vec<Tok>> {
    const SYMS: [&str; 19] = [
        "==", "!=", "~=", "<=", ">=", "&&", "||", "**", "+", "-", "*", "/", "^", "(", ")", ",",
        "<", ">", "!",
    ];
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let start = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                i += 1;
            }
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                let mut j = i + 1;
                if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    i = j;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let s = &text[start..i];
            out.push(Tok::Num(
                s.parse().map_err(|_| format!("'{s}' is not a number"))?,
            ));
        } else if c.is_ascii_alphabetic() {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Id(text[start..i].to_string()));
        } else if let Some(s) = SYMS.iter().find(|s| text[i..].starts_with(**s)) {
            // '~' is MATLAB's not; '**' is not an operator.
            if *s == "**" {
                return Err("'**' is not an operator (use ^ or pow)".into());
            }
            out.push(Tok::Sym(s));
            i += s.len();
        } else if c == b'~' {
            out.push(Tok::Sym("!"));
            i += 1;
        } else {
            let ch = text[i..].chars().next().unwrap_or('?');
            return Err(format!("unexpected character '{ch}'"));
        }
    }
    Ok(out)
}

/// Recursive-descent parser with the precedence of the Fcn reference page:
/// () ; ^ ; unary + - ; ! ; * / ; + - ; < > <= >= ; == != ; && ; ||.
struct Parser<'p, 'a, 'e> {
    toks: Vec<Tok>,
    at: usize,
    depth: usize,
    nodes: usize,
    p: &'p mut Params<'a, 'e>,
}

impl Parser<'_, '_, '_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }
    fn eat(&mut self, sym: &str) -> bool {
        if matches!(self.peek(), Some(Tok::Sym(s)) if *s == sym) {
            self.at += 1;
            return true;
        }
        false
    }
    fn sym(&self) -> Option<&'static str> {
        match self.peek() {
            Some(Tok::Sym(s)) => Some(s),
            _ => None,
        }
    }
    fn expect(&mut self, sym: &str) -> R<()> {
        if self.eat(sym) {
            Ok(())
        } else {
            Err(match self.peek() {
                None => format!("missing '{sym}' at the end"),
                Some(t) => format!("expected '{sym}' before {}", show(t)),
            })
        }
    }
    /// Runs `f` one nesting level deeper (bounded, so a deep expression
    /// cannot exhaust the stack).
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.depth >= MAX_DEPTH {
            return Err(format!(
                "the expression nests deeper than {MAX_DEPTH} levels"
            ));
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(format!("the expression has more than {MAX_NODES} terms"));
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }
    fn binary(&mut self, level: usize) -> R<Node> {
        const LEVELS: [&[(&str, Op)]; 6] = [
            &[("||", Op::Or)],
            &[("&&", Op::And)],
            &[("==", Op::Eq), ("!=", Op::Ne), ("~=", Op::Ne)],
            &[("<=", Op::Le), (">=", Op::Ge), ("<", Op::Lt), (">", Op::Gt)],
            &[("+", Op::Add), ("-", Op::Sub)],
            &[("*", Op::Mul), ("/", Op::Div)],
        ];
        if level == LEVELS.len() {
            return self.not();
        }
        let mut left = self.binary(level + 1)?;
        while let Some(s) = self.sym() {
            let Some((_, op)) = LEVELS[level].iter().find(|(t, _)| *t == s) else {
                break;
            };
            self.at += 1;
            let right = self.nested(|s| s.binary(level + 1))?;
            left = Node::Bin(*op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }
    fn not(&mut self) -> R<Node> {
        if self.sym() == Some("!") {
            self.at += 1;
            return Ok(Node::Not(Box::new(self.nested(Self::not)?)));
        }
        self.unary()
    }
    fn unary(&mut self) -> R<Node> {
        match self.sym() {
            Some("-") => {
                self.at += 1;
                Ok(Node::Neg(Box::new(self.nested(Self::unary)?)))
            }
            Some("+") => {
                self.at += 1;
                self.nested(Self::unary)
            }
            _ => self.power(),
        }
    }
    /// ^ binds tighter than unary minus (-2^2 = -4) and groups left to
    /// right as in MATLAB; its right operand may carry a sign (2^-1).
    fn power(&mut self) -> R<Node> {
        let mut left = self.primary()?;
        while self.sym() == Some("^") {
            self.at += 1;
            let mut negate = false;
            while let Some(s @ ("-" | "+")) = self.sym() {
                negate ^= s == "-";
                self.at += 1;
            }
            let mut right = self.nested(Self::primary)?;
            if negate {
                right = Node::Neg(Box::new(right));
            }
            left = Node::Bin(Op::Pow, Box::new(left), Box::new(right));
        }
        Ok(left)
    }
    fn args(&mut self) -> R<Vec<Node>> {
        let mut args = Vec::new();
        if self.eat(")") {
            return Ok(args);
        }
        loop {
            args.push(self.nested(|s| s.binary(0))?);
            if self.eat(")") {
                return Ok(args);
            }
            self.expect(",")?;
        }
    }
    fn primary(&mut self) -> R<Node> {
        let Some(tok) = self.peek().cloned() else {
            return Err("the expression ends early".into());
        };
        self.at += 1;
        match tok {
            Tok::Num(v) => Ok(Node::Num(v)),
            Tok::Sym("(") => {
                let inner = self.nested(|s| s.binary(0))?;
                self.expect(")")?;
                Ok(inner)
            }
            Tok::Sym(s) => Err(format!("unexpected '{s}'")),
            Tok::Id(name) if name == "u" => {
                if !self.eat("(") {
                    return Ok(Node::Input(Box::new(Node::Num(1.))));
                }
                let mut args = self.args()?;
                if args.len() != 1 {
                    return Err("index the input with one subscript: u(i)".into());
                }
                Ok(Node::Input(Box::new(args.remove(0))))
            }
            Tok::Id(name) => {
                if let Some((f, n)) = Func::named(&name) {
                    self.expect("(")?;
                    let args = self.args()?;
                    if args.len() != n {
                        return Err(format!(
                            "{name} takes {n} argument{}",
                            if n == 1 { "" } else { "s" }
                        ));
                    }
                    return Ok(Node::Call(f, args));
                }
                // Any other name is a workspace variable, evaluated now.
                let m = (self.p.eval)(&name)
                    .map_err(|e| format!("'{name}' is not a workspace variable: {e}"))?;
                let index = if self.eat("(") {
                    self.args()?
                } else {
                    Vec::new()
                };
                if index.len() > 2 {
                    return Err(format!("index '{name}' with one or two subscripts"));
                }
                if index.is_empty() && m.data().len() != 1 {
                    return Err(format!(
                        "the workspace variable '{name}' is not a scalar: index it, as {name}(1)"
                    ));
                }
                Ok(Node::Var {
                    name,
                    data: m.data().to_vec(),
                    rows: m.rows(),
                    index,
                })
            }
        }
    }
}

fn show(t: &Tok) -> String {
    match t {
        Tok::Num(v) => format!("'{v}'"),
        Tok::Id(s) => format!("'{s}'"),
        Tok::Sym(s) => format!("'{s}'"),
    }
}

fn truth(v: bool) -> f64 {
    if v { 1. } else { 0. }
}

/// A 1-based subscript as a 0-based position below `n`.
fn position(v: f64, n: usize, what: &str) -> R<usize> {
    if v.fract() != 0. || v < 1. || v > n as f64 {
        return Err(format!(
            "index {v} of {what} is out of range: it must be a whole number from 1 to {n}"
        ));
    }
    Ok(v as usize - 1)
}

fn eval(n: &Node, u: &[f64]) -> R<f64> {
    Ok(match n {
        Node::Num(v) => *v,
        Node::Input(i) => u[position(eval(i, u)?, u.len(), "the input u")?],
        Node::Var {
            name,
            data,
            rows,
            index,
        } => match index.as_slice() {
            [] => data[0],
            [i] => data[position(eval(i, u)?, data.len(), name)?],
            [i, j] => {
                let cols = data.len() / (*rows).max(1);
                let r = position(eval(i, u)?, *rows, name)?;
                let c = position(eval(j, u)?, cols, name)?;
                data[r + c * rows]
            }
            _ => unreachable!("at most two subscripts"),
        },
        Node::Call(f, args) => {
            let a = eval(&args[0], u)?;
            let b = match args.get(1) {
                Some(x) => eval(x, u)?,
                None => 0.,
            };
            f.apply(a, b)
        }
        Node::Neg(x) => -eval(x, u)?,
        Node::Not(x) => truth(eval(x, u)? == 0.),
        Node::Bin(op, a, b) => {
            let x = eval(a, u)?;
            // && and || do not evaluate their right side when the left
            // decides (C short circuit).
            match op {
                Op::And if x == 0. => return Ok(0.),
                Op::Or if x != 0. => return Ok(1.),
                _ => {}
            }
            let y = eval(b, u)?;
            match op {
                Op::Add => x + y,
                Op::Sub => x - y,
                Op::Mul => x * y,
                Op::Div => x / y,
                Op::Pow => x.powf(y),
                Op::Lt => truth(x < y),
                Op::Gt => truth(x > y),
                Op::Le => truth(x <= y),
                Op::Ge => truth(x >= y),
                Op::Eq => truth(x == y),
                Op::Ne => truth(x != y),
                Op::And | Op::Or => truth(y != 0.),
            }
        }
    })
}

/// The largest constant input subscript of the expression (0 if none).
fn max_input_index(n: &Node) -> f64 {
    match n {
        Node::Num(_) => 0.,
        Node::Input(i) => match i.as_ref() {
            Node::Num(v) => v.max(max_input_index(i)),
            other => max_input_index(other),
        },
        Node::Var { index, .. } => index.iter().map(max_input_index).fold(0., f64::max),
        Node::Call(_, args) => args.iter().map(max_input_index).fold(0., f64::max),
        Node::Neg(x) | Node::Not(x) => max_input_index(x),
        Node::Bin(_, a, b) => max_input_index(a).max(max_input_index(b)),
    }
}

fn uses_input(n: &Node) -> bool {
    match n {
        Node::Num(_) => false,
        Node::Input(_) => true,
        Node::Var { index, .. } => index.iter().any(uses_input),
        Node::Call(_, args) => args.iter().any(uses_input),
        Node::Neg(x) | Node::Not(x) => uses_input(x),
        Node::Bin(_, a, b) => uses_input(a) || uses_input(b),
    }
}

/// Fcn: a scalar output y = f(u) of a C-like expression of the input
/// elements u(i), numbers, workspace variables and the page's math
/// functions.
pub struct Fcn {
    expr: Node,
    text: String,
    st: SampleTime,
    width: usize,
}

impl Fcn {
    pub fn new(p: &mut Params) -> R<Self> {
        let text = p.text("Expr")?.to_string();
        let st = p.sample_time("SampleTime")?;
        let fail = |e: String| format!("invalid Fcn expression '{text}': {e}");
        if text.trim().is_empty() {
            return Err(fail("the expression is empty".into()));
        }
        if text.len() > MAX_EXPR {
            return Err(fail(format!("longer than {MAX_EXPR} characters")));
        }
        let toks = tokens(&text).map_err(fail)?;
        let mut parser = Parser {
            toks,
            at: 0,
            depth: 0,
            nodes: 0,
            p,
        };
        let expr = parser.binary(0).map_err(fail)?;
        if let Some(t) = parser.peek() {
            return Err(fail(format!("unexpected {} after the expression", show(t))));
        }
        Ok(Self {
            expr,
            text,
            st,
            width: 1,
        })
    }
}

impl SimBlock for Fcn {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.st
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.width = inputs[0].len();
        Ok(vec![Dims::SCALAR])
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        if self.width == 0 && uses_input(&self.expr) {
            return Err(format!(
                "the Fcn expression '{}' reads u but the input is empty",
                self.text
            ));
        }
        let max = max_input_index(&self.expr);
        if max > self.width as f64 {
            return Err(format!(
                "the Fcn expression '{}' reads u({max}) but the input has width {}",
                self.text, self.width
            ));
        }
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let y = eval(&self.expr, c.u(0)).map_err(|e| format!("Fcn '{}': {e}", self.text))?;
        c.y(0)[0] = y;
        Ok(())
    }
}

// ------------------------------------------------ interpreter-run blocks

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The names in MATLAB code outside strings, comments and field accesses.
fn names(code: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in code.lines() {
        let mut chars = line.char_indices().peekable();
        let mut prev = ' ';
        while let Some((i, c)) = chars.next() {
            if c == '%' {
                break;
            }
            if c == '"'
                || (c == '\''
                    && !(ident_char(prev) || matches!(prev, ')' | ']' | '}' | '.' | '\'')))
            {
                // Skip a string literal.
                for (_, d) in chars.by_ref() {
                    if d == c {
                        break;
                    }
                }
                prev = c;
                continue;
            }
            if c.is_ascii_alphabetic() && !ident_char(prev) && prev != '.' {
                let mut end = i + c.len_utf8();
                while let Some(&(j, d)) = chars.peek() {
                    if !ident_char(d) {
                        break;
                    }
                    end = j + d.len_utf8();
                    chars.next();
                }
                let name = &line[i..end];
                if !out.iter().any(|n| n == name) {
                    out.push(name.to_string());
                }
                prev = 'a';
                continue;
            }
            prev = c;
        }
    }
    out
}

/// A private interpreter with the base-workspace variables `code` names
/// (except `skip`) copied in.
fn engine_with_variables(p: &mut Params, code: &str, skip: &[String]) -> R<Engine> {
    let mut e = Engine::default();
    for name in names(code) {
        if skip.contains(&name) || name.starts_with("u1__") {
            continue;
        }
        let is_var = (p.eval)(&format!("exist('{name}','var')")).is_ok_and(|m| m.data() == [1.]);
        if !is_var {
            continue;
        }
        let m = (p.eval)(&name)
            .map_err(|err| format!("the workspace variable '{name}' cannot be read: {err}"))?;
        e.insert_array(&name, Array::Numeric(m))
            .map_err(|err| err.to_string())?;
    }
    Ok(e)
}

/// A signal as a MATLAB array (a 1-D signal is a column).
pub(super) fn to_array(dims: Dims, data: &[f64]) -> R<Array> {
    Matrix::from_column_vec(dims.rows(), dims.cols(), data.to_vec())
        .map(Array::Numeric)
        .map_err(|e| e.to_string())
}

/// A real numeric (or logical) result as a matrix.
pub(super) fn real_result(e: &Engine, var: &str, what: &str) -> R<Matrix> {
    match e.array(var) {
        Some(Array::Numeric(m)) => Ok(m),
        Some(Array::Logical(l)) => {
            let data = l.data().iter().map(|&b| f64::from(b)).collect();
            Matrix::from_column_vec(l.rows(), l.cols(), data).map_err(|e| e.to_string())
        }
        Some(Array::Complex(_)) => Err(format!(
            "{what} is complex; only real signals are supported"
        )),
        Some(other) => Err(format!(
            "{what} must be a real double array, not {}",
            other.class()
        )),
        None => Err(format!("{what} is not assigned")),
    }
}

/// The dimensions of a result: 1-D unless it is a matrix.
fn result_dims(m: &Matrix) -> Dims {
    if m.rows() == 1 || m.cols() == 1 {
        Dims::Vector(m.rows() * m.cols())
    } else {
        Dims::Matrix(m.rows(), m.cols())
    }
}

/// Interpreted MATLAB Function: y = f(u) of a MATLAB expression in u (or a
/// function name applied to u) at every call.
pub struct Interpreted {
    engine: Engine,
    /// `u1__y = <expression>;`
    code: String,
    text: String,
    /// OutputDimensions: None = the input's (-1).
    out: Option<Dims>,
    collapse: bool,
    st: SampleTime,
    input: Dims,
    output: Dims,
}

impl Interpreted {
    pub fn new(p: &mut Params) -> R<Self> {
        let text = p.text("MATLABFcn")?.trim().to_string();
        if text.is_empty() {
            return Err("parameter 'MATLABFcn' must name a function or an expression of u".into());
        }
        let bare = text.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && text.chars().all(ident_char)
            && text != "u";
        let expression = if bare {
            format!("{text}(u)")
        } else {
            text.clone()
        };
        let st = p.sample_time("SampleTime")?;
        let collapse = p.flag("Output1D")?;
        if p.choice("OutputSignalType", &["auto", "real", "complex"])? == 2 {
            return Err(
                "'OutputSignalType' = 'complex' is not supported yet (only 'auto' and 'real')"
                    .into(),
            );
        }
        let dims = p.nonempty("OutputDimensions")?;
        // A width beyond the model's signal limit is refused here, before
        // a downstream block allocates it.
        let limit = crate::blocksim::compile::MAX_SIGNAL_VALUES as f64;
        if dims.data.iter().product::<f64>() > limit {
            return Err(format!(
                "parameter 'OutputDimensions' ('{}') asks for more than {limit} values: the limit of a signal",
                p.text("OutputDimensions")?
            ));
        }
        let out = match dims.data.as_slice() {
            [d] if *d == -1. => None,
            [n] if n.fract() == 0. && *n >= 1. => Some(Dims::Vector(*n as usize)),
            [r, c] if r.fract() == 0. && c.fract() == 0. && *r >= 1. && *c >= 1. => {
                Some(Dims::Matrix(*r as usize, *c as usize))
            }
            _ => {
                return Err(format!(
                    "parameter 'OutputDimensions' ('{}') must be -1, a positive width or [rows cols]",
                    p.text("OutputDimensions")?
                ));
            }
        };
        let engine = engine_with_variables(p, &expression, &["u".to_string()])?;
        Ok(Self {
            engine,
            code: format!("u1__y = {expression};"),
            text,
            out,
            collapse,
            st,
            input: Dims::SCALAR,
            output: Dims::SCALAR,
        })
    }
}

impl SimBlock for Interpreted {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.st
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.input = inputs[0];
        self.output = match self.out {
            None => self.input,
            Some(Dims::Matrix(r, c)) if self.collapse && (r == 1 || c == 1) => Dims::Vector(r * c),
            Some(d) => d,
        };
        Ok(vec![self.output])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let fail = |e: String| format!("Interpreted MATLAB Function '{}': {e}", self.text);
        let u = to_array(self.input, c.u(0)).map_err(fail)?;
        self.engine
            .insert_array("u", u)
            .map_err(|e| fail(e.to_string()))?;
        self.engine
            .execute(&self.code)
            .map_err(|e| fail(e.to_string()))?;
        let m = real_result(&self.engine, "u1__y", "the result").map_err(fail)?;
        if m.data().len() != self.output.len() {
            return Err(fail(format!(
                "the result has {} elements but the output dimensions {} need {}",
                m.data().len(),
                self.output,
                self.output.len()
            )));
        }
        c.y(0).copy_from_slice(m.data());
        Ok(())
    }
}

/// The declaration line of a MATLAB function: its name, outputs and inputs.
#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub name: String,
    pub outputs: Vec<String>,
    pub inputs: Vec<String>,
}

fn name_list(text: &str) -> R<Vec<String>> {
    let names: Vec<String> = text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    for n in &names {
        let ok = n == "~"
            || (n.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && n.chars().all(ident_char));
        if !ok {
            return Err(format!("'{n}' is not a valid argument name"));
        }
    }
    Ok(names)
}

/// Parses the first `function` line of a MATLAB Function block script.
pub fn signature(script: &str) -> R<Signature> {
    let bad = |why: &str| format!("the MATLAB Function script {why}");
    let line = script
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('%'))
        .ok_or_else(|| bad("is empty"))?;
    let decl = line
        .strip_prefix("function")
        .filter(|rest| rest.starts_with(|c: char| c.is_whitespace() || c == '['))
        .ok_or_else(|| bad("must start with a function declaration, as 'function y = fcn(u)'"))?;
    let decl = decl
        .split('%')
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches(';');
    let (outs, call) = match decl.split_once('=') {
        Some((o, c)) => {
            let o = o.trim();
            let o = o
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or(o);
            (name_list(o).map_err(|e| bad(&e))?, c.trim())
        }
        None => (Vec::new(), decl),
    };
    let (name, ins) = match call.split_once('(') {
        Some((n, rest)) => {
            let args = rest
                .trim_end()
                .strip_suffix(')')
                .ok_or_else(|| bad("has an unclosed argument list"))?;
            (n.trim(), name_list(args).map_err(|e| bad(&e))?)
        }
        None => (call, Vec::new()),
    };
    if !(name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && name.chars().all(ident_char))
    {
        return Err(bad(&format!("has an invalid function name '{name}'")));
    }
    if outs.iter().any(|o| o == "~") {
        return Err(bad("cannot ignore an output with ~"));
    }
    if ins.len() > super::super::library::MAX_PORTS || outs.len() > super::super::library::MAX_PORTS
    {
        return Err(bad("has too many arguments"));
    }
    Ok(Signature {
        name: name.to_string(),
        outputs: outs,
        inputs: ins,
    })
}

/// True when the code declares a persistent variable.
fn has_persistent(code: &str) -> bool {
    code.lines().any(|l| {
        let l = l.trim_start();
        l.strip_prefix("persistent")
            .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    })
}

/// MATLAB Function: the function of the block's script, called through our
/// interpreter with one input port per argument and one output port per
/// result. Persistent variables keep their values from call to call; such a
/// function runs only in major steps (its outputs hold through the minor
/// steps), so a persistent update happens once per step.
pub struct MatlabFunction {
    engine: Engine,
    sig: Signature,
    /// The call statement followed by the script (its local functions).
    code: String,
    persistent: bool,
    st: SampleTime,
    inputs: Vec<Dims>,
    outputs: Vec<Dims>,
    /// The last major call: its time and inputs, and the outputs.
    last: Option<(f64, Vec<Vec<f64>>)>,
    held: Vec<Vec<f64>>,
}

impl MatlabFunction {
    pub fn new(p: &mut Params) -> R<Self> {
        let script = p.text("Script")?.to_string();
        let sig = signature(&script)?;
        if sig.outputs.is_empty() {
            return Err("the MATLAB Function block needs at least one output".into());
        }
        let st = p.sample_time("SampleTime")?;
        let ins: Vec<String> = (1..=sig.inputs.len())
            .map(|k| format!("u1__in{k}"))
            .collect();
        let outs: Vec<String> = (1..=sig.outputs.len())
            .map(|k| format!("u1__out{k}"))
            .collect();
        let code = format!(
            "[{}] = {}({});\n{}",
            outs.join(","),
            sig.name,
            ins.join(","),
            with_ends(&script)
        );
        Ok(Self {
            engine: Engine::default(),
            persistent: has_persistent(&script),
            sig,
            code,
            st,
            inputs: Vec::new(),
            outputs: Vec::new(),
            last: None,
            held: Vec::new(),
        })
    }

    fn call(&mut self, engine_fresh: bool, inputs: &[Vec<f64>]) -> R<Vec<Matrix>> {
        let fail = |e: String| format!("MATLAB Function '{}': {e}", self.sig.name);
        let mut scratch;
        let e = if engine_fresh {
            scratch = Engine::default();
            &mut scratch
        } else {
            &mut self.engine
        };
        for (k, (d, u)) in self.inputs.iter().zip(inputs).enumerate() {
            e.insert_array(&format!("u1__in{}", k + 1), to_array(*d, u).map_err(fail)?)
                .map_err(|e| fail(e.to_string()))?;
        }
        e.execute_script(&self.code)
            .map_err(|e| fail(e.to_string()))?;
        let mut out = Vec::with_capacity(self.sig.outputs.len());
        for (k, name) in self.sig.outputs.iter().enumerate() {
            let m = real_result(e, &format!("u1__out{}", k + 1), &format!("output '{name}'"))
                .map_err(fail)?;
            if m.data().is_empty() {
                return Err(fail(format!("output '{name}' is empty")));
            }
            out.push(m);
        }
        Ok(out)
    }
}

/// The script with every function closed by 'end': the functions of a
/// file may omit it, but local functions after a statement need it.
fn with_ends(script: &str) -> String {
    let mut depth: i64 = 0;
    for line in script.lines() {
        let code = line.split('%').next().unwrap_or("");
        let mut parens = 0i64;
        let mut word = String::new();
        for c in code.chars().chain(std::iter::once(' ')) {
            if ident_char(c) {
                word.push(c);
                continue;
            }
            if parens == 0 {
                match word.as_str() {
                    "function" | "if" | "for" | "while" | "switch" | "try" | "parfor" => depth += 1,
                    "end" => depth -= 1,
                    _ => {}
                }
            }
            word.clear();
            match c {
                '(' | '[' | '{' => parens += 1,
                ')' | ']' | '}' => parens -= 1,
                _ => {}
            }
        }
    }
    if depth <= 0 {
        return script.to_string();
    }
    let mut out = String::with_capacity(script.len() + 16);
    let mut first = true;
    for line in script.lines() {
        if line.trim_start().starts_with("function") && !std::mem::take(&mut first) {
            out.push_str("end\n");
        }
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("end\n");
    out
}

impl SimBlock for MatlabFunction {
    fn ports(&self) -> Ports {
        Ports::new(&vec![true; self.sig.inputs.len()], self.sig.outputs.len())
    }
    fn sample_time(&self) -> SampleTime {
        self.st
    }
    /// The output sizes come from one trial call with zero inputs in a
    /// scratch interpreter (persistent values of the run are untouched).
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.inputs = inputs.to_vec();
        let zeros: Vec<Vec<f64>> = inputs.iter().map(|d| vec![0.; d.len()]).collect();
        let out = self
            .call(true, &zeros)
            .map_err(|e| format!("{e} (the output sizes come from a call with zero inputs)"))?;
        self.outputs = out.iter().map(result_dims).collect();
        Ok(self.outputs.clone())
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        // A fresh interpreter per run: persistent variables start empty.
        self.engine = Engine::default();
        self.last = None;
        self.held = self.outputs.iter().map(|d| vec![0.; d.len()]).collect();
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let inputs: Vec<Vec<f64>> = (0..self.inputs.len()).map(|i| c.u(i).to_vec()).collect();
        let hold = self.persistent
            && (!c.major
                || self
                    .last
                    .as_ref()
                    .is_some_and(|(t, u)| *t == c.t && *u == inputs));
        if !hold {
            let out = self.call(false, &inputs)?;
            for (k, m) in out.iter().enumerate() {
                if m.data().len() != self.outputs[k].len() {
                    return Err(format!(
                        "MATLAB Function '{}': output '{}' changed size from {} to {} elements",
                        self.sig.name,
                        self.sig.outputs[k],
                        self.outputs[k].len(),
                        m.data().len()
                    ));
                }
                self.held[k] = m.data().to_vec();
            }
            if c.major {
                self.last = Some((c.t, inputs));
            }
        }
        for (k, v) in self.held.iter().enumerate() {
            c.y(k).copy_from_slice(v);
        }
        Ok(())
    }
}
