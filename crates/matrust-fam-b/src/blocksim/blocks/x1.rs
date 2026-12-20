//! Stage 2 Discontinuities: Saturation Dynamic, Dead Zone, Dead Zone Dynamic,
//! Rate Limiter, Rate Limiter Dynamic, Quantizer, Backlash, Coulomb & Viscous
//! Friction and Wrap To Zero. Behaviour, ports and defaults follow each
//! block's public reference page; the blocks whose page lists zero-crossing
//! detection (Saturation Dynamic, Dead Zone, Backlash) latch their modes at
//! major steps when their crossings are located, like the stage-1
//! Saturation. Vector inputs work element by element with scalar expansion.
use super::{Params, common_dims};
use crate::blocksim::block::{
    Ctx, Ports, R, RunInfo, SampleTime, SimBlock, ZcControl, choose_modes,
};
use crate::blocksim::signal::{Dims, Signal, at};

/// 1 above `hi`, -1 below `lo`, 0 between (both ends included).
fn band_mode(x: f64, lo: f64, hi: f64) -> i8 {
    if x > hi {
        1
    } else if x < lo {
        -1
    } else {
        0
    }
}

/// Saturation Dynamic: inputs up, u, lo; the output is u limited to
/// [lo, up]. Zero crossings u - up and u - lo per element.
pub struct SaturationDynamic {
    latched: bool,
    mode: Vec<i8>,
}

impl SaturationDynamic {
    pub fn new(_p: &mut Params) -> R<Self> {
        Ok(Self {
            latched: false,
            mode: Vec::new(),
        })
    }
}

impl SimBlock for SaturationDynamic {
    fn ports(&self) -> Ports {
        Ports::new(&[true, true, true], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[], true, inputs)?;
        self.mode = vec![0; dims.len()];
        Ok(vec![dims])
    }
    fn n_zc(&self) -> usize {
        if self.latched { 2 * self.mode.len() } else { 0 }
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        // The page has no ZeroCross setting: detection is always on.
        self.latched = control.applies(true);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (up, u, lo) = (c.u(0), c.u(1), c.u(2));
        let choose = choose_modes(c, self.latched);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let (x, l, h) = (at(u, i), at(lo, i), at(up, i));
            if choose {
                self.mode[i] = band_mode(x, l, h);
            }
            *y = match self.mode[i] {
                1 => h,
                -1 => l,
                _ => x,
            };
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let (up, u, lo) = (c.u(0), c.u(1), c.u(2));
        for i in 0..self.mode.len() {
            z[2 * i] = at(u, i) - at(up, i);
            z[2 * i + 1] = at(u, i) - at(lo, i);
        }
        Ok(())
    }
}

/// Dead Zone: 0 for LowerValue <= u <= UpperValue, u - UpperValue above,
/// u - LowerValue below. Zero crossings u - upper and u - lower.
pub struct DeadZone {
    lower: Signal,
    upper: Signal,
    rate: SampleTime,
    zero_cross: bool,
    latched: bool,
    mode: Vec<i8>,
}

impl DeadZone {
    pub fn new(p: &mut Params) -> R<Self> {
        let lower = p.nonempty("LowerValue")?;
        let upper = p.nonempty("UpperValue")?;
        let n = common_dims(&[&lower, &upper], true, &[])?.len();
        let unordered = |i: usize| {
            let (lo, hi) = (at(&lower.data, i), at(&upper.data, i));
            lo > hi || lo.is_nan() || hi.is_nan()
        };
        if (0..n).any(unordered) {
            return Err(
                "the start of the dead zone must not exceed the end of the dead zone".into(),
            );
        }
        Ok(Self {
            lower,
            upper,
            rate: p.sample_time("SampleTime")?,
            zero_cross: p.flag("ZeroCross")?,
            latched: false,
            mode: Vec::new(),
        })
    }
}

impl SimBlock for DeadZone {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.lower, &self.upper], true, inputs)?;
        self.mode = vec![0; dims.len()];
        Ok(vec![dims])
    }
    fn n_zc(&self) -> usize {
        if self.latched { 2 * self.mode.len() } else { 0 }
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.latched = control.applies(self.zero_cross);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, choose) = (c.u(0), choose_modes(c, self.latched));
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let (x, lo, hi) = (at(u, i), at(&self.lower.data, i), at(&self.upper.data, i));
            if choose {
                self.mode[i] = band_mode(x, lo, hi);
            }
            *y = match self.mode[i] {
                1 => x - hi,
                -1 => x - lo,
                _ => 0.,
            };
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let u = c.u(0);
        for i in 0..self.mode.len() {
            z[2 * i] = at(u, i) - at(&self.upper.data, i);
            z[2 * i + 1] = at(u, i) - at(&self.lower.data, i);
        }
        Ok(())
    }
}

/// Dead Zone Dynamic: inputs u, lo, up (the page's port order); 0 for
/// lo <= u <= up, u - up above, u - lo below. No zero crossings (page).
pub struct DeadZoneDynamic;

impl SimBlock for DeadZoneDynamic {
    fn ports(&self) -> Ports {
        Ports::new(&[true, true, true], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![common_dims(&[], true, inputs)?])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, lo, up) = (c.u(0), c.u(1), c.u(2));
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let (x, l, h) = (at(u, i), at(lo, i), at(up, i));
            *y = match band_mode(x, l, h) {
                1 => x - h,
                -1 => x - l,
                _ => 0.,
            };
        }
        Ok(())
    }
}

/// The previous output of a rate limiter: committed at major steps in
/// `update`, read by every `outputs` call.
#[derive(Default)]
struct Limited {
    /// Output of the latest `outputs` call (committed by `update`).
    now: Vec<f64>,
    /// Output and time of the last major step.
    prev: Vec<f64>,
    t_prev: f64,
    started: bool,
}

impl Limited {
    fn reset(&mut self, n: usize, initial: impl Fn(usize) -> f64) {
        self.now = vec![0.; n];
        self.prev = (0..n).map(initial).collect();
        self.started = false;
    }
    fn commit(&mut self, t: f64) {
        self.prev.clone_from(&self.now);
        self.t_prev = t;
        self.started = true;
    }
}

/// y_prev + (u - y_prev) with the change limited to [fall, rise] * dt.
fn limit_step(prev: f64, x: f64, fall: f64, rise: f64, dt: f64) -> f64 {
    let change = x - prev;
    let (lo, hi) = (fall * dt, rise * dt);
    if change > hi {
        prev + hi
    } else if change < lo {
        prev + lo
    } else {
        x
    }
}

/// Rate Limiter: the rate (u(i) - y(i-1)) / (t(i) - t(i-1)) is limited to
/// [FallingSlewLimit, RisingSlewLimit]. Continuous mode: the output starts
/// at the input, y(0) = u(0). Discrete mode (the resolved sample time is
/// discrete): y(-1) = InitialCondition and t(i) - t(i-1) = Ts (page
/// algorithm). No zero crossings (page).
pub struct RateLimiter {
    rise: Signal,
    fall: Signal,
    ic: Signal,
    rate: SampleTime,
    /// The period when the resolved sample time is discrete (stage 2 q2).
    discrete: Option<f64>,
    state: Limited,
}

impl RateLimiter {
    pub fn new(p: &mut Params) -> R<Self> {
        let rise = p.nonempty("RisingSlewLimit")?;
        let fall = p.nonempty("FallingSlewLimit")?;
        let n = common_dims(&[&rise, &fall], true, &[])?.len();
        let unordered = |i: usize| {
            let (f, r) = (at(&fall.data, i), at(&rise.data, i));
            f > r || f.is_nan() || r.is_nan()
        };
        if (0..n).any(unordered) {
            return Err("the falling slew rate must not exceed the rising slew rate".into());
        }
        let rate = match p.choice("SampleTimeMode", &["inherited", "continuous"])? {
            1 => SampleTime::Continuous,
            _ => SampleTime::Inherited,
        };
        // Simulink refuses inf or NaN; the value is used in discrete mode
        // only (y(-1), page).
        let ic = p.finite("InitialCondition")?;
        Ok(Self {
            rise,
            fall,
            ic,
            rate,
            discrete: None,
            state: Limited::default(),
        })
    }
}

impl SimBlock for RateLimiter {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.rise, &self.fall], true, inputs)?;
        self.state.reset(dims.len(), |_| 0.);
        Ok(vec![dims])
    }
    fn set_resolved_sample_time(&mut self, own: SampleTime, _inputs: &[SampleTime]) {
        self.discrete = match own {
            SampleTime::Discrete { period, .. } => Some(period),
            _ => None,
        };
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        let n = self.state.prev.len();
        if self.discrete.is_some() {
            let k = self.ic.data.len();
            if k != 1 && k != n {
                return Err(format!(
                    "parameter 'InitialCondition' has {k} elements; the output has {n}"
                ));
            }
            let ic = &self.ic.data;
            self.state.reset(n, |i| at(ic, i));
            // y(-1) = InitialCondition: the first output is already limited.
            self.state.started = true;
        } else {
            self.state.reset(n, |_| 0.);
        }
        Ok(())
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, t) = (c.u(0), c.t);
        let s = &mut self.state;
        let dt = self.discrete.unwrap_or(t - s.t_prev);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let x = at(u, i);
            *y = if s.started {
                limit_step(
                    s.prev[i],
                    x,
                    at(&self.fall.data, i),
                    at(&self.rise.data, i),
                    dt,
                )
            } else {
                x
            };
            s.now[i] = *y;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        self.state.commit(c.t);
        Ok(())
    }
}

/// Rate Limiter Dynamic: inputs u, lo, up (falling and rising rate limits,
/// the page's port order). Discrete only: a variable-step run is refused,
/// as the page asks for a fixed-step solver. The output starts from the
/// initial condition 0 (R2023b behaviour on the page); the first change is
/// limited with the run's fixed step.
pub struct RateLimiterDynamic {
    state: Limited,
    first_dt: f64,
}

impl RateLimiterDynamic {
    pub fn new(_p: &mut Params) -> R<Self> {
        Ok(Self {
            state: Limited::default(),
            first_dt: 0.,
        })
    }
}

impl SimBlock for RateLimiterDynamic {
    fn ports(&self) -> Ports {
        Ports::new(&[true, true, true], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[], true, inputs)?;
        self.state.reset(dims.len(), |_| 0.);
        Ok(vec![dims])
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        match run.fixed_step {
            Some(h) => {
                self.first_dt = h;
                Ok(())
            }
            None => Err(
                "the Rate Limiter Dynamic block supports only a discrete sample time: use a fixed-step solver"
                    .into(),
            ),
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (u, lo, up, t) = (c.u(0), c.u(1), c.u(2), c.t);
        let s = &mut self.state;
        let dt = if s.started {
            t - s.t_prev
        } else {
            self.first_dt
        };
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = limit_step(s.prev[i], at(u, i), at(lo, i), at(up, i), dt);
            s.now[i] = *y;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        self.state.commit(c.t);
        Ok(())
    }
}

/// Quantizer: y = q * round(u / q), rounding half away from zero. No zero
/// crossings (page).
pub struct Quantizer {
    interval: Signal,
    rate: SampleTime,
}

impl Quantizer {
    pub fn new(p: &mut Params) -> R<Self> {
        let interval = p.finite("QuantizationInterval")?;
        if interval.data.iter().any(|q| *q <= 0.) {
            return Err("the quantization interval must be greater than zero".into());
        }
        Ok(Self {
            interval,
            rate: p.sample_time("SampleTime")?,
        })
    }
}

impl SimBlock for Quantizer {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![common_dims(&[&self.interval], true, inputs)?])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let q = at(&self.interval.data, i);
            *y = q * (at(u, i) / q).round();
        }
        Ok(())
    }
}

/// Backlash: a deadband of BacklashWidth centred on the output. Disengaged
/// (input inside the band) the output holds; engaged it follows the input
/// minus half the width (rising) or plus half the width (falling).
/// InitialOutput is the initial centre. With located crossings the mode
/// latches at major steps; while disengaged the signals are
/// u - w/2 - y (engage rising) and u + w/2 - y (engage falling).
pub struct Backlash {
    half: Signal,
    initial: Signal,
    rate: SampleTime,
    zero_cross: bool,
    latched: bool,
    /// Per element: 1 engaged rising, -1 engaged falling, 0 disengaged.
    mode: Vec<i8>,
    /// Per element: the output of the latest major step.
    held: Vec<f64>,
}

impl Backlash {
    pub fn new(p: &mut Params) -> R<Self> {
        let mut half = p.finite("BacklashWidth")?;
        if half.data.iter().any(|w| *w < 0.) {
            return Err("the deadband width must not be negative".into());
        }
        half.data.iter_mut().for_each(|w| *w /= 2.);
        let initial = p.finite("InitialOutput")?;
        common_dims(&[&half, &initial], true, &[])?;
        Ok(Self {
            half,
            initial,
            rate: p.sample_time("SampleTime")?,
            zero_cross: p.flag("ZeroCross")?,
            latched: false,
            mode: Vec::new(),
            held: Vec::new(),
        })
    }
}

impl SimBlock for Backlash {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.half, &self.initial], true, inputs)?;
        self.mode = vec![0; dims.len()];
        self.held = (0..dims.len()).map(|i| at(&self.initial.data, i)).collect();
        Ok(vec![dims])
    }
    fn n_zc(&self) -> usize {
        if self.latched { 2 * self.mode.len() } else { 0 }
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.latched = control.applies(self.zero_cross);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let (major, latched) = (c.major, self.latched);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let (x, h, held) = (at(u, i), at(&self.half.data, i), self.held[i]);
            if major || !latched {
                // The band [x - h, x + h] drags the held output along.
                let mode = band_mode(held, x - h, x + h);
                *y = match mode {
                    1 => x + h,
                    -1 => x - h,
                    _ => held,
                };
                if major {
                    self.mode[i] = -mode;
                    self.held[i] = *y;
                }
            } else {
                *y = match self.mode[i] {
                    1 => x - h,
                    -1 => x + h,
                    _ => held,
                };
            }
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let u = c.u(0);
        for i in 0..self.mode.len() {
            let (x, h, held) = (at(u, i), at(&self.half.data, i), self.held[i]);
            // Engaged, the output follows the input: no event until the
            // next major step re-checks the band.
            let (rise, fall) = match self.mode[i] {
                0 => (x - h - held, x + h - held),
                _ => (1., 1.),
            };
            z[2 * i] = rise;
            z[2 * i + 1] = fall;
        }
        Ok(())
    }
}

/// Coulomb & Viscous Friction: y = sign(u) .* (gain .* |u| + offset). No
/// zero crossings (page).
pub struct CoulombFriction {
    offset: Signal,
    gain: Signal,
}

impl CoulombFriction {
    pub fn new(p: &mut Params) -> R<Self> {
        let offset = p.finite("offset")?;
        let gain = p.finite("gain")?;
        common_dims(&[&offset, &gain], true, &[])?;
        Ok(Self { offset, gain })
    }
}

impl SimBlock for CoulombFriction {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![common_dims(
            &[&self.offset, &self.gain],
            true,
            inputs,
        )?])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let x = at(u, i);
            let sign = if x > 0. {
                1.
            } else if x < 0. {
                -1.
            } else {
                0.
            };
            *y = sign * (at(&self.gain.data, i) * x.abs() + at(&self.offset.data, i));
        }
        Ok(())
    }
}

/// Wrap To Zero: 0 when the input is above Threshold, the input otherwise.
/// No zero crossings (page).
pub struct WrapToZero {
    threshold: f64,
}

impl WrapToZero {
    pub fn new(p: &mut Params) -> R<Self> {
        let threshold = p.scalar("Threshold")?;
        if threshold.is_nan() {
            return Err("parameter 'Threshold' must not be NaN".into());
        }
        Ok(Self { threshold })
    }
}

impl SimBlock for WrapToZero {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![common_dims(&[], true, inputs)?])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let x = at(u, i);
            *y = if x > self.threshold { 0. } else { x };
        }
        Ok(())
    }
}
