//! `images.roi` region-of-interest objects, implemented from the public
//! MathWorks reference pages (no MathWorks code).
//!
//! A ROI is a graphics handle (`GraphicsKind::Roi(shape)`) owned by an axes;
//! the record lives in `plot::RoiObject` and is drawn as ordinary patch and
//! line series. This module holds the constructors (`images.roi.<Class>(...)`
//! and `draw<class>(...)`), the property table (`props`) and the methods
//! (`mask`: createMask, inROI; here: bringToFront, addlistener, wait, ...).
//!
//! Desktop draw* forms use the blocking figure pointer protocol. The engine
//! also supports explicit geometry without a desktop host.
//!
//! Adding a class: a `plot::RoiShape` variant (see `plot/roi.rs`), its
//! property list in `props` (one constant), and its `draw*` name in [`handles`].
use super::graphics_handles::{Located, handle, select_live_axes};
use super::image_color::arity;
use super::{Engine, Execution, Value};
use crate::plot::{MAX_ROI_LISTENERS, MAX_ROIS, RoiObject, RoiShape};
use crate::syntax::Expr;
use crate::{
    Array, CellArray, CharacterRow, GraphicsArray, GraphicsHandle, GraphicsKind, LogicalMatrix,
    Result, StructArray,
};
use std::sync::Arc;

pub(super) mod mask;
mod props;

/// The events a listener can be attached to.
const EVENTS: &[&str] = &[
    "DeletingROI",
    "DrawingStarted",
    "DrawingFinished",
    "MovingROI",
    "ROIMoved",
    "ROIClicked",
];
const METHODS: &[&str] = &[
    "addlistener",
    "beginDrawingFromPoint",
    "bringToFront",
    "createMask",
    "delete",
    "draw",
    "inROI",
    "isvalid",
    "wait",
];

/// Function names this module claims.
pub fn handles(name: &str) -> bool {
    RoiShape::from_draw_function(name).is_some()
        || matches!(
            name,
            "createMask" | "inROI" | "bringToFront" | "beginDrawingFromPoint"
        )
}

/// Names answered here when the first argument is a ROI handle: the ROI
/// methods and the object queries the graphics builtins do not know.
pub fn method(name: &str) -> bool {
    matches!(
        name,
        "createMask"
            | "inROI"
            | "bringToFront"
            | "beginDrawingFromPoint"
            | "draw"
            | "wait"
            | "delete"
            | "addlistener"
            | "class"
            | "isa"
            | "properties"
            | "fieldnames"
            | "methods"
            | "ismethod"
    )
}

/// A non-empty handle array of ROIs only.
pub fn is_roi(value: &Value) -> bool {
    let Value::Container(Array::Graphics(handles)) = value else {
        return false;
    };
    !handles.is_empty()
        && (0..handles.len()).all(|i| {
            handles
                .get_linear(i)
                .is_ok_and(|h| matches!(h.kind(), GraphicsKind::Roi(_)))
        })
}

/// `get(roi)` with no property name is answered here; the named forms go
/// through the graphics property path into [`get_property`].
pub(super) fn all_properties_query(name: &str, args: &[Value]) -> bool {
    name == "get" && args.len() == 1
}

/// Whether `name` (any case) is a property of the class.
pub fn is_property(shape: RoiShape, name: &str) -> bool {
    props::find(shape, name).is_some()
}

/// `images.roi.<Class>` and `images.roi.<Class>(...)`; None for any other
/// expression (a variable named `images` wins).
pub fn eval(e: &mut Engine, expr: &Expr, out: &mut Execution) -> Result<Option<Value>> {
    let (chain, args) = match expr {
        Expr::Index(base, args) => (base.as_ref(), Some(args.as_slice())),
        _ => (expr, None),
    };
    let Expr::Field(inner, class) = chain else {
        return Ok(None);
    };
    let Expr::Field(root, namespace) = inner.as_ref() else {
        return Ok(None);
    };
    if namespace != "roi" || !matches!(root.as_ref(), Expr::Name(n) if n == "images") {
        return Ok(None);
    }
    let Some(shape) = RoiShape::from_name(class) else {
        return Ok(None);
    };
    if e.contains_array("images") {
        return Ok(None);
    }
    let values = match args {
        Some(args) => e.function_arguments(args, None, out)?,
        None => Vec::new(),
    };
    create(e, shape, shape.class_name(), &values, false, out).map(Some)
}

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
    if let Some(shape) = RoiShape::from_draw_function(name) {
        return Ok(vec![create(e, shape, name, &a, true, out)?]);
    }
    if a.is_empty() {
        return Err(format!("{name}: not enough input arguments"));
    }
    if !is_roi(&a[0]) {
        return Err(format!(
            "{name}: the first argument must be an images.roi object"
        ));
    }
    if let Some(value) = super::image_roi_legacy::call_if_legacy(e, name, &a, out)? {
        e.check_cancel()?;
        return Ok(vec![value]);
    }
    let value = match name {
        "createMask" => mask::create_mask(e, &a)?,
        "inROI" => mask::in_roi(e, &a)?,
        "bringToFront" => {
            arity(name, &a, 1, 1)?;
            bring_to_front(e, &a[0])?;
            Value::Void
        }
        "addlistener" => add_listener(e, &a)?,
        "delete" => {
            arity(name, &a, 1, 1)?;
            let Value::Container(Array::Graphics(handles)) = &a[0] else {
                unreachable!()
            };
            for i in 0..handles.len() {
                delete_roi(e, handles.get_linear(i)?, out)?;
            }
            Value::Void
        }
        "beginDrawingFromPoint" | "draw" => {
            arity(
                name,
                &a,
                if name == "draw" { 1 } else { 2 },
                if name == "draw" { 1 } else { 2 },
            )?;
            let h = scalar(name, &a[0])?.clone();
            let (mut roi, is3d) = with_roi(e, &h, |r, ax| Ok((r.clone(), ax.is_3d())))?;
            if is3d || roi.shape == RoiShape::Cuboid {
                return Err(format!("{name}: interactive 3-D drawing is unsupported"));
            }
            let mode = if name == "draw" {
                super::FigurePointerMode::Draw { shape: roi.shape }
            } else {
                let point = super::image_color::nums(name, &a[1])?;
                if point.len() != 2 || point.iter().any(|v| !v.is_finite()) {
                    return Err(format!("{name}: the start point must be finite [x y]"));
                }
                super::FigurePointerMode::DrawFrom {
                    shape: roi.shape,
                    start: [point[0], point[1]],
                }
            };
            let located = locate(e, &h)?;
            let request = super::FigurePointerRequest {
                figure: located.figure,
                axes: h.axes.clone().ok_or(DELETED)?,
                mode,
            };
            let points = super::figure_pointer::request(e, name, request, out).map_err(|err| {
                if err.contains("interactive input needs") {
                    interactive(name)
                } else {
                    err
                }
            })?;
            super::figure_pointer::draw_geometry(name, &mut roi, &points)?;
            update_rois(e, &h, |r, i| {
                super::figure_pointer::RoiGeometry::of(&roi).put(&mut r[i]);
                Ok(())
            })?;
            Value::Void
        }
        "wait" => {
            arity(name, &a, 1, 1)?;
            let h = scalar(name, &a[0])?.clone();
            let located = locate(e, &h)?;
            with_roi(e, &h, |_, ax| {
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
            loop {
                if locate(e, &h).is_err() {
                    break;
                }
                super::figure_pointer::publish_frame(e, &request)?;
                match e.dlg_ask_raw(super::DialogRequest::FigurePointer(request.clone()), out)? {
                    super::DialogReply::RoiActions(actions) => {
                        if actions.len() > 256 {
                            return Err("wait: oversized ROI action reply".into());
                        }
                        let mut done = false;
                        for action in actions {
                            if !action.axes.same_object(&request.axes) {
                                continue;
                            }
                            if action.object.same_object(&h.object) {
                                done |= matches!(&action.kind, super::RoiActionKind::Click{selection,..} if selection=="double");
                            }
                            super::figure_pointer::apply_roi_action(e, action, out)?;
                        }
                        if done {
                            break;
                        }
                    }
                    super::DialogReply::RoiFigureClosed => {
                        e.close_existing_figure(located.figure, &h.figure)?;
                        break;
                    }
                    super::DialogReply::Cancelled => break,
                    super::DialogReply::Unsupported => return Err(interactive(name)),
                    super::DialogReply::Failed(why) => return Err(format!("wait: {why}")),
                    _ => return Err("wait: invalid figure pointer reply".into()),
                }
            }
            Value::Void
        }
        "class" => {
            arity(name, &a, 1, 1)?;
            Value::Text(class_of(&a[0]).into())
        }
        "isa" => {
            arity(name, &a, 2, 2)?;
            let Value::Text(class) = &a[1] else {
                return Err("isa: the class name must be text".into());
            };
            let own = class_of(&a[0]);
            Value::Logical(LogicalMatrix::scalar(
                class == own || matches!(class.as_str(), "handle" | "images.roi.ROI"),
            ))
        }
        "properties" | "fieldnames" => {
            arity(name, &a, 1, 1)?;
            let shape = shape_of(scalar(name, &a[0])?);
            names_cell(e, props::names(shape))?
        }
        "methods" => {
            arity(name, &a, 1, 1)?;
            names_cell(e, methods_of(shape_of(scalar(name, &a[0])?)))?
        }
        "ismethod" => {
            arity(name, &a, 2, 2)?;
            let Value::Text(method) = &a[1] else {
                return Err("ismethod: the method name must be text".into());
            };
            let shape = shape_of(scalar(name, &a[0])?);
            Value::Logical(LogicalMatrix::scalar(
                methods_of(shape).contains(&method.as_str()),
            ))
        }
        "get" => {
            arity(name, &a, 1, 1)?;
            get_property(e, scalar(name, &a[0])?, &[])?
        }
        _ => return Err(format!("{name}: not an images.roi method")),
    };
    e.check_cancel()?;
    Ok(vec![value])
}

/// The message of every form that needs pointer events.
pub(super) fn interactive(name: &str) -> String {
    format!(
        "{name}: interactive ROI drawing needs the desktop figure; give the position as name-value arguments in headless and browser hosts"
    )
}

pub(super) fn scalar<'a>(name: &str, value: &'a Value) -> Result<&'a GraphicsHandle> {
    handle(value).map_err(|_| format!("{name}: expected one images.roi object, not an array"))
}

fn shape_of(h: &GraphicsHandle) -> RoiShape {
    match h.kind() {
        GraphicsKind::Roi(shape) => shape,
        _ => unreachable!("checked by is_roi"),
    }
}

/// `class(roi)`: the class of the elements, or the common base name for a
/// mixed array.
fn class_of(value: &Value) -> &'static str {
    let Value::Container(Array::Graphics(handles)) = value else {
        return "images.roi.ROI";
    };
    let mut shapes = (0..handles.len())
        .filter_map(|i| handles.get_linear(i).ok())
        .map(|h| shape_of(h));
    match shapes.next() {
        Some(first) if shapes.all(|s| s == first) => first.class_name(),
        _ => "images.roi.ROI",
    }
}

fn methods_of(shape: RoiShape) -> Vec<&'static str> {
    METHODS
        .iter()
        .copied()
        .filter(|m| match *m {
            "createMask" => mask::has_mask(shape),
            "inROI" => mask::has_interior(shape),
            _ => true,
        })
        .collect()
}

pub(super) fn names_cell(e: &Engine, names: Vec<&'static str>) -> Result<Value> {
    let cells = names
        .into_iter()
        .map(|s| CharacterRow::from_text(s, &e.cancel).map(|c| Arc::new(Array::Character(c))))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        cells.len(),
        1,
        cells,
        &e.cancel,
    )?)))
}

pub(super) fn handle_value(e: &Engine, h: GraphicsHandle) -> Result<Value> {
    Ok(Value::Container(
        GraphicsArray::scalar(h, &e.cancel)?.into(),
    ))
}

pub(super) const DELETED: &str = "Invalid or deleted object.";

pub(super) fn locate(e: &Engine, h: &GraphicsHandle) -> Result<Located> {
    e.locate_graphics(h).map_err(|_| DELETED.to_owned())
}

/// Reads the live ROI behind `h` with the handle of its parent axes.
pub(super) fn with_roi<T>(
    e: &Engine,
    h: &GraphicsHandle,
    f: impl FnOnce(&RoiObject, &crate::plot::Axes) -> Result<T>,
) -> Result<T> {
    let located = locate(e, h)?;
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
    f(roi, axes)
}

/// Edits the ROI list of the axes that owns `h` and publishes the figure.
pub fn update_rois(
    e: &mut Engine,
    h: &GraphicsHandle,
    f: impl FnOnce(&mut Vec<RoiObject>, usize) -> Result<()>,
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
    f(&mut axes.extras.rois, index)?;
    for roi in &axes.extras.rois {
        roi.validate()?;
    }
    e.check_cancel()?;
    e.publish_graphics_figure(located.figure, figure);
    Ok(())
}

/// `get(roi, name)` and `roi.Name`; with no name, a struct of every property.
pub fn get_property(e: &mut Engine, h: &GraphicsHandle, args: &[Value]) -> Result<Value> {
    let shape = shape_of(h);
    let name = match args {
        [] => None,
        [Value::Text(name)] => Some(name.as_str()),
        [_] => return Err("get: the property name must be text".into()),
        _ => return Err("get: use get(roi) or get(roi, name)".into()),
    };
    let cancel = e.cancel.clone();
    let parent = |figure: &crate::plot::Figure, axes: &crate::plot::Axes| -> Result<Value> {
        Ok(Value::Container(
            GraphicsArray::scalar(
                GraphicsHandle::axes(&figure.identity, &axes.identity),
                &cancel,
            )?
            .into(),
        ))
    };
    let located = locate(e, h)?;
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
    match name {
        Some(name) => {
            let Some(prop) = props::find(shape, name) else {
                return Err(unrecognized(e, shape, name));
            };
            props::get(roi, prop, &parent(figure, axes)?)
        }
        None => {
            let parent = parent(figure, axes)?;
            let mut names = Vec::new();
            let mut slots = Vec::new();
            for name in props::names(shape) {
                let prop = props::find(shape, name).expect("listed property");
                names.push(name.to_owned());
                slots.push(Arc::new(props::get(roi, prop, &parent)?.array(&e.cancel)?));
            }
            Ok(Value::Container(Array::Struct(StructArray::from_slots(
                1, 1, names, slots, &e.cancel,
            )?)))
        }
    }
}

/// The error of a name that is not a property of the class.
fn unrecognized(e: &mut Engine, shape: RoiShape, name: &str) -> String {
    e.raise(
        props::unrecognized(shape, name),
        "MATLAB:class:InvalidProperty".into(),
    )
}

/// `set(roi, name, value, ...)` and `roi.Name = value`.
pub fn set_properties(e: &mut Engine, h: &GraphicsHandle, args: &[Value]) -> Result<()> {
    if args.is_empty() || args.len() > 64 || !args.len().is_multiple_of(2) {
        return Err("set requires 1..32 property/value pairs".into());
    }
    let shape = shape_of(h);
    let args = e.text_arguments(args.to_vec())?;
    let mut changes = Vec::with_capacity(args.len() / 2);
    for pair in args.as_chunks::<2>().0 {
        let Value::Text(name) = &pair[0] else {
            return Err("set: property names must be text".into());
        };
        let Some(prop) = props::find(shape, name) else {
            return Err(unrecognized(e, shape, name));
        };
        if prop.kind == props::Kind::Image {
            let image = handle(&pair[1]).map_err(|_| "Image must be an Image object")?;
            e.locate_graphics(image)
                .map_err(|_| "Image must be a live Image object")?;
            if !image
                .axes
                .as_ref()
                .zip(h.axes.as_ref())
                .is_some_and(|(a, b)| a.same_object(b))
            {
                return Err("Image must belong to the ROI parent axes".into());
            }
        }
        changes.push((prop, &pair[1]));
    }
    update_rois(e, h, |rois, index| {
        for (prop, value) in changes {
            props::set(&mut rois[index], prop, value, false)?;
        }
        Ok(())
    })
}

/// `images.roi.<Class>(ax, Name, Value, ...)` and `draw<class>(...)`.
/// `draw` is the function form; missing geometry uses the desktop pointer.
fn create(
    e: &mut Engine,
    shape: RoiShape,
    who: &str,
    args: &[Value],
    draw: bool,
    out: &mut Execution,
) -> Result<Value> {
    e.check_cancel()?;
    let args = e.text_arguments(args.to_vec())?;
    let mut explicit_image = None;
    let (mut target, rest) = match args.first() {
        Some(value @ Value::Container(Array::Graphics(_))) => {
            if shape == RoiShape::AssistedFreehand
                && handle(value).is_ok_and(|h| h.kind() == GraphicsKind::Image)
            {
                explicit_image = Some(value.clone());
            }
            let h = handle(value)
                .ok()
                .filter(|h| h.kind() == GraphicsKind::Axes || explicit_image.is_some())
                .ok_or_else(|| format!("{who}: the first argument must be an axes handle"))?;
            (Some(e.locate_graphics(h)?), &args[1..])
        }
        _ => (None, &args[..]),
    };
    if rest.len() > 64 || !rest.len().is_multiple_of(2) {
        return Err(format!("{who}: expected up to 32 name-value arguments"));
    }
    let mut roi = RoiObject::new(shape);
    if let Some(image) = explicit_image {
        props::set(&mut roi, props::find(shape, "Image").unwrap(), &image, true)?;
    }
    for pair in rest.as_chunks::<2>().0 {
        let Value::Text(name) = &pair[0] else {
            return Err(format!("{who}: argument names must be text"));
        };
        let Some(prop) = props::find(shape, name) else {
            return Err(unrecognized(e, shape, name));
        };
        if props::is_parent(prop) {
            if target.is_some() {
                return Err(format!(
                    "{who}: give one axes, not both a leading handle and Parent"
                ));
            }
            let h = handle(&pair[1])
                .ok()
                .filter(|h| h.kind() == GraphicsKind::Axes)
                .ok_or_else(|| format!("{who}: Parent must be an axes handle"))?;
            target = Some(e.locate_graphics(h)?);
        } else {
            props::set(&mut roi, prop, &pair[1], true)?;
        }
    }
    roi.validate()?;
    let needs_drawing = (draw
        || matches!(
            shape,
            RoiShape::Polygon
                | RoiShape::Polyline
                | RoiShape::Freehand
                | RoiShape::Cuboid
                | RoiShape::AssistedFreehand
        ))
        && !roi.is_defined();
    if needs_drawing && (e.host_io.is_none() || !draw || shape == RoiShape::Cuboid) {
        return Err(interactive(who));
    }

    // An explicit Image determines the parent when no axes was supplied.
    if shape == RoiShape::AssistedFreehand && target.is_none() {
        let image = props::get(&roi, props::find(shape, "Image").unwrap(), &Value::Void)?;
        if let Ok(h) = handle(&image) {
            target = Some(
                e.locate_graphics(h)
                    .map_err(|_| "Image must be a live Image object")?,
            );
        }
    }
    let id = target.map_or(e.current_figure, |t| t.figure);
    // graphics_figure also resolves uiaxes backing figures.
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
    if shape == RoiShape::AssistedFreehand {
        let prop = props::find(shape, "Image").unwrap();
        let value = props::get(&roi, prop, &Value::Void)?;
        if let Ok(image) = handle(&value) {
            e.locate_graphics(image)
                .map_err(|_| "Image must be a live Image object")?;
            if !image
                .axes
                .as_ref()
                .is_some_and(|a| a.same_object(&figure.axes.identity))
            {
                return Err("Image must belong to the ROI parent axes".into());
            }
        } else {
            let image =
                figure.axes.extras.images.last().ok_or(
                    "AssistedFreehand needs an Image or a parent axes containing an image",
                )?;
            let h = GraphicsHandle::axes_object(
                &figure.identity,
                &figure.axes.identity,
                &image.identity,
                GraphicsKind::Image,
            );
            props::set(&mut roi, prop, &handle_value(e, h)?, true)?;
        }
    }
    if needs_drawing {
        if figure.axes.is_3d() {
            return Err(format!(
                "{who}: interactive drawing supports only 2-D axes; 3-D axes are unsupported"
            ));
        }
        // Publish the target before waiting; no ROI is committed on cancellation.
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
    }
    if shape == RoiShape::Cuboid && !figure.axes.is_3d() {
        figure.axes.view = crate::plot::view3d::VIEW_3D;
    }
    if figure.axes.extras.rois.len() >= MAX_ROIS {
        return Err(format!(
            "{who}: the axes already holds {MAX_ROIS} ROI objects"
        ));
    }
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

/// The ROI moves to the end of its axes' list, which is drawn last.
fn bring_to_front(e: &mut Engine, target: &Value) -> Result<()> {
    let Value::Container(Array::Graphics(handles)) = target else {
        return Err("bringToFront: expected an images.roi object".into());
    };
    for i in 0..handles.len() {
        let h = handles.get_linear(i)?.clone();
        update_rois(e, &h, |rois, index| {
            let roi = rois.remove(index);
            rois.push(roi);
            Ok(())
        })?;
    }
    Ok(())
}

/// `addlistener(roi, event, callback)`: the listener is stored on the ROI;
/// the events themselves come from pointer interaction.
fn add_listener(e: &mut Engine, a: &[Value]) -> Result<Value> {
    arity("addlistener", a, 3, 3)?;
    let h = scalar("addlistener", &a[0])?.clone();
    let Value::Text(event) = &a[1] else {
        return Err("addlistener: the event name must be text".into());
    };
    let Some(event) = EVENTS.iter().find(|n| n.eq_ignore_ascii_case(event)) else {
        return Err(format!(
            "addlistener: '{event}' is not an event of {}; use one of {}",
            shape_of(&h).class_name(),
            EVENTS.join(", ")
        ));
    };
    if !matches!(&a[2], Value::Container(Array::Handle(_))) {
        return Err("addlistener: the callback must be a function handle".into());
    }
    let callback = a[2].clone();
    update_rois(e, &h, |rois, index| {
        if rois[index].listeners.len() >= MAX_ROI_LISTENERS {
            return Err(format!(
                "addlistener: a ROI holds at most {MAX_ROI_LISTENERS} listeners"
            ));
        }
        rois[index].listeners.push((
            (*event).to_owned(),
            crate::plot::HostValue::new(callback.clone()),
        ));
        Ok(())
    })?;
    // The listener record: source, event and callback.
    let fields: Vec<(&str, Array)> = vec![
        ("Source", a[0].clone().array(&e.cancel)?),
        (
            "EventName",
            Array::Character(CharacterRow::from_text(event, &e.cancel)?),
        ),
        ("Callback", a[2].clone().array(&e.cancel)?),
        (
            "Enabled",
            Value::Logical(LogicalMatrix::scalar(true)).array(&e.cancel)?,
        ),
    ];
    let (names, slots): (Vec<String>, Vec<Arc<Array>>) = fields
        .into_iter()
        .map(|(n, v)| (n.to_owned(), Arc::new(v)))
        .unzip();
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?)))
}

/// Deletion callbacks see a live source. Retire listeners first to make recursive
/// delete callbacks finite; a callback may itself delete the object or figure.
pub fn delete_roi(e: &mut Engine, h: &GraphicsHandle, out: &mut Execution) -> Result<()> {
    let old = with_roi(e, h, |r, _| Ok(r.clone()))?;
    update_rois(e, h, |r, i| {
        r[i].listeners.clear();
        Ok(())
    })?;
    fire_event(e, h, "DeletingROI", &old, &old, None, out)?;
    if locate(e, h).is_ok() {
        update_rois(e, h, |r, i| {
            r.remove(i);
            Ok(())
        })?;
    }
    Ok(())
}

pub fn fire_event(
    e: &mut Engine,
    h: &GraphicsHandle,
    event: &str,
    previous: &RoiObject,
    current: &RoiObject,
    click: Option<(&str, &str)>,
    out: &mut Execution,
) -> Result<()> {
    let source = handle_value(e, h.clone())?;
    let mut fields = vec![
        ("Source".to_owned(), source.clone()),
        ("EventName".into(), Value::Text(event.into())),
    ];
    if matches!(event, "MovingROI" | "ROIMoved") {
        let names: &[&str] = match current.shape {
            RoiShape::Circle => &["Center", "Radius"],
            RoiShape::Ellipse => &["Center", "SemiAxes", "RotationAngle"],
            RoiShape::Rectangle => &["Position", "RotationAngle"],
            _ => &["Position"],
        };
        for name in names {
            let prop = props::find(current.shape, name).unwrap();
            for (prefix, r) in [("Previous", previous), ("Current", current)] {
                fields.push((
                    format!("{prefix}{name}"),
                    props::get(r, prop, &Value::Void)?,
                ));
            }
        }
    }
    if let Some((selection, part)) = click {
        fields.extend([
            ("SelectionType".into(), Value::Text(selection.into())),
            ("SelectedPart".into(), Value::Text(part.into())),
            (
                "PreviousSelected".into(),
                Value::Logical(LogicalMatrix::scalar(previous.selected)),
            ),
            (
                "CurrentSelected".into(),
                Value::Logical(LogicalMatrix::scalar(current.selected)),
            ),
        ]);
    }
    let (names, slots): (Vec<_>, Vec<_>) = fields
        .into_iter()
        .map(|(k, v)| Ok((k, Arc::new(v.array(&e.cancel)?))))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .unzip();
    let data = Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?));
    for (name, callback) in &previous.listeners {
        if name != event {
            continue;
        }
        let Value::Container(Array::Handle(fh)) = callback.get::<Value>() else {
            continue;
        };
        e.check_cancel()?;
        e.ui.callback_stack.push(h.clone());
        let result = e.call_handle(fh, vec![source.clone(), data.clone()], 0, None, out);
        e.ui.callback_stack.pop();
        if let Err(err) = result {
            e.check_cancel()?;
            e.clear_raised_error();
            let _ = e.lng_warn(
                &format!("Error executing {event} callback: {err}"),
                "MATLAB:ui:CallbackError",
                out,
            );
        }
    }
    Ok(())
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_roi` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_roi, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_roi::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_roi::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}

/// `graphics_call_with_line_defaults` object method/query pre-hook for `images.roi`.
pub fn object_call_hook(
    engine: &mut super::Engine,
    name: &str,
    args: &[super::Value],
    out: &mut super::Execution,
) -> crate::Result<Option<super::Value>> {
    if (method(name) || all_properties_query(name, args))
        && args.first().is_some_and(is_roi)
        && engine.resolve_function(name)?.is_none()
    {
        return Ok(Some(call(engine, name, args, 1, out)?.remove(0)));
    }
    Ok(None)
}
