// Small things a person meets in the main window: layout presets, the Files
// list after an export, class names in the Workspace, the session folder.
mod main_window_details {
    use super::*;

    fn finish(app: &mut Workspace) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.busy && Instant::now() < deadline {
            app.receive();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!app.busy, "{}", app.status);
    }

    #[test]
    fn layout_presets_without_a_figure_hide_its_column_until_the_next_plot() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.new_document("a = 1;\n");
        app.run("plot(1:3)".into());
        finish(&mut app);
        app.choose_layout_preset(Some(layout::PaneMode::Split));
        assert!(app.figure_column());
        assert_eq!(
            app.current_layout_preset(),
            Some(Some(layout::PaneMode::Split))
        );
        app.choose_layout_preset(Some(layout::PaneMode::Editor));
        assert!(!app.figure_column(), "Editor only");
        assert_eq!(
            app.current_layout_preset(),
            Some(Some(layout::PaneMode::Editor))
        );
        app.choose_layout_preset(None);
        assert!(
            !app.figure_column() && !app.editor_above_command(),
            "Command Window only"
        );
        assert_eq!(app.current_layout_preset(), Some(None));
        // Work without a figure leaves the choice alone; a plot shows its figure.
        app.run("b = 2;".into());
        finish(&mut app);
        assert!(!app.figure_column());
        app.run("plot(3:5)".into());
        finish(&mut app);
        assert!(app.figure_column());
        // The Command page itself never hid the figure.
        app.set_mode(modes::Mode::Command);
        assert!(app.figure_column());
    }

    #[test]
    fn the_workspace_names_objects_by_their_class() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.run("sys = tf(1,[1 2]); list = containers.Map(); s.a = 1; x = 3;".into());
        finish(&mut app);
        assert_eq!(
            app.object_classes.get("sys").map(String::as_str),
            Some("tf")
        );
        assert_eq!(
            app.object_classes.get("list").map(String::as_str),
            Some("containers.Map")
        );
        assert!(!app.object_classes.contains_key("s") && !app.object_classes.contains_key("x"));
        let size = egui::vec2(1440., 900.);
        let mut output = frame_at(&mut app, &ctx, size, vec![]);
        for _ in 0..3 {
            output = frame_at(&mut app, &ctx, size, vec![]);
        }
        let shown = |label: &str| {
            output
                .shapes
                .iter()
                .any(|s| text_position(&s.shape, label).is_some())
        };
        for label in ["1x1 tf", "1x1 containers.Map", "1x1 struct"] {
            assert!(shown(label), "{label}");
        }
    }

    #[test]
    fn a_script_saved_by_an_app_appears_in_the_files_list() {
        let ctx = egui::Context::default();
        let folder = tempfile::tempdir().unwrap();
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.folder = folder.path().to_path_buf();
        app.refresh_folder();
        let script = folder.path().join("motor_step.m");
        std::fs::write(&script, "a = 1;\n").unwrap();
        let listed = |app: &mut Workspace| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                app.receive_folder();
                if app.entries.iter().any(|e| e.path.ends_with("motor_step.m")) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            false
        };
        app.entries.clear();
        app.complete_app_script_save(apps::AppKind::LinearSystemAnalyzer, Ok(script.clone()));
        assert!(listed(&mut app), "app script");
        app.entries.clear();
        app.complete_design_save(Ok(script));
        assert!(listed(&mut app), "filter script");
    }

    #[test]
    fn the_session_lives_in_the_settings_folder_and_an_old_one_stays_in_use() {
        let start = tempfile::tempdir().unwrap();
        let file = default_session_file(start.path(), false);
        assert!(
            file.ends_with("session.json") && !file.starts_with(start.path()),
            "{file:?}"
        );
        std::fs::create_dir(start.path().join("MatRust")).unwrap();
        let old = start.path().join("MatRust/session.json");
        std::fs::write(&old, "{}").unwrap();
        assert_eq!(default_session_file(start.path(), false), old);
        assert_ne!(default_session_file(start.path(), true), old);
    }

    #[test]
    fn the_save_workspace_button_stays_while_the_search_is_open() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.run("x = 3;".into());
        finish(&mut app);
        let size = egui::vec2(1440., 900.);
        let shown = |app: &mut Workspace| {
            for _ in 0..3 {
                frame_at(app, &ctx, size, vec![]);
            }
            let output = frame_at(app, &ctx, size, vec![]);
            output
                .shapes
                .iter()
                .any(|s| text_position(&s.shape, "Save workspace").is_some())
        };
        assert!(shown(&mut app));
        click_label_at(&mut app, &ctx, size, "Search functions and actions");
        assert!(shown(&mut app) && app.global_search.is_open());
    }

    #[cfg(not(windows))]
    #[test]
    fn a_pdf_opens_in_the_viewer_of_the_system_where_there_is_no_preview() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx, true);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("drive.pdf");
        std::fs::write(&path, b"%PDF-1.4").unwrap();
        app.open_path(path.clone());
        finish(&mut app);
        let viewed = pdf_load::VIEWED.with(|files| files.take());
        assert_eq!(viewed, [path.canonicalize().unwrap()]);
        assert!(
            app.status.starts_with("Opened ") && app.status.contains("PDF viewer"),
            "{}",
            app.status
        );
    }
}
