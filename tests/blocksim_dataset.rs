//! What `sim` logs as objects: yout, xout and logsout as
//! Simulink.SimulationData.Dataset, and To Workspace 'Timeseries' as a
//! timeseries. Each test builds its model with the model-building API and
//! compares with an analytic solution named in its comment. The shape of the
//! results follows the public reference pages
//! (https://www.mathworks.com/help/simulink/slref/simulink.simulationdata.dataset.html,
//! .../simulink/slref/toworkspace.html, .../matlab/ref/timeseries.html).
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

/// Clock -> Gain 2 -> Out1 in model `m`: y(t) = 2 t.
fn clock_gain_outport(e: &mut Engine) {
    run(
        e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Gain/1'); add_line('m','Gain/1','Out1/1');",
    );
}

// The default SaveFormat is 'Dataset': yout holds one signal element per
// root Outport and its Values are a timeseries over tout. y = 2 t exactly.
#[test]
fn blocksim_dataset_default_sim_gives_yout_as_a_dataset() {
    let mut e = Engine::default();
    clock_gain_outport(&mut e);
    run(&mut e, "out = sim('m','StopTime','2');");
    holds(&mut e, "numel(out.tout) > 2 && out.tout(end) == 2");
    holds(&mut e, "isequal(out.yout{1}.Values.Data, 2*out.tout)");
    holds(&mut e, "isequal(out.yout{1}.Values.Time, out.tout)");
    holds(
        &mut e,
        "isequal(class(out.yout), 'Simulink.SimulationData.Dataset')",
    );
    holds(
        &mut e,
        "isequal(class(out.yout{1}), 'Simulink.SimulationData.Signal')",
    );
    holds(&mut e, "isequal(class(out.yout{1}.Values), 'timeseries')");
    holds(
        &mut e,
        "out.yout.numElements == 1 && isequal(out.yout.Name, 'yout')",
    );
    // An unnamed signal: the element takes the block name.
    holds(
        &mut e,
        "isequal(out.yout{1}.Name, 'Out1') && isequal(out.yout{1}.BlockPath, 'm/Out1')",
    );
    holds(
        &mut e,
        "isequal(out.yout{1}.PortType, 'inport') && out.yout{1}.PortIndex == 1",
    );
    holds(&mut e, "out.yout{end}.Values.Length == numel(out.tout)");
    // The dataset, an element and its values in variables of their own.
    run(&mut e, "y = out.yout; el = y{1}; ts = el.Values;");
    holds(
        &mut e,
        "isequal(ts.Data, 2*out.tout) && isa(y, 'Simulink.SimulationData.Dataset')",
    );
    holds(
        &mut e,
        "isa(el, 'Simulink.SimulationData.Signal') && ~isa(el, 'handle')",
    );
    holds(
        &mut e,
        "isequal(properties(el), {'Name';'BlockPath';'PortType';'PortIndex';'Values'})",
    );
    // The output shows the classes of what it holds.
    let shown = printed(&mut e, "out");
    assert!(
        shown.contains("yout: [1x1 Simulink.SimulationData.Dataset]"),
        "{shown}"
    );
    // Value semantics: renaming a copy of the values leaves the output alone.
    run(&mut e, "ts.Name = 'renamed';");
    holds(
        &mut e,
        "isequal(out.yout{1}.Values.Name, 'Out1') && isequal(ts.Name, 'renamed')",
    );
    // The results are read-only.
    let err = error(&mut e, "y.Name = 'other';");
    assert!(err.contains("read-only property 'Name'"), "{err}");
    // Two runs of one model log equal datasets; a changed run does not.
    run(
        &mut e,
        "again = sim('m','StopTime','2'); shorter = sim('m','StopTime','1');",
    );
    holds(
        &mut e,
        "isequal(again.yout, out.yout) && isequal(y, out.yout)",
    );
    holds(
        &mut e,
        "~isequal(shorter.yout, out.yout) && isequal(again.yout{1}, el)",
    );
    // Methods of other classes are not theirs.
    for object in ["out", "y", "el", "ts"] {
        let err = error(&mut e, &format!("parse({object})"));
        assert!(err.contains("Undefined function 'parse'"), "{err}");
    }
    // The other formats still give arrays and structures.
    run(&mut e, "a = sim('m','StopTime','2','SaveFormat','Array');");
    holds(&mut e, "isequal(a.yout, 2*a.tout)");
}

// The objects a run logged stay alive through the object sweeps that many
// later objects trigger (they are reachable only through `out`).
#[test]
fn blocksim_dataset_results_survive_object_collection() {
    let mut e = Engine::default();
    clock_gain_outport(&mut e);
    run(
        &mut e,
        "out = sim('m','StopTime','1'); n = numel(out.tout);",
    );
    run(&mut e, "for k = 1:3000, tmp = timeseries(k); end");
    run(&mut e, "clear tmp; later = timeseries(1);");
    holds(
        &mut e,
        "isequal(out.yout{1}.Values.Data, 2*out.tout) && numel(out.tout) == n",
    );
    holds(&mut e, "isequal(class(out.yout{1}.Values), 'timeseries')");
}

// Two root Outports: elements in port order (not block-name order), named
// after the signal when it has a name; getElement by index and by name.
#[test]
fn blocksim_dataset_elements_follow_port_order_and_are_found_by_name() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','2');
         add_block('simulink/Sinks/Out1','m/B');
         add_block('simulink/Sinks/Out1','m/A');
         add_line('m','Clock/1','B/1'); add_line('m','Clock/1','Gain/1');
         h = add_line('m','Gain/1','A/1');
         ph = get_param('m/Gain','PortHandles');
         set_param(ph.Outport(1),'Name','doubled');
         set_param('m','StopTime','1','FixedStep','0.25');
         out = sim('m');",
    );
    holds(&mut e, "isequal(out.tout', 0:0.25:1)");
    holds(
        &mut e,
        "out.yout.numElements == 2 && numElements(out.yout) == 2",
    );
    holds(
        &mut e,
        "isequal(out.yout.getElementNames, {'B'; 'doubled'})",
    );
    holds(
        &mut e,
        "isequal(out.yout{1}.BlockPath, 'm/B') && isequal(out.yout{2}.BlockPath, 'm/A')",
    );
    holds(&mut e, "isequal(out.yout{1}.Values.Data, out.tout)");
    holds(
        &mut e,
        "isequal(out.yout.getElement('doubled').Values.Data, 2*out.tout)",
    );
    holds(&mut e, "isequal(out.yout.getElement(2).Name, 'doubled')");
    run(
        &mut e,
        "byname = getElement(out.yout, 'B'); byindex = get(out.yout, 1); viaget = out.yout.get('doubled');",
    );
    holds(
        &mut e,
        "isequal(byname.BlockPath, 'm/B') && isequal(byindex.Name, 'B')",
    );
    holds(
        &mut e,
        "isequal(viaget.Values.Name, 'doubled') && isequal(viaget.BlockPath, 'm/A')",
    );
    // The signal name is the name of the line too.
    holds(
        &mut e,
        "isequal(get_param(h, 'Name'), 'doubled') && isequal(get_param(ph.Outport(1), 'Name'), 'doubled')",
    );
    // find returns a dataset of the matching elements.
    run(
        &mut e,
        "f = out.yout.find('Name','doubled'); g = find(out.yout,'BlockPath','m/B'); none = find(out.yout,'Name','zz');",
    );
    holds(
        &mut e,
        "f.numElements == 1 && isequal(f{1}.BlockPath, 'm/A')",
    );
    holds(
        &mut e,
        "g.numElements == 1 && isequal(g{1}.Name, 'B') && none.numElements == 0",
    );
    // disp lists the elements.
    let shown = printed(&mut e, "disp(out.yout)");
    assert!(
        shown.contains("Simulink.SimulationData.Dataset 'yout' with 2 elements"),
        "{shown}"
    );
    assert!(shown.contains("    1    B          m/B"), "{shown}");
    assert!(shown.contains("    2    doubled    m/A"), "{shown}");
    let shown = printed(&mut e, "disp(out.yout{2})");
    assert!(
        shown.contains("Simulink.SimulationData.Signal with properties:"),
        "{shown}"
    );
    assert!(shown.contains("    BlockPath: 'm/A'"), "{shown}");
    assert!(shown.contains("       Values: [1x1 timeseries]"), "{shown}");
    // What cannot be found says what there is.
    let err = error(&mut e, "out.yout.getElement('nope')");
    assert!(
        err.contains("no element named 'nope'") && err.contains("'B', 'doubled'"),
        "{err}"
    );
    for index in ["3", "0", "1.5"] {
        let err = error(&mut e, &format!("out.yout{{{index}}}"));
        assert!(err.contains("whole number from 1 to 2"), "{err}");
    }
    let err = error(&mut e, "out.yout.find('PortIndex', '1')");
    assert!(err.contains("'Name' or 'BlockPath'"), "{err}");
    let err = error(&mut e, "out.yout.Values");
    assert!(
        err.contains("'Values'") && err.contains("getElement"),
        "{err}"
    );
    // Two elements of one name come back as a dataset.
    run(
        &mut e,
        "set_param(ph.Outport(1),'Name','B'); twins = sim('m'); both = twins.yout.getElement('B');",
    );
    holds(
        &mut e,
        "isa(both, 'Simulink.SimulationData.Dataset') && both.numElements == 2",
    );
}

// DataLogging 'on' on the source port of a line: the signal is in logsout
// with the path of its block. Gain output: 2 t.
#[test]
fn blocksim_dataset_logsout_holds_the_logged_signals() {
    let mut e = Engine::default();
    clock_gain_outport(&mut e);
    run(
        &mut e,
        "ph = get_param('m/Gain','PortHandles');
         set_param('m','StopTime','1','FixedStep','0.25');
         plain = sim('m');",
    );
    // Nothing is logged until a port asks for it.
    holds(
        &mut e,
        "isequal(get_param(ph.Outport(1),'DataLogging'), 'off')",
    );
    holds(&mut e, "~any(strcmp(plain.who, 'logsout'))");
    run(
        &mut e,
        "set_param(ph.Outport(1),'DataLogging','on'); out = sim('m');",
    );
    holds(
        &mut e,
        "isequal(get_param(ph.Outport(1),'DataLogging'), 'on')",
    );
    holds(
        &mut e,
        "isa(out.logsout, 'Simulink.SimulationData.Dataset') && out.logsout.numElements == 1",
    );
    holds(&mut e, "isequal(out.logsout.Name, 'logsout')");
    run(&mut e, "el = out.logsout{1};");
    holds(
        &mut e,
        "isequal(el.BlockPath, 'm/Gain') && el.PortIndex == 1 && isequal(el.PortType, 'outport')",
    );
    holds(
        &mut e,
        "isempty(el.Name) && isequal(el.Values.Data, 2*out.tout) && isequal(el.Values.Time, out.tout)",
    );
    // A named signal is found by its name; the model names the dataset.
    run(
        &mut e,
        "set_param(ph.Outport(1),'Name','twice'); named = sim('m','SignalLoggingName','sigs');",
    );
    holds(
        &mut e,
        "isequal(named.sigs.getElement('twice').Values.Data, 2*named.tout)",
    );
    holds(
        &mut e,
        "isequal(named.sigs.Name, 'sigs') && ~any(strcmp(named.who, 'logsout'))",
    );
    // The model switch turns all logging off; so does the port.
    run(&mut e, "off = sim('m','SignalLogging','off');");
    holds(&mut e, "~any(strcmp(off.who, 'logsout'))");
    run(
        &mut e,
        "set_param(ph.Outport(1),'DataLogging','off'); off = sim('m');",
    );
    holds(&mut e, "~any(strcmp(off.who, 'logsout'))");
    // A variable-step run with states logs at every row of tout:
    // x' = 1, x(0) = 0 gives x = t (ode45 is exact for a constant slope).
    run(
        &mut e,
        "new_system('v');
         add_block('simulink/Sources/Constant','v/One');
         add_block('simulink/Continuous/Integrator','v/X');
         add_block('simulink/Sinks/Terminator','v/T');
         add_line('v','One/1','X/1'); add_line('v','X/1','T/1');
         pv = get_param('v/X','PortHandles');
         set_param(pv.Outport(1),'DataLogging','on');
         vo = sim('v','StopTime','2');",
    );
    holds(
        &mut e,
        "isequal(vo.logsout{1}.BlockPath, 'v/X') && vo.logsout{1}.Values.Length == numel(vo.tout)",
    );
    holds(
        &mut e,
        "max(abs(vo.logsout{1}.Values.Data - vo.tout)) <= 1e-12",
    );
    // Only output ports carry a signal; the values are 'on' and 'off'.
    let err = error(&mut e, "set_param(pv.Inport(1),'DataLogging','on')");
    assert!(err.contains("input port 1 of 'v/X'"), "{err}");
    let err = error(&mut e, "set_param(pv.Outport(1),'DataLogging','yes')");
    assert!(err.contains("'DataLogging' must be 'on' or 'off'"), "{err}");
    let err = error(&mut e, "sim('v','SignalLogging','maybe')");
    assert!(
        err.contains("'SignalLogging'") && err.contains("'on' or 'off'"),
        "{err}"
    );
}

// SaveState 'on': xout has one state element per block with continuous
// states. One -> X1 -> X2 from zero: x1 = t, x2 = t^2/2 (both solvers
// integrate these polynomials exactly, to rounding).
#[test]
fn blocksim_dataset_xout_holds_the_states_of_each_integrator() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/One');
         add_block('simulink/Continuous/Integrator','m/X1');
         add_block('simulink/Continuous/Integrator','m/X2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','One/1','X1/1'); add_line('m','X1/1','X2/1'); add_line('m','X2/1','Out1/1');",
    );
    for options in [
        "'StopTime','2'",
        "'Solver','ode4','FixedStep','0.1','StopTime','1'",
    ] {
        run(
            &mut e,
            &format!("out = sim('m','SaveState','on',{options});"),
        );
        holds(
            &mut e,
            "isa(out.xout, 'Simulink.SimulationData.Dataset') && out.xout.numElements == 2",
        );
        holds(
            &mut e,
            "isequal(class(out.xout{1}), 'Simulink.SimulationData.State')",
        );
        holds(
            &mut e,
            "isequal(out.xout{1}.BlockPath, 'm/X1') && isequal(out.xout{2}.BlockPath, 'm/X2')",
        );
        holds(
            &mut e,
            "isequal(out.xout{1}.Label, 'CSTATE') && isequal(out.xout.Name, 'xout')",
        );
        holds(
            &mut e,
            "isequal(out.xout{1}.Values.Time, out.tout) && isequal(out.xout{2}.Values.Time, out.tout)",
        );
        holds(
            &mut e,
            "max(abs(out.xout{1}.Values.Data - out.tout)) <= 1e-12",
        );
        holds(
            &mut e,
            "max(abs(out.xout{2}.Values.Data - out.tout.^2/2)) <= 1e-12",
        );
        // The output is the second state.
        holds(
            &mut e,
            "isequal(out.yout{1}.Values.Data, out.xout{2}.Values.Data)",
        );
    }
    // Off by default; the model names the variable.
    run(
        &mut e,
        "plain = sim('m','StopTime','1'); named = sim('m','SaveState','on','StateSaveName','states','StopTime','1');",
    );
    holds(
        &mut e,
        "~any(strcmp(plain.who, 'xout')) && named.states.numElements == 2",
    );
    // A block with two states has two columns: x' = [1 2] gives [t 2t].
    run(
        &mut e,
        "set_param('m/One','Value','[1 2]'); delete_line('m','X1/1','X2/1'); delete_block('m/X2');
         add_line('m','X1/1','Out1/1');
         wide = sim('m','SaveState','on','StopTime','1');",
    );
    holds(
        &mut e,
        "wide.xout.numElements == 1 && isequal(size(wide.xout{1}.Values.Data), [numel(wide.tout) 2])",
    );
    holds(
        &mut e,
        "max(max(abs(wide.xout{1}.Values.Data - wide.tout*[1 2]))) <= 1e-12",
    );
    // The states are saved as a dataset only.
    let err = error(&mut e, "sim('m','SaveState','on','SaveFormat','Array')");
    assert!(
        err.contains("SaveState 'on'") && err.contains("'Dataset'"),
        "{err}"
    );
}

// To Workspace saves a timeseries by default, named by VariableName; its
// samples are the block's own sample hits.
#[test]
fn blocksim_dataset_to_workspace_default_is_a_timeseries() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','3');
         add_block('simulink/Sinks/To Workspace','m/Log');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Gain/1'); add_line('m','Gain/1','Log/1'); add_line('m','Gain/1','Out1/1');
         set_param('m','StopTime','1','FixedStep','0.25');
         out = sim('m','SaveFormat','Array');",
    );
    holds(
        &mut e,
        "isequal(get_param('m/Log','SaveFormat'), 'Timeseries')",
    );
    holds(
        &mut e,
        "isa(out.simout, 'timeseries') && isequal(class(out.simout), 'timeseries')",
    );
    // y = 3 t, as the Outport saved it.
    holds(
        &mut e,
        "isequal(out.simout.Data, out.yout) && isequal(out.simout.Data', 3*(0:0.25:1))",
    );
    holds(
        &mut e,
        "isequal(out.simout.Time, out.tout) && out.simout.Length == 5",
    );
    holds(
        &mut e,
        "out.simout.TimeInfo.Start == 0 && out.simout.TimeInfo.End == 1 && out.simout.TimeInfo.Increment == 0.25",
    );
    let shown = printed(&mut e, "out");
    assert!(shown.contains("simout: [1x1 timeseries]"), "{shown}");
    // Decimation keeps every second hit; the variable takes the block's name.
    run(
        &mut e,
        "set_param('m/Log','Decimation','2','VariableName','half'); out = sim('m');",
    );
    holds(
        &mut e,
        "isequal(out.half.Time', [0 0.5 1]) && isequal(out.half.Data', [0 1.5 3])",
    );
    // A matrix signal has its samples along the third dimension.
    run(
        &mut e,
        "new_system('k');
         add_block('simulink/Sources/Constant','k/C','Value','[1 2;3 4]');
         add_block('simulink/Sinks/To Workspace','k/Log');
         add_line('k','C/1','Log/1');
         ko = sim('k','StopTime','1','FixedStep','0.5');",
    );
    holds(
        &mut e,
        "isequal(size(ko.simout.Data), [2 2 3]) && ~ko.simout.IsTimeFirst",
    );
    holds(
        &mut e,
        "isequal(ko.simout.Data(:,:,3), [1 2;3 4]) && ko.simout.Length == 3",
    );
}

// ReturnWorkspaceOutputs 'off': the dataset and the timeseries are assigned
// in the workspace instead.
#[test]
fn blocksim_dataset_workspace_outputs_are_objects_too() {
    let mut e = Engine::default();
    clock_gain_outport(&mut e);
    run(
        &mut e,
        "add_block('simulink/Sinks/To Workspace','m/Log'); add_line('m','Gain/1','Log/1');
         set_param('m','StopTime','1','FixedStep','0.5');
         sim('m','ReturnWorkspaceOutputs','off');",
    );
    holds(
        &mut e,
        "isa(yout, 'Simulink.SimulationData.Dataset') && yout.numElements == 1",
    );
    holds(
        &mut e,
        "isequal(yout{1}.Values.Data, 2*tout) && isequal(tout', [0 0.5 1])",
    );
    holds(
        &mut e,
        "isa(simout, 'timeseries') && isequal(simout.Data, 2*tout)",
    );
    run(&mut e, "el = yout{1}; names = yout.getElementNames;");
    holds(
        &mut e,
        "isequal(el.BlockPath, 'm/Out1') && isequal(names, {'Out1'})",
    );
    holds(
        &mut e,
        "isequal(class(yout{end}), 'Simulink.SimulationData.Signal')",
    );
}

// plot(ts): one line of the data against the time, with the time axis and
// the title labelled.
#[test]
fn blocksim_dataset_plot_of_a_timeseries_draws_one_line() {
    let mut e = Engine::default();
    clock_gain_outport(&mut e);
    run(
        &mut e,
        "add_block('simulink/Sinks/To Workspace','m/Log'); add_line('m','Gain/1','Log/1');
         set_param('m','StopTime','1','FixedStep','0.25');
         out = sim('m');
         figure; plot(out.simout); kids = get(gca,'Children');",
    );
    holds(&mut e, "numel(kids) == 1");
    holds(
        &mut e,
        "isequal(get(kids,'XData'), out.tout') && isequal(get(kids,'YData'), 2*out.tout')",
    );
    holds(
        &mut e,
        "isequal(get(get(gca,'XLabel'),'String'), 'Time (seconds)')",
    );
    holds(
        &mut e,
        "isequal(get(get(gca,'Title'),'String'), 'Time Series Plot:')",
    );
    // The values of a dataset element: the title carries their name.
    run(&mut e, "figure; h = plot(out.yout{1}.Values, 'r--');");
    holds(&mut e, "numel(get(gca,'Children')) == 1 && numel(h) == 1");
    holds(
        &mut e,
        "isequal(get(get(gca,'Title'),'String'), 'Time Series Plot:Out1')",
    );
    // A two-element signal draws two lines.
    run(&mut e, "figure; plot(timeseries([1 2;3 4;5 6], [0 1 2]));");
    holds(&mut e, "numel(get(gca,'Children')) == 2");
    run(&mut e, "close all");
}
