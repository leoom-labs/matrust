//! Block simulation stage 3 review fix round piece fxr-c (engine run / live).
//! Covers review must items 13, 14; should items 16, 19, 20, 21, 22; nit 26.
use matrust::BlocksimExt;
use matrust::blocksim::live::{Status, TraceId};
use matrust::{Array, Engine};
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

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

fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("value__ = double({expr});"));
    match e.array("value__") {
        Some(Array::Numeric(m)) => m.data().to_vec(),
        other => panic!("{expr} is not numeric ({other:?})"),
    }
}

fn text(e: &mut Engine, expr: &str) -> String {
    run(e, &format!("text__ = {expr};"));
    match e.array("text__") {
        Some(Array::Character(c)) => c
            .to_utf8(&std::sync::atomic::AtomicBool::new(false))
            .unwrap(),
        other => panic!("{expr} is not char ({other:?})"),
    }
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn run_live_worker(
    setup: &'static str,
    model: &'static str,
    start_paused: bool,
    interact: impl FnOnce(&matrust::blocksim::live::Live),
) -> (
    Result<(), String>,
    Engine,
    std::sync::Arc<matrust::blocksim::live::Live>,
) {
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut e = Engine::default();
        run(&mut e, setup);
        let live = e.blocksim_live(model).unwrap();
        if start_paused {
            live.pause.store(true, Ordering::Release);
        }
        tx.send(live.clone()).unwrap();
        let result = e
            .execute(&format!(
                "set_param('{model}','SimulationCommand','start');"
            ))
            .map(|_| ())
            .map_err(|err| err.to_string());
        (result, e, live)
    });
    let live = rx.recv().unwrap();
    interact(&live);
    live.pause.store(false, Ordering::Release);
    worker.join().unwrap()
}

#[test]
fn fxr_c_13_specified_output_times_publishes_interior_live_samples() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('spec13');
         add_block('simulink/Sources/Constant','spec13/C','Value','1');
         add_block('simulink/Continuous/Integrator','spec13/I','InitialCondition','0');
         add_block('simulink/Sinks/Scope','spec13/Scope');
         add_block('simulink/Sinks/Out1','spec13/Out');
         add_line('spec13','C/1','I/1');
         add_line('spec13','I/1','Scope/1');
         add_line('spec13','I/1','Out/1');
         set_param('spec13','Solver','ode45','MaxStep','0.5','StopTime','10', ...
             'OutputOption','SpecifiedOutputTimes','OutputTimes','[0 10]', ...
             'SaveFormat','Array');",
    );
    let live = e.blocksim_live("spec13").unwrap();
    run(&mut e, "set_param('spec13','SimulationCommand','start');");

    // Workspace output still respects SpecifiedOutputTimes: only [0, 10].
    let tout = values(&mut e, "out.tout");
    assert_eq!(
        tout.len(),
        2,
        "workspace tout should be [0, 10], got {tout:?}"
    );
    assert!((tout[0] - 0.0).abs() < 1e-12);
    assert!((tout[1] - 10.0).abs() < 1e-12);
    let yout = values(&mut e, "out.yout");
    assert!((yout[0] - 0.0).abs() < 1e-12);
    assert!((yout[1] - 10.0).abs() < 1e-9);

    // Live scope trace must receive interior major steps between 0 and 10.
    let traces = live.snapshot();
    assert_eq!(traces.len(), 1);
    let interior = traces[0].t.iter().filter(|&&t| t > 0.0 && t < 10.0).count();
    assert!(
        interior >= 15,
        "expected >= 15 interior live samples between 0 and 10, got {interior} (t={:?})",
        traces[0].t
    );
}

#[test]
fn fxr_c_13_specified_output_times_honors_pause_and_stop_mid_segment() {
    const MODEL: &str = concat!(
        "bdclose('all'); new_system('spec13p');",
        "add_block('simulink/Sources/Constant','spec13p/C','Value','1');",
        "add_block('simulink/Continuous/Integrator','spec13p/I','InitialCondition','0');",
        "add_block('simulink/Sinks/Scope','spec13p/Scope');",
        "add_block('simulink/Sinks/Out1','spec13p/Out');",
        "add_line('spec13p','C/1','I/1');",
        "add_line('spec13p','I/1','Scope/1');",
        "add_line('spec13p','I/1','Out/1');",
        "set_param('spec13p','Solver','ode45','MaxStep','0.002','StopTime','10',",
        "'OutputOption','SpecifiedOutputTimes','OutputTimes','[0 10]','SaveFormat','Array');"
    );
    let mut paused_at = 0.0;
    let mut stopped_at = 0.0;
    let (res, mut e, _live) = run_live_worker(MODEL, "spec13p", true, |live| {
        wait_for("paused at t = 0", || {
            live.status() == Status::Paused && live.time() == 0.0
        });
        live.pause.store(false, Ordering::Release);
        wait_for("interior live progress or stop", || {
            live.time() > 0.05 || live.status() == Status::Stopped
        });
        assert_ne!(
            live.status(),
            Status::Stopped,
            "run finished (t={}) without publishing interior progress",
            live.time()
        );
        live.pause.store(true, Ordering::Release);
        wait_for("paused mid-segment", || live.status() == Status::Paused);
        paused_at = live.time();
        assert!(
            paused_at > 0.0 && paused_at < 9.0,
            "expected pause inside (0, 9), got t={paused_at}"
        );
        live.stop.store(true, Ordering::Release);
        live.pause.store(false, Ordering::Release);
        wait_for("stopped after mid-segment stop", || {
            live.status() == Status::Stopped
        });
        stopped_at = live.time();
    });
    res.unwrap();
    assert!(
        stopped_at < 9.5,
        "expected stop mid-segment (< 9.5), got t={stopped_at} (paused at {paused_at})"
    );
    let tout = values(&mut e, "out.tout");
    assert_eq!(tout, vec![0.0], "only specified time 0 was reached");
}

#[test]
fn fxr_c_14_manual_switch_live_tune_rejects_bracketed_text_and_keeps_model_compilable() {
    const MODEL: &str = concat!(
        "bdclose('all'); new_system('fxr14');",
        "add_block('simulink/Sources/Constant','fxr14/Top','Value','10');",
        "add_block('simulink/Sources/Constant','fxr14/Bot','Value','-7');",
        "add_block('simulink/Signal Routing/Manual Switch','fxr14/MS');",
        "add_block('simulink/Sinks/Out1','fxr14/Out');",
        "add_block('simulink/Sinks/Scope','fxr14/Scope');",
        "add_line('fxr14','Top/1','MS/1');",
        "add_line('fxr14','Bot/1','MS/2');",
        "add_line('fxr14','MS/1','Out/1');",
        "add_line('fxr14','MS/1','Scope/1');",
        "set_param('fxr14','Solver','ode45','MaxStep','0.1','StopTime','1','SaveFormat','Array');"
    );
    let (res, mut e, live) = run_live_worker(MODEL, "fxr14", true, |live| {
        wait_for("paused at t = 0", || {
            live.status() == Status::Paused
                && live.latest(0).is_some_and(|(t, v)| t == 0.0 && v == [10.0])
        });
        // Bracketed numeric literal '[0]' is rejected by compile and must also
        // be rejected by live tune (never written back to break the next run).
        live.tune("fxr14/MS", "sw", "[0]");
        live.pause.store(false, Ordering::Release);
    });
    res.unwrap();
    let errs = live.tune_errors();
    assert!(
        !errs.is_empty(),
        "expected '[0]' live tune for Manual Switch 'sw' to be refused"
    );
    let y = values(&mut e, "out.yout");
    for &yi in &y {
        assert!(
            (yi - 10.0).abs() < 1e-12,
            "refused tune must not switch inputs; got {yi}"
        );
    }
    assert_eq!(text(&mut e, "get_param('fxr14/MS','sw')"), "1");
    // The model must still compile and run cleanly afterwards.
    run(&mut e, "out2 = sim('fxr14');");
    let y2 = values(&mut e, "out2.yout");
    assert!((y2[0] - 10.0).abs() < 1e-12);
}

#[test]
fn fxr_c_14_manual_switch_live_tune_persists_canonical_sw() {
    const MODEL: &str = concat!(
        "bdclose('all'); new_system('fxr14c');",
        "add_block('simulink/Sources/Constant','fxr14c/Top','Value','10');",
        "add_block('simulink/Sources/Constant','fxr14c/Bot','Value','-7');",
        "add_block('simulink/Signal Routing/Manual Switch','fxr14c/MS');",
        "add_block('simulink/Sinks/Out1','fxr14c/Out');",
        "add_block('simulink/Sinks/Scope','fxr14c/Scope');",
        "add_line('fxr14c','Top/1','MS/1');",
        "add_line('fxr14c','Bot/1','MS/2');",
        "add_line('fxr14c','MS/1','Out/1');",
        "add_line('fxr14c','MS/1','Scope/1');",
        "set_param('fxr14c','Solver','ode45','MaxStep','0.1','StopTime','1','SaveFormat','Array');"
    );
    let (res, mut e, live) = run_live_worker(MODEL, "fxr14c", true, |live| {
        wait_for("paused at t = 0", || {
            live.status() == Status::Paused && live.latest(0).is_some_and(|(t, _)| t == 0.0)
        });
        live.tune("fxr14c/MS", "sw", " 0 ");
        live.pause.store(false, Ordering::Release);
    });
    res.unwrap();
    assert!(live.tune_errors().is_empty(), "{:?}", live.tune_errors());
    assert_eq!(text(&mut e, "get_param('fxr14c/MS','sw')"), "0");
    run(&mut e, "out2 = sim('fxr14c');");
    let y2 = values(&mut e, "out2.yout");
    assert!((y2[0] - (-7.0)).abs() < 1e-12);
}

#[test]
fn fxr_c_16_armed_stop_before_run_entry_is_preserved() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('fxr16');
         add_block('simulink/Sources/Clock','fxr16/C');
         add_block('simulink/Sinks/Out1','fxr16/Out');
         add_line('fxr16','C/1','Out/1');
         set_param('fxr16','Solver','ode1','FixedStep','0.1','StopTime','100','SaveFormat','Array');",
    );
    let live = e.blocksim_live("fxr16").unwrap();
    // Simulate desktop worker publishing an armed handle and the UI applying a
    // pending Stop before `set_param(..., 'SimulationCommand', 'start')` enters
    // `bs_run_with`.
    live.arm_for_start();
    live.stop.store(true, Ordering::Release);
    run(&mut e, "set_param('fxr16','SimulationCommand','start');");
    let tout = values(&mut e, "out.tout");
    assert_eq!(
        tout,
        vec![0.0],
        "Stop raised after arm_for_start must not be cleared by run entry; got {tout:?}"
    );
}

#[test]
fn fxr_c_19_fixed_step_stop_while_paused_does_not_integrate_or_drain_tune() {
    const MODEL: &str = concat!(
        "bdclose('all'); new_system('fxr19');",
        "add_block('simulink/Sources/Constant','fxr19/C','Value','1');",
        "add_block('simulink/Math Operations/Gain','fxr19/G','Gain','2');",
        "add_block('simulink/Continuous/Integrator','fxr19/I','InitialCondition','0');",
        "add_block('simulink/Sinks/Scope','fxr19/Scope');",
        "add_block('simulink/Sinks/Out1','fxr19/Out');",
        "add_line('fxr19','C/1','G/1');",
        "add_line('fxr19','G/1','I/1');",
        "add_line('fxr19','I/1','Scope/1');",
        "add_line('fxr19','I/1','Out/1');",
        "set_param('fxr19','Solver','ode4','FixedStep','0.005','StopTime','200','SaveFormat','Array');"
    );
    let mut paused_t = 0.0;
    let (res, mut e, live) = run_live_worker(MODEL, "fxr19", false, |live| {
        wait_for("running past t = 0.05", || {
            live.status() == Status::Running && live.time() >= 0.05
        });
        live.pause.store(true, Ordering::Release);
        wait_for("solver blocked in pause at displayed sample", || {
            live.is_paused_at_step()
        });
        paused_t = live.time();
        // Queue a tune while paused at the displayed sample, then press Stop
        // without continuing: solver must break before draining the tune or
        // advancing ode4 another interval.
        live.tune_scalar("fxr19/G", "Gain", 9.0);
        live.stop.store(true, Ordering::Release);
        live.pause.store(false, Ordering::Release);
        wait_for("stopped", || live.status() == Status::Stopped);
    });
    res.unwrap();
    let tout = values(&mut e, "out.tout");
    let t_end = *tout.last().expect("at least one sample");
    assert!(
        (t_end - paused_t).abs() < 1e-12,
        "fixed-step Stop must not advance past paused sample {paused_t}, got {t_end}"
    );
    assert!(
        live.applied_tunes_snapshot().is_empty(),
        "queued tune must not be drained after Stop"
    );
    assert_eq!(
        text(&mut e, "get_param('fxr19/G','Gain')"),
        "2",
        "Registry Gain must remain unchanged when stopped before continuing"
    );
}

#[test]
fn fxr_c_20_display_live_trace_follows_sample_time_and_decimation_across_ring_wrap() {
    let mut e = Engine::default();
    // Case A: Clock -> Display(SampleTime=1) in fixed-step 0.1, StopTime=1.5.
    run(
        &mut e,
        "bdclose('all'); new_system('fxr20a');
         add_block('simulink/Sources/Clock','fxr20a/Clock');
         add_block('simulink/Sinks/Display','fxr20a/D','SampleTime','1');
         add_line('fxr20a','Clock/1','D/1');
         set_param('fxr20a','Solver','ode1','FixedStep','0.1','StopTime','1.5','SaveFormat','Array');",
    );
    let live_a = e.blocksim_live("fxr20a").unwrap();
    run(&mut e, "set_param('fxr20a','SimulationCommand','start');");
    let displayed_a = values(&mut e, "get_param('fxr20a/D','DisplayedValue')");
    assert_eq!(displayed_a, vec![1.0]);
    let id_a = TraceId::Sink {
        block_path: "fxr20a/D".to_string(),
        input_port: 0,
    };
    let (t_a, v_a) = live_a.latest_by_id(&id_a).expect("Display live sample");
    assert!(
        (t_a - 1.0).abs() < 1e-12,
        "expected hit time 1.0, got {t_a}"
    );
    assert_eq!(v_a, displayed_a);

    // Case B: Decimation=3 across ring capacity wrap (capacity=2).
    run(
        &mut e,
        "new_system('fxr20b');
         add_block('simulink/Sources/Clock','fxr20b/Clock');
         add_block('simulink/Sinks/Display','fxr20b/D','SampleTime','0.1','Decimation','3');
         add_line('fxr20b','Clock/1','D/1');
         set_param('fxr20b','Solver','ode1','FixedStep','0.1','StopTime','1.0','SaveFormat','Array');",
    );
    let live_b = e.blocksim_live("fxr20b").unwrap();
    live_b.set_capacity(2);
    run(&mut e, "set_param('fxr20b','SimulationCommand','start');");
    let displayed_b = values(&mut e, "get_param('fxr20b/D','DisplayedValue')");
    assert!((displayed_b[0] - 0.9).abs() < 1e-12, "{displayed_b:?}");
    let id_b = TraceId::Sink {
        block_path: "fxr20b/D".to_string(),
        input_port: 0,
    };
    let (t_b, v_b) = live_b
        .latest_by_id(&id_b)
        .expect("Display decimated sample");
    assert!(
        (t_b - 0.9).abs() < 1e-12,
        "expected hit time 0.9, got {t_b}"
    );
    assert!(
        (v_b[0] - displayed_b[0]).abs() < 1e-12,
        "{v_b:?} vs {displayed_b:?}"
    );
}

#[test]
fn fxr_c_21_trace_ids_disambiguate_colon_in_block_name() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('fxr21');
         add_block('simulink/Sources/Constant','fxr21/C1','Value','11');
         add_block('simulink/Sources/Constant','fxr21/C2','Value','22');
         add_block('simulink/Sources/Constant','fxr21/C3','Value','33');
         add_block('simulink/Sinks/Scope','fxr21/S','NumInputPorts','2');
         add_block('simulink/Sinks/Scope','fxr21/S:2','NumInputPorts','1');
         add_line('fxr21','C1/1','S/1');
         add_line('fxr21','C2/1','S/2');
         add_line('fxr21','C3/1','S:2/1');
         set_param('fxr21','Solver','ode1','FixedStep','0.5','StopTime','1','SaveFormat','Array');",
    );
    let live = e.blocksim_live("fxr21").unwrap();
    run(&mut e, "set_param('fxr21','SimulationCommand','start');");

    let s_p1 = live
        .decimate_trace_by_id(
            &TraceId::Sink {
                block_path: "fxr21/S".into(),
                input_port: 0,
            },
            4,
            100,
        )
        .expect("S port 1");
    let s_p2 = live
        .decimate_trace_by_id(
            &TraceId::Sink {
                block_path: "fxr21/S".into(),
                input_port: 1,
            },
            4,
            100,
        )
        .expect("S port 2");
    let s2_p1 = live
        .decimate_trace_by_id(
            &TraceId::Sink {
                block_path: "fxr21/S:2".into(),
                input_port: 0,
            },
            4,
            100,
        )
        .expect("S:2 port 1");
    assert_eq!(s_p1.channels[0].last().unwrap()[1], 11.0);
    assert_eq!(s_p2.channels[0].last().unwrap()[1], 22.0);
    assert_eq!(s2_p1.channels[0].last().unwrap()[1], 33.0);
}

#[test]
fn fxr_c_22_models_total_trace_budget_bounds_retained_memory() {
    let mut e = Engine::default();
    run(&mut e, "bdclose('all');");
    e.blocksim_registry_mut().live.set_total_trace_budget(4096);
    for name in ["fxr22_a", "fxr22_b", "fxr22_c"] {
        run(
            &mut e,
            &format!(
                "new_system('{name}');
                 add_block('simulink/Sources/Constant','{name}/C','Value','1:16');
                 add_block('simulink/Sinks/Scope','{name}/S');
                 add_line('{name}','C/1','S/1');
                 set_param('{name}','Solver','ode1','FixedStep','0.01','StopTime','1','SaveFormat','Array');
                 set_param('{name}','SimulationCommand','start');"
            ),
        );
    }
    let total = e.blocksim_registry_mut().live.total_retained_bytes();
    assert!(
        total <= 4096,
        "total retained trace bytes across loaded models must stay <= 4096, got {total}"
    );
    // The most recently run model should still have retained samples.
    let latest = e
        .blocksim_live("fxr22_c")
        .unwrap()
        .latest(0)
        .expect("active model retains newest samples");
    assert_eq!(latest.1.len(), 16);
}

#[test]
fn fxr_c_26_simulation_command_type_error_names_model() {
    let mut e = Engine::default();
    run(&mut e, "bdclose('all'); new_system('my_target_model');");
    let err = error(
        &mut e,
        "set_param('my_target_model','SimulationCommand',42);",
    );
    assert!(
        err.contains("my_target_model"),
        "expected SimulationCommand type error to identify model name; got: {err}"
    );
}
