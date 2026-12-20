//! Stage 2 piece d1 through `sim`: Delay, Enabled Delay, Resettable Delay,
//! Discrete FIR Filter, Discrete Derivative, Zero-Order Hold, Memory, Tapped
//! Delay, Difference, Transfer Fcn First Order and Transfer Fcn Lead or Lag.
//! Each model is built with the model-building API and run on the fixed
//! step 0.1 to t = 1 (11 samples); expected values are hand calculations of
//! the difference equation on each block's public reference page, or the
//! scipy.signal.lfilter value named in the comment.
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

/// The simulated output as a row, compared with `expected` to 1e-12.
fn yout_is(e: &mut Engine, expected: &str) {
    run(e, "out = sim('m');");
    holds(e, "numel(out.tout) == 11");
    holds(e, &format!("abs(out.yout' - ({expected})) <= 1e-12"));
}

/// The error of a run, which must name the block and contain `text`.
fn sim_error(e: &mut Engine, text: &str) {
    let err = error(e, "sim('m');");
    assert!(err.contains("m/B") && err.contains(text), "{err}");
}

// Hand calculation: y(k) = u(k - 3) with u = t and initial condition 0.
#[test]
fn delay_length_three_shifts_three_samples() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Delay','m/B','DelayLength','3'",
    );
    yout_is(&mut e, "[0 0 0 0 0.1 0.2 0.3 0.4 0.5 0.6 0.7]");
}

// Hand calculation: a rising reset at t = 0.5 (Step at 0.45) shows the
// initial condition 5 at once and refills both states with it.
#[test]
fn delay_rising_reset_reloads_the_initial_condition() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Delay','m/B','InitialCondition','5','ExternalReset','Rising'",
    );
    run(
        &mut e,
        "add_block('simulink/Sources/Step','m/R','Time','0.45'); add_line('m','R/1','B/2');",
    );
    yout_is(&mut e, "[5 5 0 0.1 0.2 5 5 0.5 0.6 0.7 0.8]");
}

// Delay page: a delay length of 0 passes the input through.
#[test]
fn delay_length_zero_feeds_through() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Delay','m/B','DelayLength','0'",
    );
    yout_is(&mut e, "0:0.1:1");
}

#[test]
fn delay_rejects_a_fractional_length() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Delay','m/B','DelayLength','1.5'",
    );
    sim_error(&mut e, "'DelayLength' must be a whole number");
}

// Hand calculation: the Enabled Delay (length 2) holds its states while the
// enable input (Step at 0.45) is 0 and shifts once it is 1.
#[test]
fn enabled_delay_holds_while_disabled() {
    let mut e = Engine::default();
    model(&mut e, CLOCK, "'simulink/Discrete/Enabled Delay','m/B'");
    run(
        &mut e,
        "add_block('simulink/Sources/Step','m/E','Time','0.45'); add_line('m','E/1','B/2');",
    );
    holds(&mut e, "strcmp(get_param('m/B','DelayLength'),'2')");
    holds(&mut e, "strcmp(get_param('m/B','ShowEnablePort'),'on')");
    yout_is(&mut e, "[0 0 0 0 0 0 0 0.5 0.6 0.7 0.8]");
}

#[test]
fn enabled_delay_rejects_a_vector_enable() {
    let mut e = Engine::default();
    model(&mut e, CLOCK, "'simulink/Discrete/Enabled Delay','m/B'");
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/E','Value','[1 1]'); add_line('m','E/1','B/2');",
    );
    sim_error(&mut e, "the Enable input must be a scalar");
}

// Hand calculation: the Resettable Delay (length 2) starts from the x0
// input (7) and reloads it at the rising reset at t = 0.5.
#[test]
fn resettable_delay_reloads_the_x0_input() {
    let mut e = Engine::default();
    model(&mut e, CLOCK, "'simulink/Discrete/Resettable Delay','m/B'");
    run(
        &mut e,
        "add_block('simulink/Sources/Step','m/R','Time','0.45'); add_line('m','R/1','B/2');
         add_block('simulink/Sources/Constant','m/X0','Value','7'); add_line('m','X0/1','B/3');",
    );
    yout_is(&mut e, "[7 7 0 0.1 0.2 7 7 0.5 0.6 0.7 0.8]");
}

#[test]
fn resettable_delay_refuses_level_hold() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Resettable Delay','m/B','ExternalReset','Level hold'",
    );
    run(
        &mut e,
        "add_block('simulink/Sources/Step','m/R','Time','0.45'); add_line('m','R/1','B/2');
         add_block('simulink/Sources/Constant','m/X0','Value','7'); add_line('m','X0/1','B/3');",
    );
    sim_error(&mut e, "'Level hold' is not supported yet");
}

// scipy.signal.lfilter([1, 2, 3], [1], [0, 0.1, ..., 1.0])
// = [0, 0.1, 0.4, 1.0, 1.6, 2.2, 2.8, 3.4, 4.0, 4.6, 5.2].
#[test]
fn discrete_fir_filter_three_taps_match_lfilter() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete FIR Filter','m/B','Coefficients','[1 2 3]'",
    );
    yout_is(&mut e, "[0 0.1 0.4 1.0 1.6 2.2 2.8 3.4 4.0 4.6 5.2]");
}

// scipy.signal.lfilter([0.5, 0.5], [1], t): the default two-tap average,
// applied to each element of a 2-wide input (t and 2t).
#[test]
fn discrete_fir_filter_default_averages_each_element() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete FIR Filter','m/B'",
    );
    run(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/G','Gain','[1 2]');
         delete_line('m','U/1','B/1'); add_line('m','U/1','G/1'); add_line('m','G/1','B/1');
         out = sim('m');",
    );
    holds(&mut e, "isequal(size(out.yout), [11 2])");
    let avg = "[0 0.05:0.1:0.95]'";
    holds(
        &mut e,
        &format!("abs(out.yout - [{avg}, 2*{avg}]) <= 1e-12"),
    );
}

#[test]
fn discrete_fir_filter_rejects_empty_coefficients() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete FIR Filter','m/B','Coefficients','[]'",
    );
    sim_error(&mut e, "'Coefficients' must not be empty");
}

// Hand calculation (Discrete Derivative page): y = K u/Ts - K u(k-1)/Ts
// with K = 2, Ts = 0.1, u = t, and K*u(-1)/Ts = 1 at the start.
#[test]
fn discrete_derivative_scales_the_slope() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete Derivative','m/B','gainval','2','ICPrevScaledInput','1'",
    );
    yout_is(&mut e, "[-1 2*ones(1,10)]");
}

#[test]
fn discrete_derivative_needs_a_fixed_step_and_a_scalar_gain() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Discrete Derivative','m/B'",
    );
    let err = error(&mut e, "sim('m','Solver','VariableStepDiscrete');");
    assert!(err.contains("fixed-step solver"), "{err}");
    run(&mut e, "set_param('m/B','gainval','[1 2]');");
    sim_error(&mut e, "'gainval' must be a scalar");
}

// Hand calculation: sample time [0.2 0.1] hits t = 0.1, 0.3, ..., 0.9; the
// output is 0 before the first hit and holds between hits.
#[test]
fn zero_order_hold_offset() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Zero-Order Hold','m/B','SampleTime','[0.2 0.1]'",
    );
    yout_is(&mut e, "[0 0.1 0.1 0.3 0.3 0.5 0.5 0.7 0.7 0.9 0.9]");
}

// Sample time -1: the block inherits the rate of what drives it. Behind a
// Zero-Order Hold of period 0.3 it holds the same samples; behind the clock
// (the base rate) it copies every step.
#[test]
fn zero_order_hold_inherits_its_sample_time() {
    let mut e = Engine::default();
    model(&mut e, CLOCK, "'simulink/Discrete/Zero-Order Hold','m/B'");
    yout_is(&mut e, "0:0.1:1");
    run(
        &mut e,
        "add_block('simulink/Discrete/Zero-Order Hold','m/H','SampleTime','0.3');
         delete_line('m','U/1','B/1'); add_line('m','U/1','H/1'); add_line('m','H/1','B/1');",
    );
    yout_is(&mut e, "[0 0 0 0.3 0.3 0.3 0.6 0.6 0.6 0.9 0.9]");
}

#[test]
fn zero_order_hold_rejects_a_continuous_sample_time() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Zero-Order Hold','m/B','SampleTime','0'",
    );
    sim_error(&mut e, "must be a discrete sample time or -1");
}

// Hand calculation: the input of the previous step, X0 = 3 at first.
#[test]
fn memory_outputs_the_previous_step() {
    let mut e = Engine::default();
    model(&mut e, CLOCK, "'simulink/Discrete/Memory','m/B','X0','3'");
    yout_is(&mut e, "[3 0:0.1:0.9]");
}

#[test]
fn memory_rejects_a_bad_inherit_setting() {
    let mut e = Engine::default();
    let err = error(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/U');
         add_block('simulink/Discrete/Memory','m/B','InheritSampleTime','maybe');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','U/1','B/1'); add_line('m','B/1','Out1/1');
         sim('m','FixedStep','0.1');",
    );
    assert!(
        err.contains("InheritSampleTime") && err.contains("'on' or 'off'"),
        "{err}"
    );
}

// Hand calculation: 3 delays, oldest first: [u(k-3) u(k-2) u(k-1)].
#[test]
fn tapped_delay_orders_oldest_first() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Tapped Delay','m/B','NumDelays','3','vinit','-1'",
    );
    run(&mut e, "out = sim('m');");
    holds(&mut e, "isequal(size(out.yout), [11 3])");
    holds(&mut e, "out.yout(1,:) == [-1 -1 -1]");
    holds(&mut e, "abs(out.yout(2,:) - [-1 -1 0]) <= 1e-12");
    holds(&mut e, "abs(out.yout(6,:) - [0.2 0.3 0.4]) <= 1e-12");
}

// Hand calculation: newest first with the current input:
// [u(k) u(k-1) u(k-2)].
#[test]
fn tapped_delay_newest_first_with_the_current_input() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Tapped Delay','m/B','NumDelays','2','DelayOrder','Newest','includeCurrent','on'",
    );
    run(&mut e, "out = sim('m');");
    holds(&mut e, "isequal(size(out.yout), [11 3])");
    holds(&mut e, "abs(out.yout(2,:) - [0.1 0 0]) <= 1e-12");
    holds(&mut e, "abs(out.yout(11,:) - [1 0.9 0.8]) <= 1e-12");
}

#[test]
fn tapped_delay_rejects_a_vector_input_and_zero_delays() {
    let mut e = Engine::default();
    model(
        &mut e,
        "'simulink/Sources/Constant','m/U','Value','[1 2]'",
        "'simulink/Discrete/Tapped Delay','m/B'",
    );
    sim_error(&mut e, "the Tapped Delay input must be a scalar");
    run(
        &mut e,
        "set_param('m/U','Value','1'); set_param('m/B','NumDelays','0');",
    );
    sim_error(&mut e, "'NumDelays' must be a whole number");
}

// Hand calculation: y = u(k) - u(k-1) with u(-1) = 0.5.
#[test]
fn difference_of_successive_inputs() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Difference','m/B','ICPrevInput','0.5'",
    );
    yout_is(&mut e, "[-0.5 0.1*ones(1,10)]");
}

#[test]
fn difference_rejects_a_nonfinite_initial_input() {
    let mut e = Engine::default();
    model(
        &mut e,
        CLOCK,
        "'simulink/Discrete/Difference','m/B','ICPrevInput','inf'",
    );
    sim_error(&mut e, "'ICPrevInput' must be finite");
}

// scipy.signal.lfilter([0.5], [1, -0.5], ones(11)) = 1 - 0.5^(k+1): the
// unit step response of (1-p) z/(z-p) with p = 0.5 (unit DC gain).
#[test]
fn transfer_fcn_first_order_step() {
    let mut e = Engine::default();
    model(
        &mut e,
        STEP,
        "'simulink/Discrete/Transfer Fcn First Order','m/B','PoleZ','0.5'",
    );
    yout_is(&mut e, "1 - 0.5.^((0:10) + 1)");
}

#[test]
fn transfer_fcn_first_order_rejects_a_vector_pole() {
    let mut e = Engine::default();
    model(
        &mut e,
        STEP,
        "'simulink/Discrete/Transfer Fcn First Order','m/B','PoleZ','[0.5 0.6]'",
    );
    sim_error(&mut e, "'PoleZ' must be a scalar");
}

// scipy.signal.lfilter([1, -0.25], [1, -0.5], ones(11)) = 1.5 - 0.5^(k+1):
// instantaneous gain 1, DC gain (1-z)/(1-p) = 1.5.
#[test]
fn transfer_fcn_lead_or_lag_step() {
    let mut e = Engine::default();
    model(
        &mut e,
        STEP,
        "'simulink/Discrete/Transfer Fcn Lead or Lag','m/B','PoleZ','0.5','ZeroZ','0.25'",
    );
    yout_is(&mut e, "1.5 - 0.5.^((0:10) + 1)");
}

#[test]
fn transfer_fcn_lead_or_lag_rejects_an_undefined_zero() {
    let mut e = Engine::default();
    model(
        &mut e,
        STEP,
        "'simulink/Discrete/Transfer Fcn Lead or Lag','m/B','ZeroZ','zz_undefined'",
    );
    sim_error(&mut e, "'ZeroZ' ('zz_undefined') cannot be evaluated");
}
