//! High-level indexed plots that render through the ordinary patch series.
use super::{Engine, GraphicsArray, GraphicsHandle, Matrix, Result, Value};
use crate::plot::{
    IndexedColor, IndexedPatch, LinePattern, MAX_PATCH_FACES, PatchFaces, PlotKind, Series,
    colormap, coordinates::GeometryCost,
};

const MAX_VERTICES: usize = 3 * MAX_PATCH_FACES;

fn matrix<'a>(value: &'a Value, name: &str) -> Result<&'a Matrix> {
    match value {
        Value::Matrix(m) if m.ndims() == 2 => Ok(m),
        _ => Err(format!("{name}: expected a real 2-D numeric matrix")),
    }
}

fn tetra_faces(e: &Engine, tetra: &Matrix) -> Result<Matrix> {
    let n = tetra.rows();
    let mut faces = Vec::with_capacity(12 * n);
    // For each tetrahedron, store its four oriented triangular faces in order.
    let corners = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
    for col in 0..3 {
        for row in 0..n {
            if row.is_multiple_of(2048) {
                e.check_cancel()?;
            }
            faces.extend(corners.iter().map(|face| tetra.get(row, face[col])));
        }
    }
    Matrix::from_column_vec(4 * n, 3, faces)
}

fn vertex_table(e: &Engine, coordinates: [&Matrix; 3]) -> Result<Matrix> {
    let n = coordinates[0].len();
    e.preflight_elements(3 * n)?;
    let mut vertices = Vec::with_capacity(3 * n);
    for matrix in coordinates {
        for chunk in matrix.data().chunks(8192) {
            e.check_cancel()?;
            vertices.extend_from_slice(chunk);
        }
    }
    Matrix::from_column_vec(n, 3, vertices)
}

/// `trisurf(..., Name, Value)`: draw, then apply the pairs through `set`.
pub(super) fn draw(e: &mut Engine, name: &str, args: &[Value]) -> Result<Value> {
    let split = args
        .iter()
        .position(|a| matches!(a, Value::Text(_)))
        .unwrap_or(args.len());
    let (numeric, pairs) = args.split_at(split);
    if pairs.is_empty() {
        return draw_numeric(e, name, numeric);
    }
    if !pairs.len().is_multiple_of(2) {
        return Err(format!(
            "{name}: property names and values must come in Name, Value pairs"
        ));
    }
    let previous = e.figure.clone();
    let handle = draw_numeric(e, name, numeric)?;
    let applied = (|| {
        let h = super::handle(&handle)?;
        let located = e.locate_graphics(h)?;
        e.set_graphics_properties(h, located, pairs)
    })();
    if let Err(err) = applied {
        e.figure = previous;
        return Err(err);
    }
    Ok(handle)
}

fn draw_numeric(e: &mut Engine, name: &str, args: &[Value]) -> Result<Value> {
    let tetra = name == "tetramesh";
    let wire = name == "trimesh";
    let (connectivity, coordinates) = match args {
        [t, coords @ ..]
            if (tetra && matches!(coords.len(), 1 | 2))
                || (!tetra && matches!(coords.len(), 3 | 4)) =>
        {
            (matrix(t, name)?, coords)
        }
        _ if tetra => return Err("Use tetramesh(T,X) or tetramesh(T,X,C)".into()),
        _ => return Err(format!("Use {name}(T,X,Y,Z) or {name}(T,X,Y,Z,C)")),
    };
    let width = if tetra { 4 } else { 3 };
    if connectivity.cols() != width || connectivity.rows() == 0 {
        return Err(format!(
            "{name}: T must have {width} columns and at least one row"
        ));
    }
    let face_count = connectivity.rows() * if tetra { 4 } else { 1 };
    if face_count > MAX_PATCH_FACES {
        return Err(format!(
            "{name}: a figure holds at most {MAX_PATCH_FACES} patch faces"
        ));
    }
    let previous = e.figure.clone();
    let mut figure = e.surface_target();
    super::plot_carry_over(previous.as_ref(), &mut figure, &mut [])?;
    let defaults = e.graphics_plot_axes_defaults(&mut figure)?;
    figure
        .geometry_ledger()?
        .add(GeometryCost::dense_face_allocation(3 * face_count, 3)?)?;

    let used_vertices = figure
        .all_axes()
        .flat_map(|(_, ax)| &ax.series)
        .filter_map(|series| series.indexed_patch.as_ref())
        .map(|patch| patch.vertices.rows())
        .sum::<usize>();
    let check_vertex_count = |n: usize| {
        if n == 0 || n.saturating_add(used_vertices) > MAX_VERTICES {
            return Err(format!(
                "{name}: a figure holds 1 to {MAX_VERTICES} indexed vertices"
            ));
        }
        Ok(())
    };
    let (faces, vertices, colors) = if tetra {
        let vertices = matrix(&coordinates[0], name)?;
        if vertices.cols() != 3 {
            return Err("tetramesh: X must have three coordinate columns".into());
        }
        check_vertex_count(vertices.rows())?;
        e.preflight_elements(3 * face_count)?;
        let colors = coordinates.get(1).map(|c| matrix(c, name)).transpose()?;
        if colors
            .is_some_and(|c| c.len() != connectivity.rows() || (c.rows() != 1 && c.cols() != 1))
        {
            return Err("tetramesh: C must be a vector with one value per tetrahedron".into());
        }
        if let Some(c) = colors {
            // Duplicate shared vertices so flat per-tetrahedron colours remain
            // representable by the existing per-vertex indexed patch model.
            let n = connectivity.rows();
            check_vertex_count(4 * n)?;
            e.preflight_elements(16 * n)?;
            let mut data = Vec::with_capacity(12 * n);
            for axis in 0..3 {
                for row in 0..n {
                    e.check_cancel()?;
                    for corner in 0..4 {
                        let id = connectivity.get(row, corner);
                        if !(1. ..=vertices.rows() as f64).contains(&id) || id.fract() != 0. {
                            return Err(format!(
                                "{name}: T must contain valid one-based vertex indices"
                            ));
                        }
                        data.push(vertices.get(id as usize - 1, axis));
                    }
                }
            }
            let ids = Matrix::from_column_vec(
                n,
                4,
                (0..4)
                    .flat_map(|corner| (0..n).map(move |row| (4 * row + corner + 1) as f64))
                    .collect(),
            )?;
            let colors =
                Matrix::from_column_vec(4 * n, 1, c.data().iter().flat_map(|v| [*v; 4]).collect())?;
            (
                tetra_faces(e, &ids)?,
                Matrix::from_column_vec(4 * n, 3, data)?,
                Some(colors),
            )
        } else {
            (
                tetra_faces(e, connectivity)?,
                vertices.clone().without_coordinate_proof(),
                None,
            )
        }
    } else {
        let x = matrix(&coordinates[0], name)?;
        let y = matrix(&coordinates[1], name)?;
        let z = matrix(&coordinates[2], name)?;
        let c = coordinates.get(3).map(|c| matrix(c, name)).transpose()?;
        if x.len() != y.len() || x.len() != z.len() || c.is_some_and(|c| c.len() != z.len()) {
            return Err(format!(
                "{name}: X, Y, Z and C must have the same number of elements"
            ));
        }
        check_vertex_count(x.len())?;
        let c = c
            .unwrap_or(z)
            .reshape(z.len(), 1)?
            .without_coordinate_proof();
        (
            connectivity.clone().without_coordinate_proof(),
            vertex_table(e, [x, y, z])?,
            Some(c),
        )
    };
    let mut color_range = None;
    let clim = match &colors {
        Some(colors) => {
            let mut low = f64::INFINITY;
            let mut high = f64::NEG_INFINITY;
            for chunk in colors.data().chunks(8192) {
                e.check_cancel()?;
                for &value in chunk {
                    if !value.is_finite() {
                        return Err(format!("{name}: C must be finite"));
                    }
                    low = low.min(value);
                    high = high.max(value);
                }
            }
            color_range = Some([low, high]);
            if let Some(clim) = figure.axes.extras.clim {
                clim
            } else if low == high {
                [low - 1., high + 1.]
            } else {
                [low, high]
            }
        }
        None => [0., 1.],
    };
    let map = figure.axes.extras.effective_colormap();
    let mut points = Vec::with_capacity(3 * face_count);
    let mut z = Vec::with_capacity(3 * face_count);
    let mut face_colors = colors.as_ref().map(|_| Vec::with_capacity(face_count));
    for row in 0..face_count {
        if row.is_multiple_of(2048) {
            e.check_cancel()?;
        }
        for col in 0..3 {
            let index = faces.get(row, col);
            if !(1. ..=vertices.rows() as f64).contains(&index) || index.fract() != 0. {
                return Err(format!(
                    "{name}: T must contain valid one-based vertex indices"
                ));
            }
            let index = index as usize - 1;
            let [px, py, pz] = std::array::from_fn(|axis| vertices.get(index, axis));
            if !px.is_finite() || !py.is_finite() || !pz.is_finite() {
                return Err(format!("{name}: vertex coordinates must be finite"));
            }
            points.push([px, py]);
            z.push(pz);
            if col == 0
                && let (Some(colors), Some(output)) = (&colors, &mut face_colors)
            {
                output.push(colormap::scaled_rgb(&map, clim, colors.data()[index]));
            }
        }
    }
    let mut series = Series::new(points, PlotKind::Patch);
    series.patch = Some(PatchFaces::new(3)?);
    series.z = z.into();
    series.pattern = LinePattern::Solid;
    series.face_edge_color = Some([0; 3]);
    e.apply_patch_defaults(&mut series, &figure.identity)?;
    if wire {
        series.face_color_none = true;
        series.face_edge_colors = face_colors.map(Into::into);
    } else if let Some(colors) = face_colors {
        series.color = colors[0];
        series.explicit_color = true;
        series.face_colors = Some(colors.into());
    }
    series.indexed_patch = Some(IndexedPatch {
        interpolate: false,
        positional: false,
        faces,
        vertices,
        colors,
        normals: None,
        face_color: if wire {
            IndexedColor::None
        } else if series.face_colors.is_some() {
            IndexedColor::Flat
        } else {
            IndexedColor::Rgb(series.color)
        },
        edge_mapped: None,
        color_range,
        mapped_with: None,
    });
    let token = GraphicsHandle::series(&figure.identity, &figure.axes.identity, &series.identity);
    figure.add(vec![series])?;
    figure.prepare_legend_layout()?;
    figure.validate()?;
    let result = GraphicsArray::scalar(token, &e.cancel)?;
    e.check_cancel()?;
    e.graphics_finish_axes_defaults(&figure, defaults);
    e.figure = Some(figure);
    Ok(Value::Container(result.into()))
}

/// `triplot(TRI, x, y [, LineSpec] [, Name, Value...])` or `triplot(TR [, ...])`:
/// draw unique triangle edges as one NaN-separated line object and return its handle.
#[allow(clippy::needless_range_loop)]
pub(super) fn draw_triplot(e: &mut Engine, args: &[Value]) -> Result<Value> {
    if args.is_empty() {
        return Err("Use triplot(TRI, x, y) or triplot(TR)".into());
    }
    let (connectivity, xs, ys, tail): (Matrix, Vec<f64>, Vec<f64>, &[Value]) =
        if let Some(tr) = super::super::sci_more::triangulation::triangulation_value(e, &args[0]) {
            if tr.points.cols() != 2 {
                return Err("triplot: triangulation must be 2-D".into());
            }
            let n = tr.points.rows();
            let xs = (0..n).map(|r| tr.points.get(r, 0)).collect();
            let ys = (0..n).map(|r| tr.points.get(r, 1)).collect();
            (tr.connectivity.clone(), xs, ys, &args[1..])
        } else if args.len() >= 3 {
            let tri = matrix(&args[0], "triplot")?;
            let x = matrix(&args[1], "triplot")?;
            let y = matrix(&args[2], "triplot")?;
            if x.len() != y.len() || x.is_empty() {
                return Err("triplot: x and y must be non-empty vectors of equal length".into());
            }
            (
                tri.clone(),
                x.data().to_vec(),
                y.data().to_vec(),
                &args[3..],
            )
        } else {
            return Err("Use triplot(TRI, x, y) or triplot(TR)".into());
        };
    if connectivity.cols() != 3 || connectivity.rows() == 0 {
        return Err("triplot: TRI must have 3 columns and at least one row".into());
    }
    let n_pts = xs.len();
    let edge_count = connectivity
        .rows()
        .checked_mul(3)
        .ok_or("triplot: mesh exceeds plot point limit")?;
    if edge_count > crate::plot::MAX_POINTS {
        return Err("triplot: mesh exceeds plot point limit".into());
    }
    e.preflight_elements(edge_count.saturating_mul(2))?;
    let mut edges: Vec<(usize, usize)> = Vec::with_capacity(edge_count);
    for row in 0..connectivity.rows() {
        if row.is_multiple_of(2048) {
            e.check_cancel()?;
        }
        let mut idx = [0usize; 3];
        for col in 0..3 {
            let v = connectivity.get(row, col);
            if !v.is_finite() || v.fract() != 0. || v < 1. || v > n_pts as f64 {
                return Err("triplot: TRI must contain valid one-based vertex indices".into());
            }
            idx[col] = v as usize - 1;
        }
        for [a, b] in [[idx[0], idx[1]], [idx[1], idx[2]], [idx[2], idx[0]]] {
            edges.push(if a <= b { (a, b) } else { (b, a) });
        }
    }
    e.check_cancel()?;
    edges.sort_unstable();
    e.check_cancel()?;
    edges.dedup();
    let point_count = edges.len().saturating_mul(3);
    if point_count > crate::plot::MAX_POINTS {
        return Err("triplot: mesh exceeds plot point limit".into());
    }
    let mut points = Vec::with_capacity(point_count);
    for (i, &(u, v)) in edges.iter().enumerate() {
        if i.is_multiple_of(4096) {
            e.check_cancel()?;
        }
        let (xu, yu, xv, yv) = (xs[u], ys[u], xs[v], ys[v]);
        if !xu.is_finite() || !yu.is_finite() || !xv.is_finite() || !yv.is_finite() {
            return Err("triplot: vertex coordinates must be finite".into());
        }
        points.push([xu, yu]);
        points.push([xv, yv]);
        if i + 1 < edges.len() {
            points.push([f64::NAN, f64::NAN]);
        }
    }
    let (spec_end, properties) =
        super::super::plot_properties::Properties::parse(tail, PlotKind::Line)?;
    if spec_end > 1 {
        return Err("triplot: at most one LineSpec may precede Name,Value pairs".into());
    }
    let previous = e.figure.clone();
    let mut figure = e.surface_target();
    if previous.is_none() {
        e.apply_figure_defaults(&mut figure)?;
    }
    if !figure.hold {
        figure.axes.view = crate::plot::view3d::VIEW_2D;
    }
    let mut batch = vec![Series::new(points, PlotKind::Line)];
    e.apply_line_defaults(&mut batch, Some(&figure.identity), false)?;
    if spec_end == 1 {
        let Value::Text(spec) = &tail[0] else {
            return Err("triplot: LineSpec must be character text".into());
        };
        batch[0].line_spec(spec)?;
    }
    properties.apply(&mut batch, PlotKind::Line)?;
    super::plot_carry_over(previous.as_ref(), &mut figure, &mut batch)?;
    let defaults = e.graphics_plot_axes_defaults(&mut figure)?;
    let first = figure.axes.series.len();
    let id = batch[0].identity.clone();
    figure.axes.add(batch)?;
    super::plot_apply_color_order(&mut figure, first);
    figure.prepare_legend_layout()?;
    figure.validate()?;
    let handle = GraphicsArray::scalar(
        GraphicsHandle::series(&figure.identity, &figure.axes.identity, &id),
        &e.cancel,
    )?;
    e.graphics_finish_axes_defaults(&figure, defaults);
    e.figure = Some(figure);
    Ok(Value::Container(handle.into()))
}
