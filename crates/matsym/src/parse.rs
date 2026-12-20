//! MATLAB expression text -> `Ast` (evaluated by eval.rs). Numbers are exact (`0.1` is 1/10,
//! `1e-3` is 1/1000, `2i`, `1.5j`); `i`/`j` are always the imaginary unit (no workspace here).
//! Precedence as MATLAB, low to high: `|`, `&`, relations, `+ -`, `* / \ .* ./ .\`, unary
//! `+ - ~`, `^ .^` (left-assoc, operand may carry unary signs: `2^-1`), postfix `' .'`.
//! `-x^2` is `-(x^2)`. Nesting depth is capped at 128 (SymError::TooDeep), so no stack overflow.

use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::SymError;
use crate::num::Number;

/// Max nesting depth of parentheses, brackets, calls and prefix operators.
pub const MAX_PARSE_DEPTH: usize = 128;
/// Max decimal exponent of a literal (`1e400` is exact, `1e100000` is rejected).
const MAX_LITERAL_EXP: i64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    MTimes,
    MRDivide,
    MLDivide,
    Times,
    RDivide,
    LDivide,
    MPower,
    Power,
}

impl Op {
    /// MATLAB function name of the operator.
    pub fn func_name(self) -> &'static str {
        match self {
            Op::Or => "or",
            Op::And => "and",
            Op::Eq => "eq",
            Op::Ne => "ne",
            Op::Lt => "lt",
            Op::Le => "le",
            Op::Gt => "gt",
            Op::Ge => "ge",
            Op::Plus => "plus",
            Op::Minus => "minus",
            Op::MTimes => "mtimes",
            Op::MRDivide => "mrdivide",
            Op::MLDivide => "mldivide",
            Op::Times => "times",
            Op::RDivide => "rdivide",
            Op::LDivide => "ldivide",
            Op::MPower => "mpower",
            Op::Power => "power",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Plus,
    Minus,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostOp {
    Transpose,
    CTranspose,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ast {
    Num(Number),
    Name(String),
    Call(String, Vec<Ast>),
    Unary(UnOp, Box<Ast>),
    /// Left-associative chain `first op1 x1 op2 x2 ...` (kept flat so long sums are not deep).
    Chain(Box<Ast>, Vec<(Op, Ast)>),
    Postfix(Box<Ast>, Vec<PostOp>),
    /// Rows of elements.
    Matrix(Vec<Vec<Ast>>),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(Number),
    Ident(String),
    Op(&'static str),
    LParen,
    RParen,
    LBrack,
    RBrack,
    Comma,
    Semi,
    Newline,
    Quote,
    DotQuote,
    End,
}

#[derive(Clone, Debug)]
struct Token {
    tok: Tok,
    space_before: bool,
    space_after: bool,
}

fn err(m: impl Into<String>) -> SymError {
    SymError::Invalid(m.into())
}

fn ends_value(t: &Tok) -> bool {
    matches!(
        t,
        Tok::Num(_) | Tok::Ident(_) | Tok::RParen | Tok::RBrack | Tok::Quote | Tok::DotQuote
    )
}

fn pow10(e: u64) -> UBig {
    let mut r = UBig::ONE;
    let mut b = UBig::from(10u8);
    let mut e = e;
    while e > 0 {
        if e & 1 == 1 {
            r *= &b;
        }
        e >>= 1;
        if e > 0 {
            b = &b * &b;
        }
    }
    r
}

fn lex_number(s: &[char], i: &mut usize) -> Result<Number, SymError> {
    let mut digits = String::new();
    let mut frac = 0i64;
    while *i < s.len() && s[*i].is_ascii_digit() {
        digits.push(s[*i]);
        *i += 1;
    }
    if *i < s.len() && s[*i] == '.' && !matches!(s.get(*i + 1), Some('*' | '/' | '\\' | '^' | '\''))
    {
        *i += 1;
        while *i < s.len() && s[*i].is_ascii_digit() {
            digits.push(s[*i]);
            frac += 1;
            *i += 1;
        }
    }
    if digits.is_empty() {
        return Err(err("Invalid number."));
    }
    let mut exp = 0i64;
    if *i < s.len() && matches!(s[*i], 'e' | 'E' | 'd' | 'D') {
        let mut k = *i + 1;
        let mut neg = false;
        if k < s.len() && matches!(s[k], '+' | '-') {
            neg = s[k] == '-';
            k += 1;
        }
        if k < s.len() && s[k].is_ascii_digit() {
            let mut v = 0i64;
            while k < s.len() && s[k].is_ascii_digit() {
                v = v
                    .saturating_mul(10)
                    .saturating_add(s[k] as i64 - '0' as i64);
                k += 1;
            }
            exp = if neg { -v } else { v };
            *i = k;
        }
    }
    let e = exp.saturating_sub(frac);
    if e.unsigned_abs() > MAX_LITERAL_EXP as u64 {
        return Err(err(format!(
            "Number literal is too large. The maximum exponent is {MAX_LITERAL_EXP}."
        )));
    }
    let mant: UBig = digits.parse().map_err(|_| err("Invalid number."))?;
    let value = if e >= 0 {
        RBig::from(IBig::from(mant * pow10(e as u64)))
    } else {
        RBig::from_parts(IBig::from(mant), pow10((-e) as u64))
    };
    if *i < s.len()
        && matches!(s[*i], 'i' | 'j')
        && !s
            .get(*i + 1)
            .is_some_and(|c| c.is_alphanumeric() || *c == '_')
    {
        *i += 1;
        return Ok(Number::new(RBig::ZERO, value));
    }
    Ok(Number::real(value))
}

/// `raw_floats`: a literal with a point or exponent stays text (`Tok::Ident`), so display
/// code can print it as written instead of as an exact rational.
fn lex(text: &str, raw_floats: bool) -> Result<Vec<Token>, SymError> {
    let s: Vec<char> = text.chars().collect();
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0;
    let mut bracket = 0usize;
    let mut space = false;
    while i < s.len() {
        let c = s[i];
        if c == ' ' || c == '\t' || c == '\r' {
            space = true;
            i += 1;
            continue;
        }
        if c == '.' && s.get(i + 1) == Some(&'.') && s.get(i + 2) == Some(&'.') {
            // Continuation `...`: skip to end of line.
            while i < s.len() && s[i] != '\n' {
                i += 1;
            }
            i += 1;
            space = true;
            continue;
        }
        let prev_value = out.last().is_some_and(|t| ends_value(&t.tok));
        let tok = if c == '\n' {
            i += 1;
            if bracket == 0 {
                space = true;
                continue;
            }
            Tok::Newline
        } else if c.is_ascii_digit()
            || (c == '.' && s.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            let st = i;
            let n = lex_number(&s, &mut i)?;
            if raw_floats
                && s[st..i]
                    .iter()
                    .any(|c| matches!(c, '.' | 'e' | 'E' | 'd' | 'D'))
            {
                Tok::Ident(s[st..i].iter().collect())
            } else {
                Tok::Num(n)
            }
        } else if c.is_alphabetic() {
            let st = i;
            while i < s.len() && (s[i].is_alphanumeric() || s[i] == '_') {
                i += 1;
            }
            Tok::Ident(s[st..i].iter().collect())
        } else {
            let two: String = s[i..(i + 2).min(s.len())].iter().collect();
            let t2 = match two.as_str() {
                "==" => Some(Tok::Op("==")),
                "~=" | "!=" => Some(Tok::Op("~=")),
                "<=" => Some(Tok::Op("<=")),
                ">=" => Some(Tok::Op(">=")),
                "&&" => Some(Tok::Op("&")),
                "||" => Some(Tok::Op("|")),
                ".*" => Some(Tok::Op(".*")),
                "./" => Some(Tok::Op("./")),
                ".\\" => Some(Tok::Op(".\\")),
                ".^" => Some(Tok::Op(".^")),
                ".'" => Some(Tok::DotQuote),
                _ => None,
            };
            if let Some(t) = t2 {
                i += 2;
                t
            } else {
                i += 1;
                match c {
                    '+' => Tok::Op("+"),
                    '-' => Tok::Op("-"),
                    '*' => Tok::Op("*"),
                    '/' => Tok::Op("/"),
                    '\\' => Tok::Op("\\"),
                    '^' => Tok::Op("^"),
                    '<' => Tok::Op("<"),
                    '>' => Tok::Op(">"),
                    '&' => Tok::Op("&"),
                    '|' => Tok::Op("|"),
                    '~' | '!' => Tok::Op("~"),
                    '(' => Tok::LParen,
                    ')' => Tok::RParen,
                    '[' => {
                        bracket += 1;
                        Tok::LBrack
                    }
                    ']' => {
                        bracket = bracket.saturating_sub(1);
                        Tok::RBrack
                    }
                    ',' => Tok::Comma,
                    ';' => Tok::Semi,
                    '\'' if prev_value && (!space || bracket == 0) => Tok::Quote,
                    '\'' | '"' => {
                        return Err(err(
                            "Text literals are not supported in symbolic expressions.",
                        ));
                    }
                    _ => return Err(err(format!("Invalid character '{c}' in expression."))),
                }
            }
        };
        if let Some(last) = out.last_mut() {
            last.space_after = space;
        }
        out.push(Token {
            tok,
            space_before: space,
            space_after: false,
        });
        space = false;
    }
    if let Some(last) = out.last_mut() {
        last.space_after = true;
    }
    out.push(Token {
        tok: Tok::End,
        space_before: true,
        space_after: true,
    });
    Ok(out)
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    depth: usize,
    /// True at the top level of a matrix literal (whitespace separates elements).
    in_matrix: bool,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }
    fn tok(&self) -> &Token {
        &self.toks[self.pos]
    }
    fn bump(&mut self) -> Tok {
        let t = self.toks[self.pos].tok.clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }
    fn enter(&mut self) -> Result<(), SymError> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            return Err(SymError::TooDeep {
                limit: MAX_PARSE_DEPTH,
            });
        }
        Ok(())
    }
    fn leave(&mut self) {
        self.depth -= 1;
    }
    fn is_op(&self, ops: &[&str]) -> Option<&'static str> {
        match self.peek() {
            Tok::Op(o) if ops.contains(o) => Some(o),
            _ => None,
        }
    }

    /// Expression outside matrix element context (parentheses, call arguments).
    fn expr_nested(&mut self) -> Result<Ast, SymError> {
        self.enter()?;
        let saved = self.in_matrix;
        self.in_matrix = false;
        let r = self.or();
        self.in_matrix = saved;
        self.leave();
        r
    }

    fn chain(
        &mut self,
        ops: &[(&str, Op)],
        next: fn(&mut Parser) -> Result<Ast, SymError>,
    ) -> Result<Ast, SymError> {
        let first = next(self)?;
        let mut rest = Vec::new();
        loop {
            let names: Vec<&str> = ops.iter().map(|(n, _)| *n).collect();
            let Some(o) = self.is_op(&names) else { break };
            if self.in_matrix
                && (o == "+" || o == "-")
                && self.tok().space_before
                && !self.tok().space_after
            {
                break;
            }
            let op = ops.iter().find(|(n, _)| *n == o).map(|(_, op)| *op);
            let Some(op) = op else { break };
            self.bump();
            rest.push((op, next(self)?));
        }
        Ok(if rest.is_empty() {
            first
        } else {
            Ast::Chain(Box::new(first), rest)
        })
    }

    fn or(&mut self) -> Result<Ast, SymError> {
        self.chain(&[("|", Op::Or)], Parser::and)
    }
    fn and(&mut self) -> Result<Ast, SymError> {
        self.chain(&[("&", Op::And)], Parser::rel)
    }
    fn rel(&mut self) -> Result<Ast, SymError> {
        self.chain(
            &[
                ("==", Op::Eq),
                ("~=", Op::Ne),
                ("<", Op::Lt),
                ("<=", Op::Le),
                (">", Op::Gt),
                (">=", Op::Ge),
            ],
            Parser::add,
        )
    }
    fn add(&mut self) -> Result<Ast, SymError> {
        self.chain(&[("+", Op::Plus), ("-", Op::Minus)], Parser::mul)
    }
    fn mul(&mut self) -> Result<Ast, SymError> {
        self.chain(
            &[
                ("*", Op::MTimes),
                ("/", Op::MRDivide),
                ("\\", Op::MLDivide),
                (".*", Op::Times),
                ("./", Op::RDivide),
                (".\\", Op::LDivide),
            ],
            Parser::unary,
        )
    }
    fn unary(&mut self) -> Result<Ast, SymError> {
        if let Some(o) = self.is_op(&["+", "-", "~"]) {
            self.bump();
            self.enter()?;
            let inner = self.unary();
            self.leave();
            let op = match o {
                "+" => UnOp::Plus,
                "-" => UnOp::Minus,
                _ => UnOp::Not,
            };
            return Ok(Ast::Unary(op, Box::new(inner?)));
        }
        self.power()
    }
    /// `^`, `.^`, `'` and `.'` share one level, left to right (as src/syntax.rs): `a.^2'` is `(a.^2)'`.
    /// Every wrap of `acc` (Chain, Postfix) nests the tree one level, so it counts against the depth cap
    /// (`1^1.'^1.'...` would otherwise build an unbounded tree that eval walks recursively).
    fn power(&mut self) -> Result<Ast, SymError> {
        let start_depth = self.depth;
        let r = self.power_inner();
        self.depth = start_depth;
        r
    }
    fn power_inner(&mut self) -> Result<Ast, SymError> {
        let mut acc = self.postfix()?;
        let mut rest = Vec::new();
        loop {
            if let Some(o) = self.is_op(&["^", ".^"]) {
                self.bump();
                let op = if o == "^" { Op::MPower } else { Op::Power };
                rest.push((op, self.power_operand()?));
                continue;
            }
            let mut ops = Vec::new();
            loop {
                match self.peek() {
                    Tok::Quote => ops.push(PostOp::CTranspose),
                    Tok::DotQuote => ops.push(PostOp::Transpose),
                    _ => break,
                }
                self.bump();
            }
            if ops.is_empty() {
                break;
            }
            if !rest.is_empty() {
                self.enter()?;
                acc = Ast::Chain(Box::new(acc), std::mem::take(&mut rest));
            }
            self.enter()?;
            acc = Ast::Postfix(Box::new(acc), ops);
        }
        Ok(if rest.is_empty() {
            acc
        } else {
            Ast::Chain(Box::new(acc), rest)
        })
    }
    fn power_operand(&mut self) -> Result<Ast, SymError> {
        if let Some(o) = self.is_op(&["+", "-", "~"]) {
            self.bump();
            // A signed exponent takes the rest of the power level: 2^-3^2 = 2^-(3^2) (as src/syntax.rs).
            self.enter()?;
            let inner = self.unary();
            self.leave();
            let op = match o {
                "+" => UnOp::Plus,
                "-" => UnOp::Minus,
                _ => UnOp::Not,
            };
            return Ok(Ast::Unary(op, Box::new(inner?)));
        }
        self.primary()
    }
    fn postfix(&mut self) -> Result<Ast, SymError> {
        let base = self.primary()?;
        let mut ops = Vec::new();
        loop {
            match self.peek() {
                Tok::Quote => ops.push(PostOp::CTranspose),
                Tok::DotQuote => ops.push(PostOp::Transpose),
                _ => break,
            }
            self.bump();
        }
        Ok(if ops.is_empty() {
            base
        } else {
            Ast::Postfix(Box::new(base), ops)
        })
    }
    fn primary(&mut self) -> Result<Ast, SymError> {
        match self.bump() {
            Tok::Num(n) => Ok(Ast::Num(n)),
            Tok::Ident(name) => {
                if *self.peek() == Tok::LParen && !(self.in_matrix && self.tok().space_before) {
                    self.bump();
                    let mut args = Vec::new();
                    if *self.peek() != Tok::RParen {
                        loop {
                            args.push(self.expr_nested()?);
                            match self.bump() {
                                Tok::Comma => continue,
                                Tok::RParen => break,
                                _ => return Err(err("Invalid expression: expected ',' or ')'.")),
                            }
                        }
                    } else {
                        self.bump();
                    }
                    Ok(Ast::Call(name, args))
                } else {
                    Ok(Ast::Name(name))
                }
            }
            Tok::LParen => {
                let e = self.expr_nested()?;
                if self.bump() != Tok::RParen {
                    return Err(err("Invalid expression: unbalanced parentheses."));
                }
                Ok(e)
            }
            Tok::LBrack => self.matrix(),
            Tok::End => Err(err("Invalid expression: unexpected end of input.")),
            t => Err(err(format!(
                "Invalid expression: unexpected {}.",
                tok_text(&t)
            ))),
        }
    }
    fn matrix(&mut self) -> Result<Ast, SymError> {
        self.enter()?;
        let saved = self.in_matrix;
        self.in_matrix = true;
        let r = self.matrix_body();
        self.in_matrix = saved;
        self.leave();
        r
    }
    fn matrix_body(&mut self) -> Result<Ast, SymError> {
        let mut rows: Vec<Vec<Ast>> = Vec::new();
        let mut row: Vec<Ast> = Vec::new();
        loop {
            match self.peek() {
                Tok::RBrack => {
                    self.bump();
                    if !row.is_empty() {
                        rows.push(row);
                    }
                    return Ok(Ast::Matrix(rows));
                }
                Tok::Semi | Tok::Newline => {
                    self.bump();
                    if !row.is_empty() {
                        rows.push(std::mem::take(&mut row));
                    }
                }
                Tok::Comma => {
                    self.bump();
                }
                Tok::End => return Err(err("Invalid expression: unbalanced brackets.")),
                _ => {
                    row.push(self.or()?);
                    match self.peek() {
                        Tok::Comma | Tok::Semi | Tok::Newline | Tok::RBrack => {}
                        _ if self.tok().space_before => {}
                        t => {
                            return Err(err(format!(
                                "Invalid expression: unexpected {}.",
                                tok_text(t)
                            )));
                        }
                    }
                }
            }
        }
    }
}

fn tok_text(t: &Tok) -> String {
    match t {
        Tok::Num(_) => "number".into(),
        Tok::Ident(s) => format!("'{s}'"),
        Tok::Op(o) => format!("'{o}'"),
        Tok::LParen => "'('".into(),
        Tok::RParen => "')'".into(),
        Tok::LBrack => "'['".into(),
        Tok::RBrack => "']'".into(),
        Tok::Comma => "','".into(),
        Tok::Semi => "';'".into(),
        Tok::Newline => "newline".into(),
        Tok::Quote => "'''".into(),
        Tok::DotQuote => "'.''".into(),
        Tok::End => "end of input".into(),
    }
}

/// Parse one MATLAB expression.
pub fn parse(text: &str) -> Result<Ast, SymError> {
    parse_with(text, false)
}

/// Parse display text for layout: decimal literals stay `Ast::Name(text)` (`pretty(vpa(pi,10))`).
pub fn parse_display(text: &str) -> Result<Ast, SymError> {
    parse_with(text, true)
}

fn parse_with(text: &str, raw_floats: bool) -> Result<Ast, SymError> {
    let toks = lex(text, raw_floats)?;
    let mut p = Parser {
        toks,
        pos: 0,
        depth: 0,
        in_matrix: false,
    };
    if *p.peek() == Tok::End {
        return Err(err("Invalid expression: empty input."));
    }
    let e = p.or()?;
    if *p.peek() != Tok::End {
        return Err(err(format!(
            "Invalid expression: unexpected {}.",
            tok_text(p.peek())
        )));
    }
    Ok(e)
}
