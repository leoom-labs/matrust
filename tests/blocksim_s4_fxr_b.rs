//! Stage-4 code review fixes (piece fxr-b): items 2, 6, 7, 9, 10, 11, 18, 19.
//!
//! Expected values are analytic or derived from published MathWorks Simulink
//! documentation pages; never MATLAB.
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

fn quoted(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

// Item 2: ModelReference name normalization and Enumerated Constant prefix
// check must not slice into multi-byte UTF-8 characters.
#[test]
fn fxrb_item02_unicode_modelref_and_enum_no_panic() {
    let mut e = Engine::default();

    // ModelReference: setting ModelName / ModelNameDialog to 'éabc' (5 bytes,
    // byte 1 is inside 'é') must not panic on set_param or sim.
    run(
        &mut e,
        "bdclose('all');
         new_system('m_uni');
         add_block('simulink/Ports & Subsystems/Model', 'm_uni/M');
         set_param('m_uni/M', 'ModelName', 'éabc');",
    );
    let err = error(&mut e, "sim('m_uni');");
    assert_contains(&err, "éabc");

    run(&mut e, "set_param('m_uni/M', 'ModelNameDialog', 'éabc');");
    let err_dlg = error(&mut e, "sim('m_uni');");
    assert_contains(&err_dlg, "éabc");

    // Enumerated Constant: OutDataTypeStr = 'abcdé' (6 bytes, byte 5 is inside
    // 'é') must return the documented parameter error instead of panicking.
    run(
        &mut e,
        "bdclose('all');
         new_system('m_enum_uni');
         add_block('simulink/Sources/Enumerated Constant', 'm_enum_uni/EC', ...
             'OutDataTypeStr', 'abcdé', 'Value', '0');
         add_block('simulink/Sinks/Out1', 'm_enum_uni/Out1');
         add_line('m_enum_uni', 'EC/1', 'Out1/1');",
    );
    let err_ec = error(&mut e, "sim('m_enum_uni');");
    assert_contains(&err_ec, "OutDataTypeStr");
    assert_contains(&err_ec, "Enum: <ClassName>");
}

// Item 6: ModelNameDialog with an explicit extension (.slx when .mrsim also
// exists) or qualified relative path must resolve to the exact named file in
// both port discovery and simulation expansion.
// Analytic: u = 3; plant.mrsim has gain 2 (6), plant.slx has gain 5 (15),
// sub/plant.slx has gain 7 (21).
#[test]
fn fxrb_item06_modelref_dialog_extension_and_qualified_path() {
    let dir = tempfile::tempdir().unwrap();
    let sub_dir = dir.path().join("sub");
    std::fs::create_dir_all(&sub_dir).unwrap();

    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();

    // Save plant.mrsim (gain 2), plant.slx (gain 5), and sub/plant.slx (gain 7),
    // then close plant from memory.
    run(
        &mut e,
        &format!(
            "bdclose('all');
             new_system('plant');
             add_block('simulink/Sources/In1', 'plant/In1');
             add_block('simulink/Math Operations/Gain', 'plant/G', 'Gain', '2');
             add_block('simulink/Sinks/Out1', 'plant/Out1');
             add_line('plant', 'In1/1', 'G/1');
             add_line('plant', 'G/1', 'Out1/1');
             save_system('plant', 'plant.mrsim');
             set_param('plant/G', 'Gain', '5');
             save_system('plant', 'plant.slx');
             set_param('plant/G', 'Gain', '7');
             save_system('plant', '{}');
             close_system('plant', 0);",
            quoted(&sub_dir.join("plant.slx")),
        ),
    );

    // Also create a .mrsim-only model to verify requesting .slx does not
    // silently fall back to .mrsim.
    run(
        &mut e,
        "new_system('only_mrsim');
         add_block('simulink/Sources/In1', 'only_mrsim/In1');
         add_block('simulink/Math Operations/Gain', 'only_mrsim/G', 'Gain', '9');
         add_block('simulink/Sinks/Out1', 'only_mrsim/Out1');
         add_line('only_mrsim', 'In1/1', 'G/1');
         add_line('only_mrsim', 'G/1', 'Out1/1');
         save_system('only_mrsim', 'only_mrsim.mrsim');
         close_system('only_mrsim', 0);",
    );

    run(
        &mut e,
        "new_system('top');
         add_block('simulink/Sources/Constant', 'top/U', 'Value', '3');
         add_block('simulink/Ports & Subsystems/Model', 'top/MSlx', 'ModelNameDialog', 'plant.slx');
         add_block('simulink/Ports & Subsystems/Model', 'top/MSub', 'ModelNameDialog', 'sub/plant.slx');
         add_block('simulink/Sinks/Out1', 'top/Y1');
         add_block('simulink/Sinks/Out1', 'top/Y2');
         add_line('top', 'U/1', 'MSlx/1');
         add_line('top', 'U/1', 'MSub/1');
         add_line('top', 'MSlx/1', 'Y1/1');
         add_line('top', 'MSub/1', 'Y2/1');
         set_param('top', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    holds(
        &mut e,
        "isequal(get_param('top/MSlx', 'Ports'), [1 1 0 0 0 0 0 0 0])",
    );
    holds(
        &mut e,
        "isequal(get_param('top/MSub', 'Ports'), [1 1 0 0 0 0 0 0 0])",
    );
    holds(&mut e, "all(abs(out.yout(:,1) - 15.0) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,2) - 21.0) < 1e-12)");

    // Explicit .slx selector must not silently load only_mrsim.mrsim.
    run(
        &mut e,
        "new_system('top_miss');
         add_block('simulink/Ports & Subsystems/Model', 'top_miss/M', ...
             'ModelNameDialog', 'only_mrsim.slx');",
    );
    let err = error(&mut e, "sim('top_miss');");
    assert_contains(&err, "not loaded");
}

// Item 7: Data Store Memory inside referenced models must evaluate its
// InitialValue in the declaring model instance's workspace and be scoped per
// model instance so multiple instances and the parent never collide.
// Analytic: parent K=1 -> S_top=1; M1 default K=10 -> S_1=10; M2 K=25 -> S_2=25.
#[test]
fn fxrb_item07_modelref_datastore_scoping_and_workspace_init() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear K;
         K = 1;
         new_system('ds_child');
         wc = get_param('ds_child', 'ModelWorkspace');
         assignin(wc, 'K', 10);
         set_param('ds_child', 'ParameterArgumentNames', 'K');
         add_block('simulink/Signal Routing/Data Store Memory', 'ds_child/DSM', ...
             'DataStoreName', 'S', 'InitialValue', 'K');
         add_block('simulink/Signal Routing/Data Store Read', 'ds_child/DSR', ...
             'DataStoreName', 'S', 'SampleTime', '0.5');
         add_block('simulink/Sinks/Out1', 'ds_child/Out1');
         add_line('ds_child', 'DSR/1', 'Out1/1');

         new_system('top');
         add_block('simulink/Signal Routing/Data Store Memory', 'top/DSM', ...
             'DataStoreName', 'S', 'InitialValue', 'K');
         add_block('simulink/Signal Routing/Data Store Read', 'top/DSR', ...
             'DataStoreName', 'S', 'SampleTime', '0.5');
         add_block('simulink/Ports & Subsystems/Model', 'top/M1', 'ModelName', 'ds_child');
         add_block('simulink/Ports & Subsystems/Model', 'top/M2', 'ModelName', 'ds_child', ...
             'ParameterArgumentValues', 'K=25');
         add_block('simulink/Sinks/Out1', 'top/YTop');
         add_block('simulink/Sinks/Out1', 'top/Y1');
         add_block('simulink/Sinks/Out1', 'top/Y2');
         add_line('top', 'DSR/1', 'YTop/1');
         add_line('top', 'M1/1', 'Y1/1');
         add_line('top', 'M2/1', 'Y2/1');
         set_param('top', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', ...
             'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    holds(&mut e, "all(abs(out.yout(:,1) - 1.0) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,2) - 10.0) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,3) - 25.0) < 1e-12)");

    // Verify a child cannot read a parent-only Data Store across the model boundary.
    run(
        &mut e,
        "new_system('ds_bad_child');
         add_block('simulink/Signal Routing/Data Store Read', 'ds_bad_child/DSR', ...
             'DataStoreName', 'ParentOnly', 'SampleTime', '0.5');
         add_block('simulink/Sinks/Out1', 'ds_bad_child/Out1');
         add_line('ds_bad_child', 'DSR/1', 'Out1/1');

         new_system('top_iso');
         add_block('simulink/Signal Routing/Data Store Memory', 'top_iso/DSM', ...
             'DataStoreName', 'ParentOnly', 'InitialValue', '42');
         add_block('simulink/Ports & Subsystems/Model', 'top_iso/M', 'ModelName', 'ds_bad_child');
         add_block('simulink/Sinks/Out1', 'top_iso/Y');
         add_line('top_iso', 'M/1', 'Y/1');",
    );
    let err = error(&mut e, "sim('top_iso');");
    assert_contains(&err, "ParentOnly");
}

// Item 9: Mask parameters with Evaluate=off (&k) must stay literal text in the
// mask workspace rather than being evaluated as workspace expressions.
// Analytic: mode='fast' (not defined in base, then fast=999 in base) =>
// g = 10 * strcmp(mode, 'fast') + 2 = 12 => y = 12 * 3 = 36.
#[test]
fn fxrb_item09_mask_evaluate_off_preserves_literal_text() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("mask_lit.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "bdclose('all'); clear fast;
             new_system('mask_lit');
             add_block('simulink/Sources/Constant', 'mask_lit/U', 'Value', '3');
             add_block('simulink/Ports & Subsystems/Subsystem', 'mask_lit/Sub');
             delete_line('mask_lit/Sub', 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', 'mask_lit/Sub/G', 'Gain', 'g');
             add_line('mask_lit/Sub', 'In1/1', 'G/1');
             add_line('mask_lit/Sub', 'G/1', 'Out1/1');
             set_param('mask_lit/Sub', ...
                 'Mask', 'on', ...
                 'MaskVariables', 'mode=&1;', ...
                 'MaskValueString', 'fast', ...
                 'MaskInitialization', 'g = 10 * strcmp(mode, ''fast'') + 2;');
             add_block('simulink/Sinks/Out1', 'mask_lit/Out1');
             add_line('mask_lit', 'U/1', 'Sub/1');
             add_line('mask_lit', 'Sub/1', 'Out1/1');
             set_param('mask_lit', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', ...
                 'StopTime', '1', 'SaveFormat', 'Array');
             out_undef = sim('mask_lit');
             fast = 999;
             out_shadow = sim('mask_lit');
             save_system('mask_lit', '{}');
             bdclose('mask_lit');
             clear fast;
             load_system('{}');
             out_reload_undef = sim('mask_lit');
             fast = 999;
             out_reload_shadow = sim('mask_lit');",
            quoted(&slx_path),
            quoted(&slx_path),
        ),
    );
    holds(&mut e, "all(abs(out_undef.yout - 36.0) < 1e-12)");
    holds(&mut e, "all(abs(out_shadow.yout - 36.0) < 1e-12)");
    holds(&mut e, "all(abs(out_reload_undef.yout - 36.0) < 1e-12)");
    holds(&mut e, "all(abs(out_reload_shadow.yout - 36.0) < 1e-12)");
}

// Item 10a: ModelReference ParameterArgumentValues inside a masked subsystem
// must resolve against the enclosing mask workspace (shadowing base variables).
// Analytic: base k=2, mask k=5, ParameterArgumentValues='K=k', u=3 => y = 5*3 = 15.
#[test]
fn fxrb_item10_modelref_parameter_arguments_see_enclosing_mask() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear k K;
         k = 2;
         new_system('arg_child');
         wc = get_param('arg_child', 'ModelWorkspace');
         assignin(wc, 'K', 1);
         set_param('arg_child', 'ParameterArgumentNames', 'K');
         add_block('simulink/Sources/In1', 'arg_child/In1');
         add_block('simulink/Math Operations/Gain', 'arg_child/G', 'Gain', 'K');
         add_block('simulink/Sinks/Out1', 'arg_child/Out1');
         add_line('arg_child', 'In1/1', 'G/1');
         add_line('arg_child', 'G/1', 'Out1/1');

         new_system('top');
         add_block('simulink/Sources/Constant', 'top/U', 'Value', '3');
         add_block('simulink/Ports & Subsystems/Subsystem', 'top/MaskSub');
         delete_line('top/MaskSub', 'In1/1', 'Out1/1');
         add_block('simulink/Ports & Subsystems/Model', 'top/MaskSub/M', ...
             'ModelName', 'arg_child', 'ParameterArgumentValues', 'K=k');
         add_line('top/MaskSub', 'In1/1', 'M/1');
         add_line('top/MaskSub', 'M/1', 'Out1/1');
         set_param('top/MaskSub', ...
             'Mask', 'on', 'MaskVariables', 'k=@1;', 'MaskValueString', '5');
         add_block('simulink/Sinks/Out1', 'top/Y');
         add_line('top', 'U/1', 'MaskSub/1');
         add_line('top', 'MaskSub/1', 'Y/1');
         set_param('top', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', ...
             'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    holds(&mut e, "all(abs(out.yout - 15.0) < 1e-12)");
}

// Item 10b: Early-resolved inputs (From Workspace and Enumerated Constant)
// inside a masked subsystem must resolve against the enclosing mask workspace.
// Analytic: base k=2, mask k=5;
// - From Workspace '[t_col, u_col * k]' with u_col=[3; 6] => [15; 30] (not [6; 12]).
// - Enumerated Constant 'FxrbMaskMode(k)' => 5 (Fast, not 2 Slow).
#[test]
fn fxrb_item10_early_resolved_inputs_see_enclosing_mask() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("FxrbMaskMode.m"),
        "classdef FxrbMaskMode < Simulink.IntEnumType\n\
         enumeration\n\
             Slow (2)\n\
             Fast (5)\n\
         end\n\
         end\n",
    )
    .unwrap();

    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    run(
        &mut e,
        "bdclose('all'); clear k t_col u_col;
         k = 2;
         t_col = [0; 1];
         u_col = [3; 6];
         new_system('top');
         add_block('simulink/Ports & Subsystems/Subsystem', 'top/MaskSub');
         delete_line('top/MaskSub', 'In1/1', 'Out1/1');
         delete_block('top/MaskSub/In1');
         add_block('simulink/Sources/From Workspace', 'top/MaskSub/FW', ...
             'VariableName', '[t_col, u_col * k]');
         add_block('simulink/Sources/Enumerated Constant', 'top/MaskSub/EC', ...
             'OutDataTypeStr', 'Enum: FxrbMaskMode', 'Value', 'FxrbMaskMode(k)');
         add_block('simulink/Sinks/Out1', 'top/MaskSub/Out2');
         add_line('top/MaskSub', 'FW/1', 'Out1/1');
         add_line('top/MaskSub', 'EC/1', 'Out2/1');
         set_param('top/MaskSub', ...
             'Mask', 'on', 'MaskVariables', 'k=@1;', 'MaskValueString', '5');
         add_block('simulink/Sinks/Out1', 'top/Y1');
         add_block('simulink/Sinks/Out1', 'top/Y2');
         add_line('top', 'MaskSub/1', 'Y1/1');
         add_line('top', 'MaskSub/2', 'Y2/1');
         set_param('top', 'Solver', 'FixedStepDiscrete', 'FixedStep', '1', ...
             'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('top');",
    );
    holds(&mut e, "abs(out.yout(1, 1) - 15.0) < 1e-12");
    holds(&mut e, "abs(out.yout(2, 1) - 30.0) < 1e-12");
    holds(&mut e, "all(abs(out.yout(:, 2) - 5.0) < 1e-12)");
}

// Item 11: An invalid Variant flag on a nested subsystem inside an inactive
// variant choice must not fail before the outer variant choice is resolved and
// prunes it; when that choice becomes active, the invalid flag must still error.
// Analytic: MODE=1 selects active choice gain 4 => y = 4 * 3 = 12.
#[test]
fn fxrb_item11_inactive_variant_invalid_nested_flag_pruned() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear MODE;
         MODE = 1;
         new_system('m_var');
         add_block('simulink/Sources/Constant', 'm_var/U', 'Value', '3');
         add_block('simulink/Ports & Subsystems/Variant Subsystem', 'm_var/VS');
         add_block('simulink/Math Operations/Gain', 'm_var/VS/Active', ...
             'Gain', '4', 'VariantControl', 'MODE == 1');
         add_block('simulink/Ports & Subsystems/Subsystem', 'm_var/VS/Inactive', ...
             'VariantControl', 'MODE == 2');
         delete_line('m_var/VS/Inactive', 'In1/1', 'Out1/1');
         add_block('simulink/Ports & Subsystems/Subsystem', 'm_var/VS/Inactive/BadNested');
         set_param('m_var/VS/Inactive/BadNested', 'Variant', 'bogus');
         add_line('m_var/VS/Inactive', 'In1/1', 'BadNested/1');
         add_line('m_var/VS/Inactive', 'BadNested/1', 'Out1/1');
         add_block('simulink/Sinks/Out1', 'm_var/Y');
         add_line('m_var', 'U/1', 'VS/1');
         add_line('m_var', 'VS/1', 'Y/1');
         set_param('m_var', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', ...
             'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('m_var');",
    );
    holds(&mut e, "all(abs(out.yout - 12.0) < 1e-12)");

    // Switching MODE=2 selects the inactive choice; now BadNested's invalid
    // Variant flag must be rejected.
    run(&mut e, "MODE = 2;");
    let err = error(&mut e, "sim('m_var');");
    assert_contains(&err, "BadNested");
    assert_contains(&err, "bogus");
}

// Item 18: Integer-backed enum constructor conversion must enforce the
// 65,536-slot object-array limit before mapping elements or reserving slots.
#[test]
fn fxrb_item18_enum_conversion_enforces_slot_limit_before_alloc() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("FxrbIntEnum.m"),
        "classdef FxrbIntEnum < Simulink.IntEnumType\n\
         enumeration\n\
             Zero (0)\n\
             One (1)\n\
         end\n\
         end\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("FxrbWideEnum.m"),
        "classdef FxrbWideEnum < Simulink.IntEnumType\n\
         properties\n\
             p1 = 1\n\
             p2 = 2\n\
             p3 = 3\n\
             p4 = 4\n\
             p5 = 5\n\
         end\n\
         enumeration\n\
             Zero (0)\n\
         end\n\
         end\n",
    )
    .unwrap();

    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();

    // Small valid conversion still works.
    run(&mut e, "v = FxrbIntEnum([0 1 0]);");
    holds(&mut e, "numel(v) == 3 && isequal(int32(v), int32([0 1 0]))");

    // 1x70000 array of invalid member value 999: must fail on the 65536-slot
    // limit BEFORE allocating matched_indices or checking element values.
    let err_over_cap = error(&mut e, "FxrbIntEnum(ones(1, 70000) * 999);");
    assert_contains(&err_over_cap, "65536");

    // 1x25000 valid array: element count <= 65536, but 25000 * 3 internal
    // fields = 75000 > 65536; must fail with the slot limit error, not a
    // late StructArray payload mismatch after reserving 75000 slots.
    let err_slots = error(&mut e, "FxrbIntEnum(zeros(1, 25000));");
    assert_contains(&err_slots, "65536");

    // 1x9000 valid array on a class with 5 extra properties (8 fields total =>
    // 72000 > 65536): must fail with the 65536-slot limit error before reserving.
    let err_wide = error(&mut e, "FxrbWideEnum(zeros(1, 9000));");
    assert_contains(&err_wide, "65536");
}

// Item 19: Multiple To File blocks targeting the same resolved output file
// must be rejected before writing any file instead of silently overwriting.
#[test]
fn fxrb_item19_to_file_duplicate_targets_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();

    // Two To File blocks with same filename and different MatrixName values.
    run(
        &mut e,
        "bdclose('all');
         new_system('m_dup');
         add_block('simulink/Sources/Constant', 'm_dup/C1', 'Value', '1');
         add_block('simulink/Sources/Constant', 'm_dup/C2', 'Value', '2');
         add_block('simulink/Sinks/To File', 'm_dup/F1', ...
             'Filename', 'dup.mat', 'MatrixName', 'sig_a');
         add_block('simulink/Sinks/To File', 'm_dup/F2', ...
             'Filename', 'dup.mat', 'MatrixName', 'sig_b');
         add_block('simulink/Sinks/To File', 'm_dup/Other', ...
             'Filename', 'other.mat', 'MatrixName', 'sig_c');
         add_line('m_dup', 'C1/1', 'F1/1');
         add_line('m_dup', 'C2/1', 'F2/1');
         add_line('m_dup', 'C1/1', 'Other/1');
         set_param('m_dup', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1');",
    );
    let err_dup = error(&mut e, "sim('m_dup');");
    assert_contains(&err_dup, "dup.mat");
    assert!(
        !dir.path().join("dup.mat").exists(),
        "colliding To File target must not be written"
    );
    assert!(
        !dir.path().join("other.mat").exists(),
        "no To File output should be written when another target collides"
    );

    // Equivalent relative paths ('same' vs './same.mat') must also be caught.
    run(
        &mut e,
        "set_param('m_dup/F1', 'Filename', 'same');
         set_param('m_dup/F2', 'Filename', './same.mat');",
    );
    let err_norm = error(&mut e, "sim('m_dup');");
    assert_contains(&err_norm, "same.mat");
    assert!(!dir.path().join("same.mat").exists());

    // Two To File blocks with untouched default Filename ('untitled.mat').
    run(
        &mut e,
        "new_system('m_def');
         add_block('simulink/Sources/Constant', 'm_def/C1', 'Value', '1');
         add_block('simulink/Sources/Constant', 'm_def/C2', 'Value', '2');
         add_block('simulink/Sinks/To File', 'm_def/F1', 'MatrixName', 'a');
         add_block('simulink/Sinks/To File', 'm_def/F2', 'MatrixName', 'b');
         add_line('m_def', 'C1/1', 'F1/1');
         add_line('m_def', 'C2/1', 'F2/1');
         set_param('m_def', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1');",
    );
    let err_def = error(&mut e, "sim('m_def');");
    assert_contains(&err_def, "untitled.mat");
    assert!(!dir.path().join("untitled.mat").exists());
}
