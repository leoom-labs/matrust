//! Block simulation stage 3 piece g (engine half): Slider Gain, Manual Switch,
//! and live parameter tuning during a run (`Live` tune queue, applied between
//! major steps, written back to the Diagram after the run).
//! Expected values come from closed-form analytic formulas and the public
//! Simulink block reference pages.
use matrust::BlocksimExt;
use matrust::blocksim::live::{Status, Tune};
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

/// Runs `setup` then `SimulationCommand 'start'` on a worker thread.
/// When `start_paused` is true, sets `live.pause = true` before starting.
/// Returns `(start_result, engine_after_run, live)`.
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
    // Guard against leaving worker stuck if `interact` ended early.
    live.pause.store(false, Ordering::Release);
    worker.join().unwrap()
}

#[test]
fn slider_gain_matches_analytic_scalar_vector_and_validation() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('sg');
         add_block('simulink/Sources/Sine Wave','sg/Sin','Amplitude','2','Frequency','1');
         add_block('simulink/Math Operations/Slider Gain','sg/SG','Gain','1.5');
         add_block('simulink/Sinks/Out1','sg/Out');
         add_line('sg','Sin/1','SG/1');
         add_line('sg','SG/1','Out/1');
         set_param('sg','Solver','ode4','FixedStep','0.1','StopTime','1','SaveFormat','Array');
         out = sim('sg');",
    );
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout");
    assert_eq!(t.len(), 11);
    for (&ti, &yi) in t.iter().zip(&y) {
        let expected = 1.5 * 2.0 * ti.sin();
        assert!(
            (yi - expected).abs() < 1e-12,
            "t={ti}: got {yi}, want {expected}"
        );
    }

    // Vector Gain element-wise expansion against scalar Clock.
    run(
        &mut e,
        "bdclose('all'); new_system('sgv');
         add_block('simulink/Sources/Clock','sgv/Clock');
         add_block('simulink/Math Operations/Slider Gain','sgv/SG','Gain','[2 -3 0.5]');
         add_block('simulink/Sinks/Out1','sgv/Out');
         add_line('sgv','Clock/1','SG/1');
         add_line('sgv','SG/1','Out/1');
         set_param('sgv','Solver','ode4','FixedStep','0.5','StopTime','1','SaveFormat','Array');
         out = sim('sgv');",
    );
    let y = values(&mut e, "out.yout");
    // 3 time points (0, 0.5, 1) x 3 columns, column-major: col0=[0,1,2], col1=[0,-1.5,-3], col2=[0,0.25,0.5]
    let expected = [0.0, 1.0, 2.0, 0.0, -1.5, -3.0, 0.0, 0.25, 0.5];
    assert_eq!(y.len(), expected.len());
    for (got, want) in y.iter().zip(expected) {
        assert!((got - want).abs() < 1e-12, "got {got}, want {want}");
    }

    // Low > High is rejected cleanly at compile time (and setting Gain does not mask it).
    run(
        &mut e,
        "set_param('sgv/SG','Low','5','High','1','Gain','2');",
    );
    let err = error(&mut e, "sim('sgv');");
    assert!(err.contains("Low") && err.contains("High"), "{err}");
}

#[test]
fn slider_gain_set_param_widens_low_and_high_range() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('sgw');
         add_block('simulink/Sources/Constant','sgw/C','Value','3');
         add_block('simulink/Math Operations/Slider Gain','sgw/SG');
         add_block('simulink/Sinks/Out1','sgw/Out');
         add_line('sgw','C/1','SG/1');
         add_line('sgw','SG/1','Out/1');
         set_param('sgw','Solver','ode1','FixedStep','0.5','StopTime','1','SaveFormat','Array');",
    );
    assert_eq!(text(&mut e, "get_param('sgw/SG','Gain')"), "1");
    assert_eq!(text(&mut e, "get_param('sgw/SG','Low')"), "0");
    assert_eq!(text(&mut e, "get_param('sgw/SG','High')"), "2");

    // Gain above High widens High.
    run(&mut e, "set_param('sgw/SG','Gain','5');");
    assert_eq!(text(&mut e, "get_param('sgw/SG','Gain')"), "5");
    assert_eq!(text(&mut e, "get_param('sgw/SG','Low')"), "0");
    assert_eq!(text(&mut e, "get_param('sgw/SG','High')"), "5");

    // Gain below Low widens Low.
    run(&mut e, "set_param('sgw/SG','Gain','-2.5');");
    assert_eq!(text(&mut e, "get_param('sgw/SG','Gain')"), "-2.5");
    assert_eq!(text(&mut e, "get_param('sgw/SG','Low')"), "-2.5");
    assert_eq!(text(&mut e, "get_param('sgw/SG','High')"), "5");

    // Gain inside [Low, High] leaves bounds unchanged.
    run(&mut e, "set_param('sgw/SG','Gain','1.25');");
    assert_eq!(text(&mut e, "get_param('sgw/SG','Low')"), "-2.5");
    assert_eq!(text(&mut e, "get_param('sgw/SG','High')"), "5");

    // Simulation uses the updated Gain.
    run(&mut e, "out = sim('sgw');");
    let y = values(&mut e, "out.yout");
    for &yi in &y {
        assert!((yi - 3.75).abs() < 1e-12, "got {yi}, want 3.75");
    }

    // Vector Gain outside both ends widens both Low and High.
    run(&mut e, "set_param('sgw/SG','Gain','[-4 8]');");
    assert_eq!(text(&mut e, "get_param('sgw/SG','Low')"), "-4");
    assert_eq!(text(&mut e, "get_param('sgw/SG','High')"), "8");
}

#[test]
fn manual_switch_routes_top_and_bottom_inputs_without_zero_crossing() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('ms');
         add_block('simulink/Sources/Clock','ms/Top');
         add_block('simulink/Sources/Constant','ms/Bot','Value','-5');
         add_block('simulink/Signal Routing/Manual Switch','ms/MS');
         add_block('simulink/Sinks/Out1','ms/Out');
         add_line('ms','Top/1','MS/1');
         add_line('ms','Bot/1','MS/2');
         add_line('ms','MS/1','Out/1');
         set_param('ms','Solver','ode4','FixedStep','0.25','StopTime','1','SaveFormat','Array');",
    );
    // Default sw = '1' selects top input (Clock).
    assert_eq!(text(&mut e, "get_param('ms/MS','sw')"), "1");
    run(&mut e, "out1 = sim('ms');");
    let t = values(&mut e, "out1.tout");
    let y1 = values(&mut e, "out1.yout");
    assert_eq!(t.len(), 5);
    for (&ti, &yi) in t.iter().zip(&y1) {
        assert!((yi - ti).abs() < 1e-12, "sw='1' at t={ti}: got {yi}");
    }

    // sw = '0' selects bottom input (-5).
    run(&mut e, "set_param('ms/MS','sw','0'); out0 = sim('ms');");
    let y0 = values(&mut e, "out0.yout");
    for &yi in &y0 {
        assert!((yi - (-5.0)).abs() < 1e-12, "sw='0': got {yi}");
    }

    // Invalid sw setting is refused cleanly.
    run(&mut e, "set_param('ms/MS','sw','2');");
    let err = error(&mut e, "sim('ms');");
    assert!(err.contains("sw"), "{err}");
}

#[test]
fn live_tune_slider_gain_changes_output_at_next_major_step_and_writes_back() {
    const MODEL: &str = concat!(
        "bdclose('all'); new_system('lt_sg');",
        "add_block('simulink/Sources/Clock','lt_sg/Clock');",
        "add_block('simulink/Math Operations/Bias','lt_sg/Bias','Bias','1');",
        "add_block('simulink/Math Operations/Slider Gain','lt_sg/SG','Gain','1');",
        "add_block('simulink/Sinks/Out1','lt_sg/Out');",
        "add_block('simulink/Sinks/Scope','lt_sg/Scope');",
        "add_line('lt_sg','Clock/1','Bias/1');",
        "add_line('lt_sg','Bias/1','SG/1');",
        "add_line('lt_sg','SG/1','Out/1');",
        "add_line('lt_sg','SG/1','Scope/1');",
        "set_param('lt_sg','Solver','ode45','MaxStep','0.1','StopTime','1','SaveFormat','Array');"
    );
    let (res, mut e, live) = run_live_worker(MODEL, "lt_sg", true, |live| {
        // Variable-step runs step 0 (t = 0) before entering the main loop pause.
        wait_for("paused after step 0", || {
            live.status() == Status::Paused && live.latest(0).is_some_and(|(t, _)| t == 0.0)
        });
        // Tune Gain to 4 (also widens High from 2 -> 4 on write-back).
        live.tune_scalar("lt_sg/SG", "Gain", 4.0);
        live.pause.store(false, Ordering::Release);
    });
    res.unwrap();
    assert!(live.tune_errors().is_empty(), "{:?}", live.tune_errors());

    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout");
    assert!(t.len() >= 11, "expected >= 11 major steps, got {}", t.len());
    // Step 0 (t = 0.0): Gain was still 1 -> (0 + 1) * 1 = 1.
    assert!((t[0] - 0.0).abs() < 1e-12);
    assert!((y[0] - 1.0).abs() < 1e-12, "step 0 got {}", y[0]);
    // Step 1.. (t > 0): Gain = 4 -> (t + 1) * 4 from the very next major step on.
    assert!(t[1] > 0.0);
    for k in 1..t.len() {
        let expected = (t[k] + 1.0) * 4.0;
        assert!(
            (y[k] - expected).abs() < 1e-12,
            "step {k} at t={}: got {}, want {expected}",
            t[k],
            y[k]
        );
    }
    // Final tuned value written back to Diagram and High widened to 4.
    assert_eq!(text(&mut e, "get_param('lt_sg/SG','Gain')"), "4");
    assert_eq!(text(&mut e, "get_param('lt_sg/SG','High')"), "4");
}

#[test]
fn live_tune_manual_switch_toggles_at_next_major_step_and_writes_back() {
    const MODEL: &str = concat!(
        "bdclose('all'); new_system('lt_ms');",
        "add_block('simulink/Sources/Constant','lt_ms/Top','Value','10');",
        "add_block('simulink/Sources/Constant','lt_ms/Bot','Value','-7');",
        "add_block('simulink/Signal Routing/Manual Switch','lt_ms/MS');",
        "add_block('simulink/Sinks/Out1','lt_ms/Out');",
        "add_block('simulink/Sinks/Scope','lt_ms/Scope');",
        "add_line('lt_ms','Top/1','MS/1');",
        "add_line('lt_ms','Bot/1','MS/2');",
        "add_line('lt_ms','MS/1','Out/1');",
        "add_line('lt_ms','MS/1','Scope/1');",
        "set_param('lt_ms','Solver','ode45','MaxStep','0.1','StopTime','1','SaveFormat','Array');"
    );
    let (res, mut e, live) = run_live_worker(MODEL, "lt_ms", true, |live| {
        wait_for("paused after step 0", || {
            live.status() == Status::Paused
                && live.latest(0).is_some_and(|(t, v)| t == 0.0 && v == [10.0])
        });
        live.queue_tune(Tune::text("lt_ms/MS", "sw", "0"));
        live.pause.store(false, Ordering::Release);
    });
    res.unwrap();
    assert!(live.tune_errors().is_empty(), "{:?}", live.tune_errors());

    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout");
    assert!(t.len() >= 11, "expected >= 11 major steps, got {}", t.len());
    assert!((y[0] - 10.0).abs() < 1e-12, "step 0 got {}", y[0]);
    for k in 1..t.len() {
        assert!(
            (y[k] - (-7.0)).abs() < 1e-12,
            "step {k} at t={}: got {}, want -7",
            t[k],
            y[k]
        );
    }
    assert_eq!(text(&mut e, "get_param('lt_ms/MS','sw')"), "0");
}

#[test]
fn live_tune_gain_and_constant_on_variable_step_ode45_and_write_back() {
    // Constant(1) -> Gain(2) -> Integrator(0) -> Out1:
    // Start paused at t = 0, tune Constant -> 3 and Gain -> 4 before step 1.
    // Derivative over [0, 1] becomes 3 * 4 = 12, so x(1) == 12.
    const MODEL: &str = concat!(
        "bdclose('all'); new_system('lt_vs');",
        "add_block('simulink/Sources/Constant','lt_vs/C','Value','1');",
        "add_block('simulink/Math Operations/Gain','lt_vs/G','Gain','2');",
        "add_block('simulink/Continuous/Integrator','lt_vs/I');",
        "add_block('simulink/Sinks/Out1','lt_vs/Out');",
        "add_block('simulink/Sinks/Scope','lt_vs/Scope');",
        "add_line('lt_vs','C/1','G/1');",
        "add_line('lt_vs','G/1','I/1');",
        "add_line('lt_vs','I/1','Out/1');",
        "add_line('lt_vs','I/1','Scope/1');",
        "set_param('lt_vs','Solver','ode45','MaxStep','0.1','StopTime','1','SaveFormat','Array');"
    );
    let (res, mut e, live) = run_live_worker(MODEL, "lt_vs", true, |live| {
        wait_for("paused after t=0", || {
            live.status() == Status::Paused && live.latest(0).is_some_and(|(t, _)| t == 0.0)
        });
        live.tune_scalar("lt_vs/C", "Value", 3.0);
        live.tune_scalar("lt_vs/G", "Gain", 4.0);
        live.pause.store(false, Ordering::Release);
    });
    res.unwrap();
    assert!(live.tune_errors().is_empty(), "{:?}", live.tune_errors());

    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout");
    assert!(t.len() >= 10);
    for (&ti, &yi) in t.iter().zip(&y) {
        let expected = 12.0 * ti;
        assert!(
            (yi - expected).abs() < 1e-8,
            "t={ti}: got {yi}, want {expected}"
        );
    }
    assert_eq!(text(&mut e, "get_param('lt_vs/C','Value')"), "3");
    assert_eq!(text(&mut e, "get_param('lt_vs/G','Gain')"), "4");
}

#[test]
fn live_tune_refuses_non_tunable_params_and_size_changes_without_aborting() {
    const MODEL: &str = concat!(
        "bdclose('all'); new_system('lt_bad');",
        "add_block('simulink/Sources/Constant','lt_bad/C','Value','1');",
        "add_block('simulink/Math Operations/Gain','lt_bad/G','Gain','2');",
        "add_block('simulink/Math Operations/Slider Gain','lt_bad/SG','Gain','1');",
        "add_block('simulink/Continuous/Integrator','lt_bad/I');",
        "add_block('simulink/Sinks/Out1','lt_bad/Out');",
        "add_block('simulink/Sinks/Scope','lt_bad/Scope');",
        "add_line('lt_bad','C/1','G/1');",
        "add_line('lt_bad','G/1','SG/1');",
        "add_line('lt_bad','SG/1','I/1');",
        "add_line('lt_bad','I/1','Out/1');",
        "add_line('lt_bad','I/1','Scope/1');",
        "set_param('lt_bad','Solver','ode45','MaxStep','0.1','StopTime','1','SaveFormat','Array');"
    );
    let (res, mut e, live) = run_live_worker(MODEL, "lt_bad", true, |live| {
        wait_for("paused after step 0", || {
            live.status() == Status::Paused && live.latest(0).is_some_and(|(t, _)| t == 0.0)
        });
        // Non-tunable parameters on tunable and non-tunable blocks:
        live.tune("lt_bad/G", "SampleTime", "0.2");
        live.tune("lt_bad/SG", "Low", "-5");
        live.tune("lt_bad/I", "InitialCondition", "9");
        // Size changes on tunable parameters:
        live.tune("lt_bad/G", "Gain", "[2 3]");
        live.tune("lt_bad/C", "Value", "[1 2]");
        live.pause.store(false, Ordering::Release);
    });
    res.unwrap();

    let errs = live.tune_errors();
    assert_eq!(errs.len(), 5, "expected 5 refused tune errors: {errs:?}");
    assert!(errs[0].contains("SampleTime"), "{}", errs[0]);
    assert!(errs[1].contains("Low"), "{}", errs[1]);
    assert!(errs[2].contains("InitialCondition"), "{}", errs[2]);
    assert!(errs[3].contains("size"), "{}", errs[3]);
    assert!(errs[4].contains("size"), "{}", errs[4]);

    // Simulation kept exact original values: integral of 2 from 0 to t is 2*t.
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout");
    for (&ti, &yi) in t.iter().zip(&y) {
        assert!((yi - 2.0 * ti).abs() < 1e-8, "t={ti}: got {yi}");
    }
    // Refused tunes were not written back to Diagram.
    assert_eq!(text(&mut e, "get_param('lt_bad/G','Gain')"), "2");
    assert_eq!(text(&mut e, "get_param('lt_bad/C','Value')"), "1");
    assert_eq!(text(&mut e, "get_param('lt_bad/SG','Low')"), "0");
    assert_eq!(
        text(&mut e, "get_param('lt_bad/I','InitialCondition')"),
        "0"
    );
}

#[test]
fn live_tune_active_unpaused_fixed_step_run_switches_mid_stream() {
    const MODEL: &str = concat!(
        "bdclose('all'); new_system('lt_act');",
        "add_block('simulink/Sources/Constant','lt_act/C','Value','1');",
        "add_block('simulink/Math Operations/Slider Gain','lt_act/SG','Gain','1');",
        "add_block('simulink/Sinks/Out1','lt_act/Out');",
        "add_block('simulink/Sinks/Scope','lt_act/Scope');",
        "add_line('lt_act','C/1','SG/1');",
        "add_line('lt_act','SG/1','Out/1');",
        "add_line('lt_act','SG/1','Scope/1');",
        "set_param('lt_act','Solver','ode1','FixedStep','1e-3','StopTime','2000','SaveFormat','Array');"
    );
    let mut t_before = 0.0;
    let (res, mut e, live) = run_live_worker(MODEL, "lt_act", false, |live| {
        wait_for("running with initial gain 1", || {
            live.status() == Status::Running
                && live
                    .latest(0)
                    .is_some_and(|(t, v)| t > 0.0 && (v[0] - 1.0).abs() < 1e-12)
        });
        t_before = live.time();
        live.tune_scalar("lt_act/SG", "Gain", 3.5);
        wait_for("scope trace reflects tuned gain 3.5", || {
            live.latest(0)
                .is_some_and(|(_, v)| (v[0] - 3.5).abs() < 1e-12)
        });
        live.stop.store(true, Ordering::Release);
    });
    res.unwrap();
    assert!(live.tune_errors().is_empty(), "{:?}", live.tune_errors());

    // Check full logged signal (out.tout, out.yout): clean transition from 1.0 to 3.5
    // at a major step strictly after t_before.
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout");
    let first_new = y
        .iter()
        .position(|&v| (v - 3.5).abs() < 1e-12)
        .expect("tuned value 3.5 in out.yout");
    assert!(first_new > 0, "must have samples before the live tune");
    assert!(
        t[first_new] >= t_before,
        "transition at t={} must not precede tune time {t_before}",
        t[first_new]
    );
    for &v in &y[..first_new] {
        assert!((v - 1.0).abs() < 1e-12, "pre-tune sample {v} != 1.0");
    }
    for &v in &y[first_new..] {
        assert!((v - 3.5).abs() < 1e-12, "post-tune sample {v} != 3.5");
    }
    assert_eq!(text(&mut e, "get_param('lt_act/SG','Gain')"), "3.5");
    assert_eq!(text(&mut e, "get_param('lt_act/SG','High')"), "3.5");
}
