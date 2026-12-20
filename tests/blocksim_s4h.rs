//! Block simulation stage 4 piece s4h: compile-time variant selection for
//! `Variant Subsystem`, `Variant Source`, and `Variant Sink`.
//! Behaviour follows the public Simulink reference pages:
//! - https://www.mathworks.com/help/simulink/slref/variantsubsystem.html
//! - https://www.mathworks.com/help/simulink/slref/variantsource.html
//! - https://www.mathworks.com/help/simulink/slref/variantsink.html
//!
//! Expected numerical outputs are closed-form analytic formulas named in each
//! test's comment.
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

fn assert_contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{part}' not in: {text}");
}

// Source: Simulink Variant Subsystem reference (expression mode).
// Analytic: u = 3 -> Gain 2 gives 6 when MODE == 1, Gain 5 gives 15 when MODE == 2;
// inactive choice referencing undefined BAD_VAR is pruned before evaluation.
#[test]
fn blocksim_s4h_variant_subsystem_expression_mode_switches_choice() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear MODE BAD_VAR;
         new_system('m');
         add_block('simulink/Sources/Constant','m/U','Value','3');
         add_block('simulink/Ports & Subsystems/Variant Subsystem','m/VS');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','U/1','VS/1');
         add_line('m','VS/1','Out1/1');

         add_block('simulink/Ports & Subsystems/Subsystem','m/VS/Choice1','VariantControl','MODE == 1');
         delete_line('m/VS/Choice1','In1/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m/VS/Choice1/G','Gain','2');
         add_line('m/VS/Choice1','In1/1','G/1');
         add_line('m/VS/Choice1','G/1','Out1/1');

         add_block('simulink/Ports & Subsystems/Subsystem','m/VS/Choice2','VariantControl','MODE == 2');
         delete_line('m/VS/Choice2','In1/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m/VS/Choice2/G','Gain','5');
         add_line('m/VS/Choice2','In1/1','G/1');
         add_line('m/VS/Choice2','G/1','Out1/1');

         add_block('simulink/Ports & Subsystems/Subsystem','m/VS/BadChoice','VariantControl','MODE == 3');
         delete_line('m/VS/BadChoice','In1/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m/VS/BadChoice/G','Gain','BAD_VAR');
         add_line('m/VS/BadChoice','In1/1','G/1');
         add_line('m/VS/BadChoice','G/1','Out1/1');

         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');",
    );
    holds(&mut e, "strcmp(get_param('m/VS','Variant'),'on')");
    holds(
        &mut e,
        "strcmp(get_param('m/VS/Choice1','VariantControl'),'MODE == 1')",
    );
    run(&mut e, "MODE = 1; out1 = sim('m');");
    holds(&mut e, "all(abs(out1.yout - 6) < 1e-12)");
    run(&mut e, "MODE = 2; out2 = sim('m');");
    holds(&mut e, "all(abs(out2.yout - 15) < 1e-12)");

    // Also verify Signal Routing alias and setting Variant='on' on a plain Subsystem.
    run(
        &mut e,
        "bdclose('all'); new_system('m2');
         add_block('simulink/Sources/Constant','m2/U','Value','4');
         add_block('simulink/Signal Routing/Variant Subsystem','m2/VS');
         add_block('simulink/Sinks/Out1','m2/Out1');
         add_line('m2','U/1','VS/1'); add_line('m2','VS/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m2/VS/G1','Gain','3','VariantControl','MODE == 1');
         add_block('simulink/Math Operations/Gain','m2/VS/G2','Gain','7','VariantControl','MODE == 2');
         set_param('m2','SaveFormat','Array','FixedStep','0.5','StopTime','1');
         MODE = 2; out3 = sim('m2');",
    );
    holds(&mut e, "all(abs(out3.yout - 28) < 1e-12)");
}

// Source: Simulink Variant Subsystem reference (label mode).
// Analytic: u = 5 -> Fast (Gain 2) gives 10, Accurate (Gain 10, matched by block
// Name when VariantControl is empty) gives 50.
#[test]
fn blocksim_s4h_variant_subsystem_label_mode() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/U','Value','5');
         add_block('simulink/Ports & Subsystems/Variant Subsystem','m/VS', ...
                   'VariantControlMode','label','LabelModeActiveChoice','Fast');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','U/1','VS/1'); add_line('m','VS/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m/VS/FastBlk','Gain','2','VariantControl','Fast');
         add_block('simulink/Math Operations/Gain','m/VS/Accurate','Gain','10');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');
         out1 = sim('m');",
    );
    holds(&mut e, "all(abs(out1.yout - 10) < 1e-12)");
    run(
        &mut e,
        "set_param('m/VS','LabelModeActiveChoice','Accurate');
         out2 = sim('m');",
    );
    holds(&mut e, "all(abs(out2.yout - 50) < 1e-12)");
}

// Source: Simulink Variant Subsystem reference ('(default)' choice in expression mode).
// Analytic: u = 4 -> M == 1 gives 4*3 = 12; M == 99 falls back to '(default)' giving 4*11 = 44.
#[test]
fn blocksim_s4h_variant_subsystem_default_choice() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/U','Value','4');
         add_block('simulink/Ports & Subsystems/Variant Subsystem','m/VS');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','U/1','VS/1'); add_line('m','VS/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m/VS/G1','Gain','3','VariantControl','M == 1');
         add_block('simulink/Math Operations/Gain','m/VS/Def','Gain','11','VariantControl','(default)');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');
         M = 1; out1 = sim('m');
         M = 99; out2 = sim('m');",
    );
    holds(&mut e, "all(abs(out1.yout - 12) < 1e-12)");
    holds(&mut e, "all(abs(out2.yout - 44) < 1e-12)");
}

// Source: Simulink Variant Subsystem reference (0 active and >1 active choice errors,
// plus AllowZeroActiveVariantControls = 'on' grounding).
#[test]
fn blocksim_s4h_variant_subsystem_zero_or_multiple_active_errors() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/U','Value','4');
         add_block('simulink/Ports & Subsystems/Variant Subsystem','m/VS');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','U/1','VS/1'); add_line('m','VS/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m/VS/G1','Gain','2','VariantControl','A > 0');
         add_block('simulink/Math Operations/Gain','m/VS/G2','Gain','5','VariantControl','B > 0');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');",
    );
    let err_zero = error(&mut e, "A = 0; B = 0; sim('m');");
    assert_contains(&err_zero, "m/VS");
    assert_contains(&err_zero, "no active variant choice");

    let err_multi = error(&mut e, "A = 1; B = 1; sim('m');");
    assert_contains(&err_multi, "m/VS");
    assert_contains(&err_multi, "more than one active variant choice");
    assert_contains(&err_multi, "A > 0");
    assert_contains(&err_multi, "B > 0");

    // AllowZeroActiveVariantControls = 'on' grounds the output to 0 cleanly.
    run(
        &mut e,
        "set_param('m/VS','AllowZeroActiveVariantControls','on');
         A = 0; B = 0; out = sim('m');",
    );
    holds(&mut e, "all(abs(out.yout) < 1e-12)");
}

// Source: Simulink Variant Source reference (expression mode, cell-array VariantControls,
// signal logging preservation, inactive branch pruning).
// Analytic: SEL == 1 -> 7, SEL == 2 -> sin(t), SEL == 3 -> -3.
#[test]
fn blocksim_s4h_variant_source_expression_and_cell_controls() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear BAD_SRC;
         new_system('m');
         add_block('simulink/Sources/Constant','m/C1','Value','7');
         add_block('simulink/Sources/Sine Wave','m/S2','Amplitude','1','Frequency','1');
         add_block('simulink/Sources/Constant','m/C3','Value','-3');
         add_block('simulink/Signal Routing/Variant Source','m/VS');
         set_param('m/VS','VariantControls',{'SEL==1','SEL==2','SEL==3'});
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C1/1','VS/1');
         add_line('m','S2/1','VS/2');
         add_line('m','C3/1','VS/3');
         add_line('m','VS/1','Out1/1');
         ph = get_param('m/VS','PortHandles');
         set_param(ph.Outport(1),'Name','picked','DataLogging','on');
         vc = get_param('m/VS','VariantControls');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');",
    );
    holds(&mut e, "iscell(vc) && numel(vc) == 3");
    holds(&mut e, "strcmp(vc{1},'SEL==1') && strcmp(vc{3},'SEL==3')");

    run(&mut e, "SEL = 1; out1 = sim('m');");
    holds(&mut e, "all(abs(out1.yout - 7) < 1e-12)");
    holds(
        &mut e,
        "all(abs(out1.logsout.getElement('picked').Values.Data - 7) < 1e-12)",
    );

    run(&mut e, "SEL = 2; out2 = sim('m');");
    holds(&mut e, "all(abs(out2.yout - sin(out2.tout)) < 1e-12)");

    run(&mut e, "SEL = 3; out3 = sim('m');");
    holds(&mut e, "all(abs(out3.yout - (-3)) < 1e-12)");

    // Inactive source with undefined variable does not error when pruned.
    run(
        &mut e,
        "set_param('m/C3','Value','BAD_SRC');
         SEL = 1; out4 = sim('m');",
    );
    holds(&mut e, "all(abs(out4.yout - 7) < 1e-12)");
}

// Source: Simulink Variant Source reference (label mode and AllowZeroActiveVariantControls).
// Analytic: label 'Hi' -> 42, label 'Lo' -> -4, unmatched with AllowZero 'on' -> 0.
#[test]
fn blocksim_s4h_variant_source_label_mode_and_allow_zero() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/C1','Value','42');
         add_block('simulink/Sources/Constant','m/C2','Value','-4');
         add_block('simulink/Signal Routing/Variant Source','m/VS', ...
                   'VariantControlMode','label', ...
                   'VariantControls',{'Hi','Lo'}, ...
                   'LabelModeActiveChoice','Hi');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C1/1','VS/1');
         add_line('m','C2/1','VS/2');
         add_line('m','VS/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');
         out1 = sim('m');",
    );
    holds(&mut e, "all(abs(out1.yout - 42) < 1e-12)");

    run(
        &mut e,
        "set_param('m/VS','LabelModeActiveChoice','Lo');
         out2 = sim('m');",
    );
    holds(&mut e, "all(abs(out2.yout - (-4)) < 1e-12)");

    // No match with AllowZeroActiveVariantControls = 'off' errors; with 'on' outputs 0.
    run(
        &mut e,
        "set_param('m/VS','LabelModeActiveChoice','Missing');",
    );
    let err = error(&mut e, "sim('m');");
    assert_contains(&err, "m/VS");
    assert_contains(&err, "no active variant choice");

    run(
        &mut e,
        "set_param('m/VS','AllowZeroActiveVariantControls','on');
         out3 = sim('m');",
    );
    holds(&mut e, "all(abs(out3.yout) < 1e-12)");
}

// Source: Simulink Variant Sink reference (routes to active To Workspace / Outport,
// prunes inactive sink branch so it neither errors nor logs).
// Analytic: u = 2*t on t = [0, 0.5, 1] -> K == 1 logs y1 = [0; 1; 2], K == 2 logs y2 = [0; 1; 2].
#[test]
fn blocksim_s4h_variant_sink_routes_to_active_outport_or_to_workspace() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear BAD_SINK_GAIN;
         new_system('m');
         add_block('simulink/Sources/Clock','m/Clk');
         add_block('simulink/Math Operations/Gain','m/G','Gain','2');
         add_block('simulink/Signal Routing/Variant Sink','m/VSink', ...
                   'VariantControls',{'K == 1','K == 2','K == 3'});
         add_block('simulink/Sinks/To Workspace','m/TW1','VariableName','y1','SaveFormat','Array');
         add_block('simulink/Sinks/To Workspace','m/TW2','VariableName','y2','SaveFormat','Array');
         add_block('simulink/Math Operations/Gain','m/BadG','Gain','BAD_SINK_GAIN');
         add_block('simulink/Sinks/To Workspace','m/TW3','VariableName','y3','SaveFormat','Array');
         add_line('m','Clk/1','G/1');
         add_line('m','G/1','VSink/1');
         add_line('m','VSink/1','TW1/1');
         add_line('m','VSink/2','TW2/1');
         add_line('m','VSink/3','BadG/1');
         add_line('m','BadG/1','TW3/1');
         set_param('m','FixedStep','0.5','StopTime','1');",
    );
    run(&mut e, "K = 1; out1 = sim('m');");
    holds(&mut e, "all(abs(out1.y1 - [0; 1; 2]) < 1e-12)");
    holds(&mut e, "~any(strcmp(out1.who, 'y2'))");
    holds(&mut e, "~any(strcmp(out1.who, 'y3'))");

    run(&mut e, "K = 2; out2 = sim('m');");
    holds(&mut e, "all(abs(out2.y2 - [0; 1; 2]) < 1e-12)");
    holds(&mut e, "~any(strcmp(out2.who, 'y1'))");
    holds(&mut e, "~any(strcmp(out2.who, 'y3'))");

    // Also test Variant Sink routing to root Outports and AllowZeroActiveVariantControls='on'.
    run(
        &mut e,
        "bdclose('all'); new_system('m2');
         add_block('simulink/Sources/Constant','m2/C','Value','9');
         add_block('simulink/Signal Routing/Variant Sink','m2/VSink', ...
                   'VariantControls',{'K == 1','K == 2'});
         add_block('simulink/Math Operations/Gain','m2/G1','Gain','2');
         add_block('simulink/Math Operations/Gain','m2/G2','Gain','3');
         add_block('simulink/Sinks/Out1','m2/Out1');
         add_block('simulink/Sinks/Out1','m2/Out2');
         add_line('m2','C/1','VSink/1');
         add_line('m2','VSink/1','G1/1'); add_line('m2','G1/1','Out1/1');
         add_line('m2','VSink/2','G2/1'); add_line('m2','G2/1','Out2/1');
         set_param('m2','SaveFormat','Array','FixedStep','0.5','StopTime','1');
         K = 2; out3 = sim('m2');",
    );
    holds(&mut e, "all(abs(out3.yout - 27) < 1e-12)");
    run(
        &mut e,
        "set_param('m2/VSink','AllowZeroActiveVariantControls','on');
         K = 99; out4 = sim('m2');",
    );
    holds(&mut e, "~any(strcmp(out4.who, 'yout'))");
}

// Source: Simulink Variant Subsystem reference + closed-form ODE step responses under ode45.
// Choice 1 (ORDER == 1): dy/dt = u - y, y(0) = 0, u = 1 => y(t) = 1 - exp(-t).
// Choice 2 (ORDER == 2): d^2y/dt^2 = u - y, y(0) = 0, y'(0) = 0, u = 1 => y(t) = 1 - cos(t).
#[test]
fn blocksim_s4h_variant_subsystem_with_continuous_integrators() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/U','Value','1');
         add_block('simulink/Ports & Subsystems/Variant Subsystem','m/Plant');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','U/1','Plant/1'); add_line('m','Plant/1','Out1/1');

         % Choice 1: 1st-order plant dy/dt = u - y
         add_block('simulink/Ports & Subsystems/Subsystem','m/Plant/FirstOrder','VariantControl','ORDER == 1');
         delete_line('m/Plant/FirstOrder','In1/1','Out1/1');
         add_block('simulink/Math Operations/Sum','m/Plant/FirstOrder/Sum','Inputs','|+-');
         add_block('simulink/Continuous/Integrator','m/Plant/FirstOrder/Int','InitialCondition','0');
         add_line('m/Plant/FirstOrder','In1/1','Sum/1');
         add_line('m/Plant/FirstOrder','Sum/1','Int/1');
         add_line('m/Plant/FirstOrder','Int/1','Sum/2');
         add_line('m/Plant/FirstOrder','Int/1','Out1/1');

         % Choice 2: 2nd-order plant d^2y/dt^2 = u - y
         add_block('simulink/Ports & Subsystems/Subsystem','m/Plant/SecondOrder','VariantControl','ORDER == 2');
         delete_line('m/Plant/SecondOrder','In1/1','Out1/1');
         add_block('simulink/Math Operations/Sum','m/Plant/SecondOrder/Sum','Inputs','|+-');
         add_block('simulink/Continuous/Integrator','m/Plant/SecondOrder/Int1','InitialCondition','0');
         add_block('simulink/Continuous/Integrator','m/Plant/SecondOrder/Int2','InitialCondition','0');
         add_line('m/Plant/SecondOrder','In1/1','Sum/1');
         add_line('m/Plant/SecondOrder','Sum/1','Int1/1');
         add_line('m/Plant/SecondOrder','Int1/1','Int2/1');
         add_line('m/Plant/SecondOrder','Int2/1','Sum/2');
         add_line('m/Plant/SecondOrder','Int2/1','Out1/1');

         set_param('m','Solver','ode45','RelTol','1e-7','AbsTol','1e-9','SaveFormat','Array','StopTime','2');",
    );
    run(&mut e, "ORDER = 1; out1 = sim('m');");
    holds(&mut e, "max(abs(out1.yout - (1 - exp(-out1.tout)))) < 1e-5");
    run(&mut e, "ORDER = 2; out2 = sim('m');");
    holds(&mut e, "max(abs(out2.yout - (1 - cos(out2.tout)))) < 1e-5");
}

// Source: Simulink Variant Subsystem reference (nested Variant Subsystems resolved outer-to-inner).
// Analytic: u = 2 -> OUT==1 & IN==1 gives 2*3 = 6; OUT==1 & IN==2 gives 2*7 = 14;
// OUT==2 & B_MODE==1 gives 2*10 = 20 (inactive inner Variant Subsystem referencing undefined
// variables is pruned before evaluation).
#[test]
fn blocksim_s4h_nested_variant_subsystems() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear B_MODE IN;
         new_system('m');
         add_block('simulink/Sources/Constant','m/U','Value','2');
         add_block('simulink/Ports & Subsystems/Variant Subsystem','m/Outer');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','U/1','Outer/1'); add_line('m','Outer/1','Out1/1');

         add_block('simulink/Ports & Subsystems/Variant Subsystem','m/Outer/InnerA','VariantControl','OUT == 1');
         add_block('simulink/Math Operations/Gain','m/Outer/InnerA/G3','Gain','3','VariantControl','IN == 1');
         add_block('simulink/Math Operations/Gain','m/Outer/InnerA/G7','Gain','7','VariantControl','IN == 2');

         add_block('simulink/Ports & Subsystems/Variant Subsystem','m/Outer/InnerB','VariantControl','OUT == 2');
         add_block('simulink/Math Operations/Gain','m/Outer/InnerB/G10','Gain','10','VariantControl','B_MODE == 1');
         add_block('simulink/Math Operations/Gain','m/Outer/InnerB/G12','Gain','12','VariantControl','B_MODE == 2');

         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');",
    );
    // B_MODE is undefined, yet OUT == 1 prunes InnerB before evaluating its controls.
    run(&mut e, "OUT = 1; IN = 1; out1 = sim('m');");
    holds(&mut e, "all(abs(out1.yout - 6) < 1e-12)");
    run(&mut e, "OUT = 1; IN = 2; out2 = sim('m');");
    holds(&mut e, "all(abs(out2.yout - 14) < 1e-12)");
    // IN is cleared, yet OUT == 2 prunes InnerA before evaluating its controls.
    run(&mut e, "clear IN; OUT = 2; B_MODE = 1; out3 = sim('m');");
    holds(&mut e, "all(abs(out3.yout - 20) < 1e-12)");
}

// Source: Simulink Variant Source / Sink / Subsystem reference (validation errors).
#[test]
fn blocksim_s4h_variant_source_sink_bad_controls_errors() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Signal Routing/Variant Source','m/VS');
         add_block('simulink/Signal Routing/Variant Sink','m/VK');",
    );
    // Malformed VariantControls literals and cell arrays fail cleanly.
    let e1 = error(&mut e, "set_param('m/VS','VariantControls','not_a_cell');");
    assert_contains(&e1, "VariantControls");
    let e2 = error(&mut e, "set_param('m/VS','VariantControls','{}');");
    assert_contains(&e2, "VariantControls");
    let e3 = error(&mut e, "set_param('m/VS','VariantControls','{''V == 1''');");
    assert_contains(&e3, "VariantControls");
    let e4 = error(&mut e, "set_param('m/VK','VariantControls',{1, 2});");
    assert_contains(&e4, "VariantControls");
    let e5 = error(
        &mut e,
        "set_param('m/VK','VariantControls',{'A == 1', ''});",
    );
    assert_contains(&e5, "VariantControls");

    // Invalid VariantControlMode fails at compile time naming the block.
    run(
        &mut e,
        "add_block('simulink/Sources/Constant','m/C1','Value','1');
         add_block('simulink/Sources/Constant','m/C2','Value','2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C1/1','VS/1');
         add_line('m','C2/1','VS/2');
         add_line('m','VS/1','VK/1');
         add_line('m','VK/1','Out1/1');
         set_param('m/VS','VariantControlMode','bogus');",
    );
    let e6 = error(&mut e, "V = 1; sim('m');");
    assert_contains(&e6, "m/VS");
    assert_contains(&e6, "VariantControlMode");

    // Non-scalar variant control expression fails naming the block.
    run(
        &mut e,
        "set_param('m/VS','VariantControlMode','expression','VariantControls',{'[1 2]','V == 2'});",
    );
    let e7 = error(&mut e, "V = 0; sim('m');");
    assert_contains(&e7, "m/VS");
    assert_contains(&e7, "finite scalar");

    // Mismatched port count inside a Variant Subsystem fails with a clear error.
    run(
        &mut e,
        "bdclose('all'); new_system('m2');
         add_block('simulink/Sources/Constant','m2/U','Value','1');
         add_block('simulink/Ports & Subsystems/Variant Subsystem','m2/VS');
         add_block('simulink/Sinks/Out1','m2/Out1');
         add_line('m2','U/1','VS/1'); add_line('m2','VS/1','Out1/1');
         add_block('simulink/Math Operations/Sum','m2/VS/TwoIn','Inputs','|++','VariantControl','M == 1');",
    );
    let e8 = error(&mut e, "M = 1; sim('m2');");
    assert_contains(&e8, "m2/VS");
    assert_contains(&e8, "2 input(s)");
    assert_contains(&e8, "expected 1 input(s)");
}
