//! Stage-2 sources and sinks: Digital Clock, Signal Generator, Chirp Signal,
//! Random Number, Uniform Random Number, Band-Limited White Noise, Repeating
//! Sequence, Repeating Sequence Stair, Repeating Sequence Interpolated,
//! Counter Free-Running, Counter Limited and Display. Behaviour follows each
//! block's public reference page; the random sources use our own seeded
//! counter-based generator (same seed, same sequence; not MATLAB's numbers).
use super::{Params, common_dims};
use crate::blocksim::block::{Ctx, Ports, R, SampleTime, SimBlock, reached};
use crate::blocksim::signal::{Dims, Signal, at};

/// The sample hit index of time `t` for a discrete rate (0 before the
/// offset), with a little slack so n * h reaches hit n.
fn hit_index(t: f64, period: f64, offset: f64) -> u64 {
    let k = ((t - offset) / period + 1e-9).floor();
    if k > 0. { k as u64 } else { 0 }
}

/// A positive discrete sample time from a dialog value, or an error that
/// names the parameter.
fn discrete_rate(p: &mut Params, name: &str) -> R<(f64, f64)> {
    match p.sample_time(name)? {
        SampleTime::Discrete { period, offset } => Ok((period, offset)),
        _ => Err(format!(
            "parameter '{name}' must be a positive discrete sample time"
        )),
    }
}

/// A sample time for a counter-like block: discrete or -1 (inherited).
fn discrete_or_inherited(p: &mut Params, name: &str) -> R<SampleTime> {
    let rate = p.sample_time(name)?;
    if matches!(rate, SampleTime::Continuous | SampleTime::Constant) {
        return Err(format!(
            "parameter '{name}' must be a discrete sample time or -1 (inherited)"
        ));
    }
    Ok(rate)
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Uniform in [0, 1): draw `j` of sample `k` of the stream `seed`.
fn uniform01(seed: u64, k: u64, j: u64) -> f64 {
    let h = splitmix64(splitmix64(splitmix64(seed).wrapping_add(k)).wrapping_add(j));
    (h >> 11) as f64 * (1. / (1u64 << 53) as f64)
}

/// Standard normal sample `k` of the stream `seed` (Box-Muller).
fn normal(seed: u64, k: u64) -> f64 {
    let u1 = 1. - uniform01(seed, k, 0);
    let u2 = uniform01(seed, k, 1);
    (-2. * u1.ln()).sqrt() * (2. * std::f64::consts::PI * u2).cos()
}

/// Seeds: whole numbers from 0 to 2^32 - 1 (the documented range).
fn seeds(p: &mut Params, name: &str) -> R<Signal> {
    let s = p.finite(name)?;
    if s.data
        .iter()
        .any(|x| *x < 0. || *x > 4_294_967_295. || x.fract() != 0.)
    {
        return Err(format!(
            "parameter '{name}' must hold whole numbers from 0 to 2^32-1"
        ));
    }
    Ok(s)
}

/// Digital Clock: the time of the latest sample hit, held between hits.
pub struct DigitalClock {
    period: f64,
    offset: f64,
}

impl DigitalClock {
    pub fn new(p: &mut Params) -> R<Self> {
        let (period, offset) = discrete_rate(p, "SampleTime")?;
        Ok(Self { period, offset })
    }
}

impl SimBlock for DigitalClock {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Discrete {
            period: self.period,
            offset: self.offset,
        }
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![Dims::SCALAR])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let t = c.t;
        c.y(0)[0] = if t < self.offset {
            0.
        } else {
            self.offset + hit_index(t, self.period, self.offset) as f64 * self.period
        };
        Ok(())
    }
}

/// Signal Generator (simulation time): sine A sin(w t), square
/// A sgn(sin(w t)) (A at the zeros), sawtooth A (2 frac(f t) - 1) with
/// f = w / (2 pi), random A * uniform(-1, 1) drawn from the time.
pub struct SignalGenerator {
    wave: usize,
    amplitude: Signal,
    /// rad/s.
    omega: Signal,
    dims: Dims,
}

impl SignalGenerator {
    pub fn new(p: &mut Params) -> R<Self> {
        let wave = p.choice("WaveForm", &["sine", "square", "sawtooth", "random"])?;
        p.default_only("TimeSource")?;
        let amplitude = p.finite("Amplitude")?;
        let mut omega = p.finite("Frequency")?;
        if p.choice("Units", &["rad/sec", "Hertz"])? == 1 {
            for w in &mut omega.data {
                *w *= 2. * std::f64::consts::PI;
            }
        }
        Ok(Self {
            dims: common_dims(&[&amplitude, &omega], p.vector_1d()?, &[])?,
            wave,
            amplitude,
            omega,
        })
    }
}

impl SimBlock for SignalGenerator {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.dims])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let t = c.t;
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let a = at(&self.amplitude.data, i);
            let w = at(&self.omega.data, i);
            *y = match self.wave {
                0 => a * (w * t).sin(),
                1 => {
                    if (w * t).sin() >= 0. {
                        a
                    } else {
                        -a
                    }
                }
                2 => {
                    let ft = w * t / (2. * std::f64::consts::PI);
                    let mut frac = ft - ft.floor();
                    if reached(frac, 1.) {
                        frac = 0.;
                    }
                    a * (2. * frac - 1.)
                }
                _ => a * (2. * uniform01(t.to_bits(), i as u64, 0) - 1.),
            };
        }
        Ok(())
    }
}

/// Chirp Signal: sin(2 pi (f1 t + (f2 - f1) t^2 / (2 T))), a frequency
/// rising linearly from f1 (Hz) at t = 0 through f2 at the target time T.
pub struct Chirp {
    f1: Signal,
    target: Signal,
    f2: Signal,
    dims: Dims,
}

impl Chirp {
    pub fn new(p: &mut Params) -> R<Self> {
        let f1 = p.finite("f1")?;
        let target = p.finite("T")?;
        let f2 = p.finite("f2")?;
        if target.data.iter().any(|x| *x <= 0.) {
            return Err("parameter 'T' (target time) must be positive".into());
        }
        Ok(Self {
            dims: common_dims(&[&f1, &target, &f2], p.vector_1d()?, &[])?,
            f1,
            target,
            f2,
        })
    }
}

impl SimBlock for Chirp {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.dims])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let t = c.t;
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let (f1, f2, tt) = (
                at(&self.f1.data, i),
                at(&self.f2.data, i),
                at(&self.target.data, i),
            );
            *y = (2. * std::f64::consts::PI * (f1 * t + (f2 - f1) * t * t / (2. * tt))).sin();
        }
        Ok(())
    }
}

/// The distribution of a noise source.
enum Law {
    /// Mean and standard deviation.
    Normal(Signal, Signal),
    /// Minimum and maximum.
    Uniform(Signal, Signal),
}

/// Random Number, Uniform Random Number and Band-Limited White Noise: one
/// draw per sample hit, held between hits; sample k of element i is a
/// fixed function of (seed i, k), so a seed reproduces its sequence.
pub struct Noise {
    law: Law,
    seed: Signal,
    dims: Dims,
    period: f64,
    offset: f64,
}

impl Noise {
    /// Random Number: Gaussian with `Mean` and `Variance`.
    pub fn random_number(p: &mut Params) -> R<Self> {
        let mean = p.finite("Mean")?;
        let mut sd = p.finite("Variance")?;
        if sd.data.iter().any(|v| *v < 0.) {
            return Err("parameter 'Variance' must not be negative".into());
        }
        for v in &mut sd.data {
            *v = v.sqrt();
        }
        let seed = seeds(p, "Seed")?;
        let (period, offset) = discrete_rate(p, "SampleTime")?;
        let dims = common_dims(&[&mean, &sd, &seed], p.vector_1d()?, &[])?;
        Ok(Self {
            law: Law::Normal(mean, sd),
            seed,
            dims,
            period,
            offset,
        })
    }

    /// Uniform Random Number: uniform between `Minimum` and `Maximum`.
    pub fn uniform(p: &mut Params) -> R<Self> {
        let min = p.finite("Minimum")?;
        let max = p.finite("Maximum")?;
        let seed = seeds(p, "Seed")?;
        let (period, offset) = discrete_rate(p, "SampleTime")?;
        let dims = common_dims(&[&min, &max, &seed], p.vector_1d()?, &[])?;
        if (0..dims.len()).any(|i| at(&max.data, i) < at(&min.data, i)) {
            return Err("parameter 'Maximum' must not be less than 'Minimum'".into());
        }
        Ok(Self {
            law: Law::Uniform(min, max),
            seed,
            dims,
            period,
            offset,
        })
    }

    /// Band-Limited White Noise: zero-mean Gaussian with variance Cov / Ts
    /// (noise power `Cov`, correlation time `Ts`).
    pub fn band_limited(p: &mut Params) -> R<Self> {
        let cov = p.finite("Cov")?;
        if cov.data.iter().any(|v| *v < 0.) {
            return Err("parameter 'Cov' (noise power) must not be negative".into());
        }
        let (period, offset) = discrete_rate(p, "Ts")?;
        let seed = seeds(p, "seed")?;
        let dims = common_dims(&[&cov, &seed], p.vector_1d()?, &[])?;
        let mut sd = cov.clone();
        for v in &mut sd.data {
            *v = (*v / period).sqrt();
        }
        let zero = Signal {
            rows: 1,
            cols: 1,
            data: vec![0.],
            im: Vec::new(),
        };
        Ok(Self {
            law: Law::Normal(zero, sd),
            seed,
            dims,
            period,
            offset,
        })
    }
}

impl SimBlock for Noise {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Discrete {
            period: self.period,
            offset: self.offset,
        }
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![self.dims])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let k = hit_index(c.t, self.period, self.offset);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            // Equal seeds on different elements still give different streams.
            let stream = (at(&self.seed.data, i) as u64) | ((i as u64) << 32);
            *y = match &self.law {
                Law::Normal(mean, sd) => at(&mean.data, i) + at(&sd.data, i) * normal(stream, k),
                Law::Uniform(min, max) => {
                    let (lo, hi) = (at(&min.data, i), at(&max.data, i));
                    lo + (hi - lo) * uniform01(stream, k, 0)
                }
            };
        }
        Ok(())
    }
}

/// Checks a breakpoint table: equal lengths, at least two points,
/// nondecreasing times and a positive last time (the period).
fn time_table(times: &Signal, values: &Signal, tname: &str, vname: &str) -> R<()> {
    if times.len() != values.len() {
        return Err(format!(
            "parameters '{tname}' and '{vname}' must have the same number of elements"
        ));
    }
    if times.len() < 2 {
        return Err(format!("parameter '{tname}' needs at least two times"));
    }
    if times.data.windows(2).any(|w| w[1] < w[0]) {
        return Err(format!(
            "parameter '{tname}' must be monotonically increasing"
        ));
    }
    if times.data[0] < 0. || times.data[times.len() - 1] <= 0. {
        return Err(format!(
            "parameter '{tname}' must start at 0 or later and end after 0 (its last value is the period)"
        ));
    }
    Ok(())
}

/// Index i with times[i] <= tau < times[i + 1] (the last segment that
/// starts at or before tau; a repeated time is a jump to the later value).
fn segment(times: &[f64], tau: f64) -> usize {
    let n = times.len();
    (0..n - 1).rev().find(|&i| times[i] <= tau).unwrap_or(0)
}

/// Time within one period of `period`, a rounding error short of a full
/// period counting as the next one.
fn wrap(t: f64, period: f64) -> f64 {
    let tau = t.rem_euclid(period);
    if reached(tau, period) { 0. } else { tau }
}

/// Repeating Sequence: the line through (time, value) points, repeated
/// with the period of the last time value.
pub struct RepeatingSequence {
    times: Vec<f64>,
    values: Vec<f64>,
}

impl RepeatingSequence {
    pub fn new(p: &mut Params) -> R<Self> {
        let times = p.finite("rep_seq_t")?;
        let values = p.finite("rep_seq_y")?;
        time_table(&times, &values, "rep_seq_t", "rep_seq_y")?;
        Ok(Self {
            times: times.data,
            values: values.data,
        })
    }
}

/// Linear interpolation in a table at `tau`, holding the end values.
fn interpolate(times: &[f64], values: &[f64], tau: f64) -> f64 {
    let n = times.len();
    if tau <= times[0] {
        return values[0];
    }
    if tau >= times[n - 1] {
        return values[n - 1];
    }
    let i = segment(times, tau);
    let (t0, t1) = (times[i], times[i + 1]);
    if t1 <= t0 {
        return values[i + 1];
    }
    values[i] + (values[i + 1] - values[i]) * (tau - t0) / (t1 - t0)
}

impl SimBlock for RepeatingSequence {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![Dims::SCALAR])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let tau = wrap(c.t, self.times[self.times.len() - 1]);
        c.y(0)[0] = interpolate(&self.times, &self.values, tau);
        Ok(())
    }
}

/// Repeating Sequence Interpolated: the (time, value) table looked up at
/// each sample hit and repeated with the period of the last time value.
pub struct RepeatingSequenceInterpolated {
    times: Vec<f64>,
    values: Vec<f64>,
    /// 0 interpolate, 1 nearest, 2 below, 3 above.
    method: usize,
    period: f64,
    offset: f64,
}

impl RepeatingSequenceInterpolated {
    pub fn new(p: &mut Params) -> R<Self> {
        let values = p.finite("OutValues")?;
        let times = p.finite("TimeValues")?;
        time_table(&times, &values, "TimeValues", "OutValues")?;
        let method = p.choice(
            "LookUpMeth",
            &[
                "Interpolation-Use End Values",
                "Use Input Nearest",
                "Use Input Below",
                "Use Input Above",
            ],
        )?;
        let (period, offset) = discrete_rate(p, "tsamp")?;
        Ok(Self {
            times: times.data,
            values: values.data,
            method,
            period,
            offset,
        })
    }
}

impl SimBlock for RepeatingSequenceInterpolated {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Discrete {
            period: self.period,
            offset: self.offset,
        }
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![Dims::SCALAR])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let n = self.times.len();
        // The time of this hit, so values stay put between hits.
        let hit = self.offset + hit_index(c.t, self.period, self.offset) as f64 * self.period;
        let tau = wrap(hit, self.times[n - 1]);
        let i = segment(&self.times, tau);
        let exact = |j: usize| reached(tau, self.times[j]) && reached(self.times[j], tau);
        let y = match self.method {
            0 => interpolate(&self.times, &self.values, tau),
            _ if exact(i + 1) => self.values[i + 1],
            _ if exact(i) => self.values[i],
            1 => {
                if tau - self.times[i] < self.times[i + 1] - tau {
                    self.values[i]
                } else {
                    self.values[i + 1]
                }
            }
            2 => self.values[i],
            _ => self.values[i + 1],
        };
        c.y(0)[0] = y;
        Ok(())
    }
}

/// Repeating Sequence Stair: the values one per sample hit, from the first
/// again after the last.
pub struct RepeatingSequenceStair {
    values: Vec<f64>,
    rate: SampleTime,
}

impl RepeatingSequenceStair {
    pub fn new(p: &mut Params) -> R<Self> {
        let values = p.finite("OutValues")?;
        Ok(Self {
            values: values.data,
            rate: discrete_or_inherited(p, "tsamp")?,
        })
    }
}

impl SimBlock for RepeatingSequenceStair {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![Dims::SCALAR])
    }
    fn n_dstates(&self) -> usize {
        1
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let k = c.xd[0] as usize;
        c.y(0)[0] = self.values[k % self.values.len()];
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        c.xd[0] = ((c.xd[0] as usize + 1) % self.values.len()) as f64;
        Ok(())
    }
}

/// Counter Free-Running (0 .. 2^NumBits - 1) and Counter Limited
/// (0 .. uplimit): counts up by one per sample hit and wraps to 0.
pub struct Counter {
    limit: f64,
    rate: SampleTime,
}

impl Counter {
    pub fn free_running(p: &mut Params) -> R<Self> {
        let bits = p.scalar("NumBits")?;
        if !(1. ..=52.).contains(&bits) || bits.fract() != 0. {
            return Err("parameter 'NumBits' must be a whole number from 1 to 52".into());
        }
        Ok(Self {
            limit: 2f64.powi(bits as i32) - 1.,
            rate: discrete_or_inherited(p, "tsamp")?,
        })
    }
    pub fn limited(p: &mut Params) -> R<Self> {
        let limit = p.scalar("uplimit")?;
        if !(0. ..=9e15).contains(&limit) || limit.fract() != 0. {
            return Err("parameter 'uplimit' must be a nonnegative whole number".into());
        }
        Ok(Self {
            limit,
            rate: discrete_or_inherited(p, "tsamp")?,
        })
    }
}

impl SimBlock for Counter {
    fn ports(&self) -> Ports {
        Ports::source()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![Dims::SCALAR])
    }
    fn n_dstates(&self) -> usize {
        1
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let x = c.xd[0];
        c.y(0)[0] = x;
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        c.xd[0] = if c.xd[0] >= self.limit {
            0.
        } else {
            c.xd[0] + 1.
        };
        Ok(())
    }
}

/// Display: no window; captures the latest input value at each logged
/// (decimated) hit, so the run checks its dialog and its input.
pub struct Display {
    decimation: u64,
    rate: SampleTime,
    hits: u64,
    /// The value the block would show, and the simulation time when it last
    /// updated (`None` before its first hit).
    pub shown: Vec<f64>,
    pub shown_time: Option<f64>,
}

impl Display {
    pub fn new(p: &mut Params) -> R<Self> {
        p.choice(
            "Format",
            &[
                "short",
                "long",
                "short_e",
                "long_e",
                "bank",
                "hex (Stored Integer)",
                "binary (Stored Integer)",
                "decimal (Stored Integer)",
                "octal (Stored Integer)",
            ],
        )?;
        let d = p.scalar("Decimation")?;
        if d < 1. || d.fract() != 0. || d > 9e15 {
            return Err("parameter 'Decimation' must be a positive whole number".into());
        }
        Ok(Self {
            decimation: d as u64,
            rate: p.sample_time("SampleTime")?,
            hits: 0,
            shown: Vec::new(),
            shown_time: None,
        })
    }
}

impl SimBlock for Display {
    fn ports(&self) -> Ports {
        Ports::sink(1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, _inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(Vec::new())
    }
    fn outputs(&mut self, _c: &mut Ctx) -> R<()> {
        Ok(())
    }
    fn start(&mut self, _run: &crate::blocksim::block::RunInfo) -> R<()> {
        self.hits = 0;
        self.shown.clear();
        self.shown_time = None;
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        if self.hits.is_multiple_of(self.decimation) {
            self.shown.clear();
            self.shown.extend_from_slice(c.u(0));
            self.shown_time = Some(c.t);
        }
        self.hits += 1;
        Ok(())
    }
    fn displayed(&self) -> Option<&[f64]> {
        Some(&self.shown)
    }
    fn displayed_with_time(&self) -> Option<(Option<f64>, &[f64])> {
        Some((self.shown_time, &self.shown))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generator_repeats_per_seed_and_differs_across_seeds() {
        let a: Vec<f64> = (0..50).map(|k| normal(7, k)).collect();
        let b: Vec<f64> = (0..50).map(|k| normal(7, k)).collect();
        let c: Vec<f64> = (0..50).map(|k| normal(8, k)).collect();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!((0..1000).all(|k| (0. ..1.).contains(&uniform01(3, k, 0))));
    }

    #[test]
    fn hit_index_reaches_whole_steps() {
        assert_eq!(hit_index(0.3, 0.1, 0.), 3);
        assert_eq!(hit_index(0.05, 0.1, 0.), 0);
        assert_eq!(segment(&[0., 1., 1., 2.], 1.), 2);
    }
}
