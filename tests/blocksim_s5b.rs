//! Block simulation stage 5 piece s5b: programmatic Stateflow API
//! (`sfnew`, `sfroot`, `sfclose`, `find`, and `Stateflow.*` handle objects).
//!
//! Behaviour follows public Stateflow documentation pages only (never MATLAB
//! or MathWorks source). All expected values are analytic.
use matrust::BlocksimExt;
use matrust::blocksim::stateflow::label::{parse_state_label, parse_transition_label};
use matrust::blocksim::stateflow::model::ChartModel;
use matrust::{Array, Engine};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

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

fn chart_clone(e: &mut Engine, model: &str, block_name: &str) -> ChartModel {
    let reg = e.blocksim_registry_mut();
    let m = reg.model_index(model).expect("model loaded");
    let b = reg.diagrams[m]
        .block_index(block_name)
        .expect("chart block present");
    reg.diagrams[m].blocks[b]
        .chart
        .as_deref()
        .expect("block has ChartModel")
        .clone()
}

fn temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("matrust_bs5b_{tag}_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

// 1. sfnew, sfroot, sfclose, and root -> machine -> chart find hierarchy.
#[test]
fn blocksim_s5b_sfnew_sfroot_sfclose_and_find_hierarchy() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew;
         h1 = sfnew('m_sf1');
         sfnew('m_sf2');
         rt = sfroot;",
    );
    holds(&mut e, "strcmp(class(rt), 'Stateflow.Root')");
    holds(&mut e, "isa(rt, 'Stateflow.Root') && isa(rt, 'handle')");
    holds(&mut e, "isvalid(rt)");
    holds(&mut e, "h1 == get_param('m_sf1', 'Handle')");
    holds(&mut e, "strcmp(gcs, 'm_sf2')");
    holds(
        &mut e,
        "strcmp(get_param('untitled/Chart', 'SFBlockType'), 'Chart')",
    );

    // Root -> machines (3 open models) -> charts (3 charts).
    run(
        &mut e,
        "ms = find(rt, '-isa', 'Stateflow.Machine');
         cs = rt.find('-isa', 'Stateflow.Chart');
         c1 = rt.find('-isa', 'Stateflow.Chart', 'Path', 'm_sf1/Chart');
         m1 = rt.find('-isa', 'Stateflow.Machine', 'Name', 'm_sf1');",
    );
    holds(&mut e, "numel(ms) == 3");
    holds(&mut e, "numel(cs) == 3");
    holds(&mut e, "strcmp(class(c1), 'Stateflow.Chart')");
    holds(&mut e, "strcmp(c1.Path, 'm_sf1/Chart')");
    holds(&mut e, "strcmp(c1.Name, 'Chart')");
    holds(&mut e, "c1.Machine == m1");
    holds(&mut e, "m1.getParent() == rt");
    holds(&mut e, "c1.getParent() == m1");

    // Depth limits from root: depth 1 sees machines only, depth 2 sees charts.
    holds(
        &mut e,
        "isempty(rt.find('-isa', 'Stateflow.Chart', '-depth', 1))",
    );
    holds(
        &mut e,
        "numel(rt.find('-isa', 'Stateflow.Machine', '-depth', 1)) == 3",
    );
    holds(
        &mut e,
        "numel(rt.find('-isa', 'Stateflow.Chart', '-depth', 2)) == 3",
    );

    // Clean sfnew model closes cleanly via sfclose(name); handles become invalid.
    run(&mut e, "sfclose('m_sf1');");
    holds(&mut e, "~isvalid(c1) && ~isvalid(m1)");
    holds(&mut e, "numel(rt.find('-isa', 'Stateflow.Chart')) == 2");

    // Dirty model rejects bare sfclose(name) like close_system, closes with flag 0.
    run(
        &mut e,
        "c2 = rt.find('-isa', 'Stateflow.Chart', 'Path', 'm_sf2/Chart');
         s = Stateflow.State(c2);
         s.Name = 'DirtyState';",
    );
    let err = error(&mut e, "sfclose('m_sf2');");
    assert!(err.contains("unsaved changes"), "{err}");
    run(&mut e, "sfclose('m_sf2', 0); sfclose('all');");
    holds(&mut e, "isempty(rt.find('-isa', 'Stateflow.Machine'))");
    holds(&mut e, "isvalid(rt)");
}

// 2. Stateflow.Chart properties stay synchronized with get_param / set_param.
#[test]
fn blocksim_s5b_chart_properties_and_get_param_sync() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_ch');
         rt = sfroot;
         ch = rt.find('-isa', 'Stateflow.Chart', 'Path', 'm_ch/Chart');",
    );
    // Direct construction of Stateflow.Chart errors clearly.
    let err = error(&mut e, "Stateflow.Chart;");
    assert!(err.contains("sfnew"), "{err}");

    // Dot set & set() update both ChartModel and block dialog parameters.
    run(
        &mut e,
        "ch.ChartUpdate = 'DISCRETE';
         ch.SampleTime = '0.25';
         ch.ExecuteAtInitialization = true;
         ch.EnableNonTerminalStates = true;
         ch.EnableZeroCrossing = false;
         set(ch, 'NonTerminalMaxIterations', 500, 'NonTerminalUnstableBehavior', 'Proceed', 'Decomposition', 'PARALLEL_AND');",
    );
    holds(&mut e, "strcmp(ch.ChartUpdate, 'DISCRETE')");
    holds(&mut e, "strcmp(ch.SampleTime, '0.25')");
    holds(&mut e, "strcmp(ch.ActionLanguage, 'MATLAB')");
    holds(&mut e, "ch.ExecuteAtInitialization == true");
    holds(&mut e, "ch.EnableNonTerminalStates == true");
    holds(&mut e, "ch.EnableZeroCrossing == false");
    holds(&mut e, "ch.NonTerminalMaxIterations == 500");
    holds(&mut e, "strcmp(ch.NonTerminalUnstableBehavior, 'Proceed')");
    holds(&mut e, "strcmp(ch.Decomposition, 'PARALLEL_AND')");
    holds(&mut e, "ch.Chart == ch");
    holds(&mut e, "ch.Id == 1");

    // Verify get_param reflects handle mutations.
    holds(
        &mut e,
        "strcmp(get_param('m_ch/Chart', 'ChartUpdate'), 'Discrete')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m_ch/Chart', 'SampleTime'), '0.25')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m_ch/Chart', 'ExecuteAtInitialization'), 'on')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m_ch/Chart', 'EnableNonTerminalStates'), 'on')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m_ch/Chart', 'EnableZeroCrossing'), 'off')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m_ch/Chart', 'NonTerminalMaxIterations'), '500')",
    );

    // Reverse direction: set_param reflects in handle get().
    run(
        &mut e,
        "set_param('m_ch/Chart', 'ChartUpdate', 'Continuous', 'EnableZeroCrossing', 'on');",
    );
    holds(&mut e, "strcmp(get(ch, 'ChartUpdate'), 'CONTINUOUS')");
    holds(&mut e, "get(ch, 'EnableZeroCrossing') == true");

    // get(ch) returns struct of all properties.
    run(&mut e, "info = get(ch);");
    holds(
        &mut e,
        "isstruct(info) && strcmp(info.ChartUpdate, 'CONTINUOUS') && info.Id == 1",
    );
}

// 3. Stateflow.State CRUD, handle identity, and cascading delete with transitions.
#[test]
fn blocksim_s5b_state_crud_and_cascade_delete() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_st');
         ch = sfroot().find('-isa', 'Stateflow.Chart');
         s1 = Stateflow.State(ch);
         s1.Name = 'Idle';
         s1.Position = [20 30 120 80];
         s2 = Stateflow.State(ch);
         set(s2, 'LabelString', sprintf('Active\\nen: y = 1;'), 'Decomposition', 'PARALLEL_AND', 'Position', [200 30 140 90]);
         t = Stateflow.Transition(ch);
         t.Source = s1;
         t.Destination = s2;",
    );
    holds(&mut e, "strcmp(s1.Name, 'Idle')");
    holds(&mut e, "strcmp(s1.LabelString, 'Idle')");
    holds(&mut e, "isequal(s1.Position, [20 30 120 80])");
    holds(&mut e, "strcmp(s1.Decomposition, 'EXCLUSIVE_OR')");
    holds(&mut e, "strcmp(s1.Path, 'm_st/Chart')");
    holds(&mut e, "s1.Chart == ch && s1.Machine == ch.Machine");
    holds(&mut e, "strcmp(s2.Name, 'Active')");
    holds(&mut e, "strcmp(s2.Decomposition, 'PARALLEL_AND')");

    // Separate handle from find sees live edits and compares equal.
    run(
        &mut e,
        "s1_found = ch.find('-isa', 'Stateflow.State', 'Name', 'Idle');",
    );
    holds(&mut e, "s1_found == s1 && isequal(s1_found, s1)");
    run(&mut e, "s1_found.Name = 'Standby';");
    holds(&mut e, "strcmp(s1.Name, 'Standby')");

    // Renaming s2 preserves its action body in LabelString.
    run(&mut e, "s2.Name = 'Running';");
    holds(&mut e, "strcmp(s2.Name, 'Running')");
    holds(
        &mut e,
        "strcmp(s2.LabelString, sprintf('Running\\nen: y = 1;'))",
    );

    // Deleting s1 removes s1 and its incident transition t, leaving s2 intact.
    run(&mut e, "delete(s1);");
    holds(&mut e, "~isvalid(s1) && ~isvalid(s1_found) && ~isvalid(t)");
    holds(&mut e, "isvalid(s2)");
    holds(&mut e, "numel(ch.find('-isa', 'Stateflow.State')) == 1");
    holds(&mut e, "isempty(ch.find('-isa', 'Stateflow.Transition'))");

    let err = error(&mut e, "s1.Name");
    assert!(err.contains("Invalid or deleted"), "{err}");
}

// 4. Stateflow.Transition CRUD including default transitions (empty Source) and OClocks.
#[test]
fn blocksim_s5b_transition_crud_default_and_oclocks() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_tr');
         ch = sfroot().find('-isa', 'Stateflow.Chart');
         a = Stateflow.State(ch); a.Name = 'A';
         b = Stateflow.State(ch); b.Name = 'B';
         td = Stateflow.Transition(ch);
         td.Source = [];
         td.Destination = a;
         td.DestinationOClock = 12;
         t1 = Stateflow.Transition(ch);
         t1.Source = a;
         t1.Destination = b;
         t1.LabelString = '[u > 0]{c = 1;}/y = 2;';
         t1.SourceOClock = 3;
         t1.DestinationOClock = 9;
         t1.MidPoint = [160 70];
         t1.LabelPosition = [140 50 80 20];",
    );
    holds(&mut e, "isempty(td.Source)");
    holds(&mut e, "td.Destination == a");
    holds(&mut e, "td.DestinationOClock == 12");
    holds(&mut e, "t1.Source == a && t1.Destination == b");
    holds(&mut e, "t1.SourceOClock == 3 && t1.DestinationOClock == 9");
    holds(&mut e, "isequal(t1.MidPoint, [160 70])");
    holds(&mut e, "isequal(t1.LabelPosition, [140 50 80 20])");
    holds(&mut e, "strcmp(t1.LabelString, '[u > 0]{c = 1;}/y = 2;')");

    // find by empty Source finds only the default transition.
    run(
        &mut e,
        "defs = ch.find('-isa', 'Stateflow.Transition', 'Source', []);",
    );
    holds(&mut e, "defs == td");

    // Reassigning Source back to [] turns t1 into a default transition; delete(t1) keeps states.
    run(&mut e, "t1.Source = []; delete(t1);");
    holds(
        &mut e,
        "~isvalid(t1) && isvalid(a) && isvalid(b) && isvalid(td)",
    );
    holds(
        &mut e,
        "numel(ch.find('-isa', 'Stateflow.Transition')) == 1",
    );
}

// 5. Stateflow.Junction CRUD (CONNECTIVE and HISTORY) + connected transition cleanup.
#[test]
fn blocksim_s5b_junction_connective_and_history_crud() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_jn');
         ch = sfroot().find('-isa', 'Stateflow.Chart');
         s = Stateflow.State(ch); s.Name = 'Super';
         jc = Stateflow.Junction(ch);
         jc.Position = [120 80 7];
         jh = Stateflow.Junction(s);
         jh.Type = 'HISTORY';
         jh.Position = [60 50 8];
         t = Stateflow.Transition(ch);
         t.Source = s;
         t.Destination = jc;",
    );
    holds(&mut e, "strcmp(jc.Type, 'CONNECTIVE')");
    holds(&mut e, "isequal(jc.Position, [120 80 7])");
    holds(&mut e, "strcmp(jc.Path, 'm_jn/Chart')");
    holds(&mut e, "strcmp(jh.Type, 'HISTORY')");
    holds(&mut e, "isequal(jh.Position, [60 50 8])");
    holds(&mut e, "strcmp(jh.Path, 'm_jn/Chart/Super')");
    holds(&mut e, "t.Destination == jc");

    run(
        &mut e,
        "hist = ch.find('-isa', 'Stateflow.Junction', 'Type', 'HISTORY');",
    );
    holds(&mut e, "hist == jh");

    // Deleting connective junction removes transition t connected to it.
    run(&mut e, "delete(jc);");
    holds(&mut e, "~isvalid(jc) && ~isvalid(t) && isvalid(jh)");
    holds(&mut e, "numel(ch.find('-isa', 'Stateflow.Junction')) == 1");
}

// 6. Stateflow.Data across all scopes, Props.InitialValue/InitialValue, Port sync & sim.
#[test]
fn blocksim_s5b_data_all_scopes_props_and_port_sync() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_dt');
         ch = sfroot().find('-isa', 'Stateflow.Chart');
         d_in1 = Stateflow.Data(ch); d_in1.Name = 'u1'; d_in1.Scope = 'Input';
         d_in2 = Stateflow.Data(ch); d_in2.Name = 'u2'; d_in2.Scope = 'Input';
         d_out = Stateflow.Data(ch); d_out.Name = 'y'; d_out.Scope = 'Output';
         d_out.Props.InitialValue = '7.5';
         d_loc = Stateflow.Data(ch); d_loc.Name = 'x'; d_loc.Scope = 'Local';
         d_loc.InitialValue = '3'; d_loc.DataType = 'double'; d_loc.UpdateMethod = 'CONTINUOUS';
         d_par = Stateflow.Data(ch); d_par.Name = 'K'; d_par.Scope = 'Parameter';
         d_con = Stateflow.Data(ch); d_con.Name = 'G'; d_con.Scope = 'Constant';
         set(d_con, 'Props.InitialValue', '9.81', 'DataType', 'single');
         d_tmp = Stateflow.Data(ch); d_tmp.Name = 'tmp'; d_tmp.Scope = 'Temporary';",
    );
    holds(
        &mut e,
        "d_in1.Port == 1 && d_in2.Port == 2 && d_out.Port == 1",
    );
    holds(
        &mut e,
        "isempty(d_loc.Port) && isempty(d_par.Port) && isempty(d_con.Port) && isempty(d_tmp.Port)",
    );
    holds(
        &mut e,
        "strcmp(d_out.InitialValue, '7.5') && strcmp(d_out.Props.InitialValue, '7.5')",
    );
    holds(
        &mut e,
        "strcmp(get(d_out, 'Props.InitialValue'), '7.5') && strcmp(d_loc.Props.InitialValue, '3')",
    );
    holds(
        &mut e,
        "strcmp(d_loc.UpdateMethod, 'CONTINUOUS') && strcmp(d_con.DataType, 'single')",
    );
    holds(&mut e, "strcmp(d_con.InitialValue, '9.81')");
    holds(
        &mut e,
        "isequal(get_param('m_dt/Chart', 'Ports'), [2 1 0 0 0 0 0 0 0])",
    );

    // Reorder Input port: move u2 to Port 1 -> u2=1, u1=2.
    run(&mut e, "d_in2.Port = 1;");
    holds(&mut e, "d_in2.Port == 1 && d_in1.Port == 2");

    // Change u1 from Input to Local -> Ports shrinks from 2 to 1.
    run(&mut e, "d_in1.Scope = 'Local';");
    holds(&mut e, "isempty(d_in1.Port) && d_in2.Port == 1");
    holds(
        &mut e,
        "isequal(get_param('m_dt/Chart', 'Ports'), [1 1 0 0 0 0 0 0 0])",
    );

    // Delete u2 and wire Chart output to Outport -> sim produces exact InitialValue 7.5.
    run(
        &mut e,
        "delete(d_in2);
         delete(d_par);
         delete(d_loc);
         delete(d_tmp);
         add_block('simulink/Sinks/Out1', 'm_dt/Out1');
         add_line('m_dt', 'Chart/1', 'Out1/1');
         out = sim('m_dt', 'StopTime', '1', 'FixedStep', '0.5', 'SaveFormat', 'Array');",
    );
    holds(
        &mut e,
        "isequal(get_param('m_dt/Chart', 'Ports'), [0 1 0 0 0 0 0 0 0])",
    );
    holds(&mut e, "isequal(out.yout', [7.5 7.5 7.5])");
}

// 7. Stateflow.Event CRUD across scopes, triggers, and Chart block port sync.
#[test]
fn blocksim_s5b_event_crud_scopes_triggers_and_port_sync() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_ev');
         ch = sfroot().find('-isa', 'Stateflow.Chart');
         e_loc = Stateflow.Event(ch); e_loc.Name = 'tick_local';
         e_in = Stateflow.Event(ch); e_in.Name = 'clk'; e_in.Scope = 'Input'; e_in.Trigger = 'Rising';
         e_out1 = Stateflow.Event(ch); e_out1.Name = 'trig1'; e_out1.Scope = 'Output'; e_out1.Trigger = 'Function call';
         e_out2 = Stateflow.Event(ch); e_out2.Name = 'trig2'; e_out2.Scope = 'Output'; e_out2.Trigger = 'Either';",
    );
    holds(
        &mut e,
        "strcmp(e_loc.Scope, 'Local') && isempty(e_loc.Port)",
    );
    holds(
        &mut e,
        "strcmp(e_in.Scope, 'Input') && strcmp(e_in.Trigger, 'Rising') && e_in.Port == 1",
    );
    holds(
        &mut e,
        "strcmp(e_out1.Trigger, 'Function call') && e_out1.Port == 1 && e_out2.Port == 2",
    );
    holds(
        &mut e,
        "isequal(get_param('m_ev/Chart', 'Ports'), [1 2 0 0 0 0 0 0 0])",
    );

    run(&mut e, "e_in.Trigger = 'Falling'; delete(e_out1);");
    holds(&mut e, "strcmp(e_in.Trigger, 'Falling')");
    holds(&mut e, "~isvalid(e_out1) && e_out2.Port == 1");
    holds(
        &mut e,
        "isequal(get_param('m_ev/Chart', 'Ports'), [1 1 0 0 0 0 0 0 0])",
    );
}

// 8. Stateflow.Function and Stateflow.EMFunction CRUD + nested objects.
#[test]
fn blocksim_s5b_function_and_emfunction_crud() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_fn');
         ch = sfroot().find('-isa', 'Stateflow.Chart');
         gf = Stateflow.Function(ch);
         gf.LabelString = 'y = clamp_val(x, lo, hi)';
         gf.Position = [10 200 180 120];
         g_in = Stateflow.Data(gf); g_in.Name = 'x'; g_in.Scope = 'Input';
         g_j = Stateflow.Junction(gf);
         g_t = Stateflow.Transition(gf); g_t.Destination = g_j;
         ef = Stateflow.EMFunction(ch);
         ef.Script = sprintf('function z = hyp2(a, b)\\nz = sqrt(a^2 + b^2);\\nend');
         ef.Position = [220 200 180 120];",
    );
    holds(&mut e, "strcmp(gf.Name, 'clamp_val')");
    holds(&mut e, "strcmp(gf.LabelString, 'y = clamp_val(x, lo, hi)')");
    holds(&mut e, "isequal(gf.Position, [10 200 180 120])");
    holds(&mut e, "strcmp(g_in.Path, 'm_fn/Chart/clamp_val')");
    holds(&mut e, "g_in.getParent() == gf && g_j.getParent() == gf");
    // Data inside graphical function does NOT create Chart block ports.
    holds(
        &mut e,
        "isequal(get_param('m_fn/Chart', 'Ports'), [0 0 0 0 0 0 0 0 0])",
    );

    holds(&mut e, "strcmp(ef.Name, 'hyp2')");
    holds(&mut e, "contains(ef.Script, 'sqrt(a^2 + b^2)')");
    holds(&mut e, "isequal(ef.Position, [220 200 180 120])");

    // Delete graphical function cascades to its data, junction, and transition.
    run(&mut e, "delete(gf); delete(ef);");
    holds(
        &mut e,
        "~isvalid(gf) && ~isvalid(g_in) && ~isvalid(g_j) && ~isvalid(g_t) && ~isvalid(ef)",
    );
    holds(&mut e, "isempty(ch.find('-isa', 'Stateflow.Function'))");
    holds(&mut e, "isempty(ch.find('-isa', 'Stateflow.EMFunction'))");
}

// 9. LabelString round-trip through s5a's label parser; bad labels error with position.
#[test]
fn blocksim_s5b_label_roundtrip_and_syntax_error_positions() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_lbl');
         ch = sfroot().find('-isa', 'Stateflow.Chart');
         s = Stateflow.State(ch);
         s.LabelString = sprintf('Motor\\nen: y = 0;\\ndu: y = y + 1;\\nex: y = -1;\\non reset: y = 0;');
         t = Stateflow.Transition(ch);
         t.LabelString = 'tick[y >= 5]{c = c + 1;}/y = 0;';",
    );
    // Stored ChartModel labels parse identically with s5a's parser.
    let cm = chart_clone(&mut e, "m_lbl", "Chart");
    let st_ast = parse_state_label(&cm.states[0].label_string).expect("valid state label");
    assert_eq!(st_ast.name, "Motor");
    assert_eq!(st_ast.sections.len(), 4);
    let tr_ast =
        parse_transition_label(&cm.transitions[0].label_string).expect("valid transition label");
    assert_eq!(tr_ast.events, vec!["tick"]);
    assert_eq!(tr_ast.condition_text.as_deref(), Some("y >= 5"));

    // Invalid state label errors with line/col/byte position and leaves previous label untouched.
    let err_s = error(&mut e, "s.LabelString = sprintf('Motor\\nbogus: y = 1;');");
    assert!(err_s.contains("line 2"), "{err_s}");
    assert!(err_s.contains("col"), "{err_s}");
    holds(&mut e, "strcmp(s.Name, 'Motor')");
    holds(&mut e, "contains(s.LabelString, 'du: y = y + 1;')");

    // Invalid transition label errors with line/col/byte position and leaves previous label untouched.
    let err_t = error(&mut e, "t.LabelString = '[y > 0';");
    assert!(err_t.contains("line 1"), "{err_t}");
    assert!(err_t.contains("col 1"), "{err_t}");
    holds(
        &mut e,
        "strcmp(t.LabelString, 'tick[y >= 5]{c = c + 1;}/y = 0;')",
    );
}

// 10. ExecutionOrder on states and transitions.
#[test]
fn blocksim_s5b_execution_order_states_and_transitions() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_ord');
         ch = sfroot().find('-isa', 'Stateflow.Chart');
         ch.Decomposition = 'PARALLEL_AND';
         s1 = Stateflow.State(ch); s1.Name = 'First';
         s2 = Stateflow.State(ch); s2.Name = 'Second';
         s3 = Stateflow.State(ch); s3.Name = 'Third';",
    );
    holds(
        &mut e,
        "s1.ExecutionOrder == 1 && s2.ExecutionOrder == 2 && s3.ExecutionOrder == 3",
    );
    run(
        &mut e,
        "s1.ExecutionOrder = 3; s3.ExecutionOrder = 1;
         t1 = Stateflow.Transition(ch); t1.Source = s1; t1.Destination = s2; t1.ExecutionOrder = 2;
         t2 = Stateflow.Transition(ch); t2.Source = s1; t2.Destination = s3; t2.ExecutionOrder = 1;",
    );
    let cm = chart_clone(&mut e, "m_ord", "Chart");
    let ordered_states: Vec<&str> = cm
        .child_states(None)
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(ordered_states, vec!["Third", "Second", "First"]);
    let s1_id = cm.states.iter().find(|s| s.name == "First").unwrap().id;
    let out_tr: Vec<u32> = cm
        .outgoing_transitions(Some(s1_id), None)
        .iter()
        .map(|t| t.execution_order)
        .collect();
    assert_eq!(out_tr, vec![1, 2]);

    // Non-positive or non-integer ExecutionOrder rejected.
    let err0 = error(&mut e, "s1.ExecutionOrder = 0;");
    assert!(err0.contains("positive integer"), "{err0}");
    let errf = error(&mut e, "t1.ExecutionOrder = 1.5;");
    assert!(errf.contains("positive integer"), "{errf}");
}

// 11. Parent/child state hierarchy, Path composition, and -depth search.
#[test]
fn blocksim_s5b_parent_child_state_hierarchy_and_depth_find() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_hier');
         ch = sfroot().find('-isa', 'Stateflow.Chart');
         outer = Stateflow.State(ch); outer.Name = 'Outer';
         mid = Stateflow.State(outer); mid.Name = 'Mid';
         leaf = Stateflow.State(mid); leaf.Name = 'Leaf';
         t_inner = Stateflow.Transition(outer); t_inner.Destination = mid;
         d_inner = Stateflow.Data(outer); d_inner.Name = 'sub_x';",
    );
    holds(&mut e, "strcmp(outer.Path, 'm_hier/Chart')");
    holds(&mut e, "strcmp(mid.Path, 'm_hier/Chart/Outer')");
    holds(&mut e, "strcmp(leaf.Path, 'm_hier/Chart/Outer/Mid')");
    holds(&mut e, "strcmp(t_inner.Path, 'm_hier/Chart/Outer')");
    holds(&mut e, "strcmp(d_inner.Path, 'm_hier/Chart/Outer')");
    holds(
        &mut e,
        "leaf.getParent() == mid && mid.getParent() == outer && outer.getParent() == ch",
    );

    // Depth-bounded find on chart: depth 1 = Outer only; depth 2 = Outer + Mid; unlimited = all 3.
    holds(
        &mut e,
        "numel(ch.find('-isa', 'Stateflow.State', '-depth', 1)) == 1",
    );
    holds(
        &mut e,
        "numel(ch.find('-isa', 'Stateflow.State', '-depth', 2)) == 2",
    );
    holds(&mut e, "numel(ch.find('-isa', 'Stateflow.State')) == 3");
    holds(
        &mut e,
        "ch.find('-isa', 'Stateflow.State', 'Path', 'm_hier/Chart/Outer/Mid') == leaf",
    );

    // Deleting outer cascades to mid, leaf, t_inner, and d_inner.
    run(&mut e, "delete(outer);");
    holds(
        &mut e,
        "~isvalid(outer) && ~isvalid(mid) && ~isvalid(leaf) && ~isvalid(t_inner) && ~isvalid(d_inner)",
    );
    holds(&mut e, "isempty(ch.find('-isa', 'Stateflow.State'))");
}

// 12. Invalid properties, invalid values, atomic rollback, and wrong parent kinds leave chart unchanged.
#[test]
fn blocksim_s5b_invalid_properties_values_and_wrong_parents_leave_chart_unchanged() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_inv');
         sfnew('m_other');
         rt = sfroot;
         ch = rt.find('-isa', 'Stateflow.Chart', 'Path', 'm_inv/Chart');
         ch2 = rt.find('-isa', 'Stateflow.Chart', 'Path', 'm_other/Chart');
         s = Stateflow.State(ch); s.Name = 'KeepMe';
         s_other = Stateflow.State(ch2); s_other.Name = 'Foreign';
         t = Stateflow.Transition(ch); t.Source = s;
         j = Stateflow.Junction(ch);
         d = Stateflow.Data(ch); d.Name = 'x';
         ev = Stateflow.Event(ch); ev.Name = 'ev1';",
    );
    let snapshot = chart_clone(&mut e, "m_inv", "Chart");

    // Unknown property get/set and read-only properties.
    assert!(error(&mut e, "s.NoSuchProp").contains("Unrecognized property"));
    assert!(error(&mut e, "s.NoSuchProp = 1;").contains("Unrecognized property"));
    assert!(error(&mut e, "s.Id = 99;").contains("read-only"));
    assert!(error(&mut e, "s.Path = 'x';").contains("read-only"));
    assert!(error(&mut e, "rt.Name = 'x';").contains("read-only"));
    assert!(error(&mut e, "ch.Machine.Name = 'x';").contains("read-only"));

    // Invalid enum / numeric / cross-chart values.
    assert!(error(&mut e, "ch.ActionLanguage = 'C';").contains("MATLAB"));
    assert!(error(&mut e, "ch.ChartUpdate = 'Bogus';").contains("ChartUpdate"));
    assert!(error(&mut e, "s.Decomposition = 'TRIANGLE';").contains("Decomposition"));
    assert!(error(&mut e, "s.Position = [1 2 3];").contains("4-element"));
    assert!(error(&mut e, "j.Type = 'DEEP';").contains("Junction Type"));
    assert!(error(&mut e, "d.Scope = 'Global';").contains("Data Scope"));
    assert!(error(&mut e, "d.DataType = 'fixed16';").contains("DataType"));
    assert!(error(&mut e, "d.UpdateMethod = 'HYBRID';").contains("UpdateMethod"));
    assert!(error(&mut e, "ev.Scope = 'Constant';").contains("Event Scope"));
    assert!(error(&mut e, "ev.Trigger = 'Level';").contains("Event Trigger"));
    assert!(error(&mut e, "t.SourceOClock = 15;").contains("[0, 12]"));
    assert!(error(&mut e, "t.Source = d;").contains("Stateflow.State"));
    assert!(error(&mut e, "t.Destination = s_other;").contains("same Stateflow chart"));

    // Multi-pair set rolls back atomically on error.
    assert!(
        error(&mut e, "set(s, 'Name', 'ShouldNotCommit', 'Bogus', 1);").contains("Unrecognized")
    );
    holds(&mut e, "strcmp(s.Name, 'KeepMe')");

    // Wrong parent kinds for constructors.
    assert!(error(&mut e, "Stateflow.State(rt);").contains("invalid parent"));
    assert!(error(&mut e, "Stateflow.State(ch.Machine);").contains("invalid parent"));
    assert!(error(&mut e, "Stateflow.State(t);").contains("invalid parent"));
    assert!(error(&mut e, "Stateflow.Transition(d);").contains("invalid parent"));
    assert!(error(&mut e, "Stateflow.Junction(ev);").contains("invalid parent"));
    assert!(error(&mut e, "Stateflow.Data(j);").contains("invalid parent"));
    assert!(error(&mut e, "Stateflow.Event(t);").contains("invalid parent"));
    assert!(error(&mut e, "Stateflow.Function(d);").contains("invalid parent"));
    assert!(error(&mut e, "Stateflow.EMFunction(j);").contains("invalid parent"));
    assert!(error(&mut e, "Stateflow.State(42);").contains("valid Stateflow handle"));

    // Chart model must be byte-for-byte identical after every rejected call.
    assert_eq!(chart_clone(&mut e, "m_inv", "Chart"), snapshot);
}

// 13. Full .mrsim save_system / reload round-trip rediscovered via sfroot().find().
#[test]
fn blocksim_s5b_mrsim_save_reload_and_find_roundtrip() {
    let dir = temp_dir("mrsim_rt");
    let file = dir.join("sf_roundtrip.mrsim");
    let file_str = file.to_string_lossy().replace('\\', "/");

    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "bdclose('all');
             sfnew('sf_roundtrip');
             ch = sfroot().find('-isa', 'Stateflow.Chart');
             ch.ChartUpdate = 'DISCRETE';
             ch.SampleTime = '0.1';
             ch.ExecuteAtInitialization = true;
             s1 = Stateflow.State(ch); s1.LabelString = sprintf('Off\\nen: y = 0;'); s1.Position = [10 20 100 60];
             s2 = Stateflow.State(ch); s2.LabelString = sprintf('On\\nen: y = 1;'); s2.Position = [200 20 100 60];
             sub = Stateflow.State(s2); sub.Name = 'Warm';
             jh = Stateflow.Junction(s2); jh.Type = 'HISTORY';
             td = Stateflow.Transition(ch); td.Source = []; td.Destination = s1;
             t1 = Stateflow.Transition(ch); t1.Source = s1; t1.Destination = s2; t1.LabelString = '[u > 0]';
             du = Stateflow.Data(ch); du.Name = 'u'; du.Scope = 'Input';
             dy = Stateflow.Data(ch); dy.Name = 'y'; dy.Scope = 'Output'; dy.Props.InitialValue = '0';
             ev = Stateflow.Event(ch); ev.Name = 'go'; ev.Scope = 'Local';
             gf = Stateflow.Function(ch); gf.LabelString = 'r = sq(a)';
             ef = Stateflow.EMFunction(ch); ef.Script = sprintf('function r = dbl(a)\\nr = 2*a;\\nend');
             save_system('sf_roundtrip', '{file_str}');
             sfclose('sf_roundtrip', 0);"
        ),
    );
    // Old handles are invalid after closing.
    holds(&mut e, "~isvalid(ch) && ~isvalid(s1) && ~isvalid(t1)");

    // Reload from .mrsim and rediscover all objects via sfroot().find().
    run(
        &mut e,
        &format!(
            "load_system('{file_str}');
             rt = sfroot;
             ch2 = rt.find('-isa', 'Stateflow.Chart', 'Path', 'sf_roundtrip/Chart');
             s1_r = ch2.find('-isa', 'Stateflow.State', 'Name', 'Off');
             s2_r = ch2.find('-isa', 'Stateflow.State', 'Name', 'On');
             sub_r = ch2.find('-isa', 'Stateflow.State', 'Name', 'Warm');
             jh_r = ch2.find('-isa', 'Stateflow.Junction', 'Type', 'HISTORY');
             td_r = ch2.find('-isa', 'Stateflow.Transition', 'Source', []);
             t1_r = ch2.find('-isa', 'Stateflow.Transition', 'LabelString', '[u > 0]');
             du_r = ch2.find('-isa', 'Stateflow.Data', 'Name', 'u');
             dy_r = ch2.find('-isa', 'Stateflow.Data', 'Name', 'y');
             ev_r = ch2.find('-isa', 'Stateflow.Event', 'Name', 'go');
             gf_r = ch2.find('-isa', 'Stateflow.Function', 'Name', 'sq');
             ef_r = ch2.find('-isa', 'Stateflow.EMFunction', 'Name', 'dbl');"
        ),
    );
    holds(
        &mut e,
        "isvalid(ch2) && strcmp(ch2.ChartUpdate, 'DISCRETE') && strcmp(ch2.SampleTime, '0.1')",
    );
    holds(&mut e, "ch2.ExecuteAtInitialization == true");
    holds(&mut e, "isequal(s1_r.Position, [10 20 100 60])");
    holds(&mut e, "strcmp(sub_r.Path, 'sf_roundtrip/Chart/On')");
    holds(&mut e, "strcmp(jh_r.Path, 'sf_roundtrip/Chart/On')");
    holds(&mut e, "isempty(td_r.Source) && td_r.Destination == s1_r");
    holds(&mut e, "t1_r.Source == s1_r && t1_r.Destination == s2_r");
    holds(&mut e, "strcmp(du_r.Scope, 'Input') && du_r.Port == 1");
    holds(
        &mut e,
        "strcmp(dy_r.Scope, 'Output') && strcmp(dy_r.Props.InitialValue, '0')",
    );
    holds(&mut e, "strcmp(ev_r.Scope, 'Local')");
    holds(&mut e, "strcmp(gf_r.LabelString, 'r = sq(a)')");
    holds(&mut e, "contains(ef_r.Script, '2*a')");
    holds(
        &mut e,
        "isequal(get_param('sf_roundtrip/Chart', 'Ports'), [1 1 0 0 0 0 0 0 0])",
    );

    // Further edits through reloaded handles work.
    run(&mut e, "s1_r.Name = 'Idle';");
    holds(
        &mut e,
        "strcmp(ch2.find('-isa', 'Stateflow.State', 'Name', 'Idle').Name, 'Idle')",
    );

    let _ = std::fs::remove_dir_all(&dir);
}

// 14. Numeric find(x) regression alongside active Stateflow charts.
#[test]
fn blocksim_s5b_numeric_find_regression() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all');
         sfnew('m_num');
         rt = sfroot;
         ch = rt.find('-isa', 'Stateflow.Chart');
         s = Stateflow.State(ch); s.Name = 'S';
         v = [0 5 0 3 0 8];
         idx_all = find(v);
         idx_first2 = find(v, 2, 'first');
         idx_last2 = find(v, 2, 'last');
         M = [0 2; 4 0; 0 6];
         [r, c, vals] = find(M);
         idx_zero = find([0 0 0]);",
    );
    holds(&mut e, "isequal(idx_all, [2 4 6])");
    holds(&mut e, "isequal(idx_first2, [2 4])");
    holds(&mut e, "isequal(idx_last2, [4 6])");
    holds(&mut e, "isequal(r, [2; 1; 3])");
    holds(&mut e, "isequal(c, [1; 2; 2])");
    holds(&mut e, "isequal(vals, [4; 2; 6])");
    holds(&mut e, "isempty(idx_zero)");
    holds(&mut e, "find(ch, '-isa', 'Stateflow.State') == s");
}
