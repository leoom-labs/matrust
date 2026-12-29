use super::{Filter, check_cancel};
use crate::Result;
use std::sync::atomic::AtomicBool;

const CHUNK: usize = 1024;

// Streaming, parallel channel and serial channel outputs, respectively.
// Select the output strategy outside the per-sample recurrence.
enum Samples<'a> {
    InPlace(&'a mut [f64]),
    Into(&'a [f64], &'a mut [f64]),
    Append(&'a [f64], &'a mut Vec<f64>),
}

impl Samples<'_> {
    #[inline(always)]
    fn map(self, cancel: &AtomicBool, mut sample: impl FnMut(f64) -> f64) -> Result<()> {
        match self {
            Self::InPlace(data) => {
                for chunk in data.chunks_mut(CHUNK) {
                    check_cancel(cancel)?;
                    for slot in chunk {
                        *slot = sample(*slot);
                    }
                }
            }
            Self::Into(src, dst) => {
                for (input, output) in src.chunks(CHUNK).zip(dst.chunks_mut(CHUNK)) {
                    check_cancel(cancel)?;
                    for (&x, slot) in input.iter().zip(output) {
                        *slot = sample(x);
                    }
                }
            }
            Self::Append(src, dst) => {
                for chunk in src.chunks(CHUNK) {
                    check_cancel(cancel)?;
                    dst.extend(chunk.iter().copied().map(&mut sample));
                }
            }
        }
        Ok(())
    }
}

impl Filter {
    pub(super) fn process_dispatch_inplace(
        &mut self,
        data: &mut [f64],
        cancel: &AtomicBool,
    ) -> Result<()> {
        self.process_samples(Samples::InPlace(data), cancel)
    }

    pub(super) fn process_into(
        &mut self,
        src: &[f64],
        dst: &mut [f64],
        cancel: &AtomicBool,
    ) -> Result<()> {
        debug_assert_eq!(src.len(), dst.len());
        self.process_samples(Samples::Into(src, dst), cancel)
    }

    pub(super) fn process_into_vec(
        &mut self,
        src: &[f64],
        dst: &mut Vec<f64>,
        cancel: &AtomicBool,
    ) -> Result<()> {
        self.process_samples(Samples::Append(src, dst), cancel)
    }

    fn process_samples(&mut self, data: Samples<'_>, cancel: &AtomicBool) -> Result<()> {
        let order = self.state.len();
        if order == 0 {
            let gain = self.b[0];
            return data.map(cancel, |x| gain * x + 0.);
        }
        if !self.feedback {
            // Use the ordinary recurrence for short streams and for orders
            // where rebuilding delays each block would dominate the work.
            let len = match &data {
                Samples::InPlace(d) => d.len(),
                Samples::Into(d, _) | Samples::Append(d, _) => d.len(),
            };
            let short_in_place = order <= 2 && matches!(data, Samples::InPlace(_));
            if !short_in_place && order <= 64 && len >= 64.max(4 * order) {
                return self.fir_blocks(data, cancel);
            }
            return match order {
                1 => self.recurrence::<1, false>(data, cancel),
                2 => self.recurrence::<2, false>(data, cancel),
                _ => data.map(cancel, |x| self.sample(x)),
            };
        }
        match order {
            1 => self.recurrence::<1, true>(data, cancel),
            2 => self.recurrence::<2, true>(data, cancel),
            3 => self.recurrence::<3, true>(data, cancel),
            4 => self.recurrence::<4, true>(data, cancel),
            5 => self.recurrence::<5, true>(data, cancel),
            6 => self.recurrence::<6, true>(data, cancel),
            7 => self.recurrence::<7, true>(data, cancel),
            8 => self.recurrence::<8, true>(data, cancel),
            _ => {
                let b0 = self.b[0];
                let b = &self.b[1..=order];
                let a = &self.a[1..=order];
                let z = &mut self.state[..order];
                data.map(cancel, |x| {
                    let y = b0 * x + z[0];
                    for j in 0..order - 1 {
                        z[j] = z[j + 1] + b[j] * x - a[j] * y;
                    }
                    z[order - 1] = b[order - 1] * x - a[order - 1] * y;
                    y
                })
            }
        }
    }

    fn recurrence<const N: usize, const FEEDBACK: bool>(
        &mut self,
        data: Samples<'_>,
        cancel: &AtomicBool,
    ) -> Result<()> {
        let b0 = self.b[0];
        let b: [f64; N] = std::array::from_fn(|j| self.b[j + 1]);
        let a: [f64; N] = std::array::from_fn(|j| self.a[j + 1]);
        let mut z: [f64; N] = std::array::from_fn(|j| self.state[j]);
        let result = data.map(cancel, |x| {
            let y = b0 * x + z[0];
            for j in 0..N - 1 {
                z[j] = z[j + 1] + b[j] * x;
                if FEEDBACK {
                    z[j] -= a[j] * y;
                }
            }
            z[N - 1] = b[N - 1] * x;
            if FEEDBACK {
                z[N - 1] -= a[N - 1] * y;
            }
            y
        });
        // On cancellation commit exactly the completed blocks.
        self.state.copy_from_slice(&z);
        result
    }

    fn fir_blocks(&mut self, data: Samples<'_>, cancel: &AtomicBool) -> Result<()> {
        match data {
            Samples::InPlace(values) => {
                let mut buf = [0.; CHUNK];
                for chunk in values.chunks_mut(CHUNK) {
                    check_cancel(cancel)?;
                    let output = &mut buf[..chunk.len()];
                    self.fir_block(chunk, output);
                    chunk.copy_from_slice(output);
                }
            }
            Samples::Into(src, dst) => {
                for (chunk, output) in src.chunks(CHUNK).zip(dst.chunks_mut(CHUNK)) {
                    check_cancel(cancel)?;
                    self.fir_block(chunk, output);
                }
            }
            Samples::Append(src, dst) if self.state.len() <= 2 => {
                let n = self.state.len();
                for chunk in src.chunks(CHUNK) {
                    check_cancel(cancel)?;
                    dst.extend(chunk.iter().take(n).map(|&x| self.sample(x)));
                    if chunk.len() <= n {
                        continue;
                    }
                    let b = &self.b;
                    let end = chunk.len();
                    if n == 1 {
                        dst.extend(chunk.windows(2).map(|w| b[0] * w[1] + b[1] * w[0]));
                        self.state[0] = b[1] * chunk[end - 1];
                    } else {
                        dst.extend(
                            chunk
                                .windows(3)
                                .map(|w| b[0] * w[2] + (b[2] * w[0] + b[1] * w[1])),
                        );
                        self.state[0] = b[2] * chunk[end - 2] + b[1] * chunk[end - 1];
                        self.state[1] = b[2] * chunk[end - 1];
                    }
                }
            }
            Samples::Append(src, dst) => {
                for chunk in src.chunks(CHUNK) {
                    check_cancel(cancel)?;
                    let first = dst.len();
                    dst.resize(first + chunk.len(), 0.);
                    self.fir_block(chunk, &mut dst[first..]);
                }
            }
        }
        Ok(())
    }

    #[expect(
        clippy::assign_op_pattern,
        reason = "Keep b[0] * x as the left operand exactly as in Filter::sample"
    )]
    fn fir_block(&mut self, x: &[f64], out: &mut [f64]) {
        let n = self.state.len();
        // Consume the incoming state. After n samples all delays depend only
        // on inputs in this block, so the rest can run across samples.
        for (&v, slot) in x.iter().zip(out.iter_mut()).take(n) {
            *slot = self.sample(v);
        }
        if x.len() <= n {
            return;
        }
        let b = &self.b;
        let dst = &mut out[n..];
        match n {
            1 => {
                for (slot, w) in dst.iter_mut().zip(x.windows(2)) {
                    *slot = b[0] * w[1] + b[1] * w[0];
                }
            }
            2 => {
                for (slot, w) in dst.iter_mut().zip(x.windows(3)) {
                    *slot = b[0] * w[2] + (b[2] * w[0] + b[1] * w[1]);
                }
            }
            _ => {
                // Match the transposed direct-form II addition order,
                // including the final b[0] product as the left operand.
                for (slot, &v) in dst.iter_mut().zip(x) {
                    *slot = b[n] * v;
                }
                for j in (1..n).rev() {
                    for (slot, &v) in dst.iter_mut().zip(&x[n - j..]) {
                        *slot += b[j] * v;
                    }
                }
                for (slot, &v) in dst.iter_mut().zip(&x[n..]) {
                    *slot = b[0] * v + *slot;
                }
            }
        }
        // Rebuild only the live part of each delay from the last n inputs.
        for (j, &v) in x[x.len() - n..].iter().enumerate() {
            let first = n - 1 - j;
            for k in first..n - 1 {
                self.state[k] = self.state[k + 1] + b[k + 1] * v;
            }
            self.state[n - 1] = b[n] * v;
        }
    }
}
