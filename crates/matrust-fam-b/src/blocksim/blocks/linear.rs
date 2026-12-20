//! Linear continuous blocks: State-Space, Transfer Fcn and Zero-Pole share
//! one state-space core (`x' = A x + B u`, `y = C x + D u`); Derivative and
//! Transport Delay work on the input history of the major steps.
//!
//! Realisation: a Transfer Fcn (and a Zero-Pole, through its transfer
//! function) is realised in controllable canonical form after the
//! denominator is normalised to a leading 1:
//! `A = [-a1 ... -an; I 0]`, `B = e1`, `C(k,:) = b_k(2:end) - b_k(1) a`,
//! `D(k) = b_k(1)` for numerator row k padded to the denominator's length.
use super::{Params, common_dims};
use crate::blocksim::block::{Ctx, Ports, R, RunInfo, SampleTime, SimBlock, reached};
use crate::blocksim::signal::{Dims, Signal, at};
use std::collections::VecDeque;

/// Highest order of a Transfer Fcn or Zero-Pole block.
pub const MAX_ORDER: usize = 10_000;

/// The state matrix of the core.
enum StateMatrix {
    /// n-by-n, column-major.
    Dense(Vec<f64>),
    /// Controllable canonical form: the first row is `-a`, ones below the
    /// diagonal (O(n) per evaluation).
    Companion(Vec<f64>),
}

/// The shared core: a linear time-invariant system with `n` states, `m`
/// inputs and `r` outputs. Direct feedthrough exactly when D is nonzero.
pub struct Linear {
    pub(super) n: usize,
    m: usize,
    r: usize,
    a: StateMatrix,
    /// n-by-m, column-major.
    b: Vec<f64>,
    /// r-by-n, column-major.
    c: Vec<f64>,
    /// r-by-m, column-major.
    d: Vec<f64>,
    /// Initial states (one value expands to every state).
    pub(super) x0: Vec<f64>,
    feedthrough: bool,
    /// Width of the input after dimension propagation.
    width: usize,
}

fn size(s: &Signal) -> String {
    format!("{}-by-{}", s.rows, s.cols)
}

impl Linear {
    /// State-Space: A, B, C, D and InitialCondition.
    pub fn state_space(p: &mut Params) -> R<Self> {
        let a = p.value("A")?;
        let b = p.value("B")?;
        let c = p.value("C")?;
        let d = p.value("D")?;
        let x0 = p.value("InitialCondition")?;
        for (name, v) in [
            ("A", &a),
            ("B", &b),
            ("C", &c),
            ("D", &d),
            ("InitialCondition", &x0),
        ] {
            if v.data.iter().any(|x| !x.is_finite()) {
                return Err(format!("parameter '{name}' must be finite"));
            }
        }
        if a.rows != a.cols {
            return Err(format!(
                "the A matrix must be square; it is {} (A is n-by-n for n states)",
                size(&a)
            ));
        }
        let n = a.rows;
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
        Ok(Self {
            n,
            m,
            r,
            feedthrough: d.data.iter().any(|v| *v != 0.),
            a: StateMatrix::Dense(a.data),
            b: b.data,
            c: c.data,
            d: d.data,
            x0: x0.data,
            width: m,
        })
    }

    /// Transfer Fcn: Numerator (a row vector, or a matrix with one row per
    /// output) over Denominator (a row vector).
    pub fn transfer_fcn(p: &mut Params) -> R<Self> {
        let num = p.finite("Numerator")?;
        let den = p.finite("Denominator")?;
        if den.rows != 1 && den.cols != 1 {
            return Err(format!(
                "parameter 'Denominator' must be a vector; it is {}",
                size(&den)
            ));
        }
        let rows = (0..num.rows)
            .map(|i| (0..num.cols).map(|j| num.data[i + j * num.rows]).collect())
            .collect();
        transfer_core(rows, den.data)
    }

    /// Zero-Pole: Zeros (a vector, or a matrix with one column per output),
    /// Poles (a vector) and Gain (one element per output).
    pub fn zero_pole(p: &mut Params) -> R<Self> {
        let (zr, zi) = p.complex("Zeros")?;
        let (pr, pi) = p.complex("Poles")?;
        let gain = p.finite("Gain")?;
        for (name, v) in [
            ("Zeros", &zr),
            ("Zeros", &zi),
            ("Poles", &pr),
            ("Poles", &pi),
        ] {
            if v.data.iter().any(|x| !x.is_finite()) {
                return Err(format!("parameter '{name}' must be finite"));
            }
        }
        if !pr.is_empty() && pr.rows != 1 && pr.cols != 1 {
            return Err(format!(
                "parameter 'Poles' must be a vector; it is {}",
                size(&pr)
            ));
        }
        let k = gain.len();
        let pairs = |re: &[f64], im: &[f64]| -> Vec<(f64, f64)> {
            re.iter().zip(im).map(|(r, i)| (*r, *i)).collect()
        };
        let zeros: Vec<Vec<(f64, f64)>> = if zr.is_empty() {
            vec![Vec::new(); k]
        } else if k == 1 && (zr.rows == 1 || zr.cols == 1) {
            vec![pairs(&zr.data, &zi.data)]
        } else if zr.cols == k {
            (0..k)
                .map(|j| {
                    let col = j * zr.rows..(j + 1) * zr.rows;
                    pairs(&zr.data[col.clone()], &zi.data[col])
                })
                .collect()
        } else {
            return Err(format!(
                "parameter 'Zeros' must have one column per element of 'Gain' ({k}); it is {}",
                size(&zr)
            ));
        };
        let den = real_poly(&pairs(&pr.data, &pi.data), "Poles")?;
        let mut rows = Vec::with_capacity(k);
        for (g, z) in gain.data.iter().zip(&zeros) {
            let mut num = real_poly(z, "Zeros")?;
            for v in &mut num {
                *v *= g;
            }
            rows.push(num);
        }
        transfer_core(rows, den)
    }

    /// dx = A x + B u (also the next state of the discrete blocks of d2).
    pub(super) fn derivative(&self, x: &[f64], u: &[f64], dx: &mut [f64]) {
        let n = self.n;
        if n == 0 {
            return;
        }
        match &self.a {
            StateMatrix::Dense(a) => {
                dx.fill(0.);
                for (j, col) in a.chunks_exact(n).enumerate() {
                    let xj = x[j];
                    if xj != 0. {
                        for (d, aij) in dx.iter_mut().zip(col) {
                            *d += aij * xj;
                        }
                    }
                }
            }
            StateMatrix::Companion(a) => {
                dx[0] = -a.iter().zip(x).map(|(ai, xi)| ai * xi).sum::<f64>();
                dx[1..n].copy_from_slice(&x[..n - 1]);
            }
        }
        for j in 0..self.m {
            let uj = at(u, j);
            if uj != 0. {
                for (d, bij) in dx.iter_mut().zip(&self.b[j * n..(j + 1) * n]) {
                    *d += bij * uj;
                }
            }
        }
    }

    /// y = C x + D u (u only with direct feedthrough).
    pub(super) fn output(&self, x: &[f64], u: &[f64], y: &mut [f64]) {
        let r = self.r;
        y.fill(0.);
        for (j, xj) in x.iter().enumerate().take(self.n) {
            for (yi, cij) in y.iter_mut().zip(&self.c[j * r..(j + 1) * r]) {
                *yi += cij * xj;
            }
        }
        if self.feedthrough {
            for j in 0..self.m {
                let uj = at(u, j);
                for (yi, dij) in y.iter_mut().zip(&self.d[j * r..(j + 1) * r]) {
                    *yi += dij * uj;
                }
            }
        }
    }
}

/// The coefficients (highest power first) of the monic polynomial with these
/// complex roots; complex roots must come in conjugate pairs so the
/// coefficients are real.
fn real_poly(roots: &[(f64, f64)], name: &str) -> R<Vec<f64>> {
    if roots.len() > MAX_ORDER {
        return Err(format!(
            "parameter '{name}' has {} elements; the limit is {MAX_ORDER}",
            roots.len()
        ));
    }
    let mut c: Vec<(f64, f64)> = vec![(1., 0.)];
    for &(rr, ri) in roots {
        c.push((0., 0.));
        for j in (1..c.len()).rev() {
            let (pr, pi) = c[j - 1];
            c[j].0 -= rr * pr - ri * pi;
            c[j].1 -= rr * pi + ri * pr;
        }
    }
    let scale: f64 = c.iter().map(|(r, i)| r.hypot(*i)).sum();
    if c.iter().any(|(_, i)| i.abs() > 1e-10 * scale) {
        return Err(format!(
            "parameter '{name}': complex values must come in complex-conjugate pairs"
        ));
    }
    Ok(c.into_iter().map(|(r, _)| r).collect())
}

/// Controllable canonical realisation of numerator rows over a denominator
/// (coefficients highest power first).
pub(super) fn transfer_core(num: Vec<Vec<f64>>, den: Vec<f64>) -> R<Linear> {
    let lead = den
        .iter()
        .position(|v| *v != 0.)
        .ok_or_else(|| "parameter 'Denominator' must have a nonzero coefficient".to_string())?;
    let den = &den[lead..];
    let n = den.len() - 1;
    if n > MAX_ORDER {
        return Err(format!(
            "the denominator order {n} exceeds the limit {MAX_ORDER}"
        ));
    }
    if num.is_empty() {
        return Err("parameter 'Numerator' must not be empty".into());
    }
    let a0 = den[0];
    let a: Vec<f64> = den[1..].iter().map(|v| v / a0).collect();
    let r = num.len();
    let realization_len = crate::Matrix::checked_len(r, n)?;
    let mut c = vec![0.; realization_len];
    let mut d = vec![0.; r];
    for (k, row) in num.iter().enumerate() {
        let first = row.iter().position(|v| *v != 0.).unwrap_or(row.len());
        let row = &row[first..];
        if row.len() > n + 1 {
            return Err(format!(
                "the transfer function is improper: the numerator order ({}) exceeds the denominator order ({n}); the order of the denominator must be greater than or equal to the order of the numerator",
                row.len() - 1
            ));
        }
        // b padded to n + 1 coefficients and divided by the leading
        // denominator coefficient.
        let mut b = vec![0.; n + 1];
        for (dst, v) in b[n + 1 - row.len()..].iter_mut().zip(row) {
            *dst = v / a0;
        }
        d[k] = b[0];
        for j in 0..n {
            c[k + j * r] = b[j + 1] - b[0] * a[j];
        }
    }
    let mut b = vec![0.; n];
    if n > 0 {
        b[0] = 1.;
    }
    Ok(Linear {
        n,
        m: 1,
        r,
        a: StateMatrix::Companion(a),
        b,
        c,
        feedthrough: d.iter().any(|v| *v != 0.),
        d,
        x0: vec![0.],
        width: 1,
    })
}

/// A State-Space input of the wrong width (`m` inputs expected).
fn width_error(width: usize, m: usize) -> String {
    format!(
        "the input width is {width}; it must equal the number of inputs of the system, {m} (the columns of B, or of D when A is empty)"
    )
}

impl SimBlock for Linear {
    fn ports(&self) -> Ports {
        Ports::new(&[self.feedthrough], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let width = inputs.first().map_or(1, |d| d.len());
        // A loop through a state reads a scalar before its dimensions are
        // known, so a scalar passes here; `start` checks the final width.
        if width != self.m && width != 1 {
            return Err(width_error(width, self.m));
        }
        self.width = width;
        Ok(vec![Dims::Vector(self.r)])
    }
    fn start(&mut self, _run: &RunInfo) -> R<()> {
        // State-Space page: the input width is the number of inputs of the
        // system (columns of B, or of D without states); no scalar expansion.
        if self.width != self.m {
            return Err(width_error(self.width, self.m));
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
        let x = c.xc;
        let u = if self.feedthrough { c.u(0) } else { &[] };
        self.output(x, u, c.y(0));
        Ok(())
    }
    fn derivatives(&mut self, c: &mut Ctx, dx: &mut [f64]) -> R<()> {
        self.derivative(c.xc, c.u(0), dx);
        Ok(())
    }
}

/// Derivative: in a major step the output is `(u(t) - u(t_prev)) / (t -
/// t_prev)` over the previous major step (0 in the first step); minor steps
/// hold it. CoefficientInTFapproximation only matters for linearization.
pub struct Derivative {
    width: usize,
    last: Option<(f64, Vec<f64>)>,
    y: Vec<f64>,
}

impl Derivative {
    pub fn new(p: &mut Params) -> R<Self> {
        let c = p.scalar("CoefficientInTFapproximation")?;
        if c.is_nan() || c <= 0. {
            return Err(
                "parameter 'CoefficientInTFapproximation' must be positive (inf by default)".into(),
            );
        }
        Ok(Self {
            width: 1,
            last: None,
            y: vec![0.],
        })
    }
}

impl SimBlock for Derivative {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[], true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn init(&mut self, _xc: &mut [f64], _xd: &mut [f64]) {
        self.last = None;
        self.y = vec![0.; self.width];
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        if c.major
            && let Some((t0, u0)) = &self.last
            && c.t > *t0
        {
            let u = c.u(0);
            let h = c.t - t0;
            for (i, y) in self.y.iter_mut().enumerate() {
                *y = (at(u, i) - u0[i]) / h;
            }
        }
        c.y(0).copy_from_slice(&self.y);
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        if self.last.as_ref().is_none_or(|(t0, _)| c.t > *t0) {
            let u = c.u(0);
            self.last = Some((c.t, (0..self.width).map(|i| at(u, i)).collect()));
        }
        Ok(())
    }
}

/// Transport Delay: `y(t) = u(t - DelayTime)` from a history of the inputs
/// at the major steps, interpolated linearly; `InitialOutput` until the
/// delayed time reaches the start time. A query past the newest sample
/// (a delay shorter than the step) extrapolates linearly (see
/// [`transport_delay_sample`]; one sample: held). A delay of 0
/// passes the input through (direct feedthrough).
pub struct TransportDelay {
    delay: Signal,
    initial: Signal,
    width: usize,
    max_delay: f64,
    feedthrough: bool,
    buffer_size: usize,
    fixed_buffer: bool,
    start: f64,
    limit: usize,
    times: VecDeque<f64>,
    /// `width` values per time.
    values: VecDeque<f64>,
}

impl TransportDelay {
    pub fn new(p: &mut Params) -> R<Self> {
        let delay = p.finite("DelayTime")?;
        if delay.data.iter().any(|d| *d < 0.) {
            return Err("parameter 'DelayTime' must not be negative".into());
        }
        let initial = p.finite("InitialOutput")?;
        let size = p.scalar("BufferSize")?;
        if !(size >= 1. && size.fract() == 0. && size <= 1e9) {
            return Err("parameter 'BufferSize' must be a positive whole number".into());
        }
        let fixed_buffer = p.flag("FixedBuffer")?;
        // Used by linearization only.
        p.flag("TransDelayFeedthrough")?;
        let pade = p.scalar("PadeOrder")?;
        if !(pade >= 0. && pade.fract() == 0.) {
            return Err("parameter 'PadeOrder' must be a nonnegative whole number".into());
        }
        Ok(Self {
            max_delay: delay.data.iter().copied().fold(0., f64::max),
            feedthrough: delay.data.contains(&0.),
            width: delay.len().max(initial.len()),
            delay,
            initial,
            buffer_size: size as usize,
            fixed_buffer,
            start: 0.,
            limit: usize::MAX,
            times: VecDeque::new(),
            values: VecDeque::new(),
        })
    }

    /// Element `i` of the input at time `tq` (at or after the first sample).
    fn delayed(&self, i: usize, tq: f64) -> f64 {
        if self.times.is_empty() {
            return at(&self.initial.data, i);
        }
        let w = self.width;
        transport_delay_sample(&self.times, |k| self.values[k * w + i], tq)
    }
}

/// Maximum ratio `(tq - t1) / (t1 - t0)` allowed for linear extrapolation
/// outside the stored span; beyond this (all stored samples are tightly
/// clustered compared to the query offset), hold the nearest boundary sample.
const MAX_EXTRAP_RATIO: f64 = 10.;

/// The value at `tq` of a signal sampled at the ascending `times` (at least
/// one), `value(k)` being the sample at `times[k]`. Inside the stored span
/// the two samples around `tq` are interpolated linearly. Past the newest
/// sample t1 the line runs from t1 through the newest older sample at least
/// `tq - t1` before it (the oldest if none is); if even the oldest sample is
/// too close (`tq - t1 > MAX_EXTRAP_RATIO * (t1 - t0)`), `u1` is held so a
/// degenerate span cannot blow up. One sample is held.
pub fn transport_delay_sample(times: &VecDeque<f64>, value: impl Fn(usize) -> f64, tq: f64) -> f64 {
    let len = times.len();
    if len == 1 {
        return value(0);
    }
    let t1 = times[len - 1];
    if tq > t1 {
        // `min` keeps a distinct older sample when `t1 - (tq - t1)` rounds
        // to t1; that sample is still at least `tq - t1` before t1.
        let j = times
            .partition_point(|t| *t <= t1 - (tq - t1))
            .saturating_sub(1)
            .min(len - 2);
        let (t0, u0, u1) = (times[j], value(j), value(len - 1));
        let dt = t1 - t0;
        let ahead = tq - t1;
        if dt.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater) || ahead > MAX_EXTRAP_RATIO * dt
        {
            return u1;
        }
        return u1 + (ahead / dt) * (u1 - u0);
    }
    let t0_first = times[0];
    if tq < t0_first {
        let behind = t0_first - tq;
        let j = times
            .partition_point(|t| *t < t0_first + behind)
            .clamp(1, len - 1);
        let (t1_far, u0, u1) = (times[j], value(0), value(j));
        let dt = t1_far - t0_first;
        if dt.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater)
            || behind > MAX_EXTRAP_RATIO * dt
        {
            return u0;
        }
        return u0 - (behind / dt) * (u1 - u0);
    }
    // Inside the span the two samples around tq.
    let k = times.partition_point(|t| *t <= tq).clamp(1, len - 1);
    let (t0, t1) = (times[k - 1], times[k]);
    let (u0, u1) = (value(k - 1), value(k));
    if tq == t0 {
        return u0;
    }
    u0 + (tq - t0) / (t1 - t0) * (u1 - u0)
}

impl SimBlock for TransportDelay {
    fn ports(&self) -> Ports {
        Ports::new(&[self.feedthrough], 1)
    }
    fn sample_time(&self) -> SampleTime {
        SampleTime::Continuous
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.delay, &self.initial], true, inputs)?;
        self.width = dims.len();
        Ok(vec![dims])
    }
    fn start(&mut self, run: &RunInfo) -> R<()> {
        self.start = run.start;
        self.limit = run.max_log_values;
        Ok(())
    }
    fn init(&mut self, _xc: &mut [f64], _xd: &mut [f64]) {
        let keep = self.buffer_size.min(1 << 16);
        self.times = VecDeque::with_capacity(keep);
        self.values = VecDeque::with_capacity(keep.saturating_mul(self.width));
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = if self.feedthrough { c.u(0) } else { &[] };
        let t = c.t;
        for (i, yi) in c.y(0).iter_mut().enumerate() {
            let tau = at(&self.delay.data, i);
            *yi = if tau == 0. {
                at(u, i)
            } else if reached(t - tau, self.start) {
                self.delayed(i, t - tau)
            } else {
                at(&self.initial.data, i)
            };
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let w = self.width;
        if self.times.back() == Some(&c.t) {
            // A second major step at the same time: keep the newest input.
            let base = self.values.len() - w;
            for i in 0..w {
                self.values[base + i] = at(u, i);
            }
        } else {
            self.times.push_back(c.t);
            self.values.extend((0..w).map(|i| at(u, i)));
        }
        // Samples older than the one before t - max delay are never read,
        // except to extrapolate past a sample a rounding error after the
        // previous one (a delay shorter than the step): keep three.
        while self.times.len() > 3 && self.times[1] <= c.t - self.max_delay {
            self.times.pop_front();
            self.values.drain(..w);
        }
        if self.fixed_buffer {
            while self.times.len() > self.buffer_size {
                self.times.pop_front();
                self.values.drain(..w);
            }
        }
        if self.values.len().saturating_add(self.times.len()) > self.limit {
            return Err(format!(
                "the delay buffer holds more than {} values (the workspace memory budget); use a larger step or a shorter DelayTime",
                self.limit
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{block, output};
    use super::*;

    #[test]
    fn transfer_fcn_is_realised_in_controllable_canonical_form() {
        // (s + 3) / (2 s^2 + 4 s + 6) = (0.5 s + 1.5) / (s^2 + 2 s + 3).
        let mut b = block(
            "simulink/Continuous/Transfer Fcn",
            &[("Numerator", "[1 3]"), ("Denominator", "[2 4 6]")],
        )
        .unwrap();
        assert_eq!(b.ports().inputs, [false]);
        assert_eq!(b.dims(&[Dims::SCALAR]).unwrap(), [Dims::SCALAR]);
        assert_eq!(b.n_cstates(), 2);
        let mut dx = [0.; 2];
        let store = vec![vec![Signal {
            rows: 1,
            cols: 1,
            data: vec![5.],
            im: Vec::new(),
        }]];
        let mut xd = [];
        let x = [1., 2.];
        let mut c = Ctx::new(0., false, &x, &mut xd, &store, &[(0, 0)], &mut []);
        b.derivatives(&mut c, &mut dx).unwrap();
        // x1' = -2 x1 - 3 x2 + u, x2' = x1.
        assert_eq!(dx, [-2. - 6. + 5., 1.]);
        let mut outs = [Signal::zeros(Dims::SCALAR)];
        let mut c = Ctx::new(0., true, &x, &mut xd, &store, &[(0, 0)], &mut outs);
        b.outputs(&mut c).unwrap();
        assert_eq!(outs[0].data, [0.5 * 1. + 1.5 * 2.]);
    }

    #[test]
    fn a_proper_transfer_fcn_has_direct_feedthrough_and_simo_rows() {
        // [s + 1; 2] / (s + 2): D = [1; 0], C = [1 - 2; 2].
        let mut b = block(
            "simulink/Continuous/Transfer Fcn",
            &[("Numerator", "[1 1; 0 2]"), ("Denominator", "[1 2]")],
        )
        .unwrap();
        assert_eq!(b.ports().inputs, [true]);
        assert_eq!(b.dims(&[Dims::SCALAR]).unwrap(), [Dims::Vector(2)]);
        // Zero state: y = D u.
        assert_eq!(output(b.as_mut(), 0., &[&[3.]]), [3., 0.]);
        let e = block(
            "simulink/Continuous/Transfer Fcn",
            &[("Numerator", "[1 0 0]"), ("Denominator", "[1 1]")],
        )
        .err()
        .unwrap();
        assert!(e.contains("improper"), "{e}");
        // Leading zeros of the numerator do not count.
        assert!(
            block(
                "simulink/Continuous/Transfer Fcn",
                &[("Numerator", "[0 0 1]"), ("Denominator", "[1 1]")],
            )
            .is_ok()
        );
    }

    #[test]
    fn state_space_dimensions_are_checked() {
        let path = "simulink/Continuous/State-Space";
        let e = block(path, &[("A", "[1 2]")]).err().unwrap();
        assert!(e.contains("A matrix must be square"), "{e}");
        let e = block(path, &[("A", "[1 0; 0 1]"), ("C", "[1 0]")])
            .err()
            .unwrap();
        assert!(e.contains("B matrix must have 2 rows"), "{e}");
        let e = block(path, &[("D", "[1 1]")]).err().unwrap();
        assert!(e.contains("D matrix must be 1-by-1"), "{e}");
        let e = block(
            path,
            &[
                ("A", "[1 0; 0 1]"),
                ("B", "[1; 1]"),
                ("C", "[1 0]"),
                ("InitialCondition", "[1 2 3]"),
            ],
        )
        .err()
        .unwrap();
        assert!(e.contains("InitialCondition"), "{e}");
        // Two inputs, one output: the input must have two elements.
        let mut b = block(
            path,
            &[("B", "[1 2]"), ("D", "[0 0]"), ("InitialCondition", "4")],
        )
        .unwrap();
        assert_eq!(b.ports().inputs, [false]);
        assert_eq!(b.dims(&[Dims::Vector(2)]).unwrap(), [Dims::SCALAR]);
        assert!(b.dims(&[Dims::Vector(3)]).is_err());
        assert_eq!(output(b.as_mut(), 0., &[&[1., 1.]]), [4.]);
    }

    #[test]
    fn conjugate_pairs_give_real_coefficients() {
        // (s - (-1 + 2i)) (s - (-1 - 2i)) = s^2 + 2 s + 5.
        assert_eq!(
            real_poly(&[(-1., 2.), (-1., -2.)], "Poles").unwrap(),
            [1., 2., 5.]
        );
        assert!(real_poly(&[(-1., 2.)], "Poles").is_err());
        assert_eq!(real_poly(&[], "Zeros").unwrap(), [1.]);
    }

    #[test]
    fn derivative_and_transport_delay_ports() {
        let d = block("simulink/Continuous/Derivative", &[]).unwrap();
        assert_eq!(d.ports().inputs, [true]);
        let path = "simulink/Continuous/Transport Delay";
        let t = block(path, &[]).unwrap();
        assert_eq!(t.ports().inputs, [false]);
        let t = block(path, &[("DelayTime", "0")]).unwrap();
        assert_eq!(t.ports().inputs, [true]);
        let e = block(path, &[("DelayTime", "-1")]).err().unwrap();
        assert!(e.contains("negative"), "{e}");
        let mut t = block(path, &[("DelayTime", "[1 2]"), ("InitialOutput", "7")]).unwrap();
        assert_eq!(t.dims(&[Dims::SCALAR]).unwrap(), [Dims::Vector(2)]);
        assert_eq!(output(t.as_mut(), 0.5, &[&[1.]]), [7., 7.]);
    }
}
