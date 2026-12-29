//! The drop-down list of the program: egui's, with a scroll bar that shows its
//! handle and with the chosen entry in sight when the list opens. `crate::egui`
//! hands it out under egui's name.
use eframe::egui;

/// Used like [`egui::ComboBox`]; the ids are the same.
#[must_use = "You should call .show_ui"]
pub(crate) struct ComboBox(egui::ComboBox);

impl ComboBox {
    pub fn from_id_salt(id_salt: impl egui::AsIdSalt) -> Self {
        Self(egui::ComboBox::from_id_salt(id_salt))
    }
    pub fn from_label(label: impl Into<egui::WidgetText>) -> Self {
        Self(egui::ComboBox::from_label(label))
    }
    pub fn width(self, width: f32) -> Self {
        Self(self.0.width(width))
    }
    pub fn height(self, height: f32) -> Self {
        Self(self.0.height(height))
    }
    pub fn selected_text(self, text: impl Into<egui::WidgetText>) -> Self {
        Self(self.0.selected_text(text))
    }
    pub fn truncate(self) -> Self {
        Self(self.0.truncate())
    }
    pub fn wrap(self) -> Self {
        Self(self.0.wrap())
    }
    pub fn close_behavior(self, behavior: egui::PopupCloseBehavior) -> Self {
        Self(self.0.close_behavior(behavior))
    }
    pub fn is_open(ctx: &egui::Context, id: egui::Id) -> bool {
        egui::ComboBox::is_open(ctx, id)
    }

    pub fn show_ui<R>(
        self,
        ui: &mut egui::Ui,
        add: impl FnOnce(&mut egui::Ui) -> R,
    ) -> egui::InnerResponse<Option<R>> {
        // The scroll bar takes its colours from the popup, the entries keep
        // those of the program.
        let bar = egui::style::StyleModifier::new(|style| {
            let p = crate::tokens::palette_for(style.visuals.dark_mode);
            crate::theme::apply_scrollbar_paint(style, p);
        });
        self.0.popup_style(bar).show_ui(ui, |ui| {
            let mut style = ui.ctx().global_style().as_ref().clone();
            style.wrap_mode = ui.style().wrap_mode;
            ui.set_style(style);
            with_chosen_in_sight(ui, add)
        })
    }
}

/// Runs `add`; in the pass in which the list opens it scrolls to the chosen
/// entry if that one is out of sight.
fn with_chosen_in_sight<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    // The first pass of a popup only measures and paints nothing.
    if ui.is_sizing_pass() {
        return add(ui);
    }
    let id = ui.id().with("last_shown");
    let pass = ui.ctx().cumulative_pass_nr();
    let last = ui.data_mut(|d| {
        let last = d.get_temp::<u64>(id);
        d.insert_temp(id, pass);
        last
    });
    if last.is_some_and(|last| last + 1 >= pass) {
        return add(ui);
    }
    // egui does not paint entries outside the clip, so the pass that looks for
    // the chosen one has none; the shapes get theirs back afterwards.
    let (layer, clip) = (ui.layer_id(), ui.clip_rect());
    let first = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
    ui.set_clip_rect(egui::Rect::EVERYTHING);
    let result = add(ui);
    ui.set_clip_rect(clip);
    let chosen = ui.visuals().selection.bg_fill;
    let entry = ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        let mut entry = None;
        for k in first.0..end.0 {
            list.mutate_shape(egui::layers::ShapeIdx(k), |shape| {
                if let egui::Shape::Rect(r) = &shape.shape
                    && r.fill == chosen
                    && entry.is_none()
                {
                    entry = Some(r.rect);
                }
                shape.clip_rect = shape.clip_rect.intersect(clip);
            });
        }
        entry
    });
    if let Some(entry) = entry
        && (entry.top() < clip.top() || entry.bottom() > clip.bottom())
    {
        let at_once = egui::style::ScrollAnimation::none();
        ui.scroll_to_rect_animation(entry, Some(egui::Align::Center), at_once);
        ui.ctx()
            .request_discard("drop-down list scrolls to the chosen entry");
        ui.ctx().request_repaint();
    }
    result
}

#[cfg(test)]
#[path = "combo_box_tests.rs"]
mod tests;
