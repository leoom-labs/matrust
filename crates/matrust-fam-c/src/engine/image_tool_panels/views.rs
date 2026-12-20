//! Scroll panel, overview, contrast adjustment, and colormap selection tools:
//! `imscrollpanel`, `imoverview`, `imoverviewpanel`, `imcontrast`,
//! `imcolormaptool`, and `iptgetapi`.
//!
//! Behaviour follows the public MathWorks Image Processing Toolbox reference
//! pages (documentation text only). Built on existing graphics primitives
//! (`figure`, `axes`, `uipanel`, `uicontrol`, `drawrectangle`, `colormap`,
//! `setappdata`/`getappdata`) so all tools work headless and through the
//! desktop UI without a new renderer.
use super::super::image_basic::{self as basic, Img, Kind};
use super::super::{Engine, Execution, Value};
use crate::syntax::{AnonymousFunction, Expr};
use crate::{
    Array, CellArray, CharacterRow, FunctionHandle, GraphicsArray, GraphicsHandle, GraphicsKind,
    Matrix, NumericClass, Result, StructArray,
};
use std::collections::HashMap;
use std::sync::Arc;

const MAX_PANELS: usize = 256;
const MAX_CALLBACKS: usize = 64;
const MAX_OVERVIEWS: usize = 256;
const MAX_TOOLS: usize = 256;
const MAX_CB_DEPTH: usize = 16;
const MAX_PARENT_DEPTH: usize = 32;
const DEFAULT_VP_W: f64 = 560.0;
const DEFAULT_VP_H: f64 = 420.0;
const HIST_BINS: usize = 256;

#[derive(Clone, Default)]
pub(super) struct ViewsState {
    next_id: usize,
    cb_depth: usize,
    scroll_panels: HashMap<usize, ScrollPanelRecord>,
    overviews: HashMap<usize, OverviewRecord>,
    contrast_tools: HashMap<usize, ContrastToolRecord>,
    colormap_tools: HashMap<usize, ColormapToolRecord>,
}

#[derive(Clone)]
struct ScrollPanelRecord {
    panel_handle: Value,
    image_handle: Value,
    axes_handle: Value,
    viewport: [f64; 2],
    mag: f64,
    xlim: [f64; 2],
    ylim: [f64; 2],
    next_cb_id: usize,
    mag_callbacks: Vec<(usize, FunctionHandle)>,
    loc_callbacks: Vec<(usize, FunctionHandle)>,
}

#[derive(Clone)]
struct OverviewRecord {
    panel_handle: Value,
    target_image: Value,
    target_axes: Value,
    scroll_panel_id: Option<usize>,
    rect_handle: Value,
}

#[derive(Clone)]
struct ContrastToolRecord {
    tool_fig: Value,
    hist_axes: Value,
    lo_line: Value,
    hi_line: Value,
    target_image: Value,
    target_axes: Value,
    min_edit: Value,
    max_edit: Value,
    width_edit: Value,
    center_edit: Value,
    outlier_edit: Value,
}

#[derive(Clone)]
struct ColormapToolRecord {
    tool_fig: Value,
    target_fig: Value,
    listbox: Value,
    eval_edit: Value,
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
        "iptgetapi" => iptgetapi(e, args, out),
        "imscrollpanel" => {
            if is_internal_dispatch(args, "__api__") {
                return scroll_api_dispatch(e, args, count, out);
            }
            let panel = imscrollpanel(e, args, out)?;
            Ok(if count == 0 { Vec::new() } else { vec![panel] })
        }
        "imoverview" => {
            if is_internal_dispatch(args, "__api__") {
                return overview_api_dispatch(e, args, count, out);
            }
            let fig = imoverview(e, args, out)?;
            Ok(if count == 0 { Vec::new() } else { vec![fig] })
        }
        "imoverviewpanel" => {
            if is_internal_dispatch(args, "__api__") {
                return overview_api_dispatch(e, args, count, out);
            }
            if is_internal_dispatch(args, "__cb__") {
                overview_cb_dispatch(e, args, out)?;
                return Ok(Vec::new());
            }
            let panel = imoverviewpanel(e, args, out)?;
            Ok(if count == 0 { Vec::new() } else { vec![panel] })
        }
        "imcontrast" => {
            if is_internal_dispatch(args, "__cb__") {
                contrast_cb_dispatch(e, args, out)?;
                return Ok(Vec::new());
            }
            let fig = imcontrast(e, args, out)?;
            Ok(if count == 0 { Vec::new() } else { vec![fig] })
        }
        "imcolormaptool" => {
            if is_internal_dispatch(args, "__cb__") {
                colormap_cb_dispatch(e, args, out)?;
                return Ok(Vec::new());
            }
            let fig = imcolormaptool(e, args, out)?;
            Ok(if count == 0 { Vec::new() } else { vec![fig] })
        }
        _ => Err(format!("{name}: unknown image tool panel builtin")),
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

fn scroll_panel_alive(e: &Engine, rec: &ScrollPanelRecord) -> bool {
    is_handle_alive(e, &rec.panel_handle)
        && is_handle_alive(e, &rec.image_handle)
        && is_handle_alive(e, &rec.axes_handle)
}

fn overview_alive(e: &Engine, rec: &OverviewRecord) -> bool {
    is_handle_alive(e, &rec.panel_handle)
        && is_handle_alive(e, &rec.rect_handle)
        && is_handle_alive(e, &rec.target_image)
        && is_handle_alive(e, &rec.target_axes)
}

fn contrast_alive(e: &Engine, rec: &ContrastToolRecord) -> bool {
    is_handle_alive(e, &rec.tool_fig)
        && is_handle_alive(e, &rec.target_image)
        && is_handle_alive(e, &rec.target_axes)
}

fn colormap_alive(e: &Engine, rec: &ColormapToolRecord) -> bool {
    is_handle_alive(e, &rec.tool_fig) && is_handle_alive(e, &rec.target_fig)
}

fn prune_views_state(e: &mut Engine) {
    let dead_sp: Vec<usize> = super::state(e)
        .views
        .scroll_panels
        .iter()
        .filter_map(|(id, rec)| (!scroll_panel_alive(e, rec)).then_some(*id))
        .collect();
    for id in dead_sp {
        super::state_mut(e).views.scroll_panels.remove(&id);
    }

    let dead_ov: Vec<usize> = super::state(e)
        .views
        .overviews
        .iter()
        .filter_map(|(id, rec)| (!overview_alive(e, rec)).then_some(*id))
        .collect();
    for id in dead_ov {
        super::state_mut(e).views.overviews.remove(&id);
    }

    let dead_ct: Vec<usize> = super::state(e)
        .views
        .contrast_tools
        .iter()
        .filter_map(|(id, rec)| (!contrast_alive(e, rec)).then_some(*id))
        .collect();
    for id in dead_ct {
        super::state_mut(e).views.contrast_tools.remove(&id);
    }

    let dead_cm: Vec<usize> = super::state(e)
        .views
        .colormap_tools
        .iter()
        .filter_map(|(id, rec)| (!colormap_alive(e, rec)).then_some(*id))
        .collect();
    for id in dead_cm {
        super::state_mut(e).views.colormap_tools.remove(&id);
    }
}

fn handles_of(v: &Value) -> Result<Vec<Arc<GraphicsHandle>>> {
    match v {
        Value::Container(Array::Graphics(g)) => {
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

fn validate_image_handle(e: &Engine, h: &Value, who: &str) -> Result<GraphicsHandle> {
    let Some(gh) = one_handle(h) else {
        return Err(format!("{who}: expected a valid image handle"));
    };
    if gh.kind() != GraphicsKind::Image {
        return Err(format!("{who}: expected an image handle"));
    }
    e.locate_graphics(gh)?;
    Ok(gh.clone())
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

fn unpack_varargin(_e: &Engine, v: &Value) -> Result<Vec<Value>> {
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

fn make_api_handle(tool_name: &str, tag: &str, id: usize, method: &str) -> Value {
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

fn next_tool_id(e: &mut Engine) -> usize {
    super::state_mut(e).views.next_id += 1;
    super::state(e).views.next_id
}

/// Image spatial extent `[x_min, x_max, y_min, y_max]` in axes data coordinates.
fn image_bounds(e: &mut Engine, himage: &Value, out: &mut Execution) -> Result<[f64; 4]> {
    let cdata = get_prop(e, himage, "CData", out)?;
    let img = basic::image(e, "imscrollpanel", &cdata)?;
    let xdata = get_prop(e, himage, "XData", out)
        .ok()
        .and_then(|v| as_f64_vec(&v))
        .filter(|v| v.len() >= 2 && v[0].is_finite() && v[1].is_finite())
        .unwrap_or_else(|| vec![1.0, img.w.max(1) as f64]);
    let ydata = get_prop(e, himage, "YData", out)
        .ok()
        .and_then(|v| as_f64_vec(&v))
        .filter(|v| v.len() >= 2 && v[0].is_finite() && v[1].is_finite())
        .unwrap_or_else(|| vec![1.0, img.h.max(1) as f64]);
    let (x0, x1) = if xdata[0] <= xdata[1] {
        (xdata[0] - 0.5, xdata[1] + 0.5)
    } else {
        (xdata[1] - 0.5, xdata[0] + 0.5)
    };
    let (y0, y1) = if ydata[0] <= ydata[1] {
        (ydata[0] - 0.5, ydata[1] + 0.5)
    } else {
        (ydata[1] - 0.5, ydata[0] + 0.5)
    };
    Ok([x0, x1, y0, y1])
}

/// Extract viewport `[width, height]` in pixels from a figure or UI container.
fn read_viewport_size(e: &mut Engine, h: &Value, out: &mut Execution) -> [f64; 2] {
    if let Ok(pos_val) = get_prop(e, h, "Position", out)
        && let Some(pos) = as_f64_vec(&pos_val)
        && pos.len() == 4
        && pos[2].is_finite()
        && pos[3].is_finite()
        && pos[2] > 0.0
        && pos[3] > 0.0
    {
        return [pos[2], pos[3]];
    }
    [DEFAULT_VP_W, DEFAULT_VP_H]
}

/// Create a uipanel inside `hparent` when `hparent` is a UI container, or a
/// standalone uipanel sized to `vp` when `hparent` is a classic figure (classic
/// figures in `ui_components` do not accept `uipanel` children directly).
fn create_panel_for_parent(
    e: &mut Engine,
    hparent: &Value,
    vp: [f64; 2],
    out: &mut Execution,
) -> Result<Value> {
    let pos = row_vec(&[1.0, 1.0, vp[0], vp[1]])?;
    let is_ui = one_handle(hparent).is_some_and(|h| h.kind() == GraphicsKind::UiComponent);
    if is_ui {
        e.call("uipanel", vec![hparent.clone(), text("Position"), pos], out)
    } else {
        e.call("uipanel", vec![text("Position"), pos], out)
    }
}

/// Compute `[xlim, ylim]` given bounds `[x0, x1, y0, y1]`, viewport `[vp_w, vp_h]`,
/// magnification `mag`, and desired center `(cx, cy)`.
fn compute_limits_from_center(
    bounds: [f64; 4],
    vp: [f64; 2],
    mag: f64,
    cx: f64,
    cy: f64,
) -> ([f64; 2], [f64; 2]) {
    let [x0, x1, y0, y1] = bounds;
    let img_w = (x1 - x0).max(1.0);
    let img_h = (y1 - y0).max(1.0);
    let vis_w = vp[0] / mag;
    let vis_h = vp[1] / mag;

    let xmin = if vis_w >= img_w {
        x0 + (img_w - vis_w) * 0.5
    } else {
        (cx - vis_w * 0.5).clamp(x0, x1 - vis_w)
    };
    let ymin = if vis_h >= img_h {
        y0 + (img_h - vis_h) * 0.5
    } else {
        (cy - vis_h * 0.5).clamp(y0, y1 - vis_h)
    };
    ([xmin, xmin + vis_w], [ymin, ymin + vis_h])
}

/// Compute `[xlim, ylim]` given bounds `[x0, x1, y0, y1]`, viewport `[vp_w, vp_h]`,
/// magnification `mag`, and desired upper-left location `(xmin, ymin)`.
fn compute_limits_from_location(
    bounds: [f64; 4],
    vp: [f64; 2],
    mag: f64,
    req_x: f64,
    req_y: f64,
) -> ([f64; 2], [f64; 2]) {
    let [x0, x1, y0, y1] = bounds;
    let img_w = (x1 - x0).max(1.0);
    let img_h = (y1 - y0).max(1.0);
    let vis_w = vp[0] / mag;
    let vis_h = vp[1] / mag;

    let xmin = if vis_w >= img_w {
        x0 + (img_w - vis_w) * 0.5
    } else {
        req_x.clamp(x0, x1 - vis_w)
    };
    let ymin = if vis_h >= img_h {
        y0 + (img_h - vis_h) * 0.5
    } else {
        req_y.clamp(y0, y1 - vis_h)
    };
    ([xmin, xmin + vis_w], [ymin, ymin + vis_h])
}

fn visible_rect_from_limits(bounds: [f64; 4], xlim: [f64; 2], ylim: [f64; 2]) -> [f64; 4] {
    let [x0, x1, y0, y1] = bounds;
    let rx0 = xlim[0].max(x0).min(x1);
    let ry0 = ylim[0].max(y0).min(y1);
    let rx1 = xlim[1].min(x1).max(rx0);
    let ry1 = ylim[1].min(y1).max(ry0);
    [rx0, ry0, rx1 - rx0, ry1 - ry0]
}

fn visible_location_from_limits(bounds: [f64; 4], xlim: [f64; 2], ylim: [f64; 2]) -> [f64; 2] {
    let [x0, x1, y0, y1] = bounds;
    [xlim[0].max(x0).min(x1), ylim[0].max(y0).min(y1)]
}

fn fmt_num(x: f64) -> String {
    if !x.is_finite() {
        return format!("{x}");
    }
    if x.fract() == 0.0 && x.abs() < 1e12 {
        format!("{}", x as i64)
    } else {
        format!("{x:.6}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

// =========================================================================
// iptgetapi
// =========================================================================

fn iptgetapi(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    if args.len() != 1 {
        return Err("iptgetapi: expected one graphics handle argument".into());
    }
    let Some(h) = one_handle(&args[0]) else {
        return Err("iptgetapi: input must be a scalar graphics handle".into());
    };
    e.locate_graphics(h)?;
    let val = e.call("getappdata", vec![args[0].clone(), text("api")], out)?;
    Ok(vec![val])
}

// =========================================================================
// imscrollpanel
// =========================================================================

fn imscrollpanel(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    if args.len() != 2 {
        return Err("imscrollpanel: expected two inputs (hparent, himage)".into());
    }
    prune_views_state(e);
    if super::state(e).views.scroll_panels.len() >= MAX_PANELS {
        return Err(format!(
            "imscrollpanel: limit of {MAX_PANELS} scroll panels exceeded"
        ));
    }
    let hparent = &args[0];
    let himage = &args[1];
    if !is_valid_parent(e, hparent, out)? {
        return Err("imscrollpanel: hparent must be a figure or UI container handle".into());
    }
    let _ = validate_image_handle(e, himage, "imscrollpanel")?;
    let haxes = get_prop(e, himage, "Parent", out)?;
    let vp = read_viewport_size(e, hparent, out);
    let hpanel = create_panel_for_parent(e, hparent, vp, out)?;

    let bounds = image_bounds(e, himage, out)?;
    let cx = 0.5 * (bounds[0] + bounds[1]);
    let cy = 0.5 * (bounds[2] + bounds[3]);
    let mag = 1.0;
    let (xlim, ylim) = compute_limits_from_center(bounds, vp, mag, cx, cy);

    set_prop(e, &haxes, "XLim", row_vec(&xlim)?, out)?;
    set_prop(e, &haxes, "YLim", row_vec(&ylim)?, out)?;

    let id = next_tool_id(e);
    super::state_mut(e).views.scroll_panels.insert(
        id,
        ScrollPanelRecord {
            panel_handle: hpanel.clone(),
            image_handle: himage.clone(),
            axes_handle: haxes,
            viewport: vp,
            mag,
            xlim,
            ylim,
            next_cb_id: 0,
            mag_callbacks: Vec::new(),
            loc_callbacks: Vec::new(),
        },
    );

    let api = build_scroll_api(e, id)?;
    let _ = e.call("setappdata", vec![hpanel.clone(), text("api"), api], out)?;
    Ok(hpanel)
}

fn build_scroll_api(e: &Engine, id: usize) -> Result<Value> {
    let f = |m: &str| make_api_handle("imscrollpanel", "__api__", id, m);
    make_struct(
        e,
        vec![
            ("getMagnification", f("getMagnification")),
            ("setMagnification", f("setMagnification")),
            ("setMagnificationAndCenter", f("setMagnificationAndCenter")),
            ("findFitMag", f("findFitMag")),
            ("findMagnification", f("findMagnification")),
            ("getVisibleImageRect", f("getVisibleImageRect")),
            ("getVisibleLocation", f("getVisibleLocation")),
            ("setVisibleLocation", f("setVisibleLocation")),
            ("getViewportSize", f("getViewportSize")),
            (
                "addNewMagnificationCallback",
                f("addNewMagnificationCallback"),
            ),
            (
                "removeNewMagnificationCallback",
                f("removeNewMagnificationCallback"),
            ),
            ("addNewLocationCallback", f("addNewLocationCallback")),
            ("removeNewLocationCallback", f("removeNewLocationCallback")),
            ("replaceImage", f("replaceImage")),
        ],
    )
}

fn scroll_api_dispatch(
    e: &mut Engine,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let id = as_scalar_f64(&args[1]).ok_or("imscrollpanel: invalid panel id")? as usize;
    let method = basic::text(e, &args[2]).ok_or("imscrollpanel: invalid api method")?;
    let call_args = unpack_varargin(e, &args[3])?;
    prune_views_state(e);
    let panel_exists = super::state(e).views.scroll_panels.contains_key(&id);
    if !panel_exists {
        return Err("imscrollpanel: scroll panel is no longer valid".into());
    }

    let result: Option<Value> = match method.as_str() {
        "getMagnification" => {
            if !call_args.is_empty() {
                return Err("getMagnification: expected no input arguments".into());
            }
            let mag = super::state(e).views.scroll_panels[&id].mag;
            Some(scalar(mag)?)
        }
        "getViewportSize" => {
            if !call_args.is_empty() {
                return Err("getViewportSize: expected no input arguments".into());
            }
            let vp = refresh_scroll_viewport(e, id, out);
            Some(row_vec(&vp)?)
        }
        "findFitMag" => {
            if !call_args.is_empty() {
                return Err("findFitMag: expected no input arguments".into());
            }
            let vp = refresh_scroll_viewport(e, id, out);
            let himage = super::state(e).views.scroll_panels[&id]
                .image_handle
                .clone();
            let bounds = image_bounds(e, &himage, out)?;
            let img_w = (bounds[1] - bounds[0]).max(1.0);
            let img_h = (bounds[3] - bounds[2]).max(1.0);
            let fit = (vp[0] / img_w).min(vp[1] / img_h);
            Some(scalar(fit)?)
        }
        "findMagnification" => {
            if call_args.len() != 2 {
                return Err("findMagnification: expected (width, height)".into());
            }
            let w = as_scalar_f64(&call_args[0])
                .filter(|&x| x > 0.0)
                .ok_or("findMagnification: width must be a positive scalar")?;
            let h = as_scalar_f64(&call_args[1])
                .filter(|&x| x > 0.0)
                .ok_or("findMagnification: height must be a positive scalar")?;
            let himage = super::state(e).views.scroll_panels[&id]
                .image_handle
                .clone();
            let bounds = image_bounds(e, &himage, out)?;
            let img_w = (bounds[1] - bounds[0]).max(1.0);
            let img_h = (bounds[3] - bounds[2]).max(1.0);
            Some(scalar((w / img_w).min(h / img_h))?)
        }
        "getVisibleImageRect" => {
            if !call_args.is_empty() {
                return Err("getVisibleImageRect: expected no input arguments".into());
            }
            let (himage, xlim, ylim) = {
                let rec = &super::state(e).views.scroll_panels[&id];
                (rec.image_handle.clone(), rec.xlim, rec.ylim)
            };
            let bounds = image_bounds(e, &himage, out)?;
            let rect = visible_rect_from_limits(bounds, xlim, ylim);
            Some(row_vec(&rect)?)
        }
        "getVisibleLocation" => {
            if !call_args.is_empty() {
                return Err("getVisibleLocation: expected no input arguments".into());
            }
            let (himage, xlim, ylim) = {
                let rec = &super::state(e).views.scroll_panels[&id];
                (rec.image_handle.clone(), rec.xlim, rec.ylim)
            };
            let bounds = image_bounds(e, &himage, out)?;
            let loc = visible_location_from_limits(bounds, xlim, ylim);
            Some(row_vec(&loc)?)
        }
        "setMagnification" => {
            if call_args.len() != 1 {
                return Err("setMagnification: expected one scalar magnification".into());
            }
            let new_mag = as_scalar_f64(&call_args[0])
                .filter(|&x| x > 0.0)
                .ok_or("setMagnification: magnification must be a positive finite scalar")?;
            let (xlim, ylim) = {
                let rec = &super::state(e).views.scroll_panels[&id];
                (rec.xlim, rec.ylim)
            };
            let cx = 0.5 * (xlim[0] + xlim[1]);
            let cy = 0.5 * (ylim[0] + ylim[1]);
            apply_scroll_mag_and_center(e, id, new_mag, cx, cy, out)?;
            None
        }
        "setMagnificationAndCenter" => {
            if call_args.len() != 3 {
                return Err("setMagnificationAndCenter: expected (mag, cx, cy)".into());
            }
            let new_mag = as_scalar_f64(&call_args[0]).filter(|&x| x > 0.0).ok_or(
                "setMagnificationAndCenter: magnification must be a positive finite scalar",
            )?;
            let cx = as_scalar_f64(&call_args[1])
                .ok_or("setMagnificationAndCenter: cx must be a finite scalar")?;
            let cy = as_scalar_f64(&call_args[2])
                .ok_or("setMagnificationAndCenter: cy must be a finite scalar")?;
            apply_scroll_mag_and_center(e, id, new_mag, cx, cy, out)?;
            None
        }
        "setVisibleLocation" => {
            let (req_x, req_y) = match call_args.len() {
                1 => {
                    let v = as_f64_vec(&call_args[0])
                        .filter(|v| v.len() == 2 && v[0].is_finite() && v[1].is_finite())
                        .ok_or("setVisibleLocation: expected [xmin, ymin] or (xmin, ymin)")?;
                    (v[0], v[1])
                }
                2 => {
                    let x = as_scalar_f64(&call_args[0])
                        .ok_or("setVisibleLocation: xmin must be a finite scalar")?;
                    let y = as_scalar_f64(&call_args[1])
                        .ok_or("setVisibleLocation: ymin must be a finite scalar")?;
                    (x, y)
                }
                _ => return Err("setVisibleLocation: expected [xmin, ymin] or (xmin, ymin)".into()),
            };
            apply_scroll_location(e, id, req_x, req_y, out)?;
            None
        }
        "addNewMagnificationCallback" => {
            if call_args.len() != 1 {
                return Err("addNewMagnificationCallback: expected a function handle".into());
            }
            let Value::Container(Array::Handle(fh)) = &call_args[0] else {
                return Err(
                    "addNewMagnificationCallback: callback must be a function handle".into(),
                );
            };
            let rec = super::state_mut(e)
                .views
                .scroll_panels
                .get_mut(&id)
                .unwrap();
            if rec.mag_callbacks.len() >= MAX_CALLBACKS {
                return Err(format!(
                    "addNewMagnificationCallback: at most {MAX_CALLBACKS} callbacks supported"
                ));
            }
            rec.next_cb_id += 1;
            let cb_id = rec.next_cb_id;
            rec.mag_callbacks.push((cb_id, fh.clone()));
            Some(scalar(cb_id as f64)?)
        }
        "removeNewMagnificationCallback" => {
            if call_args.len() != 1 {
                return Err("removeNewMagnificationCallback: expected a callback id".into());
            }
            let cb_id = as_scalar_f64(&call_args[0])
                .ok_or("removeNewMagnificationCallback: id must be a scalar")?
                as usize;
            let rec = super::state_mut(e)
                .views
                .scroll_panels
                .get_mut(&id)
                .unwrap();
            rec.mag_callbacks.retain(|(i, _)| *i != cb_id);
            None
        }
        "addNewLocationCallback" => {
            if call_args.len() != 1 {
                return Err("addNewLocationCallback: expected a function handle".into());
            }
            let Value::Container(Array::Handle(fh)) = &call_args[0] else {
                return Err("addNewLocationCallback: callback must be a function handle".into());
            };
            let rec = super::state_mut(e)
                .views
                .scroll_panels
                .get_mut(&id)
                .unwrap();
            if rec.loc_callbacks.len() >= MAX_CALLBACKS {
                return Err(format!(
                    "addNewLocationCallback: at most {MAX_CALLBACKS} callbacks supported"
                ));
            }
            rec.next_cb_id += 1;
            let cb_id = rec.next_cb_id;
            rec.loc_callbacks.push((cb_id, fh.clone()));
            Some(scalar(cb_id as f64)?)
        }
        "removeNewLocationCallback" => {
            if call_args.len() != 1 {
                return Err("removeNewLocationCallback: expected a callback id".into());
            }
            let cb_id = as_scalar_f64(&call_args[0])
                .ok_or("removeNewLocationCallback: id must be a scalar")?
                as usize;
            let rec = super::state_mut(e)
                .views
                .scroll_panels
                .get_mut(&id)
                .unwrap();
            rec.loc_callbacks.retain(|(i, _)| *i != cb_id);
            None
        }
        "replaceImage" => {
            if call_args.is_empty() {
                return Err("replaceImage: expected an image array".into());
            }
            let himage = super::state(e).views.scroll_panels[&id]
                .image_handle
                .clone();
            set_prop(e, &himage, "CData", call_args[0].clone(), out)?;
            let bounds = image_bounds(e, &himage, out)?;
            let (mag, xlim, ylim) = {
                let rec = &super::state(e).views.scroll_panels[&id];
                (rec.mag, rec.xlim, rec.ylim)
            };
            let cx = 0.5 * (xlim[0] + xlim[1]);
            let cy = 0.5 * (ylim[0] + ylim[1]);
            let _ = bounds;
            apply_scroll_mag_and_center(e, id, mag, cx, cy, out)?;
            None
        }
        _ => return Err(format!("imscrollpanel: unknown api method '{method}'")),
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

fn refresh_scroll_viewport(e: &mut Engine, id: usize, out: &mut Execution) -> [f64; 2] {
    let panel = super::state(e).views.scroll_panels[&id]
        .panel_handle
        .clone();
    let vp = read_viewport_size(e, &panel, out);
    if let Some(rec) = super::state_mut(e).views.scroll_panels.get_mut(&id) {
        rec.viewport = vp;
    }
    vp
}

fn apply_scroll_mag_and_center(
    e: &mut Engine,
    id: usize,
    new_mag: f64,
    cx: f64,
    cy: f64,
    out: &mut Execution,
) -> Result<()> {
    let vp = refresh_scroll_viewport(e, id, out);
    let (himage, haxes, old_mag, old_xlim, old_ylim) = {
        let rec = &super::state(e).views.scroll_panels[&id];
        (
            rec.image_handle.clone(),
            rec.axes_handle.clone(),
            rec.mag,
            rec.xlim,
            rec.ylim,
        )
    };
    let bounds = image_bounds(e, &himage, out)?;
    let old_loc = visible_location_from_limits(bounds, old_xlim, old_ylim);
    let (new_xlim, new_ylim) = compute_limits_from_center(bounds, vp, new_mag, cx, cy);
    let new_loc = visible_location_from_limits(bounds, new_xlim, new_ylim);

    set_prop(e, &haxes, "XLim", row_vec(&new_xlim)?, out)?;
    set_prop(e, &haxes, "YLim", row_vec(&new_ylim)?, out)?;

    if let Some(rec) = super::state_mut(e).views.scroll_panels.get_mut(&id) {
        rec.mag = new_mag;
        rec.xlim = new_xlim;
        rec.ylim = new_ylim;
    }

    let rect = visible_rect_from_limits(bounds, new_xlim, new_ylim);
    sync_overviews_for_scroll_panel(e, id, rect, out)?;

    let mag_changed = (new_mag - old_mag).abs() > 1e-12;
    let loc_changed =
        (new_loc[0] - old_loc[0]).abs() > 1e-12 || (new_loc[1] - old_loc[1]).abs() > 1e-12;
    fire_scroll_callbacks(
        e,
        id,
        mag_changed.then_some(new_mag),
        loc_changed.then_some(new_loc),
        out,
    )
}

fn apply_scroll_location(
    e: &mut Engine,
    id: usize,
    req_x: f64,
    req_y: f64,
    out: &mut Execution,
) -> Result<()> {
    let vp = refresh_scroll_viewport(e, id, out);
    let (himage, haxes, mag, old_xlim, old_ylim) = {
        let rec = &super::state(e).views.scroll_panels[&id];
        (
            rec.image_handle.clone(),
            rec.axes_handle.clone(),
            rec.mag,
            rec.xlim,
            rec.ylim,
        )
    };
    let bounds = image_bounds(e, &himage, out)?;
    let old_loc = visible_location_from_limits(bounds, old_xlim, old_ylim);
    let (new_xlim, new_ylim) = compute_limits_from_location(bounds, vp, mag, req_x, req_y);
    let new_loc = visible_location_from_limits(bounds, new_xlim, new_ylim);

    set_prop(e, &haxes, "XLim", row_vec(&new_xlim)?, out)?;
    set_prop(e, &haxes, "YLim", row_vec(&new_ylim)?, out)?;

    if let Some(rec) = super::state_mut(e).views.scroll_panels.get_mut(&id) {
        rec.xlim = new_xlim;
        rec.ylim = new_ylim;
    }

    let rect = visible_rect_from_limits(bounds, new_xlim, new_ylim);
    sync_overviews_for_scroll_panel(e, id, rect, out)?;

    let loc_changed =
        (new_loc[0] - old_loc[0]).abs() > 1e-12 || (new_loc[1] - old_loc[1]).abs() > 1e-12;
    fire_scroll_callbacks(e, id, None, loc_changed.then_some(new_loc), out)
}

fn fire_scroll_callbacks(
    e: &mut Engine,
    id: usize,
    new_mag: Option<f64>,
    new_loc: Option<[f64; 2]>,
    out: &mut Execution,
) -> Result<()> {
    if new_mag.is_none() && new_loc.is_none() {
        return Ok(());
    }
    if super::state(e).views.cb_depth >= MAX_CB_DEPTH {
        return Ok(());
    }
    let (mag_cbs, loc_cbs) = {
        let Some(rec) = super::state(e).views.scroll_panels.get(&id) else {
            return Ok(());
        };
        (
            if new_mag.is_some() {
                rec.mag_callbacks.clone()
            } else {
                Vec::new()
            },
            if new_loc.is_some() {
                rec.loc_callbacks.clone()
            } else {
                Vec::new()
            },
        )
    };
    super::state_mut(e).views.cb_depth += 1;
    let res = (|| -> Result<()> {
        if let Some(m) = new_mag {
            let arg = scalar(m)?;
            for (_, fh) in mag_cbs {
                e.check_cancel()?;
                let _ = e.call_handle(&fh, vec![arg.clone()], 0, None, out)?;
            }
        }
        if let Some(loc) = new_loc {
            let arg = row_vec(&loc)?;
            for (_, fh) in loc_cbs {
                e.check_cancel()?;
                let _ = e.call_handle(&fh, vec![arg.clone()], 0, None, out)?;
            }
        }
        Ok(())
    })();
    super::state_mut(e).views.cb_depth -= 1;
    res
}

fn find_scroll_panel_for_image(e: &Engine, himage: &GraphicsHandle) -> Option<usize> {
    super::state(e)
        .views
        .scroll_panels
        .iter()
        .find_map(|(&id, rec)| {
            one_handle(&rec.image_handle)
                .is_some_and(|h| h.same_object(himage))
                .then_some(id)
        })
}

fn sync_overviews_for_scroll_panel(
    e: &mut Engine,
    sp_id: usize,
    rect: [f64; 4],
    out: &mut Execution,
) -> Result<()> {
    if super::state(e).views.cb_depth > 0 {
        return Ok(());
    }
    prune_views_state(e);
    let rects: Vec<Value> = super::state(e)
        .views
        .overviews
        .values()
        .filter(|ov| ov.scroll_panel_id == Some(sp_id))
        .map(|ov| ov.rect_handle.clone())
        .collect();
    if rects.is_empty() {
        return Ok(());
    }
    let pos = row_vec(&rect)?;
    for r in rects {
        if one_handle(&r).is_some_and(|h| e.locate_graphics(h).is_ok()) {
            let _ = set_prop(e, &r, "Position", pos.clone(), out);
        }
    }
    Ok(())
}

// =========================================================================
// imoverview & imoverviewpanel
// =========================================================================

fn imoverview(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    if args.len() != 1 {
        return Err("imoverview: expected one image handle argument".into());
    }
    let _ = validate_image_handle(e, &args[0], "imoverview")?;
    let hfig = e.call(
        "figure",
        vec![
            text("Name"),
            text("Overview"),
            text("NumberTitle"),
            text("off"),
            text("Position"),
            row_vec(&[100.0, 100.0, 320.0, 280.0])?,
        ],
        out,
    )?;
    let hpanel = imoverviewpanel(e, &[hfig.clone(), args[0].clone()], out)?;
    // Expose the same overview API on the overview figure as well as the panel.
    if let Ok(api) = e.call("getappdata", vec![hpanel, text("api")], out) {
        let _ = e.call("setappdata", vec![hfig.clone(), text("api"), api], out);
    }
    Ok(hfig)
}

fn imoverviewpanel(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    if args.len() != 2 {
        return Err("imoverviewpanel: expected two inputs (hparent, himage)".into());
    }
    prune_views_state(e);
    if super::state(e).views.overviews.len() >= MAX_OVERVIEWS {
        return Err(format!(
            "imoverviewpanel: limit of {MAX_OVERVIEWS} overview panels exceeded"
        ));
    }
    let hparent = &args[0];
    let himage = &args[1];
    if !is_valid_parent(e, hparent, out)? {
        return Err("imoverviewpanel: hparent must be a figure or UI container handle".into());
    }
    let gh_img = validate_image_handle(e, himage, "imoverviewpanel")?;
    let target_axes = get_prop(e, himage, "Parent", out)?;
    let cdata = get_prop(e, himage, "CData", out)?;
    let bounds = image_bounds(e, himage, out)?;
    let sp_id = find_scroll_panel_for_image(e, &gh_img);

    let init_rect = if let Some(sid) = sp_id {
        let rec = &super::state(e).views.scroll_panels[&sid];
        visible_rect_from_limits(bounds, rec.xlim, rec.ylim)
    } else {
        let xlim = get_prop(e, &target_axes, "XLim", out)
            .ok()
            .and_then(|v| as_f64_vec(&v))
            .filter(|v| v.len() == 2)
            .map(|v| [v[0], v[1]])
            .unwrap_or([bounds[0], bounds[1]]);
        let ylim = get_prop(e, &target_axes, "YLim", out)
            .ok()
            .and_then(|v| as_f64_vec(&v))
            .filter(|v| v.len() == 2)
            .map(|v| [v[0], v[1]])
            .unwrap_or([bounds[2], bounds[3]]);
        visible_rect_from_limits(bounds, xlim, ylim)
    };

    let vp = read_viewport_size(e, hparent, out);
    let hpanel = create_panel_for_parent(e, hparent, vp, out)?;

    let is_ui_parent = one_handle(hparent).is_some_and(|h| h.kind() == GraphicsKind::UiComponent);
    let ov_axes = if is_ui_parent {
        e.call("uiaxes", vec![hpanel.clone()], out)?
    } else {
        e.call("axes", vec![text("Parent"), hparent.clone()], out)?
    };

    // Show the whole image in the overview axes.
    let _ = e.call("imagesc", vec![ov_axes.clone(), cdata], out)?;
    set_prop(e, &ov_axes, "XLim", row_vec(&[bounds[0], bounds[1]])?, out)?;
    set_prop(e, &ov_axes, "YLim", row_vec(&[bounds[2], bounds[3]])?, out)?;

    // Reuse S4-03 Rectangle ROI for the visible-region detail rectangle.
    let rect_handle = e.call(
        "drawrectangle",
        vec![
            ov_axes,
            text("Position"),
            row_vec(&init_rect)?,
            text("Color"),
            text("r"),
            text("FaceAlpha"),
            scalar(0.0)?,
            text("Tag"),
            text("imoverviewDetailRect"),
        ],
        out,
    )?;

    let id = next_tool_id(e);
    super::state_mut(e).views.overviews.insert(
        id,
        OverviewRecord {
            panel_handle: hpanel.clone(),
            target_image: himage.clone(),
            target_axes,
            scroll_panel_id: sp_id,
            rect_handle: rect_handle.clone(),
        },
    );

    let cb = make_api_handle("imoverviewpanel", "__cb__", id, "rect_moved");
    e.call(
        "addlistener",
        vec![rect_handle.clone(), text("MovingROI"), cb.clone()],
        out,
    )?;
    e.call("addlistener", vec![rect_handle, text("ROIMoved"), cb], out)?;

    let api = build_overview_api(e, id)?;
    let _ = e.call("setappdata", vec![hpanel.clone(), text("api"), api], out)?;
    Ok(hpanel)
}

fn build_overview_api(e: &Engine, id: usize) -> Result<Value> {
    let f = |m: &str| make_api_handle("imoverviewpanel", "__api__", id, m);
    make_struct(
        e,
        vec![
            ("setPosition", f("setPosition")),
            ("getPosition", f("getPosition")),
            ("setDetailRectPosition", f("setPosition")),
            ("getDetailRectPosition", f("getPosition")),
            ("getDetailRectHandle", f("getDetailRectHandle")),
        ],
    )
}

fn overview_api_dispatch(
    e: &mut Engine,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let id = as_scalar_f64(&args[1]).ok_or("imoverview: invalid overview id")? as usize;
    let method = basic::text(e, &args[2]).ok_or("imoverview: invalid api method")?;
    let call_args = unpack_varargin(e, &args[3])?;
    prune_views_state(e);
    if !super::state(e).views.overviews.contains_key(&id) {
        return Err("imoverview: overview panel is no longer valid".into());
    }

    let result: Option<Value> = match method.as_str() {
        "getPosition" => {
            if !call_args.is_empty() {
                return Err("getPosition: expected no input arguments".into());
            }
            let r = super::state(e).views.overviews[&id].rect_handle.clone();
            Some(get_prop(e, &r, "Position", out)?)
        }
        "getDetailRectHandle" => {
            if !call_args.is_empty() {
                return Err("getDetailRectHandle: expected no input arguments".into());
            }
            Some(super::state(e).views.overviews[&id].rect_handle.clone())
        }
        "setPosition" => {
            if call_args.len() != 1 {
                return Err("setPosition: expected [xmin, ymin, width, height]".into());
            }
            let pos = as_f64_vec(&call_args[0])
                .filter(|v| {
                    v.len() == 4 && v.iter().all(|x| x.is_finite()) && v[2] >= 0.0 && v[3] >= 0.0
                })
                .ok_or("setPosition: position must be a finite [x y w h] vector")?;
            let ov = super::state(e).views.overviews[&id].clone();
            set_prop(e, &ov.rect_handle, "Position", row_vec(&pos)?, out)?;
            pan_target_from_overview(e, &ov, &pos, out)?;
            None
        }
        _ => return Err(format!("imoverview: unknown api method '{method}'")),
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

fn pan_target_from_overview(
    e: &mut Engine,
    ov: &OverviewRecord,
    pos: &[f64],
    out: &mut Execution,
) -> Result<()> {
    if let Some(sid) = ov.scroll_panel_id
        && super::state(e).views.scroll_panels.contains_key(&sid)
    {
        apply_scroll_location(e, sid, pos[0], pos[1], out)?;
    } else {
        let bounds = image_bounds(e, &ov.target_image, out)?;
        let x0 = pos[0].clamp(bounds[0], bounds[1]);
        let y0 = pos[1].clamp(bounds[2], bounds[3]);
        let w = pos[2].max(1e-6);
        let h = pos[3].max(1e-6);
        set_prop(e, &ov.target_axes, "XLim", row_vec(&[x0, x0 + w])?, out)?;
        set_prop(e, &ov.target_axes, "YLim", row_vec(&[y0, y0 + h])?, out)?;
    }
    Ok(())
}

fn overview_cb_dispatch(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<()> {
    let id = as_scalar_f64(&args[1]).ok_or("imoverview: invalid overview id")? as usize;
    let action = basic::text(e, &args[2]).ok_or("imoverview: invalid callback action")?;
    if super::state(e).views.cb_depth >= MAX_CB_DEPTH {
        return Ok(());
    }
    prune_views_state(e);
    let Some(ov) = super::state(e).views.overviews.get(&id).cloned() else {
        return Ok(());
    };
    if action == "rect_moved" {
        let Ok(pos_val) = get_prop(e, &ov.rect_handle, "Position", out) else {
            return Ok(());
        };
        let Some(pos) =
            as_f64_vec(&pos_val).filter(|v| v.len() == 4 && v.iter().all(|x| x.is_finite()))
        else {
            return Ok(());
        };
        super::state_mut(e).views.cb_depth += 1;
        let res = pan_target_from_overview(e, &ov, &pos, out);
        super::state_mut(e).views.cb_depth -= 1;
        res?;
    }
    Ok(())
}

// =========================================================================
// imcontrast
// =========================================================================

fn resolve_target_image(
    e: &mut Engine,
    args: &[Value],
    who: &str,
    out: &mut Execution,
) -> Result<(Value, Value)> {
    let himage = match args.len() {
        0 => {
            let ax = e.call("imgca", Vec::new(), out)?;
            if one_handle(&ax).is_none() {
                return Err(format!("{who}: no current image found"));
            }
            let imgs = e.call("imhandles", vec![ax], out)?;
            let list = handles_of(&imgs)?;
            let first = list
                .into_iter()
                .next()
                .ok_or_else(|| format!("{who}: no image found in current axes"))?;
            wrap_handle(e, first)?
        }
        1 => {
            let Some(h) = one_handle(&args[0]) else {
                return Err(format!(
                    "{who}: input must be an image, axes, or figure handle"
                ));
            };
            e.locate_graphics(h)?;
            if h.kind() == GraphicsKind::Image {
                args[0].clone()
            } else {
                let imgs = e.call("imhandles", vec![args[0].clone()], out)?;
                let list = handles_of(&imgs)?;
                let first = list
                    .into_iter()
                    .next()
                    .ok_or_else(|| format!("{who}: no image found in target handle"))?;
                wrap_handle(e, first)?
            }
        }
        _ => return Err(format!("{who}: expected at most one handle argument")),
    };
    let haxes = get_prop(e, &himage, "Parent", out)?;
    Ok((himage, haxes))
}

fn finite_pixels(img: &Img) -> Vec<f64> {
    img.data.iter().copied().filter(|x| x.is_finite()).collect()
}

fn percentile_linear(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let q = q.clamp(0.0, 100.0);
    let pos = (q / 100.0) * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

fn class_display_range(kind: Kind) -> [f64; 2] {
    match kind {
        Kind::Double | Kind::Logical => [0.0, 1.0],
        Kind::Typed(NumericClass::Single) => [0.0, 1.0],
        Kind::Typed(NumericClass::Uint8) => [0.0, 255.0],
        Kind::Typed(NumericClass::Uint16) => [0.0, 65535.0],
        Kind::Typed(NumericClass::Int16) => [-32768.0, 32767.0],
        Kind::Typed(NumericClass::Int8) => [-128.0, 127.0],
        Kind::Typed(NumericClass::Uint32) => [0.0, 4294967295.0],
        Kind::Typed(NumericClass::Int32) => [-2147483648.0, 2147483647.0],
        Kind::Typed(NumericClass::Uint64) => [0.0, u64::MAX as f64],
        Kind::Typed(NumericClass::Int64) => [i64::MIN as f64, i64::MAX as f64],
    }
}

fn compute_histogram(pixels: &[f64]) -> (Vec<f64>, Vec<f64>, f64) {
    if pixels.is_empty() {
        return (vec![0.0, 1.0], vec![0.0, 0.0], 1.0);
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &x in pixels {
        if x < lo {
            lo = x;
        }
        if x > hi {
            hi = x;
        }
    }
    if (hi - lo).abs() <= 1e-15 {
        return (
            vec![lo],
            vec![pixels.len() as f64],
            pixels.len().max(1) as f64,
        );
    }
    let mut counts = vec![0.0; HIST_BINS];
    let scale = (HIST_BINS as f64) / (hi - lo);
    for &x in pixels {
        let idx = (((x - lo) * scale).floor() as isize).clamp(0, (HIST_BINS - 1) as isize) as usize;
        counts[idx] += 1.0;
    }
    let step = (hi - lo) / (HIST_BINS as f64);
    let centers: Vec<f64> = (0..HIST_BINS)
        .map(|i| lo + (i as f64 + 0.5) * step)
        .collect();
    let max_c = counts.iter().copied().fold(1.0_f64, f64::max);
    (centers, counts, max_c)
}

fn imcontrast(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    prune_views_state(e);
    if super::state(e).views.contrast_tools.len() >= MAX_TOOLS {
        return Err(format!(
            "imcontrast: limit of {MAX_TOOLS} contrast tools exceeded"
        ));
    }
    let (himage, haxes) = resolve_target_image(e, args, "imcontrast", out)?;
    let cdata = get_prop(e, &himage, "CData", out)?;
    let img = basic::image(e, "imcontrast", &cdata)?;
    if img.c == 3 {
        return Err(
            "imcontrast: truecolor (RGB) images are not supported; expected a grayscale intensity image"
                .into(),
        );
    }
    if img.data.is_empty() {
        return Err("imcontrast: target image has empty CData".into());
    }

    let pixels = finite_pixels(&img);
    let (centers, counts, max_c) = compute_histogram(&pixels);

    let clim = get_prop(e, &haxes, "CLim", out)
        .ok()
        .and_then(|v| as_f64_vec(&v))
        .filter(|v| v.len() == 2 && v[0].is_finite() && v[1].is_finite() && v[0] < v[1])
        .map(|v| [v[0], v[1]])
        .unwrap_or_else(|| class_display_range(img.kind));
    let [lo, hi] = clim;
    let width = hi - lo;
    let center = 0.5 * (lo + hi);

    let hfig = e.call(
        "figure",
        vec![
            text("Name"),
            text("Adjust Contrast"),
            text("NumberTitle"),
            text("off"),
            text("Position"),
            row_vec(&[120.0, 120.0, 560.0, 400.0])?,
        ],
        out,
    )?;
    let hist_axes = e.call(
        "axes",
        vec![
            text("Parent"),
            hfig.clone(),
            text("Units"),
            text("normalized"),
            text("Position"),
            row_vec(&[0.09, 0.42, 0.85, 0.50])?,
        ],
        out,
    )?;
    let _ = e.call(
        "bar",
        vec![hist_axes.clone(), row_vec(&centers)?, row_vec(&counts)?],
        out,
    )?;
    let _ = e.call("hold", vec![hist_axes.clone(), text("on")], out)?;
    let lo_line = e.call(
        "plot",
        vec![
            hist_axes.clone(),
            row_vec(&[lo, lo])?,
            row_vec(&[0.0, max_c])?,
            text("r"),
        ],
        out,
    )?;
    let hi_line = e.call(
        "plot",
        vec![
            hist_axes.clone(),
            row_vec(&[hi, hi])?,
            row_vec(&[0.0, max_c])?,
            text("r"),
        ],
        out,
    )?;

    let id = next_tool_id(e);
    let cb = |act: &str| make_api_handle("imcontrast", "__cb__", id, act);

    // Row 1: Minimum, Maximum, Width, Center
    let _ = make_uicontrol(
        e,
        &hfig,
        "text",
        "Minimum:",
        "MinimumLabel",
        [16.0, 112.0, 72.0, 24.0],
        None,
        out,
    )?;
    let min_edit = make_uicontrol(
        e,
        &hfig,
        "edit",
        &fmt_num(lo),
        "MinimumEdit",
        [88.0, 112.0, 64.0, 24.0],
        Some(cb("min")),
        out,
    )?;
    let _ = make_uicontrol(
        e,
        &hfig,
        "text",
        "Maximum:",
        "MaximumLabel",
        [160.0, 112.0, 72.0, 24.0],
        None,
        out,
    )?;
    let max_edit = make_uicontrol(
        e,
        &hfig,
        "edit",
        &fmt_num(hi),
        "MaximumEdit",
        [232.0, 112.0, 64.0, 24.0],
        Some(cb("max")),
        out,
    )?;
    let _ = make_uicontrol(
        e,
        &hfig,
        "text",
        "Width:",
        "WidthLabel",
        [304.0, 112.0, 56.0, 24.0],
        None,
        out,
    )?;
    let width_edit = make_uicontrol(
        e,
        &hfig,
        "edit",
        &fmt_num(width),
        "WidthEdit",
        [360.0, 112.0, 64.0, 24.0],
        Some(cb("width")),
        out,
    )?;
    let _ = make_uicontrol(
        e,
        &hfig,
        "text",
        "Center:",
        "CenterLabel",
        [432.0, 112.0, 56.0, 24.0],
        None,
        out,
    )?;
    let center_edit = make_uicontrol(
        e,
        &hfig,
        "edit",
        &fmt_num(center),
        "CenterEdit",
        [488.0, 112.0, 64.0, 24.0],
        Some(cb("center")),
        out,
    )?;

    // Row 2: Eliminate Outliers (%) + Match Data Range
    let _ = make_uicontrol(
        e,
        &hfig,
        "text",
        "Eliminate outliers (%):",
        "OutlierLabel",
        [16.0, 64.0, 136.0, 24.0],
        None,
        out,
    )?;
    let outlier_edit = make_uicontrol(
        e,
        &hfig,
        "edit",
        "2",
        "OutlierPercentEdit",
        [152.0, 64.0, 48.0, 24.0],
        Some(cb("outliers")),
        out,
    )?;
    let _ = make_uicontrol(
        e,
        &hfig,
        "pushbutton",
        "Eliminate Outliers",
        "EliminateOutliersButton",
        [208.0, 64.0, 136.0, 24.0],
        Some(cb("outliers")),
        out,
    )?;
    let _ = make_uicontrol(
        e,
        &hfig,
        "pushbutton",
        "Match Data Range",
        "MatchDataRangeButton",
        [352.0, 64.0, 136.0, 24.0],
        Some(cb("match_range")),
        out,
    )?;

    // Row 3: Adjust Data
    let _ = make_uicontrol(
        e,
        &hfig,
        "pushbutton",
        "Adjust Data",
        "AdjustDataButton",
        [16.0, 16.0, 120.0, 32.0],
        Some(cb("adjust_data")),
        out,
    )?;

    super::state_mut(e).views.contrast_tools.insert(
        id,
        ContrastToolRecord {
            tool_fig: hfig.clone(),
            hist_axes,
            lo_line,
            hi_line,
            target_image: himage,
            target_axes: haxes,
            min_edit,
            max_edit,
            width_edit,
            center_edit,
            outlier_edit,
        },
    );
    Ok(hfig)
}

#[allow(clippy::too_many_arguments)]
fn make_uicontrol(
    e: &mut Engine,
    parent: &Value,
    style: &str,
    string_val: &str,
    tag: &str,
    pos: [f64; 4],
    callback: Option<Value>,
    out: &mut Execution,
) -> Result<Value> {
    let mut args = vec![
        parent.clone(),
        text("Style"),
        text(style),
        text("String"),
        text(string_val),
        text("Tag"),
        text(tag),
        text("Position"),
        row_vec(&pos)?,
    ];
    if let Some(cb) = callback {
        args.push(text("Callback"));
        args.push(cb);
    }
    e.call("uicontrol", args, out)
}

fn read_edit_f64(e: &mut Engine, ctrl: &Value, out: &mut Execution) -> Option<f64> {
    let v = get_prop(e, ctrl, "String", out).ok()?;
    let s = basic::text(e, &v)?;
    let x: f64 = s.trim().parse().ok()?;
    x.is_finite().then_some(x)
}

fn apply_contrast_window(
    e: &mut Engine,
    id: usize,
    lo: f64,
    hi: f64,
    out: &mut Execution,
) -> Result<()> {
    if !lo.is_finite() || !hi.is_finite() || hi <= lo {
        return Err("imcontrast: contrast window requires Minimum < Maximum".into());
    }
    let (target_axes, min_edit, max_edit, width_edit, center_edit, lo_line, hi_line) = {
        let rec = &super::state(e).views.contrast_tools[&id];
        (
            rec.target_axes.clone(),
            rec.min_edit.clone(),
            rec.max_edit.clone(),
            rec.width_edit.clone(),
            rec.center_edit.clone(),
            rec.lo_line.clone(),
            rec.hi_line.clone(),
        )
    };
    let width = hi - lo;
    let center = 0.5 * (lo + hi);
    set_prop(e, &target_axes, "CLim", row_vec(&[lo, hi])?, out)?;
    let _ = set_prop(e, &min_edit, "String", text(&fmt_num(lo)), out);
    let _ = set_prop(e, &max_edit, "String", text(&fmt_num(hi)), out);
    let _ = set_prop(e, &width_edit, "String", text(&fmt_num(width)), out);
    let _ = set_prop(e, &center_edit, "String", text(&fmt_num(center)), out);
    let _ = set_prop(e, &lo_line, "XData", row_vec(&[lo, lo])?, out);
    let _ = set_prop(e, &hi_line, "XData", row_vec(&[hi, hi])?, out);
    Ok(())
}

fn contrast_cb_dispatch(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<()> {
    let id = as_scalar_f64(&args[1]).ok_or("imcontrast: invalid tool id")? as usize;
    let action = basic::text(e, &args[2]).ok_or("imcontrast: invalid callback action")?;
    prune_views_state(e);
    if !super::state(e).views.contrast_tools.contains_key(&id) {
        return Ok(());
    }
    let (target_image, target_axes, min_edit, max_edit, width_edit, center_edit, outlier_edit) = {
        let rec = &super::state(e).views.contrast_tools[&id];
        (
            rec.target_image.clone(),
            rec.target_axes.clone(),
            rec.min_edit.clone(),
            rec.max_edit.clone(),
            rec.width_edit.clone(),
            rec.center_edit.clone(),
            rec.outlier_edit.clone(),
        )
    };
    let cur_clim = get_prop(e, &target_axes, "CLim", out)
        .ok()
        .and_then(|v| as_f64_vec(&v))
        .filter(|v| v.len() == 2)
        .map(|v| [v[0], v[1]])
        .unwrap_or([0.0, 1.0]);

    match action.as_str() {
        "min" => {
            if let Some(new_lo) = read_edit_f64(e, &min_edit, out)
                && new_lo < cur_clim[1]
            {
                apply_contrast_window(e, id, new_lo, cur_clim[1], out)?;
            }
        }
        "max" => {
            if let Some(new_hi) = read_edit_f64(e, &max_edit, out)
                && new_hi > cur_clim[0]
            {
                apply_contrast_window(e, id, cur_clim[0], new_hi, out)?;
            }
        }
        "width" => {
            if let Some(new_w) = read_edit_f64(e, &width_edit, out)
                && new_w > 0.0
            {
                let c = 0.5 * (cur_clim[0] + cur_clim[1]);
                apply_contrast_window(e, id, c - 0.5 * new_w, c + 0.5 * new_w, out)?;
            }
        }
        "center" => {
            if let Some(new_c) = read_edit_f64(e, &center_edit, out) {
                let w = cur_clim[1] - cur_clim[0];
                apply_contrast_window(e, id, new_c - 0.5 * w, new_c + 0.5 * w, out)?;
            }
        }
        "outliers" => {
            let pct = read_edit_f64(e, &outlier_edit, out).unwrap_or(2.0);
            if !(0.0..100.0).contains(&pct) {
                return Err("imcontrast: outlier percentage must be in [0, 100)".into());
            }
            let cdata = get_prop(e, &target_image, "CData", out)?;
            let img = basic::image(e, "imcontrast", &cdata)?;
            let mut pixels = finite_pixels(&img);
            pixels.sort_by(|a, b| a.total_cmp(b));
            let lo = percentile_linear(&pixels, pct * 0.5);
            let hi = percentile_linear(&pixels, 100.0 - pct * 0.5);
            let (lo, hi) = if hi > lo {
                (lo, hi)
            } else {
                let dmin = pixels.first().copied().unwrap_or(0.0);
                let dmax = pixels.last().copied().unwrap_or(1.0);
                if dmax > dmin {
                    (dmin, dmax)
                } else {
                    (dmin, dmin + 1.0)
                }
            };
            apply_contrast_window(e, id, lo, hi, out)?;
        }
        "match_range" => {
            let cdata = get_prop(e, &target_image, "CData", out)?;
            let img = basic::image(e, "imcontrast", &cdata)?;
            let pixels = finite_pixels(&img);
            let dmin = pixels.iter().copied().fold(f64::INFINITY, f64::min);
            let dmax = pixels.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            if dmin.is_finite() && dmax.is_finite() {
                let hi = if dmax > dmin { dmax } else { dmin + 1.0 };
                apply_contrast_window(e, id, dmin, hi, out)?;
            }
        }
        "adjust_data" => {
            let [win_lo, win_hi] = cur_clim;
            if win_hi <= win_lo || !win_hi.is_finite() || !win_lo.is_finite() {
                return Ok(());
            }
            let cdata = get_prop(e, &target_image, "CData", out)?;
            let img = basic::image(e, "imcontrast", &cdata)?;
            let [out_lo, out_hi] = class_display_range(img.kind);
            let inv_span = 1.0 / (win_hi - win_lo);
            let out_span = out_hi - out_lo;
            let mut rescaled = Vec::with_capacity(img.data.len());
            for &x in &img.data {
                if x.is_nan() {
                    rescaled.push(f64::NAN);
                } else {
                    let t = ((x - win_lo) * inv_span).clamp(0.0, 1.0);
                    rescaled.push(out_lo + t * out_span);
                }
            }
            let new_img = Img {
                h: img.h,
                w: img.w,
                c: img.c,
                kind: img.kind,
                data: rescaled,
            };
            let new_cdata = basic::to_value(e, new_img)?;
            set_prop(e, &target_image, "CData", new_cdata, out)?;
            apply_contrast_window(e, id, out_lo, out_hi, out)?;
        }
        _ => {}
    }
    let _ = &super::state(e).views.contrast_tools[&id].tool_fig;
    let _ = &super::state(e).views.contrast_tools[&id].hist_axes;
    Ok(())
}

// =========================================================================
// imcolormaptool
// =========================================================================

fn resolve_target_figure(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    match args.len() {
        0 => {
            if let Ok(fig) = e.call("imgcf", Vec::new(), out)
                && one_handle(&fig).is_some()
            {
                return Ok(fig);
            }
            e.call("gcf", Vec::new(), out)
        }
        1 => {
            let mut cur = args[0].clone();
            for _ in 0..MAX_PARENT_DEPTH {
                let Some(gh) = one_handle(&cur) else {
                    return Err(
                        "imcolormaptool: input must be a figure, axes, or image handle".into(),
                    );
                };
                e.locate_graphics(gh)?;
                if gh.kind() == GraphicsKind::Figure
                    || (gh.kind() == GraphicsKind::UiComponent
                        && type_of(e, &cur, out)? == "figure")
                {
                    return Ok(cur);
                }
                cur = get_prop(e, &cur, "Parent", out)?;
            }
            Err("imcolormaptool: could not locate enclosing figure".into())
        }
        _ => Err("imcolormaptool: expected at most one figure handle argument".into()),
    }
}

fn imcolormaptool(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Value> {
    prune_views_state(e);
    if super::state(e).views.colormap_tools.len() >= MAX_TOOLS {
        return Err(format!(
            "imcolormaptool: limit of {MAX_TOOLS} colormap tools exceeded"
        ));
    }
    let target_fig = resolve_target_figure(e, args, out)?;
    let tool_fig = e.call(
        "figure",
        vec![
            text("Name"),
            text("Choose Colormap"),
            text("NumberTitle"),
            text("off"),
            text("Position"),
            row_vec(&[140.0, 140.0, 320.0, 360.0])?,
        ],
        out,
    )?;

    let mut name_slots = Vec::with_capacity(crate::plot::colormap::NAMES.len());
    for &name in &crate::plot::colormap::NAMES {
        name_slots.push(Arc::new(Array::Character(CharacterRow::from_text(
            name, &e.cancel,
        )?)));
    }
    let names_cell = Value::Container(Array::Cell(CellArray::from_shared(
        name_slots.len(),
        1,
        name_slots,
        &e.cancel,
    )?));

    let id = next_tool_id(e);
    let cb = |act: &str| make_api_handle("imcolormaptool", "__cb__", id, act);

    let listbox = e.call(
        "uicontrol",
        vec![
            tool_fig.clone(),
            text("Style"),
            text("listbox"),
            text("Tag"),
            text("ColormapList"),
            text("String"),
            names_cell,
            text("Value"),
            scalar(1.0)?,
            text("Position"),
            row_vec(&[16.0, 104.0, 288.0, 240.0])?,
            text("Callback"),
            cb("select"),
        ],
        out,
    )?;
    let _ = make_uicontrol(
        e,
        &tool_fig,
        "text",
        "Evaluate Colormap:",
        "EvaluateColormapLabel",
        [16.0, 64.0, 128.0, 24.0],
        None,
        out,
    )?;
    let eval_edit = make_uicontrol(
        e,
        &tool_fig,
        "edit",
        "",
        "EvaluateColormapEdit",
        [144.0, 64.0, 160.0, 24.0],
        Some(cb("eval")),
        out,
    )?;
    let _ = make_uicontrol(
        e,
        &tool_fig,
        "pushbutton",
        "Close",
        "CloseButton",
        [224.0, 16.0, 80.0, 32.0],
        Some(cb("close")),
        out,
    )?;

    super::state_mut(e).views.colormap_tools.insert(
        id,
        ColormapToolRecord {
            tool_fig: tool_fig.clone(),
            target_fig,
            listbox,
            eval_edit,
        },
    );
    Ok(tool_fig)
}

fn colormap_cb_dispatch(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<()> {
    let id = as_scalar_f64(&args[1]).ok_or("imcolormaptool: invalid tool id")? as usize;
    let action = basic::text(e, &args[2]).ok_or("imcolormaptool: invalid callback action")?;
    prune_views_state(e);
    if !super::state(e).views.colormap_tools.contains_key(&id) {
        return Ok(());
    }
    let (tool_fig, target_fig, listbox, eval_edit) = {
        let rec = &super::state(e).views.colormap_tools[&id];
        (
            rec.tool_fig.clone(),
            rec.target_fig.clone(),
            rec.listbox.clone(),
            rec.eval_edit.clone(),
        )
    };
    match action.as_str() {
        "select" => {
            let idx = get_prop(e, &listbox, "Value", out)
                .ok()
                .and_then(|v| as_scalar_f64(&v))
                .unwrap_or(1.0) as usize;
            let items = get_prop(e, &listbox, "String", out)?;
            if let Value::Container(Array::Cell(cell)) = items
                && idx >= 1
                && idx <= cell.len()
            {
                let item = cell.get_linear(idx - 1)?;
                let item_val = Value::from((**item).clone());
                if let Some(name) = basic::text(e, &item_val) {
                    let _ = e.call("colormap", vec![target_fig, text(&name)], out)?;
                }
            }
        }
        "eval" => {
            let expr_val = get_prop(e, &eval_edit, "String", out)?;
            let expr = basic::text(e, &expr_val).unwrap_or_default();
            let expr = expr.trim();
            if expr.is_empty() {
                return Ok(());
            }
            let map = e.call("eval", vec![text(expr)], out)?;
            let _ = e.call("colormap", vec![target_fig, map], out)?;
        }
        "close" => {
            let _ = e.call("close", vec![tool_fig], out);
        }
        _ => {}
    }
    Ok(())
}
