//! Block simulation stage 5 piece `s5c`: Stateflow chart runtime for
//! single-level and nested-by-parent exclusive (OR) charts, default transitions
//! (plain & guarded with fallback), transitions `E[C]{c}/t` with `ExecutionOrder`
//! priority, state actions (`en`/`du`/`ex`, long names, combined `en,du:`),
//! Discrete vs Inherited chart update, held outputs, reset across `sim` runs,
//! compile-time rejection of unsupported stage-5 features, and the `Live`
//! active-state highlight hook.
//!
//! Behaviour follows public Stateflow documentation pages only (never MATLAB
//! or MathWorks source). All expected values are exact analytic step sequences.
use matrust::BlocksimExt;
use matrust::blocksim::compile::compile;
use matrust::blocksim::live::Live;
use matrust::blocksim::solve::{Probes, run_live};
use matrust::blocksim::stateflow::model::{
    ChartModel, ChartUpdate, DataScope, DataUpdateMethod, Decomposition, EventScope, EventTrigger,
    JunctionType, SfData, SfEmFunction, SfEvent, SfFunction, SfId, SfJunction, SfState,
    SfTransition,
};
use matrust::{Array, Engine, Matrix};
use std::sync::Arc;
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

fn make_state(parent_id: Option<SfId>, name: &str, label: &str) -> SfState {
    SfState {
        id: 0,
        parent_id,
        name: name.to_string(),
        label_string: label.to_string(),
        decomposition: Decomposition::ExclusiveOr,
        execution_order: 0,
        position: [20., 20., 140., 80.],
    }
}

fn make_tr(
    parent_id: Option<SfId>,
    source: Option<SfId>,
    destination: SfId,
    label: &str,
    execution_order: u32,
) -> SfTransition {
    SfTransition {
        id: 0,
        parent_id,
        source,
        destination: Some(destination),
        label_string: label.to_string(),
        execution_order,
        source_o_clock: 0.,
        destination_o_clock: 0.,
        mid_point: [0., 0.],
        label_position: [0., 0., 0., 0.],
    }
}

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

// 1. Default transitions: plain unconditional default and guarded defaults with fallback.
#[test]
fn blocksim_s5c_default_transition_plain_and_guarded_fallback() {
    // Plain default transition with /t action before destination en:.
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_plain');
         add_block('sflib/Chart', 'm_plain/C');
         add_block('simulink/Sinks/Out1', 'm_plain/Out1');",
    );
    edit_chart(&mut e, "m_plain", "C", |c| {
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        c.add_data(make_data("base", DataScope::Local, "0"))
            .unwrap();
        let init = c
            .add_state(make_state(None, "Init", "Init\nen: y = base + 5;"))
            .unwrap();
        c.add_transition(make_tr(
            None,
            None,
            init,
            "{base = 10;}/base = base * 2;",
            1,
        ))
        .unwrap();
    });
    run(
        &mut e,
        "add_line('m_plain', 'C/1', 'Out1/1');
         set_param('m_plain', 'SaveFormat', 'Array', 'FixedStep', '1', 'StopTime', '1');
         out = sim('m_plain');",
    );
    // {base = 10;} -> /base = 20; -> en: y = 25.
    holds(&mut e, "isequal(out.yout', [25 25])");

    // Guarded default transitions ordered by ExecutionOrder, with unconditional fallback last
    // (even when the unconditional fallback is added first with ExecutionOrder = 1).
    run(
        &mut e,
        "bdclose('all'); new_system('m_guard');
         add_block('simulink/Sources/Constant', 'm_guard/In', 'Value', '15');
         add_block('sflib/Chart', 'm_guard/C');
         add_block('simulink/Sinks/Out1', 'm_guard/Out1');",
    );
    edit_chart(&mut e, "m_guard", "C", |c| {
        c.add_data(make_data("u", DataScope::Input, "")).unwrap();
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        let hi = c
            .add_state(make_state(None, "High", "High\nen: y = 100;"))
            .unwrap();
        let mid = c
            .add_state(make_state(None, "Mid", "Mid\nen: y = 50;"))
            .unwrap();
        let lo = c
            .add_state(make_state(None, "Low", "Low\nen: y = -1;"))
            .unwrap();
        // Unconditional fallback added first with ExecutionOrder 1 must still be evaluated last.
        c.add_transition(make_tr(None, None, lo, "", 1)).unwrap();
        c.add_transition(make_tr(None, None, mid, "[u >= 0]", 2))
            .unwrap();
        c.add_transition(make_tr(None, None, hi, "[u >= 10]", 1))
            .unwrap();
    });
    run(
        &mut e,
        "add_line('m_guard', 'In/1', 'C/1');
         add_line('m_guard', 'C/1', 'Out1/1');
         set_param('m_guard', 'SaveFormat', 'Array', 'FixedStep', '1', 'StopTime', '1');
         out_hi = sim('m_guard');
         set_param('m_guard/In', 'Value', '5');
         out_mid = sim('m_guard');
         set_param('m_guard/In', 'Value', '-3');
         out_lo = sim('m_guard');",
    );
    holds(&mut e, "isequal(out_hi.yout', [100 100])");
    holds(&mut e, "isequal(out_mid.yout', [50 50])");
    holds(&mut e, "isequal(out_lo.yout', [-1 -1])");
}

// 2. en/du/ex order trace, long names (entry/during/exit), and combined `en, du:` header.
#[test]
fn blocksim_s5c_en_du_ex_order_and_long_and_combined_sections() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_trace');
         add_block('sflib/Chart', 'm_trace/C');
         add_block('simulink/Sinks/Out1', 'm_trace/Out1');",
    );
    edit_chart(&mut e, "m_trace", "C", |c| {
        c.add_data(make_data("k", DataScope::Local, "0")).unwrap();
        c.add_data(make_data("step_n", DataScope::Local, "0"))
            .unwrap();
        let mut tr_loc = make_data("tr", DataScope::Local, "zeros(1, 10)");
        tr_loc.size = "10".into();
        c.add_data(tr_loc).unwrap();
        let mut y = make_data("y", DataScope::Output, "zeros(1, 10)");
        y.size = "10".into();
        c.add_data(y).unwrap();

        let a = c
            .add_state(make_state(
                None,
                "A",
                "A\n\
                 entry: k = k + 1; tr(k) = 11;\n\
                 during: step_n = step_n + 1; k = k + 1; tr(k) = 21;\n\
                 en, du: k = k + 1; tr(k) = 12; y = tr;\n\
                 exit: k = k + 1; tr(k) = 31; y = tr;",
            ))
            .unwrap();
        let b = c
            .add_state(make_state(
                None,
                "B",
                "B\n\
                 en: k = k + 1; tr(k) = 41; y = tr;\n\
                 du: step_n = step_n + 1; k = k + 1; tr(k) = 42; y = tr;\n\
                 ex: k = k + 1; tr(k) = 43; y = tr;",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(a), b, "[step_n >= 1]", 1))
            .unwrap();
        c.add_transition(make_tr(None, Some(b), a, "[step_n >= 2]", 1))
            .unwrap();
    });
    run(
        &mut e,
        "add_line('m_trace', 'C/1', 'Out1/1');
         set_param('m_trace', 'SaveFormat', 'Array', 'FixedStep', '1', 'StopTime', '4');
         out = sim('m_trace');",
    );
    // Analytic step sequence:
    // t=0: enter A -> entry(11), en,du(12)
    // t=1: stay A  -> during(21, step_n=1), en,du(12)
    // t=2: A->B    -> A.exit(31), B.en(41)
    // t=3: stay B  -> B.du(42, step_n=2)
    // t=4: B->A    -> B.ex(43), A.entry(11), A.en,du(12)
    holds(
        &mut e,
        "isequal(out.yout(end, :), [11 12 21 12 31 41 42 43 11 12])",
    );
}

// 3. Exact transition timing: [C] -> {c} -> ex: -> /t -> en:.
#[test]
fn blocksim_s5c_condition_action_before_exit_before_transition_before_entry() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_order');
         add_block('sflib/Chart', 'm_order/C');
         add_block('simulink/Sinks/Out1', 'm_order/Out1');
         add_block('simulink/Sinks/Out1', 'm_order/Out2');",
    );
    edit_chart(&mut e, "m_order", "C", |c| {
        c.add_data(make_data("k", DataScope::Local, "0")).unwrap();
        c.add_data(make_data("v", DataScope::Local, "1")).unwrap();
        let mut tr_loc = make_data("tr", DataScope::Local, "zeros(1, 5)");
        tr_loc.size = "5".into();
        c.add_data(tr_loc).unwrap();
        let mut y_trace = make_data("y_trace", DataScope::Output, "zeros(1, 5)");
        y_trace.size = "5".into();
        c.add_data(y_trace).unwrap();
        c.add_data(make_data("y_val", DataScope::Output, "0"))
            .unwrap();

        let a = c
            .add_state(make_state(
                None,
                "A",
                "A\nen: k = k + 1; tr(k) = 1; y_trace = tr;\nex: k = k + 1; tr(k) = 3; v = v * 2;",
            ))
            .unwrap();
        let b = c
            .add_state(make_state(
                None,
                "B",
                "B\nen: k = k + 1; tr(k) = 5; y_trace = tr; y_val = v;",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        c.add_transition(make_tr(
            None,
            Some(a),
            b,
            "[v == 1]{k = k + 1; tr(k) = 2; v = v + 10;}/k = k + 1; tr(k) = 4; v = v + 3;",
            1,
        ))
        .unwrap();
    });
    run(
        &mut e,
        "add_line('m_order', 'C/1', 'Out1/1');
         add_line('m_order', 'C/2', 'Out2/1');
         set_param('m_order', 'SaveFormat', 'Dataset', 'FixedStep', '1', 'StopTime', '1');
         out = sim('m_order');",
    );
    // t=0: A.en (1).
    // t=1: {c}: (2, v=1+10=11) -> A.ex: (3, v=11*2=22) -> /t: (4, v=22+3=25) -> B.en: (5, y_val=25).
    holds(
        &mut e,
        "isequal(out.yout{1}.Values.Data(end, :), [1 2 3 4 5])",
    );
    holds(&mut e, "isequal(out.yout{2}.Values.Data', [0 25])");
}

// 4. ExecutionOrder priority chooses between two simultaneously true guards.
#[test]
fn blocksim_s5c_execution_order_priority_between_two_true_guards() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_prio');
         add_block('simulink/Sources/Constant', 'm_prio/In', 'Value', '5');
         add_block('sflib/Chart', 'm_prio/C');
         add_block('simulink/Sinks/Out1', 'm_prio/Out1');",
    );
    let mut tr_hi = 0u32;
    let mut tr_lo = 0u32;
    edit_chart(&mut e, "m_prio", "C", |c| {
        c.add_data(make_data("u", DataScope::Input, "")).unwrap();
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        let s0 = c
            .add_state(make_state(None, "S0", "S0\nen: y = 0;"))
            .unwrap();
        let hi = c
            .add_state(make_state(None, "High", "High\nen: y = 10;"))
            .unwrap();
        let lo = c
            .add_state(make_state(None, "Low", "Low\nen: y = 20;"))
            .unwrap();
        c.add_transition(make_tr(None, None, s0, "", 1)).unwrap();
        // Insert Low first with ExecutionOrder 2, High second with ExecutionOrder 1.
        tr_lo = c
            .add_transition(make_tr(None, Some(s0), lo, "[u > -10]", 2))
            .unwrap();
        tr_hi = c
            .add_transition(make_tr(None, Some(s0), hi, "[u > 0]", 1))
            .unwrap();
    });
    run(
        &mut e,
        "add_line('m_prio', 'In/1', 'C/1');
         add_line('m_prio', 'C/1', 'Out1/1');
         set_param('m_prio', 'SaveFormat', 'Array', 'FixedStep', '1', 'StopTime', '1');
         out1 = sim('m_prio');",
    );
    holds(&mut e, "isequal(out1.yout', [0 10])");

    // Flip ExecutionOrder so Low is 1 and High is 2.
    edit_chart(&mut e, "m_prio", "C", |c| {
        for tr in &mut c.transitions {
            if tr.id == tr_lo {
                tr.execution_order = 1;
            } else if tr.id == tr_hi {
                tr.execution_order = 2;
            }
        }
    });
    run(&mut e, "out2 = sim('m_prio');");
    holds(&mut e, "isequal(out2.yout', [0 20])");
}

// 5. Self-transition exits and re-enters the state with {c} -> ex: -> /t -> en:.
#[test]
fn blocksim_s5c_self_transition_exits_and_reenters() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_self');
         add_block('simulink/Sources/Step', 'm_self/Trig', 'Time', '2', 'Before', '0', 'After', '1');
         add_block('sflib/Chart', 'm_self/C');
         add_block('simulink/Sinks/Out1', 'm_self/Out1');",
    );
    edit_chart(&mut e, "m_self", "C", |c| {
        c.add_data(make_data("u", DataScope::Input, "")).unwrap();
        c.add_data(make_data("k", DataScope::Local, "0")).unwrap();
        let mut tr_loc = make_data("tr", DataScope::Local, "zeros(1, 10)");
        tr_loc.size = "10".into();
        c.add_data(tr_loc).unwrap();
        let mut y = make_data("y", DataScope::Output, "zeros(1, 10)");
        y.size = "10".into();
        c.add_data(y).unwrap();

        let s = c
            .add_state(make_state(
                None,
                "Loop",
                "Loop\n\
                 en: k = k + 1; tr(k) = 1; y = tr;\n\
                 du: k = k + 1; tr(k) = 2; y = tr;\n\
                 ex: k = k + 1; tr(k) = 3;",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, s, "", 1)).unwrap();
        c.add_transition(make_tr(
            None,
            Some(s),
            s,
            "[u > 0]{k = k + 1; tr(k) = 4;}/k = k + 1; tr(k) = 5;",
            1,
        ))
        .unwrap();
    });
    run(
        &mut e,
        "add_line('m_self', 'Trig/1', 'C/1');
         add_line('m_self', 'C/1', 'Out1/1');
         set_param('m_self', 'SaveFormat', 'Array', 'FixedStep', '1', 'StopTime', '3');
         out = sim('m_self');",
    );
    // t=0: enter Loop -> [1]
    // t=1 (u=0): du -> [1, 2]
    // t=2 (u=1): self-transition -> {c}(4), ex(3), /t(5), en(1)
    // t=3 (u=1): self-transition -> {c}(4), ex(3), /t(5), en(1)
    holds(&mut e, "isequal(out.yout(end, :), [1 2 4 3 5 1 4 3 5 1])");
}

// 6. Nested OR hierarchy: parent en: before child en:, parent du: before child step,
//    substate transition without parent exit, and outer transition exiting child ex: before parent ex:.
#[test]
fn blocksim_s5c_nested_or_default_entry_during_and_innermost_exit() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_nest');
         add_block('sflib/Chart', 'm_nest/C');
         add_block('simulink/Sinks/Out1', 'm_nest/Out1');",
    );
    edit_chart(&mut e, "m_nest", "C", |c| {
        c.add_data(make_data("k", DataScope::Local, "0")).unwrap();
        c.add_data(make_data("step_n", DataScope::Local, "0"))
            .unwrap();
        let mut tr_loc = make_data("tr", DataScope::Local, "zeros(1, 12)");
        tr_loc.size = "12".into();
        c.add_data(tr_loc).unwrap();
        let mut y = make_data("y", DataScope::Output, "zeros(1, 12)");
        y.size = "12".into();
        c.add_data(y).unwrap();

        let parent = c
            .add_state(make_state(
                None,
                "Parent",
                "Parent\n\
                 en: k = k + 1; tr(k) = 10;\n\
                 du: step_n = step_n + 1; k = k + 1; tr(k) = 20;\n\
                 ex: k = k + 1; tr(k) = 30;",
            ))
            .unwrap();
        let c1 = c
            .add_state(make_state(
                Some(parent),
                "Child1",
                "Child1\n\
                 en: k = k + 1; tr(k) = 11; y = tr;\n\
                 du: k = k + 1; tr(k) = 21; y = tr;\n\
                 ex: k = k + 1; tr(k) = 31;",
            ))
            .unwrap();
        let c2 = c
            .add_state(make_state(
                Some(parent),
                "Child2",
                "Child2\n\
                 en: k = k + 1; tr(k) = 12; y = tr;\n\
                 du: k = k + 1; tr(k) = 22; y = tr;\n\
                 ex: k = k + 1; tr(k) = 32;",
            ))
            .unwrap();
        let done = c
            .add_state(make_state(
                None,
                "Done",
                "Done\nen: k = k + 1; tr(k) = 40; y = tr;",
            ))
            .unwrap();

        c.add_transition(make_tr(None, None, parent, "", 1))
            .unwrap();
        c.add_transition(make_tr(Some(parent), None, c1, "", 1))
            .unwrap();
        // Child1 -> Child2 fires on step 2 (after Parent.du increments step_n to 2).
        c.add_transition(make_tr(Some(parent), Some(c1), c2, "[step_n >= 2]", 1))
            .unwrap();
        // Parent -> Done fires on step 4 (when step_n == 3 from step 3, checked before Parent.du).
        c.add_transition(make_tr(None, Some(parent), done, "[step_n >= 3]", 1))
            .unwrap();
    });
    run(
        &mut e,
        "add_line('m_nest', 'C/1', 'Out1/1');
         set_param('m_nest', 'SaveFormat', 'Array', 'FixedStep', '1', 'StopTime', '4');
         out = sim('m_nest');",
    );
    // t=0: Parent.en(10) -> Child1.en(11)
    // t=1: Parent.du(20, step_n=1) -> Child1.du(21)
    // t=2: Parent.du(20, step_n=2) -> Child1->Child2: Child1.ex(31) -> Child2.en(12)
    // t=3: Parent.du(20, step_n=3) -> Child2.du(22)
    // t=4: Parent->Done ([step_n>=3]): Child2.ex(32) -> Parent.ex(30) -> Done.en(40)
    holds(
        &mut e,
        "isequal(out.yout(end, :), [10 11 20 21 20 31 12 20 22 32 30 40])",
    );
}

// 7. Guard on input data driven by Constant and Step sources.
#[test]
fn blocksim_s5c_guard_on_constant_and_step_source_inputs() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_in');
         add_block('simulink/Sources/Step', 'm_in/Step', 'Time', '1', 'Before', '0', 'After', '5');
         add_block('simulink/Sources/Constant', 'm_in/Thresh', 'Value', '3');
         add_block('sflib/Chart', 'm_in/C');
         add_block('simulink/Sinks/Out1', 'm_in/Out1');",
    );
    edit_chart(&mut e, "m_in", "C", |c| {
        c.add_data(make_data("u", DataScope::Input, "")).unwrap();
        c.add_data(make_data("thresh", DataScope::Input, ""))
            .unwrap();
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        let off = c
            .add_state(make_state(None, "Off", "Off\nen: y = 0;"))
            .unwrap();
        let on = c
            .add_state(make_state(None, "On", "On\nen: y = u;\ndu: y = y + 1;"))
            .unwrap();
        c.add_transition(make_tr(None, None, off, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(off), on, "[u > thresh]", 1))
            .unwrap();
    });
    run(
        &mut e,
        "add_line('m_in', 'Step/1', 'C/1');
         add_line('m_in', 'Thresh/1', 'C/2');
         add_line('m_in', 'C/1', 'Out1/1');
         set_param('m_in', 'SaveFormat', 'Array', 'FixedStep', '0.5', 'StopTime', '2');
         out = sim('m_in');",
    );
    // t = [0, 0.5, 1.0, 1.5, 2.0] -> Off(0), Off(0), On.en(5), On.du(6), On.du(7).
    holds(&mut e, "isequal(out.tout', [0 0.5 1 1.5 2])");
    holds(&mut e, "isequal(out.yout', [0 0 5 6 7])");
}

// 8. Discrete SampleTime vs Inherited (-1) rate resolution.
#[test]
fn blocksim_s5c_discrete_sample_time_vs_inherited() {
    let build_counter = |c: &mut ChartModel, with_input: bool| {
        if with_input {
            c.add_data(make_data("u", DataScope::Input, "")).unwrap();
        }
        c.add_data(make_data("cnt", DataScope::Local, "0")).unwrap();
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        let s = c
            .add_state(make_state(
                None,
                "Count",
                "Count\nen: cnt = 1; y = cnt;\ndu: cnt = cnt + 1; y = cnt;",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, s, "", 1)).unwrap();
    };

    let mut e = Engine::default();
    // A: Discrete SampleTime = 0.5 on FixedStep = 0.25 -> hits at t = 0, 0.5, 1.0.
    run(
        &mut e,
        "bdclose('all'); new_system('m_disc');
         add_block('sflib/Chart', 'm_disc/C');
         add_block('simulink/Sinks/Out1', 'm_disc/Out1');
         set_param('m_disc/C', 'ChartUpdate', 'Discrete', 'SampleTime', '0.5');",
    );
    edit_chart(&mut e, "m_disc", "C", |c| build_counter(c, false));
    run(
        &mut e,
        "add_line('m_disc', 'C/1', 'Out1/1');
         set_param('m_disc', 'SaveFormat', 'Array', 'FixedStep', '0.25', 'StopTime', '1');
         out_disc = sim('m_disc');",
    );
    holds(&mut e, "isequal(out_disc.yout', [1 1 2 2 3])");

    // B: Inherited (-1) driven by Constant -> runs at every major step of FixedStep = 0.25.
    run(
        &mut e,
        "new_system('m_inh_base');
         add_block('simulink/Sources/Constant', 'm_inh_base/K', 'Value', '1');
         add_block('sflib/Chart', 'm_inh_base/C');
         add_block('simulink/Sinks/Out1', 'm_inh_base/Out1');",
    );
    edit_chart(&mut e, "m_inh_base", "C", |c| build_counter(c, true));
    run(
        &mut e,
        "add_line('m_inh_base', 'K/1', 'C/1');
         add_line('m_inh_base', 'C/1', 'Out1/1');
         set_param('m_inh_base', 'SaveFormat', 'Array', 'FixedStep', '0.25', 'StopTime', '1');
         out_inh_base = sim('m_inh_base');",
    );
    holds(&mut e, "isequal(out_inh_base.yout', [1 2 3 4 5])");

    // C: Inherited (-1) driven by Zero-Order Hold (SampleTime = 0.5) -> inherits 0.5.
    run(
        &mut e,
        "new_system('m_inh_zoh');
         add_block('simulink/Sources/Constant', 'm_inh_zoh/K', 'Value', '1');
         add_block('simulink/Discrete/Zero-Order Hold', 'm_inh_zoh/Z', 'SampleTime', '0.5');
         add_block('sflib/Chart', 'm_inh_zoh/C');
         add_block('simulink/Sinks/Out1', 'm_inh_zoh/Out1');",
    );
    edit_chart(&mut e, "m_inh_zoh", "C", |c| build_counter(c, true));
    run(
        &mut e,
        "add_line('m_inh_zoh', 'K/1', 'Z/1');
         add_line('m_inh_zoh', 'Z/1', 'C/1');
         add_line('m_inh_zoh', 'C/1', 'Out1/1');
         set_param('m_inh_zoh', 'SaveFormat', 'Array', 'FixedStep', '0.25', 'StopTime', '1');
         out_inh_zoh = sim('m_inh_zoh');",
    );
    holds(&mut e, "isequal(out_inh_zoh.yout', [1 1 2 2 3])");
}

// 9. Outputs held between discrete hits, nonzero offset, and ExecuteAtInitialization.
#[test]
fn blocksim_s5c_outputs_held_between_hits_and_execute_at_init() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_hold');
         add_block('sflib/Chart', 'm_hold/C');
         add_block('simulink/Sinks/Out1', 'm_hold/Out1');
         set_param('m_hold/C', 'ChartUpdate', 'Discrete', 'SampleTime', '[0.5 0.2]', ...
                   'ExecuteAtInitialization', 'off');",
    );
    edit_chart(&mut e, "m_hold", "C", |c| {
        c.add_data(make_data("n", DataScope::Local, "0")).unwrap();
        c.add_data(make_data("y", DataScope::Output, "-1")).unwrap();
        let s = c
            .add_state(make_state(
                None,
                "Run",
                "Run\nen: n = 1; y = 10;\ndu: n = n + 1; y = 10 * n;",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, s, "", 1)).unwrap();
    });
    run(
        &mut e,
        "add_line('m_hold', 'C/1', 'Out1/1');
         set_param('m_hold', 'SaveFormat', 'Array', 'FixedStep', '0.1', 'StopTime', '1');
         out_off = sim('m_hold');",
    );
    // t = 0.0, 0.1: initial -1; t = 0.2..0.6: en -> 10; t = 0.7..1.0: du -> 20.
    holds(
        &mut e,
        "isequal(out_off.yout', [-1 -1 10 10 10 10 10 20 20 20 20])",
    );

    // With ExecuteAtInitialization = 'on': enters at t=0 -> 10, then du at t=0.2 -> 20, t=0.7 -> 30.
    run(
        &mut e,
        "set_param('m_hold/C', 'ExecuteAtInitialization', 'on');
         out_on = sim('m_hold');",
    );
    holds(
        &mut e,
        "isequal(out_on.yout', [10 10 20 20 20 20 20 30 30 30 30])",
    );
}

// 10. Active states and local variables reset cleanly between two sim runs.
#[test]
fn blocksim_s5c_state_and_locals_reset_between_two_sims() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_reset');
         add_block('sflib/Chart', 'm_reset/C');
         add_block('simulink/Sinks/Out1', 'm_reset/Out1');",
    );
    edit_chart(&mut e, "m_reset", "C", |c| {
        c.add_data(make_data("acc", DataScope::Local, "5")).unwrap();
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        let a = c
            .add_state(make_state(
                None,
                "A",
                "A\nen: y = acc;\ndu: acc = acc + 1; y = acc;",
            ))
            .unwrap();
        let b = c
            .add_state(make_state(
                None,
                "B",
                "B\nen: acc = acc + 10; y = acc;\ndu: acc = acc + 1; y = acc;",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(a), b, "[acc >= 6]", 1))
            .unwrap();
    });
    run(
        &mut e,
        "add_line('m_reset', 'C/1', 'Out1/1');
         set_param('m_reset', 'SaveFormat', 'Array', 'FixedStep', '1', 'StopTime', '4');
         out1 = sim('m_reset');
         out2 = sim('m_reset');",
    );
    // t=0: A.en(5), t=1: A.du(6), t=2: A->B B.en(16), t=3: B.du(17), t=4: B.du(18).
    holds(&mut e, "isequal(out1.yout', [5 6 16 17 18])");
    holds(&mut e, "isequal(out2.yout', [5 6 16 17 18])");
}

// 11. Event-triggered transitions only fire when their event is active (`tick` fires on implicit step).
#[test]
fn blocksim_s5c_event_triggered_transition_requires_active_event() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_ev');
         add_block('sflib/Chart', 'm_ev/C');
         add_block('simulink/Sinks/Out1', 'm_ev/Out1');",
    );
    edit_chart(&mut e, "m_ev", "C", |c| {
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        c.add_event(SfEvent {
            id: 0,
            parent_id: None,
            name: "ev_go".into(),
            scope: EventScope::Local,
            trigger: EventTrigger::Rising,
            port: None,
        })
        .unwrap();
        let wait = c
            .add_state(make_state(None, "Wait", "Wait\nen: y = 1;\ndu: y = y + 1;"))
            .unwrap();
        let never = c
            .add_state(make_state(None, "Never", "Never\nen: y = 999;"))
            .unwrap();
        let done = c
            .add_state(make_state(None, "Done", "Done\nen: y = 100;"))
            .unwrap();
        c.add_transition(make_tr(None, None, wait, "", 1)).unwrap();
        // Higher-priority transition gated on inactive event `ev_go` must NOT fire.
        c.add_transition(make_tr(None, Some(wait), never, "ev_go[1]", 1))
            .unwrap();
        // Implicit `tick` transition fires once y >= 3.
        c.add_transition(make_tr(None, Some(wait), done, "tick[y >= 3]", 2))
            .unwrap();
    });
    run(
        &mut e,
        "add_line('m_ev', 'C/1', 'Out1/1');
         set_param('m_ev', 'SaveFormat', 'Array', 'FixedStep', '1', 'StopTime', '3');
         out = sim('m_ev');",
    );
    holds(&mut e, "isequal(out.yout', [1 2 3 100])");
}

// 12. Unsupported later-stage Stateflow features fail cleanly at compile time ("not supported yet").
#[test]
fn blocksim_s5c_unsupported_features_rejected_at_compile_time() {
    let check_rejected = |name: &str,
                          expected_word: &str,
                          setup: Box<dyn FnOnce(&mut ChartModel)>| {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "bdclose('all'); new_system('{name}');
                 add_block('sflib/Chart', '{name}/C');"
            ),
        );
        edit_chart(&mut e, name, "C", setup);
        let msg = error(&mut e, &format!("sim('{name}');"));
        assert!(
            msg.contains("not supported yet") && msg.to_ascii_lowercase().contains(expected_word),
            "case '{name}': expected 'not supported yet' + '{expected_word}', got: {msg}"
        );
    };

    // s5i: Continuous chart update.
    check_rejected(
        "m_cont",
        "continuous",
        Box::new(|c| {
            c.chart_update = ChartUpdate::Continuous;
            c.enable_non_terminal_states = true;
            let a = c.add_state(make_state(None, "A", "A")).unwrap();
            c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        }),
    );
}

// 13. Live active-state hook reports exact state IDs and hierarchical paths during run_live.
#[test]
fn blocksim_s5c_live_hook_tracks_active_state_ids_and_paths() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_live');
         add_block('sflib/Chart', 'm_live/C');
         add_block('simulink/Sinks/Out1', 'm_live/Out1');",
    );
    let mut id_mode_a = 0u32;
    let mut id_sub1 = 0u32;
    let mut id_sub2 = 0u32;
    let mut id_mode_b = 0u32;
    edit_chart(&mut e, "m_live", "C", |c| {
        c.add_data(make_data("step_n", DataScope::Local, "0"))
            .unwrap();
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        id_mode_a = c
            .add_state(make_state(None, "ModeA", "ModeA\ndu: step_n = step_n + 1;"))
            .unwrap();
        id_sub1 = c
            .add_state(make_state(Some(id_mode_a), "Sub1", "Sub1\nen: y = 1;"))
            .unwrap();
        id_sub2 = c
            .add_state(make_state(Some(id_mode_a), "Sub2", "Sub2\nen: y = 2;"))
            .unwrap();
        id_mode_b = c
            .add_state(make_state(None, "ModeB", "ModeB\nen: y = 3;"))
            .unwrap();
        c.add_transition(make_tr(None, None, id_mode_a, "", 1))
            .unwrap();
        c.add_transition(make_tr(Some(id_mode_a), None, id_sub1, "", 1))
            .unwrap();
        c.add_transition(make_tr(
            Some(id_mode_a),
            Some(id_sub1),
            id_sub2,
            "[step_n >= 1]",
            1,
        ))
        .unwrap();
        c.add_transition(make_tr(
            None,
            Some(id_mode_a),
            id_mode_b,
            "[step_n >= 2]",
            1,
        ))
        .unwrap();
    });
    run(
        &mut e,
        "add_line('m_live', 'C/1', 'Out1/1');
         set_param('m_live', 'FixedStep', '1');",
    );

    let diagram = {
        let reg = e.blocksim_registry_mut();
        let m = reg.model_index("m_live").unwrap();
        reg.diagrams[m].clone()
    };
    let cancel = AtomicBool::new(false);
    let live = Arc::new(Live::new(Vec::new(), 64));

    let run_until = |stop: &str| {
        let mut eval = |expr: &str| -> Result<Matrix, String> {
            let mut tmp = Engine::default();
            tmp.execute(&format!("v__ = {expr};"))
                .map_err(|err| err.to_string())?;
            match tmp.array("v__") {
                Some(Array::Numeric(m)) => Ok(m),
                _ => Err("not numeric".into()),
            }
        };
        let overrides = vec![("StopTime".to_string(), stop.to_string())];
        let mut compiled = compile(&diagram, &overrides, &mut eval).unwrap();
        run_live(
            &mut compiled,
            &Probes::default(),
            &cancel,
            1024,
            Some(&live),
        )
        .unwrap();
    };

    // StopTime = 0 -> enters ModeA/Sub1.
    run_until("0");
    assert_eq!(
        live.active_chart_state_ids("m_live/C"),
        vec![id_mode_a, id_sub1]
    );
    assert_eq!(
        live.active_chart_state_paths("m_live/C"),
        vec!["ModeA".to_string(), "ModeA/Sub1".to_string()]
    );

    // StopTime = 1 -> ModeA.du increments step_n=1, Sub1->Sub2 fires -> ModeA/Sub2.
    run_until("1");
    assert_eq!(
        live.active_chart_state_ids("m_live/C"),
        vec![id_mode_a, id_sub2]
    );
    assert_eq!(
        live.active_chart_state_paths("m_live/C"),
        vec!["ModeA".to_string(), "ModeA/Sub2".to_string()]
    );

    // StopTime = 3 -> step 2 increments step_n=2, step 3 transitions ModeA->ModeB.
    run_until("3");
    assert_eq!(live.active_chart_state_ids("m_live/C"), vec![id_mode_b]);
    assert_eq!(
        live.active_chart_state_paths("m_live/C"),
        vec!["ModeB".to_string()]
    );
}

// 14. Variable-step solver with continuous plant: Inherited chart runs only at major steps
//     (never in minor RK45 evaluations), while locals persist and parameters resolve cleanly.
#[test]
fn blocksim_s5c_locals_persist_and_variable_step_holds_in_minor_steps() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m_var');
         add_block('simulink/Sources/Constant', 'm_var/One', 'Value', '1');
         add_block('simulink/Continuous/Integrator', 'm_var/Int');
         add_block('sflib/Chart', 'm_var/C');
         add_block('simulink/Sinks/Out1', 'm_var/Out1');",
    );
    edit_chart(&mut e, "m_var", "C", |c| {
        c.add_data(make_data("u", DataScope::Input, "")).unwrap();
        c.add_data(make_data("K", DataScope::Parameter, ""))
            .unwrap();
        c.add_data(make_data("cnt", DataScope::Local, "0")).unwrap();
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        let low = c
            .add_state(make_state(
                None,
                "Low",
                "Low\nen: cnt = 1; y = K * cnt;\ndu: cnt = cnt + 1; y = K * cnt;",
            ))
            .unwrap();
        let high = c
            .add_state(make_state(
                None,
                "High",
                "High\nen: cnt = cnt + 1; y = K * cnt;\ndu: cnt = cnt + 1; y = K * cnt;",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, low, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(low), high, "[u >= 0.5]", 1))
            .unwrap();
    });
    run(
        &mut e,
        "K = 2;
         add_line('m_var', 'One/1', 'Int/1');
         add_line('m_var', 'Int/1', 'C/1');
         add_line('m_var', 'C/1', 'Out1/1');
         set_param('m_var', 'Solver', 'ode45', 'MaxStep', '0.25', 'StopTime', '1', ...
                   'SaveFormat', 'Array');
         out = sim('m_var');",
    );
    // Every major step increments cnt by exactly 1 (never during minor RK45 derivative evals).
    holds(&mut e, "length(out.tout) >= 5");
    holds(&mut e, "isequal(out.yout', 2 * (1:length(out.tout)))");
}

fn junction(c: &mut ChartModel) -> SfId {
    c.add_junction(SfJunction {
        id: 0,
        parent_id: None,
        kind: JunctionType::Connective,
        position: [0., 0., 5.],
    })
    .unwrap()
}

fn junction_chart(build: impl FnOnce(&mut ChartModel)) -> Engine {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('flow'); add_block('sflib/Chart','flow/C');
        add_block('simulink/Sinks/Out1','flow/Out1');",
    );
    edit_chart(&mut e, "flow", "C", |c| {
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        build(c);
    });
    run(
        &mut e,
        "add_line('flow','C/1','Out1/1');
        set_param('flow','SaveFormat','Array','FixedStep','1','StopTime','2');",
    );
    e
}

#[test]
fn blocksim_s5e_flowchart_loop_and_multiway_dispatch() {
    let mut e = junction_chart(|c| {
        c.add_data(make_data("k", DataScope::Local, "0")).unwrap();
        let j = junction(c);
        let end = junction(c);
        for (src, dst, label, order) in [
            (None, j, "{k=0;}", 1),
            (Some(j), end, "{y=-1;}", 4),
            (Some(j), end, "[y==30]{y=100;}", 3),
            (Some(j), end, "[y==15]{y=15;}", 2),
            (Some(j), j, "[k<5]{k=k+1; y=y+k;}", 1),
        ] {
            c.add_transition(make_tr(None, src, dst, label, order))
                .unwrap();
        }
    });
    run(&mut e, "out=sim('flow');");
    // Each activation adds 1+2+3+4+5, then dispatches on the sum.
    holds(&mut e, "isequal(out.yout', [15 100 -1])");
}

#[test]
fn blocksim_s5e_backtrack_keeps_condition_and_defers_transition_actions() {
    let mut e = junction_chart(|c| {
        let a = c
            .add_state(make_state(None, "A", "A\nex: y=y*10+2;"))
            .unwrap();
        let b = c
            .add_state(make_state(None, "B", "B\nen: y=y*10+5;"))
            .unwrap();
        let j = junction(c);
        let dead = junction(c);
        for (src, dst, label, order) in [
            (None, a, "", 1),
            (Some(a), j, "/y=y*10+3;", 1),
            (Some(j), dead, "[1]{y=1;}/y=99;", 1),
            (Some(dead), b, "[y==0]", 1),
            (Some(j), b, "[y==1]/y=y*10+4;", 2),
        ] {
            c.add_transition(make_tr(None, src, dst, label, order))
                .unwrap();
        }
    });
    run(&mut e, "out=sim('flow');");
    holds(&mut e, "isequal(out.yout', [0 12345 12345])");
}

#[test]
fn blocksim_s5e_cycle_is_bounded() {
    let mut e = junction_chart(|c| {
        let j = junction(c);
        c.add_transition(make_tr(None, None, j, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(j), j, "", 1)).unwrap();
    });
    let message = error(&mut e, "out=sim('flow');");
    assert!(message.contains("MAX_JUNCTION_STEPS"), "{message}");
}

#[test]
fn blocksim_s5d_parallel_entry_step_and_reverse_exit() {
    let mut e = junction_chart(|c| {
        let mut p = make_state(None, "P", "P\nex: y=y*10+7;");
        p.decomposition = Decomposition::ParallelAnd;
        let p = c.add_state(p).unwrap();
        let b = c
            .add_state(make_state(None, "B", "B\nen: y=y*10+8;"))
            .unwrap();
        for (name, order, label) in [
            ("D", 2, "D\nen: y=y*10+2;\ndu: y=y*10+4;\nex: y=y*10+5;"),
            ("C", 1, "C\nen: y=y*10+1;\ndu: y=y*10+3;\nex: y=y*10+6;"),
        ] {
            let mut child = make_state(Some(p), name, label);
            child.execution_order = order;
            c.add_state(child).unwrap();
        }
        c.add_transition(make_tr(None, None, p, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(p), b, "[y==1234]", 1))
            .unwrap();
    });
    run(&mut e, "out=sim('flow');");
    holds(&mut e, "isequal(out.yout', [12 1234 12345678])");
}

#[test]
fn blocksim_s5d_inner_then_outer_and_history() {
    let mut e = junction_chart(|c| {
        let p = c
            .add_state(make_state(None, "P", "P\nen: y=y*10+1;\nex: y=y*10+4;"))
            .unwrap();
        let a = c
            .add_state(make_state(Some(p), "A", "A\nen: y=y*10+2;"))
            .unwrap();
        let b = c
            .add_state(make_state(Some(p), "B", "B\nen: y=y*10+3;"))
            .unwrap();
        let q = c.add_state(make_state(None, "Q", "Q")).unwrap();
        c.add_junction(SfJunction {
            id: 0,
            parent_id: Some(p),
            kind: JunctionType::History,
            position: [1., 1., 5.],
        })
        .unwrap();
        for (parent, src, dst, label) in [
            (None, None, p, ""),
            (Some(p), None, a, ""),
            (Some(p), Some(p), b, "[1]"),
            (None, Some(p), q, "[in(P.B)]"),
            (None, Some(q), p, ""),
        ] {
            c.add_transition(make_tr(parent, src, dst, label, 1))
                .unwrap();
        }
    });
    run(&mut e, "set_param('flow','StopTime','3'); out=sim('flow');");
    holds(&mut e, "isequal(out.yout', [12 123 1234 123413])");
}

#[test]
fn blocksim_s5g_tick_guards_reset_after_self_transition() {
    let mut e = junction_chart(|c| {
        let a = c.add_state(make_state(None, "A", "A\nen: y=y+1;")).unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        c.add_transition(make_tr(
            None,
            Some(a),
            a,
            "every(2,tick)[before(3,tick) && at(2,tick) && temporalCount(tick)==2]",
            1,
        ))
        .unwrap();
    });
    run(&mut e, "set_param('flow','StopTime','5'); out=sim('flow');");
    holds(&mut e, "isequal(out.yout', [1 1 2 2 3 3])");
}

fn traffic_light(c: &mut ChartModel) {
    c.add_data(make_data("light", DataScope::Output, "0"))
        .unwrap();
    c.add_data(make_data("cycles", DataScope::Output, "0"))
        .unwrap();
    let green = c
        .add_state(make_state(None, "Green", "Green\nen: light=1;"))
        .unwrap();
    let yellow = c
        .add_state(make_state(None, "Yellow", "Yellow\nen: light=2;"))
        .unwrap();
    let red = c
        .add_state(make_state(None, "Red", "Red\nen: light=3;"))
        .unwrap();
    for (src, dst, label) in [
        (None, green, ""),
        (Some(green), yellow, "after(5,sec)"),
        (Some(yellow), red, "[after(2000,msec)]"),
        (Some(red), green, "after(5000000,usec)/cycles=cycles+1;"),
    ] {
        c.add_transition(make_tr(None, src, dst, label, 1)).unwrap();
    }
}

#[test]
fn blocksim_s5g_traffic_light_251_samples() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('lights'); add_block('sflib/Chart','lights/C');
        add_block('simulink/Sinks/Out1','lights/Out1');
        add_block('simulink/Sinks/Out1','lights/Out2','Port','2');
        set_param('lights/C','ChartUpdate','Discrete','SampleTime','0.1');",
    );
    edit_chart(&mut e, "lights", "C", traffic_light);
    run(
        &mut e,
        "add_line('lights','C/1','Out1/1'); add_line('lights','C/2','Out2/1');
        set_param('lights','SaveFormat','Dataset','FixedStep','0.1','StopTime','25');
        out=sim('lights'); lamps=out.yout{1}.Values.Data; periods=out.yout{2}.Values.Data;",
    );
    for name in ["lamps", "periods"] {
        let Some(Array::Numeric(m)) = e.array(name) else {
            panic!("missing {name}")
        };
        assert_eq!(m.data().len(), 251);
        for (k, &actual) in m.data().iter().enumerate() {
            let expected = if name == "periods" {
                (k / 120) as f64
            } else {
                match k % 120 {
                    0..=49 => 1.,
                    50..=69 => 2.,
                    _ => 3.,
                }
            };
            assert_eq!(actual, expected, "{name} at sample {k}");
        }
    }
    round_trip_chart(
        &mut e,
        "lights",
        "out=sim('lights'); lamps=out.yout{1}.Values.Data; periods=out.yout{2}.Values.Data;",
        &["lamps", "periods"],
    );
}

fn local_event(c: &mut ChartModel) {
    c.add_event(SfEvent {
        id: 0,
        parent_id: None,
        name: "Pulse".into(),
        scope: EventScope::Local,
        trigger: EventTrigger::Rising,
        port: None,
    })
    .unwrap();
}

#[test]
fn blocksim_s5f_send_early_return() {
    let mut e = junction_chart(|c| {
        local_event(c);
        let a = c
            .add_state(make_state(None, "A", "A\ndu: y=1; send(Pulse,A); y=99;"))
            .unwrap();
        let b = c.add_state(make_state(None, "B", "B\nen: y=y+1;")).unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(a), b, "Pulse", 1))
            .unwrap();
    });
    run(&mut e, "out=sim('flow');");
    holds(&mut e, "isequal(out.yout', [0 2 2])");
}

#[test]
fn blocksim_s5f_super_steps_stabilize_and_bound_cycles() {
    for cycle in [false, true] {
        let mut e = junction_chart(|c| {
            c.enable_non_terminal_states = true;
            c.non_terminal_max_iterations = 5;
            let a = c.add_state(make_state(None, "A", "A\nen: y=1;")).unwrap();
            let b = c.add_state(make_state(None, "B", "B\nen: y=2;")).unwrap();
            let d = c.add_state(make_state(None, "D", "D\nen: y=3;")).unwrap();
            c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
            c.add_transition(make_tr(None, Some(a), b, "", 1)).unwrap();
            c.add_transition(make_tr(None, Some(b), d, "", 1)).unwrap();
            if cycle {
                c.add_transition(make_tr(None, Some(d), a, "", 1)).unwrap();
            }
        });
        if cycle {
            let msg = error(&mut e, "out=sim('flow');");
            assert!(msg.contains("NonTerminalMaxIterations"), "{msg}");
        } else {
            run(&mut e, "out=sim('flow');");
            holds(&mut e, "isequal(out.yout', [3 3 3])");
        }
    }
}

#[test]
fn blocksim_s5f_recursive_event_limit() {
    let mut e = junction_chart(|c| {
        local_event(c);
        let a = c
            .add_state(make_state(
                None,
                "A",
                "A\non tick: Pulse;\non Pulse: Pulse;",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
    });
    let msg = error(&mut e, "out=sim('flow');");
    assert!(msg.contains("MAX_EVENT_DEPTH"), "{msg}");
}

#[test]
fn blocksim_s5f_input_edge_and_output_event() {
    for (trigger, before, after, expected) in [
        (EventTrigger::Rising, 0, 1, "[0 1 0]"),
        (EventTrigger::Falling, 0, -1, "[0 1 0]"),
        (EventTrigger::Either, 0, 1, "[0 1 0]"),
        (EventTrigger::FunctionCall, 0, 1, "[0 1 0]"),
        (EventTrigger::Rising, 1, 1, "[0 0 0]"),
    ] {
        let mut e = Engine::default();
        run(&mut e,&format!("new_system('edge');
          add_block('simulink/Sources/Step','edge/S','Time','1','Before','{before}','After','{after}');
          add_block('sflib/Chart','edge/C');
          add_block('simulink/Sinks/Out1','edge/O');"));
        edit_chart(&mut e, "edge", "C", |c| {
            for (name, scope, edge) in [
                ("Go", EventScope::Input, trigger),
                ("Done", EventScope::Output, EventTrigger::Rising),
            ] {
                c.add_event(SfEvent {
                    id: 0,
                    parent_id: None,
                    name: name.into(),
                    scope,
                    trigger: edge,
                    port: None,
                })
                .unwrap();
            }
            let a = c
                .add_state(make_state(None, "A", "A\nen: Done;\non Go: Done;"))
                .unwrap();
            c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        });
        run(
            &mut e,
            "add_line('edge','S/1','C/1'); add_line('edge','C/1','O/1');
          set_param('edge','SaveFormat','Array','FixedStep','1','StopTime','2'); out=sim('edge');",
        );
        holds(&mut e, &format!("isequal(out.yout', {expected})"));
    }
}

#[test]
fn blocksim_s5h_local_helper_uses_private_workspace() {
    let mut e = junction_chart(|c| {
        let id = c.alloc_id();
        c.em_functions.push(SfEmFunction {
            id,
            parent_id: None,
            name: "helper".into(),
            script: "function z=helper(x)\ny=99; z=sum(x.*x);\nend".into(),
            position: [1., 1., 80., 50.],
        });
        let a = c
            .add_state(make_state(
                None,
                "A",
                "A\nen: y=helper([3 4]);\ndu: y=y+helper([1 2]);",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
    });
    run(&mut e, "out=sim('flow');");
    holds(&mut e, "isequal(out.yout', [25 30 35])");
}

#[test]
fn blocksim_s5h_graphical_branch_and_local_value() {
    let mut e = junction_chart(|c| {
        add_absplus(c);
        let a = c
            .add_state(make_state(
                None,
                "A",
                "A\nen: y=absplus(-3);\ndu: y=absplus(y);",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
    });
    run(&mut e, "out=sim('flow');");
    holds(&mut e, "isequal(out.yout', [5 7 9])");
}

#[test]
fn blocksim_s5h_helper_errors_reach_sim() {
    let mut e = junction_chart(|c| {
        let id = c.alloc_id();
        c.em_functions.push(SfEmFunction {
            id,
            parent_id: None,
            name: "failchart".into(),
            script: "function z=failchart(x)\nerror('chart helper failed');\nend".into(),
            position: [1., 1., 80., 50.],
        });
        let a = c
            .add_state(make_state(None, "A", "A\nen: y=failchart(2);"))
            .unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
    });
    let msg = error(&mut e, "out=sim('flow');");
    assert!(msg.contains("chart helper failed"), "{msg}");
}

fn trace(e: &Engine, name: &str) -> Vec<f64> {
    let Some(Array::Numeric(m)) = e.array(name) else {
        panic!("missing {name}")
    };
    m.data().to_vec()
}

fn thermostat(e: &mut Engine) {
    run(
        e,
        "new_system('thermal');
        add_block('sflib/Chart','thermal/C','ChartUpdate','Continuous','EnableZeroCrossing','on');
        add_block('simulink/Continuous/Integrator','thermal/T','InitialCondition','18');
        add_block('simulink/Math Operations/Gain','thermal/Heat','Gain','20');
        add_block('simulink/Math Operations/Gain','thermal/Rate','Gain','0.2');
        add_block('simulink/Sources/Constant','thermal/Ambient','Value','15');
        add_block('simulink/Math Operations/Sum','thermal/Balance','Inputs','++-');
        add_block('simulink/Sinks/Out1','thermal/Temp');
        add_block('simulink/Sinks/Out1','thermal/Mode','Port','2');",
    );
    edit_chart(e, "thermal", "C", |c| {
        c.add_data(make_data("T", DataScope::Input, "")).unwrap();
        c.add_data(make_data("heat", DataScope::Output, "0"))
            .unwrap();
        let off = c
            .add_state(make_state(None, "Off", "Off\nen: heat=0;"))
            .unwrap();
        let on = c
            .add_state(make_state(None, "Heating", "Heating\nen: heat=1;"))
            .unwrap();
        for (src, dst, label) in [
            (None, on, "[T<=19]"),
            (None, off, ""),
            (Some(on), off, "[T>=21]"),
            (Some(off), on, "[T<=19]"),
        ] {
            c.add_transition(make_tr(None, src, dst, label, 1)).unwrap();
        }
    });
    run(e,"add_line('thermal','T/1','C/1');add_line('thermal','C/1','Heat/1');
         add_line('thermal','Heat/1','Balance/1');add_line('thermal','Ambient/1','Balance/2');
         add_line('thermal','T/1','Balance/3');add_line('thermal','Balance/1','Rate/1');
         add_line('thermal','Rate/1','T/1');add_line('thermal','T/1','Temp/1');add_line('thermal','C/1','Mode/1');
         set_param('thermal','Solver','ode45','StopTime','30','RelTol','1e-8','MaxStep','0.2','Refine','1','SaveFormat','Dataset');");
}

#[test]
fn blocksim_s5i_thermostat_switches_at_scipy_events() {
    let mut e = Engine::default();
    thermostat(&mut e);
    run(
        &mut e,
        "o=sim('thermal'); ts=o.tout; temp=o.yout{1}.Values.Data; mode=o.yout{2}.Values.Data;",
    );
    let (ts, temp, mode) = (trace(&e, "ts"), trace(&e, "temp"), trace(&e, "mode"));
    let switches: Vec<_> = (1..ts.len()).filter(|&i| mode[i] != mode[i - 1]).collect();
    let reference = include_str!("fixtures/blocksim/s5_thermostat.tsv");
    assert_eq!(switches.len(), reference.lines().count());
    for (&i, row) in switches.iter().zip(reference.lines()) {
        let v: Vec<f64> = row.split_whitespace().map(|x| x.parse().unwrap()).collect();
        assert!(
            (ts[i] - v[0]).abs() < 1e-4 && (temp[i] - v[1]).abs() < 1e-7 && mode[i] == v[2],
            "{} {} {} vs {row}",
            ts[i],
            temp[i],
            mode[i]
        );
    }
    round_trip_chart(
        &mut e,
        "thermal",
        "o=sim('thermal'); ts=o.tout; temp=o.yout{1}.Values.Data; mode=o.yout{2}.Values.Data;",
        &["ts", "temp", "mode"],
    );
}

fn ball(e: &mut Engine) {
    run(e,"new_system('ball');add_block('sflib/Chart','ball/C','ChartUpdate','Continuous','EnableZeroCrossing','on');
        add_block('simulink/Sinks/Out1','ball/Height');");
    edit_chart(e, "ball", "C", |c| {
        for (name, init) in [("p", "10"), ("v", "0")] {
            let mut d = make_data(name, DataScope::Local, init);
            d.update_method = DataUpdateMethod::Continuous;
            c.add_data(d).unwrap();
        }
        c.add_data(make_data("y", DataScope::Output, "0")).unwrap();
        let fall = c
            .add_state(make_state(
                None,
                "Falling",
                "Falling\ndu: p_dot=v; v_dot=-9.81; y=p;",
            ))
            .unwrap();
        let rest = c
            .add_state(make_state(
                None,
                "Resting",
                "Resting\ndu: p_dot=0; v_dot=0; y=0;",
            ))
            .unwrap();
        c.add_transition(make_tr(None, None, fall, "", 1)).unwrap();
        c.add_transition(make_tr(
            None,
            Some(fall),
            rest,
            "[p<=0 && abs(v)<0.05]{p=0; v=0;}",
            1,
        ))
        .unwrap();
        c.add_transition(make_tr(
            None,
            Some(fall),
            fall,
            "[p<=0 && v<0]{p=0; v=-0.8*v;}",
            2,
        ))
        .unwrap();
    });
    run(
        e,
        "add_line('ball','C/1','Height/1');set_param('ball','Solver','ode45','MaxStep','0.02','StopTime','12','Refine','1','RelTol','1e-8','SaveFormat','Array');",
    );
}

#[test]
fn blocksim_s5i_ball_matches_piecewise_parabolas() {
    let mut e = Engine::default();
    ball(&mut e);
    run(&mut e, "o=sim('ball'); ts=o.tout; height=o.yout;");
    let (ts, h) = (trace(&e, "ts"), trace(&e, "height"));
    let mut apex = 0.;
    let mut height = 10_f64;
    let mut impacts = 0;
    for (&t, &actual) in ts.iter().zip(&h) {
        let half = (2. * height / 9.81).sqrt();
        if t > apex + half {
            impacts += 1;
            apex += 1.8 * half;
            height *= 0.64;
        }
        let expected = height - 4.905 * (t - apex).powi(2);
        assert!(
            (actual - expected).abs() < 1e-5,
            "{t}: {actual} vs {expected}"
        );
    }
    assert!(impacts >= 10);
    round_trip_chart(
        &mut e,
        "ball",
        "o=sim('ball'); ts=o.tout; height=o.yout;",
        &["ts", "height"],
    );
}

fn round_trip_chart(e: &mut Engine, model: &str, script: &str, names: &[&str]) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!("{model}.slx"));
    let quoted = path.to_string_lossy().replace('\'', "''");
    let before = e.blocksim_snapshot(Some(model), 0).diagram.unwrap();
    let chart = before
        .blocks
        .iter()
        .find_map(|b| b.chart.as_deref())
        .unwrap();
    let expected: Vec<_> = names.iter().map(|name| trace(e, name)).collect();
    run(
        e,
        &format!("save_system('{model}','{quoted}');bdclose('all');load_system('{quoted}');"),
    );
    let checker = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tool/slx-opc-check.py");
    let status = std::process::Command::new(if cfg!(windows) { "python" } else { "python3" })
        .arg(checker)
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{} {}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
    );
    let after = e.blocksim_snapshot(Some(model), 0).diagram.unwrap();
    assert_eq!(
        Some(chart),
        after.blocks.iter().find_map(|b| b.chart.as_deref())
    );
    run(e, script);
    for (&name, want) in names.iter().zip(expected) {
        assert_eq!(trace(e, name), want, "{model} {name} after SLX");
    }
}

#[test]
fn blocksim_s5f_output_event_drives_triggered_subsystem() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');add_block('sflib/Chart','m/C');
        add_block('simulink/Sources/Clock','m/Src');
        add_block('simulink/Ports & Subsystems/Triggered Subsystem','m/Sub');
        add_block('simulink/Sinks/Out1','m/O');",
    );
    edit_chart(&mut e, "m", "C", |c| {
        c.add_event(SfEvent {
            id: 0,
            parent_id: None,
            name: "Sample".into(),
            scope: EventScope::Output,
            trigger: EventTrigger::Rising,
            port: None,
        })
        .unwrap();
        let a = c
            .add_state(make_state(None, "Wait", "Wait\nen: Sample;"))
            .unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(a), a, "after(2,tick)", 1))
            .unwrap();
    });
    run(&mut e,"add_line('m','Src/1','Sub/1');add_line('m','C/1','Sub/Trigger');add_line('m','Sub/1','O/1');
         set_param('m','SaveFormat','Array','FixedStep','1','StopTime','5','Solver','ode1');o=sim('m');y=o.yout;");
    assert_eq!(trace(&e, "y"), [0., 0., 2., 2., 4., 4.]);
    round_trip_chart(&mut e, "m", "o=sim('m');y=o.yout;", &["y"]);
}

#[test]
fn blocksim_s5i_continuous_time_hit_breaks_long_step() {
    let mut e = junction_chart(|c| {
        c.chart_update = ChartUpdate::Continuous;
        let a = c.add_state(make_state(None, "A", "A")).unwrap();
        let b = c.add_state(make_state(None, "B", "B\nen: y=1;")).unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(a), b, "after(125,msec)", 1))
            .unwrap();
    });
    run(
        &mut e,
        "set_param('flow','Solver','ode45','MaxStep','0.4','StopTime','1','Refine','1');o=sim('flow');ts=o.tout;y=o.yout;",
    );
    let t = trace(&e, "ts");
    let y = trace(&e, "y");
    let first = y.iter().position(|v| *v == 1.).unwrap();
    assert!((t[first] - 0.125).abs() < 1e-10, "{t:?}");
}

#[test]
fn blocksim_s5f_superstep_initial_entry_does_not_consume_a_tick() {
    let mut e = junction_chart(|c| {
        c.enable_non_terminal_states = true;
        let a = c.add_state(make_state(None, "A", "A\nen: y=y+1;")).unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(a), a, "after(1,tick)", 1))
            .unwrap();
    });
    run(&mut e, "o=sim('flow');y=o.yout;");
    assert_eq!(trace(&e, "y"), [1., 2., 3.]);
}

#[test]
fn blocksim_s5f_superstep_can_proceed_at_the_configured_limit() {
    let mut e = junction_chart(|c| {
        c.enable_non_terminal_states = true;
        c.non_terminal_max_iterations = 3;
        c.non_terminal_unstable_behavior =
            matrust::blocksim::stateflow::model::UnstableBehavior::Proceed;
        let a = c.add_state(make_state(None, "A", "A\nen: y=y+1;")).unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(a), a, "", 1)).unwrap();
    });
    run(&mut e, "o=sim('flow');y=o.yout;");
    assert_eq!(trace(&e, "y"), [4., 7., 10.]);
}

#[test]
fn blocksim_s5i_new_mode_must_set_its_own_derivatives() {
    let mut e = Engine::default();
    ball(&mut e);
    edit_chart(&mut e, "ball", "C", |c| {
        c.transitions[1].label_string = "[p<=9]".into();
        c.states[1].label_string = "Resting\ndu: p_dot=0; y=0;".into();
    });
    let message = error(&mut e, "o=sim('ball');");
    assert!(message.contains("finite v_dot"), "{message}");
}

#[test]
fn blocksim_s5f_output_event_drives_function_call_subsystem() {
    let mut e = Engine::default();
    run(
        &mut e,
        "new_system('m');add_block('sflib/Chart','m/C');
        add_block('simulink/Sources/Clock','m/Src');
        add_block('simulink/Ports & Subsystems/Function-Call Subsystem','m/Sub');
        add_block('simulink/Ports & Subsystems/Trigger','m/Sub/T','TriggerType','function-call');
        add_block('simulink/Sinks/Out1','m/O');",
    );
    edit_chart(&mut e, "m", "C", |c| {
        c.add_event(SfEvent {
            id: 0,
            parent_id: None,
            name: "Sample".into(),
            scope: EventScope::Output,
            trigger: EventTrigger::FunctionCall,
            port: None,
        })
        .unwrap();
        let a = c
            .add_state(make_state(None, "Wait", "Wait\nen: Sample;"))
            .unwrap();
        c.add_transition(make_tr(None, None, a, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(a), a, "after(1,tick)", 1))
            .unwrap();
    });
    run(&mut e,"add_line('m','Src/1','Sub/1');add_line('m','C/1','Sub/Trigger');add_line('m','Sub/1','O/1');
         set_param('m','SaveFormat','Array','FixedStep','1','StopTime','5','Solver','ode1');o=sim('m');y=o.yout;");
    assert_eq!(trace(&e, "y"), [0., 1., 2., 3., 4., 5.]);
    round_trip_chart(&mut e, "m", "o=sim('m');y=o.yout;", &["y"]);
}

fn add_absplus(c: &mut ChartModel) {
    let id = c.alloc_id();
    c.functions.push(SfFunction {
        id,
        parent_id: None,
        name: "absplus".into(),
        label_string: "z=absplus(x)".into(),
        position: [1., 1., 80., 50.],
    });
    let mut temp = make_data("offset", DataScope::Local, "2");
    temp.parent_id = Some(id);
    c.add_data(temp).unwrap();
    let mut node = || {
        c.add_junction(SfJunction {
            id: 0,
            parent_id: Some(id),
            kind: JunctionType::Connective,
            position: [1., 1., 5.],
        })
        .unwrap()
    };
    let j = node();
    let end = node();
    for (src, dst, label, order) in [
        (None, j, "", 1),
        (Some(j), end, "[x<0]{z=offset-x;}", 1),
        (Some(j), end, "{z=offset+x;}", 2),
    ] {
        c.add_transition(make_tr(Some(id), src, dst, label, order))
            .unwrap();
    }
}

#[test]
fn blocksim_s5i_exact_crossing_and_function_local_guard() {
    let mut e = Engine::default();
    ball(&mut e);
    edit_chart(&mut e, "ball", "C", |c| {
        c.data[0].initial_value = "1".into();
        c.states[0].label_string = "Falling\ndu: p_dot=-1; v_dot=0; y=p;".into();
        c.transitions[1].label_string = "[~(p>0)]".into();
        add_absplus(c);
    });
    run(
        &mut e,
        "set_param('ball','MaxStep','0.25','StopTime','2');o=sim('ball');ts=o.tout;y=o.yout;",
    );
    for (t, y) in trace(&e, "ts").into_iter().zip(trace(&e, "y")) {
        assert!((y - (1. - t).max(0.)).abs() < 1e-8, "{t}: {y}");
    }
}

#[test]
fn blocksim_s5i_ball_settles_after_impacts() {
    let mut e = Engine::default();
    ball(&mut e);
    // A larger cutoff makes the final flights resolvable at MaxStep=0.02.
    edit_chart(&mut e, "ball", "C", |c| {
        c.transitions[1].label_string = "[p<=0 && abs(v)<2]{p=0; v=0;}".into();
    });
    run(&mut e, "o=sim('ball');ts=o.tout;y=o.yout;");
    let ts = trace(&e, "ts");
    let y = trace(&e, "y");
    let half = (20_f64 / 9.81).sqrt();
    let mut impact = half;
    let mut speed = 9.81 * half;
    while speed >= 2. {
        speed *= 0.8;
        impact += 2. * speed / 9.81;
    }
    assert!(ts.iter().any(|t| (*t - impact).abs() < 1e-5));
    assert!(ts.last().unwrap() > &impact);
    assert!(ts.iter().zip(y).all(|(&t, h)| t < impact + 1e-5 || h == 0.));
}

#[test]
fn blocksim_s5f_parallel_entry_stops_after_nested_exit() {
    let mut e = junction_chart(|c| {
        local_event(c);
        let mut p = make_state(None, "P", "P");
        p.decomposition = Decomposition::ParallelAnd;
        let p = c.add_state(p).unwrap();
        let a = c.add_state(make_state(Some(p), "A", "A")).unwrap();
        let mut b = make_state(Some(p), "B", "B\nen: y=99;");
        b.execution_order = 2;
        c.add_state(b).unwrap();
        let a1 = c
            .add_state(make_state(Some(a), "A1", "A1\nen: Pulse;"))
            .unwrap();
        let q = c.add_state(make_state(None, "Q", "Q\nen: y=1;")).unwrap();
        c.add_transition(make_tr(None, None, p, "", 1)).unwrap();
        c.add_transition(make_tr(Some(a), None, a1, "", 1)).unwrap();
        c.add_transition(make_tr(None, Some(p), q, "Pulse", 1))
            .unwrap();
    });
    run(&mut e, "o=sim('flow');y=o.yout;");
    assert_eq!(trace(&e, "y"), [1., 1., 1.]);
}

#[test]
fn blocksim_s5f_directed_send_preserves_outer_tick_and_sibling_counts() {
    let mut e = junction_chart(|c| {
        local_event(c);
        let mut p = make_state(None, "P", "P");
        p.decomposition = Decomposition::ParallelAnd;
        let p = c.add_state(p).unwrap();
        let mut a = make_state(Some(p), "A", "A\non tick: send(Pulse,A);");
        a.execution_order = 1;
        c.add_state(a).unwrap();
        let mut b = make_state(Some(p), "B", "B");
        b.execution_order = 2;
        let b = c.add_state(b).unwrap();
        c.add_transition(make_tr(None, None, p, "", 1)).unwrap();
        c.add_transition(make_tr(Some(p), Some(b), b, "[after(1,Pulse)]/y=99;", 1))
            .unwrap();
        c.add_transition(make_tr(Some(p), Some(b), b, "[every(2,tick)]/y=2;", 2))
            .unwrap();
    });
    run(&mut e, "o=sim('flow');y=o.yout;");
    assert_eq!(trace(&e, "y"), [0., 0., 2.]);
}
