//! `viewer3d` and `labelvolshow`, written from the public MathWorks reference
//! pages (viewer3d, Viewer Properties, labelvolshow). Both are handle objects
//! in the engine object table (objects.rs, `ObjState::Ext`).
//!
//! Display. MatRust's `volshow` draws a Volume object into the 3-D axes of a
//! figure (volume/show.rs), so the scene of these objects is such a figure:
//!
//! - `viewer3d` opens a new figure. `volshow(V, Parent=viewer)` adds a Volume
//!   to its axes and `Children` lists those Volume objects, newest first.
//!   BackgroundColor, Title, OrientationAxes (the axes frame) and the camera
//!   direction (CameraPosition - CameraTarget as view azimuth/elevation) are
//!   drawn; the other properties are validated and stored.
//! - `labelvolshow(L[, V])` adds one Volume to the current figure (or the
//!   Parent figure): the labels are its label overlay, the intensity volume
//!   its data. Label k of LabelsPresent (the sorted distinct values of L) is
//!   overlay index k, so LabelColor(k,:), LabelOpacity(k), LabelVisibility(k)
//!   address it whatever its value. Intensities below VolumeThreshold (as a
//!   fraction of the data range) are transparent, the rest have VolumeOpacity.
//!   With both volumes shown the visible labels are opaque (the reference
//!   page: LabelOpacity is not supported when embedding volumes together).
//!
//! Default label colours: the reference uses a random colormap. MatRust uses
//! the fixed volshow overlay palette in label order, black for label 0, so a
//! script draws the same picture every run.
//!
//! No window is opened by the engine: the desktop shows figures, a headless
//! engine only keeps them. All arrays are bounded (MAX_VOLUME_VOXELS voxels,
//! MAX_COLORMAP_ROWS labels) and the voxel loops poll the cancellation flag.
use super::image_basic as basic;
use super::{Engine, Execution, Value};
use crate::plot::{
    Axes, Figure, ImageDataClass, MAX_COLORMAP_ROWS, MAX_VOLUME_VOXELS, OverlayDataClass,
    OverlayRenderingStyle, OverlayVolume, RenderingStyle, VolumeObject, default_overlay_colormap,
    default_volume_colormap,
};
use crate::syntax::{Expr, PathStep};
use crate::{
    Array, CellArray, CharacterRow, GraphicsArray, GraphicsHandle, GraphicsKind, LogicalMatrix,
    Matrix, ObjectIdentity, Result, StructArray,
};
use std::sync::Arc;

const VIEWER: &str = "viewer3d";
const LABELS: &str = "labelvolshow";
pub(super) const VIEWER_CLASS: &str = "images.ui.graphics.Viewer";
pub(super) const LABELS_CLASS: &str = "labelvolshow";
const DELETED: &str = "Invalid or deleted object.";
const MAX_LABELS: usize = MAX_COLORMAP_ROWS;
const CANCEL_STRIDE: usize = 1 << 16;

const VIEWER_PROPERTIES: [&str; 18] = [
    "BackgroundColor",
    "BackgroundGradient",
    "GradientColor",
    "CameraPosition",
    "CameraTarget",
    "CameraUpVector",
    "CameraZoom",
    "Lighting",
    "AmbientLight",
    "DiffuseLight",
    "RenderingQuality",
    "OrientationAxes",
    "Box",
    "ScaleBar",
    "Denoising",
    "Title",
    "Parent",
    "Children",
];
const LABELS_PROPERTIES: [&str; 15] = [
    "BackgroundColor",
    "CameraPosition",
    "CameraUpVector",
    "CameraTarget",
    "CameraViewAngle",
    "InteractionsEnabled",
    "LabelColor",
    "LabelOpacity",
    "LabelsPresent",
    "LabelVisibility",
    "Parent",
    "ScaleFactors",
    "ShowIntensityVolume",
    "VolumeOpacity",
    "VolumeThreshold",
];
const METHODS: [&str; 7] = [
    "get",
    "set",
    "delete",
    "close",
    "isvalid",
    "properties",
    "fieldnames",
];
const QUALITIES: [&str; 4] = ["auto", "low", "medium", "high"];

pub fn handles(name: &str) -> bool {
    matches!(name, "viewer3d" | "labelvolshow")
}

/// The browser build has no figure windows for these scenes.
fn browser_message(name: &str) -> String {
    format!("{name} is not available in the browser build; use the desktop MatRust")
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if cfg!(target_arch = "wasm32") {
        return Err(browser_message(name));
    }
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    Ok(vec![if name == VIEWER {
        construct_viewer(e, a, out)?
    } else {
        construct_labels(e, a, out)?
    }])
}

// ----- state -----

#[derive(Clone, Debug)]
pub(super) enum Object {
    Viewer(Box<Viewer>),
    Labels(Box<LabelVolume>),
}

#[derive(Clone, Debug)]
pub(super) struct Viewer {
    /// The figure opened for this viewer.
    figure: ObjectIdentity,
    background_color: [f64; 3],
    background_gradient: bool,
    gradient_color: [f64; 3],
    camera_position: [f64; 3],
    camera_target: [f64; 3],
    camera_up_vector: [f64; 3],
    camera_zoom: f64,
    lighting: bool,
    ambient_light: f64,
    diffuse_light: f64,
    rendering_quality: &'static str,
    orientation_axes: bool,
    box_outline: bool,
    scale_bar: bool,
    denoising: bool,
    title: String,
}

#[derive(Clone, Debug)]
struct Intensity {
    data: Arc<[f64]>,
    class: ImageDataClass,
    limits: [f64; 2],
}

#[derive(Clone, Debug)]
pub(super) struct LabelVolume {
    /// The Volume object drawn for this display.
    volume: ObjectIdentity,
    dims: [usize; 3],
    /// Per voxel, the 1-based index of its label in `present`.
    indices: Arc<[f64]>,
    /// LabelsPresent: the sorted distinct values of L.
    present: Vec<f64>,
    intensity: Option<Intensity>,
    label_color: Vec<[f64; 3]>,
    label_opacity: Vec<f64>,
    label_visibility: Vec<bool>,
    show_intensity: bool,
    volume_opacity: f64,
    volume_threshold: f64,
    background_color: [f64; 3],
    camera_position: [f64; 3],
    camera_up_vector: [f64; 3],
    camera_target: [f64; 3],
    camera_view_angle: f64,
    interactions_enabled: bool,
    scale_factors: [f64; 3],
}

impl Object {
    pub(super) fn class(&self) -> &'static str {
        match self {
            Self::Viewer(_) => VIEWER_CLASS,
            Self::Labels(_) => LABELS_CLASS,
        }
    }
    fn who(&self) -> &'static str {
        match self {
            Self::Viewer(_) => VIEWER,
            Self::Labels(_) => LABELS,
        }
    }
    fn properties(&self) -> &'static [&'static str] {
        match self {
            Self::Viewer(_) => &VIEWER_PROPERTIES,
            Self::Labels(_) => &LABELS_PROPERTIES,
        }
    }
    /// The voxel buffers are shared with the drawn Volume; they are charged
    /// here because the object keeps them alive after its figure closes.
    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Viewer(v) => std::mem::size_of::<Viewer>() + v.title.len(),
            Self::Labels(s) => {
                std::mem::size_of::<LabelVolume>()
                    + 8 * (s.indices.len() + s.intensity.as_ref().map_or(0, |i| i.data.len()))
                    + s.present.len() * (8 + 24 + 8 + 1)
            }
        }
    }
}

// ----- argument helpers -----

fn canonical(names: &'static [&'static str], name: &str) -> Option<&'static str> {
    names.iter().copied().find(|n| n.eq_ignore_ascii_case(name))
}

fn property_name(who: &str, names: &'static [&'static str], name: &str) -> Result<&'static str> {
    canonical(names, name).ok_or_else(|| {
        format!(
            "{who}: unsupported property '{name}'; supported: {}",
            names.join(", ")
        )
    })
}

/// A real 2-D numeric or logical value as (rows, cols, column-major data).
fn numbers(e: &Engine, v: &Value) -> Option<(usize, usize, Vec<f64>)> {
    if v.dims().len() != 2 {
        return None;
    }
    match v {
        Value::Matrix(m) => Some((m.rows(), m.cols(), m.data().to_vec())),
        Value::Logical(_) | Value::Container(Array::Typed(_)) => {
            let m = v.clone().matrix(&e.cancel).ok()?;
            Some((m.rows(), m.cols(), m.data().to_vec()))
        }
        _ => None,
    }
}

fn vector(e: &Engine, v: &Value) -> Option<Vec<f64>> {
    numbers(e, v).and_then(|(r, c, d)| (r == 1 || c == 1).then_some(d))
}

fn scalar(e: &Engine, v: &Value) -> Option<f64> {
    vector(e, v).and_then(|d| (d.len() == 1).then(|| d[0]))
}

fn vec3(e: &Engine, who: &str, prop: &str, v: &Value) -> Result<[f64; 3]> {
    match vector(e, v).as_deref() {
        Some(&[x, y, z]) if [x, y, z].iter().all(|c| c.is_finite()) => Ok([x, y, z]),
        _ => Err(format!(
            "{who}: {prop} must be a 3-element vector [x y z] of finite numbers"
        )),
    }
}

fn unit(e: &Engine, who: &str, prop: &str, v: &Value) -> Result<f64> {
    match scalar(e, v) {
        Some(x) if (0. ..=1.).contains(&x) => Ok(x),
        _ => Err(format!(
            "{who}: {prop} must be a number in the range [0, 1]"
        )),
    }
}

fn on_off(e: &Engine, who: &str, prop: &str, v: &Value) -> Result<bool> {
    if let Some(s) = basic::text(e, v) {
        if s.eq_ignore_ascii_case("on") {
            return Ok(true);
        }
        if s.eq_ignore_ascii_case("off") {
            return Ok(false);
        }
    } else if let Some(x) = scalar(e, v)
        && (x == 0. || x == 1.)
    {
        return Ok(x == 1.);
    }
    Err(format!("{who}: {prop} must be 'on', 'off', true or false"))
}

fn flag(e: &Engine, who: &str, prop: &str, v: &Value) -> Result<bool> {
    match scalar(e, v) {
        Some(x) if x == 0. || x == 1. => Ok(x == 1.),
        _ => Err(format!("{who}: {prop} must be true or false")),
    }
}

/// An RGB triplet in [0, 1], a colour name or short name, or a hex code.
fn color(e: &Engine, who: &str, prop: &str, v: &Value) -> Result<[f64; 3]> {
    let bad = || {
        format!(
            "{who}: {prop} must be an RGB triplet with values in [0, 1], a color name ('red', 'r', ...) or a hexadecimal color code ('#RRGGBB')"
        )
    };
    if let Some(s) = basic::text(e, v) {
        let t = s.trim().to_ascii_lowercase();
        if let Some(hex) = t.strip_prefix('#') {
            let digits: Vec<f64> = hex
                .chars()
                .map(|c| c.to_digit(16).map(f64::from))
                .collect::<Option<_>>()
                .ok_or_else(bad)?;
            return match digits.as_slice() {
                [r, g, b] => Ok([r * 17. / 255., g * 17. / 255., b * 17. / 255.]),
                [r1, r0, g1, g0, b1, b0] => Ok([
                    (r1 * 16. + r0) / 255.,
                    (g1 * 16. + g0) / 255.,
                    (b1 * 16. + b0) / 255.,
                ]),
                _ => Err(bad()),
            };
        }
        return Ok(match t.as_str() {
            "r" | "red" => [1., 0., 0.],
            "g" | "green" => [0., 1., 0.],
            "b" | "blue" => [0., 0., 1.],
            "c" | "cyan" => [0., 1., 1.],
            "m" | "magenta" => [1., 0., 1.],
            "y" | "yellow" => [1., 1., 0.],
            "k" | "black" => [0., 0., 0.],
            "w" | "white" => [1., 1., 1.],
            _ => return Err(bad()),
        });
    }
    match vector(e, v).as_deref() {
        Some(&[r, g, b]) if [r, g, b].iter().all(|c| (0. ..=1.).contains(c)) => Ok([r, g, b]),
        _ => Err(bad()),
    }
}

fn row(values: &[f64]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_slice(
        1,
        values.len(),
        values,
    )?))
}
fn column(values: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        values.len(),
        1,
        values,
    )?))
}
fn number(x: f64) -> Value {
    Value::Matrix(Matrix::scalar(x))
}
fn logical(b: bool) -> Value {
    Value::Logical(LogicalMatrix::scalar(b))
}
fn switch(b: bool) -> Value {
    Value::Text(if b { "on" } else { "off" }.into())
}

/// Name-value pairs, names as given.
fn pairs<'a>(e: &Engine, who: &str, a: &'a [Value]) -> Result<Vec<(String, &'a Value)>> {
    if !a.len().is_multiple_of(2) {
        return Err(format!(
            "{who}: properties must be given as name-value pairs"
        ));
    }
    a.as_chunks::<2>()
        .0
        .iter()
        .map(|[name, value]| {
            let name = basic::text(e, name)
                .ok_or_else(|| format!("{who}: a property name must be text"))?;
            Ok((name, value))
        })
        .collect()
}

// ----- scene -----

/// View azimuth and elevation (degrees) of a camera looking at `target`.
fn view_angles(position: [f64; 3], target: [f64; 3]) -> Option<[f64; 2]> {
    let d = [
        position[0] - target[0],
        position[1] - target[1],
        position[2] - target[2],
    ];
    let r = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if !r.is_finite() || r == 0. {
        return None;
    }
    let az = if d[0] == 0. && d[1] == 0. {
        0.
    } else {
        d[0].atan2(-d[1]).to_degrees()
    };
    Some([az, (d[2] / r).clamp(-1., 1.).asin().to_degrees()])
}

fn canvas(rgb: [f64; 3]) -> [u8; 3] {
    rgb.map(|c| (c * 255.).round() as u8)
}

/// Background of a scene axes, with text and rulers light on dark and dark on light.
fn paint_axes(axes: &mut Axes, rgb: [f64; 3]) {
    let ink = if 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2] < 0.5 {
        [0.92; 3]
    } else {
        [0.15; 3]
    };
    let colors = axes.colors.get_or_insert_default();
    colors.background = Some(rgb);
    for slot in [
        &mut colors.x,
        &mut colors.y,
        &mut colors.z,
        &mut colors.title,
        &mut colors.xlabel,
        &mut colors.ylabel,
        &mut colors.zlabel,
    ] {
        *slot = Some(ink);
    }
}

/// The axes holding Volume `id`, if the figure still draws it.
fn holder<'a>(figure: &'a mut Figure, id: &ObjectIdentity) -> Option<&'a mut Axes> {
    figure.all_axes_mut().find(|axes| {
        axes.extras
            .volumes
            .iter()
            .any(|v| v.identity.same_object(id))
    })
}

fn figure_handle(e: &Engine, identity: &ObjectIdentity) -> Result<Value> {
    Ok(Value::Container(Array::Graphics(GraphicsArray::scalar(
        GraphicsHandle::figure(identity),
        &e.cancel,
    )?)))
}

fn no_handles(e: &Engine) -> Result<Value> {
    Ok(Value::Container(Array::Graphics(
        GraphicsArray::empty_typed(0, 0, "matlab.graphics.GraphicsPlaceholder", &e.cancel)?,
    )))
}

// ----- viewer3d -----

impl Viewer {
    fn new(figure: ObjectIdentity) -> Self {
        Self {
            figure,
            background_color: [0., 0.251, 0.451],
            background_gradient: true,
            gradient_color: [0.0667, 0.4431, 0.7451],
            camera_position: [1., 1., 1.],
            camera_target: [0., 0., 0.],
            camera_up_vector: [0., 0., 1.],
            camera_zoom: 1.,
            lighting: true,
            ambient_light: 0.4,
            diffuse_light: 0.6,
            rendering_quality: "auto",
            orientation_axes: true,
            box_outline: false,
            scale_bar: false,
            denoising: false,
            title: String::new(),
        }
    }
    /// The figure number while the viewer's figure is open.
    fn figure_number(&self, e: &Engine) -> Option<u32> {
        e.figures()
            .find(|(_, f)| f.identity.same_object(&self.figure))
            .map(|(n, _)| n)
    }
    fn set(&mut self, e: &Engine, name: &'static str, v: &Value) -> Result<()> {
        let who = VIEWER;
        match name {
            "BackgroundColor" => self.background_color = color(e, who, name, v)?,
            "BackgroundGradient" => self.background_gradient = on_off(e, who, name, v)?,
            "GradientColor" => self.gradient_color = color(e, who, name, v)?,
            "CameraPosition" => self.camera_position = vec3(e, who, name, v)?,
            "CameraTarget" => self.camera_target = vec3(e, who, name, v)?,
            "CameraUpVector" => {
                let up = vec3(e, who, name, v)?;
                if up == [0.; 3] {
                    return Err(format!("{who}: CameraUpVector must not be [0 0 0]"));
                }
                self.camera_up_vector = up;
            }
            "CameraZoom" => {
                self.camera_zoom = match scalar(e, v) {
                    Some(z) if z.is_finite() && z > 0. => z,
                    _ => return Err(format!("{who}: CameraZoom must be a positive number")),
                }
            }
            "Lighting" => self.lighting = on_off(e, who, name, v)?,
            "AmbientLight" => self.ambient_light = unit(e, who, name, v)?,
            "DiffuseLight" => self.diffuse_light = unit(e, who, name, v)?,
            "RenderingQuality" => {
                self.rendering_quality = basic::text(e, v)
                    .and_then(|s| canonical(&QUALITIES, &s))
                    .ok_or_else(|| {
                    format!("{who}: RenderingQuality must be 'auto', 'low', 'medium' or 'high'")
                })?
            }
            "OrientationAxes" => self.orientation_axes = on_off(e, who, name, v)?,
            "Box" => self.box_outline = on_off(e, who, name, v)?,
            "ScaleBar" => self.scale_bar = on_off(e, who, name, v)?,
            "Denoising" => self.denoising = on_off(e, who, name, v)?,
            "Title" => {
                self.title = basic::text(e, v)
                    .ok_or_else(|| format!("{who}: Title must be a string or character vector"))?
            }
            "Children" => {
                return Err(format!(
                    "{who}: Children is read-only; add a volume with volshow(V, Parent=viewer)"
                ));
            }
            _ => {
                return Err(format!(
                    "{who}: Parent cannot be changed; the viewer keeps the figure it opened"
                ));
            }
        }
        Ok(())
    }
    /// Draw the stored settings into the viewer's figure; the view direction
    /// only when a camera property was set (`camera`), so that other settings
    /// keep a view chosen with view() or the mouse.
    fn paint(&self, figure: &mut Figure, camera: bool) {
        figure.set_canvas_color(canvas(self.background_color));
        let axes = &mut figure.axes;
        paint_axes(axes, self.background_color);
        axes.title.clone_from(&self.title);
        axes.extras.axis_off = !self.orientation_axes;
        if camera && let Some(view) = view_angles(self.camera_position, self.camera_target) {
            axes.view = view;
        }
    }
    fn children(&self, e: &Engine) -> Result<Value> {
        let Some(number) = self.figure_number(e) else {
            return no_handles(e);
        };
        let figure = e.graphics_figure(number)?;
        let mut handles: Vec<_> = figure
            .all_axes()
            .flat_map(|(_, axes)| axes.extras.volumes.iter())
            .map(|v| Arc::new(GraphicsHandle::volume(&v.identity)))
            .collect();
        if handles.is_empty() {
            return no_handles(e);
        }
        handles.reverse();
        Ok(Value::Container(Array::Graphics(
            GraphicsArray::from_shared(handles.len(), 1, handles, &e.cancel)?,
        )))
    }
    fn get(&self, e: &Engine, name: &str) -> Result<Value> {
        Ok(match name {
            "BackgroundColor" => row(&self.background_color)?,
            "BackgroundGradient" => switch(self.background_gradient),
            "GradientColor" => row(&self.gradient_color)?,
            "CameraPosition" => row(&self.camera_position)?,
            "CameraTarget" => row(&self.camera_target)?,
            "CameraUpVector" => row(&self.camera_up_vector)?,
            "CameraZoom" => number(self.camera_zoom),
            "Lighting" => switch(self.lighting),
            "AmbientLight" => number(self.ambient_light),
            "DiffuseLight" => number(self.diffuse_light),
            "RenderingQuality" => Value::Text(self.rendering_quality.into()),
            "OrientationAxes" => switch(self.orientation_axes),
            "Box" => switch(self.box_outline),
            "ScaleBar" => switch(self.scale_bar),
            "Denoising" => switch(self.denoising),
            "Title" => Value::Text(self.title.clone()),
            "Parent" => match self.figure_number(e) {
                Some(_) => figure_handle(e, &self.figure)?,
                None => no_handles(e)?,
            },
            _ => self.children(e)?,
        })
    }
}

fn construct_viewer(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    if !a.len().is_multiple_of(2) {
        return Err(if basic::text(e, &a[0]).is_some() {
            format!("{VIEWER}: properties must be given as name-value pairs")
        } else {
            format!(
                "{VIEWER}: viewer3d(parent) is not supported yet; viewer3d opens its own figure"
            )
        });
    }
    // Validate every setting before a figure is opened.
    let mut viewer = Viewer::new(ObjectIdentity::default());
    for (name, value) in pairs(e, VIEWER, a)? {
        let name = property_name(VIEWER, &VIEWER_PROPERTIES, &name)?;
        if name == "Parent" {
            return Err(format!(
                "{VIEWER}: Parent is not supported yet; viewer3d opens its own figure"
            ));
        }
        viewer.set(e, name, value)?;
    }
    e.call("figure", Vec::new(), out)?;
    let number = e.current_figure;
    let mut figure = e.graphics_figure(number)?.clone();
    viewer.figure = figure.identity.clone();
    figure.axes.view = crate::plot::view3d::VIEW_3D;
    viewer.paint(&mut figure, true);
    figure.validate()?;
    e.check_cancel()?;
    e.publish_graphics_figure(number, figure);
    viewer3d_new(e, Object::Viewer(Box::new(viewer)))
}

/// The axes handle a viewer3d object stands for as a Volume `Parent`
/// (volume/show.rs). None: `parent` is not a viewer3d object.
pub(in crate::engine) fn viewer_axes(e: &Engine, parent: &Value) -> Option<Result<GraphicsHandle>> {
    let id = viewer3d_id(e, parent)?;
    let (object, deleted) = viewer3d_get(e, id)?;
    let Object::Viewer(viewer) = object else {
        return Some(Err(
            "Volume Parent must be an Axes handle or a viewer3d object, not a labelvolshow object"
                .into(),
        ));
    };
    let figure = (!deleted)
        .then(|| viewer.figure_number(e))
        .flatten()
        .and_then(|n| e.graphics_figure(n).ok());
    Some(match figure {
        Some(f) => Ok(GraphicsHandle::axes(&f.identity, &f.axes.identity)),
        None => Err("Volume Parent: the viewer3d window was closed".into()),
    })
}

// ----- labelvolshow -----

fn volume_dims(who: &str, what: &str, v: &Value) -> Result<[usize; 3]> {
    let d = v.dims();
    let &[rows, cols, pages] = d.as_ref() else {
        return Err(format!("{who}: {what} must be a nonempty 3-D array"));
    };
    let voxels = rows
        .checked_mul(cols)
        .and_then(|n| n.checked_mul(pages))
        .filter(|&n| n > 0)
        .ok_or_else(|| format!("{who}: {what} must be a nonempty 3-D array"))?;
    if voxels > MAX_VOLUME_VOXELS {
        return Err(format!(
            "{who}: {what} exceeds the {MAX_VOLUME_VOXELS} voxel limit"
        ));
    }
    Ok([rows, cols, pages])
}

/// The label of every voxel as a real number (categorical: its code).
fn label_values(e: &Engine, v: &Value) -> Result<([usize; 3], Vec<f64>)> {
    let dims = volume_dims(LABELS, "L", v)?;
    let data = match v {
        Value::Container(Array::Categorical(c)) => c.codes().iter().map(|&k| k as f64).collect(),
        Value::Container(Array::Typed(a))
            if matches!(
                a.class(),
                crate::typed_array::NumericClass::Int64 | crate::typed_array::NumericClass::Uint64
            ) =>
        {
            // Labels must stay distinct: f64 merges int64/uint64 values above 2^53.
            for i in 0..a.len() {
                if i % CANCEL_STRIDE == 0 {
                    e.check_cancel()?;
                }
                if a.int(i).unsigned_abs() > (1u128 << 53) {
                    return Err(format!(
                        "{LABELS}: {} labels above 2^53 are not supported",
                        a.class().name()
                    ));
                }
            }
            v.clone().matrix(&e.cancel)?.data().to_vec()
        }
        Value::Matrix(_) | Value::Logical(_) | Value::Container(Array::Typed(_)) => {
            v.clone().matrix(&e.cancel)?.data().to_vec()
        }
        Value::Complex(_) => return Err(format!("{LABELS}: complex input is not supported")),
        _ => {
            return Err(format!(
                "{LABELS}: L must be a 3-D numeric or categorical array"
            ));
        }
    };
    Ok((dims, data))
}

/// LabelsPresent of `labels`, which are replaced by their 1-based index in it.
fn index_labels(e: &Engine, labels: &mut [f64]) -> Result<Vec<f64>> {
    let mut present: Vec<f64> = Vec::new();
    let mut last = f64::NAN;
    for chunk in labels.chunks(CANCEL_STRIDE) {
        e.check_cancel()?;
        for &x in chunk {
            if x == last {
                continue;
            }
            if !x.is_finite() {
                return Err(format!("{LABELS}: L must contain finite label values"));
            }
            last = x;
            // -0 and 0 are one label.
            let x = x + 0.;
            if let Err(at) = present.binary_search_by(|p| p.total_cmp(&x)) {
                if present.len() == MAX_LABELS {
                    return Err(format!(
                        "{LABELS}: L has more than {MAX_LABELS} distinct labels"
                    ));
                }
                present.insert(at, x);
            }
        }
    }
    let mut last = (f64::NAN, 0.);
    for chunk in labels.chunks_mut(CANCEL_STRIDE) {
        e.check_cancel()?;
        for x in chunk {
            if *x != last.0 {
                let at = present
                    .binary_search_by(|p| p.total_cmp(&(*x + 0.)))
                    .expect("every label was collected");
                last = (*x, (at + 1) as f64);
            }
            *x = last.1;
        }
    }
    Ok(present)
}

fn intensity(e: &Engine, v: &Value, dims: [usize; 3]) -> Result<Intensity> {
    if volume_dims(LABELS, "V", v)? != dims {
        return Err(format!(
            "{LABELS}: L and V must be the same size ([{}] and [{}])",
            dims.map(|n| n.to_string()).join(" "),
            v.dims()
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    let class = match v {
        Value::Matrix(_) => ImageDataClass::Double,
        Value::Logical(_) => ImageDataClass::Logical,
        Value::Container(Array::Typed(t)) => ImageDataClass::Typed(t.class()),
        Value::Complex(_) => return Err(format!("{LABELS}: complex input is not supported")),
        _ => {
            return Err(format!(
                "{LABELS}: V must be a 3-D numeric or logical array"
            ));
        }
    };
    let data: Arc<[f64]> = Arc::from(v.clone().matrix(&e.cancel)?.data());
    e.check_cancel()?;
    let (lo, hi) = crate::plot::volume::finite_min_max(&data);
    Ok(Intensity {
        data,
        class,
        limits: [lo, hi],
    })
}

/// The reference's random colormap is replaced by the fixed overlay palette
/// in label order; label 0 (the background) is black.
fn default_label_colors(present: &[f64]) -> Vec<[f64; 3]> {
    let palette = default_overlay_colormap();
    let mut next = 0;
    present
        .iter()
        .map(|&label| {
            if label == 0. {
                [0.; 3]
            } else {
                next += 1;
                palette[(next - 1) % palette.len()]
            }
        })
        .collect()
}

impl LabelVolume {
    fn count(&self) -> usize {
        self.present.len()
    }
    fn shows_intensity(&self) -> bool {
        self.show_intensity && self.intensity.is_some()
    }
    /// The per-label vector of a property, `numLabels` elements.
    fn per_label(&self, e: &Engine, name: &str, v: &Value) -> Result<Vec<f64>> {
        let n = self.count();
        match vector(e, v) {
            Some(d) if d.len() == n => Ok(d),
            _ => Err(format!(
                "{LABELS}: {name} must be a numLabels-by-1 vector; L has {n} label{}",
                if n == 1 { "" } else { "s" }
            )),
        }
    }
    fn set(&mut self, e: &Engine, name: &'static str, v: &Value) -> Result<()> {
        let who = LABELS;
        match name {
            "BackgroundColor" => self.background_color = color(e, who, name, v)?,
            "CameraPosition" => self.camera_position = vec3(e, who, name, v)?,
            "CameraTarget" => self.camera_target = vec3(e, who, name, v)?,
            "CameraUpVector" => {
                let up = vec3(e, who, name, v)?;
                if up == [0.; 3] {
                    return Err(format!("{who}: CameraUpVector must not be [0 0 0]"));
                }
                self.camera_up_vector = up;
            }
            "CameraViewAngle" => {
                self.camera_view_angle = match scalar(e, v) {
                    Some(a) if (0. ..180.).contains(&a) => a,
                    _ => {
                        return Err(format!(
                            "{who}: CameraViewAngle must be an angle in the range [0, 180)"
                        ));
                    }
                }
            }
            "InteractionsEnabled" => self.interactions_enabled = flag(e, who, name, v)?,
            "LabelColor" => {
                let n = self.count();
                let bad = || {
                    format!(
                        "{who}: LabelColor must be a numLabels-by-3 matrix with values in [0, 1]; L has {n} label{}",
                        if n == 1 { "" } else { "s" }
                    )
                };
                let (rows, cols, d) = numbers(e, v).ok_or_else(bad)?;
                if rows != n || cols != 3 || d.iter().any(|c| !(0. ..=1.).contains(c)) {
                    return Err(bad());
                }
                self.label_color = (0..n).map(|i| [d[i], d[n + i], d[2 * n + i]]).collect();
            }
            "LabelOpacity" => {
                let d = self.per_label(e, name, v)?;
                if d.iter().any(|a| !(0. ..=1.).contains(a)) {
                    return Err(format!(
                        "{who}: LabelOpacity values must be in the range [0, 1]"
                    ));
                }
                self.label_opacity = d;
            }
            "LabelVisibility" => {
                let d = self.per_label(e, name, v)?;
                if d.iter().any(|&x| x != 0. && x != 1.) {
                    return Err(format!("{who}: LabelVisibility must be a logical vector"));
                }
                self.label_visibility = d.iter().map(|&x| x == 1.).collect();
            }
            "ScaleFactors" => {
                self.scale_factors = match vector(e, v).as_deref() {
                    Some(&[x, y, z]) if [x, y, z].iter().all(|s| s.is_finite() && *s > 0.) => {
                        [x, y, z]
                    }
                    _ => {
                        return Err(format!(
                            "{who}: ScaleFactors must be a 1-by-3 vector of positive numbers"
                        ));
                    }
                }
            }
            "ShowIntensityVolume" => {
                let show = flag(e, who, name, v)?;
                if show && self.intensity.is_none() {
                    return Err(format!(
                        "{who}: ShowIntensityVolume needs an intensity volume; create the object with labelvolshow(L, V)"
                    ));
                }
                self.show_intensity = show;
            }
            "VolumeOpacity" => self.volume_opacity = unit(e, who, name, v)?,
            "VolumeThreshold" => self.volume_threshold = unit(e, who, name, v)?,
            "LabelsPresent" => {
                return Err(format!(
                    "{who}: LabelsPresent is read-only; it lists the label values of L"
                ));
            }
            _ => {
                return Err(format!(
                    "{who}: Parent cannot be changed; pass Parent when the object is created"
                ));
            }
        }
        Ok(())
    }
    /// Draw the stored settings into the Volume object.
    fn configure(&self, volume: &mut VolumeObject) {
        let (data, class, limits, alphamap) = match &self.intensity {
            Some(i) if self.show_intensity => {
                let alpha = (0..256)
                    .map(|k| {
                        if k as f64 / 255. >= self.volume_threshold {
                            self.volume_opacity
                        } else {
                            0.
                        }
                    })
                    .collect();
                (&i.data, i.class, i.limits, alpha)
            }
            // Labels alone: the data is not drawn (opacity 0 everywhere).
            _ => (
                &self.indices,
                ImageDataClass::Double,
                [0., self.count() as f64],
                vec![0.; 2],
            ),
        };
        if !Arc::ptr_eq(&volume.data, data) {
            volume.data = data.clone();
            volume.data_revision = ObjectIdentity::default();
        }
        volume.exact_data = None;
        volume.data_class = class;
        volume.data_limits = limits;
        volume.data_limits_manual = true;
        volume.rendering_style = RenderingStyle::VolumeRendering;
        volume.colormap = Arc::new(default_volume_colormap());
        volume.alphamap = Arc::new(alphamap);
        volume.transformation = self.scale_factors;
        volume.visible = true;
        if !volume
            .overlay_data
            .as_ref()
            .is_some_and(|o| Arc::ptr_eq(&o.data, &self.indices))
        {
            volume.overlay_data = Some(OverlayVolume {
                data: self.indices.clone(),
                class: OverlayDataClass::Double,
            });
        }
        volume.overlay_rendering_style = OverlayRenderingStyle::LabelOverlay;
        volume.overlay_colormap = Arc::new(self.label_color.clone());
        let embedded = self.shows_intensity();
        volume.overlay_alphamap = Arc::new(
            self.label_visibility
                .iter()
                .zip(&self.label_opacity)
                .map(|(&visible, &opacity)| match (visible, embedded) {
                    (false, _) => 0.,
                    (true, true) => 1.,
                    (true, false) => opacity,
                })
                .collect(),
        );
    }
    /// Draw the settings into the figure that holds the Volume; the view
    /// direction only when a camera property was set (`camera`).
    fn paint(&self, figure: &mut Figure, camera: bool) -> Result<()> {
        if holder(figure, &self.volume).is_none() {
            return Ok(());
        }
        figure.set_canvas_color(canvas(self.background_color));
        let axes = holder(figure, &self.volume).expect("the volume was found above");
        paint_axes(axes, self.background_color);
        if camera && let Some(view) = view_angles(self.camera_position, self.camera_target) {
            axes.view = view;
        }
        let volume = axes
            .extras
            .volumes
            .iter_mut()
            .find(|v| v.identity.same_object(&self.volume))
            .expect("the volume was found above");
        self.configure(volume);
        volume.validate()
    }
    /// The figure number while the Volume is drawn.
    fn figure_number(&self, e: &Engine) -> Option<u32> {
        e.locate_graphics(&GraphicsHandle::volume(&self.volume))
            .ok()
            .map(|at| at.figure)
    }
    fn get(&self, e: &Engine, name: &str) -> Result<Value> {
        let n = self.count();
        Ok(match name {
            "BackgroundColor" => row(&self.background_color)?,
            "CameraPosition" => row(&self.camera_position)?,
            "CameraUpVector" => row(&self.camera_up_vector)?,
            "CameraTarget" => row(&self.camera_target)?,
            "CameraViewAngle" => number(self.camera_view_angle),
            "InteractionsEnabled" => logical(self.interactions_enabled),
            "LabelColor" => {
                let mut data = Vec::with_capacity(3 * n);
                for channel in 0..3 {
                    data.extend(self.label_color.iter().map(|c| c[channel]));
                }
                Value::Matrix(Matrix::from_column_vec(n, 3, data)?)
            }
            "LabelOpacity" => column(self.label_opacity.clone())?,
            "LabelsPresent" => column(self.present.clone())?,
            "LabelVisibility" => Value::Logical(LogicalMatrix::from_column_vec(
                n,
                1,
                self.label_visibility.iter().map(|&b| u8::from(b)).collect(),
                &e.cancel,
            )?),
            "ScaleFactors" => row(&self.scale_factors)?,
            "ShowIntensityVolume" => logical(self.show_intensity),
            "VolumeOpacity" => number(self.volume_opacity),
            "VolumeThreshold" => number(self.volume_threshold),
            _ => match self.figure_number(e) {
                Some(number) => figure_handle(e, &e.graphics_figure(number)?.identity)?,
                None => no_handles(e)?,
            },
        })
    }
}

/// The figure number a `Parent` value names: a figure handle or the number
/// of an open figure.
fn parent_figure(e: &Engine, parent: &Value) -> Result<u32> {
    let bad = || format!("{LABELS}: Parent must be a figure handle");
    if let Some(n) = scalar(e, parent) {
        return e
            .figure_ids()
            .into_iter()
            .find(|&id| f64::from(id) == n)
            .ok_or_else(bad);
    }
    let Value::Container(Array::Graphics(handles)) = parent else {
        return Err(bad());
    };
    let handle = handles.scalar_handle().map_err(|_| bad())?;
    if handle.kind() != GraphicsKind::Figure {
        return Err(bad());
    }
    Ok(e.locate_graphics(handle).map_err(|_| bad())?.figure)
}

fn construct_labels(e: &mut Engine, a: &[Value], _out: &mut Execution) -> Result<Value> {
    let usage = || {
        format!(
            "{LABELS}: expected labelvolshow(L), labelvolshow(L, V) or either with Name, Value properties"
        )
    };
    let Some(first) = a.first() else {
        return Err(usage());
    };
    // labelvolshow(L, V, ...) has an even number of leading name-value slots.
    let has_volume = a.len().is_multiple_of(2);
    if has_volume && basic::text(e, &a[1]).is_some() {
        return Err(usage());
    }
    let options = pairs(e, LABELS, &a[1 + usize::from(has_volume)..])?;
    let (dims, mut labels) = label_values(e, first)?;
    let present = index_labels(e, &mut labels)?;
    let intensity = if has_volume {
        Some(intensity(e, &a[1], dims)?)
    } else {
        None
    };
    let background: Vec<bool> = present.iter().map(|&label| label == 0.).collect();
    let mut state = LabelVolume {
        volume: ObjectIdentity::default(),
        dims,
        indices: Arc::from(labels),
        label_color: default_label_colors(&present),
        label_opacity: background.iter().map(|&b| f64::from(!b)).collect(),
        label_visibility: background.iter().map(|&b| !b).collect(),
        present,
        show_intensity: intensity.is_some(),
        intensity,
        volume_opacity: 0.5,
        volume_threshold: 0.4,
        background_color: [0.3, 0.75, 0.93],
        camera_position: [4., 4., 2.5],
        camera_up_vector: [0., 0., 1.],
        camera_target: [0., 0., 0.],
        camera_view_angle: 15.,
        interactions_enabled: true,
        scale_factors: [1., 1., 1.],
    };
    let mut parent = None;
    for (name, value) in options {
        let name = property_name(LABELS, &LABELS_PROPERTIES, &name)?;
        if name == "Parent" {
            parent = Some(parent_figure(e, value)?);
        } else {
            state.set(e, name, value)?;
        }
    }
    if let Some(number) = parent {
        e.select_figure(number)?;
    }
    let mut figure = e.surface_target();
    let number = e.current_figure;
    let mut volume = VolumeObject::new(state.dims, state.indices.clone(), ImageDataClass::Double);
    state.volume = volume.identity.clone();
    state.configure(&mut volume);
    figure.axes.extras.volumes.push(volume);
    state.paint(&mut figure, true)?;
    figure.validate()?;
    e.check_cancel()?;
    e.publish_graphics_figure(number, figure);
    viewer3d_new(e, Object::Labels(Box::new(state)))
}

// ----- object protocol -----

fn live(e: &Engine, id: u64) -> Result<Object> {
    match viewer3d_get(e, id) {
        Some((object, false)) => Ok(object.clone()),
        _ => Err(DELETED.into()),
    }
}

/// Whether the object's display still exists.
fn shown(e: &Engine, o: &Object) -> bool {
    match o {
        Object::Viewer(v) => v.figure_number(e).is_some(),
        Object::Labels(s) => s.figure_number(e).is_some(),
    }
}

pub(super) fn property(e: &Engine, o: &Object, name: &str) -> Result<Value> {
    let name = canonical(o.properties(), name).ok_or_else(|| {
        format!(
            "Unrecognized method, property, or field '{name}' for class '{}'.",
            o.class()
        )
    })?;
    match o {
        Object::Viewer(v) => v.get(e, name),
        Object::Labels(s) => s.get(e, name),
    }
}

/// Apply name-value settings to the object and redraw its display.
fn update(e: &mut Engine, id: u64, settings: &[(String, Value)]) -> Result<()> {
    let mut object = live(e, id)?;
    let mut camera = false;
    for (name, value) in settings {
        let name = property_name(object.who(), object.properties(), name)?;
        camera |= name.starts_with("Camera");
        match &mut object {
            Object::Viewer(v) => v.set(e, name, value)?,
            Object::Labels(s) => s.set(e, name, value)?,
        }
    }
    let number = match &object {
        Object::Viewer(v) => v.figure_number(e),
        Object::Labels(s) => s.figure_number(e),
    };
    // A closed display keeps the settings only.
    if let Some(number) = number {
        let mut figure = e.graphics_figure(number)?.clone();
        match &object {
            Object::Viewer(v) => v.paint(&mut figure, camera),
            Object::Labels(s) => s.paint(&mut figure, camera)?,
        }
        figure.validate()?;
        e.check_cancel()?;
        e.publish_graphics_figure(number, figure);
    }
    viewer3d_replace(e, id, object)
}

/// delete(obj) and close(viewer): remove the display, then invalidate the handle.
fn remove(e: &mut Engine, id: u64, out: &mut Execution) -> Result<()> {
    let Some((object, deleted)) = viewer3d_get(e, id) else {
        return Err(DELETED.into());
    };
    if deleted {
        return Ok(());
    }
    match object.clone() {
        Object::Viewer(v) => {
            if v.figure_number(e).is_some() {
                let handle = figure_handle(e, &v.figure)?;
                e.call("close", vec![handle], out)?;
            }
        }
        Object::Labels(s) => {
            if let Some(number) = s.figure_number(e) {
                let mut figure = e.graphics_figure(number)?.clone();
                if let Some(axes) = holder(&mut figure, &s.volume) {
                    axes.extras
                        .volumes
                        .retain(|v| !v.identity.same_object(&s.volume));
                }
                e.publish_graphics_figure(number, figure);
            }
        }
    }
    viewer3d_delete(e, id);
    Ok(())
}

fn names(e: &Engine, list: &[&str]) -> Result<Value> {
    let values = list
        .iter()
        .map(|s| CharacterRow::from_text(s, &e.cancel).map(|v| Arc::new(Array::Character(v))))
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        list.len(),
        1,
        values,
        &e.cancel,
    )?)))
}

pub(super) fn object_method(
    e: &mut Engine,
    id: u64,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    let Some((object, deleted)) = viewer3d_get(e, id) else {
        return Ok(None);
    };
    let object = object.clone();
    let who = object.who();
    Ok(Some(match name {
        "isvalid" if rest.is_empty() => logical(!deleted && shown(e, &object)),
        "isprop" | "ismethod" if rest.len() == 1 => {
            let asked = basic::text(e, &rest[0])
                .ok_or_else(|| format!("{who}: expected a property or method name"))?;
            logical(if name == "isprop" {
                object.properties().contains(&asked.as_str())
            } else {
                METHODS.contains(&asked.as_str())
            })
        }
        "properties" | "fieldnames" if rest.is_empty() => names(e, object.properties())?,
        "methods" if rest.is_empty() => names(e, &METHODS)?,
        "get" => {
            live(e, id)?;
            match rest {
                [] => {
                    let slots = object
                        .properties()
                        .iter()
                        .map(|p| property(e, &object, p)?.array(&e.cancel).map(Arc::new))
                        .collect::<Result<Vec<_>>>()?;
                    Value::Container(Array::Struct(StructArray::from_slots(
                        1,
                        1,
                        object.properties().iter().map(|p| (*p).into()).collect(),
                        slots,
                        &e.cancel,
                    )?))
                }
                [asked] => {
                    let asked = basic::text(e, asked)
                        .ok_or_else(|| format!("{who}: a property name must be text"))?;
                    property(e, &object, property_name(who, object.properties(), &asked)?)?
                }
                _ => return Err(format!("{who}: use get(obj) or get(obj, 'Property')")),
            }
        }
        "set" => {
            if rest.is_empty() {
                return Err(format!("{who}: use set(obj, 'Property', value, ...)"));
            }
            let settings: Vec<(String, Value)> = pairs(e, who, rest)?
                .into_iter()
                .map(|(n, v)| (n, v.clone()))
                .collect();
            update(e, id, &settings)?;
            Value::Void
        }
        "delete" if rest.is_empty() => {
            remove(e, id, out)?;
            Value::Void
        }
        "close" if rest.is_empty() => {
            if matches!(object, Object::Labels(_)) {
                return Err(
                    "close: a labelvolshow object has no window of its own; use delete(h) or close its figure"
                        .into(),
                );
            }
            remove(e, id, out)?;
            Value::Void
        }
        _ => return Ok(None),
    }))
}

/// `obj.Name`, `obj.Name(index)` and `obj.method(...)`.
pub(super) fn member(
    e: &mut Engine,
    id: u64,
    name: &str,
    args: Option<&[Expr]>,
    out: &mut Execution,
) -> Result<Value> {
    if METHODS.contains(&name) {
        let rest = match args {
            Some(args) => e.function_arguments(args, None, out)?,
            None => Vec::new(),
        };
        return object_method(e, id, name, &rest, out)?
            .ok_or_else(|| format!("{name}: invalid arguments"));
    }
    let object = live(e, id)?;
    let value = property(e, &object, name)?;
    match args {
        Some(args) if !args.is_empty() => e.index_value(value, args, out),
        _ => Ok(value),
    }
}

/// `obj.Name = value` and `obj.Name(index) = value`: the handle changes in place.
pub(super) fn assign(
    e: &mut Engine,
    id: u64,
    steps: &[PathStep],
    value: Array,
    out: &mut Execution,
) -> Result<()> {
    let object = live(e, id)?;
    let name = match steps.first() {
        Some(PathStep::Field(name)) => name.clone(),
        Some(PathStep::Dynamic(expr)) => e.dynamic_field_name(expr, out)?,
        _ => {
            return Err(format!(
                "{}: indexing is not supported; assign a property (obj.Name = value)",
                object.who()
            ));
        }
    };
    let name = property_name(object.who(), object.properties(), &name)?;
    let value = if steps.len() > 1 {
        let current = property(e, &object, name)?.array(&e.cancel)?;
        e.assign_step(Some(current), &steps[1..], value, false, out)?
    } else {
        value
    };
    update(e, id, &[(name.to_owned(), Value::from(value))])
}

fn numbers_text(values: &[f64]) -> String {
    let items: Vec<String> = values.iter().map(|x| x.to_string()).collect();
    format!("[{}]", items.join(" "))
}

/// The display body: one line per property.
pub(super) fn body(e: &Engine, o: &Object) -> String {
    let on = |b: bool| if b { "on" } else { "off" }.to_owned();
    let lines: Vec<(&str, String)> = match o {
        Object::Viewer(v) => {
            let children = e
                .figures()
                .find(|(_, f)| f.identity.same_object(&v.figure))
                .map_or(0, |(_, f)| {
                    f.all_axes()
                        .map(|(_, a)| a.extras.volumes.len())
                        .sum::<usize>()
                });
            vec![
                ("BackgroundColor", numbers_text(&v.background_color)),
                ("BackgroundGradient", on(v.background_gradient)),
                ("GradientColor", numbers_text(&v.gradient_color)),
                ("CameraPosition", numbers_text(&v.camera_position)),
                ("CameraTarget", numbers_text(&v.camera_target)),
                ("CameraUpVector", numbers_text(&v.camera_up_vector)),
                ("CameraZoom", v.camera_zoom.to_string()),
                ("Lighting", on(v.lighting)),
                ("AmbientLight", v.ambient_light.to_string()),
                ("DiffuseLight", v.diffuse_light.to_string()),
                ("RenderingQuality", format!("'{}'", v.rendering_quality)),
                ("OrientationAxes", on(v.orientation_axes)),
                ("Box", on(v.box_outline)),
                ("ScaleBar", on(v.scale_bar)),
                ("Denoising", on(v.denoising)),
                ("Title", format!("'{}'", v.title)),
                (
                    "Children",
                    if children == 0 {
                        "[0x0 GraphicsPlaceholder]".to_owned()
                    } else {
                        format!("[{children}x1 Volume]")
                    },
                ),
            ]
        }
        Object::Labels(s) => {
            let n = s.count();
            vec![
                ("BackgroundColor", numbers_text(&s.background_color)),
                ("CameraPosition", numbers_text(&s.camera_position)),
                ("CameraUpVector", numbers_text(&s.camera_up_vector)),
                ("CameraTarget", numbers_text(&s.camera_target)),
                ("CameraViewAngle", s.camera_view_angle.to_string()),
                (
                    "InteractionsEnabled",
                    u8::from(s.interactions_enabled).to_string(),
                ),
                ("LabelColor", format!("[{n}x3 double]")),
                ("LabelOpacity", format!("[{n}x1 double]")),
                ("LabelsPresent", format!("[{n}x1 double]")),
                ("LabelVisibility", format!("[{n}x1 logical]")),
                ("ScaleFactors", numbers_text(&s.scale_factors)),
                (
                    "ShowIntensityVolume",
                    u8::from(s.show_intensity).to_string(),
                ),
                ("VolumeOpacity", s.volume_opacity.to_string()),
                ("VolumeThreshold", s.volume_threshold.to_string()),
            ]
        }
    };
    let width = lines.iter().map(|(n, _)| n.len()).max().unwrap_or(0) + 4;
    let mut text = format!(
        "  {} with properties:\n\n",
        match o {
            Object::Viewer(_) => "Viewer",
            Object::Labels(_) => LABELS,
        }
    );
    for (name, value) in lines {
        text.push_str(&format!("{name:>width$}: {value}\n"));
    }
    text
}

use crate::engine::objects::{ObjExtAssign, ObjExtMethod, ObjectState};

/// A new viewer3d or labelvolshow handle object.
pub(super) fn viewer3d_new(e: &mut Engine, o: Object) -> crate::Result<Value> {
    crate::engine::objects::obj_new_ext(e, Box::new(o))
}
/// Object ID of a viewer3d or labelvolshow handle argument (even if deleted).
pub(super) fn viewer3d_id(e: &Engine, v: &Value) -> Option<u64> {
    crate::engine::objects::obj_ext_entry::<Object>(e, v).map(|(id, _)| id)
}
/// State and deleted flag of a viewer3d or labelvolshow handle.
pub(super) fn viewer3d_get(e: &Engine, id: u64) -> Option<(&Object, bool)> {
    let o = crate::engine::objects::obj_ext_any::<Object>(e, id)?;
    Some((o, crate::engine::objects::obj_ext_deleted(e, id)))
}
/// Change a viewer3d or labelvolshow handle in place, updating tracked object bytes.
pub(super) fn viewer3d_replace(e: &mut Engine, id: u64, o: Object) -> crate::Result<()> {
    crate::engine::objects::obj_ext_replace(e, id, Box::new(o))
}
/// Invalidate a viewer3d or labelvolshow handle (delete, close).
pub(super) fn viewer3d_delete(e: &mut Engine, id: u64) {
    crate::engine::objects::obj_ext_delete(e, id);
}

/// viewer3d or labelvolshow: mutable handle semantics.
impl ObjectState for Object {
    fn class_name(&self) -> &'static str {
        Object::class(self)
    }
    fn bytes(&self) -> usize {
        Object::bytes(self)
    }
    fn clone_box(&self) -> Box<dyn ObjectState> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
    fn property(&self, e: &Engine, name: &str) -> crate::Result<Value> {
        property(e, self, name)
    }
    fn member(&self) -> Option<crate::engine::objects::ObjExtMember> {
        Some(member)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(viewer3d_method)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        Some(viewer3d_assign)
    }
    fn body(&self, e: &Engine) -> String {
        body(e, self)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(Object::class(self))
    }
}

fn viewer3d_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> crate::Result<Option<Option<Value>>> {
    Ok(object_method(e, id, name, rest, out)?.map(Some))
}

fn viewer3d_assign(
    e: &mut Engine,
    id: u64,
    _name: &str,
    steps: &[PathStep],
    value: crate::Array,
    out: &mut Execution,
) -> crate::Result<()> {
    assign(e, id, steps, value, out)
}

/// `graphics_call_with_line_defaults` object query/handle pre-hook for
/// `viewer3d` and `labelvolshow`.
pub fn object_call_hook(
    engine: &mut super::Engine,
    name: &str,
    args: &[super::Value],
    out: &mut super::Execution,
) -> crate::Result<Option<super::Value>> {
    if matches!(
        name,
        "isprop"
            | "ismethod"
            | "properties"
            | "methods"
            | "fieldnames"
            | "get"
            | "set"
            | "close"
            | "delete"
            | "isvalid"
    ) && args
        .first()
        .is_some_and(|v| viewer3d_id(engine, v).is_some())
        && engine.resolve_function(name)?.is_none()
    {
        return engine
            .obj_call(name, args, out)?
            .ok_or_else(|| {
                format!("{name}: invalid arguments for a viewer3d or labelvolshow object")
            })
            .map(Some);
    }
    Ok(None)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `volume_viewer3d` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, profiler, volume_viewer3d};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && volume_viewer3d::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            volume_viewer3d::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_build_message_names_the_function() {
        for name in ["viewer3d", "labelvolshow"] {
            assert_eq!(
                browser_message(name),
                format!("{name} is not available in the browser build; use the desktop MatRust")
            );
        }
    }

    // Camera direction as MATLAB view(az, el): az from -y towards +x, el above xy.
    #[test]
    fn camera_direction_becomes_view_angles() {
        let close =
            |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9;
        assert!(close(
            view_angles([0., -5., 0.], [0.; 3]).unwrap(),
            [0., 0.]
        ));
        assert!(close(
            view_angles([5., 0., 0.], [0.; 3]).unwrap(),
            [90., 0.]
        ));
        assert!(close(
            view_angles([0., 0., 2.], [0.; 3]).unwrap(),
            [0., 90.]
        ));
        assert!(close(
            view_angles([1., 1., 1.], [0.; 3]).unwrap(),
            [135., (1f64 / 3f64.sqrt()).asin().to_degrees()]
        ));
        assert!(close(
            view_angles([2., 1., 3.], [1., 2., 3.]).unwrap(),
            [45., 0.]
        ));
        assert!(view_angles([1., 2., 3.], [1., 2., 3.]).is_none());
    }
}
