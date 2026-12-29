//! Newton step on the margin vectors, shared by the pair-step (SMO) solvers of
//! fitcsvm and fitrsvm.
//!
//! Both solve: maximise the dual over theta with 0 <= theta <= C and
//! sum(sign*theta) fixed. Pair steps creep when the predictors differ in size by
//! orders of magnitude, because the restricted quadratic is then very badly
//! conditioned. For a fixed set S of margin vectors (0 < theta < C) the maximum is
//! the solution of one linear system,
//!     [K_SS + r I, 1; 1', 0] [d; b] = [v; 0],
//! with d the change of sign*theta and v the signed gradient. The step is cut at
//! the first bound; that vector leaves the set, and the system is solved again
//! until a full step fits. The dual value cannot fall. The small ridge r keeps
//! the system regular for repeated or dependent rows.
use super::*;
use nalgebra::DVector;

/// The first pair step after which a margin step is tried, and how often. Easy
/// problems are finished earlier and are not touched. The sums are computed anew
/// in the same rounds.
pub(super) const FIRST: usize = 5_000;
pub(super) const EVERY: usize = 500;
/// A run that ends before the solver's own tolerance still counts as converged
/// below this KKT gap, the published default of DeltaGradientTolerance.
pub(super) const ACCEPTED_GAP: f64 = 1e-3;
/// How often a run that seemed finished may go on with fresh sums.
const MAX_RESTARTS: usize = 20;
const MAX_VECTORS: usize = 512;
const MAX_WORK: f64 = 3e9;

/// The best state of a run, measured on sums computed anew from the multipliers.
/// The sums a run keeps up to date gather rounding errors, and with large kernel
/// values these hide that the optimum is not reached. So a run may only end on
/// fresh sums, and its model is the one with the smallest gap measured on them.
pub(super) struct Kept {
    pub theta: Vec<f64>,
    pub bias: f64,
    pub gap: f64,
    fresh: bool,
    restarts: usize,
}
impl Kept {
    pub(super) fn new(theta: &[f64]) -> Self {
        Self {
            theta: theta.to_vec(),
            bias: 0.,
            gap: f64::INFINITY,
            fresh: false,
            restarts: 0,
        }
    }
    /// The multipliers moved, the sums only followed.
    pub(super) fn moved(&mut self) {
        self.fresh = false;
    }
    /// A run that finds nothing more to do goes on if its sums were not fresh.
    pub(super) fn restart(&mut self) -> bool {
        self.restarts += 1;
        !self.fresh && self.restarts <= MAX_RESTARTS
    }
    /// output = start + sum over sign*theta*K.
    pub(super) fn refresh(
        &mut self,
        gram: &[f64],
        theta: &[f64],
        sign: impl Fn(usize) -> f64,
        output: &mut [f64],
        start: impl Fn(usize) -> f64,
    ) {
        let n = output.len();
        for (i, v) in output.iter_mut().enumerate() {
            *v = start(i);
        }
        for (i, t) in theta.iter().enumerate().filter(|(_, t)| **t != 0.) {
            let row = (i % n) * n;
            for (v, k) in output.iter_mut().zip(&gram[row..row + n]) {
                *v += sign(i) * t * k;
            }
        }
        self.fresh = true;
    }
    pub(super) fn measure(&mut self, theta: &[f64], bias: f64, gap: f64) {
        if self.fresh && gap < self.gap {
            self.theta.copy_from_slice(theta);
            (self.bias, self.gap) = (bias, gap);
        }
    }
}

pub(super) struct MarginStep<'a> {
    /// Symmetric n-by-n kernel matrix.
    gram: &'a [f64],
    n: usize,
    /// Upper bound C.
    upper: f64,
    work: f64,
}
impl<'a> MarginStep<'a> {
    pub(super) fn new(gram: &'a [f64], n: usize, upper: f64) -> Self {
        Self {
            gram,
            n,
            upper,
            work: 0.,
        }
    }
    /// Moves `theta` and `output`, the n sums over sign*theta*K. Entry i of theta
    /// belongs to row i % n; `violation(output, i)` is its signed gradient v.
    pub(super) fn run(
        &mut self,
        e: &Engine,
        theta: &mut [f64],
        output: &mut [f64],
        sign: impl Fn(usize) -> f64,
        violation: impl Fn(&[f64], usize) -> f64,
    ) -> Result<()> {
        let n = self.n;
        for _ in 0..theta.len() {
            e.check_cancel()?;
            let set: Vec<_> = (0..theta.len())
                .filter(|&i| theta[i] > 0. && theta[i] < self.upper)
                .collect();
            let m = set.len();
            if !(2..=MAX_VECTORS).contains(&m) {
                return Ok(());
            }
            self.work += (m as f64).powi(3) / 1.5 + (m * n) as f64;
            if self.work > MAX_WORK {
                return Ok(());
            }
            let entry = |a: usize, b: usize| self.gram[(a % n) * n + b % n];
            let ridge = 1e-12
                * set
                    .iter()
                    .map(|&i| entry(i, i))
                    .fold(f64::MIN_POSITIVE, f64::max);
            let system = DMatrix::from_fn(m + 1, m + 1, |r, k| match (r < m, k < m) {
                (true, true) => entry(set[r], set[k]) + if r == k { ridge } else { 0. },
                (false, false) => 0.,
                _ => 1.,
            });
            let rhs = DVector::from_fn(
                m + 1,
                |r, _| {
                    if r < m { violation(output, set[r]) } else { 0. }
                },
            );
            let Some(d) = system.lu().solve(&rhs) else {
                return Ok(());
            };
            if d.iter().any(|v| !v.is_finite()) {
                return Ok(());
            }
            let mut step = 1.;
            let mut hit = None;
            for (r, &i) in set.iter().enumerate() {
                let change = d[r] * sign(i);
                let room = if change > 0. {
                    self.upper - theta[i]
                } else {
                    theta[i]
                };
                if change != 0. && room < step * change.abs() {
                    step = room / change.abs();
                    hit = Some((i, if change > 0. { self.upper } else { 0. }));
                }
            }
            for (r, &i) in set.iter().enumerate() {
                let before = theta[i];
                theta[i] = match hit {
                    Some((h, bound)) if h == i => bound,
                    _ => (before + step * d[r] * sign(i)).clamp(0., self.upper),
                };
                let t = (theta[i] - before) * sign(i);
                if t != 0. {
                    let row = (i % n) * n;
                    for (g, k) in output.iter_mut().zip(&self.gram[row..row + n]) {
                        *g += t * k;
                    }
                }
            }
            if hit.is_none() {
                return Ok(());
            }
        }
        Ok(())
    }
}

/// The documented fitting functions return a model whether their solver converged
/// or not; so do these, and they say so.
pub(super) fn warn(e: &mut Engine, name: &str, out: &mut Execution) -> Result<()> {
    warning(
        e,
        out,
        &format!(
            "{name}: the solver stopped before it reached its tolerance, so the model is approximate. Predictors of very different size are the usual cause; standardize them."
        ),
    )
}
