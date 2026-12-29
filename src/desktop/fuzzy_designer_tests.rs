// App numbers are checked against independent engine evalfis/gensurf calls on
// the FIS built by the exported script. No MATLAB process or app-only oracle.
mod fuzzy_designer_tests {
    use super::*;
    use apps::{
        App, AppKind, Host, Snapshot,
        fuzzy_designer::{self, FuzzyDesigner, View},
    };
    use matrust::{Array, Engine, engine::fuzzy_app_hooks};

    fn settle(h: &mut Host<FuzzyDesigner>) {
        let ctx = egui::Context::default();
        let ws = Snapshot::default();
        let until = Instant::now() + Duration::from_secs(30);
        let mut idle = 0;
        while idle < 2 {
            h.refresh(&ctx, &ws);
            if h.running() {
                idle = 0;
            } else {
                idle += 1;
            }
            assert!(Instant::now() < until, "{}", h.status().0);
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn good(h: &Host<FuzzyDesigner>) {
        assert_eq!(
            h.status().1,
            toolkits::AppStatus::Success,
            "{}",
            h.status().0
        );
    }
    fn nums(e: &Engine, name: &str) -> Vec<f64> {
        let Some(Array::Numeric(m)) = e.array(name) else {
            panic!("missing {name}")
        };
        m.data().to_vec()
    }
    fn close(a: &[f64], b: &[f64]) {
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(b) {
            assert!((a - b).abs() < 1e-12, "{a} != {b}");
        }
    }
    fn setup(sugeno: bool) -> Host<FuzzyDesigner> {
        let mut h = Host::new(FuzzyDesigner::default());
        h.app.import(fuzzy_designer::empty(sugeno)).unwrap();
        settle(&mut h);
        good(&h);
        for name in ["drive", "load"] {
            h.app.add_variable(false, name, "[0 1]").unwrap();
            settle(&mut h);
            good(&h);
        }
        h.app.add_variable(true, "command", "[0 1]").unwrap();
        settle(&mut h);
        good(&h);
        for i in 0..2 {
            h.app.output_variable = false;
            h.app.variable = i;
            for (name, p) in [("low", "[0 0 1]"), ("high", "[0 1 1]")] {
                h.app.add_member(name, "trimf", p, false).unwrap();
                settle(&mut h);
                good(&h);
            }
        }
        h.app.output_variable = true;
        h.app.variable = 0;
        if sugeno {
            h.app
                .add_member("low", "linear", "[0.2 0.3 0.1]", false)
                .unwrap();
            settle(&mut h);
            good(&h);
            h.app
                .add_member("high", "linear", "[0.4 -0.1 0.6]", false)
                .unwrap();
            settle(&mut h);
            good(&h);
        } else {
            for (name, p) in [("low", "[0 0 1]"), ("high", "[0 1 1]")] {
                h.app.add_member(name, "trimf", p, false).unwrap();
                settle(&mut h);
                good(&h);
            }
        }
        h.app
            .set_rule(
                "If drive is low and load is low then command is low (0.7)",
                None,
            )
            .unwrap();
        settle(&mut h);
        good(&h);
        h.app
            .set_rule(
                "If drive is high or load is high then command is high (1)",
                None,
            )
            .unwrap();
        settle(&mut h);
        good(&h);
        h
    }
    fn export(h: &mut Host<FuzzyDesigner>, e: &mut Engine) {
        let Some(toolkits::Action::ExportScript(code)) = h.export(&Snapshot::default()) else {
            panic!()
        };
        apps::execute_export(e, &code).unwrap();
    }
    #[test]
    fn fuzzy_designer_mamdani_and_sugeno_linear_replay_export_and_grid() {
        for sugeno in [false, true] {
            let mut h = setup(sugeno);
            h.app.input_values = vec![0.25, 0.75];
            settle(&mut h);
            good(&h);
            let mut e = Engine::default();
            export(&mut h, &mut e);
            let grid = "[0 0;0.25 0.75;0.5 0.5;0.75 0.25;1 1]";
            e.execute(&format!("expected=evalfis(fuzzySystem,{grid});"))
                .unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("exported.fis");
            e.execute(&format!("writefis(fuzzySystem,'{}');", path.display()))
                .unwrap();
            let mut fresh = Engine::default();
            fresh
                .execute(&format!("exported=readfis('{}');", path.display()))
                .unwrap();
            let Some(toolkits::Action::SaveAppScript(AppKind::FuzzyLogicDesigner, code)) =
                h.generate(&Snapshot::default(), 0)
            else {
                panic!()
            };
            assert!(
                code.contains("addInput") && code.contains("addMF") && code.contains("addRule")
            );
            fresh.execute(&code).unwrap();
            fresh
                .execute(&format!(
                    "same=isequal(exported,fuzzySystem);actual=evalfis(fuzzySystem,{grid});"
                ))
                .unwrap();
            assert!(matches!(fresh.array("same"),Some(Array::Logical(m)) if m.data()==[1]));
            close(&nums(&fresh, "actual"), &nums(&e, "expected"));
            e.execute("[y,im,ro,ag,fr]=evalfis(fuzzySystem,[0.25 0.75]);")
                .unwrap();
            let r = h.app.current.as_ref().unwrap();
            close(&r.values, &nums(&e, "y"));
            close(&r.firing, &nums(&e, "fr"));
            close(&r.aggregate, &nums(&e, "ag"));
            assert_eq!(r.rules.len(), 2);
            assert!(r.rules[0].contains("If"));
        }
    }
    #[test]
    fn fuzzy_designer_fixture_open_export_and_roundtrip() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/apps/fuzzy/handmade.fis");
        let mut h = Host::new(FuzzyDesigner::default());
        h.app.open_file(path.to_str().unwrap()).unwrap();
        settle(&mut h);
        good(&h);
        assert_eq!(h.app.system.name, "workshop's controller");
        assert_eq!(h.app.system.rules.len(), 2);
        let mut e = Engine::default();
        export(&mut h, &mut e);
        e.execute(&format!(
            "original=readfis('{}');same=isequal(original,fuzzySystem);",
            path.display()
        ))
        .unwrap();
        assert!(matches!(e.array("same"),Some(Array::Logical(m)) if m.data()==[1]));
        assert_eq!(
            fuzzy_app_hooks::snapshot(&e, "original").unwrap(),
            h.app.system
        );
    }
    #[test]
    fn fuzzy_designer_invalid_fields_keep_last_good_and_rule_edit() {
        let mut h = setup(false);
        let original = h.app.system.clone();
        let y = h.app.current.as_ref().unwrap().values.clone();
        h.app.add_member("broken", "gaussmf", "[1]", false).unwrap();
        settle(&mut h);
        assert_eq!(h.status().1, toolkits::AppStatus::Error);
        assert_eq!(h.app.system, original);
        close(&h.app.current.as_ref().unwrap().values, &y);
        h.app
            .set_rule("If drive is missing then command is high", Some(0))
            .unwrap();
        settle(&mut h);
        assert_eq!(h.status().1, toolkits::AppStatus::Error);
        assert_eq!(h.app.system, original);
        assert!(
            h.app
                .add_member("x", "trimf", "[0 1];evil=1", false)
                .is_err()
        );
        assert!(h.app.error.is_some());
        assert!(h.app.add_variable(false, "bad", "[0 Inf]").is_err());
        h.app
            .set_rule("If drive is not low then command is high (0.5)", Some(0))
            .unwrap();
        settle(&mut h);
        good(&h);
        assert_eq!(h.app.system.rules[0].antecedent, [-1., 0.]);
        assert_eq!(h.app.system.rules[0].weight, 0.5);
    }
    #[test]
    fn fuzzy_designer_remove_variable_matches_engine_and_adjusts_linear() {
        for sugeno in [false, true] {
            let mut h = setup(sugeno);
            let mut e = Engine::default();
            export(&mut h, &mut e);
            e.execute("fuzzySystem=removeInput(fuzzySystem,'drive');")
                .unwrap();
            let expected = fuzzy_app_hooks::snapshot(&e, "fuzzySystem").unwrap();
            h.app.remove_variable(false, 0).unwrap();
            settle(&mut h);
            good(&h);
            assert_eq!(h.app.system, expected);
            assert_eq!(h.app.input_values.len(), 1);
        }
    }
    #[test]
    fn fuzzy_designer_surface_matches_gensurf_two_inputs_and_curve() {
        let mut h = setup(false);
        h.app.view = View::Surface;
        h.app.grid = 9;
        h.app.input_values = vec![0.2, 0.7];
        settle(&mut h);
        good(&h);
        let mut e = Engine::default();
        export(&mut h, &mut e);
        e.execute("[x,y,z]=gensurf(fuzzySystem,gensurfOptions('NumGridPoints',9,'ReferenceInputs',[0.2 0.7]));").unwrap();
        let r = h.app.current.as_ref().unwrap();
        close(&r.surface_x, &nums(&e, "x"));
        close(&r.surface_y, &nums(&e, "y"));
        close(&r.surface_z, &nums(&e, "z"));
        h.app.remove_variable(false, 1).unwrap();
        settle(&mut h);
        good(&h);
        export(&mut h, &mut e);
        e.execute("[x,y,z]=gensurf(fuzzySystem,gensurfOptions('NumGridPoints',9));")
            .unwrap();
        let r = h.app.current.as_ref().unwrap();
        assert!(r.surface_y.is_empty());
        close(&r.surface_x, &nums(&e, "x"));
        close(&r.surface_z, &nums(&e, "z"));
    }
    #[test]
    fn fuzzy_designer_names_and_atomic_export_rollback() {
        let mut h = setup(false);
        for bad in [
            "x;evil=1",
            "a(1)",
            "end",
            "mrexp_old",
            "mrexp_had",
            "matrust_export_error",
            "mrexp_complete",
            "app_fuzzy_y",
        ] {
            h.app.name = bad.into();
            assert!(h.app.script(&Snapshot::default()).is_err(), "{bad}");
            assert!(h.export(&Snapshot::default()).is_none());
        }
        h.app.name = "fuzzySystem".into();
        let mut e = Engine::default();
        e.execute("fuzzySystem=17;").unwrap();
        let code = apps::all_or_nothing(
            "fuzzySystem=mamfis; error('forced failure');",
            &h.app.exported(&Snapshot::default()),
        );
        assert!(e.execute(&code).is_err());
        assert_eq!(nums(&e, "fuzzySystem"), [17.]);
        export(&mut h, &mut e);
        assert_eq!(
            fuzzy_app_hooks::snapshot(&e, "fuzzySystem").unwrap(),
            h.app.system
        );
    }
    #[test]
    fn fuzzy_designer_commands_open_desktop_and_workspace_picker() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx, true);
        let dir = tempfile::tempdir().unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/apps/fuzzy/handmade.fis");
        for cmd in [
            "fuzzyLogicDesigner".into(),
            "f=sugfis('NumInputs',2,'NumOutputs',1);fuzzyLogicDesigner(f)".into(),
            format!("fuzzyLogicDesigner('{}')", fixture.display()),
        ] {
            let error = Engine::default().execute(&cmd).unwrap_err();
            assert!(
                error.ends_with("fuzzyLogicDesigner requires the desktop"),
                "{cmd}: {error}"
            );
            app.submit(worker::Job::ScriptInFolder(cmd, dir.path().to_owned()));
            let until = Instant::now() + Duration::from_secs(20);
            while app.busy {
                app.receive();
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(app.toolkits.apps.is_open(AppKind::FuzzyLogicDesigner));
            settle(&mut app.toolkits.apps.fuzzy);
            good(&app.toolkits.apps.fuzzy);
        }
        assert!(
            app.toolkits
                .apps
                .fuzzy
                .app
                .catalogue
                .iter()
                .any(|(name, s)| name == "f" && s.sugeno)
        );
        assert_eq!(
            app.toolkits.selected_tool(),
            Some(toolkits::Tool::App(AppKind::FuzzyLogicDesigner))
        );
        let tab = AppKind::FuzzyLogicDesigner.tab();
        assert_eq!(AppKind::from_tab(tab), Some(AppKind::FuzzyLogicDesigner));
        assert_eq!(
            serde_json::from_str::<matrust::session::ToolTab>(
                &serde_json::to_string(&tab).unwrap()
            )
            .unwrap(),
            tab
        );
    }
    fn frame(h: &mut Host<FuzzyDesigner>, width: f32) {
        let ctx = egui::Context::default();
        let ws = Snapshot::default();
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 900.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| fuzzy_designer::show(h, ui, &ws, false, &mut None));
            },
        );
        assert!(!out.shapes.is_empty());
    }
    /// Three functions, one of them selected: a colour each.
    #[test]
    fn fuzzy_designer_membership_functions_have_a_colour_each() {
        use crate::response_plot::series_color;
        let mut e = Engine::default();
        e.execute("f=mamfis('NumInputs',1,'NumInputMFs',3,'NumOutputs',1);")
            .unwrap();
        let mut h = Host::new(FuzzyDesigner::default());
        h.app
            .import(fuzzy_app_hooks::snapshot(&e, "f").unwrap())
            .unwrap();
        h.app.view = View::Memberships;
        settle(&mut h);
        good(&h);
        let ctx = egui::Context::default();
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            out = crate::headless::run(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200., 900.),
                    )),
                    ..Default::default()
                },
                |ui| h.app.main_ui(ui),
            );
        }
        let (lines, _) = plot_colors(&out);
        for function in 0..3 {
            assert!(
                lines.contains(&series_color(function)),
                "{function}: {lines:?}"
            );
        }
    }
    #[test]
    fn fuzzy_designer_headless_empty_27_rules_error_and_12_mfs() {
        let mut h = Host::new(FuzzyDesigner::default());
        settle(&mut h);
        good(&h);
        frame(&mut h, 1440.);
        frame(&mut h, 800.);
        let mut e = Engine::default();
        e.execute("f=mamfis('NumInputs',3,'NumOutputs',1);")
            .unwrap();
        h.app
            .import(fuzzy_app_hooks::snapshot(&e, "f").unwrap())
            .unwrap();
        settle(&mut h);
        good(&h);
        assert_eq!(h.app.system.rules.len(), 27);
        for v in [
            View::Memberships,
            View::Inference,
            View::Surface,
            View::System,
        ] {
            h.app.view = v;
            settle(&mut h);
            frame(&mut h, 1440.);
        }
        h.app.set_rule("nonsense", None).unwrap();
        settle(&mut h);
        frame(&mut h, 1440.);
        e.execute("f=mamfis('NumInputs',1,'NumInputMFs',12,'NumOutputs',1,'AddRules','none');")
            .unwrap();
        h.app
            .import(fuzzy_app_hooks::snapshot(&e, "f").unwrap())
            .unwrap();
        h.app.view = View::Memberships;
        settle(&mut h);
        good(&h);
        frame(&mut h, 1440.);
        assert_eq!(h.app.current.as_ref().unwrap().mf_y.len(), 12 * 181);
    }
    #[test]
    fn fuzzy_designer_save_fis_and_warning_diagnostics() {
        let mut h = setup(false);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("controller's design.fis");
        let request = h.app.save_request(&path, 1).unwrap();
        apps::run(&mut Engine::default(), request).unwrap();
        let mut reopened = Host::new(FuzzyDesigner::default());
        reopened.app.open_file(path.to_str().unwrap()).unwrap();
        settle(&mut reopened);
        good(&reopened);
        assert_eq!(reopened.app.system, h.app.system);
        h.app.input_values = vec![2., 2.];
        settle(&mut h);
        good(&h);
        assert!(
            h.app
                .current
                .as_ref()
                .unwrap()
                .warning
                .to_lowercase()
                .contains("range")
        );
        let mut e = Engine::default();
        e.execute("f=mamfis('NumInputs',1,'NumOutputs',1,'AddRules','none');")
            .unwrap();
        h.app
            .import(fuzzy_app_hooks::snapshot(&e, "f").unwrap())
            .unwrap();
        settle(&mut h);
        good(&h);
        assert!(
            h.app
                .current
                .as_ref()
                .unwrap()
                .warning
                .to_lowercase()
                .contains("no rule")
        );
    }
    #[test]
    fn fuzzy_designer_large_surface_is_background_cancellable_and_keeps_view() {
        let mut h = setup(false);
        let old = h.app.current.as_ref().unwrap().values.clone();
        h.app.view = View::Surface;
        h.app.grid = 201;
        let ctx = egui::Context::default();
        let ws = Snapshot::default();
        let start = Instant::now();
        h.refresh(&ctx, &ws);
        assert!(h.running());
        assert!(start.elapsed() < Duration::from_secs(1));
        fuzzy_designer::stop(&mut h);
        let until = Instant::now() + Duration::from_secs(5);
        while h.running() {
            h.refresh(&ctx, &ws);
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(2));
        }
        for _ in 0..3 {
            h.refresh(&ctx, &ws);
            assert!(!h.running());
        }
        close(&h.app.current.as_ref().unwrap().values, &old);
        assert!(h.status().0.contains("stopped"));
    }
    #[test]
    fn fuzzy_designer_hook_is_scoped_and_rejects_outputs_and_nonfis() {
        use std::sync::{Arc, Mutex};
        let events = Arc::new(Mutex::new(Vec::new()));
        let slot = events.clone();
        let guard = fuzzy_app_hooks::present(move |s| {
            slot.lock().unwrap().push(s);
            Ok(())
        });
        let mut e = Engine::default();
        e.execute("fuzzyLogicDesigner(); f=sugfis; fuzzyLogicDesigner(f);")
            .unwrap();
        assert_eq!(events.lock().unwrap().len(), 2);
        assert!(e.execute("fuzzyLogicDesigner(17)").is_err());
        assert!(e.execute("x=fuzzyLogicDesigner()").is_err());
        drop(guard);
        assert!(
            e.execute("fuzzyLogicDesigner")
                .unwrap_err()
                .ends_with("fuzzyLogicDesigner requires the desktop")
        );
    }

    #[test]
    fn fuzzy_designer_three_input_surface_uses_reference_and_selected_axes() {
        let mut engine = Engine::default();
        engine
            .execute("f=mamfis('NumInputs',3,'NumOutputs',1);")
            .unwrap();
        let mut h = Host::new(FuzzyDesigner::default());
        h.app
            .import(fuzzy_app_hooks::snapshot(&engine, "f").unwrap())
            .unwrap();
        settle(&mut h);
        good(&h);
        h.app.view = View::Surface;
        h.app.surface_inputs = [0, 2];
        h.app.grid = 5;
        h.app.input_values = vec![0.2, 0.4, 0.7];
        settle(&mut h);
        good(&h);
        export(&mut h, &mut engine);
        engine.execute("[x,y,z]=gensurf(fuzzySystem,gensurfOptions('InputIndex',[1 3],'NumGridPoints',5,'ReferenceInputs',[0.2 0.4 0.7]));").unwrap();
        let r = h.app.current.as_ref().unwrap();
        close(&r.surface_x, &nums(&engine, "x"));
        close(&r.surface_y, &nums(&engine, "y"));
        close(&r.surface_z, &nums(&engine, "z"));
    }
    #[test]
    fn fuzzy_designer_cancelled_export_restores_fis_object() {
        let mut h = setup(false);
        let mut engine = Engine::default();
        export(&mut h, &mut engine);
        engine.execute("original=fuzzySystem;").unwrap();
        let code = apps::all_or_nothing(
            "fuzzySystem=sugfis;pause(60);",
            &h.app.exported(&Snapshot::default()),
        );
        let cancel = engine.cancellation();
        let thread = std::thread::spawn(move || {
            let result = apps::execute_export(&mut engine, &code);
            (engine, result)
        });
        std::thread::sleep(Duration::from_millis(20));
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let (mut engine, result) = thread.join().unwrap();
        assert!(result.is_err());
        cancel.store(false, std::sync::atomic::Ordering::Relaxed);
        engine
            .execute("same=isequal(original,fuzzySystem);")
            .unwrap();
        assert!(matches!(engine.array("same"),Some(Array::Logical(m)) if m.data()==[1]));
    }

    #[test]
    fn fuzzy_designer_all_builtin_memberships_and_replacement_match_plotmf() {
        let mut h = Host::new(FuzzyDesigner::default());
        h.app.add_variable(false, "sensor", "[0 1]").unwrap();
        settle(&mut h);
        good(&h);
        for (kind, p) in [
            ("trimf", "[0 0.5 1]"),
            ("trapmf", "[0 0.2 0.8 1]"),
            ("gaussmf", "[0.2 0.5]"),
            ("gauss2mf", "[0.2 0.2 0.2 0.8]"),
            ("gbellmf", "[0.3 2 0.5]"),
            ("sigmf", "[5 0.5]"),
            ("dsigmf", "[5 0.2 5 0.8]"),
            ("psigmf", "[5 0.2 -5 0.8]"),
            ("zmf", "[0 1]"),
            ("smf", "[0 1]"),
            ("pimf", "[0 0.2 0.8 1]"),
            ("linsmf", "[0 1]"),
            ("linzmf", "[0 1]"),
        ] {
            h.app.add_member(kind, kind, p, false).unwrap();
            settle(&mut h);
            good(&h);
        }
        h.app.member = 0;
        h.app
            .add_member("replaced", "gaussmf", "[0.15 0.4]", true)
            .unwrap();
        settle(&mut h);
        good(&h);
        assert_eq!(h.app.system.inputs[0].members.len(), 13);
        assert_eq!(h.app.system.inputs[0].members[0].kind, "gaussmf");
        let mut e = Engine::default();
        export(&mut h, &mut e);
        e.execute("[x,y]=plotmf(fuzzySystem,'input',1);").unwrap();
        let r = h.app.current.as_ref().unwrap();
        close(&r.mf_x, &nums(&e, "x"));
        close(&r.mf_y, &nums(&e, "y"));
    }

    /// A usual window: 1920 x 984 pixels at 125 percent.
    const WINDOW: egui::Vec2 = egui::vec2(1536., 787.);

    fn look(
        h: &mut Host<FuzzyDesigner>,
        ctx: &egui::Context,
        size: egui::Vec2,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let ws = Snapshot::default();
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| fuzzy_designer::show(h, ui, &ws, false, &mut None),
        )
    }
    /// Draws until lists have scrolled and legends have found their place. egui
    /// scrolls for 0.3 seconds at most, and a frame is a 60th of a second.
    fn settled(h: &mut Host<FuzzyDesigner>, ctx: &egui::Context, size: egui::Vec2) -> egui::FullOutput {
        let until = Instant::now() + Duration::from_secs(30);
        let mut quiet = 0;
        while quiet < 30 {
            look(h, ctx, size, vec![]);
            quiet = if h.running() { 0 } else { quiet + 1 };
            assert!(Instant::now() < until, "{}", h.status().0);
            std::thread::sleep(Duration::from_millis(2));
        }
        look(h, ctx, size, vec![])
    }
    fn click(h: &mut Host<FuzzyDesigner>, ctx: &egui::Context, size: egui::Vec2, label: &str) {
        let out = look(h, ctx, size, vec![]);
        let texts = clear_panes_texts(&out);
        let pos = texts
            .iter()
            .find(|t| t.text == label && t.clip.contains_rect(t.glyphs))
            .unwrap_or_else(|| panic!("Missing {label}"))
            .rect
            .center();
        for pressed in [true, false] {
            look(
                h,
                ctx,
                size,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        settled(h, ctx, size);
    }
    fn import(code: &str) -> Host<FuzzyDesigner> {
        let mut e = Engine::default();
        e.execute(code).unwrap();
        let mut h = Host::new(FuzzyDesigner::default());
        h.app
            .import(fuzzy_app_hooks::snapshot(&e, "f").unwrap())
            .unwrap();
        settle(&mut h);
        good(&h);
        h
    }
    fn visible(out: &egui::FullOutput) -> Vec<String> {
        clear_panes_texts(out)
            .into_iter()
            .filter(|t| t.clip.contains_rect(t.glyphs.shrink(0.5)))
            .map(|t| t.text)
            .collect()
    }

    /// Every shape starts with numbers that fit it: as many as it takes, over
    /// the range of the variable, with the value 1 somewhere inside.
    #[test]
    fn fuzzy_designer_another_shape_brings_numbers_that_fit() {
        let mut e = Engine::default();
        for range in ["[0 1]", "[-40 160]", "[0.002 0.005]"] {
            let mut h = import(&format!(
                "r={range}; f=mamfis; f=addInput(f,r,'Name','sensor'); f=addMF(f,'sensor','trimf',r(1)+[0 0.4 1]*diff(r),'Name','own');"
            ));
            let own = h.app.mf_parameters.clone();
            let ctx = egui::Context::default();
            // All shapes at once, so none has to be scrolled to.
            ctx.all_styles_mut(|style| style.spacing.combo_height = 800.);
            let mut current = "trimf";
            for kind in fuzzy_designer::MFS.into_iter().skip(1).chain(["trimf"]) {
                // As with the mouse: open the list, choose the entry.
                click(&mut h, &ctx, egui::vec2(1536., 1800.), current);
                click(&mut h, &ctx, egui::vec2(1536., 1800.), kind);
                assert_eq!(h.app.mf_kind, kind);
                assert!(h.app.error.is_none());
                let out = look(&mut h, &ctx, egui::vec2(1536., 1800.), vec![]);
                let red = tokens::palette(&ctx).error;
                let mut wrong = vec![];
                for shape in &out.shapes {
                    if let egui::Shape::Text(t) = &shape.shape
                        && t.galley.job.sections.iter().any(|s| s.format.color == red)
                    {
                        wrong.push(t.galley.text().to_owned());
                    }
                }
                assert!(wrong.is_empty(), "{kind} over {range}: {wrong:?}");
                e.execute(&format!(
                    "r={range}; y={kind}(linspace(r(1),r(2),1001),{}); top=max(y); low=min(y);",
                    h.app.mf_parameters
                ))
                .unwrap_or_else(|error| panic!("{kind} {}: {error}", h.app.mf_parameters));
                assert!(nums(&e, "top")[0] > 0.95, "{kind} over {range}: {}", h.app.mf_parameters);
                assert!(nums(&e, "low")[0] < 0.1, "{kind} over {range}: {}", h.app.mf_parameters);
                current = kind;
            }
            // Back at its own shape the function has its own numbers.
            assert_eq!(h.app.mf_parameters, own);
        }
    }

    /// The next fields are about what was added last.
    #[test]
    fn fuzzy_designer_selects_what_was_added() {
        let mut h = Host::new(FuzzyDesigner::default());
        h.app.import(fuzzy_designer::empty(false)).unwrap();
        settle(&mut h);
        let ctx = egui::Context::default();
        let size = egui::vec2(1536., 1800.);
        settled(&mut h, &ctx, size);
        for count in 1..3 {
            click(&mut h, &ctx, size, "+ Input");
            assert_eq!((h.app.output_variable, h.app.variable), (false, count - 1));
            assert_eq!(h.app.variable_name, h.app.system.inputs[count - 1].name);
        }
        for count in 1..4 {
            h.app.mf_name = format!("word{count}");
            click(&mut h, &ctx, size, "Add MF");
            assert_eq!(h.app.system.inputs[1].members.len(), count);
            assert_eq!(h.app.member, count - 1);
            assert_eq!(h.app.mf_name, format!("word{count}"));
        }
        assert!(h.app.system.inputs[0].members.is_empty());
        click(&mut h, &ctx, size, "+ Output");
        assert_eq!((h.app.output_variable, h.app.variable, h.app.member), (true, 0, 0));
        // A change of what is there leaves the selection alone.
        h.app.output_variable = false;
        h.app.variable = 1;
        h.app.member = 1;
        h.app
            .add_member("renamed", "trimf", "[0 0.5 1]", true)
            .unwrap();
        settle(&mut h);
        good(&h);
        assert_eq!((h.app.output_variable, h.app.variable, h.app.member), (false, 1, 1));
    }

    #[test]
    fn fuzzy_designer_lists_show_the_words_and_the_newest_rule() {
        let mut h = import(
            "f=mamfis('NumInputs',2,'NumInputMFs',3,'NumOutputs',1,'NumOutputMFs',3,'AddRules','none');",
        );
        h.app.output_variable = false;
        h.app.variable = 0;
        let ctx = egui::Context::default();
        settled(&mut h, &ctx, WINDOW);
        let rule = |i: usize| {
            format!(
                "If input1 is mf{} and input2 is mf{} then output1 is mf1",
                i / 3 + 1,
                i % 3 + 1
            )
        };
        for i in 0..5 {
            h.app.set_rule(&rule(i), None).unwrap();
            let out = settled(&mut h, &ctx, WINDOW);
            good(&h);
            let rules = h.app.current.as_ref().unwrap().rules.clone();
            assert_eq!(rules.len(), i + 1);
            let seen = visible(&out);
            assert!(seen.contains(&rules[i]), "rule {} is out of sight: {seen:?}", i + 1);
            assert!(seen.contains(&"Add rule".into()), "Add rule is out of sight");
        }
        // Three rules of two lines or more at once, and three words.
        let tall = settled(&mut h, &ctx, egui::vec2(1536., 1800.));
        let seen = visible(&tall);
        let rules = &h.app.current.as_ref().unwrap().rules;
        assert!(rules.iter().filter(|r| seen.contains(r)).count() >= 3, "{seen:?}");
        let words = clear_panes_texts(&tall)
            .into_iter()
            .filter(|t| t.rect.left() < 280. && t.clip.contains_rect(t.glyphs))
            .filter(|t| ["mf1", "mf2", "mf3"].contains(&t.text.as_str()))
            .map(|t| t.text)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(words.len(), 3, "{words:?}");
    }

    /// The legends of the word charts and of the inference charts stand where
    /// no curve runs, also when every corner is taken.
    #[test]
    fn fuzzy_designer_legends_cover_no_curve() {
        fn points(shape: &egui::Shape, found: &mut Vec<(egui::Color32, egui::Pos2)>) {
            match shape {
                egui::Shape::Vec(v) => v.iter().for_each(|s| points(s, found)),
                egui::Shape::Path(path) => {
                    if let egui::epaint::ColorMode::Solid(colour) = path.stroke.color {
                        found.extend(path.points.iter().map(|p| (colour, *p)));
                    }
                }
                _ => {}
            }
        }
        let mut h = import("f=mamfis('NumInputs',2,'NumInputMFs',3,'NumOutputs',1,'NumOutputMFs',3);");
        h.app.output_variable = false;
        h.app.variable = 0;
        // With these values the aggregate reaches both ends of the range.
        h.app.input_values = vec![0.75, 0.25];
        for (view, names) in [
            (View::Memberships, vec!["mf1", "mf2", "mf3"]),
            (View::Inference, vec!["Aggregate", "Defuzzified"]),
        ] {
            h.app.view = view;
            let ctx = egui::Context::default();
            let out = settled(&mut h, &ctx, WINDOW);
            let mut found = vec![];
            out.shapes.iter().for_each(|s| points(&s.shape, &mut found));
            // The names in INPUTS end at 280 points.
            let legend = clear_panes_texts(&out)
                .into_iter()
                .filter(|t| t.rect.left() > 300. && names.contains(&t.text.as_str()))
                .map(|t| t.rect)
                .reduce(egui::Rect::union)
                .expect("a legend");
            let colours = if view == View::Memberships {
                (0..3).map(crate::response_plot::series_color).collect()
            } else {
                vec![tokens::palette(&ctx).accent]
            };
            for colour in colours {
                let curve: Vec<_> = found.iter().filter(|(c, _)| *c == colour).collect();
                assert!(curve.len() > 20, "{names:?}: {colour:?} is not drawn");
                assert!(
                    curve.iter().all(|(_, p)| !legend.contains(*p)),
                    "{names:?}: the legend {legend:?} covers a curve"
                );
            }
        }
    }

    /// The smallest and the largest value of the surface are far apart in
    /// colour, and a scale says which colour is which number.
    #[test]
    fn fuzzy_designer_surface_has_a_colour_scale() {
        let mut h = import("f=mamfis('NumInputs',2,'NumInputMFs',3,'NumOutputs',1,'NumOutputMFs',3);");
        h.app.view = View::Surface;
        h.app.grid = 9;
        let ctx = egui::Context::default();
        let out = settled(&mut h, &ctx, WINDOW);
        let z = &h.app.current.as_ref().unwrap().surface_z;
        let lo = z.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = z.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!(hi > lo);
        let map = matrust::plot::colormap::default_map();
        let colour = |v| {
            let [r, g, b] = matrust::plot::colormap::scaled_rgb(&map, [lo, hi], v);
            egui::Color32::from_rgb(r, g, b)
        };
        let mut drawn = std::collections::HashSet::new();
        for shape in &out.shapes {
            if let egui::Shape::Mesh(mesh) = &shape.shape {
                drawn.extend(mesh.vertices.iter().map(|v| v.color));
            }
        }
        let distance = |a: egui::Color32, b: egui::Color32| {
            (0..3).map(|i| a[i].abs_diff(b[i]) as u32).sum::<u32>()
        };
        for end in [lo, hi] {
            assert!(
                drawn.iter().any(|c| distance(*c, colour(end)) < 6),
                "{end} is not drawn in its colour"
            );
        }
        assert!(distance(colour(lo), colour(hi)) > 200);
        // The scale: a bar from the one colour to the other, its ends numbered.
        for end in [lo, hi] {
            let number = clear_panes_texts(&out)
                .into_iter()
                .find(|t| t.text == apps::short(end))
                .unwrap_or_else(|| panic!("no number at the {end} end"));
            let bar = out.shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Rect(r)
                    if distance(r.fill, colour(end)) < 12
                        && r.rect.right() < number.glyphs.left()
                        && r.rect.distance_to_pos(number.glyphs.left_center()) < 10.)
            });
            assert!(bar, "no colour beside the number {}", number.text);
        }
        let name = &h.app.system.outputs[0].name;
        assert!(
            visible(&out)
                .iter()
                .any(|t| t.starts_with(&format!("Colour: {name} from "))),
        );
    }

    #[test]
    fn fuzzy_designer_save_proposes_the_name_of_the_file_or_the_system() {
        let mut h = Host::new(FuzzyDesigner::default());
        h.app.import(fuzzy_designer::empty(false)).unwrap();
        settle(&mut h);
        h.app.system.name = String::new();
        assert_eq!(h.app.file_name(), "controller.fis");
        h.app.system.name = "brake".into();
        assert_eq!(h.app.file_name(), "brake.fis");
        h.app.system.name = "wet/dry: brake".into();
        assert_eq!(h.app.file_name(), "wet_dry_ brake.fis");
        // An opened file keeps its name, whatever the system in it is called.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("driver's pedal.fis");
        std::fs::copy(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/apps/fuzzy/handmade.fis"),
            &path,
        )
        .unwrap();
        h.app.open_file(path.to_str().unwrap()).unwrap();
        settle(&mut h);
        good(&h);
        assert_eq!(h.app.file_name(), "driver's pedal.fis");
        // Another system is another file.
        h.app.import(fuzzy_designer::empty(true)).unwrap();
        settle(&mut h);
        assert_ne!(h.app.file_name(), "driver's pedal.fis");
    }
}
