//! Block simulation stage 5 piece s5a: Stateflow Chart block (`sflib/Chart`),
//! chart object model, chart data scopes (`Input`, `Output`, `Local`,
//! `Parameter`, `Constant`), Stateflow label parser (`stateflow/label.rs`),
//! private per-chart [`ChartEngine`] API, `.mrsim` persistence, and simulation
//! of a no-states chart.
//!
//! Behaviour follows public Stateflow documentation pages only (never MATLAB
//! or MathWorks source). All expected numerical values are closed-form analytic.
use matrust::BlocksimExt;
use matrust::blocksim::blocks::{Params, s5_chart};
use matrust::blocksim::library::{LIBRARY, lookup};
use matrust::blocksim::signal::{DType, Dims};
use matrust::blocksim::stateflow::label::{
    OnTrigger, StateActionKind, parse_state_label, parse_transition_label,
};
use matrust::blocksim::stateflow::model::{
    ChartModel, ChartUpdate, DataScope, DataUpdateMethod, Decomposition, EventScope, EventTrigger,
    JunctionType, SfData, SfEvent, SfJunction, SfState, SfTransition, UnstableBehavior,
};
use matrust::syntax::Statement;
use matrust::{Array, Engine, Matrix};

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

fn make_data(name: &str, scope: DataScope, init: &str) -> SfData {
    SfData {
        id: 0,
        parent_id: None,
        name: name.to_string(),
        scope,
        port: None,
        data_type: if scope == DataScope::Input {
            "Inherit: Same as Simulink".to_string()
        } else {
            "double".to_string()
        },
        size: String::new(),
        initial_value: init.to_string(),
        update_method: DataUpdateMethod::Discrete,
    }
}

/// Mutates the `ChartModel` of block `block_name` inside loaded model `model`
/// and syncs its Simulink ports.
fn edit_chart(e: &mut Engine, model: &str, block_name: &str, f: impl FnOnce(&mut ChartModel)) {
    let reg = e.blocksim_registry_mut();
    let m = reg.model_index(model).expect("model loaded");
    let b = reg.diagrams[m]
        .block_index(block_name)
        .expect("chart block present");
    {
        let chart = reg.diagrams[m].blocks[b]
            .chart
            .as_deref_mut()
            .expect("block has ChartModel");
        f(chart);
    }
    reg.diagrams[m].sync_chart_ports(b, &mut reg.handles);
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

// 1. add_block of sflib/Chart, library browser presence, and get_param / set_param.
#[test]
fn blocksim_s5a_add_block_chart_and_get_set_param() {
    // Library browser data lists Chart under Stateflow with canonical path sflib/Chart.
    let row = lookup("sflib/Chart").expect("sflib/Chart in library");
    assert_eq!(row.name, "Chart");
    assert_eq!(row.path(), "sflib/Chart");
    assert!(row.sublibraries.contains(&"Stateflow"));
    assert_eq!(lookup("simulink/Stateflow/Chart").unwrap().name, "Chart");
    assert!(LIBRARY.iter().any(|r| r.path() == "sflib/Chart"));

    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('sflib/Chart', 'm/MyChart');",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'BlockType'), 'SubSystem')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'MaskType'), 'Stateflow')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'SFBlockType'), 'Chart')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'ReferenceBlock'), 'sflib/Chart')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'ChartUpdate'), 'Inherited')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'ActionLanguage'), 'MATLAB')",
    );
    holds(&mut e, "strcmp(get_param('m/MyChart', 'SampleTime'), '-1')");
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'ExecuteAtInitialization'), 'off')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'EnableZeroCrossing'), 'on')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'EnableNonTerminalStates'), 'off')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'NonTerminalMaxIterations'), '1000')",
    );
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'NonTerminalUnstableBehavior'), 'Throw Error')",
    );

    // find_system matches SFBlockType='Chart'.
    holds(
        &mut e,
        "isequal(find_system('m', 'SFBlockType', 'Chart'), {'m/MyChart'})",
    );

    // set_param updates both dialog params and the underlying ChartModel.
    run(
        &mut e,
        "set_param('m/MyChart', 'ChartUpdate', 'Discrete', 'SampleTime', '0.1', ...
                   'ExecuteAtInitialization', 'on', 'EnableZeroCrossing', 'off', ...
                   'EnableNonTerminalStates', 'on', 'NonTerminalMaxIterations', '250', ...
                   'NonTerminalUnstableBehavior', 'Proceed');",
    );
    let cm = chart_clone(&mut e, "m", "MyChart");
    assert_eq!(cm.name, "MyChart");
    assert_eq!(cm.chart_update, ChartUpdate::Discrete);
    assert_eq!(cm.sample_time, "0.1");
    assert!(cm.execute_at_initialization);
    assert!(!cm.enable_zero_crossing);
    assert!(cm.enable_non_terminal_states);
    assert_eq!(cm.non_terminal_max_iterations, 250);
    assert_eq!(cm.non_terminal_unstable_behavior, UnstableBehavior::Proceed);

    // Unsupported ActionLanguage, invalid ChartUpdate, and read-only SFBlockType fail cleanly.
    let err_c = error(&mut e, "set_param('m/MyChart', 'ActionLanguage', 'C');");
    assert!(err_c.contains("MATLAB"), "{err_c}");
    let err_upd = error(&mut e, "set_param('m/MyChart', 'ChartUpdate', 'Bogus');");
    assert!(err_upd.contains("ChartUpdate"), "{err_upd}");
    let err_ro = error(&mut e, "set_param('m/MyChart', 'SFBlockType', 'Other');");
    assert!(err_ro.contains("read-only"), "{err_ro}");
    // Original valid values remain intact after rejected set_param calls.
    holds(
        &mut e,
        "strcmp(get_param('m/MyChart', 'ChartUpdate'), 'Discrete')",
    );
}

// 2. Port count and order stay synchronized with Input/Output data (ignoring Local/Param/Const).
#[test]
fn blocksim_s5a_port_count_and_order_sync_with_data() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('sflib/Chart', 'm/C');",
    );
    holds(
        &mut e,
        "isequal(get_param('m/C', 'Ports'), [0 0 0 0 0 0 0 0 0])",
    );

    let mut id_u2 = 0u32;
    edit_chart(&mut e, "m", "C", |c| {
        c.add_data(make_data("u1", DataScope::Input, "")).unwrap();
        c.add_data(make_data("loc", DataScope::Local, "5")).unwrap();
        c.add_data(make_data("P", DataScope::Parameter, ""))
            .unwrap();
        id_u2 = c.add_data(make_data("u2", DataScope::Input, "")).unwrap();
        c.add_data(make_data("y1", DataScope::Output, "1")).unwrap();
        c.add_data(make_data("K", DataScope::Constant, "9.81"))
            .unwrap();
        c.add_data(make_data("y2", DataScope::Output, "2")).unwrap();
    });
    holds(
        &mut e,
        "isequal(get_param('m/C', 'Ports'), [2 2 0 0 0 0 0 0 0])",
    );
    holds(
        &mut e,
        "length(get_param('m/C', 'PortHandles').Inport) == 2",
    );
    holds(
        &mut e,
        "length(get_param('m/C', 'PortHandles').Outport) == 2",
    );

    let cm = chart_clone(&mut e, "m", "C");
    let ins: Vec<(&str, Option<u32>)> = cm
        .input_data()
        .iter()
        .map(|d| (d.name.as_str(), d.port))
        .collect();
    let outs: Vec<(&str, Option<u32>)> = cm
        .output_data()
        .iter()
        .map(|d| (d.name.as_str(), d.port))
        .collect();
    assert_eq!(ins, vec![("u1", Some(1)), ("u2", Some(2))]);
    assert_eq!(outs, vec![("y1", Some(1)), ("y2", Some(2))]);

    // Copying a Chart block preserves its ChartModel and port counts.
    run(&mut e, "add_block('m/C', 'm/C_copy');");
    holds(
        &mut e,
        "isequal(get_param('m/C_copy', 'Ports'), [2 2 0 0 0 0 0 0 0])",
    );
    assert_eq!(chart_clone(&mut e, "m", "C_copy").name, "C_copy");

    // Wiring lines then removing Input u2 shrinks ports from 2 to 1 and drops the line on port 2.
    run(
        &mut e,
        "add_block('simulink/Sources/Constant', 'm/K1');
         add_block('simulink/Sources/Constant', 'm/K2');
         add_line('m', 'K1/1', 'C/1');
         add_line('m', 'K2/1', 'C/2');",
    );
    edit_chart(&mut e, "m", "C", |c| {
        assert!(c.remove_data(id_u2));
    });
    holds(
        &mut e,
        "isequal(get_param('m/C', 'Ports'), [1 2 0 0 0 0 0 0 0])",
    );
    holds(&mut e, "get_param('m/C', 'LineHandles').Inport(1) > 0");
}

// 3. Parameter data resolves from base workspace and model workspace (model shadows base).
#[test]
fn blocksim_s5a_parameter_from_base_and_model_workspace() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('sflib/Chart', 'm/C');
         add_block('simulink/Sinks/Out1', 'm/Out1');",
    );
    edit_chart(&mut e, "m", "C", |c| {
        c.add_data(make_data("gain_base", DataScope::Parameter, ""))
            .unwrap();
        c.add_data(make_data("gain_shadow", DataScope::Parameter, ""))
            .unwrap();
        c.add_data(make_data("y", DataScope::Output, "gain_base + gain_shadow"))
            .unwrap();
    });
    run(
        &mut e,
        "add_line('m', 'C/1', 'Out1/1');
         set_param('m', 'SaveFormat', 'Array', 'FixedStep', '0.5', 'StopTime', '1');",
    );

    // Missing parameter in both workspaces produces a clear compile error naming the parameter.
    run(&mut e, "clear gain_base gain_shadow;");
    let missing = error(&mut e, "sim('m');");
    assert!(missing.contains("gain_base"), "{missing}");

    // Base workspace only: gain_base = 3, gain_shadow = 10 -> y = 13.
    run(&mut e, "gain_base = 3; gain_shadow = 10; out1 = sim('m');");
    holds(&mut e, "isequal(out1.yout', [13 13 13])");

    // Model workspace shadows base workspace: gain_shadow = 100 in model workspace -> y = 103.
    run(
        &mut e,
        "mw = get_param('m', 'ModelWorkspace');
         assignin(mw, 'gain_shadow', 100);
         out2 = sim('m');",
    );
    holds(&mut e, "isequal(out2.yout', [103 103 103])");

    // Verify ChartBlock directly resolves Parameter values into its private ChartEngine.
    let rec = {
        let reg = e.blocksim_registry_mut();
        let m = reg.model_index("m").unwrap();
        let b = reg.diagrams[m].block_index("C").unwrap();
        reg.diagrams[m].blocks[b].clone()
    };
    let mut eval = |expr: &str| -> Result<Matrix, String> {
        match expr.trim() {
            "gain_base" => Ok(Matrix::scalar(3.0)),
            "gain_shadow" => Ok(Matrix::scalar(100.0)),
            "gain_base + gain_shadow" => Ok(Matrix::scalar(103.0)),
            "-1" => Ok(Matrix::scalar(-1.0)),
            other => Err(format!("unexpected expr {other}")),
        }
    };
    let cb = s5_chart::ChartBlock::new(&mut Params::new(&rec, &mut eval)).unwrap();
    assert_eq!(cb.resolved_parameters().len(), 2);
    assert_eq!(cb.engine().get_scalar("gain_base").unwrap(), 3.0);
    assert_eq!(cb.engine().get_scalar("gain_shadow").unwrap(), 100.0);
    assert_eq!(cb.engine().get_scalar("y").unwrap(), 103.0);
}

// 4. Constant and Local data initial values (scalars, vectors, matrices, expressions, Size expansion).
#[test]
fn blocksim_s5a_constant_and_local_data_init_values() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('sflib/Chart', 'm/C');",
    );
    edit_chart(&mut e, "m", "C", |c| {
        c.add_data(make_data("G", DataScope::Constant, "9.81"))
            .unwrap();
        c.add_data(make_data("TWO_PI", DataScope::Constant, "2*pi"))
            .unwrap();
        c.add_data(make_data("loc_default", DataScope::Local, ""))
            .unwrap();
        c.add_data(make_data("loc_vec", DataScope::Local, "[10; 20; 30]"))
            .unwrap();
        let mut loc_mat = make_data("loc_mat", DataScope::Local, "7");
        loc_mat.size = "[2 2]".to_string();
        c.add_data(loc_mat).unwrap();
        let mut y = make_data("y", DataScope::Output, "[1 2; 3 4]");
        y.size = "[2 2]".to_string();
        c.add_data(y).unwrap();
    });

    let rec = {
        let reg = e.blocksim_registry_mut();
        let m = reg.model_index("m").unwrap();
        let b = reg.diagrams[m].block_index("C").unwrap();
        reg.diagrams[m].blocks[b].clone()
    };
    let mut eval = |expr: &str| -> Result<Matrix, String> {
        let mut tmp = Engine::default();
        tmp.execute(&format!("v__ = {expr};"))
            .map_err(|err| err.to_string())?;
        match tmp.array("v__") {
            Some(Array::Numeric(m)) => Ok(m),
            _ => Err("not numeric".into()),
        }
    };
    let cb = s5_chart::ChartBlock::new(&mut Params::new(&rec, &mut eval)).unwrap();
    assert!((cb.engine().get_scalar("G").unwrap() - 9.81).abs() < 1e-12);
    assert!((cb.engine().get_scalar("TWO_PI").unwrap() - std::f64::consts::TAU).abs() < 1e-12);
    assert_eq!(cb.engine().get_scalar("loc_default").unwrap(), 0.0);
    assert_eq!(
        cb.engine().get_signal("loc_vec").unwrap().data,
        vec![10.0, 20.0, 30.0]
    );
    let mat = cb.engine().get_signal("loc_mat").unwrap();
    assert_eq!((mat.rows, mat.cols), (2, 2));
    assert_eq!(mat.data, vec![7.0, 7.0, 7.0, 7.0]);
    let out = cb.engine().get_signal("y").unwrap();
    assert_eq!((out.rows, out.cols), (2, 2));
    // Column-major order for [1 2; 3 4].
    assert_eq!(out.data, vec![1.0, 3.0, 2.0, 4.0]);
}

// 5. Label parser ASTs for state labels and transition labels (parsed once via MATLAB parser).
#[test]
fn blocksim_s5a_label_parser_state_and_transition_asts() {
    let st = parse_state_label(
        "Falling /\n\
         entry: p = p0; v = v0;\n\
         du:\n\
           p_dot = v;\n\
           v_dot = -g;\n\
           for k = 1:3\n\
             acc = acc + k;\n\
           end\n\
         ex: done = 1;\n\
         on reset_ev: v = 0;\n\
         on after(5, tick): ticks_hit = 1;\n\
         en, du: y = p;",
    )
    .unwrap();
    assert_eq!(st.name, "Falling");
    assert_eq!(st.sections.len(), 6);
    assert_eq!(st.entry_stmts().count(), 3); // p=p0, v=v0, y=p
    assert_eq!(st.during_stmts().count(), 4); // p_dot=v, v_dot=-g, for..end, y=p
    assert_eq!(st.exit_stmts().count(), 1);
    assert_eq!(st.on_event_stmts("reset_ev").count(), 1);
    assert_eq!(
        st.sections[4].kinds,
        vec![StateActionKind::On(OnTrigger::Temporal {
            operator: "after".into(),
            args: "5, tick".into()
        })]
    );

    // Transition label with events, nested-bracket + transpose guard, condition action, and /{t}.
    let tr = parse_transition_label(
        "E1 | E2 [isequal(a, [1 2]) && b' == 3 && ~strcmp(s, '[not end]')]{c = {1, 2}; k = k + 1;}/{y = k * 2;}",
    )
    .unwrap();
    assert_eq!(tr.events, vec!["E1", "E2"]);
    assert!(tr.condition.is_some());
    assert_eq!(tr.condition_action.len(), 2);
    assert_eq!(tr.transition_action.len(), 1);

    // Bare `/t` without braces, plus partial forms.
    let tr_bare = parse_transition_label("[x >= 5]/y = x + 1; z = 2;").unwrap();
    assert!(tr_bare.events.is_empty());
    assert!(tr_bare.condition.is_some());
    assert!(tr_bare.condition_action.is_empty());
    assert_eq!(tr_bare.transition_action.len(), 2);

    let tr_ev_only = parse_transition_label("tick").unwrap();
    assert_eq!(tr_ev_only.events, vec!["tick"]);
    assert!(tr_ev_only.condition.is_none());

    let tr_empty = parse_transition_label("  % unconditional default\n").unwrap();
    assert!(tr_empty.events.is_empty());
    assert!(tr_empty.condition.is_none());
    assert!(tr_empty.condition_action.is_empty());
    assert!(tr_empty.transition_action.is_empty());
}

// 6. Label parser syntax errors carry the original label and exact position, and fail chart compile.
#[test]
fn blocksim_s5a_label_parser_syntax_errors_carry_label_and_position() {
    // Unclosed condition bracket.
    let err = parse_transition_label("E [x > 0").unwrap_err();
    assert_eq!(err.label, "E [x > 0");
    assert_eq!(err.byte, 2);
    assert_eq!((err.line, err.col), (1, 3));
    assert!(err.to_string().contains("E [x > 0"));

    // Empty condition [].
    let err = parse_transition_label("[]/y = 1;").unwrap_err();
    assert_eq!(err.byte, 0);
    assert!(err.message.contains("empty condition"));

    // Out-of-order {c}[C].
    let err = parse_transition_label("{x = 1;} [y > 0]").unwrap_err();
    assert_eq!(err.byte, 9);
    assert_eq!(err.col, 10);

    // Bare trailing '/'.
    let err = parse_transition_label("[x > 0]/   ").unwrap_err();
    assert_eq!(err.byte, 7);

    // Assignment inside condition (not a valid MATLAB expression).
    let err = parse_transition_label("[x = 1]").unwrap_err();
    assert_eq!(err.label, "[x = 1]");
    assert!(err.byte >= 1);

    // State label errors: empty, invalid name, unlabeled body, unknown header, MATLAB error.
    let e_empty = parse_state_label("   \n% comment").unwrap_err();
    assert_eq!((e_empty.line, e_empty.col), (1, 1));

    let e_name = parse_state_label("123Bad\nen: x = 1;").unwrap_err();
    assert_eq!((e_name.line, e_name.col), (1, 1));

    let e_unlabeled = parse_state_label("Good\nx = 1;").unwrap_err();
    assert_eq!((e_unlabeled.line, e_unlabeled.col), (2, 1));

    let e_hdr = parse_state_label("Good\nunknown: x = 1;").unwrap_err();
    assert_eq!((e_hdr.line, e_hdr.col), (2, 1));
    assert!(e_hdr.message.contains("unknown"));

    let e_mat = parse_state_label("Good\nen:\n  x = 1 + ;").unwrap_err();
    assert_eq!(e_mat.line, 3);
    assert!(e_mat.label.contains("x = 1 + ;"));

    // A chart with a broken state label fails sim compilation with the label error.
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('bad_sf');
         add_block('sflib/Chart', 'bad_sf/C');",
    );
    edit_chart(&mut e, "bad_sf", "C", |c| {
        c.add_state(SfState {
            id: 0,
            parent_id: None,
            name: "Broken".into(),
            label_string: "Broken\nen: x = (1 + 2;".into(),
            decomposition: Decomposition::ExclusiveOr,
            execution_order: 1,
            position: [10., 10., 100., 60.],
        })
        .unwrap();
    });
    let sim_err = error(&mut e, "sim('bad_sf');");
    assert!(sim_err.contains("bad_sf/C"), "{sim_err}");
    assert!(sim_err.contains("Broken"), "{sim_err}");
}

// 7. .mrsim save/load round-trip preserves chart model, data, labels, ports, lines, and sim output.
#[test]
fn blocksim_s5a_mrsim_save_load_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sf_rt.mrsim");
    let path_s = path.to_string_lossy().replace('\\', "/");

    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('sf_rt');
         add_block('simulink/Sources/Constant', 'sf_rt/InVal', 'Value', '4');
         add_block('sflib/Chart', 'sf_rt/C');
         add_block('simulink/Sinks/Out1', 'sf_rt/Out1');
         set_param('sf_rt/C', 'ChartUpdate', 'Discrete', 'SampleTime', '0.5', ...
                   'ExecuteAtInitialization', 'on');
         set_param('sf_rt', 'SaveFormat', 'Array', 'FixedStep', '0.5', 'StopTime', '1');",
    );
    edit_chart(&mut e, "sf_rt", "C", |c| {
        c.decomposition = Decomposition::ExclusiveOr;
        c.add_data(make_data("u", DataScope::Input, "")).unwrap();
        c.add_data(make_data("y", DataScope::Output, "12.5"))
            .unwrap();
        c.add_data(make_data("cnt", DataScope::Local, "3")).unwrap();
        c.add_data(make_data("K", DataScope::Parameter, ""))
            .unwrap();
        c.add_data(make_data("C0", DataScope::Constant, "2.5"))
            .unwrap();
        c.add_event(SfEvent {
            id: 0,
            parent_id: None,
            name: "tick_ev".into(),
            scope: EventScope::Local,
            trigger: EventTrigger::Rising,
            port: None,
        })
        .unwrap();
        let s_on = c
            .add_state(SfState {
                id: 0,
                parent_id: None,
                name: "On".into(),
                label_string: "On\nen: y = u + K + C0;\ndu: cnt = cnt + 1;".into(),
                decomposition: Decomposition::ExclusiveOr,
                execution_order: 1,
                position: [20., 30., 160., 90.],
            })
            .unwrap();
        c.add_transition(SfTransition {
            id: 0,
            parent_id: None,
            source: None,
            destination: Some(s_on),
            label_string: "/cnt = 0;".into(),
            execution_order: 1,
            source_o_clock: 0.,
            destination_o_clock: 9.,
            mid_point: [10., 60.],
            label_position: [5., 45., 40., 16.],
        })
        .unwrap();
        c.add_transition(SfTransition {
            id: 0,
            parent_id: None,
            source: Some(s_on),
            destination: Some(s_on),
            label_string: "tick_ev[u > 0]{cnt = cnt + 1;}".into(),
            execution_order: 1,
            source_o_clock: 3.,
            destination_o_clock: 9.,
            mid_point: [195., 75.],
            label_position: [185., 55., 80., 16.],
        })
        .unwrap();
    });
    run(
        &mut e,
        "add_line('sf_rt', 'InVal/1', 'C/1');
         add_line('sf_rt', 'C/1', 'Out1/1');
         mw = get_param('sf_rt', 'ModelWorkspace');
         assignin(mw, 'K', 7);",
    );
    let before = chart_clone(&mut e, "sf_rt", "C");
    run(
        &mut e,
        &format!(
            "out_before = sim('sf_rt');
             save_system('sf_rt', '{path_s}');
             bdclose('sf_rt');
             load_system('{path_s}');
             out_after = sim('sf_rt');"
        ),
    );
    let after = chart_clone(&mut e, "sf_rt", "C");
    assert_eq!(before, after);
    holds(
        &mut e,
        "strcmp(get_param('sf_rt/C', 'ChartUpdate'), 'Discrete')",
    );
    holds(&mut e, "strcmp(get_param('sf_rt/C', 'SampleTime'), '0.5')");
    holds(
        &mut e,
        "strcmp(get_param('sf_rt/C', 'ExecuteAtInitialization'), 'on')",
    );
    holds(
        &mut e,
        "isequal(get_param('sf_rt/C', 'Ports'), [1 1 0 0 0 0 0 0 0])",
    );
    holds(&mut e, "isequal(out_before.yout, out_after.yout)");
    // On entry sets y = u + K + C0 = 4 + 7 + 2.5 = 13.5.
    holds(&mut e, "isequal(out_after.yout', [13.5 13.5 13.5])");

    // Junctions also round-trip cleanly through .mrsim persistence.
    let jpath = dir.path().join("sf_rt_junc.mrsim");
    let jpath_s = jpath.to_string_lossy().replace('\\', "/");
    run(
        &mut e,
        "new_system('sf_rt_junc'); add_block('sflib/Chart', 'sf_rt_junc/C');",
    );
    edit_chart(&mut e, "sf_rt_junc", "C", |c| {
        let s = c
            .add_state(SfState {
                id: 0,
                parent_id: None,
                name: "S".into(),
                label_string: "S".into(),
                decomposition: Decomposition::ExclusiveOr,
                execution_order: 1,
                position: [20., 30., 100., 60.],
            })
            .unwrap();
        let j1 = c
            .add_junction(SfJunction {
                id: 0,
                parent_id: None,
                kind: JunctionType::Connective,
                position: [210., 75., 7.],
            })
            .unwrap();
        c.add_transition(SfTransition {
            id: 0,
            parent_id: None,
            source: Some(s),
            destination: Some(j1),
            label_string: "[1]".into(),
            execution_order: 1,
            source_o_clock: 3.,
            destination_o_clock: 9.,
            mid_point: [160., 75.],
            label_position: [150., 55., 40., 16.],
        })
        .unwrap();
    });
    let j_before = chart_clone(&mut e, "sf_rt_junc", "C");
    run(
        &mut e,
        &format!(
            "save_system('sf_rt_junc', '{jpath_s}');
             bdclose('sf_rt_junc');
             load_system('{jpath_s}');"
        ),
    );
    let j_after = chart_clone(&mut e, "sf_rt_junc", "C");
    assert_eq!(j_before, j_after);
}

// 8. sim of a no-states Chart model: inputs pass nowhere, outputs equal analytic initial values.
#[test]
fn blocksim_s5a_sim_no_states_chart_outputs_initial_values() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_nostate');
         add_block('simulink/Sources/Sine Wave', 'm_nostate/Sin');
         add_block('simulink/Sources/Constant', 'm_nostate/CIn', 'Value', '99');
         add_block('sflib/Chart', 'm_nostate/Chart');
         add_block('simulink/Sinks/Out1', 'm_nostate/Out1');
         add_block('simulink/Sinks/Out1', 'm_nostate/Out2');
         add_block('simulink/Sinks/Out1', 'm_nostate/Out3');",
    );
    edit_chart(&mut e, "m_nostate", "Chart", |c| {
        c.add_data(make_data("u1", DataScope::Input, "")).unwrap();
        c.add_data(make_data("u2", DataScope::Input, "")).unwrap();
        c.add_data(make_data("y_scalar", DataScope::Output, "7.5"))
            .unwrap();
        c.add_data(make_data("y_vec", DataScope::Output, "[10; 20; 30]"))
            .unwrap();
        let mut y_bool = make_data("y_flag", DataScope::Output, "1");
        y_bool.data_type = "boolean".to_string();
        c.add_data(y_bool).unwrap();
        c.add_data(make_data("loc", DataScope::Local, "42"))
            .unwrap();
        c.add_data(make_data("P", DataScope::Parameter, ""))
            .unwrap();
        c.add_data(make_data("K", DataScope::Constant, "3.14"))
            .unwrap();
    });
    run(
        &mut e,
        "P = 5;
         add_line('m_nostate', 'Sin/1', 'Chart/1');
         add_line('m_nostate', 'CIn/1', 'Chart/2');
         add_line('m_nostate', 'Chart/1', 'Out1/1');
         add_line('m_nostate', 'Chart/2', 'Out2/1');
         add_line('m_nostate', 'Chart/3', 'Out3/1');
         set_param('m_nostate', 'FixedStep', '0.5', 'StopTime', '2', 'SaveFormat', 'Dataset');
         out = sim('m_nostate');",
    );
    // Analytic: 5 samples at t = 0, 0.5, 1.0, 1.5, 2.0; outputs stay at initial values.
    holds(&mut e, "isequal(out.tout', [0 0.5 1 1.5 2])");
    holds(
        &mut e,
        "isequal(out.yout{1}.Values.Data', [7.5 7.5 7.5 7.5 7.5])",
    );
    holds(
        &mut e,
        "isequal(out.yout{2}.Values.Data, repmat([10 20 30], 5, 1))",
    );
    holds(&mut e, "isequal(out.yout{3}.Values.Data', [1 1 1 1 1])");

    // Typed boolean Output in Array SaveFormat produces a logical array.
    run(
        &mut e,
        "bdclose('all'); new_system('m_bool');
         add_block('sflib/Chart', 'm_bool/Chart');
         add_block('simulink/Sinks/Out1', 'm_bool/Out1');",
    );
    edit_chart(&mut e, "m_bool", "Chart", |c| {
        let mut y_bool = make_data("y_flag", DataScope::Output, "1");
        y_bool.data_type = "boolean".to_string();
        c.add_data(y_bool).unwrap();
    });
    run(
        &mut e,
        "add_line('m_bool', 'Chart/1', 'Out1/1');
         set_param('m_bool', 'FixedStep', '0.5', 'StopTime', '1', 'SaveFormat', 'Array');
         out_bool = sim('m_bool');",
    );
    holds(
        &mut e,
        "islogical(out_bool.yout) && isequal(double(out_bool.yout'), [1 1 1])",
    );
}

// 9. ChartEngine API: set/get chart data, run pre-parsed actions, evaluate guards across steps.
#[test]
fn blocksim_s5a_chart_engine_api_data_actions_and_guards() {
    let mut eng = s5_chart::ChartEngine::new();
    eng.set_scalar("x", 0.0).unwrap();
    eng.set_scalar("limit", 5.0).unwrap();
    eng.set_signal("vec", Dims::Vector(3), &[1.0, 2.0, 3.0])
        .unwrap();
    eng.set_typed_signal("flag", Dims::SCALAR, DType::Boolean, &[1.0])
        .unwrap();
    assert!(matches!(eng.get_data("flag"), Some(Array::Logical(_))));

    let st = parse_state_label("Step\ndu: x = x + sum(vec);").unwrap();
    let du: Vec<Statement> = st.during_stmts().cloned().collect();
    let tr = parse_transition_label("[x >= limit && flag]{hit = x;}/done = hit * 2;").unwrap();
    let guard = tr.condition.as_ref().unwrap();

    // Before step: x = 0 < 5 -> guard false.
    assert!(!eng.eval_guard(guard).unwrap());

    // After 1 step: x = 0 + (1 + 2 + 3) = 6 >= 5 -> guard true!
    eng.run_action(&du).unwrap();
    assert_eq!(eng.get_scalar("x").unwrap(), 6.0);
    assert!(eng.eval_guard(guard).unwrap());

    // Condition action then transition action -> hit = 6, done = 12.
    eng.run_action(&tr.condition_action).unwrap();
    eng.run_action(&tr.transition_action).unwrap();
    assert_eq!(eng.get_scalar("hit").unwrap(), 6.0);
    assert_eq!(eng.get_scalar("done").unwrap(), 12.0);
}
