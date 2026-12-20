//! o1 stage 3: `dsolve` and `odeToVectorField` (MathWorks doc pages for behaviour, argument
//! forms, output shapes and printed forms; values checked against SymPy/mpmath).
//!
//! `dsolve` solves:
//! - First-order ODEs: separable, linear (integrating factor), Bernoulli, exact (and single-variable
//!   integrating factors), homogeneous (`y' = f(y/t)`), and branches nonlinear in `y'`.
//! - Linear constant-coefficient ODEs of any order: square-free characteristic roots via `solve`
//!   (`MaxDegree`), repeated/complex conjugate roots in real `exp(a*t)*cos(b*t)` / `sin` form,
//!   particular solution by undetermined coefficients with variation-of-parameters fallback.
//! - Cauchy-Euler (equidimensional) ODEs of any order via `t = exp(u)`.
//! - Reducible second-order ODEs missing `y` (`F(t, y', y'') = 0`) or autonomous (`y'' = f(y)`).
//! - Linear constant-coefficient systems (1st order and higher order via state-space reduction)
//!   using Putzer's `exp(t*A)` from `eigen::eigenvalues` + Euler real trig form + variation of
//!   parameters, plus triangular/decoupled systems.
//! - Initial/boundary/mixed conditions solved for `C1, C2, ...` via `solve` / `solve_sys`.
//!
//! `odeToVectorField` reduces higher-order ODEs or systems to a 1st-order vector field `V` in
//! `Y[1], Y[2], ...` and substitution vector `S`.

use std::collections::{BTreeMap, HashSet};

use crate::SymError;
use crate::array::SymArray;
use crate::assume::symbols;
use crate::diff::{derivative, derivative_n};
use crate::eigen::eigenvalues;
use crate::elem;
use crate::eval::Context;
use crate::expr::{
    Expr, Func, Node, RelOp, neg, split_coeff, try_add, try_add_all, try_div, try_mul, try_mul_all,
    try_pow, try_sub,
};
use crate::factor::factor_expr;
use crate::funcs::{Arg, Out, to_sym};
use crate::integrate;
use crate::linalg;
use crate::linsolve;
use crate::num::Number;
use crate::poly::{ExpandOpts, expand_expr, gcd_expr, numden_expr, simplify_fraction};
use crate::ratfun::{coeffs_in, has_sym};
use crate::simplify::{SimplifyOpts, combine_expr, simplify_expr};
use crate::solve::{SolveOpts, solve_expr};
use crate::solve_sys::solve_system_expr;
use crate::subs::subs_map;
use crate::symfun::SymFun;

type R<T> = Result<T, SymError>;

/// Warning pushed to `ctx.warnings` when `dsolve` finds no symbolic solution (doc text).
pub const NO_SOLUTION: &str = "Unable to find symbolic solution.";

/// Hard caps on ODE order and system dimension to keep symbolic work bounded.
const MAX_ODE_ORDER: usize = 16;
const MAX_SYS_VARS: usize = 12;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

// ---------------------------------------------------------------- options

#[derive(Clone, Debug)]
struct DsolveOpts {
    implicit: bool,
    ignore_analytic: bool,
    max_degree: usize,
}

impl Default for DsolveOpts {
    fn default() -> Self {
        DsolveOpts {
            implicit: false,
            ignore_analytic: false,
            max_degree: 2,
        }
    }
}

impl DsolveOpts {
    fn solve_opts(&self) -> SolveOpts {
        SolveOpts {
            ignore_analytic: self.ignore_analytic,
            max_degree: self.max_degree,
            ..SolveOpts::default()
        }
    }

    fn simplify_opts(&self) -> SimplifyOpts {
        SimplifyOpts {
            ignore_analytic: self.ignore_analytic,
            ..SimplifyOpts::default()
        }
    }
}

fn parse_bool_opt(a: &Arg, name: &str) -> R<bool> {
    match a {
        Arg::Logical { data, .. } if data.len() == 1 => Ok(data[0]),
        Arg::Double { re, im, .. } if re.len() == 1 && im.as_ref().is_none_or(|v| v[0] == 0.0) => {
            Ok(re[0] != 0.0)
        }
        Arg::Sym(s) if s.is_scalar() => match s.data[0].node() {
            Node::Bool(b) => Ok(*b),
            Node::Num(n) if n.is_real() => Ok(!n.is_zero()),
            _ => Err(invalid(&format!(
                "Value of '{name}' must be true or false."
            ))),
        },
        _ => Err(invalid(&format!(
            "Value of '{name}' must be true or false."
        ))),
    }
}

fn parse_max_degree(a: &Arg) -> R<usize> {
    let bad = || invalid("Value of 'MaxDegree' must be an integer between 1 and 4.");
    let v = match a {
        Arg::Double { re, im, .. } if re.len() == 1 && im.as_ref().is_none_or(|i| i[0] == 0.0) => {
            let x = re[0];
            if x.fract() == 0.0 && (1.0..=4.0).contains(&x) {
                Some(x as usize)
            } else {
                None
            }
        }
        Arg::Sym(s) if s.is_scalar() => s.data[0]
            .as_number()
            .and_then(|n| n.to_ibig())
            .and_then(|i| usize::try_from(&i).ok())
            .filter(|&k| (1..=4).contains(&k)),
        _ => None,
    };
    v.ok_or_else(bad)
}

struct ParsedDsolve {
    eqns: Vec<Expr>,
    conds: Vec<Expr>,
    opts: DsolveOpts,
    sf_var: Option<String>,
}

fn parse_dsolve_args(args: &[Arg], ctx: &Context) -> R<ParsedDsolve> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    let mut opts = DsolveOpts::default();
    let mut pos_end = args.len();
    for (k, a) in args.iter().enumerate() {
        if matches!(a, Arg::Text(_)) {
            pos_end = k;
            break;
        }
    }
    let rest = &args[pos_end..];
    if !rest.len().is_multiple_of(2) {
        return Err(invalid("Name-value arguments must come in pairs."));
    }
    for pair in rest.as_chunks::<2>().0 {
        let Arg::Text(key) = &pair[0] else {
            return Err(invalid("Name-value arguments must have text names."));
        };
        match key.to_ascii_lowercase().as_str() {
            "implicit" => opts.implicit = parse_bool_opt(&pair[1], "Implicit")?,
            "ignoreanalyticconstraints" => {
                opts.ignore_analytic = parse_bool_opt(&pair[1], "IgnoreAnalyticConstraints")?;
            }
            "maxdegree" => opts.max_degree = parse_max_degree(&pair[1])?,
            "expansionpoint" | "order" => {
                return Err(invalid(
                    "Series solutions ('ExpansionPoint'/'Order') in dsolve are not supported yet.",
                ));
            }
            _ => return Err(invalid(&format!("Invalid option '{key}'."))),
        }
    }
    if pos_end == 0 {
        return Err(invalid("Not enough input arguments."));
    }
    // Hint independent variable from SymFun argument if any positional arg is a symfun.
    let mut sf_var: Option<String> = None;
    let mut groups: Vec<Vec<Expr>> = Vec::with_capacity(pos_end);
    for a in &args[..pos_end] {
        let arr = to_sym(a, ctx)?;
        if sf_var.is_none()
            && let Some(sf) = SymFun::of(&arr)
            && sf.args.len() == 1
        {
            sf_var = Some(sf.args[0].to_string());
        }
        groups.push(arr.data.to_vec());
    }
    // First positional arg is always equations; subsequent args are equations if they contain
    // derivatives of a function w.r.t. the ODE's independent variable (or a new unknown function),
    // whereas `Dy(a) == 0` at a symbolic point `a != t` for an existing dependent function is a condition.
    let mut eq_vars: HashSet<String> = HashSet::new();
    let mut eq_deps: HashSet<String> = HashSet::new();
    if let Some(first) = groups.first() {
        for e in first {
            collect_ode_sigs(e, &mut eq_vars, &mut eq_deps);
        }
    }
    if eq_vars.is_empty()
        && let Some(ref v) = sf_var
    {
        eq_vars.insert(v.clone());
    }
    let mut eqns: Vec<Expr> = Vec::new();
    let mut conds: Vec<Expr> = Vec::new();
    for (idx, grp) in groups.into_iter().enumerate() {
        for e in grp {
            if idx == 0 || expr_is_additional_ode(&e, &eq_vars, &eq_deps) {
                collect_ode_sigs(&e, &mut eq_vars, &mut eq_deps);
                eqns.push(e);
            } else {
                conds.push(e);
            }
        }
    }
    if eqns.is_empty() {
        return Err(invalid("No differential equation found."));
    }
    Ok(ParsedDsolve {
        eqns,
        conds,
        opts,
        sf_var,
    })
}

// ---------------------------------------------------------------- AST & ODE scanning

fn is_builtin_named(name: &str) -> bool {
    name.starts_with("D(")
        || matches!(
            name,
            "diff"
                | "int"
                | "in"
                | "root"
                | "piecewise"
                | "nthroot"
                | "atan2"
                | "angle"
                | "sinc"
                | "psi"
                | "max"
                | "min"
                | "erf"
                | "erfc"
                | "erfi"
                | "sinint"
                | "cosint"
                | "ei"
                | "expint"
                | "logint"
                | "fresnels"
                | "fresnelc"
                | "lambertw"
                | "besselj"
                | "bessely"
                | "besseli"
                | "besselk"
                | "airy"
        )
}

/// If `e` is `diff(f(t), t, ...)` (either `k` copies of `t` or `(f(t), t, k)`), return `(f, t, order)`.
fn as_ode_diff(e: &Expr) -> Option<(String, String, usize)> {
    let Node::Fn(Func::Named(n), args) = e.node() else {
        return None;
    };
    if &**n != "diff" || args.len() < 2 {
        return None;
    }
    let (fname, var) = as_dep_call(&args[0])?;
    if args.len() == 3
        && matches!(args[1].node(), Node::Sym(v) if **v == var)
        && let Some(k) = args[2]
            .as_number()
            .and_then(|num| num.to_ibig())
            .and_then(|i| usize::try_from(&i).ok())
            .filter(|&k| k >= 1)
    {
        return Some((fname, var, k));
    }
    if args[1..]
        .iter()
        .all(|a| matches!(a.node(), Node::Sym(v) if **v == var))
    {
        return Some((fname, var, args.len() - 1));
    }
    None
}

/// If `e` is `f(t)` where `f` is an unknown function and `t` is a symbol, return `(f, t)`.
fn as_dep_call(e: &Expr) -> Option<(String, String)> {
    let Node::Fn(Func::Named(n), args) = e.node() else {
        return None;
    };
    if is_builtin_named(n) || args.len() != 1 {
        return None;
    }
    if let Node::Sym(v) = args[0].node()
        && !v.starts_with('\'')
    {
        return Some((n.to_string(), v.to_string()));
    }
    None
}

/// If `e` is `D(y)(pt)` or `D(D(y))(pt)` or `y(pt)` or `diff(y(pt), pt, ...)`, return `(y, order, pt)`.
fn as_cond_eval(e: &Expr, dep_names: &[String]) -> Option<(String, usize, Expr)> {
    let Node::Fn(Func::Named(n), args) = e.node() else {
        return None;
    };
    if args.len() == 1 {
        if dep_names.iter().any(|d| d == &**n) {
            return Some((n.to_string(), 0, args[0].clone()));
        }
        // Unwrap D(D(...(y)...))
        let mut s: &str = n;
        let mut ord = 0usize;
        while let Some(inner) = s.strip_prefix("D(").and_then(|t| t.strip_suffix(')')) {
            ord += 1;
            s = inner;
        }
        if ord > 0 && dep_names.iter().any(|d| d == s) {
            return Some((s.to_string(), ord, args[0].clone()));
        }
    }
    // Also support `diff(y(pt), pt, ...)` or `diff(y(pt), pt, k)` if constructed directly or via Dy(a).
    if &**n == "diff"
        && args.len() >= 2
        && let Node::Fn(Func::Named(fn_name), inner) = args[0].node()
        && inner.len() == 1
        && dep_names.iter().any(|d| d == &**fn_name)
    {
        let pt = &inner[0];
        if args.len() == 3
            && &args[1] == pt
            && let Some(k) = args[2]
                .as_number()
                .and_then(|num| num.to_ibig())
                .and_then(|i| usize::try_from(&i).ok())
                .filter(|&k| k >= 1)
        {
            return Some((fn_name.to_string(), k, pt.clone()));
        }
        if args[1..].iter().all(|a| a == pt) {
            return Some((fn_name.to_string(), args.len() - 1, pt.clone()));
        }
    }
    None
}

fn collect_ode_sigs(e: &Expr, vars: &mut HashSet<String>, deps: &mut HashSet<String>) {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if let Some((fname, var, _)) = as_ode_diff(cur) {
            vars.insert(var);
            deps.insert(fname);
            continue;
        }
        if let Some((fname, var)) = as_dep_call(cur) {
            vars.insert(var);
            deps.insert(fname);
            continue;
        }
        stack.extend(cur.node().children());
    }
}

fn expr_is_additional_ode(e: &Expr, eq_vars: &HashSet<String>, eq_deps: &HashSet<String>) -> bool {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if let Some((fname, var, _)) = as_ode_diff(cur) {
            if eq_vars.is_empty() || eq_vars.contains(&var) || !eq_deps.contains(&fname) {
                return true;
            }
            continue;
        }
        stack.extend(cur.node().children());
    }
    false
}

/// Equation `a == b` -> `a - b`; bare expression -> `e`. Reject inequalities/booleans.
fn eq_to_zero(e: &Expr, ctx: &Context) -> R<Expr> {
    match e.node() {
        Node::Rel(RelOp::Eq, a, b) => try_sub(a, b, &ctx.limits),
        Node::Rel(..) | Node::Logic(..) | Node::Bool(_) => Err(invalid(
            "Differential equations must be symbolic equations or expressions.",
        )),
        _ => Ok(e.clone()),
    }
}

/// Extracted ODE metadata: independent variable `t`, map `dep_name -> max_order`.
struct OdeInfo {
    var: String,
    /// Alphabetically ordered dependent function names and their maximum derivative order.
    deps: BTreeMap<String, usize>,
}

fn scan_odes(eqns: &[Expr], sf_var: Option<&str>) -> R<OdeInfo> {
    let mut ind_vars: HashSet<String> = HashSet::new();
    let mut deps: BTreeMap<String, usize> = BTreeMap::new();
    for eq in eqns {
        let mut stack = vec![eq];
        while let Some(cur) = stack.pop() {
            if let Some((fname, var, ord)) = as_ode_diff(cur) {
                ind_vars.insert(var);
                let entry = deps.entry(fname).or_insert(0);
                if ord > *entry {
                    *entry = ord;
                }
                continue;
            }
            if let Some((fname, var)) = as_dep_call(cur) {
                ind_vars.insert(var);
                deps.entry(fname).or_insert(0);
                continue;
            }
            // Reject multi-argument unknown functions like u(x, y) (PDE).
            if let Node::Fn(Func::Named(n), args) = cur.node()
                && !is_builtin_named(n)
                && args.len() > 1
            {
                return Err(invalid("Partial differential equations are not supported."));
            }
            // Also detect mixed diff(u(x, y), x)
            if let Node::Fn(Func::Named(n), args) = cur.node()
                && &**n == "diff"
                && !args.is_empty()
                && let Node::Fn(Func::Named(fn_n), inner) = args[0].node()
                && !is_builtin_named(fn_n)
                && inner.len() > 1
            {
                return Err(invalid("Partial differential equations are not supported."));
            }
            stack.extend(cur.node().children());
        }
    }
    if ind_vars.len() > 1 {
        return Err(invalid("Partial differential equations are not supported."));
    }
    if deps.is_empty() {
        return Err(invalid("No differential equation found."));
    }
    let var = ind_vars
        .into_iter()
        .next()
        .or_else(|| sf_var.map(str::to_string))
        .ok_or_else(|| invalid("Cannot determine independent variable."))?;
    for &ord in deps.values() {
        if ord > MAX_ODE_ORDER {
            return Err(invalid(&format!(
                "ODE order {ord} exceeds the maximum supported order ({MAX_ODE_ORDER})."
            )));
        }
    }
    Ok(OdeInfo { var, deps })
}

/// Build `diff(f(t), t, ..., t)` (`order` times; `f(t)` if `order == 0`).
fn make_dep_deriv(fname: &str, var: &str, order: usize) -> Expr {
    let base = Expr::call(fname, vec![Expr::sym(var)]);
    if order == 0 {
        return base;
    }
    let mut args = Vec::with_capacity(order + 1);
    args.push(base);
    for _ in 0..order {
        args.push(Expr::sym(var));
    }
    Expr::call("diff", args)
}

/// Replace all occurrences of `diff(f(t), t, k)` and `f(t)` with placeholder symbols
/// `sym_for(fname, k)`.
fn replace_ode_terms(
    e: &Expr,
    var: &str,
    sym_for: &dyn Fn(&str, usize) -> Option<Expr>,
    ctx: &Context,
    depth: usize,
) -> R<Expr> {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    ctx.check_cancel()?;
    if let Some((fname, v, ord)) = as_ode_diff(e)
        && v == var
        && let Some(rep) = sym_for(&fname, ord)
    {
        return Ok(rep);
    }
    if let Some((fname, v)) = as_dep_call(e)
        && v == var
        && let Some(rep) = sym_for(&fname, 0)
    {
        return Ok(rep);
    }
    let next = depth + 1;
    match e.node() {
        Node::Num(_) | Node::Sym(_) | Node::Const(_) | Node::Bool(_) => Ok(e.clone()),
        Node::Add(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| replace_ode_terms(c, var, sym_for, ctx, next))
                .collect::<R<_>>()?;
            try_add_all(&kids, lim)
        }
        Node::Mul(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| replace_ode_terms(c, var, sym_for, ctx, next))
                .collect::<R<_>>()?;
            try_mul_all(&kids, lim)
        }
        Node::Pow(a, b) => {
            let a = replace_ode_terms(a, var, sym_for, ctx, next)?;
            let b = replace_ode_terms(b, var, sym_for, ctx, next)?;
            try_pow(&a, &b, lim)
        }
        Node::Fn(f, args) => {
            let kids: Vec<Expr> = args
                .iter()
                .map(|c| replace_ode_terms(c, var, sym_for, ctx, next))
                .collect::<R<_>>()?;
            crate::simplify::apply_fn(f, &kids, lim)
        }
        Node::Rel(op, a, b) => {
            let a = replace_ode_terms(a, var, sym_for, ctx, next)?;
            let b = replace_ode_terms(b, var, sym_for, ctx, next)?;
            Ok(Expr::rel(*op, &a, &b))
        }
        Node::Logic(op, v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| replace_ode_terms(c, var, sym_for, ctx, next))
                .collect::<R<_>>()?;
            Ok(Expr::logic(*op, kids))
        }
    }
}

// ---------------------------------------------------------------- utility helpers

fn collect_all_symbols(exprs: &[Expr]) -> HashSet<String> {
    let mut set = HashSet::new();
    for e in exprs {
        for s in symbols(e) {
            set.insert(s.to_string());
        }
    }
    set
}

fn fresh_sym(prefix: &str, avoid: &mut HashSet<String>) -> String {
    let mut k = 0usize;
    loop {
        let name = format!("{prefix}{k}");
        if !avoid.contains(&name) {
            avoid.insert(name.clone());
            return name;
        }
        k += 1;
    }
}

/// Fresh integration constants `C1`, `C2`, ... avoiding user symbols in `avoid`.
fn fresh_const(avoid: &mut HashSet<String>) -> String {
    let mut k = 1usize;
    loop {
        let name = format!("C{k}");
        if !avoid.contains(&name) {
            avoid.insert(name.clone());
            return name;
        }
        k += 1;
    }
}

fn has_unevaluated_int(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if let Node::Fn(Func::Named(n), _) = cur.node()
            && &**n == "int"
        {
            return true;
        }
        stack.extend(cur.node().children());
    }
    false
}

fn has_any_sym(e: &Expr, names: &[String]) -> bool {
    names.iter().any(|n| has_sym(e, n))
}

fn arith_expand(e: &Expr, ctx: &Context) -> R<Expr> {
    let opts = ExpandOpts {
        arithmetic_only: true,
        ignore_analytic: false,
    };
    expand_expr(e, opts, ctx)
}

fn clean(e: &Expr, opts: &DsolveOpts, ctx: &Context) -> R<Expr> {
    if e.as_number().is_some() || matches!(e.node(), Node::Sym(_) | Node::Const(_)) {
        return Ok(e.clone());
    }
    let s = simplify_fraction(e, false, ctx).unwrap_or_else(|_| e.clone());
    match simplify_expr(&s, &opts.simplify_opts(), ctx) {
        Ok(r) => Ok(r),
        Err(SymError::Cancelled) => Err(SymError::Cancelled),
        Err(_) => Ok(s),
    }
}

fn is_zero_expr(e: &Expr, opts: &DsolveOpts, ctx: &Context) -> R<bool> {
    if e.is_zero() {
        return Ok(true);
    }
    let a = arith_expand(e, ctx)?;
    if a.is_zero() {
        return Ok(true);
    }
    let s = clean(&a, opts, ctx)?;
    Ok(s.is_zero())
}

fn integrate_exact(f: &Expr, var: &str, opts: &DsolveOpts, ctx: &Context) -> R<Option<Expr>> {
    let r = integrate::indefinite(f, var, opts.ignore_analytic, ctx)?;
    if has_unevaluated_int(&r) {
        return Ok(None);
    }
    Ok(Some(clean(&r, opts, ctx)?))
}

/// Split `e` into `(real_part, imag_part)` with `e == re + i*im`, when `i` only appears linearly
/// in additive/multiplicative coefficients (not inside transcendental functions or powers).
fn split_re_im(e: &Expr, ctx: &Context) -> R<(Expr, Expr)> {
    let lim = &ctx.limits;
    let ex = arith_expand(e, ctx)?;
    let terms: Vec<Expr> = match ex.node() {
        Node::Add(v) => v.clone(),
        _ => vec![ex],
    };
    let mut re_terms = Vec::new();
    let mut im_terms = Vec::new();
    for t in terms {
        match t.node() {
            Node::Num(n) => {
                if !n.re.is_zero() {
                    re_terms.push(Expr::num(Number::real(n.re.clone())));
                }
                if !n.im.is_zero() {
                    im_terms.push(Expr::num(Number::real(n.im.clone())));
                }
            }
            _ => {
                let (c, rest) = split_coeff(&t);
                if c.is_real() {
                    re_terms.push(t);
                } else {
                    if !c.re.is_zero() {
                        re_terms.push(try_mul(&Expr::num(Number::real(c.re)), &rest, lim)?);
                    }
                    if !c.im.is_zero() {
                        im_terms.push(try_mul(&Expr::num(Number::real(c.im)), &rest, lim)?);
                    }
                }
            }
        }
    }
    let re = if re_terms.is_empty() {
        Expr::int(0)
    } else {
        try_add_all(&re_terms, lim)?
    };
    let im = if im_terms.is_empty() {
        Expr::int(0)
    } else {
        try_add_all(&im_terms, lim)?
    };
    Ok((re, im))
}

fn has_imag_unit(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if let Node::Num(n) = cur.node()
            && !n.is_real()
        {
            return true;
        }
        stack.extend(cur.node().children());
    }
    false
}

/// Leading real sign of an expression (true if negative).
fn starts_negative(e: &Expr) -> bool {
    match e.node() {
        Node::Num(n) => n.is_negative(),
        Node::Mul(_) => split_coeff(e).0.is_negative(),
        _ => false,
    }
}

/// Convert `exp(a + b*i)` -> `exp(a)*(cos(b) + i*sin(b))` recursively so real-valued ODE
/// solutions from complex exponentials collapse into pure real `exp*cos` / `exp*sin` form.
fn complex_exp_to_trig(e: &Expr, ctx: &Context, depth: usize) -> R<Expr> {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    ctx.check_cancel()?;
    let next = depth + 1;
    match e.node() {
        Node::Num(_) | Node::Sym(_) | Node::Const(_) | Node::Bool(_) => Ok(e.clone()),
        Node::Add(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| complex_exp_to_trig(c, ctx, next))
                .collect::<R<_>>()?;
            try_add_all(&kids, lim)
        }
        Node::Mul(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| complex_exp_to_trig(c, ctx, next))
                .collect::<R<_>>()?;
            try_mul_all(&kids, lim)
        }
        Node::Pow(a, b) => {
            let a = complex_exp_to_trig(a, ctx, next)?;
            let b = complex_exp_to_trig(b, ctx, next)?;
            try_pow(&a, &b, lim)
        }
        Node::Fn(Func::Exp, args) if args.len() == 1 => {
            let arg = complex_exp_to_trig(&args[0], ctx, next)?;
            let (re, im) = split_re_im(&arg, ctx)?;
            if im.is_zero() {
                return elem::exp(&arg, lim);
            }
            let (im_pos, neg_sin) = if starts_negative(&im) {
                (neg(&im), true)
            } else {
                (im, false)
            };
            let c = elem::trig(Func::Cos, &im_pos, lim)?;
            let s = elem::trig(Func::Sin, &im_pos, lim)?;
            let isin = try_mul(&Expr::i(), &s, lim)?;
            let trig = if neg_sin {
                try_sub(&c, &isin, lim)?
            } else {
                try_add(&c, &isin, lim)?
            };
            if re.is_zero() {
                Ok(trig)
            } else {
                try_mul(&elem::exp(&re, lim)?, &trig, lim)
            }
        }
        Node::Fn(f, args) => {
            let kids: Vec<Expr> = args
                .iter()
                .map(|c| complex_exp_to_trig(c, ctx, next))
                .collect::<R<_>>()?;
            crate::simplify::apply_fn(f, &kids, lim)
        }
        Node::Rel(op, a, b) => Ok(Expr::rel(
            *op,
            &complex_exp_to_trig(a, ctx, next)?,
            &complex_exp_to_trig(b, ctx, next)?,
        )),
        Node::Logic(op, v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| complex_exp_to_trig(c, ctx, next))
                .collect::<R<_>>()?;
            Ok(Expr::logic(*op, kids))
        }
    }
}

/// Check that substituting `sol` for `y(t)` satisfies `eq(Y_0, ..., Y_n) == 0`.
fn verify_single_ode(
    eq_y: &Expr,
    y_syms: &[String],
    var: &str,
    sol: &Expr,
    opts: &DsolveOpts,
    ctx: &Context,
) -> R<bool> {
    let mut pairs = Vec::with_capacity(y_syms.len());
    let mut d = sol.clone();
    for (k, ys) in y_syms.iter().enumerate() {
        if k > 0 {
            d = derivative(&d, var, ctx)?;
        }
        pairs.push((Expr::sym(ys), d.clone()));
    }
    let res = subs_map(eq_y, &pairs)?;
    if is_zero_expr(&res, opts, ctx)? {
        return Ok(true);
    }
    // Check with IgnoreAnalyticConstraints if needed (e.g. sqrt(x^2) = x, log(exp(x)) = x)
    let mut lax = opts.clone();
    lax.ignore_analytic = true;
    is_zero_expr(&res, &lax, ctx)
}

/// Absorb arbitrary constant wrappers like `exp(C1 + a)` -> `C1*exp(a)`, `k*C1` -> `C1`,
/// `-C1` -> `C1`, `C1 + k` -> `C1` when `C1` appears once and the reparameterized expression
/// still satisfies the ODE.
fn absorb_single_const(
    sol: &Expr,
    cname: &str,
    eq_y: &Expr,
    y_syms: &[String],
    var: &str,
    opts: &DsolveOpts,
    ctx: &Context,
) -> R<Expr> {
    let c = Expr::sym(cname);
    let mut cur = clean(sol, opts, ctx)?;
    for _ in 0..4 {
        let mut next = cur.clone();
        // Expand exp(a + C1) -> exp(a)*exp(C1)
        next = split_exp_const(&next, cname, ctx)?;
        // Replace exp(C1), exp(-C1), exp(k*C1) -> C1 if still a valid solution
        if let Some(cand) = try_absorb_once(&next, &c, cname, ctx)?
            && cand != cur
        {
            let cand = clean(&cand, opts, ctx)?;
            if verify_single_ode(eq_y, y_syms, var, &cand, opts, ctx)? {
                cur = cand;
                continue;
            }
        }
        break;
    }
    Ok(cur)
}

fn split_exp_const(e: &Expr, cname: &str, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    match e.node() {
        Node::Fn(Func::Exp, args) if args.len() == 1 && has_sym(&args[0], cname) => {
            let ex = arith_expand(&args[0], ctx)?;
            if let Node::Add(terms) = ex.node() {
                let mut with_c = Vec::new();
                let mut without_c = Vec::new();
                for t in terms {
                    if has_sym(t, cname) {
                        with_c.push(t.clone());
                    } else {
                        without_c.push(t.clone());
                    }
                }
                if !with_c.is_empty() && !without_c.is_empty() {
                    let e1 = elem::exp(&try_add_all(&with_c, lim)?, lim)?;
                    let e2 = elem::exp(&try_add_all(&without_c, lim)?, lim)?;
                    return try_mul(&e1, &e2, lim);
                }
            }
            Ok(e.clone())
        }
        Node::Add(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|x| split_exp_const(x, cname, ctx))
                .collect::<R<_>>()?;
            try_add_all(&kids, lim)
        }
        Node::Mul(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|x| split_exp_const(x, cname, ctx))
                .collect::<R<_>>()?;
            try_mul_all(&kids, lim)
        }
        Node::Pow(a, b) => try_pow(
            &split_exp_const(a, cname, ctx)?,
            &split_exp_const(b, cname, ctx)?,
            lim,
        ),
        _ => Ok(e.clone()),
    }
}

fn count_sym(e: &Expr, name: &str) -> usize {
    let mut n = 0;
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        match cur.node() {
            Node::Sym(s) if &**s == name => n += 1,
            other => stack.extend(other.children()),
        }
    }
    n
}

fn try_absorb_once(e: &Expr, c: &Expr, cname: &str, ctx: &Context) -> R<Option<Expr>> {
    if count_sym(e, cname) != 1 {
        return Ok(None);
    }
    let lim = &ctx.limits;
    // Find a pure-constant subexpression containing C1 (no other symbols except numbers/constants)
    // such as exp(C1), exp(-C1), -C1, 2*C1, C1/2, C1 + 1.
    fn rewrite(e: &Expr, c: &Expr, cname: &str, lim: &crate::Limits) -> R<(Expr, bool)> {
        if !has_sym(e, cname) {
            return Ok((e.clone(), false));
        }
        if e == c {
            return Ok((e.clone(), false));
        }
        // Pure function of C1 (only symbol in `e` is `cname`)
        let syms = symbols(e);
        if syms.len() == 1 && &*syms[0] == cname {
            match e.node() {
                Node::Fn(Func::Exp, _) => return Ok((c.clone(), true)),
                Node::Mul(fs) => {
                    // e.g. -C1, 2*C1, C1/3, exp(1)*C1
                    if fs.iter().all(|f| f == c || symbols(f).is_empty()) {
                        return Ok((c.clone(), true));
                    }
                }
                Node::Add(ts) if ts.iter().all(|t| t == c || symbols(t).is_empty()) => {
                    // e.g. C1 + 1
                    return Ok((c.clone(), true));
                }
                _ => {}
            }
        }
        match e.node() {
            Node::Add(v) => {
                let mut changed = false;
                let mut out = Vec::with_capacity(v.len());
                for x in v {
                    let (nx, ch) = rewrite(x, c, cname, lim)?;
                    changed |= ch;
                    out.push(nx);
                }
                Ok((try_add_all(&out, lim)?, changed))
            }
            Node::Mul(v) => {
                // First try rewriting children; also catch `-C1 * f(t)` -> `C1 * f(t)` or `2*C1*f(t)` -> `C1*f(t)`
                let mut changed = false;
                let mut out = Vec::with_capacity(v.len());
                for x in v {
                    let (nx, ch) = rewrite(x, c, cname, lim)?;
                    changed |= ch;
                    out.push(nx);
                }
                if !changed {
                    let has_bare_c = out.iter().any(|x| x == c);
                    if has_bare_c {
                        let (coeff, rest) = split_coeff(&try_mul_all(&out, lim)?);
                        if coeff != Number::one() && !coeff.is_zero() && coeff.is_real() {
                            return Ok((rest, true));
                        }
                    }
                }
                Ok((try_mul_all(&out, lim)?, changed))
            }
            Node::Pow(a, b) => {
                let (na, ca) = rewrite(a, c, cname, lim)?;
                let (nb, cb) = rewrite(b, c, cname, lim)?;
                Ok((try_pow(&na, &nb, lim)?, ca || cb))
            }
            Node::Fn(f, args) => {
                let mut changed = false;
                let mut out = Vec::with_capacity(args.len());
                for x in args {
                    let (nx, ch) = rewrite(x, c, cname, lim)?;
                    changed |= ch;
                    out.push(nx);
                }
                Ok((crate::simplify::apply_fn(f, &out, lim)?, changed))
            }
            _ => Ok((e.clone(), false)),
        }
    }
    let (res, changed) = rewrite(e, c, cname, lim)?;
    Ok(if changed { Some(res) } else { None })
}

// ---------------------------------------------------------------- single ODE solvers

/// Result of solving a single ODE (before applying conditions).
enum SingleSol {
    /// Explicit solution(s) `y(t) = expr` (plus optional singular/equilibrium solutions tested
    /// against conditions).
    Explicit {
        branches: Vec<Expr>,
        equilibria: Vec<Expr>,
    },
    /// Implicit solution equation(s) `lhs == rhs` (returned when `'Implicit', true`).
    Implicit(Vec<Expr>),
}

/// Extract linear ODE `sum_{k=0}^n a_k(t) * Y_k = rhs(t)`.
/// Returns `Some((coeffs[0..=n], rhs))` if `eq` is linear in `y_syms`.
fn extract_linear_ode(eq: &Expr, y_syms: &[String], ctx: &Context) -> R<Option<(Vec<Expr>, Expr)>> {
    let lim = &ctx.limits;
    let ex = arith_expand(eq, ctx)?;
    let n = y_syms.len() - 1;
    let mut coeffs = Vec::with_capacity(n + 1);
    for ys in y_syms {
        ctx.check_cancel()?;
        let d = derivative(&ex, ys, ctx)?;
        if has_any_sym(&d, y_syms) {
            return Ok(None);
        }
        coeffs.push(d);
    }
    let zeros: Vec<(Expr, Expr)> = y_syms
        .iter()
        .map(|s| (Expr::sym(s), Expr::int(0)))
        .collect();
    let c0 = subs_map(&ex, &zeros)?;
    // Verify linearity: eq - (sum a_k * Y_k + c0) must be zero.
    let mut recon = c0.clone();
    for (k, ys) in y_syms.iter().enumerate() {
        if !coeffs[k].is_zero() {
            let term = try_mul(&coeffs[k], &Expr::sym(ys), lim)?;
            recon = try_add(&recon, &term, lim)?;
        }
    }
    let diff = arith_expand(&try_sub(&ex, &recon, lim)?, ctx)?;
    if !diff.is_zero() && has_any_sym(&diff, y_syms) {
        return Ok(None);
    }
    if coeffs[n].is_zero() {
        return Ok(None);
    }
    Ok(Some((coeffs, neg(&c0))))
}

/// Call `solve_expr` without letting "Unable to find explicit solution." abort other ODE methods.
fn try_solve_expr(eq: &Expr, var: &str, opts: &DsolveOpts, ctx: &Context) -> R<Vec<Expr>> {
    let sopts = opts.solve_opts();
    match solve_expr(eq, var, &sopts, ctx) {
        Ok((sols, _, _)) if !sols.is_empty() => return Ok(sols),
        Err(SymError::Cancelled) => return Err(SymError::Cancelled),
        _ => {}
    }
    // Retry after combining logs (e.g. log(y) - log(y - 1) -> log(y/(y - 1))).
    if let Ok(comb) = combine_expr(eq, "log", true, ctx)
        && comb != *eq
    {
        match solve_expr(&comb, var, &sopts, ctx) {
            Ok((sols, _, _)) => return Ok(sols),
            Err(SymError::Cancelled) => return Err(SymError::Cancelled),
            _ => {}
        }
    }
    Ok(Vec::new())
}

/// Solve a single ODE `eq_raw` in dependent function `dep(var)` of order `order`.
fn solve_single_ode(
    eq_raw: &Expr,
    dep: &str,
    var: &str,
    order: usize,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &mut Context,
) -> R<Option<SingleSol>> {
    let lim = &ctx.limits;
    let mut y_syms = Vec::with_capacity(order + 1);
    for k in 0..=order {
        y_syms.push(fresh_sym(&format!("Zode_y{k}_"), avoid));
    }
    let eq0 = eq_to_zero(eq_raw, ctx)?;
    let eq_y = replace_ode_terms(
        &eq0,
        var,
        &|f, k| {
            if f == dep && k <= order {
                Some(Expr::sym(&y_syms[k]))
            } else {
                None
            }
        },
        ctx,
        0,
    )?;

    // Order 0: algebraic equation in y(t)
    if order == 0 {
        let sols = try_solve_expr(&eq_y, &y_syms[0], opts, ctx)?;
        if sols.is_empty() {
            return Ok(None);
        }
        return Ok(Some(SingleSol::Explicit {
            branches: sols,
            equilibria: Vec::new(),
        }));
    }

    // Check pure integration: y^(n) = f(t) (no y, y', ..., y^(n-1))
    if !has_any_sym(&eq_y, &y_syms[..order]) {
        let yn_sols = try_solve_expr(&eq_y, &y_syms[order], opts, ctx)?;
        if !yn_sols.is_empty() {
            let mut branches = Vec::new();
            let mut ok_all = true;
            let saved_avoid = avoid.clone();
            let mut merged_avoid = saved_avoid.clone();
            for rhs in yn_sols {
                let mut cur = rhs;
                let mut local_avoid = saved_avoid.clone();
                let mut branch_ok = true;
                for _ in 0..order {
                    let Some(integ) = integrate_exact(&cur, var, opts, ctx)? else {
                        branch_ok = false;
                        break;
                    };
                    let ck = fresh_const(&mut local_avoid);
                    cur = try_add(&integ, &Expr::sym(&ck), lim)?;
                }
                if branch_ok {
                    merged_avoid.extend(local_avoid);
                    branches.push(clean(&cur, opts, ctx)?);
                } else {
                    ok_all = false;
                }
            }
            if ok_all && !branches.is_empty() {
                *avoid = merged_avoid;
                if opts.implicit {
                    let ycall = make_dep_deriv(dep, var, 0);
                    let imps = branches
                        .into_iter()
                        .map(|b| Expr::rel(RelOp::Eq, &ycall, &b))
                        .collect();
                    return Ok(Some(SingleSol::Implicit(imps)));
                }
                return Ok(Some(SingleSol::Explicit {
                    branches,
                    equilibria: Vec::new(),
                }));
            }
        }
    }

    // Check linear ODE of any order
    if let Some((coeffs, rhs)) = extract_linear_ode(&eq_y, &y_syms, ctx)? {
        // 1) Constant-coefficient linear ODE of any order (also handles 1st-order const coeff cleanly)
        if !opts.implicit
            && coeffs.iter().all(|c| !has_sym(c, var))
            && let Some(sol) = solve_const_coeff_linear(&coeffs, &rhs, var, opts, avoid, ctx)?
        {
            return Ok(Some(SingleSol::Explicit {
                branches: vec![sol],
                equilibria: Vec::new(),
            }));
        }

        // 2) First-order linear ODE: a1(t)*y' + a0(t)*y = rhs(t)
        if order == 1
            && let Some(sol) =
                solve_first_order_linear(&coeffs[1], &coeffs[0], &rhs, dep, var, opts, avoid, ctx)?
        {
            return Ok(Some(sol));
        }

        // 3) Cauchy-Euler ODE of any order >= 2
        if order >= 2
            && !opts.implicit
            && let Some(sol) = solve_cauchy_euler(&coeffs, &rhs, var, opts, avoid, ctx)?
        {
            return Ok(Some(SingleSol::Explicit {
                branches: vec![sol],
                equilibria: Vec::new(),
            }));
        }
    }

    // First-order nonlinear / general methods
    if order == 1
        && let Some(sol) = solve_first_order_general(&eq_y, &y_syms, dep, var, opts, avoid, ctx)?
    {
        return Ok(Some(sol));
    }

    // Second-order reducible methods (missing y or missing t)
    if order == 2
        && !opts.implicit
        && let Some(sol) = solve_second_order_reducible(&eq_y, &y_syms, dep, var, opts, avoid, ctx)?
    {
        return Ok(Some(sol));
    }

    Ok(None)
}

// ---------------------------------------------------------------- constant-coefficient linear ODE

/// Square-free decomposition of polynomial `p(r)` into `[(factor_m, multiplicity_m)]`.
/// Uses Yun-style repeated `gcd(p, p')`.
fn square_free_factors(p: &Expr, r: &str, ctx: &Context) -> R<Vec<(Expr, usize)>> {
    let lim = &ctx.limits;
    let mut out = Vec::new();
    let mut cur = arith_expand(p, ctx)?;
    let mut mult = 1usize;
    while has_sym(&cur, r) {
        ctx.check_cancel()?;
        let dp = derivative(&cur, r, ctx)?;
        let g = gcd_expr(&cur, &dp, ctx)?;
        let q = simplify_fraction(&try_div(&cur, &g, lim)?, false, ctx)?;
        // q = product of all distinct irreducible factors of cur (each to power 1).
        // Factors of exact multiplicity `mult` are those in `q` that do not divide `g`.
        let g2 = gcd_expr(&q, &g, ctx)?;
        let exact = simplify_fraction(&try_div(&q, &g2, lim)?, false, ctx)?;
        if has_sym(&exact, r) {
            out.push((exact, mult));
        }
        cur = g;
        mult += 1;
        if mult > MAX_ODE_ORDER + 2 {
            break;
        }
    }
    Ok(out)
}

/// Roots with multiplicities of polynomial `p(r) = 0`.
fn char_poly_roots(
    coeffs: &[Expr],
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &Context,
) -> R<Option<Vec<(Expr, usize)>>> {
    let lim = &ctx.limits;
    let n = coeffs.len() - 1;
    let r_name = fresh_sym("Zode_r_", avoid);
    let r_sym = Expr::sym(&r_name);
    let mut poly = Expr::int(0);
    for (k, c) in coeffs.iter().enumerate() {
        if c.is_zero() {
            continue;
        }
        let rk = if k == 0 {
            Expr::int(1)
        } else {
            try_pow(&r_sym, &Expr::int(k as i64), lim)?
        };
        poly = try_add(&poly, &try_mul(c, &rk, lim)?, lim)?;
    }
    let sqf = square_free_factors(&poly, &r_name, ctx)?;
    let mut roots: Vec<(Expr, usize)> = Vec::new();
    let mut total = 0usize;
    let sopts = opts.solve_opts();
    for (fac, mult) in sqf {
        let (rs, _, _) = solve_expr(&fac, &r_name, &sopts, ctx)?;
        for rt in rs {
            let rt = clean(&rt, opts, ctx)?;
            total += mult;
            roots.push((rt, mult));
        }
    }
    if total != n {
        return Ok(None);
    }
    Ok(Some(roots))
}

/// Group roots into real roots `(lambda, mult)` and complex conjugate pairs `(alpha, beta, mult)`.
enum RootGroup {
    Real(Expr, usize),
    ComplexPair(Expr, Expr, usize),
}

/// Rewrite `(-u^2)^(1/2)` -> `u*1i` (and `-(-u^2)^(1/2)` -> `-u*1i`) when pairing characteristic
/// roots `±r`, which is valid for all complex `u` since both signs are taken.
fn unwrap_neg_square_root(e: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let half = Number::rational(1, 2).expect("1/2");
    let (coeff, rest) = split_coeff(e);
    if let Node::Pow(base, exp) = rest.node()
        && exp.as_number() == Some(&half)
    {
        let (bc, brest) = split_coeff(base);
        if bc.is_real() && bc.is_negative() {
            let pos_c = bc.neg();
            if let Node::Pow(u, two) = brest.node()
                && two.as_number() == Some(&Number::int(2))
            {
                let sqrt_c = try_pow(&Expr::num(pos_c), &Expr::num(half), lim)?;
                return try_mul_all(&[Expr::num(coeff), sqrt_c, u.clone(), Expr::i()], lim);
            }
        }
    }
    Ok(e.clone())
}

fn group_roots(roots: Vec<(Expr, usize)>, opts: &DsolveOpts, ctx: &Context) -> R<Vec<RootGroup>> {
    let lim = &ctx.limits;
    // Candidate unwrapped form for pairing +-sqrt(-u^2) -> +-u*1i; unpaired roots keep their original form.
    let unwrapped: Vec<Expr> = roots
        .iter()
        .map(|(r, _)| unwrap_neg_square_root(r, ctx))
        .collect::<R<_>>()?;
    let mut used = vec![false; roots.len()];
    let mut groups = Vec::new();
    for i in 0..roots.len() {
        if used[i] {
            continue;
        }
        let mult = roots[i].1;
        let (re, im) = split_re_im(&unwrapped[i], ctx)?;
        if !im.is_zero() {
            // Look for conjugate `re - i*im` with same multiplicity
            let conj = try_sub(&re, &try_mul(&Expr::i(), &im, lim)?, lim)?;
            let mut partner = None;
            for j in (i + 1)..roots.len() {
                if !used[j] && roots[j].1 == mult {
                    let diff = try_sub(&unwrapped[j], &conj, lim)?;
                    if is_zero_expr(&diff, opts, ctx)? {
                        partner = Some(j);
                        break;
                    }
                }
            }
            if let Some(j) = partner {
                used[i] = true;
                used[j] = true;
                let beta = if starts_negative(&im) { neg(&im) } else { im };
                groups.push(RootGroup::ComplexPair(
                    clean(&re, opts, ctx)?,
                    clean(&beta, opts, ctx)?,
                    mult,
                ));
                continue;
            }
        }
        used[i] = true;
        groups.push(RootGroup::Real(roots[i].0.clone(), mult));
    }
    Ok(groups)
}

/// Build the fundamental basis `{phi_1(t), ..., phi_n(t)}` from root groups.
fn build_const_coeff_basis(groups: &[RootGroup], var: &str, ctx: &Context) -> R<Vec<Expr>> {
    let lim = &ctx.limits;
    let t = Expr::sym(var);
    let mut basis = Vec::new();
    for g in groups {
        match g {
            RootGroup::Real(lam, mult) => {
                let exp_part = if lam.is_zero() {
                    Expr::int(1)
                } else {
                    elem::exp(&try_mul(lam, &t, lim)?, lim)?
                };
                for j in 0..*mult {
                    let tj = if j == 0 {
                        Expr::int(1)
                    } else {
                        try_pow(&t, &Expr::int(j as i64), lim)?
                    };
                    basis.push(try_mul(&tj, &exp_part, lim)?);
                }
            }
            RootGroup::ComplexPair(alpha, beta, mult) => {
                let exp_part = if alpha.is_zero() {
                    Expr::int(1)
                } else {
                    elem::exp(&try_mul(alpha, &t, lim)?, lim)?
                };
                let bt = try_mul(beta, &t, lim)?;
                let c_bt = elem::trig(Func::Cos, &bt, lim)?;
                let s_bt = elem::trig(Func::Sin, &bt, lim)?;
                for j in 0..*mult {
                    let tj = if j == 0 {
                        Expr::int(1)
                    } else {
                        try_pow(&t, &Expr::int(j as i64), lim)?
                    };
                    let pref = try_mul(&tj, &exp_part, lim)?;
                    basis.push(try_mul(&pref, &c_bt, lim)?);
                    basis.push(try_mul(&pref, &s_bt, lim)?);
                }
            }
        }
    }
    Ok(basis)
}

/// Solve constant-coefficient linear ODE `sum a_k y^(k) = rhs(t)`.
fn solve_const_coeff_linear(
    coeffs: &[Expr],
    rhs: &Expr,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &mut Context,
) -> R<Option<Expr>> {
    let lim = ctx.limits.clone();
    let lim = &lim;
    let Some(roots) = char_poly_roots(coeffs, opts, avoid, ctx)? else {
        return Ok(None);
    };
    let groups = group_roots(roots, opts, ctx)?;
    let basis = build_const_coeff_basis(&groups, var, ctx)?;
    let n = coeffs.len() - 1;
    if basis.len() != n {
        return Ok(None);
    }

    // Homogeneous general solution: sum C_k * phi_k(t)
    let mut yh = Expr::int(0);
    for phi in &basis {
        let ck = fresh_const(avoid);
        yh = try_add(&yh, &try_mul(&Expr::sym(&ck), phi, lim)?, lim)?;
    }

    if is_zero_expr(rhs, opts, ctx)? {
        return Ok(Some(clean(&yh, opts, ctx)?));
    }

    // Particular solution: try undetermined coefficients first, then variation of parameters.
    let yp = match undetermined_coeffs(coeffs, rhs, var, opts, avoid, ctx)? {
        Some(p) => p,
        None => {
            let rhs_monic = try_div(rhs, &coeffs[n], lim)?;
            match variation_of_parameters(&basis, &rhs_monic, var, opts, ctx)? {
                Some(p) => p,
                None => return Ok(None),
            }
        }
    };
    Ok(Some(clean(&try_add(&yh, &yp, lim)?, opts, ctx)?))
}

/// Evaluate characteristic polynomial and its derivatives at `z` to find resonance multiplicity `s`.
fn resonance_mult(coeffs: &[Expr], z: &Expr, opts: &DsolveOpts, ctx: &Context) -> R<usize> {
    let lim = &ctx.limits;
    let r = Expr::sym("Zode_res_r_");
    let mut p = Expr::int(0);
    for (k, c) in coeffs.iter().enumerate() {
        let rk = if k == 0 {
            Expr::int(1)
        } else {
            try_pow(&r, &Expr::int(k as i64), lim)?
        };
        p = try_add(&p, &try_mul(c, &rk, lim)?, lim)?;
    }
    let mut s = 0usize;
    let mut cur = p;
    while s < coeffs.len() {
        let val = subs_map(&cur, &[(r.clone(), z.clone())])?;
        if !is_zero_expr(&val, opts, ctx)? {
            break;
        }
        cur = derivative(&cur, "Zode_res_r_", ctx)?;
        s += 1;
    }
    Ok(s)
}

/// Classified UC term: `poly(t) * exp(alpha*t) * trig(beta*t)`.
struct UcTerm {
    degree: usize,
    alpha: Expr,
    beta: Expr, // 0 if no trig factor
}

/// Rewrite sinh/cosh of linear args in `var` to exponentials for undetermined coefficients.
fn rewrite_hyp_to_exp(e: &Expr, var: &str, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    match e.node() {
        Node::Fn(Func::Sinh, args) if args.len() == 1 && has_sym(&args[0], var) => {
            let u = rewrite_hyp_to_exp(&args[0], var, ctx)?;
            let ep = elem::exp(&u, lim)?;
            let em = elem::exp(&neg(&u), lim)?;
            try_div(&try_sub(&ep, &em, lim)?, &Expr::int(2), lim)
        }
        Node::Fn(Func::Cosh, args) if args.len() == 1 && has_sym(&args[0], var) => {
            let u = rewrite_hyp_to_exp(&args[0], var, ctx)?;
            let ep = elem::exp(&u, lim)?;
            let em = elem::exp(&neg(&u), lim)?;
            try_div(&try_add(&ep, &em, lim)?, &Expr::int(2), lim)
        }
        Node::Add(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| rewrite_hyp_to_exp(c, var, ctx))
                .collect::<R<_>>()?;
            try_add_all(&kids, lim)
        }
        Node::Mul(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| rewrite_hyp_to_exp(c, var, ctx))
                .collect::<R<_>>()?;
            try_mul_all(&kids, lim)
        }
        Node::Pow(a, b) => try_pow(
            &rewrite_hyp_to_exp(a, var, ctx)?,
            &rewrite_hyp_to_exp(b, var, ctx)?,
            lim,
        ),
        _ => Ok(e.clone()),
    }
}

/// Check if `e` is `a * var` with `a` free of `var` and return `a`.
fn linear_coeff_in(e: &Expr, var: &str, ctx: &Context) -> R<Option<(Expr, Expr)>> {
    let d = derivative(e, var, ctx)?;
    if has_sym(&d, var) {
        return Ok(None);
    }
    let c0 = subs_map(e, &[(Expr::sym(var), Expr::int(0))])?;
    Ok(Some((d, c0)))
}

/// Classify a single multiplicative term for undetermined coefficients.
fn classify_uc_term(term: &Expr, var: &str, ctx: &Context) -> R<Option<UcTerm>> {
    let lim = &ctx.limits;
    let factors: Vec<Expr> = match term.node() {
        Node::Mul(v) => v.clone(),
        _ => vec![term.clone()],
    };
    let mut deg = 0usize;
    let mut alpha = Expr::int(0);
    let mut beta: Option<Expr> = None;

    for f in factors {
        if !has_sym(&f, var) {
            continue;
        }
        match f.node() {
            Node::Sym(s) if &**s == var => deg += 1,
            Node::Pow(b, ex) => {
                if matches!(b.node(), Node::Sym(s) if &**s == var)
                    && let Some(k) = ex
                        .as_number()
                        .and_then(|n| n.to_ibig())
                        .and_then(|i| usize::try_from(&i).ok())
                {
                    deg += k;
                } else {
                    return Ok(None);
                }
            }
            Node::Fn(Func::Exp, args) if args.len() == 1 => {
                let Some((a, _)) = linear_coeff_in(&args[0], var, ctx)? else {
                    return Ok(None);
                };
                alpha = try_add(&alpha, &a, lim)?;
            }
            Node::Fn(Func::Sin | Func::Cos, args) if args.len() == 1 => {
                if beta.is_some() {
                    // Product of two trig factors: let variation of parameters or trig-expand handle
                    return Ok(None);
                }
                let Some((b, b0)) = linear_coeff_in(&args[0], var, ctx)? else {
                    return Ok(None);
                };
                if !b0.is_zero() {
                    return Ok(None);
                }
                let b = if starts_negative(&b) { neg(&b) } else { b };
                beta = Some(b);
            }
            _ => return Ok(None),
        }
    }
    if deg > 12 {
        return Ok(None);
    }
    Ok(Some(UcTerm {
        degree: deg,
        alpha,
        beta: beta.unwrap_or_else(|| Expr::int(0)),
    }))
}

/// Apply differential operator `L[y] = sum coeffs[k] * y^(k)` to `y(var)`.
fn apply_linear_op(coeffs: &[Expr], y: &Expr, var: &str, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let mut acc = Expr::int(0);
    let mut dy = y.clone();
    for (k, c) in coeffs.iter().enumerate() {
        if k > 0 {
            dy = derivative(&dy, var, ctx)?;
        }
        if !c.is_zero() {
            acc = try_add(&acc, &try_mul(c, &dy, lim)?, lim)?;
        }
    }
    Ok(acc)
}

/// Undetermined coefficients for constant-coefficient linear ODE `L[y] = rhs(t)`.
fn undetermined_coeffs(
    coeffs: &[Expr],
    rhs: &Expr,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &mut Context,
) -> R<Option<Expr>> {
    let lim = ctx.limits.clone();
    let lim = &lim;
    let rhs_h = rewrite_hyp_to_exp(rhs, var, ctx)?;
    let rhs_ex = arith_expand(&rhs_h, ctx)?;
    let terms: Vec<Expr> = match rhs_ex.node() {
        Node::Add(v) => v.clone(),
        _ => vec![rhs_ex],
    };

    // Group terms by (alpha, beta) and find max polynomial degree per group.
    let mut groups: Vec<(Expr, Expr, usize, Vec<Expr>)> = Vec::new();
    for term in terms {
        ctx.check_cancel()?;
        let Some(uc) = classify_uc_term(&term, var, ctx)? else {
            return Ok(None);
        };
        let mut found = false;
        for (ga, gb, gdeg, gterms) in &mut groups {
            if is_zero_expr(&try_sub(ga, &uc.alpha, lim)?, opts, ctx)?
                && is_zero_expr(&try_sub(gb, &uc.beta, lim)?, opts, ctx)?
            {
                if uc.degree > *gdeg {
                    *gdeg = uc.degree;
                }
                gterms.push(term.clone());
                found = true;
                break;
            }
        }
        if !found {
            groups.push((uc.alpha, uc.beta, uc.degree, vec![term]));
        }
    }

    let t = Expr::sym(var);
    let mut yp_total = Expr::int(0);

    // If a trig forcing has different resonance at alpha + i*beta vs alpha - i*beta (complex-coeff
    // ODEs such as y' + 1i*y = cos(t)), rewrite cos/sin to complex exponentials and solve the two
    // exponential groups separately.
    let mut work: Vec<(Expr, Expr, usize, Vec<Expr>)> = Vec::with_capacity(groups.len());
    for (alpha, beta, deg, gterms) in groups {
        if !beta.is_zero() {
            let ib = try_mul(&Expr::i(), &beta, lim)?;
            let z_plus = try_add(&alpha, &ib, lim)?;
            let z_minus = try_sub(&alpha, &ib, lim)?;
            let sp = resonance_mult(coeffs, &z_plus, opts, ctx)?;
            let sm = resonance_mult(coeffs, &z_minus, opts, ctx)?;
            if sp != sm {
                let bt = try_mul(&beta, &t, lim)?;
                let c_bt = elem::trig(Func::Cos, &bt, lim)?;
                let s_bt = elem::trig(Func::Sin, &bt, lim)?;
                let ep = elem::exp(&try_mul(&Expr::i(), &bt, lim)?, lim)?;
                let em = elem::exp(&neg(&try_mul(&Expr::i(), &bt, lim)?), lim)?;
                let cos_exp = try_div(&try_add(&ep, &em, lim)?, &Expr::int(2), lim)?;
                let sin_exp = try_div(
                    &try_sub(&ep, &em, lim)?,
                    &try_mul(&Expr::int(2), &Expr::i(), lim)?,
                    lim,
                )?;
                let g_rhs = try_add_all(&gterms, lim)?;
                let sub = subs_map(&g_rhs, &[(c_bt, cos_exp), (s_bt, sin_exp)])?;
                let ex = arith_expand(&sub, ctx)?;
                let split_terms: Vec<Expr> = match ex.node() {
                    Node::Add(v) => v.clone(),
                    _ => vec![ex],
                };
                let mut pos_terms = Vec::new();
                let mut neg_terms = Vec::new();
                for st in split_terms {
                    let Some(uc) = classify_uc_term(&st, var, ctx)? else {
                        return Ok(None);
                    };
                    if is_zero_expr(&try_sub(&uc.alpha, &z_plus, lim)?, opts, ctx)? {
                        pos_terms.push(st);
                    } else if is_zero_expr(&try_sub(&uc.alpha, &z_minus, lim)?, opts, ctx)? {
                        neg_terms.push(st);
                    } else {
                        return Ok(None);
                    }
                }
                if !pos_terms.is_empty() {
                    work.push((z_plus, Expr::int(0), deg, pos_terms));
                }
                if !neg_terms.is_empty() {
                    work.push((z_minus, Expr::int(0), deg, neg_terms));
                }
                continue;
            }
        }
        work.push((alpha, beta, deg, gterms));
    }

    for (alpha, beta, deg, gterms) in work {
        ctx.check_cancel()?;
        let g_rhs = try_add_all(&gterms, lim)?;
        let z = if beta.is_zero() {
            alpha.clone()
        } else {
            try_add(&alpha, &try_mul(&Expr::i(), &beta, lim)?, lim)?
        };
        let s = resonance_mult(coeffs, &z, opts, ctx)?;
        let exp_part = if alpha.is_zero() {
            Expr::int(1)
        } else {
            elem::exp(&try_mul(&alpha, &t, lim)?, lim)?
        };
        let ts = if s == 0 {
            Expr::int(1)
        } else {
            try_pow(&t, &Expr::int(s as i64), lim)?
        };

        // Build ansatz with unknown coefficients
        let mut unk_names = Vec::new();
        let ansatz = if beta.is_zero() {
            let mut poly = Expr::int(0);
            for k in 0..=deg {
                let name = fresh_sym("Zuc_a_", avoid);
                let tk = if k == 0 {
                    Expr::int(1)
                } else {
                    try_pow(&t, &Expr::int(k as i64), lim)?
                };
                poly = try_add(&poly, &try_mul(&Expr::sym(&name), &tk, lim)?, lim)?;
                unk_names.push(name);
            }
            try_mul_all(&[ts, poly, exp_part.clone()], lim)?
        } else {
            let bt = try_mul(&beta, &t, lim)?;
            let c_bt = elem::trig(Func::Cos, &bt, lim)?;
            let s_bt = elem::trig(Func::Sin, &bt, lim)?;
            let mut pc = Expr::int(0);
            let mut ps = Expr::int(0);
            for k in 0..=deg {
                let tk = if k == 0 {
                    Expr::int(1)
                } else {
                    try_pow(&t, &Expr::int(k as i64), lim)?
                };
                let na = fresh_sym("Zuc_a_", avoid);
                let nb = fresh_sym("Zuc_b_", avoid);
                pc = try_add(&pc, &try_mul(&Expr::sym(&na), &tk, lim)?, lim)?;
                ps = try_add(&ps, &try_mul(&Expr::sym(&nb), &tk, lim)?, lim)?;
                unk_names.push(na);
                unk_names.push(nb);
            }
            let comb = try_add(&try_mul(&pc, &c_bt, lim)?, &try_mul(&ps, &s_bt, lim)?, lim)?;
            try_mul_all(&[ts, comb, exp_part.clone()], lim)?
        };

        // Residual L[ansatz] - g_rhs, divide out exp(alpha*t)
        let lhs = apply_linear_op(coeffs, &ansatz, var, ctx)?;
        let res = try_sub(&lhs, &g_rhs, lim)?;
        let res_no_exp = if alpha.is_zero() {
            arith_expand(&res, ctx)?
        } else {
            let inv_exp = elem::exp(&neg(&try_mul(&alpha, &t, lim)?), lim)?;
            let scaled = arith_expand(&try_mul(&res, &inv_exp, lim)?, ctx)?;
            clean(&scaled, opts, ctx)?
        };

        // Extract linear equations in `unk_names` by equating coefficients of t^k (and cos/sin)
        let eqs = if beta.is_zero() {
            let Some(cs) = coeffs_in(&res_no_exp, var, ctx)? else {
                return Ok(None);
            };
            cs
        } else {
            let bt = try_mul(&beta, &t, lim)?;
            let c_bt = elem::trig(Func::Cos, &bt, lim)?;
            let s_bt = elem::trig(Func::Sin, &bt, lim)?;
            let vc = fresh_sym("Zuc_c_", avoid);
            let vs = fresh_sym("Zuc_s_", avoid);
            let subbed = subs_map(
                &res_no_exp,
                &[(c_bt, Expr::sym(&vc)), (s_bt, Expr::sym(&vs))],
            )?;
            let c_part = derivative(&subbed, &vc, ctx)?;
            let s_part = derivative(&subbed, &vs, ctx)?;
            if has_sym(&c_part, &vc)
                || has_sym(&c_part, &vs)
                || has_sym(&s_part, &vc)
                || has_sym(&s_part, &vs)
            {
                return Ok(None);
            }
            let Some(mut c_eqs) = coeffs_in(&c_part, var, ctx)? else {
                return Ok(None);
            };
            let Some(s_eqs) = coeffs_in(&s_part, var, ctx)? else {
                return Ok(None);
            };
            c_eqs.extend(s_eqs);
            c_eqs
        };

        // Solve linear system for unk_names
        let Some(vals) = solve_linear_unknowns(&eqs, &unk_names, ctx)? else {
            return Ok(None);
        };
        let pairs: Vec<(Expr, Expr)> = unk_names
            .iter()
            .zip(vals)
            .map(|(n, v)| (Expr::sym(n), v))
            .collect();
        let yp_g = subs_map(&ansatz, &pairs)?;
        yp_total = try_add(&yp_total, &yp_g, lim)?;
    }

    Ok(Some(clean(&yp_total, opts, ctx)?))
}

/// Solve linear equations `eqs == 0` for `unk_names` using `linalg::linsolve`.
fn solve_linear_unknowns(
    eqs: &[Expr],
    unk_names: &[String],
    ctx: &mut Context,
) -> R<Option<Vec<Expr>>> {
    let lim = ctx.limits.clone();
    let lim = &lim;
    let m = eqs.len();
    let n = unk_names.len();
    if n == 0 {
        return Ok(Some(Vec::new()));
    }
    let zeros: Vec<(Expr, Expr)> = unk_names
        .iter()
        .map(|u| (Expr::sym(u), Expr::int(0)))
        .collect();
    let mut a_rows: Vec<Vec<Expr>> = Vec::with_capacity(m);
    let mut b_vals: Vec<Expr> = Vec::with_capacity(m);
    for eq in eqs {
        let ex = arith_expand(eq, ctx)?;
        if ex.is_zero() {
            continue;
        }
        let mut row = Vec::with_capacity(n);
        for u in unk_names {
            let d = derivative(&ex, u, ctx)?;
            if has_any_sym(&d, unk_names) {
                return Ok(None);
            }
            row.push(d);
        }
        let c0 = subs_map(&ex, &zeros)?;
        a_rows.push(row);
        b_vals.push(neg(&c0));
    }
    if a_rows.is_empty() {
        return Ok(Some(vec![Expr::int(0); n]));
    }
    let rows = a_rows.len();
    let mut a_data = vec![Expr::int(0); rows * n];
    for i in 0..rows {
        for j in 0..n {
            a_data[i + j * rows] = a_rows[i][j].clone();
        }
    }
    let a = SymArray::from_vec(a_data, &[rows, n])?;
    let b = SymArray::from_vec(b_vals, &[rows, 1])?;
    let w_before = ctx.warnings.len();
    let (sol, _) = linalg::linsolve(&a, &b, false, ctx)?;
    let had_warn = ctx.warnings.len() > w_before;
    ctx.warnings.truncate(w_before);
    if had_warn || sol.numel() != n {
        return Ok(None);
    }
    // Verify none of the solutions is Inf/NaN
    if sol
        .data
        .iter()
        .any(|e| matches!(e.node(), Node::Const(crate::Const::Inf | crate::Const::NaN)))
    {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(n);
    for e in sol.data.iter() {
        out.push(simplify_fraction(e, false, ctx).unwrap_or_else(|_| e.clone()));
    }
    // Quick check that A*x == b
    for (i, a_row) in a_rows.iter().enumerate() {
        let mut lhs = Expr::int(0);
        for (j, aij) in a_row.iter().enumerate() {
            lhs = try_add(&lhs, &try_mul(aij, &out[j], lim)?, lim)?;
        }
        let diff = simplify_fraction(&try_sub(&lhs, &b.data[i], lim)?, false, ctx)?;
        if !diff.is_zero() {
            let s = simplify_expr(&diff, &SimplifyOpts::default(), ctx).unwrap_or(diff);
            if !s.is_zero() {
                return Ok(None);
            }
        }
    }
    Ok(Some(out))
}

/// Variation of parameters for monic linear ODE with fundamental set `basis` and RHS `g(var)`.
fn variation_of_parameters(
    basis: &[Expr],
    g: &Expr,
    var: &str,
    opts: &DsolveOpts,
    ctx: &mut Context,
) -> R<Option<Expr>> {
    let lim = ctx.limits.clone();
    let lim = &lim;
    let n = basis.len();
    if n == 0 {
        return Ok(None);
    }
    // Build Wronskian matrix W[i][j] = d^i / dt^i (basis[j])
    let mut w_cols: Vec<Vec<Expr>> = Vec::with_capacity(n);
    for phi in basis {
        let mut col = Vec::with_capacity(n);
        let mut cur = phi.clone();
        for i in 0..n {
            if i > 0 {
                cur = derivative(&cur, var, ctx)?;
            }
            col.push(cur.clone());
        }
        w_cols.push(col);
    }
    let mut w_data = Vec::with_capacity(n * n);
    for col in &w_cols {
        w_data.extend(col.iter().cloned());
    }
    let w_mat = SymArray::from_vec(w_data, &[n, n])?;
    let mut rhs_data = vec![Expr::int(0); n];
    rhs_data[n - 1] = g.clone();
    let rhs_vec = SymArray::from_vec(rhs_data, &[n, 1])?;

    let w_before = ctx.warnings.len();
    let u_prime_res = linsolve::mldivide(&w_mat, &rhs_vec, ctx);
    let had_warn = ctx.warnings.len() > w_before;
    ctx.warnings.truncate(w_before);
    let Ok(u_prime) = u_prime_res else {
        return Ok(None);
    };
    if had_warn || u_prime.numel() != n {
        return Ok(None);
    }

    let mut yp = Expr::int(0);
    for (k, phi) in basis.iter().enumerate() {
        ctx.check_cancel()?;
        let upk = clean(&u_prime.data[k], opts, ctx)?;
        let Some(uk) = integrate_exact(&upk, var, opts, ctx)? else {
            return Ok(None);
        };
        yp = try_add(&yp, &try_mul(&uk, phi, lim)?, lim)?;
    }
    Ok(Some(clean(&yp, opts, ctx)?))
}

// ---------------------------------------------------------------- Cauchy-Euler ODE

/// Solve Cauchy-Euler ODE `sum_{k=0}^n c_k(t) y^(k) = rhs(t)` where `c_k(t)*t^(n-k)/c_n(t)` is
/// free of `t` for all `k`.
fn solve_cauchy_euler(
    coeffs: &[Expr],
    rhs: &Expr,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &mut Context,
) -> R<Option<Expr>> {
    let lim = ctx.limits.clone();
    let lim = &lim;
    let n = coeffs.len() - 1;
    let t = Expr::sym(var);
    let cn = &coeffs[n];

    // Check equidimensional ratios r_k = c_k(t) * t^(n - k) / c_n(t)
    let mut ratios = Vec::with_capacity(n + 1);
    for (k, ck) in coeffs.iter().enumerate() {
        let pow_t = if n == k {
            Expr::int(1)
        } else {
            try_pow(&t, &Expr::int((n - k) as i64), lim)?
        };
        let ratio = clean(
            &try_div(&try_mul(ck, &pow_t, lim)?, cn, ctx_lim(ctx))?,
            opts,
            ctx,
        )?;
        if has_sym(&ratio, var) {
            return Ok(None);
        }
        ratios.push(ratio);
    }

    // Build constant-coefficient polynomial in theta = d/du from sum_k r_k * prod_{j=0}^{k-1} (theta - j)
    let mut theta_coeffs = vec![Expr::int(0); n + 1];
    for (k, rk) in ratios.iter().enumerate() {
        if rk.is_zero() {
            continue;
        }
        // Falling factorial polynomial prod_{j=0}^{k-1} (theta - j)
        let mut falling = vec![Expr::int(1)];
        for j in 0..k {
            let mut next = vec![Expr::int(0); falling.len() + 1];
            let mj = Expr::int(-(j as i64));
            for (d, fc) in falling.iter().enumerate() {
                next[d + 1] = try_add(&next[d + 1], fc, lim)?;
                next[d] = try_add(&next[d], &try_mul(&mj, fc, lim)?, lim)?;
            }
            falling = next;
        }
        for (d, fc) in falling.iter().enumerate() {
            theta_coeffs[d] = try_add(&theta_coeffs[d], &try_mul(rk, fc, lim)?, lim)?;
        }
    }

    let Some(roots) = char_poly_roots(&theta_coeffs, opts, avoid, ctx)? else {
        return Ok(None);
    };
    let groups = group_roots(roots, opts, ctx)?;

    // Build Cauchy-Euler basis directly in `var`: t^lam * log(t)^j, t^a * log(t)^j * cos/sin(b*log(t))
    let log_t = elem::log_ctx(&t, ctx)?;
    let mut basis = Vec::with_capacity(n);
    for g in &groups {
        match g {
            RootGroup::Real(lam, mult) => {
                let t_pow = if lam.is_zero() {
                    Expr::int(1)
                } else {
                    try_pow(&t, lam, lim)?
                };
                for j in 0..*mult {
                    let lj = if j == 0 {
                        Expr::int(1)
                    } else {
                        try_pow(&log_t, &Expr::int(j as i64), lim)?
                    };
                    basis.push(try_mul(&t_pow, &lj, lim)?);
                }
            }
            RootGroup::ComplexPair(alpha, beta, mult) => {
                let t_pow = if alpha.is_zero() {
                    Expr::int(1)
                } else {
                    try_pow(&t, alpha, lim)?
                };
                let blog = try_mul(beta, &log_t, lim)?;
                let c_bl = elem::trig(Func::Cos, &blog, lim)?;
                let s_bl = elem::trig(Func::Sin, &blog, lim)?;
                for j in 0..*mult {
                    let lj = if j == 0 {
                        Expr::int(1)
                    } else {
                        try_pow(&log_t, &Expr::int(j as i64), lim)?
                    };
                    let pref = try_mul(&t_pow, &lj, lim)?;
                    basis.push(try_mul(&pref, &c_bl, lim)?);
                    basis.push(try_mul(&pref, &s_bl, lim)?);
                }
            }
        }
    }
    if basis.len() != n {
        return Ok(None);
    }

    let mut yh = Expr::int(0);
    for phi in &basis {
        let ck = fresh_const(avoid);
        yh = try_add(&yh, &try_mul(&Expr::sym(&ck), phi, lim)?, lim)?;
    }

    if is_zero_expr(rhs, opts, ctx)? {
        return Ok(Some(clean(&yh, opts, ctx)?));
    }

    // Particular solution: try substituting t = exp(u) for undetermined coefficients, else
    // variation of parameters directly in t.
    let tn = try_pow(&t, &Expr::int(n as i64), lim)?;
    let h_t = clean(&try_div(&try_mul(rhs, &tn, lim)?, cn, lim)?, opts, ctx)?;
    let u_name = fresh_sym("Zode_u_", avoid);
    let eu = elem::exp(&Expr::sym(&u_name), lim)?;
    let h_u_raw = subs_map(&h_t, &[(t.clone(), eu)])?;
    let mut lax = opts.clone();
    lax.ignore_analytic = true;
    let h_u = clean(&h_u_raw, &lax, ctx)?;
    let yp = match undetermined_coeffs(&theta_coeffs, &h_u, &u_name, opts, avoid, ctx)? {
        Some(yp_u) => {
            let subbed = subs_map(&yp_u, &[(Expr::sym(&u_name), log_t.clone())])?;
            clean(&subbed, &lax, ctx)?
        }
        None => {
            let rhs_monic = try_div(rhs, cn, lim)?;
            match variation_of_parameters(&basis, &rhs_monic, var, opts, ctx)? {
                Some(p) => p,
                None => return Ok(None),
            }
        }
    };
    Ok(Some(clean(&try_add(&yh, &yp, lim)?, opts, ctx)?))
}

fn ctx_lim(ctx: &Context) -> &crate::Limits {
    &ctx.limits
}

// ---------------------------------------------------------------- first-order ODE solvers

/// First-order linear ODE: `a1(t)*y' + a0(t)*y = rhs(t)`.
#[allow(clippy::too_many_arguments)]
fn solve_first_order_linear(
    a1: &Expr,
    a0: &Expr,
    rhs: &Expr,
    dep: &str,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &Context,
) -> R<Option<SingleSol>> {
    let lim = &ctx.limits;
    let p = clean(&try_div(a0, a1, lim)?, opts, ctx)?;
    let q = clean(&try_div(rhs, a1, lim)?, opts, ctx)?;
    let Some(int_p) = integrate_exact(&p, var, opts, ctx)? else {
        return Ok(None);
    };
    let mu = clean(&elem::exp(&int_p, lim)?, opts, ctx)?;
    let mq = clean(&try_mul(&mu, &q, lim)?, opts, ctx)?;
    let Some(int_mq) = integrate_exact(&mq, var, opts, ctx)? else {
        return Ok(None);
    };
    let cname = fresh_const(avoid);
    let c = Expr::sym(&cname);
    if opts.implicit {
        let ycall = make_dep_deriv(dep, var, 0);
        let lhs = clean(
            &try_sub(&try_mul(&mu, &ycall, lim)?, &int_mq, lim)?,
            opts,
            ctx,
        )?;
        return Ok(Some(SingleSol::Implicit(vec![Expr::rel(
            RelOp::Eq,
            &lhs,
            &c,
        )])));
    }
    let sol = clean(&try_div(&try_add(&int_mq, &c, lim)?, &mu, lim)?, opts, ctx)?;
    Ok(Some(SingleSol::Explicit {
        branches: vec![sol],
        equilibria: Vec::new(),
    }))
}

/// First-order general ODE `eq(t, y, y') = 0`: tries exact (before isolating y'), then isolates
/// `y' = g(t, y)` and tries separable, Bernoulli, exact (with integrating factors), homogeneous.
fn solve_first_order_general(
    eq_y: &Expr,
    y_syms: &[String],
    dep: &str,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &Context,
) -> R<Option<SingleSol>> {
    let y0 = &y_syms[0];
    let y1 = &y_syms[1];

    // Check direct M(t, y) + N(t, y)*y' = 0 form first (linear in y')
    if let Some((m, n)) = extract_exact_mn(eq_y, y1, ctx)? {
        // Note: if M + N*y' = 0, then y' = -M/N. Try separable -> Bernoulli -> exact -> homogeneous!
        let g = clean(&try_div(&neg(&m), &n, &ctx.limits)?, opts, ctx)?;
        if let Some(sol) =
            try_explicit_first_order(&g, &m, &n, eq_y, y_syms, dep, var, opts, avoid, ctx)?
        {
            return Ok(Some(sol));
        }
        return Ok(None);
    }

    // Nonlinear in y': solve algebraically for y' = g_i(t, y) and solve each branch.
    let branches_g = try_solve_expr(eq_y, y1, opts, ctx)?;
    if branches_g.is_empty() {
        return Ok(None);
    }
    let mut all_branches = Vec::new();
    let mut all_eq = Vec::new();
    let mut all_imp = Vec::new();
    let saved_avoid = avoid.clone();
    let mut merged_avoid = saved_avoid.clone();
    for g in branches_g {
        let mut local_avoid = saved_avoid.clone();
        let m = neg(&g);
        let n = Expr::int(1);
        if let Some(sol) = try_explicit_first_order(
            &g,
            &m,
            &n,
            eq_y,
            y_syms,
            dep,
            var,
            opts,
            &mut local_avoid,
            ctx,
        )? {
            merged_avoid.extend(local_avoid);
            match sol {
                SingleSol::Explicit {
                    branches,
                    equilibria,
                } => {
                    all_branches.extend(branches);
                    all_eq.extend(equilibria);
                }
                SingleSol::Implicit(imps) => all_imp.extend(imps),
            }
        }
    }
    *avoid = merged_avoid;
    if opts.implicit {
        if !all_imp.is_empty() {
            return Ok(Some(SingleSol::Implicit(all_imp)));
        }
        return Ok(None);
    }
    if !all_branches.is_empty() || !all_eq.is_empty() {
        let _ = y0;
        return Ok(Some(SingleSol::Explicit {
            branches: all_branches,
            equilibria: all_eq,
        }));
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn try_explicit_first_order(
    g: &Expr,
    m: &Expr,
    n: &Expr,
    eq_y: &Expr,
    y_syms: &[String],
    dep: &str,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &Context,
) -> R<Option<SingleSol>> {
    let y0 = &y_syms[0];
    // 1. Separable: y' = f(t)*h(y)
    if let Some(sol) = solve_separable(g, eq_y, y_syms, dep, var, opts, avoid, ctx)? {
        return Ok(Some(sol));
    }
    // 2. Bernoulli: y' + P(t)*y = Q(t)*y^n
    if let Some(sol) = solve_bernoulli(g, eq_y, y_syms, dep, var, opts, avoid, ctx)? {
        return Ok(Some(sol));
    }
    // 3. Exact (and integrating factors mu(t) or mu(y)): M(t,y) + N(t,y)*y' = 0
    if let Some(sol) = solve_exact(m, n, eq_y, y_syms, dep, var, opts, avoid, ctx)? {
        return Ok(Some(sol));
    }
    // 4. Homogeneous: y' = f(y/t)
    if let Some(sol) = solve_homogeneous(g, eq_y, y_syms, dep, var, opts, avoid, ctx)? {
        return Ok(Some(sol));
    }
    let _ = y0;
    Ok(None)
}

/// Extract `M(t, y)` and `N(t, y)` when `eq` is linear in `y1`: `eq = M + N*y1`.
fn extract_exact_mn(eq: &Expr, y1: &str, ctx: &Context) -> R<Option<(Expr, Expr)>> {
    let lim = &ctx.limits;
    let ex = arith_expand(eq, ctx)?;
    let n = derivative(&ex, y1, ctx)?;
    if has_sym(&n, y1) || n.is_zero() {
        return Ok(None);
    }
    let m = subs_map(&ex, &[(Expr::sym(y1), Expr::int(0))])?;
    let recon = try_add(&m, &try_mul(&n, &Expr::sym(y1), lim)?, lim)?;
    let diff = arith_expand(&try_sub(&ex, &recon, lim)?, ctx)?;
    if !diff.is_zero() && has_sym(&diff, y1) {
        return Ok(None);
    }
    Ok(Some((m, n)))
}

/// Split `g(var, y)` into `(f(var), h(y))` such that `g == f(var) * h(y)`.
fn separate_vars(
    g: &Expr,
    var: &str,
    y: &str,
    opts: &DsolveOpts,
    ctx: &Context,
) -> R<Option<(Expr, Expr)>> {
    let lim = &ctx.limits;
    if !has_sym(g, y) {
        return Ok(Some((g.clone(), Expr::int(1))));
    }
    if !has_sym(g, var) {
        return Ok(Some((Expr::int(1), g.clone())));
    }
    // First try direct multiplicative splitting on num/den (with polynomial factoring).
    if let Some(pair) = separate_mul(g, var, y, ctx)? {
        return Ok(Some(pair));
    }
    let (num, den) = numden_expr(g, ctx)?;
    let num_facs = factor_expr(&num, None, ctx).unwrap_or_else(|_| vec![num.clone()]);
    let den_facs = factor_expr(&den, None, ctx).unwrap_or_else(|_| vec![den.clone()]);
    let mut f_num = Expr::int(1);
    let mut h_num = Expr::int(1);
    let mut ok = true;
    for fac in &num_facs {
        if let Some((fi, hi)) = separate_mul(fac, var, y, ctx)? {
            f_num = try_mul(&f_num, &fi, lim)?;
            h_num = try_mul(&h_num, &hi, lim)?;
        } else {
            ok = false;
            break;
        }
    }
    if ok {
        let mut f_den = Expr::int(1);
        let mut h_den = Expr::int(1);
        for fac in &den_facs {
            if let Some((fi, hi)) = separate_mul(fac, var, y, ctx)? {
                f_den = try_mul(&f_den, &fi, lim)?;
                h_den = try_mul(&h_den, &hi, lim)?;
            } else {
                ok = false;
                break;
            }
        }
        if ok {
            return Ok(Some((
                try_div(&f_num, &f_den, lim)?,
                try_div(&h_num, &h_den, lim)?,
            )));
        }
    }

    // General separability test: g is separable iff g_t * g_y - g * g_ty == 0.
    let gt = derivative(g, var, ctx)?;
    let gy = derivative(g, y, ctx)?;
    let gty = derivative(&gt, y, ctx)?;
    let test = try_sub(&try_mul(&gt, &gy, lim)?, &try_mul(g, &gty, lim)?, lim)?;
    if is_zero_expr(&test, opts, ctx)? {
        for pt in [0i64, 1, 2, -1, 3] {
            let h = subs_map(g, &[(Expr::sym(var), Expr::int(pt))])?;
            if h.is_zero() || matches!(h.node(), Node::Const(crate::Const::Inf | crate::Const::NaN))
            {
                continue;
            }
            let f = clean(&try_div(g, &h, lim)?, opts, ctx)?;
            if !has_sym(&f, y) && !has_sym(&h, var) {
                return Ok(Some((f, h)));
            }
        }
    }
    Ok(None)
}

fn separate_mul(e: &Expr, var: &str, y: &str, ctx: &Context) -> R<Option<(Expr, Expr)>> {
    let lim = &ctx.limits;
    if !has_sym(e, y) {
        return Ok(Some((e.clone(), Expr::int(1))));
    }
    if !has_sym(e, var) {
        return Ok(Some((Expr::int(1), e.clone())));
    }
    match e.node() {
        Node::Mul(fs) => {
            let mut f = Expr::int(1);
            let mut h = Expr::int(1);
            for fac in fs {
                let Some((fi, hi)) = separate_mul(fac, var, y, ctx)? else {
                    return Ok(None);
                };
                f = try_mul(&f, &fi, lim)?;
                h = try_mul(&h, &hi, lim)?;
            }
            Ok(Some((f, h)))
        }
        Node::Pow(b, ex) => {
            if !has_sym(b, var) && !has_sym(b, y) {
                let ex_a = arith_expand(ex, ctx)?;
                if let Node::Add(terms) = ex_a.node() {
                    let mut et = Expr::int(0);
                    let mut ey = Expr::int(0);
                    for term in terms {
                        let ht = has_sym(term, var);
                        let hy = has_sym(term, y);
                        if ht && hy {
                            return Ok(None);
                        }
                        if hy {
                            ey = try_add(&ey, term, lim)?;
                        } else {
                            et = try_add(&et, term, lim)?;
                        }
                    }
                    return Ok(Some((try_pow(b, &et, lim)?, try_pow(b, &ey, lim)?)));
                }
            }
            if let Some(n) = ex.as_number().filter(|n| n.is_real())
                && let Some((fb, hb)) = separate_mul(b, var, y, ctx)?
            {
                let pe = Expr::num(n.clone());
                return Ok(Some((try_pow(&fb, &pe, lim)?, try_pow(&hb, &pe, lim)?)));
            }
            Ok(None)
        }
        Node::Fn(Func::Exp, args) if args.len() == 1 => {
            let ex_a = arith_expand(&args[0], ctx)?;
            if let Node::Add(terms) = ex_a.node() {
                let mut et = Expr::int(0);
                let mut ey = Expr::int(0);
                for term in terms {
                    let ht = has_sym(term, var);
                    let hy = has_sym(term, y);
                    if ht && hy {
                        return Ok(None);
                    }
                    if hy {
                        ey = try_add(&ey, term, lim)?;
                    } else {
                        et = try_add(&et, term, lim)?;
                    }
                }
                return Ok(Some((elem::exp(&et, lim)?, elem::exp(&ey, lim)?)));
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_separable(
    g: &Expr,
    eq_y: &Expr,
    y_syms: &[String],
    dep: &str,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &Context,
) -> R<Option<SingleSol>> {
    let lim = &ctx.limits;
    let y0 = &y_syms[0];
    let Some((f_t, h_y)) = separate_vars(g, var, y0, opts, ctx)? else {
        return Ok(None);
    };
    let inv_h = clean(&try_div(&Expr::int(1), &h_y, lim)?, opts, ctx)?;
    let Some(int_h) = integrate_exact(&inv_h, y0, opts, ctx)? else {
        return Ok(None);
    };
    let Some(int_f) = integrate_exact(&f_t, var, opts, ctx)? else {
        return Ok(None);
    };
    let cname = fresh_const(avoid);
    let c = Expr::sym(&cname);

    if opts.implicit {
        let ycall = make_dep_deriv(dep, var, 0);
        let lhs = subs_map(&int_h, &[(Expr::sym(y0), ycall)])?;
        let rhs = try_add(&int_f, &c, lim)?;
        return Ok(Some(SingleSol::Implicit(vec![Expr::rel(
            RelOp::Eq,
            &clean(&lhs, opts, ctx)?,
            &clean(&rhs, opts, ctx)?,
        )])));
    }

    // Equilibrium solutions h(y) = 0
    let eq_roots = try_solve_expr(&h_y, y0, opts, ctx)?;
    let equilibria: Vec<Expr> = eq_roots
        .into_iter()
        .filter(|r| !has_sym(r, var) && !has_sym(r, y0))
        .collect();

    let imp_eq = try_sub(&int_h, &try_add(&int_f, &c, lim)?, lim)?;
    let raw_sols = try_solve_expr(&imp_eq, y0, opts, ctx)?;
    if raw_sols.is_empty() {
        return Ok(None);
    }
    let mut branches = Vec::new();
    for s in raw_sols {
        let s = absorb_single_const(&s, &cname, eq_y, y_syms, var, opts, ctx)?;
        if !branches.contains(&s) {
            branches.push(s);
        }
    }
    Ok(Some(SingleSol::Explicit {
        branches,
        equilibria,
    }))
}

/// First-order Bernoulli ODE: `y' + P(t)*y = Q(t)*y^n` (`n != 0, 1`, free of `t, y`).
#[allow(clippy::too_many_arguments)]
fn solve_bernoulli(
    g: &Expr,
    eq_y: &Expr,
    y_syms: &[String],
    dep: &str,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &Context,
) -> R<Option<SingleSol>> {
    let lim = &ctx.limits;
    let y0 = &y_syms[0];
    let y_sym = Expr::sym(y0);
    // y' = g(t, y) = -P(t)*y + Q(t)*y^n  =>  g(t, y)/y = -P(t) + Q(t)*y^(n-1)
    let gy = arith_expand(&try_div(g, &y_sym, lim)?, ctx)?;
    let terms: Vec<Expr> = match gy.node() {
        Node::Add(v) => v.clone(),
        _ => vec![gy],
    };
    let mut neg_p = Expr::int(0);
    let mut q_pow: Option<(Expr, Expr)> = None; // (n - 1, Q(t))
    for term in terms {
        if !has_sym(&term, y0) {
            neg_p = try_add(&neg_p, &term, lim)?;
            continue;
        }
        // Extract factor `coeff(t) * y^k`
        let Some((k, coeff)) = extract_y_power(&term, y0, var, ctx)? else {
            return Ok(None);
        };
        if k.is_zero() || k == Expr::int(-1) {
            return Ok(None);
        }
        match &mut q_pow {
            None => q_pow = Some((k, coeff)),
            Some((k0, q0)) => {
                if !is_zero_expr(&try_sub(k0, &k, lim)?, opts, ctx)? {
                    return Ok(None);
                }
                *q0 = try_add(q0, &coeff, lim)?;
            }
        }
    }
    let Some((nm1, q_t)) = q_pow else {
        return Ok(None);
    };
    // n = nm1 + 1, so 1 - n = -nm1
    let one_m_n = neg(&nm1);
    let p_t = neg(&neg_p);
    // Linear ODE in u = y^(1 - n): u' + (1 - n)*P(t)*u = (1 - n)*Q(t)
    let p_u = clean(&try_mul(&one_m_n, &p_t, lim)?, opts, ctx)?;
    let q_u = clean(&try_mul(&one_m_n, &q_t, lim)?, opts, ctx)?;
    let Some(int_p) = integrate_exact(&p_u, var, opts, ctx)? else {
        return Ok(None);
    };
    let mu = clean(&elem::exp(&int_p, lim)?, opts, ctx)?;
    let mq = clean(&try_mul(&mu, &q_u, lim)?, opts, ctx)?;
    let Some(int_mq) = integrate_exact(&mq, var, opts, ctx)? else {
        return Ok(None);
    };
    let cname = fresh_const(avoid);
    let c = Expr::sym(&cname);
    let u_sol = clean(&try_div(&try_add(&int_mq, &c, lim)?, &mu, lim)?, opts, ctx)?;

    if opts.implicit {
        let ycall = make_dep_deriv(dep, var, 0);
        let lhs = try_pow(&ycall, &one_m_n, lim)?;
        return Ok(Some(SingleSol::Implicit(vec![Expr::rel(
            RelOp::Eq,
            &clean(&lhs, opts, ctx)?,
            &u_sol,
        )])));
    }

    // Solve y^(1 - n) == u_sol for y
    let rel_eq = try_sub(&try_pow(&y_sym, &one_m_n, lim)?, &u_sol, lim)?;
    let raw = try_solve_expr(&rel_eq, y0, opts, ctx)?;
    let mut branches = Vec::new();
    for s in raw {
        let s = absorb_single_const(&s, &cname, eq_y, y_syms, var, opts, ctx)?;
        if !branches.contains(&s) {
            branches.push(s);
        }
    }
    if branches.is_empty() {
        let inv = try_div(&Expr::int(1), &one_m_n, lim)?;
        let s = clean(&try_pow(&u_sol, &inv, lim)?, opts, ctx)?;
        branches.push(absorb_single_const(
            &s, &cname, eq_y, y_syms, var, opts, ctx,
        )?);
    }
    // Equilibrium y = 0 if n > 0 (i.e. nm1 > -1)
    let mut equilibria = Vec::new();
    let n_val = try_add(&nm1, &Expr::int(1), lim)?;
    if n_val
        .as_number()
        .is_some_and(|num| num.is_real() && !num.is_zero() && !num.is_negative())
    {
        equilibria.push(Expr::int(0));
    }
    Ok(Some(SingleSol::Explicit {
        branches,
        equilibria,
    }))
}

fn extract_y_power(term: &Expr, y: &str, var: &str, ctx: &Context) -> R<Option<(Expr, Expr)>> {
    let lim = &ctx.limits;
    let factors: Vec<Expr> = match term.node() {
        Node::Mul(v) => v.clone(),
        _ => vec![term.clone()],
    };
    let mut exp_y = Expr::int(0);
    let mut coeff = Expr::int(1);
    for f in factors {
        if !has_sym(&f, y) {
            coeff = try_mul(&coeff, &f, lim)?;
            continue;
        }
        match f.node() {
            Node::Sym(s) if &**s == y => exp_y = try_add(&exp_y, &Expr::int(1), lim)?,
            Node::Pow(b, ex) if matches!(b.node(), Node::Sym(s) if &**s == y) => {
                if has_sym(ex, var) || has_sym(ex, y) {
                    return Ok(None);
                }
                exp_y = try_add(&exp_y, ex, lim)?;
            }
            _ => return Ok(None),
        }
    }
    Ok(Some((exp_y, coeff)))
}

/// First-order Exact ODE `M(t, y) + N(t, y)*y' = 0` (plus single-variable integrating factors).
#[allow(clippy::too_many_arguments)]
fn solve_exact(
    m_in: &Expr,
    n_in: &Expr,
    eq_y: &Expr,
    y_syms: &[String],
    dep: &str,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &Context,
) -> R<Option<SingleSol>> {
    let lim = &ctx.limits;
    let y0 = &y_syms[0];
    let mut m = m_in.clone();
    let mut n = n_in.clone();

    let my = derivative(&m, y0, ctx)?;
    let nt = derivative(&n, var, ctx)?;
    let diff = try_sub(&my, &nt, lim)?;
    if !is_zero_expr(&diff, opts, ctx)? {
        // Try integrating factor mu(t): (M_y - N_t) / N free of y
        let rt = clean(&try_div(&diff, &n, lim)?, opts, ctx)?;
        if !has_sym(&rt, y0)
            && let Some(int_rt) = integrate_exact(&rt, var, opts, ctx)?
        {
            let mu = clean(&elem::exp(&int_rt, lim)?, opts, ctx)?;
            m = clean(&try_mul(&mu, &m, lim)?, opts, ctx)?;
            n = clean(&try_mul(&mu, &n, lim)?, opts, ctx)?;
        } else {
            // Try integrating factor mu(y): (N_t - M_y) / M free of t
            let ry = clean(&try_div(&neg(&diff), &m, lim)?, opts, ctx)?;
            if !has_sym(&ry, var)
                && let Some(int_ry) = integrate_exact(&ry, y0, opts, ctx)?
            {
                let mu = clean(&elem::exp(&int_ry, lim)?, opts, ctx)?;
                m = clean(&try_mul(&mu, &m, lim)?, opts, ctx)?;
                n = clean(&try_mul(&mu, &n, lim)?, opts, ctx)?;
            } else {
                return Ok(None);
            }
        }
    }

    // Psi(t, y) = int M dt + h(y), where h'(y) = N - d/dy (int M dt)
    let Some(int_m) = integrate_exact(&m, var, opts, ctx)? else {
        return Ok(None);
    };
    let d_int_m_dy = derivative(&int_m, y0, ctx)?;
    let h_prime = clean(&try_sub(&n, &d_int_m_dy, lim)?, opts, ctx)?;
    if has_sym(&h_prime, var) {
        return Ok(None);
    }
    let Some(h_y) = integrate_exact(&h_prime, y0, opts, ctx)? else {
        return Ok(None);
    };
    let psi = clean(&try_add(&int_m, &h_y, lim)?, opts, ctx)?;
    let cname = fresh_const(avoid);
    let c = Expr::sym(&cname);

    if opts.implicit {
        let ycall = make_dep_deriv(dep, var, 0);
        let lhs = subs_map(&psi, &[(Expr::sym(y0), ycall)])?;
        return Ok(Some(SingleSol::Implicit(vec![Expr::rel(
            RelOp::Eq,
            &clean(&lhs, opts, ctx)?,
            &c,
        )])));
    }

    let imp = try_sub(&psi, &c, lim)?;
    let raw = try_solve_expr(&imp, y0, opts, ctx)?;
    if raw.is_empty() {
        return Ok(None);
    }
    let mut branches = Vec::new();
    for s in raw {
        let s = absorb_single_const(&s, &cname, eq_y, y_syms, var, opts, ctx)?;
        if !branches.contains(&s) {
            branches.push(s);
        }
    }
    Ok(Some(SingleSol::Explicit {
        branches,
        equilibria: Vec::new(),
    }))
}

/// First-order Homogeneous ODE `y' = f(y/t)` via `y = v*t`.
#[allow(clippy::too_many_arguments)]
fn solve_homogeneous(
    g: &Expr,
    eq_y: &Expr,
    y_syms: &[String],
    dep: &str,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &Context,
) -> R<Option<SingleSol>> {
    let lim = &ctx.limits;
    let y0 = &y_syms[0];
    let v_name = fresh_sym("Zode_v_", avoid);
    let v_sym = Expr::sym(&v_name);
    let t_sym = Expr::sym(var);
    let vt = try_mul(&v_sym, &t_sym, lim)?;
    let subbed = subs_map(g, &[(Expr::sym(y0), vt)])?;
    let mut lax = opts.clone();
    lax.ignore_analytic = true;
    let h_v = clean(&subbed, &lax, ctx)?;
    if has_sym(&h_v, var) {
        return Ok(None);
    }
    let denom = clean(&try_sub(&h_v, &v_sym, lim)?, opts, ctx)?;
    if denom.is_zero() {
        // y' = y/t => y = C1*t
        let cname = fresh_const(avoid);
        let sol = try_mul(&Expr::sym(&cname), &t_sym, lim)?;
        if opts.implicit {
            let ycall = make_dep_deriv(dep, var, 0);
            return Ok(Some(SingleSol::Implicit(vec![Expr::rel(
                RelOp::Eq,
                &ycall,
                &sol,
            )])));
        }
        return Ok(Some(SingleSol::Explicit {
            branches: vec![sol],
            equilibria: Vec::new(),
        }));
    }
    let inv_d = clean(&try_div(&Expr::int(1), &denom, lim)?, opts, ctx)?;
    let Some(int_v) = integrate_exact(&inv_d, &v_name, opts, ctx)? else {
        return Ok(None);
    };
    let log_t = elem::log_ctx(&t_sym, ctx)?;
    let cname = fresh_const(avoid);
    let c = Expr::sym(&cname);

    if opts.implicit {
        let ycall = make_dep_deriv(dep, var, 0);
        let y_over_t = try_div(&ycall, &t_sym, lim)?;
        let lhs = subs_map(&int_v, &[(v_sym, y_over_t)])?;
        let rhs = try_add(&log_t, &c, lim)?;
        return Ok(Some(SingleSol::Implicit(vec![Expr::rel(
            RelOp::Eq,
            &clean(&lhs, opts, ctx)?,
            &clean(&rhs, opts, ctx)?,
        )])));
    }

    // Solve int_v(v) == log(t) + C1 for v, then y = t*v
    let imp_v = try_sub(&int_v, &try_add(&log_t, &c, lim)?, lim)?;
    let v_sols = try_solve_expr(&imp_v, &v_name, opts, ctx)?;
    if v_sols.is_empty() {
        return Ok(None);
    }
    let mut branches = Vec::new();
    for vs in v_sols {
        let ys = clean(&try_mul(&t_sym, &vs, lim)?, &lax, ctx)?;
        let ys = absorb_single_const(&ys, &cname, eq_y, y_syms, var, opts, ctx)?;
        if !branches.contains(&ys) {
            branches.push(ys);
        }
    }
    // Equilibrium rays v = r where h(r) = r => y = r*t
    let eq_v = try_solve_expr(&denom, &v_name, opts, ctx)?;
    let mut equilibria = Vec::new();
    for rv in eq_v {
        if !has_sym(&rv, var) && !has_sym(&rv, &v_name) {
            equilibria.push(try_mul(&rv, &t_sym, lim)?);
        }
    }
    Ok(Some(SingleSol::Explicit {
        branches,
        equilibria,
    }))
}

/// Reducible 2nd-order ODEs:
/// 1) Missing `y` (`F(t, y', y'') = 0`): let `v = y'`, solve 1st-order ODE for `v(t)`, integrate.
/// 2) Autonomous `y'' = f(y)`: `(y')^2/2 = int f(y) dy + C1`, then separable.
fn solve_second_order_reducible(
    eq_y: &Expr,
    y_syms: &[String],
    dep: &str,
    var: &str,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &mut Context,
) -> R<Option<SingleSol>> {
    let lim = ctx.limits.clone();
    let lim = &lim;
    let (y0, y1, y2) = (&y_syms[0], &y_syms[1], &y_syms[2]);

    // Case 1: missing y
    if !has_sym(eq_y, y0) {
        let v_dep = fresh_sym("Zode_red_", avoid);
        let eq_v = subs_map(
            eq_y,
            &[
                (Expr::sym(y1), make_dep_deriv(&v_dep, var, 0)),
                (Expr::sym(y2), make_dep_deriv(&v_dep, var, 1)),
            ],
        )?;
        if let Some(SingleSol::Explicit {
            branches: v_sols,
            equilibria: v_eqs,
        }) = solve_single_ode(&eq_v, &v_dep, var, 1, opts, avoid, ctx)?
        {
            let mut out = Vec::new();
            let mut eq_out = Vec::new();
            let saved = avoid.clone();
            let mut merged = saved.clone();
            for vs in v_sols {
                let mut local = saved.clone();
                if let Some(integ) = integrate_exact(&vs, var, opts, ctx)? {
                    let c2 = fresh_const(&mut local);
                    merged.extend(local);
                    out.push(clean(&try_add(&integ, &Expr::sym(&c2), lim)?, opts, ctx)?);
                }
            }
            for veq in v_eqs {
                let mut local = saved.clone();
                if let Some(integ) = integrate_exact(&veq, var, opts, ctx)? {
                    let c2 = fresh_const(&mut local);
                    merged.extend(local);
                    eq_out.push(clean(&try_add(&integ, &Expr::sym(&c2), lim)?, opts, ctx)?);
                }
            }
            if !out.is_empty() || !eq_out.is_empty() {
                *avoid = merged;
                return Ok(Some(SingleSol::Explicit {
                    branches: out,
                    equilibria: eq_out,
                }));
            }
        }
    }
    let _ = dep;
    Ok(None)
}

// ---------------------------------------------------------------- ODE systems

/// Putzer's algorithm for `exp(t * A)` given constant matrix `A` (reusing `eigen::eigenvalues`).
/// Returns `n x n` matrix of expressions in `var`, with complex exponentials converted to real
/// `exp(a*t)*cos(b*t)` / `sin` when `A` has real entries.
fn expm_t_a(
    a_rows: &[Vec<Expr>],
    var: &str,
    opts: &DsolveOpts,
    ctx: &Context,
) -> R<Option<Vec<Vec<Expr>>>> {
    let n = a_rows.len();
    let lim = &ctx.limits;
    let t = Expr::sym(var);
    let mut a_data = vec![Expr::int(0); n * n];
    for i in 0..n {
        for j in 0..n {
            a_data[i + j * n] = a_rows[i][j].clone();
        }
    }
    let a_sym = SymArray::from_vec(a_data, &[n, n])?;
    let vals = match eigenvalues(&a_sym, ctx) {
        Ok(v) => v,
        Err(SymError::Cancelled) => return Err(SymError::Cancelled),
        Err(_) => return Ok(None),
    };
    let mut nodes: Vec<(Expr, usize)> = Vec::with_capacity(n);
    for (g, (v, m)) in vals.iter().enumerate() {
        for _ in 0..*m {
            nodes.push((v.clone(), g));
        }
    }
    if nodes.len() != n {
        return Ok(None);
    }

    // Divided differences of f(lam) = exp(lam * t) at nodes[0..n]
    let mut dd: Vec<Vec<Expr>> = vec![vec![Expr::int(0); n]; n];
    let mut fact = vec![Expr::int(1); n + 1];
    for k in 2..=n {
        fact[k] = try_mul(&fact[k - 1], &Expr::int(k as i64), lim)?;
    }
    for (len, fact_len) in fact.iter().enumerate().take(n) {
        for i in 0..n - len {
            ctx.check_cancel()?;
            let j = i + len;
            dd[i][j] = if nodes[i].1 == nodes[j].1 {
                let lt = try_mul(&nodes[i].0, &t, lim)?;
                let elt = elem::exp(&lt, lim)?;
                if len == 0 {
                    elt
                } else {
                    let tl = try_pow(&t, &Expr::int(len as i64), lim)?;
                    try_div(&try_mul(&tl, &elt, lim)?, fact_len, lim)?
                }
            } else {
                let num = try_sub(&dd[i + 1][j], &dd[i][j - 1], lim)?;
                let den = try_sub(&nodes[j].0, &nodes[i].0, lim)?;
                simplify_fraction(&try_div(&num, &den, lim)?, false, ctx)?
            };
        }
    }

    // P_0 = I, P_k = P_{k-1} * (A - lam_{k-1} * I)
    let mut pk: Vec<Vec<Expr>> = (0..n)
        .map(|i| (0..n).map(|j| Expr::int(i64::from(i == j))).collect())
        .collect();
    let mut acc: Vec<Vec<Expr>> = vec![vec![Expr::int(0); n]; n];
    for k in 0..n {
        ctx.check_cancel()?;
        if k > 0 {
            let mut b = a_rows.to_vec();
            for (i, row) in b.iter_mut().enumerate() {
                row[i] = try_sub(&row[i], &nodes[k - 1].0, lim)?;
            }
            pk = mat_mul_rows(&pk, &b, ctx)?;
        }
        let c = &dd[0][k];
        for i in 0..n {
            for j in 0..n {
                if !pk[i][j].is_zero() {
                    acc[i][j] = try_add(&acc[i][j], &try_mul(c, &pk[i][j], lim)?, lim)?;
                }
            }
        }
    }

    let a_is_real = a_rows.iter().all(|r| r.iter().all(|e| !has_imag_unit(e)));
    for row in &mut acc {
        for e in row.iter_mut() {
            ctx.check_cancel()?;
            let converted = if a_is_real && has_imag_unit(e) {
                let trig = complex_exp_to_trig(e, ctx, 0)?;
                arith_expand(&trig, ctx)?
            } else {
                e.clone()
            };
            *e = clean(&converted, opts, ctx)?;
        }
    }
    Ok(Some(acc))
}

fn mat_mul_rows(a: &[Vec<Expr>], b: &[Vec<Expr>], ctx: &Context) -> R<Vec<Vec<Expr>>> {
    let lim = &ctx.limits;
    let m = a.len();
    let k = b.len();
    let n = b.first().map_or(0, Vec::len);
    let mut out = vec![vec![Expr::int(0); n]; m];
    for i in 0..m {
        for j in 0..n {
            let mut s = Expr::int(0);
            for p in 0..k {
                if !a[i][p].is_zero() && !b[p][j].is_zero() {
                    s = try_add(&s, &try_mul(&a[i][p], &b[p][j], lim)?, lim)?;
                }
            }
            out[i][j] = s;
        }
    }
    Ok(out)
}

/// Solve a system of ODEs. Returns `Some(vec_of_solutions_in_dep_order)`.
fn solve_system_odes(
    eqns: &[Expr],
    info: &OdeInfo,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &mut Context,
) -> R<Option<Vec<Expr>>> {
    let var = &info.var;
    let dep_names: Vec<String> = info.deps.keys().cloned().collect();
    let m = dep_names.len();
    if m > MAX_SYS_VARS {
        return Err(invalid(&format!(
            "System of {m} dependent variables exceeds the maximum ({MAX_SYS_VARS})."
        )));
    }
    if eqns.len() != m {
        return Ok(None);
    }

    // Attempt 1: Linear constant-coefficient system (1st order or higher order reduced to state space)
    if let Some(sols) = solve_linear_const_system(eqns, info, opts, avoid, ctx)? {
        return Ok(Some(sols));
    }

    // Attempt 2: Triangular / decoupled system — repeatedly solve any equation involving only
    // one unsolved dependent variable and substitute into remaining equations.
    let mut remaining_eqs: Vec<Expr> = eqns.to_vec();
    let mut solved: BTreeMap<String, Expr> = BTreeMap::new();
    while solved.len() < m {
        ctx.check_cancel()?;
        let mut progress = false;
        for idx in 0..remaining_eqs.len() {
            let eq = &remaining_eqs[idx];
            // Substitute already-solved functions into eq
            let subbed = subst_known_funs(eq, &solved, var, ctx)?;
            let sub_info = match scan_odes(std::slice::from_ref(&subbed), Some(var)) {
                Ok(si) => si,
                Err(_) => continue,
            };
            if sub_info.deps.len() != 1 {
                continue;
            }
            let (dep, &ord) = sub_info.deps.iter().next().expect("len == 1");
            if solved.contains_key(dep) {
                continue;
            }
            if let Some(SingleSol::Explicit { mut branches, .. }) =
                solve_single_ode(&subbed, dep, var, ord, opts, avoid, ctx)?
                && branches.len() == 1
            {
                solved.insert(dep.clone(), branches.remove(0));
                remaining_eqs.remove(idx);
                progress = true;
                break;
            }
        }
        if !progress {
            return Ok(None);
        }
    }
    let mut out = Vec::with_capacity(m);
    for name in &dep_names {
        let Some(s) = solved.get(name) else {
            return Ok(None);
        };
        out.push(clean(s, opts, ctx)?);
    }
    Ok(Some(out))
}

fn subst_known_funs(
    eq: &Expr,
    solved: &BTreeMap<String, Expr>,
    var: &str,
    ctx: &Context,
) -> R<Expr> {
    if solved.is_empty() {
        return Ok(eq.clone());
    }
    // Precompute needed derivatives up to max order appearing in `eq`.
    let mut max_ord: BTreeMap<String, usize> = BTreeMap::new();
    let mut stack = vec![eq];
    while let Some(cur) = stack.pop() {
        if let Some((f, v, o)) = as_ode_diff(cur)
            && v == var
            && solved.contains_key(&f)
        {
            let e = max_ord.entry(f).or_insert(0);
            if o > *e {
                *e = o;
            }
            continue;
        }
        if let Some((f, v)) = as_dep_call(cur)
            && v == var
            && solved.contains_key(&f)
        {
            max_ord.entry(f).or_insert(0);
            continue;
        }
        stack.extend(cur.node().children());
    }
    let mut derivs: BTreeMap<(String, usize), Expr> = BTreeMap::new();
    for (f, mo) in max_ord {
        let mut d = solved[&f].clone();
        derivs.insert((f.clone(), 0), d.clone());
        for k in 1..=mo {
            d = derivative(&d, var, ctx)?;
            derivs.insert((f.clone(), k), d.clone());
        }
    }
    replace_ode_terms(
        eq,
        var,
        &|f, k| derivs.get(&(f.to_string(), k)).cloned(),
        ctx,
        0,
    )
}

/// Linear constant-coefficient system (1st or higher order):
/// reduces to state vector `X = [f_1, f_1', ..., f_1^(d1-1), f_2, ...]` of size `N = sum d_j`,
/// builds `X' = A*X + b(t)`, computes `Phi(t) = exp(t*A)`, and solves.
fn solve_linear_const_system(
    eqns: &[Expr],
    info: &OdeInfo,
    opts: &DsolveOpts,
    avoid: &mut HashSet<String>,
    ctx: &mut Context,
) -> R<Option<Vec<Expr>>> {
    let lim = ctx.limits.clone();
    let lim = &lim;
    let var = &info.var;
    let dep_names: Vec<String> = info.deps.keys().cloned().collect();
    let m = dep_names.len();
    if info.deps.values().any(|&o| o == 0) {
        return Ok(None);
    }
    let total_order: usize = info.deps.values().sum();
    if total_order > MAX_SYS_VARS {
        return Ok(None);
    }

    // Build placeholder symbols for state variables X_0..X_{N-1} and highest derivatives H_0..H_{m-1}.
    let mut state_syms: Vec<String> = Vec::with_capacity(total_order);
    let mut state_map: BTreeMap<(String, usize), String> = BTreeMap::new();
    let mut base_index: Vec<usize> = Vec::with_capacity(m);
    let mut high_syms: Vec<String> = Vec::with_capacity(m);
    let mut high_map: BTreeMap<(String, usize), String> = BTreeMap::new();

    for (j, name) in dep_names.iter().enumerate() {
        let ord = info.deps[name];
        base_index.push(state_syms.len());
        for k in 0..ord {
            let sym = fresh_sym(&format!("Zsys_x{j}_{k}_"), avoid);
            state_map.insert((name.clone(), k), sym.clone());
            state_syms.push(sym);
        }
        let hsym = fresh_sym(&format!("Zsys_h{j}_"), avoid);
        high_map.insert((name.clone(), ord), hsym.clone());
        high_syms.push(hsym);
    }

    let mut all_unk = Vec::with_capacity(m + total_order);
    all_unk.extend(high_syms.iter().cloned());
    all_unk.extend(state_syms.iter().cloned());

    // Extract M * H + K * X = f(t)
    let mut m_mat = vec![vec![Expr::int(0); m]; m];
    let mut k_mat = vec![vec![Expr::int(0); total_order]; m];
    let mut f_vec = vec![Expr::int(0); m];
    let zeros: Vec<(Expr, Expr)> = all_unk
        .iter()
        .map(|s| (Expr::sym(s), Expr::int(0)))
        .collect();

    for (i, eq_raw) in eqns.iter().enumerate() {
        let eq0 = eq_to_zero(eq_raw, ctx)?;
        let eq_s = replace_ode_terms(
            &eq0,
            var,
            &|f, k| {
                state_map
                    .get(&(f.to_string(), k))
                    .or_else(|| high_map.get(&(f.to_string(), k)))
                    .map(|s| Expr::sym(s))
            },
            ctx,
            0,
        )?;
        let ex = arith_expand(&eq_s, ctx)?;
        for (j, hs) in high_syms.iter().enumerate() {
            let d = derivative(&ex, hs, ctx)?;
            if has_any_sym(&d, &all_unk) || has_sym(&d, var) {
                return Ok(None);
            }
            m_mat[i][j] = d;
        }
        for (j, xs) in state_syms.iter().enumerate() {
            let d = derivative(&ex, xs, ctx)?;
            if has_any_sym(&d, &all_unk) || has_sym(&d, var) {
                return Ok(None);
            }
            k_mat[i][j] = d;
        }
        let c0 = subs_map(&ex, &zeros)?;
        // Verify linearity
        let mut recon = c0.clone();
        for (j, hs) in high_syms.iter().enumerate() {
            if !m_mat[i][j].is_zero() {
                recon = try_add(&recon, &try_mul(&m_mat[i][j], &Expr::sym(hs), lim)?, lim)?;
            }
        }
        for (j, xs) in state_syms.iter().enumerate() {
            if !k_mat[i][j].is_zero() {
                recon = try_add(&recon, &try_mul(&k_mat[i][j], &Expr::sym(xs), lim)?, lim)?;
            }
        }
        let diff = arith_expand(&try_sub(&ex, &recon, lim)?, ctx)?;
        if !diff.is_zero() && has_any_sym(&diff, &all_unk) {
            return Ok(None);
        }
        f_vec[i] = neg(&c0);
    }

    // Solve M * [A_high | b_high] = [-K | f] via mldivide
    let mut m_data = vec![Expr::int(0); m * m];
    for i in 0..m {
        for j in 0..m {
            m_data[i + j * m] = m_mat[i][j].clone();
        }
    }
    let m_arr = SymArray::from_vec(m_data, &[m, m])?;
    let mut rhs_data = vec![Expr::int(0); m * (total_order + 1)];
    for i in 0..m {
        for j in 0..total_order {
            rhs_data[i + j * m] = neg(&k_mat[i][j]);
        }
        rhs_data[i + total_order * m] = f_vec[i].clone();
    }
    let rhs_arr = SymArray::from_vec(rhs_data, &[m, total_order + 1])?;
    let w_before = ctx.warnings.len();
    let solved_res = linsolve::mldivide(&m_arr, &rhs_arr, ctx);
    let had_warn = ctx.warnings.len() > w_before;
    ctx.warnings.truncate(w_before);
    let Ok(ab) = solved_res else {
        return Ok(None);
    };
    if had_warn {
        return Ok(None);
    }

    // Assemble full N x N companion matrix A and N x 1 forcing vector b(t)
    let n = total_order;
    let mut a_rows = vec![vec![Expr::int(0); n]; n];
    let mut b_vec = vec![Expr::int(0); n];
    for (j, name) in dep_names.iter().enumerate() {
        let ord = info.deps[name];
        let base = base_index[j];
        for k in 0..(ord - 1) {
            a_rows[base + k][base + k + 1] = Expr::int(1);
        }
        let last = base + ord - 1;
        for (col, slot) in a_rows[last].iter_mut().enumerate() {
            *slot = clean(&ab.data[j + col * m], opts, ctx)?;
        }
        b_vec[last] = clean(&ab.data[j + n * m], opts, ctx)?;
    }

    // Compute fundamental matrix Phi(t) = exp(t * A)
    let Some(phi) = expm_t_a(&a_rows, var, opts, ctx)? else {
        return Ok(None);
    };

    // Homogeneous solution X_h(t) = Phi(t) * C
    let mut consts = Vec::with_capacity(n);
    for _ in 0..n {
        consts.push(Expr::sym(&fresh_const(avoid)));
    }
    let mut x_sol = vec![Expr::int(0); n];
    for i in 0..n {
        let mut s = Expr::int(0);
        for j in 0..n {
            if !phi[i][j].is_zero() {
                s = try_add(&s, &try_mul(&phi[i][j], &consts[j], lim)?, lim)?;
            }
        }
        x_sol[i] = s;
    }

    // Particular solution X_p(t) = Phi(t) * int( Phi(-t) * b(t) dt ) if b(t) != 0
    if b_vec.iter().any(|e| !e.is_zero()) {
        let t_sym = Expr::sym(var);
        let neg_t = neg(&t_sym);
        let mut phi_neg = vec![vec![Expr::int(0); n]; n];
        for i in 0..n {
            for j in 0..n {
                phi_neg[i][j] = subs_map(&phi[i][j], &[(t_sym.clone(), neg_t.clone())])?;
            }
        }
        let mut integral = vec![Expr::int(0); n];
        for i in 0..n {
            let mut integrand = Expr::int(0);
            for j in 0..n {
                if !phi_neg[i][j].is_zero() && !b_vec[j].is_zero() {
                    integrand =
                        try_add(&integrand, &try_mul(&phi_neg[i][j], &b_vec[j], lim)?, lim)?;
                }
            }
            let integrand = clean(&integrand, opts, ctx)?;
            if integrand.is_zero() {
                continue;
            }
            let Some(ig) = integrate_exact(&integrand, var, opts, ctx)? else {
                return Ok(None);
            };
            integral[i] = ig;
        }
        for i in 0..n {
            let mut p = Expr::int(0);
            for j in 0..n {
                if !phi[i][j].is_zero() && !integral[j].is_zero() {
                    p = try_add(&p, &try_mul(&phi[i][j], &integral[j], lim)?, lim)?;
                }
            }
            x_sol[i] = try_add(&x_sol[i], &p, lim)?;
        }
    }

    // Extract original dependent functions (at base_index[j])
    let mut out = Vec::with_capacity(m);
    for &bi in &base_index {
        out.push(clean(&x_sol[bi], opts, ctx)?);
    }
    Ok(Some(out))
}

// ---------------------------------------------------------------- initial/boundary conditions

/// Evaluate a condition expression `cond` by replacing every `f(pt)` and `D^k(f)(pt)` using
/// `sols[dep_idx]` as a function of `var`.
fn eval_condition(
    cond: &Expr,
    dep_names: &[String],
    sols: &[Expr],
    var: &str,
    ctx: &Context,
    depth: usize,
) -> R<Expr> {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    ctx.check_cancel()?;
    if let Some((fname, ord, pt)) = as_cond_eval(cond, dep_names)
        && let Some(idx) = dep_names.iter().position(|d| d == &fname)
    {
        let d_sol = derivative_n(&sols[idx], var, ord as u64, ctx)?;
        return subs_map(&d_sol, &[(Expr::sym(var), pt)]);
    }
    let next = depth + 1;
    match cond.node() {
        Node::Num(_) | Node::Sym(_) | Node::Const(_) | Node::Bool(_) => Ok(cond.clone()),
        Node::Add(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| eval_condition(c, dep_names, sols, var, ctx, next))
                .collect::<R<_>>()?;
            try_add_all(&kids, lim)
        }
        Node::Mul(v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| eval_condition(c, dep_names, sols, var, ctx, next))
                .collect::<R<_>>()?;
            try_mul_all(&kids, lim)
        }
        Node::Pow(a, b) => try_pow(
            &eval_condition(a, dep_names, sols, var, ctx, next)?,
            &eval_condition(b, dep_names, sols, var, ctx, next)?,
            lim,
        ),
        Node::Fn(f, args) => {
            let kids: Vec<Expr> = args
                .iter()
                .map(|c| eval_condition(c, dep_names, sols, var, ctx, next))
                .collect::<R<_>>()?;
            crate::simplify::apply_fn(f, &kids, lim)
        }
        Node::Rel(op, a, b) => Ok(Expr::rel(
            *op,
            &eval_condition(a, dep_names, sols, var, ctx, next)?,
            &eval_condition(b, dep_names, sols, var, ctx, next)?,
        )),
        Node::Logic(op, v) => {
            let kids: Vec<Expr> = v
                .iter()
                .map(|c| eval_condition(c, dep_names, sols, var, ctx, next))
                .collect::<R<_>>()?;
            Ok(Expr::logic(*op, kids))
        }
    }
}

/// Collect evaluation points `pt` appearing in `y(pt)` / `Dy(pt)` inside `conds`.
fn collect_cond_points(conds: &[Expr], dep_names: &[String]) -> Vec<Expr> {
    let mut pts: Vec<Expr> = Vec::new();
    for c in conds {
        let mut stack = vec![c];
        while let Some(cur) = stack.pop() {
            if let Some((_, _, pt)) = as_cond_eval(cur, dep_names) {
                if !pts.contains(&pt) {
                    pts.push(pt);
                }
                continue;
            }
            stack.extend(cur.node().children());
        }
    }
    pts
}

/// Rejects an IC-specialized branch if evaluating the original ODE at an IC point is provably nonzero
/// (e.g. `y' = sqrt(y), y(0) = 1` rejects `(t - 2)^2/4` because `y'(0) = -1 != sqrt(1)`).
fn ode_ok_at_ics(
    eqns: &[Expr],
    dep_names: &[String],
    specialized: &[Expr],
    ic_pts: &[Expr],
    var: &str,
    ctx: &Context,
) -> R<bool> {
    if eqns.is_empty() || ic_pts.is_empty() {
        return Ok(true);
    }
    for eq in eqns {
        let eq0 = eq_to_zero(eq, ctx)?;
        let Ok(ode_res) = eval_condition(&eq0, dep_names, specialized, var, ctx, 0) else {
            continue;
        };
        for pt in ic_pts {
            let Ok(v) = subs_map(&ode_res, &[(Expr::sym(var), pt.clone())]) else {
                continue;
            };
            if v.is_zero() || v.is_nan() || v.inf_sign().is_some() {
                continue;
            }
            if !crate::assume::symbols(&v).is_empty() {
                continue;
            }
            if let Ok((re, im)) = crate::convert::to_complex(&v, &ctx.limits)
                && re.is_finite()
                && im.is_finite()
                && re.hypot(im) > 1e-9
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Apply conditions to a single candidate solution tuple `sols` (length = `dep_names.len()`).
/// Returns all valid specialized solution tuples (may be 0 if inconsistent, 1, or several).
#[allow(clippy::too_many_arguments)]
fn apply_conditions_tuple(
    eqns: &[Expr],
    sols: &[Expr],
    dep_names: &[String],
    conds: &[Expr],
    consts: &[String],
    var: &str,
    opts: &DsolveOpts,
    ctx: &Context,
) -> R<Vec<Vec<Expr>>> {
    if conds.is_empty() {
        return Ok(vec![sols.to_vec()]);
    }
    let ic_pts = collect_cond_points(conds, dep_names);
    // Build algebraic equations for the constants
    let mut alg_eqs = Vec::with_capacity(conds.len());
    for c in conds {
        let eq0 = eq_to_zero(c, ctx)?;
        let ev = eval_condition(&eq0, dep_names, sols, var, ctx, 0)?;
        let ev = clean(&ev, opts, ctx)?;
        alg_eqs.push(ev);
    }

    // Constants actually present in `sols` or `alg_eqs`
    let present: Vec<String> = consts
        .iter()
        .filter(|cn| sols.iter().any(|s| has_sym(s, cn)) || alg_eqs.iter().any(|e| has_sym(e, cn)))
        .cloned()
        .collect();

    if present.is_empty() {
        // No constants (e.g. equilibrium solution): every condition must simplify to 0!
        for eq in &alg_eqs {
            if !is_zero_expr(eq, opts, ctx)? {
                return Ok(Vec::new());
            }
        }
        return Ok(vec![sols.to_vec()]);
    }

    let sopts = opts.solve_opts();
    let tuples: Vec<Vec<Expr>> = if present.len() == 1 && alg_eqs.len() == 1 {
        try_solve_expr(&alg_eqs[0], &present[0], opts, ctx)?
            .into_iter()
            .map(|r| vec![r])
            .collect()
    } else {
        match solve_system_expr(&alg_eqs, &present, &sopts, ctx) {
            Ok(Some(sys)) => sys.sols,
            Err(SymError::Cancelled) => return Err(SymError::Cancelled),
            _ => Vec::new(),
        }
    };

    let mut out = Vec::new();
    for tup in tuples {
        if tup.len() != present.len() {
            continue;
        }
        let pairs: Vec<(Expr, Expr)> = present
            .iter()
            .zip(&tup)
            .map(|(n, v)| (Expr::sym(n), v.clone()))
            .collect();
        // Verify all conditions hold (guards against spurious roots/singularities)
        let mut ok = true;
        for eq in &alg_eqs {
            let res = subs_map(eq, &pairs)?;
            if !is_zero_expr(&res, opts, ctx)? {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let mut specialized = Vec::with_capacity(sols.len());
        let mut finite = true;
        for s in sols {
            let sp = clean(&subs_map(s, &pairs)?, opts, ctx)?;
            if matches!(
                sp.node(),
                Node::Const(crate::Const::Inf | crate::Const::NaN)
            ) {
                finite = false;
                break;
            }
            specialized.push(sp);
        }
        if finite
            && ode_ok_at_ics(eqns, dep_names, &specialized, &ic_pts, var, ctx)?
            && !out.contains(&specialized)
        {
            out.push(specialized);
        }
    }
    Ok(out)
}

/// Apply conditions to an implicit equation `F(t, y(t), C1) == rhs` for single 1st-order ODEs.
fn apply_conditions_implicit(
    imp_eq: &Expr,
    dep: &str,
    conds: &[Expr],
    consts: &[String],
    var: &str,
    opts: &DsolveOpts,
    ctx: &Context,
) -> R<Vec<Expr>> {
    if conds.is_empty() {
        return Ok(vec![imp_eq.clone()]);
    }
    if conds.len() != 1 || consts.len() != 1 {
        return Ok(Vec::new());
    }
    let eq0 = eq_to_zero(&conds[0], ctx)?;
    // Expect y(pt) == val
    let dep_names = vec![dep.to_string()];
    let mut found: Option<(Expr, Expr)> = None;
    if let Node::Rel(RelOp::Eq, a, b) = conds[0].node() {
        if let Some((f, 0, pt)) = as_cond_eval(a, &dep_names)
            && f == dep
        {
            found = Some((pt, b.clone()));
        } else if let Some((f, 0, pt)) = as_cond_eval(b, &dep_names)
            && f == dep
        {
            found = Some((pt, a.clone()));
        }
    }
    let _ = eq0;
    let Some((pt, val)) = found else {
        return Ok(Vec::new());
    };
    let ycall = make_dep_deriv(dep, var, 0);
    let imp0 = eq_to_zero(imp_eq, ctx)?;
    let at_pt = subs_map(&imp0, &[(ycall, val), (Expr::sym(var), pt)])?;
    let (cs, _, _) = solve_expr(&at_pt, &consts[0], &opts.solve_opts(), ctx)?;
    let mut out = Vec::new();
    for cv in cs {
        let spec = subs_map(imp_eq, &[(Expr::sym(&consts[0]), cv)])?;
        if let Node::Rel(RelOp::Eq, l, r) = spec.node() {
            out.push(Expr::rel(
                RelOp::Eq,
                &clean(l, opts, ctx)?,
                &clean(r, opts, ctx)?,
            ));
        } else {
            out.push(spec);
        }
    }
    Ok(out)
}

/// Collect generated constant names (`C1`, `C2`, ...) that are newly added (not in `user_syms`).
fn generated_consts(user_syms: &HashSet<String>, after: &HashSet<String>) -> Vec<String> {
    let mut cs: Vec<(usize, String)> = after
        .iter()
        .filter(|s| !user_syms.contains(*s))
        .filter_map(|s| {
            s.strip_prefix('C')
                .and_then(|rest| rest.parse::<usize>().ok())
                .map(|k| (k, s.clone()))
        })
        .collect();
    cs.sort_by_key(|(k, _)| *k);
    cs.into_iter().map(|(_, s)| s).collect()
}

// ---------------------------------------------------------------- dsolve entry point

/// `dsolve(eqns [, conds] [, Name, Value])` registry entry.
pub fn dsolve_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    let ParsedDsolve {
        eqns,
        conds,
        opts,
        sf_var,
    } = parse_dsolve_args(args, ctx)?;
    let info = scan_odes(&eqns, sf_var.as_deref())?;
    let dep_names: Vec<String> = info.deps.keys().cloned().collect();
    let m = dep_names.len();

    if m > 1 && opts.implicit {
        return Err(invalid(
            "Option 'Implicit' is not supported for systems of differential equations.",
        ));
    }
    if m == 1 && nargout > 1 {
        return Err(invalid("Too many output arguments."));
    }
    if m > 1 && nargout > 1 && nargout != m {
        return Err(invalid(
            "Number of outputs must equal the number of dependent variables.",
        ));
    }

    let mut all_in = eqns.clone();
    all_in.extend(conds.iter().cloned());
    let user_syms = collect_all_symbols(&all_in);
    let mut avoid = user_syms.clone();

    if m == 1 {
        let dep = &dep_names[0];
        let ord = info.deps[dep];
        if eqns.len() != 1 {
            ctx.warnings.push(NO_SOLUTION.to_string());
            return Ok(vec![Arg::Sym(SymArray::empty(0, 1))]);
        }
        let Some(raw) = solve_single_ode(&eqns[0], dep, &info.var, ord, &opts, &mut avoid, ctx)?
        else {
            ctx.warnings.push(NO_SOLUTION.to_string());
            return Ok(vec![Arg::Sym(SymArray::empty(0, 1))]);
        };
        let consts = generated_consts(&user_syms, &avoid);

        let final_sols: Vec<Expr> = match raw {
            SingleSol::Implicit(imps) => {
                let mut acc = Vec::new();
                for imp in imps {
                    acc.extend(apply_conditions_implicit(
                        &imp, dep, &conds, &consts, &info.var, &opts, ctx,
                    )?);
                }
                acc
            }
            SingleSol::Explicit {
                branches,
                equilibria,
            } => {
                let mut acc = Vec::new();
                for b in &branches {
                    let tuples = apply_conditions_tuple(
                        &eqns,
                        std::slice::from_ref(b),
                        &dep_names,
                        &conds,
                        &consts,
                        &info.var,
                        &opts,
                        ctx,
                    )?;
                    for mut tup in tuples {
                        let s = tup.remove(0);
                        if !acc.contains(&s) {
                            acc.push(s);
                        }
                    }
                }
                // Include equilibria when conditions match them (e.g. y' = y^2, y(0) == 0 -> 0;
                // or y'' = (y')^2 equilibrium y = C1 with y(0) == 1, Dy(0) == 0 -> 1)
                if !conds.is_empty() {
                    for eq_sol in &equilibria {
                        let tuples = apply_conditions_tuple(
                            &eqns,
                            std::slice::from_ref(eq_sol),
                            &dep_names,
                            &conds,
                            &consts,
                            &info.var,
                            &opts,
                            ctx,
                        )?;
                        for mut tup in tuples {
                            let s = tup.remove(0);
                            if !acc.contains(&s) {
                                acc.push(s);
                            }
                        }
                    }
                }
                acc
            }
        };

        if final_sols.is_empty() {
            ctx.warnings.push(NO_SOLUTION.to_string());
            return Ok(vec![Arg::Sym(SymArray::empty(0, 1))]);
        }
        let arr = if final_sols.len() == 1 {
            SymArray::scalar(final_sols.into_iter().next().expect("len == 1"))
        } else {
            let n = final_sols.len();
            SymArray::from_vec(final_sols, &[n, 1])?
        };
        return Ok(vec![Arg::Sym(arr)]);
    }

    // System of ODEs (m >= 2)
    let Some(sys_sol) = solve_system_odes(&eqns, &info, &opts, &mut avoid, ctx)? else {
        ctx.warnings.push(NO_SOLUTION.to_string());
        return Ok(empty_system_out(&dep_names, nargout));
    };
    let consts = generated_consts(&user_syms, &avoid);
    let tuples = apply_conditions_tuple(
        &eqns, &sys_sol, &dep_names, &conds, &consts, &info.var, &opts, ctx,
    )?;
    if tuples.is_empty() {
        ctx.warnings.push(NO_SOLUTION.to_string());
        return Ok(empty_system_out(&dep_names, nargout));
    }
    let k = tuples.len();
    let mut cols: Vec<SymArray> = Vec::with_capacity(m);
    for j in 0..m {
        let data: Vec<Expr> = tuples.iter().map(|t| t[j].clone()).collect();
        let arr = if k == 1 {
            SymArray::scalar(data.into_iter().next().expect("k == 1"))
        } else {
            SymArray::from_vec(data, &[k, 1])?
        };
        cols.push(arr);
    }
    if nargout <= 1 {
        let fields: Vec<(String, Arg)> = dep_names
            .into_iter()
            .zip(cols.into_iter().map(Arg::Sym))
            .collect();
        Ok(vec![Arg::Struct(fields)])
    } else {
        Ok(cols.into_iter().map(Arg::Sym).collect())
    }
}

fn empty_system_out(dep_names: &[String], nargout: usize) -> Vec<Out> {
    if nargout <= 1 {
        let fields = dep_names
            .iter()
            .map(|n| (n.clone(), Arg::Sym(SymArray::empty(0, 1))))
            .collect();
        vec![Arg::Struct(fields)]
    } else {
        vec![Arg::Sym(SymArray::empty(0, 1)); dep_names.len()]
    }
}

// ---------------------------------------------------------------- odeToVectorField

/// `[V, S] = odeToVectorField(eqn1, ..., eqnN)` (doc page):
/// converts higher-order ODE(s) into a first-order vector field `V` in `Y[1], Y[2], ...` and
/// substitution column vector `S`.
pub fn ode_to_vector_field_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if nargout > 2 {
        return Err(invalid("Too many output arguments."));
    }
    let mut eqns = Vec::new();
    let mut sf_var: Option<String> = None;
    for a in args {
        let arr = to_sym(a, ctx)?;
        if sf_var.is_none()
            && let Some(sf) = SymFun::of(&arr)
            && sf.args.len() == 1
        {
            sf_var = Some(sf.args[0].to_string());
        }
        eqns.extend(arr.data.iter().cloned());
    }
    if eqns.is_empty() {
        return Err(invalid("No differential equation found."));
    }
    let info = scan_odes(&eqns, sf_var.as_deref())?;
    let dep_names: Vec<String> = info.deps.keys().cloned().collect();
    let m = dep_names.len();
    if info.deps.values().any(|&o| o == 0) {
        return Err(invalid(
            "Unable to reduce differential algebraic equations to a vector field.",
        ));
    }
    if eqns.len() != m {
        return Err(invalid(
            "The number of equations must equal the number of dependent variables.",
        ));
    }
    let total_order: usize = info.deps.values().sum();
    if total_order > 64 {
        return Err(invalid("ODE system order exceeds the maximum supported."));
    }

    let mut avoid = collect_all_symbols(&eqns);
    // Assign state variables Y[1]..Y[N] and substitution vector S[0..N]
    let mut state_map: BTreeMap<(String, usize), Expr> = BTreeMap::new();
    let mut high_map: BTreeMap<(String, usize), String> = BTreeMap::new();
    let mut high_syms: Vec<String> = Vec::with_capacity(m);
    let mut base_index: Vec<usize> = Vec::with_capacity(m);
    let mut s_vec: Vec<Expr> = Vec::with_capacity(total_order);

    let mut idx = 1usize;
    for (j, name) in dep_names.iter().enumerate() {
        let ord = info.deps[name];
        base_index.push(idx - 1);
        for k in 0..ord {
            let yk = Expr::sym(&format!("Y[{idx}]"));
            state_map.insert((name.clone(), k), yk);
            s_vec.push(make_dep_deriv(name, &info.var, k));
            idx += 1;
        }
        let hsym = fresh_sym(&format!("Zvf_h{j}_"), &mut avoid);
        high_map.insert((name.clone(), ord), hsym.clone());
        high_syms.push(hsym);
    }

    // Substitute Y[k] and H_j into every equation
    let mut eq_subbed = Vec::with_capacity(m);
    for eq_raw in &eqns {
        let eq0 = eq_to_zero(eq_raw, ctx)?;
        let rep = replace_ode_terms(
            &eq0,
            &info.var,
            &|f, k| {
                state_map
                    .get(&(f.to_string(), k))
                    .cloned()
                    .or_else(|| high_map.get(&(f.to_string(), k)).map(|s| Expr::sym(s)))
            },
            ctx,
            0,
        )?;
        eq_subbed.push(rep);
    }

    // Solve for highest derivatives H_0..H_{m-1} (fast linear path first, then general solve)
    let high_vals: Vec<Expr> = match solve_linear_unknowns(&eq_subbed, &high_syms, ctx)? {
        Some(v) => v,
        None => {
            let sopts = SolveOpts::default();
            if m == 1 {
                let (sols, _, _) = solve_expr(&eq_subbed[0], &high_syms[0], &sopts, ctx)?;
                if sols.len() != 1 {
                    return Err(invalid(
                        "Cannot solve explicitly for the highest derivative.",
                    ));
                }
                sols
            } else {
                let Some(sys) = solve_system_expr(&eq_subbed, &high_syms, &sopts, ctx)? else {
                    return Err(invalid(
                        "Cannot solve explicitly for the highest derivatives.",
                    ));
                };
                if sys.sols.len() != 1 {
                    return Err(invalid(
                        "Cannot solve explicitly for the highest derivatives.",
                    ));
                }
                sys.sols.into_iter().next().expect("len == 1")
            }
        }
    };

    // Assemble V (column vector of length total_order)
    let opts = DsolveOpts::default();
    let mut v_vec = vec![Expr::int(0); total_order];
    for (j, name) in dep_names.iter().enumerate() {
        let ord = info.deps[name];
        let base = base_index[j];
        for k in 0..(ord - 1) {
            v_vec[base + k] = Expr::sym(&format!("Y[{}]", base + k + 2));
        }
        v_vec[base + ord - 1] = clean(&high_vals[j], &opts, ctx)?;
    }

    let v_arr = SymArray::from_vec(v_vec, &[total_order, 1])?;
    if nargout <= 1 {
        return Ok(vec![Arg::Sym(v_arr)]);
    }
    let s_arr = SymArray::from_vec(s_vec, &[total_order, 1])?;
    Ok(vec![Arg::Sym(v_arr), Arg::Sym(s_arr)])
}
