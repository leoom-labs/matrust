//! Compact transient mask for indexing a real matrix by its own comparison.
use super::{CHUNK, Comparison, Matrix, PAR_ELEMENTS, Result, check};
use rayon::prelude::*;
use std::mem::MaybeUninit;
use std::sync::atomic::AtomicBool;
use wide::{CmpEq, CmpGe, CmpGt, CmpLe, CmpLt, f64x4};

const WORDS: usize = CHUNK / 64;

// One output word per 64 source values. The low bit always denotes the
// earliest sample, independent of machine byte order.
fn pack(source: &[f64], words: &mut [u64], test: impl Fn(f64x4) -> f64x4) {
    let pack8 = |[a, b, c, d, e, f, g, h]: [f64; 8]| {
        let lo = test(f64x4::new([a, b, c, d])).move_mask();
        let hi = test(f64x4::new([e, f, g, h])).move_mask();
        (lo | (hi << 4)) as u8
    };
    for (block, word) in source.chunks(64).zip(words) {
        let mut bytes = [0u8; 8];
        let (groups, tail) = block.as_chunks::<8>();
        for (&group, byte) in groups.iter().zip(&mut bytes) {
            *byte = pack8(group);
        }
        if !tail.is_empty() {
            let mut padded = [0.; 8];
            padded[..tail.len()].copy_from_slice(tail);
            bytes[groups.len()] = pack8(padded) & ((1 << tail.len()) - 1);
        }
        *word = u64::from_le_bytes(bytes);
    }
}

// One bit per lane. Map unordered inputs to true only for inequality.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,popcnt")]
fn compare_avx2(source: &[f64], words: &mut [u64], op: Comparison, value: f64) -> usize {
    use std::arch::x86_64::*;
    #[target_feature(enable = "avx2,popcnt")]
    fn pack_avx<const OP: i32>(source: &[f64], words: &mut [u64], value: f64) -> usize {
        let bound = _mm256_set1_pd(value);
        let encode = |block: &[f64; 64]| {
            let mut bits = 0u64;
            for (i, &[a, b, c, d]) in block.as_chunks::<4>().0.iter().enumerate() {
                let v = _mm256_setr_pd(a, b, c, d);
                let mask = _mm256_movemask_pd(_mm256_cmp_pd::<OP>(v, bound));
                bits |= (mask as u64) << (4 * i);
            }
            bits
        };
        let (full, tail) = source.as_chunks::<64>();
        let mut sum = 0;
        for (block, word) in full.iter().zip(words.iter_mut()) {
            *word = encode(block);
            sum += word.count_ones() as usize;
        }
        if !tail.is_empty() {
            let mut buf = [0.; 64];
            buf[..tail.len()].copy_from_slice(tail);
            let bits = encode(&buf) & ((1u64 << tail.len()) - 1);
            words[full.len()] = bits;
            sum += bits.count_ones() as usize;
        }
        sum
    }
    match op {
        Comparison::Less => pack_avx::<_CMP_LT_OQ>(source, words, value),
        Comparison::LessEqual => pack_avx::<_CMP_LE_OQ>(source, words, value),
        Comparison::Greater => pack_avx::<_CMP_GT_OQ>(source, words, value),
        Comparison::GreaterEqual => pack_avx::<_CMP_GE_OQ>(source, words, value),
        Comparison::Equal => pack_avx::<_CMP_EQ_OQ>(source, words, value),
        Comparison::NotEqual => pack_avx::<_CMP_NEQ_UQ>(source, words, value),
    }
}

/// Lane order for each four-bit mask: selected lanes first, in source order.
/// Every double is a pair of 32-bit lanes; unused slots repeat lane zero.
#[cfg(target_arch = "x86_64")]
const COMPRESS: [[i32; 8]; 16] = {
    let mut table = [[0; 8]; 16];
    let mut mask = 0;
    while mask < 16 {
        let (mut lane, mut next) = (0, 0);
        while lane < 4 {
            if (mask >> lane) & 1 == 1 {
                table[mask][next] = 2 * lane;
                table[mask][next + 1] = 2 * lane + 1;
                next += 2;
            }
            lane += 1;
        }
        mask += 1;
    }
    table
};

/// Pack the hits of one word without branching on the mask. Slots past the
/// last hit receive scratch values, which the next word overwrites.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,popcnt")]
fn compress_avx2(values: &[f64; 64], bits: u64, slots: &mut [MaybeUninit<f64>; 64]) {
    use std::arch::x86_64::*;
    let mut next = 0;
    for (i, lanes) in values.as_chunks::<4>().0.iter().enumerate() {
        let mask = (bits >> (4 * i)) as usize & 15;
        // SAFETY: `lanes` and the table row are 32 bytes each. Each earlier
        // group adds at most four hits, so next <= 4 * i <= 60 and the
        // four-slot store stays inside `slots`.
        unsafe {
            let order = _mm256_loadu_si256(COMPRESS[mask].as_ptr().cast());
            let group = _mm256_loadu_si256(lanes.as_ptr().cast());
            let packed = _mm256_permutevar8x32_epi32(group, order);
            _mm256_storeu_si256(slots.as_mut_ptr().add(next).cast(), packed);
        }
        next += mask.count_ones() as usize;
    }
}

fn gather(source: &[f64], words: &[u64], output: &mut [MaybeUninit<f64>]) {
    #[cfg(target_arch = "x86_64")]
    let avx = is_x86_feature_detected!("avx2") && is_x86_feature_detected!("popcnt");
    #[cfg(not(target_arch = "x86_64"))]
    let avx = false;
    // Sparse holes let us copy runs across word boundaries. On a 12th-gen
    // i7 this won through 8% holes against the bit loop, but only through
    // about 2% against the vector kernel on irregular masks.
    let cutoff = if avx { 48 } else { 12 };
    if (source.len() - output.len()) * cutoff < source.len() {
        let mut start = 0;
        let mut pos = 0;
        for (i, &bits) in words.iter().enumerate() {
            let mut holes = !bits;
            while holes != 0 {
                let end = i * 64 + holes.trailing_zeros() as usize;
                if end >= source.len() {
                    break;
                }
                let next = pos + (end - start);
                output[pos..next].write_copy_of_slice(&source[start..end]);
                start = end + 1;
                pos = next;
                holes &= holes - 1;
            }
        }
        output[pos..].write_copy_of_slice(&source[start..]);
        return;
    }
    let mut pos = 0;
    for (values, &bits) in source.chunks(64).zip(words) {
        if bits == 0 {
            continue;
        }
        let first = bits.trailing_zeros() as usize;
        let count = bits.count_ones() as usize;
        if first + count == 64 - bits.leading_zeros() as usize {
            output[pos..pos + count].write_copy_of_slice(&values[first..first + count]);
            pos += count;
        } else {
            // With few hits the bit loop is cheaper. Near the end of the
            // output fewer than 64 slots may remain for the wide stores.
            #[cfg(target_arch = "x86_64")]
            if avx
                && count >= 14
                && let Some(values) = values.first_chunk()
                && let Some(slots) = output[pos..].first_chunk_mut()
            {
                // SAFETY: both features were detected above.
                unsafe { compress_avx2(values, bits, slots) };
                pos += count;
                continue;
            }
            let mut remaining = bits;
            while remaining != 0 {
                output[pos].write(values[remaining.trailing_zeros() as usize]);
                pos += 1;
                remaining &= remaining - 1;
            }
        }
    }
    assert_eq!(pos, output.len());
}

/// Select in column-major order. The caller accounts for the logical
/// expression and checks the exact output size before it is allocated.
pub fn select_scalar(
    source: &Matrix,
    op: Comparison,
    value: f64,
    cancel: &AtomicBool,
    preflight: impl FnOnce(usize) -> Result<()>,
) -> Result<Matrix> {
    check(cancel)?;
    let n = source.len();
    let parallel = n >= PAR_ELEMENTS && rayon::current_num_threads() > 1;
    let mut words = vec![0u64; n.div_ceil(64)];
    let mut counts = vec![0usize; n.div_ceil(CHUNK)];
    let bound = f64x4::splat(value);
    #[cfg(target_arch = "x86_64")]
    let avx = is_x86_feature_detected!("avx2") && is_x86_feature_detected!("popcnt");
    let compare = |((input, bits), count): ((&[f64], &mut [u64]), &mut usize)| -> Result<()> {
        check(cancel)?;
        #[cfg(target_arch = "x86_64")]
        if avx {
            // SAFETY: both features were detected before scheduling.
            *count = unsafe { compare_avx2(input, bits, op, value) };
            return Ok(());
        }
        match op {
            Comparison::Less => pack(input, bits, |v| v.cmp_lt(bound)),
            Comparison::LessEqual => pack(input, bits, |v| v.cmp_le(bound)),
            Comparison::Greater => pack(input, bits, |v| v.cmp_gt(bound)),
            Comparison::GreaterEqual => pack(input, bits, |v| v.cmp_ge(bound)),
            Comparison::Equal => pack(input, bits, |v| v.cmp_eq(bound)),
            // Invert equality so unordered values match ~= on every target.
            Comparison::NotEqual => pack(input, bits, |v| !v.cmp_eq(bound)),
        }
        *count = bits.iter().map(|v| v.count_ones() as usize).sum();
        Ok(())
    };
    if parallel {
        source
            .data()
            .par_chunks(CHUNK)
            .zip(words.par_chunks_mut(WORDS))
            .zip(counts.par_iter_mut())
            .try_for_each(compare)?;
    } else {
        source
            .data()
            .chunks(CHUNK)
            .zip(words.chunks_mut(WORDS))
            .zip(counts.iter_mut())
            .try_for_each(compare)?;
    }
    let count = counts.iter().sum::<usize>();
    let (rows, cols) = if source.rows() == 1 {
        (1, count)
    } else {
        (count, 1)
    };
    Matrix::checked_len(rows, cols)?;
    preflight(count)?;
    check(cancel)?;
    if count == n {
        return source.reshape(rows, cols);
    }
    if count == 0 {
        return Matrix::from_column_vec(rows, cols, Vec::new());
    }

    // Locate the ends in the first/last nonempty chunk only.
    let edge = |last: bool| {
        let block = if last {
            counts.iter().rposition(|&c| c != 0)
        } else {
            counts.iter().position(|&c| c != 0)
        }
        .unwrap();
        let slice = &words[block * WORDS..words.len().min((block + 1) * WORDS)];
        let w = if last {
            slice.iter().rposition(|&v| v != 0)
        } else {
            slice.iter().position(|&v| v != 0)
        }
        .unwrap();
        let bit = if last {
            63 - slice[w].leading_zeros()
        } else {
            slice[w].trailing_zeros()
        };
        block * CHUNK + w * 64 + bit as usize
    };
    let first = edge(false);
    if edge(true) + 1 - first == count {
        let mut values = Vec::with_capacity(count);
        for part in source.data()[first..first + count].chunks(CHUNK) {
            check(cancel)?;
            values.extend_from_slice(part);
        }
        let mut result = Matrix::from_column_vec(rows, cols, values)?;
        result.inherit_coordinate_slice(source, first);
        return Ok(result);
    }

    // Disjoint output slices let each worker initialize its own hits. A
    // serial zero-fill here would touch the entire result before any copy.
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| "Cannot allocate selected values")?;
    let mut rest = &mut values.spare_capacity_mut()[..count];
    let chunks = counts.into_iter().map(|len| {
        let (out, tail) = std::mem::take(&mut rest).split_at_mut(len);
        rest = tail;
        out
    });
    let fill = |((input, bits), out): (_, &mut [MaybeUninit<f64>])| -> Result<()> {
        check(cancel)?;
        if !out.is_empty() {
            gather(input, bits, out);
        }
        Ok(())
    };
    if parallel {
        let chunks: Vec<_> = chunks.collect();
        source
            .data()
            .par_chunks(CHUNK)
            .zip_eq(words.par_chunks(WORDS))
            .zip_eq(chunks)
            .try_for_each(fill)?;
    } else {
        let pairs = source.data().chunks(CHUNK).zip(words.chunks(WORDS));
        assert_eq!(pairs.len(), chunks.len());
        pairs.zip(chunks).try_for_each(fill)?;
    }
    assert!(rest.is_empty());
    check(cancel)?;
    // SAFETY: the disjoint slices cover exactly count slots and are all
    // processed on success. gather writes sequentially, checking the final
    // length by assertion or by the length of its last slice copy. Errors,
    // panics and cancellation leave the vector length zero.
    unsafe { values.set_len(count) };
    Matrix::from_column_vec(rows, cols, values)
}
