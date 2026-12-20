//! Plain-Rust access to the interpreter's ODE solvers, one interval at a time.
//! The block-simulation solver loop (src/blocksim/solve.rs) integrates its
//! continuous states through `integrate`, which runs the very same code paths as
//! ode45/ode23 (src/engine/ode.rs) and ode113/ode15s/ode23s/ode23t/ode23tb
//! (src/engine/ode_more/ivp.rs); only the callbacks differ. Every event is
//! terminal. `fixed_step` is one step of the fixed-step ode1..ode5 methods.
// The consumer (src/blocksim/solve.rs) lands in a later piece.
#![allow(dead_code)]

use super::ode::{OdeCallbacks, OdeMethod, OdeProblem, ode_integrate};
use super::ode_more::ivp::{self, JacKind, MassKind, Model, OutAt, Setup};
use crate::Result;

/// The problem: dy/dt = f(t, y) plus optional zero-crossing functions.
pub(crate) trait OdeSystem {
    fn f(&mut self, t: f64, y: &[f64], dy: &mut [f64]) -> Result<()>;
    fn n_events(&self) -> usize {
        0
    }
    fn events(&mut self, _t: f64, _y: &[f64], _value: &mut [f64]) -> Result<()> {
        Ok(())
    }
    /// -1: only falling crossings, +1: only rising, 0: both.
    fn event_direction(&self, _i: usize) -> i8 {
        0
    }
    fn check_cancel(&self) -> Result<()> {
        Ok(())
    }
    /// Prepare a new step before the solver uses its cached derivative.
    /// True requests a fresh f(t, y); false preserves the usual solver path.
    fn step_start(&mut self) -> Result<bool> {
        Ok(false)
    }
    /// Called once per output point of every accepted step, in time order:
    /// the Refine points, then the step end (`last`). For a step cut by a
    /// terminal event the step end is the event. Ok(true) stops the solver
    /// after this step (the segment then ends at the step end).
    fn accepted(&mut self, _t: f64, _y: &[f64], _last: bool) -> Result<bool> {
        Ok(false)
    }
}

/// Most values (time points times states plus one) one ode113/stiff solver
/// run may store; ode45/ode23 allow up to `MAX_ELEMENTS`.
pub(crate) const MAX_SOLUTION_VALUES: usize = ivp::MAX_VALUES;

/// Solver settings for one interval. `hmax` is capped at the interval length;
/// `f64::INFINITY` means no cap beyond that. `max_steps` 0 means unlimited.
#[derive(Clone, Debug)]
pub(crate) struct IntegrateOpts {
    pub(crate) rtol: f64,
    /// One entry, or one per state.
    pub(crate) atol: Vec<f64>,
    pub(crate) hmax: f64,
    pub(crate) h0: Option<f64>,
    /// Output points per accepted step (1: step ends only).
    pub(crate) refine: usize,
    pub(crate) max_steps: usize,
}

impl Default for IntegrateOpts {
    /// The odeset defaults except MaxStep (interpreter: 0.1 * span) and Refine.
    fn default() -> Self {
        IntegrateOpts {
            rtol: 1e-3,
            atol: vec![1e-6],
            hmax: f64::INFINITY,
            h0: None,
            refine: 1,
            max_steps: 0,
        }
    }
}

/// The solution over one interval.
#[derive(Clone, Debug)]
pub(crate) struct Segment {
    /// Output times, starting with t0 and ending at t1 or at the event.
    pub(crate) t: Vec<f64>,
    pub(crate) y: Vec<Vec<f64>>,
    /// First terminal crossing: time, state and 0-based indices of every event
    /// located there. The segment ends at this time.
    pub(crate) event: Option<(f64, Vec<f64>, Vec<usize>)>,
    /// Length of the last accepted step (uncut by an event); 0 if none.
    pub(crate) h_last: f64,
    /// Accepted steps, failed attempts, derivative evaluations (the solver's
    /// sol.stats counts; stiff solvers include numerical-Jacobian evaluations).
    pub(crate) stats: [usize; 3],
}

pub(crate) const SOLVERS: [&str; 7] = [
    "ode45", "ode23", "ode113", "ode15s", "ode23s", "ode23t", "ode23tb",
];

fn eval_f(sys: &mut dyn OdeSystem, t: f64, y: &[f64]) -> Result<Vec<f64>> {
    sys.check_cancel()?;
    let mut dy = vec![0.; y.len()];
    sys.f(t, y, &mut dy)?;
    Ok(dy)
}

fn eval_events(sys: &mut dyn OdeSystem, t: f64, y: &[f64]) -> Result<EventValues> {
    let n = sys.n_events();
    let mut value = vec![0.; n];
    sys.events(t, y, &mut value)?;
    let direction = (0..n)
        .map(|i| f64::from(sys.event_direction(i).signum()))
        .collect();
    Ok((value, vec![1.; n], direction))
}

type EventValues = (Vec<f64>, Vec<f64>, Vec<f64>);

/// Counts accepted steps through the per-step output callback.
struct StepLimit {
    max: usize,
    seen: usize,
}
impl StepLimit {
    fn step(&mut self, t: Option<&f64>) -> Result<bool> {
        self.seen += 1;
        if self.max > 0 && self.seen > self.max {
            return Err(format!(
                "Integration exceeded {} steps (at t={}).",
                self.max,
                t.copied().unwrap_or(f64::NAN)
            ));
        }
        Ok(false)
    }
}

/// Hands the output points of one accepted step to `OdeSystem::accepted`;
/// true when it asks to stop.
fn accepted<'y>(
    sys: &mut dyn OdeSystem,
    t: &[f64],
    y: impl Iterator<Item = &'y [f64]>,
) -> Result<bool> {
    let mut stop = false;
    let n = t.len();
    for (k, (&tk, yk)) in t.iter().zip(y).enumerate() {
        stop |= sys.accepted(tk, yk, k + 1 == n)?;
    }
    Ok(stop)
}

/// OdeCallbacks (ode45/ode23) around an OdeSystem.
struct RkAdapter<'a> {
    sys: &'a mut dyn OdeSystem,
    limit: StepLimit,
}
impl OdeCallbacks for RkAdapter<'_> {
    fn step_start(&mut self) -> Result<bool> {
        self.sys.step_start()
    }
    fn derivative(&mut self, t: f64, y: &[f64]) -> Result<Vec<f64>> {
        eval_f(self.sys, t, y)
    }
    fn events(&mut self, t: f64, y: &[f64]) -> Result<EventValues> {
        eval_events(self.sys, t, y)
    }
    fn output(&mut self, t: &[f64], y: &[f64]) -> Result<bool> {
        self.limit.step(t.last())?;
        let neq = y.len() / t.len().max(1);
        accepted(self.sys, t, y.chunks(neq.max(1)))
    }
}

/// ivp::Model (ode113 and the stiff solvers) around an OdeSystem. The
/// Jacobian is numerical (JacKind::Numeric) and there is no mass matrix.
struct IvpAdapter<'a> {
    sys: &'a mut dyn OdeSystem,
    limit: StepLimit,
}
impl Model for IvpAdapter<'_> {
    fn step_start(&mut self) -> Result<bool> {
        self.sys.step_start()
    }
    fn f(&mut self, t: f64, y: &[f64]) -> Result<Vec<f64>> {
        eval_f(self.sys, t, y)
    }
    fn jac(&mut self, _t: f64, _y: &[f64]) -> Result<Vec<f64>> {
        Err("integrate: no analytic Jacobian".into())
    }
    fn mass(&mut self, _t: f64, y: &[f64]) -> Result<Vec<f64>> {
        Ok(ivp::identity(y.len()))
    }
    fn events(&mut self, t: f64, y: &[f64]) -> Result<EventValues> {
        eval_events(self.sys, t, y)
    }
    fn output(&mut self, t: &[f64], y: &[Vec<f64>]) -> Result<bool> {
        self.limit.step(t.last())?;
        accepted(self.sys, t, y.iter().map(Vec::as_slice))
    }
    fn check_cancel(&self) -> Result<()> {
        self.sys.check_cancel()
    }
}

fn failure_error(t: f64, hmin: f64) -> String {
    format!(
        "Integration stopped at t={t:e}; meeting the tolerances would require a step below the minimum ({hmin:e})."
    )
}

/// The first terminal event of `t`/`y`/1-based `i` lists, with 0-based indices.
fn first_event(t: &[f64], y: &[Vec<f64>], i: &[usize]) -> Option<(f64, Vec<f64>, Vec<usize>)> {
    let te = *t.last()?;
    let ye = y.last()?.clone();
    let mut idx: Vec<usize> = i.iter().map(|k| k - 1).collect();
    idx.sort_unstable();
    idx.dedup();
    Some((te, ye, idx))
}

/// Integrates `sys` from t0 to t1 (either direction) with one of SOLVERS.
/// Stops at the first located event crossing (all events are terminal).
#[allow(clippy::neg_cmp_op_on_partial_ord)]
pub(crate) fn integrate(
    solver: &str,
    sys: &mut dyn OdeSystem,
    t0: f64,
    t1: f64,
    y0: &[f64],
    o: &IntegrateOpts,
) -> Result<Segment> {
    if !SOLVERS.contains(&solver) {
        return Err(format!("integrate: unknown solver '{solver}'"));
    }
    if !t0.is_finite() || !t1.is_finite() || t0 == t1 {
        return Err("integrate: the interval ends must be finite and different.".into());
    }
    let neq = y0.len();
    if neq == 0 || y0.iter().any(|v| !v.is_finite()) {
        return Err("integrate: initial states must be nonempty and finite.".into());
    }
    if !(o.rtol > 0.) {
        return Err("RelTol must be a positive scalar.".into());
    }
    // As the interpreter's ode functions do (without the warning).
    let rtol = o.rtol.max(100. * f64::EPSILON);
    if (o.atol.len() != 1 && o.atol.len() != neq) || o.atol.iter().any(|a| !(*a > 0.)) {
        return Err(format!(
            "AbsTol must be positive: a scalar or a vector of length {neq}."
        ));
    }
    let span = (t1 - t0).abs();
    let hmax = span.min(o.hmax.abs());
    if !(hmax > 0.) {
        return Err("Option 'MaxStep' must be greater than zero.".into());
    }
    let htry = o.h0.map(f64::abs);
    if htry.is_some_and(|h| !(h > 0.)) {
        return Err("Option 'InitialStep' must be greater than zero.".into());
    }
    if o.refine == 0 || o.refine > 1_000_000 {
        return Err("Refine must be a positive integer of at most 1000000".into());
    }
    let threshold: Vec<f64> = (0..neq)
        .map(|i| o.atol[if o.atol.len() == 1 { 0 } else { i }] / rtol)
        .collect();
    let has_events = sys.n_events() > 0;
    sys.check_cancel()?;
    let limit = StepLimit {
        max: o.max_steps,
        seen: 0,
    };
    let tspan = [t0, t1];
    match solver {
        "ode45" | "ode23" => {
            let method = if solver == "ode45" {
                OdeMethod::DormandPrince45
            } else {
                OdeMethod::BogackiShampine23
            };
            let problem = OdeProblem {
                method,
                tspan: tspan.to_vec(),
                next: 1,
                t0,
                tfinal: t1,
                htspan: span,
                y0: y0.to_vec(),
                rtol,
                threshold,
                hmax,
                htry,
                refine: o.refine,
                keep_stages: false,
                solution_output: false,
                non_negative: Vec::new(),
            };
            let mut adapter = RkAdapter { sys, limit };
            let f0 = adapter.derivative(t0, y0)?;
            let values = if has_events {
                Some(adapter.events(t0, y0)?.0)
            } else {
                None
            };
            let out = ode_integrate(&problem, f0, &mut adapter, values)?;
            if let Some((t, hmin)) = out.failure {
                return Err(failure_error(t, hmin));
            }
            let event = out
                .events
                .as_ref()
                .filter(|e| e.stop)
                .and_then(|e| first_event(&e.t, &e.y, &e.i));
            Ok(Segment {
                y: out.y.chunks(neq).map(<[f64]>::to_vec).collect(),
                t: out.t,
                event,
                h_last: out.h_last,
                stats: [out.steps, out.failed, out.evals],
            })
        }
        _ => {
            let opts = ivp::Opts {
                rtol,
                atol: o.atol.clone(),
                normcontrol: false,
                threshold,
                hmax,
                htry,
                htspan: span,
                maxorder: 5,
                bdf: false,
                jac: JacKind::Numeric,
                jconstant: false,
                mass: MassKind::None,
                mass_singular: "maybe".into(),
                initial_slope: None,
                events: has_events,
                non_negative: Vec::new(),
            };
            let mut adapter = IvpAdapter { sys, limit };
            let f0 = adapter.f(t0, y0)?;
            let valt = if has_events {
                Some(adapter.events(t0, y0)?.0)
            } else {
                None
            };
            let setup = Setup {
                tspan: &tspan,
                y0,
                f0,
                valt,
                m0: None,
                at: if o.refine > 1 {
                    OutAt::Refined(o.refine)
                } else {
                    OutAt::Steps
                },
            };
            let out = match solver {
                "ode113" => ivp::ode113(&mut adapter, setup, &opts)?,
                "ode15s" => ivp::ode15s(&mut adapter, setup, &opts)?,
                "ode23s" => ivp::ode23s(&mut adapter, setup, &opts)?,
                "ode23t" => ivp::ode23t(&mut adapter, setup, &opts)?,
                _ => ivp::ode23tb(&mut adapter, setup, &opts)?,
            };
            if let Some((t, hmin)) = out.failure {
                return Err(failure_error(t, hmin));
            }
            let event = if out.events.stop {
                first_event(&out.events.t, &out.events.y, &out.events.i)
            } else {
                None
            };
            Ok(Segment {
                t: out.t,
                y: out.y,
                event,
                h_last: out.h_last,
                stats: [out.stats[0], out.stats[1], out.stats[2]],
            })
        }
    }
}

/// One step of size `h` from (t, y) with a fixed-step explicit Runge-Kutta
/// method: order 1 Euler (ode1), 2 Heun (ode2), 3 Bogacki-Shampine (ode3),
/// 4 classic Runge-Kutta (ode4), 5 Dormand-Prince fifth-order weights (ode5).
/// Tableaus: Hairer, Norsett & Wanner, Solving ODEs I (1993), II.1 (Euler,
/// Heun, RK4); Bogacki & Shampine (1989); Dormand & Prince (1980), Table 2.
pub(crate) fn fixed_step(
    order: u8,
    sys: &mut dyn OdeSystem,
    t: f64,
    y: &[f64],
    h: f64,
) -> Result<Vec<f64>> {
    // (c, a row) per stage and the weights b.
    const C2: [f64; 2] = [0., 1.];
    const C3: [f64; 3] = [0., 0.5, 0.75];
    const C4: [f64; 4] = [0., 0.5, 0.5, 1.];
    const C5: [f64; 6] = [0., 1. / 5., 3. / 10., 4. / 5., 8. / 9., 1.];
    let (c, a, b): (&[f64], Vec<Vec<f64>>, Vec<f64>) = match order {
        1 => (&[0.], vec![vec![]], vec![1.]),
        2 => (&C2, vec![vec![], vec![1.]], vec![0.5, 0.5]),
        3 => (
            &C3,
            vec![vec![], vec![0.5], vec![0., 0.75]],
            vec![2. / 9., 1. / 3., 4. / 9.],
        ),
        4 => (
            &C4,
            vec![vec![], vec![0.5], vec![0., 0.5], vec![0., 0., 1.]],
            vec![1. / 6., 1. / 3., 1. / 3., 1. / 6.],
        ),
        5 => (
            &C5,
            vec![
                vec![],
                vec![1. / 5.],
                vec![3. / 40., 9. / 40.],
                vec![44. / 45., -56. / 15., 32. / 9.],
                vec![
                    19372. / 6561.,
                    -25360. / 2187.,
                    64448. / 6561.,
                    -212. / 729.,
                ],
                vec![
                    9017. / 3168.,
                    -355. / 33.,
                    46732. / 5247.,
                    49. / 176.,
                    -5103. / 18656.,
                ],
            ],
            vec![
                35. / 384.,
                0.,
                500. / 1113.,
                125. / 192.,
                -2187. / 6784.,
                11. / 84.,
            ],
        ),
        _ => return Err(format!("fixed_step: order must be 1 to 5, not {order}")),
    };
    let n = y.len();
    let mut k: Vec<Vec<f64>> = Vec::with_capacity(c.len());
    for (s, row) in a.iter().enumerate() {
        let stage: Vec<f64> = (0..n)
            .map(|i| y[i] + h * row.iter().zip(&k).fold(0., |sum, (w, ks)| sum + w * ks[i]))
            .collect();
        k.push(eval_f(sys, t + c[s] * h, &stage)?);
    }
    Ok((0..n)
        .map(|i| y[i] + h * b.iter().zip(&k).fold(0., |sum, (w, ks)| sum + w * ks[i]))
        .collect())
}

#[cfg(test)]
#[path = "ode_api_tests.rs"]
mod tests;
