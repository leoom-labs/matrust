//! Cones sampled from a 3-D meshgrid vector field.
use super::super::{Engine, Execution, Value};
use crate::{
    Matrix, Result,
    plot::{MAX_PATCH_FACES, view3d},
};

const SIDES: usize = 14;
const FACES_PER_CONE: usize = 2 * SIDES - 2;
fn matrix(e: &Engine, v: &Value) -> Result<Matrix> {
    v.clone().matrix(&e.cancel)?.with_dims(&v.dims())
}
fn col(v: Vec<f64>) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(v.len(), 1, v)?))
}
fn text(s: &str) -> Value {
    Value::Text(s.into())
}

#[allow(clippy::needless_range_loop)]
pub(in crate::engine) fn call(
    e: &mut Engine,
    args: &[Value],
    out: &mut Execution,
) -> Result<Value> {
    let mut end = args.len();
    let mut method = "linear";
    let mut nointerp = false;
    let mut color: Option<Value> = None;
    let mut color_field: Option<Value> = None;
    let mut scale = 1.;
    let mut scale_set = false;
    while end > 0 {
        match &args[end - 1] {
            Value::Text(s) if s.eq_ignore_ascii_case("quiver") => {
                return Err("coneplot: quiver mode is not supported yet".into());
            }
            Value::Text(s) if s.eq_ignore_ascii_case("nointerp") => {
                nointerp = true;
                end -= 1;
            }
            Value::Text(s)
                if ["linear", "nearest", "cubic"]
                    .iter()
                    .any(|m| s.eq_ignore_ascii_case(m)) =>
            {
                method = if s.eq_ignore_ascii_case("nearest") {
                    "nearest"
                } else if s.eq_ignore_ascii_case("cubic") {
                    "cubic"
                } else {
                    "linear"
                };
                end -= 1;
            }
            Value::Text(_) if color.is_none() => {
                color = Some(args[end - 1].clone());
                end -= 1;
            }
            value if end > if nointerp { 6 } else { 9 } => {
                let m = matrix(e, value)?;
                if m.dims().len() == 3 && color_field.is_none() {
                    color_field = Some(value.clone());
                } else if m.len() == 3 && color.is_none() {
                    color = Some(Value::Matrix(m));
                } else if m.len() == 1 && !scale_set {
                    scale = m.data()[0];
                    scale_set = true;
                } else {
                    break;
                }
                end -= 1;
            }
            _ => break,
        }
    }
    // Implicit-grid form has three fewer required arguments.
    if !nointerp && end != 6 && end != 9 {
        // Peel scalar scale or RGB after the six-argument implicit form.
        while end > 6 && end < 9 {
            let m = matrix(e, &args[end - 1])?;
            if m.dims().len() == 3 && color_field.is_none() {
                color_field = Some(args[end - 1].clone());
            } else if m.len() == 1 && !scale_set {
                scale = m.data()[0];
                scale_set = true;
            } else if m.len() == 3 && color.is_none() {
                color = Some(Value::Matrix(m));
            } else {
                break;
            }
            end -= 1;
        }
    }
    if !scale.is_finite() || scale < 0. {
        return Err("coneplot: scale must be a finite nonnegative scalar".into());
    }
    let explicit = if nointerp { end == 6 } else { end == 9 };
    if !(explicit || (!nointerp && end == 6)) {
        return Err(
            "coneplot: expected vector field and cone positions, or X,Y,Z,U,V,W,'nointerp'".into(),
        );
    }
    let field = if explicit { 3 } else { 0 };
    let dims = args[field].dims().into_owned();
    if dims.len() != 3
        || dims.iter().any(|&n| n < 2)
        || (field..field + 3).any(|i| args[i].dims().as_ref() != dims)
    {
        return Err("coneplot: U, V and W must be equally sized 3-D arrays with at least two points per axis".into());
    }
    let mut grids = Vec::new();
    let mut spacing = f64::INFINITY;
    if explicit {
        for a in 0..3 {
            let g = matrix(e, &args[a])?;
            if g.dims().as_ref() != dims {
                return Err("coneplot: X, Y and Z must match the field size".into());
            }
            let n = dims[[1, 0, 2][a]];
            // Bounding-box spacing also works for ndgrid and scattered positions.
            let (lo, hi) = g
                .data()
                .iter()
                .copied()
                .filter(|x| x.is_finite())
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
                    (lo.min(x), hi.max(x))
                });
            if hi > lo {
                spacing = spacing.min((hi - lo) / (n - 1) as f64);
            }
            grids.push(args[a].clone());
        }
    } else {
        spacing = 1.;
    }
    if !spacing.is_finite() {
        spacing = 1.;
    }
    let requested: usize = if nointerp {
        dims.iter().product()
    } else {
        args[field + 3].dims().iter().product()
    };
    if requested > MAX_PATCH_FACES / FACES_PER_CONE {
        return Err(format!(
            "coneplot: requested cones exceed {MAX_PATCH_FACES} patch faces"
        ));
    }
    e.preflight_elements(requested.saturating_mul((SIDES + 1) * 8 + FACES_PER_CONE * 3))?;
    let positions: Vec<Value> = if nointerp {
        (0..3)
            .map(|a| {
                let m = matrix(e, &args[a])?;
                col(m.data().to_vec())
            })
            .collect::<Result<_>>()?
    } else {
        let start = field + 3;
        let p: Vec<Matrix> = (start..start + 3)
            .map(|i| matrix(e, &args[i]))
            .collect::<Result<_>>()?;
        if p.iter().any(|m| m.len() != p[0].len()) {
            return Err("coneplot: cone positions must have equal numbers of elements".into());
        }
        p.into_iter()
            .map(|m| col(m.data().to_vec()))
            .collect::<Result<_>>()?
    };
    let points: Vec<Matrix> = positions
        .iter()
        .map(|p| matrix(e, p))
        .collect::<Result<_>>()?;
    let n = points[0].len();
    if n.saturating_mul(FACES_PER_CONE) > MAX_PATCH_FACES {
        return Err(format!(
            "coneplot: requested cones exceed {MAX_PATCH_FACES} patch faces"
        ));
    }
    e.preflight_elements(n.saturating_mul((SIDES + 1) * 8 + FACES_PER_CONE * 3))?;
    let mut vectors = Vec::new();
    for a in 0..3 {
        if nointerp {
            vectors.push(matrix(e, &args[field + a])?);
            continue;
        }
        let mut query = grids.clone();
        query.push(args[field + a].clone());
        query.extend(positions.iter().cloned());
        query.push(text(method));
        let sampled = super::data::interp(e, &query)?.remove(0);
        vectors.push(matrix(e, &sampled)?);
    }
    let sampled_color = if let Some(field_color) = color_field {
        if field_color.dims().as_ref() != dims {
            return Err("coneplot: color field must match U".into());
        }
        if nointerp {
            Some(matrix(e, &field_color)?)
        } else {
            let mut query = grids.clone();
            query.push(field_color);
            query.extend(positions.iter().cloned());
            query.push(text(method));
            let sampled = super::data::interp(e, &query)?.remove(0);
            Some(matrix(e, &sampled)?)
        }
    } else {
        None
    };
    let speeds: Vec<f64> = (0..n)
        .map(|i| {
            vectors[0].data()[i]
                .hypot(vectors[1].data()[i])
                .hypot(vectors[2].data()[i])
        })
        .collect();
    let max_speed = speeds
        .iter()
        .copied()
        .filter(|x| x.is_finite())
        .fold(0., f64::max);
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut faces: Vec<[f64; 3]> = Vec::new();
    let mut colors = Vec::new();
    for i in 0..n {
        if i % 1024 == 0 {
            e.check_cancel()?;
        }
        let p = [
            points[0].data()[i],
            points[1].data()[i],
            points[2].data()[i],
        ];
        let speed = speeds[i];
        if !speed.is_finite() || speed == 0. || p.iter().any(|x| !x.is_finite()) {
            continue;
        }
        let d = [
            vectors[0].data()[i] / speed,
            vectors[1].data()[i] / speed,
            vectors[2].data()[i] / speed,
        ];
        let axis = if d[2].abs() < 0.9 {
            [0., 0., 1.]
        } else {
            [0., 1., 0.]
        };
        let mut u = [
            d[1] * axis[2] - d[2] * axis[1],
            d[2] * axis[0] - d[0] * axis[2],
            d[0] * axis[1] - d[1] * axis[0],
        ];
        let norm = u[0].hypot(u[1]).hypot(u[2]);
        for x in &mut u {
            *x /= norm;
        }
        let v = [
            d[1] * u[2] - d[2] * u[1],
            d[2] * u[0] - d[0] * u[2],
            d[0] * u[1] - d[1] * u[0],
        ];
        // Divide speeds first so a subnormal maximum cannot overflow the scale.
        let len = if scale == 0. {
            speed
        } else {
            scale * spacing * (speed / max_speed)
        };
        let base = vertices.len();
        vertices.push([p[0] + len * d[0], p[1] + len * d[1], p[2] + len * d[2]]);
        colors.push(sampled_color.as_ref().map_or(speed, |c| c.data()[i]));
        for j in 0..SIDES {
            let t = std::f64::consts::TAU * j as f64 / SIDES as f64;
            vertices.push(std::array::from_fn(|a| {
                p[a] + len * 0.2 * (t.cos() * u[a] + t.sin() * v[a])
            }));
            colors.push(sampled_color.as_ref().map_or(speed, |c| c.data()[i]));
            faces.push([
                (base + 1) as f64,
                (base + 2 + j) as f64,
                (base + 2 + (j + 1) % SIDES) as f64,
            ]);
        }
        // Close the base with a fan, using the ring's existing vertices.
        for j in 1..SIDES - 1 {
            faces.push([
                (base + 2) as f64,
                (base + 3 + j) as f64,
                (base + 2 + j) as f64,
            ]);
        }
    }
    let nv = vertices.len();
    let nf = faces.len();
    let verts = Matrix::from_column_vec(
        nv,
        3,
        (0..3)
            .flat_map(|j| vertices.iter().map(move |v| v[j]))
            .collect(),
    )?;
    let face = Matrix::from_column_vec(
        nf,
        3,
        (0..3)
            .flat_map(|j| faces.iter().map(move |f| f[j]))
            .collect(),
    )?;
    let mut patch = vec![
        text("Faces"),
        Value::Matrix(face),
        text("Vertices"),
        Value::Matrix(verts),
        text("FaceColor"),
        color.unwrap_or_else(|| text("interp")),
        text("EdgeColor"),
        text("none"),
    ];
    if !colors.is_empty() {
        patch.extend([text("FaceVertexCData"), col(colors)?]);
    }
    let mut figure = e.surface_target();
    super::super::graphics_handles::plot_carry_over(e.figure.as_ref(), &mut figure, &mut [])?;
    let defaults = e.graphics_plot_axes_defaults(&mut figure)?;
    if !figure.axes.hold {
        figure.axes.view = view3d::VIEW_3D;
    }
    e.figure = Some(figure);
    let result = e
        .graphics_handle_call("patch", &patch, out)?
        .ok_or("coneplot: patch unavailable")?;
    if let Some(figure) = e.figure.clone() {
        e.graphics_finish_axes_defaults(&figure, defaults);
    }
    Ok(result)
}
