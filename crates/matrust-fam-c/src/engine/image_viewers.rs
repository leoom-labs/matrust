//! 2-D image viewers, movie conversion and image file dialogs:
//! `imgetfile`, `imputfile`, `imsave`, `immovie`, `imageshow` and `viewer2d`.
//!
//! Behaviour follows the public MathWorks Image Processing Toolbox reference
//! pages (documentation text only).
//! - File dialogs (`imgetfile`, `imputfile`, `imsave`) reuse the engine's
//!   [`DialogRequest`] / [`DialogReply`] host channel (`src/engine/dialogs.rs`),
//!   so desktop hosts show native pickers and headless tests script replies.
//! - `immovie` builds the same `1xK` struct array (`cdata`, `colormap`) as
//!   `getframe` (`src/engine/plots_compose.rs`).
//! - `viewer2d` and `imageshow` are handle objects in the engine object table
//!   (`ObjState::ImageViewer`, pattern `src/engine/volume_viewer3d.rs`), backed
//!   by a `Figure` and drawn through the existing `ImageObject` path (no new
//!   renderer). Interactive pan/zoom pointer events are out of scope here.
use super::dialogs::{DialogReply, DialogRequest, FileFilter};
use super::files_more::FilesMoreExt;
use super::image_basic as basic;
use super::{Engine, Execution, Value, objects};
use crate::plot::{Axes, Figure, ImageDataClass, ImageMapping, ImageObject};
use crate::syntax::{Expr, PathStep};
use crate::typed_array::{TypedArray, TypedData};
use crate::{
    Array, CellArray, CharacterRow, GraphicsArray, GraphicsHandle, GraphicsKind, LogicalMatrix,
    Matrix, NumericClass, ObjectIdentity, Result, StructArray,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) const VIEWER2D_CLASS: &str = "images.ui.graphics2d.Viewer";
pub(super) const IMAGESHOW_CLASS: &str = "images.ui.graphics.Image";
const DELETED: &str = "Invalid or deleted object.";
const MAX_MOVIE_FRAMES: usize = 32_768;

const VIEWER2D_PROPERTIES: [&str; 12] = [
    "BackgroundColor",
    "Title",
    "ScaleBar",
    "ScaleBarUnits",
    "OrientationAxes",
    "Interactions",
    "CurrentPoint",
    "Visible",
    "Tag",
    "UserData",
    "Parent",
    "Children",
];

const IMAGESHOW_PROPERTIES: [&str; 15] = [
    "Data",
    "DisplayRange",
    "DisplayRangeMode",
    "Colormap",
    "Interpolation",
    "AlphaData",
    "Visible",
    "Parent",
    "Tag",
    "UserData",
    "Transformation",
    "OverlayData",
    "OverlayColormap",
    "OverlayAlphamap",
    "OverlayDisplayRange",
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

const INTERPOLATIONS: [&str; 2] = ["nearest", "linear"];
const RANGE_MODES: [&str; 3] = ["auto", "manual", "data-range"];
const INTERACTIONS: [&str; 2] = ["all", "none"];

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "imgetfile" | "imputfile" | "imsave" | "immovie" | "imageshow" | "viewer2d"
    )
}

pub fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    match name {
        "imgetfile" => imgetfile(e, a, count, out),
        "imputfile" => imputfile(e, a, count, out),
        "imsave" => imsave(e, a, count, out),
        "immovie" => immovie(e, a, count),
        "viewer2d" => {
            if count > 1 {
                return Err("viewer2d: too many output arguments".into());
            }
            Ok(vec![construct_viewer2d(e, a, out)?])
        }
        "imageshow" => {
            if count > 1 {
                return Err("imageshow: too many output arguments".into());
            }
            Ok(vec![construct_imageshow(e, a, out)?])
        }
        _ => Err(format!("{name}: unknown image viewer builtin")),
    }
}

// =========================================================================
// File dialogs: imgetfile, imputfile, imsave
// =========================================================================

fn filter_entry(patterns: &[&str], label: &str) -> FileFilter {
    FileFilter {
        patterns: patterns.iter().map(|s| (*s).to_owned()).collect(),
        label: label.to_owned(),
    }
}

/// Formats `imread` supports in this build (matching `imformats` factory list).
fn imread_filters() -> Vec<FileFilter> {
    vec![
        filter_entry(
            &[
                "*.bmp", "*.jp2", "*.j2c", "*.j2k", "*.jpg", "*.jpeg", "*.pbm", "*.pcx", "*.pgm",
                "*.png", "*.pnm", "*.ppm", "*.ras", "*.tif", "*.tiff", "*.xwd",
            ],
            "All Image Files",
        ),
        filter_entry(&["*.png"], "Portable Network Graphics (*.png)"),
        filter_entry(
            &["*.jpg", "*.jpeg"],
            "Joint Photographic Experts Group (*.jpg, *.jpeg)",
        ),
        filter_entry(
            &["*.tif", "*.tiff"],
            "Tagged Image File Format (*.tif, *.tiff)",
        ),
        filter_entry(&["*.bmp"], "Windows Bitmap (*.bmp)"),
        filter_entry(&["*.jp2", "*.j2c", "*.j2k"], "JPEG 2000 (*.jp2)"),
        filter_entry(&["*.pbm"], "Portable Bitmap (*.pbm)"),
        filter_entry(&["*.pcx"], "Windows Paintbrush (*.pcx)"),
        filter_entry(&["*.pgm"], "Portable Graymap (*.pgm)"),
        filter_entry(&["*.pnm"], "Portable Any Map (*.pnm)"),
        filter_entry(&["*.ppm"], "Portable Pixmap (*.ppm)"),
        filter_entry(&["*.ras"], "Sun Raster (*.ras)"),
        filter_entry(&["*.xwd"], "X Window Dump (*.xwd)"),
        filter_entry(&["*.*"], "All Files (*.*)"),
    ]
}

/// Formats `imwrite` supports in this build.
fn imwrite_filters() -> Vec<FileFilter> {
    vec![
        filter_entry(&["*.png"], "Portable Network Graphics (*.png)"),
        filter_entry(
            &["*.jpg", "*.jpeg"],
            "Joint Photographic Experts Group (*.jpg, *.jpeg)",
        ),
        filter_entry(
            &["*.tif", "*.tiff"],
            "Tagged Image File Format (*.tif, *.tiff)",
        ),
        filter_entry(&["*.bmp"], "Windows Bitmap (*.bmp)"),
        filter_entry(&["*.gif"], "Graphics Interchange Format (*.gif)"),
        filter_entry(&["*.jp2"], "JPEG 2000 (*.jp2)"),
        filter_entry(&["*.pbm"], "Portable Bitmap (*.pbm)"),
        filter_entry(&["*.pcx"], "Windows Paintbrush (*.pcx)"),
        filter_entry(&["*.pgm"], "Portable Graymap (*.pgm)"),
        filter_entry(&["*.pnm"], "Portable Any Map (*.pnm)"),
        filter_entry(&["*.ppm"], "Portable Pixmap (*.ppm)"),
        filter_entry(&["*.ras"], "Sun Raster (*.ras)"),
        filter_entry(&["*.xwd"], "X Window Dump (*.xwd)"),
    ]
}

fn ask_dialog(
    e: &mut Engine,
    who: &str,
    request: DialogRequest,
    out: &mut Execution,
) -> Result<DialogReply> {
    match e.dlg_ask_raw(request, out)? {
        DialogReply::Unsupported => Err(format!(
            "{who} requires an interactive window; this host has no dialog UI."
        )),
        DialogReply::Failed(msg) => Err(format!("{who}: {msg}")),
        reply => Ok(reply),
    }
}

fn resolve_folder(e: &Engine, folder: Option<PathBuf>) -> Option<PathBuf> {
    match folder {
        Some(f) if f.is_absolute() => Some(f),
        Some(f) => Some(match e.current_folder() {
            Some(cur) => cur.join(f),
            None => f,
        }),
        None => e.current_folder().map(Path::to_path_buf),
    }
}

fn path_to_string(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| "File path is not valid UTF-8.".to_owned())
}

fn imgetfile(e: &mut Engine, a: &[Value], count: usize, out: &mut Execution) -> Result<Vec<Value>> {
    if count > 2 {
        return Err("imgetfile: too many output arguments".into());
    }
    if !a.len().is_multiple_of(2) {
        return Err("imgetfile: optional arguments must be name-value pairs".into());
    }
    let mut initial_path: Option<PathBuf> = None;
    let mut multiple = false;
    for (name, val) in pairs(e, "imgetfile", a)? {
        if name.eq_ignore_ascii_case("initialpath") {
            let p = basic::text(e, val).ok_or_else(|| {
                "imgetfile: InitialPath must be a string or character vector".to_owned()
            })?;
            if !p.is_empty() {
                initial_path = Some(PathBuf::from(p));
            }
        } else if name.eq_ignore_ascii_case("multiselect") {
            multiple = on_off_or_logical(e, "imgetfile", "MultiSelect", val)?;
        } else {
            return Err(format!(
                "imgetfile: unsupported option '{name}'; supported: InitialPath, MultiSelect"
            ));
        }
    }
    let request = DialogRequest::OpenFile {
        title: "Open Image".into(),
        filters: imread_filters(),
        folder: resolve_folder(e, initial_path),
        name: String::new(),
        multiple,
    };
    let reply = ask_dialog(e, "imgetfile", request, out)?;
    let mut values = match reply {
        DialogReply::Files { folder, names, .. } if !names.is_empty() => {
            let filename = if multiple {
                let slots = names
                    .iter()
                    .map(|n| {
                        let full = path_to_string(&folder.join(n))?;
                        Ok(Arc::new(Array::Character(CharacterRow::from_text(
                            &full, &e.cancel,
                        )?)))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Value::Container(Array::Cell(CellArray::from_shared(
                    1,
                    slots.len(),
                    slots,
                    &e.cancel,
                )?))
            } else {
                Value::Text(path_to_string(&folder.join(&names[0]))?)
            };
            vec![filename, logical(false)]
        }
        DialogReply::Cancelled | DialogReply::Files { .. } => {
            let empty = if multiple {
                Value::Container(Array::Cell(CellArray::from_shared(
                    0,
                    0,
                    Vec::new(),
                    &e.cancel,
                )?))
            } else {
                Value::Text(String::new())
            };
            vec![empty, logical(true)]
        }
        other => return Err(format!("imgetfile: unexpected dialog reply {other:?}")),
    };
    values.truncate(count.max(1));
    Ok(values)
}

fn imputfile_dialog(
    e: &mut Engine,
    who: &str,
    out: &mut Execution,
) -> Result<Option<(String, String)>> {
    let filters = imwrite_filters();
    let request = DialogRequest::SaveFile {
        title: "Save Image".into(),
        filters: filters.clone(),
        folder: resolve_folder(e, None),
        name: String::new(),
    };
    let reply = ask_dialog(e, who, request, out)?;
    match reply {
        DialogReply::Files {
            folder,
            names,
            filter,
        } if !names.is_empty() => {
            let raw_name = &names[0];
            let name_ext = Path::new(raw_name)
                .extension()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase)
                .filter(|s| !s.is_empty());
            let filter_ext = filters
                .get(filter)
                .and_then(|f| f.patterns.first())
                .and_then(|p| p.strip_prefix("*."))
                .filter(|s| !s.is_empty() && *s != "*")
                .map(str::to_ascii_lowercase);
            let (full_name, ext) = match (name_ext, filter_ext) {
                (Some(ext), _) => (raw_name.clone(), ext),
                (None, Some(ext)) => (format!("{raw_name}.{ext}"), ext),
                (None, None) => (raw_name.clone(), String::new()),
            };
            let full_path = path_to_string(&folder.join(full_name))?;
            Ok(Some((full_path, ext)))
        }
        DialogReply::Cancelled | DialogReply::Files { .. } => Ok(None),
        other => Err(format!("{who}: unexpected dialog reply {other:?}")),
    }
}

fn imputfile(e: &mut Engine, a: &[Value], count: usize, out: &mut Execution) -> Result<Vec<Value>> {
    if !a.is_empty() {
        return Err("imputfile: too many input arguments".into());
    }
    if count > 3 {
        return Err("imputfile: too many output arguments".into());
    }
    let mut values = match imputfile_dialog(e, "imputfile", out)? {
        Some((filename, ext)) => vec![Value::Text(filename), Value::Text(ext), logical(false)],
        None => vec![
            Value::Text(String::new()),
            Value::Text(String::new()),
            logical(true),
        ],
    };
    values.truncate(count.max(1));
    Ok(values)
}

fn extract_image_from_handle(
    e: &mut Engine,
    handle: &Value,
    out: &mut Execution,
) -> Result<(Value, Option<Value>)> {
    // 1. Check if it is a viewer2d or imageshow object handle.
    if let Some(id) = image_viewer_id(e, handle) {
        let (obj, deleted) = image_viewer_get(e, id).ok_or(DELETED)?;
        if deleted {
            return Err(format!("imsave: {DELETED}"));
        }
        match obj {
            Object::ImageShow(im) => return Ok((im.data.clone(), None)),
            Object::Viewer2d(v) => {
                // Use the newest live child imageshow's data if present.
                let child_id = v.children.iter().rev().find_map(|(cid, _)| {
                    image_viewer_get(e, *cid).and_then(|(_, del)| (!del).then_some(*cid))
                });
                if let Some(cid) = child_id
                    && let Some((Object::ImageShow(im), false)) = image_viewer_get(e, cid)
                {
                    return Ok((im.data.clone(), None));
                }
                return Err("imsave: viewer2d contains no image".into());
            }
        }
    }
    // 2. Otherwise must be a graphics handle (Image, Axes, or Figure).
    let gh = super::graphics_handles::handle(handle).map_err(|_| {
        "imsave: input must be an image, axes, figure, imageshow, or viewer2d handle".to_owned()
    })?;
    let img_val = match gh.kind() {
        GraphicsKind::Image => handle.clone(),
        GraphicsKind::Axes | GraphicsKind::Figure => {
            let found = e.call("imhandles", vec![handle.clone()], out)?;
            match &found {
                Value::Container(Array::Graphics(g)) if !g.is_empty() => {
                    let first = g.get_linear(0)?.clone();
                    Value::Container(Array::Graphics(GraphicsArray::from_shared(
                        1,
                        1,
                        vec![first],
                        &e.cancel,
                    )?))
                }
                _ => return Err("imsave: no image found in the specified target".into()),
            }
        }
        _ => {
            return Err(
                "imsave: input must be an image, axes, figure, imageshow, or viewer2d handle"
                    .into(),
            );
        }
    };
    let cdata = e.call(
        "get",
        vec![img_val.clone(), Value::Text("CData".into())],
        out,
    )?;
    let mapping = e.call(
        "get",
        vec![img_val.clone(), Value::Text("CDataMapping".into())],
        out,
    )?;
    let is_direct = basic::text(e, &mapping).is_some_and(|s| s.eq_ignore_ascii_case("direct"));
    let is_indexed = is_direct && cdata.dims().len() == 2 && !matches!(cdata, Value::Logical(_));
    let cmap = if is_indexed {
        let ax = e.call("get", vec![img_val, Value::Text("Parent".into())], out)?;
        Some(e.call("get", vec![ax, Value::Text("Colormap".into())], out)?)
    } else {
        None
    };
    Ok((cdata, cmap))
}

fn imsave(e: &mut Engine, a: &[Value], count: usize, out: &mut Execution) -> Result<Vec<Value>> {
    if a.len() > 1 {
        return Err("imsave: too many input arguments".into());
    }
    if count > 2 {
        return Err("imsave: too many output arguments".into());
    }
    let (cdata, cmap) = if let Some(target) = a.first() {
        extract_image_from_handle(e, target, out)?
    } else {
        let fig = e.call("imgcf", Vec::new(), out)?;
        let found = e.call("imhandles", vec![fig], out)?;
        match &found {
            Value::Container(Array::Graphics(g)) if !g.is_empty() => {
                let first = g.get_linear(0)?.clone();
                let img = Value::Container(Array::Graphics(GraphicsArray::from_shared(
                    1,
                    1,
                    vec![first],
                    &e.cancel,
                )?));
                extract_image_from_handle(e, &img, out)?
            }
            _ => return Err("imsave: no image found in the current figure".into()),
        }
    };

    let mut values = match imputfile_dialog(e, "imsave", out)? {
        Some((filename, _ext)) => {
            let write_args = match cmap {
                Some(map) => vec![cdata, map, Value::Text(filename.clone())],
                None => vec![cdata, Value::Text(filename.clone())],
            };
            e.fl2_run("imwrite", &write_args, 0, out)?;
            vec![Value::Text(filename), logical(false)]
        }
        None => vec![Value::Text(String::new()), logical(true)],
    };
    values.truncate(count.max(1));
    Ok(values)
}

// =========================================================================
// immovie
// =========================================================================

fn float_to_u8(v: f64) -> u8 {
    if !v.is_finite() || v <= 0. {
        0
    } else if v >= 1. {
        255
    } else {
        (v * 255.).round() as u8
    }
}

fn u16_to_u8(v: u16) -> u8 {
    ((u32::from(v) * 255 + 32767) / 65535) as u8
}

fn validate_colormap(e: &Engine, who: &str, v: &Value) -> Result<Matrix> {
    let Some((rows, cols, data)) = numbers(e, v) else {
        return Err(format!("{who}: colormap must be an M-by-3 numeric matrix"));
    };
    if rows == 0 || cols != 3 || !data.iter().all(|x| x.is_finite() && (0. ..=1.).contains(x)) {
        return Err(format!(
            "{who}: colormap must be a nonempty M-by-3 matrix with values in [0, 1]"
        ));
    }
    Matrix::from_column_vec(rows, cols, data)
}

fn immovie(e: &mut Engine, a: &[Value], count: usize) -> Result<Vec<Value>> {
    if a.is_empty() || a.len() > 2 {
        return Err("immovie: expected immovie(RGB) or immovie(X, map)".into());
    }
    if count > 1 {
        return Err("immovie: too many output arguments".into());
    }
    let arr = &a[0];
    let map_arg = a.get(1).filter(|v| !is_empty_val(v));
    let dims = arr.dims();

    if let Some(map_val) = map_arg {
        // Indexed multiframe image: M x N x 1 x K (or M x N for K = 1).
        let (m, n, k) = match &dims[..] {
            [m, n] => (*m, *n, 1usize),
            [m, n, 1, k] => (*m, *n, *k),
            _ => {
                return Err(
                    "immovie: indexed multiframe array X must have size M-by-N-by-1-by-K".into(),
                );
            }
        };
        if m == 0 || n == 0 || k == 0 {
            return Err("immovie: input array must be non-empty".into());
        }
        if k > MAX_MOVIE_FRAMES {
            return Err(format!(
                "immovie: frame count {k} exceeds maximum {MAX_MOVIE_FRAMES}"
            ));
        }
        let map = Arc::new(Array::Numeric(validate_colormap(e, "immovie", map_val)?));
        let frame_len = m.checked_mul(n).ok_or("immovie: frame size overflow")?;
        e.preflight_elements(frame_len.checked_mul(k).ok_or("immovie: size overflow")?)?;

        let mut slots = Vec::with_capacity(2 * k);
        for f in 0..k {
            e.check_cancel()?;
            let start = f * frame_len;
            let end = start + frame_len;
            let cdata: Array = match arr {
                Value::Matrix(mat) => {
                    Array::Numeric(Matrix::from_column_slice(m, n, &mat.data()[start..end])?)
                }
                Value::Container(Array::Typed(t)) => match t.data() {
                    TypedData::Uint8(d) => Array::Typed(TypedArray::checked(
                        m,
                        n,
                        TypedData::Uint8(Arc::new(d[start..end].to_vec())),
                    )?),
                    TypedData::Uint16(d) => Array::Typed(TypedArray::checked(
                        m,
                        n,
                        TypedData::Uint16(Arc::new(d[start..end].to_vec())),
                    )?),
                    TypedData::Single(d) => Array::Typed(TypedArray::checked(
                        m,
                        n,
                        TypedData::Single(Arc::new(d[start..end].to_vec())),
                    )?),
                    _ => {
                        return Err(
                            "immovie: indexed X must be uint8, uint16, single, or double".into(),
                        );
                    }
                },
                _ => {
                    return Err(
                        "immovie: indexed X must be uint8, uint16, single, or double".into(),
                    );
                }
            };
            slots.push(Arc::new(cdata));
            slots.push(map.clone());
        }
        let movie = StructArray::from_slots(
            1,
            k,
            vec!["cdata".into(), "colormap".into()],
            slots,
            &e.cancel,
        )?;
        Ok(vec![Value::Container(Array::Struct(movie))])
    } else {
        // Truecolor multiframe image: M x N x 3 x K (or M x N x 3 for K = 1).
        let (m, n, k) = match &dims[..] {
            [m, n, 3] => (*m, *n, 1usize),
            [m, n, 3, k] => (*m, *n, *k),
            _ => {
                return Err(
                    "immovie: truecolor multiframe array RGB must have size M-by-N-by-3-by-K"
                        .into(),
                );
            }
        };
        if m == 0 || n == 0 || k == 0 {
            return Err("immovie: input array must be non-empty".into());
        }
        if k > MAX_MOVIE_FRAMES {
            return Err(format!(
                "immovie: frame count {k} exceeds maximum {MAX_MOVIE_FRAMES}"
            ));
        }
        let frame_len = m
            .checked_mul(n)
            .and_then(|v| v.checked_mul(3))
            .ok_or("immovie: frame size overflow")?;
        e.preflight_elements(frame_len.checked_mul(k).ok_or("immovie: size overflow")?)?;
        let empty_map = Arc::new(Array::Numeric(Matrix::filled(0, 0, 0.)?));

        let mut slots = Vec::with_capacity(2 * k);
        for f in 0..k {
            e.check_cancel()?;
            let start = f * frame_len;
            let end = start + frame_len;
            let bytes: Vec<u8> = match arr {
                Value::Container(Array::Typed(t)) => match t.data() {
                    TypedData::Uint8(d) => d[start..end].to_vec(),
                    TypedData::Uint16(d) => d[start..end].iter().copied().map(u16_to_u8).collect(),
                    TypedData::Single(d) => d[start..end]
                        .iter()
                        .copied()
                        .map(|v| float_to_u8(f64::from(v)))
                        .collect(),
                    _ => {
                        return Err("immovie: RGB must be uint8, uint16, single, or double".into());
                    }
                },
                Value::Matrix(mat) => mat.data()[start..end]
                    .iter()
                    .copied()
                    .map(float_to_u8)
                    .collect(),
                _ => {
                    return Err("immovie: RGB must be uint8, uint16, single, or double".into());
                }
            };
            let cdata = TypedArray::checked(m, n * 3, TypedData::Uint8(bytes.into()))?
                .with_dims(&[m, n, 3])?;
            slots.push(Arc::new(Array::Typed(cdata)));
            slots.push(empty_map.clone());
        }
        let movie = StructArray::from_slots(
            1,
            k,
            vec!["cdata".into(), "colormap".into()],
            slots,
            &e.cancel,
        )?;
        Ok(vec![Value::Container(Array::Struct(movie))])
    }
}

// =========================================================================
// viewer2d and imageshow objects (ObjState::ImageViewer)
// =========================================================================

#[derive(Clone, Debug)]
pub(super) enum Object {
    Viewer2d(Box<Viewer2d>),
    ImageShow(Box<ImageShow>),
}

#[derive(Clone, Debug)]
pub(super) struct Viewer2d {
    figure: ObjectIdentity,
    children: Vec<(u64, Array)>,
    background_color: [f64; 3],
    title: String,
    scale_bar: bool,
    scale_bar_units: String,
    orientation_axes: bool,
    interactions: &'static str,
    current_point: [f64; 2],
    visible: bool,
    tag: String,
    user_data: Value,
}

#[derive(Clone, Debug)]
pub(super) struct ImageShow {
    viewer_id: u64,
    viewer_handle: Array,
    figure: ObjectIdentity,
    image_identity: ObjectIdentity,
    data: Value,
    display_range: [f64; 2],
    display_range_mode: &'static str,
    colormap: Matrix,
    interpolation: &'static str,
    alpha_data: Value,
    visible: bool,
    tag: String,
    user_data: Value,
    transformation: Matrix,
    overlay_data: Value,
    overlay_colormap: Value,
    overlay_alphamap: Value,
    overlay_display_range: Value,
}

impl Object {
    pub(super) fn class(&self) -> &'static str {
        match self {
            Self::Viewer2d(_) => VIEWER2D_CLASS,
            Self::ImageShow(_) => IMAGESHOW_CLASS,
        }
    }
    fn who(&self) -> &'static str {
        match self {
            Self::Viewer2d(_) => "viewer2d",
            Self::ImageShow(_) => "imageshow",
        }
    }
    fn is_alive(&self, e: &Engine) -> bool {
        match self {
            Self::Viewer2d(v) => v.figure_number(e).is_some(),
            Self::ImageShow(im) => {
                im.figure_number(e).is_some()
                    && image_viewer_get(e, im.viewer_id)
                        .is_some_and(|(o, del)| !del && o.is_alive(e))
            }
        }
    }
    fn properties(&self) -> &'static [&'static str] {
        match self {
            Self::Viewer2d(_) => &VIEWER2D_PROPERTIES,
            Self::ImageShow(_) => &IMAGESHOW_PROPERTIES,
        }
    }
    pub(super) fn push_children<'a>(&'a self, pending: &mut Vec<&'a Array>) {
        match self {
            Self::Viewer2d(v) => {
                for (_, handle) in &v.children {
                    pending.push(handle);
                }
                if let Value::Container(a) = &v.user_data {
                    pending.push(a);
                }
            }
            Self::ImageShow(im) => {
                pending.push(&im.viewer_handle);
                if let Value::Container(a) = &im.user_data {
                    pending.push(a);
                }
            }
        }
    }
    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Viewer2d(v) => {
                std::mem::size_of::<Viewer2d>()
                    + v.title.len()
                    + v.scale_bar_units.len()
                    + v.tag.len()
                    + v.children.len() * 16
                    + val_bytes(&v.user_data)
            }
            Self::ImageShow(im) => {
                std::mem::size_of::<ImageShow>()
                    + val_bytes(&im.data)
                    + im.colormap.data().len() * 8
                    + val_bytes(&im.alpha_data)
                    + im.tag.len()
                    + val_bytes(&im.user_data)
                    + val_bytes(&im.overlay_data)
                    + val_bytes(&im.overlay_colormap)
                    + val_bytes(&im.overlay_alphamap)
                    + val_bytes(&im.overlay_display_range)
            }
        }
    }
}

// ----- argument & value helpers -----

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

fn on_off_or_logical(e: &Engine, who: &str, prop: &str, v: &Value) -> Result<bool> {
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

fn color(e: &Engine, who: &str, prop: &str, v: &Value) -> Result<[f64; 3]> {
    let bad = || {
        format!(
            "{who}: {prop} must be an RGB triplet in [0, 1], a color name ('red', 'r', ...) or a hex code ('#RRGGBB')"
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

fn row(values: &[f64]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_slice(
        1,
        values.len(),
        values,
    )?))
}

fn logical(b: bool) -> Value {
    Value::Logical(LogicalMatrix::scalar(b))
}

fn switch(b: bool) -> Value {
    Value::Text(if b { "on" } else { "off" }.into())
}

fn empty_matrix() -> Result<Value> {
    Ok(Value::Matrix(Matrix::filled(0, 0, 0.)?))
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

fn canvas(rgb: [f64; 3]) -> [u8; 3] {
    rgb.map(|c| (c * 255.).round() as u8)
}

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

fn is_empty_val(v: &Value) -> bool {
    v.dims().contains(&0)
}

fn val_bytes(v: &Value) -> usize {
    match v {
        Value::Matrix(m) => m.data().len() * 8,
        Value::Logical(l) => l.data().len(),
        Value::Text(s) => s.len(),
        Value::Container(a) => a.retained_bytes(),
        _ => 0,
    }
}

fn gray_256() -> Result<Matrix> {
    let mut data = Vec::with_capacity(256 * 3);
    for _ in 0..3 {
        for i in 0..256 {
            data.push(i as f64 / 255.);
        }
    }
    Matrix::from_column_vec(256, 3, data)
}

fn identity_3x3() -> Result<Matrix> {
    Matrix::from_column_slice(3, 3, &[1., 0., 0., 0., 1., 0., 0., 0., 1.])
}

fn class_range_for(kind: basic::Kind) -> [f64; 2] {
    match kind {
        basic::Kind::Typed(NumericClass::Uint8) => [0., 255.],
        basic::Kind::Typed(NumericClass::Uint16) => [0., 65535.],
        basic::Kind::Typed(NumericClass::Int16) => [-32768., 32767.],
        basic::Kind::Typed(NumericClass::Int8) => [-128., 127.],
        basic::Kind::Typed(NumericClass::Uint32) => [0., 4294967295.],
        basic::Kind::Typed(NumericClass::Int32) => [-2147483648., 2147483647.],
        basic::Kind::Typed(c @ (NumericClass::Int64 | NumericClass::Uint64)) => {
            [c.min() as f64, c.max() as f64]
        }
        _ => [0., 1.],
    }
}

fn data_min_max(img: &basic::Img) -> [f64; 2] {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &v in &img.data {
        if v.is_finite() {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        [0., 1.]
    } else if lo < hi {
        [lo, hi]
    } else {
        [lo - 1., lo + 1.]
    }
}

fn build_image_object(
    e: &Engine,
    who: &str,
    data: &Value,
    identity: ObjectIdentity,
    visible: bool,
) -> Result<(ImageObject, basic::Img)> {
    let dense = super::sparse_fns::densify(e, who, data.clone())?;
    let img = basic::image(e, who, &dense)?;
    let mapping = match (img.c, img.kind) {
        (3, kind) => ImageMapping::TrueColor {
            full_scale: match kind {
                basic::Kind::Typed(NumericClass::Uint8) => 255.,
                basic::Kind::Typed(NumericClass::Uint16) => 65535.,
                _ => 1.,
            },
        },
        (1, _) => ImageMapping::Scaled,
        _ => return Err(format!("{who}: Data must be M-by-N or M-by-N-by-3")),
    };
    let mut object = ImageObject::new(img.h, img.w, Arc::from(img.data.as_slice()), mapping);
    object.identity = identity;
    object.visible = visible;
    object.data_class = match img.kind {
        basic::Kind::Double => ImageDataClass::Double,
        basic::Kind::Logical => ImageDataClass::Logical,
        basic::Kind::Typed(c) => ImageDataClass::Typed(c),
    };
    object.validate().map_err(|err| format!("{who}: {err}"))?;
    Ok((object, img))
}

fn cmap_rows(m: &Matrix) -> Vec<[f64; 3]> {
    let n = m.rows();
    let d = m.data();
    (0..n).map(|i| [d[i], d[n + i], d[2 * n + i]]).collect()
}

// ----- Viewer2d -----

impl Viewer2d {
    fn new(figure: ObjectIdentity) -> Result<Self> {
        Ok(Self {
            figure,
            children: Vec::new(),
            background_color: [0.94, 0.94, 0.94],
            title: String::new(),
            scale_bar: false,
            scale_bar_units: "px".into(),
            orientation_axes: false,
            interactions: "all",
            current_point: [0., 0.],
            visible: true,
            tag: String::new(),
            user_data: empty_matrix()?,
        })
    }

    fn figure_number(&self, e: &Engine) -> Option<u32> {
        e.figures()
            .find(|(_, f)| f.identity.same_object(&self.figure))
            .map(|(n, _)| n)
    }

    fn set(&mut self, e: &Engine, name: &'static str, v: &Value) -> Result<()> {
        let who = "viewer2d";
        match name {
            "BackgroundColor" => self.background_color = color(e, who, name, v)?,
            "Title" => {
                self.title = basic::text(e, v)
                    .ok_or_else(|| format!("{who}: Title must be a string or character vector"))?;
            }
            "ScaleBar" => self.scale_bar = on_off_or_logical(e, who, name, v)?,
            "ScaleBarUnits" => {
                self.scale_bar_units = basic::text(e, v).ok_or_else(|| {
                    format!("{who}: ScaleBarUnits must be a string or character vector")
                })?;
            }
            "OrientationAxes" => self.orientation_axes = on_off_or_logical(e, who, name, v)?,
            "Interactions" => {
                self.interactions = basic::text(e, v)
                    .and_then(|s| canonical(&INTERACTIONS, &s))
                    .ok_or_else(|| format!("{who}: Interactions must be 'all' or 'none'"))?;
            }
            "CurrentPoint" => {
                return Err(format!("{who}: CurrentPoint is read-only"));
            }
            "Visible" => self.visible = on_off_or_logical(e, who, name, v)?,
            "Tag" => {
                self.tag = basic::text(e, v)
                    .ok_or_else(|| format!("{who}: Tag must be a string or character vector"))?;
            }
            "UserData" => self.user_data = v.clone(),
            "Parent" => return Err(format!("{who}: Parent is read-only")),
            "Children" => {
                return Err(format!(
                    "{who}: Children is read-only; add an image with imageshow(I, Parent=viewer)"
                ));
            }
            _ => return Err(format!("{who}: unsupported property '{name}'")),
        }
        Ok(())
    }

    fn paint(&self, figure: &mut Figure) {
        figure.set_canvas_color(canvas(self.background_color));
        let axes = &mut figure.axes;
        paint_axes(axes, self.background_color);
        axes.title.clone_from(&self.title);
        axes.extras.axis_off = !self.orientation_axes;
    }

    fn children_value(&self, e: &Engine) -> Result<Value> {
        let mut live_slots: Vec<Arc<Array>> = self
            .children
            .iter()
            .filter_map(|(cid, _)| {
                image_viewer_get(e, *cid)
                    .and_then(|(co, del)| {
                        (!del && co.is_alive(e)).then(|| objects::image_viewer_slot(e, *cid))
                    })
                    .flatten()
            })
            .collect();
        if live_slots.is_empty() {
            return no_handles(e);
        }
        // Newest child first (MATLAB graphics convention).
        live_slots.reverse();
        objects::image_viewer_handle_array(e, live_slots)
    }

    fn get(&self, e: &Engine, name: &str) -> Result<Value> {
        Ok(match name {
            "BackgroundColor" => row(&self.background_color)?,
            "Title" => Value::Text(self.title.clone()),
            "ScaleBar" => switch(self.scale_bar),
            "ScaleBarUnits" => Value::Text(self.scale_bar_units.clone()),
            "OrientationAxes" => switch(self.orientation_axes),
            "Interactions" => Value::Text(self.interactions.into()),
            "CurrentPoint" => row(&self.current_point)?,
            "Visible" => switch(self.visible),
            "Tag" => Value::Text(self.tag.clone()),
            "UserData" => self.user_data.clone(),
            "Parent" => match self.figure_number(e) {
                Some(_) => figure_handle(e, &self.figure)?,
                None => no_handles(e)?,
            },
            "Children" => self.children_value(e)?,
            _ => return Err(format!("viewer2d: unsupported property '{name}'")),
        })
    }
}

fn construct_viewer2d(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let mut parent_fig: Option<(u32, ObjectIdentity)> = None;
    let mut rest = a;
    if !a.is_empty() && !a.len().is_multiple_of(2) {
        // First argument may be a parent Figure handle.
        if let Ok(h) = super::graphics_handles::handle(&a[0])
            && h.kind() == GraphicsKind::Figure
            && let Some((num, fig)) = e.figures().find(|(_, f)| f.identity.same_object(&h.object))
        {
            parent_fig = Some((num, fig.identity.clone()));
            rest = &a[1..];
        } else if basic::text(e, &a[0]).is_some() {
            return Err("viewer2d: properties must be given as name-value pairs".into());
        } else {
            return Err("viewer2d: parent must be a valid figure handle".into());
        }
    }
    // Validate properties before creating any figure.
    let mut viewer = Viewer2d::new(ObjectIdentity::default())?;
    for (name, val) in pairs(e, "viewer2d", rest)? {
        let name = property_name("viewer2d", &VIEWER2D_PROPERTIES, &name)?;
        if name == "Parent" {
            let h = super::graphics_handles::handle(val)
                .map_err(|_| "viewer2d: Parent must be a valid figure handle".to_owned())?;
            if h.kind() != GraphicsKind::Figure {
                return Err("viewer2d: Parent must be a valid figure handle".into());
            }
            let (num, fig) = e
                .figures()
                .find(|(_, f)| f.identity.same_object(&h.object))
                .ok_or_else(|| "viewer2d: Parent figure is closed or invalid".to_owned())?;
            parent_fig = Some((num, fig.identity.clone()));
            continue;
        }
        viewer.set(e, name, val)?;
    }
    let number = if let Some((num, id)) = parent_fig {
        viewer.figure = id;
        num
    } else {
        e.call("figure", Vec::new(), out)?;
        let num = e.current_figure;
        viewer.figure = e.graphics_figure(num)?.identity.clone();
        num
    };
    let mut figure = e.graphics_figure(number)?.clone();
    viewer.paint(&mut figure);
    figure.validate()?;
    e.publish_graphics_figure(number, figure);
    image_viewer_new(e, Object::Viewer2d(Box::new(viewer)))
}

// ----- ImageShow -----

impl ImageShow {
    fn figure_number(&self, e: &Engine) -> Option<u32> {
        e.figures()
            .find(|(_, f)| f.identity.same_object(&self.figure))
            .map(|(n, _)| n)
    }

    fn set(&mut self, e: &Engine, name: &'static str, v: &Value) -> Result<()> {
        let who = "imageshow";
        match name {
            "Data" => {
                let (_, img) =
                    build_image_object(e, who, v, self.image_identity.clone(), self.visible)?;
                self.data = v.clone();
                if self.display_range_mode == "auto" {
                    self.display_range = class_range_for(img.kind);
                } else if self.display_range_mode == "data-range" {
                    self.display_range = data_min_max(&img);
                }
            }
            "DisplayRange" => {
                if is_empty_val(v)
                    || basic::text(e, v).is_some_and(|s| s.eq_ignore_ascii_case("auto"))
                {
                    let (_, img) = build_image_object(
                        e,
                        who,
                        &self.data,
                        self.image_identity.clone(),
                        self.visible,
                    )?;
                    self.display_range = data_min_max(&img);
                    self.display_range_mode = "data-range";
                } else {
                    match vector(e, v).as_deref() {
                        Some(&[lo, hi]) if lo.is_finite() && hi.is_finite() && lo < hi => {
                            self.display_range = [lo, hi];
                            self.display_range_mode = "manual";
                        }
                        _ => {
                            return Err(format!(
                                "{who}: DisplayRange must be [low high] with low < high, or []"
                            ));
                        }
                    }
                }
            }
            "DisplayRangeMode" => {
                let mode = basic::text(e, v)
                    .and_then(|s| canonical(&RANGE_MODES, &s))
                    .ok_or_else(|| {
                        format!("{who}: DisplayRangeMode must be 'auto', 'manual', or 'data-range'")
                    })?;
                self.display_range_mode = mode;
                if mode == "auto" || mode == "data-range" {
                    let (_, img) = build_image_object(
                        e,
                        who,
                        &self.data,
                        self.image_identity.clone(),
                        self.visible,
                    )?;
                    self.display_range = if mode == "auto" {
                        class_range_for(img.kind)
                    } else {
                        data_min_max(&img)
                    };
                }
            }
            "Colormap" => {
                self.colormap = validate_colormap(e, who, v)?;
            }
            "Interpolation" => {
                self.interpolation = basic::text(e, v)
                    .and_then(|s| canonical(&INTERPOLATIONS, &s))
                    .ok_or_else(|| format!("{who}: Interpolation must be 'nearest' or 'linear'"))?;
            }
            "AlphaData" => {
                let Some((_, _, vals)) = numbers(e, v) else {
                    return Err(format!(
                        "{who}: AlphaData must be a scalar or 2-D numeric matrix in [0, 1]"
                    ));
                };
                if vals.is_empty() || !vals.iter().all(|x| x.is_finite() && (0. ..=1.).contains(x))
                {
                    return Err(format!("{who}: AlphaData values must be in [0, 1]"));
                }
                self.alpha_data = v.clone();
            }
            "Visible" => self.visible = on_off_or_logical(e, who, name, v)?,
            "Parent" => return Err(format!("{who}: Parent is read-only after creation")),
            "Tag" => {
                self.tag = basic::text(e, v)
                    .ok_or_else(|| format!("{who}: Tag must be a string or character vector"))?;
            }
            "UserData" => self.user_data = v.clone(),
            "Transformation" => {
                let Some((r, c, vals)) = numbers(e, v) else {
                    return Err(format!(
                        "{who}: Transformation must be a 3-by-3 numeric matrix"
                    ));
                };
                if r != 3 || c != 3 || !vals.iter().all(|x| x.is_finite()) {
                    return Err(format!(
                        "{who}: Transformation must be a finite 3-by-3 matrix"
                    ));
                }
                self.transformation = Matrix::from_column_vec(3, 3, vals)?;
            }
            "OverlayData" => {
                if !is_empty_val(v) && v.dims().len() != 2 {
                    return Err(format!("{who}: OverlayData must be a 2-D array or []"));
                }
                self.overlay_data = v.clone();
            }
            "OverlayColormap" => {
                if !is_empty_val(v) {
                    validate_colormap(e, who, v)?;
                }
                self.overlay_colormap = v.clone();
            }
            "OverlayAlphamap" => {
                if !is_empty_val(v) {
                    let Some((_, _, vals)) = numbers(e, v) else {
                        return Err(format!(
                            "{who}: OverlayAlphamap must be numeric with values in [0, 1]"
                        ));
                    };
                    if !vals.iter().all(|x| x.is_finite() && (0. ..=1.).contains(x)) {
                        return Err(format!("{who}: OverlayAlphamap values must be in [0, 1]"));
                    }
                }
                self.overlay_alphamap = v.clone();
            }
            "OverlayDisplayRange" => {
                if !is_empty_val(v) {
                    match vector(e, v).as_deref() {
                        Some(&[lo, hi]) if lo.is_finite() && hi.is_finite() && lo < hi => {}
                        _ => {
                            return Err(format!(
                                "{who}: OverlayDisplayRange must be [low high] with low < high, or []"
                            ));
                        }
                    }
                }
                self.overlay_display_range = v.clone();
            }
            _ => return Err(format!("{who}: unsupported property '{name}'")),
        }
        Ok(())
    }

    fn sync_figure(&self, e: &mut Engine) -> Result<()> {
        let Some(number) = self.figure_number(e) else {
            return Ok(());
        };
        let (object, _) = build_image_object(
            e,
            "imageshow",
            &self.data,
            self.image_identity.clone(),
            self.visible,
        )?;
        let mut figure = e.graphics_figure(number)?.clone();
        let axes = &mut figure.axes;
        axes.extras.y_reversed = true;
        axes.extras.clim = Some(self.display_range);
        axes.extras.colormap = Some(Arc::new(cmap_rows(&self.colormap)));
        if let Some(existing) = axes
            .extras
            .images
            .iter_mut()
            .find(|img| img.identity.same_object(&self.image_identity))
        {
            *existing = object;
        } else {
            axes.extras.images.push(object);
        }
        figure.validate()?;
        e.publish_graphics_figure(number, figure);
        Ok(())
    }

    fn get(&self, e: &Engine, name: &str) -> Result<Value> {
        Ok(match name {
            "Data" => self.data.clone(),
            "DisplayRange" => row(&self.display_range)?,
            "DisplayRangeMode" => Value::Text(self.display_range_mode.into()),
            "Colormap" => Value::Matrix(self.colormap.clone()),
            "Interpolation" => Value::Text(self.interpolation.into()),
            "AlphaData" => self.alpha_data.clone(),
            "Visible" => switch(self.visible),
            "Parent" => match image_viewer_get(e, self.viewer_id) {
                Some((_, false)) => Value::Container(self.viewer_handle.clone()),
                _ => no_handles(e)?,
            },
            "Tag" => Value::Text(self.tag.clone()),
            "UserData" => self.user_data.clone(),
            "Transformation" => Value::Matrix(self.transformation.clone()),
            "OverlayData" => self.overlay_data.clone(),
            "OverlayColormap" => self.overlay_colormap.clone(),
            "OverlayAlphamap" => self.overlay_alphamap.clone(),
            "OverlayDisplayRange" => self.overlay_display_range.clone(),
            _ => return Err(format!("imageshow: unsupported property '{name}'")),
        })
    }
}

fn construct_imageshow(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    if a.is_empty() {
        return Err(
            "imageshow: expected imageshow(I), imageshow(filename), or imageshow(..., Name=Value)"
                .into(),
        );
    }
    // Separate optional leading positional image/filename from Name-Value pairs.
    let (positional_data, pair_slice) = if a.len().is_multiple_of(2)
        && basic::text(e, &a[0]).is_some_and(|s| canonical(&IMAGESHOW_PROPERTIES, &s).is_some())
    {
        (None, a)
    } else {
        (Some(&a[0]), &a[1..])
    };
    let nv = pairs(e, "imageshow", pair_slice)?;

    let mut data_val: Option<Value> = match positional_data {
        Some(v) if basic::text(e, v).is_some() => {
            let mut read = e.fl2_run("imread", std::slice::from_ref(v), 1, out)?;
            Some(read.remove(0))
        }
        Some(v) => Some(v.clone()),
        None => None,
    };
    let mut parent_id: Option<u64> = None;
    let mut deferred: Vec<(&'static str, &Value)> = Vec::new();

    for (name, val) in nv {
        let canon = property_name("imageshow", &IMAGESHOW_PROPERTIES, &name)?;
        match canon {
            "Data" => data_val = Some(val.clone()),
            "Parent" => {
                let id = image_viewer_id(e, val).ok_or_else(|| {
                    "imageshow: Parent must be a valid viewer2d object".to_owned()
                })?;
                match image_viewer_get(e, id) {
                    Some((Object::Viewer2d(_), false)) => parent_id = Some(id),
                    _ => {
                        return Err("imageshow: Parent must be a valid viewer2d object".into());
                    }
                }
            }
            _ => deferred.push((canon, val)),
        }
    }

    let data = data_val.ok_or_else(|| "imageshow: image data is required".to_owned())?;
    let image_identity = ObjectIdentity::default();
    let (_, img) = build_image_object(e, "imageshow", &data, image_identity.clone(), true)?;

    // Build and validate ImageShow before creating a new viewer2d / figure.
    let mut im = ImageShow {
        viewer_id: 0,
        viewer_handle: Array::Numeric(Matrix::scalar(0.)),
        figure: ObjectIdentity::default(),
        image_identity,
        data,
        display_range: class_range_for(img.kind),
        display_range_mode: "auto",
        colormap: gray_256()?,
        interpolation: "nearest",
        alpha_data: Value::Matrix(Matrix::scalar(1.)),
        visible: true,
        tag: String::new(),
        user_data: empty_matrix()?,
        transformation: identity_3x3()?,
        overlay_data: empty_matrix()?,
        overlay_colormap: empty_matrix()?,
        overlay_alphamap: Value::Matrix(Matrix::scalar(0.5)),
        overlay_display_range: empty_matrix()?,
    };
    for (name, val) in deferred {
        im.set(e, name, val)?;
    }

    // Create a viewer2d in a new figure if no Parent was supplied.
    // Keep `_owned_viewer` alive until `viewer_slot` is upgraded from the object table.
    let _owned_viewer: Option<Value>;
    let viewer_id = match parent_id {
        Some(id) => {
            _owned_viewer = None;
            id
        }
        None => {
            let v_val = construct_viewer2d(e, &[], out)?;
            let id = image_viewer_id(e, &v_val)
                .ok_or_else(|| "imageshow: failed to create viewer2d parent".to_owned())?;
            _owned_viewer = Some(v_val);
            id
        }
    };
    let viewer_slot = objects::image_viewer_slot(e, viewer_id)
        .ok_or_else(|| "imageshow: parent viewer2d is no longer valid".to_owned())?;
    let viewer_handle = match objects::image_viewer_handle_array(e, vec![viewer_slot])? {
        Value::Container(a) => a,
        _ => return Err("imageshow: failed to build parent handle".into()),
    };
    let viewer_figure = match image_viewer_get(e, viewer_id) {
        Some((Object::Viewer2d(v), false)) => v.figure.clone(),
        _ => return Err("imageshow: parent viewer2d is no longer valid".into()),
    };
    im.viewer_id = viewer_id;
    im.viewer_handle = viewer_handle;
    im.figure = viewer_figure;
    im.sync_figure(e)?;

    let handle = image_viewer_new(e, Object::ImageShow(Box::new(im)))?;
    let child_id = image_viewer_id(e, &handle)
        .ok_or_else(|| "imageshow: failed to register object".to_owned())?;
    let child_handle = match &handle {
        Value::Container(a) => a.clone(),
        _ => return Err("imageshow: failed to register handle".into()),
    };

    // Register child on parent viewer2d.
    if let Some((Object::Viewer2d(v), false)) = image_viewer_get(e, viewer_id) {
        let mut v = v.clone();
        v.children.push((child_id, child_handle));
        image_viewer_replace(e, viewer_id, Object::Viewer2d(v))?;
    }
    Ok(handle)
}

// =========================================================================
// Engine object hooks (called from src/engine/objects.rs)
// =========================================================================

pub(super) fn property(e: &Engine, o: &Object, name: &str) -> Result<Value> {
    if !o.is_alive(e) {
        return Err(DELETED.into());
    }
    let name = property_name(o.who(), o.properties(), name)?;
    match o {
        Object::Viewer2d(v) => v.get(e, name),
        Object::ImageShow(im) => im.get(e, name),
    }
}

fn names_cell(e: &Engine, names: &[&str]) -> Result<Value> {
    let slots = names
        .iter()
        .map(|s| {
            Ok(Arc::new(Array::Character(CharacterRow::from_text(
                s, &e.cancel,
            )?)))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        slots.len(),
        1,
        slots,
        &e.cancel,
    )?)))
}

fn get_all_struct(e: &Engine, o: &Object) -> Result<Value> {
    let props = o.properties();
    let mut names = Vec::with_capacity(props.len());
    let mut slots = Vec::with_capacity(props.len());
    for &p in props {
        let val = property(e, o, p)?;
        names.push(p.to_owned());
        slots.push(Arc::new(val.array(&e.cancel)?));
    }
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?)))
}

fn apply_set(e: &mut Engine, id: u64, updates: &[(&str, &Value)]) -> Result<()> {
    let (obj, deleted) = image_viewer_get(e, id).ok_or(DELETED)?;
    if deleted || !obj.is_alive(e) {
        return Err(DELETED.into());
    }
    let mut obj = obj.clone();
    for &(raw_name, val) in updates {
        let canon = property_name(obj.who(), obj.properties(), raw_name)?;
        match &mut obj {
            Object::Viewer2d(v) => v.set(e, canon, val)?,
            Object::ImageShow(im) => im.set(e, canon, val)?,
        }
    }
    match &obj {
        Object::Viewer2d(v) => {
            if let Some(num) = v.figure_number(e) {
                let mut figure = e.graphics_figure(num)?.clone();
                v.paint(&mut figure);
                figure.validate()?;
                e.publish_graphics_figure(num, figure);
            }
        }
        Object::ImageShow(im) => {
            im.sync_figure(e)?;
        }
    }
    image_viewer_replace(e, id, obj)
}

fn delete_object(e: &mut Engine, id: u64, close_fig: bool, out: &mut Execution) -> Result<()> {
    let Some((obj, deleted)) = image_viewer_get(e, id) else {
        return Ok(());
    };
    if deleted || !obj.is_alive(e) {
        return Ok(());
    }
    match obj.clone() {
        Object::Viewer2d(v) => {
            for (cid, _) in &v.children {
                objects::image_viewer_delete(e, *cid);
            }
            objects::image_viewer_delete(e, id);
            if close_fig && let Some(num) = v.figure_number(e) {
                let h = figure_handle(e, &v.figure)?;
                let _ = e.call("close", vec![h], out);
                let _ = num;
            }
        }
        Object::ImageShow(im) => {
            objects::image_viewer_delete(e, id);
            if let Some((Object::Viewer2d(v), false)) = image_viewer_get(e, im.viewer_id) {
                let mut v = v.clone();
                v.children.retain(|(cid, _)| *cid != id);
                let _ = image_viewer_replace(e, im.viewer_id, Object::Viewer2d(v));
            }
            if let Some(num) = im.figure_number(e)
                && let Ok(fig) = e.graphics_figure(num).cloned()
            {
                let mut fig = fig;
                fig.axes
                    .extras
                    .images
                    .retain(|img| !img.identity.same_object(&im.image_identity));
                if fig.validate().is_ok() {
                    e.publish_graphics_figure(num, fig);
                }
            }
        }
    }
    Ok(())
}

pub(super) fn object_method(
    e: &mut Engine,
    id: u64,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Value>> {
    if !METHODS.contains(&name) {
        return Ok(None);
    }
    match name {
        "isvalid" => {
            if !rest.is_empty() {
                return Err("isvalid: too many input arguments".into());
            }
            let valid = image_viewer_get(e, id).is_some_and(|(o, del)| !del && o.is_alive(e));
            Ok(Some(logical(valid)))
        }
        "delete" | "close" => {
            if !rest.is_empty() {
                return Err(format!("{name}: too many input arguments"));
            }
            delete_object(e, id, true, out)?;
            Ok(Some(empty_matrix()?))
        }
        "properties" | "fieldnames" => {
            if !rest.is_empty() {
                return Err(format!("{name}: too many input arguments"));
            }
            let (obj, deleted) = image_viewer_get(e, id).ok_or(DELETED)?;
            if deleted || !obj.is_alive(e) {
                return Err(DELETED.into());
            }
            Ok(Some(names_cell(e, obj.properties())?))
        }
        "get" => {
            let (obj, deleted) = image_viewer_get(e, id).ok_or(DELETED)?;
            if deleted || !obj.is_alive(e) {
                return Err(DELETED.into());
            }
            let obj = obj.clone();
            match rest {
                [] => Ok(Some(get_all_struct(e, &obj)?)),
                [p] => {
                    let pname = basic::text(e, p)
                        .ok_or_else(|| "get: property name must be text".to_owned())?;
                    Ok(Some(property(e, &obj, &pname)?))
                }
                _ => Err("get: expected get(h) or get(h, propertyName)".into()),
            }
        }
        "set" => {
            let nv = pairs(e, "set", rest)?;
            let updates: Vec<(&str, &Value)> = nv.iter().map(|(k, v)| (k.as_str(), *v)).collect();
            apply_set(e, id, &updates)?;
            Ok(Some(empty_matrix()?))
        }
        _ => Ok(None),
    }
}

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
    let (obj, deleted) = image_viewer_get(e, id).ok_or(DELETED)?;
    if deleted || !obj.is_alive(e) {
        return Err(DELETED.into());
    }
    let obj = obj.clone();
    let value = property(e, &obj, name)?;
    match args {
        Some(args) if !args.is_empty() => e.index_value(value, args, out),
        _ => Ok(value),
    }
}

pub(super) fn assign(
    e: &mut Engine,
    id: u64,
    steps: &[PathStep],
    value: Array,
    _out: &mut Execution,
) -> Result<()> {
    let [PathStep::Field(name)] = steps else {
        return Err("Assign the complete property value.".into());
    };
    let val = Value::from(value);
    apply_set(e, id, &[(name.as_str(), &val)])
}

pub(super) fn body(e: &Engine, o: &Object) -> String {
    if !o.is_alive(e) {
        return format!(
            "  deleted {} handle.\n",
            match o {
                Object::Viewer2d(_) => "Viewer",
                Object::ImageShow(_) => "Image",
            }
        );
    }
    let on = |b: bool| if b { "'on'" } else { "'off'" }.to_owned();
    let lines: Vec<(&str, String)> = match o {
        Object::Viewer2d(v) => {
            let n = v
                .children
                .iter()
                .filter(|(cid, _)| {
                    image_viewer_get(e, *cid).is_some_and(|(co, del)| !del && co.is_alive(e))
                })
                .count();
            vec![
                (
                    "BackgroundColor",
                    format!(
                        "[{:.4} {:.4} {:.4}]",
                        v.background_color[0], v.background_color[1], v.background_color[2]
                    ),
                ),
                ("Title", format!("'{}'", v.title)),
                ("ScaleBar", on(v.scale_bar)),
                ("ScaleBarUnits", format!("'{}'", v.scale_bar_units)),
                ("OrientationAxes", on(v.orientation_axes)),
                ("Interactions", format!("'{}'", v.interactions)),
                ("Visible", on(v.visible)),
                (
                    "Children",
                    if n == 0 {
                        "[0x0 GraphicsPlaceholder]".to_owned()
                    } else {
                        format!("[{n}x1 Image]")
                    },
                ),
            ]
        }
        Object::ImageShow(im) => {
            let dims = im.data.dims();
            let shape = dims
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join("x");
            vec![
                ("Data", format!("[{shape}]")),
                (
                    "DisplayRange",
                    format!("[{:.4} {:.4}]", im.display_range[0], im.display_range[1]),
                ),
                ("DisplayRangeMode", format!("'{}'", im.display_range_mode)),
                ("Interpolation", format!("'{}'", im.interpolation)),
                ("Visible", on(im.visible)),
            ]
        }
    };
    let width = lines.iter().map(|(n, _)| n.len()).max().unwrap_or(0) + 4;
    let mut text = format!(
        "  {} with properties:\n\n",
        match o {
            Object::Viewer2d(_) => "Viewer",
            Object::ImageShow(_) => "Image",
        }
    );
    for (name, value) in lines {
        text.push_str(&format!("{name:>width$}: {value}\n"));
    }
    text
}

use crate::engine::objects::{ObjExtAssign, ObjExtMethod, ObjectState};

/// A new viewer2d or imageshow handle object.
pub(super) fn image_viewer_new(e: &mut Engine, o: Object) -> crate::Result<Value> {
    crate::engine::objects::obj_new_ext(e, Box::new(o))
}
/// Object ID of a viewer2d or imageshow handle argument (even if deleted).
pub(super) fn image_viewer_id(e: &Engine, v: &Value) -> Option<u64> {
    crate::engine::objects::obj_ext_entry::<Object>(e, v).map(|(id, _)| id)
}
/// State and deleted flag of a viewer2d or imageshow handle.
pub(super) fn image_viewer_get(e: &Engine, id: u64) -> Option<(&Object, bool)> {
    let o = crate::engine::objects::obj_ext_any::<Object>(e, id)?;
    Some((o, crate::engine::objects::obj_ext_deleted(e, id)))
}
/// Change a viewer2d or imageshow handle in place, updating tracked object bytes.
pub(super) fn image_viewer_replace(e: &mut Engine, id: u64, o: Object) -> crate::Result<()> {
    crate::engine::objects::obj_ext_replace(e, id, Box::new(o))
}

/// viewer2d or imageshow: mutable handle semantics.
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
    fn push_children<'a>(&'a self, pending: &mut Vec<&'a crate::Array>) {
        Object::push_children(self, pending);
    }
    fn property(&self, e: &Engine, name: &str) -> crate::Result<Value> {
        property(e, self, name)
    }
    fn member(&self) -> Option<crate::engine::objects::ObjExtMember> {
        Some(member)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(image_viewer_method)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        Some(image_viewer_assign)
    }
    fn body(&self, e: &Engine) -> String {
        body(e, self)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(Object::class(self))
    }
}

fn image_viewer_method(
    e: &mut Engine,
    _this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> crate::Result<Option<Option<Value>>> {
    Ok(object_method(e, id, name, rest, out)?.map(Some))
}

fn image_viewer_assign(
    e: &mut Engine,
    id: u64,
    _name: &str,
    steps: &[PathStep],
    value: crate::Array,
    out: &mut Execution,
) -> crate::Result<()> {
    assign(e, id, steps, value, out)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_viewers` of
/// `family_registry::OUTPUTS_RUN_9`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_viewers, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_viewers::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_viewers::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
