//! Two-dimensional streamline tracing on rectilinear meshgrid coordinates.
use super::{Engine, Execution, Value, line, numeric, row};
use crate::{Array, CellArray, GraphicsArray, Matrix, Result};
use std::sync::Arc;

#[allow(clippy::needless_range_loop)]
pub(super) fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let (data, opts) = match args.len() {
        4 | 6 => (args, None),
        5 | 7 => (&args[..args.len() - 1], args.last()),
        _ => {
            return Err(format!(
                "{name}: use a 2-D field and start points; 3-D forms are not supported"
            ));
        }
    };
    let (grid, field) = if data.len() == 6 {
        (Some((&data[0], &data[1])), &data[2..])
    } else {
        (None, data)
    };
    let u = numeric(e, &field[0], name)?;
    let v = numeric(e, &field[1], name)?;
    let sx = numeric(e, &field[2], name)?;
    let sy = numeric(e, &field[3], name)?;
    let (nr, nc) = (u.rows(), u.cols());
    if u.ndims() != 2
        || nr < 2
        || nc < 2
        || (nr, nc) != (v.rows(), v.cols())
        || v.ndims() != 2
        || sx.len() != sy.len()
        || sx.len() > crate::plot::MAX_PLOT_SERIES
    {
        return Err(format!(
            "{name}: field dimensions or start points are invalid"
        ));
    }
    let (xs, ys) = if let Some((x, y)) = grid {
        let x = numeric(e, x, name)?;
        let y = numeric(e, y, name)?;
        if x.ndims() != 2
            || y.ndims() != 2
            || (x.rows(), x.cols()) != (nr, nc)
            || (y.rows(), y.cols()) != (nr, nc)
        {
            return Err(format!(
                "{name}: X and Y must be meshgrid matrices matching U and V"
            ));
        }
        let xs = (0..nc).map(|j| x.get(0, j)).collect::<Vec<_>>();
        let ys = (0..nr).map(|i| y.get(i, 0)).collect::<Vec<_>>();
        for j in 0..nc {
            for i in 0..nr {
                if x.get(i, j) != xs[j] || y.get(i, j) != ys[i] {
                    return Err(format!(
                        "{name}: X and Y must be rectilinear meshgrid matrices"
                    ));
                }
            }
        }
        (xs, ys)
    } else {
        (
            (1..=nc).map(|i| i as f64).collect(),
            (1..=nr).map(|i| i as f64).collect(),
        )
    };
    let x_inc = xs[1] > xs[0];
    let y_inc = ys[1] > ys[0];
    if xs.iter().chain(&ys).any(|x| !x.is_finite())
        || xs
            .windows(2)
            .any(|w| if x_inc { w[1] <= w[0] } else { w[1] >= w[0] })
        || ys
            .windows(2)
            .any(|w| if y_inc { w[1] <= w[0] } else { w[1] >= w[0] })
    {
        return Err(format!(
            "{name}: grid coordinates must be finite and strictly monotonic"
        ));
    }
    let (xmin, xmax) = (xs[0].min(xs[nc - 1]), xs[0].max(xs[nc - 1]));
    let (ymin, ymax) = (ys[0].min(ys[nr - 1]), ys[0].max(ys[nr - 1]));
    let (step, maxvert) = if let Some(o) = opts {
        let o = numeric(e, o, name)?;
        if o.len() != 2
            || !o.data()[0].is_finite()
            || o.data()[0] <= 0.
            || !o.data()[1].is_finite()
            || o.data()[1] < 1.
            || o.data()[1].fract() != 0.
            || o.data()[1] > 10000.
        {
            return Err(format!(
                "{name}: options must be [positive step, maxvert] with maxvert at most 10000"
            ));
        }
        (o.data()[0], o.data()[1] as usize)
    } else {
        (0.1, 10000)
    };
    if sx
        .len()
        .checked_mul(maxvert)
        .is_none_or(|n| n > crate::plot::MAX_POINTS)
    {
        return Err(format!("{name}: vertex budget exceeded"));
    }
    let mut cells = Vec::new();
    let mut handles = Vec::new();
    for (&x0, &y0) in sx.data().iter().zip(sy.data()) {
        e.check_cancel()?;
        let mut x = x0;
        let mut y = y0;
        let mut xx = Vec::new();
        let mut yy = Vec::new();
        for k in 0..maxvert {
            if k.is_multiple_of(1024) {
                e.check_cancel()?;
            }
            if !x.is_finite() || !y.is_finite() || x < xmin || x > xmax || y < ymin || y > ymax {
                break;
            }
            xx.push(x);
            yy.push(y);
            let j = xs
                .partition_point(|q| if x_inc { *q <= x } else { *q >= x })
                .saturating_sub(1)
                .min(nc - 2);
            let i = ys
                .partition_point(|q| if y_inc { *q <= y } else { *q >= y })
                .saturating_sub(1)
                .min(nr - 2);
            let dx = xs[j + 1] - xs[j];
            let dy = ys[i + 1] - ys[i];
            let a = (x - xs[j]) / dx;
            let b = (y - ys[i]) / dy;
            let interp = |m: &Matrix| {
                (1. - a) * (1. - b) * m.get(i, j)
                    + a * (1. - b) * m.get(i, j + 1)
                    + (1. - a) * b * m.get(i + 1, j)
                    + a * b * m.get(i + 1, j + 1)
            };
            let vx = interp(&u) / dx;
            let vy = interp(&v) / dy;
            let speed = vx.hypot(vy);
            if !speed.is_finite() || speed == 0. {
                break;
            }
            let delta_x = step * vx / speed * dx;
            let delta_y = step * vy / speed * dy;
            let mut t: f64 = 1.;
            if delta_x > 0. {
                t = t.min((xmax - x) / delta_x);
            } else if delta_x < 0. {
                t = t.min((xmin - x) / delta_x);
            }
            if delta_y > 0. {
                t = t.min((ymax - y) / delta_y);
            } else if delta_y < 0. {
                t = t.min((ymin - y) / delta_y);
            }
            if t <= 1e-14 {
                break;
            }
            x = (x + t * delta_x).clamp(xmin, xmax);
            y = (y + t * delta_y).clamp(ymin, ymax);
        }
        if name == "stream2" {
            let n = xx.len();
            xx.extend(yy);
            cells.push(Arc::new(Array::Numeric(Matrix::from_column_vec(n, 2, xx)?)));
        } else {
            let h = line(e, &[row(&xx)?, row(&yy)?], out)?.remove(0);
            let Value::Container(Array::Graphics(h)) = h else {
                return Err("streamline: could not create line".into());
            };
            handles.push(h.get_linear(0)?.clone());
        }
    }
    let result = if name == "stream2" {
        Value::Container(Array::Cell(CellArray::from_shared(
            cells.len(),
            1,
            cells,
            &e.cancel,
        )?))
    } else {
        Value::Container(Array::Graphics(GraphicsArray::from_shared(
            handles.len(),
            1,
            handles,
            &e.cancel,
        )?))
    };
    Ok(vec![result])
}
