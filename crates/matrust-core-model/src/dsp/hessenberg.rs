//! Eigenvalues of small upper Hessenberg matrices, for polynomial roots.
//!
//! nalgebra's Schur iteration has no exceptional shifts: on companion matrices
//! with root clusters (the zeros of a high-order bandpass, 12 at +1 and 12 at
//! -1) it can cycle for ever. Callers give it a bounded number of steps and use
//! the QR iteration below when it stops: single complex shifts, with the
//! exceptional shift of EISPACK COMQR (Smith et al., *Matrix Eigensystem
//! Routines*, 1976) on every tenth step without deflation.
use crate::Complex64 as C;
use nalgebra::DMatrix;

/// Steps allowed to nalgebra's Schur before the fallback takes over. A normal
/// solve needs two to four steps per eigenvalue.
pub fn schur_step_limit(n: usize) -> usize {
    20 * n + 200
}

/// Eigenvalues of the upper Hessenberg matrix `h` (entries below the first
/// subdiagonal are ignored). None when an eigenvalue needs over 300 steps or
/// an entry is not finite.
pub fn hessenberg_eigenvalues(mut h: DMatrix<C>) -> Option<Vec<C>> {
    let n = h.nrows();
    if h.iter().any(|v| !v.re.is_finite() || !v.im.is_finite()) {
        return None;
    }
    let zero = C::new(0., 0.);
    let norm = h.iter().map(|v| v.l1_norm()).fold(0., f64::max);
    let mut values = vec![zero; n];
    let mut rotations: Vec<(C, C)> = Vec::with_capacity(n);
    let (mut active, mut steps) = (n, 0usize);
    while active > 0 {
        let end = active - 1;
        // The active block starts below the last negligible subdiagonal entry.
        let mut start = end;
        while start > 0 {
            let near = h[(start - 1, start - 1)].l1_norm() + h[(start, start)].l1_norm();
            let scale = if near == 0. { norm } else { near };
            if h[(start, start - 1)].l1_norm() <= f64::EPSILON * scale {
                h[(start, start - 1)] = zero;
                break;
            }
            start -= 1;
        }
        if start == end {
            values[end] = h[(end, end)];
            active -= 1;
            steps = 0;
            continue;
        }
        steps += 1;
        if steps > 300 {
            return None;
        }
        let shift = if steps.is_multiple_of(10) {
            let above = if end >= start + 2 {
                h[(end - 1, end - 2)].l1_norm()
            } else {
                0.
            };
            h[(end, end)] + C::new(h[(end, end - 1)].l1_norm() + above, 0.)
        } else {
            // The eigenvalue of the trailing 2-by-2 block nearest its corner.
            let (a, b) = (h[(end - 1, end - 1)], h[(end - 1, end)]);
            let (c, d) = (h[(end, end - 1)], h[(end, end)]);
            let half = (a - d) * 0.5;
            let product = b * c;
            let root = (half * half + product).sqrt();
            let sum = if (half.conj() * root).re >= 0. {
                half + root
            } else {
                half - root
            };
            if sum == zero { d } else { d - product / sum }
        };
        // One QR step on the active block: R = Q'(H - tI), then RQ + tI.
        for k in start..=end {
            h[(k, k)] -= shift;
        }
        rotations.clear();
        for k in start..end {
            let (x, y) = (h[(k, k)], h[(k + 1, k)]);
            let size = x.norm().hypot(y.norm());
            let (c, s) = if size == 0. {
                (C::new(1., 0.), zero)
            } else {
                (x / size, y / size)
            };
            for j in k..=end {
                let (p, q) = (h[(k, j)], h[(k + 1, j)]);
                h[(k, j)] = c.conj() * p + s.conj() * q;
                h[(k + 1, j)] = c * q - s * p;
            }
            h[(k + 1, k)] = zero;
            rotations.push((c, s));
        }
        for (k, &(c, s)) in (start..end).zip(&rotations) {
            for i in start..=k + 1 {
                let (p, q) = (h[(i, k)], h[(i, k + 1)]);
                h[(i, k)] = p * c + q * s;
                h[(i, k + 1)] = q * c.conj() - p * s.conj();
            }
        }
        for k in start..=end {
            h[(k, k)] += shift;
        }
    }
    values
        .iter()
        .all(|v| v.re.is_finite() && v.im.is_finite())
        .then_some(values)
}

/// Make the eigenvalues of a real matrix exactly real or exact conjugate
/// pairs: the complex iteration leaves them apart by rounding only.
pub fn pair_conjugates(values: &mut [C]) {
    let mut left: Vec<usize> = (0..values.len()).collect();
    while let Some(i) = left.pop() {
        let target = values[i].conj();
        let nearest = left.iter().enumerate().min_by(|a, b| {
            let distance = |j: usize| (values[j] - target).norm_sqr();
            distance(*a.1).total_cmp(&distance(*b.1))
        });
        match nearest {
            Some((at, &j)) if (values[j] - target).norm() < 2. * values[i].im.abs() => {
                let mean = (values[j].conj() + values[i]) * 0.5;
                values[i] = mean;
                values[j] = mean.conj();
                left.swap_remove(at);
            }
            _ => values[i].im = 0.,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn companion(roots: &[C]) -> DMatrix<C> {
        let mut p = vec![C::new(1., 0.)];
        for r in roots {
            p.push(C::new(0., 0.));
            for k in (1..p.len()).rev() {
                let left = p[k - 1];
                p[k] -= r * left;
            }
        }
        let n = roots.len();
        DMatrix::from_fn(n, n, |i, j| {
            if i == 0 {
                -p[j + 1]
            } else if i == j + 1 {
                C::new(1., 0.)
            } else {
                C::new(0., 0.)
            }
        })
    }

    #[test]
    fn separate_roots_come_back() {
        let roots: Vec<C> = (1..=8)
            .map(|k| C::from_polar(k as f64 / 4., k as f64))
            .collect();
        let found = hessenberg_eigenvalues(companion(&roots)).unwrap();
        for r in &roots {
            let d = found.iter().map(|v| (v - r).norm()).fold(9., f64::min);
            assert!(d < 1e-11, "{r}: {d}");
        }
    }

    #[test]
    fn a_shift_cycle_is_broken() {
        // The cyclic permutation: every plain shift is zero and never deflates.
        let n = 6;
        let mut h = DMatrix::from_element(n, n, C::new(0., 0.));
        h[(0, n - 1)] = C::new(1., 0.);
        for i in 1..n {
            h[(i, i - 1)] = C::new(1., 0.);
        }
        let mut found = hessenberg_eigenvalues(h).unwrap();
        pair_conjugates(&mut found);
        for v in &found {
            assert!((v.powu(6) - 1.).norm() < 1e-13, "{v}");
            assert!(found.iter().any(|w| *w == v.conj()), "{v}");
        }
        assert_eq!(found.iter().filter(|v| v.im == 0.).count(), 2);
    }
}
