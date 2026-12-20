//! Legacy ROI tools (`imrect`, `imellipse`, `impoly`, `imline`, `impoint`,
//! `imfreehand`, `imdistline`) and `makeConstrainToRectFcn`, implemented from
//! the public MathWorks reference pages (no MathWorks code).
//!
//! Each legacy object is a `plot::RoiObject` carrying `legacy: Some(LegacyRoi)`
//! on an axes, so rendering, `createMask`, `isvalid`, and interactive pointer
//! drawing (`figure_pointer`) are shared with `images.roi` without altering
//! `images.roi` behaviour.
use super::graphics_handles::{Located, handle, select_live_axes};
use super::image_basic as basic;
use super::image_color::{arity, nums};
use super::image_roi::{
    DELETED, handle_value, interactive, locate, mask, names_cell, scalar, update_rois, with_roi,
};
use super::plot_properties;
use super::{Engine, Execution, Value};
use crate::plot::{
    Axes, LegacyKind, LegacyRoi, MAX_ROI_LISTENERS, MAX_ROI_POINTS, MAX_ROIS, MAX_TEXT_BYTES,
    MAX_TEXTS, RoiObject, TextObject,
};
use crate::{Array, FunctionHandle, GraphicsHandle, GraphicsKind, LogicalMatrix, Matrix, Result};

/// Function names this module claims directly via `IMAGE_ROI_LEGACY`.
pub fn handles(name: &str) -> bool {
    LegacyKind::from_name(name).is_some()
        || name == "makeConstrainToRectFcn"
        || is_legacy_only_method(name)
}

/// Method names that belong only to legacy ROI objects.
pub(super) fn is_legacy_only_method(name: &str) -> bool {
    matches!(
        name,
        "getPosition"
            | "setPosition"
            | "setConstrainedPosition"
            | "addNewPositionCallback"
            | "removeNewPositionCallback"
            | "getPositionConstraintFcn"
            | "setPositionConstraintFcn"
            | "setColor"
            | "getColor"
            | "setResizable"
            | "getResizable"
            | "setFixedAspectRatioMode"
            | "getFixedAspectRatioMode"
            | "getVertices"
            | "setClosed"
            | "getClosed"
            | "getDistance"
            | "getAngleFromHorizontal"
            | "getLabelHandle"
            | "setLabelTextFormatter"
            | "getLabelTextFormatter"
            | "setLabelVisible"
            | "getLabelVisible"
    )
}

/// Method names callable via dot syntax (`h.method(...)`) on a legacy ROI.
pub fn is_method(name: &str) -> bool {
    is_legacy_only_method(name) || matches!(name, "createMask" | "wait" | "delete")
}

/// Entry point for direct calls claimed by `IMAGE_ROI_LEGACY`.
pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    let a = e.text_arguments(a.to_vec())?;
    if name == "makeConstrainToRectFcn" {
        return Ok(vec![make_constrain_to_rect_fcn(&a)?]);
    }
    if let Some(kind) = LegacyKind::from_name(name) {
        return Ok(vec![create(e, kind, &a, out)?]);
    }
    if a.is_empty() {
        return Err(format!("{name}: not enough input arguments"));
    }
    let h = scalar(name, &a[0])
        .map_err(|_| format!("{name}: the first argument must be a legacy ROI object"))?
        .clone();
    if legacy_kind_of(e, &h)?.is_none() {
        return Err(format!(
            "{name}: the first argument must be a legacy ROI object"
        ));
    }
    let value = call_legacy_method(e, name, &a, out)?;
    e.check_cancel()?;
    Ok(vec![value])
}

/// Hook called by `image_roi::call` when `a[0]` is a ROI handle array.
/// Returns `Ok(None)` for non-legacy `images.roi` objects (no behaviour change).
pub(super) fn call_if_legacy(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    let Value::Container(Array::Graphics(handles)) = &a[0] else {
        return Ok(None);
    };
    // Determine whether this handle (or handle array) holds legacy ROIs.
    let mut kinds = Vec::with_capacity(handles.len());
    for i in 0..handles.len() {
        let h = handles.get_linear(i)?;
        if let Ok(Some(kind)) = legacy_kind_of(e, h) {
            kinds.push(kind);
        }
    }
    if kinds.is_empty() {
        return Ok(None);
    }
    match name {
        "class" => {
            arity(name, a, 1, 1)?;
            let cls = if kinds.len() == handles.len() && kinds.iter().all(|&k| k == kinds[0]) {
                kinds[0].class_name()
            } else {
                "imroi"
            };
            Ok(Some(Value::Text(cls.into())))
        }
        "isa" => {
            arity(name, a, 2, 2)?;
            let Value::Text(target) = &a[1] else {
                return Err("isa: the class name must be text".into());
            };
            let own = if kinds.len() == handles.len() && kinds.iter().all(|&k| k == kinds[0]) {
                kinds[0].class_name()
            } else {
                "imroi"
            };
            let matched = target == own
                || matches!(target.as_str(), "imroi" | "handle")
                || (own == "imdistline" && target == "imline");
            Ok(Some(Value::Logical(LogicalMatrix::scalar(matched))))
        }
        "methods" => {
            arity(name, a, 1, 1)?;
            let h = scalar(name, &a[0])?;
            let kind = legacy_kind_of(e, h)?.ok_or(DELETED)?;
            Ok(Some(names_cell(e, methods_of(kind))?))
        }
        "ismethod" => {
            arity(name, a, 2, 2)?;
            let Value::Text(m) = &a[1] else {
                return Err("ismethod: the method name must be text".into());
            };
            let h = scalar(name, &a[0])?;
            let kind = legacy_kind_of(e, h)?.ok_or(DELETED)?;
            Ok(Some(Value::Logical(LogicalMatrix::scalar(
                methods_of(kind).contains(&m.as_str()),
            ))))
        }
        "delete" => {
            arity(name, a, 1, 1)?;
            for i in 0..handles.len() {
                delete_legacy_roi(e, handles.get_linear(i)?, out)?;
            }
            Ok(Some(Value::Void))
        }
        "wait" => {
            arity(name, a, 1, 1)?;
            let h = scalar(name, &a[0])?.clone();
            Ok(Some(wait_legacy(e, &h, out)?))
        }
        "createMask" => {
            let h = scalar(name, &a[0])?;
            let kind = legacy_kind_of(e, h)?.ok_or(DELETED)?;
            if kind == LegacyKind::Impoint {
                return Err("createMask is not defined for impoint objects".into());
            }
            Ok(Some(mask::create_mask(e, a)?))
        }
        _ if is_legacy_only_method(name) => Ok(Some(call_legacy_method(e, name, a, out)?)),
        _ => Ok(None),
    }
}

fn legacy_kind_of(e: &Engine, h: &GraphicsHandle) -> Result<Option<LegacyKind>> {
    if !matches!(h.kind(), GraphicsKind::Roi(_)) {
        return Ok(None);
    }
    with_roi(e, h, |roi, _| Ok(roi.legacy.as_ref().map(|l| l.kind)))
}

fn methods_of(kind: LegacyKind) -> Vec<&'static str> {
    let mut list = vec![
        "addNewPositionCallback",
        "delete",
        "getColor",
        "getPosition",
        "getPositionConstraintFcn",
        "isvalid",
        "removeNewPositionCallback",
        "setColor",
        "setConstrainedPosition",
        "setPosition",
        "setPositionConstraintFcn",
        "wait",
    ];
    if kind != LegacyKind::Impoint {
        list.push("createMask");
        list.push("setResizable");
        list.push("setFixedAspectRatioMode");
    }
    if matches!(
        kind,
        LegacyKind::Imellipse | LegacyKind::Imrect | LegacyKind::Impoly | LegacyKind::Imfreehand
    ) {
        list.push("getVertices");
    }
    if matches!(kind, LegacyKind::Impoly | LegacyKind::Imfreehand) {
        list.push("getClosed");
        list.push("setClosed");
    }
    if kind == LegacyKind::Imdistline {
        list.extend([
            "getAngleFromHorizontal",
            "getDistance",
            "getLabelHandle",
            "setLabelTextFormatter",
            "setLabelVisible",
        ]);
    }
    list.sort_unstable();
    list
}

fn call_legacy_method(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    let h = scalar(name, &a[0])?.clone();
    let kind = legacy_kind_of(e, &h)?.ok_or(DELETED)?;
    match name {
        "getPosition" => {
            arity(name, a, 1, 1)?;
            with_roi(e, &h, |roi, _| position_value(kind, roi))
        }
        "setPosition" => {
            let max_args = if matches!(
                kind,
                LegacyKind::Impoint | LegacyKind::Imline | LegacyKind::Imdistline
            ) {
                3
            } else {
                2
            };
            arity(name, a, 2, max_args)?;
            let pos_val = normalize_position_input(name, kind, &a[1..])?;
            apply_position_and_notify(e, &h, kind, &pos_val, false, out)?;
            Ok(Value::Void)
        }
        "setConstrainedPosition" => {
            let max_args = if matches!(
                kind,
                LegacyKind::Impoint | LegacyKind::Imline | LegacyKind::Imdistline
            ) {
                3
            } else {
                2
            };
            arity(name, a, 2, max_args)?;
            let pos_val = normalize_position_input(name, kind, &a[1..])?;
            let final_pos = constrain_position(e, &h, pos_val, out)?;
            apply_position_and_notify(e, &h, kind, &final_pos, false, out)?;
            Ok(Value::Void)
        }
        "addNewPositionCallback" => {
            arity(name, a, 2, 2)?;
            if !matches!(&a[1], Value::Container(Array::Handle(_))) {
                return Err(
                    "addNewPositionCallback: the callback must be a function handle".into(),
                );
            }
            let cb = a[1].clone();
            let mut assigned = 0u64;
            update_rois(e, &h, |rois, idx| {
                let legacy = rois[idx].legacy.as_mut().ok_or(DELETED)?;
                if legacy.callbacks.len() >= MAX_ROI_LISTENERS {
                    return Err(format!(
                        "addNewPositionCallback: a ROI holds at most {MAX_ROI_LISTENERS} callbacks"
                    ));
                }
                assigned = legacy.next_callback_id;
                legacy.next_callback_id = legacy.next_callback_id.saturating_add(1);
                legacy
                    .callbacks
                    .push((assigned, crate::plot::HostValue::new(cb.clone())));
                Ok(())
            })?;
            Ok(Value::Matrix(Matrix::scalar(assigned as f64)))
        }
        "removeNewPositionCallback" => {
            arity(name, a, 2, 2)?;
            let v = nums(name, &a[1])?;
            if v.len() != 1 || !v[0].is_finite() || v[0] < 0. || v[0].fract() != 0. {
                return Err(
                    "removeNewPositionCallback: callback id must be a nonnegative integer".into(),
                );
            }
            let id = v[0] as u64;
            update_rois(e, &h, |rois, idx| {
                let legacy = rois[idx].legacy.as_mut().ok_or(DELETED)?;
                legacy.callbacks.retain(|(cid, _)| *cid != id);
                Ok(())
            })?;
            Ok(Value::Void)
        }
        "getPositionConstraintFcn" => {
            arity(name, a, 1, 1)?;
            let existing = with_roi(e, &h, |roi, _| {
                Ok(roi
                    .legacy
                    .as_ref()
                    .and_then(|l| l.constraint_fcn.as_ref())
                    .map(|v| v.get::<Value>().clone()))
            })?;
            match existing {
                Some(v) => Ok(v),
                None => identity_constraint_handle(),
            }
        }
        "setPositionConstraintFcn" => {
            arity(name, a, 2, 2)?;
            let fcn = if is_empty_matrix(&a[1]) {
                None
            } else if matches!(&a[1], Value::Container(Array::Handle(_))) {
                Some(a[1].clone())
            } else {
                return Err(
                    "setPositionConstraintFcn: constraint must be a function handle".into(),
                );
            };
            update_rois(e, &h, |rois, idx| {
                let legacy = rois[idx].legacy.as_mut().ok_or(DELETED)?;
                legacy.constraint_fcn = fcn.clone().map(crate::plot::HostValue::new);
                Ok(())
            })?;
            Ok(Value::Void)
        }
        "setColor" => {
            arity(name, a, 2, 2)?;
            let rgb = parse_color(&a[1], "setColor")?;
            update_rois(e, &h, |rois, idx| {
                rois[idx].color = rgb;
                Ok(())
            })?;
            Ok(Value::Void)
        }
        "getColor" => {
            arity(name, a, 1, 1)?;
            let rgb = with_roi(e, &h, |roi, _| Ok(roi.color))?;
            Ok(Value::Matrix(Matrix::from_column_slice(1, 3, &rgb)?))
        }
        "setResizable" => {
            arity(name, a, 2, 2)?;
            let tf = parse_bool_flag(&a[1], "setResizable")?;
            update_rois(e, &h, |rois, idx| {
                let legacy = rois[idx].legacy.as_mut().ok_or(DELETED)?;
                legacy.resizable = tf;
                store_prop(
                    &mut rois[idx],
                    "interactionsallowed",
                    Value::Text(if tf { "all" } else { "translate" }.into()),
                );
                Ok(())
            })?;
            Ok(Value::Void)
        }
        "getResizable" => {
            arity(name, a, 1, 1)?;
            let tf = with_roi(e, &h, |roi, _| {
                Ok(roi.legacy.as_ref().ok_or(DELETED)?.resizable)
            })?;
            Ok(Value::Logical(LogicalMatrix::scalar(tf)))
        }
        "setFixedAspectRatioMode" => {
            arity(name, a, 2, 2)?;
            let tf = parse_bool_flag(&a[1], "setFixedAspectRatioMode")?;
            update_rois(e, &h, |rois, idx| {
                let legacy = rois[idx].legacy.as_mut().ok_or(DELETED)?;
                legacy.fixed_aspect_ratio = tf;
                store_prop(
                    &mut rois[idx],
                    "fixedaspectratio",
                    Value::Logical(LogicalMatrix::scalar(tf)),
                );
                Ok(())
            })?;
            Ok(Value::Void)
        }
        "getFixedAspectRatioMode" => {
            arity(name, a, 1, 1)?;
            let tf = with_roi(e, &h, |roi, _| {
                Ok(roi.legacy.as_ref().ok_or(DELETED)?.fixed_aspect_ratio)
            })?;
            Ok(Value::Logical(LogicalMatrix::scalar(tf)))
        }
        "getVertices" => {
            arity(name, a, 1, 1)?;
            if !matches!(
                kind,
                LegacyKind::Imellipse
                    | LegacyKind::Imrect
                    | LegacyKind::Impoly
                    | LegacyKind::Imfreehand
            ) {
                return Err(format!(
                    "getVertices is not defined for {} objects",
                    kind.class_name()
                ));
            }
            let verts = with_roi(e, &h, |roi, _| Ok(roi.vertices()))?;
            points_matrix(&verts)
        }
        "setClosed" => {
            arity(name, a, 2, 2)?;
            if !matches!(kind, LegacyKind::Impoly | LegacyKind::Imfreehand) {
                return Err(format!(
                    "setClosed is not defined for {} objects",
                    kind.class_name()
                ));
            }
            let tf = parse_bool_flag(&a[1], "setClosed")?;
            update_rois(e, &h, |rois, idx| {
                rois[idx].closed = tf;
                Ok(())
            })?;
            Ok(Value::Void)
        }
        "getClosed" => {
            arity(name, a, 1, 1)?;
            if !matches!(kind, LegacyKind::Impoly | LegacyKind::Imfreehand) {
                return Err(format!(
                    "getClosed is not defined for {} objects",
                    kind.class_name()
                ));
            }
            let tf = with_roi(e, &h, |roi, _| Ok(roi.closed))?;
            Ok(Value::Logical(LogicalMatrix::scalar(tf)))
        }
        "getDistance" => {
            arity(name, a, 1, 1)?;
            require_distline(name, kind)?;
            let dist = with_roi(e, &h, |roi, _| distline_distance(roi))?;
            Ok(Value::Matrix(Matrix::scalar(dist)))
        }
        "getAngleFromHorizontal" => {
            arity(name, a, 1, 1)?;
            require_distline(name, kind)?;
            // Angle in degrees from the horizontal axis in [0, 180):
            // atan2(y2 - y1, x2 - x1) in degrees, reduced modulo 180.
            let angle = with_roi(e, &h, |roi, _| distline_angle(roi))?;
            Ok(Value::Matrix(Matrix::scalar(angle)))
        }
        "getLabelHandle" => {
            arity(name, a, 1, 1)?;
            require_distline(name, kind)?;
            let located = locate(e, &h)?;
            let figure = e.graphics_figure(located.figure)?;
            let axes = figure
                .all_axes()
                .find(|(p, _)| Some(*p) == located.position)
                .ok_or(DELETED)?
                .1;
            let roi = axes
                .extras
                .rois
                .iter()
                .find(|r| r.identity.same_object(&h.object))
                .ok_or(DELETED)?;
            let label_id = roi
                .legacy
                .as_ref()
                .and_then(|l| l.label_handle.clone())
                .ok_or("getLabelHandle: distance label handle is unavailable")?;
            let text_handle = GraphicsHandle::axes_object(
                &figure.identity,
                &axes.identity,
                &label_id,
                GraphicsKind::Text,
            );
            handle_value(e, text_handle)
        }
        "setLabelTextFormatter" => {
            arity(name, a, 2, 2)?;
            require_distline(name, kind)?;
            let Value::Text(fmt) = &a[1] else {
                return Err(
                    "setLabelTextFormatter: formatter must be a character vector or string scalar"
                        .into(),
                );
            };
            if fmt.len() > MAX_TEXT_BYTES {
                return Err(format!(
                    "setLabelTextFormatter: formatter exceeds {MAX_TEXT_BYTES} bytes"
                ));
            }
            let dist = with_roi(e, &h, |roi, _| distline_distance(roi))?;
            let formatted = format_distline_label(e, fmt, dist, out)?;
            update_distline_with_label(e, &h, |roi, text| {
                let legacy = roi.legacy.as_mut().ok_or(DELETED)?;
                legacy.label_formatter = fmt.clone();
                if let Some(t) = text {
                    t.string = formatted.clone();
                    t.string_lines = None;
                }
                Ok(())
            })?;
            Ok(Value::Void)
        }
        "getLabelTextFormatter" => {
            arity(name, a, 1, 1)?;
            require_distline(name, kind)?;
            let fmt = with_roi(e, &h, |roi, _| {
                Ok(roi.legacy.as_ref().ok_or(DELETED)?.label_formatter.clone())
            })?;
            Ok(Value::Text(fmt))
        }
        "setLabelVisible" => {
            arity(name, a, 2, 2)?;
            require_distline(name, kind)?;
            let tf = parse_bool_flag(&a[1], "setLabelVisible")?;
            update_distline_with_label(e, &h, |roi, text| {
                let legacy = roi.legacy.as_mut().ok_or(DELETED)?;
                legacy.label_visible = tf;
                if let Some(t) = text {
                    t.visible = tf && roi.visible;
                }
                Ok(())
            })?;
            Ok(Value::Void)
        }
        "getLabelVisible" => {
            arity(name, a, 1, 1)?;
            require_distline(name, kind)?;
            let tf = with_roi(e, &h, |roi, _| {
                Ok(roi.legacy.as_ref().ok_or(DELETED)?.label_visible)
            })?;
            Ok(Value::Logical(LogicalMatrix::scalar(tf)))
        }
        _ => Err(format!(
            "{name}: not a method of {} objects",
            kind.class_name()
        )),
    }
}

/// Constructor for `imrect`, `imellipse`, `impoly`, `imline`, `impoint`,
/// `imfreehand`, `imdistline`.
fn create(e: &mut Engine, kind: LegacyKind, args: &[Value], out: &mut Execution) -> Result<Value> {
    e.check_cancel()?;
    let who = kind.class_name();
    let shape = kind.shape();
    let mut idx = 0usize;
    let mut target: Option<Located> = None;
    if let Some(first @ Value::Container(Array::Graphics(_))) = args.first() {
        let h = handle(first)
            .map_err(|_| format!("{who}: parent must be a single axes, figure, or image handle"))?;
        target = Some(resolve_parent(e, who, h)?);
        idx = 1;
    }
    // Split remaining args into positional geometry args and trailing Name-Value pairs.
    let rest = &args[idx..];
    let nv_start = rest
        .iter()
        .position(|v| matches!(v, Value::Text(_)))
        .unwrap_or(rest.len());
    let geom_args = &rest[..nv_start];
    let nv_args = &rest[nv_start..];
    if nv_args.len() > 64 || !nv_args.len().is_multiple_of(2) {
        return Err(format!("{who}: expected up to 32 name-value arguments"));
    }

    let mut roi = RoiObject::new(shape);
    let mut legacy = LegacyRoi::new(kind);

    // Parse Name-Value options.
    for pair in nv_args.as_chunks::<2>().0 {
        let Value::Text(param) = &pair[0] else {
            return Err(format!("{who}: parameter names must be text"));
        };
        let lower = param.to_ascii_lowercase();
        match lower.as_str() {
            "positionconstraintfcn" => {
                if !is_empty_matrix(&pair[1]) {
                    if !matches!(&pair[1], Value::Container(Array::Handle(_))) {
                        return Err(format!(
                            "{who}: PositionConstraintFcn must be a function handle"
                        ));
                    }
                    legacy.constraint_fcn = Some(crate::plot::HostValue::new(pair[1].clone()));
                }
            }
            "closed" => {
                if !matches!(kind, LegacyKind::Impoly | LegacyKind::Imfreehand) {
                    return Err(format!(
                        "{who}: 'Closed' is only valid for impoly and imfreehand"
                    ));
                }
                roi.closed = parse_bool_flag(&pair[1], who)?;
            }
            "color" => {
                roi.color = parse_color(&pair[1], who)?;
            }
            "tag" => {
                let Value::Text(s) = &pair[1] else {
                    return Err(format!("{who}: Tag must be text"));
                };
                if s.len() > MAX_TEXT_BYTES {
                    return Err(format!("{who}: Tag exceeds {MAX_TEXT_BYTES} UTF-8 bytes"));
                }
                roi.tag = s.clone();
            }
            "userdata" => {
                roi.user_data = Some(crate::plot::HostValue::new(pair[1].clone()));
            }
            "visible" => {
                roi.visible = parse_bool_flag(&pair[1], who)?;
            }
            _ => {
                return Err(format!("{who}: unrecognized parameter '{param}'"));
            }
        }
    }

    let needs_drawing = geom_args.is_empty();
    if !needs_drawing {
        let pos_val = normalize_position_input(who, kind, geom_args)?;
        set_roi_geometry(who, kind, &mut roi, &pos_val)?;
    } else if e.host_io.is_none() {
        return Err(interactive(who));
    }

    let id = target.map_or(e.current_figure, |t| t.figure);
    let existing = e.graphics_figure(id).ok().cloned();
    let mut figure = match existing {
        Some(f) => f,
        None => {
            let mut f = crate::plot::Figure::default();
            e.apply_figure_defaults(&mut f)?;
            e.apply_axes_defaults(&mut f)?;
            f
        }
    };
    let previous = figure.axes.identity.clone();
    if let Some(position) = target.and_then(|t| t.position) {
        select_live_axes(&mut figure, position)?;
    }

    if needs_drawing {
        if figure.axes.is_3d() {
            return Err(format!(
                "{who}: interactive drawing supports only 2-D axes; 3-D axes are unsupported"
            ));
        }
        e.publish_graphics_figure(id, figure.clone());
        let request = super::FigurePointerRequest {
            figure: id,
            axes: figure.axes.identity.clone(),
            mode: super::FigurePointerMode::Draw { shape },
        };
        let points = super::figure_pointer::request(e, who, request, out).map_err(|err| {
            if err.contains("interactive input needs") {
                interactive(who)
            } else {
                err
            }
        })?;
        super::figure_pointer::draw_geometry(who, &mut roi, &points)?;
        if let Some(Value::Container(Array::Handle(fh))) = legacy
            .constraint_fcn
            .as_ref()
            .map(crate::plot::HostValue::get::<Value>)
        {
            let raw_pos = position_value(kind, &roi)?;
            let constrained = e
                .call_handle(fh, vec![raw_pos], 1, None, out)?
                .into_iter()
                .next()
                .ok_or_else(|| format!("{who}: PositionConstraintFcn returned no value"))?;
            set_roi_geometry(who, kind, &mut roi, &constrained)?;
        }
    }

    if figure.axes.extras.rois.len() >= MAX_ROIS {
        return Err(format!(
            "{who}: the axes already holds {MAX_ROIS} ROI objects"
        ));
    }

    if kind == LegacyKind::Imdistline {
        let dist = distline_distance(&roi)?;
        let formatted = format_distline_label(e, &legacy.label_formatter, dist, out)?;
        let [mx, my] = distline_midpoint(&roi);
        if figure.axes.extras.texts.len() < MAX_TEXTS {
            let mut text = TextObject::new(mx, my, formatted);
            text.visible = legacy.label_visible && roi.visible;
            legacy.label_handle = Some(text.identity.clone());
            figure.axes.extras.texts.push(text);
        }
    }

    roi.legacy = Some(legacy);
    roi.validate()?;
    let token = GraphicsHandle::axes_object(
        &figure.identity,
        &figure.axes.identity,
        &roi.identity,
        GraphicsKind::Roi(shape),
    );
    figure.axes.extras.rois.push(roi);

    let previous_position = figure
        .all_axes()
        .find(|(_, a)| a.identity.same_object(&previous))
        .map(|(p, _)| p);
    if let Some(position) = previous_position {
        select_live_axes(&mut figure, position)?;
    }
    figure.validate()?;
    let result = handle_value(e, token)?;
    e.check_cancel()?;
    e.publish_graphics_figure(id, figure);
    Ok(result)
}

fn resolve_parent(e: &Engine, who: &str, h: &GraphicsHandle) -> Result<Located> {
    match h.kind() {
        GraphicsKind::Axes | GraphicsKind::Image | GraphicsKind::Figure => e.locate_graphics(h),
        _ => Err(format!(
            "{who}: parent must be an axes, figure, or image handle"
        )),
    }
}

/// Interactive `pos = wait(h)` for legacy ROIs: blocks until double-click (returns
/// final position), or cancellation/deletion/figure close (returns `[]`).
fn wait_legacy(e: &mut Engine, h: &GraphicsHandle, out: &mut Execution) -> Result<Value> {
    let located = locate(e, h)?;
    let kind = legacy_kind_of(e, h)?.ok_or(DELETED)?;
    with_roi(e, h, |_, ax| {
        if ax.is_3d() {
            Err("wait: interactive 3-D input is unsupported".into())
        } else {
            Ok(())
        }
    })?;
    let request = super::FigurePointerRequest {
        figure: located.figure,
        axes: h.axes.clone().ok_or(DELETED)?,
        mode: super::FigurePointerMode::Wait {
            object: h.object.recovery_key(),
        },
    };
    let mut completed = false;
    loop {
        if locate(e, h).is_err() {
            break;
        }
        super::figure_pointer::publish_frame(e, &request)?;
        match e.dlg_ask_raw(super::DialogRequest::FigurePointer(request.clone()), out)? {
            super::DialogReply::RoiActions(actions) => {
                if actions.len() > 256 {
                    return Err("wait: oversized ROI action reply".into());
                }
                for action in actions {
                    if !action.axes.same_object(&request.axes) {
                        continue;
                    }
                    if action.object.same_object(&h.object) {
                        completed |= matches!(
                            &action.kind,
                            super::RoiActionKind::Click { selection, .. } if selection == "double"
                        );
                    }
                    super::figure_pointer::apply_roi_action(e, action, out)?;
                }
                if completed {
                    break;
                }
            }
            super::DialogReply::RoiFigureClosed => {
                e.close_existing_figure(located.figure, &h.figure)?;
                break;
            }
            super::DialogReply::Cancelled => break,
            super::DialogReply::Unsupported => return Err(interactive("wait")),
            super::DialogReply::Failed(why) => return Err(format!("wait: {why}")),
            _ => return Err("wait: invalid figure pointer reply".into()),
        }
    }
    if completed && locate(e, h).is_ok() {
        with_roi(e, h, |roi, _| position_value(kind, roi))
    } else {
        Ok(Value::Matrix(Matrix::filled(0, 0, 0.)?))
    }
}

fn delete_legacy_roi(e: &mut Engine, h: &GraphicsHandle, out: &mut Execution) -> Result<()> {
    let label_id = with_roi(e, h, |roi, _| {
        Ok(roi.legacy.as_ref().and_then(|l| l.label_handle.clone()))
    })?;
    if let Some(label_id) = label_id {
        let located = locate(e, h)?;
        let mut figure = e.graphics_figure(located.figure)?.clone();
        let mut removed = false;
        if let Some(axes_id) = h.axes.as_ref()
            && let Some(axes) = figure
                .all_axes_mut()
                .find(|a| a.identity.same_object(axes_id))
        {
            axes.extras
                .texts
                .retain(|t| !t.identity.same_object(&label_id));
            removed = true;
        }
        if removed {
            e.publish_graphics_figure(located.figure, figure);
        }
    }
    super::image_roi::delete_roi(e, h, out)
}

/// Normalize 1-arg (`pos`) or 2-arg (`x, y`) position inputs into a single matrix `Value`.
fn normalize_position_input(who: &str, kind: LegacyKind, args: &[Value]) -> Result<Value> {
    match (kind, args) {
        (LegacyKind::Impoint, [x, y]) => {
            let xv = nums(who, x)?;
            let yv = nums(who, y)?;
            if xv.len() != 1 || yv.len() != 1 || !xv[0].is_finite() || !yv[0].is_finite() {
                return Err(format!("{who}: x and y must be finite scalars"));
            }
            Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                2,
                &[xv[0], yv[0]],
            )?))
        }
        (LegacyKind::Imline | LegacyKind::Imdistline, [x, y]) => {
            let xv = nums(who, x)?;
            let yv = nums(who, y)?;
            if xv.len() != 2 || yv.len() != 2 || xv.iter().chain(&yv).any(|v| !v.is_finite()) {
                return Err(format!("{who}: x and y must be finite 2-element vectors"));
            }
            Ok(Value::Matrix(Matrix::from_column_slice(
                2,
                2,
                &[xv[0], xv[1], yv[0], yv[1]],
            )?))
        }
        (LegacyKind::Impoly | LegacyKind::Imfreehand, [x, y]) => {
            let xv = nums(who, x)?;
            let yv = nums(who, y)?;
            if xv.len() != yv.len()
                || xv.len() < 2
                || xv.len() > MAX_ROI_POINTS
                || xv.iter().chain(&yv).any(|v| !v.is_finite())
            {
                return Err(format!(
                    "{who}: x and y must be finite vectors of equal length (>= 2)"
                ));
            }
            let mut data = Vec::with_capacity(xv.len() * 2);
            data.extend_from_slice(&xv);
            data.extend_from_slice(&yv);
            Ok(Value::Matrix(Matrix::from_column_vec(xv.len(), 2, data)?))
        }
        (_, [pos]) => {
            // Validate shape/finiteness now and return canonical matrix.
            let mut scratch = RoiObject::new(kind.shape());
            set_roi_geometry(who, kind, &mut scratch, pos)?;
            position_value(kind, &scratch)
        }
        _ => Err(format!("{who}: invalid position arguments")),
    }
}

/// Write validated position into `roi` geometry fields.
fn set_roi_geometry(who: &str, kind: LegacyKind, roi: &mut RoiObject, pos: &Value) -> Result<()> {
    if matches!(pos, Value::Text(_) | Value::Complex(_)) {
        return Err(format!("{who}: position must be a real numeric array"));
    }
    let dims = pos.dims();
    match kind {
        LegacyKind::Imrect => {
            let v = nums(who, pos)?;
            if dims.len() != 2 || !(dims[0] == 1 || dims[1] == 1) || v.len() != 4 {
                return Err(format!(
                    "{who}: position must be a 1-by-4 vector [xmin ymin width height]"
                ));
            }
            if v.iter().any(|x| !x.is_finite()) || v[2] < 0. || v[3] < 0. {
                return Err(format!(
                    "{who}: position must be finite with nonnegative width and height"
                ));
            }
            roi.position = v;
        }
        LegacyKind::Imellipse => {
            let v = nums(who, pos)?;
            if dims.len() != 2 || !(dims[0] == 1 || dims[1] == 1) || v.len() != 4 {
                return Err(format!(
                    "{who}: position must be a 1-by-4 vector [xmin ymin width height]"
                ));
            }
            if v.iter().any(|x| !x.is_finite()) || v[2] < 0. || v[3] < 0. {
                return Err(format!(
                    "{who}: position must be finite with nonnegative width and height"
                ));
            }
            roi.center = Some([v[0] + v[2] / 2., v[1] + v[3] / 2.]);
            roi.semi_axes = Some([v[2] / 2., v[3] / 2.]);
            roi.rotation = 0.;
        }
        LegacyKind::Impoint => {
            let v = nums(who, pos)?;
            if dims.len() != 2 || !(dims[0] == 1 || dims[1] == 1) || v.len() != 2 {
                return Err(format!("{who}: position must be a 1-by-2 vector [x y]"));
            }
            if v.iter().any(|x| !x.is_finite()) {
                return Err(format!("{who}: position must be finite"));
            }
            roi.position = v;
        }
        LegacyKind::Imline | LegacyKind::Imdistline => {
            let v = nums(who, pos)?;
            if *dims != [2, 2] || v.len() != 4 {
                return Err(format!(
                    "{who}: position must be a 2-by-2 matrix [x1 y1; x2 y2]"
                ));
            }
            if v.iter().any(|x| !x.is_finite()) {
                return Err(format!("{who}: position must be finite"));
            }
            // Column-major [x1, x2, y1, y2] -> row-major [x1, y1, x2, y2].
            roi.position = vec![v[0], v[2], v[1], v[3]];
        }
        LegacyKind::Impoly | LegacyKind::Imfreehand => {
            let v = nums(who, pos)?;
            if dims.len() != 2 || dims[1] != 2 || dims[0] < 2 || dims[0] > MAX_ROI_POINTS {
                return Err(format!(
                    "{who}: position must be an N-by-2 matrix with at least 2 vertices"
                ));
            }
            if v.iter().any(|x| !x.is_finite()) {
                return Err(format!("{who}: position must be finite"));
            }
            let n = dims[0];
            roi.position = (0..n).flat_map(|r| [v[r], v[n + r]]).collect();
        }
    }
    Ok(())
}

/// Read the legacy `getPosition` matrix for `roi`.
fn position_value(kind: LegacyKind, roi: &RoiObject) -> Result<Value> {
    match kind {
        LegacyKind::Imrect => {
            if roi.position.len() != 4 {
                return Ok(Value::Matrix(Matrix::filled(0, 0, 0.)?));
            }
            Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                4,
                &roi.position,
            )?))
        }
        LegacyKind::Imellipse => {
            let (Some([cx, cy]), Some([a, b])) = (roi.center, roi.semi_axes) else {
                return Ok(Value::Matrix(Matrix::filled(0, 0, 0.)?));
            };
            Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                4,
                &[cx - a, cy - b, 2. * a, 2. * b],
            )?))
        }
        LegacyKind::Impoint => {
            if roi.position.len() != 2 {
                return Ok(Value::Matrix(Matrix::filled(0, 0, 0.)?));
            }
            Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                2,
                &roi.position,
            )?))
        }
        LegacyKind::Imline | LegacyKind::Imdistline => {
            if roi.position.len() != 4 {
                return Ok(Value::Matrix(Matrix::filled(0, 0, 0.)?));
            }
            let p = &roi.position;
            // Row-major [x1, y1, x2, y2] -> column-major [x1, x2, y1, y2].
            Ok(Value::Matrix(Matrix::from_column_slice(
                2,
                2,
                &[p[0], p[2], p[1], p[3]],
            )?))
        }
        LegacyKind::Impoly | LegacyKind::Imfreehand => {
            let n = roi.position.len() / 2;
            let mut data = Vec::with_capacity(n * 2);
            for r in 0..n {
                data.push(roi.position[2 * r]);
            }
            for r in 0..n {
                data.push(roi.position[2 * r + 1]);
            }
            Ok(Value::Matrix(Matrix::from_column_vec(n, 2, data)?))
        }
    }
}

/// Share the constrained setter path with pointer moves and reshapes. Legacy
/// callbacks receive getPosition coordinates, including ellipse bounding boxes.
pub fn apply_drag_position(
    e: &mut Engine,
    h: &GraphicsHandle,
    candidate: &RoiObject,
    out: &mut Execution,
) -> Result<()> {
    let kind = candidate.legacy.as_ref().ok_or(DELETED)?.kind;
    let pos = position_value(kind, candidate)?;
    let constrained = constrain_position(e, h, pos, out)?;
    apply_position_and_notify(e, h, kind, &constrained, true, out)
}

fn constrain_position(
    e: &mut Engine,
    h: &GraphicsHandle,
    pos: Value,
    out: &mut Execution,
) -> Result<Value> {
    let constraint = with_roi(e, h, |roi, _| {
        Ok(roi
            .legacy
            .as_ref()
            .and_then(|l| l.constraint_fcn.as_ref())
            .map(|v| v.get::<Value>().clone()))
    })?;
    if let Some(Value::Container(Array::Handle(fh))) = constraint {
        e.call_handle(&fh, vec![pos], 1, None, out)?
            .into_iter()
            .next()
            .ok_or_else(|| "setConstrainedPosition: constraint function returned no value".into())
    } else {
        Ok(pos)
    }
}

/// Apply new position to `h`, update `imdistline` label if needed, and fire
/// `addNewPositionCallback` callbacks in registration order.
fn apply_position_and_notify(
    e: &mut Engine,
    h: &GraphicsHandle,
    kind: LegacyKind,
    pos_val: &Value,
    drag: bool,
    out: &mut Execution,
) -> Result<()> {
    let mut scratch = with_roi(e, h, |roi, _| Ok(roi.clone()))?;
    set_roi_geometry("setPosition", kind, &mut scratch, pos_val)?;
    if drag {
        let unchanged = with_roi(e, h, |roi, _| {
            Ok(roi.position == scratch.position
                && roi.center == scratch.center
                && roi.semi_axes == scratch.semi_axes
                && roi.rotation == scratch.rotation)
        })?;
        if unchanged {
            // The release can repeat the last position, or distinct pointer
            // positions can constrain to the same geometry. Neither notifies.
            if !scratch.selected {
                update_rois(e, h, |rois, i| {
                    rois[i].selected = true;
                    Ok(())
                })?;
            }
            return Ok(());
        }
        scratch.selected = true;
    }
    let new_pos = position_value(kind, &scratch)?;

    let distline_label = if kind == LegacyKind::Imdistline {
        let fmt = scratch
            .legacy
            .as_ref()
            .map(|l| l.label_formatter.clone())
            .unwrap_or_else(|| "%0.2f".into());
        let dist = distline_distance(&scratch)?;
        let formatted = format_distline_label(e, &fmt, dist, out)?;
        Some((distline_midpoint(&scratch), formatted))
    } else {
        None
    };

    let mut callbacks: Vec<FunctionHandle> = Vec::new();
    update_distline_with_label(e, h, |roi, text| {
        roi.position = scratch.position.clone();
        roi.center = scratch.center;
        roi.semi_axes = scratch.semi_axes;
        roi.rotation = scratch.rotation;
        roi.selected = scratch.selected;
        if let Some(([mx, my], formatted)) = &distline_label
            && let Some(t) = text
        {
            t.position = [*mx, *my, 0.];
            t.string = formatted.clone();
            t.string_lines = None;
        }
        if let Some(legacy) = &roi.legacy {
            for (_, cb) in &legacy.callbacks {
                if let Value::Container(Array::Handle(fh)) = cb.get::<Value>() {
                    callbacks.push(fh.clone());
                }
            }
        }
        Ok(())
    })?;

    for fh in callbacks {
        e.check_cancel()?;
        e.ui.callback_stack.push(h.clone());
        let result = e.call_handle(&fh, vec![new_pos.clone()], 0, None, out);
        e.ui.callback_stack.pop();
        if let Err(err) = result {
            e.check_cancel()?;
            e.clear_raised_error();
            let _ = e.lng_warn(
                &format!("Error executing new-position callback: {err}"),
                "MATLAB:ui:CallbackError",
                out,
            );
        }
    }
    Ok(())
}

/// Update a ROI and (if it is an `imdistline` with a backing label) its `TextObject`.
fn update_distline_with_label(
    e: &mut Engine,
    h: &GraphicsHandle,
    f: impl FnOnce(&mut RoiObject, Option<&mut TextObject>) -> Result<()>,
) -> Result<()> {
    let located = locate(e, h)?;
    let mut figure = e.graphics_figure(located.figure)?.clone();
    let axes_id = h.axes.clone().ok_or(DELETED)?;
    let axes = figure
        .all_axes_mut()
        .find(|a| a.identity.same_object(&axes_id))
        .ok_or(DELETED)?;
    let index = axes
        .extras
        .rois
        .iter()
        .position(|r| r.identity.same_object(&h.object))
        .ok_or(DELETED)?;
    let label_id = axes.extras.rois[index]
        .legacy
        .as_ref()
        .and_then(|l| l.label_handle.clone());
    let text_index = label_id.and_then(|id| {
        axes.extras
            .texts
            .iter()
            .position(|t| t.identity.same_object(&id))
    });
    let Axes { extras, .. } = axes;
    let roi = &mut extras.rois[index];
    let text = text_index.map(|i| &mut extras.texts[i]);
    f(roi, text)?;
    roi.validate()?;
    e.check_cancel()?;
    e.publish_graphics_figure(located.figure, figure);
    Ok(())
}

fn require_distline(name: &str, kind: LegacyKind) -> Result<()> {
    if kind != LegacyKind::Imdistline {
        return Err(format!(
            "{name} is only defined for imdistline objects, not {}",
            kind.class_name()
        ));
    }
    Ok(())
}

fn distline_distance(roi: &RoiObject) -> Result<f64> {
    if roi.position.len() != 4 {
        return Err("imdistline: the line has no position yet".into());
    }
    let dx = roi.position[2] - roi.position[0];
    let dy = roi.position[3] - roi.position[1];
    Ok(dx.hypot(dy))
}

fn distline_angle(roi: &RoiObject) -> Result<f64> {
    if roi.position.len() != 4 {
        return Err("imdistline: the line has no position yet".into());
    }
    let dx = roi.position[2] - roi.position[0];
    let dy = roi.position[3] - roi.position[1];
    let angle = dy.atan2(dx).to_degrees().rem_euclid(180.);
    Ok(if angle >= 180. { 0. } else { angle })
}

fn distline_midpoint(roi: &RoiObject) -> [f64; 2] {
    if roi.position.len() == 4 {
        [
            0.5 * (roi.position[0] + roi.position[2]),
            0.5 * (roi.position[1] + roi.position[3]),
        ]
    } else {
        [0., 0.]
    }
}

fn format_distline_label(
    e: &mut Engine,
    fmt: &str,
    dist: f64,
    out: &mut Execution,
) -> Result<String> {
    let val = e.call(
        "sprintf",
        vec![
            Value::Text(fmt.to_owned()),
            Value::Matrix(Matrix::scalar(dist)),
        ],
        out,
    )?;
    match val {
        Value::Text(s) => Ok(s),
        other => Ok(format!("{other:?}")),
    }
}

/// `fcn = makeConstrainToRectFcn(type, xlim, ylim)`
fn make_constrain_to_rect_fcn(a: &[Value]) -> Result<Value> {
    const F: &str = "makeConstrainToRectFcn";
    arity(F, a, 3, 3)?;
    let Value::Text(kind_text) = &a[0] else {
        return Err(format!(
            "{F}: type must be a character vector or string scalar"
        ));
    };
    let xlim = nums(F, &a[1])?;
    let ylim = nums(F, &a[2])?;
    if xlim.len() != 2 || ylim.len() != 2 || xlim.iter().chain(&ylim).any(|v| !v.is_finite()) {
        return Err(format!(
            "{F}: xlim and ylim must be finite 2-element vectors"
        ));
    }
    if xlim[0] > xlim[1] || ylim[0] > ylim[1] {
        return Err(format!(
            "{F}: xlim and ylim must be nondecreasing [min max]"
        ));
    }
    let source = match kind_text.to_ascii_lowercase().as_str() {
        "impoint" => "@(pos) [min(max(pos(1), xmin), xmax), min(max(pos(2), ymin), ymax)]",
        "imrect" | "imellipse" => {
            "@(pos) [min(max(pos(1), xmin), xmax - min(max(pos(3), 0), xmax - xmin)), \
                     min(max(pos(2), ymin), ymax - min(max(pos(4), 0), ymax - ymin)), \
                     min(max(pos(3), 0), xmax - xmin), \
                     min(max(pos(4), 0), ymax - ymin)]"
        }
        "imline" | "imdistline" | "impoly" | "imfreehand" => {
            "@(pos) [(max(pos(:,1)) - min(pos(:,1)) <= xmax - xmin) .* \
                     (pos(:,1) + max(0, xmin - min(pos(:,1))) - max(0, max(pos(:,1)) - xmax)) + \
                     (max(pos(:,1)) - min(pos(:,1)) > xmax - xmin) .* min(max(pos(:,1), xmin), xmax), \
                     (max(pos(:,2)) - min(pos(:,2)) <= ymax - ymin) .* \
                     (pos(:,2) + max(0, ymin - min(pos(:,2))) - max(0, max(pos(:,2)) - ymax)) + \
                     (max(pos(:,2)) - min(pos(:,2)) > ymax - ymin) .* min(max(pos(:,2), ymin), ymax)]"
        }
        other => {
            return Err(format!(
                "{F}: unsupported ROI type '{other}'; use 'imrect', 'imellipse', 'impoly', 'imline', 'impoint', or 'imfreehand'"
            ));
        }
    };
    let captured = vec![
        ("xmin".into(), Array::Numeric(Matrix::scalar(xlim[0]))),
        ("xmax".into(), Array::Numeric(Matrix::scalar(xlim[1]))),
        ("ymin".into(), Array::Numeric(Matrix::scalar(ylim[0]))),
        ("ymax".into(), Array::Numeric(Matrix::scalar(ylim[1]))),
    ];
    build_anonymous_handle(source, captured)
}

fn identity_constraint_handle() -> Result<Value> {
    build_anonymous_handle("@(pos) pos", Vec::new())
}

fn build_anonymous_handle(source: &str, captured: Vec<(String, Array)>) -> Result<Value> {
    match crate::syntax::parse_expression(source)? {
        crate::syntax::Expr::Anonymous(function) => Ok(Value::Container(Array::Handle(
            FunctionHandle::anonymous(function, captured),
        ))),
        _ => Err("internal error: expected anonymous function expression".into()),
    }
}

fn points_matrix(rows: &[[f64; 2]]) -> Result<Value> {
    let mut data = Vec::with_capacity(rows.len() * 2);
    for axis in 0..2 {
        data.extend(rows.iter().map(|p| p[axis]));
    }
    Ok(Value::Matrix(Matrix::from_column_vec(rows.len(), 2, data)?))
}

fn parse_bool_flag(value: &Value, what: &str) -> Result<bool> {
    let wrong = || format!("{what}: value must be true, false, 'on', or 'off'");
    match value {
        Value::Text(s) if s.eq_ignore_ascii_case("on") => Ok(true),
        Value::Text(s) if s.eq_ignore_ascii_case("off") => Ok(false),
        Value::Text(_) => Err(wrong()),
        _ => match basic::numbers(value).as_deref() {
            Some([v]) if *v == 1. => Ok(true),
            Some([v]) if *v == 0. => Ok(false),
            _ => Err(wrong()),
        },
    }
}

fn parse_color(value: &Value, what: &str) -> Result<[f64; 3]> {
    if !matches!(value, Value::Text(_))
        && let Some(v) = basic::numbers(value)
    {
        if v.len() == 3 && v.iter().all(|x| x.is_finite() && (0. ..=1.).contains(x)) {
            return Ok([v[0], v[1], v[2]]);
        }
        return Err(format!(
            "{what}: color must be an RGB triplet in [0, 1], a color name, or a hex code"
        ));
    }
    plot_properties::color(value)
        .map(|rgb| rgb.map(|c| f64::from(c) / 255.))
        .map_err(|_| {
            format!("{what}: color must be an RGB triplet in [0, 1], a color name, or a hex code")
        })
}

fn is_empty_matrix(v: &Value) -> bool {
    matches!(v, Value::Matrix(m) if m.is_empty())
}

fn store_prop(roi: &mut RoiObject, key: &str, value: Value) {
    let value = crate::plot::HostValue::new(value);
    match roi.stored.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => roi.stored.push((key.to_owned(), value)),
    }
}

/// Returns the legacy class name for `h` if it is a legacy ROI in `figure`.
pub fn class_name_in(
    figure: Option<&crate::plot::Figure>,
    h: &GraphicsHandle,
) -> Option<&'static str> {
    let figure = figure?;
    let axes_id = h.axes.as_ref()?;
    let axes = figure
        .all_axes()
        .find(|(_, a)| a.identity.same_object(axes_id))?
        .1;
    axes.extras
        .rois
        .iter()
        .find(|r| r.identity.same_object(&h.object))
        .and_then(|r| r.legacy.as_ref())
        .map(|l| l.kind.class_name())
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_roi_legacy` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_roi_legacy, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_roi_legacy::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_roi_legacy::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
