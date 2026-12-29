//! Inlined handle calls in slot loops (L1b piece A).
//!
//! `y(i) = f(args...)` where `f` is a handle variable the loop does not
//! write: an anonymous handle whose body is a scalar expression of its
//! parameters (or one call to a plain function file), or `@name` of a plain
//! function file. The callee becomes one bounded `E::Inline` node: arguments
//! are evaluated once, in source order, into private locals; the body runs
//! as assignments and lazy if/elseif/else over those locals only; the result
//! is one local. Nothing is substituted textually and no caller slot is
//! written by the callee. Every runtime case the slot form cannot do (complex
//! result, logical where a double is needed, any guard) falls back for the
//! whole statement to the general call: the callee is pure, so re-running it
//! there is safe and gives the general path's value or error.
//!
//! Everything the inlined code depends on besides the code itself is a
//! `Dep`: the handle value (identity), expanded cell contents, the resolved
//! callee (program identity) and the builtin and constant names it uses.
//! Plans and rejections are reused only while every dependency holds.
use super::{Builtin, Compiler, E, SMALL, Shape};
use crate::{
    Array, FunctionHandle,
    engine::{
        Engine,
        scalar_loops::Scalar,
        user_functions::{self, HandleScope, ResolvedFunction},
    },
    syntax::{AnonymousFunction, Expr, Statement, StatementKind},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Most locals of all inlined calls of one loop plan.
const MAX_LOCALS: usize = 4096;
/// Most arguments of one inlined call.
const MAX_ARGS: usize = 64;

/// One inlined call: `args` go to locals `base..base + args.len()`, the
/// callee's other locals follow (`count` in all), `out` holds the result.
#[derive(Clone)]
pub(super) struct Inline {
    pub(super) args: Vec<E>,
    pub(super) base: usize,
    pub(super) count: usize,
    pub(super) body: Vec<S>,
    pub(super) out: usize,
    /// Fixed per-call statement steps when `body` has no `S::If` (`Some(0)` for
    /// anonymous handles, `Some(body.len())` for straight-line leaf files), or
    /// `None` when `S::If` branches decide steps at run time.
    pub(super) fixed_steps: Option<usize>,
    /// Maximum block/function `statement_depth` levels this call needs above
    /// its call site (0 for a pure anonymous handle, >= 1 for a leaf file).
    pub(super) block_depth: usize,
    /// True for an anonymous handle (shares caller's `evaluated_elements`),
    /// false for a leaf function file (resets `evaluated_elements` per statement).
    pub(super) is_anonymous: bool,
    /// Both named and anonymous handles charge the returned scalar in
    /// call_handle. A direct leaf call inside an anonymous body skips that step.
    pub(super) via_handle: bool,
    /// Peak `evaluation_units` of any statement/condition in a leaf callee body
    /// (unused for anonymous handles, whose peak depends on caller's `so_far`).
    pub(super) eval_units: usize,
}
/// A statement of an inlined body.
#[derive(Clone)]
pub(super) enum S {
    Set(usize, E),
    /// if/elseif branches, then the else body. Only the taken branch runs.
    If(Vec<(E, Vec<S>)>, Vec<S>),
}
/// Where a name of inlined code is resolved.
#[derive(Clone)]
pub(super) enum Lookup {
    /// The lookup every caller shares (a `@name` handle made for a function
    /// that is none of its maker's own: `ctx_path_function`).
    Path,
    /// Inside the body of this anonymous handle (its kept scope).
    Handle(FunctionHandle),
}
/// What a compiled (or rejected) inline call depends on.
pub(super) enum Dep {
    /// The handle variable still holds this very handle value.
    Handle(String, FunctionHandle),
    /// The cell variable still holds real double scalars with these bits.
    Cell(String, Vec<u64>),
    /// `name` still resolves to the same function of the same program.
    Callee {
        lookup: Lookup,
        name: String,
        function: ResolvedFunction,
    },
    /// The builtin or constant `name` is still no function at `lookup`.
    Free { lookup: Lookup, name: String },
    /// The builtin or constant `name` of a function file is no function:
    /// no file in the file's private `folder`, none where the loop resolves it.
    Leaf {
        folder: Option<PathBuf>,
        name: String,
    },
}
impl Dep {
    fn name(&self) -> &str {
        match self {
            Dep::Handle(n, _) | Dep::Cell(n, _) => n,
            Dep::Callee { name, .. } | Dep::Free { name, .. } | Dep::Leaf { name, .. } => name,
        }
    }
}

fn no<T>(c: &mut Compiler<'_>, why: &str) -> Option<T> {
    c.set_dynamic_reject(|| format!("inline:{why}"));
    None
}

/// `var(args)` where `var` holds `handle`, or None (reason recorded).
pub(super) fn call(
    c: &mut Compiler<'_>,
    var: &str,
    handle: FunctionHandle,
    args: &[Expr],
    depth: usize,
) -> Option<E> {
    c.deps.push(Dep::Handle(var.into(), handle.clone()));
    if super::super::lang_more::slot_bound(c.engine, var) {
        return no(c, "global-or-persistent");
    }
    let mut values = Vec::with_capacity(args.len());
    for a in args {
        match a {
            Expr::CellContents(n, index) if matches!(index.as_slice(), [Expr::All]) => {
                if !c.variable(n)
                    || c.writes.contains(n)
                    || super::super::lang_more::slot_bound(c.engine, n)
                {
                    return no(c, "cell-arg");
                }
                let Some(bits) = cell_bits(c.engine.container_variables.get(n)) else {
                    return no(c, "cell-arg");
                };
                values.extend(
                    bits.iter()
                        .map(|b| E::Literal(Scalar::Double(f64::from_bits(*b)))),
                );
                c.deps.push(Dep::Cell(n.clone(), bits));
            }
            a => values.push(c.expr(a, depth + 1)?),
        }
        if values.len() > MAX_ARGS {
            return no(c, "size");
        }
    }
    if let Some((function, captured)) = handle.anonymous_parts() {
        anonymous(c, &handle, function, captured, values, depth + 1)
    } else if handle.is_global() {
        let name = handle.name()?.to_string();
        match c.engine.ctx_path_function(&name) {
            Ok(Some(f)) => leaf(c, Lookup::Path, &name, f, values, depth + 1),
            Ok(None) => no(c, "builtin-handle"),
            Err(_) => no(c, "resolve"),
        }
    } else {
        no(c, "handle-kind")
    }
}

/// `var(args)` inside a small-vector expression (`Compiler::shaped`, L2b):
/// an anonymous handle whose arguments are scalars or columns of at most
/// `SMALL` rows and whose body is built from its parameters, real double
/// captures of at most `SMALL` x `SMALL`, numbers, constants, matrix literals
/// of scalars, unary minus and the binary operators of `shape_binary`. The
/// result (a scalar or such a column) is one scalar tree per element over the
/// argument element trees, with the general path's operations in its order;
/// no locals. Arguments no element uses go to `Compiler::shape_checks`, so
/// their guards still run. None (reason recorded) for anything else.
pub(super) fn shaped_call(
    c: &mut Compiler<'_>,
    var: &str,
    handle: FunctionHandle,
    args: &[Expr],
    depth: usize,
    shapes: &mut Vec<(usize, usize, usize)>,
) -> Option<Shape> {
    c.deps.push(Dep::Handle(var.into(), handle.clone()));
    if super::super::lang_more::slot_bound(c.engine, var) {
        return no(c, "global-or-persistent");
    }
    let Some((function, captured)) = handle.anonymous_parts() else {
        return no(c, "vector-handle-kind");
    };
    if function.params.last().is_some_and(|p| p == "varargin") {
        return no(c, "varargin");
    }
    if function.params.len() != args.len() {
        return no(c, "arity");
    }
    if handle
        .scope()
        .is_some_and(|s| s.downcast_ref::<HandleScope>().is_none())
    {
        return no(c, "scope");
    }
    let mut vars = BTreeMap::new();
    for (n, value) in captured {
        let Array::Numeric(m) = value else {
            return no(c, "capture");
        };
        let (r, k) = (m.rows(), m.cols());
        if m.is_nd() || r == 0 || k == 0 || r > SMALL || k > SMALL {
            return no(c, "capture");
        }
        let mut elems: Vec<E> = m
            .data()
            .iter()
            .map(|x| E::Literal(Scalar::Double(*x)))
            .collect();
        let shape = if elems.len() == 1 {
            Shape::Scalar(elems.pop()?)
        } else {
            Shape::Matrix(r, k, elems)
        };
        vars.insert(n.clone(), (shape, true));
    }
    let mut unused = Vec::new();
    for (p, a) in function.params.iter().zip(args) {
        let shape = c.shaped(a, depth + 1, shapes)?;
        if matches!(shape, Shape::Matrix(_, k, _) if k != 1) {
            return no(c, "vector-arg");
        }
        if p == "~" {
            unused.push(shape);
        } else {
            vars.insert(p.clone(), (shape, false));
        }
    }
    let cx = Cx {
        vars: BTreeMap::new(),
        defined: BTreeSet::new(),
        kind: Kind::Anonymous(handle.clone()),
    };
    // Call at `depth`, handle at +1, body at +2: the scalar path's (and General's) levels.
    let out = shaped_body(c, &cx, &mut vars, &function.body, depth + 2)?;
    if matches!(out, Shape::Matrix(_, k, _) if k != 1) {
        return no(c, "vector-result");
    }
    // A parameter shadows a capture of its name. Every argument is checked
    // before the body, used or not: the general path evaluates all call
    // arguments first, so a use behind `||`/`&&` must not skip an argument's
    // error. Literals and slots cannot fail and need no check.
    for p in &function.params {
        if let Some((shape, _)) = vars.remove(p) {
            unused.push(shape);
        }
    }
    let can_fail = |e: &E| !matches!(e, E::Literal(_) | E::Slot(_));
    for shape in unused {
        match shape {
            Shape::Scalar(e) => {
                if can_fail(&e) {
                    c.shape_checks.push(e);
                }
            }
            Shape::Matrix(_, _, es) => c.shape_checks.extend(es.into_iter().filter(can_fail)),
        }
    }
    if let Some(limit) = c.engine.limits.evaluation_units {
        let nodes = match &out {
            Shape::Scalar(e) => super::tree_nodes(e),
            Shape::Matrix(_, _, es) => es.iter().map(super::tree_nodes).sum(),
        };
        if nodes > limit {
            c.volatile = true;
            return no(c, "eval-units");
        }
    }
    Some(out)
}

/// The body of a `shaped_call` handle. `vars`: parameter and capture shapes,
/// with true once an element tree uses them (captures start true).
fn shaped_body(
    c: &mut Compiler<'_>,
    cx: &Cx,
    vars: &mut BTreeMap<String, (Shape, bool)>,
    e: &Expr,
    depth: usize,
) -> Option<Shape> {
    if depth >= 32 || c.engine.evaluation_depth + depth >= 128 {
        if depth < 32 {
            c.volatile = true;
        }
        return no(c, "expr-depth");
    }
    c.inline_depth = c.inline_depth.max(depth);
    let shape = match e {
        Expr::Number(x) => Shape::Scalar(E::Literal(Scalar::Double(*x))),
        Expr::Name(n) => {
            if let Some((shape, used)) = vars.get_mut(n) {
                *used = true;
                match shape {
                    Shape::Scalar(e) => Shape::Scalar(e.clone()),
                    Shape::Matrix(r, k, es) => Shape::Matrix(*r, *k, es.clone()),
                }
            } else if let Some(v) = constant(n) {
                if !free(c, cx, n) {
                    c.volatile = true;
                    return no(c, &format!("shadowed:{n}"));
                }
                Shape::Scalar(E::Literal(v))
            } else {
                return no(c, &format!("name:{n}"));
            }
        }
        Expr::Matrix(rows) => {
            let r = rows.len();
            let k = rows.first().map_or(0, Vec::len);
            if r == 0 || k == 0 || r > SMALL || k > SMALL || rows.iter().any(|row| row.len() != k) {
                return no(c, "vector-literal");
            }
            let mut elems = vec![None; r * k];
            for (i, row) in rows.iter().enumerate() {
                for (j, el) in row.iter().enumerate() {
                    let Shape::Scalar(x) = shaped_body(c, cx, vars, el, depth + 1)? else {
                        return no(c, "vector-literal");
                    };
                    elems[j * r + i] = Some(x);
                }
            }
            let mut elems: Vec<E> = elems.into_iter().collect::<Option<_>>()?;
            if elems.len() == 1 {
                Shape::Scalar(elems.pop()?)
            } else {
                Shape::Matrix(r, k, elems)
            }
        }
        Expr::Unary(neg, x) => super::shape_unary(*neg, shaped_body(c, cx, vars, x, depth + 1)?),
        Expr::Binary(op, a, b) if super::binary_supported(op) => {
            let a = shaped_body(c, cx, vars, a, depth + 1)?;
            let b = shaped_body(c, cx, vars, b, depth + 1)?;
            let Some(shape) = super::shape_binary(op, a, b) else {
                return no(c, "vector-op");
            };
            shape
        }
        _ => return no(c, "vector-expr"),
    };
    let Some(shape) = super::shape_bounded(shape) else {
        return no(c, "size");
    };
    Some(shape)
}

/// The bits of a cell of real double scalars, in linear order.
fn cell_bits(value: Option<&Array>) -> Option<Vec<u64>> {
    let Some(Array::Cell(cell)) = value else {
        return None;
    };
    (0..cell.len())
        .map(|i| match cell.get_linear(i).ok().map(|a| &**a) {
            Some(Array::Numeric(m)) if m.len() == 1 && !m.is_nd() => Some(m.data()[0].to_bits()),
            _ => None,
        })
        .collect()
}

/// Names of inlined code: what each stands for, which have a value here.
struct Cx {
    vars: BTreeMap<String, E>,
    defined: BTreeSet<String>,
    kind: Kind,
}
enum Kind {
    /// An anonymous body: calls resolve in the handle's scope.
    Anonymous(FunctionHandle),
    /// A function file: builtins must not be shadowed in its private folder.
    Leaf(Option<PathBuf>),
}

fn alloc(c: &mut Compiler<'_>, n: usize) -> Option<usize> {
    let base = c.locals;
    c.locals = c.locals.checked_add(n).filter(|&k| k <= MAX_LOCALS)?;
    Some(base)
}

fn anonymous(
    c: &mut Compiler<'_>,
    handle: &FunctionHandle,
    function: &AnonymousFunction,
    captured: &[(String, Array)],
    args: Vec<E>,
    depth: usize,
) -> Option<E> {
    if function.params.last().is_some_and(|p| p == "varargin") {
        return no(c, "varargin");
    }
    if function.params.len() != args.len() {
        return no(c, "arity");
    }
    if handle
        .scope()
        .is_some_and(|s| s.downcast_ref::<HandleScope>().is_none())
    {
        return no(c, "scope");
    }
    let mut vars = BTreeMap::new();
    for (n, value) in captured {
        match value {
            Array::Numeric(m) if m.len() == 1 && !m.is_nd() => {
                vars.insert(n.clone(), E::Literal(Scalar::Double(m.data()[0])));
            }
            _ => return no(c, "capture"),
        }
    }
    let Some(base) = alloc(c, args.len() + 1) else {
        return no(c, "size");
    };
    for (i, p) in function.params.iter().enumerate() {
        if p != "~" {
            vars.insert(p.clone(), E::Local(base + i));
        }
    }
    let out = base + args.len();
    let mut cx = Cx {
        defined: vars.keys().cloned().collect(),
        vars,
        kind: Kind::Anonymous(handle.clone()),
    };
    let body = expr(c, &mut cx, &function.body, depth + 1)?;
    if let Some(limit) = c.engine.limits.evaluation_units {
        let mut so_far = 0usize;
        let args_peak = args
            .iter()
            .fold(0, |p, a| p.max(expr_inline_peak(a, &mut so_far)));
        let mut inner = so_far;
        let body_peak = expr_inline_peak(&body, &mut inner);
        if args_peak.max(inner).max(body_peak) > limit {
            c.volatile = true;
            return no(c, "eval-units");
        }
    }
    let block_depth = args
        .iter()
        .map(expr_block_depth)
        .max()
        .unwrap_or(0)
        .max(expr_block_depth(&body));
    Some(E::Inline(Box::new(Inline {
        args,
        base,
        count: out + 1 - base,
        body: vec![S::Set(out, body)],
        out,
        fixed_steps: Some(0),
        block_depth,
        is_anonymous: true,
        via_handle: true,
        eval_units: 0,
    })))
}

/// The private folder the code of the file at `path` sees.
fn private_folder(path: Option<&Path>) -> Option<PathBuf> {
    let folder = path?.parent()?;
    Some(if folder.file_name().is_some_and(|n| n == "private") {
        folder.to_path_buf()
    } else {
        folder.join("private")
    })
}
fn no_file(folder: Option<&Path>, name: &str) -> bool {
    folder.is_none_or(|f| {
        ["mr", "m"]
            .iter()
            .all(|ext| !f.join(format!("{name}.{ext}")).is_file())
    })
}

fn leaf(
    c: &mut Compiler<'_>,
    lookup: Lookup,
    name: &str,
    f: ResolvedFunction,
    args: Vec<E>,
    depth: usize,
) -> Option<E> {
    let via_handle = matches!(lookup, Lookup::Path);
    c.deps.push(Dep::Callee {
        lookup,
        name: name.into(),
        function: f.clone(),
    });
    let (program, definition, calls) = user_functions::slot_leaf(c.engine, &f);
    let folder = private_folder(program.path.as_deref());
    let Some(def) = definition else {
        return no(c, "not-plain");
    };
    if c.engine
        .debug
        .has_breakpoints_for(program.path.as_deref(), &def.name)
    {
        return no(c, "debugger");
    }
    if calls + 1 >= 32 {
        c.volatile = true;
        return no(c, "call-depth");
    }
    if def
        .inputs
        .last()
        .is_some_and(|n| n.as_deref() == Some("varargin"))
    {
        return no(c, "varargin");
    }
    if def.outputs.last().is_some_and(|n| n == "varargout") {
        return no(c, "varargout");
    }
    if def.outputs.len() != 1 {
        return no(c, "outputs");
    }
    if !def.arguments.is_empty() {
        return no(c, "arguments-block");
    }
    if def.inputs.len() != args.len() {
        return no(c, "arity");
    }
    let mut assigned = BTreeSet::new();
    assigned_names(&def.body, &mut assigned);
    let mut vars = BTreeMap::new();
    let mut defined = BTreeSet::new();
    let mut count = args.len();
    let Some(base) = alloc(c, 0) else {
        return no(c, "size");
    };
    for (i, p) in def.inputs.iter().enumerate() {
        if let Some(p) = p {
            vars.insert(p.clone(), E::Local(base + i));
            defined.insert(p.clone());
        }
    }
    for n in assigned.iter().chain(&def.outputs) {
        if !vars.contains_key(n) {
            vars.insert(n.clone(), E::Local(base + count));
            count += 1;
        }
    }
    if alloc(c, count).is_none() {
        return no(c, "size");
    }
    let output = def.outputs[0].clone();
    let E::Local(out) = vars[&output] else {
        return no(c, "outputs");
    };
    let mut cx = Cx {
        vars,
        defined,
        kind: Kind::Leaf(folder),
    };
    let body = statements(c, &mut cx, &def.body, depth + 1)?;
    if !cx.defined.contains(&output) {
        return no(c, "output-unset");
    }
    let eval_units = stmts_eval_units(&body);
    if let Some(limit) = c.engine.limits.evaluation_units
        && eval_units > limit
    {
        c.volatile = true;
        return no(c, "eval-units");
    }
    let fixed_steps = body
        .iter()
        .all(|s| matches!(s, S::Set(_, _)))
        .then_some(body.len());
    let block_depth = args
        .iter()
        .map(expr_block_depth)
        .max()
        .unwrap_or(0)
        .max(stmts_block_depth(&body));
    Some(E::Inline(Box::new(Inline {
        args,
        base,
        count,
        body,
        out,
        fixed_steps,
        block_depth,
        is_anonymous: false,
        via_handle,
        eval_units,
    })))
}

/// Maximum `statement_depth` levels any inlined call inside `e` needs above its
/// call site.
pub(super) fn expr_block_depth(e: &E) -> usize {
    match e {
        E::Literal(_) | E::Slot(_) | E::Local(_) | E::Size(..) => 0,
        E::Unary(_, x) | E::Not(x) => expr_block_depth(x),
        E::Binary(_, a, b) => expr_block_depth(a).max(expr_block_depth(b)),
        E::Load(_, args)
        | E::Builtin(_, args)
        | E::Randn(args)
        | E::FormattedLength { args, .. } => args.iter().map(expr_block_depth).max().unwrap_or(0),
        E::Inline(f) => f.block_depth,
    }
}

fn stmts_block_depth(body: &[S]) -> usize {
    if body.is_empty() {
        return 0;
    }
    let inner = body
        .iter()
        .map(|s| match s {
            S::Set(_, e) => expr_block_depth(e),
            S::If(branches, otherwise) => branches
                .iter()
                .map(|(cond, b)| expr_block_depth(cond).max(stmts_block_depth(b)))
                .max()
                .unwrap_or(0)
                .max(stmts_block_depth(otherwise)),
        })
        .max()
        .unwrap_or(0);
    1 + inner
}

/// Peak `evaluation_units` needed by any inlined call in `exprs` (0 if none).
pub(super) fn exprs_inline_eval_units<'a>(exprs: impl IntoIterator<Item = &'a E>) -> usize {
    let mut so_far = 0usize;
    let mut peak = 0usize;
    for e in exprs {
        peak = peak.max(expr_inline_peak(e, &mut so_far));
    }
    peak
}

/// Peak `evaluation_units` needed by any inlined call in `e` (0 if none).
pub(super) fn expr_inline_eval_units(e: &E) -> usize {
    exprs_inline_eval_units(std::iter::once(e))
}

fn expr_inline_peak(e: &E, so_far: &mut usize) -> usize {
    let peak = match e {
        E::Literal(_) | E::Slot(_) | E::Local(_) => 0,
        E::Size(..) => {
            // Dimension and possibly a scalar input. The result counts below.
            *so_far = so_far.saturating_add(2);
            0
        }
        E::Unary(_, x) | E::Not(x) => expr_inline_peak(x, so_far),
        E::Binary(_, a, b) => {
            let pa = expr_inline_peak(a, so_far);
            let pb = expr_inline_peak(b, so_far);
            pa.max(pb)
        }
        E::Load(_, args) | E::Builtin(_, args) | E::Randn(args) => args
            .iter()
            .fold(0, |p, a| p.max(expr_inline_peak(a, so_far))),
        E::FormattedLength { args, .. } => {
            let peak = args
                .iter()
                .fold(0, |p, a| p.max(expr_inline_peak(a, so_far)));
            // Reserve the text result before considering later inlined calls.
            *so_far = so_far.saturating_add(super::MAX_FORMAT_UNITS);
            peak
        }
        E::Inline(f) => {
            let args_peak = f
                .args
                .iter()
                .fold(0, |p, a| p.max(expr_inline_peak(a, so_far)));
            let callee_peak = if f.is_anonymous {
                let mut inner = *so_far;
                let mut body_peak = 0;
                if let [S::Set(_, body)] = f.body.as_slice() {
                    body_peak = expr_inline_peak(body, &mut inner);
                }
                inner.max(body_peak)
            } else {
                f.eval_units
            };
            // Restore the caller, then charge the handle output before eval
            // charges the call expression itself.
            *so_far = so_far.saturating_add(usize::from(f.via_handle));
            args_peak.max(callee_peak)
        }
    };
    *so_far = so_far.saturating_add(1);
    peak
}

fn stmts_eval_units(body: &[S]) -> usize {
    let expr_units = |e: &E| {
        let mut so_far = 0usize;
        let peak = expr_inline_peak(e, &mut so_far);
        so_far.max(peak)
    };
    body.iter()
        .map(|s| match s {
            S::Set(_, e) => expr_units(e),
            S::If(branches, otherwise) => branches
                .iter()
                .map(|(cond, b)| expr_units(cond).max(stmts_eval_units(b)))
                .max()
                .unwrap_or(0)
                .max(stmts_eval_units(otherwise)),
        })
        .max()
        .unwrap_or(0)
}

fn assigned_names(body: &[Statement], out: &mut BTreeSet<String>) {
    for s in body {
        match &s.kind {
            StatementKind::Evaluate(e) => out.extend(e.targets.iter().flatten().cloned()),
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for b in branches {
                    assigned_names(&b.body, out);
                }
                assigned_names(otherwise, out);
            }
            _ => (),
        }
    }
}

fn statements(
    c: &mut Compiler<'_>,
    cx: &mut Cx,
    body: &[Statement],
    depth: usize,
) -> Option<Vec<S>> {
    let mut out = Vec::with_capacity(body.len());
    for s in body {
        match &s.kind {
            StatementKind::Evaluate(e) => {
                if !e.quiet {
                    return no(c, "display");
                }
                if e.indexed_target.is_some()
                    || e.path_target.is_some()
                    || e.list_target.is_some()
                    || e.cell_content_target
                {
                    return no(c, "assign");
                }
                let [Some(n)] = e.targets.as_slice() else {
                    return no(c, "assign");
                };
                let value = expr(c, cx, &e.expr, depth)?;
                let Some(E::Local(k)) = cx.vars.get(n) else {
                    return no(c, "assign");
                };
                out.push(S::Set(*k, value));
                cx.defined.insert(n.clone());
            }
            StatementKind::If {
                branches,
                otherwise,
            } => {
                let before = cx.defined.clone();
                let mut after: Option<BTreeSet<String>> = None;
                let mut lowered = Vec::with_capacity(branches.len());
                let meet = |after: &mut Option<BTreeSet<String>>, now: &BTreeSet<String>| {
                    *after = Some(match after.take() {
                        Some(a) => a.intersection(now).cloned().collect(),
                        None => now.clone(),
                    });
                };
                for b in branches {
                    let condition = expr(c, cx, &b.condition, depth)?;
                    let body = statements(c, cx, &b.body, depth)?;
                    meet(&mut after, &cx.defined);
                    cx.defined = before.clone();
                    lowered.push((condition, body));
                }
                let other = statements(c, cx, otherwise, depth)?;
                meet(&mut after, &cx.defined);
                cx.defined = after.unwrap_or(before);
                out.push(S::If(lowered, other));
            }
            StatementKind::Declaration { persistent, .. } => {
                return no(c, if *persistent { "persistent" } else { "global" });
            }
            StatementKind::Function(_) => return no(c, "nested-fn"),
            _ => return no(c, "stmt"),
        }
    }
    Some(out)
}

fn constant(n: &str) -> Option<Scalar> {
    Some(match n {
        "true" => Scalar::Logical(true),
        "false" => Scalar::Logical(false),
        "pi" => Scalar::Double(std::f64::consts::PI),
        "eps" => Scalar::Double(f64::EPSILON),
        "Inf" | "inf" => Scalar::Double(f64::INFINITY),
        "NaN" | "nan" => Scalar::Double(crate::MATLAB_NAN),
        _ => return None,
    })
}

/// `name` (a builtin or constant) is no function where inlined code `cx`
/// resolves it; recorded as a dependency.
fn free(c: &mut Compiler<'_>, cx: &Cx, name: &str) -> bool {
    match &cx.kind {
        Kind::Anonymous(h) => {
            let lookup = Lookup::Handle(h.clone());
            let ok = matches!(resolve(c.engine, &lookup, name), Some(Ok(None)));
            if ok {
                c.deps.push(Dep::Free {
                    lookup,
                    name: name.into(),
                });
            }
            ok
        }
        Kind::Leaf(folder) => {
            let ok =
                user_functions::slot_unshadowed(c.engine, name) && no_file(folder.as_deref(), name);
            if ok {
                c.deps.push(Dep::Leaf {
                    folder: folder.clone(),
                    name: name.into(),
                });
            }
            ok
        }
    }
}

fn expr(c: &mut Compiler<'_>, cx: &mut Cx, e: &Expr, depth: usize) -> Option<E> {
    if depth >= 32 || c.engine.evaluation_depth + depth >= 128 {
        if depth < 32 {
            c.volatile = true;
        }
        return no(c, "expr-depth");
    }
    c.inline_depth = c.inline_depth.max(depth);
    Some(match e {
        Expr::Number(x) => E::Literal(Scalar::Double(*x)),
        Expr::Name(n) => {
            if let Some(v) = cx.vars.get(n) {
                if !cx.defined.contains(n) {
                    return no(c, &format!("unset:{n}"));
                }
                v.clone()
            } else if let Some(v) = constant(n) {
                if !free(c, cx, n) {
                    c.volatile = true;
                    return no(c, &format!("shadowed:{n}"));
                }
                E::Literal(v)
            } else {
                return no(c, &format!("name:{n}"));
            }
        }
        Expr::Unary(neg, x) => E::Unary(*neg, Box::new(expr(c, cx, x, depth + 1)?)),
        Expr::Not(x) => E::Not(Box::new(expr(c, cx, x, depth + 1)?)),
        Expr::Binary(op, a, b) if super::binary_supported(op) => E::Binary(
            op.clone(),
            Box::new(expr(c, cx, a, depth + 1)?),
            Box::new(expr(c, cx, b, depth + 1)?),
        ),
        Expr::Call(n, args) => {
            if cx.vars.contains_key(n) {
                return no(c, "index");
            }
            let mut values = Vec::with_capacity(args.len());
            for a in args {
                values.push(expr(c, cx, a, depth + 1)?);
            }
            match &cx.kind {
                Kind::Anonymous(h) => {
                    let lookup = Lookup::Handle(h.clone());
                    match resolve(c.engine, &lookup, n) {
                        Some(Ok(Some(f))) => return leaf(c, lookup, n, f, values, depth + 1),
                        Some(Ok(None)) => (),
                        _ => return no(c, "resolve"),
                    }
                }
                Kind::Leaf(_) => (),
            }
            let Some(builtin) = Builtin::named(n, values.len()) else {
                return no(c, &format!("call:{n}"));
            };
            if !free(c, cx, n) {
                c.volatile = true;
                return no(c, &format!("shadowed:{n}"));
            }
            E::Builtin(builtin, values)
        }
        _ => return no(c, "expr"),
    })
}

/// `name` as a call of code at `lookup` resolves it (None: the handle's
/// scope is not one the engine made).
fn resolve(
    engine: &mut Engine,
    lookup: &Lookup,
    name: &str,
) -> Option<crate::Result<Option<ResolvedFunction>>> {
    match lookup {
        Lookup::Path => Some(engine.ctx_path_function(name)),
        Lookup::Handle(h) => match h.scope() {
            None => Some(engine.resolve_function(name)),
            Some(scope) => {
                let scope = scope.downcast_ref::<HandleScope>()?;
                let caller = engine.ctx_enter_handle(scope);
                let found = engine.resolve_function(name);
                engine.ctx_leave_handle(caller);
                Some(found)
            }
        },
    }
}

/// The first dependency that no longer holds (its reason), or None.
/// `full`: on loop entry, also look for new files in the private folders
/// of inlined function files; after a `General` statement the resolver's
/// cached lookups decide, as for the plan's other constant names.
pub(super) fn changed(engine: &mut Engine, deps: &[Dep], full: bool) -> Option<String> {
    for d in deps {
        let holds = match d {
            Dep::Handle(n, h) => {
                !super::super::lang_more::slot_bound(engine, n)
                    && matches!(engine.container_variables.get(n), Some(Array::Handle(x)) if x.same_storage(h))
            }
            Dep::Cell(n, bits) => {
                !super::super::lang_more::slot_bound(engine, n)
                    && cell_bits(engine.container_variables.get(n)).as_ref() == Some(bits)
            }
            Dep::Callee {
                lookup,
                name,
                function,
            } => match resolve(engine, lookup, name) {
                Some(Ok(Some(now))) => {
                    let (was, was_def, _) = user_functions::slot_leaf(engine, function);
                    let (is, is_def, calls) = user_functions::slot_leaf(engine, &now);
                    Arc::ptr_eq(was, is)
                        && was_def.map(|d| d as *const _) == is_def.map(|d| d as *const _)
                        && calls + 1 < 32
                        && !engine.debug.has_breakpoints_for(
                            is.path.as_deref(),
                            is_def.map(|d| d.name.as_str()).unwrap_or(""),
                        )
                }
                _ => false,
            },
            Dep::Free { lookup, name } => matches!(resolve(engine, lookup, name), Some(Ok(None))),
            Dep::Leaf { folder, name } => {
                if full {
                    user_functions::slot_unshadowed(engine, name)
                        && no_file(folder.as_deref(), name)
                } else {
                    matches!(engine.resolve_function(name), Ok(None))
                }
            }
        };
        if !holds {
            return Some(format!("inline-dep:{}", d.name()));
        }
    }
    None
}
