use super::*;

const COUNT: usize = 40;

/// One drop-down list of 40 entries, opened with a click.
struct Bench {
    ctx: egui::Context,
    chosen: usize,
    button: egui::Rect,
}
impl Bench {
    fn new(theme: egui::Theme, chosen: usize) -> Self {
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        ctx.set_theme(theme);
        let mut bench = Self {
            ctx,
            chosen,
            button: egui::Rect::NOTHING,
        };
        bench.frame(vec![]);
        bench
    }
    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400., 500.),
            )),
            events,
            ..Default::default()
        };
        let Self {
            ctx,
            chosen,
            button,
        } = self;
        crate::headless::run(ctx, input, |root| {
            egui::CentralPanel::default().show(root, |ui| {
                *button = ComboBox::from_id_salt("bench")
                    .selected_text(format!("entry {chosen}"))
                    .show_ui(ui, |ui| {
                        for k in 0..COUNT {
                            ui.selectable_value(chosen, k, format!("entry {k}"));
                        }
                    })
                    .response
                    .rect;
            });
        })
    }
    fn click(&mut self, pos: egui::Pos2) {
        self.frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
    }
    fn open(&mut self) -> egui::FullOutput {
        self.click(self.button.center());
        self.frame(vec![]);
        self.frame(vec![])
    }
}
/// Rectangles filled with `color`, cut at what clips them.
fn filled(output: &egui::FullOutput, color: egui::Color32) -> Vec<egui::Rect> {
    let rects = output.shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Rect(r) if r.fill == color => Some(r.rect.intersect(s.clip_rect)),
        _ => None,
    });
    rects.filter(|r| r.is_positive()).collect()
}

/// Fault 191: the list opened where it was scrolled last, and its scroll bar
/// was a strip in the colour of the list.
#[test]
fn an_open_list_shows_the_chosen_entry_and_a_scroll_bar_handle() {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let p = crate::tokens::palette_for(theme == egui::Theme::Dark);
        for chosen in [0, 17, COUNT - 1] {
            let mut bench = Bench::new(theme, chosen);
            let output = bench.open();
            let marked = filled(&output, bench.ctx.global_style().visuals.selection.bg_fill);
            assert_eq!(marked.len(), 1, "{theme:?} entry {chosen}: {marked:?}");
            assert!(marked[0].height() > 12., "cut off: {marked:?}");
            let handle: Vec<_> = filled(&output, crate::theme::scrollbar_handle(p))
                .into_iter()
                .filter(|r| (r.width() - 6.).abs() < 0.1)
                .collect();
            assert_eq!(handle.len(), 1, "{theme:?}: {handle:?}");
            assert!(
                handle[0].height() > 12. && handle[0].height() < 200.,
                "{handle:?}"
            );
        }
    }
}

/// Choosing another entry and opening the list again shows that one.
#[test]
fn the_list_follows_a_new_choice_but_not_the_wheel() {
    let mut bench = Bench::new(egui::Theme::Light, 0);
    bench.open();
    bench.click(bench.button.center());
    bench.chosen = 30;
    let output = bench.open();
    let ink = bench.ctx.global_style().visuals.selection.bg_fill;
    let before = filled(&output, ink);
    assert_eq!(before.len(), 1, "{before:?}");
    // While it is open the list stays where the wheel puts it.
    let at = before[0].center();
    for _ in 0..10 {
        bench.frame(vec![
            egui::Event::PointerMoved(at),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0., 20.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
    let output = bench.frame(vec![]);
    assert_eq!(filled(&output, ink), [], "scrolled to the top");
}

/// Every list of the program is this one: a file that builds a list takes egui
/// from `crate::egui`, by its own import or from the module above it.
#[test]
fn every_list_is_the_shared_one() {
    fn visit(dir: &std::path::Path, files: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, files);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.push(path);
            }
        }
    }
    let shared = |path: &std::path::Path| {
        let text = std::fs::read_to_string(path).unwrap();
        let own = text.contains("use crate::egui") || text.contains("use self::egui");
        let other = text
            .lines()
            .any(|l| l == "use eframe::egui;" || l.starts_with("use eframe::egui::{self"));
        (own, other)
    };
    let mut files = Vec::new();
    let desktop = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/desktop");
    visit(&desktop, &mut files);
    let mut lists = 0;
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy();
        if name.starts_with("combo_box") || name.ends_with("_tests.rs") {
            continue;
        }
        if !std::fs::read_to_string(&path)
            .unwrap()
            .contains("ComboBox::from")
        {
            continue;
        }
        lists += 1;
        let (own, other) = shared(&path);
        let above = path.parent().unwrap().with_extension("rs");
        assert!(
            !other && (own || shared(&above).0),
            "{} builds its lists with eframe::egui instead of crate::egui",
            path.display()
        );
    }
    assert!(lists > 40, "{lists}");
}
