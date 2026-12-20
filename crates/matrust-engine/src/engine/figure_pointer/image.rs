//! Interactive image queries reuse the existing image and mask kernels.
use super::{Engine, Execution, FigurePointerMode, FigurePointerRequest, Value, request};
use crate::{GraphicsArray, GraphicsHandle, GraphicsKind, Matrix, Result};

pub(super) fn column(points: &[[f64; 3]], axis: usize) -> Result<Value> {
    Ok(Value::Matrix(Matrix::from_column_vec(
        points.len(),
        1,
        points.iter().map(|p| p[axis]).collect(),
    )?))
}

/// Return x/y limits, original CData and (for indexed pixel queries) colormap.
/// The graphics getters preserve the image's numeric class.
pub(super) fn target(
    e: &mut Engine,
    name: &str,
    display: &[Value],
    out: &mut Execution,
) -> Result<Vec<Value>> {
    if e.host_io.is_none() {
        return Err(format!(
            "{name}: interactive input needs the desktop figure; unavailable in headless and browser hosts"
        ));
    }
    if !display.is_empty() {
        e.call("imshow", display.to_vec(), out)?;
    }
    let f = e.figure.as_ref().ok_or_else(|| {
        format!("{name}: interactive input needs the desktop figure with an image")
    })?;
    if f.axes.is_3d() {
        return Err(format!("{name}: interactive input supports only 2-D axes"));
    }
    let im = f.axes.extras.images.last().ok_or_else(|| {
        format!("{name}: interactive input needs the desktop figure with an image")
    })?;
    let indexed =
        name == "impixel" && matches!(im.mapping, crate::plot::ImageMapping::Direct { .. });
    let h = Value::Container(
        GraphicsArray::scalar(
            GraphicsHandle::axes_object(
                &f.identity,
                &f.axes.identity,
                &im.identity,
                GraphicsKind::Image,
            ),
            &e.cancel,
        )?
        .into(),
    );
    let mut args = Vec::new();
    for prop in ["XData", "YData", "CData"] {
        args.push(e.call("get", vec![h.clone(), Value::Text(prop.into())], out)?);
    }
    if indexed {
        args.push(e.call("colormap", vec![], out)?);
    }
    Ok(args)
}

pub(super) fn pick(
    e: &mut Engine,
    name: &str,
    mode: FigurePointerMode,
    out: &mut Execution,
) -> Result<Vec<[f64; 3]>> {
    let f = e.graphics_figure(e.current_figure)?;
    let req = FigurePointerRequest {
        figure: e.current_figure,
        axes: f.axes.identity.clone(),
        mode,
    };
    request(e, name, req, out)
}

pub fn pixels(
    e: &mut Engine,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let mut args = target(e, "impixel", a, out)?;
    // Keep the caller's colormap class and exact values for indexed input.
    if a.len() == 2 {
        args.truncate(3);
        args.push(a[1].clone());
    }
    let points = pick(e, "impixel", FigurePointerMode::Pixels, out)?;
    args.push(column(&points, 0)?);
    args.push(column(&points, 1)?);
    let fam_c = &crate::engine::hooks::hooks().figure_pointer_fam_c;
    let mut values = (fam_c.color_pixels)(e, &args, count.max(1))?;
    if count > 1 {
        let dims = args[2].dims();
        let x = (fam_c.color_nums)("impixel", &args[0])?;
        let y = (fam_c.color_nums)("impixel", &args[1])?;
        let intrinsic: Vec<_> = points
            .iter()
            .map(|p| {
                [
                    (fam_c.color_world_pixel)(dims[1], [x[0], x[1]], p[0]).round(),
                    (fam_c.color_world_pixel)(dims[0], [y[0], y[1]], p[1]).round(),
                    1.,
                ]
            })
            .collect();
        values[0] = column(&intrinsic, 0)?;
        values[1] = column(&intrinsic, 1)?;
    }
    Ok(values)
}

pub fn polygon(
    e: &mut Engine,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let display = if a.len() == 3 {
        vec![
            a[2].clone(),
            Value::Text("XData".into()),
            a[0].clone(),
            Value::Text("YData".into()),
            a[1].clone(),
        ]
    } else {
        a.to_vec()
    };
    let mut args = target(e, "roipoly", &display, out)?;
    let points = pick(
        e,
        "roipoly",
        FigurePointerMode::Draw {
            shape: crate::plot::RoiShape::Polygon,
        },
        out,
    )?;
    if points.is_empty() {
        return (0..count.max(1))
            .map(|_| Ok(Value::Matrix(Matrix::from_column_vec(0, 0, vec![])?)))
            .collect();
    }
    if points.len() < 3 {
        return Err("roipoly: polygon needs at least three vertices".into());
    }
    args.push(column(&points, 0)?);
    args.push(column(&points, 1)?);
    (crate::engine::hooks::hooks().figure_pointer_fam_c.roipoly)(e, &args, count)
}
