//! Model-building API of block simulation (new_system, add_block, add_line,
//! set_param, get_param, find_system, gcs, gcb, bdroot, close_system,
//! bdclose), run as scripts through the engine. Expected behaviour and
//! defaults come from the public MathWorks reference pages named in comments.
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
        other => panic!("{condition} is false ({other:?})"),
    }
}

/// Constant -> Gain -> Sum(1), Step -> Sum(2), Sum -> Out1, with both forms
/// of add_line.
fn build(e: &mut Engine) {
    run(
        e,
        "new_system('m');
         add_block('simulink/Sources/Constant','m/Constant');
         add_block('simulink/Math Operations/Gain','m/Gain');
         add_block('simulink/Sources/Step','m/Step');
         s = add_block('simulink/Commonly Used Blocks/Sum','m/Sum');
         add_block('simulink/Sinks/Out1','m/Out1');
         l1 = add_line('m','Constant/1','Gain/1');
         l2 = add_line('m','Gain/1','Sum/1','autorouting','on');
         ph = get_param('m/Step','PortHandles'); sh = get_param(s,'PortHandles');
         l3 = add_line('m', ph.Outport(1), sh.Inport(2));
         add_line('m','Sum/1','Out1/1');",
    );
}

#[test]
fn blocksim_api_builds_a_model_with_both_add_line_forms() {
    let mut e = Engine::default();
    build(&mut e);
    holds(
        &mut e,
        "isequal(find_system('m'), {'m';'m/Constant';'m/Gain';'m/Step';'m/Sum';'m/Out1'})",
    );
    holds(
        &mut e,
        "isequal(find_system('m','BlockType','Sum'), {'m/Sum'})",
    );
    holds(&mut e, "isequal(find_system('m','SearchDepth',0), {'m'})");
    holds(&mut e, "numel(find_system('m','Type','block')) == 5");
    holds(
        &mut e,
        "isequal(find_system('m','Name','Gain'), {'m/Gain'})",
    );
    holds(
        &mut e,
        "isequal(find_system('BlockType','Step'), {'m/Step'})",
    );
    holds(
        &mut e,
        "isequal(find_system('m','RegExp','on','Name','^S'), {'m/Step';'m/Sum'})",
    );
    holds(
        &mut e,
        "numel(find_system('m','FindAll','on','Type','line')) == 4",
    );
    holds(&mut e, "isequal(get_param('m/Gain','Gain'), '1')");
    holds(&mut e, "isequal(get_param('m/Sum','Inputs'), '|++')");
    holds(
        &mut e,
        "isequal(size(sh.Inport), [1 2]) && isequal(size(sh.Outport), [1 1])",
    );
    holds(&mut e, "isempty(sh.Enable) && isempty(sh.State)");
    holds(
        &mut e,
        "isequal(get_param('m/Sum','Ports'), [2 1 0 0 0 0 0 0 0])",
    );
    holds(&mut e, "isequal(get_param('m/Out1','Port'), '1')");
    // PortConnectivity: inputs then outputs, SrcPort counted from 0.
    run(&mut e, "pc = get_param('m/Sum','PortConnectivity');");
    holds(&mut e, "numel(pc) == 3");
    holds(
        &mut e,
        "pc(2).SrcBlock == get_param('m/Step','Handle') && pc(2).SrcPort == 0",
    );
    holds(
        &mut e,
        "pc(3).DstBlock == get_param('m/Out1','Handle') && pc(3).DstPort == 0",
    );
    holds(
        &mut e,
        "isequal(get_param({'m/Gain';'m/Sum'},'BlockType'), {'Gain';'Sum'})",
    );
    holds(&mut e, "isequal(get_param('m/Gain','Parent'), 'm')");
    holds(&mut e, "isequal(get_param(s,'Name'), 'Sum')");
    holds(
        &mut e,
        "isequal(get_param(l3,'SrcBlockHandle'), get_param('m/Step','Handle'))",
    );
    holds(&mut e, "isequal(get_param('m','Type'), 'block_diagram')");
    holds(
        &mut e,
        "isequal(get_param('m','Blocks'), {'Constant';'Gain';'Step';'Sum';'Out1'})",
    );
    holds(
        &mut e,
        "isfield(get_param('m/Gain','DialogParameters'), 'Multiplication')",
    );
    holds(
        &mut e,
        "isfield(get_param('m/Gain','ObjectParameters'), 'PortHandles')",
    );
    // Handles are unique doubles.
    holds(
        &mut e,
        "numel(unique([l1 l2 l3 s get_param('m','Handle') sh.Inport sh.Outport])) == 8",
    );
}

#[test]
fn blocksim_api_sum_inputs_add_and_remove_ports() {
    let mut e = Engine::default();
    build(&mut e);
    run(
        &mut e,
        "set_param('m/Sum','Inputs','|+++'); p = get_param('m/Sum','PortHandles');",
    );
    holds(&mut e, "numel(p.Inport) == 3");
    // Existing ports keep their handles and lines.
    holds(&mut e, "isequal(p.Inport(1:2), sh.Inport)");
    holds(
        &mut e,
        "numel(find_system('m','FindAll','on','Type','line')) == 4",
    );
    run(
        &mut e,
        "set_param('m/Sum','Inputs','|+'); p = get_param('m/Sum','PortHandles');",
    );
    holds(&mut e, "numel(p.Inport) == 1");
    holds(
        &mut e,
        "numel(find_system('m','FindAll','on','Type','line')) == 3",
    );
    run(&mut e, "pc = get_param('m/Step','PortConnectivity');");
    holds(&mut e, "isempty(pc.DstBlock)");
    // A bad sign list leaves the block unchanged.
    let msg = error(&mut e, "set_param('m/Sum','Inputs','+x')");
    assert!(msg.contains("'m/Sum'") && msg.contains("+x"), "{msg}");
    holds(&mut e, "isequal(get_param('m/Sum','Inputs'), '|+')");
    // Integrator options add the reset input and the state port.
    run(
        &mut e,
        "add_block('simulink/Continuous/Integrator','m/Int');
         set_param('m/Int','ExternalReset','rising','ShowStatePort','on');
         q = get_param('m/Int','PortHandles');",
    );
    holds(
        &mut e,
        "numel(q.Inport) == 2 && numel(q.State) == 1 && numel(q.Outport) == 1",
    );
    run(
        &mut e,
        "add_block('simulink/Sinks/Out1','m/Out2'); add_line('m','Int/State','Out2/1');",
    );
    run(&mut e, "pc = get_param('m/Int','PortConnectivity');");
    holds(&mut e, "numel(pc) == 4 && isequal(pc(4).Type, 'state')");
}

#[test]
fn blocksim_api_fan_out_branches_and_delete_line() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('f');
         add_block('simulink/Sources/Constant','f/c');
         add_block('simulink/Sinks/Terminator','f/t1');
         add_block('simulink/Sinks/Terminator','f/t2');
         a = add_line('f','c/1','t1/1');
         b = add_line('f','c/1','t2/1');",
    );
    holds(&mut e, "a == b");
    holds(
        &mut e,
        "numel(find_system('f','FindAll','on','Type','line')) == 1",
    );
    holds(&mut e, "numel(get_param(a,'DstBlockHandle')) == 2");
    run(&mut e, "delete_line('f','c/1','t1/1');");
    holds(
        &mut e,
        "isequal(get_param(a,'DstBlockHandle'), get_param('f/t2','Handle'))",
    );
    run(&mut e, "delete_line(a);");
    holds(
        &mut e,
        "isempty(find_system('f','FindAll','on','Type','line'))",
    );
    let msg = error(&mut e, "delete_line('f','c/1','t1/1')");
    assert!(msg.contains("'f/c'") && msg.contains("'f/t1'"), "{msg}");
}

#[test]
fn blocksim_api_add_block_options_and_copies() {
    let mut e = Engine::default();
    build(&mut e);
    run(
        &mut e,
        "set_param('m/Gain','Gain','K*2');
         h = add_block('simulink/Math Operations/Gain','m/Gain','MakeNameUnique','on','Position',[10 20 40 50]);
         c = add_block('m/Gain','m/Copy');
         n = add_block('built-in/Gain','m/Builtin');",
    );
    holds(&mut e, "isequal(get_param(h,'Name'), 'Gain1')");
    holds(&mut e, "isequal(get_param(h,'Position'), [10 20 40 50])");
    // The copy keeps the source's (unevaluated) dialog text.
    holds(
        &mut e,
        "isequal(get_param(c,'Gain'), 'K*2') && ischar(get_param(c,'Gain'))",
    );
    // '//' is a literal slash in a block name; find_system escapes it again.
    run(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/x//y');",
    );
    holds(&mut e, "isequal(get_param('m/x//y','Name'), 'x/y')");
    holds(&mut e, "isequal(find_system('m','Name','x/y'), {'m/x//y'})");
    run(&mut e, "set_param('m/Gain','Gain',\"7\");");
    holds(&mut e, "isequal(get_param('m/Gain','Gain'), '7')");
    run(&mut e, "set_param('m/Gain','Name','G');");
    holds(
        &mut e,
        "isequal(get_param(get_param('m/G','Handle'),'Name'), 'G')",
    );
    run(&mut e, "delete_block('m/G');");
    holds(&mut e, "isempty(find_system('m','Name','G'))");
    holds(
        &mut e,
        "numel(find_system('m','FindAll','on','Type','line')) == 2",
    );
}

#[test]
fn blocksim_api_errors_name_the_object() {
    let mut e = Engine::default();
    build(&mut e);
    let msg = error(&mut e, "new_system('m')");
    assert!(
        msg.contains("'m'") && msg.contains("already loaded"),
        "{msg}"
    );
    let msg = error(&mut e, "add_block('simulink/Math Operations/Nope','m/X')");
    assert!(msg.contains("'simulink/Math Operations/Nope'"), "{msg}");
    let msg = error(&mut e, "set_param('m/Gain','Foo','1')");
    assert!(msg.contains("'m/Gain'") && msg.contains("'Foo'"), "{msg}");
    let msg = error(&mut e, "get_param('m/Gain','Foo')");
    assert!(msg.contains("'m/Gain'") && msg.contains("'Foo'"), "{msg}");
    let msg = error(&mut e, "set_param('m','Bogus','1')");
    assert!(msg.contains("'m'") && msg.contains("'Bogus'"), "{msg}");
    let msg = error(&mut e, "add_line('m','Constant/1','Gain/1')");
    assert!(
        msg.contains("input port 1 of 'm/Gain'") && msg.contains("already connected"),
        "{msg}"
    );
    let msg = error(&mut e, "add_line('m','Constant/1','Sum/3')");
    assert!(
        msg.contains("'m/Sum'") && msg.contains("input port 3"),
        "{msg}"
    );
    let msg = error(&mut e, "get_param('m/Nope','Name')");
    assert!(msg.contains("'m/Nope'"), "{msg}");
    let msg = error(&mut e, "get_param('nomodel','Name')");
    assert!(msg.contains("'nomodel'"), "{msg}");
    let msg = error(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/Gain')",
    );
    assert!(msg.contains("'Gain'") && msg.contains("'m'"), "{msg}");
    let msg = error(&mut e, "set_param('m/Gain','Gain',2)");
    assert!(msg.contains("'m/Gain'") && msg.contains("'Gain'"), "{msg}");
    let msg = error(&mut e, "set_param('m/Gain','BlockType','Sum')");
    assert!(
        msg.contains("read-only") && msg.contains("'m/Gain'"),
        "{msg}"
    );
    let msg = error(&mut e, "add_block('built-in/Gain','m/a/b')");
    assert!(msg.contains("'m/a'"), "{msg}");
    // A failing parameter in add_block leaves no block behind.
    error(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/G9','Foo','1')",
    );
    holds(&mut e, "isempty(find_system('m','Name','G9'))");
}

#[test]
fn blocksim_api_current_system_block_and_root() {
    let mut e = Engine::default();
    holds(&mut e, "isempty(gcs) && isempty(gcb) && isempty(bdroot)");
    holds(
        &mut e,
        "isequal(size(find_system), [0 1]) && iscell(find_system)",
    );
    build(&mut e);
    holds(&mut e, "isequal(gcs, 'm')");
    holds(&mut e, "isequal(gcb, 'm/Out1')");
    run(&mut e, "set_param('m/Gain','Gain','5');");
    holds(
        &mut e,
        "isequal(gcb, 'm/Gain') && isequal(gcb('m'), 'm/Gain')",
    );
    holds(
        &mut e,
        "isequal(bdroot('m/Gain'), 'm') && isequal(bdroot, 'm')",
    );
    holds(
        &mut e,
        "bdroot(get_param('m/Gain','Handle')) == get_param('m','Handle')",
    );
    run(&mut e, "new_system('m2');");
    holds(&mut e, "isequal(gcs, 'm2') && isequal(gcb('m2'), '')");
    holds(
        &mut e,
        "isequal(find_system, {'m';'m/Constant';'m/Gain';'m/Step';'m/Sum';'m/Out1';'m2'})",
    );
    // Statement calls give no ans.
    run(
        &mut e,
        "clear ans; new_system('m3'); add_block('simulink/Sources/Clock','m3/t');",
    );
    holds(&mut e, "exist('ans','var') == 0");
}

#[test]
fn blocksim_api_close_system_dirty_and_bdclose() {
    let mut e = Engine::default();
    build(&mut e);
    holds(&mut e, "isequal(get_param('m','Dirty'), 'on')");
    let msg = error(&mut e, "close_system('m')");
    assert!(msg.contains("'m'") && msg.contains("unsaved"), "{msg}");
    run(&mut e, "close_system('m', 0);");
    holds(
        &mut e,
        "isempty(find_system) && isempty(gcs) && isempty(gcb)",
    );
    // A model without changes closes without the flag.
    run(&mut e, "new_system('c'); close_system('c');");
    holds(&mut e, "isempty(find_system)");
    run(
        &mut e,
        "new_system('a'); add_block('simulink/Sources/Ground','a/g'); new_system('b');
         set_param('a','Dirty','off'); close_system('a');",
    );
    holds(&mut e, "isequal(find_system, {'b'})");
    run(&mut e, "new_system('d'); bdclose('all');");
    holds(&mut e, "isempty(find_system) && isempty(gcs)");
    // The name is free again, with a new handle.
    run(
        &mut e,
        "h1 = new_system('a'); bdclose('a'); h2 = new_system('a');",
    );
    holds(&mut e, "h1 ~= h2");
    run(&mut e, "bdclose;");
    holds(&mut e, "isempty(find_system)");
}

#[test]
fn blocksim_api_model_configuration_defaults() {
    let mut e = Engine::default();
    run(&mut e, "new_system('m');");
    // Configuration defaults of the design (docs: "Model Configuration
    // Parameters: Solver", "Data Import/Export").
    holds(&mut e, "isequal(get_param('m','StartTime'), '0.0')");
    holds(&mut e, "isequal(get_param('m','StopTime'), '10.0')");
    holds(&mut e, "isequal(get_param('m','Solver'), 'auto')");
    holds(&mut e, "isequal(get_param('m','RelTol'), '1e-3')");
    holds(&mut e, "isequal(get_param('m','SaveFormat'), 'Dataset')");
    holds(&mut e, "isequal(get_param('m','Dirty'), 'off')");
    run(&mut e, "set_param('m','stoptime','5','Solver','ode45');");
    holds(
        &mut e,
        "isequal(get_param('m','StopTime'), '5') && isequal(get_param('m','solver'), 'ode45')",
    );
    holds(&mut e, "isequal(get_param('m','Dirty'), 'on')");
}

#[test]
fn blocksim_api_block_defaults_match_their_reference_pages() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Math Operations/Gain','m/Gain');
         add_block('simulink/Continuous/Integrator','m/Integrator');
         add_block('simulink/Discontinuities/Saturation','m/Saturation');
         add_block('simulink/Sources/Step','m/Step');
         add_block('simulink/Continuous/Transfer Fcn','m/TF');
         add_block('simulink/Sources/Pulse Generator','m/Pulse');
         add_block('simulink/Signal Routing/Switch','m/Switch');
         add_block('simulink/Math Operations/Product','m/Product');",
    );
    // "Gain - Multiply input by constant": Gain 1, Multiplication Element-wise(K.*u).
    holds(&mut e, "isequal(get_param('m/Gain','Gain'), '1')");
    holds(
        &mut e,
        "isequal(get_param('m/Gain','Multiplication'), 'Element-wise(K.*u)')",
    );
    // "Integrator - Integrate signal": initial condition 0, no external reset,
    // internal initial condition source.
    holds(
        &mut e,
        "isequal(get_param('m/Integrator','InitialCondition'), '0')",
    );
    holds(
        &mut e,
        "isequal(get_param('m/Integrator','ExternalReset'), 'none')",
    );
    holds(
        &mut e,
        "isequal(get_param('m/Integrator','InitialConditionSource'), 'internal')",
    );
    // "Saturation - Limit input signal to the upper and lower saturation values":
    // upper limit 0.5, lower limit -0.5.
    holds(
        &mut e,
        "isequal(get_param('m/Saturation','UpperLimit'), '0.5')",
    );
    holds(
        &mut e,
        "isequal(get_param('m/Saturation','LowerLimit'), '-0.5')",
    );
    // "Step - Generate step function": step time 1, initial value 0, final value 1.
    holds(&mut e, "isequal(get_param('m/Step','Time'), '1')");
    holds(&mut e, "isequal(get_param('m/Step','Before'), '0')");
    holds(&mut e, "isequal(get_param('m/Step','After'), '1')");
    // "Transfer Fcn - Model linear system by transfer function": numerator [1],
    // denominator [1 1].
    holds(&mut e, "isequal(get_param('m/TF','Numerator'), '[1]')");
    holds(&mut e, "isequal(get_param('m/TF','Denominator'), '[1 1]')");
    // "Pulse Generator - Generate square wave pulses at regular intervals":
    // amplitude 1, period 10, pulse width 5 (% of period), phase delay 0.
    holds(&mut e, "isequal(get_param('m/Pulse','Period'), '10')");
    holds(&mut e, "isequal(get_param('m/Pulse','PulseWidth'), '5')");
    // "Switch - Switch output between first and third input based on value of
    // second input": three inputs, criteria u2 >= Threshold, threshold 0.
    holds(
        &mut e,
        "isequal(get_param('m/Switch','Criteria'), 'u2 >= Threshold')",
    );
    run(
        &mut e,
        "p = get_param('m/Switch','PortHandles'); q = get_param('m/Product','PortHandles');",
    );
    holds(&mut e, "numel(p.Inport) == 3");
    // "Product - Multiply and divide scalars and nonscalars": Inputs 2.
    holds(
        &mut e,
        "isequal(get_param('m/Product','Inputs'), '2') && numel(q.Inport) == 2",
    );
    run(
        &mut e,
        "set_param('m/Product','Inputs','*/*'); q = get_param('m/Product','PortHandles');",
    );
    holds(&mut e, "numel(q.Inport) == 3");
}

fn model_workspace_gain(e: &mut Engine) {
    run(
        e,
        "new_system('m');
        add_block('simulink/Sources/Constant','m/C','Value','2');
        add_block('simulink/Math Operations/Gain','m/G','Gain','K');
        add_block('simulink/Sinks/Out1','m/Y');
        add_line('m','C/1','G/1'); add_line('m','G/1','Y/1');
        set_param('m','StopTime','0.1','SaveFormat','Array');
        w = get_param('m','ModelWorkspace');",
    );
}

#[test]
fn blocksim_api_model_workspace_shadow_order() {
    // Public Simulink.ModelWorkspace / SimulationInput.setVariable pages;
    // analytic constant -> gain output y = 2*K.
    let mut e = Engine::default();
    model_workspace_gain(&mut e);
    run(
        &mut e,
        "K=3; a=sim('m'); assignin(w,'K',5); b=sim('m');
        si=Simulink.SimulationInput('m'); si=setVariable(si,'K',7); c=sim(si);",
    );
    holds(
        &mut e,
        "all(a.yout == 6) && all(b.yout == 10) && all(c.yout == 14)",
    );
    holds(&mut e, "K==3 && getVariable(w,'K')==5");
    run(&mut e, "clear(w,'K'); d=sim('m');");
    holds(&mut e, "all(d.yout==6) && K==3");
    run(
        &mut e,
        "assignin(w,'K',11); set_param('m/G','Gain','missing_gain');",
    );
    assert!(error(&mut e, "sim('m');").contains("missing_gain"));
    holds(&mut e, "K==3 && getVariable(w,'K')==11");
}

#[test]
fn blocksim_api_model_workspace_eval_clear_and_shared_handles() {
    // Public Simulink.ModelWorkspace assignin/getVariable/hasVariable/evalin/clear.
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); K=91; w=get_param('m','ModelWorkspace');
        w2=get_param('m','ModelWorkspace'); assignin(w,'K',4);
        evalin(w2,'K=K+2; J=3*K;'); v=evalin(w,'K+J');",
    );
    holds(
        &mut e,
        "v==24 && K==91 && hasVariable(w2,'J') && getVariable(w2,'K')==6",
    );
    holds(
        &mut e,
        "isa(w,'Simulink.ModelWorkspace') && isa(w,'handle') && w==w2",
    );
    run(&mut e, "w.assignin('L',8); w2.clear('J','L');");
    holds(
        &mut e,
        "~hasVariable(w,'J') && ~w.hasVariable('L') && w.getVariable('K')==6",
    );
    run(
        &mut e,
        "clear(w); assignin(w2,'X',9); clear(w2,'X','missing');",
    );
    holds(
        &mut e,
        "~hasVariable(w,'X') && ~hasVariable(w,'K') && K==91",
    );
    let err = error(&mut e, "getVariable(w,'missing');");
    assert!(
        err.contains("missing") && err.contains("model workspace"),
        "{err}"
    );
    assert!(error(&mut e, "assignin(w,'2bad',1);").contains("name"));
}

#[test]
fn blocksim_api_model_workspace_eval_error_restores_caller() {
    // Public evalin semantics: a separate workspace, assignments before an
    // error persist there. Arithmetic expected values are analytic.
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); w=get_param('m','ModelWorkspace'); K=99;
        assignin(w,'K',4); global caller_global; caller_global=55;",
    );
    assert!(error(&mut e, "evalin(w,'K=8; error(''model failure'');');").contains("model failure"));
    holds(
        &mut e,
        "K==99 && caller_global==55 && getVariable(w,'K')==8",
    );
    assert!(error(&mut e, "evalin(w,'caller_global+1');").contains("caller_global"));
    run(&mut e, "evalin(w,'clear K');");
    holds(&mut e, "~hasVariable(w,'K') && K==99 && caller_global==55");
    run(
        &mut e,
        "z=workspace_local_test(w);
        function z=workspace_local_test(h)
        local=17; evalin(h,'local=23;'); z=local+getVariable(h,'local');
        end",
    );
    holds(&mut e, "z==40 && getVariable(w,'local')==23");
}

#[test]
fn blocksim_api_model_workspace_round_trip() {
    // Public Simulink.ModelWorkspace model-file persistence. Gain reference:
    // y=2*K; exact arrays below are fixtures authored here (no MATLAB run).
    let mut e = Engine::default();
    model_workspace_gain(&mut e);
    run(
        &mut e,
        "assignin(w,'K',13); assignin(w,'A',reshape(1:8,[2 2 2]));
        w.assignin('B',reshape(1:8,[2 2 2]));
        assignin(w,'text',['ab';'cd']); assignin(w,'flags',logical([1 0;0 1]));
        s=struct('x',{[1 2],3},'label',{'left','right'}); assignin(w,'s',s);
        assignin(w,'special',[NaN Inf -Inf -0.0]);
        assignin(w,'typed',uint64([1 2;3 4])); assignin(w,'complex',[1+2i 3-4i]);
        before=sim('m');",
    );
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!(".crew/workspace_roundtrip_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("m.mrsim");
    let quoted = path.display().to_string().replace('\'', "''");
    run(
        &mut e,
        &format!(
            "save_system('m','{quoted}'); close_system('m',0); load_system('{quoted}'); w=get_param('m','ModelWorkspace'); after=sim('m');"
        ),
    );
    holds(
        &mut e,
        "isequal(before.yout,after.yout) && all(after.yout==26)",
    );
    holds(
        &mut e,
        "isequal(getVariable(w,'A'),reshape(1:8,[2 2 2])) && isequal(w.getVariable('B'),getVariable(w,'A'))",
    );
    holds(
        &mut e,
        "isequal(getVariable(w,'text'),['ab';'cd']) && isequal(getVariable(w,'flags'),logical([1 0;0 1]))",
    );
    holds(
        &mut e,
        "isequal(getVariable(w,'s'),s) && isequaln(getVariable(w,'special'),[NaN Inf -Inf -0.0])",
    );
    holds(
        &mut e,
        "isequal(getVariable(w,'typed'),uint64([1 2;3 4])) && isequal(getVariable(w,'complex'),[1+2i 3-4i])",
    );
    holds(&mut e, "~exist('K','var')");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn blocksim_api_model_workspace_closed_handle() {
    // Public handle lifecycle and close_system; recreated names must not
    // revive handles to the closed model.
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); w=get_param('m','ModelWorkspace');
        w2=get_param('m','ModelWorkspace'); assignin(w,'K',8);
        close_system('m',0); new_system('m'); fresh=get_param('m','ModelWorkspace');",
    );
    for call in [
        "getVariable(w,'K')",
        "hasVariable(w2,'K')",
        "assignin(w,'K',1)",
        "evalin(w,'1+1')",
        "clear(w)",
    ] {
        let err = error(&mut e, &format!("{call};"));
        assert!(
            err.contains("Invalid or deleted Simulink.ModelWorkspace"),
            "{call}: {err}"
        );
    }
    holds(
        &mut e,
        "~hasVariable(fresh,'K') && ~isvalid(w) && isvalid(fresh)",
    );
}

#[test]
fn blocksim_api_model_workspace_legacy_file_and_bad_data() {
    // .mrsim v2 compatibility (project file contract), not a MathWorks format.
    use matrust::blocksim::{diagram::Handles, file};
    let legacy = r#"{"format":"matrust-blocksim","version":2,"name":"old"}"#;
    let mut handles = Handles::default();
    let d = file::from_json(legacy, &mut handles).unwrap();
    assert!(d.workspace.is_empty());
    let bad = r#"{"format":"matrust-blocksim","version":2,"name":"old","workspace":{"K":{"dims":[999999999,999999999],"data":{"class":"Double","values":[]}}}}"#;
    assert!(file::from_json(bad, &mut handles).is_err());
}

#[test]
fn blocksim_api_model_workspace_help_examples() {
    // Execute the printed public-API examples, as tests/help_system.rs does.
    let mut count = 0;
    for section in include_str!("../assets/help/functions.md").split("\n## ") {
        let (name, body) = section.split_once('\n').unwrap_or_default();
        if !["Simulink.ModelWorkspace", "getVariable", "hasVariable"].contains(&name) {
            continue;
        }
        for line in body.lines().filter_map(|s| s.strip_prefix("Example:")) {
            let code = line.split("   %").next().unwrap().trim();
            run(&mut Engine::default(), code);
            count += 1;
        }
    }
    assert_eq!(count, 4);
}

#[test]
fn blocksim_api_bd_is_loaded() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('a'); new_system('b'); add_block('simulink/Sources/Ground','a/g');",
    );
    // Documented: logical 1 or 0, and an array of the same size for several names.
    holds(
        &mut e,
        "islogical(bdIsLoaded('a')) && bdIsLoaded('a') && bdIsLoaded(\"b\") && ~bdIsLoaded('c')",
    );
    holds(
        &mut e,
        "isequal(bdIsLoaded({'a','c';'b','a'}), logical([1 0; 1 1]))",
    );
    holds(
        &mut e,
        "isequal(bdIsLoaded([\"c\" \"b\"]), logical([0 1])) && isempty(bdIsLoaded({}))",
    );
    // A block is not a model, and a closed model is not loaded.
    run(&mut e, "bdclose('b');");
    holds(&mut e, "~bdIsLoaded('a/g') && ~bdIsLoaded('b')");
    let msg = error(&mut e, "bdIsLoaded(3)");
    assert!(msg.contains("bdIsLoaded"), "{msg}");
}

/// The parameters that a mask defines are set and read by their names
/// (MathWorks, "Control Masks Programmatically").
#[test]
fn blocksim_api_mask_parameters_by_name() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Ports & Subsystems/Subsystem','m/Motor');
         delete_line('m/Motor','In1/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m/Motor/G','Gain','k*load');
         add_line('m/Motor','In1/1','G/1'); add_line('m/Motor','G/1','Out1/1');
         add_block('simulink/Sources/Constant','m/c','Value','2');
         add_block('simulink/Sinks/Out1','m/y');
         add_line('m','c/1','Motor/1'); add_line('m','Motor/1','y/1');
         set_param('m','SaveFormat','Array','StopTime','1','FixedStep','1');",
    );
    // Without a mask the name is unknown.
    let msg = error(&mut e, "set_param('m/Motor','load','10')");
    assert!(
        msg.contains("does not have a parameter named 'load'"),
        "{msg}"
    );
    run(
        &mut e,
        "set_param('m/Motor','Mask','on','MaskVariables','load=@1;k=@2;note=&3;');
         set_param('m/Motor','k','0.5','Load','10');",
    );
    holds(
        &mut e,
        "isequal(get_param('m/Motor','load'), '10') && isequal(get_param('m/Motor','K'), '0.5')",
    );
    holds(
        &mut e,
        "isequal(get_param('m/Motor','MaskValueString'), '10|0.5') && isempty(get_param('m/Motor','note'))",
    );
    run(&mut e, "o = sim('m');");
    holds(&mut e, "o.yout(end) == 10");
    run(
        &mut e,
        "h = get_param('m/Motor','Handle'); set_param(h,'load','30'); o = sim('m');",
    );
    holds(&mut e, "o.yout(end) == 30");
    let msg = error(&mut e, "set_param('m/Motor','load','1|2')");
    assert!(msg.contains("'load'") && msg.contains("'|'"), "{msg}");
    let msg = error(&mut e, "get_param('m/Motor','weight')");
    assert!(
        msg.contains("does not have a parameter named 'weight'"),
        "{msg}"
    );
}
