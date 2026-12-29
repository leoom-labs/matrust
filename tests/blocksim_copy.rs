//! add_block with a block of a model as its source, and what find_system
//! finds below a block (faults 339, 342 and 343). The rules are those
//! of the public pages of add_block and find_system. Then the ports of a Model
//! block after its model has changed (fault 352), and what logsout holds
//! of a model with Model blocks (fault 359).
use matrust::{Array, Engine};

fn run(e: &mut Engine, code: &str) {
    if let Err(err) = e.execute(code) {
        panic!("{code}: {err}");
    }
}

/// Asserts that a MATLAB condition holds.
fn holds(e: &mut Engine, condition: &str) {
    run(
        e,
        &format!("c__ = {condition}; ok__ = double(all(c__(:)));"),
    );
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

/// t/S: In1 -> G (3) -> Low -> Out1, and Low holds In1 -> Out1.
const NESTED: &str = "new_system('t');
add_block('simulink/Ports & Subsystems/Subsystem','t/S','Position',[100 50 180 100]);
delete_line('t/S','In1/1','Out1/1');
add_block('simulink/Math Operations/Gain','t/S/G','Gain','k','Position',[200 90 240 120]);
add_block('simulink/Ports & Subsystems/Subsystem','t/S/Low');
add_line('t/S','In1/1','G/1'); add_line('t/S','G/1','Low/1'); add_line('t/S','Low/1','Out1/1');
set_param('t/S','Mask','on','MaskVariables','k=@1;','MaskPromptString','Factor','MaskValueString','3');
p = get_param('t/S/G','PortHandles'); set_param(p.Outport(1),'Name','scaled','DataLogging','on');";

/// Fault 339: the copy was an empty shell without ports.
#[test]
fn a_copied_subsystem_holds_everything_the_source_holds() {
    let mut e = Engine::default();
    run(&mut e, NESTED);
    run(&mut e, "h = add_block('t/S','t/S2');");
    holds(
        &mut e,
        "isequal(find_system('t/S2','LookUnderMasks','all'), \
         strrep(find_system('t/S','LookUnderMasks','all'),'t/S','t/S2'))",
    );
    holds(
        &mut e,
        "numel(find_system('t/S2','LookUnderMasks','all')) == 7",
    );
    holds(&mut e, "h == get_param('t/S2','Handle')");
    holds(
        &mut e,
        "isequal(get_param('t/S2','Ports'), get_param('t/S','Ports'))",
    );
    holds(&mut e, "strcmp(get_param('t/S2','MaskValueString'),'3')");
    holds(&mut e, "strcmp(get_param('t/S2/G','Gain'),'k')");
    holds(
        &mut e,
        "isequal(get_param('t/S2/G','Position'),[200 90 240 120])",
    );
    // All handles are new: 7 blocks twice, 4 lines twice.
    run(
        &mut e,
        "a = find_system('t','LookUnderMasks','all','FindAll','on');",
    );
    holds(
        &mut e,
        "numel(a) == 1 + 2*(7+4) && numel(unique(a)) == numel(a)",
    );
    // The signal name and the logging came along, on a port of the copy.
    run(
        &mut e,
        "q = get_param('t/S2/G','PortHandles'); \
         set_param(p.Outport(1),'Name','other');",
    );
    holds(&mut e, "strcmp(get_param(q.Outport(1),'Name'),'scaled')");
    holds(&mut e, "strcmp(get_param(q.Outport(1),'DataLogging'),'on')");
}

/// Fault 339: the copy in another model gave 0 for ever.
#[test]
fn a_subsystem_copied_into_another_model_runs() {
    let mut e = Engine::default();
    run(&mut e, NESTED);
    run(
        &mut e,
        "new_system('u'); add_block('simulink/Sources/Constant','u/C','Value','5');
         add_block('t/S','u/Mine','MaskValueString','4');
         add_block('simulink/Sinks/To Workspace','u/W','VariableName','y','SaveFormat','Array');
         add_line('u','C/1','Mine/1'); add_line('u','Mine/1','W/1');
         o = sim('u'); y = o.y;",
    );
    // 5 times the factor 4 of the mask of the copy; the source keeps its 3.
    holds(&mut e, "y == 20");
    holds(&mut e, "strcmp(get_param('t/S','MaskValueString'),'3')");
}

/// A subsystem can go into itself: the copy is taken before it is placed.
#[test]
fn a_subsystem_copied_into_itself_holds_the_blocks_of_before() {
    let mut e = Engine::default();
    run(&mut e, NESTED);
    run(&mut e, "add_block('t/S','t/S/Again');");
    holds(
        &mut e,
        "numel(find_system('t/S/Again','LookUnderMasks','all')) == 7",
    );
    holds(
        &mut e,
        "numel(find_system('t','LookUnderMasks','all')) == 1 + 7 + 7",
    );
}

/// A setting that is refused leaves nothing of the copy behind.
#[test]
fn a_refused_copy_leaves_the_model_as_it_was() {
    let mut e = Engine::default();
    run(&mut e, NESTED);
    let err = e
        .execute("add_block('t/S','t/S2','NoSuchThing','1');")
        .expect_err("an unknown parameter must be refused")
        .to_string();
    assert!(err.contains("NoSuchThing"), "{err}");
    holds(
        &mut e,
        "numel(find_system('t','LookUnderMasks','all','FindAll','on')) == 1 + 7 + 4",
    );
}

/// A copied chart and its ports, alone and inside a subsystem.
#[test]
fn a_copied_chart_keeps_its_states_and_ports() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('t'); add_block('simulink/Ports & Subsystems/Subsystem','t/S');
         add_block('sflib/Chart','t/S/Fan');
         c = find(sfroot,'-isa','Stateflow.Chart','Path','t/S/Fan');
         s = Stateflow.State(c); s.LabelString = 'On';
         u = Stateflow.Data(c); u.Name = 'u'; u.Scope = 'Input';
         w = Stateflow.Data(c); w.Name = 'w'; w.Scope = 'Input';
         add_block('t/S','t/S2');",
    );
    holds(
        &mut e,
        "isequal(get_param('t/S2/Fan','Ports'), get_param('t/S/Fan','Ports'))",
    );
    run(
        &mut e,
        "d = find(sfroot,'-isa','Stateflow.Chart','Path','t/S2/Fan');
         f = d.find('-isa','Stateflow.State');",
    );
    holds(&mut e, "numel(f) == 1 && strcmp(f(1).LabelString,'On')");
}

/// Fault 342: the copy of a Model block had no ports.
#[test]
fn a_copied_model_block_keeps_its_ports() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('wheel'); add_block('simulink/Sources/In1','wheel/In1');
         add_block('simulink/Math Operations/Gain','wheel/G','Gain','2');
         add_block('simulink/Sinks/Out1','wheel/Out1');
         add_line('wheel','In1/1','G/1'); add_line('wheel','G/1','Out1/1');
         new_system('rover'); add_block('simulink/Sources/Constant','rover/C','Value','7');
         add_block('simulink/Ports & Subsystems/Model','rover/Left','ModelName','wheel');
         add_block('rover/Left','rover/Right');
         add_block('simulink/Sinks/To Workspace','rover/W','VariableName','y','SaveFormat','Array');",
    );
    holds(
        &mut e,
        "isequal(get_param('rover/Right','Ports'),[1 1 0 0 0 0 0 0 0])",
    );
    run(
        &mut e,
        "add_line('rover','C/1','Right/1'); add_line('rover','Right/1','W/1');
         o = sim('rover'); y = o.y;",
    );
    holds(&mut e, "y == 14");
}

/// Fault 343: a subsystem as the start, and how deep the search goes. The
/// start is level 0, the blocks of the start level 1.
#[test]
fn find_system_goes_below_a_block_and_stops_at_the_depth() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('t'); add_block('simulink/Ports & Subsystems/Subsystem','t/A');
         add_block('simulink/Ports & Subsystems/Subsystem','t/A/B');
         add_block('simulink/Math Operations/Gain','t/A/B/G');
         add_block('simulink/Math Operations/Gain','t/A//B');",
    );
    let found = |e: &mut Engine, args: &str, names: &str| {
        holds(e, &format!("isequal(find_system({args}), {names})"));
    };
    let below_a = "'t/A';'t/A/In1';'t/A/Out1';'t/A/B'";
    let below_b = "'t/A/B/In1';'t/A/B/Out1';'t/A/B/G'";
    let all = format!("{{{below_a};{below_b}}}");
    found(&mut e, "'t/A'", &all);
    found(&mut e, "'t/A','SearchDepth',0", "{'t/A'}");
    found(&mut e, "'t/A','SearchDepth',1", &format!("{{{below_a}}}"));
    found(&mut e, "'t/A','SearchDepth',2", &all);
    found(&mut e, "'t/A','SearchDepth',Inf", &all);
    found(&mut e, "'t','SearchDepth',0", "{'t'}");
    found(&mut e, "'t','SearchDepth',1", "{'t';'t/A';'t/A//B'}");
    found(
        &mut e,
        "'t','SearchDepth',2",
        &format!("{{'t';{below_a};'t/A//B'}}"),
    );
    found(
        &mut e,
        "'t'",
        &format!("{{'t';{below_a};{below_b};'t/A//B'}}"),
    );
    found(&mut e, "'t/A','BlockType','Gain'", "{'t/A/B/G'}");
    // The lines of the systems that are searched: one in t/A, one in t/A/B.
    for (depth, lines) in [(0, 0), (1, 1), (2, 2)] {
        holds(
            &mut e,
            &format!(
                "numel(find_system('t/A','SearchDepth',{depth},'FindAll','on','Type','line')) == {lines}"
            ),
        );
    }
}

/// Fault 343: LookUnderMasks had no effect. A mask with a dialog is closed
/// unless 'all' is asked for.
#[test]
fn find_system_looks_under_the_masks_it_is_told_to() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('t');
         for n = {'Plain','Icon','Start','Dialog'}
             add_block('simulink/Ports & Subsystems/Subsystem',['t/' n{1}]);
             add_block('simulink/Math Operations/Gain',['t/' n{1} '/G']);
         end
         set_param('t/Icon','Mask','on');
         set_param('t/Start','Mask','on','MaskInitialization','a = 1;');
         set_param('t/Dialog','Mask','on','MaskVariables','k=@1;','MaskValueString','3');",
    );
    let (plain, icon, start, dialog) = ("'t/Plain/G'", "'t/Icon/G'", "'t/Start/G'", "'t/Dialog/G'");
    for (masks, names) in [
        ("", format!("{plain};{icon}")),
        (",'LookUnderMasks','none'", plain.to_string()),
        (",'LookUnderMasks','graphical'", format!("{plain};{icon}")),
        (
            ",'LookUnderMasks','functional'",
            format!("{plain};{icon};{start}"),
        ),
        (
            ",'LookUnderMasks','all'",
            format!("{plain};{icon};{start};{dialog}"),
        ),
        (
            ",'LookUnderMasks','on'",
            format!("{plain};{icon};{start};{dialog}"),
        ),
    ] {
        holds(
            &mut e,
            &format!("isequal(find_system('t'{masks},'BlockType','Gain'), {{{names}}})"),
        );
    }
    holds(&mut e, "isequal(find_system('t/Dialog'), {'t/Dialog'})");
    let err = e
        .execute("find_system('t','LookUnderMasks','some');")
        .expect_err("an unknown choice must be refused")
        .to_string();
    assert!(err.contains("LookUnderMasks"), "{err}");
}

/// Fault 352: a Model block kept the ports its model had when the file was
/// saved. A port that is gone stays as long as a line needs it.
#[test]
fn a_loaded_model_block_has_the_ports_its_model_has_now() {
    let dir = std::env::temp_dir().join(format!("matrust-ports-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = Engine::default();
    let here = dir.to_string_lossy().replace('\'', "''");
    run(
        &mut e,
        &format!(
            "cd('{here}'); new_system('wh');
             add_block('simulink/Sources/In1','wh/In1'); add_block('simulink/Sinks/Out1','wh/Out1');
             add_line('wh','In1/1','Out1/1'); save_system('wh');
             new_system('m'); add_block('simulink/Sources/Constant','m/C','Value','5');
             add_block('simulink/Ports & Subsystems/Model','m/L','ModelName','wh');
             add_block('simulink/Sinks/To Workspace','m/W','VariableName','y','SaveFormat','Array');
             add_line('m','C/1','L/1'); save_system('m'); close_system('m');
             add_block('simulink/Math Operations/Gain','wh/G','Gain','3');
             add_block('simulink/Sinks/Out1','wh/Out2');
             add_line('wh','In1/1','G/1'); add_line('wh','G/1','Out2/1');
             save_system('wh'); close_system('wh');"
        ),
    );
    run(&mut e, "load_system('m'); p = get_param('m/L','Ports');");
    holds(&mut e, "isequal(p(1:2),[1 2])");
    holds(&mut e, "strcmp(get_param('m','Dirty'),'off')");
    run(&mut e, "add_line('m','L/2','W/1'); o = sim('m'); y = o.y;");
    holds(&mut e, "y == 15");
    // Without Out2 and its line the port goes; with the line it stays.
    run(
        &mut e,
        "save_system('m'); close_system('m'); load_system('wh');
         delete_block('wh/Out2'); save_system('wh'); close_system('wh');
         load_system('m'); p = get_param('m/L','Ports');",
    );
    holds(&mut e, "isequal(p(1:2),[1 2])");
    let err = e
        .execute("sim('m');")
        .expect_err("the port is gone")
        .to_string();
    assert!(
        err.contains("m/L") && err.contains("1 output port"),
        "{err}"
    );
    run(
        &mut e,
        "delete_line('m','L/2','W/1'); save_system('m'); close_system('m');
         load_system('m'); p = get_param('m/L','Ports');",
    );
    holds(&mut e, "isequal(p(1:2),[1 1])");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Fault 359: logging the line behind a Model block also logged the block
/// inside that feeds it, under the name of the line.
#[test]
fn a_logged_line_behind_a_model_block_has_one_entry() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('part'); add_block('simulink/Sources/In1','part/In1');
         add_block('simulink/Math Operations/Gain','part/G','Gain','3');
         add_block('simulink/Sinks/Out1','part/Out1');
         add_line('part','In1/1','G/1'); add_line('part','G/1','Out1/1');
         new_system('m'); add_block('simulink/Sources/Constant','m/C','Value','5');
         add_block('simulink/Ports & Subsystems/Model','m/L','ModelName','part');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','C/1','L/1'); add_line('m','L/1','Out1/1');
         p = get_param('m/L','PortHandles');
         set_param(p.Outport(1),'Name','left wheel','DataLogging','on');
         o = sim('m'); s = o.logsout; a = s.getElement(1);",
    );
    holds(&mut e, "s.numElements == 1");
    holds(
        &mut e,
        "strcmp(a.Name,'left wheel') && strcmp(a.BlockPath,'m/L') && a.Values.Data(end) == 15",
    );
    // The name still reaches the output of the model.
    run(
        &mut e,
        "o = sim('m','SaveFormat','Dataset'); y = o.yout.getElement(1);",
    );
    holds(&mut e, "strcmp(y.Name,'left wheel')");
    // A signal logged inside the used model has its own entry and name.
    run(
        &mut e,
        "q = get_param('part/G','PortHandles');
         set_param(q.Outport(1),'Name','speed','DataLogging','on');
         o = sim('m'); s = o.logsout; n = {s.getElement(1).Name, s.getElement(2).Name};",
    );
    holds(
        &mut e,
        "s.numElements == 2 && isequal(sort(n),{'left wheel','speed'})",
    );
}
