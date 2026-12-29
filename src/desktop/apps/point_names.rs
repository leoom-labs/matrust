//! The names beside the marked points of a chart. Points that lie close
//! together, like the settling times of two similar systems, keep names that
//! can be read: none lies over another one, over a marked point or outside the
//! frame, and a curve is only covered where no other place is left.
use eframe::egui;

/// A marked point on the screen and its name.
pub(crate) struct PointName {
    pub at: egui::Pos2,
    pub text: String,
}

/// From the middle of a point to its name.
const GAP: f32 = 8.;
/// How far a name moves up or down to the next place it could take.
const STEP: f32 = 4.;
/// A name further away than this gets a line to its point.
const NEAR: f32 = 12.;
/// Names keep this distance from each other and from the points.
const AIR: f32 = 2.;
/// A curve is only covered when no free place is closer than this.
const FAR: f32 = 160.;

/// The place of every name of `sizes` around its point, `None` where the frame
/// has no room for it.
fn places(
    frame: egui::Rect,
    points: &[egui::Pos2],
    sizes: &[egui::Vec2],
    curves: &[Vec<egui::Pos2>],
) -> Vec<Option<egui::Rect>> {
    let area = frame.shrink(AIR);
    let dots: Vec<_> = points
        .iter()
        .map(|p| egui::Rect::from_center_size(*p, egui::Vec2::splat(GAP)))
        .collect();
    let mut taken: Vec<egui::Rect> = Vec::new();
    points
        .iter()
        .zip(sizes)
        .map(|(point, size)| {
            let mut covering = None;
            let steps = (area.height() / STEP).max(0.) as usize;
            let found = (0..=steps)
                .flat_map(|step| {
                    let away = STEP * step as f32;
                    [(1., -1.), (-1., -1.), (1., 1.), (-1., 1.)]
                        .map(|(side, up): (f32, f32)| (away, side, up))
                })
                .find_map(|(away, side, up)| {
                    let near = *point + egui::vec2(side * GAP, up * (AIR + away));
                    let far = near + egui::vec2(side * size.x, up * size.y);
                    let place = egui::Rect::from_two_pos(near, far);
                    // A long name in a narrow chart goes on above or below
                    // its point.
                    let inwards = (area.left() - place.left()).max(0.)
                        + (area.right() - place.right()).min(0.);
                    let place = place.translate(egui::vec2(inwards, 0.));
                    let free = area.contains_rect(place)
                        && !dots
                            .iter()
                            .chain(&taken)
                            .any(|other| other.expand(AIR).intersects(place));
                    if !free {
                        return None;
                    }
                    let covers = curves
                        .iter()
                        .flat_map(|curve| curve.windows(2))
                        .any(|pair| super::segment_enters(pair[0], pair[1], place));
                    if !covers {
                        return Some(place);
                    }
                    covering = covering.or(Some(place));
                    // Beside its point and over a curve, before far away.
                    if away >= FAR { covering } else { None }
                });
            let place = found.or(covering);
            taken.extend(place);
            place
        })
        .collect()
}

/// Draws the names of the marked points over the finished plot.
pub(crate) fn draw(
    ui: &egui::Ui,
    transform: &egui_plot::PlotTransform,
    names: &[PointName],
    curves: &[Vec<egui::Pos2>],
) {
    if names.is_empty() {
        return;
    }
    let p = crate::tokens::palette(ui.ctx());
    let frame = *transform.frame();
    let painter = ui.painter().with_clip_rect(frame);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let texts: Vec<_> = names
        .iter()
        .map(|n| {
            let width = (frame.width() - 2. * AIR).max(0.);
            painter.layout(n.text.clone(), font.clone(), p.text, width)
        })
        .collect();
    let points: Vec<_> = names.iter().map(|n| n.at).collect();
    let sizes: Vec<_> = texts.iter().map(|t| t.size()).collect();
    let places = places(frame, &points, &sizes, curves);
    // First the lines, so that none runs through a name.
    for (point, place) in points.iter().zip(&places) {
        let Some(place) = place else { continue };
        let end = place.clamp(*point);
        if end.distance(*point) > NEAR {
            painter.line_segment([*point, end], egui::Stroke::new(1., p.text_muted));
        }
    }
    for (text, place) in texts.into_iter().zip(places) {
        let Some(place) = place else { continue };
        painter.rect_filled(place, 2., p.surface.gamma_multiply(0.85));
        painter.galley(place.min, text, p.text);
    }
}

/// `points` of a plot on the screen, without the steps too short to see.
pub(crate) fn on_screen(
    transform: &egui_plot::PlotTransform,
    points: &[[f64; 2]],
) -> Vec<egui::Pos2> {
    let mut out: Vec<egui::Pos2> = Vec::new();
    for [x, y] in points {
        let at = transform.position_from_point(&egui_plot::PlotPoint::new(*x, *y));
        if out.last().is_none_or(|last| last.distance(at) >= 1.) {
            out.push(at);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: egui::Rect = egui::Rect {
        min: egui::pos2(100., 100.),
        max: egui::pos2(500., 300.),
    };
    const SIZE: egui::Vec2 = egui::vec2(120., 16.);

    /// No name lies over another one, over a point or outside the frame.
    fn readable(points: &[egui::Pos2], curves: &[Vec<egui::Pos2>]) -> Vec<egui::Rect> {
        let places = places(FRAME, points, &vec![SIZE; points.len()], curves);
        let places: Vec<_> = places.into_iter().map(Option::unwrap).collect();
        for (k, place) in places.iter().enumerate() {
            assert!(FRAME.contains_rect(*place), "{k}: {place:?}");
            assert_eq!(place.size(), SIZE);
            for other in &places[..k] {
                assert!(!place.intersects(*other), "{place:?} over {other:?}");
            }
            for point in points {
                assert!(!place.contains(*point), "{place:?} over {point:?}");
            }
        }
        places
    }

    #[test]
    fn names_of_points_at_one_place_stand_apart() {
        let point = egui::pos2(300., 200.);
        let near = egui::pos2(303., 201.);
        let places = readable(&[point, near, point, near, point], &[]);
        // The first four stand at the four sides of their points.
        for place in &places[..2] {
            assert!(place.distance_to_pos(point) < NEAR, "{place:?}");
        }
        assert!(places.iter().all(|p| p.distance_to_pos(point) < 60.));
    }

    #[test]
    fn a_name_at_the_edge_turns_inwards() {
        for (x, y) in [(499., 101.), (101., 299.), (499., 299.), (101., 101.)] {
            readable(&[egui::pos2(x, y)], &[]);
        }
    }

    #[test]
    fn a_name_leaves_the_curve_free_when_it_can() {
        // A curve that comes up to the point and goes on level.
        let point = egui::pos2(200., 200.);
        let curve = vec![egui::pos2(200., 300.), point, egui::pos2(500., 200.)];
        let place = readable(&[point], std::slice::from_ref(&curve))[0];
        for pair in curve.windows(2) {
            assert!(!super::super::segment_enters(pair[0], pair[1], place));
        }
        // Lines everywhere: the name still stands beside its point.
        let lines: Vec<_> = (0..200)
            .map(|k| {
                vec![
                    egui::pos2(100., 100. + k as f32),
                    egui::pos2(500., 100. + k as f32),
                ]
            })
            .collect();
        let place = readable(&[point], &lines)[0];
        assert!(place.distance_to_pos(point) < NEAR, "{place:?}");
    }

    #[test]
    fn a_long_name_stays_near_its_point() {
        // Longer than the room on either side of the point.
        let wide = egui::vec2(300., 16.);
        for x in [101., 200., 300., 420., 499.] {
            let point = egui::pos2(x, 200.);
            let place = places(FRAME, &[point], &[wide], &[])[0].unwrap();
            assert!(
                FRAME.contains_rect(place) && !place.contains(point),
                "{place:?}"
            );
            assert!(place.distance_to_pos(point) < NEAR, "{x}: {place:?}");
        }
    }

    #[test]
    fn a_name_without_room_is_left_out() {
        for size in [
            egui::vec2(FRAME.width() + 1., 16.),
            egui::vec2(9., FRAME.height()),
        ] {
            assert_eq!(places(FRAME, &[FRAME.center()], &[size], &[]), vec![None]);
        }
    }
}
