//! Discontinuities with zero crossings: Saturation, Relay and Hit Crossing.
//! In a variable-step run with their crossings located, each block latches
//! its mode at major steps, holds it through the minor steps and reports the
//! signals whose zero the solver locates; otherwise the mode follows the
//! current input (Relay keeps its on/off memory either way). Vector inputs
//! work element by element.
use super::{Params, common_dims};
use crate::blocksim::block::{Ctx, Ports, R, SampleTime, SimBlock, ZcControl, choose_modes};
use crate::blocksim::signal::{Dims, Signal, at};

/// Saturation: limits the input to [LowerLimit, UpperLimit]. Zero crossings
/// at both limits (u - upper, u - lower per element).
pub struct Saturation {
    upper: Signal,
    lower: Signal,
    rate: SampleTime,
    zero_cross: bool,
    latched: bool,
    /// Per element: 1 at the upper limit, -1 at the lower one, 0 between.
    mode: Vec<i8>,
}

impl Saturation {
    pub fn new(p: &mut Params) -> R<Self> {
        let upper = p.nonempty("UpperLimit")?;
        let lower = p.nonempty("LowerLimit")?;
        common_dims(&[&upper, &lower], true, &[])?;
        let n = upper.len().max(lower.len());
        let unordered = |i: usize| {
            let (lo, hi) = (at(&lower.data, i), at(&upper.data, i));
            lo > hi || lo.is_nan() || hi.is_nan()
        };
        if (0..n).any(unordered) {
            return Err("the lower limit must not exceed the upper limit".into());
        }
        Ok(Self {
            upper,
            lower,
            rate: p.sample_time("SampleTime")?,
            zero_cross: p.flag("ZeroCross")?,
            latched: false,
            mode: Vec::new(),
        })
    }
}

impl SimBlock for Saturation {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.upper, &self.lower], true, inputs)?;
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
                self.mode[i] = if x > hi {
                    1
                } else if x < lo {
                    -1
                } else {
                    0
                };
            }
            *y = match self.mode[i] {
                1 => hi,
                -1 => lo,
                _ => x,
            };
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let u = c.u(0);
        for i in 0..self.mode.len() {
            let x = at(u, i);
            z[2 * i] = x - at(&self.upper.data, i);
            z[2 * i + 1] = x - at(&self.lower.data, i);
        }
        Ok(())
    }
}

/// Relay: OnOutputValue while on, OffOutputValue while off. An off relay
/// turns on when the input exceeds OnSwitchValue; an on relay turns off when
/// the input drops below OffSwitchValue (hysteresis when the on point is
/// above the off point). The relay starts off. The on/off memory changes at
/// major steps only. Zero crossing per element: u - on point while off,
/// u - off point while on.
pub struct Relay {
    on_point: Signal,
    off_point: Signal,
    on_value: Signal,
    off_value: Signal,
    dims: Dims,
    rate: SampleTime,
    zero_cross: bool,
    latched: bool,
    on: Vec<bool>,
}

impl Relay {
    pub fn new(p: &mut Params) -> R<Self> {
        p.default_only("InputProcessing")?;
        let on_point = p.finite("OnSwitchValue")?;
        let off_point = p.finite("OffSwitchValue")?;
        let on_value = p.finite("OnOutputValue")?;
        let off_value = p.finite("OffOutputValue")?;
        let dims = common_dims(&[&on_point, &off_point, &on_value, &off_value], true, &[])?;
        if (0..dims.len()).any(|i| at(&on_point.data, i) < at(&off_point.data, i)) {
            return Err(
                "the switch on point must be greater than or equal to the switch off point".into(),
            );
        }
        Ok(Self {
            on_point,
            off_point,
            on_value,
            off_value,
            dims,
            rate: p.sample_time("SampleTime")?,
            zero_cross: p.flag("ZeroCross")?,
            latched: false,
            on: Vec::new(),
        })
    }

    /// The state element `i` takes for input `x`, from state `on`.
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    fn next(&self, i: usize, on: bool, x: f64) -> bool {
        if on {
            !(x < at(&self.off_point.data, i))
        } else {
            x > at(&self.on_point.data, i)
        }
    }
}

impl SimBlock for Relay {
    fn ports(&self) -> Ports {
        Ports::through()
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(
            &[
                &self.on_point,
                &self.off_point,
                &self.on_value,
                &self.off_value,
            ],
            true,
            inputs,
        )?;
        self.dims = dims;
        self.on = vec![false; dims.len()];
        Ok(vec![dims])
    }
    fn n_zc(&self) -> usize {
        if self.latched { self.dims.len() } else { 0 }
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.latched = control.applies(self.zero_cross);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        let u = c.u(0);
        let (major, latched) = (c.major, self.latched);
        let mut on = std::mem::take(&mut self.on);
        for (i, y) in c.y(0).iter_mut().enumerate() {
            let state = if major {
                on[i] = self.next(i, on[i], at(u, i));
                on[i]
            } else if latched {
                on[i]
            } else {
                // Minor step without located crossings: the state the input
                // would give, without changing the memory.
                self.next(i, on[i], at(u, i))
            };
            *y = if state {
                at(&self.on_value.data, i)
            } else {
                at(&self.off_value.data, i)
            };
        }
        self.on = on;
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let u = c.u(0);
        for (i, z) in z.iter_mut().enumerate() {
            let point = if self.on[i] {
                &self.off_point
            } else {
                &self.on_point
            };
            *z = at(u, i) - at(&point.data, i);
        }
        Ok(())
    }
}

/// Hit Crossing: detects the input reaching HitCrossingOffset in the chosen
/// direction ('rising', 'falling' or 'either'). The output (with
/// ShowOutputPort on) is 1 at the major step of the hit and 0 at the others;
/// while the input stays at the offset after reaching it the output stays 1.
/// Without the output port the block only makes the solver step at the hit.
/// Zero crossing per element: u - offset, in the chosen direction.
pub struct HitCrossing {
    offset: Signal,
    /// +1 rising, -1 falling, 0 either.
    direction: i8,
    output: bool,
    rate: SampleTime,
    zero_cross: bool,
    latched: bool,
    width: usize,
    /// Per element: the last nonzero side of u - offset (0 before any).
    side: Vec<i8>,
    /// Per element: the side at the previous major step.
    last: Vec<i8>,
    /// Per element: the output of the latest major step.
    hit: Vec<bool>,
    started: bool,
}

impl HitCrossing {
    pub fn new(p: &mut Params) -> R<Self> {
        let direction = match p.choice("HitCrossingDirection", &["either", "rising", "falling"])? {
            1 => 1,
            2 => -1,
            _ => 0,
        };
        Ok(Self {
            offset: p.finite("HitCrossingOffset")?,
            direction,
            output: p.flag("ShowOutputPort")?,
            rate: p.sample_time("SampleTime")?,
            zero_cross: p.flag("ZeroCross")?,
            latched: false,
            width: 1,
            side: Vec::new(),
            last: Vec::new(),
            hit: Vec::new(),
            started: false,
        })
    }
}

/// -1, 0 or 1 for the sign of `x` (NaN counts as 0).
fn side_of(x: f64) -> i8 {
    if x > 0. {
        1
    } else if x < 0. {
        -1
    } else {
        0
    }
}

impl SimBlock for HitCrossing {
    fn ports(&self) -> Ports {
        Ports::new(&[true], usize::from(self.output))
    }
    fn sample_time(&self) -> SampleTime {
        self.rate
    }
    fn dims(&mut self, inputs: &[Dims]) -> R<Vec<Dims>> {
        let dims = common_dims(&[&self.offset], true, inputs)?;
        self.width = dims.len();
        self.side = vec![0; self.width];
        self.last = vec![0; self.width];
        self.hit = vec![false; self.width];
        Ok(if self.output { vec![dims] } else { Vec::new() })
    }
    fn n_zc(&self) -> usize {
        if self.latched { self.width } else { 0 }
    }
    fn zc_direction(&self, _i: usize) -> i8 {
        self.direction
    }
    fn locate_zero_crossings(&mut self, control: ZcControl) {
        self.latched = control.applies(self.zero_cross);
    }
    fn outputs(&mut self, c: &mut Ctx) -> R<()> {
        if c.major {
            let u = c.u(0);
            for i in 0..self.width {
                let s = side_of(at(u, i) - at(&self.offset.data, i));
                let from = self.side[i];
                // A crossing from side `from` towards `to` (0: onto the
                // offset) in the chosen direction.
                let crossed = |to: i8| {
                    from != 0
                        && from != to
                        && match self.direction {
                            1 => from < 0,
                            -1 => from > 0,
                            _ => true,
                        }
                };
                self.hit[i] = if !self.started {
                    false
                } else if s == 0 {
                    crossed(0) || (self.last[i] == 0 && self.hit[i])
                } else {
                    // Leaving the offset after a reported hit is no new hit.
                    crossed(s) && !(self.last[i] == 0 && self.hit[i])
                };
                if s != 0 {
                    self.side[i] = s;
                }
                self.last[i] = s;
            }
            self.started = true;
        }
        let hit = &self.hit;
        for (i, y) in c.y(0).iter_mut().enumerate() {
            *y = if hit[i] { 1. } else { 0. };
        }
        Ok(())
    }
    fn zero_crossings(&mut self, c: &mut Ctx, z: &mut [f64]) -> R<()> {
        let u = c.u(0);
        for (i, z) in z.iter_mut().enumerate() {
            *z = at(u, i) - at(&self.offset.data, i);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{block, output};
    use super::*;

    // Saturation page: defaults 0.5 and -0.5; the output is the input
    // between the limits and the nearer limit outside.
    #[test]
    fn saturation_limits_and_latched_modes() {
        let path = "simulink/Discontinuities/Saturation";
        let mut s = block(path, &[]).unwrap();
        assert_eq!(output(s.as_mut(), 0., &[&[-2., 0.1, 3.]]), [-0.5, 0.1, 0.5]);
        assert_eq!(s.n_zc(), 0);
        s.locate_zero_crossings(ZcControl::Local);
        assert_eq!(s.n_zc(), 6);
        let mut s = block(path, &[("ZeroCross", "off")]).unwrap();
        s.dims(&[Dims::SCALAR]).unwrap();
        s.locate_zero_crossings(ZcControl::Local);
        assert_eq!(s.n_zc(), 0);
        s.locate_zero_crossings(ZcControl::All);
        assert_eq!(s.n_zc(), 2);
        let e = block(path, &[("UpperLimit", "-1")]).err();
        assert!(e.unwrap().contains("lower limit"));
    }

    // Relay page: on above the on point, off below the off point, the
    // previous state between them.
    #[test]
    fn relay_hysteresis() {
        let set = [
            ("OnSwitchValue", "0.5"),
            ("OffSwitchValue", "-0.5"),
            ("OnOutputValue", "1"),
            ("OffOutputValue", "-1"),
        ];
        let mut r = block("simulink/Discontinuities/Relay", &set).unwrap();
        let mut seen = Vec::new();
        r.dims(&[Dims::SCALAR]).unwrap();
        for u in [0., 0.6, 0., -0.6, 0., 0.6] {
            seen.push(step(r.as_mut(), u));
        }
        assert_eq!(seen, [-1., 1., 1., -1., -1., 1.]);
        let e = block(
            "simulink/Discontinuities/Relay",
            &[("OnSwitchValue", "-1"), ("OffSwitchValue", "1")],
        )
        .err();
        assert!(e.unwrap().contains("switch on point"));
    }

    /// One major step of a one-input block that keeps its memory.
    fn step(b: &mut dyn SimBlock, u: f64) -> f64 {
        use crate::blocksim::block::Ctx;
        let store = vec![vec![Signal {
            rows: 1,
            cols: 1,
            data: vec![u],
            im: Vec::new(),
        }]];
        let mut outs = vec![Signal::zeros(Dims::SCALAR)];
        let mut c = Ctx::new(0., true, &[], &mut [], &store, &[(0, 0)], &mut outs);
        b.outputs(&mut c).unwrap();
        outs[0].data[0]
    }

    // Hit Crossing page: output 1 at the crossing in the chosen direction,
    // 0 otherwise.
    #[test]
    fn hit_crossing_directions() {
        let path = "simulink/Discontinuities/Hit Crossing";
        let mut h = block(path, &[("HitCrossingOffset", "1")]).unwrap();
        h.dims(&[Dims::SCALAR]).unwrap();
        let seen: Vec<f64> = [0., 2., 3., 0.5, 1., 1., 2.]
            .iter()
            .map(|u| step(h.as_mut(), *u))
            .collect();
        assert_eq!(seen, [0., 1., 0., 1., 1., 1., 0.]);
        let mut h = block(
            path,
            &[
                ("HitCrossingOffset", "1"),
                ("HitCrossingDirection", "rising"),
            ],
        )
        .unwrap();
        h.dims(&[Dims::SCALAR]).unwrap();
        let seen: Vec<f64> = [0., 1., 1., 2., 0., 2.]
            .iter()
            .map(|u| step(h.as_mut(), *u))
            .collect();
        assert_eq!(seen, [0., 1., 1., 0., 0., 1.]);
        let mut h = block(path, &[("ShowOutputPort", "off")]).unwrap();
        assert_eq!(h.ports().outputs, 0);
        assert!(h.dims(&[Dims::SCALAR]).unwrap().is_empty());
        h.locate_zero_crossings(ZcControl::Local);
        assert_eq!((h.n_zc(), h.zc_direction(0)), (1, 0));
    }
}
