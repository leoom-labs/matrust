const SLX_CHAIN: &[u8] =
    include_bytes!("../../tests/fixtures/slx/slx-inherited-rate-admission-1526/chain.slx");

#[test]
fn slx_actual_worker_unsaved_save_as_preserves_source_and_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.slx");
    std::fs::write(&path, SLX_CHAIN).unwrap();
    let ctx = egui::Context::default();
    let mut app = legacy_sample_desktop(ctx.clone(), true);
    app.run("data=[1 2 3];plot(data);".into());
    finish(&mut app);
    let data = app.variables["data"].clone();
    let figure = app.figure.as_ref().unwrap().clone();
    app.bd_open_file(path.clone(), true);
    finish(&mut app);
    assert!(app.toolkits.bd.open);
    assert!(!app.toolkits.bd.is_dirty());
    let d = app.toolkits.bd.diagram.as_ref().expect("SLX imported");
    assert!(
        d.file
            .as_deref()
            .is_some_and(|p| matrust::document::same_path(p, &path)),
        "SLX with valid stem opens writable"
    );
    assert!(data.same_snapshot(&app.variables["data"]));
    assert!(figure.same_snapshot(app.figure.as_ref().unwrap()));

    let output = dir.path().join("saved.mrsim");
    assert!(app.toolkits.bd.request_save_as(Some(output.clone())));
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
        finish(&mut app);
    }
    assert!(output.is_file(), "Save As wrote new-format .mrsim");
    assert!(!app.toolkits.bd.is_dirty());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        SLX_CHAIN,
        "original .slx file preserved untouched after Save As .mrsim"
    );

    let copy_slx = dir.path().join("copy.slx");
    assert!(app.toolkits.bd.request_save_as(Some(copy_slx.clone())));
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
        finish(&mut app);
    }
    assert!(copy_slx.is_file(), "Save As wrote .slx copy");
    assert!(!app.toolkits.bd.is_dirty());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        SLX_CHAIN,
        "original .slx file preserved untouched after Save As .slx"
    );
}

#[test]
fn slx_stop_after_worker_completion_and_invalid_retry_never_publish_partial_model() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.slx");
    std::fs::write(&path, SLX_CHAIN).unwrap();
    let ctx = egui::Context::default();
    let mut app = legacy_sample_desktop(ctx, true);
    app.bd_open_file(path.clone(), true);
    let reply = app
        .worker
        .receive
        .recv_timeout(Duration::from_secs(3))
        .unwrap();
    assert!(reply.block_diagram_open.as_ref().unwrap().is_ok());
    app.stop_work();
    app.busy = false;
    assert!(app.bd_receive(
        reply.block_revision,
        reply.block_diagram,
        reply.block_diagram_edit,
        reply.block_diagram_save,
        reply.block_diagram_reload,
        reply.block_diagram_close,
        reply.block_diagram_run,
        reply.block_diagram_open,
        reply.result.as_ref().err().map(String::as_str),
    ));
    assert!(app.toolkits.bd.diagram.is_none());
    assert!(app.status.contains("cancelled"));
    app.bd_advance();
    finish(&mut app);

    std::fs::write(&path, b"not a ZIP").unwrap();
    app.bd_open_file(path.clone(), true);
    finish(&mut app);
    assert!(app.toolkits.bd.diagram.is_none());
    assert!(app.status.contains("SLX"));

    std::fs::write(&path, SLX_CHAIN).unwrap();
    app.bd_open_file(path, true);
    finish(&mut app);
    assert!(app.toolkits.bd.diagram.is_some());
}
