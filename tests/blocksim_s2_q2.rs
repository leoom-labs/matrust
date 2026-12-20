//! Block simulation stage 2, piece `q2`: the resolved sample-time hook
//! (`SimBlock::set_resolved_sample_time`) and the rows that need it:
//! Weighted Sample Time Math, Rate Limiter discrete mode, First Order Hold
//! InitialOutput + inherited input sample time, Rate Transition
//! Deterministic 'off'. Expected values are the closed forms named in each
//! test's comment, from the public block reference pages
//! (https://www.mathworks.com/help/simulink/slref/<block>.html).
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

/// A fresh model `m` saved as an array, then `code` (add_block, add_line).
fn model(e: &mut Engine, code: &str) {
    run(
        e,
        &format!("bdclose('all'); new_system('m'); set_param('m','SaveFormat','Array'); {code}"),
    );
}

/// Runs `m` with ode1 at a fixed step to `stop`.
fn sim(e: &mut Engine, step: &str, stop: &str) {
    run(
        e,
        &format!(
            "out = sim('m','Solver','ode1','FixedStep','{step}','StopTime','{stop}'); t = out.tout; y = out.yout;"
        ),
    );
}

/// The error text of running `m`.
fn sim_error(e: &mut Engine) -> String {
    error(
        e,
        "out = sim('m','Solver','ode1','FixedStep','0.1','StopTime','1');",
    )
}

fn assert_contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{part}' not in: {text}");
}

// ---- Weighted Sample Time Math ----

// Weighted Sample Time Math page: '+' u + Ts*w, '-' u - Ts*w, '*' u*(Ts*w),
// '/' u/(Ts*w), 'Ts Only' Ts*w, '1/Ts Only' 1/(Ts*w), with Ts the block's
// sample time, here inherited (-1) from a Digital Clock at 0.2: Ts*w = 0.5.
#[test]
fn weighted_sample_time_math_operations_use_the_inherited_ts() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Digital Clock','m/D','SampleTime','0.2');
         add_block('simulink/Math Operations/Weighted Sample Time Math','m/W','weightValue','2.5');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','D/1','W/1'); add_line('m','W/1','Out1/1');",
    );
    for (op, want) in [
        ("+", "t + 0.5"),
        ("-", "t - 0.5"),
        ("*", "t * 0.5"),
        ("/", "t / 0.5"),
        ("Ts Only", "0.5 + 0 * t"),
        ("1/Ts Only", "2 + 0 * t"),
    ] {
        run(&mut e, &format!("set_param('m/W','TsampMathOp','{op}');"));
        sim(&mut e, "0.2", "1");
        holds(&mut e, "numel(t) == 6");
        holds(&mut e, &format!("max(abs(y - ({want}))) < 1e-12"));
    }
}

// Edge: Ts must be discrete (a continuous Clock input resolves the block
// to continuous); bad Operation and weight values are refused.
#[test]
fn weighted_sample_time_math_needs_a_discrete_sample_time() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Clock','m/C');
         add_block('simulink/Math Operations/Weighted Sample Time Math','m/W');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','W/1'); add_line('m','W/1','Out1/1');",
    );
    assert_contains(&sim_error(&mut e), "needs a discrete sample time");
    run(&mut e, "set_param('m/W','weightValue','inf');");
    assert_contains(&sim_error(&mut e), "weightValue");
    run(
        &mut e,
        "set_param('m/W','weightValue','1','TsampMathOp','Ts^2');",
    );
    assert_contains(&sim_error(&mut e), "TsampMathOp");
}

// ---- Rate Limiter ----

// Rate Limiter page, discrete mode: y(-1) = InitialCondition and the rate
// (u(i) - y(i-1)) / Ts is limited. Ts = 0.5 (inherited from the Constant),
// rising limit 2: at most +1 per sample from IC 1 towards 5:
// y = 2, 3, 4, 5, 5, 5 at t = 0, 0.5, ..., 2.5.
#[test]
fn rate_limiter_discrete_mode_starts_from_the_initial_condition() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','5','SampleTime','0.5');
         add_block('simulink/Discontinuities/Rate Limiter','m/L','RisingSlewLimit','2','FallingSlewLimit','-2','InitialCondition','1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','L/1'); add_line('m','L/1','Out1/1');",
    );
    sim(&mut e, "0.5", "2.5");
    holds(&mut e, "numel(t) == 6");
    holds(&mut e, "max(abs(y(:)' - [2 3 4 5 5 5])) < 1e-12");
    // Falling: from IC 1 towards -5 at -2 per second: 0, -1, -2, ...
    run(&mut e, "set_param('m/C','Value','-5');");
    sim(&mut e, "0.5", "2.5");
    holds(&mut e, "max(abs(y(:)' - [0 -1 -2 -3 -4 -5])) < 1e-12");
}

// Edge: in discrete mode the initial condition must be scalar or match the
// signal width (vector input [0 3], IC [1 2 3]); a scalar IC expands.
#[test]
fn rate_limiter_discrete_initial_condition_width_is_checked() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','[0 3]','SampleTime','1');
         add_block('simulink/Discontinuities/Rate Limiter','m/L','RisingSlewLimit','1','FallingSlewLimit','-1','InitialCondition','[1 2 3]');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','L/1'); add_line('m','L/1','Out1/1');",
    );
    assert_contains(&sim_error(&mut e), "InitialCondition");
    // IC 1 for both: y(0) = [0 2] (|change| <= 1 * Ts), y(1) = [0 3].
    run(&mut e, "set_param('m/L','InitialCondition','1');");
    sim(&mut e, "1", "2");
    holds(&mut e, "max(max(abs(y - [0 2; 0 3; 0 3]))) < 1e-12");
}

// ---- First Order Hold ----

// First Order Hold page: InitialOutput until the time exceeds the first
// sample hit, then the default 'Slow (Avoid Overshoot)' algorithm
// y(t) = M (t - T_k) + C_k, C_k = y(T_k) (continuous), M the slope of the
// last two samples (fix round fa, R11). Input: a Clock through a Zero-Order
// Hold at [0.5 0.25] (Ts and offset inherited): y = 7 up to t = 0.75 (one
// sample: slope 0), then slope 1 from 7: y = 7 + (t - 0.75).
#[test]
fn first_order_hold_inherits_the_input_sample_time_and_initial_output() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Clock','m/C');
         add_block('simulink/Discrete/Zero-Order Hold','m/Z','SampleTime','[0.5 0.25]');
         add_block('simulink/Discrete/First Order Hold','m/F','InitialOutput','7');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','Z/1'); add_line('m','Z/1','F/1'); add_line('m','F/1','Out1/1');",
    );
    sim(&mut e, "0.05", "2");
    holds(&mut e, "numel(t) == 41");
    run(&mut e, "want = 7 + max(t - 0.75, 0);");
    holds(&mut e, "max(abs(y - want)) < 1e-9");
}

// Edge: with SampleTime -1 (the default) the input must be discrete
// (AllowContinuousInput 'off'); the options not built yet are refused.
#[test]
fn first_order_hold_refuses_a_continuous_input() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Clock','m/C');
         add_block('simulink/Discrete/First Order Hold','m/F');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','F/1'); add_line('m','F/1','Out1/1');",
    );
    assert_contains(&sim_error(&mut e), "must have a discrete sample time");
    run(&mut e, "set_param('m/F','AllowContinuousInput','on');");
    assert_contains(&sim_error(&mut e), "AllowContinuousInput");
    run(
        &mut e,
        "set_param('m/F','AllowContinuousInput','off','OutputAlgorithm','Fast (Minimize Error)');",
    );
    assert_contains(&sim_error(&mut e), "OutputAlgorithm");
    run(
        &mut e,
        "set_param('m/F','OutputAlgorithm','Slow (Avoid Overshoot)','InitialOutput','nan');",
    );
    assert_contains(&sim_error(&mut e), "InitialOutput");
}

// ---- Rate Transition ----

// Rate Transition page table: slow to fast with Deterministic 'off' ('Db_buf')
// or Integrity 'off' ('Copy') has no one-slow-period delay in a
// single-tasking simulation: y = the latest slow input 0.5 * floor(t / 0.5),
// X0 unused; deterministic ('1/z') gives the delayed value, X0 first.
#[test]
fn rate_transition_deterministic_off_has_no_delay() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Digital Clock','m/D','SampleTime','0.5');
         add_block('simulink/Signal Attributes/Rate Transition','m/RT','OutPortSampleTime','0.1','X0','-1','Deterministic','off');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','D/1','RT/1'); add_line('m','RT/1','Out1/1');",
    );
    sim(&mut e, "0.1", "2");
    holds(&mut e, "numel(t) == 21");
    run(&mut e, "k = floor(round(t * 10) / 5); held = k * 0.5;");
    holds(&mut e, "max(abs(y - held)) < 1e-12");
    run(
        &mut e,
        "set_param('m/RT','Deterministic','on','Integrity','off');",
    );
    sim(&mut e, "0.1", "2");
    holds(&mut e, "max(abs(y - held)) < 1e-12");
    run(&mut e, "set_param('m/RT','Integrity','on');");
    sim(&mut e, "0.1", "2");
    run(&mut e, "want = held - 0.5; want(k == 0) = -1;");
    holds(&mut e, "max(abs(y - want)) < 1e-12");
}

// Edge: non-deterministic transfer accepts rates that are not multiples
// (0.3 in, 0.2 out: y(t) = 0.3 * floor(t / 0.3) at t = 0, 0.2, ..., 1.2);
// 'Multiple of input port sample time' stays refused.
#[test]
fn rate_transition_deterministic_off_accepts_rates_that_are_not_multiples() {
    let mut e = Engine::default();
    model(
        &mut e,
        "add_block('simulink/Sources/Digital Clock','m/D','SampleTime','0.3');
         add_block('simulink/Signal Attributes/Rate Transition','m/RT','OutPortSampleTime','0.2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','D/1','RT/1'); add_line('m','RT/1','Out1/1');",
    );
    assert_contains(&sim_error(&mut e), "whole multiple");
    run(&mut e, "set_param('m/RT','Deterministic','off');");
    sim(&mut e, "0.1", "1.2");
    run(
        &mut e,
        "tt = t(abs(t / 0.2 - round(t / 0.2)) < 1e-9); yy = y(abs(t / 0.2 - round(t / 0.2)) < 1e-9);",
    );
    holds(&mut e, "numel(tt) == 7");
    holds(
        &mut e,
        "max(abs(yy - 0.3 * floor(round(tt * 10) / 3))) < 1e-12",
    );
    run(
        &mut e,
        "set_param('m/RT','OutPortSampleTimeOpt','Multiple of input port sample time');",
    );
    assert_contains(&sim_error(&mut e), "not supported yet");
}
