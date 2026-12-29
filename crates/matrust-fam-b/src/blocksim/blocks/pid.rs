//! PID Controller (one degree of freedom), continuous or discrete time.
//!
//! Structure (the block reference page's forms), for the error input e:
//! - Parallel: `u = P e + I/s e + D N / (1 + N/s) e`
//! - Ideal: `u = P (e + I/s e + D N / (1 + N/s) e)`
//!
//! Both run as `w = scale * e` (scale = P in the ideal form, else 1), an
//! integrator of `I w` and a derivative filter `d = N (D w - F)` whose state
//! F integrates d; `u = prop * w + integrator + d` (prop = P in the parallel
//! form, 1 in the ideal form). In discrete time each `1/s` is replaced by the
//! chosen method: Forward Euler `Ts/(z-1)`, Backward Euler `Ts z/(z-1)`,
//! Trapezoidal `Ts/2 (z+1)/(z-1)`; with state x such an integrator of v
//! outputs `x + c v` (c = 0, Ts, Ts/2) and then updates `x += Ts v`.
//! With LimitOutput 'on' the sum u is limited, and AntiWindupMode decides what
//! the integrator does meanwhile (see [`Limiter`]). External reset and the
//! external initial conditions are refused until a later piece.
use super::{Params, common_dims};
use crate::blocksim::block::{
    Ctx, Ports, R, RunInfo, SampleTime, SimBlock, ZcControl, choose_modes,
};
use crate::blocksim::signal::{Dims, Signal, at};

const METHODS: [&str; 3] = ["Forward Euler", "Backward Euler", "Trapezoidal"];

/// The discrete-time settings: sample period and the `c` of each integrator.
struct DiscreteTime {
    rate: SampleTime,
    ts: f64,
    c_integrator: f64,
    c_filter: f64,
}

/// What the integrator does while the output stands at a limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Windup {
    /// It goes on integrating.
    None,
    /// Kb times the part cut off by the limit is added to its input.
    BackCalculation,
    /// It stops while the sum lies beyond a limit and its input would drive
    /// the sum further out.
    Clamping,
}

/// The output limits and the anti-windup of a PID block (reference page of
/// the block, "Output Saturation" and "Anti-windup method"). `pre` is the sum
/// of the branches before the limits, `raw` the input I w of the integrator.
///
/// In continuous time the clamping switches at major steps only. A stopped
/// integrator starts again at the limit. Where the zero crossings are located
/// and the sum comes back to the same limit at once (the integrator pushes it
/// out, the other branches pull it back), the next start is a small band
/// inside the limit: else the block would switch without end.
pub(super) struct Limiter {
    upper: Signal,
    lower: Signal,
    kb: Signal,
    windup: Windup,
    zero_cross: bool,
    latched: bool,
    /// Per element: 1 at the upper limit, -1 at the lower one, 0 between.
    side: Vec<i8>,
    /// The limit at which clamping has stopped the integrator, else 0.
    held: Vec<i8>,
    /// The limit at which it started again and which the sum has not left by
    /// two bands yet, else 0.
    near: Vec<i8>,
    /// It was stopped at the limit it had just left: it waits for the band.
    banded: Vec<bool>,
}

impl Limiter {
    /// None with LimitOutput 'off'; the other parameters then do nothing.
    pub fn new(p: &mut Params, has_i: bool) -> R<Option<Self>> {
        if !p.flag("LimitOutput")? {
            return Ok(None);
        }
        let upper = p.nonempty("UpperSaturationLimit")?;
        let lower = p.nonempty("LowerSaturationLimit")?;
        common_dims(&[&upper, &lower], true, &[])?;
        let n = upper.len().max(lower.len());
        let unordered = |i: usize| {
            let (lo, hi) = (at(&lower.data, i), at(&upper.data, i));
            lo > hi || lo.is_nan() || hi.is_nan()
        };
        if (0..n).any(unordered) {
            return Err("the lower saturation limit must not exceed the upper one".into());
        }
        let mode = p.choice("AntiWindupMode", &["none", "back-calculation", "clamping"])?;
        let windup = match (has_i, mode) {
            (true, 1) => Windup::BackCalculation,
            (true, 2) => Windup::Clamping,
            _ => Windup::None,
        };
        let kb = if windup == Windup::BackCalculation {
            p.finite("Kb")?
        } else {
            Signal {
                rows: 1,
                cols: 1,
                data: vec![0.],
                im: Vec::new(),
            }
        };
        if kb.data.iter().any(|v| *v < 0.) {
            return Err(
                "parameter 'Kb' (back-calculation coefficient) must not be negative".into(),
            );
        }
        Ok(Some(Self {
            upper,
            lower,
            kb,
            windup,
            zero_cross: p.flag("ZeroCross")?,
            latched: false,
            side: Vec::new(),
            held: Vec::new(),
            near: Vec::new(),
            banded: Vec::new(),
        }))
    }
    pub fn params(&self) -> [&Signal; 3] {
        [&self.upper, &self.lower, &self.kb]
    }
    pub fn resize(&mut self, width: usize) {
        self.side = vec![0; width];
        self.held = vec![0; width];
        self.near = vec![0; width];
        self.banded = vec![false; width];
    }
    pub fn locate(&mut self, control: ZcControl) {
        self.latched = control.applies(self.zero_cross);
    }
    pub fn n_zc(&self) -> usize {
        if self.latched { 2 * self.side.len() } else { 0 }
    }
    /// The upper limit (`side` > 0) or the lower one, `bands` bands inwards.
    fn inside(&self, i: usize, side: i8, bands: f64) -> f64 {
        let (lo, hi) = (at(&self.lower.data, i), at(&self.upper.data, i));
        let limit = if side > 0 { hi } else { lo };
        let width = match hi - lo {
            d if d.is_finite() && d > 0. => d,
            _ => limit.abs().max(1.),
        };
        limit - f64::from(side) * bands * 1e-3 * width
    }
    /// The limits at which element `i` changes side now.
    fn edges(&self, i: usize) -> (f64, f64) {
        let (lo, hi) = (at(&self.lower.data, i), at(&self.upper.data, i));
        match self.held[i] {
            side if !self.latched || side == 0 || !self.banded[i] => (lo, hi),
            1 => (lo, self.inside(i, 1, 1.)),
            _ => (self.inside(i, -1, 1.), hi),
        }
    }
    fn side_of(&self, i: usize, pre: f64) -> i8 {
        let (lo, hi) = self.edges(i);
        if pre > hi {
            1
        } else if pre < lo {
            -1
        } else {
            0
        }
    }
    /// The limited output.
    pub fn output(&mut self, c: &Ctx, i: usize, pre: f64) -> f64 {
        if choose_modes(c, self.latched) {
            self.side[i] = self.side_of(i, pre);
        }
        self.limited(i, pre)
    }
    fn limited(&self, i: usize, pre: f64) -> f64 {
        match self.side[i] {
            1 => at(&self.upper.data, i),
            -1 => at(&self.lower.data, i),
            _ => pre,
        }
    }
    /// Continuous time: the input of the integrator.
    pub fn integrand(&self, i: usize, pre: f64, raw: f64) -> f64 {
        match self.windup {
            Windup::BackCalculation => raw + at(&self.kb.data, i) * (self.limited(i, pre) - pre),
            Windup::Clamping if self.held[i] != 0 => 0.,
            _ => raw,
        }
    }
    /// Continuous time, at a major step: stops or releases the integrator.
    pub fn hold(&mut self, i: usize, pre: f64, raw: f64) {
        if self.windup == Windup::Clamping {
            let side = self.side_of(i, pre);
            let outwards = f64::from(side) * raw > 0.;
            if outwards {
                if self.held[i] != side {
                    self.banded[i] = self.near[i] == side;
                }
                self.held[i] = side;
                return;
            }
            if self.held[i] != 0 {
                self.near[i] = if side == 0 { self.held[i] } else { 0 };
                self.held[i] = 0;
            }
            let near = self.near[i];
            if near != 0 && f64::from(near) * (self.inside(i, near, 2.) - pre) > 0. {
                self.near[i] = 0;
            }
        }
    }
    pub fn zero_crossings(&self, i: usize, pre: f64, z: &mut [f64]) {
        let (lo, hi) = self.edges(i);
        z[2 * i] = pre - hi;
        z[2 * i + 1] = pre - lo;
    }
    /// Discrete time, an integrator with the output `x + c v`: the sum and
    /// the integrator input v, where `free` is the sum for v = raw.
    fn sample(&self, i: usize, free: f64, c: f64, raw: f64) -> (f64, f64) {
        let (lo, hi) = (at(&self.lower.data, i), at(&self.upper.data, i));
        let limit = if free > hi {
            hi
        } else if free < lo {
            lo
        } else {
            return (free, raw);
        };
        match self.windup {
            Windup::None => (free, raw),
            // The sum contains the correction: pre = free + c Kb (limit - pre).
            Windup::BackCalculation => {
                let kb = at(&self.kb.data, i);
                let pre = (free + c * kb * limit) / (1. + c * kb);
                (pre, raw + kb * (limit - pre))
            }
            Windup::Clamping if (free > hi) == (raw > 0.) => (free, 0.),
            Windup::Clamping => (free, raw),
        }
    }
}

pub struct Pid {
    /// Gain on e before the branches (P in the ideal form).
    scale: Signal,
    /// Proportional gain on w.
    prop: Signal,
    ki: Signal,
    kd: Signal,
    n: Signal,
    x0_integrator: Signal,
    x0_filter: Signal,
    has_i: bool,
    has_d: bool,
    feedthrough: bool,
    discrete: Option<DiscreteTime>,
    limiter: Option<Limiter>,
    width: usize,
    /// Fix round fa (R7): the resolved discrete period (an inherited -1
    /// takes its source's period, not the solver step).
    period: Option<f64>,
}

fn method_c(p: &Params, name: &str, ts: f64) -> R<f64> {
    Ok(match p.choice(name, &METHODS)? {
        0 => 0.,
        1 => ts,
        _ => ts / 2.,
    })
}

impl Pid {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("ExternalReset")?;
        p.default_only("InitialConditionSource")?;
        if !p.flag("UseFilter")? {
            return Err(
                "an unfiltered derivative ('UseFilter' = 'off') is not supported yet (only 'on')"
                    .into(),
            );
        }
        let controller = p.choice("Controller", &["P", "I", "PI", "PD", "PID"])?;
        let ideal = p.choice("Form", &["Parallel", "Ideal"])? == 1;
        let continuous = p.choice("TimeDomain", &["Continuous-time", "Discrete-time"])? == 0;
        let has_p = matches!(controller, 0 | 2 | 3 | 4);
        let has_i = matches!(controller, 1 | 2 | 4);
        let has_d = matches!(controller, 3 | 4);
        let gain = |p: &mut Params, name: &str, used: bool| -> R<Signal> {
            if used {
                p.finite(name)
            } else {
                Ok(Signal {
                    rows: 1,
                    cols: 1,
                    data: vec![0.],
                    im: Vec::new(),
                })
            }
        };
        let one = Signal {
            rows: 1,
            cols: 1,
            data: vec![1.],
            im: Vec::new(),
        };
        let kp = gain(p, "P", has_p)?;
        let ki = gain(p, "I", has_i)?;
        let kd = gain(p, "D", has_d)?;
        let n = gain(p, "N", has_d)?;
        if has_d && n.data.iter().any(|v| *v <= 0.) {
            return Err("parameter 'N' (filter coefficient) must be positive".into());
        }
        let x0_integrator = gain(p, "InitialConditionForIntegrator", has_i)?;
        let x0_filter = gain(p, "InitialConditionForFilter", has_d)?;
        // The ideal form scales every branch by P; a controller without a
        // proportional term has no P to scale with.
        let (scale, prop) = match (ideal && has_p, has_p) {
            (true, _) => (kp, one),
            (false, true) => (one, kp),
            (false, false) => (
                one,
                Signal {
                    rows: 1,
                    cols: 1,
                    data: vec![0.],
                    im: Vec::new(),
                },
            ),
        };
        let discrete = if continuous {
            None
        } else {
            let rate = p.sample_time("SampleTime")?;
            // -1 takes the fixed step of the run (set in `start`).
            let ts = match rate {
                SampleTime::Discrete { period, .. } => period,
                SampleTime::Inherited => 1.,
                _ => {
                    return Err(
                        "parameter 'SampleTime' of a discrete-time PID Controller must be a positive period"
                            .into(),
                    );
                }
            };
            Some(DiscreteTime {
                rate,
                ts,
                c_integrator: method_c(p, "IntegratorMethod", ts)?,
                c_filter: method_c(p, "FilterMethod", ts)?,
            })
        };
        let feedthrough = has_p
            || has_d
            || discrete
                .as_ref()
                .is_some_and(|d| has_i && d.c_integrator != 0.);
        let limiter = Limiter::new(p, has_i)?;
        Ok(Self {
            scale,
            prop,
            ki,
            kd,
            n,
            x0_integrator,
            x0_filter,
            has_i,
            has_d,
            feedthrough,
            discrete,
            limiter,
            width: 1,
            period: None,
        })
    }

    fn n_states(&self) -> usize {
        self.width * (usize::from(self.has_i) + usize::from(self.has_d))
    }

    /// Where the filter states start.
    fn filter_at(&self) -> usize {
        if self.has_i { self.width } else { 0 }
    }

    /// `w` of element i.
    fn w(&self, u: &[f64], i: usize) -> f64 {
        if self.feedthrough || self.has_i {
            at(&self.scale.data, i) * at(u, i)
        } else {
            0.
        }
    }

    /// The filter output d of element i for filter state f.
    fn filter(&self, w: f64, f: f64, i: usize) -> f64 {
        let n = at(&self.n.data, i);
        let c = self.discrete.as_ref().map_or(0., |d| d.c_filter);
        n * (at(&self.kd.data, i) * w - f) / (1. + n * c)
    }

    /// For element `i` with the input `w` and the block's states `x`: the sum
    /// of the branches before the limits, the input of the integrator and the
    /// input of the filter state.
    fn branches(&self, w: f64, x: &[f64], i: usize) -> (f64, f64, f64) {
        let ci = self.discrete.as_ref().map_or(0., |d| d.c_integrator);
        let raw = at(&self.ki.data, i) * w;
        let mut pre = at(&self.prop.data, i) * w;
        if self.has_i {
            pre += x[i] + ci * raw;
        }
        let mut d = 0.;
        if self.has_d {
            d = self.filter(w, x[self.filter_at() + i], i);
            pre += d;
        }
        match &self.limiter {
            Some(l) if self.discrete.is_some() => {
                let (pre, v) = l.sample(i, pre, ci, raw);
                (pre, v, d)
            }
            Some(l) => (pre, l.integrand(i, pre, raw), d),
            None => (pre, raw, d),
        }
    }
}

impl SimBlock for Pid {
    fn ports(&self) -> Ports {
        Ports::new(&[self.feedthrough], 1)
    }
    fn sample_time(&self) -> SampleTime {
        self.discrete
            .as_ref()
            .map_or(SampleTime::Continuous, |d| d.rate)
    }
    fn set_resolved_sample_time(&mut self, own: SampleTime, _inputs: &[SampleTime]) {
        self.period = match own {
            SampleTime::Discrete { period, .. } => Some(period),
            _ => None,
        };
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        let period = self.period;
        if let Some(d) = self.discrete.as_mut() {
            let rate = period.map_or(d.rate, |period| SampleTime::Discrete { period, offset: 0. });
            let ts = super::d2::discrete_period(rate, run, "discrete-time PID Controller")?;
            // The method shares c are multiples of the period.
            d.c_integrator *= ts / d.ts;
            d.c_filter *= ts / d.ts;
            d.ts = ts;
        }
        Ok(())
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let mut params = vec![
            &self.scale,
            &self.prop,
            &self.ki,
            &self.kd,
            &self.n,
            &self.x0_integrator,
            &self.x0_filter,
        ];
        params.extend(self.limiter.iter().flat_map(Limiter::params));
        let dims = common_dims(&params, true, inputs)?;
        self.width = dims.len();
        if let Some(l) = &mut self.limiter {
            l.resize(dims.len());
        }
        Ok(vec![dims])
    }
    fn n_zc(&self) -> usize {
        self.limiter.as_ref().map_or(0, Limiter::n_zc)
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        // A discrete-time controller changes at its samples only.
        if let (Some(l), None) = (&mut self.limiter, &self.discrete) {
            l.locate(control);
        }
    }
    fn n_cstates(&self) -> usize {
        if self.discrete.is_none() {
            self.n_states()
        } else {
            0
        }
    }
    fn n_dstates(&self) -> usize {
        if self.discrete.is_some() {
            self.n_states()
        } else {
            0
        }
    }
    fn init(&mut self, xc: &mut [f64], xd: &mut [f64]) {
        let x = if self.discrete.is_some() { xd } else { xc };
        let f0 = self.filter_at();
        for i in 0..self.width {
            if self.has_i {
                x[i] = at(&self.x0_integrator.data, i);
            }
            if self.has_d {
                x[f0 + i] = at(&self.x0_filter.data, i);
            }
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        // An input without direct feedthrough is not read here.
        let u = if self.feedthrough { c.u(0) } else { &[] };
        for i in 0..self.width {
            let x: &[f64] = if self.discrete.is_some() { c.xd } else { c.xc };
            let w = if self.feedthrough { self.w(u, i) } else { 0. };
            let mut out = self.branches(w, x, i).0;
            if let Some(l) = &mut self.limiter {
                out = l.output(c, i, out);
            }
            c.y(0)[i] = out;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let f0 = self.filter_at();
        let Some(ts) = self.discrete.as_ref().map(|d| d.ts) else {
            for i in 0..self.width {
                let w = self.w(u, i);
                let pre = self.branches(w, c.xc, i).0;
                if let Some(l) = &mut self.limiter {
                    l.hold(i, pre, at(&self.ki.data, i) * w);
                }
            }
            return Ok(());
        };
        for i in 0..self.width {
            let (_, v, d) = self.branches(self.w(u, i), c.xd, i);
            if self.has_i {
                c.xd[i] += ts * v;
            }
            if self.has_d {
                c.xd[f0 + i] += ts * d;
            }
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let u = c.u(0);
        for i in 0..self.width {
            let pre = self.branches(self.w(u, i), c.xc, i).0;
            if let Some(l) = &self.limiter {
                l.zero_crossings(i, pre, z);
            }
        }
        Ok(())
    }
    fn derivatives(&mut self, c: &mut Ctx, dx: &mut [f64]) -> R<()> {
        let u = c.u(0);
        let f0 = self.filter_at();
        for i in 0..self.width {
            let (_, v, d) = self.branches(self.w(u, i), c.xc, i);
            if self.has_i {
                dx[i] = v;
            }
            if self.has_d {
                dx[f0 + i] = d;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{block, output};
    use super::*;

    const PATH: &str = "simulink/Continuous/PID Controller";

    #[test]
    fn states_and_feedthrough_follow_the_controller_type() {
        let mut b = block(PATH, &[]).unwrap();
        b.dims(&[Dims::SCALAR]).unwrap();
        // PID: integrator and filter.
        assert_eq!((b.n_cstates(), b.n_dstates()), (2, 0));
        assert_eq!(b.ports().inputs, [true]);
        let mut b = block(PATH, &[("Controller", "I")]).unwrap();
        b.dims(&[Dims::Vector(3)]).unwrap();
        assert_eq!(b.n_cstates(), 3);
        assert_eq!(b.ports().inputs, [false]);
        let b = block(
            PATH,
            &[
                ("Controller", "I"),
                ("TimeDomain", "Discrete-time"),
                ("SampleTime", "0.1"),
                ("IntegratorMethod", "Backward Euler"),
            ],
        )
        .unwrap();
        assert_eq!(b.ports().inputs, [true]);
        assert_eq!(
            b.sample_time(),
            SampleTime::Discrete {
                period: 0.1,
                offset: 0.
            }
        );
    }

    #[test]
    fn ideal_form_scales_every_branch_by_p() {
        // Zero states: parallel u = (P + D N) e, ideal u = P (1 + D N) e.
        let set = [("P", "2"), ("D", "0.5"), ("N", "10")];
        let mut b = block(PATH, &set).unwrap();
        assert_eq!(output(b.as_mut(), 0., &[&[1.]]), [2. + 5.]);
        let mut b = block(PATH, &[set[0], set[1], set[2], ("Form", "Ideal")]).unwrap();
        assert_eq!(output(b.as_mut(), 0., &[&[1.]]), [2. * (1. + 5.)]);
    }

    #[test]
    fn options_of_a_later_piece_are_refused() {
        for (name, value, text) in [
            ("ExternalReset", "rising", "not supported yet"),
            ("UseFilter", "off", "not supported yet"),
        ] {
            let e = block(PATH, &[(name, value)]).err().unwrap();
            assert!(e.contains(text), "{e}");
        }
        let e = block(PATH, &[("N", "0")]).err().unwrap();
        assert!(e.contains("'N'"), "{e}");
    }
}
