//! r1 stage 3: `quorem`, `partfrac`, `poles` (root objects live in rootof.rs).
//!
//! Polynomials in one variable `x` with coefficients in Q(params) are coefficient vectors of
//! `Expr` (low -> high), each coefficient kept in rational normal form (poly.rs
//! `simplify_fraction`). Numeric modes ('real', 'complex') use rational numbers rounded to a
//! binary grid of the working precision and print through `vpa`.

use std::collections::BTreeMap;

use dashu_ratio::RBig;

use crate::array::SymArray;
use crate::eval::Context;
use crate::expr::{Expr, Node, try_add, try_add_all, try_div, try_mul, try_pow, try_sub};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;
use crate::poly::{Gens, Poly, from_poly, to_poly};
use crate::rootof::{self, round_bits};
use crate::{SymError, convert};

type R<T> = Result<T, SymError>;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

/// Largest degree handled by quorem/partfrac/poles.
pub(crate) const MAX_DEG: usize = 2000;

/// Non-expanding upper bound on the polynomial degree of `e` in `x` (`None` if not a polynomial).
pub(crate) fn poly_degree_bound(e: &Expr, x: &str) -> Option<usize> {
    enum Step<'a> {
        Visit(&'a Expr),
        Add(usize),
        Mul(usize),
        Pow(usize),
    }
    let mut stack = vec![Step::Visit(e)];
    let mut vals: Vec<usize> = Vec::new();
    while let Some(step) = stack.pop() {
        match step {
            Step::Visit(cur) => match cur.node() {
                Node::Sym(n) if &**n == x => vals.push(1),
                Node::Num(_) | Node::Const(_) | Node::Sym(_) => vals.push(0),
                Node::Add(ts) => {
                    stack.push(Step::Add(ts.len()));
                    for t in ts {
                        stack.push(Step::Visit(t));
                    }
                }
                Node::Mul(fs) => {
                    stack.push(Step::Mul(fs.len()));
                    for f in fs {
                        stack.push(Step::Visit(f));
                    }
                }
                Node::Pow(b, exp) => {
                    if !has_sym(b, x) && !has_sym(exp, x) {
                        vals.push(0);
                    } else if let Some(n) = exp.as_number().and_then(Number::to_ibig)
                        && n >= dashu_int::IBig::ZERO
                    {
                        let k = usize::try_from(&n).unwrap_or(usize::MAX);
                        stack.push(Step::Pow(k));
                        stack.push(Step::Visit(b));
                    } else {
                        return None;
                    }
                }
                Node::Fn(_, args) => {
                    if args.iter().any(|a| has_sym(a, x)) {
                        return None;
                    }
                    vals.push(0);
                }
                _ => return None,
            },
            Step::Add(n) => {
                let start = vals.len() - n;
                let m = vals[start..].iter().copied().max().unwrap_or(0);
                vals.truncate(start);
                vals.push(m);
            }
            Step::Mul(n) => {
                let start = vals.len() - n;
                let s = vals[start..]
                    .iter()
                    .copied()
                    .fold(0usize, usize::saturating_add);
                vals.truncate(start);
                vals.push(s);
            }
            Step::Pow(k) => {
                let b = vals.pop()?;
                vals.push(if b == 0 { 0 } else { b.saturating_mul(k) });
            }
        }
    }
    vals.pop()
}

/// Name of a plain symbol.
pub fn symbol_name(e: &Expr) -> Option<String> {
    match e.node() {
        Node::Sym(n) if !n.starts_with('\'') => Some(n.to_string()),
        _ => None,
    }
}

/// Does `e` contain the symbol `x`?
pub fn has_sym(e: &Expr, x: &str) -> bool {
    let mut stack = vec![e.clone()];
    while let Some(t) = stack.pop() {
        match t.node() {
            Node::Sym(n) if &**n == x => return true,
            n => stack.extend(n.children().cloned()),
        }
    }
    false
}

/// Coefficients (low -> high) of `e` as a polynomial in `x`; `None` if it is not one.
pub fn coeffs_in(e: &Expr, x: &str, ctx: &Context) -> R<Option<Vec<Expr>>> {
    if poly_degree_bound(e, x).is_some_and(|d| d > MAX_DEG) {
        return Err(invalid("Polynomial degree is too large."));
    }
    let xe = Expr::sym(x);
    let mut gens = Gens::with(std::slice::from_ref(&xe));
    let p = to_poly(e, &mut gens, ctx)?;
    if gens.list.iter().skip(1).any(|g| has_sym(g, x)) {
        return Ok(None);
    }
    let mut buckets: BTreeMap<usize, Poly> = BTreeMap::new();
    for (m, c) in &p.terms {
        let k = m.first().copied().unwrap_or(0) as usize;
        if k > MAX_DEG {
            return Err(invalid("Polynomial degree is too large."));
        }
        let mut m2 = m.clone();
        if let Some(f) = m2.first_mut() {
            *f = 0;
        }
        while m2.last() == Some(&0) {
            m2.pop();
        }
        buckets.entry(k).or_default().terms.insert(m2, c.clone());
    }
    let deg = buckets.keys().next_back().copied().unwrap_or(0);
    let mut out = vec![Expr::int(0); deg + 1];
    for (k, b) in &buckets {
        out[*k] = from_poly(b, &gens, ctx)?;
    }
    Ok(Some(out))
}

// ---------------------------------------------------------------- K[x] arithmetic

/// Coefficient field: Q(params) exactly, or numbers rounded to 2^-bits.
pub struct Field<'a> {
    pub ctx: &'a Context,
    pub bits: Option<usize>,
}

type Kx = Vec<Expr>;

impl Field<'_> {
    fn norm(&self, e: &Expr) -> R<Expr> {
        if let Some(n) = e.as_number() {
            return Ok(match self.bits {
                Some(b) => {
                    let r = rootof::round_num(n, b);
                    let small = |x: &RBig| round_bits(x, b.saturating_sub(24)) == RBig::ZERO;
                    if small(&r.re) && small(&r.im) {
                        Expr::int(0)
                    } else {
                        Expr::num(r)
                    }
                }
                None => e.clone(),
            });
        }
        crate::poly::simplify_fraction(e, true, self.ctx)
    }
    fn trim(&self, mut a: Kx) -> Kx {
        while a.last().is_some_and(|c| c.is_zero()) {
            a.pop();
        }
        a
    }
    fn add(&self, a: &[Expr], b: &[Expr]) -> R<Kx> {
        let lim = &self.ctx.limits;
        let n = a.len().max(b.len());
        let mut out = Vec::with_capacity(n);
        for k in 0..n {
            let s = match (a.get(k), b.get(k)) {
                (Some(x), Some(y)) => self.norm(&try_add(x, y, lim)?)?,
                (Some(x), None) | (None, Some(x)) => x.clone(),
                (None, None) => Expr::int(0),
            };
            out.push(s);
        }
        Ok(self.trim(out))
    }
    fn scale(&self, a: &[Expr], c: &Expr) -> R<Kx> {
        let lim = &self.ctx.limits;
        let v = a
            .iter()
            .map(|x| self.norm(&try_mul(x, c, lim)?))
            .collect::<R<Vec<_>>>()?;
        Ok(self.trim(v))
    }
    fn sub(&self, a: &[Expr], b: &[Expr]) -> R<Kx> {
        self.add(a, &self.scale(b, &Expr::int(-1))?)
    }
    fn mul(&self, a: &[Expr], b: &[Expr]) -> R<Kx> {
        let lim = &self.ctx.limits;
        if a.is_empty() || b.is_empty() {
            return Ok(Vec::new());
        }
        let mut acc: Vec<Vec<Expr>> = vec![Vec::new(); a.len() + b.len() - 1];
        for (i, x) in a.iter().enumerate() {
            self.ctx.check_cancel()?;
            for (j, y) in b.iter().enumerate() {
                acc[i + j].push(try_mul(x, y, lim)?);
            }
        }
        let v = acc
            .iter()
            .map(|t| self.norm(&try_add_all(t, lim)?))
            .collect::<R<Vec<_>>>()?;
        Ok(self.trim(v))
    }
    fn pow(&self, a: &[Expr], n: usize) -> R<Kx> {
        let mut out = vec![Expr::int(1)];
        for _ in 0..n {
            out = self.mul(&out, a)?;
        }
        Ok(out)
    }
    fn divrem(&self, a: &[Expr], b: &[Expr]) -> R<(Kx, Kx)> {
        let lim = &self.ctx.limits;
        let b = self.trim(b.to_vec());
        let Some(lb) = b.last() else {
            return Err(invalid("Division by zero."));
        };
        let mut r = self.trim(a.to_vec());
        if r.len() < b.len() {
            return Ok((Vec::new(), r));
        }
        let mut q = vec![Expr::int(0); r.len() - b.len() + 1];
        while r.len() >= b.len() {
            self.ctx.check_cancel()?;
            let k = r.len() - b.len();
            let Some(lr) = r.last() else { break };
            let c = self.norm(&try_div(lr, lb, lim)?)?;
            let mut t = vec![Expr::int(0); k];
            t.extend(self.scale(&b, &c)?);
            let before = r.len();
            r = self.sub(&r, &t)?;
            // the leading term cancels exactly; drop it if rounding left a residue
            if r.len() == before {
                r.pop();
                r = self.trim(r);
            }
            q[k] = c;
        }
        Ok((self.trim(q), r))
    }
    /// s with s*a = 1 mod m (a, m coprime).
    fn inv_mod(&self, a: &[Expr], m: &[Expr]) -> R<Kx> {
        let lim = &self.ctx.limits;
        let (_, a) = self.divrem(a, m)?;
        let (mut r0, mut r1) = (m.to_vec(), a);
        let (mut s0, mut s1): (Kx, Kx) = (Vec::new(), vec![Expr::int(1)]);
        while r1.len() > 1 {
            self.ctx.check_cancel()?;
            let (q, r) = self.divrem(&r0, &r1)?;
            let s = self.sub(&s0, &self.mul(&q, &s1)?)?;
            r0 = std::mem::replace(&mut r1, r);
            s0 = std::mem::replace(&mut s1, s);
        }
        let Some(c) = r1.first().filter(|c| !c.is_zero()) else {
            return Err(invalid("partfrac: denominator factors are not coprime."));
        };
        let inv = self.norm(&try_div(&Expr::int(1), c, lim)?)?;
        let (_, s) = self.divrem(&self.scale(&s1, &inv)?, m)?;
        Ok(s)
    }
    fn deriv(&self, a: &[Expr]) -> R<Kx> {
        let lim = &self.ctx.limits;
        let v = a
            .iter()
            .enumerate()
            .skip(1)
            .map(|(k, c)| self.norm(&try_mul(&Expr::int(k as i64), c, lim)?))
            .collect::<R<Vec<_>>>()?;
        Ok(self.trim(v))
    }
}

/// Coefficient vector -> expression in `x`.
pub fn kx_expr(a: &[Expr], x: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let mut terms = Vec::new();
    for (k, c) in a.iter().enumerate() {
        if c.is_zero() {
            continue;
        }
        let t = match k {
            0 => c.clone(),
            1 => try_mul(c, x, lim)?,
            _ => try_mul(c, &try_pow(x, &Expr::int(k as i64), lim)?, lim)?,
        };
        terms.push(t);
    }
    if terms.is_empty() {
        return Ok(Expr::int(0));
    }
    try_add_all(&terms, lim)
}

/// Root objects `root(f(z), z, k)`, k = 1..deg f, in a variable `z` (or `z1`, `z2`, ...)
/// that does not occur in `avoid`.
pub fn root_objects_of(f: &[Expr], avoid: &[&Expr], ctx: &Context) -> R<Vec<Expr>> {
    let mut name = "z".to_string();
    let mut k = 0;
    while avoid.iter().any(|e| has_sym(e, &name)) || f.iter().any(|e| has_sym(e, &name)) {
        k += 1;
        name = format!("z{k}");
    }
    let z = Expr::sym(&name);
    let p = kx_expr(f, &z, ctx)?;
    Ok((1..f.len())
        .map(|kk| Expr::call("root", vec![p.clone(), z.clone(), Expr::int(kk as i64)]))
        .collect())
}

/// Coefficient vector -> expression with numeric coefficients as `d`-digit floats (+-1 kept).
fn kx_float(a: &[Expr], x: &Expr, d: u32, ctx: &Context) -> R<Expr> {
    let v: Vec<Expr> = a.iter().map(|c| to_float(c, d)).collect();
    kx_expr(&v, x, ctx)
}

fn to_float(c: &Expr, d: u32) -> Expr {
    match c.as_number() {
        Some(n) if !(n.is_one() || n.is_minus_one() || n.is_zero()) => {
            Expr::num(crate::float::round_number(n.clone(), d))
        }
        _ => c.clone(),
    }
}

/// Value of a coefficient vector at `r`.
fn kx_at(a: &[Expr], r: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let mut acc = Expr::int(0);
    for c in a.iter().rev() {
        acc = try_add(&try_mul(&acc, r, lim)?, c, lim)?;
    }
    Ok(acc)
}

// ---------------------------------------------------------------- argument helpers

fn var_arg(a: &Arg, ctx: &Context) -> R<String> {
    let s = to_sym(a, ctx)?;
    s.data
        .first()
        .filter(|_| s.is_scalar())
        .and_then(symbol_name)
        .ok_or_else(|| invalid("Variable must be a symbolic variable."))
}

fn default_var(es: &[&SymArray]) -> Option<String> {
    for s in es {
        if let Some(v) = crate::subs::symvar_n(s, 1).first() {
            return symbol_name(v);
        }
    }
    None
}

/// Pairs of arrays broadcast elementwise (equal sizes or one scalar).
fn pair_dims(a: &SymArray, b: &SymArray) -> R<Vec<usize>> {
    if a.dims == b.dims || b.is_scalar() {
        Ok(a.dims.clone())
    } else if a.is_scalar() {
        Ok(b.dims.clone())
    } else {
        Err(invalid("Input arguments must have the same size."))
    }
}

fn elem(a: &SymArray, k: usize) -> &Expr {
    if a.is_scalar() {
        &a.data[0]
    } else {
        &a.data[k]
    }
}

// ---------------------------------------------------------------- quorem

/// Quotient and remainder of one pair.
pub fn quorem_expr(a: &Expr, b: &Expr, x: Option<&str>, ctx: &Context) -> R<(Expr, Expr)> {
    let lim = &ctx.limits;
    let Some(x) = x else {
        let (Some(na), Some(nb)) = (a.as_number(), b.as_number()) else {
            return Err(invalid("Arguments must be polynomials."));
        };
        if nb.is_zero() {
            return Err(invalid("Division by zero."));
        }
        if let (Some(ia), Some(ib)) = (na.to_ibig(), nb.to_ibig())
            && na.is_integer()
            && nb.is_integer()
        {
            // truncated division: a = q*b + r, |r| < |b|, sign(r) = sign(a)
            let q = &ia / &ib;
            let r = ia - &q * ib;
            return Ok((
                Expr::num(Number::from_ibig(q)),
                Expr::num(Number::from_ibig(r)),
            ));
        }
        return Ok((try_div(a, b, lim)?, Expr::int(0)));
    };
    let (Some(ca), Some(cb)) = (coeffs_in(a, x, ctx)?, coeffs_in(b, x, ctx)?) else {
        return Err(invalid("Arguments must be polynomials."));
    };
    let k = Field { ctx, bits: None };
    let ca = ca.iter().map(|c| k.norm(c)).collect::<R<Vec<_>>>()?;
    let cb = cb.iter().map(|c| k.norm(c)).collect::<R<Vec<_>>>()?;
    let (q, r) = k.divrem(&ca, &cb)?;
    let xe = Expr::sym(x);
    Ok((kx_expr(&q, &xe, ctx)?, kx_expr(&r, &xe, ctx)?))
}

/// `[Q, R] = quorem(A, B[, var])`.
pub fn quorem_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    if args.len() < 2 {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > 3 {
        return Err(invalid("Too many input arguments."));
    }
    let a = to_sym(&args[0], ctx)?;
    let b = to_sym(&args[1], ctx)?;
    let x = match args.get(2) {
        Some(v) => Some(var_arg(v, ctx)?),
        None => default_var(&[&a, &b]),
    };
    let dims = pair_dims(&a, &b)?;
    let n: usize = dims.iter().product();
    let (mut qs, mut rs) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for k in 0..n {
        ctx.check_cancel()?;
        let (q, r) = quorem_expr(elem(&a, k), elem(&b, k), x.as_deref(), ctx)?;
        qs.push(q);
        rs.push(r);
    }
    Ok(vec![
        Arg::Sym(SymArray::from_vec(qs, &dims)?),
        Arg::Sym(SymArray::from_vec(rs, &dims)?),
    ])
}

// ---------------------------------------------------------------- partfrac

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactorMode {
    Rational,
    Real,
    Complex,
    Full,
}

/// One denominator factor: coefficient vector, its expression, multiplicity.
struct Piece {
    f: Kx,
    e: Expr,
    m: usize,
}

/// Irreducible factors over Q(params) of `d` in `x` with multiplicities, and the constant
/// `lc` with d = lc * prod f^m.
fn rational_pieces(d: &Expr, x: &str, k: &Field) -> R<(Vec<Piece>, Expr)> {
    let ctx = k.ctx;
    let names = [x.to_string()];
    let fs = crate::factor::factor_expr(d, Some(&names), ctx)?;
    let mut pieces: Vec<Piece> = Vec::new();
    for f in &fs {
        let (base, m) = match f.node() {
            Node::Pow(b, e) => match e.as_number().and_then(|n| n.to_ibig()) {
                Some(n) if n > dashu_int::IBig::ZERO => {
                    (b.clone(), usize::try_from(&n).unwrap_or(1))
                }
                _ => (f.clone(), 1),
            },
            _ => (f.clone(), 1),
        };
        if !has_sym(&base, x) {
            continue;
        }
        let Some(c) = coeffs_in(&base, x, ctx)? else {
            return Err(invalid("partfrac: denominator is not a polynomial."));
        };
        let mut c = c.iter().map(|t| k.norm(t)).collect::<R<Vec<_>>>()?;
        let mut base = base;
        // a - x -> x - a: leading coefficient in x positive
        if c.last()
            .and_then(|l| l.as_number())
            .is_some_and(|n| n.is_negative())
        {
            c = k.scale(&c, &Expr::int(-1))?;
            base = kx_expr(&c, &Expr::sym(x), ctx)?;
        }
        if let Some(p) = pieces.iter_mut().find(|p| p.e == base) {
            p.m += m;
        } else {
            pieces.push(Piece { f: c, e: base, m });
        }
    }
    let dc = coeffs_in(d, x, ctx)?.ok_or_else(|| invalid("partfrac: bad denominator."))?;
    let mut lc = k.norm(dc.last().unwrap_or(&Expr::int(1)))?;
    for p in &pieces {
        let l = p.f.last().cloned().unwrap_or(Expr::int(1));
        let lm = try_pow(&l, &Expr::int(p.m as i64), &ctx.limits)?;
        lc = k.norm(&try_div(&lc, &lm, &ctx.limits)?)?;
    }
    Ok((pieces, lc))
}

/// r/(lc*prod f^m) = sum over pieces and j = 1..m of c_ij / f_i^j; returns (piece, j, c).
fn decompose(r: &[Expr], pieces: &[Piece], lc: &Expr, k: &Field) -> R<Vec<(usize, usize, Kx)>> {
    let mut out = Vec::new();
    let powers: Vec<Kx> = pieces
        .iter()
        .map(|p| k.pow(&p.f, p.m))
        .collect::<R<Vec<_>>>()?;
    for (i, p) in pieces.iter().enumerate() {
        k.ctx.check_cancel()?;
        let mut g = vec![lc.clone()];
        for (j, pw) in powers.iter().enumerate() {
            if j != i {
                g = k.mul(&g, pw)?;
            }
        }
        let gi = k.inv_mod(&g, &powers[i])?;
        let (_, mut ri) = k.divrem(&k.mul(r, &gi)?, &powers[i])?;
        for t in 0..p.m {
            let (q, c) = k.divrem(&ri, &p.f)?;
            if !c.is_empty() {
                out.push((i, p.m - t, c));
            }
            ri = q;
        }
    }
    Ok(out)
}

fn term(c: &Expr, f: &Expr, j: usize, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let den = if j == 1 {
        f.clone()
    } else {
        try_pow(f, &Expr::int(j as i64), lim)?
    };
    try_div(c, &den, lim)
}

/// Partial fraction decomposition of one element.
pub fn partfrac_expr(f: &Expr, x: &str, mode: FactorMode, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let xe = Expr::sym(x);
    let (n, d) = crate::poly::numden_expr(f, ctx)?;
    let (Some(nc), Some(dc)) = (coeffs_in(&n, x, ctx)?, coeffs_in(&d, x, ctx)?) else {
        return Ok(f.clone());
    };
    if dc.len() <= 1 {
        return Ok(f.clone());
    }
    let exact = Field { ctx, bits: None };
    let nc = nc.iter().map(|c| exact.norm(c)).collect::<R<Vec<_>>>()?;
    let dck = dc.iter().map(|c| exact.norm(c)).collect::<R<Vec<_>>>()?;
    let (q, r) = exact.divrem(&nc, &dck)?;
    let mut terms = vec![kx_expr(&q, &xe, ctx)?];
    match mode {
        FactorMode::Rational | FactorMode::Full => {
            let (pieces, lc) = rational_pieces(&d, x, &exact)?;
            let laurent = |p: &Piece| mode == FactorMode::Full && p.f.len() > 2 && p.m > 1;
            for p in pieces.iter().filter(|p| laurent(p)) {
                terms.extend(full_laurent(&r, &dck, p, x, &exact)?);
            }
            for (i, j, c) in decompose(&r, &pieces, &lc, &exact)? {
                let p = &pieces[i];
                if laurent(p) {
                    continue;
                }
                if mode == FactorMode::Full && j == 1 && p.f.len() > 2 && p.m == 1 {
                    terms.extend(full_split(&c, p, &xe, &exact)?);
                } else {
                    terms.push(term(&kx_expr(&c, &xe, ctx)?, &p.e, j, ctx)?);
                }
            }
        }
        FactorMode::Real | FactorMode::Complex => {
            let numeric = dck.iter().chain(nc.iter()).all(|c| c.as_number().is_some());
            if !numeric {
                return Ok(f.clone());
            }
            let bits = rootof::bits_for_digits(ctx.digits) + 64;
            let k = Field {
                ctx,
                bits: Some(bits),
            };
            let (rp, _) = rational_pieces(&d, x, &exact)?;
            let mut pieces: Vec<Piece> = Vec::new();
            for p in &rp {
                let nums: Vec<Number> =
                    p.f.iter()
                        .map(|c| c.as_number().cloned().unwrap_or_else(Number::zero))
                        .collect();
                let roots = rootof::simple_roots(&nums, bits, ctx)?;
                let near = |a: &Number, b: &Number| {
                    let d = a.sub(b);
                    round_bits(&d.re, bits / 2) == RBig::ZERO
                        && round_bits(&d.im, bits / 2) == RBig::ZERO
                };
                for z in roots.iter().cloned() {
                    let zr = z.im == RBig::ZERO || round_bits(&z.im, bits / 2) == RBig::ZERO;
                    let conj = Number::new(z.re.clone(), -z.im.clone());
                    let paired = roots.iter().any(|w| near(w, &conj));
                    let f: Kx = if zr {
                        vec![Expr::num(Number::real(z.re.clone()).neg()), Expr::int(1)]
                    } else if mode == FactorMode::Complex || !paired {
                        vec![Expr::num(z.neg()), Expr::int(1)]
                    } else if z.im > RBig::ZERO {
                        let two = Number::int(2);
                        let abs2 = Number::real(&z.re * &z.re + &z.im * &z.im);
                        vec![
                            Expr::num(abs2),
                            Expr::num(Number::real(z.re.clone()).mul(&two).neg()),
                            Expr::int(1),
                        ]
                    } else {
                        continue;
                    };
                    let f: Kx = f.iter().map(|c| k.norm(c)).collect::<R<Vec<_>>>()?;
                    let e = kx_float(&f, &xe, ctx.digits, ctx)?;
                    pieces.push(Piece { f, e, m: p.m });
                }
            }
            let lc = k.norm(dck.last().unwrap_or(&Expr::int(1)))?;
            let rk = r.iter().map(|c| k.norm(c)).collect::<R<Vec<_>>>()?;
            let mut terms = vec![kx_float(&q, &xe, ctx.digits, ctx)?];
            for (i, j, c) in decompose(&rk, &pieces, &lc, &k)? {
                terms.push(term(
                    &kx_float(&c, &xe, ctx.digits, ctx)?,
                    &pieces[i].e,
                    j,
                    ctx,
                )?);
            }
            return try_add_all(&terms, lim);
        }
    }
    try_add_all(&terms, lim)
}

/// Principal parts of r/d at the roots z of a repeated nonlinear factor p (multiplicity m):
/// sum over j of c_j/(x - z)^j, c_j = 1/(m-j)! * d^(m-j)/dx^(m-j) [(x - z)^m r/d] at z.
fn full_laurent(r: &[Expr], dck: &[Expr], p: &Piece, x: &str, k: &Field) -> R<Vec<Expr>> {
    let ctx = k.ctx;
    let lim = &ctx.limits;
    let xe = Expr::sym(x);
    let roots: Vec<Expr> = if p.f.len() == 3 {
        rootof::quadratic_roots(&p.f[2], &p.f[1], &p.f[0], ctx)?
    } else {
        root_objects_of(&p.f, &[&xe], ctx)?
    };
    let rn = kx_expr(r, &xe, ctx)?;
    let mut out = Vec::new();
    for z in roots {
        ctx.check_cancel()?;
        let mut g = dck.to_vec();
        for _ in 0..p.m {
            g = synth_div(&g, &z, ctx)?;
        }
        let mut dh = try_div(&rn, &kx_expr(&g, &xe, ctx)?, lim)?;
        let mut fact = Expr::int(1);
        let lin = try_sub(&xe, &z, lim)?;
        for t in 0..p.m {
            let j = p.m - t;
            let v = crate::subs::subs_map(&dh, &[(xe.clone(), z.clone())])?;
            let c = simp(&try_div(&v, &fact, lim)?, ctx)?;
            if !c.is_zero() {
                out.push(try_div(
                    &c,
                    &try_pow(&lin, &Expr::int(j as i64), lim)?,
                    lim,
                )?);
            }
            dh = crate::diff::derivative(&dh, x, ctx)?;
            fact = try_mul(&fact, &Expr::int(t as i64 + 1), lim)?;
        }
    }
    Ok(out)
}

/// c/f (f irreducible, degree >= 2, simple) as sum over the roots r of h(r)/(x - r),
/// h = c/f' mod f; roots by the quadratic formula or root objects.
fn full_split(c: &[Expr], p: &Piece, x: &Expr, k: &Field) -> R<Vec<Expr>> {
    let ctx = k.ctx;
    let lim = &ctx.limits;
    let df = k.deriv(&p.f)?;
    let h = k.divrem(&k.mul(c, &k.inv_mod(&df, &p.f)?)?, &p.f)?.1;
    let roots: Vec<Expr> = if p.f.len() == 3 {
        rootof::quadratic_roots(&p.f[2], &p.f[1], &p.f[0], ctx)?
    } else {
        root_objects_of(&p.f, &[x], ctx)?
    };
    let mut out = Vec::with_capacity(roots.len());
    for r in roots {
        let num = kx_at(&h, &r, ctx)?;
        out.push(try_div(&num, &try_sub(x, &r, lim)?, lim)?);
    }
    Ok(out)
}

/// `partfrac(f[, var], 'FactorMode', mode)`.
pub fn partfrac_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    let f = to_sym(&args[0], ctx)?;
    let mut rest = &args[1..];
    let mut var = None;
    if let Some(a) = rest.first()
        && !matches!(a, Arg::Text(_))
    {
        var = Some(var_arg(a, ctx)?);
        rest = &rest[1..];
    }
    let mut mode = FactorMode::Rational;
    while !rest.is_empty() {
        let Arg::Text(name) = &rest[0] else {
            return Err(invalid("Invalid argument: expected 'FactorMode'."));
        };
        if !name.eq_ignore_ascii_case("FactorMode") {
            return Err(invalid(&format!("Invalid option name '{name}'.")));
        }
        let Some(Arg::Text(v)) = rest.get(1) else {
            return Err(invalid(
                "FactorMode value must be 'rational', 'real', 'complex' or 'full'.",
            ));
        };
        mode = match v.to_ascii_lowercase().as_str() {
            "rational" => FactorMode::Rational,
            "real" => FactorMode::Real,
            "complex" => FactorMode::Complex,
            "full" => FactorMode::Full,
            _ => {
                return Err(invalid(
                    "FactorMode value must be 'rational', 'real', 'complex' or 'full'.",
                ));
            }
        };
        rest = &rest[2..];
    }
    let x = match var {
        Some(v) => v,
        None => match default_var(&[&f]) {
            Some(v) => v,
            None => return Ok(vec![Arg::Sym(f)]),
        },
    };
    let out = f.map(|e| partfrac_expr(e, &x, mode, ctx))?;
    Ok(vec![Arg::Sym(out)])
}

// ---------------------------------------------------------------- poles

/// One pole: location, order, residue.
pub struct Pole {
    pub at: Expr,
    pub order: usize,
    pub residue: Expr,
}

fn simp(e: &Expr, ctx: &Context) -> R<Expr> {
    crate::simplify::simplify_expr(e, &crate::simplify::SimplifyOpts::default(), ctx)
}

fn real_value(e: &Expr, ctx: &Context) -> Option<f64> {
    let (a, b) = complex_value(e, ctx)?;
    (b.abs() <= 1e-12 * (1.0 + a.abs()) && a.is_finite()).then_some(a)
}

/// Numeric value of e; root() objects are evaluated numerically.
fn complex_value(e: &Expr, ctx: &Context) -> Option<(f64, f64)> {
    if let Ok(v) = convert::to_complex(e, &ctx.limits) {
        return Some(v);
    }
    if rootof::as_root(e).is_some() {
        let n = rootof::root_value(e, 80, ctx).ok()??;
        return Some((n.re.to_f64().value(), n.im.to_f64().value()));
    }
    None
}

/// Does `e` contain Inf or NaN?
fn has_non_finite(e: &Expr) -> bool {
    let mut stack = vec![e.clone()];
    while let Some(t) = stack.pop() {
        if t.is_nan() || t.inf_sign().is_some() {
            return true;
        }
        stack.extend(t.node().children().cloned());
    }
    false
}

/// True when `n` has a branch point or essential singularity at `x = r` (so `n / d` does not have
/// a finite-order pole there).
fn is_non_analytic_at(n: &Expr, x: &str, r: &Expr, ctx: &Context) -> bool {
    use crate::expr::Func;
    let xe = Expr::sym(x);
    let eval_at_r = |arg: &Expr| -> Option<Expr> {
        let sub = crate::subs::subs_map(arg, &[(xe.clone(), r.clone())]).ok()?;
        simp(&sub, ctx).ok()
    };
    let is_zero_val = |v: &Expr| -> bool {
        v.is_zero() || complex_value(v, ctx).is_some_and(|(a, b)| a.hypot(b) <= 1e-12)
    };
    let mut stack = vec![n.clone()];
    while let Some(t) = stack.pop() {
        if !has_sym(&t, x) {
            continue;
        }
        match t.node() {
            Node::Fn(Func::Log, a) if a.len() == 1 => {
                match eval_at_r(&a[0]) {
                    None => return true,
                    Some(v) if has_non_finite(&v) || is_zero_val(&v) => return true,
                    _ => {}
                }
                stack.push(a[0].clone());
            }
            Node::Fn(
                Func::Exp
                | Func::Sin
                | Func::Cos
                | Func::Tan
                | Func::Cot
                | Func::Sec
                | Func::Csc
                | Func::Sinh
                | Func::Cosh
                | Func::Tanh
                | Func::Coth
                | Func::Sech
                | Func::Csch,
                a,
            ) if a.len() == 1 => {
                match eval_at_r(&a[0]) {
                    None => return true,
                    Some(v) if has_non_finite(&v) => return true,
                    _ => {}
                }
                stack.push(a[0].clone());
            }
            Node::Fn(
                Func::Asin | Func::Acos | Func::Atan | Func::Asinh | Func::Acosh | Func::Atanh,
                a,
            ) if a.len() == 1 => {
                match eval_at_r(&a[0]) {
                    None => return true,
                    Some(v) if has_non_finite(&v) => return true,
                    Some(v) => {
                        if let Some((re, im)) = complex_value(&v, ctx) {
                            let near = |a: f64, b: f64| (re - a).hypot(im - b) <= 1e-12;
                            let branch = match t.node() {
                                Node::Fn(
                                    Func::Asin | Func::Acos | Func::Acosh | Func::Atanh,
                                    _,
                                ) => near(1.0, 0.0) || near(-1.0, 0.0),
                                Node::Fn(Func::Atan | Func::Asinh, _) => {
                                    near(0.0, 1.0) || near(0.0, -1.0)
                                }
                                _ => false,
                            };
                            if branch {
                                return true;
                            }
                        }
                    }
                }
                stack.push(a[0].clone());
            }
            Node::Pow(b, e) => {
                if has_sym(e, x) {
                    match (eval_at_r(b), eval_at_r(e)) {
                        (Some(bv), Some(ev))
                            if !has_non_finite(&bv)
                                && !has_non_finite(&ev)
                                && !is_zero_val(&bv) => {}
                        _ => return true,
                    }
                } else if has_sym(b, x) {
                    let is_int = e.as_number().is_some_and(Number::is_integer);
                    let is_neg = e.as_number().is_some_and(Number::is_negative);
                    if !is_int || is_neg {
                        match eval_at_r(b) {
                            None => return true,
                            Some(v) if has_non_finite(&v) || is_zero_val(&v) => return true,
                            _ => {}
                        }
                    }
                }
                stack.push(b.clone());
                stack.push(e.clone());
            }
            other => stack.extend(other.children().cloned()),
        }
    }
    false
}

/// Poles of a function whose denominator (numden) is a polynomial in x.
fn rational_poles(n: &Expr, dc: &[Expr], d: &Expr, x: &str, ctx: &Context) -> R<Vec<Pole>> {
    let lim = &ctx.limits;
    let xe = Expr::sym(x);
    let k = Field { ctx, bits: None };
    let dck = dc.iter().map(|c| k.norm(c)).collect::<R<Vec<_>>>()?;
    let (pieces, _) = rational_pieces(d, x, &k)?;
    let mut out = Vec::new();
    for p in &pieces {
        let roots: Vec<Expr> = match p.f.len() {
            2 => vec![k.norm(&crate::expr::neg(&try_div(&p.f[0], &p.f[1], lim)?))?],
            3 => rootof::quadratic_roots(&p.f[2], &p.f[1], &p.f[0], ctx)?,
            _ => root_objects_of(&p.f, &[n, d, &xe], ctx)?,
        };
        for r in roots {
            ctx.check_cancel()?;
            if is_non_analytic_at(n, x, &r, ctx) {
                continue;
            }
            // g = d/(x - r)^m by synthetic division
            let mut g = dck.clone();
            for _ in 0..p.m {
                g = synth_div(&g, &r, ctx)?;
            }
            let mut m = p.m;
            // zeros of the numerator at r lower the order
            let mut num = n.clone();
            let mut non_finite = false;
            while m > 0 {
                let v = simp(
                    &crate::subs::subs_map(&num, &[(xe.clone(), r.clone())])?,
                    ctx,
                )?;
                if has_non_finite(&v) {
                    non_finite = true;
                    break;
                }
                if !v.is_zero() {
                    break;
                }
                m -= 1;
                num = crate::diff::derivative(&num, x, ctx)?;
            }
            if non_finite || m == 0 {
                continue;
            }
            // residue = 1/(m-1)! * d^(m-1)/dx^(m-1) [n/((x-r)^(p.m-m)*g)] at r
            // (a limit when the numerator cancels part of the factor)
            let ge = kx_expr(&g, &xe, ctx)?;
            let mut h = try_div(n, &ge, lim)?;
            if p.m > m {
                h = try_div(
                    &h,
                    &try_pow(&try_sub(&xe, &r, lim)?, &Expr::int((p.m - m) as i64), lim)?,
                    lim,
                )?;
            }
            let dh = crate::diff::derivative_n(&h, x, (m - 1) as u64, ctx)?;
            let mut fact = Expr::int(1);
            for t in 2..m {
                fact = try_mul(&fact, &Expr::int(t as i64), lim)?;
            }
            let v = if p.m > m {
                match crate::limit::limit_expr(&dh, x, &r, 0, ctx)? {
                    Some(v) => v,
                    None => return Err(invalid("poles: cannot compute the residue.")),
                }
            } else {
                crate::subs::subs_map(&dh, &[(xe.clone(), r.clone())])?
            };
            let res = simp(&try_div(&v, &fact, lim)?, ctx)?;
            if has_non_finite(&res) {
                continue;
            }
            out.push(Pole {
                at: simp(&r, ctx)?,
                order: m,
                residue: res,
            });
        }
    }
    Ok(out)
}

/// a / (x - r) for a with (x - r) | a.
fn synth_div(a: &[Expr], r: &Expr, ctx: &Context) -> R<Kx> {
    let lim = &ctx.limits;
    if a.len() <= 1 {
        return Ok(Vec::new());
    }
    let n = a.len() - 1;
    let mut q = vec![Expr::int(0); n];
    let mut acc = a[n].clone();
    for i in (0..n).rev() {
        q[i] = acc.clone();
        acc = try_add(&a[i], &try_mul(&acc, r, lim)?, lim)?;
    }
    Ok(q)
}

/// Zeros in [lo, hi] of sin(u) (cos = false) or cos(u) for u = c*x + e linear in x.
fn trig_zeros(
    u: &Expr,
    cos: bool,
    x: &str,
    lo: f64,
    hi: f64,
    ctx: &Context,
) -> R<Option<Vec<Expr>>> {
    let lim = &ctx.limits;
    let Some(c) = coeffs_in(u, x, ctx)? else {
        return Ok(None);
    };
    if c.len() != 2 {
        return Ok(None);
    }
    let (Some(a), Some(b)) = (real_value(&c[1], ctx), real_value(&c[0], ctx)) else {
        return Ok(None);
    };
    if a == 0.0 {
        return Ok(None);
    }
    // c1*x + c0 = k*pi (+ pi/2): x = (k*pi + s - c0)/c1
    let shift = if cos { 0.5 } else { 0.0 };
    let pi = std::f64::consts::PI;
    let (k1, k2) = {
        let ta = (a * lo + b) / pi - shift;
        let tb = (a * hi + b) / pi - shift;
        // pad by the f64 spacing near large k so no integer k is skipped
        let pad = (ta.abs().max(tb.abs()) * 4.0 * f64::EPSILON).ceil() + 1.0;
        let ka = ta.floor() - pad;
        let kb = tb.floor() + pad;
        (ka.min(kb), ka.max(kb))
    };
    if !(k2 - k1).is_finite() || k2 - k1 > 10_000.0 || k1.abs() > 9.0e18 || k2.abs() > 9.0e18 {
        return Err(invalid("poles: too many poles in the interval."));
    }
    let mut out = Vec::new();
    for kk in (k1 as i64)..=(k2 as i64) {
        ctx.check_cancel()?;
        let t =
            try_mul(
                &Expr::num(Number::real(RBig::from(kk)).add(
                    &Number::rational(if cos { 1 } else { 0 }, 2).unwrap_or_else(Number::zero),
                )),
                &Expr::pi(),
                lim,
            )?;
        let z = simp(&try_div(&try_sub(&t, &c[0], lim)?, &c[1], lim)?, ctx)?;
        if real_value(&z, ctx).is_some() && in_open(&z, lo, hi, ctx)? {
            out.push(z);
        }
    }
    Ok(Some(out))
}

/// lo < z < hi for a real z, compared at 50 digits (f64 loses poles near 1e18).
fn in_open(z: &Expr, lo: f64, hi: f64, ctx: &Context) -> R<bool> {
    let lim = &ctx.limits;
    let side = |b: f64| -> R<Option<std::cmp::Ordering>> {
        let Some(br) = convert::exact_rational(b) else {
            return Ok(None);
        };
        let d = crate::float::vpa_expr(&try_sub(z, &Expr::num(Number::real(br)), lim)?, 50, ctx)?;
        Ok(d.as_number().map(|n| n.re.cmp(&RBig::ZERO)))
    };
    use std::cmp::Ordering::{Greater, Less};
    match (side(lo)?, side(hi)?) {
        (Some(a), Some(b)) => Ok(a == Greater && b == Less),
        _ => Ok(real_value(z, ctx).is_some_and(|v| v > lo && v < hi)),
    }
}

/// Real zeros in (lo, hi) of b = c1*exp(u) + c0 (u linear in x, c0, c1 free of x).
fn exp_zeros(b: &Expr, x: &str, lo: f64, hi: f64, ctx: &Context) -> R<Option<Vec<Expr>>> {
    use crate::expr::Func;
    let lim = &ctx.limits;
    let mut exps: Vec<Expr> = Vec::new();
    let mut stack = vec![b.clone()];
    while let Some(t) = stack.pop() {
        if let Node::Fn(Func::Exp, a) = t.node()
            && a.len() == 1
            && has_sym(&a[0], x)
        {
            if !exps.contains(&t) {
                exps.push(t.clone());
            }
            continue;
        }
        stack.extend(t.node().children().cloned());
    }
    if exps.len() != 1 {
        return Ok(None);
    }
    let Node::Fn(_, ua) = exps[0].node() else {
        return Ok(None);
    };
    let u = ua[0].clone();
    let tv = "__poles_t";
    let bt = crate::subs::subs_map(b, &[(exps[0].clone(), Expr::sym(tv))])?;
    if has_sym(&bt, x) {
        return Ok(None);
    }
    let (Some(c), Some(uc)) = (coeffs_in(&bt, tv, ctx)?, coeffs_in(&u, x, ctx)?) else {
        return Ok(None);
    };
    if c.len() != 2 || uc.len() != 2 {
        return Ok(None);
    }
    // exp(u) = t0 = -c0/c1 > 0: u = log(t0)
    let t0 = simp(&crate::expr::neg(&try_div(&c[0], &c[1], lim)?), ctx)?;
    let mut out = Vec::new();
    if real_value(&t0, ctx).is_some_and(|v| v > 0.0) {
        let lg = Expr::func(Func::Log, vec![t0]);
        let z = simp(&try_div(&try_sub(&lg, &uc[0], lim)?, &uc[1], lim)?, ctx)?;
        if real_value(&z, ctx).is_some() && in_open(&z, lo, hi, ctx)? {
            out.push(z);
        }
    }
    Ok(Some(out))
}

/// Candidate singular points of a non-rational f in (lo, hi): roots of polynomial bases in
/// denominators, zeros of sin/cos arguments of tan, cot, sec, csc and of 1/sin, 1/cos.
fn transcendental_candidates(
    f: &Expr,
    x: &str,
    lo: f64,
    hi: f64,
    ctx: &Context,
) -> R<Option<Vec<Expr>>> {
    use crate::expr::Func;
    let mut out: Vec<Expr> = Vec::new();
    let mut stack = vec![f.clone()];
    while let Some(t) = stack.pop() {
        ctx.check_cancel()?;
        if !has_sym(&t, x) {
            continue;
        }
        match t.node() {
            Node::Fn(func, a) if a.len() == 1 => {
                let zeros = match func {
                    Func::Tan | Func::Sec => trig_zeros(&a[0], true, x, lo, hi, ctx)?,
                    Func::Cot | Func::Csc => trig_zeros(&a[0], false, x, lo, hi, ctx)?,
                    Func::Sin | Func::Cos | Func::Exp => Some(Vec::new()),
                    _ => None,
                };
                match zeros {
                    Some(z) => out.extend(z),
                    None => return Ok(None),
                }
                stack.push(a[0].clone());
            }
            Node::Pow(b, e) if e.as_number().is_some_and(|n| n.is_negative()) => match b.node() {
                Node::Fn(Func::Sin, a) if a.len() == 1 => {
                    match trig_zeros(&a[0], false, x, lo, hi, ctx)? {
                        Some(z) => out.extend(z),
                        None => return Ok(None),
                    }
                    stack.push(a[0].clone());
                }
                Node::Fn(Func::Cos, a) if a.len() == 1 => {
                    match trig_zeros(&a[0], true, x, lo, hi, ctx)? {
                        Some(z) => out.extend(z),
                        None => return Ok(None),
                    }
                    stack.push(a[0].clone());
                }
                _ if exp_zeros(b, x, lo, hi, ctx)?.is_some() => {
                    out.extend(exp_zeros(b, x, lo, hi, ctx)?.unwrap_or_default());
                }
                _ => match coeffs_in(b, x, ctx)? {
                    Some(_) => {
                        for p in rational_poles(
                            &Expr::int(1),
                            &coeffs_in(b, x, ctx)?.unwrap_or_default(),
                            b,
                            x,
                            ctx,
                        )? {
                            if real_value(&p.at, ctx).is_some_and(|v| v > lo && v < hi) {
                                out.push(p.at);
                            }
                        }
                    }
                    None => stack.push(b.clone()),
                },
            },
            Node::Pow(b, e) if !has_sym(e, x) => stack.push(b.clone()),
            Node::Add(v) | Node::Mul(v) => stack.extend(v.iter().cloned()),
            Node::Sym(_) | Node::Num(_) | Node::Const(_) => {}
            _ => return Ok(None),
        }
    }
    let mut uniq: Vec<Expr> = Vec::new();
    for c in out {
        if !uniq.iter().any(|u| u == &c) {
            uniq.push(c);
        }
    }
    Ok(Some(uniq))
}

/// A limit value is finite: numeric and finite, or symbolic without Inf/NaN.
fn finite_expr(l: &Expr, lim: &crate::Limits) -> bool {
    use crate::expr::Const;
    if let Ok((a, b)) = convert::to_complex(l, lim) {
        return a.is_finite() && b.is_finite();
    }
    let mut stack = vec![l.clone()];
    while let Some(t) = stack.pop() {
        if t.is_const(Const::Inf) || t.is_const(Const::NaN) {
            return false;
        }
        stack.extend(t.node().children().cloned());
    }
    true
}

/// Order and residue at a candidate point by limits.
fn limit_pole(f: &Expr, x: &str, r: &Expr, ctx: &Context) -> R<Option<Pole>> {
    let lim = &ctx.limits;
    let xe = Expr::sym(x);
    let lin = try_sub(&xe, r, lim)?;
    for m in 1..=8usize {
        let g = try_mul(&try_pow(&lin, &Expr::int(m as i64), lim)?, f, lim)?;
        let Some(l) = crate::limit::limit_expr(&g, x, r, 0, ctx)? else {
            return Ok(None);
        };
        let finite = finite_expr(&l, lim);
        if !finite {
            continue;
        }
        if m == 1 {
            if l.is_zero() {
                return Ok(None);
            }
            return Ok(Some(Pole {
                at: r.clone(),
                order: 1,
                residue: simp(&l, ctx)?,
            }));
        }
        let dg = crate::diff::derivative_n(&g, x, (m - 1) as u64, ctx)?;
        let Some(res) = crate::limit::limit_expr(&dg, x, r, 0, ctx)? else {
            return Ok(None);
        };
        let mut fact = Expr::int(1);
        for t in 2..m {
            fact = try_mul(&fact, &Expr::int(t as i64), lim)?;
        }
        return Ok(Some(Pole {
            at: r.clone(),
            order: m,
            residue: simp(&try_div(&res, &fact, lim)?, ctx)?,
        }));
    }
    Ok(None)
}

/// All poles of one function, ordered by order (ascending) then by location (real ascending,
/// then complex by real and imaginary part). `None` = cannot determine (warning, empty).
pub fn poles_expr(
    f: &Expr,
    x: &str,
    interval: Option<(f64, f64)>,
    ctx: &Context,
) -> R<Option<Vec<Pole>>> {
    let (n, d) = crate::poly::numden_expr(f, ctx)?;
    let mut ps = match coeffs_in(&d, x, ctx)? {
        Some(dc) if !has_trig_poles(&n, x) => {
            let mut v = rational_poles(&n, &dc, &d, x, ctx)?;
            if let Some((lo, hi)) = interval {
                v.retain(|p| real_value(&p.at, ctx).is_some_and(|t| t > lo && t < hi));
            }
            v
        }
        _ => {
            let Some((lo, hi)) = interval else {
                return Ok(None);
            };
            let Some(cands) = transcendental_candidates(f, x, lo, hi, ctx)? else {
                return Ok(None);
            };
            let mut v = Vec::new();
            for c in cands {
                ctx.check_cancel()?;
                match limit_pole(f, x, &c, ctx)? {
                    Some(p) => v.push(p),
                    None => continue,
                }
            }
            v
        }
    };
    let key = |e: &Expr| complex_value(e, ctx).unwrap_or((f64::NAN, f64::NAN));
    ps.sort_by(|a, b| {
        let (ka, kb) = (key(&a.at), key(&b.at));
        a.order
            .cmp(&b.order)
            .then((ka.1 != 0.0).cmp(&(kb.1 != 0.0)))
            .then(ka.0.total_cmp(&kb.0))
            .then(ka.1.total_cmp(&kb.1))
    });
    Ok(Some(ps))
}

fn has_trig_poles(e: &Expr, x: &str) -> bool {
    use crate::expr::Func;
    let mut stack = vec![e.clone()];
    while let Some(t) = stack.pop() {
        if let Node::Fn(Func::Tan | Func::Cot | Func::Sec | Func::Csc, a) = t.node()
            && a.iter().any(|y| has_sym(y, x))
        {
            return true;
        }
        stack.extend(t.node().children().cloned());
    }
    false
}

/// `[P, N, R] = poles(f[, var][, a, b])`.
pub fn poles_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > 4 {
        return Err(invalid("Too many input arguments."));
    }
    let f = to_sym(&args[0], ctx)?;
    let Some(fe) = f.data.first().filter(|_| f.is_scalar()).cloned() else {
        return Err(invalid("First argument must be a scalar."));
    };
    let (var, ab) = match args.len() {
        1 => (None, None),
        2 => (Some(var_arg(&args[1], ctx)?), None),
        3 => (None, Some((&args[1], &args[2]))),
        _ => (Some(var_arg(&args[1], ctx)?), Some((&args[2], &args[3]))),
    };
    let interval = match ab {
        None => None,
        Some((a, b)) => {
            let num = |v: &Arg| -> R<f64> {
                let s = to_sym(v, ctx)?;
                let e = s
                    .data
                    .first()
                    .ok_or_else(|| invalid("Interval bounds must be real scalars."))?;
                let (re, im) = convert::to_complex(e, &ctx.limits)?;
                if im != 0.0 || re.is_nan() {
                    return Err(invalid("Interval bounds must be real scalars."));
                }
                Ok(re)
            };
            Some((num(a)?, num(b)?))
        }
    };
    let empty = || -> R<Vec<Out>> {
        let e = Arg::Sym(SymArray::empty(0, 1));
        Ok(vec![e.clone(), e.clone(), e]
            .into_iter()
            .take(nargout.max(1))
            .collect())
    };
    let Some(x) = var.or_else(|| default_var(&[&f])) else {
        return empty();
    };
    let ps = match poles_expr(&fe, &x, interval, ctx)? {
        Some(v) => v,
        None => {
            ctx.warnings.push("Unable to determine poles.".to_string());
            let e = Arg::Sym(SymArray::empty(0, 0));
            return Ok(vec![e.clone(), e.clone(), e]
                .into_iter()
                .take(nargout.max(1))
                .collect());
        }
    };
    if ps.is_empty() {
        return empty();
    }
    let n = ps.len();
    let col = |v: Vec<Expr>| SymArray::from_vec(v, &[n, 1]).map(Arg::Sym);
    let orders = Arg::Double {
        dims: vec![n, 1],
        re: ps.iter().map(|p| p.order as f64).collect(),
        im: None,
    };
    let out = vec![
        col(ps.iter().map(|p| p.at.clone()).collect())?,
        orders,
        col(ps.iter().map(|p| p.residue.clone()).collect())?,
    ];
    Ok(out.into_iter().take(nargout.max(1)).collect())
}
