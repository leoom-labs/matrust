//! Stage 2 piece d2: the discrete linear blocks. Discrete State-Space,
//! Discrete Transfer Fcn and Discrete Zero-Pole run the continuous blocks'
//! realisation (linear.rs) as a difference equation
//! `x(k+1) = A x(k) + B u(k)`, `y(k) = C x(k) + D u(k)`; the Discrete
//! Transfer Fcn's states are those of its direct form II (the controllable
//! canonical form). The Discrete-Time Integrator follows the methods of its
//! reference page.
use super::linear::Linear;
use super::{Params, common_dims};
use crate::blocksim::block::{Ctx, Ports, R, RunInfo, SampleTime, SimBlock};
use crate::blocksim::signal::{Dims, Signal, at};

/// The dialog's SampleTime: a discrete period or -1 (inherited).
fn discrete_rate(p: &mut Params) -> R<SampleTime> {
    let rate = p.sample_time("SampleTime")?;
    match rate {
        SampleTime::Discrete { .. } | SampleTime::Inherited => Ok(rate),
        _ => Err("parameter 'SampleTime' must be a discrete sample time or -1 (inherited)".into()),
    }
}

/// The period of a discrete block: the dialog's, or for -1 the fixed step
/// of the run (the rate an inherited block gets from continuous inputs).
pub fn discrete_period(rate: SampleTime, run: &RunInfo, block: &str) -> R<f64> {
    match (rate, run.fixed_step) {
        (SampleTime::Discrete { period, .. }, _) => Ok(period),
        (_, Some(h)) => Ok(h),
        _ => Err(format!(
            "an inherited sample time (-1) of the {block} needs a fixed-step solver; set 'SampleTime' to the block's period"
        )),
    }
}

/// Discrete State-Space, Transfer Fcn and Zero-Pole on the linear core.
pub struct DiscreteLinear {
    core: Linear,
    rate: SampleTime,
    x: Vec<f64>,
    next: Vec<f64>,
}

impl DiscreteLinear {
    fn new(p: &mut Params, core: Linear) -> R<Self> {
        Ok(Self {
            rate: discrete_rate(p)?,
            x: vec![0.; core.n],
            next: vec![0.; core.n],
            core,
        })
    }

    /// Discrete State-Space: A, B, C, D and InitialCondition.
    pub fn state_space(p: &mut Params) -> R<Self> {
        let core = Linear::state_space(p)?;
        Self::new(p, core)
    }

    /// Discrete Transfer Fcn: Numerator over Denominator in descending
    /// powers of z, InitialStates (one value or one per state).
    pub fn transfer_fcn(p: &mut Params) -> R<Self> {
        p.default_only("NumeratorSource")?;
        p.default_only("DenominatorSource")?;
        p.default_only("ExternalReset")?;
        p.default_only("InitialStatesSource")?;
        let mut core = Linear::transfer_fcn(p)?;
        let x0 = p.finite("InitialStates")?;
        let n = core.n;
        if !(x0.len() == 1 || x0.len() == n) {
            return Err(format!(
                "parameter 'InitialStates' must be a scalar or a vector of {n} elements (one per state); it has {}",
                x0.len()
            ));
        }
        // The page's states are the unit-delay outputs with 1/a0 applied at
        // the delay input (4/(2z+3): y = 4 x1); this realization divides the
        // whole transfer function by a0, so its state is a0 times that.
        let a0 = p
            .finite("Denominator")?
            .data
            .iter()
            .copied()
            .find(|v| *v != 0.)
            .unwrap_or(1.);
        core.x0 = x0.data.iter().map(|v| v * a0).collect();
        Self::new(p, core)
    }

    /// Discrete Filter (stage 2 q1): Numerator and Denominator in ascending
    /// powers of z^-1. Padded with trailing zeros to one length they are the
    /// same polynomials in descending powers of z, so this is the Discrete
    /// Transfer Fcn realization (initial states as there).
    pub fn filter(p: &mut Params) -> R<Self> {
        for name in [
            "NumeratorSource",
            "DenominatorSource",
            "InitialStatesSource",
            "ExternalReset",
            "FilterStructure",
        ] {
            p.default_only(name)?;
        }
        let num = p.finite("Numerator")?;
        let den = p.finite("Denominator")?;
        for (name, v) in [("Numerator", &num), ("Denominator", &den)] {
            if v.rows != 1 && v.cols != 1 {
                return Err(format!("parameter '{name}' must be a vector"));
            }
        }
        let a0 = den.data[0];
        if a0 == 0. {
            return Err(
                "parameter 'Denominator' must have a nonzero first coefficient (the z^0 term)"
                    .into(),
            );
        }
        let len = num.len().max(den.len());
        let pad = |v: &[f64]| {
            let mut v = v.to_vec();
            v.resize(len, 0.);
            v
        };
        let mut core = super::linear::transfer_core(vec![pad(&num.data)], pad(&den.data))?;
        let x0 = p.finite("InitialStates")?;
        let n = core.n;
        if !(x0.len() == 1 || x0.len() == n) {
            return Err(format!(
                "parameter 'InitialStates' must be a scalar or a vector of {n} elements (one per state); it has {}",
                x0.len()
            ));
        }
        core.x0 = x0.data.iter().map(|v| v * a0).collect();
        Self::new(p, core)
    }

    /// Discrete Zero-Pole: Zeros, Poles (in z) and Gain.
    pub fn zero_pole(p: &mut Params) -> R<Self> {
        let core = Linear::zero_pole(p)?;
        Self::new(p, core)
    }

    fn feedthrough(&self) -> bool {
        self.core.ports().inputs[0]
    }
}

impl SimBlock for DiscreteLinear {
    fn ports(&self) -> Ports {
        self.core.ports()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.core.dims(inputs)
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.core.start(run)
    }
    fn n_dstates(&self) -> usize {
        self.core.n
    }
    fn init(&mut self, _xc: &mut [f64], xd: &mut [f64]) {
        self.core.init(xd, &mut []);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        self.x.copy_from_slice(c.xd);
        let u = if self.feedthrough() { c.u(0) } else { &[] };
        self.core.output(&self.x, u, c.y(0));
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        self.core.derivative(c.xd, c.u(0), &mut self.next);
        c.xd.copy_from_slice(&self.next);
        Ok(())
    }
}

/// The Discrete-Time Integrator ExternalReset setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reset {
    None,
    Rising,
    Falling,
    Either,
    Level,
    SampledLevel,
}

/// -1, 0 or 1 for the sign of `x`.
fn side(x: f64) -> i8 {
    (x > 0.) as i8 - (x < 0.) as i8
}

impl Reset {
    /// True when the reset signal going from `last` (previous hit) to `now`
    /// resets the state (reference page): rising = negative or zero to
    /// positive, or negative to zero; falling the mirror; either = a change
    /// of side; level = nonzero now or nonzero to zero; sampled level =
    /// nonzero now.
    fn fires(self, last: f64, now: f64) -> bool {
        match self {
            Reset::None => false,
            Reset::Rising => (last < 0. && now >= 0.) || (last == 0. && now > 0.),
            Reset::Falling => (last > 0. && now <= 0.) || (last == 0. && now < 0.),
            Reset::Either => side(last) != side(now),
            Reset::Level => now != 0. || last != 0.,
            Reset::SampledLevel => now != 0.,
        }
    }
}

const DTI_METHODS: [&str; 6] = [
    "Integration: Forward Euler",
    "Integration: Backward Euler",
    "Integration: Trapezoidal",
    "Accumulation: Forward Euler",
    "Accumulation: Backward Euler",
    "Accumulation: Trapezoidal",
];

/// Discrete-Time Integrator. With gain K, period T (1 for the accumulation
/// methods) and the method's share c of T (Forward Euler 0, Backward Euler
/// 1, Trapezoidal 1/2), the reference page's steps are
/// `y(n) = sat(x(n) + K c T u(n))`, `x(n+1) = sat(y(n) + K (1-c) T u(n))`
/// with x(0) = InitialCondition; a reset (second input) sets x(n) back to
/// the initial condition in the step it fires. The saturation port shows
/// 1 at the upper limit, -1 at the lower and 0 between.
/// Discrete states: the integrator states, then the previous reset value.
pub struct DiscreteIntegrator {
    gain: Signal,
    initial: Signal,
    upper: Signal,
    lower: Signal,
    saturation_port: bool,
    /// c of the method.
    share: f64,
    accumulate: bool,
    reset: Reset,
    rate: SampleTime,
    /// T (1 for accumulation), known after `start`.
    ts: f64,
    /// Time of the previous hit (checks the period of an inherited rate).
    last_hit: Option<f64>,
    width: usize,
}

impl DiscreteIntegrator {
    pub fn new(p: &mut Params) -> R<Self> {
        let method = p.choice("IntegratorMethod", &DTI_METHODS)?;
        let reset = match p.choice(
            "ExternalReset",
            &[
                "none",
                "rising",
                "falling",
                "either",
                "level",
                "sampled level",
            ],
        )? {
            0 => Reset::None,
            1 => Reset::Rising,
            2 => Reset::Falling,
            3 => Reset::Either,
            4 => Reset::Level,
            _ => Reset::SampledLevel,
        };
        p.default_only("InitialConditionSource")?;
        p.default_only("InitialConditionSetting")?;
        p.default_only("ShowStatePort")?;
        let gain = p.finite("gainval")?;
        let initial = p.finite("InitialCondition")?;
        let limit = p.flag("LimitOutput")?;
        let saturation_port = p.flag("ShowSaturationPort")?;
        let unlimited = |v: f64| Signal {
            rows: 1,
            cols: 1,
            data: vec![v],
            im: Vec::new(),
        };
        let (upper, lower) = if limit {
            let upper = p.nonempty("UpperSaturationLimit")?;
            let lower = p.nonempty("LowerSaturationLimit")?;
            if upper.data.iter().chain(&lower.data).any(|v| v.is_nan()) {
                return Err("the saturation limits must not be NaN".into());
            }
            let n = upper.len().max(lower.len());
            if (0..n).any(|i| at(&lower.data, i) > at(&upper.data, i)) {
                return Err(
                    "parameter 'LowerSaturationLimit' must not exceed 'UpperSaturationLimit'"
                        .into(),
                );
            }
            (upper, lower)
        } else {
            (unlimited(f64::INFINITY), unlimited(f64::NEG_INFINITY))
        };
        if saturation_port && !limit {
            return Err(
                "the saturation port ('ShowSaturationPort' = 'on') needs 'LimitOutput' = 'on'"
                    .into(),
            );
        }
        let rate = discrete_rate(p)?;
        // Fix round fa (R8): in a triggered subsystem an integration method
        // takes 'Auto' as 'Output' (y = IC at the first trigger) and T as the
        // time since the previous trigger (Discrete-Time Integrator page);
        // neither is built, so refuse instead of integrating with the step.
        let triggered = p
            .rec
            .attrs
            .iter()
            .any(|(name, spec)| name == "p1.Gate" && spec.contains("trigger:"));
        if triggered && method < 3 {
            return Err("Discrete-Time Integrator: an integration method inside a triggered subsystem is not supported yet (use an accumulation method)".into());
        }
        Ok(Self {
            gain,
            initial,
            upper,
            lower,
            saturation_port,
            share: [0., 1., 0.5][method % 3],
            accumulate: method >= 3,
            reset,
            rate,
            ts: 1.,
            last_hit: None,
            width: 1,
        })
    }

    fn sat(&self, v: f64, i: usize) -> f64 {
        v.min(at(&self.upper.data, i)).max(at(&self.lower.data, i))
    }

    fn resets(&self, c: &Ctx) -> bool {
        self.reset != Reset::None && self.reset.fires(c.xd[self.width], at(c.u(1), 0))
    }

    /// The unlimited output `x + K c T u` of element i and the state it
    /// starts from.
    fn raw(&self, c: &Ctx, u: &[f64], reset: bool, i: usize) -> f64 {
        let x = if reset {
            at(&self.initial.data, i)
        } else {
            c.xd[i]
        };
        x + at(&self.gain.data, i) * self.share * self.ts * at(u, i)
    }
}

impl SimBlock for DiscreteIntegrator {
    fn ports(&self) -> Ports {
        let mut inputs = vec![self.share != 0.];
        if self.reset != Reset::None {
            inputs.push(true);
        }
        Ports::new(&inputs, 1 + usize::from(self.saturation_port))
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let u = inputs.first().copied().unwrap_or(Dims::SCALAR);
        let dims = common_dims(
            &[&self.gain, &self.initial, &self.upper, &self.lower],
            true,
            &[u],
        )?;
        if self.reset != Reset::None && !inputs.get(1).copied().unwrap_or(Dims::SCALAR).is_scalar()
        {
            return Err("the reset input must be a scalar".into());
        }
        self.width = dims.len();
        Ok(vec![dims; 1 + usize::from(self.saturation_port)])
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.ts = if self.accumulate {
            1.
        } else {
            discrete_period(self.rate, run, "Discrete-Time Integrator")?
        };
        self.last_hit = None;
        Ok(())
    }
    fn n_dstates(&self) -> usize {
        self.width + usize::from(self.reset != Reset::None)
    }
    fn init(&mut self, _xc: &mut [f64], xd: &mut [f64]) {
        for (i, x) in xd.iter_mut().enumerate().take(self.width) {
            *x = self.sat(at(&self.initial.data, i), i);
        }
        if self.reset != Reset::None {
            xd[self.width] = 0.;
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = if self.share != 0. { c.u(0) } else { &[] };
        let reset = self.resets(c);
        for i in 0..self.width {
            let v = self.raw(c, u, reset, i);
            let y = self.sat(v, i);
            c.y(0)[i] = y;
            if self.saturation_port {
                c.y(1)[i] = if v >= at(&self.upper.data, i) {
                    1.
                } else if v <= at(&self.lower.data, i) {
                    -1.
                } else {
                    0.
                };
            }
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        if self.rate == SampleTime::Inherited && !self.accumulate {
            if let Some(last) = self.last_hit {
                let spacing = c.t - last;
                if (spacing - self.ts).abs() > 1e-9 * self.ts.max(spacing) {
                    return Err(format!(
                        "the inherited sample time resolved to a period of {spacing}, not the fixed step {}; set 'SampleTime' to the block's period",
                        self.ts
                    ));
                }
            }
            self.last_hit = Some(c.t);
        }
        let u = c.u(0);
        let reset = self.resets(c);
        for i in 0..self.width {
            let y = self.sat(self.raw(c, u, reset, i), i);
            let k = at(&self.gain.data, i) * (1. - self.share) * self.ts;
            c.xd[i] = self.sat(y + k * at(u, i), i);
        }
        if self.reset != Reset::None {
            c.xd[self.width] = at(c.u(1), 0);
        }
        Ok(())
    }
}
