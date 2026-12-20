//! Bounded depth-first traversal of connective junctions.
use super::model::{ChartModel, JunctionType, SfId};
use super::runtime::CompiledTransition;
use crate::blocksim::block::R;
use crate::blocksim::blocks::s5_chart::ChartEngine;
use std::collections::HashMap;

/// Hard upper bound on junction transitions examined in one chart step
/// (prevents infinite loops in connective-junction flow graphs).
pub const MAX_JUNCTION_STEPS: usize = 10_000;

/// Outcome of resolving a transition's destination endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JunctionOutcome {
    /// Complete valid transition path terminating at state `destination`,
    /// carrying the indices of transitions along the path whose `/t` actions
    /// should execute in order after exiting source states.
    ToState {
        destination: SfId,
        transition_indices: Vec<usize>,
    },
    /// Valid flow-chart path terminating at a connective junction with no
    /// outgoing state destination (no state change; `{c}` already ran).
    TerminatedAtJunction,
    /// Dead-end branch: caller should backtrack and try the next sibling
    /// outgoing transition (`{c}` is not rolled back; `/t` never ran).
    Backtrack,
}

pub fn check_supported(chart: &ChartModel) -> R<()> {
    for j in chart
        .junctions
        .iter()
        .filter(|j| j.kind == JunctionType::History)
    {
        if chart
            .transitions
            .iter()
            .any(|t| t.source == Some(j.id) || t.destination == Some(j.id))
        {
            return Err("history markers cannot be transition endpoints".into());
        }
    }
    Ok(())
}

/// Each stack frame records the incoming segment and the next sibling to try.
/// Popping a frame discards its deferred action, leaving condition effects intact.
pub fn resolve_endpoint(
    first: usize,
    transitions: &[CompiledTransition],
    outgoing: &HashMap<SfId, Vec<usize>>,
    engine: &mut ChartEngine,
    event: Option<&str>,
    remaining: &mut usize,
) -> R<JunctionOutcome> {
    let mut path = vec![(first, 0usize)];
    while let Some((incoming, next)) = path.last_mut() {
        let destination = transitions[*incoming]
            .destination
            .ok_or("Stateflow transition has no destination")?;
        let Some(edges) = outgoing.get(&destination) else {
            return Ok(JunctionOutcome::ToState {
                destination,
                transition_indices: path.into_iter().map(|(i, _)| i).collect(),
            });
        };
        if edges.is_empty() {
            return Ok(JunctionOutcome::TerminatedAtJunction);
        }
        let Some(&idx) = edges.get(*next) else {
            path.pop();
            continue;
        };
        *next += 1;
        *remaining = remaining.checked_sub(1).ok_or_else(|| {
            format!("Stateflow exceeded MAX_JUNCTION_STEPS ({MAX_JUNCTION_STEPS})")
        })?;
        let edge = &transitions[idx];
        if !edge.matches_event(event) {
            continue;
        }
        if let Some(guard) = &edge.condition
            && !engine.eval_guard(guard)?
        {
            continue;
        }
        engine.run_action(&edge.condition_action)?;
        path.push((idx, 0));
    }
    Ok(JunctionOutcome::Backtrack)
}
