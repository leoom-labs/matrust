//! Stage 2 c1: the Continuous blocks Second-Order Integrator, Variable Time
//! Delay, Variable Transport Delay, PID Controller (2DOF), Descriptor
//! State-Space and First Order Hold. Behaviour follows each block's public
//! reference page; the options a later piece adds are refused by name.
use super::linear::transport_delay_sample;
use super::pid::Limiter;
use super::{Params, common_dims};
use crate::blocksim::block::{
    Ctx, Ports, R, RunInfo, SampleTime, SimBlock, ZcControl, reached, whole_steps,
};
use crate::blocksim::signal::{Dims, Signal, at};
use std::collections::VecDeque;

fn scalar_signal(v: f64) -> Signal {
    Signal {
        rows: 1,
        cols: 1,
        data: vec![v],
        im: Vec::new(),
    }
}

/// A parameter that must be 'off' until a later piece supports it.
fn off_only(p: &Params, name: &str, what: &str) -> R<()> {
    if p.flag(name)? {
        return Err(format!(
            "{what} ('{name}' = 'on') is not supported yet for the {} block",
            p.rec.block_type
        ));
    }
    Ok(())
}

/// Second-Order Integrator: `x'' = u` with the states x and dx/dt; output 1
/// is x, output 2 is dx/dt (ShowOutput 'both'). Neither output depends on
/// the input within the step. Limits, wrapping, external initial conditions
/// and reset are refused (not supported yet).
pub struct SecondOrderIntegrator {
    x0: Signal,
    v0: Signal,
    width: usize,
    dims: Dims,
}

impl SecondOrderIntegrator {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("ICSourceX")?;
        p.default_only("ICSourceDXDT")?;
        p.default_only("ExternalReset")?;
        p.default_only("ShowOutput")?;
        off_only(p, "LimitX", "a limited x")?;
        off_only(p, "LimitDXDT", "a limited dx/dt")?;
        off_only(p, "WrapX", "a wrapped x")?;
        p.flag("ZeroCross")?;
        p.flag("ReinitDXDTwhenXreachesSaturation")?;
        let x0 = p.finite("ICX")?;
        let v0 = p.finite("ICDXDT")?;
        Ok(Self {
            x0,
            v0,
            width: 1,
            dims: Dims::SCALAR,
        })
    }
}

impl SimBlock for SecondOrderIntegrator {
    fn ports(&self) -> Ports {
        Ports::new(&[false], 2)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        self.dims = common_dims(&[&self.x0, &self.v0], true, inputs)?;
        self.width = self.dims.len();
        Ok(vec![self.dims; 2])
    }
    fn n_cstates(&self) -> usize {
        2 * self.width
    }
    fn init(&mut self, xc: &mut [f64], _xd: &mut [f64]) {
        let w = self.width;
        for i in 0..w {
            xc[i] = at(&self.x0.data, i);
            xc[w + i] = at(&self.v0.data, i);
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let w = self.width;
        let x = c.xc;
        c.y(0).copy_from_slice(&x[..w]);
        c.y(1).copy_from_slice(&x[w..2 * w]);
        Ok(())
    }
    fn derivatives(&mut self, c: &mut Ctx, dx: &mut [f64]) -> R<()> {
        let w = self.width;
        let u = c.u(0);
        for i in 0..w {
            dx[i] = c.xc[w + i];
            dx[w + i] = at(u, i);
        }
        Ok(())
    }
}

/// Variable Time Delay and Variable Transport Delay (one BlockType, the
/// VariableDelayType setting picks the mode). Input 1 is the signal u,
/// input 2 the delay. The inputs at the major steps are kept and read back
/// linearly interpolated, as the Transport Delay block does.
/// - Time delay: `y(t) = u(t - d(t))` with d the delay input now.
/// - Transport delay (the reference page): input 2 is the instantaneous
///   delay ti and `y(t) = u(t - td(t))` with `int_{t-td}^{t} 1/ti = 1`. A
///   continuous state per element integrates `z' = 1/ti`; each stored input
///   keeps its z, and the output reads u where `z = z(t) - 1`.
///
/// The delay is clamped to [0, MaximumDelay]. InitialOutput is the output
/// until the first input reaches the output. With ZeroDelay 'off' a zero
/// delay reads the newest stored input; with 'on' the signal input is
/// direct feedthrough and a zero delay passes it through.
pub struct VariableDelay {
    transport: bool,
    max_delay: f64,
    initial: Signal,
    points: usize,
    fixed_buffer: bool,
    zero_delay: bool,
    width: usize,
    start: f64,
    limit: usize,
    times: VecDeque<f64>,
    /// `width` input values per time.
    values: VecDeque<f64>,
    /// Transport delay: the state z of each element at each stored time.
    zs: Vec<VecDeque<f64>>,
}

impl VariableDelay {
    pub fn new(p: &mut Params) -> R<Self> {
        let transport = p.choice(
            "VariableDelayType",
            &["Variable time delay", "Variable transport delay"],
        )? == 1;
        let max_delay = p.scalar("MaximumDelay")?;
        if !(max_delay.is_finite() && max_delay > 0.) {
            return Err("parameter 'MaximumDelay' must be a positive finite number".into());
        }
        let initial = p.finite("InitialOutput")?;
        let points = p.scalar("MaximumPoints")?;
        if !(points >= 1. && points.fract() == 0. && points <= 1e9) {
            return Err("parameter 'MaximumPoints' must be a positive whole number".into());
        }
        let fixed_buffer = p.flag("FixedBuffer")?;
        let zero_delay = p.flag("ZeroDelay")?;
        // Used by linearization only.
        p.flag("TransDelayFeedthrough")?;
        let pade = p.scalar("PadeOrder")?;
        if !(pade >= 0. && pade.fract() == 0.) {
            return Err("parameter 'PadeOrder' must be a nonnegative whole number".into());
        }
        Ok(Self {
            transport,
            max_delay,
            initial,
            points: points as usize,
            fixed_buffer,
            zero_delay,
            width: 1,
            start: 0.,
            limit: usize::MAX,
            times: VecDeque::new(),
            values: VecDeque::new(),
            zs: Vec::new(),
        })
    }

    /// The delay input clamped to [0, MaximumDelay].
    fn clamp(&self, d: f64) -> R<f64> {
        if d.is_nan() {
            return Err("the delay input is NaN".into());
        }
        Ok(d.clamp(0., self.max_delay))
    }

    fn drop_oldest(&mut self) {
        let w = self.width;
        self.times.pop_front();
        self.values.drain(..w);
        for z in &mut self.zs {
            z.pop_front();
        }
    }
}

impl SimBlock for VariableDelay {
    fn ports(&self) -> Ports {
        if self.transport {
            Ports::new(&[self.zero_delay, self.zero_delay], 1)
        } else {
            Ports::new(&[self.zero_delay, true], 1)
        }
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.initial], true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn n_cstates(&self) -> usize {
        if self.transport { self.width } else { 0 }
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.start = run.start;
        self.limit = run.max_log_values;
        Ok(())
    }
    fn init(&mut self, xc: &mut [f64], _xd: &mut [f64]) {
        xc.fill(0.);
        let keep = self.points.min(1 << 16);
        self.times = VecDeque::with_capacity(keep);
        self.values = VecDeque::with_capacity(keep.saturating_mul(self.width));
        self.zs = if self.transport {
            vec![VecDeque::with_capacity(keep); self.width]
        } else {
            Vec::new()
        };
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let t = c.t;
        let w = self.width;
        let u = if self.zero_delay { c.u(0) } else { &[] };
        // The delay input is read now in the time-delay mode, and in the
        // transport mode only to pass a zero delay through (ZeroDelay 'on').
        let d = if !self.transport || self.zero_delay {
            c.u(1)
        } else {
            &[][..]
        };
        let mut y = vec![0.; w];
        for (i, yi) in y.iter_mut().enumerate() {
            let value = |k: usize| self.values[k * w + i];
            *yi = if self.transport {
                // z is dimensionless (the unit "length" is 1): an absolute
                // tolerance decides whether the first input has arrived.
                let zs = &self.zs[i];
                let target = c.xc[i] - 1.;
                if self.zero_delay && self.clamp(at(d, i))? == 0. {
                    at(u, i)
                } else if zs.front().is_none_or(|z0| target < z0 - 1e-12) {
                    at(&self.initial.data, i)
                } else {
                    // Past the newest stored z the delay is shorter than the
                    // time since that sample: read the newest input.
                    transport_delay_sample(zs, value, target.min(*zs.back().unwrap()))
                }
            } else {
                let tau = self.clamp(at(d, i))?;
                if tau == 0. && self.zero_delay {
                    at(u, i)
                } else if self.times.is_empty() || !reached(t - tau, self.start) {
                    at(&self.initial.data, i)
                } else {
                    transport_delay_sample(&self.times, value, t - tau)
                }
            };
        }
        c.y(0).copy_from_slice(&y);
        Ok(())
    }
    fn derivatives(&mut self, c: &mut Ctx, dx: &mut [f64]) -> R<()> {
        // z' = 1/ti; a zero delay input is floored at a tiny fraction of
        // MaximumDelay so z stays finite (the delay is then ~0).
        let d = c.u(1);
        let floor = 1e-9 * self.max_delay;
        for (i, x) in dx.iter_mut().enumerate() {
            *x = 1. / self.clamp(at(d, i))?.max(floor);
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let (u, d) = (c.u(0), c.u(1));
        let w = self.width;
        for i in 0..if self.transport { w } else { 0 } {
            self.clamp(at(d, i))?;
        }
        if self.times.back() == Some(&c.t) {
            // A second major step at the same time: keep the newest input.
            let base = self.values.len() - w;
            for i in 0..w {
                self.values[base + i] = at(u, i);
            }
            for (i, z) in self.zs.iter_mut().enumerate() {
                *z.back_mut().unwrap() = c.xc[i];
            }
        } else {
            self.times.push_back(c.t);
            self.values.extend((0..w).map(|i| at(u, i)));
            for (i, z) in self.zs.iter_mut().enumerate() {
                z.push_back(c.xc[i]);
            }
        }
        // Samples older than the one before the oldest time still read are
        // never needed; keep three for the extrapolation of a short delay.
        while self.times.len() > 3 {
            let stale = if self.transport {
                // z only grows, so later reads are at z >= newest z - 1.
                self.zs.iter().all(|z| z[1] <= z[z.len() - 1] - 1.)
            } else {
                self.times[1] <= c.t - self.max_delay
            };
            if !stale {
                break;
            }
            self.drop_oldest();
        }
        if self.fixed_buffer {
            while self.times.len() > self.points {
                self.drop_oldest();
            }
        }
        if self.values.len().saturating_mul(2) > self.limit {
            return Err(format!(
                "the delay buffer holds more than {} values (the workspace memory budget); use a larger step or a shorter MaximumDelay",
                self.limit
            ));
        }
        Ok(())
    }
}

/// PID Controller (2DOF), continuous time. Inputs: the reference r and the
/// measured output y. Parallel form (the reference page):
/// `u = P (b r - y) + I/s (r - y) + D N / (1 + N/s) (c r - y)`; the ideal form
/// multiplies all three branches by P. As in the 1-DOF block the integrator
/// state integrates `I w_i` and the filter state F integrates
/// `d = N (D w_d - F)`, with `w_i = scale (r - y)`, `w_d = scale (c r - y)`
/// and scale = P in the ideal form. Output limits and anti-windup as in the
/// 1-DOF block ([`Limiter`]). Discrete time, external reset and external
/// initial conditions are refused.
pub struct Pid2dof {
    scale: Signal,
    prop: Signal,
    b: Signal,
    c: Signal,
    ki: Signal,
    kd: Signal,
    n: Signal,
    x0_integrator: Signal,
    x0_filter: Signal,
    has_i: bool,
    has_d: bool,
    feedthrough: bool,
    limiter: Option<Limiter>,
    width: usize,
}

impl Pid2dof {
    pub fn new(p: &mut Params) -> R<Self> {
        if p.choice("TimeDomain", &["Continuous-time", "Discrete-time"])? == 1 {
            return Err(
                "a discrete-time PID Controller (2DOF) is not supported yet (only 'Continuous-time')"
                    .into(),
            );
        }
        p.default_only("ExternalReset")?;
        p.default_only("InitialConditionSource")?;
        if !p.flag("UseFilter")? {
            return Err(
                "an unfiltered derivative ('UseFilter' = 'off') is not supported yet (only 'on')"
                    .into(),
            );
        }
        for method in ["IntegratorMethod", "FilterMethod"] {
            p.choice(method, &["Forward Euler", "Backward Euler", "Trapezoidal"])?;
        }
        let controller = p.choice("Controller", &["P", "I", "PI", "PD", "PID"])?;
        let ideal = p.choice("Form", &["Parallel", "Ideal"])? == 1;
        let has_p = matches!(controller, 0 | 2 | 3 | 4);
        let has_i = matches!(controller, 1 | 2 | 4);
        let has_d = matches!(controller, 3 | 4);
        let gain = |p: &mut Params, name: &str, used: bool, default: f64| -> R<Signal> {
            if used {
                p.finite(name)
            } else {
                Ok(scalar_signal(default))
            }
        };
        let kp = gain(p, "P", has_p, 0.)?;
        let ki = gain(p, "I", has_i, 0.)?;
        let kd = gain(p, "D", has_d, 0.)?;
        let n = gain(p, "N", has_d, 0.)?;
        if has_d && n.data.iter().any(|v| *v <= 0.) {
            return Err("parameter 'N' (filter coefficient) must be positive".into());
        }
        let b = gain(p, "b", has_p, 1.)?;
        let c = gain(p, "c", has_d, 1.)?;
        let x0_integrator = gain(p, "InitialConditionForIntegrator", has_i, 0.)?;
        let x0_filter = gain(p, "InitialConditionForFilter", has_d, 0.)?;
        let (scale, prop) = match (ideal && has_p, has_p) {
            (true, _) => (kp, scalar_signal(1.)),
            (false, true) => (scalar_signal(1.), kp),
            (false, false) => (scalar_signal(1.), scalar_signal(0.)),
        };
        Ok(Self {
            scale,
            prop,
            b,
            c,
            ki,
            kd,
            n,
            x0_integrator,
            x0_filter,
            has_i,
            has_d,
            feedthrough: has_p || has_d,
            limiter: Limiter::new(p, has_i)?,
            width: 1,
        })
    }

    fn filter_at(&self) -> usize {
        if self.has_i { self.width } else { 0 }
    }

    /// For element `i` with the inputs `r` and `y` and the states `x`: the
    /// sum of the branches before the limits, the input of the integrator
    /// before the anti-windup and the input of the filter state.
    fn branches(&self, (r, y): (f64, f64), x: &[f64], i: usize) -> (f64, f64, f64) {
        let s = at(&self.scale.data, i);
        let mut pre = if self.has_i { x[i] } else { 0. };
        pre += at(&self.prop.data, i) * s * (at(&self.b.data, i) * r - y);
        let mut d = 0.;
        if self.has_d {
            let wd = s * (at(&self.c.data, i) * r - y);
            d = at(&self.n.data, i) * (at(&self.kd.data, i) * wd - x[self.filter_at() + i]);
            pre += d;
        }
        (pre, at(&self.ki.data, i) * s * (r - y), d)
    }
}

impl SimBlock for Pid2dof {
    fn ports(&self) -> Ports {
        Ports::new(&[self.feedthrough, self.feedthrough], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let mut params = vec![
            &self.scale,
            &self.prop,
            &self.b,
            &self.c,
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
        if let Some(l) = &mut self.limiter {
            l.locate(control);
        }
    }
    fn n_cstates(&self) -> usize {
        self.width * (usize::from(self.has_i) + usize::from(self.has_d))
    }
    fn init(&mut self, xc: &mut [f64], _xd: &mut [f64]) {
        let (w, f) = (self.width, self.filter_at());
        for i in 0..w {
            if self.has_i {
                xc[i] = at(&self.x0_integrator.data, i);
            }
            if self.has_d {
                xc[f + i] = at(&self.x0_filter.data, i);
            }
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (r, y, x) = if self.feedthrough {
            (c.u(0), c.u(1), c.xc)
        } else {
            (&[0.][..], &[0.][..], c.xc)
        };
        for i in 0..self.width {
            let mut out = self.branches((at(r, i), at(y, i)), x, i).0;
            if let Some(l) = &mut self.limiter {
                out = l.output(c, i, out);
            }
            c.y(0)[i] = out;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let (r, y) = (c.u(0), c.u(1));
        for i in 0..self.width {
            let (pre, raw, _) = self.branches((at(r, i), at(y, i)), c.xc, i);
            if let Some(l) = &mut self.limiter {
                l.hold(i, pre, raw);
            }
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let (r, y) = (c.u(0), c.u(1));
        for i in 0..self.width {
            let pre = self.branches((at(r, i), at(y, i)), c.xc, i).0;
            if let Some(l) = &self.limiter {
                l.zero_crossings(i, pre, z);
            }
        }
        Ok(())
    }
    fn derivatives(&mut self, c: &mut Ctx, dx: &mut [f64]) -> R<()> {
        let (w, f) = (self.width, self.filter_at());
        let (r, y) = (c.u(0), c.u(1));
        for i in 0..w {
            let (pre, raw, d) = self.branches((at(r, i), at(y, i)), c.xc, i);
            if self.has_i {
                dx[i] = match &self.limiter {
                    Some(l) => l.integrand(i, pre, raw),
                    None => raw,
                };
            }
            if self.has_d {
                dx[f + i] = d;
            }
        }
        Ok(())
    }
}

/// Descriptor State-Space: `E x' = A x + B u`, `y = C x + D u`. A
/// nonsingular E is factored once (LU with partial pivoting) and the block
/// integrates `x' = (E\A) x + (E\B) u`; a singular E (a differential-algebraic
/// system) is refused (not supported yet).
pub struct DescriptorStateSpace {
    n: usize,
    m: usize,
    r: usize,
    /// E\A, n-by-n, column-major.
    a: Vec<f64>,
    /// E\B, n-by-m, column-major.
    b: Vec<f64>,
    c: Vec<f64>,
    d: Vec<f64>,
    x0: Vec<f64>,
    feedthrough: bool,
    width: usize,
}

fn size(s: &Signal) -> String {
    format!("{}-by-{}", s.rows, s.cols)
}

impl DescriptorStateSpace {
    pub fn new(p: &mut Params) -> R<Self> {
        let mut get = |name: &str| -> R<Signal> {
            let v = p.value(name)?;
            if v.data.iter().any(|x| !x.is_finite()) {
                return Err(format!("parameter '{name}' must be finite"));
            }
            Ok(v)
        };
        let (a, b, c, d, e) = (get("A")?, get("B")?, get("C")?, get("D")?, get("E")?);
        let x0 = get("InitialCondition")?;
        if a.rows != a.cols {
            return Err(format!(
                "the A matrix must be square; it is {} (A is n-by-n for n states)",
                size(&a)
            ));
        }
        let n = a.rows;
        if e.rows != n || e.cols != n {
            return Err(format!(
                "the E matrix must be {n}-by-{n}, as A is; it is {}",
                size(&e)
            ));
        }
        let (m, r) = if n == 0 {
            if !b.is_empty() || !c.is_empty() {
                return Err(
                    "with an empty A matrix (no states) B and C must be empty too".to_string(),
                );
            }
            (d.cols, d.rows)
        } else {
            if b.rows != n {
                return Err(format!(
                    "the B matrix must have {n} rows, as A has; it is {}",
                    size(&b)
                ));
            }
            if c.cols != n {
                return Err(format!(
                    "the C matrix must have {n} columns, as A has; it is {}",
                    size(&c)
                ));
            }
            (b.cols, c.rows)
        };
        if m == 0 || r == 0 {
            return Err(format!(
                "the system has {m} inputs and {r} outputs; it needs at least one of each (B is n-by-m, C r-by-n, D r-by-m)"
            ));
        }
        if d.rows != r || d.cols != m {
            return Err(format!(
                "the D matrix must be {r}-by-{m} (outputs by inputs, from C and B); it is {}",
                size(&d)
            ));
        }
        if !(x0.len() == n || (x0.len() == 1 && n > 0) || (x0.is_empty() && n == 0)) {
            return Err(format!(
                "parameter 'InitialCondition' must be a scalar or a vector of {n} elements (one per state); it has {}",
                x0.len()
            ));
        }
        let (ea, eb) = if n == 0 {
            (Vec::new(), Vec::new())
        } else {
            let em = nalgebra::DMatrix::from_column_slice(n, n, &e.data);
            let lu = em.lu();
            let u = lu.u();
            let biggest = u
                .diagonal()
                .amax()
                .max(e.data.iter().fold(0., |s, x| s.max(x.abs())));
            let smallest = u
                .diagonal()
                .iter()
                .fold(f64::INFINITY, |s, x| s.min(x.abs()));
            if smallest.partial_cmp(&(n as f64 * f64::EPSILON * biggest))
                != Some(std::cmp::Ordering::Greater)
            {
                return Err(
                    "the E matrix is singular (a differential-algebraic system); only a nonsingular E is supported yet"
                        .into(),
                );
            }
            let solve = |rhs: &Signal| -> R<Vec<f64>> {
                let mut x = nalgebra::DMatrix::from_column_slice(rhs.rows, rhs.cols, &rhs.data);
                if !lu.solve_mut(&mut x) {
                    return Err("the E matrix is singular".into());
                }
                Ok(x.as_slice().to_vec())
            };
            (solve(&a)?, solve(&b)?)
        };
        Ok(Self {
            n,
            m,
            r,
            feedthrough: d.data.iter().any(|v| *v != 0.),
            a: ea,
            b: eb,
            c: c.data,
            d: d.data,
            x0: x0.data,
            width: m,
        })
    }
}

impl SimBlock for DescriptorStateSpace {
    fn ports(&self) -> Ports {
        Ports::new(&[self.feedthrough], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let width = inputs.first().map_or(1, |d| d.len());
        if width != self.m && width != 1 {
            return Err(format!(
                "the input width is {width}; it must equal the number of inputs of the system, {} (the columns of B)",
                self.m
            ));
        }
        self.width = width;
        Ok(vec![Dims::Vector(self.r)])
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        if self.width != self.m {
            return Err(format!(
                "the input width is {}; it must equal the number of inputs of the system, {} (the columns of B)",
                self.width, self.m
            ));
        }
        Ok(())
    }
    fn n_cstates(&self) -> usize {
        self.n
    }
    fn init(&mut self, xc: &mut [f64], _xd: &mut [f64]) {
        for (i, x) in xc.iter_mut().enumerate() {
            *x = at(&self.x0, i);
        }
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let (n, m, r) = (self.n, self.m, self.r);
        let x = c.xc;
        let u = if self.feedthrough { c.u(0) } else { &[] };
        let mut y = vec![0.; r];
        for (k, yk) in y.iter_mut().enumerate() {
            let mut v = 0.;
            for (j, &xj) in x.iter().enumerate().take(n) {
                v += self.c[j * r + k] * xj;
            }
            if self.feedthrough {
                for j in 0..m {
                    v += self.d[j * r + k] * at(u, j);
                }
            }
            *yk = v;
        }
        c.y(0).copy_from_slice(&y);
        Ok(())
    }
    fn derivatives(&mut self, c: &mut Ctx, dx: &mut [f64]) -> R<()> {
        let (n, m) = (self.n, self.m);
        let (x, u) = (c.xc, c.u(0));
        dx.fill(0.);
        for (j, &xj) in x.iter().enumerate().take(n) {
            for (i, d) in dx.iter_mut().enumerate() {
                *d += self.a[j * n + i] * xj;
            }
        }
        for j in 0..m {
            let uj = at(u, j);
            for (i, d) in dx.iter_mut().enumerate() {
                *d += self.b[j * n + i] * uj;
            }
        }
        Ok(())
    }
}

/// First Order Hold: samples the input at its sample hits t_k (period Ts)
/// and between samples extrapolates the line through the last two samples:
/// `y(t) = u_k + (t - t_k) (u_k - u_{k-1}) / Ts` for `t_k <= t < t_k + Ts`;
/// at the first sample the slope is 0 (u_{-1} = u_0). Until the time exceeds
/// the first sample hit the output is InitialOutput (page). SampleTime -1
/// (the default) takes Ts and the offset from the discrete input (the
/// current block; a continuous input is refused as AllowContinuousInput
/// 'off'); a positive SampleTime is the legacy form (hits from the start
/// time). The output is continuous in time; a variable-step run ends a step
/// at each sample time.
///
/// Fix round fa (R11): the SampleTime -1 form is the page's default
/// 'Slow (Avoid Overshoot)' algorithm, `y(t) = M (t - T_k) + C_k` with
/// `C_k = y(T_k)` (continuous at each hit) and the slope
/// `M = (u_k - u_{k-1}) / Ts` of the last two samples: no jump and no
/// overshoot. The legacy positive-SampleTime form keeps the extrapolation.
pub struct FirstOrderHold {
    ts: f64,
    /// Hits are at `origin + k * ts`.
    origin: f64,
    /// SampleTime -1: Ts and the offset come from the input (stage 2 q2).
    inherited: bool,
    /// The resolved input sample time (inherited form).
    input: SampleTime,
    ic: Signal,
    width: usize,
    /// Index of the first hit at or after the start time.
    first: i64,
    /// Sample index of `last`.
    k: Option<i64>,
    prev: Vec<f64>,
    last: Vec<f64>,
    /// Slow algorithm (inherited form): the output at the hit of `last`.
    intercept: Vec<f64>,
}

impl FirstOrderHold {
    pub fn new(p: &mut Params) -> R<Self> {
        let ic = p.finite("InitialOutput")?;
        p.default_only("OutputAlgorithm")?;
        p.default_only("ErrorTolerance")?;
        if p.flag("AllowContinuousInput")? {
            return Err(
                "AllowContinuousInput 'on' is not supported yet (the input must be discrete)"
                    .into(),
            );
        }
        let v = p.value("SampleTime")?;
        let (ts, inherited) = match v.data.as_slice() {
            [x] if *x == -1. => (0., true),
            [ts] if ts.is_finite() && *ts > 0. => (*ts, false),
            _ => {
                return Err("parameter 'SampleTime' must be -1 (the input's sample time) or a positive finite sample period (no continuous or offset sample time)".into());
            }
        };
        Ok(Self {
            ts,
            origin: 0.,
            inherited,
            input: SampleTime::Inherited,
            ic,
            width: 1,
            first: 0,
            k: None,
            prev: Vec::new(),
            last: Vec::new(),
            intercept: Vec::new(),
        })
    }

    /// The sample index at time t (with a few ulps of slack).
    fn index(&self, t: f64) -> i64 {
        let r = (t - self.origin) / self.ts;
        (r + 1e-9 * r.abs().max(1.)).floor() as i64
    }

    fn hit_time(&self, k: i64) -> f64 {
        self.origin + k as f64 * self.ts
    }
}

impl SimBlock for FirstOrderHold {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.ic], true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn set_resolved_sample_time(&mut self, _own: SampleTime, inputs: &[SampleTime]) {
        self.input = inputs.first().copied().unwrap_or(SampleTime::Constant);
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        if self.inherited {
            match self.input {
                SampleTime::Discrete { period, offset } => {
                    self.ts = period;
                    self.origin = offset;
                }
                SampleTime::Constant => {
                    return Err("the First Order Hold input must have a discrete sample time; it is constant (inf)".into());
                }
                _ => {
                    return Err("the First Order Hold input must have a discrete sample time; it is continuous (AllowContinuousInput 'off')".into());
                }
            }
        } else {
            self.origin = run.start;
        }
        // Fix round fa (R37): a period below 1e-12 of the largest time
        // cannot be told apart from the next hit (the hit search would not
        // end); refuse it.
        let span = [run.start, run.stop, self.origin]
            .into_iter()
            .filter(|v| v.is_finite())
            .fold(1f64, |m, v| m.max(v.abs()));
        if self.ts < span * 1e-12 {
            return Err(format!(
                "First Order Hold: a sample time of {:e} is not supported (it must be at least 1e-12 of the largest time {span})",
                self.ts
            ));
        }
        if let Some(h) = run.fixed_step
            && whole_steps(self.ts, h).is_none_or(|k| k < 1)
        {
            return Err(format!(
                "the sample time {} is not a whole multiple of the fixed step {h}",
                self.ts
            ));
        }
        let r = (run.start - self.origin) / self.ts;
        self.first = (r - 1e-9 * r.abs().max(1.)).ceil() as i64;
        Ok(())
    }
    fn init(&mut self, _xc: &mut [f64], _xd: &mut [f64]) {
        self.k = None;
        self.prev = vec![0.; self.width];
        self.last = vec![0.; self.width];
        self.intercept = vec![0.; self.width];
    }
    fn time_hits(&self, after: f64) -> Option<f64> {
        let mut k = self.index(after).saturating_add(1);
        for _ in 0..4 {
            if self.hit_time(k) > after {
                return Some(self.hit_time(k));
            }
            k = k.saturating_add(1);
        }
        None
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let w = self.width;
        if c.major {
            let k = self.index(c.t);
            let at_hit =
                reached(c.t, self.hit_time(k)) && (c.t - self.hit_time(k)).abs() <= 1e-9 * self.ts;
            let u = c.u(0);
            match self.k {
                // No sample before the first hit.
                _ if k < self.first => {}
                None => {
                    for i in 0..w {
                        self.prev[i] = at(u, i);
                        self.last[i] = at(u, i);
                        // Slow: InitialOutput up to the first hit.
                        self.intercept[i] = at(&self.ic.data, i);
                    }
                    self.k = Some(k);
                }
                Some(old) if k > old => {
                    let elapsed = (k - old) as f64;
                    for i in 0..w {
                        // Slow: the previous segment's value at this hit.
                        self.intercept[i] += elapsed * (self.last[i] - self.prev[i]);
                        self.prev[i] = self.last[i];
                        self.last[i] = at(u, i);
                    }
                    self.k = Some(k);
                }
                Some(old) if k == old && at_hit => {
                    // A second major step at the sample time: the newest input.
                    for i in 0..w {
                        self.last[i] = at(u, i);
                    }
                    if k == 0 {
                        self.prev.copy_from_slice(&self.last);
                    }
                }
                _ => {}
            }
        }
        // InitialOutput until the time exceeds the first sample hit.
        let first = self.hit_time(self.first);
        let Some(k) = self.k.filter(|_| c.t - first > 1e-9 * self.ts) else {
            let ic = &self.ic.data;
            for (i, y) in c.y(0).iter_mut().enumerate() {
                *y = at(ic, i);
            }
            return Ok(());
        };
        let s = (c.t - self.hit_time(k)) / self.ts;
        let (prev, last) = (&self.prev, &self.last);
        let base = if self.inherited {
            &self.intercept
        } else {
            last
        };
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = base[i] + s * (last[i] - prev[i]);
        }
        Ok(())
    }
}
