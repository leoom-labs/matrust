//! Display queries on the graphics tree: imgca, imgcf, imhandles,
//! imattributes and imdisplayrange.
//!
//! Behaviour from the public MathWorks Image Processing Toolbox reference
//! pages (text only). Everything goes through the existing graphics calls
//! (groot, get, findobj, figure, axes, uicontrol), so it works headless and
//! sees the same objects as any script. Choices where the pages leave a
//! detail open (stated on the help pages too):
//!
//! - "Most recent image figure": the current figure when it holds an image,
//!   otherwise the first figure in get(groot, 'Children') order that does.
//!   UI figures (uifigure) are not root children here, so imgcf and imgca()
//!   do not find them; imgca(fig) and imhandles(h) do.
//! - The axes of a figure that "contains an image": the figure's CurrentAxes
//!   when it holds an image, otherwise the axes of the figure's last image
//!   in findobj order.
//! - imhandles lists the images in findobj order (axes by axes, each axes'
//!   images in reverse creation order).
//! - imattributes: the image type is truecolor for M-by-N-by-3 CData,
//!   indexed for direct CDataMapping (not logical), binary for logical, else
//!   intensity. A plain array (no image object) is truecolor, binary or
//!   intensity. Values are character vectors (num2str of the number);
//!   Minimum/Maximum ignore NaN.
//! - imdisplayrange has no pointer headless: with one image the readout shows
//!   that image's range, with several images it shows "[black white]" (the
//!   page's text for a pointer outside every image). The range is the CLim
//!   of the image's axes for an intensity image and "[]" for indexed,
//!   truecolor and binary images. The tool is a text uicontrol (String
//!   "Display range: [lo hi]") at the lower right of the parent, 160 by 24
//!   pixels; classic figures hold no uipanel here.
use super::image_basic as basic;
use super::{Engine, Execution, Value};
use crate::{Array, CellArray, GraphicsArray, GraphicsHandle, GraphicsKind, Matrix, Result};
use std::cell::RefCell;
use std::sync::{Arc, Weak, atomic::AtomicBool};

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "imgca" | "imgcf" | "imhandles" | "imattributes" | "imdisplayrange"
    )
}

/// Statement-level calls that set no `ans`.
pub fn statement(name: &str) -> bool {
    name == "imdisplayrange"
}

/// Images one query looks at (64 images per axes, 16 axes, 16 figures).
const MAX_IMAGES: usize = 64 * 16 * 16;
/// Parent links followed to find a figure.
const MAX_DEPTH: usize = 32;
/// imdisplayrange tool size in pixels (8 px grid).
const TOOL_SIZE: [f64; 2] = [160., 24.];
/// Maximum live imdisplayrange tools tracked per thread.
const MAX_DISPLAY_TOOLS: usize = 256;

#[derive(Clone)]
struct DisplayRangeRecord {
    tool: Value,
    owner: Weak<AtomicBool>,
    images: Vec<Arc<GraphicsHandle>>,
    axes: Vec<Arc<GraphicsHandle>>,
    label: String,
}

thread_local! {
    static DISPLAY_RANGE_TOOLS: RefCell<Vec<DisplayRangeRecord>> = const { RefCell::new(Vec::new()) };
}

fn is_handle_alive(e: &Engine, v: &Value) -> bool {
    one(v).is_some_and(|h| e.locate_graphics(h).is_ok())
}

fn format_display_range_label(
    e: &mut Engine,
    images: &[Arc<GraphicsHandle>],
    out: &mut Execution,
) -> Result<String> {
    let range = match images {
        [] => "[]".into(),
        [one_image] => {
            let im = wrap(e, one_image.clone())?;
            range_text(e, &im, out)?
        }
        _ => "[black white]".into(),
    };
    Ok(format!("Display range: {range}"))
}

/// Statement-completion hook: one cheap check without tools, no CData copies
/// with tools. Keep empty tools alive so replacements in the same axes attach.
pub fn refresh_display_ranges(e: &mut Engine, out: &mut Execution) -> Result<()> {
    if DISPLAY_RANGE_TOOLS.with(|cell| cell.borrow().is_empty()) {
        return Ok(());
    }
    let owner = Arc::downgrade(&e.cancel);
    let records = DISPLAY_RANGE_TOOLS.with(|cell| {
        let mut list = cell.borrow_mut();
        list.retain(|rec| {
            rec.owner.strong_count() != 0
                && (!rec.owner.ptr_eq(&owner) || is_handle_alive(e, &rec.tool))
        });
        list.iter()
            .filter(|rec| rec.owner.ptr_eq(&owner))
            .cloned()
            .collect::<Vec<_>>()
    });
    for rec in records {
        e.check_cancel()?;
        let mut live_images = Vec::new();
        for (image, axes) in rec.images.iter().zip(&rec.axes) {
            let live = if e.locate_graphics(image).is_ok() {
                Some(image.clone())
            } else if let Ok(location) = e.locate_graphics(axes) {
                let figure = e.graphics_figure(location.figure)?;
                figure
                    .all_axes()
                    .find_map(|(p, a)| (Some(p) == location.position).then_some(a))
                    .and_then(|a| {
                        a.extras
                            .images
                            .iter()
                            .max_by_key(|im| im.identity.creation_order())
                            .map(|im| {
                                Arc::new(GraphicsHandle::axes_object(
                                    &figure.identity,
                                    &axes.object,
                                    &im.identity,
                                    GraphicsKind::Image,
                                ))
                            })
                    })
            } else {
                None
            };
            if let Some(image) = live
                && !live_images
                    .iter()
                    .any(|h: &Arc<GraphicsHandle>| h.same_object(&image))
            {
                live_images.push(image);
            }
        }
        let label = format_display_range_label(e, &live_images, out)?;
        if label != rec.label {
            e.call(
                "set",
                vec![rec.tool.clone(), text("String"), text(&label)],
                out,
            )?;
            DISPLAY_RANGE_TOOLS.with(|cell| {
                if let Some(record) = cell.borrow_mut().iter_mut().find(|r| {
                    one(&r.tool)
                        .zip(one(&rec.tool))
                        .is_some_and(|(a, b)| a.same_object(b))
                }) {
                    record.label = label;
                }
            });
        }
    }
    Ok(())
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
    let value = match name {
        "imgcf" => {
            refresh_display_ranges(e, out)?;
            imgcf(e, a, out)?
        }
        "imgca" => {
            refresh_display_ranges(e, out)?;
            imgca(e, a, out)?
        }
        "imhandles" => {
            refresh_display_ranges(e, out)?;
            imhandles(e, a, out)?
        }
        "imattributes" => {
            refresh_display_ranges(e, out)?;
            imattributes(e, a, out)?
        }
        _ => {
            let tool = imdisplayrange(e, a, out)?;
            if count == 0 {
                return Ok(Vec::new());
            }
            tool
        }
    };
    Ok(vec![value])
}

// ----------------------------------------------------------------- helpers

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn empty() -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(0, 0, Vec::new())?))
}

fn scalar(x: f64) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(1, 1, vec![x])?))
}

fn wrap(e: &Engine, h: Arc<GraphicsHandle>) -> Result<Value> {
    Ok(Value::Container(
        GraphicsArray::from_shared(1, 1, vec![h], &e.cancel)?.into(),
    ))
}

/// The handles of a graphics value (none for anything else).
fn handles_of(v: &Value) -> Result<Vec<Arc<GraphicsHandle>>> {
    match v {
        Value::Container(Array::Graphics(g)) => {
            if g.len() > MAX_IMAGES {
                return Err(format!("more than {MAX_IMAGES} graphics objects"));
            }
            (0..g.len()).map(|i| g.get_linear(i).cloned()).collect()
        }
        _ => Ok(Vec::new()),
    }
}

/// A scalar graphics handle.
fn one(v: &Value) -> Option<&GraphicsHandle> {
    super::graphics_handles::handle(v).ok()
}

fn get(e: &mut Engine, v: &Value, property: &str, out: &mut Execution) -> Result<Value> {
    e.call("get", vec![v.clone(), text(property)], out)
}

fn type_of(e: &mut Engine, v: &Value, out: &mut Execution) -> Result<String> {
    let t = get(e, v, "Type", out)?;
    Ok(basic::text(e, &t).unwrap_or_default().to_ascii_lowercase())
}

/// Figure or UI figure.
fn is_figure(e: &mut Engine, v: &Value, out: &mut Execution) -> Result<bool> {
    Ok(match one(v).map(GraphicsHandle::kind) {
        Some(GraphicsKind::Figure) => true,
        Some(GraphicsKind::UiComponent) => type_of(e, v, out)? == "figure",
        _ => false,
    })
}

/// The image objects under `v` (itself when it is one).
fn images_in(e: &mut Engine, v: &Value, out: &mut Execution) -> Result<Vec<Arc<GraphicsHandle>>> {
    if let Some(h) = one(v)
        && h.kind() == GraphicsKind::Image
    {
        return Ok(vec![Arc::new(h.clone())]);
    }
    let found = e.call("findobj", vec![v.clone(), text("Type"), text("image")], out)?;
    handles_of(&found)
}

/// Open figures, the current one first, then get(groot, 'Children') order.
fn figures(e: &mut Engine, out: &mut Execution) -> Result<Vec<Arc<GraphicsHandle>>> {
    let root = e.call("groot", Vec::new(), out)?;
    let mut list = handles_of(&get(e, &root, "CurrentFigure", out)?)?;
    for h in handles_of(&get(e, &root, "Children", out)?)? {
        if !list.iter().any(|f| f.same_object(&h)) {
            list.push(h);
        }
    }
    Ok(list)
}

fn current_figure(e: &mut Engine, out: &mut Execution) -> Result<Option<Value>> {
    let root = e.call("groot", Vec::new(), out)?;
    let current = get(e, &root, "CurrentFigure", out)?;
    handles_of(&current)?
        .into_iter()
        .next()
        .map(|h| wrap(e, h))
        .transpose()
}

/// The most recent figure that holds an image.
fn image_figure(e: &mut Engine, out: &mut Execution) -> Result<Option<Value>> {
    for f in figures(e, out)? {
        let f = wrap(e, f)?;
        if !images_in(e, &f, out)?.is_empty() {
            return Ok(Some(f));
        }
    }
    Ok(None)
}

/// The axes of `fig` that holds an image, and that image (the last one of
/// those axes), or None when the figure holds no image.
fn image_axes(e: &mut Engine, fig: &Value, out: &mut Execution) -> Result<Option<(Value, Value)>> {
    let images = images_in(e, fig, out)?;
    let mut parents = Vec::with_capacity(images.len());
    for im in &images {
        let im = wrap(e, im.clone())?;
        let parent = get(e, &im, "Parent", out)?;
        parents.push((parent, im));
    }
    // UI figures have no CurrentAxes property: no preference there.
    let current = get(e, fig, "CurrentAxes", out)
        .ok()
        .and_then(|v| one(&v).cloned());
    if let Some(current) = current
        && let Some((axes, im)) = parents
            .iter()
            .find(|(p, _)| one(p).is_some_and(|p| p.same_object(&current)))
    {
        return Ok(Some((axes.clone(), im.clone())));
    }
    let last_axes = parents.last().and_then(|(p, _)| one(p)).cloned();
    Ok(parents.into_iter().find(|(p, _)| {
        last_axes
            .as_ref()
            .is_some_and(|a| one(p).is_some_and(|p| p.same_object(a)))
    }))
}

/// The figure that is `v` or an ancestor of it.
fn figure_of(e: &mut Engine, v: &Value, out: &mut Execution) -> Result<Value> {
    let mut v = v.clone();
    for _ in 0..MAX_DEPTH {
        if type_of(e, &v, out)? == "figure" {
            return Ok(v);
        }
        v = get(e, &v, "Parent", out)?;
        if one(&v).is_none() {
            break;
        }
    }
    Err("the object has no figure ancestor".into())
}

fn num2str(e: &mut Engine, x: f64, out: &mut Execution) -> Result<String> {
    let s = e.call("num2str", vec![scalar(x)?], out)?;
    Ok(basic::text(e, &s).unwrap_or_default())
}

// ------------------------------------------------------------ imgcf, imgca

/// `fig = imgcf`: the most recent figure holding an image; a new figure
/// when none does (reference page).
fn imgcf(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    if !a.is_empty() {
        return Err("imgcf: too many input arguments".into());
    }
    match image_figure(e, out)? {
        Some(f) => Ok(f),
        None => e.call("figure", Vec::new(), out),
    }
}

/// `ax = imgca` / `ax = imgca(fig)`: the current axes holding an image. With
/// no figure holding one, imgca creates new axes (reference page) and
/// imgca(fig) returns [].
fn imgca(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    match a {
        [] => {
            if let Some(f) = image_figure(e, out)?
                && let Some((axes, _)) = image_axes(e, &f, out)?
            {
                return Ok(axes);
            }
            e.call("axes", Vec::new(), out)
        }
        [fig] => {
            if !is_figure(e, fig, out)? {
                return Err("imgca: fig must be a figure handle".into());
            }
            match image_axes(e, fig, out)? {
                Some((axes, _)) => Ok(axes),
                None => empty(),
            }
        }
        _ => Err("imgca: too many input arguments".into()),
    }
}

// ---------------------------------------------------------------- imhandles

/// `himage = imhandles(hparent)`: the images whose ancestor is hparent (a
/// figure, axes, uipanel or image), as a column.
fn imhandles(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    let [h] = a else {
        return Err(if a.is_empty() {
            "imhandles: not enough input arguments".into()
        } else {
            "imhandles: too many input arguments".into()
        });
    };
    let bad = || "imhandles: hparent must be a figure, axes, uipanel or image handle".to_string();
    let kind = one(h).map(GraphicsHandle::kind).ok_or_else(bad)?;
    let fine = match kind {
        GraphicsKind::Figure | GraphicsKind::Axes | GraphicsKind::Image => true,
        GraphicsKind::UiComponent => matches!(type_of(e, h, out)?.as_str(), "figure" | "uipanel"),
        _ => false,
    };
    if !fine {
        return Err(bad());
    }
    if kind == GraphicsKind::Image {
        return Ok(h.clone());
    }
    let images = images_in(e, h, out)?;
    if images.is_empty() {
        return Ok(Value::Container(
            GraphicsArray::empty_typed(0, 1, "matlab.graphics.GraphicsPlaceholder", &e.cancel)?
                .into(),
        ));
    }
    Ok(Value::Container(
        GraphicsArray::from_shared(images.len(), 1, images, &e.cancel)?.into(),
    ))
}

// ------------------------------------------------------------- imattributes

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImageType {
    Intensity,
    Truecolor,
    Binary,
    Indexed,
}

impl ImageType {
    fn name(self) -> &'static str {
        match self {
            Self::Intensity => "intensity",
            Self::Truecolor => "truecolor",
            Self::Binary => "binary",
            Self::Indexed => "indexed",
        }
    }
}

/// The size, class name and type of image data; `direct`: CDataMapping
/// 'direct'.
fn describe(
    e: &mut Engine,
    who: &str,
    cdata: &Value,
    direct: bool,
    out: &mut Execution,
) -> Result<([usize; 2], String, ImageType)> {
    let bad = || format!("{who}: expected an image object or a 2-D or M-by-N-by-3 image array");
    if !matches!(
        cdata,
        Value::Matrix(_)
            | Value::Logical(_)
            | Value::Container(Array::Numeric(_) | Array::Logical(_) | Array::Typed(_))
    ) {
        return Err(bad());
    }
    let dims = cdata.dims().into_owned();
    let truecolor = match dims.as_slice() {
        [_, _] | [_, _, 1] => false,
        [_, _, 3] => true,
        _ => return Err(bad()),
    };
    let class = e.call("class", vec![cdata.clone()], out)?;
    let class = basic::text(e, &class).unwrap_or_default();
    let kind = if truecolor {
        ImageType::Truecolor
    } else if class == "logical" {
        ImageType::Binary
    } else if direct {
        ImageType::Indexed
    } else {
        ImageType::Intensity
    };
    Ok(([dims[0], dims[1]], class, kind))
}

/// Smallest and largest non-NaN value (NaN when there is none).
fn extremes(e: &Engine, who: &str, cdata: &Value) -> Result<(f64, f64)> {
    let values = basic::numbers(cdata).ok_or_else(|| format!("{who}: expected real image data"))?;
    let mut lo = f64::NAN;
    let mut hi = f64::NAN;
    for (i, &v) in values.iter().enumerate() {
        basic::poll(e, i)?;
        if !v.is_nan() {
            lo = if lo.is_nan() { v } else { lo.min(v) };
            hi = if hi.is_nan() { v } else { hi.max(v) };
        }
    }
    Ok((lo, hi))
}

/// CData and whether its mapping is direct, of an image object.
fn image_data(e: &mut Engine, im: &Value, out: &mut Execution) -> Result<(Value, bool)> {
    let cdata = get(e, im, "CData", out)?;
    let mapping = get(e, im, "CDataMapping", out)?;
    let direct = basic::text(e, &mapping).is_some_and(|m| m.eq_ignore_ascii_case("direct"));
    Ok((cdata, direct))
}

/// `attrs = imattributes`, `imattributes(img)` (image object) or
/// `imattributes(I)` (image array).
fn imattributes(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    const WHO: &str = "imattributes";
    let (cdata, direct) = match a {
        [] => {
            let Some(fig) = current_figure(e, out)? else {
                return empty();
            };
            let Some((_, im)) = image_axes(e, &fig, out)? else {
                return empty();
            };
            image_data(e, &im, out)?
        }
        [v] => match one(v).map(GraphicsHandle::kind) {
            Some(GraphicsKind::Image) => image_data(e, v, out)?,
            Some(_) => return Err(format!("{WHO}: img must be an image object")),
            None => (v.clone(), false),
        },
        _ => return Err(format!("{WHO}: too many input arguments")),
    };
    let ([rows, cols], class, kind) = describe(e, WHO, &cdata, direct, out)?;
    let mut rows_out: Vec<(&str, String)> = vec![
        ("Width (columns)", cols.to_string()),
        ("Height (rows)", rows.to_string()),
        ("Class", class),
        ("Image type", kind.name().to_string()),
    ];
    if matches!(kind, ImageType::Intensity | ImageType::Indexed) {
        let (lo, hi) = extremes(e, WHO, &cdata)?;
        let (lo, hi) = if values_empty(&cdata) {
            (String::new(), String::new())
        } else {
            (num2str(e, lo, out)?, num2str(e, hi, out)?)
        };
        rows_out.push(("Minimum intensity", lo));
        rows_out.push(("Maximum intensity", hi));
    }
    let n = rows_out.len();
    let mut cells = Vec::with_capacity(2 * n);
    for column in 0..2 {
        for (name, value) in &rows_out {
            let s = if column == 0 { *name } else { value.as_str() };
            cells.push(Arc::new(Array::Character(crate::CharacterRow::from_text(
                s, &e.cancel,
            )?)));
        }
    }
    Ok(Value::Container(Array::Cell(CellArray::from_shared(
        n, 2, cells, &e.cancel,
    )?)))
}

fn values_empty(v: &Value) -> bool {
    v.dims().contains(&0)
}

// ----------------------------------------------------------- imdisplayrange

/// The display range text of one image: "[lo hi]" from its axes' CLim for
/// an intensity image, "[]" otherwise.
fn range_text(e: &mut Engine, im: &Value, out: &mut Execution) -> Result<String> {
    let h = one(im).ok_or("imdisplayrange: expected an image handle")?;
    let location = e.locate_graphics(h)?;
    let figure = e.graphics_figure(location.figure)?;
    let axes = figure
        .all_axes()
        .find_map(|(p, a)| (Some(p) == location.position).then_some(a))
        .ok_or("Graphics axes is no longer live")?;
    let image = axes
        .extras
        .images
        .iter()
        .find(|image| image.identity.same_object(&h.object))
        .ok_or("Image is no longer live")?;
    // Inspect metadata in shared storage, rather than reconstructing CData
    // and its class through interpreter calls at every statement boundary.
    if image.mapping != crate::plot::ImageMapping::Scaled
        || image.data_class == crate::plot::ImageDataClass::Logical
    {
        return Ok("[]".into());
    }
    let [lo, hi] = axes.color_limits();
    Ok(format!(
        "[{} {}]",
        num2str(e, lo, out)?,
        num2str(e, hi, out)?
    ))
}

/// `imdisplayrange`, `imdisplayrange(h)`, `imdisplayrange(hParent, hImage)`,
/// `hTool = imdisplayrange(...)`.
fn imdisplayrange(e: &mut Engine, a: &[Value], out: &mut Execution) -> Result<Value> {
    const WHO: &str = "imdisplayrange";
    let no_image = || format!("{WHO}: the figure or axes must contain an image");
    let (parent, images) = match a {
        [] => {
            let Some(fig) = current_figure(e, out)? else {
                return Err(format!("{WHO}: there is no current figure with an image"));
            };
            let images = images_in(e, &fig, out)?;
            if images.is_empty() {
                return Err(no_image());
            }
            (fig, images)
        }
        [h] => {
            let kind = one(h).map(GraphicsHandle::kind);
            let figure = is_figure(e, h, out)?;
            if !figure && !matches!(kind, Some(GraphicsKind::Axes | GraphicsKind::Image)) {
                return Err(format!("{WHO}: h must be a figure, axes or image handle"));
            }
            let images = images_in(e, h, out)?;
            if images.is_empty() {
                return Err(no_image());
            }
            let parent = if figure {
                h.clone()
            } else {
                figure_of(e, h, out).map_err(|m| format!("{WHO}: {m}"))?
            };
            (parent, images)
        }
        [p, im] => {
            let container = is_figure(e, p, out)?
                || (one(p).is_some_and(|h| h.kind() == GraphicsKind::UiComponent)
                    && type_of(e, p, out)? == "uipanel");
            if !container {
                return Err(format!("{WHO}: hParent must be a figure or panel handle"));
            }
            let images = handles_of(im)?;
            if images.is_empty() || images.iter().any(|h| h.kind() != GraphicsKind::Image) {
                return Err(format!("{WHO}: hImage must be image objects"));
            }
            (p.clone(), images)
        }
        _ => return Err(format!("{WHO}: too many input arguments")),
    };
    let axes = images
        .iter()
        .map(|image| {
            let im = wrap(e, image.clone())?;
            let parent = get(e, &im, "Parent", out)?;
            one(&parent)
                .cloned()
                .map(Arc::new)
                .ok_or_else(|| "Image axes is no longer live".into())
        })
        .collect::<Result<Vec<_>>>()?;
    let label = format_display_range_label(e, &images, out)?;
    // Lower-right corner of the parent.
    let width = get(e, &parent, "Position", out)
        .ok()
        .and_then(|p| basic::numbers(&p))
        .and_then(|p| p.get(2).copied())
        .filter(|w| w.is_finite());
    let x = width.map_or(1., |w| (w - TOOL_SIZE[0] + 1.).max(1.));
    let position = Value::Matrix(Matrix::from_column_vec(
        1,
        4,
        vec![x, 1., TOOL_SIZE[0], TOOL_SIZE[1]],
    )?);
    let tool = e.call(
        "uicontrol",
        vec![
            parent,
            text("Style"),
            text("text"),
            text("String"),
            text(&label),
            text("Units"),
            text("pixels"),
            text("Position"),
            position,
        ],
        out,
    )?;
    let owner = Arc::downgrade(&e.cancel);
    DISPLAY_RANGE_TOOLS.with(|cell| {
        let mut list = cell.borrow_mut();
        list.retain(|rec| {
            rec.owner.strong_count() != 0
                && (!rec.owner.ptr_eq(&owner) || is_handle_alive(e, &rec.tool))
        });
        if list.len() < MAX_DISPLAY_TOOLS {
            list.push(DisplayRangeRecord {
                tool: tool.clone(),
                owner,
                images,
                axes,
                label,
            });
        }
    });
    Ok(tool)
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `image_display_query` of
/// `family_registry::OUTPUTS_RUN_8`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, image_display_query, profiler};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && image_display_query::handles(name)
        && !engine.contains_array(name)
        && engine.resolve_function(name)?.is_none()
    {
        let values = engine.function_arguments(args, None, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            image_display_query::call(engine, name, &values, count, out)
        })?;
        engine.charge_function_outputs(&outputs)?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
