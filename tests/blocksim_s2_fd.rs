//! Block simulation stage 2 step-end fix round, piece fd: findings of the
//! whole-step review (docs/ref/blocksim-s2-step-review.md). Each test names its
//! finding (report line) and its reference.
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

const FIXED: &str =
    "set_param('m','Solver','ode1','FixedStep','0.1','StopTime','0.2','SaveFormat','Array');";

// R28. Multiport Switch reference page: "the data inputs determine the
// output data type"; the control port is only an index. Control uint8(1)
// selects data port 1 = 1.75 (double), so the output is double 1.75, not
// floored to 1.
#[test]
fn multiport_switch_uint8_control_keeps_double_data() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m'); add_block('simulink/Signal Routing/Multiport Switch','m/S');
             add_block('simulink/Sources/Constant','m/C','Value','uint8(1)','OutDataTypeStr','Inherit: Inherit from ''Constant value''');
             add_block('simulink/Sources/Constant','m/A','Value','1.75');
             add_block('simulink/Sources/Constant','m/B','Value','2.5');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','C/1','S/1'); add_line('m','A/1','S/2'); add_line('m','B/1','S/3');
             add_line('m','S/1','Y/1'); {FIXED} out = sim('m');"
        ),
    );
    holds(&mut e, "isa(out.yout, 'double')");
    holds(&mut e, "all(out.yout == 1.75)");
}

// R29. Prelookup reference page: 'Fraction' data type default double,
// 'Index' default uint32, independent of the input type. Breakpoints [0 10],
// Clip, input uint8(5): index 0, fraction (5-0)/10 = 0.5 (analytic).
#[test]
fn prelookup_uint8_input_gives_double_fraction() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m'); add_block('simulink/Lookup Tables/Prelookup','m/P','BreakpointsData','[0 10]','ExtrapMethod','Clip');
             add_block('simulink/Sources/Constant','m/C','Value','uint8(5)','OutDataTypeStr','Inherit: Inherit from ''Constant value''');
             add_block('simulink/Sinks/Out1','m/Y1'); add_block('simulink/Sinks/Out1','m/Y2');
             add_line('m','C/1','P/1'); add_line('m','P/1','Y1/1'); add_line('m','P/2','Y2/1');
             {FIXED} out = sim('m');"
        ),
    );
    holds(&mut e, "all(out.yout(:,1) == 0)");
    holds(&mut e, "all(out.yout(:,2) == 0.5)");
}

#[test]
fn prelookup_inherited_fraction_type_is_refused() {
    let mut e = Engine::default();
    let msg = error(
        &mut e,
        &format!(
            "new_system('m'); add_block('simulink/Lookup Tables/Prelookup','m/P','FractionDataTypeStr','Inherit: Inherit via internal rule');
             add_block('simulink/Sources/Constant','m/C','Value','5');
             add_block('simulink/Sinks/Out1','m/Y1'); add_block('simulink/Sinks/Out1','m/Y2');
             add_line('m','C/1','P/1'); add_line('m','P/1','Y1/1'); add_line('m','P/2','Y2/1');
             {FIXED} out = sim('m');"
        ),
    );
    assert!(
        msg.contains("FractionDataTypeStr") && msg.contains("not supported yet"),
        "{msg}"
    );
}

// R33. Block path rule (Simulink "Specify block paths": a '/' inside a block
// name is written '//'): 'm/A//B' is a sibling of 'm/A' named 'A/B', not a
// child, so deleting or renaming A leaves it and its contents alone.
#[test]
fn subsystem_sibling_with_slash_survives_delete_and_rename() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m'); add_block('simulink/Ports & Subsystems/Subsystem','m/A');
         add_block('simulink/Ports & Subsystems/Subsystem','m/A//B');
         set_param('m/A','Name','Z');
         n1 = sum(strncmp(find_system('m'),'m/A//B',6));
         delete_block('m/Z');
         n2 = sum(strncmp(find_system('m'),'m/A//B',6));
         t = get_param('m/A//B/In1','BlockType');",
    );
    // find_system from a subsystem root does not descend yet, so count the
    // model's paths under 'm/A//B': itself, In1 and Out1.
    holds(&mut e, "n1 == 3 && n2 == 3");
    holds(&mut e, "strcmp(t, 'Inport')");
}

// R34. Enabled Subsystem reference page: the enable port is a control
// input, separate from the data inputs. Adding In2 inside E adds data port
// 2; the existing Enable line (1) must still enable E, so Out1 = u = 7.
#[test]
fn enabled_subsystem_new_inport_keeps_enable_line() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "new_system('m'); add_block('simulink/Ports & Subsystems/Enabled Subsystem','m/E');
             add_block('simulink/Sources/Constant','m/U','Value','7');
             add_block('simulink/Sources/Constant','m/EN','Value','1');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','U/1','E/1'); add_line('m','EN/1','E/Enable'); add_line('m','E/1','Y/1');
             add_block('simulink/Sources/In1','m/E/In2');
             {FIXED} out = sim('m');"
        ),
    );
    holds(&mut e, "all(out.yout == 7)");
}

// R35. A width beyond the signal limit (MAX_SIGNAL_VALUES = 2^24) is an
// error from the Interpreted MATLAB Function dialog, not an allocation panic
// in the Compare To Zero downstream.
#[test]
fn interpreted_matlab_function_huge_output_dimensions_is_refused() {
    let mut e = Engine::default();
    let msg = error(
        &mut e,
        &format!(
            "new_system('m'); add_block('simulink/User-Defined Functions/Interpreted MATLAB Function','m/F','MATLABFcn','sin(u)','OutputDimensions','2^61');
             add_block('simulink/Sources/Constant','m/C','Value','1');
             add_block('simulink/Logic and Bit Operations/Compare To Zero','m/Z');
             add_block('simulink/Sinks/Out1','m/Y');
             add_line('m','C/1','F/1'); add_line('m','F/1','Z/1'); add_line('m','Z/1','Y/1');
             {FIXED} out = sim('m');"
        ),
    );
    assert!(
        msg.contains("OutputDimensions") && msg.contains("limit"),
        "{msg}"
    );
}

// R36. IfExpression 'u1' inside 30 000 parenthesis pairs fits the 65 536
// byte text limit; it must be refused with a message, not overflow the
// stack (the If block reference page puts no depth on expressions; ours is
// 100 levels).
#[test]
fn if_expression_deep_parentheses_is_refused() {
    let mut e = Engine::default();
    let deep = format!("{}u1{}", "(".repeat(30_000), ")".repeat(30_000));
    let msg = error(
        &mut e,
        &format!(
            "new_system('m'); add_block('simulink/Ports & Subsystems/If','m/I','IfExpression','{deep}');
             add_block('simulink/Sources/Constant','m/C','Value','1');
             add_block('simulink/Sinks/Terminator','m/T');
             add_line('m','C/1','I/1'); add_line('m','I/1','T/1');
             {FIXED} out = sim('m');"
        ),
    );
    assert!(
        msg.contains("nests more than"),
        "{}",
        &msg[msg.len().saturating_sub(200)..]
    );
}

#[test]
fn if_expression_long_operator_chain_is_refused() {
    let mut e = Engine::default();
    let long = vec!["u1"; 5000].join("+");
    let msg = error(
        &mut e,
        &format!(
            "new_system('m'); add_block('simulink/Ports & Subsystems/If','m/I','IfExpression','{long} > 0');
             add_block('simulink/Sources/Constant','m/C','Value','1');
             add_block('simulink/Sinks/Terminator','m/T');
             add_line('m','C/1','I/1'); add_line('m','I/1','T/1');
             {FIXED} out = sim('m');"
        ),
    );
    assert!(
        msg.contains("operators"),
        "{}",
        &msg[msg.len().saturating_sub(200)..]
    );
}
