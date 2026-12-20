//! l1 symbolic limits: `limit(f)`, `limit(f, a)`, `limit(f, x, a)`, `limit(f, x, a, 'left'|'right')`
//! (MathWorks limit doc page for behaviour and printed shapes; values checked with SymPy in
//! tests/cases/limit.tsv).
//!
//! Gruntz algorithm: every limit is moved to x -> +Inf (x = a + 1/t, a - 1/t or -t), the most rapidly
//! varying subexpressions (MRV set) are found, rewritten in one of them (w -> 0+), and the leading
//! term c0*w^e0 of a truncated generalised power series in w decides the limit (e0 > 0: 0, e0 < 0:
//! +-Inf by the sign of c0, e0 = 0: the limit of c0, which is in a lower comparability class).
//! Two-sided limits that differ give NaN (doc page); bounded oscillation (sin, cos of an unbounded
//! argument) gives 0 when multiplied by something that tends to 0, else NaN. Every walk is
//! depth-capped and the whole computation has a step budget; when it is exhausted (or a form is
//! unsupported) the result is the unevaluated `limit(f, x, a)` and `int` falls back to its simple
//! endpoint rule.

use std::cell::Cell;
use std::sync::Arc;

use dashu_ratio::RBig;

use crate::array::SymArray;
use crate::diff::derivative;
use crate::eval::Context;
use crate::expr::{Expr, Func, Node, try_add, try_add_all, try_div, try_mul, try_mul_all, try_pow};
use crate::funcs::{Arg, Out, to_sym};
use crate::integrate::{free_of, replace, simple_limit};
use crate::num::Number;
use crate::poly::{ExpandOpts, expand_expr};
use crate::simplify::apply_fn;
use crate::{SymError, convert, subs};

type R = Result<Expr, SymError>;
/// `Ok(None)`: undetermined (budget, depth, unsupported form).
type G<T> = Result<Option<T>, SymError>;

macro_rules! q {
    ($e:expr) => {
        match $e {
            Some(v) => v,
            None => return Ok(None),
        }
    };
}

/// Internal variable that tends to +Inf.
const T: &str = "_lim_t";
/// Internal series variable w -> 0+.
const W: &str = "_lim_w";
/// Dummy argument for Taylor coefficients.
const U: &str = "_lim_u";
/// Max recursion depth of limit/mrv/leadterm calls.
const DEPTH: usize = 20;
/// Max steps (mrv, leadterm and series nodes) for one limit.
const STEPS: usize = 30_000;
/// Max Taylor terms of one series composition.
const MAX_TERMS: usize = 40;

fn int(v: i64) -> Expr {
    Expr::int(v)
}

fn rat_expr(r: &RBig) -> Expr {
    Expr::num(Number::real(r.clone()))
}

fn exp_of(a: &Expr, ctx: &Context) -> R {
    apply_fn(&Func::Exp, std::slice::from_ref(a), &ctx.limits)
}

fn log_of(a: &Expr, ctx: &Context) -> R {
    if let Node::Fn(Func::Exp, v) = a.node() {
        return Ok(v[0].clone());
    }
    apply_fn(&Func::Log, std::slice::from_ref(a), &ctx.limits)
}

fn real_rat(e: &Expr) -> Option<RBig> {
    e.as_number()
        .filter(|n| n.is_real() && n.float.is_none())
        .map(|n| n.re.clone())
}

/// Sign of a constant (x-free) expression, numerically.
fn const_sign(e: &Expr, ctx: &Context) -> Option<i8> {
    if let Some(s) = e.inf_sign() {
        return Some(s);
    }
    if let Some(n) = e.as_number() {
        return if n.is_real() { n.sign() } else { None };
    }
    // assumptions (assume(n > 0)) decide symbolic constants
    if crate::assume::is_positive(e, ctx) == Some(true) {
        return Some(1);
    }
    if crate::assume::is_negative(e, ctx) == Some(true) {
        return Some(-1);
    }
    match convert::to_complex(e, &ctx.limits) {
        Ok((re, im)) if re.is_finite() && im.abs() <= 1e-12 * re.abs() && re != 0.0 => {
            Some(if re > 0.0 { 1 } else { -1 })
        }
        _ => None,
    }
}

fn has_imag(e: &Expr) -> bool {
    let mut stack: Vec<&Expr> = vec![e];
    while let Some(t) = stack.pop() {
        if let Node::Num(n) = t.node()
            && !n.is_real()
        {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

/// sin/cos of a real x-dependent argument (bounded by 1); complex arguments are not bounded.
fn is_bounded_trig(e: &Expr, x: &str) -> bool {
    matches!(e.node(), Node::Fn(Func::Sin | Func::Cos, v) if !free_of(&v[0], x) && !has_imag(&v[0]))
}

// ---------------------------------------------------------------- series in w

/// Truncated series sum c_k w^e_k (ascending exponents), known exactly below `p` (None: exact).
#[derive(Clone)]
struct Ser {
    t: Vec<(RBig, Expr)>,
    p: Option<RBig>,
}

fn pmin(a: &Option<RBig>, b: &Option<RBig>) -> Option<RBig> {
    match (a, b) {
        (Some(x), Some(y)) => Some(if x < y { x.clone() } else { y.clone() }),
        (Some(x), None) | (None, Some(x)) => Some(x.clone()),
        (None, None) => None,
    }
}

fn padd(a: &Option<RBig>, b: &RBig) -> Option<RBig> {
    a.as_ref().map(|x| x + b)
}

impl Ser {
    fn konst(c: Expr) -> Ser {
        if c.is_zero() {
            return Ser { t: vec![], p: None };
        }
        Ser {
            t: vec![(RBig::ZERO, c)],
            p: None,
        }
    }
    fn unknown(p: RBig) -> Ser {
        Ser {
            t: vec![],
            p: Some(p),
        }
    }
    /// Lowest known exponent (or the precision when nothing is known); None = exact zero.
    fn lo(&self) -> Option<RBig> {
        match self.t.first() {
            Some((e, _)) => Some(e.clone()),
            None => self.p.clone(),
        }
    }
    fn trunc(mut self, cap: &RBig) -> Ser {
        self.p = pmin(&self.p, &Some(cap.clone()));
        let p = self.p.clone();
        self.t
            .retain(|(e, c)| !c.is_zero() && p.as_ref().is_none_or(|p| e < p));
        self
    }
}

struct Gz<'a> {
    ctx: &'a Context,
    steps: Cell<usize>,
    osc: Cell<bool>,
}

impl Gz<'_> {
    fn step(&self) -> Result<bool, SymError> {
        self.ctx.check_cancel()?;
        let s = self.steps.get() + 1;
        self.steps.set(s);
        Ok(s <= STEPS)
    }

    fn tidy(&self, c: &Expr) -> R {
        if c.as_number().is_some() || c.size() > 400 {
            return Ok(c.clone());
        }
        let e = expand_expr(
            c,
            ExpandOpts {
                arithmetic_only: true,
                ignore_analytic: false,
            },
            self.ctx,
        )?;
        Ok(if e.is_zero() || e.size() < c.size() {
            e
        } else {
            c.clone()
        })
    }

    fn s_add(&self, a: &Ser, b: &Ser, cap: &RBig) -> Result<Ser, SymError> {
        let lim = &self.ctx.limits;
        let mut t: Vec<(RBig, Expr)> = Vec::with_capacity(a.t.len() + b.t.len());
        let (mut i, mut j) = (0, 0);
        while i < a.t.len() || j < b.t.len() {
            if j >= b.t.len() || (i < a.t.len() && a.t[i].0 < b.t[j].0) {
                t.push(a.t[i].clone());
                i += 1;
            } else if i >= a.t.len() || b.t[j].0 < a.t[i].0 {
                t.push(b.t[j].clone());
                j += 1;
            } else {
                let c = try_add(&a.t[i].1, &b.t[j].1, lim)?;
                t.push((a.t[i].0.clone(), self.tidy(&c)?));
                i += 1;
                j += 1;
            }
        }
        Ok(Ser {
            t,
            p: pmin(&a.p, &b.p),
        }
        .trunc(cap))
    }

    fn s_mul(&self, a: &Ser, b: &Ser, cap: &RBig) -> Result<Ser, SymError> {
        let lim = &self.ctx.limits;
        let (la, lb) = match (a.lo(), b.lo()) {
            (Some(x), Some(y)) => (x, y),
            _ => return Ok(Ser { t: vec![], p: None }),
        };
        let p = pmin(
            &pmin(&padd(&a.p, &lb), &padd(&b.p, &la)),
            &Some(cap.clone()),
        );
        let mut acc: Vec<(RBig, Expr)> = Vec::new();
        for (ea, ca) in &a.t {
            for (eb, cb) in &b.t {
                let e = ea + eb;
                if p.as_ref().is_some_and(|p| &e >= p) {
                    continue;
                }
                let c = try_mul(ca, cb, lim)?;
                match acc.iter_mut().find(|(k, _)| *k == e) {
                    Some(slot) => slot.1 = try_add(&slot.1, &c, lim)?,
                    None => acc.push((e, c)),
                }
            }
        }
        acc.sort_by(|x, y| x.0.cmp(&y.0));
        for slot in acc.iter_mut() {
            slot.1 = self.tidy(&slot.1)?;
        }
        Ok(Ser { t: acc, p }.trunc(cap))
    }

    fn s_scale(&self, a: &Ser, c: &Expr, shift: &RBig, cap: &RBig) -> Result<Ser, SymError> {
        let lim = &self.ctx.limits;
        let mut t = Vec::with_capacity(a.t.len());
        for (e, k) in &a.t {
            t.push((e + shift, try_mul(k, c, lim)?));
        }
        Ok(Ser {
            t,
            p: padd(&a.p, shift),
        }
        .trunc(cap))
    }

    /// Split a = c w^e (1 + r): (c, e, r) with r of positive order. None: nothing known.
    fn split(&self, a: &Ser, cap: &RBig) -> Result<Option<(Expr, RBig, Ser)>, SymError> {
        let Some((e, c)) = a.t.first().cloned() else {
            return Ok(None);
        };
        let lim = &self.ctx.limits;
        let mut t = Vec::new();
        for (k, v) in &a.t[1..] {
            t.push((k - &e, try_div(v, &c, lim)?));
        }
        let r = Ser {
            t,
            p: a.p.as_ref().map(|p| p - &e),
        };
        let rcap = cap - &e + RBig::from(4u8);
        Ok(Some((c, e.clone(), r.trunc(&rcap))))
    }

    /// sum_k coef(k) r^k for r of positive order, up to the cap (shifted by `shift`).
    fn compose(
        &self,
        coef: &dyn Fn(usize) -> R,
        r: &Ser,
        shift: &RBig,
        cap: &RBig,
    ) -> Result<Option<Ser>, SymError> {
        let rcap = cap - shift;
        let c0 = coef(0)?;
        let mut out = Ser::konst(c0);
        let Some(lr) = r.lo() else {
            return Ok(Some(out));
        };
        if lr <= RBig::ZERO {
            return Ok(None);
        }
        let mut pw = r.clone();
        for k in 1..=MAX_TERMS {
            if !self.step()? {
                return Ok(None);
            }
            match pw.lo() {
                Some(l) if l < rcap => {}
                _ => break,
            }
            let ck = coef(k)?;
            if ck.is_nan() || ck.inf_sign().is_some() {
                return Ok(None);
            }
            let term = self.s_scale(&pw, &ck, &RBig::ZERO, &rcap)?;
            out = self.s_add(&out, &term, &rcap)?;
            pw = self.s_mul(&pw, r, &rcap)?;
            if k == MAX_TERMS {
                out.p = pmin(&out.p, &pw.lo());
            }
        }
        out.p = pmin(&out.p, &r.p);
        Ok(Some(out.trunc(&rcap)))
    }

    /// Taylor coefficients f^(k)(s0)/k! of f(u) at u = s0.
    fn taylor(&self, f: &Func, s0: &Expr, n: usize) -> Result<Vec<Expr>, SymError> {
        let lim = &self.ctx.limits;
        let u = Expr::sym(U);
        let mut d = apply_fn(f, std::slice::from_ref(&u), lim)?;
        let mut out = Vec::with_capacity(n + 1);
        let mut fact = RBig::ONE;
        for k in 0..=n {
            if k > 0 {
                d = derivative(&d, U, self.ctx)?;
                fact *= RBig::from(k as u64);
            }
            let v = replace(&d, &u, s0, self.ctx)?;
            out.push(try_div(&v, &rat_expr(&fact), lim)?);
        }
        Ok(out)
    }

    fn ser(&self, e: &Expr, x: &str, g: &Expr, cap: &RBig, d: usize) -> G<Ser> {
        if d > self.ctx.limits.max_depth || !self.step()? {
            return Ok(None);
        }
        if free_of(e, W) {
            return Ok(Some(Ser::konst(e.clone())));
        }
        let lim = &self.ctx.limits;
        let one = RBig::ONE;
        Ok(Some(match e.node() {
            Node::Sym(_) => Ser {
                t: vec![(one, int(1))],
                p: None,
            }
            .trunc(cap),
            Node::Add(v) => {
                let mut acc = Ser { t: vec![], p: None };
                for t in v {
                    let s = q!(self.ser(t, x, g, cap, d + 1)?);
                    acc = self.s_add(&acc, &s, cap)?;
                }
                acc
            }
            Node::Mul(v) => {
                // multiply with extra headroom: negative orders of later factors eat precision
                let wide = cap + RBig::from(8u8);
                let mut acc = Ser::konst(int(1));
                for t in v {
                    let s = q!(self.ser(t, x, g, &wide, d + 1)?);
                    acc = self.s_mul(&acc, &s, &wide)?;
                }
                acc.trunc(cap)
            }
            Node::Pow(b, p) => {
                if !free_of(p, W) {
                    let lb = q!(self.ser_log(b, x, g, cap, d)?);
                    let sp = q!(self.ser(p, x, g, cap, d + 1)?);
                    let prod = self.s_mul(&sp, &lb, cap)?;
                    return self.ser_exp(&prod, cap);
                }
                let wide = cap + RBig::from(8u8);
                let sb = q!(self.ser(b, x, g, &wide, d + 1)?);
                let Some((c, eb, r)) = self.split(&sb, &wide)? else {
                    // base vanishes below the widened cap: its order (and a pole of b^p) is unknown
                    return Ok(None);
                };
                let (shift, cq) = match real_rat(p) {
                    Some(qv) => (&eb * &qv, try_pow(&c, p, lim)?),
                    None if eb == RBig::ZERO => (RBig::ZERO, try_pow(&c, p, lim)?),
                    None => return Ok(None),
                };
                let pe = p.clone();
                let coef = move |k: usize| -> R {
                    // binomial(p, k)
                    let mut acc = int(1);
                    for j in 0..k {
                        let f = try_add(&pe, &int(-(j as i64)), lim)?;
                        acc = try_div(&try_mul(&acc, &f, lim)?, &int(j as i64 + 1), lim)?;
                    }
                    Ok(acc)
                };
                let s = q!(self.compose(&coef, &r, &shift, cap)?);
                self.s_scale(&s, &cq, &shift, cap)?
            }
            Node::Fn(Func::Exp, v) => {
                let s = q!(self.ser(&v[0], x, g, cap, d + 1)?);
                return self.ser_exp(&s, cap);
            }
            Node::Fn(Func::Log, v) => return self.ser_log(&v[0], x, g, cap, d),
            Node::Fn(f @ (Func::Abs | Func::Sign), v) => {
                let s = q!(self.ser(&v[0], x, g, cap, d + 1)?);
                let Some((c, _, _)) = self.split(&s, cap)? else {
                    return Ok(None);
                };
                let sg = q!(self.sign_inf(&c, x, d + 1)?);
                if sg == 0 {
                    return Ok(None);
                }
                if *f == Func::Sign {
                    Ser::konst(int(sg as i64))
                } else {
                    self.s_scale(&s, &int(sg as i64), &RBig::ZERO, cap)?
                }
            }
            Node::Fn(
                Func::Floor
                | Func::Ceil
                | Func::Round
                | Func::Fix
                | Func::Heaviside
                | Func::Dirac
                | Func::Real
                | Func::Imag
                | Func::Conj,
                _,
            ) => return Ok(None),
            Node::Fn(f, v) if v.len() == 1 && !f.is_named() => {
                let s = q!(self.ser(&v[0], x, g, cap, d + 1)?);
                let neg = s.t.iter().any(|(k, _)| k < &RBig::ZERO);
                if neg {
                    if matches!(f, Func::Sin | Func::Cos) {
                        self.osc.set(true);
                        return Ok(None);
                    }
                    if matches!(f, Func::Atan | Func::Acot) {
                        // atan(s) = sign(s)*pi/2 - atan(1/s) for s -> +-Inf; acot(s) = atan(1/s)
                        let (c, _, _) = q!(self.split(&s, cap)?);
                        let sg = q!(self.sign_inf(&c, x, d + 1)?);
                        let inv = q!(self.s_inv(&s, cap)?);
                        let at = q!(self.ser_fn(&Func::Atan, &inv, cap)?);
                        if *f == Func::Acot {
                            return Ok(Some(at));
                        }
                        let half = try_mul(&Expr::pi(), &Expr::rational(sg as i64, 2), lim)?;
                        let mneg = self.s_scale(&at, &int(-1), &RBig::ZERO, cap)?;
                        return Ok(Some(self.s_add(&Ser::konst(half), &mneg, cap)?));
                    }
                    if matches!(f, Func::Erf | Func::Erfc) {
                        let (c, _, _) = q!(self.split(&s, cap)?);
                        let sg = q!(self.sign_inf(&c, x, d + 1)?);
                        if sg == 0 {
                            return Ok(None);
                        }
                        let val = if *f == Func::Erf {
                            int(sg as i64)
                        } else if sg > 0 {
                            int(0)
                        } else {
                            int(2)
                        };
                        return Ok(Some(Ser::konst(val)));
                    }
                    if *f == Func::Dawson {
                        // F(s) ~ sum_{k>=0} (2k-1)!! / 2^(k+1) * (1/s)^(2k+1) as s -> +-Inf
                        let inv = q!(self.s_inv(&s, cap)?);
                        let inv2 = self.s_mul(&inv, &inv, cap)?;
                        let mut pw = inv;
                        let mut out = Ser { t: vec![], p: None };
                        let mut num_f = RBig::ONE;
                        let mut den_f = RBig::from(2u8);
                        for k in 0..MAX_TERMS {
                            if !self.step()? {
                                return Ok(None);
                            }
                            match pw.lo() {
                                Some(l) if &l < cap => {}
                                _ => break,
                            }
                            if k > 0 {
                                num_f *= RBig::from(2 * k as u64 - 1);
                                den_f *= RBig::from(2u8);
                            }
                            let ck = rat_expr(&(&num_f / &den_f));
                            let term = self.s_scale(&pw, &ck, &RBig::ZERO, cap)?;
                            out = self.s_add(&out, &term, cap)?;
                            pw = self.s_mul(&pw, &inv2, cap)?;
                        }
                        return Ok(Some(out.trunc(cap)));
                    }
                    return Ok(None);
                }
                if *f == Func::Gamma {
                    let (s0, r) = split0(&s);
                    if let Some(n_big) = s0
                        .as_number()
                        .filter(|n| {
                            n.is_real() && n.is_integer() && (n.is_zero() || n.is_negative())
                        })
                        .and_then(|n| n.to_ibig())
                        && let Ok(neg_n) = i64::try_from(&n_big)
                        && neg_n >= -20
                    {
                        // Gamma(-n + r) = Gamma(1 + r) / (r * (r - 1) * ... * (r - n))
                        let n = (-neg_n) as usize;
                        let wide = cap + RBig::from(6u8);
                        let one_p_r = self.s_add(&Ser::konst(int(1)), &r, &wide)?;
                        let g1 = q!(self.ser_fn(&Func::Gamma, &one_p_r, &wide)?);
                        let mut denom = r.clone();
                        for j in 1..=n {
                            let fac = self.s_add(&r, &Ser::konst(int(-(j as i64))), &wide)?;
                            denom = self.s_mul(&denom, &fac, &wide)?;
                        }
                        let inv_d = q!(self.s_inv(&denom, &wide)?);
                        return Ok(Some(self.s_mul(&g1, &inv_d, cap)?));
                    }
                }
                if *f == Func::Gammaln {
                    let (s0, r) = split0(&s);
                    if s0.is_zero()
                        && let Some((c, e, r1)) = self.split(&r, cap)?
                    {
                        // gammaln(r) = gammaln(1 + r) - log(r)
                        let wide = cap + RBig::from(4u8);
                        let one_p_r = self.s_add(&Ser::konst(int(1)), &r, &wide)?;
                        let lg1 = q!(self.ser_fn(&Func::Gammaln, &one_p_r, &wide)?);
                        let c0 = try_add(
                            &log_of(&c, self.ctx)?,
                            &try_mul(&rat_expr(&-e), g, lim)?,
                            lim,
                        )?;
                        let coef = |k: usize| -> R {
                            if k == 0 {
                                return Ok(c0.clone());
                            }
                            let sg = if k % 2 == 1 { 1 } else { -1 };
                            Ok(Expr::rational(sg, k as i64))
                        };
                        let lr = q!(self.compose(&coef, &r1, &RBig::ZERO, cap)?);
                        let neg_lr = self.s_scale(&lr, &int(-1), &RBig::ZERO, cap)?;
                        return Ok(Some(self.s_add(&lg1, &neg_lr, cap)?));
                    }
                }
                q!(self.ser_fn(f, &s, cap)?)
            }
            _ => return Ok(None),
        }))
    }

    fn s_inv(&self, a: &Ser, cap: &RBig) -> G<Ser> {
        let wide = cap + RBig::from(8u8);
        let Some((c, e, r)) = self.split(a, &wide)? else {
            return Ok(None);
        };
        let shift = -e;
        let coef = |k: usize| -> R { Ok(int(if k.is_multiple_of(2) { 1 } else { -1 })) };
        let s = q!(self.compose(&coef, &r, &shift, cap)?);
        let ci = try_div(&int(1), &c, &self.ctx.limits)?;
        Ok(Some(self.s_scale(&s, &ci, &shift, cap)?))
    }

    /// f(s) for f analytic at the constant term s0 of s (no negative orders).
    fn ser_fn(&self, f: &Func, s: &Ser, cap: &RBig) -> G<Ser> {
        if s.p.as_ref().is_some_and(|p| p <= &RBig::ZERO) {
            return Ok(Some(Ser::unknown(RBig::ZERO)));
        }
        let (s0, r) = split0(s);
        let lr = r.lo();
        let n = match &lr {
            Some(l) if l > &RBig::ZERO => {
                let k = (cap / l).ceil();
                usize::try_from(&k).unwrap_or(MAX_TERMS).min(MAX_TERMS) + 1
            }
            _ => 0,
        };
        let co = self.taylor(f, &s0, n)?;
        if co.iter().any(|c| c.is_nan() || c.inf_sign().is_some()) {
            return Ok(None);
        }
        // apply_fn leaves poles such as gamma(0) unevaluated: not analytic there
        if !is_entire(f) && co.first().is_some_and(|c| pole_value(c, self.ctx)) {
            return Ok(None);
        }
        let coef = |k: usize| -> R { Ok(co.get(k).cloned().unwrap_or_else(|| int(0))) };
        let mut out = q!(self.compose(&coef, &r, &RBig::ZERO, cap)?);
        if n < MAX_TERMS {
            return Ok(Some(out));
        }
        out.p = pmin(&out.p, &Some(cap.clone()));
        Ok(Some(out))
    }

    fn ser_exp(&self, s: &Ser, cap: &RBig) -> G<Ser> {
        if s.t.iter().any(|(k, _)| k < &RBig::ZERO) {
            return Ok(None);
        }
        if s.p.as_ref().is_some_and(|p| p <= &RBig::ZERO) {
            return Ok(Some(Ser::unknown(RBig::ZERO)));
        }
        let (s0, r) = split0(s);
        let e0 = exp_of(&s0, self.ctx)?;
        let lim = &self.ctx.limits;
        let coef = |k: usize| -> R {
            let mut f = RBig::ONE;
            for j in 2..=k {
                f *= RBig::from(j as u64);
            }
            try_div(&e0, &rat_expr(&f), lim)
        };
        self.compose(&coef, &r, &RBig::ZERO, cap)
    }

    fn ser_log(&self, b: &Expr, x: &str, g: &Expr, cap: &RBig, d: usize) -> G<Ser> {
        let lim = &self.ctx.limits;
        let wide = cap + RBig::from(8u8);
        let sb = q!(self.ser(b, x, g, &wide, d + 1)?);
        let Some((c, e, r)) = self.split(&sb, &wide)? else {
            return Ok(Some(Ser::unknown(RBig::ZERO)));
        };
        // log(c w^e (1 + r)) = log(c) + e*log(w) + log(1 + r), log(w) = -g
        let c0 = try_add(
            &log_of(&c, self.ctx)?,
            &try_mul(&rat_expr(&-e), g, lim)?,
            lim,
        )?;
        let coef = |k: usize| -> R {
            if k == 0 {
                return Ok(c0.clone());
            }
            let s = if k % 2 == 1 { 1 } else { -1 };
            Ok(Expr::rational(s, k as i64))
        };
        self.compose(&coef, &r, &RBig::ZERO, cap)
    }

    // ------------------------------------------------------------ Gruntz core

    /// Most rapidly varying subexpressions of e (x or exp(..) nodes) as x -> +Inf.
    // Port of SymPy gruntz.py (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
    fn mrv(&self, e: &Expr, x: &str, d: usize) -> G<Vec<Expr>> {
        if d > self.ctx.limits.max_depth || !self.step()? {
            return Ok(None);
        }
        if free_of(e, x) {
            return Ok(Some(vec![]));
        }
        Ok(Some(match e.node() {
            Node::Sym(_) => vec![e.clone()],
            Node::Add(v) | Node::Mul(v) | Node::Fn(_, v)
                if !matches!(e.node(), Node::Fn(Func::Exp, _)) =>
            {
                let mut acc = vec![];
                for t in v {
                    let m = q!(self.mrv(t, x, d + 1)?);
                    acc = q!(self.mrv_max(acc, m, x, d)?);
                }
                acc
            }
            Node::Pow(b, p) => {
                let mb = q!(self.mrv(b, x, d + 1)?);
                let mp = q!(self.mrv(p, x, d + 1)?);
                q!(self.mrv_max(mb, mp, x, d)?)
            }
            Node::Fn(Func::Exp, v) => {
                let inner = q!(self.mrv(&v[0], x, d + 1)?);
                let la = q!(self.lim_inf(&v[0], x, d + 1)?);
                if la.inf_sign().is_some() {
                    q!(self.mrv_max(vec![e.clone()], inner, x, d)?)
                } else {
                    inner
                }
            }
            _ => return Ok(None),
        }))
    }

    // Port of SymPy gruntz.py (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
    fn mrv_max(&self, f: Vec<Expr>, g: Vec<Expr>, x: &str, d: usize) -> G<Vec<Expr>> {
        if f.is_empty() {
            return Ok(Some(g));
        }
        if g.is_empty() {
            return Ok(Some(f));
        }
        if g.iter().any(|t| f.contains(t)) {
            let mut out = f;
            for t in g {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
            return Ok(Some(out));
        }
        // SymPy mrv_max3: x against exp(..) of an unbounded argument, the exp side wins
        let has_x = |v: &[Expr]| v.iter().any(|t| matches!(t.node(), Node::Sym(_)));
        if has_x(&f) {
            return Ok(Some(g));
        }
        if has_x(&g) {
            return Ok(Some(f));
        }
        let lf = log_of(&f[0], self.ctx)?;
        let lg = log_of(&g[0], self.ctx)?;
        let ratio = try_div(&lf, &lg, &self.ctx.limits)?;
        let c = q!(self.lim_inf(&ratio, x, d + 1)?);
        if c.is_zero() {
            return Ok(Some(g));
        }
        if c.inf_sign().is_some() {
            return Ok(Some(f));
        }
        if c.is_nan() {
            return Ok(None);
        }
        let mut out = f;
        for t in g {
            if !out.contains(&t) {
                out.push(t);
            }
        }
        Ok(Some(out))
    }

    /// Leading term (c0, e0) of e in the MRV variable w -> 0+ (c0 in a lower class, may hold x).
    // Port of SymPy gruntz.py (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
    fn leadterm(&self, e: &Expr, x: &str, d: usize) -> G<(Expr, RBig)> {
        if d > DEPTH {
            return Ok(None);
        }
        if free_of(e, x) {
            return Ok(Some((e.clone(), RBig::ZERO)));
        }
        // move up x -> exp(x) until x is not in the MRV set (Gruntz moveup), then recompute it
        let mut e = e.clone();
        let mut ups = 0;
        let mut om = loop {
            let omega = q!(self.mrv(&e, x, d + 1)?);
            if omega.is_empty() {
                return Ok(Some((e, RBig::ZERO)));
            }
            if !omega.iter().any(|t| matches!(t.node(), Node::Sym(_))) {
                break omega;
            }
            ups += 1;
            if ups > 6 {
                return Ok(None);
            }
            let ex = exp_of(&Expr::sym(x), self.ctx)?;
            e = prep(&e, x, Some(&ex), self.ctx, 0)?;
        };
        let e = &e;
        // w = exp(-G) with the smallest MRV element (innermost)
        om.sort_by_key(|t| t.size());
        let Node::Fn(Func::Exp, v) = om[0].node() else {
            return Ok(None);
        };
        let g0 = v[0].clone();
        let sg = q!(self.sign_inf(&g0, x, d + 1)?);
        let lim = &self.ctx.limits;
        let big_g = match sg {
            1 => g0,
            -1 => try_mul(&g0, &int(-1), lim)?,
            _ => return Ok(None),
        };
        let w = Expr::sym(W);
        let mut f = e.clone();
        om.sort_by_key(|t| std::cmp::Reverse(t.size()));
        for t in &om {
            let Node::Fn(Func::Exp, v) = t.node() else {
                return Ok(None);
            };
            let h = &v[0];
            let c = q!(self.lim_inf(&try_div(h, &big_g, lim)?, x, d + 1)?);
            let Some(cr) = real_rat(&c) else {
                return Ok(None);
            };
            // exp(h) = exp(h - c*G) * w^(-c)
            let rest = exp_of(
                &crate::expr::try_sub(h, &try_mul(&c, &big_g, lim)?, lim)?,
                self.ctx,
            )?;
            let new = try_mul(&rest, &try_pow(&w, &rat_expr(&-cr), lim)?, lim)?;
            f = replace(&f, t, &new, self.ctx)?;
        }
        if !free_of(&f, x) && free_of(&f, W) {
            // rewriting merged the MRV elements away: retry on the rewritten form
            if f == *e {
                return Ok(None);
            }
            return self.leadterm(&f, x, d + 1);
        }
        let mut cap = RBig::from(3u8);
        for _ in 0..4 {
            let s = q!(self.ser(&f, x, &big_g, &cap, d + 1)?);
            if let Some((e0, c0)) = s.t.first() {
                if !free_of(c0, W) {
                    return Ok(None);
                }
                return Ok(Some((c0.clone(), e0.clone())));
            }
            if s.p.is_none() {
                return Ok(Some((int(0), RBig::ZERO)));
            }
            cap = &cap * RBig::from(2u8) + RBig::from(2u8);
        }
        Ok(None)
    }

    /// Sign of e as x -> +Inf (eventually).
    // Port of SymPy gruntz.py (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
    fn sign_inf(&self, e: &Expr, x: &str, d: usize) -> G<i8> {
        if d > DEPTH {
            return Ok(None);
        }
        if free_of(e, x) {
            return Ok(const_sign(e, self.ctx));
        }
        match e.node() {
            Node::Sym(_) | Node::Fn(Func::Exp, _) => return Ok(Some(1)),
            Node::Mul(v) => {
                let mut s = 1i8;
                for t in v {
                    s *= q!(self.sign_inf(t, x, d + 1)?);
                }
                return Ok(Some(s));
            }
            Node::Pow(b, p) if real_rat(p).is_some() => {
                let sb = q!(self.sign_inf(b, x, d + 1)?);
                if sb >= 0 {
                    return Ok(Some(sb));
                }
            }
            _ => {}
        }
        let (c0, _) = q!(self.leadterm(e, x, d + 1)?);
        if c0.is_zero() {
            return Ok(Some(0));
        }
        self.sign_inf(&c0, x, d + 1)
    }

    /// Limit of e as x -> +Inf (e already prepared).
    // Port of SymPy gruntz.py (BSD-3-Clause, see notices/SYMPY-LICENSE.txt)
    fn lim_inf(&self, e: &Expr, x: &str, d: usize) -> G<Expr> {
        if d > DEPTH || !self.step()? {
            return Ok(None);
        }
        if free_of(e, x) {
            return Ok(Some(e.clone()));
        }
        if matches!(e.node(), Node::Sym(_)) {
            return Ok(Some(Expr::inf()));
        }
        // Direct monotone-infinity rules for special functions whose argument diverges,
        // plus constant-multiple products like `-erfi(t)` (from `erfi(x)` as `x -> -Inf`).
        if let Node::Mul(fs) = e.node() {
            let (c_facs, dep_facs): (Vec<Expr>, Vec<Expr>) =
                fs.iter().cloned().partition(|t| free_of(t, x));
            if dep_facs.len() == 1
                && !c_facs.is_empty()
                && matches!(
                    dep_facs[0].node(),
                    Node::Fn(
                        Func::Gamma
                            | Func::Gammaln
                            | Func::Erfi
                            | Func::Igamma
                            | Func::Erfinv
                            | Func::Erfcinv,
                        _
                    )
                )
                && let Some(lv) = self.lim_inf(&dep_facs[0], x, d + 1)?
            {
                let c_expr = try_mul_all(&c_facs, &self.ctx.limits)?;
                if let Some(sg_lv) = lv.inf_sign() {
                    if let Some(sg_c) = const_sign(&c_expr, self.ctx)
                        && sg_c != 0
                    {
                        return Ok(Some(if sg_c * sg_lv > 0 {
                            Expr::inf()
                        } else {
                            Expr::neg_inf()
                        }));
                    }
                } else {
                    return Ok(Some(try_mul(&c_expr, &lv, &self.ctx.limits)?));
                }
            }
        }
        match e.node() {
            Node::Fn(Func::Gamma | Func::Gammaln, v) if v.len() == 1 => {
                if let Some(la) = self.lim_inf(&v[0], x, d + 1)?
                    && la.inf_sign() == Some(1)
                {
                    return Ok(Some(Expr::inf()));
                }
            }
            Node::Fn(Func::Erfi, v) if v.len() == 1 => {
                if let Some(la) = self.lim_inf(&v[0], x, d + 1)?
                    && let Some(sg) = la.inf_sign()
                {
                    return Ok(Some(if sg > 0 { Expr::inf() } else { Expr::neg_inf() }));
                }
            }
            Node::Fn(Func::Igamma, v) if v.len() == 2 && free_of(&v[0], x) => {
                if let Some(la) = self.lim_inf(&v[1], x, d + 1)?
                    && la.inf_sign() == Some(1)
                {
                    return Ok(Some(int(0)));
                }
            }
            Node::Fn(Func::Erfinv, v) if v.len() == 1 => {
                if let Some(la) = self.lim_inf(&v[0], x, d + 1)? {
                    if la.is_one() {
                        return Ok(Some(Expr::inf()));
                    }
                    if la.as_number().is_some_and(Number::is_minus_one) {
                        return Ok(Some(Expr::neg_inf()));
                    }
                }
            }
            Node::Fn(Func::Erfcinv, v) if v.len() == 1 => {
                if let Some(la) = self.lim_inf(&v[0], x, d + 1)? {
                    if la.is_zero() {
                        return Ok(Some(Expr::inf()));
                    }
                    if la
                        .as_number()
                        .is_some_and(|n| n.is_real() && n.re == RBig::from(2))
                    {
                        return Ok(Some(Expr::neg_inf()));
                    }
                }
            }
            _ => {}
        }
        let (c0, e0) = q!(self.leadterm(e, x, d + 1)?);
        if c0.is_zero() {
            return Ok(Some(int(0)));
        }
        if e0 > RBig::ZERO {
            // w^e0*c0 -> 0 needs c0 bounded: 1/sin(x) is not (exp(-x)/sin(x) has no limit)
            if vanishing_trig_denominator(&c0, x) {
                return Ok(Some(Expr::nan()));
            }
            return Ok(Some(int(0)));
        }
        if e0 < RBig::ZERO {
            let s = q!(self.sign_inf(&c0, x, d + 1)?);
            return Ok(match s {
                1 => Some(Expr::inf()),
                -1 => Some(Expr::neg_inf()),
                _ => None,
            });
        }
        self.lim_inf(&c0, x, d + 1)
    }

    /// Top level: Gruntz, then the bounded-oscillation rule.
    fn top(&self, e: &Expr, x: &str) -> G<Expr> {
        if let Some(v) = self.lim_inf(e, x, 0)? {
            return Ok(Some(v));
        }
        if !self.osc.get() {
            return Ok(None);
        }
        let lim = &self.ctx.limits;
        if is_bounded_trig(e, x) {
            return Ok(Some(Expr::nan()));
        }
        match e.node() {
            Node::Mul(v) => {
                // bounded factors are the trig factors whose own limit does not exist
                let mut b = Vec::new();
                let mut rest = Vec::new();
                for t in v {
                    if is_bounded_trig(t, x) && self.lim_inf(t, x, 0)?.is_none() {
                        b.push(t.clone());
                    } else {
                        rest.push(t.clone());
                    }
                }
                if b.is_empty() {
                    return Ok(None);
                }
                self.osc.set(false);
                let l = q!(self.lim_inf(&try_mul_all(&rest, lim)?, x, 0)?);
                Ok(Some(if l.is_zero() { int(0) } else { Expr::nan() }))
            }
            Node::Add(v) => {
                let bounded = |t: &Expr| match t.node() {
                    Node::Mul(f) => f.iter().all(|u| free_of(u, x) || is_bounded_trig(u, x)),
                    _ => is_bounded_trig(t, x),
                };
                let (b, rest): (Vec<Expr>, Vec<Expr>) = v.iter().cloned().partition(bounded);
                if b.is_empty() {
                    return Ok(None);
                }
                self.osc.set(false);
                // the oscillating terms may cancel: sin(x + pi) + sin(x) = 0 (SymPy limit 0)
                if b.len() > 1 {
                    let bs = try_add_all(&b, lim)?;
                    let opts = ExpandOpts {
                        arithmetic_only: false,
                        ignore_analytic: false,
                    };
                    let ex = expand_expr(&bs, opts, self.ctx)?;
                    if free_of(&ex, x) {
                        let r = try_add(&try_add_all(&rest, lim)?, &ex, lim)?;
                        return self.lim_inf(&r, x, 0);
                    }
                }
                let l = q!(self.lim_inf(&try_add_all(&rest, lim)?, x, 0)?);
                Ok(Some(if l.inf_sign().is_some() {
                    l
                } else {
                    Expr::nan()
                }))
            }
            _ => Ok(None),
        }
    }
}

/// Constant term and positive-order rest of a series without negative orders.
fn split0(s: &Ser) -> (Expr, Ser) {
    let mut s0 = int(0);
    let mut t = Vec::new();
    for (k, c) in &s.t {
        if k == &RBig::ZERO {
            s0 = c.clone();
        } else {
            t.push((k.clone(), c.clone()));
        }
    }
    (s0, Ser { t, p: s.p.clone() })
}

/// Rewrite for Gruntz: x -> `sub`, x-dependent powers b^p -> exp(p*log(b)), exp(a)^p -> exp(a*p),
/// log(exp(a)) -> a, tan/cot/sec/csc -> sin/cos, hyperbolic functions -> exp.
fn prep(e: &Expr, x: &str, sub: Option<&Expr>, ctx: &Context, depth: usize) -> R {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    if free_of(e, x) {
        return Ok(e.clone());
    }
    let r = |t: &Expr| prep(t, x, sub, ctx, depth + 1);
    Ok(match e.node() {
        Node::Sym(_) => sub.cloned().unwrap_or_else(|| e.clone()),
        Node::Add(v) => try_add_all(&v.iter().map(r).collect::<Result<Vec<_>, _>>()?, lim)?,
        Node::Mul(v) => try_mul_all(&v.iter().map(r).collect::<Result<Vec<_>, _>>()?, lim)?,
        Node::Pow(b, p) => {
            let (b, p) = (r(b)?, r(p)?);
            if free_of(&p, x) && real_rat(&p).is_some() {
                if let Node::Fn(Func::Exp, a) = b.node() {
                    exp_of(&try_mul(&a[0], &p, lim)?, ctx)?
                } else {
                    try_pow(&b, &p, lim)?
                }
            } else {
                exp_of(&try_mul(&p, &log_of(&b, ctx)?, lim)?, ctx)?
            }
        }
        Node::Fn(f, v) => {
            let a: Vec<Expr> = v.iter().map(r).collect::<Result<_, _>>()?;
            let one = || int(1);
            let sin = |u: &Expr| apply_fn(&Func::Sin, std::slice::from_ref(u), lim);
            let cos = |u: &Expr| apply_fn(&Func::Cos, std::slice::from_ref(u), lim);
            let ex = |u: &Expr, k: i64| exp_of(&try_mul(u, &int(k), lim)?, ctx);
            match (f, a.as_slice()) {
                // log(exp(z)) = z only on the principal branch (real z)
                (Func::Log, [u]) => match u.node() {
                    Node::Fn(Func::Exp, z) if has_imag(&z[0]) => apply_fn(f, &a, lim)?,
                    _ => log_of(u, ctx)?,
                },
                (Func::Exp, [u]) => exp_fold_log(u, ctx)?,
                // complex arguments: cos(u) = (e^(iu) + e^(-iu))/2, sin(u) = (e^(iu) - e^(-iu))/(2i)
                (Func::Sin | Func::Cos, [u]) if has_imag(u) => {
                    let iu = try_mul(u, &Expr::i(), lim)?;
                    let (p, m) = (ex(&iu, 1)?, ex(&iu, -1)?);
                    if matches!(f, Func::Cos) {
                        try_div(&try_add(&p, &m, lim)?, &int(2), lim)?
                    } else {
                        let d = crate::expr::try_sub(&p, &m, lim)?;
                        try_div(&d, &try_mul(&int(2), &Expr::i(), lim)?, lim)?
                    }
                }
                (Func::Tan, [u]) => try_div(&sin(u)?, &cos(u)?, lim)?,
                (Func::Cot, [u]) => try_div(&cos(u)?, &sin(u)?, lim)?,
                (Func::Sec, [u]) => try_div(&one(), &cos(u)?, lim)?,
                (Func::Csc, [u]) => try_div(&one(), &sin(u)?, lim)?,
                (Func::Sinh, [u]) => try_div(
                    &crate::expr::try_sub(&ex(u, 1)?, &ex(u, -1)?, lim)?,
                    &int(2),
                    lim,
                )?,
                (Func::Cosh, [u]) => {
                    try_div(&try_add(&ex(u, 1)?, &ex(u, -1)?, lim)?, &int(2), lim)?
                }
                (Func::Tanh, [u]) => crate::expr::try_sub(
                    &one(),
                    &try_div(&int(2), &try_add(&ex(u, 2)?, &one(), lim)?, lim)?,
                    lim,
                )?,
                (Func::Coth, [u]) => try_add(
                    &one(),
                    &try_div(
                        &int(2),
                        &crate::expr::try_sub(&ex(u, 2)?, &one(), lim)?,
                        lim,
                    )?,
                    lim,
                )?,
                (Func::Sech, [u]) => {
                    try_div(&int(2), &try_add(&ex(u, 1)?, &ex(u, -1)?, lim)?, lim)?
                }
                (Func::Csch, [u]) => try_div(
                    &int(2),
                    &crate::expr::try_sub(&ex(u, 1)?, &ex(u, -1)?, lim)?,
                    lim,
                )?,
                _ => apply_fn(f, &a, lim)?,
            }
        }
        _ => e.clone(),
    })
}

/// exp(c*log(u)) -> u^c and exp(a + c*log(u)) -> exp(a)*u^c for real rational c, so the MRV
/// comparison sees x^c and not an exp of a log (exp(2*log(x))/x^2 -> 1).
fn exp_fold_log(u: &Expr, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let as_pow = |t: &Expr| -> R2 {
        let (c, l) = match t.node() {
            Node::Fn(Func::Log, v) => (RBig::ONE, &v[0]),
            Node::Mul(v) => {
                let mut c = RBig::ONE;
                let mut l = None;
                for f in v {
                    match (real_rat(f), f.node()) {
                        (Some(k), _) => c *= k,
                        (None, Node::Fn(Func::Log, w)) if l.is_none() => l = Some(&w[0]),
                        _ => return Ok(None),
                    }
                }
                match l {
                    Some(l) => (c, l),
                    None => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(try_pow(l, &rat_expr(&c), lim)?))
    };
    let terms: Vec<Expr> = match u.node() {
        Node::Add(v) => v.clone(),
        _ => vec![u.clone()],
    };
    let mut pows = Vec::new();
    let mut rest = Vec::new();
    for t in &terms {
        match as_pow(t)? {
            Some(p) => pows.push(p),
            None => rest.push(t.clone()),
        }
    }
    if pows.is_empty() {
        return exp_of(u, ctx);
    }
    pows.push(exp_of(&try_add_all(&rest, lim)?, ctx)?);
    try_mul_all(&pows, lim)
}

type R2 = Result<Option<Expr>, SymError>;

/// Does `e` divide by a real sin/cos of x (zeros at arbitrarily large x: unbounded near them)?
fn vanishing_trig_denominator(e: &Expr, x: &str) -> bool {
    let mut stack = vec![e];
    let mut seen = 0usize;
    while let Some(t) = stack.pop() {
        seen += 1;
        if seen > 10_000 {
            return false;
        }
        if let Node::Pow(b, p) = t.node()
            && p.as_number().is_some_and(|n| n.is_negative())
        {
            let trig_factor = |u: &Expr| is_bounded_trig(u, x);
            let hit = match b.node() {
                Node::Mul(f) => f.iter().any(trig_factor),
                _ => trig_factor(b),
            };
            if hit {
                return true;
            }
        }
        stack.extend(t.node().children());
    }
    false
}

pub(crate) fn has_jump(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if let Node::Fn(f, _) = t.node()
            && matches!(
                f,
                Func::Floor
                    | Func::Ceil
                    | Func::Round
                    | Func::Fix
                    | Func::Sign
                    | Func::Heaviside
                    | Func::Mod
                    | Func::Rem
                    | Func::Dirac
                    | Func::Acot
                    | Func::Acoth
                    | Func::Piecewise
                    | Func::RectangularPulse
                    | Func::TriangularPulse
                    | Func::KroneckerDelta
            )
        {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

pub(crate) fn finite_value(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if t.is_nan() || t.inf_sign().is_some() {
            return false;
        }
        stack.extend(t.node().children());
    }
    true
}

/// A function value that is not a finite number: an Inf/NaN, a numeric value that evaluates to
/// Inf/NaN (gamma(0), left unevaluated by apply_fn), or a numeric value that does not evaluate.
/// Values with symbolic parameters are trusted.
fn pole_value(e: &Expr, ctx: &Context) -> bool {
    if !finite_value(e) {
        return true;
    }
    match convert::to_complex(e, &ctx.limits) {
        Ok((re, im)) => !(re.is_finite() && im.is_finite()),
        Err(_) => !has_sym(e),
    }
}

fn has_sym(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if matches!(t.node(), Node::Sym(_)) {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

fn is_entire(f: &Func) -> bool {
    matches!(
        f,
        Func::Sin
            | Func::Cos
            | Func::Exp
            | Func::Abs
            | Func::Sinh
            | Func::Cosh
            | Func::Atan
            | Func::Erf
            | Func::Erfc
            | Func::Erfi
            | Func::Dawson
    )
}

/// Direct substitution x = a when every intermediate value is finite (no 1^Inf, 0*Inf, 0^0 traps).
pub(crate) fn subs_finite(e: &Expr, x: &str, a: &Expr, ctx: &Context, depth: usize) -> G<Expr> {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Ok(None);
    }
    if free_of(e, x) {
        return Ok(Some(e.clone()));
    }
    let mut kids = Vec::new();
    for c in e.node().children() {
        kids.push(q!(subs_finite(c, x, a, ctx, depth + 1)?));
    }
    let r = match e.node() {
        Node::Sym(_) => a.clone(),
        Node::Add(_) => try_add_all(&kids, lim)?,
        Node::Mul(_) => try_mul_all(&kids, lim)?,
        Node::Pow(..) => {
            let positive = real_rat(&kids[1]).is_some_and(|p| p > RBig::ZERO);
            if kids[0].is_zero() && !positive {
                return Ok(None);
            }
            try_pow(&kids[0], &kids[1], lim)?
        }
        Node::Fn(f, _) => {
            let r = apply_fn(f, &kids, lim)?;
            // entire functions are finite at finite arguments; any other function must evaluate
            // to a finite number (gamma(0) stays gamma(0) unevaluated but is a pole)
            if !is_entire(f) && pole_value(&r, ctx) {
                return Ok(None);
            }
            r
        }
        _ => return Ok(None),
    };
    Ok(if finite_value(&r) { Some(r) } else { None })
}

/// Whether `e` contains an x-dependent piecewise, step, pulse, delta, or kroneckerDelta node.
fn has_pw_or_step(e: &Expr, x: &str) -> bool {
    let mut stack = vec![e];
    while let Some(t) = stack.pop() {
        if free_of(t, x) {
            continue;
        }
        if let Node::Fn(
            Func::Piecewise
            | Func::Heaviside
            | Func::Dirac
            | Func::RectangularPulse
            | Func::TriangularPulse
            | Func::KroneckerDelta,
            _,
        ) = t.node()
        {
            return true;
        }
        stack.extend(t.node().children());
    }
    false
}

/// Eventual sign (+1, -1, 0) of `expr(x)` as `x -> a` from side `dir` (+1 right, -1 left).
fn sign_at_limit(expr: &Expr, x: &str, a: &Expr, dir: i8, ctx: &Context) -> G<i8> {
    if free_of(expr, x) {
        if expr.is_zero() {
            return Ok(Some(0));
        }
        return Ok(const_sign(expr, ctx));
    }
    let t = Expr::sym(T);
    let lim = &ctx.limits;
    let sub = match a.inf_sign() {
        Some(1) => t.clone(),
        Some(_) => try_mul(&t, &int(-1), lim)?,
        None => {
            if a.is_nan() {
                return Ok(None);
            }
            try_add(a, &try_div(&int(dir as i64), &t, lim)?, lim)?
        }
    };
    let e = match prep(expr, x, Some(&sub), ctx, 0) {
        Ok(e) => e,
        Err(SymError::TooDeep { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let gz = Gz {
        ctx,
        steps: Cell::new(0),
        osc: Cell::new(false),
    };
    match gz.sign_inf(&e, T, 0) {
        Ok(Some(s)) => Ok(Some(s)),
        Ok(None) => Ok(None),
        Err(SymError::TooDeep { .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Three-valued truth of a piecewise condition `cond` as `x -> a` from side `dir`.
fn decide_limit_cond(cond: &Expr, x: &str, a: &Expr, dir: i8, ctx: &Context) -> G<bool> {
    use crate::expr::{LogicOp, RelOp};
    if free_of(cond, x) {
        return crate::logic::decide(cond, ctx);
    }
    match cond.node() {
        Node::Bool(b) => Ok(Some(*b)),
        Node::Rel(op, lhs, rhs) => {
            let diff = crate::expr::try_sub(lhs, rhs, &ctx.limits)?;
            let Some(s) = sign_at_limit(&diff, x, a, dir, ctx)? else {
                return Ok(None);
            };
            let holds = match s {
                1 => matches!(op, RelOp::Gt | RelOp::Ge | RelOp::Ne),
                -1 => matches!(op, RelOp::Lt | RelOp::Le | RelOp::Ne),
                0 => matches!(op, RelOp::Eq | RelOp::Le | RelOp::Ge),
                _ => return Ok(None),
            };
            Ok(Some(holds))
        }
        Node::Logic(op, args) => {
            let mut vals = Vec::with_capacity(args.len());
            for arg in args {
                vals.push(decide_limit_cond(arg, x, a, dir, ctx)?);
            }
            Ok(match op {
                LogicOp::Not => vals.first().copied().flatten().map(|b| !b),
                LogicOp::And => {
                    if vals.contains(&Some(false)) {
                        Some(false)
                    } else if vals.iter().all(|v| *v == Some(true)) {
                        Some(true)
                    } else {
                        None
                    }
                }
                LogicOp::Or => {
                    if vals.contains(&Some(true)) {
                        Some(true)
                    } else if vals.iter().all(|v| *v == Some(false)) {
                        Some(false)
                    } else {
                        None
                    }
                }
                LogicOp::Xor => {
                    let mut acc = Some(false);
                    for v in vals {
                        acc = match (acc, v) {
                            (Some(p), Some(q)) => Some(p ^ q),
                            _ => None,
                        };
                    }
                    acc
                }
            })
        }
        _ => crate::logic::decide(cond, ctx),
    }
}

/// Specialize piecewise/step/pulse/delta subexpressions for the one-sided approach `x -> a` from
/// side `dir`.
fn specialize_for_limit(
    e: &Expr,
    x: &str,
    a: &Expr,
    dir: i8,
    ctx: &Context,
    depth: usize,
) -> G<Expr> {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Ok(None);
    }
    ctx.check_cancel()?;
    if free_of(e, x) {
        return Ok(Some(e.clone()));
    }
    match e.node() {
        Node::Add(v) => {
            let mut out = Vec::with_capacity(v.len());
            for t in v {
                out.push(q!(specialize_for_limit(t, x, a, dir, ctx, depth + 1)?));
            }
            Ok(Some(try_add_all(&out, lim)?))
        }
        Node::Mul(v) => {
            let mut out = Vec::with_capacity(v.len());
            for t in v {
                out.push(q!(specialize_for_limit(t, x, a, dir, ctx, depth + 1)?));
            }
            Ok(Some(try_mul_all(&out, lim)?))
        }
        Node::Pow(b, p) => {
            let bs = q!(specialize_for_limit(b, x, a, dir, ctx, depth + 1)?);
            let ps = q!(specialize_for_limit(p, x, a, dir, ctx, depth + 1)?);
            Ok(Some(try_pow(&bs, &ps, lim)?))
        }
        Node::Fn(Func::Heaviside, v) if v.len() == 1 => {
            let u = q!(specialize_for_limit(&v[0], x, a, dir, ctx, depth + 1)?);
            let s = q!(sign_at_limit(&u, x, a, dir, ctx)?);
            Ok(Some(match s {
                1 => int(1),
                -1 => int(0),
                _ => ctx.prefs.heaviside_at_origin.clone(),
            }))
        }
        Node::Fn(Func::Dirac, v) if v.len() == 1 || v.len() == 2 => {
            let u = q!(specialize_for_limit(
                v.last().unwrap(),
                x,
                a,
                dir,
                ctx,
                depth + 1
            )?);
            let s = q!(sign_at_limit(&u, x, a, dir, ctx)?);
            if s != 0 { Ok(Some(int(0))) } else { Ok(None) }
        }
        Node::Fn(Func::KroneckerDelta, v) if v.len() == 2 => {
            let m = q!(specialize_for_limit(&v[0], x, a, dir, ctx, depth + 1)?);
            let n = q!(specialize_for_limit(&v[1], x, a, dir, ctx, depth + 1)?);
            let diff = crate::expr::try_sub(&m, &n, lim)?;
            let s = q!(sign_at_limit(&diff, x, a, dir, ctx)?);
            Ok(Some(if s == 0 { int(1) } else { int(0) }))
        }
        Node::Fn(Func::RectangularPulse, v) if v.len() == 3 => {
            let pa = q!(specialize_for_limit(&v[0], x, a, dir, ctx, depth + 1)?);
            let pb = q!(specialize_for_limit(&v[1], x, a, dir, ctx, depth + 1)?);
            let u = q!(specialize_for_limit(&v[2], x, a, dir, ctx, depth + 1)?);
            let ab = sign_at_limit(&crate::expr::try_sub(&pa, &pb, lim)?, x, a, dir, ctx)?;
            if matches!(ab, Some(1 | 0)) {
                return Ok(Some(int(0)));
            }
            let s1 = q!(sign_at_limit(
                &crate::expr::try_sub(&u, &pa, lim)?,
                x,
                a,
                dir,
                ctx
            )?);
            let s2 = q!(sign_at_limit(
                &crate::expr::try_sub(&u, &pb, lim)?,
                x,
                a,
                dir,
                ctx
            )?);
            if s1 == -1 || s2 == 1 {
                Ok(Some(int(0)))
            } else if s1 == 1 && s2 == -1 {
                Ok(Some(int(1)))
            } else if ab == Some(-1) {
                Ok(Some(Expr::rational(1, 2)))
            } else {
                Ok(None)
            }
        }
        Node::Fn(Func::TriangularPulse, v) if v.len() == 4 => {
            let Some(pw) = crate::piecewise::rewrite_to_piecewise(e, ctx)? else {
                return Ok(None);
            };
            specialize_for_limit(&pw, x, a, dir, ctx, depth + 1)
        }
        Node::Fn(Func::Piecewise, args) => {
            let (branches, otherwise) = crate::piecewise::split_piecewise(args);
            for (c, v) in &branches {
                match decide_limit_cond(c, x, a, dir, ctx)? {
                    Some(false) => continue,
                    Some(true) => return specialize_for_limit(v, x, a, dir, ctx, depth + 1),
                    None => return Ok(None),
                }
            }
            match otherwise {
                Some(ow) => specialize_for_limit(&ow, x, a, dir, ctx, depth + 1),
                None => Ok(Some(Expr::nan())),
            }
        }
        Node::Fn(f, v) => {
            let mut out = Vec::with_capacity(v.len());
            for arg in v {
                out.push(q!(specialize_for_limit(arg, x, a, dir, ctx, depth + 1)?));
            }
            Ok(Some(apply_fn(f, &out, lim)?))
        }
        _ => Ok(Some(e.clone())),
    }
}

/// One-sided limit of f as x -> a (`dir` = 1 from the right, -1 from the left; ignored for +-Inf).
/// `Ok(None)` when the Gruntz search is undetermined (budget, depth or unsupported form).
pub fn limit_one_sided(f: &Expr, x: &str, a: &Expr, dir: i8, ctx: &Context) -> G<Expr> {
    let spec_holder;
    let f = if has_pw_or_step(f, x) {
        // Parametric piecewise (all conditions free of x): take limit branch-by-branch.
        if let Node::Fn(Func::Piecewise, args) = f.node() {
            let (branches, otherwise) = crate::piecewise::split_piecewise(args);
            if branches.iter().all(|(c, _)| free_of(c, x)) {
                let mut out_args = Vec::with_capacity(args.len());
                for (c, v) in branches {
                    let lv = q!(limit_one_sided(&v, x, a, dir, ctx)?);
                    out_args.push(c);
                    out_args.push(lv);
                }
                if let Some(ow) = otherwise {
                    out_args.push(q!(limit_one_sided(&ow, x, a, dir, ctx)?));
                }
                return Ok(Some(crate::piecewise::eval_piecewise(&out_args, ctx)?));
            }
        }
        spec_holder = q!(specialize_for_limit(f, x, a, dir, ctx, 0)?);
        if free_of(&spec_holder, x) {
            return Ok(Some(spec_holder));
        }
        if a.inf_sign().is_none()
            && !has_jump(&spec_holder)
            && let Some(direct) = subs_finite(&spec_holder, x, a, ctx, 0)?
        {
            return Ok(Some(direct));
        }
        &spec_holder
    } else {
        f
    };
    let t = Expr::sym(T);
    let lim = &ctx.limits;
    let sub = match a.inf_sign() {
        Some(1) => t.clone(),
        Some(_) => try_mul(&t, &int(-1), lim)?,
        None => {
            if a.is_nan() {
                return Ok(Some(Expr::nan()));
            }
            try_add(a, &try_div(&int(dir as i64), &t, lim)?, lim)?
        }
    };
    let e = match prep(f, x, Some(&sub), ctx, 0) {
        Ok(e) => e,
        Err(SymError::TooDeep { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let gz = Gz {
        ctx,
        steps: Cell::new(0),
        osc: Cell::new(false),
    };
    match gz.top(&e, T) {
        Ok(v) => Ok(v),
        Err(SymError::TooDeep { .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Two-sided (dir = 0) or one-sided limit; NaN when the one-sided limits differ (doc page).
pub fn limit_expr(f: &Expr, x: &str, a: &Expr, dir: i8, ctx: &Context) -> G<Expr> {
    if free_of(f, x) {
        return Ok(Some(f.clone()));
    }
    let side_form;
    let f = if dir != 0 && a.inf_sign().is_none() {
        side_form = cut_side(f, x, a, dir, ctx)?;
        &side_form
    } else {
        f
    };
    if a.inf_sign().is_none()
        && !has_jump(f)
        && let Some(direct) = subs_finite(f, x, a, ctx, 0)?
    {
        return Ok(Some(direct));
    }
    let r = limit_sides(f, x, a, dir, ctx)?;
    if r.is_some() || f.size() > 200 {
        return Ok(r);
    }
    // undetermined: retry once on the simplified form (sin(x)^2 + cos(x)^2)
    let s = crate::simplify::simplify_expr(f, &crate::simplify::SimplifyOpts::default(), ctx)?;
    if s == *f {
        return Ok(None);
    }
    if free_of(&s, x) {
        return Ok(Some(s));
    }
    limit_sides(&s, x, a, dir, ctx)
}

/// One-sided approach to a point where a log or fractional power sits on its cut (u(a) < 0): from
/// below the cut (Im u < 0 on the approach side) log(u) = log(-u) - pi*1i and
/// u^p = (-u)^p*exp(-pi*p*1i), so substitution is right again. limit(sqrt(-1 - 1i*x), x, 0,
/// 'right') = -1i (SymPy), not the principal value +1i.
fn cut_side(f: &Expr, x: &str, a: &Expr, dir: i8, ctx: &Context) -> R {
    let lim = &ctx.limits;
    let xe = Expr::sym(x);
    let Some(af) = convert::to_complex(a, lim)
        .ok()
        .filter(|v| v.1 == 0.0 && v.0.is_finite())
    else {
        return Ok(f.clone());
    };
    let h = 1e-9 * (1.0 + af.0.abs());
    let Some(probe) = convert::exact_rational(af.0 + f64::from(dir) * h) else {
        return Ok(f.clone());
    };
    let probe = Expr::num(Number::real(probe));
    let mut swaps: Vec<(Expr, Expr)> = Vec::new();
    let mut stack = vec![f.clone()];
    let mut seen = 0usize;
    while let Some(t) = stack.pop() {
        seen += 1;
        if seen > 10_000 || swaps.len() > 16 {
            break;
        }
        stack.extend(t.node().children().cloned());
        let (u, p) = match t.node() {
            Node::Fn(Func::Log, v) if v.len() == 1 => (v[0].clone(), None),
            Node::Pow(b, p) if p.as_number().is_some_and(|n| !n.is_integer()) => {
                (b.clone(), Some(p.clone()))
            }
            _ => continue,
        };
        if free_of(&u, x) {
            continue;
        }
        // on the cut at the point: exact negative real value
        let Ok(u0) = replace(&u, &xe, a, ctx) else {
            continue;
        };
        if !u0
            .as_number()
            .is_some_and(|n| n.is_real() && n.is_negative())
        {
            continue;
        }
        let Some((_, im)) = replace(&u, &xe, &probe, ctx)
            .ok()
            .and_then(|v| convert::to_complex(&v, lim).ok())
        else {
            continue;
        };
        if im >= 0.0 {
            continue;
        }
        let neg = try_mul(&u, &int(-1), lim)?;
        let pi_i = try_mul(&Expr::pi(), &Expr::num(Number::i()), lim)?;
        let new = match p {
            None => try_add(
                &crate::elem::log_ctx(&neg, ctx)?,
                &try_mul(&pi_i, &int(-1), lim)?,
                lim,
            )?,
            Some(p) => {
                let rot =
                    crate::elem::exp(&try_mul(&try_mul(&pi_i, &p, lim)?, &int(-1), lim)?, lim)?;
                try_mul(&try_pow(&neg, &p, lim)?, &rot, lim)?
            }
        };
        swaps.push((t.clone(), new));
    }
    let mut out = f.clone();
    for (old, new) in swaps {
        out = replace(&out, &old, &new, ctx)?;
    }
    Ok(out)
}

fn limit_sides(f: &Expr, x: &str, a: &Expr, dir: i8, ctx: &Context) -> G<Expr> {
    if dir != 0 || a.inf_sign().is_some() {
        return limit_one_sided(f, x, a, if dir == 0 { 1 } else { dir }, ctx);
    }
    let r = q!(limit_one_sided(f, x, a, 1, ctx)?);
    let l = q!(limit_one_sided(f, x, a, -1, ctx)?);
    if r == l {
        return Ok(Some(r));
    }
    let diff = crate::expr::try_sub(&r, &l, &ctx.limits)?;
    if finite_value(&r)
        && finite_value(&l)
        && expand_expr(&diff, ExpandOpts::default(), ctx)?.is_zero()
    {
        return Ok(Some(r));
    }
    Ok(Some(Expr::nan()))
}

/// Endpoint value for definite integrals: one-sided Gruntz limit (lower bound from the right,
/// upper from the left), falling back to `integrate::simple_limit` when Gruntz is undetermined.
pub fn endpoint_limit(f: &Expr, x: &str, pt: &Expr, dir: i8, ctx: &Context) -> R {
    match limit_expr(f, x, pt, dir, ctx)? {
        Some(v) => Ok(v),
        None => simple_limit(f, x, pt, ctx, 0),
    }
}

// ---------------------------------------------------------------- builtin

fn default_var(s: &SymArray) -> Arc<str> {
    match subs::symvar_n(s, 1).first().map(|e| e.node()) {
        Some(Node::Sym(n)) => n.clone(),
        _ => Arc::from("x"),
    }
}

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn scalar_of(a: &Arg, ctx: &Context) -> R {
    let s = to_sym(a, ctx)?;
    if !s.is_scalar() {
        return Err(invalid("Limit point must be a scalar."));
    }
    Ok(s.data[0].clone())
}

/// `limit(f)`, `limit(f, a)`, `limit(f, x, a)`, `limit(f, x, a, 'left'|'right')`; elementwise on
/// arrays and symbolic functions (body). Undetermined limits stay as `limit(f, x, a)`.
pub fn limit_fn(args: &[Arg], ctx: &mut Context) -> Result<Vec<Out>, SymError> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    let mut pos: Vec<&Arg> = Vec::new();
    let mut dir = 0i8;
    for a in args {
        match a {
            Arg::Text(t) if !pos.is_empty() => {
                dir = match t.to_ascii_lowercase().as_str() {
                    "left" => -1,
                    "right" => 1,
                    _ => {
                        return Err(invalid(&format!(
                            "Invalid argument '{t}'. Use 'left' or 'right'."
                        )));
                    }
                }
            }
            _ => pos.push(a),
        }
    }
    let f = to_sym(pos[0], ctx)?;
    let body = match crate::symfun::SymFun::of(&f) {
        Some(sf) => sf.body,
        None => f.clone(),
    };
    let (x, a): (Arc<str>, Expr) = match pos.len() {
        1 => (default_var(&body), int(0)),
        2 => (default_var(&body), scalar_of(pos[1], ctx)?),
        3 => {
            let v = scalar_of(pos[1], ctx)?;
            let Node::Sym(n) = v.node() else {
                return Err(invalid("Limit variable must be a symbolic variable."));
            };
            (n.clone(), scalar_of(pos[2], ctx)?)
        }
        _ => return Err(invalid("Too many input arguments.")),
    };
    let c: &Context = ctx;
    let out = body.map(|e| {
        c.check_cancel()?;
        Ok(match limit_expr(e, &x, &a, dir, c)? {
            Some(v) => v,
            None => {
                let mut v = vec![e.clone(), Expr::sym(&x), a.clone()];
                match dir {
                    1 => v.push(Expr::sym("Right")),
                    -1 => v.push(Expr::sym("Left")),
                    _ => {}
                }
                Expr::call("limit", v)
            }
        })
    })?;
    Ok(vec![Arg::Sym(out)])
}
