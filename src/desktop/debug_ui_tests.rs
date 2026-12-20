mod debug_ui_tests {
    use super::*;

    const SIZE: egui::Vec2 = egui::vec2(1440., 900.);

    fn new_app_in_tempdir() -> (egui::Context, Workspace, tempfile::TempDir) {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        let dir = tempfile::tempdir().unwrap();
        assert!(app.change_folder(dir.path().to_path_buf()));
        finish_folder(&mut app);
        app.reveal_editor();
        frame_at(&mut app, &ctx, SIZE, vec![]);
        (ctx, app, dir)
    }

    fn settle(app: &mut Workspace, ctx: &egui::Context) -> egui::FullOutput {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let out = frame_at(app, ctx, SIZE, vec![]);
            if !app.busy
                && app.debug_ui.pending_ops.is_empty()
                && app.debug_ui.ops_sent <= app.debug_ui.ops_acked
                && !app.file_action_pending()
            {
                return out;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for workspace to settle (busy={}, pending={}, sent={}, acked={})",
                app.busy,
                app.debug_ui.pending_ops.len(),
                app.debug_ui.ops_sent,
                app.debug_ui.ops_acked
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_for_pause(app: &mut Workspace, ctx: &egui::Context) -> egui::FullOutput {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let out = frame_at(app, ctx, SIZE, vec![]);
            if app.debug_ui.paused && app.answer.waiting() {
                return out;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for debug pause (busy={}, paused={}, waiting={})",
                app.busy,
                app.debug_ui.paused,
                app.answer.waiting()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn open_saved_script(
        app: &mut Workspace,
        ctx: &egui::Context,
        dir: &std::path::Path,
        name: &str,
        source: &str,
    ) -> (PathBuf, u64) {
        let path = dir.join(name);
        std::fs::write(&path, source).unwrap();
        let canonical = debug_ui::canonical_key(&path);
        let doc = Document::open(&path).unwrap();
        let id = doc.id;
        app.forget_script_editor(app.documents[0].id);
        app.documents[0] = doc;
        app.active = 0;
        app.reveal_editor();
        settle(app, ctx);
        (canonical, id)
    }

    fn gutter_center(ctx: &egui::Context, doc_id: u64, line: usize) -> egui::Pos2 {
        ctx.read_response(editor::gutter_id(doc_id, line))
            .unwrap_or_else(|| panic!("gutter rect for doc {doc_id} line {line} not found"))
            .rect
            .center()
    }

    fn click_gutter(app: &mut Workspace, ctx: &egui::Context, doc_id: u64, line: usize) {
        let pos = gutter_center(ctx, doc_id, line);
        pointer_frame(app, ctx, SIZE, pos, true);
        pointer_frame(app, ctx, SIZE, pos, false);
        settle(app, ctx);
    }

    fn right_click_gutter(app: &mut Workspace, ctx: &egui::Context, doc_id: u64, line: usize) {
        let pos = gutter_center(ctx, doc_id, line);
        for pressed in [true, false] {
            frame_at(
                app,
                ctx,
                SIZE,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        frame_at(app, ctx, SIZE, vec![]);
    }

    fn dbstatus_lines(app: &mut Workspace, ctx: &egui::Context) -> Vec<String> {
        let start = app.console.len();
        app.run("dbstatus".into());
        settle(app, ctx);
        app.console[start..].to_vec()
    }

    fn has_circle_color(shape: &egui::epaint::Shape, color: egui::Color32, filled: bool) -> bool {
        match shape {
            egui::epaint::Shape::Circle(c) if (c.radius - 4.5).abs() < 0.1 => {
                if filled {
                    c.fill == color
                } else {
                    c.fill == egui::Color32::TRANSPARENT && c.stroke.color == color
                }
            }
            egui::epaint::Shape::Vec(v) => v.iter().any(|s| has_circle_color(s, color, filled)),
            _ => false,
        }
    }

    fn has_arrow_color(shape: &egui::epaint::Shape, color: egui::Color32) -> bool {
        match shape {
            egui::epaint::Shape::Path(p) => p.closed && p.points.len() == 3 && p.fill == color,
            egui::epaint::Shape::Vec(v) => v.iter().any(|s| has_arrow_color(s, color)),
            _ => false,
        }
    }

    fn send_debug_command(app: &mut Workspace, ctx: &egui::Context, cmd: &str) {
        let command_id = egui::Id::new("command_input");
        ctx.memory_mut(|m| m.request_focus(command_id));
        app.command = cmd.to_owned();
        frame_at(
            app,
            ctx,
            SIZE,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: Some(egui::Key::Enter),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        frame_at(
            app,
            ctx,
            SIZE,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: Some(egui::Key::Enter),
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }

    #[test]
    fn gutter_click_sets_snaps_and_clears_breakpoint_in_dbstatus() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "snap_bp.m",
            "% comment\n\nx = 10;\ny = x + 5;\n",
        );

        // Clicking non-executable line 1 snaps to executable line 3.
        click_gutter(&mut app, &ctx, doc_id, 1);
        let bps = app.debug_ui.by_file.get(&canonical).unwrap();
        assert_eq!(bps.len(), 1);
        assert_eq!(bps[0].line, 3);
        assert!(bps[0].enabled && bps[0].valid);

        let out = frame_at(&mut app, &ctx, SIZE, vec![]);
        let red = tokens::palette(&ctx).breakpoint;
        assert!(
            out.shapes.iter().any(|s| has_circle_color(&s.shape, red, true)),
            "expected filled red breakpoint dot in gutter"
        );

        let status = dbstatus_lines(&mut app, &ctx);
        assert!(
            status.iter().any(|l| l.contains("line 3")),
            "dbstatus should report line 3: {status:?}"
        );

        // Clicking line 3 clears the breakpoint.
        click_gutter(&mut app, &ctx, doc_id, 3);
        assert!(
            app.debug_ui
                .by_file
                .get(&canonical)
                .is_none_or(Vec::is_empty)
        );
        let status = dbstatus_lines(&mut app, &ctx);
        assert!(
            !status.iter().any(|l| l.contains("line 3")),
            "dbstatus should be empty after clearing: {status:?}"
        );
    }

    #[test]
    fn unsaved_and_dirty_file_breakpoints_are_grey_until_saved() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        app.new_document("a = 1;\nb = 2;\n");
        let untitled_id = app.documents[app.active].id;
        settle(&mut app, &ctx);

        // Unsaved document: dot is grey and engine dbstatus is untouched.
        click_gutter(&mut app, &ctx, untitled_id, 2);
        let bps = app.debug_ui.by_doc.get(&untitled_id).unwrap();
        assert_eq!(bps.len(), 1);
        assert_eq!(bps[0].line, 2);

        let out = frame_at(&mut app, &ctx, SIZE, vec![]);
        let grey = tokens::palette(&ctx).text_disabled;
        let red = tokens::palette(&ctx).breakpoint;
        assert!(
            out.shapes.iter().any(|s| has_circle_color(&s.shape, grey, true)),
            "unsaved breakpoint must paint grey"
        );
        assert!(
            !out.shapes.iter().any(|s| has_circle_color(&s.shape, red, true)),
            "unsaved breakpoint must not paint red"
        );
        let status = dbstatus_lines(&mut app, &ctx);
        assert!(
            !status.iter().any(|l| l.contains("Breakpoint")),
            "unsaved file must not modify engine breakpoints: {status:?}"
        );

        // Saving the file syncs the breakpoint to the engine and turns it red.
        let save_path = dir.path().join("saved_bp.m");
        app.save_script_path(app.active, &save_path, None);
        settle(&mut app, &ctx);
        let out = settle(&mut app, &ctx);
        assert!(
            out.shapes.iter().any(|s| has_circle_color(&s.shape, red, true)),
            "saved breakpoint must paint red"
        );
        let status = dbstatus_lines(&mut app, &ctx);
        assert!(
            status.iter().any(|l| l.contains("line 2")),
            "dbstatus should report line 2 after save: {status:?}"
        );
    }

    #[test]
    fn gutter_context_menu_condition_disable_enable_and_clear_all() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "menu_bp.m",
            "% header\nx = 1;\ny = 2;\nz = 3;\n",
        );
        click_gutter(&mut app, &ctx, doc_id, 2);
        click_gutter(&mut app, &ctx, doc_id, 3);
        assert_eq!(app.debug_ui.by_file[&canonical].len(), 2);

        // Set condition via context menu.
        right_click_gutter(&mut app, &ctx, doc_id, 2);
        click_label_at(&mut app, &ctx, SIZE, "Set/Modify Condition...");
        frame_at(&mut app, &ctx, SIZE, vec![]);
        assert!(app.debug_ui.condition_dialog.is_some());
        app.debug_ui.condition_dialog.as_mut().unwrap().text = "x > 0".into();
        click_label_at(&mut app, &ctx, SIZE, "OK");
        settle(&mut app, &ctx);

        assert_eq!(app.debug_ui.by_file[&canonical][0].condition, "x > 0");
        let status = dbstatus_lines(&mut app, &ctx);
        assert!(
            status.iter().any(|l| l.contains("line 2 if x > 0")),
            "dbstatus should include condition: {status:?}"
        );

        // Disable via context menu -> hollow ring & omitted from dbstatus.
        right_click_gutter(&mut app, &ctx, doc_id, 2);
        click_label_at(&mut app, &ctx, SIZE, "Disable");
        let out = settle(&mut app, &ctx);
        assert!(!app.debug_ui.by_file[&canonical][0].enabled);
        let red = tokens::palette(&ctx).breakpoint;
        assert!(
            out.shapes.iter().any(|s| has_circle_color(&s.shape, red, false)),
            "disabled breakpoint must paint hollow ring"
        );
        let status = dbstatus_lines(&mut app, &ctx);
        assert!(
            !status.iter().any(|l| l.contains("line 2")),
            "disabled breakpoint must not appear in dbstatus: {status:?}"
        );

        // Enable via context menu.
        right_click_gutter(&mut app, &ctx, doc_id, 2);
        click_label_at(&mut app, &ctx, SIZE, "Enable");
        settle(&mut app, &ctx);
        assert!(app.debug_ui.by_file[&canonical][0].enabled);
        let status = dbstatus_lines(&mut app, &ctx);
        assert!(
            status.iter().any(|l| l.contains("line 2 if x > 0")),
            "re-enabled breakpoint must appear in dbstatus: {status:?}"
        );

        // Right-click empty gutter -> Clear All Breakpoints in File.
        right_click_gutter(&mut app, &ctx, doc_id, 1);
        click_label_at(&mut app, &ctx, SIZE, "Clear All Breakpoints in File");
        settle(&mut app, &ctx);
        assert!(
            app.debug_ui
                .by_file
                .get(&canonical)
                .is_none_or(Vec::is_empty)
        );
        let status = dbstatus_lines(&mut app, &ctx);
        assert!(
            !status.iter().any(|l| l.contains("Breakpoint")),
            "dbstatus must be empty after Clear All: {status:?}"
        );
    }

    #[test]
    fn dbstop_and_dbclear_in_command_window_sync_to_gutter() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (canonical, _doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "cmd_bp.m",
            "a = 1;\nb = 2;\nc = 3;\n",
        );

        app.run("dbstop in cmd_bp at 3".into());
        let out = settle(&mut app, &ctx);
        let bps = app.debug_ui.by_file.get(&canonical).unwrap();
        assert_eq!(bps.len(), 1);
        assert_eq!(bps[0].line, 3);
        let red = tokens::palette(&ctx).breakpoint;
        assert!(
            out.shapes.iter().any(|s| has_circle_color(&s.shape, red, true)),
            "dbstop from Command Window must paint dot in gutter"
        );

        app.run("dbclear in cmd_bp at 3".into());
        settle(&mut app, &ctx);
        assert!(
            app.debug_ui
                .by_file
                .get(&canonical)
                .is_none_or(Vec::is_empty)
        );
    }

    #[test]
    fn pause_shows_k_prompt_green_arrow_inspects_variable_and_dbcont_clears() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "run_pause.m",
            "x = 42;\ny = x + 1;\nz = y * 2;\n",
        );
        click_gutter(&mut app, &ctx, doc_id, 2);

        app.run("run_pause".into());
        let out = wait_for_pause(&mut app, &ctx);

        assert!(app.debug_ui.paused);
        assert_eq!(app.debug_ui.current_location, Some((canonical.clone(), 2)));
        assert!(
            app.console.iter().any(|l| l.starts_with("K>>")),
            "Command Window must show K>> prompt: {:?}",
            app.console
        );
        assert!(
            app.debug_ui
                .snapshot
                .variables
                .iter()
                .any(|v| v.name == "x"),
            "pause snapshot must capture variables"
        );
        let green = tokens::palette(&ctx).debug_current;
        assert!(
            out.shapes.iter().any(|s| has_arrow_color(&s.shape, green)),
            "paused editor gutter must paint green current-line arrow"
        );

        // Inspect variable `x` at K>>.
        send_debug_command(&mut app, &ctx, "x");
        wait_for_pause(&mut app, &ctx);
        assert!(
            app.console.iter().any(|l| l.contains("42")),
            "typing variable name at K>> must show its value: {:?}",
            app.console
        );

        // Continue with dbcont -> finishes and clears arrow.
        send_debug_command(&mut app, &ctx, "dbcont");
        let out = settle(&mut app, &ctx);
        assert!(!app.debug_ui.paused);
        assert!(app.debug_ui.current_location.is_none());
        assert!(
            !out.shapes.iter().any(|s| has_arrow_color(&s.shape, green)),
            "green arrow must clear after dbcont"
        );
        assert_eq!(
            app.variables["z"]
                .scalar(0, 0)
                .unwrap()
                .into_real()
                .unwrap(),
            86.
        );
    }

    #[test]
    fn stop_while_paused_behaves_like_dbquit() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (_canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "stop_pause.m",
            "x = 7;\ny = x + 1;\nz = 999;\n",
        );
        click_gutter(&mut app, &ctx, doc_id, 2);

        app.run("stop_pause".into());
        wait_for_pause(&mut app, &ctx);
        assert!(app.debug_ui.paused);

        app.stop_work();
        let out = settle(&mut app, &ctx);
        assert!(!app.debug_ui.paused);
        assert!(app.debug_ui.current_location.is_none());
        let green = tokens::palette(&ctx).debug_current;
        assert!(!out.shapes.iter().any(|s| has_arrow_color(&s.shape, green)));
        assert!(
            !app.variables.contains_key("z"),
            "Stop while paused must quit before executing remaining lines"
        );
    }

    #[test]
    fn edits_above_breakpoint_move_it_and_save_revalidates() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "edit_bp.m",
            "a = 1;\nb = 2;\nc = 3;\n",
        );
        click_gutter(&mut app, &ctx, doc_id, 3);
        assert_eq!(app.debug_ui.by_file[&canonical][0].line, 3);

        // Insert two newlines at the top of the file -> line 3 moves to line 5.
        app.editor.jump = Some((doc_id, 0..0));
        frame_at(&mut app, &ctx, SIZE, vec![]);
        frame_at(
            &mut app,
            &ctx,
            SIZE,
            vec![egui::Event::Paste("\n\n".into())],
        );
        assert!(app.documents[app.active].dirty);
        assert_eq!(app.debug_ui.by_file[&canonical][0].line, 5);

        // Saving re-validates breakpoints with the engine at line 5.
        let path = app.documents[app.active].path.clone().unwrap();
        app.save_script_path(app.active, &path, None);
        settle(&mut app, &ctx);
        settle(&mut app, &ctx);
        assert!(!app.documents[app.active].dirty);
        assert_eq!(app.debug_ui.by_file[&canonical][0].line, 5);

        let status = dbstatus_lines(&mut app, &ctx);
        assert!(
            status.iter().any(|l| l.contains("line 5")),
            "dbstatus should report moved line 5 after save: {status:?}"
        );
        assert!(
            !status.iter().any(|l| l.contains("line 3")),
            "old line 3 should be cleared after save: {status:?}"
        );
    }

    /// Text shapes whose centre lies within 4 px of `y`, left to right.
    fn row_texts(out: &egui::FullOutput, y: f32) -> Vec<(String, egui::Rect)> {
        fn walk(s: &egui::epaint::Shape, y: f32, found: &mut Vec<(String, egui::Rect)>) {
            match s {
                egui::epaint::Shape::Text(t) => {
                    let rect = egui::Rect::from_min_size(t.pos, t.galley.size());
                    if (rect.center().y - y).abs() < 4. {
                        found.push((t.galley.text().to_owned(), rect));
                    }
                }
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, y, found)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        out.shapes.iter().for_each(|s| walk(&s.shape, y, &mut found));
        found.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
        found
    }

    fn has_text(out: &egui::FullOutput, label: &str) -> bool {
        out.shapes
            .iter()
            .any(|s| text_position(&s.shape, label).is_some())
    }

    fn find_text_pos(out: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        out.shapes
            .iter()
            .find_map(|s| text_position(&s.shape, label))
    }

    fn has_hollow_arrow_color(shape: &egui::epaint::Shape, color: egui::Color32) -> bool {
        match shape {
            egui::epaint::Shape::Path(p) => {
                p.closed
                    && p.points.len() == 3
                    && p.fill == egui::Color32::TRANSPARENT
                    && p.stroke.color == egui::epaint::ColorMode::Solid(color)
            }
            egui::epaint::Shape::Vec(v) => v.iter().any(|s| has_hollow_arrow_color(s, color)),
            _ => false,
        }
    }

    fn press_key(
        app: &mut Workspace,
        ctx: &egui::Context,
        key: egui::Key,
        modifiers: egui::Modifiers,
    ) {
        for pressed in [true, false] {
            frame_at(
                app,
                ctx,
                SIZE,
                vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers,
                }],
            );
        }
    }

    #[test]
    fn debug_toolbar_hidden_when_idle_visible_when_paused_without_layout_jump() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (_canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "toolbar_vis.m",
            "x = 1;\ny = 2;\nz = 3;\n",
        );

        let idle_out = frame_at(&mut app, &ctx, SIZE, vec![]);
        let save_pos_idle = find_text_pos(&idle_out, "Save").expect("Save button visible");
        for label in [
            "Continue",
            "Step",
            "Step In",
            "Step Out",
            "Run to Cursor",
            "Quit Debugging",
        ] {
            assert!(
                !has_text(&idle_out, label),
                "debug button {label:?} must be hidden when not paused"
            );
        }

        click_gutter(&mut app, &ctx, doc_id, 2);
        app.run("toolbar_vis".into());
        let paused_out = wait_for_pause(&mut app, &ctx);

        let save_pos_paused = find_text_pos(&paused_out, "Save").expect("Save button visible");
        assert_eq!(
            save_pos_idle, save_pos_paused,
            "existing toolbar groups must not jump when debug group appears"
        );
        for label in [
            "Continue",
            "Step",
            "Step In",
            "Step Out",
            "Run to Cursor",
            "Quit Debugging",
        ] {
            assert!(
                has_text(&paused_out, label),
                "debug button {label:?} must be visible while paused"
            );
        }

        click_label_at(&mut app, &ctx, SIZE, "Quit Debugging");
        let after_out = settle(&mut app, &ctx);
        assert!(!app.debug_ui.paused);
        for label in [
            "Continue",
            "Step",
            "Step In",
            "Step Out",
            "Run to Cursor",
            "Quit Debugging",
        ] {
            assert!(
                !has_text(&after_out, label),
                "debug button {label:?} must hide again after Quit Debugging"
            );
        }
    }

    /// Paused at `size`: all debug buttons stay inline (never in "More"),
    /// labelled or as icons, and Save never moves within the row.
    fn check_toolbar_visibility_at(size: egui::Vec2, labelled: bool) {
        const DEBUG_LABELS: [&str; 6] = [
            "Continue",
            "Step",
            "Step In",
            "Step Out",
            "Run to Cursor",
            "Quit Debugging",
        ];
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (_canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "toolbar_narrow.m",
            "x = 1;\ny = 2;\nz = 3;\n",
        );
        click_gutter(&mut app, &ctx, doc_id, 2);
        frame_at(&mut app, &ctx, size, vec![]);
        let idle_out = frame_at(&mut app, &ctx, size, vec![]);
        let save_pos_idle = find_text_pos(&idle_out, "Save").expect("Save visible when idle");
        for label in DEBUG_LABELS {
            assert!(
                !has_text(&idle_out, label),
                "{size:?}: debug button {label:?} must be hidden when not paused"
            );
        }

        app.run("toolbar_narrow".into());
        let deadline = Instant::now() + Duration::from_secs(10);
        while !(app.debug_ui.paused && app.answer.waiting()) {
            assert!(Instant::now() < deadline, "{size:?}: timed out waiting for pause");
            frame_at(&mut app, &ctx, size, vec![]);
            std::thread::sleep(Duration::from_millis(10));
        }
        frame_at(&mut app, &ctx, size, vec![]);
        let paused_out = frame_at(&mut app, &ctx, size, vec![]);
        // Too narrow for Save and the labelled debug group together: Save
        // may move into "More", but it never moves within the row.
        match find_text_pos(&paused_out, "Save") {
            Some(save_pos_paused) => assert_eq!(
                save_pos_idle, save_pos_paused,
                "{size:?}: Save must not move when the debug group appears"
            ),
            None => assert!(
                has_text(&paused_out, "More"),
                "{size:?}: Save left the row, so \"More\" must hold it"
            ),
        }
        // Toolstrip row texts after "More" (or after Save) are the debug group.
        let row_y = save_pos_idle.y;
        let row = row_texts(&paused_out, row_y);
        let start = row
            .iter()
            .find(|(text, _)| text == "More" || text == "Save")
            .map(|(_, rect)| rect.right())
            .expect("More or Save in the toolstrip row");
        // Labelled: icon glyph + label per button; else six icon glyphs.
        let after: Vec<&(String, egui::Rect)> =
            row.iter().filter(|(_, rect)| rect.left() > start).collect();
        let n = if labelled { 12 } else { 6 };
        assert!(after.len() > n, "{size:?}: row after More: {after:?}");
        let group = &after[..n];
        let texts: Vec<&str> = group.iter().map(|(text, _)| text.as_str()).collect();
        if labelled {
            for label in DEBUG_LABELS {
                assert!(
                    texts.contains(&label),
                    "{size:?}: debug button {label:?} must be inline while paused: {texts:?}"
                );
            }
        } else {
            assert!(
                DEBUG_LABELS.iter().all(|l| !texts.contains(l)),
                "{size:?}: six debug icons inline: {texts:?}"
            );
        }
        // The group ends before the next item on the row (folder, Stop).
        assert!(
            group[n - 1].1.right() < after[n].1.left(),
            "{size:?}: debug group overlaps {:?}",
            after[n]
        );
        // The first debug button is Continue and works from the short row.
        let continue_pos = group[if labelled { 1 } else { 0 }].1.center();
        pointer_frame(&mut app, &ctx, size, continue_pos, true);
        pointer_frame(&mut app, &ctx, size, continue_pos, false);
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.debug_ui.paused || app.busy {
            assert!(Instant::now() < deadline, "{size:?}: Continue did not resume");
            frame_at(&mut app, &ctx, size, vec![]);
            std::thread::sleep(Duration::from_millis(10));
        }
        settle(&mut app, &ctx);
    }

    #[test]
    fn debug_toolbar_visible_while_paused_at_narrow_widths() {
        check_toolbar_visibility_at(egui::vec2(1200., 900.), true);
        check_toolbar_visibility_at(egui::vec2(1000., 900.), false);
    }

    /// Debug actions in row order.
    const STRIP_DEBUG: [&str; 6] = [
        "Continue",
        "Step",
        "Step In",
        "Step Out",
        "Run to Cursor",
        "Quit Debugging",
    ];
    /// The order in which debug icons stay inline on a short row.
    const STRIP_DEBUG_KEEP: [&str; 6] = [
        "Continue",
        "Quit Debugging",
        "Step",
        "Step In",
        "Step Out",
        "Run to Cursor",
    ];

    type StripWidget = (String, egui::accesskit::Role, egui::Rect);

    /// Controls in the accesskit tree (label, role, rect); containers,
    /// dividers and labels are left out. Menu buttons join their (empty)
    /// right text with a space, so labels are trimmed.
    fn strip_widgets(out: &egui::FullOutput) -> Vec<StripWidget> {
        use egui::accesskit::Role;
        let update = out
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("accesskit tree");
        update
            .nodes
            .iter()
            .filter_map(|(_, node)| {
                let role = node.role();
                if !matches!(
                    role,
                    Role::Button
                        | Role::CheckBox
                        | Role::Link
                        | Role::TextInput
                        | Role::ComboBox
                        | Role::RadioButton
                ) {
                    return None;
                }
                let b = node.bounds()?;
                Some((
                    node.label().unwrap_or_default().trim().to_owned(),
                    role,
                    egui::Rect::from_min_max(
                        egui::pos2(b.x0 as f32, b.y0 as f32),
                        egui::pos2(b.x1 as f32, b.y1 as f32),
                    ),
                ))
            })
            .collect()
    }

    /// A settled frame at `size` and the visible action row rect.
    fn strip_frame(
        app: &mut Workspace,
        ctx: &egui::Context,
        size: egui::Vec2,
    ) -> (egui::FullOutput, egui::Rect) {
        frame_at(app, ctx, size, vec![]);
        frame_at(app, ctx, size, vec![]);
        let out = frame_at(app, ctx, size, vec![]);
        let row = egui::containers::panel::PanelState::load(ctx, egui::Id::new("action_row"))
            .expect("action row shown")
            .outer_rect;
        (out, row.intersect(ctx.content_rect()))
    }

    fn strip_click(app: &mut Workspace, ctx: &egui::Context, size: egui::Vec2, pos: egui::Pos2) {
        pointer_frame(app, ctx, size, pos, true);
        pointer_frame(app, ctx, size, pos, false);
    }

    /// The row's controls: fully on screen and inside the row, no two overlap.
    fn strip_row_checked(
        out: &egui::FullOutput,
        strip: egui::Rect,
        screen: egui::Rect,
        what: &str,
    ) -> Vec<StripWidget> {
        let row: Vec<StripWidget> = strip_widgets(out)
            .into_iter()
            .filter(|(_, _, r)| strip.contains(r.center()))
            .collect();
        for (i, (label, _, rect)) in row.iter().enumerate() {
            assert!(
                strip.contains_rect(*rect) && screen.contains_rect(*rect),
                "{what}: {label:?} at {rect:?} is clipped (row {strip:?}, window {screen:?})"
            );
            for (other, _, r) in &row[i + 1..] {
                let overlap = rect.intersect(*r);
                assert!(
                    overlap.width() <= 0.5 || overlap.height() <= 0.5,
                    "{what}: {label:?} {rect:?} overlaps {other:?} {r:?}"
                );
            }
        }
        row
    }

    /// Opens the toolstrip "More" (in `row`) and returns the menu's controls.
    fn strip_more_menu(
        app: &mut Workspace,
        ctx: &egui::Context,
        size: egui::Vec2,
        row: &[StripWidget],
        strip: egui::Rect,
    ) -> (egui::Rect, Vec<StripWidget>) {
        let more = row
            .iter()
            .find(|(l, role, _)| l == "More" && *role == egui::accesskit::Role::Button)
            .map(|(_, _, r)| *r)
            .unwrap_or_else(|| panic!("{size:?}: no \"More\" in the row {row:?}"));
        strip_click(app, ctx, size, more.center());
        let (out, _) = strip_frame(app, ctx, size);
        assert!(egui::Popup::is_any_open(ctx), "{size:?}: \"More\" did not open");
        let menu = strip_widgets(&out)
            .into_iter()
            .filter(|(_, _, r)| !strip.contains(r.center()))
            .collect();
        (more, menu)
    }

    /// Paused at `size`: every debug action is an inline button fully inside
    /// the row (no overlap, not clipped) or an item of "More", exactly once.
    /// Returns the inline actions.
    fn check_debug_strip_at(
        app: &mut Workspace,
        ctx: &egui::Context,
        size: egui::Vec2,
    ) -> Vec<&'static str> {
        let (out, strip) = strip_frame(app, ctx, size);
        let screen = ctx.content_rect();
        let what = format!("paused {size:?}");
        let row = strip_row_checked(&out, strip, screen, &what);
        let all = strip_widgets(&out);
        let mut inline = Vec::new();
        for label in STRIP_DEBUG {
            let found: Vec<&StripWidget> = all.iter().filter(|(l, _, _)| l == label).collect();
            assert!(found.len() <= 1, "{what}: {label:?} drawn twice: {found:?}");
            if let Some((_, role, rect)) = found.first() {
                assert_eq!(*role, egui::accesskit::Role::Button, "{what}: {label:?}");
                assert!(
                    strip.contains(rect.center()),
                    "{what}: {label:?} at {rect:?} is not in the row {strip:?}"
                );
                inline.push(label);
            }
        }
        // Trailing steps leave first; Continue and Quit Debugging stay longest.
        let mut kept = STRIP_DEBUG_KEEP[..inline.len()].to_vec();
        kept.sort_by_key(|l| STRIP_DEBUG.iter().position(|d| d == l));
        assert_eq!(inline, kept, "{what}: wrong debug actions kept inline");
        eprintln!(
            "{what}: row {:?}",
            row.iter()
                .map(|(l, _, r)| format!("{l}@{:.0}-{:.0}", r.left(), r.right()))
                .collect::<Vec<_>>()
        );
        if inline.len() == STRIP_DEBUG.len() {
            return inline;
        }
        let (more, menu) = strip_more_menu(app, ctx, size, &row, strip);
        for label in STRIP_DEBUG {
            let items: Vec<&StripWidget> = menu.iter().filter(|(l, _, _)| l == label).collect();
            if inline.contains(&label) {
                assert!(items.is_empty(), "{what}: {label:?} inline and in \"More\"");
                continue;
            }
            assert_eq!(items.len(), 1, "{what}: {label:?} once in \"More\": {menu:?}");
            let (_, role, rect) = items[0];
            assert_eq!(*role, egui::accesskit::Role::Button, "{what}: {label:?}");
            assert!(
                screen.contains_rect(*rect),
                "{what}: \"More\" item {label:?} at {rect:?} is clipped"
            );
        }
        strip_click(app, ctx, size, more.center());
        strip_frame(app, ctx, size);
        assert!(!egui::Popup::is_any_open(ctx), "{what}: \"More\" did not close");
        inline
    }

    /// Clicks debug action `label` inline or, when it left the row, in "More".
    fn click_strip_debug_action(
        app: &mut Workspace,
        ctx: &egui::Context,
        size: egui::Vec2,
        label: &str,
    ) {
        let (out, strip) = strip_frame(app, ctx, size);
        let row: Vec<StripWidget> = strip_widgets(&out)
            .into_iter()
            .filter(|(_, _, r)| strip.contains(r.center()))
            .collect();
        let pos = match row.iter().find(|(l, _, _)| l == label) {
            Some((_, _, r)) => r.center(),
            None => {
                let (_, menu) = strip_more_menu(app, ctx, size, &row, strip);
                menu.iter()
                    .find(|(l, _, _)| l == label)
                    .unwrap_or_else(|| panic!("{size:?}: {label:?} neither inline nor in More"))
                    .2
                    .center()
            }
        };
        strip_click(app, ctx, size, pos);
    }

    #[test]
    fn debug_toolbar_overflows_into_more_without_clipping_at_short_widths() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        ctx.enable_accesskit();
        let (canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "toolbar_more.m",
            "x = 1;\ny = 2;\nz = 3;\n",
        );
        click_gutter(&mut app, &ctx, doc_id, 2);
        let screen600 = egui::vec2(600., 900.);

        // Not paused at 600 px: no debug action anywhere, nothing clipped.
        let idle_row = |app: &mut Workspace, what: &str| {
            let (out, strip) = strip_frame(app, &ctx, screen600);
            for label in STRIP_DEBUG {
                assert!(
                    !strip_widgets(&out).iter().any(|(l, _, _)| l == label),
                    "{what}: {label:?} shown while not paused"
                );
            }
            let row = strip_row_checked(&out, strip, ctx.content_rect(), what);
            (row, strip)
        };
        let (idle_before, strip) = idle_row(&mut app, "idle 600 px");
        eprintln!("idle 600 px: row {idle_before:?}");
        if idle_before.iter().any(|(l, _, _)| l == "More") {
            let (more, menu) = strip_more_menu(&mut app, &ctx, screen600, &idle_before, strip);
            assert!(
                !menu.iter().any(|(l, _, _)| STRIP_DEBUG.contains(&l.as_str())),
                "idle 600 px: debug actions in \"More\": {menu:?}"
            );
            strip_click(&mut app, &ctx, screen600, more.center());
            strip_frame(&mut app, &ctx, screen600);
            assert!(!egui::Popup::is_any_open(&ctx));
        }

        app.run("toolbar_more".into());
        wait_for_pause(&mut app, &ctx);
        let mut inline_at = Vec::new();
        for width in [1200., 1000., 760., 600., 480.] {
            let inline = check_debug_strip_at(&mut app, &ctx, egui::vec2(width, 900.));
            inline_at.push((width, inline));
        }
        eprintln!("inline debug actions per width: {inline_at:?}");
        assert_eq!(inline_at[0].1.len(), 6, "1200 px: all six inline");
        assert_eq!(inline_at[1].1.len(), 6, "1000 px: all six inline as icons");
        for (width, inline) in &inline_at[2..4] {
            assert!(
                inline.contains(&"Continue") && inline.contains(&"Quit Debugging"),
                "{width} px: Continue and Quit Debugging stay inline: {inline:?}"
            );
        }

        // An action that left the row works from "More".
        let narrow = egui::vec2(480., 900.);
        click_strip_debug_action(&mut app, &ctx, narrow, "Step");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !(app.debug_ui.paused
            && app.answer.waiting()
            && app.debug_ui.current_location == Some((canonical.clone(), 3)))
        {
            assert!(Instant::now() < deadline, "Step from 480 px did not reach line 3");
            frame_at(&mut app, &ctx, narrow, vec![]);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            app.console.iter().any(|l| l.contains("K>> dbstep")),
            "Step must echo dbstep: {:?}",
            app.console
        );
        click_strip_debug_action(&mut app, &ctx, narrow, "Quit Debugging");
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.debug_ui.paused || app.busy {
            assert!(Instant::now() < deadline, "Quit Debugging from 480 px did not stop");
            frame_at(&mut app, &ctx, narrow, vec![]);
            std::thread::sleep(Duration::from_millis(10));
        }
        settle(&mut app, &ctx);
        // Variables from the run would add Plot in Command mode.
        app.run("clear".into());
        settle(&mut app, &ctx);

        // The idle row at 600 px is the same as before the pause.
        let (idle_after, _) = idle_row(&mut app, "idle 600 px after quit");
        assert_eq!(idle_before, idle_after, "idle row changed after debugging");
    }

    #[test]
    fn debug_toolbar_step_in_step_out_continue_quit_and_call_stack_workspace() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let callee_path = dir.path().join("callee_fn.m");
        std::fs::write(
            &callee_path,
            "function out = callee_fn(p)\n    inner_v = p + 10;\n    out = inner_v * 2;\nend\n",
        )
        .unwrap();
        let callee_canonical = debug_ui::canonical_key(&callee_path);
        let (caller_canonical, caller_doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "caller_script.m",
            "top_v = 5;\nres = callee_fn(top_v);\nafter_v = res + 1;\nfinal_v = after_v * 3;\n",
        );

        click_gutter(&mut app, &ctx, caller_doc_id, 2);
        click_gutter(&mut app, &ctx, caller_doc_id, 4);

        app.run("caller_script".into());
        wait_for_pause(&mut app, &ctx);
        assert_eq!(
            app.debug_ui.current_location,
            Some((caller_canonical.clone(), 2))
        );

        // Step In enters callee_fn at line 2.
        click_label_at(&mut app, &ctx, SIZE, "Step In");
        let out = wait_for_pause(&mut app, &ctx);
        assert!(
            app.console.iter().any(|l| l.contains("dbstep in")),
            "Step In must echo dbstep in: {:?}",
            app.console
        );
        assert_eq!(
            app.debug_ui.current_location,
            Some((callee_canonical.clone(), 2))
        );
        assert!(has_text(&out, "callee_fn (line 2)"));
        assert!(has_text(&out, "caller_script (line 2)"));
        assert!(
            panels::painted_headers(&ctx)
                .iter()
                .any(|(t, _)| t.contains("callee_fn")),
            "Workspace header should show frame name: {:?}",
            panels::painted_headers(&ctx)
        );
        assert!(has_text(&out, "p"));
        assert!(!has_text(&out, "top_v"));

        // Step moves the arrow one line inside callee_fn (line 2 -> line 3).
        click_label_at(&mut app, &ctx, SIZE, "Step");
        let out = wait_for_pause(&mut app, &ctx);
        assert!(
            app.console.iter().any(|l| l.contains("K>> dbstep")),
            "Step must echo dbstep: {:?}",
            app.console
        );
        assert_eq!(
            app.debug_ui.current_location,
            Some((callee_canonical.clone(), 3))
        );
        assert!(has_text(&out, "inner_v"));

        // Click caller frame in Function Call Stack box -> Workspace switches & K>> evaluates in caller.
        click_label_at(&mut app, &ctx, SIZE, "caller_script (line 2)");
        let out = wait_for_pause(&mut app, &ctx);
        assert_eq!(
            app.debug_ui.snapshot.stack.as_ref().and_then(|s| s.selected),
            Some(1)
        );
        assert!(
            panels::painted_headers(&ctx)
                .iter()
                .any(|(t, _)| t.contains("caller_script")),
            "Workspace header should show caller frame: {:?}",
            panels::painted_headers(&ctx)
        );
        assert!(has_text(&out, "top_v"));
        assert!(!has_text(&out, "inner_v"));
        let green = tokens::palette(&ctx).debug_current;
        assert!(
            out.shapes
                .iter()
                .any(|s| has_hollow_arrow_color(&s.shape, green)),
            "selected caller frame must show hollow green marker"
        );
        assert!(
            !out.shapes.iter().any(|s| has_arrow_color(&s.shape, green)),
            "caller file must not show solid green arrow"
        );

        let console_before = app.console.len();
        send_debug_command(&mut app, &ctx, "top_v");
        wait_for_pause(&mut app, &ctx);
        assert!(
            app.console[console_before..]
                .iter()
                .any(|l| l.contains('5')),
            "evaluating variable at K>> must use clicked caller frame: {:?}",
            &app.console[console_before..]
        );

        // Return to callee_fn, then type dbup at K>> without clicking -> stack & Workspace refresh.
        click_label_at(&mut app, &ctx, SIZE, "callee_fn (line 3)");
        let out = wait_for_pause(&mut app, &ctx);
        assert_eq!(
            app.debug_ui.snapshot.stack.as_ref().and_then(|s| s.selected),
            Some(0)
        );
        assert!(has_text(&out, "inner_v"));

        send_debug_command(&mut app, &ctx, "dbup");
        let out = wait_for_pause(&mut app, &ctx);
        assert_eq!(
            app.debug_ui.snapshot.stack.as_ref().and_then(|s| s.selected),
            Some(1)
        );
        assert!(has_text(&out, "top_v"));
        assert!(!has_text(&out, "inner_v"));

        // Step Out returns to caller_script line 3.
        click_label_at(&mut app, &ctx, SIZE, "Step Out");
        wait_for_pause(&mut app, &ctx);
        assert!(
            app.console.iter().any(|l| l.contains("dbstep out")),
            "Step Out must echo dbstep out: {:?}",
            app.console
        );
        assert_eq!(
            app.debug_ui.current_location,
            Some((caller_canonical.clone(), 3))
        );

        // Continue runs to the next breakpoint at line 4.
        click_label_at(&mut app, &ctx, SIZE, "Continue");
        wait_for_pause(&mut app, &ctx);
        assert!(
            app.console.iter().any(|l| l.contains("dbcont")),
            "Continue must echo dbcont: {:?}",
            app.console
        );
        assert_eq!(
            app.debug_ui.current_location,
            Some((caller_canonical.clone(), 4))
        );

        // Quit Debugging returns to >>, restores base Workspace, and does not run line 4.
        click_label_at(&mut app, &ctx, SIZE, "Quit Debugging");
        settle(&mut app, &ctx);
        assert!(!app.debug_ui.paused);
        assert!(
            app.console.iter().any(|l| l.contains("dbquit")),
            "Quit Debugging must echo dbquit: {:?}",
            app.console
        );
        assert!(
            !app.variables.contains_key("final_v"),
            "Quit Debugging must stop before executing line 4"
        );
        assert!(
            panels::painted_headers(&ctx)
                .iter()
                .any(|(t, _)| t == "Workspace"),
            "Workspace header should return to base title after debugging ends"
        );
    }

    #[test]
    fn debug_run_to_cursor_stops_on_caret_line_and_clears_temp_breakpoint() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "rtc_script.m",
            "a = 1;\nb = 2;\nc = 3;\nd = 4;\ne = 5;\n",
        );
        click_gutter(&mut app, &ctx, doc_id, 2);

        app.run("rtc_script".into());
        wait_for_pause(&mut app, &ctx);
        assert_eq!(app.debug_ui.current_location, Some((canonical.clone(), 2)));

        // Place caret at start of line 4 ("d = 4;\n").
        let line4_offset = "a = 1;\nb = 2;\nc = 3;\n".chars().count();
        app.editor.jump = Some((doc_id, line4_offset..line4_offset));
        frame_at(&mut app, &ctx, SIZE, vec![]);

        click_label_at(&mut app, &ctx, SIZE, "Run to Cursor");
        wait_for_pause(&mut app, &ctx);
        assert_eq!(app.debug_ui.current_location, Some((canonical.clone(), 4)));
        assert!(app.debug_ui.temp_breakpoint.is_none());

        click_label_at(&mut app, &ctx, SIZE, "Continue");
        settle(&mut app, &ctx);
        let status = dbstatus_lines(&mut app, &ctx);
        assert!(
            !status.iter().any(|l| l.contains("line 4")),
            "temporary Run to Cursor breakpoint must be removed: {status:?}"
        );
        assert!(
            status.iter().any(|l| l.contains("line 2")),
            "user breakpoint at line 2 must remain: {status:?}"
        );
        assert_eq!(
            app.variables["e"]
                .scalar(0, 0)
                .unwrap()
                .into_real()
                .unwrap(),
            5.
        );
    }

    #[test]
    fn debug_f10_shortcut_steps_one_line_while_paused() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "f10_step.m",
            "x = 10;\ny = x + 1;\nz = y + 2;\n",
        );
        click_gutter(&mut app, &ctx, doc_id, 2);

        app.run("f10_step".into());
        wait_for_pause(&mut app, &ctx);
        assert_eq!(app.debug_ui.current_location, Some((canonical.clone(), 2)));

        press_key(&mut app, &ctx, egui::Key::F10, egui::Modifiers::NONE);
        wait_for_pause(&mut app, &ctx);
        assert_eq!(app.debug_ui.current_location, Some((canonical.clone(), 3)));
        assert!(
            app.console.iter().any(|l| l.contains("dbstep")),
            "F10 must echo dbstep: {:?}",
            app.console
        );

        // Shift+F5 quits debugging.
        press_key(&mut app, &ctx, egui::Key::F5, egui::Modifiers::SHIFT);
        settle(&mut app, &ctx);
        assert!(!app.debug_ui.paused);
        assert!(!app.variables.contains_key("z"));
    }

    fn frame_at_time(
        app: &mut Workspace,
        ctx: &egui::Context,
        time: f64,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                time: Some(time),
                events,
                ..Default::default()
            },
            |root| app.ui(root),
        )
    }

    fn collect_text_shapes(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(shape: &egui::epaint::Shape, out: &mut Vec<String>) {
            match shape {
                egui::epaint::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::epaint::Shape::Vec(v) => {
                    for s in v {
                        walk(s, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for s in shapes {
            walk(&s.shape, &mut out);
        }
        out
    }

    fn ident_screen_pos(app: &Workspace, needle: &str, char_offset: usize) -> egui::Pos2 {
        let doc = &app.documents[app.active];
        let byte = doc
            .text
            .find(needle)
            .unwrap_or_else(|| panic!("needle {needle:?} not found in {:?}", doc.text));
        let char_idx = doc.text[..byte].chars().count() + char_offset;
        let galley = app
            .editor
            .last_galley
            .as_ref()
            .expect("editor galley must be recorded");
        let galley_pos = app
            .editor
            .last_galley_pos
            .expect("editor galley_pos must be recorded");
        let rect = galley.pos_from_cursor(egui::text::CCursor::new(char_idx));
        galley_pos + egui::vec2(rect.left() + 2., rect.center().y)
    }

    fn hover_and_wait(
        app: &mut Workspace,
        ctx: &egui::Context,
        pos: egui::Pos2,
        expected_expr: Option<&str>,
    ) -> egui::FullOutput {
        // Advance monotonically from egui's current logical clock.
        let t_start = ctx.input(|i| i.time) + 0.05;
        // First frame at t_start registers the hover target.
        frame_at_time(app, ctx, t_start, vec![egui::Event::PointerMoved(pos)]);
        // Advance past the 400 ms delay and poll until the worker answers (if paused).
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut t = t_start + 0.5;
        loop {
            let _out = frame_at_time(app, ctx, t, vec![egui::Event::PointerMoved(pos)]);
            let done = match expected_expr {
                Some(expr) if app.debug_ui.paused => app.debug_ui.hover.cache.contains_key(expr),
                _ => true,
            };
            if done {
                // One more frame so the cached value paints into FullOutput.
                return frame_at_time(app, ctx, t + 0.05, vec![egui::Event::PointerMoved(pos)]);
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for hover lookup of {expected_expr:?} (paused={}, seen={}, target={:?}, in_flight={:?}, cache={:?}, pos={pos:?}, galley_pos={:?})",
                app.debug_ui.paused,
                app.debug_ui.hover.seen_this_frame,
                app.debug_ui.hover.target,
                app.debug_ui.hover.in_flight,
                app.debug_ui.hover.cache.keys().collect::<Vec<_>>(),
                app.editor.last_galley_pos,
            );
            t += 0.02;
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn debug_hover_tooltip_present_absent_and_cleared_after_continue() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let source =
            "x = [1 2 3];\ns.a.b = 42;\nbig = (1:30)';\ny = x(1) + s.a.b + big(1);\nz = notavar;\n";
        let (_canonical, doc_id) =
            open_saved_script(&mut app, &ctx, dir.path(), "hover_demo.m", source);
        frame_at(&mut app, &ctx, SIZE, vec![]);

        // Not paused -> hovering x for > 400 ms shows no tooltip.
        let pos_x = ident_screen_pos(&app, "x = [1 2 3]", 0);
        let out = hover_and_wait(&mut app, &ctx, pos_x, None);
        let texts = collect_text_shapes(&out.shapes);
        assert!(
            !texts.iter().any(|t| t.contains("x: 1x3 double")),
            "must not show hover tooltip when not paused: {texts:?}"
        );

        // Set breakpoint on line 4 (`y = ...`) and run.
        click_gutter(&mut app, &ctx, doc_id, 4);
        app.run("hover_demo".into());
        wait_for_pause(&mut app, &ctx);
        frame_at(&mut app, &ctx, SIZE, vec![]);

        // Hover x: before 400 ms, no tooltip yet.
        let pos_x = ident_screen_pos(&app, "x = [1 2 3]", 0);
        let t0 = ctx.input(|i| i.time) + 0.05;
        frame_at_time(&mut app, &ctx, t0, vec![egui::Event::PointerMoved(pos_x)]);
        let early = frame_at_time(&mut app, &ctx, t0 + 0.1, vec![egui::Event::PointerMoved(pos_x)]);
        assert!(
            !collect_text_shapes(&early.shapes)
                .iter()
                .any(|t| t.contains("x: 1x3 double")),
            "tooltip must wait for ~400 ms hover delay"
        );

        // After 400 ms: tooltip shows header and Command Window value preview.
        let out = hover_and_wait(&mut app, &ctx, pos_x, Some("x"));
        let texts = collect_text_shapes(&out.shapes);
        assert!(
            texts.iter().any(|t| t.contains("x: 1x3 double")),
            "expected x header tooltip: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("1") && t.contains("2") && t.contains("3")),
            "expected x value preview: {texts:?}"
        );

        // Struct field chain s.a.b (hovering `b`).
        let pos_sab = ident_screen_pos(&app, "s.a.b = 42", 4);
        let out = hover_and_wait(&mut app, &ctx, pos_sab, Some("s.a.b"));
        let texts = collect_text_shapes(&out.shapes);
        assert!(
            texts.iter().any(|t| t.contains("s.a.b: 1x1 double")),
            "expected s.a.b header tooltip: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("42")),
            "expected s.a.b value preview: {texts:?}"
        );

        // Large column vector `big` is truncated to <= 10 lines with "..." after.
        let pos_big = ident_screen_pos(&app, "big = (1:30)", 0);
        let out = hover_and_wait(&mut app, &ctx, pos_big, Some("big"));
        let texts = collect_text_shapes(&out.shapes);
        assert!(
            texts.iter().any(|t| t.contains("big: 30x1 double")),
            "expected big header tooltip: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.ends_with("...")),
            "expected truncated preview ending in ...: {texts:?}"
        );

        // Non-variable identifier `notavar` -> no tooltip.
        let pos_nv = ident_screen_pos(&app, "notavar", 2);
        let out = hover_and_wait(&mut app, &ctx, pos_nv, Some("notavar"));
        assert_eq!(app.debug_ui.hover.cache.get("notavar"), Some(&None));
        let texts = collect_text_shapes(&out.shapes);
        assert!(
            !texts.iter().any(|t| t.contains("notavar:")),
            "non-variable must not show tooltip: {texts:?}"
        );

        // Quit debugging -> tooltip disappears and stays absent.
        send_debug_command(&mut app, &ctx, "dbquit");
        settle(&mut app, &ctx);
        assert!(!app.debug_ui.paused);
        let out = hover_and_wait(&mut app, &ctx, pos_x, None);
        let texts = collect_text_shapes(&out.shapes);
        assert!(
            !texts.iter().any(|t| t.contains("x: 1x3 double")),
            "tooltip must not show after debugging ends: {texts:?}"
        );
    }

    #[test]
    fn debug_hover_tooltip_changes_value_on_frame_switch_and_works_in_other_open_file() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let outer_src = "function r = outer_hv()\nval = 100;\nr = inner_hv();\nend\n";
        let inner_src = "function y = inner_hv()\nval = 777;\ny = val + 1;\nend\n";
        let outer_path = dir.path().join("outer_hv.m");
        std::fs::write(&outer_path, outer_src).unwrap();
        let (_inner_canon, inner_doc_id) =
            open_saved_script(&mut app, &ctx, dir.path(), "inner_hv.m", inner_src);
        let outer_doc = Document::open(&outer_path).unwrap();
        app.documents.push(outer_doc);
        let outer_idx = app.documents.len() - 1;
        app.active = 0;
        settle(&mut app, &ctx);

        // Breakpoint in inner_hv.m line 3 (`y = val + 1;`).
        click_gutter(&mut app, &ctx, inner_doc_id, 3);
        app.run("outer_hv".into());
        wait_for_pause(&mut app, &ctx);
        frame_at(&mut app, &ctx, SIZE, vec![]);

        // Selected frame is inner_hv -> hovering `val` shows 777.
        let pos_inner_val = ident_screen_pos(&app, "val = 777", 0);
        let out = hover_and_wait(&mut app, &ctx, pos_inner_val, Some("val"));
        let texts = collect_text_shapes(&out.shapes);
        assert!(
            texts.iter().any(|t| t.contains("val: 1x1 double")),
            "expected val header in inner frame: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.trim() == "777"),
            "expected inner frame value 777: {texts:?}"
        );

        // Switch editor tab to outer_hv.m while still paused in inner_hv:
        // values still come from the SELECTED frame (inner_hv -> 777).
        app.activate_script_index(outer_idx);
        frame_at(&mut app, &ctx, SIZE, vec![]);
        let pos_outer_val = ident_screen_pos(&app, "val = 100", 0);
        let out = hover_and_wait(&mut app, &ctx, pos_outer_val, Some("val"));
        let texts = collect_text_shapes(&out.shapes);
        assert!(
            texts.iter().any(|t| t.trim() == "777"),
            "hovering in another open file must still show selected frame value 777: {texts:?}"
        );

        // Switch selected frame up to outer_hv via dbup -> cache invalidates, value becomes 100.
        send_debug_command(&mut app, &ctx, "dbup");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            frame_at(&mut app, &ctx, SIZE, vec![]);
            if app.debug_ui.paused_frame_label() == "outer_hv" {
                break;
            }
            assert!(Instant::now() < deadline, "timed out waiting for dbup");
            std::thread::sleep(Duration::from_millis(10));
        }
        let pos_outer_val = ident_screen_pos(&app, "val = 100", 0);
        let out = hover_and_wait(&mut app, &ctx, pos_outer_val, Some("val"));
        let texts = collect_text_shapes(&out.shapes);
        assert!(
            texts.iter().any(|t| t.contains("val: 1x1 double")),
            "expected val header in outer frame: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.trim() == "100"),
            "expected outer frame value 100 after dbup: {texts:?}"
        );

        // Continue finishes the run and clears tooltips.
        send_debug_command(&mut app, &ctx, "dbcont");
        settle(&mut app, &ctx);
        assert!(!app.debug_ui.paused);
        let out = hover_and_wait(&mut app, &ctx, pos_outer_val, None);
        let texts = collect_text_shapes(&out.shapes);
        assert!(
            !texts.iter().any(|t| t.contains("val: 1x1 double")),
            "tooltip must be absent after Continue: {texts:?}"
        );
    }

    #[test]
    fn breakpoint_set_while_loop_runs_pauses_at_k_prompt() {
        let (ctx, mut app, dir) = new_app_in_tempdir();
        let (canonical, doc_id) = open_saved_script(
            &mut app,
            &ctx,
            dir.path(),
            "spin_bp.m",
            "while true\nx = 1;\nend\n",
        );

        // Start the infinite loop without any breakpoints set.
        app.run("spin_bp".into());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.busy {
            frame_at(&mut app, &ctx, SIZE, vec![]);
            assert!(Instant::now() < deadline, "timed out waiting for busy");
            std::thread::sleep(Duration::from_millis(5));
        }

        // Click the gutter at line 2 while the loop is running (do not call settle).
        let pos = gutter_center(&ctx, doc_id, 2);
        pointer_frame(&mut app, &ctx, SIZE, pos, true);
        pointer_frame(&mut app, &ctx, SIZE, pos, false);

        wait_for_pause(&mut app, &ctx);
        assert!(app.debug_ui.paused);
        assert_eq!(app.debug_ui.current_location, Some((canonical, 2)));
        assert!(
            app.console.iter().any(|l| l.starts_with("K>>")),
            "Command Window must show K>> prompt: {:?}",
            app.console
        );

        send_debug_command(&mut app, &ctx, "dbquit");
        settle(&mut app, &ctx);
        assert!(!app.debug_ui.paused);
    }
}
