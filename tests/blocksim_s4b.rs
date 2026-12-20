//! Block simulation stage 4, piece `s4b`: `.slx` OPC ZIP + XML writer,
//! `save_system(m, 'file.slx')`, and independent Python OPC/XML validator
//! (`tool/slx-opc-check.py`).
//!
//! Behaviour follows ISO/IEC 29500-2 (OPC), the public Simulink documentation
//! ("Save Models in the SLX File Format", `save_system`), and
//! `docs/ref/blocksim-s4-slx-format.md`.
use matrust::blocksim::diagram::Handles;
use matrust::blocksim::file;
use matrust::blocksim::slx::opc::{self, Element, Package};
use matrust::{Array, Engine};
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
    run(e, &format!("ok__ = double(all({condition}));"));
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

fn quoted(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "''")
}

fn opc_checker_script() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tool/slx-opc-check.py")
}

fn run_opc_check(path: &Path) -> std::process::Output {
    let script = opc_checker_script();
    assert!(
        script.is_file(),
        "missing validator at {}",
        script.display()
    );
    let python = if cfg!(windows) { "python" } else { "python3" };
    Command::new(python)
        .arg(&script)
        .arg(path)
        .output()
        .unwrap_or_else(|e| panic!("failed to invoke {python} {}: {e}", script.display()))
}

fn assert_opc_valid(path: &Path) {
    let out = run_opc_check(path);
    assert!(
        out.status.success(),
        "slx-opc-check failed on {}:\nstdout:\n{}\nstderr:\n{}",
        path.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn read_slx_xml(path: &Path, part: &str) -> Element {
    let bytes = std::fs::read(path).unwrap();
    let cancel = AtomicBool::new(false);
    let mut pkg = Package::new(&bytes, &cancel).unwrap();
    let data = pkg.part(part).unwrap();
    opc::parse_xml(&data, &cancel).unwrap()
}

fn read_slx_part_text(path: &Path, part: &str) -> String {
    let bytes = std::fs::read(path).unwrap();
    let cancel = AtomicBool::new(false);
    let mut pkg = Package::new(&bytes, &cancel).unwrap();
    String::from_utf8(pkg.part(part).unwrap()).unwrap()
}

#[test]
fn blocksim_s4b_save_system_writes_slx_and_passes_independent_opc_check() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("msd.slx");
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();

    // Continuous mass-spring-damper: x'' + 0.5*x' + 4*x = 0, x(0) = 1, x'(0) = 0.
    run(
        &mut e,
        "new_system('m');
         add_block('simulink/Continuous/Integrator','m/Vel','InitialCondition','0');
         add_block('simulink/Continuous/Integrator','m/Pos','InitialCondition','1');
         add_block('simulink/Math Operations/Gain','m/Spring','Gain','-4');
         add_block('simulink/Math Operations/Gain','m/Damper','Gain','-0.5');
         add_block('simulink/Math Operations/Sum','m/Sum','Inputs','++');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Sum/1','Vel/1');
         add_line('m','Vel/1','Pos/1');
         add_line('m','Pos/1','Spring/1');
         add_line('m','Vel/1','Damper/1');
         add_line('m','Spring/1','Sum/1');
         add_line('m','Damper/1','Sum/2');
         add_line('m','Pos/1','Out1/1');
         set_param('m','Solver','ode45','StopTime','5','RelTol','1e-6','AbsTol','1e-8');",
    );

    run(
        &mut e,
        &format!("saved = save_system('m', '{}');", quoted(&slx_path)),
    );
    assert!(slx_path.is_file());
    holds(&mut e, "endsWith(saved, 'msd.slx')");
    assert_opc_valid(&slx_path);

    // Default save_system without extension still writes .mrsim.
    run(
        &mut e,
        "new_system('defm');
         add_block('simulink/Sources/Constant','defm/C');
         fdef = save_system('defm');",
    );
    holds(&mut e, "endsWith(fdef, 'defm.mrsim')");
    assert!(dir.path().join("defm.mrsim").is_file());
}

#[test]
fn blocksim_s4b_opc_content_types_and_rels_exact() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("cfg.slx");
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('cfg');
         add_block('simulink/Sources/Step','cfg/S');
         add_block('simulink/Sinks/Out1','cfg/Out1');
         add_line('cfg','S/1','Out1/1');
         set_param('cfg','Solver','ode15s','SolverType','Variable-step', ...
             'StartTime','0.5','StopTime','12.5','RelTol','1e-5','AbsTol','1e-7','MaxStep','0.1');",
    );
    run(
        &mut e,
        &format!("save_system('cfg', '{}');", quoted(&slx_path)),
    );
    assert_opc_valid(&slx_path);

    let bytes = std::fs::read(&slx_path).unwrap();
    let cancel = AtomicBool::new(false);
    let pkg = Package::new(&bytes, &cancel).unwrap();
    assert_eq!(
        pkg.part_names(),
        &[
            "[Content_Types].xml",
            "_rels/.rels",
            "simulink/blockdiagram.xml",
            "simulink/configSetInfo.xml",
            "simulink/configSet0.xml",
        ]
    );

    let ct = read_slx_xml(&slx_path, "[Content_Types].xml");
    assert_eq!(ct.name, "Types");
    assert_eq!(ct.attr("xmlns"), Some(opc::CONTENT_TYPES_NS));
    let overrides: Vec<(&str, &str)> = ct
        .children_named("Override")
        .map(|el| {
            (
                el.attr("PartName").unwrap_or(""),
                el.attr("ContentType").unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        overrides,
        vec![
            ("/simulink/blockdiagram.xml", opc::CT_BLOCK_DIAGRAM),
            ("/simulink/configSetInfo.xml", opc::CT_CONFIG_SET_INFO),
            ("/simulink/configSet0.xml", opc::CT_CONFIG_SET),
        ]
    );

    let rels = read_slx_xml(&slx_path, "_rels/.rels");
    assert_eq!(rels.name, "Relationships");
    assert_eq!(rels.attr("xmlns"), Some(opc::RELS_NS));
    let rel_list: Vec<(&str, &str, &str)> = rels
        .children_named("Relationship")
        .map(|el| {
            (
                el.attr("Id").unwrap_or(""),
                el.attr("Target").unwrap_or(""),
                el.attr("Type").unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        rel_list,
        vec![
            (
                "blockDiagram",
                "simulink/blockdiagram.xml",
                opc::REL_BLOCK_DIAGRAM
            ),
            (
                "configSetInfo",
                "simulink/configSetInfo.xml",
                opc::REL_CONFIG_SET_INFO
            ),
        ]
    );

    let csi = read_slx_xml(&slx_path, "simulink/configSetInfo.xml");
    assert_eq!(csi.name, "ConfigSetInfo");
    let active = csi.one("ConfigSet").unwrap();
    assert_eq!(active.attr("Active"), Some("true"));
    assert_eq!(active.attr("PartName"), Some("/simulink/configSet0.xml"));

    let cs0 = read_slx_xml(&slx_path, "simulink/configSet0.xml");
    assert_eq!(cs0.name, "ConfigSet");
    let props = cs0.properties().unwrap();
    assert_eq!(props.get("Solver").map(String::as_str), Some("ode15s"));
    assert_eq!(props.get("StartTime").map(String::as_str), Some("0.5"));
    assert_eq!(props.get("StopTime").map(String::as_str), Some("12.5"));
    assert_eq!(props.get("RelTol").map(String::as_str), Some("1e-5"));
    assert_eq!(props.get("AbsTol").map(String::as_str), Some("1e-7"));
    assert_eq!(props.get("MaxStep").map(String::as_str), Some("0.1"));
}

#[test]
fn blocksim_s4b_masked_library_blocks_emit_reference_elements() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("masked_lib.slx");
    let mut e = Engine::default();

    let script = "function y = fcn(u)\nif u > 0 && u < 10\n  y = u * 2;\nelse\n  y = 0;\nend\n";
    let script_matlab = script.replace('\n', "\\n");
    run(
        &mut e,
        &format!(
            "new_system('masked_lib');
             add_block('simulink/Sources/Constant','masked_lib/C','Value','3');
             add_block('simulink/Continuous/PID Controller','masked_lib/PID','P','2','I','0.5','D','0.1');
             add_block('simulink/Math Operations/Slider Gain','masked_lib/SG','Gain','1.5','Low','0','High','5');
             add_block('simulink/Logic and Bit Operations/Compare To Constant','masked_lib/Cmp','relop','>=','const','1.0');
             add_block('simulink/User-Defined Functions/MATLAB Function','masked_lib/MF');
             set_param('masked_lib/MF','Script',sprintf('{script_matlab}'));
             add_block('simulink/Sinks/Out1','masked_lib/Out1');
             add_line('masked_lib','C/1','PID/1');
             add_line('masked_lib','PID/1','SG/1');
             add_line('masked_lib','SG/1','MF/1');
             add_line('masked_lib','MF/1','Cmp/1');
             add_line('masked_lib','Cmp/1','Out1/1');
             save_system('masked_lib', '{}');",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    let raw_bd = read_slx_part_text(&slx_path, "simulink/blockdiagram.xml");
    assert!(raw_bd.contains("&amp;&amp;"), "expected XML-escaped &&");
    assert!(raw_bd.contains("&lt;"), "expected XML-escaped <");
    assert!(raw_bd.contains("&gt;"), "expected XML-escaped >");

    let bd = read_slx_xml(&slx_path, "simulink/blockdiagram.xml");
    let sys = bd.one("Model").unwrap().one("System").unwrap();
    let find_block = |name: &str| {
        sys.children_named("Block")
            .find(|b| b.attr("Name") == Some(name))
            .unwrap_or_else(|| panic!("missing block {name}"))
    };

    let pid = find_block("PID");
    assert_eq!(pid.attr("BlockType"), Some("Reference"));
    let pid_p = pid.properties().unwrap();
    assert_eq!(
        pid_p.get("SourceBlock").map(String::as_str),
        Some("simulink/Continuous/PID Controller")
    );
    assert_eq!(
        pid_p.get("SourceType").map(String::as_str),
        Some("PID 1dof")
    );
    assert_eq!(pid_p.get("P").map(String::as_str), Some("2"));

    let sg = find_block("SG");
    assert_eq!(sg.attr("BlockType"), Some("Reference"));
    let sg_p = sg.properties().unwrap();
    assert_eq!(
        sg_p.get("SourceBlock").map(String::as_str),
        Some("simulink/Math Operations/Slider Gain")
    );
    assert_eq!(
        sg_p.get("SourceType").map(String::as_str),
        Some("Slider Gain")
    );
    assert_eq!(sg_p.get("Gain").map(String::as_str), Some("1.5"));

    let cmp = find_block("Cmp");
    assert_eq!(cmp.attr("BlockType"), Some("Reference"));
    let cmp_p = cmp.properties().unwrap();
    assert_eq!(
        cmp_p.get("SourceBlock").map(String::as_str),
        Some("simulink/Logic and Bit Operations/Compare To Constant")
    );
    assert_eq!(
        cmp_p.get("SourceType").map(String::as_str),
        Some("Compare To Constant")
    );
    assert_eq!(cmp_p.get("relop").map(String::as_str), Some(">="));

    let mf = find_block("MF");
    assert_eq!(mf.attr("BlockType"), Some("Reference"));
    let mf_p = mf.properties().unwrap();
    assert_eq!(
        mf_p.get("SourceBlock").map(String::as_str),
        Some("simulink/User-Defined Functions/MATLAB Function")
    );
    assert_eq!(
        mf_p.get("SourceType").map(String::as_str),
        Some("MATLAB Function")
    );
    assert_eq!(mf_p.get("Script").map(String::as_str), Some(script));
}

#[test]
fn blocksim_s4b_nested_subsystems_masks_and_control_ports() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("subs.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "new_system('subs');
             add_block('simulink/Sources/Constant','subs/U','Value','2');
             add_block('simulink/Sources/Clock','subs/Clk');
             % Nested masked subsystem
             add_block('simulink/Ports & Subsystems/Subsystem','subs/Outer');
             set_param('subs/Outer','Mask','on','MaskType','OuterMask', ...
                 'MaskVariables','k=@1;lbl=&2;', ...
                 'MaskValueString','3.5|fast', ...
                 'MaskPromptString','Gain k|Label', ...
                 'MaskInitialization','k2 = 2*k;');
             delete_line('subs/Outer','In1/1','Out1/1');
             add_block('simulink/Ports & Subsystems/Subsystem','subs/Outer/Inner');
             add_line('subs/Outer','In1/1','Inner/1');
             add_line('subs/Outer','Inner/1','Out1/1');
             % Enabled Subsystem
             add_block('simulink/Ports & Subsystems/Enabled Subsystem','subs/EnSub');
             add_line('subs','U/1','EnSub/1');
             add_line('subs','Clk/1','EnSub/Enable');
             % Triggered Subsystem
             add_block('simulink/Ports & Subsystems/Triggered Subsystem','subs/TrSub');
             add_line('subs','U/1','TrSub/1');
             add_line('subs','Clk/1','TrSub/Trigger');
             % If + If Action Subsystem
             add_block('simulink/Ports & Subsystems/If','subs/IfBlk','IfExpression','u1 > 0');
             add_block('simulink/Ports & Subsystems/If Action Subsystem','subs/ActSub');
             add_block('simulink/Ports & Subsystems/Action Port','subs/ActSub/Action');
             add_line('subs','Clk/1','IfBlk/1');
             add_line('subs','U/1','ActSub/1');
             add_line('subs','IfBlk/1','ActSub/2');
             % Integrator with state port
             add_block('simulink/Continuous/Integrator','subs/Int','ShowStatePort','on');
             add_block('simulink/Sinks/Out1','subs/OutState');
             add_line('subs','U/1','Int/1');
             add_line('subs','Int/State','OutState/1');
             add_line('subs','U/1','Outer/1');
             save_system('subs', '{}');",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    let raw_bd = read_slx_part_text(&slx_path, "simulink/blockdiagram.xml");
    assert!(raw_bd.contains("#enable:1"), "expected #enable:1 in XML");
    assert!(raw_bd.contains("#trigger:1"), "expected #trigger:1 in XML");
    assert!(
        raw_bd.contains("#ifaction:1"),
        "expected #ifaction:1 in XML"
    );
    assert!(raw_bd.contains("#state:1"), "expected #state:1 in XML");

    let bd = read_slx_xml(&slx_path, "simulink/blockdiagram.xml");
    let sys = bd.one("Model").unwrap().one("System").unwrap();
    let outer = sys
        .children_named("Block")
        .find(|b| b.attr("Name") == Some("Outer"))
        .unwrap();
    assert_eq!(outer.attr("BlockType"), Some("SubSystem"));
    let mask = outer.one("Mask").unwrap();
    assert_eq!(mask.one("Type").unwrap().text, "OuterMask");
    assert_eq!(mask.one("Initialization").unwrap().text, "k2 = 2*k;");
    let mps: Vec<_> = mask.children_named("MaskParameter").collect();
    assert_eq!(mps.len(), 2);
    assert_eq!(mps[0].attr("Name"), Some("k"));
    assert_eq!(mps[0].attr("Evaluate"), Some("on"));
    assert_eq!(mps[0].attr("Value"), Some("3.5"));
    assert_eq!(mps[0].one("Prompt").unwrap().text, "Gain k");
    assert_eq!(mps[1].attr("Name"), Some("lbl"));
    assert_eq!(mps[1].attr("Evaluate"), Some("off"));
    assert_eq!(mps[1].attr("Value"), Some("fast"));
    assert_eq!(mps[1].one("Prompt").unwrap().text, "Label");

    // Verify nested inner subsystem <System> inside Outer's <System>.
    let outer_sys = outer.one("System").unwrap();
    let inner = outer_sys
        .children_named("Block")
        .find(|b| b.attr("Name") == Some("Inner"))
        .unwrap();
    assert_eq!(inner.attr("BlockType"), Some("SubSystem"));
    let inner_sys = inner.one("System").unwrap();
    assert!(
        inner_sys
            .children_named("Block")
            .any(|b| b.attr("BlockType") == Some("Inport"))
    );
}

#[test]
fn blocksim_s4b_fanout_branches_port_signals_and_buses() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("routing.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "new_system('routing');
             add_block('simulink/Sources/Constant','routing/C1','Value','1');
             add_block('simulink/Sources/Constant','routing/C2','Value','2');
             add_block('simulink/Math Operations/Gain','routing/G1','Gain','3');
             add_block('simulink/Math Operations/Gain','routing/G2','Gain','4');
             add_block('simulink/Signal Routing/Bus Creator','routing/BC','Inputs','2');
             add_block('simulink/Signal Routing/Bus Selector','routing/BS','OutputSignals','sig_a,sig_b');
             add_block('simulink/Signal Routing/Goto','routing/Go','GotoTag','bus_tag','TagVisibility','scoped');
             add_block('simulink/Signal Routing/Goto Tag Visibility','routing/Vis','GotoTag','bus_tag');
             add_block('simulink/Signal Routing/From','routing/Fr','GotoTag','bus_tag');
             add_block('simulink/Sinks/Out1','routing/Out1');
             add_block('simulink/Sinks/Out1','routing/Out2');
             % Fan-out from C1 to both G1 and G2
             add_line('routing','C1/1','G1/1');
             add_line('routing','C1/1','G2/1');
             % Signal naming & logging on G1 and C2
             ph1 = get_param('routing/G1','PortHandles');
             set_param(ph1.Outport(1),'Name','sig_a','DataLogging','on');
             ph2 = get_param('routing/C2','PortHandles');
             set_param(ph2.Outport(1),'Name','sig_b');
             add_line('routing','G1/1','BC/1');
             add_line('routing','C2/1','BC/2');
             add_line('routing','BC/1','Go/1');
             add_line('routing','Fr/1','BS/1');
             add_line('routing','BS/1','Out1/1');
             add_line('routing','G2/1','Out2/1');
             save_system('routing', '{}');",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    let bd = read_slx_xml(&slx_path, "simulink/blockdiagram.xml");
    let sys = bd.one("Model").unwrap().one("System").unwrap();

    // Fan-out line has <Branch> children.
    let fanout = sys
        .children_named("Line")
        .find(|l| l.children_named("Branch").count() == 2)
        .expect("expected a 2-way fan-out <Line> with <Branch> children");
    assert!(fanout.properties().unwrap().contains_key("Src"));

    // G1 has <Port> with PortNumber=1, Name=sig_a, DataLogging=on.
    let g1 = sys
        .children_named("Block")
        .find(|b| b.attr("Name") == Some("G1"))
        .unwrap();
    let port = g1.one("Port").unwrap();
    let p_props = port.properties().unwrap();
    assert_eq!(p_props.get("PortNumber").map(String::as_str), Some("1"));
    assert_eq!(p_props.get("Name").map(String::as_str), Some("sig_a"));
    assert_eq!(p_props.get("DataLogging").map(String::as_str), Some("on"));

    // BusCreator, BusSelector, Goto, From, GotoTagVisibility all present.
    let block_types: Vec<&str> = sys
        .children_named("Block")
        .filter_map(|b| b.attr("BlockType"))
        .collect();
    for expected in [
        "BusCreator",
        "BusSelector",
        "Goto",
        "From",
        "GotoTagVisibility",
    ] {
        assert!(
            block_types.contains(&expected),
            "missing {expected} in {block_types:?}"
        );
    }
}

#[test]
fn blocksim_s4b_model_workspace_and_special_names() {
    let dir = tempfile::tempdir().unwrap();
    let slx_path = dir.path().join("ws_special.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "new_system('ws_special');
             hws = get_param('ws_special','ModelWorkspace');
             assignin(hws,'A',[1 2; 3 4]);
             assignin(hws,'K',3.25);
             assignin(hws,'N',int32(7));
             add_block('simulink/Sources/Constant','ws_special/A//B \"x\" <y> & z','Value','K');
             add_block('simulink/Sinks/Out1','ws_special/Out1');
             add_line('ws_special','A//B \"x\" <y> & z/1','Out1/1');
             save_system('ws_special', '{}');",
            quoted(&slx_path),
        ),
    );
    assert_opc_valid(&slx_path);

    let bytes = std::fs::read(&slx_path).unwrap();
    let cancel = AtomicBool::new(false);
    let pkg = Package::new(&bytes, &cancel).unwrap();
    assert!(pkg.has_part("simulink/modelworkspace.xml"));

    // Content types override and _rels/.rels entry for modelworkspace.xml.
    let ct = read_slx_xml(&slx_path, "[Content_Types].xml");
    assert!(ct.children_named("Override").any(|o| {
        o.attr("PartName") == Some("/simulink/modelworkspace.xml")
            && o.attr("ContentType") == Some(opc::CT_MODEL_WORKSPACE)
    }));
    let rels = read_slx_xml(&slx_path, "_rels/.rels");
    assert!(rels.children_named("Relationship").any(|r| {
        r.attr("Id") == Some("modelWorkspace")
            && r.attr("Target") == Some("simulink/modelworkspace.xml")
            && r.attr("Type") == Some(opc::REL_MODEL_WORKSPACE)
    }));

    // ModelWorkspace XML contains A, K, N and decodes cleanly.
    let mw = read_slx_xml(&slx_path, "simulink/modelworkspace.xml");
    assert_eq!(mw.name, "ModelWorkspace");
    assert_eq!(mw.attr("Format"), Some("matrust-workspace"));
    let vars: Vec<(&str, &str)> = mw
        .children_named("Variable")
        .map(|v| (v.attr("Name").unwrap_or(""), v.text.as_str()))
        .collect();
    assert_eq!(vars.len(), 3);
    assert_eq!(vars[0].0, "A");
    assert_eq!(vars[1].0, "K");
    assert_eq!(vars[2].0, "N");
    for (_, json) in &vars {
        let stored: matrust::blocksim::workspace::StoredArray =
            serde_json::from_str(json).expect("valid workspace JSON");
        matrust::blocksim::workspace::decode(stored, &cancel).expect("workspace decode succeeds");
    }

    // Special characters in block Name are preserved unescaped after XML parse.
    let bd = read_slx_xml(&slx_path, "simulink/blockdiagram.xml");
    let sys = bd.one("Model").unwrap().one("System").unwrap();
    assert!(
        sys.children_named("Block")
            .any(|b| b.attr("Name") == Some("A/B \"x\" <y> & z"))
    );
}

#[test]
fn blocksim_s4b_empty_model_and_size_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let empty_slx = dir.path().join("empty_ok.slx");
    let mut e = Engine::default();

    run(
        &mut e,
        &format!(
            "new_system('empty_ok'); save_system('empty_ok', '{}');",
            quoted(&empty_slx)
        ),
    );
    assert!(empty_slx.is_file());
    assert_opc_valid(&empty_slx);

    // Loading the saved empty .slx directly via file::load succeeds and returns an empty diagram.
    let mut h = Handles::default();
    let loaded = file::load(&empty_slx, &mut h).unwrap();
    assert_eq!(loaded.name, "empty_ok");
    assert!(loaded.blocks.is_empty());
    assert!(loaded.lines.is_empty());

    // Invalid model name (starts with digit) is refused without creating a file.
    let bad_name = dir.path().join("123bad.slx");
    let err = error(
        &mut e,
        &format!("save_system('empty_ok', '{}');", quoted(&bad_name)),
    );
    assert!(err.contains("not a valid model name"), "{err}");
    assert!(!bad_name.exists());

    // Unsupported extension (.foo) is refused without creating a file.
    let bad_ext = dir.path().join("bad_ext.foo");
    let err = error(
        &mut e,
        &format!("save_system('empty_ok', '{}');", quoted(&bad_ext)),
    );
    assert!(err.contains(".mrsim"), "{err}");
    assert!(!bad_ext.exists());
}

#[test]
fn blocksim_s4b_independent_opc_checker_rejects_broken_archives() {
    let dir = tempfile::tempdir().unwrap();

    let good_ct = br#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/simulink/blockdiagram.xml" ContentType="application/vnd.mathworks.simulink.blockDiagram+xml"/>
  <Override PartName="/simulink/configSetInfo.xml" ContentType="application/vnd.mathworks.simulink.configSetInfo+xml"/>
  <Override PartName="/simulink/configSet0.xml" ContentType="application/vnd.mathworks.simulink.configSet+xml"/>
</Types>"#;

    let good_rels = br#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="blockDiagram" Target="simulink/blockdiagram.xml" Type="http://schemas.mathworks.com/simulink/2010/relationships/blockDiagram"/>
  <Relationship Id="configSetInfo" Target="simulink/configSetInfo.xml" Type="http://schemas.mathworks.com/simulink/2014/relationships/configSetInfo"/>
</Relationships>"#;

    let good_csi = br#"<?xml version="1.0" encoding="utf-8"?>
<ConfigSetInfo>
  <ConfigSet PartName="/simulink/configSet0.xml" Active="true">Configuration</ConfigSet>
</ConfigSetInfo>"#;

    let good_cs0 = br#"<?xml version="1.0" encoding="utf-8"?>
<ConfigSet>
  <P Name="StopTime">10.0</P>
</ConfigSet>"#;

    let good_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Constant" Name="C" SID="1"/>
      <Block BlockType="Outport" Name="Out1" SID="2"/>
      <Line><P Name="Src">1#out:1</P><P Name="Dst">2#in:1</P></Line>
    </System>
  </Model>
</ModelInformation>"#;

    // 1. Missing [Content_Types].xml
    let missing_ct = dir.path().join("missing_ct.slx");
    let bytes = opc::write_opc_zip(&[
        ("_rels/.rels", good_rels),
        ("simulink/blockdiagram.xml", good_bd),
        ("simulink/configSetInfo.xml", good_csi),
        ("simulink/configSet0.xml", good_cs0),
    ])
    .unwrap();
    std::fs::write(&missing_ct, bytes).unwrap();
    let out = run_opc_check(&missing_ct);
    assert!(
        !out.status.success(),
        "expected failure on missing [Content_Types].xml"
    );

    // 2. Dangling _rels/.rels target
    let bad_rels_xml = br#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="blockDiagram" Target="simulink/blockdiagram.xml" Type="http://schemas.mathworks.com/simulink/2010/relationships/blockDiagram"/>
  <Relationship Id="configSetInfo" Target="simulink/configSetInfo.xml" Type="http://schemas.mathworks.com/simulink/2014/relationships/configSetInfo"/>
  <Relationship Id="dangling" Target="simulink/does_not_exist.xml" Type="http://example.org/rel/dangling"/>
</Relationships>"#;
    let dangling_rel = dir.path().join("dangling_rel.slx");
    let bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", good_ct),
        ("_rels/.rels", bad_rels_xml),
        ("simulink/blockdiagram.xml", good_bd),
        ("simulink/configSetInfo.xml", good_csi),
        ("simulink/configSet0.xml", good_cs0),
    ])
    .unwrap();
    std::fs::write(&dangling_rel, bytes).unwrap();
    let out = run_opc_check(&dangling_rel);
    assert!(
        !out.status.success(),
        "expected failure on dangling _rels/.rels target"
    );

    // 3. Malformed XML
    let malformed = dir.path().join("malformed.slx");
    let bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", good_ct),
        ("_rels/.rels", good_rels),
        ("simulink/blockdiagram.xml", b"<ModelInformation><Model>"),
        ("simulink/configSetInfo.xml", good_csi),
        ("simulink/configSet0.xml", good_cs0),
    ])
    .unwrap();
    std::fs::write(&malformed, bytes).unwrap();
    let out = run_opc_check(&malformed);
    assert!(!out.status.success(), "expected failure on malformed XML");

    // 4. Dangling line Src SID
    let dangling_src_bd = br#"<?xml version="1.0" encoding="utf-8"?>
<ModelInformation Version="0.9">
  <Model>
    <System>
      <Block BlockType="Outport" Name="Out1" SID="2"/>
      <Line><P Name="Src">99#out:1</P><P Name="Dst">2#in:1</P></Line>
    </System>
  </Model>
</ModelInformation>"#;
    let dangling_sid = dir.path().join("dangling_sid.slx");
    let bytes = opc::write_opc_zip(&[
        ("[Content_Types].xml", good_ct),
        ("_rels/.rels", good_rels),
        ("simulink/blockdiagram.xml", dangling_src_bd),
        ("simulink/configSetInfo.xml", good_csi),
        ("simulink/configSet0.xml", good_cs0),
    ])
    .unwrap();
    std::fs::write(&dangling_sid, bytes).unwrap();
    let out = run_opc_check(&dangling_sid);
    assert!(
        !out.status.success(),
        "expected failure on dangling line Src SID"
    );
}
