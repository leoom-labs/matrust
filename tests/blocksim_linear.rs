//! Linear continuous blocks and the PID Controller through `sim`: Transfer
//! Fcn, State-Space, Zero-Pole, Derivative, Transport Delay, PID Controller
//! (continuous) and Discrete PID Controller. Each test builds its model with
//! the model-building API, runs a fixed-step solver and compares with the
//! analytic solution or the SciPy value named in its comment
//! (tool/refs/blocksim/linear_pid.py). Block behaviour follows the public
//! block reference pages (https://www.mathworks.com/help/simulink/slref/).
use matrust::{Array, Engine};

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
    run(e, &format!("ok__ = double(all({condition}));"));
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

fn scalar(e: &mut Engine, expression: &str) -> f64 {
    match values(e, expression).as_slice() {
        [v] => *v,
        other => panic!("{expression} is not a scalar ({other:?})"),
    }
}

/// A unit Step at t = 0 into the block `block` (library path and dialog
/// values), whose output goes to Out1, in model `m`.
fn step_into(e: &mut Engine, block: &str) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Step','m/Step','Time','0');
             add_block({block});
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','Step/1','B/1'); add_line('m','B/1','Out1/1');
             set_param('m','SaveFormat','Array');"
        ),
    );
}

// Analytic: the unit step response of 1/(s+1) is 1 - e^-t. RK4 with h = 1e-3
// has a global error of about h^4/120 * t e^-t, far below 1e-9.
#[test]
fn blocksim_linear_transfer_fcn_first_order_step() {
    let mut e = Engine::default();
    step_into(
        &mut e,
        "'simulink/Continuous/Transfer Fcn','m/B','Numerator','1','Denominator','[1 1]'",
    );
    run(
        &mut e,
        "out = sim('m','Solver','ode4','FixedStep','1e-3','StopTime','5');",
    );
    holds(&mut e, "numel(out.tout) == 5001 & out.tout(end) == 5");
    holds(&mut e, "abs(out.yout - (1 - exp(-out.tout))) <= 1e-9");
}

// Analytic (any control textbook, e.g. Ogata, Modern Control Engineering,
// 5.3): the unit step response of wn^2/(s^2 + 2 z wn s + wn^2) with wn = 1,
// z = 0.3 is 1 - e^(-z t)/sqrt(1 - z^2) sin(wd t + acos z), wd = sqrt(1 - z^2).
// The State-Space block with the same (companion) matrices gives the same
// response to rounding.
#[test]
fn blocksim_linear_second_order_transfer_fcn_and_state_space() {
    let mut e = Engine::default();
    step_into(
        &mut e,
        "'simulink/Continuous/Transfer Fcn','m/B','Numerator','1','Denominator','[1 2*0.3 1]'",
    );
    run(
        &mut e,
        "add_block('simulink/Continuous/State-Space','m/SS','A','[-0.6 -1; 1 0]','B','[1; 0]','C','[0 1]','D','0');
         add_block('simulink/Sinks/Out1','m/Out2');
         add_line('m','Step/1','SS/1'); add_line('m','SS/1','Out2/1');
         out = sim('m','Solver','ode4','FixedStep','1e-3','StopTime','5');
         z = 0.3; wd = sqrt(1 - z^2);
         y = @(t) 1 - exp(-z*t)/wd .* sin(wd*t + acos(z));",
    );
    holds(&mut e, "isequal(size(out.yout), [5001 2])");
    for t in [1, 2, 5] {
        let k = t * 1000 + 1;
        holds(&mut e, &format!("out.tout({k}) == {t}"));
        holds(&mut e, &format!("abs(out.yout({k},1) - y({t})) <= 1e-8"));
    }
    holds(&mut e, "abs(out.yout(:,2) - out.yout(:,1)) <= 1e-12");
    let worst = scalar(&mut e, "max(abs(out.yout(:,1) - y(out.tout)))");
    assert!(worst > 1e-15, "suspiciously exact: {worst}");
}

// Zero-Pole zeros [] poles [-1 -2] gain 2 is 2/((s+1)(s+2)) = 2/(s^2+3s+2);
// poles -1 +- 2i give 1/(s^2+2s+5). Both realise the same transfer function
// as the Transfer Fcn block, so the responses agree to rounding.
#[test]
fn blocksim_linear_zero_pole_equals_transfer_fcn() {
    let mut e = Engine::default();
    step_into(
        &mut e,
        "'simulink/Continuous/Zero-Pole','m/B','Zeros','[]','Poles','[-1 -2]','Gain','2'",
    );
    run(
        &mut e,
        "add_block('simulink/Continuous/Transfer Fcn','m/TF','Numerator','2','Denominator','[1 3 2]');
         add_block('simulink/Continuous/Zero-Pole','m/ZP2','Zeros','[]','Poles','[-1+2i -1-2i]','Gain','1');
         add_block('simulink/Continuous/Transfer Fcn','m/TF2','Numerator','1','Denominator','[1 2 5]');
         add_block('simulink/Sinks/Out1','m/Out2'); add_block('simulink/Sinks/Out1','m/Out3');
         add_block('simulink/Sinks/Out1','m/Out4');
         add_line('m','Step/1','TF/1'); add_line('m','TF/1','Out2/1');
         add_line('m','Step/1','ZP2/1'); add_line('m','ZP2/1','Out3/1');
         add_line('m','Step/1','TF2/1'); add_line('m','TF2/1','Out4/1');
         out = sim('m','Solver','ode4','FixedStep','1e-3','StopTime','5');",
    );
    holds(&mut e, "isequal(size(out.yout), [5001 4])");
    holds(&mut e, "abs(out.yout(:,1) - out.yout(:,2)) <= 1e-12");
    holds(&mut e, "abs(out.yout(:,3) - out.yout(:,4)) <= 1e-12");
    // Analytic step responses: 1 - 2 e^-t + e^-2t and
    // (1 - e^-t (cos 2t + sin(2t)/2))/5.
    holds(
        &mut e,
        "abs(out.yout(end,1) - (1 - 2*exp(-5) + exp(-10))) <= 1e-9",
    );
    holds(
        &mut e,
        "abs(out.yout(end,3) - (1 - exp(-5)*(cos(10) + sin(10)/2))/5) <= 1e-9",
    );
}

// d/dt sin t = cos t. The block's major-step difference quotient
// (sin t_k - sin t_(k-1))/h = cos(t_k - h/2) + O(h^2), so |y - cos t| <= h/2
// plus rounding; the first step outputs 0.
#[test]
fn blocksim_linear_derivative_of_sine_wave() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Sine Wave','m/Sine','Amplitude','1','Frequency','1');
         add_block('simulink/Continuous/Derivative','m/D');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Sine/1','D/1'); add_line('m','D/1','Out1/1');
         out = sim('m','SaveFormat','Array','Solver','ode4','FixedStep','1e-3','StopTime','5');
         late = out.tout > 0.01;",
    );
    holds(&mut e, "out.yout(1) == 0");
    holds(&mut e, "abs(out.yout(late) - cos(out.tout(late))) <= 2e-3");
    let worst = scalar(&mut e, "max(abs(out.yout(late) - cos(out.tout(late))))");
    assert!(worst > 1e-4, "not a backward difference: {worst}");
}

// A Clock delayed by 0.5 s is max(t - 0.5, 0): InitialOutput 0 until t = 0.5,
// then the linear interpolation of the logged times, exact up to the rounding
// of the grid times n*h.
#[test]
fn blocksim_linear_transport_delay_of_clock() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Continuous/Transport Delay','m/TD','DelayTime','0.5','InitialOutput','0');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','TD/1'); add_line('m','TD/1','Out1/1');
         out = sim('m','SaveFormat','Array','Solver','ode4','FixedStep','0.01','StopTime','2');",
    );
    holds(&mut e, "numel(out.tout) == 201");
    holds(&mut e, "all(out.yout(out.tout < 0.5 - 1e-9) == 0)");
    holds(&mut e, "abs(out.yout - max(out.tout - 0.5, 0)) <= 4*eps");
}

// Method of steps for y' = -y(t - 1), y(t) = 1 for t <= 0 (Bellman & Cooke,
// Differential-Difference Equations, 3.2): y = 1 - t on [0, 1] and
// y = t^2/2 - 2 t + 3/2 on [1, 2], so y(2) = -0.5. The delayed signal is
// linear on each interval and RK4 integrates it exactly, so this checks the
// interpolation of the history at the minor-step times.
#[test]
fn blocksim_linear_transport_delay_in_a_loop_follows_the_method_of_steps() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Continuous/Integrator','m/Int','InitialCondition','1');
         add_block('simulink/Continuous/Transport Delay','m/TD','DelayTime','1','InitialOutput','1');
         add_block('simulink/Math Operations/Gain','m/Neg','Gain','-1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Int/1','TD/1'); add_line('m','TD/1','Neg/1');
         add_line('m','Neg/1','Int/1'); add_line('m','Int/1','Out1/1');
         out = sim('m','SaveFormat','Array','Solver','ode4','FixedStep','0.01','StopTime','2');
         t = out.tout; y = (t <= 1).*(1 - t) + (t > 1).*(t.^2/2 - 2*t + 1.5);",
    );
    holds(&mut e, "abs(out.yout - y) <= 1e-12");
    holds(&mut e, "abs(out.yout(end) + 0.5) <= 1e-12");
}

// PID Controller, parallel form, P = 2, I = 1, D = 0.1, N = 100, in unity
// feedback around 1/(s+1) with a unit-step setpoint. Closed loop
// T(s) = (12 s^2 + 201 s + 100)/(s^3 + 113 s^2 + 301 s + 100).
// # scipy: signal.lsim on the closed-loop TF (tool/refs/blocksim/linear_pid.py):
// y(1) = 0.74656425712239816, y(5) = 0.95918905148765254.
#[test]
fn blocksim_linear_pid_parallel_closed_loop_matches_scipy() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Step','m/Ref','Time','0');
         add_block('simulink/Math Operations/Sum','m/Err','Inputs','|+-');
         add_block('simulink/Continuous/PID Controller','m/PID','P','2','I','1','D','0.1','N','100');
         add_block('simulink/Continuous/Transfer Fcn','m/Plant','Numerator','1','Denominator','[1 1]');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Ref/1','Err/1'); add_line('m','Err/1','PID/1');
         add_line('m','PID/1','Plant/1'); add_line('m','Plant/1','Err/2');
         add_line('m','Plant/1','Out1/1');
         out = sim('m','SaveFormat','Array','Solver','ode5','FixedStep','1e-4','StopTime','5');",
    );
    holds(&mut e, "numel(out.tout) == 50001");
    holds(&mut e, "out.tout(10001) == 1");
    let y1 = scalar(&mut e, "out.yout(10001)");
    let y5 = scalar(&mut e, "out.yout(end)");
    assert!((y1 - 0.746_564_257_122_398_2).abs() <= 1e-6, "y(1) = {y1}");
    assert!((y5 - 0.959_189_051_487_652_5).abs() <= 1e-6, "y(5) = {y5}");
}

// Discrete PID Controller driven open loop by a unit step (e_k = 1), Ts = 0.1,
// P = 2, I = 1, D = 0.1, N = 5. The page's discrete forms
// I Ts/(z-1) (Forward Euler), I Ts z/(z-1) (Backward Euler),
// I Ts/2 (z+1)/(z-1) (Trapezoidal) and the filter N/(1 + N a(z)) with the
// same a(z) give, with states xI, xF starting at 0:
//   iOut_k = xI_k + c_I I e_k;      xI_(k+1) = xI_k + Ts I e_k
//   d_k = N (D e_k - xF_k)/(1 + N c_F); xF_(k+1) = xF_k + Ts d_k
//   u_k = P e_k + iOut_k + d_k
// with c = 0 (Forward Euler), Ts (Backward Euler) or Ts/2 (Trapezoidal).
#[test]
fn blocksim_linear_discrete_pid_follows_its_difference_equation() {
    let (ts, p, i, d, n, e_k) = (0.1_f64, 2., 1., 0.1, 5., 1.);
    let expected = |c_i: f64, c_f: f64| -> Vec<f64> {
        let (mut x_i, mut x_f) = (0., 0.);
        (0..5)
            .map(|_| {
                let i_out = x_i + c_i * (i * e_k);
                let d_k = n * (d * e_k - x_f) / (1. + n * c_f);
                x_i += ts * (i * e_k);
                x_f += ts * d_k;
                p * e_k + i_out + d_k
            })
            .collect()
    };
    for (integrator, filter, c_i, c_f) in [
        ("Forward Euler", "Forward Euler", 0., 0.),
        ("Trapezoidal", "Backward Euler", ts / 2., ts),
    ] {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "new_system('m');
                 add_block('simulink/Sources/Step','m/Step','Time','0');
                 add_block('simulink/Discrete/Discrete PID Controller','m/PID','SampleTime','0.1','P','2','I','1','D','0.1','N','5','IntegratorMethod','{integrator}','FilterMethod','{filter}');
                 add_block('simulink/Sinks/Out1','m/Out1');
                 add_line('m','Step/1','PID/1'); add_line('m','PID/1','Out1/1');
                 out = sim('m','SaveFormat','Array','Solver','FixedStepDiscrete','StopTime','0.4');"
            ),
        );
        holds(&mut e, "numel(out.tout) == 5");
        let got = values(&mut e, "out.yout");
        assert_eq!(got, expected(c_i, c_f), "{integrator} / {filter}");
    }
    // Forward Euler by hand: u = 2 + 0.1 k + 0.5^(k+1).
    let fe = expected(0., 0.);
    assert!((fe[0] - 2.5).abs() < 1e-15 && (fe[4] - 2.43125).abs() < 1e-14);
}

#[test]
fn blocksim_linear_errors_name_the_block() {
    let mut e = Engine::default();
    step_into(
        &mut e,
        "'simulink/Continuous/Transfer Fcn','m/B','Numerator','[1 2 3]','Denominator','[1 1]'",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/B'") && err.contains("improper"),
        "{err}"
    );
    run(
        &mut e,
        "delete_block('m/B');
         add_block('simulink/Continuous/State-Space','m/B','A','[1 2]');
         add_line('m','Step/1','B/1'); add_line('m','B/1','Out1/1');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/B'") && err.contains("A matrix must be square"),
        "{err}"
    );
    run(
        &mut e,
        "delete_block('m/B');
         add_block('simulink/Continuous/PID Controller','m/B','ExternalReset','rising');
         add_line('m','Step/1','B/1'); add_line('m','B/1','Out1/1');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/B'")
            && err.contains("ExternalReset")
            && err.contains("not supported yet"),
        "{err}"
    );
    run(&mut e, "set_param('m/B','ExternalReset','none');");
    run(&mut e, "out = sim('m','StopTime','1');");
}

// Analytic allocation bound: 100000 numerator rows times denominator
// order 10000 requires 1e9 doubles (8 GB) for C alone, above the matrix
// element limit. Reject it before allocating or running the solver.
#[test]
fn blocksim_linear_transfer_fcn_realization_size_is_checked_before_allocation() {
    let mut e = Engine::default();
    step_into(
        &mut e,
        "'simulink/Continuous/Transfer Fcn','m/B','Numerator','ones(100000,1)','Denominator','[1 zeros(1,10000)]'",
    );
    let started = std::time::Instant::now();
    let err = error(&mut e, "sim('m');");
    let elapsed = started.elapsed();
    assert!(
        err.contains("Error in 'm/B'") && err.contains("limit"),
        "{err}"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "realization admission took {elapsed:?}: {err}"
    );
}

/// Constant `value` into a two-input State-Space (A = -1, B = [1 1], C = 1,
/// D = [2 5]) into Out1.
fn two_input_state_space(e: &mut Engine, value: &str) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','{value}');
             add_block('simulink/Continuous/State-Space','m/SS','A','-1','B','[1 1]','C','1','D','[2 5]');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','C/1','SS/1'); add_line('m','SS/1','Out1/1');
             set_param('m','SaveFormat','Array');"
        ),
    );
}

// State-Space page: the input width is the number of columns of B (of D
// without states); a scalar is not expanded to the two inputs.
#[test]
fn state_space_input_width_scalar_is_refused() {
    let mut e = Engine::default();
    two_input_state_space(&mut e, "1");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/SS'")
            && err.contains("input width is 1")
            && err.contains("number of inputs of the system, 2"),
        "{err}"
    );
}

// Analytic: u = [1; 1] gives x' = -x + 2, x(0) = 0, so x = 2 (1 - e^-t) and
// y = x + 2 + 5. RK4 with h = 1e-3: global error about h^4 / 120, far below
// the 1e-6 tolerance.
#[test]
fn state_space_input_width_two_matches_analytic() {
    let mut e = Engine::default();
    two_input_state_space(&mut e, "[1;1]");
    run(
        &mut e,
        "out = sim('m','Solver','ode4','FixedStep','1e-3','StopTime','1');",
    );
    holds(&mut e, "out.tout(end) == 1");
    holds(&mut e, "abs(out.yout(end) - (2*(1 - exp(-1)) + 7)) <= 1e-6");
}

// A two-input State-Space in a loop through its own states: the loop input
// is taken as scalar while the dimensions settle, then has width 2.
// Analytic: x' = -x + 0.5 x, x(0) = [1; 2], so x(1) = [1; 2] e^-0.5.
#[test]
fn state_space_input_width_settles_in_a_loop() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Continuous/State-Space','m/SS','A','-eye(2)','B','eye(2)','C','eye(2)','D','zeros(2)','InitialCondition','[1 2]');
         add_block('simulink/Math Operations/Gain','m/G','Gain','0.5');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','SS/1','G/1'); add_line('m','G/1','SS/1'); add_line('m','SS/1','Out1/1');
         out = sim('m','SaveFormat','Array','Solver','ode4','FixedStep','1e-3','StopTime','1');",
    );
    holds(&mut e, "size(out.yout, 2) == 2");
    holds(&mut e, "abs(out.yout(end,:) - [1 2]*exp(-0.5)) <= 1e-9");
}

/// A history at 0, 0.01, ..., 1 plus a sample 1e-15 after 1 (a flushed step
/// end and the next major step), `u` at those times.
fn close_history(u: impl Fn(f64) -> f64) -> (std::collections::VecDeque<f64>, Vec<f64>) {
    let mut times: std::collections::VecDeque<f64> = (0..=100).map(|k| k as f64 / 100.).collect();
    times.push_back(1. + 1e-15);
    let values = times.iter().map(|t| u(*t)).collect();
    (times, values)
}

// Linear extrapolation of a ramp is exact whichever two samples it uses.
#[test]
fn transport_delay_close_samples_ramp_is_exact() {
    use matrust::blocksim::blocks::linear::transport_delay_sample;
    let (times, values) = close_history(|t| 2. * t - 1.);
    let tq = times[times.len() - 1] + 1e-3;
    let y = transport_delay_sample(&times, |k| values[k], tq);
    assert!((y - (2. * tq - 1.)).abs() <= 1e-12, "{y}");
}

// A sine whose newest sample carries a 1e-9 solver error: through the newest
// two samples (1e-15 apart) the slope would be about 1e6 and the value 1e-3
// later about 1e3 off. The result must stay within the samples' range
// widened by max |u'| * 1e-3 (= 1e-3) and near sin(tq): the secant over
// [0.99, 1] extrapolated by 1e-3 errs by about |u''| * 1e-3 * 0.011 / 2.
#[test]
fn transport_delay_close_samples_sine_is_bounded() {
    use matrust::blocksim::blocks::linear::transport_delay_sample;
    let (times, mut values) = close_history(f64::sin);
    *values.last_mut().unwrap() += 1e-9;
    let tq = times[times.len() - 1] + 1e-3;
    let y = transport_delay_sample(&times, |k| values[k], tq);
    let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(
        y >= lo - 1e-3 && y <= hi + 1e-3,
        "{y} outside [{lo}, {hi}] +- 1e-3"
    );
    assert!((y - tq.sin()).abs() <= 1e-5, "{y} vs {}", tq.sin());
    // One sample is held; inside the span the samples are interpolated.
    let one: std::collections::VecDeque<f64> = [0.5].into();
    assert_eq!(transport_delay_sample(&one, |_| 3., 0.7), 3.);
    let mid = transport_delay_sample(&times, |k| values[k], 0.505);
    assert!(
        (mid - (0.5f64.sin() + 0.51f64.sin()) / 2.).abs() <= 1e-15,
        "{mid}"
    );
}

// A delay shorter than the step extrapolates past the newest sample. The
// model has no states, so ode45 steps on the MaxStep grid h = 1e-3: the
// first step holds u(0) = 0 (error sin(h - 1e-4) < 9e-4), later steps
// extrapolate the secant of a unit sine with an error of about h^2.
#[test]
fn transport_delay_close_samples_short_delay_with_ode45() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Sine Wave','m/Sine','Amplitude','1','Frequency','1');
         add_block('simulink/Continuous/Transport Delay','m/TD','DelayTime','1e-4','InitialOutput','0');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Sine/1','TD/1'); add_line('m','TD/1','Out1/1');
         out = sim('m','SaveFormat','Array','Solver','ode45','StopTime','1','MaxStep','1e-3');
         late = out.tout >= 1e-4;",
    );
    holds(&mut e, "nnz(late) >= 1000");
    holds(
        &mut e,
        "abs(out.yout(late) - sin(out.tout(late) - 1e-4)) <= 1e-3",
    );
}
