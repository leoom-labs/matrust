//! Parse once, borrow loop bodies, and bound execution/output independently of UI.
use super::{Engine, Execution, Value, limits, scalar_loops, user_functions::nested};
use crate::{
    Array, LogicalMatrix, Matrix, Result,
    logical::BooleanOp,
    syntax::{Diagnostic, Evaluation, Expr, Statement, StatementKind, Token},
};

pub(super) enum Flow {
    Next,
    Break,
    Continue,
    Return,
}

pub(super) enum IterationValues {
    Range {
        start: f64,
        step: f64,
        count: usize,
        character: bool,
    },
    Array(Array),
}
impl IterationValues {
    pub(super) fn count(&self) -> usize {
        match self {
            Self::Range { count, .. } => *count,
            // One iteration per column, also when there are 0 rows
            // (`for c=cell(0,3)` runs 3 times with a 0x1 cell). Empty string,
            // handle and table arrays still run 0 times (tests/string_class.rs).
            Self::Array(
                a @ (Array::Str(_) | Array::Graphics(_) | Array::Handle(_) | Array::Table(_)),
            ) if a.is_empty() => 0,
            Self::Array(a) => a.cols(),
        }
    }
    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Range { .. } => 0,
            Self::Array(a) => a.retained_bytes(),
        }
    }
    /// `len` iterations from index `start_idx` on (fewer at the end).
    pub(super) fn slice(&self, start_idx: usize, len: usize) -> Option<Self> {
        match self {
            Self::Range {
                start,
                step,
                count,
                character,
            } => {
                let remaining = count.checked_sub(start_idx)?.min(len);
                Some(Self::Range {
                    start: start + step * start_idx as f64,
                    step: *step,
                    count: remaining,
                    character: *character,
                })
            }
            Self::Array(Array::Numeric(m)) if !m.is_nd() && m.rows() == 1 => {
                let remaining = m.cols().checked_sub(start_idx)?.min(len);
                let sliced = <Matrix as super::stored_array::StoredArray>::from_vec(
                    1,
                    remaining,
                    m.data()[start_idx..start_idx + remaining].to_vec(),
                )
                .ok()?;
                Some(Self::Array(Array::Numeric(sliced)))
            }
            _ => None,
        }
    }
    pub(super) fn column(&self, i: usize, engine: &Engine) -> Result<Value> {
        match self {
            Self::Range { start, step, character, .. } => {
                let value = start + *step * i as f64;
                if *character { engine.character_range(value, 1., 1) }
                else { Ok(Value::Matrix(Matrix::scalar(value))) }
            }
            Self::Array(
                Array::Graphics(_) | Array::Handle(_) | Array::Table(_),
            ) => Err("Iteration over function handle, graphics handle or table arrays is not implemented".into()),
            Self::Array(a) if a.cols() == 1 => Ok(a.clone().into()),
            // Column i of a char, cell or struct array (a cell column stays a cell).
            Self::Array(a @ (Array::Character(_) | Array::Cell(_) | Array::Struct(_))) => {
                let rows = a.rows();
                let positions: Vec<usize> = (i * rows..(i + 1) * rows).collect();
                engine.arx_select(a, rows, 1, &positions)
            }
            Self::Array(Array::Str(s)) => {
                let mut data = Vec::with_capacity(s.rows());
                for item in &s.data()[i * s.rows()..(i + 1) * s.rows()] {
                    engine.check_cancel()?;
                    data.push(item.clone());
                }
                Ok(super::string_class::value(crate::StringArray::new(s.rows(), 1, data)?))
            }
            Self::Array(Array::Sparse(s)) => Ok(Value::Container(Array::Sparse(s.select(
                crate::sparse::Rows::All,
                &[i],
                &engine.cancel,
            )?))),
            Self::Array(Array::Typed(t)) => {
                let positions: Vec<usize> = (i * t.rows()..(i + 1) * t.rows()).collect();
                Ok(Value::Container(t.select(t.rows(), 1, &positions)?.into()))
            }
            Self::Array(Array::Categorical(t)) => {
                let positions: Vec<usize> = (i * t.rows()..(i + 1) * t.rows()).collect();
                Ok(Value::Container(t.select(t.rows(), 1, &positions)?.into()))
            }
            Self::Array(Array::Datetime(t)) => {
                let positions: Vec<usize> = (i * t.rows()..(i + 1) * t.rows()).collect();
                Ok(Value::Container(t.select(t.rows(), 1, &positions)?.into()))
            }
            Self::Array(Array::Duration(t)) => {
                let positions: Vec<usize> = (i * t.rows()..(i + 1) * t.rows()).collect();
                Ok(Value::Container(t.select(t.rows(), 1, &positions)?.into()))
            }
            Self::Array(Array::Sym(s)) => {
                let positions: Vec<usize> = (i * s.rows()..(i + 1) * s.rows()).collect();
                super::sym::select(s, (s.rows(), 1), &positions)
            }
            Self::Array(Array::Complex(m)) => {
                Ok(Value::Complex(crate::ComplexMatrix::from_column_slice(
                    m.rows(),
                    1,
                    &m.data()[i * m.rows()..(i + 1) * m.rows()],
                    &engine.cancel,
                )?))
            }
            Self::Array(Array::Numeric(m)) => {
                let mut values = Vec::with_capacity(m.rows());
                for chunk in m.data()[i * m.rows()..(i + 1) * m.rows()].chunks(8192) {
                    engine.check_cancel()?;
                    values.extend_from_slice(chunk);
                }
                Ok(Value::Matrix(Matrix::from_column_vec(m.rows(), 1, values)?))
            }
            Self::Array(Array::Logical(m)) => {
                let mut values = Vec::with_capacity(m.rows());
                for chunk in m.data()[i * m.rows()..(i + 1) * m.rows()].chunks(8192) {
                    engine.check_cancel()?;
                    values.extend_from_slice(chunk);
                }
                Ok(Value::Logical(LogicalMatrix::from_canonical_vec(
                    m.rows(),
                    1,
                    values,
                )?))
            }
        }
    }
    pub(super) fn empty(&self, engine: &Engine) -> Result<Value> {
        match self {
            Self::Range {
                character: true, ..
            } => engine.character_range(0., 1., 0),
            Self::Range { .. } => Ok(Value::Matrix(Matrix::from_column_vec(1, 0, Vec::new())?)),
            Self::Array(a) => Ok(a.clone().into()),
        }
    }
}

const PARFOR_RANGE_ERROR: &str =
    "The range of a parfor statement must be increasing consecutive integers.";

fn is_literal_step_one(step: Option<&Expr>) -> bool {
    match step {
        None => true,
        Some(Expr::Number(n)) => *n == 1.0,
        Some(Expr::Unary(false, inner)) => matches!(inner.as_ref(), Expr::Number(n) if *n == 1.0),
        _ => false,
    }
}

fn is_integer_scalar_value(value: &Value) -> bool {
    match value {
        Value::Matrix(m) => {
            !m.is_nd()
                && m.rows() == 1
                && m.cols() == 1
                && m.data()[0].is_finite()
                && m.data()[0].fract() == 0.0
        }
        Value::Logical(l) => !l.is_nd() && l.rows() == 1 && l.cols() == 1,
        Value::Complex(c) => {
            !c.is_nd() && c.rows() == 1 && c.cols() == 1 && {
                let z = c.data()[0];
                z.im == 0.0 && z.re.is_finite() && z.re.fract() == 0.0
            }
        }
        Value::Container(Array::Numeric(m)) => {
            !m.is_nd()
                && m.rows() == 1
                && m.cols() == 1
                && m.data()[0].is_finite()
                && m.data()[0].fract() == 0.0
        }
        Value::Container(Array::Logical(l)) => !l.is_nd() && l.rows() == 1 && l.cols() == 1,
        Value::Container(Array::Complex(c)) => {
            !c.is_nd() && c.rows() == 1 && c.cols() == 1 && {
                let z = c.data()[0];
                z.im == 0.0 && z.re.is_finite() && z.re.fract() == 0.0
            }
        }
        Value::Container(Array::Typed(t)) => {
            !t.is_nd()
                && t.rows() == 1
                && t.cols() == 1
                && (t.class() != crate::NumericClass::Single || {
                    let v = t.real(0);
                    v.is_finite() && v.fract() == 0.0
                })
        }
        _ => false,
    }
}

fn parfor_iteration_values(
    engine: &mut Engine,
    values: &Expr,
    out: &mut Execution,
) -> Result<IterationValues> {
    // E2: require colon syntax `a:b` (or `a:1:b`) with integer-valued scalar endpoints.
    // Decreasing ranges (e.g. `4:-1:1`) are rejected with the older MATLAB text;
    // R2026a relaxed this to allow decreasing ranges, which is intentionally not implemented here.
    let Expr::Range(start, step, stop) = values else {
        return Err(PARFOR_RANGE_ERROR.into());
    };
    if !is_literal_step_one(step.as_deref()) {
        return Err(PARFOR_RANGE_ERROR.into());
    }
    let (first, step_val, last) = engine.range_operands(start, step.as_deref(), stop, None, out)?;
    if !is_integer_scalar_value(&first) || !is_integer_scalar_value(&last) {
        return Err(PARFOR_RANGE_ERROR.into());
    }
    if super::indexing::typed_range_operands(&first, step_val.as_ref(), &last) {
        Ok(IterationValues::Array(
            engine
                .typed_range(first, step_val, last)?
                .array(&engine.cancel)?,
        ))
    } else {
        let (start, step, count, character) = engine.range_scalars(first, step_val, last)?;
        engine.charge(count)?;
        Ok(IterationValues::Range {
            start,
            step,
            count,
            character,
        })
    }
}

/// Shared loop-header evaluation for the AST and the slot CFG.
pub(super) fn iteration_values(
    engine: &mut Engine,
    values: &Expr,
    out: &mut Execution,
) -> Result<IterationValues> {
    Ok(if let Expr::Range(start, step, stop) = values {
        let (first, step, last) = engine.range_operands(start, step.as_deref(), stop, None, out)?;
        if super::datetime_fns::is_dt(&first)
            || super::datetime_fns::is_dt(&last)
            || step.as_ref().is_some_and(super::datetime_fns::is_dt)
        {
            // A datetime/duration range: iterate its columns.
            IterationValues::Array(engine.dtm_range(first, step, last)?.array(&engine.cancel)?)
        } else if [Some(&first), step.as_ref(), Some(&last)]
            .into_iter()
            .flatten()
            .any(super::sym::is_sym)
        {
            let r = super::sym::range(engine, &first, step.as_ref(), &last)?;
            IterationValues::Array(r.array(&engine.cancel)?)
        } else if super::indexing::typed_range_operands(&first, step.as_ref(), &last) {
            IterationValues::Array(
                engine
                    .typed_range(first, step, last)?
                    .array(&engine.cancel)?,
            )
        } else {
            let (start, step, count, character) = engine.range_scalars(first, step, last)?;
            engine.charge(count)?;
            IterationValues::Range {
                start,
                step,
                count,
                character,
            }
        }
    } else {
        let a = engine.eval(values, None, out)?.array(&engine.cancel)?;
        if !matches!(
            a,
            Array::Typed(_)
                | Array::Character(_)
                | Array::Cell(_)
                | Array::Struct(_)
                | Array::Str(_)
                | Array::Categorical(_)
                | Array::Datetime(_)
                | Array::Duration(_)
                | Array::Sym(_)
                | Array::Sparse(_)
        ) {
            a.require_numeric_array()?;
        }
        IterationValues::Array(a.without_coordinate_facts(&engine.cancel)?)
    })
}

impl Engine {
    pub(super) fn control_step(&mut self, at: usize, byte: &mut usize) -> Result<()> {
        *byte = at;
        self.lg3_step(at);
        if self.debug.armed
            || self
                .debug
                .bp_ops_pending
                .load(std::sync::atomic::Ordering::Relaxed)
        {
            super::debugger::debug_hook(self, at)?;
        }
        self.check_cancel()?;
        self.limits_count_step()?;
        self.evaluated_elements = 0;
        Ok(())
    }
    /// One unit of the step budget for a loop over user data (no statement reset).
    pub(super) fn count_step(&mut self) -> Result<()> {
        self.check_cancel()?;
        self.limits_count_step()?;
        Ok(())
    }
    /// Fail before a loop of `steps` iterations that cannot fit the step budget.
    pub(super) fn admit_steps(&self, steps: usize) -> Result<()> {
        if let Some(max) = self.limits.steps
            && self.control_steps.saturating_add(steps) > max
        {
            return Err(limits::steps_error(max));
        }
        Ok(())
    }
    /// Count one step against the active step limit (none on desktop and CLI).
    fn limits_count_step(&mut self) -> Result<()> {
        if let Some(max) = self.limits.steps
            && self.control_steps >= max
        {
            return Err(limits::steps_error(max));
        }
        self.control_steps = self.control_steps.saturating_add(1);
        Ok(())
    }
    fn charge_output(&mut self, bytes: usize) -> Result<()> {
        let entries_full = self
            .limits
            .output_entries
            .is_some_and(|max| self.emitted_entries >= max);
        let bytes_full = self
            .limits
            .output_bytes
            .is_some_and(|max| bytes > max.saturating_sub(self.emitted_bytes));
        if entries_full || bytes_full {
            return Err(limits::output_error(&self.limits));
        }
        self.emitted_bytes = self.emitted_bytes.saturating_add(bytes);
        Ok(())
    }
    pub fn emit(&mut self, out: &mut Execution, mut text: String) -> Result<()> {
        // Held `fprintf` text was charged when it was held.
        self.charge_output(text.len())?;
        self.emitted_entries += 1;
        // Held text reached the diary when it was held.
        let diary = self.lg3_diary_write(&text, true);
        text.insert_str(0, &std::mem::take(&mut self.pending_line));
        out.output.push(text);
        if out.stream {
            self.hostio_show_output(out)?;
        }
        diary
    }
    /// Hold `fprintf` text that has no newline yet; the next output continues it.
    pub fn hold_output(&mut self, text: &str) -> Result<()> {
        if !text.is_empty() {
            self.charge_output(text.len())?;
            self.pending_line.push_str(text);
            self.lg3_diary_write(text, false)?;
        }
        Ok(())
    }
    pub(super) fn truth(&self, value: &Value) -> Result<bool> {
        if let Value::Container(Array::Sym(s)) = value {
            return super::sym::truth(s);
        }
        let view = value.view(&self.cancel)?;
        let a = view.as_ref();
        if a.is_empty() {
            return Ok(false);
        }
        match a {
            crate::logical::ArrayRef::Numeric(m) => {
                for chunk in m.data().chunks(8192) {
                    self.check_cancel()?;
                    if chunk.contains(&0.) {
                        return Ok(false);
                    }
                }
            }
            crate::logical::ArrayRef::Logical(m) => {
                for chunk in m.data().chunks(8192) {
                    self.check_cancel()?;
                    if chunk.contains(&0) {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }
    pub(super) fn condition_value(
        &mut self,
        expr: &Expr,
        keyword: &str,
        out: &mut Execution,
    ) -> Result<Value> {
        if let Expr::Binary(op @ (Token::And | Token::Or), left, right) = expr {
            let a = self.condition_value(left, keyword, out)?;
            if a.view(&self.cancel)?.as_ref().len() == 1 {
                let truth = self.truth(&a)?;
                if (op == &Token::And && !truth) || (op == &Token::Or && truth) {
                    self.charge(1)?;
                    return Ok(Value::Logical(LogicalMatrix::scalar(truth)));
                }
            }
            let b = self.condition_value(right, keyword, out)?;
            let a = a.logical(&self.cancel)?;
            let b = b.logical(&self.cancel)?;
            let value = a.combine(
                &b,
                if op == &Token::And {
                    BooleanOp::And
                } else {
                    BooleanOp::Or
                },
                &self.cancel,
            )?;
            self.charge(value.len())?;
            return Ok(Value::Logical(value));
        }
        if let Expr::Not(inner) = expr {
            let value = self
                .condition_value(inner, keyword, out)?
                .logical(&self.cancel)?
                .not(&self.cancel)?;
            self.charge(value.len())?;
            return Ok(Value::Logical(value));
        }
        let value = self.eval(expr, None, out)?;
        // A sparse condition becomes full under the same limit as any other conversion.
        super::sparse_fns::densify(self, keyword, value)
    }
    pub(super) fn execute_statements(
        &mut self,
        statements: &[Statement],
        byte: &mut usize,
        out: &mut Execution,
    ) -> Result<Flow> {
        if statements.is_empty() {
            return Ok(Flow::Next);
        }
        if self.statement_depth >= 128 {
            return Err("Combined block/function execution exceeds 128 levels".into());
        }
        self.statement_depth += 1;
        let result = self.execute_statement_block(statements, byte, out);
        self.statement_depth -= 1;
        if let Err(message) = &result {
            // Temporary cleanup objects from a failed expression have no
            // workspace owner. Keep the original failure if cleanup fails too.
            let _ = self.lng_sweep_cleanup(out);
            if self.is_catchable(message) {
                self.lng_note_failure(message);
            }
        }
        result
    }
    fn execute_statement_block(
        &mut self,
        statements: &[Statement],
        byte: &mut usize,
        out: &mut Execution,
    ) -> Result<Flow> {
        for statement in statements {
            if matches!(statement.kind, StatementKind::Function(_)) {
                continue;
            }
            if self.profiler.enabled {
                self.profiler.line(statement.span.start)?;
            }
            self.control_step(statement.span.start, byte)
                .or_else(|error| super::debugger::debug_pause(self, error, out))?;
            self.lng_statement_start();
            let saved_nonfinite = if self.debug.event_naninf {
                std::mem::take(&mut self.debug.nonfinite)
            } else {
                false
            };
            let result = (|| -> Result<Flow> {
                match &statement.kind {
                    StatementKind::Function(_) => unreachable!(),
                    StatementKind::Declaration { persistent, names } => {
                        if self.lg3_eval_active() {
                            for name in names {
                                nested::check_write(self, name)?;
                            }
                        }
                        self.lng_declare(*persistent, names, out)?
                    }
                    StatementKind::Evaluate(e) => {
                        if !self.probe_mode {
                            self.execute_evaluate_statement(e, out)?;
                        } else if let Err(message) = self.execute_evaluate_statement(e, out) {
                            self.handle_probe_error(statement.span.start, message, out)?;
                        }
                    }
                    StatementKind::Return => return Ok(Flow::Return),
                    StatementKind::Break => return Ok(Flow::Break),
                    StatementKind::Continue => return Ok(Flow::Continue),
                    StatementKind::If {
                        branches,
                        otherwise,
                    } => {
                        let mut selected = otherwise.as_slice();
                        for branch in branches {
                            self.control_step(branch.byte, byte)
                                .or_else(|error| super::debugger::debug_pause(self, error, out))?;
                            let truth = match if self.debug.event_naninf {
                                None
                            } else {
                                scalar_loops::condition(self, &branch.condition)?
                            } {
                                Some(truth) => truth,
                                None => {
                                    let condition =
                                        self.condition_value(&branch.condition, "if", out)?;
                                    self.truth(&condition)?
                                }
                            };
                            if truth {
                                selected = &branch.body;
                                break;
                            }
                        }
                        match self.execute_statements(selected, byte, out)? {
                            Flow::Next => (),
                            other => return Ok(other),
                        }
                    }
                    StatementKind::Try {
                        body,
                        error,
                        handler,
                    } => match self.execute_try(body, error.as_deref(), handler, byte, out)? {
                        Flow::Next => (),
                        other => return Ok(other),
                    },
                    StatementKind::Switch {
                        subject,
                        cases,
                        otherwise,
                    } => {
                        let selected = self.select_switch(subject, cases, otherwise, byte, out)?;
                        match self.execute_statements(selected, byte, out)? {
                            Flow::Next => (),
                            other => return Ok(other),
                        }
                    }
                    StatementKind::While { condition, body } => {
                        if super::slot_loops::run_while(
                            self,
                            condition,
                            body,
                            statement.span.start,
                            byte,
                            out,
                        )? {
                            return Ok(Flow::Next);
                        }
                        loop {
                            self.control_step(statement.span.start, byte)
                                .or_else(|error| super::debugger::debug_pause(self, error, out))?;
                            let truth = match if self.debug.event_naninf {
                                None
                            } else {
                                scalar_loops::condition(self, condition)?
                            } {
                                Some(truth) => truth,
                                None => {
                                    let value = self.condition_value(condition, "while", out)?;
                                    self.truth(&value)?
                                }
                            };
                            if !truth {
                                break;
                            }
                            match self.execute_statements(body, byte, out)? {
                                Flow::Break => break,
                                Flow::Return => return Ok(Flow::Return),
                                _ => (),
                            }
                        }
                    }
                    StatementKind::SerialBlock { arguments, body } => {
                        for expr in arguments {
                            // Evaluate for side effects/errors, without publishing ans.
                            self.eval(expr, None, out)?;
                        }
                        match self.execute_statements(body, byte, out)? {
                            Flow::Next => (),
                            flow => return Ok(flow),
                        }
                    }
                    StatementKind::ParFor {
                        name,
                        values,
                        workers: Some(workers),
                        body,
                    } => {
                        // `parfor (k = r, M)`: evaluate M (no ans), then run the loop as its own
                        // statement, exactly as the former SerialBlock { [M], [For] } did, so step
                        // counts, budgets and block depth stay the same.
                        let limit_val = self.eval(workers, None, out)?;
                        let limit = parfor_worker_limit(limit_val, &self.cancel)?;
                        let saved_limit = self.parfor_worker_limit;
                        self.parfor_worker_limit = limit;
                        let inner = Statement {
                            kind: StatementKind::ParFor {
                                name: name.clone(),
                                values: values.clone(),
                                workers: None,
                                body: body.clone(),
                            },
                            span: statement.span.clone(),
                        };
                        let res = self.execute_statements(std::slice::from_ref(&inner), byte, out);
                        self.parfor_worker_limit = saved_limit;
                        match res? {
                            Flow::Next => (),
                            other => return Ok(other),
                        }
                    }
                    StatementKind::ParFor {
                        name,
                        values,
                        workers: None,
                        body,
                    } => {
                        let vars = super::parfor_classify::classify(name, body, |v| {
                            (
                                self.contains_array(v),
                                matches!(
                                    self.container_variables.get(v),
                                    Some(crate::Array::Handle(_))
                                ),
                            )
                        })
                        .map_err(|err| err.message())?;
                        let values = parfor_iteration_values(self, values, out)?;
                        let retained = values.bytes();
                        if let Some(max) = self.limits.loop_bytes
                            && self.loop_bytes.saturating_add(retained) > max
                        {
                            return Err(limits::loop_bytes_error(max));
                        }
                        self.loop_bytes += retained;
                        // MATLAB temporaries: cleared every iteration, pre-loop value after.
                        // Nested-function frames share variables, so they keep `for` rules.
                        let temps = parfor_temporaries(self, &vars);
                        let saved = super::parfor::save_temporaries(self, &temps);
                        let has_random = super::parfor::draws_random(self, &vars, name, body);
                        let result = match super::parfor::try_threaded(
                            self,
                            name,
                            &values,
                            body,
                            &vars,
                            &temps,
                            has_random,
                            statement.span.start,
                            byte,
                            out,
                        ) {
                            Ok(true) => Ok(Flow::Next),
                            Ok(false) if has_random => {
                                let base_seed = self.random.next_u32();
                                let after_draw = self.random.clone();
                                let res = parfor_serial(
                                    self,
                                    name,
                                    &values,
                                    body,
                                    &temps,
                                    Some((base_seed, 0)),
                                    statement.span.start,
                                    byte,
                                    out,
                                );
                                self.random = after_draw;
                                res
                            }
                            Ok(false) => parfor_serial(
                                self,
                                name,
                                &values,
                                body,
                                &temps,
                                None,
                                statement.span.start,
                                byte,
                                out,
                            ),
                            Err(err) => Err(err),
                        };
                        super::parfor::restore_temporaries(self, saved);
                        self.loop_bytes -= retained;
                        if let Flow::Return = result? {
                            return Ok(Flow::Return);
                        }
                    }
                    StatementKind::For { name, values, body } => {
                        let values = iteration_values(self, values, out)?;
                        let retained = values.bytes();
                        if let Some(max) = self.limits.loop_bytes
                            && self.loop_bytes.saturating_add(retained) > max
                        {
                            return Err(limits::loop_bytes_error(max));
                        }
                        self.loop_bytes += retained;
                        let result =
                            self.execute_for(name, &values, body, statement.span.start, byte, out);
                        self.loop_bytes -= retained;
                        if let Flow::Return = result? {
                            return Ok(Flow::Return);
                        }
                    }
                }
                Ok(Flow::Next)
            })();
            if self.debug.event_errors
                && let Err(ref message) = result
            {
                super::debugger::debug_error(self, message, statement.span.start, out)?;
            }
            if self.debug.event_naninf {
                let nonfinite = std::mem::replace(&mut self.debug.nonfinite, saved_nonfinite);
                if nonfinite && result.is_ok() {
                    super::debugger::debug_event(self, "naninf", "", statement.span.start, out)?;
                }
            }
            if result.is_err()
                && self.probe_mode
                && matches!(
                    statement.kind,
                    StatementKind::If { .. }
                        | StatementKind::While { .. }
                        | StatementKind::For { .. }
                        | StatementKind::ParFor { .. }
                        | StatementKind::Switch { .. }
                )
            {
                self.probe_control_error = true;
            }
            if result.is_ok() {
                (super::hooks::hooks().refresh_display_ranges)(self, out)?;
            }
            match result? {
                Flow::Next => (),
                other => return Ok(other),
            }
        }
        Ok(Flow::Next)
    }
    #[inline]
    pub(super) fn execute_evaluate_statement(
        &mut self,
        e: &Evaluation,
        out: &mut Execution,
    ) -> Result<()> {
        if self.lg3_eval_active() && self.functions.lng.nested_frame().is_some() {
            nested::check_eval_targets(self, e)?;
        }
        // A threaded worker records a sliced-output write and does not apply it.
        // Replaying the right-hand side on the client is the assignment.
        if super::parfor::record_sliced_assignment(self, e, out)? {
            return self.lng_sweep_cleanup(out);
        }
        // A reduction records only the other operand. The client replays
        // `X = X op TMP` (or the X-second / call / concat form) in k order.
        if super::parfor::record_reduction(self, e, out)? {
            return self.lng_sweep_cleanup(out);
        }
        if !self.lng_statement(e, out)? && !self.lg3_statement(e, out)? {
            self.execute_evaluation(e, out)?;
        }
        self.lng_sweep_cleanup(out)
    }
    fn handle_probe_error(
        &mut self,
        byte: usize,
        message: String,
        out: &mut Execution,
    ) -> Result<()> {
        if self.try_depth > 0
            || self.probe_control_error
            || self.probe_count >= 200
            || !self.is_catchable(&message)
        {
            return Err(message);
        }
        // Temporaries from the failed statement have no workspace owner.
        // Sweep before recording recovery. Cancellation and execution limits
        // from that sweep are the run's result: they are not probe lines and
        // this statement is not a pass.
        self.lng_sweep_cleanup(out)?;
        self.probe_count += 1;
        let (file_name, line) = self.probe_location(byte);
        let first_line = message.split(['\r', '\n']).next().unwrap_or("");
        eprintln!("MATRUST-PROBE: {file_name}:{line}: {first_line}");
        self.raised = None;
        self.functions.failure = None;
        self.file_diagnostic = None;
        Ok(())
    }
    pub(super) fn probe_location(&self, byte: usize) -> (String, usize) {
        if let Some(program) = self.functions.active_program() {
            let file_name = program
                .path
                .as_ref()
                .or(self.document_path.as_ref())
                .map_or_else(|| "script".into(), |p| p.display().to_string());
            let line = Diagnostic::new(&program.source, byte, String::new()).line;
            return (file_name, line);
        }
        let file_name = self
            .document_path
            .as_ref()
            .map_or_else(|| "script".into(), |p| p.display().to_string());
        let line = self.probe_source.as_deref().map_or(1, |source| {
            Diagnostic::new(source, byte, String::new()).line
        });
        (file_name, line)
    }
    /// Run `body`; an ordinary error jumps to `handler` with the error bound to
    /// `error`. Cancellation and run limits propagate untouched.
    fn execute_try(
        &mut self,
        body: &[Statement],
        error: Option<&str>,
        handler: &[Statement],
        byte: &mut usize,
        out: &mut Execution,
    ) -> Result<Flow> {
        let control_error = self.probe_control_error;
        let failure = self.functions.failure.clone();
        let file_diagnostic = self.file_diagnostic.clone();
        self.try_depth += 1;
        let result = self.execute_statements(body, byte, out);
        self.try_depth -= 1;
        let message = match result {
            Err(message) if self.is_catchable(&message) => message,
            other => return other,
        };
        self.debug.error_seen = false;
        // The error is handled: forget the failing-function bookkeeping so a
        // later uncaught error reports its own location.
        self.functions.failure = failure;
        self.file_diagnostic = file_diagnostic;
        self.probe_control_error = control_error;
        let value = self.error_value(&message)?;
        if let Some(name) = error {
            if self.lg3_eval_active() {
                nested::check_write(self, name)?;
            }
            self.assign_workspace_array(name, value, true, out)?;
        }
        self.execute_statements(handler, byte, out)
    }
    pub(super) fn execute_for(
        &mut self,
        name: &str,
        values: &IterationValues,
        body: &[Statement],
        at: usize,
        byte: &mut usize,
        out: &mut Execution,
    ) -> Result<Flow> {
        if self.lg3_eval_active() {
            nested::check_write(self, name)?;
        }
        // A threaded parfor worker records sliced writes and reductions per
        // statement, which the compiled slot loops would bypass.
        use super::slot_loops::ForRun;
        let first = if self
            .parfor_record
            .as_deref()
            .is_none_or(|recorder| !recorder.records_in(body))
        {
            match super::slot_loops::run_for(self, name, values, body, at, byte, out) {
                Ok(ForRun::Done) => {
                    super::parfor::commit_serial_slot_note();
                    return Ok(Flow::Next);
                }
                Ok(ForRun::Resume(first)) => first,
                Err(err) => {
                    super::parfor::disarm_serial_slot_note();
                    return Err(err);
                }
            }
        } else {
            0
        };
        // A nested `for` in the interpreted body must not claim the parfor slot path.
        super::parfor::disarm_serial_slot_note();
        for_iterations(self, name, values, first, body, &[], None, at, byte, out)
    }
}

fn parfor_worker_limit(
    value: Value,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Option<usize>> {
    let err = || {
        "The maximum number of workers in a parfor statement must be a non-negative integer."
            .to_string()
    };
    let m = value.matrix(cancel).map_err(|_| err())?;
    let Ok(v) = m.as_scalar() else {
        return Err(err());
    };
    if v.is_infinite() && v.is_sign_positive() {
        return Ok(None);
    }
    if !v.is_finite() || v < 0.0 || v.fract() != 0.0 {
        return Err(err());
    }
    Ok(Some(if v >= usize::MAX as f64 {
        usize::MAX
    } else {
        v as usize
    }))
}

/// The `for` iterations; `clear` names are removed before every iteration
/// (parfor temporaries; empty for a plain `for`).
#[allow(clippy::too_many_arguments)]
fn for_iterations(
    engine: &mut Engine,
    name: &str,
    values: &IterationValues,
    first: usize,
    body: &[Statement],
    clear: &[String],
    reseed: Option<(u32, usize)>,
    at: usize,
    byte: &mut usize,
    out: &mut Execution,
) -> Result<Flow> {
    if values.count() == 0 {
        engine.assign_workspace_array(
            name,
            values.empty(engine)?.array(&engine.cancel)?,
            true,
            out,
        )?;
    }
    for i in first..values.count() {
        engine
            .control_step(at, byte)
            .or_else(|error| super::debugger::debug_pause(engine, error, out))?;
        if let Some((base_seed, start_idx)) = reseed {
            engine
                .random
                .seed(super::parfor::iteration_seed(base_seed, start_idx + i));
        }
        if let IterationValues::Range {
            start,
            step,
            character: false,
            ..
        } = values
        {
            let value = start + step * i as f64;
            // Reuse only an exclusively owned scalar. A captured alias or
            // desktop snapshot forces ordinary copy-on-write assignment.
            let reused = engine
                .variables
                .get_mut(name)
                .is_some_and(|m| m.len() == 1 && m.write_unique(&[(0, value)]));
            if !reused {
                engine.assign_workspace_array(name, Matrix::scalar(value).into(), true, out)?;
            }
        } else {
            let value = values.column(i, engine)?;
            engine.assign_workspace_array(name, value.array(&engine.cancel)?, true, out)?;
        }
        for temp in clear {
            engine.remove_array(temp);
        }
        match engine.execute_statements(body, byte, out)? {
            Flow::Break => break,
            Flow::Return => return Ok(Flow::Return),
            _ => (),
        }
    }
    Ok(Flow::Next)
}

/// Classifier temporaries of a `parfor` body, or none inside nested-function
/// frames and `evalin` (shared variables keep plain `for` rules there).
fn parfor_temporaries(engine: &Engine, vars: &super::parfor_classify::ParforVars) -> Vec<String> {
    if engine.lg3_eval_active() || engine.functions.lng.nested_frame().is_some() {
        return Vec::new();
    }
    vars.vars
        .iter()
        .filter(|(_, kind)| matches!(kind, super::parfor_classify::VarKind::Temporary))
        .map(|(name, _)| name.clone())
        .collect()
}

/// Serial `parfor` loop: the `for` loop, except that temporaries are cleared at
/// the start of every iteration (MATLAB: reading one set by an earlier
/// iteration is an undefined-variable error).
///
/// When every temporary's first use is an unconditional whole assignment (and
/// the body does not reseed per iteration), clearing cannot be observed. The
/// loop then runs through `execute_for` (the slot path) and the caller restores
/// the pre-loop values afterwards.
#[allow(clippy::too_many_arguments)]
pub(super) fn parfor_serial(
    engine: &mut Engine,
    name: &str,
    values: &IterationValues,
    body: &[Statement],
    temps: &[String],
    reseed: Option<(u32, usize)>,
    at: usize,
    byte: &mut usize,
    out: &mut Execution,
) -> Result<Flow> {
    // Serial fallback has the same debugger policy as threaded workers. Keep
    // one cold-path guard, including callees and keyboard, and restore on error.
    let suppressed = std::mem::replace(&mut engine.debug.suppressed, true);
    let result = if reseed.is_some() {
        for_iterations(engine, name, values, 0, body, temps, reseed, at, byte, out)
    } else if temps.is_empty() {
        engine.execute_for(name, values, body, at, byte, out)
    } else if super::parfor::temps_first_use_is_whole_assign(body, temps) {
        let _note = super::parfor::SerialSlotNote::arm();
        engine.execute_for(name, values, body, at, byte, out)
    } else {
        for_iterations(engine, name, values, 0, body, temps, None, at, byte, out)
    };
    engine.debug.suppressed = suppressed;
    result
}

#[cfg(test)]
mod tests {
    use super::super::{Engine, Limits, limits};

    fn limited(change: impl FnOnce(&mut Limits)) -> Engine {
        let mut limits = Limits::browser();
        change(&mut limits);
        Engine::with_limits(limits)
    }

    #[test]
    fn browser_limits_stop_at_one_million_steps() {
        assert_eq!(Engine::default().limits_active(), Limits::browser());
        for mut engine in [Engine::default(), Engine::with_limits(Limits::browser())] {
            let error = engine.execute("for i=1:1500000, end").unwrap_err();
            assert!(
                error.contains("Execution exceeds 1000000 statement/loop steps"),
                "{error}"
            );
            let error = engine.execute("n=0; while true, n=n+1; end").unwrap_err();
            assert!(error.contains("1000000 statement/loop steps"), "{error}");
        }
    }

    #[test]
    fn local_limits_run_past_one_million_steps_and_output_entries() {
        let mut engine = Engine::with_limits(Limits::local());
        engine.execute("s=0; for i=1:1500000, s=s+i; end").unwrap();
        assert_eq!(
            engine.variables["s"].as_scalar().unwrap(),
            1_125_000_750_000.
        );
        let n = engine.execute("n=0; while n<1200000, n=n+1; end").unwrap();
        assert!(n.output.is_empty());
        let output = engine.execute("for i=1:2500, disp(i), end").unwrap();
        assert_eq!(output.output.len(), 2500);
    }

    #[test]
    fn limit_errors_name_the_active_value() {
        let mut engine = limited(|l| l.steps = Some(1000));
        let error = engine.execute("for i=1:2000, end").unwrap_err();
        assert!(
            error.contains("Execution exceeds 1000 statement/loop steps"),
            "{error}"
        );
        // A script cannot catch a run limit, whatever its value.
        let error = engine
            .execute("try, n=0; while true, n=n+1; end, catch, caught=1; end")
            .unwrap_err();
        assert!(error.contains("1000 statement/loop steps"), "{error}");
        assert!(!engine.variables.contains_key("caught"));

        let mut engine = limited(|l| l.output_entries = Some(3));
        let error = engine.execute("for i=1:5, disp(i), end").unwrap_err();
        assert!(
            error.contains("Execution output exceeds 3 entries or 2 MiB"),
            "{error}"
        );
        let mut engine = limited(|l| {
            l.output_entries = None;
            l.output_bytes = Some(1024 * 1024);
        });
        let error = engine
            .execute("x = repmat('x', 1, 60000); for i=1:40, disp(x), end")
            .unwrap_err();
        assert!(error.contains("Execution output exceeds 1 MiB;"), "{error}");

        let mut engine = limited(|l| l.evaluation_units = Some(256 * 1024));
        let error = engine.execute("x = zeros(1, 300000);").unwrap_err();
        assert!(
            error.contains("Statement exceeds its 2 MiB evaluation budget"),
            "{error}"
        );
        engine.execute("x = zeros(1, 200000);").unwrap();

        let mut engine = limited(|l| l.loop_bytes = Some(1024 * 1024));
        let error = engine
            .execute("A = zeros(4, 200000); for c = A, end")
            .unwrap_err();
        assert!(
            error.ends_with("Active for-loop inputs exceed 1 MiB"),
            "{error}"
        );
    }

    #[test]
    fn local_memory_guards_follow_physical_ram() {
        let gib = 1024 * 1024 * 1024;
        let local = limits::local_for_memory(Some(16 * gib));
        assert_eq!(local.steps, None);
        assert_eq!(local.output_entries, None);
        assert_eq!(local.output_bytes, None);
        assert_eq!(local.evaluation_units, Some(gib as usize));
        assert_eq!(local.loop_bytes, Some(8 * gib as usize));
        // The memory budget is half the RAM, capped at 4 GiB.
        assert_eq!(limits::memory_bytes(&local), 4 * gib as usize);
        let small = limits::local_for_memory(Some(4 * gib));
        assert_eq!(limits::memory_bytes(&small), 2 * gib as usize);
        // Unknown or small RAM keeps today's guards.
        let browser = Limits::browser();
        for memory in [None, Some(64 * 1024 * 1024)] {
            let local = limits::local_for_memory(memory);
            assert_eq!(local.evaluation_units, browser.evaluation_units);
            assert_eq!(local.loop_bytes, browser.loop_bytes);
            assert_eq!(limits::memory_bytes(&local), 256 * 1024 * 1024);
        }
        assert_eq!(
            limits::meminfo_total("MemTotal:       16303364 kB\nMemFree: 1 kB\n"),
            Some(16_303_364 * 1024)
        );
        assert_eq!(limits::meminfo_total("MemFree: 1 kB\n"), None);
        if cfg!(any(target_os = "linux", windows, target_os = "macos")) {
            assert!(limits::physical_memory().is_some());
        }
    }
}
