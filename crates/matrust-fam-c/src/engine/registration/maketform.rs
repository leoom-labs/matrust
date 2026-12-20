//! Legacy TFORM/RESAMPLER values. Public MathWorks documentation supplies
//! behaviour only; numerical oracles are independent NumPy calculations in
//! tool/refs/image/registration_maketform.py. No transformation objects and no
//! inverse matrices: inverse mapping solves a transposed homogeneous system.
use super::super::{Engine, Execution, Value};
use crate::{Array, CellArray, CharacterRow, FunctionHandle, Matrix, Result, StructArray};
use nalgebra::DMatrix;
use std::sync::Arc;

const MAX_DIMS: usize = 32;
const TFIELDS: [&str; 5] = [
    "ndims_in",
    "ndims_out",
    "forward_fcn",
    "inverse_fcn",
    "tdata",
];
const INTERNAL: [&str; 6] = [
    "matrustTformMatrixForward",
    "matrustTformMatrixInverse",
    "matrustTformBoxForward",
    "matrustTformBoxInverse",
    "matrustTformCompositeForward",
    "matrustTformCompositeInverse",
];

pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "maketform" | "tformfwd" | "tforminv" | "makeresampler"
    ) || INTERNAL.contains(&name)
}

pub(super) fn call(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    e.check_cancel()?;
    if matches!(name, "tformfwd" | "tforminv") {
        return transform(e, name, a, count, out);
    }
    super::max_outputs(count, 1)?;
    let v = match name {
        "maketform" => make(e, a)?,
        "makeresampler" => resampler(e, a)?,
        _ => internal(e, name, a, out)?,
    };
    e.check_cancel()?;
    Ok(vec![v])
}

fn num(v: &Value) -> Result<Matrix> {
    match v {
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => Ok(m.clone()),
        _ => Err("legacy transform: expected real double coordinates or parameters".into()),
    }
}
fn finite(v: &Value) -> Result<Matrix> {
    let m = num(v)?;
    if m.is_nd() || m.data().iter().any(|x| !x.is_finite()) {
        return Err("maketform: expected finite real 2-D parameters".into());
    }
    Ok(m)
}
fn dim(v: &Value) -> Result<usize> {
    let m = finite(v)?;
    if m.len() != 1 || !(1. ..=MAX_DIMS as f64).contains(&m.data()[0]) || m.data()[0].fract() != 0.
    {
        return Err(format!(
            "maketform: dimensions must be positive integers at most {MAX_DIMS}"
        ));
    }
    Ok(m.data()[0] as usize)
}
fn text(e: &Engine, v: &Value) -> Result<String> {
    super::text_arg(e, v)
        .map(|s| s.to_ascii_lowercase())
        .ok_or_else(|| "legacy transform: expected text option".into())
}
fn empty() -> Result<Array> {
    Ok(Matrix::filled(0, 0, 0.)?.into())
}
fn scalar(x: usize) -> Array {
    Matrix::scalar(x as f64).into()
}
fn string(e: &Engine, s: &str) -> Result<Array> {
    Ok(CharacterRow::from_units(s.encode_utf16().collect(), &e.cancel)?.into())
}
fn structure(e: &Engine, fields: &[&str], values: Vec<Array>) -> Result<Array> {
    Ok(StructArray::from_slots(
        1,
        1,
        fields.iter().map(|s| (*s).into()).collect(),
        values.into_iter().map(Arc::new).collect(),
        &e.cancel,
    )?
    .into())
}
fn handle_or_empty(v: &Array) -> Result<Option<FunctionHandle>> {
    match v {
        Array::Handle(h) => Ok(Some(h.clone())),
        Array::Numeric(m) if m.is_empty() => Ok(None),
        _ => Err("maketform: forward/inverse function must be a function handle or []".into()),
    }
}
fn field<'a>(s: &'a StructArray, name: &str) -> Result<&'a Array> {
    Ok(s.get(
        s.field_index(name)
            .ok_or_else(|| format!("legacy transform: missing field {name}"))?,
        0,
    )?
    .as_ref())
}
pub(super) fn tstruct(v: &Value) -> Result<&StructArray> {
    match v {
        Value::Container(Array::Struct(s)) if s.len() == 1 => Ok(s),
        _ => Err("legacy transform: expected a scalar TFORM struct".into()),
    }
}
pub(super) fn metadata(s: &StructArray) -> Result<(usize, usize)> {
    let ni = dim(&Value::Container(field(s, "ndims_in")?.clone()))?;
    let no = dim(&Value::Container(field(s, "ndims_out")?.clone()))?;
    handle_or_empty(field(s, "forward_fcn")?)?;
    handle_or_empty(field(s, "inverse_fcn")?)?;
    field(s, "tdata")?;
    Ok((ni, no))
}
fn tf(
    e: &Engine,
    ni: usize,
    no: usize,
    f: Option<usize>,
    i: Option<usize>,
    data: Array,
) -> Result<Value> {
    let h = |k: Option<usize>| -> Result<Array> {
        match k {
            Some(k) => Ok(FunctionHandle::named(INTERNAL[k]).into()),
            None => empty(),
        }
    };
    Ok(Value::Container(structure(
        e,
        &TFIELDS,
        vec![scalar(ni), scalar(no), h(f)?, h(i)?, data],
    )?))
}
fn dm(m: &Matrix) -> DMatrix<f64> {
    DMatrix::from_column_slice(m.rows(), m.cols(), m.data())
}
fn checked_matrix(e: &Engine, h: DMatrix<f64>) -> Result<Value> {
    e.check_cancel()?;
    if h.iter().any(|v| !v.is_finite()) || !h.clone().lu().is_invertible() {
        return Err("maketform: transformation matrix must be finite and nonsingular".into());
    }
    let n = h.nrows() - 1;
    let m = Matrix::from_column_slice(h.nrows(), h.ncols(), h.as_slice())?;
    tf(
        e,
        n,
        n,
        Some(0),
        Some(1),
        structure(e, &["T"], vec![m.into()])?,
    )
}
/// Per-axis centering/scaling keeps control-point solves well conditioned.
/// The returned matrices normalize and denormalize homogeneous row vectors.
fn normalized(m: &Matrix) -> Result<(Matrix, DMatrix<f64>, DMatrix<f64>)> {
    let n = m.cols();
    let mut values = m.data().to_vec();
    let mut to = DMatrix::identity(n + 1, n + 1);
    let mut from = to.clone();
    for c in 0..n {
        let col = &mut values[c * m.rows()..(c + 1) * m.rows()];
        let mean = col.iter().map(|x| x / m.rows() as f64).sum::<f64>();
        let scale = col.iter().map(|x| (x - mean).abs()).fold(0., f64::max);
        if !mean.is_finite() || !scale.is_finite() {
            return Err("maketform: point normalization overflow".into());
        }
        let scale = if scale == 0. { 1. } else { scale };
        for x in col {
            *x = (*x - mean) / scale;
        }
        to[(c, c)] = 1. / scale;
        to[(n, c)] = -mean / scale;
        from[(c, c)] = scale;
        from[(n, c)] = mean;
    }
    Ok((Matrix::from_column_vec(m.rows(), n, values)?, to, from))
}
fn fit(e: &Engine, projective: bool, u: &Value, x: &Value) -> Result<DMatrix<f64>> {
    let (u, x) = (finite(u)?, finite(x)?);
    let n = u.cols();
    if n == 0
        || n > MAX_DIMS
        || x.cols() != n
        || x.rows() != u.rows()
        || (projective && (n != 2 || u.rows() != 4))
        || (!projective && u.rows() != n + 1)
    {
        return Err(
            "maketform: point pairs must be (N+1)-by-N for affine or 4-by-2 for projective".into(),
        );
    }
    e.check_cancel()?;
    let (u, to_u, _) = normalized(&u)?;
    let (x, _, from_x) = normalized(&x)?;
    let solve = |a: DMatrix<f64>, b: DMatrix<f64>| -> Result<DMatrix<f64>> {
        let svd = a.svd(true, true);
        let max = svd.singular_values.max();
        let tol = max * f64::EPSILON * 128.;
        if max == 0. || svd.singular_values.iter().any(|v| *v <= tol) {
            return Err("maketform: singular or degenerate point pairs".into());
        }
        svd.solve(&b, tol).map_err(|s| format!("maketform: {s}"))
    };
    let mut h = DMatrix::identity(n + 1, n + 1);
    if !projective {
        let a = DMatrix::from_fn(n + 1, n + 1, |r, c| {
            if c == n {
                1.
            } else {
                u.data()[r + c * u.rows()]
            }
        });
        let c = solve(a, dm(&x))?;
        h.columns_mut(0, n).copy_from(&c);
    } else {
        // Homogeneous DLT: the last row is zero so the 9-by-9 SVD keeps
        // the null vector even when the normalized origin lies on a horizon.
        let mut a = DMatrix::zeros(9, 9);
        for r in 0..4 {
            let (u, v, x, y) = (u.data()[r], u.data()[r + 4], x.data()[r], x.data()[r + 4]);
            for (row, offset, z) in [(2 * r, 0, x), (2 * r + 1, 3, y)] {
                a[(row, offset)] = u;
                a[(row, offset + 1)] = v;
                a[(row, offset + 2)] = 1.;
                a[(row, 6)] = -u * z;
                a[(row, 7)] = -v * z;
                a[(row, 8)] = -z;
            }
        }
        let svd = a.svd(false, true);
        if svd.singular_values[7] <= svd.singular_values[0] * f64::EPSILON * 128. {
            return Err("maketform: singular or degenerate point pairs".into());
        }
        let vt = svd.v_t.ok_or("maketform: homography SVD failed")?;
        h = DMatrix::from_fn(3, 3, |r, c| vt[(8, c * 3 + r)]);
    }
    let svd = h.clone().svd(false, false);
    if svd.singular_values.min() <= svd.singular_values.max() * f64::EPSILON * 128. {
        return Err("maketform: singular output point geometry".into());
    }
    let mut h = to_u * h * from_x;
    let w = h[(n, n)];
    if !w.is_finite() || w == 0. {
        return Err("maketform: projective final matrix element must be nonzero".into());
    }
    h /= w;
    Ok(h)
}
fn make(e: &Engine, a: &[Value]) -> Result<Value> {
    let Some((kind, rest)) = a.split_first() else {
        return Err("maketform: expected a transformation type".into());
    };
    match (text(e, kind)?.as_str(), rest) {
        (kind @ ("affine" | "projective"), [m]) => {
            let m = finite(m)?;
            let n = m.rows().saturating_sub(1);
            if n == 0 || n > MAX_DIMS || (m.cols() != n+1 && !(kind == "affine" && m.cols() == n)) {
                return Err("maketform: matrix must be (N+1)-by-(N+1), or (N+1)-by-N for affine".into());
            }
            let h = DMatrix::from_fn(n+1, n+1, |r,c| if c < m.cols() { m.data()[r+c*m.rows()] } else { if r == n { 1. } else { 0. } });
            if kind == "affine" && (0..=n).any(|r| h[(r,n)] != if r == n { 1. } else { 0. }) {
                return Err("maketform: affine last column must be [zeros(N,1);1]".into());
            }
            if kind == "projective" && h[(n,n)] == 0. { return Err("maketform: projective final matrix element must be nonzero".into()); }
            checked_matrix(e, h)
        }
        (kind @ ("affine" | "projective"), [u, x]) => checked_matrix(e, fit(e, kind == "projective", u, x)?),
        ("custom", [ni, no, f, i, data]) => {
            let (ni, no) = (dim(ni)?, dim(no)?);
            let (f, i) = (f.clone().array(&e.cancel)?, i.clone().array(&e.cancel)?);
            let (fh, ih) = (handle_or_empty(&f)?, handle_or_empty(&i)?);
            if fh.is_none() && ih.is_none() { return Err("maketform: at least one forward/inverse function is required".into()); }
            Ok(Value::Container(structure(e, &TFIELDS, vec![scalar(ni), scalar(no), f, i, data.clone().array(&e.cancel)?])?))
        }
        ("box", [size, low, high]) => {
            let s = finite(size)?;
            if s.is_empty() || s.len() > MAX_DIMS || (s.rows() != 1 && s.cols() != 1) || s.data().iter().any(|v| *v < 1. || v.fract() != 0.) {
                return Err("maketform: tsize must be a vector of positive integers".into());
            }
            let (lo, hi) = (finite(low)?, finite(high)?);
            if lo.len() != s.len() || hi.len() != s.len() || (lo.rows() != 1 && lo.cols() != 1) || (hi.rows() != 1 && hi.cols() != 1) { return Err("maketform: box corner vectors must match tsize".into()); }
            box_tf(e, &vec![1.; s.len()], s.data(), lo.data(), hi.data())
        }
        ("box", [input, output]) => {
            let (i,o) = (finite(input)?, finite(output)?);
            if i.rows() != 2 || o.rows() != 2 || i.cols() != o.cols() || i.cols() == 0 || i.cols() > MAX_DIMS {
                return Err("maketform: box corners must be matching 2-by-N matrices".into());
            }
            if (0..i.cols()).any(|c| (i.data()[2*c] == i.data()[2*c+1]) != (o.data()[2*c] == o.data()[2*c+1])) { return Err("maketform: singular box bounds".into()); }
            let row = |m: &Matrix, r: usize| (0..m.cols()).map(|c| m.data()[2*c+r]).collect::<Vec<_>>();
            box_tf(e, &row(&i,0), &row(&i,1), &row(&o,0), &row(&o,1))
        }
        ("composite", parts) if !parts.is_empty() => composite(e, parts),
        _ => Err("maketform: unsupported type or ill-formed arguments (affine, projective, custom, box, composite)".into()),
    }
}
fn box_tf(e: &Engine, il: &[f64], ih: &[f64], ol: &[f64], oh: &[f64]) -> Result<Value> {
    let n = il.len();
    let mut scale = Vec::with_capacity(n);
    let mut shift = Vec::with_capacity(n);
    for k in 0..n {
        let s = if ih[k] == il[k] {
            1.
        } else {
            (oh[k] - ol[k]) / (ih[k] - il[k])
        };
        if s == 0. || !s.is_finite() {
            return Err("maketform: singular box bounds".into());
        }
        scale.push(s);
        shift.push(ol[k] - s * il[k]);
    }
    if shift.iter().any(|v| !v.is_finite()) {
        return Err("maketform: nonfinite box offset".into());
    }
    tf(
        e,
        n,
        n,
        Some(2),
        Some(3),
        structure(
            e,
            &["scale", "shift"],
            vec![
                Matrix::from_column_vec(1, n, scale)?.into(),
                Matrix::from_column_vec(1, n, shift)?.into(),
            ],
        )?,
    )
}
fn composite(e: &Engine, parts: &[Value]) -> Result<Value> {
    let mut ts = Vec::new();
    for v in parts {
        let Value::Container(Array::Struct(s)) = v else {
            return Err("maketform: composite requires TFORM structs".into());
        };
        if s.rows() != 1 && s.cols() != 1 {
            return Err("maketform: composite requires a struct vector".into());
        }
        // Check before materializing individual structs. Container admission
        // also checks their retained data, nodes and nesting depth below.
        if s.len() > crate::script_containers::MAX_CELL_SLOTS / TFIELDS.len() - ts.len() {
            return Err("maketform: composite exceeds the transform slot limit".into());
        }
        for k in 0..s.len() {
            ts.push(s.element(k, &e.cancel)?);
        }
    }
    if ts.is_empty() {
        return Err("maketform: composite requires at least one transform".into());
    }
    let mut dims = Vec::new();
    let mut f = true;
    let mut i = true;
    for t in &ts {
        dims.push(metadata(t)?);
        f &= handle_or_empty(field(t, "forward_fcn")?)?.is_some();
        i &= handle_or_empty(field(t, "inverse_fcn")?)?.is_some();
    }
    if dims.windows(2).any(|d| d[0].0 != d[1].1) {
        return Err("maketform: incompatible composite dimensions".into());
    }
    let data = CellArray::from_shared(
        1,
        ts.len(),
        ts.into_iter().map(|s| Arc::new(Array::Struct(s))).collect(),
        &e.cancel,
    )?;
    tf(
        e,
        dims.last().unwrap().0,
        dims[0].1,
        f.then_some(4),
        i.then_some(5),
        data.into(),
    )
}

/// Invoke every built-in and user mapping through the ordinary handle path.
pub(super) fn apply(
    e: &mut Engine,
    t: &Value,
    u: Matrix,
    forward: bool,
    out: &mut Execution,
) -> Result<Matrix> {
    let s = tstruct(t)?;
    let (ni, no) = metadata(s)?;
    let (ni, no) = if forward { (ni, no) } else { (no, ni) };
    if u.cols() != ni || u.is_nd() {
        return Err("legacy transform: coordinate column count must match dimensions".into());
    }
    Matrix::checked_len(u.rows(), no)?;
    let h = handle_or_empty(field(
        s,
        if forward {
            "forward_fcn"
        } else {
            "inverse_fcn"
        },
    )?)?
    .ok_or_else(|| {
        format!(
            "legacy transform: missing {} function",
            if forward { "forward" } else { "inverse" }
        )
    })?;
    let rows = u.rows();
    let mut result = e.call_handle(&h, vec![Value::Matrix(u), t.clone()], 1, None, out)?;
    if result.len() != 1 {
        return Err("legacy transform: callback must return one coordinate matrix".into());
    }
    let m = num(&result.remove(0))?;
    if m.is_nd() || m.rows() != rows || m.cols() != no {
        return Err("legacy transform: callback returned wrong coordinate shape".into());
    }
    Ok(m)
}
fn transform(
    e: &mut Engine,
    name: &str,
    a: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let (t, coords) = match a {
        [t, rest @ ..] if tstruct(t).is_ok() => (t, rest),
        [u, t] if tstruct(t).is_ok() => (t, std::slice::from_ref(u)),
        _ => return Err(format!("{name}: expected TFORM and coordinates")),
    };
    let (ni, no) = metadata(tstruct(t)?)?;
    let forward = name == "tformfwd";
    let (ni, no) = if forward { (ni, no) } else { (no, ni) };
    if count > 1 && count != no {
        return Err(format!("{name}: output count must be one or {no}"));
    }
    let (u, mut shape) = if let [packed] = coords {
        let m = num(packed)?;
        let mut shape = m.dims().into_owned();
        // In one dimension a single array is itself the coordinate array.
        if ni == 1 {
            // A 2-D m-by-1 input is also the documented packed matrix form:
            // a dimension-changing map returns m-by-ndims_out in that case.
            if shape.len() == 2 && shape[1] == 1 {
                shape.pop();
            }
            (m.reshape(m.len(), 1)?, shape)
        } else {
            if shape.pop() != Some(ni) {
                return Err(format!("{name}: final coordinate dimension must be {ni}"));
            }
            let rows = shape.iter().product();
            (m.reshape(rows, ni)?, shape)
        }
    } else {
        if coords.len() != ni {
            return Err(format!("{name}: coordinate array count must match {ni}"));
        }
        let ms = coords.iter().map(num).collect::<Result<Vec<_>>>()?;
        let shape = ms[0].dims().into_owned();
        let rows = ms[0].len();
        Matrix::checked_len(rows, ni)?;
        if ms.iter().any(|m| m.dims().as_ref() != shape) {
            return Err(format!("{name}: coordinate arrays must have the same size"));
        }
        let mut data = Vec::with_capacity(rows * ni);
        for m in ms {
            e.check_cancel()?;
            data.extend_from_slice(m.data());
        }
        (Matrix::from_column_vec(rows, ni, data)?, shape)
    };
    let x = apply(e, t, u, forward, out)?;
    if count <= 1 {
        if no != 1 {
            shape.push(no);
        }
        if shape.len() == 1 {
            shape.push(1);
        }
        Ok(vec![Value::Matrix(
            x.reshape(shape[0], shape[1..].iter().product())?
                .with_dims(&shape)?,
        )])
    } else {
        if shape.len() == 1 {
            shape.push(1);
        }
        (0..no)
            .map(|k| {
                let data = x.data()[k * x.rows()..(k + 1) * x.rows()].to_vec();
                Ok(Value::Matrix(
                    Matrix::from_column_vec(shape[0], shape[1..].iter().product(), data)?
                        .with_dims(&shape)?,
                ))
            })
            .collect()
    }
}
fn internal(e: &mut Engine, name: &str, a: &[Value], out: &mut Execution) -> Result<Value> {
    let [u, t] = a else {
        return Err("legacy mapping: expected coordinates and TFORM".into());
    };
    let u = num(u)?;
    let s = tstruct(t)?;
    let (ni, no) = metadata(s)?;
    let forward = name.ends_with("Forward");
    if ni != no && !name.contains("Composite") {
        return Err("legacy mapping: built-in dimensions must agree".into());
    }
    let input = if forward { ni } else { no };
    // Composite callbacks carry the original child directions in tdata.
    // After fliptform swaps the outer metadata, each child's apply() checks
    // its own input shape, and the outer apply() checks the final shape.
    if !name.contains("Composite") && (u.is_nd() || u.cols() != input) {
        return Err("legacy mapping: coordinate column count mismatch".into());
    }
    let data = field(s, "tdata")?;
    if name.contains("Composite") {
        let Array::Cell(ts) = data else {
            return Err("legacy mapping: invalid composite tdata".into());
        };
        let mut x = u;
        let order: Vec<_> = if forward {
            (0..ts.len()).rev().collect()
        } else {
            (0..ts.len()).collect()
        };
        for k in order {
            e.check_cancel()?;
            x = apply(
                e,
                &Value::Container(ts.get_linear(k)?.as_ref().clone()),
                x,
                forward,
                out,
            )?;
        }
        return Ok(Value::Matrix(x));
    }
    let Array::Struct(d) = data else {
        return Err("legacy mapping: invalid tdata".into());
    };
    let len = Matrix::checked_len(u.rows(), input)?;
    let x = if name.contains("Box") {
        let scale = finite(&Value::Container(field(d, "scale")?.clone()))?;
        let shift = finite(&Value::Container(field(d, "shift")?.clone()))?;
        if scale.len() != input || shift.len() != input || scale.data().contains(&0.) {
            return Err("legacy mapping: invalid box parameters".into());
        }
        let mut values = Vec::with_capacity(len);
        for c in 0..input {
            for r in 0..u.rows() {
                if r.is_multiple_of(4096) {
                    e.check_cancel()?;
                }
                let v = u.data()[r + c * u.rows()];
                let (s, b) = (scale.data()[c], shift.data()[c]);
                values.push(if forward { v * s + b } else { (v - b) / s });
            }
        }
        Matrix::from_column_vec(u.rows(), input, values)?
    } else {
        let h = finite(&Value::Container(field(d, "T")?.clone()))?;
        if h.rows() != input + 1 || h.cols() != input + 1 {
            return Err("legacy mapping: invalid homogeneous matrix".into());
        }
        let h = dm(&h);
        let lu = h.transpose().lu();
        if !lu.is_invertible() {
            return Err("legacy mapping: singular transformation".into());
        }
        let mut values = vec![0.; len];
        for start in (0..u.rows()).step_by(4096) {
            e.check_cancel()?;
            let end = (start + 4096).min(u.rows());
            let p = DMatrix::from_fn(input + 1, end - start, |r, c| {
                if r == input {
                    1.
                } else {
                    u.data()[start + c + r * u.rows()]
                }
            });
            let q = if forward {
                h.transpose() * p
            } else {
                lu.solve(&p)
                    .ok_or("legacy mapping: singular transformation")?
            };
            for c in 0..end - start {
                for r in 0..input {
                    values[start + c + r * u.rows()] = q[(r, c)] / q[(input, c)];
                }
            }
        }
        Matrix::from_column_vec(u.rows(), input, values)?
    };
    Ok(Value::Matrix(x))
}

// rdata deliberately retains the documented interpolant specification rather
// than an undocumented lookup-table layout. Piece 13b can read rdata.interpolant.
fn kernel(e: &Engine, a: &Array, depth: usize) -> Result<usize> {
    if depth > 2 {
        return Err("makeresampler: nested interpolant lists are unsupported".into());
    }
    if let Ok(s) = text(e, &Value::Container(a.clone())) {
        return if ["nearest", "linear", "cubic"].contains(&s.as_str()) {
            Ok(0)
        } else {
            Err("makeresampler: unknown interpolant".into())
        };
    }
    let Array::Cell(c) = a else {
        return Err("makeresampler: expected interpolant name or cell".into());
    };
    if c.is_empty() || (c.rows() != 1 && c.cols() != 1) || c.len() > MAX_DIMS {
        return Err(
            "makeresampler: interpolant cell must be a nonempty vector of at most 32 kernels"
                .into(),
        );
    }
    if c.len() == 2
        && let Array::Numeric(w) = c.get_linear(0)?.as_ref()
    {
        if w.len() != 1 || !w.data()[0].is_finite() || w.data()[0] <= 0. {
            return Err("makeresampler: kernel half width must be positive and finite".into());
        }
        match c.get_linear(1)?.as_ref() {
            Array::Handle(_) => {}
            Array::Numeric(m)
                if !m.is_nd()
                    && m.len() >= 2
                    && (m.rows() == 1 || m.cols() == 1)
                    && m.data().iter().all(|x| x.is_finite()) => {}
            _ => {
                return Err(
                    "makeresampler: kernel must be a function handle or finite sample vector"
                        .into(),
                );
            }
        }
        return Ok(0);
    }
    for k in 0..c.len() {
        if kernel(e, c.get_linear(k)?, depth + 1)? != 0 {
            return Err("makeresampler: each dimension needs one kernel".into());
        }
    }
    Ok(c.len())
}
fn resampler(e: &Engine, a: &[Value]) -> Result<Value> {
    let [interpolant, pad] = a else {
        return Err("makeresampler: expected interpolant and padmethod".into());
    };
    let pad = text(e, pad)?;
    if !["bound", "fill", "replicate", "circular", "symmetric"].contains(&pad.as_str()) {
        return Err("makeresampler: unknown padmethod".into());
    }
    let spec = interpolant.clone().array(&e.cancel)?;
    let n = kernel(e, &spec, 0)?;
    let rdata = structure(e, &["interpolant"], vec![spec])?;
    Ok(Value::Container(structure(
        e,
        &["ndims", "padmethod", "resamp_fcn", "rdata"],
        vec![
            Matrix::scalar(if n == 0 { f64::INFINITY } else { n as f64 }).into(),
            string(e, &pad)?,
            FunctionHandle::named("matrustResampleSeparable").into(),
            rdata,
        ],
    )?))
}
