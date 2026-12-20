//! Stage 2 piece d2 through `sim`: Discrete-Time Integrator, Discrete
//! Transfer Fcn, Discrete State-Space, Discrete Zero-Pole and Discrete PID
//! Controller. Each model is built with the model-building API and run on
//! the fixed step 0.1 to t = 1 (11 samples); expected values come from
//! scipy.signal.dlsim / lfilter (tool/refs/blocksim/s2_d2.py, the name of
//! its line in the comment) or from a hand calculation of the difference
//! equation on the block's public reference page.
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
    run(
        e,
        &format!("ok__ = {condition}; ok__ = double(all(ok__(:)));"),
    );
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

/// Model `m`: `source` (a library path and dialog values, named 'm/U')
/// drives block 'm/B' (`block`), whose output goes to Out1; fixed step 0.1,
/// stop time 1.
fn model(e: &mut Engine, source: &str, block: &str) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block({source});
             add_block({block});
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','U/1','B/1'); add_line('m','B/1','Out1/1');
             set_param('m','SaveFormat','Array','StopTime','1','FixedStep','0.1');"
        ),
    );
}

const CLOCK: &str = "'simulink/Sources/Clock','m/U'";
const STEP: &str = "'simulink/Sources/Step','m/U','Time','0'";

/// The simulated output (column `col` of yout) as a row, compared with
/// `expected` to 1e-12.
fn yout_is(e: &mut Engine, expected: &str) {
    run(e, "out = sim('m');");
    holds(e, "numel(out.tout) == 11");
    holds(e, &format!("abs(out.yout(:,1)' - ({expected})) <= 1e-12"));
}

/// The error of a run, which must contain `text`.
fn sim_error(e: &mut Engine, text: &str) {
    let err = error(e, "sim('m');");
    assert!(err.contains(text), "{err}");
}

// scipy.signal.lfilter of the page's transfer functions (s2_d2.py dti_fe,
// dti_be, dti_tr): K = 2, Ts = 0.1, initial condition 1, u = t.
#[test]
fn discrete_time_integrator_methods_match_lfilter() {
    for (method, expected) in [
        (
            "Integration: Forward Euler",
            "[1.0 1.0 1.02 1.06 1.12 1.2 1.3 1.42 1.56 1.72 1.9]",
        ),
        (
            "Integration: Backward Euler",
            "[1.0 1.02 1.06 1.12 1.2 1.3 1.42 1.56 1.72 1.9 2.1]",
        ),
        (
            "Integration: Trapezoidal",
            "[1.0 1.01 1.04 1.09 1.16 1.25 1.36 1.49 1.64 1.81 2.0]",
        ),
    ] {
        let mut e = Engine::default();
        model(
            &mut e,
            CLOCK,
            &format!(
                "'simulink/Discrete/Discrete-Time Integrator','m/B','IntegratorMethod','{method}','gainval','2','InitialCondition','1','SampleTime','0.1'"
            ),
        );
        yout_is(&mut e, expected);
    }
    // Accumulation ignores the period: Forward Euler sums K u of the past
    // samples, 2 * (0 + 0.1 + ... ) + 1.
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete-Time Integrator','m/B','IntegratorMethod','Accumulation: Forward Euler','gainval','2','InitialCondition','1','SampleTime','0.1'",
    );
    yout_is(&mut e, "1 + 2 * [0 cumsum(0:0.1:0.9)]");
}

// Hand calculation of the page's Forward Euler steps with limits
// y(n) = x(n), x(n+1) = sat(y(n) + K T u(n)): K = 1, Ts = 0.1, limits
// [-0.05, 0.25], u = 1 until t = 0.55, then -1. The saturation port shows
// 1 at the upper limit, -1 at the lower; the state does not wind up.
#[test]
fn discrete_time_integrator_limits_hold_output_and_state() {
    let mut e = Engine::default();
    model(
        &mut e,
        "'simulink/Sources/Step','m/U','Time','0.55','Before','1','After','-1'",
        "'simulink/Discrete/Discrete-Time Integrator','m/B','SampleTime','0.1','LimitOutput','on','UpperSaturationLimit','0.25','LowerSaturationLimit','-0.05','ShowSaturationPort','on'",
    );
    run(
        &mut e,
        "add_block('simulink/Sinks/Out1','m/Out2'); add_line('m','B/2','Out2/1');",
    );
    yout_is(
        &mut e,
        "[0 0.1 0.2 0.25 0.25 0.25 0.25 0.15 0.05 -0.05 -0.05]",
    );
    holds(&mut e, "isequal(out.yout(:,2)', [0 0 0 1 1 1 1 0 0 -1 -1])");
}

// Hand calculation: Forward Euler, K = 1, Ts = 0.1, initial condition 1,
// u = t; a rising reset at t = 0.5 (Step at 0.45) sets the state back to 1
// in that step: x(n+1) = x(n) + 0.1 t(n).
#[test]
fn discrete_time_integrator_rising_reset_restarts_from_the_initial_condition() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete-Time Integrator','m/B','SampleTime','0.1','InitialCondition','1','ExternalReset','rising'",
    );
    run(
        &mut e,
        "add_block('simulink/Sources/Step','m/R','Time','0.45'); add_line('m','R/1','B/2');",
    );
    yout_is(&mut e, "[1 1 1.01 1.03 1.06 1 1.05 1.11 1.18 1.26 1.35]");
}

#[test]
fn discrete_time_integrator_rejects_crossed_limits_and_unknown_methods() {
    let mut e = Engine::default();
    model(
        &mut e,
        STEP,
        "'simulink/Discrete/Discrete-Time Integrator','m/B','SampleTime','0.1','LimitOutput','on','UpperSaturationLimit','-1','LowerSaturationLimit','1'",
    );
    sim_error(&mut e, "must not exceed 'UpperSaturationLimit'");
    run(
        &mut e,
        "set_param('m/B','LimitOutput','off','IntegratorMethod','Integration: Midpoint');",
    );
    sim_error(&mut e, "invalid setting 'Integration: Midpoint'");
    run(
        &mut e,
        "set_param('m/B','IntegratorMethod','Integration: Forward Euler','SampleTime','0');",
    );
    sim_error(&mut e, "must be a discrete sample time");
}

// Sample-time inheritance: -1 takes the fixed step 0.1, so the Forward
// Euler values equal s2_d2.py dti_fe; a variable-step run has no step to
// take and is refused.
#[test]
fn discrete_time_integrator_inherited_sample_time_takes_the_fixed_step() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete-Time Integrator','m/B','gainval','2','InitialCondition','1','SampleTime','-1'",
    );
    yout_is(
        &mut e,
        "[1.0 1.0 1.02 1.06 1.12 1.2 1.3 1.42 1.56 1.72 1.9]",
    );
    run(&mut e, "set_param('m','Solver','ode45');");
    sim_error(&mut e, "needs a fixed-step solver");
}

// scipy.signal.dlsim (s2_d2.py dtf_ramp, dtf_ramp_a0_2):
// (z + 0.5)/(z^2 - 0.8 z + 0.15), Ts 0.1, u = t; the same over a
// denominator with leading coefficient 2 halves it.
#[test]
fn discrete_transfer_fcn_matches_dlsim() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete Transfer Fcn','m/B','Numerator','[1 0.5]','Denominator','[1 -0.8 0.15]','SampleTime','0.1'",
    );
    yout_is(
        &mut e,
        "[0.0 0.0 0.1 0.33 0.649 1.0197 1.41841 1.831773 2.2526569 2.67735957 3.103989121]",
    );
    run(&mut e, "set_param('m/B','Denominator','[2 -1.6 0.3]');");
    yout_is(
        &mut e,
        "[0.0 0.0 0.05 0.165 0.3245 0.50985 0.709205 0.9158865 1.12632845 1.338679785 1.5519945605]",
    );
}

#[test]
fn discrete_transfer_fcn_rejects_improper_and_bad_initial_states() {
    let mut e = Engine::default();
    model(
        &mut e,
        STEP,
        "'simulink/Discrete/Discrete Transfer Fcn','m/B','Numerator','[1 2 3]','Denominator','[1 0.5]','SampleTime','0.1'",
    );
    sim_error(&mut e, "improper");
    run(
        &mut e,
        "set_param('m/B','Numerator','1','Denominator','[1 -0.8 0.15]','InitialStates','[1 2 3]');",
    );
    sim_error(
        &mut e,
        "'InitialStates' must be a scalar or a vector of 2 elements",
    );
    run(
        &mut e,
        "set_param('m/B','InitialStates','0','ExternalReset','Rising');",
    );
    sim_error(&mut e, "not supported yet");
}

// Discrete Transfer Fcn page example 4/(2z+3): y1 = 4 x1 and
// x2 = (u1 - 3 x1)/2, so InitialStates 1 with u = 0 gives y = 4, -6, 9.
#[test]
fn discrete_transfer_fcn_initial_states_are_delay_outputs() {
    let mut e = Engine::default();
    model(
        &mut e,
        "'simulink/Sources/Constant','m/U','Value','0'",
        "'simulink/Discrete/Discrete Transfer Fcn','m/B','Numerator','4','Denominator','[2 3]','InitialStates','1'",
    );
    run(&mut e, "set_param('m','FixedStep','1','StopTime','2');");
    run(&mut e, "out = sim('m');");
    holds(&mut e, "isequal(out.yout', [4 -6 9])");
}

// Default dialog: 1/(z + 0.5), Ts = 1 (Discrete Transfer Fcn page), unit
// step from t = 0 with fixed step 1: y(k) = (1 - (-0.5)^k)/1.5.
#[test]
fn discrete_transfer_fcn_default_dialog_runs_at_period_one() {
    let mut e = Engine::default();
    model(
        &mut e,
        STEP,
        "'simulink/Discrete/Discrete Transfer Fcn','m/B'",
    );
    run(&mut e, "set_param('m','FixedStep','1','StopTime','4');");
    run(&mut e, "out = sim('m');");
    holds(&mut e, "abs(out.yout' - (1 - (-0.5).^(0:4))/1.5) <= 1e-12");
}

// scipy.signal.dlsim (s2_d2.py dss_ramp_x0): A = [0.5 0.1; -0.2 0.9],
// B = [1; 0.5], C = [1 -1], D = 0.25, x0 = [1; -2], Ts 0.1, u = t.
#[test]
fn discrete_state_space_matches_dlsim() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete State-Space','m/B','A','[0.5 0.1; -0.2 0.9]','B','[1; 0.5]','C','[1 -1]','D','0.25','InitialCondition','[1; -2]','SampleTime','0.1'",
    );
    yout_is(
        &mut e,
        "[3.0 2.325 1.91 1.658 1.512 1.43779 1.414266 1.4279611 1.46994052 1.534025011 1.615762971]",
    );
}

#[test]
fn discrete_state_space_rejects_bad_matrices_and_widths() {
    let mut e = Engine::default();
    model(
        &mut e,
        STEP,
        "'simulink/Discrete/Discrete State-Space','m/B','A','[1 2]','SampleTime','0.1'",
    );
    sim_error(&mut e, "the A matrix must be square");
    // Two inputs (columns of B) but a scalar input signal.
    run(
        &mut e,
        "set_param('m/B','A','0.5','B','[1 1]','D','[0 0]');",
    );
    sim_error(&mut e, "must equal the number of inputs of the system, 2");
}

// scipy.signal.dlsim of zpk2tf (s2_d2.py dzp_step): zero 0.5, poles
// 0.6 +- 0.3i, gain 2, Ts 0.1, unit step.
#[test]
fn discrete_zero_pole_matches_dlsim() {
    let mut e = Engine::default();
    model(
        &mut e,
        STEP,
        "'simulink/Discrete/Discrete Zero-Pole','m/B','Zeros','0.5','Poles','[0.6+0.3i 0.6-0.3i]','Gain','2','SampleTime','0.1'",
    );
    yout_is(
        &mut e,
        "[0.0 2.0 3.4 4.18 4.486 4.5022 4.38394 4.234738 4.1089126 4.02506302 3.981064954]",
    );
}

#[test]
fn discrete_zero_pole_rejects_unpaired_complex_poles_and_continuous_time() {
    let mut e = Engine::default();
    model(
        &mut e,
        STEP,
        "'simulink/Discrete/Discrete Zero-Pole','m/B','Poles','[0.6+0.3i 0.5]','SampleTime','0.1'",
    );
    sim_error(&mut e, "complex-conjugate pairs");
    run(
        &mut e,
        "set_param('m/B','Poles','[0 0.5]','SampleTime','0');",
    );
    sim_error(&mut e, "must be a discrete sample time");
}

// scipy.signal.lfilter of the page's discrete PID (s2_d2.py
// pid_be_tr_ramp): parallel P = 2, I = 1, D = 0.1, N = 5, Ts = 0.1,
// Backward Euler integrator I Ts z/(z-1), Trapezoidal filter
// D N/(1 + N Ts/2 (z+1)/(z-1)), open loop on u = t.
#[test]
fn discrete_pid_controller_backward_euler_trapezoidal_matches_lfilter() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete PID Controller','m/B','SampleTime','0.1','P','2','I','1','D','0.1','N','5','IntegratorMethod','Backward Euler','FilterMethod','Trapezoidal'",
    );
    yout_is(
        &mut e,
        "[0.0 0.25 0.494 0.7384 0.98704 1.242224 1.5053344 1.77720064 2.058320384 2.3489922304 2.64939533824]",
    );
}

// Sample-time inheritance: the default SampleTime -1 takes the fixed step
// 0.1 and gives the values of the explicit period above; a variable-step
// run is refused.
#[test]
fn discrete_pid_controller_inherited_sample_time_takes_the_fixed_step() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete PID Controller','m/B','P','2','I','1','D','0.1','N','5','IntegratorMethod','Backward Euler','FilterMethod','Trapezoidal'",
    );
    yout_is(
        &mut e,
        "[0.0 0.25 0.494 0.7384 0.98704 1.242224 1.5053344 1.77720064 2.058320384 2.3489922304 2.64939533824]",
    );
    run(&mut e, "set_param('m','Solver','ode45');");
    sim_error(&mut e, "needs a fixed-step solver");
}
