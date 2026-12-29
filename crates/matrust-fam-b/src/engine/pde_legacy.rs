//! Legacy 2-D PDE mesh, interpolation, and eigenvalue builtins:
//! `initmesh`, `refinemesh`, `pdeInterpolant`, `evaluate`, and `sptarn`.
use super::{
    Engine, Execution, Value,
    objects::{self, ObjExtAssign, ObjExtMethod, SharedObjectState},
    pde_geometry::Geometry2,
    pde_mesher::{self, MeshOpts},
    pde_solve::eigen::solve_gen_sym_interval,
};
use crate::sparse::{SparseMatrix, SparseValues};
use crate::{Array, Matrix, Result, StructArray};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) const INTERPOLANT_CLASS: &str = "pdeInterpolant";

pub(crate) const INTERPOLANT_PROPERTIES: [&str; 3] = ["Points", "Triangles", "Values"];

/// Upper bound on vertices produced by `refinemesh`.
const MAX_REFINE_NODES: usize = 2_000_000;

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Execution cancelled".into())
    } else {
        Ok(())
    }
}

pub(super) fn call(
    e: &mut Engine,
    name: &str,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    match name {
        "initmesh" => initmesh(e, args, count, out),
        "refinemesh" => refinemesh(e, args, count),
        "pdeInterpolant" => {
            if count > 1 {
                return Err("pdeInterpolant: too many output arguments".into());
            }
            let obj = pde_interpolant(e, args)?;
            Ok(if count == 0 { vec![] } else { vec![obj] })
        }
        "evaluate" => {
            if count > 1 {
                return Err("evaluate: too many output arguments".into());
            }
            let out = evaluate(e, args)?;
            Ok(if count == 0 { vec![] } else { vec![out] })
        }
        "sptarn" => sptarn(e, args, count),
        _ => Err(format!("Unknown legacy PDE function {name}")),
    }
}

// ---------------------------------------------------------------------------
// Helpers

fn text_value(v: &Value) -> Option<String> {
    match v {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(Array::Character(c)) if c.rows() <= 1 => {
            Some(String::from_utf16_lossy(c.units()))
        }
        Value::Container(Array::Str(s)) if s.len() == 1 => {
            s.data()[0].as_deref().map(str::to_owned)
        }
        _ => None,
    }
}

fn logical_to_matrix(l: &crate::LogicalMatrix) -> Result<Matrix> {
    let data: Vec<f64> = l.data().iter().map(|&b| f64::from(b)).collect();
    let m = Matrix::from_column_vec(l.rows(), l.cols(), data)?;
    if l.is_nd() {
        m.with_dims(&l.dims())
    } else {
        Ok(m)
    }
}

fn real_matrix(v: &Value, who: &str) -> Result<Matrix> {
    let m = match v {
        Value::Matrix(m) => m.clone(),
        Value::Logical(l) => logical_to_matrix(l)?,
        Value::Complex(_) => return Err(format!("{who}: complex input is not supported")),
        _ => return Err(format!("{who}: expected a real numeric matrix")),
    };
    if m.is_nd() {
        return Err(format!("{who}: expected a 2-D matrix"));
    }
    Ok(m)
}

fn finite_scalar_or_inf(v: &Value, who: &str) -> Result<f64> {
    let m = real_matrix(v, who)?;
    if m.len() != 1 {
        return Err(format!("{who}: expected a real scalar"));
    }
    let x = m.data()[0];
    if x.is_nan() {
        return Err(format!("{who}: expected a real scalar"));
    }
    Ok(x)
}

fn geometry_bbox_diagonal(g: &Geometry2) -> f64 {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for edge in &g.edges {
        for k in 0..=16 {
            let p = edge.point_at(f64::from(k) / 16.0);
            lo[0] = lo[0].min(p[0]);
            lo[1] = lo[1].min(p[1]);
            hi[0] = hi[0].max(p[0]);
            hi[1] = hi[1].max(p[1]);
        }
    }
    if !(lo[0].is_finite() && lo[1].is_finite() && hi[0].is_finite() && hi[1].is_finite()) {
        return 0.0;
    }
    (hi[0] - lo[0]).hypot(hi[1] - lo[1])
}

fn parse_index_1based(v: f64, max: usize, who: &str) -> Result<usize> {
    if !v.is_finite() || v < 1.0 || v.fract() != 0.0 || v > max as f64 {
        return Err(format!("{who}: index {v} out of range 1..={max}"));
    }
    Ok((v as usize) - 1)
}

// ---------------------------------------------------------------------------
// sptarn(A, B, lb, ub [, spd, tolconv, jmax, maxmul])

fn value_to_real_sparse(v: &Value, who: &str, cancel: &AtomicBool) -> Result<SparseMatrix> {
    match v {
        Value::Container(Array::Sparse(s)) => match s.values() {
            SparseValues::Double(_) => Ok(s.clone()),
            SparseValues::Logical(flags) => {
                let vals: Vec<f64> = flags.iter().map(|&b| f64::from(b)).collect();
                SparseMatrix::from_parts(
                    s.rows(),
                    s.cols(),
                    s.colptr().to_vec(),
                    s.rowidx().to_vec(),
                    SparseValues::Double(vals),
                )
            }
        },
        Value::Matrix(m) | Value::Container(Array::Numeric(m)) => {
            if m.is_nd() {
                return Err(format!("{who}: expected a 2-D matrix"));
            }
            SparseMatrix::from_dense(m, cancel)
        }
        Value::Logical(l) | Value::Container(Array::Logical(l)) => {
            if l.is_nd() {
                return Err(format!("{who}: expected a 2-D matrix"));
            }
            let m = logical_to_matrix(l)?;
            SparseMatrix::from_dense(&m, cancel)
        }
        Value::Container(Array::Typed(t)) => {
            let m = t.to_matrix()?;
            if m.is_nd() {
                return Err(format!("{who}: expected a 2-D matrix"));
            }
            SparseMatrix::from_dense(&m, cancel)
        }
        Value::Complex(_) | Value::Container(Array::Complex(_)) => {
            Err(format!("{who}: complex matrices are not supported yet"))
        }
        _ => Err(format!("{who}: expected a real sparse or dense matrix")),
    }
}

fn is_sparse_symmetric(s: &SparseMatrix, tol_rel: f64) -> bool {
    if s.rows() != s.cols() {
        return false;
    }
    let vals = match s.values() {
        SparseValues::Double(v) => v,
        SparseValues::Logical(_) => return false,
    };
    let scale = vals.iter().fold(0.0_f64, |acc, &v| acc.max(v.abs()));
    if scale == 0.0 {
        return true;
    }
    let tol = tol_rel * scale;
    let rows = s.rowidx();
    for j in 0..s.cols() {
        for k in s.column(j) {
            let i = rows[k];
            if i == j {
                continue;
            }
            let v_ij = vals[k];
            let col_i = s.column(i);
            let r_slice = &rows[col_i.clone()];
            let v_ji = match r_slice.binary_search(&j) {
                Ok(pos) => vals[col_i.start + pos],
                Err(_) => 0.0,
            };
            if (v_ij - v_ji).abs() > tol {
                return false;
            }
        }
    }
    true
}

fn optional_scalar(v: &Value, who: &str) -> Result<Option<f64>> {
    let m = real_matrix(v, who)?;
    if m.is_empty() {
        return Ok(None);
    }
    if m.len() != 1 {
        return Err(format!("{who}: expected a real scalar or []"));
    }
    let x = m.data()[0];
    if x.is_nan() {
        return Err(format!("{who}: expected a real scalar"));
    }
    Ok(Some(x))
}

fn sptarn(e: &mut Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    if count > 3 {
        return Err("sptarn: too many output arguments".into());
    }
    if args.len() < 4 {
        return Err(
            "sptarn: Not enough input arguments. Expected sptarn(A, B, lb, ub, ...).".into(),
        );
    }
    if args.len() > 8 {
        return Err("sptarn: Too many input arguments.".into());
    }
    check_cancel(&e.cancel)?;

    let a_sp = value_to_real_sparse(&args[0], "sptarn: A", &e.cancel)?;
    let b_sp = value_to_real_sparse(&args[1], "sptarn: B", &e.cancel)?;
    if a_sp.rows() != a_sp.cols() || b_sp.rows() != b_sp.cols() {
        return Err("sptarn: A and B must be square matrices.".into());
    }
    if a_sp.rows() != b_sp.rows() {
        return Err("sptarn: A and B must have the same dimensions.".into());
    }
    for (sp, name) in [(&a_sp, "A"), (&b_sp, "B")] {
        if let SparseValues::Double(vals) = sp.values()
            && vals.iter().any(|x| !x.is_finite())
        {
            return Err(format!("sptarn: {name} must not contain NaN or Inf."));
        }
    }
    let n = a_sp.rows();

    let lb = finite_scalar_or_inf(&args[2], "sptarn: lb")?;
    let ub = finite_scalar_or_inf(&args[3], "sptarn: ub")?;

    // Validate optional arguments (spd, tolconv, jmax, maxmul); [] selects default.
    let spd = match args.get(4) {
        Some(v) => optional_scalar(v, "sptarn: spd")?.unwrap_or(0.0),
        None => 0.0,
    };
    if let Some(v) = args.get(5)
        && let Some(tol) = optional_scalar(v, "sptarn: tolconv")?
        && (!tol.is_finite() || tol < 0.0)
    {
        return Err("sptarn: tolconv must be a nonnegative finite scalar".into());
    }
    if let Some(v) = args.get(6)
        && let Some(jmax) = optional_scalar(v, "sptarn: jmax")?
        && (!jmax.is_finite() || jmax < 0.0)
    {
        return Err("sptarn: jmax must be a nonnegative finite scalar".into());
    }
    if let Some(v) = args.get(7)
        && let Some(maxmul) = optional_scalar(v, "sptarn: maxmul")?
        && (!maxmul.is_finite() || maxmul < 0.0)
    {
        return Err("sptarn: maxmul must be a nonnegative finite scalar".into());
    }

    if !is_sparse_symmetric(&a_sp, 1e-12) || !is_sparse_symmetric(&b_sp, 1e-12) {
        return Err(if spd != 0.0 {
            "sptarn: A and B must be symmetric when spd is nonzero."
        } else {
            "sptarn: nonsymmetric matrices are not supported yet."
        }
        .into());
    }

    let pairs = if n == 0 || lb >= ub {
        Vec::new()
    } else {
        solve_gen_sym_interval(&a_sp, &b_sp, lb, ub, true, e)?
    };

    let k = pairs.len();
    let mut xv_data = Vec::with_capacity(n * k);
    let mut lmb_data = Vec::with_capacity(k);
    for (lam, vec) in pairs {
        lmb_data.push(lam);
        xv_data.extend_from_slice(&vec);
    }

    let xv = Matrix::from_column_vec(n, k, xv_data)?;
    let lmb = Matrix::from_column_vec(k, 1, lmb_data)?;
    let iresult = Matrix::from_column_vec(1, 1, vec![k as f64])?;

    let mut out = Vec::with_capacity(count);
    if count >= 1 {
        out.push(Value::Matrix(xv));
    }
    if count >= 2 {
        out.push(Value::Matrix(lmb));
    }
    if count >= 3 {
        out.push(Value::Matrix(iresult));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// initmesh(g [, 'Hmax', h, 'Hgrad', x, 'Jiggle', ..., 'MesherVersion', ...])

fn initmesh(
    e: &mut Engine,
    args: &[Value],
    count: usize,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    if count > 3 {
        return Err("initmesh: too many output arguments".into());
    }
    if args.is_empty() {
        return Err("initmesh: expected initmesh(g, ...)".into());
    }
    let dl = match super::pde_geometry::function_dl(e, &args[0], "initmesh", out)? {
        Some(dl) => dl,
        None => real_matrix(&args[0], "initmesh: g")?,
    };
    let geom = Geometry2::from_dl(&dl).map_err(|msg| format!("initmesh: {msg}"))?;

    let opt_args = &args[1..];
    if !opt_args.len().is_multiple_of(2) {
        return Err("initmesh: options must be name-value pairs".into());
    }

    let mut hmax_opt: Option<f64> = None;
    for pair in opt_args.as_chunks::<2>().0 {
        let name = text_value(&pair[0])
            .ok_or("initmesh: option names must be character vectors or strings")?;
        if name.eq_ignore_ascii_case("Hmax") {
            let v = finite_scalar_or_inf(&pair[1], "initmesh: Hmax")?;
            if v <= 0.0 {
                return Err("initmesh: Hmax must be positive".into());
            }
            if v.is_finite() {
                hmax_opt = Some(v);
            }
        } else if name.eq_ignore_ascii_case("Hgrad")
            || name.eq_ignore_ascii_case("Jiggle")
            || name.eq_ignore_ascii_case("JiggleIter")
            || name.eq_ignore_ascii_case("MesherVersion")
            || name.eq_ignore_ascii_case("Box")
            || name.eq_ignore_ascii_case("Init")
        {
            // Accepted and ignored for legacy compatibility.
        } else {
            return Err(format!(
                "initmesh: unknown option '{name}' (expected 'Hmax', 'Hgrad', 'Jiggle', or 'MesherVersion')"
            ));
        }
    }

    let hmax = match hmax_opt {
        Some(v) => v,
        None => {
            let diag = geometry_bbox_diagonal(&geom);
            if !(diag.is_finite() && diag > 0.0) {
                return Err(
                    "initmesh: cannot determine default Hmax for degenerate geometry".into(),
                );
            }
            diag / 10.0
        }
    };

    let opts = MeshOpts::new(hmax);
    let (tri, edges) =
        pde_mesher::mesh_with_edges(&geom, &opts).map_err(|msg| format!("initmesh: {msg}"))?;

    // p: 2 x np
    let mut p_data = Vec::with_capacity(tri.nodes.len() * 2);
    for pt in &tri.nodes {
        p_data.push(pt[0]);
        p_data.push(pt[1]);
    }
    let p_mat = Matrix::from_column_vec(2, tri.nodes.len(), p_data)?;

    // e: 7 x ne
    let mut e_data = Vec::with_capacity(edges.len() * 7);
    for seg in &edges {
        e_data.push((seg.a + 1) as f64);
        e_data.push((seg.b + 1) as f64);
        e_data.push(seg.s0);
        e_data.push(seg.s1);
        e_data.push(seg.edge as f64);
        e_data.push(seg.left as f64);
        e_data.push(seg.right as f64);
    }
    let e_mat = Matrix::from_column_vec(7, edges.len(), e_data)?;

    // t: 4 x nt
    let mut t_data = Vec::with_capacity(tri.tris.len() * 4);
    for (verts, &face) in tri.tris.iter().zip(tri.tri_face.iter()) {
        t_data.push((verts[0] + 1) as f64);
        t_data.push((verts[1] + 1) as f64);
        t_data.push((verts[2] + 1) as f64);
        t_data.push(face as f64);
    }
    let t_mat = Matrix::from_column_vec(4, tri.tris.len(), t_data)?;

    let mut out = Vec::with_capacity(count);
    if count >= 1 {
        out.push(Value::Matrix(p_mat));
    }
    if count >= 2 {
        out.push(Value::Matrix(e_mat));
    }
    if count >= 3 {
        out.push(Value::Matrix(t_mat));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// refinemesh(g, p, e, t [, u])

fn refinemesh(e: &mut Engine, args: &[Value], count: usize) -> Result<Vec<Value>> {
    if args.len() < 4 || args.len() > 6 {
        return Err(
            "refinemesh: expected refinemesh(g, p, e, t) or refinemesh(g, p, e, t, u)".into(),
        );
    }
    let dl = real_matrix(&args[0], "refinemesh: g")?;
    let geom = Geometry2::from_dl(&dl).map_err(|msg| format!("refinemesh: {msg}"))?;
    let p_in = real_matrix(&args[1], "refinemesh: p")?;
    let e_in = real_matrix(&args[2], "refinemesh: e")?;
    let t_in = real_matrix(&args[3], "refinemesh: t")?;

    // Optional u and/or optional trailing refinement method string ('regular').
    let mut u_in: Option<Matrix> = None;
    for arg in &args[4..] {
        if let Some(s) = text_value(arg) {
            if !s.eq_ignore_ascii_case("regular") {
                return Err(format!(
                    "refinemesh: unsupported refinement method '{s}' (only uniform 'regular' refinement is supported)"
                ));
            }
        } else if u_in.is_none() {
            u_in = Some(real_matrix(arg, "refinemesh: u")?);
        } else {
            return Err("refinemesh: unexpected extra argument".into());
        }
    }

    let max_out = if u_in.is_some() { 4 } else { 3 };
    if count > max_out {
        return Err("refinemesh: too many output arguments".into());
    }

    if p_in.rows() != 2 {
        return Err("refinemesh: p must be a 2-by-np matrix".into());
    }
    let np = p_in.cols();
    if p_in.data().iter().any(|v| !v.is_finite()) {
        return Err("refinemesh: p must contain finite real values".into());
    }
    if e_in.cols() > 0 && e_in.rows() < 7 {
        return Err("refinemesh: e must be a 7-by-ne matrix".into());
    }
    if t_in.cols() > 0 && (t_in.rows() != 3 && t_in.rows() != 4) {
        return Err("refinemesh: t must be a 3-by-nt or 4-by-nt matrix".into());
    }
    if let Some(u) = &u_in
        && u.rows() != np
    {
        return Err(format!(
            "refinemesh: u must have {np} rows to match size(p, 2)"
        ));
    }

    let mut nodes: Vec<[f64; 2]> = Vec::with_capacity(np);
    for j in 0..np {
        nodes.push([p_in.get(0, j), p_in.get(1, j)]);
    }

    // Parse e columns and index boundary edges by sorted vertex pair.
    let ne = e_in.cols();
    let mut orig_edges = Vec::with_capacity(ne);
    let mut boundary_lookup: BTreeMap<(usize, usize), (usize, f64, f64)> = BTreeMap::new();
    for j in 0..ne {
        let a = parse_index_1based(e_in.get(0, j), np, "refinemesh: e")?;
        let b = parse_index_1based(e_in.get(1, j), np, "refinemesh: e")?;
        let s0 = e_in.get(2, j);
        let s1 = e_in.get(3, j);
        let edge_id = e_in.get(4, j);
        let left = e_in.get(5, j);
        let right = e_in.get(6, j);
        if !(s0.is_finite()
            && s1.is_finite()
            && edge_id.is_finite()
            && left.is_finite()
            && right.is_finite())
        {
            return Err("refinemesh: e must contain finite values".into());
        }
        let edge_1based =
            if edge_id >= 1.0 && edge_id.fract() == 0.0 && (edge_id as usize) <= geom.edges.len() {
                edge_id as usize
            } else {
                return Err(format!(
                    "refinemesh: e edge id {edge_id} out of range 1..={}",
                    geom.edges.len()
                ));
            };
        orig_edges.push((a, b, s0, s1, edge_1based, left, right));
        boundary_lookup.insert((a.min(b), a.max(b)), (edge_1based, s0, s1));
    }

    let nt = t_in.cols();
    let mut mid_map: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut mid_parents: Vec<(usize, usize)> = Vec::new();

    let mut get_mid = |a: usize, b: usize, nodes: &mut Vec<[f64; 2]>| -> Result<usize> {
        let key = (a.min(b), a.max(b));
        if let Some(&idx) = mid_map.get(&key) {
            return Ok(idx);
        }
        if nodes.len() >= MAX_REFINE_NODES {
            return Err(format!(
                "refinemesh: refined mesh exceeds limit of {MAX_REFINE_NODES} nodes"
            ));
        }
        let pt = if let Some(&(edge_1based, s0, s1)) = boundary_lookup.get(&key) {
            geom.edges[edge_1based - 1].point_at(0.5 * (s0 + s1))
        } else {
            let pa = nodes[a];
            let pb = nodes[b];
            [0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1])]
        };
        let idx = nodes.len();
        nodes.push(pt);
        mid_map.insert(key, idx);
        mid_parents.push((a, b));
        Ok(idx)
    };

    // Split boundary edges: each edge becomes 2 edges.
    let mut e_data = Vec::with_capacity(ne * 2 * 7);
    for &(a, b, s0, s1, edge_1based, left, right) in &orig_edges {
        let m = get_mid(a, b, &mut nodes)?;
        let s_mid = 0.5 * (s0 + s1);
        e_data.push((a + 1) as f64);
        e_data.push((m + 1) as f64);
        e_data.push(s0);
        e_data.push(s_mid);
        e_data.push(edge_1based as f64);
        e_data.push(left);
        e_data.push(right);

        e_data.push((m + 1) as f64);
        e_data.push((b + 1) as f64);
        e_data.push(s_mid);
        e_data.push(s1);
        e_data.push(edge_1based as f64);
        e_data.push(left);
        e_data.push(right);
    }

    // Split triangles: each triangle becomes 4 triangles preserving orientation.
    let mut t_data = Vec::with_capacity(nt * 4 * 4);
    for j in 0..nt {
        if j % 2048 == 0 {
            check_cancel(&e.cancel)?;
        }
        let v0 = parse_index_1based(t_in.get(0, j), np, "refinemesh: t")?;
        let v1 = parse_index_1based(t_in.get(1, j), np, "refinemesh: t")?;
        let v2 = parse_index_1based(t_in.get(2, j), np, "refinemesh: t")?;
        let sub = if t_in.rows() >= 4 {
            t_in.get(3, j)
        } else {
            1.0
        };

        let m01 = get_mid(v0, v1, &mut nodes)?;
        let m12 = get_mid(v1, v2, &mut nodes)?;
        let m20 = get_mid(v2, v0, &mut nodes)?;

        for tri in [
            [v0, m01, m20],
            [m01, v1, m12],
            [m20, m12, v2],
            [m01, m12, m20],
        ] {
            t_data.push((tri[0] + 1) as f64);
            t_data.push((tri[1] + 1) as f64);
            t_data.push((tri[2] + 1) as f64);
            t_data.push(sub);
        }
    }

    let np_new = nodes.len();
    let mut p_data = Vec::with_capacity(np_new * 2);
    for pt in &nodes {
        p_data.push(pt[0]);
        p_data.push(pt[1]);
    }
    let p_mat = Matrix::from_column_vec(2, np_new, p_data)?;
    let e_mat = Matrix::from_column_vec(7, ne * 2, e_data)?;
    let t_mat = Matrix::from_column_vec(4, nt * 4, t_data)?;

    let u_mat = if let Some(u) = &u_in {
        let ncols = u.cols();
        let mut u_data = Vec::with_capacity(np_new * ncols);
        for c in 0..ncols {
            for r in 0..np {
                u_data.push(u.get(r, c));
            }
            for &(a, b) in &mid_parents {
                u_data.push(0.5 * (u.get(a, c) + u.get(b, c)));
            }
        }
        Some(Matrix::from_column_vec(np_new, ncols, u_data)?)
    } else {
        None
    };

    let mut out = Vec::with_capacity(count);
    if count >= 1 {
        out.push(Value::Matrix(p_mat));
    }
    if count >= 2 {
        out.push(Value::Matrix(e_mat));
    }
    if count >= 3 {
        out.push(Value::Matrix(t_mat));
    }
    if count >= 4
        && let Some(um) = u_mat
    {
        out.push(Value::Matrix(um));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// pdeInterpolant(p, t, u) and evaluate(F, x, y) / evaluate(F, pts)

#[derive(Clone, Debug)]
pub(crate) struct PdeInterpolant {
    p_mat: Matrix,
    t_mat: Matrix,
    u_mat: Matrix,
    nodes: Vec<[f64; 2]>,
    tris: Vec<[usize; 3]>,
    u_cols: usize,
    // Uniform spatial grid for O(1) point location.
    xmin: f64,
    ymin: f64,
    inv_dx: f64,
    inv_dy: f64,
    nx: usize,
    ny: usize,
    cells: Vec<Vec<usize>>,
}

impl PartialEq for PdeInterpolant {
    fn eq(&self, other: &Self) -> bool {
        self.nodes == other.nodes
            && self.tris == other.tris
            && self.u_cols == other.u_cols
            && self.u_mat.data() == other.u_mat.data()
    }
}

impl PdeInterpolant {
    fn new(p_mat: Matrix, t_mat: Matrix, u_mat: Matrix) -> Result<Self> {
        if p_mat.rows() != 2 {
            return Err("pdeInterpolant: p must be a 2-by-np matrix".into());
        }
        let np = p_mat.cols();
        if p_mat.data().iter().any(|v| !v.is_finite()) {
            return Err("pdeInterpolant: p must contain finite real values".into());
        }
        if t_mat.cols() > 0 && t_mat.rows() != 3 && t_mat.rows() != 4 {
            return Err("pdeInterpolant: t must be a 3-by-nt or 4-by-nt matrix".into());
        }
        if u_mat.rows() != np {
            return Err(format!(
                "pdeInterpolant: u must have {np} rows to match size(p, 2)"
            ));
        }

        let mut nodes = Vec::with_capacity(np);
        let mut xmin = f64::INFINITY;
        let mut xmax = f64::NEG_INFINITY;
        let mut ymin = f64::INFINITY;
        let mut ymax = f64::NEG_INFINITY;
        for j in 0..np {
            let x = p_mat.get(0, j);
            let y = p_mat.get(1, j);
            xmin = xmin.min(x);
            xmax = xmax.max(x);
            ymin = ymin.min(y);
            ymax = ymax.max(y);
            nodes.push([x, y]);
        }

        let nt = t_mat.cols();
        let mut tris = Vec::with_capacity(nt);
        for j in 0..nt {
            let v0 = parse_index_1based(t_mat.get(0, j), np, "pdeInterpolant: t")?;
            let v1 = parse_index_1based(t_mat.get(1, j), np, "pdeInterpolant: t")?;
            let v2 = parse_index_1based(t_mat.get(2, j), np, "pdeInterpolant: t")?;
            tris.push([v0, v1, v2]);
        }

        let (xmin, ymin, inv_dx, inv_dy, nx, ny, cells) = if nt == 0 || np == 0 {
            (0.0, 0.0, 1.0, 1.0, 1, 1, vec![Vec::new()])
        } else {
            let span_x = (xmax - xmin).max(1e-12);
            let span_y = (ymax - ymin).max(1e-12);
            let pad_x = 1e-6 * span_x;
            let pad_y = 1e-6 * span_y;
            let xmin = xmin - pad_x;
            let xmax = xmax + pad_x;
            let ymin = ymin - pad_y;
            let ymax = ymax + pad_y;
            let side = (nt as f64).sqrt().ceil().clamp(4.0, 256.0) as usize;
            let nx = side;
            let ny = side;
            let inv_dx = nx as f64 / (xmax - xmin);
            let inv_dy = ny as f64 / (ymax - ymin);
            let mut cells = vec![Vec::new(); nx * ny];
            for (t, &tri) in tris.iter().enumerate() {
                let p0 = nodes[tri[0]];
                let p1 = nodes[tri[1]];
                let p2 = nodes[tri[2]];
                let ex0 = p0[0].min(p1[0]).min(p2[0]);
                let ex1 = p0[0].max(p1[0]).max(p2[0]);
                let ey0 = p0[1].min(p1[1]).min(p2[1]);
                let ey1 = p0[1].max(p1[1]).max(p2[1]);
                let eps_x = 1e-9 * (ex1 - ex0).max(1e-12);
                let eps_y = 1e-9 * (ey1 - ey0).max(1e-12);
                let ix0 = (((ex0 - eps_x - xmin) * inv_dx).floor() as isize)
                    .clamp(0, (nx - 1) as isize) as usize;
                let ix1 = (((ex1 + eps_x - xmin) * inv_dx).floor() as isize)
                    .clamp(0, (nx - 1) as isize) as usize;
                let iy0 = (((ey0 - eps_y - ymin) * inv_dy).floor() as isize)
                    .clamp(0, (ny - 1) as isize) as usize;
                let iy1 = (((ey1 + eps_y - ymin) * inv_dy).floor() as isize)
                    .clamp(0, (ny - 1) as isize) as usize;
                for iy in iy0..=iy1 {
                    for ix in ix0..=ix1 {
                        cells[iy * nx + ix].push(t);
                    }
                }
            }
            (xmin, ymin, inv_dx, inv_dy, nx, ny, cells)
        };

        let u_cols = u_mat.cols();
        Ok(Self {
            p_mat,
            t_mat,
            u_mat,
            nodes,
            tris,
            u_cols,
            xmin,
            ymin,
            inv_dx,
            inv_dy,
            nx,
            ny,
            cells,
        })
    }

    fn locate(&self, x: f64, y: f64) -> Option<(usize, f64, f64)> {
        if !x.is_finite() || !y.is_finite() || self.tris.is_empty() {
            return None;
        }
        let fx = (x - self.xmin) * self.inv_dx;
        let fy = (y - self.ymin) * self.inv_dy;
        if fx < 0.0 || fy < 0.0 || fx >= self.nx as f64 || fy >= self.ny as f64 {
            return None;
        }
        let ix = (fx as usize).min(self.nx - 1);
        let iy = (fy as usize).min(self.ny - 1);
        let candidates = &self.cells[iy * self.nx + ix];
        if candidates.is_empty() {
            return None;
        }
        let tol = 1e-11;
        let mut best: Option<(usize, f64, f64, f64)> = None;
        for &t in candidates {
            let tri = self.tris[t];
            let p0 = self.nodes[tri[0]];
            let p1 = self.nodes[tri[1]];
            let p2 = self.nodes[tri[2]];
            let dx1 = p1[0] - p0[0];
            let dx2 = p2[0] - p0[0];
            let dy1 = p1[1] - p0[1];
            let dy2 = p2[1] - p0[1];
            let det = dx1 * dy2 - dx2 * dy1;
            if det == 0.0 || !det.is_finite() {
                continue;
            }
            let rx = x - p0[0];
            let ry = y - p0[1];
            let xi = (dy2 * rx - dx2 * ry) / det;
            let eta = (-dy1 * rx + dx1 * ry) / det;
            let margin = xi.min(eta).min(1.0 - xi - eta);
            if margin >= 0.0 {
                return Some((t, xi, eta));
            }
            if margin >= -tol && best.is_none_or(|(_, _, _, bm)| margin > bm) {
                best = Some((t, xi, eta, margin));
            }
        }
        best.map(|(t, xi, eta, _)| (t, xi, eta))
    }

    pub(crate) fn evaluate_points(
        &self,
        xs: &[f64],
        ys: &[f64],
        cancel: &AtomicBool,
    ) -> Result<Matrix> {
        let nq = xs.len();
        let k = self.u_cols;
        let mut out = vec![f64::NAN; nq * k];
        let np = self.nodes.len();
        let u_data = self.u_mat.data();
        for i in 0..nq {
            if i % 2048 == 0 {
                check_cancel(cancel)?;
            }
            if let Some((t, xi, eta)) = self.locate(xs[i], ys[i]) {
                let tri = self.tris[t];
                let l0 = 1.0 - xi - eta;
                let l1 = xi;
                let l2 = eta;
                for c in 0..k {
                    let base = c * np;
                    out[c * nq + i] = l0 * u_data[base + tri[0]]
                        + l1 * u_data[base + tri[1]]
                        + l2 * u_data[base + tri[2]];
                }
            }
        }
        Matrix::from_column_vec(nq, k, out)
    }

    pub(crate) fn property(&self, name: &str) -> Result<Value> {
        match name {
            "Points" => Ok(Value::Matrix(self.p_mat.clone())),
            "Triangles" => Ok(Value::Matrix(self.t_mat.clone())),
            "Values" => Ok(Value::Matrix(self.u_mat.clone())),
            _ => Err(format!(
                "No public property '{name}' exists for class '{INTERPOLANT_CLASS}'."
            )),
        }
    }

    pub(crate) fn get_method(&self, e: &Engine, args: &[Value]) -> Result<Value> {
        if args.is_empty() {
            let mut names = Vec::with_capacity(INTERPOLANT_PROPERTIES.len());
            let mut slots = Vec::with_capacity(INTERPOLANT_PROPERTIES.len());
            for &prop in &INTERPOLANT_PROPERTIES {
                let val = self.property(prop)?.array(&e.cancel)?;
                names.push(prop.to_owned());
                slots.push(Arc::new(val));
            }
            return Ok(Value::Container(Array::Struct(StructArray::from_slots(
                1, 1, names, slots, &e.cancel,
            )?)));
        }
        if args.len() > 1 {
            return Err("get: too many input arguments".into());
        }
        let name = text_value(&args[0]).ok_or("get: property name must be text")?;
        self.property(&name)
    }

    pub(crate) fn body(&self) -> String {
        format!(
            "  {INTERPOLANT_CLASS} with properties:\n\n\
             {:>14}: [2x{} double]\n\
             {:>14}: [{}x{} double]\n\
             {:>14}: [{}x{} double]\n",
            "Points",
            self.nodes.len(),
            "Triangles",
            self.t_mat.rows(),
            self.tris.len(),
            "Values",
            self.u_mat.rows(),
            self.u_cols,
        )
    }

    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.nodes.len() * std::mem::size_of::<[f64; 2]>()
            + self.tris.len() * std::mem::size_of::<[usize; 3]>()
            + (self.p_mat.len() + self.t_mat.len() + self.u_mat.len()) * 8
            + self
                .cells
                .iter()
                .map(|c| c.len() * std::mem::size_of::<usize>())
                .sum::<usize>()
    }
}

fn pde_interpolant(e: &mut Engine, args: &[Value]) -> Result<Value> {
    if args.len() != 3 {
        return Err("pdeInterpolant: expected pdeInterpolant(p, t, u)".into());
    }
    let p_mat = real_matrix(&args[0], "pdeInterpolant: p")?;
    let t_mat = real_matrix(&args[1], "pdeInterpolant: t")?;
    let u_mat = real_matrix(&args[2], "pdeInterpolant: u")?;
    let interp = PdeInterpolant::new(p_mat, t_mat, u_mat)?;
    pde_interpolant_new(e, Arc::new(interp))
}

fn evaluate(e: &mut Engine, args: &[Value]) -> Result<Value> {
    if args.len() < 2 || args.len() > 3 {
        return Err("evaluate: expected evaluate(F, x, y) or evaluate(F, pts)".into());
    }
    let interp = pde_interpolant_value(e, &args[0])
        .ok_or("evaluate: first argument must be a pdeInterpolant object")?;
    if args.len() == 2 {
        let pts = real_matrix(&args[1], "evaluate: pts")?;
        if pts.cols() > 0 && pts.rows() != 2 {
            return Err("evaluate: query point matrix must be 2-by-N".into());
        }
        if pts.cols() == 0 && pts.rows() != 0 && pts.rows() != 2 {
            return Err("evaluate: query point matrix must be 2-by-N".into());
        }
        let nq = pts.cols();
        let mut xs = Vec::with_capacity(nq);
        let mut ys = Vec::with_capacity(nq);
        for j in 0..nq {
            xs.push(pts.get(0, j));
            ys.push(pts.get(1, j));
        }
        let out = interp.evaluate_points(&xs, &ys, &e.cancel)?;
        Ok(Value::Matrix(out))
    } else {
        let x_arr = real_array(&args[1], "evaluate: x")?;
        let y_arr = real_array(&args[2], "evaluate: y")?;
        if x_arr.dims() != y_arr.dims() {
            return Err("evaluate: x and y must have the same size".into());
        }
        let out = interp.evaluate_points(x_arr.data(), y_arr.data(), &e.cancel)?;
        Ok(Value::Matrix(out))
    }
}

fn real_array(v: &Value, who: &str) -> Result<Matrix> {
    match v {
        Value::Matrix(m) => Ok(m.clone()),
        Value::Logical(l) => logical_to_matrix(l),
        Value::Complex(_) => Err(format!("{who}: complex input is not supported")),
        _ => Err(format!("{who}: expected a real numeric array")),
    }
}

// ---------------------------------------------------------------------------
// Object-table glue (ObjState::Ext)

/// `pdeInterpolant` method names.
const INTERPOLANT_METHODS: [&str; 7] = [
    "get",
    "disp",
    "display",
    "properties",
    "fieldnames",
    "isa",
    "evaluate",
];

/// A new `pdeInterpolant` value object.
pub(super) fn pde_interpolant_new(e: &mut Engine, f: Arc<PdeInterpolant>) -> Result<Value> {
    objects::obj_new_ext(e, Box::new(f))
}

/// The `pdeInterpolant` an argument holds, if any.
pub(super) fn pde_interpolant_value(e: &Engine, v: &Value) -> Option<Arc<PdeInterpolant>> {
    objects::obj_ext_live::<Arc<PdeInterpolant>>(e, v).cloned()
}

impl SharedObjectState for PdeInterpolant {
    fn class_name(&self) -> &'static str {
        INTERPOLANT_CLASS
    }
    fn bytes(&self) -> usize {
        PdeInterpolant::bytes(self)
    }
    fn equal_shared(&self, other: &Self) -> Option<bool> {
        Some(self == other)
    }
    fn property(&self, _e: &Engine, name: &str) -> Result<Value> {
        PdeInterpolant::property(self, name)
    }
    fn methods(&self) -> Option<&'static [&'static str]> {
        Some(&INTERPOLANT_METHODS)
    }
    fn method(&self) -> Option<ObjExtMethod> {
        Some(interpolant_method)
    }
    fn assign(&self) -> Option<ObjExtAssign> {
        Some(crate::engine::pde_model::obj_read_only)
    }
    fn body(&self, _e: &Engine) -> String {
        PdeInterpolant::body(self)
    }
    fn mask_class(&self) -> Option<&'static str> {
        Some(INTERPOLANT_CLASS)
    }
    fn value_class(&self) -> Option<&'static str> {
        Some(INTERPOLANT_CLASS)
    }
    fn concat_noun(&self) -> Option<String> {
        Some(format!("a {}", INTERPOLANT_CLASS))
    }
}

fn interpolant_method(
    e: &mut Engine,
    this: &Value,
    id: u64,
    name: &str,
    rest: &[Value],
    out: &mut Execution,
) -> Result<Option<Option<Value>>> {
    use super::pde_model::{obj_args, obj_isa, obj_properties};
    let Some(f) = objects::obj_ext_any::<Arc<PdeInterpolant>>(e, id) else {
        return Ok(None);
    };
    match name {
        "isa" => obj_isa(e, rest, INTERPOLANT_CLASS),
        "get" => f.get_method(e, rest).map(|v| Some(Some(v))),
        "properties" | "fieldnames" => obj_properties(e, rest, &INTERPOLANT_PROPERTIES),
        "evaluate" => {
            let mut vals = call(e, name, &obj_args(this, rest), 1, out)?;
            Ok(Some(Some(vals.pop().unwrap_or(Value::Void))))
        }
        _ => Ok(None),
    }
}
