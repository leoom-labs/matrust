//! Stateflow event delivery and bounded discrete super-steps.
use super::model::{ChartModel, EventScope, UnstableBehavior};
use crate::blocksim::block::R;
use crate::syntax::{Expr, Statement, StatementKind};
use std::sync::Arc;

pub const MAX_EVENT_DEPTH: usize = 32;
pub const MAX_SUPER_STEPS: u32 = 10_000;

#[derive(Clone, Debug)]
pub(super) struct EventConfig {
    pub iterations: Option<(u32, UnstableBehavior)>,
    pub outputs: Vec<String>,
    pub emitted: Vec<bool>,
    pub depth: usize,
}

impl EventConfig {
    pub fn new(chart: &ChartModel) -> R<Self> {
        if chart.enable_non_terminal_states
            && !(1..=MAX_SUPER_STEPS).contains(&chart.non_terminal_max_iterations)
        {
            return Err(format!(
                "NonTerminalMaxIterations must be in 1..={MAX_SUPER_STEPS}"
            ));
        }
        let outputs: Vec<_> = chart
            .output_events()
            .iter()
            .map(|e| e.name.clone())
            .collect();
        Ok(Self {
            iterations: chart.enable_non_terminal_states.then_some((
                chart.non_terminal_max_iterations,
                chart.non_terminal_unstable_behavior,
            )),
            emitted: vec![false; outputs.len()],
            outputs,
            depth: 0,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) enum Action {
    Script(Vec<Statement>),
    Send(String, Option<usize>),
}
pub(super) type Actions = Arc<[Action]>;

fn target_path(expr: &Expr) -> R<String> {
    match expr {
        Expr::Name(name) => Ok(name.clone()),
        Expr::Field(parent, name) => Ok(format!("{}/{name}", target_path(parent)?)),
        _ => Err("send requires a state path".into()),
    }
}

pub(super) fn compile_actions<'a>(
    chart: &ChartModel,
    paths: &[String],
    stmts: impl Iterator<Item = &'a Statement>,
) -> R<Actions> {
    let mut result = Vec::new();
    let mut script = Vec::new();
    for stmt in stmts {
        let event = if let StatementKind::Evaluate(ev) = &stmt.kind
            && ev.targets.is_empty()
            && ev.indexed_target.is_none()
            && ev.path_target.is_none()
            && ev.list_target.is_none()
        {
            match &ev.expr {
                Expr::Name(name) if chart.event_by_name(name).is_some() => Some((name, None)),
                Expr::Call(name, args) if name == "send" => match args.as_slice() {
                    [Expr::Name(event)] => Some((event, None)),
                    [Expr::Name(event), dest] => {
                        let path = target_path(dest)?;
                        let mut matches = paths.iter().enumerate().filter(|(_, p)| {
                            p.as_str() == path || p.rsplit('/').next() == Some(path.as_str())
                        });
                        let (idx, _) = matches
                            .next()
                            .ok_or_else(|| format!("unknown send destination {path}"))?;
                        if matches.next().is_some() {
                            return Err(format!("ambiguous send destination {path}"));
                        }
                        Some((event, Some(idx)))
                    }
                    _ => return Err("expected send(event) or send(event,state)".into()),
                },
                _ => None,
            }
        } else {
            None
        };
        if let Some((name, dest)) = event {
            let event = chart
                .event_by_name(name)
                .ok_or_else(|| format!("undeclared event {name}"))?;
            if event.scope == EventScope::Input
                || (event.scope == EventScope::Output && dest.is_some())
            {
                return Err(format!("invalid broadcast of event {name}"));
            }
            if !script.is_empty() {
                result.push(Action::Script(std::mem::take(&mut script)));
            }
            result.push(Action::Send(name.clone(), dest));
        } else {
            script.push(stmt.clone());
        }
    }
    if !script.is_empty() {
        result.push(Action::Script(script));
    }
    Ok(result.into())
}
