//! CPU interaction tests inspect shapes and commands without a GPU backend.
use eframe::egui;

pub(crate) fn run(
    ctx: &egui::Context,
    input: egui::RawInput,
    draw: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut output = run_with_uploads(ctx, input, draw);
    // A native eframe renderer consumes these uploads. Headless tests have no
    // GPU and intentionally discard them, while retaining shapes and commands.
    output.textures_delta.clear();
    output
}

/// `run` for a test that looks at the pictures sent to the screen.
pub(crate) fn run_with_uploads(
    ctx: &egui::Context,
    mut input: egui::RawInput,
    draw: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    super::input::sanitize(&mut input);
    ctx.run_ui(input, draw)
}

/// The events of four frames: the button goes down at `from`, the next thing
/// the program hears of is the pointer at `to`, and there the button goes up.
pub(crate) fn quick_pull(from: egui::Pos2, to: egui::Pos2) -> [Vec<egui::Event>; 4] {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    [
        vec![egui::Event::PointerMoved(from)],
        vec![button(from, true)],
        vec![egui::Event::PointerMoved(to)],
        vec![button(to, false)],
    ]
}

/// The texts of a frame with the parts of them that can be seen.
pub(crate) fn texts(output: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
    fn collect(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => {
                let rect = text.galley.rect.translate(text.pos.to_vec2());
                let rect = rect.intersect(clip);
                if rect.is_positive() {
                    out.push((text.galley.text().to_owned(), rect));
                }
            }
            egui::Shape::Vec(shapes) => {
                shapes.iter().for_each(|shape| collect(shape, clip, out));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for shape in &output.shapes {
        collect(&shape.shape, shape.clip_rect, &mut out);
    }
    out
}

/// How many straight lines longer than 100 points cross each other at `at`:
/// two for the cross that a plot draws through the mouse pointer.
pub(crate) fn lines_through(output: &egui::FullOutput, at: egui::Pos2) -> usize {
    let through = |shape: &&egui::epaint::ClippedShape| {
        let egui::Shape::LineSegment { points: [a, b], .. } = &shape.shape else {
            return false;
        };
        let rect = egui::Rect::from_two_pos(*a, *b).intersect(shape.clip_rect);
        rect.width().max(rect.height()) > 100. && rect.expand(1.).contains(at)
    };
    output.shapes.iter().filter(through).count()
}

/// The places of a texture on the screen.
pub(crate) fn picture_rects(output: &egui::FullOutput, id: egui::TextureId) -> Vec<egui::Rect> {
    let place = |shape: &egui::epaint::ClippedShape| match &shape.shape {
        egui::Shape::Mesh(mesh) if mesh.texture_id == id => {
            Some(mesh.calc_bounds().intersect(shape.clip_rect))
        }
        egui::Shape::Rect(rect) if rect.fill_texture_id() == id => {
            Some(rect.rect.intersect(shape.clip_rect))
        }
        _ => None,
    };
    output.shapes.iter().filter_map(place).collect()
}
