//! Block-diagram simulation through `sim`: compile, the fixed-step solver
//! loop, the stage-1 blocks and the Simulink.SimulationOutput it returns.
//! Each test builds its model with the model-building API and compares with
//! an analytic solution or a closed form named in its comment. Block
//! behaviour follows the public block reference pages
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

fn printed(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(done) => done.output.join("\n"),
        Err(err) => panic!("{code}: {err}"),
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

fn scalar(e: &mut Engine, expression: &str) -> f64 {
    run(e, &format!("value__ = double({expression});"));
    match e.array("value__") {
        Some(Array::Numeric(m)) if m.len() == 1 => m.data()[0],
        other => panic!("{expression} is not a scalar ({other:?})"),
    }
}

/// Constant -> Integrator -> Out1 in model `m`, saved as an array.
fn constant_integrator(e: &mut Engine, value: &str, initial: &str) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','{value}');
             add_block('simulink/Continuous/Integrator','m/Int','InitialCondition','{initial}');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','C/1','Int/1'); add_line('m','Int/1','Out1/1');
             set_param('m','SaveFormat','Array');"
        ),
    );
}

// Analytic: y' = 2, y(0) = 1 gives y = 1 + 2 t; every Runge-Kutta method is
// exact for a constant derivative.
#[test]
fn blocksim_sim_constant_into_integrator_is_exact_at_every_step() {
    for solver in ["ode1", "ode4"] {
        let mut e = Engine::default();
        constant_integrator(&mut e, "2", "1");
        run(
            &mut e,
            &format!("out = sim('m','Solver','{solver}','StopTime','1','FixedStep','0.1');"),
        );
        holds(&mut e, "isequal(out.tout, (0:10)'*0.1)");
        holds(&mut e, "isequal(size(out.yout), [11 1])");
        holds(&mut e, "abs(out.yout - (1 + 2*out.tout)) <= 1e-13");
    }
}

// Analytic: y' = 3 t, y(0) = 0 gives y = 1.5 t^2. Forward Euler (ode1) sums
// h * 3 * t_k over the earlier steps: y_n = 1.5 h^2 n (n - 1). Classical RK4
// (ode4) integrates a polynomial of degree 1 exactly.
#[test]
fn blocksim_sim_clock_gain_integrator_matches_the_euler_sum_and_rk4() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','3');
         add_block('simulink/Continuous/Integrator','m/Int');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Gain/1'); add_line('m','Gain/1','Int/1');
         add_line('m','Int/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','2','FixedStep','0.1');
         a = sim('m','Solver','ode1'); b = sim('m','Solver','ode4'); n = (0:20)';",
    );
    holds(&mut e, "numel(a.tout) == 21 & a.tout(end) == 2");
    holds(&mut e, "abs(a.yout - 1.5*0.01*n.*(n-1)) <= 1e-13");
    holds(&mut e, "abs(b.yout - 1.5*b.tout.^2) <= 1e-12");
    // Solver 'auto' with continuous states is ode4.
    run(&mut e, "c = sim('m');");
    holds(&mut e, "isequal(c.yout, b.yout)");
}

// Analytic: x'' = -x, x(0) = 1, x'(0) = 0 gives x = cos t. RK4 with h = 0.01
// has a phase error of about t h^4 / 120 = 8.3e-10 at t = 10.
#[test]
fn blocksim_sim_harmonic_oscillator_follows_cosine() {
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
         set_param('m','SaveFormat','Array','Solver','ode4','FixedStep','0.01','StopTime','10');",
    );
    let started = std::time::Instant::now();
    run(&mut e, "out = sim('m');");
    let elapsed = started.elapsed();
    holds(&mut e, "numel(out.tout) == 1001 & out.tout(end) == 10");
    holds(&mut e, "abs(out.yout - cos(out.tout)) <= 1e-8");
    let worst = scalar(&mut e, "max(abs(out.yout - cos(out.tout)))");
    assert!(worst > 1e-11, "suspiciously exact: {worst}");
    eprintln!("oscillator: 1000 ode4 steps in {elapsed:?}, max error {worst:e}");
}

// One step of each method on y' = y multiplies y by the method's stability
// polynomial R(h): 1 + h (Euler), + h^2/2 (Heun), + h^3/6 (Bogacki-Shampine),
// + h^4/24 (RK4), and for the Dormand-Prince fifth-order weights
// R(h) = 1 + h + h^2/2 + h^3/6 + h^4/24 + h^5/120 + h^6/600 (Hairer, Norsett
// & Wanner, Solving ODEs I, II.1 and II.5). The integrator feeds itself.
#[test]
fn blocksim_sim_fixed_step_solvers_reproduce_their_stability_polynomials() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Continuous/Integrator','m/X','InitialCondition','1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','X/1','X/1'); add_line('m','X/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','2');
         h = 0.5; R = cumsum(h.^(0:5) ./ factorial(0:5)); R5 = R(6) + h^6/600;",
    );
    for (solver, factor) in [
        ("ode1", "R(2)"),
        ("ode2", "R(3)"),
        ("ode3", "R(4)"),
        ("ode4", "R(5)"),
        ("ode5", "R5"),
    ] {
        run(&mut e, &format!("out = sim('m','Solver','{solver}');"));
        holds(
            &mut e,
            &format!("abs(out.yout - ({factor}).^(0:4)') <= 1e-12 * ({factor})^4"),
        );
    }
}

// A discrete accumulator y[n] = y[n-1] + u[n] is the cumulative sum of its
// input. The step input is 0 before t = 0.3 and 1 from then on. FixedStep
// 'auto' takes the sample time of the Unit Delay (0.1).
#[test]
fn blocksim_sim_accumulator_matches_cumsum() {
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
         set_param('m','SaveFormat','Array','StopTime','1');
         out = sim('m'); u = double((0:10)' >= 3);",
    );
    holds(&mut e, "isequal(out.tout, (0:10)'*0.1)");
    holds(&mut e, "isequal(out.yout, cumsum(u))");
    holds(&mut e, "isequal(out.yout', [0 0 0 1 2 3 4 5 6 7 8])");
    // The same with the step size given.
    run(
        &mut e,
        "b = sim('m','FixedStep','0.1','Solver','FixedStepDiscrete');",
    );
    holds(&mut e, "isequal(b.yout, out.yout)");
}

// Unit Delay page: the output is the input of the previous sample hit and
// holds between hits. With SampleTime 0.2 in a model stepping 0.1 the delay
// of the clock reads 0 0 0 0 0.2 0.2 0.4 0.4 0.6 0.6 0.8.
#[test]
fn blocksim_sim_slow_unit_delay_holds_between_its_hits() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Discrete/Unit Delay','m/Delay','SampleTime','0.2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Delay/1'); add_line('m','Delay/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','1','FixedStep','0.1');
         out = sim('m');",
    );
    holds(&mut e, "numel(out.tout) == 11");
    holds(
        &mut e,
        "abs(out.yout' - [0 0 0 0 0.2 0.2 0.4 0.4 0.6 0.6 0.8]) <= 1e-12",
    );
    // A period the step does not divide is refused, naming the block.
    let err = error(&mut e, "sim('m','FixedStep','0.15');");
    assert!(
        err.contains("Error in 'm/Delay'") && err.contains("not an integer multiple"),
        "{err}"
    );
}

// Dialog text is evaluated in the base workspace when a run starts.
#[test]
fn blocksim_sim_reads_workspace_parameters_at_each_run() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/One');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','K');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','One/1','Gain/1'); add_line('m','Gain/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','1');
         K = 4; a = sim('m'); K = 5; b = sim('m'); K = [1 2 3]; c = sim('m');",
    );
    holds(&mut e, "a.yout == 4");
    holds(&mut e, "b.yout == 5");
    // A vector gain makes a vector signal: one column per element.
    holds(&mut e, "isequal(size(c.yout), [51 3])");
    holds(&mut e, "isequal(c.yout(end,:), [1 2 3])");
    // Inside a function the dialogs still read the base workspace.
    run(&mut e, "K = 7; f = @() sim('m'); d = f();");
    holds(&mut e, "d.yout == 7");
}

#[test]
fn blocksim_sim_errors_name_the_blocks() {
    let mut e = Engine::default();
    // Sum -> Gain -> Sum: every block needs the other in the same step,
    // which AlgebraicLoopMsg 'error' refuses.
    run(
        &mut e,
        "new_system('a');
         add_block('simulink/Sources/Constant','a/C');
         add_block('simulink/Math Operations/Sum','a/Sum','Inputs','+-');
         add_block('simulink/Math Operations/Gain','a/Gain','Gain','0.5');
         add_block('simulink/Sinks/Out1','a/Out1');
         add_line('a','C/1','Sum/1'); add_line('a','Sum/1','Gain/1');
         add_line('a','Gain/1','Sum/2'); add_line('a','Gain/1','Out1/1');
         set_param('a','SaveFormat','Array','AlgebraicLoopMsg','error');",
    );
    let err = error(&mut e, "sim('a');");
    assert!(
        err.contains("Algebraic loop in 'a': 'a/Sum' -> 'a/Gain' -> 'a/Sum'"),
        "{err}"
    );
    // An unknown variable in a dialog.
    let mut e = Engine::default();
    constant_integrator(&mut e, "nosuchvariable", "0");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/C': parameter 'Value' ('nosuchvariable')")
            && err.contains("nosuchvariable'"),
        "{err}"
    );
    // The error can be caught and keeps its text.
    run(
        &mut e,
        "try, sim('m'); msg = ''; catch err, msg = err.message; end",
    );
    holds(&mut e, "contains(msg, 'Error in ''m/C''')");
    // An Integrator option that contradicts another one names the block
    // (the options themselves: tests/blocksim_integrator.rs).
    run(
        &mut e,
        "set_param('m/C','Value','1'); set_param('m/Int','LimitOutput','on','WrapState','on');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Int'")
            && err.contains("LimitOutput")
            && err.contains("WrapState"),
        "{err}"
    );
    run(
        &mut e,
        "set_param('m/Int','LimitOutput','off','WrapState','off');",
    );
    // Variable-step solvers run (tests/blocksim_varstep.rs), and so does
    // the Dataset format (tests/blocksim_dataset.rs).
    run(&mut e, "v = sim('m','Solver','ode45','StopTime','1');");
    holds(&mut e, "abs(v.yout(end) - 1) <= 1e-12");
    run(
        &mut e,
        "d = sim('m','SaveFormat','Dataset','StopTime','1');",
    );
    holds(&mut e, "abs(d.yout{1}.Values.Data(end) - 1) <= 1e-12");
    let err = error(&mut e, "sim('nomodel');");
    assert!(err.contains("'nomodel' is not loaded"), "{err}");
    let err = error(&mut e, "sim('m','NoSuchParameter','1');");
    assert!(err.contains("NoSuchParameter"), "{err}");
    let err = error(&mut e, "sim('m','StopTime','nosuchvariable');");
    assert!(err.contains("'StopTime'") && err.contains("'m'"), "{err}");
    // After all that the model still runs.
    run(&mut e, "out = sim('m','StopTime','1');");
    holds(&mut e, "abs(out.yout(end) - 1) <= 1e-12");
}

// 1 / t is infinite at t = 0: the run stops and names block and time.
#[test]
fn blocksim_sim_nonfinite_output_names_block_and_time() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/One');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Product','m/Div','Inputs','*/');
         add_block('simulink/Sinks/Terminator','m/End');
         add_line('m','One/1','Div/1'); add_line('m','Clock/1','Div/2');
         add_line('m','Div/1','End/1');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Div': the output is not finite (Inf or NaN) at time 0."),
        "{err}"
    );
    run(&mut e, "out = sim('m','StartTime','1','StopTime','2');");
    holds(&mut e, "isequal(out.who, {'tout'})");
}

#[test]
fn blocksim_sim_output_object_and_workspace_outputs() {
    let mut e = Engine::default();
    constant_integrator(&mut e, "2", "1");
    run(
        &mut e,
        "add_block('simulink/Sinks/To Workspace','m/Log','SaveFormat','Array');
         add_line('m','Int/1','Log/1');
         set_param('m','StopTime','1','FixedStep','0.1');
         out = sim('m');",
    );
    holds(&mut e, "strcmp(class(out), 'Simulink.SimulationOutput')");
    holds(
        &mut e,
        "isa(out, 'Simulink.SimulationOutput') & isobject(out)",
    );
    holds(&mut e, "isequal(out.who, {'simout'; 'tout'; 'yout'})");
    holds(&mut e, "isequal(out.get('simout'), out.simout)");
    holds(
        &mut e,
        "isequal(get(out,'yout'), out.yout) & isequal(out.find('tout'), out.tout)",
    );
    holds(
        &mut e,
        "isequal(out.simout, out.yout) & isequal(size(out.simout), [11 1])",
    );
    holds(
        &mut e,
        "out.tout(end) == 1 & abs(out.yout(end) - 3) <= 1e-13",
    );
    holds(
        &mut e,
        "isempty(out.ErrorMessage) & ischar(out.ErrorMessage)",
    );
    holds(
        &mut e,
        "isequal(properties(out), {'tout'; 'yout'; 'simout'; 'ErrorMessage'})",
    );
    let shown = printed(&mut e, "out");
    assert!(
        shown.contains("Simulink.SimulationOutput:")
            && shown.contains("tout: [11x1 double]")
            && shown.contains("simout: [11x1 double]")
            && shown.contains("ErrorMessage: [0x0 char]"),
        "{shown}"
    );
    assert!(printed(&mut e, "disp(out)").contains("yout: [11x1 double]"));
    let err = error(&mut e, "out.get('nope')");
    assert!(
        err.contains("'nope'") && err.contains("simout, tout, yout"),
        "{err}"
    );
    let err = error(&mut e, "out.nope");
    assert!(err.contains("'nope'"), "{err}");
    let err = error(&mut e, "out.tout = 1;");
    assert!(err.contains("read-only"), "{err}");
    // sim as a statement sets ans.
    run(&mut e, "clear ans; sim('m');");
    holds(&mut e, "isa(ans, 'Simulink.SimulationOutput')");
    // Parameters given to sim hold for that run only.
    run(&mut e, "long = sim('m','StopTime','2','FixedStep','0.5');");
    holds(&mut e, "isequal(long.tout', 0:0.5:2)");
    holds(&mut e, "strcmp(get_param('m','StopTime'), '1')");
    // ReturnWorkspaceOutputs 'off': the variables land in the workspace.
    run(
        &mut e,
        "clear ans; sim('m','ReturnWorkspaceOutputs','off','OutputSaveName','y2');",
    );
    holds(&mut e, "exist('tout','var') == 1 & exist('y2','var') == 1");
    holds(
        &mut e,
        "exist('simout','var') == 1 & exist('ans','var') == 0",
    );
    holds(&mut e, "isequal(tout, out.tout) & isequal(y2, out.yout)");
    // SaveTime and SaveOutput switch the two variables off.
    run(
        &mut e,
        "bare = sim('m','SaveTime','off','SaveOutput','off');",
    );
    holds(&mut e, "isequal(bare.who, {'simout'})");
}

// To Workspace page: Decimation keeps every n-th sample, "Limit data points
// to last" the most recent ones; 'Structure With Time' holds time,
// signals.values, signals.dimensions and blockName.
#[test]
fn blocksim_sim_to_workspace_formats_and_limits() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Sinks/To Workspace','m/Every','VariableName','every','SaveFormat','Array');
         add_block('simulink/Sinks/To Workspace','m/Third','VariableName','third','SaveFormat','Array','Decimation','3');
         add_block('simulink/Sinks/To Workspace','m/Last','VariableName','last4','SaveFormat','Array','MaxDataPoints','4');
         add_block('simulink/Sinks/To Workspace','m/St','VariableName','st','SaveFormat','Structure With Time','SampleTime','0.5');
         add_line('m','Clock/1','Every/1'); add_line('m','Clock/1','Third/1');
         add_line('m','Clock/1','Last/1'); add_line('m','Clock/1','St/1');
         set_param('m','StopTime','2','FixedStep','0.25');
         out = sim('m');",
    );
    holds(&mut e, "isequal(out.every', 0:0.25:2)");
    holds(&mut e, "isequal(out.third', [0 0.75 1.5])");
    holds(&mut e, "isequal(out.last4', [1.25 1.5 1.75 2])");
    holds(&mut e, "isequal(out.st.time', 0:0.5:2)");
    holds(&mut e, "isequal(out.st.signals.values, out.st.time)");
    holds(
        &mut e,
        "out.st.signals.dimensions == 1 & strcmp(out.st.blockName, 'm/St')",
    );
    holds(
        &mut e,
        "isequal(fieldnames(out.st), {'time'; 'signals'; 'blockName'})",
    );
    // The default format is a timeseries (tests/blocksim_dataset.rs).
    run(
        &mut e,
        "add_block('simulink/Sinks/To Workspace','m/Ts'); add_line('m','Clock/1','Ts/1'); out = sim('m');",
    );
    holds(
        &mut e,
        "isa(out.simout, 'timeseries') && isequal(out.simout.Data', 0:0.25:2)",
    );
    run(
        &mut e,
        "set_param('m/Ts','SaveFormat','Array','VariableName','every');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("'every'") && err.contains("more than one"),
        "{err}"
    );
}

// Root Outports in port order; 'StructureWithTime' has time and one signals
// element per port with values, dimensions, label and blockName.
#[test]
fn blocksim_sim_outports_array_and_structure_formats() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Sources/Constant','m/V','Value','[1 2;3 4]');
         add_block('simulink/Sources/Constant','m/W','Value','[5 6]');
         add_block('simulink/Sinks/Out1','m/First');
         add_block('simulink/Sinks/Out1','m/Second');
         add_line('m','W/1','First/1'); add_line('m','Clock/1','Second/1');
         set_param('m','StopTime','1','FixedStep','0.5','SaveFormat','Array');
         out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout, [5 6 0; 5 6 0.5; 5 6 1])");
    run(&mut e, "s = sim('m','SaveFormat','StructureWithTime');");
    holds(&mut e, "isequal(s.yout.time, [0; 0.5; 1])");
    holds(&mut e, "isequal(size(s.yout.signals), [1 2])");
    holds(&mut e, "isequal(s.yout.signals(1).values, [5 6; 5 6; 5 6])");
    holds(&mut e, "s.yout.signals(1).dimensions == 2");
    holds(&mut e, "isequal(s.yout.signals(2).values, [0; 0.5; 1])");
    holds(&mut e, "strcmp(s.yout.signals(2).blockName, 'm/Second')");
    run(&mut e, "s = sim('m','SaveFormat','Structure');");
    holds(&mut e, "isempty(s.yout.time) & numel(s.yout.signals) == 2");
    // A matrix signal: rows-by-columns-by-samples in a structure; not an
    // Array-format column.
    run(
        &mut e,
        "add_block('simulink/Sinks/Out1','m/Third'); add_line('m','V/1','Third/1');
         s = sim('m','SaveFormat','StructureWithTime');",
    );
    holds(&mut e, "isequal(size(s.yout.signals(3).values), [2 2 3])");
    holds(
        &mut e,
        "isequal(s.yout.signals(3).values(:,:,2), [1 2;3 4])",
    );
    holds(&mut e, "isequal(s.yout.signals(3).dimensions, [2 2])");
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("'m/Third'") && err.contains("[2x2]"), "{err}");
}

// Sources and stateless blocks against their formulas, with FixedStep 0.1:
// Sine Wave A sin(w t + p) + b, Ramp, Pulse Generator (period 1, width 50 %),
// Saturation, Abs, Sign, Switch (u2 >= Threshold) and Product.
#[test]
fn blocksim_sim_sources_and_math_blocks_follow_their_formulas() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Sine Wave','m/Sine','Amplitude','2','Frequency','3','Phase','0.5','Bias','1');
         add_block('simulink/Sources/Ramp','m/Ramp','slope','2','start','0.5','InitialOutput','-1');
         add_block('simulink/Sources/Pulse Generator','m/Pulse','Period','1','PulseWidth','50','Amplitude','3');
         add_block('simulink/Discontinuities/Saturation','m/Sat','UpperLimit','1.5','LowerLimit','0');
         add_block('simulink/Math Operations/Abs','m/Abs');
         add_block('simulink/Math Operations/Sign','m/Sign');
         add_block('simulink/Signal Routing/Switch','m/Switch','Threshold','1');
         add_block('simulink/Math Operations/Product','m/Prod');
         add_block('simulink/Sources/Ground','m/Ground');
         names = {'Sine','Ramp','Pulse','Sat','Abs','Sign','Switch','Prod'};
         for k = 1:numel(names)
           add_block('simulink/Sinks/To Workspace',['m/Log' names{k}],'VariableName',['v' names{k}],'SaveFormat','Array');
           add_line('m',[names{k} '/1'],['Log' names{k} '/1']);
         end
         add_line('m','Sine/1','Sat/1'); add_line('m','Ramp/1','Abs/1'); add_line('m','Ramp/1','Sign/1');
         add_line('m','Sine/1','Switch/1'); add_line('m','Ramp/1','Switch/2'); add_line('m','Ground/1','Switch/3');
         add_line('m','Sine/1','Prod/1'); add_line('m','Pulse/1','Prod/2');
         set_param('m','StopTime','2','FixedStep','0.1');
         out = sim('m'); t = out.tout; n = (0:20)';
         sine = 2*sin(3*t + 0.5) + 1; ramp = -1 + 2*max(t - 0.5, 0); pulse = 3*double(mod(n,10) < 5);",
    );
    holds(&mut e, "abs(out.vSine - sine) <= 1e-14");
    holds(&mut e, "abs(out.vRamp - ramp) <= 1e-14");
    holds(&mut e, "isequal(out.vPulse, pulse)");
    holds(&mut e, "abs(out.vSat - min(max(sine, 0), 1.5)) <= 1e-14");
    holds(&mut e, "abs(out.vAbs - abs(ramp)) <= 1e-14");
    holds(&mut e, "isequal(out.vSign, sign(out.vRamp))");
    holds(&mut e, "abs(out.vSwitch - sine.*(ramp >= 1)) <= 1e-14");
    holds(&mut e, "abs(out.vProd - sine.*pulse) <= 1e-13");
}

// An input left open reads 0 (as if grounded) and the run warns once per
// port; an open output is fine.
#[test]
fn blocksim_sim_unconnected_input_reads_zero_with_a_warning() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/Unused');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','++');
         add_block('simulink/Sources/Constant','m/Three','Value','3');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Three/1','Sum/2'); add_line('m','Sum/1','Out1/1');
         set_param('m','SaveFormat','Array','StopTime','1');
         lastwarn(''); out = sim('m'); [msg, id] = lastwarn;",
    );
    holds(&mut e, "out.yout == 3");
    holds(
        &mut e,
        "strcmp(msg, 'Input port 1 of ''m/Sum'' is not connected; it reads 0.')",
    );
    holds(&mut e, "strcmp(id, 'Simulink:Engine:InputNotConnected')");
}

// A run of zero length has one time point; a stop time the step does not
// reach ends one partial step short of it.
#[test]
fn blocksim_sim_time_grid_edges() {
    let mut e = Engine::default();
    constant_integrator(&mut e, "1", "0");
    run(&mut e, "z = sim('m','StopTime','0');");
    holds(&mut e, "isequal(z.tout, 0) & isequal(z.yout, 0)");
    run(&mut e, "p = sim('m','StopTime','1','FixedStep','0.3');");
    holds(&mut e, "abs(p.tout' - [0 0.3 0.6 0.9]) <= 1e-15");
    run(
        &mut e,
        "s = sim('m','StartTime','1','StopTime','2','FixedStep','0.5');",
    );
    holds(
        &mut e,
        "isequal(s.tout', [1 1.5 2]) & abs(s.yout' - [0 0.5 1]) <= 1e-15",
    );
    let err = error(&mut e, "sim('m','StopTime','-1');");
    assert!(err.contains("'StopTime'"), "{err}");
    let err = error(&mut e, "sim('m','FixedStep','0');");
    assert!(err.contains("'FixedStep'"), "{err}");
    let err = error(&mut e, "sim('m','StopTime','1e12','FixedStep','1e-3');");
    assert!(
        err.contains("steps") || err.contains("time points"),
        "{err}"
    );
}

// Analytic algebraic loop: A = 1 - 0.5 * (A + t) = (2 - t)/3.
#[test]
fn blocksim_sim_inherited_feedback_revisits_guessed_rate() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
        add_block('simulink/Sources/Constant','m/C','Value','1','SampleTime','0.2');
        add_block('simulink/Sources/Clock','m/Clock');
        add_block('simulink/Math Operations/Sum','m/A','Inputs','++');
        add_block('simulink/Math Operations/Sum','m/B','Inputs','++');
        add_block('simulink/Math Operations/Gain','m/G','Gain','-0.5');
        add_block('simulink/Sinks/Out1','m/Out');
        add_line('m','C/1','A/1'); add_line('m','G/1','A/2');
        add_line('m','A/1','B/1'); add_line('m','Clock/1','B/2');
        add_line('m','B/1','G/1'); add_line('m','A/1','Out/1');
        set_param('m','Solver','FixedStepDiscrete','FixedStep','0.1','StopTime','0.1','AlgebraicLoopMsg','none','SaveFormat','Array'); out = sim('m');",
    );
    holds(&mut e, "abs(out.yout - [2/3; 19/30]) <= 1e-12");
}

// Public Unary Minus reference: y = -u element by element, with the same
// dimensions. Integer saturation has no effect on these double signals.
// https://www.mathworks.com/help/simulink/slref/unaryminus.html
#[test]
fn blocksim_sim_unary_minus_constant_vectors_and_matrices() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','[-2 0 3]');
         add_block('simulink/Math Operations/Unary Minus','m/Neg');
         add_block('simulink/Sinks/Out1','m/O');
         add_line('m','C/1','Neg/1'); add_line('m','Neg/1','O/1');
         set_param('m','SaveFormat','Array','StopTime','0.2','FixedStep','0.1');
         a = sim('m'); set_param('m/Neg','SaturateOnIntegerOverflow','on'); b = sim('m');",
    );
    holds(&mut e, "strcmp(get_param('m/Neg','SampleTime'), '-1')");
    holds(&mut e, "isequal(a.yout, [2 0 -3; 2 0 -3; 2 0 -3])");
    holds(&mut e, "isequal(a.yout, b.yout)");
    run(
        &mut e,
        "set_param('m/C','Value','[1 2; 3 4]','VectorParams1D','off'); c = sim('m','SaveFormat','StructureWithTime');",
    );
    holds(&mut e, "isequal(size(c.yout.signals.values), [2 2 3])");
    for sample in 1..=3 {
        holds(
            &mut e,
            &format!("isequal(c.yout.signals.values(:,:,{sample}), [-1 -2; -3 -4])"),
        );
    }
}

// Analytic reference: each sine channel is A sin(w*t+p)+b; negate it.
#[test]
fn blocksim_sim_unary_minus_sine_vector() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Sine Wave','m/S','Amplitude','[1 2 3]', ...
                   'Frequency','[1 2 3]','Phase','[0 0.5 1]','Bias','[0 1 -1]');
         add_block('simulink/Math Operations/Unary Minus','m/Neg');
         add_block('simulink/Sinks/Out1','m/O');
         add_line('m','S/1','Neg/1'); add_line('m','Neg/1','O/1');
         a = sim('m','SaveFormat','Array','StopTime','1','FixedStep','0.1');",
    );
    // Evaluate the analytic reference directly in scalar f64 arithmetic
    // and compare every logged channel exactly.
    run(&mut e, "times = a.tout; values = a.yout;");
    let Some(Array::Numeric(times)) = e.array("times") else {
        panic!("missing time log");
    };
    let Some(Array::Numeric(values)) = e.array("values") else {
        panic!("missing output log");
    };
    assert_eq!((values.rows(), values.cols()), (times.len(), 3));
    for (row, &t) in times.data().iter().enumerate() {
        let expected = [
            -t.sin(),
            -(2. * (2. * t + 0.5).sin() + 1.),
            -(3. * (3. * t + 1.).sin() - 1.),
        ];
        for (col, expected) in expected.into_iter().enumerate() {
            assert_eq!(
                values.data()[col * times.len() + row],
                expected,
                "t={t}, channel={col}"
            );
        }
    }
}

// Public Bias reference: y = u + Bias, default 0.0; analytic vector sums.
// https://www.mathworks.com/help/simulink/slref/bias.html
#[test]
fn blocksim_sim_bias_scalar_vector_and_workspace_expression() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','[-2 0 3]');
         add_block('simulink/Math Operations/Bias','m/B');
         add_block('simulink/Sinks/Out1','m/O');
         add_line('m','C/1','B/1'); add_line('m','B/1','O/1');
         set_param('m','SaveFormat','Array','StopTime','0.2','FixedStep','0.1');
         a = sim('m'); K = 2; set_param('m/B','Bias','2*K'); b = sim('m');
         K = [1 -2 3]; c = sim('m');
         set_param('m/B','SaturateOnIntegerOverflow','on'); d = sim('m');",
    );
    holds(&mut e, "isequal(a.yout, [-2 0 3; -2 0 3; -2 0 3])");
    holds(&mut e, "isequal(b.yout, [2 4 7; 2 4 7; 2 4 7])");
    holds(&mut e, "isequal(c.yout, [0 -4 9; 0 -4 9; 0 -4 9])");
    holds(&mut e, "isequal(c.yout, d.yout)");
    holds(
        &mut e,
        "isfield(get_param('m/B','DialogParameters'), 'Bias')",
    );
    run(
        &mut e,
        "set_param('m/B','Bias','[2; -4; 6]'); f = sim('m');",
    );
    holds(&mut e, "isequal(c.yout, f.yout)");
}

// Bias requires a finite scalar or vector with the input width (reference
// above); mismatches must report the owning block rather than panic.
#[test]
fn blocksim_sim_bias_vector_width_mismatch() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','[1 2 3]');
         add_block('simulink/Math Operations/Bias','m/B','Bias','[4 5]');
         add_line('m','C/1','B/1');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("m/B") && err.contains("width 2") && err.contains("width 3"),
        "{err}"
    );
    for bias in ["[]", "inf", "[1 2; 3 4]"] {
        run(&mut e, &format!("set_param('m/B','Bias','{bias}');"));
        let err = error(&mut e, "sim('m');");
        assert!(err.contains("m/B") && err.contains("Bias"), "{err}");
    }
}

// Public Unit Delay and Pulse Generator references: Delay outputs the
// preceding hit's input and holds; pulse period .4, width 50%, phase .15.
// https://www.mathworks.com/help/simulink/slref/unitdelay.html
// https://www.mathworks.com/help/simulink/slref/pulsegenerator.html
// Hand sequence at the union of hits/edges:
// t:    0 .05 .15 .25 .35 .45 .50 .55 .65 .75 .85 .95 1
// D.2: -1 -1  -1  .05 .05 .25 .25 .25 .45 .45 .65 .65 .65
// D.5: -2 -2  -2  -2  -2  -2   0   0   0   0   0   0 .5
// P:    0  0   2   2   0   0   0   2   2   0   0   2  2
#[test]
fn blocksim_sim_multirate_offset_delays_and_phased_pulse() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/C');
         add_block('simulink/Discrete/Unit Delay','m/Fast','SampleTime','[0.2 0.05]','InitialCondition','-1');
         add_block('simulink/Discrete/Unit Delay','m/Slow','SampleTime','[0.5 0]','InitialCondition','-2');
         add_block('simulink/Sources/Pulse Generator','m/P','Period','0.4','PulseWidth','50','PhaseDelay','0.15','Amplitude','2');
         add_block('simulink/Sinks/Out1','m/O1','Port','1');
         add_block('simulink/Sinks/Out1','m/O2','Port','2');
         add_block('simulink/Sinks/Out1','m/O3','Port','3');
         add_line('m','C/1','Fast/1'); add_line('m','C/1','Slow/1');
         add_line('m','Fast/1','O1/1'); add_line('m','Slow/1','O2/1'); add_line('m','P/1','O3/1');
         set_param('m','SaveFormat','Array','StopTime','1');
         a = sim('m','Solver','VariableStepDiscrete');
         ts = [0 .05 .15 .25 .35 .45 .5 .55 .65 .75 .85 .95 1]';
         expected = [-1 -1 -1 .05 .05 .25 .25 .25 .45 .45 .65 .65 .65;
                     -2 -2 -2 -2 -2 -2 0 0 0 0 0 0 .5;
                     0 0 2 2 0 0 0 2 2 0 0 2 2]';",
    );
    holds(&mut e, "numel(a.tout) == numel(ts)");
    holds(&mut e, "abs(a.tout-ts) < 1e-14");
    holds(&mut e, "max(abs(a.yout-expected)) < 1e-14");
    // Fixed grid includes every hit too, plus intermediate held values.
    run(
        &mut e,
        "b = sim('m','Solver','FixedStepDiscrete','FixedStep','0.05');",
    );
    holds(&mut e, "abs(b.tout-(0:20)'*0.05) < 1e-14");
    holds(
        &mut e,
        "max(abs(b.yout(round(ts/0.05)+1,:)-expected)) < 1e-14",
    );
    holds(
        &mut e,
        "abs(b.yout(:,1)'-[-1 -1 -1 -1 -1 .05 .05 .05 .05 .25 .25 .25 .25 .45 .45 .45 .45 .65 .65 .65 .65]) < 1e-14",
    );
}

// Discrete sample offsets are nonnegative and strictly below the period:
// https://www.mathworks.com/help/matlab/ref/matlab.system.createsampletime.html
#[test]
fn blocksim_sim_multirate_offset_rejects_offset_at_or_above_period() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); add_block('simulink/Discrete/Unit Delay','m/D');",
    );
    for sample_time in ["[0.2 0.2]", "[0.2 0.3]", "[0.2 -0.05]"] {
        run(
            &mut e,
            &format!("set_param('m/D','SampleTime','{sample_time}');"),
        );
        let err = error(&mut e, "sim('m');");
        assert!(
            err.contains("m/D") && err.contains("0 <= offset < period"),
            "{err}"
        );
    }
}

// Analytic reference: the delay/Bias accumulator holds 5*k on
// [.1*k,.1*(k+1)), k=0..9. Its integral is .1*5*sum(0..9)=22.5.
// At each .05 fixed step RK4 adds an exactly representable multiple of .25.
// Separately R'=1, R(0)=0 gives R=t: a discrete Gain samples that ramp at
// .25*k and holds it, while a Unit Delay exposes the preceding ramp sample.
#[test]
fn blocksim_sim_multirate_continuous_held_steps_and_sampled_ramp() {
    for solver in ["ode4", "ode45"] {
        let mut e = Engine::default();
        run(
            &mut e,
            "new_system('m');
             add_block('simulink/Discrete/Unit Delay','m/Hold','SampleTime','0.1');
             add_block('simulink/Math Operations/Bias','m/Increment','Bias','5');
             add_block('simulink/Continuous/Integrator','m/Area');
             add_line('m','Hold/1','Increment/1'); add_line('m','Increment/1','Hold/1');
             add_line('m','Hold/1','Area/1');
             add_block('simulink/Sources/Constant','m/One');
             add_block('simulink/Continuous/Integrator','m/Ramp');
             add_block('simulink/Math Operations/Gain','m/Sample','SampleTime','0.25');
             add_block('simulink/Discrete/Unit Delay','m/Previous','SampleTime','0.25','InitialCondition','-1');
             add_line('m','One/1','Ramp/1'); add_line('m','Ramp/1','Sample/1');
             add_line('m','Ramp/1','Previous/1');
             add_block('simulink/Sinks/Out1','m/O1','Port','1');
             add_block('simulink/Sinks/Out1','m/O2','Port','2');
             add_block('simulink/Sinks/Out1','m/O3','Port','3');
             add_line('m','Area/1','O1/1'); add_line('m','Sample/1','O2/1');
             add_line('m','Previous/1','O3/1');
             set_param('m','SaveFormat','Array','StopTime','1','FixedStep','0.05','MaxStep','0.4','RelTol','1e-10','AbsTol','1e-12');",
        );
        run(&mut e, &format!("a = sim('m','Solver','{solver}');"));
        let area = scalar(&mut e, "a.yout(end,1)");
        if solver == "ode4" {
            assert_eq!(area, 22.5);
        } else {
            assert!((area - 22.5).abs() < 1e-9, "{solver}: {area}");
        }
        // All discrete hits must be logged even with MaxStep larger than
        // either period. Check every held value, including between hits.
        for k in 0..=10 {
            holds(
                &mut e,
                &format!("any(abs(a.tout-{}) < 1e-14)", k as f64 * 0.1),
            );
        }
        for k in 0..=4 {
            holds(
                &mut e,
                &format!("any(abs(a.tout-{}) < 1e-14)", k as f64 * 0.25),
            );
        }
        holds(
            &mut e,
            "abs(a.yout(:,2) - floor((a.tout+1e-14)/0.25)*0.25) < 1e-13",
        );
        holds(&mut e, "abs(a.yout(a.tout < 0.25-1e-14,3)+1) < 1e-13");
        holds(
            &mut e,
            "abs(a.yout(a.tout >= 0.25-1e-14,3) - (floor((a.tout(a.tout >= 0.25-1e-14)+1e-14)/0.25)-1)*0.25) < 1e-13",
        );
        // Integral at every logged point, including partial held intervals.
        run(
            &mut e,
            "k = min(floor((a.tout+1e-14)/0.1),9); exact = 0.25*k.*(k-1)+5*k.*(a.tout-0.1*k);",
        );
        holds(&mut e, "abs(a.yout(:,1)-exact) < 1e-9");
    }
}
