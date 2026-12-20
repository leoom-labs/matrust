//! Stage 2 piece d1: the simple discrete blocks. Delay (with its Enabled
//! Delay and Resettable Delay presets), Discrete FIR Filter, Discrete
//! Derivative, Zero-Order Hold, Memory, Tapped Delay, Difference, Transfer
//! Fcn First Order and Transfer Fcn Lead or Lag. Behaviour follows each
//! block's public reference page
//! (https://www.mathworks.com/help/simulink/slref/<block>.html).
use super::{Params, common_dims};
use crate::blocksim::block::{Ctx, Ports, R, RunInfo, SampleTime, SimBlock};
use crate::blocksim::signal::{Dims, Signal, at};

/// Upper bound on the discrete states of one block (delay lengths, taps).
const MAX_STATES: usize = 1 << 24;

/// A discrete sample time or -1; continuous and constant are refused.
fn discrete_rate(p: &mut Params, name: &str) -> R<SampleTime> {
    let rate = p.sample_time(name)?;
    if matches!(
        rate,
        SampleTime::Continuous | SampleTime::Constant | SampleTime::FixedInMinorStep
    ) {
        return Err(format!(
            "parameter '{name}' must be a discrete sample time or -1 (inherited)"
        ));
    }
    Ok(rate)
}

/// A whole number in `min..=max`.
fn whole(p: &mut Params, name: &str, min: f64, max: usize) -> R<usize> {
    let v = p.scalar(name)?;
    if !(v.is_finite() && v.fract() == 0. && v >= min && v <= max as f64) {
        return Err(format!(
            "parameter '{name}' must be a whole number from {min} to {max}, not {v}"
        ));
    }
    Ok(v as usize)
}

fn finite_scalar(p: &mut Params, name: &str) -> R<f64> {
    let v = p.scalar(name)?;
    if !v.is_finite() {
        return Err(format!("parameter '{name}' must be finite"));
    }
    Ok(v)
}

fn bounded(states: usize) -> R<usize> {
    if states > MAX_STATES {
        return Err(format!(
            "the block would need {states} states (more than {MAX_STATES})"
        ));
    }
    Ok(states)
}

/// The Delay ExternalReset setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reset {
    None,
    Rising,
    Falling,
    Either,
    Level,
}

/// -1, 0 or 1 for the sign of `x`.
fn side(x: f64) -> i8 {
    (x > 0.) as i8 - (x < 0.) as i8
}

impl Reset {
    /// True when the reset signal going from `last` (previous hit) to `now`
    /// resets the states: rising = negative to zero or positive, or zero to
    /// positive; falling the mirror; either = any change of side; level =
    /// nonzero now.
    fn fires(self, last: f64, now: f64) -> bool {
        match self {
            Reset::None => false,
            Reset::Rising => (last < 0. && now >= 0.) || (last == 0. && now > 0.),
            Reset::Falling => (last > 0. && now <= 0.) || (last == 0. && now < 0.),
            Reset::Either => side(last) != side(now),
            Reset::Level => now != 0.,
        }
    }
}

/// Delay: `y(k) = u(k - N)` with N = DelayLength, an optional enable input
/// (states hold while it is not positive), an optional external reset (the
/// states return to the initial condition and the output shows it in the
/// reset step) and the initial condition from the dialog or from an input.
/// Inputs in page order: u, [Enable], [External reset], [x0].
pub struct Delay {
    length: usize,
    initial: Signal,
    ic_port: Option<usize>,
    enable_port: Option<usize>,
    reset: Reset,
    reset_port: Option<usize>,
    rate: SampleTime,
    width: usize,
    /// Fix round fa (R5): the resolved rate and the run's start; the output
    /// is 0 before the first sample hit (Delay page, initial output table).
    resolved: SampleTime,
    start: f64,
    /// Fix round fa (R4): the output while disabled is the last enabled
    /// output, 0 before the first enable (Delay page, Enable port).
    held: Vec<f64>,
    enabled_once: bool,
}

impl Delay {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("DelayLengthSource")?;
        let length = whole(p, "DelayLength", 0., MAX_STATES)?;
        let ic_port = p.choice("InitialConditionSource", &["Dialog", "Input port"])? == 1;
        let initial = if ic_port {
            Signal::zeros(Dims::SCALAR)
        } else {
            p.finite("InitialCondition")?
        };
        let reset = match p.choice(
            "ExternalReset",
            &["None", "Rising", "Falling", "Either", "Level", "Level hold"],
        )? {
            0 => Reset::None,
            1 => Reset::Rising,
            2 => Reset::Falling,
            3 => Reset::Either,
            4 => Reset::Level,
            _ => return Err("'ExternalReset' = 'Level hold' is not supported yet".into()),
        };
        let enable = p.flag("ShowEnablePort")?;
        let rate = discrete_rate(p, "SampleTime")?;
        if length == 0 && (reset != Reset::None || enable || ic_port) {
            return Err(
                "a Delay of length 0 cannot have an enable, reset or initial-condition port".into(),
            );
        }
        let mut next = 1;
        let mut port = |on: bool| {
            on.then(|| {
                next += 1;
                next - 1
            })
        };
        let enable_port = port(enable);
        let reset_port = port(reset != Reset::None);
        let ic_port = port(ic_port);
        Ok(Self {
            length,
            width: initial.len(),
            initial,
            ic_port,
            enable_port,
            reset,
            reset_port,
            rate,
            resolved: rate,
            start: 0.,
            held: Vec::new(),
            enabled_once: false,
        })
    }
    /// True before the block's first sample hit at or after the start time
    /// (fix round fa, R5).
    fn before_first_hit(&self, t: f64) -> bool {
        let SampleTime::Discrete { period, offset } = self.resolved else {
            return false;
        };
        let k = ((self.start - offset) / period - 1e-9).ceil().max(0.);
        t < offset + k * period - 1e-9 * period
    }
    /// Index of the previous reset value in the discrete states.
    fn last_reset(&self) -> usize {
        self.length * self.width
    }
    /// Index of the "initial condition not loaded yet" flag (x0 port).
    fn fresh(&self) -> usize {
        self.length * self.width + usize::from(self.reset_port.is_some())
    }
    fn resets(&self, c: &Ctx) -> bool {
        match self.reset_port {
            Some(r) => self.reset.fires(c.xd[self.last_reset()], at(c.u(r), 0)),
            None => false,
        }
    }
    fn reload(&self, c: &Ctx) -> bool {
        self.resets(c) || (self.ic_port.is_some() && c.xd[self.fresh()] != 0.)
    }
    fn ic(&self, c: &Ctx, i: usize) -> f64 {
        match self.ic_port {
            Some(x) => at(c.u(x), i),
            None => at(&self.initial.data, i),
        }
    }
}

impl SimBlock for Delay {
    fn ports(&self) -> Ports {
        let mut inputs = vec![self.length == 0];
        if self.enable_port.is_some() {
            // Fix round fa (R4): the output reads the enable (0 / held
            // while disabled), so the enable has direct feedthrough.
            inputs.push(true);
        }
        if self.reset_port.is_some() {
            inputs.push(true);
        }
        if self.ic_port.is_some() {
            inputs.push(true);
        }
        Ports::new(&inputs, 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn set_resolved_sample_time(&mut self, own: SampleTime, _inputs: &[SampleTime]) {
        self.resolved = own;
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.start = run.start;
        Ok(())
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let u = inputs.first().copied().unwrap_or(Dims::SCALAR);
        let mut dims = common_dims(&[&self.initial], true, &[u])?;
        if let Some(x) = self.ic_port {
            let x0 = inputs.get(x).copied().unwrap_or(Dims::SCALAR);
            dims = crate::blocksim::signal::expand(dims, x0)
                .map_err(|e| format!("input x0 does not match input u: {e}"))?;
        }
        for (port, name) in [
            (self.enable_port, "Enable"),
            (self.reset_port, "External reset"),
        ] {
            if let Some(i) = port
                && !inputs.get(i).copied().unwrap_or(Dims::SCALAR).is_scalar()
            {
                return Err(format!("the {name} input must be a scalar"));
            }
        }
        self.width = dims.len();
        bounded(self.length.saturating_mul(self.width))?;
        Ok(vec![dims])
    }
    fn n_dstates(&self) -> usize {
        self.fresh() + usize::from(self.ic_port.is_some())
    }
    fn init(&mut self, _xc: &mut [f64], xd: &mut [f64]) {
        let n = self.length * self.width;
        for (k, x) in xd.iter_mut().enumerate().take(n) {
            *x = at(&self.initial.data, k % self.width.max(1));
        }
        if self.reset_port.is_some() {
            xd[self.last_reset()] = 0.;
        }
        if self.ic_port.is_some() {
            xd[self.fresh()] = 1.;
        }
        self.held = vec![0.; self.width];
        self.enabled_once = false;
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let w = self.width;
        if self.length == 0 {
            let u = c.u(0);
            for i in 0..w {
                c.y(0)[i] = at(u, i);
            }
            return Ok(());
        }
        let disabled = self.enable_port.is_some_and(|e| at(c.u(e), 0) <= 0.);
        if self.before_first_hit(c.t) || disabled {
            // Zero before the first hit or the first enable, else the
            // last enabled output.
            let held = self.enabled_once && !self.before_first_hit(c.t);
            for i in 0..w {
                c.y(0)[i] = if held { at(&self.held, i) } else { 0. };
            }
            return Ok(());
        }
        let reload = self.reload(c);
        for i in 0..w {
            let v = if reload { self.ic(c, i) } else { c.xd[i] };
            c.y(0)[i] = v;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        if self.length == 0 {
            return Ok(());
        }
        if let Some(e) = self.enable_port
            && at(c.u(e), 0) <= 0.
        {
            return Ok(());
        }
        let (w, n) = (self.width, self.length * self.width);
        if self.enable_port.is_some() {
            // The output of this enabled hit, held while disabled.
            let reload = self.reload(c);
            let held: Vec<f64> = (0..w)
                .map(|i| if reload { self.ic(c, i) } else { c.xd[i] })
                .collect();
            self.held = held;
            self.enabled_once = true;
        }
        if self.reload(c) {
            for k in 0..n {
                let v = self.ic(c, k % w);
                c.xd[k] = v;
            }
        }
        if let Some(r) = self.reset_port {
            let now = at(c.u(r), 0);
            c.xd[self.last_reset()] = now;
        }
        if self.ic_port.is_some() {
            c.xd[self.fresh()] = 0.;
        }
        let u = c.u(0);
        c.xd[..n].rotate_left(w);
        for i in 0..w {
            c.xd[n - w + i] = at(u, i);
        }
        Ok(())
    }
}

/// Discrete FIR Filter (direct form): `y(k) = sum_j b(j) u(k - j)`, one
/// filter per input element; the past inputs start at InitialStates.
pub struct Fir {
    b: Vec<f64>,
    initial: f64,
    rate: SampleTime,
    width: usize,
}

impl Fir {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("CoefSource")?;
        p.default_only("FilterStructure")?;
        let b = p.finite("Coefficients")?;
        let initial = p.finite("InitialStates")?;
        let [initial] = initial.data[..] else {
            return Err("parameter 'InitialStates' must be a scalar (a vector of initial states is not supported yet)".into());
        };
        Ok(Self {
            b: b.data,
            initial,
            rate: discrete_rate(p, "SampleTime")?,
            width: 1,
        })
    }
}

impl SimBlock for Fir {
    fn ports(&self) -> Ports {
        Ports::new(&[self.b[0] != 0. || self.b.len() == 1], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let u = inputs.first().copied().unwrap_or(Dims::SCALAR);
        self.width = u.len();
        bounded((self.b.len() - 1).saturating_mul(self.width))?;
        Ok(vec![u])
    }
    fn n_dstates(&self) -> usize {
        (self.b.len() - 1) * self.width
    }
    fn init(&mut self, _xc: &mut [f64], xd: &mut [f64]) {
        xd.fill(self.initial);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        // xd[j * w + i] = u_i(k - 1 - j).
        let (w, u) = (self.width, c.u(0));
        for i in 0..w {
            let mut y = self.b[0] * at(u, i);
            for (j, b) in self.b[1..].iter().enumerate() {
                y += b * c.xd[j * w + i];
            }
            c.y(0)[i] = y;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let (w, u) = (self.width, c.u(0));
        if c.xd.is_empty() {
            return Ok(());
        }
        c.xd.rotate_right(w);
        for i in 0..w {
            c.xd[i] = at(u, i);
        }
        Ok(())
    }
}

/// Zero-Order Hold: samples its input at its own hits; the solver holds
/// the output between them (and leaves it at 0 before the first hit).
pub struct ZeroOrderHold {
    rate: SampleTime,
}

impl ZeroOrderHold {
    pub fn new(p: &mut Params) -> R<Self> {
        Ok(Self {
            rate: discrete_rate(p, "SampleTime")?,
        })
    }
}

impl SimBlock for ZeroOrderHold {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        Ok(vec![inputs.first().copied().unwrap_or(Dims::SCALAR)])
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = at(u, i);
        }
        Ok(())
    }
}

/// Memory: outputs the input of the previous major step (X0 at first).
/// Without InheritSampleTime it runs at every major step and holds through
/// minor steps.
pub struct Memory {
    initial: Signal,
    rate: SampleTime,
    width: usize,
}

impl Memory {
    pub fn new(p: &mut Params) -> R<Self> {
        let initial = p.finite("X0")?;
        let rate = if p.flag("InheritSampleTime")? {
            SampleTime::Inherited
        } else {
            SampleTime::FixedInMinorStep
        };
        Ok(Self {
            width: initial.len(),
            initial,
            rate,
        })
    }
}

impl SimBlock for Memory {
    fn ports(&self) -> Ports {
        Ports::new(&[false], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.initial], true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn n_dstates(&self) -> usize {
        self.width
    }
    fn init(&mut self, _xc: &mut [f64], xd: &mut [f64]) {
        for (i, x) in xd.iter_mut().enumerate() {
            *x = at(&self.initial.data, i);
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        for i in 0..self.width {
            let x = c.xd[i];
            c.y(0)[i] = x;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        for (i, x) in c.xd.iter_mut().enumerate() {
            *x = at(u, i);
        }
        Ok(())
    }
}

/// Tapped Delay: a scalar input delayed 1..N steps, as one vector ordered
/// oldest or newest first, optionally with the current input.
pub struct TappedDelay {
    taps: usize,
    initial: f64,
    newest_first: bool,
    current: bool,
    rate: SampleTime,
}

impl TappedDelay {
    pub fn new(p: &mut Params) -> R<Self> {
        let initial = finite_scalar(p, "vinit")?;
        let rate = discrete_rate(p, "samptime")?;
        let taps = whole(p, "NumDelays", 1., MAX_STATES)?;
        Ok(Self {
            taps,
            initial,
            newest_first: p.choice("DelayOrder", &["Oldest", "Newest"])? == 1,
            current: p.flag("includeCurrent")?,
            rate,
        })
    }
}

impl SimBlock for TappedDelay {
    fn ports(&self) -> Ports {
        Ports::new(&[self.current], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        if !inputs.first().copied().unwrap_or(Dims::SCALAR).is_scalar() {
            return Err("the Tapped Delay input must be a scalar".into());
        }
        Ok(vec![Dims::Vector(self.taps + usize::from(self.current))])
    }
    fn n_dstates(&self) -> usize {
        self.taps
    }
    fn init(&mut self, _xc: &mut [f64], xd: &mut [f64]) {
        xd.fill(self.initial);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        // xd is oldest first: xd[j] = u(k - N + j).
        let n = self.taps;
        let mut v: Vec<f64> = c.xd[..n].to_vec();
        if self.current {
            v.push(at(c.u(0), 0));
        }
        if self.newest_first {
            v.reverse();
        }
        c.y(0).copy_from_slice(&v);
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let u = at(c.u(0), 0);
        c.xd.rotate_left(1);
        if let Some(last) = c.xd.last_mut() {
            *last = u;
        }
        Ok(())
    }
}

/// The first-order recursions of the masked discrete blocks.
#[derive(Clone, Copy, Debug)]
enum Recursion {
    /// Discrete Derivative: `y = K u / Ts - x`, `x <- K u / Ts`.
    Derivative { gain: f64 },
    /// Difference: `y = u - x`, `x <- u`.
    Difference,
    /// Transfer Fcn First Order `(1 - p) z / (z - p)`:
    /// `y = p x + (1 - p) u`, `x <- y`.
    FirstOrder { pole: f64 },
    /// Transfer Fcn Lead or Lag `(z - z0) / (z - p)`:
    /// `y = p y(k-1) + u - z0 u(k-1)`; states [u(k-1); y(k-1)].
    LeadLag { pole: f64, zero: f64 },
}

/// Discrete Derivative, Difference, Transfer Fcn First Order and Transfer
/// Fcn Lead or Lag: inherited sample time, one recursion per element.
pub struct Recursive {
    kind: Recursion,
    /// Initial values of the (one or two) states per element.
    initial: [f64; 2],
    width: usize,
    /// Discrete Derivative: the fixed step (Ts at the first hit) and the
    /// time of the previous hit (Ts afterwards).
    step: Option<f64>,
    last_hit: Option<f64>,
    /// Fix round fa (R6): the resolved discrete period, Ts of the
    /// Discrete Derivative (an inherited rate included).
    period: Option<f64>,
}

impl Recursive {
    fn with(kind: Recursion, initial: [f64; 2]) -> Self {
        Self {
            kind,
            initial,
            width: 1,
            step: None,
            last_hit: None,
            period: None,
        }
    }
    pub fn derivative(p: &mut Params) -> R<Self> {
        let gain = finite_scalar(p, "gainval")?;
        let ic = finite_scalar(p, "ICPrevScaledInput")?;
        Ok(Self::with(Recursion::Derivative { gain }, [ic, 0.]))
    }
    pub fn difference(p: &mut Params) -> R<Self> {
        let ic = finite_scalar(p, "ICPrevInput")?;
        Ok(Self::with(Recursion::Difference, [ic, 0.]))
    }
    pub fn first_order(p: &mut Params) -> R<Self> {
        let pole = finite_scalar(p, "PoleZ")?;
        let ic = finite_scalar(p, "ICPrevOutput")?;
        Ok(Self::with(Recursion::FirstOrder { pole }, [ic, 0.]))
    }
    pub fn lead_lag(p: &mut Params) -> R<Self> {
        let pole = finite_scalar(p, "PoleZ")?;
        let zero = finite_scalar(p, "ZeroZ")?;
        let u0 = finite_scalar(p, "ICPrevInput")?;
        let y0 = finite_scalar(p, "ICPrevOutput")?;
        Ok(Self::with(Recursion::LeadLag { pole, zero }, [u0, y0]))
    }
    fn per_element(&self) -> usize {
        match self.kind {
            Recursion::LeadLag { .. } => 2,
            _ => 1,
        }
    }
    /// Ts of the current hit: the time since the previous hit, or the
    /// fixed step at the first one.
    fn ts(&self, t: f64) -> R<f64> {
        if let Some(period) = self.period {
            return Ok(period);
        }
        match (self.last_hit, self.step) {
            (Some(last), _) if t > last => Ok(t - last),
            (_, Some(h)) => Ok(h),
            _ => Err("the Discrete Derivative needs a fixed-step solver (Ts is the step between its sample hits)".into()),
        }
    }
    /// Output of element `i` for input `u` with states `xd`.
    fn y(&self, xd: &[f64], i: usize, u: f64, ts: f64) -> f64 {
        let x = xd[i];
        match self.kind {
            Recursion::Derivative { gain } => gain * u / ts - x,
            Recursion::Difference => u - x,
            Recursion::FirstOrder { pole } => pole * x + (1. - pole) * u,
            Recursion::LeadLag { pole, zero } => pole * xd[self.width + i] + u - zero * x,
        }
    }
}

impl SimBlock for Recursive {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Inherited
    }
    fn set_resolved_sample_time(&mut self, own: SampleTime, _inputs: &[SampleTime]) {
        self.period = match own {
            SampleTime::Discrete { period, .. } => Some(period),
            _ => None,
        };
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let u = inputs.first().copied().unwrap_or(Dims::SCALAR);
        self.width = u.len();
        Ok(vec![u])
    }
    fn n_dstates(&self) -> usize {
        self.per_element() * self.width
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.step = run.fixed_step;
        if matches!(self.kind, Recursion::Derivative { .. }) {
            self.ts(run.start)?;
        }
        Ok(())
    }
    fn init(&mut self, _xc: &mut [f64], xd: &mut [f64]) {
        let w = self.width;
        for (k, x) in xd.iter_mut().enumerate() {
            *x = self.initial[k / w.max(1)];
        }
        self.last_hit = None;
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let ts = match self.kind {
            Recursion::Derivative { .. } => self.ts(c.t)?,
            _ => 1.,
        };
        let u = c.u(0);
        for i in 0..self.width {
            let y = self.y(c.xd, i, at(u, i), ts);
            c.y(0)[i] = y;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let w = self.width;
        let u = c.u(0);
        match self.kind {
            Recursion::Derivative { gain } => {
                let ts = self.ts(c.t)?;
                for i in 0..w {
                    c.xd[i] = gain * at(u, i) / ts;
                }
                self.last_hit = Some(c.t);
            }
            Recursion::Difference => {
                for i in 0..w {
                    c.xd[i] = at(u, i);
                }
            }
            Recursion::FirstOrder { .. } => {
                for i in 0..w {
                    let y = self.y(c.xd, i, at(u, i), 1.);
                    c.xd[i] = y;
                }
            }
            Recursion::LeadLag { .. } => {
                for i in 0..w {
                    let y = self.y(c.xd, i, at(u, i), 1.);
                    c.xd[i] = at(u, i);
                    c.xd[w + i] = y;
                }
            }
        }
        Ok(())
    }
}
