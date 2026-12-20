//! Stateflow chart execution runtime (stage 5 piece `s5c`).
//!
//! Executes nested exclusive (OR) and parallel (AND) Stateflow charts:
//! - first step (or `t0` with `ExecuteAtInitialization`): chart default
//!   transitions (guarded defaults in ascending `ExecutionOrder`, unconditional
//!   fallback last), `en:` actions top-down, and recursive default entry of
//!   nested OR substates;
//! - later steps: evaluate active hierarchy top-down — test outgoing
//!   transitions in ascending `ExecutionOrder`; for `E[C]{c}/t`, check event
//!   `E`, evaluate guard `[C]`, execute `{c}` immediately, resolve destination
//!   through connective junctions, then exit active states
//!   innermost-first (`ex:`), execute `/t`, and enter destination (`en:`) plus
//!   default substates; if no outgoing transition fires, run `du:` and recurse
//!   into the active substate; self-transitions exit and re-enter;
//! - shallow history restores the last direct child of an OR superstate.
//! - extension points for
//!   `s5f` (events/broadcasts/super-step), `s5g`
//!   (temporal logic), `s5h` (graphical/MATLAB functions), and `s5i`
//!   (continuous charts & zero crossings). Charts requiring unimplemented
//!   features fail cleanly at compile time with `"not supported yet"`.
use super::events::{self, Action, Actions, EventConfig};
use super::functions;
use super::junctions::{self, JunctionOutcome};
use super::label::{OnTrigger, StateActionKind, StateLabel, TransitionLabel};
use super::model::{ChartModel, ChartUpdate, Decomposition, EventScope, MAX_HIERARCHY_DEPTH, SfId};
use super::temporal::{self, TemporalState};
use crate::blocksim::block::R;
use crate::blocksim::blocks::s5_chart::ChartEngine;
use crate::blocksim::live::ActiveState;
use crate::syntax::{Expr, PathStep, Statement, StatementKind};
use std::collections::{HashMap, HashSet};

/// One compiled Stateflow state with pre-collected MATLAB action statements
/// and pre-sorted child/transition index lists.
#[derive(Clone, Debug)]
pub struct CompiledState {
    pub id: SfId,
    pub parent_id: Option<SfId>,
    pub name: String,
    /// Slash-separated state path from chart root (e.g. `"Parent/Child"`).
    pub path: String,
    pub decomposition: Decomposition,
    pub execution_order: u32,
    /// Pre-parsed statements executed on state entry (`en:`, `entry:`, combined).
    entry: Actions,
    /// Pre-parsed statements executed on state during (`du:`, `during:`, combined).
    during: Actions,
    handlers: HashMap<String, Actions>,
    /// Pre-parsed statements executed on state exit (`ex:`, `exit:`, combined).
    pub exit: Vec<Statement>,
    /// Direct child state indices (into [`ChartRuntime::states`]), sorted by
    /// ascending `(execution_order, id)`.
    pub children: Vec<usize>,
    /// Outgoing transition indices (into [`ChartRuntime::transitions`]), sorted
    /// by ascending `(execution_order, is_unconditional, id)`.
    pub outgoing: Vec<usize>,
    /// Default transition indices owned by this composite state, sorted by
    /// `(is_unconditional, execution_order, id)`.
    pub defaults: Vec<usize>,
}

/// One compiled Stateflow transition (`E[C]{c}/t`).
#[derive(Clone, Debug)]
pub struct CompiledTransition {
    pub id: SfId,
    pub parent_id: Option<SfId>,
    pub source: Option<SfId>,
    pub destination: Option<SfId>,
    pub execution_order: u32,
    pub events: Vec<String>,
    pub condition: Option<Expr>,
    pub condition_action: Vec<Statement>,
    pub transition_action: Vec<Statement>,
}

impl CompiledTransition {
    /// True when the transition has neither an event trigger nor a `[C]` guard.
    pub fn is_unconditional(&self) -> bool {
        self.events.is_empty() && self.condition.is_none()
    }

    /// True when this transition's event trigger matches `active_event`.
    ///
    /// - Untriggered transitions (`events.is_empty()`) match any wakeup.
    /// - Event-triggered transitions match when `active_event` names one of
    ///   their events (`s5f`), or during an implicit step (`None`) only for
    ///   the implicit `tick` event.
    pub fn matches_event(&self, active_event: Option<&str>) -> bool {
        if self.events.is_empty() {
            return true;
        }
        match active_event {
            Some(ev) => self.events.iter().any(|e| e == ev),
            None => self.events.iter().any(|e| e == "tick"),
        }
    }
}

/// Execution context for one chart step (extension point for `s5f` events and
/// `s5i` continuous major/minor steps).
#[derive(Clone, Copy, Debug)]
pub struct StepContext<'a> {
    pub t: f64,
    pub major: bool,
    /// Currently active event (`None` = implicit wakeup / `tick`).
    pub active_event: Option<&'a str>,
}

impl<'a> StepContext<'a> {
    pub fn implicit(t: f64) -> Self {
        Self {
            t,
            major: true,
            active_event: None,
        }
    }
}

/// Compiled, executable Stateflow chart runtime.
#[derive(Clone, Debug)]
pub struct ChartRuntime {
    chart_name: String,
    function_source: String,
    continuous: bool,
    decomposition: Decomposition,
    states: Vec<CompiledState>,
    state_by_id: HashMap<SfId, usize>,
    transitions: Vec<CompiledTransition>,
    junction_edges: HashMap<SfId, Vec<usize>>,
    remaining_edges: usize,
    root_states: Vec<usize>,
    root_defaults: Vec<usize>,
    initialized: bool,
    membership: Vec<Option<String>>,
    history: HashMap<SfId, Option<SfId>>,
    is_active: Vec<bool>,
    active_list: Vec<ActiveState>,
    temporal: TemporalState,
    events: EventConfig,
    generation: Vec<u64>,
}

impl ChartRuntime {
    /// Compiles a validated [`ChartModel`] and its pre-parsed state/transition
    /// labels into an executable [`ChartRuntime`].
    ///
    /// Rejects features scheduled for later stage-5 pieces (`s5d`..`s5i`) with
    /// explicit `"not supported yet"` errors naming the feature.
    pub fn compile(
        chart: &ChartModel,
        parsed_states: &[StateLabel],
        parsed_transitions: &[TransitionLabel],
    ) -> R<Self> {
        // 1. Validate unsupported later-piece features up front.
        junctions::check_supported(chart)?;
        let function_source = functions::compile(chart, parsed_transitions)?;
        temporal::check_supported(chart, parsed_states, parsed_transitions)?;

        let continuous = chart.chart_update == ChartUpdate::Continuous;
        if continuous && (!chart.events.is_empty() || chart.enable_non_terminal_states) {
            return Err(
                "continuous charts with broadcasts or super-steps are not supported yet".into(),
            );
        }
        let events = EventConfig::new(chart)?;
        check_no_broadcasts(chart, parsed_states, parsed_transitions)?;

        // 2. Build state lookup table and check history markers.
        let mut state_by_id: HashMap<SfId, usize> = HashMap::with_capacity(chart.states.len());
        for (idx, st) in chart.states.iter().enumerate() {
            state_by_id.insert(st.id, idx);
        }

        let mut history = HashMap::new();
        for j in &chart.junctions {
            if j.kind == super::model::JunctionType::History {
                let parent = j.parent_id.ok_or("history requires an OR superstate")?;
                let idx = *state_by_id.get(&parent).ok_or("missing history parent")?;
                if chart.states[idx].decomposition != Decomposition::ExclusiveOr
                    || history.insert(parent, None).is_some()
                {
                    return Err("history requires a single marker per OR superstate".into());
                }
            }
        }
        for tr in &chart.transitions {
            if tr.destination.is_none() {
                return Err(format!(
                    "chart '{}': transition {} has no destination",
                    chart.name, tr.id
                ));
            }
        }

        // 4. Construct compiled states with slash-separated paths.
        let paths: Vec<_> = chart
            .states
            .iter()
            .map(|st| build_state_path(chart, &state_by_id, parsed_states, st.id))
            .collect();
        let mut states: Vec<CompiledState> = Vec::with_capacity(chart.states.len());
        for (st, parsed) in chart.states.iter().zip(parsed_states) {
            let name = if parsed.name.is_empty() {
                st.name.clone()
            } else {
                parsed.name.clone()
            };
            let path = paths[states.len()].clone();
            let mut handlers = HashMap::new();
            for sec in &parsed.sections {
                for kind in &sec.kinds {
                    if let StateActionKind::On(OnTrigger::Event(ev)) = kind {
                        if ev != "tick" && chart.event_by_name(ev).is_none() {
                            return Err(format!("undeclared event in on {ev}"));
                        }
                        if !handlers.contains_key(ev) {
                            handlers.insert(
                                ev.clone(),
                                events::compile_actions(chart, &paths, parsed.on_event_stmts(ev))?,
                            );
                        }
                    }
                }
            }
            states.push(CompiledState {
                id: st.id,
                parent_id: st.parent_id,
                name,
                path,
                decomposition: st.decomposition,
                execution_order: st.execution_order,
                entry: events::compile_actions(chart, &paths, parsed.entry_stmts())?,
                during: events::compile_actions(chart, &paths, parsed.during_stmts())?,
                handlers,
                exit: parsed.exit_stmts().cloned().collect(),
                children: Vec::new(),
                outgoing: Vec::new(),
                defaults: Vec::new(),
            });
        }

        let mut root_states: Vec<usize> = Vec::new();
        for idx in 0..states.len() {
            match states[idx].parent_id {
                None => root_states.push(idx),
                Some(pid) => {
                    if let Some(&pidx) = state_by_id.get(&pid) {
                        states[pidx].children.push(idx);
                    }
                }
            }
        }
        let state_keys: Vec<(u32, SfId)> =
            states.iter().map(|s| (s.execution_order, s.id)).collect();
        root_states.sort_by_key(|&i| state_keys[i]);
        for st in &mut states {
            st.children.sort_by_key(|&i| state_keys[i]);
        }

        // 5. Construct compiled transitions and index outgoing/default lists.
        let mut temporal = TemporalState::new();
        let mut membership = vec![None; states.len()];
        let mut transitions: Vec<CompiledTransition> = Vec::with_capacity(chart.transitions.len());
        let mut junction_edges: HashMap<_, Vec<usize>> =
            chart.junctions.iter().map(|j| (j.id, Vec::new())).collect();
        let mut root_defaults: Vec<usize> = Vec::new();
        for (idx, (tr, parsed)) in chart.transitions.iter().zip(parsed_transitions).enumerate() {
            let mut condition = parsed.condition.clone();
            if let Some(expr) = &mut condition {
                temporal.bind(chart, tr.source, expr)?;
                super::hierarchy::bind_membership(expr, &states, &mut membership)?;
            }
            transitions.push(CompiledTransition {
                id: tr.id,
                parent_id: tr.parent_id,
                source: tr.source,
                destination: tr.destination,
                execution_order: tr.execution_order,
                events: parsed.events.clone(),
                condition,
                condition_action: parsed.condition_action.clone(),
                transition_action: parsed.transition_action.clone(),
            });
            match tr.source {
                Some(src_id) => {
                    if let Some(&sidx) = state_by_id.get(&src_id) {
                        states[sidx].outgoing.push(idx);
                    } else if let Some(edges) = junction_edges.get_mut(&src_id) {
                        edges.push(idx);
                    } else {
                        return Err(format!("unknown transition source {src_id}"));
                    }
                }
                None => match tr.parent_id {
                    None => root_defaults.push(idx),
                    Some(pid) => {
                        if let Some(&pidx) = state_by_id.get(&pid) {
                            states[pidx].defaults.push(idx);
                        }
                    }
                },
            }
        }

        // Default transitions: guarded in ascending ExecutionOrder, unconditional fallback last.
        root_defaults.sort_by_key(|&i| {
            let t = &transitions[i];
            (t.is_unconditional(), t.execution_order, t.id)
        });
        for st in &mut states {
            st.defaults.sort_by_key(|&i| {
                let t = &transitions[i];
                (t.is_unconditional(), t.execution_order, t.id)
            });
            st.outgoing.sort_by_key(|&i| {
                let t = &transitions[i];
                (t.execution_order, t.is_unconditional(), t.id)
            });
        }

        if chart.decomposition == Decomposition::ExclusiveOr
            && !states.is_empty()
            && root_defaults.is_empty()
        {
            return Err(format!(
                "chart '{}': chart has states but no chart-level default transition",
                chart.name
            ));
        }

        for edges in junction_edges.values_mut() {
            edges.sort_by_key(|&i| {
                (
                    transitions[i].is_unconditional(),
                    transitions[i].execution_order,
                    transitions[i].id,
                )
            });
        }
        for slot in membership.iter().flatten() {
            if chart.data.iter().any(|d| &d.name == slot) {
                return Err(format!(
                    "chart data '{slot}' conflicts with an active-state binding"
                ));
            }
        }
        let n_states = states.len();
        Ok(Self {
            function_source,
            continuous,
            chart_name: chart.name.clone(),
            decomposition: chart.decomposition,
            states,
            state_by_id,
            transitions,
            junction_edges,
            remaining_edges: junctions::MAX_JUNCTION_STEPS,
            root_states,
            root_defaults,
            initialized: false,
            membership,
            history,
            is_active: vec![false; n_states],
            active_list: Vec::new(),
            temporal,
            events,
            generation: vec![0; n_states],
        })
    }

    /// Resets dynamic execution state for a fresh simulation run.
    pub fn reset(&mut self) {
        self.initialized = false;
        for saved in self.history.values_mut() {
            *saved = None;
        }
        self.is_active.fill(false);
        self.active_list.clear();
        self.events.emitted.fill(false);
        self.events.depth = 0;
        self.generation.fill(0);
        self.temporal.reset();
    }

    pub fn decomposition(&self) -> Decomposition {
        self.decomposition
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty() && self.root_defaults.is_empty()
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Currently active states in top-down (parent-before-child) order.
    pub fn active_states(&self) -> &[ActiveState] {
        &self.active_list
    }

    /// True if state `id` is currently active (`in(State)` primitive for `s5d`).
    pub fn is_state_active(&self, id: SfId) -> bool {
        self.state_by_id
            .get(&id)
            .is_some_and(|&idx| self.is_active[idx])
    }

    pub fn root_states(&self) -> &[usize] {
        &self.root_states
    }

    pub fn states(&self) -> &[CompiledState] {
        &self.states
    }

    pub fn transitions(&self) -> &[CompiledTransition] {
        &self.transitions
    }

    /// Executes initial entry (chart default transition(s), `en:`, and nested
    /// default substates). Safe to call directly for `ExecuteAtInitialization`.
    pub fn initialize(&mut self, engine: &mut ChartEngine, ctx: StepContext<'_>) -> R<()> {
        if self.is_empty() || self.initialized {
            return Ok(());
        }
        self.remaining_edges = junctions::MAX_JUNCTION_STEPS;
        if !self.function_source.is_empty() {
            crate::engine::user_functions::sf_function_scope(
                engine.engine_mut(),
                &self.function_source,
            )?;
        }
        for slot in self.membership.iter().flatten() {
            engine.set_scalar(slot, 0.)?;
        }
        self.enter_default(None, engine, ctx, 0)?;
        self.initialized = true;
        self.rebuild_active_list();
        Ok(())
    }

    /// Executes one chart step: initializes on the first step, or evaluates
    /// active states top-down on subsequent steps.
    pub fn step(&mut self, engine: &mut ChartEngine, ctx: StepContext<'_>) -> R<()> {
        if self.is_empty() {
            return Ok(());
        }
        if !self.initialized {
            self.initialize(engine, ctx)?;
            if self.events.iterations.is_none() || self.states.is_empty() {
                return Ok(());
            }
        } else {
            self.remaining_edges = junctions::MAX_JUNCTION_STEPS;
            if self.states.is_empty() {
                return self.enter_default(None, engine, ctx, 0);
            }
            self.temporal
                .on_step(ctx.t, ctx.active_event, engine, false, |_| true)?;
        }
        let limit = self.events.iterations.map_or(1, |v| v.0);
        for i in 0..limit {
            if !self.dispatch(engine, ctx, None)? {
                break;
            }
            if i + 1 == limit
                && matches!(
                    self.events.iterations,
                    Some((_, super::model::UnstableBehavior::ThrowError))
                )
            {
                return Err(format!(
                    "Stateflow super-step hit NonTerminalMaxIterations ({limit})"
                ));
            }
        }
        self.rebuild_active_list();
        Ok(())
    }

    pub(crate) fn next_time_hit(&self, after: f64) -> Option<f64> {
        self.temporal.next_hit(after)
    }

    pub(crate) fn evaluate_mode(&self, engine: &mut ChartEngine) -> R<()> {
        for active in &self.active_list {
            let state = &self.states[self.state_by_id[&active.id]];
            for action in state.during.iter() {
                match action {
                    Action::Script(stmts) => engine.run_action(stmts)?,
                    Action::Send(..) => {
                        return Err(
                            "continuous chart cannot broadcast during derivative evaluation".into(),
                        );
                    }
                }
            }
        }
        Ok(())
    }

    pub fn clear_outputs(&mut self) {
        self.events.emitted.fill(false);
    }
    pub fn output_events(&self) -> &[bool] {
        &self.events.emitted
    }

    fn dispatch(
        &mut self,
        engine: &mut ChartEngine,
        ctx: StepContext<'_>,
        target: Option<usize>,
    ) -> R<bool> {
        if let Some(idx) = target {
            return if self.is_active[idx] {
                self.step_state(idx, engine, ctx)
            } else {
                Ok(false)
            };
        }
        let mut changed = false;
        for i in 0..self.root_states.len() {
            let idx = self.root_states[i];
            if self.is_active[idx] {
                changed |= self.step_state(idx, engine, ctx)?;
                if self.decomposition == Decomposition::ExclusiveOr {
                    break;
                }
            }
        }
        Ok(changed)
    }

    fn run_actions(
        &mut self,
        idx: usize,
        actions: Actions,
        engine: &mut ChartEngine,
        ctx: StepContext<'_>,
    ) -> R<bool> {
        let generation = self.generation[idx];
        for action in actions.iter() {
            match action {
                Action::Script(stmts) => engine.run_action(stmts)?,
                Action::Send(event, target) => {
                    if let Some(port) = self.events.outputs.iter().position(|name| name == event) {
                        self.events.emitted[port] = true;
                        continue;
                    }
                    if self.events.depth >= events::MAX_EVENT_DEPTH {
                        return Err("Stateflow exceeded MAX_EVENT_DEPTH".into());
                    }
                    self.events.depth += 1;
                    let nested = StepContext {
                        active_event: Some(event),
                        ..ctx
                    };
                    let result = self
                        .temporal
                        .on_step(ctx.t, Some(event), engine, true, |mut id| {
                            let Some(target) = target else { return true };
                            while let Some(&i) = self.state_by_id.get(&id) {
                                if i == *target {
                                    return true;
                                }
                                let Some(parent) = self.states[i].parent_id else {
                                    break;
                                };
                                id = parent;
                            }
                            false
                        })
                        .and_then(|()| self.dispatch(engine, nested, *target));
                    self.events.depth -= 1;
                    result?;
                    self.temporal.resume(ctx.t, engine)?;
                    if !self.is_active[idx] || self.generation[idx] != generation {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }

    /// Evaluates active state `state_idx` top-down: outgoing transitions in
    /// ascending `ExecutionOrder` first; if none fires, runs `du:` then
    /// recurses into the active substate (if any).
    fn step_state(
        &mut self,
        state_idx: usize,
        engine: &mut ChartEngine,
        ctx: StepContext<'_>,
    ) -> R<bool> {
        let generation = self.generation[state_idx];
        for inner in [false, true] {
            if inner && !self.continuous {
                if !self.run_actions(
                    state_idx,
                    self.states[state_idx].during.clone(),
                    engine,
                    ctx,
                )? {
                    return Ok(true);
                }
                if let Some(actions) = self.states[state_idx]
                    .handlers
                    .get(ctx.active_event.unwrap_or("tick"))
                    .cloned()
                    && !self.run_actions(state_idx, actions, engine, ctx)?
                {
                    return Ok(true);
                }
            }
            for i in 0..self.states[state_idx].outgoing.len() {
                let tr_idx = self.states[state_idx].outgoing[i];
                let edge = &self.transitions[tr_idx];
                let src = self.states[state_idx].id;
                if inner
                    != (edge.parent_id == Some(src)
                        || edge.destination.is_some_and(|d| self.is_ancestor(src, d)))
                {
                    continue;
                }
                if !self.transitions[tr_idx].matches_event(ctx.active_event) {
                    continue;
                }
                if let Some(cond) = &self.transitions[tr_idx].condition
                    && !engine.eval_guard(cond)?
                {
                    continue;
                }
                // Condition matched: execute `{c}` immediately before validating
                // the destination path.
                engine.run_action(&self.transitions[tr_idx].condition_action)?;
                let outcome = junctions::resolve_endpoint(
                    tr_idx,
                    &self.transitions,
                    &self.junction_edges,
                    engine,
                    ctx.active_event,
                    &mut self.remaining_edges,
                )?;
                match outcome {
                    JunctionOutcome::Backtrack => continue,
                    JunctionOutcome::TerminatedAtJunction => return Ok(false),
                    JunctionOutcome::ToState {
                        destination,
                        transition_indices,
                    } => {
                        let src_id = self.states[state_idx].id;
                        self.execute_state_transition(
                            src_id,
                            destination,
                            &transition_indices,
                            engine,
                            ctx,
                        )?;
                        return Ok(true);
                    }
                }
            }
        }
        let mut changed = false;
        for i in 0..self.states[state_idx].children.len() {
            let child = self.states[state_idx].children[i];
            if self.is_active[child] {
                changed |= self.step_state(child, engine, ctx)?;
                if !self.is_active[state_idx]
                    || self.generation[state_idx] != generation
                    || self.states[state_idx].decomposition == Decomposition::ExclusiveOr
                {
                    break;
                }
            }
        }
        Ok(changed)
    }

    /// Commits a validated state-to-state transition `src_id -> dst_id`:
    /// 1. Exit active states under the transition scope, innermost first (`ex:`).
    /// 2. Execute accumulated `/t` transition actions in path order.
    /// 3. Enter states from scope down to `dst_id`, outermost first (`en:`).
    /// 4. Enter default substates of `dst_id` recursively.
    fn execute_state_transition(
        &mut self,
        src_id: SfId,
        dst_id: SfId,
        transition_indices: &[usize],
        engine: &mut ChartEngine,
        ctx: StepContext<'_>,
    ) -> R<()> {
        let dst_idx = *self
            .state_by_id
            .get(&dst_id)
            .ok_or_else(|| format!("unknown destination state id {dst_id}"))?;
        let scope = if self.is_ancestor(src_id, dst_id)
            || (src_id == dst_id
                && self.transitions[transition_indices[0]].parent_id == Some(src_id))
        {
            Some(src_id)
        } else if src_id == dst_id || self.is_ancestor(dst_id, src_id) {
            // Self-transition or child -> ancestor: exit and re-enter dst_id.
            self.states[dst_idx].parent_id
        } else {
            self.lowest_common_ancestor(src_id, dst_id)
        };

        if self.parallel(scope) && scope != Some(src_id) {
            if src_id != dst_id && !self.is_ancestor(dst_id, src_id) {
                return Err("transition between parallel regions is unsupported".into());
            }
            self.exit_state(dst_idx, engine)?;
        } else {
            self.exit_active_under(scope, engine)?;
        }
        for &tr_idx in transition_indices {
            engine.run_action(&self.transitions[tr_idx].transition_action)?;
        }
        if !self.enter_path(scope, dst_id, engine, ctx)? {
            return Ok(());
        }
        self.enter_default(Some(dst_id), engine, ctx, 0)?;
        Ok(())
    }

    /// Follows default transition(s) inside `container` (`None` = chart root,
    /// `Some(id)` = composite OR superstate).
    fn enter_default(
        &mut self,
        container: Option<SfId>,
        engine: &mut ChartEngine,
        ctx: StepContext<'_>,
        depth: usize,
    ) -> R<()> {
        if depth > MAX_HIERARCHY_DEPTH {
            return Err(format!(
                "chart '{}': state entry nesting exceeded {MAX_HIERARCHY_DEPTH} levels",
                self.chart_name
            ));
        }
        let has_children = match container {
            None => !self.is_empty(),
            Some(pid) => {
                let pidx = self.state_by_id[&pid];
                !self.states[pidx].children.is_empty()
            }
        };
        if !has_children {
            return Ok(());
        }

        if self.parallel(container) {
            let parent = container
                .map(|id| self.state_by_id[&id])
                .map(|i| (i, self.generation[i]));
            for i in 0..self.children_of(container).len() {
                let child = self.states[self.children_of(container)[i]].id;
                if !self.enter_path(container, child, engine, ctx)? {
                    return Ok(());
                }
                self.enter_default(Some(child), engine, ctx, depth + 1)?;
                if parent.is_some_and(|(idx, g)| !self.is_active[idx] || self.generation[idx] != g)
                {
                    break;
                }
            }
            return Ok(());
        }
        if let Some(parent) = container
            && let Some(&Some(child)) = self.history.get(&parent)
        {
            if !self.enter_path(container, child, engine, ctx)? {
                return Ok(());
            }
            return self.enter_default(Some(child), engine, ctx, depth + 1);
        }
        let n_defaults = match container {
            None => self.root_defaults.len(),
            Some(pid) => self.states[self.state_by_id[&pid]].defaults.len(),
        };
        for i in 0..n_defaults {
            let tr_idx = match container {
                None => self.root_defaults[i],
                Some(pid) => self.states[self.state_by_id[&pid]].defaults[i],
            };
            if !self.transitions[tr_idx].matches_event(ctx.active_event) {
                continue;
            }
            if let Some(cond) = &self.transitions[tr_idx].condition
                && !engine.eval_guard(cond)?
            {
                continue;
            }
            engine.run_action(&self.transitions[tr_idx].condition_action)?;
            let outcome = junctions::resolve_endpoint(
                tr_idx,
                &self.transitions,
                &self.junction_edges,
                engine,
                ctx.active_event,
                &mut self.remaining_edges,
            )?;
            match outcome {
                JunctionOutcome::Backtrack => continue,
                JunctionOutcome::TerminatedAtJunction => return Ok(()),
                JunctionOutcome::ToState {
                    destination,
                    transition_indices,
                } => {
                    if let Some(cid) = container
                        && !self.is_ancestor(cid, destination)
                    {
                        return Err(format!(
                            "chart '{}': default transition inside '{}' targets state outside that superstate",
                            self.chart_name, self.states[self.state_by_id[&cid]].path
                        ));
                    }
                    for tr_i in transition_indices {
                        engine.run_action(&self.transitions[tr_i].transition_action)?;
                    }
                    if !self.enter_path(container, destination, engine, ctx)? {
                        return Ok(());
                    }
                    return self.enter_default(Some(destination), engine, ctx, depth + 1);
                }
            }
        }

        let where_str = match container {
            None => format!("chart '{}'", self.chart_name),
            Some(pid) => format!("state '{}'", self.states[self.state_by_id[&pid]].path),
        };
        Err(format!(
            "chart '{}': no default transition matched when entering {where_str}",
            self.chart_name
        ))
    }

    /// Exits all currently active states inside `scope` (`None` = chart root),
    /// running `ex:` actions strictly innermost-first.
    fn exit_active_under(&mut self, scope: Option<SfId>, engine: &mut ChartEngine) -> R<()> {
        for i in (0..self.children_of(scope).len()).rev() {
            let idx = self.children_of(scope)[i];
            if !self.is_active[idx] {
                continue;
            }
            let id = self.states[idx].id;
            if let Some(parent) = scope
                && let Some(saved) = self.history.get_mut(&parent)
            {
                *saved = Some(id);
            }
            self.exit_state(idx, engine)?;
        }
        Ok(())
    }

    fn exit_state(&mut self, idx: usize, engine: &mut ChartEngine) -> R<()> {
        let id = self.states[idx].id;
        self.exit_active_under(Some(id), engine)?;
        engine.run_action(&self.states[idx].exit)?;
        self.is_active[idx] = false;
        if let Some(slot) = &self.membership[idx] {
            engine.set_scalar(slot, 0.)?;
        }
        self.temporal.on_state_exit(id);
        Ok(())
    }

    fn children_of(&self, parent: Option<SfId>) -> &[usize] {
        match parent {
            None => &self.root_states,
            Some(id) => &self.states[self.state_by_id[&id]].children,
        }
    }

    fn parallel(&self, parent: Option<SfId>) -> bool {
        parent.map_or(self.decomposition, |id| {
            self.states[self.state_by_id[&id]].decomposition
        }) == Decomposition::ParallelAnd
    }

    /// Enters states from `scope` (exclusive) down to `dst_id` (inclusive),
    /// activating each state and running its `en:` actions outermost-first.
    fn enter_path(
        &mut self,
        scope: Option<SfId>,
        dst_id: SfId,
        engine: &mut ChartEngine,
        ctx: StepContext<'_>,
    ) -> R<bool> {
        let mut chain = Vec::new();
        let mut cur = Some(dst_id);
        while let Some(id) = cur {
            if Some(id) == scope {
                break;
            }
            let idx = *self
                .state_by_id
                .get(&id)
                .ok_or_else(|| format!("unknown state id {id}"))?;
            chain.push(idx);
            cur = self.states[idx].parent_id;
        }
        if chain
            .iter()
            .skip(1)
            .any(|&i| self.states[i].decomposition == Decomposition::ParallelAnd)
        {
            return Err("transition into an individual parallel region is unsupported".into());
        }
        chain.reverse();
        for idx in chain {
            self.is_active[idx] = true;
            if let Some(slot) = &self.membership[idx] {
                engine.set_scalar(slot, 1.)?;
            }
            self.generation[idx] = self.generation[idx].wrapping_add(1);
            self.temporal
                .on_state_enter(self.states[idx].id, ctx.t, engine)?;
            if !self.run_actions(idx, self.states[idx].entry.clone(), engine, ctx)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn is_ancestor(&self, ancestor_id: SfId, mut node_id: SfId) -> bool {
        while let Some(&idx) = self.state_by_id.get(&node_id) {
            match self.states[idx].parent_id {
                Some(pid) if pid == ancestor_id => return true,
                Some(pid) => node_id = pid,
                None => return false,
            }
        }
        false
    }

    fn lowest_common_ancestor(&self, a: SfId, b: SfId) -> Option<SfId> {
        let mut ancestors = HashSet::new();
        let mut cur = self.states[self.state_by_id[&a]].parent_id;
        while let Some(id) = cur {
            ancestors.insert(id);
            cur = self.states[self.state_by_id[&id]].parent_id;
        }
        let mut cur_b = self.states[self.state_by_id[&b]].parent_id;
        while let Some(id) = cur_b {
            if ancestors.contains(&id) {
                return Some(id);
            }
            cur_b = self.states[self.state_by_id[&id]].parent_id;
        }
        None
    }

    fn rebuild_active_list(&mut self) {
        self.active_list.clear();
        self.collect_active(None);
    }
    fn collect_active(&mut self, parent: Option<SfId>) {
        for i in 0..self.children_of(parent).len() {
            let idx = self.children_of(parent)[i];
            if self.is_active[idx] {
                let id = self.states[idx].id;
                self.active_list.push(ActiveState {
                    id,
                    path: self.states[idx].path.clone(),
                });
                self.collect_active(Some(id));
            }
        }
    }
}

fn build_state_path(
    chart: &ChartModel,
    state_by_id: &HashMap<SfId, usize>,
    parsed_states: &[StateLabel],
    state_id: SfId,
) -> String {
    let mut parts = Vec::new();
    let mut cur = Some(state_id);
    while let Some(id) = cur {
        let Some(&idx) = state_by_id.get(&id) else {
            break;
        };
        let parsed = &parsed_states[idx];
        let name = if parsed.name.is_empty() {
            chart.states[idx].name.as_str()
        } else {
            parsed.name.as_str()
        };
        parts.push(name);
        cur = chart.states[idx].parent_id;
    }
    parts.reverse();
    parts.join("/")
}

/// Rejects `send(...)` calls and bare local-event broadcast statements (`E;`)
/// at compile time in `s5c` (supported in `s5f`).
fn check_no_broadcasts(
    chart: &ChartModel,
    parsed_states: &[StateLabel],
    parsed_transitions: &[TransitionLabel],
) -> R<()> {
    let data_names: HashSet<&str> = chart.data.iter().map(|d| d.name.as_str()).collect();
    let local_events: HashSet<&str> = chart
        .events
        .iter()
        .filter(|e| e.scope != EventScope::Input)
        .map(|e| e.name.as_str())
        .collect();
    for st in parsed_states {
        for sec in &st.sections {
            if sec.kinds.contains(&StateActionKind::Exit) {
                check_broadcast_stmts(&chart.name, &sec.stmts, &data_names, &local_events)?;
            } else {
                for stmt in &sec.stmts {
                    if !matches!(stmt.kind, StatementKind::Evaluate(_)) {
                        check_broadcast_stmts(
                            &chart.name,
                            std::slice::from_ref(stmt),
                            &data_names,
                            &local_events,
                        )?;
                    }
                }
            }
        }
    }
    for tr in parsed_transitions {
        if let Some(cond) = &tr.condition {
            check_broadcast_expr(&chart.name, cond, &data_names)?;
        }
        check_broadcast_stmts(
            &chart.name,
            &tr.condition_action,
            &data_names,
            &local_events,
        )?;
        check_broadcast_stmts(
            &chart.name,
            &tr.transition_action,
            &data_names,
            &local_events,
        )?;
    }
    Ok(())
}

fn check_broadcast_stmts(
    chart_name: &str,
    stmts: &[Statement],
    data_names: &HashSet<&str>,
    local_events: &HashSet<&str>,
) -> R<()> {
    for stmt in stmts {
        match &stmt.kind {
            StatementKind::Evaluate(ev) => {
                if ev.targets.is_empty()
                    && ev.indexed_target.is_none()
                    && ev.path_target.is_none()
                    && ev.list_target.is_none()
                    && let Expr::Name(name) = &ev.expr
                    && local_events.contains(name.as_str())
                {
                    return Err(format!(
                        "chart '{chart_name}': Stateflow local event broadcasts ('{name}') are not supported yet"
                    ));
                }
                if let Some((_, args)) = &ev.indexed_target {
                    for a in args {
                        check_broadcast_expr(chart_name, a, data_names)?;
                    }
                }
                if let Some((_, steps)) = &ev.path_target {
                    for step in steps {
                        match step {
                            PathStep::Paren(args) | PathStep::Brace(args) => {
                                for a in args {
                                    check_broadcast_expr(chart_name, a, data_names)?;
                                }
                            }
                            PathStep::Dynamic(e) => {
                                check_broadcast_expr(chart_name, e, data_names)?;
                            }
                            PathStep::Field(_) => {}
                        }
                    }
                }
                if let Some(list) = &ev.list_target {
                    for item in list.iter().flatten() {
                        check_broadcast_expr(chart_name, item, data_names)?;
                    }
                }
                check_broadcast_expr(chart_name, &ev.expr, data_names)?;
            }
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for br in branches {
                    check_broadcast_expr(chart_name, &br.condition, data_names)?;
                    check_broadcast_stmts(chart_name, &br.body, data_names, local_events)?;
                }
                check_broadcast_stmts(chart_name, otherwise, data_names, local_events)?;
            }
            StatementKind::While { condition, body } => {
                check_broadcast_expr(chart_name, condition, data_names)?;
                check_broadcast_stmts(chart_name, body, data_names, local_events)?;
            }
            StatementKind::For { values, body, .. } => {
                check_broadcast_expr(chart_name, values, data_names)?;
                check_broadcast_stmts(chart_name, body, data_names, local_events)?;
            }
            StatementKind::ParFor {
                values,
                workers,
                body,
                ..
            } => {
                check_broadcast_expr(chart_name, values, data_names)?;
                if let Some(w) = workers {
                    check_broadcast_expr(chart_name, w, data_names)?;
                }
                check_broadcast_stmts(chart_name, body, data_names, local_events)?;
            }
            StatementKind::SerialBlock { arguments, body } => {
                for a in arguments {
                    check_broadcast_expr(chart_name, a, data_names)?;
                }
                check_broadcast_stmts(chart_name, body, data_names, local_events)?;
            }
            StatementKind::Try { body, handler, .. } => {
                check_broadcast_stmts(chart_name, body, data_names, local_events)?;
                check_broadcast_stmts(chart_name, handler, data_names, local_events)?;
            }
            StatementKind::Switch {
                subject,
                cases,
                otherwise,
            } => {
                check_broadcast_expr(chart_name, subject, data_names)?;
                for c in cases {
                    check_broadcast_expr(chart_name, &c.value, data_names)?;
                    check_broadcast_stmts(chart_name, &c.body, data_names, local_events)?;
                }
                check_broadcast_stmts(chart_name, otherwise, data_names, local_events)?;
            }
            StatementKind::Function(f) => {
                check_broadcast_stmts(chart_name, &f.body, data_names, local_events)?;
            }
            StatementKind::Declaration { .. }
            | StatementKind::Break
            | StatementKind::Continue
            | StatementKind::Return => {}
        }
    }
    Ok(())
}

fn check_broadcast_expr(chart_name: &str, expr: &Expr, data_names: &HashSet<&str>) -> R<()> {
    match expr {
        Expr::Call(name, args) => {
            if name == "send" && !data_names.contains("send") {
                return Err(format!(
                    "chart '{chart_name}': Stateflow directed event broadcasts ('send') are not supported yet"
                ));
            }
            for a in args {
                check_broadcast_expr(chart_name, a, data_names)?;
            }
            Ok(())
        }
        Expr::Unary(_, inner)
        | Expr::Not(inner)
        | Expr::Transpose(inner)
        | Expr::NonConjugateTranspose(inner)
        | Expr::Field(inner, _) => check_broadcast_expr(chart_name, inner, data_names),
        Expr::Binary(_, lhs, rhs) | Expr::DynamicField(lhs, rhs) => {
            check_broadcast_expr(chart_name, lhs, data_names)?;
            check_broadcast_expr(chart_name, rhs, data_names)
        }
        Expr::Range(a, step, b) => {
            check_broadcast_expr(chart_name, a, data_names)?;
            if let Some(s) = step {
                check_broadcast_expr(chart_name, s, data_names)?;
            }
            check_broadcast_expr(chart_name, b, data_names)
        }
        Expr::Matrix(rows) | Expr::CellLiteral(rows) => {
            for r in rows {
                for e in r {
                    check_broadcast_expr(chart_name, e, data_names)?;
                }
            }
            Ok(())
        }
        Expr::CellContents(_, args) => {
            for a in args {
                check_broadcast_expr(chart_name, a, data_names)?;
            }
            Ok(())
        }
        Expr::Index(base, args) | Expr::Brace(base, args) | Expr::Apply(base, args) => {
            check_broadcast_expr(chart_name, base, data_names)?;
            for a in args {
                check_broadcast_expr(chart_name, a, data_names)?;
            }
            Ok(())
        }
        Expr::Anonymous(af) => check_broadcast_expr(chart_name, &af.body, data_names),
        Expr::Number(_)
        | Expr::Imaginary(_)
        | Expr::Name(_)
        | Expr::NameValue(_)
        | Expr::String(_)
        | Expr::DoubleQuoted(_)
        | Expr::All
        | Expr::FunctionHandle(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocksim::stateflow::label::{parse_state_label, parse_transition_label};
    use crate::blocksim::stateflow::model::{JunctionType, SfJunction, SfState, SfTransition};

    fn compile_chart(c: &ChartModel) -> R<ChartRuntime> {
        let ps: Vec<StateLabel> = c
            .states
            .iter()
            .map(|s| parse_state_label(&s.label_string).map_err(|e| e.to_string()))
            .collect::<R<_>>()?;
        let pt: Vec<TransitionLabel> = c
            .transitions
            .iter()
            .map(|t| parse_transition_label(&t.label_string).map_err(|e| e.to_string()))
            .collect::<R<_>>()?;
        ChartRuntime::compile(c, &ps, &pt)
    }

    fn state(parent: Option<SfId>, name: &str, label: &str) -> SfState {
        SfState {
            id: 0,
            parent_id: parent,
            name: name.into(),
            label_string: label.into(),
            decomposition: Decomposition::ExclusiveOr,
            execution_order: 0,
            position: [0., 0., 100., 60.],
        }
    }

    fn tr(
        parent: Option<SfId>,
        src: Option<SfId>,
        dst: SfId,
        label: &str,
        order: u32,
    ) -> SfTransition {
        SfTransition {
            id: 0,
            parent_id: parent,
            source: src,
            destination: Some(dst),
            label_string: label.into(),
            execution_order: order,
            source_o_clock: 0.,
            destination_o_clock: 0.,
            mid_point: [0., 0.],
            label_position: [0., 0., 0., 0.],
        }
    }

    #[test]
    fn runtime_executes_condition_exit_transition_entry_order() {
        let mut c = ChartModel::new("Order");
        let a = c
            .add_state(state(
                None,
                "A",
                "A\nen: log = [log 1];\ndu: log = [log 2];\nex: log = [log 3];",
            ))
            .unwrap();
        let b = c
            .add_state(state(
                None,
                "B",
                "B\nen: log = [log 6];\ndu: log = [log 7];",
            ))
            .unwrap();
        c.add_transition(tr(None, None, a, "", 1)).unwrap();
        c.add_transition(tr(
            None,
            Some(a),
            b,
            "[go]{log = [log 4];}/log = [log 5];",
            1,
        ))
        .unwrap();

        let mut rt = compile_chart(&c).unwrap();
        let mut eng = ChartEngine::new();
        eng.set_scalar("go", 0.0).unwrap();
        eng.run_action(&crate::syntax::parse_detailed("log = [];").unwrap())
            .unwrap();

        // Step 0: default entry into A -> en: (1).
        rt.step(&mut eng, StepContext::implicit(0.0)).unwrap();
        assert_eq!(rt.active_states().len(), 1);
        assert_eq!(rt.active_states()[0].path, "A");
        // Step 1: guard false -> A.du: (2).
        rt.step(&mut eng, StepContext::implicit(1.0)).unwrap();
        // Step 2: guard true -> {c} (4), A.ex: (3), /t (5), B.en: (6).
        eng.set_scalar("go", 1.0).unwrap();
        rt.step(&mut eng, StepContext::implicit(2.0)).unwrap();
        assert_eq!(rt.active_states()[0].path, "B");
        // Step 3: B.du: (7).
        rt.step(&mut eng, StepContext::implicit(3.0)).unwrap();

        assert_eq!(
            eng.get_signal("log").unwrap().data,
            vec![1., 2., 4., 3., 5., 6., 7.]
        );
    }

    #[test]
    fn named_event_counters_are_independent_and_reset_on_entry() {
        use super::super::model::{EventTrigger, SfEvent};
        let mut c = ChartModel::new("Named");
        c.add_event(SfEvent {
            id: 0,
            parent_id: None,
            name: "Pulse".into(),
            scope: EventScope::Local,
            trigger: EventTrigger::Rising,
            port: None,
        })
        .unwrap();
        let a = c.add_state(state(None, "A", "A\nen: y=y+1;")).unwrap();
        c.add_transition(tr(None, None, a, "", 1)).unwrap();
        c.add_transition(tr(
            None,
            Some(a),
            a,
            "[every(2,Pulse) && temporalCount(Pulse)==2]",
            1,
        ))
        .unwrap();
        let mut rt = compile_chart(&c).unwrap();
        let mut engine = ChartEngine::new();
        engine.set_scalar("y", 0.).unwrap();
        for (k, (event, want)) in [
            (None, 1.),
            (Some("Pulse"), 1.),
            (None, 1.),
            (Some("Pulse"), 2.),
            (Some("Pulse"), 2.),
            (Some("Pulse"), 3.),
        ]
        .into_iter()
        .enumerate()
        {
            rt.step(
                &mut engine,
                StepContext {
                    active_event: event,
                    ..StepContext::implicit(k as f64)
                },
            )
            .unwrap();
            assert_eq!(engine.get_scalar("y").unwrap(), want);
        }
    }

    #[test]
    fn runtime_rejects_unsupported_features_at_compile_time() {
        let mut c_junc = ChartModel::new("JuncChart");
        c_junc
            .add_junction(SfJunction {
                id: 0,
                parent_id: None,
                kind: JunctionType::History,
                position: [0., 0., 5.],
            })
            .unwrap();
        assert!(compile_chart(&c_junc).unwrap_err().contains("history"));

        let mut c_temp = ChartModel::new("TempChart");
        let s1 = c_temp.add_state(state(None, "S1", "S1")).unwrap();
        c_temp.add_transition(tr(None, None, s1, "", 1)).unwrap();
        c_temp
            .add_transition(tr(None, Some(s1), s1, "[after(3, bogus)]", 1))
            .unwrap();
        let err = compile_chart(&c_temp).unwrap_err();
        assert!(err.contains("bogus"), "{err}");
    }
}
