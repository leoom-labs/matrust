// Filter Designer and Block Diagram are closable tabs in the main work area.
fn tool_tab_texts(shape: &egui::epaint::Shape, label: &str, found: &mut Vec<egui::Pos2>) {
    match shape {
        egui::epaint::Shape::Text(t) if t.galley.text() == label => {
            found.push(t.pos + t.galley.size() * 0.5)
        }
        egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| tool_tab_texts(s, label, found)),
        _ => {}
    }
}
// The colours of the drawn curves (three points or more) and of the markers
// with their radius, in drawing order.
fn plot_colors(output: &egui::FullOutput) -> (Vec<egui::Color32>, Vec<(egui::Color32, f32)>) {
    fn add(
        shape: &egui::Shape,
        lines: &mut Vec<egui::Color32>,
        markers: &mut Vec<(egui::Color32, f32)>,
    ) {
        match shape {
            egui::Shape::Vec(v) => v.iter().for_each(|s| add(s, lines, markers)),
            egui::Shape::Path(path) if !path.closed && path.points.len() > 2 => {
                if let egui::epaint::ColorMode::Solid(color) = path.stroke.color {
                    lines.push(color);
                }
            }
            egui::Shape::Circle(c) if c.radius >= 2. => markers.push((c.fill, c.radius)),
            _ => {}
        }
    }
    let (mut lines, mut markers) = (Vec::new(), Vec::new());
    for s in &output.shapes {
        add(&s.shape, &mut lines, &mut markers);
    }
    (lines, markers)
}
// Tool tab labels sit in the strip below the toolstrip buttons of the same name.
fn tool_tab_label(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
    let mut found = Vec::new();
    output
        .shapes
        .iter()
        .for_each(|s| tool_tab_texts(&s.shape, label, &mut found));
    found
        .into_iter()
        .filter(|p| p.x < 240. && p.y > 76.)
        .min_by(|a, b| a.y.total_cmp(&b.y))
}
fn tool_tab_on_row(output: &egui::FullOutput, label: &str, row: egui::Pos2) -> Option<egui::Pos2> {
    let mut found = Vec::new();
    output
        .shapes
        .iter()
        .for_each(|s| tool_tab_texts(&s.shape, label, &mut found));
    found.into_iter().find(|p| p.y < row.y)
}
fn tool_tab_close(output: &egui::FullOutput, tab: egui::Pos2) -> egui::Pos2 {
    let mut found = Vec::new();
    output
        .shapes
        .iter()
        .for_each(|s| tool_tab_texts(&s.shape, "\u{d7}", &mut found));
    found
        .into_iter()
        .filter(|p| p.x > tab.x && (p.y - tab.y).abs() < 8.)
        .min_by(|a, b| a.x.total_cmp(&b.x))
        .expect("tool tab close button")
}
fn tool_tab_click(app: &mut Workspace, ctx: &egui::Context, size: egui::Vec2, point: egui::Pos2) {
    for pressed in [true, false] {
        pointer_frame(app, ctx, size, point, pressed);
    }
}
fn no_tool_windows(ctx: &egui::Context) -> bool {
    ["Filter Designer", "block_simulation"]
        .iter()
        .all(|id| ctx.memory(|m| m.area_rect(egui::Id::new(*id))).is_none())
}

#[test]
fn apps_toolstrip_opens_tools_as_selected_tabs_without_windows() {
    use toolkits::Tool;
    let size = egui::vec2(1440., 900.);
    let ctx = egui::Context::default();
    let mut app = Workspace::with_context(ctx.clone(), true);
    assert!(app.central_command() && app.toolkits.tabs().next().is_none());
    click_label_at(&mut app, &ctx, size, "Apps");
    click_label_at(&mut app, &ctx, size, "Filter Designer");
    assert_eq!(app.toolkits.selected_tool(), Some(Tool::Designer));
    let output = frame_at(&mut app, &ctx, size, vec![]);
    let designer = app
        .toolkits
        .designer_region()
        .expect("designer fills the main area");
    assert!(app.toolkits.bd_region().is_none());
    let tab = tool_tab_label(&output, "Filter Designer").unwrap();
    assert!(tab.x < designer.left(), "navigator beside the tool content");
    click_label_at(&mut app, &ctx, size, "Block Diagram");
    assert_eq!(
        app.toolkits.tabs().collect::<Vec<_>>(),
        [Tool::Designer, Tool::BlockDiagram]
    );
    assert_eq!(app.toolkits.selected_tool(), Some(Tool::BlockDiagram));
    let output = frame_at(&mut app, &ctx, size, vec![]);
    let bd = app
        .toolkits
        .bd_region()
        .expect("block diagram fills the main area");
    assert!(app.toolkits.designer_region().is_none());
    // Same main area for both tools: the rect the documents use, not a floating window.
    assert_eq!(bd, designer);
    assert!(no_tool_windows(&ctx));
    let designer_tab = tool_tab_label(&output, "Filter Designer").unwrap();
    let bd_tab = tool_tab_label(&output, "Block Diagram").unwrap();
    assert!(designer_tab.y < bd_tab.y);
    let command = tool_tab_on_row(&output, "Command", designer_tab).expect("Command tab");
    assert!(command.y < designer_tab.y);
    tool_tab_click(&mut app, &ctx, size, designer_tab);
    assert_eq!(app.toolkits.selected_tool(), Some(Tool::Designer));
    frame_at(&mut app, &ctx, size, vec![]);
    assert!(app.toolkits.designer_region().is_some());
    tool_tab_click(&mut app, &ctx, size, command);
    assert_eq!(app.toolkits.selected_tool(), None);
    assert!(app.central_command() && app.toolkits.designer_open && app.toolkits.bd.open);
    frame_at(&mut app, &ctx, size, vec![]);
    assert!(app.toolkits.designer_region().is_none() && app.toolkits.bd_region().is_none());
}

#[test]
fn closing_a_dirty_block_diagram_tab_keeps_the_loaded_model_in_registry() {
    use toolkits::Tool;
    let ctx = egui::Context::default();
    let size = egui::vec2(1440., 900.);
    let mut app = Workspace::with_context(ctx.clone(), true);
    app.toolkits.open_tool(Tool::Designer);
    app.run(
        "new_system('m'); add_block('simulink/Sources/Constant','m/C'); open_system('m');".into(),
    );
    finish(&mut app);
    for _ in 0..3 {
        frame_at(&mut app, &ctx, size, vec![]);
        finish(&mut app);
    }
    assert!(app.toolkits.bd.is_dirty());
    let output = frame_at(&mut app, &ctx, size, vec![]);
    let tab = tool_tab_label(&output, "Block Diagram *").expect("dirty marker on the tab");
    tool_tab_click(&mut app, &ctx, size, tool_tab_close(&output, tab));
    // Closing the tab hides the view without discarding the model in the engine Registry.
    assert!(!app.toolkits.bd.open && app.toolkits.bd.is_dirty());
    assert!(ctx.memory(|m| m.top_modal_layer()).is_none());
    assert!(app.figure_close.is_none() && app.pending_close.is_none() && !app.allow_close);
    // The neighbouring tool tab takes over the main area.
    assert_eq!(app.toolkits.selected_tool(), Some(Tool::Designer));
    let output = frame_at(&mut app, &ctx, size, vec![]);
    let tab = tool_tab_label(&output, "Filter Designer").unwrap();
    tool_tab_click(&mut app, &ctx, size, tool_tab_close(&output, tab));
    assert!(!app.toolkits.designer_open && app.toolkits.selected_tool().is_none());
    frame_at(&mut app, &ctx, size, vec![]);
    assert!(app.toolkits.tabs().next().is_none());
    click_label_at(&mut app, &ctx, size, "Menu");
    click_label_at(&mut app, &ctx, size, "Tools");
    click_label_at(&mut app, &ctx, size, "Block Diagram");
    click_label_at(&mut app, &ctx, size, "Open Block Diagram");
    assert_eq!(app.toolkits.selected_tool(), Some(Tool::BlockDiagram));
    assert_eq!(app.toolkits.bd.model.as_deref(), Some("m"));
}

#[test]
fn add_to_block_model_selects_the_block_diagram_tab() {
    use toolkits::Tool;
    let size = egui::vec2(1440., 900.);
    let ctx = egui::Context::default();
    let mut app = Workspace::with_context(ctx.clone(), true);
    app.toolkits.open_tool(Tool::Designer);
    // The button waits for the background preview; under load it takes a while.
    let start = std::time::Instant::now();
    while !app.toolkits.preview_done() && start.elapsed() < std::time::Duration::from_secs(30) {
        frame_at(&mut app, &ctx, size, vec![]);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    click_label_at(&mut app, &ctx, size, "Add to block model");
    finish(&mut app);
    for _ in 0..2 {
        frame_at(&mut app, &ctx, size, vec![]);
        finish(&mut app);
    }
    let d = app
        .toolkits
        .bd
        .diagram
        .as_ref()
        .expect("Block Diagram received the filter block");
    assert_eq!(d.blocks.len(), 1, "{}", app.status);
    assert_eq!(app.toolkits.selected_tool(), Some(Tool::BlockDiagram));
    assert_eq!(
        app.toolkits.tabs().collect::<Vec<_>>(),
        [Tool::Designer, Tool::BlockDiagram]
    );
    assert!(app.toolkits.bd_region().is_some());
}

#[test]
fn layout_modes_and_reset_keep_tools_open_and_return_to_documents() {
    use toolkits::Tool;
    let size = egui::vec2(1440., 900.);
    let ctx = egui::Context::default();
    let mut app = Workspace::with_context(ctx.clone(), true);
    app.run("plot([1 2 3]);".into());
    finish(&mut app);
    app.toolkits.open_tool(Tool::Designer);
    app.toolkits.open_tool(Tool::BlockDiagram);
    for mode in [
        layout::PaneMode::Editor,
        layout::PaneMode::Figure,
        layout::PaneMode::Split,
    ] {
        app.select_tool_tab(Tool::BlockDiagram);
        app.select_document_layout(mode);
        assert_eq!(
            (app.toolkits.selected_tool(), app.layout.mode),
            (None, mode)
        );
        frame_at(&mut app, &ctx, size, vec![]);
        assert!(app.toolkits.bd_region().is_none());
    }
    app.select_tool_tab(Tool::Designer);
    app.reset_layout(&ctx);
    assert!(app.toolkits.designer_open && app.toolkits.bd.open);
    assert!(app.toolkits.selected_tool().is_none() && app.central_command());
    // Legacy layouts without document tabs get one tab back to their documents.
    app.layout.center = None;
    app.select_tool_tab(Tool::Designer);
    let output = frame_at(&mut app, &ctx, size, vec![]);
    assert!(app.toolkits.designer_region().is_some() && no_tool_windows(&ctx));
    let documents = output
        .shapes
        .iter()
        .find_map(|s| text_position(&s.shape, "Editor"))
        .expect("Editor mode");
    tool_tab_click(&mut app, &ctx, size, documents);
    assert!(app.toolkits.selected_tool().is_none());
    assert!(app.toolkits.designer_open && app.toolkits.bd.open);
}

#[test]
fn closing_the_shown_tool_hands_selection_to_the_fallback_tool() {
    use toolkits::Tool;
    let mut app = Workspace::with_context(egui::Context::default(), true);
    app.toolkits.open_tool(Tool::BlockDiagram);
    app.select_tool_tab(Tool::BlockDiagram);
    app.select_document_layout(layout::PaneMode::Editor);
    assert_eq!(app.generic_save_target(), document_save::Pane::Script);
    app.toolkits.open_tool(Tool::Designer);
    app.select_tool_tab(Tool::Designer);
    app.close_tool_tab(Tool::Designer);
    assert_eq!(app.toolkits.selected_tool(), Some(Tool::BlockDiagram));
    // Nothing left: the documents own the work area again.
    app.close_tool_tab(Tool::BlockDiagram);
    assert_eq!(app.toolkits.selected_tool(), None);
    assert_eq!(app.generic_save_target(), document_save::Pane::Script);
}

#[test]
fn open_tool_tabs_survive_session_recovery_in_order() {
    use toolkits::Tool;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    let mut app = Workspace::with_context(egui::Context::default(), true);
    assert!(app.snapshot().layout.tools.is_none());
    app.toolkits.open_tool(Tool::BlockDiagram);
    app.toolkits.open_tool(Tool::Designer);
    app.select_tool_tab(Tool::BlockDiagram);
    matrust::session::SessionStore::new(&path)
        .save(app.snapshot())
        .unwrap();
    let saved = matrust::session::Session::load(&path).unwrap();
    let mut restored = Workspace::with_context(egui::Context::default(), true);
    restored.restore_session(saved);
    assert_eq!(
        restored.toolkits.tabs().collect::<Vec<_>>(),
        [Tool::BlockDiagram, Tool::Designer]
    );
    assert_eq!(restored.toolkits.selected_tool(), Some(Tool::BlockDiagram));
    // A session saved while the documents were shown restores them selected.
    app.select_document_layout(layout::PaneMode::Editor);
    matrust::session::SessionStore::new(&path)
        .save(app.snapshot())
        .unwrap();
    let saved = matrust::session::Session::load(&path).unwrap();
    let mut restored = Workspace::with_context(egui::Context::default(), true);
    restored.restore_session(saved);
    assert_eq!(restored.toolkits.tabs().count(), 2);
    assert_eq!(restored.toolkits.selected_tool(), None);
}

#[test]
fn session_without_tool_tabs_restores_no_tools() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.json");
    let app = Workspace::with_context(egui::Context::default(), true);
    matrust::session::SessionStore::new(&path)
        .save(app.snapshot())
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("\"tools\""), "absent field is not written");
    let saved = matrust::session::Session::load(&path).unwrap();
    assert!(saved.layout.tools.is_none());
    let mut restored = Workspace::with_context(egui::Context::default(), true);
    restored.restore_session(saved);
    assert!(restored.toolkits.tabs().next().is_none());
}
