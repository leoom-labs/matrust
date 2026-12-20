//! Algebraic loops: blocks that each need another one's output within the
//! same step (direct feedthrough all the way round), so no execution order
//! exists. `compile` finds them and picks the loop-breaking blocks of each
//! ([`Loop`]); the solver loop then treats the outputs of those blocks as
//! unknowns z and, in every outputs pass, solves g(z) = z - F(z) = 0, where
//! F(z) is what the loop-breaking blocks give once the rest of the loop has
//! run on z. An Algebraic Constraint block is the unknown of its own loop:
//! its residual is its input f(z) (or f(z) - z).
//!
//! [`Newton`] is the solver: Newton's method on a forward-difference
//! Jacobian with a backtracking line search (Dennis and Schnabel, Numerical
//! Methods for Unconstrained Optimization and Nonlinear Equations, SIAM
//! 1996, sections 5.4, 6.3 and 6.5). The LU factors of the Jacobian are kept
//! between iterations and between passes and formed again only when a step
//! with the kept ones contracts poorly (the modified Newton iteration of
//! stiff ODE codes: Shampine and Reichelt, The MATLAB ODE Suite, SIAM J.
//! Sci. Comput. 18 (1997), section 2.2). The factors come from nalgebra's
//! partial-pivoting LU.
use super::block::R;

/// The relative tolerance of a solve: a Newton correction with
/// max |dz_i| <= TOLERANCE * max |z_i| that cannot reduce the residual any
/// further (rounding) ends it. Where the residual still falls the iteration
/// goes on until the next correction is below a thousandth of it.
pub const TOLERANCE: f64 = 1e-10;
/// Newton iterations of one solve.
pub const MAX_ITERATIONS: usize = 50;
/// Upper bound on the unknowns of one loop (its Jacobian is dense).
pub const MAX_VARIABLES: usize = 1000;

/// A correction of this relative size is not applied: the unknowns are
/// settled. A thousandth of the tolerance, so a kept Jacobian that is off
/// by that factor still ends the solve within the tolerance.
const SETTLED: f64 = 1e-3 * TOLERANCE;
/// Corrections are measured against the largest unknown, and against this
/// fraction of the largest starting value while the unknowns are smaller
/// (a loop whose solution falls to zero settles there).
const RECEDE: f64 = 1e-3;
/// The kept Jacobian serves the next step while a step shrinks the residual
/// by this factor at least.
const CONTRACTION: f64 = 0.01;
/// Sufficient decrease of the residual norm along a step of length lambda:
/// |g(z + lambda dz)| <= (1 - ARMIJO * lambda) |g(z)|.
const ARMIJO: f64 = 1e-4;
/// Halvings of the step in one line search.
const MAX_HALVINGS: usize = 40;

/// How an Algebraic Constraint block constrains its input f(z).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Constraint {
    /// f(z) = 0.
    Zero,
    /// f(z) = z.
    Z,
}

/// A loop-breaking block: its ordinary outputs are unknowns of the loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Break {
    pub block: usize,
    /// Set for an Algebraic Constraint block, whose residual is its input.
    pub constraint: Option<Constraint>,
}

/// One algebraic loop of a compiled model. Its blocks are consecutive in the
/// execution order: `inner`, then `breaks`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loop {
    /// The blocks other than the loop-breaking ones, each after the blocks
    /// of the loop it reads (the loop-breaking ones aside).
    pub inner: Vec<usize>,
    /// The loop-breaking blocks, in diagram order.
    pub breaks: Vec<Break>,
}

impl Loop {
    /// Every block of the loop, in diagram order.
    pub fn blocks(&self) -> Vec<usize> {
        let mut all: Vec<usize> = self
            .inner
            .iter()
            .copied()
            .chain(self.breaks.iter().map(|b| b.block))
            .collect();
        all.sort_unstable();
        all
    }

    /// True when `block` is one of the loop-breaking blocks.
    pub fn breaks_at(&self, block: usize) -> bool {
        self.breaks.iter().any(|b| b.block == block)
    }
}

/// Why a solve gave up.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// The loop cannot be evaluated at its starting values, or its Jacobian
    /// cannot be formed there: the error of the evaluation.
    Evaluation(String),
    /// The Jacobian at the current values is singular.
    Singular,
    /// No step along the Newton direction reduces the residual; with the
    /// residual norm reached and the error of the last trial that failed.
    NoDecrease {
        residual: f64,
        trial: Option<String>,
    },
    /// [`MAX_ITERATIONS`] iterations did not reach the tolerance; with the
    /// residual norm reached.
    Iterations { residual: f64 },
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Evaluation(e) => write!(f, "{e}"),
            Failure::Singular => write!(
                f,
                "the Jacobian of the loop is singular there (the loop has no solution or no isolated one)"
            ),
            Failure::NoDecrease { residual, trial } => {
                write!(
                    f,
                    "no Newton step reduces the residual (norm {residual:e}); the loop may have no solution"
                )?;
                match trial {
                    Some(e) => write!(f, ". The last trial step failed: {e}"),
                    None => Ok(()),
                }
            }
            Failure::Iterations { residual } => write!(
                f,
                "{MAX_ITERATIONS} Newton iterations did not converge (residual norm {residual:e})"
            ),
        }
    }
}

/// LU factors of a Jacobian.
enum Factors {
    /// A loop with one unknown: the derivative itself.
    Scalar(f64),
    Dense(nalgebra::linalg::LU<f64, nalgebra::Dyn, nalgebra::Dyn>),
}

/// The residual of a loop: writes g(z) for the values z, leaving the signals
/// of the loop as computed from z. An error means the loop cannot be
/// evaluated at z.
pub type Residual<'a> = dyn FnMut(&[f64], &mut [f64]) -> R<()> + 'a;

/// Euclidean norm, scaled against overflow.
fn norm(v: &[f64]) -> f64 {
    let scale = v.iter().fold(0f64, |m, x| m.max(x.abs()));
    if scale == 0. || !scale.is_finite() {
        return scale;
    }
    scale * v.iter().map(|x| (x / scale).powi(2)).sum::<f64>().sqrt()
}

/// The largest magnitude in `v`.
fn largest(v: &[f64]) -> f64 {
    v.iter().fold(0f64, |m, x| m.max(x.abs()))
}

/// The Newton solver of one loop. It keeps the factored Jacobian from solve
/// to solve, so a pass that starts at (or next to) the last solution costs
/// one or two evaluations of the loop.
#[derive(Default)]
pub struct Newton {
    factors: Option<Factors>,
    /// Residual at the current values, the Newton correction, the trial
    /// values and their residual, and the Jacobian (column-major).
    g: Vec<f64>,
    dz: Vec<f64>,
    trial: Vec<f64>,
    g_trial: Vec<f64>,
    jacobian: Vec<f64>,
    /// The largest magnitude an unknown has had in any solve: the scale of
    /// the difference steps.
    scale: f64,
    /// Evaluations of the loop and Jacobians formed, over all solves.
    pub evaluations: u64,
    pub jacobians: u64,
}

impl Newton {
    /// Drops the kept Jacobian (the unknowns of the loop changed).
    pub fn forget(&mut self) {
        self.factors = None;
    }

    fn eval(&mut self, residual: &mut Residual, at_trial: bool) -> R<()> {
        self.evaluations += 1;
        let (z, g) = if at_trial {
            (&self.trial, &mut self.g_trial)
        } else {
            (&self.trial, &mut self.g)
        };
        residual(z, g)?;
        if g.iter().all(|v| v.is_finite()) {
            Ok(())
        } else {
            Err("the residual of the loop is not finite (Inf or NaN)".into())
        }
    }

    /// Forms and factors the forward-difference Jacobian at `z`, whose
    /// residual is in `self.g`: column j is (g(z + h e_j) - g(z)) / h with
    /// h = sqrt(eps) * max(|z_j|, s), s the largest magnitude the unknowns
    /// have had (1 while they have all been zero); taken backward when the
    /// forward point cannot be evaluated.
    #[allow(clippy::needless_range_loop)]
    fn differentiate(&mut self, z: &[f64], residual: &mut Residual) -> Result<(), Failure> {
        let n = z.len();
        self.jacobians += 1;
        self.trial.copy_from_slice(z);
        let typical = if self.scale > 0. { self.scale } else { 1. };
        for j in 0..n {
            let h = f64::EPSILON.sqrt() * z[j].abs().max(typical);
            let mut done = Err(String::new());
            for step in [h, -h] {
                self.trial[j] = z[j] + step;
                // The step as taken, after rounding.
                let taken = self.trial[j] - z[j];
                done = self.eval(residual, true);
                if done.is_ok() {
                    let column = &mut self.jacobian[n * j..n * (j + 1)];
                    for ((d, moved), base) in column.iter_mut().zip(&self.g_trial).zip(&self.g) {
                        *d = (moved - base) / taken;
                    }
                    break;
                }
            }
            self.trial[j] = z[j];
            done.map_err(Failure::Evaluation)?;
        }
        self.factors = Some(if n == 1 {
            Factors::Scalar(self.jacobian[0])
        } else {
            Factors::Dense(nalgebra::DMatrix::from_column_slice(n, n, &self.jacobian).lu())
        });
        Ok(())
    }

    /// The Newton correction dz = -J \ g into `self.dz`; false when the kept
    /// Jacobian is singular or the correction is not finite.
    fn correction(&mut self) -> bool {
        match &self.factors {
            Some(Factors::Scalar(d)) => self.dz[0] = -self.g[0] / d,
            Some(Factors::Dense(lu)) => {
                let rhs = nalgebra::DVector::from_iterator(self.g.len(), self.g.iter().map(|g| -g));
                match lu.solve(&rhs) {
                    Some(x) => self.dz.copy_from_slice(x.as_slice()),
                    None => return false,
                }
            }
            None => return false,
        }
        self.dz.iter().all(|d| d.is_finite())
    }

    /// Solves g(z) = 0 starting from `z` (the last solution) and leaves the
    /// solution in `z`. The last evaluation of `residual` before a
    /// successful return is at the returned `z`, so the signals of the loop
    /// are the ones of the solution.
    pub fn solve(&mut self, z: &mut [f64], residual: &mut Residual) -> Result<(), Failure> {
        let n = z.len();
        if self.g.len() != n {
            self.factors = None;
            for v in [
                &mut self.g,
                &mut self.dz,
                &mut self.trial,
                &mut self.g_trial,
            ] {
                v.clear();
                v.resize(n, 0.);
            }
            self.jacobian.clear();
            self.jacobian.resize(n * n, 0.);
        }
        self.trial.copy_from_slice(z);
        self.eval(residual, false).map_err(Failure::Evaluation)?;
        let mut size = norm(&self.g);
        if size == 0. {
            return Ok(());
        }
        let start = largest(z);
        self.scale = self.scale.max(start);
        // `fresh`: the Jacobian was formed at the current z. `at_z`: the
        // last evaluation was at z.
        let (mut fresh, mut at_z) = (false, true);
        for _ in 0..MAX_ITERATIONS {
            if self.factors.is_none() {
                self.differentiate(z, residual)?;
                (fresh, at_z) = (true, false);
            }
            if !self.correction() {
                if fresh {
                    return Err(Failure::Singular);
                }
                self.factors = None;
                continue;
            }
            // What a correction is small against.
            let reach = largest(z).max(RECEDE * start);
            let step = largest(&self.dz);
            if step <= SETTLED * reach {
                if !at_z {
                    self.trial.copy_from_slice(z);
                    self.eval(residual, false).map_err(Failure::Evaluation)?;
                }
                return Ok(());
            }
            // A correction within the tolerance: the solve may end here
            // if the residual cannot fall any further.
            let last = step <= TOLERANCE * reach;
            // Backtracking line search along a fresh Jacobian's direction;
            // a kept Jacobian gets the full step only.
            let (mut lambda, mut failed) = (1., None);
            let mut reached = None;
            for _ in 0..=MAX_HALVINGS {
                for ((t, z), d) in self.trial.iter_mut().zip(z.iter()).zip(&self.dz) {
                    *t = z + lambda * d;
                }
                at_z = false;
                match self.eval(residual, true) {
                    Ok(()) => {
                        let trial = norm(&self.g_trial);
                        if trial <= (1. - ARMIJO * lambda) * size {
                            reached = Some(trial);
                            break;
                        }
                    }
                    Err(e) => failed = Some(e),
                }
                if !fresh || last {
                    break;
                }
                lambda *= 0.5;
            }
            let Some(trial) = reached else {
                if !fresh {
                    // The kept Jacobian no longer points downhill.
                    self.factors = None;
                    continue;
                }
                if last {
                    // The correction is within the tolerance and the
                    // residual is as small as rounding lets it get.
                    self.trial.copy_from_slice(z);
                    self.eval(residual, false).map_err(Failure::Evaluation)?;
                    return Ok(());
                }
                return Err(Failure::NoDecrease {
                    residual: size,
                    trial: failed,
                });
            };
            let rate = trial / size;
            z.copy_from_slice(&self.trial);
            std::mem::swap(&mut self.g, &mut self.g_trial);
            (size, at_z) = (trial, true);
            self.scale = self.scale.max(largest(z));
            if size == 0. {
                return Ok(());
            }
            if lambda < 1. || rate > CONTRACTION {
                self.factors = None;
            }
            fresh = false;
        }
        Err(Failure::Iterations { residual: size })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solve(z: &mut [f64], f: &mut Residual) -> (Result<(), Failure>, Newton) {
        let mut newton = Newton::default();
        let result = newton.solve(z, f);
        (result, newton)
    }

    // Analytic: x + y = 3 and x y = 2 have the roots (1, 2) and (2, 1);
    // from (0, 5) Newton reaches (1, 2).
    #[test]
    fn a_nonlinear_system_converges_to_its_root() {
        let mut z = [0., 5.];
        let (result, newton) = solve(&mut z, &mut |z, g| {
            g[0] = z[0] + z[1] - 3.;
            g[1] = z[0] * z[1] - 2.;
            Ok(())
        });
        assert_eq!(result, Ok(()));
        assert!(
            (z[0] - 1.).abs() <= 1e-12 && (z[1] - 2.).abs() <= 1e-12,
            "{z:?}"
        );
        assert!(newton.evaluations < 40, "{}", newton.evaluations);
    }

    // Analytic: the circle x^2 + y^2 = 25 meets the line x - y = 1 at (4, 3)
    // and (-3, -4); a third equation z = x y makes z = 12.
    #[test]
    fn three_unknowns_with_a_dense_jacobian() {
        let mut z = [5., 1., 0.];
        let (result, _) = solve(&mut z, &mut |z, g| {
            g[0] = z[0] * z[0] + z[1] * z[1] - 25.;
            g[1] = z[0] - z[1] - 1.;
            g[2] = z[2] - z[0] * z[1];
            Ok(())
        });
        assert_eq!(result, Ok(()));
        for (z, expected) in z.iter().zip([4., 3., 12.]) {
            assert!((z - expected).abs() <= 3e-12, "{z} {expected}");
        }
    }

    // A linear loop g = 1.5 z - u: the first solve forms the Jacobian once;
    // later solves reuse it, and a solve that starts on the solution costs
    // one evaluation.
    #[test]
    fn the_jacobian_is_kept_between_solves() {
        let mut newton = Newton::default();
        let mut z = [0.];
        for (k, u) in [0.2, 0.4, 0.6, 0.8].into_iter().enumerate() {
            newton
                .solve(&mut z, &mut |z, g| {
                    g[0] = 1.5 * z[0] - u;
                    Ok(())
                })
                .unwrap();
            assert!((z[0] - u / 1.5).abs() <= 1e-13, "{k}: {}", z[0]);
        }
        assert_eq!(newton.jacobians, 1);
        let before = newton.evaluations;
        newton
            .solve(&mut z, &mut |z, g| {
                g[0] = 1.5 * z[0] - 0.8;
                Ok(())
            })
            .unwrap();
        assert_eq!(newton.evaluations, before + 1);
        // The first solve: the residual, the Jacobian and two steps. Each
        // later one at most three evaluations: the residual, the corrected
        // point and its confirmation.
        assert!(before <= 4 + 3 * 3, "{before}");
    }

    // A kept Jacobian that has gone stale (the slope flips from 1001 to
    // 0.5) is formed again instead of trusted.
    #[test]
    fn a_stale_jacobian_is_formed_again() {
        let mut newton = Newton::default();
        let mut z = [0.];
        newton
            .solve(&mut z, &mut |z, g| {
                g[0] = 1001. * z[0] - 1001.;
                Ok(())
            })
            .unwrap();
        assert!((z[0] - 1.).abs() <= 1e-12);
        newton
            .solve(&mut z, &mut |z, g| {
                g[0] = 0.5 * z[0] - 3.;
                Ok(())
            })
            .unwrap();
        assert!((z[0] - 6.).abs() <= 1e-12, "{}", z[0]);
        assert_eq!(newton.jacobians, 2);
    }

    // Dennis and Schnabel, example 6.3.1 in spirit: Newton's method on
    // atan(z) = 0 diverges from |z0| > 1.39; the line search brings it to 0.
    #[test]
    fn the_line_search_tames_an_overshooting_step() {
        let mut z = [10.];
        let (result, _) = solve(&mut z, &mut |z, g| {
            g[0] = z[0].atan();
            Ok(())
        });
        assert_eq!(result, Ok(()));
        assert!(z[0].abs() <= 1e-12, "{}", z[0]);
    }

    // z^2 - 2 = 0 from 0, where the derivative vanishes: the first step
    // overshoots by eight orders and is cut back; the root is sqrt(2).
    #[test]
    fn a_flat_start_still_converges() {
        let mut z = [0.];
        let (result, _) = solve(&mut z, &mut |z, g| {
            g[0] = z[0] * z[0] - 2.;
            Ok(())
        });
        assert_eq!(result, Ok(()));
        assert!((z[0].abs() - 2f64.sqrt()).abs() <= 1e-12, "{}", z[0]);
    }

    #[test]
    fn loops_without_a_solution_fail() {
        // g = -1 for every z (y = y + 1).
        let mut z = [0.];
        let (result, _) = solve(&mut z, &mut |z, g| {
            g[0] = z[0] - (z[0] + 1.);
            Ok(())
        });
        assert!(
            matches!(result, Err(Failure::Singular | Failure::NoDecrease { .. })),
            "{result:?}"
        );
        // z^2 + 1 = 0 has no real root.
        let mut z = [3.];
        let (result, _) = solve(&mut z, &mut |z, g| {
            g[0] = z[0] * z[0] + 1.;
            Ok(())
        });
        let e = result.unwrap_err();
        assert!(
            matches!(
                e,
                Failure::NoDecrease { .. } | Failure::Iterations { .. } | Failure::Singular
            ),
            "{e:?}"
        );
        assert!(!e.to_string().is_empty());
        // Two equal equations: a singular Jacobian.
        let mut z = [1., 1.];
        let (result, _) = solve(&mut z, &mut |z, g| {
            g[0] = z[0] + z[1] - 1.;
            g[1] = z[0] + z[1] - 1.;
            Ok(())
        });
        assert_eq!(result, Err(Failure::Singular));
        // The loop cannot be evaluated where it starts.
        let mut z = [1.];
        let (result, _) = solve(&mut z, &mut |_, _| Err("no".into()));
        assert_eq!(result, Err(Failure::Evaluation("no".into())));
    }

    // A trial point that cannot be evaluated is stepped back from: the root
    // of ln(z) = 0 from 3, where the full Newton step lands at z < 0.
    #[test]
    fn a_trial_that_cannot_be_evaluated_is_cut_back() {
        let mut z = [3.];
        let (result, _) = solve(&mut z, &mut |z, g| {
            if z[0] <= 0. {
                return Err("log of a negative number".into());
            }
            g[0] = z[0].ln();
            Ok(())
        });
        assert_eq!(result, Ok(()));
        assert!((z[0] - 1.).abs() <= 1e-12, "{}", z[0]);
    }

    // The tolerance is relative to the size of the unknowns: a loop in
    // pico-units (g = 1.5 z - u, u = 3e-12) is solved to the same relative
    // accuracy, and a loop whose solution returns to zero ends there.
    #[test]
    fn small_unknowns_and_a_solution_of_zero() {
        let mut newton = Newton::default();
        let mut z = [0.];
        for u in [3e-12, 6e-12] {
            newton
                .solve(&mut z, &mut |z, g| {
                    g[0] = 1.5 * z[0] - u;
                    Ok(())
                })
                .unwrap();
            assert!((z[0] - u / 1.5).abs() <= 1e-12 * u, "{}", z[0]);
        }
        let before = newton.evaluations;
        newton
            .solve(&mut z, &mut |z, g| {
                g[0] = 1.5 * z[0];
                Ok(())
            })
            .unwrap();
        assert!(z[0].abs() <= 1e-22, "{}", z[0]);
        assert!(newton.evaluations - before <= 4);
        // The residue left there does not hide the next solution.
        newton
            .solve(&mut z, &mut |z, g| {
                g[0] = z[0] - z[0].cos() * 1e-12;
                Ok(())
            })
            .unwrap();
        assert!((z[0] - 1e-12).abs() <= 1e-24, "{}", z[0]);
    }

    #[test]
    fn loop_blocks_are_listed_in_diagram_order() {
        let l = Loop {
            inner: vec![5, 2],
            breaks: vec![Break {
                block: 3,
                constraint: None,
            }],
        };
        assert_eq!(l.blocks(), [2, 3, 5]);
        assert!(l.breaks_at(3) && !l.breaks_at(2));
    }
}
