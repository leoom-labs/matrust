//! c4 polynomial algebra: sparse multivariate polynomials over Q(i) on a generator list, and the
//! builtins expand, collect, coeffs, numden, horner, sym2poly, poly2sym, polynomialDegree, gcd, lcm,
//! simplifyFraction. Non-polynomial subterms (sin(x), x^(1/2), 1/(x + 1), f(x)) are generators.
//! Coefficients are exact `Number`s (complex rationals; real input stays in Q).

use std::collections::{BTreeMap, HashMap};

use dashu_int::ops::{Gcd, UnsignedAbs};
use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::array::{self, SymArray};
use crate::elem;
use crate::eval::Context;
use crate::expr::{Expr, Func, Node, split_coeff, try_add_all, try_div, try_mul_all, try_pow};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;
use crate::{Limits, SymError};

type R<T> = Result<T, SymError>;

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

/// Max terms of one polynomial (derived from `Limits::max_nodes`).
fn max_terms(lim: &Limits) -> usize {
    (lim.max_nodes / 10).max(1)
}

/// Max total coefficient bits of one polynomial.
fn max_total_bits(lim: &Limits) -> f64 {
    lim.max_bits as f64 * 64.0
}

/// Monomial: exponent vector over the generator list, trailing zeros trimmed (lex order of the
/// trimmed vectors equals lex order of the padded ones; generator 0 is most significant).
type Mono = Vec<u32>;

fn mono_mul(a: &Mono, b: &Mono) -> Option<Mono> {
    let n = a.len().max(b.len());
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let x = a.get(k).copied().unwrap_or(0);
        let y = b.get(k).copied().unwrap_or(0);
        out.push(x.checked_add(y)?);
    }
    Some(out)
}

fn mono_div(a: &Mono, b: &Mono) -> Option<Mono> {
    let mut out = a.clone();
    for (k, &y) in b.iter().enumerate() {
        let x = out.get(k).copied().unwrap_or(0);
        if x < y {
            return None;
        }
        if k < out.len() {
            out[k] = x - y;
        }
    }
    trim(&mut out);
    Some(out)
}

fn trim(m: &mut Mono) {
    while m.last() == Some(&0) {
        m.pop();
    }
}

fn exp_of(m: &Mono, v: usize) -> u32 {
    m.get(v).copied().unwrap_or(0)
}

/// Sparse polynomial: monomial -> nonzero coefficient.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Poly {
    pub terms: BTreeMap<Mono, Number>,
}

impl Poly {
    pub fn zero() -> Poly {
        Poly::default()
    }
    pub fn constant(c: Number) -> Poly {
        let mut p = Poly::zero();
        if !c.is_zero() {
            p.terms.insert(Vec::new(), c);
        }
        p
    }
    pub fn one() -> Poly {
        Poly::constant(Number::one())
    }
    pub fn generator(v: usize, e: u32) -> Poly {
        let mut m = vec![0; v + 1];
        m[v] = e;
        trim(&mut m);
        let mut p = Poly::zero();
        p.terms.insert(m, Number::one());
        p
    }
    pub fn is_zero(&self) -> bool {
        self.terms.is_empty()
    }
    pub fn is_constant(&self) -> bool {
        self.terms.keys().all(|m| m.is_empty())
    }
    pub fn constant_value(&self) -> Option<Number> {
        if self.is_zero() {
            return Some(Number::zero());
        }
        if self.is_constant() {
            return self.terms.values().next().cloned();
        }
        None
    }
    fn lead(&self) -> Option<(&Mono, &Number)> {
        self.terms.iter().next_back()
    }
    pub fn degree_in(&self, v: usize) -> u32 {
        self.terms.keys().map(|m| exp_of(m, v)).max().unwrap_or(0)
    }
    fn first_var(&self) -> Option<usize> {
        self.terms
            .keys()
            .filter_map(|m| m.iter().position(|&e| e > 0))
            .min()
    }
    fn add_term(&mut self, m: Mono, c: Number) {
        if c.is_zero() {
            return;
        }
        match self.terms.get_mut(&m) {
            Some(x) => {
                let s = x.add(&c);
                if s.is_zero() {
                    self.terms.remove(&m);
                } else {
                    *x = s;
                }
            }
            None => {
                self.terms.insert(m, c);
            }
        }
    }
    pub fn add(&self, o: &Poly) -> Poly {
        let mut p = self.clone();
        for (m, c) in &o.terms {
            p.add_term(m.clone(), c.clone());
        }
        p
    }
    pub fn neg(&self) -> Poly {
        Poly {
            terms: self
                .terms
                .iter()
                .map(|(m, c)| (m.clone(), c.neg()))
                .collect(),
        }
    }
    pub fn sub(&self, o: &Poly) -> Poly {
        self.add(&o.neg())
    }
    pub fn scale(&self, c: &Number) -> Poly {
        if c.is_zero() {
            return Poly::zero();
        }
        Poly {
            terms: self
                .terms
                .iter()
                .map(|(m, x)| (m.clone(), x.mul(c)))
                .collect(),
        }
    }
    fn mul_mono(&self, mono: &Mono, c: &Number) -> R<Poly> {
        let mut out = Poly::zero();
        for (m, x) in &self.terms {
            let mm = mono_mul(m, mono).ok_or(SymError::ExponentTooLarge {
                limit: u32::MAX as u64,
            })?;
            out.terms.insert(mm, x.mul(c));
        }
        Ok(out)
    }
    pub fn mul(&self, o: &Poly, ctx: &Context) -> R<Poly> {
        let lim = &ctx.limits;
        let mut out = Poly::zero();
        for (ma, ca) in &self.terms {
            ctx.check_cancel()?;
            for (mb, cb) in &o.terms {
                let m = mono_mul(ma, mb).ok_or(SymError::ExponentTooLarge {
                    limit: lim.max_pow_exp,
                })?;
                out.add_term(m, ca.mul(cb));
            }
            if out.terms.len() > max_terms(lim) {
                return Err(SymError::TooManyNodes {
                    limit: lim.max_nodes,
                });
            }
        }
        check_bits(&out, lim)?;
        Ok(out)
    }
    pub fn pow(&self, n: u64, ctx: &Context) -> R<Poly> {
        let lim = &ctx.limits;
        if n > lim.max_pow_exp {
            return Err(SymError::ExponentTooLarge {
                limit: lim.max_pow_exp,
            });
        }
        if n == 0 {
            return Ok(Poly::one());
        }
        if self.terms.len() == 1 {
            let Some((m, c)) = self
                .terms
                .iter()
                .next()
                .map(|(m, c)| (m.clone(), c.clone()))
            else {
                return Ok(Poly::zero());
            };
            let mut mm = Vec::with_capacity(m.len());
            for &e in &m {
                let v = (e as u64) * n;
                if v > u32::MAX as u64 {
                    return Err(SymError::ExponentTooLarge {
                        limit: lim.max_pow_exp,
                    });
                }
                mm.push(v as u32);
            }
            let cn = c
                .pow_int(&IBig::from(n), lim)?
                .ok_or_else(|| invalid("Invalid power."))?;
            let mut p = Poly::zero();
            p.terms.insert(mm, cn);
            return Ok(p);
        }
        estimate_pow(self, n, lim)?;
        let mut result = Poly::one();
        let mut base = self.clone();
        let mut k = n;
        loop {
            if k & 1 == 1 {
                result = result.mul(&base, ctx)?;
            }
            k >>= 1;
            if k == 0 {
                break;
            }
            base = base.mul(&base, ctx)?;
        }
        Ok(result)
    }
    /// Coefficients in variable `v`: exponent -> polynomial without `v`.
    fn univariate(&self, v: usize) -> BTreeMap<u32, Poly> {
        let mut out: BTreeMap<u32, Poly> = BTreeMap::new();
        for (m, c) in &self.terms {
            let e = exp_of(m, v);
            let mut mm = m.clone();
            if v < mm.len() {
                mm[v] = 0;
                trim(&mut mm);
            }
            out.entry(e).or_default().terms.insert(mm, c.clone());
        }
        out
    }
    fn lead_coeff_in(&self, v: usize) -> Poly {
        let d = self.degree_in(v);
        self.univariate(v).remove(&d).unwrap_or_default()
    }
    /// Exact quotient `self / d`, `None` when `d` does not divide `self`.
    pub fn div_exact(&self, d: &Poly, ctx: &Context) -> R<Option<Poly>> {
        let Some((dm, dc)) = d.lead().map(|(m, c)| (m.clone(), c.clone())) else {
            return Ok(None);
        };
        let mut rem = self.clone();
        let mut q = Poly::zero();
        let mut steps = 0usize;
        while let Some((rm, rc)) = rem.lead().map(|(m, c)| (m.clone(), c.clone())) {
            steps += 1;
            if steps.is_multiple_of(64) {
                ctx.check_cancel()?;
            }
            let Some(m) = mono_div(&rm, &dm) else {
                return Ok(None);
            };
            let c = rc
                .checked_div(&dc)
                .ok_or_else(|| invalid("Division by zero."))?;
            rem = rem.sub(&d.mul_mono(&m, &c)?);
            q.add_term(m, c);
            if q.terms.len() > max_terms(&ctx.limits) {
                return Err(SymError::TooManyNodes {
                    limit: ctx.limits.max_nodes,
                });
            }
        }
        Ok(Some(q))
    }
    fn all_real(&self) -> bool {
        self.terms.values().all(Number::is_real)
    }
}

fn check_bits(p: &Poly, lim: &Limits) -> R<()> {
    let total: usize = p.terms.values().map(Number::bits).sum();
    if total as f64 > max_total_bits(lim) {
        return Err(SymError::NumberTooLarge {
            limit_bits: lim.max_bits,
        });
    }
    Ok(())
}

/// Reject `p^n` before computing it when the predicted size exceeds the limits.
fn estimate_pow(p: &Poly, n: u64, lim: &Limits) -> R<()> {
    let k = p.terms.len() as f64;
    let nf = n as f64;
    // multinomial bound C(n + k - 1, k - 1)
    let mut est1 = 1.0f64;
    for j in 1..p.terms.len() {
        est1 *= (nf + j as f64) / j as f64;
        if est1 > 1e18 {
            break;
        }
    }
    // dense bound: prod over generators (n*deg + 1)
    let nv = p.terms.keys().map(|m| m.len()).max().unwrap_or(0);
    let mut est2 = 1.0f64;
    for v in 0..nv {
        let d = p.degree_in(v) as f64;
        if d > 0.0 {
            est2 *= nf * d + 1.0;
        }
    }
    let est = est1.min(est2);
    if est > max_terms(lim) as f64 {
        return Err(SymError::TooManyNodes {
            limit: lim.max_nodes,
        });
    }
    let cbits = p.terms.values().map(Number::bits).max().unwrap_or(1) as f64;
    let per = nf * (k.log2() + cbits);
    if est * per / 2.0 > max_total_bits(lim) || per > lim.max_bits as f64 {
        return Err(SymError::NumberTooLarge {
            limit_bits: lim.max_bits,
        });
    }
    Ok(())
}

// ---------------------------------------------------------------- Expr <-> Poly

/// Generator list shared by the polynomials of one computation.
#[derive(Clone, Debug, Default)]
pub struct Gens {
    pub list: Vec<Expr>,
    index: HashMap<Expr, usize>,
}

impl Gens {
    pub fn new() -> Gens {
        Gens::default()
    }
    pub fn with(list: &[Expr]) -> Gens {
        let mut g = Gens::new();
        for e in list {
            g.id(e);
        }
        g
    }
    pub fn id(&mut self, e: &Expr) -> usize {
        if let Some(&k) = self.index.get(e) {
            return k;
        }
        self.list.push(e.clone());
        self.index.insert(e.clone(), self.list.len() - 1);
        self.list.len() - 1
    }
    pub fn find(&self, e: &Expr) -> Option<usize> {
        self.index.get(e).copied()
    }
}

fn small_int(e: &Expr) -> Option<i64> {
    let n = e.as_number()?;
    if !n.is_integer() {
        return None;
    }
    i64::try_from(&n.to_ibig()?).ok()
}

/// `Expr -> Poly`; non-negative integer powers of sums are multiplied out.
pub fn to_poly(e: &Expr, gens: &mut Gens, ctx: &Context) -> R<Poly> {
    to_poly_rec(e, gens, ctx, 0)
}

fn to_poly_rec(e: &Expr, gens: &mut Gens, ctx: &Context, depth: usize) -> R<Poly> {
    if depth > ctx.limits.max_depth {
        return Err(SymError::TooDeep {
            limit: ctx.limits.max_depth,
        });
    }
    match e.node() {
        Node::Num(n) => Ok(Poly::constant(n.clone())),
        Node::Add(v) => {
            let mut acc = Poly::zero();
            for t in v {
                acc = acc.add(&to_poly_rec(t, gens, ctx, depth + 1)?);
            }
            Ok(acc)
        }
        Node::Mul(v) => {
            let mut acc = Poly::one();
            for f in v {
                acc = acc.mul(&to_poly_rec(f, gens, ctx, depth + 1)?, ctx)?;
            }
            Ok(acc)
        }
        Node::Pow(b, x) => match small_int(x) {
            Some(n) if n >= 0 => {
                let p = to_poly_rec(b, gens, ctx, depth + 1)?;
                p.pow(n as u64, ctx)
            }
            Some(n) => {
                // The reciprocal generator gets the same exponent cap as `Poly::pow`: a GF(p)
                // image or a PRS step allocates one slot per degree.
                let too_large = SymError::ExponentTooLarge {
                    limit: ctx.limits.max_pow_exp,
                };
                if n.unsigned_abs() > ctx.limits.max_pow_exp {
                    return Err(too_large);
                }
                let m = u32::try_from(n.unsigned_abs()).map_err(|_| too_large)?;
                let g = try_pow(b, &Expr::int(-1), &ctx.limits)?;
                let id = gens.id(&g);
                Ok(Poly::generator(id, m))
            }
            None => Ok(Poly::generator(gens.id(e), 1)),
        },
        _ => Ok(Poly::generator(gens.id(e), 1)),
    }
}

/// `Poly -> Expr` through the canonical constructors.
pub fn from_poly(p: &Poly, gens: &Gens, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let mut terms = Vec::with_capacity(p.terms.len());
    for (m, c) in p.terms.iter().rev() {
        ctx.check_cancel()?;
        terms.push(mono_expr(m, c, gens, lim)?);
    }
    try_add_all(&terms, lim)
}

fn mono_expr(m: &Mono, c: &Number, gens: &Gens, lim: &Limits) -> R<Expr> {
    let mut f = vec![Expr::num(c.clone())];
    for (k, &e) in m.iter().enumerate() {
        if e > 0 {
            let g = gens
                .list
                .get(k)
                .ok_or_else(|| invalid("Internal error: unknown generator."))?;
            f.push(try_pow(g, &Expr::int(e as i64), lim)?);
        }
    }
    try_mul_all(&f, lim)
}

// ---------------------------------------------------------------- gcd over Q

fn rat_parts(r: &RBig) -> (IBig, UBig) {
    (r.numerator().clone(), r.denominator().clone())
}

/// Content of a real rational polynomial: gcd(numerators) / lcm(denominators), positive.
fn rat_content(p: &Poly) -> RBig {
    let mut g = UBig::ZERO;
    let mut l = UBig::ONE;
    for c in p.terms.values() {
        let (n, d) = rat_parts(&c.re);
        g = (&g).gcd(&n);
        let gd: UBig = (&l).gcd(&d);
        l = &l * &d / gd;
    }
    if g == UBig::ZERO {
        return RBig::ZERO;
    }
    RBig::from_parts(IBig::from(g), l)
}

fn rat_gcd(a: &RBig, b: &RBig) -> RBig {
    let (an, ad) = rat_parts(a);
    let (bn, bd) = rat_parts(b);
    let g: UBig = (&an).gcd(&bn);
    let gd: UBig = (&ad).gcd(&bd);
    let l = &ad * &bd / gd;
    RBig::from_parts(IBig::from(g), l)
}

fn rat_lcm(a: &RBig, b: &RBig) -> RBig {
    let (an, ad) = rat_parts(a);
    let (bn, bd) = rat_parts(b);
    let au = an.unsigned_abs();
    let bu = bn.unsigned_abs();
    if au == UBig::ZERO || bu == UBig::ZERO {
        return RBig::ZERO;
    }
    let g: UBig = (&au).gcd(&bu);
    let l = &au * &bu / g;
    let gd: UBig = (&ad).gcd(&bd);
    RBig::from_parts(IBig::from(l), gd)
}

/// Unit normalization: real input -> integer primitive with positive leading coefficient;
/// complex coefficients -> monic.
fn normalize(p: &Poly) -> Poly {
    let Some((_, lc)) = p.lead() else {
        return Poly::zero();
    };
    if p.all_real() {
        let c = rat_content(p);
        let c = if lc.re < RBig::ZERO { -c } else { c };
        match Number::real(c).recip() {
            Some(r) => p.scale(&r),
            None => p.clone(),
        }
    } else {
        match lc.recip() {
            Some(r) => p.scale(&r),
            None => p.clone(),
        }
    }
}

/// Monic in lex order (keeps coefficient growth down inside the PRS).
fn monic(p: &Poly) -> Poly {
    match p.lead().and_then(|(_, c)| c.recip()) {
        Some(r) => p.scale(&r),
        None => p.clone(),
    }
}

/// gcd of polynomials over Q (unit-normalized, numeric content dropped).
// Recursive primitive PRS (textbook algorithm, Knuth TAOCP 4.6.1); written from scratch, not a SymPy port.
pub fn poly_gcd(a: &Poly, b: &Poly, ctx: &Context) -> R<Poly> {
    if coprime_by_images(a, b, ctx.limits.max_pow_exp) {
        return Ok(Poly::one());
    }
    poly_gcd_rec(a, b, ctx, 0)
}

/// Prime below 2^32 so residue products fit in u64.
const IMAGE_PRIME: u64 = 2_147_483_647;

/// Cheap proof that `gcd(a, b)` is a constant, before the PRS (which needed > 25 min on the
/// 10-generator Cramer quotients of optimtraj simpleWalker's heel-strike map).
/// For each variable `v` in both, all other variables get fixed residues mod a prime. When the
/// leading coefficient of `a` in `v` stays nonzero, the image of the gcd keeps its degree in `v`
/// and divides both images, so coprime images mean the gcd has degree 0 in `v`. Degree 0 in
/// every shared variable means a constant gcd (a variable in only one of them cannot occur in
/// it). `false` = not proven; the caller runs the full algorithm. A degree above `max_deg` (the
/// exponent cap) is never imaged.
fn coprime_by_images(a: &Poly, b: &Poly, max_deg: u64) -> bool {
    if a.is_constant() || b.is_constant() {
        return false;
    }
    let nv = a
        .terms
        .keys()
        .chain(b.terms.keys())
        .map(Vec::len)
        .max()
        .unwrap_or(0);
    let p = IMAGE_PRIME;
    // fixed pseudo-random points: deterministic results
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let point: Vec<u64> = (0..nv)
        .map(|_| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % (p - 2) + 2
        })
        .collect();
    let (Some(ra), Some(rb)) = (residues(a, p), residues(b, p)) else {
        return false;
    };
    for v in 0..nv {
        let (da, db) = (a.degree_in(v), b.degree_in(v));
        if da == 0 || db == 0 {
            continue;
        }
        if u64::from(da.max(db)) > max_deg {
            return false; // one image slot per degree: leave a huge degree to the capped PRS
        }
        let (ia, ib) = (
            image_in(&ra, v, &point, p, da),
            image_in(&rb, v, &point, p, db),
        );
        if ia.len() != da as usize + 1 || ib.len() != db as usize + 1 {
            return false; // a leading coefficient vanished: no proof
        }
        if crate::factor::ggcd(&ia, &ib, p).len() > 1 {
            return false;
        }
    }
    true
}

/// Each term's coefficient mod `p`; `None` for a non-real coefficient or a denominator divisible by `p`.
fn residues(a: &Poly, p: u64) -> Option<Vec<(&Mono, u64)>> {
    let pb = IBig::from(p);
    let red = |x: &IBig| -> u64 {
        let mut r = x % &pb;
        if r < IBig::ZERO {
            r += &pb;
        }
        u64::try_from(&r).unwrap_or(0)
    };
    let mut out = Vec::with_capacity(a.terms.len());
    for (m, c) in &a.terms {
        if !c.is_real() {
            return None;
        }
        let den = red(&IBig::from(c.re.denominator().clone()));
        if den == 0 {
            return None;
        }
        let num = red(c.re.numerator());
        out.push((m, num * pow_mod(den, p - 2, p) % p));
    }
    Some(out)
}

fn pow_mod(mut b: u64, mut e: u64, p: u64) -> u64 {
    let mut r = 1;
    while e > 0 {
        if e & 1 == 1 {
            r = r * b % p;
        }
        b = b * b % p;
        e >>= 1;
    }
    r
}

/// Univariate image in `v` (index = degree), other variables at `point`, trailing zeros trimmed.
fn image_in(terms: &[(&Mono, u64)], v: usize, point: &[u64], p: u64, deg: u32) -> Vec<u64> {
    let mut out = vec![0u64; deg as usize + 1];
    for (m, c) in terms {
        let mut x = *c;
        for (w, &e) in m.iter().enumerate() {
            if w != v && e > 0 {
                x = x * pow_mod(point[w], u64::from(e), p) % p;
            }
        }
        let k = exp_of(m, v) as usize;
        out[k] = (out[k] + x) % p;
    }
    crate::factor::gtrim(out)
}

fn poly_gcd_rec(a: &Poly, b: &Poly, ctx: &Context, depth: usize) -> R<Poly> {
    ctx.check_cancel()?;
    if depth > ctx.limits.max_depth {
        return Err(SymError::TooDeep {
            limit: ctx.limits.max_depth,
        });
    }
    if a.is_zero() {
        return Ok(normalize(b));
    }
    if b.is_zero() {
        return Ok(normalize(a));
    }
    let v = match (a.first_var(), b.first_var()) {
        (None, _) | (_, None) => return Ok(Poly::one()),
        (Some(x), Some(y)) => x.min(y),
    };
    let (ca, pa) = content_primitive(a, v, ctx, depth)?;
    let (cb, pb) = content_primitive(b, v, ctx, depth)?;
    let c = poly_gcd_rec(&ca, &cb, ctx, depth + 1)?;
    let g = prs(&pa, &pb, v, ctx, depth)?;
    Ok(normalize(&c.mul(&g, ctx)?))
}

fn content_primitive(p: &Poly, v: usize, ctx: &Context, depth: usize) -> R<(Poly, Poly)> {
    let mut c = Poly::zero();
    for q in p.univariate(v).values() {
        c = poly_gcd_rec(&c, q, ctx, depth + 1)?;
        if c.is_constant() {
            c = Poly::one();
            break;
        }
    }
    if c.is_zero() || c.is_constant() {
        return Ok((Poly::one(), monic(p)));
    }
    let pp = p
        .div_exact(&c, ctx)?
        .ok_or_else(|| invalid("Internal error: content does not divide."))?;
    Ok((c, monic(&pp)))
}

fn prem(f: &Poly, g: &Poly, v: usize, ctx: &Context) -> R<Poly> {
    let dg = g.degree_in(v);
    let lg = g.lead_coeff_in(v);
    let mut r = f.clone();
    while !r.is_zero() && r.degree_in(v) >= dg {
        ctx.check_cancel()?;
        let dr = r.degree_in(v);
        let lr = r.lead_coeff_in(v);
        let shift = Poly::generator(v, dr - dg);
        r = lg.mul(&r, ctx)?.sub(&lr.mul(&shift, ctx)?.mul(g, ctx)?);
    }
    Ok(r)
}

fn prs(a: &Poly, b: &Poly, v: usize, ctx: &Context, depth: usize) -> R<Poly> {
    let (mut f, mut g) = if a.degree_in(v) >= b.degree_in(v) {
        (a.clone(), b.clone())
    } else {
        (b.clone(), a.clone())
    };
    if g.degree_in(v) == 0 {
        return Ok(Poly::one());
    }
    loop {
        let r = prem(&f, &g, v, ctx)?;
        if r.is_zero() {
            return Ok(normalize(&g));
        }
        if r.degree_in(v) == 0 {
            return Ok(Poly::one());
        }
        f = g;
        g = content_primitive(&r, v, ctx, depth)?.1;
    }
}

/// Unit convention of gcd/lcm (SymPy's): two rational numbers -> number gcd/lcm; integer
/// polynomials -> integer content times the primitive part; rational or complex -> monic.
enum Content {
    Numbers(RBig, RBig),
    Integer,
    Monic,
}

fn content_mode(a: &Poly, b: &Poly) -> Content {
    let real = a.all_real() && b.all_real();
    if real && let (Some(x), Some(y)) = (a.constant_value(), b.constant_value()) {
        return Content::Numbers(x.re, y.re);
    }
    let int = |p: &Poly| p.terms.values().all(|c| c.is_real() && c.is_integer());
    if int(a) && int(b) {
        Content::Integer
    } else {
        Content::Monic
    }
}

/// Two numbers, at least one of them non-real.
fn complex_constants(a: &Poly, b: &Poly) -> Option<(Number, Number)> {
    let x = a.constant_value()?;
    let y = b.constant_value()?;
    if x.is_real() && y.is_real() {
        return None;
    }
    Some((x, y))
}

fn round_nearest(r: &RBig) -> RBig {
    RBig::from((r + RBig::from_parts(IBig::ONE, UBig::from(2u8))).floor())
}

/// Associate with re > 0, im >= 0 (MATLAB doc: gcd of 3 + 1i, 4 - 2i, -5 - 5i is 3+i).
fn first_quadrant(mut x: Number) -> Number {
    for _ in 0..4 {
        if x.re > RBig::ZERO && x.im >= RBig::ZERO {
            break;
        }
        x = x.mul(&Number::i());
    }
    x
}

/// Euclid over the Gaussian integers.
fn gauss_gcd(a: &Number, b: &Number) -> R<Number> {
    let int = |n: &Number| n.re.denominator() == &UBig::ONE && n.im.denominator() == &UBig::ONE;
    if !int(a) || !int(b) {
        return Err(invalid(
            "gcd and lcm of non-integer complex numbers are not supported yet.",
        ));
    }
    let (mut x, mut y) = (a.clone(), b.clone());
    while !y.is_zero() {
        let q = x
            .checked_div(&y)
            .ok_or_else(|| invalid("Division by zero."))?;
        let q = Number::new(round_nearest(&q.re), round_nearest(&q.im));
        let r = x.sub(&q.mul(&y));
        x = y;
        y = r;
    }
    Ok(first_quadrant(x))
}

/// gcd of two expressions: numeric content gcd times the polynomial gcd.
pub fn gcd_expr(a: &Expr, b: &Expr, ctx: &Context) -> R<Expr> {
    let mut gens = Gens::new();
    let pa = to_poly(a, &mut gens, ctx)?;
    let pb = to_poly(b, &mut gens, ctx)?;
    if let Some((x, y)) = complex_constants(&pa, &pb) {
        return Ok(Expr::num(gauss_gcd(&x, &y)?));
    }
    if pa.is_zero() && pb.is_zero() {
        return Ok(Expr::int(0));
    }
    let g = poly_gcd(&pa, &pb, ctx)?;
    let g = match content_mode(&pa, &pb) {
        Content::Integer => {
            let c = rat_gcd(&rat_content(&pa), &rat_content(&pb));
            g.scale(&Number::real(c))
        }
        Content::Monic => monic(&g),
        Content::Numbers(a, b) => Poly::constant(Number::real(rat_gcd(&a, &b))),
    };
    from_poly(&g, &gens, ctx)
}

/// lcm of two expressions.
pub fn lcm_expr(a: &Expr, b: &Expr, ctx: &Context) -> R<Expr> {
    let mut gens = Gens::new();
    let pa = to_poly(a, &mut gens, ctx)?;
    let pb = to_poly(b, &mut gens, ctx)?;
    if let Some((x, y)) = complex_constants(&pa, &pb) {
        if x.is_zero() || y.is_zero() {
            return Ok(Expr::int(0));
        }
        let g = gauss_gcd(&x, &y)?;
        let l = x
            .mul(&y)
            .checked_div(&g)
            .ok_or_else(|| invalid("Division by zero."))?;
        return Ok(Expr::num(first_quadrant(l)));
    }
    if pa.is_zero() || pb.is_zero() {
        return Ok(Expr::int(0));
    }
    let (na, nb) = (normalize(&pa), normalize(&pb));
    let g = poly_gcd(&na, &nb, ctx)?;
    let prod = na.mul(&nb, ctx)?;
    let q = prod
        .div_exact(&g, ctx)?
        .ok_or_else(|| invalid("Internal error: gcd does not divide."))?;
    let l = match content_mode(&pa, &pb) {
        Content::Integer => {
            normalize(&q).scale(&Number::real(rat_lcm(&rat_content(&pa), &rat_content(&pb))))
        }
        Content::Monic => monic(&q),
        Content::Numbers(a, b) => Poly::constant(Number::real(rat_lcm(&a, &b))),
    };
    from_poly(&l, &gens, ctx)
}

// ---------------------------------------------------------------- rational normal form

/// `e = num/den` over shared generators (denominators are not generators).
fn to_ratfunc(e: &Expr, gens: &mut Gens, ctx: &Context, depth: usize) -> R<(Poly, Poly)> {
    if depth > ctx.limits.max_depth {
        return Err(SymError::TooDeep {
            limit: ctx.limits.max_depth,
        });
    }
    ctx.check_cancel()?;
    match e.node() {
        Node::Num(n) if n.is_real() => {
            let (p, q) = rat_parts(&n.re);
            Ok((
                Poly::constant(Number::from_ibig(p)),
                Poly::constant(Number::from_ibig(IBig::from(q))),
            ))
        }
        Node::Num(n) => {
            // (a/b) + (c/d)i -> numerator over lcm(b, d)
            let (b, d) = (n.re.denominator().clone(), n.im.denominator().clone());
            let g: UBig = (&b).gcd(&d);
            let l = Number::from_ibig(IBig::from(&b * &d / g));
            Ok((Poly::constant(n.mul(&l)), Poly::constant(l)))
        }
        Node::Add(v) => {
            let (mut n, mut d) = (Poly::zero(), Poly::one());
            for t in v {
                let (n2, d2) = to_ratfunc(t, gens, ctx, depth + 1)?;
                let g = poly_gcd(&d, &d2, ctx)?;
                let d2g = d2.div_exact(&g, ctx)?.unwrap_or_else(|| d2.clone());
                let dg = d.div_exact(&g, ctx)?.unwrap_or_else(|| d.clone());
                n = n.mul(&d2g, ctx)?.add(&n2.mul(&dg, ctx)?);
                d = d.mul(&d2g, ctx)?;
            }
            Ok((n, d))
        }
        Node::Mul(v) => {
            let (mut n, mut d) = (Poly::one(), Poly::one());
            for f in v {
                let (n2, d2) = to_ratfunc(f, gens, ctx, depth + 1)?;
                n = n.mul(&n2, ctx)?;
                d = d.mul(&d2, ctx)?;
            }
            Ok((n, d))
        }
        Node::Pow(b, x) => {
            if let Some(k) = small_int(x) {
                let (n, d) = to_ratfunc(b, gens, ctx, depth + 1)?;
                let m = k.unsigned_abs();
                let (n, d) = (n.pow(m, ctx)?, d.pow(m, ctx)?);
                return Ok(if k >= 0 { (n, d) } else { (d, n) });
            }
            if let Some(xn) = x.as_number()
                && xn.is_negative()
            {
                let g = try_pow(b, &Expr::num(xn.neg()), &ctx.limits)?;
                return Ok((Poly::one(), Poly::generator(gens.id(&g), 1)));
            }
            Ok((Poly::generator(gens.id(e), 1), Poly::one()))
        }
        _ => Ok((Poly::generator(gens.id(e), 1), Poly::one())),
    }
}

/// Cancelled numerator and denominator with integer coefficients, denominator leading coefficient > 0.
fn rational_normal(e: &Expr, gens: &mut Gens, ctx: &Context) -> R<(Poly, Poly)> {
    let (n, d) = to_ratfunc(e, gens, ctx, 0)?;
    if d.is_zero() {
        return Err(invalid("Division by zero."));
    }
    let g = poly_gcd(&n, &d, ctx)?;
    let mut n = n.div_exact(&g, ctx)?.unwrap_or(n);
    let mut d = d.div_exact(&g, ctx)?.unwrap_or(d);
    if n.all_real() && d.all_real() {
        // clear denominators, then remove the common integer content
        let cn = rat_content(&n);
        let cd = rat_content(&d);
        let mut l = UBig::ONE;
        for c in n.terms.values().chain(d.terms.values()) {
            let den = c.re.denominator().clone();
            let gd: UBig = (&l).gcd(&den);
            l = &l * &den / gd;
        }
        let scale = Number::real(RBig::from(IBig::from(l.clone())));
        n = n.scale(&scale);
        d = d.scale(&scale);
        let c = rat_gcd(
            &(cn * RBig::from(IBig::from(l.clone()))),
            &(cd * RBig::from(IBig::from(l))),
        );
        if let Some(r) = Number::real(c).recip() {
            n = n.scale(&r);
            d = d.scale(&r);
        }
    }
    if let Some((_, lc)) = d.lead()
        && lc.is_negative()
    {
        n = n.neg();
        d = d.neg();
    }
    Ok((n, d))
}

/// `[n, d] = numden(e)` for one element.
pub fn numden_expr(e: &Expr, ctx: &Context) -> R<(Expr, Expr)> {
    let mut gens = Gens::new();
    let (n, d) = rational_normal(e, &mut gens, ctx)?;
    Ok((from_poly(&n, &gens, ctx)?, from_poly(&d, &gens, ctx)?))
}

/// Factor bases of `e` (Mul factors and integer-power bases, one level into a sum).
fn candidate_bases(e: &Expr) -> Vec<Expr> {
    let mut out: Vec<Expr> = Vec::new();
    let mut push = |f: &Expr| {
        let b = match f.node() {
            Node::Pow(b, x) if small_int(x).is_some() => b.clone(),
            _ => f.clone(),
        };
        if matches!(b.node(), Node::Add(_) | Node::Sym(_)) && !out.contains(&b) {
            out.push(b);
        }
    };
    let terms: Vec<Expr> = match e.node() {
        Node::Add(v) => v.clone(),
        _ => vec![e.clone()],
    };
    for t in &terms {
        match t.node() {
            Node::Mul(v) => v.iter().for_each(&mut push),
            _ => push(t),
        }
    }
    out
}

/// `p` as `prod(base^k) * rest` for the candidate bases that divide it.
fn refactor(p: &Poly, bases: &[(Expr, Poly)], gens: &Gens, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    if p.is_zero() {
        return Ok(Expr::int(0));
    }
    let mut rest = p.clone();
    let mut f = Vec::new();
    for (b, bp) in bases {
        let mut k = 0i64;
        while let Some(q) = rest.div_exact(bp, ctx)? {
            rest = q;
            k += 1;
            if rest.is_constant() {
                break;
            }
        }
        if k > 0 {
            f.push(try_pow(b, &Expr::int(k), lim)?);
        }
    }
    f.push(from_poly(&rest, gens, ctx)?);
    try_mul_all(&f, lim)
}

/// simplifyFraction for one element; without `expand` the factors of the input are kept.
pub fn simplify_fraction(e: &Expr, expand: bool, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let mut gens = Gens::new();
    let (n, d) = rational_normal(e, &mut gens, ctx)?;
    let (ne, de) = if expand {
        (from_poly(&n, &gens, ctx)?, from_poly(&d, &gens, ctx)?)
    } else {
        let mut bases = Vec::new();
        for b in candidate_bases(e) {
            let before = gens.list.len();
            let bp = to_poly(&b, &mut gens, ctx)?;
            if gens.list.len() == before && !bp.is_constant() {
                bases.push((b, bp));
            }
        }
        (
            refactor(&n, &bases, &gens, ctx)?,
            refactor(&d, &bases, &gens, ctx)?,
        )
    };
    if de.is_one() {
        return Ok(ne);
    }
    try_div(&ne, &de, lim)
}

// ---------------------------------------------------------------- expand

#[derive(Clone, Copy, Debug, Default)]
pub struct ExpandOpts {
    pub arithmetic_only: bool,
    pub ignore_analytic: bool,
}

/// Max integer multiple expanded in sin(n*x) / cos(n*x) / tan(n*x).
const MAX_TRIG_MULTIPLE: i64 = 64;

pub fn expand_expr(e: &Expr, o: ExpandOpts, ctx: &Context) -> R<Expr> {
    expand_rec(e, o, ctx, 0)
}

fn poly_expand(e: &Expr, ctx: &Context) -> R<Expr> {
    let mut gens = Gens::new();
    let p = to_poly(e, &mut gens, ctx)?;
    from_poly(&p, &gens, ctx)
}

fn has_add(e: &Expr) -> bool {
    match e.node() {
        Node::Add(_) => true,
        Node::Mul(v) => v.iter().any(has_add),
        Node::Pow(b, x) => small_int(x).is_some_and(|n| n > 0) && has_add(b),
        _ => false,
    }
}

fn expand_rec(e: &Expr, o: ExpandOpts, ctx: &Context, depth: usize) -> R<Expr> {
    let lim = &ctx.limits;
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    ctx.check_cancel()?;
    let sub = |x: &Expr| expand_rec(x, o, ctx, depth + 1);
    match e.node() {
        Node::Add(v) => {
            let t: Vec<Expr> = v.iter().map(sub).collect::<R<_>>()?;
            try_add_all(&t, lim)
        }
        Node::Mul(v) => {
            let f: Vec<Expr> = v.iter().map(sub).collect::<R<_>>()?;
            let m = try_mul_all(&f, lim)?;
            if has_add(&m) {
                poly_expand(&m, ctx)
            } else {
                Ok(m)
            }
        }
        Node::Pow(b, x) => {
            let b2 = sub(b)?;
            let x2 = sub(x)?;
            match small_int(&x2) {
                Some(n) if n >= 2 && has_add(&b2) => poly_expand(&try_pow(&b2, &x2, lim)?, ctx),
                Some(n) if n < 0 && n != i64::MIN && has_add(&b2) => {
                    let d = poly_expand(&try_pow(&b2, &Expr::int(-n), lim)?, ctx)?;
                    try_pow(&d, &Expr::int(-1), lim)
                }
                _ => {
                    // exp(a + b)^n stays; x^(a + b) = x^a*x^b only for exp (rules below)
                    try_pow(&b2, &x2, lim)
                }
            }
        }
        Node::Fn(f, args) => {
            let a: Vec<Expr> = args.iter().map(sub).collect::<R<_>>()?;
            if o.arithmetic_only || a.len() != 1 {
                return Ok(Expr::func(f.clone(), a));
            }
            let r = func_rule(f, &a[0], o, ctx, depth)?;
            match r {
                Some(r) => Ok(r),
                None => rebuild_fn(f, &a[0], lim),
            }
        }
        Node::Rel(op, l, r) => Ok(Expr::rel(*op, &sub(l)?, &sub(r)?)),
        Node::Logic(op, v) => {
            let t: Vec<Expr> = v.iter().map(sub).collect::<R<_>>()?;
            Ok(Expr::logic(*op, t))
        }
        _ => Ok(e.clone()),
    }
}

fn rebuild_fn(f: &Func, x: &Expr, lim: &Limits) -> R<Expr> {
    match f {
        Func::Sin | Func::Cos | Func::Tan | Func::Cot | Func::Sec | Func::Csc => {
            elem::trig(f.clone(), x, lim)
        }
        Func::Sinh | Func::Cosh | Func::Tanh => elem::hyp(f.clone(), x, lim),
        Func::Exp => elem::exp(x, lim),
        Func::Log => elem::log(x, lim),
        _ => Ok(Expr::func(f.clone(), vec![x.clone()])),
    }
}

fn sin_of(x: &Expr, lim: &Limits) -> R<Expr> {
    elem::trig(Func::Sin, x, lim)
}
fn cos_of(x: &Expr, lim: &Limits) -> R<Expr> {
    elem::trig(Func::Cos, x, lim)
}

/// Chebyshev polynomial coefficients (ascending) of T_n (kind 1) or U_n (kind 2).
fn chebyshev(n: usize, kind2: bool) -> Vec<IBig> {
    let mut a: Vec<IBig> = vec![IBig::ONE];
    let mut b: Vec<IBig> = if kind2 {
        vec![IBig::ZERO, IBig::from(2)]
    } else {
        vec![IBig::ZERO, IBig::ONE]
    };
    if n == 0 {
        return a;
    }
    for _ in 1..n {
        let mut c = vec![IBig::ZERO; b.len() + 1];
        for (k, v) in b.iter().enumerate() {
            c[k + 1] += IBig::from(2) * v;
        }
        for (k, v) in a.iter().enumerate() {
            c[k] -= v;
        }
        a = b;
        b = c;
    }
    b
}

fn poly_in(coef: &[IBig], g: &Expr, lim: &Limits) -> R<Expr> {
    let mut t = Vec::new();
    for (k, c) in coef.iter().enumerate() {
        if *c != IBig::ZERO {
            t.push(try_mul_all(
                &[
                    Expr::num(Number::from_ibig(c.clone())),
                    try_pow(g, &Expr::int(k as i64), lim)?,
                ],
                lim,
            )?);
        }
    }
    try_add_all(&t, lim)
}

fn func_rule(f: &Func, x: &Expr, o: ExpandOpts, ctx: &Context, depth: usize) -> R<Option<Expr>> {
    let lim = &ctx.limits;
    let again = |e: &Expr| expand_rec(e, o, ctx, depth + 1);
    match f {
        Func::Sin | Func::Cos | Func::Sinh | Func::Cosh | Func::Tan => {
            if let Node::Add(v) = x.node() {
                let a = &v[0];
                let rest = try_add_all(&v[1..], lim)?;
                let e = match f {
                    Func::Sin => {
                        let p = try_mul_all(&[sin_of(a, lim)?, cos_of(&rest, lim)?], lim)?;
                        let q = try_mul_all(&[cos_of(a, lim)?, sin_of(&rest, lim)?], lim)?;
                        try_add_all(&[p, q], lim)?
                    }
                    Func::Cos => {
                        let p = try_mul_all(&[cos_of(a, lim)?, cos_of(&rest, lim)?], lim)?;
                        let q = try_mul_all(
                            &[Expr::int(-1), sin_of(a, lim)?, sin_of(&rest, lim)?],
                            lim,
                        )?;
                        try_add_all(&[p, q], lim)?
                    }
                    Func::Sinh | Func::Cosh => {
                        let sh = |y: &Expr| elem::hyp(Func::Sinh, y, lim);
                        let ch = |y: &Expr| elem::hyp(Func::Cosh, y, lim);
                        let (p, q) = if *f == Func::Sinh {
                            (
                                try_mul_all(&[sh(a)?, ch(&rest)?], lim)?,
                                try_mul_all(&[ch(a)?, sh(&rest)?], lim)?,
                            )
                        } else {
                            (
                                try_mul_all(&[ch(a)?, ch(&rest)?], lim)?,
                                try_mul_all(&[sh(a)?, sh(&rest)?], lim)?,
                            )
                        };
                        try_add_all(&[p, q], lim)?
                    }
                    _ => {
                        let ta = again(&elem::trig(Func::Tan, a, lim)?)?;
                        let tb = again(&elem::trig(Func::Tan, &rest, lim)?)?;
                        // A pole of one part: tan(a + pi/2) = -1/tan(a); two poles stay.
                        let pole = |t: &Expr| t.inf_sign().is_some() || t.is_nan();
                        match (pole(&ta), pole(&tb)) {
                            (true, true) => return Ok(None),
                            (true, false) => {
                                return Ok(Some(try_div(&Expr::int(-1), &tb, lim)?));
                            }
                            (false, true) => {
                                return Ok(Some(try_div(&Expr::int(-1), &ta, lim)?));
                            }
                            (false, false) => {}
                        }
                        let num = try_add_all(&[ta.clone(), tb.clone()], lim)?;
                        let den = try_add_all(
                            &[Expr::int(1), try_mul_all(&[Expr::int(-1), ta, tb], lim)?],
                            lim,
                        )?;
                        return Ok(Some(try_div(&num, &poly_expand(&den, ctx)?, lim)?));
                    }
                };
                return Ok(Some(again(&e)?));
            }
            let (c, rest) = split_coeff(x);
            let n = Expr::num(c.clone());
            if let Some(n) = small_int(&n)
                && n.unsigned_abs() >= 2
                && n.unsigned_abs() <= MAX_TRIG_MULTIPLE as u64
                && matches!(f, Func::Sin | Func::Cos | Func::Tan)
            {
                let k = n.unsigned_abs() as usize;
                let sign = if n < 0 { -1 } else { 1 };
                let s = sin_of(&rest, lim)?;
                let cc = cos_of(&rest, lim)?;
                let e = match f {
                    Func::Cos => poly_in(&chebyshev(k, false), &cc, lim)?,
                    Func::Sin => try_mul_all(
                        &[
                            Expr::int(sign),
                            s,
                            poly_in(&chebyshev(k - 1, true), &cc, lim)?,
                        ],
                        lim,
                    )?,
                    _ => {
                        // tan(k*x) = sin(k*x)/cos(k*x) written in tan(x): Im/Re of (1 + i*t)^k
                        let t = elem::trig(Func::Tan, &rest, lim)?;
                        let mut num = Vec::new();
                        let mut den = Vec::new();
                        let mut binom = IBig::ONE;
                        for j in 0..=k {
                            let term = try_mul_all(
                                &[
                                    Expr::num(Number::from_ibig(binom.clone())),
                                    try_pow(&t, &Expr::int(j as i64), lim)?,
                                ],
                                lim,
                            )?;
                            let sgn = if (j / 2) % 2 == 0 { 1 } else { -1 };
                            let term = try_mul_all(&[Expr::int(sgn), term], lim)?;
                            if j % 2 == 0 {
                                den.push(term)
                            } else {
                                num.push(term)
                            }
                            binom = binom * IBig::from(k - j) / IBig::from(j + 1);
                        }
                        let num = try_mul_all(&[Expr::int(sign), try_add_all(&num, lim)?], lim)?;
                        return Ok(Some(try_div(&num, &try_add_all(&den, lim)?, lim)?));
                    }
                };
                return Ok(Some(again(&e)?));
            }
            Ok(None)
        }
        Func::Exp => {
            if let Node::Add(v) = x.node() {
                let f: Vec<Expr> = v.iter().map(|t| elem::exp(t, lim)).collect::<R<_>>()?;
                return Ok(Some(try_mul_all(&f, lim)?));
            }
            Ok(None)
        }
        Func::Log if o.ignore_analytic => match x.node() {
            Node::Mul(v) => {
                let t: Vec<Expr> = v
                    .iter()
                    .map(|y| again(&elem::log(y, lim)?))
                    .collect::<R<_>>()?;
                Ok(Some(try_add_all(&t, lim)?))
            }
            Node::Pow(b, e) => {
                let l = again(&elem::log(b, lim)?)?;
                Ok(Some(try_mul_all(&[e.clone(), l], lim)?))
            }
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

// ---------------------------------------------------------------- variables

fn free_symbols(e: &Expr, out: &mut Vec<Expr>) {
    let mut stack = vec![e.clone()];
    while let Some(x) = stack.pop() {
        match x.node() {
            Node::Sym(_) => {
                if !out.contains(&x) {
                    out.push(x.clone());
                }
            }
            n => stack.extend(n.children().cloned()),
        }
    }
}

fn contains(e: &Expr, target: &Expr) -> bool {
    let mut stack = vec![e.clone()];
    while let Some(x) = stack.pop() {
        if x == *target {
            return true;
        }
        stack.extend(x.node().children().cloned());
    }
    false
}

/// All symbols, sorted by name.
fn symvar_all(es: &[Expr]) -> Vec<Expr> {
    let mut v = Vec::new();
    for e in es {
        free_symbols(e, &mut v);
    }
    v.sort_by_key(sym_name);
    v
}

fn sym_name(e: &Expr) -> String {
    match e.node() {
        Node::Sym(s) => s.to_string(),
        _ => String::new(),
    }
}

/// MATLAB symvar(s, 1): the symbol closest to x (ties: the later letter).
fn default_var(es: &[Expr]) -> Option<Expr> {
    let v = symvar_all(es);
    v.into_iter().min_by_key(|e| {
        let n = sym_name(e);
        let c = n.chars().next().unwrap_or('x') as i64;
        let d = (c - 'x' as i64).abs();
        (d, if c >= 'x' as i64 { 0 } else { 1 }, n)
    })
}

// ---------------------------------------------------------------- coefficient grouping

/// Group `p` (expanded through generators) by the exponents of `vars`: monomial -> coefficient Expr.
fn group_by(e: &Expr, vars: &[Expr], ctx: &Context) -> R<(BTreeMap<Vec<u32>, Expr>, bool)> {
    let mut gens = Gens::with(vars);
    let nv = vars.len();
    if gens.list.len() != nv {
        return Err(invalid("Variables must be distinct."));
    }
    let p = to_poly(e, &mut gens, ctx)?;
    let mut groups: BTreeMap<Vec<u32>, Poly> = BTreeMap::new();
    for (m, c) in &p.terms {
        let key: Vec<u32> = (0..nv).map(|k| exp_of(m, k)).collect();
        let mut rest = m.clone();
        for x in rest.iter_mut().take(nv) {
            *x = 0;
        }
        trim(&mut rest);
        groups.entry(key).or_default().terms.insert(rest, c.clone());
    }
    let mut out = BTreeMap::new();
    let mut polynomial = true;
    for (k, q) in groups {
        let c = from_poly(&q, &gens, ctx)?;
        if vars.iter().any(|v| contains(&c, v)) {
            polynomial = false;
        }
        out.insert(k, c);
    }
    Ok((out, polynomial))
}

fn monomial(vars: &[Expr], k: &[u32], lim: &Limits) -> R<Expr> {
    let mut f = Vec::new();
    for (v, &e) in vars.iter().zip(k) {
        if e > 0 {
            f.push(try_pow(v, &Expr::int(e as i64), lim)?);
        }
    }
    try_mul_all(&f, lim)
}

// ---------------------------------------------------------------- builtins

fn nargs(args: &[Arg], min: usize, max: usize) -> R<()> {
    if args.len() < min {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > max {
        return Err(invalid("Too many input arguments."));
    }
    Ok(())
}

fn text(a: &Arg) -> Option<&str> {
    match a {
        Arg::Text(t) => Some(t),
        _ => None,
    }
}

fn truthy(a: &Arg, ctx: &Context) -> R<bool> {
    match a {
        Arg::Logical { data, .. } if data.len() == 1 => Ok(data[0]),
        Arg::Double { re, .. } if re.len() == 1 => Ok(re[0] != 0.0),
        Arg::Sym(s) if s.is_scalar() => {
            let e = &s.data[0];
            if let Node::Bool(b) = e.node() {
                return Ok(*b);
            }
            Ok(!e.is_zero())
        }
        _ => {
            let _ = ctx;
            Err(invalid("Option value must be true or false."))
        }
    }
}

/// Positional arguments and `(option name, value)` pairs.
type Split<'a> = (&'a [Arg], Vec<(String, bool)>);

/// Split trailing name/value options from positional arguments.
fn split_opts<'a>(args: &'a [Arg], names: &[&str], ctx: &Context) -> R<Split<'a>> {
    let pos = args
        .iter()
        .position(|a| matches!(a, Arg::Text(_)))
        .unwrap_or(args.len());
    let mut opts = Vec::new();
    let mut k = pos;
    while k < args.len() {
        let name = text(&args[k]).ok_or_else(|| invalid("Option names must be text."))?;
        let Some(n) = names.iter().find(|n| n.eq_ignore_ascii_case(name)) else {
            return Err(invalid(&format!("Invalid option '{name}'.")));
        };
        let v = args
            .get(k + 1)
            .ok_or_else(|| invalid(&format!("Option '{n}' needs a value.")))?;
        opts.push((n.to_string(), truthy(v, ctx)?));
        k += 2;
    }
    Ok((&args[..pos], opts))
}

fn sym_out(a: SymArray) -> Vec<Out> {
    vec![Arg::Sym(a)]
}

pub fn expand_fn(args: &[Arg], ctx: &Context) -> R<Vec<Out>> {
    let (pos, opts) = split_opts(args, &["ArithmeticOnly", "IgnoreAnalyticConstraints"], ctx)?;
    nargs(pos, 1, 1)?;
    let mut o = ExpandOpts::default();
    for (n, v) in opts {
        if n == "ArithmeticOnly" {
            o.arithmetic_only = v;
        } else {
            o.ignore_analytic = v;
        }
    }
    let a = to_sym(&pos[0], ctx)?;
    Ok(sym_out(a.map(|e| expand_expr(e, o, ctx))?))
}

/// Variables argument: a sym scalar or vector of symbols / function calls.
fn vars_arg(a: &Arg, ctx: &Context) -> R<Vec<Expr>> {
    let s = to_sym(a, ctx)?;
    for e in s.data.iter() {
        if matches!(e.node(), Node::Num(_) | Node::Add(_) | Node::Mul(_)) {
            return Err(invalid(
                "Variables must be symbolic variables or function calls.",
            ));
        }
    }
    // Repeated variables count once: collect(x + y, [x x]) is collect(x + y, x).
    let mut out: Vec<Expr> = Vec::with_capacity(s.numel());
    for e in s.data.iter() {
        if !out.contains(e) {
            out.push(e.clone());
        }
    }
    Ok(out)
}

pub fn collect_fn(args: &[Arg], ctx: &Context) -> R<Vec<Out>> {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let given = match args.get(1) {
        Some(v) => Some(vars_arg(v, ctx)?),
        None => None,
    };
    let lim = &ctx.limits;
    Ok(sym_out(a.map(|e| {
        let vars = match &given {
            Some(v) => v.clone(),
            None => match default_var(std::slice::from_ref(e)) {
                Some(v) => vec![v],
                None => return expand_expr(e, ExpandOpts::default(), ctx),
            },
        };
        let (groups, _) = group_by(e, &vars, ctx)?;
        let mut terms = Vec::new();
        for (k, c) in groups.iter().rev() {
            terms.push(try_mul_all(&[c.clone(), monomial(&vars, k, lim)?], lim)?);
        }
        try_add_all(&terms, lim)
    })?))
}

pub fn coeffs_fn(args: &[Arg], nargout: usize, ctx: &Context) -> R<Vec<Out>> {
    let mut all = false;
    let mut pos: Vec<&Arg> = Vec::new();
    for a in args {
        match text(a) {
            Some(t) if t.eq_ignore_ascii_case("all") => all = true,
            Some(t) => return Err(invalid(&format!("Invalid option '{t}'."))),
            None => pos.push(a),
        }
    }
    if pos.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    if pos.len() > 2 {
        return Err(invalid("Too many input arguments."));
    }
    let p = to_sym(pos[0], ctx)?;
    if !p.is_scalar() {
        return Err(invalid("Input must be a scalar polynomial."));
    }
    let e = &p.data[0];
    let vars = match pos.get(1) {
        Some(v) => vars_arg(v, ctx)?,
        None => symvar_all(std::slice::from_ref(e)),
    };
    let lim = &ctx.limits;
    let (groups, polynomial) = group_by(e, &vars, ctx)?;
    if !polynomial {
        return Err(invalid(
            "Unable to compute coefficients: input must be a polynomial in the specified variables.",
        ));
    }
    if all && vars.len() > 1 {
        // One dimension per variable, highest degree first: c(i, j, ...) is the coefficient of
        // vars(1)^(d1 - i + 1) * vars(2)^(d2 - j + 1) * ... (MATLAB coeffs 'All' doc example).
        let degs: Vec<u32> = (0..vars.len())
            .map(|j| groups.keys().map(|k| exp_of(k, j)).max().unwrap_or(0))
            .collect();
        let dims: Vec<usize> = degs.iter().map(|&d| d as usize + 1).collect();
        let n = dims
            .iter()
            .try_fold(1usize, |a, &b| a.checked_mul(b))
            .filter(|&n| n <= lim.max_nodes)
            .ok_or(SymError::TooManyNodes {
                limit: lim.max_nodes,
            })?;
        let mut c = Vec::with_capacity(n);
        let mut t = Vec::with_capacity(n);
        for lin in 0..n {
            ctx.check_cancel()?;
            let mut r = lin;
            let key: Vec<u32> = dims
                .iter()
                .zip(&degs)
                .map(|(&d, &top)| {
                    let i = r % d;
                    r /= d;
                    top - i as u32
                })
                .collect();
            c.push(groups.get(&key).cloned().unwrap_or_else(|| Expr::int(0)));
            t.push(monomial(&vars, &key, lim)?);
        }
        let mut out = vec![Arg::Sym(SymArray::from_vec(c, &dims)?)];
        if nargout >= 2 {
            out.push(Arg::Sym(SymArray::from_vec(t, &dims)?));
        }
        return Ok(out);
    }
    let (c, t) = if all {
        let deg = groups
            .keys()
            .map(|k| k.first().copied().unwrap_or(0))
            .max()
            .unwrap_or(0);
        let mut c = Vec::new();
        let mut t = Vec::new();
        for d in (0..=deg).rev() {
            ctx.check_cancel()?;
            let key: Vec<u32> = if vars.is_empty() { vec![] } else { vec![d] };
            c.push(groups.get(&key).cloned().unwrap_or_else(|| Expr::int(0)));
            t.push(monomial(&vars, &key, lim)?);
        }
        (c, t)
    } else {
        let mut c: Vec<Expr> = groups.values().cloned().collect();
        let mut t: Vec<Expr> = groups
            .keys()
            .map(|k| monomial(&vars, k, lim))
            .collect::<R<_>>()?;
        if nargout >= 2 {
            c.reverse();
            t.reverse();
        }
        (c, t)
    };
    let row = |v: Vec<Expr>| {
        if v.is_empty() {
            SymArray::empty(1, 0)
        } else {
            SymArray::row(v)
        }
    };
    let mut out = vec![Arg::Sym(row(c))];
    if nargout >= 2 {
        out.push(Arg::Sym(row(t)));
    }
    Ok(out)
}

pub fn numden_fn(args: &[Arg], nargout: usize, ctx: &Context) -> R<Vec<Out>> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    let mut n = Vec::with_capacity(a.numel());
    let mut d = Vec::with_capacity(a.numel());
    for e in a.data.iter() {
        ctx.check_cancel()?;
        let (x, y) = numden_expr(e, ctx)?;
        n.push(x);
        d.push(y);
    }
    let mut out = vec![Arg::Sym(SymArray::from_vec(n, &a.dims)?)];
    if nargout >= 2 {
        out.push(Arg::Sym(SymArray::from_vec(d, &a.dims)?));
    }
    Ok(out)
}

fn horner_expr(e: &Expr, vars: &[Expr], ctx: &Context, depth: usize) -> R<Expr> {
    let lim = &ctx.limits;
    let Some(v) = vars.first() else {
        return Ok(e.clone());
    };
    if depth > lim.max_depth {
        return Err(SymError::TooDeep {
            limit: lim.max_depth,
        });
    }
    let (groups, polynomial) = group_by(e, std::slice::from_ref(v), ctx)?;
    if !polynomial {
        return Ok(e.clone());
    }
    let deg = groups.keys().map(|k| k[0]).max().unwrap_or(0);
    let coef = |d: u32| -> R<Expr> {
        match groups.get(&vec![d]) {
            Some(c) => horner_expr(c, &vars[1..], ctx, depth + 1),
            None => Ok(Expr::int(0)),
        }
    };
    let mut acc = coef(deg)?;
    for d in (0..deg).rev() {
        ctx.check_cancel()?;
        acc = try_add_all(&[try_mul_all(&[v.clone(), acc], lim)?, coef(d)?], lim)?;
    }
    Ok(acc)
}

pub fn horner_fn(args: &[Arg], ctx: &Context) -> R<Vec<Out>> {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let given = match args.get(1) {
        Some(v) => Some(vars_arg(v, ctx)?),
        None => None,
    };
    Ok(sym_out(a.map(|e| {
        let vars = match &given {
            Some(v) => v.clone(),
            None => default_var(std::slice::from_ref(e)).into_iter().collect(),
        };
        horner_expr(e, &vars, ctx, 0)
    })?))
}

pub fn sym2poly_fn(args: &[Arg], ctx: &Context) -> R<Vec<Out>> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    if !a.is_scalar() {
        return Err(invalid("Input must be a scalar polynomial."));
    }
    let e = &a.data[0];
    let vars = symvar_all(std::slice::from_ref(e));
    if vars.len() > 1 {
        return Err(invalid("Input has more than one symbolic variable."));
    }
    let not_poly = || invalid("Not a polynomial.");
    let (groups, polynomial) = group_by(e, &vars, ctx)?;
    if !polynomial {
        return Err(not_poly());
    }
    let deg = groups
        .keys()
        .map(|k| k.first().copied().unwrap_or(0))
        .max()
        .unwrap_or(0);
    let mut re = Vec::new();
    let mut im = Vec::new();
    for d in (0..=deg).rev() {
        let key: Vec<u32> = if vars.is_empty() { vec![] } else { vec![d] };
        let c = groups.get(&key).cloned().unwrap_or_else(|| Expr::int(0));
        if !array::is_constant_expr(&c) {
            return Err(not_poly());
        }
        let (r, i) = crate::convert::to_complex(&c, &ctx.limits).map_err(|_| not_poly())?;
        re.push(r);
        im.push(i);
    }
    let im = if im.iter().any(|&v| v != 0.0) {
        Some(im)
    } else {
        None
    };
    Ok(vec![Arg::Double {
        dims: vec![1, re.len()],
        re,
        im,
    }])
}

pub fn poly2sym_fn(args: &[Arg], ctx: &Context) -> R<Vec<Out>> {
    nargs(args, 1, 2)?;
    let c = to_sym(&args[0], ctx)?;
    if c.dims.len() > 2 || (c.rows() > 1 && c.cols() > 1) {
        return Err(invalid("Coefficients must be a vector."));
    }
    let v = match args.get(1) {
        Some(a) => {
            let s = to_sym(a, ctx)?;
            if !s.is_scalar() {
                return Err(invalid("Variable must be a scalar."));
            }
            s.data[0].clone()
        }
        None => Expr::sym("x"),
    };
    let lim = &ctx.limits;
    let n = c.numel();
    let mut terms = Vec::with_capacity(n);
    for (k, ck) in c.data.iter().enumerate() {
        ctx.check_cancel()?;
        let p = (n - 1 - k) as i64;
        terms.push(try_mul_all(
            &[ck.clone(), try_pow(&v, &Expr::int(p), lim)?],
            lim,
        )?);
    }
    Ok(sym_out(SymArray::scalar(try_add_all(&terms, lim)?)))
}

pub fn polynomial_degree_fn(args: &[Arg], ctx: &Context) -> R<Vec<Out>> {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let given = match args.get(1) {
        Some(v) => Some(vars_arg(v, ctx)?),
        None => None,
    };
    let mut re = Vec::with_capacity(a.numel());
    for e in a.data.iter() {
        let vars = match &given {
            Some(v) => v.clone(),
            None => symvar_all(std::slice::from_ref(e)),
        };
        let (groups, polynomial) = group_by(e, &vars, ctx)?;
        if !polynomial {
            return Err(invalid(
                "Input must be a polynomial in the specified variables.",
            ));
        }
        let d = groups
            .keys()
            .map(|k| k.iter().map(|&x| x as u64).sum::<u64>())
            .max()
            .unwrap_or(0);
        re.push(d as f64);
    }
    Ok(vec![Arg::Double {
        dims: a.dims.clone(),
        re,
        im: None,
    }])
}

pub fn gcd_lcm_fn(is_gcd: bool, args: &[Arg], nargout: usize, ctx: &Context) -> R<Vec<Out>> {
    nargs(args, 1, usize::MAX)?;
    if nargout > 1 {
        return Err(invalid(
            "gcd and lcm with more than one output (Bezout coefficients) are not supported yet.",
        ));
    }
    let pair = |x: &Expr, y: &Expr| {
        if is_gcd {
            gcd_expr(x, y, ctx)
        } else {
            lcm_expr(x, y, ctx)
        }
    };
    let mut acc = to_sym(&args[0], ctx)?;
    if args.len() == 1 {
        // gcd(A): one value for all elements of A
        let Some(first) = acc.data.first().cloned() else {
            return Ok(sym_out(SymArray::empty(0, 0)));
        };
        let mut g = pair(&first, &first)?;
        for e in acc.data.iter().skip(1) {
            ctx.check_cancel()?;
            g = pair(&g, e)?;
        }
        return Ok(sym_out(SymArray::scalar(g)));
    }
    for a in &args[1..] {
        let b = to_sym(a, ctx)?;
        if acc.numel() != 1 && b.numel() != 1 && acc.dims != b.dims {
            return Err(invalid(
                "Input arguments must be scalars or arrays of the same size.",
            ));
        }
        acc = array::zip_with(&acc, &b, Some(&ctx.cancel), pair)?;
    }
    Ok(sym_out(acc))
}

pub fn simplify_fraction_fn(args: &[Arg], ctx: &Context) -> R<Vec<Out>> {
    let (pos, opts) = split_opts(args, &["Expand"], ctx)?;
    nargs(pos, 1, 1)?;
    let expand = opts.iter().any(|(_, v)| *v);
    let a = to_sym(&pos[0], ctx)?;
    Ok(sym_out(a.map(|e| simplify_fraction(e, expand, ctx))?))
}
