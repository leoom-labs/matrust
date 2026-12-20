//! Variable-step simulation through `sim`: ode45 ... ode23tb over
//! `engine::ode_api::integrate`, zero-crossing location (Abs, Sign,
//! Saturation, Relay, Hit Crossing) and time hits (Step). Each test builds its
//! model with the model-building API and compares with an analytic solution
//! or a SciPy value named in its comment. Block behaviour follows the public
//! block reference pages (https://www.mathworks.com/help/simulink/slref/<block>.html).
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
        other => {
            let _ = e.execute(&format!("disp({condition})"));
            panic!("{condition} is false ({other:?})")
        }
    }
}

fn scalar(e: &mut Engine, expression: &str) -> f64 {
    run(e, &format!("value__ = double({expression});"));
    match e.array("value__") {
        Some(Array::Numeric(m)) if m.len() == 1 => m.data()[0],
        other => panic!("{expression} is not a scalar ({other:?})"),
    }
}

/// `source` (a library path with its settings) -> Integrator -> Out1 in
/// model `m`, saved as an array.
fn into_integrator(e: &mut Engine, source: &str) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block({source});
             add_block('simulink/Continuous/Integrator','m/Int');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','Src/1','Int/1'); add_line('m','Int/1','Out1/1');
             set_param('m','SaveFormat','Array');"
        ),
    );
}

// Analytic: y' = 2, y(0) = 1 gives y = 1 + 2 t. Every solver must be within
// 10 * RelTol of it at each output time (they are exact up to rounding).
#[test]
fn blocksim_varstep_constant_into_integrator_every_solver() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','2');
         add_block('simulink/Continuous/Integrator','m/Int','InitialCondition','1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','Int/1'); add_line('m','Int/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','2');",
    );
    for solver in [
        "ode45", "ode23", "ode15s", "ode23t", "ode113", "ode23s", "ode23tb",
    ] {
        run(&mut e, &format!("out = sim('m','Solver','{solver}');"));
        holds(&mut e, "out.tout(1) == 0 & out.tout(end) == 2");
        holds(&mut e, "all(diff(out.tout) > 0)");
        holds(
            &mut e,
            "abs(out.yout - (1 + 2*out.tout)) <= 10*1e-3*(1 + 2*out.tout)",
        );
    }
    // Solver 'auto' with continuous states (SolverType 'Variable-step', no
    // FixedStep) is ode45.
    run(&mut e, "a = sim('m'); b = sim('m','Solver','ode45');");
    holds(&mut e, "isequal(a.tout, b.tout) & isequal(a.yout, b.yout)");
}

// Analytic: x'' = -x, x(0) = 1, x'(0) = 0 gives x = cos t.
#[test]
fn blocksim_varstep_harmonic_oscillator_ode45() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Continuous/Integrator','m/V');
         add_block('simulink/Continuous/Integrator','m/X','InitialCondition','1');
         add_block('simulink/Math Operations/Gain','m/Neg','Gain','-1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','V/1','X/1'); add_line('m','X/1','Neg/1');
         add_line('m','Neg/1','V/1'); add_line('m','X/1','Out1/1');
         set_param('m','SaveFormat','Array','Solver','ode45','RelTol','1e-8','AbsTol','1e-10','StopTime','10');",
    );
    let started = std::time::Instant::now();
    run(&mut e, "out = sim('m');");
    let elapsed = started.elapsed();
    holds(&mut e, "out.tout(1) == 0 & out.tout(end) == 10");
    holds(&mut e, "all(diff(out.tout) > 0)");
    holds(&mut e, "abs(out.yout - cos(out.tout)) <= 1e-6");
    let steps = scalar(&mut e, "numel(out.tout) - 1");
    eprintln!("oscillator: {steps} ode45 steps in {elapsed:?}");
    // Refine 3 adds two interpolated points per step.
    run(&mut e, "r = sim('m','Refine','3');");
    holds(&mut e, "numel(r.tout) == 3*(numel(out.tout) - 1) + 1");
    holds(&mut e, "isequal(r.tout(1:3:end), out.tout)");
    holds(&mut e, "abs(r.yout - cos(r.tout)) <= 1e-6");
}

// Van der Pol, mu = 1: x'' = (1 - x^2) x' - x, x(0) = 2, x'(0) = 0.
// # scipy: solve_ivp(vdp, (0, 20), [2, 0], method='DOP853', rtol=1e-12,
// atol=1e-12).y[0, -1] = 2.0081497621749067 (tool/refs/blocksim/vdp_varstep.py)
#[test]
fn blocksim_varstep_van_der_pol_matches_scipy() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Continuous/Integrator','m/V');
         add_block('simulink/Continuous/Integrator','m/X','InitialCondition','2');
         add_block('simulink/Math Operations/Product','m/X2');
         add_block('simulink/Sources/Constant','m/One');
         add_block('simulink/Math Operations/Sum','m/OneMinus','Inputs','+-');
         add_block('simulink/Math Operations/Product','m/Damp');
         add_block('simulink/Math Operations/Sum','m/Acc','Inputs','+-');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','V/1','X/1');
         add_line('m','X/1','X2/1'); add_line('m','X/1','X2/2');
         add_line('m','One/1','OneMinus/1'); add_line('m','X2/1','OneMinus/2');
         add_line('m','OneMinus/1','Damp/1'); add_line('m','V/1','Damp/2');
         add_line('m','Damp/1','Acc/1'); add_line('m','X/1','Acc/2');
         add_line('m','Acc/1','V/1'); add_line('m','X/1','Out1/1');
         set_param('m','SaveFormat','Array','Solver','ode45','RelTol','1e-8','StopTime','20');
         out = sim('m');",
    );
    let x20 = scalar(&mut e, "out.yout(end)");
    assert!((x20 - 2.0081497621749067).abs() <= 1e-5, "x(20) = {x20}");
    holds(&mut e, "out.tout(end) == 20");
}

/// Sine Wave -> Saturation (+-0.5) -> Integrator -> Out1 over [0, pi].
fn saturated_sine(e: &mut Engine) {
    run(
        e,
        "new_system('m');
         add_block('simulink/Sources/Sine Wave','m/Sine');
         add_block('simulink/Discontinuities/Saturation','m/Sat');
         add_block('simulink/Continuous/Integrator','m/Int');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Sine/1','Sat/1'); add_line('m','Sat/1','Int/1');
         add_line('m','Int/1','Out1/1');
         set_param('m','SaveFormat','Array','Solver','ode45','StopTime','pi');",
    );
}

// Analytic: the integral of min(max(sin t, -0.5), 0.5) over [0, pi] is
// 2 (1 - cos(pi/6)) + 0.5 (5 pi/6 - pi/6) = 2 - sqrt(3) + pi/3; the input
// meets the upper limit at asin(0.5) = pi/6 and leaves it at 5 pi/6.
#[test]
fn blocksim_varstep_saturation_crossings_are_located() {
    let mut e = Engine::default();
    saturated_sine(&mut e);
    run(&mut e, "out = sim('m');");
    holds(&mut e, "abs(out.tout(end) - pi) <= 1e-15");
    holds(&mut e, "abs(out.yout(end) - (2 - sqrt(3) + pi/3)) <= 1e-6");
    holds(&mut e, "min(abs(out.tout - asin(0.5))) <= 1e-9");
    holds(&mut e, "min(abs(out.tout - (pi - asin(0.5)))) <= 1e-9");
    // Determinism: the same configuration gives the same steps and values.
    run(&mut e, "again = sim('m');");
    holds(
        &mut e,
        "isequal(again.tout, out.tout) & isequal(again.yout, out.yout)",
    );
    // ZeroCrossControl 'DisableAll': no crossing is located, the run still
    // ends at the stop time.
    run(&mut e, "off = sim('m','ZeroCrossControl','DisableAll');");
    holds(&mut e, "abs(off.tout(end) - pi) <= 1e-15");
    holds(&mut e, "all(isfinite(off.yout))");
    holds(&mut e, "abs(off.yout(end) - (2 - sqrt(3) + pi/3)) <= 1e-2");
    // So does a block with ZeroCross 'off'.
    run(
        &mut e,
        "set_param('m/Sat','ZeroCross','off'); local = sim('m');",
    );
    holds(&mut e, "isequal(local.tout, off.tout)");
}

// Analytic: the integral of |t - 1.3| over [0, 3] is 1.3^2/2 + 1.7^2/2 =
// 2.29; ode45 is exact for the linear pieces once the kink is a step end.
#[test]
fn blocksim_varstep_abs_kink_is_located() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Sources/Constant','m/C','Value','1.3');
         add_block('simulink/Math Operations/Sum','m/Diff','Inputs','+-');
         add_block('simulink/Math Operations/Abs','m/Abs');
         add_block('simulink/Continuous/Integrator','m/Int');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Diff/1'); add_line('m','C/1','Diff/2');
         add_line('m','Diff/1','Abs/1'); add_line('m','Abs/1','Int/1');
         add_line('m','Int/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','3');
         out = sim('m');",
    );
    holds(&mut e, "min(abs(out.tout - 1.3)) <= 1e-9");
    holds(&mut e, "abs(out.yout(end) - 2.29) <= 1e-9");
    // Analytic: y(t) = 0.845 - (1.3 - t)^2/2 before the kink and
    // 0.845 + (t - 1.3)^2/2 after it, at every step.
    holds(
        &mut e,
        "abs(out.yout - (0.845 + sign(out.tout - 1.3).*(out.tout - 1.3).^2/2)) <= 1e-9",
    );
}

// Relay page: off (-1) until sin t exceeds 0.5 at pi/6, on (+1) until it
// drops below -0.5 at 7 pi/6, on again at 13 pi/6, off at 19 pi/6.
#[test]
fn blocksim_varstep_relay_switches_at_located_times() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Sine Wave','m/Sine');
         add_block('simulink/Discontinuities/Relay','m/Relay','OnSwitchValue','0.5','OffSwitchValue','-0.5','OnOutputValue','1','OffOutputValue','-1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Sine/1','Relay/1'); add_line('m','Relay/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','10');
         out = sim('m');",
    );
    for (time, after) in [("pi/6", 1), ("7*pi/6", -1), ("13*pi/6", 1), ("19*pi/6", -1)] {
        run(&mut e, &format!("[d, k] = min(abs(out.tout - {time}));"));
        holds(&mut e, "d <= 1e-9");
        holds(
            &mut e,
            &format!("out.yout(k) == {after} & out.yout(k-1) == {}", -after),
        );
    }
    holds(&mut e, "out.yout(1) == -1");
    holds(&mut e, "sum(abs(diff(out.yout)) > 0) == 4");
}

// Hit Crossing page: the solver steps onto the crossing of the offset and
// the output is 1 at that step only.
#[test]
fn blocksim_varstep_hit_crossing_lands_on_the_offset() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Discontinuities/Hit Crossing','m/Hit','HitCrossingOffset','2.5');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Hit/1'); add_line('m','Hit/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','5');
         out = sim('m');",
    );
    run(&mut e, "[d, k] = min(abs(out.tout - 2.5));");
    holds(&mut e, "d <= 1e-12");
    holds(&mut e, "out.yout(k) == 1 & sum(out.yout) == 1");
    // Without the output port the block still makes the solver step there.
    run(
        &mut e,
        "delete_line('m','Hit/1','Out1/1'); set_param('m/Hit','ShowOutputPort','off');
         add_line('m','Clock/1','Out1/1'); quiet = sim('m');",
    );
    holds(&mut e, "min(abs(quiet.tout - 2.5)) <= 1e-12");
}

// Step page: the output switches at the step time, where the solver lands a
// step (a time hit). Analytic: the integral of the unit step at 1.234 over
// [0, 3] is 3 - 1.234.
#[test]
fn blocksim_varstep_step_time_is_a_step_end() {
    let mut e = Engine::default();
    into_integrator(&mut e, "'simulink/Sources/Step','m/Src','Time','1.234'");
    run(&mut e, "out = sim('m','StopTime','3');");
    holds(&mut e, "any(out.tout == 1.234)");
    holds(&mut e, "abs(out.yout(end) - (3 - 1.234)) <= 1e-10");
    holds(&mut e, "abs(out.yout - max(out.tout - 1.234, 0)) <= 1e-10");
}

// Pulse Generator page (period 1, width 30 %, delay 0.2): high on
// [0.2, 0.5), [1.2, 1.5), ... Analytic: 0.3 per whole period, so the
// integral over [0, 2.7] is 0.9. The solver lands on every edge.
#[test]
fn blocksim_varstep_pulse_edges_are_step_ends() {
    let mut e = Engine::default();
    into_integrator(
        &mut e,
        "'simulink/Sources/Pulse Generator','m/Src','Period','1','PulseWidth','30','PhaseDelay','0.2'",
    );
    run(&mut e, "out = sim('m','StopTime','2.7','Solver','ode23');");
    for edge in ["0.2", "0.5", "1.2", "1.5", "2.2", "2.5"] {
        holds(&mut e, &format!("min(abs(out.tout - {edge})) <= 1e-12"));
    }
    holds(&mut e, "abs(out.yout(end) - 0.9) <= 1e-10");
}

// A model without continuous states: VariableStepDiscrete steps from sample
// hit to sample hit. The accumulator y[n] = y[n-1] + u[n] of a unit step at
// 0.3 (sample time 0.1) is the cumulative sum of its input.
#[test]
fn blocksim_varstep_discrete_jumps_between_hits() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Step','m/Step','Time','0.3');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','++');
         add_block('simulink/Discrete/Unit Delay','m/Delay','SampleTime','0.1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Step/1','Sum/1'); add_line('m','Delay/1','Sum/2');
         add_line('m','Sum/1','Delay/1'); add_line('m','Sum/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','1','Solver','VariableStepDiscrete');
         out = sim('m');",
    );
    holds(&mut e, "isequal(out.tout, (0:10)'*0.1)");
    holds(&mut e, "isequal(out.yout', [0 0 0 1 2 3 4 5 6 7 8])");
    let err = error(&mut e, "sim('m','Solver','daessc');");
    assert!(err.contains("not supported yet"), "{err}");
}

// x' = -sign(x), x(0) = 1 reaches 0 at t = 1 and then crosses zero again at
// every step: the chattering guard stops the run and names the block.
#[test]
fn blocksim_varstep_chattering_names_the_block() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Continuous/Integrator','m/X','InitialCondition','1');
         add_block('simulink/Math Operations/Sign','m/Sign');
         add_block('simulink/Math Operations/Gain','m/Neg','Gain','-1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','X/1','Sign/1'); add_line('m','Sign/1','Neg/1');
         add_line('m','Neg/1','X/1'); add_line('m','X/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','2');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Sign'") && err.contains("consecutive zero crossings"),
        "{err}"
    );
}

// Transport Delay page: y(t) = u(t - DelayTime). Clock -> Transport Delay
// 0.5 -> Integrator: the integrand is max(t - 0.5, 0), so analytically
// y(2) = integral of (t - 0.5) over [0.5, 2] = 1.5^2 / 2 = 1.125. The delay
// reads the inputs of the major steps, so they must follow every accepted
// solver step (one integrate call over [0, 2] would read only t = 0).
#[test]
fn blocksim_varstep_transport_delay_reads_every_accepted_step() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Continuous/Transport Delay','m/TD','DelayTime','0.5','InitialOutput','0');
         add_block('simulink/Continuous/Integrator','m/Int');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','TD/1'); add_line('m','TD/1','Int/1'); add_line('m','Int/1','Out1/1');
         out = sim('m','SaveFormat','Array','Solver','ode45','StopTime','2','MaxStep','0.1');",
    );
    let y = scalar(&mut e, "out.yout(end)");
    assert!((y - 1.125).abs() <= 1e-6, "y(2) = {y}");
    holds(&mut e, "out.tout(end) == 2");
}

// Transport Delay page: a delay shorter than the step reads past the newest
// stored input, which the block extrapolates linearly. u = t (Clock) is
// linear, so y(t) = t - 0.5 exactly once two samples exist: y(2) = 1.5 and
// y(3) = 2.5 (analytic).
#[test]
fn blocksim_varstep_transport_delay_extrapolates_past_the_newest_sample() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Continuous/Transport Delay','m/TD','DelayTime','0.5','InitialOutput','0');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','TD/1'); add_line('m','TD/1','Out1/1');
         out = sim('m','SaveFormat','Array','Solver','ode4','FixedStep','1','StopTime','3');",
    );
    holds(&mut e, "isequal(out.tout', [0 1 2 3])");
    holds(&mut e, "out.yout(1) == 0");
    holds(&mut e, "abs(out.yout(3) - 1.5) <= 1e-12");
    holds(&mut e, "abs(out.yout(4) - 2.5) <= 1e-12");
}

// A model without states or rates steps on the MaxStep grid; a grid of
// 1e30 points is refused before stepping instead of searching for the next
// grid point forever.
#[test]
fn blocksim_varstep_a_tiny_max_step_is_refused_at_once() {
    let mut e = Engine::default();
    run(&mut e, "new_system('m');");
    let started = std::time::Instant::now();
    let err = error(&mut e, "sim('m','MaxStep','1e-30','StopTime','1');");
    let took = started.elapsed();
    assert!(took.as_secs_f64() < 2., "took {took:?}");
    assert!(err.contains("MaxStep"), "{err}");
}

// Refine 1e6 at MaxStep 0.01 over the default 10 s needs about 1e9 time
// points: refused before the solver stores any of them.
#[test]
fn blocksim_varstep_a_huge_refine_is_refused_before_allocating() {
    let mut e = Engine::default();
    into_integrator(&mut e, "'simulink/Sources/Constant','m/Src'");
    let started = std::time::Instant::now();
    let err = error(
        &mut e,
        "sim('m','Solver','ode45','MaxStep','0.01','Refine','1e6');",
    );
    let took = started.elapsed();
    assert!(took.as_secs_f64() < 2., "took {took:?}");
    assert!(
        err.contains("Refine") && err.contains("time points"),
        "{err}"
    );
}

// Analytic solution for Clock -> Derivative -> Integrator: Derivative holds
// zero through the first accepted step (InitialStep = 0.1), then holds the
// exact slope of u(t) = t, namely 1. Thus y(t) = max(t - 0.1, 0) and
// y(1) = 0.9. The major update at 0.1 must precede the solver's use of f(0.1).
fn derivative_integral_matches_analytic(solver: &str) {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Clock','m/Clock');
             add_block('simulink/Continuous/Derivative','m/D');
             add_block('simulink/Continuous/Integrator','m/Int');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','Clock/1','D/1'); add_line('m','D/1','Int/1');
             add_line('m','Int/1','Out1/1');
             out = sim('m','SaveFormat','Array','Solver','{solver}', ...
                 'StopTime','1','InitialStep','0.1','MaxStep','0.1', ...
                 'RelTol','1e-8','AbsTol','1e-10');"
        ),
    );
    let y = scalar(&mut e, "out.yout(end)");
    assert!(
        (y - 0.9).abs() <= 1e-3,
        "{solver}: analytic y(1) = 0.9, got {y}"
    );
    holds(&mut e, "out.tout(2) == 0.1 & out.tout(end) == 1");
    holds(&mut e, "abs(out.yout - max(out.tout - 0.1, 0)) <= 1e-3");
    eprintln!("{solver}: analytic derivative integral y(1) = {y}");
}

#[test]
fn blocksim_varstep_derivative_integral_ode23s_matches_analytic() {
    derivative_integral_matches_analytic("ode23s");
}

#[test]
fn blocksim_varstep_derivative_integral_ode45_matches_analytic() {
    derivative_integral_matches_analytic("ode45");
}

#[test]
fn blocksim_varstep_derivative_integral_ode15s_matches_analytic() {
    derivative_integral_matches_analytic("ode15s");
}

#[test]
fn blocksim_varstep_derivative_integral_remaining_solvers_match_analytic() {
    for solver in ["ode23", "ode113", "ode23t", "ode23tb"] {
        derivative_integral_matches_analytic(solver);
    }
}

/// Sine Wave -> Derivative -> [Abs ->] Integrator -> Out1 in model `m`.
fn sine_derivative_model(e: &mut Engine, abs: bool) {
    run(
        e,
        "new_system('m');
         add_block('simulink/Sources/Sine Wave','m/Sine');
         add_block('simulink/Continuous/Derivative','m/D');
         add_block('simulink/Continuous/Integrator','m/Int');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Sine/1','D/1'); add_line('m','Int/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','10');",
    );
    if abs {
        run(
            e,
            "add_block('simulink/Math Operations/Abs','m/Abs');
             add_line('m','D/1','Abs/1'); add_line('m','Abs/1','Int/1');",
        );
    } else {
        run(e, "add_line('m','D/1','Int/1');");
    }
}

// Self-consistency: Abs with ZeroCross on only adds step ends at the
// crossings of the held derivative; a major step that changes the Derivative
// output must not count as a crossing of its own (the events are re-read
// after the flush). Before the fix ode45 gave y(10) = 6.4717 against 6.4544
// with ZeroCross off and 3 extra points 1e-15 s after t = 1.7, 4.8 and 8.0.
#[test]
fn blocksim_varstep_abs_of_derivative_has_no_spurious_crossings() {
    let mut e = Engine::default();
    sine_derivative_model(&mut e, true);
    run(
        &mut e,
        "set_param('m/Abs','ZeroCross','off');
         off = sim('m','Solver','ode45','MaxStep','0.1');
         set_param('m/Abs','ZeroCross','on');
         on = sim('m','Solver','ode45','MaxStep','0.1');",
    );
    holds(&mut e, "on.tout(end) == 10 & all(diff(on.tout) > 1e-9)");
    let on = scalar(&mut e, "on.yout(end)");
    let off = scalar(&mut e, "off.yout(end)");
    assert!(
        (on - off).abs() <= 2e-3,
        "y(10): ZeroCross on {on}, off {off}"
    );
    eprintln!("abs of derivative: y(10) on {on}, off {off}");
}

// Self-consistency (our own ode45 as the reference, y(10) = -0.366479): the
// Derivative output is held between major steps, so ode15s must not carry
// its NDF differences across a flush that changed f. Before the fix ode15s
// gave 0.0110.
#[test]
fn blocksim_varstep_ode15s_integrates_held_derivative() {
    // Mesh-independent: on every accepted step the Integrator must add the
    // held Derivative output times the step length (the result itself depends
    // on each solver's mesh). Before the fix ode15s kept its NDF history across
    // a flush (step at t=1.774: increment -0.0005 where the held input gives -0.0206).
    for solver in ["ode45", "ode15s"] {
        let mut e = Engine::default();
        sine_derivative_model(&mut e, false);
        run(
            &mut e,
            &format!(
                "add_block('simulink/Sinks/Out1','m/Out2'); add_line('m','D/1','Out2/1');
                 r = sim('m','Solver','{solver}');
                 inc = diff(r.yout(:,1)); held = r.yout(1:end-1,2) .* diff(r.tout);
                 err = max(abs(inc - held)); n = numel(r.tout);"
            ),
        );
        let err = scalar(&mut e, "err");
        let n = scalar(&mut e, "n");
        assert!(n > 20.0, "{solver}: only {n} points");
        assert!(err <= 1e-8, "{solver}: max |dy - held*h| = {err}");
    }
}

// 41 million values fit MAX_ELEMENTS but exceed the stiff solvers' 32 Mi
// storage limit. Reject before allocating even one refined solver step.
#[test]
fn blocksim_varstep_refine_respects_ivp_storage_limit() {
    let mut e = Engine::default();
    into_integrator(&mut e, "'simulink/Sources/Constant','m/Src'");
    run(&mut e, "set_param('m/Src','Value','ones(40,1)');");
    let err = error(
        &mut e,
        "sim('m','Solver','ode15s','StopTime','1','MaxStep','1','Refine','1e6');",
    );
    assert!(
        err.contains("values per solver step") && err.contains("33554432"),
        "{err}"
    );
}

// The first solver step also stores the initial point: 34 rows x (Refine + 1)
// = 33554464 > 32 Mi must be refused up front (34 x Refine alone would fit).
#[test]
fn blocksim_varstep_refine_limit_counts_initial_point() {
    let mut e = Engine::default();
    into_integrator(&mut e, "'simulink/Sources/Constant','m/Src'");
    run(&mut e, "set_param('m/Src','Value','ones(33,1)');");
    let err = error(
        &mut e,
        "sim('m','Solver','ode15s','StopTime','1','MaxStep','1','Refine','986895');",
    );
    assert!(err.contains("values per solver step"), "{err}");
}

// Analytic: y' = 1e13, y(0) = 0 gives y = 1e13 t, so y(1e-13) = 1. A run of
// 1e-13 s from 0 must reach StopTime (a 1 s floor of the same-time scale
// ended it at t = 0), variable step (ode45 defaults) and fixed step (ode4,
// 10 steps of 1e-14).
#[test]
fn blocksim_varstep_stop_time_1e_13_reaches_the_stop_time() {
    let mut e = Engine::default();
    into_integrator(&mut e, "'simulink/Sources/Constant','m/Src','Value','1e13'");
    run(&mut e, "set_param('m','StopTime','1e-13'); a = sim('m');");
    holds(&mut e, "a.tout(1) == 0 & a.tout(end) == 1e-13");
    holds(&mut e, "numel(a.tout) > 2 & all(diff(a.tout) > 0)");
    holds(&mut e, "abs(a.yout(end) - 1) <= 1e-9");
    holds(&mut e, "abs(a.yout - 1e13*a.tout) <= 1e-9");
    run(&mut e, "b = sim('m','Solver','ode4','FixedStep','1e-14');");
    holds(&mut e, "numel(b.tout) == 11 & b.tout(end) == 1e-13");
    holds(&mut e, "abs(b.yout(end) - 1) <= 1e-9");
    holds(&mut e, "abs(b.yout - 1e13*b.tout) <= 1e-9");
}

// A span the run cannot resolve is refused, not run as the start time only:
// one ulp after StartTime 1, and StopTime eps(0) (a subnormal span) from 0.
#[test]
fn blocksim_varstep_stop_time_1e_13_unresolvable_span_is_refused() {
    let mut e = Engine::default();
    into_integrator(&mut e, "'simulink/Sources/Constant','m/Src'");
    for times in [
        "'StartTime','1','StopTime','1+eps(1)'",
        "'StopTime','eps(0)'",
    ] {
        let err = error(&mut e, &format!("sim('m',{times});"));
        assert!(err.contains("too short to step"), "{times}: {err}");
    }
}

/// An engine whose run stores at most `points` time points (the limit is
/// the memory budget / 32 bytes).
fn engine_with_points(points: usize) -> Engine {
    Engine::with_limits(matrust::engine::Limits {
        memory_bytes: 32 * points,
        ..matrust::engine::Limits::local()
    })
}

// The up-front Refine check counts time points as the run does: the initial
// point plus Refine per solver step. ode45 integrates y' = 1 exactly, so with
// InitialStep = MaxStep = 2^-10 it takes 1024 steps over StopTime 1:
// 1 + 1024 * 4 = 4097 points. At a limit of 4097 the run fits; one step more
// (1 + 1025 * 4 = 4101) or a limit of 4096 is refused before it starts.
#[test]
fn blocksim_varstep_refine_limit_boundary_at_the_limit_runs_one_over_is_refused() {
    let setup = "set_param('m','MaxStep','0.0009765625','InitialStep','0.0009765625','Refine','4','StopTime','1');";
    let mut e = engine_with_points(4097);
    into_integrator(&mut e, "'simulink/Sources/Constant','m/Src'");
    run(&mut e, setup);
    run(&mut e, "out = sim('m');");
    holds(&mut e, "numel(out.tout) == 4097 & out.tout(end) == 1");
    holds(&mut e, "abs(out.yout - out.tout) <= 1e-12");
    let err = error(&mut e, "sim('m','StopTime','1.0009765625');");
    assert!(
        err.contains("needs at least 4101 time points") && err.contains("the limit is 4097"),
        "{err}"
    );
    let mut e = engine_with_points(4096);
    into_integrator(&mut e, "'simulink/Sources/Constant','m/Src'");
    run(&mut e, setup);
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("needs at least 4097 time points") && err.contains("the limit is 4096"),
        "{err}"
    );
}
