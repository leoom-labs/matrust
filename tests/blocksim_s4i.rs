//! Block simulation stage 4 piece s4i: `Model` (`ModelReference`) block with
//! isolated model workspaces and per-instance `ParameterArgumentNames` /
//! `ParameterArgumentValues`.
//!
//! Behaviour follows the public Simulink reference pages:
//! - https://www.mathworks.com/help/simulink/slref/model.html
//! - https://www.mathworks.com/help/simulink/ug/parameterize-instances-of-a-reusable-referenced-model.html
//!
//! Expected numerical outputs are closed-form analytic solutions (cited above
//! each test) and exact pre-save vs post-reload `.slx`/`.mrsim` comparisons.
use matrust::{Array, Engine};
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn values(e: &mut Engine, expression: &str) -> Vec<f64> {
    run(e, &format!("value__ = double({expression});"));
    match e.array("value__") {
        Some(Array::Numeric(m)) => m.data().to_vec(),
        other => panic!("{expression} is not numeric ({other:?})"),
    }
}

fn assert_contains(text: &str, part: &str) {
    assert!(text.contains(part), "'{part}' not in: {text}");
}

fn assert_opc_valid(path: &Path) {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tool/slx-opc-check.py");
    assert!(
        script.is_file(),
        "missing validator at {}",
        script.display()
    );
    let python = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(python)
        .arg(&script)
        .arg(path)
        .output()
        .unwrap_or_else(|e| panic!("failed to invoke {python} {}: {e}", script.display()));
    assert!(
        out.status.success(),
        "slx-opc-check failed on {}:\nstdout:\n{}\nstderr:\n{}",
        path.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

// Source: Simulink Model block reference + first-order LTI unit-step response.
// Analytic: G(s) = 1/(s+1), u(t) = 1 for t >= 0 => y(t) = 1 - exp(-t).
#[test]
fn blocksim_s4i_basic_referenced_model_continuous_plant() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         new_system('plant');
         add_block('simulink/Sources/In1', 'plant/In1');
         add_block('simulink/Continuous/Transfer Fcn', 'plant/TF', ...
             'Numerator', '[1]', 'Denominator', '[1 1]');
         add_block('simulink/Sinks/Out1', 'plant/Out1');
         add_line('plant', 'In1/1', 'TF/1');
         add_line('plant', 'TF/1', 'Out1/1');

         new_system('top');
         add_block('simulink/Sources/Step', 'top/Step', 'Time', '0', 'Before', '0', 'After', '1');
         add_block('simulink/Ports & Subsystems/Model', 'top/PlantRef', 'ModelName', 'plant');
         add_block('simulink/Sinks/Out1', 'top/Out1');
         add_line('top', 'Step/1', 'PlantRef/1');
         add_line('top', 'PlantRef/1', 'Out1/1');
         set_param('top', 'Solver', 'ode45', 'StopTime', '4', ...
             'RelTol', '1e-7', 'AbsTol', '1e-9', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    holds(
        &mut e,
        "strcmp(get_param('top/PlantRef', 'ModelName'), 'plant')",
    );
    holds(
        &mut e,
        "strcmp(get_param('top/PlantRef', 'ModelNameDialog'), 'plant')",
    );
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout");
    assert!(t.len() >= 5 && t.len() == y.len());
    for (&ti, &yi) in t.iter().zip(&y) {
        let exact = 1.0 - (-ti).exp();
        assert!(
            (yi - exact).abs() < 1e-5,
            "at t={ti}: got {yi}, expected {exact}"
        );
    }
}

// Source: Simulink Model block reference (reusable model instances keep separate states).
// Analytic: integral of 1 is t, integral of 3 is 3*t on [0, 3].
#[test]
fn blocksim_s4i_multiple_instances_independent_states() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         new_system('plant');
         add_block('simulink/Sources/In1', 'plant/In1');
         add_block('simulink/Continuous/Integrator', 'plant/Int', 'InitialCondition', '0');
         add_block('simulink/Sinks/Out1', 'plant/Out1');
         add_line('plant', 'In1/1', 'Int/1');
         add_line('plant', 'Int/1', 'Out1/1');

         new_system('top');
         add_block('simulink/Sources/Constant', 'top/U1', 'Value', '1');
         add_block('simulink/Sources/Constant', 'top/U2', 'Value', '3');
         add_block('simulink/Ports & Subsystems/Model', 'top/M1', 'ModelName', 'plant');
         add_block('simulink/Ports & Subsystems/Model', 'top/M2', 'ModelName', 'plant');
         add_block('simulink/Sinks/Out1', 'top/Y1');
         add_block('simulink/Sinks/Out1', 'top/Y2');
         add_line('top', 'U1/1', 'M1/1');
         add_line('top', 'U2/1', 'M2/1');
         add_line('top', 'M1/1', 'Y1/1');
         add_line('top', 'M2/1', 'Y2/1');
         set_param('top', 'Solver', 'ode45', 'StopTime', '3', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    let t = values(&mut e, "out.tout");
    let y1 = values(&mut e, "out.yout(:,1)");
    let y2 = values(&mut e, "out.yout(:,2)");
    assert!(t.len() >= 3);
    for ((&ti, &a), &b) in t.iter().zip(&y1).zip(&y2) {
        assert!((a - ti).abs() < 1e-6, "y1({ti})={a}, expected {ti}");
        assert!(
            (b - 3.0 * ti).abs() < 1e-6,
            "y2({ti})={b}, expected {}",
            3.0 * ti
        );
    }
}

// Source: Simulink "Parameterize Instances of a Reusable Referenced Model".
// Analytic: child y = K*u + b; M1 passes struct('K', 2, 'b', 0.5) => 2*3 + 0.5 = 6.5,
// M2 passes string '7, -1' (positional) => 7*3 - 1 = 20,
// M3 passes string 'K=2*a' (named expression referencing parent workspace a=4, keeping default b=10) => 8*3 + 10 = 34.
#[test]
fn blocksim_s4i_parameter_arguments_two_instances_distinct_gains() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear a K b;
         a = 4;
         new_system('gain_child');
         w = get_param('gain_child', 'ModelWorkspace');
         assignin(w, 'K', 1);
         assignin(w, 'b', 10);
         set_param('gain_child', 'ParameterArgumentNames', 'K, b');
         add_block('simulink/Sources/In1', 'gain_child/In1');
         add_block('simulink/Math Operations/Gain', 'gain_child/G', 'Gain', 'K');
         add_block('simulink/Math Operations/Bias', 'gain_child/B', 'Bias', 'b');
         add_block('simulink/Sinks/Out1', 'gain_child/Out1');
         add_line('gain_child', 'In1/1', 'G/1');
         add_line('gain_child', 'G/1', 'B/1');
         add_line('gain_child', 'B/1', 'Out1/1');

         new_system('top');
         add_block('simulink/Sources/Constant', 'top/U', 'Value', '3');
         add_block('simulink/Ports & Subsystems/Model', 'top/M1', 'ModelName', 'gain_child');
         set_param('top/M1', 'ParameterArgumentValues', struct('K', 2, 'b', 0.5));
         add_block('simulink/Ports & Subsystems/Model', 'top/M2', 'ModelName', 'gain_child', ...
             'ParameterArgumentValues', '7, -1');
         add_block('simulink/Ports & Subsystems/Model', 'top/M3', 'ModelName', 'gain_child', ...
             'ParameterArgumentValues', 'K=2*a');
         add_block('simulink/Sinks/Out1', 'top/Y1');
         add_block('simulink/Sinks/Out1', 'top/Y2');
         add_block('simulink/Sinks/Out1', 'top/Y3');
         add_line('top', 'U/1', 'M1/1');
         add_line('top', 'U/1', 'M2/1');
         add_line('top', 'U/1', 'M3/1');
         add_line('top', 'M1/1', 'Y1/1');
         add_line('top', 'M2/1', 'Y2/1');
         add_line('top', 'M3/1', 'Y3/1');
         set_param('top', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    holds(&mut e, "all(abs(out.yout(:,1) - 6.5) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,2) - 20.0) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,3) - 34.0) < 1e-12)");
    // Struct form with expression string also works.
    run(
        &mut e,
        "set_param('top/M1', 'ParameterArgumentValues', struct('K', 'a + 1', 'b', 0));
         out2 = sim('top');",
    );
    holds(&mut e, "all(abs(out2.yout(:,1) - 15.0) < 1e-12)");
}

// Source: Simulink Model block reference (auto-loading .slx and .mdl from path
// without polluting loaded-model list).
// Analytic: child_slx computes 4*u = 12; child_mdl computes 5*u = 15.
#[test]
fn blocksim_s4i_referenced_model_loaded_from_slx_and_mdl_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("child_slx.slx");
    let mdl_path = dir.path().join("child_mdl.mdl");

    // Write a hand-authored .mdl child model on disk.
    let mdl_src = r#"Model {
  Name                    "child_mdl"
  Version                 8.0
  System {
    Name                  "child_mdl"
    Block {
      BlockType           Inport
      Name                "In1"
      Port                "1"
    }
    Block {
      BlockType           Gain
      Name                "G"
      Gain                "5"
    }
    Block {
      BlockType           Outport
      Name                "Out1"
      Port                "1"
    }
    Line {
      SrcBlock            "In1"
      SrcPort             1
      DstBlock            "G"
      DstPort             1
    }
    Line {
      SrcBlock            "G"
      SrcPort             1
      DstBlock            "Out1"
      DstPort             1
    }
  }
}
"#;
    std::fs::write(&mdl_path, mdl_src).unwrap();

    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();

    // Build and save child_slx.slx, then close it from memory.
    run(
        &mut e,
        "bdclose('all');
         new_system('child_slx');
         add_block('simulink/Sources/In1', 'child_slx/In1');
         add_block('simulink/Math Operations/Gain', 'child_slx/G', 'Gain', '4');
         add_block('simulink/Sinks/Out1', 'child_slx/Out1');
         add_line('child_slx', 'In1/1', 'G/1');
         add_line('child_slx', 'G/1', 'Out1/1');
         save_system('child_slx', 'child_slx.slx');
         close_system('child_slx', 0);",
    );
    assert_opc_valid(&slx_path);

    // Build parent referencing both closed on-disk models.
    run(
        &mut e,
        "new_system('top');
         add_block('simulink/Sources/Constant', 'top/U', 'Value', '3');
         add_block('simulink/Ports & Subsystems/Model', 'top/MSlx', 'ModelName', 'child_slx');
         add_block('simulink/Ports & Subsystems/Model', 'top/MMdl', 'ModelNameDialog', 'child_mdl.mdl');
         add_block('simulink/Sinks/Out1', 'top/Y1');
         add_block('simulink/Sinks/Out1', 'top/Y2');
         add_line('top', 'U/1', 'MSlx/1');
         add_line('top', 'U/1', 'MMdl/1');
         add_line('top', 'MSlx/1', 'Y1/1');
         add_line('top', 'MMdl/1', 'Y2/1');
         set_param('top', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('top');
         loaded = find_system('SearchDepth', 0);",
    );
    holds(&mut e, "all(abs(out.yout(:,1) - 12.0) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,2) - 15.0) < 1e-12)");
    // Auto-loading from disk must not pollute the loaded models list.
    holds(&mut e, "numel(loaded) == 1 && strcmp(loaded{1}, 'top')");
}

// Source: Simulink nested ModelReference + parameter argument propagation.
// Analytic: leaf computes G*u; mid passes G = 2*M to leaf and adds offset B = 3 (from mid's workspace);
// top passes M = 5 to mid with u = 2 => y = (2*5)*2 + 3 = 23.
#[test]
fn blocksim_s4i_nested_two_level_model_reference() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         new_system('leaf');
         wl = get_param('leaf', 'ModelWorkspace');
         assignin(wl, 'G', 1);
         set_param('leaf', 'ParameterArgumentNames', 'G');
         add_block('simulink/Sources/In1', 'leaf/In1');
         add_block('simulink/Math Operations/Gain', 'leaf/Gain', 'Gain', 'G');
         add_block('simulink/Sinks/Out1', 'leaf/Out1');
         add_line('leaf', 'In1/1', 'Gain/1');
         add_line('leaf', 'Gain/1', 'Out1/1');

         new_system('mid');
         wm = get_param('mid', 'ModelWorkspace');
         assignin(wm, 'M', 1);
         assignin(wm, 'B', 3);
         set_param('mid', 'ParameterArgumentNames', 'M');
         add_block('simulink/Sources/In1', 'mid/In1');
         add_block('simulink/Ports & Subsystems/Model', 'mid/LeafRef', ...
             'ModelName', 'leaf', 'ParameterArgumentValues', 'G=2*M');
         add_block('simulink/Math Operations/Bias', 'mid/Bias', 'Bias', 'B');
         add_block('simulink/Sinks/Out1', 'mid/Out1');
         add_line('mid', 'In1/1', 'LeafRef/1');
         add_line('mid', 'LeafRef/1', 'Bias/1');
         add_line('mid', 'Bias/1', 'Out1/1');

         new_system('top');
         add_block('simulink/Sources/Constant', 'top/U', 'Value', '2');
         add_block('simulink/Ports & Subsystems/Model', 'top/MidRef', ...
             'ModelName', 'mid', 'ParameterArgumentValues', 'M=5');
         add_block('simulink/Sinks/Out1', 'top/Y');
         add_line('top', 'U/1', 'MidRef/1');
         add_line('top', 'MidRef/1', 'Y/1');
         set_param('top', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    holds(&mut e, "all(abs(out.yout - 23.0) < 1e-12)");
}

// Source: Simulink ModelWorkspace isolation across referenced models.
// Analytic: base W = 1, child ModelWorkspace W = 10 & matrix A = [1 2; 3 4];
// child outputs W * u = 10 and A * [1; 1] = [3; 7], while parent block sees base W = 1.
// Also verifies parent's ModelWorkspace variable P does not leak into child.
#[test]
fn blocksim_s4i_model_workspace_isolation() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear W P A;
         W = 1;
         new_system('iso_child');
         wc = get_param('iso_child', 'ModelWorkspace');
         assignin(wc, 'W', 10);
         assignin(wc, 'A', [1 2; 3 4]);
         add_block('simulink/Sources/Constant', 'iso_child/CW', 'Value', 'W');
         add_block('simulink/Sources/Constant', 'iso_child/CV', 'Value', '[1; 1]');
         add_block('simulink/Math Operations/Gain', 'iso_child/GM', ...
             'Gain', 'A', 'Multiplication', 'Matrix(K*u)');
         add_block('simulink/Sinks/Out1', 'iso_child/OutW');
         add_block('simulink/Sinks/Out1', 'iso_child/OutM');
         add_line('iso_child', 'CW/1', 'OutW/1');
         add_line('iso_child', 'CV/1', 'GM/1');
         add_line('iso_child', 'GM/1', 'OutM/1');

         new_system('top');
         wt = get_param('top', 'ModelWorkspace');
         assignin(wt, 'P', 99);
         add_block('simulink/Sources/Constant', 'top/ParentW', 'Value', 'W');
         add_block('simulink/Ports & Subsystems/Model', 'top/ChildRef', 'ModelName', 'iso_child');
         add_block('simulink/Sinks/Out1', 'top/YParent');
         add_block('simulink/Sinks/Out1', 'top/YChildW');
         add_block('simulink/Sinks/Out1', 'top/YChildM');
         add_line('top', 'ParentW/1', 'YParent/1');
         add_line('top', 'ChildRef/1', 'YChildW/1');
         add_line('top', 'ChildRef/2', 'YChildM/1');
         set_param('top', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    // Parent sees base W=1; child sees W=10 and matrix A*[1;1] = [3; 7].
    holds(&mut e, "all(abs(out.yout(:,1) - 1.0) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,2) - 10.0) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,3) - 3.0) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,4) - 7.0) < 1e-12)");

    // Parent's ModelWorkspace variable P must NOT leak into child.
    run(&mut e, "set_param('iso_child/CW', 'Value', 'P');");
    let err = error(&mut e, "sim('top');");
    assert_contains(&err, "P");
}

// Source: Simulink .slx round-trip of parent + child models with ParameterArgumentNames/Values.
// Analytic: child integrates K*u from 0 with u = 2, K = 3 => y(t) = 6*t;
// pre-save and post-reload runs match identically, and both .slx files pass tool/slx-opc-check.py.
#[test]
fn blocksim_s4i_slx_roundtrip_parent_and_child_models() {
    let dir = tempfile::tempdir().unwrap();
    let parent_slx = dir.path().join("parent_rt.slx");
    let child_slx = dir.path().join("child_rt.slx");
    let parent_mrsim = dir.path().join("parent_rt.mrsim");

    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();

    run(
        &mut e,
        "bdclose('all');
         new_system('child_rt');
         wc = get_param('child_rt', 'ModelWorkspace');
         assignin(wc, 'K', 1);
         set_param('child_rt', 'ParameterArgumentNames', 'K');
         add_block('simulink/Sources/In1', 'child_rt/In1');
         add_block('simulink/Math Operations/Gain', 'child_rt/G', 'Gain', 'K');
         add_block('simulink/Continuous/Integrator', 'child_rt/Int', 'InitialCondition', '0');
         add_block('simulink/Sinks/Out1', 'child_rt/Out1');
         add_line('child_rt', 'In1/1', 'G/1');
         add_line('child_rt', 'G/1', 'Int/1');
         add_line('child_rt', 'Int/1', 'Out1/1');

         new_system('parent_rt');
         add_block('simulink/Sources/Constant', 'parent_rt/U', 'Value', '2');
         add_block('simulink/Ports & Subsystems/Model', 'parent_rt/M', ...
             'ModelName', 'child_rt', 'ParameterArgumentValues', struct('K', 3));
         add_block('simulink/Sinks/Out1', 'parent_rt/Y');
         add_line('parent_rt', 'U/1', 'M/1');
         add_line('parent_rt', 'M/1', 'Y/1');
         set_param('parent_rt', 'Solver', 'ode45', 'StopTime', '2', 'SaveFormat', 'Array');
         out_before = sim('parent_rt');

         save_system('child_rt', 'child_rt.slx');
         save_system('parent_rt', 'parent_rt.slx');
         save_system('parent_rt', 'parent_rt.mrsim');
         bdclose('all');",
    );

    assert_opc_valid(&child_slx);
    assert_opc_valid(&parent_slx);
    assert!(parent_mrsim.is_file());

    // Reload ONLY parent_rt.slx (child_rt.slx auto-loads during sim).
    run(
        &mut e,
        "load_system('parent_rt.slx');
         out_slx = sim('parent_rt');
         bdclose('all');
         load_system('parent_rt.mrsim');
         out_mrsim = sim('parent_rt');",
    );
    holds(
        &mut e,
        "isequal(out_before.tout, out_slx.tout) && max(abs(out_before.yout - out_slx.yout)) < 1e-12",
    );
    holds(
        &mut e,
        "isequal(out_before.tout, out_mrsim.tout) && max(abs(out_before.yout - out_mrsim.yout)) < 1e-12",
    );
    holds(&mut e, "max(abs(out_slx.yout - 6 * out_slx.tout)) < 1e-6");
}

// Source: Simulink Model block reference (cyclic model references are invalid).
#[test]
fn blocksim_s4i_cyclic_model_reference_rejected() {
    let mut e = Engine::default();

    // Direct self-cycle: a -> a.
    run(
        &mut e,
        "bdclose('all');
         new_system('a');
         add_block('simulink/Ports & Subsystems/Model', 'a/Self', 'ModelName', 'a');",
    );
    let err_direct = error(&mut e, "sim('a');");
    assert_contains(&err_direct, "cyclic model reference");
    assert_contains(&err_direct, "'a' -> 'a'");

    // Indirect cycle: a -> b -> a.
    run(
        &mut e,
        "bdclose('all');
         new_system('a');
         new_system('b');
         add_block('simulink/Ports & Subsystems/Model', 'a/ToB', 'ModelName', 'b');
         add_block('simulink/Ports & Subsystems/Model', 'b/ToA', 'ModelName', 'a');",
    );
    let err_indirect = error(&mut e, "sim('a');");
    assert_contains(&err_indirect, "cyclic model reference");
    assert_contains(&err_indirect, "'a' -> 'b' -> 'a'");
}

// Source: Simulink Model block reference error diagnostics.
#[test]
fn blocksim_s4i_missing_model_and_bad_argument_errors() {
    let mut e = Engine::default();

    // 1. Empty ModelName.
    run(
        &mut e,
        "bdclose('all');
         new_system('top');
         add_block('simulink/Ports & Subsystems/Model', 'top/M');",
    );
    let err_empty = error(&mut e, "sim('top');");
    assert_contains(&err_empty, "ModelName");

    // 2. Nonexistent referenced model.
    run(
        &mut e,
        "set_param('top/M', 'ModelName', 'does_not_exist_xyz');",
    );
    let err_missing = error(&mut e, "sim('top');");
    assert_contains(&err_missing, "does_not_exist_xyz");
    assert_contains(&err_missing, "not loaded");

    // Create a valid child with ParameterArgumentNames = 'K, b'.
    run(
        &mut e,
        "new_system('arg_child');
         wc = get_param('arg_child', 'ModelWorkspace');
         assignin(wc, 'K', 1);
         assignin(wc, 'b', 0);
         set_param('arg_child', 'ParameterArgumentNames', 'K, b');
         add_block('simulink/Sources/Constant', 'arg_child/C', 'Value', 'K + b');
         add_block('simulink/Sinks/Out1', 'arg_child/Out1');
         add_line('arg_child', 'C/1', 'Out1/1');
         set_param('top/M', 'ModelName', 'arg_child');
         add_block('simulink/Sinks/Out1', 'top/Y');
         add_line('top', 'M/1', 'Y/1');",
    );

    // 3. Undeclared named argument.
    run(
        &mut e,
        "set_param('top/M', 'ParameterArgumentValues', 'Z=5');",
    );
    let err_undeclared = error(&mut e, "sim('top');");
    assert_contains(&err_undeclared, "Z");
    assert_contains(&err_undeclared, "ParameterArgumentNames");

    // 4. Wrong positional argument count (1 instead of 2).
    run(
        &mut e,
        "set_param('top/M', 'ParameterArgumentValues', '5');",
    );
    let err_pos_count = error(&mut e, "sim('top');");
    assert_contains(&err_pos_count, "positional");
    assert_contains(&err_pos_count, "ParameterArgumentNames");

    // 5. Unsupported SimulationMode ('Accelerator').
    run(
        &mut e,
        "set_param('top/M', 'ParameterArgumentValues', 'K=2', 'SimulationMode', 'Accelerator');",
    );
    let err_mode = error(&mut e, "sim('top');");
    assert_contains(
        &err_mode,
        "SimulationMode 'Accelerator' is not supported yet",
    );
}

// Source: Simulink Model block reference (multi-input / multi-output port mapping).
// Analytic: u1 = 7, u2 = 2 => y1 = u1 + u2 = 9, y2 = u1 - u2 = 5.
#[test]
fn blocksim_s4i_multi_input_multi_output_referenced_model() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         new_system('mimo_child');
         add_block('simulink/Sources/In1', 'mimo_child/In1');
         add_block('simulink/Sources/In1', 'mimo_child/In2');
         add_block('simulink/Math Operations/Sum', 'mimo_child/Add', 'Inputs', '++');
         add_block('simulink/Math Operations/Sum', 'mimo_child/Sub', 'Inputs', '+-');
         add_block('simulink/Sinks/Out1', 'mimo_child/Out1');
         add_block('simulink/Sinks/Out1', 'mimo_child/Out2');
         add_line('mimo_child', 'In1/1', 'Add/1');
         add_line('mimo_child', 'In2/1', 'Add/2');
         add_line('mimo_child', 'In1/1', 'Sub/1');
         add_line('mimo_child', 'In2/1', 'Sub/2');
         add_line('mimo_child', 'Add/1', 'Out1/1');
         add_line('mimo_child', 'Sub/1', 'Out2/1');

         new_system('top');
         add_block('simulink/Sources/Constant', 'top/C1', 'Value', '7');
         add_block('simulink/Sources/Constant', 'top/C2', 'Value', '2');
         add_block('simulink/Ports & Subsystems/Model', 'top/Mimo', 'ModelName', 'mimo_child');
         add_block('simulink/Sinks/Out1', 'top/Y1');
         add_block('simulink/Sinks/Out1', 'top/Y2');
         add_line('top', 'C1/1', 'Mimo/1');
         add_line('top', 'C2/1', 'Mimo/2');
         add_line('top', 'Mimo/1', 'Y1/1');
         add_line('top', 'Mimo/2', 'Y2/1');
         set_param('top', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    holds(
        &mut e,
        "isequal(get_param('top/Mimo', 'Ports'), [2 2 0 0 0 0 0 0 0])",
    );
    holds(&mut e, "all(abs(out.yout(:,1) - 9.0) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,2) - 5.0) < 1e-12)");
}

// Source: Simulink Model block InitFcn (runs once per referenced model),
// From Workspace + Variant Subsystem inside referenced models, and
// Simulink.SimulationInput overrides on referenced models.
// Analytic: child InitFcn increments init_count once across 2 instances;
// From Workspace reads child's ModelWorkspace [t, 2*t]; Variant Subsystem selects
// gain 10 when MODE == 1 (M1) and gain 3 when MODE == 2 (M2) => at t=1:
// M1 outputs 10 * (2*1) = 20, M2 outputs 3 * (2*1) = 6.
#[test]
fn blocksim_s4i_init_fcn_from_workspace_and_variant_in_referenced_model() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear init_count MODE;
         init_count = 0;
         new_system('rich_child');
         set_param('rich_child', 'InitFcn', 'init_count = init_count + 1;');
         set_param('rich_child', 'ParameterArgumentNames', 'MODE');
         wc = get_param('rich_child', 'ModelWorkspace');
         assignin(wc, 'MODE', 1);
         assignin(wc, 'child_sig', [0 0; 1 2]);
         add_block('simulink/Sources/From Workspace', 'rich_child/FW', ...
             'VariableName', 'child_sig');
         add_block('simulink/Ports & Subsystems/Variant Subsystem', 'rich_child/VS');
         add_block('simulink/Math Operations/Gain', 'rich_child/VS/G1', ...
             'Gain', '10', 'VariantControl', 'MODE == 1');
         add_block('simulink/Math Operations/Gain', 'rich_child/VS/G2', ...
             'Gain', '3', 'VariantControl', 'MODE == 2');
         add_block('simulink/Sinks/Out1', 'rich_child/Out1');
         add_line('rich_child', 'FW/1', 'VS/1');
         add_line('rich_child', 'VS/1', 'Out1/1');

         new_system('top');
         add_block('simulink/Ports & Subsystems/Model', 'top/M1', ...
             'ModelName', 'rich_child', 'ParameterArgumentValues', 'MODE=1');
         add_block('simulink/Ports & Subsystems/Model', 'top/M2', ...
             'ModelName', 'rich_child', 'ParameterArgumentValues', 'MODE=2');
         add_block('simulink/Sinks/Out1', 'top/Y1');
         add_block('simulink/Sinks/Out1', 'top/Y2');
         add_line('top', 'M1/1', 'Y1/1');
         add_line('top', 'M2/1', 'Y2/1');
         set_param('top', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    holds(&mut e, "init_count == 1");
    holds(&mut e, "abs(out.yout(end, 1) - 20.0) < 1e-12");
    holds(&mut e, "abs(out.yout(end, 2) - 6.0) < 1e-12");

    // SimulationInput.setBlockParameter with struct overrides M1 to MODE=2 for one run.
    run(
        &mut e,
        "in = Simulink.SimulationInput('top');
         in = in.setBlockParameter('top/M1', 'ParameterArgumentValues', struct('MODE', 2));
         out_si = sim(in);",
    );
    holds(&mut e, "abs(out_si.yout(end, 1) - 6.0) < 1e-12");
    holds(&mut e, "abs(out_si.yout(end, 2) - 6.0) < 1e-12");
}
