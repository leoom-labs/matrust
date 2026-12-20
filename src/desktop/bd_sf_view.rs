//! Native Stateflow canvas and property inspector.
use super::{bd_edit::EditPlan, bd_sf_edit, tokens};
use eframe::egui::{self, Rect, Stroke, StrokeKind, Vec2};
use matrust::blocksim::stateflow::label::parse_state_label;
use matrust::blocksim::stateflow::model::*;

pub(super) struct Editor {
    pub model: String,
    pub handle: f64,
    pub original: ChartModel,
    pub(super) draft: ChartModel,
    selected: Option<SfId>,
    pub(super) error: String,
    drag: Option<[f64; 4]>,
    confirm_discard: bool,
}

pub(super) enum Reply {
    Stay,
    Back,
    Apply(EditPlan),
}

impl Editor {
    pub fn new(model: &str, handle: f64, chart: &ChartModel) -> Self {
        Self {
            model: model.into(),
            handle,
            original: chart.clone(),
            draft: chart.clone(),
            selected: None,
            error: String::new(),
            drag: None,
            confirm_discard: false,
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) -> Result<(), String> {
        let c = &mut self.draft;
        if ui.button("+ State").clicked() {
            let n = c.states.len();
            let name = (1..)
                .map(|i| format!("State{i}"))
                .find(|name| !c.states.iter().any(|s| s.name == *name))
                .unwrap();
            self.selected = Some(c.add_state(SfState {
                id: 0,
                parent_id: None,
                label_string: name.clone(),
                name,
                decomposition: Decomposition::ExclusiveOr,
                execution_order: 0,
                position: [
                    32. + 192. * (n % 3) as f64,
                    48. + 128. * (n / 3) as f64,
                    152.,
                    88.,
                ],
            })?);
        }
        if ui.button("+ Junction").clicked() {
            self.selected = Some(c.add_junction(SfJunction {
                id: 0,
                parent_id: None,
                kind: JunctionType::Connective,
                position: [104. + 48. * c.junctions.len() as f64, 184., 8.],
            })?);
        }
        if ui
            .add_enabled(
                !c.states.is_empty() || !c.junctions.is_empty(),
                egui::Button::new("+ Transition"),
            )
            .clicked()
        {
            let dest = self
                .selected
                .filter(|id| {
                    c.states.iter().any(|s| s.id == *id) || c.junctions.iter().any(|j| j.id == *id)
                })
                .or_else(|| c.states.first().map(|s| s.id))
                .or_else(|| c.junctions.first().map(|j| j.id));
            self.selected = Some(c.add_transition(SfTransition {
                id: 0,
                parent_id: None,
                source: None,
                destination: dest,
                label_string: String::new(),
                execution_order: 0,
                source_o_clock: 0.,
                destination_o_clock: 0.,
                mid_point: [0.; 2],
                label_position: [0.; 4],
            })?);
        }
        if ui.button("+ Data").clicked() {
            self.selected = Some(c.add_data(SfData {
                id: 0,
                parent_id: None,
                name: c.next_unique_data_name(None),
                scope: DataScope::Local,
                port: None,
                data_type: "double".into(),
                size: String::new(),
                initial_value: "0".into(),
                update_method: DataUpdateMethod::Discrete,
            })?);
        }
        if ui.button("+ Event").clicked() {
            self.selected = Some(c.add_event(SfEvent {
                id: 0,
                parent_id: None,
                name: c.next_unique_event_name(None),
                scope: EventScope::Local,
                port: None,
                trigger: EventTrigger::Rising,
            })?);
        }
        Ok(())
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.draft;
        ui.strong("Chart objects");
        egui::ScrollArea::vertical()
            .max_height(152.)
            .id_salt("objects")
            .show(ui, |ui| {
                for (id, text) in c
                    .states
                    .iter()
                    .map(|s| (s.id, s.name.clone()))
                    .chain(
                        c.junctions
                            .iter()
                            .map(|j| (j.id, format!("Junction {}", j.id))),
                    )
                    .chain(
                        c.transitions
                            .iter()
                            .map(|t| (t.id, format!("Transition {}  {}", t.id, t.label_string))),
                    )
                    .chain(c.data.iter().map(|d| (d.id, format!("Data   {}", d.name))))
                    .chain(
                        c.events
                            .iter()
                            .map(|e| (e.id, format!("Event   {}", e.name))),
                    )
                {
                    ui.selectable_value(&mut self.selected, Some(id), text);
                }
            });
        ui.separator();
        let Some(id) = self.selected else {
            ui.label("Select an object to edit its properties.");
            return;
        };
        let containers: Vec<_> = c
            .states
            .iter()
            .filter(|s| s.id != id)
            .map(|s| (s.id, s.name.clone()))
            .collect();
        let parent_picker = |ui: &mut egui::Ui, parent: &mut Option<SfId>| {
            egui::ComboBox::from_label("Parent")
                .selected_text(
                    containers
                        .iter()
                        .find(|(i, _)| Some(*i) == *parent)
                        .map_or("Chart", |(_, n)| n.as_str()),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(parent, None, "Chart");
                    for (i, name) in &containers {
                        ui.selectable_value(parent, Some(*i), name);
                    }
                });
        };
        if let Some(s) = c.states.iter_mut().find(|s| s.id == id) {
            ui.label("State label and actions");
            if ui.text_edit_multiline(&mut s.label_string).changed()
                && let Ok(label) = parse_state_label(&s.label_string)
                && !label.name.is_empty()
            {
                s.name = label.name;
            }
            parent_picker(ui, &mut s.parent_id);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(
                    &mut s.decomposition,
                    Decomposition::ExclusiveOr,
                    "Exclusive",
                );
                ui.selectable_value(&mut s.decomposition, Decomposition::ParallelAnd, "Parallel");
            });
            ui.add(
                egui::DragValue::new(&mut s.execution_order)
                    .prefix("Order  ")
                    .range(0..=4096),
            );
            for (v, key) in s.position.iter_mut().zip(["X", "Y", "Width", "Height"]) {
                ui.add(
                    egui::DragValue::new(v)
                        .prefix(format!("{key}  "))
                        .range(0.0..=32767.),
                );
            }
            s.position[2] = s.position[2].max(48.);
            s.position[3] = s.position[3].max(32.);
        } else if let Some(j) = c.junctions.iter_mut().find(|j| j.id == id) {
            parent_picker(ui, &mut j.parent_id);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut j.kind, JunctionType::Connective, "Connective");
                ui.selectable_value(&mut j.kind, JunctionType::History, "History");
            });
            for (v, key) in j.position.iter_mut().zip(["X", "Y", "Radius"]) {
                ui.add(
                    egui::DragValue::new(v)
                        .prefix(format!("{key}  "))
                        .range(1.0..=32767.),
                );
            }
        } else if let Some(t) = c.transitions.iter_mut().find(|t| t.id == id) {
            parent_picker(ui, &mut t.parent_id);
            let nodes: Vec<_> = c
                .states
                .iter()
                .map(|s| (s.id, s.name.clone()))
                .chain(
                    c.junctions
                        .iter()
                        .map(|j| (j.id, format!("Junction {}", j.id))),
                )
                .collect();
            for (key, field) in [("From", &mut t.source), ("To", &mut t.destination)] {
                let name = nodes
                    .iter()
                    .find(|(id, _)| Some(*id) == *field)
                    .map_or("Default", |(_, n)| n.as_str());
                egui::ComboBox::from_label(key)
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        if key == "From" {
                            ui.selectable_value(field, None, "Default");
                        }
                        for (id, name) in &nodes {
                            ui.selectable_value(field, Some(*id), name);
                        }
                    });
            }
            ui.label("Transition label");
            ui.text_edit_multiline(&mut t.label_string);
            ui.add(
                egui::DragValue::new(&mut t.execution_order)
                    .prefix("Order  ")
                    .range(1..=4096),
            );
        } else if let Some(d) = c.data.iter_mut().find(|d| d.id == id) {
            ui.label("Data name");
            ui.text_edit_singleline(&mut d.name);
            ui.horizontal_wrapped(|ui| {
                for scope in [
                    DataScope::Input,
                    DataScope::Output,
                    DataScope::Local,
                    DataScope::Parameter,
                    DataScope::Constant,
                ] {
                    ui.selectable_value(&mut d.scope, scope, scope.as_str());
                }
            });
            ui.label("Data type");
            ui.text_edit_singleline(&mut d.data_type);
            ui.label("Size");
            ui.text_edit_singleline(&mut d.size);
            if d.scope == DataScope::Local {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(
                        &mut d.update_method,
                        DataUpdateMethod::Discrete,
                        "Discrete",
                    );
                    ui.selectable_value(
                        &mut d.update_method,
                        DataUpdateMethod::Continuous,
                        "Continuous",
                    );
                });
            }
            ui.label("Initial value");
            ui.text_edit_singleline(&mut d.initial_value);
        } else if let Some(e) = c.events.iter_mut().find(|e| e.id == id) {
            ui.label("Event name");
            ui.text_edit_singleline(&mut e.name);
            ui.horizontal_wrapped(|ui| {
                for scope in [EventScope::Input, EventScope::Output, EventScope::Local] {
                    ui.selectable_value(&mut e.scope, scope, scope.as_str());
                }
            });
            ui.horizontal_wrapped(|ui| {
                for trigger in [
                    EventTrigger::Rising,
                    EventTrigger::Falling,
                    EventTrigger::Either,
                    EventTrigger::FunctionCall,
                ] {
                    ui.selectable_value(&mut e.trigger, trigger, trigger.as_str());
                }
            });
        }
        if ui.button("Delete selected").clicked() {
            c.remove_state(id);
            c.remove_transition(id);
            c.remove_junction(id);
            c.remove_data(id);
            c.remove_event(id);
            self.selected = None;
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui, p: &tokens::Palette, active: &[SfId]) {
        let mut size = ui.available_size();
        for state in &self.draft.states {
            let [x, y, w, h] = state.position;
            size = size.max(Vec2::new((x + w) as f32 + 32., (y + h) as f32 + 64.));
        }
        for junction in &self.draft.junctions {
            let [x, y, r] = junction.position;
            size = size.max(Vec2::new((x + r) as f32 + 32., (y + r) as f32 + 64.));
        }
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        painter.rect_filled(rect, 0., p.surface_sunken);
        let point = |x: f64, y: f64| rect.min + Vec2::new(x as f32, y as f32);
        let font = egui::FontId::proportional(14.);
        let mut nodes = std::collections::BTreeMap::new();
        for s in &self.draft.states {
            let [x, y, w, h] = s.position;
            nodes.insert(
                s.id,
                Rect::from_min_size(point(x, y), Vec2::new(w as f32, h as f32)),
            );
        }
        for j in &self.draft.junctions {
            let [x, y, r] = j.position;
            nodes.insert(
                j.id,
                Rect::from_center_size(point(x, y), Vec2::splat((r as f32 * 2.).max(12.))),
            );
        }
        for edge in &self.draft.transitions {
            let Some(dst) = edge.destination.and_then(|id| nodes.get(&id)) else {
                continue;
            };
            let src = edge.source.and_then(|id| nodes.get(&id));
            let start = src.map_or(dst.center_top() - Vec2::new(0., 28.), Rect::center);
            let dir = dst.center() - start;
            let color = if self.selected == Some(edge.id) {
                p.accent
            } else {
                p.text_muted
            };
            let stroke = Stroke::new(1.5, color);
            let mut label = start + dir * 0.5;
            if dir.length_sq() < 1. {
                let from = dst.center_top();
                let pts = [
                    from,
                    from - Vec2::new(0., 24.),
                    dst.right_top() + Vec2::new(16., -24.),
                    dst.right_center() + Vec2::new(16., 0.),
                ];
                label = pts[1];
                painter.line(pts.to_vec(), stroke);
                painter.arrow(pts[3], Vec2::new(-16., 0.), stroke);
            } else if let Some(from) = src
                && from.bottom() > dst.top()
                && dst.bottom() > from.top()
                && (from.right() < dst.left() || dst.right() < from.left())
            {
                // Give opposite directions separate lanes outside the state boxes.
                let (a, b, offset) = if dir.x > 0. {
                    (
                        from.center_top() + Vec2::new(from.width() * 0.25, 0.),
                        dst.center_top() - Vec2::new(dst.width() * 0.25, 0.),
                        -32.,
                    )
                } else {
                    (from.center_bottom(), dst.center_bottom(), 44.)
                };
                let y = if offset < 0. {
                    a.y.min(b.y)
                } else {
                    a.y.max(b.y)
                } + offset;
                let bend = egui::pos2(b.x, y);
                painter.line(vec![a, egui::pos2(a.x, y), bend], stroke);
                painter.arrow(bend, b - bend, stroke);
                label = egui::pos2((a.x + b.x) * 0.5, y - 2.);
            } else {
                let to = dst.center()
                    - dir * (0.5 * (dst.width() / dir.x.abs()).min(dst.height() / dir.y.abs()));
                if src.is_none() {
                    painter.circle_filled(start, 4., color);
                }
                painter.line_segment([start, to], stroke);
                let tip = dir.normalized() * (to - start).length().min(28.);
                painter.arrow(to - tip, tip, stroke);
                if src.is_none() {
                    label = start;
                }
            }

            let r = painter.text(
                label,
                egui::Align2::CENTER_BOTTOM,
                &edge.label_string,
                font.clone(),
                color,
            );
            if ui
                .interact(
                    r.expand(6.).intersect(rect),
                    ui.id().with(edge.id),
                    egui::Sense::click(),
                )
                .clicked()
            {
                self.selected = Some(edge.id);
            }
        }
        let parents: std::collections::HashMap<_, _> = self
            .draft
            .states
            .iter()
            .map(|s| (s.id, s.parent_id))
            .chain(self.draft.junctions.iter().map(|j| (j.id, j.parent_id)))
            .collect();
        let mut ordered: Vec<_> = nodes.into_iter().collect();
        ordered.sort_by_key(|(id, _)| {
            std::iter::successors(Some(*id), |id| parents.get(id).copied().flatten())
                .take(MAX_HIERARCHY_DEPTH + 1)
                .count()
        });
        for (id, r) in ordered {
            let response = ui.interact(
                r.intersect(rect),
                ui.id().with(id),
                egui::Sense::click_and_drag(),
            );
            if response.clicked() || response.drag_started() {
                self.selected = Some(id);
            }
            let selected = self.selected == Some(id);
            let live = active.contains(&id);
            let stroke = if selected || live {
                Stroke::new(2., p.accent)
            } else {
                Stroke::new(1., p.border)
            };
            if let Some(s) = self.draft.states.iter_mut().find(|s| s.id == id) {
                painter.rect(
                    r,
                    8.,
                    if live { p.accent_soft } else { p.surface },
                    stroke,
                    StrokeKind::Inside,
                );
                let clip = r.shrink(8.).intersect(rect);
                if clip.is_positive() {
                    painter.with_clip_rect(clip).text(
                        r.min + Vec2::splat(8.),
                        egui::Align2::LEFT_TOP,
                        &s.label_string,
                        font.clone(),
                        p.text,
                    );
                }
                let grip = Rect::from_min_size(r.max - Vec2::splat(12.), Vec2::splat(12.));
                let resize = ui
                    .interact(
                        grip.intersect(rect),
                        ui.id().with(("resize", id)),
                        egui::Sense::drag(),
                    )
                    .on_hover_cursor(egui::CursorIcon::ResizeNwSe);
                if selected {
                    painter.line_segment([grip.left_bottom(), grip.right_top()], stroke);
                }
                if resize.drag_started() || response.drag_started() {
                    self.drag = Some(s.position);
                }
                if let Some([x, y, w, h]) = self.drag {
                    if resize.dragged() {
                        let delta = resize.total_drag_delta().unwrap_or_default();
                        s.position = [
                            x,
                            y,
                            (w + delta.x as f64).max(48.),
                            (h + delta.y as f64).max(32.),
                        ];
                    } else if response.dragged() {
                        let delta = response.total_drag_delta().unwrap_or_default();
                        s.position = [
                            (x + delta.x as f64).max(0.),
                            (y + delta.y as f64).max(0.),
                            w,
                            h,
                        ];
                    }
                }
            } else if let Some(j) = self.draft.junctions.iter_mut().find(|j| j.id == id) {
                painter.circle(r.center(), r.width() / 2., p.surface, stroke);
                if response.drag_started() {
                    self.drag = Some([j.position[0], j.position[1], 0., 0.]);
                }
                if response.dragged()
                    && let Some([x, y, _, _]) = self.drag
                {
                    let delta = response.total_drag_delta().unwrap_or_default();
                    j.position[0] = (x + delta.x as f64).max(0.);
                    j.position[1] = (y + delta.y as f64).max(0.);
                }
            }
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        p: &tokens::Palette,
        active: &[SfId],
        editable: bool,
    ) -> Reply {
        let mut reply = Reply::Stay;
        ui.horizontal_wrapped(|ui| {
            if ui.link(&self.model).clicked() {
                if self.draft == self.original {
                    reply = Reply::Back;
                } else {
                    self.confirm_discard = true;
                }
            }
            ui.label("›");
            ui.strong(&self.draft.name);
            ui.separator();
            ui.add_enabled_ui(editable, |ui| {
                if let Err(e) = self.toolbar(ui) {
                    self.error = e;
                }
                if ui
                    .add_enabled(self.draft != self.original, egui::Button::new("Apply"))
                    .clicked()
                {
                    self.draft.renumber_ports();
                    match bd_sf_edit::plan(&self.model, self.handle, &self.original, &self.draft) {
                        Ok(plan) => {
                            self.error.clear();
                            reply = Reply::Apply(plan);
                        }
                        Err(e) => self.error = e,
                    }
                }
            });
        });
        if self.confirm_discard {
            ui.horizontal_wrapped(|ui| {
                ui.label("Leave without applying chart changes?");
                if ui.button("Keep editing").clicked() {
                    self.confirm_discard = false;
                }
                if ui.button("Discard changes").clicked() {
                    reply = Reply::Back;
                }
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        ui.separator();
        ui.horizontal_top(|ui| {
            let size = ui.available_size();
            ui.allocate_ui_with_layout(
                Vec2::new((size.x - 224.).max(32.), size.y),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    egui::ScrollArea::both()
                        .id_salt("chart_canvas")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add_enabled_ui(editable, |ui| self.canvas(ui, p, active));
                        });
                },
            );
            ui.vertical(|ui| {
                ui.set_width(208.);
                ui.add_enabled_ui(editable, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| self.inspector(ui));
                });
            });
        });
        reply
    }
}
