//! One blocking pointer request, shared by root and detached figure viewports.
use eframe::egui;
use egui_plot::PlotTransform;
use matrust::engine::{DialogReply, FigurePointerMode, FigurePointerRequest, MAX_FIGURE_POINTS};
use matrust::plot::{Axes, AxisTransform};
use std::sync::{Arc, Mutex, mpsc::Sender};

#[derive(Clone, Default)]
pub(super) struct Pointer(pub Arc<Mutex<Option<Pending>>>, pub Arc<Mutex<Interaction>>);
pub(super) struct Pending {
    request: FigurePointerRequest,
    reply: Sender<DialogReply>,
    points: Vec<[f64; 3]>,
    control_picks: Vec<(usize, [f64; 3])>,
    frame: Option<(egui::ViewportId, u64)>,
    dragging: bool,
}
fn key() -> egui::Id {
    egui::Id::new("blocking_figure_pointer")
}
impl Pointer {
    pub fn begin(&self, request: FigurePointerRequest, reply: Sender<DialogReply>) {
        let mut slot = self.0.lock().unwrap();
        if let Some(old) = slot.take() {
            let _ = old.reply.send(DialogReply::Cancelled);
        }
        {
            let mut interaction = self.1.lock().unwrap();
            interaction.waiting = matches!(
                request.mode,
                FigurePointerMode::Wait { .. } | FigurePointerMode::ControlPoint { .. }
            );
            interaction.pressed = None;
            interaction.last_click = None;
        }
        let anchor = match request.mode {
            FigurePointerMode::DrawFrom { start, .. } => Some(start),
            _ => None,
        };
        *slot = Some(Pending {
            request,
            reply,
            points: anchor.map(|p| vec![[p[0], p[1], 1.]]).unwrap_or_default(),
            control_picks: Vec::new(),
            frame: None,
            dragging: anchor.is_some(),
        });
    }
    pub fn clear(&self) {
        let pending = self.0.lock().unwrap().take();
        if let Some(old) = pending {
            let _ = old.reply.send(DialogReply::Cancelled);
        }
        let mut interaction = self.1.lock().unwrap();
        if interaction.waiting {
            interaction.waiting = false;
            interaction.drag = None;
            interaction.queue.clear();
            interaction.menu = None;
        }
    }
    pub fn install(&self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp(key(), self.clone()));
    }
}
fn state(ctx: &egui::Context) -> Option<Pointer> {
    ctx.data(|d| d.get_temp(key()))
}
fn matches_request_axes(
    request: &FigurePointerRequest,
    axes: &matrust::ObjectIdentity,
) -> Option<u8> {
    if request.axes.same_object(axes) {
        Some(0)
    } else if matches!(
        &request.mode,
        FigurePointerMode::ControlPoint { fixed_axes } if fixed_axes.same_object(axes)
    ) {
        Some(1)
    } else {
        None
    }
}
pub(super) fn active(ctx: &egui::Context, axes: &Axes) -> bool {
    state(ctx).is_some_and(|s| {
        let dragging =
            s.1.lock()
                .unwrap()
                .drag
                .as_ref()
                .is_some_and(|d| d.axes.same_object(&axes.identity));
        let pending =
            s.0.lock()
                .unwrap()
                .as_ref()
                .is_some_and(|p| matches_request_axes(&p.request, &axes.identity).is_some());
        dragging || pending
    })
}

pub(super) fn active_in_figure(ctx: &egui::Context, figure: &matrust::plot::Figure) -> bool {
    state(ctx).is_some_and(|s| {
        s.0.lock().unwrap().as_ref().is_some_and(|p| {
            figure
                .all_axes()
                .any(|(_, axes)| matches_request_axes(&p.request, &axes.identity).is_some())
        })
    })
}

/// The two images paint separately. Reply once, in input order, after both
/// have had a chance to map the presses with their own plot transforms.
pub(super) fn finish_control_points(ctx: &egui::Context, figure: u32) {
    if !ctx.input(|i| i.pointer.any_pressed()) {
        return;
    }
    let Some(shared) = state(ctx) else {
        return;
    };
    let pass = (ctx.viewport_id(), ctx.cumulative_pass_nr());
    let mut slot = shared.0.lock().unwrap();
    let Some(mut pending) = slot.take_if(|p| {
        p.request.figure == figure && p.frame == Some(pass) && !p.control_picks.is_empty()
    }) else {
        return;
    };
    drop(slot);
    pending.control_picks.sort_by_key(|&(index, _)| index);
    pending.control_picks.dedup_by_key(|(index, _)| *index);
    let points = pending.control_picks.into_iter().map(|(_, p)| p).collect();
    let _ = pending.reply.send(DialogReply::FigurePoints(points));
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

/// Called only for the requested axes, using exactly the transform used to
/// paint the image. PlotTransform already incorporates XDir and YDir.
pub(super) fn hook(
    ui: &mut egui::Ui,
    axes: &Axes,
    transforms: [AxisTransform; 2],
    plot: &PlotTransform,
    areas: [egui::Rect; 2],
) {
    let Some(shared) = state(ui.ctx()) else {
        return;
    };
    #[cfg(test)]
    {
        let pending = shared.0.lock().unwrap().is_some();
        let enabled = shared.1.lock().unwrap().enabled;
        if pending || enabled {
            ui.ctx().data_mut(|d| {
                d.insert_temp(egui::Id::new("figure_pointer_transform"), *plot);
                let key = egui::Id::new("figure_pointer_axes");
                let mut axes_transforms = d
                    .get_temp::<Vec<(matrust::ObjectIdentity, PlotTransform)>>(key)
                    .unwrap_or_default();
                if let Some((_, transform)) = axes_transforms
                    .iter_mut()
                    .find(|(id, _)| id.same_object(&axes.identity))
                {
                    *transform = *plot;
                } else {
                    axes_transforms.push((axes.identity.clone(), *plot));
                }
                d.insert_temp(key, axes_transforms);
                d.insert_temp(egui::Id::new("figure_pointer_canvas"), areas[0]);
            });
        }
    }
    let mut slot = shared.0.lock().unwrap();
    let Some(pending) = slot.as_mut() else {
        drop(slot);
        idle_hook(ui, axes, transforms, plot, &shared, areas);
        return;
    };
    let Some(side) = matches_request_axes(&pending.request, &axes.identity) else {
        return;
    };
    if ui.input(|i| i.viewport().close_requested()) {
        let pending = slot.take().unwrap();
        let _ = pending.reply.send(DialogReply::RoiFigureClosed);
        drop(slot);
        shared.clear();
        ui.ctx().request_repaint();
        return;
    }
    if matches!(pending.request.mode, FigurePointerMode::ControlPoint { .. }) {
        let pass = (ui.ctx().viewport_id(), ui.ctx().cumulative_pass_nr());
        #[cfg(test)]
        ui.ctx().data_mut(|d| {
            d.insert_temp(egui::Id::new(("cpselect", pass.0, side)), *plot);
        });
        if pending.frame != Some(pass) {
            pending.frame = Some(pass);
            pending.control_picks.clear();
        }
        let rect = *plot.frame();
        if ui.rect_contains_pointer(rect) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        ui.input(|input| {
            for (index, ev) in input.events.iter().enumerate() {
                if pending.control_picks.len() >= MAX_FIGURE_POINTS {
                    break;
                }
                if let egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } = *ev
                    && rect.contains(pos)
                    && axes
                        .extras
                        .rois
                        .iter()
                        .rev()
                        .all(|r| hit(r, pos, transforms, plot).is_none())
                {
                    let p = plot.value_from_position(pos);
                    let xy = [transforms[0].inverse(p.x), transforms[1].inverse(p.y)];
                    if xy[0].is_finite() && xy[1].is_finite() {
                        pending
                            .control_picks
                            .push((index, [xy[0], xy[1], f64::from(side)]));
                    }
                }
            }
        });
        if !pending.control_picks.is_empty() {
            return;
        }
        let reply = pending.reply.clone();
        drop(slot);
        shared.1.lock().unwrap().enabled = true;
        idle_hook(ui, axes, transforms, plot, &shared, areas);
        let actions: Vec<_> = shared.1.lock().unwrap().queue.drain(..).collect();
        let closed = ui.input(|i| i.viewport().close_requested());
        let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if closed || cancelled || !actions.is_empty() {
            let answer = if closed {
                DialogReply::RoiFigureClosed
            } else if cancelled {
                DialogReply::Cancelled
            } else {
                DialogReply::RoiActions(actions)
            };
            let _ = reply.send(answer);
            *shared.0.lock().unwrap() = None;
            ui.ctx().request_repaint();
        }
        return;
    }
    if matches!(pending.request.mode, FigurePointerMode::Wait { .. }) {
        let reply = pending.reply.clone();
        drop(slot);
        shared.1.lock().unwrap().enabled = true;
        idle_hook(ui, axes, transforms, plot, &shared, areas);
        let actions: Vec<_> = shared.1.lock().unwrap().queue.drain(..).collect();
        let closed = ui.input(|i| i.viewport().close_requested());
        let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if closed || cancelled || !actions.is_empty() {
            let answer = if closed {
                DialogReply::RoiFigureClosed
            } else if cancelled {
                DialogReply::Cancelled
            } else {
                DialogReply::RoiActions(actions)
            };
            let _ = reply.send(answer);
            *shared.0.lock().unwrap() = None;
        }
        return;
    }
    let frame = (ui.ctx().viewport_id(), ui.ctx().cumulative_frame_nr());
    if pending.frame == Some(frame) {
        return;
    }
    pending.frame = Some(frame);
    let rect = *plot.frame();
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(egui::Id::new("figure_pointer_transform"), *plot));
    let pos = ui.input(|i| i.pointer.hover_pos());
    let inside = ui.rect_contains_pointer(rect);
    if inside {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let mut answer = None;
    let events = ui.input(|i| i.events.clone());
    for event in events {
        if pending.request.mode == FigurePointerMode::Pixels {
            answer = draw_event(
                pending,
                matrust::plot::RoiShape::Polyline,
                &event,
                rect,
                plot,
                transforms,
                ui,
            );
            if answer.is_some() {
                break;
            }
            continue;
        }
        if let FigurePointerMode::Draw { shape } | FigurePointerMode::DrawFrom { shape, .. } =
            pending.request.mode
        {
            answer = draw_event(pending, shape, &event, rect, plot, transforms, ui);
            if answer.is_some() {
                break;
            }
            continue;
        }
        let button_press = matches!(pending.request.mode, FigurePointerMode::ButtonPress);
        let sample = match event {
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            } => {
                answer = Some(DialogReply::Cancelled);
                break;
            }
            egui::Event::Key {
                key: egui::Key::Enter,
                pressed: true,
                ..
            } if !button_press => {
                answer = Some(DialogReply::FigurePoints(std::mem::take(
                    &mut pending.points,
                )));
                break;
            }
            egui::Event::PointerButton {
                pos,
                button,
                pressed: true,
                ..
            } if rect.contains(pos) && inside => {
                let code = match button {
                    egui::PointerButton::Primary => 1.,
                    egui::PointerButton::Middle => 2.,
                    egui::PointerButton::Secondary => 3.,
                    _ => continue,
                };
                Some((pos, if button_press { 0. } else { code }))
            }
            egui::Event::Text(text) if inside && !button_press => {
                // Text events preserve case, modifiers and Unicode. Key events
                // for printable keys are deliberately not counted a second time.
                for ch in text.chars() {
                    let point = plot.value_from_position(pos.unwrap());
                    pending.points.push([
                        transforms[0].inverse(point.x),
                        transforms[1].inverse(point.y),
                        ch as u32 as f64,
                    ]);
                    if complete(pending) {
                        break;
                    }
                }
                None
            }
            egui::Event::Key {
                pressed: true,
                repeat: false,
                ..
            } if inside && button_press => Some((pos.unwrap(), 1.)),
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                ..
            } if inside => {
                let code = match key {
                    egui::Key::Tab => 9.,
                    egui::Key::Backspace => 8.,
                    egui::Key::Delete => 127.,
                    _ => continue,
                };
                Some((pos.unwrap(), code))
            }
            _ => None,
        };
        if let Some((pos, code)) = sample {
            let point = plot.value_from_position(pos);
            let point = [
                transforms[0].inverse(point.x),
                transforms[1].inverse(point.y),
                code,
            ];
            if point.iter().all(|v| v.is_finite()) {
                pending.points.push(point);
            }
        }
        if complete(pending) {
            answer = Some(DialogReply::FigurePoints(std::mem::take(
                &mut pending.points,
            )));
            break;
        }
    }
    preview(ui, pending, pos, transforms, plot);
    if let Some(answer) = answer {
        let _ = pending.reply.send(answer);
        *slot = None;
        ui.ctx().request_repaint();
    }
}
fn complete(p: &Pending) -> bool {
    let n = match p.request.mode {
        FigurePointerMode::Points { count } => count.unwrap_or(MAX_FIGURE_POINTS),
        FigurePointerMode::ButtonPress => 1,
        FigurePointerMode::Pixels => MAX_FIGURE_POINTS,
        FigurePointerMode::Draw { .. } | FigurePointerMode::DrawFrom { .. } => {
            matrust::plot::MAX_ROI_POINTS
        }
        FigurePointerMode::Wait { .. } | FigurePointerMode::ControlPoint { .. } => usize::MAX,
    };
    p.points.len() >= n
}

fn draw_event(
    p: &mut Pending,
    shape: matrust::plot::RoiShape,
    event: &egui::Event,
    rect: egui::Rect,
    plot: &PlotTransform,
    transforms: [AxisTransform; 2],
    ui: &egui::Ui,
) -> Option<DialogReply> {
    use matrust::plot::RoiShape::*;
    let list = matches!(shape, Polygon | Polyline);
    let trace = matches!(shape, Freehand | AssistedFreehand);
    let convert = |pos| {
        let q = plot.value_from_position(pos);
        [transforms[0].inverse(q.x), transforms[1].inverse(q.y), 1.]
    };
    let mut done = false;
    match event {
        egui::Event::Key {
            key: egui::Key::Escape,
            pressed: true,
            ..
        } => return Some(DialogReply::Cancelled),
        egui::Event::Key {
            key: egui::Key::Enter,
            pressed: true,
            ..
        } if list => done = true,
        egui::Event::Key {
            key: egui::Key::Backspace | egui::Key::Delete,
            pressed: true,
            ..
        } if list => {
            p.points.pop();
        }
        egui::Event::PointerButton {
            pos,
            button,
            pressed: false,
            modifiers,
        } if p.request.mode == FigurePointerMode::Pixels
            && (*button == egui::PointerButton::Secondary || modifiers.shift)
            && rect.contains(*pos)
            && ui.rect_contains_pointer(rect) =>
        {
            p.points.push(convert(*pos));
            done = true;
        }
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            ..
        } if !list && rect.contains(*pos) && ui.rect_contains_pointer(rect) => {
            if !matches!(p.request.mode, FigurePointerMode::DrawFrom { .. }) {
                p.points.clear();
                p.points.push(convert(*pos));
            }
            p.dragging = true;
            done = matches!(shape, Point | Crosshair);
        }
        egui::Event::PointerMoved(pos) if trace && p.dragging => {
            let q = convert(*pos);
            if p.points.last() != Some(&q) {
                p.points.push(q);
            }
        }
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            ..
        } => {
            if list && rect.contains(*pos) && ui.rect_contains_pointer(rect) {
                let q = convert(*pos);
                // egui can label a double-click after a recently placed vertex
                // as a triple-click. Both finish the path.
                let double = ui.input(|i| {
                    i.pointer
                        .button_double_clicked(egui::PointerButton::Primary)
                        || i.pointer
                            .button_triple_clicked(egui::PointerButton::Primary)
                });
                if !double
                    || p.points
                        .last()
                        .is_none_or(|last| (last[0] - q[0]).abs() + (last[1] - q[1]).abs() > 1e-10)
                {
                    p.points.push(q);
                }
                done = double;
            } else if p.dragging {
                p.points.push(convert(*pos));
                p.dragging = false;
                done = true;
            }
        }
        _ => {}
    }
    if p.points
        .iter()
        .rev()
        .take(1)
        .flatten()
        .any(|x| !x.is_finite())
    {
        return Some(DialogReply::Failed(
            "pointer coordinates are outside the finite axes range".into(),
        ));
    }
    if p.points.len() >= matrust::plot::MAX_ROI_POINTS {
        done = true;
    }
    done.then(|| DialogReply::FigurePoints(std::mem::take(&mut p.points)))
}

fn preview(
    ui: &egui::Ui,
    p: &Pending,
    pos: Option<egui::Pos2>,
    transforms: [AxisTransform; 2],
    plot: &PlotTransform,
) {
    let shape = match p.request.mode {
        FigurePointerMode::Draw { shape } | FigurePointerMode::DrawFrom { shape, .. } => shape,
        FigurePointerMode::Pixels => matrust::plot::RoiShape::Point,
        _ => return,
    };
    let Some(first) = p.points.first() else {
        return;
    };
    let screen = |q: &[f64; 3]| {
        plot.position_from_point(&egui_plot::PlotPoint::new(
            transforms[0].forward(q[0]),
            transforms[1].forward(q[1]),
        ))
    };
    let a = screen(first);
    let b = pos.unwrap_or(a);
    let painter = ui.painter().with_clip_rect(*plot.frame());
    let stroke = egui::Stroke::new(1.5, ui.visuals().selection.stroke.color);
    use matrust::plot::RoiShape::*;
    match shape {
        Point if p.request.mode == FigurePointerMode::Pixels => {
            for q in &p.points {
                painter.circle_stroke(screen(q), 4., stroke);
            }
        }
        Rectangle | Ellipse => {
            painter.rect_stroke(
                egui::Rect::from_two_pos(a, b),
                0.,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Circle => {
            painter.circle_stroke(a, a.distance(b), stroke);
        }
        _ => {
            let mut points: Vec<_> = p.points.iter().map(screen).collect();
            points.push(b);
            painter.add(egui::Shape::line(points, stroke));
        }
    }
}

// Idle edits use the same pointer installation and axes transform as blocking
// requests. This queue is drained into ordinary worker jobs by Workspace.
use matrust::engine::{
    RoiAction, RoiActionKind, RoiGeometry, RoiPart, roi_drag, roi_flag, roi_handles,
    roi_interactions,
};
use matrust::plot::{RoiObject, RoiShape};
#[derive(Default)]
pub(super) struct Interaction {
    policies: Vec<matrust::engine::FigurePointerPolicy>,
    buttons: std::collections::VecDeque<matrust::engine::FigureButtonEvent>,
    pressed: Option<ButtonPress>,
    single_axes: Vec<matrust::ObjectIdentity>,
    last_click: Option<(egui::ViewportId, egui::Pos2, egui::PointerButton, f64)>,
    enabled: bool,
    waiting: bool,
    drag: Option<Drag>,
    queue: std::collections::VecDeque<RoiAction>,
    frames: Vec<(egui::ViewportId, u64, matrust::ObjectIdentity)>,
    menu: Option<(matrust::ObjectIdentity, RoiObject, egui::Pos2)>,
}
struct ButtonPress {
    axes: matrust::ObjectIdentity,
    button: egui::PointerButton,
    plot: PlotTransform,
    transforms: [AxisTransform; 2],
    canvas: egui::Rect,
}
struct Drag {
    axes: matrust::ObjectIdentity,
    roi: RoiObject,
    part: RoiPart,
    selected_part: &'static str,
    start: [f64; 2],
    anchor: [f64; 2],
    screen: egui::Pos2,
    // Worker publication can change the plot's layout between pointer samples.
    // Keep one data mapping for the entire gesture.
    plot: PlotTransform,
    transforms: [AxisTransform; 2],
    limits: [[f64; 2]; 2],
    moved: bool,
    last: RoiGeometry,
}
pub(super) fn configure(
    ctx: &egui::Context,
    enabled: bool,
    policies: Option<Vec<matrust::engine::FigurePointerPolicy>>,
    figures: &std::collections::BTreeMap<u32, matrust::plot::Figure>,
) {
    if let Some(s) = state(ctx) {
        // Engine-side close/delete can remove the axes before another paint hook.
        // Match identity too, so reusing the figure number cannot strand a request.
        let mut slot = s.0.lock().unwrap();
        if slot.as_ref().is_some_and(|p| {
            !figures.get(&p.request.figure).is_some_and(|f| {
                f.all_axes()
                    .any(|(_, a)| a.identity.same_object(&p.request.axes))
            })
        }) {
            let pending = slot.take().unwrap();
            let _ = pending.reply.send(DialogReply::RoiFigureClosed);
            drop(slot);
            s.clear();
        } else {
            drop(slot);
        }
        let mut interaction = s.1.lock().unwrap();
        interaction.enabled = enabled;
        interaction.single_axes = figures
            .values()
            .filter(|f| f.all_axes().count() == 1)
            .map(|f| f.axes.identity.clone())
            .collect();
        if let Some(policies) = policies {
            interaction.policies = policies;
        }
    }
}
pub(super) fn take_actions(ctx: &egui::Context) -> Vec<RoiAction> {
    state(ctx)
        .map(|s| s.1.lock().unwrap().queue.drain(..).collect())
        .unwrap_or_default()
}
fn enqueue(s: &mut Interaction, action: RoiAction) {
    // Replace only consecutive moving samples of the same gesture. Terminal
    // events and clicks retain ordering, and the queue has a hard bound.
    if matches!(
        action.kind,
        RoiActionKind::Move {
            finished: false,
            ..
        }
    ) && let Some(last) = s.queue.back_mut()
        && last.object.same_object(&action.object)
        && matches!(
            last.kind,
            RoiActionKind::Move {
                finished: false,
                ..
            }
        )
    {
        *last = action;
        return;
    }
    if s.queue.len() < 32 {
        s.queue.push_back(action);
    }
}
fn hit(
    r: &RoiObject,
    pos: egui::Pos2,
    transforms: [AxisTransform; 2],
    plot: &PlotTransform,
) -> Option<(RoiPart, &'static str)> {
    if !r.visible || !r.is_defined() || r.shape == RoiShape::Cuboid || roi_interactions(r) == "none"
    {
        return None;
    }
    let screen = |p: [f64; 2]| {
        plot.position_from_point(&egui_plot::PlotPoint::new(
            transforms[0].forward(p[0]),
            transforms[1].forward(p[1]),
        ))
    };
    let handles = roi_handles(r);
    for (i, p) in handles.iter().enumerate() {
        if screen(*p).distance(pos) <= 7. {
            let part = if roi_interactions(r) == "translate"
                || matches!(r.shape, RoiShape::Point | RoiShape::Crosshair)
            {
                RoiPart::Body
            } else {
                RoiPart::Vertex(i)
            };
            return Some((part, "marker"));
        }
    }
    let vertices = r.vertices();
    let closed = !r.is_open_path()
        && !matches!(
            r.shape,
            RoiShape::Line | RoiShape::Point | RoiShape::Crosshair
        );
    for i in 0..vertices.len().saturating_sub(usize::from(!closed)) {
        let a = screen(vertices[i]);
        let b = screen(vertices[(i + 1) % vertices.len()]);
        let v = b - a;
        let t = if v.length_sq() > 0. {
            ((pos - a).dot(v) / v.length_sq()).clamp(0., 1.)
        } else {
            0.
        };
        if (a + t * v).distance(pos) <= 6. {
            return Some((
                if r.shape == RoiShape::Rectangle && roi_interactions(r) != "translate" {
                    RoiPart::Edge(i)
                } else {
                    RoiPart::Body
                },
                "edge",
            ));
        }
    }
    if !closed || !roi_flag(r, "faceselectable", true) {
        return None;
    }
    let p = plot.value_from_position(pos);
    let p = [transforms[0].inverse(p.x), transforms[1].inverse(p.y)];
    if let Some(region) = r.region() {
        return region.contains(p).then_some((RoiPart::Body, "face"));
    }
    let mut inside = false;
    for i in 0..vertices.len() {
        let a = vertices[i];
        let b = vertices[(i + 1) % vertices.len()];
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    inside.then_some((RoiPart::Body, "face"))
}
fn idle_hook(
    ui: &mut egui::Ui,
    axes: &Axes,
    transforms: [AxisTransform; 2],
    plot: &PlotTransform,
    shared: &Pointer,
    areas: [egui::Rect; 2],
) {
    let mut s = shared.1.lock().unwrap();
    let frame = (ui.ctx().viewport_id(), ui.ctx().cumulative_frame_nr());
    s.frames.retain(|(v, f, _)| *v != frame.0 || *f == frame.1);
    if s.frames
        .iter()
        .any(|(v, f, a)| (*v, *f) == frame && a.same_object(&axes.identity))
    {
        return;
    }
    s.frames.push((frame.0, frame.1, axes.identity.clone()));
    button_hook(ui, axes, transforms, plot, areas, &mut s);
    if axes.is_3d() || axes.frame_hidden {
        return;
    }
    let rect = *plot.frame();
    let convert = |pos| {
        let q = plot.value_from_position(pos);
        [transforms[0].inverse(q.x), transforms[1].inverse(q.y)]
    };
    let lo = convert(rect.left_bottom());
    let hi = convert(rect.right_top());
    let limits = std::array::from_fn(|a| [lo[a].min(hi[a]), lo[a].max(hi[a])]);
    let hover = ui.input(|i| i.pointer.hover_pos());
    if s.enabled || s.drag.is_some() {
        for r in &axes.extras.rois {
            if r.selected
                && r.visible
                && roi_interactions(r) != "none"
                && roi_interactions(r) != "translate"
            {
                for p in roi_handles(r) {
                    let p = plot.position_from_point(&egui_plot::PlotPoint::new(
                        transforms[0].forward(p[0]),
                        transforms[1].forward(p[1]),
                    ));
                    ui.painter().with_clip_rect(rect).circle_filled(
                        p,
                        3.,
                        ui.visuals().selection.bg_fill,
                    );
                }
            }
        }
        if hover.is_some_and(|p| {
            rect.contains(p)
                && axes
                    .extras
                    .rois
                    .iter()
                    .rev()
                    .any(|r| hit(r, p, transforms, plot).is_some())
        }) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }
    // One movement sample per repaint, even if the OS supplies many events.
    let events = ui.input(|i| i.events.clone());
    let mut moved_to = None;
    let mut release = None;
    for ev in events {
        match ev {
            egui::Event::PointerButton {
                pos,
                button,
                pressed: true,
                ..
            } if s.enabled
                && s.queue.len() < 28
                && rect.contains(pos)
                && ui.rect_contains_pointer(rect) =>
            {
                if let Some((r, (part, selected_part))) = axes
                    .extras
                    .rois
                    .iter()
                    .rev()
                    .find_map(|r| hit(r, pos, transforms, plot).map(|h| (r, h)))
                {
                    if button == egui::PointerButton::Primary {
                        let start = convert(pos);
                        let anchor = match part {
                            RoiPart::Body => start,
                            RoiPart::Vertex(i) => roi_handles(r)[i],
                            RoiPart::Edge(i) => {
                                let v = r.vertices();
                                let a = v[i];
                                let b = v[(i + 1) % v.len()];
                                [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.]
                            }
                        };
                        s.drag = Some(Drag {
                            axes: axes.identity.clone(),
                            roi: r.clone(),
                            part,
                            selected_part,
                            start,
                            anchor,
                            screen: pos,
                            plot: *plot,
                            transforms,
                            limits,
                            moved: false,
                            last: RoiGeometry::of(r),
                        });
                    } else if button == egui::PointerButton::Secondary {
                        enqueue(
                            &mut s,
                            RoiAction {
                                axes: axes.identity.clone(),
                                object: r.identity.clone(),
                                kind: RoiActionKind::Click {
                                    selection: "right".into(),
                                    part: selected_part.into(),
                                },
                            },
                        );
                        s.menu = Some((axes.identity.clone(), r.clone(), pos));
                    }
                }
            }
            egui::Event::PointerMoved(pos) => moved_to = Some(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            } => {
                moved_to = Some(pos);
                release = Some(modifiers);
            }
            egui::Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            } => {
                s.drag = None;
                s.menu = None;
            }
            egui::Event::Key {
                key: egui::Key::Delete,
                pressed: true,
                ..
            } if s.enabled
                && ui.rect_contains_pointer(rect)
                && !ui.ctx().egui_wants_keyboard_input() =>
            {
                for r in axes.extras.rois.iter().filter(|r| {
                    r.selected
                        && r.visible
                        && roi_flag(r, "deletable", true)
                        && roi_interactions(r) != "none"
                }) {
                    enqueue(
                        &mut s,
                        RoiAction {
                            axes: axes.identity.clone(),
                            object: r.identity.clone(),
                            kind: RoiActionKind::Delete,
                        },
                    );
                }
            }
            _ => {}
        }
    }
    if s.drag
        .as_ref()
        .is_some_and(|d| d.axes.same_object(&axes.identity))
    {
        let mut d = s.drag.take().unwrap();
        if let Some(pos) = moved_to {
            d.moved |= pos.distance(d.screen) > 3.;
            if d.moved {
                let q = d.plot.value_from_position(pos);
                let end = [
                    d.anchor[0] + d.transforms[0].inverse(q.x) - d.start[0],
                    d.anchor[1] + d.transforms[1].inverse(q.y) - d.start[1],
                ];
                if let Some(current) = roi_drag(&d.roi, d.part, d.start, end, d.limits)
                    && current != d.last
                {
                    enqueue(
                        &mut s,
                        RoiAction {
                            axes: d.axes.clone(),
                            object: d.roi.identity.clone(),
                            kind: RoiActionKind::Move {
                                initial: RoiGeometry::of(&d.roi),
                                current: current.clone(),
                                reshape: d.part != RoiPart::Body,
                                finished: false,
                            },
                        },
                    );
                    d.last = current;
                }
            }
        }
        if let Some(modifiers) = release {
            let kind = if d.moved {
                RoiActionKind::Move {
                    initial: RoiGeometry::of(&d.roi),
                    current: d.last,
                    reshape: d.part != RoiPart::Body,
                    finished: true,
                }
            } else {
                let double = ui.input(|i| {
                    i.pointer
                        .button_double_clicked(egui::PointerButton::Primary)
                        || i.pointer
                            .button_triple_clicked(egui::PointerButton::Primary)
                });
                RoiActionKind::Click {
                    selection: if double {
                        "double"
                    } else if modifiers.ctrl {
                        "ctrl"
                    } else if modifiers.shift {
                        "shift"
                    } else {
                        "left"
                    }
                    .into(),
                    part: d.selected_part.into(),
                }
            };
            enqueue(
                &mut s,
                RoiAction {
                    axes: d.axes,
                    object: d.roi.identity,
                    kind,
                },
            );
        } else {
            s.drag = Some(d);
        }
    }
    if let Some((a, r, pos)) = s.menu.clone()
        && a.same_object(&axes.identity)
    {
        egui::Area::new(egui::Id::new("roi_context_menu"))
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    let delete = ui.add_enabled(
                        roi_flag(&r, "deletable", true),
                        egui::Button::new("Delete ROI"),
                    );
                    #[cfg(test)]
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(egui::Id::new("roi_delete_button"), delete.rect)
                    });
                    if delete.clicked() {
                        enqueue(
                            &mut s,
                            RoiAction {
                                axes: a,
                                object: r.identity,
                                kind: RoiActionKind::Delete,
                            },
                        );
                        s.menu = None;
                    }
                });
            });
    }
    if !s.queue.is_empty() {
        ui.ctx().request_repaint();
        // Detached views share this queue; the root owns worker submission.
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    }
}

pub(super) fn take_buttons(ctx: &egui::Context) -> Vec<matrust::engine::FigureButtonEvent> {
    state(ctx)
        .map(|s| s.1.lock().unwrap().buttons.drain(..).collect())
        .unwrap_or_default()
}
fn button_hook(
    ui: &egui::Ui,
    axes: &Axes,
    transforms: [AxisTransform; 2],
    plot: &PlotTransform,
    areas: [egui::Rect; 2],
    s: &mut Interaction,
) {
    use matrust::engine::{FigureButtonEvent, FigureButtonPhase};
    if s.waiting {
        return;
    }
    let Some(policy) = s
        .policies
        .iter()
        .find(|p| p.axes.same_object(&axes.identity))
    else {
        return;
    };
    let rect = *plot.frame();
    let [canvas, panel] = areas;
    let hit_rect = if s.single_axes.iter().any(|a| a.same_object(&axes.identity)) {
        canvas
    } else {
        panel.intersect(ui.clip_rect())
    };
    let viewport = ui.ctx().viewport_id();
    let time = ui.input(|i| i.time);
    let mut motion = None;
    let events = ui.input(|i| i.events.clone());
    for event in events {
        let mut mapping = (*plot, transforms, canvas);
        let (pos, button, phase, selection) =
            match event {
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } if matches!(
                    button,
                    egui::PointerButton::Primary
                        | egui::PointerButton::Middle
                        | egui::PointerButton::Secondary
                ) =>
                {
                    if pressed {
                        if !hit_rect.contains(pos)
                            || !ui.ctx().rect_contains_pointer(ui.layer_id(), hit_rect)
                        {
                            continue;
                        }
                        let double = s.last_click.is_some_and(|(v, p, b, t)| {
                            v == viewport && b == button && p.distance(pos) <= 6. && time - t <= 0.3
                        });
                        s.last_click = Some((viewport, pos, button, time));
                        s.pressed = Some(ButtonPress {
                            axes: axes.identity.clone(),
                            button,
                            plot: *plot,
                            transforms,
                            canvas,
                        });
                        let selection = if double {
                            "open"
                        } else if button == egui::PointerButton::Secondary
                            || (button == egui::PointerButton::Primary && modifiers.ctrl)
                        {
                            "alt"
                        } else if button == egui::PointerButton::Middle || modifiers.shift {
                            "extend"
                        } else {
                            "normal"
                        };
                        (pos, button, FigureButtonPhase::Down, selection)
                    } else {
                        if !s.pressed.as_ref().is_some_and(|p| {
                            p.axes.same_object(&axes.identity) && p.button == button
                        }) {
                            continue;
                        }
                        let press = s.pressed.take().unwrap();
                        mapping = (press.plot, press.transforms, press.canvas);
                        (pos, button, FigureButtonPhase::Up, "normal")
                    }
                }
                egui::Event::PointerMoved(pos)
                    if policy.motion
                        && hit_rect.contains(pos)
                        && ui.ctx().rect_contains_pointer(ui.layer_id(), hit_rect) =>
                {
                    motion = Some(pos);
                    continue;
                }
                _ => continue,
            };
        let roi = axes
            .extras
            .rois
            .iter()
            .rev()
            .any(|r| hit(r, pos, transforms, plot).is_some());
        let pick = if phase == FigureButtonPhase::Down
            && !roi
            && !axes.frame_hidden
            && !axes.is_3d()
            && rect.contains(pos)
        {
            let q = plot.value_from_position(pos);
            let a = plot.value_from_position(rect.left_top());
            let b = plot.value_from_position(rect.right_bottom());
            Some(matrust::engine::FigurePointerPick {
                transforms,
                pointer: [q.x, q.y],
                scale: [
                    f64::from(rect.width()) / (b.x - a.x),
                    f64::from(rect.height()) / (b.y - a.y),
                ],
                text_hits: policy
                    .objects
                    .iter()
                    .filter(|o| o.pickable && o.kind == matrust::GraphicsKind::Text)
                    .filter(|o| text_hit(axes, &o.object, o.invisible, pos, transforms, plot, ui))
                    .map(|o| o.object.clone())
                    .collect(),
            })
        } else {
            None
        };
        let q = mapping.0.value_from_position(pos);
        let transforms = mapping.1;
        let pane = mapping.2;
        if s.buttons.len() < 128 {
            s.buttons.push_back(FigureButtonEvent {
                axes: axes.identity.clone(),
                pick,
                phase,
                button: match button {
                    egui::PointerButton::Middle => 2,
                    egui::PointerButton::Secondary => 3,
                    _ => 1,
                },
                selection: selection.into(),
                pixels: [
                    f64::from(pos.x - pane.left()),
                    f64::from(pane.bottom() - pos.y),
                ],
                point: [transforms[0].inverse(q.x), transforms[1].inverse(q.y), 0.],
                roi,
            });
        }
    }
    if let Some(pos) = motion {
        let q = plot.value_from_position(pos);
        let pane = canvas;
        if s.buttons.len() < 128 {
            s.buttons.push_back(FigureButtonEvent {
                axes: axes.identity.clone(),
                pick: None,
                phase: FigureButtonPhase::Motion,
                button: s.pressed.as_ref().map_or(1, |p| match p.button {
                    egui::PointerButton::Middle => 2,
                    egui::PointerButton::Secondary => 3,
                    _ => 1,
                }),
                selection: "normal".into(),
                pixels: [
                    f64::from(pos.x - pane.left()),
                    f64::from(pane.bottom() - pos.y),
                ],
                point: [transforms[0].inverse(q.x), transforms[1].inverse(q.y), 0.],
                roi: false,
            });
        }
    }
    if !s.buttons.is_empty() {
        // Deferred figure viewports must wake the root, which owns the worker queue.
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    }
}
fn text_hit(
    axes: &Axes,
    id: &matrust::ObjectIdentity,
    invisible: bool,
    pos: egui::Pos2,
    transforms: [AxisTransform; 2],
    plot: &PlotTransform,
    ui: &egui::Ui,
) -> bool {
    let screen = |p: [f64; 2]| {
        plot.position_from_point(&egui_plot::PlotPoint::new(
            transforms[0].forward(p[0]),
            transforms[1].forward(p[1]),
        ))
    };
    axes.extras
        .texts
        .iter()
        .find(|t| t.identity.same_object(id))
        .is_some_and(|t| {
            if !t.visible && !invisible {
                return false;
            }
            let galley = ui.painter().layout_no_wrap(
                t.string.clone(),
                egui::FontId::proportional(t.font_size as f32 * 4. / 3.),
                egui::Color32::WHITE,
            );
            let anchor = screen([t.position[0], t.position[1]]);
            let size = galley.size();
            let left = match t.horizontal {
                matrust::plot::TextAlign::Left => 0.,
                matrust::plot::TextAlign::Center => -size.x / 2.,
                matrust::plot::TextAlign::Right => -size.x,
            };
            let top = match t.vertical {
                matrust::plot::VerticalAlign::Top => 0.,
                matrust::plot::VerticalAlign::Bottom => -size.y,
                _ => -size.y / 2.,
            };
            let angle = (t.rotation as f32).to_radians();
            let delta = pos - anchor;
            let local = egui::pos2(
                delta.x * angle.cos() - delta.y * angle.sin(),
                delta.x * angle.sin() + delta.y * angle.cos(),
            );
            egui::Rect::from_min_size(egui::pos2(left, top), size)
                .expand(2.)
                .contains(local)
        })
}
