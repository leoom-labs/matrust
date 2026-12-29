//! conv, deconv, roots, poly, polyder, polyint, conv2.
use super::{
    Engine, Value, complex_value, is_vector, matrix_value, narrowed_value, real_matrix, text_of,
};
use crate::dsp::hessenberg::{hessenberg_eigenvalues, pair_conjugates, schur_step_limit};
use crate::{Complex64, Matrix, Result};
use nalgebra::{DMatrix, linalg::Schur};
use std::ops::{Add, Mul};
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_WORK: u128 = 1 << 36;
const MAX_DEGREE: usize = 1000;

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Full,
    Same,
    Valid,
}
fn shape_of(value: &Value) -> Result<Shape> {
    let Some(text) = text_of(value) else {
        return Err("Unknown shape parameter.".into());
    };
    if text.eq_ignore_ascii_case("full") {
        Ok(Shape::Full)
    } else if text.eq_ignore_ascii_case("same") {
        Ok(Shape::Same)
    } else if text.eq_ignore_ascii_case("valid") {
        Ok(Shape::Valid)
    } else {
        Err("Unknown shape parameter.".into())
    }
}
fn arg_count(args: &[Value], min: usize, max: usize) -> Result<()> {
    if args.len() < min {
        Err("Not enough input arguments.".into())
    } else if args.len() > max {
        Err("Too many input arguments.".into())
    } else {
        Ok(())
    }
}
fn cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Calculation cancelled".into())
    } else {
        Ok(())
    }
}
fn convolution_budget(a: usize, b: usize) -> Result<()> {
    if a as u128 * b as u128 > MAX_WORK {
        return Err("Convolution is too large (more than 2^36 products)".into());
    }
    Ok(())
}

/// Start of the requested output in the full convolution, along one axis.
fn crop_start(kernel: usize, shape: Shape) -> usize {
    match shape {
        Shape::Full => 0,
        Shape::Same => kernel / 2,
        Shape::Valid => kernel.saturating_sub(1),
    }
}

fn full_convolution(a: &[f64], b: &[f64], cancel: &AtomicBool) -> Result<Vec<f64>> {
    if a.is_empty() || b.is_empty() {
        return Ok(Vec::new());
    }
    convolution_budget(a.len(), b.len())?;
    direct_real_convolution(a, b, 0, a.len() + b.len() - 1, cancel)
}

const REAL_TILE: usize = 2048;

#[inline(always)]
fn accum_taps<const TAPS: usize>(out: &mut [f64], input: &[f64], taps: &[f64; TAPS]) {
    for (slot, window) in out.iter_mut().zip(input.windows(TAPS)) {
        let mut value = *slot;
        for i in 0..TAPS {
            value += taps[i] * window[TAPS - 1 - i];
        }
        *slot = value;
    }
}

/// First-touch variant for zeroed output slots: avoids loading `+0.0` from
/// memory while preserving `+0.0 + (-0.0) == +0.0` accumulation semantics.
#[inline(always)]
fn accum_taps_zero<const TAPS: usize>(out: &mut [f64], input: &[f64], taps: &[f64; TAPS]) {
    for (slot, window) in out.iter_mut().zip(input.windows(TAPS)) {
        let mut value = 0.0_f64;
        for i in 0..TAPS {
            value += taps[i] * window[TAPS - 1 - i];
        }
        *slot = value;
    }
}

/// Handle boundary slots where fewer than `TAPS` rows overlap `[k0, k1)`.
/// Outlined so the interior vector loop keeps minimal register pressure.
#[inline(never)]
fn accum_block_edges<const TAPS: usize>(
    tile: &mut [f64],
    k0: usize,
    k1: usize,
    base: usize,
    long: &[f64],
    taps: &[f64; TAPS],
) {
    let n = long.len();
    let left_lo = base.max(k0);
    let left_hi = (base + TAPS - 1).min(k1);
    if left_lo < left_hi {
        for (i, &tap) in taps.iter().enumerate() {
            let lo = (base + i).max(left_lo);
            let hi = (base + i + n).min(left_hi);
            for k in lo..hi {
                tile[k - k0] += tap * long[k - (base + i)];
            }
        }
    }
    let right_lo = (base + n).max(k0).max(left_hi);
    let right_hi = (base + n + TAPS - 1).min(k1);
    if right_lo < right_hi {
        for (i, &tap) in taps.iter().enumerate() {
            let lo = (base + i).max(right_lo);
            let hi = (base + i + n).min(right_hi);
            for k in lo..hi {
                tile[k - k0] += tap * long[k - (base + i)];
            }
        }
    }
}

/// L1-tiled multi-tap direct real convolution for arbitrary `[start, start+len)` crops.
/// Keeps each output tile and active input slice hot in L1 while preserving
/// exact row-by-row accumulation order. Requires `short.len() >= TAPS` and `long.len() >= TAPS`.
#[inline(always)]
fn direct_real_tiled<const TAPS: usize>(
    short: &[f64],
    long: &[f64],
    start: usize,
    len: usize,
    cancel: &AtomicBool,
) -> Result<Vec<f64>> {
    let pad = TAPS - 1;
    let m = short.len();
    let n = long.len();
    let mut y = vec![0.0_f64; len];
    let (blocks, rem) = short.as_chunks::<TAPS>();
    let rem_base = blocks.len() * TAPS;

    for (tidx, tile) in y.chunks_mut(REAL_TILE).enumerate() {
        cancelled(cancel)?;
        let k0 = start.saturating_add(tidx * REAL_TILE);
        let k1 = k0.saturating_add(tile.len());
        let i_first = k0.saturating_add(1).saturating_sub(n);
        let i_last = k1.min(m);
        if i_first >= i_last {
            continue;
        }
        let b_first = (i_first / TAPS).min(blocks.len());
        let b_last = i_last.div_ceil(TAPS).min(blocks.len());

        for (bi, taps) in blocks[b_first..b_last].iter().enumerate() {
            if bi > 0 && bi.is_multiple_of(8) {
                cancelled(cancel)?;
            }
            let base = (b_first + bi) * TAPS;
            if k0 < base + pad || k1 > base + n {
                accum_block_edges::<TAPS>(tile, k0, k1, base, long, taps);
            }
            let mid_lo = (base + pad).max(k0);
            let mid_hi = (base + n).min(k1);
            if mid_lo < mid_hi {
                let out_slice = &mut tile[mid_lo - k0..mid_hi - k0];
                let in_start = mid_lo - (base + pad);
                if bi == 0 && mid_lo == k0 && mid_hi == k1 {
                    accum_taps_zero::<TAPS>(out_slice, &long[in_start..], taps);
                } else {
                    accum_taps::<TAPS>(out_slice, &long[in_start..], taps);
                }
            }
        }

        let r_start = i_first.saturating_sub(rem_base).min(rem.len());
        let r_end = i_last.saturating_sub(rem_base).min(rem.len());
        for (ri, &tap) in rem[r_start..r_end].iter().enumerate() {
            let i = rem_base + r_start + ri;
            let lo = k0.saturating_sub(i);
            let hi = k1.saturating_sub(i).min(n);
            if lo < hi {
                let dst = i.saturating_sub(k0);
                for (slot, &x) in tile[dst..dst + (hi - lo)].iter_mut().zip(&long[lo..hi]) {
                    *slot += tap * x;
                }
            }
        }
    }
    Ok(y)
}

/// Consume four or five shifted rows at a time for short/medium full convolutions
/// (`long.len() <= REAL_TILE`, both lengths >= 4). Unrolled edge updates avoid
/// nested edge-loop bounds checks while keeping the exact row-by-row order.
#[inline(always)]
fn direct_full_taps<const TAPS: usize>(
    short: &[f64],
    long: &[f64],
    cancel: &AtomicBool,
) -> Result<Vec<f64>> {
    const { assert!(TAPS == 4 || TAPS == 5) };
    let n = long.len();
    let mut result = vec![0.0_f64; short.len() + n - 1];
    let (blocks, rem) = short.as_chunks::<TAPS>();
    let head = long.first_chunk::<4>().unwrap();
    let tail = long.last_chunk::<4>().unwrap();
    // Check at least every 64 rows in either specialization.
    let check_interval = if TAPS == 4 { 16 } else { 8 };
    for (block, taps) in blocks.iter().enumerate() {
        if block.is_multiple_of(check_interval) {
            cancelled(cancel)?;
        }
        let base = block * TAPS;
        let y = &mut result[base..base + n + TAPS - 1];
        let [t0, t1, t2, t3] = *taps.first_chunk::<4>().unwrap();
        y[0] += t0 * head[0];
        y[1] += t0 * head[1];
        y[2] += t0 * head[2];
        y[1] += t1 * head[0];
        y[2] += t1 * head[1];
        y[2] += t2 * head[0];

        y[n] += t1 * tail[3];
        y[n] += t2 * tail[2];
        y[n + 1] += t2 * tail[3];
        y[n] += t3 * tail[1];
        y[n + 1] += t3 * tail[2];
        y[n + 2] += t3 * tail[3];

        if TAPS == 5 {
            y[3] += t0 * head[3];
            y[3] += t1 * head[2];
            y[3] += t2 * head[1];
            y[3] += t3 * head[0];
            y[n] += taps[4] * tail[0];
            y[n + 1] += taps[4] * tail[1];
            y[n + 2] += taps[4] * tail[2];
            y[n + 3] += taps[4] * tail[3];
        }

        if block == 0 {
            accum_taps_zero::<TAPS>(&mut y[TAPS - 1..n], long, taps);
        } else {
            accum_taps::<TAPS>(&mut y[TAPS - 1..n], long, taps);
        }
    }
    let rem_base = blocks.len() * TAPS;
    for (i, &tap) in rem.iter().enumerate() {
        cancelled(cancel)?;
        let start = rem_base + i;
        for (slot, &x) in result[start..start + n].iter_mut().zip(long) {
            *slot += tap * x;
        }
    }
    Ok(result)
}

/// A shifted slice per nonzero tap avoids multiplying entire rows by zero.
/// Reject non-finite inputs because zero times infinity or NaN is significant.
/// When the longer operand supplies the taps, walk it backwards so the short
/// index still increases for each output, including crops of unequal vectors.
fn sparse_real_convolution(
    short: &[f64],
    long: &[f64],
    start: usize,
    len: usize,
    cancel: &AtomicBool,
) -> Result<Option<Vec<f64>>> {
    let nonzeros = |data: &[f64]| -> Result<Option<usize>> {
        let mut count = 0;
        for chunk in data.chunks(FFT_CHUNK) {
            cancelled(cancel)?;
            if !chunk.iter().all(|v| v.is_finite()) {
                return Ok(None);
            }
            count += chunk.iter().filter(|&&v| v != 0.).count();
        }
        Ok(Some(count))
    };
    // Only this segment of the long input can contribute to the crop.
    let first = start.saturating_sub(short.len() - 1);
    let end = (start + len).min(long.len());
    if end <= first {
        return Ok(None);
    }
    let long = &long[first..end];
    let start = start - first;
    let Some(a) = nonzeros(short)? else {
        return Ok(None);
    };
    let Some(b) = nonzeros(long)? else {
        return Ok(None);
    };
    if a > short.len() / 16 && b > long.len() / 16 {
        return Ok(None);
    }
    let mut out = vec![0.; len];
    if a == 0 || b == 0 {
        return Ok(Some(out));
    }
    let reverse = (b as u64 * short.len() as u64) < (a as u64 * long.len() as u64);
    let (taps, input) = if reverse {
        (long, short)
    } else {
        (short, long)
    };
    for step in 0..taps.len() {
        if step.is_multiple_of(FFT_CHUNK) {
            cancelled(cancel)?;
        }
        let i = if reverse { taps.len() - 1 - step } else { step };
        let tap = taps[i];
        if tap == 0. {
            continue;
        }
        let lo = start.saturating_sub(i);
        let hi = (start + len).saturating_sub(i).min(input.len());
        if hi <= lo {
            continue;
        }
        let dst = i.saturating_sub(start);
        for (y, x) in out[dst..dst + hi - lo]
            .chunks_mut(FFT_CHUNK)
            .zip(input[lo..hi].chunks(FFT_CHUNK))
        {
            cancelled(cancel)?;
            for (slot, &sample) in y.iter_mut().zip(x) {
                *slot += tap * sample;
            }
        }
    }
    Ok(Some(out))
}

/// Direct real convolution preserving `direct_convolution`'s exact bit-for-bit
/// accumulation order across full, cropped, short/medium, and long narrow inputs.
fn direct_real_convolution(
    a: &[f64],
    b: &[f64],
    start: usize,
    len: usize,
    cancel: &AtomicBool,
) -> Result<Vec<f64>> {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if len == 0 || short.is_empty() || long.is_empty() {
        return Ok(vec![0.0_f64; len]);
    }
    let m = short.len();
    let n = long.len();
    if len == 1 {
        let k = start;
        let lo = k.saturating_add(1).saturating_sub(n);
        let hi = k.saturating_add(1).min(m);
        let mut v = 0.0_f64;
        if lo < hi {
            let s_slice = &short[lo..hi];
            let l_slice = &long[k + 1 - hi..k + 1 - lo];
            let total = hi - lo;
            let mut done = 0;
            while done < total {
                cancelled(cancel)?;
                let step = (total - done).min(FFT_CHUNK);
                let ss = &s_slice[done..done + step];
                let ls = &l_slice[total - done - step..total - done];
                for (&s, &l) in ss.iter().zip(ls.iter().rev()) {
                    v += s * l;
                }
                done += step;
            }
        }
        return Ok(vec![v]);
    }
    if m >= 128
        && len >= 128
        && m.saturating_mul(n.min(len)) >= 256 * 1024
        && let Some(out) = sparse_real_convolution(short, long, start, len, cancel)?
    {
        return Ok(out);
    }
    if m < 4 || n < 4 {
        return direct_convolution(short, long, start, len, cancel);
    }
    #[cfg(target_arch = "x86_64")]
    if n >= 20 && len >= 20 && is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 is available. Only independent outputs are widened.
        return unsafe { direct_blocks_avx2(short, long, start, len, cancel) };
    }
    direct_blocks(short, long, start, len, cancel)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn direct_blocks_avx2(
    short: &[f64],
    long: &[f64],
    start: usize,
    len: usize,
    cancel: &AtomicBool,
) -> Result<Vec<f64>> {
    direct_blocks(short, long, start, len, cancel)
}

// Inline the same ordered tap loops into the portable and AVX2 callers.
// Keep separate multiplies and adds so every output retains its rounding.
#[inline(always)]
fn direct_blocks(
    short: &[f64],
    long: &[f64],
    start: usize,
    len: usize,
    cancel: &AtomicBool,
) -> Result<Vec<f64>> {
    let n = long.len();
    if start == 0 && n <= REAL_TILE && len == short.len() + n - 1 {
        // Five taps leave n - 4 interior slots, a whole number of AVX2
        // vectors for aligned lengths. Below these measured crossovers the
        // extra edge work and up to four leftover rows cost more than they save.
        if short.len() >= 16 && n >= 80 {
            direct_full_taps::<5>(short, long, cancel)
        } else {
            direct_full_taps::<4>(short, long, cancel)
        }
    } else if short.len() >= 8 && len > REAL_TILE {
        direct_real_tiled::<8>(short, long, start, len, cancel)
    } else {
        direct_real_tiled::<4>(short, long, start, len, cancel)
    }
}

/// Clip the shifted source, preserving the direct kernel's accumulation order.
fn direct_convolution<T: Copy + Default + Add<Output = T> + Mul<Output = T>>(
    a: &[T],
    b: &[T],
    start: usize,
    len: usize,
    cancel: &AtomicBool,
) -> Result<Vec<T>> {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let mut y = vec![T::default(); len];
    if len == 0 || short.is_empty() || long.is_empty() {
        return Ok(y);
    }
    let n = long.len();
    if start == 0 && len == short.len() + n - 1 {
        for (i, &s) in short.iter().enumerate() {
            cancelled(cancel)?;
            for (slot, &l) in y[i..i + n].iter_mut().zip(long) {
                *slot = *slot + s * l;
            }
        }
        return Ok(y);
    }
    for (i, &s) in short.iter().enumerate() {
        cancelled(cancel)?;
        let lo = start.saturating_sub(i);
        let hi = start.saturating_add(len).saturating_sub(i).min(n);
        if lo >= hi {
            continue;
        }
        let dst = i.saturating_sub(start);
        for (slot, &l) in y[dst..dst + (hi - lo)].iter_mut().zip(&long[lo..hi]) {
            *slot = *slot + s * l;
        }
    }
    Ok(y)
}

const FFT_CHUNK: usize = 4096;

/// Avoid transform noise on integral data, sparse impulses, extreme scales and
/// large dynamic ranges. The peak bounds leave headroom for unscaled FFTs.
fn fft_peak(data: &[f64], cancel: &AtomicBool) -> Result<Option<f64>> {
    let (mut peak, mut smallest) = (0.0_f64, f64::INFINITY);
    let mut fractional = false;
    let mut zeros = 0usize;
    let max_zeros = data.len() / 16;
    for block in data.chunks(FFT_CHUNK) {
        cancelled(cancel)?;
        let mut all_finite = true;
        for &x in block {
            let abs = x.abs();
            all_finite &= abs < f64::INFINITY;
            if x == 0. {
                zeros += 1;
            } else {
                if abs > peak {
                    peak = abs;
                }
                if abs < smallest {
                    smallest = abs;
                }
                if !fractional && x.fract() != 0. {
                    fractional = true;
                }
            }
        }
        if !all_finite || zeros > max_zeros {
            return Ok(None);
        }
    }
    Ok((fractional && (1e-120..=1e120).contains(&peak) && smallest >= peak * 1e-8).then_some(peak))
}

/// Power-of-two FFT length when transform convolution clearly beats direct sums.
/// Release measurements show the FFT route overtaking direct multiply-add well
/// below 64 * nfft * log2(nfft); supports up to 2048 stay on direct sums.
fn fft_length(nu: usize, nv: usize, len: usize) -> Option<usize> {
    if nu == 0 || nv == 0 || len == 0 {
        return None;
    }
    let support = nu + nv - 1;
    if support <= 2048 || support > crate::dsp::MAX_FFT_LENGTH {
        return None;
    }
    let nfft = support.next_power_of_two();
    let work = nu.min(nv) as u128 * len.min(nu.max(nv)) as u128;
    // The direct kernel is a contiguous multiply-add. Account for both forward
    // transforms, the inverse, padding and planning before choosing the FFT.
    (work >= 64 * nfft as u128 * nfft.ilog2().max(1) as u128).then_some(nfft)
}

#[inline]
fn direct_convolution_at(short: &[f64], long: &[f64], k: usize) -> f64 {
    let lo = (k + 1).saturating_sub(long.len());
    let hi = (k + 1).min(short.len());
    if lo >= hi {
        return 0.;
    }
    let mut v = 0.;
    for (&s, &l) in short[lo..hi]
        .iter()
        .zip(long[k + 1 - hi..k + 1 - lo].iter().rev())
    {
        v += s * l;
    }
    v
}

/// Real convolution via two half-length (`nfft / 2`) forward FFTs and one
/// half-length inverse FFT using a single bounded RustFFT forward plan.
fn fft_convolution(
    engine: &Engine,
    a: &Matrix,
    b: &Matrix,
    start: usize,
    len: usize,
    nfft: usize,
) -> Result<Option<Vec<f64>>> {
    if nfft < 4
        || !nfft.is_power_of_two()
        || nfft > crate::dsp::MAX_FFT_LENGTH
        || a.len() + b.len() > nfft + 1
        || start.saturating_add(len) > nfft
    {
        return Ok(None);
    }
    engine.check_cancel()?;
    let m = nfft / 2;
    let auto = std::ptr::eq(a.data(), b.data());
    let Some(pa) = fft_peak(a.data(), &engine.cancel)? else {
        return Ok(None);
    };
    let pb = if auto {
        pa
    } else {
        let Some(p) = fft_peak(b.data(), &engine.cancel)? else {
            return Ok(None);
        };
        p
    };
    let other = (!auto).then_some(b.data());
    let za = match super::super::real_fft_product::inverse::<false>(
        engine,
        a.data(),
        other,
        nfft,
        len,
    ) {
        Ok(z) => z,
        Err(_) => {
            // A memory or planning limit leaves the direct kernel available.
            engine.check_cancel()?;
            return Ok(None);
        }
    };

    // FFT errors scale with the whole signal. Recompute near-cancelling
    // coefficients directly, including exact zeros at the support edges.
    let (short, long) = if a.len() <= b.len() {
        (a.data(), b.data())
    } else {
        (b.data(), a.data())
    };
    let inv_m = 1.0 / m as f64;
    let small = 1e-8 * pa * pb * short.len() as f64;
    let mut out = Vec::new();
    if out.try_reserve_exact(len).is_err() {
        return Ok(None);
    }
    let mut push = |sample: f64| -> Result<()> {
        let value = sample * inv_m;
        if value.abs() <= small || !value.is_finite() {
            engine.check_cancel()?;
            out.push(direct_convolution_at(short, long, start + out.len()));
        } else {
            out.push(value);
        }
        Ok(())
    };
    let end = start + len;
    if start < end && start % 2 == 1 {
        push(-za[start / 2].im)?;
    }
    let first = start.div_ceil(2);
    for block in za[first.min(end / 2)..end / 2].chunks(FFT_CHUNK / 2) {
        engine.check_cancel()?;
        for z in block {
            push(z.re)?;
            push(-z.im)?;
        }
    }
    if start < end && end % 2 == 1 {
        push(za[end / 2].re)?;
    }
    engine.check_cancel()?;
    Ok(Some(out))
}

/// Recognize integral outer products only when every intermediate and final
/// sum stays exactly representable. Reordering arbitrary floating-point
/// products changes their rounding and nonfinite propagation.
fn exact_factors<'a>(
    a: &Matrix,
    b: &'a Matrix,
    cancel: &AtomicBool,
) -> Result<Option<(&'a [f64], Vec<f64>)>> {
    let mut pivot = None;
    let mut peak = 0.0_f64;
    for (i, &x) in b.data().iter().enumerate() {
        if i.is_multiple_of(4096) {
            cancelled(cancel)?;
        }
        if x.fract() != 0. || x.abs() > (1u64 << 52) as f64 {
            return Ok(None);
        }
        if x != 0. && pivot.is_none() {
            pivot = Some(i);
        }
        peak = peak.max(x.abs());
    }
    let Some(p) = pivot else {
        return Ok(None);
    };
    let first = p / b.rows() * b.rows();
    let column = &b.data()[first..first + b.rows()];
    let mut row = Vec::with_capacity(b.cols());
    for c in b.data().chunks_exact(b.rows()) {
        cancelled(cancel)?;
        let factor = c[p % b.rows()] / b.data()[p];
        if factor.fract() != 0. {
            return Ok(None);
        }
        for (i, (&x, &y)) in column.iter().zip(c).enumerate() {
            if i.is_multiple_of(4096) {
                cancelled(cancel)?;
            }
            if x * factor != y {
                return Ok(None);
            }
        }
        row.push(factor);
    }
    let bound = (1u64 << 52) as f64 / peak / b.len() as f64;
    for block in a.data().chunks(4096) {
        cancelled(cancel)?;
        if block.iter().any(|x| x.fract() != 0. || x.abs() > bound) {
            return Ok(None);
        }
    }
    Ok(Some((column, row)))
}

/// Convolution orientation: 'full' follows the longer input (the second on a tie),
/// 'same' and 'valid' follow the first; rows stay rows (size(x,1) == 1).
fn column_result(u: (usize, usize), v: (usize, usize), shape: Shape) -> bool {
    let follow = if shape == Shape::Full && u.0 * u.1 <= v.0 * v.1 {
        v
    } else {
        u
    };
    follow.0 != 1
}
fn complex_data(value: &Value, who: &str) -> Result<Vec<Complex64>> {
    match value {
        Value::Complex(c) => Ok(c.data().to_vec()),
        other => Ok(real_matrix(other, who)?
            .data()
            .iter()
            .map(|&x| Complex64::new(x, 0.))
            .collect()),
    }
}
fn dims(value: &Value) -> (usize, usize) {
    match value {
        Value::Matrix(m) => (m.rows(), m.cols()),
        Value::Logical(m) => (m.rows(), m.cols()),
        Value::Complex(m) => (m.rows(), m.cols()),
        _ => (0, 0),
    }
}
fn vector_dims(value: &Value, who: &str) -> Result<(usize, usize)> {
    match value {
        Value::Matrix(_) | Value::Logical(_) | Value::Complex(_) => {
            let (r, c) = dims(value);
            if r == 1 || c == 1 {
                Ok((r, c))
            } else {
                Err(format!("{who}: A and B must be vectors."))
            }
        }
        Value::Text(s) => Ok((1, s.chars().count())),
        _ => Err(format!("{who}: inputs must be numeric or logical arrays")),
    }
}
/// conv2 'full' length along one dimension; with an empty side it is the
/// longer one (reference: conv2([],[1 2]) is 1-by-2 zeros, conv2([],[]) 0-by-0).
fn full_len(a: usize, b: usize) -> usize {
    if a == 0 || b == 0 {
        a.max(b)
    } else {
        a + b - 1
    }
}
/// conv/conv2 accept only double data (reference errors on logical and char).
fn double_only(args: &[Value]) -> Result<()> {
    if args.iter().any(|v| matches!(v, Value::Text(_))) {
        return Err("Undefined function 'conv2' for input arguments of type 'char'.".into());
    }
    if args.iter().any(|v| matches!(v, Value::Logical(_))) {
        return Err("First and second arguments must be single or double.".into());
    }
    Ok(())
}
fn orient(len: usize, column: bool) -> (usize, usize) {
    if column { (len, 1) } else { (1, len) }
}
/// Eigenvalues of a real square matrix after diagonal (power-of-two) balancing.
pub(super) fn eigenvalues(mut a: DMatrix<f64>) -> Result<Vec<Complex64>> {
    let n = a.nrows();
    if n == 0 {
        return Ok(Vec::new());
    }
    if a.iter().any(|x| !x.is_finite()) {
        return Err("Input to EIG must not contain NaN or Inf.".into());
    }
    for _ in 0..64 {
        let mut converged = true;
        for i in 0..n {
            let (mut c, mut r) = (0., 0.);
            for j in 0..n {
                if j != i {
                    c += a[(j, i)].abs();
                    r += a[(i, j)].abs();
                }
            }
            if c == 0. || r == 0. {
                continue;
            }
            let s = c + r;
            let (mut f, mut scaled, mut g) = (1., c, r / 2.);
            while scaled < g {
                f *= 2.;
                scaled *= 4.;
            }
            g = r * 2.;
            while scaled >= g {
                f /= 2.;
                scaled /= 4.;
            }
            // Accept only when the scaled norms shrink by at least 5%.
            if c * f + r / f < 0.95 * s {
                for j in 0..n {
                    a[(i, j)] /= f;
                    a[(j, i)] *= f;
                }
                converged = false;
            }
        }
        if converged {
            break;
        }
    }
    // Bounded: root clusters can make nalgebra's iteration cycle for ever. The
    // balanced companion matrix is Hessenberg, so the fallback applies directly;
    // `poly` also comes here with full matrices, which get the longer limit.
    let n = a.nrows();
    let hessenberg = (0..n).all(|j| (j + 2..n).all(|i| a[(i, j)] == 0.));
    let limit = if hessenberg {
        schur_step_limit(n)
    } else {
        1000 * n + 10000
    };
    if let Some(schur) = Schur::try_new(a.clone(), f64::EPSILON, limit) {
        return Ok(schur.complex_eigenvalues().iter().copied().collect());
    }
    if !hessenberg {
        return Err("EIG did not converge".into());
    }
    let mut values =
        hessenberg_eigenvalues(a.map(|v| Complex64::new(v, 0.))).ok_or("EIG did not converge")?;
    pair_conjugates(&mut values);
    Ok(values)
}

impl Engine {
    pub(in crate::engine) fn polyopt_conv(&self, args: &[Value]) -> Result<Value> {
        arg_count(args, 2, 3)?;
        let u = vector_dims(&args[0], "conv")?;
        let v = vector_dims(&args[1], "conv")?;
        let shape = args.get(2).map_or(Ok(Shape::Full), shape_of)?;
        double_only(&args[..2])?;
        let (nu, nv) = (u.0 * u.1, v.0 * v.1);
        self.polyopt_admit(nu + nv + (nu + nv).saturating_sub(1))?;
        let column = column_result(u, v, shape);
        let complex = matches!(args[0], Value::Complex(_)) || matches!(args[1], Value::Complex(_));
        let out_len = match shape {
            Shape::Full => (nu + nv).saturating_sub(1) * usize::from(nu > 0 && nv > 0),
            Shape::Same => nu,
            Shape::Valid => (nu + 1).saturating_sub(nv),
        };
        if nu == 0 || nv == 0 {
            let len = if shape == Shape::Full {
                full_len(nu, nv)
            } else {
                out_len
            };
            let (r, c) = orient(len, column);
            return matrix_value(r, c, vec![0.; len]);
        }
        let (r, c) = orient(out_len, column);
        convolution_budget(nu, nv)?;
        let start = crop_start(nv, shape);
        if complex {
            let data = direct_convolution(
                &complex_data(&args[0], "conv")?,
                &complex_data(&args[1], "conv")?,
                start,
                out_len,
                &self.cancel,
            )?;
            narrowed_value(self, r, c, data)
        } else {
            let (a_owned, b_owned);
            let (a, b) = match (&args[0], &args[1]) {
                (Value::Matrix(a), Value::Matrix(b)) => (a, b),
                _ => {
                    a_owned = real_matrix(&args[0], "conv")?;
                    b_owned = real_matrix(&args[1], "conv")?;
                    (&a_owned, &b_owned)
                }
            };
            let data = if let Some(nfft) = fft_length(a.len(), b.len(), out_len)
                && let Some(data) = fft_convolution(self, a, b, start, out_len, nfft)?
            {
                data
            } else {
                direct_real_convolution(a.data(), b.data(), start, out_len, &self.cancel)?
            };
            matrix_value(r, c, data)
        }
    }

    pub(super) fn polyopt_deconv(&self, args: &[Value], nout: usize) -> Result<Vec<Value>> {
        arg_count(args, 2, 2)?;
        let bd = vector_dims(&args[0], "deconv")?;
        vector_dims(&args[1], "deconv")?;
        let b = real_matrix(&args[0], "deconv")?;
        let a = real_matrix(&args[1], "deconv")?;
        let a = a.data();
        let Some(&lead) = a.first() else {
            return Err("Index exceeds matrix dimensions.".into());
        };
        if lead == 0. {
            return Err("First coefficient of A must be non-zero.".into());
        }
        let (nb, na) = (b.len(), a.len());
        self.polyopt_admit(2 * nb + 1)?;
        if na > nb {
            return Ok(vec![
                matrix_value(1, 1, vec![0.])?,
                matrix_value(bd.0, bd.1, b.data().to_vec())?,
            ]
            .into_iter()
            .take(nout.max(1))
            .collect());
        }
        let nq = nb - na + 1;
        let mut q = vec![0.; nq];
        for k in 0..nq {
            self.check_cancel()?;
            let mut s = b.data()[k];
            for j in 1..na.min(k + 1) {
                s -= a[j] * q[k - j];
            }
            q[k] = s / a[0];
        }
        // deconv: q is a column when b is not a row (mb ~= 1).
        let (qr, qc) = orient(nq, bd.0 != 1);
        let mut outputs = vec![matrix_value(qr, qc, q.clone())?];
        if nout > 1 {
            let prod = full_convolution(a, &q, &self.cancel)?;
            let r: Vec<f64> = b.data().iter().zip(&prod).map(|(x, y)| x - y).collect();
            outputs.push(matrix_value(bd.0, bd.1, r)?);
        }
        Ok(outputs)
    }

    pub(super) fn polyopt_roots(&self, args: &[Value]) -> Result<Value> {
        arg_count(args, 1, 1)?;
        let (rows, cols) = dims(&args[0]);
        if rows * cols == 0 {
            real_matrix(&args[0], "roots")?;
            return matrix_value(0, 1, Vec::new());
        }
        if rows != 1 && cols != 1 {
            return Err("Input must be a vector.".into());
        }
        let x = complex_data(&args[0], "roots")?;
        if x.iter().any(|v| !v.is_finite()) {
            return Err("Input to ROOTS must not contain NaN or Inf.".into());
        }
        let zero = Complex64::new(0., 0.);
        let Some(lead) = x.iter().position(|&v| v != zero) else {
            return matrix_value(0, 1, Vec::new());
        };
        let last = x.iter().rposition(|&v| v != zero).unwrap_or(lead);
        let c = &x[lead..=last];
        if c.len() > MAX_DEGREE + 1 {
            return Err(format!("roots supports degree up to {MAX_DEGREE}"));
        }
        // roots: the roots at zero (trailing zero coefficients) come first.
        let mut roots = vec![zero; x.len() - 1 - last];
        let m = c.len() - 1;
        if m > 0 {
            let d: Vec<Complex64> = c[1..].iter().map(|v| v / c[0]).collect();
            if d.iter().any(|v| !v.is_finite()) {
                return Err("roots: coefficients overflow when scaled by the leading term".into());
            }
            self.check_cancel()?;
            if d.iter().all(|v| v.im == 0.) {
                let mut a = DMatrix::<f64>::zeros(m, m);
                for j in 0..m {
                    a[(0, j)] = -d[j].re;
                }
                for i in 1..m {
                    a[(i, i - 1)] = 1.;
                }
                roots.extend(eigenvalues(a)?);
            } else {
                let mut a = DMatrix::<Complex64>::zeros(m, m);
                for j in 0..m {
                    a[(0, j)] = -d[j];
                }
                for i in 1..m {
                    a[(i, i - 1)] = Complex64::new(1., 0.);
                }
                match Schur::try_new(a.clone(), f64::EPSILON, schur_step_limit(m))
                    .and_then(|schur| schur.eigenvalues())
                {
                    Some(values) => roots.extend(values.iter()),
                    None => roots.extend(hessenberg_eigenvalues(a).ok_or("EIG did not converge")?),
                }
            }
            self.check_cancel()?;
        }
        let n = roots.len();
        self.polyopt_admit(2 * n)?;
        narrowed_value(self, n, 1, roots)
    }

    pub(super) fn polyopt_poly(&self, args: &[Value]) -> Result<Value> {
        arg_count(args, 1, 1)?;
        let (rows, cols) = dims(&args[0]);
        if !matches!(
            args[0],
            Value::Matrix(_) | Value::Logical(_) | Value::Complex(_)
        ) {
            return Err("poly: input must be numeric or logical".into());
        }
        let e: Vec<Complex64> = if rows * cols == 0 {
            Vec::new()
        } else if rows == 1 || cols == 1 {
            complex_data(&args[0], "poly")?
        } else if rows == cols {
            if matches!(args[0], Value::Complex(_)) {
                return Err("poly: complex matrices are not supported".into());
            }
            let m = real_matrix(&args[0], "poly")?;
            if m.len() > MAX_DEGREE * MAX_DEGREE {
                return Err(format!(
                    "poly supports matrices up to {MAX_DEGREE}-by-{MAX_DEGREE}"
                ));
            }
            eigenvalues(DMatrix::from_column_slice(rows, cols, m.data()))?
        } else {
            return Err("Argument must be a vector or a square matrix.".into());
        };
        let n = e.len();
        self.polyopt_admit(2 * n + 2)?;
        let mut y = vec![Complex64::new(0., 0.); n + 1];
        y[0] = Complex64::new(1., 0.);
        for (j, &root) in e.iter().enumerate() {
            self.check_cancel()?;
            for i in (1..=j + 1).rev() {
                let t = root * y[i - 1];
                y[i] -= t;
            }
        }
        // Conjugate-closed root sets give a real polynomial.
        let real = e.iter().all(|z| z.im == 0.) || conjugate_closed(&e);
        if real {
            matrix_value(1, n + 1, y.iter().map(|z| z.re).collect())
        } else {
            complex_value(self, 1, n + 1, y)
        }
    }

    /// Read coefficients in column-major order. With two outputs, apply
    /// the quotient rule and return its numerator and squared denominator.
    pub(super) fn polyopt_polyder(&self, args: &[Value], nout: usize) -> Result<Vec<Value>> {
        arg_count(args, 1, 2)?;
        let u = real_matrix(&args[0], "polyder")?.data().to_vec();
        let v = match args.get(1) {
            Some(second) => real_matrix(second, "polyder")?.data().to_vec(),
            None => vec![1.],
        };
        self.polyopt_admit(2 * (u.len() + v.len()) + 2)?;
        let a1 = full_convolution(&derivative(&u), &v, &self.cancel)?;
        let a2 = full_convolution(&u, &derivative(&v), &self.cancel)?;
        let len = a1.len().max(a2.len());
        let sign = if nout < 2 { 1. } else { -1. };
        let a: Vec<f64> = (0..len)
            .map(|i| {
                let at = |p: &[f64]| (i + p.len()).checked_sub(len).map_or(0., |k| p[k]);
                at(&a1) + sign * at(&a2)
            })
            .collect();
        let a = strip_leading_zeros(a);
        let mut out = vec![matrix_value(1, a.len(), a)?];
        if nout > 1 {
            let b = strip_leading_zeros(full_convolution(&v, &v, &self.cancel)?);
            out.push(matrix_value(1, b.len(), b)?);
        }
        Ok(out)
    }

    pub(super) fn polyopt_polyint(&self, args: &[Value]) -> Result<Value> {
        arg_count(args, 1, 2)?;
        let (rows, _) = dims(&args[0]);
        let p = complex_data(&args[0], "polyint")?;
        // Integration divides each coefficient by its new exponent, using
        // a row of divisors; only row and scalar inputs fit.
        if rows != 1 && p.len() != 1 {
            return Err("Matrix dimensions must agree.".into());
        }
        let k = match args.get(1) {
            None => vec![Complex64::new(0., 0.)],
            Some(v) => {
                let (kr, kc) = dims(v);
                let k = complex_data(v, "polyint")?;
                if kr != 1 && kr * kc != 0 {
                    return Err(
                        "Dimensions of matrices being concatenated are not consistent.".into(),
                    );
                }
                k
            }
        };
        let n = p.len();
        self.polyopt_admit(n + k.len())?;
        let mut y: Vec<Complex64> = p
            .iter()
            .enumerate()
            .map(|(i, v)| v / (n - i) as f64)
            .collect();
        y.extend(k);
        let single = super::super::complex_values::is_single_value(&args[0])
            || args
                .get(1)
                .is_some_and(super::super::complex_values::is_single_value);
        let value = narrowed_value(self, 1, y.len(), y)?;
        if single {
            super::super::complex_values::cast_single_value(&self.cancel, value)
        } else {
            Ok(value)
        }
    }

    pub(super) fn polyopt_conv2(&self, args: &[Value]) -> Result<Value> {
        arg_count(args, 2, 4)?;
        let separable = args.len() >= 3 && text_of(&args[2]).is_none();
        let shape = match args.len() {
            2 => Shape::Full,
            3 if !separable => shape_of(&args[2])?,
            4 => shape_of(&args[3])?,
            _ => Shape::Full,
        };
        if args.len() == 4 && !separable {
            return Err("Too many input arguments.".into());
        }
        if separable {
            let col = real_matrix(&args[0], "conv2")?;
            let row = real_matrix(&args[1], "conv2")?;
            let a = real_matrix(&args[2], "conv2")?;
            if !is_vector(&col) || !is_vector(&row) {
                return Err("conv2: the first two inputs must be vectors".into());
            }
            let step1 = self.polyopt_conv2_core(&a, col.data(), col.len(), 1, shape)?;
            let out = self.polyopt_conv2_core(&step1, row.data(), 1, row.len(), shape)?;
            return Ok(Value::Matrix(out));
        }
        double_only(&args[..2])?;
        if matches!(args[0], Value::Complex(_)) || matches!(args[1], Value::Complex(_)) {
            let (ma, na) = dims(&args[0]);
            let (mb, nb) = dims(&args[1]);
            let a = complex_data(&args[0], "conv2")?;
            let b = complex_data(&args[1], "conv2")?;
            let (r, c, data) = self.polyopt_conv2_data(&a, ma, na, &b, mb, nb, shape)?;
            return narrowed_value(self, r, c, data);
        }
        let a = real_matrix(&args[0], "conv2")?;
        let b = real_matrix(&args[1], "conv2")?;
        let (ma, na) = (a.rows(), a.cols());
        let (mb, nb) = (b.rows(), b.cols());
        let full = full_len(ma, mb).saturating_mul(full_len(na, nb));
        if !a.is_empty()
            && mb >= 4
            && nb >= 4
            && a.len().saturating_mul(b.len()) >= 262_144
            && (shape != Shape::Valid || (ma >= mb && na >= nb))
            && self
                .polyopt_admit(full.saturating_mul(2).saturating_add(nb))
                .is_ok()
            && convolution_budget(a.len(), b.len()).is_ok()
            && let Some((column, row)) = exact_factors(&a, &b, &self.cancel)?
        {
            let step1 = self.polyopt_conv2_core(&a, column, mb, 1, shape)?;
            return Ok(Value::Matrix(
                self.polyopt_conv2_core(&step1, &row, 1, nb, shape)?,
            ));
        }
        Ok(Value::Matrix(self.polyopt_conv2_core(
            &a,
            b.data(),
            b.rows(),
            b.cols(),
            shape,
        )?))
    }

    fn polyopt_conv2_core(
        &self,
        a: &Matrix,
        b: &[f64],
        mb: usize,
        nb: usize,
        shape: Shape,
    ) -> Result<Matrix> {
        let (r, c, data) =
            self.polyopt_conv2_data(a.data(), a.rows(), a.cols(), b, mb, nb, shape)?;
        Matrix::from_column_vec(r, c, data)
    }

    /// Column-major 2-D convolution of an ma-by-na A with an mb-by-nb B.
    #[allow(clippy::too_many_arguments)]
    fn polyopt_conv2_data<T: Copy + Default + Add<Output = T> + Mul<Output = T>>(
        &self,
        a: &[T],
        ma: usize,
        na: usize,
        b: &[T],
        mb: usize,
        nb: usize,
        shape: Shape,
    ) -> Result<(usize, usize, Vec<T>)> {
        let empty = ma == 0 || na == 0 || mb == 0 || nb == 0;
        let (fr, fc) = (full_len(ma, mb), full_len(na, nb));
        let (or, oc) = match shape {
            Shape::Full => (fr, fc),
            Shape::Same => (ma, na),
            Shape::Valid => ((ma + 1).saturating_sub(mb), (na + 1).saturating_sub(nb)),
        };
        self.polyopt_admit(fr.saturating_mul(fc).saturating_add(or.saturating_mul(oc)))?;
        convolution_budget(a.len(), b.len())?;
        let mut out = vec![T::default(); or * oc];
        if empty || or == 0 || oc == 0 {
            return Ok((or, oc, out));
        }
        let (r0, c0) = (crop_start(mb, shape), crop_start(nb, shape));
        // A kernel entry at (rb, cb) shifts A by that offset. Intersect the
        // shifted rectangle with the requested crop before touching its data.
        for cb in 0..nb {
            self.check_cancel()?;
            let left = c0.saturating_sub(cb);
            let right = (c0 + oc).saturating_sub(cb).min(na);
            if left >= right {
                continue;
            }
            for rb in 0..mb {
                if rb.is_multiple_of(256) {
                    self.check_cancel()?;
                }
                let top = r0.saturating_sub(rb);
                let bottom = (r0 + or).saturating_sub(rb).min(ma);
                if top >= bottom {
                    continue;
                }
                let w = b[cb * mb + rb];
                let row = rb.saturating_sub(r0);
                for ca in left..right {
                    let src = &a[ca * ma + top..ca * ma + bottom];
                    let offset = (ca + cb - c0) * or + row;
                    let dst = &mut out[offset..offset + src.len()];
                    for (d, &s) in dst.iter_mut().zip(src) {
                        *d = *d + s * w;
                    }
                }
            }
        }
        Ok((or, oc, out))
    }
}

/// Derivative coefficients; constant or empty polynomials yield [0].
fn derivative(p: &[f64]) -> Vec<f64> {
    let n = p.len();
    if n < 2 {
        return vec![0.];
    }
    p[..n - 1]
        .iter()
        .enumerate()
        .map(|(i, v)| v * (n - 1 - i) as f64)
        .collect()
}
fn strip_leading_zeros(p: Vec<f64>) -> Vec<f64> {
    match p.iter().position(|&x| x != 0.) {
        Some(first) => p[first..].to_vec(),
        None => vec![0.],
    }
}
fn conjugate_closed(e: &[Complex64]) -> bool {
    let mut pos: Vec<(f64, f64)> = e
        .iter()
        .filter(|z| z.im > 0.)
        .map(|z| (z.re, z.im))
        .collect();
    let mut neg: Vec<(f64, f64)> = e
        .iter()
        .filter(|z| z.im < 0.)
        .map(|z| (z.re, -z.im))
        .collect();
    if pos.len() != neg.len() {
        return false;
    }
    let key =
        |a: &(f64, f64), b: &(f64, f64)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal);
    pos.sort_by(key);
    neg.sort_by(key);
    pos == neg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_length_matches_measured_crossover() {
        assert_eq!(fft_length(128, 128, 255), None);
        assert_eq!(fft_length(1024, 1024, 2047), None);
        assert_eq!(fft_length(2048, 2048, 4095), Some(4096));
        assert_eq!(fft_length(3584, 3584, 7167), Some(8192));
        assert_eq!(fft_length(4097, 4097, 8193), Some(16384));
        assert_eq!(fft_length(16384, 16384, 1), None);
        assert_eq!(fft_length(2048, 2048, 0), None);
    }

    #[test]
    fn sparse_taps_preserve_product_order_in_both_directions_and_crops() {
        let cancel = AtomicBool::new(false);
        for (m, n) in [(512, 512), (520, 1201), (257, 4097)] {
            let mut short = vec![-0.; m];
            let mut long = vec![0.; n];
            for (data, step) in [(&mut short, 21), (&mut long, 39)] {
                let len = data.len();
                for (j, i) in (0..len).step_by(step).enumerate() {
                    data[i] = [1e16, 1., -1e16, -0.25, f64::from_bits(1)][j % 5];
                }
                data[len - 1] = 0.5;
            }
            let dense = vec![1.; n];
            for (a, b) in [
                (&short[..], &long[..]),
                (&short[..], &dense[..]),
                (&dense[..m], &long[..]),
                (&long[..], &short[..]),
            ] {
                for (start, len) in [(0, m + n - 1), (m / 2, n), (n / 2, m), (m - 1, n - m + 1)] {
                    let expected = direct_convolution(a, b, start, len, &cancel).unwrap();
                    let actual = direct_real_convolution(a, b, start, len, &cancel).unwrap();
                    assert_eq!(actual.len(), len);
                    for (i, (v, w)) in actual.iter().zip(expected).enumerate() {
                        assert_eq!(v.to_bits(), w.to_bits(), "{m} {n} {start} {len} {i}");
                    }
                }
            }
        }
        let zero = vec![-0.; 512];
        let mut taps = vec![1.; 512];
        assert!(
            sparse_real_convolution(&zero, &taps, 0, 1023, &cancel)
                .unwrap()
                .unwrap()
                .iter()
                .all(|x| x.to_bits() == 0)
        );
        for v in [f64::INFINITY, f64::NAN] {
            taps[255] = v;
            assert!(
                sparse_real_convolution(&taps, &zero, 0, 1023, &cancel)
                    .unwrap()
                    .is_none()
            );
            let out = direct_real_convolution(&zero, &taps, 0, 1023, &cancel).unwrap();
            assert!(out[255..767].iter().all(|x| x.is_nan()));
        }
        assert!(direct_real_convolution(&zero, &zero, 0, 1023, &AtomicBool::new(true)).is_err());
    }

    #[test]
    fn tap_blocks_match_ordered_sums_across_edges_and_tails() {
        let cancel = AtomicBool::new(false);
        for n in [
            4, 7, 16, 31, 32, 33, 64, 96, 127, 128, 129, 2048, 2049, 4100, 32770,
        ] {
            let mut b: Vec<_> = (0..n).map(|i| (i as f64 * 0.29).cos()).collect();
            b[3.min(n - 1)] = -0.;
            b[n / 2] = f64::INFINITY;
            b[n - 2] = f64::NAN;
            for m in [1, 3, 4, 5, 7, 8, 11, 16, 67] {
                let a: Vec<_> = (0..m).map(|i| (i as f64 * 0.13).sin()).collect();
                for (start, len) in [
                    (0, n + m - 1),
                    (crop_start(m, Shape::Same), n),
                    (crop_start(n, Shape::Same), m),
                    (crop_start(m, Shape::Valid), (n + 1).saturating_sub(m)),
                    (crop_start(n, Shape::Valid), (m + 1).saturating_sub(n)),
                ] {
                    let expected = direct_convolution(&b, &a, start, len, &cancel).unwrap();
                    let actual = direct_real_convolution(&b, &a, start, len, &cancel).unwrap();
                    assert_eq!(actual.len(), expected.len());
                    for (x, y) in actual.iter().zip(expected) {
                        assert!(x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()));
                    }
                }
            }
        }
        let long_100k: Vec<_> = (0..100_000).map(|i| (i as f64 * 0.29).cos()).collect();
        let short_11: Vec<_> = (0..11).map(|i| (i as f64 * 0.13).sin()).collect();
        for (start, len) in [
            (0, long_100k.len() + short_11.len() - 1),
            (crop_start(short_11.len(), Shape::Same), long_100k.len()),
            (
                crop_start(short_11.len(), Shape::Valid),
                long_100k.len() + 1 - short_11.len(),
            ),
        ] {
            let expected = direct_convolution(&long_100k, &short_11, start, len, &cancel).unwrap();
            let actual =
                direct_real_convolution(&long_100k, &short_11, start, len, &cancel).unwrap();
            assert_eq!(actual.len(), expected.len());
            for (x, y) in actual.iter().zip(expected) {
                assert!(x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()));
            }
        }
        // Single-output dot product and long narrow tiled paths respect cancellation.
        let cancelled_flag = AtomicBool::new(true);
        assert!(direct_real_convolution(&[1.; 4], &[1.; 96], 0, 99, &cancelled_flag).is_err());
        assert!(direct_real_convolution(&[1.; 16], &[1.; 80], 0, 95, &cancelled_flag).is_err());
        assert!(direct_real_convolution(&[1.; 16], &[1.; 5000], 0, 5015, &cancelled_flag).is_err());
        assert!(direct_real_convolution(&[1.; 64], &[1.; 64], 63, 1, &cancelled_flag).is_err());
    }

    #[test]
    fn direct_full_path_preserves_cropped_accumulation_order() {
        let cancel = AtomicBool::new(false);
        let a: Vec<f64> = (1..=37).map(|i| (i as f64 * 0.13).sin()).collect();
        let b: Vec<f64> = (1..=53).map(|i| (i as f64 * 0.29).cos()).collect();
        let full = direct_convolution(&a, &b, 0, a.len() + b.len() - 1, &cancel).unwrap();
        let mut expected = vec![0.; a.len() + b.len() - 1];
        for (i, &s) in a.iter().enumerate() {
            for (j, &l) in b.iter().enumerate() {
                expected[i + j] += s * l;
            }
        }
        assert_eq!(
            full.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            expected.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
        let s0 = crop_start(b.len(), Shape::Same);
        let same = direct_convolution(&a, &b, s0, a.len(), &cancel).unwrap();
        assert_eq!(
            same.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            full[s0..s0 + a.len()]
                .iter()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>()
        );
        let v0 = crop_start(a.len(), Shape::Valid);
        let vlen = b.len() - a.len() + 1;
        let valid = direct_convolution(&b, &a, v0, vlen, &cancel).unwrap();
        assert_eq!(
            valid.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            full[v0..v0 + vlen]
                .iter()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn half_real_fft_preserves_unequal_product_direction_and_padding() {
        let x = Matrix::from_column_vec(1, 4, vec![1., -2., 3., 0.5]).unwrap();
        let y = Matrix::from_column_vec(3, 1, vec![1., 2., -0.5]).unwrap();
        let product = fft_convolution(&Engine::default(), &x, &y, 0, 8, 8)
            .unwrap()
            .unwrap();
        for (got, expected) in product.iter().zip([1., 0., -1.5, 7.5, -0.5, -0.25, 0., 0.]) {
            assert!((got - expected).abs() < 1e-12);
        }
    }

    #[test]
    fn half_real_fft_matches_direct_across_dc_nyquist_crops_budget_and_cancel() {
        let mut engine = Engine::default();
        // DC + Nyquist + quarter-Nyquist + non-harmonic tones, odd/even lengths.
        let a_data: Vec<f64> = (0..2049)
            .map(|i| {
                let f = i as f64;
                1.25 + 0.75 * if i % 2 == 0 { 1. } else { -1. }
                    + 0.5 * (std::f64::consts::FRAC_PI_2 * f).cos()
                    + 0.125 * (f * 0.07).sin()
            })
            .collect();
        let b_data: Vec<f64> = (0..2048)
            .map(|i| {
                let f = i as f64;
                -0.5 + 1.5 * if i % 2 == 0 { 1. } else { -1. }
                    + 0.25 * (std::f64::consts::FRAC_PI_2 * f).sin()
                    - 0.125 * (f * 0.11).cos()
            })
            .collect();
        let a = Matrix::from_column_vec(1, a_data.len(), a_data.clone()).unwrap();
        let b = Matrix::from_column_vec(1, b_data.len(), b_data.clone()).unwrap();
        let nfft = (a.len() + b.len() - 1).next_power_of_two();
        let exact =
            direct_convolution(&a_data, &b_data, 0, a.len() + b.len() - 1, &engine.cancel).unwrap();

        for (start, len) in [
            (0, exact.len()),
            (crop_start(b.len(), Shape::Same), a.len()),
            (crop_start(b.len(), Shape::Same) + 1, a.len() - 2),
            (crop_start(b.len(), Shape::Valid), a.len() + 1 - b.len()),
            (1, exact.len() - 2),
        ] {
            let got = fft_convolution(&engine, &a, &b, start, len, nfft)
                .unwrap()
                .expect("half-length FFT should run");
            assert_eq!(got.len(), len);
            for (g, &w) in got.iter().zip(&exact[start..start + len]) {
                assert!(
                    (g - w).abs() <= 1e-10 * w.abs().max(1.),
                    "start={start} len={len}: got {g} vs {w}"
                );
            }
        }

        // Auto-convolution (aliased input slice) matches distinct copy.
        let auto_nfft = (2 * a.len() - 1).next_power_of_two();
        let auto = fft_convolution(&engine, &a, &a, 0, 2 * a.len() - 1, auto_nfft)
            .unwrap()
            .expect("auto half-length FFT should run");
        let a_copy = Matrix::from_column_vec(1, a_data.len(), a_data).unwrap();
        let distinct = fft_convolution(&engine, &a, &a_copy, 0, 2 * a.len() - 1, auto_nfft)
            .unwrap()
            .expect("distinct half-length FFT should run");
        for (g, w) in auto.iter().zip(&distinct) {
            assert!((g - w).abs() <= 1e-11 * w.abs().max(1.), "{g} vs {w}");
        }

        // Tight evaluation budget falls back cleanly to None without error.
        engine.evaluated_elements = super::super::BUDGET - 64;
        assert!(
            fft_convolution(&engine, &a, &b, 0, exact.len(), nfft)
                .unwrap()
                .is_none()
        );
        engine.evaluated_elements = 0;

        // Cancellation propagates as Err rather than falling back.
        engine.cancel.store(true, Ordering::Relaxed);
        assert!(fft_convolution(&engine, &a, &b, 0, exact.len(), nfft).is_err());
    }
}
