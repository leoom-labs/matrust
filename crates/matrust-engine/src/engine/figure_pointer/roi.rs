//! Toolkit-independent ROI gestures. Only `apply_roi_action` mutates the engine.
use super::*;
use crate::plot::{RoiObject, RoiShape};
use crate::{GraphicsHandle, GraphicsKind};

#[derive(Clone, Debug, PartialEq)]
pub struct RoiGeometry {
    pub position: Vec<f64>,
    pub center: Option<[f64; 2]>,
    pub radius: Option<f64>,
    pub semi_axes: Option<[f64; 2]>,
    pub rotation: f64,
}
impl RoiGeometry {
    pub fn of(r: &RoiObject) -> Self {
        Self {
            position: r.position.clone(),
            center: r.center,
            radius: r.radius,
            semi_axes: r.semi_axes,
            rotation: r.rotation,
        }
    }
    pub fn put(&self, r: &mut RoiObject) {
        r.position.clone_from(&self.position);
        r.center = self.center;
        r.radius = self.radius;
        r.semi_axes = self.semi_axes;
        r.rotation = self.rotation;
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RoiPart {
    Body,
    Vertex(usize),
    Edge(usize),
}
#[derive(Clone, Debug, PartialEq)]
pub enum RoiActionKind {
    Move {
        initial: RoiGeometry,
        current: RoiGeometry,
        reshape: bool,
        finished: bool,
    },
    Click {
        selection: String,
        part: String,
    },
    Delete,
}
#[derive(Clone, Debug)]
pub struct RoiAction {
    pub axes: ObjectIdentity,
    pub object: ObjectIdentity,
    pub kind: RoiActionKind,
}
impl PartialEq for RoiAction {
    fn eq(&self, other: &Self) -> bool {
        self.axes.same_object(&other.axes)
            && self.object.same_object(&other.object)
            && self.kind == other.kind
    }
}

pub fn roi_interactions(r: &RoiObject) -> &str {
    r.stored
        .iter()
        .find_map(|(k, v)| match (k.as_str(), v.get::<Value>()) {
            ("interactionsallowed", Value::Text(s)) => Some(s.as_str()),
            _ => None,
        })
        .unwrap_or("all")
}
pub fn roi_flag(r: &RoiObject, key: &str, default: bool) -> bool {
    r.stored
        .iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| match v.get::<Value>() {
            Value::Logical(m) => m.data().first().map(|v| *v != 0),
            Value::Matrix(m) => m.data().first().map(|v| *v != 0.),
            _ => None,
        })
        .unwrap_or(default)
}
pub fn roi_handles(r: &RoiObject) -> Vec<[f64; 2]> {
    use RoiShape::*;
    match r.shape {
        Circle | Ellipse => {
            let Some(c) = r.center else { return vec![] };
            let a = r.semi_axes.unwrap_or([r.radius.unwrap_or(0.); 2]);
            let (s, cos) = crate::plot::roi_sin_cos(r.rotation);
            [[a[0], 0.], [0., a[1]], [-a[0], 0.], [0., -a[1]]]
                .map(|[x, y]| [c[0] + x * cos - y * s, c[1] + x * s + y * cos])
                .to_vec()
        }
        _ => r.vertices(),
    }
}
fn bounds(r: &RoiObject) -> Option<[[f64; 2]; 2]> {
    if let Some(region) = r.region() {
        let (x, y) = region.bounds();
        return Some([x, y]);
    }
    let v = r.vertices();
    if v.is_empty() {
        return None;
    }
    Some(std::array::from_fn(|a| {
        [
            v.iter().map(|p| p[a]).fold(f64::INFINITY, f64::min),
            v.iter().map(|p| p[a]).fold(f64::NEG_INFINITY, f64::max),
        ]
    }))
}
fn translate(r: &mut RoiObject, d: [f64; 2]) {
    if let Some(c) = r.center.as_mut() {
        c[0] += d[0];
        c[1] += d[1];
    } else if r.shape == RoiShape::Rectangle {
        r.position[0] += d[0];
        r.position[1] += d[1];
    } else {
        for p in r.position.as_chunks_mut::<2>().0 {
            p[0] += d[0];
            p[1] += d[1];
        }
    }
}
/// Gesture coordinates are data units; screen-space hit testing stays in the UI.
/// A rectangle handle keeps the opposite corner/edge fixed, including rotation.
pub fn roi_drag(
    r: &RoiObject,
    part: RoiPart,
    start: [f64; 2],
    end: [f64; 2],
    axes_bounds: [[f64; 2]; 2],
) -> Option<RoiGeometry> {
    use RoiShape::*;
    let mode = roi_interactions(r);
    if mode == "none" || !r.is_defined() || r.shape == Cuboid {
        return None;
    }
    let part = if mode == "translate" || matches!(r.shape, Point | Crosshair) {
        RoiPart::Body
    } else {
        part
    };
    if part == RoiPart::Body && mode == "reshape" {
        return None;
    }
    let area = r
        .stored
        .iter()
        .find(|(k, _)| k == "drawingarea")
        .map(|(_, v)| v.get::<Value>());
    let limit = match area {
        Some(Value::Text(s)) if s == "unlimited" => None,
        Some(Value::Matrix(m)) if m.data().len() == 4 => {
            let p = m.data();
            Some([[p[0], p[0] + p[2]], [p[1], p[1] + p[3]]])
        }
        _ => Some(axes_bounds),
    };
    let mut d = [end[0] - start[0], end[1] - start[1]];
    let mut next = r.clone();
    if part == RoiPart::Body {
        if let (Some(limit), Some(b)) = (limit, bounds(r)) {
            for a in 0..2 {
                let lo = limit[a][0] - b[a][0];
                let hi = limit[a][1] - b[a][1];
                if lo > hi {
                    return None;
                }
                d[a] = d[a].clamp(lo, hi);
            }
        }
        translate(&mut next, d);
    } else {
        let end = if let Some(b) = limit {
            [
                end[0].clamp(b[0][0], b[0][1]),
                end[1].clamp(b[1][0], b[1][1]),
            ]
        } else {
            end
        };
        let (s, c) = crate::plot::roi_sin_cos(r.rotation);
        let fixed = roi_flag(r, "fixedaspectratio", false);
        match r.shape {
            Rectangle => {
                let p = &r.position;
                let center = [p[0] + p[2] / 2., p[1] + p[3] / 2.];
                let dx = end[0] - center[0];
                let dy = end[1] - center[1];
                let q = [dx * c + dy * s, -dx * s + dy * c];
                let mut lo = [-p[2] / 2., -p[3] / 2.];
                let mut hi = [p[2] / 2., p[3] / 2.];
                let (x, y) = match part {
                    RoiPart::Vertex(i) => (Some(matches!(i, 1 | 2)), Some(i >= 2)),
                    RoiPart::Edge(i) => match i {
                        0 => (None, Some(false)),
                        1 => (Some(true), None),
                        2 => (None, Some(true)),
                        _ => (Some(false), None),
                    },
                    _ => unreachable!(),
                };
                if let Some(high) = x {
                    if high {
                        hi[0] = q[0].max(lo[0]);
                    } else {
                        lo[0] = q[0].min(hi[0]);
                    }
                }
                if let Some(high) = y {
                    if high {
                        hi[1] = q[1].max(lo[1]);
                    } else {
                        lo[1] = q[1].min(hi[1]);
                    }
                }
                if fixed && p[2] > 0. && p[3] > 0. {
                    let ratio = p[2] / p[3];
                    let mut w = hi[0] - lo[0];
                    let mut h = hi[1] - lo[1];
                    if x.is_none() {
                        w = h * ratio;
                    } else if y.is_none() || w / p[2] > h / p[3] {
                        h = w / ratio;
                    } else {
                        w = h * ratio;
                    }
                    for (a, side, size) in [(0, x, w), (1, y, h)] {
                        match side {
                            Some(true) => hi[a] = lo[a] + size,
                            Some(false) => lo[a] = hi[a] - size,
                            None => {
                                lo[a] = -size / 2.;
                                hi[a] = size / 2.;
                            }
                        }
                    }
                }
                let mid = [(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.];
                let w = hi[0] - lo[0];
                let h = hi[1] - lo[1];
                next.position = vec![
                    center[0] + mid[0] * c - mid[1] * s - w / 2.,
                    center[1] + mid[0] * s + mid[1] * c - h / 2.,
                    w,
                    h,
                ];
            }
            Circle => {
                let center = r.center?;
                next.radius = Some((end[0] - center[0]).hypot(end[1] - center[1]));
            }
            Ellipse => {
                let center = r.center?;
                let dx = end[0] - center[0];
                let dy = end[1] - center[1];
                let mut a = r.semi_axes?;
                let i = match part {
                    RoiPart::Vertex(i) => i % 2,
                    _ => 0,
                };
                a[i] = if i == 0 {
                    (dx * c + dy * s).abs()
                } else {
                    (-dx * s + dy * c).abs()
                };
                if fixed && r.semi_axes?[i] > 0. {
                    a[1 - i] = r.semi_axes?[1 - i] * a[i] / r.semi_axes?[i];
                }
                next.semi_axes = Some(a);
            }
            _ => {
                if let RoiPart::Vertex(i) = part {
                    let p = next.position.get_mut(2 * i..2 * i + 2)?;
                    p.copy_from_slice(&end);
                }
            }
        }
        if let (Some(limit), Some(b)) = (limit, bounds(&next))
            && (0..2).any(|a| b[a][0] < limit[a][0] - 1e-10 || b[a][1] > limit[a][1] + 1e-10)
        {
            return None;
        }
    }
    next.validate().ok()?;
    Some(RoiGeometry::of(&next))
}

pub fn apply_roi_action(e: &mut Engine, action: RoiAction, out: &mut Execution) -> Result<()> {
    let found = e.figures().find_map(|(_, f)| {
        f.all_axes().find_map(|(_, a)| {
            if !a.identity.same_object(&action.axes) {
                return None;
            }
            a.extras
                .rois
                .iter()
                .find(|r| r.identity.same_object(&action.object))
                .map(|r| {
                    (
                        GraphicsHandle::axes_object(
                            &f.identity,
                            &a.identity,
                            &r.identity,
                            GraphicsKind::Roi(r.shape),
                        ),
                        r.clone(),
                    )
                })
        })
    });
    // A queued event can outlive its figure or ROI; never target a replacement.
    let Some((h, old)) = found else { return Ok(()) };
    if roi_interactions(&old) == "none" {
        return Ok(());
    }
    match action.kind {
        RoiActionKind::Move {
            initial,
            current,
            reshape,
            finished,
        } => {
            let mode = roi_interactions(&old);
            if (reshape && mode == "translate") || (!reshape && mode == "reshape") {
                return Ok(());
            }
            let mut next = old.clone();
            current.put(&mut next);
            next.selected = true;
            next.validate()?;
            let fam_c = &crate::engine::hooks::hooks().figure_pointer_fam_c;
            if next.legacy.is_some() {
                return (fam_c.roi_legacy_apply_drag)(e, &h, &next, out);
            }
            (fam_c.roi_update)(e, &h, &mut |rois, i| {
                current.put(&mut rois[i]);
                rois[i].selected = true;
                Ok(())
            })?;
            let mut previous = old.clone();
            if finished {
                initial.put(&mut previous);
            }
            if RoiGeometry::of(&previous) != current {
                (fam_c.roi_fire_event)(
                    e,
                    &h,
                    if finished { "ROIMoved" } else { "MovingROI" },
                    &previous,
                    &next,
                    None,
                    out,
                )?;
            }
        }
        RoiActionKind::Click { selection, part } => {
            let mut next = old.clone();
            next.selected = if selection == "ctrl" {
                !old.selected
            } else {
                true
            };
            let fam_c = &crate::engine::hooks::hooks().figure_pointer_fam_c;
            (fam_c.roi_update)(e, &h, &mut |rois, i| {
                rois[i].selected = next.selected;
                Ok(())
            })?;
            (fam_c.roi_fire_event)(
                e,
                &h,
                "ROIClicked",
                &old,
                &next,
                Some((&selection, &part)),
                out,
            )?;
        }
        RoiActionKind::Delete => {
            if roi_flag(&old, "deletable", true) {
                (crate::engine::hooks::hooks()
                    .figure_pointer_fam_c
                    .roi_delete)(e, &h, out)?;
            }
        }
    }
    Ok(())
}
