//! Inputs of a block-diagram run and model files: the From Workspace block,
//! root Inport blocks loading ExternalInput, Simulink.SimulationInput, and
//! save_system / load_system / open_system / close_system with a file.
//! Behaviour follows the public reference pages
//! (https://www.mathworks.com/help/simulink/slref/fromworkspace.html,
//! .../slref/inport.html, .../gui/input.html,
//! .../slref/simulink.simulationinput.html, .../slref/save_system.html,
//! .../slref/load_system.html, .../slref/close_system.html). Expected values:
//! numpy.interp and scipy.interpolate.interp1d (linear, extrapolated,
//! kind="previous"), printed by tool/refs/blocksim/inputs.py; each test
//! names the line it uses.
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

/// From Workspace (variable `simin`) -> Out1 in model `m`, saved as an
/// array, with a fixed step of 0.5 up to t = 2.
fn from_workspace(e: &mut Engine) {
    run(
        e,
        "new_system('m');
         add_block('simulink/Sources/From Workspace','m/Src');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Src/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','2');",
    );
}

/// In1 -> Gain 2 -> Out1 in model `m`, saved as an array, with a fixed
/// step of 0.1 up to t = 1.
fn inport_gain(e: &mut Engine) {
    run(
        e,
        "new_system('m');
         add_block('simulink/Sources/In1','m/In1');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','In1/1','Gain/1'); add_line('m','Gain/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.1','StopTime','1');",
    );
}

/// Clock -> Gain K -> Out1 in model `m`: yout = K * t, with a fixed step
/// of 0.5 up to t = 1.
fn clock_gain(e: &mut Engine) {
    run(
        e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','K');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Gain/1'); add_line('m','Gain/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');",
    );
}

// From Workspace page, "Interpolate data" on: linear interpolation between
// adjacent data points. For (0,0), (1,1), (2,4) at t = 0:0.5:2:
// # numpy: np.interp([0,.5,1,1.5,2],[0,1,2],[0,1,4]) -> [0 0.5 1 2.5 4]
// (inputs.py "interp at 0:0.5:2" and "width 2 at 0:0.5:2").
#[test]
fn blocksim_inputs_from_workspace_interpolates_a_matrix() {
    let mut e = Engine::default();
    from_workspace(&mut e);
    run(&mut e, "simin = [0 0; 1 1; 2 4]; out = sim('m');");
    holds(&mut e, "isequal(out.tout', [0 0.5 1 1.5 2])");
    holds(&mut e, "isequal(out.yout', [0 0.5 1 2.5 4])");
    // The expression is evaluated when the run starts: new data, new run.
    run(&mut e, "simin = [0 1; 2 3]; out = sim('m');");
    holds(&mut e, "isequal(out.yout', [1 1.5 2 2.5 3])");
    // Any expression that gives the data, and two data columns for a
    // signal of width 2.
    run(
        &mut e,
        "set_param('m/Src','VariableName','[(0:2)'', 10*(0:2)'', -(0:2)'']'); out = sim('m');",
    );
    holds(
        &mut e,
        "isequal(out.yout, [0 0; 5 -0.5; 10 -1; 15 -1.5; 20 -2])",
    );
}

// From Workspace page, "Form output after final data value by": with
// Interpolate on, 'Extrapolation' continues the line through the last two
// points (slope 3 here: 5.5, 7), 'Holding final value' holds 4 and 'Setting
// to zero' gives 0; before the first point the line through the first two
// points is used.
// # scipy: interp1d(t, u, fill_value="extrapolate") -> [.. 4 5.5 7] and
// [-2 -0.5 1] (inputs.py "extrapolated to t = 3", "back-extrapolated").
#[test]
fn blocksim_inputs_from_workspace_after_the_final_value() {
    let mut e = Engine::default();
    from_workspace(&mut e);
    run(
        &mut e,
        "simin = [0 0; 1 1; 2 4]; set_param('m','StopTime','3'); out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout', [0 0.5 1 2.5 4 5.5 7])");
    run(
        &mut e,
        "set_param('m/Src','OutputAfterFinalValue','Holding final value'); out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout', [0 0.5 1 2.5 4 4 4])");
    run(
        &mut e,
        "set_param('m/Src','OutputAfterFinalValue','Setting to zero'); out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout', [0 0.5 1 2.5 4 0 0])");
    // Data that starts after the start time: extrapolated back along the
    // first two points, (1,1) and (2,4): y(0) = -2, y(0.5) = -0.5.
    run(&mut e, "simin = [1 1; 2 4]; out = sim('m','StopTime','1');");
    holds(&mut e, "isequal(out.yout', [-2 -0.5 1])");
    // The page's table: 'Cyclic repetition' with Interpolate on is an error.
    run(
        &mut e,
        "set_param('m/Src','OutputAfterFinalValue','Cyclic repetition');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Src'") && err.contains("'Cyclic repetition' needs"),
        "{err}"
    );
}

// From Workspace page, "Interpolate data" off: the value of the previous
// data point (zero-order hold). For (0,0), (1,1), (2,4) at t = 0:0.5:3 with
// 'Holding final value':
// # scipy: interp1d(t, u, kind="previous") -> [0 0 1 1 4 4 4] (inputs.py
// "zoh at 0:0.5:3"). The page's table makes 'Extrapolation' with
// Interpolate off an error.
#[test]
fn blocksim_inputs_from_workspace_zero_order_hold() {
    let mut e = Engine::default();
    from_workspace(&mut e);
    run(
        &mut e,
        "simin = [0 0; 1 1; 2 4]; set_param('m/Src','Interpolate','off');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Src'")
            && err.contains("'Extrapolation' needs 'Interpolate' = 'on'"),
        "{err}"
    );
    run(
        &mut e,
        "set_param('m/Src','OutputAfterFinalValue','Holding final value'); out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout', [0 0 1 1 4])");
    run(&mut e, "out = sim('m','StopTime','3');");
    holds(&mut e, "isequal(out.yout', [0 0 1 1 4 4 4])");
    run(
        &mut e,
        "set_param('m/Src','OutputAfterFinalValue','Setting to zero'); out = sim('m','StopTime','3');",
    );
    holds(&mut e, "isequal(out.yout', [0 0 1 1 4 0 0])");
    // Before the first data point a held signal is zero.
    run(&mut e, "simin = [1 7; 2 9]; out = sim('m');");
    holds(&mut e, "isequal(out.yout', [0 0 7 7 9])");
}

// A variable-step run lands a step on every data time of a held signal
// (Interpolate off), so the output changes exactly there.
#[test]
fn blocksim_inputs_from_workspace_data_times_are_time_hits() {
    let mut e = Engine::default();
    from_workspace(&mut e);
    run(
        &mut e,
        "simin = [0 1; 0.33 2; 1.27 3];
         set_param('m/Src','Interpolate','off','OutputAfterFinalValue','Holding final value');
         set_param('m','FixedStep','auto','Solver','VariableStepDiscrete');
         out = sim('m');",
    );
    holds(&mut e, "any(out.tout == 0.33) && any(out.tout == 1.27)");
    holds(&mut e, "out.yout(out.tout < 0.33) == 1");
    holds(&mut e, "out.yout(out.tout >= 0.33 & out.tout < 1.27) == 2");
    holds(&mut e, "out.yout(out.tout >= 1.27) == 3");
    // With an integrator behind it (ode45): the integral of the steps,
    // 0.33 * 1 + 0.94 * 2 + 0.73 * 3 = 4.4 at t = 2 (inputs.py "integral
    // of the steps").
    run(
        &mut e,
        "add_block('simulink/Continuous/Integrator','m/Int');
         delete_line('m','Src/1','Out1/1');
         add_line('m','Src/1','Int/1'); add_line('m','Int/1','Out1/1');
         out = sim('m','Solver','ode45');",
    );
    holds(&mut e, "any(out.tout == 0.33) && any(out.tout == 1.27)");
    holds(&mut e, "abs(out.yout(end) - 4.4) <= 1e-9");
}

// The same data as a timeseries and as a structure with time (fields time
// and signals.values) gives the same output as the matrix [t, u].
#[test]
fn blocksim_inputs_from_workspace_timeseries_and_structure() {
    let mut e = Engine::default();
    from_workspace(&mut e);
    run(&mut e, "simin = [0 0; 1 1; 2 4]; ref = sim('m');");
    run(
        &mut e,
        "simin = timeseries([0; 1; 4], [0; 1; 2]); out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout, ref.yout)");
    holds(&mut e, "isequal(out.yout', [0 0.5 1 2.5 4])");
    run(
        &mut e,
        "s = struct(); s.time = [0; 1; 2]; s.signals.values = [0; 1; 4];
         set_param('m/Src','VariableName','s'); out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout, ref.yout)");
    // A timeseries with two values per sample: a signal of width 2.
    run(
        &mut e,
        "simin = timeseries([0 10; 2 30], [0; 2]);
         set_param('m/Src','VariableName','simin'); out = sim('m');",
    );
    holds(
        &mut e,
        "isequal(out.yout, [0 10; 0.5 15; 1 20; 1.5 25; 2 30])",
    );
    // A structure without time: one sample per sample period of the block,
    // repeated with 'Cyclic repetition' (period 0.5: 1 2 3 1 2).
    run(
        &mut e,
        "c = struct(); c.time = []; c.signals.values = [1; 2; 3];
         set_param('m/Src','VariableName','c','SampleTime','0.5','Interpolate','off', ...
             'OutputAfterFinalValue','Cyclic repetition');
         out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout', [1 2 3 1 2])");
}

#[test]
fn blocksim_inputs_from_workspace_errors_name_the_block() {
    let mut e = Engine::default();
    from_workspace(&mut e);
    // The default variable simin does not exist.
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Src': parameter 'VariableName' ('simin') cannot be evaluated"),
        "{err}"
    );
    run(&mut e, "simin = [1; 2; 3];");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Src'") && err.contains("[t, u]"),
        "{err}"
    );
    run(&mut e, "simin = [1 0; 0 1];");
    let err = error(&mut e, "sim('m');");
    assert!(err.contains("must not decrease"), "{err}");
    run(&mut e, "simin = {1, 2};");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("Error in 'm/Src'") && err.contains("timeseries"),
        "{err}"
    );
    // After the errors the model still runs.
    run(&mut e, "simin = [0 2; 2 2]; out = sim('m');");
    holds(&mut e, "out.yout == 2");
}

// Root Inport loading (the "Input" configuration parameter page): with
// LoadExternalInput 'on' and ExternalInput '[t, u]' the first column is the
// time and the next one the data of the first Inport. t = (0:0.1:1)',
// u = t.^2 through a Gain of 2: y = 2 * t.^2 at the data times (analytic;
// inputs.py "2*u at the data times" and "u(0.05)").
#[test]
fn blocksim_inputs_root_inport_loads_a_matrix() {
    let mut e = Engine::default();
    inport_gain(&mut e);
    run(&mut e, "t = (0:0.1:1)'; u = t.^2;");
    // Not loaded: the Inport outputs zero (ground).
    run(&mut e, "out = sim('m');");
    holds(&mut e, "numel(out.yout) == 11 && all(out.yout == 0)");
    holds(
        &mut e,
        "isequal(get_param('m','LoadExternalInput'), 'off') && isequal(get_param('m','ExternalInput'), '[t, u]')",
    );
    run(
        &mut e,
        "set_param('m','LoadExternalInput','on'); out = sim('m');",
    );
    holds(&mut e, "max(abs(out.yout - 2*t.^2)) <= 1e-12");
    // For one run only, through sim's name-value pairs.
    run(
        &mut e,
        "set_param('m','LoadExternalInput','off'); w = [t, 3*t];
         out = sim('m','LoadExternalInput','on','ExternalInput','w');",
    );
    holds(&mut e, "max(abs(out.yout - 6*t)) <= 1e-12");
    // Between the data points the input is interpolated linearly (Inport
    // "Interpolate data" on): u(0.05) = 0.005 between (0,0) and (0.1,0.01).
    run(
        &mut e,
        "out = sim('m','LoadExternalInput','on','FixedStep','0.05');",
    );
    holds(&mut e, "abs(out.yout(2) - 2*0.005) <= 1e-12");
    // Interpolate off: each point holds until the next, and after the last
    // point the output is zero (ground).
    run(
        &mut e,
        "set_param('m/In1','Interpolate','off'); p = [0 1; 0.2 2];
         out = sim('m','LoadExternalInput','on','ExternalInput','p','StopTime','0.4');",
    );
    holds(&mut e, "isequal(out.yout', [2 2 4 0 0])");
}

// A timeseries, a Dataset (one element per Inport) and a comma-separated
// list (one item per Inport, [] for a port without data) as ExternalInput.
#[test]
fn blocksim_inputs_root_inport_timeseries_dataset_and_list() {
    let mut e = Engine::default();
    inport_gain(&mut e);
    run(
        &mut e,
        "t = (0:0.1:1)'; ts = timeseries(t.^2, t);
         set_param('m','LoadExternalInput','on','ExternalInput','ts'); out = sim('m');",
    );
    holds(&mut e, "max(abs(out.yout - 2*t.^2)) <= 1e-12");
    // The yout dataset of a run is input data for the next one.
    run(
        &mut e,
        "first = sim('m','SaveFormat','Dataset'); ds = first.yout;
         out = sim('m','ExternalInput','ds');",
    );
    holds(&mut e, "max(abs(out.yout - 4*t.^2)) <= 1e-12");
    // Two Inports summed: a list with one item per port.
    run(
        &mut e,
        "add_block('simulink/Sources/In1','m/In2');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','++');
         delete_line('m','Gain/1','Out1/1');
         add_line('m','Gain/1','Sum/1'); add_line('m','In2/1','Sum/2');
         add_line('m','Sum/1','Out1/1');
         a = [t, t]; b = timeseries(10*t, t);
         out = sim('m','ExternalInput','a, b');",
    );
    holds(&mut e, "max(abs(out.yout - (2*t + 10*t))) <= 1e-12");
    run(&mut e, "out = sim('m','ExternalInput','a, []');");
    holds(&mut e, "max(abs(out.yout - 2*t)) <= 1e-12");
    // One matrix for both ports: a column each, in port order.
    run(
        &mut e,
        "ab = [t, t, 100*t]; out = sim('m','ExternalInput','ab');",
    );
    holds(&mut e, "max(abs(out.yout - (2*t + 100*t))) <= 1e-11");
    // Mismatches name the model.
    let err = error(&mut e, "sim('m','ExternalInput','a');");
    assert!(
        err.contains("external input of model 'm'") && err.contains("2 root Inport blocks"),
        "{err}"
    );
    let err = error(&mut e, "sim('m','ExternalInput','a, b, a');");
    assert!(err.contains("lists 3 inputs"), "{err}");
    let err = error(&mut e, "sim('m','ExternalInput','nosuchvariable');");
    assert!(
        err.contains("'nosuchvariable' cannot be evaluated"),
        "{err}"
    );
}

// Simulink.SimulationInput page: setVariable gives a variable to one run
// only, shadowing the base workspace; yout = K * t.
#[test]
fn blocksim_inputs_simulation_input_variable_shadows_the_base() {
    let mut e = Engine::default();
    clock_gain(&mut e);
    run(
        &mut e,
        "K = 1; in = Simulink.SimulationInput('m'); in = in.setVariable('K', 3); out = sim(in);",
    );
    holds(&mut e, "isequal(out.yout', [0 1.5 3])");
    holds(
        &mut e,
        "isequal(class(out), 'Simulink.SimulationOutput') && isequal(class(in), 'Simulink.SimulationInput')",
    );
    // The base workspace keeps its own K, and so does the next plain run.
    holds(&mut e, "K == 1");
    run(&mut e, "plain = sim('m');");
    holds(&mut e, "isequal(plain.yout', [0 0.5 1])");
    // A variable the base workspace does not have is gone after the run,
    // also when the run fails.
    run(
        &mut e,
        "set_param('m/Gain','Gain','K*Q'); in2 = setVariable(in, 'Q', 2); out = sim(in2);",
    );
    holds(
        &mut e,
        "isequal(out.yout', [0 3 6]) && exist('Q','var') == 0",
    );
    run(&mut e, "bad = in2.setModelParameter('StopTime','nosuch');");
    let err = error(&mut e, "sim(bad);");
    assert!(err.contains("'StopTime'"), "{err}");
    holds(&mut e, "exist('Q','var') == 0 && K == 1");
    // The object is a value: `in` itself was not changed by setVariable.
    let err = error(&mut e, "sim(in);");
    assert!(err.contains("Error in 'm/Gain'"), "{err}");
    holds(
        &mut e,
        "numel(in.Variables) == 1 && numel(in2.Variables) == 2",
    );
    holds(
        &mut e,
        "isequal(in2.Variables(2).Name, 'Q') && in2.Variables(2).Value == 2",
    );
    run(&mut e, "in3 = in2.removeVariable('Q');");
    holds(&mut e, "numel(in3.Variables) == 1");
}

// setBlockParameter and setModelParameter change one run; the model keeps
// its own values (get_param shows them, and the model is not made dirty).
#[test]
fn blocksim_inputs_simulation_input_parameters_are_for_one_run() {
    let mut e = Engine::default();
    clock_gain(&mut e);
    run(
        &mut e,
        "K = 1; set_param('m','Dirty','off');
         in = Simulink.SimulationInput('m');
         in = setBlockParameter(in, 'm/Gain', 'Gain', '5');
         in = setModelParameter(in, 'StopTime', '2');
         out = sim(in);",
    );
    holds(&mut e, "isequal(out.tout', [0 0.5 1 1.5 2])");
    holds(&mut e, "isequal(out.yout', [0 2.5 5 7.5 10])");
    holds(&mut e, "isequal(get_param('m/Gain','Gain'), 'K')");
    holds(&mut e, "isequal(get_param('m','StopTime'), '1')");
    holds(&mut e, "isequal(get_param('m','Dirty'), 'off')");
    holds(
        &mut e,
        "isequal(in.ModelName, 'm') && isequal(in.BlockParameters.Value, '5') && isequal(in.ModelParameters.Name, 'StopTime')",
    );
    // Numeric values are accepted, and a parameter set twice keeps the
    // last value.
    run(
        &mut e,
        "in = in.setBlockParameter('m/Gain', 'Gain', 4); in = in.setModelParameter('StopTime', 1); out = sim(in);",
    );
    holds(&mut e, "isequal(out.yout', [0 2 4])");
    holds(
        &mut e,
        "numel(in.BlockParameters) == 1 && numel(in.ModelParameters) == 1",
    );
    // disp shows the model name and what was set.
    run(&mut e, "in = in.setVariable('K', 3);");
    let text = printed(&mut e, "disp(in)");
    for part in [
        "Simulink.SimulationInput",
        "ModelName: 'm'",
        "StopTime = '1'",
        "m/Gain: Gain = '4'",
        "K = 3",
    ] {
        assert!(text.contains(part), "{part} is not in:\n{text}");
    }
    let text = printed(&mut e, "fresh = Simulink.SimulationInput('m')");
    assert!(
        text.contains("ModelName: 'm'") && text.contains("Variables: (none)"),
        "{text}"
    );
    // A block that is not in the model, and a model that is not loaded.
    run(
        &mut e,
        "bad = fresh.setBlockParameter('m/Nope','Gain','1');",
    );
    let err = error(&mut e, "sim(bad);");
    assert!(err.contains("'m/Nope'"), "{err}");
    let err = error(&mut e, "sim(Simulink.SimulationInput('nomodel'));");
    assert!(err.contains("'nomodel' is not loaded"), "{err}");
    let err = error(&mut e, "Simulink.SimulationInput()");
    assert!(err.contains("Simulink.SimulationInput(model)"), "{err}");
    let err = error(&mut e, "fresh.ModelName = 'x';");
    assert!(err.contains("read-only"), "{err}");
}

// sim of an array of simulation inputs runs them one after the other and
// returns an array of outputs of the same size.
#[test]
fn blocksim_inputs_simulation_input_array() {
    let mut e = Engine::default();
    clock_gain(&mut e);
    run(
        &mut e,
        "K = 1; a = Simulink.SimulationInput('m'); a = a.setVariable('K', 2);
         b = Simulink.SimulationInput('m'); b = b.setVariable('K', 7);
         outs = sim([a b]);",
    );
    holds(&mut e, "isequal(size(outs), [1 2])");
    holds(&mut e, "isequal(outs(1).yout', [0 1 2])");
    holds(&mut e, "isequal(outs(2).yout', [0 3.5 7])");
    holds(&mut e, "K == 1");
    // One input also runs through its method.
    run(&mut e, "one = a.sim();");
    holds(&mut e, "isequal(one.yout, outs(1).yout)");
}

// setExternalInput gives the root Inport data of one run without changing
// the model's LoadExternalInput: y = 2 * u.
#[test]
fn blocksim_inputs_simulation_input_external_input() {
    let mut e = Engine::default();
    inport_gain(&mut e);
    run(
        &mut e,
        "t = (0:0.1:1)'; in = Simulink.SimulationInput('m');
         in = in.setExternalInput([t, 5*t]); out = sim(in);",
    );
    holds(&mut e, "max(abs(out.yout - 10*t)) <= 1e-12");
    holds(&mut e, "isequal(get_param('m','LoadExternalInput'), 'off')");
    run(
        &mut e,
        "in = in.setExternalInput(timeseries(t.^2, t)); out = sim(in);",
    );
    holds(&mut e, "max(abs(out.yout - 2*t.^2)) <= 1e-12");
    // An expression as text is evaluated when the run starts, with the
    // variables of the run.
    run(
        &mut e,
        "in = in.setExternalInput('[t, v]'); in = in.setVariable('v', 4*t); out = sim(in);",
    );
    holds(&mut e, "max(abs(out.yout - 8*t)) <= 1e-12");
    holds(&mut e, "exist('v','var') == 0");
    let err = error(&mut e, "in.setExternalInput({1})");
    assert!(err.contains("setExternalInput"), "{err}");
}

fn quoted(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

// save_system, close_system, load_system, sim: the reloaded model gives the
// same tout and yout; the file starts with the format header.
#[test]
fn blocksim_inputs_model_file_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    clock_gain(&mut e);
    run(
        &mut e,
        "K = 3; add_block('simulink/Continuous/Integrator','m/Int');
         add_block('simulink/Sinks/Out1','m/Out2');
         add_line('m','Gain/1','Int/1'); add_line('m','Int/1','Out2/1');
         ph = get_param('m/Gain','PortHandles');
         set_param(ph.Outport(1),'DataLogging','on','Name','scaled');
         set_param('m/Gain','Position',[200 80 240 120]);
         before = sim('m');",
    );
    let base = dir.path().join("m");
    run(
        &mut e,
        &format!("file = save_system('m', '{}');", quoted(&base)),
    );
    let file = dir.path().join("m.mrsim");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.starts_with("{\n  \"format\": \"matrust-blocksim\",\n  \"version\": 2,\n"),
        "{text}"
    );
    holds(
        &mut e,
        "isequal(get_param('m','Dirty'), 'off') && isequal(get_param('m','FileName'), file)",
    );
    holds(&mut e, "endsWith(file, 'm.mrsim')");
    // Saved: it closes without a flag.
    run(&mut e, "close_system('m');");
    holds(&mut e, "isempty(find_system)");
    run(&mut e, &format!("h = load_system('{}');", quoted(&file)));
    holds(
        &mut e,
        "isequal(find_system('SearchDepth',0), {'m'}) && h == get_param('m','Handle')",
    );
    holds(&mut e, "isequal(get_param('m','Dirty'), 'off')");
    holds(&mut e, "isequal(get_param('m/Gain','Gain'), 'K')");
    holds(
        &mut e,
        "isequal(get_param('m/Gain','Position'), [200 80 240 120])",
    );
    run(&mut e, "after = sim('m');");
    holds(&mut e, "isequal(after.tout, before.tout)");
    holds(&mut e, "isequal(after.yout, before.yout)");
    holds(
        &mut e,
        "isequal(after.logsout{1}.Values.Data, before.logsout{1}.Values.Data) && isequal(after.logsout{1}.Name, 'scaled')",
    );
    // Loading a model that is loaded returns the loaded one.
    run(&mut e, &format!("h2 = load_system('{}');", quoted(&file)));
    holds(
        &mut e,
        "h2 == h && numel(find_system('SearchDepth',0)) == 1",
    );
}

// close_system on a model with unsaved changes is an error; 0 discards the
// changes and 1 saves them first.
#[test]
fn blocksim_inputs_close_system_saves_or_discards() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("m.mrsim");
    let mut e = Engine::default();
    clock_gain(&mut e);
    run(&mut e, &format!("save_system('m', '{}');", quoted(&file)));
    run(&mut e, "set_param('m/Gain','Gain','7');");
    let err = error(&mut e, "close_system('m')");
    assert!(err.contains("'m'") && err.contains("unsaved"), "{err}");
    holds(&mut e, "isequal(find_system('SearchDepth',0), {'m'})");
    // 0 discards: the file still has the old value.
    run(&mut e, "close_system('m', 0);");
    holds(&mut e, "isempty(find_system)");
    run(&mut e, &format!("load_system('{}');", quoted(&file)));
    holds(&mut e, "isequal(get_param('m/Gain','Gain'), 'K')");
    // 1 saves to the model's file first.
    run(
        &mut e,
        "set_param('m/Gain','Gain','9'); close_system('m', 1);",
    );
    holds(&mut e, "isempty(find_system)");
    run(&mut e, &format!("load_system('{}');", quoted(&file)));
    holds(&mut e, "isequal(get_param('m/Gain','Gain'), '9')");
    // Saving under a new name renames the loaded model.
    run(
        &mut e,
        &format!(
            "f2 = save_system('m', '{}');",
            quoted(&dir.path().join("copy1"))
        ),
    );
    holds(
        &mut e,
        "isequal(find_system('SearchDepth',0), {'copy1'}) && endsWith(f2, 'copy1.mrsim')",
    );
    assert!(dir.path().join("copy1.mrsim").is_file());
    // Other file types are refused.
    let err = error(
        &mut e,
        &format!(
            "save_system('copy1', '{}');",
            quoted(&dir.path().join("x.foo"))
        ),
    );
    assert!(err.contains(".mrsim"), "{err}");
}

// load_system and open_system find `<name>.mrsim` by name in the current
// folder; open_system prints nothing; sim loads a model that is not loaded;
// a file of the desktop Model editor is refused with a pointer to it.
#[test]
fn blocksim_inputs_load_by_name_and_foreign_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    clock_gain(&mut e);
    // Without a second argument the file goes to the current folder.
    run(&mut e, "K = 2; f = save_system('m'); bdclose('m');");
    assert!(dir.path().join("m.mrsim").is_file());
    holds(&mut e, "isempty(find_system)");
    let text = printed(&mut e, "open_system('m')");
    assert_eq!(text, "");
    holds(
        &mut e,
        "isequal(find_system('SearchDepth',0), {'m'}) && isequal(gcs, 'm')",
    );
    run(&mut e, "bdclose('m'); load_system('m'); bdclose('m');");
    // sim reads the file of a model that is not loaded.
    run(&mut e, "out = sim('m');");
    holds(&mut e, "isequal(out.yout', [0 1 2])");
    // A copy of the file loads as a model named after the copy.
    std::fs::copy(dir.path().join("m.mrsim"), dir.path().join("twin.mrsim")).unwrap();
    run(&mut e, "load_system('twin');");
    holds(&mut e, "isequal(get_param('twin/Gain','Gain'), 'K')");
    // Missing and foreign files.
    let err = error(&mut e, "load_system('nomodel')");
    assert!(err.contains("no model 'nomodel'"), "{err}");
    std::fs::write(
        dir.path().join("old.mrsim"),
        r#"{"version":1,"sample_time":0.001,"steps":10,"nodes":[]}"#,
    )
    .unwrap();
    let err = error(&mut e, "load_system('old')");
    assert!(
        err.contains("saved by the desktop Model editor; open it there"),
        "{err}"
    );
    std::fs::write(dir.path().join("junk.mrsim"), "not json").unwrap();
    let err = error(&mut e, "open_system('junk')");
    assert!(err.contains("not valid JSON"), "{err}");
    let err = error(&mut e, "load_system('model.foo')");
    assert!(err.contains(".mrsim"), "{err}");
}

// Every block of the library has a simulation now (the last ones were From
// Workspace and the root Inport): a model with one of each default block
// that needs no data compiles without "not simulated yet".
#[test]
fn blocksim_inputs_every_library_block_is_simulated() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); simin = [0 0; 1 1];
         add_block('simulink/Sources/From Workspace','m/Src');
         add_block('simulink/Sources/In1','m/In1');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','++');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Src/1','Sum/1'); add_line('m','In1/1','Sum/2');
         add_line('m','Sum/1','Out1/1');
         out = sim('m','StopTime','1','FixedStep','0.5','SaveFormat','Array');",
    );
    holds(&mut e, "isequal(out.yout', [0 0.5 1])");
}

// SimulationInput.setVariable's documented temporary workspace override:
// helper names are ordinary variable names and must not affect restoration.
#[test]
fn blocksim_inputs_simulation_input_shadowed_helper_names_are_restored() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); K = 1; in = Simulink.SimulationInput('m');
         in = in.setVariable('exist',7); in = in.setVariable('K',3);
         in = in.setVariable('clear',8); in = in.setVariable('evalin',9);
         in = in.setVariable('assignin',10); o = sim(in);",
    );
    holds(&mut e, "K == 1 && exist('K','var') == 1");
    for name in ["exist", "clear", "evalin", "assignin"] {
        holds(&mut e, &format!("exist('{name}','var') == 0"));
        assert!(e.array(name).is_none(), "{name} was left in the workspace");
    }
}

// Reference: setVariable's override lasts for one simulation. Restoring
// the original arrays must preserve their values, dimensions and classes,
// including when parameter evaluation fails before simulation starts.
#[test]
fn blocksim_inputs_simulation_input_restores_typed_arrays_after_success_and_error() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); K = int8([-128 0; 7 127]); L = logical([1 0; 0 1]);
         Z = [1+2i; 3-4i]; C = {int8(5), 'saved'};
         in = Simulink.SimulationInput('m'); in = in.setVariable('exist',7);
         in = in.setVariable('K',3); in = in.setVariable('L',4);
         in = in.setVariable('Z',false); in = in.setVariable('C',0);
         o = sim(in);",
    );
    for fail in [false, true] {
        if fail {
            run(&mut e, "bad = in.setModelParameter('StopTime','nosuch');");
            let err = error(&mut e, "sim(bad);");
            assert!(err.contains("'StopTime'"), "{err}");
        }
        holds(
            &mut e,
            "strcmp(class(K),'int8') && isequal(K,int8([-128 0; 7 127]))",
        );
        holds(
            &mut e,
            "strcmp(class(L),'logical') && isequal(L,logical([1 0; 0 1]))",
        );
        holds(&mut e, "isequal(Z,[1+2i; 3-4i])");
        holds(&mut e, "isequal(C,{int8(5), 'saved'})");
        holds(&mut e, "exist('exist','var') == 0");
    }
}

// Reference: setVariable targets the base workspace even when sim is
// called inside a function; the caller's local K is independent of it.
#[test]
fn blocksim_inputs_simulation_input_restores_base_from_function_scope() {
    let mut e = Engine::default();
    clock_gain(&mut e);
    e.execute_script(
        "K = int8(1); [o, local] = run_local();
         function [o, local] = run_local()
             K = 99;
             in = Simulink.SimulationInput('m');
             in = in.setVariable('exist',7); in = in.setVariable('K',3);
             o = sim(in); local = K;
         end",
    )
    .unwrap();
    holds(&mut e, "isequal(o.yout', [0 1.5 3]) && local == 99");
    holds(&mut e, "strcmp(class(K),'int8') && K == 1");
    holds(&mut e, "exist('exist','var') == 0");
}
