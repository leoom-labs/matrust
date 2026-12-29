fn choose_workspace_position(app: &mut Workspace,ctx:&egui::Context,size:egui::Vec2,label:&str) {
    click_label_at(app,ctx,size,"Menu");click_label_at(app,ctx,size,"Layout");click_label_at(app,ctx,size,"Workspace position");click_label_at(app,ctx,size,label);
    if egui::Popup::is_any_open(ctx) {
        frame_at(app,ctx,size,vec![egui::Event::Key {key:egui::Key::Escape,physical_key:None,pressed:true,repeat:false,modifiers:egui::Modifiers::NONE}]);
        frame_at(app,ctx,size,vec![egui::Event::Key {key:egui::Key::Escape,physical_key:None,pressed:false,repeat:false,modifiers:egui::Modifiers::NONE}]);
    }
    for _ in 0..4 {frame_at(app,ctx,size,vec![]);}
}
fn workspace_dock_rect(ctx:&egui::Context,id:&str)->egui::Rect {
    egui::containers::panel::PanelState::load(ctx,egui::Id::new(id)).unwrap().outer_rect
}

#[test]
fn workspace_dock_actual_menu_changes_geometry_and_retains_active_figure_and_aliases() {
    for size in [egui::vec2(1440.,900.),egui::vec2(960.,650.)] {
        let ctx=egui::Context::default();let mut app=legacy_sample_desktop(ctx.clone(),true);
        app.run("kept=[1 2;3 4];plot([0 1],[1 0]);".into());finish(&mut app);app.show_plot_pane();
        app.layout.sidebar_width=Some(230.);app.layout.workspace_width=Some(220.);
        choose_workspace_position(&mut app,&ctx,size,"Right");
        let data=app.variables["kept"].clone();let figure=app.figure.clone().unwrap();let doc=app.documents[app.active].id;
        for _ in 0..4 {frame_at(&mut app,&ctx,size,vec![]);}
        let original=app.layout;let narrow=workspace_dock_rect(&ctx,"console").width();
        assert_eq!(app.generic_save_target(),document_save::Pane::Figure);
        choose_workspace_position(&mut app,&ctx,size,"Below Files");
        assert!(app.workspace_on_left());assert_eq!(app.generic_save_target(),document_save::Pane::Figure);
        assert_eq!(app.layout.workspace_width,original.workspace_width);assert_eq!(app.layout.sidebar_width,original.sidebar_width);
        let column=workspace_dock_rect(&ctx,"workspace");let lower=workspace_dock_rect(&ctx,"workspace_variables_left");
        assert!(column.contains_rect(lower));assert!(lower.height()>100. && lower.top()>column.top()+100.);
        assert!(workspace_dock_rect(&ctx,"console").width()>narrow+140.);
        assert!(egui::containers::panel::PanelState::load(&ctx,egui::Id::new("workspace_variables")).is_none());
        let output=frame_at(&mut app,&ctx,size,vec![]);
        let files=output.shapes.iter().find_map(|s|text_position(&s.shape,"FILES").filter(|p|column.contains(*p))).unwrap();
        let workspace=output.shapes.iter().find_map(|s|text_position(&s.shape,"WORKSPACE").filter(|p|column.contains(*p))).unwrap();
        assert!(files.y<lower.top());assert!(lower.contains(workspace));
        choose_workspace_position(&mut app,&ctx,size,"Right");
        assert!(!app.workspace_on_left());assert_eq!(app.layout,original);assert_eq!(app.generic_save_target(),document_save::Pane::Figure);
        assert!((workspace_dock_rect(&ctx,"workspace_variables").width()-workspace_tools::minimum_dock_width(&ctx)).abs()<2.);
        assert_eq!(app.documents[app.active].id,doc);assert!(data.same_snapshot(&app.variables["kept"]));assert!(figure.same_snapshot(app.figure.as_ref().unwrap()));
    }
}

#[test]
fn left_workspace_real_splitter_persists_fraction_without_rewriting_either_width() {
    let ctx=egui::Context::default();let mut app=legacy_sample_desktop(ctx.clone(),true);let size=egui::vec2(1440.,900.);
    app.run("kept=[1 2;3 4];".into());finish(&mut app);let data=app.variables["kept"].clone();
    app.layout.sidebar_width=Some(270.);app.layout.workspace_width=Some(250.);
    choose_workspace_position(&mut app,&ctx,size,"Below Files");
    let dir=tempfile::tempdir().unwrap();let path=dir.path().join("dock.json");
    app.recovery=Some(recovery::Recovery::open(path.clone()).unwrap());app.recovery_dirty=false;app.recovery_due=Instant::now()+Duration::from_secs(3600);
    let before=app.layout;let lower=workspace_dock_rect(&ctx,"workspace_variables_left");
    let handle=ctx.read_response(egui::Id::new("workspace_variables_left").with("__resize")).unwrap().rect;
    assert!((handle.center().y-lower.top()).abs()<1.);
    // The card follows its rows until the divider is dragged: drag it up.
    let from=handle.center();let to=from-egui::vec2(0.,70.);
    frame_at(&mut app,&ctx,size,vec![egui::Event::PointerMoved(from)]);pointer_frame(&mut app,&ctx,size,from,true);
    frame_at(&mut app,&ctx,size,vec![egui::Event::PointerMoved(to)]);pointer_frame(&mut app,&ctx,size,to,false);
    for _ in 0..3 {frame_at(&mut app,&ctx,size,vec![]);}
    let fraction=app.layout.left_workspace_fraction.expect("Actual splitter must record a preference");
    assert!(fraction>0.2 && fraction<0.8);assert!(workspace_dock_rect(&ctx,"workspace_variables_left").height()>lower.height()+50.);
    let mut expected=before;expected.left_workspace_fraction=Some(fraction);assert_eq!(app.layout,expected);assert!(app.recovery_dirty);
    assert!(data.same_snapshot(&app.variables["kept"]));
    app.recovery_due=Instant::now();frame_at(&mut app,&ctx,size,vec![]);assert!(!app.recovery_dirty);
    app.recovery.as_ref().unwrap().flush(app.snapshot()).unwrap();let saved=Session::load(&path).unwrap();assert_eq!(saved.layout,expected);
    let ctx2=egui::Context::default();let mut restored=legacy_sample_desktop(ctx2.clone(),true);restored.restore_session(saved);restored.start_session_recovery(path.clone());finish(&mut restored);
    for viewport in [size,egui::vec2(960.,650.),size] {
        for _ in 0..4 {frame_at(&mut restored,&ctx2,viewport,vec![]);}
        assert_eq!(restored.layout,expected);
        let column=workspace_dock_rect(&ctx2,"workspace");let lower=workspace_dock_rect(&ctx2,"workspace_variables_left");assert!(column.contains_rect(lower));
        assert_eq!(restored.variables["kept"].as_numeric().unwrap().data(),&[1.,3.,2.,4.]);
    }
    assert_eq!(Session::load(&path).unwrap().layout,expected);
}

#[test]
fn left_workspace_inspector_and_history_reuse_real_selection_and_modal_guards() {
    let ctx=egui::Context::default();let mut app=legacy_sample_desktop(ctx.clone(),true);let size=egui::vec2(960.,650.);
    app.run("kept=[1 2;3 4];".into());finish(&mut app);let data=app.variables["kept"].clone();let doc=app.documents[app.active].id;
    app.command="kept + 1".into();app.history.push("kept + 2".into());
    for dock in ["Below Files","Right"] {
        choose_workspace_position(&mut app,&ctx,size,dock);
        // Click the actual name field in the shared typed row; selection still uses its real Button.
        click_label_at(&mut app,&ctx,size,"kept");assert_eq!(app.selected.as_deref(),Some("kept"));
        click_label_at(&mut app,&ctx,size,"Workspace actions");click_label_at(&mut app,&ctx,size,"Inspect / edit…");assert_eq!(app.editing_variable.as_deref(),Some("kept"));
        assert!(data.same_snapshot(&app.variables["kept"]));app.editing_variable=None;
    }
    choose_workspace_position(&mut app,&ctx,size,"Below Files");
    click_label_at(&mut app,&ctx,size,"History");frame_at(&mut app,&ctx,size,vec![]);
    click_label_at(&mut app,&ctx,size,"kept + 2");assert_eq!(app.command,"kept + 2");
    app.documents[app.active].text="dirty=1;".into();app.documents[app.active].changed();app.request_script_close(app.active);assert!(app.file_action_pending());
    let layout=app.layout;app.set_workspace_dock(&ctx,session::WorkspaceDock::Right);assert_eq!(app.layout,layout,"Fresh modal guard must reject even a stale caller");
    click_label_at(&mut app,&ctx,size,"Cancel");assert!(!app.file_action_pending());assert_eq!(app.layout,layout);
    assert_eq!(app.documents[app.active].id,doc);assert!(data.same_snapshot(&app.variables["kept"]));assert_eq!(app.command,"kept + 2");
}

#[test]
fn left_workspace_splitter_extremes_survive_real_session_reopen() {
    for size in [egui::vec2(1440.,900.),egui::vec2(960.,650.)] {
        for grow in [false,true] {
            let ctx=egui::Context::default();let mut app=legacy_sample_desktop(ctx.clone(),true);
            app.run("kept=[1 2;3 4];".into());finish(&mut app);let data=app.variables["kept"].clone();
            // Start from a split with room to move both ways.
            app.layout.left_workspace_fraction=Some(0.4);
            choose_workspace_position(&mut app,&ctx,size,"Below Files");
            let before=workspace_dock_rect(&ctx,"workspace_variables_left");let column=workspace_dock_rect(&ctx,"workspace");
            let from=ctx.read_response(egui::Id::new("workspace_variables_left").with("__resize")).unwrap().rect.center();
            let to=egui::pos2(from.x,if grow {column.top()+1.} else {column.bottom()-1.});
            frame_at(&mut app,&ctx,size,vec![egui::Event::PointerMoved(from)]);pointer_frame(&mut app,&ctx,size,from,true);
            frame_at(&mut app,&ctx,size,vec![egui::Event::PointerMoved(to)]);pointer_frame(&mut app,&ctx,size,to,false);
            for _ in 0..3 {frame_at(&mut app,&ctx,size,vec![]);}
            let height=workspace_dock_rect(&ctx,"workspace_variables_left").height();
            assert!((height-before.height()).abs()>column.height()*0.1);
            assert_eq!(height>before.height(),grow);
            let saved_fraction=app.layout.left_workspace_fraction.unwrap();assert!((0.2..=0.8).contains(&saved_fraction));
            let dir=tempfile::tempdir().unwrap();let path=dir.path().join("endpoint.json");
            matrust::session::SessionStore::new(&path).save(app.snapshot()).unwrap();
            let saved=Session::load(&path).unwrap();assert_eq!(saved.layout,app.layout);
            let newctx=egui::Context::default();let mut restored=legacy_sample_desktop(newctx.clone(),true);
            restored.restore_session(saved);restored.start_session_recovery(path);finish(&mut restored);
            for _ in 0..4 {frame_at(&mut restored,&newctx,size,vec![]);}
            assert_eq!(restored.layout,app.layout);
            assert!((workspace_dock_rect(&newctx,"workspace_variables_left").height()-height).abs()<2.,"Actual endpoint height must survive reopening: before={height}, after={}, fraction={saved_fraction}, size={size:?}, grow={grow}", workspace_dock_rect(&newctx,"workspace_variables_left").height());
            assert!(data.same_snapshot(&app.variables["kept"]));assert_eq!(restored.variables["kept"].as_numeric().unwrap().data(),&[1.,3.,2.,4.]);
        }
    }
}

#[test]
fn fresh_left_and_explicit_right_survive_actual_typed_workspace_recovery() {
    for right in [false,true] {
        let ctx=egui::Context::default();let mut app=legacy_sample_desktop(ctx.clone(),true);
        let size=egui::vec2(960.,650.);
        assert!(app.workspace_on_left(), "Isolation must not substitute the legacy visual default");
        if right {choose_workspace_position(&mut app,&ctx,size,"Right");}
        app.run("A=[1 2;3 4];AA=A;Z=complex([1 2],[3 4]);C={'text',Z};plot([1 2],[3 4]);".into());finish(&mut app);
        let data=app.variables["A"].clone();let figure=app.figure.clone().unwrap();
        let document=app.documents[app.active].id;
        click_label_at(&mut app,&ctx,size,"A");assert_eq!(app.selected.as_deref(),Some("A"));
        assert!(data.same_snapshot(&app.variables["A"]));assert!(figure.same_snapshot(app.figure.as_ref().unwrap()));
        assert_eq!(app.documents[app.active].id,document);
        let expected=app.layout;
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("fresh.json");
        app.recovery=Some(recovery::Recovery::open(path.clone()).unwrap());
        app.recovery_dirty=true;app.recovery_due=Instant::now();
        frame_at(&mut app,&ctx,size,vec![]);assert!(!app.recovery_dirty);
        app.recovery.as_ref().unwrap().flush(app.snapshot()).unwrap();
        let saved=Session::load(&path).unwrap();assert_eq!(saved.layout,expected);
        let newctx=egui::Context::default();let mut restored=legacy_sample_desktop(newctx.clone(),true);
        assert!(restored.workspace_on_left());restored.restore_session(saved);restored.start_session_recovery(path);finish(&mut restored);
        for _ in 0..4 {frame_at(&mut restored,&newctx,size,vec![]);}
        assert_eq!(restored.layout,expected);assert_eq!(restored.workspace_on_left(),!right);
        let panel=if right {"workspace_variables"} else {"workspace_variables_left"};
        assert!(workspace_dock_rect(&newctx,panel).height()>100.);
        assert!(restored.variables["A"].same_snapshot(&restored.variables["AA"]));
        assert_eq!(restored.variables["A"].as_numeric().unwrap().data(),&[1.,3.,2.,4.]);
        assert!(matches!(restored.variables["Z"],Array::Complex(_)));
        assert!(matches!(restored.variables["C"],Array::Cell(_)));
        assert_eq!(restored.figure.as_ref().unwrap().svg(),figure.svg());
        assert_eq!(Session::load(&dir.path().join("fresh.json")).unwrap().layout,expected);
    }
}

#[test]
fn valid_legacy_sessions_override_fresh_left_in_real_recovery_geometry() {
    for size in [egui::vec2(1440.,900.),egui::vec2(960.,650.)] {
        for case in 0..5 {
            let ctx=egui::Context::default();let mut app=legacy_sample_desktop(ctx.clone(),true);
            assert!(app.workspace_on_left());
            app.documents[0].text="unsaved_legacy_work=42;".into();app.documents[0].changed();
            let mut value=serde_json::to_value(app.snapshot()).unwrap();
            if case==0 {value.as_object_mut().unwrap().remove("layout");}
            else {
                value["layout"]=serde_json::json!({"sidebar_width":230,"workspace_width":220,"theme":"dark"});
                match case {
                    1=>{},
                    2=>value["layout"]["workspace_dock"]=serde_json::json!("right"),
                    3=>value["layout"]["workspace_dock"]=serde_json::json!({"future":true}),
                    4=>value["layout"]["workspace_dock"]=serde_json::json!("below_files"),
                    _=>unreachable!(),
                }
            }
            let dir=tempfile::tempdir().unwrap();let path=dir.path().join("legacy.json");
            std::fs::write(&path,serde_json::to_vec(&value).unwrap()).unwrap();
            let saved=Session::load(&path).unwrap();let expected=saved.layout;
            app.restore_session(saved);
            for _ in 0..4 {frame_at(&mut app,&ctx,size,vec![]);}
            assert_eq!(app.layout,expected);assert_eq!(app.workspace_on_left(),case==4);
            let panel=if case==4 {"workspace_variables_left"} else {"workspace_variables"};
            assert!(workspace_dock_rect(&ctx,panel).height()>100.);
            assert_eq!(app.documents[0].text,"unsaved_legacy_work=42;");assert!(app.documents[0].dirty);
            if case!=0 {assert_eq!(app.layout.workspace_width,Some(220.));assert_eq!(app.layout.sidebar_width,Some(230.));assert_eq!(app.layout.theme,Some(session::DesktopTheme::Dark));}
        }
    }
}

#[test]
fn real_reset_menu_selects_fresh_left_preserves_theme_and_checkpoints_it() {
    for size in [egui::vec2(1440.,900.),egui::vec2(960.,650.)] {
        let ctx=egui::Context::default();let mut app=legacy_sample_desktop(ctx.clone(),true);
        app.run("A=[1 2];AA=A;plot(A,A);".into());finish(&mut app);
        choose_workspace_position(&mut app,&ctx,size,"Right");
        app.layout.sidebar_width=Some(240.);app.layout.workspace_width=Some(230.);
        app.layout.left_workspace_fraction=Some(0.7);app.layout.console_height=Some(150.);
        app.layout.theme=Some(session::DesktopTheme::Dark);app.set_desktop_scale(&ctx,125);
        let data=app.variables["A"].clone();let figure=app.figure.clone().unwrap();let doc=app.documents[app.active].id;
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("reset.json");
        app.recovery=Some(recovery::Recovery::open(path.clone()).unwrap());
        app.recovery_due=Instant::now()+Duration::from_secs(3600);app.recovery_dirty=false;
        scale_click(&mut app,&ctx,size,"Menu");
        scale_click(&mut app,&ctx,size,"Layout");scale_click(&mut app,&ctx,size,"Reset layout");
        for _ in 0..4 {scale_frame(&mut app,&ctx,size,vec![]);}
        let expected=session::DesktopLayout {theme:Some(session::DesktopTheme::Dark),center:Some(session::CenterLayout {command:true,editor_revealed:true}),..session::DesktopLayout::fresh_desktop()};
        assert_eq!(app.layout,expected);assert_eq!(ctx.zoom_factor(),1.);assert!(app.recovery_dirty);
        let sheet=workspace_dock::inspector::uses_sheet(&app,&ctx);
        if sheet { click_label_at(&mut app,&ctx,size,"Workspace"); redesign_frames(&mut app,&ctx,size); }
        let column=workspace_dock_rect(&ctx,"workspace");let inspector=workspace_dock_rect(&ctx,if sheet {"workspace_sheet_values"} else {"workspace_variables"});
        assert!(inspector.left()>column.right() && inspector.height()>100.);
        assert_eq!(app.documents[app.active].id,doc);assert!(data.same_snapshot(&app.variables["A"]));
        assert!(figure.same_snapshot(app.figure.as_ref().unwrap()));
        app.recovery_due=Instant::now();frame_at(&mut app,&ctx,size,vec![]);assert!(!app.recovery_dirty);
        app.recovery.as_ref().unwrap().flush(app.snapshot()).unwrap();
        let saved=Session::load(&path).unwrap();assert_eq!(saved.layout,expected);
        let newctx=egui::Context::default();let mut restored=legacy_sample_desktop(newctx.clone(),true);
        restored.restore_session(saved);restored.start_session_recovery(path);finish(&mut restored);
        for _ in 0..4 {frame_at(&mut restored,&newctx,size,vec![]);}
        assert_eq!(restored.layout,expected);assert!(!restored.workspace_on_left());
        if sheet { click_label_at(&mut restored,&newctx,size,"Workspace"); redesign_frames(&mut restored,&newctx,size); }
        assert!(workspace_dock_rect(&newctx,if sheet {"workspace_sheet_values"} else {"workspace_variables"}).left()>workspace_dock_rect(&newctx,"workspace").right());
        assert!(restored.variables["A"].same_snapshot(&restored.variables["AA"]));
        assert_eq!(restored.figure.as_ref().unwrap().svg(),figure.svg());
    }
}

include!("workspace_value_column_tests.rs");

#[test]
fn selected_value_uses_the_engines_display_format_and_caps_lines() {
    let mut engine = matrust::Engine::default();
    engine.execute("m=magic(4); x=0.8147; t=(1:30)'*ones(1,12);").unwrap();
    let vars = engine.workspace();
    let short = matrust::display_format::DisplayFormat::default();
    let text = workspace_dock::selected_value_display(&vars["m"], &short);
    assert_eq!(text.lines().next().unwrap().split_whitespace().collect::<Vec<_>>(), ["16", "2", "3", "13"]);
    assert!(!text.contains("16.0"), "{text}");
    assert_eq!(workspace_dock::selected_value_display(&vars["x"], &short), "    0.8147");
    let tall = workspace_dock::selected_value_display(&vars["t"], &short);
    assert_eq!(tall.lines().count(), 20, "{tall}");
    assert_eq!(tall.lines().last(), Some("... (30 x 12)"));
    // The panel follows `format long` set in the Command Window.
    let ctx = egui::Context::default();
    let mut app = Workspace::with_context(ctx.clone(), true);
    app.run("format long; y=pi;".into());
    finish(&mut app);
    assert!(app.display_format.long);
    let y = app.variables["y"].clone();
    assert!(app.selected_value_text(&y).contains("3.141592653589793"));
    app.run("format short;".into());
    finish(&mut app);
    assert_eq!(&*app.selected_value_text(&y), "    3.1416");
}

#[test]
fn selected_value_cache_is_dropped_and_the_line_cap_holds_for_block_path() {
    let mut engine = matrust::Engine::default();
    engine.execute("big=ones(100001,1);").unwrap();
    let vars = engine.workspace();
    let compact = matrust::display_format::DisplayFormat { compact: true, ..Default::default() };
    let text = workspace_dock::selected_value_display(&vars["big"], &compact);
    assert!(text.lines().count() <= 20, "{}", text.lines().count());
    assert_eq!(text.lines().last(), Some("... (100001 x 1)"));
    let ctx = egui::Context::default();
    let mut app = Workspace::with_context(ctx.clone(), true);
    app.run("y=magic(4);".into());
    finish(&mut app);
    app.selected = Some("y".into());
    let y = app.variables["y"].clone();
    app.selected_value_text(&y);
    assert!(app.selected_display.is_some());
    app.run("clear y".into());
    finish(&mut app);
    for _ in 0..3 { frame_at(&mut app, &ctx, egui::vec2(1440., 900.), vec![]); }
    assert!(app.selected_display.is_none(), "cache kept the cleared array alive");
}

#[test]
fn tall_selected_value_matches_the_start_of_the_full_display() {
    use matrust::display_format::{DisplayFormat, Notation, disp};
    let mut engine = matrust::Engine::default();
    engine.execute("k=(1:3000)'; whole=k; late=[k;0.5]; scaled=[k/7;123456.789]; tiny=k*1e-9; \
        wide=k(1:300)*(1:30)/7; bigint=[k;-1234567890]; special=[NaN;-Inf;k/3]; negative=[k/7;-98765.4]; \
        zeros1=zeros(3000,2); short1=k(1:41)/3; few=k(1:21)/3;").unwrap();
    for (name, value) in &engine.workspace() {
        for long in [false, true] {
            for compact in [false, true] {
                for notation in [Notation::Fixed, Notation::General, Notation::Scientific, Notation::Engineering] {
                    let format = DisplayFormat { long, compact, notation, ..Default::default() };
                    let shown = workspace_dock::selected_value_display(value, &format);
                    let Ok(full) = disp(value, &format) else {
                        assert_eq!(shown, value.preview(8), "{name} {format:?}");
                        continue;
                    };
                    let full = full.unwrap();
                    let mut lines: Vec<&str> = full.lines().collect();
                    assert!(lines.len() > 20, "{name}");
                    lines.truncate(19);
                    let expected = format!("{}\n... ({} x {})", lines.join("\n"), value.rows(), value.cols());
                    assert_eq!(shown, expected, "{name} {format:?}");
                }
            }
        }
    }
}

#[test]
fn wide_selected_value_matches_wrapped_columns_and_output_limits() {
    use matrust::display_format::{DisplayFormat, Notation, disp};
    for (rows, cols) in [(1, 2048), (2, 600), (10, 180), (40, 60), (41, 60)] {
        let mut data = vec![7.; rows * cols];
        data[rows * cols - 1] = -123456.789;
        let array = matrust::Array::from(matrust::Matrix::from_column_vec(rows, cols, data).unwrap());
        for (width, compact, notation, max_bytes) in [
            (107, false, Notation::Fixed, 2 << 20),
            (13, true, Notation::Scientific, 2 << 20),
            (80, true, Notation::General, 2 << 20),
            (107, false, Notation::Fixed, 4096),
        ] {
            let format = DisplayFormat { width, compact, notation, max_bytes, ..Default::default() };
            let expected = match disp(&array, &format) {
                Ok(Some(full)) => {
                    assert!(full.lines().count() > 20);
                    let prefix = full.lines().take(19).collect::<Vec<_>>().join("\n");
                    format!("{prefix}\n... ({rows} x {cols})")
                }
                Err(_) => array.preview(8),
                Ok(None) => panic!("nonempty numeric matrix had no display"),
            };
            assert_eq!(workspace_dock::selected_value_display(&array, &format), expected,
                "{rows} x {cols} {format:?}");
        }
    }
}

#[test]
fn selected_value_scrolls_horizontally_in_a_narrow_dock() {
    let ctx = egui::Context::default();
    let size = egui::vec2(960., 650.);
    let mut app = legacy_sample_desktop(ctx.clone(), true);
    app.run("wide=1:100;".into());
    finish(&mut app);
    app.selected = Some("wide".into());
    choose_workspace_position(&mut app, &ctx, size, "Right");
    click_label_at(&mut app, &ctx, size, "Selected value");
    let text = workspace_dock::selected_value_display(&app.variables["wide"], &app.display_format);
    let painted = |app: &mut Workspace| {
        for _ in 0..12 { frame_at(app, &ctx, size, vec![]); }
        let output = frame_at(app, &ctx, size, vec![]);
        workspace_height_labels(&output).into_iter()
            .find(|(s, _, _)| s == &text).expect("visible selected-value text")
    };
    let (_, before, clip) = painted(&mut app);
    assert!(before.width() > clip.width());
    let pointer = before.intersect(clip).center();
    frame_at(&mut app, &ctx, size, vec![
        egui::Event::PointerMoved(pointer),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-80., 0.),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        },
    ]);
    let (_, after, _) = painted(&mut app);
    assert!(after.left() < before.left() - 20., "{before:?} -> {after:?}");
}

#[test]
fn folded_selected_value_formats_nothing_until_it_is_opened() {
    let ctx = egui::Context::default();
    let size = egui::vec2(1440., 900.);
    let mut app = legacy_sample_desktop(ctx.clone(), true);
    app.run("big=(1:100000)'/7;".into());
    finish(&mut app);
    app.selected = Some("big".into());
    choose_workspace_position(&mut app, &ctx, size, "Right");
    for open in [false, true, false] {
        for _ in 0..12 { frame_at(&mut app, &ctx, size, vec![]); }
        assert_eq!(app.selected_display.is_some(), open, "preview open: {open}");
        click_label_at(&mut app, &ctx, size, "Selected value");
    }
}

#[test]
#[ignore = "release timing of the selected-value text, including scaling and formatting"]
fn selected_value_release_measurement() {
    use matrust::display_format::{DisplayFormat, disp};
    use std::hint::black_box;
    use std::time::Instant;
    let format = DisplayFormat::default();
    for (rows, cols) in [(100_000, 1), (1, 100_000), (2, 50_000), (10, 10_000), (316, 316), (100, 100)] {
        let values = (0..rows * cols).map(|k| k as f64 / 7.).collect();
        let array = matrust::Array::from(matrust::Matrix::from_column_vec(rows, cols, values).unwrap());
        let display = || workspace_dock::selected_value_display(black_box(&array), &format);
        let full = || disp(black_box(&array), &format).unwrap().unwrap();
        let text = full();
        let prefix = text.lines().take(19).collect::<Vec<_>>().join("\n");
        assert_eq!(display(), format!("{prefix}\n... ({rows} x {cols})"));
        let mut samples = [Vec::new(), Vec::new()];
        for i in 0..15 {
            for j in [i % 2, 1 - i % 2] {
                let start = Instant::now();
                black_box(if j == 0 { full() } else { display() });
                samples[j].push(start.elapsed().as_nanos());
            }
        }
        for times in &mut samples { times.sort_unstable(); }
        println!("preview,{rows},{cols},{},{}",samples[0][7],samples[1][7]);
    }
}
