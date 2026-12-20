//! Block simulation stage 3 piece a: run control from MATLAB
//! (set_param(m,'SimulationCommand',...), get_param SimulationStatus and
//! SimulationTime), the shared Live view a second thread reads and pauses
//! or stops, and the value a Display block shows after a run. Expected
//! values come from the engine's own headless `sim` (the same model run by
//! `sim(m)`) and from the closed form of the models (a Clock is t, a
//! Constant is its value).
use matrust::BlocksimExt;
use matrust::blocksim::live::Status;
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

/// Asserts that a MATLAB condition holds.
fn holds(e: &mut Engine, condition: &str) {
    run(e, &format!("ok__ = double(all({condition}));"));
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

fn values(e: &mut Engine, expression: &str) -> Vec<f64> {
    run(e, &format!("value__ = double({expression});"));
    match e.array("value__") {
        Some(Array::Numeric(m)) => m.data().to_vec(),
        other => panic!("{expression} is not numeric ({other:?})"),
    }
}

/// Model m: Clock -> Gain 2 -> Integrator -> Out1 (y = t^2), Clock ->
/// Scope, Constant 3 -> Display, fixed step 0.1 to 1 (ode4), outputs as
/// arrays.
fn small(e: &mut Engine) {
    run(
        e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Gain','m/G','Gain','2');
         add_block('simulink/Continuous/Integrator','m/I');
         add_block('simulink/Sinks/Out1','m/y');
         add_block('simulink/Sinks/Scope','m/Scope');
         add_block('simulink/Sources/Constant','m/C','Value','3');
         add_block('simulink/Sinks/Display','m/D');
         add_line('m','Clock/1','G/1'); add_line('m','G/1','I/1');
         add_line('m','I/1','y/1'); add_line('m','Clock/1','Scope/1');
         add_line('m','C/1','D/1');
         set_param('m','Solver','ode4','FixedStep','0.1','StopTime','1','SaveFormat','Array');",
    );
}

/// Runs `setup` then SimulationCommand 'start' on model `model` on a second
/// thread (its own engine); gives the model's Live to `watch` on this thread
/// while it runs, then returns the start result and `report` (evaluated on
/// the worker engine after the run).
fn on_worker(
    setup: &'static str,
    model: &'static str,
    report: &'static str,
    watch: impl FnOnce(&matrust::blocksim::live::Live),
) -> (Result<(), String>, Vec<f64>) {
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut e = Engine::default();
        run(&mut e, setup);
        tx.send(e.blocksim_live(model).unwrap()).unwrap();
        let result = e
            .execute(&format!(
                "set_param('{model}','SimulationCommand','start');"
            ))
            .map(|_| ())
            .map_err(|err| err.to_string());
        let got = if result.is_ok() {
            values(&mut e, report)
        } else {
            Vec::new()
        };
        (result, got)
    });
    let live = rx.recv().unwrap();
    watch(&live);
    // Never leave the worker paused or running on a failed watch.
    live.pause.store(false, Ordering::Release);
    live.stop.store(true, Ordering::Release);
    worker.join().unwrap()
}

/// Waits (at most 60 s) until `ready` holds.
fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Pauses a running model, checks that its time holds while paused, then
/// continues and checks that the time moves on again.
fn pause_and_continue(live: &matrust::blocksim::live::Live) {
    wait_for("running", || {
        live.status() == Status::Running && live.time() > 0.
    });
    live.pause.store(true, Ordering::Release);
    assert_eq!(live.status(), Status::Paused);
    // Let the solver reach its wait, then the time must hold.
    std::thread::sleep(Duration::from_millis(50));
    let held = live.time();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(live.time(), held, "time moved while paused");
    assert_eq!(live.status(), Status::Paused);
    live.pause.store(false, Ordering::Release);
    wait_for("time after continue", || live.time() > held);
    assert_eq!(live.status(), Status::Running);
}

/// A long fixed-step run of a Clock into a Scope (about 2e6 steps).
const LONG_FIXED: &str = concat!(
    "bdclose('all'); new_system('long');",
    "add_block('simulink/Sources/Clock','long/Clock');",
    "add_block('simulink/Sinks/Scope','long/Scope');",
    "add_line('long','Clock/1','Scope/1');",
    "set_param('long','StopTime','2000','Solver','ode1','FixedStep','1e-3');"
);

// ------------------------------------------------- SimulationCommand / status

#[test]
fn simulation_status_is_stopped_before_and_after_a_headless_start() {
    let mut e = Engine::default();
    small(&mut e);
    holds(
        &mut e,
        "strcmp(get_param('m','SimulationStatus'),'stopped')",
    );
    holds(&mut e, "get_param('m','SimulationTime') == 0");
    run(&mut e, "set_param('m','SimulationCommand','start');");
    holds(
        &mut e,
        "strcmp(get_param('m','SimulationStatus'),'stopped')",
    );
    // The Live keeps the time of the last major step: the stop time.
    holds(&mut e, "get_param('m','SimulationTime') == 1");
    holds(
        &mut e,
        "isfield(get_param('m','ObjectParameters'),'SimulationStatus')",
    );
    let err = error(&mut e, "set_param('m','SimulationStatus','running');");
    assert!(err.contains("read-only"), "{err}");
}

#[test]
fn simulation_command_start_leaves_out_like_sim() {
    let mut e = Engine::default();
    small(&mut e);
    run(&mut e, "ref = sim('m'); clear out;");
    run(&mut e, "set_param('m','SimulationCommand','start');");
    holds(&mut e, "exist('out','var') == 1");
    holds(&mut e, "isequal(out.tout, ref.tout)");
    holds(&mut e, "isequal(out.yout, ref.yout)");
    // y = t^2 from the Integrator of 2 t (ode4 is exact on a quadratic).
    let t = values(&mut e, "out.tout");
    let y = values(&mut e, "out.yout");
    assert_eq!(t.len(), 11);
    for (t, y) in t.iter().zip(&y) {
        assert!((y - t * t).abs() < 1e-12, "y({t}) = {y}");
    }
    // The command name is case-insensitive, like set_param names.
    run(
        &mut e,
        "clear out; set_param('m','SimulationCommand','Start');",
    );
    holds(&mut e, "exist('out','var') == 1");
}

#[test]
fn simulation_command_start_follows_return_workspace_outputs_off() {
    let mut e = Engine::default();
    small(&mut e);
    run(
        &mut e,
        "set_param('m','ReturnWorkspaceOutputs','off');
         clear out tout yout;
         set_param('m','SimulationCommand','start');",
    );
    holds(&mut e, "exist('out','var') == 0");
    holds(&mut e, "abs(yout - tout.^2) <= 1e-12");
    holds(&mut e, "numel(tout) == 11");
}

#[test]
fn simulation_command_pause_and_continue_need_a_running_model() {
    let mut e = Engine::default();
    small(&mut e);
    let err = error(&mut e, "set_param('m','SimulationCommand','pause');");
    assert!(
        err.contains("not running") && err.contains("'stopped'"),
        "{err}"
    );
    let err = error(&mut e, "set_param('m','SimulationCommand','continue');");
    assert!(err.contains("not running") && err.contains("'m'"), "{err}");
    // Stopping a stopped model does nothing.
    run(&mut e, "set_param('m','SimulationCommand','stop');");
    holds(
        &mut e,
        "strcmp(get_param('m','SimulationStatus'),'stopped')",
    );
}

#[test]
fn simulation_command_update_checks_like_sim_without_running() {
    let mut e = Engine::default();
    small(&mut e);
    run(
        &mut e,
        "clear out; set_param('m','SimulationCommand','update');",
    );
    holds(&mut e, "exist('out','var') == 0");
    run(&mut e, "set_param('m/G','Gain','nosuchvariable');");
    let from_sim = error(&mut e, "sim('m');");
    let from_update = error(&mut e, "set_param('m','SimulationCommand','update');");
    assert_eq!(from_update, from_sim);
    let from_start = error(&mut e, "set_param('m','SimulationCommand','start');");
    assert_eq!(from_start, from_sim);
    holds(
        &mut e,
        "strcmp(get_param('m','SimulationStatus'),'stopped')",
    );
}

#[test]
fn simulation_command_rejects_unknown_commands_and_blocks() {
    let mut e = Engine::default();
    small(&mut e);
    let err = error(&mut e, "set_param('m','SimulationCommand','step');");
    assert!(err.contains("invalid SimulationCommand 'step'"), "{err}");
    let err = error(&mut e, "set_param('m','SimulationCommand',3);");
    assert!(err.contains("character vector"), "{err}");
    let err = error(&mut e, "set_param('m/G','SimulationCommand','start');");
    assert!(err.contains("block diagram"), "{err}");
    let err = error(
        &mut e,
        "set_param('m','SimulationCommand','WriteDataLogs');",
    );
    assert!(err.contains("not supported yet"), "{err}");
}

#[test]
fn simulation_command_update_rejects_a_bad_block_start() {
    // 'update' runs the block-start validation a run makes before its
    // first step, so a Bias whose width does not match its input is
    // rejected exactly as sim rejects it.
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','[1 2 3]');
         add_block('simulink/Math Operations/Bias','m/B','Bias','[4 5]');
         add_line('m','C/1','B/1');",
    );
    let from_sim = error(&mut e, "sim('m');");
    let from_update = error(&mut e, "set_param('m','SimulationCommand','update');");
    assert_eq!(from_update, from_sim);
    assert!(
        from_update.contains("m/B") && from_update.contains("width"),
        "{from_update}"
    );
}

#[test]
fn simulation_command_start_with_a_callback_that_closes_the_model() {
    // A dialog function of the run closes the model: the pair after the
    // SimulationCommand must report the closed model, not panic on the
    // stale diagram index (or edit whatever model now sits at it).
    // The dialog value is an expression, so the side effect lives in a
    // function file on the path.
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("closer.m"),
        "function v=closer\nbdclose('m');\nv=3;\nend\n",
    )
    .unwrap();
    let mut e = Engine::default();
    e.set_function_directory(folder.path()).unwrap();
    small(&mut e);
    run(&mut e, "set_param('m/C','Value','closer');");
    let err = error(
        &mut e,
        "set_param('m','SimulationCommand','start','StopTime','2');",
    );
    assert!(err.contains("was closed"), "{err}");
    // The start itself ran to its own stop time and left its output.
    holds(&mut e, "exist('out','var') == 1");
    holds(&mut e, "out.tout(end) == 1");
}

// ------------------------------------------------------------------- Live

#[test]
fn live_traces_follow_scope_display_and_logged_signals() {
    let mut e = Engine::default();
    small(&mut e);
    run(
        &mut e,
        "ph = get_param('m/I','PortHandles'); set_param(ph.Outport(1),'DataLogging','on');",
    );
    let live = e.blocksim_live("m").unwrap();
    assert_eq!(live.status(), Status::Stopped);
    run(&mut e, "set_param('m','SimulationCommand','start');");
    let names: Vec<_> = live
        .snapshot()
        .into_iter()
        .map(|t| (t.name, t.kind))
        .collect();
    assert_eq!(
        names,
        [
            ("m/Scope".to_string(), "Scope".to_string()),
            ("m/D".to_string(), "Display".to_string()),
            ("m/I:1".to_string(), "Logged".to_string()),
        ]
    );
    let traces = live.snapshot();
    // Scope: the Clock at every major step.
    let scope = &traces[0];
    assert_eq!(scope.width, 1);
    assert_eq!(scope.t.len(), 11);
    for (t, v) in scope.t.iter().zip(&scope.values) {
        assert!((t - v).abs() < 1e-12);
    }
    let i = live.trace_index("m/D").unwrap();
    assert_eq!(live.latest(i), Some((1., vec![3.])));
    // The logged Integrator output is t^2.
    let (t, v) = live.latest(2).unwrap();
    assert_eq!(t, 1.);
    assert!((v[0] - 1.).abs() < 1e-12);
}

#[test]
fn live_ring_keeps_the_newest_samples() {
    let mut e = Engine::default();
    small(&mut e);
    run(&mut e, "set_param('m','StopTime','10');");
    let live = e.blocksim_live("m").unwrap();
    assert_eq!(live.capacity(), matrust::blocksim::live::DEFAULT_CAPACITY);
    live.set_capacity(7);
    run(&mut e, "set_param('m','SimulationCommand','start');");
    let scope = &live.snapshot()[0];
    // 101 major steps, the newest 7 kept: t = 9.4 .. 10.
    assert_eq!(scope.t.len(), 7);
    assert_eq!(scope.values.len(), 7);
    let want: Vec<f64> = (94..=100).map(|k| k as f64 / 10.).collect();
    for (got, want) in scope.t.iter().zip(&want) {
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
    }
    // A plain sim does not touch the Live.
    live.set_capacity(3);
    run(&mut e, "set_param('m','StopTime','1'); out = sim('m');");
    assert_eq!(live.snapshot()[0].t.len(), 7);
}

#[test]
fn live_stop_from_a_second_thread_keeps_what_was_logged() {
    let setup = concat!(
        "bdclose('all'); new_system('long');",
        "add_block('simulink/Sources/Clock','long/Clock');",
        "add_block('simulink/Continuous/Integrator','long/I');",
        "add_block('simulink/Sinks/Scope','long/Scope');",
        "add_block('simulink/Sinks/Out1','long/y');",
        "add_line('long','Clock/1','I/1'); add_line('long','I/1','Scope/1');",
        "add_line('long','I/1','y/1');",
        "set_param('long','SaveFormat','Array','StopTime','2000',",
        "'Solver','ode1','FixedStep','1e-3');"
    );
    let mut stopped_at = 0.;
    let (result, got) = on_worker(setup, "long", "[out.tout(end), numel(out.tout)]", |live| {
        wait_for("running", || {
            live.status() == Status::Running && live.time() > 0.5
        });
        live.stop.store(true, Ordering::Release);
        wait_for("stopped", || live.status() == Status::Stopped);
        stopped_at = live.time();
    });
    result.unwrap();
    // The run ended early, at the last major step it took, and the output
    // holds every step up to there.
    assert!(got[0] < 2000. && got[0] >= 0.5, "{got:?}");
    assert!((got[0] - stopped_at).abs() < 1e-9);
    assert_eq!(got[1], (got[0] / 1e-3).round() + 1.);
}

#[test]
fn live_cancel_from_a_second_thread_fails_the_run() {
    let setup = concat!(
        "bdclose('all'); new_system('long');",
        "add_block('simulink/Sources/Clock','long/Clock');",
        "add_block('simulink/Sinks/Scope','long/Scope');",
        "add_line('long','Clock/1','Scope/1');",
        "set_param('long','StopTime','2000','Solver','ode1','FixedStep','1e-3');"
    );
    let (result, _) = on_worker(setup, "long", "0", |live| {
        wait_for("running", || live.time() > 0.5);
        live.cancel.store(true, Ordering::Release);
        wait_for("stopped", || live.status() == Status::Stopped);
    });
    let err = result.unwrap_err();
    assert!(err.contains("cancel"), "{err}");
}

#[test]
fn live_stop_ends_a_variable_step_run_within_one_step() {
    // Between two break points the variable-step solver takes many major
    // steps inside one integrate call; a stop must end the run after the
    // current major step, not at the next call boundary.
    let setup = concat!(
        "bdclose('all'); new_system('long');",
        "add_block('simulink/Sources/Sine Wave','long/S');",
        "add_block('simulink/Continuous/Integrator','long/I');",
        "add_block('simulink/Sinks/Scope','long/Scope');",
        "add_line('long','S/1','I/1'); add_line('long','I/1','Scope/1');",
        "set_param('long','StopTime','2000','Solver','ode45','MaxStep','1e-3');"
    );
    let mut stopped_at = 0.;
    let (result, got) = on_worker(setup, "long", "out.tout(end)", |live| {
        wait_for("running", || {
            live.status() == Status::Running && live.time() > 0.5
        });
        let asked_at = live.time();
        live.stop.store(true, Ordering::Release);
        wait_for("stopped", || live.status() == Status::Stopped);
        stopped_at = live.time();
        // Within a few MaxStep (1e-3) of where the stop was asked; the
        // next integrate-call boundary would be up to a segment away.
        assert!(
            stopped_at - asked_at <= 5e-3,
            "the run went {} s past the stop",
            stopped_at - asked_at
        );
    });
    result.unwrap();
    assert!(got[0] < 2000., "the run ended early: {got:?}");
    assert!((got[0] - stopped_at).abs() < 1e-9);
}

#[test]
fn live_stop_raised_while_initializing_ends_the_run() {
    // A stop raised while the status is still initializing must not be
    // discarded when the compiled model replaces the traces: the run ends
    // at once. The Constant's value makes the initializing phase (the
    // dialog evaluation) long enough to catch.
    let setup = concat!(
        "bdclose('all'); new_system('long');",
        "add_block('simulink/Sources/Clock','long/Clock');",
        "add_block('simulink/Sinks/Scope','long/Scope');",
        "add_block('simulink/Sources/Constant','long/C','Value','sum(sqrt(1:2e6))');",
        "add_block('simulink/Sinks/Display','long/D');",
        "add_line('long','Clock/1','Scope/1');",
        "add_line('long','C/1','D/1');",
        "set_param('long','StopTime','2000','Solver','ode1','FixedStep','1e-3');"
    );
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut e = Engine::default();
        run(&mut e, setup);
        let live = e.blocksim_live("long").unwrap();
        tx.send(live).unwrap();
        // Give the watcher time to spin before the run is advertised.
        std::thread::sleep(Duration::from_millis(50));
        let result = e
            .execute("set_param('long','SimulationCommand','start');")
            .map(|_| ())
            .map_err(|err| err.to_string());
        let tout = if result.is_ok() {
            values(&mut e, "out.tout")
        } else {
            Vec::new()
        };
        (result, tout)
    });
    let live = rx.recv().unwrap();
    // Catch the run while it is still initializing (before its dialogs
    // were evaluated); the spin starts before the worker leaves its
    // sleep, so the transition is seen. A miss under load still stops
    // the run from the solver loop, which the old code also honoured.
    let start = Instant::now();
    while live.status() == Status::Stopped {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the run never began"
        );
    }
    live.stop.store(true, Ordering::Release);
    let (result, tout) = worker.join().unwrap();
    result.unwrap();
    // The stop was raised before the first step: the run ends at the
    // initial point (a stop landing later still ends the run early).
    assert!(
        tout.last().copied().unwrap_or(2000.) < 1900.,
        "the stop was discarded: {tout:?}"
    );
    assert_eq!(tout[0], 0.);
    assert_eq!(live.status(), Status::Stopped);
}

#[test]
fn live_ring_bounds_its_bytes_on_a_wide_signal() {
    // A wide signal fills the 20 000-sample capacity long before it is
    // reached, so the rings also share a byte budget: the oldest samples
    // are dropped and the newest stay.
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('wide');
         add_block('simulink/Sources/Constant','wide/C','Value','1:1e5');
         add_block('simulink/Sinks/Scope','wide/S');
         add_line('wide','C/1','S/1');
         set_param('wide','Solver','ode1','FixedStep','1e-3','StopTime','0.04');",
    );
    let live = e.blocksim_live("wide").unwrap();
    assert_eq!(
        live.trace_budget(),
        matrust::blocksim::live::DEFAULT_TRACE_BYTES
    );
    live.set_trace_budget(8 * 1024 * 1024);
    run(&mut e, "set_param('wide','SimulationCommand','start');");
    let scope = &live.snapshot()[0];
    assert_eq!(scope.width, 100_000);
    // 41 pushes of 8 bytes x 100 001; 8 MiB keeps 10 of them.
    assert!(
        (8..=11).contains(&scope.t.len()),
        "kept {} samples",
        scope.t.len()
    );
    assert_eq!(scope.values.len(), scope.t.len() * scope.width);
    assert!(scope.t.len() * (1 + scope.width) * 8 <= 8 * 1024 * 1024);
    assert!((scope.t.back().copied().unwrap() - 0.04).abs() < 1e-9);
}

// ------------------------------------------------------------------ pause

#[test]
fn pause_from_a_second_thread_holds_a_fixed_step_run() {
    let setup = concat!(
        "bdclose('all'); new_system('long');",
        "add_block('simulink/Sources/Clock','long/Clock');",
        "add_block('simulink/Continuous/Integrator','long/I');",
        "add_block('simulink/Sinks/Scope','long/Scope');",
        "add_line('long','Clock/1','I/1'); add_line('long','I/1','Scope/1');",
        "set_param('long','StopTime','2000','Solver','ode4','FixedStep','1e-3');"
    );
    let (result, got) = on_worker(setup, "long", "out.tout(end)", pause_and_continue);
    result.unwrap();
    assert!(got[0] < 2000., "the stop request ended the run: {got:?}");
}

#[test]
fn pause_from_a_second_thread_holds_a_variable_step_run() {
    let setup = concat!(
        "bdclose('all'); new_system('long');",
        "add_block('simulink/Sources/Sine Wave','long/S');",
        "add_block('simulink/Continuous/Integrator','long/I');",
        "add_block('simulink/Sinks/Scope','long/Scope');",
        "add_line('long','S/1','I/1'); add_line('long','I/1','Scope/1');",
        "set_param('long','StopTime','2000','Solver','ode45','MaxStep','1e-3');"
    );
    let (result, got) = on_worker(setup, "long", "out.tout(end)", pause_and_continue);
    result.unwrap();
    assert!(got[0] < 2000., "{got:?}");
}

#[test]
fn pause_set_before_start_holds_the_run_at_its_start_time() {
    let setup = concat!(
        "bdclose('all'); new_system('long');",
        "add_block('simulink/Sources/Clock','long/Clock');",
        "add_block('simulink/Sinks/Scope','long/Scope');",
        "add_line('long','Clock/1','Scope/1');",
        "set_param('long','StartTime','2','StopTime','3','Solver','ode1','FixedStep','0.5');"
    );
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut e = Engine::default();
        run(&mut e, setup);
        let live = e.blocksim_live("long").unwrap();
        live.pause.store(true, Ordering::Release);
        tx.send(live).unwrap();
        run(&mut e, "set_param('long','SimulationCommand','start');");
        values(&mut e, "out.tout")
    });
    let live = rx.recv().unwrap();
    wait_for("paused", || live.status() == Status::Paused);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(live.time(), 2.);
    assert!(live.snapshot()[0].t.is_empty());
    live.pause.store(false, Ordering::Release);
    let tout = worker.join().unwrap();
    assert_eq!(tout, [2., 2.5, 3.]);
    assert_eq!(live.status(), Status::Stopped);
    assert_eq!(live.time(), 3.);
}

#[test]
fn pause_stop_while_paused_ends_the_run() {
    // A run that is stopped while it is paused must end after the current
    // major step, not hang on the pause wait.
    let mut stopped_at = 0.;
    let (result, got) = on_worker(LONG_FIXED, "long", "out.tout(end)", |live| {
        wait_for("running", || {
            live.status() == Status::Running && live.time() > 0.5
        });
        live.pause.store(true, Ordering::Release);
        wait_for("paused", || live.status() == Status::Paused);
        std::thread::sleep(Duration::from_millis(100));
        let held = live.time();
        live.stop.store(true, Ordering::Release);
        wait_for("stopped", || live.status() == Status::Stopped);
        stopped_at = live.time();
        assert_eq!(stopped_at, held, "a step ran after the stop");
    });
    result.unwrap();
    assert!(got[0] < 2000., "the run ended early: {got:?}");
    assert!((got[0] - stopped_at).abs() < 1e-9);
}

#[test]
fn pause_is_cleared_when_a_cancelled_paused_run_restarts() {
    // Cancelling (Ctrl-C) a paused run must clear `pause` on the reused
    // Live: the next synchronous start may not wait on it forever.
    let (tx, rx) = mpsc::channel();
    let (go, proceed) = mpsc::channel::<()>();
    let worker = std::thread::spawn(move || {
        let mut e = Engine::default();
        run(&mut e, LONG_FIXED);
        let live = e.blocksim_live("long").unwrap();
        tx.send(live).unwrap();
        let first = e
            .execute("set_param('long','SimulationCommand','start');")
            .map(|_| ())
            .map_err(|err| err.to_string());
        proceed.recv().unwrap();
        let second = e
            .execute("set_param('long','SimulationCommand','start');")
            .map(|_| ())
            .map_err(|err| err.to_string());
        let end = if second.is_ok() {
            values(&mut e, "out.tout(end)")
        } else {
            Vec::new()
        };
        (first, second, end)
    });
    let live = rx.recv().unwrap();
    wait_for("running", || {
        live.status() == Status::Running && live.time() > 0.5
    });
    live.pause.store(true, Ordering::Release);
    wait_for("paused", || live.status() == Status::Paused);
    let held = live.time();
    live.cancel.store(true, Ordering::Release);
    wait_for("stopped and unpaused", || {
        live.status() == Status::Stopped && !live.pause.load(Ordering::Acquire)
    });
    go.send(()).unwrap();
    // The second start runs past the point where the first was cancelled;
    // a stale pause would hold it at the start time.
    wait_for("second run past the cancelled time", || live.time() > held);
    live.stop.store(true, Ordering::Release);
    let (first, second, end) = worker.join().unwrap();
    assert!(first.unwrap_err().contains("cancel"));
    second.unwrap();
    assert!(end[0] < 2000., "{end:?}");
}

// ---------------------------------------------------------------- Display

#[test]
fn display_value_is_readable_after_sim() {
    let mut e = Engine::default();
    small(&mut e);
    holds(&mut e, "isempty(get_param('m/D','DisplayedValue'))");
    run(&mut e, "out = sim('m');");
    holds(&mut e, "get_param('m/D','DisplayedValue') == 3");
    run(
        &mut e,
        "set_param('m/C','Value','[1 -2 4]'); out = sim('m');",
    );
    holds(
        &mut e,
        "isequal(get_param('m/D','DisplayedValue'), [1 -2 4])",
    );
    // Other blocks have no such parameter.
    let err = error(&mut e, "get_param('m/G','DisplayedValue');");
    assert!(err.contains("DisplayedValue"), "{err}");
}

#[test]
fn display_value_follows_decimation_and_subsystems() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Sinks/Display','m/D','Decimation','3');
         add_block('simulink/Ports & Subsystems/Subsystem','m/Sub');
         add_block('simulink/Sinks/Display','m/Sub/D2');
         add_line('m/Sub','In1/1','D2/1');
         add_line('m','Clock/1','D/1'); add_line('m','Clock/1','Sub/1');
         set_param('m','Solver','ode1','FixedStep','1','StopTime','10');
         set_param('m','SimulationCommand','start');",
    );
    // Hits at t = 0, 1, ..., 10; with decimation 3 it shows t = 9.
    holds(&mut e, "get_param('m/D','DisplayedValue') == 9");
    holds(&mut e, "get_param('m/Sub/D2','DisplayedValue') == 10");
}

#[test]
fn display_value_of_a_display_inside_an_enabled_subsystem() {
    // A conditional subsystem wraps its blocks in a Gate; the Gate must
    // forward the wrapped Display's shown value.
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Constant','m/C','Value','7');
         add_block('simulink/Sources/Constant','m/En','Value','1');
         add_block('simulink/Ports & Subsystems/Enabled Subsystem','m/Sub');
         add_block('simulink/Sinks/Display','m/Sub/D');
         add_line('m/Sub','In1/1','D/1');
         add_line('m','C/1','Sub/1');
         add_line('m','En/1','Sub/Enable');
         set_param('m','Solver','ode1','FixedStep','0.5','StopTime','2');
         set_param('m','SimulationCommand','start');",
    );
    holds(&mut e, "get_param('m/Sub/D','DisplayedValue') == 7");
}

// ------------------------------------------------------------ speed table

const SPEED_DEMO1: &str = include_str!("../examples/blocksim/demo1_bouncing_ball.m");
const SPEED_DEMO2: &str = include_str!("../examples/blocksim/demo2_mass_spring_damper.m");
const SPEED_DEMO3: &str = include_str!("../examples/blocksim/demo3_pid_loop.m");
const SPEED_DEMO4: &str = include_str!("../examples/blocksim/demo4_van_der_pol.m");
const SPEED_DEMO5: &str = "
m = 'demo5_filter_chain';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);
add_block('simulink/Sources/Sine Wave', [m '/Sine'], 'Amplitude', '1.5', ...
    'Bias', '0.5', 'Frequency', '3*pi', 'Phase', '0.3', 'SampleTime', '0.01');
add_block('simulink/Discrete/Discrete Transfer Fcn', [m '/Fast filter'], ...
    'Numerator', '[0.1 0.05]', 'Denominator', '[1 -1.2 0.5]', 'SampleTime', '0.01');
add_block('simulink/Signal Attributes/Rate Transition', [m '/RT'], ...
    'OutPortSampleTime', '0.05');
add_block('simulink/Discrete/Discrete Filter', [m '/Slow filter'], ...
    'Numerator', '[0.4 0.3]', 'Denominator', '[1 -0.3]', 'SampleTime', '0.05');
add_block('simulink/Sinks/Out1', [m '/y']);
add_block('simulink/Sinks/Out1', [m '/fast']);
add_line(m, 'Sine/1', 'Fast filter/1');
add_line(m, 'Fast filter/1', 'RT/1');
add_line(m, 'RT/1', 'Slow filter/1');
add_line(m, 'Slow filter/1', 'y/1');
add_line(m, 'Fast filter/1', 'fast/1');
set_param(m, 'StopTime', '2', 'SaveFormat', 'Array');
out = sim(m);
";
const SPEED_DEMO6: &str = "
m = 'demo6_enabled_subsystem';
if any(strcmp(find_system('SearchDepth', 0), m))
    close_system(m, 0);
end
new_system(m);
add_block('simulink/Sources/Constant', [m '/Rate'], 'Value', '2');
add_block('simulink/Sources/Pulse Generator', [m '/Enable'], 'Period', '2', ...
    'PulseWidth', '50', 'PhaseDelay', '0.5');
add_block('simulink/Ports & Subsystems/Enabled Subsystem', [m '/Sub']);
delete_line([m '/Sub'], 'In1/1', 'Out1/1');
add_block('simulink/Continuous/Integrator', [m '/Sub/Integrator'], ...
    'InitialCondition', '1');
add_line([m '/Sub'], 'In1/1', 'Integrator/1');
add_line([m '/Sub'], 'Integrator/1', 'Out1/1');
set_param([m '/Sub/Enable'], 'StatesWhenEnabling', variant);
set_param([m '/Sub/Out1'], 'OutputWhenDisabled', variant, 'InitialOutput', '-1');
add_block('simulink/Sinks/Out1', [m '/y']);
add_block('simulink/Sinks/Out1', [m '/enable']);
add_line(m, 'Rate/1', 'Sub/1');
add_line(m, 'Enable/1', 'Sub/Enable');
add_line(m, 'Sub/1', 'y/1');
add_line(m, 'Enable/1', 'enable/1');
set_param(m, 'Solver', 'ode45', 'StopTime', '6', 'SaveFormat', 'Array');
out = sim(m);
";

/// Headless `sim` wall time of the 6 done-check demos, median of 5 runs
/// (Live detached). Run by hand: `-- live_speed_table --ignored --nocapture`.
#[test]
#[ignore]
fn live_speed_table_demos() {
    let demos = [
        ("demo1 bouncing ball", SPEED_DEMO1),
        ("demo2 mass-spring-damper", SPEED_DEMO2),
        ("demo3 PID loop", SPEED_DEMO3),
        ("demo4 van der Pol ode15s", SPEED_DEMO4),
        ("demo5 filter chain", SPEED_DEMO5),
        ("demo6 enabled subsystem", SPEED_DEMO6),
    ];
    for (name, script) in demos {
        let mut e = matrust::Engine::default();
        e.execute("variant = 'held';").unwrap();
        e.execute(script).unwrap();
        let mut times = Vec::new();
        for _ in 0..5 {
            let start = std::time::Instant::now();
            e.execute("out = sim(m);").unwrap();
            times.push(start.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(f64::total_cmp);
        println!("SPEED {name}: median {:.3} ms (runs {:?})", times[2], times);
    }
}
