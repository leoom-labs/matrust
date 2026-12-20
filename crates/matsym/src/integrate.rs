//! i1 symbolic integration: `int` (indefinite and definite) and `vpaintegral` (MathWorks doc pages
//! for behaviour and printed shapes; values checked with SymPy/mpmath in tests/cases/int.tsv).
//!
//! Rules, tried in order on each subexpression (manual-integration style, after SymPy's
//! manualintegrate): constants, linearity, the table of every elem function with a closed-form
//! antiderivative at a linear argument a*x + b, powers, c^(a*x + b), exp*sin/cos, polynomial times
//! exp/sin/cos/sinh/cosh (repeated parts), polynomial times log/atan/asin/acos/acot/asinh/atanh
//! (parts), powers of sin/cos and tan/sec, rational functions with a denominator of degree <= 2
//! (plus derivative-divides for higher degrees), square roots of quadratics through the standard
//! forms, derivative-divides substitution and expansion. When no rule fits the result is the
//! unevaluated `int(f, x)` / `int(f, x, a, b)` like MATLAB.
//!
//! Definite integrals: F(b) - F(a) when F has no singularity strictly inside (a, b) (bases of
//! negative powers, log arguments, tan/sec/cot/csc poles, checked by sampling for numeric limits);
//! across a singularity the result is Inf/-Inf/NaN by the sign of the integrand. Endpoint and
//! infinite values use direct substitution plus a leading-term rule (exp beats powers beats logs;
//! rational functions by degree). The walk is depth-capped and has a rule budget; every step
//! checks the cancel flag.

use std::cell::Cell;
use std::sync::Arc;

use dashu_ratio::RBig;

use crate::array::SymArray;
use crate::convert;
use crate::diff::derivative;
use crate::elem;
use crate::eval::Context;
use crate::expr::{
    Const, Expr, Func, Node, RelOp, try_add, try_add_all, try_div, try_mul, try_mul_all, try_pow,
    try_sub,
};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;
use crate::poly::{ExpandOpts, expand_expr, numden_expr};
use crate::simplify::apply_fn;
use crate::{SymError, subs};

type R = Result<Expr, SymError>;
type O = Result<Option<Expr>, SymError>;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn int(v: i64) -> Expr {
    Expr::int(v)
}

fn rat(p: i64, q: i64) -> Expr {
    Expr::rational(p, q)
}

/// Max rule applications for one `int` call (keeps substitution searches bounded).
const BUDGET: usize = 4000;
/// Max polynomial degree handled by coefficient lists and repeated parts.
const MAX_DEG: usize = 64;

/// Whether `e` contains the variable `x`.
pub fn free_of(e: &Expr, x: &str) -> bool {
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

/// Replace every occurrence of `old` (structural match) by `new`, re-evaluating on the way up.
pub fn replace(e: &Expr, old: &Expr, new: &Expr, ctx: &Context) -> R {
    rep(e, old, new, ctx, 0)
}

fn rep(e: &Expr, old: &Expr, new: &Expr, ctx: &Context, depth: usize) -> R {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    if e == old {
        return Ok(new.clone());
    }
    let kids = |v: &[Expr]| -> Result<Vec<Expr>, SymError> {
        v.iter().map(|c| rep(c, old, new, ctx, depth + 1)).collect()
    };
    Ok(match e.node() {
        Node::Add(v) => try_add_all(&kids(v)?, lim)?,
        Node::Mul(v) => try_mul_all(&kids(v)?, lim)?,
        Node::Pow(b, p) => try_pow(
            &rep(b, old, new, ctx, depth + 1)?,
            &rep(p, old, new, ctx, depth + 1)?,
            lim,
        )?,
        Node::Fn(f, v) => apply_fn(f, &kids(v)?, lim)?,
        Node::Rel(op, a, b) => Expr::rel(
            *op,
            &rep(a, old, new, ctx, depth + 1)?,
            &rep(b, old, new, ctx, depth + 1)?,
        ),
        _ => e.clone(),
    })
}

/// Integration state for one variable.
pub struct Integrator<'a> {
    pub ctx: &'a Context,
    pub x: Expr,
    pub name: Arc<str>,
    /// 'IgnoreAnalyticConstraints': x^t integrates to x^(t + 1)/(t + 1) without a piecewise.
    pub iac: bool,
    budget: Cell<usize>,
}

impl<'a> Integrator<'a> {
    pub fn new(ctx: &'a Context, name: &str, iac: bool) -> Integrator<'a> {
        Integrator {
            ctx,
            x: Expr::sym(name),
            name: Arc::from(name),
            iac,
            budget: Cell::new(BUDGET),
        }
    }

    fn free(&self, e: &Expr) -> bool {
        free_of(e, &self.name)
    }

    /// Antiderivative of `e`, `None` when no rule fits.
    pub fn antiderivative(&self, e: &Expr) -> O {
        if let Some(r) = self.anti(e, 0)? {
            return Ok(Some(r));
        }
        // i2: rational functions (Hermite + log part), exp/log towers of height 1
        if let Some(r) = crate::integrate_rat::antiderivative(e, &self.name, self.ctx)? {
            return Ok(Some(r));
        }
        // failure path only: a sum mixing i1 and i2 terms, each term through i1 then i2
        let Node::Add(v) = e.node() else {
            return Ok(None);
        };
        let mut out = Vec::with_capacity(v.len());
        for t in v.iter() {
            self.ctx.check_cancel()?;
            let r = match self.anti(t, 0)? {
                Some(r) => r,
                None => match crate::integrate_rat::antiderivative(t, &self.name, self.ctx)? {
                    Some(r) => r,
                    None => return Ok(None),
                },
            };
            out.push(r);
        }
        Ok(Some(try_add_all(&out, &self.ctx.limits)?))
    }

    fn anti(&self, e: &Expr, depth: usize) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        if depth > lim.max_depth / 2 {
            return Ok(None);
        }
        ctx.check_cancel()?;
        let b = self.budget.get();
        if b == 0 {
            return Ok(None);
        }
        self.budget.set(b - 1);
        if self.free(e) {
            if matches!(e.node(), Node::Rel(..) | Node::Logic(..) | Node::Bool(_)) {
                return Err(invalid(
                    "Unable to integrate a logical expression. Use a symbolic expression or function.",
                ));
            }
            return Ok(Some(try_mul(e, &self.x, lim)?));
        }
        let next = depth + 1;
        match e.node() {
            Node::Sym(_) => return Ok(Some(try_div(&try_pow(e, &int(2), lim)?, &int(2), lim)?)),
            Node::Rel(..) | Node::Logic(..) | Node::Bool(_) => {
                return Err(invalid(
                    "Unable to integrate a logical expression. Use a symbolic expression or function.",
                ));
            }
            Node::Add(terms) => {
                let mut out = Vec::with_capacity(terms.len());
                for t in terms {
                    match self.anti(t, next)? {
                        Some(f) => out.push(f),
                        None => return self.fallback(e, next),
                    }
                }
                return Ok(Some(try_add_all(&out, lim)?));
            }
            Node::Mul(fs) => {
                let (c, dep): (Vec<Expr>, Vec<Expr>) =
                    fs.iter().cloned().partition(|f| self.free(f));
                if !c.is_empty() {
                    let cc = try_mul_all(&c, lim)?;
                    let rest = try_mul_all(&dep, lim)?;
                    return match self.anti(&rest, next)? {
                        Some(f) => Ok(Some(try_mul(&cc, &f, lim)?)),
                        None => Ok(None),
                    };
                }
                if let Some(f) = self.product(&dep, next)? {
                    return Ok(Some(f));
                }
            }
            Node::Pow(b, p) => {
                if let Some(f) = self.power(e, b, p, next)? {
                    return Ok(Some(f));
                }
            }
            Node::Fn(f, args) => {
                if *f == Func::Piecewise {
                    let (branches, otherwise) = crate::piecewise::split_piecewise(args);
                    let mut out_args = Vec::with_capacity(args.len());
                    for (c, v) in branches {
                        let Some(av) = self.antiderivative(&v)? else {
                            return Ok(None);
                        };
                        out_args.push(c);
                        out_args.push(av);
                    }
                    if let Some(ow) = otherwise {
                        let Some(aow) = self.antiderivative(&ow)? else {
                            return Ok(None);
                        };
                        out_args.push(aow);
                    }
                    return Ok(Some(crate::piecewise::eval_piecewise(&out_args, ctx)?));
                }
                if *f == Func::Dirac
                    && args.len() == 2
                    && self.free(&args[0])
                    && let Some((a, _)) = self.linear(&args[1])?
                    && let Some(k) = args[0]
                        .as_number()
                        .and_then(|n| n.to_ibig())
                        .and_then(|i| i64::try_from(&i).ok())
                    && k >= 1
                {
                    let prev = if k == 1 {
                        crate::piecewise::eval_dirac(&[args[1].clone()], ctx)?
                    } else {
                        crate::piecewise::eval_dirac(&[int(k - 1), args[1].clone()], ctx)?
                    };
                    return Ok(Some(try_div(&prev, &a, lim)?));
                }
                if *f == Func::RectangularPulse
                    && args.len() == 3
                    && self.free(&args[0])
                    && self.free(&args[1])
                    && let Some((alpha, _)) = self.linear(&args[2])?
                {
                    let (pa, pb, u) = (&args[0], &args[1], &args[2]);
                    let uma = try_sub(u, pa, lim)?;
                    let umb = try_sub(u, pb, lim)?;
                    let ha = crate::piecewise::eval_heaviside(&uma, ctx)?;
                    let hb = crate::piecewise::eval_heaviside(&umb, ctx)?;
                    let num = try_sub(&try_mul(&uma, &ha, lim)?, &try_mul(&umb, &hb, lim)?, lim)?;
                    return Ok(Some(try_div(&num, &alpha, lim)?));
                }
                if *f == Func::TriangularPulse
                    && args.len() == 4
                    && self.free(&args[0])
                    && self.free(&args[1])
                    && self.free(&args[2])
                    && let Some((alpha, _)) = self.linear(&args[3])?
                {
                    let (pa, pb, pc, u) = (&args[0], &args[1], &args[2], &args[3]);
                    let uma = try_sub(u, pa, lim)?;
                    let umb = try_sub(u, pb, lim)?;
                    let umc = try_sub(u, pc, lim)?;
                    let ha = crate::piecewise::eval_heaviside(&uma, ctx)?;
                    let hb = crate::piecewise::eval_heaviside(&umb, ctx)?;
                    let hc = crate::piecewise::eval_heaviside(&umc, ctx)?;
                    let two = int(2);
                    let num = if crate::logic::decide(&Expr::rel(RelOp::Eq, pa, pb), ctx)?
                        == Some(true)
                        && crate::logic::decide(&Expr::rel(RelOp::Lt, pb, pc), ctx)? == Some(true)
                    {
                        let cma = try_sub(pc, pa, lim)?;
                        let area = try_div(&cma, &two, lim)?;
                        let cmu2 = try_pow(&try_sub(pc, u, lim)?, &two, lim)?;
                        let d2 = try_mul(&two, &cma, lim)?;
                        let t1 =
                            try_mul(&try_sub(&area, &try_div(&cmu2, &d2, lim)?, lim)?, &ha, lim)?;
                        let t2 =
                            try_mul(&try_div(&try_pow(&umc, &two, lim)?, &d2, lim)?, &hc, lim)?;
                        try_add(&t1, &t2, lim)?
                    } else if crate::logic::decide(&Expr::rel(RelOp::Eq, pb, pc), ctx)?
                        == Some(true)
                        && crate::logic::decide(&Expr::rel(RelOp::Lt, pa, pb), ctx)? == Some(true)
                    {
                        let cma = try_sub(pc, pa, lim)?;
                        let area = try_div(&cma, &two, lim)?;
                        let uma2 = try_pow(&uma, &two, lim)?;
                        let d2 = try_mul(&two, &cma, lim)?;
                        let q = try_div(&uma2, &d2, lim)?;
                        let t1 = try_mul(&q, &ha, lim)?;
                        let t2 = try_mul(&try_sub(&area, &q, lim)?, &hc, lim)?;
                        try_add(&t1, &t2, lim)?
                    } else {
                        let bma = try_sub(pb, pa, lim)?;
                        let cmb = try_sub(pc, pb, lim)?;
                        let cma = try_sub(pc, pa, lim)?;
                        let t1 = try_mul(
                            &try_div(&try_pow(&uma, &two, lim)?, &try_mul(&two, &bma, lim)?, lim)?,
                            &ha,
                            lim,
                        )?;
                        let t2 = try_mul(
                            &try_div(
                                &try_mul(&cma, &try_pow(&umb, &two, lim)?, lim)?,
                                &try_mul_all(&[two.clone(), bma, cmb.clone()], lim)?,
                                lim,
                            )?,
                            &hb,
                            lim,
                        )?;
                        let t3 = try_mul(
                            &try_div(&try_pow(&umc, &two, lim)?, &try_mul(&two, &cmb, lim)?, lim)?,
                            &hc,
                            lim,
                        )?;
                        try_add(&try_sub(&t1, &t2, lim)?, &t3, lim)?
                    };
                    return Ok(Some(try_div(&num, &alpha, lim)?));
                }
                if args.len() == 1
                    && let Some((a, _)) = self.linear(&args[0])?
                    && let Some(t) = self.table(f, &args[0])?
                {
                    return Ok(Some(try_div(&t, &a, lim)?));
                }
                if *f == Func::Exp
                    && args.len() == 1
                    && let Some(r) = self.gaussian_exp(&args[0])?
                {
                    return Ok(Some(r));
                }
                if args.len() == 1
                    && let Some(r) = self.parts_inverse(&int(1), e, next)?
                {
                    return Ok(Some(r));
                }
            }
            _ => {}
        }
        self.fallback(e, next)
    }

    /// Rational functions, sqrt forms, derivative-divides, then expansion.
    fn fallback(&self, e: &Expr, depth: usize) -> O {
        if let Some(r) = self.rational(e, depth)? {
            return Ok(Some(r));
        }
        if let Some(r) = self.substitution(e, depth)? {
            return Ok(Some(r));
        }
        let ex = expand_expr(e, ExpandOpts::default(), self.ctx)?;
        if ex != *e && ex.size() <= 4 * e.size() + 64 {
            return self.anti(&ex, depth + 1);
        }
        Ok(None)
    }

    /// `Some((a, b))` when `u = a*x + b` with a, b free of x and a != 0.
    fn linear(&self, u: &Expr) -> Result<Option<(Expr, Expr)>, SymError> {
        let lim = &self.ctx.limits;
        let a = derivative(u, &self.name, self.ctx)?;
        if a.is_zero() || !self.free(&a) {
            return Ok(None);
        }
        let b = try_sub(u, &try_mul(&a, &self.x, lim)?, lim)?;
        let b = expand_expr(&b, ExpandOpts::default(), self.ctx)?;
        if !self.free(&b) {
            return Ok(None);
        }
        Ok(Some((a, b)))
    }

    /// Antiderivative of f(u) with respect to u (the caller divides by u').
    fn table(&self, f: &Func, u: &Expr) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        let tr = |g: Func, v: &Expr| elem::trig(g, v, lim);
        let hy = |g: Func, v: &Expr| elem::hyp(g, v, lim);
        let log = |v: &Expr| elem::log_ctx(v, ctx);
        let sqrt = |v: &Expr| try_pow(v, &rat(1, 2), lim);
        let u2 = try_pow(u, &int(2), lim)?;
        let half = rat(1, 2);
        let mul = |a: &Expr, b: &Expr| try_mul(a, b, lim);
        Ok(Some(match f {
            Func::Sin => -tr(Func::Cos, u)?,
            Func::Cos => tr(Func::Sin, u)?,
            Func::Tan => -log(&tr(Func::Cos, u)?)?,
            Func::Cot => log(&tr(Func::Sin, u)?)?,
            Func::Sec => log(&try_add(&tr(Func::Sec, u)?, &tr(Func::Tan, u)?, lim)?)?,
            Func::Csc => log(&tr(Func::Tan, &mul(u, &half)?)?)?,
            Func::Asin => try_add(
                &mul(u, &elem::inv_trig(Func::Asin, u, lim)?)?,
                &sqrt(&try_sub(&int(1), &u2, lim)?)?,
                lim,
            )?,
            Func::Acos => try_sub(
                &mul(u, &elem::inv_trig(Func::Acos, u, lim)?)?,
                &sqrt(&try_sub(&int(1), &u2, lim)?)?,
                lim,
            )?,
            Func::Atan => try_sub(
                &mul(u, &elem::inv_trig(Func::Atan, u, lim)?)?,
                &mul(&half, &log(&try_add(&u2, &int(1), lim)?)?)?,
                lim,
            )?,
            Func::Acot => try_add(
                &mul(u, &elem::inv_trig(Func::Acot, u, lim)?)?,
                &mul(&half, &log(&try_add(&u2, &int(1), lim)?)?)?,
                lim,
            )?,
            Func::Sinh => hy(Func::Cosh, u)?,
            Func::Cosh => hy(Func::Sinh, u)?,
            Func::Tanh => log(&hy(Func::Cosh, u)?)?,
            Func::Coth => log(&hy(Func::Sinh, u)?)?,
            Func::Sech => mul(
                &int(2),
                &elem::inv_trig(Func::Atan, &hy(Func::Tanh, &mul(u, &half)?)?, lim)?,
            )?,
            Func::Csch => log(&hy(Func::Tanh, &mul(u, &half)?)?)?,
            Func::Asinh => try_sub(
                &mul(u, &hy(Func::Asinh, u)?)?,
                &sqrt(&try_add(&u2, &int(1), lim)?)?,
                lim,
            )?,
            Func::Acosh => try_sub(
                &mul(u, &hy(Func::Acosh, u)?)?,
                &mul(
                    &sqrt(&try_sub(u, &int(1), lim)?)?,
                    &sqrt(&try_add(u, &int(1), lim)?)?,
                )?,
                lim,
            )?,
            Func::Atanh => try_add(
                &mul(u, &hy(Func::Atanh, u)?)?,
                &mul(&half, &log(&try_sub(&int(1), &u2, lim)?)?)?,
                lim,
            )?,
            Func::Acoth => try_add(
                &mul(u, &hy(Func::Acoth, u)?)?,
                &mul(&half, &log(&try_sub(&u2, &int(1), lim)?)?)?,
                lim,
            )?,
            Func::Exp => elem::exp(u, lim)?,
            Func::Log => try_sub(&mul(u, &log(u)?)?, u, lim)?,
            // u*abs(u)/2 and abs(u) hold only for real u: real numeric a and b in u = a*x + b
            Func::Abs | Func::Sign => {
                let Some((a, b)) = self.linear(u)? else {
                    return Ok(None);
                };
                if numeric(&a, ctx).is_none() || (!b.is_zero() && numeric(&b, ctx).is_none()) {
                    return Ok(None);
                }
                if *f == Func::Abs {
                    mul(&half, &mul(u, &elem::abs_ctx(u, ctx)?)?)?
                } else {
                    elem::abs_ctx(u, ctx)?
                }
            }
            // u*asec(u) - log(u + u*sqrt(1 - 1/u^2)) (u*sqrt(1 - 1/u^2) = sign(u)*sqrt(u^2 - 1))
            Func::Asec | Func::Acsc => {
                let w = sqrt(&try_sub(&int(1), &try_pow(u, &int(-2), lim)?, lim)?)?;
                let l = log(&try_add(u, &mul(u, &w)?, lim)?)?;
                let t = mul(u, &elem::inv_trig(f.clone(), u, lim)?)?;
                if *f == Func::Asec {
                    try_sub(&t, &l, lim)?
                } else {
                    try_add(&t, &l, lim)?
                }
            }
            // u*asech(u) - atan(sqrt(1/u - 1)*sqrt(1/u + 1)): differentiates back to asech on the
            // whole line (u*asech(u) + asin(u) is wrong for u < 0: mpmath at -2, -3, -4).
            Func::Asech => {
                let inv = try_div(&int(1), u, lim)?;
                let w = mul(
                    &sqrt(&try_sub(&inv, &int(1), lim)?)?,
                    &sqrt(&try_add(&inv, &int(1), lim)?)?,
                )?;
                try_sub(
                    &mul(u, &hy(Func::Asech, u)?)?,
                    &elem::inv_trig(Func::Atan, &w, lim)?,
                    lim,
                )?
            }
            // u*acsch(u) + log(u + u*sqrt(1 + 1/u^2))
            Func::Acsch => {
                let w = sqrt(&try_add(&int(1), &try_pow(u, &int(-2), lim)?, lim)?)?;
                try_add(
                    &mul(u, &hy(Func::Acsch, u)?)?,
                    &log(&try_add(u, &mul(u, &w)?, lim)?)?,
                    lim,
                )?
            }
            Func::Heaviside => mul(u, &Expr::func(Func::Heaviside, vec![u.clone()]))?,
            Func::Dirac => Expr::func(Func::Heaviside, vec![u.clone()]),
            Func::Erf => {
                let spi = sqrt(&Expr::pi())?;
                let emu2 = elem::exp(&try_mul(&int(-1), &u2, lim)?, lim)?;
                try_add(
                    &mul(u, &crate::specfn::eval_erf(u, ctx)?)?,
                    &try_div(&emu2, &spi, lim)?,
                    lim,
                )?
            }
            Func::Erfc => {
                let spi = sqrt(&Expr::pi())?;
                let emu2 = elem::exp(&try_mul(&int(-1), &u2, lim)?, lim)?;
                try_sub(
                    &mul(u, &crate::specfn::eval_erfc(u, ctx)?)?,
                    &try_div(&emu2, &spi, lim)?,
                    lim,
                )?
            }
            Func::Erfi => {
                let spi = sqrt(&Expr::pi())?;
                let eu2 = elem::exp(&u2, lim)?;
                try_sub(
                    &mul(u, &crate::specfn::eval_erfi(u, ctx)?)?,
                    &try_div(&eu2, &spi, lim)?,
                    lim,
                )?
            }
            _ => return Ok(None),
        }))
    }

    /// Antiderivative of `exp(p*x^2 + q*x + r)` via `erf` (negative `p`) or `erfi` (positive `p`).
    fn gaussian_exp(&self, u: &Expr) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        let d1 = derivative(u, &self.name, ctx)?;
        let d2 = derivative(&d1, &self.name, ctx)?;
        if d2.is_zero() || !self.free(&d2) {
            return Ok(None);
        }
        let p = try_div(&d2, &int(2), lim)?;
        let q = expand_expr(
            &try_sub(&d1, &try_mul(&d2, &self.x, lim)?, lim)?,
            ExpandOpts::default(),
            ctx,
        )?;
        if !self.free(&q) {
            return Ok(None);
        }
        let x2 = try_pow(&self.x, &int(2), lim)?;
        let r = expand_expr(
            &try_sub(
                u,
                &try_add(&try_mul(&p, &x2, lim)?, &try_mul(&q, &self.x, lim)?, lim)?,
                lim,
            )?,
            ExpandOpts::default(),
            ctx,
        )?;
        if !self.free(&r) {
            return Ok(None);
        }
        // Complete the square: p*x^2 + q*x + r = p*(x + q/(2*p))^2 + (r - q^2/(4*p))
        let w = if q.is_zero() {
            self.x.clone()
        } else {
            try_add(&self.x, &try_div(&q, &d2, lim)?, lim)?
        };
        let shift_const = if q.is_zero() {
            r
        } else {
            let q2 = try_pow(&q, &int(2), lim)?;
            let four_p = try_mul(&int(4), &p, lim)?;
            try_sub(&r, &try_div(&q2, &four_p, lim)?, lim)?
        };
        let c_exp = if shift_const.is_zero() {
            int(1)
        } else {
            elem::exp(&shift_const, lim)?
        };
        let spi = try_pow(&Expr::pi(), &rat(1, 2), lim)?;
        let neg_p =
            elem::could_extract_minus(&p) || crate::assume::is_negative(&p, ctx) == Some(true);
        let (a, is_erf) = if neg_p {
            (try_mul(&int(-1), &p, lim)?, true)
        } else {
            (p, false)
        };
        let sa = elem::sqrt_ctx(&a, ctx)?;
        let arg = try_mul(&sa, &w, lim)?;
        let ef = if is_erf {
            crate::specfn::eval_erf(&arg, ctx)?
        } else {
            crate::specfn::eval_erfi(&arg, ctx)?
        };
        let res = try_div(
            &try_mul_all(&[c_exp, spi, ef], lim)?,
            &try_mul(&int(2), &sa, lim)?,
            lim,
        )?;
        Ok(Some(res))
    }

    /// Powers b^p.
    fn power(&self, e: &Expr, b: &Expr, p: &Expr, depth: usize) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        if self.free(p) {
            if let Some((a, _)) = self.linear(b)? {
                if p.as_number().is_some_and(|n| n.is_minus_one()) {
                    return Ok(Some(try_div(&elem::log_ctx(b, ctx)?, &a, lim)?));
                }
                let p1 = try_add(p, &int(1), lim)?;
                let main = try_div(&try_pow(b, &p1, lim)?, &try_mul(&a, &p1, lim)?, lim)?;
                if p.as_number().is_none() && !self.iac {
                    // Doc shape: piecewise(t == -1, log(x), t ~= -1, x^(t + 1)/(t + 1)).
                    let lg = try_div(&elem::log_ctx(b, ctx)?, &a, lim)?;
                    let m1 = int(-1);
                    return Ok(Some(crate::piecewise::eval_piecewise(
                        &[
                            Expr::rel(RelOp::Eq, p, &m1),
                            lg,
                            Expr::rel(RelOp::Ne, p, &m1),
                            main,
                        ],
                        ctx,
                    )?));
                }
                return Ok(Some(main));
            }
            if let Some(r) = self.sqrt_quadratic(b, p)? {
                return Ok(Some(r));
            }
            if let Some(r) = self.inverse_power(e, b, p, depth)? {
                return Ok(Some(r));
            }
            if let Some(r) = self.trig_powers(std::slice::from_ref(e), depth)? {
                return Ok(Some(r));
            }
        } else if self.free(b)
            && let Some((a, _)) = self.linear(p)?
        {
            // b^(a*x + c) = exp(log(b)*(a*x + c))
            let lb = elem::log_ctx(b, ctx)?;
            return Ok(Some(try_div(e, &try_mul(&a, &lb, lim)?, lim)?));
        }
        Ok(None)
    }

    /// log(u)^n, asin(u)^n, ... (u linear, 2 <= n <= 16): x*g^n - int(x*n*g^(n-1)*g').
    fn inverse_power(&self, e: &Expr, b: &Expr, p: &Expr, depth: usize) -> O {
        let lim = &self.ctx.limits;
        let n = p
            .as_number()
            .and_then(|n| n.to_ibig())
            .and_then(|i| i64::try_from(&i).ok());
        if !n.is_some_and(|n| (2..=16).contains(&n)) {
            return Ok(None);
        }
        let ok = match b.node() {
            Node::Fn(Func::Log | Func::Asin | Func::Acos | Func::Atan | Func::Asinh, a) => {
                a.len() == 1 && self.linear(&a[0])?.is_some()
            }
            _ => false,
        };
        if !ok {
            return Ok(None);
        }
        let de = derivative(e, &self.name, self.ctx)?;
        let rest = try_mul(&self.x, &de, lim)?;
        match self.anti(&rest, depth + 1)? {
            Some(r) => Ok(Some(tidy(
                &try_sub(&try_mul(&self.x, e, lim)?, &r, lim)?,
                self.ctx,
            )?)),
            None => Ok(None),
        }
    }

    /// Products of x-dependent factors.
    fn product(&self, fs: &[Expr], depth: usize) -> O {
        let lim = &self.ctx.limits;
        let exps: Vec<&Expr> = fs
            .iter()
            .filter(|f| matches!(f.node(), Node::Fn(Func::Exp, a) if a.len() == 1))
            .collect();
        if exps.len() >= 2 {
            let mut args = Vec::new();
            let mut rest = Vec::new();
            for f in fs {
                match f.node() {
                    Node::Fn(Func::Exp, a) if a.len() == 1 => args.push(a[0].clone()),
                    _ => rest.push(f.clone()),
                }
            }
            rest.push(elem::exp(&try_add_all(&args, lim)?, lim)?);
            let merged = try_mul_all(&rest, lim)?;
            return self.anti(&merged, depth + 1);
        }
        if let Some(r) = self.exp_trig(fs)? {
            return Ok(Some(r));
        }
        if let Some(r) = self.trig_powers(fs, depth)? {
            return Ok(Some(r));
        }
        // g(x)*heaviside(a*x + b): (G(x) - G(-b/a))*heaviside(a*x + b) when G(-b/a) is finite.
        if let Some(idx) = fs
            .iter()
            .position(|f| matches!(f.node(), Node::Fn(Func::Heaviside, a) if a.len() == 1))
        {
            let Node::Fn(Func::Heaviside, hargs) = fs[idx].node() else {
                unreachable!()
            };
            if let Some((alpha, beta)) = self.linear(&hargs[0])? {
                let rest: Vec<Expr> = fs
                    .iter()
                    .enumerate()
                    .filter(|(k, _)| *k != idx)
                    .map(|(_, f)| f.clone())
                    .collect();
                let g = try_mul_all(&rest, lim)?;
                if let Some(big_g) = self.anti(&g, depth + 1)? {
                    let root = try_div(&try_mul(&int(-1), &beta, lim)?, &alpha, lim)?;
                    let gc = subs::subs_map_ctx(
                        &big_g,
                        &[(self.x.clone(), root)],
                        &mut self.ctx.clone(),
                    )?;
                    if !gc.is_nan() && gc.inf_sign().is_none() {
                        let diff = try_sub(&big_g, &gc, lim)?;
                        return Ok(Some(try_mul(&diff, &fs[idx], lim)?));
                    }
                }
            }
        }
        // polynomial part times one other factor: parts
        let mut polys = Vec::new();
        let mut other = Vec::new();
        for f in fs {
            if self.poly_coeffs(f)?.is_some() {
                polys.push(f.clone());
            } else {
                other.push(f.clone());
            }
        }
        if let [p, g] = &other[..]
            && polys.is_empty()
        {
            for (p, g) in [(p, g), (g, p)] {
                if let Node::Pow(b, k) = p.node()
                    && *b == self.x
                    && k.as_number()
                        .is_some_and(|n| n.is_real() && !n.is_minus_one())
                    && let Some(r) = self.parts_inverse(p, g, depth)?
                {
                    return Ok(Some(r));
                }
            }
        }
        if other.len() == 1 && !polys.is_empty() {
            let p = try_mul_all(&polys, lim)?;
            let g = &other[0];
            if let Some(r) = self.parts_forward(&p, g, depth)? {
                return Ok(Some(r));
            }
            if let Some(r) = self.parts_inverse(&p, g, depth)? {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    /// p(x)*g(u), g in exp/sin/cos/sinh/cosh/c^u: p*G - int(p'*G).
    fn parts_forward(&self, p: &Expr, g: &Expr, depth: usize) -> O {
        let lim = &self.ctx.limits;
        let ok = match g.node() {
            Node::Fn(Func::Exp | Func::Sin | Func::Cos | Func::Sinh | Func::Cosh, a) => {
                a.len() == 1 && self.linear(&a[0])?.is_some()
            }
            Node::Pow(b, e) => self.free(b) && self.linear(e)?.is_some(),
            _ => false,
        };
        if !ok || self.poly_coeffs(p)?.is_none_or(|c| c.len() > MAX_DEG) {
            return Ok(None);
        }
        let Some(gi) = self.anti(g, depth + 1)? else {
            return Ok(None);
        };
        let dp = derivative(p, &self.name, self.ctx)?;
        let first = try_mul(p, &gi, lim)?;
        if dp.is_zero() {
            return Ok(Some(first));
        }
        let rest = expand_expr(&try_mul(&dp, &gi, lim)?, ExpandOpts::default(), self.ctx)?;
        match self.anti(&rest, depth + 1)? {
            Some(r) => Ok(Some(tidy(&try_sub(&first, &r, lim)?, self.ctx)?)),
            None => Ok(None),
        }
    }

    /// p(x)*g(x), g in log/atan/asin/acos/acot/asinh/atanh/acosh: P*g - int(P*g').
    fn parts_inverse(&self, p: &Expr, g: &Expr, depth: usize) -> O {
        let lim = &self.ctx.limits;
        let ok = matches!(
            g.node(),
            Node::Fn(
                Func::Log
                    | Func::Atan
                    | Func::Asin
                    | Func::Acos
                    | Func::Acot
                    | Func::Asinh
                    | Func::Atanh
                    | Func::Acosh
                    | Func::Acoth,
                a
            ) if a.len() == 1
        );
        let monomial = matches!(p.node(), Node::Pow(b, _) if *b == self.x);
        if !ok || !monomial && self.poly_coeffs(p)?.is_none_or(|c| c.len() > MAX_DEG) {
            return Ok(None);
        }
        let Some(pi) = self.anti(p, depth + 1)? else {
            return Ok(None);
        };
        let dg = derivative(g, &self.name, self.ctx)?;
        let rest = try_mul(&pi, &dg, lim)?;
        match self.anti(&rest, depth + 1)? {
            Some(r) => Ok(Some(try_sub(&try_mul(&pi, g, lim)?, &r, lim)?)),
            None => Ok(None),
        }
    }

    /// exp(a*x + b)*sin(c*x + d) or *cos(c*x + d).
    fn exp_trig(&self, fs: &[Expr]) -> O {
        let lim = &self.ctx.limits;
        let [f1, f2] = fs else {
            return Ok(None);
        };
        let (ex, tr) = match (f1.node(), f2.node()) {
            (Node::Fn(Func::Exp, _), Node::Fn(Func::Sin | Func::Cos, _)) => (f1, f2),
            (Node::Fn(Func::Sin | Func::Cos, _), Node::Fn(Func::Exp, _)) => (f2, f1),
            _ => return Ok(None),
        };
        let (Node::Fn(_, ea), Node::Fn(tf, ta)) = (ex.node(), tr.node()) else {
            return Ok(None);
        };
        let (Some((a, _)), Some((c, _))) = (self.linear(&ea[0])?, self.linear(&ta[0])?) else {
            return Ok(None);
        };
        let s = elem::trig(Func::Sin, &ta[0], lim)?;
        let co = elem::trig(Func::Cos, &ta[0], lim)?;
        let den = try_add(
            &try_pow(&a, &int(2), lim)?,
            &try_pow(&c, &int(2), lim)?,
            lim,
        )?;
        if den.is_zero() {
            return Ok(None);
        }
        let num = if *tf == Func::Sin {
            try_sub(&try_mul(&a, &s, lim)?, &try_mul(&c, &co, lim)?, lim)?
        } else {
            try_add(&try_mul(&a, &co, lim)?, &try_mul(&c, &s, lim)?, lim)?
        };
        Ok(Some(try_div(&try_mul(ex, &num, lim)?, &den, lim)?))
    }

    /// Ascending coefficients of a polynomial in x (coefficients free of x).
    fn poly_coeffs(&self, e: &Expr) -> Result<Option<Vec<Expr>>, SymError> {
        let lim = &self.ctx.limits;
        if self.free(e) {
            return Ok(Some(vec![e.clone()]));
        }
        let ex = expand_expr(e, ExpandOpts::default(), self.ctx)?;
        let terms: Vec<Expr> = match ex.node() {
            Node::Add(v) => v.clone(),
            _ => vec![ex.clone()],
        };
        let mut out: Vec<Vec<Expr>> = Vec::new();
        for t in &terms {
            let (k, c) = match self.monomial(t)? {
                Some(kc) => kc,
                None => return Ok(None),
            };
            if k >= MAX_DEG {
                return Ok(None);
            }
            if out.len() <= k {
                out.resize(k + 1, Vec::new());
            }
            out[k].push(c);
        }
        let mut res = Vec::with_capacity(out.len());
        for v in out {
            res.push(try_add_all(&v, lim)?);
        }
        while res.len() > 1 && res.last().is_some_and(|c| c.is_zero()) {
            res.pop();
        }
        Ok(Some(res))
    }

    /// `Some((k, c))` when `t = c*x^k`.
    fn monomial(&self, t: &Expr) -> Result<Option<(usize, Expr)>, SymError> {
        let lim = &self.ctx.limits;
        if self.free(t) {
            return Ok(Some((0, t.clone())));
        }
        let pw = |f: &Expr| -> Option<usize> {
            match f.node() {
                Node::Sym(n) if *n == self.name => Some(1),
                Node::Pow(b, p) if *b == self.x => {
                    let n = p.as_number()?;
                    if !n.is_integer() || n.is_negative() {
                        return None;
                    }
                    usize::try_from(&n.to_ibig()?).ok()
                }
                _ => None,
            }
        };
        if let Some(k) = pw(t) {
            return Ok(Some((k, int(1))));
        }
        if let Node::Mul(fs) = t.node() {
            let mut k = None;
            let mut cs = Vec::new();
            for f in fs {
                if self.free(f) {
                    cs.push(f.clone());
                } else if k.is_none()
                    && let Some(j) = pw(f)
                {
                    k = Some(j);
                } else {
                    return Ok(None);
                }
            }
            if let Some(k) = k {
                return Ok(Some((k, try_mul_all(&cs, lim)?)));
            }
        }
        Ok(None)
    }

    fn poly_from_coeffs(&self, c: &[Expr], v: &Expr) -> R {
        let lim = &self.ctx.limits;
        let mut terms = Vec::with_capacity(c.len());
        for (k, ck) in c.iter().enumerate() {
            terms.push(try_mul(ck, &try_pow(v, &int(k as i64), lim)?, lim)?);
        }
        try_add_all(&terms, lim)
    }

    /// N/D with polynomial N, D: division, then the denominator of degree 1 or 2.
    fn rational(&self, e: &Expr, depth: usize) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        let (n, d) = numden_expr(e, ctx)?;
        if self.free(&d) {
            return Ok(None);
        }
        let (Some(nc), Some(dc)) = (self.poly_coeffs(&n)?, self.poly_coeffs(&d)?) else {
            return Ok(None);
        };
        let dd = dc.len() - 1;
        if dd == 0 {
            return Ok(None);
        }
        // polynomial division nc = q*dc + r
        let lead = dc[dd].clone();
        let mut r = nc.clone();
        let mut q = vec![int(0); nc.len().saturating_sub(dd).max(1)];
        while r.len() > dd {
            ctx.check_cancel()?;
            let k = r.len() - 1;
            let c = try_div(&r[k], &lead, lim)?;
            let c = expand_expr(&c, ExpandOpts::default(), ctx)?;
            q[k - dd] = c.clone();
            for (j, dj) in dc.iter().enumerate() {
                let t = try_sub(&r[k - dd + j], &try_mul(&c, dj, lim)?, lim)?;
                r[k - dd + j] = expand_expr(&t, ExpandOpts::default(), ctx)?;
            }
            r.pop();
        }
        while r.len() > 1 && r.last().is_some_and(|c| c.is_zero()) {
            r.pop();
        }
        let mut parts = Vec::new();
        if q.iter().any(|c| !c.is_zero()) {
            let qp = self.poly_from_coeffs(&q, &self.x)?;
            match self.anti(&qp, depth + 1)? {
                Some(f) => parts.push(f),
                None => return Ok(None),
            }
        }
        if !(r.len() == 1 && r[0].is_zero()) {
            let rest = match dd {
                1 => {
                    // r0/(d1*x + d0) = (r0/d1) * log(x + d0/d1)
                    let root = try_div(&dc[0], &dc[1], lim)?;
                    let arg = try_add(&self.x, &root, lim)?;
                    try_mul(
                        &try_div(&r[0], &dc[1], lim)?,
                        &elem::log_ctx(&arg, ctx)?,
                        lim,
                    )?
                }
                2 => match self.quadratic_den(&r, &dc)? {
                    Some(f) => f,
                    None => return self.log_derivative(&n, &d),
                },
                _ => {
                    let re = self.poly_from_coeffs(&r, &self.x)?;
                    match self.log_derivative(&re, &d)? {
                        Some(f) => f,
                        None => match self.partial_fractions(&r, &d, depth)? {
                            Some(f) => f,
                            None => return Ok(None),
                        },
                    }
                }
            };
            parts.push(rest);
        }
        Ok(Some(try_add_all(&parts, lim)?))
    }

    /// r/D for a squarefree D with rational coefficients whose irreducible factors have degree
    /// <= 2: r = sum r_i*D/f_i with r_i = r*(D/f_i)^(-1) mod f_i, each r_i/f_i by the rules above.
    fn partial_fractions(&self, r: &[Expr], d: &Expr, depth: usize) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        let nums = |c: &[Expr]| -> Option<Vec<Number>> {
            c.iter().map(|e| real_num(e).cloned()).collect()
        };
        let Some(rn) = nums(r) else {
            return Ok(None);
        };
        let names = [self.name.to_string()];
        let fs = crate::factor::factor_expr(d, Some(&names), ctx)?;
        let mut lead = Number::one();
        let mut facs: Vec<Vec<Number>> = Vec::new();
        for f in &fs {
            if self.free(f) {
                match real_num(f) {
                    Some(n) => lead = lead.mul(n),
                    None => return Ok(None),
                }
                continue;
            }
            let Some(c) = self.poly_coeffs(f)? else {
                return Ok(None);
            };
            let Some(c) = nums(&c) else {
                return Ok(None);
            };
            if c.len() > 3 || facs.contains(&c) {
                return Ok(None);
            }
            facs.push(c);
        }
        if facs.len() < 2 {
            return Ok(None);
        }
        let inv_lead = match lead.recip() {
            Some(v) => v,
            None => return Ok(None),
        };
        let mut terms = Vec::new();
        for (i, f) in facs.iter().enumerate() {
            ctx.check_cancel()?;
            let mut g = vec![Number::one()];
            for (j, h) in facs.iter().enumerate() {
                if j != i {
                    g = pmul(&g, h);
                }
            }
            let Some(gi) = pinv_mod(&g, f) else {
                return Ok(None);
            };
            let ri = prem(&pmul(&pmul(&rn, &gi), std::slice::from_ref(&inv_lead)), f);
            let to_e = |c: &[Number]| c.iter().map(|n| Expr::num(n.clone())).collect::<Vec<_>>();
            let num = self.poly_from_coeffs(&to_e(&ri), &self.x)?;
            let den = self.poly_from_coeffs(&to_e(f), &self.x)?;
            if num.is_zero() {
                continue;
            }
            match self.anti(&try_div(&num, &den, lim)?, depth + 1)? {
                Some(t) => terms.push(t),
                None => return Ok(None),
            }
        }
        Ok(Some(try_add_all(&terms, lim)?))
    }

    /// N = c*D': c*log(D).
    fn log_derivative(&self, n: &Expr, d: &Expr) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        let dd = derivative(d, &self.name, ctx)?;
        if dd.is_zero() {
            return Ok(None);
        }
        let c = crate::poly::simplify_fraction(&try_div(n, &dd, lim)?, false, ctx)?;
        if !self.free(&c) {
            return Ok(None);
        }
        Ok(Some(try_mul(&c, &elem::log_ctx(d, ctx)?, lim)?))
    }

    /// (p*x + q)/(a*x^2 + b*x + c) with numeric real a, b, c.
    fn quadratic_den(&self, r: &[Expr], dc: &[Expr]) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        let (Some(_), Some(_), Some(_)) = (real_num(&dc[0]), real_num(&dc[1]), real_num(&dc[2]))
        else {
            return Ok(None);
        };
        let (c, b, a) = (&dc[0], &dc[1], &dc[2]);
        let q = r[0].clone();
        let p = r.get(1).cloned().unwrap_or_else(|| int(0));
        let x = &self.x;
        // disc = 4ac - b^2
        let disc = try_sub(
            &try_mul_all(&[int(4), a.clone(), c.clone()], lim)?,
            &try_pow(b, &int(2), lim)?,
            lim,
        )?;
        let s = real_num(&disc).and_then(|n| n.sign()).unwrap_or(0);
        let two_a = try_mul(&int(2), a, lim)?;
        let lin = try_add(&try_mul(&two_a, x, lim)?, b, lim)?; // 2ax + b
        let mut out = Vec::new();
        // p/(2a) * log(a x^2 + b x + c) (monic argument)
        if !p.is_zero() {
            let monic = try_add_all(
                &[
                    try_pow(x, &int(2), lim)?,
                    try_mul(&try_div(b, a, lim)?, x, lim)?,
                    try_div(c, a, lim)?,
                ],
                lim,
            )?;
            if s == 0 {
                let r0 = try_div(b, &two_a, lim)?;
                let lg = elem::log_ctx(&try_add(x, &r0, lim)?, ctx)?;
                out.push(try_mul(&try_div(&p, a, lim)?, &lg, lim)?);
            } else {
                let lg = elem::log_ctx(&monic, ctx)?;
                out.push(try_mul(&try_div(&p, &two_a, lim)?, &lg, lim)?);
            }
        }
        // k = q - p*b/(2a), times int(1/(a x^2 + b x + c))
        let k = try_sub(&q, &try_div(&try_mul(&p, b, lim)?, &two_a, lim)?, lim)?;
        if !k.is_zero() {
            let base = match s {
                1 => {
                    let sq = try_pow(&disc, &rat(1, 2), lim)?;
                    let at = elem::inv_trig(Func::Atan, &try_div(&lin, &sq, lim)?, lim)?;
                    try_mul(&try_div(&int(2), &sq, lim)?, &at, lim)?
                }
                0 => {
                    // -1/(a*(x + b/(2a)))
                    let r0 = try_div(b, &two_a, lim)?;
                    try_div(&int(-1), &try_mul(a, &try_add(x, &r0, lim)?, lim)?, lim)?
                }
                _ => {
                    // 1/sqrt(-disc) * (log(2ax + b - sq) - log(2ax + b + sq)), monic arguments
                    let sq = try_pow(&-disc.clone(), &rat(1, 2), lim)?;
                    let r1 = try_div(&try_sub(b, &sq, lim)?, &two_a, lim)?;
                    let r2 = try_div(&try_add(b, &sq, lim)?, &two_a, lim)?;
                    let l1 = elem::log_ctx(&try_add(x, &r1, lim)?, ctx)?;
                    let l2 = elem::log_ctx(&try_add(x, &r2, lim)?, ctx)?;
                    try_div(&try_sub(&l1, &l2, lim)?, &sq, lim)?
                }
            };
            out.push(try_mul(&k, &base, lim)?);
        }
        Ok(Some(try_add_all(&out, lim)?))
    }

    /// (a x^2 + b x + c)^(1/2) and ^(-1/2) with numeric real a, b, c.
    fn sqrt_quadratic(&self, qd: &Expr, p: &Expr) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        let half = rat(1, 2);
        let mhalf = rat(-1, 2);
        if *p != half && *p != mhalf {
            return Ok(None);
        }
        let Some(dc) = self.poly_coeffs(qd)? else {
            return Ok(None);
        };
        if dc.len() != 3 || dc.iter().any(|c| real_num(c).is_none()) {
            return Ok(None);
        }
        let (c, b, a) = (&dc[0], &dc[1], &dc[2]);
        let x = &self.x;
        // zero discriminant: Q = a*(x - r)^2 and sqrt(Q) = sqrt(a)*|x - r|; the log form below would
        // give log(0) on one side, so leave it to other rules
        let disc0 = try_sub(
            &try_pow(b, &int(2), lim)?,
            &try_mul_all(&[int(4), a.clone(), c.clone()], lim)?,
            lim,
        )?;
        if disc0.is_zero() {
            return Ok(None);
        }
        let sa = real_num(a).and_then(|n| n.sign()).unwrap_or(0);
        let two_a = try_mul(&int(2), a, lim)?;
        let lin = try_add(&try_mul(&two_a, x, lim)?, b, lim)?;
        let sq = try_pow(qd, &half, lim)?;
        // int(Q^(-1/2))
        let inv = if sa > 0 {
            let ra = try_pow(a, &half, lim)?;
            let csgn = real_num(c).and_then(|n| n.sign()).unwrap_or(0);
            if b.is_zero() && csgn > 0 {
                let arg = try_mul(x, &try_pow(&try_div(a, c, lim)?, &half, lim)?, lim)?;
                try_div(&elem::hyp(Func::Asinh, &arg, lim)?, &ra, lim)?
            } else {
                // log(sqrt(a)*x + b/(2 sqrt(a)) + sqrt(Q)) / sqrt(a)
                let t = try_add_all(
                    &[
                        try_mul(&ra, x, lim)?,
                        try_div(b, &try_mul(&int(2), &ra, lim)?, lim)?,
                        sq.clone(),
                    ],
                    lim,
                )?;
                try_div(&elem::log_ctx(&t, ctx)?, &ra, lim)?
            }
        } else {
            // -asin((2ax + b)/sqrt(b^2 - 4ac)) / sqrt(-a)
            let disc = try_sub(
                &try_pow(b, &int(2), lim)?,
                &try_mul_all(&[int(4), a.clone(), c.clone()], lim)?,
                lim,
            )?;
            if real_num(&disc).and_then(|n| n.sign()).unwrap_or(0) <= 0 {
                return Ok(None);
            }
            let arg = try_div(&lin, &try_pow(&disc, &half, lim)?, lim)?;
            let s = elem::inv_trig(Func::Asin, &-arg, lim)?;
            try_div(&s, &try_pow(&-a.clone(), &half, lim)?, lim)?
        };
        if *p == mhalf {
            return Ok(Some(inv));
        }
        // int(sqrt(Q)) = (2ax + b) sqrt(Q)/(4a) + (4ac - b^2)/(8a) int(Q^(-1/2))
        let t1 = try_div(&try_mul(&lin, &sq, lim)?, &try_mul(&int(4), a, lim)?, lim)?;
        let k = try_div(
            &try_sub(
                &try_mul_all(&[int(4), a.clone(), c.clone()], lim)?,
                &try_pow(b, &int(2), lim)?,
                lim,
            )?,
            &try_mul(&int(8), a, lim)?,
            lim,
        )?;
        Ok(Some(try_add(&t1, &try_mul(&k, &inv, lim)?, lim)?))
    }

    /// sin(u)^m*cos(u)^n and tan(u)^m*sec(u)^n with one linear u and integer m, n >= 0.
    fn trig_powers(&self, fs: &[Expr], depth: usize) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        let mut u: Option<Expr> = None;
        let mut ex = [0usize; 4]; // sin, cos, tan, sec
        for f in fs {
            let (g, k) = match f.node() {
                Node::Fn(_, a) if a.len() == 1 => (f.clone(), 1usize),
                Node::Pow(b, p) => {
                    let Some(n) = p.as_number() else {
                        return Ok(None);
                    };
                    if !n.is_integer() || n.is_negative() {
                        return Ok(None);
                    }
                    let Some(k) = n.to_ibig().and_then(|i| usize::try_from(&i).ok()) else {
                        return Ok(None);
                    };
                    if k > MAX_DEG {
                        return Ok(None);
                    }
                    (b.clone(), k)
                }
                _ => return Ok(None),
            };
            let Node::Fn(fun, a) = g.node() else {
                return Ok(None);
            };
            if a.len() != 1 {
                return Ok(None);
            }
            match &u {
                None => u = Some(a[0].clone()),
                Some(v) if *v == a[0] => {}
                _ => return Ok(None),
            }
            let slot = match fun {
                Func::Sin => 0,
                Func::Cos => 1,
                Func::Tan => 2,
                Func::Sec => 3,
                _ => return Ok(None),
            };
            ex[slot] += k;
        }
        let Some(u) = u else {
            return Ok(None);
        };
        let Some((a, _)) = self.linear(&u)? else {
            return Ok(None);
        };
        let [m, n, tm, sn] = ex;
        if (m + n > 0) == (tm + sn > 0) || m + n + tm + sn < 2 {
            return Ok(None);
        }
        let t = Expr::sym("'t");
        let ti = Integrator::new(ctx, "'t", self.iac);
        ti.budget.set(self.budget.get());
        let one_m_t2 = try_sub(&int(1), &try_pow(&t, &int(2), lim)?, lim)?;
        let pw = |b: &Expr, k: usize| try_pow(b, &int(k as i64), lim);
        let sub_back = |poly: &Expr, v: Expr, sign: i64| -> O {
            let pe = expand_expr(poly, ExpandOpts::default(), ctx)?;
            match ti.anti(&pe, depth + 1)? {
                Some(f) => {
                    let f = tidy(&f, ctx)?;
                    let r = replace(&f, &t, &v, ctx)?;
                    Ok(Some(try_div(&try_mul(&int(sign), &r, lim)?, &a, lim)?))
                }
                None => Ok(None),
            }
        };
        let sin = elem::trig(Func::Sin, &u, lim)?;
        let cos = elem::trig(Func::Cos, &u, lim)?;
        let tan = elem::trig(Func::Tan, &u, lim)?;
        let sec = elem::trig(Func::Sec, &u, lim)?;
        if m + n > 0 {
            if m % 2 == 1 {
                let poly = try_mul(&pw(&one_m_t2, (m - 1) / 2)?, &pw(&t, n)?, lim)?;
                return sub_back(&poly, cos, -1);
            }
            if n % 2 == 1 {
                let poly = try_mul(&pw(&one_m_t2, (n - 1) / 2)?, &pw(&t, m)?, lim)?;
                return sub_back(&poly, sin, 1);
            }
            // both even: sin^m (1 - sin^2)^(n/2) as a sum of even sin powers, reduction each
            let poly = expand_expr(
                &try_mul(&pw(&t, m)?, &pw(&one_m_t2, n / 2)?, lim)?,
                ExpandOpts::default(),
                ctx,
            )?;
            let Some(cs) = ti.poly_coeffs(&poly)? else {
                return Ok(None);
            };
            let mut terms = Vec::new();
            for (k, c) in cs.iter().enumerate() {
                if !c.is_zero() {
                    terms.push(try_mul(c, &reduce_sin(&u, &sin, &cos, k, lim)?, lim)?);
                }
            }
            let r = try_div(&try_add_all(&terms, lim)?, &a, lim)?;
            return Ok(Some(tidy(&r, ctx)?));
        }
        let t2 = try_pow(&t, &int(2), lim)?;
        if sn >= 2 && sn % 2 == 0 {
            let poly = try_mul(
                &pw(&t, tm)?,
                &pw(&try_add(&t2, &int(1), lim)?, (sn - 2) / 2)?,
                lim,
            )?;
            return sub_back(&poly, tan, 1);
        }
        if tm % 2 == 1 && sn >= 1 {
            let poly = try_mul(
                &pw(&try_sub(&t2, &int(1), lim)?, (tm - 1) / 2)?,
                &pw(&t, sn - 1)?,
                lim,
            )?;
            return sub_back(&poly, sec, 1);
        }
        if sn == 0 {
            let r = try_div(&reduce_tan(&u, &tan, &cos, tm, ctx)?, &a, lim)?;
            return Ok(Some(tidy(&r, ctx)?));
        }
        // tan even, sec odd: tan^m = (sec^2 - 1)^(m/2)
        let poly = expand_expr(
            &try_mul(
                &pw(&try_sub(&t2, &int(1), lim)?, tm / 2)?,
                &pw(&t, sn)?,
                lim,
            )?,
            ExpandOpts::default(),
            ctx,
        )?;
        let Some(cs) = ti.poly_coeffs(&poly)? else {
            return Ok(None);
        };
        let mut terms = Vec::new();
        for (k, c) in cs.iter().enumerate() {
            if !c.is_zero() {
                terms.push(try_mul(c, &reduce_sec(&u, &sec, &tan, k, ctx)?, lim)?);
            }
        }
        let r = try_div(&try_add_all(&terms, lim)?, &a, lim)?;
        Ok(Some(tidy(&r, ctx)?))
    }

    /// Derivative-divides: e = g(u)*u' for a subexpression u.
    // Port of SymPy integrals.manualintegrate (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
    fn substitution(&self, e: &Expr, depth: usize) -> O {
        let ctx = self.ctx;
        let lim = &ctx.limits;
        let mut cands: Vec<Expr> = Vec::new();
        let mut stack = vec![e.clone()];
        while let Some(t) = stack.pop() {
            if cands.len() > 64 {
                break;
            }
            match t.node() {
                Node::Fn(_, a) => {
                    for c in a {
                        if !self.free(c) && *c != self.x {
                            cands.push(c.clone());
                        }
                        stack.push(c.clone());
                    }
                    if t != *e && !self.free(&t) {
                        cands.push(t.clone());
                    }
                }
                Node::Pow(b, p) => {
                    if !self.free(b) && *b != self.x {
                        cands.push(b.clone());
                    }
                    if !self.free(p) {
                        cands.push(p.clone());
                    }
                    stack.push(b.clone());
                    stack.push(p.clone());
                }
                Node::Mul(v) | Node::Add(v) => stack.extend(v.iter().cloned()),
                _ => {}
            }
        }
        let mut seen: Vec<Expr> = Vec::new();
        let t = Expr::sym("'u");
        // abs/sign/heaviside/dirac rules assume a real argument: substitute only real-valued u
        let real_only = has_real_only(e);
        for u in cands {
            if seen.contains(&u) {
                continue;
            }
            seen.push(u.clone());
            if real_only
                && !eval_at(&u, &self.x, 0.37, ctx)
                    .is_some_and(|(re, im)| re.is_finite() && im == 0.0)
            {
                continue;
            }
            ctx.check_cancel()?;
            if self.budget.get() == 0 {
                return Ok(None);
            }
            let du = derivative(&u, &self.name, ctx)?;
            if du.is_zero() {
                continue;
            }
            let q = try_div(e, &du, lim)?;
            let qt = replace(&q, &u, &t, ctx)?;
            let qt = if self.free(&qt) {
                qt
            } else {
                let s = crate::poly::simplify_fraction(&q, false, ctx)?;
                let st = replace(&s, &u, &t, ctx)?;
                if !self.free(&st) {
                    continue;
                }
                st
            };
            if qt == *e {
                continue;
            }
            // the sub-integration gets half of what is left and is charged what it used
            let ti = Integrator::new(ctx, "'u", self.iac);
            let given = self.budget.get() / 2;
            ti.budget.set(given);
            let r = ti.anti(&qt, depth + 1)?;
            let used = given - ti.budget.get();
            self.budget.set(self.budget.get().saturating_sub(used));
            if let Some(f) = r {
                return Ok(Some(replace(&f, &t, &u, ctx)?));
            }
        }
        Ok(None)
    }
}

/// Distribute numeric products over sums (no function expansion): x - (x/2 - y) -> x/2 + y.
fn has_real_only(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if matches!(
            t.node(),
            Node::Fn(Func::Abs | Func::Sign | Func::Heaviside | Func::Dirac, _)
        ) {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

fn tidy(e: &Expr, ctx: &Context) -> R {
    let o = ExpandOpts {
        arithmetic_only: true,
        ignore_analytic: false,
    };
    let ex = expand_expr(e, o, ctx)?;
    Ok(if ex.size() <= e.size() + 8 {
        ex
    } else {
        e.clone()
    })
}

/// int(sin(u)^k) with respect to u: -sin^(k-1) cos/k + (k-1)/k int(sin^(k-2)).
fn reduce_sin(u: &Expr, sin: &Expr, cos: &Expr, k: usize, lim: &crate::Limits) -> R {
    let mut acc = u.clone(); // k = 0
    let mut j = 0;
    if k % 2 == 1 {
        acc = -cos.clone();
        j = 1;
    }
    while j < k {
        j += 2;
        let jj = j as i64;
        let t = try_div(
            &try_mul(&try_pow(sin, &int(jj - 1), lim)?, cos, lim)?,
            &int(jj),
            lim,
        )?;
        acc = try_add(&-t, &try_mul(&rat(jj - 1, jj), &acc, lim)?, lim)?;
    }
    Ok(acc)
}

/// int(tan(u)^k): tan^(k-1)/(k-1) - int(tan^(k-2)).
fn reduce_tan(u: &Expr, tan: &Expr, cos: &Expr, k: usize, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let mut acc = if k % 2 == 1 {
        -elem::log_ctx(cos, ctx)?
    } else {
        u.clone()
    };
    let mut j = k % 2;
    while j < k {
        j += 2;
        let jj = j as i64;
        let t = try_div(&try_pow(tan, &int(jj - 1), lim)?, &int(jj - 1), lim)?;
        acc = try_sub(&t, &acc, lim)?;
    }
    Ok(acc)
}

/// int(sec(u)^k): sec^(k-2) tan/(k-1) + (k-2)/(k-1) int(sec^(k-2)).
fn reduce_sec(u: &Expr, sec: &Expr, tan: &Expr, k: usize, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let mut acc = if k % 2 == 1 {
        elem::log_ctx(&try_add(sec, tan, lim)?, ctx)?
    } else {
        u.clone()
    };
    let mut j = k % 2;
    while j < k {
        j += 2;
        let jj = j as i64;
        let t = try_div(
            &try_mul(&try_pow(sec, &int(jj - 2), lim)?, tan, lim)?,
            &int(jj - 1),
            lim,
        )?;
        acc = try_add(&t, &try_mul(&rat(jj - 2, jj - 1), &acc, lim)?, lim)?;
    }
    Ok(acc)
}

fn ptrim(mut a: Vec<Number>) -> Vec<Number> {
    while a.len() > 1 && a.last().is_some_and(|c| c.is_zero()) {
        a.pop();
    }
    a
}

fn pmul(a: &[Number], b: &[Number]) -> Vec<Number> {
    let mut out = vec![Number::zero(); a.len() + b.len() - 1];
    for (i, x) in a.iter().enumerate() {
        for (j, y) in b.iter().enumerate() {
            out[i + j] = out[i + j].add(&x.mul(y));
        }
    }
    ptrim(out)
}

fn psub(a: &[Number], b: &[Number]) -> Vec<Number> {
    let n = a.len().max(b.len());
    let z = Number::zero();
    ptrim(
        (0..n)
            .map(|k| a.get(k).unwrap_or(&z).sub(b.get(k).unwrap_or(&z)))
            .collect(),
    )
}

/// (quotient, remainder) of a / b over Q (b nonzero).
fn pdivrem(a: &[Number], b: &[Number]) -> Option<(Vec<Number>, Vec<Number>)> {
    let b = ptrim(b.to_vec());
    let lb = b.last()?.clone();
    if lb.is_zero() {
        return None;
    }
    let mut r = ptrim(a.to_vec());
    let mut q = vec![Number::zero(); r.len().max(b.len()) - b.len() + 1];
    while r.len() >= b.len() && !(r.len() == 1 && r[0].is_zero()) {
        let k = r.len() - b.len();
        let c = r.last()?.checked_div(&lb)?;
        q[k] = c.clone();
        for (j, bj) in b.iter().enumerate() {
            r[k + j] = r[k + j].sub(&c.mul(bj));
        }
        r.pop();
        if r.is_empty() {
            r.push(Number::zero());
        }
        r = ptrim(r);
    }
    Some((ptrim(q), r))
}

fn prem(a: &[Number], b: &[Number]) -> Vec<Number> {
    pdivrem(a, b).map(|(_, r)| r).unwrap_or_default()
}

/// g^(-1) mod f by the extended Euclidean algorithm; None when gcd(f, g) is not constant.
fn pinv_mod(g: &[Number], f: &[Number]) -> Option<Vec<Number>> {
    let (mut r0, mut r1) = (ptrim(f.to_vec()), prem(g, f));
    let (mut s0, mut s1) = (vec![Number::zero()], vec![Number::one()]);
    while !(r1.len() == 1 && r1[0].is_zero()) {
        let (q, r) = pdivrem(&r0, &r1)?;
        let s2 = psub(&s0, &pmul(&q, &s1));
        r0 = std::mem::replace(&mut r1, r);
        s0 = std::mem::replace(&mut s1, s2);
    }
    if r0.len() != 1 {
        return None;
    }
    let c = r0[0].recip()?;
    Some(prem(&pmul(&s0, &[c]), f))
}

fn real_num(e: &Expr) -> Option<&Number> {
    e.as_number().filter(|n| n.is_real() && n.float.is_none())
}

// ---------------------------------------------------------------- definite integrals

fn is_inf(e: &Expr) -> Option<i8> {
    e.inf_sign()
}

fn numeric(e: &Expr, ctx: &Context) -> Option<f64> {
    if e.inf_sign().is_some() {
        return None;
    }
    match convert::to_complex(e, &ctx.limits) {
        Ok((re, im)) if im == 0.0 && re.is_finite() => Some(re),
        _ => None,
    }
}

fn eval_at(e: &Expr, x: &Expr, v: f64, ctx: &Context) -> Option<(f64, f64)> {
    let r = convert::exact_rational(v)?;
    let ve = Expr::num(Number::real(r));
    let s = replace(e, x, &ve, ctx).ok()?;
    convert::to_complex(&s, &ctx.limits).ok()
}

/// Bases whose zeros make F singular: negative-power bases, log arguments, trig pole factors.
fn singular_bases(e: &Expr, x: &str, lim: &crate::Limits) -> Vec<Expr> {
    let mut out = Vec::new();
    let mut stack = vec![e.clone()];
    while let Some(t) = stack.pop() {
        if out.len() > 64 {
            break;
        }
        match t.node() {
            Node::Pow(b, p) => {
                if p.as_number().is_some_and(|n| n.is_negative()) && !free_of(b, x) {
                    out.push(b.clone());
                }
                stack.push(b.clone());
                stack.push(p.clone());
            }
            Node::Fn(f, a) => {
                if a.len() == 1 && !free_of(&a[0], x) {
                    match f {
                        Func::Log => out.push(a[0].clone()),
                        Func::Atanh => {
                            // atanh(u) has log poles where 1 - u = 0 or 1 + u = 0
                            let one = Expr::int(1);
                            if let (Ok(m), Ok(p)) =
                                (try_sub(&one, &a[0], lim), try_add(&one, &a[0], lim))
                            {
                                out.push(m);
                                out.push(p);
                            }
                        }
                        Func::Tan | Func::Sec => {
                            if let Ok(c) = elem::trig(Func::Cos, &a[0], lim) {
                                out.push(c);
                            }
                        }
                        Func::Cot | Func::Csc => {
                            if let Ok(c) = elem::trig(Func::Sin, &a[0], lim) {
                                out.push(c);
                            }
                        }
                        _ => {}
                    }
                }
                stack.extend(a.iter().cloned());
            }
            n => stack.extend(n.children().cloned()),
        }
    }
    out
}

/// Sample points strictly inside (a, b); b may be +Inf (a finite) or a = -Inf.
fn samples(a: Option<f64>, b: Option<f64>, n: usize) -> Vec<f64> {
    (1..n)
        .map(|k| {
            let t = k as f64 / n as f64;
            match (a, b) {
                (Some(a), Some(b)) => a + (b - a) * t,
                (Some(a), None) => a + t / (1.0 - t),
                (None, Some(b)) => b - t / (1.0 - t),
                (None, None) => (t - 0.5) / (t * (1.0 - t)),
            }
        })
        .collect()
}

/// Strength of growth/decay as the variable tends to the limit: exp 3, power 2, log 1.
fn growth_class(e: &Expr) -> u8 {
    let mut c = 0;
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        match t.node() {
            Node::Fn(Func::Exp | Func::Sinh | Func::Cosh, _) => {
                c = c.max(3);
                continue;
            }
            Node::Pow(b, p) if b.as_number().is_some() || b.is_const(Const::E) => {
                if p.as_number().is_none() {
                    c = c.max(3);
                    continue;
                }
            }
            Node::Sym(_) => c = c.max(2),
            Node::Fn(Func::Log, _) => {
                c = c.max(1);
                continue;
            }
            _ => {}
        }
        stack.extend(t.node().children());
    }
    c
}

/// Simple limit of `f` as x -> `pt` (direct substitution, then a leading-term rule).
pub fn simple_limit(f: &Expr, x: &str, pt: &Expr, ctx: &Context, depth: usize) -> R {
    let lim = &ctx.limits;
    if depth > 32 {
        return Ok(Expr::nan());
    }
    let xe = Expr::sym(x);
    let direct = replace(f, &xe, pt, ctx)?;
    if !direct.is_nan() && !has_nan(&direct) {
        return Ok(direct);
    }
    match f.node() {
        Node::Add(v) => {
            let mut fin = Vec::new();
            let mut sgn: Option<i8> = None;
            for t in v {
                let l = simple_limit(t, x, pt, ctx, depth + 1)?;
                if l.is_nan() {
                    return rational_limit(f, x, pt, ctx);
                }
                match is_inf(&l) {
                    Some(s) => {
                        if sgn.is_some_and(|q| q != s) {
                            return rational_limit(f, x, pt, ctx);
                        }
                        sgn = Some(s);
                    }
                    None => fin.push(l),
                }
            }
            Ok(match sgn {
                Some(s) => {
                    if s > 0 {
                        Expr::inf()
                    } else {
                        Expr::neg_inf()
                    }
                }
                None => try_add_all(&fin, lim)?,
            })
        }
        Node::Mul(v) => {
            let mut fin = Vec::new();
            let (mut zc, mut ic) = (0u8, 0u8);
            let mut sign = 1i8;
            let mut zeros = false;
            let mut bounded = false;
            for t in v {
                if is_bounded(t) {
                    bounded = true;
                    continue;
                }
                let l = simple_limit(t, x, pt, ctx, depth + 1)?;
                if l.is_nan() {
                    return rational_limit(f, x, pt, ctx);
                }
                if let Some(s) = is_inf(&l) {
                    sign *= s;
                    ic = ic.max(growth_class(t));
                } else if l.is_zero() {
                    zeros = true;
                    zc = zc.max(growth_class(t));
                } else {
                    fin.push(l);
                }
            }
            if bounded {
                // bounded oscillation times a factor tending to 0: 0; otherwise no rule
                return Ok(if zeros && ic == 0 {
                    int(0)
                } else {
                    Expr::nan()
                });
            }
            if !zeros {
                let c = try_mul_all(&fin, lim)?;
                let s = numeric(&c, ctx).map(|v| v.signum() as i8).unwrap_or(1);
                return Ok(if sign * s > 0 {
                    Expr::inf()
                } else {
                    Expr::neg_inf()
                });
            }
            if ic == 0 || zc > ic {
                return Ok(int(0));
            }
            if ic > zc {
                let c = try_mul_all(&fin, lim)?;
                let s = numeric(&c, ctx).map(|v| v.signum() as i8).unwrap_or(1);
                return Ok(if sign * s > 0 {
                    Expr::inf()
                } else {
                    Expr::neg_inf()
                });
            }
            rational_limit(f, x, pt, ctx)
        }
        _ => rational_limit(f, x, pt, ctx),
    }
}

/// sin/cos of anything and sums/numeric multiples of them: bounded for real arguments.
fn is_bounded(e: &Expr) -> bool {
    match e.node() {
        Node::Fn(Func::Sin | Func::Cos, _) => true,
        Node::Add(v) => v.iter().all(|t| t.as_number().is_some() || is_bounded(t)),
        Node::Mul(v) => v.iter().all(|t| t.as_number().is_some() || is_bounded(t)),
        Node::Pow(b, p) => {
            is_bounded(b)
                && p.as_number()
                    .is_some_and(|n| n.is_integer() && !n.is_negative())
        }
        _ => false,
    }
}

fn has_nan(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if t.is_nan() {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

/// Limit of a rational function at +-Inf by degrees; NaN when not rational.
fn rational_limit(f: &Expr, x: &str, pt: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let Some(s) = is_inf(pt) else {
        return Ok(Expr::nan());
    };
    let ig = Integrator::new(ctx, x, false);
    let (n, d) = numden_expr(f, ctx)?;
    let (Some(nc), Some(dc)) = (ig.poly_coeffs(&n)?, ig.poly_coeffs(&d)?) else {
        return Ok(Expr::nan());
    };
    let (dn, dd) = (nc.len() - 1, dc.len() - 1);
    let ratio = try_div(&nc[dn], &dc[dd], lim)?;
    if dn < dd {
        return Ok(int(0));
    }
    if dn == dd {
        return Ok(ratio);
    }
    let odd = (dn - dd) % 2 == 1;
    let sg = numeric(&ratio, ctx).map(|v| v.signum()).unwrap_or(1.0);
    let pos = if s < 0 && odd { -sg } else { sg };
    Ok(if pos > 0.0 {
        Expr::inf()
    } else {
        Expr::neg_inf()
    })
}

/// Real roots of the polynomial with coefficients `c` (constant first) strictly inside (lo, hi).
/// Recursive on the derivative: between critical points the polynomial is monotone, so a sign change
/// brackets a simple root; a critical point where the value vanishes is an even-order root.
fn poly_real_roots(c: &[f64], lo: f64, hi: f64, depth: usize) -> Vec<f64> {
    let mut c = c.to_vec();
    while c.len() > 1 && c.last() == Some(&0.0) {
        c.pop();
    }
    let n = c.len();
    if n <= 1 || depth > 64 {
        return Vec::new();
    }
    let lead = c[n - 1];
    let bound = 1.0
        + c[..n - 1]
            .iter()
            .map(|v| (v / lead).abs())
            .fold(0.0, f64::max);
    let (l, h) = (lo.max(-bound - 1.0), hi.min(bound + 1.0));
    if l >= h {
        return Vec::new();
    }
    let ev = |x: f64| c.iter().rev().fold(0.0, |acc, &v| acc * x + v);
    let scale = |x: f64| {
        c.iter()
            .enumerate()
            .map(|(k, v)| v.abs() * x.abs().powi(k as i32))
            .sum::<f64>()
    };
    let dc: Vec<f64> = c
        .iter()
        .enumerate()
        .skip(1)
        .map(|(k, v)| v * k as f64)
        .collect();
    let crit = poly_real_roots(&dc, l, h, depth + 1);
    let mut knots = vec![l];
    knots.extend(crit.iter().copied());
    knots.push(h);
    let mut out = Vec::new();
    for &k in &crit {
        if ev(k).abs() <= 1e-10 * scale(k) {
            out.push(k);
        }
    }
    for w in knots.windows(2) {
        let (mut p, mut q) = (w[0], w[1]);
        let (mut fp, fq) = (ev(p), ev(q));
        if fp == 0.0 || fq == 0.0 || fp * fq > 0.0 {
            continue;
        }
        for _ in 0..200 {
            let m = 0.5 * (p + q);
            if m <= p || m >= q {
                break;
            }
            let fm = ev(m);
            if fm == 0.0 {
                p = m;
                q = m;
                break;
            }
            if fm * fp < 0.0 {
                q = m;
            } else {
                p = m;
                fp = fm;
            }
        }
        out.push(0.5 * (p + q));
    }
    out.retain(|&r| r > lo && r < hi);
    out.sort_by(f64::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() <= 1e-12 * (1.0 + b.abs()));
    out
}

/// Points strictly inside (lo, hi) where some base vanishes; `None` when a base cannot be evaluated.
fn base_zeros(
    bases: &[Expr],
    x: &str,
    lo: Option<f64>,
    hi: Option<f64>,
    ctx: &Context,
) -> Result<Option<Vec<f64>>, SymError> {
    let xe = Expr::sym(x);
    let ig = Integrator::new(ctx, x, false);
    let (l, h) = (lo.unwrap_or(f64::NEG_INFINITY), hi.unwrap_or(f64::INFINITY));
    let mut out = Vec::new();
    for b in bases {
        ctx.check_cancel()?;
        // cos(a*x + c) / sin(a*x + c) pole factors: the periodic zeros (off + n*pi - c)/a, not probes
        // (probes at 2*k*pi all miss the poles of sec(x)^2 on [0, 2048*pi])
        if let Node::Fn(g @ (Func::Cos | Func::Sin), args) = b.node()
            && args.len() == 1
            && let (Some(l), Some(h)) = (lo, hi)
            && let Some((a, c)) = ig.linear(&args[0])?
        {
            let (Some(af), Some(cf)) = (
                numeric(&a, ctx),
                if c.is_zero() {
                    Some(0.0)
                } else {
                    numeric(&c, ctx)
                },
            ) else {
                return Ok(None);
            };
            if af == 0.0 || !af.is_finite() || !cf.is_finite() {
                return Ok(None);
            }
            let off = if *g == Func::Cos {
                std::f64::consts::FRAC_PI_2
            } else {
                0.0
            };
            let (t0, t1) = {
                let (p, q) = (af * l + cf, af * h + cf);
                (p.min(q), p.max(q))
            };
            let (n0, n1) = (
                ((t0 - off) / std::f64::consts::PI).ceil() - 1.0,
                ((t1 - off) / std::f64::consts::PI).floor() + 1.0,
            );
            if !(n1 - n0).is_finite() || n1 - n0 > 4096.0 {
                return Ok(None);
            }
            let mut n = n0;
            while n <= n1 {
                let z = (off + n * std::f64::consts::PI - cf) / af;
                let tol = 1e-12 * (1.0 + z.abs());
                if z > l + tol && z < h - tol {
                    out.push(z);
                }
                n += 1.0;
            }
            continue;
        }
        // polynomial base with real numeric coefficients: exact root isolation over the whole range
        if let Some(cs) = ig.poly_coeffs(b)?
            && cs.len() <= 41
        {
            let nums: Option<Vec<f64>> = cs.iter().map(|c| numeric(c, ctx)).collect();
            if let Some(nums) = nums {
                out.extend(poly_real_roots(&nums, l, h, 0));
                continue;
            }
            if cs.iter().any(|c| c.as_number().is_none()) {
                // symbolic parameter or a constant double() cannot evaluate: pole position unknown
                return Ok(None);
            }
        }
        let pts = samples(lo, hi, 1024);
        let mut prev: Option<(f64, f64)> = None;
        for &p in &pts {
            let Some((re, im)) = eval_at(b, &xe, p, ctx) else {
                return Ok(None);
            };
            if im.abs() > 1e-12 * (1.0 + re.abs()) || !re.is_finite() {
                prev = None;
                continue;
            }
            if re == 0.0 {
                out.push(p);
            } else if let Some((q, fq)) = prev
                && fq * re < 0.0
            {
                // bisect the bracket
                let (mut u, mut v, mut fu) = (q, p, fq);
                for _ in 0..100 {
                    let m = 0.5 * (u + v);
                    if m <= u || m >= v {
                        break;
                    }
                    let Some((fm, _)) = eval_at(b, &xe, m, ctx) else {
                        break;
                    };
                    if fm == 0.0 {
                        u = m;
                        v = m;
                        break;
                    }
                    if fm * fu < 0.0 {
                        v = m;
                    } else {
                        u = m;
                        fu = fm;
                    }
                }
                out.push(0.5 * (u + v));
            }
            prev = Some((p, re));
            if out.len() > 64 {
                break;
            }
        }
    }
    if out.len() > 4096 {
        return Ok(None);
    }
    out.sort_by(f64::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() <= 1e-9 * (1.0 + b.abs()));
    Ok(Some(out))
}

/// Does F blow up as x -> c from side `side` (+1 right, -1 left)? `None` when F cannot be evaluated.
/// F(c + side*h) at h = 1e-2..1e-10 (relative): successive differences that do not shrink
/// (log: constant, poles: growing) mean divergence; finite limits give differences ~h.
fn diverges(big_f: &Expr, x: &Expr, c: f64, side: f64, ctx: &Context) -> Option<bool> {
    let sc = 1.0 + c.abs();
    let mut vals = Vec::new();
    for k in [2, 4, 6, 8, 10] {
        let p = c + side * sc * 10f64.powi(-k);
        let (re, im) = eval_at(big_f, x, p, ctx)?;
        if !re.is_finite() || !im.is_finite() {
            return Some(true);
        }
        vals.push((re, im));
    }
    let d: Vec<f64> = vals
        .windows(2)
        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
        .collect();
    // relative to the size of F (an absolute threshold missed log(x)/10^9)
    let big = vals.iter().map(|v| v.0.hypot(v.1)).fold(0.0, f64::max);
    Some(d[3] > 0.95 * d[2] && d[2] > 0.95 * d[1] && d[3] > 1e-12 * big)
}

/// Is some singular base zero at the endpoint `p`? Exact substitution first; `None` when undecided
/// (then the probes decide). A base 10^-12 away from the endpoint is not a pole there.
fn singular_at(bases: &[Expr], x: &Expr, p: &Expr, ctx: &Context) -> Option<bool> {
    let mut undecided = false;
    for b in bases {
        let Ok(v) = replace(b, x, p, ctx) else {
            undecided = true;
            continue;
        };
        if v.is_zero() {
            return Some(true);
        }
        if v.as_number().is_some() {
            continue;
        }
        match convert::to_complex(&v, &ctx.limits) {
            Ok((re, im)) if re.is_finite() && im.is_finite() && re.hypot(im) > 1e-9 => {}
            _ => undecided = true,
        }
    }
    if undecided { None } else { Some(false) }
}

/// Points strictly inside (lo, hi) where a log or fractional power in F crosses its branch cut:
/// u = alpha*x + beta with exact complex alpha, beta and Im(alpha) != 0, Re(u) < 0 at the crossing.
fn cut_crossings(
    big_f: &Expr,
    x: &str,
    lo: f64,
    hi: f64,
    ctx: &Context,
) -> Result<Vec<Expr>, SymError> {
    let ig = Integrator::new(ctx, x, false);
    let mut out: Vec<(f64, Expr)> = Vec::new();
    let mut stack = vec![big_f.clone()];
    let mut seen = 0usize;
    while let Some(t) = stack.pop() {
        seen += 1;
        if seen > 100_000 {
            break;
        }
        let u = match t.node() {
            Node::Fn(Func::Log, a) if a.len() == 1 => Some(a[0].clone()),
            Node::Pow(b, p) if p.as_number().is_some_and(|n| !n.is_integer()) => Some(b.clone()),
            _ => None,
        };
        stack.extend(t.node().children().cloned());
        let Some(u) = u else { continue };
        if free_of(&u, x) {
            continue;
        }
        let Some((a, b)) = ig.linear(&u)? else {
            continue;
        };
        let (Some(an), Some(bn)) = (
            a.as_number(),
            b.as_number()
                .cloned()
                .or_else(|| b.is_zero().then(Number::zero)),
        ) else {
            continue;
        };
        if an.im == RBig::ZERO {
            continue;
        }
        let x0 = -(&bn.im / &an.im);
        let re = &an.re * &x0 + &bn.re;
        if re >= RBig::ZERO {
            continue;
        }
        let xe = Expr::num(Number::real(x0));
        let Some(xf) = numeric(&xe, ctx) else {
            continue;
        };
        if xf > lo && xf < hi && !out.iter().any(|(v, _)| *v == xf) {
            out.push((xf, xe));
        }
    }
    out.sort_by(|p, q| p.0.total_cmp(&q.0));
    Ok(out.into_iter().map(|p| p.1).collect())
}

/// Sign of the infinite contribution from F's own trend when f cannot be evaluated (sec(x)^2 has
/// no double() path): F(c-) = +Inf adds +Inf, F(c+) = -Inf adds +Inf.
fn trend_sign(big_f: &Expr, x: &Expr, c: f64, side: f64, ctx: &Context) -> i8 {
    let sc = 1.0 + c.abs();
    let (Some(v1), Some(v2)) = (
        eval_at(big_f, x, c + side * sc * 1e-8, ctx),
        eval_at(big_f, x, c + side * sc * 1e-10, ctx),
    ) else {
        return 0;
    };
    let d = v2.0 - v1.0;
    if !d.is_finite() || d == 0.0 || (v2.1 - v1.1).abs() > d.abs() {
        return 0;
    }
    let s: i8 = if d > 0.0 { 1 } else { -1 };
    if side < 0.0 { s } else { -s }
}

/// Sign of the integrand just to side `side` of c (+1, -1, 0 unknown).
fn side_sign(f: &Expr, x: &Expr, c: f64, side: f64, ctx: &Context) -> i8 {
    let p = c + side * (1.0 + c.abs()) * 1e-7;
    match eval_at(f, x, p, ctx) {
        Some((re, im)) if re.is_finite() && im.abs() <= 1e-9 * (1.0 + re.abs()) => {
            if re > 0.0 {
                1
            } else if re < 0.0 {
                -1
            } else {
                0
            }
        }
        _ => 0,
    }
}

/// Whether `e` contains an x-dependent function node matching `pred`.
fn has_func_dep(e: &Expr, x: &str, pred: impl Fn(&Func) -> bool) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if free_of(t, x) {
            continue;
        }
        if let Node::Fn(f, _) = t.node()
            && pred(f)
        {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

/// Orient `[a, b]` into `(lo, hi, sign)` with `lo < hi` (`sign = 1` if `a < b`, `-1` if `a > b`).
fn orient_limits<'a>(a: &'a Expr, b: &'a Expr, ctx: &Context) -> Option<(&'a Expr, &'a Expr, i64)> {
    match (is_inf(a), is_inf(b)) {
        (Some(-1), Some(1)) => return Some((a, b, 1)),
        (Some(1), Some(-1)) => return Some((b, a, -1)),
        (Some(-1), None) => return Some((a, b, 1)),
        (None, Some(1)) => return Some((a, b, 1)),
        (Some(1), None) => return Some((b, a, -1)),
        (None, Some(-1)) => return Some((b, a, -1)),
        _ => {}
    }
    match crate::piecewise::cmp_real_expr(a, b, ctx)? {
        std::cmp::Ordering::Less => Some((a, b, 1)),
        std::cmp::Ordering::Greater => Some((b, a, -1)),
        std::cmp::Ordering::Equal => None,
    }
}

fn is_unevaluated_int(e: &Expr) -> bool {
    matches!(e.node(), Node::Fn(Func::Named(n), _) if &**n == "int")
}

/// Definite integration of expressions involving `dirac` via the sifting property:
/// `int(dirac(n, alpha*x + beta)*g(x), a, b)`.
fn definite_dirac(f: &Expr, x: &str, a: &Expr, b: &Expr, iac: bool, ctx: &Context) -> O {
    let lim = &ctx.limits;
    if let Node::Add(terms) = f.node() {
        let mut total = int(0);
        for t in terms {
            let v = definite(t, x, a, b, iac, ctx)?;
            if is_unevaluated_int(&v) {
                return Ok(None);
            }
            total = try_add(&total, &v, lim)?;
        }
        return Ok(Some(total));
    }
    let factors: Vec<Expr> = match f.node() {
        Node::Mul(v) => v.clone(),
        Node::Fn(Func::Dirac, _) => vec![f.clone()],
        _ => return Ok(None),
    };
    let mut dirac_idx = None;
    for (k, fac) in factors.iter().enumerate() {
        if matches!(fac.node(), Node::Fn(Func::Dirac, _)) && !free_of(fac, x) {
            if dirac_idx.is_some() {
                // Product of two x-dependent diracs: unsupported
                return Ok(None);
            }
            dirac_idx = Some(k);
        }
    }
    let Some(idx) = dirac_idx else {
        // Handle products like `(dirac(x - 1) + 2*dirac(x - 3)) * x^2` by arithmetic expansion.
        let ex = expand_expr(
            f,
            ExpandOpts {
                arithmetic_only: true,
                ignore_analytic: false,
            },
            ctx,
        )?;
        if ex != *f && matches!(ex.node(), Node::Add(_)) {
            return definite_dirac(&ex, x, a, b, iac, ctx);
        }
        return Ok(None);
    };
    let Node::Fn(Func::Dirac, dargs) = factors[idx].node() else {
        return Ok(None);
    };
    let (order_n, u): (u64, &Expr) = match dargs.as_slice() {
        [u] => (0, u),
        [n, u] => {
            let Some(k) = n
                .as_number()
                .and_then(|v| v.to_ibig())
                .and_then(|i| u64::try_from(&i).ok())
            else {
                return Ok(None);
            };
            (k, u)
        }
        _ => return Ok(None),
    };
    let ig = Integrator::new(ctx, x, iac);
    let Some((alpha, beta)) = ig.linear(u)? else {
        return Ok(None);
    };
    let alpha_real_nz = alpha
        .as_number()
        .is_some_and(|n| n.is_real() && !n.is_zero())
        || (crate::assume::is_real(&alpha, ctx) == Some(true)
            && crate::assume::is_zero(&alpha, ctx) == Some(false));
    if !alpha_real_nz {
        return Ok(None);
    }
    let Some((lo, hi, sign)) = orient_limits(a, b, ctx) else {
        return Ok(None);
    };
    let root = try_div(&try_mul(&int(-1), &beta, lim)?, &alpha, lim)?;
    let rest: Vec<Expr> = factors
        .iter()
        .enumerate()
        .filter(|(k, _)| *k != idx)
        .map(|(_, fac)| fac.clone())
        .collect();
    let g = if rest.is_empty() {
        int(1)
    } else {
        try_mul_all(&rest, lim)?
    };
    const MAX_DIRAC_DIFF_ORDER: u64 = 32;
    let compute_sift = || -> O {
        if order_n > MAX_DIRAC_DIFF_ORDER {
            return Ok(None);
        }
        let gn = crate::diff::derivative_n(&g, x, order_n, ctx)?;
        let xe = Expr::sym(x);
        let mut val = subs::subs_map_ctx(&gn, &[(xe, root.clone())], &mut ctx.clone())?;
        if val.is_nan()
            && let Some(lv) = crate::limit::limit_expr(&gn, x, &root, 0, ctx)?
        {
            val = lv;
        }
        let abs_a = elem::abs_ctx(&alpha, ctx)?;
        let an = try_pow(&alpha, &int(order_n as i64), lim)?;
        let denom = try_mul(&abs_a, &an, lim)?;
        let parity = if order_n.is_multiple_of(2) { 1 } else { -1 };
        let res = try_div(&try_mul(&int(sign * parity), &val, lim)?, &denom, lim)?;
        if res.size() <= 200 {
            let s = crate::simplify::simplify_expr(
                &res,
                &crate::simplify::SimplifyOpts::default(),
                ctx,
            )?;
            if s.size() <= res.size() {
                return Ok(Some(s));
            }
        }
        Ok(Some(res))
    };

    if is_inf(lo) == Some(-1)
        && is_inf(hi) == Some(1)
        && crate::assume::is_real(&root, ctx) != Some(false)
    {
        return compute_sift();
    }
    let lo_cmp = if is_inf(lo) == Some(-1) && crate::assume::is_real(&root, ctx) != Some(false) {
        Some(std::cmp::Ordering::Greater)
    } else {
        crate::piecewise::cmp_real_expr(&root, lo, ctx)
    };
    let hi_cmp = if is_inf(hi) == Some(1) && crate::assume::is_real(&root, ctx) != Some(false) {
        Some(std::cmp::Ordering::Less)
    } else {
        crate::piecewise::cmp_real_expr(&root, hi, ctx)
    };
    if lo_cmp == Some(std::cmp::Ordering::Less) || hi_cmp == Some(std::cmp::Ordering::Greater) {
        return Ok(Some(int(0)));
    }
    if lo_cmp == Some(std::cmp::Ordering::Greater) && hi_cmp == Some(std::cmp::Ordering::Less) {
        return compute_sift();
    }
    if order_n == 0 {
        if lo_cmp == Some(std::cmp::Ordering::Equal) {
            let w = try_sub(&int(1), &ctx.prefs.heaviside_at_origin, lim)?;
            if let Some(s) = compute_sift()? {
                return Ok(Some(try_mul(&w, &s, lim)?));
            }
            return Ok(None);
        }
        if hi_cmp == Some(std::cmp::Ordering::Equal) {
            if let Some(s) = compute_sift()? {
                return Ok(Some(try_mul(&ctx.prefs.heaviside_at_origin, &s, lim)?));
            }
            return Ok(None);
        }
    }
    Ok(None)
}

/// Extract x-breakpoints from a condition expression. Returns `false` if an x-dependent relation
/// has unsupported nonlinear form.
fn collect_cond_breakpoints(
    c: &Expr,
    x: &str,
    ig: &Integrator<'_>,
    out: &mut Vec<Expr>,
) -> Result<bool, SymError> {
    let lim = &ig.ctx.limits;
    if free_of(c, x) {
        return Ok(true);
    }
    match c.node() {
        Node::Bool(_) => Ok(true),
        Node::Rel(_, lhs, rhs) => {
            let diff = try_sub(lhs, rhs, lim)?;
            if let Some((a, b)) = ig.linear(&diff)? {
                let root = try_div(&try_mul(&int(-1), &b, lim)?, &a, lim)?;
                out.push(root);
                return Ok(true);
            }
            // Simple quadratic a2*x^2 + a1*x + a0 = 0
            if let Some(cs) = ig.poly_coeffs(&diff)?
                && cs.len() == 3
            {
                let (c0, c1, c2) = (&cs[0], &cs[1], &cs[2]);
                let disc = try_sub(
                    &try_pow(c1, &int(2), lim)?,
                    &try_mul_all(&[int(4), c2.clone(), c0.clone()], lim)?,
                    lim,
                )?;
                if crate::logic::decide(&Expr::rel(RelOp::Ge, &disc, &int(0)), ig.ctx)?
                    == Some(true)
                {
                    let sq = try_pow(&disc, &rat(1, 2), lim)?;
                    let two_a = try_mul(&int(2), c2, lim)?;
                    let neg_b = try_mul(&int(-1), c1, lim)?;
                    out.push(try_div(&try_sub(&neg_b, &sq, lim)?, &two_a, lim)?);
                    out.push(try_div(&try_add(&neg_b, &sq, lim)?, &two_a, lim)?);
                    return Ok(true);
                }
                if crate::logic::decide(&Expr::rel(RelOp::Lt, &disc, &int(0)), ig.ctx)?
                    == Some(true)
                {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Node::Logic(_, args) => {
            for a in args {
                if !collect_cond_breakpoints(a, x, ig, out)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Collect all breakpoints of `Piecewise`, `Heaviside`, `RectangularPulse`, `TriangularPulse`
/// subexpressions inside `e`. Returns `false` if any x-dependent one cannot be decomposed.
fn collect_expr_breakpoints(
    e: &Expr,
    x: &str,
    ig: &Integrator<'_>,
    out: &mut Vec<Expr>,
) -> Result<bool, SymError> {
    let lim = &ig.ctx.limits;
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if free_of(t, x) {
            continue;
        }
        match t.node() {
            Node::Fn(Func::Heaviside, args) if args.len() == 1 => {
                let Some((a, b)) = ig.linear(&args[0])? else {
                    return Ok(false);
                };
                out.push(try_div(&try_mul(&int(-1), &b, lim)?, &a, lim)?);
            }
            Node::Fn(Func::RectangularPulse, args) if args.len() == 3 => {
                for bound in [&args[0], &args[1]] {
                    let diff = try_sub(&args[2], bound, lim)?;
                    let Some((a, b)) = ig.linear(&diff)? else {
                        return Ok(false);
                    };
                    out.push(try_div(&try_mul(&int(-1), &b, lim)?, &a, lim)?);
                }
            }
            Node::Fn(Func::TriangularPulse, args) if args.len() == 4 => {
                for bound in [&args[0], &args[1], &args[2]] {
                    let diff = try_sub(&args[3], bound, lim)?;
                    let Some((a, b)) = ig.linear(&diff)? else {
                        return Ok(false);
                    };
                    out.push(try_div(&try_mul(&int(-1), &b, lim)?, &a, lim)?);
                }
            }
            Node::Fn(Func::Piecewise, args) => {
                let (branches, otherwise) = crate::piecewise::split_piecewise(args);
                for (c, v) in &branches {
                    if !collect_cond_breakpoints(c, x, ig, out)? {
                        return Ok(false);
                    }
                    if !collect_expr_breakpoints(v, x, ig, out)? {
                        return Ok(false);
                    }
                }
                if let Some(ow) = &otherwise
                    && !collect_expr_breakpoints(ow, x, ig, out)?
                {
                    return Ok(false);
                }
            }
            n => stack.extend(n.children()),
        }
    }
    Ok(true)
}

/// Evaluate a condition on an open breakpoint-free interval represented by interior test point `mid`.
fn eval_cond_at_mid(
    c: &Expr,
    x: &Expr,
    mid: &Expr,
    ctx: &Context,
) -> Result<Option<bool>, SymError> {
    let mut sub_ctx = ctx.clone();
    let cs = subs::subs_map_ctx(c, &[(x.clone(), mid.clone())], &mut sub_ctx)?;
    crate::logic::decide(&cs, ctx)
}

/// Specialize `e` on an open breakpoint-free interval using interior test point `mid`: replaces
/// every `Piecewise`, `Heaviside`, `RectangularPulse`, `TriangularPulse` with its active branch.
fn specialize_on_interval(e: &Expr, x: &str, mid: &Expr, ctx: &Context, depth: usize) -> O {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Ok(None);
    }
    ctx.check_cancel()?;
    if free_of(e, x) {
        return Ok(Some(e.clone()));
    }
    let xe = Expr::sym(x);
    match e.node() {
        Node::Add(v) => {
            let mut out = Vec::with_capacity(v.len());
            for t in v {
                let Some(s) = specialize_on_interval(t, x, mid, ctx, depth + 1)? else {
                    return Ok(None);
                };
                out.push(s);
            }
            Ok(Some(try_add_all(&out, lim)?))
        }
        Node::Mul(v) => {
            let mut out = Vec::with_capacity(v.len());
            for t in v {
                let Some(s) = specialize_on_interval(t, x, mid, ctx, depth + 1)? else {
                    return Ok(None);
                };
                out.push(s);
            }
            Ok(Some(try_mul_all(&out, lim)?))
        }
        Node::Pow(b, p) => {
            let Some(bs) = specialize_on_interval(b, x, mid, ctx, depth + 1)? else {
                return Ok(None);
            };
            let Some(ps) = specialize_on_interval(p, x, mid, ctx, depth + 1)? else {
                return Ok(None);
            };
            Ok(Some(try_pow(&bs, &ps, lim)?))
        }
        Node::Fn(Func::Heaviside, args) if args.len() == 1 => {
            let u_mid = subs::subs_map_ctx(&args[0], &[(xe, mid.clone())], &mut ctx.clone())?;
            let h = crate::piecewise::eval_heaviside(&u_mid, ctx)?;
            if matches!(h.node(), Node::Fn(Func::Heaviside, _)) {
                return Ok(None);
            }
            Ok(Some(h))
        }
        Node::Fn(Func::RectangularPulse, args) if args.len() == 3 => {
            let pa = subs::subs_map_ctx(&args[0], &[(xe.clone(), mid.clone())], &mut ctx.clone())?;
            let pb = subs::subs_map_ctx(&args[1], &[(xe.clone(), mid.clone())], &mut ctx.clone())?;
            let um = subs::subs_map_ctx(&args[2], &[(xe, mid.clone())], &mut ctx.clone())?;
            let r = crate::piecewise::eval_rectangular_pulse(&pa, &pb, &um, ctx)?;
            if matches!(r.node(), Node::Fn(Func::RectangularPulse, _)) {
                return Ok(None);
            }
            Ok(Some(r))
        }
        Node::Fn(Func::TriangularPulse, args) if args.len() == 4 => {
            let Some(pw) = crate::piecewise::rewrite_to_piecewise(e, ctx)? else {
                return Ok(None);
            };
            specialize_on_interval(&pw, x, mid, ctx, depth + 1)
        }
        Node::Fn(Func::Piecewise, args) => {
            let (branches, otherwise) = crate::piecewise::split_piecewise(args);
            for (c, v) in &branches {
                match eval_cond_at_mid(c, &xe, mid, ctx)? {
                    Some(false) => continue,
                    Some(true) => return specialize_on_interval(v, x, mid, ctx, depth + 1),
                    None => return Ok(None),
                }
            }
            match otherwise {
                Some(ow) => specialize_on_interval(&ow, x, mid, ctx, depth + 1),
                None => Ok(Some(Expr::nan())),
            }
        }
        Node::Fn(f, args) => {
            let mut out = Vec::with_capacity(args.len());
            for a in args {
                let Some(s) = specialize_on_interval(a, x, mid, ctx, depth + 1)? else {
                    return Ok(None);
                };
                out.push(s);
            }
            Ok(Some(apply_fn(f, &out, lim)?))
        }
        _ => Ok(Some(e.clone())),
    }
}

/// Definite integration of `piecewise`, `heaviside`, `rectangularPulse`, `triangularPulse` by
/// splitting `[a, b]` at all branch breakpoints.
fn definite_discontinuous(f: &Expr, x: &str, a: &Expr, b: &Expr, iac: bool, ctx: &Context) -> O {
    let lim = &ctx.limits;
    // Parametric piecewise (all conditions free of x): integrate branch-by-branch.
    if let Node::Fn(Func::Piecewise, args) = f.node() {
        let (branches, otherwise) = crate::piecewise::split_piecewise(args);
        if branches.iter().all(|(c, _)| free_of(c, x)) {
            let mut out_args = Vec::with_capacity(args.len());
            for (c, v) in branches {
                let iv = definite(&v, x, a, b, iac, ctx)?;
                out_args.push(c);
                out_args.push(iv);
            }
            if let Some(ow) = otherwise {
                out_args.push(definite(&ow, x, a, b, iac, ctx)?);
            }
            return Ok(Some(crate::piecewise::eval_piecewise(&out_args, ctx)?));
        }
    }
    let Some((lo, hi, sign)) = orient_limits(a, b, ctx) else {
        return Ok(None);
    };
    let ig = Integrator::new(ctx, x, iac);
    let mut raw_bps = Vec::new();
    if !collect_expr_breakpoints(f, x, &ig, &mut raw_bps)? {
        return Ok(None);
    }
    // Filter breakpoints strictly inside (lo, hi) and sort ascending.
    let mut inner: Vec<Expr> = Vec::new();
    for bp in raw_bps {
        let gt_lo = if is_inf(lo) == Some(-1) && crate::assume::is_real(&bp, ctx) != Some(false) {
            Some(std::cmp::Ordering::Greater)
        } else {
            crate::piecewise::cmp_real_expr(&bp, lo, ctx)
        };
        let lt_hi = if is_inf(hi) == Some(1) && crate::assume::is_real(&bp, ctx) != Some(false) {
            Some(std::cmp::Ordering::Less)
        } else {
            crate::piecewise::cmp_real_expr(&bp, hi, ctx)
        };
        let (Some(gl), Some(lh)) = (gt_lo, lt_hi) else {
            return Ok(None);
        };
        if gl == std::cmp::Ordering::Greater && lh == std::cmp::Ordering::Less {
            inner.push(bp);
        }
    }
    // Insertion sort with total-order check (fall back if any two breakpoints are incomparable).
    let mut sorted: Vec<Expr> = Vec::with_capacity(inner.len());
    for bp in inner {
        let mut pos = 0usize;
        let mut dup = false;
        while pos < sorted.len() {
            let Some(ord) = crate::piecewise::cmp_real_expr(&bp, &sorted[pos], ctx) else {
                return Ok(None);
            };
            match ord {
                std::cmp::Ordering::Less => break,
                std::cmp::Ordering::Equal => {
                    dup = true;
                    break;
                }
                std::cmp::Ordering::Greater => pos += 1,
            }
        }
        if !dup {
            sorted.insert(pos, bp);
        }
    }

    let mut knots = Vec::with_capacity(sorted.len() + 2);
    knots.push(lo.clone());
    knots.extend(sorted);
    knots.push(hi.clone());

    let mut total = int(0);
    for w in knots.windows(2) {
        let (p, q) = (&w[0], &w[1]);
        let mid = match (is_inf(p), is_inf(q)) {
            (None, None) => try_div(&try_add(p, q, lim)?, &int(2), lim)?,
            (Some(-1), None) => try_sub(q, &int(1), lim)?,
            (None, Some(1)) => try_add(p, &int(1), lim)?,
            (Some(-1), Some(1)) => int(0),
            _ => return Ok(None),
        };
        let Some(active) = specialize_on_interval(f, x, &mid, ctx, 0)? else {
            return Ok(None);
        };
        if active.is_zero() {
            continue;
        }
        if active.is_nan() {
            return Ok(Some(Expr::nan()));
        }
        let piece = definite(&active, x, p, q, iac, ctx)?;
        if is_unevaluated_int(&piece) {
            return Ok(None);
        }
        total = try_add(&total, &piece, lim)?;
    }
    if sign < 0 {
        total = try_mul(&int(-1), &total, lim)?;
    }
    if total.size() <= 200 {
        let s =
            crate::simplify::simplify_expr(&total, &crate::simplify::SimplifyOpts::default(), ctx)?;
        if s.size() <= total.size() {
            return Ok(Some(s));
        }
    }
    Ok(Some(total))
}

/// Definite Gamma integral `int(c * x^n * exp(-alpha*x), x, 0, Inf) = c * gamma(n + 1) / alpha^(n + 1)`
/// when `alpha > 0` and `n > -1` (also handles reversed bounds `Inf..0`).
fn definite_gamma_integral(f: &Expr, x: &str, a: &Expr, b: &Expr, ctx: &Context) -> O {
    let lim = &ctx.limits;
    let sign = if a.is_zero() && is_inf(b) == Some(1) {
        1i64
    } else if is_inf(a) == Some(1) && b.is_zero() {
        -1i64
    } else {
        return Ok(None);
    };
    let factors: Vec<Expr> = match f.node() {
        Node::Mul(v) => v.clone(),
        _ => vec![f.clone()],
    };
    let mut const_factors: Vec<Expr> = Vec::new();
    let mut n_exp: Option<Expr> = None;
    let mut exp_arg: Option<Expr> = None;
    for fac in &factors {
        if free_of(fac, x) {
            const_factors.push(fac.clone());
            continue;
        }
        match fac.node() {
            Node::Sym(s) if &**s == x => {
                n_exp = Some(match n_exp {
                    None => int(1),
                    Some(prev) => try_add(&prev, &int(1), lim)?,
                });
            }
            Node::Pow(base, exp)
                if matches!(base.node(), Node::Sym(s) if &**s == x) && free_of(exp, x) =>
            {
                n_exp = Some(match n_exp {
                    None => exp.clone(),
                    Some(prev) => try_add(&prev, exp, lim)?,
                });
            }
            Node::Fn(Func::Exp, args) if args.len() == 1 => {
                exp_arg = Some(match exp_arg {
                    None => args[0].clone(),
                    Some(prev) => try_add(&prev, &args[0], lim)?,
                });
            }
            _ => return Ok(None),
        }
    }
    let Some(u) = exp_arg else {
        return Ok(None);
    };
    let ig = Integrator::new(ctx, x, false);
    let Some((slope, shift)) = ig.linear(&u)? else {
        return Ok(None);
    };
    // Need slope = -alpha with alpha > 0
    let alpha = try_mul(&int(-1), &slope, lim)?;
    let alpha_pos = crate::assume::is_positive(&alpha, ctx) == Some(true)
        || crate::logic::decide(&Expr::rel(RelOp::Gt, &alpha, &int(0)), ctx)? == Some(true);
    if !alpha_pos {
        return Ok(None);
    }
    let n = n_exp.unwrap_or_else(|| int(0));
    let n_ok = crate::assume::is_positive(&n, ctx) == Some(true)
        || crate::assume::is_nonnegative(&n, ctx) == Some(true)
        || crate::logic::decide(&Expr::rel(RelOp::Gt, &n, &int(-1)), ctx)? == Some(true);
    if !n_ok {
        return Ok(None);
    }
    let n1 = try_add(&n, &int(1), lim)?;
    let gn1 = elem::gamma(&n1, ctx)?;
    let denom = try_pow(&alpha, &n1, lim)?;
    let mut parts = const_factors;
    if !shift.is_zero() {
        parts.push(elem::exp(&shift, lim)?);
    }
    if sign < 0 {
        parts.push(int(-1));
    }
    parts.push(gn1);
    let num = try_mul_all(&parts, lim)?;
    Ok(Some(try_div(&num, &denom, lim)?))
}

/// Definite integral of `f` over [a, b].
pub fn definite(f: &Expr, x: &str, a: &Expr, b: &Expr, iac: bool, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let xe = Expr::sym(x);
    let unevaluated = || Expr::call("int", vec![f.clone(), xe.clone(), a.clone(), b.clone()]);
    if a == b {
        return Ok(int(0));
    }
    if has_func_dep(f, x, |g| matches!(g, Func::Dirac))
        && let Some(r) = definite_dirac(f, x, a, b, iac, ctx)?
    {
        return Ok(r);
    }
    if has_func_dep(f, x, |g| {
        matches!(
            g,
            Func::Piecewise | Func::Heaviside | Func::RectangularPulse | Func::TriangularPulse
        )
    }) && let Some(r) = definite_discontinuous(f, x, a, b, iac, ctx)?
    {
        return Ok(r);
    }
    if let Some(r) = definite_gamma_integral(f, x, a, b, ctx)? {
        return Ok(r);
    }
    let ig = Integrator::new(ctx, x, iac);
    let Some(big_f) = ig.antiderivative(f)? else {
        return Ok(unevaluated());
    };
    if matches!(big_f.node(), Node::Fn(Func::Piecewise, _))
        || matches!(big_f.node(), Node::Fn(Func::Named(n), _) if &**n == "piecewise")
    {
        return Ok(unevaluated());
    }
    let (ia, ib) = (is_inf(a), is_inf(b));
    let na = if ia.is_some() { None } else { numeric(a, ctx) };
    let nb = if ib.is_some() { None } else { numeric(b, ctx) };
    let numeric_ends = (ia.is_some() || na.is_some()) && (ib.is_some() || nb.is_some());
    if numeric_ends {
        // orient so the interval is increasing
        let lo_hi = match (na, nb, ia, ib) {
            (Some(p), Some(q), _, _) => p <= q,
            (_, _, Some(s), _) => s < 0,
            (_, _, _, Some(s)) => s > 0,
            _ => true,
        };
        let (lo, hi) = if lo_hi { (na, nb) } else { (nb, na) };
        let (ilo, ihi) = if lo_hi { (a, b) } else { (b, a) };
        let bases = singular_bases(&big_f, x, lim);
        let Some(zeros) = base_zeros(&bases, x, lo, hi, ctx)? else {
            return Ok(unevaluated());
        };
        // signs of the infinite contributions: approaching c from the left adds +Inf when f > 0 there
        // (F(c-) = +Inf), from the right adds +Inf when f > 0 there (-F(c+) = +Inf)
        let mut signs: Vec<i8> = Vec::new();
        for &c in &zeros {
            ctx.check_cancel()?;
            for side in [-1.0, 1.0] {
                match diverges(&big_f, &xe, c, side, ctx) {
                    None => return Ok(unevaluated()),
                    Some(true) => signs.push(match side_sign(f, &xe, c, side, ctx) {
                        0 => trend_sign(&big_f, &xe, c, side, ctx),
                        s => s,
                    }),
                    Some(false) => {}
                }
            }
        }
        // finite endpoints: one-sided, inward, only where a singular base vanishes there
        if let Some(l) = lo
            && singular_at(&bases, &xe, ilo, ctx) != Some(false)
            && diverges(&big_f, &xe, l, 1.0, ctx) == Some(true)
        {
            signs.push(side_sign(f, &xe, l, 1.0, ctx));
        }
        if let Some(h) = hi
            && singular_at(&bases, &xe, ihi, ctx) != Some(false)
            && diverges(&big_f, &xe, h, -1.0, ctx) == Some(true)
        {
            signs.push(side_sign(f, &xe, h, -1.0, ctx));
        }
        if !signs.is_empty() {
            // infinite ends that diverge too
            if lo.is_none()
                && let Some(s) = is_inf(&crate::limit::endpoint_limit(&big_f, x, ilo, 1, ctx)?)
            {
                signs.push(-s);
            }
            if hi.is_none()
                && let Some(s) = is_inf(&crate::limit::endpoint_limit(&big_f, x, ihi, -1, ctx)?)
            {
                signs.push(s);
            }
            let s = if signs.iter().all(|&s| s > 0) {
                1
            } else if signs.iter().all(|&s| s < 0) {
                -1
            } else {
                0
            };
            let s = if lo_hi { s } else { -s };
            return Ok(match s {
                1 => Expr::inf(),
                -1 => Expr::neg_inf(),
                _ => Expr::nan(),
            });
        }
        // a log / fractional power crossing its cut inside: sum the pieces between the crossings
        // with one-sided limits (int(1i/(1i*x - 1), -1, 1) = -pi*1i/2, not 3*pi*1i/2)
        if let (Some(l), Some(h)) = (lo, hi) {
            let cuts = cut_crossings(&big_f, x, l, h, ctx)?;
            if !cuts.is_empty() {
                let mut pts = vec![ilo.clone()];
                pts.extend(cuts);
                pts.push(ihi.clone());
                let mut total = int(0);
                for w in pts.windows(2) {
                    let fl = crate::limit::endpoint_limit(&big_f, x, &w[0], 1, ctx)?;
                    let fr = crate::limit::endpoint_limit(&big_f, x, &w[1], -1, ctx)?;
                    if fl.is_nan() || fr.is_nan() {
                        return Ok(unevaluated());
                    }
                    total = try_add(&total, &try_sub(&fr, &fl, lim)?, lim)?;
                }
                if !lo_hi {
                    total = try_mul(&total, &int(-1), lim)?;
                }
                if total.is_nan() {
                    return Ok(unevaluated());
                }
                if total.size() <= 200 {
                    let opts = crate::simplify::SimplifyOpts::default();
                    let s = crate::simplify::simplify_expr(&total, &opts, ctx)?;
                    if s.size() <= total.size() {
                        return Ok(s);
                    }
                }
                return Ok(total);
            }
        }
    }
    // l1: one-sided Gruntz limits, inward from each end (simple_limit is its fallback)
    let a_upper = match (na, nb, ia, ib) {
        (Some(p), Some(q), _, _) => p > q,
        (_, _, Some(s), _) => s > 0,
        (_, _, _, Some(s)) => s < 0,
        _ => false,
    };
    let da = if a_upper { -1 } else { 1 };
    let fa = crate::limit::endpoint_limit(&big_f, x, a, da, ctx)?;
    let fb = crate::limit::endpoint_limit(&big_f, x, b, -da, ctx)?;
    if fa.is_nan() || fb.is_nan() {
        return Ok(unevaluated());
    }
    let r = try_sub(&fb, &fa, lim)?;
    if r.is_nan() {
        return Ok(unevaluated());
    }
    if r.size() <= 200 {
        let s = crate::simplify::simplify_expr(&r, &crate::simplify::SimplifyOpts::default(), ctx)?;
        if s.size() <= r.size() {
            return Ok(s);
        }
    }
    Ok(r)
}

// ---------------------------------------------------------------- builtins

fn text_arg(a: &Arg) -> Option<&str> {
    match a {
        Arg::Text(t) => Some(t),
        _ => None,
    }
}

fn bool_arg(a: &Arg) -> Result<bool, SymError> {
    match a {
        Arg::Logical { data, .. } if data.len() == 1 => Ok(data[0]),
        Arg::Double { re, .. } if re.len() == 1 => Ok(re[0] != 0.0),
        Arg::Text(t) if t.eq_ignore_ascii_case("true") => Ok(true),
        Arg::Text(t) if t.eq_ignore_ascii_case("false") => Ok(false),
        _ => Err(invalid("Value must be true or false.")),
    }
}

/// Default variable: symvar(f, 1), else x.
fn default_var(s: &SymArray) -> Arc<str> {
    if let Some(sf) = crate::symfun::SymFun::of(s)
        && let Some(a) = sf.args.first()
    {
        return a.clone();
    }
    match subs::symvar_n(s, 1).first().map(|e| e.node()) {
        Some(Node::Sym(n)) => n.clone(),
        _ => Arc::from("x"),
    }
}

fn scalar_sym(a: &Arg, ctx: &Context) -> R {
    let s = to_sym(a, ctx)?;
    if !s.is_scalar() {
        return Err(invalid("Integration limits must be scalars."));
    }
    Ok(s.data[0].clone())
}

fn is_var(a: &Arg) -> bool {
    matches!(a, Arg::Sym(s) if s.is_scalar() && matches!(s.data[0].node(), Node::Sym(n) if !n.starts_with('\'')))
}

struct IntArgs {
    f: SymArray,
    var: Option<Arc<str>>,
    limits: Option<(Expr, Expr)>,
    hold: bool,
    iac: bool,
}

fn parse_int_args(args: &[Arg], ctx: &Context, what: &str) -> Result<IntArgs, SymError> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    let mut pos: Vec<&Arg> = Vec::new();
    let mut k = 0;
    let (mut hold, mut iac) = (false, false);
    while k < args.len() {
        if let Some(t) = text_arg(&args[k])
            && k > 0
        {
            let v = args
                .get(k + 1)
                .ok_or_else(|| invalid(&format!("Name-value argument '{t}' needs a value.")))?;
            let l = t.to_ascii_lowercase();
            match l.as_str() {
                "hold" if what == "int" => hold = bool_arg(v)?,
                "ignoreanalyticconstraints" if what == "int" => iac = bool_arg(v)?,
                "ignorespecialcases" if what == "int" => {
                    bool_arg(v)?;
                }
                "principalvalue" if what == "int" => {
                    if bool_arg(v)? {
                        return Err(invalid("'PrincipalValue' is not supported yet."));
                    }
                }
                "reltol" | "abstol" | "maxfunctionevaluations" | "arrayvalued"
                    if what == "vpaintegral" => {}
                _ => {
                    return Err(invalid(&format!(
                        "'{t}' is not a valid name-value argument of {what}."
                    )));
                }
            }
            k += 2;
            continue;
        }
        pos.push(&args[k]);
        k += 1;
    }
    let f = to_sym(pos[0], ctx)?;
    let rest = &pos[1..];
    let (var, limits) = match rest.len() {
        0 => (None, None),
        1 if is_var(rest[0]) => (Some(name_of(rest[0], ctx)?), None),
        1 => (None, Some(vector_limits(rest[0], ctx)?)),
        2 if is_var(rest[0]) && rest[1].dims().iter().product::<usize>() == 2 => (
            Some(name_of(rest[0], ctx)?),
            Some(vector_limits(rest[1], ctx)?),
        ),
        2 => (
            None,
            Some((scalar_sym(rest[0], ctx)?, scalar_sym(rest[1], ctx)?)),
        ),
        3 => {
            if !is_var(rest[0]) {
                return Err(invalid("Integration variable must be a symbolic variable."));
            }
            (
                Some(name_of(rest[0], ctx)?),
                Some((scalar_sym(rest[1], ctx)?, scalar_sym(rest[2], ctx)?)),
            )
        }
        _ => return Err(invalid("Too many input arguments.")),
    };
    Ok(IntArgs {
        f,
        var,
        limits,
        hold,
        iac,
    })
}

fn name_of(a: &Arg, ctx: &Context) -> Result<Arc<str>, SymError> {
    match to_sym(a, ctx)?.data[0].node() {
        Node::Sym(n) => Ok(n.clone()),
        _ => Err(invalid("Integration variable must be a symbolic variable.")),
    }
}

fn vector_limits(a: &Arg, ctx: &Context) -> Result<(Expr, Expr), SymError> {
    let s = to_sym(a, ctx)?;
    if s.numel() != 2 {
        return Err(invalid(
            "Integration limits must be a vector with two elements.",
        ));
    }
    Ok((s.data[0].clone(), s.data[1].clone()))
}

/// Indefinite integral, unevaluated `int(f, x)` when no rule fits.
pub fn indefinite(f: &Expr, x: &str, iac: bool, ctx: &Context) -> R {
    let ig = Integrator::new(ctx, x, iac);
    match ig.antiderivative(f)? {
        Some(r) => Ok(r),
        None => Ok(Expr::call("int", vec![f.clone(), Expr::sym(x)])),
    }
}

/// `int(f)`, `int(f, x)`, `int(f, a, b)`, `int(f, x, a, b)`, `int(f, [a b])`, name-value
/// 'Hold', 'IgnoreAnalyticConstraints', 'IgnoreSpecialCases' ('PrincipalValue', true: error).
pub fn int_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    let p = parse_int_args(args, ctx, "int")?;
    let x = p.var.clone().unwrap_or_else(|| default_var(&p.f));
    let xe = Expr::sym(&x);
    let c: &Context = ctx;
    let body = match crate::symfun::SymFun::of(&p.f) {
        Some(sf) => sf.body,
        None => p.f.clone(),
    };
    let out = body.map(|e| {
        c.check_cancel()?;
        if p.hold {
            let mut v = vec![e.clone(), xe.clone()];
            if let Some((a, b)) = &p.limits {
                v.push(a.clone());
                v.push(b.clone());
            }
            return Ok(Expr::call("int", v));
        }
        match &p.limits {
            None => indefinite(e, &x, p.iac, c),
            Some((a, b)) => definite(e, &x, a, b, p.iac, c),
        }
    })?;
    // a symbolic function stays one: int(f) of f(x) = x^2 is f(x) = x^3/3 (doc: symfun input)
    if let Some(sf) = crate::symfun::SymFun::of(&p.f) {
        return Ok(vec![Arg::Sym(
            crate::symfun::SymFun::new(sf.args, out)?.into_value(),
        )]);
    }
    Ok(vec![Arg::Sym(out)])
}

// ---------------------------------------------------------------- vpaintegral

const XK: [f64; 8] = [
    0.991_455_371_120_812_6,
    0.949_107_912_342_758_5,
    0.864_864_423_359_769_1,
    0.741_531_185_599_394_4,
    0.586_087_235_467_691_1,
    0.405_845_151_377_397_2,
    0.207_784_955_007_898_5,
    0.0,
];
const WK: [f64; 8] = [
    0.022_935_322_010_529_22,
    0.063_092_092_629_978_55,
    0.104_790_010_322_250_2,
    0.140_653_259_715_525_9,
    0.169_004_726_639_267_9,
    0.190_350_578_064_785_4,
    0.204_432_940_075_298_9,
    0.209_482_141_084_727_8,
];
const WG: [f64; 4] = [
    0.129_484_966_168_869_7,
    0.279_705_391_489_276_7,
    0.381_830_050_505_118_9,
    0.417_959_183_673_469_4,
];

type Cx = (f64, f64);

/// G7-K15 on [a, b]: (Kronrod estimate, |K - G| error estimate).
fn gk15(
    f: &mut dyn FnMut(f64) -> Result<Cx, SymError>,
    a: f64,
    b: f64,
) -> Result<(Cx, f64), SymError> {
    let c = 0.5 * (a + b);
    let h = 0.5 * (b - a);
    let (mut k, mut g) = ((0.0, 0.0), (0.0, 0.0));
    for j in 0..8 {
        let pts: Vec<f64> = if j == 7 {
            vec![c]
        } else {
            vec![c - h * XK[j], c + h * XK[j]]
        };
        for p in pts {
            let v = f(p)?;
            k.0 += WK[j] * v.0;
            k.1 += WK[j] * v.1;
            if j % 2 == 1 {
                g.0 += WG[j / 2] * v.0;
                g.1 += WG[j / 2] * v.1;
            }
        }
    }
    let k = (k.0 * h, k.1 * h);
    let g = (g.0 * h, g.1 * h);
    // hypot: squaring overflowed for 10^200*x^1000 and the Inf estimate was accepted
    let err = (k.0 - g.0).hypot(k.1 - g.1);
    Ok((k, err))
}

/// Adaptive Gauss-Kronrod with a global error estimate.
fn adaptive(
    f: &mut dyn FnMut(f64) -> Result<Cx, SymError>,
    a: f64,
    b: f64,
    rel: f64,
    abs: f64,
    max_evals: usize,
    ctx: &Context,
) -> Result<Cx, SymError> {
    let mut parts: Vec<(f64, f64, Cx, f64)> = Vec::new();
    let (v, e) = gk15(f, a, b)?;
    parts.push((a, b, v, e));
    let mut evals = 15;
    loop {
        ctx.check_cancel()?;
        let tot = parts
            .iter()
            .fold((0.0, 0.0), |s, p| (s.0 + p.2.0, s.1 + p.2.1));
        let err: f64 = parts.iter().map(|p| p.3).sum();
        let mag = tot.0.hypot(tot.1);
        if !err.is_finite() || !tot.0.is_finite() || !tot.1.is_finite() {
            return Err(invalid(
                "Unable to compute the integral numerically: the integrand is not finite on the interval.",
            ));
        }
        if err <= abs.max(rel * mag) {
            return Ok(tot);
        }
        if evals + 30 > max_evals {
            return Err(invalid(&format!(
                "Unable to reach the requested tolerance within {max_evals} function evaluations."
            )));
        }
        let (k, _) =
            parts.iter().enumerate().fold(
                (0, -1.0),
                |best, (i, p)| if p.3 > best.1 { (i, p.3) } else { best },
            );
        let (pa, pb, _, _) = parts.swap_remove(k);
        let m = 0.5 * (pa + pb);
        let (v1, e1) = gk15(f, pa, m)?;
        let (v2, e2) = gk15(f, m, pb)?;
        parts.push((pa, m, v1, e1));
        parts.push((m, pb, v2, e2));
        evals += 30;
    }
}

fn num_opt(args: &[Arg], name: &str) -> Result<Option<f64>, SymError> {
    let mut k = 0;
    while k + 1 < args.len() {
        if let Some(t) = text_arg(&args[k])
            && t.eq_ignore_ascii_case(name)
        {
            let bad = || invalid(&format!("'{name}' must be a real scalar."));
            if let Arg::Double { re, .. } = &args[k + 1] {
                if re.len() != 1 {
                    return Err(bad());
                }
                return Ok(Some(re[0]));
            }
            if let Arg::Sym(s) = &args[k + 1] {
                if s.data.len() != 1 {
                    return Err(bad());
                }
                return match convert::to_complex(&s.data[0], &crate::Limits::default()) {
                    Ok((re, 0.0)) => Ok(Some(re)),
                    _ => Err(bad()),
                };
            }
            return Err(bad());
        }
        k += 1;
    }
    Ok(None)
}

/// `vpaintegral(f, a, b)`, `vpaintegral(f, x, a, b)`, 'RelTol' (1e-6), 'AbsTol' (1e-10),
/// 'MaxFunctionEvaluations' (10^5). Result: a float shown with 6 significant digits.
pub fn vpaintegral_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    let p = parse_int_args(args, ctx, "vpaintegral")?;
    let Some((a, b)) = p.limits.clone() else {
        return Err(invalid(
            "vpaintegral needs integration limits: vpaintegral(f, a, b) or vpaintegral(f, x, a, b).",
        ));
    };
    let rel = num_opt(args, "RelTol")?.unwrap_or(1e-6);
    let abs = num_opt(args, "AbsTol")?.unwrap_or(1e-10);
    let max_evals = num_opt(args, "MaxFunctionEvaluations")?
        .unwrap_or(1e5)
        .clamp(15.0, 1e7) as usize;
    if !(rel > 0.0 && abs >= 0.0) {
        return Err(invalid(
            "'RelTol' must be positive and 'AbsTol' nonnegative.",
        ));
    }
    let x = p.var.clone().unwrap_or_else(|| default_var(&p.f));
    let xe = Expr::sym(&x);
    let c: &Context = ctx;
    let ends = |e: &Expr| -> Result<f64, SymError> {
        if let Some(s) = e.inf_sign() {
            return Ok(if s > 0 {
                f64::INFINITY
            } else {
                f64::NEG_INFINITY
            });
        }
        match convert::to_complex(e, &c.limits) {
            Ok((re, im)) if im == 0.0 && !re.is_nan() => Ok(re),
            _ => Err(invalid("Integration limits must be real numbers.")),
        }
    };
    let (fa, fb) = (ends(&a)?, ends(&b)?);
    let digits = (-rel.log10()).ceil().clamp(1.0, 16.0) as u32;
    let out = p.f.map(|e0| {
        // functions double() cannot evaluate (sec, acoth, ...) go through exp and log once
        let probe = replace(e0, &xe, &rat(1, 3), c)?;
        let e = &if convert::to_complex(&probe, &c.limits).is_err() {
            let r = crate::simplify::rewrite_expr(e0, "exp", c)?;
            crate::simplify::rewrite_expr(&r, "log", c)?
        } else {
            e0.clone()
        };
        let mut eval = |t: f64| -> Result<Cx, SymError> {
            c.check_cancel()?;
            let r = convert::exact_rational(t).ok_or_else(|| invalid("Integration point is not finite."))?;
            let s = replace(e, &xe, &Expr::num(Number::real(r)), c)?;
            let v = convert::to_complex(&s, &c.limits).map_err(|_| {
                invalid("Unable to evaluate the integrand numerically: it must depend only on the integration variable.")
            })?;
            Ok(v)
        };
        let v = if fa == fb {
            (0.0, 0.0)
        } else if fa.is_finite() && fb.is_finite() {
            adaptive(&mut eval, fa, fb, rel, abs, max_evals, c)?
        } else {
            // x = a + t/(1 - t) on [0, 1), x = t/(1 - t^2) on (-1, 1) for (-Inf, Inf)
            let (lo, hi, sgn) = if fa < fb { (fa, fb, 1.0) } else { (fb, fa, -1.0) };
            let mut g = |t: f64| -> Result<Cx, SymError> {
                let (xv, w) = if lo.is_finite() {
                    (lo + t / (1.0 - t), 1.0 / ((1.0 - t) * (1.0 - t)))
                } else if hi.is_finite() {
                    (hi - t / (1.0 - t), 1.0 / ((1.0 - t) * (1.0 - t)))
                } else {
                    let d = 1.0 - t * t;
                    (t / d, (1.0 + t * t) / (d * d))
                };
                if !xv.is_finite() {
                    return Ok((0.0, 0.0));
                }
                let v = eval(xv)?;
                Ok((v.0 * w, v.1 * w))
            };
            let (ta, tb) = if lo.is_finite() || hi.is_finite() { (0.0, 1.0) } else { (-1.0, 1.0) };
            let r = adaptive(&mut g, ta, tb, rel, abs, max_evals, c)?;
            (r.0 * sgn, r.1 * sgn)
        };
        let re = convert::exact_rational(v.0).unwrap_or(RBig::ZERO);
        let im = convert::exact_rational(v.1).unwrap_or(RBig::ZERO);
        Ok(Expr::num(crate::float::round_number(Number::new(re, im), digits)))
    })?;
    Ok(vec![Arg::Sym(out)])
}
