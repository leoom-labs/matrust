//! The property table of the `images.roi` classes: documented names, which
//! class has which, and get/set with validation. Geometry and appearance
//! properties drive the drawing; the interaction ones are stored and returned
//! until pointer interaction exists.
use super::super::image_basic as basic;
use super::super::plot_properties;
use super::Value;
use crate::plot::{MAX_ROI_POINTS, MAX_TEXT_BYTES, RoiObject, RoiOutline, RoiShape};
use crate::{Array, LogicalMatrix, Matrix, Result};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Position,
    Closed,
    Smoothing,
    Waypoints,
    Image,
    Center,
    Radius,
    SemiAxes,
    RotationAngle,
    AspectRatio,
    /// Read-only outline points.
    Vertices,
    Color,
    FaceAlpha,
    LineWidth,
    MarkerSize,
    StripeColor,
    SelectedColor,
    Selected,
    Label,
    LabelTextColor,
    LabelAlpha,
    Visible,
    Tag,
    UserData,
    HandleVisibility,
    Parent,
    /// Hidden: the class name in lower case (`findobj(..., 'Type', ...)`).
    Type,
    /// A stored logical flag with its default.
    Flag(bool),
    /// A stored choice; the first is the default.
    Choice(&'static [&'static str]),
    /// 'auto', 'unlimited' or [x y w h].
    DrawingArea,
    /// Any value; [] by default.
    Any,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Prop {
    pub(super) name: &'static str,
    pub(super) kind: Kind,
}

const fn prop(name: &'static str, kind: Kind) -> Prop {
    Prop { name, kind }
}

/// Properties every class has.
const COMMON: &[Prop] = &[
    prop("Color", Kind::Color),
    prop("ContextMenu", Kind::Any),
    prop("Deletable", Kind::Flag(true)),
    prop("DrawingArea", Kind::DrawingArea),
    prop("HandleVisibility", Kind::HandleVisibility),
    prop("Label", Kind::Label),
    prop("LabelAlpha", Kind::LabelAlpha),
    prop("LabelTextColor", Kind::LabelTextColor),
    prop("LineWidth", Kind::LineWidth),
    prop("Parent", Kind::Parent),
    prop("Selected", Kind::Selected),
    prop("SelectedColor", Kind::SelectedColor),
    prop("StripeColor", Kind::StripeColor),
    prop("Tag", Kind::Tag),
    prop("UserData", Kind::UserData),
    prop("Visible", Kind::Visible),
    prop("Type", Kind::Type),
];
const LABEL_HOVER: Kind = Kind::Choice(&["on", "off", "hover"]);
const RESHAPE: Kind = Kind::Choice(&["all", "none", "reshape", "translate"]);
const TRANSLATE: Kind = Kind::Choice(&["all", "none", "translate"]);
/// Properties of the filled classes.
const FACE: &[Prop] = &[
    prop("FaceAlpha", Kind::FaceAlpha),
    prop("FaceSelectable", Kind::Flag(true)),
    prop("MarkerSize", Kind::MarkerSize),
    prop("Vertices", Kind::Vertices),
];

/// The classes' own properties: the only per-class part of this table.
const POINT: &[Prop] = &[
    prop("Position", Kind::Position),
    prop("MarkerSize", Kind::MarkerSize),
    prop("InteractionsAllowed", TRANSLATE),
    prop("LabelVisible", LABEL_HOVER),
];
const LINE: &[Prop] = &[
    prop("Position", Kind::Position),
    prop("MarkerSize", Kind::MarkerSize),
    prop("InteractionsAllowed", RESHAPE),
    prop("LabelVisible", LABEL_HOVER),
];
const CROSSHAIR: &[Prop] = &[
    prop("Position", Kind::Position),
    prop("InteractionsAllowed", Kind::Choice(&["all", "none"])),
    prop("LabelVisible", LABEL_HOVER),
];
const RECTANGLE: &[Prop] = &[
    prop("Position", Kind::Position),
    prop("RotationAngle", Kind::RotationAngle),
    prop("AspectRatio", Kind::AspectRatio),
    prop("FixedAspectRatio", Kind::Flag(false)),
    prop("Rotatable", Kind::Flag(false)),
    prop("InteractionsAllowed", TRANSLATE),
    prop(
        "LabelVisible",
        Kind::Choice(&["on", "off", "hover", "inside"]),
    ),
];
const CIRCLE: &[Prop] = &[
    prop("Center", Kind::Center),
    prop("Radius", Kind::Radius),
    prop("InteractionsAllowed", RESHAPE),
    prop("LabelVisible", LABEL_HOVER),
];
const ELLIPSE: &[Prop] = &[
    prop("Center", Kind::Center),
    prop("SemiAxes", Kind::SemiAxes),
    prop("RotationAngle", Kind::RotationAngle),
    prop("AspectRatio", Kind::AspectRatio),
    prop("FixedAspectRatio", Kind::Flag(false)),
    prop("InteractionsAllowed", RESHAPE),
    prop("LabelVisible", LABEL_HOVER),
];

const POLYGON: &[Prop] = &[
    prop("Position", Kind::Position),
    prop("InteractionsAllowed", RESHAPE),
    prop("LabelVisible", LABEL_HOVER),
];
const FREEHAND: &[Prop] = &[
    prop("Closed", Kind::Closed),
    prop("Position", Kind::Position),
    prop("Smoothing", Kind::Smoothing),
    prop("Multiclick", Kind::Flag(false)),
    prop("Waypoints", Kind::Waypoints),
    prop("InteractionsAllowed", RESHAPE),
    prop("LabelVisible", LABEL_HOVER),
];
const CUBOID: &[Prop] = &[
    prop("Position", Kind::Position),
    prop("RotationAngle", Kind::RotationAngle),
    prop("Rotatable", Kind::Choice(&["none", "x", "y", "z", "all"])),
    prop("InteractionsAllowed", TRANSLATE),
    prop("LabelVisible", LABEL_HOVER),
];
const ASSISTED: &[Prop] = &[prop("Image", Kind::Image)];

fn specific(shape: RoiShape) -> &'static [Prop] {
    match shape {
        RoiShape::Point => POINT,
        RoiShape::Line => LINE,
        RoiShape::Crosshair => CROSSHAIR,
        RoiShape::Rectangle => RECTANGLE,
        RoiShape::Circle => CIRCLE,
        RoiShape::Ellipse => ELLIPSE,
        RoiShape::Polygon => POLYGON,
        RoiShape::Polyline => LINE,
        RoiShape::Freehand | RoiShape::AssistedFreehand => FREEHAND,
        RoiShape::Cuboid => CUBOID,
    }
}

fn all(shape: RoiShape) -> impl Iterator<Item = &'static Prop> {
    let face: &[Prop] = if shape.outline() == RoiOutline::Closed {
        FACE
    } else {
        &[]
    };
    let assisted = if shape == RoiShape::AssistedFreehand {
        ASSISTED
    } else {
        &[]
    };
    specific(shape)
        .iter()
        .chain(face)
        .chain(assisted)
        .chain(COMMON)
}

/// Case-insensitive lookup of a property of the class.
pub(super) fn find(shape: RoiShape, name: &str) -> Option<Prop> {
    all(shape)
        .find(|p| p.name.eq_ignore_ascii_case(name))
        .copied()
}

pub(super) fn is_parent(prop: Prop) -> bool {
    prop.kind == Kind::Parent
}

/// The documented property names, sorted (`properties(roi)`).
pub(super) fn names(shape: RoiShape) -> Vec<&'static str> {
    let mut names: Vec<_> = all(shape)
        .filter(|p| p.kind != Kind::Type)
        .map(|p| p.name)
        .collect();
    names.sort_unstable_by_key(|n| n.to_ascii_lowercase());
    names
}

pub(super) fn unrecognized(shape: RoiShape, name: &str) -> String {
    format!(
        "Unrecognized property '{name}' for class '{}'.",
        shape.class_name()
    )
}

fn number(v: f64) -> Value {
    Value::Matrix(Matrix::scalar(v))
}
fn row(values: &[f64]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_slice(
        1,
        values.len(),
        values,
    )?))
}
fn empty() -> Result<Value> {
    Ok(Value::Matrix(Matrix::filled(0, 0, 0.)?))
}
fn logical(v: bool) -> Value {
    Value::Logical(LogicalMatrix::scalar(v))
}
fn text(s: &str) -> Value {
    Value::Text(s.to_owned())
}
fn on_off(v: bool) -> Value {
    text(if v { "on" } else { "off" })
}
/// Row-major `[x y]` rows as an n-by-2 matrix.
fn points(rows: &[[f64; 2]]) -> Result<Value> {
    let mut data = Vec::with_capacity(rows.len() * 2);
    for axis in 0..2 {
        data.extend(rows.iter().map(|p| p[axis]));
    }
    Ok(Value::Matrix(Matrix::from_column_vec(rows.len(), 2, data)?))
}

/// `AspectRatio`: height over width of the drawn shape; the stored value
/// (class default until set) while the shape has no extent yet.
fn aspect_ratio(roi: &RoiObject) -> Result<f64> {
    let extent = match roi.shape {
        RoiShape::Rectangle if roi.position.len() == 4 => Some([roi.position[2], roi.position[3]]),
        RoiShape::Ellipse => roi.semi_axes,
        _ => None,
    };
    if let Some([w, h]) = extent
        && w > 0.
    {
        return Ok(h / w);
    }
    match stored(roi, "aspectratio") {
        Some(v) => Ok(basic::numbers(v)
            .and_then(|n| n.first().copied())
            .unwrap_or(1.)),
        None if roi.shape == RoiShape::Ellipse => Ok((1. + 5f64.sqrt()) / 2.),
        None => Ok(1.),
    }
}

fn stored<'a>(roi: &'a RoiObject, key: &str) -> Option<&'a Value> {
    roi.stored
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.get::<Value>())
}
fn store(roi: &mut RoiObject, key: &str, value: Value) {
    let value = crate::plot::HostValue::new(value);
    match roi.stored.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => roi.stored.push((key.to_owned(), value)),
    }
}

pub(super) fn get(roi: &RoiObject, prop: Prop, parent: &Value) -> Result<Value> {
    let key = prop.name.to_ascii_lowercase();
    Ok(match prop.kind {
        Kind::Position => match roi.shape.position_shape() {
            Some((rows, cols)) if rows == 0 || roi.position.len() == rows * cols => {
                let rows = if rows == 0 {
                    roi.position.len() / cols
                } else {
                    rows
                };
                // Stored row-major; MATLAB matrices are column-major.
                let mut data = Vec::with_capacity(rows * cols);
                for c in 0..cols {
                    data.extend((0..rows).map(|r| roi.position[r * cols + c]));
                }
                Value::Matrix(Matrix::from_column_vec(rows, cols, data)?)
            }
            _ => empty()?,
        },
        Kind::Center => roi.center.map_or_else(empty, |c| row(&c))?,
        Kind::Radius => roi.radius.map_or_else(empty, |r| Ok(number(r)))?,
        Kind::SemiAxes => roi.semi_axes.map_or_else(empty, |s| row(&s))?,
        Kind::Closed => logical(roi.closed),
        Kind::Smoothing => stored(roi, &key).cloned().unwrap_or(number(1.)),
        Kind::Waypoints => Value::Logical(LogicalMatrix::from_column_vec(
            roi.waypoints.len(),
            1,
            roi.waypoints.clone(),
            &std::sync::atomic::AtomicBool::new(false),
        )?),
        Kind::Image => stored(roi, &key).cloned().map_or_else(empty, Ok)?,
        Kind::RotationAngle if roi.shape == RoiShape::Cuboid => row(&roi.rotation3)?,
        Kind::RotationAngle => number(roi.rotation),
        Kind::AspectRatio => number(aspect_ratio(roi)?),
        Kind::Vertices if roi.shape == RoiShape::Cuboid => {
            let v = roi.cuboid_vertices();
            let data = (0..3).flat_map(|a| v.iter().map(move |p| p[a])).collect();
            Value::Matrix(Matrix::from_column_vec(v.len(), 3, data)?)
        }
        Kind::Vertices => points(&roi.vertices())?,
        Kind::Color => row(&roi.color)?,
        Kind::FaceAlpha => number(roi.face_alpha),
        Kind::LineWidth => number(roi.line_width),
        Kind::MarkerSize => number(roi.marker_size),
        Kind::StripeColor => roi
            .stripe_color
            .map_or_else(|| Ok(text("none")), |c| row(&c))?,
        Kind::SelectedColor => roi
            .selected_color
            .map_or_else(|| Ok(text("none")), |c| row(&c))?,
        Kind::Selected => logical(roi.selected),
        Kind::Label => text(&roi.label),
        Kind::LabelTextColor => row(&roi.label_text_color)?,
        Kind::LabelAlpha => number(roi.label_alpha),
        Kind::Visible => on_off(roi.visible),
        Kind::Tag => text(&roi.tag),
        Kind::UserData => roi
            .user_data
            .as_ref()
            .map(|v| v.get::<Value>().clone())
            .map_or_else(empty, Ok)?,
        Kind::HandleVisibility => text(&roi.handle_visibility),
        Kind::Parent => parent.clone(),
        Kind::Type => text(&roi.shape.class_name().to_ascii_lowercase()),
        Kind::Flag(default) => stored(roi, &key).cloned().unwrap_or(logical(default)),
        Kind::Choice(_) if key == "labelvisible" => text(&roi.label_visible),
        Kind::Choice(choices) => stored(roi, &key).cloned().unwrap_or(text(choices[0])),
        Kind::DrawingArea => stored(roi, &key).cloned().unwrap_or(text("auto")),
        Kind::Any => stored(roi, &key).cloned().map_or_else(empty, Ok)?,
    })
}

/// Real finite numbers of a numeric value with exactly `n` elements.
fn numbers(value: &Value, n: usize, what: &str, form: &str) -> Result<Vec<f64>> {
    let wrong = || format!("{what} must be {form}");
    if matches!(value, Value::Text(_) | Value::Complex(_)) {
        return Err(wrong());
    }
    let v = basic::numbers(value).ok_or_else(wrong)?;
    if v.len() != n || v.iter().any(|x| !x.is_finite()) {
        return Err(wrong());
    }
    Ok(v)
}
fn one(value: &Value, what: &str, form: &str) -> Result<f64> {
    Ok(numbers(value, 1, what, form)?[0])
}
fn unit(value: &Value, what: &str) -> Result<f64> {
    let v = one(value, what, "a number in the range [0, 1]")?;
    if !(0. ..=1.).contains(&v) {
        return Err(format!("{what} must be a number in the range [0, 1]"));
    }
    Ok(v)
}
fn string<'a>(value: &'a Value, what: &str) -> Result<&'a str> {
    match value {
        Value::Text(s) if s.len() <= MAX_TEXT_BYTES => Ok(s),
        Value::Text(_) => Err(format!("{what} exceeds {MAX_TEXT_BYTES} UTF-8 bytes")),
        _ => Err(format!(
            "{what} must be a character vector or string scalar"
        )),
    }
}
/// 'on'/'off', true/false or 1/0.
fn switch(value: &Value, what: &str) -> Result<bool> {
    let wrong = || format!("{what} must be 'on', 'off', true or false");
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
/// An RGB triplet (kept exactly), a colour name or a hexadecimal code.
fn color(value: &Value, what: &str) -> Result<[f64; 3]> {
    if !matches!(value, Value::Text(_))
        && let Some(v) = basic::numbers(value)
    {
        if v.len() == 3 && v.iter().all(|x| x.is_finite() && (0. ..=1.).contains(x)) {
            return Ok([v[0], v[1], v[2]]);
        }
        return Err(format!(
            "{what} must be an RGB triplet with values in [0, 1], a color name or a hexadecimal color code"
        ));
    }
    plot_properties::color(value)
        .map(|rgb| rgb.map(|c| f64::from(c) / 255.))
        .map_err(|_| {
            format!(
                "{what} must be an RGB triplet with values in [0, 1], a color name or a hexadecimal color code"
            )
        })
}
fn color_or_none(value: &Value, what: &str) -> Result<Option<[f64; 3]>> {
    if matches!(value, Value::Text(s) if s.eq_ignore_ascii_case("none")) {
        Ok(None)
    } else {
        color(value, what).map(Some)
    }
}

/// Sets one property. `creating` is true inside a constructor call.
pub(super) fn set(roi: &mut RoiObject, prop: Prop, value: &Value, creating: bool) -> Result<()> {
    let what = prop.name;
    let key = what.to_ascii_lowercase();
    match prop.kind {
        Kind::Position => {
            let (rows, cols) = roi.shape.position_shape().expect("class with Position");
            let form = match roi.shape {
                RoiShape::Line => "a 2-by-2 numeric matrix [x1 y1; x2 y2]",
                RoiShape::Rectangle => "a 1-by-4 numeric vector [xmin ymin width height]",
                RoiShape::Cuboid => "a 1-by-6 numeric vector [x y z width height depth]",
                RoiShape::Polygon
                | RoiShape::Polyline
                | RoiShape::Freehand
                | RoiShape::AssistedFreehand => "an N-by-2 numeric matrix of finite points",
                _ => "a 1-by-2 numeric vector [x y]",
            };
            let dims = value.dims();
            let rows = if rows == 0 { dims[0] } else { rows };
            let shaped = if roi.shape.position_shape() == Some((0, 2)) {
                dims.len() == 2 && dims[1] == 2
            } else if rows == 1 {
                dims.len() == 2 && (dims[0] == 1 || dims[1] == 1)
            } else {
                dims.len() == 2 && dims[0] == rows && dims[1] == cols
            };
            if !shaped || rows > MAX_ROI_POINTS {
                return Err(format!("{what} must be {form}"));
            }
            let v = numbers(value, rows * cols, what, form)?;
            if roi.shape == RoiShape::Rectangle && (v[2] < 0. || v[3] < 0.) {
                return Err("Position width and height must be nonnegative".into());
            }
            if matches!(
                roi.shape,
                RoiShape::Polygon
                    | RoiShape::Polyline
                    | RoiShape::Freehand
                    | RoiShape::AssistedFreehand
            ) && rows > 0
                && rows < if roi.shape == RoiShape::Polygon { 3 } else { 2 }
            {
                return Err(
                    "Position needs at least three polygon vertices or two path points".into(),
                );
            }
            if roi.shape == RoiShape::Cuboid && v[3..].iter().any(|x| *x < 0.) {
                return Err("Position width, height and depth must be nonnegative".into());
            }
            // Column-major input to row-major storage.
            roi.position = (0..rows * cols)
                .map(|i| v[(i % cols) * rows + i / cols])
                .collect();
        }
        Kind::Center => {
            let v = numbers(value, 2, what, "a 1-by-2 numeric vector [x y]")?;
            roi.center = Some([v[0], v[1]]);
        }
        Kind::Radius => {
            let r = one(value, what, "a nonnegative number")?;
            if r < 0. {
                return Err("Radius must be a nonnegative number".into());
            }
            roi.radius = Some(r);
        }
        Kind::SemiAxes => {
            let form = "a 1-by-2 vector of nonnegative numbers [semiaxis1 semiaxis2]";
            let v = numbers(value, 2, what, form)?;
            if v[0] < 0. || v[1] < 0. {
                return Err(format!("{what} must be {form}"));
            }
            roi.semi_axes = Some([v[0], v[1]]);
        }
        Kind::Closed => roi.closed = switch(value, what)?,
        Kind::Smoothing => {
            let v = one(value, what, "a nonnegative finite scalar")?;
            if v < 0. {
                return Err("Smoothing must be nonnegative".into());
            }
            store(roi, &key, number(v));
        }
        Kind::Waypoints => {
            let dims = value.dims();
            if !matches!(
                value,
                Value::Logical(_) | Value::Container(Array::Logical(_))
            ) || dims.len() != 2
                || dims[1] != 1
                || dims[0] > MAX_ROI_POINTS
            {
                return Err("Waypoints must be a logical N-by-1 vector matching Position".into());
            }
            roi.waypoints = basic::numbers(value)
                .ok_or("Waypoints must be logical")?
                .iter()
                .map(|v| u8::from(*v != 0.))
                .collect();
        }
        Kind::Image => {
            let h = super::super::graphics_handles::handle(value)
                .map_err(|_| "Image must be an Image object")?;
            if h.kind() != crate::GraphicsKind::Image {
                return Err("Image must be an Image object".into());
            }
            store(roi, &key, value.clone());
        }
        Kind::RotationAngle if roi.shape == RoiShape::Cuboid => {
            let v = numbers(value, 3, what, "a 1-by-3 vector of angles in degrees")?;
            roi.rotation3 = [v[0], v[1], v[2]];
        }
        Kind::RotationAngle => roi.rotation = one(value, what, "a numeric scalar in degrees")?,
        Kind::AspectRatio => {
            let v = one(value, what, "a positive number")?;
            if v <= 0. {
                return Err("AspectRatio must be a positive number".into());
            }
            store(roi, &key, number(v));
        }
        Kind::Vertices => return Err("Vertices is read-only".into()),
        Kind::Color => roi.color = color(value, what)?,
        Kind::FaceAlpha => roi.face_alpha = unit(value, what)?,
        Kind::LineWidth => {
            let w = one(value, what, "a positive number")?;
            crate::plot::validate_line_width(w)
                .map_err(|_| "LineWidth must be 0.1..50 points".to_owned())?;
            roi.line_width = w;
        }
        Kind::MarkerSize => {
            let s = one(value, what, "a positive number")?;
            if s <= 0. || s > 1000. {
                return Err("MarkerSize must be a positive number up to 1000".into());
            }
            roi.marker_size = s;
        }
        Kind::StripeColor => roi.stripe_color = color_or_none(value, what)?,
        Kind::SelectedColor => roi.selected_color = color_or_none(value, what)?,
        Kind::Selected => roi.selected = switch(value, what)?,
        Kind::Label => roi.label = string(value, what)?.to_owned(),
        Kind::LabelTextColor => roi.label_text_color = color(value, what)?,
        Kind::LabelAlpha => roi.label_alpha = unit(value, what)?,
        Kind::Visible => roi.visible = switch(value, what)?,
        Kind::Tag => roi.tag = string(value, what)?.to_owned(),
        Kind::UserData => roi.user_data = Some(crate::plot::HostValue::new(value.clone())),
        Kind::HandleVisibility => {
            roi.handle_visibility = choice(value, what, &["on", "off", "callback"])?.to_owned();
        }
        Kind::Parent => {
            return Err(if creating {
                "Parent must be an axes handle".into()
            } else {
                "Moving a ROI to another axes is not supported; create it there with the Parent argument"
                    .into()
            });
        }
        Kind::Type => return Err("Type is read-only".into()),
        Kind::Flag(_) => {
            let v = match value {
                Value::Text(_) => None,
                _ => basic::numbers(value).filter(|n| n.len() == 1 && (n[0] == 0. || n[0] == 1.)),
            };
            let Some(v) = v else {
                return Err(format!("{what} must be true or false"));
            };
            store(roi, &key, logical(v[0] == 1.));
        }
        Kind::Choice(choices) => {
            let picked = choice(value, what, choices)?;
            if key == "labelvisible" {
                roi.label_visible = picked.to_owned();
            } else {
                store(roi, &key, text(picked));
            }
        }
        Kind::DrawingArea => match value {
            Value::Text(s) => {
                let picked = choice(value, what, &["auto", "unlimited"]).map_err(|_| {
                    format!("DrawingArea must be 'auto', 'unlimited' or [x y w h], not '{s}'")
                })?;
                store(roi, &key, text(picked));
            }
            _ => {
                let n = if roi.shape == RoiShape::Cuboid { 6 } else { 4 };
                let v = numbers(value, n, what, "'auto', 'unlimited' or a position vector")?;
                if v[n / 2..].iter().any(|x| *x < 0.) {
                    return Err("DrawingArea width and height must be nonnegative".into());
                }
                store(roi, &key, row(&v)?);
            }
        },
        Kind::Any => {
            if matches!(
                value,
                Value::Container(Array::Graphics(_)) | Value::Matrix(_)
            ) {
                store(roi, &key, value.clone());
            } else {
                return Err(format!("{what} must be a ContextMenu object or []"));
            }
        }
    }
    Ok(())
}

/// One of `choices`, case-insensitive; returns the canonical spelling.
fn choice(value: &Value, what: &str, choices: &'static [&'static str]) -> Result<&'static str> {
    let Value::Text(s) = value else {
        return Err(format!("{what} must be one of: {}", choices.join(", ")));
    };
    choices
        .iter()
        .copied()
        .find(|c| c.eq_ignore_ascii_case(s))
        .ok_or_else(|| format!("{what} must be one of: {}, not '{s}'", choices.join(", ")))
}
