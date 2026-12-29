//! Threaded `parfor` execution: bodies whose variables the classifier
//! (parfor_classify.rs) marks as loop, sliced, broadcast, temporary or reduction.
//!
//! A reduction variable is never read or written on a worker. The worker records
//! the other operand; the client replays the assignment in `k` order.
//!
//! Eligibility is intentionally narrow and conservative; any unsupported form
//! returns `Ok(false)` so the caller falls back to the serial `for` loop.

use super::{
    Engine, Execution, Value,
    control_flow::IterationValues,
    errors::RaisedError,
    parfor_calls::{self, Calls},
    parfor_classify::{
        ParforVars, ReductionOp, ReductionSide, SlicedInfo, VarKind, match_reduction,
    },
};
use crate::{
    Array, Matrix, Result,
    syntax::{Evaluation, Expr, PathStep, Statement, StatementKind, Token},
};
use rayon::prelude::*;
use std::{
    any::Any,
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Instant,
};

/// Minimum mean time of a pilot iteration, in seconds, to consider threads.
const MIN_ITERATION: f64 = 50e-6;
const PARFOR_PILOT_ITERS: usize = 32;
/// A first iteration at least this long ends the pilot at once (heavy body).
const PARFOR_HEAVY_FIRST_US: u64 = 1000;
/// Below this time a first iteration may be long only because it was the
/// first, so a loop with many iterations measures one more.
const COLD_FIRST_US: u64 = 10_000;
/// The pilot, and the serial iterations timed after it, stop near this time.
const MEASURE_US: u64 = 2000;
/// A heavy iteration is timed serially only in a loop with this many left.
const PROBE_HEAVY_ITERS: usize = 64;
/// Serial iterations timed again after threads that seem slower than the loop.
const RECHECK_ITERS: usize = 8;
/// Threads must beat the serial loop by this factor and this many seconds.
const MIN_SPEEDUP: f64 = 1.2;
const MIN_GAIN: f64 = 500e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParforPath {
    Ineligible,
    PilotOnly,
    SerialCutoff,
    SingleThreadSeeded,
    Threaded,
    SerialFallbackNonScalar,
    /// Serial loop used the compiled slot path. Every temporary's first use is
    /// an unconditional whole assignment, so per-iteration clearing is skipped.
    SerialSlot,
}

thread_local! {
    static LAST_PATH: Cell<Option<ParforPath>> = const { Cell::new(None) };
    static MAX_RETAINED_RESULTS: Cell<usize> = const { Cell::new(0) };
    /// Largest summed retained bytes of one window's record values.
    static MAX_RETAINED_RECORD_BYTES: Cell<usize> = const { Cell::new(0) };
    /// Set around `execute_for` when a serial parfor may record `SerialSlot`.
    static SERIAL_SLOT_NOTE: Cell<bool> = const { Cell::new(false) };
    /// Test hook: worker iteration index that panics. Copied onto `Plan`.
    static PANIC_AT: Cell<Option<usize>> = const { Cell::new(None) };
    /// Test hook: override the pilot/serial-cutoff timing decision.
    static CUTOFF_OVERRIDE: Cell<Option<ParforCutoffOverride>> = const { Cell::new(None) };
    #[cfg(test)]
    static MATERIALIZED: Cell<bool> = const { Cell::new(false) };
}

/// Test-only override for the `parfor` pilot and serial-cutoff timing decision.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParforCutoffOverride {
    /// Bypass the serial cutoff (select `Threaded` when >1 worker, else `SingleThreadSeeded`)
    /// and stop the pilot after iteration 0.
    Threaded,
    /// Force the post-pilot cutoff onto the serial cutoff path.
    Serial,
}

/// Scoped RAII guard that restores the previous cutoff override on drop.
#[doc(hidden)]
pub struct ParforCutoffGuard {
    prev: Option<ParforCutoffOverride>,
}

impl Drop for ParforCutoffGuard {
    fn drop(&mut self) {
        CUTOFF_OVERRIDE.with(|slot| slot.set(self.prev));
    }
}

/// Override the `parfor` pilot/serial-cutoff timing decision on the current thread
/// for the lifetime of the returned guard. Never reads environment variables.
#[doc(hidden)]
pub fn parfor_test_cutoff_override(mode: ParforCutoffOverride) -> ParforCutoffGuard {
    let prev = CUTOFF_OVERRIDE.with(|slot| slot.replace(Some(mode)));
    ParforCutoffGuard { prev }
}

/// Iterations that started while the panic hook was armed. Bit `i` is iteration `i`.
static STARTED: AtomicU64 = AtomicU64::new(0);

/// Arm a panic at worker iteration `iter_idx` (0-based), or clear the hook.
/// The next `parfor` that reaches the threaded plan consumes it.
#[doc(hidden)]
pub fn parfor_test_panic_at(iter_idx: Option<usize>) {
    STARTED.store(0, Ordering::Relaxed);
    PANIC_AT.with(|slot| slot.set(iter_idx));
}

/// Bit mask of iterations that started during the armed panic hook.
#[doc(hidden)]
pub fn parfor_test_started_mask() -> u64 {
    STARTED.load(Ordering::Relaxed)
}

#[doc(hidden)]
pub fn reset_parfor_test_stats() {
    LAST_PATH.with(|p| p.set(None));
    MAX_RETAINED_RESULTS.with(|m| m.set(0));
    MAX_RETAINED_RECORD_BYTES.with(|m| m.set(0));
    SERIAL_SLOT_NOTE.with(|c| c.set(false));
}

#[doc(hidden)]
pub fn parfor_last_path() -> Option<ParforPath> {
    LAST_PATH.with(|p| p.get())
}

#[doc(hidden)]
pub fn parfor_max_retained_results() -> usize {
    MAX_RETAINED_RESULTS.with(|m| m.get())
}

/// Largest summed retained bytes of the record values held for one window
/// (the pilot or one later window).
#[doc(hidden)]
pub fn parfor_max_retained_record_bytes() -> usize {
    MAX_RETAINED_RECORD_BYTES.with(|m| m.get())
}

fn record_path(path: ParforPath) {
    LAST_PATH.with(|p| p.set(Some(path)));
}

/// Arm `SerialSlot` for the next `execute_for` that actually runs the slot loop.
/// Dropped (or [`disarm_serial_slot_note`]) clears the arm so a nested `for` cannot
/// record the path.
pub(super) struct SerialSlotNote;

impl SerialSlotNote {
    pub(super) fn arm() -> Self {
        SERIAL_SLOT_NOTE.with(|c| c.set(true));
        Self
    }
}

impl Drop for SerialSlotNote {
    fn drop(&mut self) {
        disarm_serial_slot_note();
    }
}

pub(super) fn disarm_serial_slot_note() {
    SERIAL_SLOT_NOTE.with(|c| c.set(false));
}

/// Record `SerialSlot` if [`SerialSlotNote::arm`] is active. Plain `for` is not armed.
pub(super) fn commit_serial_slot_note() {
    if SERIAL_SLOT_NOTE.with(|c| c.replace(false)) {
        record_path(ParforPath::SerialSlot);
    }
}

fn record_retained(count: usize) {
    MAX_RETAINED_RESULTS.with(|m| m.set(m.get().max(count)));
}

fn record_record_bytes(bytes: usize) {
    MAX_RETAINED_RECORD_BYTES.with(|m| m.set(m.get().max(bytes)));
}

/// Pure numerical / array builtins allowed inside a threaded `parfor` body.
/// None of these touch UI, graphics, handles, I/O, eval, or thread-local hooks.
pub(super) fn is_allowed_builtin(name: &str) -> bool {
    matches!(
        name,
        // Core linear algebra & matrix ops
        "eig" | "abs" | "max" | "min" | "sum" | "prod" | "mean" | "sqrt" | "exp" | "log"
            | "sin" | "cos" | "norm" | "det" | "inv" | "svd" | "rand" | "randn" | "zeros"
            | "ones" | "numel" | "size" | "mtimes"
            // Additional pure linear algebra & array ops
            | "eye" | "diag" | "trace" | "rank" | "cond" | "chol" | "qr" | "lu" | "pinv"
            | "transpose" | "ctranspose" | "reshape" | "repmat" | "length" | "ndims"
            | "isempty" | "isnan" | "isinf" | "isfinite" | "isreal" | "linspace" | "logspace"
            | "colon" | "randi" | "struct" | "cell"
            // Reductions & basic stats
            | "median" | "std" | "var" | "any" | "all" | "cumsum" | "cumprod" | "diff" | "sort"
            // Elementwise math & operator functions
            | "tan" | "asin" | "acos" | "atan" | "atan2" | "sinh" | "cosh" | "tanh" | "sign"
            | "floor" | "ceil" | "round" | "fix" | "mod" | "rem" | "real" | "imag" | "conj"
            | "angle" | "hypot" | "expm1" | "log2" | "log10" | "log1p" | "power" | "plus"
            | "minus" | "times" | "rdivide" | "ldivide" | "mldivide" | "mrdivide" | "mpower"
            | "uminus" | "uplus"
            // Products, integrals, interpolation and transforms
            | "dot" | "cross" | "kron" | "trapz" | "cumtrapz" | "polyval" | "interp1"
            | "fft" | "ifft" | "conv" | "filter" | "nthroot" | "gcd" | "lcm" | "factorial"
            // Searching, reordering and class tests
            | "find" | "nnz" | "cummax" | "cummin" | "fliplr" | "flipud" | "tril" | "triu"
            | "circshift" | "isscalar" | "isvector" | "isrow" | "iscolumn" | "isnumeric"
            | "islogical" | "ischar" | "iscell" | "isstruct" | "isfield" | "strcmp" | "strcmpi"
            | "double" | "single" | "logical"
            // Numeric constants
            | "pi" | "eps" | "inf" | "Inf" | "nan" | "NaN" | "true" | "false" | "i" | "j"
    )
}

pub(super) fn is_allowed_side_effect_call(name: &str, args: &[Expr]) -> bool {
    matches!(name, "disp" | "error")
        || (name == "fprintf"
            && args
                .first()
                .is_some_and(|a| matches!(a, Expr::String(_) | Expr::DoubleQuoted(_))))
}

/// Zero-argument constants and generators allowed as bare `Expr::Name`.
pub(super) fn is_allowed_bare_builtin(name: &str) -> bool {
    matches!(
        name,
        "pi" | "eps"
            | "inf"
            | "Inf"
            | "nan"
            | "NaN"
            | "true"
            | "false"
            | "i"
            | "j"
            | "rand"
            | "randn"
            | "zeros"
            | "ones"
            | "eye"
    )
}

fn positive_int(v: f64) -> Option<usize> {
    if !v.is_finite() || v < 1.0 || v.fract() != 0.0 || v > usize::MAX as f64 {
        return None;
    }
    let k = v as usize;
    if k as f64 == v && k >= 1 {
        Some(k)
    } else {
        None
    }
}

enum LoopValues<'a> {
    Range { start: f64, step: f64, count: usize },
    Slice(&'a [f64]),
}

impl LoopValues<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Range { count, .. } => *count,
            Self::Slice(data) => data.len(),
        }
    }

    fn k_at(&self, idx: usize) -> usize {
        match self {
            Self::Range { start, step, .. } => (start + step * idx as f64) as usize,
            Self::Slice(data) => data[idx] as usize,
        }
    }
}

/// Validate positive-integer loop values from a real row vector or numeric range
/// without allocating a full `ks` vector. Returns `(loop_values, max_k)` or `None`.
fn validate_loop_values(values: &IterationValues) -> Option<(LoopValues<'_>, usize)> {
    #[cfg(test)]
    MATERIALIZED.with(|flag| flag.set(true));
    match values {
        IterationValues::Range {
            start,
            step,
            count,
            character: false,
        } => {
            if *count == 0 {
                return None;
            }
            let first = positive_int(*start)?;
            if *count == 1 {
                return Some((
                    LoopValues::Range {
                        start: *start,
                        step: *step,
                        count: 1,
                    },
                    first,
                ));
            }
            if !step.is_finite() || step.fract() != 0.0 {
                return None;
            }
            let last_val = start + step * (*count - 1) as f64;
            let last = positive_int(last_val)?;
            let max_k = first.max(last);
            // Ensure every intermediate value is exactly representable in f64.
            if max_k > (1u64 << 53) as usize {
                return None;
            }
            Some((
                LoopValues::Range {
                    start: *start,
                    step: *step,
                    count: *count,
                },
                max_k,
            ))
        }
        IterationValues::Array(Array::Numeric(m)) => {
            if m.is_nd() || m.rows() != 1 || m.cols() == 0 {
                return None;
            }
            let mut max_k = 0usize;
            for &v in m.data() {
                max_k = max_k.max(positive_int(v)?);
            }
            Some((LoopValues::Slice(m.data()), max_k))
        }
        _ => None,
    }
}

/// One `ParFor` body, checked against the classifier's variable kinds.
struct Plan<'a> {
    loop_name: &'a str,
    body: &'a [Statement],
    /// Temporaries: cleared at the start of every iteration, never written back.
    temps: &'a [String],
    /// Sliced output names, in slot order.
    outputs: Vec<String>,
    /// Reduction variables. Workers record the other operand and do not touch these.
    reductions: Vec<String>,
    /// The body calls user functions. A failing iteration then runs again
    /// serially, so the error names the functions as the serial loop does.
    calls: bool,
    at: usize,
    /// When set, this worker iteration panics (test hook). `None` in production.
    panic_at: Option<usize>,
}

/// Shape and class of a sliced output before the loop, for the extent check.
type Signature = (std::mem::Discriminant<Array>, &'static str, Vec<usize>);

fn signature(array: &Array) -> Signature {
    (
        std::mem::discriminant(array),
        array.class(),
        array.dims().into_owned(),
    )
}

/// Workspace values a threaded worker may read (no objects, handles, tables
/// or graphics: reading those can run user code or shared state). A struct
/// must be plain down to its last field.
fn readable_array(engine: &Engine, array: &Array) -> bool {
    match array {
        Array::Numeric(_)
        | Array::Logical(_)
        | Array::Complex(_)
        | Array::Character(_)
        | Array::Str(_)
        | Array::Cell(_)
        | Array::Typed(_) => true,
        Array::Struct(_) => plain_struct(engine, array),
        _ => false,
    }
}

fn plain_struct(engine: &Engine, array: &Array) -> bool {
    let plain = |child: &Array| match child {
        Array::Cell(cell) => (0..cell.len()).all(|i| {
            cell.get_linear(i)
                .is_ok_and(|c| !matches!(c.as_ref(), Array::Cell(_)) && readable_array(engine, c))
        }),
        child => readable_array(engine, child),
    };
    matches!(array, Array::Struct(structure)
        if super::classdef::object_class(array).is_none()
            && super::lang_more::lng_class(array) == "struct"
            && super::objects::save_object_class(engine, array).is_none()
            && (0..structure.slot_count())
                .all(|i| structure.slot(i).is_ok_and(|child| plain(child))))
}

/// Whether a function handle is reachable inside `array` (cells scanned
/// deeply, including structs nested in cells). The body cannot create a handle
/// itself (`@f`, anonymous functions and `f(..)(..)` are rejected), so when no
/// input holds one, every call through a temporary or a field is indexing.
fn holds_handle(array: &Array) -> bool {
    match array {
        Array::Handle(_) => true,
        Array::Cell(cell) => {
            (0..cell.len()).any(|i| cell.get_linear(i).is_ok_and(|child| holds_handle(child)))
        }
        Array::Struct(structure) => (0..structure.slot_count())
            .any(|i| structure.slot(i).is_ok_and(|child| holds_handle(child))),
        _ => false,
    }
}

fn sliced_output_array(array: &Array, brace: bool) -> bool {
    if brace {
        return matches!(array, Array::Cell(_));
    }
    matches!(
        array,
        Array::Numeric(_)
            | Array::Logical(_)
            | Array::Complex(_)
            | Array::Character(_)
            | Array::Cell(_)
            | Array::Typed(_)
    )
}

/// Static check of a `parfor` body for the threaded path (piece 2a).
struct Eligibility<'a> {
    engine: &'a mut Engine,
    vars: &'a ParforVars,
    loop_name: &'a str,
    calls: Calls,
}

impl parfor_calls::Names for Eligibility<'_> {
    fn value(&self, name: &str) -> bool {
        self.value_name(name)
    }

    fn function(&mut self, name: &str, args: Option<&[Expr]>) -> bool {
        let builtin = match args {
            None => is_allowed_bare_builtin(name),
            Some(args) => is_allowed_builtin(name) || is_allowed_side_effect_call(name, args),
        };
        if builtin && self.unshadowed_builtin(name) {
            return true;
        }
        !self.engine.contains_array(name)
            && matches!(self.kind(name), None | Some(VarKind::Broadcast))
            && self.calls.allowed(self.engine, name)
    }
}

impl Eligibility<'_> {
    fn kind(&self, name: &str) -> Option<&VarKind> {
        self.vars.vars.get(name)
    }

    fn unshadowed_builtin(&mut self, name: &str) -> bool {
        !self.engine.contains_array(name)
            && !matches!(
                self.kind(name),
                Some(VarKind::Temporary | VarKind::Sliced(_))
            )
            && matches!(self.engine.resolve_function(name), Ok(None))
    }

    /// A name that denotes a value inside the body (not a function).
    fn value_name(&self, name: &str) -> bool {
        name == self.loop_name
            || match self.kind(name) {
                Some(VarKind::Temporary | VarKind::Sliced(_) | VarKind::Loop) => true,
                Some(VarKind::Broadcast) => self.engine.contains_array(name),
                _ => false,
            }
    }

    fn expr(&mut self, expr: &Expr) -> bool {
        parfor_calls::expr_allowed(self, expr)
    }

    fn statements(&mut self, statements: &[Statement]) -> bool {
        statements.iter().all(|s| self.statement(s))
    }

    fn statement(&mut self, statement: &Statement) -> bool {
        match &statement.kind {
            StatementKind::Evaluate(e) => {
                if e.list_target.is_some() {
                    return false;
                }
                // The reduced name is not a worker value. Check only operand `e`.
                if let Some(rhs) = reduction_operand(self.vars, e) {
                    return e.quiet && self.expr(rhs);
                }
                if !self.expr(&e.expr) {
                    return false;
                }
                if let Some((target, args)) = &e.indexed_target {
                    if !e.quiet {
                        return false;
                    }
                    match self.kind(target) {
                        Some(VarKind::Temporary) => (),
                        // Indexed deletion `r(k) = []` shrinks the output.
                        Some(VarKind::Sliced(info))
                            if info.output
                                && !matches!(&e.expr, Expr::Matrix(rows) if rows.is_empty()) => {}
                        _ => return false,
                    }
                    return parfor_calls::all_allowed(self, args);
                }
                if let Some((root, steps)) = &e.path_target {
                    if !e.quiet || !matches!(self.kind(root), Some(VarKind::Temporary)) {
                        return false;
                    }
                    return parfor_calls::steps_allowed(self, steps);
                }
                if e.targets.is_empty() {
                    return matches!(&e.expr, Expr::Call(name, args) if is_allowed_side_effect_call(name, args));
                }
                e.targets.iter().all(|t| {
                    t.as_ref()
                        .is_none_or(|n| matches!(self.kind(n), Some(VarKind::Temporary)))
                })
            }
            StatementKind::If {
                branches,
                otherwise,
            } => {
                branches
                    .iter()
                    .all(|b| self.expr(&b.condition) && self.statements(&b.body))
                    && self.statements(otherwise)
            }
            StatementKind::For { name, values, body } => {
                matches!(self.kind(name), Some(VarKind::Temporary))
                    && self.expr(values)
                    && self.statements(body)
            }
            _ => false,
        }
    }
}

/// The other operand of a whole assignment to a reduction variable, when this
/// statement is one. `None` if the statement is not that shape.
fn reduction_operand<'a>(vars: &ParforVars, eval: &'a Evaluation) -> Option<&'a Expr> {
    if eval.indexed_target.is_some() || eval.path_target.is_some() || eval.targets.len() != 1 {
        return None;
    }
    let target = eval.targets.first().and_then(|name| name.as_deref())?;
    if !matches!(vars.vars.get(target), Some(VarKind::Reduction(_))) {
        return None;
    }
    match_reduction(target, &eval.expr).map(|(_, _, rhs)| rhs)
}

/// Checks the variable kinds and statements of a body for the threaded path.
/// Returns the sliced outputs with their pre-loop signatures and whether the
/// body calls user functions, or `None`.
#[allow(clippy::type_complexity)]
fn eligible_outputs(
    engine: &mut Engine,
    loop_name: &str,
    body: &[Statement],
    vars: &ParforVars,
) -> Option<(Vec<(String, Signature, SlicedInfo)>, bool)> {
    if body.is_empty() {
        return None;
    }
    let mut outputs = Vec::new();
    for (name, kind) in &vars.vars {
        match kind {
            VarKind::Loop => (),
            // Workers never read or write a reduction variable. Replay folds it.
            VarKind::Reduction(_) => (),
            VarKind::Temporary => {
                // A temporary read while undefined would resolve as a function:
                // allow only names that are not user functions or impure builtins.
                if parfor_calls::names_other_function(engine, name) {
                    return None;
                }
            }
            VarKind::Broadcast => {
                if let Some(array) = engine.array(name)
                    && (!readable_array(engine, &array) || holds_handle(&array))
                {
                    return None;
                }
            }
            VarKind::Sliced(info) => {
                // Sliced outputs must exist before the loop (growth stays serial).
                let array = engine.array(name)?;
                if info.output {
                    if !sliced_output_array(&array, info.brace) {
                        return None;
                    }
                    outputs.push((name.clone(), signature(&array), info.clone()));
                } else if !readable_array(engine, &array) || holds_handle(&array) {
                    return None;
                }
            }
        }
    }
    let mut check = Eligibility {
        engine,
        vars,
        loop_name,
        calls: Calls::default(),
    };
    if !check.statements(body) {
        return None;
    }
    let calls = check.calls.any();
    // A sliced output that the body also reads would need the worker's copy.
    // This piece keeps those bodies on the serial path.
    if outputs
        .iter()
        .any(|(name, _, _)| body_reads_name(body, name))
    {
        return None;
    }
    Some((outputs, calls))
}

/// Whether `name` is read in a right-hand side, condition, subscript or
/// nested-`for` value. The indexed-assignment target itself is a write.
fn body_reads_name(body: &[Statement], name: &str) -> bool {
    body.iter()
        .any(|statement| statement_reads_name(statement, name))
}

fn statement_reads_name(statement: &Statement, name: &str) -> bool {
    match &statement.kind {
        StatementKind::Evaluate(e) => {
            expr_reads_name(&e.expr, name)
                || e.indexed_target
                    .as_ref()
                    .is_some_and(|(_, args)| args.iter().any(|a| expr_reads_name(a, name)))
                || e.path_target.as_ref().is_some_and(|(_, steps)| {
                    steps.iter().any(|step| match step {
                        PathStep::Paren(args) | PathStep::Brace(args) => {
                            args.iter().any(|a| expr_reads_name(a, name))
                        }
                        PathStep::Field(_) => false,
                        PathStep::Dynamic(field) => expr_reads_name(field, name),
                    })
                })
        }
        StatementKind::If {
            branches,
            otherwise,
        } => {
            branches.iter().any(|branch| {
                expr_reads_name(&branch.condition, name) || body_reads_name(&branch.body, name)
            }) || body_reads_name(otherwise, name)
        }
        StatementKind::For { values, body, .. } => {
            expr_reads_name(values, name) || body_reads_name(body, name)
        }
        _ => false,
    }
}

fn expr_reads_name(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Name(n) => n == name,
        Expr::Call(n, args) | Expr::CellContents(n, args) => {
            n == name || args.iter().any(|a| expr_reads_name(a, name))
        }
        Expr::Unary(_, inner)
        | Expr::Not(inner)
        | Expr::Transpose(inner)
        | Expr::NonConjugateTranspose(inner)
        | Expr::Field(inner, _) => expr_reads_name(inner, name),
        Expr::Binary(_, lhs, rhs) | Expr::DynamicField(lhs, rhs) => {
            expr_reads_name(lhs, name) || expr_reads_name(rhs, name)
        }
        Expr::Range(start, step, stop) => {
            expr_reads_name(start, name)
                || step.as_deref().is_some_and(|s| expr_reads_name(s, name))
                || expr_reads_name(stop, name)
        }
        Expr::Matrix(rows) | Expr::CellLiteral(rows) => rows
            .iter()
            .any(|row| row.iter().any(|item| expr_reads_name(item, name))),
        Expr::Index(base, args) | Expr::Brace(base, args) | Expr::Apply(base, args) => {
            expr_reads_name(base, name) || args.iter().any(|a| expr_reads_name(a, name))
        }
        Expr::Anonymous(anon) => expr_reads_name(&anon.body, name),
        _ => false,
    }
}

/// The extent of the loop subscript of a sliced output, when it is exactly `k`.
fn loop_extent(info: &SlicedInfo, dims: &[usize], loop_name: &str) -> Option<usize> {
    if info.subscripts.get(info.loop_pos).map(String::as_str) != Some(loop_name) {
        return None;
    }
    let n = info.subscripts.len();
    if n == 1 {
        return Some(dims.iter().product());
    }
    if info.loop_pos + 1 < n {
        return Some(dims.get(info.loop_pos).copied().unwrap_or(1));
    }
    Some(dims.iter().skip(info.loop_pos).product())
}

/// Marker error: a sliced write cannot be replayed exactly; run serially from here.
const FALLBACK: &str = "\u{1}parfor-serial-fallback";
/// Hidden client variable that carries one recorded value during replay.
const SLICE_VALUE: &str = "\u{1}parfor_slice_value";

/// One recorded sliced write or reduction operand inside a worker iteration.
/// `retained` is the value's own retained bytes (not a workspace parent).
#[derive(Clone)]
enum Record {
    Slice {
        slot: usize,
        args: Vec<Expr>,
        brace: bool,
        value: Value,
        retained: usize,
    },
    /// `value` is operand `e` only. The client replays `X` with this value.
    Reduction {
        var: String,
        op: ReductionOp,
        side: ReductionSide,
        value: Value,
        retained: usize,
    },
}

fn recorded_bytes(record: &Record) -> usize {
    match record {
        Record::Slice { retained, .. } | Record::Reduction { retained, .. } => *retained,
    }
}

/// Records sliced-output writes and reduction operands on a threaded worker
/// (set only on worker clones).
#[derive(Clone)]
pub(super) struct Recorder {
    loop_name: String,
    k: f64,
    temps: Vec<String>,
    outputs: Vec<String>,
    /// Reduction variable names. Workers do not read or write these.
    reductions: Vec<String>,
    records: Vec<Record>,
}

impl Recorder {
    /// `body` assigns a name whose writes are recorded.
    pub(super) fn records_in(&self, body: &[Statement]) -> bool {
        writes_any(body, self.outputs.iter().chain(&self.reductions))
    }
}

fn writes_any<'a>(body: &[Statement], mut names: impl Iterator<Item = &'a String>) -> bool {
    let mut written = std::collections::BTreeSet::new();
    super::slot_loops::written(body, &mut written);
    names.any(|name| written.contains(name))
}

/// An inner loop of the body writes a sliced output or a reduction. A worker
/// records each of those writes, which costs far more than the write itself.
fn records_in_inner_loop(plan: &Plan<'_>, body: &[Statement]) -> bool {
    body.iter().any(|statement| match &statement.kind {
        StatementKind::For { body, .. } => {
            writes_any(body, plan.outputs.iter().chain(&plan.reductions))
        }
        StatementKind::If {
            branches,
            otherwise,
        } => {
            branches
                .iter()
                .any(|branch| records_in_inner_loop(plan, &branch.body))
                || records_in_inner_loop(plan, otherwise)
        }
        _ => false,
    })
}

/// A quiet indexed assignment to a sliced output: evaluate the right side,
/// record `(slot, subscripts, brace, value)`, and tell the caller to skip the
/// write. The client replays it with the normal assignment.
pub(super) fn record_sliced_assignment(
    engine: &mut Engine,
    e: &Evaluation,
    out: &mut Execution,
) -> Result<bool> {
    if !e.quiet || e.list_target.is_some() {
        return Ok(false);
    }
    let Some((target, args)) = &e.indexed_target else {
        return Ok(false);
    };
    let Some(mut recorder) = engine.parfor_record.take() else {
        return Ok(false);
    };
    let Some(slot) = recorder.outputs.iter().position(|n| n == target) else {
        engine.parfor_record = Some(recorder);
        return Ok(false);
    };
    let result = (|| -> Result<()> {
        let value = engine.eval(&e.expr, None, out)?;
        let value = own_record_value(engine, value)?;
        let mut exact = true;
        let args: Vec<Expr> = args
            .iter()
            .map(|arg| substitute(engine, &recorder, arg, &mut exact))
            .collect();
        if !exact {
            return Err(FALLBACK.into());
        }
        let retained = value_retained_bytes(&value);
        recorder.records.push(Record::Slice {
            slot,
            args,
            brace: e.cell_content_target,
            value,
            retained,
        });
        Ok(())
    })();
    engine.parfor_record = Some(recorder);
    result?;
    Ok(true)
}

/// A quiet whole assignment to a reduction variable: evaluate only the other
/// operand, record it, and skip the assignment. Statements inside `if` / `for`
/// reach this hook only when that iteration executes them.
pub(super) fn record_reduction(
    engine: &mut Engine,
    e: &Evaluation,
    out: &mut Execution,
) -> Result<bool> {
    if !e.quiet || e.list_target.is_some() || e.indexed_target.is_some() || e.path_target.is_some()
    {
        return Ok(false);
    }
    let [Some(target)] = e.targets.as_slice() else {
        return Ok(false);
    };
    let Some(mut recorder) = engine.parfor_record.take() else {
        return Ok(false);
    };
    if !recorder.reductions.iter().any(|name| name == target) {
        engine.parfor_record = Some(recorder);
        return Ok(false);
    }
    let result = (|| -> Result<()> {
        let Some((op, side, rhs)) = match_reduction(target, &e.expr) else {
            return Err(FALLBACK.into());
        };
        let value = engine.eval(rhs, None, out)?;
        let value = own_record_value(engine, value)?;
        let retained = value_retained_bytes(&value);
        recorder.records.push(Record::Reduction {
            var: target.clone(),
            op,
            side,
            value,
            retained,
        });
        Ok(())
    })();
    engine.parfor_record = Some(recorder);
    result?;
    Ok(true)
}

/// The recorded value owns its bytes. A slice that still shares a workspace
/// allocation (or a coordinate proof that pins one) is copied down to its
/// own elements first.
fn own_record_value(engine: &Engine, value: Value) -> Result<Value> {
    let array = engine.assigned_array(value)?;
    let array = own_array(array, &engine.cancel)?;
    Ok(match array {
        Array::Numeric(m) => Value::Matrix(m),
        Array::Logical(m) => Value::Logical(m),
        Array::Complex(m) => Value::Complex(m),
        other => Value::Container(other),
    })
}

fn value_retained_bytes(value: &Value) -> usize {
    match value {
        Value::Matrix(m) => m.retained_bytes(),
        Value::Logical(m) => m.len(),
        Value::Complex(m) => m.bytes(),
        Value::Container(array) => array.retained_bytes(),
        Value::Text(text) | Value::QuotedString(text) => text.len(),
        Value::Void => 0,
    }
}

fn own_array(array: Array, cancel: &AtomicBool) -> Result<Array> {
    match array {
        Array::Numeric(m) => Ok(Array::Numeric(own_matrix(m)?)),
        Array::Logical(m) => Ok(Array::Logical(own_logical(m)?)),
        Array::Complex(m) => Ok(Array::Complex(own_complex(m, cancel)?)),
        Array::Typed(typed) => Ok(Array::Typed(own_typed(typed, cancel)?)),
        Array::Character(row) => Ok(Array::Character(own_char(row, cancel)?)),
        Array::Str(text) => Ok(Array::Str(own_string(text)?)),
        Array::Cell(cell) => Ok(Array::Cell(own_cell(cell, cancel)?)),
        Array::Struct(structure) => Ok(Array::Struct(own_struct(structure, cancel)?)),
        other => Ok(other),
    }
}

fn own_matrix(mut matrix: crate::Matrix) -> Result<crate::Matrix> {
    if matrix.has_coordinate_proof() {
        matrix = matrix.without_coordinate_proof();
    }
    if Arc::strong_count(&matrix.storage) == 1 {
        return Ok(matrix);
    }
    let dims = matrix.dims().into_owned();
    let mut owned = crate::Matrix::from_column_slice(matrix.rows(), matrix.cols(), matrix.data())?;
    if dims.len() > 2 {
        owned = owned.with_dims(&dims)?;
    }
    Ok(owned)
}

fn own_logical(matrix: crate::LogicalMatrix) -> Result<crate::LogicalMatrix> {
    if Arc::strong_count(&matrix.data) == 1 {
        return Ok(matrix);
    }
    let dims = matrix.dims().into_owned();
    let mut owned = crate::LogicalMatrix::from_canonical_vec(
        matrix.rows(),
        matrix.cols(),
        matrix.data().to_vec(),
    )?;
    if dims.len() > 2 {
        owned = owned.with_dims(&dims)?;
    }
    Ok(owned)
}

fn own_complex(matrix: crate::ComplexMatrix, cancel: &AtomicBool) -> Result<crate::ComplexMatrix> {
    let single = matrix.is_single();
    if Arc::strong_count(&matrix.storage) == 1 {
        return Ok(matrix);
    }
    let dims = matrix.dims().into_owned();
    let mut owned = crate::ComplexMatrix::from_column_slice(
        matrix.rows(),
        matrix.cols(),
        matrix.data(),
        cancel,
    )?
    .with_single_class(single);
    if dims.len() > 2 {
        owned = owned.with_dims(&dims)?;
    }
    Ok(owned)
}

fn typed_shared(data: &crate::typed_array::TypedData) -> bool {
    match data {
        crate::typed_array::TypedData::Int8(data) => Arc::strong_count(data) > 1,
        crate::typed_array::TypedData::Uint8(data) => Arc::strong_count(data) > 1,
        crate::typed_array::TypedData::Int16(data) => Arc::strong_count(data) > 1,
        crate::typed_array::TypedData::Uint16(data) => Arc::strong_count(data) > 1,
        crate::typed_array::TypedData::Int32(data) => Arc::strong_count(data) > 1,
        crate::typed_array::TypedData::Uint32(data) => Arc::strong_count(data) > 1,
        crate::typed_array::TypedData::Int64(data) => Arc::strong_count(data) > 1,
        crate::typed_array::TypedData::Uint64(data) => Arc::strong_count(data) > 1,
        crate::typed_array::TypedData::Single(data) => Arc::strong_count(data) > 1,
    }
}

fn own_typed(typed: crate::TypedArray, cancel: &AtomicBool) -> Result<crate::TypedArray> {
    if !typed_shared(typed.data()) {
        return Ok(typed);
    }
    let dims = typed.dims().into_owned();
    let positions: Vec<usize> = (0..typed.len()).collect();
    let mut owned = typed.select_with_cancel(typed.rows(), typed.cols(), &positions, cancel)?;
    if dims.len() > 2 {
        owned = owned.with_dims(&dims)?;
    }
    Ok(owned)
}

fn own_char(row: crate::CharacterRow, cancel: &AtomicBool) -> Result<crate::CharacterRow> {
    let dims = row.dims().into_owned();
    let mut owned = crate::CharacterRow::from_column_major(
        row.rows(),
        row.cols(),
        row.units().to_vec(),
        cancel,
    )?;
    if dims.len() > 2 {
        owned = owned.with_dims(&dims)?;
    }
    Ok(owned)
}

fn own_string(text: crate::StringArray) -> Result<crate::StringArray> {
    let data = text
        .data()
        .iter()
        .map(|item| item.as_ref().map(|s| Arc::<str>::from(&**s)))
        .collect();
    crate::StringArray::new(text.rows(), text.cols(), data)
}

fn own_cell(cell: crate::CellArray, cancel: &AtomicBool) -> Result<crate::CellArray> {
    let mut slots = Vec::with_capacity(cell.len());
    for index in 0..cell.len() {
        let child = cell.get_linear(index)?;
        slots.push(Arc::new(own_array((**child).clone(), cancel)?));
    }
    crate::CellArray::from_shared(cell.rows(), cell.cols(), slots, cancel)
}

fn own_struct(structure: crate::StructArray, cancel: &AtomicBool) -> Result<crate::StructArray> {
    let mut slots = Vec::with_capacity(structure.slot_count());
    for index in 0..structure.slot_count() {
        let child = structure.slot(index)?;
        slots.push(Arc::new(own_array((**child).clone(), cancel)?));
    }
    crate::StructArray::from_slots(
        structure.rows(),
        structure.cols(),
        structure.field_names().to_vec(),
        slots,
        cancel,
    )
}

/// Replace the loop variable and temporaries (nested `for` indices) in a
/// subscript by their current scalar values. Other forms are kept only when
/// they mention neither.
fn substitute(engine: &Engine, recorder: &Recorder, expr: &Expr, exact: &mut bool) -> Expr {
    match expr {
        Expr::Name(name) if *name == recorder.loop_name => Expr::Number(recorder.k),
        Expr::Name(name) if recorder.temps.contains(name) => {
            match engine.variables.get(name.as_str()).map(|m| m.as_scalar()) {
                Some(Ok(value)) => Expr::Number(value),
                _ => {
                    *exact = false;
                    expr.clone()
                }
            }
        }
        Expr::Name(_) | Expr::Number(_) | Expr::All | Expr::String(_) => expr.clone(),
        Expr::Unary(sign, inner) => {
            Expr::Unary(*sign, Box::new(substitute(engine, recorder, inner, exact)))
        }
        Expr::Binary(op, lhs, rhs) => Expr::Binary(
            op.clone(),
            Box::new(substitute(engine, recorder, lhs, exact)),
            Box::new(substitute(engine, recorder, rhs, exact)),
        ),
        Expr::Range(start, step, stop) => Expr::Range(
            Box::new(substitute(engine, recorder, start, exact)),
            step.as_deref()
                .map(|s| Box::new(substitute(engine, recorder, s, exact))),
            Box::new(substitute(engine, recorder, stop, exact)),
        ),
        _ => {
            *exact = false;
            expr.clone()
        }
    }
}

/// True when clearing every name in `temps` at the start of each iteration cannot
/// be observed: on every way through `body`, each name gets a whole new value
/// before anything reads it or writes a part of it. A name set inside a block
/// counts as set in that block only. A read of the name on that assignment's
/// right-hand side still observes the previous value, so it does not qualify.
/// Also returns false if the body calls a function that can inspect or modify
/// workspace state (so per-iteration clearing stays observable).
pub(super) fn temps_first_use_is_whole_assign(body: &[Statement], temps: &[String]) -> bool {
    if temps.is_empty() || body_observes_clearing(body) {
        return false;
    }
    let pending: Vec<&str> = temps.iter().map(String::as_str).collect();
    body_defines_before_use(body, &pending)
}

fn body_defines_before_use(body: &[Statement], pending: &[&str]) -> bool {
    let mut pending = pending.to_vec();
    body.iter()
        .all(|statement| define_pending_or_reject(statement, &mut pending))
}

fn is_clearing_observable_name(name: &str) -> bool {
    matches!(
        name,
        "exist"
            | "clear"
            | "clearvars"
            | "who"
            | "whos"
            | "eval"
            | "evalin"
            | "assignin"
            | "load"
            | "save"
            | "inputname"
    )
}

fn body_observes_clearing(body: &[Statement]) -> bool {
    body.iter().any(statement_observes_clearing)
}

fn statement_observes_clearing(statement: &Statement) -> bool {
    match &statement.kind {
        StatementKind::Evaluate(eval) => evaluation_observes_clearing(eval),
        StatementKind::If {
            branches,
            otherwise,
        } => {
            branches
                .iter()
                .any(|b| expr_observes_clearing(&b.condition) || body_observes_clearing(&b.body))
                || body_observes_clearing(otherwise)
        }
        StatementKind::For { values, body, .. } => {
            expr_observes_clearing(values) || body_observes_clearing(body)
        }
        StatementKind::While { condition, body } => {
            expr_observes_clearing(condition) || body_observes_clearing(body)
        }
        StatementKind::Switch {
            subject,
            cases,
            otherwise,
        } => {
            expr_observes_clearing(subject)
                || cases
                    .iter()
                    .any(|c| expr_observes_clearing(&c.value) || body_observes_clearing(&c.body))
                || body_observes_clearing(otherwise)
        }
        StatementKind::Try { body, handler, .. } => {
            body_observes_clearing(body) || body_observes_clearing(handler)
        }
        StatementKind::ParFor {
            values,
            workers,
            body,
            ..
        } => {
            expr_observes_clearing(values)
                || workers.as_ref().is_some_and(expr_observes_clearing)
                || body_observes_clearing(body)
        }
        StatementKind::SerialBlock { arguments, body } => {
            arguments.iter().any(expr_observes_clearing) || body_observes_clearing(body)
        }
        StatementKind::Declaration { .. }
        | StatementKind::Break
        | StatementKind::Continue
        | StatementKind::Return => false,
        StatementKind::Function(_) => true,
    }
}

fn evaluation_observes_clearing(eval: &Evaluation) -> bool {
    eval.indexed_target
        .as_ref()
        .is_some_and(|(_, args)| args.iter().any(expr_observes_clearing))
        || eval.path_target.as_ref().is_some_and(|(_, steps)| {
            steps.iter().any(|step| match step {
                PathStep::Paren(args) | PathStep::Brace(args) => {
                    args.iter().any(expr_observes_clearing)
                }
                PathStep::Field(_) => false,
                PathStep::Dynamic(field) => expr_observes_clearing(field),
            })
        })
        || eval
            .list_target
            .as_ref()
            .is_some_and(|items| items.iter().flatten().any(expr_observes_clearing))
        || expr_observes_clearing(&eval.expr)
}

fn expr_observes_clearing(expr: &Expr) -> bool {
    match expr {
        Expr::Name(name) => is_clearing_observable_name(name),
        Expr::Unary(_, inner)
        | Expr::Not(inner)
        | Expr::Transpose(inner)
        | Expr::NonConjugateTranspose(inner)
        | Expr::Field(inner, _) => expr_observes_clearing(inner),
        Expr::Binary(_, lhs, rhs) | Expr::DynamicField(lhs, rhs) => {
            expr_observes_clearing(lhs) || expr_observes_clearing(rhs)
        }
        Expr::Range(start, step, stop) => {
            expr_observes_clearing(start)
                || step.as_deref().is_some_and(expr_observes_clearing)
                || expr_observes_clearing(stop)
        }
        Expr::Matrix(rows) | Expr::CellLiteral(rows) => rows
            .iter()
            .any(|row| row.iter().any(expr_observes_clearing)),
        Expr::Call(name, args) => {
            is_clearing_observable_name(name)
                || (name == "feval"
                    && args
                        .first()
                        .is_some_and(|arg| matches!(arg, Expr::String(_) | Expr::DoubleQuoted(_))))
                || args.iter().any(expr_observes_clearing)
        }
        Expr::CellContents(_, args) => args.iter().any(expr_observes_clearing),
        Expr::Index(base, args) | Expr::Brace(base, args) | Expr::Apply(base, args) => {
            expr_observes_clearing(base) || args.iter().any(expr_observes_clearing)
        }
        Expr::Anonymous(anon) => expr_observes_clearing(&anon.body),
        _ => false,
    }
}

/// A whole assignment defines the pending names it writes, after the right-hand
/// side has been checked for a read, and a loop defines its variable. Blocks may
/// run or not, so what they define stays pending after them. Any other mention
/// rejects.
fn define_pending_or_reject(statement: &Statement, pending: &mut Vec<&str>) -> bool {
    if let StatementKind::Evaluate(eval) = &statement.kind
        && eval.indexed_target.is_none()
        && eval.path_target.is_none()
        && eval.list_target.is_none()
        && !eval.cell_content_target
        && !eval.targets.is_empty()
    {
        if expr_mentions_pending(&eval.expr, pending) {
            return false;
        }
        pending.retain(|name| !eval.targets.iter().flatten().any(|target| target == name));
        return true;
    }
    match &statement.kind {
        StatementKind::For { name, values, body } => {
            if expr_mentions_pending(values, pending) {
                return false;
            }
            // Without iterations the variable is empty, so it has a value then too.
            pending.retain(|other| other != name);
            body_defines_before_use(body, pending)
        }
        StatementKind::While { condition, body } => {
            !expr_mentions_pending(condition, pending) && body_defines_before_use(body, pending)
        }
        StatementKind::If {
            branches,
            otherwise,
        } => {
            branches.iter().all(|branch| {
                !expr_mentions_pending(&branch.condition, pending)
                    && body_defines_before_use(&branch.body, pending)
            }) && body_defines_before_use(otherwise, pending)
        }
        StatementKind::Switch {
            subject,
            cases,
            otherwise,
        } => {
            !expr_mentions_pending(subject, pending)
                && cases.iter().all(|case| {
                    !expr_mentions_pending(&case.value, pending)
                        && body_defines_before_use(&case.body, pending)
                })
                && body_defines_before_use(otherwise, pending)
        }
        _ => !statement_mentions_pending(statement, pending),
    }
}

fn has_pending(pending: &[&str], name: &str) -> bool {
    pending.contains(&name)
}

fn statement_mentions_pending(statement: &Statement, pending: &[&str]) -> bool {
    match &statement.kind {
        StatementKind::Evaluate(eval) => evaluation_mentions_pending(eval, pending),
        StatementKind::If {
            branches,
            otherwise,
        } => {
            branches.iter().any(|branch| {
                expr_mentions_pending(&branch.condition, pending)
                    || body_mentions_pending(&branch.body, pending)
            }) || body_mentions_pending(otherwise, pending)
        }
        StatementKind::For { name, values, body } => {
            has_pending(pending, name)
                || expr_mentions_pending(values, pending)
                || body_mentions_pending(body, pending)
        }
        StatementKind::While { condition, body } => {
            expr_mentions_pending(condition, pending) || body_mentions_pending(body, pending)
        }
        StatementKind::Switch {
            subject,
            cases,
            otherwise,
        } => {
            expr_mentions_pending(subject, pending)
                || cases.iter().any(|case| {
                    expr_mentions_pending(&case.value, pending)
                        || body_mentions_pending(&case.body, pending)
                })
                || body_mentions_pending(otherwise, pending)
        }
        StatementKind::Try {
            body,
            error,
            handler,
        } => {
            error
                .as_deref()
                .is_some_and(|name| has_pending(pending, name))
                || body_mentions_pending(body, pending)
                || body_mentions_pending(handler, pending)
        }
        StatementKind::ParFor {
            name,
            values,
            workers,
            body,
        } => {
            has_pending(pending, name)
                || expr_mentions_pending(values, pending)
                || workers
                    .as_ref()
                    .is_some_and(|workers| expr_mentions_pending(workers, pending))
                || body_mentions_pending(body, pending)
        }
        StatementKind::SerialBlock { arguments, body } => {
            arguments
                .iter()
                .any(|expr| expr_mentions_pending(expr, pending))
                || body_mentions_pending(body, pending)
        }
        StatementKind::Declaration { names, .. } => {
            names.iter().any(|name| has_pending(pending, name))
        }
        // A nested function can capture a temporary without a top-level assignment.
        StatementKind::Function(_) => true,
        StatementKind::Break | StatementKind::Continue | StatementKind::Return => false,
    }
}

fn body_mentions_pending(body: &[Statement], pending: &[&str]) -> bool {
    body.iter()
        .any(|statement| statement_mentions_pending(statement, pending))
}

fn evaluation_mentions_pending(eval: &Evaluation, pending: &[&str]) -> bool {
    eval.targets
        .iter()
        .flatten()
        .any(|name| has_pending(pending, name))
        || eval.indexed_target.as_ref().is_some_and(|(name, args)| {
            has_pending(pending, name) || args.iter().any(|arg| expr_mentions_pending(arg, pending))
        })
        || eval.path_target.as_ref().is_some_and(|(name, steps)| {
            has_pending(pending, name)
                || steps.iter().any(|step| match step {
                    PathStep::Paren(args) | PathStep::Brace(args) => {
                        args.iter().any(|arg| expr_mentions_pending(arg, pending))
                    }
                    PathStep::Field(_) => false,
                    PathStep::Dynamic(field) => expr_mentions_pending(field, pending),
                })
        })
        || eval.list_target.as_ref().is_some_and(|items| {
            items
                .iter()
                .flatten()
                .any(|expr| expr_mentions_pending(expr, pending))
        })
        || expr_mentions_pending(&eval.expr, pending)
}

fn expr_mentions_pending(expr: &Expr, pending: &[&str]) -> bool {
    match expr {
        Expr::Number(_)
        | Expr::Imaginary(_)
        | Expr::String(_)
        | Expr::DoubleQuoted(_)
        | Expr::All
        | Expr::NameValue(_) => false,
        Expr::Name(name) | Expr::FunctionHandle(name) => has_pending(pending, name),
        Expr::Unary(_, inner)
        | Expr::Not(inner)
        | Expr::Transpose(inner)
        | Expr::NonConjugateTranspose(inner)
        | Expr::Field(inner, _) => expr_mentions_pending(inner, pending),
        Expr::Binary(_, lhs, rhs) | Expr::DynamicField(lhs, rhs) => {
            expr_mentions_pending(lhs, pending) || expr_mentions_pending(rhs, pending)
        }
        Expr::Range(start, step, stop) => {
            expr_mentions_pending(start, pending)
                || step
                    .as_deref()
                    .is_some_and(|step| expr_mentions_pending(step, pending))
                || expr_mentions_pending(stop, pending)
        }
        Expr::Call(name, args) | Expr::CellContents(name, args) => {
            has_pending(pending, name) || args.iter().any(|arg| expr_mentions_pending(arg, pending))
        }
        Expr::Matrix(rows) | Expr::CellLiteral(rows) => rows
            .iter()
            .any(|row| row.iter().any(|item| expr_mentions_pending(item, pending))),
        Expr::Index(base, args) | Expr::Brace(base, args) | Expr::Apply(base, args) => {
            expr_mentions_pending(base, pending)
                || args.iter().any(|arg| expr_mentions_pending(arg, pending))
        }
        Expr::Anonymous(anon) => expr_mentions_pending(&anon.body, pending),
    }
}

/// Save the pre-loop values of the temporaries (restored after the loop).
pub(super) fn save_temporaries(engine: &Engine, temps: &[String]) -> Vec<(String, Option<Array>)> {
    temps.iter().map(|t| (t.clone(), engine.array(t))).collect()
}

/// MATLAB rule: after `parfor` each temporary has its pre-loop value or stays undefined.
pub(super) fn restore_temporaries(engine: &mut Engine, saved: Vec<(String, Option<Array>)>) {
    for (name, array) in saved {
        engine.remove_array(&name);
        if let Some(array) = array {
            engine.publish_array(name, array);
        }
    }
}

/// Derive a per-iteration `u32` RNG seed from the client's single draw and `k`.
/// Independent of chunking or thread count.
pub(super) fn iteration_seed(base: u32, k: usize) -> u32 {
    let mut x = (u64::from(base) << 32) ^ (k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x as u32) ^ ((x >> 32) as u32)
}

fn set_loop_scalar(engine: &mut Engine, name: &str, k: usize, out: &mut Execution) -> Result<()> {
    let value = k as f64;
    let reused = engine
        .variables
        .get_mut(name)
        .is_some_and(|m| m.len() == 1 && m.write_unique(&[(0, value)]));
    if !reused {
        engine.assign_workspace_array(name, Matrix::scalar(value).into(), true, out)?;
    }
    Ok(())
}

fn is_random_name(name: &str) -> bool {
    matches!(name, "rand" | "randn" | "randi" | "randperm")
}

/// Whether an iteration draws random numbers, in the body or in a function it
/// calls. Such a loop gives every iteration its own stream on every path, so
/// the numbers do not depend on the path or the number of threads.
pub(super) fn draws_random(
    engine: &mut Engine,
    vars: &ParforVars,
    loop_name: &str,
    body: &[Statement],
) -> bool {
    if body_has_random(body, &random_shadow(engine, vars, loop_name)) {
        return true;
    }
    if engine.lg3_eval_active() || engine.functions.lng.nested_frame().is_some() {
        return false;
    }
    let is_value = |engine: &Engine, name: &str| {
        engine.contains_array(name)
            || !matches!(vars.vars.get(name), None | Some(VarKind::Broadcast))
    };
    parfor_calls::called_functions_draw(engine, body, &is_value)
}

/// Whether `name` is a variable inside a `parfor` body: the loop variable, a
/// sliced variable, or a broadcast variable that exists in the workspace (the
/// rule of `Eligibility::value_name`, minus temporaries). Such a `rand` is a
/// variable read or index, not a generator call.
fn random_shadow<'a>(
    engine: &'a Engine,
    vars: &'a ParforVars,
    loop_name: &'a str,
) -> impl Fn(&str) -> bool + 'a {
    move |name: &str| {
        name == loop_name
            || match vars.vars.get(name) {
                Some(VarKind::Loop | VarKind::Sliced(_)) => true,
                Some(VarKind::Broadcast) => engine.contains_array(name),
                _ => false,
            }
    }
}

fn expr_has_random(expr: &Expr, is_var: &dyn Fn(&str) -> bool) -> bool {
    let expr_has_random = |e: &Expr| expr_has_random(e, is_var);
    let is_random_name = |name: &str| is_random_name(name) && !is_var(name);
    match expr {
        Expr::Name(name) => is_random_name(name),
        Expr::Unary(_, inner)
        | Expr::Not(inner)
        | Expr::Transpose(inner)
        | Expr::NonConjugateTranspose(inner)
        | Expr::Field(inner, _) => expr_has_random(inner),
        Expr::Binary(_, lhs, rhs) | Expr::DynamicField(lhs, rhs) => {
            expr_has_random(lhs) || expr_has_random(rhs)
        }
        Expr::Range(start, step, stop) => {
            expr_has_random(start)
                || step.as_deref().is_some_and(expr_has_random)
                || expr_has_random(stop)
        }
        Expr::Matrix(rows) | Expr::CellLiteral(rows) => {
            rows.iter().any(|row| row.iter().any(expr_has_random))
        }
        Expr::Call(name, args) => is_random_name(name) || args.iter().any(expr_has_random),
        // `@rand` names the function even when a variable `rand` exists.
        Expr::FunctionHandle(name) => self::is_random_name(name),
        Expr::Anonymous(function) => expr_has_random(&function.body),
        Expr::CellContents(_, args) => args.iter().any(expr_has_random),
        Expr::Index(base, args) | Expr::Brace(base, args) | Expr::Apply(base, args) => {
            expr_has_random(base) || args.iter().any(expr_has_random)
        }
        _ => false,
    }
}

/// Whether any expression in the body calls the random generators. Names for
/// which `is_var` holds are variables (see `random_shadow`), not calls.
pub(super) fn body_has_random(body: &[Statement], is_var: &dyn Fn(&str) -> bool) -> bool {
    let expr_has_random = |e: &Expr| expr_has_random(e, is_var);
    let body_has_random = |b: &[Statement]| body_has_random(b, is_var);
    body.iter().any(|statement| match &statement.kind {
        StatementKind::Evaluate(e) => {
            expr_has_random(&e.expr)
                || e.indexed_target
                    .as_ref()
                    .is_some_and(|(_, args)| args.iter().any(expr_has_random))
                || e.path_target.as_ref().is_some_and(|(_, steps)| {
                    steps.iter().any(|step| match step {
                        PathStep::Paren(args) | PathStep::Brace(args) => {
                            args.iter().any(expr_has_random)
                        }
                        PathStep::Field(_) => false,
                        PathStep::Dynamic(field) => expr_has_random(field),
                    })
                })
        }
        StatementKind::If {
            branches,
            otherwise,
        } => {
            branches
                .iter()
                .any(|b| expr_has_random(&b.condition) || body_has_random(&b.body))
                || body_has_random(otherwise)
        }
        StatementKind::For { values, body, .. } => expr_has_random(values) || body_has_random(body),
        StatementKind::While { condition, body } => {
            expr_has_random(condition) || body_has_random(body)
        }
        StatementKind::ParFor {
            values,
            workers,
            body,
            ..
        } => {
            expr_has_random(values)
                || workers.as_ref().is_some_and(expr_has_random)
                || body_has_random(body)
        }
        StatementKind::SerialBlock { arguments, body } => {
            arguments.iter().any(expr_has_random) || body_has_random(body)
        }
        StatementKind::Try { body, handler, .. } => {
            body_has_random(body) || body_has_random(handler)
        }
        StatementKind::Switch {
            subject,
            cases,
            otherwise,
        } => {
            expr_has_random(subject)
                || cases
                    .iter()
                    .any(|case| expr_has_random(&case.value) || body_has_random(&case.body))
                || body_has_random(otherwise)
        }
        // A nested function has its own scope: no parfor variable shadows there.
        StatementKind::Function(function) => self::body_has_random(&function.body, &|_| false),
        StatementKind::Declaration { .. }
        | StatementKind::Break
        | StatementKind::Continue
        | StatementKind::Return => false,
    })
}

struct IterResult {
    iter_idx: usize,
    k: usize,
    records: Vec<Record>,
    output: Vec<String>,
    pending_line: String,
    /// Last warning `(message, identifier)` raised during this iteration, even if suppressed.
    last_warning: Option<(String, String)>,
    /// Steps the worker counted for this iteration (1 loop step + body steps).
    steps: usize,
    error: Option<(String, Option<RaisedError>, usize)>,
    /// A sliced write could not be replayed exactly: this and later
    /// iterations run serially on the client.
    fallback: bool,
    /// The worker panicked during setup or this iteration; never rerun serially.
    panicked: bool,
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    let detail = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str));
    match detail {
        Some(msg) if !msg.is_empty() => format!("parfor worker panicked: {msg}"),
        _ => "parfor worker panicked".to_string(),
    }
}

/// One iteration on a worker clone with the engine's normal statement executor.
fn run_iteration(
    worker: &mut Engine,
    plan: &Plan<'_>,
    base_seed: u32,
    iter_idx: usize,
    k: usize,
    byte: &mut usize,
    out: &mut Execution,
) -> Result<()> {
    if let Some(panic_at) = plan.panic_at {
        if iter_idx < 64 {
            STARTED.fetch_or(1u64 << iter_idx, Ordering::Relaxed);
        }
        if panic_at == iter_idx {
            panic!("parfor worker panic");
        }
    }
    worker.check_cancel()?;
    // Enforce the worker's copy of the step budget so a huge loop with a tight
    // `--max-steps` stops promptly inside the chunk as well as on the client.
    worker.count_step()?;
    worker.random.seed(iteration_seed(base_seed, iter_idx));
    // MATLAB clears temporaries at the start of every iteration.
    for temp in plan.temps {
        worker.remove_array(temp);
    }
    // The clone still holds the pre-loop reduction values. Workers never read
    // or write those names; only the recorded operand is replayed on the client.
    for name in &plan.reductions {
        worker.remove_array(name);
    }
    set_loop_scalar(worker, plan.loop_name, k, out)?;
    if let Some(recorder) = worker.parfor_record.as_deref_mut() {
        recorder.k = k as f64;
        recorder.records.clear();
    }
    worker.evaluated_elements = 0;
    worker.execute_statements(plan.body, byte, out).map(|_| ())
}

fn run_chunk(
    template: &Engine,
    plan: &Plan<'_>,
    base_seed: u32,
    idx_range: std::ops::Range<usize>,
    loop_vals: &LoopValues<'_>,
    first_error: &AtomicUsize,
    busy_ns: &AtomicU64,
) -> Vec<IterResult> {
    if idx_range.is_empty() || idx_range.start >= first_error.load(Ordering::Acquire) {
        return Vec::new();
    }
    let started = Instant::now();
    let setup = catch_unwind(AssertUnwindSafe(|| {
        let mut worker = template.clone();
        // Only ordered client replay may write buffered output to the diary.
        worker
            .lg3_call(
                "diary",
                &[Value::Text("off".into())],
                &mut Execution::default(),
            )
            .expect("turning the diary off cannot fail");
        worker.pending_line.clear();
        // Also inside the functions it calls, where no recorder is set.
        worker.debug.suppressed = true;
        worker.parfor_record = Some(Box::new(Recorder {
            loop_name: plan.loop_name.to_owned(),
            k: 0.,
            temps: plan.temps.to_vec(),
            outputs: plan.outputs.clone(),
            reductions: plan.reductions.clone(),
            records: Vec::new(),
        }));
        worker
    }));
    let mut worker = match setup {
        Ok(worker) => worker,
        Err(payload) => {
            let iter_idx = idx_range.start;
            first_error.fetch_min(iter_idx, Ordering::AcqRel);
            return vec![IterResult {
                iter_idx,
                k: loop_vals.k_at(iter_idx),
                records: Vec::new(),
                output: Vec::new(),
                pending_line: String::new(),
                last_warning: None,
                steps: 0,
                error: Some((panic_message(payload), None, plan.at)),
                fallback: false,
                panicked: true,
            }];
        }
    };
    let mut results = Vec::with_capacity(idx_range.len());
    for iter_idx in idx_range {
        if iter_idx >= first_error.load(Ordering::Acquire) {
            break;
        }
        let k = loop_vals.k_at(iter_idx);
        let mut worker_out = Execution::default();
        let mut byte = plan.at;
        let steps_before = worker.control_steps;
        worker.functions.lng.last_warning = (String::new(), String::new());
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            run_iteration(
                &mut worker,
                plan,
                base_seed,
                iter_idx,
                k,
                &mut byte,
                &mut worker_out,
            )
        }));
        match outcome {
            Ok(result) => {
                let steps = worker.control_steps.saturating_sub(steps_before);
                let last_warning = std::mem::take(&mut worker.functions.lng.last_warning);
                let last_warning = if last_warning.0.is_empty() && last_warning.1.is_empty() {
                    None
                } else {
                    Some(last_warning)
                };
                let records = worker
                    .parfor_record
                    .as_deref_mut()
                    .map(|r| std::mem::take(&mut r.records))
                    .unwrap_or_default();
                let (error, fallback) = match result {
                    Ok(()) => (None, false),
                    Err(err) if plan.calls || err.contains(FALLBACK) => (None, true),
                    Err(err) => (Some((err, worker.raised.clone(), byte)), false),
                };
                let failed = error.is_some() || fallback;
                if failed {
                    first_error.fetch_min(iter_idx, Ordering::AcqRel);
                }
                results.push(IterResult {
                    iter_idx,
                    k,
                    records,
                    output: worker_out.output,
                    pending_line: std::mem::take(&mut worker.pending_line),
                    last_warning,
                    steps,
                    error,
                    fallback,
                    panicked: false,
                });
                if failed {
                    break;
                }
            }
            Err(payload) => {
                first_error.fetch_min(iter_idx, Ordering::AcqRel);
                results.push(IterResult {
                    iter_idx,
                    k,
                    records: Vec::new(),
                    output: Vec::new(),
                    pending_line: String::new(),
                    last_warning: None,
                    steps: 0,
                    error: Some((panic_message(payload), None, plan.at)),
                    fallback: false,
                    panicked: true,
                });
                break;
            }
        }
    }
    drop(worker);
    busy_ns.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
    results
}

enum ReplayOutcome {
    Completed,
    NonScalarAt(usize),
    /// A step or output limit hit during this iteration; rerun it serially from
    /// the last fully replayed state so partial workspace, output, warning state
    /// and error location match `for`.
    LimitAt(usize),
}

fn would_hit_output_limit(engine: &Engine, output: &[String], pending_line: &str) -> bool {
    let mut entries = engine.emitted_entries;
    let mut bytes = engine.emitted_bytes;
    for line in output {
        if engine
            .limits
            .output_entries
            .is_some_and(|max| entries >= max)
            || engine
                .limits
                .output_bytes
                .is_some_and(|max| line.len() > max.saturating_sub(bytes))
        {
            return true;
        }
        bytes = bytes.saturating_add(line.len());
        entries += 1;
    }
    if !pending_line.is_empty()
        && (engine
            .limits
            .output_entries
            .is_some_and(|max| entries >= max)
            || engine
                .limits
                .output_bytes
                .is_some_and(|max| pending_line.len() > max.saturating_sub(bytes)))
    {
        return true;
    }
    false
}

/// Assign one recorded slice, or fold one reduction, on the client.
/// A brace record is `C{k} = v`. A reduction is the original statement with
/// operand `e` replaced by the recorded value (`X = X op TMP`, `min(X, TMP)`, ...).
fn replay_record(
    engine: &mut Engine,
    plan: &Plan<'_>,
    record: Record,
    out: &mut Execution,
) -> Result<()> {
    let (value, statement) = match record {
        Record::Slice {
            slot,
            args,
            brace,
            value,
            ..
        } => (
            value,
            Evaluation {
                targets: Vec::new(),
                indexed_target: Some((plan.outputs[slot].clone(), args)),
                cell_content_target: brace,
                path_target: None,
                list_target: None,
                expr: Expr::Name(SLICE_VALUE.to_owned()),
                quiet: true,
            },
        ),
        Record::Reduction {
            var,
            op,
            side,
            value,
            ..
        } => (
            value,
            Evaluation {
                targets: vec![Some(var.clone())],
                indexed_target: None,
                cell_content_target: false,
                path_target: None,
                list_target: None,
                expr: reduction_replay_expr(op, side, &var),
                quiet: true,
            },
        ),
    };
    let array = engine.assigned_array(value)?;
    engine.publish_array(SLICE_VALUE.to_owned(), array);
    let result = engine.execute_evaluation(&statement, out);
    engine.remove_array(SLICE_VALUE);
    result
}

/// `X op TMP` / `TMP op X` / `[X, TMP]` / `min(X, TMP)` using the hidden slot.
fn reduction_replay_expr(op: ReductionOp, side: ReductionSide, var: &str) -> Expr {
    let reduced = Expr::Name(var.to_owned());
    let recorded = Expr::Name(SLICE_VALUE.to_owned());
    let (left, right) = match side {
        ReductionSide::XFirst => (reduced, recorded),
        ReductionSide::XSecond => (recorded, reduced),
    };
    match op {
        ReductionOp::Add => Expr::Binary(Token::Plus, Box::new(left), Box::new(right)),
        ReductionOp::Mul => Expr::Binary(Token::Star, Box::new(left), Box::new(right)),
        ReductionOp::DotMul => Expr::Binary(Token::DotStar, Box::new(left), Box::new(right)),
        ReductionOp::And => Expr::Binary(Token::And, Box::new(left), Box::new(right)),
        ReductionOp::Or => Expr::Binary(Token::Or, Box::new(left), Box::new(right)),
        ReductionOp::Horzcat => Expr::Matrix(vec![vec![left, right]]),
        ReductionOp::Vertcat => Expr::Matrix(vec![vec![left], vec![right]]),
        ReductionOp::Min => Expr::Call("min".into(), vec![left, right]),
        ReductionOp::Max => Expr::Call("max".into(), vec![left, right]),
        ReductionOp::Union => Expr::Call("union".into(), vec![left, right]),
        ReductionOp::Intersect => Expr::Call("intersect".into(), vec![left, right]),
    }
}

/// Write back a window (or pilot) in iteration order on the client: the
/// iteration's steps (1 loop step at `at` + the worker's body steps), its
/// sliced writes and reduction operands, then its buffered output.
fn replay_results(
    engine: &mut Engine,
    plan: &Plan<'_>,
    byte: &mut usize,
    out: &mut Execution,
    results: impl Iterator<Item = IterResult>,
) -> Result<ReplayOutcome> {
    for iter in results {
        // Look only at the lowest failing k in the window: if it needs the
        // serial loop, all lower k have already been written back; drop this
        // and higher-k results so the caller can run the rest serially.
        if iter.panicked {
            let (err, _, err_byte) = iter
                .error
                .unwrap_or_else(|| ("parfor worker panicked".to_string(), None, plan.at));
            *byte = err_byte;
            return Err(err);
        }
        if iter.fallback {
            return Ok(ReplayOutcome::NonScalarAt(iter.iter_idx));
        }
        let mark = mark_client(engine, out);
        let saved_byte = *byte;
        // Replaying an earlier slice a second time is safe: eligible bodies
        // cannot read sliced outputs, and the write is identical. Reductions
        // must be restored before retrying so they are not folded twice.
        let saved: Vec<_> = if iter.records.len() > 1 {
            let mut names = std::collections::BTreeSet::new();
            for record in &iter.records[..iter.records.len() - 1] {
                if let Record::Reduction { var, .. } = record {
                    names.insert(var);
                }
            }
            names
                .into_iter()
                .map(|name| (name.clone(), engine.array(name)))
                .collect()
        } else {
            Vec::new()
        };
        let step_failed = engine.control_step(plan.at, byte).is_err()
            || (1..iter.steps).any(|_| engine.count_step().is_err());
        if step_failed || would_hit_output_limit(engine, &iter.output, &iter.pending_line) {
            restore_mark(engine, out, mark);
            *byte = saved_byte;
            return Ok(ReplayOutcome::LimitAt(iter.iter_idx));
        }
        set_loop_scalar(engine, plan.loop_name, iter.k, out)?;
        for record in iter.records {
            if replay_record(engine, plan, record, out).is_err() {
                for (name, value) in saved {
                    if let Some(value) = value {
                        engine.publish_array(name, value);
                    } else {
                        engine.remove_array(&name);
                    }
                }
                restore_mark(engine, out, mark);
                *byte = saved_byte;
                return Ok(ReplayOutcome::NonScalarAt(iter.iter_idx));
            }
        }
        for line in iter.output {
            engine.emit(out, line)?;
        }
        if !iter.pending_line.is_empty() {
            engine.hold_output(&iter.pending_line)?;
        }
        if let Some(last_warning) = iter.last_warning {
            engine.functions.lng.last_warning = last_warning;
        }
        if let Some((err, raised, err_byte)) = iter.error {
            if raised.is_some() {
                engine.raised = raised;
            }
            *byte = err_byte;
            return Err(err);
        }
    }
    Ok(ReplayOutcome::Completed)
}

fn retained_record_bytes(results: &[IterResult]) -> usize {
    results
        .iter()
        .map(|iter| iter.records.iter().map(recorded_bytes).sum::<usize>())
        .sum()
}

struct ClientMark {
    steps: usize,
    emitted_bytes: usize,
    emitted_entries: usize,
    pending_line: String,
    output_len: usize,
    raised: Option<RaisedError>,
    last_warning: (String, String),
    diary_on: bool,
    diary_len: Option<u64>,
}

fn mark_client(engine: &Engine, out: &Execution) -> ClientMark {
    let (diary_on, diary_len) = engine.lg3_diary_mark();
    ClientMark {
        steps: engine.control_steps,
        emitted_bytes: engine.emitted_bytes,
        emitted_entries: engine.emitted_entries,
        pending_line: engine.pending_line.clone(),
        output_len: out.output.len(),
        raised: engine.raised.clone(),
        last_warning: engine.functions.lng.last_warning.clone(),
        diary_on,
        diary_len,
    }
}

fn restore_mark(engine: &mut Engine, out: &mut Execution, mark: ClientMark) {
    engine.control_steps = mark.steps;
    engine.emitted_bytes = mark.emitted_bytes;
    engine.emitted_entries = mark.emitted_entries;
    engine.pending_line = mark.pending_line;
    engine.raised = mark.raised;
    engine.functions.lng.last_warning = mark.last_warning;
    out.output.truncate(mark.output_len);
    engine.lg3_diary_restore(mark.diary_on, mark.diary_len);
}

/// The loop as the serial path runs it, from any iteration on.
struct SerialLoop<'a> {
    name: &'a str,
    values: &'a IterationValues,
    body: &'a [Statement],
    temps: &'a [String],
    /// Base seed when every iteration has its own random stream.
    seed: Option<u32>,
    at: usize,
}

impl SerialLoop<'_> {
    /// Run `len` iterations from index `first` on (fewer at the end).
    fn run(
        &self,
        engine: &mut Engine,
        first: usize,
        len: usize,
        byte: &mut usize,
        out: &mut Execution,
    ) -> Result<()> {
        let values = self
            .values
            .slice(first, len)
            .ok_or_else(|| "internal error slicing parfor iteration values".to_string())?;
        let after_draw = self.seed.map(|_| engine.random.clone());
        let res = super::control_flow::parfor_serial(
            engine,
            self.name,
            &values,
            self.body,
            self.temps,
            self.seed.map(|seed| (seed, first)),
            self.at,
            byte,
            out,
        );
        if let Some(saved) = after_draw {
            engine.random = saved;
        }
        res.map(|_| ())
    }

    fn finish(
        &self,
        engine: &mut Engine,
        first: usize,
        byte: &mut usize,
        out: &mut Execution,
    ) -> Result<()> {
        self.run(engine, first, usize::MAX, byte, out)
    }
}

/// Measured seconds per iteration.
#[derive(Clone, Copy, Debug)]
struct Pace {
    /// On a worker, which runs the body statement by statement.
    worker: f64,
    /// Writing back a worker's results; one thread does that for all.
    replay: f64,
    /// In the serial loop, whose compiled form can be far faster.
    serial: f64,
}

impl Pace {
    /// Whether `workers` threads finish `remaining` iterations clearly before
    /// the serial loop does.
    fn threads_pay(&self, workers: usize, remaining: usize) -> bool {
        let threaded = self.worker / workers as f64 + self.replay;
        threaded * MIN_SPEEDUP < self.serial
            && (self.serial - threaded) * remaining as f64 > MIN_GAIN
    }
}

/// Serial iterations to run after the pilot: first without and then with the
/// clock. None when the pilot's own time has to do: a few long iterations,
/// where another serial one would cost more than it can save.
fn probe_lengths(plan: &Plan<'_>, worker: f64, remaining: usize) -> (usize, usize) {
    if worker < PARFOR_HEAVY_FIRST_US as f64 * 1e-6 {
        let timed = (MEASURE_US as f64 * 1e-6 / worker).ceil() as usize;
        return (1, timed.clamp(1, PARFOR_PILOT_ITERS));
    }
    let timed = remaining >= PROBE_HEAVY_ITERS || records_in_inner_loop(plan, plan.body);
    (0, usize::from(timed))
}

/// Try to run `parfor` on the threaded path.
/// Returns `Ok(true)` if handled, `Ok(false)` to fall back to the serial loop,
/// or `Err(...)` if an iteration failed or hit a cancel/step/output limit.
/// `temps` are the classifier's temporaries the caller clears per iteration
/// and restores after the loop. `has_random` is `draws_random` of the body.
#[allow(clippy::too_many_arguments)]
pub(super) fn try_threaded(
    engine: &mut Engine,
    name: &str,
    values: &IterationValues,
    body: &[Statement],
    vars: &ParforVars,
    temps: &[String],
    has_random: bool,
    at: usize,
    byte: &mut usize,
    out: &mut Execution,
) -> Result<bool> {
    let worker_limit = engine.parfor_worker_limit.take();
    if worker_limit == Some(0)
        || engine.lg3_eval_active()
        || engine.probe_mode
        || engine.profiler.enabled
        || engine.functions.lng.nested_frame().is_some()
        || engine.parfor_record.is_some()
    {
        record_path(ParforPath::Ineligible);
        return Ok(false);
    }
    // Reject unsupported bodies before inspecting or materializing the range.
    let Some((outputs, calls)) = eligible_outputs(engine, name, body, vars) else {
        record_path(ParforPath::Ineligible);
        return Ok(false);
    };
    // Every temporary must be cleared per iteration (the caller passes none
    // when it cannot, e.g. inside nested functions).
    let all_temps = vars
        .vars
        .values()
        .filter(|kind| matches!(kind, VarKind::Temporary))
        .count();
    if temps.len() != all_temps {
        record_path(ParforPath::Ineligible);
        return Ok(false);
    }
    let Some((loop_vals, max_k)) = validate_loop_values(values) else {
        record_path(ParforPath::Ineligible);
        return Ok(false);
    };
    for (_, (_, _, dims), info) in &outputs {
        if loop_extent(info, dims, name).is_some_and(|extent| extent < max_k) {
            record_path(ParforPath::Ineligible);
            return Ok(false);
        }
    }
    let reductions = vars
        .vars
        .iter()
        .filter(|(_, kind)| matches!(kind, VarKind::Reduction(_)))
        .map(|(var, _)| var.clone())
        .collect();
    let plan = Plan {
        loop_name: name,
        body,
        temps,
        outputs: outputs.into_iter().map(|(n, _, _)| n).collect(),
        reductions,
        calls,
        at,
        panic_at: PANIC_AT.with(|slot| slot.replace(None)),
    };

    let total_iters = loop_vals.len();

    // Draw ONE u32 from the client generator before running; each iteration's
    // worker is seeded deterministically from (base_seed, k), so results are
    // bitwise-identical across any thread count (including 0/1).
    let saved_random = engine.random.clone();
    // Deterministic bodies never touch the client generator, so the client
    // rng after the loop (completed or failed) is exactly the `for` loop's.
    let base_seed = if has_random {
        engine.random.next_u32()
    } else {
        0
    };

    let serial = SerialLoop {
        name,
        values,
        body,
        temps,
        seed: has_random.then_some(base_seed),
        at,
    };

    // Timed pilot on the calling thread: iteration 0 alone; if it took at least
    // PARFOR_HEAVY_FIRST_US the body is heavy and the pilot stops there, or
    // after one more that shows whether only the first was slow (a long
    // serial pilot would cap the speed-up of short loops). Otherwise the pilot
    // continues for about MEASURE_US, to min(N, 32) iterations at most.
    let pilot_start = Instant::now();
    let pilot_error = AtomicUsize::new(usize::MAX);
    let busy_ns = AtomicU64::new(0);
    let mut pilot_results = run_chunk(
        engine,
        &plan,
        base_seed,
        0..1,
        &loop_vals,
        &pilot_error,
        &busy_ns,
    );
    let mut worker_pace = pilot_start.elapsed().as_secs_f64();
    // A first iteration that fails runs again serially, so its error, rng
    // state and workspace are exactly the `for` loop's. A panicked iteration
    // must never rerun serially (it would panic on the caller).
    if pilot_results
        .first()
        .is_some_and(|first| !first.panicked && (first.error.is_some() || first.fallback))
    {
        record_path(ParforPath::SerialFallbackNonScalar);
        engine.random = saved_random;
        return Ok(false);
    }
    let cutoff_override = CUTOFF_OVERRIDE.with(Cell::get);
    let first_us = (worker_pace * 1e6) as u64;
    let pilot_max = match cutoff_override {
        _ if pilot_error.load(Ordering::Acquire) != usize::MAX => 1,
        Some(ParforCutoffOverride::Threaded) => 1,
        Some(ParforCutoffOverride::Serial) => PARFOR_PILOT_ITERS,
        None if first_us >= PARFOR_HEAVY_FIRST_US => {
            1 + usize::from(first_us < COLD_FIRST_US && total_iters >= PROBE_HEAVY_ITERS)
        }
        None => ((MEASURE_US / first_us.max(1)) as usize).clamp(1, PARFOR_PILOT_ITERS),
    };
    let pilot_len = total_iters.min(pilot_max);
    if pilot_len > 1 {
        let rest_start = Instant::now();
        let rest = run_chunk(
            engine,
            &plan,
            base_seed,
            1..pilot_len,
            &loop_vals,
            &pilot_error,
            &busy_ns,
        );
        worker_pace = rest_start.elapsed().as_secs_f64() / (pilot_len - 1) as f64;
        pilot_results.extend(rest);
    }
    record_retained(pilot_results.len());
    record_record_bytes(retained_record_bytes(&pilot_results));

    let mut pilot = pilot_results.into_iter();
    let mut replay_start = Instant::now();
    let mut outcome = replay_results(engine, &plan, byte, out, pilot.by_ref().take(1))?;
    if pilot_len > 1 && matches!(outcome, ReplayOutcome::Completed) {
        replay_start = Instant::now();
        outcome = replay_results(engine, &plan, byte, out, pilot)?;
    }
    let replay_pace = replay_start.elapsed().as_secs_f64() / (pilot_len - 1).max(1) as f64;
    match outcome {
        ReplayOutcome::NonScalarAt(fail_idx) => {
            record_path(ParforPath::SerialFallbackNonScalar);
            serial.finish(engine, fail_idx, byte, out)?;
            return Ok(true);
        }
        ReplayOutcome::LimitAt(fail_idx) => {
            serial.finish(engine, fail_idx, byte, out)?;
            return Ok(true);
        }
        ReplayOutcome::Completed => {}
    }
    let mut pace = Pace {
        worker: worker_pace,
        replay: replay_pace,
        serial: worker_pace,
    };

    if pilot_len == total_iters {
        record_path(ParforPath::PilotOnly);
        return Ok(true);
    }

    let workers = crate::parallel::current_worker_count();
    let effective_workers = worker_limit.map_or(workers, |limit| workers.min(limit));

    // Results must never depend on these timings:
    // - For deterministic bodies (!has_random), serial execution produces the exact same bits.
    // - For random bodies (has_random), the serial loop reseeds each iteration identically
    //   from (base_seed, k) and restores the post-draw client generator afterwards.
    let mut next = pilot_len;
    let threads = match cutoff_override {
        Some(ParforCutoffOverride::Threaded) => true,
        Some(ParforCutoffOverride::Serial) => false,
        None if pace.worker < MIN_ITERATION => false,
        None => {
            let (warm, timed) = probe_lengths(&plan, pace.worker, total_iters - next);
            if warm > 0 {
                serial.run(engine, next, warm, byte, out)?;
                next = total_iters.min(next + warm);
            }
            let timed = timed.min(total_iters - next);
            if timed > 0 {
                let start = Instant::now();
                serial.run(engine, next, timed, byte, out)?;
                pace.serial = start.elapsed().as_secs_f64() / timed as f64;
                next += timed;
            }
            pace.threads_pay(effective_workers.max(1), total_iters - next)
        }
    };
    if !threads {
        record_path(ParforPath::SerialCutoff);
        if next < total_iters {
            serial.finish(engine, next, byte, out)?;
        }
        return Ok(true);
    }

    let threaded = effective_workers > 1;
    record_path(if threaded {
        ParforPath::Threaded
    } else {
        ParforPath::SingleThreadSeeded
    });

    let window_size = 256usize.max(64usize.saturating_mul(effective_workers));
    let mut win_start = next;
    let mut serial_now = pace.serial;
    while win_start < total_iters {
        let started = Instant::now();
        busy_ns.store(0, Ordering::Relaxed);
        let win_end = (win_start + window_size).min(total_iters);
        let win_len = win_end - win_start;
        let first_error = AtomicUsize::new(usize::MAX);
        let chunk_results: Vec<Vec<IterResult>> = if !threaded || win_len <= 1 {
            vec![run_chunk(
                engine,
                &plan,
                base_seed,
                win_start..win_end,
                &loop_vals,
                &first_error,
                &busy_ns,
            )]
        } else {
            let chunk_count = effective_workers.min(win_len);
            let chunk_size = win_len.div_ceil(chunk_count);
            let chunks: Vec<std::ops::Range<usize>> = (0..chunk_count)
                .map(|i| {
                    let s = win_start + i * chunk_size;
                    let e = (s + chunk_size).min(win_end);
                    s..e
                })
                .filter(|r| !r.is_empty())
                .collect();
            let template: &Engine = engine;
            let plan = &plan;
            chunks
                .into_par_iter()
                .map(|idx_range| {
                    run_chunk(
                        template,
                        plan,
                        base_seed,
                        idx_range,
                        &loop_vals,
                        &first_error,
                        &busy_ns,
                    )
                })
                .collect()
        };

        let retained: usize = chunk_results.iter().map(Vec::len).sum();
        debug_assert!(retained <= window_size);
        record_retained(retained);
        record_record_bytes(
            chunk_results
                .iter()
                .map(|chunk| retained_record_bytes(chunk))
                .sum(),
        );

        match replay_results(
            engine,
            &plan,
            byte,
            out,
            chunk_results.into_iter().flatten(),
        )? {
            ReplayOutcome::NonScalarAt(fail_idx) => {
                record_path(ParforPath::SerialFallbackNonScalar);
                serial.finish(engine, fail_idx, byte, out)?;
                return Ok(true);
            }
            ReplayOutcome::LimitAt(fail_idx) => {
                let prev_path = parfor_last_path();
                let res = serial.finish(engine, fail_idx, byte, out);
                if let Some(path) = prev_path {
                    record_path(path);
                }
                res?;
                return Ok(true);
            }
            ReplayOutcome::Completed => {}
        }

        win_start = win_end;
        if cutoff_override.is_some() || win_start == total_iters {
            continue;
        }
        let path = parfor_last_path();
        let keep_path = || path.into_iter().for_each(record_path);
        // Threads that do not beat the serial loop's estimate for the same
        // iterations (busy cores, slow write-back) hand the rest over to it.
        let elapsed = started.elapsed().as_secs_f64();
        let serial_estimate =
            busy_ns.load(Ordering::Relaxed) as f64 * 1e-9 * pace.serial / pace.worker;
        let mut slower = elapsed > serial_estimate;
        // Other programs may hold up all the workers, which their own clocks
        // cannot tell from longer iterations: time some serial ones again.
        let window_pace = elapsed / win_len as f64;
        if !slower && window_pace > serial_now {
            let len = RECHECK_ITERS.min(total_iters - win_start);
            let start = Instant::now();
            let res = serial.run(engine, win_start, len, byte, out);
            serial_now = start.elapsed().as_secs_f64() / len as f64;
            keep_path();
            res?;
            win_start += len;
            slower = window_pace > serial_now;
        }
        if slower && win_start < total_iters {
            let res = serial.finish(engine, win_start, byte, out);
            keep_path();
            return res.map(|()| true);
        }
    }

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parfor_ineligible_body_does_not_materialize_range() {
        MATERIALIZED.with(|flag| flag.set(false));
        let mut engine = Engine::default();
        // Ineligible body (`while` is not threaded): the serial path stops at k=1.
        let err = engine
            .execute("parfor k=1:1e7, while true, error('stop'); end; end")
            .unwrap_err();
        assert!(err.contains("stop"), "{err}");
        MATERIALIZED.with(|flag| assert!(!flag.get()));
    }

    /// A worker runs an inner loop in its compiled form, except one that
    /// writes a recorded name: those writes must reach the recorder.
    #[test]
    fn workers_compile_inner_loops_without_recorded_writes() {
        let runs = |inner: &str| {
            let mut engine = Engine::default();
            engine.execute("s = 0; r = zeros(1, 300);").unwrap();
            let before = engine.slot_loop_runs();
            engine.parfor_record = Some(Box::new(Recorder {
                loop_name: "k".into(),
                k: 1.,
                temps: Vec::new(),
                outputs: vec!["r".into()],
                reductions: vec!["total".into()],
                records: Vec::new(),
            }));
            engine
                .execute(&format!("for j = 1:300, {inner} end"))
                .unwrap();
            let recorded = engine.parfor_record.take().unwrap().records.len();
            (engine.slot_loop_runs() > before, recorded)
        };
        assert_eq!(runs("s = s + sqrt(j);"), (true, 0));
        assert_eq!(runs("r(5) = j;"), (false, 300));
        assert_eq!(runs("total = total + j;"), (false, 300));
    }

    #[test]
    fn threads_run_only_when_they_beat_the_serial_loop() {
        let pace = |worker: f64, replay: f64, serial: f64| Pace {
            worker,
            replay,
            serial,
        };
        // As fast as each other: four threads pay, one does not.
        assert!(pace(1e-3, 1e-6, 1e-3).threads_pay(4, 1000));
        assert!(!pace(1e-3, 1e-6, 1e-3).threads_pay(1, 1000));
        // The compiled serial loop is 20 times faster than a worker.
        assert!(!pace(200e-6, 1e-6, 10e-6).threads_pay(8, 100_000));
        // Writing back costs as much as the work.
        assert!(!pace(1e-3, 1e-3, 1e-3).threads_pay(8, 1000));
        // Too little left to win anything.
        assert!(!pace(60e-6, 1e-6, 60e-6).threads_pay(8, 4));
    }
}
