//! `eval_str`: MATLAB expression text -> `SymArray`. Operators and calls go through `funcs::call`;
//! an unknown name applied to sym arguments is an undefined function application `f(x)`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::array::SymArray;
use crate::expr::{Expr, Func, LogicOp};
use crate::funcs::{self, Arg, to_sym};
use crate::parse::{Ast, PostOp, UnOp, parse};
use crate::{Limits, SymError};

/// Evaluation state shared by all symbolic calls of one session.
#[derive(Clone, Debug)]
pub struct Context {
    /// Significant digits for `vpa` (MATLAB default 32).
    pub digits: u32,
    /// Assumption store (`assume`, `assumeAlso`; read through crate::assume's query API).
    pub assumptions: crate::assume::Assumptions,
    /// Warnings raised by the last calls (e.g. isAlways "Unable to prove"); the glue prints them.
    pub warnings: Vec<String>,
    pub cancel: Arc<AtomicBool>,
    pub limits: Limits,
    /// `sympref` values (g3, crate::symfun::Prefs).
    pub prefs: crate::symfun::Prefs,
    /// Deterministic PRNG state for `vpasolve(..., 'Random', true)` (advanced per call).
    pub rng_state: u64,
}

impl Default for Context {
    fn default() -> Context {
        Context {
            digits: 32,
            assumptions: Default::default(),
            warnings: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            limits: Limits::default(),
            prefs: Default::default(),
            rng_state: 0x9E37_79B9_7F4A_7C15,
        }
    }
}

impl Context {
    pub fn check_cancel(&self) -> Result<(), SymError> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(SymError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Evaluate MATLAB expression text to a sym array.
pub fn eval_str(text: &str, ctx: &mut Context) -> Result<SymArray, SymError> {
    let v = eval_str_value(text, ctx)?;
    to_sym(&v, ctx)
}

/// Evaluate MATLAB expression text keeping the output class (`size(x)` stays double).
/// `;`-separated statements (outside brackets) run in order; the last one gives the value.
pub fn eval_str_value(text: &str, ctx: &mut Context) -> Result<Arg, SymError> {
    let stmts = split_statements(text);
    let n = stmts.len();
    for (k, st) in stmts.into_iter().enumerate() {
        let ast = parse(st)?;
        if k + 1 == n {
            return eval_ast(&ast, ctx);
        }
        eval_statement(&ast, ctx)?;
    }
    Err(SymError::Invalid("Empty expression.".into()))
}

/// Top-level statement pieces of `text` (a trailing `;` is dropped).
fn split_statements(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    for (k, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ';' if depth == 0 => {
                out.push(&text[start..k]);
                start = k + 1;
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    let mut out: Vec<&str> = out.into_iter().filter(|s| !s.trim().is_empty()).collect();
    if out.is_empty() {
        out.push(text);
    }
    out
}

/// A statement whose value is discarded: calls run with nargout 0 (`assume(x > 0)`).
fn eval_statement(ast: &Ast, ctx: &mut Context) -> Result<(), SymError> {
    if let Ast::Call(name, args) = ast {
        let vals: Vec<Arg> = args
            .iter()
            .map(|a| eval_ast(a, ctx))
            .collect::<Result<_, _>>()?;
        return match funcs::call(name, &vals, 0, ctx) {
            Some(r) => r.map(|_| ()),
            None => apply_unknown(name, &vals, ctx).map(|_| ()),
        };
    }
    eval_ast(ast, ctx).map(|_| ())
}

fn call1(name: &str, args: &[Arg], ctx: &mut Context) -> Result<Arg, SymError> {
    match funcs::call(name, args, 1, ctx) {
        Some(r) => r?
            .into_iter()
            .next()
            .ok_or_else(|| SymError::Invalid("Too many output arguments.".into())),
        None => apply_unknown(name, args, ctx),
    }
}

/// `f(args)` for a name the registry does not know: elementwise function application.
fn apply_unknown(name: &str, args: &[Arg], ctx: &mut Context) -> Result<Arg, SymError> {
    if args.is_empty() {
        return Err(SymError::Invalid(format!(
            "Undefined function or variable '{name}'."
        )));
    }
    let syms: Vec<SymArray> = args
        .iter()
        .map(|a| to_sym(a, ctx))
        .collect::<Result<_, _>>()?;
    let func = Func::from_name(name);
    let mut dims: Option<Vec<usize>> = None;
    for s in &syms {
        if !s.is_scalar() {
            match &dims {
                None => dims = Some(s.dims.clone()),
                Some(d) if *d != s.dims => {
                    return Err(SymError::Invalid(
                        "Arrays have incompatible sizes for this operation.".into(),
                    ));
                }
                _ => {}
            }
        }
    }
    let dims = dims.unwrap_or_else(|| vec![1, 1]);
    let n: usize = dims.iter().product();
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        ctx.check_cancel()?;
        let a: Vec<Expr> = syms
            .iter()
            .map(|s| s.data[if s.is_scalar() { 0 } else { k }].clone())
            .collect();
        out.push(Expr::func(func.clone(), a));
    }
    Ok(Arg::Sym(SymArray::from_vec(out, &dims)?))
}

/// Evaluate a parsed expression. Recursion depth is bounded by the parser's depth cap.
pub fn eval_ast(ast: &Ast, ctx: &mut Context) -> Result<Arg, SymError> {
    ctx.check_cancel()?;
    match ast {
        Ast::Num(n) => Ok(Arg::Sym(SymArray::scalar(Expr::num(n.clone())))),
        Ast::Name(name) => Ok(Arg::Sym(SymArray::scalar(name_value(name)))),
        Ast::Call(name, args) => {
            let vals: Vec<Arg> = args
                .iter()
                .map(|a| eval_ast(a, ctx))
                .collect::<Result<_, _>>()?;
            call1(name, &vals, ctx)
        }
        Ast::Unary(op, inner) => {
            let v = eval_ast(inner, ctx)?;
            match op {
                UnOp::Plus => Ok(Arg::Sym(to_sym(&v, ctx)?)),
                UnOp::Minus => call1("uminus", &[v], ctx),
                UnOp::Not => call1("not", &[v], ctx),
            }
        }
        Ast::Chain(first, rest) => {
            let mut acc = eval_ast(first, ctx)?;
            for (op, rhs) in rest {
                let r = eval_ast(rhs, ctx)?;
                acc = call1(op.func_name(), &[acc, r], ctx)?;
            }
            Ok(acc)
        }
        Ast::Postfix(inner, ops) => {
            let mut v = eval_ast(inner, ctx)?;
            for op in ops {
                let name = match op {
                    PostOp::Transpose => "transpose",
                    PostOp::CTranspose => "ctranspose",
                };
                v = call1(name, &[v], ctx)?;
            }
            Ok(v)
        }
        Ast::Matrix(rows) => {
            let mut row_vals = Vec::with_capacity(rows.len());
            for row in rows {
                let vals: Vec<Arg> = row
                    .iter()
                    .map(|a| eval_ast(a, ctx))
                    .collect::<Result<_, _>>()?;
                row_vals.push(call1("horzcat", &vals, ctx)?);
            }
            if row_vals.is_empty() {
                return Ok(Arg::Sym(SymArray::empty(0, 0)));
            }
            call1("vertcat", &row_vals, ctx)
        }
    }
}

/// Value of a bare name in symbolic text.
pub fn name_value(name: &str) -> Expr {
    match name {
        "pi" => Expr::pi(),
        "i" | "j" => Expr::i(),
        "Inf" | "inf" => Expr::inf(),
        "NaN" | "nan" => Expr::nan(),
        "symtrue" => Expr::boolean(true),
        "symfalse" => Expr::boolean(false),
        _ => Expr::sym(name),
    }
}

/// Logical operator node helper for funcs.rs.
pub fn logic2(op: LogicOp, a: &Expr, b: &Expr) -> Expr {
    Expr::logic(op, vec![a.clone(), b.clone()])
}
