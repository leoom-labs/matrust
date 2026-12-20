//! Stateflow transition guards and per-activation temporal counters.
use super::label::{OnTrigger, StateActionKind, StateLabel, TransitionLabel};
use super::model::{ChartModel, SfId};
use crate::blocksim::block::R;
use crate::syntax::{Expr, PathStep, Statement, StatementKind};
use std::collections::HashSet;

/// Stateflow temporal logic operator names implemented in `s5g`.
pub const TEMPORAL_OPERATORS: [&str; 5] = ["after", "before", "at", "every", "temporalCount"];

use crate::blocksim::blocks::s5_chart::ChartEngine;
use std::collections::HashMap;

#[derive(Clone, Debug)]
struct Counter {
    slot: String,
    op: String,
    unit: String,
    threshold: f64,
    scale: Option<f64>,
    count: u64,
    entered: Option<f64>,
    hits: u64,
}

#[derive(Clone, Debug, Default)]
pub struct TemporalState {
    by_state: HashMap<SfId, Vec<Counter>>,
}

impl Counter {
    fn publish(&self, t: f64, start: f64, hit: bool, engine: &mut ChartEngine) -> R<()> {
        let elapsed = self
            .scale
            .map_or(self.count as f64, |scale| (t - start) * scale);
        let tol = self.scale.map_or(0., |scale| {
            8. * f64::EPSILON * t.abs().max(start.abs()).max(1.) * scale
        });
        let reached = elapsed + tol >= self.threshold;
        let value = match self.op.as_str() {
            "temporalCount" => (elapsed + tol).floor(),
            "after" => f64::from(reached),
            "before" => f64::from(!reached),
            "at" => {
                f64::from((self.scale.is_some() || hit) && (elapsed - self.threshold).abs() <= tol)
            }
            "every" => f64::from(if self.scale.is_some() {
                let multiple = (elapsed / self.threshold).round();
                multiple >= 1. && (elapsed - multiple * self.threshold).abs() <= tol
            } else {
                hit && self.count > 0 && self.count.is_multiple_of(self.threshold as u64)
            }),
            _ => unreachable!(),
        };
        engine.set_scalar(&self.slot, value)
    }
}

impl TemporalState {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn reset(&mut self) {
        for counter in self.by_state.values_mut().flatten() {
            counter.entered = None;
        }
    }
    pub fn on_state_enter(&mut self, id: SfId, t: f64, engine: &mut ChartEngine) -> R<()> {
        if let Some(counters) = self.by_state.get_mut(&id) {
            for c in counters {
                c.entered = Some(t);
                c.count = 0;
                c.hits = 0;
                c.publish(t, t, false, engine)?;
            }
        }
        Ok(())
    }
    pub fn on_state_exit(&mut self, id: SfId) {
        if let Some(counters) = self.by_state.get_mut(&id) {
            for c in counters {
                c.entered = None;
            }
        }
    }
    pub(super) fn next_hit(&self, after: f64) -> Option<f64> {
        self.by_state
            .values()
            .flatten()
            .filter_map(|c| {
                let start = c.entered?;
                let period = c.threshold / c.scale?;
                if period <= 0. {
                    return None;
                }
                let n = if c.op == "every" || c.op == "temporalCount" {
                    ((after - start) / period).floor() + 1.
                } else {
                    1.
                };
                let hit = start + n * period;
                (hit > after && hit.is_finite()).then_some(hit)
            })
            .min_by(f64::total_cmp)
    }
    pub(super) fn on_step(
        &mut self,
        t: f64,
        event: Option<&str>,
        engine: &mut ChartEngine,
        nested: bool,
        receives: impl Fn(SfId) -> bool,
    ) -> R<()> {
        for (&id, counters) in &mut self.by_state {
            let delivered = receives(id);
            for c in counters {
                let Some(start) = c.entered else { continue };
                let hit = delivered && event.unwrap_or("tick") == c.unit;
                // One hit bit per synchronous dispatch, bounded by MAX_EVENT_DEPTH.
                c.hits = if nested { c.hits << 1 } else { 0 } | u64::from(hit);
                if hit {
                    c.count = c.count.saturating_add(1);
                }
                c.publish(t, start, hit, engine)?;
            }
        }
        Ok(())
    }
    pub(super) fn resume(&mut self, t: f64, engine: &mut ChartEngine) -> R<()> {
        for c in self.by_state.values_mut().flatten() {
            let Some(start) = c.entered else { continue };
            c.hits >>= 1;
            c.publish(t, start, c.hits & 1 != 0, engine)?;
        }
        Ok(())
    }
    pub(super) fn bind(&mut self, chart: &ChartModel, src: Option<SfId>, expr: &mut Expr) -> R<()> {
        match expr {
            Expr::Call(op, args)
                if TEMPORAL_OPERATORS.contains(&op.as_str())
                    && !chart.data.iter().any(|d| d.name == *op) =>
            {
                let id = src
                    .filter(|id| chart.states.iter().any(|s| s.id == *id))
                    .ok_or("temporal guard requires a source state")?;
                let (threshold, unit) = match args.as_slice() {
                    [Expr::Name(unit)] if op == "temporalCount" => (1., unit),
                    [Expr::Number(n), Expr::Name(unit)] if op != "temporalCount" => (*n, unit),
                    _ => {
                        return Err(format!(
                            "invalid {op} arguments: expected a literal threshold and event or time unit"
                        ));
                    }
                };
                let scale = match unit.as_str() {
                    "sec" => Some(1.),
                    "msec" => Some(1e3),
                    "usec" => Some(1e6),
                    "tick" => None,
                    _ if chart.events.iter().any(|ev| ev.name == *unit) => None,
                    _ => return Err(format!("unknown temporal event or unit '{unit}'")),
                };
                if !threshold.is_finite()
                    || threshold < 0.
                    || (threshold == 0. && op == "every")
                    || (scale.is_none()
                        && (threshold.fract() != 0. || threshold > 9_007_199_254_740_991.))
                {
                    return Err(format!("invalid {op} threshold"));
                }
                let counters = self.by_state.entry(id).or_default();
                let slot = format!("mrSfTime{id}_{}", counters.len());
                if chart.data.iter().any(|d| d.name == slot) {
                    return Err(format!(
                        "chart data '{slot}' conflicts with a temporal binding"
                    ));
                }
                counters.push(Counter {
                    slot: slot.clone(),
                    op: op.clone(),
                    unit: unit.clone(),
                    threshold,
                    scale,
                    count: 0,
                    entered: None,
                    hits: 0,
                });
                *expr = Expr::Name(slot);
            }
            Expr::Binary(_, a, b) => {
                self.bind(chart, src, a)?;
                self.bind(chart, src, b)?;
            }
            Expr::Unary(_, a) | Expr::Not(a) => self.bind(chart, src, a)?,
            Expr::Call(_, args) => {
                for arg in args {
                    self.bind(chart, src, arg)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

pub fn check_supported(
    chart: &ChartModel,
    states: &[StateLabel],
    transitions: &[TransitionLabel],
) -> R<()> {
    let data_names: HashSet<&str> = chart.data.iter().map(|d| d.name.as_str()).collect();
    for st in states {
        for sec in &st.sections {
            for kind in &sec.kinds {
                if let StateActionKind::On(OnTrigger::Temporal { operator, .. }) = kind {
                    return Err(format!(
                        "chart '{}': Stateflow temporal logic operator '{operator}' is not supported yet",
                        chart.name
                    ));
                }
            }
            if let Some(op) = find_temporal_in_stmts(&sec.stmts, &data_names) {
                return Err(format!(
                    "chart '{}': Stateflow temporal logic operator '{op}' is not supported yet",
                    chart.name
                ));
            }
        }
    }
    for tr in transitions {
        if let Some(op) = find_temporal_in_stmts(&tr.condition_action, &data_names)
            .or_else(|| find_temporal_in_stmts(&tr.transition_action, &data_names))
        {
            return Err(format!(
                "chart '{}': Stateflow temporal logic operator '{op}' is not supported yet",
                chart.name
            ));
        }
    }
    Ok(())
}

fn is_temporal_op(name: &str, shadowed: &HashSet<&str>) -> bool {
    !shadowed.contains(name) && TEMPORAL_OPERATORS.contains(&name)
}

fn find_temporal_in_stmts<'a>(stmts: &'a [Statement], shadowed: &HashSet<&str>) -> Option<&'a str> {
    for stmt in stmts {
        if let Some(op) = find_temporal_in_stmt(stmt, shadowed) {
            return Some(op);
        }
    }
    None
}

fn find_temporal_in_stmt<'a>(stmt: &'a Statement, shadowed: &HashSet<&str>) -> Option<&'a str> {
    match &stmt.kind {
        StatementKind::Evaluate(ev) => {
            if let Some((_, idx_args)) = &ev.indexed_target {
                for a in idx_args {
                    if let Some(op) = find_temporal_in_expr(a, shadowed) {
                        return Some(op);
                    }
                }
            }
            if let Some((_, steps)) = &ev.path_target {
                for step in steps {
                    match step {
                        PathStep::Paren(args) | PathStep::Brace(args) => {
                            for a in args {
                                if let Some(op) = find_temporal_in_expr(a, shadowed) {
                                    return Some(op);
                                }
                            }
                        }
                        PathStep::Dynamic(e) => {
                            if let Some(op) = find_temporal_in_expr(e, shadowed) {
                                return Some(op);
                            }
                        }
                        PathStep::Field(_) => {}
                    }
                }
            }
            if let Some(list) = &ev.list_target {
                for item in list.iter().flatten() {
                    if let Some(op) = find_temporal_in_expr(item, shadowed) {
                        return Some(op);
                    }
                }
            }
            find_temporal_in_expr(&ev.expr, shadowed)
        }
        StatementKind::If {
            branches,
            otherwise,
        } => {
            for br in branches {
                if let Some(op) = find_temporal_in_expr(&br.condition, shadowed)
                    .or_else(|| find_temporal_in_stmts(&br.body, shadowed))
                {
                    return Some(op);
                }
            }
            find_temporal_in_stmts(otherwise, shadowed)
        }
        StatementKind::While { condition, body } => find_temporal_in_expr(condition, shadowed)
            .or_else(|| find_temporal_in_stmts(body, shadowed)),
        StatementKind::For { values, body, .. } => find_temporal_in_expr(values, shadowed)
            .or_else(|| find_temporal_in_stmts(body, shadowed)),
        StatementKind::ParFor {
            values,
            workers,
            body,
            ..
        } => find_temporal_in_expr(values, shadowed)
            .or_else(|| {
                workers
                    .as_ref()
                    .and_then(|w| find_temporal_in_expr(w, shadowed))
            })
            .or_else(|| find_temporal_in_stmts(body, shadowed)),
        StatementKind::SerialBlock { arguments, body } => arguments
            .iter()
            .find_map(|a| find_temporal_in_expr(a, shadowed))
            .or_else(|| find_temporal_in_stmts(body, shadowed)),
        StatementKind::Try { body, handler, .. } => find_temporal_in_stmts(body, shadowed)
            .or_else(|| find_temporal_in_stmts(handler, shadowed)),
        StatementKind::Switch {
            subject,
            cases,
            otherwise,
        } => {
            if let Some(op) = find_temporal_in_expr(subject, shadowed) {
                return Some(op);
            }
            for c in cases {
                if let Some(op) = find_temporal_in_expr(&c.value, shadowed)
                    .or_else(|| find_temporal_in_stmts(&c.body, shadowed))
                {
                    return Some(op);
                }
            }
            find_temporal_in_stmts(otherwise, shadowed)
        }
        StatementKind::Function(f) => find_temporal_in_stmts(&f.body, shadowed),
        StatementKind::Declaration { .. }
        | StatementKind::Break
        | StatementKind::Continue
        | StatementKind::Return => None,
    }
}

fn find_temporal_in_expr<'a>(expr: &'a Expr, shadowed: &HashSet<&str>) -> Option<&'a str> {
    match expr {
        Expr::Call(name, args) => {
            if is_temporal_op(name, shadowed) {
                return Some(name.as_str());
            }
            args.iter().find_map(|a| find_temporal_in_expr(a, shadowed))
        }
        Expr::Unary(_, inner)
        | Expr::Not(inner)
        | Expr::Transpose(inner)
        | Expr::NonConjugateTranspose(inner)
        | Expr::Field(inner, _) => find_temporal_in_expr(inner, shadowed),
        Expr::Binary(_, lhs, rhs) | Expr::DynamicField(lhs, rhs) => {
            find_temporal_in_expr(lhs, shadowed).or_else(|| find_temporal_in_expr(rhs, shadowed))
        }
        Expr::Range(a, step, b) => find_temporal_in_expr(a, shadowed)
            .or_else(|| {
                step.as_ref()
                    .and_then(|s| find_temporal_in_expr(s, shadowed))
            })
            .or_else(|| find_temporal_in_expr(b, shadowed)),
        Expr::Matrix(rows) | Expr::CellLiteral(rows) => rows
            .iter()
            .flat_map(|r| r.iter())
            .find_map(|e| find_temporal_in_expr(e, shadowed)),
        Expr::CellContents(_, args) => args.iter().find_map(|a| find_temporal_in_expr(a, shadowed)),
        Expr::Index(base, args) | Expr::Brace(base, args) | Expr::Apply(base, args) => {
            find_temporal_in_expr(base, shadowed)
                .or_else(|| args.iter().find_map(|a| find_temporal_in_expr(a, shadowed)))
        }
        Expr::Anonymous(af) => find_temporal_in_expr(&af.body, shadowed),
        Expr::Number(_)
        | Expr::Imaginary(_)
        | Expr::Name(_)
        | Expr::NameValue(_)
        | Expr::String(_)
        | Expr::DoubleQuoted(_)
        | Expr::All
        | Expr::FunctionHandle(_) => None,
    }
}
