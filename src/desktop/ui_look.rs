//! Text size and colours that a program gives to a component of an app window.
//!
//! What a program does not set keeps the look of the desktop theme. A colour that it does set
//! is drawn as given, and texts on it stay readable in the light and in the dark theme.
use super::tokens;
use crate::egui::{self, Color32};
use matrust::engine::{UiKind, UiNodeSnapshot};

pub(super) struct Look {
    /// Text size in pixels, when it is not the default.
    pub px: Option<f32>,
    pub fill: Option<Color32>,
    /// Colour of the texts: the one of the program, or one that shows on `fill`.
    pub ink: Option<Color32>,
}

impl Look {
    pub(super) fn of(node: &UiNodeSnapshot) -> Self {
        let fill = node.own_background().map(color);
        Self {
            px: node.own_font_size().map(|size| size as f32),
            fill,
            ink: node
                .own_foreground()
                .map(color)
                .or_else(|| fill.map(readable_on)),
        }
    }

    /// Style the widget of a component without children.
    pub(super) fn apply(&self, ui: &mut egui::Ui, kind: UiKind) {
        if let Some(px) = self.px {
            for font in ui.style_mut().text_styles.values_mut() {
                font.size = px;
            }
        }
        let has_surface = matches!(
            kind,
            UiKind::Button
                | UiKind::StateButton
                | UiKind::EditField
                | UiKind::NumericEditField
                | UiKind::TextArea
                | UiKind::DropDown
                | UiKind::ListBox
                | UiKind::Spinner
                | UiKind::Table
        );
        let visuals = ui.visuals_mut();
        if self.ink.is_some() || has_surface {
            // A field on a coloured panel has its own surface and the texts of the theme.
            visuals.override_text_color = self.ink;
        }
        let Some(fill) = self.fill.filter(|_| has_surface) else {
            return;
        };
        let pressed = self.pressed_fill(fill);
        visuals.extreme_bg_color = fill;
        visuals.text_edit_bg_color = Some(fill);
        for (widget, fill) in [
            (&mut visuals.widgets.noninteractive, fill),
            (&mut visuals.widgets.inactive, fill),
            (&mut visuals.widgets.open, fill),
            (&mut visuals.widgets.hovered, pressed),
            (&mut visuals.widgets.active, pressed),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
        }
    }

    /// The fill of a widget under the pointer or switched on.
    pub(super) fn pressed_fill(&self, fill: Color32) -> Color32 {
        fill.lerp_to_gamma(self.ink.unwrap_or_else(|| readable_on(fill)), 0.12)
    }

    /// Height of a control with one line of text.
    pub(super) fn control_height(&self) -> f32 {
        self.px
            .map_or(tokens::CONTROL, |px| (px + 12.).max(tokens::CONTROL))
    }
}

/// Text colour where nothing of its own is set: the one for the coloured area around it.
pub(super) fn ink(ui: &egui::Ui) -> Color32 {
    ui.visuals()
        .override_text_color
        .unwrap_or(tokens::palette(ui.ctx()).text)
}

pub(super) fn color(rgb: [f64; 3]) -> Color32 {
    let [r, g, b] = rgb.map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// The text colour of the light or of the dark theme, whichever shows better on `fill`.
pub(super) fn readable_on(fill: Color32) -> Color32 {
    let light = tokens::palette_for(false).text;
    let dark = tokens::palette_for(true).text;
    if contrast(light, fill) >= contrast(dark, fill) {
        light
    } else {
        dark
    }
}

/// Contrast ratio of two colours after WCAG 2.
fn contrast(a: Color32, b: Color32) -> f32 {
    let luminance = |c: Color32| {
        let [r, g, b, _] = egui::Rgba::from(c).to_array();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// A framed area that ends exactly at `rect`, however much its content needs.
pub(super) fn framed(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    fill: Color32,
    margin: f32,
    add: impl FnOnce(&mut egui::Ui),
) {
    let p = tokens::palette(ui.ctx());
    ui.painter().rect(
        rect,
        tokens::CONTROL_RADIUS,
        fill,
        egui::Stroke::new(1., p.border),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink(margin + 1.);
    let inner = egui::Rect::from_min_max(inner.min, inner.max.max(inner.min));
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), add);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_window_text_stays_readable_on_every_background() {
        for rgb in [
            [1., 0., 0.],
            [0., 0., 0.],
            [1., 1., 1.],
            [0.5, 0.5, 0.5],
            [0., 0.45, 0.74],
            [1., 1., 0.],
        ] {
            let fill = color(rgb);
            let ratio = contrast(readable_on(fill), fill);
            assert!(ratio >= 3.9, "{rgb:?}: {ratio}");
        }
        // Black on white is 21 : 1 by definition.
        let ratio = contrast(Color32::BLACK, Color32::WHITE);
        assert!((ratio - 21.).abs() < 0.01, "{ratio}");
    }
}
