//! Function plots supporting handles and symbolic expressions/functions:
//! `fsurf`, `fmesh`, `fimplicit`, `fplot3`, `fcontour`, `fpolarplot`, plus
//! shared sym-to-handle and sym-interval conversion helpers reused by
//! parametric `fplot` and later stage-5 plots (`fimplicit3`, `ez*`).
use super::{Engine, Execution, Value, numeric, on_off, row, scalar, text};
use crate::{Array, FunctionHandle, Matrix, Result};
use std::collections::HashMap;

// ------------------------------------------------ sym-to-handle & intervals

/// True when `arg` can be interpreted as a plotted function (function handle,
/// `symfun`, or scalar `sym`). Non-scalar plain `sym` vectors (such as
/// `[0, 2*sym(pi)]`) return false so they are parsed as intervals instead.
pub(in crate::engine) fn is_func_arg(arg: &Value) -> bool {
    match arg {
        Value::Container(Array::Handle(_)) => true,
        Value::Container(Array::Sym(s)) => matsym::symfun::SymFun::of(s).is_some() || s.is_scalar(),
        _ => false,
    }
}

/// Convert a function handle, scalar `sym`, or `symfun` into a `FunctionHandle`
/// taking `arity` arguments. When `allow_eq` is true, a symbolic equality
/// `lhs == rhs` is rewritten to `lhs - rhs`.
pub(in crate::engine) fn convert_sym_func(
    e: &mut Engine,
    arg: &Value,
    arity: usize,
    allow_eq: bool,
    out: &mut Execution,
) -> Result<FunctionHandle> {
    match arg {
        Value::Container(Array::Handle(h)) => Ok(h.clone()),
        Value::Container(Array::Sym(s)) => convert_sym_with_vars(e, s, arity, allow_eq, None, out),
        _ => Err("Expected a function handle or symbolic expression".into()),
    }
}

/// Convert a tuple of 1 or more plotted functions (such as `(xt, yt)`,
/// `(xt, yt, zt)`, or `(fx, fy, fz)`), ensuring plain `sym` expressions share a
/// consistent variable order and do not exceed `arity` total free variables.
pub(in crate::engine) fn convert_sym_tuple(
    e: &mut Engine,
    args: &[Value],
    arity: usize,
    allow_eq: bool,
    out: &mut Execution,
) -> Result<Vec<FunctionHandle>> {
    if args.len() == 1 {
        return Ok(vec![convert_sym_func(e, &args[0], arity, allow_eq, out)?]);
    }
    let mut union_free: Vec<String> = Vec::new();
    for arg in args {
        if let Value::Container(Array::Sym(s)) = arg
            && matsym::symfun::SymFun::of(s).is_none()
        {
            if !s.is_scalar() {
                return Err("Symbolic function plot requires a scalar symbolic expression".into());
            }
            let expr = rewrite_eq_if_allowed(e, &s.data[0], allow_eq)?;
            for sym in matsym::assume::symbols(&expr) {
                union_free.push(sym.to_string());
            }
        }
    }
    union_free.sort();
    union_free.dedup();
    if union_free.len() > arity {
        return Err(format!(
            "Too many symbolic variables: expected at most {arity}, got {} ({})",
            union_free.len(),
            union_free.join(", ")
        ));
    }
    let forced = if union_free.is_empty() {
        None
    } else {
        Some(pad_vars(&union_free, arity))
    };
    let mut out_handles = Vec::with_capacity(args.len());
    for arg in args {
        let h = match arg {
            Value::Container(Array::Handle(h)) => h.clone(),
            Value::Container(Array::Sym(s)) if matsym::symfun::SymFun::of(s).is_some() => {
                convert_sym_with_vars(e, s, arity, allow_eq, None, out)?
            }
            Value::Container(Array::Sym(s)) => {
                convert_sym_with_vars(e, s, arity, allow_eq, forced.as_deref(), out)?
            }
            _ => return Err("Expected a function handle or symbolic expression".into()),
        };
        out_handles.push(h);
    }
    Ok(out_handles)
}

fn rewrite_eq_if_allowed(e: &Engine, expr: &matsym::Expr, allow_eq: bool) -> Result<matsym::Expr> {
    if allow_eq && let matsym::Node::Rel(matsym::RelOp::Eq, lhs, rhs) = expr.node() {
        return matsym::try_sub(lhs, rhs, &e.sym_ctx.limits).map_err(|err| err.to_string());
    }
    Ok(expr.clone())
}

/// Pad a non-empty variable list (`1 <= vars.len() <= arity`) to exact length
/// `arity` following MathWorks variable-slot conventions (`y` occupies the
/// second slot in 2-D/3-D, `z` the third slot in 3-D).
fn pad_vars(vars: &[String], arity: usize) -> Vec<String> {
    if vars.len() >= arity {
        return vars.to_vec();
    }
    match (arity, vars.len()) {
        (2, 1) => {
            if vars[0] == "y" {
                vec!["x".into(), "y".into()]
            } else {
                vec![vars[0].clone(), "y".into()]
            }
        }
        (3, 1) => {
            if matches!(vars[0].as_str(), "x" | "y" | "z") {
                vec!["x".into(), "y".into(), "z".into()]
            } else {
                vec![vars[0].clone(), "y".into(), "z".into()]
            }
        }
        (3, 2) => {
            if vars.iter().all(|v| matches!(v.as_str(), "x" | "y" | "z")) {
                vec!["x".into(), "y".into(), "z".into()]
            } else {
                let dummy = if vars.iter().any(|v| v == "z") {
                    "__matrust_z"
                } else {
                    "z"
                };
                vec![vars[0].clone(), vars[1].clone(), dummy.into()]
            }
        }
        _ => {
            let mut res = vars.to_vec();
            let mut idx = 0usize;
            while res.len() < arity {
                let cand = format!("__matrust_v{idx}");
                idx += 1;
                if !res.contains(&cand) {
                    res.push(cand);
                }
            }
            res
        }
    }
}

fn convert_sym_with_vars(
    e: &mut Engine,
    s: &matsym::SymArray,
    arity: usize,
    allow_eq: bool,
    forced_vars: Option<&[String]>,
    out: &mut Execution,
) -> Result<FunctionHandle> {
    e.check_cancel()?;
    let fun = matsym::symfun::SymFun::of(s);
    let body = fun.as_ref().map_or_else(|| s.clone(), |f| f.body.clone());
    if !body.is_scalar() {
        return Err("Symbolic function plot requires a scalar symbolic expression".into());
    }
    let expr = rewrite_eq_if_allowed(e, &body.data[0], allow_eq)?;
    let mut free: Vec<String> = matsym::assume::symbols(&expr)
        .into_iter()
        .map(|n| n.to_string())
        .collect();
    free.sort();
    free.dedup();

    if let Some(f) = &fun {
        let decl: Vec<String> = f.args.iter().map(|a| a.to_string()).collect();
        if decl.len() > arity {
            return Err(format!(
                "Too many symbolic variables: expected at most {arity}, got {} ({})",
                decl.len(),
                decl.join(", ")
            ));
        }
        if let Some(extra) = free.iter().find(|v| !decl.contains(v)) {
            return Err(format!(
                "Too many symbolic variables: unbound free variable '{extra}' in symbolic function"
            ));
        }
        if free.is_empty() {
            return constant_handle(e, &expr, arity, out);
        }
        let vars = pad_vars(&decl, arity);
        return matlab_function_with_vars(e, expr, &vars, out);
    }

    if free.len() > arity {
        return Err(format!(
            "Too many symbolic variables: expected at most {arity}, got {} ({})",
            free.len(),
            free.join(", ")
        ));
    }
    if free.is_empty() {
        return constant_handle(e, &expr, arity, out);
    }
    let vars = match forced_vars {
        Some(v) => v.to_vec(),
        None => pad_vars(&free, arity),
    };
    matlab_function_with_vars(e, expr, &vars, out)
}

fn constant_handle(
    e: &mut Engine,
    expr: &matsym::Expr,
    arity: usize,
    out: &mut Execution,
) -> Result<FunctionHandle> {
    let lim = e.sym_ctx.limits.clone();
    let empty = HashMap::new();
    let c = matsym::mcode::expr_code(expr, &empty, &lim).map_err(|err| err.to_string())?;
    let (params, first) = match arity {
        1 => ("x".to_string(), "x"),
        2 => ("x,y".to_string(), "x"),
        3 => ("x,y,z".to_string(), "x"),
        n => (
            (1..=n)
                .map(|i| format!("x{i}"))
                .collect::<Vec<_>>()
                .join(","),
            "x1",
        ),
    };
    let text = format!("@({params})({c}).*ones(size({first}))");
    let v = e.call("str2func", vec![Value::Text(text)], out)?;
    match v {
        Value::Container(Array::Handle(h)) => Ok(h),
        _ => Err("Failed to construct constant function handle".into()),
    }
}

fn matlab_function_with_vars(
    e: &mut Engine,
    expr: matsym::Expr,
    var_names: &[String],
    out: &mut Execution,
) -> Result<FunctionHandle> {
    let expr_val = Value::Container(Array::Sym(matsym::SymArray::scalar(expr)));
    let var_exprs: Vec<matsym::Expr> = var_names.iter().map(|n| matsym::Expr::sym(n)).collect();
    let vars_arr = matsym::SymArray::from_vec(var_exprs, &[1, var_names.len()])
        .map_err(|err| err.to_string())?;
    let vars_val = Value::Container(Array::Sym(vars_arr));
    let v = super::super::sym::matlab_function(
        e,
        &[expr_val, Value::Text("Vars".into()), vars_val],
        &[],
        out,
    )?;
    match v {
        Value::Container(Array::Handle(h)) => Ok(h),
        _ => Err("matlabFunction did not return a function handle".into()),
    }
}

/// Convert a numeric or constant `sym` interval (such as `[0, 2*sym(pi)]`) to
/// a real `Matrix`.
pub(in crate::engine) fn convert_sym_interval(
    e: &mut Engine,
    arg: &Value,
    who: &str,
    out: &mut Execution,
) -> Result<Matrix> {
    if matches!(arg, Value::Container(Array::Sym(_))) {
        let v = e.call("double", vec![arg.clone()], out)?;
        return numeric(e, &v, who);
    }
    numeric(e, arg, who)
}

pub(in crate::engine) fn parse_interval_1d(
    e: &mut Engine,
    arg: &Value,
    who: &str,
    out: &mut Execution,
) -> Result<[f64; 2]> {
    let m = convert_sym_interval(e, arg, who, out)?;
    let d = m.data();
    if d.len() != 2 {
        return Err(format!("{who}: the interval must be [min max]"));
    }
    if !d[0].is_finite() || !d[1].is_finite() || d[0] >= d[1] {
        return Err(format!("{who}: the interval must be finite and increasing"));
    }
    Ok([d[0], d[1]])
}

pub(super) fn parse_interval_2d(
    e: &mut Engine,
    arg: &Value,
    who: &str,
    out: &mut Execution,
) -> Result<[f64; 4]> {
    let m = convert_sym_interval(e, arg, who, out)?;
    let d = m.data();
    let interval = match d.len() {
        2 => [d[0], d[1], d[0], d[1]],
        4 => [d[0], d[1], d[2], d[3]],
        _ => {
            return Err(format!(
                "{who}: the interval must be [min max] or [xmin xmax ymin ymax]"
            ));
        }
    };
    if interval.iter().any(|v| !v.is_finite())
        || interval[0] >= interval[1]
        || interval[2] >= interval[3]
    {
        return Err(format!("{who}: the interval must be finite and increasing"));
    }
    Ok(interval)
}

// ------------------------------------------------ grid evaluation helpers

/// Evaluate `f` on equal-size grids: one vectorized call, else point by point.
/// The vectorized call is trusted only after a 2-by-3 trial of six grid
/// points agrees with scalar calls there: on the square grid `x*y` is a
/// matrix product, on the trial it errors or has the wrong size.
pub(super) fn eval_grid(
    e: &mut Engine,
    f: &FunctionHandle,
    grids: &[&Matrix],
    who: &str,
    out: &mut Execution,
) -> Result<Matrix> {
    let (rows, cols) = (grids[0].rows(), grids[0].cols());
    let n = rows * cols;
    let picks: Vec<usize> = if n >= 6 {
        vec![0, n / 5, 2 * n / 5, 3 * n / 5, 4 * n / 5, n - 1]
    } else {
        (0..n).collect()
    };
    let (tr, tc) = if picks.len() == 6 {
        (2, 3)
    } else {
        (1, picks.len())
    };
    let trial: Vec<Matrix> = grids
        .iter()
        .map(|g| {
            let d: Vec<f64> = picks.iter().map(|&k| g.data()[k]).collect();
            Matrix::from_column_slice(tr, tc, &d)
        })
        .collect::<Result<_>>()?;
    let trial_refs: Vec<&Matrix> = trial.iter().collect();
    let mut vectorized = false;
    if let Some(values) = try_vector(e, f, &trial_refs, who, out)? {
        vectorized = true;
        for (i, &k) in picks.iter().enumerate() {
            let v = eval_point(e, f, grids, k, who, out)?;
            let w = values[i];
            let same = (v.is_nan() && w.is_nan())
                || v == w
                || (v - w).abs() <= 1e-9 * v.abs().max(w.abs());
            if !same {
                vectorized = false;
                break;
            }
        }
    }
    if vectorized && let Some(values) = try_vector(e, f, grids, who, out)? {
        return Matrix::from_column_slice(rows, cols, &values);
    }
    let mut data = Vec::with_capacity(n);
    for k in 0..n {
        data.push(eval_point(e, f, grids, k, who, out)?);
    }
    Matrix::from_column_slice(rows, cols, &data)
}

/// One call of f on whole equal-size arrays: its values when it returns one
/// real value per element (or one constant), None when it errors or returns
/// another size. As in fplot the failed call leaves no error state behind;
/// cancellation and run limits still stop.
fn try_vector(
    e: &mut Engine,
    f: &FunctionHandle,
    grids: &[&Matrix],
    who: &str,
    out: &mut Execution,
) -> Result<Option<Vec<f64>>> {
    let n = grids[0].len();
    let inputs: Vec<Value> = grids.iter().map(|m| Value::Matrix((*m).clone())).collect();
    let failure = e.functions.failure.clone();
    let file_diagnostic = e.file_diagnostic.clone();
    let value = match e.call_handle(f, inputs, 1, None, out) {
        Ok(r) => r.into_iter().next(),
        Err(message) if e.is_catchable(&message) => {
            e.functions.failure = failure;
            e.file_diagnostic = file_diagnostic;
            e.raised = None;
            e.functions.lng.thrown_stack = None;
            e.functions.lng.thrown_object = None;
            None
        }
        Err(message) => return Err(message),
    };
    Ok(match value {
        Some(Value::Complex(_)) => return Err(format!("{who} requires a real-valued function")),
        Some(v @ (Value::Matrix(_) | Value::Logical(_))) => {
            let m = numeric(e, &v, who)?;
            if m.len() == n {
                Some(m.data().to_vec())
            } else if m.len() == 1 {
                // A constant function: f = @(x,y) 2.
                Some(vec![m.data()[0]; n])
            } else {
                None
            }
        }
        _ => None,
    })
}

/// f at grid point k, called with scalars.
fn eval_point(
    e: &mut Engine,
    f: &FunctionHandle,
    grids: &[&Matrix],
    k: usize,
    who: &str,
    out: &mut Execution,
) -> Result<f64> {
    e.check_cancel()?;
    let point: Vec<Value> = grids
        .iter()
        .map(|m| Value::Matrix(Matrix::scalar(m.data()[k])))
        .collect();
    let r = e.call_handle(f, point, 1, None, out)?;
    let v = r
        .into_iter()
        .next()
        .ok_or(format!("{who}: the function returned no value"))?;
    let m = numeric(e, &v, who).map_err(|_| format!("{who} requires a real numeric function"))?;
    if m.len() != 1 {
        return Err(format!(
            "{who}: the function must return one value per point"
        ));
    }
    Ok(m.data()[0])
}

pub(super) fn linspace(a: f64, b: f64, n: usize) -> Vec<f64> {
    (0..n)
        .map(|k| {
            if k + 1 == n {
                b
            } else {
                a + (b - a) * k as f64 / (n - 1) as f64
            }
        })
        .collect()
}

/// meshgrid(xs, ys) as two rows-by-cols matrices.
pub(super) fn meshgrid(xs: &[f64], ys: &[f64]) -> Result<(Matrix, Matrix)> {
    let (rows, cols) = (ys.len(), xs.len());
    let mut gx = Vec::with_capacity(rows * cols);
    let mut gy = Vec::with_capacity(rows * cols);
    for &x in xs {
        for &y in ys {
            gx.push(x);
            gy.push(y);
        }
    }
    Ok((
        Matrix::from_column_slice(rows, cols, &gx)?,
        Matrix::from_column_slice(rows, cols, &gy)?,
    ))
}

/// Replace +/-Inf with NaN so contourc/contour do not fail on isolated poles.
fn sanitize_infs(m: Matrix) -> Result<Matrix> {
    if m.data().iter().all(|v| !v.is_infinite()) {
        return Ok(m);
    }
    let data: Vec<f64> = m
        .data()
        .iter()
        .map(|&v| if v.is_infinite() { f64::NAN } else { v })
        .collect();
    Matrix::from_column_slice(m.rows(), m.cols(), &data)
}

fn parse_mesh_density(e: &Engine, value: &Value, who: &str, max_density: usize) -> Result<usize> {
    let d = scalar(e, value, who, "MeshDensity")?;
    if !(2. ..=max_density as f64).contains(&d) || d.fract() != 0. {
        return Err(format!(
            "{who}: MeshDensity must be an integer in 2..{max_density}"
        ));
    }
    Ok(d as usize)
}

/// Project contour lines of `(x, y, z)` onto the `z = z_min` plane of the
/// current 3-D axes (`'ShowContours', 'on'` for `fsurf` / `fmesh`).
fn add_surface_contours(
    e: &mut Engine,
    x: &Matrix,
    y: &Matrix,
    z: &Matrix,
    out: &mut Execution,
) -> Result<()> {
    let Some(z_min) = z
        .data()
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .reduce(f64::min)
    else {
        return Ok(());
    };
    if x.data().iter().any(|v| !v.is_finite()) || y.data().iter().any(|v| !v.is_finite()) {
        return Ok(());
    }
    let z_clean = sanitize_infs(z.clone())?;
    let c = e.call(
        "contourc",
        vec![
            Value::Matrix(x.clone()),
            Value::Matrix(y.clone()),
            Value::Matrix(z_clean),
        ],
        out,
    )?;
    let Value::Matrix(c) = c else {
        return Ok(());
    };
    let (mut px, mut py, mut pz) = (Vec::new(), Vec::new(), Vec::new());
    let mut k = 0;
    while k < c.cols() {
        let n = c.get(1, k) as usize;
        if !px.is_empty() {
            px.push(f64::NAN);
            py.push(f64::NAN);
            pz.push(f64::NAN);
        }
        for j in k + 1..(k + 1 + n).min(c.cols()) {
            px.push(c.get(0, j));
            py.push(c.get(1, j));
            pz.push(z_min);
        }
        k += n + 1;
    }
    if !px.is_empty() {
        e.call("line", vec![row(&px)?, row(&py)?, row(&pz)?], out)?;
    }
    Ok(())
}

// ------------------------------------------------ fsurf / fmesh

fn surface_plot(
    e: &mut Engine,
    args: &[Value],
    mesh: bool,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let who = if mesh { "fmesh" } else { "fsurf" };
    let mut k = 0;
    while k < args.len() && is_func_arg(&args[k]) {
        k += 1;
    }
    if k == 0 {
        if matches!(args.first(), Some(Value::Container(Array::Sym(_)))) {
            return Err(format!(
                "{who} requires a scalar symbolic expression or function handle"
            ));
        }
        return Err(format!(
            "{who} requires a function handle or symbolic expression, for example {who}(@(x,y) x.^2 + y.^2)"
        ));
    }
    if !matches!(k, 1 | 3) {
        return Err(format!(
            "{who} takes one function f(x,y) or three parametric functions x(u,v), y(u,v), z(u,v)"
        ));
    }
    let functions = convert_sym_tuple(e, &args[..k], 2, false, out)?;
    let mut interval = [-5., 5., -5., 5.];
    if let Some(a) = args.get(k)
        && text(a).is_none()
    {
        interval = parse_interval_2d(e, a, who, out)?;
        k += 1;
    }
    let mut density = 35usize;
    let mut show_contours = false;
    let mut rest = Vec::new();
    let mut i = k;
    while i < args.len() {
        if text(&args[i]).is_some_and(|t| t.eq_ignore_ascii_case("MeshDensity")) {
            let value = args
                .get(i + 1)
                .ok_or(format!("{who}: MeshDensity needs a value"))?;
            density = parse_mesh_density(e, value, who, 1000)?;
            i += 2;
        } else if text(&args[i]).is_some_and(|t| t.eq_ignore_ascii_case("ShowContours")) {
            let value = args
                .get(i + 1)
                .ok_or(format!("{who}: ShowContours needs a value"))?;
            show_contours = on_off(value, who, "ShowContours")?;
            i += 2;
        } else {
            rest.push(args[i].clone());
            i += 1;
        }
    }
    let [x0, x1, y0, y1] = interval;
    let (gx, gy) = meshgrid(&linspace(x0, x1, density), &linspace(y0, y1, density))?;
    let (x, y, z) = if functions.len() == 1 {
        let z = eval_grid(e, &functions[0], &[&gx, &gy], who, out)?;
        (gx, gy, z)
    } else {
        let x = eval_grid(e, &functions[0], &[&gx, &gy], who, out)?;
        let y = eval_grid(e, &functions[1], &[&gx, &gy], who, out)?;
        let z = eval_grid(e, &functions[2], &[&gx, &gy], who, out)?;
        (x, y, z)
    };
    let cmd = if mesh { "mesh" } else { "surf" };
    let mut call_args = vec![
        Value::Matrix(x.clone()),
        Value::Matrix(y.clone()),
        Value::Matrix(z.clone()),
    ];
    call_args.extend(rest);
    let h = e.call(cmd, call_args, out)?;
    if show_contours {
        add_surface_contours(e, &x, &y, &z, out)?;
    }
    Ok(vec![h])
}

/// `fsurf(f)`, `fsurf(f, [xmin xmax ymin ymax])`, `fsurf(fx, fy, fz, [umin
/// umax vmin vmax])`, then surf options, `MeshDensity` (default 35) and
/// `ShowContours`.
pub(super) fn fsurf(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    surface_plot(e, args, false, out)
}

/// `fmesh(f)`, `fmesh(f, [xmin xmax ymin ymax])`, `fmesh(fx, fy, fz, [umin
/// umax vmin vmax])`, then mesh options, `MeshDensity` (default 35) and
/// `ShowContours`.
pub(super) fn fmesh(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    surface_plot(e, args, true, out)
}

// ------------------------------------------------ fimplicit

/// `fimplicit(f)`, `fimplicit(f, [xmin xmax ymin ymax])`, then a LineSpec,
/// plot options and `MeshDensity` (default 151): the zero contour of `f` (or
/// `lhs - rhs` for symbolic `lhs == rhs`) as one line (NaN-separated pieces).
pub(super) fn fimplicit(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    let who = "fimplicit";
    if args.is_empty() || !is_func_arg(&args[0]) {
        return Err(
            "fimplicit requires a function handle or symbolic expression, for example fimplicit(@(x,y) x.^2 + y.^2 - 1)"
                .into(),
        );
    }
    if args.get(1).is_some_and(is_func_arg) {
        return Err("fimplicit takes one function f(x,y)".into());
    }
    let func = convert_sym_func(e, &args[0], 2, true, out)?;
    let mut k = 1;
    let mut interval = [-5., 5., -5., 5.];
    if let Some(a) = args.get(k)
        && text(a).is_none()
    {
        interval = parse_interval_2d(e, a, who, out)?;
        k += 1;
    }
    let mut density = 151usize;
    let mut rest = Vec::new();
    let mut i = k;
    while i < args.len() {
        if text(&args[i]).is_some_and(|t| t.eq_ignore_ascii_case("MeshDensity")) {
            let value = args
                .get(i + 1)
                .ok_or("fimplicit: MeshDensity needs a value")?;
            density = parse_mesh_density(e, value, who, 1000)?;
            i += 2;
        } else {
            rest.push(args[i].clone());
            i += 1;
        }
    }
    let [x0, x1, y0, y1] = interval;
    let xs = linspace(x0, x1, density);
    let ys = linspace(y0, y1, density);
    let (gx, gy) = meshgrid(&xs, &ys)?;
    let f = sanitize_infs(eval_grid(e, &func, &[&gx, &gy], who, out)?)?;
    let c = e.call(
        "contourc",
        vec![row(&xs)?, row(&ys)?, Value::Matrix(f), row(&[0., 0.])?],
        out,
    )?;
    let Value::Matrix(c) = c else {
        return Err("fimplicit: contourc returned no contour matrix".into());
    };
    let (mut px, mut py) = (Vec::new(), Vec::new());
    let mut col = 0;
    while col < c.cols() {
        let n = c.get(1, col) as usize;
        if !px.is_empty() {
            px.push(f64::NAN);
            py.push(f64::NAN);
        }
        for j in col + 1..(col + 1 + n).min(c.cols()) {
            px.push(c.get(0, j));
            py.push(c.get(1, j));
        }
        col += n + 1;
    }
    if px.is_empty() {
        px.push(f64::NAN);
        py.push(f64::NAN);
    }
    let mut call_args = vec![row(&px)?, row(&py)?];
    call_args.extend(rest);
    let h = e.call("plot", call_args, out)?;
    // The axes show the whole interval, not just the curve.
    e.call("xlim", vec![row(&[x0, x1])?], out)?;
    e.call("ylim", vec![row(&[y0, y1])?], out)?;
    Ok(vec![h])
}

// ------------------------------------------------ fplot3

#[derive(Copy, Clone)]
enum VecMode {
    Unknown,
    Vector,
    Scalar,
}

fn eval_1d_points(
    e: &mut Engine,
    f: &FunctionHandle,
    ts: &[f64],
    mode: &mut VecMode,
    who: &str,
    out: &mut Execution,
) -> Result<Vec<f64>> {
    e.check_cancel()?;
    let t_mat = Matrix::from_column_slice(1, ts.len(), ts)?;
    match *mode {
        VecMode::Unknown => {
            if let Some(values) = try_vector(e, f, &[&t_mat], who, out)? {
                let mid = ts.len() / 2;
                let last = ts.len().saturating_sub(1);
                let mut ok = true;
                for k in [0, mid, last] {
                    if k >= ts.len() {
                        continue;
                    }
                    let v = eval_point(e, f, &[&t_mat], k, who, out)?;
                    let w = values[k];
                    let same = (v.is_nan() && w.is_nan())
                        || v == w
                        || (v - w).abs() <= 1e-9 * v.abs().max(w.abs());
                    if !same {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    *mode = VecMode::Vector;
                    return Ok(values);
                }
            }
            *mode = VecMode::Scalar;
        }
        VecMode::Vector => {
            if let Some(values) = try_vector(e, f, &[&t_mat], who, out)? {
                return Ok(values);
            }
            *mode = VecMode::Scalar;
        }
        VecMode::Scalar => {}
    }
    let mut vals = Vec::with_capacity(ts.len());
    for k in 0..ts.len() {
        vals.push(eval_point(e, f, &[&t_mat], k, who, out)?);
    }
    Ok(vals)
}

fn component_tol(vals: &[f64], extra: &[f64]) -> f64 {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut max_abs = 0.0_f64;
    for &v in vals.iter().chain(extra.iter()) {
        if v.is_finite() {
            lo = lo.min(v);
            hi = hi.max(v);
            max_abs = max_abs.max(v.abs());
        }
    }
    let span = if lo.is_finite() { hi - lo } else { 0.0 };
    if span > 0.0 {
        (2.5e-4 * span).max(1e-12 * max_abs)
    } else {
        1e-12 * max_abs.max(1.0)
    }
}

fn needs_refine(v0: f64, v1: f64, vm: f64, tol: f64) -> bool {
    if v0.is_finite() && v1.is_finite() && vm.is_finite() {
        (vm - 0.5 * (v0 + v1)).abs() > tol
    } else {
        !(v0.is_nan() && v1.is_nan() && vm.is_nan())
    }
}

fn sample_parametric_3d(
    e: &mut Engine,
    funcs: &[FunctionHandle],
    interval: [f64; 2],
    density: usize,
    who: &str,
    out: &mut Execution,
) -> Result<(Matrix, Matrix, Matrix)> {
    const MAX_POINTS: usize = 5000;
    const MAX_PASSES: usize = 14;
    let n = density.clamp(2, MAX_POINTS);
    let mut modes = [VecMode::Unknown; 3];
    let mut ts = linspace(interval[0], interval[1], n);
    let mut xs = eval_1d_points(e, &funcs[0], &ts, &mut modes[0], who, out)?;
    let mut ys = eval_1d_points(e, &funcs[1], &ts, &mut modes[1], who, out)?;
    let mut zs = eval_1d_points(e, &funcs[2], &ts, &mut modes[2], who, out)?;
    let min_width = (interval[1] - interval[0]).abs() * 1e-7;
    let mut active = vec![true; ts.len() - 1];

    for _ in 0..MAX_PASSES {
        if ts.len() >= MAX_POINTS {
            break;
        }
        let mids: Vec<usize> = (0..ts.len() - 1)
            .filter(|&i| active[i] && (ts[i + 1] - ts[i]).abs() > min_width)
            .collect();
        if mids.is_empty() {
            break;
        }
        let mt: Vec<f64> = mids.iter().map(|&i| 0.5 * (ts[i] + ts[i + 1])).collect();
        let mx = eval_1d_points(e, &funcs[0], &mt, &mut modes[0], who, out)?;
        let my = eval_1d_points(e, &funcs[1], &mt, &mut modes[1], who, out)?;
        let mz = eval_1d_points(e, &funcs[2], &mt, &mut modes[2], who, out)?;
        let tol_x = component_tol(&xs, &mx);
        let tol_y = component_tol(&ys, &my);
        let tol_z = component_tol(&zs, &mz);
        let mut budget = MAX_POINTS.saturating_sub(ts.len());
        let cap = (ts.len() + mids.len()).min(MAX_POINTS);
        let (mut nt, mut nx, mut ny, mut nz, mut nactive) = (
            Vec::with_capacity(cap),
            Vec::with_capacity(cap),
            Vec::with_capacity(cap),
            Vec::with_capacity(cap),
            Vec::with_capacity(cap),
        );
        let mut next = 0;
        let mut any_inserted = false;
        for i in 0..ts.len() {
            nt.push(ts[i]);
            nx.push(xs[i]);
            ny.push(ys[i]);
            nz.push(zs[i]);
            if i + 1 == ts.len() {
                break;
            }
            if next < mids.len() && mids[next] == i {
                let refine = needs_refine(xs[i], xs[i + 1], mx[next], tol_x)
                    || needs_refine(ys[i], ys[i + 1], my[next], tol_y)
                    || needs_refine(zs[i], zs[i + 1], mz[next], tol_z);
                if refine && budget > 0 {
                    nt.push(mt[next]);
                    nx.push(mx[next]);
                    ny.push(my[next]);
                    nz.push(mz[next]);
                    nactive.extend([true, true]);
                    budget -= 1;
                    any_inserted = true;
                } else {
                    nactive.push(false);
                }
                next += 1;
            } else {
                nactive.push(false);
            }
        }
        if !any_inserted {
            break;
        }
        ts = nt;
        xs = nx;
        ys = ny;
        zs = nz;
        active = nactive;
    }

    Ok((
        Matrix::from_column_vec(1, xs.len(), xs)?,
        Matrix::from_column_vec(1, ys.len(), ys)?,
        Matrix::from_column_vec(1, zs.len(), zs)?,
    ))
}

/// `fplot3(xt, yt, zt[, tinterval][, LineSpec][, Name, Value])`: 3-D parametric
/// space curve. Default `tinterval = [-5, 5]`, `MeshDensity = 23` (`2..=5000`)
/// initial evaluation points with bounded adaptive refinement.
pub(super) fn fplot3(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    let who = "fplot3";
    if args.len() < 3 || !is_func_arg(&args[0]) || !is_func_arg(&args[1]) || !is_func_arg(&args[2])
    {
        return Err(
            "fplot3 requires three functions x(t), y(t), z(t) as handles or symbolic expressions"
                .into(),
        );
    }
    let funcs = convert_sym_tuple(e, &args[..3], 1, false, out)?;
    let mut k = 3;
    let mut interval = [-5., 5.];
    if let Some(a) = args.get(k)
        && text(a).is_none()
    {
        interval = parse_interval_1d(e, a, who, out)?;
        k += 1;
    }
    let mut density = 23usize;
    let mut rest = Vec::new();
    let mut i = k;
    while i < args.len() {
        if text(&args[i]).is_some_and(|t| t.eq_ignore_ascii_case("MeshDensity")) {
            let value = args.get(i + 1).ok_or("fplot3: MeshDensity needs a value")?;
            density = parse_mesh_density(e, value, who, 5000)?;
            i += 2;
        } else {
            rest.push(args[i].clone());
            i += 1;
        }
    }
    let (xs, ys, zs) = sample_parametric_3d(e, &funcs, interval, density, who, out)?;
    let mut call_args = vec![Value::Matrix(xs), Value::Matrix(ys), Value::Matrix(zs)];
    call_args.extend(rest);
    let h = e.call("plot3", call_args, out)?;
    Ok(vec![h])
}

// ------------------------------------------------ fcontour

/// `fcontour(f[, xyinterval][, LineSpec][, Name, Value])`: contour plot of
/// `f(x, y)`. Default `xyinterval = [-5 5 -5 5]`, `MeshDensity = 71`,
/// `'Fill'` `'off'` (`'on'` delegates to `contourf`).
pub(super) fn fcontour(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    let who = "fcontour";
    if args.is_empty() || !is_func_arg(&args[0]) {
        return Err(
            "fcontour requires a function handle or symbolic expression, for example fcontour(@(x,y) x.^2 - y.^2)"
                .into(),
        );
    }
    if args.get(1).is_some_and(is_func_arg) {
        return Err("fcontour takes one function f(x,y)".into());
    }
    let func = convert_sym_func(e, &args[0], 2, false, out)?;
    let mut k = 1;
    let mut interval = [-5., 5., -5., 5.];
    if let Some(a) = args.get(k)
        && text(a).is_none()
    {
        interval = parse_interval_2d(e, a, who, out)?;
        k += 1;
    }
    let mut density = 71usize;
    let mut fill = false;
    let mut rest = Vec::new();
    let mut i = k;
    while i < args.len() {
        if text(&args[i]).is_some_and(|t| t.eq_ignore_ascii_case("MeshDensity")) {
            let value = args
                .get(i + 1)
                .ok_or("fcontour: MeshDensity needs a value")?;
            density = parse_mesh_density(e, value, who, 1000)?;
            i += 2;
        } else if text(&args[i]).is_some_and(|t| t.eq_ignore_ascii_case("Fill")) {
            let value = args.get(i + 1).ok_or("fcontour: Fill needs a value")?;
            fill = on_off(value, who, "Fill")?;
            i += 2;
        } else if text(&args[i]).is_some_and(|t| {
            t.eq_ignore_ascii_case("LevelList") || t.eq_ignore_ascii_case("LevelStep")
        }) && let Some(val) = args.get(i + 1)
        {
            rest.push(args[i].clone());
            if matches!(val, Value::Container(Array::Sym(_))) {
                rest.push(e.call("double", vec![val.clone()], out)?);
            } else {
                rest.push(val.clone());
            }
            i += 2;
        } else {
            rest.push(args[i].clone());
            i += 1;
        }
    }
    let [x0, x1, y0, y1] = interval;
    let xs = linspace(x0, x1, density);
    let ys = linspace(y0, y1, density);
    let (gx, gy) = meshgrid(&xs, &ys)?;
    let z = sanitize_infs(eval_grid(e, &func, &[&gx, &gy], who, out)?)?;
    let mut call_args = vec![row(&xs)?, row(&ys)?, Value::Matrix(z)];
    call_args.extend(rest);
    let cmd = if fill { "contourf" } else { "contour" };
    // contour/contourf return [C, h]; fcontour returns the contour handle h.
    let mut res = super::super::plots_2d_more::call(e, cmd, &call_args, 2, out)?;
    let h = res.pop().ok_or("fcontour: contour returned no handle")?;
    Ok(vec![h])
}

// ------------------------------------------------ fpolarplot

/// `fpolarplot(r_fn[, theta_interval][, LineSpec][, Name, Value])`: polar curve
/// `r = r_fn(theta)`. Default `theta_interval = [0, 2*pi]`, `MeshDensity = 200`.
pub(super) fn fpolarplot(
    e: &mut Engine,
    args: &[Value],
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let who = "fpolarplot";
    if args.is_empty() || !is_func_arg(&args[0]) {
        return Err(
            "fpolarplot requires a function handle or symbolic expression, for example fpolarplot(@(t) 1 + cos(t))"
                .into(),
        );
    }
    if args.get(1).is_some_and(is_func_arg) {
        return Err("fpolarplot takes one function r(theta)".into());
    }
    let func = convert_sym_func(e, &args[0], 1, false, out)?;
    let mut k = 1;
    let mut interval = [0., std::f64::consts::TAU];
    if let Some(a) = args.get(k)
        && text(a).is_none()
    {
        interval = parse_interval_1d(e, a, who, out)?;
        k += 1;
    }
    let mut density = 200usize;
    let mut rest = Vec::new();
    let mut i = k;
    while i < args.len() {
        if text(&args[i]).is_some_and(|t| t.eq_ignore_ascii_case("MeshDensity")) {
            let value = args
                .get(i + 1)
                .ok_or("fpolarplot: MeshDensity needs a value")?;
            density = parse_mesh_density(e, value, who, 5000)?;
            i += 2;
        } else {
            rest.push(args[i].clone());
            i += 1;
        }
    }
    let thetas = linspace(interval[0], interval[1], density);
    let t_mat = Matrix::from_column_slice(1, thetas.len(), &thetas)?;
    let rs = eval_grid(e, &func, &[&t_mat], who, out)?;
    let mut call_args = vec![row(&thetas)?, Value::Matrix(rs)];
    call_args.extend(rest);
    let h = e.call("polarplot", call_args, out)?;
    Ok(vec![h])
}
