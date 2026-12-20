//! Stage 2 piece c1 through `sim`: Second-Order Integrator, Variable Time
//! Delay, Variable Transport Delay, PID Controller (2DOF), Descriptor
//! State-Space, First Order Hold, and the solvers ode113, ode23s and ode23tb.
//! Expected values are closed-form solutions (named in each comment) or the
//! SciPy solve_ivp references of demo 4 (van der Pol, mu = 1000) in
//! tests/fixtures/blocksim/demos_ref.txt (tool/refs/blocksim/demos_ref.py).
use matrust::{Array, Engine};

const FIXTURE: &str = include_str!("fixtures/blocksim/demos_ref.txt");
const DEMO4: &str = include_str!("../examples/blocksim/demo4_van_der_pol.m");

fn run(e: &mut Engine, code: &str) {
    if let Err(err) = e.execute(code) {
        panic!("{code}: {err}");
    }
}

fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}

/// Asserts that a MATLAB condition holds.
fn holds(e: &mut Engine, condition: &str) {
    run(
        e,
        &format!("ok__ = {condition}; ok__ = double(all(ok__(:)));"),
    );
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

fn values(e: &mut Engine, expression: &str) -> Vec<f64> {
    run(e, &format!("value__ = double({expression});"));
    match e.array("value__") {
        Some(Array::Numeric(m)) => m.data().to_vec(),
        other => panic!("{expression} is not numeric ({other:?})"),
    }
}

/// The fixture value `name`.
fn reference(name: &str) -> f64 {
    FIXTURE
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(' ')?;
            (key == name).then(|| value.trim().parse().unwrap())
        })
        .unwrap_or_else(|| panic!("no reference {name}"))
}

/// The error of `sim('m')`, which must name the block and contain `text`.
fn sim_error(e: &mut Engine, text: &str) {
    let err = error(e, "sim('m');");
    assert!(err.contains("m/B") && err.contains(text), "{err}");
}

/// Model `m` with the blocks `blocks` (add_block argument lists) and the
/// lines `lines` ('from/port','to/port' pairs), then `settings`.
fn model(e: &mut Engine, blocks: &[&str], lines: &[(&str, &str)], settings: &str) {
    let mut code = String::from("new_system('m');\n");
    for b in blocks {
        code.push_str(&format!("add_block({b});\n"));
    }
    for (from, to) in lines {
        code.push_str(&format!("add_line('m','{from}','{to}');\n"));
    }
    code.push_str(&format!("set_param('m','SaveFormat','Array',{settings});"));
    run(e, &code);
}

const OUT1: &str = "'simulink/Sinks/Out1','m/Out1'";
const OUT2: &str = "'simulink/Sinks/Out1','m/Out2'";
const TIGHT: &str = "'Solver','ode45','RelTol','1e-8','AbsTol','1e-10'";

// Closed form: x'' = 2 with x(0) = 1, x'(0) = 0.5 gives x = 1 + 0.5 t + t^2
// and dx/dt = 0.5 + 2 t (ode45 and its interpolant are exact for these
// polynomials up to rounding).
#[test]
fn second_order_integrator_constant_acceleration() {
    let mut e = Engine::default();
    model(
        &mut e,
        &[
            "'simulink/Sources/Constant','m/U','Value','2'",
            "'simulink/Continuous/Integrator, Second-Order','m/B','ICX','1','ICDXDT','0.5'",
            OUT1,
            OUT2,
        ],
        &[("U/1", "B/1"), ("B/1", "Out1/1"), ("B/2", "Out2/1")],
        "'StopTime','2'",
    );
    run(&mut e, "out = sim('m'); t = out.tout;");
    holds(&mut e, "numel(t) > 3 && t(end) == 2");
    holds(
        &mut e,
        "abs(out.yout(:,1) - (1 + 0.5*t + t.^2)) <= 1e-9 & abs(out.yout(:,2) - (0.5 + 2*t)) <= 1e-9",
    );
}

// Edge: a 2-element ICX and a 3-wide input do not expand to one width.
// Scalar expansion of ICDXDT over a 2-wide ICX: closed form per element.
#[test]
fn second_order_integrator_initial_condition_widths() {
    let mut e = Engine::default();
    model(
        &mut e,
        &[
            "'simulink/Sources/Constant','m/U','Value','[1 2 3]'",
            "'simulink/Continuous/Integrator, Second-Order','m/B','ICX','[1 2]'",
            OUT1,
            OUT2,
        ],
        &[("U/1", "B/1"), ("B/1", "Out1/1"), ("B/2", "Out2/1")],
        "'StopTime','1'",
    );
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("m/B"), "{err}");
    run(
        &mut e,
        "set_param('m/U','Value','[2 -2]'); set_param('m/B','ICDXDT','1'); out = sim('m'); t = out.tout;",
    );
    // x = x0 + t + u t^2 / 2 per element.
    holds(
        &mut e,
        "abs(out.yout(:,1) - (1 + t + t.^2)) <= 1e-9 & abs(out.yout(:,2) - (2 + t - t.^2)) <= 1e-9",
    );
    holds(&mut e, "size(out.yout, 2) == 4");
    // Limits are a later piece: refused by name.
    run(&mut e, "set_param('m/B','LimitX','on');");
    sim_error(&mut e, "not supported yet");
}

// Closed form: x'' = -x, x(0) = 1 gives x = cos t, dx/dt = -sin t; ode113
// at RelTol 1e-8 within 1e-6 over 0..10 s.
#[test]
fn ode113_harmonic_oscillator_second_order_integrator() {
    let mut e = Engine::default();
    model(
        &mut e,
        &[
            "'simulink/Continuous/Integrator, Second-Order','m/B','ICX','1'",
            "'simulink/Math Operations/Gain','m/K','Gain','-1'",
            OUT1,
            OUT2,
        ],
        &[
            ("B/1", "K/1"),
            ("K/1", "B/1"),
            ("B/1", "Out1/1"),
            ("B/2", "Out2/1"),
        ],
        "'Solver','ode113','RelTol','1e-8','AbsTol','1e-10','StopTime','10'",
    );
    run(&mut e, "out = sim('m'); t = out.tout;");
    holds(&mut e, "t(end) == 10 && numel(t) > 20");
    holds(
        &mut e,
        "abs(out.yout(:,1) - cos(t)) <= 1e-6 & abs(out.yout(:,2) + sin(t)) <= 1e-6",
    );
}

/// u = Clock into port 1, the delay d = 0.5 + 0.25 t (a Ramp) into port 2,
/// fixed step 0.1 to t = 2.
fn delay_model(e: &mut Engine, block: &str) {
    model(
        e,
        &[
            "'simulink/Sources/Clock','m/U'",
            "'simulink/Sources/Ramp','m/D','slope','0.25','InitialOutput','0.5'",
            block,
            OUT1,
        ],
        &[("U/1", "B/1"), ("D/1", "B/2"), ("B/1", "Out1/1")],
        "'StopTime','2','FixedStep','0.1'",
    );
}

// Closed form: y(t) = u(t - d(t)) = t - (0.5 + 0.25 t) = 0.75 t - 0.5 once
// t - d(t) >= 0 (t >= 2/3), InitialOutput 0 before (u is linear, so the
// interpolated history is exact).
#[test]
fn variable_time_delay_follows_the_delay_input() {
    let mut e = Engine::default();
    delay_model(&mut e, "'simulink/Continuous/Variable Time Delay','m/B'");
    run(&mut e, "out = sim('m'); t = out.tout;");
    holds(&mut e, "numel(t) == 21");
    holds(
        &mut e,
        "abs(out.yout - (t >= 2/3) .* (0.75*t - 0.5)) <= 1e-12",
    );
}

// Edge: a delay input above MaximumDelay is clamped to it (here 0.25, so
// y = t - 0.25 after t = 0.25, InitialOutput 4 before); MaximumDelay 0 is refused.
#[test]
fn variable_time_delay_clamps_to_the_maximum_delay() {
    let mut e = Engine::default();
    delay_model(
        &mut e,
        "'simulink/Continuous/Variable Time Delay','m/B','MaximumDelay','0.25','InitialOutput','4'",
    );
    run(&mut e, "out = sim('m'); t = out.tout;");
    holds(
        &mut e,
        "abs(out.yout - ((t > 0.25) .* (t - 0.25) + (t < 0.25) * 4)) <= 1e-12",
    );
    run(&mut e, "set_param('m/B','MaximumDelay','0');");
    sim_error(&mut e, "MaximumDelay");
}

// Closed form (reference page): y(t) = u(s) with int_s^t 1/ti = 1 and
// ti = 0.5 + 0.25 tau, so 4 ln((0.5 + 0.25 t)/(0.5 + 0.25 s)) = 1 and
// y = s = (2 + t) e^(-1/4) - 2 from t = 2 e^(1/4) - 2, InitialOutput 0
// before. Tolerance 1e-3: u is read linearly between stored z values (a
// Python model of that interpolation gives at most 5.4e-4).
#[test]
fn variable_transport_delay_integrates_the_delay_input() {
    let mut e = Engine::default();
    delay_model(
        &mut e,
        "'simulink/Continuous/Variable Transport Delay','m/B'",
    );
    run(
        &mut e,
        "out = sim('m'); t = out.tout; s = (2 + t)*exp(-0.25) - 2;",
    );
    holds(&mut e, "numel(t) == 21");
    holds(&mut e, "abs(out.yout - (s >= 0) .* s) <= 1e-3");
}

// Edge: a constant delay 0.5 gives the Transport Delay result y = t - 0.5
// with InitialOutput 7 until the first value arrives at t = 0.5;
// MaximumPoints 0 is refused.
#[test]
fn variable_transport_delay_initial_output_until_arrival() {
    let mut e = Engine::default();
    model(
        &mut e,
        &[
            "'simulink/Sources/Clock','m/U'",
            "'simulink/Sources/Constant','m/D','Value','0.5'",
            "'simulink/Continuous/Variable Transport Delay','m/B','InitialOutput','7'",
            OUT1,
        ],
        &[("U/1", "B/1"), ("D/1", "B/2"), ("B/1", "Out1/1")],
        "'StopTime','1','FixedStep','0.1'",
    );
    run(&mut e, "out = sim('m'); t = out.tout;");
    holds(
        &mut e,
        "abs(out.yout - ((t >= 0.5 - 1e-12) .* (t - 0.5) + (t < 0.5 - 1e-12) * 7)) <= 1e-12",
    );
    run(&mut e, "set_param('m/B','MaximumPoints','0');");
    sim_error(&mut e, "MaximumPoints");
}

/// The 2-DOF PID with r = 1 (port 1) and y = 0.2 (port 2) from Constants;
/// ode45 RelTol 1e-8 to t = 1.
fn pid_model(e: &mut Engine, extra: &str) {
    let block = format!(
        "'simulink/Continuous/PID Controller (2DOF)','m/B','P','2','I','3','D','0.5','N','10','b','0.5','c','0.25'{extra}"
    );
    model(
        e,
        &[
            "'simulink/Sources/Constant','m/R','Value','1'",
            "'simulink/Sources/Constant','m/Y','Value','0.2'",
            &block,
            OUT1,
        ],
        &[("R/1", "B/1"), ("Y/1", "B/2"), ("B/1", "Out1/1")],
        &format!("{TIGHT},'StopTime','1'"),
    );
}

// Closed form (parallel form of the reference page): P (b r - y) = 0.6,
// I/s (r - y) = 2.4 t, D N s/(s + N) (c r - y) = 0.25 e^(-10 t):
// u = 0.6 + 2.4 t + 0.25 e^(-10 t).
#[test]
fn pid_controller_2dof_parallel_setpoint_weights() {
    let mut e = Engine::default();
    pid_model(&mut e, "");
    run(&mut e, "out = sim('m'); t = out.tout;");
    holds(&mut e, "t(end) == 1");
    holds(
        &mut e,
        "abs(out.yout - (0.6 + 2.4*t + 0.25*exp(-10*t))) <= 1e-6",
    );
}

// Closed form (ideal form: every branch times P = 2):
// u = 2 (0.3 + 3 * 0.8 t + 0.5 * 10 * 0.05 e^(-10 t)) = 0.6 + 4.8 t + 0.5 e^(-10 t).
// Edge: discrete time and a nonpositive N are refused.
#[test]
fn pid_controller_2dof_ideal_form_and_bad_settings() {
    let mut e = Engine::default();
    pid_model(&mut e, ",'Form','Ideal'");
    run(&mut e, "out = sim('m'); t = out.tout;");
    holds(
        &mut e,
        "abs(out.yout - (0.6 + 4.8*t + 0.5*exp(-10*t))) <= 1e-6",
    );
    run(&mut e, "set_param('m/B','N','0');");
    sim_error(&mut e, "'N'");
    run(
        &mut e,
        "set_param('m/B','N','10','TimeDomain','Discrete-time','SampleTime','0.1');",
    );
    sim_error(&mut e, "not supported yet");
}

// Closed form: E x' = A x + B u with E = [1 1; 0 2], A = diag(-1, -2),
// B = [0; 2], u = 1: x2' = -x2 + 1, x1' = -x1 - x2', so x2 = 1 - e^-t and
// x1 = -t e^-t (C = eye(2), D = 0).
#[test]
fn descriptor_state_space_nonsingular_e() {
    let mut e = Engine::default();
    model(
        &mut e,
        &[
            "'simulink/Sources/Constant','m/U','Value','1'",
            "'simulink/Continuous/Descriptor State-Space','m/B','A','[-1 0;0 -2]','B','[0;2]','C','[1 0;0 1]','D','[0;0]','E','[1 1;0 2]'",
            OUT1,
        ],
        &[("U/1", "B/1"), ("B/1", "Out1/1")],
        &format!("{TIGHT},'StopTime','3'"),
    );
    run(&mut e, "out = sim('m'); t = out.tout;");
    holds(&mut e, "t(end) == 3 && size(out.yout, 2) == 2");
    holds(
        &mut e,
        "abs(out.yout(:,1) + t.*exp(-t)) <= 1e-6 & abs(out.yout(:,2) - (1 - exp(-t))) <= 1e-6",
    );
}

// Edge: a singular E (a differential-algebraic system) and an E of the
// wrong size are refused with the reason.
#[test]
fn descriptor_state_space_singular_or_misshaped_e() {
    let mut e = Engine::default();
    model(
        &mut e,
        &[
            "'simulink/Sources/Constant','m/U','Value','1'",
            "'simulink/Continuous/Descriptor State-Space','m/B','A','[-1 0;0 -2]','B','[0;2]','C','[1 0]','D','0','E','[1 0;0 0]'",
            OUT1,
        ],
        &[("U/1", "B/1"), ("B/1", "Out1/1")],
        "'StopTime','1'",
    );
    sim_error(&mut e, "singular");
    run(&mut e, "set_param('m/B','E','1');");
    sim_error(&mut e, "E matrix must be 2-by-2");
}

// Hand calculation: u = t^2 sampled every 0.5 s; between samples the line
// through the last two samples, y = u_k + (t - t_k) (u_k - u_(k-1)) / 0.5,
// slope 0 in the first period (fixed step 0.1 to t = 2).
#[test]
fn first_order_hold_extrapolates_the_last_two_samples() {
    let mut e = Engine::default();
    model(
        &mut e,
        &[
            "'simulink/Sources/Clock','m/U'",
            "'simulink/Math Operations/Product','m/Sq'",
            "'simulink/Discrete/First Order Hold','m/B','SampleTime','0.5'",
            OUT1,
        ],
        &[
            ("U/1", "Sq/1"),
            ("U/1", "Sq/2"),
            ("Sq/1", "B/1"),
            ("B/1", "Out1/1"),
        ],
        "'StopTime','2','FixedStep','0.1'",
    );
    run(&mut e, "out = sim('m');");
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout");
    assert_eq!(t.len(), 21);
    for (n, (&ti, &yi)) in t.iter().zip(&y).enumerate() {
        let k = n / 5;
        let tk = 0.5 * k as f64;
        let uk = tk * tk;
        let uprev = if k == 0 { uk } else { (tk - 0.5) * (tk - 0.5) };
        let want = uk + (ti - tk) * (uk - uprev) / 0.5;
        assert!((yi - want).abs() <= 1e-12, "t = {ti}: {yi} vs {want}");
    }
}

// Edge: SampleTime -1 takes the input's sample time, which must be discrete
// (a Clock is continuous; stage 2 q2); a period must be, in a fixed-step
// run, a whole number of steps.
#[test]
fn first_order_hold_sample_time_errors() {
    let mut e = Engine::default();
    model(
        &mut e,
        &[
            "'simulink/Sources/Clock','m/U'",
            "'simulink/Discrete/First Order Hold','m/B','SampleTime','-1'",
            OUT1,
        ],
        &[("U/1", "B/1"), ("B/1", "Out1/1")],
        "'StopTime','1','FixedStep','0.1'",
    );
    sim_error(&mut e, "must have a discrete sample time");
    run(&mut e, "set_param('m/B','SampleTime','0.25');");
    sim_error(&mut e, "whole multiple");
    // A variable-step run ends a step at each sample time; u = t is
    // reproduced exactly from the second sample on.
    run(
        &mut e,
        "set_param('m/B','SampleTime','0.25'); set_param('m','FixedStep','auto','Solver','VariableStepDiscrete'); out = sim('m');",
    );
    holds(
        &mut e,
        "all(ismember([0.25 0.5 0.75 1], round(out.tout' * 1e9) / 1e9))",
    );
    holds(
        &mut e,
        "abs(out.yout - (out.tout >= 0.25 - 1e-12) .* out.tout) <= 1e-12",
    );
}

/// Demo 4 (van der Pol, mu = 1000, x(0) = [2; 0], stop 3000) run with
/// `solver` at RelTol 1e-6, AbsTol 1e-8.
fn van_der_pol(solver: &str) -> Engine {
    let script = DEMO4.replace("'Solver', 'ode15s'", &format!("'Solver', '{solver}'"));
    assert_ne!(script, DEMO4);
    let mut e = Engine::default();
    run(&mut e, &script);
    e
}

/// Times where `y` crosses `level` (linear interpolation), rising or falling.
fn crossings(t: &[f64], y: &[f64], level: f64, rising: bool) -> Vec<f64> {
    let mut out = Vec::new();
    for k in 1..y.len() {
        let (a, b) = (y[k - 1] - level, y[k] - level);
        let crosses = if rising {
            a < 0. && b >= 0.
        } else {
            a > 0. && b <= 0.
        };
        if crosses {
            out.push(t[k - 1] + (t[k] - t[k - 1]) * a / (a - b));
        }
    }
    out
}

/// The zero crossings of x1 and x1(3000) against SciPy solve_ivp (Radau,
/// rtol 1e-10, cross-checked with LSODA), at the stage-1 tolerance of demo 4
/// (crossing times to 1e-3 relative, x1(3000) to 1e-3).
fn van_der_pol_matches_scipy(solver: &str) {
    let mut e = van_der_pol(solver);
    let t = values(&mut e, "out.tout");
    let x1 = values(&mut e, "out.yout(:,1)");
    assert_eq!(t.last().copied(), Some(3000.));
    for (rising, name, count) in [(false, "vdp_down", 2), (true, "vdp_up", 1)] {
        let got = crossings(&t, &x1, 0., rising);
        assert_eq!(got.len(), count, "{solver} {name}: {got:?}");
        for (k, g) in got.iter().enumerate() {
            let w = reference(&format!("{name}_{}", k + 1));
            assert!((g - w).abs() <= 1e-3 * w, "{solver} {name}: {g} vs {w}");
        }
    }
    let end = *x1.last().unwrap();
    let want = reference("vdp_x1_3000");
    assert!(
        (end - want).abs() <= 1e-3,
        "{solver}: x1(3000) = {end}, want {want}"
    );
    // A stiff solver crosses the run in few steps.
    assert!(t.len() < 20_000, "{solver}: {} steps", t.len());
}

#[test]
fn ode23s_van_der_pol_stiff_matches_scipy() {
    van_der_pol_matches_scipy("ode23s");
}

#[test]
fn ode23tb_van_der_pol_stiff_matches_scipy() {
    van_der_pol_matches_scipy("ode23tb");
}

// Edge: each wired solver locates the zero crossing of a limited Integrator
// (x' = -1 from x = 1 with lower limit 0: x = 1 - t until t = 1, then 0).
#[test]
fn ode113_ode23s_ode23tb_locate_an_integrator_limit() {
    let mut e = Engine::default();
    model(
        &mut e,
        &[
            "'simulink/Sources/Constant','m/U','Value','-1'",
            "'simulink/Continuous/Integrator','m/B','InitialCondition','1','LimitOutput','on','LowerSaturationLimit','0'",
            OUT1,
        ],
        &[("U/1", "B/1"), ("B/1", "Out1/1")],
        "'StopTime','2'",
    );
    for solver in ["ode113", "ode23s", "ode23tb"] {
        run(
            &mut e,
            &format!("out = sim('m','Solver','{solver}'); t = out.tout; y = out.yout;"),
        );
        holds(&mut e, "t(end) == 2 && any(abs(t - 1) <= 1e-6)");
        holds(&mut e, "abs(y - max(1 - t, 0)) <= 1e-6");
    }
    let err = error(&mut e, "sim('m','Solver','ode23x');");
    assert!(err.contains("Solver"), "{err}");
}
