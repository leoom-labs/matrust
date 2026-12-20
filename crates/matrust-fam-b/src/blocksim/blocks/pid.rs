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
//! Output saturation, anti-windup, external reset and the external initial
//! conditions are refused until a later piece.
use super::{Params, common_dims};
use crate::blocksim::block::{Ctx, Ports, R, RunInfo, SampleTime, SimBlock};
use crate::blocksim::signal::{Dims, Signal, at};

const METHODS: [&str; 3] = ["Forward Euler", "Backward Euler", "Trapezoidal"];

/// The discrete-time settings: sample period and the `c` of each integrator.
struct DiscreteTime {
    rate: SampleTime,
    ts: f64,
    c_integrator: f64,
    c_filter: f64,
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
        if p.flag("LimitOutput")? {
            return Err(
                "output saturation ('LimitOutput' = 'on') is not supported yet for the PID Controller"
                    .into(),
            );
        }
        if p.choice("AntiWindupMode", &["none", "back-calculation", "clamping"])? != 0 {
            return Err(format!(
                "anti-windup ('AntiWindupMode' = '{}') is not supported yet for the PID Controller (only 'none')",
                p.text("AntiWindupMode")?.trim()
            ));
        }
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
        let dims = common_dims(
            &[
                &self.scale,
                &self.prop,
                &self.ki,
                &self.kd,
                &self.n,
                &self.x0_integrator,
                &self.x0_filter,
            ],
            true,
            inputs,
        )?;
        self.width = dims.len();
        Ok(vec![dims])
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
        let (f0, ci) = (
            self.filter_at(),
            self.discrete.as_ref().map_or(0., |d| d.c_integrator),
        );
        for i in 0..self.width {
            let x: &[f64] = if self.discrete.is_some() { c.xd } else { c.xc };
            let w = if self.feedthrough { self.w(u, i) } else { 0. };
            let mut out = at(&self.prop.data, i) * w;
            if self.has_i {
                out += x[i] + ci * (at(&self.ki.data, i) * w);
            }
            if self.has_d {
                out += self.filter(w, x[f0 + i], i);
            }
            c.y(0)[i] = out;
        }
        Ok(())
    }
    fn update(&mut self, c: &mut Ctx) -> R<()> {
        let Some(ts) = self.discrete.as_ref().map(|d| d.ts) else {
            return Ok(());
        };
        let u = c.u(0);
        let f0 = self.filter_at();
        for i in 0..self.width {
            let w = self.w(u, i);
            if self.has_i {
                c.xd[i] += ts * (at(&self.ki.data, i) * w);
            }
            if self.has_d {
                let d = self.filter(w, c.xd[f0 + i], i);
                c.xd[f0 + i] += ts * d;
            }
        }
        Ok(())
    }
    fn derivatives(&mut self, c: &mut Ctx, dx: &mut [f64]) -> R<()> {
        let u = c.u(0);
        let f0 = self.filter_at();
        for i in 0..self.width {
            let w = self.w(u, i);
            if self.has_i {
                dx[i] = at(&self.ki.data, i) * w;
            }
            if self.has_d {
                dx[f0 + i] = self.filter(w, c.xc[f0 + i], i);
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
            ("LimitOutput", "on", "saturation"),
            ("AntiWindupMode", "clamping", "anti-windup"),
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
