// How the components of app windows look and answer the pointer: size of a slider, values
// while its handle moves, place and colours of texts, frames. Included from src/desktop.rs.
// Every test name contains `ui_window`; the viewport helpers live in ui_window_tests.rs.

mod ui_component_helpers {
    use super::ui_window_helpers::*;
    use super::*;

    pub(super) struct Shown {
        pub(super) app: Workspace,
        pub(super) ctx: egui::Context,
        pub(super) harness: ViewportHarness,
        pub(super) vp: egui::ViewportId,
    }

    /// Run a script that opens one app window and draw it.
    pub(super) fn open(script: &str) -> Shown {
        let ctx = egui::Context::default();
        let harness = install_ui_viewport_backend(&ctx);
        let mut app = Workspace::with_context(ctx.clone(), true);
        app.run(script.into());
        wait_idle(&mut app, &ctx);
        step_frame(&mut app, &ctx);
        step_frame(&mut app, &ctx);
        let key = app
            .ui_windows
            .snapshot()
            .windows
            .first()
            .unwrap_or_else(|| panic!("no window: {}", app.status))
            .fig_key;
        let vp = viewport_for(&app, key);
        Shown {
            app,
            ctx,
            harness,
            vp,
        }
    }

    impl Shown {
        pub(super) fn frame(&mut self, events: Vec<egui::Event>) {
            self.harness.inputs.borrow_mut().insert(
                self.vp,
                egui::RawInput {
                    viewport_id: self.vp,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(920., 680.),
                    )),
                    events,
                    ..Default::default()
                },
            );
            step_frame(&mut self.app, &self.ctx);
        }

        pub(super) fn press(&mut self, pos: egui::Pos2, pressed: bool) {
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }

        pub(super) fn drag_to(&mut self, pos: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
        }

        pub(super) fn idle(&mut self) {
            wait_idle(&mut self.app, &self.ctx);
            step_frame(&mut self.app, &self.ctx);
        }

        pub(super) fn texts(&self) -> Vec<(String, egui::Rect)> {
            viewport_texts(&self.harness, self.vp)
        }

        pub(super) fn text_rect(&self, text: &str) -> egui::Rect {
            self.texts()
                .into_iter()
                .find(|(t, _)| t == text)
                .unwrap_or_else(|| panic!("'{text}' is not drawn: {:?}", self.texts()))
                .1
        }

        fn shapes(&self) -> Vec<(egui::Rect, egui::Shape)> {
            fn flat(clip: egui::Rect, shape: &egui::Shape, out: &mut Vec<(egui::Rect, egui::Shape)>) {
                if let egui::Shape::Vec(shapes) = shape {
                    shapes.iter().for_each(|shape| flat(clip, shape, out));
                } else {
                    out.push((clip, shape.clone()));
                }
            }
            let mut out = Vec::new();
            let outputs = self.harness.outputs.borrow();
            for clipped in &outputs[&self.vp].shapes {
                flat(clipped.clip_rect, &clipped.shape, &mut out);
            }
            out
        }

        /// The drawn rectangles that are filled with `fill`, as far as they show.
        pub(super) fn filled(&self, fill: egui::Color32) -> Vec<egui::Rect> {
            let shapes = self.shapes().into_iter();
            shapes
                .filter_map(|(clip, shape)| match shape {
                    egui::Shape::Rect(r) if r.fill == fill => Some(r.rect.intersect(clip)),
                    _ => None,
                })
                .collect()
        }

        /// The frames whose line shows on all four sides.
        pub(super) fn whole_frames(&self) -> Vec<egui::Rect> {
            let shapes = self.shapes().into_iter();
            shapes
                .filter_map(|(clip, shape)| match shape {
                    egui::Shape::Rect(r)
                        if r.stroke.width > 0. && clip.contains_rect(r.rect.shrink(0.5)) =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .collect()
        }

        /// How many circles have a line that shows all around.
        pub(super) fn whole_circles(&self) -> usize {
            let shapes = self.shapes().into_iter();
            shapes
                .filter(|(clip, shape)| match shape {
                    egui::Shape::Circle(c) => {
                        c.stroke.width > 0. && clip.contains_rect(shape.visual_bounding_rect())
                    }
                    _ => false,
                })
                .count()
        }

        /// Whether nothing of a drawn text is cut off.
        pub(super) fn shows_whole(&self, text: &str) -> bool {
            self.shapes().into_iter().any(|(clip, shape)| match shape {
                egui::Shape::Text(t) => {
                    let rect = t.galley.rect.translate(t.pos.to_vec2());
                    t.galley.text() == text
                        && !t.galley.elided
                        && t.galley.rows.len() == 1
                        && clip.expand(0.5).contains_rect(rect)
                }
                _ => false,
            })
        }

        /// Size and colour of a drawn text.
        pub(super) fn text_look(&self, text: &str) -> (f32, egui::Color32) {
            self.shapes()
                .into_iter()
                .find_map(|(_, shape)| match shape {
                    egui::Shape::Text(t) if t.galley.text() == text => {
                        let format = &t.galley.job.sections[0].format;
                        let own = Some(format.color).filter(|c| *c != egui::Color32::PLACEHOLDER);
                        let ink = t.override_text_color.or(own).unwrap_or(t.fallback_color);
                        Some((format.font_id.size, ink))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("'{text}' is not drawn: {:?}", self.texts()))
        }

        pub(super) fn number(&self, name: &str) -> f64 {
            var_scalar(&self.app, name)
                .unwrap_or_else(|| panic!("no number {name}: {}", self.app.status))
        }
    }
}

/// The numbers of a scale from left to right and whether each leaves a gap to the next one.
#[cfg(test)]
fn ui_window_scale(shown: &ui_component_helpers::Shown, top: f32, bottom: f32) -> Vec<(f64, egui::Rect)> {
    let mut row: Vec<(f64, egui::Rect)> = shown
        .texts()
        .into_iter()
        .filter(|(_, r)| r.center().y > top && r.center().y < bottom)
        .filter_map(|(t, r)| Some((t.parse().ok()?, r)))
        .collect();
    row.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
    row
}

#[test]
fn ui_window_slider_fills_its_cell_and_its_numbers_stay_apart() {
    use ui_component_helpers::open;
    // Window 920 x 680. Column 1 is 110 px wide, the slider of row 2 has all three columns.
    let shown = open(
        "f = uifigure; g = uigridlayout(f, [3 3]); g.RowHeight = {60, 60, '1x'}; \
         g.ColumnWidth = {110, '1x', '1x'}; \
         a = uislider(g, 'Limits', [0 12000]); a.Layout.Row = 1; a.Layout.Column = 1; \
         b = uislider(g, 'Limits', [0 120], 'Value', 60); b.Layout.Row = 2; b.Layout.Column = [1 3]; \
         uilabel(g, 'Text', 'below').Layout.Row = 3;",
    );
    let narrow = ui_window_scale(&shown, 36., 90.);
    let wide = ui_window_scale(&shown, 110., 160.);
    let values: Vec<f64> = wide.iter().map(|(v, _)| *v).collect();
    assert_eq!(values, [0., 24., 48., 72., 96., 120.], "{:?}", shown.texts());
    let length = wide[5].1.center().x - wide[0].1.center().x;
    // 920 minus the margins of the window (8) and of the grid (10), the number box and the gap.
    assert!(
        (780. ..=860.).contains(&length),
        "the rail is as long as the cell, got {length}"
    );
    assert!(narrow.len() >= 2, "{:?}", shown.texts());
    assert!(narrow[0].1.left() >= 18. && narrow.last().unwrap().1.right() <= 18. + 112.);
    for scale in [&narrow, &wide] {
        for pair in scale.windows(2) {
            assert!(
                pair[1].1.left() - pair[0].1.right() >= 4.,
                "numbers run together: {scale:?}"
            );
        }
    }

    // Position is the line of the rail: 3 px high, and still the whole slider shows.
    let shown = open("f = uifigure; s = uislider(f, 'Position', [50 200 500 3], 'Limits', [0 10]);");
    let scale = ui_window_scale(&shown, 0., 680.);
    let zero = scale.iter().find(|(v, _)| *v == 0.).unwrap().1.center();
    let ten = scale.iter().find(|(v, _)| *v == 10.).unwrap().1.center();
    assert!((420. ..=500.).contains(&(ten.x - zero.x)), "{scale:?}");
}

#[test]
fn ui_window_slider_calls_changing_while_it_moves_and_changed_once() {
    use ui_component_helpers::open;
    let mut shown = open(
        "moves = 0; ends = 0; now = -1; kept = -1; last = -1; \
         f = uifigure; s = uislider(f, 'Position', [50 200 500 3], 'Limits', [0 100], 'Value', 10); \
         s.ValueChangingFcn = @(src, ev) evalin('base', sprintf( \
             'moves = moves + 1; now = %.17g; kept = %.17g;', ev.Value, src.Value)); \
         s.ValueChangedFcn = @(src, ev) evalin('base', sprintf( \
             'ends = ends + 1; last = %.17g; before = %.17g;', ev.Value, ev.PreviousValue));",
    );
    let scale = ui_window_scale(&shown, 0., 680.);
    let at = |v: f64| scale.iter().find(|(n, r)| *n == v && r.height() < 18.).unwrap().1.center();
    let (zero, hundred) = (at(0.), at(100.));
    let handle = |v: f32| {
        // The handle stands above the numbers.
        egui::pos2(zero.x + (hundred.x - zero.x) * v / 100., zero.y - 24.)
    };
    shown.press(handle(10.), true);
    shown.idle();
    assert_eq!(shown.number("ends"), 0.);
    for (i, v) in [30., 50., 80.].into_iter().enumerate() {
        shown.drag_to(handle(v));
        shown.idle();
        assert!(
            shown.number("moves") >= (i + 1) as f64,
            "ValueChangingFcn runs while the handle is at {v}"
        );
        assert!((shown.number("now") - f64::from(v)).abs() < 1.5);
        assert_eq!(shown.number("ends"), 0., "ValueChangedFcn waits for the end");
        assert_eq!(shown.number("kept"), 10., "Value keeps its old value meanwhile");
    }
    shown.press(handle(80.), false);
    shown.idle();
    shown.idle();
    assert_eq!(shown.number("ends"), 1.);
    assert_eq!(shown.number("last"), shown.number("now"));
    assert_eq!(shown.number("before"), 10.);

    // One click on the rail is one gesture as well.
    shown.press(handle(20.), true);
    shown.idle();
    shown.press(handle(20.), false);
    shown.idle();
    assert_eq!(shown.number("ends"), 2.);
    assert!((shown.number("last") - 20.).abs() < 1.5);
}

#[test]
fn ui_window_slider_with_a_slow_callback_that_draws_does_not_nest() {
    use ui_component_helpers::open;
    let mut shown = open(
        "depth = 0; deepest = 0; now = -1; last = -1; order = ''; \
         f = uifigure; s = uislider(f, 'Position', [50 200 500 3], 'Limits', [0 100]); \
         s.ValueChangingFcn = @(src, ev) evalin('base', sprintf([ \
             'depth = depth + 1; deepest = max(deepest, depth); drawnow; pause(0.03); drawnow; ' \
             'depth = depth - 1; now = %.17g; order(end+1) = ''m'';'], ev.Value)); \
         s.ValueChangedFcn = @(src, ev) evalin('base', sprintf( \
             'last = %.17g; order(end+1) = ''e'';', ev.Value));",
    );
    let scale = ui_window_scale(&shown, 0., 680.);
    let zero = scale.iter().find(|(v, _)| *v == 0.).unwrap().1.center();
    let y = zero.y - 24.;
    shown.press(egui::pos2(zero.x, y), true);
    for i in 1..=60 {
        shown.drag_to(egui::pos2(zero.x + 5. * i as f32, y));
        std::thread::sleep(Duration::from_millis(4));
    }
    shown.press(egui::pos2(zero.x + 300., y), false);
    shown.idle();
    shown.idle();
    let order = ui_window_helpers::var_text(&shown.app, "order").unwrap();
    assert_eq!(shown.number("deepest"), 1., "{order}");
    assert!(order.ends_with("me"), "the end comes last: {order}");
    assert_eq!(order.matches('e').count(), 1, "{order}");
    assert!(shown.number("last") > 50.);
    assert_eq!(shown.number("now"), shown.number("last"));
}

#[test]
fn ui_window_edit_field_calls_changing_for_every_key() {
    use ui_component_helpers::open;
    let mut shown = open(
        "seen = ''; ends = 0; f = uifigure; e = uieditfield(f, 'Value', 'start'); \
         e.ValueChangingFcn = @(src, ev) evalin('base', sprintf('seen = [seen ''%s'' '','']; ', ev.Value)); \
         e.ValueChangedFcn = @(src, ev) evalin('base', 'ends = ends + 1;');",
    );
    let pos = shown.text_rect("start").center();
    shown.press(pos, true);
    shown.press(pos, false);
    shown.frame(vec![egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]);
    for key in ["a", "b", "c"] {
        shown.frame(vec![egui::Event::Text(key.into())]);
        shown.idle();
    }
    assert_eq!(shown.number("ends"), 0.);
    shown.frame(vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    shown.idle();
    assert_eq!(
        ui_window_helpers::var_text(&shown.app, "seen").as_deref(),
        Some("a,ab,abc,")
    );
    assert_eq!(shown.number("ends"), 1.);
}

/// Fault 325: the text of a label stood at the top of its cell.
#[test]
fn ui_window_label_text_stands_in_the_middle_of_its_cell() {
    use ui_component_helpers::open;
    // Rows of 120 px from y = 10 on, with gaps of 10, in a window with a margin of 8.
    let shown = open(
        "f = uifigure; g = uigridlayout(f, [3 2]); g.RowHeight = {120, 120, 120}; \
         a = uilabel(g, 'Text', 'middle'); a.Layout.Row = 1; a.Layout.Column = 1; \
         b = uibutton(g, 'Text', 'press'); b.Layout.Row = 1; b.Layout.Column = 2; \
         c = uilabel(g, 'Text', 'top', 'VerticalAlignment', 'top'); c.Layout.Row = 2; \
         d = uilabel(g, 'Text', 'bottom', 'VerticalAlignment', 'bottom'); d.Layout.Row = 3;",
    );
    let y = |text: &str| shown.text_rect(text).center().y;
    // The cell of row 1 is in the middle of its 120 px, whatever the margin.
    let row = y("top") - 130. + 120. / 2.;
    assert!((y("middle") - row).abs() < 14., "{} {row}", y("middle"));
    assert!((y("middle") - y("press")).abs() < 2., "{} {}", y("middle"), y("press"));
    assert!((130. ..=250.).contains(&(y("bottom") - y("top"))), "{:?}", shown.texts());
    assert!(y("bottom") - y("top") > 225., "{:?}", shown.texts());
}

/// Fault 326: the frames of tab groups and panels were open to the right and below.
#[test]
fn ui_window_panels_and_tab_groups_have_whole_frames() {
    use ui_component_helpers::open;
    let shown = open(
        "f = uifigure; g = uigridlayout(f, [1 3]); \
         p = uipanel(g, 'Title', 'Panel'); uibutton(p, 'Position', [5 5 2000 2000]); \
         t = uitabgroup(g); uitab(t, 'Title', 'First'); \
         b = uibuttongroup(g, 'Title', 'Group'); uiradiobutton(b, 'Text', 'one');",
    );
    let frames = shown.whole_frames();
    for title in ["Panel", "First", "Group"] {
        let text = shown.text_rect(title);
        let frame = frames
            .iter()
            .find(|frame| frame.contains_rect(text) && frame.height() > 500.)
            .unwrap_or_else(|| panic!("no whole frame around {title}: {frames:?}"));
        assert!(frame.width() > 250., "{title}: {frame:?}");
    }
}

/// The neighbours of fault 326: controls that are 22 px high, as they are when a
/// program sets no size, were drawn 28 px high and lost their lower edge.
#[test]
fn ui_window_controls_of_the_default_size_are_drawn_whole() {
    use ui_component_helpers::open;
    let shown = open(
        "f = uifigure; \
         uibutton(f, 'Text', 'push', 'Position', [20 600 100 22]); \
         uibutton(f, 'state', 'Text', 'state', 'Position', [20 560 100 22]); \
         uieditfield(f, 'Value', 'words', 'Position', [20 520 100 22]); \
         uieditfield(f, 'numeric', 'Value', 41, 'Position', [20 480 100 22]); \
         uispinner(f, 'Value', 42, 'Position', [20 440 100 22]); \
         uidropdown(f, 'Items', {'choice'}, 'Position', [20 400 100 22]); \
         uicheckbox(f, 'Text', 'tick', 'Position', [20 360 100 22]); \
         uiswitch(f, 'Items', {'Metric', 'Imperial'}, 'Position', [200 320 45 20]); \
         uiswitch(f, 'Items', {'No', 'Yes'}, 'Position', [2 280 45 20]); \
         b = uibuttongroup(f, 'Position', [20 100 200 120]); \
         uiradiobutton(b, 'Text', 'slow', 'Position', [8 40 100 22]); \
         uiradiobutton(b, 'Text', 'fast', 'Position', [8 10 100 22]); \
         g = uigridlayout(uipanel(f, 'Position', [400 100 300 300]), [4 1]); \
         uibutton(g, 'Text', 'cell'); uispinner(g, 'Value', 43); \
         uieditfield(g, 'Value', 'more'); uibutton(g, 'state', 'Text', 'down');",
    );
    let frames = shown.whole_frames();
    // The smallest frame around a text is the one of its control.
    let frame = |text: &str| {
        let center = shown.text_rect(text).center();
        let around = frames.iter().filter(|frame| frame.contains(center));
        *around
            .min_by(|a, b| a.area().total_cmp(&b.area()))
            .unwrap_or_else(|| panic!("no whole frame around {text}: {frames:?}"))
    };
    let cell = frame("cell").width();
    assert!((250. ..=280.).contains(&cell), "{cell}");
    // The two buttons of a spinner are 28 px wide, with gaps of 4.
    let buttons = 2. * (28. + 4.);
    for (text, wide, high) in [
        ("push", 100., 22.),
        ("state", 100., 22.),
        ("words", 100., 22.),
        ("41", 100., 22.),
        ("42", 100. - buttons, 22.),
        ("-", 28., 22.),
        ("+", 28., 22.),
        ("choice", 100., 22.),
        ("cell", cell, tokens::CONTROL),
        ("43", cell - buttons, tokens::CONTROL),
        ("more", cell, tokens::CONTROL),
        ("down", cell, tokens::CONTROL),
    ] {
        let (frame, text_rect) = (frame(text), shown.text_rect(text));
        assert!((frame.height() - high).abs() <= 1., "{text}: {frame:?}");
        assert!((frame.width() - wide).abs() <= 2., "{text}: {frame:?}");
        let off = frame.center().y - text_rect.center().y;
        assert!(off.abs() <= 1.5, "{text}: {frame:?} {text_rect:?}");
    }
    for text in [
        "push", "state", "words", "41", "42", "choice", "tick", "Metric", "Imperial", "No", "Yes",
        "43", "more", "down", "slow", "fast",
    ] {
        assert!(shown.shows_whole(text), "{text}: {:?}", shown.texts());
    }
    assert_eq!(shown.whole_circles(), 2);
    // The switch stands at its Position, between its two texts.
    let (left, right) = (shown.text_rect("Metric"), shown.text_rect("Imperial"));
    let gap = right.left() - left.right();
    assert!((36. ..=48.).contains(&gap), "{left:?} {right:?}");
}

/// Fault 328: sizes and colours that a program sets were kept but not drawn.
#[test]
fn ui_window_font_size_and_colours_are_drawn() {
    use ui_component_helpers::open;
    let red = egui::Color32::from_rgb(255, 0, 0);
    let blue = egui::Color32::from_rgb(0, 0, 255);
    let shown = open(
        "f = uifigure('Color', [0 1 0]); g = uigridlayout(f, [3 2]); \
         a = uibutton(g, 'Text', 'plain'); \
         b = uibutton(g, 'Text', 'large', 'FontSize', 20, 'BackgroundColor', [1 0 0]); \
         c = uilabel(g, 'Text', 'words', 'FontSize', 30, 'BackgroundColor', [0 0 1]); \
         d = uieditfield(g, 'Value', 'typed', 'FontSize', 24, 'BackgroundColor', 'red'); \
         e = uipanel(g, 'Title', 'box', 'BackgroundColor', [0 0 1]);",
    );
    let plain = shown.text_look("plain");
    assert_eq!(plain.0, tokens::BODY);
    for (text, size, fill) in [
        ("large", 20., red),
        ("words", 30., blue),
        ("typed", 24., red),
        ("box", tokens::BODY, blue),
    ] {
        assert_eq!(shown.text_look(text).0, size, "{text}");
        let around = shown.text_rect(text);
        assert!(
            shown.filled(fill).iter().any(|r| r.contains(around.center())),
            "{text}: {:?}",
            shown.filled(fill)
        );
    }
    // White shows on blue, black does not.
    let [r, g, b, _] = shown.text_look("words").1.to_array();
    assert!(r > 200 && g > 200 && b > 200, "{:?}", shown.text_look("words"));
    let green = egui::Color32::from_rgb(0, 255, 0);
    assert!(shown.filled(green).iter().any(|r| r.width() >= 900.));

    // A classic control draws its ForegroundColor.
    let shown = open(
        "f = figure; u = uicontrol(f, 'Style', 'text', 'String', 'classic', \
         'Position', [20 20 200 40], 'ForegroundColor', [1 0 0]);",
    );
    assert_eq!(shown.text_look("classic").1, red);
}
