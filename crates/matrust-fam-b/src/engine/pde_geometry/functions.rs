//! Geometry functions. The public documentation gives them three call forms:
//! `ne = g()`, `d = g(bs)` with one column [start; end; left; right] per edge,
//! and `[x,y] = g(bs,s)` with points of the edges `bs` at the parameters `s`.
//! `squareg` and `circleg` are builtins; a function handle of the same form is
//! turned into a decomposed geometry matrix by sampling its edges.
use super::super::{Engine, Execution, Value};
use super::MAX_PIECES;
use crate::{Array, FunctionHandle, Matrix, Result};
use std::f64::consts::FRAC_PI_2;

const BUILTIN_EDGES: usize = 4;
/// Points compared with the line or circle through the first, middle and last.
const SAMPLES: usize = 17;
/// Largest distance from that curve and between joined end points, relative to
/// the size of the geometry.
const TOLERANCE: f64 = 1e-9;

pub(super) fn call(name: &str, args: &[Value], count: usize) -> Result<Vec<Value>> {
    let real = |v: &Value| -> Result<Matrix> {
        match v {
            Value::Matrix(m) | Value::Container(Array::Numeric(m)) => Ok(m.clone()),
            _ => Err(format!("{name}: expected real numeric inputs")),
        }
    };
    if count > 1 && args.len() != 2 {
        return Err(format!("{name}: too many output arguments"));
    }
    let [bs, rest @ ..] = args else {
        return Ok(vec![Value::Matrix(Matrix::scalar(BUILTIN_EDGES as f64))]);
    };
    let bs = real(bs)?;
    let edge = |b: f64| -> Result<usize> {
        if b.fract() == 0. && (1. ..=BUILTIN_EDGES as f64).contains(&b) {
            Ok(b as usize)
        } else {
            Err(format!(
                "{name}: edge numbers must be integers from 1 to {BUILTIN_EDGES}"
            ))
        }
    };
    let edges = bs
        .data()
        .iter()
        .map(|&b| edge(b))
        .collect::<Result<Vec<_>>>()?;
    match rest {
        [] => {
            let columns = edges.iter().flat_map(|&k| match name {
                // The square runs clockwise, so its inside is on the right.
                "squareg" => [0., 1., 0., 1.],
                _ => [(k - 1) as f64 * FRAC_PI_2, k as f64 * FRAC_PI_2, 1., 0.],
            });
            let d = Matrix::from_column_vec(4, edges.len(), columns.collect())?;
            Ok(vec![Value::Matrix(d)])
        }
        [s] => {
            let s = real(s)?;
            if edges.len() != 1 && edges.len() != s.len() {
                return Err(format!("{name}: bs must be one edge or have the size of s"));
            }
            let points: Vec<[f64; 2]> = s
                .data()
                .iter()
                .enumerate()
                .map(|(i, &t)| point(name, edges[if edges.len() == 1 { 0 } else { i }], t))
                .collect();
            (0..2)
                .map(|axis| {
                    let data = points.iter().map(|p| p[axis]).collect();
                    let m = Matrix::from_column_vec(s.rows(), s.len() / s.rows().max(1), data)?;
                    Ok(Value::Matrix(if s.is_nd() {
                        m.with_dims(&s.dims())?
                    } else {
                        m
                    }))
                })
                .take(count.max(1))
                .collect()
        }
        _ => Err(format!("{name}: expected at most two inputs")),
    }
}

fn point(name: &str, edge: usize, t: f64) -> [f64; 2] {
    match (name, edge) {
        ("squareg", 1) => [2. * t - 1., 1.],
        ("squareg", 2) => [1., 1. - 2. * t],
        ("squareg", 3) => [1. - 2. * t, -1.],
        ("squareg", _) => [-1., 2. * t - 1.],
        _ => [t.cos(), t.sin()],
    }
}

/// The dl matrix of a geometry given as a function handle or function name;
/// `None` for every other kind of value.
pub(crate) fn function_dl(
    e: &mut Engine,
    value: &Value,
    who: &str,
    out: &mut Execution,
) -> Result<Option<Matrix>> {
    let handle = match value {
        Value::Container(Array::Handle(handle)) => handle.clone(),
        Value::Text(name) | Value::QuotedString(name) => FunctionHandle::named(name),
        _ => return Ok(None),
    };
    let mut call = |args: Vec<Value>, count: usize| -> Result<Vec<Matrix>> {
        let values = e.call_handle(&handle, args, count, None, out)?;
        if values.len() < count {
            return Err(format!(
                "{who}: the geometry function must return {count} output(s)"
            ));
        }
        values
            .into_iter()
            .take(count)
            .map(|v| match v {
                Value::Matrix(m) | Value::Container(Array::Numeric(m))
                    if m.data().iter().all(|x| x.is_finite()) =>
                {
                    Ok(m)
                }
                _ => Err(format!(
                    "{who}: the geometry function must return finite real numbers"
                )),
            })
            .collect()
    };
    let count = call(Vec::new(), 1)?.remove(0);
    let n = match count.data() {
        &[n] if n.fract() == 0. && (1. ..=MAX_PIECES as f64).contains(&n) => n as usize,
        _ => {
            return Err(format!(
                "{who}: a geometry function without inputs must return its number of edges"
            ));
        }
    };
    let numbers = Matrix::from_column_vec(1, n, (1..=n).map(|k| k as f64).collect())?;
    let d = call(vec![Value::Matrix(numbers)], 1)?.remove(0);
    if d.rows() != 4 || d.cols() != n || d.is_nd() {
        return Err(format!(
            "{who}: the geometry function must return a 4-by-{n} matrix for its {n} edges"
        ));
    }
    let mut curves = Vec::with_capacity(n);
    for k in 0..n {
        let (start, end) = (d.get(0, k), d.get(1, k));
        let at = |i: usize| start + (end - start) * i as f64 / (SAMPLES - 1) as f64;
        let s = Matrix::from_column_vec(1, SAMPLES, (0..SAMPLES).map(at).collect())?;
        let edge = Value::Matrix(Matrix::scalar((k + 1) as f64));
        let xy = call(vec![edge, Value::Matrix(s)], 2)?;
        if xy.iter().any(|m| m.len() != SAMPLES) {
            return Err(format!(
                "{who}: the outputs x and y of the geometry function must have the size of s"
            ));
        }
        let points = xy[0].data().iter().zip(xy[1].data());
        curves.push(points.map(|(&x, &y)| [x, y]).collect::<Vec<_>>());
    }
    let size = curves
        .iter()
        .flatten()
        .flatten()
        .fold(f64::MIN_POSITIVE, |size, v| size.max(v.abs()));
    let mut corners: Vec<[f64; 2]> = Vec::new();
    let mut corner = |p: [f64; 2]| {
        let close = |q: &&[f64; 2]| (q[0] - p[0]).hypot(q[1] - p[1]) <= TOLERANCE * size;
        corners.iter().find(close).copied().unwrap_or_else(|| {
            corners.push(p);
            p
        })
    };
    let mut dl = Vec::with_capacity(10 * n);
    for (k, points) in curves.iter().enumerate() {
        let shape = edge_shape(points, TOLERANCE * size).ok_or_else(|| {
            format!(
                "{who}: edge {} of the geometry function is neither a straight line nor a circular arc; build other shapes with decsg",
                k + 1
            )
        })?;
        let (mut from, mut to) = (corner(points[0]), corner(points[SAMPLES - 1]));
        let (mut left, mut right) = (d.get(2, k), d.get(3, k));
        // Circle arcs are stored counter-clockwise.
        if matches!(
            shape,
            Shape::Arc {
                clockwise: true,
                ..
            }
        ) {
            std::mem::swap(&mut from, &mut to);
            std::mem::swap(&mut left, &mut right);
        }
        let (code, centre, radius) = match shape {
            Shape::Line => (2., [0., 0.], 0.),
            Shape::Arc { centre, radius, .. } => (1., centre, radius),
        };
        dl.extend([
            code, from[0], to[0], from[1], to[1], left, right, centre[0], centre[1], radius,
        ]);
    }
    Matrix::from_column_vec(10, n, dl).map(Some)
}

enum Shape {
    Line,
    Arc {
        centre: [f64; 2],
        radius: f64,
        clockwise: bool,
    },
}

fn edge_shape(points: &[[f64; 2]], tolerance: f64) -> Option<Shape> {
    let sub = |p: [f64; 2], q: [f64; 2]| [p[0] - q[0], p[1] - q[1]];
    let cross = |p: [f64; 2], q: [f64; 2]| p[0] * q[1] - p[1] * q[0];
    let dot = |p: [f64; 2], q: [f64; 2]| p[0] * q[0] + p[1] * q[1];
    let first = points[0];
    let chord = sub(points[points.len() - 1], first);
    let length = chord[0].hypot(chord[1]);
    if length <= tolerance {
        return None;
    }
    let steps = || points.windows(2).map(|w| sub(w[1], w[0]));
    if points
        .iter()
        .all(|&p| cross(chord, sub(p, first)).abs() <= tolerance * length)
    {
        return steps()
            .all(|step| dot(step, chord) > 0.)
            .then_some(Shape::Line);
    }
    // Circle through the first, middle and last point.
    let middle = sub(points[points.len() / 2], first);
    let twice_area = 2. * cross(middle, chord);
    let (m2, c2) = (dot(middle, middle), dot(chord, chord));
    let offset = [
        (chord[1] * m2 - middle[1] * c2) / twice_area,
        (middle[0] * c2 - chord[0] * m2) / twice_area,
    ];
    let centre = [first[0] + offset[0], first[1] + offset[1]];
    let radius = offset[0].hypot(offset[1]);
    let clockwise = twice_area < 0.;
    let on_circle = points.iter().zip(points.iter().skip(1)).all(|(&p, &q)| {
        let (from, to) = (sub(p, centre), sub(q, centre));
        (to[0].hypot(to[1]) - radius).abs() <= tolerance && (cross(from, to) < 0.) == clockwise
    });
    (radius.is_finite() && on_circle).then_some(Shape::Arc {
        centre,
        radius,
        clockwise,
    })
}
