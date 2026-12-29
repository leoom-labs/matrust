//! Faults seen in real use: numbers of the axes, room
//! above the plot box, seams in filled areas, names of a turned surface.
use super::title_artwork_tests::{paint, visit_shapes};
use super::*;
use crate::figure_geometry::{Geometry, Ordinary};
use crate::{sample_inspector, worker};
use std::sync::atomic::AtomicBool;

fn prepared(source: &str) -> (Figure, Ordinary) {
    let mut engine = matrust::Engine::default();
    engine.execute(source).unwrap();
    let figure = engine.figure.unwrap();
    let Geometry::Ordinary(geometry) =
        Geometry::prepare(1, &figure, &AtomicBool::new(false)).unwrap()
    else {
        panic!("one ordinary axes")
    };
    (figure, geometry)
}

/// The fourth frame: sizes that egui measures first have settled by then.
fn settled(source: &str, size: egui::Vec2) -> (egui::FullOutput, egui::Rect) {
    let (figure, geometry) = prepared(source);
    let ctx = egui::Context::default();
    for _ in 0..3 {
        paint(&ctx, &figure, &geometry, false, size, vec![]);
    }
    paint(&ctx, &figure, &geometry, false, size, vec![])
}

struct Label {
    text: String,
    rect: egui::Rect,
    clip: egui::Rect,
    alpha: u8,
}
fn labels(output: &egui::FullOutput) -> Vec<Label> {
    let mut found = Vec::new();
    for shape in &output.shapes {
        visit_shapes(&shape.shape, shape.clip_rect, &mut |shape, clip| {
            if let egui::Shape::Text(text) = shape {
                let color = text
                    .override_text_color
                    .or_else(|| {
                        let section = text.galley.job.sections.first()?;
                        (section.format.color != Color32::PLACEHOLDER)
                            .then_some(section.format.color)
                    })
                    .unwrap_or(text.fallback_color);
                found.push(Label {
                    text: text.galley.text().to_owned(),
                    rect: text.visual_bounding_rect(),
                    clip,
                    alpha: color.a(),
                });
            }
        });
    }
    found
}

/// Faults 24, 33, 61: the last number was missing and others were pale.
#[test]
fn every_axis_number_is_shown_at_full_strength_up_to_the_last_one() {
    let source = "plot([0 5 10],[24 25 26]);axis([0 10 24 26]);xlabel('Time');ylabel('Volt');";
    for size in [
        egui::vec2(420., 300.),
        egui::vec2(640., 420.),
        egui::vec2(1200., 800.),
    ] {
        let (output, _) = settled(source, size);
        let labels = labels(&output);
        for wanted in ["0", "10", "24", "25", "26"] {
            assert!(
                labels.iter().any(|l| l.text == wanted),
                "{wanted} is missing at {size:?}: {:?}",
                labels.iter().map(|l| &l.text).collect::<Vec<_>>()
            );
        }
        for label in labels.iter().filter(|l| l.text.parse::<f64>().is_ok()) {
            assert_eq!(label.alpha, 255, "{} is pale at {size:?}", label.text);
        }
    }
}

/// Fault 90: without a title the highest number was cut in half.
#[test]
fn the_highest_number_has_room_without_a_title() {
    let (output, canvas) = settled("plot([0 1],[0 1]);axis([0 1 0 1]);", egui::vec2(520., 360.));
    let labels = labels(&output);
    let top = labels
        .iter()
        .filter(|l| l.text == "1")
        .min_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
        .unwrap();
    assert!(
        canvas.contains_rect(top.rect),
        "{:?} in {canvas:?}",
        top.rect
    );
    assert!(
        top.clip.contains_rect(top.rect),
        "{:?} in {:?}",
        top.rect,
        top.clip
    );
}

/// Faults 29 and 103: pale seams between the faces of an area and spikes on
/// the narrow faces of a filled contour.
#[test]
fn faces_that_share_edges_are_painted_without_soft_outlines() {
    let (output, _) = settled("area([1 3 2 4 3]);axis([1 5 0 5]);", egui::vec2(520., 360.));
    let (mut meshes, mut soft) = (0, 0);
    for shape in &output.shapes {
        visit_shapes(&shape.shape, shape.clip_rect, &mut |shape, _| match shape {
            egui::Shape::Mesh(mesh) if mesh.indices.len() >= 3 => meshes += 1,
            egui::Shape::Path(path)
                if path.closed
                    && path.fill != Color32::TRANSPARENT
                    && path.stroke.is_empty()
                    && path.points.len() < 8 =>
            {
                soft += 1
            }
            _ => {}
        });
    }
    assert!(meshes >= 4, "{meshes} plain faces");
    assert_eq!(soft, 0, "faces with a soft outline");
}

/// Fault 28: the axis names left the window when a surface was turned.
#[test]
fn names_of_a_turned_surface_stay_inside_the_window() {
    for view in ["view(3)", "view(80,10)", "view(-170,60)", "view(20,5)"] {
        let source = format!(
            "[x,y]=meshgrid(1:8);surf(x,y,x+y);xlabel('Position across the plate');\
             ylabel('Position along the plate');zlabel('Temperature');{view};"
        );
        for size in [egui::vec2(420., 320.), egui::vec2(700., 460.)] {
            let (output, _) = settled(&source, size);
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let labels = labels(&output);
            for name in [
                "Position across the plate",
                "Position along the plate",
                "Temperature",
            ] {
                let label = labels
                    .iter()
                    .find(|l| l.text == name)
                    .unwrap_or_else(|| panic!("{name} is missing: {view} {size:?}"));
                assert!(
                    window.intersect(label.clip).contains_rect(label.rect),
                    "{name} leaves the window: {view} {size:?} {:?} in {:?}",
                    label.rect,
                    label.clip
                );
            }
        }
    }
}

/// Fault 27: "Y" stood above the digits of X.
#[test]
fn the_headings_of_the_data_readout_stand_above_their_values() {
    let text = sample_inspector::columns("Series\tSample\tX\tY\n1\t118\t58.500000000001\t-3\n");
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    for (heading, value) in [
        ("Series", "1"),
        ("Sample", "118"),
        ("X", "58.5"),
        ("Y", "-3"),
    ] {
        assert_eq!(lines[0].find(heading), lines[1].find(value), "{text}");
    }
}

/// Fault 26: turning a surface filled the Command Window.
#[test]
fn a_new_view_is_not_reported_as_an_edit() {
    let mut engine = matrust::Engine::default();
    engine.execute("surf(peaks(8));").unwrap();
    let edit = |engine: &matrust::Engine| {
        let original = engine.figure.clone().unwrap();
        let mut updated = original.clone();
        updated.axes.view = matrust::plot::view3d::drag_view(original.axes.view, [20., 5.]);
        Box::new(worker::FigureEdit {
            view_before: None,
            id: 1,
            original,
            updated,
        })
    };
    let view = worker::Job::ViewFigure(edit(&engine));
    assert!(
        worker::perform(&mut engine, view)
            .unwrap()
            .output
            .is_empty()
    );
    let change = worker::Job::EditFigure(edit(&engine));
    let output = worker::perform(&mut engine, change).unwrap().output;
    assert_eq!(output, ["Updated properties of figure 1"]);
}

/// Fault 227: half of a marker on the frame was missing.
#[test]
fn points_on_the_frame_are_drawn_in_full() {
    let markers = |source: &str| {
        let (output, _) = settled(source, egui::vec2(640., 420.));
        let mut found = Vec::new();
        for shape in &output.shapes {
            visit_shapes(&shape.shape, shape.clip_rect, &mut |shape, clip| {
                if let egui::Shape::Circle(circle) = shape {
                    found.push(clip.contains_rect(circle.visual_bounding_rect()));
                }
            });
        }
        found
    };
    let line = "plot(0:5:10,[0 5 10],'o','MarkerFaceColor','r');title('t');";
    // Both ends of both axes hold a point.
    let whole = markers(line);
    assert!(whole.len() >= 3 && whole.iter().all(|w| *w), "{whole:?}");
    let whole = markers("scatter(0:5:10,[0 5 10],100,'filled')");
    assert!(whole.len() >= 3 && whole.iter().all(|w| *w), "{whole:?}");
    // Limits that leave a point out still cut at the frame.
    let cut = markers(&format!("{line}axis([0 5 0 5])"));
    assert!(cut.iter().any(|w| !w), "{cut:?}");
}

/// The first date of an axis stood half under the lowest number of the y axis and
/// half outside the window.
#[test]
fn the_dates_at_the_ends_of_an_axis_stay_whole_and_clear_of_the_y_numbers() {
    let source = "plot(datetime(2026,3,1:8),[1 3 2 5 4 6 5 7])";
    let (output, _) = settled(source, egui::vec2(640., 420.));
    let mut texts = Vec::new();
    for shape in &output.shapes {
        visit_shapes(&shape.shape, shape.clip_rect, &mut |shape, clip| {
            if let egui::Shape::Text(text) = shape {
                let ink = shape.visual_bounding_rect();
                texts.push((text.galley.text().to_owned(), ink, clip.contains_rect(ink)));
            }
        });
    }
    let dates: Vec<_> = texts.iter().filter(|t| t.0.starts_with("Mar ")).collect();
    assert!(dates.len() >= 4, "{texts:?}");
    let numbers: Vec<_> = texts
        .iter()
        .filter(|t| t.0.parse::<f64>().is_ok_and(|v| v < 10.))
        .collect();
    assert!(!numbers.is_empty());
    for (text, ink, whole) in &dates {
        assert!(whole, "{text} is cut at {ink:?}");
        assert!(
            numbers.iter().all(|n| !n.1.intersects(*ink)),
            "{text}: {ink:?}"
        );
    }
}
