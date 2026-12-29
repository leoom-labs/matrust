//! Faults between the block diagram window and the main window that real use
//! showed.
use super::tests::{command, frame, pump};
use crate::Workspace;
use eframe::egui;

/// Fault 309: what a model sets while it opens was missing in the Workspace
/// panel until the next command.
#[test]
fn variables_of_a_preload_callback_appear_in_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("drive.mrsim");
    let mut prepare = matrust::Engine::default();
    prepare
        .execute(&format!(
            "new_system('drive'); add_block('simulink/Sources/Constant','drive/C'); \
             set_param('drive','PreLoadFcn','gain = 0.0522; tau = 0.197;','CloseFcn','closed = 1;'); \
             save_system('drive','{}');",
            file.to_string_lossy().replace('\'', "''")
        ))
        .unwrap();
    let ctx = egui::Context::default();
    let mut app = Workspace::with_context(ctx.clone(), true);
    frame(&mut app, &ctx);
    command(&mut app, &ctx, "x = 1;");
    app.bd_open_file(file, true);
    pump(&mut app, &ctx);
    assert_eq!(app.toolkits.bd.model.as_deref(), Some("drive"));
    for name in ["x", "gain", "tau"] {
        assert!(app.variables.contains_key(name), "{name} is missing");
    }
    app.bd_request_close_model();
    pump(&mut app, &ctx);
    assert!(app.toolkits.bd.model.is_none());
    assert!(app.variables.contains_key("closed"));
}

/// Fault 311: the error of a run stood in the block diagram window only.
#[test]
fn a_failed_run_is_in_the_command_window_too() {
    let ctx = egui::Context::default();
    let mut app = Workspace::with_context(ctx.clone(), true);
    frame(&mut app, &ctx);
    command(
        &mut app,
        &ctx,
        "new_system('m'); add_block('simulink/Math Operations/Gain','m/G','Gain','missing_gain'); \
         add_block('simulink/Sinks/Out1','m/y'); add_line('m','G/1','y/1'); open_system('m');",
    );
    assert!(app.toolkits.bd.request_run());
    pump(&mut app, &ctx);
    let error = app.toolkits.bd.error.clone().expect("the run must fail");
    assert!(error.contains("missing_gain"), "{error}");
    // The message begins with "Error in", so it stands there as it is.
    let lines: Vec<&String> = app.console.iter().filter(|l| **l == error).collect();
    assert_eq!(lines.len(), 1, "{:?}", app.console);
    assert_eq!(app.status, "Run failed");
}
