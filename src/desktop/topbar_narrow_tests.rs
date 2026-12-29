// Top bar at narrow window widths: the right block (Help, Menu, Search) is
// measured first; mode tabs lose their labels, the brand its word mark, then
// the M; last, trailing tabs move into a "More modes" tab.
// Nothing overlaps, nothing is clipped, every control is clickable once.
mod topbar_narrow_tests {
    use super::*;

    const TOPBAR_WIDTHS: [f32; 5] = [1200., 1000., 760., 600., 480.];
    const TOPBAR_HEIGHT: f32 = 700.;

    fn topbar_rects(ctx: &egui::Context, width: f32) -> Vec<egui::Rect> {
        ctx.interactive_rects_last_pass()
            .into_iter()
            .filter(|r| r.center().y < tokens::TOP_BAR && r.center().x < width)
            .collect()
    }

    /// Text shapes in the top bar: (text, glyph box, fully inside its clip).
    fn topbar_texts(output: &egui::FullOutput) -> Vec<(String, egui::Rect, bool)> {
        fn walk(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect, bool)>) {
            match shape {
                egui::Shape::Text(t) => {
                    let rect = t.visual_bounding_rect();
                    if rect.center().y < tokens::TOP_BAR && !t.galley.text().is_empty() {
                        out.push((
                            t.galley.text().to_owned(),
                            rect,
                            clip.expand(0.5).contains_rect(rect),
                        ));
                    }
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        // Callers move the pointer away first, so no tooltip covers the bar.
        for s in &output.shapes {
            walk(&s.shape, s.clip_rect, &mut out);
        }
        out
    }

    fn topbar_click(app: &mut Workspace, ctx: &egui::Context, size: egui::Vec2, pos: egui::Pos2) {
        frame_at(app, ctx, size, vec![egui::Event::PointerMoved(pos)]);
        pointer_frame(app, ctx, size, pos, true);
        pointer_frame(app, ctx, size, pos, false);
        frame_at(app, ctx, size, vec![]);
    }

    fn topbar_escape(app: &mut Workspace, ctx: &egui::Context, size: egui::Vec2) {
        for pressed in [true, false] {
            frame_at(
                app,
                ctx,
                size,
                vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        frame_at(app, ctx, size, vec![]);
    }

    #[test]
    fn short_file_menu_keeps_first_and_last_actions_on_screen() {
        for height in [325., 400.] {
            let ctx = egui::Context::default();
            let mut app = Workspace::with_context(ctx.clone(), true);
            let size = egui::vec2(480., height);
            click_label_at(&mut app, &ctx, size, "Menu");
            click_label_at(&mut app, &ctx, size, "File");
            for _ in 0..3 {
                frame_at(&mut app, &ctx, size, vec![]);
            }
            let output = frame_at(&mut app, &ctx, size, vec![]);
            for label in ["New script", "Run selection · F9"] {
                assert!(
                    output.shapes.iter().any(|s| {
                        text_position(&s.shape, label).is_some_and(|p| {
                            ctx.content_rect().shrink(10.).contains(p) && s.clip_rect.contains(p)
                        })
                    }),
                    "{label} clipped at height {height}"
                );
            }
        }
    }

    #[test]
    fn short_layout_menu_keeps_presets_and_inspector_reachable() {
        for height in [325., 400., 420., 490., 600.] {
            let ctx = egui::Context::default();
            let mut app = Workspace::with_context(ctx.clone(), true);
            let size = egui::vec2(480., height);
            click_label_at(&mut app, &ctx, size, "Menu");
            click_label_at(&mut app, &ctx, size, "Layout");
            for _ in 0..3 {
                frame_at(&mut app, &ctx, size, vec![]);
            }
            let output = frame_at(&mut app, &ctx, size, vec![]);
            for label in ["Save layout...", "Workspace Inspector"] {
                assert!(
                    output.shapes.iter().any(|s| {
                        text_position(&s.shape, label).is_some_and(|p| {
                            ctx.content_rect().shrink(10.).contains(p) && s.clip_rect.contains(p)
                        })
                    }),
                    "{label} clipped at height {height}"
                );
            }
            if height < 420. {
                click_label_at(&mut app, &ctx, size, "Layout presets");
            }
            click_label_at(&mut app, &ctx, size, "Editor only");
            assert_eq!(app.mode(), modes::Mode::Editor);
        }
    }

    #[test]
    fn narrow_history_recall_accepts_typing_at_end_of_command() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        let size = egui::vec2(480., 325.);
        app.history.push("disp('α')".into());
        app.command = "x".into();
        for _ in 0..3 {
            frame_at(&mut app, &ctx, size, vec![]);
        }
        command_window::set_cursor(&ctx, 0);
        click_label_at(&mut app, &ctx, size, "History");
        click_label_at(&mut app, &ctx, size, "disp('α')");
        assert_eq!(app.command, "disp('α')");
        frame_at(&mut app, &ctx, size, vec![egui::Event::Text(";".into())]);
        assert_eq!(app.command, "disp('α');");
    }

    #[test]
    fn topbar_narrow_never_overlaps_or_clips_and_every_control_clicks_once() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        let mut seen_levels = std::collections::BTreeSet::new();
        for width in TOPBAR_WIDTHS {
            let size = egui::vec2(width, TOPBAR_HEIGHT);
            let bar =
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, tokens::TOP_BAR));
            for mode in modes::Mode::ALL {
                app.set_mode(mode);
                frame_at(&mut app, &ctx, size, vec![egui::Event::PointerGone]);
                for _ in 0..3 {
                    frame_at(&mut app, &ctx, size, vec![]);
                }
                let output = frame_at(&mut app, &ctx, size, vec![]);
                let at = format!("{width} px, {mode:?}");

                // Inside the bar and pairwise disjoint.
                let rects = topbar_rects(&ctx, width);
                for r in &rects {
                    assert!(
                        bar.expand(0.5).contains_rect(*r),
                        "{at}: control {r:?} leaves the bar"
                    );
                }
                for (i, a) in rects.iter().enumerate() {
                    for b in &rects[i + 1..] {
                        let overlap = a.intersect(*b);
                        assert!(
                            !overlap.is_positive() || overlap.area() < 1.,
                            "{at}: controls {a:?} and {b:?} overlap"
                        );
                    }
                }

                // Texts are whole, inside the bar, and never on top of each other.
                let texts = topbar_texts(&output);
                for (text, rect, whole) in &texts {
                    assert!(*whole, "{at}: {text:?} is clipped");
                    assert!(
                        bar.expand(0.5).contains_rect(*rect),
                        "{at}: {text:?} leaves the bar"
                    );
                }
                for (i, (ta, a, _)) in texts.iter().enumerate() {
                    for (tb, b, _) in &texts[i + 1..] {
                        let overlap = a.intersect(*b);
                        assert!(
                            !overlap.is_positive() || overlap.area() < 1.,
                            "{at}: {ta:?} and {tb:?} overlap"
                        );
                    }
                }
                let has = |label: &str| texts.iter().any(|(t, _, _)| t == label);
                let labels = has("Command");
                let word_mark = has("MatRust");
                assert_eq!(
                    modes::Mode::ALL.iter().all(|m| has(m.label())),
                    labels,
                    "{at}: tabs show all labels or none"
                );
                assert!(
                    word_mark || !labels,
                    "{at}: the word mark goes only after tab labels"
                );
                seen_levels.insert((width as u32, labels, word_mark));
                // Wide windows show the search field, narrow ones a "Search" button.
                let search = if width < tokens::SEARCH_ICON_WIDTH {
                    "Search"
                } else {
                    "Search functions and actions"
                };
                for label in [search, "Menu", "Help"] {
                    assert!(has(label), "{at}: {label} keeps its text");
                }

                // Each mode tab: one control under its centre; a click selects it.
                for target in modes::Mode::ALL {
                    let tab = ctx
                        .read_response(modes::mode_tab_id(target.label()))
                        .unwrap_or_else(|| panic!("{at}: no {target:?} tab"));
                    let center = tab.rect.center();
                    assert_eq!(
                        rects.iter().filter(|r| r.contains(center)).count(),
                        1,
                        "{at}: {target:?} tab is not hit exactly once"
                    );
                    topbar_click(&mut app, &ctx, size, center);
                    assert_eq!(app.mode(), target, "{at}: clicking the {target:?} tab");
                }
                app.set_mode(mode);
                for _ in 0..2 {
                    frame_at(&mut app, &ctx, size, vec![]);
                }

                // Search, Menu and Help: one control under their text; a click opens them.
                for label in [search, "Menu", "Help"] {
                    frame_at(&mut app, &ctx, size, vec![egui::Event::PointerGone]);
                    let output = frame_at(&mut app, &ctx, size, vec![]);
                    let center = topbar_texts(&output)
                        .into_iter()
                        .find(|(t, _, _)| t == label)
                        .map(|(_, r, _)| r.center())
                        .unwrap();
                    let rects = topbar_rects(&ctx, width);
                    assert_eq!(
                        rects.iter().filter(|r| r.contains(center)).count(),
                        1,
                        "{at}: {label} is not hit exactly once"
                    );
                    topbar_click(&mut app, &ctx, size, center);
                    if label == search {
                        assert!(
                            app.global_search.is_open(),
                            "{at}: Search opens the palette"
                        );
                        app.global_search.close(&ctx);
                        frame_at(&mut app, &ctx, size, vec![]);
                    } else {
                        assert!(
                            egui::Popup::is_any_open(&ctx),
                            "{at}: {label} opens its menu"
                        );
                        topbar_escape(&mut app, &ctx, size);
                        assert!(!egui::Popup::is_any_open(&ctx), "{at}: {label} menu closes");
                    }
                    assert_eq!(app.mode(), mode, "{at}: {label} keeps the mode");
                }
            }
        }
        // Wide windows keep everything; the narrowest shows icon-only tabs.
        assert!(seen_levels.contains(&(1200, true, true)), "{seen_levels:?}");
        assert!(
            seen_levels
                .iter()
                .any(|&(w, labels, _)| w == 600 && !labels),
            "{seen_levels:?}"
        );
    }

    #[test]
    fn topbar_narrow_icon_tabs_keep_their_label_on_hover_and_by_name() {
        let ctx = egui::Context::default();
        let mut app = Workspace::with_context(ctx.clone(), true);
        let size = egui::vec2(480., TOPBAR_HEIGHT);
        for _ in 0..3 {
            frame_at(&mut app, &ctx, size, vec![]);
        }
        let output = frame_at(&mut app, &ctx, size, vec![]);
        assert!(
            !topbar_texts(&output).iter().any(|(t, _, _)| t == "Apps"),
            "at 480 px the tabs are icons"
        );
        let tab = ctx.read_response(modes::mode_tab_id("Apps")).unwrap();
        // Hover text names the mode.
        ctx.all_styles_mut(|style| style.interaction.tooltip_delay = 0.);
        for _ in 0..5 {
            frame_at(
                &mut app,
                &ctx,
                size,
                vec![egui::Event::PointerMoved(tab.rect.center())],
            );
        }
        let output = frame_at(&mut app, &ctx, size, vec![]);
        assert!(
            output.shapes.iter().any(|s| {
                fn any_text(shape: &egui::Shape) -> bool {
                    match shape {
                        egui::Shape::Text(t) => t.galley.text().starts_with("Apps ("),
                        egui::Shape::Vec(v) => v.iter().any(any_text),
                        _ => false,
                    }
                }
                any_text(&s.shape)
            }),
            "hovering the Apps icon shows its label"
        );
        // Tests that click a tab by name still reach it.
        click_label_at(&mut app, &ctx, size, "Apps");
        assert_eq!(app.mode(), modes::Mode::Apps);
    }

    /// Puts the app in one state of the reachability matrix and settles the
    /// top bar; `base` is the mode shown when no app is docked.
    fn topbar_state(
        app: &mut Workspace,
        ctx: &egui::Context,
        size: egui::Vec2,
        (docked, hidden, busy): (bool, bool, bool),
        base: modes::Mode,
    ) {
        app.layout.toolstrip_collapsed = hidden;
        app.busy = busy;
        if docked {
            app.open_app(toolkits::Tool::Designer);
        } else {
            app.set_mode(base);
        }
        frame_at(app, ctx, size, vec![egui::Event::PointerGone]);
        for _ in 0..3 {
            frame_at(app, ctx, size, vec![]);
        }
        assert_eq!(app.docked_tool().is_some(), docked);
        assert_eq!(app.busy, busy);
    }

    /// Centre of the painted text `label` inside `area`, if any.
    fn text_center_in(
        output: &egui::FullOutput,
        area: egui::Rect,
        label: &str,
    ) -> Option<egui::Pos2> {
        fn walk(shape: &egui::Shape, area: egui::Rect, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center()).filter(|c| area.contains(*c))
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, area, label)),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .rev()
            .find_map(|s| walk(&s.shape, area, label))
    }

    /// At the window minimum and just above it, with and without a docked
    /// app, tools shown or hidden, idle or busy, light or dark, every mode is
    /// reachable: its tab is drawn whole inside the bar with no other control
    /// on it, or it is an entry of the "More modes" tab. A click switches mode.
    #[test]
    fn topbar_narrow_every_mode_stays_reachable_with_a_docked_app_and_tools_hidden() {
        let mut arrangements = Vec::new();
        for theme in [session::DesktopTheme::Light, session::DesktopTheme::Dark] {
            for docked in [false, true] {
                let ctx = egui::Context::default();
                let mut app = Workspace::with_context(ctx.clone(), true);
                app.layout.theme = Some(theme);
                app.apply_desktop_theme(&ctx);
                for width in [480., 560., 640.] {
                    let size = egui::vec2(width, TOPBAR_HEIGHT);
                    let bar = egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, tokens::TOP_BAR),
                    );
                    for hidden in [false, true] {
                        for busy in [false, true] {
                            let state = (docked, hidden, busy);
                            let at = format!(
                                "{theme:?}, {width} px, docked {docked}, tools hidden {hidden}, busy {busy}"
                            );
                            let mut inline = 0;
                            for target in modes::Mode::ALL {
                                // Undocked, start away from the target so the click shows.
                                let base = if target == modes::Mode::Command {
                                    modes::Mode::Editor
                                } else {
                                    modes::Mode::Command
                                };
                                topbar_state(&mut app, &ctx, size, state, base);
                                let rects = topbar_rects(&ctx, width);
                                // Drawn whole, inside the bar, and the only control under it.
                                let alone = |what: &str, r: &egui::Response| {
                                    assert!(
                                        bar.expand(0.5).contains_rect(r.rect),
                                        "{at}: {what} {:?} leaves the bar",
                                        r.rect
                                    );
                                    assert!(
                                        (r.interact_rect.area() - r.rect.area()).abs() < 1.,
                                        "{at}: {what} {:?} is clipped to {:?}",
                                        r.rect,
                                        r.interact_rect
                                    );
                                    let hits = rects
                                        .iter()
                                        .filter(|o| o.intersect(r.rect).area() >= 1.)
                                        .count();
                                    assert_eq!(hits, 1, "{at}: {what} {:?} is overlapped", r.rect);
                                };
                                if let Some(tab) =
                                    ctx.read_response(modes::mode_tab_id(target.label()))
                                {
                                    alone(target.label(), &tab);
                                    inline += 1;
                                    topbar_click(&mut app, &ctx, size, tab.rect.center());
                                } else {
                                    let more = ctx
                                        .read_response(modes::mode_tab_id(modes::OVERFLOW_LABEL))
                                        .unwrap_or_else(|| {
                                            panic!(
                                                "{at}: {target:?} has neither a tab nor More modes"
                                            )
                                        });
                                    alone(modes::OVERFLOW_LABEL, &more);
                                    topbar_click(&mut app, &ctx, size, more.rect.center());
                                    let popup = egui::Popup::default_response_id(&more);
                                    assert!(
                                        egui::Popup::is_id_open(&ctx, popup),
                                        "{at}: More modes opens its menu"
                                    );
                                    let output = frame_at(&mut app, &ctx, size, vec![]);
                                    let area = ctx.memory(|m| m.area_rect(popup)).unwrap();
                                    let entry = text_center_in(&output, area, target.label())
                                        .unwrap_or_else(|| {
                                            panic!("{at}: {target:?} is not in More modes")
                                        });
                                    topbar_click(&mut app, &ctx, size, entry);
                                    assert!(
                                        !egui::Popup::is_any_open(&ctx),
                                        "{at}: choosing a mode closes More modes"
                                    );
                                }
                                assert_eq!(app.mode(), target, "{at}: clicking {target:?}");
                            }
                            arrangements.push((width as u32, docked, hidden, busy, inline));
                        }
                    }
                }
                app.busy = false;
            }
        }
        // The review case (480 px, Filter Designer docked, tools hidden) keeps
        // all four icon tabs once the M goes; a Stop button on top of it sends
        // the last tabs into More modes.
        assert!(
            arrangements.contains(&(480, true, true, false, 4)),
            "{arrangements:?}"
        );
        assert!(
            arrangements.iter().any(
                |&(w, docked, hidden, busy, inline)| (w, docked, hidden, busy)
                    == (480, true, true, true)
                    && inline < 4
            ),
            "{arrangements:?}"
        );
    }
}
