//! `fimplicit3` (3-D implicit isosurface plot) and the legacy `ez*` plot family
//! (`ezplot`, `ezplot3`, `ezpolar`, `ezsurf`, `ezmesh`, `ezcontour`,
//! `ezcontourf`, `ezmeshc`, `ezsurfc`).
//!
//! Reuses `func_plots` sym-to-handle/interval conversion and plotting helpers,
//! plus `isosurface` and `patch` for 3-D implicit surfaces.
use super::func_plots::{
    convert_sym_func, convert_sym_interval, convert_sym_tuple, eval_grid, fcontour, fimplicit,
    fmesh, fplot3, fpolarplot, fsurf, is_func_arg, linspace, meshgrid, parse_interval_1d,
    parse_interval_2d,
};
use super::{Engine, Execution, Value, row, scalar, text};
use crate::{Array, Matrix, Result};
use std::f64::consts::TAU;

// ------------------------------------------------------------------ fimplicit3

const MAX_IMPLICIT3_DENSITY: usize = 100;

fn parse_interval_3d(
    e: &mut Engine,
    arg: &Value,
    who: &str,
    out: &mut Execution,
) -> Result<[f64; 6]> {
    let m = convert_sym_interval(e, arg, who, out)?;
    let d = m.data();
    let interval = match d.len() {
        2 => [d[0], d[1], d[0], d[1], d[0], d[1]],
        6 => [d[0], d[1], d[2], d[3], d[4], d[5]],
        _ => {
            return Err(format!(
                "{who}: the interval must be [min max] or [xmin xmax ymin ymax zmin zmax]"
            ));
        }
    };
    if interval.iter().any(|v| !v.is_finite())
        || interval[0] >= interval[1]
        || interval[2] >= interval[3]
        || interval[4] >= interval[5]
    {
        return Err(format!("{who}: the interval must be finite and increasing"));
    }
    Ok(interval)
}

fn parse_density(e: &Engine, value: &Value, who: &str, max_density: usize) -> Result<usize> {
    let d = scalar(e, value, who, "MeshDensity")?;
    if !(2. ..=max_density as f64).contains(&d) || d.fract() != 0. {
        return Err(format!(
            "{who}: MeshDensity must be an integer in 2..{max_density}"
        ));
    }
    Ok(d as usize)
}

/// Build 3-D coordinate grids `(X, Y, Z)` with `[row, col, page] = [y, x, z]`
/// `meshgrid` layout expected by `src/engine/volume/iso.rs`.
fn meshgrid3(e: &Engine, xs: &[f64], ys: &[f64], zs: &[f64]) -> Result<(Matrix, Matrix, Matrix)> {
    let (ny, nx, nz) = (ys.len(), xs.len(), zs.len());
    let n = ny
        .checked_mul(nx)
        .and_then(|v| v.checked_mul(nz))
        .ok_or("fimplicit3: grid dimensions overflow")?;
    e.preflight_elements(4 * n)?;
    let mut gx = Vec::with_capacity(n);
    let mut gy = Vec::with_capacity(n);
    let mut gz = Vec::with_capacity(n);
    let mut idx = 0usize;
    for &z in zs {
        for &x in xs {
            for &y in ys {
                if idx.is_multiple_of(4096) {
                    e.check_cancel()?;
                }
                idx += 1;
                gx.push(x);
                gy.push(y);
                gz.push(z);
            }
        }
    }
    let cols = nx * nz;
    let dims = [ny, nx, nz];
    Ok((
        Matrix::from_column_vec(ny, cols, gx)?.with_dims(&dims)?,
        Matrix::from_column_vec(ny, cols, gy)?.with_dims(&dims)?,
        Matrix::from_column_vec(ny, cols, gz)?.with_dims(&dims)?,
    ))
}

/// `fimplicit3(f[, interval][, Name, Value])`: 3-D implicit surface `f(x,y,z) = 0`
/// (or `lhs == rhs` for symbolic equations). Default interval `[-5 5 -5 5 -5 5]`,
/// default `MeshDensity = 35` (`2..=100`).
pub(super) fn fimplicit3(
    e: &mut Engine,
    args: &[Value],
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let who = "fimplicit3";
    if args.is_empty() || !is_func_arg(&args[0]) {
        return Err(
            "fimplicit3 requires a function handle or symbolic expression, for example fimplicit3(@(x,y,z) x.^2 + y.^2 + z.^2 - 4)"
                .into(),
        );
    }
    if args.get(1).is_some_and(is_func_arg) {
        return Err("fimplicit3 takes one function f(x,y,z)".into());
    }
    let func = convert_sym_func(e, &args[0], 3, true, out)?;
    let mut k = 1;
    let mut interval = [-5., 5., -5., 5., -5., 5.];
    if let Some(a) = args.get(k)
        && text(a).is_none()
    {
        interval = parse_interval_3d(e, a, who, out)?;
        k += 1;
    }
    if !(args.len() - k).is_multiple_of(2) {
        return Err("fimplicit3: properties must be Name,Value pairs".into());
    }
    let mut density = 35usize;
    let mut rest = Vec::new();
    let mut has_face_color = false;
    let mut has_edge_color = false;
    let mut has_cdata = false;
    for pair in args[k..].chunks(2) {
        let Some(name) = text(&pair[0]) else {
            return Err("fimplicit3: property names must be text".into());
        };
        if name.eq_ignore_ascii_case("MeshDensity") {
            density = parse_density(e, &pair[1], who, MAX_IMPLICIT3_DENSITY)?;
        } else {
            if name.eq_ignore_ascii_case("FaceColor") {
                has_face_color = true;
            } else if name.eq_ignore_ascii_case("EdgeColor") {
                has_edge_color = true;
            } else if name.eq_ignore_ascii_case("FaceVertexCData")
                || name.eq_ignore_ascii_case("CData")
            {
                has_cdata = true;
            }
            rest.extend_from_slice(pair);
        }
    }

    let [x0, x1, y0, y1, z0, z1] = interval;
    let xs = linspace(x0, x1, density);
    let ys = linspace(y0, y1, density);
    let zs = linspace(z0, z1, density);
    let (gx, gy, gz) = meshgrid3(e, &xs, &ys, &zs)?;
    let v =
        eval_grid(e, &func, &[&gx, &gy, &gz], who, out)?.with_dims(&[density, density, density])?;
    drop((gx, gy, gz));

    let fv = e.call(
        "isosurface",
        vec![
            row(&xs)?,
            row(&ys)?,
            row(&zs)?,
            Value::Matrix(v),
            Value::Matrix(Matrix::scalar(0.)),
        ],
        out,
    )?;
    let Value::Container(Array::Struct(s)) = fv else {
        return Err("fimplicit3: isosurface returned no geometry".into());
    };
    let field = |name: &str| -> Result<Matrix> {
        let idx = s
            .field_names()
            .iter()
            .position(|f| f == name)
            .ok_or_else(|| format!("fimplicit3: isosurface output missing '{name}'"))?;
        match s.get(idx, 0)?.as_ref() {
            Array::Numeric(m) => Ok(m.clone()),
            _ => Err(format!("fimplicit3: isosurface '{name}' is not numeric")),
        }
    };
    let faces = field("faces")?;
    let vertices = field("vertices")?;

    let held = e.figure.as_ref().is_some_and(|f| f.hold);
    if !held && e.figure.is_some() {
        e.call("cla", vec![], out)?;
    }

    let mut patch_args = vec![
        Value::Text("Faces".into()),
        Value::Matrix(faces),
        Value::Text("Vertices".into()),
        Value::Matrix(vertices.clone()),
    ];
    if !has_face_color {
        patch_args.extend([
            Value::Text("FaceColor".into()),
            Value::Text("interp".into()),
        ]);
    }
    if !has_edge_color {
        patch_args.extend([Value::Text("EdgeColor".into()), Value::Text("none".into())]);
    }
    if !has_cdata && vertices.rows() > 0 && vertices.cols() == 3 {
        let nv = vertices.rows();
        let z_col = Matrix::from_column_slice(nv, 1, &vertices.data()[2 * nv..3 * nv])?;
        patch_args.extend([Value::Text("FaceVertexCData".into()), Value::Matrix(z_col)]);
    }
    patch_args.extend(rest);

    let h = e.call("patch", patch_args, out)?;
    e.call("xlim", vec![row(&[x0, x1])?], out)?;
    e.call("ylim", vec![row(&[y0, y1])?], out)?;
    e.call("zlim", vec![row(&[z0, z1])?], out)?;
    if !held
        || e.figure
            .as_ref()
            .is_some_and(|f| f.axes.view == crate::plot::view3d::VIEW_2D)
    {
        e.call("view", vec![Value::Matrix(Matrix::scalar(3.))], out)?;
    }
    Ok(vec![h])
}

// ------------------------------------------------------------------ ez* common

struct EzInput {
    value: Value,
    label: String,
    vars: Vec<String>,
    is_eq: bool,
}

fn ez_text(v: &Value) -> Option<String> {
    match v {
        Value::Text(s) | Value::QuotedString(s) => Some(s.clone()),
        Value::Container(Array::Str(s)) if s.len() == 1 => {
            s.data()[0].as_deref().map(str::to_owned)
        }
        _ => None,
    }
}

fn is_ez_func_arg(arg: &Value, exclude_keywords: &[&str]) -> bool {
    if is_func_arg(arg) {
        return true;
    }
    if let Some(s) = ez_text(arg) {
        let trimmed = s.trim();
        return !exclude_keywords
            .iter()
            .any(|kw| trimmed.eq_ignore_ascii_case(kw));
    }
    false
}

/// Rewrite a lone `=` (as in legacy `ezplot('x^2 + y^2 = 1')`) to `==` without
/// disturbing `==`, `~=`, `<=`, `>=`, or `!=`.
fn normalize_ez_eq(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len() + 1);
    for (i, &c) in chars.iter().enumerate() {
        if c == '=' {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            let next = chars.get(i + 1).copied();
            if !matches!(prev, Some('=' | '~' | '<' | '>' | '!')) && next != Some('=') {
                out.push_str("==");
                continue;
            }
        }
        out.push(c);
    }
    out
}

fn strip_anon_header(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("@(")
        && let Some(close) = rest.find(')')
    {
        let body = rest[close + 1..].trim();
        if !body.is_empty() {
            return body.to_owned();
        }
    }
    trimmed.to_owned()
}

fn resolve_named_handle_vars(e: &mut Engine, h: &crate::FunctionHandle) -> Result<Vec<String>> {
    let resolved = if let Some(function) = super::super::user_functions::nested::bound(h) {
        Some(function.clone())
    } else if let Some(file) = h.private_file() {
        e.prv_bound_function(h.func2str(), file)?
    } else if let Some(file) = h.bound_source() {
        let scope = h
            .scope()
            .and_then(|s| s.downcast_ref::<super::super::user_functions::HandleScope>());
        let kept = || scope?.ctx_function(h.func2str(), file?);
        match e.ctx_source_function(h.func2str(), file).or_else(kept) {
            Some(function) => Some(function),
            None => e.ctx_path_function(h.func2str())?,
        }
    } else if h.is_global() {
        e.ctx_path_function(h.func2str())?
    } else {
        e.resolve_function(h.func2str())?
    };
    let Some(function) = resolved else {
        return Ok(Vec::new());
    };
    let arity = if function.variadic() {
        function.input_count().saturating_sub(1)
    } else {
        function.input_count()
    };
    Ok(match arity {
        0 => Vec::new(),
        1 => vec!["x".into()],
        2 => vec!["x".into(), "y".into()],
        n => (1..=n).map(|k| format!("x{k}")).collect(),
    })
}

fn parse_ez_input(e: &mut Engine, arg: &Value, who: &str, out: &mut Execution) -> Result<EzInput> {
    match arg {
        Value::Container(Array::Handle(h)) => {
            let (vars, label) = if let Some((anon, _)) = h.anonymous_parts() {
                (anon.params.clone(), strip_anon_header(&anon.text))
            } else if let Some(name) = h.name() {
                (resolve_named_handle_vars(e, h)?, name.to_owned())
            } else {
                (Vec::new(), h.display())
            };
            Ok(EzInput {
                value: arg.clone(),
                label,
                vars,
                is_eq: false,
            })
        }
        Value::Container(Array::Sym(s)) => {
            if let Some(fun) = matsym::symfun::SymFun::of(s) {
                if !fun.body.is_scalar() {
                    return Err(format!("{who} requires a scalar symbolic expression"));
                }
                let expr = &fun.body.data[0];
                let is_eq = matches!(expr.node(), matsym::Node::Rel(matsym::RelOp::Eq, _, _));
                let vars = fun.args.iter().map(|a| a.to_string()).collect();
                let label = matsym::print::to_matlab(expr);
                Ok(EzInput {
                    value: arg.clone(),
                    label,
                    vars,
                    is_eq,
                })
            } else {
                if !s.is_scalar() {
                    return Err(format!("{who} requires a scalar symbolic expression"));
                }
                let expr = &s.data[0];
                let is_eq = matches!(expr.node(), matsym::Node::Rel(matsym::RelOp::Eq, _, _));
                let mut vars: Vec<String> = matsym::assume::symbols(expr)
                    .into_iter()
                    .map(|n| n.to_string())
                    .collect();
                vars.sort();
                vars.dedup();
                let label = matsym::print::to_matlab(expr);
                Ok(EzInput {
                    value: arg.clone(),
                    label,
                    vars,
                    is_eq,
                })
            }
        }
        _ => {
            let Some(raw) = ez_text(arg) else {
                return Err(format!(
                    "{who} requires a symbolic expression, function handle, or expression string"
                ));
            };
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(format!("{who}: expression string must not be empty"));
            }
            let normalized = normalize_ez_eq(trimmed);
            let sym_val = e.call("str2sym", vec![Value::Text(normalized)], out)?;
            let Value::Container(Array::Sym(ref s)) = sym_val else {
                return Err(format!("{who}: failed to parse expression '{trimmed}'"));
            };
            if !s.is_scalar() {
                return Err(format!("{who} requires a scalar symbolic expression"));
            }
            let expr = &s.data[0];
            let is_eq = matches!(expr.node(), matsym::Node::Rel(matsym::RelOp::Eq, _, _));
            let mut vars: Vec<String> = matsym::assume::symbols(expr)
                .into_iter()
                .map(|n| n.to_string())
                .collect();
            vars.sort();
            vars.dedup();
            Ok(EzInput {
                value: sym_val,
                label: trimmed.to_owned(),
                vars,
                is_eq,
            })
        }
    }
}

fn x_label(vars: &[String]) -> String {
    vars.first().cloned().unwrap_or_else(|| "x".into())
}

fn xy_labels(vars: &[String]) -> (String, String) {
    match vars {
        [] => ("x".into(), "y".into()),
        [v] if v == "y" => ("x".into(), "y".into()),
        [v] => (v.clone(), "y".into()),
        [v0, v1, ..] => (v0.clone(), v1.clone()),
    }
}

fn set_title(e: &mut Engine, title: &str, out: &mut Execution) -> Result<()> {
    e.call("title", vec![Value::Text(title.to_owned())], out)?;
    Ok(())
}

fn set_labels(
    e: &mut Engine,
    xl: Option<&str>,
    yl: Option<&str>,
    zl: Option<&str>,
    out: &mut Execution,
) -> Result<()> {
    if let Some(xl) = xl {
        e.call("xlabel", vec![Value::Text(xl.to_owned())], out)?;
    }
    if let Some(yl) = yl {
        e.call("ylabel", vec![Value::Text(yl.to_owned())], out)?;
    }
    if let Some(zl) = zl {
        e.call("zlabel", vec![Value::Text(zl.to_owned())], out)?;
    }
    Ok(())
}

/// Parse optional 2-D domain (`[a b]` or `[xmin xmax ymin ymax]`) and optional
/// scalar grid size `n` (mapped to `MeshDensity`), plus optional `'circ'` flag.
fn parse_ez_2d_extras(
    e: &mut Engine,
    extras: &[Value],
    who: &str,
    allow_circ: bool,
    out: &mut Execution,
) -> Result<([f64; 4], Option<usize>, bool)> {
    let mut domain: Option<[f64; 4]> = None;
    let mut density: Option<usize> = None;
    let mut circ = false;
    for a in extras {
        if let Some(s) = ez_text(a) {
            if allow_circ && s.trim().eq_ignore_ascii_case("circ") {
                if circ {
                    return Err(format!("{who}: duplicate 'circ' option"));
                }
                circ = true;
            } else {
                return Err(format!("{who}: unexpected text argument '{s}'"));
            }
        } else {
            let m = convert_sym_interval(e, a, who, out)?;
            if m.len() == 1 {
                if density.is_some() {
                    return Err(format!("{who}: duplicate grid resolution argument"));
                }
                density = Some(parse_density(e, &Value::Matrix(m), who, 1000)?);
            } else {
                if domain.is_some() {
                    return Err(format!("{who}: duplicate domain argument"));
                }
                domain = Some(parse_interval_2d(e, a, who, out)?);
            }
        }
    }
    Ok((domain.unwrap_or([-TAU, TAU, -TAU, TAU]), density, circ))
}

// ------------------------------------------------------------------ ezplot

/// `ezplot(f[, domain])` or parametric `ezplot(fx, fy[, [tmin tmax]])`.
/// Auto-detects 1-var explicit (`fplot`), 2-var implicit / equation (`fimplicit`),
/// and 2-func parametric (`fplot(fx, fy, ...)`).
pub(super) fn ezplot(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    let who = "ezplot";
    if args.is_empty() {
        return Err(
            "ezplot requires a symbolic expression, function handle, or expression string".into(),
        );
    }

    // 2-func parametric form: ezplot(fx, fy[, [tmin tmax]])
    if args.len() >= 2 && is_ez_func_arg(&args[0], &[]) && is_ez_func_arg(&args[1], &[]) {
        if args.len() > 3 {
            return Err("ezplot(fx, fy[, [tmin tmax]]) accepts at most three arguments".into());
        }
        let fx = parse_ez_input(e, &args[0], who, out)?;
        let fy = parse_ez_input(e, &args[1], who, out)?;
        let domain = if let Some(d) = args.get(2) {
            parse_interval_1d(e, d, who, out)?
        } else {
            [0., TAU]
        };
        let h = e.call("fplot", vec![fx.value, fy.value, row(&domain)?], out)?;
        set_title(e, &format!("x = {}, y = {}", fx.label, fy.label), out)?;
        set_labels(e, Some("x"), Some("y"), None, out)?;
        return Ok(vec![h]);
    }

    if args.len() > 2 {
        return Err("ezplot(f[, domain]) accepts at most two arguments".into());
    }
    let f = parse_ez_input(e, &args[0], who, out)?;
    let is_implicit = f.is_eq || f.vars.len() == 2;
    if f.vars.len() > 2 {
        return Err(format!(
            "Too many symbolic variables: expected at most 2, got {} ({})",
            f.vars.len(),
            f.vars.join(", ")
        ));
    }

    if is_implicit {
        let domain = if let Some(d) = args.get(1) {
            parse_interval_2d(e, d, who, out)?
        } else {
            [-TAU, TAU, -TAU, TAU]
        };
        let mut res = fimplicit(e, &[f.value, row(&domain)?], out)?;
        let (xl, yl) = xy_labels(&f.vars);
        set_title(e, &f.label, out)?;
        set_labels(e, Some(&xl), Some(&yl), None, out)?;
        return Ok(vec![res.remove(0)]);
    }

    // 1-var explicit form: default [-2*pi, 2*pi]; also supports [xmin xmax ymin ymax].
    let (x_domain, y_lim) = if let Some(d) = args.get(1) {
        let m = convert_sym_interval(e, d, who, out)?;
        let data = m.data();
        match data.len() {
            2 => {
                if !data[0].is_finite() || !data[1].is_finite() || data[0] >= data[1] {
                    return Err("ezplot: the interval must be finite and increasing".into());
                }
                ([data[0], data[1]], None)
            }
            4 => {
                if data.iter().any(|v| !v.is_finite()) || data[0] >= data[1] || data[2] >= data[3] {
                    return Err("ezplot: the interval must be finite and increasing".into());
                }
                ([data[0], data[1]], Some([data[2], data[3]]))
            }
            _ => {
                return Err(
                    "ezplot: the interval must be [min max] or [xmin xmax ymin ymax]".into(),
                );
            }
        }
    } else {
        ([-TAU, TAU], None)
    };
    let h = e.call("fplot", vec![f.value, row(&x_domain)?], out)?;
    if let Some(yl) = y_lim {
        e.call("ylim", vec![row(&yl)?], out)?;
    }
    let xl = x_label(&f.vars);
    set_title(e, &f.label, out)?;
    set_labels(e, Some(&xl), None, None, out)?;
    Ok(vec![h])
}

// ------------------------------------------------------------------ ezplot3

/// `ezplot3(fx, fy, fz[, [tmin tmax]][, 'animate'])`: 3-D parametric curve.
/// Default domain `[0, 2*pi]`. `'animate'` is accepted as a headless no-op.
pub(super) fn ezplot3(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    let who = "ezplot3";
    if args.len() < 3
        || !is_ez_func_arg(&args[0], &["animate"])
        || !is_ez_func_arg(&args[1], &["animate"])
        || !is_ez_func_arg(&args[2], &["animate"])
    {
        return Err("ezplot3 requires three functions x(t), y(t), z(t)".into());
    }
    let fx = parse_ez_input(e, &args[0], who, out)?;
    let fy = parse_ez_input(e, &args[1], who, out)?;
    let fz = parse_ez_input(e, &args[2], who, out)?;

    let mut domain: Option<[f64; 2]> = None;
    let mut animate = false;
    for a in &args[3..] {
        if let Some(s) = ez_text(a) {
            if s.trim().eq_ignore_ascii_case("animate") && !animate {
                animate = true;
            } else {
                return Err(format!("{who}: unexpected option '{s}'"));
            }
        } else {
            if domain.is_some() {
                return Err("ezplot3: duplicate domain argument".into());
            }
            domain = Some(parse_interval_1d(e, a, who, out)?);
        }
    }
    let domain = domain.unwrap_or([0., TAU]);
    let mut res = fplot3(e, &[fx.value, fy.value, fz.value, row(&domain)?], out)?;
    set_title(
        e,
        &format!("x = {}, y = {}, z = {}", fx.label, fy.label, fz.label),
        out,
    )?;
    set_labels(e, Some("x"), Some("y"), Some("z"), out)?;
    Ok(vec![res.remove(0)])
}

// ------------------------------------------------------------------ ezpolar

/// `ezpolar(f[, [a b]])`: polar curve `r = f(theta)`, default domain `[0, 2*pi]`.
pub(super) fn ezpolar(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    let who = "ezpolar";
    if args.is_empty() || args.len() > 2 {
        return Err("Use ezpolar(f) or ezpolar(f, [a b])".into());
    }
    let f = parse_ez_input(e, &args[0], who, out)?;
    let domain = if let Some(d) = args.get(1) {
        parse_interval_1d(e, d, who, out)?
    } else {
        [0., TAU]
    };
    let mut res = fpolarplot(e, &[f.value, row(&domain)?], out)?;
    set_title(e, &f.label, out)?;
    Ok(vec![res.remove(0)])
}

// ------------------------------------------------------------------ ezsurf / ezmesh / ezsurfc / ezmeshc

struct EzSurfCircOpts<'a> {
    domain: [f64; 4],
    density: usize,
    mesh: bool,
    show_contours: bool,
    who: &'a str,
}

/// Plot a surface/mesh over a circular disk centered in `domain` (`'circ'`).
fn ez_surface_circ(
    e: &mut Engine,
    func_vals: &[Value],
    opts: &EzSurfCircOpts<'_>,
    out: &mut Execution,
) -> Result<Value> {
    let funcs = convert_sym_tuple(e, func_vals, 2, false, out)?;
    let [x0, x1, y0, y1] = opts.domain;
    let (cx, cy) = (0.5 * (x0 + x1), 0.5 * (y0 + y1));
    let (rx, ry) = (0.5 * (x1 - x0), 0.5 * (y1 - y0));
    let rs = linspace(0.0, 1.0, opts.density);
    let ths = linspace(0.0, TAU, opts.density);
    let (gr, gth) = meshgrid(&rs, &ths)?;
    let n = gr.len();
    let mut gx_data = Vec::with_capacity(n);
    let mut gy_data = Vec::with_capacity(n);
    for k in 0..n {
        let r = gr.data()[k];
        let th = gth.data()[k];
        gx_data.push(cx + rx * r * th.cos());
        gy_data.push(cy + ry * r * th.sin());
    }
    let gx = Matrix::from_column_vec(gr.rows(), gr.cols(), gx_data)?;
    let gy = Matrix::from_column_vec(gr.rows(), gr.cols(), gy_data)?;
    let (x, y, z) = if funcs.len() == 1 {
        let z = eval_grid(e, &funcs[0], &[&gx, &gy], opts.who, out)?;
        (gx, gy, z)
    } else {
        let x = eval_grid(e, &funcs[0], &[&gx, &gy], opts.who, out)?;
        let y = eval_grid(e, &funcs[1], &[&gx, &gy], opts.who, out)?;
        let z = eval_grid(e, &funcs[2], &[&gx, &gy], opts.who, out)?;
        (x, y, z)
    };
    let cmd = if opts.mesh { "mesh" } else { "surf" };
    let h = e.call(
        cmd,
        vec![Value::Matrix(x), Value::Matrix(y), Value::Matrix(z.clone())],
        out,
    )?;
    if opts.show_contours
        && funcs.len() == 1
        && let Some(z_min) = z
            .data()
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .reduce(f64::min)
    {
        let z_clean = if z.data().iter().any(|v| v.is_infinite()) {
            let data: Vec<f64> = z
                .data()
                .iter()
                .map(|&v| if v.is_infinite() { f64::NAN } else { v })
                .collect();
            Matrix::from_column_vec(z.rows(), z.cols(), data)?
        } else {
            z
        };
        let c = e.call(
            "contourc",
            vec![row(&rs)?, row(&ths)?, Value::Matrix(z_clean)],
            out,
        )?;
        if let Value::Matrix(c) = c {
            let (mut px, mut py, mut pz) = (Vec::new(), Vec::new(), Vec::new());
            let mut col = 0;
            while col < c.cols() {
                let count = c.get(1, col) as usize;
                if !px.is_empty() {
                    px.push(f64::NAN);
                    py.push(f64::NAN);
                    pz.push(f64::NAN);
                }
                for j in col + 1..(col + 1 + count).min(c.cols()) {
                    let r = c.get(0, j);
                    let th = c.get(1, j);
                    px.push(cx + rx * r * th.cos());
                    py.push(cy + ry * r * th.sin());
                    pz.push(z_min);
                }
                col += count + 1;
            }
            if !px.is_empty() {
                e.call("line", vec![row(&px)?, row(&py)?, row(&pz)?], out)?;
            }
        }
    }
    Ok(h)
}

fn ez_surface(
    e: &mut Engine,
    args: &[Value],
    mesh: bool,
    show_contours: bool,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let who = match (mesh, show_contours) {
        (false, false) => "ezsurf",
        (true, false) => "ezmesh",
        (false, true) => "ezsurfc",
        (true, true) => "ezmeshc",
    };
    if args.is_empty() || !is_ez_func_arg(&args[0], &["circ"]) {
        return Err(format!(
            "{who} requires a symbolic expression, function handle, or expression string"
        ));
    }
    let parametric = args.len() >= 3
        && is_ez_func_arg(&args[1], &["circ"])
        && is_ez_func_arg(&args[2], &["circ"]);
    let n_funcs = if parametric { 3 } else { 1 };
    let mut parsed = Vec::with_capacity(n_funcs);
    for a in &args[..n_funcs] {
        parsed.push(parse_ez_input(e, a, who, out)?);
    }
    let (domain, density, circ) = parse_ez_2d_extras(e, &args[n_funcs..], who, true, out)?;

    let func_vals: Vec<Value> = parsed.iter().map(|p| p.value.clone()).collect();
    let h = if circ {
        ez_surface_circ(
            e,
            &func_vals,
            &EzSurfCircOpts {
                domain,
                density: density.unwrap_or(35),
                mesh,
                show_contours,
                who,
            },
            out,
        )?
    } else {
        let mut call_args = func_vals;
        call_args.push(row(&domain)?);
        if let Some(d) = density {
            call_args.extend([
                Value::Text("MeshDensity".into()),
                Value::Matrix(Matrix::scalar(d as f64)),
            ]);
        }
        if show_contours {
            call_args.extend([Value::Text("ShowContours".into()), Value::Text("on".into())]);
        }
        let mut res = if mesh {
            fmesh(e, &call_args, out)?
        } else {
            fsurf(e, &call_args, out)?
        };
        res.remove(0)
    };

    if parametric {
        set_title(
            e,
            &format!(
                "x = {}, y = {}, z = {}",
                parsed[0].label, parsed[1].label, parsed[2].label
            ),
            out,
        )?;
        set_labels(e, Some("x"), Some("y"), Some("z"), out)?;
    } else {
        let (xl, yl) = xy_labels(&parsed[0].vars);
        set_title(e, &parsed[0].label, out)?;
        set_labels(e, Some(&xl), Some(&yl), Some("z"), out)?;
    }
    Ok(vec![h])
}

pub(super) fn ezsurf(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    ez_surface(e, args, false, false, out)
}

pub(super) fn ezmesh(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    ez_surface(e, args, true, false, out)
}

pub(super) fn ezsurfc(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    ez_surface(e, args, false, true, out)
}

pub(super) fn ezmeshc(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    ez_surface(e, args, true, true, out)
}

// ------------------------------------------------------------------ ezcontour / ezcontourf

fn ez_contour(
    e: &mut Engine,
    args: &[Value],
    fill: bool,
    out: &mut Execution,
) -> Result<Vec<Value>> {
    let who = if fill { "ezcontourf" } else { "ezcontour" };
    if args.is_empty() || !is_ez_func_arg(&args[0], &[]) {
        return Err(format!(
            "{who} requires a symbolic expression, function handle, or expression string"
        ));
    }
    let f = parse_ez_input(e, &args[0], who, out)?;
    let (domain, density, _) = parse_ez_2d_extras(e, &args[1..], who, false, out)?;

    let mut call_args = vec![
        f.value,
        row(&domain)?,
        Value::Text("Fill".into()),
        Value::Text(if fill { "on" } else { "off" }.into()),
    ];
    if let Some(d) = density {
        call_args.extend([
            Value::Text("MeshDensity".into()),
            Value::Matrix(Matrix::scalar(d as f64)),
        ]);
    }
    let mut res = fcontour(e, &call_args, out)?;
    let (xl, yl) = xy_labels(&f.vars);
    set_title(e, &f.label, out)?;
    set_labels(e, Some(&xl), Some(&yl), None, out)?;
    Ok(vec![res.remove(0)])
}

pub(super) fn ezcontour(e: &mut Engine, args: &[Value], out: &mut Execution) -> Result<Vec<Value>> {
    ez_contour(e, args, false, out)
}

pub(super) fn ezcontourf(
    e: &mut Engine,
    args: &[Value],
    out: &mut Execution,
) -> Result<Vec<Value>> {
    ez_contour(e, args, true, out)
}
