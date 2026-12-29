use super::{Filter, MAX_WORK, check_cancel};
use crate::{Matrix, Result};
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

#[derive(Default)]
pub struct FilterOptions<'a> {
    pub initial: Option<&'a Matrix>,
    /// MATLAB dimensions 1 (columns) and 2 (rows). None selects the first
    /// nonsingleton dimension, including zero-length dimensions.
    pub dimension: Option<usize>,
    pub final_state: bool,
}

pub fn filter_with_state(
    b: &[f64],
    a: &[f64],
    x: &Matrix,
    initial: Option<&Matrix>,
    dimension: Option<usize>,
    cancel: &AtomicBool,
) -> Result<(Matrix, Matrix)> {
    let (y, zf) = filter_with_options(
        b,
        a,
        x,
        FilterOptions {
            initial,
            dimension,
            final_state: true,
        },
        cancel,
    )?;
    Ok((y, zf.expect("final state requested")))
}

/// Direct-form II transposed filtering with shared normalized coefficients.
/// Independent channels parallelize above the measured work threshold. When
/// the caller only needs y, no final-state matrix is allocated.
pub fn filter_with_options(
    b: &[f64],
    a: &[f64],
    x: &Matrix,
    options: FilterOptions<'_>,
    cancel: &AtomicBool,
) -> Result<(Matrix, Option<Matrix>)> {
    let prototype = Filter::new(b, a)?;
    let order = prototype.state.len();
    let dimension = options
        .dimension
        .unwrap_or(if x.rows() == 1 { 2 } else { 1 });
    if !(1..=2).contains(&dimension) {
        return Err(
            "filter dimension must be 1 or 2 for the current two-dimensional engine".into(),
        );
    }
    let (samples, channels) = if dimension == 1 {
        (x.rows(), x.cols())
    } else {
        (x.cols(), x.rows())
    };
    let work = x.len().saturating_mul(order + 1);
    if work > MAX_WORK {
        return Err("Filter operation exceeds work limit; process shorter chunks".into());
    }
    let initial = options.initial.filter(|z| !z.is_empty());
    let shared = initial.is_some_and(|z| z.len() == order && (z.rows() == 1 || z.cols() == 1));
    if let Some(z) = initial
        && !shared
        && (z.rows() != order || z.cols() != channels)
    {
        return Err(format!(
            "Initial filter state must be a vector of length {order}, or a {order}-by-{channels} matrix"
        ));
    }
    // Validate before allocating. Empty input with many channels can still have
    // a large final-state result, despite requiring no sample calculations.
    check_cancel(cancel)?;
    let mut final_state = if options.final_state {
        Some(vec![0.; Matrix::checked_len(order, channels)?])
    } else {
        None
    };
    let initialize = |filter: &mut Filter, channel: usize| {
        if let Some(z) = initial {
            let start = if shared { 0 } else { channel * order };
            filter
                .state
                .copy_from_slice(&z.data()[start..start + order]);
        } else {
            filter.reset();
        }
    };
    if samples == 0 || channels == 0 {
        if let Some(states) = &mut final_state
            && order > 0
        {
            let mut filter = prototype.clone();
            for (channel, state) in states.chunks_mut(order).enumerate() {
                if channel % 1024 == 0 {
                    check_cancel(cancel)?;
                }
                initialize(&mut filter, channel);
                state.copy_from_slice(filter.state());
            }
        }
        return Ok((
            x.clone(),
            final_state
                .map(|z| Matrix::from_column_vec(order, channels, z))
                .transpose()?,
        ));
    }
    if order == 0 {
        let gain = prototype.b[0];
        let output = x.map(|value| gain * value + 0.);
        check_cancel(cancel)?;
        return Ok((
            output,
            final_state
                .map(|z| Matrix::from_column_vec(0, channels, z))
                .transpose()?,
        ));
    }
    // Gather row channels contiguously once. This retains the same optimized
    // sample kernels and permits safe parallel output writes without locks.
    let transposed = dimension == 2 && x.rows() > 1 && x.cols() > 1;
    let working = if transposed {
        Some(x.transpose())
    } else {
        None
    };
    let source = working.as_ref().map_or_else(|| x.data(), Matrix::data);
    let workers = rayon::current_num_threads();
    let data = if workers == 1
        && channels >= 4
        && work >= 1_000_000
        && samples >= 1024
        && prototype.feedback
        && order <= 8
    {
        // Interleave independent recurrences on a single worker. The
        // remaining one to three channels use the ordinary serial kernel.
        let mut data = vec![0.; x.len()];
        let mut filter = prototype.clone();
        for channel in (0..channels).step_by(4) {
            let count = (channels - channel).min(4);
            let range = channel * samples..(channel + count) * samples;
            let input = &source[range.clone()];
            let output = &mut data[range];
            if count == 4 {
                let initial = initial.map(|z| {
                    if shared {
                        z.data()
                    } else {
                        &z.data()[channel * order..(channel + 4) * order]
                    }
                });
                let states = final_state
                    .as_mut()
                    .map(|z| &mut z[channel * order..(channel + 4) * order]);
                macro_rules! run {
                    ($n:literal) => {
                        four_channels::<$n>(&prototype, input, output, initial, states, cancel)
                    };
                }
                match order {
                    1 => run!(1),
                    2 => run!(2),
                    3 => run!(3),
                    4 => run!(4),
                    5 => run!(5),
                    6 => run!(6),
                    7 => run!(7),
                    8 => run!(8),
                    _ => unreachable!(),
                }?;
            } else {
                for (i, (src, dst)) in input
                    .chunks(samples)
                    .zip(output.chunks_mut(samples))
                    .enumerate()
                {
                    let c = channel + i;
                    initialize(&mut filter, c);
                    filter.process_into(src, dst, cancel)?;
                    if let Some(states) = &mut final_state {
                        states[c * order..(c + 1) * order].copy_from_slice(filter.state());
                    }
                }
            }
        }
        data
    } else if workers > 1 && channels > 1 && work >= 1_000_000 {
        let mut data = vec![0.; x.len()];
        let process = |filter: &mut Filter,
                       channel: usize,
                       input: &[f64],
                       output: &mut [f64],
                       state: Option<&mut [f64]>|
         -> Result<()> {
            initialize(filter, channel);
            filter.process_into(input, output, cancel)?;
            if let Some(state) = state {
                state.copy_from_slice(filter.state());
            }
            Ok(())
        };
        if let Some(states) = &mut final_state
            && order > 0
        {
            source
                .par_chunks(samples)
                .zip(data.par_chunks_mut(samples))
                .zip(states.par_chunks_mut(order))
                .enumerate()
                .try_for_each_init(
                    || prototype.clone(),
                    |filter, (channel, ((input, output), state))| {
                        process(filter, channel, input, output, Some(state))
                    },
                )?;
        } else {
            source
                .par_chunks(samples)
                .zip(data.par_chunks_mut(samples))
                .enumerate()
                .try_for_each_init(
                    || prototype.clone(),
                    |filter, (channel, (input, output))| {
                        process(filter, channel, input, output, None)
                    },
                )?;
        }
        data
    } else {
        // Stream directly into reserved output storage without an upfront
        // copy or zero-fill, reusing one filter state across serial channels.
        let mut data = Vec::with_capacity(x.len());
        let mut filter = prototype.clone();
        for (channel, values) in source.chunks(samples).enumerate() {
            initialize(&mut filter, channel);
            filter.process_into_vec(values, &mut data, cancel)?;
            if let Some(states) = &mut final_state {
                states[channel * order..(channel + 1) * order].copy_from_slice(filter.state());
            }
        }
        data
    };
    drop(working);
    let output = if transposed {
        Matrix::from_column_vec(x.cols(), x.rows(), data)?.transpose()
    } else {
        Matrix::from_column_vec(x.rows(), x.cols(), data)?
    };
    check_cancel(cancel)?;
    Ok((
        output,
        final_state
            .map(|z| Matrix::from_column_vec(order, channels, z))
            .transpose()?,
    ))
}

/// Four channels in column-major storage, with each delay held across
/// channels. Each lane follows Filter::sample's operation order.
fn four_channels<const N: usize>(
    filter: &Filter,
    input: &[f64],
    output: &mut [f64],
    initial: Option<&[f64]>,
    final_state: Option<&mut [f64]>,
    cancel: &AtomicBool,
) -> Result<()> {
    let n = input.len() / 4;
    let b0 = filter.b[0];
    let a: [f64; N] = std::array::from_fn(|j| filter.a[j + 1]);
    let b: [f64; N] = std::array::from_fn(|j| filter.b[j + 1]);
    let mut z = [[0.; 4]; N];
    if let Some(values) = initial {
        let stride = if values.len() == N { 0 } else { N };
        for (j, delay) in z.iter_mut().enumerate() {
            *delay = std::array::from_fn(|c| values[c * stride + j]);
        }
    }
    for start in (0..n).step_by(256) {
        check_cancel(cancel)?;
        for i in start..(start + 256).min(n) {
            let x: [f64; 4] = std::array::from_fn(|c| input[c * n + i]);
            let y: [f64; 4] = std::array::from_fn(|c| b0 * x[c] + z[0][c]);
            for j in 0..N - 1 {
                z[j] = std::array::from_fn(|c| z[j + 1][c] + b[j] * x[c] - a[j] * y[c]);
            }
            z[N - 1] = std::array::from_fn(|c| b[N - 1] * x[c] - a[N - 1] * y[c]);
            for c in 0..4 {
                output[c * n + i] = y[c];
            }
        }
    }
    if let Some(states) = final_state {
        for (j, delay) in z.iter().enumerate() {
            for c in 0..4 {
                states[c * N + j] = delay[c];
            }
        }
    }
    Ok(())
}
