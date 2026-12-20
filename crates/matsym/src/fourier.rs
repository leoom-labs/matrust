//! Stage 4 t4: `fourier` and `ifourier` with `sympref('FourierParameters', [c, s])`.
//!
//! Transform definitions (MathWorks convention, `[c, s] = ctx.prefs.fourier_parameters`,
//! default `[1, -1]`, nonzero `c`, nonzero real `s`):
//!   F(w) = c * int_{-Inf}^{Inf} f(x) * exp(i*s*w*x) dx
//!   f(x) = (|s| / (2*pi*c)) * int_{-Inf}^{Inf} F(w) * exp(-i*s*w*x) dw
//!
//! Both directions reduce to the standard `[1, -1]` integral
//!   F_0(xi) = int_{-Inf}^{Inf} g(t) * exp(-i*xi*t) dt
//! via:
//!   fourier:  F_{c,s}(w) = c * F_0(-s*w)
//!   ifourier: f_{c,s}(x) = (|s| / (2*pi*c)) * F_0(s*x)
//! with distributional scaling `dirac(k*u) = dirac(u)/|k|` and
//! `dirac(n, k*u) = dirac(n, u)/(|k| * k^n)`.

use dashu_ratio::RBig;

use crate::SymError;
use crate::array::SymArray;
use crate::assume;
use crate::convert;
use crate::diff;
use crate::elem;
use crate::eval::Context;
use crate::expr::{
    Const, Expr, Func, LogicOp, Node, RelOp, try_add, try_add_all, try_div, try_mul, try_mul_all,
    try_pow, try_sub,
};
use crate::funcs::{Arg, Out, to_sym};
use crate::integrate;
use crate::logic;
use crate::num::Number;
use crate::piecewise;
use crate::poly::{ExpandOpts, expand_expr, numden_expr};
use crate::ratfun::{self, FactorMode};
use crate::rootof;
use crate::simplify::{self, SimplifyOpts};
use crate::subs;

type R = Result<Expr, SymError>;
type O = Result<Option<Expr>, SymError>;

const MAX_POLY_DEG: usize = 20;
const MAX_DIFF_ORDER: u64 = 12;
const MAX_TRIG_POW: u64 = 6;
const MAX_EXPAND_TERMS: usize = 32;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn int(v: i64) -> Expr {
    Expr::int(v)
}

fn rat(p: i64, q: i64) -> Expr {
    Expr::rational(p, q)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Forward,
    Inverse,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Forward => "fourier",
            Mode::Inverse => "ifourier",
        }
    }

    fn opposite_name(self) -> &'static str {
        match self {
            Mode::Forward => "ifourier",
            Mode::Inverse => "fourier",
        }
    }
}

// ============================================================================
// Public registry entry points & argument handling
// ============================================================================

/// `fourier(f)`, `fourier(f, transVar)`, `fourier(f, var, transVar)`.
pub fn fourier_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    dispatch(args, Mode::Forward, ctx)
}

/// `ifourier(F)`, `ifourier(F, transVar)`, `ifourier(F, var, transVar)`.
pub fn ifourier_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    dispatch(args, Mode::Inverse, ctx)
}

/// Scalar `fourier(f, var, tvar)`.
pub fn fourier_expr(f: &Expr, var: &str, tvar: &Expr, ctx: &Context) -> R {
    eval_one(f, var, tvar, Mode::Forward, ctx)
}

/// Scalar `ifourier(F, var, tvar)`.
pub fn ifourier_expr(f: &Expr, var: &str, tvar: &Expr, ctx: &Context) -> R {
    eval_one(f, var, tvar, Mode::Inverse, ctx)
}

fn default_var(s: &SymArray, preferred: &str) -> String {
    for e in s.data.iter() {
        if ratfun::has_sym(e, preferred) {
            return preferred.to_string();
        }
    }
    if let Some(v) = subs::symvar_n(s, 1).first()
        && let Some(name) = ratfun::symbol_name(v)
    {
        return name;
    }
    preferred.to_string()
}

fn default_tvar(var: &str, mode: Mode) -> String {
    match mode {
        Mode::Forward => {
            if var == "w" {
                "v".to_string()
            } else {
                "w".to_string()
            }
        }
        Mode::Inverse => {
            if var == "x" {
                "t".to_string()
            } else {
                "x".to_string()
            }
        }
    }
}

fn dispatch(args: &[Arg], mode: Mode, ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > 3 {
        return Err(invalid("Too many input arguments."));
    }
    let c: &Context = ctx;
    let f = to_sym(&args[0], c)?;
    let preferred = match mode {
        Mode::Forward => "x",
        Mode::Inverse => "w",
    };

    let (var_arr, tvar_arr) = match args.len() {
        1 => {
            let v = default_var(&f, preferred);
            let tv = default_tvar(&v, mode);
            (
                SymArray::scalar(Expr::sym(&v)),
                SymArray::scalar(Expr::sym(&tv)),
            )
        }
        2 => {
            let v = default_var(&f, preferred);
            let tv = to_sym(&args[1], c)?;
            (SymArray::scalar(Expr::sym(&v)), tv)
        }
        3 => {
            let v = to_sym(&args[1], c)?;
            for e in v.data.iter() {
                if ratfun::symbol_name(e).is_none() {
                    return Err(invalid("Independent variable must be a symbolic variable."));
                }
            }
            let tv = to_sym(&args[2], c)?;
            (v, tv)
        }
        _ => unreachable!(),
    };

    let arrs = [&f, &var_arr, &tvar_arr];
    let mut dims: Option<Vec<usize>> = None;
    for a in &arrs {
        if !a.is_scalar() {
            match &dims {
                None => dims = Some(a.dims.clone()),
                Some(d) if *d != a.dims => {
                    return Err(invalid(
                        "Arrays have incompatible sizes for this operation.",
                    ));
                }
                _ => {}
            }
        }
    }
    let dims = dims.unwrap_or_else(|| vec![1, 1]);
    let n: usize = dims.iter().product();
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        c.check_cancel()?;
        let fi = &f.data[if f.is_scalar() { 0 } else { k }];
        let vi_expr = &var_arr.data[if var_arr.is_scalar() { 0 } else { k }];
        let tvi = &tvar_arr.data[if tvar_arr.is_scalar() { 0 } else { k }];
        let vi = ratfun::symbol_name(vi_expr)
            .ok_or_else(|| invalid("Independent variable must be a symbolic variable."))?;
        out.push(eval_one(fi, &vi, tvi, mode, c)?);
    }
    Ok(vec![Arg::Sym(SymArray::from_vec(out, &dims)?)])
}

/// Generate a fresh symbol name not appearing in any of `exprs` and not equal to `avoid`.
fn fresh_sym(base: &str, avoid: &[&str], exprs: &[&Expr]) -> String {
    let mut cand = base.to_string();
    let mut k = 0usize;
    while avoid.contains(&cand.as_str()) || exprs.iter().any(|e| ratfun::has_sym(e, &cand)) {
        k += 1;
        cand = format!("{base}{k}");
    }
    cand
}

fn eval_one(f: &Expr, var: &str, tvar: &Expr, mode: Mode, ctx: &Context) -> R {
    ctx.check_cancel()?;
    if f.is_nan() {
        return Ok(Expr::nan());
    }
    // If `tvar` is not a plain symbol (e.g., a number or compound expression like `w + 1`)
    // or collides with `var` while `f` depends on `var`, evaluate in a fresh variable and subs.
    let plain_tvar = ratfun::symbol_name(tvar);
    if let Some(ref tv_name) = plain_tvar
        && tv_name != var
        && !ratfun::has_sym(f, tv_name)
    {
        return transform_expr(f, var, tv_name, mode, ctx, 0);
    }
    let tmp = fresh_sym(
        "__ft_w",
        &[var],
        &[
            f,
            tvar,
            &ctx.prefs.fourier_parameters[0],
            &ctx.prefs.fourier_parameters[1],
        ],
    );
    let raw = transform_expr(f, var, &tmp, mode, ctx, 0)?;
    subst_sym_no_retransform(&raw, &tmp, tvar, ctx, 0)
}

/// Replace symbol `old` with `new` re-evaluating elementary/special functions without
/// re-invoking `fourier`/`ifourier` (avoids infinite recursion on unevaluated transforms
/// with compound `transVar` such as `fourier(f(x), x, w/2)`).
fn subst_sym_no_retransform(e: &Expr, old: &str, new: &Expr, ctx: &Context, depth: usize) -> R {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    ctx.check_cancel()?;
    if !ratfun::has_sym(e, old) {
        return Ok(e.clone());
    }
    let next = depth + 1;
    match e.node() {
        Node::Sym(s) if &**s == old => Ok(new.clone()),
        Node::Add(ts) => {
            let v = ts
                .iter()
                .map(|t| subst_sym_no_retransform(t, old, new, ctx, next))
                .collect::<Result<Vec<_>, _>>()?;
            try_add_all(&v, lim)
        }
        Node::Mul(fs) => {
            let v = fs
                .iter()
                .map(|f| subst_sym_no_retransform(f, old, new, ctx, next))
                .collect::<Result<Vec<_>, _>>()?;
            try_mul_all(&v, lim)
        }
        Node::Pow(b, p) => {
            let nb = subst_sym_no_retransform(b, old, new, ctx, next)?;
            let np = subst_sym_no_retransform(p, old, new, ctx, next)?;
            if np == rat(1, 2) {
                elem::sqrt_ctx(&nb, ctx)
            } else {
                try_pow(&nb, &np, lim)
            }
        }
        Node::Fn(Func::Piecewise, args) => {
            let (branches, otherwise) = piecewise::split_piecewise(args);
            let mut out_args = Vec::with_capacity(args.len());
            let mut hit_true = false;
            for (c, val) in branches {
                let cs = subst_sym_no_retransform(&c, old, new, ctx, next)?;
                match logic::decide(&cs, ctx)? {
                    Some(false) => continue,
                    Some(true) => {
                        let vs = subst_sym_no_retransform(&val, old, new, ctx, next)?;
                        if out_args.is_empty() {
                            return Ok(vs);
                        }
                        out_args.push(vs);
                        hit_true = true;
                        break;
                    }
                    None => {
                        let vs = subst_sym_no_retransform(&val, old, new, ctx, next)?;
                        out_args.push(cs);
                        out_args.push(vs);
                    }
                }
            }
            if !hit_true && let Some(ow) = otherwise {
                let ows = subst_sym_no_retransform(&ow, old, new, ctx, next)?;
                if out_args.is_empty() {
                    return Ok(ows);
                }
                out_args.push(ows);
            }
            if out_args.is_empty() {
                Ok(Expr::nan())
            } else {
                piecewise::eval_piecewise(&out_args, ctx)
            }
        }
        Node::Fn(Func::Named(n), args) if &**n == "fourier" || &**n == "ifourier" => {
            let v = args
                .iter()
                .map(|a| subst_sym_no_retransform(a, old, new, ctx, next))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Expr::func(Func::Named(n.clone()), v))
        }
        Node::Fn(f, args) => {
            let v = args
                .iter()
                .map(|a| subst_sym_no_retransform(a, old, new, ctx, next))
                .collect::<Result<Vec<_>, _>>()?;
            reapply_fn(f, &v, ctx)
        }
        Node::Rel(op, a, b) => Ok(Expr::rel(
            *op,
            &subst_sym_no_retransform(a, old, new, ctx, next)?,
            &subst_sym_no_retransform(b, old, new, ctx, next)?,
        )),
        Node::Logic(op, args) => {
            let v = args
                .iter()
                .map(|a| subst_sym_no_retransform(a, old, new, ctx, next))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Expr::logic(*op, v))
        }
        _ => Ok(e.clone()),
    }
}

// ============================================================================
// Parameter scaling: [c, s] <-> standard [1, -1]
// ============================================================================

/// Compute `e^(1/2)`, distributing over provably positive factors of products/quotients
/// so that e.g. `(2*pi)^(1/2)` cancels cleanly with `pi^(1/2)`.
fn pos_pow_half(e: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let half = rat(1, 2);
    if e.is_one() {
        return Ok(int(1));
    }
    if let Node::Mul(fs) = e.node()
        && fs.iter().all(|f| assume::is_positive(f, ctx) == Some(true))
    {
        let mut out = Vec::with_capacity(fs.len());
        for f in fs {
            out.push(pos_pow_half(f, ctx)?);
        }
        return try_mul_all(&out, lim);
    }
    if let Node::Pow(b, p) = e.node()
        && assume::is_positive(b, ctx) == Some(true)
        && let Some(n) = p.as_number()
        && n.is_real()
    {
        let p_half = try_mul(p, &half, lim)?;
        return try_pow(b, &p_half, lim);
    }
    elem::sqrt_ctx(e, ctx)
}

/// Distribute real powers over provably positive product factors so that e.g.
/// `(2*pi)^(-1/2)` cancels cleanly with `pi^(1/2)` and `2*pi`.
fn distribute_pos_pow(e: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    match e.node() {
        Node::Mul(fs) => {
            let mut out = Vec::with_capacity(fs.len());
            for f in fs {
                out.push(distribute_pos_pow(f, ctx)?);
            }
            try_mul_all(&out, lim)
        }
        Node::Pow(b, p)
            if p.as_number().is_some_and(|n| n.is_real())
                && matches!(b.node(), Node::Mul(fs) if fs.iter().all(|f| assume::is_positive(f, ctx) == Some(true))) =>
        {
            let Node::Mul(fs) = b.node() else {
                unreachable!()
            };
            let mut out = Vec::with_capacity(fs.len());
            for f in fs {
                let fp = try_pow(f, p, lim)?;
                out.push(distribute_pos_pow(&fp, ctx)?);
            }
            try_mul_all(&out, lim)
        }
        _ => Ok(e.clone()),
    }
}

/// `(alpha, prefactor)` for the active `FourierParameters = [c, s]` (MathWorks convention):
///   T[f](w) = prefactor * F_0(alpha * w)
/// Forward: alpha = -s, prefactor = c
/// Inverse: alpha =  s, prefactor = |s| / (2*pi*c)
fn mode_params(mode: Mode, ctx: &Context) -> Result<(Expr, Expr), SymError> {
    let lim = &ctx.limits;
    let c = distribute_pos_pow(&ctx.prefs.fourier_parameters[0], ctx)?;
    let s = &ctx.prefs.fourier_parameters[1];
    match mode {
        Mode::Forward => {
            let alpha = try_mul(&int(-1), s, lim)?;
            Ok((alpha, c))
        }
        Mode::Inverse => {
            let abs_s = elem::abs_ctx(s, ctx)?;
            let denom = try_mul_all(&[int(2), Expr::pi(), c], lim)?;
            let prefactor = try_div(&abs_s, &denom, lim)?;
            Ok((s.clone(), prefactor))
        }
    }
}

/// Normalize `f0(xi)` when substituting `xi -> alpha * w` (with nonzero real `alpha`),
/// applying distributional and pulse scaling identities cleanly.
fn subst_and_scale_xi(
    e: &Expr,
    xi: &str,
    alpha: &Expr,
    w: &Expr,
    ctx: &Context,
    depth: usize,
) -> R {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    ctx.check_cancel()?;
    if !ratfun::has_sym(e, xi) {
        return Ok(e.clone());
    }
    let next = depth + 1;
    let alpha_w = try_mul(alpha, w, lim)?;
    let w_name = ratfun::symbol_name(w);

    match e.node() {
        Node::Sym(s) if &**s == xi => Ok(alpha_w),
        Node::Add(ts) => {
            let mapped = ts
                .iter()
                .map(|t| subst_and_scale_xi(t, xi, alpha, w, ctx, next))
                .collect::<Result<Vec<_>, _>>()?;
            try_add_all(&mapped, lim)
        }
        Node::Mul(fs) => {
            let mapped = fs
                .iter()
                .map(|f| subst_and_scale_xi(f, xi, alpha, w, ctx, next))
                .collect::<Result<Vec<_>, _>>()?;
            try_mul_all(&mapped, lim)
        }
        Node::Pow(b, p) => {
            let nb = subst_and_scale_xi(b, xi, alpha, w, ctx, next)?;
            let np = subst_and_scale_xi(p, xi, alpha, w, ctx, next)?;
            if np == rat(1, 2) {
                elem::sqrt_ctx(&nb, ctx)
            } else {
                try_pow(&nb, &np, lim)
            }
        }
        Node::Fn(Func::Dirac, args) => {
            let (order, arg) = match args.as_slice() {
                [u] => (None, u),
                [n, u] => (Some(n), u),
                _ => return Ok(e.clone()),
            };
            let new_u = subst_and_scale_xi(arg, xi, alpha, w, ctx, next)?;
            scale_dirac_in_w(order, &new_u, w_name.as_deref(), ctx)
        }
        Node::Fn(Func::Abs, args) if args.len() == 1 => {
            let u = subst_and_scale_xi(&args[0], xi, alpha, w, ctx, next)?;
            if let Some(ref wn) = w_name
                && let Some((k, b)) = extract_linear(&u, wn, ctx)?
                && b.is_zero()
                && !k.is_one()
            {
                let abs_k = elem::abs_ctx(&k, ctx)?;
                let abs_w = elem::abs_ctx(w, ctx)?;
                return try_mul(&abs_k, &abs_w, lim);
            }
            elem::abs_ctx(&u, ctx)
        }
        Node::Fn(Func::Sign, args) if args.len() == 1 => {
            let u = subst_and_scale_xi(&args[0], xi, alpha, w, ctx, next)?;
            if let Some(ref wn) = w_name
                && let Some((k, b)) = extract_linear(&u, wn, ctx)?
                && !k.is_one()
            {
                let sgn = sign_of_nonzero_real(&k, ctx);
                if let Some(s_val) = sgn {
                    let shifted = if b.is_zero() {
                        w.clone()
                    } else {
                        try_add(w, &try_div(&b, &k, lim)?, lim)?
                    };
                    let inner = elem::sign_ctx(&shifted, ctx)?;
                    return if s_val > 0 {
                        Ok(inner)
                    } else {
                        try_mul(&int(-1), &inner, lim)
                    };
                }
            }
            elem::sign_ctx(&u, ctx)
        }
        Node::Fn(Func::Heaviside, args) if args.len() == 1 => {
            let u = subst_and_scale_xi(&args[0], xi, alpha, w, ctx, next)?;
            if let Some(ref wn) = w_name
                && let Some((k, b)) = extract_linear(&u, wn, ctx)?
                && !k.is_one()
                && let Some(s_val) = sign_of_nonzero_real(&k, ctx)
            {
                let shift = try_div(&b, &k, lim)?;
                let shifted = if s_val > 0 {
                    try_add(w, &shift, lim)?
                } else {
                    try_mul(&int(-1), &try_add(w, &shift, lim)?, lim)?
                };
                return piecewise::eval_heaviside(&shifted, ctx);
            }
            piecewise::eval_heaviside(&u, ctx)
        }
        Node::Fn(Func::RectangularPulse, args) if args.len() == 3 => {
            let a = subst_and_scale_xi(&args[0], xi, alpha, w, ctx, next)?;
            let b = subst_and_scale_xi(&args[1], xi, alpha, w, ctx, next)?;
            let u = subst_and_scale_xi(&args[2], xi, alpha, w, ctx, next)?;
            if let Some(ref wn) = w_name
                && let Some((k, d)) = extract_linear(&u, wn, ctx)?
                && !k.is_one()
            {
                let na = try_div(&try_sub(&a, &d, lim)?, &k, lim)?;
                let nb = try_div(&try_sub(&b, &d, lim)?, &k, lim)?;
                if let Some(s_val) = sign_of_nonzero_real(&k, ctx) {
                    return if s_val > 0 {
                        piecewise::eval_rectangular_pulse(&na, &nb, w, ctx)
                    } else {
                        piecewise::eval_rectangular_pulse(&nb, &na, w, ctx)
                    };
                }
                // Symmetric pulse rectangularPulse(-r, r, k*w) = rectangularPulse(-r/|k|, r/|k|, w)
                if d.is_zero() && try_add(&a, &b, lim)?.is_zero() {
                    let abs_k = elem::abs_ctx(&k, ctx)?;
                    let r = try_div(&b, &abs_k, lim)?;
                    let neg_r = try_mul(&int(-1), &r, lim)?;
                    return piecewise::eval_rectangular_pulse(&neg_r, &r, w, ctx);
                }
            }
            piecewise::eval_rectangular_pulse(&a, &b, &u, ctx)
        }
        Node::Fn(Func::TriangularPulse, args) if args.len() == 4 => {
            let a = subst_and_scale_xi(&args[0], xi, alpha, w, ctx, next)?;
            let b = subst_and_scale_xi(&args[1], xi, alpha, w, ctx, next)?;
            let c = subst_and_scale_xi(&args[2], xi, alpha, w, ctx, next)?;
            let u = subst_and_scale_xi(&args[3], xi, alpha, w, ctx, next)?;
            if let Some(ref wn) = w_name
                && let Some((k, d)) = extract_linear(&u, wn, ctx)?
                && !k.is_one()
            {
                let na = try_div(&try_sub(&a, &d, lim)?, &k, lim)?;
                let nb = try_div(&try_sub(&b, &d, lim)?, &k, lim)?;
                let nc = try_div(&try_sub(&c, &d, lim)?, &k, lim)?;
                if let Some(s_val) = sign_of_nonzero_real(&k, ctx) {
                    return if s_val > 0 {
                        piecewise::eval_triangular_pulse(&na, &nb, &nc, w, ctx)
                    } else {
                        piecewise::eval_triangular_pulse(&nc, &nb, &na, w, ctx)
                    };
                }
                if d.is_zero() && b.is_zero() && try_add(&a, &c, lim)?.is_zero() {
                    let abs_k = elem::abs_ctx(&k, ctx)?;
                    let r = try_div(&c, &abs_k, lim)?;
                    let neg_r = try_mul(&int(-1), &r, lim)?;
                    return piecewise::eval_triangular_pulse(&neg_r, &int(0), &r, w, ctx);
                }
            }
            piecewise::eval_triangular_pulse(&a, &b, &c, &u, ctx)
        }
        Node::Fn(f, args) => {
            let mapped = args
                .iter()
                .map(|a| subst_and_scale_xi(a, xi, alpha, w, ctx, next))
                .collect::<Result<Vec<_>, _>>()?;
            reapply_fn(f, &mapped, ctx)
        }
        Node::Rel(op, a, b) => {
            if matches!(op, RelOp::Eq | RelOp::Ne)
                && ((a == &Expr::sym(xi) && b.is_zero()) || (b == &Expr::sym(xi) && a.is_zero()))
                && is_nonzero_real(alpha, ctx)
            {
                return Ok(Expr::rel(*op, w, &int(0)));
            }
            Ok(Expr::rel(
                *op,
                &subst_and_scale_xi(a, xi, alpha, w, ctx, next)?,
                &subst_and_scale_xi(b, xi, alpha, w, ctx, next)?,
            ))
        }
        Node::Logic(op, args) => {
            let mapped = args
                .iter()
                .map(|a| subst_and_scale_xi(a, xi, alpha, w, ctx, next))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Expr::logic(*op, mapped))
        }
        _ => Ok(e.clone()),
    }
}

/// Normalize `dirac([n,] k*w + b)` -> `dirac([n,] w + b/k) / (|k| * k^n)` for nonzero real `k`.
fn scale_dirac_in_w(order: Option<&Expr>, u: &Expr, w_name: Option<&str>, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if let Some(wn) = w_name
        && let Some((k, b)) = extract_linear(u, wn, ctx)?
        && !k.is_one()
    {
        let shift = try_div(&b, &k, lim)?;
        let arg = try_add(&Expr::sym(wn), &shift, lim)?;
        let abs_k = elem::abs_ctx(&k, ctx)?;
        return match order {
            None => {
                let d = piecewise::eval_dirac(&[arg], ctx)?;
                try_div(&d, &abs_k, lim)
            }
            Some(n) => {
                let kn = try_pow(&k, n, lim)?;
                let denom = try_mul(&abs_k, &kn, lim)?;
                let d = piecewise::eval_dirac(&[n.clone(), arg], ctx)?;
                try_div(&d, &denom, lim)
            }
        };
    }
    match order {
        None => piecewise::eval_dirac(std::slice::from_ref(u), ctx),
        Some(n) => piecewise::eval_dirac(&[n.clone(), u.clone()], ctx),
    }
}

fn reapply_fn(f: &Func, args: &[Expr], ctx: &Context) -> R {
    match f {
        Func::Dirac => piecewise::eval_dirac(args, ctx),
        Func::Heaviside if args.len() == 1 => piecewise::eval_heaviside(&args[0], ctx),
        Func::RectangularPulse if args.len() == 3 => {
            piecewise::eval_rectangular_pulse(&args[0], &args[1], &args[2], ctx)
        }
        Func::TriangularPulse if args.len() == 4 => {
            piecewise::eval_triangular_pulse(&args[0], &args[1], &args[2], &args[3], ctx)
        }
        Func::Piecewise => piecewise::eval_piecewise(args, ctx),
        Func::Abs if args.len() == 1 => elem::abs_ctx(&args[0], ctx),
        Func::Sign if args.len() == 1 => elem::sign_ctx(&args[0], ctx),
        _ => simplify::apply_fn(f, args, &ctx.limits),
    }
}

/// Multiply `expr` by a `xi`-free constant `factor`, distributing into top-level `piecewise`
/// branches so removable-singularity continuations stay top-level `piecewise`.
fn scale_piecewise(factor: &Expr, expr: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    if factor.is_one() {
        return Ok(expr.clone());
    }
    if let Node::Fn(Func::Piecewise, args) = expr.node() {
        let (branches, otherwise) = piecewise::split_piecewise(args);
        let mut out_args = Vec::with_capacity(args.len());
        for (c, v) in branches {
            out_args.push(c);
            out_args.push(try_mul(factor, &v, lim)?);
        }
        if let Some(ow) = otherwise {
            out_args.push(try_mul(factor, &ow, lim)?);
        }
        return piecewise::eval_piecewise(&out_args, ctx);
    }
    try_mul(factor, expr, lim)
}

/// Apply active `[c, s]` scaling to a standard `[1, -1]` result `f0(xi)` -> `F_{c,s}(w)`.
fn scale_std_result(f0: &Expr, xi: &str, w: &str, mode: Mode, ctx: &Context) -> R {
    let (alpha, prefactor) = mode_params(mode, ctx)?;
    let we = Expr::sym(w);
    let scaled = subst_and_scale_xi(f0, xi, &alpha, &we, ctx, 0)?;
    let res = scale_piecewise(&prefactor, &scaled, ctx)?;
    collapse_euler(&res, ctx)
}

// ============================================================================
// Analysis helpers (linearity, complex parts, signs, assumptions)
// ============================================================================

/// Decompose `e` as `a*x + b` with `a, b` free of `x` and `a != 0`.
fn extract_linear(e: &Expr, x: &str, ctx: &Context) -> Result<Option<(Expr, Expr)>, SymError> {
    if !ratfun::has_sym(e, x) {
        return Ok(None);
    }
    let Some(cs) = ratfun::coeffs_in(e, x, ctx)? else {
        return Ok(None);
    };
    if cs.len() == 2 && !cs[1].is_zero() {
        Ok(Some((cs[1].clone(), cs[0].clone())))
    } else {
        Ok(None)
    }
}

/// Decompose `e` as `a*x^2 + b*x + c` with `a, b, c` free of `x` and `a != 0`.
fn extract_quadratic(
    e: &Expr,
    x: &str,
    ctx: &Context,
) -> Result<Option<(Expr, Expr, Expr)>, SymError> {
    if !ratfun::has_sym(e, x) {
        return Ok(None);
    }
    let Some(cs) = ratfun::coeffs_in(e, x, ctx)? else {
        return Ok(None);
    };
    if cs.len() == 3 && !cs[2].is_zero() {
        Ok(Some((cs[2].clone(), cs[1].clone(), cs[0].clone())))
    } else {
        Ok(None)
    }
}

/// Decompose `e = re + i*im` treating unassumed symbols as real (suitable for separating explicit
/// `i` factors in exponents and poles). Returns `None` if decomposition is not possible.
fn split_re_im(e: &Expr, ctx: &Context, depth: usize) -> Result<Option<(Expr, Expr)>, SymError> {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Ok(None);
    }
    match e.node() {
        Node::Num(n) => Ok(Some((
            Expr::num(Number::real(n.re.clone())),
            Expr::num(Number::real(n.im.clone())),
        ))),
        Node::Const(Const::Pi | Const::E) => Ok(Some((e.clone(), int(0)))),
        Node::Const(_) => Ok(None),
        Node::Sym(_) => {
            if assume::is_real(e, ctx) == Some(false) {
                Ok(None)
            } else {
                Ok(Some((e.clone(), int(0))))
            }
        }
        Node::Add(ts) => {
            let mut res = Vec::with_capacity(ts.len());
            let mut ims = Vec::with_capacity(ts.len());
            for t in ts {
                let Some((r, i)) = split_re_im(t, ctx, depth + 1)? else {
                    return Ok(None);
                };
                res.push(r);
                ims.push(i);
            }
            Ok(Some((try_add_all(&res, lim)?, try_add_all(&ims, lim)?)))
        }
        Node::Mul(fs) => {
            let (mut ar, mut ai) = (int(1), int(0));
            for f in fs {
                let Some((r, i)) = split_re_im(f, ctx, depth + 1)? else {
                    return Ok(None);
                };
                let nr = try_sub(&try_mul(&ar, &r, lim)?, &try_mul(&ai, &i, lim)?, lim)?;
                let ni = try_add(&try_mul(&ar, &i, lim)?, &try_mul(&ai, &r, lim)?, lim)?;
                ar = nr;
                ai = ni;
            }
            Ok(Some((ar, ai)))
        }
        Node::Pow(b, p) => {
            if let Some(n) = p.as_number().and_then(|v| v.to_ibig())
                && let Ok(k) = i64::try_from(&n)
                && (-4..=4).contains(&k)
                && let Some((br, bi)) = split_re_im(b, ctx, depth + 1)?
            {
                if bi.is_zero() {
                    return Ok(Some((try_pow(&br, p, lim)?, int(0))));
                }
                if br.is_zero() {
                    // (i * bi)^k
                    let ik = try_pow(&Expr::i(), p, lim)?;
                    let bik = try_pow(&bi, p, lim)?;
                    let prod = try_mul(&ik, &bik, lim)?;
                    return split_re_im(&prod, ctx, depth + 1);
                }
                if k == -1 {
                    let norm2 = try_add(
                        &try_pow(&br, &int(2), lim)?,
                        &try_pow(&bi, &int(2), lim)?,
                        lim,
                    )?;
                    return Ok(Some((
                        try_div(&br, &norm2, lim)?,
                        try_div(&try_mul(&int(-1), &bi, lim)?, &norm2, lim)?,
                    )));
                }
            }
            if assume::is_real(e, ctx) == Some(true) {
                Ok(Some((e.clone(), int(0))))
            } else if let Some((br, bi)) = split_re_im(b, ctx, depth + 1)?
                && let Some((pr, pi)) = split_re_im(p, ctx, depth + 1)?
                && bi.is_zero()
                && pi.is_zero()
                && assume::is_nonnegative(&br, ctx) == Some(true)
            {
                Ok(Some((try_pow(&br, &pr, lim)?, int(0))))
            } else {
                Ok(None)
            }
        }
        Node::Fn(_, _) => {
            if assume::is_real(e, ctx) == Some(true) {
                Ok(Some((e.clone(), int(0))))
            } else {
                Ok(None)
            }
        }
        _ => Ok(None),
    }
}

/// Strictly positive real part (concrete or via assumptions).
fn is_re_positive(e: &Expr, ctx: &Context) -> bool {
    if assume::is_positive(e, ctx) == Some(true) {
        return true;
    }
    if let Some(n) = e.as_number() {
        return n.re > RBig::ZERO;
    }
    if let Ok((re, _)) = convert::to_complex(e, &ctx.limits)
        && re.is_finite()
        && re > 0.0
    {
        return true;
    }
    if let Ok(Some((re, _))) = split_re_im(e, ctx, 0) {
        if assume::is_positive(&re, ctx) == Some(true) {
            return true;
        }
        if let Ok((rv, iv)) = convert::to_complex(&re, &ctx.limits)
            && iv == 0.0
            && rv.is_finite()
            && rv > 0.0
        {
            return true;
        }
    }
    false
}

/// Strictly positive real expression (no imaginary part).
fn is_strictly_positive_real(e: &Expr, ctx: &Context) -> bool {
    if assume::is_positive(e, ctx) == Some(true) {
        return true;
    }
    if let Some(n) = e.as_number() {
        return n.is_real() && n.re > RBig::ZERO;
    }
    if let Ok((re, im)) = convert::to_complex(e, &ctx.limits) {
        return im == 0.0 && re.is_finite() && re > 0.0;
    }
    false
}

/// Known sign of a nonzero real expression: `Some(1)` if > 0, `Some(-1)` if < 0, `None` otherwise.
fn sign_of_nonzero_real(e: &Expr, ctx: &Context) -> Option<i8> {
    if let Some(n) = e.as_number() {
        if !n.is_real() || n.is_zero() {
            return None;
        }
        return Some(if n.re > RBig::ZERO { 1 } else { -1 });
    }
    if assume::is_positive(e, ctx) == Some(true) {
        return Some(1);
    }
    if assume::is_negative(e, ctx) == Some(true) {
        return Some(-1);
    }
    if let Ok((re, im)) = convert::to_complex(e, &ctx.limits)
        && im == 0.0
        && re.is_finite()
        && re != 0.0
    {
        return Some(if re > 0.0 { 1 } else { -1 });
    }
    None
}

/// True if `e` is real (either provably real or an unassumed symbolic expression with no explicit
/// imaginary component). Rejects concrete complex numbers like `2i` or `1 + i`.
fn is_plausibly_real(e: &Expr, ctx: &Context) -> bool {
    if e.as_number().is_some_and(|n| !n.is_real()) {
        return false;
    }
    if assume::is_real(e, ctx) == Some(false) {
        return false;
    }
    if let Ok((_, im)) = convert::to_complex(e, &ctx.limits)
        && im != 0.0
    {
        return false;
    }
    if let Ok(Some((_, im))) = split_re_im(e, ctx, 0)
        && !im.is_zero()
    {
        return false;
    }
    true
}

/// True if `e` is provably real and nonzero.
fn is_nonzero_real(e: &Expr, ctx: &Context) -> bool {
    if sign_of_nonzero_real(e, ctx).is_some() {
        return true;
    }
    assume::is_real(e, ctx) == Some(true) && assume::is_zero(e, ctx) == Some(false)
}

/// Split `Mul` into `(x-free factor, x-dependent factor)`.
fn split_const_dep(e: &Expr, x: &str, ctx: &Context) -> Result<(Expr, Expr), SymError> {
    let lim = &ctx.limits;
    match e.node() {
        Node::Mul(fs) => {
            let mut cs = Vec::new();
            let mut ds = Vec::new();
            for f in fs {
                if !ratfun::has_sym(f, x) {
                    cs.push(f.clone());
                } else {
                    ds.push(f.clone());
                }
            }
            let c = if cs.is_empty() {
                int(1)
            } else {
                try_mul_all(&cs, lim)?
            };
            let d = if ds.is_empty() {
                int(1)
            } else {
                try_mul_all(&ds, lim)?
            };
            Ok((c, d))
        }
        _ => Ok((int(1), e.clone())),
    }
}

/// Split `exp(u + c)` -> `(exp(c), exp(u))` when `u + c` has `x`-free additive terms.
fn split_exp_const(arg: &Expr, x: &str, ctx: &Context) -> Result<(Expr, Expr), SymError> {
    let lim = &ctx.limits;
    if let Node::Add(ts) = arg.node() {
        let mut cs = Vec::new();
        let mut ds = Vec::new();
        for t in ts {
            if !ratfun::has_sym(t, x) {
                cs.push(t.clone());
            } else {
                ds.push(t.clone());
            }
        }
        if !cs.is_empty() && !ds.is_empty() {
            let c_arg = try_add_all(&cs, lim)?;
            let d_arg = try_add_all(&ds, lim)?;
            return Ok((elem::exp(&c_arg, lim)?, d_arg));
        }
    }
    Ok((int(1), arg.clone()))
}

/// Whether `(exp(u))^p == exp(p*u)` holds on the principal branch:
/// true for integer `p`, or when `u` is provably real on the transform domain (`var` real).
fn can_combine_exp_pow(u: &Expr, p: &Expr, var: &str, ctx: &Context) -> bool {
    if p.as_number().is_some_and(|x| x.is_real() && x.is_integer())
        || assume::is_integer(p, ctx) == Some(true)
    {
        return true;
    }
    let ve = Expr::sym(var);
    if assume::is_real(&ve, ctx) == Some(true) {
        return assume::is_real(u, ctx) == Some(true);
    }
    let mut sub_ctx = ctx.clone();
    if assume::assume_type(&ve, "real", true, &mut sub_ctx).is_ok() {
        return assume::is_real(u, &sub_ctx) == Some(true);
    }
    false
}

/// Combine multiple `exp(...)` factors inside a product into a single `exp(sum)`.
fn combine_exp_factors(
    fs: &[Expr],
    x: &str,
    ctx: &Context,
) -> Result<(Option<Expr>, Vec<Expr>), SymError> {
    let lim = &ctx.limits;
    let mut exp_args = Vec::new();
    let mut rest = Vec::new();
    for f in fs {
        match f.node() {
            Node::Fn(Func::Exp, a) if a.len() == 1 => exp_args.push(a[0].clone()),
            Node::Pow(b, p) => {
                if let Node::Fn(Func::Exp, a) = b.node()
                    && a.len() == 1
                    && can_combine_exp_pow(&a[0], p, x, ctx)
                {
                    exp_args.push(try_mul(&a[0], p, lim)?);
                } else {
                    rest.push(f.clone());
                }
            }
            _ => rest.push(f.clone()),
        }
    }
    if exp_args.is_empty() {
        Ok((None, rest))
    } else {
        Ok((Some(try_add_all(&exp_args, lim)?), rest))
    }
}

/// Nonnegative integer extraction for small exponents/orders.
fn as_nonneg_u64(e: &Expr) -> Option<u64> {
    let n = e.as_number()?;
    if !n.is_real() || !n.is_integer() || n.is_negative() {
        return None;
    }
    let i = n.to_ibig()?;
    u64::try_from(&i).ok()
}

/// Collapse exact Euler pairs `c*exp(i*u) + c*exp(-i*u)` -> `2*c*cos(u)` and
/// `c*exp(i*u) - c*exp(-i*u)` -> `2*i*c*sin(u)` at top-level `Add`.
fn collapse_euler(e: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let Node::Add(ts) = e.node() else {
        return Ok(e.clone());
    };
    if ts.len() < 2 || ts.len() > 16 {
        return Ok(e.clone());
    }
    // Extract (coeff, exp_arg) for each term that has a single `exp(arg)` factor.
    let mut parts: Vec<Option<(Expr, Expr)>> = Vec::with_capacity(ts.len());
    for t in ts {
        parts.push(split_single_exp_term(t, lim)?);
    }
    let mut used = vec![false; ts.len()];
    let mut out = Vec::with_capacity(ts.len());
    let mut changed = false;

    for i in 0..ts.len() {
        if used[i] {
            continue;
        }
        if let Some((ref ci, ref ai)) = parts[i]
            && let Ok(Some((re_a, im_a))) = split_re_im(ai, ctx, 0)
            && re_a.is_zero()
            && !im_a.is_zero()
        {
            let neg_ai = try_mul(&int(-1), ai, lim)?;
            let mut matched = None;
            for j in (i + 1)..ts.len() {
                if used[j] {
                    continue;
                }
                if let Some((ref cj, ref aj)) = parts[j]
                    && *aj == neg_ai
                {
                    if ci == cj {
                        matched = Some((j, true));
                        break;
                    }
                    if try_add(ci, cj, lim)?.is_zero() {
                        matched = Some((j, false));
                        break;
                    }
                }
            }
            if let Some((j, is_sum)) = matched {
                used[i] = true;
                used[j] = true;
                changed = true;
                // Normalize sign of angle u = im_a so cos(-u) -> cos(u)
                if is_sum {
                    // ci * (exp(i*u) + exp(-i*u)) = 2 * ci * cos(u)
                    let two_c = try_mul(&int(2), ci, lim)?;
                    let c_u = elem::trig(Func::Cos, &im_a, lim)?;
                    out.push(try_mul(&two_c, &c_u, lim)?);
                } else {
                    // ci * (exp(i*u) - exp(-i*u)) = 2 * i * ci * sin(u)
                    let two_ic = try_mul_all(&[int(2), Expr::i(), ci.clone()], lim)?;
                    let s_u = elem::trig(Func::Sin, &im_a, lim)?;
                    out.push(try_mul(&two_ic, &s_u, lim)?);
                }
                continue;
            }
        }
        used[i] = true;
        out.push(ts[i].clone());
    }
    if changed {
        try_add_all(&out, lim)
    } else {
        Ok(e.clone())
    }
}

fn split_single_exp_term(t: &Expr, lim: &crate::Limits) -> Result<Option<(Expr, Expr)>, SymError> {
    match t.node() {
        Node::Fn(Func::Exp, a) if a.len() == 1 => Ok(Some((int(1), a[0].clone()))),
        Node::Mul(fs) => {
            let mut exp_arg = None;
            let mut rest = Vec::new();
            for f in fs {
                if let Node::Fn(Func::Exp, a) = f.node()
                    && a.len() == 1
                    && exp_arg.is_none()
                {
                    exp_arg = Some(a[0].clone());
                } else {
                    rest.push(f.clone());
                }
            }
            let Some(arg) = exp_arg else {
                return Ok(None);
            };
            let coeff = if rest.is_empty() {
                int(1)
            } else {
                try_mul_all(&rest, lim)?
            };
            Ok(Some((coeff, arg)))
        }
        _ => Ok(None),
    }
}

// ============================================================================
// Top-level transform with operational rules & unevaluated fallback
// ============================================================================

fn transform_expr(f: &Expr, x: &str, w: &str, mode: Mode, ctx: &Context, depth: usize) -> R {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    ctx.check_cancel()?;

    if f.is_zero() {
        return Ok(int(0));
    }

    // Direct inverse cancellation: fourier(ifourier(g, w0, x), x, w) -> subs(g, w0, w)
    if let Node::Fn(Func::Named(n), args) = f.node()
        && &**n == mode.opposite_name()
        && args.len() == 3
        && args[2] == Expr::sym(x)
    {
        let mut sub_ctx = ctx.clone();
        return subs::subs_map_ctx(&args[0], &[(args[1].clone(), Expr::sym(w))], &mut sub_ctx);
    }

    // Constant in x
    if !ratfun::has_sym(f, x) {
        let xi = fresh_sym("__ft_xi", &[x, w], &[f]);
        let std_const = try_mul_all(
            &[
                int(2),
                Expr::pi(),
                f.clone(),
                Expr::func(Func::Dirac, vec![Expr::sym(&xi)]),
            ],
            lim,
        )?;
        return scale_std_result(&std_const, &xi, w, mode, ctx);
    }

    // Linearity over sums (even partial: evaluated terms simplify, unevaluated terms stay)
    if let Node::Add(ts) = f.node() {
        let mut results = Vec::with_capacity(ts.len());
        for t in ts {
            results.push(transform_expr(t, x, w, mode, ctx, depth + 1)?);
        }
        let sum = try_add_all(&results, lim)?;
        return collapse_euler(&sum, ctx);
    }

    // Factor out x-free constant from products
    let (c_part, d_part) = split_const_dep(f, x, ctx)?;
    if !c_part.is_one() {
        let inner = transform_expr(&d_part, x, w, mode, ctx, depth + 1)?;
        return try_mul(&c_part, &inner, lim);
    }

    // Try standard [1, -1] closed-form engine first
    let xi = fresh_sym("__ft_xi", &[x, w], &[f]);
    if let Some(f0) = fourier_std(f, x, &xi, ctx, depth, false)? {
        return scale_std_result(&f0, &xi, w, mode, ctx);
    }

    // Operational rules for unevaluated / abstract functions (e.g. diff(f(x), x), f(x - a), ...)
    if let Some(op_res) = try_operational_unknown(f, x, w, mode, ctx, depth)? {
        return Ok(op_res);
    }

    // Unevaluated fallback
    Ok(Expr::call(
        mode.name(),
        vec![f.clone(), Expr::sym(x), Expr::sym(w)],
    ))
}

/// Extract `(inner_expr, order_in_x, remaining_diff_vars)` from `diff(g, ...)` node.
fn parse_diff_node(f: &Expr, x: &str) -> Option<(Expr, u64, Vec<Expr>)> {
    let Node::Fn(Func::Named(n), args) = f.node() else {
        return None;
    };
    if &**n != "diff" || args.len() < 2 {
        return None;
    }
    let xe = Expr::sym(x);
    let inner = args[0].clone();
    // Form 1: diff(g, x, n) where args.len() == 3 and args[2] is a positive integer
    if args.len() == 3
        && args[1] == xe
        && let Some(k) = as_nonneg_u64(&args[2])
        && k >= 1
    {
        return Some((inner, k, Vec::new()));
    }
    // Form 2 (matsym diff.rs canonical form): diff(g, v1, v2, ...)
    let mut count = 0u64;
    let mut others = Vec::new();
    for a in &args[1..] {
        if *a == xe {
            count += 1;
        } else {
            others.push(a.clone());
        }
    }
    if count >= 1 {
        Some((inner, count, others))
    } else {
        None
    }
}

/// Operational rules for expressions containing abstract/unevaluated functions like `f(x)`:
/// - `diff(g, x, n) -> (i*alpha*w)^n * T[g](w)`
/// - `exp(i*a*x) * g(x) -> T[g](w - a/alpha)`
/// - `f(a*x + b) -> exp(i*(b/a)*alpha*w)/|a| * T[f(x)](w/a)`
fn try_operational_unknown(
    f: &Expr,
    x: &str,
    w: &str,
    mode: Mode,
    ctx: &Context,
    depth: usize,
) -> O {
    let lim = &ctx.limits;
    let (alpha, _) = mode_params(mode, ctx)?;
    let we = Expr::sym(w);

    // 1. Derivative rule: diff(g, x, n) -> (i*alpha*w)^n * T[g](w)
    if let Some((inner, order, others)) = parse_diff_node(f, x) {
        let base = if others.is_empty() {
            inner
        } else {
            let mut v = vec![inner];
            v.extend(others);
            Expr::call("diff", v)
        };
        let transformed = transform_expr(&base, x, w, mode, ctx, depth + 1)?;
        let factor = try_pow(
            &try_mul_all(&[Expr::i(), alpha, we], lim)?,
            &int(order as i64),
            lim,
        )?;
        return Ok(Some(try_mul(&factor, &transformed, lim)?));
    }

    // 2. Frequency shift on abstract product: exp(i*a*x) * g(x) -> T[g](w - a/alpha)
    if let Node::Mul(fs) = f.node()
        && let (Some(exp_arg), rest) = combine_exp_factors(fs, x, ctx)?
        && !rest.is_empty()
        && let Some((slope, intercept)) = extract_linear(&exp_arg, x, ctx)?
        && let Some((re_s, im_s)) = split_re_im(&slope, ctx, 0)?
        && re_s.is_zero()
        && !im_s.is_zero()
        && is_plausibly_real(&im_s, ctx)
    {
        let g = try_mul_all(&rest, lim)?;
        let shift_w = try_sub(&we, &try_div(&im_s, &alpha, lim)?, lim)?;
        let shifted = eval_one(&g, x, &shift_w, mode, ctx)?;
        let pref = elem::exp(&intercept, lim)?;
        return Ok(Some(try_mul(&pref, &shifted, lim)?));
    }

    // 3. Time shift / scaling on an abstract 1-arg function `h(a*x + b)`
    if let Node::Fn(Func::Named(n), args) = f.node()
        && &**n != "fourier"
        && &**n != "ifourier"
        && &**n != "diff"
        && &**n != "int"
        && args.len() == 1
        && let Some((a, b)) = extract_linear(&args[0], x, ctx)?
        && (!a.is_one() || !b.is_zero())
        && is_plausibly_real(&b, ctx)
        && (a.is_one() || is_nonzero_real(&a, ctx))
    {
        let base_fn = Expr::func(Func::Named(n.clone()), vec![Expr::sym(x)]);
        let w_scaled = if a.is_one() {
            we.clone()
        } else {
            try_div(&we, &a, lim)?
        };
        let inner = eval_one(&base_fn, x, &w_scaled, mode, ctx)?;
        let mut factors = vec![inner];
        if !b.is_zero() {
            // f(a*x + b) = f(a*(x + b/a)): shift by -b/a -> exp(i*(b/a)*alpha*w)
            let phase = try_mul_all(&[Expr::i(), try_div(&b, &a, lim)?, alpha, we], lim)?;
            factors.push(elem::exp(&phase, lim)?);
        }
        let mut res = try_mul_all(&factors, lim)?;
        if !a.is_one() {
            let abs_a = elem::abs_ctx(&a, ctx)?;
            res = try_div(&res, &abs_a, lim)?;
        }
        return Ok(Some(res));
    }

    Ok(None)
}

// ============================================================================
// Core standard [1, -1] Fourier transform: F_0(xi) = int f(x)*exp(-i*xi*x) dx
// ============================================================================

fn fourier_std(f: &Expr, x: &str, xi: &str, ctx: &Context, depth: usize, expanded: bool) -> O {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    ctx.check_cancel()?;

    let xie = Expr::sym(xi);

    if f.is_zero() {
        return Ok(Some(int(0)));
    }

    // Constant in x
    if !ratfun::has_sym(f, x) {
        let d = Expr::func(Func::Dirac, vec![xie]);
        return Ok(Some(try_mul_all(&[int(2), Expr::pi(), f.clone(), d], lim)?));
    }

    // Linearity over Add (only succeeds if every term succeeds)
    if let Node::Add(ts) = f.node() {
        let mut out = Vec::with_capacity(ts.len());
        for t in ts {
            let Some(ft) = fourier_std(t, x, xi, ctx, depth + 1, expanded)? else {
                return Ok(None);
            };
            out.push(ft);
        }
        return Ok(Some(try_add_all(&out, lim)?));
    }

    // Factor out x-free constant from Mul
    let (c_part, d_part) = split_const_dep(f, x, ctx)?;
    if !c_part.is_one() {
        let Some(fd) = fourier_std(&d_part, x, xi, ctx, depth + 1, expanded)? else {
            return Ok(None);
        };
        return Ok(Some(try_mul(&c_part, &fd, lim)?));
    }

    // Factor out x-free constant from exp(c + dep)
    if let Node::Fn(Func::Exp, a) = f.node()
        && a.len() == 1
    {
        let (c_exp, d_arg) = split_exp_const(&a[0], x, ctx)?;
        if !c_exp.is_one() {
            let d_exp = elem::exp(&d_arg, lim)?;
            let Some(fd) = fourier_std(&d_exp, x, xi, ctx, depth + 1, expanded)? else {
                return Ok(None);
            };
            return Ok(Some(try_mul(&c_exp, &fd, lim)?));
        }
    }

    // 1. Dirac sifting: dirac([n,] a*x + b) or g(x) * dirac([n,] a*x + b)
    if let Some(res) = try_dirac(f, x, xi, ctx)? {
        return Ok(Some(res));
    }

    // 2. Polynomial in x (including x^n, (a*x + b)^n)
    if let Some(res) = try_polynomial(f, x, xi, ctx)? {
        return Ok(Some(res));
    }

    // 3. Rational function P(x) / Q(x)
    if let Some(res) = try_rational(f, x, xi, ctx, depth)? {
        return Ok(Some(res));
    }

    // 4. Direct single-function table rules (including exp(u)^k)
    if let Some(res) = try_single_fn(f, x, xi, ctx, depth)? {
        return Ok(Some(res));
    }

    // 5. Frequency shift: exp(i*a*x + b) * g(x) (real a) before finite-integral fallbacks
    //    so exp(i*a*x)*rectangularPulse(x) yields 2*sin((w - a)/2)/(w - a).
    if let Some(res) = try_freq_shift(f, x, xi, ctx, depth)? {
        return Ok(Some(res));
    }

    // 6. Special products & quotients (sin(a*x)/x, sin(a*x)^2/x^2, exp(-a*x)*heaviside, pulses, piecewise)
    if let Some(res) = try_special_product(f, x, xi, ctx, depth)? {
        return Ok(Some(res));
    }

    // 7. Trig product/power rewrite to complex exponentials
    if !expanded && let Some(res) = try_trig_to_exp(f, x, xi, ctx, depth)? {
        return Ok(Some(res));
    }

    // 8. Multiplication by x^n: x^n * g(x) -> i^n * diff(F_0(xi), xi, n)
    if let Some(res) = try_mul_x_pow(f, x, xi, ctx, depth)? {
        return Ok(Some(res));
    }

    // 9. Differentiation: diff(g, x, n) -> (i*xi)^n * F_0[g](xi)
    if let Some((inner, order, others)) = parse_diff_node(f, x) {
        let base = if others.is_empty() {
            inner
        } else {
            let mut v = vec![inner];
            v.extend(others);
            Expr::call("diff", v)
        };
        if let Some(g0) = fourier_std(&base, x, xi, ctx, depth + 1, expanded)? {
            let factor = try_pow(&try_mul(&Expr::i(), &xie, lim)?, &int(order as i64), lim)?;
            return Ok(Some(try_mul(&factor, &g0, lim)?));
        }
    }

    // 10. Expand products/powers of sums once (e.g. (x + 1)*exp(-x^2), (exp(-x^2) + cos(x))*...)
    if !expanded && matches!(f.node(), Node::Mul(_) | Node::Pow(..)) && has_inner_add(f) {
        let exp_f = expand_expr(f, ExpandOpts::default(), ctx)?;
        if exp_f != *f
            && let Node::Add(ts) = exp_f.node()
            && ts.len() <= MAX_EXPAND_TERMS
        {
            return fourier_std(&exp_f, x, xi, ctx, depth + 1, true);
        }
    }

    Ok(None)
}

fn has_inner_add(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        match t.node() {
            Node::Add(_) => return true,
            Node::Mul(fs) => stack.extend(fs.iter()),
            Node::Pow(b, _) => stack.push(b),
            _ => {}
        }
    }
    false
}

// ============================================================================
// Rule 1: Dirac delta & derivatives (sifting)
// ============================================================================

fn try_dirac(f: &Expr, x: &str, xi: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);

    // Collect factors if Mul, else single slice
    let (dirac_args, rest_expr) = match f.node() {
        Node::Fn(Func::Dirac, args) => (args.as_slice(), int(1)),
        Node::Mul(fs) => {
            let mut found = None;
            let mut rest = Vec::new();
            for (idx, fac) in fs.iter().enumerate() {
                if found.is_none()
                    && let Node::Fn(Func::Dirac, args) = fac.node()
                {
                    found = Some((idx, args.as_slice()));
                } else {
                    rest.push(fac.clone());
                }
            }
            let Some((_, args)) = found else {
                return Ok(None);
            };
            let rest_e = if rest.is_empty() {
                int(1)
            } else {
                try_mul_all(&rest, lim)?
            };
            // Don't sift products of two diracs
            if has_dirac(&rest_e) {
                return Ok(None);
            }
            (args, rest_e)
        }
        _ => return Ok(None),
    };

    let (order, u) = match dirac_args {
        [u] => (0u64, u),
        [n, u] => {
            let Some(k) = as_nonneg_u64(n) else {
                return Ok(None);
            };
            if k > MAX_DIFF_ORDER {
                return Ok(None);
            }
            (k, u)
        }
        _ => return Ok(None),
    };

    let Some((a, b)) = extract_linear(u, x, ctx)? else {
        return Ok(None);
    };
    if !is_plausibly_real(&b, ctx) || (!a.is_one() && !is_nonzero_real(&a, ctx)) {
        return Ok(None);
    }

    // Root x0 = -b/a
    let x0 = try_mul(&int(-1), &try_div(&b, &a, lim)?, lim)?;

    // delta^(n)(a*x + b) = delta^(n)(x - x0) / (|a| * a^n)
    // int g(x) * delta^(n)(x - x0) * exp(-i*xi*x) dx = (-1)^n * d^n/dx^n [g(x)*exp(-i*xi*x)] |_{x=x0}
    let exp_kernel = elem::exp(
        &try_mul_all(&[int(-1), Expr::i(), xie, Expr::sym(x)], lim)?,
        lim,
    )?;
    let integrand = try_mul(&rest_expr, &exp_kernel, lim)?;
    let mut deriv = if order == 0 {
        integrand
    } else {
        diff::derivative_n(&integrand, x, order, ctx)?
    };
    if order % 2 == 1 {
        deriv = try_mul(&int(-1), &deriv, lim)?;
    }
    let mut sub_ctx = ctx.clone();
    let mut val = subs::subs_map_ctx(&deriv, &[(Expr::sym(x), x0)], &mut sub_ctx)?;
    if val.is_nan() || val.inf_sign().is_some() {
        return Ok(None);
    }
    if !a.is_one() {
        let abs_a = elem::abs_ctx(&a, ctx)?;
        let denom = if order == 0 {
            abs_a
        } else {
            try_mul(&abs_a, &try_pow(&a, &int(order as i64), lim)?, lim)?
        };
        val = try_div(&val, &denom, lim)?;
    }
    Ok(Some(val))
}

fn has_dirac(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if matches!(t.node(), Node::Fn(Func::Dirac, _)) {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

// ============================================================================
// Rule 2: Polynomials in x
// ============================================================================

fn try_polynomial(f: &Expr, x: &str, xi: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let Some(deg) = ratfun::poly_degree_bound(f, x) else {
        return Ok(None);
    };
    if deg > MAX_POLY_DEG {
        return Ok(None);
    }
    let Some(cs) = ratfun::coeffs_in(f, x, ctx)? else {
        return Ok(None);
    };
    let xie = Expr::sym(xi);
    let mut terms = Vec::new();
    for (k, c) in cs.into_iter().enumerate() {
        ctx.check_cancel()?;
        if c.is_zero() {
            continue;
        }
        // c * x^k -> c * 2*pi * i^k * dirac(k, xi)
        let d = if k == 0 {
            Expr::func(Func::Dirac, vec![xie.clone()])
        } else {
            Expr::func(Func::Dirac, vec![int(k as i64), xie.clone()])
        };
        let ik = try_pow(&Expr::i(), &int(k as i64), lim)?;
        terms.push(try_mul_all(&[c, int(2), Expr::pi(), ik, d], lim)?);
    }
    if terms.is_empty() {
        Ok(Some(int(0)))
    } else {
        Ok(Some(try_add_all(&terms, lim)?))
    }
}

// ============================================================================
// Rule 3: Rational functions P(x)/Q(x) (residues + real poles)
// ============================================================================

/// Real pole: F_0[1/(x - a)^n](xi) = exp(-i*a*xi) * (-i)^n * pi * xi^(n-1) * sign(xi) / (n-1)!
fn fourier_real_pole(a: &Expr, n: u64, xi: &str, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);
    let neg_i_n = try_pow(&try_mul(&int(-1), &Expr::i(), lim)?, &int(n as i64), lim)?;
    let fact = Expr::num(Number::from_ibig(elem::factorial_int(n - 1, ctx)?));
    let tail = if n == 1 {
        Expr::func(Func::Sign, vec![xie.clone()])
    } else if n == 2 {
        // xi * sign(xi) = abs(xi)
        Expr::func(Func::Abs, vec![xie.clone()])
    } else {
        try_mul(
            &try_pow(&xie, &int((n - 1) as i64), lim)?,
            &Expr::func(Func::Sign, vec![xie.clone()]),
            lim,
        )?
    };
    let mut res = try_div(&try_mul_all(&[neg_i_n, Expr::pi(), tail], lim)?, &fact, lim)?;
    if !a.is_zero() {
        let phase = elem::exp(
            &try_mul_all(&[int(-1), Expr::i(), a.clone(), xie], lim)?,
            lim,
        )?;
        res = try_mul(&phase, &res, lim)?;
    }
    Ok(res)
}

fn try_rational(f: &Expr, x: &str, xi: &str, ctx: &Context, _depth: usize) -> O {
    let lim = &ctx.limits;

    // Check direct unexpanded power form `c / (u*x + v)^n` first (before numden expands the power
    // into a complex polynomial that rational-only factor() cannot split).
    if let Some(res) = try_unexpanded_linear_power(f, x, xi, ctx)? {
        return Ok(Some(res));
    }

    let (num, den) = numden_expr(f, ctx)?;
    if !ratfun::has_sym(&den, x) {
        return Ok(None);
    }
    let Some(num_deg) = ratfun::poly_degree_bound(&num, x) else {
        return Ok(None);
    };
    let Some(den_deg) = ratfun::poly_degree_bound(&den, x) else {
        return Ok(None);
    };
    if num_deg > MAX_POLY_DEG || den_deg > MAX_POLY_DEG {
        return Ok(None);
    }
    let (Some(_), Some(_)) = (
        ratfun::coeffs_in(&num, x, ctx)?,
        ratfun::coeffs_in(&den, x, ctx)?,
    ) else {
        return Ok(None);
    };

    // Polynomial division: num/den = q + r/den
    let (q, r) = ratfun::quorem_expr(&num, &den, Some(x), ctx)?;
    let mut total_terms = Vec::new();
    if !q.is_zero() {
        let Some(fq) = try_polynomial(&q, x, xi, ctx)? else {
            return Ok(None);
        };
        total_terms.push(fq);
    }
    if r.is_zero() {
        return Ok(Some(if total_terms.is_empty() {
            int(0)
        } else {
            try_add_all(&total_terms, lim)?
        }));
    }

    let proper = try_div(&r, &den, lim)?;

    // Fast path for clean 1/(x^2 + a^2) and x/(x^2 + a^2) and 1/(a +/- i*x)^n
    if let Some(fast) = try_rational_fast(&r, &den, x, xi, ctx)? {
        total_terms.push(fast);
        return Ok(Some(try_add_all(&total_terms, lim)?));
    }

    // General proper rational via full partial fraction decomposition (never propagate partfrac error)
    let pf = match ratfun::partfrac_expr(&proper, x, FactorMode::Full, ctx) {
        Ok(pf) => pf,
        Err(_) => return Ok(None),
    };
    if has_root_obj(&pf) {
        return Ok(None);
    }

    let pf_terms: Vec<Expr> = match pf.node() {
        Node::Add(ts) => ts.clone(),
        _ => vec![pf],
    };

    let xie = Expr::sym(xi);
    let mut real_terms = Vec::new();
    let mut uhp_terms = Vec::new(); // Im(p) > 0 -> contributes for xi < 0
    let mut lhp_terms = Vec::new(); // Im(p) < 0 -> contributes for xi > 0

    for term in &pf_terms {
        ctx.check_cancel()?;
        let Some((coeff, pole, order)) = parse_pf_term(term, x, ctx)? else {
            return Ok(None);
        };
        let Some((_, im)) = split_re_im(&pole, ctx, 0)? else {
            return Ok(None);
        };

        if im.is_zero() || assume::is_zero(&im, ctx) == Some(true) {
            if !is_plausibly_real(&pole, ctx) {
                return Ok(None);
            }
            let rp = fourier_real_pole(&pole, order, xi, ctx)?;
            real_terms.push(try_mul(&coeff, &rp, lim)?);
            continue;
        }

        // Residue of coeff / (x - pole)^order * exp(-i*xi*x) at x = pole:
        // = coeff * (-i*xi)^(order - 1) / (order - 1)! * exp(-i*xi*pole)
        let fact = Expr::num(Number::from_ibig(elem::factorial_int(order - 1, ctx)?));
        let pow_term = if order == 1 {
            int(1)
        } else {
            try_pow(
                &try_mul_all(&[int(-1), Expr::i(), xie.clone()], lim)?,
                &int((order - 1) as i64),
                lim,
            )?
        };
        let exp_arg = try_mul_all(&[int(-1), Expr::i(), xie.clone(), pole.clone()], lim)?;
        let exp_term = elem::exp(&exp_arg, lim)?;
        let residue = try_div(&try_mul_all(&[coeff, pow_term, exp_term], lim)?, &fact, lim)?;

        if is_strictly_positive_real(&im, ctx) {
            // UHP (Im(p) > 0): +2*pi*i * Res for xi < 0
            let contrib = try_mul_all(&[int(2), Expr::pi(), Expr::i(), residue], lim)?;
            uhp_terms.push(contrib);
        } else if is_strictly_positive_real(&try_mul(&int(-1), &im, lim)?, ctx) {
            // LHP (Im(p) < 0): -2*pi*i * Res for xi > 0
            let contrib = try_mul_all(&[int(-2), Expr::pi(), Expr::i(), residue], lim)?;
            lhp_terms.push(contrib);
        } else {
            return Ok(None);
        }
    }

    let pos_branch = if lhp_terms.is_empty() {
        int(0)
    } else {
        simplify_branch(&try_add_all(&lhp_terms, lim)?, ctx)?
    };
    let neg_branch = if uhp_terms.is_empty() {
        int(0)
    } else {
        simplify_branch(&try_add_all(&uhp_terms, lim)?, ctx)?
    };

    let combined = combine_half_plane_branches(&pos_branch, &neg_branch, xi, ctx)?;
    if !combined.is_zero() {
        total_terms.push(combined);
    }
    total_terms.extend(real_terms);

    if total_terms.is_empty() {
        Ok(Some(int(0)))
    } else {
        Ok(Some(try_add_all(&total_terms, lim)?))
    }
}

fn has_root_obj(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if rootof::as_root(t).is_some() {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

/// Fast path for common denominators `c / (a + i*x)^n`, `c / (a - i*x)^n`, `c / (x^2 + a^2)`,
/// `c*x / (x^2 + a^2)` to produce crisp canonical forms directly.
fn try_rational_fast(r: &Expr, den: &Expr, x: &str, xi: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);

    // Case A: linear power denominator (u*x + v)^n with constant r
    if !ratfun::has_sym(r, x) {
        let (base, order) = match den.node() {
            Node::Pow(b, p) => match as_nonneg_u64(p) {
                Some(k) if (1..=MAX_DIFF_ORDER).contains(&k) => (b.clone(), k),
                _ => (den.clone(), 1),
            },
            _ => (den.clone(), 1),
        };
        if let Some((u, v)) = extract_linear(&base, x, ctx)? {
            // base = u*(x + v/u) -> pole at p = -v/u, coeff = r / u^order
            let pole = try_mul(&int(-1), &try_div(&v, &u, lim)?, lim)?;
            let u_pow = try_pow(&u, &int(order as i64), lim)?;
            let coeff = try_div(r, &u_pow, lim)?;
            if let Some((_, im)) = split_re_im(&pole, ctx, 0)? {
                if im.is_zero() || assume::is_zero(&im, ctx) == Some(true) {
                    if is_plausibly_real(&pole, ctx) {
                        let rp = fourier_real_pole(&pole, order, xi, ctx)?;
                        return Ok(Some(try_mul(&coeff, &rp, lim)?));
                    }
                } else {
                    let fact = Expr::num(Number::from_ibig(elem::factorial_int(order - 1, ctx)?));
                    let pow_term = if order == 1 {
                        int(1)
                    } else {
                        try_pow(
                            &try_mul_all(&[int(-1), Expr::i(), xie.clone()], lim)?,
                            &int((order - 1) as i64),
                            lim,
                        )?
                    };
                    let exp_arg = try_mul_all(&[int(-1), Expr::i(), xie.clone(), pole], lim)?;
                    let exp_term = elem::exp(&exp_arg, lim)?;
                    let residue =
                        try_div(&try_mul_all(&[coeff, pow_term, exp_term], lim)?, &fact, lim)?;
                    if is_strictly_positive_real(&im, ctx) {
                        let h = Expr::func(Func::Heaviside, vec![try_mul(&int(-1), &xie, lim)?]);
                        return Ok(Some(try_mul_all(
                            &[int(2), Expr::pi(), Expr::i(), residue, h],
                            lim,
                        )?));
                    }
                    if is_strictly_positive_real(&try_mul(&int(-1), &im, lim)?, ctx) {
                        let h = Expr::func(Func::Heaviside, vec![xie]);
                        return Ok(Some(try_mul_all(
                            &[int(-2), Expr::pi(), Expr::i(), residue, h],
                            lim,
                        )?));
                    }
                }
            }
        }
    }

    // Case B: (c0 + c1*x) / (x^2 + a^2) with a > 0 (or k*(x^2 + d) with d > 0)
    if let Some((qa, qb, qc)) = extract_quadratic(den, x, ctx)?
        && qb.is_zero()
    {
        let d = try_div(&qc, &qa, lim)?; // x^2 + d
        if is_strictly_positive_real(&d, ctx) {
            let a = pos_pow_half(&d, ctx)?;
            let Some(rcs) = ratfun::coeffs_in(r, x, ctx)? else {
                return Ok(None);
            };
            if rcs.len() <= 2 {
                let c0 = rcs.first().cloned().unwrap_or_else(|| int(0));
                let c1 = rcs.get(1).cloned().unwrap_or_else(|| int(0));
                let abs_xi = Expr::func(Func::Abs, vec![xie.clone()]);
                let decay = elem::exp(&try_mul_all(&[int(-1), a.clone(), abs_xi], lim)?, lim)?;
                let mut parts = Vec::new();
                if !c0.is_zero() {
                    // c0 / (qa * (x^2 + a^2)) -> (c0/qa) * pi * exp(-a*|xi|) / a
                    let t0 = try_div(
                        &try_mul_all(&[c0, Expr::pi(), decay.clone()], lim)?,
                        &try_mul(&qa, &a, lim)?,
                        lim,
                    )?;
                    parts.push(t0);
                }
                if !c1.is_zero() {
                    // c1 * x / (qa * (x^2 + a^2)) -> (c1/qa) * (-i * pi * sign(xi) * exp(-a*|xi|))
                    let sgn = Expr::func(Func::Sign, vec![xie]);
                    let t1 = try_div(
                        &try_mul_all(&[int(-1), Expr::i(), c1, Expr::pi(), sgn, decay], lim)?,
                        &qa,
                        lim,
                    )?;
                    parts.push(t1);
                }
                if !parts.is_empty() {
                    return Ok(Some(try_add_all(&parts, lim)?));
                }
            }
        }
    }

    Ok(None)
}

/// Transform a single unexpanded linear power `c / (u*x + v)^n` directly.
fn try_unexpanded_linear_power(f: &Expr, x: &str, xi: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);
    let Some((coeff, pole, order)) = parse_pf_term(f, x, ctx)? else {
        return Ok(None);
    };
    let Some((_, im)) = split_re_im(&pole, ctx, 0)? else {
        return Ok(None);
    };
    if im.is_zero() || assume::is_zero(&im, ctx) == Some(true) {
        if is_plausibly_real(&pole, ctx) {
            let rp = fourier_real_pole(&pole, order, xi, ctx)?;
            return Ok(Some(try_mul(&coeff, &rp, lim)?));
        }
        return Ok(None);
    }
    let fact = Expr::num(Number::from_ibig(elem::factorial_int(order - 1, ctx)?));
    let pow_term = if order == 1 {
        int(1)
    } else {
        try_pow(
            &try_mul_all(&[int(-1), Expr::i(), xie.clone()], lim)?,
            &int((order - 1) as i64),
            lim,
        )?
    };
    let exp_arg = try_mul_all(&[int(-1), Expr::i(), xie.clone(), pole], lim)?;
    let exp_term = elem::exp(&exp_arg, lim)?;
    let residue = try_div(&try_mul_all(&[coeff, pow_term, exp_term], lim)?, &fact, lim)?;
    if is_strictly_positive_real(&im, ctx) {
        let h = Expr::func(Func::Heaviside, vec![try_mul(&int(-1), &xie, lim)?]);
        return Ok(Some(try_mul_all(
            &[int(2), Expr::pi(), Expr::i(), residue, h],
            lim,
        )?));
    }
    if is_strictly_positive_real(&try_mul(&int(-1), &im, lim)?, ctx) {
        let h = Expr::func(Func::Heaviside, vec![xie]);
        return Ok(Some(try_mul_all(
            &[int(-2), Expr::pi(), Expr::i(), residue, h],
            lim,
        )?));
    }
    Ok(None)
}

/// Parse a partial fraction term `c / (u*x + v)^m` directly from `Pow`/`Mul` without expanding
/// `(u*x + v)^m` into a polynomial. Returns `(coeff_normalized, pole, m)` where
/// `term = coeff_normalized / (x - pole)^m`.
fn parse_pf_term(
    term: &Expr,
    x: &str,
    ctx: &Context,
) -> Result<Option<(Expr, Expr, u64)>, SymError> {
    let lim = &ctx.limits;
    let (c_part, d_part) = split_const_dep(term, x, ctx)?;
    let (base, order) = match d_part.node() {
        Node::Pow(b, p) => {
            let Some(n) = p.as_number().and_then(|v| v.to_ibig()) else {
                return Ok(None);
            };
            let Ok(k) = i64::try_from(&n) else {
                return Ok(None);
            };
            if k >= 0 || (-k as u64) > MAX_DIFF_ORDER {
                return Ok(None);
            }
            (b.clone(), (-k) as u64)
        }
        _ => return Ok(None),
    };
    let Some((u, v)) = extract_linear(&base, x, ctx)? else {
        return Ok(None);
    };
    let pole = try_mul(&int(-1), &try_div(&v, &u, lim)?, lim)?;
    let u_pow = try_pow(&u, &int(order as i64), lim)?;
    let coeff = try_div(&c_part, &u_pow, lim)?;
    Ok(Some((coeff, pole, order)))
}

fn simplify_branch(e: &Expr, ctx: &Context) -> R {
    let mut sub_ctx = ctx.clone();
    let opts = SimplifyOpts {
        steps: 1,
        ..SimplifyOpts::default()
    };
    let s = simplify::simplify_expr(e, &opts, &sub_ctx)?;
    let _ = &mut sub_ctx;
    Ok(s)
}

/// Combine `pos_branch` (for `xi > 0`) and `neg_branch` (for `xi < 0`), collapsing symmetric
/// even/odd branches to `abs(xi)` / `sign(xi)` when possible.
fn combine_half_plane_branches(pos_branch: &Expr, neg_branch: &Expr, xi: &str, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);
    if pos_branch.is_zero() && neg_branch.is_zero() {
        return Ok(int(0));
    }
    if neg_branch.is_zero() {
        let h = Expr::func(Func::Heaviside, vec![xie]);
        return try_mul(pos_branch, &h, lim);
    }
    if pos_branch.is_zero() {
        let h = Expr::func(Func::Heaviside, vec![try_mul(&int(-1), &xie, lim)?]);
        return try_mul(neg_branch, &h, lim);
    }
    // Check if neg_branch == pos_branch(-xi) (even) or neg_branch == -pos_branch(-xi) (odd)
    let mut sub_ctx = ctx.clone();
    let pos_neg_xi = subs::subs_map_ctx(
        pos_branch,
        &[(xie.clone(), try_mul(&int(-1), &xie, lim)?)],
        &mut sub_ctx,
    )?;
    let diff_even = simplify::simplify_expr(
        &try_sub(neg_branch, &pos_neg_xi, lim)?,
        &SimplifyOpts::default(),
        ctx,
    )?;
    if diff_even.is_zero() {
        let abs_xi = Expr::func(Func::Abs, vec![xie.clone()]);
        return subs::subs_map_ctx(pos_branch, &[(xie, abs_xi)], &mut sub_ctx);
    }
    let diff_odd = simplify::simplify_expr(
        &try_add(neg_branch, &pos_neg_xi, lim)?,
        &SimplifyOpts::default(),
        ctx,
    )?;
    if diff_odd.is_zero() {
        let abs_xi = Expr::func(Func::Abs, vec![xie.clone()]);
        let sgn_xi = Expr::func(Func::Sign, vec![xie.clone()]);
        let pos_abs = subs::subs_map_ctx(pos_branch, &[(xie, abs_xi)], &mut sub_ctx)?;
        return try_mul(&sgn_xi, &pos_abs, lim);
    }
    let h_pos = Expr::func(Func::Heaviside, vec![xie.clone()]);
    let h_neg = Expr::func(Func::Heaviside, vec![try_mul(&int(-1), &xie, lim)?]);
    try_add(
        &try_mul(pos_branch, &h_pos, lim)?,
        &try_mul(neg_branch, &h_neg, lim)?,
        lim,
    )
}

// ============================================================================
// Rule 4: Single-function table (exp, cos, sin, heaviside, sign, abs, sinc, pulses, piecewise)
// ============================================================================

fn try_single_fn(f: &Expr, x: &str, xi: &str, ctx: &Context, depth: usize) -> O {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);

    // Handle `exp(u)^k` -> `exp(k*u)` (produced when expanding `(exp(i*x) + exp(-i*x))^n`).
    if let Node::Pow(b, p) = f.node()
        && let Node::Fn(Func::Exp, args) = b.node()
        && args.len() == 1
        && !ratfun::has_sym(p, x)
        && can_combine_exp_pow(&args[0], p, x, ctx)
    {
        let combined = try_mul(&args[0], p, lim)?;
        return try_exp_fn(&combined, x, xi, ctx);
    }

    let Node::Fn(func, args) = f.node() else {
        return Ok(None);
    };

    match func {
        Func::Exp if args.len() == 1 => try_exp_fn(&args[0], x, xi, ctx),
        Func::Cos if args.len() == 1 => {
            let Some((a, b)) = extract_linear(&args[0], x, ctx)? else {
                return Ok(None);
            };
            if !is_plausibly_real(&a, ctx) {
                return Ok(None);
            }
            // cos(a*x + b) -> pi * (exp(i*b)*dirac(xi - a) + exp(-i*b)*dirac(xi + a))
            let d_minus = Expr::func(Func::Dirac, vec![try_sub(&xie, &a, lim)?]);
            let d_plus = Expr::func(Func::Dirac, vec![try_add(&xie, &a, lim)?]);
            let (t1, t2) = if b.is_zero() {
                (d_minus, d_plus)
            } else {
                let ib = try_mul(&Expr::i(), &b, lim)?;
                let e_pos = elem::exp(&ib, lim)?;
                let e_neg = elem::exp(&try_mul(&int(-1), &ib, lim)?, lim)?;
                (
                    try_mul(&e_pos, &d_minus, lim)?,
                    try_mul(&e_neg, &d_plus, lim)?,
                )
            };
            Ok(Some(try_mul(&Expr::pi(), &try_add(&t1, &t2, lim)?, lim)?))
        }
        Func::Sin if args.len() == 1 => {
            let Some((a, b)) = extract_linear(&args[0], x, ctx)? else {
                return Ok(None);
            };
            if !is_plausibly_real(&a, ctx) {
                return Ok(None);
            }
            // sin(a*x + b) -> i*pi * (exp(-i*b)*dirac(xi + a) - exp(i*b)*dirac(xi - a))
            let d_plus = Expr::func(Func::Dirac, vec![try_add(&xie, &a, lim)?]);
            let d_minus = Expr::func(Func::Dirac, vec![try_sub(&xie, &a, lim)?]);
            let (t1, t2) = if b.is_zero() {
                (d_plus, d_minus)
            } else {
                let ib = try_mul(&Expr::i(), &b, lim)?;
                let e_pos = elem::exp(&ib, lim)?;
                let e_neg = elem::exp(&try_mul(&int(-1), &ib, lim)?, lim)?;
                (
                    try_mul(&e_neg, &d_plus, lim)?,
                    try_mul(&e_pos, &d_minus, lim)?,
                )
            };
            Ok(Some(try_mul_all(
                &[Expr::i(), Expr::pi(), try_sub(&t1, &t2, lim)?],
                lim,
            )?))
        }
        Func::Heaviside if args.len() == 1 => {
            let Some((a, b)) = extract_linear(&args[0], x, ctx)? else {
                return Ok(None);
            };
            let Some(sgn) = sign_of_nonzero_real(&a, ctx) else {
                return Ok(None);
            };
            if !is_plausibly_real(&b, ctx) {
                return Ok(None);
            }
            // heaviside(a*x + b): for a > 0 -> pi*dirac(xi) - i*exp(i*(b/a)*xi)/xi
            //                     for a < 0 -> pi*dirac(xi) + i*exp(i*(b/a)*xi)/xi
            let d_term = try_mul(
                &Expr::pi(),
                &Expr::func(Func::Dirac, vec![xie.clone()]),
                lim,
            )?;
            let phase = if b.is_zero() {
                int(1)
            } else {
                elem::exp(
                    &try_mul_all(&[Expr::i(), try_div(&b, &a, lim)?, xie.clone()], lim)?,
                    lim,
                )?
            };
            let i_over_xi = try_div(&try_mul(&Expr::i(), &phase, lim)?, &xie, lim)?;
            let res = if sgn > 0 {
                try_sub(&d_term, &i_over_xi, lim)?
            } else {
                try_add(&d_term, &i_over_xi, lim)?
            };
            Ok(Some(res))
        }
        Func::Sign if args.len() == 1 => {
            let Some((a, b)) = extract_linear(&args[0], x, ctx)? else {
                return Ok(None);
            };
            let Some(sgn) = sign_of_nonzero_real(&a, ctx) else {
                return Ok(None);
            };
            if !is_plausibly_real(&b, ctx) {
                return Ok(None);
            }
            // sign(a*x + b) = sgn * sign(x + b/a) -> sgn * (-2*i/xi) * exp(i*(b/a)*xi)
            let coeff = int(if sgn > 0 { -2 } else { 2 });
            let base = try_div(&try_mul(&coeff, &Expr::i(), lim)?, &xie, lim)?;
            let res = if b.is_zero() {
                base
            } else {
                let phase = elem::exp(
                    &try_mul_all(&[Expr::i(), try_div(&b, &a, lim)?, xie], lim)?,
                    lim,
                )?;
                try_mul(&phase, &base, lim)?
            };
            Ok(Some(res))
        }
        Func::Abs if args.len() == 1 => {
            let Some((a, b)) = extract_linear(&args[0], x, ctx)? else {
                return Ok(None);
            };
            if !is_plausibly_real(&b, ctx) || (!a.is_one() && !is_nonzero_real(&a, ctx)) {
                return Ok(None);
            }
            // abs(a*x + b) = |a| * abs(x + b/a) -> -2*|a|/xi^2 * exp(i*(b/a)*xi)
            let abs_a = elem::abs_ctx(&a, ctx)?;
            let base = try_div(
                &try_mul(&int(-2), &abs_a, lim)?,
                &try_pow(&xie, &int(2), lim)?,
                lim,
            )?;
            let res = if b.is_zero() {
                base
            } else {
                let phase = elem::exp(
                    &try_mul_all(&[Expr::i(), try_div(&b, &a, lim)?, xie], lim)?,
                    lim,
                )?;
                try_mul(&phase, &base, lim)?
            };
            Ok(Some(res))
        }
        Func::Named(n) if &**n == "sinc" && args.len() == 1 => {
            let Some((a, b)) = extract_linear(&args[0], x, ctx)? else {
                return Ok(None);
            };
            if !is_plausibly_real(&b, ctx) || (!a.is_one() && !is_nonzero_real(&a, ctx)) {
                return Ok(None);
            }
            // MATLAB sinc(x) = sin(pi*x)/(pi*x) -> rectangularPulse(-pi, pi, xi)
            // sinc(a*x + b) -> exp(i*(b/a)*xi) / |a| * rectangularPulse(-pi*|a|, pi*|a|, xi)
            let abs_a = elem::abs_ctx(&a, ctx)?;
            let hi = try_mul(&Expr::pi(), &abs_a, lim)?;
            let lo = try_mul(&int(-1), &hi, lim)?;
            let pulse = piecewise::eval_rectangular_pulse(&lo, &hi, &xie, ctx)?;
            let mut res = try_div(&pulse, &abs_a, lim)?;
            if !b.is_zero() {
                let phase = elem::exp(
                    &try_mul_all(&[Expr::i(), try_div(&b, &a, lim)?, xie], lim)?,
                    lim,
                )?;
                res = try_mul(&phase, &res, lim)?;
            }
            Ok(Some(res))
        }
        Func::RectangularPulse if args.len() == 3 => {
            try_rectangular_pulse(&args[0], &args[1], &args[2], x, xi, ctx)
        }
        Func::TriangularPulse if args.len() == 4 => {
            try_triangular_pulse(&args[0], &args[1], &args[2], &args[3], x, xi, ctx)
        }
        Func::Piecewise => try_piecewise(args, &int(1), x, xi, ctx, depth),
        _ => Ok(None),
    }
}

/// Fourier transform of `exp(arg)` for:
/// - linear imaginary exponent `exp(i*a*x + b)`
/// - quadratic Gaussian `exp(-a*x^2 + b*x + c)` with `Re(a) > 0`
/// - two-sided exponential `exp(-a*abs(k*x + d) + b)` with `Re(a) > 0`
fn try_exp_fn(arg: &Expr, x: &str, xi: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);

    // 1. Complex exponential: exp(i*a*x + b)
    if let Some((slope, intercept)) = extract_linear(arg, x, ctx)?
        && let Some((re_s, im_s)) = split_re_im(&slope, ctx, 0)?
        && re_s.is_zero()
        && !im_s.is_zero()
        && is_plausibly_real(&im_s, ctx)
    {
        let d = Expr::func(Func::Dirac, vec![try_sub(&xie, &im_s, lim)?]);
        let mut res = try_mul_all(&[int(2), Expr::pi(), d], lim)?;
        if !intercept.is_zero() {
            res = try_mul(&elem::exp(&intercept, lim)?, &res, lim)?;
        }
        return Ok(Some(res));
    }

    // 2. Gaussian: exp(-a*x^2 + b*x + c) with Re(a) > 0
    if let Some((qa, qb, qc)) = extract_quadratic(arg, x, ctx)? {
        let a = try_mul(&int(-1), &qa, lim)?; // coefficient of -x^2
        if is_re_positive(&a, ctx) {
            // sqrt(pi / a) * exp(c + (b - i*xi)^2 / (4*a))
            let sqrt_pi_over_a = if is_strictly_positive_real(&a, ctx) {
                try_div(
                    &try_pow(&Expr::pi(), &rat(1, 2), lim)?,
                    &pos_pow_half(&a, ctx)?,
                    lim,
                )?
            } else {
                elem::sqrt_ctx(&try_div(&Expr::pi(), &a, lim)?, ctx)?
            };
            let four_a = try_mul(&int(4), &a, lim)?;
            let exp_arg = if qb.is_zero() {
                let quad_xi = try_div(
                    &try_mul(&int(-1), &try_pow(&xie, &int(2), lim)?, lim)?,
                    &four_a,
                    lim,
                )?;
                if qc.is_zero() {
                    quad_xi
                } else {
                    try_add(&qc, &quad_xi, lim)?
                }
            } else {
                let b_minus_ixi = try_sub(&qb, &try_mul(&Expr::i(), &xie, lim)?, lim)?;
                let sq = try_div(&try_pow(&b_minus_ixi, &int(2), lim)?, &four_a, lim)?;
                if qc.is_zero() {
                    sq
                } else {
                    try_add(&qc, &sq, lim)?
                }
            };
            let exp_part = elem::exp(&exp_arg, lim)?;
            return Ok(Some(try_mul(&sqrt_pi_over_a, &exp_part, lim)?));
        }
    }

    // 3. Two-sided exponential: exp(-a*abs(k*x + d) + b)
    if let Some((a, k, d, b_const)) = extract_neg_abs_arg(arg, x, ctx)?
        && is_re_positive(&a, ctx)
        && is_plausibly_real(&d, ctx)
        && (k.is_one() || is_nonzero_real(&k, ctx))
    {
        // exp(-a*|k*x + d|) = exp(-(a*|k|)*|x + d/k|) -> 2*lam/(lam^2 + xi^2) * exp(i*(d/k)*xi)
        let abs_k = elem::abs_ctx(&k, ctx)?;
        let lam = try_mul(&a, &abs_k, lim)?;
        let num = try_mul(&int(2), &lam, lim)?;
        let den = try_add(
            &try_pow(&lam, &int(2), lim)?,
            &try_pow(&xie, &int(2), lim)?,
            lim,
        )?;
        let mut res = try_div(&num, &den, lim)?;
        if !d.is_zero() {
            let phase = elem::exp(
                &try_mul_all(&[Expr::i(), try_div(&d, &k, lim)?, xie], lim)?,
                lim,
            )?;
            res = try_mul(&phase, &res, lim)?;
        }
        if !b_const.is_zero() {
            res = try_mul(&elem::exp(&b_const, lim)?, &res, lim)?;
        }
        return Ok(Some(res));
    }

    Ok(None)
}

/// Match `arg = -a * abs(k*x + d) + b_const` (where `a, k, d, b_const` are free of `x`).
fn extract_neg_abs_arg(
    arg: &Expr,
    x: &str,
    ctx: &Context,
) -> Result<Option<(Expr, Expr, Expr, Expr)>, SymError> {
    let lim = &ctx.limits;
    let (b_const, dep) = match arg.node() {
        Node::Add(ts) => {
            let mut cs = Vec::new();
            let mut ds = Vec::new();
            for t in ts {
                if !ratfun::has_sym(t, x) {
                    cs.push(t.clone());
                } else {
                    ds.push(t.clone());
                }
            }
            if ds.len() != 1 {
                return Ok(None);
            }
            let c = if cs.is_empty() {
                int(0)
            } else {
                try_add_all(&cs, lim)?
            };
            (c, ds.pop().unwrap())
        }
        _ => (int(0), arg.clone()),
    };

    let (coeff, inner_dep) = split_const_dep(&dep, x, ctx)?;
    if let Node::Fn(Func::Abs, a_args) = inner_dep.node()
        && a_args.len() == 1
        && let Some((k, d)) = extract_linear(&a_args[0], x, ctx)?
    {
        let a = try_mul(&int(-1), &coeff, lim)?;
        return Ok(Some((a, k, d, b_const)));
    }
    Ok(None)
}

/// Fourier transform of `rectangularPulse(a, b, u)` where `u = k*x + d`.
fn try_rectangular_pulse(a: &Expr, b: &Expr, u: &Expr, x: &str, xi: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    if ratfun::has_sym(a, x) || ratfun::has_sym(b, x) {
        return Ok(None);
    }
    if logic::decide(&Expr::rel(RelOp::Ge, a, b), ctx)? == Some(true) {
        return Ok(Some(int(0)));
    }
    let Some((k, d)) = extract_linear(u, x, ctx)? else {
        return Ok(None);
    };
    if !is_plausibly_real(&d, ctx) || (!k.is_one() && !is_nonzero_real(&k, ctx)) {
        return Ok(None);
    }
    // Transform [a, b] in u = k*x + d into [lo, hi] in x:
    let (lo, hi) = if k.is_one() && d.is_zero() {
        (a.clone(), b.clone())
    } else if let Some(sgn) = sign_of_nonzero_real(&k, ctx) {
        let p1 = try_div(&try_sub(a, &d, lim)?, &k, lim)?;
        let p2 = try_div(&try_sub(b, &d, lim)?, &k, lim)?;
        if sgn > 0 { (p1, p2) } else { (p2, p1) }
    } else {
        return Ok(None);
    };
    Ok(Some(fourier_rect_interval(&lo, &hi, xi, ctx)?))
}

/// Exact `int_{lo}^{hi} exp(-i*xi*x) dx`, with continuous extension `hi - lo` at `xi == 0`:
/// - symmetric `lo == -hi`: `piecewise(xi == 0, 2*hi, 2*sin(hi*xi)/xi)`
/// - general: `piecewise(xi == 0, hi - lo, (exp(-i*lo*xi) - exp(-i*hi*xi)) / (i*xi))`
fn fourier_rect_interval(lo: &Expr, hi: &Expr, xi: &str, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);
    let area = try_sub(hi, lo, lim)?;
    let formula = if try_add(lo, hi, lim)?.is_zero() {
        let sin_arg = try_mul(hi, &xie, lim)?;
        let num = try_mul(&int(2), &elem::trig(Func::Sin, &sin_arg, lim)?, lim)?;
        try_div(&num, &xie, lim)?
    } else {
        let e_lo = elem::exp(
            &try_mul_all(&[int(-1), Expr::i(), lo.clone(), xie.clone()], lim)?,
            lim,
        )?;
        let e_hi = elem::exp(
            &try_mul_all(&[int(-1), Expr::i(), hi.clone(), xie.clone()], lim)?,
            lim,
        )?;
        try_div(
            &try_sub(&e_lo, &e_hi, lim)?,
            &try_mul(&Expr::i(), &xie, lim)?,
            lim,
        )?
    };
    piecewise::eval_piecewise(&[Expr::rel(RelOp::Eq, &xie, &int(0)), area, formula], ctx)
}

/// Fourier transform of `triangularPulse(a, b, c, u)` where `u = k*x + d`.
fn try_triangular_pulse(
    a: &Expr,
    b: &Expr,
    c: &Expr,
    u: &Expr,
    x: &str,
    xi: &str,
    ctx: &Context,
) -> O {
    let lim = &ctx.limits;
    if ratfun::has_sym(a, x) || ratfun::has_sym(b, x) || ratfun::has_sym(c, x) {
        return Ok(None);
    }
    let Some((k, d)) = extract_linear(u, x, ctx)? else {
        return Ok(None);
    };
    if !is_plausibly_real(&d, ctx) || (!k.is_one() && !is_nonzero_real(&k, ctx)) {
        return Ok(None);
    }
    let (pa, pb, pc) = if k.is_one() && d.is_zero() {
        (a.clone(), b.clone(), c.clone())
    } else if let Some(sgn) = sign_of_nonzero_real(&k, ctx) {
        let q1 = try_div(&try_sub(a, &d, lim)?, &k, lim)?;
        let q2 = try_div(&try_sub(b, &d, lim)?, &k, lim)?;
        let q3 = try_div(&try_sub(c, &d, lim)?, &k, lim)?;
        if sgn > 0 { (q1, q2, q3) } else { (q3, q2, q1) }
    } else {
        return Ok(None);
    };

    let xie = Expr::sym(xi);
    let xi2 = try_pow(&xie, &int(2), lim)?;
    let a_eq_b = try_sub(&pa, &pb, lim)?.is_zero();
    let b_eq_c = try_sub(&pb, &pc, lim)?.is_zero();
    if a_eq_b && b_eq_c {
        return Ok(Some(int(0)));
    }
    if logic::decide(&Expr::rel(RelOp::Gt, &pa, &pb), ctx)? == Some(true)
        || logic::decide(&Expr::rel(RelOp::Gt, &pb, &pc), ctx)? == Some(true)
    {
        return Ok(Some(int(0)));
    }

    let area = try_div(&try_sub(&pc, &pa, lim)?, &int(2), lim)?;
    let wrap_cont = |formula: Expr| -> R {
        piecewise::eval_piecewise(&[Expr::rel(RelOp::Eq, &xie, &int(0)), area, formula], ctx)
    };

    // Symmetric triangle: pb == (pa + pc)/2, half-width h = (pc - pa)/2
    let mid = try_div(&try_add(&pa, &pc, lim)?, &int(2), lim)?;
    if try_sub(&pb, &mid, lim)?.is_zero() {
        let h = try_div(&try_sub(&pc, &pa, lim)?, &int(2), lim)?;
        let s_arg = try_div(&try_mul(&h, &xie, lim)?, &int(2), lim)?;
        let s = elem::trig(Func::Sin, &s_arg, lim)?;
        let ratio = try_div(&try_mul(&int(2), &s, lim)?, &xie, lim)?;
        let sq = try_pow(&ratio, &int(2), lim)?;
        let mut res = if h.is_one() {
            sq
        } else {
            try_div(&sq, &h, lim)?
        };
        if !pb.is_zero() {
            let phase = elem::exp(
                &try_mul_all(&[int(-1), Expr::i(), pb, xie.clone()], lim)?,
                lim,
            )?;
            res = try_mul(&phase, &res, lim)?;
        }
        return Ok(Some(wrap_cont(res)?));
    }

    let e_a = elem::exp(
        &try_mul_all(&[int(-1), Expr::i(), pa.clone(), xie.clone()], lim)?,
        lim,
    )?;
    let e_b = elem::exp(
        &try_mul_all(&[int(-1), Expr::i(), pb.clone(), xie.clone()], lim)?,
        lim,
    )?;
    let e_c = elem::exp(
        &try_mul_all(&[int(-1), Expr::i(), pc.clone(), xie.clone()], lim)?,
        lim,
    )?;

    if a_eq_b {
        // Right-leaning ramp: exp(-i*a*xi)/(i*xi) - (exp(-i*c*xi) - exp(-i*a*xi))/((c - a)*xi^2)
        let t1 = try_div(&e_a, &try_mul(&Expr::i(), &xie, lim)?, lim)?;
        let t2 = try_div(
            &try_sub(&e_c, &e_a, lim)?,
            &try_mul(&try_sub(&pc, &pa, lim)?, &xi2, lim)?,
            lim,
        )?;
        return Ok(Some(wrap_cont(try_sub(&t1, &t2, lim)?)?));
    }
    if b_eq_c {
        // Left-leaning ramp: -exp(-i*c*xi)/(i*xi) + (exp(-i*c*xi) - exp(-i*a*xi))/((c - a)*xi^2)
        let t1 = try_div(
            &try_mul(&int(-1), &e_c, lim)?,
            &try_mul(&Expr::i(), &xie, lim)?,
            lim,
        )?;
        let t2 = try_div(
            &try_sub(&e_c, &e_a, lim)?,
            &try_mul(&try_sub(&pc, &pa, lim)?, &xi2, lim)?,
            lim,
        )?;
        return Ok(Some(wrap_cont(try_add(&t1, &t2, lim)?)?));
    }

    // General a < b < c: ((exp(-i*b*xi) - exp(-i*a*xi))/(b - a) - (exp(-i*c*xi) - exp(-i*b*xi))/(c - b)) / xi^2
    let p1 = try_div(&try_sub(&e_b, &e_a, lim)?, &try_sub(&pb, &pa, lim)?, lim)?;
    let p2 = try_div(&try_sub(&e_c, &e_b, lim)?, &try_sub(&pc, &pb, lim)?, lim)?;
    Ok(Some(wrap_cont(try_div(
        &try_sub(&p1, &p2, lim)?,
        &xi2,
        lim,
    )?)?))
}

// ============================================================================
// Piecewise interval decomposition & integration
// ============================================================================

#[derive(Clone, Debug)]
struct Interval {
    lo: Expr, // -Inf for unbounded below
    hi: Expr, // +Inf for unbounded above
}

fn cmp_endpoints(a: &Expr, b: &Expr, ctx: &Context) -> Option<std::cmp::Ordering> {
    if a == b {
        return Some(std::cmp::Ordering::Equal);
    }
    match (a.inf_sign(), b.inf_sign()) {
        (Some(sa), Some(sb)) => return Some(sa.cmp(&sb)),
        (Some(sa), None) => {
            return Some(if sa < 0 {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            });
        }
        (None, Some(sb)) => {
            return Some(if sb < 0 {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Less
            });
        }
        (None, None) => {}
    }
    if let Ok(Some(true)) = logic::decide(&Expr::rel(RelOp::Lt, a, b), ctx) {
        return Some(std::cmp::Ordering::Less);
    }
    if let Ok(Some(true)) = logic::decide(&Expr::rel(RelOp::Gt, a, b), ctx) {
        return Some(std::cmp::Ordering::Greater);
    }
    if let Ok(Some(true)) = logic::decide(&Expr::rel(RelOp::Eq, a, b), ctx) {
        return Some(std::cmp::Ordering::Equal);
    }
    if let (Ok((ra, 0.0)), Ok((rb, 0.0))) = (
        convert::to_complex(a, &ctx.limits),
        convert::to_complex(b, &ctx.limits),
    ) && ra.is_finite()
        && rb.is_finite()
    {
        return ra.partial_cmp(&rb);
    }
    None
}

fn intersect_interval(a: &Interval, b: &Interval, ctx: &Context) -> Option<Option<Interval>> {
    let lo = match cmp_endpoints(&a.lo, &b.lo, ctx)? {
        std::cmp::Ordering::Less => b.lo.clone(),
        _ => a.lo.clone(),
    };
    let hi = match cmp_endpoints(&a.hi, &b.hi, ctx)? {
        std::cmp::Ordering::Greater => b.hi.clone(),
        _ => a.hi.clone(),
    };
    match cmp_endpoints(&lo, &hi, ctx)? {
        std::cmp::Ordering::Less => Some(Some(Interval { lo, hi })),
        _ => Some(None),
    }
}

fn intersect_sets(a: &[Interval], b: &[Interval], ctx: &Context) -> Option<Vec<Interval>> {
    let mut out = Vec::new();
    for ia in a {
        for ib in b {
            if let Some(iv) = intersect_interval(ia, ib, ctx)? {
                out.push(iv);
            }
        }
    }
    Some(out)
}

fn complement_set(a: &[Interval], ctx: &Context) -> Option<Vec<Interval>> {
    let mut cur = vec![Interval {
        lo: Expr::neg_inf(),
        hi: Expr::inf(),
    }];
    for iv in a {
        let mut piece = Vec::new();
        if iv.lo.inf_sign() != Some(-1) {
            piece.push(Interval {
                lo: Expr::neg_inf(),
                hi: iv.lo.clone(),
            });
        }
        if iv.hi.inf_sign() != Some(1) {
            piece.push(Interval {
                lo: iv.hi.clone(),
                hi: Expr::inf(),
            });
        }
        cur = intersect_sets(&cur, &piece, ctx)?;
    }
    Some(cur)
}

/// Convert a condition on `x` into a disjoint list of open intervals (ignoring measure-0 points).
fn cond_to_intervals(c: &Expr, x: &str, ctx: &Context, depth: usize) -> Option<Vec<Interval>> {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return None;
    }
    match c.node() {
        Node::Bool(true) => Some(vec![Interval {
            lo: Expr::neg_inf(),
            hi: Expr::inf(),
        }]),
        Node::Bool(false) => Some(Vec::new()),
        Node::Logic(LogicOp::And, args) => {
            let mut cur = vec![Interval {
                lo: Expr::neg_inf(),
                hi: Expr::inf(),
            }];
            for a in args {
                let s = cond_to_intervals(a, x, ctx, depth + 1)?;
                cur = intersect_sets(&cur, &s, ctx)?;
            }
            Some(cur)
        }
        Node::Logic(LogicOp::Or, args) => {
            let mut cur = Vec::new();
            for a in args {
                let s = cond_to_intervals(a, x, ctx, depth + 1)?;
                cur.extend(s);
            }
            Some(cur)
        }
        Node::Logic(LogicOp::Not, args) if args.len() == 1 => {
            let s = cond_to_intervals(&args[0], x, ctx, depth + 1)?;
            complement_set(&s, ctx)
        }
        Node::Rel(op, lhs, rhs) => {
            // Check abs(x) < a or abs(x) <= a or abs(x) > a or abs(x) >= a
            let (abs_side, bound, rel_op) = match (lhs.node(), rhs.node()) {
                (Node::Fn(Func::Abs, a), _) if a.len() == 1 && !ratfun::has_sym(rhs, x) => {
                    (&a[0], rhs, *op)
                }
                (_, Node::Fn(Func::Abs, a)) if a.len() == 1 && !ratfun::has_sym(lhs, x) => {
                    let flipped = match op {
                        RelOp::Lt => RelOp::Gt,
                        RelOp::Le => RelOp::Ge,
                        RelOp::Gt => RelOp::Lt,
                        RelOp::Ge => RelOp::Le,
                        o => *o,
                    };
                    (&a[0], lhs, flipped)
                }
                _ => {
                    // Linear relation lhs - rhs op 0
                    let diff = try_sub(lhs, rhs, lim).ok()?;
                    let (a, b) = extract_linear(&diff, x, ctx).ok()??;
                    let sgn = sign_of_nonzero_real(&a, ctx)?;
                    let root = try_mul(&int(-1), &try_div(&b, &a, lim).ok()?, lim).ok()?;
                    let eff_op = if sgn > 0 {
                        *op
                    } else {
                        match op {
                            RelOp::Lt => RelOp::Gt,
                            RelOp::Le => RelOp::Ge,
                            RelOp::Gt => RelOp::Lt,
                            RelOp::Ge => RelOp::Le,
                            o => *o,
                        }
                    };
                    return match eff_op {
                        RelOp::Eq => Some(Vec::new()), // measure 0
                        RelOp::Ne => Some(vec![
                            Interval {
                                lo: Expr::neg_inf(),
                                hi: root.clone(),
                            },
                            Interval {
                                lo: root,
                                hi: Expr::inf(),
                            },
                        ]),
                        RelOp::Lt | RelOp::Le => Some(vec![Interval {
                            lo: Expr::neg_inf(),
                            hi: root,
                        }]),
                        RelOp::Gt | RelOp::Ge => Some(vec![Interval {
                            lo: root,
                            hi: Expr::inf(),
                        }]),
                    };
                }
            };
            // |k*x + d| rel_op bound
            let (k, d) = extract_linear(abs_side, x, ctx).ok()??;
            if !is_strictly_positive_real(bound, ctx) || !is_nonzero_real(&k, ctx) {
                return None;
            }
            let abs_k = elem::abs_ctx(&k, ctx).ok()?;
            let center = try_mul(&int(-1), &try_div(&d, &k, lim).ok()?, lim).ok()?;
            let radius = try_div(bound, &abs_k, lim).ok()?;
            let lo = try_sub(&center, &radius, lim).ok()?;
            let hi = try_add(&center, &radius, lim).ok()?;
            match rel_op {
                RelOp::Lt | RelOp::Le => Some(vec![Interval { lo, hi }]),
                RelOp::Gt | RelOp::Ge => Some(vec![
                    Interval {
                        lo: Expr::neg_inf(),
                        hi: lo,
                    },
                    Interval {
                        lo: hi,
                        hi: Expr::inf(),
                    },
                ]),
                RelOp::Eq => Some(Vec::new()),
                RelOp::Ne => Some(vec![Interval {
                    lo: Expr::neg_inf(),
                    hi: Expr::inf(),
                }]),
            }
        }
        _ => None,
    }
}

fn has_unevaluated_int(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if let Node::Fn(Func::Named(n), _) = t.node()
            && &**n == "int"
        {
            return true;
        }
        if t.is_nan() || t.inf_sign().is_some() {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

/// Integrate `val(x) * exp(-i*xi*x)` on finite interval `[lo, hi]`.
fn fourier_finite_integral(
    val: &Expr,
    lo: &Expr,
    hi: &Expr,
    x: &str,
    xi: &str,
    ctx: &Context,
) -> O {
    let lim = &ctx.limits;
    if val.is_zero() {
        return Ok(Some(int(0)));
    }
    // Fast path for x-free constant on [lo, hi]
    if !ratfun::has_sym(val, x) {
        let base = fourier_rect_interval(lo, hi, xi, ctx)?;
        return Ok(Some(scale_piecewise(val, &base, ctx)?));
    }
    let xie = Expr::sym(xi);
    let kernel = elem::exp(
        &try_mul_all(&[int(-1), Expr::i(), xie.clone(), Expr::sym(x)], lim)?,
        lim,
    )?;
    let integrand = try_mul(val, &kernel, lim)?;
    // Assume xi is real and nonzero while integrating so `integrate::definite` doesn't stall on xi=0
    let mut sub_ctx = ctx.clone();
    let _ = assume::assume_type(&xie, "real", true, &mut sub_ctx);
    let _ = assume::assume(&Expr::rel(RelOp::Ne, &xie, &int(0)), true, &mut sub_ctx);
    let res = integrate::definite(&integrand, x, lo, hi, true, &sub_ctx)?;
    if has_unevaluated_int(&res) {
        return Ok(None);
    }
    let at_zero_probe = subst_sym_no_retransform(&res, xi, &int(0), ctx, 0)?;
    if at_zero_probe.is_nan() || at_zero_probe.inf_sign().is_some() {
        let at_zero = integrate::definite(val, x, lo, hi, true, ctx)?;
        if !has_unevaluated_int(&at_zero) {
            return Ok(Some(piecewise::eval_piecewise(
                &[Expr::rel(RelOp::Eq, &xie, &int(0)), at_zero, res],
                ctx,
            )?));
        }
    }
    Ok(Some(res))
}

fn try_piecewise(
    pw_args: &[Expr],
    mult: &Expr,
    x: &str,
    xi: &str,
    ctx: &Context,
    depth: usize,
) -> O {
    let lim = &ctx.limits;
    let (branches, otherwise) = piecewise::split_piecewise(pw_args);
    let mut remaining = vec![Interval {
        lo: Expr::neg_inf(),
        hi: Expr::inf(),
    }];
    let mut pieces: Vec<(Interval, Expr)> = Vec::new();

    for (cond, val) in branches {
        ctx.check_cancel()?;
        let Some(c_ivs) = cond_to_intervals(&cond, x, ctx, 0) else {
            return Ok(None);
        };
        let Some(active) = intersect_sets(&remaining, &c_ivs, ctx) else {
            return Ok(None);
        };
        for iv in active {
            pieces.push((iv, val.clone()));
        }
        let Some(comp) = complement_set(&c_ivs, ctx) else {
            return Ok(None);
        };
        let Some(next_rem) = intersect_sets(&remaining, &comp, ctx) else {
            return Ok(None);
        };
        remaining = next_rem;
    }

    if !remaining.is_empty() {
        let Some(ow) = otherwise else {
            return Ok(None); // NaN on uncovered region
        };
        if ow.is_nan() {
            return Ok(None);
        }
        for iv in remaining {
            pieces.push((iv, ow.clone()));
        }
    }

    let mut total = Vec::new();
    for (iv, val) in pieces {
        ctx.check_cancel()?;
        let v = try_mul(mult, &val, lim)?;
        if v.is_zero() {
            continue;
        }
        match (iv.lo.inf_sign(), iv.hi.inf_sign()) {
            (None, None) => {
                // Finite interval [lo, hi]
                let Some(part) = fourier_finite_integral(&v, &iv.lo, &iv.hi, x, xi, ctx)? else {
                    return Ok(None);
                };
                total.push(part);
            }
            (None, Some(1)) => {
                // [lo, +Inf) -> v * heaviside(x - lo)
                let h = Expr::func(Func::Heaviside, vec![try_sub(&Expr::sym(x), &iv.lo, lim)?]);
                let expr = try_mul(&v, &h, lim)?;
                let Some(part) = fourier_std(&expr, x, xi, ctx, depth + 1, false)? else {
                    return Ok(None);
                };
                total.push(part);
            }
            (Some(-1), None) => {
                // (-Inf, hi] -> v * heaviside(hi - x)
                let h = Expr::func(Func::Heaviside, vec![try_sub(&iv.hi, &Expr::sym(x), lim)?]);
                let expr = try_mul(&v, &h, lim)?;
                let Some(part) = fourier_std(&expr, x, xi, ctx, depth + 1, false)? else {
                    return Ok(None);
                };
                total.push(part);
            }
            (Some(-1), Some(1)) => {
                let Some(part) = fourier_std(&v, x, xi, ctx, depth + 1, false)? else {
                    return Ok(None);
                };
                total.push(part);
            }
            _ => {}
        }
    }
    if total.is_empty() {
        Ok(Some(int(0)))
    } else {
        Ok(Some(try_add_all(&total, lim)?))
    }
}

// ============================================================================
// Rule 5: Special products & quotients
// ============================================================================

fn try_special_product(f: &Expr, x: &str, xi: &str, ctx: &Context, depth: usize) -> O {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);

    // A. sinc(a*x + b)^2 -> exp(i*(b/a)*xi) / |a| * triangularPulse(-2*pi*|a|, 0, 2*pi*|a|, xi)
    if let Node::Pow(b, p) = f.node()
        && *p == int(2)
        && let Node::Fn(Func::Named(n), args) = b.node()
        && &**n == "sinc"
        && args.len() == 1
        && let Some((a, shift)) = extract_linear(&args[0], x, ctx)?
        && is_plausibly_real(&shift, ctx)
        && (a.is_one() || is_nonzero_real(&a, ctx))
    {
        let abs_a = elem::abs_ctx(&a, ctx)?;
        let hi = try_mul_all(&[int(2), Expr::pi(), abs_a.clone()], lim)?;
        let lo = try_mul(&int(-1), &hi, lim)?;
        let tri = piecewise::eval_triangular_pulse(&lo, &int(0), &hi, &xie, ctx)?;
        let mut res = try_div(&tri, &abs_a, lim)?;
        if !shift.is_zero() {
            let phase = elem::exp(
                &try_mul_all(&[Expr::i(), try_div(&shift, &a, lim)?, xie], lim)?,
                lim,
            )?;
            res = try_mul(&phase, &res, lim)?;
        }
        return Ok(Some(res));
    }

    let Node::Mul(fs) = f.node() else {
        return Ok(None);
    };

    // B. sin(a*(x - x0)) / (x - x0)  and  sin(a*(x - x0))^2 / (x - x0)^2
    if let Some(res) = try_sin_over_x(fs, x, xi, ctx)? {
        return Ok(Some(res));
    }

    // C. One-sided exponential: exp(c*x + d) * heaviside(a*x + b) (with optional x^n factor)
    if let Some(res) = try_one_sided_exp(fs, x, xi, ctx)? {
        return Ok(Some(res));
    }

    // D. sign(x) * exp(-a*abs(x)) -> -2*i*xi / (a^2 + xi^2)
    if fs.len() == 2 {
        let mut sign_idx = None;
        let mut exp_idx = None;
        for (i, fac) in fs.iter().enumerate() {
            match fac.node() {
                Node::Fn(Func::Sign, a) if a.len() == 1 && a[0] == Expr::sym(x) => {
                    sign_idx = Some(i);
                }
                Node::Fn(Func::Exp, a) if a.len() == 1 => {
                    exp_idx = Some((i, &a[0]));
                }
                _ => {}
            }
        }
        if let (Some(_), Some((_, earg))) = (sign_idx, exp_idx)
            && let Some((a, k, d, b_const)) = extract_neg_abs_arg(earg, x, ctx)?
            && k.is_one()
            && d.is_zero()
            && is_re_positive(&a, ctx)
        {
            let num = try_mul_all(&[int(-2), Expr::i(), xie.clone()], lim)?;
            let den = try_add(
                &try_pow(&a, &int(2), lim)?,
                &try_pow(&xie, &int(2), lim)?,
                lim,
            )?;
            let mut res = try_div(&num, &den, lim)?;
            if !b_const.is_zero() {
                res = try_mul(&elem::exp(&b_const, lim)?, &res, lim)?;
            }
            return Ok(Some(res));
        }
    }

    // E. g(x) * rectangularPulse(a, b, x) -> finite integral on [a, b]
    for (i, fac) in fs.iter().enumerate() {
        if let Node::Fn(Func::RectangularPulse, args) = fac.node()
            && args.len() == 3
            && !ratfun::has_sym(&args[0], x)
            && !ratfun::has_sym(&args[1], x)
            && args[2] == Expr::sym(x)
        {
            let rest: Vec<Expr> = fs
                .iter()
                .enumerate()
                .filter(|&(j, _)| j != i)
                .map(|(_, e)| e.clone())
                .collect();
            let g = try_mul_all(&rest, lim)?;
            if let Some(res) = fourier_finite_integral(&g, &args[0], &args[1], x, xi, ctx)? {
                return Ok(Some(res));
            }
        }
    }

    // F. g(x) * piecewise(...) -> distribute g(x) into branches
    for (i, fac) in fs.iter().enumerate() {
        if let Node::Fn(Func::Piecewise, pw_args) = fac.node() {
            let rest: Vec<Expr> = fs
                .iter()
                .enumerate()
                .filter(|&(j, _)| j != i)
                .map(|(_, e)| e.clone())
                .collect();
            let g = try_mul_all(&rest, lim)?;
            if let Some(res) = try_piecewise(pw_args, &g, x, xi, ctx, depth)? {
                return Ok(Some(res));
            }
        }
    }

    // G. Combine multiple exp(...) factors when all factors are exp(...)
    let (exp_arg_opt, rest) = combine_exp_factors(fs, x, ctx)?;
    if let Some(exp_arg) = exp_arg_opt
        && rest.is_empty()
    {
        return try_exp_fn(&exp_arg, x, xi, ctx);
    }

    Ok(None)
}

/// Match `sin(a*(x - x0)) / (x - x0)` or `sin(a*(x - x0))^2 / (x - x0)^2`.
fn try_sin_over_x(fs: &[Expr], x: &str, xi: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);
    if fs.len() != 2 {
        return Ok(None);
    }
    let mut sin_part: Option<(&Expr, u64)> = None;
    let mut inv_part: Option<(&Expr, u64)> = None;
    for fac in fs {
        match fac.node() {
            Node::Fn(Func::Sin, a) if a.len() == 1 => sin_part = Some((&a[0], 1)),
            Node::Pow(b, p) => {
                if *p == int(2)
                    && let Node::Fn(Func::Sin, a) = b.node()
                    && a.len() == 1
                {
                    sin_part = Some((&a[0], 2));
                } else if *p == int(-1) {
                    inv_part = Some((b, 1));
                } else if *p == int(-2) {
                    inv_part = Some((b, 2));
                }
            }
            _ => {}
        }
    }
    let (Some((sin_arg, sp)), Some((den_base, dp))) = (sin_part, inv_part) else {
        return Ok(None);
    };
    if sp != dp {
        return Ok(None);
    }
    let Some((da, db)) = extract_linear(den_base, x, ctx)? else {
        return Ok(None);
    };
    let Some((sa, sb)) = extract_linear(sin_arg, x, ctx)? else {
        return Ok(None);
    };
    // Shift x0 = -db/da; require sin_arg = k*(x - x0) i.e. sb == sa * db / da
    let expected_sb = try_div(&try_mul(&sa, &db, lim)?, &da, lim)?;
    if !try_sub(&sb, &expected_sb, lim)?.is_zero() {
        return Ok(None);
    }
    let Some(sgn_a) = sign_of_nonzero_real(&sa, ctx) else {
        return Ok(None);
    };
    let x0 = try_mul(&int(-1), &try_div(&db, &da, lim)?, lim)?;
    if !is_plausibly_real(&x0, ctx) {
        return Ok(None);
    }

    let abs_sa = elem::abs_ctx(&sa, ctx)?;
    if sp == 1 {
        // sin(sa*(x - x0)) / (da*(x - x0)) -> (sgn(sa)/da) * pi * exp(-i*x0*xi) * rectangularPulse(-|sa|, |sa|, xi)
        let lo = try_mul(&int(-1), &abs_sa, lim)?;
        let pulse = piecewise::eval_rectangular_pulse(&lo, &abs_sa, &xie, ctx)?;
        let mut res = try_div(
            &try_mul_all(&[int(sgn_a as i64), Expr::pi(), pulse], lim)?,
            &da,
            lim,
        )?;
        if !x0.is_zero() {
            let phase = elem::exp(&try_mul_all(&[int(-1), Expr::i(), x0, xie], lim)?, lim)?;
            res = try_mul(&phase, &res, lim)?;
        }
        return Ok(Some(res));
    }
    // sp == 2: sin(sa*(x - x0))^2 / (da*(x - x0))^2 -> (pi*|sa|/da^2) * exp(-i*x0*xi) * triangularPulse(-2*|sa|, 0, 2*|sa|, xi)
    let hi = try_mul(&int(2), &abs_sa, lim)?;
    let lo = try_mul(&int(-1), &hi, lim)?;
    let tri = piecewise::eval_triangular_pulse(&lo, &int(0), &hi, &xie, ctx)?;
    let da2 = try_pow(&da, &int(2), lim)?;
    let mut res = try_div(&try_mul_all(&[Expr::pi(), abs_sa, tri], lim)?, &da2, lim)?;
    if !x0.is_zero() {
        let phase = elem::exp(&try_mul_all(&[int(-1), Expr::i(), x0, xie], lim)?, lim)?;
        res = try_mul(&phase, &res, lim)?;
    }
    Ok(Some(res))
}

/// Match `x^n * exp(c*x + d) * heaviside(a*x + b)` (with optional `x^n`).
fn try_one_sided_exp(fs: &[Expr], x: &str, xi: &str, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let xie = Expr::sym(xi);

    let (exp_arg_opt, rest) = combine_exp_factors(fs, x, ctx)?;
    let Some(exp_arg) = exp_arg_opt else {
        return Ok(None);
    };
    let Some((c_slope, d_const)) = extract_linear(&exp_arg, x, ctx)? else {
        return Ok(None);
    };

    let mut heav_arg: Option<&Expr> = None;
    let mut x_pow: u64 = 0;
    for fac in &rest {
        match fac.node() {
            Node::Fn(Func::Heaviside, a) if a.len() == 1 && heav_arg.is_none() => {
                heav_arg = Some(&a[0]);
            }
            Node::Sym(s) if &**s == x => {
                x_pow = x_pow.saturating_add(1);
            }
            Node::Pow(b, p) if *b == Expr::sym(x) => {
                let Some(k) = as_nonneg_u64(p) else {
                    return Ok(None);
                };
                x_pow = x_pow.saturating_add(k);
            }
            _ => return Ok(None),
        }
    }
    let Some(h_arg) = heav_arg else {
        return Ok(None);
    };
    if x_pow > MAX_DIFF_ORDER {
        return Ok(None);
    }
    let Some((ha, hb)) = extract_linear(h_arg, x, ctx)? else {
        return Ok(None);
    };
    let Some(sgn) = sign_of_nonzero_real(&ha, ctx) else {
        return Ok(None);
    };
    if !is_plausibly_real(&hb, ctx) {
        return Ok(None);
    }
    let t0 = try_mul(&int(-1), &try_div(&hb, &ha, lim)?, lim)?;

    // For sgn > 0 (x > t0): need Re(-c_slope) > 0, let lam = -c_slope.
    //   n = 0: exp(-t0*(lam + i*xi)) / (lam + i*xi)
    // For sgn < 0 (x < t0): need Re(c_slope) > 0, let lam = c_slope.
    //   n = 0: exp(t0*(lam - i*xi)) / (lam - i*xi)
    let base = if sgn > 0 {
        let lam = try_mul(&int(-1), &c_slope, lim)?;
        if !is_re_positive(&lam, ctx) {
            return Ok(None);
        }
        let denom = try_add(&lam, &try_mul(&Expr::i(), &xie, lim)?, lim)?;
        if t0.is_zero() {
            try_div(&int(1), &denom, lim)?
        } else {
            let num = elem::exp(&try_mul_all(&[int(-1), t0, denom.clone()], lim)?, lim)?;
            try_div(&num, &denom, lim)?
        }
    } else {
        let lam = c_slope;
        if !is_re_positive(&lam, ctx) {
            return Ok(None);
        }
        let denom = try_sub(&lam, &try_mul(&Expr::i(), &xie, lim)?, lim)?;
        if t0.is_zero() {
            try_div(&int(1), &denom, lim)?
        } else {
            let num = elem::exp(&try_mul(&t0, &denom, lim)?, lim)?;
            try_div(&num, &denom, lim)?
        }
    };

    let mut res = if x_pow == 0 {
        base
    } else {
        let d_base = diff::derivative_n(&base, xi, x_pow, ctx)?;
        let in_pow = try_pow(&Expr::i(), &int(x_pow as i64), lim)?;
        try_mul(&in_pow, &d_base, lim)?
    };
    if !d_const.is_zero() {
        res = try_mul(&elem::exp(&d_const, lim)?, &res, lim)?;
    }
    Ok(Some(res))
}

// ============================================================================
// Rule 6: Frequency shift exp(i*a*x + b) * g(x)
// ============================================================================

fn try_freq_shift(f: &Expr, x: &str, xi: &str, ctx: &Context, depth: usize) -> O {
    let lim = &ctx.limits;
    let Node::Mul(fs) = f.node() else {
        return Ok(None);
    };
    // Look for an exp(i*a*x + b) factor (pure imaginary linear slope in x)
    let mut found = None;
    for (idx, fac) in fs.iter().enumerate() {
        if let Node::Fn(Func::Exp, args) = fac.node()
            && args.len() == 1
            && let Some((slope, intercept)) = extract_linear(&args[0], x, ctx)?
            && let Some((re_s, im_s)) = split_re_im(&slope, ctx, 0)?
            && re_s.is_zero()
            && !im_s.is_zero()
            && is_plausibly_real(&im_s, ctx)
        {
            found = Some((idx, im_s, intercept));
            break;
        }
    }
    let Some((idx, a, b)) = found else {
        return Ok(None);
    };
    let rest: Vec<Expr> = fs
        .iter()
        .enumerate()
        .filter(|&(j, _)| j != idx)
        .map(|(_, e)| e.clone())
        .collect();
    if rest.is_empty() {
        return Ok(None);
    }
    let g = try_mul_all(&rest, lim)?;
    let Some(g0) = fourier_std(&g, x, xi, ctx, depth + 1, false)? else {
        return Ok(None);
    };
    let xie = Expr::sym(xi);
    let mut sub_ctx = ctx.clone();
    let shifted = subs::subs_map_ctx(&g0, &[(xie.clone(), try_sub(&xie, &a, lim)?)], &mut sub_ctx)?;
    let res = if b.is_zero() {
        shifted
    } else {
        try_mul(&elem::exp(&b, lim)?, &shifted, lim)?
    };
    Ok(Some(res))
}

// ============================================================================
// Rule 7: Trig products/powers -> complex exponentials
// ============================================================================

fn try_trig_to_exp(f: &Expr, x: &str, xi: &str, ctx: &Context, depth: usize) -> O {
    let lim = &ctx.limits;
    let rewritten = rewrite_linear_trig(f, x, ctx)?;
    if rewritten == *f {
        return Ok(None);
    }
    let exp_e = expand_expr(&rewritten, ExpandOpts::default(), ctx)?;
    if let Node::Add(ts) = exp_e.node()
        && ts.len() > MAX_EXPAND_TERMS
    {
        return Ok(None);
    }
    let _ = lim;
    fourier_std(&exp_e, x, xi, ctx, depth + 1, true)
}

/// Rewrite `sin(a*x + b)` and `cos(a*x + b)` (with real linear arguments and small positive
/// integer powers) inside a product/power into complex exponentials.
fn rewrite_linear_trig(e: &Expr, x: &str, ctx: &Context) -> R {
    let lim = &ctx.limits;
    match e.node() {
        Node::Fn(Func::Cos, args) if args.len() == 1 => {
            if let Some((a, _)) = extract_linear(&args[0], x, ctx)?
                && is_plausibly_real(&a, ctx)
            {
                let iu = try_mul(&Expr::i(), &args[0], lim)?;
                let e1 = elem::exp(&iu, lim)?;
                let e2 = elem::exp(&try_mul(&int(-1), &iu, lim)?, lim)?;
                return try_div(&try_add(&e1, &e2, lim)?, &int(2), lim);
            }
            Ok(e.clone())
        }
        Node::Fn(Func::Sin, args) if args.len() == 1 => {
            if let Some((a, _)) = extract_linear(&args[0], x, ctx)?
                && is_plausibly_real(&a, ctx)
            {
                let iu = try_mul(&Expr::i(), &args[0], lim)?;
                let e1 = elem::exp(&iu, lim)?;
                let e2 = elem::exp(&try_mul(&int(-1), &iu, lim)?, lim)?;
                return try_div(
                    &try_sub(&e1, &e2, lim)?,
                    &try_mul(&int(2), &Expr::i(), lim)?,
                    lim,
                );
            }
            Ok(e.clone())
        }
        Node::Pow(b, p) => {
            if let Some(k) = as_nonneg_u64(p)
                && (1..=MAX_TRIG_POW).contains(&k)
                && matches!(b.node(), Node::Fn(Func::Sin | Func::Cos, _))
            {
                let nb = rewrite_linear_trig(b, x, ctx)?;
                if nb != *b {
                    return try_pow(&nb, p, lim);
                }
            }
            Ok(e.clone())
        }
        Node::Mul(fs) => {
            let mut changed = false;
            let mut out = Vec::with_capacity(fs.len());
            for f in fs {
                let nf = rewrite_linear_trig(f, x, ctx)?;
                if nf != *f {
                    changed = true;
                }
                out.push(nf);
            }
            if changed {
                try_mul_all(&out, lim)
            } else {
                Ok(e.clone())
            }
        }
        _ => Ok(e.clone()),
    }
}

// ============================================================================
// Rule 8: x^n * g(x) -> i^n * diff(F_0(xi), xi, n)
// ============================================================================

fn try_mul_x_pow(f: &Expr, x: &str, xi: &str, ctx: &Context, depth: usize) -> O {
    let lim = &ctx.limits;
    let Node::Mul(fs) = f.node() else {
        return Ok(None);
    };
    let xe = Expr::sym(x);
    let mut x_pow = 0u64;
    let mut rest = Vec::new();
    for fac in fs {
        if *fac == xe {
            x_pow = x_pow.saturating_add(1);
        } else if let Node::Pow(b, p) = fac.node()
            && *b == xe
            && let Some(k) = as_nonneg_u64(p)
            && k >= 1
        {
            x_pow = x_pow.saturating_add(k);
        } else {
            rest.push(fac.clone());
        }
    }
    if x_pow == 0 || x_pow > MAX_DIFF_ORDER || rest.is_empty() {
        return Ok(None);
    }
    let g = try_mul_all(&rest, lim)?;
    let Some(g0) = fourier_std(&g, x, xi, ctx, depth + 1, false)? else {
        return Ok(None);
    };
    let deriv = diff::derivative_n(&g0, xi, x_pow, ctx)?;
    let in_pow = try_pow(&Expr::i(), &int(x_pow as i64), lim)?;
    Ok(Some(try_mul(&in_pow, &deriv, lim)?))
}
