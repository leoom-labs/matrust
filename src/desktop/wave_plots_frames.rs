// What the tests of the wavelet apps read from their frames.
mod wave_plots_frames {
    use super::*;

    pub fn frame(
        ctx: &egui::Context,
        size: [f32; 2],
        events: Vec<egui::Event>,
        draw: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
            events,
            ..Default::default()
        };
        crate::headless::run(ctx, input, draw)
    }
    pub fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }
    /// The plot of a `Stack` as it was drawn last.
    pub fn plot(ctx: &egui::Context, id: impl egui::AsId) -> egui_plot::PlotTransform {
        let memory = egui_plot::PlotMemory::load(ctx, egui::Id::new(id));
        memory.expect("this plot was drawn").transform()
    }
    /// The numbers left of a plot's frame; no text touches them.
    pub fn numbers(output: &egui::FullOutput, frame: egui::Rect) -> Vec<f64> {
        let texts = clear_panes_texts(output);
        for a in texts.iter().filter(|t| t.text.parse::<f64>().is_ok()) {
            for b in texts.iter().filter(|t| t.text != a.text && !t.marker) {
                let apart = !a.glyphs.shrink(0.5).intersects(b.glyphs);
                assert!(apart, "{} over {}", a.text, b.text);
            }
        }
        texts
            .into_iter()
            .filter(|t| t.rect.right() <= frame.left() && t.rect.left() > frame.left() - 80.)
            .filter(|t| frame.y_range().contains(t.rect.center().y))
            .filter_map(|t| t.text.parse().ok())
            .collect()
    }
    /// Both plots begin and end at the same x and show the same time there.
    pub fn assert_over_each_other(a: &egui_plot::PlotTransform, b: &egui_plot::PlotTransform) {
        let ends = |p: &egui_plot::PlotTransform| {
            let frame = p.frame().x_range();
            let bounds = p.bounds();
            [
                f64::from(frame.min),
                f64::from(frame.max),
                bounds.min()[0],
                bounds.max()[0],
            ]
        };
        let (a, b) = (ends(a), ends(b));
        let near = a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-3);
        assert!(near, "{a:?} and {b:?}");
    }
    /// The caption begins at the frame, beside the numbers of the axis.
    pub fn assert_caption(output: &egui::FullOutput, start: &str, frame: egui::Rect) {
        let texts = clear_panes_texts(output);
        let caption = texts.iter().find(|t| t.text.starts_with(start) && !t.marker);
        let caption = caption.unwrap_or_else(|| panic!("{start}")).rect;
        assert!(caption.left() >= frame.left() - 0.5, "{caption:?}");
        assert!(caption.bottom() <= frame.top(), "{caption:?}");
    }
    /// The names of the curves stand in a line above the plot, in this order.
    pub fn assert_names_above(output: &egui::FullOutput, names: [&str; 2], frame: egui::Rect) {
        let texts = clear_panes_texts(output);
        let place = |name: &str| {
            let text = texts.iter().find(|t| t.text == name && !t.marker);
            text.unwrap_or_else(|| panic!("{name}")).rect
        };
        let [first, second] = names.map(place);
        assert!(first.right() < second.left());
        assert!(first.bottom() <= frame.top() && second.bottom() <= frame.top());
    }
    /// The corners of every drawn line.
    pub fn corners(output: &egui::FullOutput) -> Vec<egui::Pos2> {
        fn walk(shape: &egui::Shape, out: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::Path(path) => out.extend(&path.points),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        output.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out
    }
    /// The names of all variables.
    pub fn variables(engine: &matrust::Engine) -> Vec<String> {
        let mut ws = apps::Snapshot::default();
        ws.sync(&engine.workspace());
        ws.variables().map(|(name, _)| name.to_owned()).collect()
    }
}
