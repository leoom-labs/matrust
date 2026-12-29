// App framework (apps/mod.rs): private runs, App tabs beside the two tools,
// session tabs, and the one script behind preview, export and save.
mod app_framework_tests {
    use super::*;
    use apps::{App, AppKind, Request, Runner};
    use toolkits::Tool;

    #[test]
    fn blank_expression_prompts_without_parsing() {
        for source in ["", " \t\n"] {
            assert_eq!(
                apps::single_expression(source).unwrap_err(),
                "Enter a variable name or expression"
            );
        }
        assert!(apps::single_expression("x(:, 2)").is_ok());
        assert!(apps::single_expression("x); other = 1; (x").is_err());
    }

    fn first_frame_with_hint(
        kind: AppKind,
        hint: &str,
    ) -> (Workspace, egui::Context, egui::FullOutput) {
        let ctx = egui::Context::default();
        let mut desktop = Workspace::with_context(ctx.clone(), true);
        desktop.toolkits.open_tool(Tool::App(kind));
        let output = frame(&mut desktop, &ctx, vec![]);
        let (text, status) = desktop.toolkits.apps.status(kind).unwrap();
        assert_eq!(text, hint);
        assert_eq!(status, toolkits::AppStatus::Plain);
        assert_eq!(status.color(&ctx), tokens::palette(&ctx).text_muted);
        for shape in &output.shapes {
            if let egui::Shape::Text(t) = &shape.shape {
                assert!(
                    !t.galley
                        .job
                        .sections
                        .iter()
                        .any(|s| s.format.color == tokens::palette(&ctx).error),
                    "{kind:?}: {}",
                    t.galley.text()
                );
            }
        }
        (desktop, ctx, output)
    }

    /// Clicks the left-most place that shows `label`: the field in INPUTS, not
    /// the same text among the results.
    pub(super) fn click_left(
        app: &mut Workspace,
        ctx: &egui::Context,
        size: egui::Vec2,
        label: &str,
    ) {
        for _ in 0..3 {
            frame_at(app, ctx, size, vec![]);
        }
        let output = frame_at(app, ctx, size, vec![]);
        let pos = output
            .shapes
            .iter()
            .filter_map(|s| text_position(&s.shape, label).filter(|p| s.clip_rect.contains(*p)))
            .min_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap_or_else(|| panic!("no {label}"));
        for pressed in [true, false] {
            pointer_frame(app, ctx, size, pos, pressed);
        }
    }

    /// The pieces of the thick upright dashed line in a chart. A grid line is
    /// one thin piece.
    pub(super) fn dashes(output: &egui::FullOutput) -> usize {
        fn pieces(shape: &egui::Shape) -> usize {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().map(pieces).sum(),
                egui::Shape::LineSegment { points, stroke } => {
                    usize::from(points[0].x == points[1].x && stroke.width == 2.)
                }
                _ => 0,
            }
        }
        output.shapes.iter().map(|s| pieces(&s.shape)).sum()
    }

    pub(super) fn red_texts(ctx: &egui::Context, output: &egui::FullOutput) -> Vec<String> {
        let red = tokens::palette(ctx).error;
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(t)
                    if t.galley.job.sections.iter().any(|s| s.format.color == red) =>
                {
                    Some(t.galley.text().to_owned())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn one_thing_is_named_in_the_singular() {
        assert_eq!(apps::count(1, "data point"), "1 data point");
        assert_eq!(apps::count(0, "data point"), "0 data points");
        assert_eq!(apps::count(12, "data point"), "12 data points");
    }

    #[test]
    fn axis_numbers_are_short_at_any_size() {
        let tick = |value: f64, step_size: f64| {
            apps::tick(egui_plot::GridMark { value, step_size })
        };
        // A search that ran away to -1e19, and steps of 1e-16.
        assert_eq!(tick(-1e19, 1e19), "-1e19");
        assert_eq!(tick(-2.5e20, 1e19), "-2.5e20");
        assert_eq!(tick(2e-16, 1e-16), "2e-16");
        // Ordinary axes keep the decimals of their step.
        assert_eq!(tick(0., 1e19), "0");
        assert_eq!(tick(1200., 100.), "1200");
        assert_eq!(tick(0.5, 0.1), "0.5");
        assert_eq!(tick(2., 0.25), "2.0");
        assert_eq!(tick(0.0003, 0.0001), "0.0003");
    }

    /// The handles of the horizontal scroll bars.
    fn wide_handles(ctx: &egui::Context, output: &egui::FullOutput) -> Vec<egui::Rect> {
        let color = theme::scrollbar_handle(tokens::palette(ctx));
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == color => Some(r.rect),
                _ => None,
            })
            .filter(|r| r.width() > r.height())
            .collect()
    }

    /// On a screen at 125 % the column starts between two pixels. Fields as
    /// wide as the column must not bring a scroll bar; a wide table must.
    #[test]
    fn output_column_scrolls_sideways_only_for_wide_content() {
        for percent in [100., 125., 150., 175.] {
            for wide in [false, true] {
                let (ctx, _desktop) = redesign_app(session::DesktopTheme::Light);
                ctx.set_zoom_factor(percent / 100.);
                let mut draw = |ui: &mut egui::Ui| {
                    apps::three_areas(ui, AppKind::Optimize, "SOLVER", |ui, area| {
                        if area == apps::Area::Output {
                            apps::output_buttons(ui, true);
                            if wide {
                                ui.allocate_space(egui::vec2(400., 24.));
                            }
                        }
                    });
                };
                // A window of whole pixels, 1920 by 984.
                let size = egui::vec2(1920., 984.) / (percent / 100.);
                for _ in 0..3 {
                    layout_frame(&ctx, size, vec![], &mut draw);
                }
                let output = layout_frame(&ctx, size, vec![], &mut draw);
                assert_eq!(output.pixels_per_point, percent / 100.);
                let bars = wide_handles(&ctx, &output);
                assert_eq!(bars.len(), usize::from(wide), "{percent} %: {bars:?}");
            }
        }
    }

    /// Nobody has chosen anything yet, so nothing can be wrong yet: every app
    /// opens with a sentence, never with an error.
    #[test]
    fn every_app_opens_without_an_error() {
        let variables = "x=linspace(0,10,30); y=sin(x)+.1*x; A=magic(4); n=3; \
             T=table((1:30)',y','VariableNames',{'k','v'}); \
             img=uint8(repmat(reshape(0:15:225,4,4),1,1,3)); note='text';";
        let mut wrong = Vec::new();
        for source in ["", variables] {
            let ctx = egui::Context::default();
            let mut desktop = Workspace::with_context(ctx.clone(), true);
            if !source.is_empty() {
                desktop.run(source.into());
                finish(&mut desktop);
                assert!(desktop.variables.contains_key("note"), "{}", desktop.status);
            }
            for kind in AppKind::ALL.into_iter().filter(|kind| kind.is_built()) {
                desktop.toolkits.open_tool(Tool::App(kind));
                let deadline = Instant::now() + Duration::from_secs(20);
                let mut settled = 0;
                while settled < 4 && Instant::now() < deadline {
                    let output = frame(&mut desktop, &ctx, vec![]);
                    let red = red_texts(&ctx, &output);
                    let Some((text, status)) = desktop.toolkits.apps.status(kind) else {
                        break;
                    };
                    if status == toolkits::AppStatus::Error || !red.is_empty() {
                        wrong.push(format!("{kind:?}: {text} {red:?}"));
                        break;
                    }
                    if text.ends_with('…') {
                        settled = 0;
                        std::thread::sleep(Duration::from_millis(5));
                    } else {
                        settled += 1;
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn the_chart_legend_leaves_a_corner_that_a_curve_runs_through() {
        let corner_cut = |curves: Vec<Vec<[f64; 2]>>, cut: f32| {
            let ctx = egui::Context::default();
            let size = egui::vec2(600., 400.);
            let mut draw = |ui: &mut egui::Ui| {
                let mut seen = ui.clip_rect();
                seen.max.y -= cut;
                ui.set_clip_rect(seen);
                let legend = apps::ChartLegend::new(ui, "chart");
                let shown = egui_plot::Plot::new("chart")
                    .legend(legend.place())
                    .show(ui, |plot| {
                        for points in &curves {
                            plot.line(egui_plot::Line::new("curve", points.clone()));
                        }
                    });
                legend.settle(ui, &shown.transform);
            };
            for _ in 0..6 {
                layout_frame(&ctx, size, vec![], &mut draw);
            }
            let output = layout_frame(&ctx, size, vec![], &mut draw);
            let texts = clear_panes_texts(&output);
            let label = texts.iter().find(|t| t.text == "curve").unwrap().rect;
            (
                if label.center().x > size.x / 2. { "right" } else { "left" },
                if label.center().y < size.y / 2. { "top" } else { "bottom" },
            )
        };
        let corner = |curves| corner_cut(curves, 0.);
        let line = |a: [f64; 2], b: [f64; 2]| vec![a, b];
        // The usual corner stays when it is free.
        assert_eq!(corner(vec![line([0., 1.], [1., 0.])]), ("right", "top"));
        assert_eq!(corner(vec![line([0., 0.], [1., 1.])]), ("left", "top"));
        // Both top corners taken: down to the right.
        assert_eq!(
            corner(vec![vec![[0., 1.], [0.5, 0.9], [1., 1.]], line([0., 0.], [0.1, 0.])]),
            ("right", "bottom")
        );
        // No free corner: it does not wander about.
        assert_eq!(
            corner(vec![line([0., 0.], [1., 1.]), line([0., 1.], [1., 0.])]),
            ("right", "top")
        );
        // The panel around the chart cuts off its lower edge.
        assert_eq!(corner_cut(vec![line([0., 0.], [1., 1.])], 40.), ("left", "top"));
    }

    #[test]
    fn the_chart_legend_does_not_take_shaded_ranges_for_curves() {
        let ctx = egui::Context::default();
        let size = egui::vec2(600., 400.);
        let mut draw = |ui: &mut egui::Ui| {
            let legend = apps::ChartLegend::new(ui, "chart");
            let shown = egui_plot::Plot::new("chart")
                .legend(legend.place())
                .show(ui, |plot| {
                    // Two ranges without a name side by side, a curve through
                    // both top corners and one in the lower left corner.
                    for range in [0. ..=0.5, 0.5..=1.] {
                        let range = egui_plot::Span::new("", range).fill(egui::Color32::GRAY);
                        plot.span(range.border_width(0.));
                    }
                    let top = vec![[0., 1.], [0.5, 0.9], [1., 1.]];
                    plot.line(egui_plot::Line::new("curve", top));
                    plot.line(egui_plot::Line::new("curve", vec![[0., 0.], [0.1, 0.]]));
                });
            legend.settle(ui, &shown.transform);
        };
        for _ in 0..6 {
            layout_frame(&ctx, size, vec![], &mut draw);
        }
        let output = layout_frame(&ctx, size, vec![], &mut draw);
        let texts = clear_panes_texts(&output);
        let label = texts.iter().find(|t| t.text == "curve").unwrap().rect;
        assert!(
            label.center().x > size.x / 2. && label.center().y > size.y / 2.,
            "the legend stands at {label:?}"
        );
    }

    #[test]
    fn a_chart_legend_lists_its_names_from_the_top_in_every_corner() {
        let names = ["shake", "mean", "trend"];
        let listed = |curve: [[f64; 2]; 3]| {
            let ctx = egui::Context::default();
            let size = egui::vec2(600., 400.);
            let mut draw = |ui: &mut egui::Ui| {
                let legend = apps::ChartLegend::new(ui, "chart");
                let colour = egui::Color32::RED;
                let shown = egui_plot::Plot::new("chart")
                    .legend(legend.place())
                    .show(ui, |plot| {
                        legend.list(plot, names.iter().map(|n| (n.to_string(), colour)));
                        for name in names {
                            plot.line(egui_plot::Line::new(name, curve.to_vec()));
                        }
                    });
                legend.settle(ui, &shown.transform);
            };
            for _ in 0..6 {
                layout_frame(&ctx, size, vec![], &mut draw);
            }
            let output = layout_frame(&ctx, size, vec![], &mut draw);
            let mut texts = clear_panes_texts(&output);
            texts.retain(|t| names.contains(&t.text.as_str()));
            texts.sort_by(|a, b| a.rect.top().total_cmp(&b.rect.top()));
            let top = texts[0].rect.center().y < size.y / 2.;
            (top, texts.into_iter().map(|t| t.text.to_string()).collect::<Vec<_>>())
        };
        let names = names.map(String::from).to_vec();
        assert_eq!(listed([[0., 1.], [0.5, 0.5], [1., 0.]]), (true, names.clone()));
        // Both top corners taken: the legend stands at the bottom.
        assert_eq!(listed([[0., 1.], [0.5, 0.], [1., 1.]]), (false, names));
    }

    /// Curves through all four corners: a chart that calls `beside` gets a
    /// longer axis, and the legend stands past the end of the curves.
    #[test]
    fn a_chart_legend_without_a_free_corner_stands_beside_the_curves() {
        let ctx = egui::Context::default();
        let size = egui::vec2(600., 400.);
        let curves = [[[2., 0.], [6., 1.]], [[2., 1.], [6., 0.]]];
        let mut ends = [0.; 2];
        let mut draw = |ui: &mut egui::Ui| {
            let legend = apps::ChartLegend::new(ui, "chart");
            let chart = egui_plot::Plot::new("chart").legend(legend.place());
            let shown = legend.beside(chart, [2., 6.]).show(ui, |plot| {
                for points in curves {
                    plot.line(egui_plot::Line::new("a curve", points.to_vec()));
                }
            });
            ends = [2., 6.].map(|x| shown.transform.position_from_point_x(x));
            legend.settle(ui, &shown.transform);
        };
        let mut lefts = vec![];
        for _ in 0..10 {
            let output = layout_frame(&ctx, size, vec![], &mut draw);
            let texts = clear_panes_texts(&output);
            lefts.push(texts.iter().find(|t| t.text == "a curve").unwrap().rect.left());
        }
        assert!(lefts[9] > ends[1], "{} is not past {}", lefts[9], ends[1]);
        assert_eq!(lefts[9], lefts[6], "the legend wanders");
        // The curves keep most of the chart.
        assert!(ends[1] - ends[0] > 0.6 * size.x, "{ends:?}");
    }

    /// While somebody writes in a field, no message above it comes or goes: the
    /// field stays where it is and keeps the keys. The verdict follows as soon
    /// as the field is left.
    #[test]
    fn a_message_waits_until_the_field_is_left() {
        let ctx = egui::Context::default();
        let size = egui::vec2(300., 200.);
        let text = std::cell::RefCell::new("1".to_owned());
        let field = std::cell::Cell::new(egui::Rect::NOTHING);
        let show = |events: Vec<egui::Event>| {
            let output = layout_frame(&ctx, size, events, |ui| {
                let mut text = text.borrow_mut();
                let positive = text.parse::<f64>().is_ok_and(|v| v > 0.);
                let verdict = if positive {
                    Ok(())
                } else {
                    Err("Enter a positive number".into())
                };
                apps::expression_message(ui, verdict);
                field.set(ui.add(egui::TextEdit::singleline(&mut *text)).rect);
            });
            let said = clear_panes_texts(&output)
                .iter()
                .any(|t| t.text == "Enter a positive number");
            (field.get(), said)
        };
        let click = |pos: egui::Pos2, pressed: bool| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let key = |key: egui::Key, modifiers: egui::Modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let all = || key(egui::Key::A, egui::Modifiers::COMMAND);
        let outside = egui::pos2(150., 180.);
        let (place, said) = show(vec![]);
        assert!(!said);
        for pressed in [true, false] {
            show(click(place.center(), pressed));
        }
        show(vec![all()]);
        for c in "0.05".chars() {
            for events in [vec![egui::Event::Text(c.into())], vec![], vec![]] {
                assert_eq!(show(events), (place, false), "at {c}");
            }
        }
        assert_eq!(*text.borrow(), "0.05");

        // Left with a mistake in it: now it is said, and the field moves once.
        show(vec![all()]);
        show(vec![egui::Event::Text("0".into())]);
        for pressed in [true, false] {
            show(click(outside, pressed));
        }
        show(vec![]);
        let (lower, said) = show(vec![]);
        assert!(said && lower.top() > place.top());

        // The correction does not move the field either, although the message
        // has no reason any more.
        for pressed in [true, false] {
            show(click(lower.center(), pressed));
        }
        show(vec![all()]);
        for c in "0.2".chars() {
            for events in [vec![egui::Event::Text(c.into())], vec![], vec![]] {
                assert_eq!(show(events).0, lower, "at {c}");
            }
        }
        assert_eq!(*text.borrow(), "0.2");
        for pressed in [true, false] {
            show(click(outside, pressed));
        }
        show(vec![]);
        assert_eq!(show(vec![]), (place, false));
    }

    /// "Exported" is said when the variables are there, not at the click, and
    /// not at all after a script that failed.
    #[test]
    fn an_export_says_so_when_the_variables_are_there() {
        let mut engine = matrust::Engine::default();
        let mut ws = apps::Snapshot::default();
        let mut exports = apps::Exports::default();
        let egui_ctx = egui::Context::default();
        let publish = |exports: &mut apps::Exports, ws: &apps::Snapshot, busy: bool| {
            let mut said = None;
            layout_frame(&egui_ctx, egui::vec2(300., 200.), vec![], |ui| {
                said = said.take().or(exports.publish(ui, ws, busy));
            });
            said
        };
        let names = || vec!["gain".to_owned(), "phase".to_owned()];
        let good = "Exported gain, phase to the workspace".to_owned();
        let bad = "The export failed. The Command Window says why.".to_owned();
        for (script, failed, text) in [
            ("gain = 1; error('no phase');", true, &bad),
            ("gain = 1; phase = 2;", false, &good),
            // The earlier values are still there, and still it failed.
            ("gain = 3; error('no phase');", true, &bad),
            // The same variables again: an alias has no new version.
            ("gain = gain; phase = phase;", false, &good),
        ] {
            let running = exports.started(names(), &ws);
            assert_eq!(running, "Writing gain, phase to the workspace…");
            assert_eq!(publish(&mut exports, &ws, true), None);
            let code = apps::all_or_nothing(script, &names());
            ws.failed = apps::execute_export(&mut engine, &code).is_err();
            assert_eq!(ws.failed, failed, "{script}");
            ws.sync(&engine.workspace());
            let said = publish(&mut exports, &ws, false);
            assert_eq!(said, Some((text.clone(), !failed)), "{script}");
            assert_eq!(publish(&mut exports, &ws, false), None);
        }
        // A command that took the place of the Export: nothing is there.
        engine.execute("clear gain phase").unwrap();
        ws.sync(&engine.workspace());
        exports.started(names(), &ws);
        assert_eq!(publish(&mut exports, &ws, false), Some((bad, false)));
    }

    #[test]
    fn an_export_keeps_the_open_figures_and_apply_draws() {
        let open = |engine: &matrust::Engine| {
            (
                engine.figure.is_some(),
                engine.other_figures.keys().copied().collect::<Vec<_>>(),
                engine.current_figure,
            )
        };
        let mut engine = matrust::Engine::default();
        engine.execute("figure(3); plot(1:3);").unwrap();
        let before = open(&engine);
        let code = "y = 2; figure; plot(1:5);";
        apps::execute_export(&mut engine, code).unwrap();
        assert_eq!(open(&engine), before);
        assert!(engine.array("y").is_some());
        apps::execute_apply(&mut engine, code).unwrap();
        assert_ne!(open(&engine), before);
    }

    #[test]
    fn image_viewer_waits_for_a_source_on_the_first_frame() {
        let (desktop, _, _) =
            first_frame_with_hint(AppKind::ImageViewer, "Choose a workspace image");
        assert!(!desktop.toolkits.apps.image.running());
    }

    #[test]
    fn import_and_dicom_idle_hints_use_secondary_text() {
        first_frame_with_hint(AppKind::ImportTool, "Choose a file to import");
        first_frame_with_hint(AppKind::DicomBrowser, "Choose a folder and press Scan");
    }

    #[test]
    fn edited_idle_apps_show_validation_and_recover() {
        for (kind, hint, original, invalid, error) in [
            (
                AppKind::ColorThresholder,
                "Choose a workspace RGB image",
                "maskedRGBImage",
                "BW",
                "Mask and image export names must differ",
            ),
            (
                AppKind::ImageViewer,
                "Choose a workspace image",
                "image_distances",
                "viewed_image",
                "Image Viewer: export names must be distinct",
            ),
            (
                AppKind::ImportTool,
                "Choose a file to import",
                "data",
                "size",
                "Import Tool: size is a function the import calls; choose another name",
            ),
            (
                AppKind::DicomBrowser,
                "Choose a folder and press Scan",
                "dicomInfo",
                "dicomVolume",
                "Volume, metadata and collection need distinct names",
            ),
        ] {
            let (mut desktop, ctx, _) = first_frame_with_hint(kind, hint);
            let size = egui::vec2(1920., 1080.);
            click_label_at(&mut desktop, &ctx, size, original);
            for (value, expected, status) in [
                (invalid, error, toolkits::AppStatus::Error),
                (original, hint, toolkits::AppStatus::Plain),
            ] {
                frame_at(
                    &mut desktop,
                    &ctx,
                    size,
                    vec![
                        egui::Event::Key {
                            key: egui::Key::A,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::COMMAND,
                        },
                        egui::Event::Paste(value.into()),
                    ],
                );
                frame_at(&mut desktop, &ctx, size, vec![]);
                let texts = clear_panes_texts(&frame_at(&mut desktop, &ctx, size, vec![]));
                assert_eq!(
                    desktop.toolkits.apps.status(kind),
                    Some((expected.into(), status)),
                    "{kind:?}"
                );
                assert!(
                    texts
                        .iter()
                        .any(|t| t.text == expected && t.clip.contains_rect(t.glyphs)),
                    "{kind:?}: {expected}"
                );
            }
        }
    }

    #[test]
    fn empty_color_thresholder_shows_disabled_channel_ranges() {
        let (mut desktop, ctx, output) =
            first_frame_with_hint(AppKind::ColorThresholder, "Choose a workspace RGB image");
        let label_pos = |label| {
            output
                .shapes
                .iter()
                .find_map(|s| text_position(&s.shape, label))
                .unwrap_or_else(|| panic!("missing {label}"))
        };
        let red = label_pos("Red");
        let green = label_pos("Green");
        for label in ["Blue", "Minimum", "Maximum"] {
            label_pos(label);
        }
        let track = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::LineSegment { points: [a, b], .. }
                    if a.y == b.y
                        && (red.y..green.y).contains(&a.y)
                        && b.x - a.x > 100.
                        && a.x <= red.x
                        && b.x > red.x =>
                {
                    Some(a.lerp(*b, 0.3))
                }
                _ => None,
            })
            .expect("visible red channel slider track");
        let limits = desktop.toolkits.apps.color.app.limits.clone();
        for pressed in [true, false] {
            pointer_frame(&mut desktop, &ctx, egui::vec2(1440., 900.), track, pressed);
        }
        assert_eq!(desktop.toolkits.apps.color.app.limits, limits);
    }

    pub(super) fn layout_frame(
        ctx: &egui::Context,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        draw: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        crate::headless::run(
            ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            draw,
        )
    }

    #[test]
    fn output_slot_contains_wide_table_and_wraps_result_text() {
        let (ctx, _desktop) = redesign_app(session::DesktopTheme::Light);
        let hits = (1..=100)
            .map(|n| format!("{n}: 1"))
            .collect::<Vec<_>>()
            .join(", ");
        for width in [1600., 900.] {
            let mut main = egui::Rect::NOTHING;
            let mut table = egui::Rect::NOTHING;
            let mut draw = |ui: &mut egui::Ui| {
                apps::three_areas(ui, AppKind::NeuralNetClustering, "Design", |ui, area| {
                    match area {
                        apps::Area::Inputs => (),
                        apps::Area::Main => {
                            main = ui.available_rect_before_wrap();
                            ui.allocate_space(main.size());
                        }
                        apps::Area::Output => {
                            apps::result_block(ui, &[("Hits by neuron", hits.clone())]);
                            if width == 1600. {
                                // Model Reducer's five-column comparison can exceed the slot.
                                table = ui.allocate_space(egui::vec2(400., 24.)).1;
                            }
                        }
                    }
                });
            };
            let size = egui::vec2(width, 1000.);
            layout_frame(&ctx, size, vec![], &mut draw);
            let output = layout_frame(&ctx, size, vec![], &mut draw);
            let texts = clear_panes_texts(&output);
            let heading = texts.iter().find(|t| t.text == "OUTPUT").unwrap();
            let values = texts.iter().find(|t| t.text == hits).unwrap();
            assert!(values.rect.height() > 2. * tokens::BODY);
            assert!(values.rect.right() <= width - tokens::L);
            if width == 1600. {
                let edge = width - apps::COLUMN;
                assert!(main.right() <= edge, "main {main:?} crossed {edge}");
                assert!(heading.rect.left() >= edge + tokens::L);
                assert!(heading.clip.contains_rect(heading.rect));
                assert!(table.right() > width, "exercise overflowing content");
            }
        }
    }

    #[test]
    fn output_labels_share_the_row_with_short_values() {
        let (ctx, _app) = redesign_app(session::DesktopTheme::Light);
        let rows = [
            ("Validation CE / % error", "0.1 / 5".into()),
            (
                "A long result label that must wrap within the Output panel",
                "125".into(),
            ),
        ];
        let mut draw = |ui: &mut egui::Ui| {
            apps::three_areas(
                ui,
                AppKind::NeuralNetPatternRecognition,
                "Training results",
                |ui, area| {
                    if area == apps::Area::Output {
                        apps::result_block(ui, &rows);
                    }
                },
            );
        };
        let size = egui::vec2(1600., 554.);
        layout_frame(&ctx, size, vec![], &mut draw);
        let texts = clear_panes_texts(&layout_frame(&ctx, size, vec![], &mut draw));
        for (i, (label, value)) in rows.iter().enumerate() {
            let label = texts.iter().find(|t| t.text == *label).unwrap();
            let value = texts.iter().find(|t| t.text == *value).unwrap();
            assert!(label.clip.contains_rect(label.rect) && value.clip.contains_rect(value.rect));
            assert!(label.rect.right() + tokens::S <= value.rect.left() + 1.);
            assert!(value.rect.height() < 2. * tokens::BODY);
            if i == 0 {
                assert_eq!(
                    label.rect.height(),
                    value.rect.height(),
                    "ordinary label wrapped"
                );
            } else {
                assert!(
                    label.rect.height() > value.rect.height(),
                    "long label should wrap"
                );
            }
        }
    }

    /// The very first frame of new results: right after a run the names stand
    /// beside the values, not over them, and nothing moves in the next frame.
    #[test]
    fn new_results_never_lie_over_each_other() {
        let (ctx, _app) = redesign_app(session::DesktopTheme::Light);
        let row = |label: &'static str, value: &str| (label, value.to_owned());
        let states = [
            vec![row("Result", "Not registered")],
            vec![
                row("Run", "1"),
                row("Transformation", "Affine"),
                row("Mean squares", "0.0012"),
            ],
            vec![
                row("Run", "1"),
                row("Transformation", &"a long value of many words ".repeat(6)),
                row("Mean squares", "0.0012"),
            ],
            vec![row("Result", "Not registered"), row("Why", "No images")],
        ];
        for rows in &states {
            let mut draw = |ui: &mut egui::Ui| {
                apps::three_areas(ui, AppKind::VideoViewer, "Video", |ui, area| {
                    if area == apps::Area::Output {
                        apps::result_block(ui, rows);
                    }
                });
            };
            let mut places = || {
                let output = layout_frame(&ctx, egui::vec2(1536., 787.), vec![], &mut draw);
                let texts = crate::headless::texts(&output);
                rows.iter()
                    .flat_map(|(label, value)| [*label, value.as_str()])
                    .map(|name| texts.iter().find(|(text, _)| text == name).unwrap().1)
                    .collect::<Vec<_>>()
            };
            let first = places();
            for (i, a) in first.iter().enumerate() {
                for b in &first[i + 1..] {
                    let both = a.intersect(*b);
                    assert!(!both.is_positive(), "{a:?} and {b:?} of {rows:?}");
                }
            }
            assert_eq!(first, places(), "{rows:?}");
        }
    }

    #[test]
    fn time_series_train_fits_wide_and_inputs_page_and_wheel_in_short_window() {
        use apps::neural_net_apps::{Mode, NeuralNet};
        let (ctx, _desktop) = redesign_app(session::DesktopTheme::Light);
        let mut app = NeuralNet::new(Mode::TimeSeries);
        let ws = apps::Snapshot::default();
        let mut draw = |ui: &mut egui::Ui| {
            apps::three_areas(ui, app.kind(), "Training results", |ui, area| {
                if area == apps::Area::Inputs {
                    app.inputs_ui(ui, &ws);
                }
            });
        };
        // The tab, toolbar and status bar occupy 96 px of the native window.
        let full = layout_frame(&ctx, egui::vec2(1600., 904.), vec![], &mut draw);
        let labels = clear_panes_texts(&full);
        for name in ["Train", "Input delays (1 to N)", "Feedback delays (1 to N)"] {
            let text = labels.iter().find(|t| t.text == name).unwrap();
            assert!(
                text.clip.contains_rect(text.rect),
                "{name}: {:?} vs {:?}",
                text.rect,
                text.clip
            );
        }
        let size = egui::vec2(900., 554.);
        let pos = egui::pos2(200., 220.);
        let y = |output: &egui::FullOutput| {
            clear_panes_texts(output)
                .into_iter()
                .find(|t| t.text == "Network")
                .map(|t| t.rect.top())
        };
        // Let the narrower viewport settle its scrollbar gutter and wrapped text.
        for _ in 0..20 {
            layout_frame(&ctx, size, vec![], &mut draw);
        }
        let initial = layout_frame(&ctx, size, vec![egui::Event::PointerMoved(pos)], &mut draw);
        let start = y(&initial).expect("network heading");
        layout_frame(
            &ctx,
            size,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::MouseWheel {
                    phase: egui::TouchPhase::Move,
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., -48.),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut draw,
        );
        // Finish the smooth wheel gesture before starting a separate key gesture.
        for _ in 0..60 {
            layout_frame(&ctx, size, vec![], &mut draw);
        }
        let moved = layout_frame(&ctx, size, vec![], &mut draw);
        assert!(
            y(&moved).unwrap() < start,
            "wheel did not move the Network heading"
        );
        layout_frame(
            &ctx,
            size,
            vec![egui::Event::Key {
                key: egui::Key::PageDown,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut draw,
        );
        for _ in 0..60 {
            let output = layout_frame(&ctx, size, vec![], &mut draw);
            if clear_panes_texts(&output)
                .iter()
                .any(|t| t.text == "Train" && t.clip.contains_rect(t.rect))
            {
                return;
            }
        }
        panic!("PageDown did not reveal Train");
    }

    fn wait(runner: &mut Runner, ctx: &egui::Context) -> Result<apps::Outputs, String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        while runner.result().is_none() {
            assert!(Instant::now() < deadline, "app run did not finish");
            runner.poll(ctx);
            std::thread::sleep(Duration::from_millis(2));
        }
        runner.result().unwrap().clone()
    }
    fn scalar(outputs: &apps::Outputs, name: &str) -> f64 {
        match &outputs[name] {
            matrust::Array::Numeric(m) => m.data()[0],
            other => panic!("{name}: {}", other.class()),
        }
    }

    #[test]
    fn app_framework_runner_returns_outputs_and_errors_surface() {
        let ctx = egui::Context::default();
        let mut runner = Runner::default();
        runner.submit(
            &ctx,
            Request {
                key: 1,
                inputs: vec![(
                    "x".into(),
                    matrust::Array::Numeric(matrust::Matrix::scalar(2.)),
                )],
                code: "y = 3*x; z = [1 2 3];".into(),
                outputs: vec!["y".into(), "z".into()],
            },
        );
        let outputs = wait(&mut runner, &ctx).unwrap();
        assert_eq!(scalar(&outputs, "y"), 6.);
        assert_eq!(outputs["z"].len(), 3);
        assert_eq!(outputs.len(), 2, "only the asked outputs come back");
        // The same key keeps its result instead of running again.
        runner.submit(
            &ctx,
            Request {
                key: 1,
                inputs: vec![],
                code: "error('not run')".into(),
                outputs: vec![],
            },
        );
        assert!(!runner.running() && runner.result().unwrap().is_ok());
        // The engine's own error text surfaces.
        runner.submit(
            &ctx,
            Request {
                key: 2,
                inputs: vec![],
                code: "error('app:boom', 'Boom %d', 7);".into(),
                outputs: vec![],
            },
        );
        let error = wait(&mut runner, &ctx).unwrap_err();
        assert!(error.contains("Boom 7"), "{error}");
        runner.submit(
            &ctx,
            Request {
                key: 3,
                inputs: vec![],
                code: "a = 1;".into(),
                outputs: vec!["b".into()],
            },
        );
        let error = wait(&mut runner, &ctx).unwrap_err();
        assert!(error.contains("did not create b"), "{error}");
        // An input name the workspace refuses is an error, not a panic.
        runner.submit(
            &ctx,
            Request {
                key: 4,
                inputs: vec![(
                    "1bad".into(),
                    matrust::Array::Numeric(matrust::Matrix::scalar(1.)),
                )],
                code: String::new(),
                outputs: vec![],
            },
        );
        assert!(wait(&mut runner, &ctx).is_err());
    }

    #[test]
    fn app_framework_new_key_cancels_the_running_job() {
        let ctx = egui::Context::default();
        let mut runner = Runner::default();
        let start = Instant::now();
        runner.submit(
            &ctx,
            Request {
                key: 10,
                inputs: vec![],
                code: "pause(60); late = 1;".into(),
                outputs: vec!["late".into()],
            },
        );
        std::thread::sleep(Duration::from_millis(50));
        runner.poll(&ctx);
        assert!(runner.running() && runner.result().is_none());
        runner.submit(
            &ctx,
            Request {
                key: 11,
                inputs: vec![],
                code: "v = 5;".into(),
                outputs: vec!["v".into()],
            },
        );
        let outputs = wait(&mut runner, &ctx).unwrap();
        assert_eq!(runner.key(), Some(11));
        assert_eq!(scalar(&outputs, "v"), 5.);
        assert!(!outputs.contains_key("late"));
        // The 60 s pause was cancelled, not waited for.
        assert!(start.elapsed() < Duration::from_secs(20));
        // Dropping a runner mid-run cancels and joins its job.
        let mut runner = Runner::default();
        runner.submit(
            &ctx,
            Request {
                key: 12,
                inputs: vec![],
                code: "pause(60);".into(),
                outputs: vec![],
            },
        );
        let start = Instant::now();
        drop(runner);
        assert!(start.elapsed() < Duration::from_secs(20));
        // stop() forgets the key: asking for it again runs again instead of
        // returning the cancelled job's error (inputs that went invalid and
        // came back, or a tab closed mid-run and reopened).
        let mut runner = Runner::default();
        let request = |code: &str| Request {
            key: 13,
            inputs: vec![],
            code: code.into(),
            outputs: vec!["w".into()],
        };
        runner.submit(&ctx, request("pause(60); w = 1;"));
        std::thread::sleep(Duration::from_millis(50));
        runner.stop();
        assert_eq!((runner.key(), runner.result().is_none()), (None, true));
        runner.submit(&ctx, request("w = 2;"));
        let outputs = wait(&mut runner, &ctx).unwrap();
        assert_eq!(scalar(&outputs, "w"), 2.);
    }

    #[test]
    fn app_framework_tool_tabs_order_close_and_restore_with_apps() {
        let pid = Tool::App(AppKind::PidTuner);
        let mut tools = toolkits::Toolkits::default();
        tools.open_tool(Tool::BlockDiagram);
        tools.open_tool(pid);
        tools.open_tool(Tool::Designer);
        assert_eq!(
            tools.tabs().collect::<Vec<_>>(),
            [Tool::BlockDiagram, pid, Tool::Designer]
        );
        assert_eq!(tools.selected_tool(), Some(Tool::Designer));
        assert_eq!(tools.tab_label(pid), "PID Tuner");
        // Unbuilt apps are listed but never open.
        for kind in AppKind::ALL.into_iter().filter(|k| !k.is_built()) {
            tools.open_tool(Tool::App(kind));
            assert!(!tools.is_open(Tool::App(kind)), "{kind:?}");
        }
        assert_eq!(
            AppKind::built().collect::<Vec<_>>(),
            [
                AppKind::CurveFitter,
                AppKind::SignalAnalyzer,
                AppKind::ImportTool,
                AppKind::PidTuner,
                AppKind::ControlSystemDesigner,
                AppKind::LinearSystemAnalyzer,
                AppKind::DistributionFitter,
                AppKind::DistributionExplorer,
                AppKind::DataCleaner,
                AppKind::Optimize,
                AppKind::SolveOde,
                AppKind::BasicFitting,
                AppKind::DataStatistics,
                AppKind::WindowDesigner,
                AppKind::SplineTool,
                AppKind::ClassificationLearner,
                AppKind::RegressionLearner,
                AppKind::ImageSegmenter,
                AppKind::ImageRegionAnalyzer,
                AppKind::ColorThresholder,
                AppKind::ImageViewer,
                AppKind::VideoViewer,
                AppKind::ImageBatchProcessor,
                AppKind::ModelReducer,
                AppKind::SystemIdentification,
                AppKind::FilterVisualizer,
                AppKind::WaveletDenoiser,
                AppKind::MultiresAnalyzer,
                AppKind::WaveletTfAnalyzer,
                AppKind::ComparisonTool,
                AppKind::Profiler,
                AppKind::NeuralNetFitting,
                AppKind::NeuralNetPatternRecognition,
                AppKind::NeuralNetClustering,
                AppKind::NeuralNetTimeSeries,
                AppKind::FuzzyLogicDesigner,
                AppKind::BitErrorRateAnalysis,
                AppKind::WirelessWaveformGenerator,
                AppKind::EconometricModeler,
                AppKind::MpcDesigner,
                AppKind::DicomBrowser,
                AppKind::RegistrationEstimator,
                AppKind::CameraCalibrator,
                AppKind::VolumeViewer,
                AppKind::AppDesigner,
                AppKind::PdeModeler,
            ]
        );
        assert_eq!(tools.selected_tool(), Some(Tool::Designer));
        // Closing the shown app hands the area to the first open tab.
        tools.select_tool(pid);
        tools.close_tool(pid);
        assert!(!tools.is_open(pid));
        assert_eq!(tools.selected_tool(), Some(Tool::BlockDiagram));
        assert_eq!(
            tools.tabs().collect::<Vec<_>>(),
            [Tool::BlockDiagram, Tool::Designer]
        );
        // Reopened, it moves to the end like an editor tab.
        tools.open_tool(pid);
        assert_eq!(
            tools.tabs().collect::<Vec<_>>(),
            [Tool::BlockDiagram, Tool::Designer, pid]
        );
        // Session tabs keep the order and the shown app.
        let layout = tools.tab_layout().unwrap();
        use matrust::session::ToolTab;
        assert_eq!(
            layout.open.iter().collect::<Vec<_>>(),
            [ToolTab::BlockDiagram, ToolTab::Designer, ToolTab::PidTuner]
        );
        assert_eq!(layout.selected, Some(ToolTab::PidTuner));
        let text = serde_json::to_string(&session::DesktopLayout {
            tools: Some(layout),
            ..Default::default()
        })
        .unwrap();
        let back: session::DesktopLayout = serde_json::from_str(&text).unwrap();
        let mut restored = toolkits::Toolkits::default();
        assert_eq!(restored.restore_tab_layout(back.tools), Some(pid));
        assert_eq!(
            restored.tabs().collect::<Vec<_>>(),
            [Tool::BlockDiagram, Tool::Designer, pid]
        );
        // Everything closed: no tabs saved.
        for tool in [Tool::BlockDiagram, Tool::Designer, pid] {
            tools.close_tool(tool);
        }
        assert!(tools.tab_layout().is_none() && tools.selected_tool().is_none());
    }

    #[test]
    fn app_framework_app_tabs_survive_session_recovery_and_old_sessions_load() {
        let pid = Tool::App(AppKind::PidTuner);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let mut app = Workspace::with_context(egui::Context::default(), true);
        app.toolkits.open_tool(Tool::Designer);
        app.toolkits.open_tool(pid);
        app.toolkits.open_tool(Tool::BlockDiagram);
        app.select_tool_tab(pid);
        matrust::session::SessionStore::new(&path)
            .save(app.snapshot())
            .unwrap();
        let saved = matrust::session::Session::load(&path).unwrap();
        let mut restored = Workspace::with_context(egui::Context::default(), true);
        restored.restore_session(saved);
        assert_eq!(
            restored.toolkits.tabs().collect::<Vec<_>>(),
            [Tool::Designer, pid, Tool::BlockDiagram]
        );
        assert_eq!(restored.toolkits.selected_tool(), Some(pid));
        // A legacy session written before stage 3: "model" maps to BlockDiagram.
        let mut json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        json["layout"]["tools"] = serde_json::json!({"open": ["model", null], "selected": "model"});
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        let saved = matrust::session::Session::load(&path).unwrap();
        let mut restored = Workspace::with_context(egui::Context::default(), true);
        restored.restore_session(saved);
        assert_eq!(
            restored.toolkits.tabs().collect::<Vec<_>>(),
            [Tool::BlockDiagram]
        );
        assert_eq!(restored.toolkits.selected_tool(), Some(Tool::BlockDiagram));
    }

    #[test]
    fn app_framework_preview_export_and_saved_script_are_the_same_text() {
        let ws = apps::Snapshot::default();
        let mut host = apps::Host::new(apps::pid_tuner::PidTuner::default());
        let script = host.app.script(&ws).unwrap();
        assert_eq!(
            script,
            "G = tf([1], [1 3 3 1]);\nC = pidtune(G, 'PID');\nstep(feedback(C*G, 1))\n"
        );
        // Preview: the script itself, then read-only probe lines.
        let request = host.request(&ws).unwrap();
        assert!(request.code.starts_with(&script));
        assert!(request.outputs.iter().all(|name| name.starts_with("app_")));
        // Export runs the same text in the workspace, inside the
        // all-or-nothing wrapper.
        let Some(toolkits::Action::ExportScript(export)) = host.export(&ws) else {
            panic!("export action")
        };
        assert!(export.contains(&format!("try\n{}\ncatch", script.trim_end())));
        // The saved script: a header saying which app and when, then the same text.
        let when = 1_794_389_400; // 2026-11-11 09:30 UTC
        let Some(toolkits::Action::SaveAppScript(kind, saved)) = host.generate(&ws, when) else {
            panic!("generate action")
        };
        assert_eq!(kind, AppKind::PidTuner);
        assert_eq!(
            saved,
            format!("{}{script}", apps::script_header(AppKind::PidTuner, when))
        );
        assert!(saved.starts_with("% PID Tuner (MatRust app), generated 2026-11-11 09:30 UTC.\n"));
        // The key follows the text and the inputs' values.
        let mut ws = apps::Snapshot::default();
        let first = host.request(&ws).unwrap().key;
        ws.sync(&BTreeMap::from([(
            "G".to_owned(),
            matrust::Array::Numeric(matrust::Matrix::scalar(1.)),
        )]));
        // G is taken now: the plant becomes G1, a new script and key.
        assert!(host.app.script(&ws).unwrap().starts_with("G1 = tf("));
        assert_ne!(host.request(&ws).unwrap().key, first);
    }

    #[test]
    fn app_framework_default_names_do_not_clobber_and_numbers_round_trip() {
        let taken = ["C", "C1", "x"];
        assert_eq!(apps::unused_name("C", |n| taken.contains(&n)), "C2");
        assert_eq!(apps::unused_name("G", |n| taken.contains(&n)), "G");
        assert_eq!(apps::number(3.), "3");
        assert_eq!(apps::number(-0.5), "-0.5");
        let wc = 50_f64.to_radians().tan();
        assert_eq!(apps::number(wc).parse::<f64>().unwrap(), wc);
        assert_eq!(apps::short(1234.5678), "1234.6");
        assert_eq!(apps::short(0.000123456), "1.2346e-4");
        assert_eq!(apps::short(f64::INFINITY), "Inf");
        assert_eq!(apps::short(f64::NAN), "—");
    }

    #[test]
    fn app_framework_snapshot_versions_follow_values_and_lists_models() {
        let mut engine = matrust::Engine::default();
        engine
            .execute(
                "G = tf(1,[1 1]); H = zpk([],[-1 -2],3); S = ss(-1,1,1,0); K = pid(1,2); x = 4;",
            )
            .unwrap();
        let mut ws = apps::Snapshot::default();
        ws.sync(&engine.workspace());
        assert_eq!(
            ws.lti_models().collect::<Vec<_>>(),
            [("G", "tf"), ("H", "zpk"), ("S", "ss")]
        );
        let (g, x) = (ws.version("G"), ws.version("x"));
        engine.execute("x = 5;").unwrap();
        ws.sync(&engine.workspace());
        assert_eq!(
            ws.version("G"),
            g,
            "an unchanged variable keeps its version"
        );
        assert_ne!(ws.version("x"), x);
        assert_eq!(
            matrust::engine::lti_class(ws.get("K").unwrap()),
            Some("pid")
        );
        assert_eq!(matrust::engine::lti_class(ws.get("x").unwrap()), None);
    }

    /// A failed Export writes no outputs: earlier values come back, new
    /// names are cleared, the error still reaches the user.
    #[test]
    fn failed_export_restores_or_clears_exported_names() {
        let names = vec!["G".to_string(), "C".to_string()];
        let script = "G = 7;\nC = 3;\nerror('app:x', 'export failed here');\n";
        let wrapped = apps::all_or_nothing(script, &names);
        let value = |a: &matrust::Array| match a {
            matrust::Array::Numeric(m) => m.data().to_vec(),
            other => panic!("not numeric: {}", other.class()),
        };
        let mut engine = matrust::Engine::default();
        engine.execute("G = 5; other = 1;").unwrap();
        let err = engine.execute(&wrapped).expect_err("export must fail");
        assert!(err.to_string().contains("export failed here"), "{err}");
        let ws = engine.workspace();
        assert_eq!(value(ws.get("G").unwrap()), vec![5.]);
        assert!(!ws.contains_key("C"));
        assert!(ws.contains_key("other"));
        assert!(!ws.contains_key("mrexp_had") && !ws.contains_key("mrexp_old"));
        // Success leaves the outputs and no helper variables.
        let ok = apps::all_or_nothing("G = 7;\nC = 3;\n", &names);
        engine.execute(&ok).unwrap();
        let ws = engine.workspace();
        assert_eq!(value(ws.get("C").unwrap()), vec![3.]);
        assert!(!ws.contains_key("mrexp_had"));
    }

    /// Export leaves the exported names in the workspace and nothing else, also
    /// after an error. A variable that was there before stays.
    #[test]
    fn app_framework_export_clears_the_helper_variables_of_its_script() {
        let exported = ["G".to_string()];
        let script = "a = 1; b(2) = 2; c.d = 3; keep = 4;\n\
                      for k = 1:2, e = k; end\n\
                      if a, f = 1; else, g = 1; end\n\
                      try, h = 1; catch m, n = 1; end\n\
                      G = own(a);\n\
                      function y = own(x)\ny = x + 1;\nend\n";
        let mut engine = matrust::Engine::default();
        engine.execute("keep = 0;").unwrap();
        let mut ws = apps::Snapshot::default();
        ws.sync(&engine.workspace());
        let helpers = apps::helper_names(script, &exported, &ws);
        assert_eq!(
            helpers,
            ["a", "b", "c", "e", "f", "g", "h", "k", "m", "n"].map(String::from)
        );
        for (script, names) in [
            (script.to_string(), &["G", "keep"][..]),
            (
                script.replace("G = own(a);", "G = own(a); error('stop here');"),
                &["keep", "matrust_export_error"][..],
            ),
        ] {
            let mut engine = engine.clone();
            let done = engine.execute(&apps::wrap_export(&script, &exported, &helpers));
            assert_eq!(done.is_ok(), names.contains(&"G"));
            let left: Vec<String> = engine.workspace().keys().cloned().collect();
            assert_eq!(left, names);
        }
    }

    #[test]
    fn app_framework_export_reserved_names_are_rejected() {
        let ws = apps::Snapshot::default();
        for name in [
            "mrexp_old",
            "mrexp_had",
            "matrust_export_error",
            "mrexp_complete",
        ] {
            let mut app = apps::pid_tuner::PidTuner::default();
            app.controller_edited = true;
            app.controller_name = name.into();
            let error = app.script(&ws).expect_err(name);
            assert!(error.contains("reserved"), "{error}");
            let reserved = |result: Result<(), String>| {
                let error = result.expect_err(name);
                assert!(error.contains("reserved"), "{name}: {error}");
            };
            let mut optimize = apps::optimize_app::Optimize::default();
            optimize.names[0] = name.into();
            optimize.edited[0] = true;
            reserved(optimize.output_names(&ws, &[]).map(|_| ()));
            let mut ode = apps::solve_ode_app::SolveOde::default();
            ode.names[0].text = name.into();
            ode.names[0].edited = true;
            reserved(ode.output_names(&ws).map(|_| ()));
            let mut basic = apps::basic_fitting::BasicFitting::default();
            basic.fit_names[3] = name.into();
            reserved(basic.output_names(&ws).map(|_| ()));
            let mut stats = apps::data_statistics::DataStatistics::default();
            stats.x_name = name.into();
            stats.x_edited = true;
            reserved(stats.names(&ws).map(|_| ()));
            let mut curve = apps::curve_fitter::CurveFitter::default();
            curve.fit_mut().fit_name = name.into();
            curve.fit_mut().fit_edited = true;
            reserved(curve.output_names(&ws).map(|_| ()));
            let mut signal = apps::signal_analyzer::SignalAnalyzer::default();
            signal.pxx_name = name.into();
            signal.pxx_edited = true;
            reserved(signal.spectrum_names(&ws).map(|_| ()));
            let mut distribution = apps::distribution_fitter::DistributionFitter::default();
            distribution.fits[0].object = name.into();
            distribution.fits[0].object_edited = true;
            distribution.fits[0].export = true;
            reserved(distribution.object_names(&ws).map(|_| ()));
            let mut cleaner = apps::data_cleaner::DataCleaner::default();
            cleaner.output_name = name.into();
            cleaner.output_edited = true;
            reserved(cleaner.output(&ws).map(|_| ()));
            let mut control = apps::control_system_designer::ControlSystemDesigner::default();
            control.c_name = name.into();
            control.c_edited = true;
            reserved(control.script(&ws).map(|_| ()));
            let mut linear = apps::linear_system_analyzer::LinearSystemAnalyzer::default();
            linear.expression = "tf(1,[1 1])".into();
            linear.add_expression(&ws).unwrap();
            linear.prepare(&ws);
            if let Some((request, names)) = linear.shape_request_for(&ws) {
                let key = request.key;
                let result = apps::run(&mut matrust::Engine::default(), request);
                linear.receive_shapes(key, &names, &result);
            }
            linear.export_names.insert("y".into(), (name.into(), true));
            reserved(linear.script(&ws).map(|_| ()));
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("input.csv");
            std::fs::write(&path, "x,y\n1,2\n3,4\n").unwrap();
            let mut import = apps::import_tool::ImportTool::default();
            import.choose(path);
            import.name = name.into();
            import.name_edited = true;
            reserved(import.script(&ws).map(|_| ()));
        }
    }

    #[test]
    fn app_framework_export_cancel_and_early_return_restore_workspace() {
        for stop in ["return", "pause(60)", "error('export failure')"] {
            let mut engine = matrust::Engine::default();
            engine.execute("G=5; other=[8 9];").unwrap();
            let names = vec!["G".into(), "C".into()];
            let script = apps::all_or_nothing(&format!("G=7; C=3; {stop};"), &names);
            let cancel = engine.cancellation();
            let thread = (stop == "pause(60)").then(|| {
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    cancel.store(true, Ordering::Relaxed);
                })
            });
            let result = worker::perform(
                &mut engine,
                worker::Job::ExportAppScript(script, std::env::current_dir().unwrap()),
            );
            if let Some(thread) = thread {
                thread.join().unwrap();
            }
            assert!(result.is_err(), "{stop} must not complete Export");
            assert_eq!(engine.variables["G"].data(), &[5.], "{stop}");
            assert!(!engine.contains_array("C"), "{stop}");
            assert_eq!(engine.variables["other"].data(), &[8., 9.]);
            for name in [
                "mrexp_had",
                "mrexp_old",
                "matrust_export_error",
                "mrexp_complete",
            ] {
                assert!(!engine.contains_array(name), "left {name} after {stop}");
            }
        }
    }

    #[test]
    fn app_framework_folder_change_invalidates_completed_and_running_jobs() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for (folder, value) in [(a.path(), 1), (b.path(), 2)] {
            std::fs::write(
                folder.join("folder_value.m"),
                format!("function v=folder_value()\nv={value};\nend\n"),
            )
            .unwrap();
        }
        let ctx = egui::Context::default();
        let mut runner = Runner::default();
        let request = |pause: &str| Request {
            key: 73,
            inputs: vec![],
            code: format!("{pause}v=folder_value();"),
            outputs: vec!["v".into()],
        };
        runner.set_folder(Some(a.path()));
        runner.submit(&ctx, request(""));
        assert_eq!(scalar(&wait(&mut runner, &ctx).unwrap(), "v"), 1.);
        runner.set_folder(Some(b.path()));
        assert!(runner.key().is_none() && runner.result().is_none());
        runner.submit(&ctx, request(""));
        assert_eq!(scalar(&wait(&mut runner, &ctx).unwrap(), "v"), 2.);
        runner.stop();
        runner.submit(&ctx, request("pause(60);"));
        runner.set_folder(Some(a.path()));
        runner.submit(&ctx, request(""));
        assert_eq!(scalar(&wait(&mut runner, &ctx).unwrap(), "v"), 1.);
    }

    #[test]
    fn app_framework_export_success_keeps_local_functions_and_cleans_bookkeeping() {
        let mut engine = matrust::Engine::default();
        engine.execute("G=5; other=[8 9];").unwrap();
        let script = apps::all_or_nothing(
            "G=twice(7); C=3;\nfunction v=twice(x)\nv=2*x;\nend\n",
            &["G".into(), "C".into()],
        );
        worker::perform(
            &mut engine,
            worker::Job::ExportAppScript(script, std::env::current_dir().unwrap()),
        )
        .unwrap();
        assert_eq!(engine.variables["G"].data(), &[14.]);
        assert_eq!(engine.variables["C"].data(), &[3.]);
        for name in [
            "mrexp_had",
            "mrexp_old",
            "matrust_export_error",
            "mrexp_complete",
        ] {
            assert!(!engine.contains_array(name), "left {name}");
        }
    }

    #[test]
    fn app_framework_cancelled_solver_exports_restore_setup_and_outputs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("longobjective.m"),
            "function v=longobjective(x)\npause(60); v=sum(x.^2);\nend\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("longrhs.m"),
            "function v=longrhs(t,y)\npause(60); v=-y;\nend\n",
        )
        .unwrap();
        let mut engine = matrust::Engine::default();
        engine
            .execute("solution=12; t=13; y=14; keep=[8 9];")
            .unwrap();
        let before = engine.workspace();
        let mut ws = apps::Snapshot::default();
        ws.sync(&before);
        let mut optimize = apps::Host::new(apps::optimize_app::Optimize::default());
        optimize.app.spec.objective.source = apps::optimize_app::Source::File;
        optimize.app.spec.objective.file = "longobjective".into();
        optimize.app.names[0] = "solution".into();
        optimize.app.edited[0] = true;
        optimize.app.run();
        optimize.app.prepare(&ws);
        let mut ode = apps::Host::new(apps::solve_ode_app::SolveOde::default());
        ode.app.spec.source = apps::solve_ode_app::Source::Function;
        ode.app.spec.function = "@(t,y) longrhs(t,y)".into();
        ode.app.spec.y0 = "1".into();
        ode.app.spec.tspan = "[0 1]".into();
        ode.app.names[0].text = "t".into();
        ode.app.names[0].edited = true;
        ode.app.names[1].text = "y".into();
        ode.app.names[1].edited = true;
        ode.app.run();
        ode.app.prepare(&ws);
        let exports = [
            (optimize.export(&ws).unwrap(), optimize.app.exported(&ws)),
            (ode.export(&ws).unwrap(), ode.app.exported(&ws)),
        ];
        for (action, names) in exports {
            let toolkits::Action::ExportScript(script) = action else {
                panic!("export action");
            };
            engine.cancellation().store(false, Ordering::Relaxed);
            let cancel = engine.cancellation();
            let thread = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                cancel.store(true, Ordering::Relaxed);
            });
            let result = worker::perform(
                &mut engine,
                worker::Job::ExportAppScript(script, dir.path().into()),
            );
            thread.join().unwrap();
            assert!(result.unwrap_err().to_lowercase().contains("cancel"));
            for name in names {
                match before.get(&name) {
                    Some(old) => assert!(
                        old.same_snapshot(&engine.array(&name).unwrap()),
                        "changed {name}"
                    ),
                    None => assert!(!engine.contains_array(&name), "left {name}"),
                }
            }
            for name in [
                "mrexp_had",
                "mrexp_old",
                "matrust_export_error",
                "mrexp_complete",
            ] {
                assert!(!engine.contains_array(name), "left {name}");
            }
        }
    }
}
