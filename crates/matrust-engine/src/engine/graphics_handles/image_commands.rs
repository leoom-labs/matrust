//! `image`, `imagesc` and `imshow`, and the image object's properties.
//!
//! An image is an axes-owned [`ImageObject`] (src/plot/image.rs) holding raw
//! colour data; renderers resolve it through the axes colormap and CLim, so a
//! later `colormap`/`clim` recolours it. Semantics follow the MATLAB/Octave
//! documentation: `image` maps doubles directly onto 1-based colormap rows and
//! integers onto 0-based rows, M-by-N-by-3 arrays are truecolor, `imagesc`
//! scales through CLim (set to the data range or the given limits), and
//! `imshow` shows intensity images in gray(256) over the class range (or a
//! DisplayRange), keeps one data unit square (`axis image`) and hides the axes.
//! On axes that are not held, all three replace the plot, show the 2-D view
//! and reverse the y direction (`axis ij`).
use super::{Engine, Execution, Value};
use crate::engine::app_launchers::{ImageLaunch, ImageSource, Magnification};
use crate::engine::hooks::{ImageBuffer, hooks};
use crate::plot::{Axes, Figure, ImageDataClass, ImageMapping, ImageObject, colormap};
use crate::{Array, GraphicsArray, GraphicsHandle, GraphicsKind, Matrix, NumericClass, Result};
use std::sync::Arc;

/// Range of an intensity image's class (MATLAB `getrangefromclass`).
fn class_range(kind: ImageDataClass) -> [f64; 2] {
    match kind {
        ImageDataClass::Typed(NumericClass::Uint8) => [0., 255.],
        ImageDataClass::Typed(NumericClass::Uint16) => [0., 65535.],
        ImageDataClass::Typed(NumericClass::Int16) => [-32768., 32767.],
        ImageDataClass::Typed(NumericClass::Int8) => [-128., 127.],
        ImageDataClass::Typed(NumericClass::Uint32) => [0., 4294967295.],
        ImageDataClass::Typed(NumericClass::Int32) => [-2147483648., 2147483647.],
        // intmin/intmax as f64. 2^63-1 and 2^64-1 round to 2^63 and 2^64.
        ImageDataClass::Typed(c @ (NumericClass::Int64 | NumericClass::Uint64)) => {
            [c.min() as f64, c.max() as f64]
        }
        _ => [0., 1.],
    }
}

fn numbers(value: &Value, what: &str) -> Result<Vec<f64>> {
    match value {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => Ok(m.data().to_vec()),
        Value::Logical(l) | Value::Container(Array::Logical(l)) => {
            Ok(l.data().iter().map(|&b| f64::from(b)).collect())
        }
        Value::Container(Array::Typed(t)) => t
            .to_f64_vec()
            .map_err(|_| format!("{what} must be numeric")),
        _ => Err(format!("{what} must be numeric")),
    }
}

fn limits_of(value: &Value, what: &str) -> Result<[f64; 2]> {
    match numbers(value, what)?.as_slice() {
        [a, b] if a.is_finite() && b.is_finite() && a < b => Ok([*a, *b]),
        _ => Err(format!("{what} must be two finite increasing values")),
    }
}

/// XData/YData from a vector: its first and last element.
fn span_of(value: &Value, what: &str) -> Result<[f64; 2]> {
    match numbers(value, what)?.as_slice() {
        [a] if a.is_finite() => Ok([*a, *a]),
        [a, .., b] if a.is_finite() && b.is_finite() => Ok([*a, *b]),
        _ => Err(format!("{what} must be a nonempty finite vector")),
    }
}

/// Builds an image from CData. `scaled` selects CDataMapping 'scaled' for
/// one-plane data; three planes are always truecolor.
fn image_object(
    e: &Engine,
    name: &str,
    value: &Value,
    scaled: bool,
) -> Result<(ImageObject, ImageDataClass)> {
    let dense = crate::engine::sparse_fns::densify(e, name, value.clone())?;
    let img = (hooks().graphics_fam_c.image_decode)(e, name, &dense)?;
    let zero_based = !matches!(
        img.class,
        ImageDataClass::Double | ImageDataClass::Typed(NumericClass::Single)
    );
    let mapping = match (img.c, img.class) {
        (3, kind) => ImageMapping::TrueColor {
            full_scale: match kind {
                ImageDataClass::Typed(NumericClass::Uint8) => 255.,
                ImageDataClass::Typed(NumericClass::Uint16) => 65535.,
                _ => 1.,
            },
        },
        (1, _) if scaled => ImageMapping::Scaled,
        (1, _) => ImageMapping::Direct { zero_based },
        _ => return Err(format!("{name}: CData must be M-by-N or M-by-N-by-3")),
    };
    let mut object = ImageObject::new(img.h, img.w, Arc::from(img.data), mapping);
    object.data_class = img.class;
    object.direct_zero_based = zero_based;
    object.validate().map_err(|err| format!("{name}: {err}"))?;
    Ok((object, img.class))
}

fn is_text(value: &Value) -> bool {
    matches!(value, Value::Text(_)) || matches!(value, Value::Container(Array::Str(_)))
}

impl Engine {
    pub fn image_draw(&mut self, name: &str, args: &[Value], out: &mut Execution) -> Result<Value> {
        let positional = args.iter().position(is_text).unwrap_or(args.len());
        let (lead, pairs) = args.split_at(positional);
        // imshow(filename, ...) reads the file first.
        let (lead, pairs): (Vec<Value>, &[Value]) =
            if name == "imshow" && lead.is_empty() && !pairs.is_empty() {
                let file = pairs[0].clone();
                let mut rest = &pairs[1..];
                let mut lead = vec![self.call("imread", vec![file], out)?];
                while let Some(v) = rest.first().filter(|v| !is_text(v)) {
                    lead.push(v.clone());
                    rest = &rest[1..];
                }
                (lead, rest)
            } else {
                (lead.to_vec(), pairs)
            };
        if !pairs.len().is_multiple_of(2) {
            return Err(format!("{name}: name-value arguments must come in pairs"));
        }
        let mut parent_axes: Option<GraphicsHandle> = None;
        let mut remaining_pairs: Vec<Value> = Vec::with_capacity(pairs.len());
        for pair in pairs.chunks(2) {
            let key = super::text(&pair[0])?.to_ascii_lowercase();
            if key == "parent" {
                let h = match &pair[1] {
                    Value::Container(Array::Graphics(g)) => g
                        .scalar_handle()
                        .ok()
                        .filter(|h| h.kind() == GraphicsKind::Axes)
                        .cloned(),
                    _ => None,
                };
                parent_axes =
                    Some(h.ok_or_else(|| format!("{name}: Parent must be an axes handle"))?);
            } else {
                remaining_pairs.push(pair[0].clone());
                remaining_pairs.push(pair[1].clone());
            }
        }
        if let Some(ax) = parent_axes {
            let mut stripped = lead;
            stripped.extend(remaining_pairs);
            return self.with_axes(&ax, |e| e.image_draw(name, &stripped, out));
        }
        let mut x_data = None;
        let mut y_data = None;
        let mut mapping_name: Option<bool> = None;
        let mut visible = None;
        let mut display_range: Option<Option<[f64; 2]>> = None;
        let mut map_arg: Option<Vec<[f64; 3]>> = None;
        let mut border_tight: Option<bool> = None;
        let mut initial_mag: Option<Option<f64>> = None;
        for pair in pairs.chunks(2) {
            let key = super::text(&pair[0])?.to_ascii_lowercase();
            match key.as_str() {
                "xdata" => x_data = Some(span_of(&pair[1], "XData")?),
                "ydata" => y_data = Some(span_of(&pair[1], "YData")?),
                "visible" => {
                    visible = Some(match super::text(&pair[1])?.to_ascii_lowercase().as_str() {
                        "on" => true,
                        "off" => false,
                        _ => return Err("Visible must be 'on' or 'off'".into()),
                    });
                }
                "cdatamapping" if name != "imshow" => {
                    mapping_name =
                        Some(match super::text(&pair[1])?.to_ascii_lowercase().as_str() {
                            "scaled" => true,
                            "direct" => false,
                            _ => return Err("CDataMapping must be 'scaled' or 'direct'".into()),
                        })
                }
                "displayrange" if name == "imshow" => {
                    display_range = Some(display_range_of(&pair[1], "DisplayRange")?)
                }
                "colormap" if name == "imshow" => map_arg = Some(colormap_rows(&pair[1])?),
                "border" if name == "imshow" => {
                    border_tight =
                        Some(match super::text(&pair[1])?.to_ascii_lowercase().as_str() {
                            "tight" => true,
                            "loose" => false,
                            _ => return Err("imshow: Border must be 'loose' or 'tight'".into()),
                        });
                }
                "initialmagnification" if name == "imshow" => {
                    initial_mag = Some(match magnification_of(name, &pair[1], false)? {
                        Magnification::Percent(pct) => Some(pct),
                        _ => None,
                    });
                }
                "interpolation" | "reduce" if name == "imshow" => {}
                other => {
                    return Err(format!(
                        "{name}: unsupported property '{other}' (supported: XData, YData{})",
                        if name == "imshow" {
                            ", DisplayRange, Colormap, InitialMagnification, Border, Parent"
                        } else {
                            ", CDataMapping, Parent"
                        }
                    ));
                }
            }
        }
        let mut clim: Option<[f64; 2]> = None;
        let (cdata, xy) = match (name, lead.as_slice()) {
            (_, [c]) => (c, None),
            ("imagesc", [c, lim]) => {
                clim = Some(limits_of(lim, "imagesc color limits")?);
                (c, None)
            }
            ("imshow", [c, second]) => {
                match positional_second(c, second, "imshow display range")? {
                    Second::Map(map) => map_arg = Some(map),
                    Second::Range(range) => display_range = Some(range),
                }
                (c, None)
            }
            ("image" | "imagesc", [x, y, c]) => (c, Some((x, y))),
            ("imagesc", [x, y, c, lim]) => {
                clim = Some(limits_of(lim, "imagesc color limits")?);
                (c, Some((x, y)))
            }
            _ => {
                return Err(match name {
                    "image" => "Use image(C), image(x, y, C) or Name,Value pairs".into(),
                    "imagesc" => "Use imagesc(C), imagesc(x, y, C) or imagesc(..., clims)".into(),
                    _ => "Use imshow(I), imshow(I, [low high]), imshow(X, map) or imshow(filename)"
                        .into(),
                });
            }
        };
        let indexed = map_arg.is_some() && name == "imshow";
        let scaled = match name {
            "imagesc" => true,
            "imshow" => !indexed,
            _ => mapping_name.unwrap_or(false),
        };
        let (mut object, kind) = image_object(self, name, cdata, scaled)?;
        if let Some((x, y)) = xy {
            object.x = span_of(x, "x")?;
            object.y = span_of(y, "y")?;
        }
        if let Some(x) = x_data {
            object.x = x;
        }
        if let Some(y) = y_data {
            object.y = y;
        }
        let command_mapping = object.mapping;
        let truecolor = matches!(command_mapping, ImageMapping::TrueColor { .. });
        let held = self.figure.as_ref().is_some_and(|f| f.hold);
        let previous = self.figure.clone();
        let mut figure: Figure = self.surface_target();
        super::plot_carry_over(previous.as_ref(), &mut figure, &mut [])?;
        let axes_defaults = self.graphics_plot_axes_defaults(&mut figure)?;
        self.apply_image_defaults(&mut object, &figure.identity)?;
        if let Some(visible) = visible {
            object.visible = visible;
        }
        if matches!(name, "imagesc" | "imshow") || mapping_name.is_some() {
            object.mapping = command_mapping;
        } else if let (ImageMapping::Direct { zero_based }, ImageMapping::Direct { .. }) =
            (command_mapping, object.mapping)
        {
            object.mapping = ImageMapping::Direct { zero_based };
        }
        let axes: &mut Axes = &mut figure.axes;
        if !held {
            axes.view = Axes::default().view;
            axes.extras.y_reversed = true;
            // Octave 10.3 __img__: a replacing image/imagesc puts grid and ticks on top.
            axes.extras.layer = crate::plot::AxesLayer::Top;
        }
        let token = GraphicsHandle::axes_object(
            &figure.identity,
            &axes.identity,
            &object.identity,
            GraphicsKind::Image,
        );
        let data_range = object.value_range();
        let scaled = object.mapping == ImageMapping::Scaled;
        let (img_rows, img_cols) = (object.rows, object.cols);
        axes.extras.images.push(object);
        match name {
            // image(..., 'CDataMapping', 'scaled') also sets automatic limits.
            "imagesc" | "image" if name == "imagesc" || scaled => {
                let range = clim.or_else(|| {
                    let mut range: Option<[f64; 2]> = None;
                    for image in axes
                        .extras
                        .images
                        .iter()
                        .filter(|i| i.mapping == ImageMapping::Scaled)
                    {
                        if let Some(r) = image.value_range() {
                            range = Some(range.map_or(r, |a| [a[0].min(r[0]), a[1].max(r[1])]));
                        }
                    }
                    range
                });
                axes.extras.clim = Some(match range {
                    Some([a, b]) if a < b => [a, b],
                    Some([a, _]) => [a - 1., a + 1.],
                    None => [0., 1.],
                });
            }
            "imshow" => {
                if indexed {
                    axes.extras.colormap = map_arg.map(Arc::new);
                } else if !truecolor {
                    let range = match display_range {
                        Some(Some(r)) => r,
                        Some(None) => match data_range {
                            Some([a, b]) if a < b => [a, b],
                            _ => class_range(kind),
                        },
                        None => class_range(kind),
                    };
                    axes.extras.clim = Some(range);
                    axes.extras.colormap = Some(Arc::new(match map_arg {
                        Some(map) => map,
                        None => colormap::named("gray", 256)?.unwrap_or_default(),
                    }));
                }
                axes.extras.equal_aspect = true;
                axes.extras.axis_off = true;
                if !held {
                    let tight = border_tight
                        .unwrap_or_else(|| (hooks().graphics_fam_c.ipt_imshow_border_tight)(self));
                    let mag = initial_mag.unwrap_or_else(|| {
                        (hooks().graphics_fam_c.ipt_imshow_initial_magnification)(self)
                    });
                    // Axes placed by subplot/axes Position keep the figure size: imshow
                    // ignores InitialMagnification there and fits the image.
                    let placed = figure.layout.as_ref().is_some_and(|l| {
                        l.tiled.is_some()
                            || !l.others.is_empty()
                            || l.active.normalized_plot_box() != Some([0., 0., 1., 1.])
                    });
                    if tight {
                        figure.reposition_axes([0., 0., 1., 1.])?;
                    } else if figure.layout.as_ref().is_some_and(|l| {
                        l.tiled.is_none()
                            && l.others.is_empty()
                            && l.active.normalized_plot_box() == Some([0., 0., 1., 1.])
                    }) {
                        figure.layout = None;
                        figure.axes.placement = None;
                    }
                    // A tiny image (under 32 px at this magnification) would shrink the
                    // figure to an unusable window: keep the current size, as 'fit' does.
                    let tiny = |pct: f64| (img_cols.min(img_rows) as f64) * pct / 100. < 32.;
                    if let Some(pct) = mag.filter(|&pct| !placed && !tiny(pct)) {
                        let norm = figure
                            .normalized_axes_positions()
                            .into_iter()
                            .find(|(p, _)| *p == figure.active_position())
                            .map_or([0., 0., 1., 1.], |(_, r)| r);
                        let scale = pct / 100.;
                        figure.position[2] =
                            ((img_cols as f64) * scale / norm[2].max(1e-6)).max(1.);
                        figure.position[3] =
                            ((img_rows as f64) * scale / norm[3].max(1e-6)).max(1.);
                    }
                }
            }
            _ => {}
        }
        figure.prepare_legend_layout()?;
        figure.validate()?;
        self.check_cancel()?;
        self.graphics_finish_axes_defaults(&figure, axes_defaults);
        self.figure = Some(figure);
        Ok(Value::Container(
            GraphicsArray::scalar(token, &self.cancel)?.into(),
        ))
    }
}

/// DisplayRange value: `[]` (None, meaning the data range) or `[low high]`.
fn display_range_of(value: &Value, what: &str) -> Result<Option<[f64; 2]>> {
    Ok(match numbers(value, what)?.as_slice() {
        [] => None,
        _ => Some(limits_of(value, what)?),
    })
}

/// The second positional input of imshow/imtool: a colormap or a display range.
enum Second {
    Map(Vec<[f64; 3]>),
    Range(Option<[f64; 2]>),
}

fn positional_second(image: &Value, second: &Value, what: &str) -> Result<Second> {
    let dims = second.dims();
    Ok(
        if dims.len() == 2
            && dims[1] == 3
            && dims[0] > 0
            && !(dims[0] == 1 && image.dims().len() > 2)
        {
            Second::Map(colormap_rows(second)?)
        } else {
            Second::Range(display_range_of(second, what)?)
        },
    )
}

/// InitialMagnification: a positive percent, 'fit', and for imtool also 'adaptive'.
fn magnification_of(name: &str, value: &Value, adaptive: bool) -> Result<Magnification> {
    let error = || {
        format!(
            "{name}: InitialMagnification must be {}'fit' or a positive finite scalar",
            if adaptive { "'adaptive', " } else { "" }
        )
    };
    if is_text(value) {
        let text = super::text(value)?;
        return if text.eq_ignore_ascii_case("fit") {
            Ok(Magnification::Fit)
        } else if adaptive && text.eq_ignore_ascii_case("adaptive") {
            Ok(Magnification::Adaptive)
        } else {
            Err(error())
        };
    }
    match numbers(value, "InitialMagnification")?.as_slice() {
        [v] if v.is_finite() && *v > 0. => Ok(Magnification::Percent(*v)),
        _ => Err(error()),
    }
}

/// An m-by-3 double colormap array from checked rows.
fn map_array(rows: &[[f64; 3]]) -> Result<Array> {
    let m = rows.len();
    let data: Vec<f64> = (0..3)
        .flat_map(|c| rows.iter().map(move |r| r[c]))
        .collect();
    Ok(Array::Numeric(Matrix::from_column_slice(m, 3, &data)?))
}

/// The image classes and shapes the Image Viewer shows.
fn viewer_image(name: &str, a: &Array) -> Result<[usize; 3]> {
    let dims = a.dims();
    let planes = dims.get(2).copied().unwrap_or(1);
    if !matches!(a, Array::Numeric(_) | Array::Logical(_) | Array::Typed(_))
        || !matches!(
            a.class(),
            "uint8" | "uint16" | "double" | "single" | "logical"
        )
        || a.is_complex()
        || a.is_empty()
        || dims.len() > 3
        || !matches!(planes, 1 | 3)
    {
        return Err(image_error(name));
    }
    Ok([dims[0], dims[1], planes])
}

fn image_error(name: &str) -> String {
    format!(
        "{name}: expected a real M-by-N or M-by-N-by-3 uint8, uint16, single, double or logical image"
    )
}

/// Smallest and largest non-NaN value (imtool(I,[]) uses [min(I(:)) max(I(:))]).
fn data_range(a: &Array) -> Option<[f64; 2]> {
    let mut range: Option<[f64; 2]> = None;
    let mut add = |v: f64| {
        if !v.is_nan() {
            range = Some(range.map_or([v, v], |[lo, hi]| [lo.min(v), hi.max(v)]));
        }
    };
    match a {
        Array::Numeric(m) => m.data().iter().copied().for_each(&mut add),
        Array::Logical(m) => m.data().iter().for_each(|v| add(f64::from(*v))),
        Array::Typed(m) => (0..m.len()).for_each(|i| add(m.real(i))),
        _ => {}
    }
    range
}

fn image_kind(a: &Array) -> ImageDataClass {
    match a {
        Array::Typed(t) if t.class() != NumericClass::Single => ImageDataClass::Typed(t.class()),
        Array::Logical(_) => ImageDataClass::Logical,
        _ => ImageDataClass::Double,
    }
}

impl Engine {
    /// imtool(...) / imageViewer(...): the imtool Syntax forms and the
    /// Colormap, DisplayRange, InitialMagnification and Interpolation
    /// name-values. Every argument error is raised here, at the call.
    pub(in crate::engine) fn image_viewer_launch(
        &mut self,
        name: &str,
        args: &[Value],
        out: &mut Execution,
    ) -> Result<ImageLaunch> {
        let usage = || {
            format!(
                "Use {name}(I), {name}(I,[low high]), {name}(X,cmap) or {name}(filename), then Name,Value pairs"
            )
        };
        let args = viewer_arguments(self, name, args)?;
        let (first, rest) = args.split_first().ok_or_else(usage)?;
        let (source, image, file_map) = if is_text(first) {
            let file = super::text(first)?.to_owned();
            let mut read = (hooks().graphics_fam_c.fl2_run)(
                self,
                "imread",
                std::slice::from_ref(first),
                2,
                out,
            )?;
            let map = read.pop().filter(|m| !m.dims().contains(&0));
            let image = read.pop().ok_or_else(usage)?;
            let path = self
                .files_read_path(&file, "")
                .unwrap_or_else(|_| file.into());
            (ImageSource::File(path), image, map)
        } else {
            let image = first.clone();
            // Objects and other non-arrays get the image error.
            let array = image
                .clone()
                .array(&self.cancel)
                .map_err(|_| image_error(name))?;
            (ImageSource::Array(array), image, None)
        };
        let split = rest.iter().position(is_text).unwrap_or(rest.len());
        let (lead, pairs) = rest.split_at(split);
        // A map given at the call; an indexed file's own map is read again by the viewer.
        let mut map = None;
        let mut display_range: Option<Option<[f64; 2]>> = None;
        match lead {
            [] => {}
            [second] => {
                match positional_second(&image, second, &format!("{name} display range"))? {
                    Second::Map(rows) => map = Some(rows),
                    Second::Range(range) => display_range = Some(range),
                }
            }
            _ => return Err(usage()),
        }
        if !pairs.len().is_multiple_of(2) {
            return Err(format!("{name}: name-value arguments must come in pairs"));
        }
        let mut colormap = None;
        let mut magnification = Magnification::Adaptive;
        let mut bilinear = false;
        for pair in pairs.chunks(2) {
            let key = super::text(&pair[0])?.to_ascii_lowercase();
            match key.as_str() {
                "displayrange" => display_range = Some(display_range_of(&pair[1], "DisplayRange")?),
                "colormap" => colormap = Some(colormap_rows(&pair[1])?),
                "initialmagnification" => magnification = magnification_of(name, &pair[1], true)?,
                "interpolation" => {
                    bilinear = match super::text(&pair[1])
                        .map(str::to_ascii_lowercase)
                        .as_deref()
                    {
                        Ok("nearest") => false,
                        Ok("bilinear") => true,
                        _ => {
                            return Err(format!(
                                "{name}: Interpolation must be 'nearest' or 'bilinear'"
                            ));
                        }
                    }
                }
                other => {
                    return Err(format!(
                        "{name}: unsupported option '{other}' (supported: Colormap, DisplayRange, InitialMagnification, Interpolation)"
                    ));
                }
            }
        }
        let array = match &source {
            ImageSource::Array(a) => a.clone(),
            ImageSource::File(_) => image.clone().array(&self.cancel)?,
        };
        let [_, _, planes] = viewer_image(name, &array)?;
        // A colormap makes a one-plane image indexed; 'Colormap' replaces the map
        // of an indexed image and colours an intensity image.
        let indexed = map.is_some() || file_map.is_some();
        if indexed && planes != 1 {
            return Err(format!("{name}: a colormap needs an M-by-N indexed image"));
        }
        if indexed && let Some(rows) = colormap.take() {
            map = Some(rows);
        }
        let gray = planes == 1 && !indexed;
        let display_range = match display_range {
            Some(Some(range)) if gray => Some(range),
            // [] is [min(I(:)) max(I(:))] as documented, equal endpoints of a
            // constant image included (the viewer's mat2gray accepts them);
            // the class range only when every value is NaN.
            Some(None) if gray => {
                Some(data_range(&array).unwrap_or_else(|| class_range(image_kind(&array))))
            }
            _ => None,
        };
        Ok(ImageLaunch {
            map: map.as_deref().map(map_array).transpose()?,
            source,
            colormap: if gray {
                colormap.as_deref().map(map_array).transpose()?
            } else {
                None
            },
            display_range,
            magnification,
            bilinear,
        })
    }
}

/// Text of an Image Viewer call in one form: a string scalar or a stored
/// character vector means the same as a character literal.
fn viewer_arguments(e: &Engine, name: &str, args: &[Value]) -> Result<Vec<Value>> {
    use crate::engine::string_class;
    args.iter()
        .map(|value| {
            if let Value::Container(Array::Character(c)) = value
                && c.is_text_row()
            {
                return Ok(Value::Text(c.to_utf8(&e.cancel)?));
            }
            if !string_class::is_string(value) {
                return Ok(value.clone());
            }
            match string_class::view(value)?.data() {
                [Some(text)] => Ok(Value::Text(text.to_string())),
                _ => Err(format!(
                    "{name}: text inputs must be character vectors or nonmissing string scalars"
                )),
            }
        })
        .collect()
}

fn colormap_rows(value: &Value) -> Result<Vec<[f64; 3]>> {
    let data = numbers(value, "Colormap")?;
    let dims = value.dims();
    if dims.len() != 2 || dims[1] != 3 || dims[0] == 0 {
        return Err("Colormap must be an m-by-3 matrix".into());
    }
    let m = dims[0];
    if m > crate::plot::MAX_COLORMAP_ROWS {
        return Err("Colormap length exceeds 4096 rows".into());
    }
    let rows: Vec<[f64; 3]> = (0..m)
        .map(|i| [data[i], data[i + m], data[i + 2 * m]])
        .collect();
    if !rows.iter().flatten().all(|v| (0. ..=1.).contains(v)) {
        return Err("Colormap values must be in the range [0, 1]".into());
    }
    Ok(rows)
}

/// get(h, Name) on an image.
pub(super) fn image_get(
    e: &Engine,
    image: &ImageObject,
    name: &str,
    parent: Value,
) -> Result<Value> {
    let span =
        |r: [f64; 2]| -> Result<Value> { Ok(Value::Matrix(Matrix::from_column_slice(1, 2, &r)?)) };
    Ok(match name {
        "type" => Value::Text("image".into()),
        "parent" => parent,
        "cdata" => {
            let planes = if matches!(image.mapping, ImageMapping::TrueColor { .. }) {
                3
            } else {
                1
            };
            (hooks().graphics_fam_c.image_encode)(
                e,
                ImageBuffer {
                    h: image.rows,
                    w: image.cols,
                    c: planes,
                    class: image.data_class,
                    data: image.data.to_vec(),
                },
            )?
        }
        "xdata" => span(image.x)?,
        "ydata" => span(image.y)?,
        "cdatamapping" => Value::Text(
            if image.mapping == ImageMapping::Scaled {
                "scaled"
            } else {
                "direct"
            }
            .into(),
        ),
        "visible" => Value::Text(if image.visible { "on" } else { "off" }.into()),
        _ => {
            return Err(
                "Supported image queries: Type, Parent, CData, XData, YData, CDataMapping, Visible"
                    .into(),
            );
        }
    })
}

/// set(h, Name, Value) on an image.
pub(super) fn image_set(e: &Engine, image: &mut ImageObject, pair: &[Value]) -> Result<()> {
    let name = super::text(&pair[0])?.to_ascii_lowercase();
    match name.as_str() {
        "cdata" => {
            let scaled = image.mapping == ImageMapping::Scaled;
            let (mut new, _) = image_object(e, "set", &pair[1], scaled)?;
            new.identity = image.identity.clone();
            new.visible = image.visible;
            if new.rows == image.rows && new.cols == image.cols {
                new.x = image.x;
                new.y = image.y;
            }
            *image = new;
        }
        "xdata" => image.x = span_of(&pair[1], "XData")?,
        "ydata" => image.y = span_of(&pair[1], "YData")?,
        "visible" => {
            image.visible = match super::text(&pair[1])?.to_ascii_lowercase().as_str() {
                "on" => true,
                "off" => false,
                _ => return Err("Visible must be 'on' or 'off'".into()),
            }
        }
        "cdatamapping" => {
            if matches!(image.mapping, ImageMapping::TrueColor { .. }) {
                return Ok(());
            }
            image.mapping = match super::text(&pair[1])?.to_ascii_lowercase().as_str() {
                "scaled" => ImageMapping::Scaled,
                "direct" => ImageMapping::Direct {
                    zero_based: image.direct_zero_based,
                },
                _ => return Err("CDataMapping must be 'scaled' or 'direct'".into()),
            }
        }
        _ => {
            return Err(format!(
                "Supported image properties: CData, XData, YData, CDataMapping, Visible; '{}' is not supported yet",
                super::text(&pair[0])?
            ));
        }
    }
    image.validate()
}
