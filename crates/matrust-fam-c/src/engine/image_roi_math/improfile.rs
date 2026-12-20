//! improfile: intensity values along a polyline in a 2-D or RGB image.
use super::super::figure_pointer::{FigurePointerMode, FigurePointerRequest, request};
use super::super::image_basic::{self as basic};
use super::super::image_color::{bounded, nums};
use super::super::sci_more::{Method, sc2_weights};
use super::super::{Engine, Execution, Value};
use super::{column, is_vector, limits, polygon, to_pixel};
use crate::{GraphicsArray, GraphicsHandle, GraphicsKind, Matrix, Result};

const NAME: &str = "improfile";

pub(super) fn improfile(
    e: &mut Engine,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let (args, method) = split_method(e, a)?;
    match args.len() {
        0 => interactive(e, &[], None, None, method, count, out),
        1 => {
            if is_scalar_num(&args[0]) {
                let n = pos_int("n", &args[0])?;
                interactive(e, &[], None, Some(n), method, count, out)
            } else {
                interactive(e, &args[0..1], None, None, method, count, out)
            }
        }
        2 => {
            if is_scalar_num(&args[1]) && !is_scalar_num(&args[0]) {
                let n = pos_int("n", &args[1])?;
                interactive(e, &args[0..1], None, Some(n), method, count, out)
            } else {
                Err(format!(
                    "{NAME}: expected improfile(I, xi, yi) or improfile(I, n)"
                ))
            }
        }
        3 if is_two_vec(&args[0]) && is_two_vec(&args[1]) && !is_vector(&args[2]) => {
            let xr = limits(NAME, "x", &args[0])?;
            let yr = limits(NAME, "y", &args[1])?;
            let display = vec![
                args[2].clone(),
                Value::Text("XData".into()),
                args[0].clone(),
                Value::Text("YData".into()),
                args[1].clone(),
            ];
            interactive(e, &display, Some((xr, yr)), None, method, count, out)
        }
        3 => {
            let (xi, yi) = vertices(&args[1], &args[2])?;
            sample_and_return(e, &args[0], None, &xi, &yi, None, method, count, out)
        }
        4 => {
            let (xi, yi) = vertices(&args[1], &args[2])?;
            let n = pos_int("n", &args[3])?;
            sample_and_return(e, &args[0], None, &xi, &yi, Some(n), method, count, out)
        }
        5 => {
            let xr = limits(NAME, "x", &args[0])?;
            let yr = limits(NAME, "y", &args[1])?;
            let (xi, yi) = vertices(&args[3], &args[4])?;
            sample_and_return(
                e,
                &args[2],
                Some((xr, yr)),
                &xi,
                &yi,
                None,
                method,
                count,
                out,
            )
        }
        6 => {
            let xr = limits(NAME, "x", &args[0])?;
            let yr = limits(NAME, "y", &args[1])?;
            let (xi, yi) = vertices(&args[3], &args[4])?;
            let n = pos_int("n", &args[5])?;
            sample_and_return(
                e,
                &args[2],
                Some((xr, yr)),
                &xi,
                &yi,
                Some(n),
                method,
                count,
                out,
            )
        }
        _ => Err(format!("{NAME}: too many input arguments")),
    }
}

fn split_method<'a>(e: &Engine, a: &'a [Value]) -> Result<(&'a [Value], Method)> {
    if let Some((last, rest)) = a.split_last()
        && let Some(text) = basic::text(e, last)
    {
        let method = match text.to_ascii_lowercase().as_str() {
            "nearest" => Method::Nearest,
            "bilinear" | "linear" => Method::Linear,
            "bicubic" | "cubic" => Method::Cubic,
            _ => {
                return Err(format!(
                    "{NAME}: method must be 'nearest', 'bilinear', or 'bicubic'"
                ));
            }
        };
        return Ok((rest, method));
    }
    Ok((a, Method::Nearest))
}

fn is_scalar_num(v: &Value) -> bool {
    let d = v.dims();
    d.len() == 2 && d[0] == 1 && d[1] == 1 && basic::numbers(v).is_some()
}

fn is_two_vec(v: &Value) -> bool {
    is_vector(v) && v.dims().iter().product::<usize>() == 2
}

fn pos_int(what: &str, v: &Value) -> Result<usize> {
    let n = nums(NAME, v)?;
    if n.len() != 1 || !n[0].is_finite() || n[0] < 1. || n[0].fract() != 0. {
        return Err(format!("{NAME}: {what} must be a positive integer"));
    }
    Ok(n[0] as usize)
}

fn vertices(a: &Value, b: &Value) -> Result<(Vec<f64>, Vec<f64>)> {
    let (xi, yi) = polygon(NAME, a, b)?;
    if xi.len() < 2 {
        return Err(format!(
            "{NAME}: xi and yi must contain at least two vertices"
        ));
    }
    Ok((xi, yi))
}

fn interactive(
    e: &mut Engine,
    display: &[Value],
    refs_override: Option<(Vec<f64>, Vec<f64>)>,
    n: Option<usize>,
    method: Method,
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    if e.host_io.is_none() {
        return Err(format!(
            "{NAME}: interactive input needs the desktop figure; unavailable in headless and browser hosts"
        ));
    }
    if !display.is_empty() {
        e.call("imshow", display.to_vec(), out)?;
    }
    let f = e.figure.as_ref().ok_or_else(|| {
        format!("{NAME}: interactive input needs the desktop figure with an image")
    })?;
    if f.axes.is_3d() {
        return Err(format!("{NAME}: interactive input supports only 2-D axes"));
    }
    let im = f.axes.extras.images.last().ok_or_else(|| {
        format!("{NAME}: interactive input needs the desktop figure with an image")
    })?;
    let axes_id = f.axes.identity.clone();
    let h = Value::Container(
        GraphicsArray::scalar(
            GraphicsHandle::axes_object(&f.identity, &axes_id, &im.identity, GraphicsKind::Image),
            &e.cancel,
        )?
        .into(),
    );
    let xdata = e.call("get", vec![h.clone(), Value::Text("XData".into())], out)?;
    let ydata = e.call("get", vec![h.clone(), Value::Text("YData".into())], out)?;
    let cdata = e.call("get", vec![h, Value::Text("CData".into())], out)?;
    let refs = match refs_override {
        Some(r) => r,
        None => (
            limits(NAME, "XData", &xdata)?,
            limits(NAME, "YData", &ydata)?,
        ),
    };
    let req = FigurePointerRequest {
        figure: e.current_figure,
        axes: axes_id,
        mode: FigurePointerMode::Draw {
            shape: crate::plot::RoiShape::Polyline,
        },
    };
    let points = request(e, NAME, req, out)?;
    if points.is_empty() {
        return (0..count)
            .map(|_| Ok(Value::Matrix(Matrix::from_column_vec(0, 0, vec![])?)))
            .collect();
    }
    if points.len() < 2 {
        return Err(format!("{NAME}: polyline needs at least two vertices"));
    }
    let xi: Vec<f64> = points.iter().map(|p| p[0]).collect();
    let yi: Vec<f64> = points.iter().map(|p| p[1]).collect();
    sample_and_return(e, &cdata, Some(refs), &xi, &yi, n, method, count, out)
}

#[allow(clippy::too_many_arguments)]
fn sample_and_return(
    e: &mut Engine,
    image_val: &Value,
    refs: Option<(Vec<f64>, Vec<f64>)>,
    xi: &[f64],
    yi: &[f64],
    n_arg: Option<usize>,
    method: Method,
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let img = basic::image(e, NAME, image_val)?;
    if img.h == 0 || img.w == 0 || (img.c != 1 && img.c != 3) {
        return Err(format!(
            "{NAME}: I must be a non-empty m-by-n or m-by-n-by-3 image"
        ));
    }
    let (pxi, pyi): (Vec<f64>, Vec<f64>) = match &refs {
        Some((xr, yr)) => (
            xi.iter().map(|&v| to_pixel(img.w, xr, v)).collect(),
            yi.iter().map(|&v| to_pixel(img.h, yr, v)).collect(),
        ),
        None => (xi.to_vec(), yi.to_vec()),
    };
    if pxi.iter().chain(&pyi).any(|v| !v.is_finite()) {
        return Err(format!(
            "{NAME}: the world limits map the vertices to non-finite pixel coordinates"
        ));
    }
    let n_pts = match n_arg {
        Some(n) => n,
        None => {
            let pixel_len: f64 = pxi
                .windows(2)
                .zip(pyi.windows(2))
                .map(|(x, y)| (x[1] - x[0]).hypot(y[1] - y[0]))
                .sum();
            let count_f = pixel_len.ceil() + 1.;
            if !count_f.is_finite() || count_f > crate::matrix::MAX_ELEMENTS as f64 {
                return Err(format!("{NAME}: path length exceeds the matrix size limit"));
            }
            count_f as usize
        }
    };
    Matrix::checked_len(n_pts, img.c)?;
    // Account for all simultaneous n_pts buffers: cx, cy, px, py and c_data (img.c channels).
    bounded(e, NAME, n_pts, 4 + img.c)?;

    let (cx, cy) = arc_length_samples(xi, yi, n_pts);
    let (px, py): (Vec<f64>, Vec<f64>) = match &refs {
        Some((xr, yr)) => (
            cx.iter().map(|&v| to_pixel(img.w, xr, v)).collect(),
            cy.iter().map(|&v| to_pixel(img.h, yr, v)).collect(),
        ),
        None => (cx.clone(), cy.clone()),
    };

    let x_axis: Vec<f64> = (1..=img.w).map(|i| i as f64).collect();
    let y_axis: Vec<f64> = (1..=img.h).map(|i| i as f64).collect();
    let plane_len = img.h * img.w;
    let mut c_data = vec![f64::NAN; n_pts * img.c];
    for j in 0..n_pts {
        basic::poll(e, j)?;
        let (qx, qy) = (px[j], py[j]);
        if !qx.is_finite()
            || !qy.is_finite()
            || qx < 1.
            || qx > img.w as f64
            || qy < 1.
            || qy > img.h as f64
        {
            continue;
        }
        let wx = sc2_weights(&x_axis, qx, method, true);
        let wy = sc2_weights(&y_axis, qy, method, true);
        for ch in 0..img.c {
            let plane = &img.data[ch * plane_len..(ch + 1) * plane_len];
            let mut sum = 0.;
            for &(col, w_x) in &wx {
                let mut col_sum = 0.;
                for &(row, w_y) in &wy {
                    col_sum += w_y * plane[col * img.h + row];
                }
                sum += w_x * col_sum;
            }
            c_data[ch * n_pts + j] = sum;
        }
    }

    if count == 0 {
        plot_profile(e, xi.len() == 2, &cx, &cy, &c_data, n_pts, img.c, out)?;
        return Ok(vec![]);
    }

    let c_val = if img.c == 1 {
        Value::Matrix(Matrix::from_column_vec(n_pts, 1, c_data)?)
    } else {
        Value::Matrix(Matrix::from_column_vec(n_pts, 3, c_data)?.with_dims(&[n_pts, 1, 3])?)
    };
    if count == 1 {
        return Ok(vec![c_val]);
    }
    let mut values = vec![
        column(cx)?,
        column(cy)?,
        c_val,
        column(xi.to_vec())?,
        column(yi.to_vec())?,
    ];
    values.truncate(count);
    Ok(values)
}

fn arc_length_samples(xi: &[f64], yi: &[f64], n: usize) -> (Vec<f64>, Vec<f64>) {
    if n == 1 {
        return (vec![xi[0]], vec![yi[0]]);
    }
    let m = xi.len();
    let mut cum = Vec::with_capacity(m);
    cum.push(0.);
    for k in 0..m - 1 {
        cum.push(cum[k] + (xi[k + 1] - xi[k]).hypot(yi[k + 1] - yi[k]));
    }
    let total = cum[m - 1];
    if total == 0. {
        return (vec![xi[0]; n], vec![yi[0]; n]);
    }
    let mut cx = Vec::with_capacity(n);
    let mut cy = Vec::with_capacity(n);
    let mut seg = 0;
    for j in 0..n {
        if j == 0 {
            cx.push(xi[0]);
            cy.push(yi[0]);
        } else if j == n - 1 {
            cx.push(xi[m - 1]);
            cy.push(yi[m - 1]);
        } else {
            let s = total * (j as f64) / ((n - 1) as f64);
            while seg + 1 < m - 1 && cum[seg + 1] < s {
                seg += 1;
            }
            let seg_len = cum[seg + 1] - cum[seg];
            let t = if seg_len == 0. {
                0.
            } else {
                (s - cum[seg]) / seg_len
            };
            cx.push(xi[seg] + t * (xi[seg + 1] - xi[seg]));
            cy.push(yi[seg] + t * (yi[seg + 1] - yi[seg]));
        }
    }
    (cx, cy)
}

#[allow(clippy::too_many_arguments)]
fn plot_profile(
    e: &mut Engine,
    single_segment: bool,
    cx: &[f64],
    cy: &[f64],
    c_data: &[f64],
    n_pts: usize,
    channels: usize,
    out: &mut Execution,
) -> Result<()> {
    if single_segment {
        let dist: Vec<f64> = cx
            .iter()
            .zip(cy)
            .map(|(&x, &y)| (x - cx[0]).hypot(y - cy[0]))
            .collect();
        let d_col = column(dist)?;
        if channels == 1 {
            e.call("plot", vec![d_col, column(c_data.to_vec())?], out)?;
        } else {
            let r = column(c_data[..n_pts].to_vec())?;
            let g = column(c_data[n_pts..2 * n_pts].to_vec())?;
            let b = column(c_data[2 * n_pts..].to_vec())?;
            e.call(
                "plot",
                vec![
                    d_col.clone(),
                    r,
                    Value::Text("r".into()),
                    d_col.clone(),
                    g,
                    Value::Text("g".into()),
                    d_col,
                    b,
                    Value::Text("b".into()),
                ],
                out,
            )?;
        }
    } else {
        let cx_col = column(cx.to_vec())?;
        let cy_col = column(cy.to_vec())?;
        if channels == 1 {
            e.call("plot3", vec![cx_col, cy_col, column(c_data.to_vec())?], out)?;
        } else {
            let r = column(c_data[..n_pts].to_vec())?;
            let g = column(c_data[n_pts..2 * n_pts].to_vec())?;
            let b = column(c_data[2 * n_pts..].to_vec())?;
            e.call(
                "plot3",
                vec![
                    cx_col.clone(),
                    cy_col.clone(),
                    r,
                    Value::Text("r".into()),
                    cx_col.clone(),
                    cy_col.clone(),
                    g,
                    Value::Text("g".into()),
                    cx_col,
                    cy_col,
                    b,
                    Value::Text("b".into()),
                ],
                out,
            )?;
        }
    }
    Ok(())
}
