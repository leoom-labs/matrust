//! Level-2 MATLAB S-Function block (fix lines 12-20): S-function files with
//! setup / RegBlockMethod, run through add_block / set_param / sim. The
//! block API follows the public pages "Level-2 MATLAB S-Function"
//! (https://www.mathworks.com/help/simulink/slref/level2matlabsfunction.html)
//! and "Write Level-2 MATLAB S-Functions"; expected values are analytic.
use matrust::{Array, Engine};
use std::path::Path;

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
        &format!("c__ = {condition}; ok__ = double(all(c__(:)));"),
    );
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

fn contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{text}' does not contain '{part}'");
}

const BLOCK: &str = "simulink/User-Defined Functions/Level-2 MATLAB S-Function";

/// y = k * u with dynamic sizes and one dialog parameter k.
const TIMES: &str = "function msf_times(block)
setup(block);
function setup(block)
block.NumInputPorts = 1;
block.NumOutputPorts = 1;
block.SetPreCompInpPortInfoToDynamic;
block.SetPreCompOutPortInfoToDynamic;
block.InputPort(1).DirectFeedthrough = true;
block.NumDialogPrms = 1;
block.SampleTimes = [-1 0];
block.RegBlockMethod('Outputs', @Outputs);
function Outputs(block)
block.OutputPort(1).Data = block.DialogPrm(1).Data * block.InputPort(1).Data;
";

/// y = u1 - 2*u2 with two scalar inputs.
const DIFF: &str = "function msf_diff(block)
setup(block);
function setup(block)
block.NumInputPorts = 2;
block.NumOutputPorts = 1;
block.SetPreCompPortInfoToDefaults;
block.SampleTimes = [-1 0];
block.RegBlockMethod('Outputs', @Outputs);
function Outputs(block)
block.OutputPort(1).Data = block.InputPort(1).Data - 2 * block.InputPort(2).Data;
";

/// dx/dt = -a x, x(0) = 1, y = x: a continuous state.
const DECAY: &str = "function msf_decay(block)
setup(block);
function setup(block)
block.NumInputPorts = 0;
block.NumOutputPorts = 1;
block.OutputPort(1).Dimensions = 1;
block.NumContStates = 1;
block.NumDialogPrms = 1;
block.SampleTimes = [0 0];
block.RegBlockMethod('InitializeConditions', @Init);
block.RegBlockMethod('Outputs', @Outputs);
block.RegBlockMethod('Derivatives', @Derivatives);
function Init(block)
block.ContStates.Data = 1;
function Outputs(block)
block.OutputPort(1).Data = block.ContStates.Data;
function Derivatives(block)
block.Derivatives.Data = -block.DialogPrm(1).Data * block.ContStates.Data;
";

/// A discrete accumulator: y(k) = sum of u before step k, in a Dwork.
const ACC: &str = "function msf_acc(block)
setup(block);
function setup(block)
block.NumInputPorts = 1;
block.NumOutputPorts = 1;
block.InputPort(1).Dimensions = 1;
block.InputPort(1).DirectFeedthrough = false;
block.OutputPort(1).Dimensions = 1;
block.SampleTimes = [0.1 0];
block.RegBlockMethod('PostPropagationSetup', @DoPostPropSetup);
block.RegBlockMethod('InitializeConditions', @Init);
block.RegBlockMethod('Outputs', @Outputs);
block.RegBlockMethod('Update', @Update);
function DoPostPropSetup(block)
block.NumDworks = 1;
block.Dwork(1).Name = 'total';
block.Dwork(1).Dimensions = 1;
block.Dwork(1).DatatypeID = 0;
block.Dwork(1).Complexity = 'Real';
block.Dwork(1).UsedAsDiscState = true;
function Init(block)
block.Dwork(1).Data = 0;
function Outputs(block)
block.OutputPort(1).Data = block.Dwork(1).Data;
function Update(block)
block.Dwork(1).Data = block.Dwork(1).Data + block.InputPort(1).Data;
";

fn setup(files: &[(&str, &str)]) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    for (name, code) in files {
        std::fs::write(dir.path().join(format!("{name}.m")), code).unwrap();
    }
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(&mut e, "bdclose('all');");
    (dir, e)
}

fn ports(e: &mut Engine, block: &str, inputs: usize, outputs: usize) {
    holds(
        e,
        &format!(
            "numel(get_param('{block}','PortHandles').Inport) == {inputs} && numel(get_param('{block}','PortHandles').Outport) == {outputs}"
        ),
    );
}

// Write Level-2 MATLAB S-Functions: Outputs computes y from the dialog
// parameter and the input; dynamic sizes take the input's width.
#[test]
fn msfcn_dialog_parameter_gain_of_a_vector() {
    let (_dir, mut e) = setup(&[("msf_times", TIMES)]);
    run(
        &mut e,
        &format!(
            "new_system('m'); add_block('{BLOCK}','m/S','FunctionName','msf_times','Parameters','2.5');
             add_block('simulink/Sources/Constant','m/C','Value','[1 2 3]');
             add_block('simulink/Sinks/Out1','m/O');
             add_line('m','C/1','S/1'); add_line('m','S/1','O/1');
             set_param('m','SaveFormat','Array','Solver','ode4','FixedStep','0.1','StopTime','0.2');
             a = sim('m');"
        ),
    );
    ports(&mut e, "m/S", 1, 1);
    holds(&mut e, "isequal(size(a.yout), [3 3])");
    holds(&mut e, "isequal(a.yout(end,:), [2.5 5 7.5])");
    holds(
        &mut e,
        "strcmp(get_param('m/S','BlockType'), 'M-S-Function')",
    );
}

// set_param('FunctionName') runs setup: the block takes the two input ports
// the S-function declares.
#[test]
fn msfcn_setup_sets_the_ports_and_two_inputs_run() {
    let (_dir, mut e) = setup(&[("msf_diff", DIFF)]);
    run(
        &mut e,
        &format!("new_system('m'); add_block('{BLOCK}','m/S');"),
    );
    ports(&mut e, "m/S", 1, 1);
    run(&mut e, "set_param('m/S','FunctionName','msf_diff');");
    ports(&mut e, "m/S", 2, 1);
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C1','Value','7');
         add_block('simulink/Sources/Constant','m/C2','Value','1.5');
         add_block('simulink/Sinks/Out1','m/O');
         add_line('m','C1/1','S/1'); add_line('m','C2/1','S/2'); add_line('m','S/1','O/1');
         set_param('m','SaveFormat','Array','Solver','ode4','FixedStep','0.5','StopTime','1');
         a = sim('m');",
    );
    holds(&mut e, "isequal(a.yout, [4; 4; 4])");
}

// A continuous state: dx/dt = -2x from x(0) = 1 gives exp(-2t); ode4 with
// h = 0.01 is within 1e-9 of it at t = 1.
#[test]
fn msfcn_continuous_state_follows_exp_decay() {
    let (_dir, mut e) = setup(&[("msf_decay", DECAY)]);
    run(
        &mut e,
        &format!(
            "new_system('m'); add_block('{BLOCK}','m/S','FunctionName','msf_decay','Parameters','2');
             add_block('simulink/Sinks/Out1','m/O'); add_line('m','S/1','O/1');
             set_param('m','SaveFormat','Array','Solver','ode4','FixedStep','0.01','StopTime','1');
             a = sim('m');"
        ),
    );
    ports(&mut e, "m/S", 0, 1);
    holds(&mut e, "a.yout(1) == 1");
    holds(&mut e, "abs(a.yout(end) - exp(-2)) < 1e-9");
    holds(&mut e, "max(abs(a.yout - exp(-2*a.tout))) < 1e-9");
    // A variable-step run reaches the same value within its tolerances.
    run(
        &mut e,
        "set_param('m','Solver','ode45','RelTol','1e-8','AbsTol','1e-10'); b = sim('m');",
    );
    holds(&mut e, "abs(b.yout(end) - exp(-2)) < 1e-6");
}

// Dwork and Update: a discrete accumulator at 0.1 s fed by 1 outputs
// 0, 1, 2, 3 (Outputs runs before Update in each step).
#[test]
fn msfcn_dwork_update_accumulates_per_sample() {
    let (_dir, mut e) = setup(&[("msf_acc", ACC)]);
    run(
        &mut e,
        &format!(
            "new_system('m'); add_block('{BLOCK}','m/S','FunctionName','msf_acc');
             add_block('simulink/Sources/Constant','m/C','Value','1');
             add_block('simulink/Sinks/Out1','m/O');
             add_line('m','C/1','S/1'); add_line('m','S/1','O/1');
             set_param('m','SaveFormat','Array','Solver','FixedStepDiscrete','FixedStep','0.1','StopTime','0.3');
             a = sim('m');"
        ),
    );
    holds(&mut e, "isequal(a.yout', [0 1 2 3])");
    // A second run starts from InitializeConditions again.
    run(&mut e, "b = sim('m');");
    holds(&mut e, "isequal(b.yout, a.yout)");
}

#[test]
fn msfcn_errors_name_the_problem() {
    let (_dir, mut e) = setup(&[("msf_times", TIMES)]);
    run(
        &mut e,
        &format!(
            "new_system('m'); add_block('{BLOCK}','m/S','FunctionName','no_such_sfcn');
             add_block('simulink/Sources/Constant','m/C'); add_block('simulink/Sinks/Out1','m/O');
             add_line('m','C/1','S/1'); add_line('m','S/1','O/1');"
        ),
    );
    contains(
        &error(&mut e, "sim('m');"),
        "'no_such_sfcn' is not a MATLAB file on the path",
    );
    run(&mut e, "set_param('m/S','FunctionName','msf_times');");
    contains(
        &error(&mut e, "sim('m');"),
        "expects 1 dialog parameter(s) but 'Parameters' gives 0",
    );
    run(&mut e, "set_param('m/S','Parameters','[1 2]');");
    let msg = error(&mut e, "sim('m');");
    contains(&msg, "Level-2 MATLAB S-Function 'msf_times'");
    // k = [1 2] times a scalar input gives two values for a port sized
    // like its input (one element).
    contains(
        &msg,
        "OutputPort(1).Data has 2 element(s) but the port dimensions [1] need 1",
    );
}

// The probed ports and the parameters survive a save and reopen in both
// file formats, and the reopened model gives the same output.
#[test]
fn msfcn_ports_survive_slx_and_mrsim_round_trips() {
    let (dir, mut e) = setup(&[("msf_diff", DIFF)]);
    run(
        &mut e,
        &format!(
            "new_system('m'); add_block('{BLOCK}','m/S','FunctionName','msf_diff');
             add_block('simulink/Sources/Constant','m/C1','Value','7');
             add_block('simulink/Sources/Constant','m/C2','Value','1.5');
             add_block('simulink/Sinks/Out1','m/O');
             add_line('m','C1/1','S/1'); add_line('m','C2/1','S/2'); add_line('m','S/1','O/1');
             set_param('m','SaveFormat','Array','Solver','ode4','FixedStep','0.5','StopTime','1');
             a = sim('m');"
        ),
    );
    for ext in ["slx", "mrsim"] {
        let file = dir.path().join(format!("m.{ext}"));
        run(
            &mut e,
            &format!(
                "save_system('m', '{}'); close_system('m', 0); load_system('{}');",
                file.display(),
                file.display()
            ),
        );
        assert!(Path::new(&file).is_file());
        ports(&mut e, "m/S", 2, 1);
        holds(
            &mut e,
            "strcmp(get_param('m/S','FunctionName'), 'msf_diff')",
        );
        run(&mut e, "b = sim('m');");
        holds(&mut e, "isequal(b.yout, a.yout)");
    }
}

// `h.method(k).p = v`: the assignment reaches the handle object a method
// returns (the form `block.InputPort(1).Data = u` needs); a value result
// cannot be assigned through.
#[test]
fn msfcn_assignment_through_a_method_result_handle() {
    let item = "classdef MsfItem < handle\n  properties\n    Value = 0\n  end\nend\n";
    let holder = "classdef MsfHolder < handle\n  properties\n    Items = {}\n  end\n  methods\n    function obj = MsfHolder()\n      obj.Items = {MsfItem(), MsfItem()};\n    end\n    function p = Item(obj, k)\n      p = obj.Items{k};\n    end\n    function v = Plain(obj, k)\n      v = struct('Value', k);\n    end\n  end\nend\n";
    let (_dir, mut e) = setup(&[("MsfItem", item), ("MsfHolder", holder)]);
    run(
        &mut e,
        "h = MsfHolder(); h.Item(2).Value = 5; h.Item(2).Value(3) = 7;",
    );
    holds(&mut e, "isequal(h.Items{2}.Value, [5 0 7])");
    holds(&mut e, "h.Items{1}.Value == 0");
    contains(&error(&mut e, "h.Plain(1).Value = 3;"), "is not an object");
}
