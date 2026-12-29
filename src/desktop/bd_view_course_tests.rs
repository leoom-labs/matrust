//! Faults of the block diagram window that real use showed: one test per
//! fault.
use super::tests::{
    block_center, click_pos, drag, drain_edits, engine, find_label_pos, frame, port_screen, texts,
    view_of,
};
use super::*;
use eframe::egui::{Pos2, Vec2};
use matrust::BlocksimExt;
use matrust::blocksim::diagram::{BlockRec, PortKind, PortRef};

const SIZE: Vec2 = Vec2::new(1000., 700.);

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn select(v: &mut BdView, name: &str) {
    let d = v.diagram.as_ref().unwrap();
    let handle = d.blocks[d.block_index(name).unwrap()].handle.to_bits();
    v.selected_blocks.clear();
    v.selected_blocks.push(handle);
}

/// Fault 294: Ctrl+S did nothing while the window had the keyboard.
#[test]
fn ctrl_s_saves_the_model() {
    let mut e = engine("new_system('m'); add_block('simulink/Sources/Constant','m/C');");
    let mut v = view_of(&mut e, "m");
    let ctx = egui::Context::default();
    frame(&ctx, &mut v, vec![], SIZE);
    let ctrl = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    BdView::set_test_save_as_choice(Some("m.mrsim".into()));
    frame(&ctx, &mut v, vec![key(egui::Key::S, ctrl)], SIZE);
    match v.take_pending_save() {
        Some((model, BdSaveKind::SaveAs(path))) => {
            assert_eq!(model, "m");
            assert_eq!(path, std::path::Path::new("m.mrsim"));
        }
        _ => panic!("the first Ctrl+S must ask for a name and save the model"),
    }
}

/// Fault 295: a block moved by hand sent the others to new places.
#[test]
fn moving_one_block_leaves_the_others_where_they_are() {
    // Created without a Position, so the window lays the blocks out.
    let mut e = engine(
        "new_system('m'); add_block('simulink/Sources/Constant','m/A');
         add_block('simulink/Math Operations/Gain','m/B'); add_block('simulink/Sinks/Out1','m/C');
         add_line('m','A/1','B/1'); add_line('m','B/1','C/1');",
    );
    let mut v = view_of(&mut e, "m");
    v.library.open = false;
    let ctx = egui::Context::default();
    frame(&ctx, &mut v, vec![], SIZE);
    frame(&ctx, &mut v, vec![], SIZE);
    let places = |v: &BdView| {
        let d = v.diagram.as_ref().unwrap();
        bd_canvas::layout_rects(d, &bd_canvas::system_blocks(d, ""))
    };
    let before = places(&v);
    select(&mut v, "B");
    let shift = egui::Modifiers::NONE;
    for _ in 0..3 {
        frame(&ctx, &mut v, vec![key(egui::Key::ArrowDown, shift)], SIZE);
        drain_edits(&mut e, &mut v);
    }
    let after = places(&v);
    assert_eq!(before[0], after[0]);
    assert_eq!(before[2], after[2]);
    assert!(after[1].top() > before[1].top(), "{before:?} {after:?}");
}

/// Fault 295, the other half: the ports of a subsystem have places of their
/// own, not all the same one.
#[test]
fn the_ports_of_a_new_subsystem_stand_apart() {
    let mut e = engine(
        "new_system('m'); add_block('simulink/Ports & Subsystems/Enabled Subsystem','m/S');",
    );
    let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
    let blocks = bd_canvas::system_blocks(&d, "S");
    assert!(blocks.len() >= 3, "{}", blocks.len());
    for (k, &a) in blocks.iter().enumerate() {
        for &b in &blocks[k + 1..] {
            let (a, b) = (&d.blocks[a], &d.blocks[b]);
            assert!(
                !bd_canvas::block_rect(a).intersects(bd_canvas::block_rect(b)),
                "{} and {} cover each other",
                a.name,
                b.name
            );
        }
    }
}

/// Fault 296: a block pasted into another system landed out of sight.
#[test]
fn a_paste_appears_in_the_view() {
    let mut e = engine(
        "new_system('m'); add_block('simulink/Math Operations/Gain','m/Far','Position',[4000 3000 4040 3040]);
         new_system('n'); add_block('simulink/Sources/Constant','n/C','Position',[40 40 80 80]);",
    );
    let mut v = view_of(&mut e, "m");
    v.library.open = false;
    let ctx = egui::Context::default();
    frame(&ctx, &mut v, vec![], SIZE);
    let d = v.diagram.clone().unwrap();
    assert!(v.copy_blocks(&d, &[0]));
    v.show_model("n");
    let (name, since) = v.take_wanted().unwrap();
    v.receive(e.blocksim_snapshot(name.as_deref(), since));
    frame(&ctx, &mut v, vec![], SIZE);
    frame(&ctx, &mut v, vec![], SIZE);
    let d = v.diagram.clone().unwrap();
    let view = v.canvas_rect.unwrap();
    let camera = v.camera;
    assert!(v.paste_into(&d, "", view));
    drain_edits(&mut e, &mut v);
    let d = v.diagram.as_ref().unwrap();
    let pasted = &d.blocks[d.block_index("Far").expect("the pasted block")];
    let [l, t, r, b] = pasted.position;
    for corner in [[l, t], [r, b]] {
        let at = camera.to_screen(view.min, corner);
        assert!(view.contains(at), "{at:?} is outside {view:?}");
    }
}

/// Fault 299: after a run of a model without a Scope nothing told where the
/// results are.
#[test]
fn a_run_without_a_scope_says_where_the_results_are() {
    let hint = "the results are in the Workspace";
    let script = "new_system('m'); add_block('simulink/Sources/Clock','m/C'); add_block('simulink/Sinks/Out1','m/y'); add_line('m','C/1','y/1');";
    let run = |more: &str| {
        let mut e = engine(&format!("{script}{more}"));
        let mut v = view_of(&mut e, "m");
        assert!(!v.status().contains(hint), "{}", v.status());
        let live = e.blocksim_live("m").unwrap();
        e.blocksim_run_live("m").unwrap();
        let revision = e.blocksim_snapshot(None, 0).revision;
        v.receive_run("m", Some(live), None, revision);
        v.status()
    };
    let status = run("");
    assert!(status.contains(hint), "{status}");
    let status = run("add_block('simulink/Sinks/Scope','m/S'); add_line('m','C/1','S/1');");
    assert!(!status.contains(hint), "{status}");
    let status =
        run("p = get_param('m/C','PortHandles'); set_param(p.Outport(1),'DataLogging','on');");
    assert!(!status.contains(hint), "{status}");
}

/// Fault 302: "scope" listed the Floating Scope before the Scope.
#[test]
fn the_library_search_puts_the_block_of_that_name_first() {
    let first = |query: &str| {
        let groups = super::super::bd_library::filtered_groups(query);
        matrust::blocksim::library::LIBRARY[groups[0].blocks[0]].name
    };
    assert_eq!(first("scope"), "Scope");
    assert_eq!(first("gain"), "Gain");
    assert_eq!(first("Transfer Fcn"), "Transfer Fcn");
    assert_eq!(first("integ"), "Integrator");
}

/// Fault 307: a Transfer Fcn showed "H(s)" and not its numbers.
#[test]
fn a_transfer_function_shows_its_fraction() {
    let mut e = engine(
        "new_system('m');
         add_block('simulink/Continuous/Transfer Fcn','m/T','Numerator','[0.0522]','Denominator','[0.197 1]','Position',[100 100 190 140]);
         add_block('simulink/Continuous/Transfer Fcn','m/V','Numerator','num','Denominator','[tau 0 -1]','Position',[250 100 340 140]);
         add_block('simulink/Discrete/Discrete Transfer Fcn','m/Z','Numerator','[2 -0.5 0]','Denominator','[1, -1.2, 0.5]','Position',[400 100 520 140]);
         add_block('simulink/Continuous/Transfer Fcn','m/Long','Denominator','[0.197*(1+load/32) 1]','Position',[250 200 340 240]);",
    );
    let v = view_of(&mut e, "m");
    let d = v.diagram.as_ref().unwrap();
    let face = |name: &str| {
        bd_canvas::fraction_label(&d.blocks[d.block_index(name).unwrap()])
            .map(|[a, b]| format!("{a} / {b}"))
    };
    assert_eq!(face("T").as_deref(), Some("0.0522 / 0.197s+1"));
    assert_eq!(face("V").as_deref(), Some("num(s) / tau.s\u{b2}-1"));
    assert_eq!(
        face("Z").as_deref(),
        Some("2z\u{b2}-0.5z / z\u{b2}-1.2z+0.5")
    );
    assert_eq!(face("Long"), None);
    let mut v = v;
    v.library.open = false;
    let ctx = egui::Context::default();
    frame(&ctx, &mut v, vec![], SIZE);
    let shown = texts(&ctx, &mut v, SIZE);
    for want in ["0.197s+1", "num(s)", "H(s)"] {
        assert!(shown.iter().any(|t| t == want), "{want}: {shown:?}");
    }
}

/// Fault 307: the parameter dialog lay on the block it belongs to.
#[test]
fn the_parameter_dialog_leaves_its_block_free() {
    let mut e = engine(
        "new_system('m');
         add_block('simulink/Continuous/Transfer Fcn','m/A','Position',[40 40 100 80]);
         add_block('simulink/Continuous/Transfer Fcn','m/B','Position',[300 40 360 80]);
         add_block('simulink/Continuous/Transfer Fcn','m/C','Position',[560 40 620 80]);",
    );
    let mut v = view_of(&mut e, "m");
    v.library.open = false;
    let ctx = egui::Context::default();
    let size = Vec2::new(1280., 760.);
    frame(&ctx, &mut v, vec![], size);
    let d = v.diagram.clone().unwrap();
    for name in ["A", "B", "C"] {
        v.params.open(&d, d.block_index(name).unwrap());
        for _ in 0..4 {
            frame(&ctx, &mut v, vec![], size);
        }
        let dialog = v.params.last_rect.expect("dialog");
        let block = v.params.anchor.expect("block");
        assert!(
            !dialog.intersects(block),
            "{name}: the dialog {dialog:?} covers {block:?}"
        );
        v.params.close();
        frame(&ctx, &mut v, vec![], size);
    }
}

/// Fault 334: from the second dialog on, the size of the one before decided,
/// and in a small window no place beside a block was wide enough.
#[test]
fn every_later_parameter_dialog_leaves_its_block_free() {
    let mut covered = Vec::new();
    let mut moved = Vec::new();
    for size in [Vec2::new(1536., 787.), Vec2::new(1024., 525.)] {
        let mut e = engine(super::DEMO1_SCRIPT);
        let mut v = view_of(&mut e, "demo1_bouncing_ball");
        v.library.open = false;
        let ctx = egui::Context::default();
        frame(&ctx, &mut v, vec![], size);
        let d = v.diagram.clone().unwrap();
        let blocks = bd_canvas::system_blocks(&d, "");
        for &first in &blocks {
            for &second in blocks.iter().filter(|&&b| b != first) {
                for i in [first, second] {
                    v.params.open(&d, i);
                    // The first frame of a new window is only for measuring.
                    for _ in 0..2 {
                        frame(&ctx, &mut v, vec![], size);
                    }
                    let early = v.params.last_rect.expect("dialog");
                    for _ in 0..4 {
                        frame(&ctx, &mut v, vec![], size);
                    }
                    let dialog = v.params.last_rect.expect("dialog");
                    if dialog != early {
                        moved.push(format!(
                            "{size:?} {}: {early:?} {dialog:?}",
                            d.blocks[i].name
                        ));
                    }
                    let block = v.params.anchor.expect("block");
                    if dialog.intersects(block) {
                        covered.push(format!(
                            "{size:?} {} after {}: {dialog:?} covers {block:?}",
                            d.blocks[i].name, d.blocks[first].name
                        ));
                    }
                    v.params.close();
                    frame(&ctx, &mut v, vec![], size);
                }
            }
        }
    }
    assert!(covered.is_empty(), "{}", covered.join("\n"));
    assert!(moved.is_empty(), "{}", moved.join("\n"));
}

/// Fault 335: the ports of a new subsystem were lower than every other block,
/// so a line to them always had a bend.
#[test]
fn the_ports_of_a_new_subsystem_have_the_size_of_a_block() {
    let mut e = engine(
        "new_system('m'); add_block('simulink/Ports & Subsystems/Enabled Subsystem','m/S');",
    );
    let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
    for i in bd_canvas::system_blocks(&d, "S") {
        let [l, t, r, b] = d.blocks[i].position;
        assert_eq!(
            [r - l, b - t],
            bd_edit::DEFAULT_BLOCK_SIZE,
            "{}",
            d.blocks[i].name
        );
    }
}

/// Fault 308: the feedback line ran down through the line of the wanted value.
#[test]
fn a_feedback_line_crosses_no_other_line() {
    let mut e = engine(
        "new_system('m');
         add_block('simulink/Sources/Step','m/W','Position',[40 100 80 140]);
         add_block('simulink/Math Operations/Sum','m/E','Inputs','+-','Position',[140 105 160 135]);
         add_block('simulink/Math Operations/Gain','m/K','Position',[220 100 260 140]);
         add_block('simulink/Continuous/Transfer Fcn','m/T','Position',[320 100 380 140]);
         add_block('simulink/Sinks/Scope','m/S','Position',[460 100 500 140]);
         add_line('m','W/1','E/1'); add_line('m','E/1','K/1'); add_line('m','K/1','T/1');
         add_line('m','T/1','S/1'); add_line('m','T/1','E/2');",
    );
    let d = e.blocksim_snapshot(Some("m"), 0).diagram.unwrap();
    let routed = bd_canvas::route_all(&d, "");
    let inside = |v: f32, a: f32, b: f32| a.min(b) + 0.5 < v && v < a.max(b) - 0.5;
    for (i, (_, one)) in routed.iter().enumerate() {
        for (_, other) in &routed[i + 1..] {
            for &[a, b] in &one.segments {
                for &[c, d] in &other.segments {
                    let cross = |a: Pos2, b: Pos2, c: Pos2, d: Pos2| {
                        a.x == b.x && c.y == d.y && inside(a.x, c.x, d.x) && inside(c.y, a.y, b.y)
                    };
                    assert!(
                        !cross(a, b, c, d) && !cross(c, d, a, b),
                        "{a:?} {b:?} crosses {c:?} {d:?}"
                    );
                }
            }
        }
    }
}

/// Fault 298: the first save threw the curves and the undo list away.
#[test]
fn a_save_under_a_new_name_keeps_the_undo_list() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("drive.mrsim");
    let mut e = engine(
        "new_system('untitled'); add_block('simulink/Math Operations/Gain','untitled/G','Gain','2','Position',[100 100 140 140]);",
    );
    let mut v = view_of(&mut e, "untitled");
    v.library.open = false;
    let ctx = egui::Context::default();
    frame(&ctx, &mut v, vec![], SIZE);
    select(&mut v, "G");
    frame(
        &ctx,
        &mut v,
        vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
        SIZE,
    );
    drain_edits(&mut e, &mut v);
    let top = |v: &BdView| v.diagram.as_ref().unwrap().blocks[0].position[1];
    let moved = top(&v);
    assert!(moved > 100. && v.can_undo());
    e.execute(&format!(
        "save_system('untitled', '{}');",
        file.to_string_lossy().replace('\'', "''")
    ))
    .unwrap();
    let snapshot = e.blocksim_snapshot(Some("drive"), 0);
    let revision = snapshot.revision;
    v.receive_save_snapshot("untitled", snapshot, revision);
    assert_eq!(v.model.as_deref(), Some("drive"));
    assert!(v.can_undo(), "the undo list must survive the save");
    let undo = find_label_pos(&ctx, &mut v, SIZE, "Undo").expect("Undo button");
    click_pos(&ctx, &mut v, SIZE, undo);
    drain_edits(&mut e, &mut v);
    assert!(v.error.is_none(), "{:?}", v.error);
    assert_eq!(top(&v), 100.);
}

/// A model `wheel` (one input, one output) and an S-function `two_in` (two
/// inputs, one output) in a folder of their own.
fn folder_with_parts() -> (tempfile::TempDir, matrust::Engine) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("two_in.m"),
        "function two_in(block)\nsetup(block);\nfunction setup(block)\n\
         block.NumInputPorts = 2;\nblock.NumOutputPorts = 1;\n\
         block.SetPreCompPortInfoToDefaults;\nblock.SampleTimes = [-1 0];\n\
         block.RegBlockMethod('Outputs', @Outputs);\nfunction Outputs(block)\n\
         block.OutputPort(1).Data = block.InputPort(1).Data;\n",
    )
    .unwrap();
    let mut e = matrust::Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    e.execute(
        "new_system('wheel'); add_block('simulink/Sources/In1','wheel/In1');
         add_block('simulink/Sinks/Out1','wheel/Out1'); add_line('wheel','In1/1','Out1/1');
         save_system('wheel'); close_system('wheel');
         new_system('rover');
         add_block('simulink/Sources/Step','rover/Wanted','Position',[40 40 104 80]);
         add_block('simulink/Ports & Subsystems/Model','rover/Left','Position',[240 40 304 80]);
         add_block('simulink/User-Defined Functions/Level-2 MATLAB S-Function','rover/Rule','Position',[240 200 304 240]);
         add_block('simulink/Sinks/Scope','rover/Scope','Position',[440 40 504 80]);",
    )
    .unwrap();
    (dir, e)
}

fn shown_ports(v: &BdView, name: &str) -> (usize, usize, usize) {
    let d = v.diagram.as_ref().unwrap();
    bd_canvas::port_counts(&d.blocks[d.block_index(name).unwrap()])
}

/// Types `value` into the dialog of block `name` and presses OK.
fn set_in_dialog(
    ctx: &egui::Context,
    e: &mut matrust::Engine,
    v: &mut BdView,
    name: &str,
    field: &str,
    value: &str,
) {
    let d = v.diagram.clone().unwrap();
    v.params.open(&d, d.block_index(name).unwrap());
    assert!(v.params.set_field_value(field, value));
    for _ in 0..3 {
        frame(ctx, v, vec![], SIZE);
    }
    let ok = find_label_pos(ctx, v, SIZE, "OK").unwrap();
    click_pos(ctx, v, SIZE, ok);
    assert_eq!(drain_edits(e, v), 1);
    for _ in 0..3 {
        frame(ctx, v, vec![], SIZE);
    }
}

/// Fault 340: a Model block had no port in the window and an S-function
/// always one input, so no line could be drawn to them.
#[test]
fn a_model_block_and_an_s_function_show_the_ports_they_have() {
    let (_dir, mut e) = folder_with_parts();
    let mut v = view_of(&mut e, "rover");
    v.library.open = false;
    let ctx = egui::Context::default();
    frame(&ctx, &mut v, vec![], SIZE);
    assert_eq!(shown_ports(&v, "Left"), (0, 0, 0));
    set_in_dialog(&ctx, &mut e, &mut v, "Left", "ModelName", "wheel");
    set_in_dialog(&ctx, &mut e, &mut v, "Rule", "FunctionName", "two_in");
    assert_eq!(shown_ports(&v, "Left"), (1, 1, 0));
    assert_eq!(shown_ports(&v, "Rule"), (2, 1, 0));

    // Lines drawn with the mouse, from port to port.
    let (input, output) = (PortKind::Inport, PortKind::Outport);
    for (from, to, port) in [
        ("Wanted", "Left", 1),
        ("Left", "Scope", 1),
        ("Left", "Rule", 2),
    ] {
        let a = port_screen(&v, from, output, 1);
        let b = port_screen(&v, to, input, port);
        drag(&ctx, &mut v, SIZE, a, b, egui::Modifiers::NONE);
        assert_eq!(drain_edits(&mut e, &mut v), 1, "{from} -> {to}/{port}");
        frame(&ctx, &mut v, vec![], SIZE);
    }
    assert_eq!(v.diagram.as_ref().unwrap().lines.len(), 2);

    // The same after saving and opening, without the used model at hand.
    e.execute("save_system('rover'); close_system('rover'); load_system('rover');")
        .unwrap();
    let v = view_of(&mut e, "rover");
    assert_eq!(shown_ports(&v, "Left"), (1, 1, 0));
    assert_eq!(shown_ports(&v, "Rule"), (2, 1, 0));
}

/// The lines at a Model block go when its model is exchanged for one without
/// ports; undo brings them back with the name of the signal.
#[test]
fn undo_of_another_used_model_brings_its_lines_back() {
    let (_dir, mut e) = folder_with_parts();
    e.execute(
        "new_system('empty'); save_system('empty'); close_system('empty');
         set_param('rover/Left','ModelName','wheel');
         add_line('rover','Wanted/1','Left/1'); add_line('rover','Left/1','Scope/1');
         p = get_param('rover/Left','PortHandles'); set_param(p.Outport(1),'Name','speed');",
    )
    .unwrap();
    let mut v = view_of(&mut e, "rover");
    v.library.open = false;
    let ctx = egui::Context::default();
    frame(&ctx, &mut v, vec![], SIZE);
    set_in_dialog(&ctx, &mut e, &mut v, "Left", "ModelName", "empty");
    assert_eq!(shown_ports(&v, "Left"), (0, 0, 0));
    assert!(v.diagram.as_ref().unwrap().lines.is_empty());
    assert!(v.request_undo());
    assert_eq!(drain_edits(&mut e, &mut v), 1);
    assert_eq!(shown_ports(&v, "Left"), (1, 1, 0));
    let d = v.diagram.as_ref().unwrap();
    assert_eq!(d.lines.len(), 2);
    let out = PortRef {
        block: d.block_index("Left").unwrap(),
        port: 1,
        kind: PortKind::Outport,
    };
    assert_eq!(d.signal(out).name, "speed");
}

/// Block `copy` has the ports and the chart of block `name` (paths inside the
/// model).
fn assert_same_content(d: &Diagram, name: &str, copy: &str) {
    let find = |path: &str| {
        (0..d.blocks.len())
            .find(|&i| d.inner_path(i) == path)
            .unwrap_or_else(|| panic!("no block {path}"))
    };
    let (a, b) = (&d.blocks[find(name)], &d.blocks[find(copy)]);
    let count = |b: &BlockRec| (b.ports.inport.len(), b.ports.outport.len());
    assert_eq!(count(a), count(b), "{name} {copy}");
    assert_ne!(a.handle, b.handle);
    match (&a.chart, &b.chart) {
        (Some(a), Some(b)) => {
            assert!(!a.states.is_empty());
            assert_eq!(
                (&a.states, &a.transitions, &a.data),
                (&b.states, &b.transitions, &b.data),
                "{name} {copy}"
            );
        }
        (None, None) => {}
        _ => panic!("only one of {name} and {copy} is a chart"),
    }
}

/// Fault 341: the pasted chart was empty and had no ports, also inside a
/// subsystem, and so was a chart after cut and undo.
#[test]
fn a_pasted_chart_is_a_full_copy() {
    let (_dir, mut e) = folder_with_parts();
    e.execute(
        "set_param('rover/Left','ModelName','wheel');
         add_block('sflib/Chart','rover/Fan','Position',[40 200 104 240]);
         add_block('simulink/Ports & Subsystems/Subsystem','rover/Box','Position',[440 200 504 240]);
         add_block('sflib/Chart','rover/Box/Fan');
         add_block('rover/Left','rover/Box/Left');
         for p = {'rover/Fan','rover/Box/Fan'}
             c = find(sfroot,'-isa','Stateflow.Chart','Path',p{1});
             off = Stateflow.State(c); off.LabelString = 'Off'; off.Position = [20 20 90 60];
             on = Stateflow.State(c); on.LabelString = sprintf('On\\nentry: y = 1;'); on.Position = [200 20 90 60];
             t = Stateflow.Transition(c); t.Source = off; t.Destination = on; t.LabelString = '[u > 1]';
             u = Stateflow.Data(c); u.Name = 'u'; u.Scope = 'Input';
             y = Stateflow.Data(c); y.Name = 'y'; y.Scope = 'Output';
         end
         add_line('rover','Wanted/1','Fan/1'); add_line('rover','Fan/1','Scope/1');",
    )
    .unwrap();
    let mut v = view_of(&mut e, "rover");
    let before = v.diagram.clone().unwrap();
    let index = |name: &str| before.block_index(name).unwrap();
    let all = [index("Fan"), index("Left"), index("Box"), index("Scope")];
    assert!(v.copy_blocks(&before, &all));
    assert!(v.paste_into(&before, "", egui::Rect::from_min_size(Pos2::ZERO, SIZE)));
    assert_eq!(drain_edits(&mut e, &mut v), 1);
    let d = v.diagram.clone().unwrap();
    for (name, copy) in [
        ("Fan", "Fan1"),
        ("Left", "Left1"),
        ("Box", "Box1"),
        ("Box/Fan", "Box1/Fan"),
        ("Box/Left", "Box1/Left"),
    ] {
        assert_same_content(&d, name, copy);
    }
    // The line between two copied blocks came along.
    assert_eq!(d.lines.len(), 2 + 1 + 1 + 1);

    // Cut and undo: everything is back as it was, with its lines.
    let index = |name: &str| d.block_index(name).unwrap();
    assert!(v.cut_blocks(&d, &[index("Fan"), index("Box")]));
    assert_eq!(drain_edits(&mut e, &mut v), 1);
    assert!(v.diagram.as_ref().unwrap().block_index("Fan").is_none());
    assert!(v.request_undo());
    assert_eq!(drain_edits(&mut e, &mut v), 1);
    let back = v.diagram.clone().unwrap();
    assert_eq!(back.lines.len(), d.lines.len());
    for (name, copy) in [
        ("Fan", "Fan1"),
        ("Box/Fan", "Box1/Fan"),
        ("Box/Left", "Box1/Left"),
    ] {
        assert_same_content(&back, name, copy);
    }
}

/// Fault 303: the tooltip of a block covered an open list.
#[test]
fn no_tooltip_over_an_open_list() {
    let mut e = engine(
        "new_system('m'); add_block('simulink/Math Operations/Gain','m/LongGain','Gain','a_very_long_name_of_a_gain','Position',[100 100 140 140]);",
    );
    let mut v = view_of(&mut e, "m");
    v.library.open = false;
    let ctx = egui::Context::default();
    frame(&ctx, &mut v, vec![], SIZE);
    let at = block_center(&v, "LongGain");
    let tooltip = |ctx: &egui::Context, v: &mut BdView| {
        for _ in 0..2 {
            frame(ctx, v, vec![egui::Event::PointerMoved(at)], SIZE);
        }
        v.last_hover_tooltip.is_some()
    };
    assert!(tooltip(&ctx, &mut v), "the block has a tooltip");
    egui::Popup::open_id(&ctx, egui::Id::new("some list"));
    assert!(!tooltip(&ctx, &mut v), "no tooltip while a list is open");
}

/// Fault 357: a dialog opened where the dialog before had been scrolled to.
#[test]
fn a_parameter_dialog_opens_at_its_first_field() {
    let mut e = engine(
        "new_system('m');
         add_block('simulink/Continuous/PID Controller','m/A','Position',[40 40 100 80]);
         add_block('simulink/Continuous/PID Controller','m/B','Position',[300 40 360 80]);",
    );
    let mut v = view_of(&mut e, "m");
    v.library.open = false;
    let ctx = egui::Context::default();
    frame(&ctx, &mut v, vec![], SIZE);
    let d = v.diagram.clone().unwrap();
    let first_field = |v: &BdView| {
        let dialog = v.params.last_rect.expect("dialog");
        v.params.field_rect("P").expect("P").top() - dialog.top()
    };
    let mut tops = Vec::new();
    for name in ["A", "B", "B"] {
        v.params.open(&d, d.block_index(name).unwrap());
        for _ in 0..4 {
            frame(&ctx, &mut v, vec![], SIZE);
        }
        tops.push(first_field(&v));
        let inside = v.params.last_rect.unwrap().center();
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0., -200.),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        };
        frame(
            &ctx,
            &mut v,
            vec![egui::Event::PointerMoved(inside), wheel],
            SIZE,
        );
        for _ in 0..30 {
            frame(&ctx, &mut v, vec![], SIZE);
        }
        assert!(first_field(&v) < tops[0] - 20., "the wheel must scroll");
        v.params.close();
        frame(&ctx, &mut v, vec![], SIZE);
    }
    assert!(tops.iter().all(|t| (t - tops[0]).abs() < 0.5), "{tops:?}");
}
