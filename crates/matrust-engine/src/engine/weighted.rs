//! Weighted standard deviation, variance and median.
use super::Engine;
use crate::{Matrix, Result};

/// One result for every column (`dim` 1) or row (`dim` 2) of `input`: `reduce`
/// gets its values with their weights. A lane with a missing value or weight
/// gives NaN, or is reduced without them for `omit_nan`.
fn lanes(
    engine: &Engine,
    name: &str,
    input: &Matrix,
    weights: &Matrix,
    dim: Option<usize>,
    omit_nan: bool,
    reduce: impl Fn(&mut Vec<(f64, f64)>) -> f64,
) -> Result<Matrix> {
    let (rows, cols) = (input.rows(), input.cols());
    let dim = dim.unwrap_or(if rows == 1 { 2 } else { 1 });
    if dim == 0 {
        return Err(format!(
            "{name}: the dimension must be a positive whole number"
        ));
    }
    let (len, count, step, stride) = match dim {
        1 => (rows, cols, 1, rows),
        2 => (cols, rows, rows, 1),
        _ => (1, rows * cols, 1, 1),
    };
    let vector = weights.rows() == 1 || weights.cols() == 1;
    let whole = (weights.rows(), weights.cols()) == (rows, cols) && !vector;
    if !whole && !(vector && weights.len() == len) {
        return Err(format!(
            "{name}: the weights must be a vector with one number for each of the {len} elements along dimension {dim}"
        ));
    }
    if weights.data().iter().any(|&w| w < 0. || w.is_infinite()) {
        return Err(format!(
            "{name}: the weights must be zero or positive numbers"
        ));
    }
    let mut lane = Vec::with_capacity(len);
    let mut results = Vec::with_capacity(count);
    for at in 0..count {
        engine.check_cancel()?;
        lane.clear();
        lane.extend((0..len).map(|k| {
            let place = at * stride + k * step;
            (
                input.data()[place],
                weights.data()[if whole { place } else { k }],
            )
        }));
        let missing = |&(x, w): &(f64, f64)| x.is_nan() || w.is_nan();
        if omit_nan {
            lane.retain(|pair| !missing(pair));
        }
        results.push(if lane.iter().any(missing) {
            f64::NAN
        } else {
            reduce(&mut lane)
        });
    }
    match dim {
        1 => Matrix::from_column_vec(1, cols, results),
        2 => Matrix::from_column_vec(rows, 1, results),
        _ => Matrix::from_column_vec(rows, cols, results),
    }
}

impl Engine {
    /// sum(w.*(x - m).^2)/sum(w) around the weighted mean m, or its root.
    pub(super) fn weighted_dispersion(
        &self,
        name: &str,
        input: &Matrix,
        weights: &Matrix,
        dim: Option<usize>,
        omit_nan: bool,
    ) -> Result<Matrix> {
        lanes(self, name, input, weights, dim, omit_nan, |lane| {
            let total: f64 = lane.iter().map(|&(_, w)| w).sum();
            let mean = lane.iter().map(|&(x, w)| w * x).sum::<f64>() / total;
            let spread = lane
                .iter()
                .map(|&(x, w)| w * (x - mean).powi(2))
                .sum::<f64>();
            let variance = spread / total;
            if name == "std" {
                variance.sqrt()
            } else {
                variance
            }
        })
    }

    /// The value where the weights of the sorted elements reach half of their
    /// sum; the mean of two values when the half falls exactly between them.
    pub(super) fn weighted_median(
        &self,
        input: &Matrix,
        weights: &Matrix,
        dim: Option<usize>,
        omit_nan: bool,
    ) -> Result<Matrix> {
        lanes(self, "median", input, weights, dim, omit_nan, |lane| {
            lane.retain(|&(_, w)| w > 0.);
            lane.sort_by(|a, b| a.0.total_cmp(&b.0));
            let half = lane.iter().map(|&(_, w)| w).sum::<f64>() / 2.;
            let mut reached = 0.;
            for (at, &(x, w)) in lane.iter().enumerate() {
                reached += w;
                if reached >= half {
                    return match lane.get(at + 1) {
                        Some(&(next, _)) if reached == half && next != x => x / 2. + next / 2.,
                        _ => x,
                    };
                }
            }
            lane.last().map_or(f64::NAN, |&(x, _)| x)
        })
    }
}
