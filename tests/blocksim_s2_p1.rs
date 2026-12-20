//! Block simulation stage 2, piece `p1`: subsystems (virtual, atomic,
//! enabled, triggered, enabled and triggered), their Enable / Trigger /
//! Action ports and masked parameters, through the model API (new_system,
//! add_block, set_param, add_line, sim). Behaviour follows the public block
//! reference pages (https://www.mathworks.com/help/simulink/slref/subsystem.html,
//! enabledsubsystem.html, triggeredsubsystem.html, enable.html, trigger.html);
//! expected values are the closed forms named in each test's comment.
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

/// Model `m`: `src` (a library path with dialog values) -> subsystem `sub`
/// (a library path) -> Out1, saved as an array.
fn model(e: &mut Engine, src: &str, sub: &str) {
    run(
        e,
        &format!(
            "bdclose('all'); new_system('m');
             add_block({src});
             add_block('simulink/Ports & Subsystems/{sub}','m/Sub');
             add_block('simulink/Sinks/Out1','m/Out1');
             add_line('m','Src/1','Sub/1');
             add_line('m','Sub/1','Out1/1');
             set_param('m','SaveFormat','Array');"
        ),
    );
}

/// Replaces the In1 -> Out1 line of `m/Sub` by In1 -> `block` -> Out1.
fn inside(e: &mut Engine, block: &str, args: &str) {
    run(
        e,
        &format!(
            "delete_line('m/Sub','In1/1','Out1/1');
             add_block('{block}','m/Sub/B'{args});
             add_line('m/Sub','In1/1','B/1');
             add_line('m/Sub','B/1','Out1/1');"
        ),
    );
}

/// Runs `m` at a fixed step of 0.5 to `stop` with `solver`.
fn sim(e: &mut Engine, solver: &str, stop: &str) {
    run(
        e,
        &format!(
            "out = sim('m','Solver','{solver}','FixedStep','0.5','StopTime','{stop}'); t = out.tout; y = out.yout;"
        ),
    );
}

/// y at time `at` equals `v`.
fn y_at(e: &mut Engine, at: f64, v: f64) {
    holds(e, &format!("abs(y(abs(t - {at}) < 1e-9) - ({v})) < 1e-9"));
}

const CONST2: &str = "'simulink/Sources/Constant','m/Src','Value','2'";
const CONST1: &str = "'simulink/Sources/Constant','m/Src','Value','1'";
const CLOCK: &str = "'simulink/Sources/Clock','m/Src'";

/// A 0/1 pulse into the control port `port` of m/Sub: on for the first
/// half of each `period`.
fn pulse(e: &mut Engine, port: &str, period: &str) {
    run(
        e,
        &format!(
            "add_block('simulink/Sources/Pulse Generator','m/P','Period','{period}','PulseWidth','50');
             add_line('m','P/1','Sub/{port}');"
        ),
    );
}

#[test]
fn subsystem_virtual_nested_gains_are_flattened() {
    // 2 * 3 * 5 = 30 through a subsystem inside a subsystem (closed form).
    let mut e = Engine::default();
    model(&mut e, CONST2, "Subsystem");
    inside(&mut e, "simulink/Math Operations/Gain", ",'Gain','3'");
    run(
        &mut e,
        "add_block('simulink/Ports & Subsystems/Subsystem','m/Sub/Inner');
         delete_line('m/Sub','B/1','Out1/1');
         add_line('m/Sub','B/1','Inner/1');
         add_line('m/Sub','Inner/1','Out1/1');
         delete_line('m/Sub/Inner','In1/1','Out1/1');
         add_block('simulink/Math Operations/Gain','m/Sub/Inner/G5');
         set_param('m/Sub/Inner/G5','Gain','5');
         add_line('m/Sub/Inner','In1/1','G5/1');
         add_line('m/Sub/Inner','G5/1','Out1/1');",
    );
    holds(&mut e, "strcmp(get_param('m/Sub/Inner/G5','Gain'),'5')");
    holds(
        &mut e,
        "strcmp(get_param('m/Sub/Inner/G5','Parent'),'m/Sub/Inner')",
    );
    sim(&mut e, "ode1", "1");
    holds(&mut e, "all(abs(y - 30) < 1e-12)");
}

#[test]
fn subsystem_paths_and_deletion_edges() {
    // A block that is not a subsystem cannot hold blocks; deleting a
    // subsystem deletes its contents.
    let mut e = Engine::default();
    model(&mut e, CONST2, "Subsystem");
    let err = error(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/Src/G')",
    );
    assert_contains(&err, "is not a system that can hold blocks");
    run(&mut e, "ph = get_param('m/Sub','PortHandles');");
    holds(&mut e, "numel(ph.Inport) == 1");
    run(&mut e, "delete_block('m/Sub');");
    let err = error(&mut e, "get_param('m/Sub/In1','Port')");
    assert_contains(&err, "m/Sub/In1");
}

#[test]
fn atomic_subsystem_integrates_a_constant() {
    // Integrator of a constant 1 from 0: y(t) = t (closed form).
    let mut e = Engine::default();
    model(&mut e, CONST1, "Atomic Subsystem");
    inside(&mut e, "simulink/Continuous/Integrator", "");
    holds(
        &mut e,
        "strcmp(get_param('m/Sub','TreatAsAtomicUnit'),'on')",
    );
    sim(&mut e, "ode4", "3");
    holds(&mut e, "all(abs(y - t) < 1e-12)");
}

#[test]
fn atomic_subsystem_duplicate_inner_name_is_refused() {
    // Names are unique within one system, not across systems.
    let mut e = Engine::default();
    model(&mut e, CONST1, "Atomic Subsystem");
    let err = error(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/Sub/In1')",
    );
    assert_contains(&err, "already exists in 'm/Sub'");
    run(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/In1');",
    );
}

#[test]
fn enabled_subsystem_holds_states_and_output_while_disabled() {
    // Enable on [0,2) and [4,6): integrator of 1 with held states.
    // y(1) = 1; at t = 2..4 the output holds y(1.5) = 1.5; x stays 2, so
    // y(5) = 2 + (5 - 4) = 3 (closed form).
    let mut e = Engine::default();
    model(&mut e, CONST1, "Enabled Subsystem");
    inside(&mut e, "simulink/Continuous/Integrator", "");
    pulse(&mut e, "Enable", "4");
    sim(&mut e, "ode4", "6");
    y_at(&mut e, 1., 1.);
    y_at(&mut e, 3., 1.5);
    y_at(&mut e, 5., 3.);
}

#[test]
fn enabled_subsystem_resets_states_and_output() {
    // StatesWhenEnabling 'reset': x restarts from 0 at t = 4, so y(5) = 1;
    // OutputWhenDisabled 'reset' with InitialOutput 7: y(3) = 7.
    let mut e = Engine::default();
    model(&mut e, CONST1, "Enabled Subsystem");
    inside(&mut e, "simulink/Continuous/Integrator", "");
    pulse(&mut e, "Enable", "4");
    run(
        &mut e,
        "set_param('m/Sub/Enable','StatesWhenEnabling','reset');
         set_param('m/Sub/Out1','OutputWhenDisabled','reset','InitialOutput','7');",
    );
    sim(&mut e, "ode4", "6");
    y_at(&mut e, 1., 1.);
    y_at(&mut e, 3., 7.);
    y_at(&mut e, 5., 1.);
    run(
        &mut e,
        "set_param('m/Sub/Enable','StatesWhenEnabling','sometimes');",
    );
    let err = error(&mut e, "sim('m','StopTime','1');");
    assert_contains(&err, "StatesWhenEnabling must be 'held' or 'reset'");
}

#[test]
fn triggered_subsystem_samples_on_rising_edges() {
    // Trigger = pulse of period 2 (high on [0,1)): rising edges at 2 and 4
    // (no trigger on the first evaluation), so y = 10 * clock sampled there.
    let mut e = Engine::default();
    model(&mut e, CLOCK, "Triggered Subsystem");
    inside(&mut e, "simulink/Math Operations/Gain", ",'Gain','10'");
    pulse(&mut e, "Trigger", "2");
    sim(&mut e, "ode1", "5");
    y_at(&mut e, 1., 0.);
    y_at(&mut e, 3., 20.);
    y_at(&mut e, 4.5, 40.);
}

#[test]
fn triggered_subsystem_falling_and_either_edges() {
    // Falling edges at 1 and 3: y(2) = 10, y(3.5) = 30; either: also 2.
    let mut e = Engine::default();
    model(&mut e, CLOCK, "Triggered Subsystem");
    inside(&mut e, "simulink/Math Operations/Gain", ",'Gain','10'");
    pulse(&mut e, "Trigger", "2");
    run(
        &mut e,
        "set_param('m/Sub/Trigger','TriggerType','falling');",
    );
    sim(&mut e, "ode1", "4");
    y_at(&mut e, 0.5, 0.);
    y_at(&mut e, 2., 10.);
    y_at(&mut e, 3.5, 30.);
    run(&mut e, "set_param('m/Sub/Trigger','TriggerType','either');");
    sim(&mut e, "ode1", "4");
    y_at(&mut e, 1.5, 10.);
    y_at(&mut e, 2.5, 20.);
}

#[test]
fn triggered_subsystem_refuses_continuous_states() {
    // The reference page: a triggered subsystem holds no continuous states.
    let mut e = Engine::default();
    model(&mut e, CONST1, "Triggered Subsystem");
    inside(&mut e, "simulink/Continuous/Integrator", "");
    pulse(&mut e, "Trigger", "2");
    let err = error(&mut e, "sim('m','StopTime','1');");
    assert_contains(
        &err,
        "continuous states cannot run inside a triggered subsystem",
    );
    run(
        &mut e,
        "set_param('m/Sub/Trigger','TriggerType','function-call');",
    );
    // stage 2 p2: function-call triggers run, but only from a Function-Call Generator.
    let err = error(&mut e, "sim('m','StopTime','1');");
    assert_contains(&err, "must be driven by a Function-Call Generator");
}

#[test]
fn enabled_and_triggered_subsystem_needs_both() {
    // Enable = step at 3; rising trigger edges at 2, 4: only t = 4 fires,
    // so y(3) = 0 and y(5) = 10 * 4 (closed form).
    let mut e = Engine::default();
    model(&mut e, CLOCK, "Enabled and Triggered Subsystem");
    inside(&mut e, "simulink/Math Operations/Gain", ",'Gain','10'");
    pulse(&mut e, "Trigger", "2");
    run(
        &mut e,
        "add_block('simulink/Sources/Step','m/E','Time','3');
         add_line('m','E/1','Sub/Enable');",
    );
    run(&mut e, "ph = get_param('m/Sub','PortHandles');");
    // Stage 2 q3: the Enable and Trigger ports are listed apart.
    holds(
        &mut e,
        "numel(ph.Inport) == 1 && numel(ph.Enable) == 1 && numel(ph.Trigger) == 1",
    );
    sim(&mut e, "ode1", "5");
    y_at(&mut e, 3., 0.);
    y_at(&mut e, 5., 40.);
}

#[test]
fn enabled_and_triggered_subsystem_unconnected_enable_never_runs() {
    // An unconnected enable input reads 0: the contents never run and the
    // output stays at InitialOutput (0).
    let mut e = Engine::default();
    model(&mut e, CLOCK, "Enabled and Triggered Subsystem");
    inside(&mut e, "simulink/Math Operations/Gain", ",'Gain','10'");
    pulse(&mut e, "Trigger", "2");
    run(&mut e, "warning('off','all');");
    sim(&mut e, "ode1", "5");
    holds(&mut e, "all(y == 0)");
}

#[test]
fn enable_port_adds_an_input_wired_by_handle() {
    // The Enable block adds the subsystem's last input; wiring a step at 1
    // to it by port handle: integrator of 1 enabled from t = 1, y(3) = 2.
    let mut e = Engine::default();
    model(&mut e, CONST1, "Subsystem");
    inside(&mut e, "simulink/Continuous/Integrator", "");
    run(
        &mut e,
        "add_block('simulink/Ports & Subsystems/Enable','m/Sub/En');
         add_block('simulink/Sources/Step','m/E','Time','1');
         ph = get_param('m/Sub','PortHandles'); pe = get_param('m/E','PortHandles');
         add_line('m', pe.Outport(1), ph.Enable);",
    );
    // Stage 2 q3: the Enable port is listed under .Enable, not .Inport.
    holds(&mut e, "numel(ph.Inport) == 1 && numel(ph.Enable) == 1");
    sim(&mut e, "ode4", "3");
    y_at(&mut e, 0.5, 0.);
    y_at(&mut e, 3., 2.);
    run(&mut e, "delete_block('m/Sub/En');");
    run(&mut e, "ph = get_param('m/Sub','PortHandles');");
    holds(&mut e, "numel(ph.Inport) == 1");
}

#[test]
fn enable_trigger_action_ports_outside_a_subsystem_are_refused() {
    // Port blocks work only inside a subsystem; an Action Port needs an If or
    // Switch Case driver, which is not supported yet.
    let mut e = Engine::default();
    model(&mut e, CONST1, "Subsystem");
    run(
        &mut e,
        "add_block('simulink/Ports & Subsystems/Enable','m/En');",
    );
    let err = error(&mut e, "sim('m','StopTime','1');");
    assert_contains(&err, "works only inside a subsystem");
    run(
        &mut e,
        "delete_block('m/En');
         add_block('simulink/Ports & Subsystems/Action Port','m/Sub/Act');",
    );
    let err = error(&mut e, "sim('m','StopTime','1');");
    assert_contains(&err, "If or Switch Case");
}

#[test]
fn masked_parameters_mask_variables_and_init_code() {
    // k = 4 from the mask dialog shadows the base k = 100; init code
    // k2 = k*2 gives a gain of k2 + 1 = 9, so y = 2 * 9 = 18.
    let mut e = Engine::default();
    model(&mut e, CONST2, "Subsystem");
    inside(&mut e, "simulink/Math Operations/Gain", ",'Gain','k2+1'");
    run(
        &mut e,
        "k = 100; k2 = -1;
         set_param('m/Sub','Mask','on','MaskVariables','k=@1;','MaskValueString','4', ...
                   'MaskInitialization','k2 = k*2;');",
    );
    sim(&mut e, "ode1", "1");
    holds(&mut e, "all(abs(y - 18) < 1e-12)");
    // Without the mask the base values apply: 2 * (k2 + 1) = 0.
    run(&mut e, "set_param('m/Sub','Mask','off');");
    sim(&mut e, "ode1", "1");
    holds(&mut e, "all(y == 0)");
}

#[test]
fn masked_parameters_bad_value_and_init_code_errors() {
    let mut e = Engine::default();
    model(&mut e, CONST2, "Subsystem");
    inside(&mut e, "simulink/Math Operations/Gain", ",'Gain','k'");
    run(
        &mut e,
        "set_param('m/Sub','Mask','on','MaskVariables','k=@1;','MaskValueString','no_such_var__');",
    );
    let err = error(&mut e, "sim('m','StopTime','1');");
    assert_contains(
        &err,
        "mask parameter 'k' ('no_such_var__') cannot be evaluated",
    );
    run(
        &mut e,
        "set_param('m/Sub','MaskValueString','3','MaskInitialization','if k > 1, disp(k), end');",
    );
    let err = error(&mut e, "sim('m','StopTime','1');");
    assert_contains(&err, "assignments 'name = expression' only");
}
