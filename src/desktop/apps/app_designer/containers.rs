//! Panels, tab groups and button groups on the design canvas: what is drawn in
//! them, and where a part goes that is placed on them.
use super::{AppDesigner, Selection, canvas::draw_widget_preview};
use crate::tokens;
use eframe::egui::{self, RichText, Stroke};
use matrust::engine::app_designer_model::{
    AppComponent, AppComponentKind, AppModel, placement::parent_problem,
};

const TITLE: f32 = 26.0;

/// Where a drawn component is, and the area for the parts in it.
pub(super) struct Drawn {
    name: String,
    rect: egui::Rect,
    inner: egui::Rect,
}

/// The tab of `group` that is shown: the one of the selected component, else the
/// last one that was selected, else the first.
fn shown_tab<'a>(designer: &'a AppDesigner, group: &AppComponent) -> Option<&'a AppComponent> {
    let model = &designer.model;
    let tabs: Vec<&AppComponent> = model
        .components
        .iter()
        .filter(|tab| tab.parent.as_deref() == Some(group.name.as_str()))
        .collect();
    let named = |name: &str| tabs.iter().copied().find(|tab| tab.name == name);
    let selected = match &designer.selection {
        Selection::Component(name) => model
            .component(name)
            .and_then(|part| model.with_containers(part).find_map(|c| named(&c.name))),
        Selection::Figure => None,
    };
    selected
        .or_else(|| named(designer.shown_tabs.get(&group.name)?))
        .or_else(|| tabs.first().copied())
}

/// Keeps the tab with the selected component open after something else is selected.
pub(super) fn remember_tab(designer: &mut AppDesigner) {
    let Selection::Component(name) = &designer.selection else {
        return;
    };
    let model = &designer.model;
    let Some(part) = model.component(name) else {
        return;
    };
    let tabs: Vec<(String, String)> = model
        .with_containers(part)
        .filter(|c| c.kind == AppComponentKind::Tab)
        .filter_map(|tab| Some((tab.parent.clone()?, tab.name.clone())))
        .collect();
    designer.shown_tabs.extend(tabs);
}

/// Draws `comp` in `rect` with everything in it, and notes the places.
pub(super) fn draw(
    ui: &mut egui::Ui,
    designer: &AppDesigner,
    comp: &AppComponent,
    rect: egui::Rect,
    drawn: &mut Vec<Drawn>,
) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        draw_widget_preview(ui, rect, comp);
        let inner = egui::Rect::from_min_max(
            rect.min + egui::vec2(tokens::S, TITLE),
            rect.max - egui::vec2(tokens::S, tokens::S),
        );
        let inner = egui::Rect::from_min_max(inner.min, inner.max.max(inner.min));
        drawn.push(Drawn {
            name: comp.name.clone(),
            rect,
            inner,
        });
        if comp.kind == AppComponentKind::TabGroup {
            if let Some(tab) = shown_tab(designer, comp) {
                draw_tab_names(ui, designer, comp, tab, rect, inner, drawn);
                draw_children(ui, designer, tab, inner, drawn);
            } else {
                ui.painter().text(
                    rect.min + egui::vec2(tokens::S, tokens::XS),
                    egui::Align2::LEFT_TOP,
                    &comp.name,
                    egui::FontId::proportional(tokens::BODY),
                    tokens::palette(ui.ctx()).text,
                );
            }
        } else if comp.kind.is_container() {
            draw_children(ui, designer, comp, inner, drawn);
        }
    });
}

/// The frame of the selected component.
pub(super) fn mark_selected(ui: &egui::Ui, designer: &AppDesigner, name: &str, rect: egui::Rect) {
    if matches!(&designer.selection, Selection::Component(selected) if selected == name) {
        ui.painter().rect_stroke(
            rect,
            tokens::CONTROL_RADIUS,
            Stroke::new(2.0, tokens::palette(ui.ctx()).accent),
            egui::StrokeKind::Inside,
        );
    }
}

fn draw_tab_names(
    ui: &mut egui::Ui,
    designer: &AppDesigner,
    group: &AppComponent,
    shown: &AppComponent,
    rect: egui::Rect,
    inner: egui::Rect,
    drawn: &mut Vec<Drawn>,
) {
    let p = tokens::palette(ui.ctx());
    let mut left = rect.left() + tokens::S;
    for tab in designer.model.children_of(&group.name) {
        let title = tab.props.title.as_deref().unwrap_or(&tab.name);
        let open = tab.name == shown.name;
        let galley = egui::WidgetText::from(RichText::new(title).size(tokens::BODY)).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        let name = egui::Rect::from_min_max(
            egui::pos2(left, rect.top() + 1.0),
            egui::pos2(
                left + galley.size().x + tokens::S,
                rect.top() + TITLE - tokens::XS,
            ),
        );
        let place = egui::pos2(
            name.left() + tokens::XS,
            name.center().y - galley.size().y * 0.5,
        );
        ui.painter()
            .galley(place, galley, if open { p.text } else { p.text_muted });
        if open {
            let line = if designer.selection == Selection::Component(tab.name.clone()) {
                Stroke::new(3.0, p.accent)
            } else {
                Stroke::new(1.5, p.accent)
            };
            ui.painter().hline(name.x_range(), name.bottom(), line);
        }
        drawn.push(Drawn {
            name: tab.name.clone(),
            rect: name,
            inner,
        });
        left = name.right() + tokens::S;
    }
}

/// The parts in `container`. The canvas shows it at another size than the app
/// does when it opens, so their places are scaled.
fn draw_children(
    ui: &mut egui::Ui,
    designer: &AppDesigner,
    container: &AppComponent,
    inner: egui::Rect,
    drawn: &mut Vec<Drawn>,
) {
    let [width, height] = designer.model.opening_inner_size(container);
    let scale = egui::vec2(inner.width() / width as f32, inner.height() / height as f32);
    ui.scope(|ui| {
        ui.set_clip_rect(inner.intersect(ui.clip_rect()));
        for part in designer.model.children_of(&container.name) {
            let [x, y, w, h] = part.position.map(|v| v as f32);
            let mut rect = egui::Rect::from_min_size(
                egui::pos2(
                    inner.left() + x * scale.x,
                    inner.bottom() - (y + h) * scale.y,
                ),
                egui::vec2(w * scale.x, h * scale.y),
            );
            if part.kind == AppComponentKind::Slider {
                // A slider is as high as its line; its button is higher.
                rect = rect.expand2(egui::vec2(0.0, 8.0));
            }
            if rect.intersects(inner) {
                let rect = rect.intersect(inner);
                draw(ui, designer, part, rect, drawn);
                mark_selected(ui, designer, &part.name, rect);
            }
        }
    });
}

/// The component at `pos`, the innermost one.
pub(super) fn at(drawn: &[Drawn], pos: egui::Pos2) -> Option<&str> {
    drawn
        .iter()
        .rev()
        .find(|d| d.rect.contains(pos))
        .map(|d| d.name.as_str())
}

/// The container in which a new `kind` lands when `pos` is clicked, and where in
/// it. `None` when the click is not on a container.
pub(super) fn landing(
    designer: &AppDesigner,
    drawn: &[Drawn],
    kind: AppComponentKind,
    pos: egui::Pos2,
) -> Option<(String, [f64; 2])> {
    let model: &AppModel = &designer.model;
    let clicked = model.component(at(drawn, pos)?)?;
    let around = |wanted| {
        model
            .with_containers(clicked)
            .find(|c| c.kind == wanted)
            .or(Some(clicked).filter(|c| c.kind.is_container()))
    };
    let container = match kind {
        AppComponentKind::Tab => around(AppComponentKind::TabGroup)?,
        AppComponentKind::RadioButton => around(AppComponentKind::ButtonGroup)?,
        _ if clicked.kind == AppComponentKind::TabGroup => {
            shown_tab(designer, clicked).unwrap_or(clicked)
        }
        _ => Some(clicked).filter(|c| c.kind.is_container())?,
    };
    let inner = drawn.iter().rev().find(|d| d.name == container.name)?.inner;
    let part = |x: f32, from: f32, size: f32| f64::from(((x - from) / size.max(1.0)).clamp(0., 1.));
    Some((
        container.name.clone(),
        [
            part(pos.x, inner.left(), inner.width()),
            part(pos.y, inner.top(), inner.height()),
        ],
    ))
}

/// Marks the container that takes the part in hand.
pub(super) fn mark_landing(
    ui: &egui::Ui,
    designer: &AppDesigner,
    drawn: &[Drawn],
    kind: AppComponentKind,
    pos: egui::Pos2,
) {
    let Some((name, _)) = landing(designer, drawn, kind, pos) else {
        return;
    };
    let takes = designer
        .model
        .component(&name)
        .is_some_and(|container| parent_problem(kind, Some(container.kind)).is_none());
    // A tab is as large as its group, but only its name is noted.
    let marked = designer
        .model
        .component(&name)
        .filter(|c| c.kind == AppComponentKind::Tab)
        .and_then(|tab| tab.parent.clone())
        .unwrap_or(name);
    if takes && let Some(container) = drawn.iter().find(|d| d.name == marked) {
        ui.painter().rect_stroke(
            container.rect,
            tokens::CONTROL_RADIUS,
            Stroke::new(1.5, tokens::palette(ui.ctx()).accent),
            egui::StrokeKind::Inside,
        );
    }
}
