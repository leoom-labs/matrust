//! Real patch/textbox objects using the ordinary name/value grammar.
//! This child module is composed under graphics_handles, not an export parser.
use super::{
    Engine, GraphicsArray, GraphicsHandle, GraphicsKind, Result, Value, handle, text, vector,
};
use crate::{
    Array, Matrix,
    plot::{
        Annotation, AnnotationHeadStyle, AnnotationKind, IndexedColor, IndexedPatch, LinePattern,
        Series, TextAlign, TextBox,
    },
};

fn pairs(args: &[Value]) -> Result<&[[Value; 2]]> {
    if args.len() > 32 || !args.len().is_multiple_of(2) {
        return Err("Graphics construction accepts at most 16 property/value pairs".into());
    }
    Ok(args.as_chunks::<2>().0)
}
fn rgb(value: &Value) -> Result<[u8; 3]> {
    let values = vector(value, 3)?;
    if values
        .iter()
        .any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
    {
        return Err("RGB components must be finite values in 0..1".into());
    }
    Ok(std::array::from_fn(|i| (values[i] * 255.).round() as u8))
}
fn on_off(value: &Value) -> Result<bool> {
    match crate::plot::match_choice(text(value)?, &["on", "off"]).unwrap_or_default() {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("Expected on or off".into()),
    }
}
fn literal_only(value: &Value, expected: &str) -> Result<()> {
    if !text(value)?.eq_ignore_ascii_case(expected) {
        return Err(format!("This property supports only '{expected}'"));
    }
    Ok(())
}
fn edge_color(value: &Value) -> Result<Option<[u8; 3]>> {
    if matches!(value, Value::Text(s) if s.eq_ignore_ascii_case("none")) {
        Ok(None)
    } else {
        Ok(Some(super::super::plot_properties::color(value)?))
    }
}
fn alpha_value(value: &Value, name: &str) -> Result<f64> {
    let a = vector(value, 1)?[0];
    if !a.is_finite() || !(0. ..=1.).contains(&a) {
        return Err(format!("{name} must be a finite scalar in 0..1"));
    }
    Ok(a)
}
fn face_color(value: &Value) -> Result<Option<[u8; 3]>> {
    if matches!(value, Value::Text(s) if s.eq_ignore_ascii_case("none")) {
        Ok(None)
    } else {
        Ok(Some(super::super::plot_properties::color(value)?))
    }
}
fn normalize_patch_matrix(m: &Matrix) -> Result<Matrix> {
    if m.rows() == 1 && m.cols() >= 3 {
        m.reshape(m.cols(), 1)
    } else {
        Ok(m.clone())
    }
}
fn line_pattern(value: &Value) -> Result<crate::plot::LinePattern> {
    use crate::plot::LinePattern;
    match text(value)? {
        "-" => Ok(LinePattern::Solid),
        "--" => Ok(LinePattern::Dashed),
        ":" => Ok(LinePattern::Dotted),
        "-." => Ok(LinePattern::DashDot),
        "none" => Ok(LinePattern::None),
        _ => Err("LineStyle supports -, --, :, -. or none".into()),
    }
}
fn line_width(value: &Value) -> Result<f64> {
    let width = vector(value, 1)?[0];
    crate::plot::validate_line_width(width)?;
    Ok(width)
}
// Convert only when mapped attributes need source connectivity. Matrix clones
// share immutable storage; preflight the new connectivity/vertex tables first.
fn patch_ensure_indexed(engine: &Engine, target: &mut Series) -> Result<()> {
    if target.indexed_patch.is_some() {
        return Ok(());
    }
    let width = target
        .patch
        .ok_or("Patch has no polygon topology")?
        .vertices_per_face();
    let n = target.points.len();
    let count = n / width;
    let dimensions = if target.z.is_empty() { 2 } else { 3 };
    engine.preflight_elements((dimensions + 3) * n)?;
    crate::plot::coordinates::GeometryCost::dense_face_allocation(n, width)?
        .with_additional_storage(8 * (dimensions + 1) * n + target.z.len() * 8)?;
    let mut connectivity = Vec::with_capacity(n);
    let mut coordinates = Vec::with_capacity(n * dimensions);
    for c in 0..width {
        for r in 0..count {
            if r.is_multiple_of(4096) {
                engine.check_cancel()?;
            }
            connectivity.push((r * width + c + 1) as f64);
        }
    }
    for c in 0..dimensions {
        for i in 0..n {
            if i.is_multiple_of(4096) {
                engine.check_cancel()?;
            }
            coordinates.push(if c == 2 {
                target.z[i]
            } else {
                target.points.get(i).unwrap()[c]
            });
        }
    }
    let faces = Matrix::from_column_vec(count, width, connectivity)?;
    let vertices = Matrix::from_column_vec(n, dimensions, coordinates)?;
    if target.points.patch().is_some() {
        target.points = target.points.materialize(&engine.cancel)?.into();
    }
    target.indexed_patch = Some(IndexedPatch {
        interpolate: true,
        positional: true,
        faces,
        vertices,
        colors: None,
        normals: None,
        face_color: if target.face_color_none {
            IndexedColor::None
        } else {
            IndexedColor::Rgb(target.color)
        },
        edge_mapped: None,
        color_range: None,
        mapped_with: None,
    });
    Ok(())
}

fn patch_update_cdata(engine: &Engine, mesh: &mut IndexedPatch, c: &Matrix) -> Result<()> {
    if !c.is_empty()
        && c.len() != 1
        && c.len() != mesh.faces.rows()
        && c.len() != mesh.vertices.rows()
    {
        return Err(
            "Patch CData must have one value, one value per face or one value per vertex".into(),
        );
    }
    let mut range = None;
    for (i, &v) in c.data().iter().enumerate() {
        if i.is_multiple_of(4096) {
            engine.check_cancel()?;
        }
        if !v.is_finite() {
            return Err("Patch CData must be finite".into());
        }
        range = Some(range.map_or([v, v], |[lo, hi]: [f64; 2]| [lo.min(v), hi.max(v)]));
    }
    mesh.color_range = range;
    mesh.colors = (!c.is_empty()).then(|| c.clone().without_coordinate_proof());
    mesh.mapped_with = None;
    Ok(())
}

pub(super) fn patch_properties(engine: &Engine, target: &mut Series, args: &[Value]) -> Result<()> {
    // Do this before applying pairs so color-data/mode pair order is immaterial.
    if target.slice_contour_level.is_none() && pairs(args)?.iter().any(|p| {
        matches!(text(&p[0]).unwrap_or("").to_ascii_lowercase().as_str(), "cdata" | "facevertexcdata")
        || (matches!(text(&p[0]).unwrap_or("").to_ascii_lowercase().as_str(), "facecolor" | "edgecolor")
            && matches!(&p[1], Value::Text(v) if v.eq_ignore_ascii_case("flat") || v.eq_ignore_ascii_case("interp")))
    }) {
        patch_ensure_indexed(engine, target)?;
    }
    for pair in pairs(args)? {
        let property = text(&pair[0])?.to_ascii_lowercase();
        if super::lighting::set(&mut target.lighting, &property, &pair[1])? {
            continue;
        }
        match property.as_str() {
            "facecolor" | "edgecolor" if target.slice_contour_level.is_some() => {
                return Err(
                    "contourslice patches use FaceColor 'none' and EdgeColor 'flat'".into(),
                );
            }
            "facecolor" => {
                if let Some(mesh) = &mut target.indexed_patch {
                    let color = indexed_color(&pair[1])?;
                    // Opacity stays whatever FaceAlpha asked for. `none` and a
                    // mapped color with no CData only hide the fill.
                    let hidden = indexed_fill_hidden(color, mesh.colors.is_some());
                    mesh.face_color = color;
                    if color == IndexedColor::Interp {
                        mesh.interpolate = true;
                    }
                    mesh.mapped_with = None;
                    target.face_colors = None;
                    target.face_color_none = hidden;
                    if let IndexedColor::Rgb(rgb) = color {
                        target.color = rgb;
                    }
                } else {
                    match face_color(&pair[1])? {
                        Some(c) => {
                            target.color = c;
                            target.face_color_none = false;
                        }
                        None => target.face_color_none = true,
                    }
                }
                target.explicit_color = true;
                if target.indexed_patch.is_some() {
                    target.face_colors = None;
                }
            }
            "edgecolor" => {
                let mapped = match (&target.indexed_patch, &pair[1]) {
                    (Some(_), Value::Text(s)) if s.eq_ignore_ascii_case("flat") => {
                        Some(IndexedColor::Flat)
                    }
                    (Some(_), Value::Text(s)) if s.eq_ignore_ascii_case("interp") => {
                        Some(IndexedColor::Interp)
                    }
                    _ => None,
                };
                if mapped.is_none() {
                    target.face_edge_color = edge_color(&pair[1])?;
                }
                if let Some(mesh) = &mut target.indexed_patch {
                    mesh.edge_mapped = mapped;
                    mesh.mapped_with = None;
                    target.face_edge_colors = None;
                }
            }
            "cdata" | "facevertexcdata" if target.slice_contour_level.is_none() => {
                let c = patch_matrix(&pair[1], "CData")?;
                engine.preflight_elements(c.len())?;
                patch_update_cdata(engine, target.indexed_patch.as_mut().unwrap(), c)?;
                target.face_colors = None;
                target.face_edge_colors = None;
            }
            "facealpha" => target.face_alpha = Some(alpha_value(&pair[1], "FaceAlpha")?),
            "edgealpha" => target.edge_alpha = Some(alpha_value(&pair[1], "EdgeAlpha")?),
            "linestyle" => target.pattern = line_pattern(&pair[1])?,
            "linewidth" => target.line_width = Some(line_width(&pair[1])?),
            "displayname" => {
                let value = text(&pair[1])?;
                if value.len() > 4096 {
                    return Err("Patch label exceeds 4096 bytes".into());
                }
                target.label = value.into();
            }
            "visible" => target.visible = on_off(&pair[1])?,
            "vertexnormals" if target.indexed_patch.is_some() => {
                let points = target.indexed_patch.as_mut().unwrap();
                let m = patch_matrix(&pair[1], "VertexNormals")?;
                if m.cols() != 3 || m.rows() != points.vertices.rows() {
                    return Err(
                        "Patch VertexNormals must be one three-component normal per vertex".into(),
                    );
                }
                points.normals = Some(m.clone().without_coordinate_proof());
            }
            _ => {
                return Err(
                    "Patch set supports FaceColor, EdgeColor, CData, FaceVertexCData, FaceAlpha, EdgeAlpha, LineStyle, LineWidth, DisplayName and Visible".into(),
                );
            }
        }
    }
    if let Some(mesh) = &mut target.indexed_patch {
        target.face_color_none = indexed_fill_hidden(mesh.face_color, mesh.colors.is_some());
    }
    Ok(())
}
pub(super) fn indexed_patch_property(s: &Series, name: &str) -> Result<Option<Value>> {
    if s.kind != crate::plot::PlotKind::Patch {
        return Ok(None);
    }
    if let Some(value) = super::lighting::get(&s.lighting, name) {
        return Ok(Some(value));
    }
    let Some(topology) = s.patch else {
        return Ok(None);
    };
    let width = topology.vertices_per_face();
    let count = s.patch_face_count();
    let mesh = s.indexed_patch.as_ref();
    if matches!(name, "xdata" | "ydata" | "zdata") {
        let axis = match name {
            "xdata" => 0,
            "ydata" => 1,
            _ => 2,
        };
        if axis == 2 && s.z.is_empty() {
            return Ok(Some(Value::Matrix(Matrix::filled(0, 0, 0.)?)));
        }
        let mut values = Vec::with_capacity(s.points.len());
        for face in 0..count {
            let corners =
                mesh.map_or(Ok(width), |m| crate::plot::indexed_face_len(&m.faces, face))?;
            for corner in 0..width {
                let i = face * width + corner;
                values.push(if corner >= corners {
                    f64::NAN
                } else if axis == 2 {
                    s.z[i]
                } else {
                    s.points.get(i).unwrap()[axis]
                });
            }
        }
        return Ok(Some(Value::Matrix(Matrix::from_column_vec(
            width, count, values,
        )?)));
    }
    let Some(mesh) = mesh else {
        let value = match name {
            "faces" => Matrix::from_column_vec(
                count,
                width,
                (0..width)
                    .flat_map(|c| (0..count).map(move |r| (r * width + c + 1) as f64))
                    .collect(),
            )?,
            "vertices" => Matrix::from_column_vec(
                s.points.len(),
                if s.z.is_empty() { 2 } else { 3 },
                (0..if s.z.is_empty() { 2 } else { 3 })
                    .flat_map(|c| {
                        (0..s.points.len()).map(move |i| {
                            if c == 2 {
                                s.z[i]
                            } else {
                                s.points.get(i).unwrap()[c]
                            }
                        })
                    })
                    .collect(),
            )?,
            _ => return Ok(None),
        };
        return Ok(Some(Value::Matrix(value)));
    };
    let value = match name {
        "facecolor" => {
            let mode = match mesh.face_color {
                IndexedColor::Flat => "flat",
                IndexedColor::Interp => "interp",
                IndexedColor::None => "none",
                IndexedColor::Rgb(_) => return Ok(None),
            };
            return Ok(Some(Value::Text(mode.into())));
        }
        "faces" => mesh.faces.clone(),
        "vertices" => mesh.vertices.clone(),
        "cdata" | "facevertexcdata" => mesh.colors.clone().unwrap_or(Matrix::filled(0, 0, 0.)?),
        "vertexnormals" => mesh.normals.clone().unwrap_or(Matrix::filled(0, 3, 0.)?),
        _ => return Ok(None),
    };
    Ok(Some(Value::Matrix(value)))
}

fn patch_matrix<'a>(value: &'a Value, name: &str) -> Result<&'a Matrix> {
    match value {
        Value::Matrix(data) if !data.is_nd() => Ok(data),
        _ => Err(format!("Patch {name} requires a real numeric matrix")),
    }
}

fn indexed_color(value: &Value) -> Result<IndexedColor> {
    Ok(match value {
        Value::Text(s) if s.eq_ignore_ascii_case("flat") => IndexedColor::Flat,
        Value::Text(s) if s.eq_ignore_ascii_case("interp") => IndexedColor::Interp,
        Value::Text(s) if s.eq_ignore_ascii_case("none") => IndexedColor::None,
        _ => IndexedColor::Rgb(super::super::plot_properties::color(value)?),
    })
}

/// Fill is absent for `'none'` and for flat/interp until FaceVertexCData exists.
/// That choice must not write FaceAlpha.
fn indexed_fill_hidden(color: IndexedColor, has_colors: bool) -> bool {
    matches!(color, IndexedColor::None) || (color.mapped() && !has_colors)
}

fn indexed_series(
    engine: &Engine,
    mut mesh: IndexedPatch,
    mut ledger: crate::plot::coordinates::GeometryLedger,
) -> Result<Series> {
    use crate::plot::{MAX_PATCH_FACES, PatchFaces, PlotKind};
    let (f, v, c) = (&mesh.faces, &mesh.vertices, mesh.colors.as_ref());
    if f.cols() < 3 || !matches!(v.cols(), 2 | 3) {
        return Err(
            "Indexed patch requires at least three columns in Faces and two or three in Vertices"
                .into(),
        );
    }
    if f.rows() > MAX_PATCH_FACES || v.rows() > 3 * MAX_PATCH_FACES {
        return Err(format!(
            "Indexed patch exceeds {MAX_PATCH_FACES} faces or {} vertices",
            3 * MAX_PATCH_FACES
        ));
    }
    if let Some(c) = c
        && c.len() != 1
        && c.len() != v.rows()
        && c.len() != f.rows()
    {
        return Err(
            "Patch CData must have one value, one value per face or one value per vertex".into(),
        );
    }
    for (i, x) in v.data().iter().enumerate() {
        if i.is_multiple_of(4096) {
            engine.check_cancel()?;
        }
        if !x.is_finite() {
            return Err("Indexed patch vertices must be finite".into());
        }
    }
    let z_len = if v.cols() == 3 { f.len() } else { 0 };
    ledger.add(mesh.geometry_cost()?)?;
    engine.preflight_elements(3 * f.len() + z_len)?;
    if let Some(c) = c {
        for (i, &value) in c.data().iter().enumerate() {
            if i.is_multiple_of(4096) {
                engine.check_cancel()?;
            }
            if value.is_finite() {
                mesh.color_range = Some(
                    mesh.color_range
                        .map_or([value, value], |[lo, hi]| [lo.min(value), hi.max(value)]),
                );
            }
        }
    }
    let (points, z) = mesh.expand(|| engine.check_cancel())?;
    let mut series = Series::new(points, PlotKind::Patch);
    series.patch = Some(PatchFaces::new(f.cols())?);
    series.z = z.into();
    series.face_color_none = indexed_fill_hidden(mesh.face_color, c.is_some());
    series.indexed_patch = Some(mesh);
    Ok(series)
}

/// Re-map only the per-face fills. The shared mesh and the expanded XYZ stream stay in place.
pub(super) fn refresh_indexed_colors(
    engine: &Engine,
    series: &mut Series,
    map: &std::sync::Arc<Vec<[f64; 3]>>,
    limits: [f64; 2],
) -> Result<()> {
    let Some(mesh) = &mut series.indexed_patch else {
        return Ok(());
    };
    if mesh.colors.is_none() {
        return Ok(());
    }
    if !mesh.uses_colormap()
        || mesh
            .mapped_with
            .as_ref()
            .is_some_and(|(m, l)| *l == limits && (std::sync::Arc::ptr_eq(m, map) || m == map))
    {
        return Ok(());
    }
    let face_mode = mesh.face_color.mapped().then_some(mesh.face_color);
    let edge_mode = mesh.edge_mapped;
    let mut fill = Vec::with_capacity(if face_mode.is_some() {
        mesh.faces.rows()
    } else {
        0
    });
    let mut edges = Vec::with_capacity(if edge_mode.is_some() {
        mesh.faces.rows()
    } else {
        0
    });
    for face in 0..mesh.faces.rows() {
        if face.is_multiple_of(4096) {
            engine.check_cancel()?;
        }
        let mapped =
            |corner| crate::plot::colormap::scaled_rgb(map, limits, mesh.color_at(face, corner));
        // Faces render one colour each: 'interp' uses the corner average.
        let shade = |mode| -> Result<[u8; 3]> {
            Ok(if mode == IndexedColor::Interp {
                let width = crate::plot::indexed_face_len(&mesh.faces, face)? as u64;
                let mut sums = [0u64; 3];
                for corner in 0..width as usize {
                    let rgb = mapped(corner);
                    for k in 0..3 {
                        sums[k] += u64::from(rgb[k]);
                    }
                }
                sums.map(|sum| ((sum + width / 2) / width) as u8)
            } else {
                mapped(0)
            })
        };
        if let Some(mode) = face_mode {
            fill.push(shade(mode)?);
        }
        if let Some(mode) = edge_mode {
            edges.push(shade(mode)?);
        }
    }
    if face_mode.is_some() {
        series.face_colors = Some(fill.into());
    }
    if edge_mode.is_some() {
        series.face_edge_colors = Some(edges.into());
    }
    mesh.mapped_with = Some((map.clone(), limits));
    Ok(())
}

fn textbox_properties(
    target: &mut TextBox,
    args: &[Value],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<()> {
    for pair in pairs(args)? {
        match text(&pair[0])?.to_ascii_lowercase().as_str() {
            "string" => {
                // A list of texts has one line per element.
                let (value, _) = super::super::graphics_text_lines(&pair[1], cancel)?;
                if value.len() > 4096 {
                    return Err("Textbox text exceeds 4096 bytes".into());
                }
                target.text = value;
            }
            "position" => target.position = vector(&pair[1], 4)?.try_into().unwrap(),
            "units" => literal_only(&pair[1], "normalized")?,
            "interpreter" => {
                target.interpreter = crate::plot::text_markup::Interpreter::parse(text(&pair[1])?)?;
                if target.interpreter == crate::plot::text_markup::Interpreter::Latex {
                    return Err("Textbox Interpreter supports tex or none".into());
                }
            }
            "edgecolor" => {
                target.edge = match edge_color(&pair[1])? {
                    None => false,
                    Some([0, 0, 0]) => true,
                    Some(_) => return Err("Textbox EdgeColor supports 'none' or black".into()),
                };
            }
            "backgroundcolor" => literal_only(&pair[1], "none")?,
            "fitboxtotext" => literal_only(&pair[1], "off")?,
            "verticalalignment" => {
                target.vertical = crate::plot::VerticalAlign::parse(text(&pair[1])?)?;
            }
            "horizontalalignment" => {
                target.horizontal = match text(&pair[1])?.to_ascii_lowercase().as_str() {
                    "left" => TextAlign::Left,
                    "center" => TextAlign::Center,
                    "right" => TextAlign::Right,
                    _ => return Err("Textbox alignment supports left, center or right".into()),
                }
            }
            "fontweight" => {
                target.bold = match text(&pair[1])?.to_ascii_lowercase().as_str() {
                    "normal" => false,
                    "bold" => true,
                    _ => return Err("Textbox FontWeight supports normal or bold".into()),
                }
            }
            "fontsize" => target.font_size = vector(&pair[1], 1)?[0],
            "color" => target.color = rgb(&pair[1])?,
            "visible" => target.visible = on_off(&pair[1])?,
            _ => return Err("Unsupported textbox property; no graph change was published".into()),
        }
    }
    target.validate()
}

fn head_style(value: &Value) -> Result<AnnotationHeadStyle> {
    match text(value)?.to_ascii_lowercase().as_str() {
        "vback2" => Ok(AnnotationHeadStyle::VBack2),
        "plain" => Ok(AnnotationHeadStyle::Plain),
        "none" => Ok(AnnotationHeadStyle::None),
        _ => Err("Annotation HeadStyle supports vback2, plain or none".into()),
    }
}

fn annotation_properties(
    target: &mut Annotation,
    args: &[Value],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<()> {
    for pair in pairs(args)? {
        match text(&pair[0])?.to_ascii_lowercase().as_str() {
            "x" => {
                let x: [f64; 2] = vector(&pair[1], 2)?.try_into().unwrap();
                target.set_x_endpoints(x);
            }
            "y" => {
                let y: [f64; 2] = vector(&pair[1], 2)?.try_into().unwrap();
                target.set_y_endpoints(y);
            }
            "position" => target.position = vector(&pair[1], 4)?.try_into().unwrap(),
            "color" => {
                target.color = super::super::plot_properties::color(&pair[1])?;
                target.edge_none = false;
            }
            "edgecolor" => match edge_color(&pair[1])? {
                Some(c) => {
                    target.color = c;
                    target.edge_none = false;
                }
                None => target.edge_none = true,
            },
            "linewidth" => target.line_width = line_width(&pair[1])?,
            "linestyle" => target.pattern = line_pattern(&pair[1])?,
            "headstyle" => target.head_style = head_style(&pair[1])?,
            "headlength" => target.head_length = vector(&pair[1], 1)?[0],
            "headwidth" => target.head_width = vector(&pair[1], 1)?[0],
            "string" => {
                // A list of texts has one line per element.
                let (value, _) = super::super::graphics_text_lines(&pair[1], cancel)?;
                if value.len() > 4096 {
                    return Err("Annotation text exceeds 4096 bytes".into());
                }
                target.text = value;
            }
            "fontsize" => target.font_size = vector(&pair[1], 1)?[0],
            "facecolor" => target.face_color = face_color(&pair[1])?,
            "facealpha" => target.face_alpha = alpha_value(&pair[1], "FaceAlpha")?,
            "units" => literal_only(&pair[1], "normalized")?,
            "visible" => target.visible = on_off(&pair[1])?,
            _ => {
                return Err(
                    "Unsupported annotation property; no graph change was published".into(),
                );
            }
        }
    }
    target.validate()
}

impl Engine {
    pub(super) fn create_patch_object(&mut self, args: &[Value]) -> Result<Value> {
        self.check_cancel()?;
        let (mut target, args) =
            if let Some(value @ Value::Container(crate::Array::Graphics(_))) = args.first() {
                let h = handle(value)?;
                if h.kind() != GraphicsKind::Axes {
                    return Err("Leading patch target must be an axes handle".into());
                }
                (Some(self.locate_graphics(h)?), &args[1..])
            } else {
                (None, args)
            };
        let properties;
        let args = if let Some(Value::Container(Array::Struct(fields))) = args.first() {
            if fields.len() != 1 || fields.field_count() > 16 {
                return Err(
                    "Patch requires a scalar geometry structure with up to 16 properties".into(),
                );
            }
            let mut values = Vec::with_capacity(2 * fields.field_count() + args.len() - 1);
            for (i, name) in fields.field_names().iter().enumerate() {
                values.extend([
                    Value::Text(name.clone()),
                    fields.get(i, 0)?.as_ref().clone().into(),
                ]);
            }
            values.extend_from_slice(&args[1..]);
            properties = values;
            properties.as_slice()
        } else {
            args
        };
        let mut x: Option<Matrix> = None;
        let mut y: Option<Matrix> = None;
        let mut z: Option<Matrix> = None;
        let mut faces = None;
        let mut vertices = None;
        let mut vertex_colors = None;
        let mut cdata = None;
        let mut color = None;
        let mut positional_c = None;
        let mut edge: Option<Option<[u8; 3]>> = None;
        let mut edge_mapped = None;
        let mut face_alpha = None;
        let mut edge_alpha = None;
        let mut pattern = None;
        let mut width = None;
        let mut label = None;
        let mut visible = None;
        let mut lighting = super::lighting::Lighting::default();
        let pair_args = if args.is_empty() {
            return Err("Patch requires XData/YData or positional arguments".into());
        } else if matches!(args[0], Value::Text(_)) {
            args
        } else {
            let Value::Matrix(xm) = &args[0] else {
                return Err("Patch XData requires a real numeric matrix".into());
            };
            if args.len() < 3 {
                return Err("Patch requires X, Y, and color arguments".into());
            }
            let Value::Matrix(ym) = &args[1] else {
                return Err("Patch YData requires a real numeric matrix".into());
            };
            x = Some(normalize_patch_matrix(xm)?);
            y = Some(normalize_patch_matrix(ym)?);
            let (c_val, rest) = if args.len() >= 4
                && matches!(args[2], Value::Matrix(_))
                && (args.len() - 4).is_multiple_of(2)
            {
                let Value::Matrix(zm) = &args[2] else {
                    unreachable!();
                };
                z = Some(normalize_patch_matrix(zm)?);
                (&args[3], &args[4..])
            } else {
                (&args[2], &args[3..])
            };
            if let Value::Matrix(c) = c_val {
                // A row RGB triplet is a constant color, including triangles
                // and exactly three faces. Vertex scalar data uses a column.
                if (c.rows(), c.cols()) == (1, 3) {
                    color = Some(c_val);
                } else {
                    positional_c = Some(c);
                }
            } else {
                color = Some(c_val);
            }
            edge = Some(Some([0, 0, 0]));
            rest
        };
        for pair in pairs(pair_args)? {
            let property = text(&pair[0])?.to_ascii_lowercase();
            if super::lighting::set(&mut lighting, &property, &pair[1])? {
                continue;
            }
            match property.as_str() {
                "parent" => {
                    if target.is_some() {
                        return Err(
                            "Specify one patch axes target, not both a leading target and Parent"
                                .into(),
                        );
                    }
                    let h = handle(&pair[1])?;
                    if h.kind() != GraphicsKind::Axes {
                        return Err("Patch Parent must be a live axes".into());
                    }
                    target = Some(self.locate_graphics(h)?);
                }
                "xdata" => {
                    let Value::Matrix(a) = &pair[1] else {
                        return Err("Patch XData requires a real numeric matrix".into());
                    };
                    x = Some(normalize_patch_matrix(a)?);
                }
                "ydata" => {
                    let Value::Matrix(a) = &pair[1] else {
                        return Err("Patch YData requires a real numeric matrix".into());
                    };
                    y = Some(normalize_patch_matrix(a)?);
                }
                "zdata" => {
                    let Value::Matrix(a) = &pair[1] else {
                        return Err("Patch ZData requires a real numeric matrix".into());
                    };
                    z = Some(normalize_patch_matrix(a)?);
                }
                "faces" => faces = Some(patch_matrix(&pair[1], "Faces")?),
                "vertices" => vertices = Some(patch_matrix(&pair[1], "Vertices")?),
                "facevertexcdata" => {
                    vertex_colors = Some(patch_matrix(&pair[1], "FaceVertexCData")?)
                }
                // With Faces/Vertices, one CData value per vertex (or face)
                // colours the patch like FaceVertexCData.
                "cdata" => cdata = Some(patch_matrix(&pair[1], "CData")?),
                "facecolor" => color = Some(&pair[1]),
                "edgecolor" => {
                    let mode = indexed_color(&pair[1])?;
                    edge_mapped = mode.mapped().then_some(mode);
                    edge = Some(match mode {
                        IndexedColor::None => None,
                        IndexedColor::Rgb(c) => Some(c),
                        _ => Some([0; 3]),
                    });
                }
                "facealpha" => face_alpha = Some(alpha_value(&pair[1], "FaceAlpha")?),
                "edgealpha" => edge_alpha = Some(alpha_value(&pair[1], "EdgeAlpha")?),
                "linestyle" => pattern = Some(line_pattern(&pair[1])?),
                "linewidth" => width = Some(line_width(&pair[1])?),
                "displayname" => {
                    let value = text(&pair[1])?;
                    if value.len() > 4096 {
                        return Err("Patch label exceeds 4096 bytes".into());
                    }
                    label = Some(value.to_owned());
                }
                "visible" => visible = Some(on_off(&pair[1])?),
                _ => return Err("Unsupported patch property".into()),
            }
        }
        let indexed = faces.is_some() || vertices.is_some();
        if indexed && (x.is_some() || y.is_some() || z.is_some()) {
            return Err("Patch accepts either XData/YData or Faces/Vertices".into());
        }
        if let Some(cdata) = cdata {
            if indexed && cdata.rows() == 1 && cdata.cols() > 1 {
                return Err("Patch CData with Faces/Vertices must be a column, one value per vertex or face".into());
            }
            vertex_colors = vertex_colors.or(Some(cdata));
        }
        if !indexed {
            positional_c = vertex_colors.or(positional_c);
        }
        let id = target.map_or(self.current_figure, |t| t.figure);
        // graphics_figure also resolves uiaxes backing figures.
        let existing = self.graphics_figure(id).ok().cloned();
        let mut figure = match existing {
            Some(f) => f,
            None => {
                let mut f = crate::plot::Figure::default();
                self.apply_figure_defaults(&mut f)?;
                self.apply_axes_defaults(&mut f)?;
                f
            }
        };
        figure.validate()?;
        let previous = figure.axes.identity.clone();
        if let Some(target) = target {
            super::select_live_axes(&mut figure, target.position.unwrap())?;
        }
        let ledger = figure.geometry_ledger()?;
        let explicit_face = color.is_some() || positional_c.is_some();
        let explicit_edge = edge.is_some();
        let (mut series, edge, rgb) = if indexed {
            let faces = faces.ok_or("Indexed patch requires Faces")?;
            let vertices = vertices.ok_or("Indexed patch requires Vertices")?;
            let vertex_colors = vertex_colors.filter(|m| !m.is_empty());
            let color = match color {
                Some(value) => indexed_color(value)?,
                None => IndexedColor::Rgb([0; 3]),
            };
            let rgb = match color {
                IndexedColor::Rgb(rgb) => rgb,
                _ => [0; 3],
            };
            let series = indexed_series(
                self,
                IndexedPatch {
                    interpolate: true,
                    positional: false,
                    faces: faces.clone().without_coordinate_proof(),
                    vertices: vertices.clone().without_coordinate_proof(),
                    colors: vertex_colors.cloned().map(Matrix::without_coordinate_proof),
                    normals: None,
                    face_color: color,
                    edge_mapped: None,
                    color_range: None,
                    mapped_with: None,
                },
                ledger,
            )?;
            (series, edge.unwrap_or(Some([0; 3])), rgb)
        } else {
            let edge = edge.unwrap_or(Some([0; 3]));
            let mapped_color = color.map(indexed_color).transpose()?;
            let color = if positional_c.is_some() || mapped_color.is_some_and(IndexedColor::mapped)
            {
                match mapped_color {
                    Some(IndexedColor::Rgb(c)) => Some(c),
                    Some(IndexedColor::None) => None,
                    _ => Some([0; 3]),
                }
            } else {
                color.map(face_color).transpose()?.unwrap_or(Some([0; 3]))
            };
            let x = x.ok_or("Patch requires XData")?;
            let y = y.ok_or("Patch requires YData")?;
            if let Some(ref z) = z
                && (z.rows() != x.rows() || z.cols() != x.cols())
            {
                return Err("Patch ZData must match XData and YData shape".into());
            }
            // The 10,000-face limit applies to low-level 2-D patch objects.
            let mut object_faces = 0usize;
            for (_, axes) in figure.all_axes() {
                for s in &axes.series {
                    if s.kind == crate::plot::PlotKind::Patch
                        && !s.is_3d()
                        && s.face_colors.is_none()
                        && !crate::engine::plots_2d_more::p2_contour_series(self, &s.identity)
                    {
                        object_faces =
                            object_faces.saturating_add(s.geometry_cost()?.general_faces());
                    }
                }
            }
            // Retained/expanded resources are checked before any dense pair copy.
            let mut series = Series::patch_from_matrices_with_ledger(
                &x,
                &y,
                color.unwrap_or([0; 3]),
                &self.cancel,
                ledger,
                object_faces,
            )?;
            if let Some(z) = z {
                if z.data().iter().any(|v| !v.is_finite()) {
                    return Err("Patch ZData must be finite".into());
                }
                self.preflight_elements(z.len())?;
                let mut z_ledger = ledger;
                z_ledger.add(
                    crate::plot::coordinates::GeometryCost::dense_face_allocation(
                        x.len(),
                        x.rows(),
                    )?
                    .with_additional_storage(z.len() * 8)?,
                )?;
                if series.points.patch().is_some() {
                    series.points = series.points.materialize(&self.cancel)?.into();
                }
                series.z = z.data().to_vec().into();
            }
            if let Some(c) = positional_c {
                if c.len() != 1
                    && c.len() != x.cols()
                    && c.len() != x.len()
                    && !((c.rows() == 1 || c.cols() == 1) && c.len() == x.rows())
                {
                    return Err("Patch CData must be scalar, per face or per vertex".into());
                }
                let n = x.len();
                let repeated = c.len() == x.rows() && c.len() != x.len() && c.len() != x.cols();
                let color_len = if repeated { n } else { c.len() };
                self.preflight_elements(6 * n + color_len)?;
                let mut color_ledger = ledger;
                color_ledger.add(
                    crate::plot::coordinates::GeometryCost::dense_face_allocation(n, x.rows())?
                        .with_additional_storage(
                            8 * (n
                                + n * (if series.z.is_empty() { 2 } else { 3 })
                                + color_len
                                + series.z.len())
                                + 3 * x.cols(),
                        )?,
                )?;
                if series.points.patch().is_some() {
                    series.points = series.points.materialize(&self.cancel)?.into();
                }
                let colors = if c.len() == x.rows() && c.len() != x.len() && c.len() != x.cols() {
                    Matrix::from_column_vec(
                        x.rows(),
                        x.cols(),
                        (0..x.cols())
                            .flat_map(|_| c.data().iter().copied())
                            .collect(),
                    )?
                } else {
                    c.clone()
                };

                let vertices = Matrix::from_column_vec(
                    n,
                    if series.z.is_empty() { 2 } else { 3 },
                    x.data()
                        .iter()
                        .chain(y.data())
                        .chain(series.z.iter())
                        .copied()
                        .collect(),
                )?;
                let (x_rows, x_cols) = (x.rows(), x.cols());
                let faces = Matrix::from_column_vec(
                    x.cols(),
                    x.rows(),
                    (0..x_rows)
                        .flat_map(|r| (0..x_cols).map(move |c| (c * x_rows + r + 1) as f64))
                        .collect(),
                )?;
                let mode = if colors.len() == 1 || colors.len() == x.cols() {
                    IndexedColor::Flat
                } else {
                    IndexedColor::Interp
                };
                let mut range: Option<[f64; 2]> = None;
                for &v in colors.data() {
                    if !v.is_finite() {
                        return Err("Patch CData must be finite".into());
                    }
                    range = Some(range.map_or([v, v], |[lo, hi]| [lo.min(v), hi.max(v)]));
                }
                series.indexed_patch = Some(IndexedPatch {
                    interpolate: true,
                    positional: true,
                    faces,
                    vertices,
                    colors: Some(colors),
                    normals: None,
                    face_color: mapped_color.unwrap_or(mode),
                    edge_mapped: None,
                    color_range: range,
                    mapped_with: None,
                });
                // Include source connectivity, attributes and expanded vertices in the ledger.
                let mut ledger = ledger;
                ledger.add(series.geometry_cost()?)?;
                if let Some(value) = color.as_ref() {
                    series.color = *value;
                }
            }
            series.face_color_none = color.is_none();
            (series, edge, color.unwrap_or([0; 3]))
        };
        series.pattern = if edge.is_some() {
            LinePattern::Solid
        } else {
            LinePattern::None
        };
        series.color = rgb;
        series.face_edge_color = edge;
        self.apply_patch_defaults(&mut series, &figure.identity)?;
        if explicit_face {
            series.color = rgb;
        }
        if explicit_edge {
            series.face_edge_color = edge;
        }
        let face_mode = color.map(indexed_color).transpose()?;
        if edge_mapped.is_some() || face_mode.is_some_and(IndexedColor::mapped) {
            patch_ensure_indexed(self, &mut series)?;
        }
        if let Some(mesh) = &mut series.indexed_patch {
            if let Some(mode) = face_mode {
                mesh.face_color = mode;
            }
            mesh.edge_mapped = edge_mapped;
            mesh.mapped_with = None;
            series.face_color_none = indexed_fill_hidden(mesh.face_color, mesh.colors.is_some());
        }
        series.explicit_color = true;
        series.lighting = lighting;
        if face_alpha.is_some() {
            series.face_alpha = face_alpha;
        }
        series.edge_alpha = edge_alpha;
        if let Some(p) = pattern {
            series.pattern = p;
        }
        if let Some(w) = width {
            series.line_width = Some(w);
        }
        if let Some(ref label) = label {
            series.label = label.clone();
        }
        if let Some(visible) = visible {
            series.visible = visible;
        }
        let effective_label = series.label.clone();
        let token =
            GraphicsHandle::series(&figure.identity, &figure.axes.identity, &series.identity);
        figure.add(vec![series])?;
        // Low-level patch's empty DisplayName is meaningful; the generic model
        // add helper assigns display defaults for ordinary high-level plots.
        figure.axes.series.last_mut().unwrap().label = effective_label;
        let previous_position = figure
            .all_axes()
            .find(|(_, a)| a.identity.same_object(&previous))
            .map(|(p, _)| p);
        if let Some(position) = previous_position {
            super::select_live_axes(&mut figure, position)?;
        }
        let result = GraphicsArray::scalar(token, &self.cancel)?;
        #[cfg(test)]
        super::tests::before_property_publish(&self.cancel);
        self.gobj_publish(id, figure)?;
        Ok(Value::Container(result.into()))
    }

    pub(super) fn create_textbox_object(&mut self, args: &[Value]) -> Result<Value> {
        self.check_cancel()?;
        let (id, args) =
            if let Some(value @ Value::Container(crate::Array::Graphics(_))) = args.first() {
                let h = handle(value)?;
                if h.kind() != GraphicsKind::Figure {
                    return Err("Annotation parent must be a figure handle".into());
                }
                (self.locate_graphics(h)?.figure, &args[1..])
            } else {
                (self.current_figure, args)
            };
        if args.len() < 2 || !text(&args[0])?.eq_ignore_ascii_case("textbox") {
            return Err("Use annotation([figure,] 'textbox', position, properties)".into());
        }
        let mut textbox = TextBox::new(vector(&args[1], 4)?.try_into().unwrap(), String::new())?;
        textbox_properties(&mut textbox, &args[2..], &self.cancel)?;
        let mut figure = self
            .figures()
            .find(|(n, _)| *n == id)
            .map(|(_, f)| f.clone())
            .unwrap_or_default();
        let token = GraphicsHandle::textbox(&figure.identity, &textbox.identity);
        figure.add_textbox(textbox)?;
        figure.validate()?;
        let result = GraphicsArray::scalar(token, &self.cancel)?;
        #[cfg(test)]
        super::tests::before_property_publish(&self.cancel);
        self.check_cancel()?;
        self.publish_graphics_figure(id, figure);
        Ok(Value::Container(result.into()))
    }

    pub(super) fn get_textbox_property(
        &self,
        id: u32,
        index: usize,
        args: &[Value],
    ) -> Result<Value> {
        if args.len() != 1 {
            return Err("get requires one explicit textbox property".into());
        }
        let figure = self.graphics_figure(id)?;
        let target = figure
            .textboxes
            .get(index)
            .ok_or("Textbox no longer exists")?;
        let string = |s: &str| Ok(Value::Text(s.into()));
        match text(&args[0])?.to_ascii_lowercase().as_str() {
            "string" => string(&target.text),
            "parent" => Ok(Value::Container(
                GraphicsArray::scalar(GraphicsHandle::figure(&figure.identity), &self.cancel)?
                    .into(),
            )),
            "position" => Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                4,
                &target.position,
            )?)),
            "fontsize" => Ok(Value::Matrix(Matrix::scalar(target.font_size))),
            "fontweight" => string(if target.bold { "bold" } else { "normal" }),
            "horizontalalignment" => string(match target.horizontal {
                TextAlign::Left => "left",
                TextAlign::Center => "center",
                TextAlign::Right => "right",
            }),
            "verticalalignment" => string(target.vertical.as_str()),
            "units" => string("normalized"),
            "interpreter" => string(target.interpreter.as_str()),
            "edgecolor" if target.edge => Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                3,
                &[0., 0., 0.],
            )?)),
            "edgecolor" | "backgroundcolor" => string("none"),
            "fitboxtotext" => string("off"),
            "visible" => string(if target.visible { "on" } else { "off" }),
            "color" => Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                3,
                &target.color.map(|c| f64::from(c) / 255.),
            )?)),
            _ => Err("Unsupported textbox property query".into()),
        }
    }
    pub(super) fn set_textbox_properties(
        &mut self,
        id: u32,
        index: usize,
        args: &[Value],
    ) -> Result<()> {
        if args.is_empty() {
            return Err("set requires textbox property/value pairs".into());
        }
        let mut figure = self.graphics_figure(id)?.clone();
        textbox_properties(
            figure
                .textboxes
                .get_mut(index)
                .ok_or("Textbox no longer exists")?,
            args,
            &self.cancel,
        )?;
        figure.validate()?;
        #[cfg(test)]
        super::tests::before_property_publish(&self.cancel);
        self.check_cancel()?;
        self.publish_graphics_figure(id, figure);
        Ok(())
    }

    pub(super) fn create_annotation_object(&mut self, args: &[Value]) -> Result<Value> {
        self.check_cancel()?;
        let (id, rest) =
            if let Some(value @ Value::Container(crate::Array::Graphics(_))) = args.first() {
                let h = handle(value)?;
                if h.kind() != GraphicsKind::Figure {
                    return Err("Annotation parent must be a figure handle".into());
                }
                (self.locate_graphics(h)?.figure, &args[1..])
            } else {
                (self.current_figure, args)
            };
        if rest.is_empty() {
            return Err("Use annotation([figure,] type, coords, properties)".into());
        }
        let kind_name = text(&rest[0])?.to_ascii_lowercase();
        if kind_name == "textbox" {
            return self.create_textbox_object(args);
        }
        let kind = match kind_name.as_str() {
            "line" => AnnotationKind::Line,
            "arrow" => AnnotationKind::Arrow,
            "doublearrow" => AnnotationKind::DoubleArrow,
            "textarrow" => AnnotationKind::TextArrow,
            "rectangle" => AnnotationKind::Rectangle,
            "ellipse" => AnnotationKind::Ellipse,
            _ => {
                return Err(
                    "annotation supports textbox, line, arrow, doublearrow, textarrow, rectangle and ellipse"
                        .into(),
                );
            }
        };
        let (mut ann, prop_args) = if kind.is_box() {
            if rest.len() < 2 {
                return Err("Box annotation requires a [x y w h] position vector".into());
            }
            let pos: [f64; 4] = vector(&rest[1], 4)?.try_into().unwrap();
            (Annotation::new_box(kind, pos)?, &rest[2..])
        } else {
            if rest.len() < 3 {
                return Err("Line annotation requires X and Y 2-element vectors".into());
            }
            let x: [f64; 2] = vector(&rest[1], 2)?.try_into().unwrap();
            let y: [f64; 2] = vector(&rest[2], 2)?.try_into().unwrap();
            (Annotation::new_line(kind, x, y)?, &rest[3..])
        };
        annotation_properties(&mut ann, prop_args, &self.cancel)?;
        let mut figure = self
            .figures()
            .find(|(n, _)| *n == id)
            .map(|(_, f)| f.clone())
            .unwrap_or_default();
        let token = GraphicsHandle::annotation(&figure.identity, &ann.identity);
        figure.add_annotation(ann)?;
        figure.validate()?;
        let result = GraphicsArray::scalar(token, &self.cancel)?;
        #[cfg(test)]
        super::tests::before_property_publish(&self.cancel);
        self.check_cancel()?;
        self.publish_graphics_figure(id, figure);
        Ok(Value::Container(result.into()))
    }

    pub(super) fn get_annotation_property(
        &self,
        id: u32,
        index: usize,
        args: &[Value],
    ) -> Result<Value> {
        if args.len() != 1 {
            return Err("get requires one explicit annotation property".into());
        }
        let figure = self.graphics_figure(id)?;
        let target = figure
            .annotations
            .get(index)
            .ok_or("Annotation no longer exists")?;
        let string = |s: &str| Ok(Value::Text(s.into()));
        match text(&args[0])?.to_ascii_lowercase().as_str() {
            "type" => string(target.kind.type_name()),
            "parent" => Ok(Value::Container(
                GraphicsArray::scalar(GraphicsHandle::figure(&figure.identity), &self.cancel)?
                    .into(),
            )),
            "x" => Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                2,
                &target.x_endpoints(),
            )?)),
            "y" => Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                2,
                &target.y_endpoints(),
            )?)),
            "position" => Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                4,
                &target.position,
            )?)),
            "color" => Ok(Value::Matrix(Matrix::from_column_slice(
                1,
                3,
                &target.color.map(|c| f64::from(c) / 255.),
            )?)),
            "edgecolor" => {
                if target.edge_none {
                    string("none")
                } else {
                    Ok(Value::Matrix(Matrix::from_column_slice(
                        1,
                        3,
                        &target.color.map(|c| f64::from(c) / 255.),
                    )?))
                }
            }
            "linewidth" => Ok(Value::Matrix(Matrix::scalar(target.line_width))),
            "linestyle" => string(match target.pattern {
                LinePattern::Solid => "-",
                LinePattern::Dashed => "--",
                LinePattern::Dotted => ":",
                LinePattern::DashDot => "-.",
                LinePattern::None => "none",
            }),
            "headstyle" => string(target.head_style.name()),
            "headlength" => Ok(Value::Matrix(Matrix::scalar(target.head_length))),
            "headwidth" => Ok(Value::Matrix(Matrix::scalar(target.head_width))),
            "string" => string(&target.text),
            "fontsize" => Ok(Value::Matrix(Matrix::scalar(target.font_size))),
            "facecolor" => match target.face_color {
                Some(c) => Ok(Value::Matrix(Matrix::from_column_slice(
                    1,
                    3,
                    &c.map(|v| f64::from(v) / 255.),
                )?)),
                None => string("none"),
            },
            "facealpha" => Ok(Value::Matrix(Matrix::scalar(target.face_alpha))),
            "units" => string("normalized"),
            "visible" => string(if target.visible { "on" } else { "off" }),
            _ => Err("Unsupported annotation property query".into()),
        }
    }

    pub(super) fn set_annotation_properties(
        &mut self,
        id: u32,
        index: usize,
        args: &[Value],
    ) -> Result<()> {
        if args.is_empty() {
            return Err("set requires annotation property/value pairs".into());
        }
        let mut figure = self.graphics_figure(id)?.clone();
        annotation_properties(
            figure
                .annotations
                .get_mut(index)
                .ok_or("Annotation no longer exists")?,
            args,
            &self.cancel,
        )?;
        figure.validate()?;
        #[cfg(test)]
        super::tests::before_property_publish(&self.cancel);
        self.check_cancel()?;
        self.publish_graphics_figure(id, figure);
        Ok(())
    }
}
