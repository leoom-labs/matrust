//! Blocking figure input. The engine never depends on a window toolkit.
use super::{DialogReply, DialogRequest, Engine, Execution, Value};
use crate::{Matrix, ObjectIdentity, Result};
pub mod image;
mod roi;
pub use roi::*;

/// Bound both retained pointer samples and the eventual output allocation.
pub const MAX_FIGURE_POINTS: usize = 100_000;

#[derive(Clone, Debug)]
pub enum FigurePointerMode {
    Points {
        count: Option<usize>,
    },
    ButtonPress,
    /// Image pixel selection: editable mouse-only point list.
    Pixels,
    Draw {
        shape: crate::plot::RoiShape,
    },
    DrawFrom {
        shape: crate::plot::RoiShape,
        start: [f64; 2],
    },
    Wait {
        object: usize,
    },
    /// Two-axes control-point selection (`cpselect`): `request.axes` is the
    /// moving axes and `fixed_axes` is the fixed axes.
    ControlPoint {
        fixed_axes: ObjectIdentity,
    },
}
impl PartialEq for FigurePointerMode {
    fn eq(&self, other: &Self) -> bool {
        use FigurePointerMode::*;
        match (self, other) {
            (Points { count: a }, Points { count: b }) => a == b,
            (ButtonPress, ButtonPress) | (Pixels, Pixels) => true,
            (Draw { shape: a }, Draw { shape: b }) => a == b,
            (
                DrawFrom {
                    shape: sa,
                    start: pa,
                },
                DrawFrom {
                    shape: sb,
                    start: pb,
                },
            ) => sa == sb && pa == pb,
            (Wait { object: a }, Wait { object: b }) => a == b,
            (ControlPoint { fixed_axes: a }, ControlPoint { fixed_axes: b }) => a.same_object(b),
            _ => false,
        }
    }
}

/// Identity, rather than figure number alone, prevents a reused figure or axes
/// from answering an old request. Coordinates in replies are axes data units.
#[derive(Clone, Debug)]
pub struct FigurePointerRequest {
    pub figure: u32,
    pub axes: ObjectIdentity,
    pub mode: FigurePointerMode,
}
impl PartialEq for FigurePointerRequest {
    fn eq(&self, other: &Self) -> bool {
        self.figure == other.figure && self.axes.same_object(&other.axes) && self.mode == other.mode
    }
}

pub fn handles(name: &str) -> bool {
    matches!(name, "ginput" | "waitforbuttonpress")
}

pub fn request(
    e: &mut Engine,
    name: &str,
    request: FigurePointerRequest,
    out: &mut Execution,
) -> Result<Vec<[f64; 3]>> {
    publish_frame(e, &request)?;
    match e.dlg_ask_raw(DialogRequest::FigurePointer(request.clone()), out)? {
        DialogReply::FigurePoints(points) => {
            if points.len() > MAX_FIGURE_POINTS || points.iter().flatten().any(|v| !v.is_finite()) {
                return Err(format!("{name}: invalid or oversized figure pointer reply"));
            }
            Ok(points)
        }
        DialogReply::RoiFigureClosed => {
            // A viewport close is a close, not just cancellation of its input.
            if let Ok(figure) = e.graphics_figure(request.figure)
                && figure
                    .all_axes()
                    .any(|(_, a)| a.identity.same_object(&request.axes))
            {
                let identity = figure.identity.clone();
                e.close_existing_figure(request.figure, &identity)?;
            }
            Ok(Vec::new())
        }
        DialogReply::Cancelled => Ok(Vec::new()),
        DialogReply::Unsupported => Err(format!(
            "{name}: interactive input needs the desktop figure; unavailable in headless and browser hosts"
        )),
        DialogReply::Failed(why) => Err(format!("{name}: {why}")),
        _ => Err(format!("{name}: invalid figure pointer reply")),
    }
}

pub fn publish_frame(e: &Engine, request: &FigurePointerRequest) -> Result<()> {
    // Draw before blocking: scripts often create the image in the same job.
    if let Some(host) = e.host_io.clone() {
        let frame = super::GraphicsFrame {
            figures: e.figures().map(|(id, f)| (id, f.clone())).collect(),
            figure: Some(e.graphics_figure(request.figure)?.clone()),
            current: request.figure,
            ui: super::ui_components::snapshot::capture_ui_snapshot(e),
        };
        host.lock()
            .map_err(|_| "The console host failed".to_owned())?
            .draw_frame(frame);
    }
    Ok(())
}

pub(super) fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    (super::hooks::hooks().figure_pointer_fam_c.color_arity)(
        name,
        args,
        0,
        usize::from(name == "ginput"),
    )?;
    if count > if name == "ginput" { 3 } else { 1 } {
        return Err(format!("{name}: too many output arguments"));
    }
    let n = if let Some(value) = args.first() {
        let v = (super::hooks::hooks().figure_pointer_fam_c.color_nums)(name, value)?;
        if v.len() != 1
            || !v[0].is_finite()
            || v[0] < 0.
            || v[0].fract() != 0.
            || v[0] > MAX_FIGURE_POINTS as f64
        {
            return Err(format!(
                "{name}: n must be an integer in 0..{MAX_FIGURE_POINTS}"
            ));
        }
        Some(v[0] as usize)
    } else {
        None
    };
    let points = if n == Some(0) {
        Vec::new()
    } else {
        e.graphics_handle_call("gca", &[], out)?;
        let figure = e.graphics_figure(e.current_figure)?;
        if figure.axes.is_3d() {
            return Err(format!(
                "{name}: interactive input supports only 2-D axes; 3-D axes are unsupported"
            ));
        }
        let req = FigurePointerRequest {
            figure: e.current_figure,
            axes: figure.axes.identity.clone(),
            mode: if name == "ginput" {
                FigurePointerMode::Points { count: n }
            } else {
                FigurePointerMode::ButtonPress
            },
        };
        request(e, name, req, out)?
    };
    if name == "waitforbuttonpress" {
        return Ok(vec![if let Some(p) = points.first() {
            Value::Matrix(Matrix::scalar(f64::from(p[2] != 0.)))
        } else {
            Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new())?)
        }]);
    }
    if n.is_some_and(|n| points.len() > n) {
        return Err("ginput: host returned more points than requested".into());
    }
    (0..count.max(1))
        .map(|axis| {
            Ok(Value::Matrix(Matrix::from_column_vec(
                points.len(),
                1,
                points.iter().map(|p| p[axis]).collect(),
            )?))
        })
        .collect()
}

/// Convert the bounded desktop trace into the existing ROI geometry model.
/// Circle: start at center. Ellipse: opposite bounding-box corners.
pub fn draw_geometry(
    name: &str,
    roi: &mut crate::plot::RoiObject,
    points: &[[f64; 3]],
) -> Result<()> {
    use crate::plot::RoiShape::*;
    let minimum = match roi.shape {
        Point | Crosshair => 1,
        Polygon => 3,
        _ => 2,
    };
    if points.len() < minimum {
        return Err(format!(
            "{name}: drawing cancelled or too few points (needs {minimum})"
        ));
    }
    if points.len() > crate::plot::MAX_ROI_POINTS {
        return Err(format!("{name}: too many ROI points"));
    }
    let a = points[0];
    let b = points[points.len() - 1];
    let width = (b[0] - a[0]).abs();
    let height = (b[1] - a[1]).abs();
    match roi.shape {
        Point | Crosshair => roi.position = a[..2].to_vec(),
        Line => roi.position = vec![a[0], a[1], b[0], b[1]],
        Rectangle => roi.position = vec![a[0].min(b[0]), a[1].min(b[1]), width, height],
        Circle => {
            roi.center = Some([a[0], a[1]]);
            roi.radius = Some(width.hypot(height));
        }
        Ellipse => {
            roi.center = Some([a[0] / 2. + b[0] / 2., a[1] / 2. + b[1] / 2.]);
            roi.semi_axes = Some([width / 2., height / 2.]);
        }
        Polygon | Polyline | Freehand | AssistedFreehand => {
            roi.position = points.iter().flat_map(|p| [p[0], p[1]]).collect()
        }
        Cuboid => return Err(format!("{name}: interactive 3-D drawing is unsupported")),
    }
    roi.validate()
}

/// Small, immutable picking policy published with each worker result. Geometry
/// stays in the shared Figure; callback values never leave the engine.
#[derive(Clone, Debug)]
pub struct FigurePointerPolicy {
    pub axes: ObjectIdentity,
    pub motion: bool,
    pub objects: Vec<FigurePointerObject>,
}
#[derive(Clone, Debug)]
pub struct FigurePointerObject {
    pub object: ObjectIdentity,
    pub kind: crate::GraphicsKind,
    pub pickable: bool,
    pub invisible: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FigureButtonPhase {
    Down,
    Up,
    Motion,
}
#[derive(Clone, Debug)]
pub struct FigureButtonEvent {
    pub axes: ObjectIdentity,
    pub pick: Option<FigurePointerPick>,
    pub phase: FigureButtonPhase,
    pub button: u8,
    pub selection: String,
    pub pixels: [f64; 2],
    pub point: [f64; 3],
    pub roi: bool,
}
fn pointer_choice(e: &Engine, id: &ObjectIdentity, name: &str, default: &str) -> String {
    e.figure_callbacks
        .get(&(id.recovery_key(), name.into()))
        .and_then(|v| super::graphics_handles::text(v).ok())
        .unwrap_or(default)
        .to_ascii_lowercase()
}
pub fn figure_pointer_policies(e: &Engine) -> Vec<FigurePointerPolicy> {
    e.figures()
        .flat_map(|(_, f)| {
            f.all_axes().map(move |(_, a)| {
                let motion = e
                    .figure_callbacks
                    .get(&(f.identity.recovery_key(), "windowbuttonmotionfcn".into()))
                    .is_some_and(|v| {
                        super::ui_components::callbacks::parse_callback(e, v)
                            .ok()
                            .flatten()
                            .is_some()
                    });
                FigurePointerPolicy {
                    axes: a.identity.clone(),
                    motion,
                    objects: pointer_objects(e, a),
                }
            })
        })
        .collect()
}
/// Runs on the same worker as UI callbacks. Recheck identities before every
/// callback: the window callback may delete or replace the hit object/figure.
pub fn apply_figure_button_event(
    e: &mut Engine,
    ev: FigureButtonEvent,
    out: &mut Execution,
) -> Result<()> {
    use super::ui_components::callbacks::{invoke_callback, make_event, parse_callback};
    use crate::{GraphicsHandle, GraphicsKind};
    if ev.point.iter().chain(&ev.pixels).any(|v| !v.is_finite()) || !(1..=3).contains(&ev.button) {
        return Err("Invalid figure pointer event".into());
    }
    let Some((fig, axes)) = e.figures().find_map(|(_, f)| {
        f.all_axes()
            .find(|(_, a)| a.identity.same_object(&ev.axes))
            .map(|(_, a)| (f.identity.clone(), a.identity.clone()))
    }) else {
        return Ok(());
    };
    let fh = GraphicsHandle {
        figure: fig.clone(),
        axes: None,
        object: fig.clone(),
        kind: GraphicsKind::Figure,
    };
    let ah = GraphicsHandle {
        figure: fig.clone(),
        axes: Some(axes.clone()),
        object: axes.clone(),
        kind: GraphicsKind::Axes,
    };
    super::graphics_handles::remember_pointer_owner(e, &fh);
    super::graphics_handles::remember_pointer_owner(e, &ah);
    e.figure_callbacks.insert(
        (fig.recovery_key(), "currentpoint".into()),
        Value::Matrix(Matrix::from_column_vec(1, 2, ev.pixels.to_vec())?),
    );
    e.figure_callbacks.insert(
        (axes.recovery_key(), "currentpoint".into()),
        Value::Matrix(Matrix::from_column_vec(
            2,
            3,
            ev.point.into_iter().flat_map(|v| [v, v]).collect(),
        )?),
    );
    if ev.phase == FigureButtonPhase::Down {
        e.figure_callbacks.insert(
            (fig.recovery_key(), "selectiontype".into()),
            Value::Text(ev.selection),
        );
    }
    let window = match ev.phase {
        FigureButtonPhase::Down => "WindowButtonDownFcn",
        FigureButtonPhase::Up => "WindowButtonUpFcn",
        FigureButtonPhase::Motion => "WindowButtonMotionFcn",
    };
    let mut targets = vec![(fh.clone(), window)];
    if ev.phase == FigureButtonPhase::Down && !ev.roi {
        let object = ev
            .pick
            .as_ref()
            .map(|p| pointer_pick(e, &axes, p))
            .transpose()?
            .flatten();
        let mut h = object
            .map(|(object, kind)| GraphicsHandle {
                figure: fig.clone(),
                axes: Some(axes.clone()),
                object,
                kind,
            })
            .unwrap_or_else(|| ah.clone());
        if pointer_choice(e, &h.object, "hittest", "on") == "off"
            || pointer_choice(e, &h.object, "pickableparts", "visible") == "none"
        {
            h = ah;
        }
        if pointer_choice(e, &h.object, "hittest", "on") == "off"
            || pointer_choice(e, &h.object, "pickableparts", "visible") == "none"
        {
            h = fh;
        }
        targets.push((h, "ButtonDownFcn"));
    }
    for (h, name) in targets {
        e.check_cancel()?;
        if !e.figures().any(|(_, f)| h.is_live_in(f)) {
            continue;
        }
        let Some(value) = e
            .figure_callbacks
            .get(&(h.object.recovery_key(), name.to_ascii_lowercase()))
            .cloned()
        else {
            continue;
        };
        let Some(cb) = parse_callback(e, &value)? else {
            continue;
        };
        let src = Value::Container(crate::GraphicsArray::scalar(h, &e.cancel)?.into());
        let event = make_event(
            e,
            src.clone(),
            name,
            &[
                (
                    "Button",
                    Value::Matrix(Matrix::scalar(f64::from(ev.button))),
                ),
                (
                    "IntersectionPoint",
                    Value::Matrix(Matrix::from_column_vec(1, 3, ev.point.to_vec())?),
                ),
            ],
        )?;
        invoke_callback(e, name, &cb, src, event, out)?;
    }
    Ok(())
}

fn pointer_objects(e: &Engine, a: &crate::plot::Axes) -> Vec<FigurePointerObject> {
    use crate::GraphicsKind::*;
    let mut objects: Vec<_> = a
        .series
        .iter()
        .map(|s| (s.identity.clone(), Series))
        .chain(a.extras.images.iter().map(|s| (s.identity.clone(), Image)))
        .chain(a.extras.texts.iter().map(|s| (s.identity.clone(), Text)))
        .map(|(object, kind)| FigurePointerObject {
            pickable: pointer_choice(e, &object, "pickableparts", "visible") != "none",
            invisible: pointer_choice(e, &object, "pickableparts", "visible") == "all",
            object,
            kind,
        })
        .collect();
    objects.sort_by_key(|o| std::cmp::Reverse(o.object.creation_order()));
    objects
}

/// Toolkit-independent affine screen mapping after log/direction transforms.
/// Text bounds use the desktop's font metrics; large geometry stays on the worker.
#[derive(Clone, Debug)]
pub struct FigurePointerPick {
    pub transforms: [crate::plot::AxisTransform; 2],
    pub pointer: [f64; 2],
    pub scale: [f64; 2],
    pub text_hits: Vec<ObjectIdentity>,
}
impl FigurePointerPick {
    fn screen(&self, p: [f64; 2]) -> [f64; 2] {
        std::array::from_fn(|i| {
            (self.transforms[i].forward(p[i]) - self.pointer[i]) * self.scale[i]
        })
    }
}
fn pointer_pick(
    e: &Engine,
    axes: &ObjectIdentity,
    pick: &FigurePointerPick,
) -> Result<Option<(ObjectIdentity, crate::GraphicsKind)>> {
    if pick
        .pointer
        .iter()
        .chain(&pick.scale)
        .any(|v| !v.is_finite())
        || pick.scale.contains(&0.)
        || pick.text_hits.len() > crate::plot::MAX_TEXTS
    {
        return Err("Invalid figure picking transform".into());
    }
    let Some(a) = e
        .figures()
        .flat_map(|(_, f)| f.all_axes())
        .find(|(_, a)| a.identity.same_object(axes))
        .map(|(_, a)| a)
    else {
        return Ok(None);
    };
    for o in pointer_objects(e, a).into_iter().filter(|o| o.pickable) {
        e.check_cancel()?;
        let hit = match o.kind {
            crate::GraphicsKind::Image => a
                .extras
                .images
                .iter()
                .find(|i| i.identity.same_object(&o.object))
                .is_some_and(|i| {
                    let (x, y) = i.extent();
                    let a = pick.screen([x[0], y[0]]);
                    let b = pick.screen([x[1], y[1]]);
                    (i.visible || o.invisible)
                        && (0..2).all(|k| a[k].min(b[k]) <= 0. && a[k].max(b[k]) >= 0.)
                }),
            crate::GraphicsKind::Text => pick.text_hits.iter().any(|id| id.same_object(&o.object)),
            crate::GraphicsKind::Series => {
                let s = a
                    .series
                    .iter()
                    .find(|s| s.identity.same_object(&o.object))
                    .unwrap();
                (s.visible || o.invisible) && pointer_series_hit(e, s, pick)?
            }
            _ => false,
        };
        if hit {
            return Ok(Some((o.object, o.kind)));
        }
    }
    Ok(None)
}
fn pointer_series_hit(
    e: &Engine,
    s: &crate::plot::Series,
    pick: &FigurePointerPick,
) -> Result<bool> {
    let tolerance =
        (s.line_width.unwrap_or(1.) * 2. / 3. + 4.).max(s.marker_size.unwrap_or(0.) / 2.);
    let width = s
        .patch
        .map(|p| p.vertices_per_face())
        .unwrap_or(s.points.len());
    if s.kind == crate::plot::PlotKind::Patch && width >= 3 {
        for face in 0..s.points.len() / width {
            let mut first = None;
            let mut previous = None;
            let mut inside = false;
            for i in face * width..(face + 1) * width {
                if i.is_multiple_of(1024) {
                    e.check_cancel()?;
                }
                let p = pick.screen(s.points.get(i).unwrap());
                first.get_or_insert(p);
                if let Some(a) = previous
                    && pointer_edge(a, p, tolerance, &mut inside)
                {
                    return Ok(true);
                }
                previous = Some(p);
            }
            if let (Some(a), Some(b)) = (previous, first)
                && pointer_edge(a, b, tolerance, &mut inside)
            {
                return Ok(true);
            }
            if !s.face_color_none && inside {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    // LineStyle controls line strokes, not a bar's filled geometry.
    let segments = s.kind != crate::plot::PlotKind::Scatter
        && (s.kind == crate::plot::PlotKind::Bar || s.pattern != crate::plot::LinePattern::None);
    let markers = s.kind == crate::plot::PlotKind::Scatter || s.markers;
    if !segments && !markers {
        return Ok(false);
    }
    let indices = if segments {
        None
    } else {
        s.marker_indices.as_deref()
    };
    let len = indices.map_or(s.points.len(), |indices| indices.len());
    let mut previous = None;
    for j in 0..len {
        if j.is_multiple_of(1024) {
            e.check_cancel()?;
        }
        let i = indices.map_or(j, |indices| indices[j].saturating_sub(1));
        let Some(point) = s.points.get(i) else {
            continue;
        };
        let p = pick.screen(point);
        if p.iter().any(|v| !v.is_finite()) {
            previous = None;
            continue;
        }
        if p[0].hypot(p[1]) <= tolerance {
            return Ok(true);
        }
        if let Some(a) = previous
            && segments
            && pointer_segment_distance(a, p) <= tolerance
        {
            return Ok(true);
        }
        previous = Some(p);
    }
    Ok(false)
}
fn pointer_segment_distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let t = (-(a[0] * d[0] + a[1] * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(f64::MIN_POSITIVE))
        .clamp(0., 1.);
    (a[0] + t * d[0]).hypot(a[1] + t * d[1])
}
fn pointer_edge(a: [f64; 2], b: [f64; 2], tolerance: f64, inside: &mut bool) -> bool {
    if (a[1] > 0.) != (b[1] > 0.) && 0. < (b[0] - a[0]) * -a[1] / (b[1] - a[1]) + a[0] {
        *inside = !*inside;
    }
    pointer_segment_distance(a, b) <= tolerance
}
