//! Block simulation stage 4 fix round `fx1`: follow-ups for stage-4 pieces.
//!
//! Covers:
//! 1. Inactive variant branches (Variant Subsystem / Variant Source) pruned
//!    before `resolve_inputs` resolves From Workspace / From File / Enumerated Constant.
//! 2. Variant control expressions evaluated in enclosing mask scope(s).
//! 3. `get_param(sub, 'Mask')` / `get_param(sub, 'MaskType')` on masked user SubSystems.
//! 4. `.mdl` trailing top-level `MatData { }` (ignored) and `Stateflow { }` (clear error).
//! 5. Shared `.mdl` / `.slx` block-loading helper parity (0 behaviour change).
//! 6. `.slx` `[Content_Types].xml` coverage check for every ZIP member.
//! 7. Integer-backed enumeration call by underlying value (`TrafficLight(2)`)
//!    and string-object comparison (`TrafficLight.Green == "Green"`).
//!
//! Expected values are exact analytic formulas or public Simulink/MATLAB
//! documentation rules cited above each test.
use matrust::blocksim::{diagram::Handles, mdl, slx};
use matrust::{Array, Engine};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

const TRAFFIC_LIGHT: &str = "classdef TrafficLight < Simulink.IntEnumType
  enumeration
    Red (0)
    Yellow (1)
    Green (2)
  end
end
";

const OP_MODE: &str = "classdef OpMode < int8
  enumeration
    Idle (-1)
    Ready (0)
    Run (2)
  end
end
";

const DAY_ENUM: &str = "classdef Day
  enumeration
    Mon
    Tue
    Wed
  end
end
";

fn setup(files: &[(&str, &str)]) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let mut e = Engine::default();
    e.set_function_directory(dir.path()).unwrap();
    e.set_file_directory(dir.path()).unwrap();
    (dir, e)
}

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

fn quoted(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

fn assert_opc_valid(path: &Path) {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tool/slx-opc-check.py");
    let python = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(python)
        .arg(&script)
        .arg(path)
        .output()
        .unwrap_or_else(|e| panic!("failed to invoke {python}: {e}"));
    assert!(
        out.status.success(),
        "slx-opc-check failed on {}:\nstdout:\n{}\nstderr:\n{}",
        path.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

// Line 1 — Source: public Simulink Variant Subsystem reference (inactive variant
// choices are pruned before input/block resolution).
// Analytic: MODE = 1 selects Constant(7) -> output 7 at every step; inactive
// choices with missing From Workspace variable, missing From File path, and
// unset Enumerated Constant class must not error.
#[test]
fn fx1_inactive_variant_subsystem_skips_from_workspace_file_and_enum() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear MODE missing_ws_var__;
         new_system('m');
         add_block('simulink/Ports & Subsystems/Variant Subsystem', 'm/VS');
         delete_line('m/VS', 'In1/1', 'Out1/1');
         delete_block('m/VS/In1');
         add_block('simulink/Sinks/Out1', 'm/Out1');
         add_line('m', 'VS/1', 'Out1/1');

         add_block('simulink/Ports & Subsystems/Subsystem', 'm/VS/Active', 'VariantControl', 'MODE == 1');
         delete_line('m/VS/Active', 'In1/1', 'Out1/1');
         delete_block('m/VS/Active/In1');
         add_block('simulink/Sources/Constant', 'm/VS/Active/C', 'Value', '7');
         add_line('m/VS/Active', 'C/1', 'Out1/1');

         add_block('simulink/Ports & Subsystems/Subsystem', 'm/VS/BadWs', 'VariantControl', 'MODE == 2');
         delete_line('m/VS/BadWs', 'In1/1', 'Out1/1');
         delete_block('m/VS/BadWs/In1');
         add_block('simulink/Sources/From Workspace', 'm/VS/BadWs/FW', 'VariableName', 'missing_ws_var__');
         add_line('m/VS/BadWs', 'FW/1', 'Out1/1');

         add_block('simulink/Ports & Subsystems/Subsystem', 'm/VS/BadFile', 'VariantControl', 'MODE == 3');
         delete_line('m/VS/BadFile', 'In1/1', 'Out1/1');
         delete_block('m/VS/BadFile/In1');
         add_block('simulink/Sources/From File', 'm/VS/BadFile/FF', 'FileName', 'nonexistent_fx1_inactive.mat');
         add_line('m/VS/BadFile', 'FF/1', 'Out1/1');

         add_block('simulink/Ports & Subsystems/Subsystem', 'm/VS/BadEnum', 'VariantControl', 'MODE == 4');
         delete_line('m/VS/BadEnum', 'In1/1', 'Out1/1');
         delete_block('m/VS/BadEnum/In1');
         add_block('simulink/Sources/Enumerated Constant', 'm/VS/BadEnum/EC', ...
             'OutDataTypeStr', 'Enum: NoSuchEnumFx1', 'Value', 'NoSuchEnumFx1.Missing');
         add_line('m/VS/BadEnum', 'EC/1', 'Out1/1');

         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         MODE = 1;
         out = sim('m');",
    );
    holds(&mut e, "all(abs(out.yout - 7) < 1e-12)");
}

// Line 1 — Source: public Simulink Variant Source reference (blocks exclusively
// feeding inactive Variant Source ports are pruned before input resolution).
// Analytic: MODE = 1 selects port 1 Constant(9) -> output 9 at every step;
// inactive ports fed by invalid From Workspace, From File, and Enumerated Constant
// blocks must not error.
#[test]
fn fx1_inactive_variant_source_skips_from_workspace_file_and_enum() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear MODE missing_vs_var__;
         new_system('m');
         add_block('simulink/Sources/Constant', 'm/Good', 'Value', '9');
         add_block('simulink/Sources/From Workspace', 'm/BadWs', 'VariableName', 'missing_vs_var__');
         add_block('simulink/Sources/From File', 'm/BadFile', 'FileName', 'nonexistent_vs_fx1.mat');
         add_block('simulink/Sources/Enumerated Constant', 'm/BadEnum', ...
             'OutDataTypeStr', 'Enum: NoSuchEnumVs', 'Value', 'NoSuchEnumVs.Missing');
         add_block('simulink/Signal Routing/Variant Source', 'm/VS', ...
             'VariantControls', {'MODE == 1', 'MODE == 2', 'MODE == 3', 'MODE == 4'});
         add_block('simulink/Sinks/Out1', 'm/Out1');
         add_line('m', 'Good/1', 'VS/1');
         add_line('m', 'BadWs/1', 'VS/2');
         add_line('m', 'BadFile/1', 'VS/3');
         add_line('m', 'BadEnum/1', 'VS/4');
         add_line('m', 'VS/1', 'Out1/1');
         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         MODE = 1;
         out = sim('m');",
    );
    holds(&mut e, "all(abs(out.yout - 9) < 1e-12)");
}

// Line 2 — Source: public Simulink Variant Subsystem & Mask workspace docs.
// Analytic: input u = 3; enclosing mask defines Mode = 2 (shadowing base Mode = 1)
// and MaskInitialization computes scale = Mode + 3 = 5. Variant Subsystem control
// `Mode == 2` selects Gain(scale) -> 3 * 5 = 15. Switching mask Mode to 1 selects
// Gain(2) -> 3 * 2 = 6.
#[test]
fn fx1_variant_subsystem_sees_enclosing_mask_variables() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear Mode;
         Mode = 1;
         new_system('m');
         add_block('simulink/Sources/Constant', 'm/U', 'Value', '3');
         add_block('simulink/Ports & Subsystems/Subsystem', 'm/Masked');
         delete_line('m/Masked', 'In1/1', 'Out1/1');
         add_block('simulink/Ports & Subsystems/Variant Subsystem', 'm/Masked/VS');
         add_line('m/Masked', 'In1/1', 'VS/1');
         add_line('m/Masked', 'VS/1', 'Out1/1');

         add_block('simulink/Math Operations/Gain', 'm/Masked/VS/G1', ...
             'Gain', '2', 'VariantControl', 'Mode == 1');
         add_block('simulink/Math Operations/Gain', 'm/Masked/VS/G2', ...
             'Gain', 'scale', 'VariantControl', 'Mode == 2');

         set_param('m/Masked', ...
             'Mask', 'on', ...
             'MaskVariables', 'Mode=@1;', ...
             'MaskValueString', '2', ...
             'MaskInitialization', 'scale = Mode + 3;');

         add_block('simulink/Sinks/Out1', 'm/Out1');
         add_line('m', 'U/1', 'Masked/1');
         add_line('m', 'Masked/1', 'Out1/1');
         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out2 = sim('m');",
    );
    holds(&mut e, "all(abs(out2.yout - 15) < 1e-12)");

    run(
        &mut e,
        "set_param('m/Masked', 'MaskValueString', '1');
         out1 = sim('m');",
    );
    holds(&mut e, "all(abs(out1.yout - 6) < 1e-12)");
}

// Line 2 — Source: public Simulink Variant Source / Variant Sink & Mask workspace docs.
// Analytic: Sel = 2 in enclosing mask selects Constant(11) via Variant Source and
// routes through Variant Sink branch 2 (Gain 3 -> 33); Sel = 1 selects Constant(4)
// and branch 1 (Gain 2 -> 8).
#[test]
fn fx1_variant_source_and_sink_see_enclosing_mask_variables() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); clear Sel;
         new_system('m');
         add_block('simulink/Ports & Subsystems/Subsystem', 'm/Masked');
         delete_line('m/Masked', 'In1/1', 'Out1/1');
         delete_block('m/Masked/In1');
         add_block('simulink/Sinks/Out1', 'm/Masked/Out2');

         add_block('simulink/Sources/Constant', 'm/Masked/C1', 'Value', '4');
         add_block('simulink/Sources/Constant', 'm/Masked/C2', 'Value', '11');
         add_block('simulink/Signal Routing/Variant Source', 'm/Masked/VSrc', ...
             'VariantControls', {'Sel == 1', 'Sel == 2'});
         add_block('simulink/Signal Routing/Variant Sink', 'm/Masked/VSnk', ...
             'VariantControls', {'Sel == 1', 'Sel == 2'});
         add_block('simulink/Math Operations/Gain', 'm/Masked/G1', 'Gain', '2');
         add_block('simulink/Math Operations/Gain', 'm/Masked/G2', 'Gain', '3');

         add_line('m/Masked', 'C1/1', 'VSrc/1');
         add_line('m/Masked', 'C2/1', 'VSrc/2');
         add_line('m/Masked', 'VSrc/1', 'VSnk/1');
         add_line('m/Masked', 'VSnk/1', 'G1/1');
         add_line('m/Masked', 'G1/1', 'Out1/1');
         add_line('m/Masked', 'VSnk/2', 'G2/1');
         add_line('m/Masked', 'G2/1', 'Out2/1');

         set_param('m/Masked', ...
             'Mask', 'on', ...
             'MaskVariables', 'Sel=@1;', ...
             'MaskValueString', '2');

         add_block('simulink/Sinks/Out1', 'm/Y1');
         add_block('simulink/Sinks/Out1', 'm/Y2');
         add_line('m', 'Masked/1', 'Y1/1');
         add_line('m', 'Masked/2', 'Y2/1');
         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out2 = sim('m');",
    );
    holds(
        &mut e,
        "all(abs(out2.yout(:, 1)) < 1e-12) && all(abs(out2.yout(:, 2) - 33) < 1e-12)",
    );

    run(
        &mut e,
        "set_param('m/Masked', 'MaskValueString', '1');
         out1 = sim('m');",
    );
    holds(
        &mut e,
        "all(abs(out1.yout(:, 1) - 8) < 1e-12) && all(abs(out1.yout(:, 2)) < 1e-12)",
    );
}

// Line 3 — Source: public Simulink SubSystem Mask parameters reference.
// Verifies get_param(sub, 'Mask') and get_param(sub, 'MaskType') for unmasked
// subsystems, user-masked subsystems (with and without MaskType), mask turned
// back off, and masked library blocks (PID Controller).
#[test]
fn fx1_get_param_mask_and_mask_type_on_user_subsystem() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         new_system('m');
         add_block('simulink/Ports & Subsystems/Subsystem', 'm/Plain');
         add_block('simulink/Ports & Subsystems/Subsystem', 'm/TypedMask');
         set_param('m/TypedMask', 'Mask', 'on', 'MaskType', 'AffineGain', ...
             'MaskVariables', 'k=@1;', 'MaskValueString', '3');
         add_block('simulink/Ports & Subsystems/Subsystem', 'm/EmptyMask');
         set_param('m/EmptyMask', 'Mask', 'on');
         add_block('simulink/Continuous/PID Controller', 'm/PID');",
    );
    holds(&mut e, "strcmp(get_param('m/Plain', 'Mask'), 'off')");
    holds(&mut e, "strcmp(get_param('m/Plain', 'MaskType'), '')");
    holds(&mut e, "strcmp(get_param('m/TypedMask', 'Mask'), 'on')");
    holds(
        &mut e,
        "strcmp(get_param('m/TypedMask', 'MaskType'), 'AffineGain')",
    );
    holds(&mut e, "strcmp(get_param('m/EmptyMask', 'Mask'), 'on')");
    holds(&mut e, "strcmp(get_param('m/EmptyMask', 'MaskType'), '')");
    holds(&mut e, "strcmp(get_param('m/PID', 'Mask'), 'on')");
    holds(&mut e, "strcmp(get_param('m/PID', 'MaskType'), 'PID 1dof')");

    run(&mut e, "set_param('m/TypedMask', 'Mask', 'off');");
    holds(&mut e, "strcmp(get_param('m/TypedMask', 'Mask'), 'off')");
}

// Line 4 — Source: public Simulink .mdl file format (trailing MatData section).
// Analytic: Constant(6) * Gain(2) = 12; trailing MatData { ... } is ignored.
#[test]
fn fx1_mdl_ignores_trailing_matdata_section() {
    let dir = tempfile::tempdir().unwrap();
    let mdl_path = dir.path().join("matdata_model.mdl");
    let src = r#"Model {
  Name "matdata_model"
  StopTime "1.0"
  Solver "FixedStepDiscrete"
  FixedStep "0.5"
  SaveFormat "Array"
  System {
    Name "matdata_model"
    Block {
      BlockType Constant
      Name "C"
      Position [20, 20, 50, 50]
      Value "6"
    }
    Block {
      BlockType Gain
      Name "G"
      Position [90, 20, 120, 50]
      Gain "2"
    }
    Block {
      BlockType Outport
      Name "Y"
      Position [160, 20, 190, 50]
      Port "1"
    }
    Line {
      SrcBlock "C"
      SrcPort 1
      DstBlock "G"
      DstPort 1
    }
    Line {
      SrcBlock "G"
      SrcPort 1
      DstBlock "Y"
      DstPort 1
    }
  }
}
MatData {
  NumRecords 1
  DataRecord {
    Tag DataTag0
    Data "  %)30     .    B     8    (     0         "
    "  #$%      \"     0         "
  }
}
"#;
    fs::write(&mdl_path, src).unwrap();

    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "bdclose('all');
             load_system('{}');
             out = sim('matdata_model');",
            quoted(&mdl_path)
        ),
    );
    holds(&mut e, "all(abs(out.yout - 12) < 1e-12)");
}

// Line 4 — Source: public Simulink .mdl file format (trailing Stateflow section).
// Stateflow charts are not supported and must produce a clear error.
#[test]
fn fx1_mdl_rejects_trailing_stateflow_with_clear_error() {
    let base_model = r#"Model {
  Name "sf_model"
  System {
    Name "sf_model"
    Block {
      BlockType Constant
      Name "C"
      Position [20, 20, 50, 50]
      Value "1"
    }
    Block {
      BlockType Outport
      Name "Y"
      Position [100, 20, 130, 50]
      Port "1"
    }
    Line {
      SrcBlock "C"
      SrcPort 1
      DstBlock "Y"
      DstPort 1
    }
  }
}
"#;
    let with_sf = format!(
        "{base_model}Stateflow {{\n  machine {{\n    id 1\n    name \"sf_model\"\n  }}\n}}\n"
    );
    let with_both = format!(
        "{base_model}MatData {{\n  NumRecords 0\n}}\nStateflow {{\n  machine {{\n    id 1\n  }}\n}}\n"
    );
    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);
    let err1 = mdl::from_mdl_str(&with_sf, "sf_model", &mut h, &cancel)
        .expect_err("expected Stateflow rejection");
    assert!(
        err1.contains("Stateflow charts are not supported"),
        "expected clear Stateflow error, got: {err1}"
    );
    let err2 = mdl::from_mdl_str(&with_both, "sf_model", &mut h, &cancel)
        .expect_err("expected Stateflow rejection after MatData");
    assert!(
        err2.contains("Stateflow charts are not supported"),
        "expected clear Stateflow error, got: {err2}"
    );
}

// Line 5 — Source: parity check for shared .mdl / .slx block-decoding helpers
// (Position, SourceBlock normalization, Reference resolution, BlockMirror ->
// Orientation='left'). Analytic: u = 5 > 3 (Compare To Constant) -> 1.
#[test]
fn fx1_mdl_and_slx_shared_block_helpers_parity() {
    let mdl_src = r#"Model {
  Name "parity_mdl"
  StopTime "1"
  Solver "FixedStepDiscrete"
  FixedStep "0.5"
  SaveFormat "Array"
  System {
    Name "parity_mdl"
    Block {
      BlockType Constant
      Name "U"
      Position [10, 20, 40, 50]
      Value "5"
      BlockMirror "on"
    }
    Block {
      BlockType Reference
      Name "Cmp"
      Position [80, 20, 120, 50]
      SourceBlock "Simulink/Logic and Bit\nOperations/Compare\nTo Constant"
      SourceType "Compare To Constant"
      relop ">"
      const "3"
    }
    Block {
      BlockType Outport
      Name "Y"
      Position [160, 20, 190, 50]
      Port "1"
    }
    Line {
      SrcBlock "U"
      SrcPort 1
      DstBlock "Cmp"
      DstPort 1
    }
    Line {
      SrcBlock "Cmp"
      SrcPort 1
      DstBlock "Y"
      DstPort 1
    }
  }
}
"#;
    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);
    let d_mdl = mdl::from_mdl_str(mdl_src, "parity_mdl", &mut h, &cancel).unwrap();
    let u_mdl = &d_mdl.blocks[d_mdl.block_index("U").unwrap()];
    assert_eq!(u_mdl.position, [10., 20., 40., 50.]);
    assert_eq!(
        u_mdl.attrs[u_mdl.attr_index("Orientation").unwrap()].1,
        "left"
    );
    let cmp_mdl = &d_mdl.blocks[d_mdl.block_index("Cmp").unwrap()];
    assert_eq!(cmp_mdl.mask_type, "Compare To Constant");

    let slx_bytes = slx::to_slx_bytes(&d_mdl).unwrap();
    let d_slx = slx::from_slx_bytes(&slx_bytes, "parity_slx", &mut h, &cancel).unwrap();
    let u_slx = &d_slx.blocks[d_slx.block_index("U").unwrap()];
    assert_eq!(u_slx.position, [10., 20., 40., 50.]);
    assert_eq!(
        u_slx.attrs[u_slx.attr_index("Orientation").unwrap()].1,
        "left"
    );
    let cmp_slx = &d_slx.blocks[d_slx.block_index("Cmp").unwrap()];
    assert_eq!(cmp_slx.mask_type, "Compare To Constant");
}

// Line 6 — Source: ISO/IEC 29500-2 OPC Content Types rules.
// Every ZIP member (other than [Content_Types].xml) must be covered by a
// <Default> extension or an <Override> part name; uncovered members error
// naming the uncovered part.
#[test]
fn fx1_slx_content_types_rejects_uncovered_zip_member() {
    let rels = br#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.mathworks.com/simulink/2010/relationships/blockDiagram" Target="simulink/blockdiagram.xml"/>
  <Relationship Id="rId2" Type="http://schemas.mathworks.com/simulink/2014/relationships/configSetInfo" Target="simulink/configSetInfo.xml"/>
</Relationships>"#;
    let csi = br#"<?xml version="1.0" encoding="utf-8"?>
<ConfigSetInfo>
  <ConfigSet Name="Configuration" PartName="/simulink/configSet0.xml" Active="true"/>
</ConfigSetInfo>"#;
    let cs0 = br#"<?xml version="1.0" encoding="utf-8"?>
<ConfigSet>
  <P Name="Solver">FixedStepDiscrete</P>
  <P Name="FixedStep">0.5</P>
  <P Name="StopTime">1</P>
</ConfigSet>"#;
    let bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Constant" Name="C" SID="1">
        <P Name="Position">[20, 20, 50, 50]</P>
        <P Name="Value">4</P>
      </Block>
      <Block BlockType="Outport" Name="Y" SID="2">
        <P Name="Position">[100, 20, 130, 50]</P>
      </Block>
      <Line>
        <P Name="Src">1#out:1</P>
        <P Name="Dst">2#in:1</P>
      </Line>
    </System>
  </Model>
</ModelInformation>"#;
    let ct_base = br#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/simulink/blockdiagram.xml" ContentType="application/vnd.mathworks.simulink.blockDiagram+xml"/>
  <Override PartName="/simulink/configSetInfo.xml" ContentType="application/vnd.mathworks.simulink.configSetInfo+xml"/>
  <Override PartName="/simulink/configSet0.xml" ContentType="application/vnd.mathworks.simulink.configSet+xml"/>
</Types>"#;

    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);

    // Uncovered extra member `.bin` must be rejected with its name in the error.
    let bad_bytes = slx::opc::write_opc_zip(&[
        ("[Content_Types].xml", ct_base),
        ("_rels/.rels", rels),
        ("simulink/blockdiagram.xml", bd),
        ("simulink/configSetInfo.xml", csi),
        ("simulink/configSet0.xml", cs0),
        ("simulink/extra/notes.bin", b"opaque"),
    ])
    .unwrap();
    let err = slx::from_slx_bytes(&bad_bytes, "uncovered_bin", &mut h, &cancel)
        .expect_err("expected uncovered member error");
    assert!(
        err.contains("simulink/extra/notes.bin"),
        "expected error to name uncovered part, got: {err}"
    );

    // Missing `xml` default while `simulink/configSet0.xml` has no Override:
    let ct_no_cs0 = br#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Override PartName="/simulink/blockdiagram.xml" ContentType="application/vnd.mathworks.simulink.blockDiagram+xml"/>
  <Override PartName="/simulink/configSetInfo.xml" ContentType="application/vnd.mathworks.simulink.configSetInfo+xml"/>
</Types>"#;
    let bad_xml_bytes = slx::opc::write_opc_zip(&[
        ("[Content_Types].xml", ct_no_cs0),
        ("_rels/.rels", rels),
        ("simulink/blockdiagram.xml", bd),
        ("simulink/configSetInfo.xml", csi),
        ("simulink/configSet0.xml", cs0),
    ])
    .unwrap();
    let err2 = slx::from_slx_bytes(&bad_xml_bytes, "uncovered_xml", &mut h, &cancel)
        .expect_err("expected uncovered xml part error");
    assert!(
        err2.contains("simulink/configSet0.xml"),
        "expected error to name uncovered part, got: {err2}"
    );

    // Covering the `.bin` part with an <Override> makes it load cleanly.
    let ct_override = br#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/simulink/blockdiagram.xml" ContentType="application/vnd.mathworks.simulink.blockDiagram+xml"/>
  <Override PartName="/simulink/configSetInfo.xml" ContentType="application/vnd.mathworks.simulink.configSetInfo+xml"/>
  <Override PartName="/simulink/configSet0.xml" ContentType="application/vnd.mathworks.simulink.configSet+xml"/>
  <Override PartName="/simulink/extra/notes.bin" ContentType="application/octet-stream"/>
</Types>"#;
    let ok_bytes = slx::opc::write_opc_zip(&[
        ("[Content_Types].xml", ct_override),
        ("_rels/.rels", rels),
        ("simulink/blockdiagram.xml", bd),
        ("simulink/configSetInfo.xml", csi),
        ("simulink/configSet0.xml", cs0),
        ("simulink/extra/notes.bin", b"opaque"),
    ])
    .unwrap();
    slx::from_slx_bytes(&ok_bytes, "covered_override", &mut h, &cancel).unwrap();

    // Covering the `.bin` part with a <Default Extension="bin"> also loads cleanly.
    let ct_default = br#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="bin" ContentType="application/octet-stream"/>
  <Override PartName="/simulink/blockdiagram.xml" ContentType="application/vnd.mathworks.simulink.blockDiagram+xml"/>
  <Override PartName="/simulink/configSetInfo.xml" ContentType="application/vnd.mathworks.simulink.configSetInfo+xml"/>
  <Override PartName="/simulink/configSet0.xml" ContentType="application/vnd.mathworks.simulink.configSet+xml"/>
</Types>"#;
    let ok_default_bytes = slx::opc::write_opc_zip(&[
        ("[Content_Types].xml", ct_default),
        ("_rels/.rels", rels),
        ("simulink/blockdiagram.xml", bd),
        ("simulink/configSetInfo.xml", csi),
        ("simulink/configSet0.xml", cs0),
        ("simulink/extra/notes.bin", b"opaque"),
    ])
    .unwrap();
    slx::from_slx_bytes(&ok_default_bytes, "covered_default", &mut h, &cancel).unwrap();
}

// Line 6 — Source: existing authored .slx fixtures and MatRust SLX writer.
// Legacy fixtures without [Content_Types].xml and freshly saved .slx models
// both load and pass independent OPC validation.
#[test]
fn fx1_slx_content_types_keeps_fixtures_and_roundtrip_loading() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let cancel = AtomicBool::new(false);
    let mut h = Handles::default();
    for rel in [
        "tests/fixtures/slx/slx-import-1512/chain.slx",
        "tests/fixtures/slx/slx-import-1512/feedback.slx",
        "tests/fixtures/slx/slx-import-1512/large.slx",
        "tests/fixtures/slx/slx-inherited-rate-admission-1526/chain.slx",
        "tests/fixtures/slx/slx-inherited-rate-admission-1526/feedback.slx",
    ] {
        let p = root.join(rel);
        slx::load_file(&p, &mut h, &cancel)
            .unwrap_or_else(|e| panic!("fixture {} failed to load: {e}", p.display()));
    }

    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("fx1_rt.slx");
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "bdclose('all');
             new_system('fx1_rt');
             add_block('simulink/Sources/Constant', 'fx1_rt/C', 'Value', '5');
             add_block('simulink/Sinks/Out1', 'fx1_rt/Y');
             add_line('fx1_rt', 'C/1', 'Y/1');
             set_param('fx1_rt', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
             save_system('fx1_rt', '{}');
             bdclose('fx1_rt');
             load_system('{}');
             out = sim('fx1_rt');",
            quoted(&slx_path),
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);
    holds(&mut e, "all(abs(out.yout - 5) < 1e-12)");
}

// Line 7 — Source: public MathWorks integer-derived enumeration docs
// (calling ClassName(underlyingValue) returns the matching enumeration member;
// unknown values error naming the class).
#[test]
fn fx1_int_enum_call_by_underlying_value() {
    let (_dir, mut e) = setup(&[("TrafficLight.m", TRAFFIC_LIGHT), ("OpMode.m", OP_MODE)]);
    holds(
        &mut e,
        "TrafficLight(2) == TrafficLight.Green && strcmp(class(TrafficLight(2)), 'TrafficLight') && int32(TrafficLight(2)) == 2",
    );
    holds(
        &mut e,
        "TrafficLight(int32(0)) == TrafficLight.Red && TrafficLight(uint8(1)) == TrafficLight.Yellow",
    );
    holds(
        &mut e,
        "OpMode(-1) == OpMode.Idle && int8(OpMode(-1)) == int8(-1) && OpMode(2) == OpMode.Run",
    );
    // Vector conversion by value.
    run(&mut e, "v = TrafficLight([0, 2]);");
    holds(
        &mut e,
        "numel(v) == 2 && all(v == [TrafficLight.Red, TrafficLight.Green]) && all(int32(v) == int32([0, 2]))",
    );
    // Works inside Enumerated Constant Value expression.
    run(
        &mut e,
        "bdclose('all');
         new_system('m');
         add_block('simulink/Sources/Enumerated Constant', 'm/EC', ...
             'OutDataTypeStr', 'Enum: TrafficLight', 'Value', 'TrafficLight(2)');
         add_block('simulink/Sinks/Out1', 'm/Y');
         add_line('m', 'EC/1', 'Y/1');
         set_param('m', 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out = sim('m');",
    );
    holds(
        &mut e,
        "strcmp(class(out.yout), 'int32') && all(out.yout == int32(2))",
    );

    // Unknown and non-integer values error naming the class.
    let err_unknown = error(&mut e, "TrafficLight(99)");
    assert!(
        err_unknown.contains("TrafficLight"),
        "expected class name in error, got: {err_unknown}"
    );
    let err_frac = error(&mut e, "TrafficLight(1.5)");
    assert!(
        err_frac.contains("TrafficLight"),
        "expected class name in error, got: {err_frac}"
    );
    let err_op = error(&mut e, "OpMode(5)");
    assert!(
        err_op.contains("OpMode"),
        "expected class name in error, got: {err_op}"
    );
}

// Line 7 — Source: public MathWorks enumeration comparison docs
// (`TrafficLight.Green == "Green"` string object compares like `'Green'`).
#[test]
fn fx1_enum_string_object_comparison() {
    let (_dir, mut e) = setup(&[("TrafficLight.m", TRAFFIC_LIGHT), ("Day.m", DAY_ENUM)]);
    holds(
        &mut e,
        "TrafficLight.Green == \"Green\" && ~(TrafficLight.Green == \"Red\")",
    );
    holds(
        &mut e,
        "\"Green\" == TrafficLight.Green && TrafficLight.Green ~= \"Red\" && ~(TrafficLight.Green ~= \"Green\")",
    );
    // Stored string variable (Array::Str) and functional eq/isequal.
    run(&mut e, "s = \"Green\"; s_red = \"Red\";");
    holds(
        &mut e,
        "TrafficLight.Green == s && s == TrafficLight.Green && TrafficLight.Green ~= s_red",
    );
    holds(
        &mut e,
        "eq(TrafficLight.Green, \"Green\") && eq(\"Green\", TrafficLight.Green) && isequal(TrafficLight.Green, \"Green\")",
    );
    // Vector enum vs string array & missing string.
    holds(
        &mut e,
        "isequal([TrafficLight.Red, TrafficLight.Green] == [\"Red\", \"Yellow\"], [true, false])",
    );
    holds(
        &mut e,
        "~(TrafficLight.Green == string(missing)) && (TrafficLight.Green ~= string(missing))",
    );
    // Non-integer enumeration also compares with string objects.
    holds(&mut e, "Day.Mon == \"Mon\" && \"Wed\" == Day.Wed");
}
