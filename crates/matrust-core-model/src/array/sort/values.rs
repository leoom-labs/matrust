//! Values-only sorting of contiguous double lanes.
//!
//! Without an index output only two things reveal a stable order: the bits of
//! NaNs and the signs of zeros. The kernel therefore sorts order-preserving
//! integer keys and afterwards refills those two groups in input order.
use super::{MissingPlacement, Phase, RUN, SortOrder, allocate, check, progress};
use crate::Result;
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

/// Elements per sorted run, about 1 ms of work between cancellation checks.
const KEY_RUN: usize = 4 * RUN;
/// Merge output per task. It divides every merge block (`2 * width`).
const SEGMENT: usize = 2 * RUN;
/// Measured on an i7-12700KF: 8 and 20 workers win from 100,000 elements.
const PAR_VALUES: usize = 128 * 1024;
const SIGN: u64 = 1 << 63;

/// Keys live in `f64` storage so that the output doubles as a sort buffer; they
/// are only ever compared as integers.
#[derive(Clone, Copy)]
struct Codec {
    /// All ones for a descending sort.
    flip: u64,
    /// Beyond the key of either infinity, so it is unique to NaN.
    nan: u64,
}

impl Codec {
    fn encode(self, value: f64) -> f64 {
        let bits = value.to_bits();
        let ordered = if bits & SIGN == 0 { bits | SIGN } else { !bits };
        f64::from_bits(if value.is_nan() {
            self.nan
        } else {
            ordered ^ self.flip
        })
    }
    fn decode(self, key: f64) -> f64 {
        let ordered = key.to_bits() ^ self.flip;
        f64::from_bits(if ordered & SIGN == 0 {
            !ordered
        } else {
            ordered ^ SIGN
        })
    }
}

/// How many of the first `count` merged keys come from `left`.
fn split(left: &[f64], right: &[f64], count: usize) -> usize {
    let mut low = count.saturating_sub(right.len());
    let mut high = count.min(left.len());
    while low < high {
        let middle = low + (high - low) / 2;
        if left[middle].to_bits() <= right[count - middle - 1].to_bits() {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low
}

fn merge(left: &[f64], right: &[f64], output: &mut [f64]) {
    let (mut l, mut r, mut at) = (0, 0, 0);
    while l < left.len() && r < right.len() {
        let (a, b) = (left[l], right[r]);
        let take = a.to_bits() <= b.to_bits();
        output[at] = if take { a } else { b };
        l += usize::from(take);
        r += usize::from(!take);
        at += 1;
    }
    let rest = left.len() - l;
    output[at..at + rest].copy_from_slice(&left[l..]);
    output[at + rest..].copy_from_slice(&right[r..]);
}

/// Choose a monotone partition. Sampling only predicts balance. An exact
/// histogram checks bucket sizes before any write to the destination.
fn bucket_map<const BUCKETS: usize>(
    input: &[f64],
    codec: Codec,
) -> Option<impl Fn(f64) -> usize + use<BUCKETS>> {
    // Serial crossover measured at 131,072 elements on an i7-12700KF.
    // Beyond BUCKETS * KEY_RUN at least one bucket must exceed the run limit.
    if !(4 * KEY_RUN..=BUCKETS * KEY_RUN).contains(&input.len()) {
        return None;
    }

    let (mut low, mut high) = (input[0], input[0]);
    let (mut up, mut down) = (0, 0);

    let stride = input.len() / 1024;
    for pair in input.windows(2).step_by(stride) {
        let (prev, v) = (pair[0], pair[1]);
        low = low.min(v);
        high = high.max(v);
        up += usize::from(v > prev);
        down += usize::from(v < prev);
    }
    let scale = BUCKETS as f64 / (high - low);
    if up.min(down) < 3 || !scale.is_finite() || scale <= 0.0 {
        return None;
    }

    // Sampling only affects balance. Saturating casts put outliers (including
    // infinities) in the end buckets. Reverse bucket order for descending keys.
    let reverse = codec.flip as usize & (BUCKETS - 1);
    let bucket = move |v: f64| (((v - low) * scale) as u32 as usize).min(BUCKETS - 1) ^ reverse;
    let mut offsets = [0usize; BUCKETS];
    // Reject likely overloads cheaply, then enforce the exact bound below.
    for &v in input.iter().step_by(stride) {
        offsets[bucket(v)] += 1;
    }
    if offsets.iter().any(|&n| n * stride > KEY_RUN) {
        return None;
    }
    Some(bucket)
}

/// Histogram rows are private to each input piece. Split the destination
/// first by bucket and then by piece, so every scatter cursor is an exclusive
/// slice. For 32 pieces the tables use 96 KiB on a 64-bit host.
fn parallel_buckets(
    input: &[f64],
    output: &mut [f64],
    codec: Codec,
    cancel: &AtomicBool,
) -> Result<bool> {
    const N: usize = 128;
    // Below 256K the extra coordination did not consistently beat merging.
    if input.len() < 8 * KEY_RUN {
        return Ok(false);
    }
    check(cancel)?;
    let Some(bucket) = bucket_map::<N>(input, codec) else {
        return Ok(false);
    };
    let tasks = rayon::current_num_threads()
        .min(32)
        .min(input.len() / KEY_RUN);
    let width = input.len().div_ceil(tasks);
    let pieces = input.len().div_ceil(width);
    let mut counts = vec![[0usize; N]; pieces];
    counts
        .par_iter_mut()
        .zip(input.par_chunks(width))
        .try_for_each(|(bins, src)| -> Result<()> {
            for chunk in src.chunks(RUN) {
                check(cancel)?;
                for &v in chunk {
                    if v.is_nan() {
                        // Reject the plan at the size check below. The merge path
                        // handles ordered placement and restores the original NaN bits.
                        bins[0] = KEY_RUN + 1;
                        return Ok(());
                    }
                    bins[bucket(v)] += 1;
                }
            }
            Ok(())
        })?;
    let mut totals = [0usize; N];
    for bins in &counts {
        for (sum, k) in totals.iter_mut().zip(bins) {
            *sum += k;
            if *sum > KEY_RUN {
                return Ok(false);
            }
        }
    }
    let mut targets: Vec<[&mut [f64]; N]> = Vec::with_capacity(pieces);
    targets.resize_with(pieces, || std::array::from_fn(|_| &mut [][..]));
    let mut rest = &mut *output;
    for (b, _) in totals.iter().enumerate() {
        for (bins, target) in counts.iter().zip(&mut targets) {
            (target[b], rest) = rest.split_at_mut(bins[b]);
        }
    }
    targets
        .into_par_iter()
        .zip(input.par_chunks(width))
        .try_for_each(|(mut cursors, src)| -> Result<()> {
            for chunk in src.chunks(RUN) {
                check(cancel)?;
                for &v in chunk {
                    let cursor = &mut cursors[bucket(v)];
                    let (head, tail) = std::mem::take(cursor)
                        .split_first_mut()
                        .expect("one destination per counted value");
                    *head = codec.encode(v);
                    *cursor = tail;
                }
            }
            Ok(())
        })?;
    let mut work = Vec::with_capacity(N);
    let mut rest = output;
    for count in totals {
        let (chunk, tail) = rest.split_at_mut(count);
        rest = tail;
        work.push(chunk);
    }
    work.into_par_iter().try_for_each(|chunk| -> Result<()> {
        chunk.sort_unstable_by_key(|key| key.to_bits());
        progress(Phase::Run, cancel)?;
        // Both signs of zero map to the same bucket. Only that bucket can
        // need a pass over the input to restore the original order of ties.
        finish_keys(input, chunk, codec, false, cancel)
    })?;
    Ok(true)
}

fn distribute(
    input: &[f64],
    output: &mut [f64],
    codec: Codec,
    cancel: &AtomicBool,
) -> Result<bool> {
    check(cancel)?;
    const BUCKETS: usize = 512;
    let Some(bucket) = bucket_map::<BUCKETS>(input, codec) else {
        return Ok(false);
    };
    let mut offsets = [0usize; BUCKETS];
    for chunk in input.chunks(RUN) {
        check(cancel)?;
        for &v in chunk {
            let count = &mut offsets[bucket(v)];
            *count += 1;
            if v.is_nan() || *count > KEY_RUN {
                return Ok(false);
            }
        }
    }
    let mut start = 0;
    for offset in &mut offsets {
        let count = *offset;
        *offset = start;
        start += count;
    }
    for chunk in input.chunks(RUN) {
        check(cancel)?;
        for &v in chunk {
            let slot = &mut offsets[bucket(v)];
            output[*slot] = codec.encode(v);
            *slot += 1;
        }
    }
    // After scattering, each cursor points one past its bucket.
    start = 0;
    for end in offsets {
        output[start..end].sort_unstable_by_key(|key| key.to_bits());
        progress(Phase::Run, cancel)?;
        start = end;
    }
    Ok(true)
}

fn sort_lane(
    input: &[f64],
    output: &mut [f64],
    codec: Codec,
    parallel: bool,
    cancel: &AtomicBool,
) -> Result<()> {
    let len = input.len();
    let mut passes = 0;
    while KEY_RUN << passes < len {
        passes += 1;
    }
    let run = |(keys, values): (&mut [f64], &[f64])| -> Result<()> {
        check(cancel)?;
        for (key, &value) in keys.iter_mut().zip(values) {
            *key = codec.encode(value);
        }
        keys.sort_unstable_by_key(|key| key.to_bits());
        progress(Phase::Run, cancel)
    };
    if parallel && parallel_buckets(input, output, codec, cancel)? {
        return progress(Phase::Lane, cancel);
    }
    if parallel || !distribute(input, output, codec, cancel)? {
        // Allocate scratch only for lanes that need a merge pass.
        let mut scratch = if passes == 0 {
            Vec::new()
        } else {
            allocate::<f64>(len, cancel)?
        };
        // Start in the buffer that leaves the last pass in `output`.
        let (mut to, mut from) = if passes % 2 == 0 {
            (&mut *output, &mut *scratch)
        } else {
            (&mut *scratch, &mut *output)
        };
        if parallel {
            to.par_chunks_mut(KEY_RUN)
                .zip(input.par_chunks(KEY_RUN))
                .try_for_each(run)?;
        } else {
            to.chunks_mut(KEY_RUN)
                .zip(input.chunks(KEY_RUN))
                .try_for_each(run)?;
        }
        for pass in 0..passes {
            std::mem::swap(&mut to, &mut from);
            let width = KEY_RUN << pass;
            let source = &*from;
            let segment = |(index, output): (usize, &mut [f64])| -> Result<()> {
                check(cancel)?;
                let first = index * SEGMENT;
                let start = first - first % (2 * width);
                let end = (start + 2 * width).min(len);
                let middle = (start + width).min(end);
                let (left, right) = (&source[start..middle], &source[middle..end]);
                let (a, b) = (first - start, first - start + output.len());
                let (l0, l1) = (split(left, right, a), split(left, right, b));
                merge(&left[l0..l1], &right[a - l0..b - l1], output);
                progress(Phase::Merge, cancel)
            };
            if parallel {
                to.par_chunks_mut(SEGMENT)
                    .enumerate()
                    .try_for_each(segment)?;
            } else {
                to.chunks_mut(SEGMENT).enumerate().try_for_each(segment)?;
            }
        }
    }
    finish_keys(input, output, codec, parallel, cancel)?;
    progress(Phase::Lane, cancel)
}
/// Decode one sorted slice of keys. When the slice has mixed zero signs
/// or contains NaNs it must contain the entire corresponding tie group.
fn finish_keys(
    input: &[f64],
    output: &mut [f64],
    codec: Codec,
    parallel: bool,
    cancel: &AtomicBool,
) -> Result<()> {
    let len = output.len();
    // Zero keys are adjacent and straddle the sign bit in both directions.
    let below = |limit: u64| output.partition_point(|key| key.to_bits() < limit);
    let (mut zero, signs, zeros) = (below(SIGN - 1), below(SIGN), below(SIGN + 1));
    let mixed_zeros = zero < signs && signs < zeros;
    let (mut nan, nans) = if codec.nan == 0 {
        (0, below(1))
    } else {
        (below(u64::MAX), len)
    };
    let decode = |keys: &mut [f64]| -> Result<()> {
        check(cancel)?;
        for key in keys {
            *key = codec.decode(*key);
        }
        Ok(())
    };
    if parallel {
        output.par_chunks_mut(RUN).try_for_each(decode)?;
    } else {
        output.chunks_mut(RUN).try_for_each(decode)?;
    }
    if mixed_zeros || nan < nans {
        for values in input.chunks(RUN) {
            check(cancel)?;
            for &value in values {
                if value.is_nan() {
                    output[nan] = value;
                    nan += 1;
                } else if value == 0. {
                    output[zero] = value;
                    zero += 1;
                }
            }
        }
    }
    Ok(())
}

/// Sort each contiguous lane of `lane_len` (at least one) values.
pub(super) fn sort_values(
    input: &[f64],
    lane_len: usize,
    order: SortOrder,
    missing: MissingPlacement,
    cancel: &AtomicBool,
) -> Result<Vec<f64>> {
    let descend = order == SortOrder::Descend;
    let first =
        missing == MissingPlacement::First || (missing == MissingPlacement::Auto && descend);
    let codec = Codec {
        flip: if descend { u64::MAX } else { 0 },
        nan: if first { 0 } else { u64::MAX },
    };
    let mut output = allocate::<f64>(input.len(), cancel)?;
    let threads = rayon::current_num_threads() > 1;
    let inner = threads && lane_len >= PAR_VALUES;
    let outer = threads && input.len() >= PAR_VALUES && lane_len < input.len();
    let lane =
        |(output, input): (&mut [f64], &[f64])| sort_lane(input, output, codec, inner, cancel);
    if outer {
        output
            .par_chunks_mut(lane_len)
            .zip(input.par_chunks(lane_len))
            .try_for_each(lane)?;
    } else {
        output
            .chunks_mut(lane_len)
            .zip(input.chunks(lane_len))
            .try_for_each(lane)?;
    }
    check(cancel)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::super::compare;
    use super::*;

    #[test]
    fn serial_buckets_preserve_tie_bits_and_fall_back_for_nans() {
        let cancel = AtomicBool::new(false);
        let mut input: Vec<_> = (0..4 * KEY_RUN + 3)
            .map(|i| ((i * 1031) % 8191) as f64 - 4095.)
            .collect();
        input[1..7].copy_from_slice(&[
            0.,
            -0.,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            -f64::MAX,
        ]);
        let mut output = vec![0.; input.len()];
        for has_nan in [false, true] {
            if has_nan {
                input[7] = f64::from_bits(0xfff8_0000_0000_1234);
                input[8] = f64::NAN;
            }
            for (order, flip) in [(SortOrder::Ascend, 0), (SortOrder::Descend, u64::MAX)] {
                let codec = Codec { flip, nan: !flip };
                assert_eq!(
                    distribute(&input, &mut output, codec, &cancel).unwrap(),
                    !has_nan
                );
                sort_lane(&input, &mut output, codec, false, &cancel).unwrap();
                let mut expected = input.clone();
                expected.sort_by(|&a, &b| compare(a, b, order, MissingPlacement::Auto));
                assert!(
                    output
                        .iter()
                        .zip(expected)
                        .all(|(a, b)| a.to_bits() == b.to_bits())
                );
            }
        }
    }

    #[test]
    fn parallel_buckets_preserve_ties_and_decline_before_scatter() {
        let cancel = AtomicBool::new(false);
        let mut input: Vec<_> = (0..8 * KEY_RUN + 7)
            .map(|i| ((i * 7919) % 100003) as f64 - 50000.)
            .collect();
        input[1..7].copy_from_slice(&[
            0.,
            -0.,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
            -f64::MAX,
        ]);
        input[KEY_RUN + 1] = -0.;
        input[2 * KEY_RUN + 3] = 0.;
        let mut output = vec![1.; input.len()];
        for (order, flip) in [(SortOrder::Ascend, 0), (SortOrder::Descend, u64::MAX)] {
            let codec = Codec { flip, nan: !flip };
            let mut expected = input.clone();
            expected.sort_by(|&a, &b| compare(a, b, order, MissingPlacement::Auto));
            assert!(parallel_buckets(&input, &mut output, codec, &cancel).unwrap());
            assert!(
                output
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| a.to_bits() == b.to_bits())
            );
        }
        let codec = Codec {
            flip: 0,
            nan: u64::MAX,
        };
        input[17] = f64::from_bits(0x7ff8_0000_0000_1234);
        output.fill(1.);
        assert!(!parallel_buckets(&input, &mut output, codec, &cancel).unwrap());
        assert!(output.iter().all(|&v| v == 1.));
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(parallel_buckets(&input, &mut output, codec, &cancel).is_err());
    }
    #[test]
    fn serial_buckets_reject_unsampled_skew_before_scattering() {
        let cancel = AtomicBool::new(false);
        let mut input = vec![0.; 4 * KEY_RUN];
        for (i, pair) in input.chunks_mut(128).enumerate() {
            pair[0] = (i % 512) as f64;
            pair[1] = if i % 2 == 0 { 0. } else { 512. };
        }
        let mut output = vec![1.; input.len()];
        let codec = Codec {
            flip: 0,
            nan: u64::MAX,
        };
        assert!(!distribute(&input, &mut output, codec, &cancel).unwrap());
        assert!(output.iter().all(|&v| v == 1.));
    }
}
