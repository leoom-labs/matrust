//! The solver loop: major steps (outputs, logging, discrete updates, mode
//! latching) and, between them, the integration of the continuous states
//! through minor-step derivative evaluations.
//!
//! Fixed step ([`run`] without `Compiled::var`): ode1..ode5
//! (`engine::ode_api::fixed_step`) or the discrete solver on the grid
//! StartTime + n * FixedStep.
//!
//! Variable step: the run is cut into intervals [t, t_next] with t_next the
//! earliest of the next discrete sample hit, the stop time and the next time
//! hit of a block (Step time, pulse edge). `engine::ode_api::integrate`
//! (ode45 ... ode23tb, never a copy of them) integrates each interval and
//! every point it returns (each accepted step, plus the Refine points) is a
//! major step. The zero-crossing signals of the continuous-rate blocks are
//! its events: the interval ends at a located crossing, a major step runs
//! there (the modes flip) and integration continues from that state.
//! VariableStepDiscrete jumps from hit to hit (MaxStep apart when the model
//! has no discrete rate) and integrates a dummy state only to locate
//! crossings.
//!
//! Algebraic loops: an outputs pass (major or minor) meets each loop of
//! `Compiled::loops` as one item of the execution order and solves it there
//! (`algloop::Newton`), starting from the values the loop-breaking blocks
//! last had; the blocks after the loop then read the solution.
use super::algloop::{Constraint, Loop, Newton, TOLERANCE};
use super::block::{Ctx, R, RunInfo, SampleTime, SinkLog, whole_steps};
use super::compile::{Compiled, MAX_STEPS, Node, OutputOption, VarStep, loop_names};
use super::signal::{Dims, Signal, at};
use crate::engine::ode_api::{
    IntegrateOpts, MAX_SOLUTION_VALUES, OdeSystem, fixed_step, integrate,
};
use crate::matrix::MAX_ELEMENTS;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a run produced: the major-step times and each sink's samples with
/// the path of its block, in diagram order.
pub struct SimResult {
    pub tout: Vec<f64>,
    pub logs: Vec<(String, SinkLog)>,
    /// The samples of each probed signal, in the order of [`Probes::signals`]:
    /// one sample (all values of the signal) per row of `tout`.
    pub signals: Vec<Vec<f64>>,
    /// The continuous states at every row of `tout` (all of them per row);
    /// empty unless [`Probes::states`] asks for them.
    pub states: Vec<f64>,
}

/// What a run logs at every major step besides its sinks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Probes {
    /// (block, output) of each signal to log.
    pub signals: Vec<(usize, usize)>,
    /// Log the continuous states.
    pub states: bool,
}

/// Takes the probed values at the log point of each major step: after every
/// block's outputs, before the updates.
type PauseHook<'p> = &'p mut dyn FnMut(super::live::PauseTransition) -> R<()>;

struct Recorder<'p> {
    probes: &'p Probes,
    /// The attached live view, if any (no work when None).
    live: Option<&'p super::live::Live>,
    /// The run's cancel flag (honoured while paused).
    cancel: Option<&'p AtomicBool>,
    /// Callback invoked on the worker thread for acknowledged pause/continue transitions.
    on_pause: Option<PauseHook<'p>>,
    signals: Vec<Vec<f64>>,
    states: Vec<f64>,
    /// Upper bound on the values of one signal or of the states.
    limit: usize,
}

impl<'p> Recorder<'p> {
    fn new(probes: &'p Probes, limit: usize) -> Self {
        Self {
            probes,
            live: None,
            cancel: None,
            on_pause: None,
            signals: vec![Vec::new(); probes.signals.len()],
            states: Vec::new(),
            limit,
        }
    }

    /// Waits while `live` is paused, dispatching pause/continue callbacks when provided.
    #[inline]
    fn wait_while_paused(&mut self, cancel: &AtomicBool) -> R<()> {
        let Some(live) = self.live else {
            return Ok(());
        };
        if let Some(hook) = self.on_pause.as_deref_mut() {
            live.wait_while_paused_with(cancel, hook)
        } else {
            live.wait_while_paused_with(cancel, |_| Ok(()))
        }
    }

    /// True when the live view asked the run to stop (it ends after the
    /// current major step, keeping what it logged).
    #[inline(always)]
    fn live_stop(&self) -> bool {
        self.live.is_some_and(|l| l.stop_requested())
    }

    #[cold]
    #[inline(never)]
    fn publish_live(&mut self, t: f64, store: &[Vec<Signal>], nodes: &[Node]) -> R<()> {
        let Some(live) = self.live else {
            return Ok(());
        };
        if let Some(cancel) = self.cancel {
            check_cancel(cancel)?;
        }
        check_cancel(&live.cancel)?;
        live.push(
            t,
            |block, port| {
                store
                    .get(block)
                    .and_then(|outs| outs.get(port))
                    .map(|sig| &sig.data[..])
            },
            |node_idx| nodes.get(node_idx)?.block.displayed_with_time(),
        );
        live.push_chart_states(nodes.iter().filter_map(|node| {
            let states = node.block.active_chart_states()?;
            Some((node.path.as_str(), states))
        }));
        // Pause at every major step (the variable-step solver takes many
        // between two break points), after this step is shown: a run
        // paused here and then stopped ends at the time it showed.
        let pause_cancel = self.cancel.unwrap_or(&live.cancel);
        self.wait_while_paused(pause_cancel)?;
        if let Some(cancel) = self.cancel {
            check_cancel(cancel)?;
        }
        check_cancel(&live.cancel)?;
        Ok(())
    }

    #[inline]
    fn log_probes(&mut self, store: &[Vec<Signal>], xc: &[f64]) -> R<()> {
        if self.probes.signals.is_empty() && !self.probes.states {
            return Ok(());
        }
        self.log_probes_slow(store, xc)
    }

    #[inline(never)]
    fn log_probes_slow(&mut self, store: &[Vec<Signal>], xc: &[f64]) -> R<()> {
        let limit = self.limit;
        let full = |held: usize, more: usize| -> R<()> {
            if held.saturating_add(more) > limit {
                return Err(format!(
                    "The logged signals and states exceed {limit} values each; shorten the run, raise the step size or log fewer signals."
                ));
            }
            Ok(())
        };
        for (log, &(b, port)) in self.signals.iter_mut().zip(&self.probes.signals) {
            if let Some(signal) = store.get(b).and_then(|outs| outs.get(port)) {
                full(log.len(), signal.data.len())?;
                log.extend_from_slice(&signal.data);
            }
        }
        if self.probes.states {
            full(self.states.len(), xc.len())?;
            self.states.extend_from_slice(xc);
        }
        Ok(())
    }
}

/// Consecutive zero crossings, each within `CHATTER_SPAN` of the one before,
/// that stop a run as chattering.
const CHATTER_LIMIT: usize = 1000;
/// Multiple of eps * max(1, |t|) that counts as "the same time" for the
/// chattering guard.
const CHATTER_SPAN: f64 = 10.;
/// Relative distance at which two break times are one (a Step time written
/// as a decimal and a sample hit computed as k * period).
const SAME_TIME: f64 = 1e-12;

fn in_block(path: &str, e: String) -> String {
    format!("Error in '{path}': {e}")
}

fn check_cancel(cancel: &AtomicBool) -> R<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Calculation cancelled".into())
    } else {
        Ok(())
    }
}

/// True when times `a` and `b` are the same break time. `unit` (see
/// [`time_unit`]) is the floor of the scale near t = 0.
/// Step-end review R24: the relative tolerance is capped at a thousandth of
/// `unit` (far from t = 0, 1e-12 of 2^30 s is a whole 2^-10 s sample), but
/// never below a few ulps of the times.
fn same_time(a: f64, b: f64, unit: f64) -> bool {
    if !(a.is_finite() && b.is_finite()) {
        // StopTime inf: only infinity itself is the same time.
        return a == b;
    }
    let scale = a.abs().max(b.abs()).max(unit);
    let tol = (SAME_TIME * scale)
        .min(1e-3 * unit)
        .max(8. * f64::EPSILON * scale);
    (a - b).abs() <= tol
}

/// The floor of the [`same_time`] scale of a run from `start` to `stop`:
/// 1 s, or the span when shorter (a fixed 1 s floor made every time of a
/// 1e-13 s run from 0 the same time, so the run ended at its start), or the
/// shortest discrete sample period `min_period` when shorter still.
fn time_unit(start: f64, stop: f64, min_period: f64) -> f64 {
    (stop - start).abs().min(1.).min(min_period)
}

/// One unknown signal of an algebraic loop: output `port` of the
/// loop-breaking block `block`, at `at` in the vector of unknowns.
struct Unknown {
    block: usize,
    port: usize,
    at: Range<usize>,
    constraint: Option<Constraint>,
}

/// The solver state of one algebraic loop.
#[derive(Default)]
struct LoopState {
    newton: Newton,
    /// The unknowns of the pass being solved and their values.
    unknowns: Vec<Unknown>,
    z: Vec<f64>,
    /// The loop-breaking blocks that ran in the last pass (the kept
    /// Jacobian is theirs) and the ones of this pass.
    ran: Vec<usize>,
    running: Vec<usize>,
}

/// The signal values and discrete states of a running model.
struct Runtime<'m> {
    nodes: &'m mut [Node],
    /// Output signals per node; the last entry is the ground.
    store: Vec<Vec<Signal>>,
    xd: Vec<f64>,
    cancel: &'m AtomicBool,
    name: &'m str,
    loops: &'m [Loop],
    /// One per loop.
    solving: Vec<LoopState>,
    /// Blocks with an output of their own on a direct-feedthrough input (a
    /// loop of one block, or an Integrator's state port on its x0 input).
    reads_own: Vec<bool>,
}

impl<'m> Runtime<'m> {
    /// `model` is (nodes, loops, name) of a compiled model.
    fn new(
        model: (&'m mut [Node], &'m [Loop], &'m str),
        store: Vec<Vec<Signal>>,
        xd: Vec<f64>,
        cancel: &'m AtomicBool,
    ) -> Self {
        let (nodes, loops, name) = model;
        Self {
            reads_own: nodes
                .iter()
                .enumerate()
                .map(|(b, node)| {
                    let feedthrough = node.block.ports().inputs;
                    node.inputs
                        .iter()
                        .zip(feedthrough)
                        .any(|((src, _), through)| through && *src == b)
                })
                .collect(),
            solving: loops.iter().map(|_| LoopState::default()).collect(),
            nodes,
            store,
            xd,
            cancel,
            name,
            loops,
        }
    }

    /// Runs the outputs of block `b`. Its own output signals are taken out
    /// of the store for the call, so the block reads every other signal
    /// while it writes its own; a block that reads an output of its own
    /// writes a copy instead.
    fn outputs(&mut self, b: usize, t: f64, major: bool, xc: &[f64]) -> R<()> {
        let node = &mut self.nodes[b];
        let mut outs = if self.reads_own[b] {
            self.store[b].clone()
        } else {
            std::mem::take(&mut self.store[b])
        };
        let mut c = Ctx::new(
            t,
            major,
            &xc[node.xc.clone()],
            &mut self.xd[node.xd.clone()],
            &self.store,
            &node.inputs,
            &mut outs,
        );
        let result = node.block.outputs(&mut c);
        let finite = |outs: &[Signal]| {
            outs.iter()
                .all(|s| s.data.iter().chain(&s.im).all(|v| v.is_finite()))
        };
        let mut finite_out = finite(&outs);
        // Non-double outputs are brought into their data types (stage 2 e2),
        // both parts of a complex signal; the cast itself may overflow
        // (single(1e40) is Inf; step-end review).
        if !node.quantize.is_empty() {
            for (signal, q) in outs.iter_mut().zip(&node.quantize) {
                q.apply(&mut signal.data);
                q.apply(&mut signal.im);
            }
            finite_out &= finite(&outs);
        }
        let finite = finite_out;
        self.store[b] = outs;
        result.map_err(|e| in_block(&node.path, e))?;
        if !finite {
            return Err(in_block(
                &node.path,
                format!("the output is not finite (Inf or NaN) at time {t}."),
            ));
        }
        Ok(())
    }

    /// The state-only outputs of block `b` (an Integrator state port).
    fn state_outputs(&mut self, b: usize, t: f64, major: bool, xc: &[f64]) -> R<()> {
        let node = &mut self.nodes[b];
        let mut outs = std::mem::take(&mut self.store[b]);
        let mut c = Ctx::new(
            t,
            major,
            &xc[node.xc.clone()],
            &mut self.xd[node.xd.clone()],
            &self.store,
            &node.inputs,
            &mut outs,
        );
        let result = node.block.state_outputs(&mut c);
        self.store[b] = outs;
        result.map_err(|e| in_block(&node.path, e))
    }

    /// The update of block `b`. Its continuous states are open for a reset;
    /// true when it reset them (`xc` then holds the new values).
    fn update(&mut self, b: usize, t: f64, xc: &mut [f64]) -> R<bool> {
        let node = &mut self.nodes[b];
        let range = node.xc.clone();
        let len = range.len();
        if len == 0 {
            let mut c = Ctx::new(
                t,
                true,
                &[],
                &mut self.xd[node.xd.clone()],
                &self.store,
                &node.inputs,
                &mut [],
            );
            node.block
                .update(&mut c)
                .map_err(|e| in_block(&node.path, e))?;
            return Ok(false);
        }
        if len <= 8 {
            let mut before = [0.0; 8];
            before[..len].copy_from_slice(&xc[range.clone()]);
            let mut next = before;
            let mut c = Ctx::new(
                t,
                true,
                &before[..len],
                &mut self.xd[node.xd.clone()],
                &self.store,
                &node.inputs,
                &mut [],
            )
            .with_reset(&mut next[..len]);
            node.block
                .update(&mut c)
                .map_err(|e| in_block(&node.path, e))?;
            if next[..len] == before[..len] {
                return Ok(false);
            }
            if next[..len].iter().any(|x| !x.is_finite()) {
                return Err(in_block(
                    &node.path,
                    format!("the state reset is not finite (Inf or NaN) at time {t}."),
                ));
            }
            xc[range].copy_from_slice(&next[..len]);
            return Ok(true);
        }
        let before = xc[range.clone()].to_vec();
        let mut next = before.clone();
        let mut c = Ctx::new(
            t,
            true,
            &before,
            &mut self.xd[node.xd.clone()],
            &self.store,
            &node.inputs,
            &mut [],
        )
        .with_reset(&mut next);
        node.block
            .update(&mut c)
            .map_err(|e| in_block(&node.path, e))?;
        if next == before {
            return Ok(false);
        }
        if next.iter().any(|x| !x.is_finite()) {
            return Err(in_block(
                &node.path,
                format!("the state reset is not finite (Inf or NaN) at time {t}."),
            ));
        }
        xc[range].copy_from_slice(&next);
        Ok(true)
    }

    #[inline(always)]
    fn derivatives(&mut self, b: usize, t: f64, xc: &[f64], dx: &mut [f64]) -> R<()> {
        let node = &mut self.nodes[b];
        let mut c = Ctx::new(
            t,
            false,
            &xc[node.xc.clone()],
            &mut self.xd[node.xd.clone()],
            &self.store,
            &node.inputs,
            &mut [],
        );
        node.block
            .derivatives(&mut c, &mut dx[node.xc.clone()])
            .map_err(|e| in_block(&node.path, e))
    }

    fn zero_crossings(&mut self, b: usize, t: f64, xc: &[f64], z: &mut [f64]) -> R<()> {
        let node = &mut self.nodes[b];
        let mut c = Ctx::new(
            t,
            false,
            &xc[node.xc.clone()],
            &mut self.xd[node.xd.clone()],
            &self.store,
            &node.inputs,
            &mut [],
        );
        node.block
            .zero_crossings(&mut c, z)
            .map_err(|e| in_block(&node.path, e))?;
        if z.iter().any(|v| v.is_nan()) {
            return Err(in_block(
                &node.path,
                format!("a zero-crossing signal is not a number (NaN) at time {t}."),
            ));
        }
        // The distance to a limit at Inf is infinite: only its side counts. The
        // search between two values needs finite ones.
        for v in z {
            *v = v.clamp(-1e300, 1e300);
        }
        Ok(())
    }

    /// The first values of the algebraic unknowns: an Algebraic Constraint
    /// block gives its initial guess; every other unknown starts at 0.
    fn guess_loops(&mut self, t: f64, xc: &[f64]) -> R<()> {
        let loops = self.loops;
        for l in loops {
            for br in l.breaks.iter().filter(|br| br.constraint.is_some()) {
                self.outputs(br.block, t, true, xc)?;
            }
        }
        Ok(())
    }

    /// The residual of loop `l` at the values `z` of its `unknowns`: writes
    /// z to the outputs of the loop-breaking blocks, runs the blocks of the
    /// loop that `runs` selects and compares. A loop-breaking block gives
    /// z - F(z) with F(z) its outputs; an Algebraic Constraint block its
    /// input f(z) (or f(z) - z). The outputs of the loop-breaking blocks are
    /// z again afterwards.
    #[allow(clippy::too_many_arguments)]
    fn loop_residual(
        &mut self,
        l: &Loop,
        unknowns: &[Unknown],
        z: &[f64],
        g: &mut [f64],
        (t, major): (f64, bool),
        xc: &[f64],
        runs: &impl Fn(&Node) -> bool,
    ) -> R<()> {
        check_cancel(self.cancel)?;
        for u in unknowns {
            self.store[u.block][u.port]
                .data
                .copy_from_slice(&z[u.at.clone()]);
        }
        for &b in &l.inner {
            if runs(&self.nodes[b]) {
                self.outputs(b, t, major, xc)?;
            }
        }
        // Block by block (the unknowns of a block are consecutive). Each
        // block's outputs go back to z at once, so a later loop-breaking
        // block reads z from an earlier one, as the blocks before them did.
        let mut next = 0;
        while let Some(first) = unknowns.get(next) {
            let block = first.block;
            let count = unknowns[next..]
                .iter()
                .take_while(|u| u.block == block)
                .count();
            let group = &unknowns[next..next + count];
            next += count;
            if let Some(constraint) = first.constraint {
                let f = self.nodes[block]
                    .inputs
                    .first()
                    .and_then(|&(src, port)| self.store.get(src)?.get(port))
                    .map_or(&[][..], |s| s.data.as_slice());
                let (z, g) = (&z[first.at.clone()], &mut g[first.at.clone()]);
                for (i, (g, z)) in g.iter_mut().zip(z).enumerate() {
                    *g = match constraint {
                        Constraint::Zero => at(f, i),
                        Constraint::Z => at(f, i) - z,
                    };
                }
                continue;
            }
            self.outputs(block, t, major, xc)?;
            for u in group {
                let (z, g) = (&z[u.at.clone()], &mut g[u.at.clone()]);
                let f = &mut self.store[block][u.port].data;
                for ((g, z), f) in g.iter_mut().zip(z).zip(f.iter_mut()) {
                    *g = z - *f;
                    *f = *z;
                }
            }
        }
        Ok(())
    }

    /// Solves loop `i` for one outputs pass at time `t`: the unknowns are
    /// the outputs of its loop-breaking blocks that `runs` selects, and the
    /// blocks of the loop that do not run hold their outputs.
    fn solve_loop(
        &mut self,
        i: usize,
        t: f64,
        major: bool,
        xc: &[f64],
        runs: &impl Fn(&Node) -> bool,
    ) -> R<()> {
        let l = &self.loops[i];
        let mut state = std::mem::take(&mut self.solving[i]);
        let result = self.solve_loop_with(l, &mut state, t, major, xc, runs);
        self.solving[i] = state;
        result
    }

    fn solve_loop_with(
        &mut self,
        l: &Loop,
        state: &mut LoopState,
        t: f64,
        major: bool,
        xc: &[f64],
        runs: &impl Fn(&Node) -> bool,
    ) -> R<()> {
        let LoopState {
            newton,
            unknowns,
            z,
            ran,
            running,
        } = state;
        unknowns.clear();
        z.clear();
        running.clear();
        for br in &l.breaks {
            let node = &self.nodes[br.block];
            if !runs(node) {
                continue;
            }
            running.push(br.block);
            let ports = node.block.ports();
            for port in 0..ports.outputs - ports.state_outputs {
                let values = &self.store[br.block][port].data;
                unknowns.push(Unknown {
                    block: br.block,
                    port,
                    at: z.len()..z.len() + values.len(),
                    constraint: br.constraint,
                });
                z.extend_from_slice(values);
            }
        }
        if running != ran {
            // Other unknowns than in the last pass: another Jacobian.
            newton.forget();
            std::mem::swap(ran, running);
        }
        if z.is_empty() {
            // No unknown runs: the blocks that do read held values.
            for &b in &l.inner {
                if runs(&self.nodes[b]) {
                    self.outputs(b, t, major, xc)?;
                }
            }
            return Ok(());
        }
        let format_err = |failure: super::algloop::Failure,
                          cancel: &AtomicBool,
                          nodes: &[Node],
                          name: &str| match check_cancel(cancel) {
            Err(cancelled) => cancelled,
            Ok(()) => format!(
                "The algebraic loop of {} in '{}' cannot be solved at time {t}: {}.",
                loop_names(nodes, l),
                name,
                failure.to_string().trim_end_matches('.')
            ),
        };
        // Never pass `major = true` to Newton trial evaluations: blocks like
        // Relay, Backlash, Hit Crossing and Integrator reset must not latch
        // modes or mutate history on rejected trial steps or finite-difference
        // perturbations.
        let solved = newton.solve(z, &mut |z, g| {
            self.loop_residual(l, unknowns, z, g, (t, false), xc, runs)
        });
        solved.map_err(|failure| format_err(failure, self.cancel, self.nodes, self.name))?;
        if major {
            // Latch modes once at the converged solution. If a latched mode
            // flipped here (changing an output in the loop), forget the stale
            // Jacobian and re-solve with the newly latched modes held.
            let mut g = vec![0.; z.len()];
            self.loop_residual(l, unknowns, z, &mut g, (t, true), xc, runs)?;
            let scale = z.iter().fold(0f64, |m, x| m.max(x.abs())).max(1e-12);
            if g.iter().any(|v| v.abs() > TOLERANCE * scale) {
                newton.forget();
                newton
                    .solve(z, &mut |z, g| {
                        self.loop_residual(l, unknowns, z, g, (t, false), xc, runs)
                    })
                    .map_err(|failure| format_err(failure, self.cancel, self.nodes, self.name))?;
            }
        }
        Ok(())
    }
}

/// One place in the execution order of the outputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Block(usize),
    /// An algebraic loop (index into `Compiled::loops`), solved as a whole.
    Loop(usize),
}

/// Runs the outputs of the blocks of `items` that `runs` selects, at time
/// `t` and the continuous states `x`; an algebraic loop is solved for those
/// of its blocks.
fn outputs_pass(
    rt: &mut Runtime,
    items: &[Item],
    (t, major): (f64, bool),
    x: &[f64],
    runs: impl Fn(&Node) -> bool,
) -> R<()> {
    for item in items {
        match *item {
            Item::Block(b) => {
                if runs(&rt.nodes[b]) {
                    rt.outputs(b, t, major, x)?;
                }
            }
            Item::Loop(i) => rt.solve_loop(i, t, major, x, &runs)?,
        }
    }
    Ok(())
}

/// Which blocks run when.
struct Plan {
    /// Every block in execution order: the order of the updates.
    blocks: Vec<usize>,
    /// The execution order of the outputs.
    order: Vec<Item>,
    /// The part of `order` that runs in minor steps.
    continuous: Vec<Item>,
    /// Blocks with continuous states.
    integrating: Vec<usize>,
    /// Blocks with state-only outputs.
    state_out: Vec<usize>,
    /// Continuous-rate blocks with located zero crossings and their part of
    /// the zero-crossing vector.
    zc: Vec<(usize, Range<usize>)>,
    n_zc: usize,
    /// The run's [`time_unit`] (sample hits of a variable-step run).
    unit: f64,
    /// True when an interior major-step flush (without continuous-state reset)
    /// cannot change any signal, mode, or derivative seen by minor steps, so
    /// the solver can keep its FSAL / cached derivative across `step_start`.
    flush_preserves_f: bool,
}

impl Plan {
    fn new(nodes: &[Node], order: &[usize], loops: &[Loop], with_zc: bool, unit: f64) -> Self {
        let minor = |b: usize| nodes[b].rate == SampleTime::Continuous;
        // A loop stands where its blocks do (they are consecutive).
        let mut loop_of = vec![usize::MAX; nodes.len()];
        for (i, l) in loops.iter().enumerate() {
            for b in l.blocks() {
                loop_of[b] = i;
            }
        }
        let mut items: Vec<Item> = Vec::with_capacity(order.len());
        for &b in order {
            match loop_of[b] {
                usize::MAX => items.push(Item::Block(b)),
                i if items.last() == Some(&Item::Loop(i)) => {}
                i => items.push(Item::Loop(i)),
            }
        }
        let continuous: Vec<Item> = items
            .iter()
            .copied()
            .filter(|item| match *item {
                Item::Block(b) => minor(b),
                Item::Loop(i) => loops[i].blocks().into_iter().any(minor),
            })
            .collect();
        let mut zc = Vec::new();
        let mut n_zc = 0;
        if with_zc {
            for &b in order.iter().filter(|b| minor(**b)) {
                let n = nodes[b].block.n_zc();
                if n > 0 {
                    zc.push((b, n_zc..n_zc + n));
                    n_zc += n;
                }
            }
        }
        let flush_preserves_f = n_zc == 0
            && loops.is_empty()
            && nodes.iter().all(|node| {
                node.major_preserves_f
                    && node.xd.is_empty()
                    && (node.rate != SampleTime::FixedInMinorStep
                        || node.block.ports().outputs == 0)
            });
        Self {
            blocks: order.to_vec(),
            order: items,
            integrating: (0..nodes.len())
                .filter(|b| !nodes[*b].xc.is_empty())
                .collect(),
            state_out: (0..nodes.len())
                .filter(|b| nodes[*b].block.ports().state_outputs > 0)
                .collect(),
            continuous,
            zc,
            n_zc,
            unit,
            flush_preserves_f,
        }
    }

    /// The outputs of the minor-step blocks at (t, x).
    fn minor_outputs(&self, rt: &mut Runtime, t: f64, x: &[f64]) -> R<()> {
        for &b in &self.state_out {
            rt.state_outputs(b, t, false, x)?;
        }
        outputs_pass(rt, &self.continuous, (t, false), x, |node| {
            node.rate == SampleTime::Continuous
        })
    }

    /// The zero-crossing signals at (t, x), modes as latched.
    fn zero_crossings(&self, rt: &mut Runtime, t: f64, x: &[f64], z: &mut [f64]) -> R<()> {
        self.minor_outputs(rt, t, x)?;
        for (b, range) in &self.zc {
            rt.zero_crossings(*b, t, x, &mut z[range.clone()])?;
        }
        Ok(())
    }

    /// The block owning zero-crossing signal `i`.
    fn zc_block(&self, i: usize) -> Option<usize> {
        self.zc
            .iter()
            .find(|(_, range)| range.contains(&i))
            .map(|(b, _)| *b)
    }
}

/// Values the solver may store in one integrate call before it returns and
/// the run continues with a new call (bounds the segment held at once).
const SEGMENT_VALUES: usize = 1 << 20;

/// The error a major step that reset the continuous states raises inside the
/// solver to stop it; [`Majors::reset`] tells it from a real error.
const RESET_STOP: &str = "blocksim: continuous states reset";

/// Dynamic AbsTol 'auto' state: tracks max|x_i| for each state inheriting
/// auto-scaled AbsTol and updates `current[i] = max(base, x_max[i] * rtol)`.
struct AutoAtol {
    rtol: f64,
    base: f64,
    mask: Vec<bool>,
    x_max: Vec<f64>,
    current: Vec<f64>,
    changed: bool,
}

impl AutoAtol {
    /// Updates running state maxima from `y`; marks `changed` when any auto
    /// tolerance more than doubles so the outer loop refreshes `opts.atol`.
    #[inline(always)]
    fn observe(&mut self, y: &[f64]) {
        for (i, &yi) in y.iter().enumerate().take(self.mask.len()) {
            if !self.mask[i] {
                continue;
            }
            let mag = yi.abs();
            if mag > self.x_max[i] {
                self.x_max[i] = mag;
                let target = self.base.max(mag * self.rtol);
                if target > 2. * self.current[i] {
                    self.current[i] = target;
                    self.changed = true;
                }
            }
        }
    }
}

/// The major steps of a variable-step run: the time points so far, the
/// probes' log, and the major step held until the solver goes on.
struct Majors<'a, 'p> {
    rec: &'a mut Recorder<'p>,
    /// The model's continuous states (the first values of a state vector).
    n_xc: usize,
    tout: Vec<f64>,
    max_points: usize,
    /// Total internal major steps executed (bounded by `MAX_STEPS` even when
    /// SpecifiedOutputTimes skips recording most steps).
    total_steps: u64,
    /// SpecifiedOutputTimes schedule (None: record every major step).
    specified: Option<Vec<f64>>,
    next_spec: usize,
    /// Dynamic AbsTol 'auto' tracker, if any state uses auto-scaled AbsTol.
    auto_atol: Option<AutoAtol>,
    /// The end of the last accepted step: its major step runs when the
    /// solver refreshes the next step's starting derivative, or by the
    /// caller when it returns.
    pending: Option<(f64, Vec<f64>)>,
    /// The end of the interval being integrated: a step end there is
    /// always left to the caller.
    end: f64,
    /// Time and states after a major step that reset the states.
    reset: Option<(f64, Vec<f64>)>,
    /// True when `accepted` asked the solver to stop (segment full or auto
    /// AbsTol grew).
    full: bool,
    /// Values the solver stored in this call; accepted steps and derivative
    /// evaluations seen (the stats of a call stopped by a reset).
    stored: usize,
    steps: usize,
    evals: usize,
}

impl Majors<'_, '_> {
    /// Starts the bookkeeping of one integrate call over [.., end].
    fn begin(&mut self, end: f64) {
        self.pending = None;
        self.end = end;
        self.reset = None;
        self.full = false;
        self.stored = 0;
        self.steps = 0;
        self.evals = 0;
    }

    /// True when time `t` should be recorded into `tout`, `Recorder`, and root
    /// Outports (always true unless `OutputOption` is `SpecifiedOutputTimes`).
    #[inline(always)]
    fn should_record(&mut self, t: f64, unit: f64) -> bool {
        if self.specified.is_none() {
            return true;
        }
        self.should_record_specified(t, unit)
    }

    #[cold]
    #[inline(never)]
    fn should_record_specified(&mut self, t: f64, unit: f64) -> bool {
        let Some(times) = &self.specified else {
            return true;
        };
        while self.next_spec < times.len()
            && times[self.next_spec] < t
            && !same_time(times[self.next_spec], t, unit)
        {
            self.next_spec += 1;
        }
        if times
            .get(self.next_spec)
            .is_some_and(|&ts| same_time(ts, t, unit))
        {
            self.next_spec += 1;
            true
        } else {
            false
        }
    }

    #[cold]
    #[inline(never)]
    fn err_max_steps(name: &str) -> String {
        format!(
            "The run of '{name}' needs more than {MAX_STEPS} steps; shorten the run, raise MaxStep or loosen RelTol."
        )
    }

    #[cold]
    #[inline(never)]
    fn err_max_points(name: &str, max_points: usize) -> String {
        format!(
            "The run of '{name}' needs more than {max_points} time points; shorten the run, raise MaxStep or loosen RelTol."
        )
    }

    /// The major step at `t` with states `x`; records the time point when
    /// scheduled. True when it reset the states (`x` then holds them).
    fn step<const LIVE: bool>(
        &mut self,
        rt: &mut Runtime,
        plan: &Plan,
        t: f64,
        x: &mut [f64],
    ) -> R<bool> {
        self.total_steps += 1;
        if self.total_steps > MAX_STEPS {
            return Err(Self::err_max_steps(rt.name));
        }
        let record = self.should_record(t, plan.unit);
        if record && self.tout.len() >= self.max_points {
            return Err(Self::err_max_points(rt.name, self.max_points));
        }
        let reset = major_step::<LIVE>(rt, plan, t, false, x, (&mut *self.rec, self.n_xc), record)?;
        if record {
            self.tout.push(t);
        }
        Ok(reset)
    }

    /// Runs the held major step before the solver evaluates the next step;
    /// a reset stops the solver (error [`RESET_STOP`]).
    fn flush<const LIVE: bool>(&mut self, rt: &mut Runtime, plan: &Plan) -> R<bool> {
        if self.reset.is_some() {
            return Err(RESET_STOP.into());
        }
        if self.pending.as_ref().is_some_and(|(t, _)| *t == self.end) {
            return Ok(false);
        }
        let Some((t, mut x)) = self.pending.take() else {
            return Ok(false);
        };
        let mut tuned = if LIVE {
            apply_live_tunes(rt, plan, t, &x, self.rec.live, true)?
        } else {
            false
        };
        // Step-end review R23: a Stop Simulation request ends the run at
        // the end of this major step, not at the end of the solver call.
        // The live view's stop lands the same way, so a run stopped inside
        // one integrate call (between two break points) ends here too.
        if self.step::<LIVE>(rt, plan, t, &mut x)?
            || stop_requested(rt.nodes)
            || (LIVE && self.rec.live_stop())
        {
            self.reset = Some((t, x));
            return Err(RESET_STOP.into());
        }
        if LIVE {
            tuned |= apply_live_tunes(rt, plan, t, &x, self.rec.live, true)?;
        }
        Ok(tuned || !plan.flush_preserves_f)
    }
}

/// Applies any pending live parameter tunes between major steps (stage 3 g).
/// Fast path: one atomic load when `live` is attached, zero work when detached.
/// Refused tunes are recorded on `live` so the caller/UI shows them without
/// aborting the run mid-step. When `refresh_constants` is true and at least
/// one tune succeeded, recomputes `SampleTime::Constant` outputs so downstream
/// blocks and minor steps immediately see the tuned values.
#[inline(always)]
fn apply_live_tunes(
    rt: &mut Runtime,
    plan: &Plan,
    t: f64,
    xc: &[f64],
    live: Option<&super::live::Live>,
    refresh_constants: bool,
) -> R<bool> {
    let Some(live) = live else {
        return Ok(false);
    };
    if !live.has_pending_tunes() {
        return Ok(false);
    }
    apply_live_tunes_slow(rt, plan, t, xc, live, refresh_constants)
}

#[cold]
#[inline(never)]
fn apply_live_tunes_slow(
    rt: &mut Runtime,
    plan: &Plan,
    t: f64,
    xc: &[f64],
    live: &super::live::Live,
    refresh_constants: bool,
) -> R<bool> {
    let tunes = live.drain_tunes();
    if tunes.is_empty() {
        return Ok(false);
    }
    let mut applied = false;
    for tune in tunes {
        let Some(node) = rt.nodes.iter_mut().find(|n| n.path == tune.block_path) else {
            live.record_tune_error(format!(
                "Live tune refused: block '{}' is not in the running model.",
                tune.block_path
            ));
            continue;
        };
        match node.block.tune(&tune) {
            Ok(canonical) => {
                let text = canonical.unwrap_or(tune.text);
                live.record_applied_tune(tune.block_path, tune.param, text);
                applied = true;
            }
            Err(err) => {
                live.record_tune_error(format!(
                    "Live tune refused for '{}': {err}",
                    tune.block_path
                ));
            }
        }
    }
    if applied && refresh_constants {
        outputs_pass(rt, &plan.order, (t, true), xc, |node| {
            node.rate == SampleTime::Constant
        })?;
    }
    Ok(applied)
}

/// The continuous states as an ODE: a minor step runs the outputs of the
/// continuous blocks at (t, x), then collects the derivatives. The located
/// zero-crossing signals are its events. With `majors` (variable step) every
/// output point of an accepted step is a major step before the solver takes
/// the next step.
struct Minor<'r, 'm, 'a, 'p, const LIVE: bool> {
    rt: &'r mut Runtime<'m>,
    plan: &'r Plan,
    /// Direction of each zero-crossing signal.
    directions: Vec<i8>,
    majors: Option<Majors<'a, 'p>>,
}

impl<const LIVE: bool> OdeSystem for Minor<'_, '_, '_, '_, LIVE> {
    fn step_start(&mut self) -> crate::Result<bool> {
        match &mut self.majors {
            Some(m) => m.flush::<LIVE>(self.rt, self.plan),
            None => Ok(false),
        }
    }
    fn f(&mut self, t: f64, y: &[f64], dy: &mut [f64]) -> crate::Result<()> {
        if let Some(m) = &mut self.majors {
            m.evals += 1;
        }
        self.plan.minor_outputs(self.rt, t, y)?;
        dy.fill(0.);
        for &b in &self.plan.integrating {
            self.rt.derivatives(b, t, y, dy)?;
        }
        Ok(())
    }
    fn n_events(&self) -> usize {
        self.plan.n_zc
    }
    fn events(&mut self, t: f64, y: &[f64], value: &mut [f64]) -> crate::Result<()> {
        self.plan.zero_crossings(self.rt, t, y, value)
    }
    fn event_direction(&self, i: usize) -> i8 {
        self.directions.get(i).copied().unwrap_or(0)
    }
    fn check_cancel(&self) -> crate::Result<()> {
        check_cancel(self.rt.cancel)
    }
    fn accepted(&mut self, t: f64, y: &[f64], last: bool) -> crate::Result<bool> {
        let Some(m) = &mut self.majors else {
            return Ok(false);
        };
        if m.reset.is_some() {
            return Err(RESET_STOP.into());
        }
        m.stored = m.stored.saturating_add(y.len() + 1);
        if last {
            m.steps += 1;
            let mut auto_changed = false;
            if let Some(auto) = &mut m.auto_atol {
                auto.observe(y);
                auto_changed = auto.changed;
            }
            m.pending = Some((t, y.to_vec()));
            m.full = m.stored >= SEGMENT_VALUES || auto_changed;
            return Ok(m.full);
        }
        // A Refine point inside the step: its major step at once.
        let mut x = y.to_vec();
        if m.step::<LIVE>(self.rt, self.plan, t, &mut x)?
            || stop_requested(self.rt.nodes)
            || (LIVE && m.rec.live_stop())
        {
            m.reset = Some((t, x));
            return Err(RESET_STOP.into());
        }
        Ok(false)
    }
}

/// Builds the runtime blocks' starting values: every block started and
/// initialised, the output store, and the initial states.
#[allow(clippy::type_complexity)]
fn prepare(model: &mut Compiled, info: &RunInfo) -> R<(Vec<f64>, Vec<f64>, Vec<Vec<Signal>>)> {
    let mut xc = vec![0.; model.n_xc];
    let mut xd = vec![0.; model.n_xd];
    let mut store = Vec::with_capacity(model.nodes.len() + 1);
    for node in model.nodes.iter_mut() {
        node.block
            .start(info)
            .map_err(|e| in_block(&node.path, e))?;
        node.block
            .init(&mut xc[node.xc.clone()], &mut xd[node.xd.clone()]);
        store.push(
            node.out_dims
                .iter()
                .enumerate()
                .map(|(i, d)| match node.out_complex.get(i) {
                    Some(true) => Signal::complex_zeros(*d),
                    _ => Signal::zeros(*d),
                })
                .collect(),
        );
    }
    store.push(vec![Signal::zeros(Dims::SCALAR)]);
    if let Some(x0) = &model.config.initial_state {
        xc.copy_from_slice(x0);
    }
    Ok((xc, xd, store))
}

/// True when a block (Stop Simulation) asked the run to stop.
fn stop_requested(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| n.block.stop_requested())
}

/// The sink logs, each with the data type of the sink's input.
fn take_logs(nodes: &mut [Node]) -> Vec<(String, SinkLog)> {
    let types: Vec<_> = nodes
        .iter()
        .map(|node| {
            node.inputs
                .first()
                .and_then(|&(src, port)| nodes.get(src)?.out_types.get(port).copied())
                .unwrap_or_default()
        })
        .collect();
    nodes
        .iter_mut()
        .zip(types)
        .filter_map(|(node, dtype)| {
            let mut log = node.block.take_log()?;
            log.dtype = dtype;
            Some((node.path.clone(), log))
        })
        .collect()
}

/// Runs a compiled model from its start to its stop time. `cancel` stops the
/// run; `max_log_values` bounds the time points and each sink's data.
pub fn run(model: &mut Compiled, cancel: &AtomicBool, max_log_values: usize) -> R<SimResult> {
    run_probed(model, &Probes::default(), cancel, max_log_values)
}

/// [`run`] that also logs the signals and states `probes` names.
pub fn run_probed(
    model: &mut Compiled,
    probes: &Probes,
    cancel: &AtomicBool,
    max_log_values: usize,
) -> R<SimResult> {
    run_live(model, probes, cancel, max_log_values, None)
}

/// [`run_probed`] that also feeds `live` (status, time, traces) once per
/// major step and waits while its pause flag is set. The desktop calls this
/// on its worker thread with an `Arc<Live>` it also holds.
pub fn run_live(
    model: &mut Compiled,
    probes: &Probes,
    cancel: &AtomicBool,
    max_log_values: usize,
    live: Option<&super::live::Live>,
) -> R<SimResult> {
    run_live_inner(model, probes, cancel, max_log_values, live, None)
}

/// [`run_live`] that also invokes `on_pause` on the solver thread whenever a
/// live pause or resume transition is acknowledged.
pub fn run_live_with_callbacks<'a>(
    model: &mut Compiled,
    probes: &'a Probes,
    cancel: &'a AtomicBool,
    max_log_values: usize,
    live: &'a super::live::Live,
    on_pause: &'a mut (dyn FnMut(super::live::PauseTransition) -> R<()> + 'a),
) -> R<SimResult> {
    run_live_inner(
        model,
        probes,
        cancel,
        max_log_values,
        Some(live),
        Some(on_pause),
    )
}

fn run_live_inner<'a>(
    model: &mut Compiled,
    probes: &'a Probes,
    cancel: &'a AtomicBool,
    max_log_values: usize,
    live: Option<&'a super::live::Live>,
    on_pause: Option<PauseHook<'a>>,
) -> R<SimResult> {
    let mut rec = Recorder::new(probes, max_log_values);
    rec.live = live;
    rec.cancel = Some(cancel);
    rec.on_pause = on_pause;
    if let Some(l) = live {
        l.set_in_solver(true);
        l.set_status(super::live::Status::Running);
    }
    let result = run_recorded(model, cancel, max_log_values, &mut rec);
    if let Some(l) = live {
        // A run that ends while paused (stopped or cancelled) clears
        // `pause` first: the Live is reused, and the next run would wait
        // on the stale flag forever.
        l.pause.store(false, Ordering::Release);
        l.clear_pause_callback();
        l.set_in_solver(false);
        l.set_status(super::live::Status::Stopped);
    }
    let (tout, logs) = result?;
    Ok(SimResult {
        tout,
        logs,
        signals: rec.signals,
        states: rec.states,
    })
}

fn run_recorded(
    model: &mut Compiled,
    cancel: &AtomicBool,
    max_log_values: usize,
    rec: &mut Recorder,
) -> R<Logged> {
    match model.var.clone() {
        Some(v) => run_variable(model, &v, cancel, max_log_values, rec),
        None => run_fixed(model, cancel, max_log_values, rec),
    }
}

/// The validation a run makes before its first step, without running it
/// (SimulationCommand 'update'): the fixed-step point count, then
/// [`prepare`], which starts every block — where a block checks its
/// inputs against its parameters (a two-element Bias fed by a
/// three-element signal fails here, as it does in `sim`).
pub fn start_check(model: &mut Compiled, max_log_values: usize) -> R<()> {
    let cfg = model.config.clone();
    let var = model.var.clone();
    if let Some(v) = &var {
        for node in model.nodes.iter_mut() {
            node.block.locate_zero_crossings(v.zero_cross);
        }
    }
    if var.is_none() && cfg.stop.is_finite() {
        let points = cfg.steps + 1;
        if points > max_log_values as u64 {
            return Err(format!(
                "The run of '{}' has {points} time points; the limit is {max_log_values}. Raise FixedStep or shorten the run.",
                model.name
            ));
        }
    }
    let info = RunInfo {
        start: cfg.start,
        stop: cfg.stop,
        fixed_step: var.is_none().then_some(cfg.step),
        max_log_values,
    };
    prepare(model, &info).map(|_| ())
}

/// The major-step times and the sink logs of a run.
type Logged = (Vec<f64>, Vec<(String, SinkLog)>);

#[inline(never)]
fn run_fixed(
    model: &mut Compiled,
    cancel: &AtomicBool,
    max_log_values: usize,
    rec: &mut Recorder,
) -> R<Logged> {
    if rec.live.is_some() {
        run_fixed_inner::<true>(model, cancel, max_log_values, rec)
    } else {
        run_fixed_inner::<false>(model, cancel, max_log_values, rec)
    }
}

#[inline(never)]
fn run_fixed_inner<const LIVE: bool>(
    model: &mut Compiled,
    cancel: &AtomicBool,
    max_log_values: usize,
    rec: &mut Recorder,
) -> R<Logged> {
    let mut cfg = model.config.clone();
    if cfg.stop.is_infinite() {
        // StopTime inf: run until stopped, at most as many steps as can be logged.
        cfg.steps = cfg.steps.min((max_log_values as u64).saturating_sub(1));
    }
    let points = cfg.steps + 1;
    if points > max_log_values as u64 {
        return Err(format!(
            "The run of '{}' has {points} time points; the limit is {max_log_values}. Raise FixedStep or shorten the run.",
            model.name
        ));
    }
    let info = RunInfo {
        start: cfg.start,
        stop: cfg.stop,
        fixed_step: Some(cfg.step),
        max_log_values,
    };
    let (mut xc, xd, store) = prepare(model, &info)?;
    let plan = Plan::new(&model.nodes, &model.order, &model.loops, false, 1.);
    let mut rt = Runtime::new(
        (&mut model.nodes[..], &model.loops, &model.name),
        store,
        xd,
        cancel,
    );
    rt.guess_loops(cfg.start, &xc)?;
    // The last step is the stop time itself when the span is a whole number
    // of steps.
    let lands =
        cfg.steps > 0 && whole_steps(cfg.stop - cfg.start, cfg.step) == Some(cfg.steps as i64);
    let mut tout = Vec::with_capacity(points as usize);
    for n in 0..=cfg.steps {
        if LIVE && let Some(l) = rec.live {
            rec.wait_while_paused(cancel)?;
            check_cancel(&l.cancel)?;
        }
        check_cancel(cancel)?;
        // The live view's stop ends the run before the next step's work
        // (n > 0: a run keeps its initial point, as the variable-step one
        // does; a Stop Simulation block asks during its own step, so its
        // check stays at the step's end below).
        if LIVE && n > 0 && rec.live_stop() {
            break;
        }
        let t = if n == cfg.steps && lands {
            cfg.stop
        } else {
            cfg.start + n as f64 * cfg.step
        };
        if LIVE && !rec.live_stop() {
            apply_live_tunes(&mut rt, &plan, t, &xc, rec.live, n > 0)?;
        }
        // Major step: outputs, then the updates (logging, discrete states).
        for &b in &plan.state_out {
            rt.state_outputs(b, t, true, &xc)?;
        }
        // Before its first hit a block with discrete states shows them.
        outputs_pass(&mut rt, &plan.order, (t, true), &xc, |node| {
            node.hit.at(n) || (n == 0 && !node.xd.is_empty())
        })?;
        tout.push(t);
        rec.log_probes(&rt.store, &xc)?;
        for &b in &plan.blocks {
            if rt.nodes[b].hit.at(n) {
                rt.update(b, t, &mut xc)?;
            }
        }
        if LIVE {
            rec.publish_live(t, &rt.store, rt.nodes)?;
        }
        if n == cfg.steps || stop_requested(rt.nodes) || (LIVE && rec.live_stop()) {
            break;
        }
        if !xc.is_empty() && cfg.order > 0 {
            if LIVE {
                apply_live_tunes(&mut rt, &plan, t, &xc, rec.live, true)?;
            }
            let mut minor = Minor::<LIVE> {
                rt: &mut rt,
                plan: &plan,
                directions: Vec::new(),
                majors: None,
            };
            xc = fixed_step(cfg.order, &mut minor, t, &xc, cfg.step)?;
        }
    }
    let logs = take_logs(rt.nodes);
    Ok((tout, logs))
}

/// True when a block of this rate runs in the major step at `t` (`unit`:
/// the run's [`time_unit`]).
fn runs_at(rate: SampleTime, t: f64, first: bool, unit: f64) -> bool {
    match rate {
        SampleTime::Constant => first,
        SampleTime::Discrete { period, offset } => {
            let k = ((t - offset) / period).round();
            k >= 0. && same_time(offset + k * period, t, unit)
        }
        _ => true,
    }
}

/// A major step of a variable-step run at time `t`: state outputs, the
/// outputs of the blocks with a hit (modes latch), the probes' log point,
/// then the updates. True when an update reset continuous states (`x` then
/// holds them). `log` takes the first `n` values of `x`, the model's states.
fn major_step<const LIVE: bool>(
    rt: &mut Runtime,
    plan: &Plan,
    t: f64,
    first: bool,
    x: &mut [f64],
    log: (&mut Recorder, usize),
    record: bool,
) -> R<bool> {
    for &b in &plan.state_out {
        rt.state_outputs(b, t, true, x)?;
    }
    outputs_pass(rt, &plan.order, (t, true), x, |node| {
        runs_at(node.rate, t, first, plan.unit) || (first && !node.xd.is_empty())
    })?;
    let (rec, n_xc) = log;
    if record {
        rec.log_probes(&rt.store, &x[..n_xc])?;
    }
    let mut reset = false;
    for &b in &plan.blocks {
        if runs_at(rt.nodes[b].rate, t, first, plan.unit) {
            if !record && rt.nodes[b].is_outport {
                continue;
            }
            reset |= rt.update(b, t, x)?;
        }
    }
    if LIVE {
        rec.publish_live(t, &rt.store, rt.nodes)?;
    }
    Ok(reset)
}

/// The times a variable-step run must land on.
struct Breaks {
    start: f64,
    stop: f64,
    /// (period, offset) of every discrete rate.
    rates: Vec<(f64, f64)>,
    /// Sorted unique user-specified OutputTimes within [start, stop].
    output_times: Vec<f64>,
    /// Blocks that may report time hits.
    timed: Vec<usize>,
    /// MaxStep: the spacing of the break grid of a model without continuous
    /// states and discrete rates.
    grid: Option<f64>,
    /// The run's [`time_unit`].
    unit: f64,
}

impl Breaks {
    /// The next break after `t`. Of the candidates within [`same_time`] of
    /// the earliest, the stop time wins, then a sample hit, then an output
    /// time, then the grid, then a block time hit (so a decimal Step time on a
    /// sample hit keeps the hit's value).
    fn next(&self, rt: &Runtime, t: f64) -> R<f64> {
        let mut candidates: Vec<(f64, u8)> = vec![(self.stop, 0)];
        let later = |h: f64| h > t && !same_time(h, t, self.unit);
        for &(period, offset) in &self.rates {
            let k = ((t - offset) / period).ceil().max(0.);
            let mut h = offset + k * period;
            if !later(h) {
                h = offset + (k + 1.) * period;
            }
            candidates.push((h, 1));
        }
        if !self.output_times.is_empty() {
            let idx = self.output_times.partition_point(|&h| !later(h));
            if let Some(&h) = self.output_times.get(idx) {
                candidates.push((h, 2));
            }
        }
        if let Some(g) = self.grid {
            // StartTime + k * MaxStep, computed afresh so no error builds up;
            // the index comes straight from t (rounding may need one more).
            let k = ((t - self.start) / g).floor().max(0.);
            let h = (1..=3)
                .map(|j| self.start + (k + j as f64) * g)
                .find(|h| later(*h))
                .ok_or_else(|| {
                    format!("MaxStep {g} is below the time resolution at time {t}; raise MaxStep.")
                })?;
            candidates.push((h, 3));
        }
        for &b in &self.timed {
            let mut after = t;
            // Skip hits that fall on `t` itself (a few at most).
            for _ in 0..64 {
                match rt.nodes[b].block.time_hits(after) {
                    Some(h) if h.is_finite() && h > after => {
                        if later(h) {
                            candidates.push((h, 4));
                            break;
                        }
                        after = h;
                    }
                    _ => break,
                }
            }
        }
        let earliest = candidates.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
        Ok(candidates
            .iter()
            .filter(|c| c.0 <= earliest || same_time(c.0, earliest, self.unit))
            .min_by_key(|c| c.1)
            .map_or(self.stop, |c| c.0)
            .min(self.stop))
    }
}

/// Moves a located crossing time (and, along the pre-crossing derivative, the
/// continuous states) forward by a few ulps until every fired signal has left
/// zero (at most up to `limit`), so the major step there sees the new side and
/// latches the new mode. If no small nudge moves the signal off zero, keeps
/// `(te, x)` unchanged rather than teleporting `t`.
fn past_crossing(
    rt: &mut Runtime,
    plan: &Plan,
    te: f64,
    x: &mut [f64],
    fired: &[usize],
    limit: f64,
) -> R<f64> {
    let mut z = vec![0.; plan.n_zc];
    plan.zero_crossings(rt, te, x, &mut z)?;
    if fired.iter().all(|&i| z.get(i).is_none_or(|v| *v != 0.)) {
        return Ok(te);
    }
    let mut dx = vec![0.; x.len()];
    for &b in &plan.integrating {
        rt.derivatives(b, te, x, &mut dx)?;
    }
    let mut x_try = vec![0.; x.len()];
    let mut nudge = (te.abs() * f64::EPSILON).max(f64::MIN_POSITIVE);
    for _ in 0..16 {
        let next = te + nudge;
        if next >= limit {
            break;
        }
        let dt = next - te;
        for ((dst, &x0), &d) in x_try.iter_mut().zip(x.iter()).zip(&dx) {
            *dst = x0 + d * dt;
        }
        plan.zero_crossings(rt, next, &x_try, &mut z)?;
        if fired.iter().all(|&i| z.get(i).is_none_or(|v| *v != 0.)) {
            x.copy_from_slice(&x_try);
            return Ok(next);
        }
        nudge *= 2.;
    }
    Ok(te)
}

#[inline(never)]
fn run_variable(
    model: &mut Compiled,
    v: &VarStep,
    cancel: &AtomicBool,
    max_log_values: usize,
    rec: &mut Recorder,
) -> R<Logged> {
    if rec.live.is_some() {
        run_variable_inner::<true>(model, v, cancel, max_log_values, rec)
    } else {
        run_variable_inner::<false>(model, v, cancel, max_log_values, rec)
    }
}

#[inline(never)]
fn run_variable_inner<const LIVE: bool>(
    model: &mut Compiled,
    v: &VarStep,
    cancel: &AtomicBool,
    max_log_values: usize,
    rec: &mut Recorder,
) -> R<Logged> {
    let cfg = model.config.clone();
    let max_points = max_log_values.min(MAX_STEPS as usize + 1);
    for node in model.nodes.iter_mut() {
        node.block.locate_zero_crossings(v.zero_cross);
    }
    let info = RunInfo {
        start: cfg.start,
        stop: cfg.stop,
        fixed_step: None,
        max_log_values,
    };
    let span = cfg.stop - cfg.start;
    let min_period = model
        .nodes
        .iter()
        .filter_map(|node| match node.rate {
            SampleTime::Discrete { period, .. } if period > 0. => Some(period),
            _ => None,
        })
        .fold(f64::INFINITY, f64::min);
    let unit = time_unit(cfg.start, cfg.stop, min_period);
    if span > 0. && (span < f64::MIN_POSITIVE || same_time(cfg.start, cfg.stop, unit)) {
        return Err(format!(
            "The run of '{}' from StartTime {:e} to StopTime {:e} is too short to step: its span {span:e} is below the run's time resolution. Lengthen the run or move it nearer t = 0.",
            model.name, cfg.start, cfg.stop
        ));
    }
    let (xc, xd, store) = prepare(model, &info)?;
    let plan = Plan::new(&model.nodes, &model.order, &model.loops, true, unit);
    let n_xc = model.n_xc;
    let mut rates: Vec<(f64, f64)> = model
        .nodes
        .iter()
        .filter_map(|node| match node.rate {
            SampleTime::Discrete { period, offset } => Some((period, offset)),
            _ => None,
        })
        .collect();
    rates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    rates.dedup();
    let breaks = Breaks {
        start: cfg.start,
        stop: cfg.stop,
        grid: (n_xc == 0 && rates.is_empty()).then_some(v.max_step),
        rates,
        output_times: v.output_times.clone(),
        timed: (0..model.nodes.len())
            .filter(|b| {
                matches!(
                    model.nodes[*b].rate,
                    SampleTime::Continuous | SampleTime::FixedInMinorStep
                )
            })
            .collect(),
        unit,
    };
    let effective_refine = if v.output_option == OutputOption::RefineOutputTimes {
        v.refine
    } else {
        1
    };
    let specified_only = v.output_option == OutputOption::SpecifiedOutputTimes;
    if let Some(g) = breaks.grid {
        // Refuse a grid too fine to step before stepping it.
        let steps = (span / g).floor();
        if span.is_finite()
            && (steps > MAX_STEPS as f64 || (!specified_only && steps >= max_points as f64))
        {
            return Err(format!(
                "The run of '{}' steps on the MaxStep grid ({g}) and needs more than {} time points; raise MaxStep or shorten the run.",
                model.name,
                (MAX_STEPS as usize).min(max_points)
            ));
        }
    }
    // Without continuous states a dummy state carries the integration that
    // locates the crossings.
    let integrating = n_xc > 0 || plan.n_zc > 0;
    let solver = if n_xc > 0 {
        cfg.solver.as_str()
    } else {
        "ode45"
    };
    let mut x = if n_xc > 0 {
        xc
    } else if integrating {
        vec![0.]
    } else {
        Vec::new()
    };
    if specified_only && v.output_times.len() > max_points {
        return Err(format!(
            "The run of '{}' requests {} OutputTimes; the limit is {max_points}.",
            model.name,
            v.output_times.len()
        ));
    }
    if integrating {
        // Every accepted step gives Refine points of all states (the first
        // step also stores the initial point); each step is at most MaxStep
        // long. ode45/ode23 store up to MAX_ELEMENTS, the other solvers less.
        let per_step = (x.len() + 1).saturating_mul(effective_refine.saturating_add(1));
        let limit = MAX_ELEMENTS.min(MAX_SOLUTION_VALUES);
        if per_step > limit {
            return Err(format!(
                "The run of '{}' stores {per_step} values per solver step (Refine {} time points of {} states); the limit is {limit}. Lower Refine.",
                model.name,
                effective_refine,
                x.len()
            ));
        }
        // The time points as `Majors::step` counts them against
        // `max_points`: the initial point, then Refine per accepted step,
        // spaced evenly inside it. A step is at most MaxStep long, but the
        // last step of each integrate call may stretch by 10% to land on the
        // call's end. Without breaks inside the run (no discrete rate, zero
        // crossing or time hit) the one call ends at StopTime: it takes at
        // least ceil(span / MaxStep - 0.1) steps. Otherwise every call may
        // stretch, so each 1.1 * MaxStep of the span holds Refine points.
        let timed_hit = breaks.timed.iter().any(|&b| {
            model.nodes[b]
                .block
                .time_hits(cfg.start)
                .is_some_and(|h| h.is_finite() && h < cfg.stop)
        });
        let one_call = breaks.rates.is_empty()
            && breaks.output_times.is_empty()
            && breaks.grid.is_none()
            && plan.n_zc == 0
            && !timed_hit;
        let ratio = span / v.max_step;
        // Rounding of the solver's time sums: never refuse a run that fits.
        let slack = 1e-9 * ratio;
        let refine = effective_refine as f64;
        let least = if one_call {
            1. + (ratio - 0.1 - slack).ceil().max(1.) * refine
        } else {
            1. + (ratio * refine / 1.1 - slack * refine).ceil().max(1.)
        };
        let point_limit = if specified_only {
            MAX_STEPS as f64
        } else {
            max_points as f64
        };
        if least > point_limit {
            return Err(format!(
                "The run of '{}' needs at least {least:.0} time points (Refine {} per step of at most MaxStep {}, and the initial point); the limit is {max_points}. Lower Refine, raise MaxStep or shorten the run.",
                model.name, effective_refine, v.max_step
            ));
        }
    }
    // Assemble per-state AbsTol: start from the model's AbsTol (with auto
    // scaling initialized per the public solver doc), then apply per-block
    // AbsoluteTolerance overrides (e.g. Integrator) on each block's slice.
    let has_block_atol = n_xc > 0
        && model
            .nodes
            .iter()
            .any(|node| !node.xc.is_empty() && node.block.abs_tol().is_some());
    let (init_atol, auto_atol) = if n_xc == 0 {
        (vec![1e-6], None)
    } else if !v.auto_atol && !has_block_atol {
        (v.atol.clone(), None)
    } else {
        let base = v.rtol.min(1e-3) * 1e-3;
        let mut atol = vec![0.; n_xc];
        let mut mask = vec![false; n_xc];
        let mut x_max = vec![0.; n_xc];
        for i in 0..n_xc {
            x_max[i] = x[i].abs();
            if v.auto_atol {
                mask[i] = true;
                atol[i] = base.max(x_max[i] * v.rtol);
            } else {
                atol[i] = v.atol[if v.atol.len() == 1 { 0 } else { i }];
            }
        }
        for node in &model.nodes {
            if !node.xc.is_empty()
                && let Some(block_atol) = node.block.abs_tol()
            {
                for (k, slot) in node.xc.clone().enumerate() {
                    atol[slot] = block_atol[if block_atol.len() == 1 { 0 } else { k }];
                    mask[slot] = false;
                }
            }
        }
        let tracker = mask.iter().any(|&on| on).then(|| AutoAtol {
            rtol: v.rtol,
            base,
            mask,
            x_max,
            current: atol.clone(),
            changed: false,
        });
        (atol, tracker)
    };
    let mut opts = IntegrateOpts {
        rtol: v.rtol,
        atol: init_atol,
        hmax: v.max_step,
        h0: v.initial_step,
        refine: effective_refine,
        max_steps: 0,
    };
    let mut stats = [0usize; 3];
    let mut rt = Runtime::new(
        (&mut model.nodes[..], &model.loops, &model.name),
        store,
        xd,
        cancel,
    );
    rt.guess_loops(cfg.start, &x)?;
    let mut t = cfg.start;
    let specified = specified_only.then(|| v.output_times.clone());
    let mut next_spec = 0usize;
    let record_start = match &specified {
        None => true,
        Some(times) => {
            if times.first().is_some_and(|&ts| same_time(ts, t, unit)) {
                next_spec = 1;
                true
            } else {
                false
            }
        }
    };
    if LIVE {
        apply_live_tunes(&mut rt, &plan, t, &x, rec.live, false)?;
    }
    major_step::<LIVE>(
        &mut rt,
        &plan,
        t,
        true,
        &mut x,
        (&mut *rec, n_xc),
        record_start,
    )?;
    let directions = plan
        .zc
        .iter()
        .flat_map(|(b, range)| {
            let block = &rt.nodes[*b].block;
            (0..range.len())
                .map(|i| block.zc_direction(i))
                .collect::<Vec<_>>()
        })
        .collect();
    let live = rec.live;
    let mut minor = Minor::<LIVE> {
        rt: &mut rt,
        plan: &plan,
        directions,
        majors: Some(Majors {
            rec,
            n_xc,
            tout: if record_start {
                vec![cfg.start]
            } else {
                Vec::new()
            },
            max_points,
            total_steps: 1,
            specified,
            next_spec,
            auto_atol,
            pending: None,
            end: cfg.stop,
            reset: None,
            full: false,
            stored: 0,
            steps: 0,
            evals: 0,
        }),
    };
    // The chattering guard: crossings in a row, each at nearly the time of
    // the one before.
    let (mut chatter, mut last_event) = (0usize, f64::NEG_INFINITY);
    while t < cfg.stop
        && !same_time(t, cfg.stop, unit)
        && !stop_requested(minor.rt.nodes)
        && !(LIVE && live.is_some_and(|l| l.stop_requested()))
    {
        if LIVE && let Some(l) = live {
            let m = minor.majors.as_mut().expect("variable-step majors");
            m.rec.wait_while_paused(cancel)?;
            check_cancel(&l.cancel)?;
        }
        check_cancel(cancel)?;
        let t_next = breaks.next(minor.rt, t)?;
        if !integrating {
            t = t_next;
            if LIVE {
                apply_live_tunes(minor.rt, &plan, t, &x, live, true)?;
            }
            let m = minor.majors.as_mut().expect("variable-step majors");
            m.step::<LIVE>(minor.rt, &plan, t, &mut x)?;
            continue;
        }
        if LIVE {
            apply_live_tunes(minor.rt, &plan, t, &x, live, true)?;
        }
        minor
            .majors
            .as_mut()
            .expect("variable-step majors")
            .begin(t_next);
        let result = integrate(solver, &mut minor, t, t_next, &x, &opts);
        let m = minor.majors.as_mut().expect("variable-step majors");
        if let Some((tr, xr)) = m.reset.take() {
            // A major step inside the call reset the states: continue from
            // them (the solver stopped there).
            stats[0] += m.steps;
            stats[2] += m.evals;
            x = xr;
            t = tr;
            if let Some(auto) = &mut m.auto_atol {
                auto.observe(&x);
                if auto.changed {
                    opts.atol.copy_from_slice(&auto.current);
                    auto.changed = false;
                }
            }
            opts.h0 = None;
            continue;
        }
        let seg = result?;
        // InitialStep sizes the first step of the run only; a call cut for
        // its stored values goes on with its last step size.
        opts.h0 = None;
        if let Some(auto) = &mut m.auto_atol
            && auto.changed
        {
            opts.atol.copy_from_slice(&auto.current);
            auto.changed = false;
        }
        for (total, add) in stats.iter_mut().zip(seg.stats) {
            *total += add;
        }
        let Some((tp, y)) = m.pending.take() else {
            // The step end already ran (the solver evaluated past it).
            let last = seg.t.len() - 1;
            t = seg.t[last];
            x.clone_from(&seg.y[last]);
            continue;
        };
        x = y;
        let tk = match &seg.event {
            Some((te, _, fired)) => {
                let tk = past_crossing(minor.rt, &plan, *te, &mut x, fired, t_next)?;
                let span = CHATTER_SPAN * f64::EPSILON * tk.abs().max(unit);
                chatter = if tk - last_event <= span {
                    chatter + 1
                } else {
                    0
                };
                last_event = tk;
                if chatter >= CHATTER_LIMIT {
                    let path = fired
                        .first()
                        .and_then(|i| plan.zc_block(*i))
                        .map_or(model.name.as_str(), |b| minor.rt.nodes[b].path.as_str());
                    return Err(in_block(
                        path,
                        format!(
                            "at time {tk}, the run met more than {CHATTER_LIMIT} consecutive zero crossings within {span:e} s of each other (chattering). Set ZeroCross 'off' on the block or ZeroCrossControl 'DisableAll' on the model, or change the model so the signal does not keep crossing zero."
                        ),
                    ));
                }
                tk
            }
            // Cut short for its stored values or auto AbsTol update: go on
            // from the step end.
            None if m.full && !same_time(tp, t_next, unit) => {
                opts.h0 = (seg.h_last > 0.).then_some(seg.h_last);
                tp
            }
            // The interval ends exactly on its break time.
            None => t_next,
        };
        if LIVE {
            apply_live_tunes(minor.rt, &plan, tk, &x, live, true)?;
        }
        let m = minor.majors.as_mut().expect("variable-step majors");
        m.step::<LIVE>(minor.rt, &plan, tk, &mut x)?;
        if let Some(auto) = &mut m.auto_atol {
            auto.observe(&x);
            if auto.changed {
                opts.atol.copy_from_slice(&auto.current);
                auto.changed = false;
            }
        }
        t = tk;
    }
    let tout = std::mem::take(&mut minor.majors.as_mut().expect("variable-step majors").tout);
    drop(minor);
    let logs = take_logs(rt.nodes);
    model.stats = stats;
    Ok((tout, logs))
}
