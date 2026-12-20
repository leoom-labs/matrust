//! d1 symbolic differentiation and vector calculus: diff, jacobian, hessian, gradient, curl,
//! divergence, laplacian (MathWorks doc pages for behaviour and shapes; values checked with SymPy).
//!
//! Results go through the canonical constructors only (automatic simplification, no `simplify`),
//! so `diff(sin(x)^2)` prints `2*cos(x)*sin(x)` like the doc page. The derivative walk recurses on
//! the tree and is capped at `Limits::max_depth`; every step checks the cancel flag.
//!
//! Conventions where the doc pages are silent: real, imag, conj, abs and sign differentiate with
//! the variable treated as real (abs -> sign, sign -> 2*dirac); floor/ceil/round/fix give 0;
//! an undefined function f(x) gives the unevaluated `diff(f(x), x)`, and f(g(x)) gives
//! `D(f)(g(x))*diff(g(x))` (`D([k], f)` for argument k of a multi-argument f).

use std::sync::Arc;

use crate::array::SymArray;
use crate::elem::{self, Rounding};
use crate::eval::Context;
use crate::expr::{
    Expr, Func, Node, RelOp, try_add, try_add_all, try_div, try_mul, try_mul_all, try_pow, try_sub,
};
use crate::funcs::{Arg, Out, to_sym};
use crate::symfun::SymFun;
use crate::{SymError, subs};

type R = Result<Expr, SymError>;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

/// Whether `e` contains the variable `x`.
fn free_of(e: &Expr, x: &str) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        match t.node() {
            Node::Sym(n) => {
                if &**n == x {
                    return false;
                }
            }
            n => stack.extend(n.children()),
        }
    }
    true
}

/// d e / d x with automatic simplification only.
pub fn derivative(e: &Expr, x: &str, ctx: &Context) -> R {
    d(e, x, ctx, 0)
}

/// d^n e / d x^n; stops early once the result is 0.
pub fn derivative_n(e: &Expr, x: &str, n: u64, ctx: &Context) -> R {
    let mut out = e.clone();
    for _ in 0..n {
        ctx.check_cancel()?;
        if out.is_zero() {
            break;
        }
        out = d(&out, x, ctx, 0)?;
    }
    Ok(out)
}

fn d(e: &Expr, x: &str, ctx: &Context, depth: usize) -> R {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    ctx.check_cancel()?;
    match e.node() {
        Node::Logic(..) | Node::Bool(_) => {
            return Err(invalid(
                "Unable to differentiate a logical expression. Use a symbolic expression, equation or function.",
            ));
        }
        Node::Rel(op, a, b) => {
            return match op {
                RelOp::Eq | RelOp::Ne if depth == 0 => {
                    let da = d(a, x, ctx, depth + 1)?;
                    let db = d(b, x, ctx, depth + 1)?;
                    Ok(Expr::rel(*op, &da, &db))
                }
                _ => Err(invalid(
                    "Unable to differentiate an inequality. Use a symbolic expression, equation or function.",
                )),
            };
        }
        _ => {}
    }
    if free_of(e, x) {
        return Ok(Expr::int(0));
    }
    let next = depth + 1;
    match e.node() {
        Node::Sym(_) => Ok(Expr::int(1)),
        Node::Add(terms) => {
            let mut out = Vec::with_capacity(terms.len());
            for t in terms {
                out.push(d(t, x, ctx, next)?);
            }
            try_add_all(&out, lim)
        }
        Node::Mul(fs) => {
            let mut out = Vec::with_capacity(fs.len());
            for (k, f) in fs.iter().enumerate() {
                if free_of(f, x) {
                    continue;
                }
                let mut parts: Vec<Expr> = Vec::with_capacity(fs.len());
                parts.push(d(f, x, ctx, next)?);
                for (j, g) in fs.iter().enumerate() {
                    if j != k {
                        parts.push(g.clone());
                    }
                }
                out.push(try_mul_all(&parts, lim)?);
            }
            try_add_all(&out, lim)
        }
        Node::Pow(b, p) => {
            if free_of(p, x) {
                // p * b^(p - 1) * b'
                let pm1 = try_sub(p, &Expr::int(1), lim)?;
                let db = d(b, x, ctx, next)?;
                try_mul_all(&[p.clone(), try_pow(b, &pm1, lim)?, db], lim)
            } else if free_of(b, x) {
                // b^p * log(b) * p'
                let dp = d(p, x, ctx, next)?;
                try_mul_all(&[e.clone(), elem::log_ctx(b, ctx)?, dp], lim)
            } else {
                // b^p * (p' * log(b) + p * b' / b)
                let dp = d(p, x, ctx, next)?;
                let db = d(b, x, ctx, next)?;
                let t1 = try_mul(&dp, &elem::log_ctx(b, ctx)?, lim)?;
                let t2 = try_div(&try_mul(p, &db, lim)?, b, lim)?;
                try_mul(e, &try_add(&t1, &t2, lim)?, lim)
            }
        }
        Node::Fn(f, args) => d_fn(f, args, e, x, ctx, next),
        _ => Ok(Expr::int(0)),
    }
}

fn int(v: i64) -> Expr {
    Expr::int(v)
}

fn psi(u: &Expr) -> Expr {
    Expr::call("psi", vec![u.clone()])
}

/// f'(u) for a one-argument known function (without the inner derivative).
fn outer(f: &Func, u: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let sq = |v: &Expr| try_pow(v, &int(2), lim);
    let one = int(1);
    let half = Expr::rational(1, 2);
    let tr = |g: Func| elem::trig(g, u, lim);
    let hy = |g: Func| elem::hyp(g, u, lim);
    let u2 = sq(u)?;
    // 1 - u^2, u^2 + 1, 1 - 1/u^2
    let one_m_u2 = try_sub(&one, &u2, lim)?;
    let u2_p_one = try_add(&u2, &one, lim)?;
    let inv_u2 = try_div(&one, &u2, lim)?;
    Ok(match f {
        Func::Sin => tr(Func::Cos)?,
        Func::Cos => -tr(Func::Sin)?,
        Func::Tan => try_add(&sq(&tr(Func::Tan)?)?, &one, lim)?,
        Func::Cot => try_sub(&-sq(&tr(Func::Cot)?)?, &one, lim)?,
        Func::Sec => try_mul(&tr(Func::Sec)?, &tr(Func::Tan)?, lim)?,
        Func::Csc => -try_mul(&tr(Func::Cot)?, &tr(Func::Csc)?, lim)?,
        Func::Asin => try_pow(&one_m_u2, &Expr::rational(-1, 2), lim)?,
        Func::Acos => -try_pow(&one_m_u2, &Expr::rational(-1, 2), lim)?,
        Func::Atan => try_div(&one, &u2_p_one, lim)?,
        Func::Acot => -try_div(&one, &u2_p_one, lim)?,
        Func::Asec | Func::Acsc => {
            let r = try_pow(&try_sub(&one, &inv_u2, lim)?, &half, lim)?;
            let v = try_div(&one, &try_mul(&u2, &r, lim)?, lim)?;
            if *f == Func::Asec { v } else { -v }
        }
        Func::Sinh => hy(Func::Cosh)?,
        Func::Cosh => hy(Func::Sinh)?,
        Func::Tanh => try_sub(&one, &sq(&hy(Func::Tanh)?)?, lim)?,
        Func::Coth => try_sub(&one, &sq(&hy(Func::Coth)?)?, lim)?,
        Func::Sech => -try_mul(&hy(Func::Sech)?, &hy(Func::Tanh)?, lim)?,
        Func::Csch => -try_mul(&hy(Func::Coth)?, &hy(Func::Csch)?, lim)?,
        Func::Asinh => try_pow(&u2_p_one, &Expr::rational(-1, 2), lim)?,
        Func::Acosh => {
            let a = try_pow(&try_sub(u, &one, lim)?, &half, lim)?;
            let b = try_pow(&try_add(u, &one, lim)?, &half, lim)?;
            try_div(&one, &try_mul(&a, &b, lim)?, lim)?
        }
        Func::Atanh | Func::Acoth => try_div(&one, &one_m_u2, lim)?,
        Func::Asech => {
            // -1/(u^2*sqrt(1/u - 1)*sqrt(1/u + 1)) (MathWorks asech doc form): valid on the cut
            // u < 0, where -1/(u*sqrt(1 - u^2)) has the wrong sign (mpmath diff(asech, -2) =
            // +0.288675i).
            let inv = try_div(&one, u, lim)?;
            let a = try_pow(&try_sub(&inv, &one, lim)?, &half, lim)?;
            let b = try_pow(&try_add(&inv, &one, lim)?, &half, lim)?;
            -try_div(&one, &try_mul_all(&[u2.clone(), a, b], lim)?, lim)?
        }
        Func::Acsch => {
            let r = try_pow(&try_add(&one, &inv_u2, lim)?, &half, lim)?;
            -try_div(&one, &try_mul(&u2, &r, lim)?, lim)?
        }
        Func::Exp => elem::exp(u, lim)?,
        Func::Log => try_div(&one, u, lim)?,
        Func::Abs => elem::sign_ctx(u, ctx)?,
        Func::Sign => try_mul(&int(2), &Expr::func(Func::Dirac, vec![u.clone()]), lim)?,
        Func::Heaviside => crate::piecewise::eval_dirac(std::slice::from_ref(u), ctx)?,
        Func::Floor | Func::Ceil | Func::Round | Func::Fix => int(0),
        Func::Gamma => try_mul(&elem::gamma(u, ctx)?, &psi(u), lim)?,
        Func::Gammaln => psi(u),
        Func::Factorial => {
            let up1 = try_add(u, &one, lim)?;
            try_mul(&elem::factorial(u, ctx)?, &psi(&up1), lim)?
        }
        Func::Erf => {
            let spi = try_pow(&Expr::pi(), &half, lim)?;
            let ex = elem::exp(&try_mul(&int(-1), &u2, lim)?, lim)?;
            try_div(&try_mul(&int(2), &ex, lim)?, &spi, lim)?
        }
        Func::Erfc => {
            let spi = try_pow(&Expr::pi(), &half, lim)?;
            let ex = elem::exp(&try_mul(&int(-1), &u2, lim)?, lim)?;
            -try_div(&try_mul(&int(2), &ex, lim)?, &spi, lim)?
        }
        Func::Erfi => {
            let spi = try_pow(&Expr::pi(), &half, lim)?;
            let ex = elem::exp(&u2, lim)?;
            try_div(&try_mul(&int(2), &ex, lim)?, &spi, lim)?
        }
        Func::Erfinv => {
            let spi = try_pow(&Expr::pi(), &half, lim)?;
            let ev = crate::specfn::eval_erfinv(u, ctx)?;
            let ex = elem::exp(&sq(&ev)?, lim)?;
            try_div(&try_mul(&spi, &ex, lim)?, &int(2), lim)?
        }
        Func::Erfcinv => {
            let spi = try_pow(&Expr::pi(), &half, lim)?;
            let ev = crate::specfn::eval_erfcinv(u, ctx)?;
            let ex = elem::exp(&sq(&ev)?, lim)?;
            -try_div(&try_mul(&spi, &ex, lim)?, &int(2), lim)?
        }
        Func::Dawson => {
            let dw = crate::specfn::eval_dawson(u, ctx)?;
            try_sub(&one, &try_mul_all(&[int(2), u.clone(), dw], lim)?, lim)?
        }
        Func::Psi => Expr::func(Func::Psi, vec![int(1), u.clone()]),
        _ => {
            return Err(invalid(&format!(
                "Differentiation of '{}' is not supported yet.",
                f.name()
            )));
        }
    })
}

fn d_fn(f: &Func, args: &[Expr], e: &Expr, x: &str, ctx: &Context, next: usize) -> R {
    let lim = &ctx.limits;
    match f {
        Func::Real | Func::Imag | Func::Conj if args.len() == 1 => {
            let du = d(&args[0], x, ctx, next)?;
            match f {
                Func::Real => elem::re_im_ctx(false, &du, ctx),
                Func::Imag => elem::re_im_ctx(true, &du, ctx),
                _ => elem::conj_ctx(&du, ctx),
            }
        }
        Func::Mod | Func::Rem if args.len() == 2 => {
            // mod(a, b) = a - b*floor(a/b): a' - floor(a/b)*b' (fix for rem).
            let (a, b) = (&args[0], &args[1]);
            let da = d(a, x, ctx, next)?;
            let db = d(b, x, ctx, next)?;
            if db.is_zero() {
                return Ok(da);
            }
            let m = if *f == Func::Mod {
                Rounding::Floor
            } else {
                Rounding::Fix
            };
            let q = elem::rounding(m, &try_div(a, b, lim)?, lim)?;
            try_sub(&da, &try_mul(&q, &db, lim)?, lim)
        }
        Func::Nchoosek if args.len() == 2 => {
            // d/dn = C*(psi(n+1) - psi(n-k+1)), d/dk = C*(psi(n-k+1) - psi(k+1)).
            let (n, k) = (&args[0], &args[1]);
            let one = int(1);
            let dn = d(n, x, ctx, next)?;
            let dk = d(k, x, ctx, next)?;
            let pn = psi(&try_add(n, &one, lim)?);
            let pnk = psi(&try_add(&try_sub(n, k, lim)?, &one, lim)?);
            let pk = psi(&try_add(k, &one, lim)?);
            let tn = try_mul(&try_sub(&pn, &pnk, lim)?, &dn, lim)?;
            let tk = try_mul(&try_sub(&pnk, &pk, lim)?, &dk, lim)?;
            try_mul(e, &try_add(&tn, &tk, lim)?, lim)
        }
        Func::Igamma if args.len() == 2 => {
            let (a, z) = (&args[0], &args[1]);
            if !free_of(a, x) {
                return Err(invalid(
                    "Unable to differentiate igamma(a, z) with respect to its first argument.",
                ));
            }
            let dz = d(z, x, ctx, next)?;
            if dz.is_zero() {
                return Ok(int(0));
            }
            let am1 = try_sub(a, &int(1), lim)?;
            let zam1 = try_pow(z, &am1, lim)?;
            let enz = elem::exp(&try_mul(&int(-1), z, lim)?, lim)?;
            try_mul_all(&[int(-1), zam1, enz, dz], lim)
        }
        Func::Beta if args.len() == 2 => {
            let (u, v) = (&args[0], &args[1]);
            let du = d(u, x, ctx, next)?;
            let dv = d(v, x, ctx, next)?;
            let puv = psi(&try_add(u, v, lim)?);
            let tu = if du.is_zero() {
                int(0)
            } else {
                try_mul(&try_sub(&psi(u), &puv, lim)?, &du, lim)?
            };
            let tv = if dv.is_zero() {
                int(0)
            } else {
                try_mul(&try_sub(&psi(v), &puv, lim)?, &dv, lim)?
            };
            try_mul(e, &try_add(&tu, &tv, lim)?, lim)
        }
        Func::Pochhammer if args.len() == 2 => {
            let (u, v) = (&args[0], &args[1]);
            let du = d(u, x, ctx, next)?;
            let dv = d(v, x, ctx, next)?;
            let puv = psi(&try_add(u, v, lim)?);
            let tu = if du.is_zero() {
                int(0)
            } else {
                try_mul(&try_sub(&puv, &psi(u), lim)?, &du, lim)?
            };
            let tv = if dv.is_zero() {
                int(0)
            } else {
                try_mul(&puv, &dv, lim)?
            };
            try_mul(e, &try_add(&tu, &tv, lim)?, lim)
        }
        Func::Psi if args.len() == 2 => {
            let (n, u) = (&args[0], &args[1]);
            if !free_of(n, x) {
                return Err(invalid(
                    "Unable to differentiate psi(n, x) with respect to its order n.",
                ));
            }
            let du = d(u, x, ctx, next)?;
            if du.is_zero() {
                return Ok(int(0));
            }
            let n1 = try_add(n, &int(1), lim)?;
            try_mul(&Expr::func(Func::Psi, vec![n1, u.clone()]), &du, lim)
        }
        Func::Dirac if args.len() == 1 || args.len() == 2 => {
            let (n, u) = if args.len() == 1 {
                (int(0), &args[0])
            } else {
                (args[0].clone(), &args[1])
            };
            if !free_of(&n, x) {
                return Err(invalid(
                    "Unable to differentiate dirac(n, x) with respect to its order n.",
                ));
            }
            let du = d(u, x, ctx, next)?;
            let n1 = try_add(&n, &int(1), lim)?;
            try_mul(&Expr::func(Func::Dirac, vec![n1, u.clone()]), &du, lim)
        }
        Func::Abs
            if args.len() == 1
                && crate::assume::is_real(&Expr::sym(x), ctx) == Some(true)
                && crate::assume::is_real(&args[0], ctx) != Some(true) =>
        {
            // Real variable, complex-valued u: d|u|/dx = real(conj(u)*u')/|u| (sign(u)*u' only
            // holds for real u; SymPy diff(Abs(x + I), x) = x/sqrt(x^2 + 1)).
            let u = &args[0];
            let du = d(u, x, ctx, next)?;
            if du.is_zero() {
                return Ok(du);
            }
            let cu = elem::conj_ctx(u, ctx)?;
            let num = elem::re_im_ctx(false, &try_mul(&cu, &du, lim)?, ctx)?;
            try_div(&num, &elem::abs_ctx(u, ctx)?, lim)
        }
        Func::Piecewise => d_piecewise(args, x, ctx, next),
        Func::KroneckerDelta => Ok(int(0)),
        Func::RectangularPulse if args.len() == 3 => {
            // d/dx rectangularPulse(a, b, u) = dirac(u - a)*(u' - a') - dirac(u - b)*(u' - b')
            let (a, b, u) = (&args[0], &args[1], &args[2]);
            let da = d(a, x, ctx, next)?;
            let db = d(b, x, ctx, next)?;
            let du = d(u, x, ctx, next)?;
            let uma = try_sub(u, a, lim)?;
            let umb = try_sub(u, b, lim)?;
            let duma = try_sub(&du, &da, lim)?;
            let dumb = try_sub(&du, &db, lim)?;
            let t1 = if duma.is_zero() {
                int(0)
            } else {
                let da_dirac = crate::piecewise::eval_dirac(&[uma], ctx)?;
                try_mul(&da_dirac, &duma, lim)?
            };
            let t2 = if dumb.is_zero() {
                int(0)
            } else {
                let db_dirac = crate::piecewise::eval_dirac(&[umb], ctx)?;
                try_mul(&db_dirac, &dumb, lim)?
            };
            try_sub(&t1, &t2, lim)
        }
        Func::TriangularPulse if args.len() == 4 => d_triangular_pulse(args, x, ctx, next),
        Func::Named(name) => d_named(name, args, e, x, ctx, next),
        _ if args.len() == 1 => {
            let du = d(&args[0], x, ctx, next)?;
            if du.is_zero() {
                return Ok(du);
            }
            let o = outer(f, &args[0], ctx)?;
            try_mul(&o, &du, lim)
        }
        _ => Err(invalid(&format!(
            "Differentiation of '{}' with {} arguments is not supported yet.",
            f.name(),
            args.len()
        ))),
    }
}

/// Open a condition with respect to `x` (turning `<=`/`>=` into `<`/`>`, dropping `==` point
/// branches that depend on `x`). Returns `None` when the interior is empty.
fn open_cond_wrt(c: &Expr, x: &str) -> Option<Expr> {
    if free_of(c, x) {
        return Some(c.clone());
    }
    match c.node() {
        Node::Rel(op, a, b) => match op {
            RelOp::Lt | RelOp::Gt | RelOp::Ne => Some(c.clone()),
            RelOp::Le => Some(Expr::rel(RelOp::Lt, a, b)),
            RelOp::Ge => Some(Expr::rel(RelOp::Gt, a, b)),
            RelOp::Eq => None,
        },
        Node::Logic(crate::expr::LogicOp::And, v) => {
            let mut out = Vec::with_capacity(v.len());
            for item in v {
                out.push(open_cond_wrt(item, x)?);
            }
            Some(if out.len() == 1 {
                out.pop().unwrap()
            } else {
                Expr::logic(crate::expr::LogicOp::And, out)
            })
        }
        Node::Logic(crate::expr::LogicOp::Or, v) => {
            let mut out = Vec::new();
            for item in v {
                if let Some(o) = open_cond_wrt(item, x) {
                    out.push(o);
                }
            }
            match out.len() {
                0 => None,
                1 => Some(out.pop().unwrap()),
                _ => Some(Expr::logic(crate::expr::LogicOp::Or, out)),
            }
        }
        Node::Logic(crate::expr::LogicOp::Not, v) if v.len() == 1 => open_neg_cond_wrt(&v[0], x),
        Node::Bool(b) => b.then(|| c.clone()),
        _ => Some(c.clone()),
    }
}

/// Interior of `~c` with respect to `x` (for differentiating an `otherwise` branch on open sets).
fn open_neg_cond_wrt(c: &Expr, x: &str) -> Option<Expr> {
    if free_of(c, x) {
        return Some(Expr::logic(crate::expr::LogicOp::Not, vec![c.clone()]));
    }
    match c.node() {
        Node::Rel(op, a, b) => match op {
            RelOp::Lt | RelOp::Le => Some(Expr::rel(RelOp::Gt, a, b)),
            RelOp::Gt | RelOp::Ge => Some(Expr::rel(RelOp::Lt, a, b)),
            RelOp::Eq => Some(Expr::rel(RelOp::Ne, a, b)),
            RelOp::Ne => None,
        },
        Node::Logic(crate::expr::LogicOp::And, v) => {
            let mut out = Vec::new();
            for item in v {
                if let Some(o) = open_neg_cond_wrt(item, x) {
                    out.push(o);
                }
            }
            match out.len() {
                0 => None,
                1 => Some(out.pop().unwrap()),
                _ => Some(Expr::logic(crate::expr::LogicOp::Or, out)),
            }
        }
        Node::Logic(crate::expr::LogicOp::Or, v) => {
            let mut out = Vec::with_capacity(v.len());
            for item in v {
                out.push(open_neg_cond_wrt(item, x)?);
            }
            Some(if out.len() == 1 {
                out.pop().unwrap()
            } else {
                Expr::logic(crate::expr::LogicOp::And, out)
            })
        }
        Node::Logic(crate::expr::LogicOp::Not, v) if v.len() == 1 => open_cond_wrt(&v[0], x),
        Node::Bool(b) => (!b).then(|| Expr::boolean(true)),
        _ => None,
    }
}

fn flip_rel(op: RelOp) -> RelOp {
    match op {
        RelOp::Lt => RelOp::Gt,
        RelOp::Le => RelOp::Ge,
        RelOp::Gt => RelOp::Lt,
        RelOp::Ge => RelOp::Le,
        o => o,
    }
}

/// Pairwise `(op1, op2)` on the same ordered operands `(a, b)`, accounting for flipped operands.
fn shared_rel_ops(c1: &Expr, c2: &Expr) -> Option<(RelOp, RelOp)> {
    let (Node::Rel(op1, a1, b1), Node::Rel(op2, a2, b2)) = (c1.node(), c2.node()) else {
        return None;
    };
    if a1 == a2 && b1 == b2 {
        Some((*op1, *op2))
    } else if a1 == b2 && b1 == a2 {
        Some((*op1, flip_rel(*op2)))
    } else {
        None
    }
}

fn rel_contradicts(op1: RelOp, op2: RelOp) -> bool {
    use RelOp::*;
    matches!(
        (op1, op2),
        (Lt, Gt | Ge | Eq)
            | (Gt | Ge | Eq, Lt)
            | (Gt, Le | Eq)
            | (Le | Eq, Gt)
            | (Eq, Ne)
            | (Ne, Eq)
    )
}

fn rel_implies(op1: RelOp, op2: RelOp) -> bool {
    use RelOp::*;
    op1 == op2 || matches!((op1, op2), (Lt, Le | Ne) | (Gt, Ge | Ne) | (Eq, Le | Ge))
}

/// Simplify a conjunction of open conditions under `ctx`:
/// - Flattens nested `And`, drops `Bool(true)`, returns `None` on `Bool(false)` or contradiction.
/// - Drops conjuncts implied by the remaining conjuncts (iterating back-to-front so earlier
///   conjuncts—typically the branch's own condition—keep their spelling over prior negations).
fn simplify_open_conjunction(parts: Vec<Expr>, ctx: &Context) -> Result<Option<Expr>, SymError> {
    let mut flat = Vec::with_capacity(parts.len());
    let mut stack: Vec<Expr> = parts.into_iter().rev().collect();
    while let Some(item) = stack.pop() {
        match item.node() {
            Node::Bool(false) => return Ok(None),
            Node::Bool(true) => continue,
            Node::Logic(crate::expr::LogicOp::And, v) => {
                for c in v.iter().rev() {
                    stack.push(c.clone());
                }
            }
            _ => {
                if !flat.contains(&item) {
                    flat.push(item);
                }
            }
        }
    }
    if flat.is_empty() {
        return Ok(Some(Expr::boolean(true)));
    }
    // Pairwise contradiction check on symbolic/concrete relations sharing operands.
    for i in 0..flat.len() {
        for j in (i + 1)..flat.len() {
            if let Some((op1, op2)) = shared_rel_ops(&flat[i], &flat[j])
                && rel_contradicts(op1, op2)
            {
                return Ok(None);
            }
        }
    }
    // Consistency check under `ctx` and numeric bounds.
    let mut probe = ctx.clone();
    for p in &flat {
        if crate::logic::decide(p, &probe)? == Some(false) {
            return Ok(None);
        }
        if let Err(SymError::Invalid(m)) = crate::assume::assume(p, true, &mut probe)
            && m.contains("Inconsistent")
        {
            return Ok(None);
        }
    }
    // Prune conjuncts implied by the remaining conjuncts (back-to-front so earlier spelling wins).
    for idx in (0..flat.len()).rev() {
        if flat.len() <= 1 {
            break;
        }
        let implied_pairwise = flat.iter().enumerate().any(|(j, other)| {
            j != idx
                && shared_rel_ops(other, &flat[idx])
                    .is_some_and(|(o_other, o_cur)| rel_implies(o_other, o_cur))
        });
        if implied_pairwise {
            flat.remove(idx);
            continue;
        }
        let mut sub = ctx.clone();
        for (j, other) in flat.iter().enumerate() {
            if j != idx {
                let _ = crate::assume::assume(other, true, &mut sub);
            }
        }
        if crate::logic::decide(&flat[idx], &sub)? == Some(true) {
            flat.remove(idx);
        }
    }
    Ok(Some(if flat.len() == 1 {
        flat.pop().unwrap()
    } else {
        Expr::logic(crate::expr::LogicOp::And, flat)
    }))
}

/// Differentiate `piecewise(c1, v1, ..., [otherwise])` branch-by-branch on the open interiors
/// of each branch's effective ordered region (`~c1 & ... & ~c_{k-1} & c_k`), leaving shared
/// boundary/kink points undefined rather than letting lower-priority branches claim them.
fn d_piecewise(args: &[Expr], x: &str, ctx: &Context, next: usize) -> R {
    let (branches, otherwise) = crate::piecewise::split_piecewise(args);
    let any_cond_dep = branches.iter().any(|(c, _)| !free_of(c, x));
    let mut out_args: Vec<Expr> = Vec::with_capacity(args.len());
    let mut prior_neg_open: Vec<Expr> = Vec::new();
    let mut complement_empty = false;

    for (c, v) in &branches {
        let dep = !free_of(c, x);
        if !dep && prior_neg_open.is_empty() {
            out_args.push(c.clone());
            out_args.push(d(v, x, ctx, next)?);
            continue;
        }
        let oc = if dep {
            open_cond_wrt(c, x)
        } else {
            Some(c.clone())
        };
        if let Some(oc) = oc {
            let mut parts = Vec::with_capacity(1 + prior_neg_open.len());
            parts.push(oc);
            parts.extend(prior_neg_open.iter().cloned());
            if let Some(eff_cond) = simplify_open_conjunction(parts, ctx)? {
                out_args.push(eff_cond);
                out_args.push(d(v, x, ctx, next)?);
            }
        }
        if dep {
            if let Some(nc) = open_neg_cond_wrt(c, x) {
                prior_neg_open.push(nc);
            } else {
                // Complement has empty open interior wrt `x` (e.g. `~(x ~= 0)` is `x == 0`),
                // so no later branch or `otherwise` has a non-empty open region.
                complement_empty = true;
                break;
            }
        }
    }

    if !complement_empty && let Some(ow) = otherwise {
        let dow = d(&ow, x, ctx, next)?;
        if !any_cond_dep {
            out_args.push(dow);
        } else if !prior_neg_open.is_empty()
            && let Some(ow_cond) = simplify_open_conjunction(prior_neg_open, ctx)?
        {
            out_args.push(ow_cond);
            out_args.push(dow);
        }
    }
    if out_args.is_empty() {
        return Ok(Expr::nan());
    }
    if out_args.len() == 1 {
        return Ok(out_args.pop().unwrap_or_else(Expr::nan));
    }
    crate::piecewise::eval_piecewise(&out_args, ctx)
}

/// Differentiate `triangularPulse(a, b, c, u)` via heaviside / piecewise.
fn d_triangular_pulse(args: &[Expr], x: &str, ctx: &Context, next: usize) -> R {
    let lim = &ctx.limits;
    let (a, b, c, u) = (&args[0], &args[1], &args[2], &args[3]);
    if free_of(a, x) && free_of(b, x) && free_of(c, x) {
        let du = d(u, x, ctx, next)?;
        if du.is_zero() {
            return Ok(int(0));
        }
        let h = |v: Expr| crate::piecewise::eval_heaviside(&v, ctx);
        let dir = |v: Expr| crate::piecewise::eval_dirac(&[v], ctx);
        let uma = try_sub(u, a, lim)?;
        let umb = try_sub(u, b, lim)?;
        let umc = try_sub(u, c, lim)?;
        if crate::logic::decide(&Expr::rel(RelOp::Eq, a, b), ctx)? == Some(true)
            && crate::logic::decide(&Expr::rel(RelOp::Lt, b, c), ctx)? == Some(true)
        {
            let rect = try_sub(&h(uma.clone())?, &h(umc)?, lim)?;
            let slope = try_div(&rect, &try_sub(c, a, lim)?, lim)?;
            let deriv = try_sub(&dir(uma)?, &slope, lim)?;
            return try_mul(&deriv, &du, lim);
        }
        if crate::logic::decide(&Expr::rel(RelOp::Eq, b, c), ctx)? == Some(true)
            && crate::logic::decide(&Expr::rel(RelOp::Lt, a, b), ctx)? == Some(true)
        {
            let rect = try_sub(&h(uma)?, &h(umc.clone())?, lim)?;
            let slope = try_div(&rect, &try_sub(c, a, lim)?, lim)?;
            let deriv = try_sub(&slope, &dir(umc)?, lim)?;
            return try_mul(&deriv, &du, lim);
        }
        let ha = h(uma)?;
        let hb = h(umb)?;
        let hc = h(umc)?;
        let left = try_div(&try_sub(&ha, &hb, lim)?, &try_sub(b, a, lim)?, lim)?;
        let right = try_div(&try_sub(&hb, &hc, lim)?, &try_sub(c, b, lim)?, lim)?;
        return try_mul(&try_sub(&left, &right, lim)?, &du, lim);
    }
    let pw = crate::piecewise::rewrite_to_piecewise(
        &Expr::func(Func::TriangularPulse, args.to_vec()),
        ctx,
    )?
    .unwrap_or_else(|| Expr::func(Func::TriangularPulse, args.to_vec()));
    d(&pw, x, ctx, next)
}

fn plain_distinct_symbols(args: &[Expr]) -> bool {
    let mut seen: Vec<&str> = Vec::with_capacity(args.len());
    for a in args {
        match a.node() {
            Node::Sym(n) if !seen.contains(&&**n) => seen.push(n),
            _ => return false,
        }
    }
    true
}

/// elem.rs functions kept as named calls: nthroot, atan2, angle, sinc. `None` = not one of them.
fn d_elem_named(
    name: &str,
    args: &[Expr],
    e: &Expr,
    x: &str,
    ctx: &Context,
    next: usize,
) -> Option<R> {
    Some(match (name, args) {
        ("nthroot", [u, n]) => d_nthroot(u, n, e, x, ctx, next),
        ("atan2", [y, xx]) => d_atan2(y, xx, x, ctx, next),
        ("angle", [u]) => d_angle(u, x, ctx, next),
        ("sinc", [u]) => d_sinc(u, x, ctx, next),
        _ => return None,
    })
}

/// nthroot(u, n)' = nthroot(u, n)^(1 - n) * u' / n
fn d_nthroot(u: &Expr, n: &Expr, e: &Expr, x: &str, ctx: &Context, next: usize) -> R {
    let lim = &ctx.limits;
    if !free_of(n, x) {
        return Err(invalid(
            "Unable to differentiate nthroot(x, n) with respect to its degree n.",
        ));
    }
    let du = d(u, x, ctx, next)?;
    let p = try_pow(e, &try_sub(&int(1), n, lim)?, lim)?;
    try_div(&try_mul(&p, &du, lim)?, n, lim)
}

/// atan2(y, x)' = (x*y' - y*x') / (x^2 + y^2)
fn d_atan2(y: &Expr, xx: &Expr, x: &str, ctx: &Context, next: usize) -> R {
    let lim = &ctx.limits;
    let dy = d(y, x, ctx, next)?;
    let dx = d(xx, x, ctx, next)?;
    let num = try_sub(&try_mul(xx, &dy, lim)?, &try_mul(y, &dx, lim)?, lim)?;
    let den = try_add(&try_pow(xx, &int(2), lim)?, &try_pow(y, &int(2), lim)?, lim)?;
    try_div(&num, &den, lim)
}

/// angle(u) = atan2(imag(u), real(u)), u treated as a real-variable function.
fn d_angle(u: &Expr, x: &str, ctx: &Context, next: usize) -> R {
    let lim = &ctx.limits;
    let du = d(u, x, ctx, next)?;
    let re = elem::re_im_ctx(false, u, ctx)?;
    let im = elem::re_im_ctx(true, u, ctx)?;
    let dre = elem::re_im_ctx(false, &du, ctx)?;
    let dim = elem::re_im_ctx(true, &du, ctx)?;
    let num = try_sub(&try_mul(&re, &dim, lim)?, &try_mul(&im, &dre, lim)?, lim)?;
    let den = try_pow(&elem::abs_ctx(u, ctx)?, &int(2), lim)?;
    try_div(&num, &den, lim)
}

/// sinc(u) = sin(pi*u)/(pi*u): (cos(pi*u)/u - sin(pi*u)/(pi*u^2)) * u'
fn d_sinc(u: &Expr, x: &str, ctx: &Context, next: usize) -> R {
    let lim = &ctx.limits;
    let du = d(u, x, ctx, next)?;
    let pu = try_mul(&Expr::pi(), u, lim)?;
    let c = try_div(&elem::trig(Func::Cos, &pu, lim)?, u, lim)?;
    let s = try_div(
        &elem::trig(Func::Sin, &pu, lim)?,
        &try_mul(&pu, u, lim)?,
        lim,
    )?;
    try_mul(&try_sub(&c, &s, lim)?, &du, lim)
}

/// Undefined functions: `diff(f(x), x)` for plain variable arguments, else `D(f)(u)*u'`.
fn d_named(name: &Arc<str>, args: &[Expr], e: &Expr, x: &str, ctx: &Context, next: usize) -> R {
    let lim = &ctx.limits;
    let xe = Expr::sym(x);
    if let Some(r) = d_elem_named(name, args, e, x, ctx, next) {
        return r;
    }
    if &**name == "diff" && !args.is_empty() {
        // An unevaluated derivative of f(vars): one more variable.
        if let Node::Fn(Func::Named(_), inner) = args[0].node()
            && plain_distinct_symbols(inner)
            && args[1..].iter().all(|a| matches!(a.node(), Node::Sym(_)))
        {
            // Partials of a smooth f commute: keep the variables in f's argument order so
            // diff(diff(f, x), y) and diff(diff(f, y), x) are the same tree.
            let mut vars = args[1..].to_vec();
            vars.push(xe);
            let pos = |v: &Expr| inner.iter().position(|a| a == v).unwrap_or(usize::MAX);
            vars.sort_by_key(|v| pos(v));
            let mut v = vec![args[0].clone()];
            v.extend(vars);
            return Ok(Expr::func(Func::Named(name.clone()), v));
        }
    }
    if !name.starts_with("D(") && &**name != "diff" && plain_distinct_symbols(args) {
        return Ok(Expr::call("diff", vec![e.clone(), xe]));
    }
    let mut terms = Vec::with_capacity(args.len());
    for (k, a) in args.iter().enumerate() {
        let da = d(a, x, ctx, next)?;
        if da.is_zero() {
            continue;
        }
        let dname = if args.len() == 1 {
            format!("D({name})")
        } else {
            format!("D([{}], {name})", k + 1)
        };
        let df = Expr::func(Func::Named(Arc::from(dname.as_str())), args.to_vec());
        terms.push(try_mul(&df, &da, lim)?);
    }
    try_add_all(&terms, lim)
}

// ---- argument handling

fn scalar_count(a: &Arg) -> Option<Result<u64, SymError>> {
    let bad = || {
        Err(invalid(
            "Number of derivatives must be a nonnegative integer.",
        ))
    };
    match a {
        Arg::Double { re, im, .. } if re.len() == 1 => {
            let v = re[0];
            let imag = im.as_ref().is_some_and(|i| i[0] != 0.0);
            Some(if imag || !(v >= 0.0 && v.fract() == 0.0) {
                bad()
            } else {
                Ok(v as u64)
            })
        }
        Arg::Logical { data, .. } if data.len() == 1 => Some(Ok(data[0] as u64)),
        Arg::Sym(s) if s.is_scalar() => {
            let n = s.data[0].as_number()?;
            Some(match n.to_ibig().and_then(|i| u64::try_from(&i).ok()) {
                Some(v) => Ok(v),
                None => bad(),
            })
        }
        _ => None,
    }
}

/// Variable names of a vector argument (every element a symbolic variable).
fn var_names(a: &SymArray, what: &str) -> Result<Vec<Arc<str>>, SymError> {
    if a.dims.len() > 2 || (a.rows() > 1 && a.cols() > 1) {
        return Err(invalid(&format!(
            "{what} must be a vector of symbolic variables."
        )));
    }
    a.data
        .iter()
        .map(|e| match e.node() {
            Node::Sym(n) if !n.starts_with('\'') => Ok(n.clone()),
            _ => Err(invalid(&format!(
                "{what} must be a vector of symbolic variables."
            ))),
        })
        .collect()
}

/// `symvar(s)`: all variables, alphabetical (uppercase first).
fn all_vars(s: &SymArray) -> Vec<Arc<str>> {
    let mut names: Vec<Arc<str>> = s.data.iter().flat_map(crate::assume::symbols).collect();
    names.sort();
    names.dedup();
    names
}

/// Default variable of `diff`: symvar(f, 1), the first argument of a symfun, else x.
fn default_var(s: &SymArray) -> Arc<str> {
    if let Some(sf) = SymFun::of(s)
        && let Some(a) = sf.args.first()
    {
        return a.clone();
    }
    match subs::symvar_n(s, 1).first().map(|e| e.node()) {
        Some(Node::Sym(n)) => n.clone(),
        _ => Arc::from("x"),
    }
}

fn with_symfun(f: &SymArray, out: SymArray) -> Result<SymArray, SymError> {
    match SymFun::of(f) {
        Some(sf) => Ok(SymFun::new(sf.args, out)?.into_value()),
        None => Ok(out),
    }
}

/// `diff(f)`, `diff(f, n)`, `diff(f, x)`, `diff(f, x, n)`, `diff(f, n, x)`, `diff(f, x, y, ...)`.
pub fn diff_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if let Some(r) = derivative_at_point(args) {
        return r;
    }
    let f = to_sym(&args[0], ctx)?;
    let mut vars: Vec<Arc<str>> = Vec::new();
    let mut count: Option<u64> = None;
    for a in &args[1..] {
        if let Some(c) = scalar_count(a) {
            if count.is_some() {
                return Err(invalid("Specify the number of derivatives at most once."));
            }
            count = Some(c?);
            continue;
        }
        let s = match a {
            Arg::Sym(s) => s,
            _ => {
                return Err(invalid(
                    "Second and later arguments must be symbolic variables or a nonnegative integer.",
                ));
            }
        };
        if !s.is_scalar() {
            return Err(invalid(
                "Variable must be a scalar symbolic variable. Use jacobian for vectors of variables.",
            ));
        }
        vars.extend(var_names(s, "Variable")?);
    }
    let n = count.unwrap_or(1);
    if n > ctx.limits.max_pow_exp {
        return Err(invalid(&format!(
            "Number of derivatives is too large. The maximum is {}.",
            ctx.limits.max_pow_exp
        )));
    }
    let steps: Vec<(Arc<str>, u64)> = match vars.len() {
        0 => vec![(default_var(&f), n)],
        1 => vec![(vars[0].clone(), n)],
        _ if count.is_some() => {
            return Err(invalid(
                "Specify either several variables or one variable and the number of derivatives.",
            ));
        }
        _ => vars.iter().map(|v| (v.clone(), 1)).collect(),
    };
    let c: &Context = ctx;
    let out = f.map(|e| {
        let mut r = e.clone();
        for (v, k) in &steps {
            r = derivative_n(&r, v, *k, c)?;
        }
        Ok(r)
    })?;
    Ok(vec![Arg::Sym(with_symfun(&f, out)?)])
}

/// `diff(f(a1, ..., ak), v1, ..., vm)` with symbolic arguments where some v is not a plain
/// symbol and every v is one of the a's: this is an unevaluated derivative `diff(f(x), x)`
/// after substitution (subs re-runs every call), so it becomes `D(f)(a)` / `D([i, j], f)(a)`
/// instead of a derivative with respect to a number.
fn derivative_at_point(args: &[Arg]) -> Option<Result<Vec<Out>, SymError>> {
    if args.len() < 2 {
        return None;
    }
    let scalar = |a: &Arg| match a {
        Arg::Sym(s) if s.is_scalar() => Some(s.data[0].clone()),
        _ => None,
    };
    let head = scalar(&args[0])?;
    let (name, fargs) = match head.node() {
        Node::Fn(Func::Named(n), a)
            if !n.starts_with("D(")
                && !matches!(
                    &**n,
                    "diff" | "piecewise" | "in" | "nthroot" | "atan2" | "angle" | "sinc"
                ) =>
        {
            (n.clone(), a.clone())
        }
        _ => return None,
    };
    let vs: Vec<Expr> = args[1..].iter().map(scalar).collect::<Option<_>>()?;
    if vs.iter().all(|v| matches!(v.node(), Node::Sym(_))) {
        return None;
    }
    let mut pos: Vec<usize> = vs
        .iter()
        .map(|v| fargs.iter().position(|a| a == v).map(|k| k + 1))
        .collect::<Option<_>>()?;
    pos.sort_unstable();
    let dname = if fargs.len() == 1 {
        let mut d = name.to_string();
        for _ in &pos {
            d = format!("D({d})");
        }
        d
    } else {
        let list: Vec<String> = pos.iter().map(|k| k.to_string()).collect();
        format!("D([{}], {name})", list.join(", "))
    };
    let e = Expr::func(Func::Named(Arc::from(dname.as_str())), fargs.to_vec());
    Some(Ok(vec![Arg::Sym(SymArray::scalar(e))]))
}

/// Max elements of a jacobian/hessian result (the array.rs cap for built arrays).
const MAX_ELEMS: usize = 100_000_000;

/// m*n checked against overflow and the element cap, before anything is reserved.
pub fn checked_elems(m: usize, n: usize) -> Result<usize, SymError> {
    m.checked_mul(n)
        .filter(|&k| k <= MAX_ELEMS)
        .ok_or_else(|| invalid("Requested array exceeds the maximum size."))
}

fn vars_arg(
    args: &[Arg],
    k: usize,
    f: &SymArray,
    ctx: &Context,
) -> Result<Vec<Arc<str>>, SymError> {
    match args.get(k) {
        None => Ok(all_vars(f)),
        Some(a) => var_names(&to_sym(a, ctx)?, "Second argument"),
    }
}

fn scalar_arg(a: &Arg, ctx: &Context) -> Result<SymArray, SymError> {
    let f = to_sym(a, ctx)?;
    if !f.is_scalar() {
        return Err(invalid("First argument must be a scalar."));
    }
    Ok(f)
}

fn vector_arg(a: &Arg, ctx: &Context) -> Result<SymArray, SymError> {
    let f = to_sym(a, ctx)?;
    if f.dims.len() > 2 || (f.rows() > 1 && f.cols() > 1) {
        return Err(invalid("First argument must be a scalar or a vector."));
    }
    Ok(f)
}

fn nargs(args: &[Arg], min: usize, max: usize) -> Result<(), SymError> {
    if args.len() < min {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > max {
        return Err(invalid("Too many input arguments."));
    }
    Ok(())
}

/// a - b, exactly 0 when a and b are the same tree (the canonical constructors keep
/// `s - s` for a sum s as `s - (s)`, see the d1 report).
fn sub_same(a: &Expr, b: &Expr, lim: &crate::Limits) -> R {
    if a == b {
        return Ok(Expr::int(0));
    }
    try_sub(a, b, lim)
}

fn column(v: Vec<Expr>) -> Result<SymArray, SymError> {
    let n = v.len();
    SymArray::from_vec(v, &[n, 1])
}

/// `jacobian(f, v)`: numel(f)-by-numel(v), entry (i, j) = d f(i) / d v(j); v defaults to symvar(f).
pub fn jacobian_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let f = vector_arg(&args[0], ctx)?;
    let v = vars_arg(args, 1, &f, ctx)?;
    let (m, n) = (f.numel(), v.len());
    let mut data = Vec::with_capacity(checked_elems(m, n)?);
    for x in &v {
        for e in f.data.iter() {
            data.push(derivative(e, x, ctx)?);
        }
    }
    Ok(vec![Arg::Sym(SymArray::from_vec(data, &[m, n])?)])
}

/// `hessian(f, v)`: n-by-n matrix of second derivatives of a scalar f.
pub fn hessian_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let f = scalar_arg(&args[0], ctx)?;
    let v = vars_arg(args, 1, &f, ctx)?;
    let n = v.len();
    let nn = checked_elems(n, n)?;
    let grad: Vec<Expr> = v
        .iter()
        .map(|x| derivative(&f.data[0], x, ctx))
        .collect::<Result<_, _>>()?;
    let mut data = Vec::with_capacity(nn);
    for xj in &v {
        for gi in &grad {
            data.push(derivative(gi, xj, ctx)?);
        }
    }
    Ok(vec![Arg::Sym(SymArray::from_vec(data, &[n, n])?)])
}

/// `gradient(f, v)`: column vector of first derivatives of a scalar f.
pub fn gradient_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let f = scalar_arg(&args[0], ctx)?;
    let v = vars_arg(args, 1, &f, ctx)?;
    let g: Vec<Expr> = v
        .iter()
        .map(|x| derivative(&f.data[0], x, ctx))
        .collect::<Result<_, _>>()?;
    Ok(vec![Arg::Sym(column(g)?)])
}

fn field_vars(args: &[Arg], v: &SymArray, ctx: &Context) -> Result<Vec<Arc<str>>, SymError> {
    match args.get(1) {
        // Doc: X is built from all symbolic variables in V, in symvar(V) order.
        None => Ok(all_vars(v)),
        Some(a) => var_names(&to_sym(a, ctx)?, "Second argument"),
    }
}

/// `curl(V, X)`: 3-by-1 curl of a three-component field; X defaults to symvar(V).
pub fn curl_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let v = vector_arg(&args[0], ctx)?;
    let x = field_vars(args, &v, ctx)?;
    if v.numel() != 3 || x.len() != 3 {
        return Err(invalid(
            "Curl is defined only for vector fields of three components with three variables.",
        ));
    }
    let lim = &ctx.limits;
    let dv = |i: usize, j: usize| derivative(&v.data[i], &x[j], ctx);
    let c1 = sub_same(&dv(2, 1)?, &dv(1, 2)?, lim)?;
    let c2 = sub_same(&dv(0, 2)?, &dv(2, 0)?, lim)?;
    let c3 = sub_same(&dv(1, 0)?, &dv(0, 1)?, lim)?;
    Ok(vec![Arg::Sym(column(vec![c1, c2, c3])?)])
}

/// `divergence(V, X)`: sum of d V(i) / d X(i); X defaults to symvar(V).
pub fn divergence_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let v = vector_arg(&args[0], ctx)?;
    let x = field_vars(args, &v, ctx)?;
    if v.numel() != x.len() {
        return Err(invalid(
            "The vector field and the vector of variables must have the same number of elements.",
        ));
    }
    let terms: Vec<Expr> = v
        .data
        .iter()
        .zip(&x)
        .map(|(e, xi)| derivative(e, xi, ctx))
        .collect::<Result<_, _>>()?;
    let s = try_add_all(&terms, &ctx.limits)?;
    Ok(vec![Arg::Sym(SymArray::scalar(s))])
}

/// `laplacian(f, x)`: sum of second derivatives of a scalar f; x defaults to symvar(f).
pub fn laplacian_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    nargs(args, 1, 2)?;
    let f = scalar_arg(&args[0], ctx)?;
    let v = vars_arg(args, 1, &f, ctx)?;
    let terms: Vec<Expr> = v
        .iter()
        .map(|x| derivative_n(&f.data[0], x, 2, ctx))
        .collect::<Result<_, _>>()?;
    let s = try_add_all(&terms, &ctx.limits)?;
    Ok(vec![Arg::Sym(SymArray::scalar(s))])
}
