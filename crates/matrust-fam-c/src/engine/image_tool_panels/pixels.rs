//! Pixel inspection and magnification tool panels:
//! `impixelinfo`, `impixelinfoval`, `impixelregion`, `impixelregionpanel`,
//! and `immagbox`.
//!
//! Behaviour follows the public MathWorks Image Processing Toolbox reference
//! pages (documentation text only). Built exclusively on existing graphics
//! primitives (`figure`, `uipanel`, `uicontrol`, `imhandles`, `iptgetapi`,
//! `setappdata`/`getappdata`) so every panel works headless and through the
//! desktop UI without a new renderer.
use super::super::image_basic::{self as basic, Img, Kind};
use super::super::{Engine, Execution, Value};
use crate::syntax::{AnonymousFunction, Expr};
use crate::{
    Array, FunctionHandle, GraphicsArray, GraphicsHandle, GraphicsKind, Matrix, NumericClass,
    ObjectIdentity, Result, StructArray,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_TOOLS: usize = 256;
const MAX_IMAGES: usize = 64;
const MAX_CB_DEPTH: usize = 16;
const MAX_PARENT_DEPTH: usize = 32;
const DEFAULT_REGION_SIDE: usize = 3;
const PLACEHOLDER_TEXT: &str = "(X, Y) value";

/// Fast relaxed flag set once any pixel-info or pixel-region tool is created,
/// so the desktop figure hover hook pays a single atomic load when unused.
static ANY_PIXEL_TOOL_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn has_active_pixel_tools() -> bool {
    ANY_PIXEL_TOOL_ACTIVE.load(Ordering::Relaxed)
}

#[derive(Clone, Default)]
pub(super) struct PixelsState {
    next_id: usize,
    cb_depth: usize,
    info_vals: HashMap<usize, PixelInfoRecord>,
    region_panels: HashMap<usize, PixelRegionRecord>,
    mag_boxes: HashMap<usize, MagBoxRecord>,
}

#[derive(Clone)]
struct PixelInfoRecord {
    ctrl_handle: Value,
    images: Vec<Value>,
}

#[derive(Clone)]
struct PixelRegionRecord {
    panel_handle: Value,
    image_handle: Value,
    cells: Vec<Value>,
    rows: usize,
    cols: usize,
    center: [usize; 2], // [col, row] 1-based
}

#[derive(Clone)]
struct MagBoxRecord {
    edit_handle: Value,
    source: MagSource,
}

#[derive(Clone)]
enum MagSource {
    ScrollPanel(Value),
    ImageAxes {
        image_handle: Value,
        axes_handle: Value,
        parent_handle: Value,
    },
}

pub(super) fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    if count > 1 {
        return Err(format!("{name}: too many output arguments"));
    }
    match name {
        "impixelinfo" => {
            if is_internal_dispatch(args, "__hover__") {
                let n = hover_dispatch(e, args, out)?;
                return Ok(if count == 0 {
                    Vec::new()
                } else {
                    vec![scalar(n as f64)?]
                });
            }
            let h = impixelinfo(e, args, out)?;
            Ok(if count == 0 { Vec::new() } else { vec![h] })
        }
        "impixelinfoval" => {
            let h = impixelinfoval(e, args, out)?;
            Ok(if count == 0 { Vec::new() } else { vec![h] })
        }
        "impixelregion" => {
            let h = impixelregion(e, args, out)?;
            Ok(if count == 0 { Vec::new() } else { vec![h] })
        }
        "impixelregionpanel" => {
            if is_internal_dispatch(args, "__api__") {
                return region_api_dispatch(e, args, count, out);
            }
            let h = impixelregionpanel(e, args, out)?;
            Ok(if count == 0 { Vec::new() } else { vec![h] })
        }
        "immagbox" => {
            if is_internal_dispatch(args, "__cb__") {
                magbox_cb_dispatch(e, args, out)?;
                return Ok(Vec::new());
            }
            let h = immagbox(e, args, out)?;
            Ok(if count == 0 { Vec::new() } else { vec![h] })
        }
        _ => Err(format!("{name}: unknown pixel tool panel builtin")),
    }
}

// =========================================================================
// Shared helpers
// =========================================================================

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn scalar(x: f64) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(1, 1, vec![x])?))
}

fn row_vec(xs: &[f64]) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_slice(1, xs.len(), xs)?))
}

fn one_handle(v: &Value) -> Option<&GraphicsHandle> {
    super::super::graphics_handles::handle(v).ok()
}

fn is_handle_alive(e: &Engine, v: &Value) -> bool {
    one_handle(v).is_some_and(|h| e.locate_graphics(h).is_ok())
}

fn info_val_alive(e: &Engine, rec: &PixelInfoRecord) -> bool {
    is_handle_alive(e, &rec.ctrl_handle) && rec.images.iter().any(|im| is_handle_alive(e, im))
}

fn region_panel_alive(e: &Engine, rec: &PixelRegionRecord) -> bool {
    is_handle_alive(e, &rec.panel_handle) && is_handle_alive(e, &rec.image_handle)
}

fn mag_box_alive(e: &Engine, rec: &MagBoxRecord) -> bool {
    is_handle_alive(e, &rec.edit_handle)
        && match &rec.source {
            MagSource::ScrollPanel(sp) => is_handle_alive(e, sp),
            MagSource::ImageAxes {
                image_handle,
                axes_handle,
                parent_handle,
            } => {
                is_handle_alive(e, image_handle)
                    && is_handle_alive(e, axes_handle)
                    && is_handle_alive(e, parent_handle)
            }
        }
}

fn prune_pixels_state(e: &mut Engine) {
    let dead_info: Vec<usize> = super::state(e)
        .pixels
        .info_vals
        .iter()
        .filter_map(|(id, rec)| (!info_val_alive(e, rec)).then_some(*id))
        .collect();
    for id in dead_info {
        super::state_mut(e).pixels.info_vals.remove(&id);
    }

    let dead_region: Vec<usize> = super::state(e)
        .pixels
        .region_panels
        .iter()
        .filter_map(|(id, rec)| (!region_panel_alive(e, rec)).then_some(*id))
        .collect();
    for id in dead_region {
        super::state_mut(e).pixels.region_panels.remove(&id);
    }

    let dead_mag: Vec<usize> = super::state(e)
        .pixels
        .mag_boxes
        .iter()
        .filter_map(|(id, rec)| (!mag_box_alive(e, rec)).then_some(*id))
        .collect();
    for id in dead_mag {
        super::state_mut(e).pixels.mag_boxes.remove(&id);
    }

    let any_pixel = !super::state(e).pixels.info_vals.is_empty()
        || !super::state(e).pixels.region_panels.is_empty();
    ANY_PIXEL_TOOL_ACTIVE.store(any_pixel, Ordering::Relaxed);
}

fn handles_of(v: &Value) -> Result<Vec<Arc<GraphicsHandle>>> {
    match v {
        Value::Container(Array::Graphics(g)) => {
            if g.len() > MAX_IMAGES {
                return Err(format!("more than {MAX_IMAGES} graphics handles"));
            }
            (0..g.len()).map(|i| g.get_linear(i).cloned()).collect()
        }
        _ => Ok(Vec::new()),
    }
}

fn wrap_handle(e: &Engine, h: Arc<GraphicsHandle>) -> Result<Value> {
    Ok(Value::Container(
        GraphicsArray::from_shared(1, 1, vec![h], &e.cancel)?.into(),
    ))
}

fn get_prop(e: &mut Engine, h: &Value, prop: &str, out: &mut Execution) -> Result<Value> {
    e.call("get", vec![h.clone(), text(prop)], out)
}

fn set_prop(e: &mut Engine, h: &Value, prop: &str, val: Value, out: &mut Execution) -> Result<()> {
    let _ = e.call("set", vec![h.clone(), text(prop), val], out)?;
    Ok(())
}

fn type_of(e: &mut Engine, h: &Value, out: &mut Execution) -> Result<String> {
    let v = get_prop(e, h, "Type", out)?;
    Ok(basic::text(e, &v).unwrap_or_default().to_ascii_lowercase())
}

fn as_f64_vec(v: &Value) -> Option<Vec<f64>> {
    match v {
        Value::Matrix(m) => Some(m.data().to_vec()),
        Value::Container(Array::Typed(t)) => t.to_f64_vec().ok(),
        _ => None,
    }
}

fn as_scalar_f64(v: &Value) -> Option<f64> {
    let xs = as_f64_vec(v)?;
    if xs.len() == 1 && xs[0].is_finite() {
        Some(xs[0])
    } else {
        None
    }
}

fn is_internal_dispatch(args: &[Value], tag: &str) -> bool {
    args.len() >= 4 && matches!(&args[0], Value::Text(s) | Value::QuotedString(s) if s == tag)
}

fn next_id(e: &mut Engine) -> usize {
    super::state_mut(e).pixels.next_id += 1;
    super::state(e).pixels.next_id
}

fn is_valid_parent(e: &mut Engine, h: &Value, out: &mut Execution) -> Result<bool> {
    let Some(gh) = one_handle(h) else {
        return Ok(false);
    };
    match gh.kind() {
        GraphicsKind::Figure => {
            e.locate_graphics(gh)?;
            Ok(true)
        }
        GraphicsKind::UiComponent => {
            e.locate_graphics(gh)?;
            let t = type_of(e, h, out)?;
            Ok(matches!(
                t.as_str(),
                "figure" | "uipanel" | "uitab" | "uigridlayout"
            ))
        }
        _ => Ok(false),
    }
}

fn figure_of(e: &mut Engine, v: &Value, out: &mut Execution) -> Result<Value> {
    let mut cur = v.clone();
    for _ in 0..MAX_PARENT_DEPTH {
        if type_of(e, &cur, out)? == "figure" {
            return Ok(cur);
        }
        cur = get_prop(e, &cur, "Parent", out)?;
        if one_handle(&cur).is_none() {
            break;
        }
    }
    Err("the object has no figure ancestor".into())
}

fn current_figure(e: &mut Engine, out: &mut Execution) -> Result<Option<Value>> {
    let root = e.call("groot", Vec::new(), out)?;
    let cf = get_prop(e, &root, "CurrentFigure", out)?;
    handles_of(&cf)?
        .into_iter()
        .next()
        .map(|h| wrap_handle(e, h))
        .transpose()
}

fn collect_images(e: &mut Engine, h: &Value, who: &str, out: &mut Execution) -> Result<Vec<Value>> {
    let hs = handles_of(h)?;
    if hs.is_empty() {
        return Err(format!("{who}: expected a valid graphics handle"));
    }
    if hs.iter().all(|g| g.kind() == GraphicsKind::Image) {
        let mut out_imgs = Vec::with_capacity(hs.len());
        for g in hs {
            e.locate_graphics(&g)?;
            out_imgs.push(wrap_handle(e, g)?);
        }
        return Ok(out_imgs);
    }
    if hs.len() != 1 {
        return Err(format!(
            "{who}: expected image handles or a single figure, axes, or uipanel handle"
        ));
    }
    let found = e.call("imhandles", vec![h.clone()], out)?;
    let imgs = handles_of(&found)?;
    if imgs.is_empty() {
        return Err(format!("{who}: target contains no image objects"));
    }
    let mut out_imgs = Vec::with_capacity(imgs.len());
    for g in imgs {
        out_imgs.push(wrap_handle(e, g)?);
    }
    Ok(out_imgs)
}

fn create_panel_for_parent(
    e: &mut Engine,
    hparent: &Value,
    pos: [f64; 4],
    tag: &str,
    out: &mut Execution,
) -> Result<Value> {
    let pos_val = row_vec(&pos)?;
    let is_ui = one_handle(hparent).is_some_and(|h| h.kind() == GraphicsKind::UiComponent);
    if is_ui {
        e.call(
            "uipanel",
            vec![
                hparent.clone(),
                text("Position"),
                pos_val,
                text("Tag"),
                text(tag),
            ],
            out,
        )
    } else {
        e.call(
            "uipanel",
            vec![text("Position"), pos_val, text("Tag"), text(tag)],
            out,
        )
    }
}

fn make_cb_handle(tool_name: &str, tag: &str, id: usize, method: &str) -> Value {
    let function = Arc::new(AnonymousFunction {
        params: vec!["varargin".into()],
        body: Expr::Call(
            tool_name.into(),
            vec![
                Expr::String(tag.into()),
                Expr::Number(id as f64),
                Expr::String(method.into()),
                Expr::Name("varargin".into()),
            ],
        ),
        text: format!("@(varargin){tool_name}('{tag}',{id},'{method}',varargin)"),
    });
    Value::Container(Array::Handle(FunctionHandle::anonymous(
        function,
        Vec::new(),
    )))
}

fn make_struct(e: &Engine, entries: Vec<(&str, Value)>) -> Result<Value> {
    let mut fields = Vec::with_capacity(entries.len());
    let mut slots = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        fields.push(k.to_owned());
        slots.push(Arc::new(v.array(&e.cancel)?));
    }
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, fields, slots, &e.cancel,
    )?)))
}

fn unpack_varargin(v: &Value) -> Result<Vec<Value>> {
    match v {
        Value::Container(Array::Cell(cell)) => {
            let mut out = Vec::with_capacity(cell.len());
            for i in 0..cell.len() {
                let item = cell.get_linear(i)?;
                out.push(Value::from((**item).clone()));
            }
            Ok(out)
        }
        _ => Ok(vec![v.clone()]),
    }
}

// =========================================================================
// Pixel coordinate mapping & formatting
// =========================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum PixelImageType {
    Intensity,
    Truecolor,
    Binary,
    Indexed,
}

struct ImageSnapshot {
    img: Img,
    img_type: PixelImageType,
    xdata: [f64; 2],
    ydata: [f64; 2],
    colormap: Option<(usize, Vec<f64>)>, // (M, column-major M x 3)
}

fn read_image_snapshot(
    e: &mut Engine,
    himage: &Value,
    who: &str,
    out: &mut Execution,
) -> Result<ImageSnapshot> {
    let cdata = get_prop(e, himage, "CData", out)?;
    let img = basic::image(e, who, &cdata)?;
    let mapping = get_prop(e, himage, "CDataMapping", out)
        .ok()
        .and_then(|v| basic::text(e, &v))
        .is_some_and(|m| m.eq_ignore_ascii_case("direct"));

    let img_type = if img.c == 3 {
        PixelImageType::Truecolor
    } else if img.kind == Kind::Logical {
        PixelImageType::Binary
    } else if mapping {
        PixelImageType::Indexed
    } else {
        PixelImageType::Intensity
    };

    let xdata = get_prop(e, himage, "XData", out)
        .ok()
        .and_then(|v| as_f64_vec(&v))
        .filter(|v| v.len() >= 2 && v[0].is_finite() && v[v.len() - 1].is_finite())
        .map(|v| [v[0], v[v.len() - 1]])
        .unwrap_or([1.0, img.w.max(1) as f64]);
    let ydata = get_prop(e, himage, "YData", out)
        .ok()
        .and_then(|v| as_f64_vec(&v))
        .filter(|v| v.len() >= 2 && v[0].is_finite() && v[v.len() - 1].is_finite())
        .map(|v| [v[0], v[v.len() - 1]])
        .unwrap_or([1.0, img.h.max(1) as f64]);

    let colormap = if img_type == PixelImageType::Indexed {
        read_colormap(e, himage, out)
    } else {
        None
    };

    Ok(ImageSnapshot {
        img,
        img_type,
        xdata,
        ydata,
        colormap,
    })
}

fn read_colormap(e: &mut Engine, himage: &Value, out: &mut Execution) -> Option<(usize, Vec<f64>)> {
    let extract = |v: Value| -> Option<(usize, Vec<f64>)> {
        let dims = v.dims();
        if dims.len() == 2 && dims[0] > 0 && dims[1] == 3 {
            let data = as_f64_vec(&v)?;
            if data.len() == dims[0] * 3 {
                return Some((dims[0], data));
            }
        }
        None
    };
    if let Ok(ax) = get_prop(e, himage, "Parent", out)
        && let Ok(cm) = get_prop(e, &ax, "Colormap", out)
        && let Some(parsed) = extract(cm)
    {
        return Some(parsed);
    }
    if let Ok(fig) = figure_of(e, himage, out)
        && let Ok(cm) = get_prop(e, &fig, "Colormap", out)
        && let Some(parsed) = extract(cm)
    {
        return Some(parsed);
    }
    None
}

/// Map axes data coordinates `(x, y)` to 1-based `(col, row)`, or `None` if outside.
fn coords_to_pixel(snap: &ImageSnapshot, x: f64, y: f64) -> Option<(usize, usize)> {
    if !x.is_finite() || !y.is_finite() || snap.img.w == 0 || snap.img.h == 0 {
        return None;
    }
    let col_f = if snap.img.w == 1 {
        x - snap.xdata[0] + 1.0
    } else {
        let dx = (snap.xdata[1] - snap.xdata[0]) / (snap.img.w - 1) as f64;
        if dx == 0.0 {
            return None;
        }
        (x - snap.xdata[0]) / dx + 1.0
    };
    let row_f = if snap.img.h == 1 {
        y - snap.ydata[0] + 1.0
    } else {
        let dy = (snap.ydata[1] - snap.ydata[0]) / (snap.img.h - 1) as f64;
        if dy == 0.0 {
            return None;
        }
        (y - snap.ydata[0]) / dy + 1.0
    };
    if col_f < 0.5 || col_f > snap.img.w as f64 + 0.5 {
        return None;
    }
    if row_f < 0.5 || row_f > snap.img.h as f64 + 0.5 {
        return None;
    }
    let col = (col_f.round() as isize).clamp(1, snap.img.w as isize) as usize;
    let row = (row_f.round() as isize).clamp(1, snap.img.h as isize) as usize;
    Some((col, row))
}

fn is_float_kind(kind: Kind) -> bool {
    matches!(kind, Kind::Double | Kind::Typed(NumericClass::Single))
}

fn format_scalar(v: f64, kind: Kind) -> String {
    if is_float_kind(kind) {
        if v.is_nan() {
            "NaN".into()
        } else if v.is_infinite() {
            if v.is_sign_positive() {
                "Inf".into()
            } else {
                "-Inf".into()
            }
        } else {
            let v = if v == 0.0 { 0.0 } else { v };
            format!("{v:.2}")
        }
    } else {
        format!("{}", v.round() as i64)
    }
}

fn format_float2(v: f64) -> String {
    if v.is_nan() {
        "NaN".into()
    } else if v.is_infinite() {
        if v.is_sign_positive() {
            "Inf".into()
        } else {
            "-Inf".into()
        }
    } else {
        let v = if v == 0.0 { 0.0 } else { v };
        format!("{v:.2}")
    }
}

/// Format the pixel value at 1-based `(col, row)` per MathWorks doc conventions:
/// - Grayscale / binary: `v` (integer `%d` for integer/logical, `%.2f` for double/single)
/// - RGB truecolor: `[r g b]`
/// - Indexed: `<idx> [r g b]`
fn format_pixel_value(snap: &ImageSnapshot, col: usize, row: usize) -> String {
    let h = snap.img.h;
    let w = snap.img.w;
    let plane = h * w;
    let idx0 = (col - 1) * h + (row - 1);

    match snap.img_type {
        PixelImageType::Intensity | PixelImageType::Binary => {
            format_scalar(snap.img.data[idx0], snap.img.kind)
        }
        PixelImageType::Truecolor => {
            let r = format_scalar(snap.img.data[idx0], snap.img.kind);
            let g = format_scalar(snap.img.data[plane + idx0], snap.img.kind);
            let b = format_scalar(snap.img.data[2 * plane + idx0], snap.img.kind);
            format!("[{r} {g} {b}]")
        }
        PixelImageType::Indexed => {
            let raw = snap.img.data[idx0];
            let idx_str = if is_float_kind(snap.img.kind) {
                if raw.is_finite() && raw.fract() == 0.0 && raw.abs() < 1e12 {
                    format!("{}", raw as i64)
                } else {
                    format_float2(raw)
                }
            } else {
                format!("{}", raw.round() as i64)
            };
            let (r, g, b) = if let Some((m, ref cm)) = snap.colormap {
                let cm_row = if is_float_kind(snap.img.kind) {
                    if raw.is_nan() {
                        1
                    } else {
                        (raw.floor() as isize).clamp(1, m as isize) as usize
                    }
                } else {
                    (raw.round() as isize + 1).clamp(1, m as isize) as usize
                };
                let k = cm_row - 1;
                (cm[k], cm[m + k], cm[2 * m + k])
            } else {
                (0.0, 0.0, 0.0)
            };
            format!(
                "<{idx_str}> [{} {} {}]",
                format_float2(r),
                format_float2(g),
                format_float2(b)
            )
        }
    }
}

fn format_pixel_info_string(snap: &ImageSnapshot, x: f64, y: f64) -> Option<String> {
    let (col, row) = coords_to_pixel(snap, x, y)?;
    let val = format_pixel_value(snap, col, row);
    Some(format!("({col}, {row}) {val}"))
}

// =========================================================================
// impixelinfo & impixelinfoval
// =========================================================================

fn impixelinfo(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    const WHO: &str = "impixelinfo";
    let (hparent, images) = match args {
        [] => {
            let Some(fig) = current_figure(e, out)? else {
                return Err(format!("{WHO}: there is no current figure with an image"));
            };
            let imgs = collect_images(e, &fig, WHO, out)?;
            (fig, imgs)
        }
        [h] => {
            let imgs = collect_images(e, h, WHO, out)?;
            let parent = if is_valid_parent(e, h, out)? {
                h.clone()
            } else {
                figure_of(e, h, out).map_err(|m| format!("{WHO}: {m}"))?
            };
            (parent, imgs)
        }
        [p, im] => {
            if !is_valid_parent(e, p, out)? {
                return Err(format!("{WHO}: hparent must be a figure or panel handle"));
            }
            let imgs = collect_images(e, im, WHO, out)?;
            (p.clone(), imgs)
        }
        _ => return Err(format!("{WHO}: too many input arguments")),
    };

    let hpanel =
        create_panel_for_parent(e, &hparent, [1.0, 1.0, 304.0, 28.0], "PixelInfoPanel", out)?;
    let _label = e.call(
        "uicontrol",
        vec![
            hpanel.clone(),
            text("Style"),
            text("text"),
            text("String"),
            text("Pixel info:"),
            text("Tag"),
            text("PixelInfoLabel"),
            text("Units"),
            text("pixels"),
            text("Position"),
            row_vec(&[4.0, 4.0, 72.0, 20.0])?,
        ],
        out,
    )?;
    let _val = create_pixel_info_val(e, &hpanel, images, [80.0, 4.0, 220.0, 20.0], out)?;
    Ok(hpanel)
}

fn impixelinfoval(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    const WHO: &str = "impixelinfoval";
    let [hparent, himage] = args else {
        return Err(format!(
            "{WHO}: expected two input arguments (hparent, himage)"
        ));
    };
    if !is_valid_parent(e, hparent, out)? {
        return Err(format!("{WHO}: hparent must be a figure or panel handle"));
    }
    let images = collect_images(e, himage, WHO, out)?;
    create_pixel_info_val(e, hparent, images, [4.0, 4.0, 220.0, 20.0], out)
}

fn create_pixel_info_val(
    e: &mut Engine,
    hparent: &Value,
    images: Vec<Value>,
    pos: [f64; 4],
    out: &mut Execution,
) -> Result<Value> {
    prune_pixels_state(e);
    if super::state(e).pixels.info_vals.len() >= MAX_TOOLS {
        return Err(format!(
            "impixelinfoval: limit of {MAX_TOOLS} pixel info tools exceeded"
        ));
    }
    let ctrl = e.call(
        "uicontrol",
        vec![
            hparent.clone(),
            text("Style"),
            text("text"),
            text("String"),
            text(PLACEHOLDER_TEXT),
            text("Tag"),
            text("PixelInfoValue"),
            text("Units"),
            text("pixels"),
            text("Position"),
            row_vec(&pos)?,
        ],
        out,
    )?;
    let id = next_id(e);
    super::state_mut(e).pixels.info_vals.insert(
        id,
        PixelInfoRecord {
            ctrl_handle: ctrl.clone(),
            images,
        },
    );
    ANY_PIXEL_TOOL_ACTIVE.store(true, Ordering::Relaxed);
    Ok(ctrl)
}

// =========================================================================
// impixelregion & impixelregionpanel
// =========================================================================

fn impixelregion(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    const WHO: &str = "impixelregion";
    let himage = match args {
        [] => {
            let Some(fig) = current_figure(e, out)? else {
                return Err(format!("{WHO}: there is no current figure with an image"));
            };
            let imgs = collect_images(e, &fig, WHO, out)?;
            imgs.into_iter().last().unwrap()
        }
        [h] => {
            let imgs = collect_images(e, h, WHO, out)?;
            imgs.into_iter().last().unwrap()
        }
        _ => return Err(format!("{WHO}: too many input arguments")),
    };

    let hfig = e.call(
        "figure",
        vec![
            text("Name"),
            text("Pixel Region"),
            text("NumberTitle"),
            text("off"),
            text("Position"),
            row_vec(&[120.0, 120.0, 320.0, 240.0])?,
        ],
        out,
    )?;
    let hpanel = impixelregionpanel(e, &[hfig.clone(), himage], out)?;
    let _ = e.call(
        "setappdata",
        vec![hfig.clone(), text("PixelRegionPanel"), hpanel],
        out,
    )?;
    Ok(hfig)
}

fn region_window(
    h: usize,
    w: usize,
    center_col: usize,
    center_row: usize,
    side: usize,
) -> (usize, usize, usize, usize) {
    let rows = h.min(side).max(1);
    let cols = w.min(side).max(1);
    let half_r = rows / 2;
    let half_c = cols / 2;
    let r0 = center_row
        .saturating_sub(half_r)
        .clamp(1, h.saturating_sub(rows) + 1);
    let c0 = center_col
        .saturating_sub(half_c)
        .clamp(1, w.saturating_sub(cols) + 1);
    (r0, r0 + rows - 1, c0, c0 + cols - 1)
}

fn impixelregionpanel(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    const WHO: &str = "impixelregionpanel";
    let [hparent, himage_arg] = args else {
        return Err(format!(
            "{WHO}: expected two input arguments (hparent, himage)"
        ));
    };
    prune_pixels_state(e);
    if super::state(e).pixels.region_panels.len() >= MAX_TOOLS {
        return Err(format!(
            "{WHO}: limit of {MAX_TOOLS} pixel region panels exceeded"
        ));
    }
    if !is_valid_parent(e, hparent, out)? {
        return Err(format!("{WHO}: hparent must be a figure or panel handle"));
    }
    let imgs = collect_images(e, himage_arg, WHO, out)?;
    let himage = imgs.into_iter().last().unwrap();

    let snap = read_image_snapshot(e, &himage, WHO, out)?;
    if snap.img.h == 0 || snap.img.w == 0 {
        return Err(format!("{WHO}: target image has empty CData"));
    }

    let center_col = snap.img.w.div_ceil(2);
    let center_row = snap.img.h.div_ceil(2);
    let (r0, r1, c0, c1) = region_window(
        snap.img.h,
        snap.img.w,
        center_col,
        center_row,
        DEFAULT_REGION_SIDE,
    );
    let nrows = r1 - r0 + 1;
    let ncols = c1 - c0 + 1;

    let cell_w = 88.0;
    let cell_h = 28.0;
    let pad = 8.0;
    let panel_w = pad * 2.0 + ncols as f64 * cell_w;
    let panel_h = pad * 2.0 + nrows as f64 * cell_h;

    let hpanel = create_panel_for_parent(
        e,
        hparent,
        [1.0, 1.0, panel_w, panel_h],
        "PixelRegionPanel",
        out,
    )?;

    let mut cells = Vec::with_capacity(nrows * ncols);
    for r in 0..nrows {
        for c in 0..ncols {
            let row = r0 + r;
            let col = c0 + c;
            let val_str = format_pixel_value(&snap, col, row);
            let x = pad + c as f64 * cell_w;
            // Row 0 (top of image) sits at the top of the panel.
            let y = pad + (nrows - 1 - r) as f64 * cell_h;
            let ctrl = e.call(
                "uicontrol",
                vec![
                    hpanel.clone(),
                    text("Style"),
                    text("text"),
                    text("String"),
                    text(&val_str),
                    text("Tag"),
                    text(&format!("PixelRegion_{row}_{col}")),
                    text("UserData"),
                    row_vec(&[row as f64, col as f64])?,
                    text("Units"),
                    text("pixels"),
                    text("Position"),
                    row_vec(&[x, y, cell_w - 4.0, cell_h - 4.0])?,
                ],
                out,
            )?;
            cells.push(ctrl);
        }
    }

    let id = next_id(e);
    super::state_mut(e).pixels.region_panels.insert(
        id,
        PixelRegionRecord {
            panel_handle: hpanel.clone(),
            image_handle: himage,
            cells,
            rows: nrows,
            cols: ncols,
            center: [center_col, center_row],
        },
    );
    ANY_PIXEL_TOOL_ACTIVE.store(true, Ordering::Relaxed);

    let api = make_struct(
        e,
        vec![
            (
                "getVisibleImageRect",
                make_cb_handle("impixelregionpanel", "__api__", id, "getVisibleImageRect"),
            ),
            (
                "setCenter",
                make_cb_handle("impixelregionpanel", "__api__", id, "setCenter"),
            ),
        ],
    )?;
    let _ = e.call("setappdata", vec![hpanel.clone(), text("api"), api], out)?;
    Ok(hpanel)
}

fn update_region_panel_center(
    e: &mut Engine,
    id: usize,
    center_col: usize,
    center_row: usize,
    out: &mut Execution,
) -> Result<()> {
    let (himage, cells, nrows, ncols) = {
        let Some(rec) = super::state(e).pixels.region_panels.get(&id) else {
            return Ok(());
        };
        (
            rec.image_handle.clone(),
            rec.cells.clone(),
            rec.rows,
            rec.cols,
        )
    };
    let snap = read_image_snapshot(e, &himage, "impixelregionpanel", out)?;
    if snap.img.h == 0 || snap.img.w == 0 {
        return Ok(());
    }
    let (r0, _r1, c0, _c1) = region_window(
        snap.img.h,
        snap.img.w,
        center_col,
        center_row,
        nrows.max(ncols),
    );
    for r in 0..nrows {
        for c in 0..ncols {
            let idx = r * ncols + c;
            let Some(ctrl) = cells.get(idx) else {
                continue;
            };
            let row = (r0 + r).min(snap.img.h);
            let col = (c0 + c).min(snap.img.w);
            let val_str = format_pixel_value(&snap, col, row);
            let _ = set_prop(e, ctrl, "String", text(&val_str), out);
            let _ = set_prop(
                e,
                ctrl,
                "Tag",
                text(&format!("PixelRegion_{row}_{col}")),
                out,
            );
            let _ = set_prop(
                e,
                ctrl,
                "UserData",
                row_vec(&[row as f64, col as f64])?,
                out,
            );
        }
    }
    if let Some(rec) = super::state_mut(e).pixels.region_panels.get_mut(&id) {
        rec.center = [center_col, center_row];
    }
    Ok(())
}

fn region_api_dispatch(
    e: &mut Engine,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let id = as_scalar_f64(&args[1]).ok_or("impixelregionpanel: invalid panel id")? as usize;
    let method = basic::text(e, &args[2]).ok_or("impixelregionpanel: invalid api method")?;
    let call_args = unpack_varargin(&args[3])?;
    prune_pixels_state(e);
    if !super::state(e).pixels.region_panels.contains_key(&id) {
        return Err("impixelregionpanel: panel is no longer valid".into());
    }
    let result = match method.as_str() {
        "getVisibleImageRect" => {
            let (himage, center, nrows, ncols) = {
                let rec = &super::state(e).pixels.region_panels[&id];
                (rec.image_handle.clone(), rec.center, rec.rows, rec.cols)
            };
            let snap = read_image_snapshot(e, &himage, "impixelregionpanel", out)?;
            let (r0, _r1, c0, _c1) = region_window(
                snap.img.h,
                snap.img.w,
                center[0],
                center[1],
                nrows.max(ncols),
            );
            Some(row_vec(&[
                c0 as f64 - 0.5,
                r0 as f64 - 0.5,
                ncols as f64,
                nrows as f64,
            ])?)
        }
        "setCenter" => {
            if call_args.len() != 2 {
                return Err("setCenter: expected (x, y)".into());
            }
            let x = as_scalar_f64(&call_args[0]).ok_or("setCenter: x must be a finite scalar")?;
            let y = as_scalar_f64(&call_args[1]).ok_or("setCenter: y must be a finite scalar")?;
            let himage = super::state(e).pixels.region_panels[&id]
                .image_handle
                .clone();
            let snap = read_image_snapshot(e, &himage, "impixelregionpanel", out)?;
            if let Some((col, row)) = coords_to_pixel(&snap, x, y) {
                update_region_panel_center(e, id, col, row, out)?;
            }
            None
        }
        _ => return Err(format!("impixelregionpanel: unknown api method '{method}'")),
    };
    match result {
        Some(v) => Ok(if count == 0 { Vec::new() } else { vec![v] }),
        None => Ok(if count == 0 {
            Vec::new()
        } else {
            vec![Value::Void]
        }),
    }
}

// =========================================================================
// immagbox
// =========================================================================

fn format_pct(mag: f64) -> String {
    let pct = mag * 100.0;
    if !pct.is_finite() {
        return "100%".into();
    }
    let rounded = pct.round();
    if (pct - rounded).abs() < 1e-6 && rounded.abs() < 1e12 {
        format!("{}%", rounded as i64)
    } else {
        let s = format!("{pct:.2}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        format!("{trimmed}%")
    }
}

fn parse_pct(s: &str) -> Option<f64> {
    let t = s.trim().trim_end_matches('%').trim();
    let v: f64 = t.parse().ok()?;
    (v.is_finite() && v > 0.0).then_some(v / 100.0)
}

fn call_api_method(
    e: &mut Engine,
    api: &Value,
    field: &str,
    args: Vec<Value>,
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let Value::Container(Array::Struct(st)) = api else {
        return Err("immagbox: scroll panel API must be a struct".into());
    };
    let Some(fi) = st.field_index(field) else {
        return Err(format!("immagbox: scroll panel API is missing '{field}'"));
    };
    let slot = st.get(fi, 0)?;
    let Value::Container(Array::Handle(fh)) = Value::from((**slot).clone()) else {
        return Err(format!(
            "immagbox: API field '{field}' is not a function handle"
        ));
    };
    e.call_handle(&fh, args, count, None, out)
}

fn read_mag_from_source(e: &mut Engine, source: &MagSource, out: &mut Execution) -> Result<f64> {
    match source {
        MagSource::ScrollPanel(sp) => {
            let api = e.call("iptgetapi", vec![sp.clone()], out)?;
            let res = call_api_method(e, &api, "getMagnification", Vec::new(), 1, out)?;
            let v = res.into_iter().next().unwrap_or(Value::Void);
            as_scalar_f64(&v)
                .filter(|&x| x > 0.0)
                .ok_or_else(|| "immagbox: getMagnification did not return a positive scalar".into())
        }
        MagSource::ImageAxes {
            image_handle,
            axes_handle,
            parent_handle,
        } => {
            let snap = read_image_snapshot(e, image_handle, "immagbox", out)?;
            let xlim = get_prop(e, axes_handle, "XLim", out)
                .ok()
                .and_then(|v| as_f64_vec(&v))
                .filter(|v| v.len() == 2 && (v[1] - v[0]).abs() > 0.0)
                .unwrap_or_else(|| vec![0.5, snap.img.w.max(1) as f64 + 0.5]);
            let vp_w = get_prop(e, parent_handle, "Position", out)
                .ok()
                .and_then(|v| as_f64_vec(&v))
                .filter(|v| v.len() == 4 && v[2].is_finite() && v[2] > 0.0)
                .map_or(560.0, |v| v[2]);
            Ok((vp_w / (xlim[1] - xlim[0]).abs()).max(1e-6))
        }
    }
}

fn write_mag_to_source(
    e: &mut Engine,
    source: &MagSource,
    mag: f64,
    out: &mut Execution,
) -> Result<()> {
    match source {
        MagSource::ScrollPanel(sp) => {
            let api = e.call("iptgetapi", vec![sp.clone()], out)?;
            let _ = call_api_method(e, &api, "setMagnification", vec![scalar(mag)?], 0, out)?;
            Ok(())
        }
        MagSource::ImageAxes {
            image_handle,
            axes_handle,
            parent_handle,
        } => {
            let snap = read_image_snapshot(e, image_handle, "immagbox", out)?;
            let vp = get_prop(e, parent_handle, "Position", out)
                .ok()
                .and_then(|v| as_f64_vec(&v))
                .filter(|v| {
                    v.len() == 4 && v[2].is_finite() && v[3].is_finite() && v[2] > 0.0 && v[3] > 0.0
                })
                .map_or([560.0, 420.0], |v| [v[2], v[3]]);
            let xlim = get_prop(e, axes_handle, "XLim", out)
                .ok()
                .and_then(|v| as_f64_vec(&v))
                .filter(|v| v.len() == 2)
                .unwrap_or_else(|| vec![0.5, snap.img.w.max(1) as f64 + 0.5]);
            let ylim = get_prop(e, axes_handle, "YLim", out)
                .ok()
                .and_then(|v| as_f64_vec(&v))
                .filter(|v| v.len() == 2)
                .unwrap_or_else(|| vec![0.5, snap.img.h.max(1) as f64 + 0.5]);
            let cx = 0.5 * (xlim[0] + xlim[1]);
            let cy = 0.5 * (ylim[0] + ylim[1]);
            let vis_w = vp[0] / mag;
            let vis_h = vp[1] / mag;
            set_prop(
                e,
                axes_handle,
                "XLim",
                row_vec(&[cx - 0.5 * vis_w, cx + 0.5 * vis_w])?,
                out,
            )?;
            set_prop(
                e,
                axes_handle,
                "YLim",
                row_vec(&[cy - 0.5 * vis_h, cy + 0.5 * vis_h])?,
                out,
            )?;
            Ok(())
        }
    }
}

fn immagbox(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    const WHO: &str = "immagbox";
    let [hparent, htarget] = args else {
        return Err(format!(
            "{WHO}: expected two input arguments (hparent, hScrollpanel)"
        ));
    };
    prune_pixels_state(e);
    if super::state(e).pixels.mag_boxes.len() >= MAX_TOOLS {
        return Err(format!(
            "{WHO}: limit of {MAX_TOOLS} magnification boxes exceeded"
        ));
    }
    if !is_valid_parent(e, hparent, out)? {
        return Err(format!("{WHO}: hparent must be a figure or panel handle"));
    }
    let Some(gh) = one_handle(htarget) else {
        return Err(format!(
            "{WHO}: second input must be an imscrollpanel or image handle"
        ));
    };
    e.locate_graphics(gh)?;

    let api_val = e.call("iptgetapi", vec![htarget.clone()], out).ok();
    let has_scroll_api = matches!(&api_val, Some(Value::Container(Array::Struct(st))) if st.field_index("getMagnification").is_some() && st.field_index("setMagnification").is_some());

    let source = if has_scroll_api {
        MagSource::ScrollPanel(htarget.clone())
    } else if gh.kind() == GraphicsKind::Image {
        let haxes = get_prop(e, htarget, "Parent", out)?;
        MagSource::ImageAxes {
            image_handle: htarget.clone(),
            axes_handle: haxes,
            parent_handle: hparent.clone(),
        }
    } else {
        return Err(format!(
            "{WHO}: hScrollpanel must be an imscrollpanel handle with a magnification API"
        ));
    };

    let mag = read_mag_from_source(e, &source, out)?;
    let id = next_id(e);
    let edit_cb = make_cb_handle("immagbox", "__cb__", id, "edit");
    let ctrl = e.call(
        "uicontrol",
        vec![
            hparent.clone(),
            text("Style"),
            text("edit"),
            text("String"),
            text(&format_pct(mag)),
            text("Tag"),
            text("MagBox"),
            text("Units"),
            text("pixels"),
            text("Position"),
            row_vec(&[8.0, 8.0, 72.0, 24.0])?,
            text("Callback"),
            edit_cb,
        ],
        out,
    )?;

    super::state_mut(e).pixels.mag_boxes.insert(
        id,
        MagBoxRecord {
            edit_handle: ctrl.clone(),
            source: source.clone(),
        },
    );

    if let MagSource::ScrollPanel(_) = source
        && let Some(api) = api_val
        && let Value::Container(Array::Struct(st)) = &api
        && st.field_index("addNewMagnificationCallback").is_some()
    {
        let sync_cb = make_cb_handle("immagbox", "__cb__", id, "sync");
        let _ = call_api_method(
            e,
            &api,
            "addNewMagnificationCallback",
            vec![sync_cb],
            0,
            out,
        );
    }

    Ok(ctrl)
}

fn magbox_cb_dispatch(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<()> {
    let id = as_scalar_f64(&args[1]).ok_or("immagbox: invalid magbox id")? as usize;
    let action = basic::text(e, &args[2]).ok_or("immagbox: invalid callback action")?;
    let call_args = unpack_varargin(&args[3])?;
    if super::state(e).pixels.cb_depth >= MAX_CB_DEPTH {
        return Ok(());
    }
    prune_pixels_state(e);
    let Some(rec) = super::state(e).pixels.mag_boxes.get(&id).cloned() else {
        return Ok(());
    };
    super::state_mut(e).pixels.cb_depth += 1;
    let res = match action.as_str() {
        "edit" => {
            let s = get_prop(e, &rec.edit_handle, "String", out)
                .ok()
                .and_then(|v| basic::text(e, &v))
                .unwrap_or_default();
            if let Some(new_mag) = parse_pct(&s) {
                write_mag_to_source(e, &rec.source, new_mag, out)?;
                let actual = read_mag_from_source(e, &rec.source, out).unwrap_or(new_mag);
                let _ = set_prop(
                    e,
                    &rec.edit_handle,
                    "String",
                    text(&format_pct(actual)),
                    out,
                );
            } else {
                let current = read_mag_from_source(e, &rec.source, out).unwrap_or(1.0);
                let _ = set_prop(
                    e,
                    &rec.edit_handle,
                    "String",
                    text(&format_pct(current)),
                    out,
                );
            }
            Ok(())
        }
        "sync" => {
            let new_mag = call_args
                .first()
                .and_then(as_scalar_f64)
                .filter(|&x| x > 0.0)
                .or_else(|| read_mag_from_source(e, &rec.source, out).ok());
            if let Some(m) = new_mag {
                let _ = set_prop(e, &rec.edit_handle, "String", text(&format_pct(m)), out);
            }
            Ok(())
        }
        _ => Ok(()),
    };
    super::state_mut(e).pixels.cb_depth -= 1;
    res
}

// =========================================================================
// Headless & desktop pointer-motion update entry points
// =========================================================================

fn hover_dispatch(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<usize> {
    if args.len() != 4 {
        return Err("impixelinfo: internal hover expects ('__hover__', target, x, y)".into());
    }
    let x = as_f64_vec(&args[2])
        .and_then(|v| (v.len() == 1).then_some(v[0]))
        .unwrap_or(f64::NAN);
    let y = as_f64_vec(&args[3])
        .and_then(|v| (v.len() == 1).then_some(v[0]))
        .unwrap_or(f64::NAN);
    update_pixel_tools_at(e, &args[1], x, y, out)
}

fn image_matches_target(e: &mut Engine, img: &Value, target: &Value, out: &mut Execution) -> bool {
    let Some(img_h) = one_handle(img) else {
        return false;
    };
    let Some(tgt_h) = one_handle(target) else {
        return false;
    };
    if img_h.same_object(tgt_h) {
        return true;
    }
    if tgt_h.kind() == GraphicsKind::Axes
        && let Ok(ax) = get_prop(e, img, "Parent", out)
        && let Some(ax_h) = one_handle(&ax)
    {
        return ax_h.same_object(tgt_h);
    }
    if tgt_h.kind() == GraphicsKind::Figure
        && let Ok(fig) = figure_of(e, img, out)
        && let Some(fig_h) = one_handle(&fig)
    {
        return fig_h.same_object(tgt_h);
    }
    false
}

/// Update all `impixelinfo` / `impixelinfoval` and `impixelregion` /
/// `impixelregionpanel` tools watching `target` (an image, axes, or figure
/// handle) for a pointer at data coordinates `(x, y)`.
/// Pass `NaN` (or out-of-bounds coordinates) when the pointer is outside the image.
pub fn update_pixel_tools_at(
    e: &mut Engine,
    target: &Value,
    x: f64,
    y: f64,
    out: &mut Execution,
) -> Result<usize> {
    prune_pixels_state(e);
    let mut updated = 0usize;

    let info_ids: Vec<usize> = super::state(e).pixels.info_vals.keys().copied().collect();
    for id in info_ids {
        let Some(rec) = super::state(e).pixels.info_vals.get(&id).cloned() else {
            continue;
        };
        let matching: Vec<Value> = rec
            .images
            .iter()
            .filter(|im| image_matches_target(e, im, target, out))
            .cloned()
            .collect();
        if matching.is_empty() {
            continue;
        }
        let mut formatted: Option<String> = None;
        for im in matching.iter().rev() {
            if let Ok(snap) = read_image_snapshot(e, im, "impixelinfoval", out)
                && let Some(s) = format_pixel_info_string(&snap, x, y)
            {
                formatted = Some(s);
                break;
            }
        }
        let new_text = formatted.as_deref().unwrap_or(PLACEHOLDER_TEXT);
        if set_prop(e, &rec.ctrl_handle, "String", text(new_text), out).is_ok() {
            updated += 1;
        }
    }

    let region_ids: Vec<usize> = super::state(e)
        .pixels
        .region_panels
        .keys()
        .copied()
        .collect();
    for id in region_ids {
        let Some(rec) = super::state(e).pixels.region_panels.get(&id).cloned() else {
            continue;
        };
        if !image_matches_target(e, &rec.image_handle, target, out) {
            continue;
        }
        if let Ok(snap) = read_image_snapshot(e, &rec.image_handle, "impixelregionpanel", out)
            && let Some((col, row)) = coords_to_pixel(&snap, x, y)
        {
            update_region_panel_center(e, id, col, row, out)?;
            updated += 1;
        }
    }

    Ok(updated)
}

/// Update all pixel tools whose target image belongs to `axes` (used by the
/// desktop figure pointer-motion hook).
pub fn update_pixel_tools_for_axes(
    e: &mut Engine,
    axes: &ObjectIdentity,
    x: f64,
    y: f64,
    out: &mut Execution,
) -> Result<usize> {
    prune_pixels_state(e);
    if super::state(e).pixels.info_vals.is_empty()
        && super::state(e).pixels.region_panels.is_empty()
    {
        return Ok(0);
    }
    let mut matched_images: Vec<Value> = Vec::new();
    let mut check_img = |e: &mut Engine, im: &Value| {
        if let Ok(ax) = get_prop(e, im, "Parent", out)
            && let Some(ax_h) = one_handle(&ax)
            && ax_h.object.same_object(axes)
        {
            matched_images.push(im.clone());
        }
    };
    let info_imgs: Vec<Value> = super::state(e)
        .pixels
        .info_vals
        .values()
        .flat_map(|r| r.images.iter().cloned())
        .collect();
    for im in &info_imgs {
        check_img(e, im);
    }
    let region_imgs: Vec<Value> = super::state(e)
        .pixels
        .region_panels
        .values()
        .map(|r| r.image_handle.clone())
        .collect();
    for im in &region_imgs {
        check_img(e, im);
    }
    let mut updated = 0usize;
    for im in matched_images {
        updated += update_pixel_tools_at(e, &im, x, y, out)?;
    }
    Ok(updated)
}
