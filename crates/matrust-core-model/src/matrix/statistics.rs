//! Real f64 dispersion with scalar normalization and deterministic lane reduction.
//! Shift after power-of-two scaling, then use compensated corrected two-pass sums.
use super::{MAX_ELEMENTS, Matrix};
use crate::Result;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

const CHECK_EVERY: usize = 8192;
// Proposed scheduling threshold only; release shape sweeps must validate it.
const PAR_STATISTICS: usize = 512 * 1024;

#[derive(Clone, Copy, Debug)]
pub enum StatisticsAxis {
    Default,
    Dimension(usize),
    All,
}

#[derive(Clone, Copy, Debug)]
pub enum Dispersion {
    Variance,
    StandardDeviation,
}

fn check(cancel: &AtomicBool) -> Result<()> {
    #[cfg(test)]
    cancellation_probe::visit(cancel);
    if cancel.load(Ordering::Relaxed) {
        Err("Calculation cancelled".into())
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct Sum<T> {
    value: T,
    correction: T,
}
impl<T: Copy + std::ops::Add<Output = T> + std::ops::Sub<Output = T>> Sum<T> {
    fn add(&mut self, x: T) {
        let adjusted = x - self.correction;
        let next = self.value + adjusted;
        self.correction = (next - self.value) - adjusted;
        self.value = next;
    }
}

fn visit_lane(
    at: &impl Fn(usize) -> f64,
    len: usize,
    cancel: &AtomicBool,
    mut f: impl FnMut(f64),
) -> Result<()> {
    for first in (0..len).step_by(CHECK_EVERY) {
        check(cancel)?;
        for i in first..(first + CHECK_EVERY).min(len) {
            f(at(i));
        }
    }
    check(cancel)
}

pub fn dispersion_lane(
    at: impl Fn(usize) -> f64,
    len: usize,
    population: bool,
    omit_nan: bool,
    kind: Dispersion,
    cancel: &AtomicBool,
) -> Result<f64> {
    let mut count = 0usize;
    let mut maximum = 0.0f64;
    let mut anchor = 0.;
    let mut invalid = false;
    visit_lane(&at, len, cancel, |x| {
        if x.is_nan() && omit_nan {
            return;
        }
        if count == 0 {
            anchor = x;
        }
        count += 1;
        invalid |= !x.is_finite();
        maximum = maximum.max(x.abs());
    })?;
    if count == 0 || invalid {
        return Ok(f64::NAN);
    }
    if count == 1 || maximum == 0. {
        return Ok(0.);
    }
    // Dividing by this exact power of two happens BEFORE subtraction, so
    // opposite-sign values near MAX never overflow while forming a shift.
    let (_, exponent) = libm::frexp(maximum);
    let exponent = exponent - 1;
    let scale = libm::scalbn(1., exponent);
    let anchor = anchor / scale;
    let mut shifted = Sum::default();
    visit_lane(&at, len, cancel, |x| {
        if !x.is_nan() {
            shifted.add(x / scale - anchor);
        }
    })?;
    let center = shifted.value / count as f64;
    let mut squares = Sum::default();
    let mut residual = Sum::default();
    visit_lane(&at, len, cancel, |x| {
        if !x.is_nan() {
            let deviation = (x / scale - anchor) - center;
            squares.add(deviation * deviation);
            residual.add(deviation);
        }
    })?;
    Ok(finish(
        squares.value,
        residual.value,
        count,
        population,
        exponent,
        kind,
    ))
}

fn finish(
    squares: f64,
    residual: f64,
    count: usize,
    population: bool,
    exponent: i32,
    kind: Dispersion,
) -> f64 {
    // Correct the small error of the estimated mean, never subtract raw E[x]^2.
    // The nonnegative clamp handles rounding at the mathematical zero boundary.
    let corrected = libm::fma(-residual / count as f64, residual, squares).max(0.);
    let denominator = if population { count } else { count - 1 } as f64;
    let normalized = corrected / denominator;
    match kind {
        Dispersion::Variance => libm::scalbn(normalized, 2 * exponent),
        // Rescale AFTER sqrt: variance may overflow while std is representable.
        Dispersion::StandardDeviation => libm::scalbn(normalized.sqrt(), exponent),
    }
}

/// Process independent columns in lockstep. The order of the compensated
/// sums within each column stays identical to dispersion_lane. Fall back for
/// missing values and scales without a finite, exact reciprocal.
// The outer index selects one row across N independent column slices.
// Iterating cols here would change the traversal and the reduction order.
#[allow(clippy::needless_range_loop)]
#[inline(always)]
fn column_batch<const N: usize>(
    columns: &[f64],
    out: &mut [f64; N],
    population: bool,
    kind: Dispersion,
    cancel: &AtomicBool,
) -> Result<bool> {
    let len = columns.len() / N;
    let mut exponents = [0; N];
    for (col, exponent) in columns.chunks_exact(len).zip(&mut exponents) {
        let mut peak = 0i64;
        for chunk in col.chunks(CHECK_EVERY) {
            check(cancel)?;
            // Nonnegative IEEE bits have numeric order, with NaNs above infinity.
            for &x in chunk {
                peak = peak.max(x.abs().to_bits() as i64);
            }
        }
        let max = f64::from_bits(peak as u64);
        if !max.is_finite() || max.is_subnormal() {
            return Ok(false);
        }
        if max != 0. {
            *exponent = libm::frexp(max).1 - 1;
        }
    }
    // Fixed-size scalar arrays let LLVM pack adjacent accumulators into
    // native vectors, including two independent four-wide chains on AVX2.
    let scale = exponents.map(|e| libm::scalbn(1., -e));
    let cols: [&[f64]; N] = std::array::from_fn(|j| &columns[j * len..(j + 1) * len]);
    let anchor: [f64; N] = std::array::from_fn(|j| cols[j][0] * scale[j]);
    let rows_per_check = CHECK_EVERY / N;
    let mut shifted = [Sum::default(); N];
    for first in (0..len).step_by(rows_per_check) {
        check(cancel)?;
        for i in first..(first + rows_per_check).min(len) {
            for j in 0..N {
                shifted[j].add(cols[j][i] * scale[j] - anchor[j]);
            }
        }
    }
    let center = shifted.map(|s| s.value / len as f64);
    let mut squares = [Sum::default(); N];
    let mut residual = [Sum::default(); N];
    for first in (0..len).step_by(rows_per_check) {
        check(cancel)?;
        for i in first..(first + rows_per_check).min(len) {
            for j in 0..N {
                let delta = (cols[j][i] * scale[j] - anchor[j]) - center[j];
                squares[j].add(delta * delta);
                residual[j].add(delta);
            }
        }
    }
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = finish(
            squares[i].value,
            residual[i].value,
            len,
            population,
            exponents[i],
            kind,
        );
    }
    Ok(true)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn eight_columns_avx2(
    columns: &[f64],
    out: &mut [f64; 8],
    population: bool,
    kind: Dispersion,
    cancel: &AtomicBool,
) -> Result<bool> {
    column_batch(columns, out, population, kind, cancel)
}

impl Matrix {
    /// Real f64 std/var subset. NaNs are optional missing values; infinities
    /// produce NaN, including singleton lanes. Input storage is never copied.
    pub fn dispersion(
        &self,
        kind: Dispersion,
        population: bool,
        axis: StatisticsAxis,
        omit_nan: bool,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        check(cancel)?;
        let (rows, cols, length, stride) = match axis {
            StatisticsAxis::All => (1, 1, self.len(), 1),
            StatisticsAxis::Default if self.rows() == 0 && self.cols() == 0 => (1, 1, 0, 1),
            _ => {
                let dim = match axis {
                    StatisticsAxis::Dimension(dim) => dim,
                    _ => self.first_nonsingleton_dimension(),
                };
                if dim == 0 || dim > MAX_ELEMENTS {
                    return Err(format!(
                        "Statistics dimension must be a positive integer <= {MAX_ELEMENTS}"
                    ));
                }
                match dim {
                    1 => (1, self.cols(), self.rows(), 1),
                    2 => (self.rows(), 1, self.cols(), self.rows()),
                    _ => (self.rows(), self.cols(), 1, 1),
                }
            }
        };
        let output_len = Self::checked_len(rows, cols)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(output_len)
            .map_err(|_| "Cannot allocate statistics output".to_owned())?;
        for first in (0..output_len).step_by(CHECK_EVERY) {
            check(cancel)?;
            output.resize((first + CHECK_EVERY).min(output_len), 0.);
        }
        // Preserve available parallelism for tall, narrow matrices.
        let workers = if self.len() >= PAR_STATISTICS && output_len > 1 {
            rayon::current_num_threads()
        } else {
            1
        };
        let batch = if stride == 1 && length >= 32 && output_len / 4 >= workers {
            #[cfg(target_arch = "x86_64")]
            let wide = output_len / 8 >= workers && is_x86_feature_detected!("avx2");
            #[cfg(not(target_arch = "x86_64"))]
            let wide = false;
            if wide { 8 } else { 4 }
        } else {
            1
        };
        let calculate = |(group, out): (usize, &mut [f64])| -> Result<()> {
            let first = group * batch;
            #[cfg(target_arch = "x86_64")]
            if let Ok(eight) = <&mut [f64; 8]>::try_from(&mut *out) {
                let start = first * length;
                let columns = &self.data()[start..start + 8 * length];
                // SAFETY: only the AVX2 feature check above enables batches of eight.
                if unsafe { eight_columns_avx2(columns, eight, population, kind, cancel) }? {
                    return Ok(());
                }
            }
            // A missing value in one half need not force both halves to scalar.
            for (part, out) in out.chunks_mut(4).enumerate() {
                let first = first + part * 4;
                if let Ok(four) = <&mut [f64; 4]>::try_from(&mut *out) {
                    let start = first * length;
                    if column_batch(
                        &self.data()[start..start + 4 * length],
                        four,
                        population,
                        kind,
                        cancel,
                    )? {
                        continue;
                    }
                }
                for (offset, slot) in out.iter_mut().enumerate() {
                    let index = first + offset;
                    let start = if stride == 1 { index * length } else { index };
                    *slot = dispersion_lane(
                        |i| self.data()[start + i * stride],
                        length,
                        population,
                        omit_nan,
                        kind,
                        cancel,
                    )?;
                }
            }
            Ok(())
        };
        // Only independent lanes are scheduled on the existing pool.
        if workers > 1 {
            output
                .par_chunks_mut(batch)
                .enumerate()
                .try_for_each(calculate)?;
        } else {
            output
                .chunks_mut(batch)
                .enumerate()
                .try_for_each(calculate)?;
        }
        check(cancel)?;
        Self::from_column_vec(rows, cols, output)
    }
}

#[cfg(test)]
mod cancellation_probe {
    use super::*;
    use std::cell::Cell;
    thread_local! { pub(super) static REMAINING: Cell<Option<usize>> = const { Cell::new(None) }; }
    pub(super) fn visit(cancel: &AtomicBool) {
        REMAINING.with(|slot| {
            if let Some(n) = slot.get() {
                if n == 0 {
                    slot.set(None);
                    cancel.store(true, Ordering::Relaxed);
                } else {
                    slot.set(Some(n - 1));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batched_dispersion_matches_ordered_scalar_sums() {
        let cancel = AtomicBool::new(false);
        // A finite batch, a mixed batch, a four-column group and a short tail.
        let cols = 23;
        for rows in [32, 131, 1000, CHECK_EVERY + 1] {
            let mut data = Vec::new();
            for column in 0..cols {
                for row in 0..rows {
                    let v = (row % 17) as f64 - 8.;
                    data.push(match column {
                        0 => 0.,
                        1 => f64::MAX * (v / 8.),
                        2 => v * f64::MIN_POSITIVE,
                        3 => 1e16 + v,
                        12 if row == 2 => f64::NAN,
                        13 if row == 4 => f64::INFINITY,
                        16 => v * f64::from_bits(1),
                        _ => v / (column + 1) as f64,
                    });
                }
            }
            let m = Matrix::from_column_vec(rows, cols, data).unwrap();
            for kind in [Dispersion::Variance, Dispersion::StandardDeviation] {
                for population in [true, false] {
                    for omit in [true, false] {
                        let actual = m
                            .dispersion(kind, population, StatisticsAxis::Default, omit, &cancel)
                            .unwrap();
                        for (col, &value) in m.data().chunks_exact(rows).zip(actual.data()) {
                            let expected =
                                dispersion_lane(|i| col[i], rows, population, omit, kind, &cancel)
                                    .unwrap();
                            assert_eq!(value.to_bits(), expected.to_bits());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn active_cancellation_between_reduction_passes_preserves_input_and_retry() {
        let input = Matrix::from_column_vec(
            1,
            CHECK_EVERY * 3,
            (0..CHECK_EVERY * 3).map(|i| (i % 17) as f64).collect(),
        )
        .unwrap();
        let pointer = input.data().as_ptr();
        let cancel = AtomicBool::new(false);
        let expected = input
            .dispersion(
                Dispersion::Variance,
                false,
                StatisticsAxis::All,
                false,
                &cancel,
            )
            .unwrap();
        // Entry/output-fill, three first-pass chunks and first-pass terminal
        // checks precede the centered-sum pass; no sleeps or extra pool.
        cancellation_probe::REMAINING.with(|slot| slot.set(Some(6)));
        assert!(
            input
                .dispersion(
                    Dispersion::Variance,
                    false,
                    StatisticsAxis::All,
                    false,
                    &cancel
                )
                .unwrap_err()
                .contains("cancelled")
        );
        assert!(cancel.load(Ordering::Relaxed));
        cancellation_probe::REMAINING.with(|slot| assert_eq!(slot.get(), None));
        assert_eq!(input.data().as_ptr(), pointer);
        cancel.store(false, Ordering::Relaxed);
        let retry = input
            .dispersion(
                Dispersion::Variance,
                false,
                StatisticsAxis::All,
                false,
                &cancel,
            )
            .unwrap();
        assert_eq!(retry.data()[0].to_bits(), expected.data()[0].to_bits());
    }
}
