//! Static variable-kind classification and transparency checks for `parfor` bodies.
//!
//! Pure AST analysis with no engine state beyond `is_defined_before`.

use crate::syntax::{
    AnonymousFunction, Evaluation, Expr, PathStep, Statement, StatementKind, Token,
};
use std::collections::{BTreeMap, BTreeSet};

/// Supported reduction operators in a `parfor` body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReductionOp {
    Add,
    Mul,
    DotMul,
    And,
    Or,
    Horzcat,
    Vertcat,
    Min,
    Max,
    Union,
    Intersect,
}

/// Which operand of a reduction is the variable being reduced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReductionSide {
    /// `X = X op e`, `[X, e]`, `[X; e]`, `min(X, e)`.
    XFirst,
    /// `X = e op X`, `[e, X]`, `[e; X]`, `min(e, X)`.
    XSecond,
}

/// Metadata for a sliced input or output variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlicedInfo {
    pub output: bool,
    pub brace: bool,
    pub subscripts: Vec<String>,
    pub loop_pos: usize,
}

/// MATLAB `parfor` variable classification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VarKind {
    Loop,
    Sliced(SlicedInfo),
    Reduction(ReductionOp),
    Broadcast,
    Temporary,
}

/// Classification result for all names referenced in a `parfor` body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParforVars {
    pub vars: BTreeMap<String, VarKind>,
}

/// Static error raised before `parfor` execution begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParforError {
    UnableToClassify(String),
    TransparencyViolation,
    /// `break` or `return` that would leave the `parfor` body itself.
    BreakOrReturn,
}

impl ParforError {
    /// Exact MATLAB-compatible error text.
    pub fn message(&self) -> String {
        match self {
            Self::UnableToClassify(name) => {
                format!("Unable to classify the variable '{name}' in the body of the parfor-loop.")
            }
            Self::TransparencyViolation => "Transparency violation error.".to_string(),
            Self::BreakOrReturn => {
                "BREAK and RETURN statements cannot be used inside a PARFOR loop".to_string()
            }
        }
    }
}

#[derive(Clone, Debug)]
struct SlicedAccess {
    brace: bool,
    args: Vec<Expr>,
    subscripts: Vec<String>,
    nested_indices: BTreeSet<String>,
}

#[derive(Default)]
struct VarRecord {
    reductions: Vec<ReductionOp>,
    whole_assigns: usize,
    for_index_assigns: usize,
    read_before_whole_assign: bool,
    unindexed_reads: usize,
    sliced_accesses: Vec<SlicedAccess>,
    has_indexed_write: bool,
    has_invalid_use: bool,
    indexed_before_assign: bool,
    reduction_before_assign: bool,
    /// Indexed write whose right side is `[]` or `''` (element deletion).
    has_deletion: bool,
}

struct Collector<'a, F> {
    loop_name: &'a str,
    is_defined_before: F,
    order: Vec<String>,
    records: BTreeMap<String, VarRecord>,
    assigned_now: BTreeSet<String>,
    closure_depth: usize,
    nested_active: BTreeSet<String>,
    nested_ranges: BTreeMap<String, Vec<Expr>>,
    /// Depth of ordinary `for`/`while` loops around the current statement.
    inner_loop_depth: usize,
}

impl<'a, F: Fn(&str) -> (bool, bool)> Collector<'a, F> {
    fn new(loop_name: &'a str, is_defined_before: F) -> Self {
        Self {
            loop_name,
            is_defined_before,
            order: Vec::new(),
            records: BTreeMap::new(),
            assigned_now: BTreeSet::new(),
            closure_depth: 0,
            nested_active: BTreeSet::new(),
            nested_ranges: BTreeMap::new(),
            inner_loop_depth: 0,
        }
    }

    fn record_mut(&mut self, name: &str) -> &mut VarRecord {
        if !self.records.contains_key(name) {
            self.order.push(name.to_owned());
            self.records.insert(name.to_owned(), VarRecord::default());
        }
        self.records.get_mut(name).expect("inserted")
    }

    fn note_whole_assign(&mut self, name: &str) {
        if name == self.loop_name {
            self.record_mut(name).has_invalid_use = true;
            return;
        }
        self.record_mut(name).whole_assigns += 1;
        self.assigned_now.insert(name.to_owned());
    }

    fn note_unindexed_read(&mut self, name: &str) {
        if name == self.loop_name {
            self.record_mut(name);
            return;
        }
        let assigned = self.assigned_now.contains(name);
        let rec = self.record_mut(name);
        rec.unindexed_reads += 1;
        if !assigned {
            rec.read_before_whole_assign = true;
        }
    }

    fn note_invalid(&mut self, name: &str) {
        if name == self.loop_name {
            self.record_mut(name).has_invalid_use = true;
            return;
        }
        self.record_mut(name).has_invalid_use = true;
    }

    fn note_sliced_access(&mut self, name: &str, brace: bool, args: &[Expr], is_write: bool) {
        if name == self.loop_name {
            if is_write {
                self.record_mut(name).has_invalid_use = true;
            } else {
                // Indexed reads such as `k(1)` are allowed on the loop variable.
                self.record_mut(name);
            }
            return;
        }
        let assigned = self.assigned_now.contains(name);
        let subscripts = args.iter().map(format_expr_normalized).collect();
        let nested_indices = self.nested_active.clone();
        let rec = self.record_mut(name);
        if is_write {
            rec.has_indexed_write = true;
            if !assigned {
                rec.indexed_before_assign = true;
            }
        } else if !assigned {
            rec.read_before_whole_assign = true;
        }
        rec.sliced_accesses.push(SlicedAccess {
            brace,
            args: args.to_vec(),
            subscripts,
            nested_indices,
        });
    }

    fn walk_statements(&mut self, stmts: &[Statement]) -> Result<(), ParforError> {
        for stmt in stmts {
            self.walk_statement(stmt)?;
        }
        Ok(())
    }

    fn walk_statement(&mut self, stmt: &Statement) -> Result<(), ParforError> {
        match &stmt.kind {
            StatementKind::Declaration { names, .. } => {
                for name in names {
                    self.note_invalid(name);
                }
            }
            StatementKind::Function(_) | StatementKind::Continue => {}
            // `break` may leave an ordinary loop inside the body, never the
            // parfor itself; `return` always leaves the parfor.
            StatementKind::Break if self.inner_loop_depth > 0 => {}
            StatementKind::Break | StatementKind::Return => {
                return Err(ParforError::BreakOrReturn);
            }
            StatementKind::Evaluate(eval) => self.walk_evaluation(eval)?,
            StatementKind::If {
                branches,
                otherwise,
            } => {
                // A whole assignment on any path counts for later statements;
                // use-before-set is a runtime error, not a classification error.
                let before = self.assigned_now.clone();
                let mut union = before.clone();
                for branch in branches {
                    self.assigned_now = before.clone();
                    self.walk_expr(&branch.condition, false, &BTreeSet::new())?;
                    self.walk_statements(&branch.body)?;
                    union.extend(std::mem::take(&mut self.assigned_now));
                }
                self.assigned_now = before;
                self.walk_statements(otherwise)?;
                union.extend(std::mem::take(&mut self.assigned_now));
                self.assigned_now = union;
            }
            StatementKind::While { condition, body } => {
                self.walk_expr(condition, false, &BTreeSet::new())?;
                self.inner_loop_depth += 1;
                let result = self.walk_statements(body);
                self.inner_loop_depth -= 1;
                result?;
            }
            StatementKind::For { name, values, body } => {
                self.walk_expr(values, false, &BTreeSet::new())?;
                self.nested_ranges
                    .entry(name.clone())
                    .or_default()
                    .push(values.clone());
                self.note_whole_assign(name);
                if name != self.loop_name {
                    self.record_mut(name).for_index_assigns += 1;
                }
                let newly_active = self.nested_active.insert(name.clone());
                self.inner_loop_depth += 1;
                let result = self.walk_statements(body);
                self.inner_loop_depth -= 1;
                result?;
                if newly_active {
                    self.nested_active.remove(name);
                }
            }
            StatementKind::ParFor {
                name,
                values,
                workers,
                body,
            } => {
                self.walk_expr(values, false, &BTreeSet::new())?;
                if let Some(w) = workers {
                    self.walk_expr(w, false, &BTreeSet::new())?;
                }
                self.note_whole_assign(name);
                // A nested parfor body is its own parfor: `break` there leaves it.
                let saved_depth = std::mem::take(&mut self.inner_loop_depth);
                let result = self.walk_statements(body);
                self.inner_loop_depth = saved_depth;
                result?;
            }
            StatementKind::SerialBlock { arguments, body } => {
                for arg in arguments {
                    self.walk_expr(arg, false, &BTreeSet::new())?;
                }
                self.walk_statements(body)?;
            }
            StatementKind::Try {
                body,
                error,
                handler,
            } => {
                let before = self.assigned_now.clone();
                self.walk_statements(body)?;
                let try_assigned = self.assigned_now.clone();
                self.assigned_now = before.clone();
                if let Some(err_name) = error {
                    self.note_whole_assign(err_name);
                }
                self.walk_statements(handler)?;
                self.assigned_now.extend(try_assigned);
            }
            StatementKind::Switch {
                subject,
                cases,
                otherwise,
            } => {
                self.walk_expr(subject, false, &BTreeSet::new())?;
                let before = self.assigned_now.clone();
                let mut union = before.clone();
                for case in cases {
                    self.assigned_now = before.clone();
                    self.walk_expr(&case.value, false, &BTreeSet::new())?;
                    self.walk_statements(&case.body)?;
                    union.extend(std::mem::take(&mut self.assigned_now));
                }
                self.assigned_now = before;
                self.walk_statements(otherwise)?;
                union.extend(std::mem::take(&mut self.assigned_now));
                self.assigned_now = union;
            }
        }
        Ok(())
    }

    fn walk_evaluation(&mut self, eval: &Evaluation) -> Result<(), ParforError> {
        let no_lhs = eval.targets.is_empty()
            && eval.indexed_target.is_none()
            && eval.path_target.is_none()
            && eval.list_target.is_none();

        if no_lhs {
            if is_bare_load_or_save(&eval.expr) {
                return Err(ParforError::TransparencyViolation);
            }
            self.walk_expr(&eval.expr, false, &BTreeSet::new())?;
            return Ok(());
        }

        // Establish body order before walking any right-hand side.
        for target in eval.targets.iter().flatten() {
            self.record_mut(target);
        }
        if let Some((target, _)) = &eval.indexed_target {
            self.record_mut(target);
        }
        if let Some((target, _)) = &eval.path_target {
            self.record_mut(target);
        }
        if let Some(items) = &eval.list_target {
            for item in items.iter().flatten() {
                if let Some(root) = root_name(item) {
                    self.record_mut(root);
                }
            }
        }

        // Single named output: check for reduction pattern first.
        if eval.targets.len() == 1
            && let Some(target) = &eval.targets[0]
            && eval.indexed_target.is_none()
            && eval.path_target.is_none()
            && eval.list_target.is_none()
        {
            if target == self.loop_name {
                self.record_mut(target).has_invalid_use = true;
                self.walk_expr(&eval.expr, false, &BTreeSet::new())?;
                return Ok(());
            }
            if let Some((op, _side, rhs_other)) = match_reduction(target, &eval.expr) {
                let assigned = self.assigned_now.contains(target);
                let rec = self.record_mut(target);
                rec.reductions.push(op);
                if !assigned {
                    rec.reduction_before_assign = true;
                }
                if let Some(f) = reduction_function(op) {
                    self.note_unindexed_read(f);
                }
                self.walk_expr(rhs_other, false, &BTreeSet::new())?;
                return Ok(());
            }
            self.walk_expr(&eval.expr, false, &BTreeSet::new())?;
            self.note_whole_assign(target);
            return Ok(());
        }

        // Multiple named outputs `[t, u] = f(...)` or `[~] = f(...)`.
        if !eval.targets.is_empty() {
            self.walk_expr(&eval.expr, false, &BTreeSet::new())?;
            for target in eval.targets.iter().flatten() {
                self.note_whole_assign(target);
            }
            return Ok(());
        }

        // Indexed target `A(k) = expr` or `A{k} = expr`.
        if let Some((target, args)) = &eval.indexed_target {
            self.note_sliced_access(target, eval.cell_content_target, args, true);
            if is_deletion_value(&eval.expr) && target != self.loop_name {
                self.record_mut(target).has_deletion = true;
            }
            for arg in args {
                self.walk_expr(arg, true, &BTreeSet::new())?;
            }
            self.walk_expr(&eval.expr, false, &BTreeSet::new())?;
            return Ok(());
        }

        // Path target `s.f(k) = expr` or `s(k).f = expr`.
        if let Some((root, steps)) = &eval.path_target {
            self.walk_expr(&eval.expr, false, &BTreeSet::new())?;
            for step in steps {
                match step {
                    PathStep::Paren(args) | PathStep::Brace(args) => {
                        for arg in args {
                            self.walk_expr(arg, true, &BTreeSet::new())?;
                        }
                    }
                    PathStep::Field(_) => {}
                    PathStep::Dynamic(expr) => {
                        self.walk_expr(expr, false, &BTreeSet::new())?;
                    }
                }
            }
            if root != self.loop_name && self.assigned_now.contains(root.as_str()) {
                // Field/path assignment to a temporary after its whole assignment.
                self.record_mut(root).has_indexed_write = true;
            } else if let Some(PathStep::Paren(args) | PathStep::Brace(args)) = steps.first()
                && steps.len() > 1
            {
                // `C{k}.x = v` / `A(k).f = v`: first-level `()`/`{}` indexing
                // is a sliced write; later levels may be any indexing.
                let brace = matches!(steps.first(), Some(PathStep::Brace(_)));
                self.note_sliced_access(root, brace, args, true);
            } else {
                self.note_invalid(root);
            }
            return Ok(());
        }

        // Bracketed list target `[a, b] = ...`.
        if let Some(items) = &eval.list_target {
            self.walk_expr(&eval.expr, false, &BTreeSet::new())?;
            for item in items.iter().flatten() {
                match item {
                    Expr::Name(name) => self.note_whole_assign(name),
                    Expr::Call(name, args) => {
                        for arg in args {
                            self.walk_expr(arg, true, &BTreeSet::new())?;
                        }
                        self.note_sliced_access(name, false, args, true);
                    }
                    Expr::CellContents(name, args) => {
                        for arg in args {
                            self.walk_expr(arg, true, &BTreeSet::new())?;
                        }
                        self.note_sliced_access(name, true, args, true);
                    }
                    other => {
                        if let Some(root) = root_name(other) {
                            self.note_invalid(root);
                        }
                        self.walk_expr(other, false, &BTreeSet::new())?;
                    }
                }
            }
        }

        Ok(())
    }

    fn walk_expr(
        &mut self,
        expr: &Expr,
        in_subscript: bool,
        bound_params: &BTreeSet<String>,
    ) -> Result<(), ParforError> {
        match expr {
            Expr::Number(_)
            | Expr::Imaginary(_)
            | Expr::NameValue(_)
            | Expr::String(_)
            | Expr::DoubleQuoted(_)
            | Expr::All
            | Expr::FunctionHandle(_) => {}
            Expr::Name(name) => {
                if is_transparency_call(name) {
                    return Err(ParforError::TransparencyViolation);
                }
                if (in_subscript && name == "end") || bound_params.contains(name) {
                    return Ok(());
                }
                self.note_unindexed_read(name);
            }
            Expr::Unary(_, inner)
            | Expr::Not(inner)
            | Expr::Transpose(inner)
            | Expr::NonConjugateTranspose(inner) => {
                self.walk_expr(inner, in_subscript, bound_params)?;
            }
            Expr::Binary(_, lhs, rhs) => {
                self.walk_expr(lhs, in_subscript, bound_params)?;
                self.walk_expr(rhs, in_subscript, bound_params)?;
            }
            Expr::Range(start, step, stop) => {
                self.walk_expr(start, in_subscript, bound_params)?;
                if let Some(s) = step {
                    self.walk_expr(s, in_subscript, bound_params)?;
                }
                self.walk_expr(stop, in_subscript, bound_params)?;
            }
            Expr::Matrix(rows) | Expr::CellLiteral(rows) => {
                for row in rows {
                    for item in row {
                        self.walk_expr(item, false, bound_params)?;
                    }
                }
            }
            Expr::Call(name, args) => {
                if !bound_params.contains(name) && name != self.loop_name {
                    self.record_mut(name);
                }
                if is_transparency_call(name) {
                    return Err(ParforError::TransparencyViolation);
                }
                for arg in args {
                    self.walk_expr(arg, true, bound_params)?;
                }
                if !bound_params.contains(name) {
                    if self.closure_depth == 0 && !(self.is_defined_before)(name).1 {
                        self.note_sliced_access(name, false, args, false);
                    } else {
                        // Inside an anonymous function, captured names count as unindexed reads.
                        self.note_unindexed_read(name);
                    }
                }
            }
            Expr::CellContents(name, args) => {
                if !bound_params.contains(name) && name != self.loop_name {
                    self.record_mut(name);
                }
                for arg in args {
                    self.walk_expr(arg, true, bound_params)?;
                }
                if !bound_params.contains(name) {
                    if self.closure_depth == 0 {
                        self.note_sliced_access(name, true, args, false);
                    } else {
                        self.note_unindexed_read(name);
                    }
                }
            }
            Expr::Field(base, _) => {
                self.walk_chained_base(base, bound_params)?;
            }
            Expr::DynamicField(base, field) => {
                self.walk_chained_base(base, bound_params)?;
                self.walk_expr(field, false, bound_params)?;
            }
            Expr::Index(base, args) | Expr::Brace(base, args) | Expr::Apply(base, args) => {
                self.walk_chained_base(base, bound_params)?;
                for arg in args {
                    self.walk_expr(arg, true, bound_params)?;
                }
            }
            Expr::Anonymous(anon) => {
                self.walk_anonymous(anon, bound_params)?;
            }
        }
        Ok(())
    }

    /// Walks the base of a chained access such as `A(k).f` or `A(k)(2)`.
    /// Any `Call`/`CellContents` directly on a variable name is NOT first-level
    /// indexing, so it counts as an unindexed read of that variable.
    fn walk_chained_base(
        &mut self,
        base: &Expr,
        bound_params: &BTreeSet<String>,
    ) -> Result<(), ParforError> {
        match base {
            Expr::Call(name, args) | Expr::CellContents(name, args) => {
                if matches!(base, Expr::Call(..)) && is_transparency_call(name) {
                    return Err(ParforError::TransparencyViolation);
                }
                if !bound_params.contains(name) && name != self.loop_name {
                    self.record_mut(name);
                }
                for arg in args {
                    self.walk_expr(arg, true, bound_params)?;
                }
                if !bound_params.contains(name) {
                    let brace = matches!(base, Expr::CellContents(..));
                    if self.closure_depth == 0 && (brace || !(self.is_defined_before)(name).1) {
                        // `A(k).f` / `C{k}.x`: first-level indexing of A.
                        self.note_sliced_access(name, brace, args, false);
                    } else {
                        self.note_unindexed_read(name);
                    }
                }
                Ok(())
            }
            _ => self.walk_expr(base, false, bound_params),
        }
    }

    fn walk_anonymous(
        &mut self,
        anon: &AnonymousFunction,
        outer_params: &BTreeSet<String>,
    ) -> Result<(), ParforError> {
        let mut params = outer_params.clone();
        for p in &anon.params {
            params.insert(p.clone());
        }
        self.closure_depth += 1;
        let result = self.walk_expr(&anon.body, false, &params);
        self.closure_depth -= 1;
        result
    }

    fn finish(self) -> Result<ParforVars, ParforError> {
        // First pass: identify candidate Broadcast names (used to validate `k + c` subscripts).
        let mut broadcast_names = BTreeSet::new();
        for name in &self.order {
            let rec = &self.records[name];
            let assigned =
                rec.whole_assigns > 0 || rec.has_indexed_write || !rec.reductions.is_empty();
            let has_loop_index = rec
                .sliced_accesses
                .iter()
                .any(|acc| acc.args.iter().any(|a| expr_mentions(a, self.loop_name)));
            if !assigned
                && !rec.has_invalid_use
                && !has_loop_index
                && (self.is_defined_before)(name).0
            {
                broadcast_names.insert(name.clone());
            }
        }

        let mut vars = BTreeMap::new();
        vars.insert(self.loop_name.to_owned(), VarKind::Loop);

        for name in &self.order {
            let rec = &self.records[name];
            if rec.has_invalid_use {
                return Err(ParforError::UnableToClassify(name.clone()));
            }
            if name == self.loop_name {
                continue;
            }

            // 1. Reduction: every use is a reduction statement with the same op.
            if !rec.reductions.is_empty() && rec.whole_assigns == 0 {
                let first_op = rec.reductions[0];
                let all_same = rec.reductions.iter().all(|&op| op == first_op);
                if all_same
                    && rec.whole_assigns == 0
                    && rec.unindexed_reads == 0
                    && rec.sliced_accesses.is_empty()
                    && !rec.has_indexed_write
                {
                    vars.insert(name.clone(), VarKind::Reduction(first_op));
                    continue;
                }
                return Err(ParforError::UnableToClassify(name.clone()));
            }

            // 2. Temporary: every read and indexed write follows a whole assignment.
            if rec.whole_assigns > 0 {
                if !rec.indexed_before_assign
                    && !rec.read_before_whole_assign
                    && !rec.reduction_before_assign
                {
                    vars.insert(name.clone(), VarKind::Temporary);
                    continue;
                }
                return Err(ParforError::UnableToClassify(name.clone()));
            }

            // 3. Function name (neither defined before nor assigned in body).
            let defined_before = (self.is_defined_before)(name).0;
            if !defined_before && !rec.has_indexed_write {
                vars.insert(name.clone(), VarKind::Broadcast);
                continue;
            }

            // 4. Sliced (output if has_indexed_write; input if read-only with loop-var subscript).
            let has_loop_index = rec
                .sliced_accesses
                .iter()
                .any(|acc| acc.args.iter().any(|a| expr_mentions(a, self.loop_name)));

            if rec.has_indexed_write || has_loop_index {
                let read_only = !rec.has_indexed_write;
                let sliced = 'sliced: {
                    if rec.has_deletion || rec.unindexed_reads > 0 || rec.sliced_accesses.is_empty()
                    {
                        break 'sliced None;
                    }
                    let first = &rec.sliced_accesses[0];
                    let all_match = rec
                        .sliced_accesses
                        .iter()
                        .all(|acc| acc.brace == first.brace && acc.subscripts == first.subscripts);
                    if !all_match {
                        break 'sliced None;
                    }
                    let mut allowed = broadcast_names.clone();
                    for nested in &first.nested_indices {
                        if let (Some(ranges), Some(record)) =
                            (self.nested_ranges.get(nested), self.records.get(nested))
                        {
                            // Sibling inner loops may reuse the index; any other
                            // assignment to it excludes it.
                            if !ranges.is_empty()
                                && record.whole_assigns == record.for_index_assigns
                                && record.reductions.is_empty()
                                && !record.has_indexed_write
                                && ranges.iter().all(|r| {
                                    valid_nested_range(r, self.loop_name, &broadcast_names)
                                })
                            {
                                allowed.insert(nested.clone());
                            }
                        }
                    }
                    let used_nested: BTreeSet<_> = first
                        .nested_indices
                        .intersection(&allowed)
                        .filter(|name| first.args.iter().any(|arg| expr_mentions(arg, name)))
                        .cloned()
                        .collect();
                    if !rec
                        .sliced_accesses
                        .iter()
                        .all(|a| a.nested_indices.is_superset(&used_nested))
                    {
                        break 'sliced None;
                    }
                    validate_sliced_subscripts(&first.args, self.loop_name, &allowed).map(
                        |loop_pos| SlicedInfo {
                            output: rec.has_indexed_write,
                            brace: first.brace,
                            subscripts: first.subscripts.clone(),
                            loop_pos,
                        },
                    )
                };
                match sliced {
                    Some(info) => {
                        vars.insert(name.clone(), VarKind::Sliced(info));
                    }
                    // A read-only array that is not a valid sliced input is broadcast
                    // (whole copy to every worker), e.g. `A(k)+A(k+1)`, `A(idx(k))`.
                    None if read_only && defined_before => {
                        vars.insert(name.clone(), VarKind::Broadcast);
                    }
                    None => return Err(ParforError::UnableToClassify(name.clone())),
                }
                continue;
            }

            // 5. Broadcast: defined before the loop, read in the body, never assigned.
            if defined_before {
                vars.insert(name.clone(), VarKind::Broadcast);
                continue;
            }

            return Err(ParforError::UnableToClassify(name.clone()));
        }

        Ok(ParforVars { vars })
    }
}

/// Classify all variable names used in a `parfor` body and check transparency.
pub fn classify(
    loop_name: &str,
    body: &[Statement],
    is_defined_before: impl Fn(&str) -> (bool, bool),
) -> Result<ParforVars, ParforError> {
    let mut collector = Collector::new(loop_name, is_defined_before);
    collector.walk_statements(body)?;
    collector.finish()
}

fn is_transparency_call(name: &str) -> bool {
    matches!(name, "eval" | "evalin" | "assignin")
}

fn is_bare_load_or_save(expr: &Expr) -> bool {
    match expr {
        Expr::Call(name, _) | Expr::Name(name) => matches!(name.as_str(), "load" | "save"),
        _ => false,
    }
}

fn root_name(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(n) | Expr::Call(n, _) | Expr::CellContents(n, _) => Some(n.as_str()),
        Expr::Field(b, _)
        | Expr::DynamicField(b, _)
        | Expr::Index(b, _)
        | Expr::Brace(b, _)
        | Expr::Apply(b, _) => root_name(b),
        _ => None,
    }
}

fn reduction_function(op: ReductionOp) -> Option<&'static str> {
    match op {
        ReductionOp::Min => Some("min"),
        ReductionOp::Max => Some("max"),
        ReductionOp::Union => Some("union"),
        ReductionOp::Intersect => Some("intersect"),
        ReductionOp::Add
        | ReductionOp::Mul
        | ReductionOp::DotMul
        | ReductionOp::And
        | ReductionOp::Or
        | ReductionOp::Horzcat
        | ReductionOp::Vertcat => None,
    }
}

/// A reduction assignment `X = ...` whose every use of `X` is the reduced
/// operand. Returns the operator, the side `X` is on, and the other operand.
/// Accepted forms are unchanged from the classifier's private matcher.
pub(crate) fn match_reduction<'a>(
    target: &str,
    expr: &'a Expr,
) -> Option<(ReductionOp, ReductionSide, &'a Expr)> {
    match expr {
        Expr::Binary(tok, lhs, rhs) => {
            let op = match tok {
                Token::Plus => ReductionOp::Add,
                Token::Star => ReductionOp::Mul,
                Token::DotStar => ReductionOp::DotMul,
                Token::And => ReductionOp::And,
                Token::Or => ReductionOp::Or,
                _ => return None,
            };
            if is_name(lhs, target) {
                Some((op, ReductionSide::XFirst, rhs))
            } else if is_name(rhs, target) {
                Some((op, ReductionSide::XSecond, lhs))
            } else {
                None
            }
        }
        Expr::Matrix(rows) => {
            if rows.len() == 1 && rows[0].len() == 2 {
                if is_name(&rows[0][0], target) {
                    Some((ReductionOp::Horzcat, ReductionSide::XFirst, &rows[0][1]))
                } else if is_name(&rows[0][1], target) {
                    Some((ReductionOp::Horzcat, ReductionSide::XSecond, &rows[0][0]))
                } else {
                    None
                }
            } else if rows.len() == 2 && rows[0].len() == 1 && rows[1].len() == 1 {
                if is_name(&rows[0][0], target) {
                    Some((ReductionOp::Vertcat, ReductionSide::XFirst, &rows[1][0]))
                } else if is_name(&rows[1][0], target) {
                    Some((ReductionOp::Vertcat, ReductionSide::XSecond, &rows[0][0]))
                } else {
                    None
                }
            } else {
                None
            }
        }
        Expr::Call(name, args) if args.len() == 2 => {
            let op = match name.as_str() {
                "min" => ReductionOp::Min,
                "max" => ReductionOp::Max,
                "union" => ReductionOp::Union,
                "intersect" => ReductionOp::Intersect,
                _ => return None,
            };
            if is_name(&args[0], target) {
                Some((op, ReductionSide::XFirst, &args[1]))
            } else if is_name(&args[1], target) {
                Some((op, ReductionSide::XSecond, &args[0]))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn is_name(expr: &Expr, target: &str) -> bool {
    matches!(expr, Expr::Name(n) if n == target)
}

fn expr_mentions(expr: &Expr, target: &str) -> bool {
    match expr {
        Expr::Number(_)
        | Expr::Imaginary(_)
        | Expr::NameValue(_)
        | Expr::String(_)
        | Expr::DoubleQuoted(_)
        | Expr::All
        | Expr::FunctionHandle(_) => false,
        Expr::Name(n) => n == target,
        Expr::Unary(_, inner)
        | Expr::Not(inner)
        | Expr::Transpose(inner)
        | Expr::NonConjugateTranspose(inner) => expr_mentions(inner, target),
        Expr::Binary(_, lhs, rhs) => expr_mentions(lhs, target) || expr_mentions(rhs, target),
        Expr::Range(a, s, b) => {
            expr_mentions(a, target)
                || s.as_deref().is_some_and(|e| expr_mentions(e, target))
                || expr_mentions(b, target)
        }
        Expr::Matrix(rows) | Expr::CellLiteral(rows) => rows
            .iter()
            .any(|row| row.iter().any(|e| expr_mentions(e, target))),
        Expr::Call(name, args) | Expr::CellContents(name, args) => {
            name == target || args.iter().any(|a| expr_mentions(a, target))
        }
        Expr::Field(base, _) => expr_mentions(base, target),
        Expr::DynamicField(base, field) => {
            expr_mentions(base, target) || expr_mentions(field, target)
        }
        Expr::Index(base, args) | Expr::Brace(base, args) | Expr::Apply(base, args) => {
            expr_mentions(base, target) || args.iter().any(|a| expr_mentions(a, target))
        }
        Expr::Anonymous(anon) => {
            !anon.params.iter().any(|p| p == target) && expr_mentions(&anon.body, target)
        }
    }
}

fn valid_nested_range(expr: &Expr, loop_name: &str, broadcast: &BTreeSet<String>) -> bool {
    match expr {
        Expr::Range(a, step, b) => {
            is_literal_or_broadcast(a, loop_name, broadcast)
                && step
                    .as_deref()
                    .is_none_or(|s| is_literal_or_broadcast(s, loop_name, broadcast))
                && is_literal_or_broadcast(b, loop_name, broadcast)
        }
        Expr::Matrix(rows) => rows
            .iter()
            .flatten()
            .all(|item| is_literal_or_broadcast(item, loop_name, broadcast)),
        _ => is_literal_or_broadcast(expr, loop_name, broadcast),
    }
}

fn is_numeric_literal(expr: &Expr) -> bool {
    match expr {
        Expr::Number(_) => true,
        Expr::Unary(_, inner) => matches!(inner.as_ref(), Expr::Number(_)),
        _ => false,
    }
}

fn is_literal_or_broadcast(expr: &Expr, loop_name: &str, broadcast: &BTreeSet<String>) -> bool {
    is_numeric_literal(expr)
        || matches!(expr, Expr::Name(n) if n != loop_name && n != "end" && broadcast.contains(n))
}

fn is_valid_loop_subscript(expr: &Expr, loop_name: &str, broadcast: &BTreeSet<String>) -> bool {
    match expr {
        Expr::Name(n) if n == loop_name => true,
        Expr::Binary(Token::Plus, lhs, rhs) => {
            (is_name(lhs, loop_name) && is_literal_or_broadcast(rhs, loop_name, broadcast))
                || (is_name(rhs, loop_name) && is_literal_or_broadcast(lhs, loop_name, broadcast))
        }
        Expr::Binary(Token::Minus, lhs, rhs) => {
            is_name(lhs, loop_name) && is_literal_or_broadcast(rhs, loop_name, broadcast)
        }
        _ => false,
    }
}

fn is_valid_other_subscript(expr: &Expr, loop_name: &str, broadcast: &BTreeSet<String>) -> bool {
    let constant = |e: &Expr| {
        matches!(e, Expr::Name(n) if n == "end") || is_literal_or_broadcast(e, loop_name, broadcast)
    };
    match expr {
        Expr::All => true,
        // `1:3`, `2:end`, `a:b` with literal / broadcast / `end` bounds.
        Expr::Range(a, step, b) => {
            constant(a) && step.as_deref().is_none_or(constant) && constant(b)
        }
        _ => constant(expr),
    }
}

/// Right side of an indexed assignment that deletes elements: `[]` or `''`.
fn is_deletion_value(expr: &Expr) -> bool {
    match expr {
        Expr::Matrix(rows) => rows.iter().all(Vec::is_empty),
        Expr::String(s) => s.is_empty(),
        _ => false,
    }
}

fn validate_sliced_subscripts(
    args: &[Expr],
    loop_name: &str,
    broadcast: &BTreeSet<String>,
) -> Option<usize> {
    let mut loop_pos = None;
    for (idx, arg) in args.iter().enumerate() {
        if expr_mentions(arg, loop_name) {
            if loop_pos.is_some() || !is_valid_loop_subscript(arg, loop_name, broadcast) {
                return None;
            }
            loop_pos = Some(idx);
        } else if !is_valid_other_subscript(arg, loop_name, broadcast) {
            return None;
        }
    }
    loop_pos
}

fn format_expr_normalized(expr: &Expr) -> String {
    match expr {
        Expr::Number(n) => format!("{n}"),
        Expr::Imaginary(n) => format!("{n}i"),
        Expr::Name(s) | Expr::NameValue(s) => s.clone(),
        Expr::String(s) => format!("'{s}'"),
        Expr::DoubleQuoted(s) => format!("\"{s}\""),
        Expr::All => ":".to_string(),
        Expr::Unary(neg, inner) => {
            format!(
                "{}{}",
                if *neg { "-" } else { "+" },
                format_expr_normalized(inner)
            )
        }
        Expr::Not(inner) => format!("~{}", format_expr_normalized(inner)),
        Expr::Binary(tok, lhs, rhs) => {
            let op = match tok {
                Token::Plus => "+",
                Token::Minus => "-",
                Token::Star => "*",
                Token::Slash => "/",
                Token::Backslash => "\\",
                Token::Power => "^",
                Token::DotStar => ".*",
                Token::DotSlash => "./",
                Token::DotBackslash => ".\\",
                Token::DotPower => ".^",
                Token::Equal => "==",
                Token::NotEqual => "~=",
                Token::Less => "<",
                Token::LessEqual => "<=",
                Token::Greater => ">",
                Token::GreaterEqual => ">=",
                Token::And => "&",
                Token::Or => "|",
                Token::ShortAnd => "&&",
                Token::ShortOr => "||",
                _ => "?",
            };
            format!(
                "({}{op}{})",
                format_expr_normalized(lhs),
                format_expr_normalized(rhs)
            )
        }
        Expr::Range(a, s, b) => match s {
            Some(step) => format!(
                "{}:{}:{}",
                format_expr_normalized(a),
                format_expr_normalized(step),
                format_expr_normalized(b)
            ),
            None => format!(
                "{}:{}",
                format_expr_normalized(a),
                format_expr_normalized(b)
            ),
        },
        Expr::Transpose(inner) => format!("{}'", format_expr_normalized(inner)),
        Expr::NonConjugateTranspose(inner) => format!("{}.'", format_expr_normalized(inner)),
        Expr::Call(name, args) => {
            let joined: Vec<String> = args.iter().map(format_expr_normalized).collect();
            format!("{name}({})", joined.join(","))
        }
        Expr::CellContents(name, args) => {
            let joined: Vec<String> = args.iter().map(format_expr_normalized).collect();
            format!("{name}{{{}}}", joined.join(","))
        }
        Expr::Matrix(rows) => {
            let r: Vec<String> = rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(format_expr_normalized)
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .collect();
            format!("[{}]", r.join(";"))
        }
        Expr::CellLiteral(rows) => {
            let r: Vec<String> = rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(format_expr_normalized)
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .collect();
            format!("{{{}}}", r.join(";"))
        }
        Expr::Field(base, f) => format!("{}.{f}", format_expr_normalized(base)),
        Expr::DynamicField(base, f) => format!(
            "{}.({})",
            format_expr_normalized(base),
            format_expr_normalized(f)
        ),
        Expr::Index(base, args) | Expr::Apply(base, args) => {
            let joined: Vec<String> = args.iter().map(format_expr_normalized).collect();
            format!("{}({})", format_expr_normalized(base), joined.join(","))
        }
        Expr::Brace(base, args) => {
            let joined: Vec<String> = args.iter().map(format_expr_normalized).collect();
            format!("{}{{{}}}", format_expr_normalized(base), joined.join(","))
        }
        Expr::FunctionHandle(name) => format!("@{name}"),
        Expr::Anonymous(anon) => anon.text.clone(),
    }
}
