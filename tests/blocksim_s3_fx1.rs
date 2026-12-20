//! Stage 3 fx1: stage-1 solver follow-ups (docs/tasks/2026-12-15-blocksim3-fx1.md).
//! Each test compares with an analytic solution or a SciPy reference named in
//! its comment.
use matrust::blocksim::blocks::linear::transport_delay_sample;
use matrust::blocksim::compile::compile;
use matrust::blocksim::diagram::{BlockRec, Diagram, Handles, PortKind, PortRef};
use matrust::blocksim::library;
use matrust::blocksim::solve::run as solve_run;
use matrust::{Array, Engine, Matrix};
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;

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

fn holds(e: &mut Engine, condition: &str) {
    run(e, &format!("ok__ = double(all(all({condition})));"));
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

fn scalar(e: &mut Engine, expression: &str) -> f64 {
    run(e, &format!("value__ = double({expression});"));
    match e.array("value__") {
        Some(Array::Numeric(m)) if m.len() == 1 => m.data()[0],
        other => panic!("{expression} is not a scalar ({other:?})"),
    }
}

fn literal_eval(text: &str) -> Result<Matrix, String> {
    let v: f64 = text
        .trim()
        .parse()
        .map_err(|_| format!("cannot parse literal '{text}'"))?;
    Ok(Matrix::scalar(v))
}

// Line 1: Integrator AbsoluteTolerance feeds into the variable-step error norm.
// Analytic: x1'' = -100 x1, x1(0) = 1e-4, x1'(0) = 0 -> x1(t) = 1e-4 cos(10 t).
// With coarse model AbsTol = 1e-2, default 'auto' lets x1 drift by O(1e-5);
// setting per-block AbsoluteTolerance = '1e-10' on both Integrators restores
// accuracy below 1e-6. Vector AbsoluteTolerance and invalid values are checked.
#[test]
fn fx1_integrator_absolute_tolerance() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Continuous/Integrator','m/V','InitialCondition','0');
         add_block('simulink/Continuous/Integrator','m/X','InitialCondition','1e-4');
         add_block('simulink/Math Operations/Gain','m/Neg','Gain','-100');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','V/1','X/1');
         add_line('m','X/1','Neg/1');
         add_line('m','Neg/1','V/1');
         add_line('m','X/1','Out1/1');
         set_param('m','SaveFormat','Array','Solver','ode45','RelTol','1e-4','AbsTol','1e-2','StopTime','2','MaxStep','0.5');
         coarse = sim('m');
         err_coarse = max(abs(coarse.yout - 1e-4*cos(10*coarse.tout)));",
    );
    let err_coarse = scalar(&mut e, "err_coarse");
    // Coarse model AbsTol = 1e-2 >> 1e-4 causes large error on the small state.
    assert!(
        err_coarse > 1e-5,
        "expected coarse AbsTol error > 1e-5, got {err_coarse:e}"
    );
    // Tight per-block AbsoluteTolerance overrides the coarse model AbsTol.
    run(
        &mut e,
        "set_param('m/X','AbsoluteTolerance','1e-10');
         set_param('m/V','AbsoluteTolerance','1e-9');
         tight = sim('m');
         err_tight = max(abs(tight.yout - 1e-4*cos(10*tight.tout)));",
    );
    let err_tight = scalar(&mut e, "err_tight");
    assert!(
        err_tight < 1e-6,
        "per-block AbsoluteTolerance should tighten error below 1e-6, got {err_tight:e}"
    );
    assert!(
        scalar(&mut e, "numel(tight.tout)") > scalar(&mut e, "numel(coarse.tout)"),
        "tight per-block AbsoluteTolerance should take more solver steps"
    );
    // -1 inherits the model AbsTol (same result as 'auto').
    run(
        &mut e,
        "set_param('m/X','AbsoluteTolerance','-1');
         set_param('m/V','AbsoluteTolerance','-1');
         inherited = sim('m');",
    );
    holds(&mut e, "isequal(inherited.yout, coarse.yout)");
    // Vector Integrator with per-element AbsoluteTolerance:
    // Analytic: x' = -10 * x, x(0) = [1e-4; 1e-4] -> x(t) = 1e-4 * exp(-10*t).
    run(
        &mut e,
        "new_system('v');
         add_block('simulink/Continuous/Integrator','v/I','InitialCondition','[1e-4 1e-4]','AbsoluteTolerance','[1e-10 1e-10]');
         add_block('simulink/Math Operations/Gain','v/K','Gain','-10');
         add_block('simulink/Sinks/Out1','v/Out1');
         add_line('v','I/1','K/1'); add_line('v','K/1','I/1'); add_line('v','I/1','Out1/1');
         outv = sim('v','SaveFormat','Array','Solver','ode45','RelTol','1e-4','AbsTol','1e-2','StopTime','1','MaxStep','0.5');",
    );
    holds(
        &mut e,
        "max(abs(outv.yout - 1e-4*exp(-10*outv.tout))) < 1e-6",
    );
    // Invalid AbsoluteTolerance values are rejected explicitly.
    let err = error(
        &mut e,
        "set_param('v/I','AbsoluteTolerance','0'); sim('v');",
    );
    assert!(err.contains("AbsoluteTolerance"), "{err}");
    let err = error(
        &mut e,
        "set_param('v/I','AbsoluteTolerance','-2'); sim('v');",
    );
    assert!(err.contains("AbsoluteTolerance"), "{err}");
    let err = error(
        &mut e,
        "set_param('v/I','AbsoluteTolerance','[1e-6 1e-6 1e-6]'); sim('v');",
    );
    assert!(err.contains("AbsoluteTolerance"), "{err}");
}

// Line 2: Algebraic-loop Newton trial values must not latch Relay modes;
// modes update at major steps only.
// Analytic: f(z) = z^2 - 1 + 0.05 * Relay(z) = 0 with OffSwitch = -2,
// OnSwitch = 2, OffOut = 0, OnOut = 10, InitialGuess = 0.
// From z = 0, f'(0) = 0 so Newton's first trial overshoots well past 2 before
// backtracking to the root z = 1 (inside [-2, 2]). Relay must stay OFF (0)
// and z must be 1 (if falsely latched ON, z^2 = 0.5 -> z = sqrt(0.5)).
#[test]
fn fx1_relay_algebraic_loop_no_trial_latch() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Math Operations/Algebraic Constraint','m/AC','InitialGuess','0');
         add_block('simulink/Math Operations/Product','m/Sq');
         add_block('simulink/Sources/Constant','m/C','Value','-1');
         add_block('simulink/Discontinuities/Relay','m/Rel','OnSwitchValue','2','OffSwitchValue','-2','OnOutputValue','10','OffOutputValue','0','ZeroCross','off');
         add_block('simulink/Math Operations/Gain','m/G','Gain','0.05');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','+++');
         add_block('simulink/Sinks/Out1','m/OutZ');
         add_block('simulink/Sinks/Out1','m/OutR');
         add_line('m','AC/1','Sq/1'); add_line('m','AC/1','Sq/2');
         add_line('m','AC/1','Rel/1'); add_line('m','Rel/1','G/1');
         add_line('m','Sq/1','Sum/1'); add_line('m','C/1','Sum/2'); add_line('m','G/1','Sum/3');
         add_line('m','Sum/1','AC/1');
         add_line('m','AC/1','OutZ/1'); add_line('m','Rel/1','OutR/1');
         set_param('m','SaveFormat','Array','AlgebraicLoopMsg','none','Solver','FixedStepDiscrete','FixedStep','0.5','StopTime','1');
         out = sim('m');",
    );
    holds(&mut e, "abs(out.yout(:,1) - 1) <= 1e-10");
    holds(&mut e, "out.yout(:,2) == 0");

    // A genuine crossing past OnSwitchValue in an algebraic loop DOES latch at
    // the major step and stays latched in the hysteresis band afterwards:
    // u(t) = 2*sin(t) on [0, pi], Sum = u - 0.1*Relay(Sum), OnSwitch = 1,
    // OffSwitch = -1, OnOut = 1, OffOut = 0.
    // At t = 0: u = 0 -> Relay = 0, Sum = 0.
    // At t = pi/2: u = 2 -> Relay latches 1, Sum = 1.9.
    // At t = pi: u = 0 -> Sum = -0.1 > -1 -> Relay stays latched 1, Sum = -0.1.
    run(
        &mut e,
        "new_system('h');
         add_block('simulink/Sources/Sine Wave','h/U','Amplitude','2','Frequency','1');
         add_block('simulink/Math Operations/Sum','h/Sum','Inputs','+-');
         add_block('simulink/Discontinuities/Relay','h/Rel','OnSwitchValue','1','OffSwitchValue','-1','OnOutputValue','1','OffOutputValue','0');
         add_block('simulink/Math Operations/Gain','h/G','Gain','0.1');
         add_block('simulink/Sinks/Out1','h/OutS');
         add_block('simulink/Sinks/Out1','h/OutR');
         add_line('h','U/1','Sum/1'); add_line('h','Sum/1','Rel/1');
         add_line('h','Rel/1','G/1'); add_line('h','G/1','Sum/2');
         add_line('h','Sum/1','OutS/1'); add_line('h','Rel/1','OutR/1');
         set_param('h','SaveFormat','Array','AlgebraicLoopMsg','none','StopTime','pi');
         f = sim('h','Solver','FixedStepDiscrete','FixedStep','pi/4');
         v = sim('h','Solver','ode45','MaxStep','0.2');",
    );
    holds(&mut e, "f.yout(1,2) == 0 & abs(f.yout(1,1)) <= 1e-12");
    holds(&mut e, "f.yout(3,2) == 1 & abs(f.yout(3,1) - 1.9) <= 1e-10");
    holds(
        &mut e,
        "f.yout(end,2) == 1 & abs(f.yout(end,1) + 0.1) <= 1e-10",
    );
    holds(&mut e, "v.yout(1,2) == 0 & abs(v.yout(1,1)) <= 1e-12");
    holds(
        &mut e,
        "v.yout(end,2) == 1 & abs(v.yout(end,1) + 0.1) <= 1e-9",
    );
}

// Line 3a: AbsTol 'auto' scales per the public solver doc:
// initial abstol = RelTol * 1e-3 (when RelTol <= 1e-3, else 1e-6), and scales
// dynamically to max(abstol_init, max|x| * RelTol) as states grow.
// Analytic: (1) x'' = -100 x, x(0) = 1e-5 -> x(t) = 1e-5 cos(10 t);
//           (2) x' = -x, x(0) = 1e8 -> x(t) = 1e8 exp(-t).
#[test]
fn fx1_abstol_auto_scaling() {
    let mut e = Engine::default();
    // Small state with tight RelTol = 1e-8 and AbsTol = 'auto':
    // Fixed 1e-6 would dominate 1e-5; scaled abstol = 1e-11 tracks 1e-5*cos(10t).
    run(
        &mut e,
        "new_system('small');
         add_block('simulink/Continuous/Integrator','small/V','InitialCondition','0');
         add_block('simulink/Continuous/Integrator','small/X','InitialCondition','1e-5');
         add_block('simulink/Math Operations/Gain','small/Neg','Gain','-100');
         add_block('simulink/Sinks/Out1','small/Out1');
         add_line('small','V/1','X/1'); add_line('small','X/1','Neg/1');
         add_line('small','Neg/1','V/1'); add_line('small','X/1','Out1/1');
         out = sim('small','SaveFormat','Array','Solver','ode45','RelTol','1e-8','AbsTol','auto','StopTime','2','MaxStep','0.5');
         err = max(abs(out.yout - 1e-5*cos(10*out.tout)));",
    );
    let err = scalar(&mut e, "err");
    assert!(
        err < 1e-10,
        "AbsTol 'auto' with RelTol 1e-8 should track 1e-5*cos(10t) to < 1e-10, got {err:e}"
    );

    // Large decaying state with RelTol = 1e-3, AbsTol = 'auto':
    // x_max = 1e8 scales abstol to 1e8 * 1e-3 = 1e5, so decaying tail to 1e-5
    // takes far fewer steps than fixed AbsTol = 1e-6.
    run(
        &mut e,
        "new_system('big');
         add_block('simulink/Continuous/Integrator','big/X','InitialCondition','1e8');
         add_block('simulink/Math Operations/Gain','big/K','Gain','-1');
         add_block('simulink/Sinks/Out1','big/Out1');
         add_line('big','X/1','K/1'); add_line('big','K/1','X/1'); add_line('big','X/1','Out1/1');
         auto_out = sim('big','SaveFormat','Array','Solver','ode45','RelTol','1e-3','AbsTol','auto','StopTime','30','MaxStep','10');
         fixed_out = sim('big','SaveFormat','Array','Solver','ode45','RelTol','1e-3','AbsTol','1e-6','StopTime','30','MaxStep','10');",
    );
    let n_auto = scalar(&mut e, "numel(auto_out.tout)");
    let n_fixed = scalar(&mut e, "numel(fixed_out.tout)");
    assert!(
        n_auto < n_fixed,
        "scaled AbsTol 'auto' should take fewer steps on 1e8*exp(-t) tail ({n_auto} vs {n_fixed})"
    );
    holds(
        &mut e,
        "max(abs(auto_out.yout - 1e8*exp(-auto_out.tout))) <= 1e6",
    );

    // State starting at 0 that rises to ~3.68e7 and decays back toward 0:
    // Analytic: x'' + 2*x' + x = 0, x(0) = 0, v(0) = 1e8 -> x(t) = 1e8*t*exp(-t).
    // Dynamic mid-run scaling raises abstol for x from 1e-6 as x grows.
    run(
        &mut e,
        "new_system('rise');
         add_block('simulink/Continuous/Integrator','rise/V','InitialCondition','1e8');
         add_block('simulink/Continuous/Integrator','rise/X','InitialCondition','0');
         add_block('simulink/Math Operations/Gain','rise/G1','Gain','-2');
         add_block('simulink/Math Operations/Gain','rise/G2','Gain','-1');
         add_block('simulink/Math Operations/Sum','rise/Sum');
         add_block('simulink/Sinks/Out1','rise/Out1');
         add_line('rise','V/1','X/1');
         add_line('rise','V/1','G1/1'); add_line('rise','X/1','G2/1');
         add_line('rise','G1/1','Sum/1'); add_line('rise','G2/1','Sum/2');
         add_line('rise','Sum/1','V/1'); add_line('rise','X/1','Out1/1');
         r_auto = sim('rise','SaveFormat','Array','Solver','ode45','RelTol','1e-3','AbsTol','auto','StopTime','30','MaxStep','10');
         r_fixed = sim('rise','SaveFormat','Array','Solver','ode45','RelTol','1e-3','AbsTol','1e-6','StopTime','30','MaxStep','10');",
    );
    let nr_auto = scalar(&mut e, "numel(r_auto.tout)");
    let nr_fixed = scalar(&mut e, "numel(r_fixed.tout)");
    assert!(
        nr_auto < nr_fixed,
        "dynamic mid-run AbsTol 'auto' should take fewer steps on 1e8*t*exp(-t) ({nr_auto} vs {nr_fixed})"
    );
    holds(
        &mut e,
        "max(abs(r_auto.yout - 1e8*r_auto.tout.*exp(-r_auto.tout))) <= 1e6",
    );
}

// Line 3b: OutputOption ('RefineOutputTimes' / 'AdditionalOutputTimes' /
// 'SpecifiedOutputTimes') and OutputTimes.
// Analytic: x' = -x, x(0) = 1 -> x(t) = exp(-t).
#[test]
fn fx1_output_times_options() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Continuous/Integrator','m/X','InitialCondition','1');
         add_block('simulink/Math Operations/Gain','m/K','Gain','-1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','X/1','K/1'); add_line('m','K/1','X/1'); add_line('m','X/1','Out1/1');
         set_param('m','SaveFormat','Array','Solver','ode45','RelTol','1e-8','AbsTol','1e-10','StopTime','5');",
    );
    // AdditionalOutputTimes: hits the requested times plus natural solver steps.
    run(
        &mut e,
        "add = sim('m','OutputOption','AdditionalOutputTimes','OutputTimes','[0.5 1.7 3.3 4.9]');",
    );
    holds(&mut e, "numel(add.tout) > 6");
    for t in ["0", "0.5", "1.7", "3.3", "4.9", "5"] {
        holds(&mut e, &format!("any(abs(add.tout - {t}) <= 1e-12)"));
    }
    holds(&mut e, "max(abs(add.yout - exp(-add.tout))) <= 1e-7");

    // SpecifiedOutputTimes: outputs ONLY at the specified times inside [Start, Stop].
    run(
        &mut e,
        "spec = sim('m','OutputOption','SpecifiedOutputTimes','OutputTimes','[0 0.5 1.7 3.3 5]');",
    );
    holds(&mut e, "numel(spec.tout) == 5");
    holds(&mut e, "max(abs(spec.tout' - [0 0.5 1.7 3.3 5])) <= 1e-12");
    holds(&mut e, "max(abs(spec.yout - exp(-spec.tout))) <= 1e-7");

    // Interior-only and out-of-range OutputTimes are filtered to [Start, Stop].
    run(
        &mut e,
        "sub = sim('m','OutputOption','SpecifiedOutputTimes','OutputTimes','[-1 1 2.5 4 99]');",
    );
    holds(&mut e, "numel(sub.tout) == 3");
    holds(&mut e, "max(abs(sub.tout' - [1 2.5 4])) <= 1e-12");
    holds(&mut e, "max(abs(sub.yout - exp(-sub.tout))) <= 1e-7");

    // Invalid OutputOption / OutputTimes rejected.
    let err = error(&mut e, "sim('m','OutputOption','Bogus');");
    assert!(err.contains("OutputOption"), "{err}");
    let err = error(
        &mut e,
        "sim('m','OutputOption','SpecifiedOutputTimes','OutputTimes','[1 NaN]');",
    );
    assert!(err.contains("OutputTimes"), "{err}");
}

// Line 4: Transport Delay extrapolation must not blow up when the newest
// samples are very close (including the 2-sample / all-close-samples case).
#[test]
fn fx1_transport_delay_close_samples() {
    // 2 samples 1e-15 apart, queried 1e-3 past t1: raw secant gives 1e3; must hold.
    let times: VecDeque<f64> = [0.0, 1e-15].into();
    let vals = [0.0, 1e-9];
    let y = transport_delay_sample(&times, |k| vals[k], 1e-3);
    assert!(
        (0.0..=1e-6).contains(&y),
        "2 close samples blew up extrapolation: {y}"
    );

    // 3 close samples (e.g. step discontinuity across 2e-15 s), queried 1e-3 later.
    let times3: VecDeque<f64> = [0.0, 1e-15, 2e-15].into();
    let vals3 = [0.0, 0.5, 1.0];
    let y3 = transport_delay_sample(&times3, |k| vals3[k], 1e-3);
    assert!(
        (0.0..=2.0).contains(&y3),
        "3 close samples blew up extrapolation: {y3}"
    );

    // Normal ramp (ratio 0.5) still extrapolates linearly to exact 1.5.
    let normal: VecDeque<f64> = [0.0, 0.5].into();
    let ramp = [0.0, 1.0];
    let yr = transport_delay_sample(&normal, |k| ramp[k], 0.75);
    assert!((yr - 1.5).abs() <= 1e-15, "ramp extrapolation: {yr}");

    // End-to-end sim: Step at t = 1e-8 (> same_time tol 1e-14, so the solver
    // lands on 1e-8 and stores [0, 1e-8] in the delay buffer) -> Transport
    // Delay (DelayTime 1e-4) -> Out1. Without capping/holding, the query at
    // t = 1e-3 (tq = 9e-4) extrapolates (9e-4 / 1e-8) * 1 = 9e4; with the
    // fix it holds 1.0.
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Step','m/S','Time','1e-8','Before','0','After','1');
         add_block('simulink/Continuous/Transport Delay','m/TD','DelayTime','1e-4','InitialOutput','0');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','S/1','TD/1'); add_line('m','TD/1','Out1/1');
         out = sim('m','SaveFormat','Array','Solver','ode45','StopTime','0.01','MaxStep','1e-3');",
    );
    holds(&mut e, "all(out.yout >= -1e-6 & out.yout <= 1 + 1e-6)");
    holds(&mut e, "abs(out.yout(end) - 1) <= 1e-6");
}

// Line 5: StopTime span under 1e-12*|t| (e.g. StartTime 1, StopTime 1+1e-13)
// must reach the representable stop time (analytic y = 1e13*(t - 1) -> 1), and
// sub-resolution spans must fail explicitly without hanging.
#[test]
fn fx1_stoptime_short_span_nonzero_start() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','1e13');
         add_block('simulink/Continuous/Integrator','m/I','InitialCondition','0');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','I/1'); add_line('m','I/1','Out1/1');
         set_param('m','SaveFormat','Array','Solver','ode45');",
    );
    // StartTime 1, StopTime 1 + 1e-13 (~450 ulp): representable, analytic y = 1.
    run(
        &mut e,
        "out = sim('m','StartTime','1','StopTime','1 + 1e-13');",
    );
    holds(&mut e, "numel(out.tout) >= 2");
    holds(&mut e, "out.tout(end) == 1 + 1e-13");
    holds(&mut e, "abs(out.yout(end) - 1) <= 1e-2");

    // StartTime 1, StopTime 1 + 3e-15 (~13 ulp, MaxStep 'auto' = span/50 < ulp(1)):
    // must reach StopTime cleanly (no infinite loop!) with analytic y = 0.03.
    run(
        &mut e,
        "tiny = sim('m','StartTime','1','StopTime','1 + 3e-15');",
    );
    holds(&mut e, "numel(tiny.tout) >= 2 & numel(tiny.tout) <= 100");
    holds(&mut e, "tiny.tout(end) == 1 + 3e-15");
    holds(&mut e, "abs(tiny.yout(end) - 0.03) <= 1e-2");

    // Truly below resolution (~4.5 ulp < 8*eps): explicit error.
    let err = error(&mut e, "sim('m','StartTime','1','StopTime','1 + 1e-15');");
    assert!(err.contains("time resolution"), "{err}");
}

// Line 6: Variable-step refusal count does not over-count by 10%, and smooth
// continuous models preserve FSAL (no extra f eval per step_start flush).
#[test]
fn fx1_varstep_refusal_and_fsal_evals() {
    // Part A: span = 10.05, MaxStep = 1, Refine = 1 takes 10 steps (9*1 + 1*1.05)
    // = 11 time points; max_log_values = 11 must succeed, 10 must be refused.
    let mut h = Handles::default();
    let mut d = Diagram::new("refusal", h.next());
    let c = d
        .insert_block(
            BlockRec::from_library(library::lookup("simulink/Sources/Constant").unwrap(), "C"),
            &mut h,
        )
        .unwrap();
    let i = d
        .insert_block(
            BlockRec::from_library(
                library::lookup("simulink/Continuous/Integrator").unwrap(),
                "I",
            ),
            &mut h,
        )
        .unwrap();
    d.connect(
        PortRef {
            block: c,
            port: 1,
            kind: PortKind::Outport,
        },
        PortRef {
            block: i,
            port: 1,
            kind: PortKind::Inport,
        },
        &mut h,
    )
    .unwrap();
    let overrides = vec![
        ("Solver".into(), "ode45".into()),
        ("StopTime".into(), "10.05".into()),
        ("MaxStep".into(), "1".into()),
        ("InitialStep".into(), "1".into()),
        ("Refine".into(), "1".into()),
    ];
    let cancel = AtomicBool::new(false);
    let mut compiled = compile(&d, &overrides, &mut literal_eval).unwrap();
    let res = solve_run(&mut compiled, &cancel, 11).unwrap();
    assert_eq!(res.tout.len(), 11, "expected 11 points, got {:?}", res.tout);
    assert!((res.tout[10] - 10.05).abs() <= 1e-12);
    let mut compiled2 = compile(&d, &overrides, &mut literal_eval).unwrap();
    let err = solve_run(&mut compiled2, &cancel, 10).err().unwrap();
    assert!(err.contains("time points"), "{err}");

    // Part B: Smooth harmonic oscillator x'' = -x with ode45 preserves FSAL:
    // evals == 1 + 6 * (steps + failed) (no extra f eval per step_start flush).
    let mut h = Handles::default();
    let mut osc = Diagram::new("osc", h.next());
    let set_p = |rec: &mut BlockRec, k: &str, v: &str| {
        let idx = rec.param_index(k).unwrap();
        rec.params[idx].1 = v.to_string();
    };
    let mut v_rec = BlockRec::from_library(
        library::lookup("simulink/Continuous/Integrator").unwrap(),
        "V",
    );
    set_p(&mut v_rec, "InitialCondition", "0");
    let v = osc.insert_block(v_rec, &mut h).unwrap();
    let mut x_rec = BlockRec::from_library(
        library::lookup("simulink/Continuous/Integrator").unwrap(),
        "X",
    );
    set_p(&mut x_rec, "InitialCondition", "1");
    let x = osc.insert_block(x_rec, &mut h).unwrap();
    let mut g_rec = BlockRec::from_library(
        library::lookup("simulink/Math Operations/Gain").unwrap(),
        "G",
    );
    set_p(&mut g_rec, "Gain", "-1");
    let g = osc.insert_block(g_rec, &mut h).unwrap();
    let out = osc
        .insert_block(
            BlockRec::from_library(library::lookup("simulink/Sinks/Out1").unwrap(), "Out1"),
            &mut h,
        )
        .unwrap();
    for (src, dst) in [(v, x), (x, g), (g, v), (x, out)] {
        osc.connect(
            PortRef {
                block: src,
                port: 1,
                kind: PortKind::Outport,
            },
            PortRef {
                block: dst,
                port: 1,
                kind: PortKind::Inport,
            },
            &mut h,
        )
        .unwrap();
    }
    let osc_opts = vec![
        ("Solver".into(), "ode45".into()),
        ("RelTol".into(), "1e-8".into()),
        ("AbsTol".into(), "1e-10".into()),
        ("StopTime".into(), "10".into()),
    ];
    let mut compiled = compile(&osc, &osc_opts, &mut literal_eval).unwrap();
    let res = solve_run(&mut compiled, &cancel, 100_000).unwrap();
    let [steps, failed, evals] = compiled.stats;
    assert!(steps > 10, "steps = {steps}");
    assert_eq!(
        evals,
        1 + 6 * (steps + failed),
        "ode45 lost FSAL: steps={steps}, failed={failed}, evals={evals}"
    );
    // Analytic check: x(10) = cos(10).
    let y_end = *res.logs[0].1.data.last().unwrap();
    assert!((y_end - 10f64.cos()).abs() <= 1e-6, "y(10) = {y_end}");
}
