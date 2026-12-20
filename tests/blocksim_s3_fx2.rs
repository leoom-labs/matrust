//! Block simulation stage 3, piece `fx2`: stage-1/2 API follow-ups from
//! `docs/ref/blocksim-s1-followups.md` (spec `docs/tasks/2026-12-15-blocksim3-fx2.md`).
//! Behaviour follows the public Simulink reference pages; expected values are
//! analytic closed forms named in each test's comment.
use matrust::{Array, Engine};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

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

/// Clock -> Gain K -> Out1 in model `m` with SaveFormat Array, FixedStep 0.5, StopTime 1.
fn clock_gain(e: &mut Engine) {
    run(
        e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','K');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Gain/1'); add_line('m','Gain/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');",
    );
}

// ----------------------------------------------------------------- Line 1
// Algebraic-loop warning id: must NOT reuse Simulink:Engine:InputNotConnected.
// Public Simulink docs do not publish a warning id for algebraic loops, so
// MatRust emits the matrust-namespaced id `MatRust:blocksim:AlgebraicLoop`.
#[test]
fn fx2_algebraic_loop_warning_id() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','+-');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','0.5');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Sum/1'); add_line('m','Sum/1','Gain/1');
         add_line('m','Gain/1','Sum/2'); add_line('m','Sum/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');
         lastwarn(''); out = sim('m'); [msg, id] = lastwarn;",
    );
    holds(&mut e, "strcmp(id, 'MatRust:blocksim:AlgebraicLoop')");
    holds(&mut e, "~strcmp(id, 'Simulink:Engine:InputNotConnected')");
    holds(&mut e, "max(abs(out.yout - out.tout/1.5)) <= 1e-12");
    // Turning off only MatRust:blocksim:AlgebraicLoop suppresses it without
    // suppressing Simulink:Engine:InputNotConnected on an unconnected input.
    let shown = printed(
        &mut e,
        "warning('off','MatRust:blocksim:AlgebraicLoop');
         lastwarn(''); sim('m');
         warning('on','MatRust:blocksim:AlgebraicLoop');",
    );
    assert!(!shown.contains("algebraic loop"), "{shown}");
    let shown2 = printed(
        &mut e,
        "add_block('simulink/Math Operations/Gain','m/Open');
         add_block('simulink/Sinks/Terminator','m/Term');
         add_line('m','Open/1','Term/1');
         warning('off','MatRust:blocksim:AlgebraicLoop');
         sim('m');
         warning('on','MatRust:blocksim:AlgebraicLoop');",
    );
    assert_contains(&shown2, "is not connected");
    assert!(!shown2.contains("algebraic loop"), "{shown2}");
    run(
        &mut e,
        "lastwarn(''); sim('m','AlgebraicLoopMsg','none'); [msg2, id2] = lastwarn;",
    );
    holds(&mut e, "strcmp(id2, 'Simulink:Engine:InputNotConnected')");
}

// ----------------------------------------------------------------- Line 2
// SimulationOutput and SimulationInput arrays: disp shows
// "1x2 SimulationOutput array" / "1x2 SimulationInput array" style and
// class() returns the class name (not 'struct').
#[test]
fn fx2_simulation_output_array_disp_and_class() {
    let mut e = Engine::default();
    clock_gain(&mut e);
    run(
        &mut e,
        "K = 1;
         a = Simulink.SimulationInput('m'); a = a.setVariable('K', 2);
         b = Simulink.SimulationInput('m'); b = b.setVariable('K', 7);
         ins = [a b];
         outs = sim(ins);",
    );
    holds(&mut e, "strcmp(class(outs), 'Simulink.SimulationOutput')");
    holds(&mut e, "isa(outs, 'Simulink.SimulationOutput')");
    holds(&mut e, "isobject(outs) && ~isstruct(outs)");
    holds(&mut e, "strcmp(class(ins), 'Simulink.SimulationInput')");
    holds(&mut e, "isa(ins, 'Simulink.SimulationInput')");
    holds(&mut e, "isobject(ins) && ~isstruct(ins)");

    let d_out = printed(&mut e, "disp(outs)");
    assert_contains(&d_out, "1x2 SimulationOutput array");
    assert!(!d_out.contains("struct array"), "{d_out}");
    assert!(!d_out.contains("MatRustHandle"), "{d_out}");

    let e_out = printed(&mut e, "outs");
    assert_contains(&e_out, "1x2 SimulationOutput array");
    assert!(!e_out.contains("struct array"), "{e_out}");

    let d_in = printed(&mut e, "disp(ins)");
    assert_contains(&d_in, "1x2 SimulationInput array");
    assert!(!d_in.contains("struct array"), "{d_in}");
    assert!(!d_in.contains("MatRustHandle"), "{d_in}");

    // 2x1 column array preserves shape in disp.
    let col_out = printed(&mut e, "outs_col = sim([a; b]); disp(outs_col)");
    assert_contains(&col_out, "2x1 SimulationOutput array");
    holds(
        &mut e,
        "isequal(size(outs_col), [2 1]) && strcmp(class(outs_col), 'Simulink.SimulationOutput')",
    );
}

// Indexed assignment `in(k) = ...` on SimulationInput arrays (creating,
// growing from 1x1, updating elements, reverse preallocation, rejecting bad rhs).
#[test]
fn fx2_simulation_input_indexed_assignment() {
    let mut e = Engine::default();
    clock_gain(&mut e);
    run(
        &mut e,
        "K = 1;
         for k = 1:3
             in(k) = Simulink.SimulationInput('m');
             in(k) = in(k).setVariable('K', k * 2);
         end
         outs = sim(in);",
    );
    holds(
        &mut e,
        "isequal(size(in), [1 3]) && strcmp(class(in), 'Simulink.SimulationInput')",
    );
    holds(
        &mut e,
        "isequal(size(outs), [1 3]) && strcmp(class(outs), 'Simulink.SimulationOutput')",
    );
    holds(&mut e, "isequal(outs(1).yout', [0 1 2])");
    holds(&mut e, "isequal(outs(2).yout', [0 2 4])");
    holds(&mut e, "isequal(outs(3).yout', [0 3 6])");
    // Growing from an existing scalar SimulationInput and updating element 1.
    run(
        &mut e,
        "s = Simulink.SimulationInput('m');
         s(1) = s(1).setVariable('K', 5);
         s(2) = Simulink.SimulationInput('m');
         s(2) = s(2).setVariable('K', 9);
         so = sim(s);",
    );
    holds(
        &mut e,
        "isequal(so(1).yout', [0 2.5 5]) && isequal(so(2).yout', [0 4.5 9])",
    );
    // Reverse preallocation `for k = 2:-1:1`.
    run(
        &mut e,
        "for k = 2:-1:1
             rev(k) = Simulink.SimulationInput('m');
             rev(k) = rev(k).setVariable('K', k * 10);
         end
         ro = sim(rev);",
    );
    holds(&mut e, "ro(1).yout(end) == 10 && ro(2).yout(end) == 20");
    // Assigning a non-SimulationInput value into the array is refused.
    let err = error(&mut e, "in(2) = 42;");
    assert_contains(&err, "Simulink.SimulationInput");
}

// ----------------------------------------------------------------- Line 3
// SimulationInput setVariable(..., 'Workspace', m): overrides a variable in
// the model workspace for one run only without mutating the model workspace.
#[test]
fn fx2_simulation_input_set_variable_workspace() {
    let mut e = Engine::default();
    clock_gain(&mut e);
    run(
        &mut e,
        "K = 100;
         w = get_param('m','ModelWorkspace');
         assignin(w, 'K', 4);
         plain = sim('m');",
    );
    // Model workspace K=4 shadows base K=100.
    holds(&mut e, "isequal(plain.yout', [0 2 4])");
    // setVariable with 'Workspace', 'm' overrides the model workspace for one run.
    run(
        &mut e,
        "in = Simulink.SimulationInput('m');
         in = in.setVariable('K', 9, 'Workspace', 'm');
         out = sim(in);",
    );
    holds(&mut e, "isequal(out.yout', [0 4.5 9])");
    holds(&mut e, "strcmp(in.Variables(1).Workspace, 'm')");
    // Neither the model workspace nor the base workspace was modified.
    holds(&mut e, "getVariable(w, 'K') == 4 && K == 100");
    // When both global-workspace and model-workspace overrides exist on one
    // SimulationInput, the model-workspace entry takes precedence over the
    // global-workspace entry; removing only the model-workspace entry falls
    // back to the global-workspace entry.
    run(
        &mut e,
        "in_both = in.setVariable('K', 50, 'Workspace', 'global-workspace');
         out_both = sim(in_both);
         in2 = in_both.removeVariable('K', 'Workspace', 'm');
         out2 = sim(in2);",
    );
    holds(&mut e, "isequal(out_both.yout', [0 4.5 9])");
    holds(
        &mut e,
        "numel(in2.Variables) == 1 && strcmp(in2.Variables(1).Workspace, 'global-workspace')",
    );
    holds(
        &mut e,
        "isequal(out2.yout', [0 25 50]) && getVariable(w, 'K') == 4 && K == 100",
    );
    // Unsupported data dictionary workspace is rejected explicitly.
    let err = error(&mut e, "in.setVariable('K', 1, 'Workspace', 'data.sldd');");
    assert_contains(&err, "sldd");
}

// SimulationInput PreSimFcn and PostSimFcn: function handles called with
// SimulationInput / SimulationOutput per the public doc pages.
#[test]
fn fx2_simulation_input_presim_and_postsim_fcn() {
    let mut e = Engine::default();
    clock_gain(&mut e);
    run(
        &mut e,
        "K = 1;
         in = Simulink.SimulationInput('m');
         in = in.setPreSimFcn(@(si) si.setVariable('K', 6).setModelParameter('StopTime', '2'));
         out = sim(in);",
    );
    holds(&mut e, "out.tout(end) == 2 && out.yout(end) == 12");
    holds(&mut e, "isa(in.PreSimFcn, 'function_handle')");
    // Direct property assignment and PostSimFcn returning a struct.
    run(
        &mut e,
        "in2 = Simulink.SimulationInput('m');
         in2.PreSimFcn = @(si) si.setVariable('K', 4);
         in2.PostSimFcn = @(o) struct('peak', max(o.yout), 'last_t', o.tout(end));
         out2 = sim(in2);",
    );
    holds(&mut e, "isa(out2, 'Simulink.SimulationOutput')");
    holds(&mut e, "out2.peak == 4 && out2.last_t == 1");
    holds(&mut e, "isa(in2.PostSimFcn, 'function_handle')");
    // PostSimFcn returning the SimulationOutput unchanged.
    run(
        &mut e,
        "in3 = Simulink.SimulationInput('m');
         in3 = setPostSimFcn(in3.setVariable('K', 3), @(o) o);
         out3 = sim(in3);",
    );
    holds(&mut e, "isequal(out3.yout', [0 1.5 3])");
    // Array of SimulationInput objects with distinct PreSimFcn / PostSimFcn.
    run(
        &mut e,
        "a = Simulink.SimulationInput('m');
         a = a.setPreSimFcn(@(si) si.setVariable('K', 2));
         a = a.setPostSimFcn(@(o) struct('endval', o.yout(end)));
         b = Simulink.SimulationInput('m');
         b = b.setPreSimFcn(@(si) si.setVariable('K', 5));
         b = b.setPostSimFcn(@(o) struct('endval', o.yout(end)));
         outs = sim([a b]);",
    );
    holds(
        &mut e,
        "outs(1).endval == 2 && outs(2).endval == 5 && strcmp(class(outs), 'Simulink.SimulationOutput')",
    );
    // Clearing with [] works; non-handle rejected; bad PreSimFcn return rejected.
    run(&mut e, "in2.PreSimFcn = []; in2.PostSimFcn = [];");
    holds(&mut e, "isempty(in2.PreSimFcn) && isempty(in2.PostSimFcn)");
    let err = error(&mut e, "in2.setPreSimFcn(123);");
    assert_contains(&err, "function handle");
    let err = error(
        &mut e,
        "bad = Simulink.SimulationInput('m'); bad = bad.setPreSimFcn(@(x) 5); sim(bad);",
    );
    assert_contains(&err, "Simulink.SimulationInput");
}

// Root Inport structure-without-time input (time = [] or time field omitted).
#[test]
fn fx2_root_inport_struct_without_time() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/In1','m/In1');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','2');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','In1/1','Gain/1'); add_line('m','Gain/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','2');",
    );
    // Structure with time = [] and fixed-step solver: one sample per step.
    run(
        &mut e,
        "s = struct(); s.time = []; s.signals.values = [1; 3; 5; 7; 9];
         out = sim('m','LoadExternalInput','on','ExternalInput','s');",
    );
    holds(&mut e, "isequal(out.yout', [2 6 10 14 18])");
    // Structure with time field omitted altogether; after final sample outputs 0.
    run(
        &mut e,
        "s2 = struct(); s2.signals.values = [2; 4; 6];
         out2 = sim('m','LoadExternalInput','on','ExternalInput','s2');",
    );
    holds(&mut e, "isequal(out2.yout', [4 8 12 0 0])");
    // Via SimulationInput.setExternalInput.
    run(
        &mut e,
        "in = Simulink.SimulationInput('m'); in = in.setExternalInput(s);
         out3 = sim(in);",
    );
    holds(&mut e, "isequal(out3.yout', [2 6 10 14 18])");
    // Discrete SampleTime on Inport works with a variable-step solver.
    run(
        &mut e,
        "set_param('m/In1','SampleTime','0.5');
         s4 = struct(); s4.time = []; s4.signals.values = [10; 20; 30; 40];
         out4 = sim('m','Solver','VariableStepDiscrete','FixedStep','auto','StopTime','1.5','LoadExternalInput','on','ExternalInput','s4');",
    );
    holds(&mut e, "isequal(out4.yout', [20 40 60 80])");
    // Inherited SampleTime with variable-step solver is rejected cleanly.
    run(&mut e, "set_param('m/In1','SampleTime','-1');");
    let err = error(
        &mut e,
        "sim('m','Solver','ode45','FixedStep','auto','LoadExternalInput','on','ExternalInput','s');",
    );
    assert_contains(&err, "SampleTime");
}

// ----------------------------------------------------------------- Line 4
// bs_unshadow: a cancelled sim must not leave a setVariable temp in globals.
#[test]
fn fx2_bs_unshadow_cancelled_sim_does_not_leave_global() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("eval_started");
    let marker_str = marker.to_string_lossy().replace('\'', "''");
    std::fs::write(
        dir.path().join("wait_cancel.m"),
        format!(
            "function v = wait_cancel()\n\
             fid = fopen('{marker_str}', 'w');\n\
             fclose(fid);\n\
             v = 0;\n\
             for i = 1:100000000\n\
                 v = v + 1;\n\
             end\n\
             end\n"
        ),
    )
    .unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    let cancel = e.cancellation();
    // Spawn a thread that sets cancel as soon as parameter evaluation begins.
    let marker_bg = marker.clone();
    let cancel_bg = cancel.clone();
    let waiter = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker_bg.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        cancel_bg.store(true, Ordering::SeqCst);
    });
    let res = e.execute(
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','1');
         add_block('simulink/Math Operations/Gain','m/G','Gain','wait_cancel()');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','G/1'); add_line('m','G/1','Out1/1');
         global K G;
         K = 1;
         in = Simulink.SimulationInput('m');
         in = in.setVariable('K', 99);
         in = in.setVariable('G', 77);
         sim(in);",
    );
    waiter.join().unwrap();
    assert!(marker.exists(), "wait_cancel.m did not run during sim(in)");
    assert!(res.is_err(), "expected sim(in) to be cancelled");
    cancel.store(false, Ordering::SeqCst);
    // Clear the local base bindings first so `global K G` re-binds directly
    // from `lng.globals` without base re-syncing over a leaked temp value.
    run(&mut e, "clear K G; global K G;");
    holds(&mut e, "K == 1 && isempty(G)");
    e.execute_script(
        "[gk, gempty] = read_globals();
         function [gk, gempty] = read_globals()
             global K G;
             gk = K;
             gempty = isempty(G);
         end",
    )
    .unwrap();
    holds(&mut e, "gk == 1 && gempty == 1");
}

// ----------------------------------------------------------------- Line 5
// State-Space with m = 2 inputs refuses a scalar input (dimension error,
// public State-Space doc: no scalar expansion).
#[test]
fn fx2_state_space_two_inputs_refuses_scalar() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/U','Value','1');
         add_block('simulink/Continuous/State-Space','m/SS', ...
             'A','-1','B','[1 2]','C','1','D','[3 4]');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','U/1','SS/1'); add_line('m','SS/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');",
    );
    let err = error(&mut e, "sim('m');");
    assert_contains(&err, "input width is 1");
    assert_contains(&err, "2");
    // Empty A (pure feedthrough D = [3 4], m = 2) also refuses scalar input.
    run(
        &mut e,
        "set_param('m/SS','A','[]','B','[]','C','[]','D','[3 4]','InitialCondition','[]');",
    );
    let err2 = error(&mut e, "sim('m');");
    assert_contains(&err2, "input width is 1");
    // A 2-element input works and matches y = 3*1 + 4*2 = 11.
    run(&mut e, "set_param('m/U','Value','[1 2]'); out = sim('m');");
    holds(&mut e, "all(abs(out.yout - 11) < 1e-12)");
}

// ----------------------------------------------------------------- Line 6
// get_param SortedOrder / Priority readable after ('SimulationCommand','update').
#[test]
fn fx2_get_param_sorted_order_and_priority() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/C1','Value','1');
         add_block('simulink/Math Operations/Gain','m/G1','Gain','2');
         add_block('simulink/Sinks/Out1','m/O1');
         add_block('simulink/Sources/Constant','m/C2','Value','3');
         add_block('simulink/Math Operations/Gain','m/G2','Gain','4');
         add_block('simulink/Sinks/Out1','m/O2');
         add_line('m','C1/1','G1/1'); add_line('m','G1/1','O1/1');
         add_line('m','C2/1','G2/1'); add_line('m','G2/1','O2/1');",
    );
    // Before update: model SortedOrder defaults to 'off', block SortedOrder is ''.
    holds(&mut e, "strcmp(get_param('m','SortedOrder'), 'off')");
    holds(&mut e, "isempty(get_param('m/G1','SortedOrder'))");
    holds(&mut e, "isempty(get_param('m','SortedList'))");
    // Model SortedOrder toggle.
    run(&mut e, "set_param('m','SortedOrder','on');");
    holds(&mut e, "strcmp(get_param('m','SortedOrder'), 'on')");
    // After update: SortedOrder on blocks reports '0:<index>' respecting data deps.
    run(&mut e, "set_param('m','SimulationCommand','update');");
    run(
        &mut e,
        "sc1 = get_param('m/C1','SortedOrder');
         sg1 = get_param('m/G1','SortedOrder');
         so1 = get_param('m/O1','SortedOrder');
         sg2 = get_param('m/G2','SortedOrder');
         sl = get_param('m','SortedList');",
    );
    holds(
        &mut e,
        "strncmp(sc1, '0:', 2) && strncmp(sg1, '0:', 2) && strncmp(so1, '0:', 2)",
    );
    holds(
        &mut e,
        "str2double(sc1(3:end)) < str2double(sg1(3:end)) && str2double(sg1(3:end)) < str2double(so1(3:end))",
    );
    holds(&mut e, "str2double(sg1(3:end)) < str2double(sg2(3:end))");
    holds(&mut e, "numel(sl) == 6");
    // Setting Priority on chain 2 lower than chain 1 moves G2 ahead of G1 after update.
    run(
        &mut e,
        "set_param('m/C2','Priority','1'); set_param('m/G2','Priority','1');
         set_param('m/C1','Priority','2'); set_param('m/G1','Priority','2');
         set_param('m','SimulationCommand','update');",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/G2','Priority'), '1') && strcmp(get_param('m/G1','Priority'), '2')",
    );
    run(
        &mut e,
        "sg1_p = get_param('m/G1','SortedOrder');
         sg2_p = get_param('m/G2','SortedOrder');",
    );
    holds(
        &mut e,
        "str2double(sg2_p(3:end)) < str2double(sg1_p(3:end))",
    );
}

// ----------------------------------------------------------------- Line 7
// Stop Simulation block in variable-step (ode45) stops at the hit with no
// extra interval.
#[test]
fn fx2_stop_simulation_varstep_ode45() {
    let mut e = Engine::default();
    // 1. Step time hit at t = 0.5 with Integrator (x' = 1, x(0) = 0) under ode45.
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','1');
         add_block('simulink/Continuous/Integrator','m/Int');
         add_block('simulink/Sources/Step','m/S','Time','0.5');
         add_block('simulink/Sinks/Stop Simulation','m/Stop');
         add_block('simulink/Sinks/Out1','m/Y');
         add_line('m','C/1','Int/1'); add_line('m','Int/1','Y/1');
         add_line('m','S/1','Stop/1');
         set_param('m','Solver','ode45','StopTime','2','SaveFormat','Array');
         out = sim('m');",
    );
    holds(
        &mut e,
        "abs(out.tout(end) - 0.5) < 1e-12 && abs(out.yout(end) - 0.5) < 1e-9",
    );
    // 2. Continuous state crossing x >= 0.5 via Relational Operator (zero-crossing
    //    located inside ode45): stops right at t = 0.5, no extra interval.
    run(
        &mut e,
        "delete_line('m','S/1','Stop/1'); delete_block('m/S');
         add_block('simulink/Sources/Constant','m/Thr','Value','0.5');
         add_block('simulink/Logic and Bit Operations/Relational Operator','m/Rel','Operator','>=');
         add_line('m','Int/1','Rel/1'); add_line('m','Thr/1','Rel/2');
         add_line('m','Rel/1','Stop/1');
         out_zc = sim('m','MaxStep','0.2');",
    );
    holds(
        &mut e,
        "abs(out_zc.tout(end) - 0.5) < 1e-6 && abs(out_zc.yout(end) - 0.5) < 1e-6",
    );
    // 3. Without zero crossings, still stops at the first major step >= 0.5
    //    (does not run an extra solver call to StopTime = 2).
    run(
        &mut e,
        "out_nozc = sim('m','ZeroCrossControl','DisableAll','MaxStep','0.2');",
    );
    holds(
        &mut e,
        "out_nozc.tout(end) >= 0.5 && out_nozc.tout(end) <= 0.75",
    );
}

// ----------------------------------------------------------------- Line 8
// Goto/From tag visibility (local / scoped / global with Goto Tag Visibility)
// enforced across subsystems.
#[test]
fn fx2_goto_from_tag_visibility_across_subsystems() {
    let mut e = Engine::default();
    // 1. Local tag in Sub1 is NOT visible to From in Sub2 or root.
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Ports & Subsystems/Subsystem','m/Sub1');
         delete_line('m/Sub1','In1/1','Out1/1');
         delete_block('m/Sub1/In1'); delete_block('m/Sub1/Out1');
         add_block('simulink/Sources/Constant','m/Sub1/C','Value','10');
         add_block('simulink/Signal Routing/Goto','m/Sub1/G','GotoTag','sig','TagVisibility','local');
         add_line('m/Sub1','C/1','G/1');
         add_block('simulink/Ports & Subsystems/Subsystem','m/Sub2');
         delete_line('m/Sub2','In1/1','Out1/1');
         delete_block('m/Sub2/In1');
         add_block('simulink/Signal Routing/From','m/Sub2/F','GotoTag','sig');
         add_line('m/Sub2','F/1','Out1/1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Sub2/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');",
    );
    let err = error(&mut e, "sim('m');");
    assert_contains(&err, "local");

    // 2. Global tag crosses from Sub1 to Sub2.
    run(
        &mut e,
        "set_param('m/Sub1/G','TagVisibility','global'); out = sim('m');",
    );
    holds(&mut e, "all(out.yout == 10)");

    // 3. Scoped tag without Goto Tag Visibility fails; adding Goto Tag Visibility
    //    at root makes Sub1's scoped tag visible in Sub2.
    run(&mut e, "set_param('m/Sub1/G','TagVisibility','scoped');");
    let err = error(&mut e, "sim('m');");
    assert_contains(&err, "Goto Tag Visibility");
    run(
        &mut e,
        "add_block('simulink/Signal Routing/Goto Tag Visibility','m/V','GotoTag','sig');
         out = sim('m');",
    );
    holds(&mut e, "all(out.yout == 10)");

    // 4. Moving Goto Tag Visibility into Sub1 hides it from sibling Sub2,
    //    while still allowing a nested Sub1/Inner From to see it.
    run(
        &mut e,
        "delete_block('m/V');
         add_block('simulink/Signal Routing/Goto Tag Visibility','m/Sub1/V','GotoTag','sig');",
    );
    let err = error(&mut e, "sim('m');");
    assert_contains(&err, "Goto Tag Visibility");
    run(
        &mut e,
        "delete_line('m','Sub2/1','Out1/1'); delete_block('m/Sub2');
         add_block('simulink/Ports & Subsystems/Subsystem','m/Sub1/Inner');
         delete_line('m/Sub1/Inner','In1/1','Out1/1');
         delete_block('m/Sub1/Inner/In1');
         add_block('simulink/Signal Routing/From','m/Sub1/Inner/F','GotoTag','sig');
         add_line('m/Sub1/Inner','F/1','Out1/1');
         add_block('simulink/Sinks/Out1','m/Sub1/Out1');
         add_line('m/Sub1','Inner/1','Out1/1');
         add_line('m','Sub1/1','Out1/1');
         out = sim('m');",
    );
    holds(&mut e, "all(out.yout == 10)");

    // 5. Two independent local tags with the SAME name in sibling subsystems
    //    do NOT conflict: Sub1 sees 10, Sub2 sees 20.
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Ports & Subsystems/Subsystem','m/S1');
         delete_line('m/S1','In1/1','Out1/1'); delete_block('m/S1/In1');
         add_block('simulink/Sources/Constant','m/S1/C','Value','10');
         add_block('simulink/Signal Routing/Goto','m/S1/G','GotoTag','x','TagVisibility','local');
         add_block('simulink/Signal Routing/From','m/S1/F','GotoTag','x');
         add_line('m/S1','C/1','G/1'); add_line('m/S1','F/1','Out1/1');
         add_block('simulink/Ports & Subsystems/Subsystem','m/S2');
         delete_line('m/S2','In1/1','Out1/1'); delete_block('m/S2/In1');
         add_block('simulink/Sources/Constant','m/S2/C','Value','20');
         add_block('simulink/Signal Routing/Goto','m/S2/G','GotoTag','x','TagVisibility','local');
         add_block('simulink/Signal Routing/From','m/S2/F','GotoTag','x');
         add_line('m/S2','C/1','G/1'); add_line('m/S2','F/1','Out1/1');
         add_block('simulink/Sinks/Out1','m/O1');
         add_block('simulink/Sinks/Out1','m/O2');
         add_line('m','S1/1','O1/1'); add_line('m','S2/1','O2/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');
         out = sim('m');",
    );
    holds(
        &mut e,
        "all(out.yout(:,1) == 10) && all(out.yout(:,2) == 20)",
    );

    // 6. Disjoint scoped tags with the same name in S1 and S2 also work independently.
    run(
        &mut e,
        "set_param('m/S1/G','TagVisibility','scoped');
         set_param('m/S2/G','TagVisibility','scoped');
         add_block('simulink/Signal Routing/Goto Tag Visibility','m/S1/V','GotoTag','x');
         add_block('simulink/Signal Routing/Goto Tag Visibility','m/S2/V','GotoTag','x');
         out = sim('m');",
    );
    holds(
        &mut e,
        "all(out.yout(:,1) == 10) && all(out.yout(:,2) == 20)",
    );

    // 7. Scoped Goto at root with Goto Tag Visibility LOWER (inside a child) fails.
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','5');
         add_block('simulink/Signal Routing/Goto','m/G','GotoTag','t','TagVisibility','scoped');
         add_line('m','C/1','G/1');
         add_block('simulink/Ports & Subsystems/Subsystem','m/Sub');
         delete_line('m/Sub','In1/1','Out1/1'); delete_block('m/Sub/In1');
         add_block('simulink/Signal Routing/Goto Tag Visibility','m/Sub/V','GotoTag','t');
         add_block('simulink/Signal Routing/From','m/Sub/F','GotoTag','t');
         add_line('m/Sub','F/1','Out1/1');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Sub/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');",
    );
    let err = error(&mut e, "sim('m');");
    assert_contains(&err, "Goto Tag Visibility");
}

/// set_param with several pairs is all or nothing: a bad later pair leaves the
/// earlier pairs unapplied (the Block Parameters dialog sends one call).
#[test]
fn fx2_set_param_pairs_roll_back_on_a_bad_pair() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('rb'); add_block('simulink/Math Operations/Gain','rb/G'); \
         set_param('rb','Dirty','off');",
    );
    let err = error(
        &mut e,
        "set_param('rb/G','Gain','3','Position',[10 20 60 70],'NoSuchParam','1')",
    );
    assert!(err.contains("NoSuchParam"), "{err}");
    holds(&mut e, "strcmp(get_param('rb/G','Gain'), '1')");
    holds(
        &mut e,
        "~isequal(get_param('rb/G','Position'), [10 20 60 70])",
    );
    holds(&mut e, "strcmp(get_param('rb','Dirty'), 'off')");
    // A bad model pair after a good one also rolls back.
    let before = printed(&mut e, "disp(get_param('rb','StopTime'))");
    error(
        &mut e,
        "set_param('rb','StopTime','7','NoSuchModelParam','1')",
    );
    assert_eq!(printed(&mut e, "disp(get_param('rb','StopTime'))"), before);
    // All good pairs apply.
    run(
        &mut e,
        "set_param('rb/G','Gain','4','Position',[10 20 60 70])",
    );
    holds(&mut e, "strcmp(get_param('rb/G','Gain'), '4')");
    holds(
        &mut e,
        "isequal(get_param('rb/G','Position'), [10 20 60 70])",
    );
}
