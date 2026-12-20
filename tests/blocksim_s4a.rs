//! Block simulation stage 4 piece s4a: Simulink-style model callbacks
//! (`PreLoadFcn`, `PostLoadFcn`, `InitFcn`, `StartFcn`, `PauseFcn`,
//! `ContinueFcn`, `StopFcn`, `PreSaveFcn`, `PostSaveFcn`, `CloseFcn`).
//! Behaviour follows the public Simulink documentation pages
//! Model Callbacks (https://www.mathworks.com/help/simulink/ug/model-callbacks.html)
//! and Customize Model Behavior with Callbacks. Expected numerical outputs are
//! closed-form analytic values (y = K * t for Clock -> Gain K -> Out1, constant
//! step response for Constant -> Out1).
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

fn holds(e: &mut Engine, condition: &str) {
    run(e, &format!("ok__ = double(all({condition}));"));
    match e.array("ok__") {
        Some(Array::Numeric(m)) if m.data() == [1.] => {}
        other => panic!("{condition} is false ({other:?})"),
    }
}

/// Builds `m`: Clock -> Gain(K) -> Out1, fixed step 0.5 up to t = 1 (y = K * [0, 0.5, 1]).
fn clock_gain_model(e: &mut Engine) {
    run(
        e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Clock','m/Clock');
         add_block('simulink/Math Operations/Gain','m/Gain','Gain','K');
         add_block('simulink/Sinks/Out1','m/Out1');
         add_line('m','Clock/1','Gain/1'); add_line('m','Gain/1','Out1/1');
         set_param('m','SaveFormat','Array','FixedStep','0.5','StopTime','1');",
    );
}

// Source: Simulink Model Callbacks reference (InitFcn -> compile -> StartFcn -> step -> StopFcn).
// Analytic output: Clock (t = 0, 0.5, 1) * Gain (K = 4 defined in InitFcn) = [0, 2, 4].
#[test]
fn blocksim_s4a_init_start_stop_order_and_workspace_effect() {
    let mut e = Engine::default();
    clock_gain_model(&mut e);
    run(
        &mut e,
        "clear K; cb_log = {};
         set_param('m', 'InitFcn', 'K = 4; cb_log{end+1} = ''init'';', ...
                        'StartFcn', 'cb_log{end+1} = ''start'';', ...
                        'StopFcn', 'cb_log{end+1} = ''stop'';');
         out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout', [0 2 4])");
    holds(&mut e, "K == 4");
    holds(&mut e, "isequal(cb_log, {'init', 'start', 'stop'})");
    // Case-insensitive get_param / set_param and Dirty flag.
    holds(&mut e, "strcmp(get_param('m', 'Dirty'), 'on')");
    holds(
        &mut e,
        "strcmp(get_param('m', 'initfcn'), get_param('m', 'InitFcn'))",
    );
    holds(
        &mut e,
        "isfield(get_param('m', 'ObjectParameters'), 'InitFcn') && isfield(get_param('m', 'ObjectParameters'), 'CloseFcn')",
    );
}

// Source: Simulink Model Callbacks reference — updating diagram runs InitFcn only,
// not StartFcn or StopFcn.
#[test]
fn blocksim_s4a_update_runs_only_init_fcn() {
    let mut e = Engine::default();
    clock_gain_model(&mut e);
    run(
        &mut e,
        "clear K; cb_log = {};
         set_param('m', 'InitFcn', 'K = 3; cb_log{end+1} = ''init'';', ...
                        'StartFcn', 'cb_log{end+1} = ''start'';', ...
                        'StopFcn', 'cb_log{end+1} = ''stop'';');
         set_param('m', 'SimulationCommand', 'update');",
    );
    holds(&mut e, "K == 3");
    holds(&mut e, "isequal(cb_log, {'init'})");
}

// Source: Simulink Model Callbacks reference — PreLoadFcn executes before the model
// is loaded into memory, PostLoadFcn executes after the model is loaded.
#[test]
fn blocksim_s4a_preload_and_postload_on_load_system() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    clock_gain_model(&mut e);
    run(
        &mut e,
        "set_param('m', 'StopTime', '2.5', ...
                        'PreLoadFcn', 'pre_loaded = ~isempty(find_system(''SearchDepth'',0,''Name'',''m'')); cb_log{end+1} = ''preload'';', ...
                        'PostLoadFcn', 'post_stop = get_param(''m'',''StopTime''); cb_log{end+1} = ''postload'';');
         save_system('m');
         close_system('m', 0);
         cb_log = {}; pre_loaded = true; post_stop = '';
         load_system('m');",
    );
    holds(&mut e, "pre_loaded == false");
    holds(&mut e, "strcmp(post_stop, '2.5')");
    holds(&mut e, "isequal(cb_log, {'preload', 'postload'})");
    // new_system does not trigger load callbacks.
    run(&mut e, "cb_log = {}; new_system('fresh');");
    holds(&mut e, "isempty(cb_log)");
}

// Source: Simulink Model Callbacks reference — an error in PreLoadFcn aborts loading
// and leaves the model unloaded.
#[test]
fn blocksim_s4a_preload_error_aborts_load() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    clock_gain_model(&mut e);
    run(
        &mut e,
        "set_param('m', 'PreLoadFcn', 'error(''missing data'');', ...
                        'PostLoadFcn', 'ran_post = true;');
         save_system('m');
         close_system('m', 0);
         ran_post = false;",
    );
    let err = error(&mut e, "load_system('m');");
    assert!(
        err.contains("PreLoadFcn") && err.contains("'m'") && err.contains("missing data"),
        "{err}"
    );
    holds(
        &mut e,
        "isempty(find_system('SearchDepth', 0, 'Name', 'm'))",
    );
    holds(&mut e, "ran_post == false");
}

// Source: Simulink Model Callbacks reference — PreSaveFcn runs before writing (error
// aborts file creation), PostSaveFcn runs after commit/dirty=off, CloseFcn runs before
// unloading on close_system and bdclose.
#[test]
fn blocksim_s4a_presave_postsave_and_close_callbacks() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    clock_gain_model(&mut e);
    // Failing PreSaveFcn prevents file creation and leaves model dirty.
    run(
        &mut e,
        "post_ran = false;
         set_param('m', 'PreSaveFcn', 'error(''blocked save'');', ...
                        'PostSaveFcn', 'post_ran = true;');",
    );
    let err = error(&mut e, "save_system('m');");
    assert!(
        err.contains("PreSaveFcn") && err.contains("'m'") && err.contains("blocked save"),
        "{err}"
    );
    assert!(
        !dir.path().join("m.mrsim").exists(),
        "PreSaveFcn error must not create the model file"
    );
    holds(&mut e, "post_ran == false");
    holds(&mut e, "strcmp(get_param('m', 'Dirty'), 'on')");

    // Successful save runs PreSaveFcn (before write) then PostSaveFcn (after commit, Dirty 'off').
    run(
        &mut e,
        "cb_log = {};
         set_param('m', 'PreSaveFcn', 'pre_exists = exist(''m.mrsim'',''file'') ~= 0; cb_log{end+1} = ''presave'';', ...
                        'PostSaveFcn', 'post_dirty = get_param(''m'',''Dirty''); post_exists = exist(''m.mrsim'',''file'') ~= 0; cb_log{end+1} = ''postsave'';', ...
                        'CloseFcn', 'close_loaded = ~isempty(find_system(''SearchDepth'',0,''Name'',''m'')); cb_log{end+1} = ''close'';');
         save_system('m');",
    );
    holds(&mut e, "pre_exists == false");
    holds(&mut e, "post_exists == true");
    holds(&mut e, "strcmp(post_dirty, 'off')");
    holds(&mut e, "isequal(cb_log, {'presave', 'postsave'})");

    // CloseFcn on close_system.
    run(&mut e, "close_system('m');");
    holds(&mut e, "close_loaded == true");
    holds(&mut e, "isequal(cb_log, {'presave', 'postsave', 'close'})");
    holds(
        &mut e,
        "isempty(find_system('SearchDepth', 0, 'Name', 'm'))",
    );

    // CloseFcn on bdclose.
    run(&mut e, "cb_log = {}; load_system('m'); bdclose('m');");
    holds(&mut e, "isequal(cb_log, {'close'})");
    holds(
        &mut e,
        "isempty(find_system('SearchDepth', 0, 'Name', 'm'))",
    );
}

// Source: Simulink Model Callbacks reference — an error in InitFcn aborts sim with a
// message naming InitFcn and the model, skipping StartFcn and StopFcn.
#[test]
fn blocksim_s4a_init_fcn_error_skips_start_and_stop() {
    let mut e = Engine::default();
    clock_gain_model(&mut e);
    run(
        &mut e,
        "cb_log = {};
         set_param('m', 'InitFcn', 'cb_log{end+1} = ''init''; error(''bad init'');', ...
                        'StartFcn', 'cb_log{end+1} = ''start'';', ...
                        'StopFcn', 'cb_log{end+1} = ''stop'';');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("InitFcn") && err.contains("'m'") && err.contains("bad init"),
        "{err}"
    );
    holds(&mut e, "isequal(cb_log, {'init'})");
}

// Source: Simulink Model Callbacks reference — StopFcn still runs when a Stop Simulation
// block ends the simulation early. Analytic: Clock crosses 0.5 at step 1 (t = 0.5) so the
// run stops before StopTime = 5 while StopFcn still fires.
#[test]
fn blocksim_s4a_stop_fcn_runs_after_stop_simulation_block() {
    let mut e = Engine::default();
    run(
        &mut e,
        "bdclose('all'); new_system('m');
         add_block('simulink/Sources/Clock', 'm/Clock');
         add_block('simulink/Logic and Bit Operations/Compare To Constant', 'm/Cmp', 'const', '0.5', 'relop', '>=');
         add_block('simulink/Sinks/Stop Simulation', 'm/Stop');
         add_block('simulink/Sinks/Out1', 'm/Out1');
         add_line('m', 'Clock/1', 'Cmp/1');
         add_line('m', 'Cmp/1', 'Stop/1');
         add_line('m', 'Clock/1', 'Out1/1');
         set_param('m', 'SaveFormat', 'Array', 'Solver', 'FixedStepDiscrete', ...
                        'FixedStep', '0.5', 'StopTime', '5', ...
                        'StartFcn', 'cb_log{end+1} = ''start'';', ...
                        'StopFcn', 'cb_log{end+1} = ''stop'';');
         cb_log = {};
         out = sim('m');",
    );
    holds(&mut e, "out.tout(end) == 0.5");
    holds(&mut e, "isequal(cb_log, {'start', 'stop'})");
}

// Source: Simulink Model Callbacks reference — all 10 callback properties survive .mrsim
// save/load and self-recursing callbacks fail cleanly at the recursion depth bound (16).
#[test]
fn blocksim_s4a_callbacks_round_trip_in_mrsim_and_recursion_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    clock_gain_model(&mut e);
    run(
        &mut e,
        "set_param('m', ...
            'PreLoadFcn', '% preload', ...
            'PostLoadFcn', '% postload', ...
            'InitFcn', '% init', ...
            'StartFcn', '% start', ...
            'PauseFcn', '% pause', ...
            'ContinueFcn', '% continue', ...
            'StopFcn', '% stop', ...
            'PreSaveFcn', '% presave', ...
            'PostSaveFcn', '% postsave', ...
            'CloseFcn', '% close');
         save_system('m');
         close_system('m', 0);
         load_system('m');",
    );
    for (param, expected) in [
        ("PreLoadFcn", "% preload"),
        ("PostLoadFcn", "% postload"),
        ("InitFcn", "% init"),
        ("StartFcn", "% start"),
        ("PauseFcn", "% pause"),
        ("ContinueFcn", "% continue"),
        ("StopFcn", "% stop"),
        ("PreSaveFcn", "% presave"),
        ("PostSaveFcn", "% postsave"),
        ("CloseFcn", "% close"),
    ] {
        holds(
            &mut e,
            &format!("strcmp(get_param('m', '{param}'), '{expected}')"),
        );
    }

    // Self-recursing InitFcn (`sim(bdroot)`) fails cleanly at the recursion guard.
    run(&mut e, "K = 1; set_param('m', 'InitFcn', 'sim(bdroot);');");
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("InitFcn") && err.contains("'m'") && err.contains("recursion"),
        "{err}"
    );
    // Depth counter is restored cleanly after the recursion error so a normal sim works.
    run(
        &mut e,
        "set_param('m', 'InitFcn', 'K = 5;'); out = sim('m');",
    );
    holds(&mut e, "isequal(out.yout', [0 2.5 5])");
}

// Source: Simulink Model Callbacks reference — PauseFcn runs on transition to paused,
// ContinueFcn runs on resume from paused, and StopFcn runs when Live 'stop' ends a run.
#[test]
fn blocksim_s4a_pause_continue_and_live_stop_callbacks() {
    let mut e = Engine::default();
    clock_gain_model(&mut e);
    run(
        &mut e,
        "cb_log = {};
         set_param('m', 'PauseFcn', 'cb_log{end+1} = ''pause'';', ...
                        'ContinueFcn', 'cb_log{end+1} = ''continue'';');",
    );
    let live = e.blocksim_live("m").unwrap();
    live.set_status(Status::Running);
    run(
        &mut e,
        "set_param('m', 'SimulationCommand', 'pause');
         set_param('m', 'SimulationCommand', 'pause');
         set_param('m', 'SimulationCommand', 'continue');
         set_param('m', 'SimulationCommand', 'continue');",
    );
    live.set_status(Status::Stopped);
    holds(&mut e, "isequal(cb_log, {'pause', 'continue'})");

    // Live 'stop' from another thread still runs StopFcn before finishing.
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut e = Engine::default();
        run(
            &mut e,
            "bdclose('all'); new_system('long');
             add_block('simulink/Sources/Clock','long/Clock');
             add_block('simulink/Sinks/Scope','long/Scope');
             add_line('long','Clock/1','Scope/1');
             set_param('long','StopTime','2000','Solver','ode1','FixedStep','1e-3', ...
                              'StartFcn','cb_log{end+1} = ''start'';', ...
                              'StopFcn','cb_log{end+1} = ''stop'';');
             cb_log = {};",
        );
        tx.send(e.blocksim_live("long").unwrap()).unwrap();
        run(&mut e, "set_param('long','SimulationCommand','start');");
        holds(&mut e, "isequal(cb_log, {'start', 'stop'})");
    });
    let live = rx.recv().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while live.status() != Status::Running || live.time() <= 0. {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for live run to start"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    live.stop.store(true, Ordering::Release);
    worker.join().unwrap();
}

// Source: Simulink SimulationInput + Model Callbacks reference — PreSimFcn runs before
// InitFcn and StopFcn runs before PostSimFcn; when ReturnWorkspaceOutputs is 'off',
// StopFcn sees the workspace outputs (tout, yout).
#[test]
fn blocksim_s4a_simulation_input_and_return_workspace_outputs_off() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("s4a_presim.m"),
        "function in = s4a_presim(in)\n\
         evalin('base', 'cb_log{end+1} = ''presim'';');\n\
         in = in.setVariable('K', 6);\n\
         end\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("s4a_postsim.m"),
        "function out = s4a_postsim(out)\n\
         evalin('base', 'cb_log{end+1} = ''postsim'';');\n\
         end\n",
    )
    .unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    clock_gain_model(&mut e);
    run(
        &mut e,
        "cb_log = {}; K = 1;
         set_param('m', 'InitFcn', 'cb_log{end+1} = ''init'';', ...
                        'StartFcn', 'cb_log{end+1} = ''start'';', ...
                        'StopFcn', 'cb_log{end+1} = ''stop'';');
         in = Simulink.SimulationInput('m');
         in = in.setPreSimFcn(@s4a_presim);
         in = in.setPostSimFcn(@s4a_postsim);
         out = sim(in);",
    );
    holds(&mut e, "isequal(out.yout', [0 3 6])");
    holds(
        &mut e,
        "isequal(cb_log, {'presim', 'init', 'start', 'stop', 'postsim'})",
    );

    // ReturnWorkspaceOutputs 'off': StopFcn runs after tout/yout are assigned in workspace.
    run(
        &mut e,
        "clear tout yout stop_y_end;
         set_param('m', 'ReturnWorkspaceOutputs', 'off', ...
                        'InitFcn', 'K = 2;', ...
                        'StartFcn', '', ...
                        'StopFcn', 'stop_y_end = yout(end);');
         sim('m');",
    );
    holds(&mut e, "stop_y_end == 2");
}

// Source: Simulink Model Callbacks reference — StartFcn error skips stepping and StopFcn;
// close_system(m, 1) fires PreSaveFcn -> PostSaveFcn -> CloseFcn in order.
#[test]
fn blocksim_s4a_start_fcn_error_skips_stop_and_close_save_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    clock_gain_model(&mut e);
    run(
        &mut e,
        "K = 2; cb_log = {};
         set_param('m', 'InitFcn', 'cb_log{end+1} = ''init'';', ...
                        'StartFcn', 'cb_log{end+1} = ''start''; error(''bad start'');', ...
                        'StopFcn', 'cb_log{end+1} = ''stop'';');",
    );
    let err = error(&mut e, "sim('m');");
    assert!(
        err.contains("StartFcn") && err.contains("'m'") && err.contains("bad start"),
        "{err}"
    );
    holds(&mut e, "isequal(cb_log, {'init', 'start'})");

    // close_system(m, 1) runs save callbacks before CloseFcn.
    run(
        &mut e,
        "cb_log = {};
         set_param('m', 'InitFcn', '', 'StartFcn', '', 'StopFcn', '', ...
                        'PreSaveFcn', 'cb_log{end+1} = ''presave'';', ...
                        'PostSaveFcn', 'cb_log{end+1} = ''postsave'';', ...
                        'CloseFcn', 'cb_log{end+1} = ''close'';');
         close_system('m', 1);",
    );
    assert!(dir.path().join("m.mrsim").is_file());
    holds(&mut e, "isequal(cb_log, {'presave', 'postsave', 'close'})");
    holds(
        &mut e,
        "isempty(find_system('SearchDepth', 0, 'Name', 'm'))",
    );
}
