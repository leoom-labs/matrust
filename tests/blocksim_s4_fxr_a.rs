//! Block simulation stage 4 code review fixes `fxr-a` (items 1, 3, 4, 5, 8, 16, 17, 20):
//! `.slx`/`.mdl` readers, writer, OPC atomic save, port numbering, and ModelReference fallback.
//!
//! Expected values come from closed-form analytic arithmetic and public Simulink
//! file-format semantics (never MATLAB).
use matrust::blocksim::{
    diagram::{BlockRec, Diagram, Handles, MAX_VALUE, PortKind, PortRef},
    library, mdl,
    slx::{self, opc},
};
use matrust::{Array, Engine};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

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

fn minimal_slx_bytes(blockdiagram_xml: &[u8]) -> Vec<u8> {
    let ct = br#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
</Types>"#;
    let rels = br#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="bd" Target="simulink/blockdiagram.xml" Type="http://schemas.mathworks.com/simulink/2010/relationships/blockDiagram"/>
  <Relationship Id="csi" Target="simulink/configSetInfo.xml" Type="http://schemas.mathworks.com/simulink/2014/relationships/configSetInfo"/>
</Relationships>"#;
    let csi = br#"<?xml version="1.0" encoding="utf-8"?>
<ConfigSetInfo>
  <ConfigSet PartName="/simulink/configSet0.xml" Active="true">Configuration</ConfigSet>
</ConfigSetInfo>"#;
    let cs0 = br#"<?xml version="1.0" encoding="utf-8"?>
<ConfigSet>
  <P Name="StartTime">0.0</P>
  <P Name="StopTime">1.0</P>
  <P Name="Solver">FixedStepDiscrete</P>
  <P Name="FixedStep">0.5</P>
  <P Name="SaveFormat">Array</P>
</ConfigSet>"#;
    opc::write_opc_zip(&[
        ("[Content_Types].xml", ct),
        ("_rels/.rels", rels),
        ("simulink/blockdiagram.xml", blockdiagram_xml),
        ("simulink/configSetInfo.xml", csi),
        ("simulink/configSet0.xml", cs0),
    ])
    .unwrap()
}

// Item 1: MDL lexer panics on escaped Unicode in quoted and bracketed quoted properties.
// Analytic: Constant(3) -> Out1 yields 3; escaped Unicode in quoted Description and
// bracketed property must not panic.
#[test]
fn fxra_item1_mdl_lexer_escaped_unicode_no_panic() {
    let mdl_src = r#"Model {
  Name "esc_uni"
  System {
    Name "esc_uni"
    Block {
      BlockType Constant
      Name "C"
      Value "3"
      Description "caf\é"
      ExtraBracketed ["caf\é", 1]
    }
    Block {
      BlockType Outport
      Name "Out1"
      Port "1"
    }
    Line {
      SrcBlock "C"
      SrcPort 1
      DstBlock "Out1"
      DstPort 1
    }
  }
}
"#;
    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);
    let d = mdl::from_mdl_str(mdl_src, "esc_uni", &mut h, &cancel)
        .expect("MDL with escaped Unicode should parse without panicking");
    let c_idx = d.block_index("C").unwrap();
    let desc_idx = d.blocks[c_idx].attr_index("Description").unwrap();
    assert_eq!(d.blocks[c_idx].attrs[desc_idx].1, "caf\\é");
}

// Item 3: User Subsystem whose MaskType collides with a library row ('Slider Gain')
// and user Subsystem whose Mask is turned off while retaining MaskInitialization.
// Analytic:
// - UserSub with MaskType='Slider Gain' and internal Gain=5 on input 2 -> 10 (NOT Slider Gain default 2).
// - OffMaskSub with Mask='off' and retained MaskInitialization='k = 99;' uses base k=3 -> 2*3 = 6
//   and stays Mask='off' after SLX round-trip.
#[test]
fn fxra_item3_user_subsystem_masktype_collision_and_off_mask_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("user_mask_collision.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "bdclose('all'); k = 3;
             m = 'user_mask_collision';
             new_system(m);
             add_block('simulink/Sources/Constant', [m '/U'], 'Value', '2');

             % User subsystem with MaskType colliding with library 'Slider Gain'
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/FakeSlider']);
             delete_line([m '/FakeSlider'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/FakeSlider/G'], 'Gain', '5');
             add_line([m '/FakeSlider'], 'In1/1', 'G/1');
             add_line([m '/FakeSlider'], 'G/1', 'Out1/1');
             set_param([m '/FakeSlider'], 'Mask', 'on', 'MaskType', 'Slider Gain');

             % User subsystem whose mask was turned off while retaining MaskInitialization
             add_block('simulink/Ports & Subsystems/Subsystem', [m '/OffMask']);
             delete_line([m '/OffMask'], 'In1/1', 'Out1/1');
             add_block('simulink/Math Operations/Gain', [m '/OffMask/G'], 'Gain', 'k');
             add_line([m '/OffMask'], 'In1/1', 'G/1');
             add_line([m '/OffMask'], 'G/1', 'Out1/1');
             set_param([m '/OffMask'], 'Mask', 'on', 'MaskInitialization', 'k = 99;');
             set_param([m '/OffMask'], 'Mask', 'off');

             add_block('simulink/Sinks/Out1', [m '/Out1']);
             add_block('simulink/Sinks/Out1', [m '/Out2']);
             add_line(m, 'U/1', 'FakeSlider/1');
             add_line(m, 'FakeSlider/1', 'Out1/1');
             add_line(m, 'U/1', 'OffMask/1');
             add_line(m, 'OffMask/1', 'Out2/1');
             set_param(m, 'Solver', 'FixedStepDiscrete', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
             before = sim(m);
             save_system(m, '{}');
             bdclose(m);",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);
    let reloaded = slx::load_file(&slx_path, &mut h, &cancel).unwrap();
    let fake_idx = reloaded.block_index("FakeSlider").unwrap();
    assert_eq!(reloaded.blocks[fake_idx].block_type, "SubSystem");
    assert_eq!(
        reloaded.blocks[fake_idx].mask_type, "",
        "FakeSlider must remain a user SubSystem, not a Slider Gain library block"
    );
    assert_eq!(
        reloaded.blocks[fake_idx].param("MaskType"),
        Some("Slider Gain")
    );
    assert!(
        reloaded.block_in("FakeSlider", "G").is_some(),
        "internal Gain block inside FakeSlider must survive round-trip"
    );

    let off_idx = reloaded.block_index("OffMask").unwrap();
    assert_eq!(
        reloaded.blocks[off_idx].param("Mask"),
        Some("off"),
        "Mask='off' must remain off after round-trip even with retained MaskInitialization"
    );
    assert_eq!(
        reloaded.blocks[off_idx].param("MaskInitialization"),
        Some("k = 99;")
    );

    run(
        &mut e,
        &format!(
            "load_system('{}');
             after = sim('user_mask_collision');",
            quoted(&slx_path),
        ),
    );
    holds(&mut e, "all(abs(before.yout(:,1) - 10) < 1e-12)");
    holds(&mut e, "all(abs(before.yout(:,2) - 6) < 1e-12)");
    holds(&mut e, "all(abs(after.yout(:,1) - 10) < 1e-12)");
    holds(&mut e, "all(abs(after.yout(:,2) - 6) < 1e-12)");
    holds(
        &mut e,
        "strcmp(get_param('user_mask_collision/OffMask', 'Mask'), 'off')",
    );
}

// Item 4: Save must reject an SLX that exceeds the reader's 2,000,000 XML event limit
// before overwriting an existing valid file on disk.
#[test]
fn fxra_item4_slx_save_rejects_over_event_limit_and_preserves_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("plant.slx");

    // First save a valid small model to plant.slx.
    let mut h = Handles::default();
    let mut good = Diagram::new("plant", h.next());
    let c = good
        .insert_block(
            BlockRec::from_library(library::lookup("simulink/Sources/Constant").unwrap(), "C"),
            &mut h,
        )
        .unwrap();
    good.set_block_param(c, "Value", "7", &mut h).unwrap();
    slx::save_file(&good, &slx_path).unwrap();
    let original_bytes = fs::read(&slx_path).unwrap();

    // Build 32 blocks whose Description each has MAX_VALUE (65,536) ampersands:
    // 32 * 65,536 = 2,097,152 XML GeneralRef events (> MAX_XML_EVENTS = 2,000,000),
    // while blockdiagram.xml would be ~10 MiB (< 32 MiB part limit).
    let amps = "&".repeat(MAX_VALUE);
    let mut bad = Diagram::new("plant", h.next());
    for i in 0..32 {
        let idx = bad
            .insert_block(
                BlockRec::from_library(
                    library::lookup("simulink/Sources/Constant").unwrap(),
                    &format!("C{i}"),
                ),
                &mut h,
            )
            .unwrap();
        let desc_k = bad.blocks[idx].attr_index("Description").unwrap();
        bad.set_block_attr(idx, desc_k, &amps).unwrap();
    }

    let err = slx::save_file(&bad, &slx_path)
        .expect_err("save_file must reject a diagram whose XML exceeds MAX_XML_EVENTS");
    assert!(
        err.to_ascii_lowercase().contains("event"),
        "expected event-limit error, got: {err}"
    );
    assert_eq!(
        fs::read(&slx_path).unwrap(),
        original_bytes,
        "failed save must leave existing plant.slx untouched"
    );
}

// Item 5: SLX save must not truncate or destroy a pre-existing sibling `<name>.part` file.
#[test]
fn fxra_item5_slx_save_preserves_existing_part_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("plant.slx");
    let sibling_part = dir.path().join("plant.slx.part");
    let sentinel = b"pre-existing user sibling file -- must not be touched";
    fs::write(&sibling_part, sentinel).unwrap();

    let mut h = Handles::default();
    let d = Diagram::new("plant", h.next());
    slx::save_file(&d, &slx_path).unwrap();

    assert!(slx_path.is_file(), "plant.slx should be created");
    assert!(
        sibling_part.is_file(),
        "pre-existing plant.slx.part must still exist"
    );
    assert_eq!(
        fs::read(&sibling_part).unwrap(),
        sentinel,
        "pre-existing plant.slx.part contents must be untouched"
    );
    assert_opc_valid(&slx_path);
}

// Item 8: Imported defaults must not expand beyond the aggregate decoded model memory
// budget in either SLX or MDL (tiny ~90 KiB input with 1 x 64 KiB Description default
// applied to 520 blocks = ~34 MiB > 32 MiB budget).
#[test]
fn fxra_item8_default_amplification_rejected_in_slx_and_mdl() {
    let big_desc = "x".repeat(MAX_VALUE);
    let n_blocks = 520usize; // 520 * 65,536 = 34,078,720 bytes (> 32 MiB = 33,554,432)

    // 1. SLX path
    let mut bd = String::with_capacity(big_desc.len() + n_blocks * 64 + 512);
    bd.push_str(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <ModelInformation Version=\"0.9\">\n\
         <Model>\n\
         <BlockDefaults><P Name=\"Description\">",
    );
    bd.push_str(&big_desc);
    bd.push_str("</P></BlockDefaults>\n<System>\n");
    for i in 1..=n_blocks {
        bd.push_str(&format!(
            "<Block BlockType=\"Gain\" Name=\"G{i}\" SID=\"{i}\"/>\n"
        ));
    }
    bd.push_str("</System>\n</Model>\n</ModelInformation>\n");
    let slx_bytes = minimal_slx_bytes(bd.as_bytes());
    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);
    let slx_err = slx::from_slx_bytes(&slx_bytes, "amp_slx", &mut h, &cancel)
        .expect_err("SLX default amplification beyond memory budget must be rejected");
    assert!(
        slx_err.to_ascii_lowercase().contains("budget")
            || slx_err.to_ascii_lowercase().contains("memory")
            || slx_err.to_ascii_lowercase().contains("limit"),
        "expected budget/limit error for SLX, got: {slx_err}"
    );

    // 2. MDL path
    let mut mdl_src = String::with_capacity(big_desc.len() + n_blocks * 64 + 512);
    mdl_src.push_str("Model {\n  Name \"amp_mdl\"\n  BlockDefaults {\n    Description \"");
    mdl_src.push_str(&big_desc);
    mdl_src.push_str("\"\n  }\n  System {\n    Name \"amp_mdl\"\n");
    for i in 1..=n_blocks {
        mdl_src.push_str(&format!(
            "    Block {{\n      BlockType Gain\n      Name \"G{i}\"\n    }}\n"
        ));
    }
    mdl_src.push_str("  }\n}\n");
    let mdl_err = mdl::from_mdl_str(&mdl_src, "amp_mdl", &mut h, &cancel)
        .expect_err("MDL default amplification beyond memory budget must be rejected");
    assert!(
        mdl_err.to_ascii_lowercase().contains("budget")
            || mdl_err.to_ascii_lowercase().contains("memory")
            || mdl_err.to_ascii_lowercase().contains("limit"),
        "expected budget/limit error for MDL, got: {mdl_err}"
    );
}

// Item 16: SLX and MDL import of a wired Model block without explicit Ports metadata,
// plus verification against the actual child interface (out-of-range wire rejected).
// Analytic: child_gain multiplies input 4 by 3 -> output 12.
#[test]
fn fxra_item16_wired_modelref_without_ports_metadata_slx_and_mdl() {
    let dir = tempfile::tempdir().unwrap();
    let child_slx = dir.path().join("child_gain.slx");
    let parent_slx = dir.path().join("parent_noports_slx.slx");
    let parent_mdl = dir.path().join("parent_noports_mdl.mdl");
    let bad_parent_slx = dir.path().join("parent_badwire.slx");

    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();

    // Save a 1-in, 1-out child model: y = 3 * u.
    run(
        &mut e,
        &format!(
            "bdclose('all');
             new_system('child_gain');
             add_block('simulink/Sources/In1', 'child_gain/In1');
             add_block('simulink/Math Operations/Gain', 'child_gain/G', 'Gain', '3');
             add_block('simulink/Sinks/Out1', 'child_gain/Out1');
             add_line('child_gain', 'In1/1', 'G/1');
             add_line('child_gain', 'G/1', 'Out1/1');
             save_system('child_gain', '{}');
             bdclose('child_gain');",
            quoted(&child_slx),
        ),
    );

    // Parent SLX: wired ModelReference WITHOUT <P Name="Ports">
    let parent_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Constant" Name="U" SID="1">
        <P Name="Value">4</P>
      </Block>
      <Block BlockType="ModelReference" Name="Ref" SID="2">
        <P Name="ModelNameDialog">child_gain</P>
      </Block>
      <Block BlockType="Outport" Name="Out1" SID="3">
        <P Name="Port">1</P>
      </Block>
      <Line><P Name="Src">1#out:1</P><P Name="Dst">2#in:1</P></Line>
      <Line><P Name="Src">2#out:1</P><P Name="Dst">3#in:1</P></Line>
    </System>
  </Model>
</ModelInformation>"#;
    fs::write(&parent_slx, minimal_slx_bytes(parent_bd)).unwrap();

    run(
        &mut e,
        &format!(
            "load_system('{}');
             out_slx = sim('parent_noports_slx');
             bdclose('all');",
            quoted(&parent_slx),
        ),
    );
    holds(&mut e, "all(abs(out_slx.yout - 12) < 1e-12)");

    // Parent MDL: wired ModelReference WITHOUT Ports property
    let parent_mdl_src = r#"Model {
  Name "parent_noports_mdl"
  StartTime "0"
  StopTime "1"
  Solver "FixedStepDiscrete"
  FixedStep "0.5"
  SaveFormat "Array"
  System {
    Name "parent_noports_mdl"
    Block {
      BlockType Constant
      Name "U"
      Value "4"
    }
    Block {
      BlockType ModelReference
      Name "Ref"
      ModelNameDialog "child_gain"
    }
    Block {
      BlockType Outport
      Name "Out1"
      Port "1"
    }
    Line {
      SrcBlock "U"
      SrcPort 1
      DstBlock "Ref"
      DstPort 1
    }
    Line {
      SrcBlock "Ref"
      SrcPort 1
      DstBlock "Out1"
      DstPort 1
    }
  }
}
"#;
    fs::write(&parent_mdl, parent_mdl_src).unwrap();

    run(
        &mut e,
        &format!(
            "load_system('{}');
             out_mdl = sim('parent_noports_mdl');
             bdclose('all');",
            quoted(&parent_mdl),
        ),
    );
    holds(&mut e, "all(abs(out_mdl.yout - 12) < 1e-12)");

    // Verification: wired to input port 2 when child_gain only has 1 input must fail on load_system.
    let bad_parent_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Constant" Name="U" SID="1">
        <P Name="Value">4</P>
      </Block>
      <Block BlockType="ModelReference" Name="Ref" SID="2">
        <P Name="ModelNameDialog">child_gain</P>
      </Block>
      <Block BlockType="Outport" Name="Out1" SID="3">
        <P Name="Port">1</P>
      </Block>
      <Line><P Name="Src">1#out:1</P><P Name="Dst">2#in:2</P></Line>
      <Line><P Name="Src">2#out:1</P><P Name="Dst">3#in:1</P></Line>
    </System>
  </Model>
</ModelInformation>"#;
    fs::write(&bad_parent_slx, minimal_slx_bytes(bad_parent_bd)).unwrap();
    let err = error(
        &mut e,
        &format!("load_system('{}');", quoted(&bad_parent_slx)),
    );
    assert!(
        err.contains("input port 2") || err.contains("1 input port"),
        "expected mismatched inferred port error, got: {err}"
    );
}

// Item 17: MDL nested subsystem with explicit Port 2 Outport listed before an implicit
// Outport must assign Port 1 to the implicit Outport, and both MDL and SLX must reject
// duplicate or invalid explicit port numbers.
// Analytic: OutFirst (implicit -> Port 1) = 10, OutSecond (explicit Port 2) = 20.
#[test]
fn fxra_item17_mdl_and_slx_explicit_implicit_port_numbering() {
    let dir = tempfile::tempdir().unwrap();
    let mdl_path = dir.path().join("port_gap_mdl.mdl");

    let mdl_src = r#"Model {
  Name "port_gap_mdl"
  StartTime "0"
  StopTime "1"
  Solver "FixedStepDiscrete"
  FixedStep "0.5"
  SaveFormat "Array"
  System {
    Name "port_gap_mdl"
    Block {
      BlockType SubSystem
      Name "Sub"
      System {
        Name "Sub"
        Block {
          BlockType Constant
          Name "C10"
          Value "10"
        }
        Block {
          BlockType Constant
          Name "C20"
          Value "20"
        }
        Block {
          BlockType Outport
          Name "OutSecond"
          Port "2"
        }
        Block {
          BlockType Outport
          Name "OutFirst"
        }
        Line {
          SrcBlock "C20"
          SrcPort 1
          DstBlock "OutSecond"
          DstPort 1
        }
        Line {
          SrcBlock "C10"
          SrcPort 1
          DstBlock "OutFirst"
          DstPort 1
        }
      }
    }
    Block {
      BlockType Outport
      Name "Y1"
      Port "1"
    }
    Block {
      BlockType Outport
      Name "Y2"
      Port "2"
    }
    Line {
      SrcBlock "Sub"
      SrcPort 1
      DstBlock "Y1"
      DstPort 1
    }
    Line {
      SrcBlock "Sub"
      SrcPort 2
      DstBlock "Y2"
      DstPort 1
    }
  }
}
"#;
    fs::write(&mdl_path, mdl_src).unwrap();

    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "bdclose('all');
             load_system('{}');
             out = sim('port_gap_mdl');",
            quoted(&mdl_path),
        ),
    );
    holds(&mut e, "all(abs(out.yout(:,1) - 10) < 1e-12)");
    holds(&mut e, "all(abs(out.yout(:,2) - 20) < 1e-12)");

    // Reject duplicate explicit port numbers in MDL and SLX.
    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);
    let dup_mdl = r#"Model {
  Name "dup_mdl"
  System {
    Name "dup_mdl"
    Block { BlockType Outport Name "A" Port "1" }
    Block { BlockType Outport Name "B" Port "1" }
  }
}
"#;
    assert!(
        mdl::from_mdl_str(dup_mdl, "dup_mdl", &mut h, &cancel).is_err(),
        "duplicate explicit Outport Port 1 must be rejected in MDL"
    );

    let invalid_mdl = r#"Model {
  Name "inv_mdl"
  System {
    Name "inv_mdl"
    Block { BlockType Outport Name "A" Port "0" }
  }
}
"#;
    assert!(
        mdl::from_mdl_str(invalid_mdl, "inv_mdl", &mut h, &cancel).is_err(),
        "invalid explicit Outport Port 0 must be rejected in MDL"
    );

    let dup_slx = minimal_slx_bytes(
        br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Outport" Name="A" SID="1"><P Name="Port">1</P></Block>
      <Block BlockType="Outport" Name="B" SID="2"><P Name="Port">1</P></Block>
    </System>
  </Model>
</ModelInformation>"#,
    );
    assert!(
        slx::from_slx_bytes(&dup_slx, "dup_slx", &mut h, &cancel).is_err(),
        "duplicate explicit Outport Port 1 must be rejected in SLX"
    );

    let invalid_slx = minimal_slx_bytes(
        br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Outport" Name="A" SID="1"><P Name="Port">abc</P></Block>
    </System>
  </Model>
</ModelInformation>"#,
    );
    assert!(
        slx::from_slx_bytes(&invalid_slx, "inv_slx", &mut h, &cancel).is_err(),
        "invalid explicit Outport Port 'abc' must be rejected in SLX"
    );
}

// Item 20: Case-insensitive parameter defaults must not override explicit per-block
// values, and ambiguous case-variant duplicates within a single tier must be rejected
// in both SLX and MDL.
// Analytic: Constant(3) * Gain(5) = 15 (NOT 3 * 2 = 6 from lowercase default 'gain').
#[test]
fn fxra_item20_case_insensitive_precedence_and_ambiguous_duplicates() {
    let mut h = Handles::default();
    let cancel = AtomicBool::new(false);

    // 1. SLX: lowercase default 'gain'=2 vs explicit 'Gain'=5 -> must resolve to 5.
    let slx_prec = minimal_slx_bytes(
        br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <BlockParameterDefaults>
      <Block BlockType="Gain">
        <P Name="gain">2</P>
      </Block>
    </BlockParameterDefaults>
    <System>
      <Block BlockType="Constant" Name="U" SID="1"><P Name="Value">3</P></Block>
      <Block BlockType="Gain" Name="G" SID="2"><P Name="Gain">5</P></Block>
      <Block BlockType="Outport" Name="Out1" SID="3"><P Name="Port">1</P></Block>
      <Line><P Name="Src">1#out:1</P><P Name="Dst">2#in:1</P></Line>
      <Line><P Name="Src">2#out:1</P><P Name="Dst">3#in:1</P></Line>
    </System>
  </Model>
</ModelInformation>"#,
    );
    let d_slx = slx::from_slx_bytes(&slx_prec, "ci_slx", &mut h, &cancel).unwrap();
    let g_slx = d_slx.block_index("G").unwrap();
    assert_eq!(
        d_slx.blocks[g_slx].param("Gain"),
        Some("5"),
        "explicit Gain=5 must win over lowercase default gain=2 in SLX"
    );

    // 2. MDL: lowercase default 'gain'=2 vs explicit 'Gain'=5 -> must resolve to 5.
    let mdl_prec = r#"Model {
  Name "ci_mdl"
  BlockParameterDefaults {
    Block {
      BlockType Gain
      gain "2"
    }
  }
  System {
    Name "ci_mdl"
    Block {
      BlockType Gain
      Name "G"
      Gain "5"
    }
  }
}
"#;
    let d_mdl = mdl::from_mdl_str(mdl_prec, "ci_mdl", &mut h, &cancel).unwrap();
    let g_mdl = d_mdl.block_index("G").unwrap();
    assert_eq!(
        d_mdl.blocks[g_mdl].param("Gain"),
        Some("5"),
        "explicit Gain=5 must win over lowercase default gain=2 in MDL"
    );

    // 3. Ambiguous case-variant duplicates within a single tier must be rejected (SLX + MDL).
    let slx_ambig = minimal_slx_bytes(
        br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Gain" Name="G" SID="1">
        <P Name="Gain">5</P>
        <P Name="gain">2</P>
      </Block>
    </System>
  </Model>
</ModelInformation>"#,
    );
    assert!(
        slx::from_slx_bytes(&slx_ambig, "ambig_slx", &mut h, &cancel).is_err(),
        "ambiguous Gain/gain within one SLX block must be rejected"
    );

    let mdl_ambig = r#"Model {
  Name "ambig_mdl"
  System {
    Name "ambig_mdl"
    Block {
      BlockType Gain
      Name "G"
      Gain "5"
      gain "2"
    }
  }
}
"#;
    assert!(
        mdl::from_mdl_str(mdl_ambig, "ambig_mdl", &mut h, &cancel).is_err(),
        "ambiguous Gain/gain within one MDL block must be rejected"
    );

    // Also verify end-to-end sim on the SLX precedence model: 3 * 5 = 15.
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("ci_slx.slx");
    fs::write(&slx_path, &slx_prec).unwrap();
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "bdclose('all');
             load_system('{}');
             out = sim('ci_slx');",
            quoted(&slx_path),
        ),
    );
    holds(&mut e, "all(abs(out.yout - 15) < 1e-12)");
}

// Keep PortKind/PortRef imported only if needed — also test direct Diagram::insert_block
// gap-filling when an Outport already holds Port 2.
#[test]
fn fxra_item17_diagram_insert_block_fills_port_gap() {
    let mut h = Handles::default();
    let mut d = Diagram::new("gap_diag", h.next());
    let sub = d
        .insert_block(
            BlockRec::from_library(
                library::lookup("simulink/Ports & Subsystems/Subsystem").unwrap(),
                "Sub",
            ),
            &mut h,
        )
        .unwrap();
    let scope = d.inner_path(sub);

    let mut out2 = BlockRec::from_library(library::lookup("simulink/Sinks/Out1").unwrap(), "Out2");
    out2.parent = scope.clone();
    let idx2 = d.insert_block(out2, &mut h).unwrap();
    let k2 = d.blocks[idx2].param_index("Port").unwrap();
    d.blocks[idx2].params[k2].1 = "2".to_owned();

    let mut out1 = BlockRec::from_library(library::lookup("simulink/Sinks/Out1").unwrap(), "Out1");
    out1.parent = scope;
    let idx1 = d.insert_block(out1, &mut h).unwrap();

    assert_eq!(d.blocks[idx2].param("Port"), Some("2"));
    assert_eq!(
        d.blocks[idx1].param("Port"),
        Some("1"),
        "insert_block must pick unused Port 1 instead of colliding with existing Port 2"
    );
    // Sanity check PortRef/PortKind imports are used cleanly.
    assert_eq!(
        PortRef {
            block: idx1,
            port: 1,
            kind: PortKind::Inport,
        }
        .port,
        1
    );
}

// Fault 348: a file with blocks that the library does not have was
// refused with inner names (SID, SourceBlock), the path twice, and only the
// first such block.
#[test]
fn a_model_file_with_unknown_blocks_names_them_all_in_words() {
    let dir = std::env::temp_dir().join(format!("matrust-foreign-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let load = |name: &str, blocks: &str| {
        let xml = format!(
            r#"<ModelInformation Version="0.9"><Model><System>{blocks}</System></Model></ModelInformation>"#
        );
        let file = dir.join(format!("{name}.slx"));
        fs::write(&file, minimal_slx_bytes(xml.as_bytes())).unwrap();
        let mut e = Engine::default();
        let err = error(&mut e, &format!("load_system('{}');", quoted(&file)));
        holds(&mut e, "isempty(find_system)");
        let path = file.display().to_string();
        assert_eq!(err.matches(&path).count(), 1, "{err}");
        err.split_once(&format!("{path}: ")).unwrap().1.to_string()
    };
    let gain = |sid: usize| format!(r#"<Block BlockType="Gain" Name="G{sid}" SID="{sid}"/>"#);
    let from = |sid: usize, name: &str, source: &str| {
        let kind = source.rsplit('/').next().unwrap();
        format!(
            r#"<Block BlockType="Reference" Name="{name}" SID="{sid}"><P Name="SourceBlock">{source}</P><P Name="SourceType">{kind}</P></Block>"#
        )
    };
    let shaft = from(2, "Shaft", "fl_lib/Mechanical/Rotational Elements/Inertia");
    let line = r#"<Line><P Name="Src">1#out:1</P><P Name="Dst">2#in:1</P></Line>"#;
    assert_eq!(
        load("one", &format!("{}{shaft}{line}", gain(1))),
        "it has a block that MatRust does not have.\n\
         'Shaft' (Inertia) comes from Simscape. MatRust has no physical blocks.\n\
         Remove this block from the model, or ask for a version of the model without it."
    );
    let inside = format!(
        r#"<Block BlockType="SubSystem" Name="Drive" SID="3"><System>{}{}</System></Block>"#,
        from(4, "Solver&#10;setup", "nesl_utility/Solver Configuration"),
        gain(5)
    );
    let own = from(6, "Pump", "plant_parts/Pump") + &from(7, "Old", "plant_parts/Valve");
    let kind = r#"<Block BlockType="WarpDrive" Name="Hyper" SID="8"/>"#;
    assert_eq!(
        load("many", &format!("{shaft}{inside}{own}{kind}{}", gain(1))),
        "it has blocks that MatRust does not have.\n\
         'Shaft' (Inertia) and 'Drive/Solver setup' (Solver Configuration) come from Simscape. \
         MatRust has no physical blocks.\n\
         'Pump' and 'Old' (Valve) come from the library 'plant_parts'.\n\
         'Hyper' (WarpDrive) is not in the block library.\n\
         Remove these blocks from the model, or ask for a version of the model without them."
    );
    // A long list stays readable.
    let many: String = (1..=12)
        .map(|i| from(i, &format!("B{i}"), "fl_lib/Mass"))
        .collect();
    let long = load("long", &many);
    assert!(
        long.contains("'B8' (Mass) and 4 more come from Simscape."),
        "{long}"
    );
    fs::remove_dir_all(&dir).unwrap();
}
