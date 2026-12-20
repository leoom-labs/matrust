//! Block simulation stage 2, piece a1: the model API functions gcbh and
//! replace_block, and the Simulink.Parameter / Simulink.Signal data objects.
//! Behaviour follows the public reference pages
//! (https://www.mathworks.com/help/simulink/slref/gcbh.html,
//! https://www.mathworks.com/help/simulink/slref/replace_block.html,
//! https://www.mathworks.com/help/simulink/slref/simulink.parameter.html,
//! https://www.mathworks.com/help/simulink/slref/simulink.signal.html);
//! expected values are analytic, worked out in each comment.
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

const FIXED: &str = "set_param('m','Solver','FixedStepDiscrete','FixedStep','0.5','StopTime','1','SaveFormat','Array');";

/// Constant `value` -> Gain `gain` (named G) -> Out1.
fn constant_gain(e: &mut Engine, value: &str, gain: &str) {
    run(
        e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/C','Value','{value}');
             add_block('simulink/Math Operations/Gain','m/G','Gain','{gain}');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','C/1','G/1'); add_line('m','G/1','Y/1'); {FIXED}"
        ),
    );
}

// gcbh, value: the handle of the block last added or set, the same number
// get_param gives as 'Handle' (reference page: handle of the current block).
#[test]
fn gcbh_is_the_handle_of_the_current_block() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');
         hg = add_block('simulink/Math Operations/Gain','m/G');
         hc = add_block('simulink/Sources/Constant','m/C');",
    );
    holds(
        &mut e,
        "gcbh == hc && gcbh == get_param('m/C','Handle') && isequal(get_param(gcbh,'Name'), 'C')",
    );
    run(&mut e, "set_param('m/G','Gain','3');");
    holds(&mut e, "gcbh == hg && isequal(gcb, 'm/G')");
}

// gcbh, edge: with no current block it is -1 (no valid handle), and it
// takes no arguments.
#[test]
fn gcbh_without_a_current_block_is_minus_one() {
    let mut e = Engine::default();
    holds(&mut e, "gcbh == -1 && isempty(gcb)");
    run(&mut e, "new_system('m');");
    holds(&mut e, "gcbh == -1");
    let message = error(&mut e, "gcbh('m')");
    assert!(message.contains("gcbh expects 0 arguments"), "{message}");
}

// replace_block, value: Constant -3 -> Gain 2 gives -6; replacing the Gain
// (by BlockType) with Abs keeps its name, handle and both lines, so the
// output becomes |-3| = 3. The result lists the replaced block.
#[test]
fn replace_block_by_block_type_keeps_name_and_lines() {
    let mut e = Engine::default();
    constant_gain(&mut e, "-3", "2");
    run(&mut e, "h = get_param('m/G','Handle'); a = sim('m');");
    holds(&mut e, "all(a.yout == -6)");
    run(
        &mut e,
        "r = replace_block('m','Gain','simulink/Math Operations/Abs','noprompt'); b = sim('m');",
    );
    holds(&mut e, "iscell(r) && isequal(r, {'m/G'})");
    holds(
        &mut e,
        "isequal(get_param('m/G','BlockType'), 'Abs') && get_param('m/G','Handle') == h",
    );
    holds(&mut e, "all(b.yout == 3) && numel(b.yout) == 3");
}

// replace_block, edge: name-value matching replaces only the named block;
// a block with fewer ports loses the extra line (Sum u1 + u2 -> Unary
// Minus: -u1 = -2); no match gives a 0-by-1 cell; an unknown library block
// and a bad call are errors that change nothing.
#[test]
fn replace_block_by_name_value_ports_and_errors() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m');
             add_block('simulink/Sources/Constant','m/A','Value','2');
             add_block('simulink/Sources/Constant','m/B','Value','5');
             add_block('simulink/Math Operations/Sum','m/S');
             add_block('simulink/Math Operations/Gain','m/G1');
             add_block('simulink/Math Operations/Gain','m/G2');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','A/1','S/1'); add_line('m','B/1','S/2'); add_line('m','S/1','Y/1'); {FIXED}"
        ),
    );
    run(
        &mut e,
        "r = replace_block('m','Name','G2','simulink/Math Operations/Unary Minus','noprompt');",
    );
    holds(
        &mut e,
        "isequal(r, {'m/G2'}) && isequal(get_param('m/G1','BlockType'), 'Gain') && isequal(get_param('m/G2','BlockType'), 'UnaryMinus')",
    );
    run(
        &mut e,
        "r = replace_block('m','Sum','simulink/Math Operations/Unary Minus','noprompt'); out = sim('m');",
    );
    holds(&mut e, "isequal(r, {'m/S'}) && all(out.yout == -2)");
    holds(
        &mut e,
        "numel(find_system('m','FindAll','on','Type','line')) == 2",
    );
    run(
        &mut e,
        "none = replace_block('m','Integrator','simulink/Math Operations/Abs');",
    );
    holds(&mut e, "iscell(none) && isequal(size(none), [0 1])");
    let message = error(
        &mut e,
        "replace_block('m','Gain','simulink/Math Operations/No Such Block')",
    );
    assert!(message.contains("there is no library block"), "{message}");
    holds(&mut e, "isequal(get_param('m/G1','BlockType'), 'Gain')");
    let message = error(&mut e, "replace_block('m','Gain')");
    assert!(message.contains("replace_block: use"), "{message}");
}

// Simulink.Parameter, value: a Gain of 'K' and of '2*K' uses K.Value
// (1.5 * 4 = 6, 1.5 * 8 = 12); it is a handle object, so a change through a
// copy reaches the run (1.5 * 5 = 7.5). In a model workspace it is stored
// with its properties and used the same way (Constant 'P' = 3).
#[test]
fn simulink_parameter_value_is_the_block_parameter() {
    let mut e = Engine::default();
    run(&mut e, "K = Simulink.Parameter(4);");
    holds(
        &mut e,
        "isa(K, 'Simulink.Parameter') && K.Value == 4 && isequal(K.DataType, 'auto') && isequal(K.Dimensions, [1 1]) && isequal(K.Complexity, 'real')",
    );
    constant_gain(&mut e, "1.5", "K");
    run(
        &mut e,
        "a = sim('m'); set_param('m/G','Gain','2*K'); b = sim('m');",
    );
    holds(&mut e, "all(a.yout == 6) && all(b.yout == 12)");
    run(
        &mut e,
        "K2 = K; K2.Value = 5; set_param('m/G','Gain','K'); c = sim('m');",
    );
    holds(
        &mut e,
        "K.Value == 5 && all(c.yout == 7.5) && isa(K, 'Simulink.Parameter')",
    );
    run(
        &mut e,
        "P = Simulink.Parameter(3); P.Unit = 'm'; mws = get_param('m','ModelWorkspace'); mws.assignin('P', P);
         clear P; set_param('m/C','Value','P'); set_param('m/G','Gain','1'); d = sim('m');
         back = mws.getVariable('P');",
    );
    holds(
        &mut e,
        "all(d.yout == 3) && isa(back, 'Simulink.Parameter') && back.Value == 3 && isequal(back.Unit, 'm')",
    );
}

// Simulink.Parameter, edge: Max 2 below Value 4 stops the run with the
// bound in the message; Value must be numeric; Dimensions follows the Value
// and cannot be set; a second constructor argument is an error.
#[test]
fn simulink_parameter_range_and_bad_values() {
    let mut e = Engine::default();
    run(&mut e, "K = Simulink.Parameter(4); K.Max = 2;");
    constant_gain(&mut e, "1", "K");
    let message = error(&mut e, "sim('m')");
    assert!(
        message.contains("Simulink.Parameter 'K'") && message.contains("above its Max 2"),
        "{message}"
    );
    run(&mut e, "K.Max = []; K.Min = 0; a = sim('m');");
    holds(&mut e, "all(a.yout == 4)");
    let message = error(&mut e, "K.Value = 'abc';");
    assert!(
        message.contains("Value must be a numeric or logical array"),
        "{message}"
    );
    let message = error(&mut e, "K.Dimensions = [2 2];");
    assert!(message.contains("follows the Value"), "{message}");
    let message = error(&mut e, "K.Min = [1 2];");
    assert!(
        message.contains("Min must be a real scalar or []"),
        "{message}"
    );
    let message = error(&mut e, "Q = Simulink.Parameter(1, 2);");
    assert!(message.contains("Simulink.Parameter: use"), "{message}");
    holds(&mut e, "K.Value == 4 && isempty(K.Max) && K.Min == 0");
}

// Simulink.Signal, value: the defaults of the reference page (DataType
// 'auto', Dimensions -1, SampleTime -1, Complexity 'auto'); a logged line
// named after a signal object with Dimensions 1 runs and logs under that
// name: Constant 2 * Gain 3 = 6 at t = 0, 0.5, 1.
#[test]
fn simulink_signal_named_signal_object_logs_its_line() {
    let mut e = Engine::default();
    run(&mut e, "x = Simulink.Signal;");
    holds(
        &mut e,
        "isa(x, 'Simulink.Signal') && isequal(x.DataType, 'auto') && x.Dimensions == -1 && x.SampleTime == -1 && isequal(x.Complexity, 'auto') && isempty(x.InitialValue)",
    );
    constant_gain(&mut e, "2", "3");
    run(
        &mut e,
        "ph = get_param('m/G','PortHandles'); set_param(ph.Outport(1),'Name','x');
         set_param(ph.Outport(1),'DataLogging','on'); x.Dimensions = 1; x.Description = 'scaled';
         out = sim('m'); el = out.logsout.getElement('x');",
    );
    holds(
        &mut e,
        "isequal(el.Name, 'x') && isequal(el.Values.Data, [6; 6; 6]) && isequal(x.Description, 'scaled')",
    );
}

// Simulink.Signal, edge: Dimensions 3 on the object of a scalar line stops
// the run naming the signal and both dimensions; bad property values and
// constructor arguments are errors.
#[test]
fn simulink_signal_dimension_mismatch_and_bad_values() {
    let mut e = Engine::default();
    constant_gain(&mut e, "2", "3");
    run(
        &mut e,
        "x = Simulink.Signal; x.Dimensions = 3;
         ph = get_param('m/G','PortHandles'); set_param(ph.Outport(1),'Name','x');",
    );
    let message = error(&mut e, "sim('m')");
    assert!(
        message.contains("signal 'x'")
            && message.contains("[1]")
            && message.contains("Dimensions [3]"),
        "{message}"
    );
    run(&mut e, "x.Dimensions = -1; a = sim('m');");
    holds(&mut e, "all(a.yout == 6)");
    let message = error(&mut e, "x.Complexity = 'maybe';");
    assert!(
        message.contains("Complexity must be 'auto', 'real' or 'complex'"),
        "{message}"
    );
    let message = error(&mut e, "x.SampleTime = 0;");
    assert!(message.contains("SampleTime must be"), "{message}");
    let message = error(&mut e, "y = Simulink.Signal(3);");
    assert!(message.contains("Simulink.Signal: use"), "{message}");
    let message = error(&mut e, "x.NoSuchProperty = 1;");
    assert!(message.contains("Unrecognized property"), "{message}");
}
