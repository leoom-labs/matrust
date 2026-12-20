use super::*;
use crate::Array;
use crate::engine::Engine;

/// y' = -y; exact solution y0 * exp(-(t - t0)).
struct Decay;
impl OdeSystem for Decay {
    fn f(&mut self, _t: f64, y: &[f64], dy: &mut [f64]) -> Result<()> {
        dy[0] = -y[0];
        Ok(())
    }
}

/// Falling ball y = [h; v], event h = 0 falling. Analytic: t = sqrt(2 h0 / g).
struct Ball;
impl OdeSystem for Ball {
    fn f(&mut self, _t: f64, y: &[f64], dy: &mut [f64]) -> Result<()> {
        dy[0] = y[1];
        dy[1] = -9.81;
        Ok(())
    }
    fn n_events(&self) -> usize {
        1
    }
    fn events(&mut self, _t: f64, y: &[f64], value: &mut [f64]) -> Result<()> {
        value[0] = y[0];
        Ok(())
    }
    fn event_direction(&self, _i: usize) -> i8 {
        -1
    }
}

fn tight(rtol: f64, atol: f64) -> IntegrateOpts {
    IntegrateOpts {
        rtol,
        atol: vec![atol],
        ..IntegrateOpts::default()
    }
}

#[test]
fn all_solvers_reach_the_exponential_decay() {
    // Reference: closed form y(2) = exp(-2).
    let o = tight(1e-6, 1e-9);
    for solver in SOLVERS {
        let s = integrate(solver, &mut Decay, 0., 2., &[1.], &o).unwrap();
        assert_eq!(*s.t.first().unwrap(), 0.);
        assert_eq!(*s.t.last().unwrap(), 2.);
        assert_eq!(s.t.len(), s.y.len());
        let err = (s.y.last().unwrap()[0] - (-2f64).exp()).abs();
        assert!(err <= 10. * o.rtol, "{solver}: {err:e}");
        assert!(s.event.is_none());
        assert!(s.stats[0] > 0 && s.stats[2] > s.stats[0], "{solver}");
        assert!(s.h_last > 0., "{solver}");
    }
}

fn interpreter(solver: &str) -> (Vec<f64>, Vec<f64>) {
    let mut e = Engine::default();
    e.execute(&format!("[t,y]={solver}(@(t,y)-y,[0 2],1);"))
        .unwrap();
    let get = |name: &str| match e.array(name) {
        Some(Array::Numeric(m)) => m.data().to_vec(),
        _ => panic!("{name} is numeric"),
    };
    (get("t"), get("y"))
}

#[test]
fn ode45_and_ode15s_match_the_interpreter_bit_for_bit() {
    // Reference: our own interpreter ode45/ode15s with default options
    // (RelTol 1e-3, AbsTol 1e-6, MaxStep 0.1*span; Refine 4 for ode45, 1 otherwise).
    for (solver, refine) in [("ode45", 4), ("ode15s", 1)] {
        let (t, y) = interpreter(solver);
        let o = IntegrateOpts {
            hmax: 0.2,
            refine,
            ..IntegrateOpts::default()
        };
        let s = integrate(solver, &mut Decay, 0., 2., &[1.], &o).unwrap();
        let ys: Vec<f64> = s.y.iter().map(|v| v[0]).collect();
        assert_eq!(s.t.len(), t.len(), "{solver}");
        assert!(
            s.t.iter().zip(&t).all(|(a, b)| a.to_bits() == b.to_bits()),
            "{solver} t"
        );
        assert!(
            ys.iter().zip(&y).all(|(a, b)| a.to_bits() == b.to_bits()),
            "{solver} y"
        );
    }
}

#[test]
fn terminal_event_ends_the_segment_at_the_impact_time() {
    // Reference: free fall from 10 m, t_hit = sqrt(2 * 10 / 9.81).
    let exact = (2. * 10. / 9.81f64).sqrt();
    let o = tight(1e-10, 1e-12);
    for solver in ["ode45", "ode23", "ode15s"] {
        let s = integrate(solver, &mut Ball, 0., 5., &[10., 0.], &o).unwrap();
        let (te, ye, idx) = s.event.clone().expect("event found");
        assert!((te - exact).abs() <= 1e-8, "{solver}: {:e}", te - exact);
        assert_eq!(idx, vec![0]);
        assert!(ye[0].abs() <= 1e-8, "{solver}");
        assert_eq!(*s.t.last().unwrap(), te, "{solver}");
        assert_eq!(s.y.last().unwrap(), &ye, "{solver}");
    }
}

#[test]
fn rising_only_event_is_not_triggered_by_a_fall() {
    struct Rising;
    impl OdeSystem for Rising {
        fn f(&mut self, t: f64, y: &[f64], dy: &mut [f64]) -> Result<()> {
            Ball.f(t, y, dy)
        }
        fn n_events(&self) -> usize {
            1
        }
        fn events(&mut self, _t: f64, y: &[f64], value: &mut [f64]) -> Result<()> {
            value[0] = y[0];
            Ok(())
        }
        fn event_direction(&self, _i: usize) -> i8 {
            1
        }
    }
    let s = integrate("ode45", &mut Rising, 0., 2., &[10., 0.], &tight(1e-6, 1e-9)).unwrap();
    assert!(s.event.is_none());
    assert_eq!(*s.t.last().unwrap(), 2.);
}

#[test]
fn consecutive_segments_restart_from_the_end_state() {
    // Reference: closed form exp(-2) after [0,1] then [1,2].
    let o = tight(1e-6, 1e-9);
    for solver in SOLVERS {
        let a = integrate(solver, &mut Decay, 0., 1., &[1.], &o).unwrap();
        let mid = a.y.last().unwrap().clone();
        let b = integrate(solver, &mut Decay, 1., 2., &mid, &o).unwrap();
        let err = (b.y.last().unwrap()[0] - (-2f64).exp()).abs();
        assert!(err <= 10. * o.rtol, "{solver}: {err:e}");
    }
}

/// y' = y (for the stability polynomial) or y' = t (quadrature).
struct Linear {
    quadrature: bool,
}
impl OdeSystem for Linear {
    fn f(&mut self, t: f64, y: &[f64], dy: &mut [f64]) -> Result<()> {
        dy[0] = if self.quadrature { t } else { y[0] };
        Ok(())
    }
}

#[test]
fn fixed_steps_match_their_stability_polynomials_and_quadrature() {
    // Reference: an order-p explicit RK method with p <= 4 stages applied to
    // y' = y gives exactly sum_{k<=p} h^k/k! (Hairer, Norsett & Wanner I, IV.2).
    let h = 0.1f64;
    let mut term = 1.;
    let mut poly = 1.;
    for p in 1..=4u8 {
        term *= h / f64::from(p);
        poly += term;
        let y = fixed_step(p, &mut Linear { quadrature: false }, 0., &[1.], h).unwrap();
        assert!((y[0] - poly).abs() <= 1e-15, "ode{p}: {:e}", y[0] - poly);
    }
    let y5 = fixed_step(5, &mut Linear { quadrature: false }, 0., &[1.], h).unwrap();
    assert!((y5[0] - h.exp()).abs() <= 1e-8);
    // y' = t from t = 0.3: y(0.4) - y(0.3) = (0.4^2 - 0.3^2) / 2; exact for order >= 2.
    let (t, exact) = (0.3, 1. + (0.4f64 * 0.4 - 0.3 * 0.3) / 2.);
    for p in 2..=5u8 {
        let y = fixed_step(p, &mut Linear { quadrature: true }, t, &[1.], h).unwrap();
        assert!((y[0] - exact).abs() <= 1e-15, "ode{p}: {:e}", y[0] - exact);
    }
    let euler = fixed_step(1, &mut Linear { quadrature: true }, t, &[1.], h).unwrap();
    assert_eq!(euler[0], 1. + h * t);
    assert!(fixed_step(6, &mut Linear { quadrature: true }, t, &[1.], h).is_err());
}

#[test]
fn cancellation_stops_every_solver_with_its_error() {
    struct Cancelled {
        calls: usize,
    }
    impl OdeSystem for Cancelled {
        fn f(&mut self, _t: f64, y: &[f64], dy: &mut [f64]) -> Result<()> {
            self.calls += 1;
            dy[0] = -y[0];
            Ok(())
        }
        fn check_cancel(&self) -> Result<()> {
            if self.calls >= 5 {
                Err("cancelled by test".into())
            } else {
                Ok(())
            }
        }
    }
    for solver in SOLVERS {
        let mut sys = Cancelled { calls: 0 };
        let err = integrate(solver, &mut sys, 0., 2., &[1.], &IntegrateOpts::default());
        assert_eq!(err.unwrap_err(), "cancelled by test", "{solver}");
        assert!(sys.calls <= 6, "{solver}: {}", sys.calls);
    }
}

#[test]
fn step_limit_and_bad_arguments_are_errors() {
    let o = IntegrateOpts {
        max_steps: 3,
        ..tight(1e-8, 1e-10)
    };
    for solver in SOLVERS {
        let err = integrate(solver, &mut Decay, 0., 2., &[1.], &o).unwrap_err();
        assert!(err.contains("exceeded 3 steps"), "{solver}: {err}");
    }
    let d = IntegrateOpts::default();
    assert!(integrate("ode99", &mut Decay, 0., 1., &[1.], &d).is_err());
    assert!(integrate("ode45", &mut Decay, 1., 1., &[1.], &d).is_err());
    assert!(integrate("ode45", &mut Decay, 0., 1., &[], &d).is_err());
    let bad = IntegrateOpts {
        atol: vec![1e-6, 1e-6],
        ..IntegrateOpts::default()
    };
    assert!(integrate("ode45", &mut Decay, 0., 1., &[1.], &bad).is_err());
}
