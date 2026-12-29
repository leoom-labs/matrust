//! The slider of app windows (`uislider` and the slider style of `uicontrol`).
//!
//! The rail is as long as the cell or `Position` allows, the numbers below it stay apart, and
//! one gesture reports the values on the way and then exactly one final value.
use super::tokens;
use crate::egui::{self, Stroke};
use matrust::engine::{UiEvent, UiLiveValue};

/// Height of the handle and of the number beside it (less in a flatter control).
const BAR: f32 = tokens::INTERACT_HEIGHT;
/// Height of a horizontal slider with its scale: tick marks and numbers of `px` pixels.
pub(super) fn height(px: Option<f32>) -> f32 {
    BAR + px.unwrap_or(tokens::SMALL_CODE) + 8.
}
/// Room beside a vertical slider for its numbers.
const SIDE_SCALE: f32 = 44.;
/// Below this length a rail is hard to use: the number beside it gives way first.
const SHORTEST_RAIL: f32 = 72.;
/// Least space between two numbers of the scale.
const NUMBER_GAP: f32 = 6.;

/// What the user does with one slider, kept between frames and snapshots.
#[derive(Default)]
pub(super) struct Gesture {
    held: Option<Held>,
}

struct Held {
    /// The value under the handle. It is drawn instead of the value of the last snapshot,
    /// which is older while the callbacks still run.
    value: f64,
    /// The value of the snapshot when the user let go.
    before: f64,
    moved: bool,
    released: bool,
}

impl Gesture {
    /// A new snapshot arrived: the engine knows the final value, or a callback set another one.
    pub(super) fn sync(&mut self, value: f64) {
        if self
            .held
            .as_ref()
            .is_some_and(|h| h.released && (value == h.value || value != h.before))
        {
            self.held = None;
        }
    }

    /// Every event has been handled: the snapshot is right, whatever it says.
    pub(super) fn settle(&mut self) -> bool {
        let done = self.held.as_ref().is_some_and(|h| h.released);
        if done {
            self.held = None;
        }
        done
    }
}

pub(super) struct Spec<'a> {
    pub key: usize,
    pub limits: [f64; 2],
    pub value: f64,
    pub ticks: &'a [f64],
    pub vertical: bool,
    /// The component has a `ValueChangingFcn`.
    pub reports_changing: bool,
    pub font_size: f32,
    pub ink: egui::Color32,
}

/// `Position` of a slider is the thin line of its rail, 3 px high by default. The handle and
/// the numbers need room around it.
pub(super) fn grow_position(rect: egui::Rect, vertical: bool, px: Option<f32>) -> egui::Rect {
    let mut grown = rect;
    if vertical {
        let left = rect.center().x - BAR / 2.;
        grown.min.x = rect.min.x.min(left);
        grown.max.x = rect.max.x.max(left + BAR + SIDE_SCALE);
    } else {
        let top = rect.center().y - BAR / 2.;
        grown.min.y = rect.min.y.min(top);
        grown.max.y = rect.max.y.max(top + height(px));
    }
    grown
}

pub(super) fn show(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    spec: &Spec<'_>,
    gesture: &mut Gesture,
    events: &mut Vec<UiEvent>,
) -> egui::Response {
    let [low, high] = spec.limits;
    let span = high - low;
    let shown = gesture.held.as_ref().map_or(spec.value, |h| h.value);
    let mut value = shown;

    let font = egui::FontId::proportional(spec.font_size);
    let (rail, number, scale) = layout(ui, rect, spec);
    let bar = if spec.vertical {
        rail.width()
    } else {
        rail.height()
    };
    let handle = handle_half_length(ui, bar);
    let track = if spec.vertical {
        rail.y_range().shrink(handle)
    } else {
        rail.x_range().shrink(handle)
    };
    paint_rail(ui, rail, track, spec.vertical);
    if scale {
        paint_scale(ui, rail, track, spec, &font);
    }

    ui.spacing_mut().slider_width = if spec.vertical {
        rail.height()
    } else {
        rail.width()
    };
    ui.spacing_mut().interact_size.y = bar;
    // The rail is painted above; the one of the widget has the colour of the window.
    ui.spacing_mut().slider_rail_height = 0.;
    let mut slider = egui::Slider::new(&mut value, low..=high).show_value(false);
    if spec.vertical {
        slider = slider.vertical();
    }
    let mut response = ui.put(rail, slider);
    if let Some(number) = number {
        let decimals = decimals(span / f64::from(track.span().max(1.)));
        ui.spacing_mut().interact_size.x = number.width();
        let entry = ui.put(
            number,
            egui::DragValue::new(&mut value)
                .range(low..=high)
                .speed(span / f64::from(track.span().max(1.)))
                .update_while_editing(false)
                .custom_formatter(move |v, _| short_number(v, decimals)),
        );
        response = response.union(entry);
    }
    let holding = response.is_pointer_button_down_on() || response.dragged();
    follow(spec, gesture, holding, shown, value, events);
    response
}

/// Turn the value of this frame into events: every new value while the user holds the handle,
/// one final value when they let go. A key press or a typed number is both at once.
fn follow(
    spec: &Spec<'_>,
    gesture: &mut Gesture,
    holding: bool,
    shown: f64,
    value: f64,
    events: &mut Vec<UiEvent>,
) {
    let changed = value != shown;
    if changed && spec.reports_changing {
        events.push(UiEvent::Changing {
            key: spec.key,
            value: UiLiveValue::Number(value),
        });
    }
    let was_held = gesture.held.as_ref().filter(|h| !h.released);
    let moved = changed || was_held.is_some_and(|h| h.moved);
    let was_held = was_held.is_some();
    if holding {
        gesture.held = Some(Held {
            value,
            before: spec.value,
            moved,
            released: false,
        });
    } else if (was_held && moved) || changed {
        events.push(UiEvent::Slide {
            key: spec.key,
            value,
        });
        gesture.held = Some(Held {
            value,
            before: spec.value,
            moved: false,
            released: true,
        });
    } else if was_held {
        gesture.held = None;
    }
}

/// The rail, the box with the number (when there is room) and whether the scale fits.
fn layout(
    ui: &egui::Ui,
    rect: egui::Rect,
    spec: &Spec<'_>,
) -> (egui::Rect, Option<egui::Rect>, bool) {
    let has_ticks = !spec.ticks.is_empty() && spec.limits[1] > spec.limits[0];
    let number_width = number_width(ui, spec, rect.width().max(rect.height()));
    if spec.vertical {
        let bar = BAR.min(rect.width());
        let scale = has_ticks && rect.width() >= BAR + SIDE_SCALE / 2.;
        let block = bar + if scale { SIDE_SCALE } else { 0. };
        let left = rect.left() + ((rect.width() - block) / 2.).max(0.);
        let with_number = rect.height() - BAR - tokens::S >= SHORTEST_RAIL;
        let bottom = rect.bottom() - if with_number { BAR + tokens::S } else { 0. };
        let rail =
            egui::Rect::from_min_max(egui::pos2(left, rect.top()), egui::pos2(left + bar, bottom));
        let number = with_number.then(|| {
            egui::Rect::from_min_size(
                egui::pos2(left, rail.bottom() + tokens::S),
                egui::vec2(number_width.min(rect.right() - left), BAR),
            )
        });
        return (rail, number, scale);
    }
    let full = height(Some(spec.font_size));
    let scale = has_ticks && rect.height() >= full;
    let bar = BAR.min(rect.height());
    let block = if scale { full } else { bar };
    let top = rect.top() + ((rect.height() - block) / 2.).max(0.);
    let with_number = rect.width() - number_width - tokens::S >= SHORTEST_RAIL;
    let right = rect.right()
        - if with_number {
            number_width + tokens::S
        } else {
            0.
        };
    let rail = egui::Rect::from_min_max(egui::pos2(rect.left(), top), egui::pos2(right, top + bar));
    let number = with_number.then(|| {
        egui::Rect::from_min_size(
            egui::pos2(rail.right() + tokens::S, top),
            egui::vec2(number_width, bar),
        )
    });
    (rail, number, scale)
}

/// Wide enough for every value of the slider, so that the rail keeps its length.
fn number_width(ui: &egui::Ui, spec: &Spec<'_>, length: f32) -> f32 {
    let [low, high] = spec.limits;
    let decimals = decimals((high - low) / f64::from(length.max(1.)));
    let font = egui::TextStyle::Button.resolve(ui.style());
    let widest = [low, high]
        .map(|v| {
            let text = format!("{v:.decimals$}");
            text_width(ui, text, &font)
        })
        .into_iter()
        .fold(0., f32::max);
    (widest + 2. * ui.spacing().button_padding.x + 2.).max(40.)
}

fn text_width(ui: &egui::Ui, text: String, font: &egui::FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text, font.clone(), egui::Color32::WHITE)
        .size()
        .x
}

/// Distance from the end of the widget to the middle of the handle at its limit.
fn handle_half_length(ui: &egui::Ui, bar: f32) -> f32 {
    let radius = bar / 2.5;
    match ui.visuals().handle_shape {
        egui::style::HandleShape::Circle => radius,
        egui::style::HandleShape::Rect { aspect_ratio } => radius * aspect_ratio,
    }
}

fn paint_rail(ui: &egui::Ui, rail: egui::Rect, track: egui::Rangef, vertical: bool) {
    let p = tokens::palette(ui.ctx());
    let line = if vertical {
        egui::Rect::from_x_y_ranges(
            egui::Rangef::point(rail.center().x).expand(2.),
            track.expand(2.),
        )
    } else {
        egui::Rect::from_x_y_ranges(
            track.expand(2.),
            egui::Rangef::point(rail.center().y).expand(2.),
        )
    };
    ui.painter().rect(
        line,
        2.,
        p.surface_sunken,
        Stroke::new(1., p.border),
        egui::StrokeKind::Inside,
    );
}

/// Tick marks for every value of `MajorTicks`; the numbers of as many of them as fit apart.
fn paint_scale(
    ui: &egui::Ui,
    rail: egui::Rect,
    track: egui::Rangef,
    spec: &Spec<'_>,
    font: &egui::FontId,
) {
    let p = tokens::palette(ui.ctx());
    let [low, high] = spec.limits;
    let decimals = decimals((high - low) / 1000.);
    let marks: Vec<(f32, std::sync::Arc<egui::Galley>)> = spec
        .ticks
        .iter()
        .filter(|t| t.is_finite() && **t >= low && **t <= high)
        .map(|&t| {
            let part = ((t - low) / (high - low)) as f32;
            let at = if spec.vertical {
                track.max - part * track.span()
            } else {
                track.min + part * track.span()
            };
            let text =
                ui.painter()
                    .layout_no_wrap(short_number(t, decimals), font.clone(), spec.ink);
            (at, text)
        })
        .collect();
    let extents: Vec<(f32, f32)> = marks
        .iter()
        .map(|(at, text)| {
            let half = if spec.vertical {
                text.size().y / 2.
            } else {
                text.size().x / 2.
            };
            (at - half, at + half)
        })
        .collect();
    let every = numbers_apart(&extents);
    for (i, (at, text)) in marks.into_iter().enumerate() {
        let stroke = Stroke::new(1., p.border);
        if spec.vertical {
            let x = rail.right() + 2.;
            ui.painter().hline(x..=x + 4., at, stroke);
            if i % every == 0 {
                let y = at - text.size().y / 2.;
                ui.painter().galley(egui::pos2(x + 6., y), text, spec.ink);
            }
        } else {
            let y = rail.bottom();
            ui.painter().vline(at, y..=y + 4., stroke);
            if i % every == 0 {
                let x = at - text.size().x / 2.;
                ui.painter().galley(egui::pos2(x, y + 5.), text, spec.ink);
            }
        }
    }
}

/// Write only every n-th number: the smallest n that leaves a gap between neighbours.
fn numbers_apart(extents: &[(f32, f32)]) -> usize {
    (1..extents.len())
        .find(|&n| {
            let kept: Vec<_> = extents.iter().step_by(n).collect();
            kept.windows(2).all(|pair| {
                let (first, second) = if pair[0].0 <= pair[1].0 {
                    (pair[0], pair[1])
                } else {
                    (pair[1], pair[0])
                };
                second.0 - first.1 >= NUMBER_GAP
            })
        })
        .unwrap_or(extents.len().max(1))
}

/// Decimals that tell two values `step` apart from each other.
fn decimals(step: f64) -> usize {
    if step.is_finite() && step > 0. {
        (-step.log10()).ceil().clamp(0., 12.) as usize
    } else {
        0
    }
}

/// A number without zeros at the end of its decimals.
fn short_number(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    };
    if text == "-0" { "0".to_owned() } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_window_slider_numbers_stay_apart() {
        // Six numbers of 20 px on a rail of 100 px touch each other, on 200 px they do not.
        let row = |length: f32| -> Vec<(f32, f32)> {
            (0..6)
                .map(|i| i as f32 * length / 5.)
                .map(|x| (x - 10., x + 10.))
                .collect()
        };
        assert_eq!(numbers_apart(&row(200.)), 1);
        assert_eq!(numbers_apart(&row(100.)), 2);
        assert_eq!(numbers_apart(&row(30.)), 5);
        assert_eq!(numbers_apart(&[]), 1);
    }

    #[test]
    fn ui_window_slider_numbers_are_short() {
        assert_eq!(short_number(0.1 + 0.2, decimals(1. / 1000.)), "0.3");
        assert_eq!(short_number(77., decimals(120. / 460.)), "77");
        assert_eq!(short_number(76.96, decimals(120. / 460.)), "77");
        assert_eq!(short_number(-0.001, 1), "0");
        assert_eq!(short_number(1200., 0), "1200");
    }

    #[test]
    fn ui_window_slider_gesture_reports_values_and_one_end() {
        let spec = Spec {
            key: 3,
            limits: [0., 120.],
            value: 0.,
            ticks: &[],
            vertical: false,
            reports_changing: true,
            font_size: 12.,
            ink: egui::Color32::BLACK,
        };
        let mut gesture = Gesture::default();
        let mut events = Vec::new();
        // Press on the handle, two moves, a frame without a move, let go.
        for (holding, shown, value) in [
            (true, 0., 0.),
            (true, 0., 30.),
            (true, 30., 50.),
            (true, 50., 50.),
            (false, 50., 50.),
            (false, 50., 50.),
        ] {
            follow(&spec, &mut gesture, holding, shown, value, &mut events);
        }
        let text: Vec<String> = events
            .iter()
            .map(|event| match event {
                UiEvent::Changing { value, .. } => format!("{value:?}"),
                UiEvent::Slide { value, .. } => format!("end {value}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(text, ["Number(30.0)", "Number(50.0)", "end 50"]);
        // The handle stays where it was let go of until the engine answers.
        gesture.sync(0.);
        assert_eq!(gesture.held.as_ref().map(|h| h.value), Some(50.));
        gesture.sync(50.);
        assert!(gesture.held.is_none());

        // A press without a move is no change.
        events.clear();
        follow(&spec, &mut gesture, true, 0., 0., &mut events);
        follow(&spec, &mut gesture, false, 0., 0., &mut events);
        assert!(events.is_empty() && gesture.held.is_none());

        // An arrow key or a typed number is a move and its end.
        follow(&spec, &mut gesture, false, 0., 1., &mut events);
        assert_eq!(events.len(), 2);
        assert!(gesture.settle() && gesture.held.is_none());
    }
}
