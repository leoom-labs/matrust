//! s2 stage 3: `solve` for systems of equations and `vpasolve`.
//!
//! Systems: linear systems go through a1's fraction-free elimination (`linalg::echelon`): unique
//! solutions, parametric ones (free unknowns become parameters `z`, `z1`, ... with
//! 'ReturnConditions', stay themselves otherwise) and inconsistent systems (empty). Polynomial
//! systems with rational coefficients go through a lex Groebner basis (Buchberger, normal pair
//! selection, coprime-leading-monomial criterion), then back-substitution from the last unknown
//! with s1's univariate solver; every candidate is checked numerically in the remaining basis
//! polynomials. Other systems are solved by substitution (one equation solved for one unknown,
//! the value substituted into the rest); when no equation can be solved the doc's warning
//! "Unable to find explicit solution. For options, see help." is raised and the result is empty.
//!
//! vpasolve: polynomial equations give all roots at `digits()` precision (rootof.rs numeric
//! roots: Durand-Kerner start polished at the working precision), filtered by a search range;
//! other equations use damped Newton from the start point (default 0, range midpoint, random
//! points with 'Random'); systems use multivariate damped Newton with the Jacobian from diff.rs,
//! polynomial systems all solutions of the exact solver evaluated numerically.

use dashu_int::ops::BitTest;
use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::array::SymArray;
use crate::eval::Context;
use crate::expr::{Expr, LogicOp, Node, RelOp, try_add_all, try_mul_all, try_pow, try_sub};
use crate::funcs::{Arg, Out, to_sym};
use crate::num::Number;
use crate::poly::{ExpandOpts, expand_expr, numden_expr, simplify_fraction};
use crate::ratfun::{coeffs_in, has_sym, symbol_name};
use crate::solve::{SolveOpts, solve_expr};
use crate::subs::{subs_map, symvar_n};
use crate::{SymError, convert};

type R<T> = Result<T, SymError>;
/// Coefficient matrix and right-hand side of a linear system.
type Linear = (Vec<Vec<Expr>>, Vec<Expr>);
/// Complex values of a numeric argument with its rows and columns.
type Complexes = (Vec<(f64, f64)>, usize, usize);

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

/// The doc's warning when no explicit solution is found.
pub const NO_EXPLICIT: &str = "Unable to find explicit solution. For options, see help.";

/// Most solutions kept from one system.
const MAX_SOLUTIONS: usize = 512;
/// Most polynomials in a Groebner basis computation.
const MAX_BASIS: usize = 400;
/// Most S-polynomial reductions in one Groebner basis computation.
const MAX_PAIRS: usize = 20_000;
/// Most terms of one polynomial during Groebner reduction.
const MAX_TERMS: usize = 20_000;
/// Largest substitution depth (one level per unknown).
const MAX_UNKNOWNS: usize = 64;

// ---------------------------------------------------------------- helpers

/// `lhs - rhs` of an equation, the expression itself otherwise.
fn equation_expr(e: &Expr, ctx: &Context) -> R<Expr> {
    match e.node() {
        Node::Rel(RelOp::Eq, a, b) => try_sub(a, b, &ctx.limits),
        Node::Rel(..) => Err(invalid(
            "Inequalities in systems of equations are not supported yet.",
        )),
        Node::Bool(true) => Ok(Expr::int(0)),
        Node::Bool(false) => Ok(Expr::int(1)),
        _ => Ok(e.clone()),
    }
}

fn tidy(e: &Expr, ctx: &Context) -> R<Expr> {
    if e.as_number().is_some() || matches!(e.node(), Node::Sym(_) | Node::Const(_)) {
        return Ok(e.clone());
    }
    simplify_fraction(e, false, ctx)
}

fn has_any(e: &Expr, vars: &[String]) -> bool {
    vars.iter().any(|v| has_sym(e, v))
}

/// `e` with its root objects replaced by their values at `digits` (`None`: no value).
fn with_root_values(e: &Expr, digits: u32, ctx: &Context) -> Option<Expr> {
    let objs = crate::rootof::root_objects(e);
    if objs.is_empty() {
        return Some(e.clone());
    }
    let bits = crate::rootof::bits_for_digits(digits);
    let mut pairs = Vec::with_capacity(objs.len());
    for r in objs {
        let v = crate::rootof::root_value(&r, bits, ctx).ok()??;
        pairs.push((r, Expr::num(v)));
    }
    subs_map(e, &pairs).ok()
}

/// `vpa` at `digits` with root objects evaluated first.
fn vpa_value(e: &Expr, digits: u32, ctx: &Context) -> R<Expr> {
    match with_root_values(e, digits, ctx) {
        Some(v) => crate::float::vpa_expr(&v, digits, ctx),
        None => Ok(e.clone()),
    }
}

/// Numeric value at 30 digits when `e` has no free symbol.
fn numeric(e: &Expr, ctx: &Context) -> Option<(f64, f64)> {
    let v = vpa_value(e, 30, ctx).ok()?;
    v.as_number()?;
    convert::to_complex(&v, &ctx.limits).ok()
}

/// `Some(true)` when `e` is zero (exactly for exact numbers, below 1e-12 for floats and
/// irrational constants), `Some(false)` when clearly not, `None` when symbolic.
fn numerically_zero(e: &Expr, ctx: &Context) -> Option<bool> {
    if e.is_zero() {
        return Some(true);
    }
    if let Some(n) = e.as_number().filter(|n| n.float.is_none()) {
        return Some(n.is_zero());
    }
    let (re, im) = numeric(e, ctx)?;
    if !re.is_finite() || !im.is_finite() {
        return Some(false);
    }
    Some(re.hypot(im) < 1e-12)
}

fn and_cond(a: &Expr, b: &Expr) -> Expr {
    match (a.node(), b.node()) {
        (Node::Bool(true), _) => b.clone(),
        (_, Node::Bool(true)) => a.clone(),
        _ => Expr::logic(LogicOp::And, vec![a.clone(), b.clone()]),
    }
}

/// A fresh integer parameter name `k`, `k1`, ... not in `avoid`.
fn fresh_k(avoid: &mut Vec<String>) -> Expr {
    let mut n = 0;
    loop {
        let name = if n == 0 {
            "k".to_string()
        } else {
            format!("k{n}")
        };
        if !avoid.contains(&name) {
            avoid.push(name.clone());
            return Expr::sym(&name);
        }
        n += 1;
    }
}

/// A fresh parameter name `z`, `z1`, ... not in `avoid`.
fn fresh_param(avoid: &mut Vec<String>) -> Expr {
    let mut n = 0;
    loop {
        let name = if n == 0 {
            "z".to_string()
        } else {
            format!("z{n}")
        };
        if !avoid.contains(&name) {
            avoid.push(name.clone());
            return Expr::sym(&name);
        }
        n += 1;
    }
}

fn all_symbols(es: &[Expr]) -> Vec<String> {
    let mut out: Vec<String> = es
        .iter()
        .flat_map(crate::assume::symbols)
        .map(|s| s.to_string())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// One solution of a system: values aligned with the unknowns (`None` = free) and a condition.
#[derive(Clone, Debug)]
struct SysSol {
    vals: Vec<Option<Expr>>,
    cond: Expr,
}

/// All solutions of a system.
#[derive(Clone, Debug, Default)]
pub struct SystemSolution {
    /// `sols[k][j]`: value of unknown `j` in solution `k`.
    pub sols: Vec<Vec<Expr>>,
    pub conds: Vec<Expr>,
    pub params: Vec<Expr>,
}

// ---------------------------------------------------------------- linear systems

/// `Some(A, b)` with `A*x = b` when every equation is linear in the unknowns.
fn linear_parts(fs: &[Expr], vars: &[String], ctx: &Context) -> R<Option<Linear>> {
    let zero: Vec<(Expr, Expr)> = vars.iter().map(|v| (Expr::sym(v), Expr::int(0))).collect();
    let mut a = Vec::with_capacity(fs.len());
    let mut b = Vec::with_capacity(fs.len());
    for f in fs {
        ctx.check_cancel()?;
        let mut row = Vec::with_capacity(vars.len());
        for v in vars {
            let d = tidy(&crate::diff::derivative(f, v, ctx)?, ctx)?;
            if has_any(&d, vars) {
                return Ok(None);
            }
            row.push(d);
        }
        let c = tidy(&subs_map(f, &zero)?, ctx)?;
        if has_any(&c, vars) {
            return Ok(None);
        }
        a.push(row);
        b.push(tidy(&crate::expr::neg(&c), ctx)?);
    }
    Ok(Some((a, b)))
}

fn solve_linear(a: Vec<Vec<Expr>>, b: Vec<Expr>, n: usize, ctx: &Context) -> R<Vec<SysSol>> {
    let rows: Vec<Vec<Expr>> = a
        .into_iter()
        .zip(b)
        .map(|(mut r, bi)| {
            r.push(bi);
            r
        })
        .collect();
    let e = crate::linalg::echelon(rows, ctx)?;
    if e.pivots.iter().any(|&c| c >= n) {
        return Ok(Vec::new());
    }
    let mut vals: Vec<Option<Expr>> = vec![None; n];
    let free: Vec<usize> = (0..n).filter(|c| !e.pivots.contains(c)).collect();
    for (r, &pc) in e.pivots.iter().enumerate() {
        let mut terms = vec![e.rows[r][n].clone()];
        for &j in &free {
            let c = &e.rows[r][j];
            if !c.is_zero() {
                terms.push(crate::expr::neg(&try_mul_all(
                    &[c.clone(), Expr::sym(&format!("\u{1}{j}"))],
                    &ctx.limits,
                )?));
            }
        }
        vals[pc] = Some(tidy(&try_add_all(&terms, &ctx.limits)?, ctx)?);
    }
    Ok(vec![SysSol {
        vals,
        cond: Expr::boolean(true),
    }])
}

// ---------------------------------------------------------------- Groebner bases over Q

/// Sparse multivariate polynomial over Q, terms sorted lex descending, no zero coefficient.
#[derive(Clone, Debug, PartialEq)]
struct MPoly {
    terms: Vec<(Vec<u32>, RBig)>,
}

impl MPoly {
    fn is_zero(&self) -> bool {
        self.terms.is_empty()
    }
    fn lm(&self) -> &[u32] {
        &self.terms[0].0
    }
    fn normalize(mut terms: Vec<(Vec<u32>, RBig)>) -> MPoly {
        terms.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out: Vec<(Vec<u32>, RBig)> = Vec::with_capacity(terms.len());
        for (m, c) in terms {
            match out.last_mut() {
                Some((lm, lc)) if *lm == m => *lc = &*lc + &c,
                _ => out.push((m, c)),
            }
        }
        out.retain(|(_, c)| *c != RBig::ZERO);
        MPoly { terms: out }
    }
    fn monic(mut self) -> MPoly {
        if let Some((_, lc)) = self.terms.first() {
            let inv = RBig::ONE / lc;
            for t in self.terms.iter_mut() {
                t.1 = &t.1 * &inv;
            }
        }
        self
    }
    /// `self - c * x^m * g` (exponent overflow: size-limit error).
    fn sub_scaled(&self, c: &RBig, m: &[u32], g: &MPoly) -> R<MPoly> {
        let mut terms = self.terms.clone();
        for (gm, gc) in &g.terms {
            let mm: Vec<u32> = gm
                .iter()
                .zip(m)
                .map(|(a, b)| a.checked_add(*b).ok_or_else(groebner_too_large))
                .collect::<R<_>>()?;
            terms.push((mm, -(c * gc)));
        }
        Ok(MPoly::normalize(terms))
    }
}

fn groebner_too_large() -> SymError {
    invalid("Groebner basis computation exceeds the size limit.")
}

fn divides(a: &[u32], b: &[u32]) -> bool {
    a.iter().zip(b).all(|(x, y)| x <= y)
}

fn lcm_mono(a: &[u32], b: &[u32]) -> Vec<u32> {
    a.iter().zip(b).map(|(x, y)| *x.max(y)).collect()
}

fn coprime(a: &[u32], b: &[u32]) -> bool {
    a.iter().zip(b).all(|(x, y)| *x == 0 || *y == 0)
}

/// Polynomial in `vars` with rational coefficients, `None` otherwise.
fn to_mpoly(e: &Expr, vars: &[String], ctx: &Context) -> R<Option<MPoly>> {
    let ex = expand_expr(e, ExpandOpts::default(), ctx)?;
    let terms: Vec<Expr> = match ex.node() {
        Node::Add(ts) => ts.to_vec(),
        _ => vec![ex.clone()],
    };
    let n = vars.len();
    let mut out = Vec::with_capacity(terms.len());
    for t in terms {
        let factors: Vec<Expr> = match t.node() {
            Node::Mul(fs) => fs.to_vec(),
            _ => vec![t.clone()],
        };
        let mut mono = vec![0u32; n];
        let mut coef = RBig::ONE;
        for f in factors {
            match f.node() {
                Node::Num(num) => {
                    if num.im != RBig::ZERO || num.float.is_some() {
                        return Ok(None);
                    }
                    coef = &coef * &num.re;
                }
                Node::Sym(s) => match vars.iter().position(|v| **v == **s) {
                    Some(k) => mono[k] = mono[k].checked_add(1).ok_or_else(groebner_too_large)?,
                    None => return Ok(None),
                },
                Node::Pow(b, p) => {
                    let Some(k) = symbol_name(b).and_then(|s| vars.iter().position(|v| *v == s))
                    else {
                        return Ok(None);
                    };
                    let Some(pn) = p.as_number() else {
                        return Ok(None);
                    };
                    let Some(pi) = pn.to_ibig() else {
                        return Ok(None);
                    };
                    let Ok(pu) = u32::try_from(pi) else {
                        return Ok(None);
                    };
                    mono[k] = mono[k].checked_add(pu).ok_or_else(groebner_too_large)?;
                }
                _ => return Ok(None),
            }
        }
        out.push((mono, coef));
    }
    Ok(Some(MPoly::normalize(out)))
}

fn from_mpoly(p: &MPoly, vars: &[String], ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let mut terms = Vec::with_capacity(p.terms.len());
    for (m, c) in &p.terms {
        let mut fs = vec![Expr::num(Number::real(c.clone()))];
        for (k, &e) in m.iter().enumerate() {
            if e > 0 {
                fs.push(try_pow(&Expr::sym(&vars[k]), &Expr::int(e as i64), lim)?);
            }
        }
        terms.push(try_mul_all(&fs, lim)?);
    }
    if terms.is_empty() {
        return Ok(Expr::int(0));
    }
    try_add_all(&terms, lim)
}

fn check_size(p: &MPoly, ctx: &Context) -> R<()> {
    if p.terms.len() > MAX_TERMS {
        return Err(SymError::TooManyNodes {
            limit: ctx.limits.max_nodes,
        });
    }
    let lim = ctx.limits.max_bits;
    for (_, c) in &p.terms {
        let bits = c.numerator().bit_len() + c.denominator().bit_len();
        if bits > lim {
            return Err(SymError::NumberTooLarge { limit_bits: lim });
        }
    }
    Ok(())
}

/// Full reduction of `f` by `g` (remainder of multivariate division).
fn reduce(f: &MPoly, g: &[MPoly], ctx: &Context) -> R<MPoly> {
    let mut p = f.clone();
    let mut rem: Vec<(Vec<u32>, RBig)> = Vec::new();
    let mut steps = 0usize;
    while !p.is_zero() {
        steps += 1;
        if steps.is_multiple_of(64) {
            ctx.check_cancel()?;
            check_size(&p, ctx)?;
        }
        let (lm, lc) = p.terms[0].clone();
        match g.iter().find(|q| divides(q.lm(), &lm)) {
            Some(q) => {
                let m: Vec<u32> = lm.iter().zip(q.lm()).map(|(a, b)| a - b).collect();
                let c = &lc / &q.terms[0].1;
                p = p.sub_scaled(&c, &m, q)?;
            }
            None => {
                rem.push((lm, lc));
                p.terms.remove(0);
            }
        }
    }
    Ok(MPoly::normalize(rem))
}

fn spoly(f: &MPoly, g: &MPoly) -> R<MPoly> {
    let l = lcm_mono(f.lm(), g.lm());
    let mf: Vec<u32> = l.iter().zip(f.lm()).map(|(a, b)| a - b).collect();
    let mg: Vec<u32> = l.iter().zip(g.lm()).map(|(a, b)| a - b).collect();
    let cf = RBig::ONE / &f.terms[0].1;
    let cg = RBig::ONE / &g.terms[0].1;
    let zero = MPoly { terms: Vec::new() };
    let a = zero.sub_scaled(&-cf, &mf, f)?;
    a.sub_scaled(&cg, &mg, g)
}

/// All pairs `(i, j)`, `i < j < n`, of the initial basis; the basis size limit is checked
/// before anything is allocated.
fn initial_pairs(n: usize) -> R<Vec<(usize, usize)>> {
    if n > MAX_BASIS {
        return Err(groebner_too_large());
    }
    let mut pairs = Vec::with_capacity(n * n.saturating_sub(1) / 2);
    for j in 0..n {
        for i in 0..j {
            pairs.push((i, j));
        }
    }
    Ok(pairs)
}

// Port of SymPy polys/groebnertools.py `_buchberger` (BSD-3-Clause, see notices/SYMPY-LICENSE.txt): normal selection, coprime criterion, interreduction.
/// Reduced lex Groebner basis of `fs` (variables in the order of the exponent vectors).
fn groebner(fs: Vec<MPoly>, ctx: &Context) -> R<Vec<MPoly>> {
    let mut g: Vec<MPoly> = fs
        .into_iter()
        .filter(|p| !p.is_zero())
        .map(MPoly::monic)
        .collect();
    let mut pairs = initial_pairs(g.len())?;
    let mut done = 0usize;
    while !pairs.is_empty() {
        ctx.check_cancel()?;
        done += 1;
        if done > MAX_PAIRS || g.len() > MAX_BASIS {
            return Err(groebner_too_large());
        }
        // normal selection: smallest lcm (total degree, then lex)
        let best = (0..pairs.len())
            .min_by(|&a, &b| {
                let la = lcm_mono(g[pairs[a].0].lm(), g[pairs[a].1].lm());
                let lb = lcm_mono(g[pairs[b].0].lm(), g[pairs[b].1].lm());
                let da: u64 = la.iter().map(|&e| u64::from(e)).sum();
                let db: u64 = lb.iter().map(|&e| u64::from(e)).sum();
                da.cmp(&db).then(la.cmp(&lb))
            })
            .unwrap_or(0);
        let (i, j) = pairs.swap_remove(best);
        if coprime(g[i].lm(), g[j].lm()) {
            continue;
        }
        let s = spoly(&g[i], &g[j])?;
        let r = reduce(&s, &g, ctx)?;
        if r.is_zero() {
            continue;
        }
        let r = r.monic();
        check_size(&r, ctx)?;
        let k = g.len();
        g.push(r);
        for i in 0..k {
            pairs.push((i, k));
        }
    }
    // minimal basis: drop polynomials whose leading monomial another one divides
    let mut keep: Vec<MPoly> = Vec::new();
    for (k, p) in g.iter().enumerate() {
        let redundant = g
            .iter()
            .enumerate()
            .any(|(j, q)| j != k && divides(q.lm(), p.lm()) && (q.lm() != p.lm() || j < k));
        if !redundant {
            keep.push(p.clone());
        }
    }
    // interreduce
    let mut out = Vec::with_capacity(keep.len());
    for k in 0..keep.len() {
        let others: Vec<MPoly> = keep
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != k)
            .map(|(_, q)| q.clone())
            .collect();
        let lead = MPoly {
            terms: vec![keep[k].terms[0].clone()],
        };
        let tail = MPoly {
            terms: keep[k].terms[1..].to_vec(),
        };
        let rt = reduce(&tail, &others, ctx)?;
        let mut t = lead.terms;
        t.extend(rt.terms);
        out.push(MPoly::normalize(t).monic());
    }
    out.sort_by(|a, b| b.lm().cmp(a.lm()));
    Ok(out)
}

/// Back-substitution through a lex Groebner basis, from the last unknown to the first.
fn solve_groebner(
    basis: &[MPoly],
    vars: &[String],
    opts: &SolveOpts,
    ctx: &Context,
) -> R<Option<Vec<SysSol>>> {
    let n = vars.len();
    if basis
        .iter()
        .any(|p| p.terms.len() == 1 && p.lm().iter().all(|&e| e == 0))
    {
        return Ok(Some(Vec::new()));
    }
    let exprs: Vec<(usize, Expr)> = basis
        .iter()
        .map(|p| {
            let first = p.lm().iter().position(|&e| e > 0).unwrap_or(n);
            Ok((first, from_mpoly(p, vars, ctx)?))
        })
        .collect::<R<_>>()?;
    let mut partial: Vec<Vec<Option<Expr>>> = vec![vec![None; n]];
    let mut sub_opts = opts.clone();
    sub_opts.return_conditions = false;
    sub_opts.principal = false;
    sub_opts.max_degree = opts.max_degree.max(2);
    for k in (0..n).rev() {
        let mut next: Vec<Vec<Option<Expr>>> = Vec::new();
        for sol in &partial {
            solve_groebner_step(&exprs, vars, k, sol, &sub_opts, ctx, &mut next, 0)?;
        }
        partial = next;
    }
    Ok(Some(
        partial
            .into_iter()
            .map(|vals| SysSol {
                vals,
                cond: Expr::boolean(true),
            })
            .collect(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn solve_groebner_step(
    exprs: &[(usize, Expr)],
    vars: &[String],
    k: usize,
    sol: &[Option<Expr>],
    sub_opts: &SolveOpts,
    ctx: &Context,
    next: &mut Vec<Vec<Option<Expr>>>,
    depth: usize,
) -> R<()> {
    ctx.check_cancel()?;
    let n = vars.len();
    let pairs: Vec<(Expr, Expr)> = (k + 1..n)
        .filter_map(|j| sol[j].as_ref().map(|v| (Expr::sym(&vars[j]), v.clone())))
        .collect();
    let free_indices: Vec<usize> = (k + 1..n).filter(|&j| sol[j].is_none()).collect();
    let free_names: Vec<String> = free_indices.iter().map(|&j| vars[j].clone()).collect();
    let mut gs: Vec<Expr> = Vec::new();
    for (first, e) in exprs {
        if *first != k {
            continue;
        }
        let g = tidy(&subs_map(e, &pairs)?, ctx)?;
        let g = trim_leading(&g, &vars[k], ctx)?;
        if !g.is_zero() {
            gs.push(g);
        }
    }
    if gs.is_empty() {
        let s = sol.to_vec();
        if !next.contains(&s) {
            next.push(s);
        }
        return Ok(());
    }
    // Check if any equation lost vars[k] after substitution.
    if let Some(const_g) = gs.iter().find(|g| !has_sym(g, &vars[k])) {
        if !has_any(const_g, &free_names) {
            return Ok(());
        }
        if depth < n
            && let Some((&j_f, v_f)) = free_indices
                .iter()
                .zip(&free_names)
                .find(|(_, fnm)| has_sym(const_g, fnm))
        {
            let (froots, _, _) = solve_expr(const_g, v_f, sub_opts, ctx)?;
            for fr in froots {
                let mut s = sol.to_vec();
                let sub = [(Expr::sym(v_f), fr.clone())];
                for v in s.iter_mut().skip(k + 1).flatten() {
                    *v = tidy(&subs_map(v, &sub)?, ctx)?;
                }
                s[j_f] = Some(fr);
                solve_groebner_step(exprs, vars, k, &s, sub_opts, ctx, next, depth + 1)?;
            }
        }
        return Ok(());
    }
    // Prefer equations whose leading coeff in vars[k] is free of remaining free unknowns, then lowest degree.
    gs.sort_by_key(|g| match coeffs_in(g, &vars[k], ctx).ok().flatten() {
        Some(c) => {
            let lc_free = c
                .last()
                .is_some_and(|lc| free_names.iter().any(|fnm| has_sym(lc, fnm)));
            (lc_free, c.len())
        }
        None => (true, usize::MAX),
    });
    let g0_lc = coeffs_in(&gs[0], &vars[k], ctx)
        .ok()
        .flatten()
        .and_then(|c| c.last().cloned());
    let (roots, _, _) = solve_expr(&gs[0], &vars[k], sub_opts, ctx)?;
    for r in roots {
        let mut pending: Vec<Expr> = Vec::new();
        let mut bad = false;
        for g in &gs[1..] {
            let Ok(v) = subs_map(g, &[(Expr::sym(&vars[k]), r.clone())]) else {
                bad = true;
                break;
            };
            let v = tidy(&v, ctx)?;
            if v.is_zero() || numerically_zero(&v, ctx) == Some(true) {
                continue;
            }
            if !has_any(&v, &free_names) {
                if numerically_zero(&v, ctx) == Some(false) {
                    bad = true;
                    break;
                }
                continue;
            }
            pending.push(v);
        }
        if bad {
            continue;
        }
        if pending.is_empty() {
            let mut s = sol.to_vec();
            s[k] = Some(r);
            if !next.contains(&s) {
                next.push(s);
                if next.len() > MAX_SOLUTIONS {
                    return Err(invalid("Too many solutions."));
                }
            }
        } else if !free_names.is_empty() {
            let fsols: Vec<Vec<Expr>> = if free_names.len() == 1 && pending.len() == 1 {
                solve_expr(&pending[0], &free_names[0], sub_opts, ctx)?
                    .0
                    .into_iter()
                    .map(|v| vec![v])
                    .collect()
            } else {
                match solve_system_expr(&pending, &free_names, sub_opts, ctx)? {
                    Some(sys) => sys.sols,
                    None => Vec::new(),
                }
            };
            for fvals in fsols {
                if fvals.len() != free_names.len() {
                    continue;
                }
                let fpairs: Vec<(Expr, Expr)> = free_names
                    .iter()
                    .zip(&fvals)
                    .map(|(fnm, fv)| (Expr::sym(fnm), fv.clone()))
                    .collect();
                let Ok(r_sub) = subs_map(&r, &fpairs).and_then(|e| tidy(&e, ctx)) else {
                    continue;
                };
                if r_sub.is_nan() || r_sub.inf_sign().is_some() {
                    continue;
                }
                let mut s = sol.to_vec();
                for v in s.iter_mut().skip(k + 1).flatten() {
                    *v = tidy(&subs_map(v, &fpairs)?, ctx)?;
                }
                s[k] = Some(r_sub);
                for (&idx, fv) in free_indices.iter().zip(&fvals) {
                    s[idx] = (*fv != Expr::sym(&vars[idx])).then(|| fv.clone());
                }
                if !next.contains(&s) {
                    next.push(s);
                    if next.len() > MAX_SOLUTIONS {
                        return Err(invalid("Too many solutions."));
                    }
                }
            }
        }
    }
    // Degenerate branch where the leading coeff of gs[0] vanishes on free unknowns.
    if depth < n
        && let Some(lc) = g0_lc
        && let Some((&j_f, v_f)) = free_indices
            .iter()
            .zip(&free_names)
            .find(|(_, fnm)| has_sym(&lc, fnm))
    {
        let (froots, _, _) = solve_expr(&lc, v_f, sub_opts, ctx)?;
        for fr in froots {
            let mut s = sol.to_vec();
            let sub = [(Expr::sym(v_f), fr.clone())];
            for v in s.iter_mut().skip(k + 1).flatten() {
                *v = tidy(&subs_map(v, &sub)?, ctx)?;
            }
            s[j_f] = Some(fr);
            solve_groebner_step(exprs, vars, k, &s, sub_opts, ctx, next, depth + 1)?;
        }
    }
    Ok(())
}

/// Drops leading coefficients in `x` that vanish numerically (radical substitutions).
fn trim_leading(g: &Expr, x: &str, ctx: &Context) -> R<Expr> {
    let Some(mut c) = coeffs_in(g, x, ctx)? else {
        return Ok(g.clone());
    };
    let mut trimmed = false;
    while c.len() > 1 {
        let last = &c[c.len() - 1];
        if !has_sym(last, x) && numerically_zero(last, ctx) == Some(true) {
            c.pop();
            trimmed = true;
        } else {
            break;
        }
    }
    if !trimmed {
        return Ok(g.clone());
    }
    if c.len() == 1 && numerically_zero(&c[0], ctx) == Some(true) {
        return Ok(Expr::int(0));
    }
    let xs = Expr::sym(x);
    crate::ratfun::kx_expr(&c, &xs, ctx)
}

// ---------------------------------------------------------------- substitution

fn subst_solve(
    fs: &[Expr],
    vars: &[String],
    opts: &SolveOpts,
    ctx: &Context,
    depth: usize,
    avoid: &[String],
    params: &mut Vec<Expr>,
) -> R<Option<Vec<SysSol>>> {
    let n = vars.len();
    if depth > MAX_UNKNOWNS {
        return Err(SymError::TooDeep {
            limit: MAX_UNKNOWNS,
        });
    }
    let mut eqs: Vec<Expr> = Vec::new();
    for f in fs {
        let t = tidy(f, ctx)?;
        if t.is_zero() {
            continue;
        }
        if !has_any(&t, vars) {
            if numerically_zero(&t, ctx) == Some(false) || t.as_number().is_some() {
                return Ok(Some(Vec::new()));
            }
            continue;
        }
        eqs.push(t);
    }
    if eqs.is_empty() {
        return Ok(Some(vec![SysSol {
            vals: vec![None; n],
            cond: Expr::boolean(true),
        }]));
    }
    // equations with the fewest unknowns first
    let mut order: Vec<(usize, Vec<usize>)> = eqs
        .iter()
        .enumerate()
        .map(|(i, e)| (i, (0..n).filter(|&j| has_sym(e, &vars[j])).collect()))
        .collect();
    order.sort_by_key(|(_, js)| js.len());
    let mut sub_opts = opts.clone();
    sub_opts.principal = false;
    let mut cands: Vec<(usize, usize, usize, usize)> = Vec::new();
    for (i, js) in &order {
        for &j in js {
            let d = crate::diff::derivative(&eqs[*i], &vars[j], ctx)?;
            let simple = usize::from(d.is_zero() || has_any(&d, vars));
            cands.push((js.len(), simple, *i, j));
        }
    }
    cands.sort();
    for &(nj, _, i, j) in &cands {
        let js_len = nj;
        {
            ctx.check_cancel()?;
            let first = solve_expr(&eqs[i], &vars[j], &sub_opts, ctx);
            let (mut vals, mut conds, ps) = match first {
                Ok(r) if !r.0.is_empty() => r,
                other => {
                    // substituted equations (sin(pi - y)) may need simplify before s1 solves them
                    let retry = crate::simplify::simplify_expr(&eqs[i], &Default::default(), ctx)
                        .ok()
                        .filter(|t| t != &eqs[i])
                        .and_then(|t| solve_expr(&t, &vars[j], &sub_opts, ctx).ok())
                        .filter(|r| !r.0.is_empty());
                    match (retry, other) {
                        (Some(r), _) => r,
                        (None, Ok(r)) => r,
                        (None, Err(_)) => continue,
                    }
                }
            };
            if vals.is_empty() {
                if js_len == 1 {
                    return Ok(Some(Vec::new()));
                }
                continue;
            }
            if vals.iter().any(|v| has_sym(v, &vars[j])) {
                continue;
            }
            // every one-equation solve names its integer parameters k, k1, ...: rename them
            // apart from the parameters taken so far and the system's symbols
            let mark = params.len();
            let mut taken: Vec<String> = avoid.to_vec();
            taken.extend(params.iter().filter_map(symbol_name));
            taken.extend(ps.iter().filter_map(symbol_name));
            let mut renames: Vec<(Expr, Expr)> = Vec::new();
            for p in &ps {
                let name = symbol_name(p).unwrap_or_default();
                let clash = avoid.contains(&name) || params.contains(p);
                let q = if clash {
                    fresh_k(&mut taken)
                } else {
                    p.clone()
                };
                if clash {
                    renames.push((p.clone(), q.clone()));
                }
                params.push(q);
            }
            if !renames.is_empty() {
                for v in vals.iter_mut() {
                    *v = subs_map(v, &renames)?;
                }
                for c in conds.iter_mut() {
                    *c = subs_map(c, &renames)?;
                }
            }
            let rest_vars: Vec<String> = vars
                .iter()
                .enumerate()
                .filter(|(k, _)| *k != j)
                .map(|(_, v)| v.clone())
                .collect();
            let mut out: Vec<SysSol> = Vec::new();
            let mut failed = false;
            for (v, c) in vals.iter().zip(conds) {
                let pair = [(Expr::sym(&vars[j]), v.clone())];
                let rest: Vec<Expr> = eqs
                    .iter()
                    .enumerate()
                    .filter(|(k, _)| *k != i)
                    .map(|(_, e)| subs_map(e, &pair))
                    .collect::<R<_>>()?;
                let Some(sub) =
                    subst_solve(&rest, &rest_vars, opts, ctx, depth + 1, avoid, params)?
                else {
                    failed = true;
                    break;
                };
                for s in sub {
                    let back: Vec<(Expr, Expr)> = rest_vars
                        .iter()
                        .zip(&s.vals)
                        .filter_map(|(name, val)| {
                            val.as_ref().map(|x| (Expr::sym(name), x.clone()))
                        })
                        .collect();
                    let vj = tidy(&subs_map(v, &back)?, ctx)?;
                    let mut full: Vec<Option<Expr>> = Vec::with_capacity(n);
                    let mut it = s.vals.into_iter();
                    for k in 0..n {
                        if k == j {
                            full.push(Some(vj.clone()));
                        } else {
                            full.push(it.next().flatten());
                        }
                    }
                    out.push(SysSol {
                        vals: full,
                        cond: and_cond(&c, &s.cond),
                    });
                    if out.len() > MAX_SOLUTIONS {
                        return Err(invalid("Too many solutions."));
                    }
                }
            }
            if failed {
                params.truncate(mark);
                continue;
            }
            return Ok(Some(out));
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------- system driver

/// Solutions of the system `eqns` (expressions = 0 or `==` equations) for `vars`.
/// `Ok(None)`: no explicit solution was found.
pub fn solve_system_expr(
    eqns: &[Expr],
    vars: &[String],
    opts: &SolveOpts,
    ctx: &Context,
) -> R<Option<SystemSolution>> {
    let n = vars.len();
    if n == 0 {
        return Ok(Some(SystemSolution::default()));
    }
    let mut fs: Vec<Expr> = Vec::with_capacity(eqns.len());
    let mut dens: Vec<Expr> = Vec::new();
    for e in eqns {
        let f = equation_expr(e, ctx)?;
        // poles of the equation as given: tidying cancels them ((x^2 - 2*x + 1)/(x - 1))
        for v in vars {
            for b in crate::solve::pole_bases(&f, v) {
                if !dens.contains(&b) {
                    dens.push(b);
                }
            }
        }
        let t = tidy(&f, ctx)?;
        let (num, den) = numden_expr(&t, ctx)?;
        if has_any(&den, vars) && !dens.contains(&den) {
            dens.push(den);
        }
        if !num.is_zero() {
            fs.push(num);
        }
    }
    let lin = linear_parts(&fs, vars, ctx)?;
    // integer parameters `k` of periodic families found by the one-equation solver
    let mut sub_params: Vec<Expr> = Vec::new();
    let raw: Option<Vec<SysSol>> = match lin {
        Some((a, b)) => Some(solve_linear(a, b, n, ctx)?),
        None => {
            let polys: Option<Vec<MPoly>> = fs
                .iter()
                .map(|f| to_mpoly(f, vars, ctx))
                .collect::<R<Vec<_>>>()?
                .into_iter()
                .collect();
            let mut res = None;
            if let Some(ps) = polys {
                match groebner(ps, ctx) {
                    Ok(basis) => res = solve_groebner(&basis, vars, opts, ctx)?,
                    Err(
                        e @ (SymError::Cancelled
                        | SymError::NumberTooLarge { .. }
                        | SymError::TooManyNodes { .. }),
                    ) => return Err(e),
                    Err(_) => {}
                }
            }
            match res {
                Some(r) => Some(r),
                None => {
                    let mut avoid = all_symbols(eqns);
                    avoid.extend(vars.iter().cloned());
                    subst_solve(&fs, vars, opts, ctx, 0, &avoid, &mut sub_params)?
                }
            }
        }
    };
    let Some(raw) = raw else {
        return Ok(None);
    };
    // free unknowns: parameters with ReturnConditions, the unknowns themselves otherwise
    let mut avoid: Vec<String> = all_symbols(eqns);
    avoid.extend(vars.iter().cloned());
    avoid.extend(sub_params.iter().filter_map(symbol_name));
    let mut params: Vec<Expr> = Vec::new();
    let mut out = SystemSolution::default();
    for s in raw {
        ctx.check_cancel()?;
        let mut fill: Vec<(Expr, Expr)> = Vec::new();
        let mut free_idx = 0usize;
        for (k, v) in s.vals.iter().enumerate() {
            if v.is_none() {
                let val = if opts.return_conditions {
                    free_idx += 1;
                    match params.get(free_idx - 1) {
                        Some(p) => p.clone(),
                        None => {
                            let p = fresh_param(&mut avoid);
                            params.push(p.clone());
                            p
                        }
                    }
                } else {
                    Expr::sym(&vars[k])
                };
                fill.push((Expr::sym(&format!("\u{1}{k}")), val.clone()));
                fill.push((Expr::sym(&vars[k]), val));
            }
        }
        let mut vals: Vec<Expr> = Vec::with_capacity(n);
        for (k, v) in s.vals.iter().enumerate() {
            let x = match v {
                Some(x) => {
                    let raw = match fill.is_empty() {
                        true => x.clone(),
                        false => tidy(&subs_map(x, &fill)?, ctx)?,
                    };
                    // a limit hit while beautifying keeps the plain value
                    match crate::solve::finish_value(&raw, ctx) {
                        Ok(v) => v,
                        Err(SymError::Cancelled) => return Err(SymError::Cancelled),
                        Err(_) => raw,
                    }
                }
                None => fill
                    .iter()
                    .find(|(name, _)| symbol_name(name).as_deref() == Some(vars[k].as_str()))
                    .map(|(_, val)| val.clone())
                    .unwrap_or_else(|| Expr::sym(&vars[k])),
            };
            vals.push(x);
        }
        // poles and spurious branches (numeric solutions only)
        let pairs: Vec<(Expr, Expr)> = vars
            .iter()
            .zip(&vals)
            .map(|(v, x)| (Expr::sym(v), x.clone()))
            .collect();
        let at_pole = dens.iter().any(|d| {
            subs_map(d, &pairs)
                .ok()
                .and_then(|v| numerically_zero(&v, ctx))
                == Some(true)
        });
        if at_pole {
            continue;
        }
        let spurious = fs.iter().any(|f| {
            subs_map(f, &pairs)
                .ok()
                .and_then(|v| numerically_zero(&v, ctx))
                == Some(false)
        });
        if spurious {
            continue;
        }
        // assumptions on the unknowns (s1's filter), every path
        if !opts.ignore_properties
            && vars
                .iter()
                .zip(&vals)
                .any(|(v, x)| *x != Expr::sym(v) && crate::solve::violates_assumptions(v, x, ctx))
        {
            continue;
        }
        if opts.real
            && vals
                .iter()
                .any(|x| numeric(x, ctx).is_some_and(|(_, im)| im.abs() > 1e-12))
        {
            continue;
        }
        if out.sols.contains(&vals) {
            continue;
        }
        out.sols.push(vals);
        out.conds.push(s.cond);
    }
    if opts.principal {
        out.sols.truncate(1);
        out.conds.truncate(1);
    }
    let mut all_params: Vec<Expr> = sub_params
        .into_iter()
        .filter(|k| {
            let n = symbol_name(k).unwrap_or_default();
            out.sols.iter().any(|s| s.iter().any(|v| has_sym(v, &n)))
        })
        .collect();
    all_params.extend(params);
    out.params = all_params;
    Ok(Some(out))
}

fn column(v: Vec<Expr>) -> R<SymArray> {
    if v.is_empty() {
        return Ok(SymArray::empty(0, 1));
    }
    let n = v.len();
    SymArray::from_vec(v, &[n, 1])
}

fn row(v: Vec<Expr>) -> R<SymArray> {
    if v.is_empty() {
        return Ok(SymArray::empty(1, 0));
    }
    let n = v.len();
    SymArray::from_vec(v, &[1, n])
}

/// Outputs per the doc: one output = struct with one field per unknown (plus `parameters` and
/// `conditions` with 'ReturnConditions'), else one column per unknown (rows aligned).
fn system_outputs(
    vars: &[String],
    cols: Vec<SymArray>,
    extra: Option<(SymArray, SymArray)>,
    nargout: usize,
) -> R<Vec<Out>> {
    let nv = vars.len();
    if nargout <= 1 && nv > 1 || (nargout <= 1 && extra.is_some()) {
        let mut fields: Vec<(String, Arg)> = vars
            .iter()
            .cloned()
            .zip(cols.into_iter().map(Arg::Sym))
            .collect();
        if let Some((p, c)) = extra {
            fields.push(("parameters".to_string(), Arg::Sym(p)));
            fields.push(("conditions".to_string(), Arg::Sym(c)));
        }
        return Ok(vec![Arg::Struct(fields)]);
    }
    let need = nv + if extra.is_some() { 2 } else { 0 };
    if nargout > need || (extra.is_some() && nargout > 1 && nargout != need) {
        return Err(invalid(
            "Number of output arguments must match the number of variables.",
        ));
    }
    let mut out: Vec<Out> = cols.into_iter().map(Arg::Sym).collect();
    if let Some((p, c)) = extra {
        out.push(Arg::Sym(p));
        out.push(Arg::Sym(c));
    }
    Ok(out)
}

/// The unknowns of a system: given, else the first `neq` names of `symvar`.
fn default_vars(eqns: &[Expr], neq: usize) -> R<Vec<String>> {
    let n = eqns.len();
    let s = SymArray::from_vec(eqns.to_vec(), &[1, n])?;
    Ok(symvar_n(&s, neq).iter().filter_map(symbol_name).collect())
}

/// `solve([eq1, eq2, ...], [x, y, ...], Name, Value)` (routed from `solve::solve_fn`).
pub fn solve_system_fn(
    eqns: Vec<Expr>,
    vars: Vec<String>,
    opts: &SolveOpts,
    nargout: usize,
    ctx: &mut Context,
) -> R<Vec<Out>> {
    let vars = if vars.is_empty() {
        default_vars(&eqns, eqns.len())?
    } else {
        vars
    };
    let res = solve_system_expr(&eqns, &vars, opts, ctx)?;
    let res = match res {
        Some(r) => r,
        None => {
            ctx.warnings.push(NO_EXPLICIT.to_string());
            SystemSolution::default()
        }
    };
    let nv = vars.len();
    let mut cols: Vec<SymArray> = Vec::with_capacity(nv);
    for k in 0..nv {
        cols.push(column(res.sols.iter().map(|s| s[k].clone()).collect())?);
    }
    let extra = match opts.return_conditions {
        true => Some((row(res.params)?, column(res.conds)?)),
        false => None,
    };
    system_outputs(&vars, cols, extra, nargout)
}

// ---------------------------------------------------------------- vpasolve

/// Search region of one unknown: a start point or a box `[a, b]` (complex corners).
#[derive(Clone, Copy, Debug)]
enum Init {
    Start((f64, f64)),
    Range((f64, f64), (f64, f64)),
}

impl Init {
    fn start(&self) -> (f64, f64) {
        match *self {
            Init::Start(s) => s,
            Init::Range(a, b) => (mid(a.0, b.0), mid(a.1, b.1)),
        }
    }
    fn contains(&self, z: (f64, f64)) -> bool {
        match *self {
            Init::Start(_) => true,
            Init::Range(a, b) => {
                let tol = 1e-12;
                let (lr, hr) = (a.0.min(b.0), a.0.max(b.0));
                let (li, hi) = (a.1.min(b.1), a.1.max(b.1));
                z.0 >= lr - tol * (1.0 + lr.abs())
                    && z.0 <= hr + tol * (1.0 + hr.abs())
                    && z.1 >= li - tol * (1.0 + li.abs())
                    && z.1 <= hi + tol * (1.0 + hi.abs())
            }
        }
    }
    fn random(&self, rng: &mut u64) -> (f64, f64) {
        let mut next = || {
            *rng ^= *rng << 13;
            *rng ^= *rng >> 7;
            *rng ^= *rng << 17;
            (*rng >> 11) as f64 / (1u64 << 53) as f64
        };
        match *self {
            Init::Start(_) => ((next() - 0.5) * 600.0, 0.0),
            Init::Range(a, b) => {
                let pick = |lo: f64, hi: f64, u: f64| {
                    let lo = if lo.is_finite() { lo } else { -300.0 };
                    let hi = if hi.is_finite() { hi } else { 300.0 };
                    lo + (hi - lo) * u
                };
                let (u, v) = (next(), next());
                (
                    pick(a.0.min(b.0), a.0.max(b.0), u),
                    pick(a.1.min(b.1), a.1.max(b.1), v),
                )
            }
        }
    }
}

fn mid(a: f64, b: f64) -> f64 {
    match (a.is_finite(), b.is_finite()) {
        (true, true) => (a + b) / 2.0,
        (true, false) => {
            if b > 0.0 {
                a + 1.0
            } else {
                a - 1.0
            }
        }
        (false, true) => {
            if a < 0.0 {
                b - 1.0
            } else {
                b + 1.0
            }
        }
        (false, false) => 0.0,
    }
}

fn arg_complex(a: &Arg, ctx: &Context) -> R<Complexes> {
    match a {
        Arg::Double { dims, re, im } => {
            let v: Vec<(f64, f64)> = re
                .iter()
                .enumerate()
                .map(|(k, r)| {
                    (
                        *r,
                        im.as_ref().and_then(|i| i.get(k).copied()).unwrap_or(0.0),
                    )
                })
                .collect();
            // trailing dimensions count as columns (an empty [2 2 0] array has no entries)
            let r = dims.first().copied().unwrap_or(1);
            let c = dims.iter().skip(1).product::<usize>();
            Ok((v, r, c))
        }
        _ => {
            let s = to_sym(a, ctx)?;
            let mut v = Vec::with_capacity(s.data.len());
            for e in s.data.iter() {
                v.push(convert::to_complex(e, &ctx.limits)?);
            }
            Ok((v, s.rows(), s.cols()))
        }
    }
}

/// Start points or ranges for `n` unknowns from `init_param`.
fn parse_init(a: &Arg, n: usize, ctx: &Context) -> R<Vec<Init>> {
    let (v, r, c) = arg_complex(a, ctx)?;
    let bad = || {
        invalid(
            "Initial guesses or search ranges must be a vector with one entry per variable or a matrix with two columns.",
        )
    };
    if v.is_empty() || r.checked_mul(c) != Some(v.len()) {
        return Err(bad());
    }
    if v.len() == 1 {
        return Ok(vec![Init::Start(v[0]); n]);
    }
    if c == 2 && r == n {
        // column-major: v[k] = a_k, v[n + k] = b_k
        return Ok((0..n)
            .map(|k| {
                if v[k] == v[n + k] {
                    Init::Start(v[k])
                } else {
                    Init::Range(v[k], v[n + k])
                }
            })
            .collect());
    }
    if v.len() == n && (r == 1 || c == 1) {
        return Ok(v.into_iter().map(Init::Start).collect());
    }
    if n == 1 && v.len() == 2 {
        return Ok(vec![Init::Range(v[0], v[1])]);
    }
    Err(bad())
}

fn float_expr(z: (f64, f64), wd: u32, ctx: &Context) -> R<Expr> {
    let re = convert::from_f64(z.0, convert::Flag::D, &ctx.limits)?;
    let im = convert::from_f64(z.1, convert::Flag::D, &ctx.limits)?;
    let e = crate::expr::try_add(
        &re,
        &crate::expr::try_mul(&im, &Expr::i(), &ctx.limits)?,
        &ctx.limits,
    )?;
    crate::float::vpa_expr(&e, wd, ctx)
}

fn abs_rbig(r: &RBig) -> RBig {
    if *r < RBig::ZERO { -r } else { r.clone() }
}

fn num_mag(n: &Number) -> RBig {
    abs_rbig(&n.re) + abs_rbig(&n.im)
}

fn pow10_neg(exp: u32) -> RBig {
    RBig::from_parts(IBig::ONE, UBig::from(10u8).pow(exp as usize))
}

fn vec_norm(v: &[Expr]) -> Option<RBig> {
    let mut acc = RBig::ZERO;
    for e in v {
        acc += num_mag(e.as_number()?);
    }
    Some(acc)
}

fn max_num_mag(v: &[Number]) -> RBig {
    v.iter().map(num_mag).max().unwrap_or(RBig::ZERO)
}

fn max_expr_mag(v: &[Expr]) -> RBig {
    v.iter()
        .filter_map(|e| e.as_number().map(num_mag))
        .max()
        .unwrap_or(RBig::ZERO)
}

/// Values of `fs` at the point `xs` at `wd` digits (`None`: not numeric).
fn eval_at(
    fs: &[Expr],
    vars: &[String],
    xs: &[Expr],
    wd: u32,
    ctx: &Context,
) -> R<Option<Vec<Expr>>> {
    let pairs: Vec<(Expr, Expr)> = vars
        .iter()
        .zip(xs)
        .map(|(v, x)| (Expr::sym(v), x.clone()))
        .collect();
    let mut out = Vec::with_capacity(fs.len());
    for f in fs {
        let v = match subs_map(f, &pairs) {
            Ok(v) => crate::float::vpa_expr(&v, wd, ctx)?,
            Err(_) => return Ok(None),
        };
        if v.as_number().is_none() {
            return Ok(None);
        }
        out.push(v);
    }
    Ok(Some(out))
}

/// Solves `j * d = f` with partial pivoting on numbers; `None` when singular.
fn lin_solve_num(mut j: Vec<Vec<Number>>, mut f: Vec<Number>) -> Option<Vec<Number>> {
    let n = f.len();
    for c in 0..n {
        let p = (c..n).max_by(|&a, &b| num_mag(&j[a][c]).cmp(&num_mag(&j[b][c])))?;
        if j[p][c].is_zero() {
            return None;
        }
        j.swap(c, p);
        f.swap(c, p);
        let inv = j[c][c].recip()?;
        for r in c + 1..n {
            let m = j[r][c].mul(&inv);
            if m.is_zero() {
                continue;
            }
            let (top, bottom) = j.split_at_mut(r);
            for (dst, src) in bottom[0][c..n].iter_mut().zip(&top[c][c..n]) {
                *dst = dst.sub(&m.mul(src));
            }
            let t = m.mul(&f[c]);
            f[r] = f[r].sub(&t);
        }
    }
    let mut x = vec![Number::zero(); n];
    for c in (0..n).rev() {
        let mut s = f[c].clone();
        for k in c + 1..n {
            s = s.sub(&j[c][k].mul(&x[k]));
        }
        x[c] = s.checked_div(&j[c][c])?;
    }
    Some(x)
}

/// Damped Newton for the square system `fs = 0` from `start`; the converged point at `wd`
/// digits or `None`.
fn newton(
    fs: &[Expr],
    jac: &[Vec<Expr>],
    vars: &[String],
    start: &[(f64, f64)],
    wd: u32,
    ctx: &Context,
) -> R<Option<Vec<Expr>>> {
    let n = vars.len();
    let mut x: Vec<Expr> = start
        .iter()
        .map(|z| float_expr(*z, wd, ctx))
        .collect::<R<_>>()?;
    let Some(mut fx) = eval_at(fs, vars, &x, wd, ctx)? else {
        return Ok(None);
    };
    let tol_exp = wd.saturating_sub(6).max(1);
    let tol = pow10_neg(tol_exp);
    let tol_loose = pow10_neg((tol_exp / 2).max(1));
    for _ in 0..200 {
        ctx.check_cancel()?;
        let Some(fn0) = vec_norm(&fx) else {
            return Ok(None);
        };
        if fn0 == RBig::ZERO {
            return Ok(Some(x));
        }
        let mut jv: Vec<Vec<Number>> = Vec::with_capacity(n);
        for row in jac {
            let Some(r) = eval_at(row, vars, &x, wd, ctx)? else {
                return Ok(None);
            };
            jv.push(r.iter().filter_map(|e| e.as_number().cloned()).collect());
        }
        let fv: Vec<Number> = fx.iter().filter_map(|e| e.as_number().cloned()).collect();
        let Some(step) = lin_solve_num(jv, fv) else {
            return Ok(None);
        };
        let mut lambda = Number::one();
        let half = Number::rational(1, 2).unwrap_or_else(Number::one);
        let mut accepted = None;
        for _ in 0..30 {
            let cand: Vec<Expr> = x
                .iter()
                .zip(&step)
                .map(|(xi, si)| {
                    let xn = xi.as_number().cloned().unwrap_or_else(Number::zero);
                    Expr::num(crate::float::round_number(xn.sub(&lambda.mul(si)), wd))
                })
                .collect();
            if let Some(fc) = eval_at(fs, vars, &cand, wd, ctx)?
                && let Some(fnc) = vec_norm(&fc)
                && (fnc < fn0 || fnc == RBig::ZERO)
            {
                accepted = Some((cand, fc));
                break;
            }
            lambda = lambda.mul(&half);
        }
        let Some((cand, fc)) = accepted else {
            // no decrease: converged when the step is at the noise level
            let sm = max_num_mag(&step);
            let xm = max_expr_mag(&x);
            return Ok((sm <= &tol_loose * (RBig::ONE + xm)).then_some(x));
        };
        let sm = max_num_mag(&step);
        let xm = max_expr_mag(&cand);
        x = cand;
        fx = fc;
        if sm <= &tol * (RBig::ONE + xm) {
            return Ok(Some(x));
        }
    }
    Ok(None)
}

fn round_out(e: &Expr, d: u32) -> Expr {
    match e.as_number() {
        Some(n) => {
            let mut n = crate::float::round_number(n.clone(), d);
            // drop an imaginary part at the noise level of the real part
            let noise = pow10_neg(d.saturating_sub(2));
            let are = abs_rbig(&n.re);
            let aim = abs_rbig(&n.im);
            if aim != RBig::ZERO && aim <= &noise * (RBig::ONE + &are) {
                n.im = RBig::ZERO;
            }
            if are != RBig::ZERO && are <= &noise * &aim {
                n.re = RBig::ZERO;
            }
            if n.re == RBig::ZERO && n.im == RBig::ZERO {
                // doc: a zero solution prints as 0
                return Expr::int(0);
            }
            Expr::num(n)
        }
        None => e.clone(),
    }
}

fn init_contains(init: &[Init], z: &[Expr], ctx: &Context) -> bool {
    init.iter().zip(z).all(|(i, e)| {
        e.as_number()
            .and_then(|_| convert::to_complex(e, &ctx.limits).ok())
            .is_some_and(|c| i.contains(c))
    })
}

/// Roots of one polynomial equation with numeric coefficients, all at `d` digits.
fn poly_roots(f: &Expr, x: &str, d: u32, ctx: &Context) -> R<Option<Vec<Expr>>> {
    if crate::ratfun::poly_degree_bound(f, x)
        .is_some_and(|deg| deg > crate::rootof::MAX_ROOT_DEGREE)
    {
        return Err(invalid("Polynomial degree is too large for vpasolve."));
    }
    let (num, _) = numden_expr(&tidy(f, ctx)?, ctx)?;
    let Some(c) = coeffs_in(&num, x, ctx)? else {
        return Ok(None);
    };
    if c.len().saturating_sub(1) > crate::rootof::MAX_ROOT_DEGREE {
        return Err(invalid("Polynomial degree is too large for vpasolve."));
    }
    if c.len() < 2
        || c.iter()
            .any(|e| !all_symbols(std::slice::from_ref(e)).is_empty())
    {
        return Ok(None);
    }
    let bits = crate::rootof::bits_for_digits(d);
    let mut nc: Vec<Number> = Vec::with_capacity(c.len());
    for e in &c {
        let v = crate::float::vpa_expr(e, d + 20, ctx)?;
        match v.as_number() {
            Some(n) => nc.push(Number::new(n.re.clone(), n.im.clone())),
            None => return Ok(None),
        }
    }
    while nc.len() > 1 && nc.last().is_some_and(Number::is_zero) {
        nc.pop();
    }
    if nc.len() < 2 {
        return Ok(None);
    }
    let roots = crate::rootof::sorted_roots(&nc, bits, ctx)?;
    Ok(Some(roots.into_iter().map(Expr::num).collect()))
}

/// Is `e` a polynomial in `vars` whose coefficients are numbers or constant expressions
/// (`pi`, `sqrt(2)`; no other symbol)?
fn numeric_poly(e: &Expr, vars: &[String], ctx: &Context) -> bool {
    let Ok(ex) = expand_expr(e, ExpandOpts::default(), ctx) else {
        return false;
    };
    let terms: Vec<Expr> = match ex.node() {
        Node::Add(ts) => ts.to_vec(),
        _ => vec![ex.clone()],
    };
    terms.iter().all(|t| {
        let factors: Vec<Expr> = match t.node() {
            Node::Mul(fs) => fs.to_vec(),
            _ => vec![t.clone()],
        };
        factors.iter().all(|f| {
            if all_symbols(std::slice::from_ref(f)).is_empty() {
                return true;
            }
            if symbol_name(f).is_some_and(|s| vars.contains(&s)) {
                return true;
            }
            match f.node() {
                Node::Pow(b, p) => {
                    symbol_name(b).is_some_and(|s| vars.contains(&s))
                        && p.as_number()
                            .and_then(Number::to_ibig)
                            .is_some_and(|k| u32::try_from(k).is_ok())
                }
                _ => false,
            }
        })
    })
}

/// Parsed `vpasolve` arguments.
struct VpaArgs {
    eqns: Vec<Expr>,
    vars: Vec<String>,
    init: Option<Arg>,
    random: bool,
}

fn vpa_args(args: &[Arg], ctx: &Context) -> R<VpaArgs> {
    if args.is_empty() {
        return Err(invalid("Not enough input arguments."));
    }
    let eq = to_sym(&args[0], ctx)?;
    let mut out = VpaArgs {
        eqns: eq.data.to_vec(),
        vars: Vec::new(),
        init: None,
        random: false,
    };
    let mut k = 1;
    let mut seen_vars = false;
    while k < args.len() {
        if let Arg::Text(name) = &args[k] {
            let Some(val) = args.get(k + 1) else {
                return Err(invalid(&format!(
                    "Name '{name}' must be followed by a value."
                )));
            };
            if !name.eq_ignore_ascii_case("random") {
                return Err(invalid(&format!(
                    "Invalid argument '{name}'. Valid name is 'Random'."
                )));
            }
            out.random = match val {
                Arg::Logical { data, .. } if data.len() == 1 => data[0],
                Arg::Double { re, im: None, .. } if re.len() == 1 => re[0] != 0.0,
                Arg::Text(t) if t.eq_ignore_ascii_case("true") => true,
                Arg::Text(t) if t.eq_ignore_ascii_case("false") => false,
                Arg::Sym(s) if s.is_scalar() && matches!(s.data[0].node(), Node::Bool(_)) => {
                    matches!(s.data[0].node(), Node::Bool(true))
                }
                _ => return Err(invalid("Value of 'Random' must be true or false.")),
            };
            k += 2;
            continue;
        }
        let is_vars = !seen_vars
            && match &args[k] {
                Arg::Sym(s) => {
                    !s.data.is_empty() && s.data.iter().all(|e| symbol_name(e).is_some())
                }
                _ => false,
            };
        if is_vars {
            seen_vars = true;
            let Arg::Sym(s) = &args[k] else {
                unreachable!()
            };
            for e in s.data.iter() {
                if let Some(n) = symbol_name(e)
                    && !out.vars.contains(&n)
                {
                    out.vars.push(n);
                }
            }
        } else if out.init.is_none() {
            seen_vars = true;
            out.init = Some(args[k].clone());
        } else {
            return Err(invalid("Too many input arguments."));
        }
        k += 1;
    }
    Ok(out)
}

/// `vpasolve(eqn[, vars][, init_param], 'Random', tf)`.
pub fn vpasolve_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    let a = vpa_args(args, ctx)?;
    let d = ctx.digits;
    let wd = d + 10;
    let mut fs: Vec<Expr> = Vec::with_capacity(a.eqns.len());
    for e in &a.eqns {
        let f = equation_expr(e, ctx)?;
        if !f.is_zero() {
            fs.push(f);
        }
    }
    let vars = if a.vars.is_empty() {
        default_vars(&a.eqns, a.eqns.len().max(1))?
    } else {
        a.vars.clone()
    };
    let n = vars.len();
    if n == 0 {
        return Ok(vec![Arg::Sym(SymArray::empty(0, 1))]);
    }
    let init: Option<Vec<Init>> = match &a.init {
        Some(arg) => Some(parse_init(arg, n, ctx)?),
        None => None,
    };
    let mut seed = ctx.rng_state;
    let sols: Vec<Vec<Expr>> =
        vpasolve_core(&fs, &vars, init.as_deref(), a.random, d, wd, &mut seed, ctx)?;
    ctx.rng_state = seed;
    let mut cols = Vec::with_capacity(n);
    for k in 0..n {
        cols.push(column(sols.iter().map(|s| s[k].clone()).collect())?);
    }
    if n == 1 {
        if nargout > 1 {
            return Err(invalid("Too many output arguments."));
        }
        return Ok(cols.into_iter().map(Arg::Sym).collect());
    }
    system_outputs(&vars, cols, None, nargout)
}

#[allow(clippy::too_many_arguments)]
fn vpasolve_core(
    fs: &[Expr],
    vars: &[String],
    init: Option<&[Init]>,
    random: bool,
    d: u32,
    wd: u32,
    seed: &mut u64,
    ctx: &Context,
) -> R<Vec<Vec<Expr>>> {
    let n = vars.len();
    if fs.is_empty() {
        return Ok(Vec::new());
    }
    // doc: 'Random' has no effect when starting points are given for all unknowns
    let random = random && !init.is_some_and(|i| i.iter().all(|x| matches!(x, Init::Start(_))));
    // Collect denominator bases BEFORE tidy cancels poles (e.g. (x^2 - 2*x + 1)/(x - 1)).
    let mut dens: Vec<Expr> = Vec::new();
    for f in fs {
        for v in vars {
            for b in crate::solve::pole_bases(f, v) {
                if !dens.contains(&b) {
                    dens.push(b);
                }
            }
        }
    }
    let pole_tol = pow10_neg(d.saturating_sub(4).max(1));
    let is_pole = |pt: &[Expr]| -> R<bool> {
        if dens.is_empty() {
            return Ok(false);
        }
        if let Some(vals) = eval_at(&dens, vars, pt, wd, ctx)? {
            for v in vals {
                if v.as_number().is_some_and(|nm| num_mag(nm) <= pole_tol) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    };
    let finish = |raw: Vec<Vec<Expr>>| -> R<Vec<Vec<Expr>>> {
        let mut out: Vec<Vec<Expr>> = Vec::new();
        for raw_pt in raw {
            if is_pole(&raw_pt)? {
                continue;
            }
            let s: Vec<Expr> = raw_pt.iter().map(|e| round_out(e, d)).collect();
            if init.is_some_and(|i| !init_contains(i, &s, ctx)) {
                continue;
            }
            out.push(s);
        }
        Ok(out)
    };
    // one polynomial equation: all roots (doc: also with 'Random')
    if n == 1
        && fs.len() == 1
        && let Some(roots) = poly_roots(&fs[0], &vars[0], wd, ctx)?
    {
        return finish(roots.into_iter().map(|r| vec![r]).collect());
    }
    // polynomial systems (any numeric coefficients): all solutions of the exact solver, evaluated
    let all_poly = n > 1
        && fs.len() == n
        && fs.iter().all(|f| {
            numden_expr(f, ctx)
                .ok()
                .is_some_and(|(num, _)| numeric_poly(&num, vars, ctx))
        });
    if all_poly {
        // root objects beyond degree 2 (evaluated numerically below); doc: vpasolve ignores
        // assumptions on the unknowns
        let opts = SolveOpts {
            ignore_properties: true,
            ..SolveOpts::default()
        };
        if let Ok(Some(sol)) = solve_system_expr(fs, vars, &opts, ctx) {
            let mut raw = Vec::new();
            let mut ok = true;
            for s in &sol.sols {
                let mut row = Vec::with_capacity(n);
                for e in s {
                    let v = vpa_value(e, wd, ctx)?;
                    if v.as_number().is_none() {
                        ok = false;
                    }
                    row.push(v);
                }
                raw.push(row);
            }
            // irrational coefficients: an empty exact result (solutions lost to the substitution
            // path's checks) falls through to Newton; rational systems are decided exactly
            let rational = || {
                fs.iter().all(|f| {
                    numden_expr(f, ctx)
                        .ok()
                        .and_then(|(num, _)| to_mpoly(&num, vars, ctx).ok().flatten())
                        .is_some()
                })
            };
            if ok && (!raw.is_empty() || rational()) {
                return finish(raw);
            }
        }
    }
    // Newton (square systems only)
    if fs.len() != n {
        if fs.len() > n {
            // overdetermined: Newton on the first n equations, then every equation checked
            let sub = vpasolve_core(&fs[..n], vars, init, random, d, wd, seed, ctx)?;
            let mut out = Vec::new();
            let over_tol = pow10_neg((d / 2).max(1));
            for s in sub {
                if let Some(v) = eval_at(fs, vars, &s, wd, ctx)?
                    && vec_norm(&v).is_some_and(|nm| nm < over_tol)
                {
                    out.push(s);
                }
            }
            return Ok(out);
        }
        return Err(invalid(
            "Number of equations must match the number of variables.",
        ));
    }
    let mut jac: Vec<Vec<Expr>> = Vec::with_capacity(n);
    for f in fs {
        let mut row = Vec::with_capacity(n);
        for v in vars {
            row.push(crate::diff::derivative(f, v, ctx)?);
        }
        jac.push(row);
    }
    let default_init = vec![Init::Start((0.0, 0.0)); n];
    let init_v: &[Init] = init.unwrap_or(&default_init);
    let tries = if random || init.is_some_and(|i| i.iter().any(|x| matches!(x, Init::Range(..)))) {
        40
    } else {
        4
    };
    for t in 0..tries {
        ctx.check_cancel()?;
        let start: Vec<(f64, f64)> = if t == 0 && !random {
            init_v.iter().map(Init::start).collect()
        } else if t < 4 && !random && init.is_none() {
            // fixed fallbacks near the origin
            let s = [(0.5, 0.0), (-0.5, 0.0), (1.0, 0.5)][t - 1];
            vec![s; n]
        } else {
            init_v.iter().map(|i| i.random(seed)).collect()
        };
        if let Some(x) = newton(fs, &jac, vars, &start, wd, ctx)? {
            if is_pole(&x)? {
                continue;
            }
            let s: Vec<Expr> = x.iter().map(|e| round_out(e, d)).collect();
            if init_contains(init_v, &s, ctx) {
                return Ok(vec![s]);
            }
        }
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fix_f5_initial_pairs_check_basis_size_first() {
        assert_eq!(initial_pairs(3).unwrap(), [(0, 1), (0, 2), (1, 2)]);
        assert_eq!(
            initial_pairs(MAX_BASIS).unwrap().len(),
            MAX_BASIS * (MAX_BASIS - 1) / 2
        );
        assert!(initial_pairs(MAX_BASIS + 1).is_err());
        assert!(initial_pairs(usize::MAX).is_err());
    }

    #[test]
    fn fix_f27_sub_scaled_exponent_overflow_is_an_error() {
        let one = RBig::ONE;
        let g = MPoly {
            terms: vec![(vec![u32::MAX], one.clone())],
        };
        let zero = MPoly { terms: Vec::new() };
        assert!(zero.sub_scaled(&one, &[1], &g).is_err());
        assert!(zero.sub_scaled(&one, &[0], &g).is_ok());
    }
}
