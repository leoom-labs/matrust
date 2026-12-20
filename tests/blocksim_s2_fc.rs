//! Block simulation stage 2 step-end fix round, piece fc: findings of the
//! whole-step review (docs/ref/blocksim-s2-step-review.md). Each test names its
//! finding (report line) and its reference.
use matrust::{Array, Engine};

fn run(e: &mut Engine, code: &str) {
    if let Err(err) = e.execute(code) {
        panic!("{code}: {err}");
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

/// The error text of `code`, which must fail.
fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
}

fn assert_contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{text}' lacks '{part}'");
}

/// A new model `m` saving its outputs as an array.
fn base(e: &mut Engine) {
    run(
        e,
        "bdclose('all'); new_system('m'); set_param('m','SaveFormat','Array');",
    );
}

/// Subsystem `m/<name>` from library row `row`, `body` ('%s' = its path)
/// replacing the In1 -> Out1 line.
fn subsystem(e: &mut Engine, row: &str, name: &str, body: &str) {
    run(
        e,
        &format!(
            "add_block('simulink/Ports & Subsystems/{row}','m/{name}');
             delete_line('m/{name}','In1/1','Out1/1');
             {}",
            body.replace("%s", &format!("m/{name}"))
        ),
    );
}

/// Counter inside `%s`: In1 + (Unit Delay of the sum) -> Out1.
const COUNTER: &str = "add_block('simulink/Math Operations/Sum','%s/S','Inputs','++');
     add_block('simulink/Discrete/Unit Delay','%s/D');
     add_line('%s','In1/1','S/1'); add_line('%s','D/1','S/2');
     add_line('%s','S/1','D/1'); add_line('%s','S/1','Out1/1');";

// R18. Function-Call Generator page: the subsystem executes only when the
// generator calls it (period 1 -> t = 0, 1). The Constant's own sample time
// .5 must not add calls: counter 1 at t = 0, .5 and 2 at t = 1 -> [1 1 2].
#[test]
fn function_call_generator_calls_only_on_its_own_hits() {
    let mut e = Engine::default();
    base(&mut e);
    subsystem(
        &mut e,
        "Function-Call Subsystem",
        "F",
        &format!(
            "{COUNTER} add_block('simulink/Ports & Subsystems/Trigger','%s/T','TriggerType','function-call');"
        ),
    );
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','1','SampleTime','.5');
         add_block('simulink/Ports & Subsystems/Function-Call Generator','m/G','sample_time','1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','F/1'); add_line('m','G/1','F/Trigger'); add_line('m','F/1','Out1/1');
         out = sim('m','Solver','ode1','FixedStep','0.5','StopTime','1'); y = out.yout;",
    );
    holds(&mut e, "abs(y(:,1)' - [1 1 2]) < 1e-12");
}

// R19. Enabled Subsystem page: an enabled subsystem's outputs follow its
// blocks while enabled. Inner Constant 7, Step enabling at t = 1, h = 1:
// Out1 = [0 7 7 7] at t = 0:3 (analytic).
#[test]
fn enabled_subsystem_constant_inside_appears_when_enabled() {
    let mut e = Engine::default();
    base(&mut e);
    subsystem(
        &mut e,
        "Enabled Subsystem",
        "E",
        "add_block('simulink/Sources/Constant','%s/K','Value','7');
         add_line('%s','K/1','Out1/1');",
    );
    run(
        &mut e,
        "add_block('simulink/Sources/Step','m/S','Time','1');
         add_block('simulink/Sources/Constant','m/C','Value','0');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','E/1'); add_line('m','S/1','E/Enable'); add_line('m','E/1','Out1/1');
         out = sim('m','Solver','ode1','FixedStep','1','StopTime','3'); y = out.yout;",
    );
    holds(&mut e, "abs(y(:,1)' - [0 7 7 7]) < 1e-12");
}

// R23. Stop Simulation page: the run stops at the end of the major step in
// which the input becomes nonzero. Clock -> Stop: nonzero first at the first
// major step t = .1 (InitialStep = MaxStep = .1), so tout ends at .1 and the
// integral of 1 is .1 (analytic).
#[test]
fn stop_simulation_stops_a_variable_step_run_after_the_first_positive_step() {
    let mut e = Engine::default();
    base(&mut e);
    run(
        &mut e,
        "add_block('simulink/Sources/Clock','m/T');
         add_block('simulink/Sinks/Stop Simulation','m/Stop');
         add_block('simulink/Sources/Constant','m/C','Value','1');
         add_block('simulink/Continuous/Integrator','m/I');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','T/1','Stop/1'); add_line('m','C/1','I/1'); add_line('m','I/1','Out1/1');
         out = sim('m','Solver','ode45','InitialStep','0.1','MaxStep','0.1','Refine','1','StopTime','1');
         t = out.tout; y = out.yout;",
    );
    holds(
        &mut e,
        "abs(t(end) - 0.1) < 1e-9 && abs(y(end) - 0.1) < 1e-9",
    );
}

// R24. Counter Limited page: one count per sample hit. Start 2^30, Ts = 2^-10,
// stop start + 4 Ts: five exactly representable hits -> [0 1 2 3 4]
// (analytic; all times are exact binary fractions).
#[test]
fn counter_limited_counts_every_hit_at_a_large_start_time() {
    let mut e = Engine::default();
    base(&mut e);
    run(
        &mut e,
        "add_block('simulink/Sources/Counter Limited','m/K','uplimit','7','tsamp','1/1024');
         add_block('simulink/Sinks/Out1','m/Out1'); add_line('m','K/1','Out1/1');
         out = sim('m','Solver','VariableStepDiscrete','StartTime','2^30','StopTime','2^30+4/1024');
         y = out.yout;",
    );
    holds(&mut e, "numel(y) == 5 && isequal(y(:)', [0 1 2 3 4])");
}

// R31. Data Type Conversion page: int8 output with RndMeth Floor rounds toward
// -inf, so 1.75 -> 1 also inside a For Iterator Subsystem (limit 1). The
// iteration runs its blocks without the solver's type quantization, so a
// non-double output type there is an error instead of the unrounded 1.75.
#[test]
fn for_iterator_subsystem_rejects_a_non_double_data_type_conversion() {
    let mut e = Engine::default();
    base(&mut e);
    subsystem(
        &mut e,
        "For Iterator Subsystem",
        "F",
        "add_block('simulink/Signal Attributes/Data Type Conversion','%s/Q','OutDataTypeStr','int8','RndMeth','Floor');
         add_block('simulink/Ports & Subsystems/For Iterator','%s/It','IterationLimit','1','ShowIterationPort','off');
         add_line('%s','In1/1','Q/1'); add_line('%s','Q/1','Out1/1');",
    );
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','1.75');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','F/1'); add_line('m','F/1','Out1/1');",
    );
    let err = error(
        &mut e,
        "out = sim('m','Solver','ode1','FixedStep','0.5','StopTime','0.5');",
    );
    assert_contains(&err, "output data type 'int8'");
    assert_contains(&err, "not supported yet");
    // Outside an iterator the same block floors: int8 1 (reference page).
    base(&mut e);
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','1.75');
         add_block('simulink/Signal Attributes/Data Type Conversion','m/Q','OutDataTypeStr','int8','RndMeth','Floor');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','Q/1'); add_line('m','Q/1','Out1/1');
         out = sim('m','Solver','ode1','FixedStep','0.5','StopTime','0.5'); y = out.yout;",
    );
    holds(&mut e, "all(double(y(:)) == 1)");
}

// R20. Rate Limiter page, discrete mode (Ts = .5 inherited from the
// Constant): from IC 1 towards 5 at most rise * Ts = 1 per sample:
// 2 3 4 5 5 5 at t = 0:.5:2.5 (analytic), also inside an always-enabled
// Enabled Subsystem (Enabled Subsystem page: enabled, the contents run).
#[test]
fn rate_limiter_inside_an_enabled_subsystem_keeps_its_sample_time() {
    let mut e = Engine::default();
    base(&mut e);
    subsystem(
        &mut e,
        "Enabled Subsystem",
        "E",
        "add_block('simulink/Discontinuities/Rate Limiter','%s/L','RisingSlewLimit','2','FallingSlewLimit','-2','InitialCondition','1');
         add_line('%s','In1/1','L/1'); add_line('%s','L/1','Out1/1');",
    );
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C','Value','5','SampleTime','0.5');
         add_block('simulink/Sources/Constant','m/On','Value','1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','E/1'); add_line('m','On/1','E/Enable'); add_line('m','E/1','Out1/1');
         out = sim('m','Solver','ode1','FixedStep','0.5','StopTime','2.5'); y = out.yout;",
    );
    holds(&mut e, "max(abs(y(:,1)' - [2 3 4 5 5 5])) < 1e-12");
}

// R21. Trigger page: a rising trigger runs the subsystem at the crossing of
// its signal. Clock - .25 rises through zero at t = .25, so the held
// pass-through output is the Clock there, .25 (analytic), with ode45 major
// steps of up to .5 that do not land on .25 by themselves (Refine 1).
#[test]
fn triggered_subsystem_runs_at_the_located_trigger_crossing() {
    let mut e = Engine::default();
    base(&mut e);
    run(
        &mut e,
        "add_block('simulink/Ports & Subsystems/Triggered Subsystem','m/T');
         add_block('simulink/Sources/Clock','m/Clk');
         add_block('simulink/Sources/Constant','m/Q','Value','0.25');
         add_block('simulink/Math Operations/Sum','m/S','Inputs','+-');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clk/1','S/1'); add_line('m','Q/1','S/2');
         add_line('m','S/1','T/Trigger'); add_line('m','Clk/1','T/1');
         add_line('m','T/1','Out1/1');
         out = sim('m','Solver','ode45','MaxStep','0.5','Refine','1','StopTime','1');
         t = out.tout; y = out.yout;",
    );
    holds(
        &mut e,
        "abs(t(end) - 1) < 1e-12 && abs(y(end) - 0.25) < 1e-6",
    );
}

// R22. Execution order page: an atomic subsystem runs as one unit once its
// inputs are ready. Atomic A waits for K (added after G), so of the two
// overflowing Gains (1e308 * 10) m/G fails first, also when an unrelated
// atomic B holds an algebraic loop (self-fed Gain .5) and is taken apart.
#[test]
fn atomic_subsystem_stays_one_unit_beside_a_looped_atomic_subsystem() {
    let mut e = Engine::default();
    base(&mut e);
    run(
        &mut e,
        "add_block('simulink/Ports & Subsystems/Atomic Subsystem','m/A');
         delete_line('m/A','In1/1','Out1/1');
         add_block('simulink/Sources/Constant','m/A/CA','Value','1e308','SampleTime','1');
         add_block('simulink/Math Operations/Gain','m/A/GA','Gain','10');
         add_block('simulink/Sinks/Terminator','m/A/TA');
         add_block('simulink/Math Operations/Gain','m/A/P','Gain','1');
         add_line('m/A','CA/1','GA/1'); add_line('m/A','GA/1','TA/1');
         add_line('m/A','In1/1','P/1'); add_line('m/A','P/1','Out1/1');
         add_block('simulink/Ports & Subsystems/Atomic Subsystem','m/B');
         delete_line('m/B','In1/1','Out1/1');
         delete_block('m/B/In1'); delete_block('m/B/Out1');
         add_block('simulink/Math Operations/Gain','m/B/GB','Gain','0.5');
         add_block('simulink/Sinks/Terminator','m/B/TB');
         add_line('m/B','GB/1','GB/1'); add_line('m/B','GB/1','TB/1');
         add_block('simulink/Sources/Constant','m/C','Value','1e308','SampleTime','1');
         add_block('simulink/Math Operations/Gain','m/G','Gain','10');
         add_block('simulink/Sinks/Terminator','m/T');
         add_block('simulink/Sources/Constant','m/K','Value','0','SampleTime','1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','G/1'); add_line('m','G/1','T/1');
         add_line('m','K/1','A/1'); add_line('m','A/1','Out1/1');",
    );
    let err = error(
        &mut e,
        "out = sim('m','Solver','ode1','FixedStep','1','StopTime','2');",
    );
    assert_contains(&err, "in 'm/G'");
    assert_contains(&err, "not finite");
}
