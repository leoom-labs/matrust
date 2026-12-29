//! Native Stateflow canvas and property inspector.
use super::{bd_edit::EditPlan, bd_sf_edit, tokens};
use crate::egui::{self, Pos2, Rect, Stroke, StrokeKind, Vec2};
use crate::theme::ThemedScrollArea;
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
    /// From the last frame, in chart coordinates: the part of the chart in
    /// view, and what is drawn there (states, junctions, arrows, labels).
    view: Rect,
    taken: Vec<Rect>,
    /// A new state or junction may lie outside the view: scroll to it.
    reveal: bool,
    /// Height of the properties under the list of objects in the last frame.
    below: f32,
    /// The object and the height with which the list was scrolled last.
    listed: (Option<SfId>, f32),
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
            view: Rect::ZERO,
            taken: Vec::new(),
            reveal: false,
            below: 0.,
            listed: (None, 0.),
        }
    }

    /// The first free place for a new object of `size` in the part of the chart
    /// in view: `first` from its corner, then in steps of `step`, up to
    /// `columns` side by side as long as there are free rows. Where nothing is
    /// free, the object goes below all others.
    fn free_place(&self, size: Vec2, first: Vec2, step: Vec2, columns: usize) -> Pos2 {
        /// The gap to every other object.
        const GAP: f32 = 16.;
        let count = |room: f32, first: f32, size: f32, step: f32| {
            ((room - first - size) / step).floor().max(0.) as usize + 1
        };
        let all = count(self.view.width(), first.x, size.x, step.x);
        let rows = count(self.view.height(), first.y, size.y, step.y);
        let near = all.min(columns);
        [0..near, near..all]
            .into_iter()
            .flat_map(|columns| {
                (0..rows).flat_map(move |j| columns.clone().map(move |i| (i as f32, j as f32)))
            })
            .map(|(i, j)| self.view.min.round() + first + Vec2::new(i * step.x, j * step.y))
            .find(|at| {
                let place = Rect::from_min_size(*at, size).expand(GAP - 1.);
                !self.taken.iter().any(|other| other.intersects(place))
            })
            .unwrap_or_else(|| {
                let bottom = self.taken.iter().map(|r| r.bottom()).fold(0., f32::max);
                egui::pos2(first.x, bottom.ceil() + step.y - size.y)
            })
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) -> Result<(), String> {
        if ui.button("+ State").clicked() {
            let size = Vec2::new(152., 88.);
            let at = self.free_place(size, Vec2::new(32., 48.), Vec2::new(192., 128.), 3);
            let c = &mut self.draft;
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
                position: [at.x, at.y, size.x, size.y].map(f64::from),
            })?);
            self.reveal = true;
        }
        if ui.button("+ Junction").clicked() {
            const RADIUS: f32 = 8.;
            let at = self.free_place(
                Vec2::splat(2. * RADIUS),
                Vec2::new(96., 176.),
                Vec2::splat(48.),
                usize::MAX,
            ) + Vec2::splat(RADIUS);
            self.selected = Some(self.draft.add_junction(SfJunction {
                id: 0,
                parent_id: None,
                kind: JunctionType::Connective,
                position: [at.x, at.y, RADIUS].map(f64::from),
            })?);
            self.reveal = true;
        }
        let c = &mut self.draft;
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

    /// The list of objects, as high as the properties below it leave in a panel
    /// of height `room`. Its bar shows when there are more; the chosen object
    /// is always in sight.
    fn objects(&mut self, ui: &mut egui::Ui, room: f32) {
        let c = &self.draft;
        ui.strong("Chart objects");
        let above = ui.cursor().top() - ui.min_rect().top();
        let height = (room - above - self.below - 1.).max(152.);
        let moved = self.listed != (self.selected, height);
        egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true])
            .id_salt("objects")
            .show_themed(ui, |ui| {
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
                    let row = ui.selectable_value(&mut self.selected, Some(id), text);
                    if moved && self.selected == Some(id) {
                        row.scroll_to_me(None);
                    }
                }
            });
        self.listed = (self.selected, height);
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.draft;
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
        self.view = rect
            .intersect(ui.clip_rect())
            .translate(-rect.min.to_vec2());
        let mut taken = Vec::new();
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
            let galley = painter.layout_no_wrap(edge.label_string.clone(), font.clone(), color);
            // Where the label stands: over this point, unless the arrow is
            // straight and the label has a place of its own beside it.
            let mut label = start;
            let mut beside = None;
            if dir.length_sq() < 1. {
                let from = dst.center_top();
                let pts = [
                    from,
                    from - Vec2::new(0., 24.),
                    dst.right_top() + Vec2::new(16., -24.),
                    dst.right_center() + Vec2::new(16., 0.),
                ];
                label = pts[1];
                taken.extend(pts.windows(2).map(|p| Rect::from_two_pos(p[0], p[1])));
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
                taken.extend([Rect::from_two_pos(a, bend), Rect::from_two_pos(bend, b)]);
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
                taken.push(Rect::from_two_pos(start, to));
                if src.is_none() {
                    // Clear of the dot.
                    label.y -= 4.;
                } else {
                    // The line begins at the edge of its state, not in the middle.
                    let from = src.map_or(start, |s| {
                        start
                            + dir * (0.5 * (s.width() / dir.x.abs()).min(s.height() / dir.y.abs()))
                    });
                    // Of two arrows between the same two objects the labels
                    // stand on both sides.
                    let second = self.draft.transitions.iter().any(|other| {
                        other.id < edge.id
                            && other.source == edge.destination
                            && other.destination == edge.source
                    });
                    beside = Some(beside_line(from, to, galley.size(), rect, second));
                }
            }

            let r = beside
                .unwrap_or_else(|| egui::Align2::CENTER_BOTTOM.anchor_size(label, galley.size()));
            painter.galley(r.min, galley, color);
            if !edge.label_string.is_empty() {
                taken.push(r);
            }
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
        taken.extend(nodes.values().copied());
        self.taken = taken
            .into_iter()
            .map(|r: Rect| r.translate(-rect.min.to_vec2()))
            .collect();
        if std::mem::take(&mut self.reveal)
            && let Some(new) = self.selected.and_then(|id| nodes.get(&id))
        {
            ui.scroll_to_rect(new.expand(16.), None);
        }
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
        // As far from the edge as the bar of the diagram.
        let margin = egui::Margin::symmetric(tokens::S as i8, 0);
        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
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
                        match bd_sf_edit::plan(
                            &self.model,
                            self.handle,
                            &self.original,
                            &self.draft,
                        ) {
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
        });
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
                        .show_themed(ui, |ui| {
                            ui.add_enabled_ui(editable, |ui| self.canvas(ui, p, active));
                        });
                },
            );
            ui.vertical(|ui| {
                ui.set_width(208.);
                ui.add_enabled_ui(editable, |ui| {
                    let room = ui.available_height();
                    egui::ScrollArea::vertical().show_themed(ui, |ui| {
                        self.objects(ui, room);
                        let top = ui.min_rect().bottom();
                        self.inspector(ui);
                        let below = ui.min_rect().bottom() - top;
                        if (below - self.below).abs() > 0.5 {
                            self.below = below;
                            ui.ctx().request_repaint();
                        }
                    });
                });
            });
        });
        reply
    }
}

/// The place of a label of `size` beside the middle of the line from `from` to
/// `to`: over a flat line, right of a steep one, and on the opposite side for
/// `other_side` or where the label would leave `area`.
fn beside_line(from: Pos2, to: Pos2, size: Vec2, area: Rect, other_side: bool) -> Rect {
    /// The gap between the line and the nearest corner of the label.
    const GAP: f32 = 4.;
    let along = (to - from).normalized();
    let mut side = Vec2::new(along.y, -along.x);
    let under_or_left = if along.x.abs() > along.y.abs() {
        side.y > 0.
    } else {
        side.x < 0.
    };
    if under_or_left {
        side = -side;
    }
    let far = 0.5 * (size.x * side.x.abs() + size.y * side.y.abs()) + GAP;
    let place = |side: Vec2| Rect::from_center_size(from + (to - from) * 0.5 + side * far, size);
    let [first, second] = if other_side {
        [-side, side]
    } else {
        [side, -side]
    }
    .map(place);
    if area.contains_rect(first) || !area.contains_rect(second) {
        first
    } else {
        second
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(c: &mut ChartModel, name: &str, position: [f64; 4]) -> SfId {
        c.add_state(SfState {
            id: 0,
            parent_id: None,
            label_string: name.into(),
            name: name.into(),
            decomposition: Decomposition::ExclusiveOr,
            execution_order: 0,
            position,
        })
        .unwrap()
    }

    fn arrow(c: &mut ChartModel, from: Option<SfId>, to: SfId, label: &str) -> SfId {
        c.add_transition(SfTransition {
            id: 0,
            parent_id: None,
            source: from,
            destination: Some(to),
            label_string: label.into(),
            execution_order: 0,
            source_o_clock: 0.,
            destination_o_clock: 0.,
            mid_point: [0.; 2],
            label_position: [0.; 4],
        })
        .unwrap()
    }

    /// Texts with their places and the part of the window they are drawn in.
    type Texts = Vec<(String, Rect, Rect)>;

    struct Host {
        ctx: egui::Context,
        size: Vec2,
        editor: Editor,
    }
    impl Host {
        fn new(size: Vec2, chart: &ChartModel) -> Self {
            Self {
                ctx: egui::Context::default(),
                size,
                editor: Editor::new("m", 1., chart),
            }
        }
        fn frame(&mut self, events: Vec<egui::Event>) -> Texts {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            };
            let editor = &mut self.editor;
            let out = self.ctx.run_ui(input, |root| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(root, |ui| {
                        let p = tokens::palette(ui.ctx());
                        editor.show(ui, p, &[], true);
                    });
            });
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((
                        t.galley.text().to_owned(),
                        t.galley.rect.translate(t.pos.to_vec2()),
                        s.clip_rect,
                    )),
                    _ => None,
                })
                .collect()
        }
        fn settled(&mut self) -> Texts {
            for _ in 0..5 {
                self.frame(vec![]);
            }
            self.frame(vec![])
        }
        fn click(&mut self, label: &str) {
            let at = place(&self.settled(), label).center();
            for pressed in [true, false] {
                self.frame(vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
            }
        }
    }

    fn place(texts: &Texts, label: &str) -> Rect {
        texts
            .iter()
            .find(|(text, ..)| text == label)
            .unwrap_or_else(|| panic!("{label} in {texts:?}"))
            .1
    }

    /// Fault 349: the line ran through the label of an arrow that is not level.
    #[test]
    fn the_label_of_a_steep_arrow_stands_beside_it() {
        let mut c = ChartModel::default();
        let stop = state(&mut c, "Stop", [100., 48., 152., 88.]);
        let back = state(&mut c, "Back", [100., 300., 152., 88.]);
        let drive = state(&mut c, "Drive", [400., 48., 152., 88.]);
        arrow(&mut c, Some(stop), back, "after(3,sec)");
        arrow(&mut c, Some(back), stop, "[u > 1]");
        arrow(&mut c, Some(drive), stop, "[left]");
        let mut host = Host::new(egui::vec2(1000., 700.), &c);
        let texts = host.settled();
        let state = place(&texts, "Stop").min - Vec2::splat(8.);
        let line = state.x + 76.;
        let down = place(&texts, "after(3,sec)");
        assert!(
            (3.0..12.).contains(&(down.left() - line)),
            "{down:?} at {line}"
        );
        // The arrow back runs on the same line and has its label on the left.
        let up = place(&texts, "[u > 1]");
        assert!(
            (3.0..12.).contains(&(line - up.right())),
            "{up:?} at {line}"
        );
        // Between the states, not between their middles.
        assert!(
            (down.center().y - (state.y + 88. + 82.)).abs() < 1.,
            "{down:?}"
        );
        // A level arrow keeps its label over the line.
        let level = place(&texts, "[left]");
        let lane = state.y + 88. + 44.;
        assert!(
            (0.0..4.).contains(&(lane - level.bottom())),
            "{level:?} at {lane}"
        );
    }

    #[test]
    fn a_label_keeps_clear_of_a_line_in_any_direction() {
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::splat(1000.));
        let size = egui::vec2(90., 18.);
        let middle = egui::pos2(500., 500.);
        for k in 0..24 {
            let (sin, cos) = (std::f32::consts::TAU * k as f32 / 24.).sin_cos();
            let half = 200. * Vec2::new(cos, sin);
            for other_side in [false, true] {
                let label = beside_line(middle - half, middle + half, size, area, other_side);
                let near = (0..=400)
                    .map(|i| label.distance_to_pos(middle - half + half * (i as f32 / 200.)))
                    .fold(f32::MAX, f32::min);
                assert!((3.9..5.).contains(&near), "{k} {other_side}: {near}");
            }
        }
        // At the right edge there is only room on the left.
        let [from, to] = [100., 400.].map(|y| egui::pos2(960., y));
        assert!(beside_line(from, to, size, area, false).right() < 960.);
    }

    /// Fault 350: the list ended after five rows, with room below it.
    #[test]
    fn the_list_of_chart_objects_uses_the_free_height_and_shows_the_chosen_one() {
        let mut c = ChartModel::default();
        let ids: Vec<_> = (0..12)
            .map(|k| {
                let (row, column) = (k / 4, k % 4);
                let at = [f64::from(column) * 170., f64::from(row) * 120., 152., 88.];
                state(&mut c, &format!("S{k}"), at)
            })
            .collect();
        let in_list = |texts: &Texts, k: usize| {
            texts
                .iter()
                .filter(|(text, place, _)| *text == format!("S{k}") && place.left() > 780.)
                .any(|(_, place, clip)| clip.contains_rect(place.shrink(1.)))
        };
        let mut host = Host::new(egui::vec2(1000., 700.), &c);
        let texts = host.settled();
        assert!((0..12).all(|k| in_list(&texts, k)), "{texts:?}");
        // A chosen object, with its properties, in a low window.
        host.size.y = 460.;
        for k in [11, 0, 6] {
            host.editor.selected = Some(ids[k]);
            let texts = host.settled();
            assert!(in_list(&texts, k), "{k}: {texts:?}");
            assert!((0..12).any(|k| !in_list(&texts, k)));
        }
    }

    /// Fault 351: the place of a new state came from the number of states.
    #[test]
    fn a_new_state_takes_a_free_place_in_view() {
        let rect = |s: &SfState| {
            let [x, y, w, h] = s.position.map(|v| v as f32);
            Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
        };
        let mut host = Host::new(egui::vec2(1000., 700.), &ChartModel::default());
        for _ in 0..3 {
            host.click("+ State");
        }
        let corners = |host: &Host| -> Vec<[f64; 2]> {
            let states = &host.editor.draft.states;
            states
                .iter()
                .map(|s| [s.position[0], s.position[1]])
                .collect()
        };
        assert_eq!(corners(&host), [[32., 48.], [224., 48.], [416., 48.]]);
        // One state gone, another one moved to where the next would come.
        host.editor.draft.states.remove(0);
        host.editor.draft.states[1].position = [40., 190., 152., 88.];
        for _ in 0..14 {
            host.click("+ State");
            host.click("+ Junction");
        }
        let states: Vec<_> = host.editor.draft.states.iter().map(rect).collect();
        assert_eq!(corners(&host)[2], [32., 48.]);
        for (i, a) in states.iter().enumerate() {
            assert!(states[..i].iter().all(|b| !a.intersects(*b)), "{states:?}");
        }
        for j in &host.editor.draft.junctions {
            let at = egui::pos2(j.position[0] as f32, j.position[1] as f32);
            assert!(states.iter().all(|s| s.distance_to_pos(at) > 8.), "{at:?}");
        }
        // The last one has no free place in view: it is scrolled to.
        let view = host.editor.view;
        assert!(view.top() > 0. && view.contains_rect(*states.last().unwrap()));
    }

    /// Fault 359: the path began at the very edge of the window.
    #[test]
    fn the_path_of_the_chart_window_has_a_margin() {
        let mut host = Host::new(egui::vec2(1000., 700.), &ChartModel::default());
        assert_eq!(place(&host.settled(), "m").left(), tokens::S);
    }
}
