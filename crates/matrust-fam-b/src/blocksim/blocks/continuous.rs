//! Continuous blocks: Integrator with its options (external reset, external
//! initial condition, output limits with a saturation port, wrapped state,
//! state port), per its public reference page
//! (https://www.mathworks.com/help/simulink/slref/integrator.html).
//!
//! Ports, in the order of the page. Inputs: the signal to integrate (no
//! direct feedthrough), the reset signal and the initial condition x0 (both
//! with direct feedthrough). Outputs: the integral, the saturation port and
//! the state port.
//!
//! A reset is decided in the major step that sees the trigger: the output of
//! that step is already the initial condition, the state port (written
//! before every block's outputs) still shows the state from before the reset,
//! and the state itself is rewritten in `update`. In a variable-step run with
//! the crossings located, the solver ends a step where the reset signal
//! changes side and where the state reaches a limit; otherwise the trigger is
//! seen at the first step after it.
use super::{Params, common_dims};
use crate::blocksim::block::{Ctx, Ports, R, SampleTime, SimBlock, ZcControl, choose_modes};
use crate::blocksim::signal::{Dims, Signal, at};

/// The ExternalReset setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reset {
    None,
    Rising,
    Falling,
    Either,
    Level,
    LevelHold,
}

impl Reset {
    /// True when the reset signal going from `last` (the previous major
    /// step) to `now` resets the state:
    /// rising: negative to zero or positive, or zero to positive;
    /// falling: positive to zero or negative, or zero to negative;
    /// a directional edge through zero fires once, on reaching zero;
    /// either: zero to nonzero, nonzero to zero, or a change of sign;
    /// level: nonzero now, or nonzero at the previous step and zero now;
    /// level hold: nonzero now.
    fn fires(self, last: f64, now: f64, last_nonzero: i8) -> bool {
        match self {
            Reset::None => false,
            Reset::Rising => {
                (last < 0. && now >= 0.) || (last == 0. && now > 0. && last_nonzero >= 0)
            }
            Reset::Falling => {
                (last > 0. && now <= 0.) || (last == 0. && now < 0. && last_nonzero <= 0)
            }
            Reset::Either => side_of(last) != side_of(now),
            Reset::Level => now != 0. || last != 0.,
            Reset::LevelHold => now != 0.,
        }
    }

    /// Zero-crossing signals per element of the reset signal.
    fn signals(self) -> usize {
        match self {
            Reset::None => 0,
            Reset::Rising | Reset::Falling => 1,
            Reset::Either | Reset::Level | Reset::LevelHold => 2,
        }
    }
}

/// -1, 0 or 1 for the sign of `x`.
fn side_of(x: f64) -> i8 {
    if x > 0. {
        1
    } else if x < 0. {
        -1
    } else {
        0
    }
}

/// `r` while positive, a negative number otherwise. The signal is never
/// zero, so "not positive" to "positive" (and back) is a change of sign: the
/// solver locates it even when `r` rests on zero first (a signal that starts
/// a step at zero is ignored), and the step it ends is already on the new
/// side.
fn positive_side(r: f64) -> f64 {
    if r > 0. { r } else { r.min(-f64::MIN_POSITIVE) }
}

/// `r` while negative, a positive number otherwise (see [`positive_side`]).
fn negative_side(r: f64) -> f64 {
    if r < 0. { r } else { r.max(f64::MIN_POSITIVE) }
}

/// `x` wrapped into [lo, hi): x - (hi - lo) * floor((x - lo) / (hi - lo)).
fn wrapped(x: f64, lo: f64, hi: f64) -> f64 {
    if x >= lo && x < hi {
        return x;
    }
    let span = hi - lo;
    let y = x - span * ((x - lo) / span).floor();
    // Rounding can land on the upper value, which is the lower one.
    if y >= lo && y < hi { y } else { lo }
}

/// Integrator: the output is the state and the state's derivative is the
/// input. A scalar initial condition (or limit) expands to the width of the
/// input and a scalar input feeds every element of a vector state.
///
/// LimitOutput: the output is the lower limit when the state is at or below
/// it and the upper limit when at or above it; a state that reached a limit
/// is set onto it and stays while the input pushes outward. WrapState: the
/// output is the state wrapped into [lower, upper); the solver integrates
/// the unwrapped state, so a wrap is no discontinuity for it.
pub struct Integrator {
    /// The InitialCondition parameter (internal source).
    initial: Signal,
    /// InitialConditionSource 'external': the x0 input gives the initial
    /// condition, read in the first step and at every reset.
    external: bool,
    reset: Reset,
    /// (upper, lower) saturation limits.
    limits: Option<(Signal, Signal)>,
    /// (upper, lower) wrap values.
    wrap: Option<(Signal, Signal)>,
    saturation_port: bool,
    state_port: bool,
    zero_cross: bool,
    /// Per-block AbsoluteTolerance (None: 'auto' / -1, inherit model AbsTol).
    abs_tol: Option<Vec<f64>>,
    /// The crossings are located: modes hold through the minor steps.
    latched: bool,
    dims: Dims,
    /// Elements of the reset signal (1 or the width of the state).
    reset_len: usize,
    /// False until the first major step.
    started: bool,
    /// Per element: the reset signal at the previous major step.
    last: Vec<f64>,
    /// Per element: the last nonzero sign, retained through zero samples so
    /// leaving zero cannot repeat an edge already consumed on arrival.
    last_nonzero: Vec<i8>,
    /// Per element: the value the state takes in this step's update.
    pending: Vec<Option<f64>>,
    /// Per element: a 'level' reset is active, the state rests on the
    /// initial condition.
    frozen: Vec<bool>,
    /// Per element: the saturation port value (1 upper, -1 lower, 0 none).
    side: Vec<i8>,
    /// Per element: the state is held on its upper (1) or lower (-1) limit.
    hold: Vec<i8>,
}

impl Integrator {
    pub fn new(p: &mut Params) -> R<Self> {
        let reset = match p.choice(
            "ExternalReset",
            &["none", "rising", "falling", "either", "level", "level hold"],
        )? {
            0 => Reset::None,
            1 => Reset::Rising,
            2 => Reset::Falling,
            3 => Reset::Either,
            4 => Reset::Level,
            _ => Reset::LevelHold,
        };
        let external = p.choice("InitialConditionSource", &["internal", "external"])? == 1;
        // The dialog hides InitialCondition while the source is external.
        let initial = if external {
            Signal::zeros(Dims::SCALAR)
        } else {
            p.finite("InitialCondition")?
        };
        let limits = if p.flag("LimitOutput")? {
            let upper = p.nonempty("UpperSaturationLimit")?;
            let lower = p.nonempty("LowerSaturationLimit")?;
            let dims = common_dims(&[&upper, &lower, &initial], true, &[])?;
            for i in 0..dims.len() {
                let (lo, hi) = (at(&lower.data, i), at(&upper.data, i));
                if lo > hi || lo.is_nan() || hi.is_nan() {
                    return Err(
                        "the lower saturation limit must not exceed the upper saturation limit"
                            .into(),
                    );
                }
                let x0 = at(&initial.data, i);
                if !external && (x0 < lo || x0 > hi) {
                    return Err(outside_limits(x0, lo, hi));
                }
            }
            Some((upper, lower))
        } else {
            None
        };
        let wrap = if p.flag("WrapState")? {
            if limits.is_some() {
                return Err(
                    "LimitOutput and WrapState cannot both be 'on': a wrapped state has no saturation limits"
                        .into(),
                );
            }
            let upper = p.finite("WrappedStateUpperValue")?;
            let lower = p.finite("WrappedStateLowerValue")?;
            let dims = common_dims(&[&upper, &lower], true, &[])?;
            if (0..dims.len()).any(|i| at(&lower.data, i) >= at(&upper.data, i)) {
                return Err(
                    "the wrapped state upper value must be greater than the wrapped state lower value"
                        .into(),
                );
            }
            Some((upper, lower))
        } else {
            None
        };
        // IgnoreLimit acts on linearization only.
        p.flag("IgnoreLimit")?;
        let abs_tol = if p
            .text("AbsoluteTolerance")?
            .trim()
            .eq_ignore_ascii_case("auto")
        {
            None
        } else {
            let sig = p.finite("AbsoluteTolerance")?;
            if sig.data == [-1.] {
                None
            } else if sig.data.is_empty()
                || sig
                    .data
                    .iter()
                    .any(|x| x.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater))
            {
                return Err(
                    "parameter 'AbsoluteTolerance' must be 'auto', -1, or positive finite values"
                        .into(),
                );
            } else {
                Some(sig.data)
            }
        };
        Ok(Self {
            dims: Dims::of_param(initial.rows, initial.cols, true),
            initial,
            external,
            reset,
            limits,
            wrap,
            saturation_port: p.flag("ShowSaturationPort")?,
            state_port: p.flag("ShowStatePort")?,
            zero_cross: p.flag("ZeroCross")?,
            abs_tol,
            latched: false,
            reset_len: 1,
            started: false,
            last: Vec::new(),
            last_nonzero: Vec::new(),
            pending: Vec::new(),
            frozen: Vec::new(),
            side: Vec::new(),
            hold: Vec::new(),
        })
    }

    fn width(&self) -> usize {
        self.dims.len()
    }

    /// Index of the x0 input.
    fn x0_input(&self) -> usize {
        1 + usize::from(self.reset != Reset::None)
    }

    /// (lower, upper) saturation limits of element `i`.
    fn limits_of(&self, i: usize) -> Option<(f64, f64)> {
        self.limits
            .as_ref()
            .map(|(upper, lower)| (at(&lower.data, i), at(&upper.data, i)))
    }

    /// What the output shows for state value `x` of element `i`: limited,
    /// wrapped, or as it is.
    fn shown(&self, i: usize, x: f64) -> f64 {
        if let Some((lo, hi)) = self.limits_of(i) {
            x.max(lo).min(hi)
        } else if let Some((upper, lower)) = &self.wrap {
            wrapped(x, at(&lower.data, i), at(&upper.data, i))
        } else {
            x
        }
    }

    /// The initial condition of element `i` in this step.
    fn initial_of(&self, c: &Ctx, i: usize) -> R<f64> {
        if !self.external {
            return Ok(at(&self.initial.data, i));
        }
        let x0 = at(c.u(self.x0_input()), i);
        match self.limits_of(i) {
            Some((lo, hi)) if x0 < lo || x0 > hi => Err(outside_limits(x0, lo, hi)),
            _ => Ok(x0),
        }
    }

    /// Zero-crossing signals of the reset input.
    fn reset_signals(&self) -> usize {
        self.reset.signals() * self.reset_len
    }

    fn resize(&mut self) {
        let n = self.width();
        self.started = false;
        self.last = vec![0.; n];
        self.last_nonzero = vec![0; n];
        self.pending = vec![None; n];
        self.frozen = vec![false; n];
        self.side = vec![0; n];
        self.hold = vec![0; n];
    }
}

fn outside_limits(x0: f64, lo: f64, hi: f64) -> String {
    format!("the initial condition ({x0}) must be within the saturation limits [{lo}, {hi}]")
}

impl SimBlock for Integrator {
    fn ports(&self) -> Ports {
        let mut inputs = vec![false];
        if self.reset != Reset::None {
            inputs.push(true);
        }
        if self.external {
            inputs.push(true);
        }
        let outputs = 1 + usize::from(self.saturation_port) + usize::from(self.state_port);
        Ports::new(&inputs, outputs).with_state_outputs(usize::from(self.state_port))
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let mut params: Vec<&Signal> = Vec::new();
        if !self.external {
            params.push(&self.initial);
        }
        for (upper, lower) in self.limits.iter().chain(&self.wrap) {
            params.push(upper);
            params.push(lower);
        }
        // A reset signal wider than the input widens the state: each element
        // then has its own reset.
        self.dims = common_dims(&params, true, inputs)?;
        self.reset_len = match (self.reset, inputs.get(1)) {
            (Reset::None, _) | (_, None) => 1,
            (_, Some(d)) => d.len().max(1),
        };
        self.resize();
        if let Some(tol) = &self.abs_tol
            && tol.len() != 1
            && tol.len() != self.width()
        {
            return Err(format!(
                "parameter 'AbsoluteTolerance' must be a scalar or have one value per state ({}); it has {}",
                self.width(),
                tol.len()
            ));
        }
        Ok(vec![self.dims; self.ports().outputs])
    }
    fn n_cstates(&self) -> usize {
        self.width()
    }
    fn abs_tol(&self) -> Option<&[f64]> {
        self.abs_tol.as_deref()
    }
    fn n_zc(&self) -> usize {
        if !self.latched {
            return 0;
        }
        let per_element = if self.limits.is_some() { 3 } else { 0 };
        self.reset_signals() + per_element * self.width()
    }
    fn zc_direction(&self, i: usize) -> i8 {
        let resets = self.reset_signals();
        if i < resets {
            return match self.reset {
                Reset::Rising => 1,
                Reset::Falling => -1,
                _ => 0,
            };
        }
        // Per element: reaching the upper limit (rising), reaching the lower
        // limit (falling), leaving a limit (either).
        match (i - resets) % 3 {
            0 => 1,
            1 => -1,
            _ => 0,
        }
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.latched = control.applies(self.zero_cross)
            && (self.reset != Reset::None || self.limits.is_some());
    }
    fn init(&mut self, xc: &mut [f64], _xd: &mut [f64]) {
        // An external initial condition arrives in the first step; the state
        // is 0 until then.
        for (i, x) in xc.iter_mut().enumerate() {
            *x = if self.external {
                0.
            } else {
                at(&self.initial.data, i)
            };
        }
        self.resize();
    }
    fn state_outputs(&mut self, c: &mut Ctx) -> R<()> {
        if !self.state_port {
            return Ok(());
        }
        let (x, port) = (c.xc, 1 + usize::from(self.saturation_port));
        for (i, y) in c.y(port).iter_mut().enumerate() {
            *y = self.shown(i, at(x, i));
        }
        Ok(())
    }
    #[allow(clippy::needless_range_loop)]
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (x, n) = (c.xc, self.width());
        if c.major {
            let first = !self.started;
            self.started = true;
            let r = if self.reset == Reset::None {
                &[][..]
            } else {
                c.u(1)
            };
            for i in 0..n {
                let mut fire = first && self.external;
                if self.reset != Reset::None {
                    let now = at(r, i);
                    // The first step has no step before it: no edge.
                    let last = if first { now } else { self.last[i] };
                    fire |= self.reset.fires(last, now, self.last_nonzero[i]);
                    self.last[i] = now;
                    if now != 0. {
                        self.last_nonzero[i] = side_of(now);
                    }
                    self.frozen[i] = self.reset == Reset::Level && now != 0.;
                }
                self.pending[i] = if fire {
                    Some(self.initial_of(c, i)?)
                } else {
                    None
                };
            }
        }
        let choose = choose_modes(c, self.latched);
        let major = c.major;
        let mut side = std::mem::take(&mut self.side);
        for i in 0..n {
            let state = at(x, i);
            let value = match self.pending[i] {
                Some(x0) if major => x0,
                _ => state,
            };
            if choose {
                side[i] = match self.limits_of(i) {
                    Some((_, hi)) if value >= hi => 1,
                    Some((lo, _)) if value <= lo => -1,
                    _ => 0,
                };
            }
            let y = self.shown(i, value);
            c.y(0)[i] = y;
            if self.saturation_port {
                c.y(1)[i] = f64::from(side[i]);
            }
        }
        self.side = side;
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let (x, u) = (c.xc, c.u(0));
        for i in 0..self.width() {
            let state = at(x, i);
            let mut next = self.pending[i].take().unwrap_or(state);
            if let Some((lo, hi)) = self.limits_of(i) {
                // A state that reached a limit sits on it, and stays while
                // the input does not pull it back inside.
                next = next.max(lo).min(hi);
                let rate = at(u, i);
                self.hold[i] = if next >= hi && rate >= 0. {
                    1
                } else if next <= lo && rate <= 0. {
                    -1
                } else {
                    0
                };
            }
            if next != state
                && let Some(slot) = c.xc_reset().get_mut(i)
            {
                *slot = next;
            }
        }
        Ok(())
    }
    fn derivatives(&mut self, c: &mut Ctx, dx: &mut [f64]) -> R<()> {
        let (x, u) = (c.xc, c.u(0));
        let r = if self.reset == Reset::Level && !self.latched {
            c.u(1)
        } else {
            &[][..]
        };
        for (i, d) in dx.iter_mut().enumerate() {
            let rate = at(u, i);
            let frozen = if self.latched || self.reset != Reset::Level {
                self.frozen[i]
            } else {
                at(r, i) != 0.
            };
            let held = match self.limits_of(i) {
                Some(_) if self.latched => self.hold[i] != 0,
                Some((lo, hi)) => {
                    let state = at(x, i);
                    (state >= hi && rate > 0.) || (state <= lo && rate < 0.)
                }
                None => false,
            };
            *d = if frozen || held { 0. } else { rate };
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let per = self.reset.signals();
        let resets = self.reset_signals();
        if per > 0 {
            let r = c.u(1);
            for k in 0..self.reset_len {
                let now = at(r, k);
                // Count arrival at zero from the triggering side as crossed.
                // Retain that boundary through zero samples, so continuing
                // across zero cannot locate the same directional edge twice.
                // Both helpers stay nonzero even when the signal rests at zero.
                z[per * k] = match self.reset {
                    Reset::Rising if self.last_nonzero[k] < 0 => negative_side(now),
                    Reset::Falling if self.last_nonzero[k] <= 0 => negative_side(now),
                    _ => positive_side(now),
                };
                if per == 2 {
                    z[per * k + 1] = negative_side(now);
                }
            }
        }
        if self.limits.is_none() {
            return Ok(());
        }
        let (x, u) = (c.xc, c.u(0));
        for i in 0..self.width() {
            let (lo, hi) = self
                .limits_of(i)
                .unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
            let (state, rate) = (at(x, i), at(u, i));
            let z = &mut z[resets + 3 * i..resets + 3 * i + 3];
            // Reaching a limit: never zero, a state on the limit has reached
            // it. An infinite limit is never reached.
            z[0] = if hi == f64::INFINITY {
                -1.
            } else if state >= hi {
                (state - hi).max(f64::MIN_POSITIVE)
            } else {
                state - hi
            };
            z[1] = if lo == f64::NEG_INFINITY {
                1.
            } else if state <= lo {
                (state - lo).min(-f64::MIN_POSITIVE)
            } else {
                state - lo
            };
            // Leaving a limit: the input turns inward.
            z[2] = match self.hold[i] {
                1 => negative_side(rate),
                -1 => positive_side(rate),
                _ => 1.,
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::block;
    use super::*;

    const PATH: &str = "simulink/Continuous/Integrator";

    /// A block with its states and the signals on its input ports.
    struct Rig {
        block: Box<dyn SimBlock>,
        xc: Vec<f64>,
        outs: Vec<Signal>,
    }

    impl Rig {
        fn new(path: &str, set: &[(&str, &str)], inputs: &[Dims]) -> Self {
            let mut block = block(path, set).unwrap();
            let outs: Vec<Signal> = block
                .dims(inputs)
                .unwrap()
                .iter()
                .map(|d| Signal::zeros(*d))
                .collect();
            let mut xc = vec![0.; block.n_cstates()];
            block.init(&mut xc, &mut []);
            Self { block, xc, outs }
        }

        fn store(inputs: &[&[f64]]) -> (Vec<Vec<Signal>>, Vec<(usize, usize)>) {
            let signals = inputs
                .iter()
                .map(|u| Signal {
                    rows: u.len(),
                    cols: 1,
                    data: u.to_vec(),
                    im: Vec::new(),
                })
                .collect();
            (vec![signals], (0..inputs.len()).map(|i| (0, i)).collect())
        }

        /// One major step with these input signals: state outputs, outputs,
        /// update. Returns the outputs as they were logged.
        fn major(&mut self, inputs: &[&[f64]]) -> Vec<Vec<f64>> {
            let (store, ins) = Self::store(inputs);
            let before = self.xc.clone();
            let mut c = Ctx::new(0., true, &before, &mut [], &store, &ins, &mut self.outs);
            self.block.state_outputs(&mut c).unwrap();
            self.block.outputs(&mut c).unwrap();
            let logged = self.outs.iter().map(|s| s.data.clone()).collect();
            let mut next = before.clone();
            let mut c =
                Ctx::new(0., true, &before, &mut [], &store, &ins, &mut []).with_reset(&mut next);
            self.block.update(&mut c).unwrap();
            self.xc = next;
            logged
        }

        fn derivatives(&mut self, inputs: &[&[f64]]) -> Vec<f64> {
            let (store, ins) = Self::store(inputs);
            let mut dx = vec![0.; self.xc.len()];
            let mut c = Ctx::new(0., false, &self.xc, &mut [], &store, &ins, &mut []);
            self.block.derivatives(&mut c, &mut dx).unwrap();
            dx
        }

        fn zero_crossings(&mut self, inputs: &[&[f64]]) -> Vec<f64> {
            let (store, ins) = Self::store(inputs);
            let mut z = vec![0.; self.block.n_zc()];
            let mut c = Ctx::new(0., false, &self.xc, &mut [], &store, &ins, &mut []);
            self.block.zero_crossings(&mut c, &mut z).unwrap();
            z
        }
    }

    #[test]
    fn the_initial_condition_expands_to_the_input_width() {
        let mut i = block(PATH, &[("InitialCondition", "2")]).unwrap();
        assert_eq!(i.dims(&[Dims::Vector(3)]).unwrap(), [Dims::Vector(3)]);
        assert_eq!(i.n_cstates(), 3);
        let mut xc = [0.; 3];
        i.init(&mut xc, &mut []);
        assert_eq!(xc, [2.; 3]);
        assert_eq!(i.ports().inputs, [false]);
        let mut i = block(PATH, &[("InitialCondition", "[1 2]")]).unwrap();
        assert_eq!(i.dims(&[Dims::SCALAR]).unwrap(), [Dims::Vector(2)]);
        assert!(i.dims(&[Dims::Vector(3)]).is_err());
    }

    // Integrator page, Ports: inputs u, reset, x0 (the last two with direct
    // feedthrough); outputs y, saturation, state.
    #[test]
    fn ports_follow_the_options_in_the_documented_order() {
        let i = block(
            PATH,
            &[
                ("ExternalReset", "rising"),
                ("InitialConditionSource", "external"),
                ("ShowSaturationPort", "on"),
                ("ShowStatePort", "on"),
            ],
        )
        .unwrap();
        let ports = i.ports();
        assert_eq!(ports.inputs, [false, true, true]);
        assert_eq!((ports.outputs, ports.state_outputs), (3, 1));
        let i = block(PATH, &[("InitialConditionSource", "external")]).unwrap();
        assert_eq!(i.ports().inputs, [false, true]);
        assert_eq!(block(PATH, &[]).unwrap().ports(), Ports::new(&[false], 1));
        // The limit values alone change nothing while LimitOutput is off.
        assert!(block(PATH, &[("UpperSaturationLimit", "-5")]).is_ok());
    }

    // Integrator page, External reset: one sentence per trigger type.
    #[test]
    fn reset_triggers_follow_the_documented_edges() {
        let seen = |reset: Reset, signal: &[f64]| -> Vec<bool> {
            let mut last_nonzero = side_of(signal[0]);
            signal
                .windows(2)
                .map(|w| {
                    let fire = reset.fires(w[0], w[1], last_nonzero);
                    if w[1] != 0. {
                        last_nonzero = side_of(w[1]);
                    }
                    fire
                })
                .collect()
        };
        let signal = [0., 1., 1., 0., -1., 0., 2., -2.];
        assert_eq!(
            seen(Reset::Rising, &signal),
            [true, false, false, false, true, false, false]
        );
        assert_eq!(
            seen(Reset::Falling, &signal),
            [false, false, true, false, false, false, true]
        );
        assert_eq!(
            seen(Reset::Either, &signal),
            [true, false, true, true, true, true, true]
        );
        assert_eq!(
            seen(Reset::Level, &signal),
            [true, true, true, true, true, true, true]
        );
        assert_eq!(seen(Reset::Level, &[1., 0., 0.]), [true, false]);
        assert_eq!(
            seen(Reset::LevelHold, &signal),
            [true, true, false, true, false, true, true]
        );
        for (reset, sign) in [(Reset::Rising, 1.), (Reset::Falling, -1.)] {
            assert_eq!(seen(reset, &[-sign, 0., 0., sign]), [true, false, false]);
            assert_eq!(seen(reset, &[0., 0., sign]), [false, true]);
            assert_eq!(seen(reset, &[sign, 0., 0., sign]), [false, false, true]);
            assert_eq!(seen(reset, &[-sign, 0., -sign, 0.]), [true, false, true]);
        }
    }

    // Directional reset history is independent for each element. At zero,
    // its crossing signal is already on the side that the next edge can use.
    #[test]
    fn directional_resets_retain_each_elements_nonzero_side() {
        for (direction, sign) in [("rising", 1.), ("falling", -1.)] {
            let mut rig = Rig::new(
                PATH,
                &[("ExternalReset", direction)],
                &[Dims::SCALAR, Dims::Vector(4)],
            );
            rig.block.locate_zero_crossings(ZcControl::Local);
            rig.major(&[&[1.], &[0., -sign, sign, 0.]]);
            rig.xc.fill(5.);
            assert_eq!(rig.major(&[&[1.], &[0., 0., 0., sign]]), [[5., 0., 5., 0.]]);
            let expected = [-sign, sign, -sign, -sign];
            for _ in 0..2 {
                let z = rig.zero_crossings(&[&[1.], &[0.; 4]]);
                for (value, side) in z.iter().zip(expected) {
                    assert_eq!(value.signum(), side);
                    assert_ne!(*value, 0.);
                }
            }
            rig.xc.fill(7.);
            assert_eq!(rig.major(&[&[1.], &[sign; 4]]), [[0., 7., 0., 7.]]);
            // A fresh run starts with no edge history.
            rig.block.init(&mut rig.xc, &mut []);
            rig.major(&[&[1.], &[0.; 4]]);
            rig.xc.fill(5.);
            assert_eq!(rig.major(&[&[1.], &[sign; 4]]), [[0.; 4]]);
        }
    }

    // Integrator page, state port: in a step with a reset the output is the
    // initial condition and the state port the value without the reset.
    #[test]
    fn a_reset_step_shows_the_initial_condition_and_the_old_state() {
        let mut rig = Rig::new(
            PATH,
            &[
                ("ExternalReset", "rising"),
                ("InitialConditionSource", "external"),
                ("ShowStatePort", "on"),
            ],
            &[Dims::SCALAR; 3],
        );
        // First step: x0 is loaded; the state port still shows 0.
        assert_eq!(rig.major(&[&[1.], &[0.], &[3.]]), [[3.], [0.]]);
        assert_eq!(rig.xc, [3.]);
        rig.xc = vec![7.];
        assert_eq!(rig.major(&[&[1.], &[0.], &[4.]]), [[7.], [7.]]);
        // Rising edge: output x0, state port the state before the reset.
        assert_eq!(rig.major(&[&[1.], &[1.], &[4.]]), [[4.], [7.]]);
        assert_eq!(rig.xc, [4.]);
        // The signal stays high: no further reset.
        rig.xc = vec![5.];
        assert_eq!(rig.major(&[&[1.], &[1.], &[4.]]), [[5.], [5.]]);
        assert_eq!(rig.derivatives(&[&[2.], &[1.], &[4.]]), [2.]);
    }

    // Integrator page, Limiting the Integral: at or above the upper limit
    // the output is the upper limit (saturation port 1), at or below the
    // lower limit the lower limit (-1); the integral action stops there.
    #[test]
    fn limits_clamp_the_state_and_stop_the_integral() {
        let set = [
            ("LimitOutput", "on"),
            ("UpperSaturationLimit", "2"),
            ("LowerSaturationLimit", "-1"),
            ("ShowSaturationPort", "on"),
        ];
        let mut rig = Rig::new(PATH, &set, &[Dims::SCALAR]);
        assert_eq!(rig.major(&[&[1.]]), [[0.], [0.]]);
        assert_eq!(rig.derivatives(&[&[1.]]), [1.]);
        // A step past the limit: the output is the limit and the state is
        // set onto it.
        rig.xc = vec![2.25];
        assert_eq!(rig.major(&[&[1.]]), [[2.], [1.]]);
        assert_eq!(rig.xc, [2.]);
        assert_eq!(rig.derivatives(&[&[1.]]), [0.]);
        assert_eq!(rig.derivatives(&[&[-1.]]), [-1.]);
        rig.xc = vec![-1.];
        assert_eq!(rig.major(&[&[-3.]]), [[-1.], [-1.]]);
        assert_eq!(rig.derivatives(&[&[-3.]]), [0.]);
        assert_eq!(rig.derivatives(&[&[0.5]]), [0.5]);
        // Located crossings: the mode holds through the minor steps.
        let mut rig = Rig::new(PATH, &set, &[Dims::SCALAR]);
        rig.block.locate_zero_crossings(ZcControl::Local);
        assert_eq!(rig.block.n_zc(), 3);
        assert_eq!(
            (0..3)
                .map(|i| rig.block.zc_direction(i))
                .collect::<Vec<_>>(),
            [1, -1, 0]
        );
        rig.major(&[&[1.]]);
        assert_eq!(rig.zero_crossings(&[&[1.]]), [-2., 1., 1.]);
        rig.xc = vec![2.];
        // On the limit the signal is past zero, never on it.
        assert_eq!(rig.zero_crossings(&[&[1.]]), [f64::MIN_POSITIVE, 3., 1.]);
        assert_eq!(rig.derivatives(&[&[1.]]), [1.]);
        rig.major(&[&[1.]]);
        assert_eq!(rig.derivatives(&[&[1.]]), [0.]);
        // Held on the upper limit: the third signal follows the input.
        assert_eq!(rig.derivatives(&[&[-1.]]), [0.]);
        assert_eq!(rig.zero_crossings(&[&[-1.]])[2], -1.);
        assert_eq!(rig.zero_crossings(&[&[0.]])[2], f64::MIN_POSITIVE);
        rig.major(&[&[-1.]]);
        assert_eq!(rig.derivatives(&[&[-1.]]), [-1.]);
        // The initial condition must be within the limits.
        let e = block(
            PATH,
            &[
                ("LimitOutput", "on"),
                ("UpperSaturationLimit", "2"),
                ("InitialCondition", "3"),
            ],
        )
        .err()
        .unwrap();
        assert!(e.contains("within the saturation limits"), "{e}");
        let e = block(
            PATH,
            &[
                ("LimitOutput", "on"),
                ("UpperSaturationLimit", "-2"),
                ("LowerSaturationLimit", "0"),
                ("InitialCondition", "-1"),
            ],
        )
        .err()
        .unwrap();
        assert!(e.contains("must not exceed"), "{e}");
    }

    // Integrator page, Wrapping Cyclic States:
    // y = x - (xu - xl) * floor((x - xl) / (xu - xl)) outside [xl, xu).
    #[test]
    fn wrapped_states_stay_in_the_half_open_range() {
        use std::f64::consts::PI;
        assert_eq!(wrapped(0.5, 0., 2.), 0.5);
        assert_eq!(wrapped(2., 0., 2.), 0.);
        assert_eq!(wrapped(4.5, 0., 2.), 0.5);
        assert_eq!(wrapped(-0.5, 0., 2.), 1.5);
        assert_eq!(wrapped(-3., -1., 1.), -1.);
        assert!((wrapped(7., -PI, PI) - (7. - 2. * PI)).abs() < 1e-15);
        // A state a rounding error below the range wraps onto its start.
        assert_eq!(wrapped(-1e-17, 0., 2.), 0.);
        let mut rig = Rig::new(
            PATH,
            &[
                ("WrapState", "on"),
                ("WrappedStateUpperValue", "2"),
                ("WrappedStateLowerValue", "0"),
                ("ShowStatePort", "on"),
            ],
            &[Dims::SCALAR],
        );
        rig.xc = vec![4.5];
        assert_eq!(rig.major(&[&[1.]]), [[0.5], [0.5]]);
        // The solver keeps the unwrapped state.
        assert_eq!(rig.xc, [4.5]);
        for set in [
            &[
                ("WrapState", "on"),
                ("WrappedStateUpperValue", "-4"),
                ("WrappedStateLowerValue", "0"),
            ][..],
            &[("WrapState", "on"), ("LimitOutput", "on")][..],
        ] {
            assert!(block(PATH, set).is_err());
        }
    }

    // A 'level' reset rests on the initial condition while the signal is
    // nonzero and resets once more in the step where it returns to zero;
    // 'level hold' resets only while it is nonzero.
    #[test]
    fn level_resets() {
        let mut rig = Rig::new(
            PATH,
            &[("ExternalReset", "level"), ("InitialCondition", "1")],
            &[Dims::SCALAR; 2],
        );
        rig.major(&[&[1.], &[0.]]);
        rig.xc = vec![5.];
        assert_eq!(rig.major(&[&[1.], &[2.]]), [[1.]]);
        assert_eq!(rig.xc, [1.]);
        assert_eq!(rig.derivatives(&[&[1.], &[2.]]), [0.]);
        rig.xc = vec![5.];
        assert_eq!(rig.major(&[&[1.], &[0.]]), [[1.]]);
        assert_eq!(rig.derivatives(&[&[1.], &[0.]]), [1.]);
        rig.xc = vec![5.];
        assert_eq!(rig.major(&[&[1.], &[0.]]), [[5.]]);
        let mut rig = Rig::new(
            PATH,
            &[("ExternalReset", "level hold"), ("InitialCondition", "1")],
            &[Dims::SCALAR; 2],
        );
        rig.major(&[&[1.], &[0.]]);
        rig.xc = vec![5.];
        assert_eq!(rig.major(&[&[1.], &[2.]]), [[1.]]);
        assert_eq!(rig.derivatives(&[&[1.], &[2.]]), [1.]);
        rig.xc = vec![5.];
        assert_eq!(rig.major(&[&[1.], &[0.]]), [[5.]]);
        // Located: two signals per reset element, never zero.
        rig.block.locate_zero_crossings(ZcControl::Local);
        assert_eq!(rig.block.n_zc(), 2);
        assert_eq!(
            rig.zero_crossings(&[&[1.], &[0.]]),
            [-f64::MIN_POSITIVE, f64::MIN_POSITIVE]
        );
        assert_eq!(rig.zero_crossings(&[&[1.], &[-3.]]), [-3., -3.]);
        assert_eq!(rig.zero_crossings(&[&[1.], &[3.]]), [3., 3.]);
    }
}
