//! Block simulation stage 2, piece e1 (engine): execution order, model
//! workspace, state logging (xout), the 10 000-block limit, Stop Simulation
//! and the non-finite-signal error. Expected values are closed forms named in
//! each comment; behaviour follows the public block reference pages
//! (https://www.mathworks.com/help/simulink/slref/stopsimulation.html).
use matrust::{Array, Engine};
use std::time::Instant;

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

const FIXED: &str =
    "set_param('m','Solver','ode1','FixedStep','0.1','StopTime','2','SaveFormat','Array');";

// Stop Simulation: a Step at 0.5 into the block ends the run after the major
// step at t = 0.5, so tout = 0:0.1:0.5 (6 points).
#[test]
fn stop_simulation_ends_the_run_at_the_first_nonzero_input() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Step','m/S','Time','0.5');
             add_block('simulink/Sinks/Stop Simulation','m/Stop');
             add_block('simulink/Sources/Clock','m/T');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','S/1','Stop/1'); add_line('m','T/1','Y/1'); {FIXED}
             out = sim('m');"
        ),
    );
    holds(
        &mut e,
        "numel(out.tout) == 6 && abs(out.tout(end) - 0.5) < 1e-12",
    );
    holds(&mut e, "max(abs(out.yout - out.tout)) < 1e-12");
}

// Edge: a zero input never stops the run (tout reaches StopTime 2, 21 points);
// a nonzero input at t = 0 stops after the first step (1 point).
#[test]
fn stop_simulation_zero_input_runs_to_the_stop_time() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','0');
             add_block('simulink/Sinks/Stop Simulation','m/Stop');
             add_line('m','C/1','Stop/1'); {FIXED}
             a = sim('m'); set_param('m/C','Value','1'); b = sim('m');"
        ),
    );
    holds(&mut e, "numel(a.tout) == 21 && a.tout(end) == 2");
    holds(&mut e, "numel(b.tout) == 1 && b.tout == 0");
}

// Error on NaN/Inf: 0 / Step (1 -> 0 at t = 1) is 0 until t = 1, then 0/0 =
// NaN; the run stops with the block path and the time of that output.
#[test]
fn product_nan_output_is_an_error_with_block_and_time() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/Z','Value','0');
             add_block('simulink/Sources/Step','m/S','Time','1','Before','1','After','0');
             add_block('simulink/Math Operations/Product','m/Div','Inputs','*/');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','Z/1','Div/1'); add_line('m','S/1','Div/2');
             add_line('m','Div/1','Y/1'); {FIXED}"
        ),
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Div': the output is not finite (Inf or NaN) at time 1."),
        "{err}"
    );
}

// Edge: Inf is refused like NaN, already at t = 0 from a Constant.
#[test]
fn constant_inf_output_is_an_error_at_time_zero() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','-Inf');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','C/1','Y/1'); {FIXED}"
        ),
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/C': the output is not finite (Inf or NaN) at time 0."),
        "{err}"
    );
}

// Execution order: blocks added sink-first still run source-first (sorted
// by the direct-feedthrough graph): y = 3 * (2 + 1) = 9.
#[test]
fn gain_chain_added_in_reverse_runs_in_sorted_order() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sinks/Out1','m/Y');
             add_block('simulink/Math Operations/Gain','m/G','Gain','3');
             add_block('simulink/Math Operations/Bias','m/B','Bias','1');
             add_block('simulink/Sources/Constant','m/C','Value','2');
             add_line('m','G/1','Y/1'); add_line('m','B/1','G/1'); add_line('m','C/1','B/1'); {FIXED}
             out = sim('m');"
        ),
    );
    holds(&mut e, "numel(out.yout) == 21 && all(out.yout == 9)");
}

// Edge: a Unit Delay has no direct feedthrough, so a feedback loop through it
// is not an algebraic loop: y(n) = y(n-1) + 1 counts the steps 0, 1, 2, ...
#[test]
fn unit_delay_feedback_is_not_an_algebraic_loop() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','1');
             add_block('simulink/Math Operations/Sum','m/S','Inputs','++');
             add_block('simulink/Discrete/Unit Delay','m/D','SampleTime','0.1');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','C/1','S/1'); add_line('m','D/1','S/2');
             add_line('m','S/1','D/1'); add_line('m','D/1','Y/1'); {FIXED}
             out = sim('m');"
        ),
    );
    holds(&mut e, "isequal(out.yout(:).', 0:20)");
}

/// Constant -> Gain 'K' -> Out1 with model workspace handle `w`.
fn model_workspace_gain(e: &mut Engine) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','2');
             add_block('simulink/Math Operations/Gain','m/G','Gain','K');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','C/1','G/1'); add_line('m','G/1','Y/1'); {FIXED}
             w = get_param('m','ModelWorkspace');"
        ),
    );
}

// Model workspace: a variable assigned there feeds the Gain (y = 2 * 4 = 8)
// and shadows a base variable of the same name.
#[test]
fn gain_reads_the_model_workspace_before_the_base_workspace() {
    let mut e = Engine::default();
    model_workspace_gain(&mut e);
    run(&mut e, "K = 100; assignin(w,'K',4); out = sim('m');");
    holds(
        &mut e,
        "all(out.yout == 8) && K == 100 && getVariable(w,'K') == 4",
    );
}

// Edge: a name in neither workspace is an error naming the variable.
#[test]
fn gain_missing_model_workspace_variable_is_an_error() {
    let mut e = Engine::default();
    model_workspace_gain(&mut e);
    run(&mut e, "set_param('m/G','Gain','k_not_defined');");
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("k_not_defined"), "{err}");
}

// State logging: Constant 2 -> Integrator (x0 = 1), forward Euler is exact
// for a constant slope: xout = 1 + 2 t, its time vector is tout.
#[test]
fn integrator_save_state_logs_xout() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','2');
         add_block('simulink/Continuous/Integrator','m/X','InitialCondition','1');
         add_block('simulink/Sinks/Out1','m/Y');
         add_line('m','C/1','X/1'); add_line('m','X/1','Y/1');
         set_param('m','Solver','ode1','FixedStep','0.1','StopTime','1');
         out = sim('m','SaveState','on','StateSaveName','xs');",
    );
    holds(&mut e, "isa(out.xs, 'Simulink.SimulationData.Dataset')");
    holds(&mut e, "isequal(out.xs{1}.Values.Time, out.tout)");
    holds(
        &mut e,
        "max(abs(out.xs{1}.Values.Data - (1 + 2*out.tout))) < 1e-12",
    );
}

// Edge: SaveState with SaveFormat 'Array' is refused with the reason.
#[test]
fn integrator_save_state_array_format_is_refused() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/C');
         add_block('simulink/Continuous/Integrator','m/X');
         add_line('m','C/1','X/1');
         set_param('m','SaveFormat','Array','SaveState','on');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("SaveState 'on' saves the states of 'm' as a dataset"),
        "{err}"
    );
}

/// Constant 1 -> `n` Gains (Gain 1) in a chain -> Out1, built with a loop.
fn gain_chain(e: &mut Engine, n: usize) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','1');
             add_block('simulink/Sinks/Out1','m/Y');
             prev = 'C';
             for k = 1:{n}
               g = sprintf('G%d', k);
               add_block('simulink/Math Operations/Gain', ['m/' g]);
               add_line('m', [prev '/1'], [g '/1']);
               prev = g;
             end
             add_line('m', [prev '/1'], 'Y/1');
             set_param('m','Solver','ode1','FixedStep','0.01','StopTime','1','SaveFormat','Array');"
        ),
    );
}

// Block limit: a 10 000-block chain (Constant, 9 998 Gains, Out1) compiles
// and runs 100 steps (101 points); every output is 1.
#[test]
fn gain_chain_of_10000_blocks_runs_100_steps() {
    let mut e = Engine::default();
    let t0 = Instant::now();
    gain_chain(&mut e, 9998);
    let built = t0.elapsed();
    let t1 = Instant::now();
    run(&mut e, "out = sim('m');");
    let ran = t1.elapsed();
    eprintln!("gain_chain_10000: build {built:?}, sim 100 steps {ran:?}");
    holds(&mut e, "numel(out.tout) == 101 && all(out.yout == 1)");
    // Edge: the 10 001st block is refused.
    let err = error(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/Extra');",
    );
    assert!(err.contains("maximum of 10000 blocks"), "{err}");
}

/// Constant 2 -> Integrator (InitialCondition 1) -> Out1, forward Euler.
fn ramp_integrator(e: &mut Engine) {
    run(
        e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','2');
         add_block('simulink/Continuous/Integrator','m/X','InitialCondition','1');
         add_block('simulink/Sinks/Out1','m/Y');
         add_line('m','C/1','X/1'); add_line('m','X/1','Y/1');
         set_param('m','Solver','ode1','FixedStep','0.1','StopTime','1','SaveFormat','Array');",
    );
}

// Initial state: LoadInitialState 'on' with InitialState 5 replaces the
// block's InitialCondition 1, so y = 5 + 2 t (forward Euler is exact here).
#[test]
fn integrator_load_initial_state_replaces_the_initial_condition() {
    let mut e = Engine::default();
    ramp_integrator(&mut e);
    run(
        &mut e,
        "x0 = 5; out = sim('m','LoadInitialState','on','InitialState','x0');",
    );
    holds(&mut e, "max(abs(out.yout - (5 + 2*out.tout))) < 1e-12");
    // Off again: the block's own initial condition.
    run(&mut e, "out = sim('m');");
    holds(&mut e, "max(abs(out.yout - (1 + 2*out.tout))) < 1e-12");
}

// Edge: InitialState must hold one value per continuous state.
#[test]
fn integrator_initial_state_of_the_wrong_length_is_refused() {
    let mut e = Engine::default();
    ramp_integrator(&mut e);
    let err = error(
        &mut e,
        "sim('m','LoadInitialState','on','InitialState','[1 2]');",
    );
    assert!(
        err.contains("the initial state must be 1 finite values, one per continuous state."),
        "{err}"
    );
}

// StopTime inf runs until stopped (review N16): with a Stop Simulation block
// fed by a Step at 0.5 the fixed-step run ends at t = 0.5 (0:0.1:0.5); with
// FixedStep 'auto' the step is the documented 0.2 s, so a Step at 1 ends it
// at t = 1 after 6 points; ode45 ends at the same major step t = 0.5.
#[test]
fn stop_time_inf_runs_until_a_stop_simulation_block() {
    let model = |stop_at: &str, settings: &str| {
        format!(
            "new_system('m');
             add_block('simulink/Sources/Step','m/S','Time','{stop_at}');
             add_block('simulink/Sinks/Stop Simulation','m/Stop');
             add_block('simulink/Sources/Clock','m/T');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','S/1','Stop/1'); add_line('m','T/1','Y/1');
             set_param('m','SaveFormat','Array','StopTime','inf',{settings});
             out = sim('m');"
        )
    };
    let mut e = Engine::default();
    run(&mut e, &model("0.5", "'Solver','ode1','FixedStep','0.1'"));
    holds(
        &mut e,
        "numel(out.tout) == 6 && abs(out.tout(end) - 0.5) < 1e-12",
    );
    let mut e = Engine::default();
    run(&mut e, &model("1", "'Solver','ode1','FixedStep','auto'"));
    holds(
        &mut e,
        "numel(out.tout) == 6 && all(abs(diff(out.tout) - 0.2) < 1e-12)",
    );
    let mut e = Engine::default();
    run(&mut e, &model("0.5", "'Solver','ode45'"));
    holds(
        &mut e,
        "abs(out.tout(end) - 0.5) < 1e-12 && all(isfinite(out.tout))",
    );
    // -inf and NaN stay invalid.
    let mut e = Engine::default();
    run(&mut e, "new_system('m'); set_param('m','StopTime','-inf');");
    let err = e.execute("sim('m');").unwrap_err().to_string();
    assert!(err.contains("StopTime"), "{err}");
}
