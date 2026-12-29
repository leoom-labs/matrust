//! Real convolution and correlation using one half-length complex FFT plan.
use super::Engine;
use crate::{Complex64, Result};
use std::sync::atomic::{AtomicBool, Ordering};

const FFT_CHUNK: usize = 4096;

fn cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Calculation cancelled".into())
    } else {
        Ok(())
    }
}

#[inline]
fn product<const CORRELATE: bool>(a: Complex64, b: Complex64) -> Complex64 {
    a * if CORRELATE { b.conj() } else { b }
}

fn alloc_complex_zeros(len: usize, cancel: &AtomicBool) -> Result<Vec<Complex64>> {
    let mut out = Vec::new();
    if out.try_reserve_exact(len).is_err() {
        return Err("Cannot allocate FFT output or scratch".into());
    }
    while out.len() < len {
        cancelled(cancel)?;
        out.resize((out.len() + FFT_CHUNK).min(len), Complex64::default());
    }
    cancelled(cancel)?;
    Ok(out)
}

/// Pack a real sequence `x` (zero-padded to `2 * m`) into `m` complex values
/// `z[j] = x[2*j] + i*x[2*j + 1]` for a half-length real FFT.
fn pack_real_half(data: &[f64], m: usize, cancel: &AtomicBool) -> Result<Vec<Complex64>> {
    let mut out = Vec::new();
    if out.try_reserve_exact(m).is_err() {
        return Err("Cannot allocate FFT output or scratch".into());
    }
    let (pairs, tail) = data.as_chunks::<2>();
    for chunk in pairs.chunks(FFT_CHUNK) {
        cancelled(cancel)?;
        out.extend(chunk.iter().map(|&[re, im]| Complex64::new(re, im)));
    }
    if let [last] = tail {
        out.push(Complex64::new(*last, 0.));
    }
    while out.len() < m {
        cancelled(cancel)?;
        out.resize((out.len() + FFT_CHUNK).min(m), Complex64::default());
    }
    cancelled(cancel)?;
    Ok(out)
}

// The packed transform contains the transforms of the even and odd samples.
// For t = -i exp(-2πik/N), recover the real signal's bins k and k + N/2.
#[inline]
fn unpack_pair(u: Complex64, v: Complex64, t: Complex64) -> (Complex64, Complex64) {
    let even = (u + v) * 0.5;
    let odd = (u - v) * 0.5 * t;
    (even + odd, even - odd)
}

/// Multiply two unpacked real spectra inside `za` (and optional `zb`) of length
/// `m = nfft / 2`, storing `conj(Z_c)` in `za` so a single forward `m`-point
/// FFT recovers `m * (c[2*j] - i*c[2*j + 1])`. Handle DC and Nyquist separately.
fn combine_half_spectra<const CORRELATE: bool>(
    za: &mut [Complex64],
    zb: Option<&[Complex64]>,
    cancel: &AtomicBool,
) -> Result<()> {
    let m = za.len();
    let n = m * 2;
    let q = m / 2;

    // DC (bin 0) and Nyquist (bin m) from packed bin 0.
    let a0 = za[0].re + za[0].im;
    let am = za[0].re - za[0].im;
    let (c0, cm) = match zb {
        Some(zb) => (a0 * (zb[0].re + zb[0].im), am * (zb[0].re - zb[0].im)),
        None => (a0 * a0, am * am),
    };
    za[0] = Complex64::new(0.5 * (c0 + cm), 0.5 * (cm - c0));

    // At one quarter of the sampling frequency, k and m - k coincide.
    let other = zb.map_or(za[q], |b| b[q]);
    za[q] = product::<CORRELATE>(za[q], other).conj();

    // Anchor each block with sin_cos instead of accumulating phase error
    // by multiplying the previous root over the whole transform.
    const BLOCK: usize = 64;
    let angle = std::f64::consts::TAU / n as f64;
    let mut offsets = [(0., 0.); BLOCK];
    for (j, pair) in offsets.iter_mut().enumerate().take(q) {
        *pair = (angle * j as f64).sin_cos();
    }
    for base in (0..q).step_by(BLOCK) {
        if base.is_multiple_of(FFT_CHUNK) {
            cancelled(cancel)?;
        }
        let (sb, cb) = (angle * base as f64).sin_cos();
        let first = usize::from(base == 0);
        for (j, &(sj, cj)) in offsets.iter().take(q - base).enumerate().skip(first) {
            let k = base + j;
            let t = Complex64::new(-(sb * cj + cb * sj), -(cb * cj - sb * sj));
            let a = unpack_pair(za[k], za[m - k].conj(), t);
            let b = zb.map_or(a, |z| unpack_pair(z[k], z[m - k].conj(), t));
            let pos = product::<CORRELATE>(a.0, b.0);
            let neg = product::<CORRELATE>(a.1, b.1);
            let sum = (pos + neg) * 0.5;
            let diff = (pos - neg) * 0.5 * t.conj();
            za[k] = (sum + diff).conj();
            za[m - k] = sum - diff;
        }
    }
    Ok(())
}

/// Compute the inverse of A * B (or A * conj(B) for correlation).
/// An absent second operand reuses the first spectrum. For m = nfft / 2,
/// each result pair contains m * (out[2*j] - i*out[2*j + 1]).
pub(super) fn inverse<const CORRELATE: bool>(
    engine: &Engine,
    a: &[f64],
    b: Option<&[f64]>,
    nfft: usize,
    retained: usize,
) -> Result<Vec<Complex64>> {
    engine.check_cancel()?;
    if nfft > crate::dsp::MAX_FFT_LENGTH {
        return Err("FFT length exceeds the 1048576-point transform limit".into());
    }
    if nfft < 4 || !nfft.is_power_of_two() || a.len() + b.unwrap_or(a).len() > nfft + 1 {
        return Err("Invalid real FFT product length".into());
    }
    let m = nfft / 2;
    let auto = b.is_none();
    // Same power-of-two plan allowance as dsp::fourier (128 B per m-point
    // complex FFT plus 1 MiB), plus one or two m-point complex buffers, scratch,
    // and the retained real output. All counts are in 8-byte units.
    let reserve = |scratch: usize| -> Result<()> {
        let units = retained
            .saturating_add(131_072)
            .saturating_add(m.saturating_mul(if auto { 18 } else { 20 }))
            .saturating_add(scratch.saturating_mul(2));
        if engine.evaluated_elements.saturating_add(units) > 32 * 1024 * 1024 {
            return Err("FFT exceeds remaining evaluation budget".into());
        }
        engine.preflight_elements(units)
    };
    reserve(0)?;
    engine.check_cancel()?;
    let fft = rustfft::FftPlanner::<f64>::new().plan_fft_forward(m);
    engine.check_cancel()?;
    let scratch_len = fft.get_inplace_scratch_len();
    reserve(scratch_len)?;
    let mut scratch = alloc_complex_zeros(scratch_len, &engine.cancel)?;
    let mut za = pack_real_half(a, m, &engine.cancel)?;
    fft.process_with_scratch(&mut za, &mut scratch);
    engine.check_cancel()?;
    if let Some(rhs) = b {
        let mut zb = pack_real_half(rhs, m, &engine.cancel)?;
        fft.process_with_scratch(&mut zb, &mut scratch);
        engine.check_cancel()?;
        combine_half_spectra::<CORRELATE>(&mut za, Some(&zb), &engine.cancel)?;
    } else {
        combine_half_spectra::<CORRELATE>(&mut za, None, &engine.cancel)?;
    }
    engine.check_cancel()?;
    fft.process_with_scratch(&mut za, &mut scratch);
    engine.check_cancel()?;
    Ok(za)
}
