//! Block simulation stage 2 step-end fix round, piece fa: findings of the
//! whole-step review (docs/ref/blocksim-s2-step-review.md). Each test names its
//! finding (report line) and its reference.
use matrust::{Array, Engine};
use std::time::{Duration, Instant};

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

/// Model `m`: `source` ('m/U') drives 'm/B' (`block`), whose output goes to
/// Out1; Array save format, fixed step `step` (none when empty), stop
/// time `stop`.
fn model(e: &mut Engine, source: &str, block: &str, step: &str, stop: &str) {
    let step = if step.is_empty() {
        String::new()
    } else {
        format!(",'FixedStep','{step}'")
    };
    run(
        e,
        &format!(
            "bdclose('all'); new_system('m');
             add_block({source});
             add_block({block});
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','U/1','B/1'); add_line('m','B/1','Out1/1');
             set_param('m','SaveFormat','Array','StopTime','{stop}'{step});"
        ),
    );
}

/// Runs the model and compares the output column with `expected` (a row)
/// to 1e-12.
fn yout_is(e: &mut Engine, expected: &str) {
    run(e, "out = sim('m');");
    holds(e, &format!("numel(out.yout) == numel({expected})"));
    holds(e, &format!("abs(out.yout' - ({expected})) <= 1e-12"));
}

// R4. Delay page, Enable port: "If the port is not enabled at the start of
// simulation, the Delay block outputs 0"; at the first enable the output is
// the initial condition; once disabled after having been enabled the block
// holds its last value. Length 1, IC 7, u = 9, enable [0 1 0], Ts = h = 1:
// y = [0 7 7].
#[test]
fn enabled_delay_is_zero_before_the_first_enable_and_holds_its_last_output() {
    let mut e = Engine::default();
    model(
        &mut e,
        "'simulink/Sources/Constant','m/U','Value','9'",
        "'simulink/Discrete/Enabled Delay','m/B','DelayLength','1','InitialCondition','7','SampleTime','1'",
        "1",
        "2",
    );
    run(
        &mut e,
        "add_block('simulink/Sources/Repeating Sequence Stair','m/E','OutValues','[0 1 0]','tsamp','1');
         add_line('m','E/1','B/2');",
    );
    yout_is(&mut e, "[0 7 7]");
    // Enabled from the start: IC, then the input (u(k - 1)).
    run(&mut e, "set_param('m/E','OutValues','[1 1 1]');");
    yout_is(&mut e, "[7 9 9]");
}

// R5. Delay page, initial output table: the output is zero from the start
// time to start + offset, then the initial condition. Length 1, IC 7,
// u = 9, Ts = [1 0.5], h = 0.5: y(0) = 0, y(0.5) = 7, y(1) = 7 (held),
// y(1.5) = 9.
#[test]
fn delay_is_zero_before_its_first_sample_hit() {
    let mut e = Engine::default();
    model(
        &mut e,
        "'simulink/Sources/Constant','m/U','Value','9'",
        "'simulink/Discrete/Delay','m/B','DelayLength','1','InitialCondition','7','SampleTime','[1 0.5]'",
        "0.5",
        "2",
    );
    yout_is(&mut e, "[0 7 7 9 9]");
}

// R6. Discrete Derivative page: y(t_n) = K u(t_n)/Ts - K u(t_{n-1})/Ts with Ts
// the block's sample time (here inherited from the Constant's 0.5, not the
// solver step 0.1) and the initial K u/Ts state 0: y(0) = 1/0.5 = 2, then
// 0 at t = 0.5 (held between hits).
#[test]
fn discrete_derivative_uses_the_inherited_sample_time() {
    let mut e = Engine::default();
    model(
        &mut e,
        "'simulink/Sources/Constant','m/U','Value','1','SampleTime','0.5'",
        "'simulink/Discrete/Discrete Derivative','m/B'",
        "0.1",
        "0.5",
    );
    yout_is(&mut e, "[2 2 2 2 2 0]");
}

// R7. PID Controller page, discrete-time I-only, Forward Euler:
// x(k+1) = x(k) + I Ts u(k) with Ts the inherited period 0.5 (Constant at
// 0.5), I = 1, u = 1: y(0) = 0, y(0.5) = 0.5 (held between hits; h = 0.1).
#[test]
fn pid_controller_discrete_inherits_the_source_period() {
    let mut e = Engine::default();
    model(
        &mut e,
        "'simulink/Sources/Constant','m/U','Value','1','SampleTime','0.5'",
        "'simulink/Continuous/PID Controller','m/B','Controller','I','TimeDomain','Discrete-time','I','1'",
        "0.1",
        "0.5",
    );
    yout_is(&mut e, "[0 0 0 0 0 0.5]");
}

// R8. Discrete-Time Integrator page: in a triggered subsystem 'Auto'
// behaves as 'Output' (y = IC at the first trigger, Backward Euler
// "Step 0: y(0) = IC") and T is the time since the previous trigger. That
// case is not built: the run is refused instead of giving 1 at the first
// trigger (the reference gives IC = 0).
#[test]
fn discrete_time_integrator_in_a_triggered_subsystem_is_refused() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/U','Value','1');
         add_block('simulink/Sources/Repeating Sequence Stair','m/T','OutValues','[0 1 0 1]','tsamp','1');
         add_block('simulink/Ports & Subsystems/Triggered Subsystem','m/Sub');
         add_block('simulink/Sinks/Out1','m/Out1');
         delete_line('m/Sub','In1/1','Out1/1');
         add_block('simulink/Discrete/Discrete-Time Integrator','m/Sub/B','IntegratorMethod','Integration: Backward Euler');
         add_line('m/Sub','In1/1','B/1'); add_line('m/Sub','B/1','Out1/1');
         add_line('m','U/1','Sub/1'); add_line('m','T/1','Sub/Trigger'); add_line('m','Sub/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','3','FixedStep','1');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("triggered subsystem is not supported yet"),
        "{err}"
    );
    // Accumulation methods (T = 1, 'Auto' = 'State') still run: rising
    // triggers at t = 1 and 3; Accumulation: Forward Euler y = x gives 0 at
    // the first (x becomes 1), held 0 at t = 2, then 1 at t = 3.
    run(
        &mut e,
        "set_param('m/Sub/B','IntegratorMethod','Accumulation: Forward Euler'); out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout', [0 0 0 1])");
}

// R9. Sine Wave page, sample based: y = A sin(2 pi (k + o) / p) + b with k
// counting the sample hits from 0 at the first one. Samples 4, Ts = h = 1,
// start time 1: k = 0, 1, 2, 3 at t = 1..4, y = [0 1 0 -1].
#[test]
fn sine_wave_sample_based_counts_from_the_first_hit() {
    let mut e = Engine::default();
    model(
        &mut e,
        "'simulink/Sources/Sine Wave','m/U','SineType','Sample based','Samples','4','Offset','0','SampleTime','1'",
        "'simulink/Math Operations/Gain','m/B'",
        "1",
        "4",
    );
    run(&mut e, "set_param('m','StartTime','1');");
    run(&mut e, "out = sim('m');");
    holds(&mut e, "abs(out.yout' - [0 1 0 -1]) <= 1e-12");
}

// R11. First Order Hold page, default 'Slow (Avoid Overshoot)':
// y(t) = M (t - T_k) + C_k with C_k = y(T_k) (continuous) and M the slope of
// the last two samples, so the output never jumps or overshoots. Repeating
// Sequence Stair [0 0 1 1] at Ts = 1, h = 0.5: y(2) = 0 (continuity),
// y(2.5) = 0.5, y(3) = 1, and max(y) = 1 (the old extrapolation gave 1 at
// t = 2 and 1.5 at 2.5).
#[test]
fn first_order_hold_slow_algorithm_is_continuous_without_overshoot() {
    let mut e = Engine::default();
    model(
        &mut e,
        "'simulink/Sources/Repeating Sequence Stair','m/U','OutValues','[0 0 1 1]','tsamp','1'",
        "'simulink/Discrete/First Order Hold','m/B'",
        "0.5",
        "6",
    );
    yout_is(&mut e, "[0 0 0 0 0 0.5 1 1 1 0.5 0 0 0]");
}

// R37. A First Order Hold period of 1e-40 cannot be resolved at t = 1
// (one ulp there is 2.2e-16): the run must end at once with an error, not
// search for the next hit forever.
#[test]
fn first_order_hold_refuses_a_period_below_the_time_resolution() {
    let mut e = Engine::default();
    model(
        &mut e,
        "'simulink/Sources/Clock','m/U'",
        "'simulink/Discrete/First Order Hold','m/B','SampleTime','1e-40'",
        "",
        "2",
    );
    run(&mut e, "set_param('m','Solver','ode45','StartTime','1');");
    let t0 = Instant::now();
    let err = error(&mut e, "sim('m');");
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "took {:?}",
        t0.elapsed()
    );
    assert!(
        err.contains("First Order Hold") && err.contains("1e-40"),
        "{err}"
    );
}

// R13. Product page, '*/': u1 / u2 = 1e308 / (1e308 + 1e308i) = (1 - i)/2
// (cancel the common factor 1e308; MATLAB-style scaled complex division
// must not overflow the denominator to give 0).
#[test]
fn product_divides_complex_values_near_overflow() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/A','Value','1e308');
         add_block('simulink/Sources/Constant','m/C','Value','1e308+1e308i');
         add_block('simulink/Math Operations/Product','m/B','Inputs','*/');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','A/1','B/1'); add_line('m','C/1','B/2'); add_line('m','B/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','1','FixedStep','1');
         out = sim('m');",
    );
    holds(&mut e, "abs(out.yout - (0.5 - 0.5i)) <= 1e-15");
    // Underflow side: 1e-308 / (1e-308 + 1e-308i) = (1 - i)/2 as well.
    run(
        &mut e,
        "set_param('m/A','Value','1e-308'); set_param('m/C','Value','1e-308+1e-308i'); out = sim('m');",
    );
    holds(&mut e, "abs(out.yout - (0.5 - 0.5i)) <= 1e-15");
}
