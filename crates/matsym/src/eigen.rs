//! Stage 3 a2: `eig` (`e`, `[V, D]`, `[V, D, p]`), `lu` (`[L, U]`, `[L, U, P]`, `'vector'`),
//! `qr` (`R`, `[Q, R]`, `[Q, R, P]`, `'econ'` / `0`, `'real'`, `[C, R] = qr(A, B)`), `chol`
//! (`T`, `[T, p]`, `[T, p, S]`, `'lower'`, `'nocheck'`, `'real'`, `'vector'`) and `expm` on sym
//! matrices.
//!
//! Eigenvalues come from `charpoly` + `solve` (s1); when `solve` gives up, the root objects
//! `root(p, z, k)` stand for them (doc example). Eigenvectors are `null(A - lambda*I)` (one
//! basis vector per free column, that entry 1). vpa matrices: the exact charpoly of the
//! rational values, numeric roots at the working precision (rootof.rs `sorted_roots`).
//! `expm` uses Putzer's form `sum r_k(1) * P_k` with confluent divided differences of `exp` at
//! the eigenvalues, so defective (Jordan) matrices need no Jordan basis.

use dashu_float::FBig;
use dashu_float::round::mode::HalfEven;
use dashu_int::ops::Abs;
use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;

use crate::SymError;
use crate::array::SymArray;
use crate::elem;
use crate::eval::Context;
use crate::expr::{Expr, Node, try_add, try_div, try_mul, try_sub};
use crate::funcs::{Arg, Out, to_sym};
use crate::linsolve::{la_check_dim, la_from_rows, la_norm, la_norm_zero, la_to_rows};
use crate::num::Number;

type R<T> = Result<T, SymError>;
type Rows = Vec<Vec<Expr>>;

const NEED_SQUARE: &str = "Matrix must be square.";
const NEED_2D: &str = "Input must be a 2-D matrix.";
const NOT_HPD: &str = "Cannot prove that input matrix is Hermitian positive definite.";

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn nargs(args: &[Arg], min: usize, max: usize) -> R<()> {
    if args.len() < min {
        return Err(invalid("Not enough input arguments."));
    }
    if args.len() > max {
        return Err(invalid("Too many input arguments."));
    }
    Ok(())
}

fn matrix_arg(a: &Arg, ctx: &Context) -> R<SymArray> {
    let m = to_sym(a, ctx)?;
    if !m.is_matrix() {
        return Err(invalid(NEED_2D));
    }
    la_check_dim(m.rows())?;
    la_check_dim(m.cols())?;
    Ok(m)
}

fn square_arg(a: &Arg, ctx: &Context) -> R<SymArray> {
    let m = matrix_arg(a, ctx)?;
    if m.rows() != m.cols() {
        return Err(invalid(NEED_SQUARE));
    }
    Ok(m)
}

fn text(a: &Arg) -> Option<String> {
    match a {
        Arg::Text(t) => Some(t.to_ascii_lowercase()),
        _ => None,
    }
}

fn eye_rows(n: usize) -> Rows {
    (0..n)
        .map(|i| {
            (0..n)
                .map(|j| Expr::int(if i == j { 1 } else { 0 }))
                .collect()
        })
        .collect()
}

fn to_array(rows: &[Vec<Expr>], r: usize, c: usize) -> R<SymArray> {
    if r == 0 || c == 0 {
        return Ok(SymArray::empty(r, c));
    }
    la_from_rows(rows)
}

fn columns_array(cols: &[Vec<Expr>], rows: usize) -> R<SymArray> {
    if cols.is_empty() || rows == 0 {
        return Ok(SymArray::empty(rows, cols.len()));
    }
    let data: Vec<Expr> = cols.iter().flatten().cloned().collect();
    SymArray::from_vec(data, &[rows, cols.len()])
}

fn double_matrix(rows: usize, cols: usize, f: impl Fn(usize, usize) -> f64) -> Arg {
    let mut re = Vec::with_capacity(rows * cols);
    for j in 0..cols {
        for i in 0..rows {
            re.push(f(i, j));
        }
    }
    Arg::Double {
        dims: vec![rows, cols],
        re,
        im: None,
    }
}

fn double_row(v: &[usize]) -> Arg {
    Arg::Double {
        dims: vec![1, v.len()],
        re: v.iter().map(|&k| (k + 1) as f64).collect(),
        im: None,
    }
}

fn perm_matrix(perm: &[usize]) -> Arg {
    let n = perm.len();
    double_matrix(n, n, |i, j| if perm[i] == j { 1.0 } else { 0.0 })
}

#[allow(clippy::needless_range_loop)] // row/column indices are the algorithm
fn mat_mul(a: &Rows, b: &Rows, ctx: &Context) -> R<Rows> {
    let lim = &ctx.limits;
    let n = b.first().map(Vec::len).unwrap_or(0);
    let mut out = Vec::with_capacity(a.len());
    for row in a {
        ctx.check_cancel()?;
        let mut r = Vec::with_capacity(n);
        for j in 0..n {
            let mut s = Expr::int(0);
            for (k, x) in row.iter().enumerate() {
                if x.is_zero() || b[k][j].is_zero() {
                    continue;
                }
                s = try_add(&s, &try_mul(x, &b[k][j], lim)?, lim)?;
            }
            r.push(la_norm(&s, ctx)?);
        }
        out.push(r);
    }
    Ok(out)
}

fn is_float_matrix(a: &SymArray) -> bool {
    a.data
        .iter()
        .any(|e| matches!(e.node(), Node::Num(n) if n.float.is_some()))
}

fn fresh_z(a: &SymArray) -> String {
    let mut used: Vec<String> = Vec::new();
    for e in a.data.iter() {
        used.extend(crate::assume::symbols(e).iter().map(|s| s.to_string()));
    }
    let mut k = 0usize;
    loop {
        let name = if k == 0 {
            "z".to_string()
        } else {
            format!("z{k}")
        };
        if !used.contains(&name) {
            return name;
        }
        k += 1;
    }
}

// ---------------------------------------------------------------- eigenvalues

/// Distinct eigenvalues with algebraic multiplicity, in `solve` order; root objects
/// `root(p, z, k)` (multiplicity 1 each) when `solve` cannot give them all.
pub fn eigenvalues(a: &SymArray, ctx: &Context) -> R<Vec<(Expr, usize)>> {
    let n = a.rows();
    if n == 0 {
        return Ok(Vec::new());
    }
    if is_float_matrix(a) {
        return float_eigenvalues(a, ctx);
    }
    let z = fresh_z(a);
    let zv = Expr::sym(&z);
    let p = crate::linalg::charpoly_in(a, &zv, ctx)?;
    if let Some(v) = factored_eigenvalues(&p, &z, n, ctx)? {
        return Ok(v);
    }
    let opts = crate::solve::SolveOpts::default();
    let sols = match crate::solve::solve_expr(&p, &z, &opts, ctx) {
        Ok((s, _, _)) => s,
        Err(SymError::Cancelled) => return Err(SymError::Cancelled),
        Err(_) => Vec::new(),
    };
    let mut out: Vec<(Expr, usize)> = Vec::new();
    let mut total = 0usize;
    if !sols.is_empty() && sols.iter().all(|s| !has_sym(s, &z)) {
        for s in sols {
            ctx.check_cancel()?;
            let s = la_norm(&s, ctx)?;
            let mult = multiplicity(&p, &z, &s, n, ctx)?;
            if mult == 0 {
                continue;
            }
            total += mult;
            out.push((s, mult));
        }
    }
    if total != n {
        out = root_objects(&p, &zv, n);
    }
    let out = tidy_square_roots(out, ctx)?;
    Ok(out)
}

fn root_objects(p: &Expr, zv: &Expr, n: usize) -> Vec<(Expr, usize)> {
    (1..=n)
        .map(|k| {
            (
                Expr::call("root", vec![p.clone(), zv.clone(), Expr::int(k as i64)]),
                1,
            )
        })
        .collect()
}

/// Eigenvalues factor by factor: `factor(p)` over Q (repeated factors give the multiplicity),
/// `solve` on each irreducible factor, root objects for a factor `solve` cannot do.
fn factored_eigenvalues(
    p: &Expr,
    z: &str,
    n: usize,
    ctx: &Context,
) -> R<Option<Vec<(Expr, usize)>>> {
    let vars = vec![z.to_string()];
    let fs = match crate::factor::factor_expr(p, Some(&vars), ctx) {
        Ok(f) => f,
        Err(SymError::Cancelled) => return Err(SymError::Cancelled),
        Err(_) => return Ok(None),
    };
    let mut groups: Vec<(Expr, usize)> = Vec::new();
    for f in fs {
        if !has_sym(&f, z) {
            continue;
        }
        match groups.iter_mut().find(|(g, _)| *g == f) {
            Some(g) => g.1 += 1,
            None => groups.push((f, 1)),
        }
    }
    let zv = Expr::sym(z);
    let opts = crate::solve::SolveOpts::default();
    let mut out: Vec<(Expr, usize)> = Vec::new();
    let mut total = 0usize;
    for (f, m) in groups {
        ctx.check_cancel()?;
        let deg = degree_in(&f, &zv, ctx);
        if deg == 0 {
            return Ok(None);
        }
        let sols = match crate::solve::solve_expr(&f, z, &opts, ctx) {
            Ok((s, _, _)) => s,
            Err(SymError::Cancelled) => return Err(SymError::Cancelled),
            Err(_) => Vec::new(),
        };
        let mut good = sols.len() == deg && sols.iter().all(|s| !has_sym(s, z));
        let mut sols = sols;
        if !good
            && deg == 4
            && let Some(b) = biquadratic_roots(&f, &zv, ctx)?
        {
            sols = b;
            good = true;
        }
        if good {
            for s in sols {
                out.push((la_norm(&s, ctx)?, m));
            }
        } else {
            let monic = f.clone();
            for k in 1..=deg {
                out.push((
                    Expr::call("root", vec![monic.clone(), zv.clone(), Expr::int(k as i64)]),
                    m,
                ));
            }
        }
        total += deg * m;
    }
    if total != n {
        return Ok(None);
    }
    if out
        .iter()
        .all(|(v, _)| !crate::assume::symbols(v).is_empty())
    {
        // symbolic eigenvalues: simplest first (doc: c before 3*c)
        out.sort_by_key(|(v, _)| crate::simplify::complexity(v));
    }
    Ok(Some(tidy_square_roots(out, ctx)?))
}

/// `(k*u^2)^(1/2)` -> `k^(1/2)*u` in every eigenvalue at once: roots of a quadratic come as
/// `r +- s` and any square root of `s^2` gives the same pair (`z^2 + x^2`: `x*1i`, `-x*1i`).
fn tidy_square_roots(vals: Vec<(Expr, usize)>, ctx: &Context) -> R<Vec<(Expr, usize)>> {
    let mut pairs: Vec<(Expr, Expr)> = Vec::new();
    for (v, _) in &vals {
        collect_square_roots(v, &mut pairs, &ctx.limits)?;
    }
    // only a +- pair from one quadratic is safe to rewrite: alone, sqrt(-x^2) -> x*1i is wrong for x < 0
    let mut normed = Vec::with_capacity(vals.len());
    if !pairs.is_empty() {
        for (v, _) in &vals {
            normed.push(la_norm(v, ctx)?);
        }
    }
    let mut keep = Vec::with_capacity(pairs.len());
    for (x, r) in pairs {
        let neg = crate::expr::neg(&x);
        let mut paired = false;
        for (i, (v, _)) in vals.iter().enumerate() {
            let flipped = crate::subs::subs_map(v, &[(x.clone(), neg.clone())])?;
            if flipped == *v {
                continue;
            }
            let flipped = la_norm(&flipped, ctx)?;
            if normed
                .iter()
                .enumerate()
                .any(|(j, w)| j != i && *w == flipped)
            {
                paired = true;
                break;
            }
        }
        if paired {
            keep.push((x, r));
        }
    }
    let pairs = keep;
    if pairs.is_empty() {
        return Ok(vals);
    }
    let mut out = Vec::with_capacity(vals.len());
    for (v, m) in vals {
        let w = crate::subs::subs_map(&v, &pairs)?;
        out.push((la_norm(&w, ctx)?, m));
    }
    Ok(out)
}

fn collect_square_roots(e: &Expr, out: &mut Vec<(Expr, Expr)>, lim: &crate::Limits) -> R<()> {
    let mut stack = vec![e.clone()];
    let mut seen = 0usize;
    while let Some(x) = stack.pop() {
        seen += 1;
        if seen > 10_000 {
            break;
        }
        match x.node() {
            Node::Pow(b, ex) => {
                if is_half(ex)
                    && let Some(r) = square_root_of(b, lim)?
                {
                    if !out.iter().any(|(k, _)| *k == x) {
                        out.push((x.clone(), r));
                    }
                    continue;
                }
                stack.push(b.clone());
                stack.push(ex.clone());
            }
            Node::Add(v) | Node::Mul(v) => stack.extend(v.iter().cloned()),
            Node::Fn(_, v) => stack.extend(v.iter().cloned()),
            _ => {}
        }
    }
    Ok(())
}

fn is_half(e: &Expr) -> bool {
    e.as_number().is_some_and(|n| {
        n.im.is_zero() && n.re == dashu_ratio::RBig::from_parts(1.into(), 2u8.into())
    })
}

/// `k*u^2` (k a negative number, or u^2 alone with k = -1) -> `sqrt(k)*u`.
fn square_root_of(b: &Expr, lim: &crate::Limits) -> R<Option<Expr>> {
    let Node::Mul(fs) = b.node() else {
        return Ok(None);
    };
    if fs.len() != 2 {
        return Ok(None);
    }
    let (Some(k), Node::Pow(u, two)) = (fs[0].as_number(), fs[1].node()) else {
        return Ok(None);
    };
    if !(k.im.is_zero() && k.re < dashu_ratio::RBig::ZERO) {
        return Ok(None);
    }
    if two.as_number().is_none_or(|t| *t != Number::real(2.into())) {
        return Ok(None);
    }
    let sk = crate::expr::try_pow(
        &fs[0],
        &Expr::num(Number::real(dashu_ratio::RBig::from_parts(
            1.into(),
            2u8.into(),
        ))),
        lim,
    )?;
    Ok(Some(try_mul(&sk, u, lim)?))
}

/// Roots of an even quartic `a*z^4 + b*z^2 + c` as `+-(w_k)^(1/2)`, `w_k` the roots of
/// `a*w^2 + b*w + c` (doc order: both positive roots first).
fn biquadratic_roots(f: &Expr, zv: &Expr, ctx: &Context) -> R<Option<Vec<Expr>>> {
    let lim = &ctx.limits;
    let at = |t: i64| -> R<Expr> {
        let v = crate::subs::subs_map(f, &[(zv.clone(), Expr::int(t))])?;
        la_norm(&v, ctx)
    };
    let (c, f1, fm1, f2, fm2) = (at(0)?, at(1)?, at(-1)?, at(2)?, at(-2)?);
    if !la_norm_zero(&try_sub(&f1, &fm1, lim)?, ctx)?.1
        || !la_norm_zero(&try_sub(&f2, &fm2, lim)?, ctx)?.1
    {
        return Ok(None);
    }
    // a + b + c = f1, 16a + 4b + c = f2
    let three_c = try_mul(&Expr::int(3), &c, lim)?;
    let num = try_add(
        &try_sub(&f2, &try_mul(&Expr::int(4), &f1, lim)?, lim)?,
        &three_c,
        lim,
    )?;
    let a = la_norm(&try_div(&num, &Expr::int(12), lim)?, ctx)?;
    let b = la_norm(&try_sub(&try_sub(&f1, &c, lim)?, &a, lim)?, ctx)?;
    let w = crate::rootof::quadratic_roots(&a, &b, &c, ctx)?;
    if w.len() != 2 {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(4);
    let mut neg = Vec::with_capacity(2);
    for wk in &w {
        let r = elem::sqrt_ctx(&la_norm(wk, ctx)?, ctx)?;
        neg.push(try_mul(&Expr::int(-1), &r, lim)?);
        out.push(r);
    }
    out.extend(neg);
    Ok(Some(out))
}

fn degree_in(f: &Expr, zv: &Expr, ctx: &Context) -> usize {
    let args = [
        Arg::Sym(SymArray::scalar(f.clone())),
        Arg::Sym(SymArray::scalar(zv.clone())),
    ];
    match crate::poly::polynomial_degree_fn(&args, ctx) {
        Ok(v) => match v.first() {
            Some(Arg::Double { re, .. }) if !re.is_empty() => re[0] as usize,
            _ => 0,
        },
        Err(_) => 0,
    }
}

fn has_sym(e: &Expr, z: &str) -> bool {
    crate::assume::symbols(e).iter().any(|s| &**s == z)
}

/// Order of the zero of `p` at `s` (derivative test), at most `n`.
fn multiplicity(p: &Expr, z: &str, s: &Expr, n: usize, ctx: &Context) -> R<usize> {
    let zv = Expr::sym(z);
    let mut d = p.clone();
    let mut m = 0usize;
    while m < n {
        ctx.check_cancel()?;
        let v = crate::subs::subs_map(&d, &[(zv.clone(), s.clone())])?;
        let (_, zero) = la_norm_zero(&v, ctx)?;
        if !zero {
            break;
        }
        m += 1;
        d = crate::diff::derivative(&d, z, ctx)?;
    }
    Ok(m)
}

fn float_digits(a: &SymArray, ctx: &Context) -> u32 {
    let mut digits = ctx.digits;
    for e in a.data.iter() {
        if let Node::Num(n) = e.node()
            && let Some(d) = n.float
        {
            digits = digits.max(d);
        }
    }
    digits
}

/// vpa input: exact charpoly of the rational values, numeric roots at `digits` (with `extra`
/// guard decimal digits).
fn float_eigenvalues_prec(
    a: &SymArray,
    digits: u32,
    extra: u32,
    ctx: &Context,
) -> R<Vec<(Number, usize)>> {
    let mut data = Vec::with_capacity(a.data.len());
    for e in a.data.iter() {
        if let Node::Num(n) = e.node() {
            data.push(Expr::num(Number::new(n.re.clone(), n.im.clone())));
        } else {
            return Err(invalid(
                "eig of a vpa matrix with symbolic entries is not supported yet.",
            ));
        }
    }
    let exact = SymArray::from_vec(data, &[a.rows(), a.cols()])?;
    let c = crate::linalg::charpoly_coeffs(&exact, ctx)?;
    let mut nums = Vec::with_capacity(c.len());
    for e in c.iter().rev() {
        match e.node() {
            Node::Num(n) => nums.push(n.clone()),
            _ => return Err(invalid("internal: charpoly of a numeric matrix")),
        }
    }
    let bits = crate::rootof::bits_for_digits(digits + extra);
    let roots = crate::rootof::sorted_roots(&nums, bits, ctx)?;
    // doc example order: real eigenvalues descending, then the complex ones
    let (mut re, cx): (Vec<Number>, Vec<Number>) = roots.into_iter().partition(|r| r.im.is_zero());
    re.reverse();
    // sorted_roots already rounds relative to magnitude and repeats a multiple root exactly
    let mut out: Vec<(Number, usize)> = Vec::with_capacity(re.len() + cx.len());
    for r in re.into_iter().chain(cx) {
        match out.iter_mut().find(|(v, _)| *v == r) {
            Some((_, m)) => *m += 1,
            None => out.push((r, 1)),
        }
    }
    Ok(out)
}

/// vpa input: exact charpoly of the rational values, numeric roots at `digits`.
fn float_eigenvalues(a: &SymArray, ctx: &Context) -> R<Vec<(Expr, usize)>> {
    let digits = float_digits(a, ctx);
    let vals = float_eigenvalues_prec(a, digits, 10, ctx)?;
    Ok(vals
        .into_iter()
        .map(|(mut r, m)| {
            r.float = Some(digits);
            (Expr::num(r), m)
        })
        .collect())
}

// ---- high-precision FBig complex helpers for eig(vpa(A)) eigenvectors

type D = FBig<HalfEven, 10>;
type Cx = (D, D);

fn to_d(r: &RBig, p: usize) -> D {
    let num = D::from_parts(r.numerator().clone(), 0)
        .with_precision(p)
        .value();
    if *r.denominator() == UBig::ONE {
        return num;
    }
    let den = D::from_parts(IBig::from(r.denominator().clone()), 0)
        .with_precision(p)
        .value();
    num / den
}

fn from_d(x: &D, lim: &crate::Limits) -> R<RBig> {
    let repr = x.repr();
    if repr.is_infinite() {
        return Err(SymError::NumberTooLarge {
            limit_bits: lim.max_bits,
        });
    }
    let s = repr.significand().clone();
    if s == IBig::ZERO {
        return Ok(RBig::ZERO);
    }
    let e = repr.exponent();
    if (e.unsigned_abs() as f64) * std::f64::consts::LOG2_10 > lim.max_bits as f64 {
        return Err(SymError::NumberTooLarge {
            limit_bits: lim.max_bits,
        });
    }
    let pow10 = |k: usize| UBig::from(10u8).pow(k);
    Ok(if e >= 0 {
        RBig::from(s * IBig::from(pow10(e as usize)))
    } else {
        RBig::from_parts(s, pow10(e.unsigned_abs()))
    })
}

fn cx_zero() -> Cx {
    (D::ZERO, D::ZERO)
}

fn cx_one(p: usize) -> Cx {
    (
        D::from_parts(IBig::ONE, 0).with_precision(p).value(),
        D::ZERO,
    )
}

fn cx_is_zero(z: &Cx) -> bool {
    *z.0.repr().significand() == IBig::ZERO && *z.1.repr().significand() == IBig::ZERO
}

fn cx_norm2(z: &Cx) -> D {
    &z.0 * &z.0 + &z.1 * &z.1
}

fn cx_add(a: &Cx, b: &Cx) -> Cx {
    (&a.0 + &b.0, &a.1 + &b.1)
}

fn cx_sub(a: &Cx, b: &Cx) -> Cx {
    (&a.0 - &b.0, &a.1 - &b.1)
}

fn cx_mul(a: &Cx, b: &Cx) -> Cx {
    (&a.0 * &b.0 - &a.1 * &b.1, &a.0 * &b.1 + &a.1 * &b.0)
}

fn cx_conj(a: &Cx) -> Cx {
    (a.0.clone(), -a.1.clone())
}

fn cx_div(a: &Cx, b: &Cx) -> Cx {
    if *b.1.repr().significand() == IBig::ZERO {
        return (&a.0 / &b.0, &a.1 / &b.0);
    }
    let den = cx_norm2(b);
    (
        (&a.0 * &b.0 + &a.1 * &b.1) / &den,
        (&a.1 * &b.0 - &a.0 * &b.1) / &den,
    )
}

fn num_to_cx(n: &Number, p: usize) -> Cx {
    (to_d(&n.re, p), to_d(&n.im, p))
}

/// Complete-pivoting null space of `M = A - lam*I` in `p`-digit complex FBig arithmetic.
/// Returns at most `mult` orthonormal basis vectors (unit 2-norm).
#[allow(clippy::needless_range_loop)]
fn float_null_space(
    a_cx: &[Vec<Cx>],
    lam: &Cx,
    scale2: &D,
    mult: usize,
    digits: u32,
    p: usize,
    ctx: &Context,
) -> R<Vec<Vec<Cx>>> {
    let n = a_cx.len();
    let mut m: Vec<Vec<Cx>> = a_cx.to_vec();
    for i in 0..n {
        m[i][i] = cx_sub(&m[i][i], lam);
    }
    let tol_factor = D::from_parts(IBig::ONE, -(2 * (digits as isize + 10)));
    let tol2 = scale2 * &tol_factor;
    let mut col_perm: Vec<usize> = (0..n).collect();
    let mut rank = 0usize;
    for r in 0..n {
        ctx.check_cancel()?;
        let mut best = D::ZERO;
        let (mut pi, mut pj) = (r, r);
        for i in r..n {
            for j in r..n {
                let v = cx_norm2(&m[i][j]);
                if v > best {
                    best = v;
                    pi = i;
                    pj = j;
                }
            }
        }
        if *best.repr().significand() == IBig::ZERO || best <= tol2 {
            break;
        }
        if pi != r {
            m.swap(r, pi);
        }
        if pj != r {
            for row in &mut m {
                row.swap(r, pj);
            }
            col_perm.swap(r, pj);
        }
        let piv = m[r][r].clone();
        for i in r + 1..n {
            if cx_is_zero(&m[i][r]) {
                continue;
            }
            let f = cx_div(&m[i][r], &piv);
            m[i][r] = cx_zero();
            for j in r + 1..n {
                let prod = cx_mul(&f, &m[r][j]);
                m[i][j] = cx_sub(&m[i][j], &prod);
            }
        }
        rank += 1;
    }
    // `lam` is an eigenvalue so `A - lam*I` is singular; if numerical perturbation kept the last
    // pivot above `tol2`, drop the smallest (last) pivot from complete pivoting.
    if rank == n {
        rank = n - 1;
    }
    let nullity = (n - rank).min(mult);
    let mut basis: Vec<Vec<Cx>> = Vec::with_capacity(nullity);
    for k in 0..nullity {
        ctx.check_cancel()?;
        let mut xp = vec![cx_zero(); n];
        xp[rank + k] = cx_one(p);
        for i in (0..rank).rev() {
            let mut s = cx_zero();
            for j in i + 1..n {
                if !cx_is_zero(&m[i][j]) && !cx_is_zero(&xp[j]) {
                    s = cx_add(&s, &cx_mul(&m[i][j], &xp[j]));
                }
            }
            let neg_s = (-s.0, -s.1);
            xp[i] = cx_div(&neg_s, &m[i][i]);
        }
        let mut v = vec![cx_zero(); n];
        for j in 0..n {
            v[col_perm[j]] = xp[j].clone();
        }
        // Modified Gram-Schmidt against earlier vectors in this eigenspace, then unit 2-norm.
        for u in &basis {
            let mut dot = cx_zero();
            for i in 0..n {
                dot = cx_add(&dot, &cx_mul(&cx_conj(&u[i]), &v[i]));
            }
            for i in 0..n {
                v[i] = cx_sub(&v[i], &cx_mul(&dot, &u[i]));
            }
        }
        let mut nrm2 = D::ZERO;
        for vi in &v {
            nrm2 = &nrm2 + cx_norm2(vi);
        }
        if *nrm2.repr().significand() == IBig::ZERO {
            continue;
        }
        let nrm = nrm2.with_precision(p).value().sqrt();
        for vi in &mut v {
            vi.0 = &vi.0 / &nrm;
            vi.1 = &vi.1 / &nrm;
        }
        basis.push(v);
    }
    Ok(basis)
}

/// `[V, D, p]` for a vpa numeric matrix: eigenvalues from `float_eigenvalues_prec` and unit-norm
/// eigenvectors from high-precision complete-pivoting null space of `A - lambda*I`.
#[allow(clippy::needless_range_loop)]
fn float_eig_vectors(a: &SymArray, ctx: &Context) -> R<(SymArray, SymArray, Vec<usize>)> {
    let n = a.rows();
    if n == 0 {
        return Ok((SymArray::empty(0, 0), SymArray::empty(0, 0), Vec::new()));
    }
    let digits = float_digits(a, ctx);
    let vals = float_eigenvalues_prec(a, digits, 20, ctx)?;
    let p = (digits + 35) as usize;
    let mut all_real = true;
    let mut a_cx: Vec<Vec<Cx>> = vec![vec![cx_zero(); n]; n];
    let mut scale2 = D::ZERO;
    for j in 0..n {
        for i in 0..n {
            let Node::Num(num) = a.data[j * n + i].node() else {
                return Err(invalid(
                    "eig of a vpa matrix with symbolic entries is not supported yet.",
                ));
            };
            if !num.im.is_zero() {
                all_real = false;
            }
            let z = num_to_cx(num, p);
            let m2 = cx_norm2(&z);
            if m2 > scale2 {
                scale2 = m2;
            }
            a_cx[i][j] = z;
        }
    }
    if *scale2.repr().significand() == IBig::ZERO {
        scale2 = D::from_parts(IBig::ONE, 0);
    }
    let clean_tol = D::from_parts(IBig::ONE, -(p as isize - 8));
    let zero_vpa = Expr::num(crate::float::round_number(Number::zero(), digits));
    let mut cols: Vec<Vec<Expr>> = Vec::new();
    let mut diag: Vec<Expr> = Vec::with_capacity(n);
    let mut perm_idx: Vec<usize> = Vec::new();
    for (lam, mult) in &vals {
        ctx.check_cancel()?;
        let off = diag.len();
        let lam_disp = Expr::num(crate::float::round_number(lam.clone(), digits));
        for _ in 0..*mult {
            diag.push(lam_disp.clone());
        }
        let lam_cx = num_to_cx(lam, p);
        let lam_scale2 = scale2.clone().max(cx_norm2(&lam_cx));
        let basis = float_null_space(&a_cx, &lam_cx, &lam_scale2, *mult, digits, p, ctx)?;
        let real_vec = all_real && lam.im.is_zero();
        for (k, vec_cx) in basis.into_iter().enumerate() {
            let mut col = Vec::with_capacity(n);
            for (re_d, im_d) in vec_cx {
                let re = if re_d.clone().abs() < clean_tol {
                    RBig::ZERO
                } else {
                    from_d(&re_d, &ctx.limits)?
                };
                let im = if real_vec || im_d.clone().abs() < clean_tol {
                    RBig::ZERO
                } else {
                    from_d(&im_d, &ctx.limits)?
                };
                col.push(Expr::num(crate::float::round_number(
                    Number::new(re, im),
                    digits,
                )));
            }
            cols.push(col);
            perm_idx.push(off + k);
        }
    }
    let mut d = vec![vec![zero_vpa; n]; n];
    for (i, v) in diag.iter().enumerate() {
        d[i][i] = v.clone();
    }
    Ok((columns_array(&cols, n)?, to_array(&d, n, n)?, perm_idx))
}

// ---- exact nullspace over F[z] / (p(z)) for root-object eigenvalues

type KPoly = Vec<Expr>;

fn kp_trim(mut a: KPoly, ctx: &Context) -> R<KPoly> {
    for c in &mut a {
        let (s, z) = la_norm_zero(c, ctx)?;
        *c = if z { Expr::int(0) } else { s };
    }
    while a.last().is_some_and(Expr::is_zero) {
        a.pop();
    }
    Ok(a)
}

fn kp_sub(a: &[Expr], b: &[Expr], ctx: &Context) -> R<KPoly> {
    let lim = &ctx.limits;
    let n = a.len().max(b.len());
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let v = match (a.get(i), b.get(i)) {
            (Some(x), Some(y)) => try_sub(x, y, lim)?,
            (Some(x), None) => x.clone(),
            (None, Some(y)) => crate::expr::neg(y),
            (None, None) => Expr::int(0),
        };
        out.push(v);
    }
    kp_trim(out, ctx)
}

fn kp_neg(a: &[Expr], ctx: &Context) -> R<KPoly> {
    let out: Vec<Expr> = a.iter().map(crate::expr::neg).collect();
    kp_trim(out, ctx)
}

fn kp_mul(a: &[Expr], b: &[Expr], ctx: &Context) -> R<KPoly> {
    if a.is_empty() || b.is_empty() {
        return Ok(Vec::new());
    }
    let lim = &ctx.limits;
    let mut out = vec![Expr::int(0); a.len() + b.len() - 1];
    for (i, x) in a.iter().enumerate() {
        ctx.check_cancel()?;
        if x.is_zero() {
            continue;
        }
        for (j, y) in b.iter().enumerate() {
            if y.is_zero() {
                continue;
            }
            let prod = try_mul(x, y, lim)?;
            out[i + j] = try_add(&out[i + j], &prod, lim)?;
        }
    }
    kp_trim(out, ctx)
}

fn kp_divrem(a: &[Expr], b: &[Expr], ctx: &Context) -> R<(KPoly, KPoly)> {
    let lim = &ctx.limits;
    let mut r = a.to_vec();
    let Some(lead) = b.last() else {
        return Err(invalid("Division by zero polynomial."));
    };
    let db = b.len() - 1;
    if r.len() <= db {
        return Ok((Vec::new(), r));
    }
    let mut q = vec![Expr::int(0); r.len() - db];
    while r.len() > db {
        ctx.check_cancel()?;
        let shift = r.len() - 1 - db;
        let coef = la_norm(&try_div(r.last().unwrap(), lead, lim)?, ctx)?;
        q[shift] = coef.clone();
        for (i, bi) in b.iter().enumerate() {
            if bi.is_zero() {
                continue;
            }
            let sub = try_mul(&coef, bi, lim)?;
            let (s, z) = la_norm_zero(&try_sub(&r[shift + i], &sub, lim)?, ctx)?;
            r[shift + i] = if z { Expr::int(0) } else { s };
        }
        while r.last().is_some_and(Expr::is_zero) {
            r.pop();
        }
    }
    Ok((kp_trim(q, ctx)?, r))
}

fn kp_mul_mod(a: &[Expr], b: &[Expr], p: &[Expr], ctx: &Context) -> R<KPoly> {
    let prod = kp_mul(a, b, ctx)?;
    Ok(kp_divrem(&prod, p, ctx)?.1)
}

fn kp_inv_mod(a: &[Expr], p: &[Expr], ctx: &Context) -> R<Option<KPoly>> {
    let lim = &ctx.limits;
    let mut r0 = p.to_vec();
    let mut r1 = a.to_vec();
    let mut t0: KPoly = Vec::new();
    let mut t1: KPoly = vec![Expr::int(1)];
    while !r1.is_empty() {
        ctx.check_cancel()?;
        let (q, r2) = kp_divrem(&r0, &r1, ctx)?;
        let qt1 = kp_mul(&q, &t1, ctx)?;
        let t2 = kp_sub(&t0, &qt1, ctx)?;
        r0 = r1;
        r1 = r2;
        t0 = t1;
        t1 = t2;
    }
    if r0.len() != 1 {
        return Ok(None);
    }
    let c = &r0[0];
    let scaled: Vec<Expr> = t0
        .iter()
        .map(|x| la_norm(&try_div(x, c, lim)?, ctx))
        .collect::<R<_>>()?;
    let rem = kp_divrem(&kp_trim(scaled, ctx)?, p, ctx)?.1;
    Ok(Some(rem))
}

fn kp_eval(a: &[Expr], lam: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    let mut acc = Expr::int(0);
    for (k, c) in a.iter().enumerate() {
        if c.is_zero() {
            continue;
        }
        let term = if k == 0 {
            c.clone()
        } else {
            let pk = crate::expr::try_pow(lam, &Expr::int(k as i64), lim)?;
            try_mul(c, &pk, lim)?
        };
        acc = try_add(&acc, &term, lim)?;
    }
    la_norm(&acc, ctx)
}

/// Exact nullspace of `A - z*I` over `F[z] / (p(z))`, evaluated at `z = lam` (a `root(p, z, k)`).
#[allow(clippy::needless_range_loop)]
fn null_mod_poly(
    rows: &[Vec<Expr>],
    poly: &Expr,
    z: &str,
    lam: &Expr,
    ctx: &Context,
) -> R<Option<Vec<Vec<Expr>>>> {
    let n = rows.len();
    let lim = &ctx.limits;
    let Some(raw_p) = crate::ratfun::coeffs_in(poly, z, ctx)? else {
        return Ok(None);
    };
    let p_trimmed = kp_trim(raw_p, ctx)?;
    if p_trimmed.len() < 2 {
        return Ok(None);
    }
    let lead = p_trimmed.last().unwrap().clone();
    let p: KPoly = p_trimmed
        .iter()
        .map(|c| la_norm(&try_div(c, &lead, lim)?, ctx))
        .collect::<R<_>>()?;
    let mut m: Vec<Vec<KPoly>> = vec![vec![Vec::new(); n]; n];
    for i in 0..n {
        for j in 0..n {
            if has_sym(&rows[i][j], z) {
                return Ok(None);
            }
            m[i][j] = if i == j {
                kp_trim(vec![rows[i][j].clone(), Expr::int(-1)], ctx)?
            } else {
                kp_trim(vec![rows[i][j].clone()], ctx)?
            };
        }
    }
    let mut row = 0usize;
    let mut pivots: Vec<usize> = Vec::new();
    for c in 0..n {
        ctx.check_cancel()?;
        if row >= n {
            break;
        }
        let mut found = None;
        for r in row..n {
            if !m[r][c].is_empty()
                && let Some(inv) = kp_inv_mod(&m[r][c], &p, ctx)?
            {
                found = Some((r, inv));
                break;
            }
        }
        let Some((piv, inv)) = found else {
            continue;
        };
        m.swap(row, piv);
        for j in c..n {
            m[row][j] = kp_mul_mod(&m[row][j], &inv, &p, ctx)?;
        }
        for i in 0..n {
            if i == row || m[i][c].is_empty() {
                continue;
            }
            let f = m[i][c].clone();
            for j in c..n {
                let prod = kp_mul_mod(&f, &m[row][j], &p, ctx)?;
                m[i][j] = kp_sub(&m[i][j], &prod, ctx)?;
            }
        }
        pivots.push(c);
        row += 1;
    }
    let mut basis: Vec<Vec<Expr>> = Vec::new();
    for fc in 0..n {
        if pivots.contains(&fc) {
            continue;
        }
        let mut col = vec![Expr::int(0); n];
        col[fc] = Expr::int(1);
        for (r, &pc) in pivots.iter().enumerate() {
            col[pc] = kp_eval(&kp_neg(&m[r][fc], ctx)?, lam, ctx)?;
        }
        basis.push(col);
    }
    Ok(Some(basis))
}

/// `[V, D, p]`: eigenvector columns of `null(A - lambda*I)` per distinct eigenvalue, the
/// diagonal of `D` with every eigenvalue repeated by its multiplicity, `p(k)` = the index in
/// `diag(D)` of the eigenvalue of column `k` of `V` (`A*V = V*D(p,p)`).
pub fn eig_vectors(a: &SymArray, ctx: &Context) -> R<(SymArray, SymArray, Vec<usize>)> {
    let n = a.rows();
    if is_float_matrix(a) {
        return float_eig_vectors(a, ctx);
    }
    let vals = eigenvalues(a, ctx)?;
    let rows = la_to_rows(a);
    let lim = &ctx.limits;
    let mut cols: Vec<Vec<Expr>> = Vec::new();
    let mut diag: Vec<Expr> = Vec::with_capacity(n);
    let mut p = Vec::new();
    for (lam, mult) in &vals {
        ctx.check_cancel()?;
        let off = diag.len();
        for _ in 0..*mult {
            diag.push(lam.clone());
        }
        if let Some((poly, z, _)) = crate::rootof::as_root(lam)
            && let Some(basis) = null_mod_poly(&rows, poly, &z, lam, ctx)?
            && !basis.is_empty()
        {
            for (k, vec_col) in basis.into_iter().take(*mult).enumerate() {
                cols.push(vec_col);
                p.push(off + k);
            }
            continue;
        }
        let mut b = rows.clone();
        for (i, row) in b.iter_mut().enumerate() {
            row[i] = la_norm(&try_sub(&row[i], lam, lim)?, ctx)?;
        }
        let ns = crate::linalg::null(&la_from_rows(&b)?, ctx)?;
        if ns.cols() == 0 {
            return Err(invalid(
                "eig: could not prove an eigenvalue makes A - lambda*I singular (zero test failed).",
            ));
        }
        for k in 0..ns.cols().min(*mult) {
            let mut col = Vec::with_capacity(n);
            for i in 0..n {
                col.push(tidy(&ns.data[k * n + i], ctx)?);
            }
            cols.push(col);
            p.push(off + k);
        }
    }
    let mut d = vec![vec![Expr::int(0); n]; n];
    for (i, v) in diag.iter().enumerate() {
        d[i][i] = v.clone();
    }
    Ok((columns_array(&cols, n)?, to_array(&d, n, n)?, p))
}

/// Normal form; radicals go through `simplify` for the doc's printed shape.
fn tidy(e: &Expr, ctx: &Context) -> R<Expr> {
    let s = la_norm(e, ctx)?;
    if crate::assume::symbols(&s).is_empty() && crate::rootof::root_objects(&s).is_empty() {
        let opts = crate::simplify::SimplifyOpts::default();
        if let Ok(r) = crate::simplify::simplify_expr(&s, &opts, ctx) {
            return Ok(r);
        }
    }
    Ok(s)
}

pub fn eig_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 3)?;
    let a = to_sym(&args[0], ctx)?;
    if !a.is_matrix() || a.rows() != a.cols() {
        return Err(invalid(NEED_SQUARE));
    }
    la_check_dim(a.rows())?;
    let mut shape: Option<&str> = None;
    for o in &args[1..] {
        match text(o).as_deref() {
            Some("vector") => {
                if shape == Some("matrix") {
                    return Err(invalid("Cannot specify both 'matrix' and 'vector'."));
                }
                shape = Some("vector");
            }
            Some("matrix") => {
                if shape == Some("vector") {
                    return Err(invalid("Cannot specify both 'matrix' and 'vector'."));
                }
                shape = Some("matrix");
            }
            Some("nobalance" | "balance" | "chol" | "qz") => {}
            _ => {
                return Err(invalid(
                    "Generalized eigenvalue problem eig(A, B) is not supported for symbolic input.",
                ));
            }
        }
    }
    if nargout <= 1 {
        let vals = eigenvalues(&a, ctx)?;
        let mut data = Vec::with_capacity(a.rows());
        for (v, m) in vals {
            for _ in 0..m {
                data.push(v.clone());
            }
        }
        let len = data.len();
        if shape == Some("matrix") {
            if len == 0 {
                return Ok(vec![Arg::Sym(SymArray::empty(0, 0))]);
            }
            let zero = if is_float_matrix(&a) {
                Expr::num(crate::float::round_number(
                    Number::zero(),
                    float_digits(&a, ctx),
                ))
            } else {
                Expr::int(0)
            };
            let mut d = vec![vec![zero; len]; len];
            for (i, v) in data.into_iter().enumerate() {
                d[i][i] = v;
            }
            return Ok(vec![Arg::Sym(to_array(&d, len, len)?)]);
        }
        if data.is_empty() {
            return Ok(vec![Arg::Sym(SymArray::empty(0, 1))]);
        }
        return Ok(vec![Arg::Sym(SymArray::from_vec(data, &[len, 1])?)]);
    }
    let (v, mut d, p) = eig_vectors(&a, ctx)?;
    if shape == Some("vector") {
        let n = d.rows();
        d = if n == 0 {
            SymArray::empty(0, 1)
        } else {
            let diag: Vec<Expr> = (0..n).map(|i| d.data[i * n + i].clone()).collect();
            SymArray::from_vec(diag, &[n, 1])?
        };
    }
    let mut out = vec![Arg::Sym(v), Arg::Sym(d)];
    if nargout >= 3 {
        out.push(double_row(&p));
    }
    Ok(out)
}

// ---------------------------------------------------------------- lu

/// Exact LU with row exchanges only when the pivot is zero (first nonzero entry of the
/// column below the diagonal): `P*A = L*U`, `L` m-by-m unit lower, `U` m-by-n upper (public
/// `sym/lu` doc shape).
#[allow(clippy::needless_range_loop)] // row/column indices are the algorithm
pub fn lu(a: &SymArray, ctx: &Context) -> R<(Rows, Rows, Vec<usize>)> {
    let (m, n) = (a.rows(), a.cols());
    let k = m.min(n);
    let lim = &ctx.limits;
    let mut u = la_to_rows(a);
    let mut l = eye_rows(m);
    let mut perm: Vec<usize> = (0..m).collect();
    for c in 0..k {
        ctx.check_cancel()?;
        let mut at = None;
        for i in c..m {
            let (s, z) = la_norm_zero(&u[i][c], ctx)?;
            u[i][c] = if z { Expr::int(0) } else { s };
            if !z {
                at = Some(i);
                break;
            }
        }
        let Some(at) = at else {
            continue;
        };
        if at != c {
            u.swap(at, c);
            perm.swap(at, c);
            for j in 0..c {
                let t = l[at][j].clone();
                l[at][j] = l[c][j].clone();
                l[c][j] = t;
            }
        }
        let piv = u[c][c].clone();
        for i in c + 1..m {
            if u[i][c].is_zero() {
                continue;
            }
            let f = la_norm(&try_div(&u[i][c], &piv, lim)?, ctx)?;
            for j in c..n {
                u[i][j] = if j == c {
                    Expr::int(0)
                } else {
                    la_norm(&try_sub(&u[i][j], &try_mul(&f, &u[c][j], lim)?, lim)?, ctx)?
                };
            }
            l[i][c] = f;
        }
    }
    Ok((l, u, perm))
}

#[allow(clippy::needless_range_loop)] // row/column indices are the algorithm
pub fn lu_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 3)?;
    let a = matrix_arg(&args[0], ctx)?;
    let mut vector = false;
    for o in &args[1..] {
        match (text(o).as_deref(), o) {
            (Some("vector"), _) => vector = true,
            (Some("matrix"), _) => vector = false,
            // thresh does not affect symbolic input (doc)
            (None, Arg::Double { .. }) => {}
            _ => return Err(invalid("Invalid option. Use 'vector' or 'matrix'.")),
        }
    }
    let (m, n) = (a.rows(), a.cols());
    let k = m.min(n);
    let (l, u, perm) = lu(&a, ctx)?;
    if nargout <= 1 {
        // Y = U + L - eye
        let mut y = vec![vec![Expr::int(0); n]; m];
        for i in 0..m {
            for j in 0..n {
                y[i][j] = if i <= j && i < k {
                    u[i][j].clone()
                } else if j < k {
                    l[i][j].clone()
                } else {
                    Expr::int(0)
                };
            }
        }
        return Ok(vec![Arg::Sym(to_array(&y, m, n)?)]);
    }
    let ua = to_array(&u, m, n)?;
    if nargout == 2 {
        // A = L*U with L = P.'*L (m-by-m) and U m-by-n
        let mut lp = vec![Vec::new(); m];
        for (i, row) in l.iter().enumerate() {
            lp[perm[i]] = row.clone();
        }
        return Ok(vec![Arg::Sym(to_array(&lp, m, m)?), Arg::Sym(ua)]);
    }
    let mut out = vec![Arg::Sym(to_array(&l, m, m)?), Arg::Sym(ua)];
    out.push(if vector {
        double_row(&perm)
    } else {
        perm_matrix(&perm)
    });
    if nargout >= 4 {
        let q: Vec<usize> = (0..n).collect();
        out.push(if vector {
            double_row(&q)
        } else {
            perm_matrix(&q)
        });
    }
    if nargout >= 5 {
        out.push(double_matrix(m, m, |i, j| if i == j { 1.0 } else { 0.0 }));
    }
    Ok(out)
}

// ---------------------------------------------------------------- qr

fn conj_of(e: &Expr, real: bool, ctx: &Context) -> R<Expr> {
    if real {
        Ok(e.clone())
    } else {
        conj_e(e, ctx, 0)
    }
}

/// `conj` that keeps real radicals `q^r` (q > 0 rational, r rational) as they are and maps
/// over sums and products; everything else goes to `elem::conj_ctx`.
fn conj_e(e: &Expr, ctx: &Context, depth: usize) -> R<Expr> {
    let lim = &ctx.limits;
    if depth > 32 {
        return elem::conj_ctx(e, ctx);
    }
    match e.node() {
        Node::Pow(b, x) => {
            let real_pos = |v: &Expr| {
                v.as_number()
                    .is_some_and(|n| n.im.is_zero() && n.re > dashu_ratio::RBig::ZERO)
            };
            let real = |v: &Expr| v.as_number().is_some_and(|n| n.im.is_zero());
            if real_pos(b) && real(x) {
                Ok(e.clone())
            } else {
                elem::conj_ctx(e, ctx)
            }
        }
        Node::Add(v) => {
            let mut acc = Expr::int(0);
            for t in v.iter() {
                acc = try_add(&acc, &conj_e(t, ctx, depth + 1)?, lim)?;
            }
            Ok(acc)
        }
        Node::Mul(v) => {
            let mut acc = Expr::int(1);
            for t in v.iter() {
                acc = try_mul(&acc, &conj_e(t, ctx, depth + 1)?, lim)?;
            }
            Ok(acc)
        }
        _ => elem::conj_ctx(e, ctx),
    }
}

fn inner(u: &[Expr], v: &[Expr], real: bool, ctx: &Context) -> R<Expr> {
    let mut acc = Expr::int(0);
    for (x, y) in u.iter().zip(v) {
        if x.is_zero() || y.is_zero() {
            continue;
        }
        let t = try_mul(&conj_of(x, real, ctx)?, y, &ctx.limits)?;
        acc = try_add(&acc, &t, &ctx.limits)?;
    }
    la_norm(&acc, ctx)
}

/// `x / sqrt(s)`, written `x*sqrt(s)/s` when `s` is a number (rationalised, doc shape).
fn div_sqrt(x: &Expr, s: &Expr, root: &Expr, ctx: &Context) -> R<Expr> {
    let lim = &ctx.limits;
    if x.is_zero() {
        return Ok(Expr::int(0));
    }
    let q = if s.as_number().is_some() {
        try_div(&try_mul(x, root, lim)?, s, lim)?
    } else {
        try_div(x, root, lim)?
    };
    la_norm(&q, ctx)
}

/// Gram-Schmidt QR: `Q` columns orthonormal (completed by unit vectors to `want` columns),
/// `R = Q'*A`.
pub fn qr(a: &SymArray, econ: bool, real: bool, ctx: &Context) -> R<(Rows, Rows)> {
    let (m, n) = (a.rows(), a.cols());
    let rows = la_to_rows(a);
    let lim = &ctx.limits;
    let want = if econ { m.min(n) } else { m };
    let mut cands: Vec<Vec<Expr>> = (0..n)
        .map(|j| rows.iter().map(|r| r[j].clone()).collect())
        .collect();
    for i in 0..m {
        let mut e = vec![Expr::int(0); m];
        e[i] = Expr::int(1);
        cands.push(e);
    }
    let mut basis: Vec<Vec<Expr>> = Vec::new();
    let mut sq: Vec<Expr> = Vec::new();
    for (ci, col) in cands.iter().enumerate() {
        if basis.len() >= want && ci >= n {
            break;
        }
        if basis.len() >= m {
            break;
        }
        ctx.check_cancel()?;
        let mut v = col.clone();
        for (b, bb) in basis.iter().zip(&sq) {
            let c = inner(b, col, real, ctx)?;
            if c.is_zero() {
                continue;
            }
            let coef = try_div(&c, bb, lim)?;
            for (vi, bi) in v.iter_mut().zip(b) {
                *vi = try_sub(vi, &try_mul(&coef, bi, lim)?, lim)?;
            }
        }
        let mut all_zero = true;
        for vi in v.iter_mut() {
            let (s, z) = la_norm_zero(vi, ctx)?;
            *vi = if z { Expr::int(0) } else { s };
            all_zero &= z;
        }
        if all_zero {
            continue;
        }
        let (nn, nn_zero) = la_norm_zero(&inner(&v, &v, real, ctx)?, ctx)?;
        if nn_zero {
            return Err(invalid(
                "Cannot compute QR with 'real': isotropic vector has zero inner product.",
            ));
        }
        basis.push(v);
        sq.push(nn);
    }
    basis.truncate(want);
    sq.truncate(want);
    let mut q: Vec<Vec<Expr>> = Vec::with_capacity(basis.len());
    for (b, bb) in basis.iter().zip(&sq) {
        let root = elem::sqrt_ctx(bb, ctx)?;
        let mut col = Vec::with_capacity(m);
        for e in b {
            col.push(tidy(&div_sqrt(e, bb, &root, ctx)?, ctx)?);
        }
        q.push(col);
    }
    // R = Q' * A = (w_k' * a_j) / |w_k| (w_k unnormalised, so no conj of radicals)
    let mut r = vec![vec![Expr::int(0); n]; q.len()];
    for (k, (wk, bb)) in basis.iter().zip(&sq).enumerate() {
        let root = elem::sqrt_ctx(bb, ctx)?;
        for j in 0..n {
            ctx.check_cancel()?;
            let colj: Vec<Expr> = rows.iter().map(|row| row[j].clone()).collect();
            let num = inner(wk, &colj, real, ctx)?;
            r[k][j] = tidy(&div_sqrt(&num, bb, &root, ctx)?, ctx)?;
        }
    }
    let qrows: Rows = (0..m)
        .map(|i| q.iter().map(|c| c[i].clone()).collect())
        .collect();
    Ok((qrows, r))
}

pub fn qr_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 4)?;
    let a = matrix_arg(&args[0], ctx)?;
    let (mut econ, mut real, mut vector) = (false, false, false);
    let mut b: Option<SymArray> = None;
    for (i, o) in args[1..].iter().enumerate() {
        match text(o).as_deref() {
            Some("econ") => econ = true,
            Some("real") => real = true,
            Some("vector") => vector = true,
            Some("matrix") => vector = false,
            Some(_) => return Err(invalid("Invalid option.")),
            None => {
                let s = to_sym(o, ctx)?;
                if s.is_scalar() && s.data[0].is_zero() {
                    econ = true;
                } else if i == 0 {
                    if s.rows() != a.rows() {
                        return Err(invalid(
                            "Number of rows of the second argument must match the first.",
                        ));
                    }
                    b = Some(s);
                } else {
                    return Err(invalid("Invalid option."));
                }
            }
        }
    }
    let (m, n) = (a.rows(), a.cols());
    if nargout >= 3 && is_float_matrix(&a) {
        return Err(invalid(
            "[Q, R, P] = qr(A) with column pivoting of a vpa matrix is not supported yet.",
        ));
    }
    let (q, r) = qr(&a, econ, real, ctx)?;
    let kq = q.first().map(Vec::len).unwrap_or(0);
    let ra = to_array(&r, r.len(), n)?;
    if nargout <= 1 {
        return Ok(vec![Arg::Sym(ra)]);
    }
    let first = match &b {
        Some(bm) => {
            // C = Q'*B
            let brows = la_to_rows(bm);
            let mut c = vec![vec![Expr::int(0); bm.cols()]; kq];
            for (k, row) in c.iter_mut().enumerate() {
                let qk: Vec<Expr> = q.iter().map(|qr| qr[k].clone()).collect();
                for (j, cj) in row.iter_mut().enumerate() {
                    let colj: Vec<Expr> = brows.iter().map(|br| br[j].clone()).collect();
                    *cj = tidy(&inner(&qk, &colj, real, ctx)?, ctx)?;
                }
            }
            to_array(&c, kq, bm.cols())?
        }
        None => to_array(&q, m, kq)?,
    };
    let mut out = vec![Arg::Sym(first), Arg::Sym(ra)];
    if nargout >= 3 {
        let p: Vec<usize> = (0..n).collect();
        out.push(if vector || econ {
            double_row(&p)
        } else {
            perm_matrix(&p)
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------- chol

fn provably_positive(d: &Expr, ctx: &Context) -> bool {
    if let Some(n) = d.as_number() {
        return n.im.is_zero() && n.re > dashu_ratio::RBig::ZERO;
    }
    crate::assume::is_positive(d, ctx) == Some(true)
}

/// Cholesky `T'*T = A` (`T` upper). `Err(k)` = the step that failed the checks.
#[allow(clippy::needless_range_loop)] // row/column indices are the algorithm
pub fn chol(a: &SymArray, check: bool, real: bool, ctx: &Context) -> R<Result<Rows, usize>> {
    let n = a.rows();
    let rows = la_to_rows(a);
    let lim = &ctx.limits;
    if check {
        for i in 0..n {
            for j in i..n {
                let d = try_sub(&rows[i][j], &conj_of(&rows[j][i], real, ctx)?, lim)?;
                if !la_norm_zero(&d, ctx)?.1 {
                    return Ok(Err(0));
                }
            }
        }
    }
    let mut t = vec![vec![Expr::int(0); n]; n];
    for k in 0..n {
        ctx.check_cancel()?;
        let mut d = rows[k][k].clone();
        for i in 0..k {
            let x = &t[i][k];
            if x.is_zero() {
                continue;
            }
            d = try_sub(&d, &try_mul(&conj_of(x, real, ctx)?, x, lim)?, lim)?;
        }
        let d = la_norm(&d, ctx)?;
        if check && !provably_positive(&d, ctx) {
            return Ok(Err(k + 1));
        }
        let root = elem::sqrt_ctx(&d, ctx)?;
        if root.is_zero() {
            return Ok(Err(k + 1));
        }
        t[k][k] = root.clone();
        for j in k + 1..n {
            let mut s = rows[k][j].clone();
            for i in 0..k {
                if t[i][k].is_zero() || t[i][j].is_zero() {
                    continue;
                }
                s = try_sub(
                    &s,
                    &try_mul(&conj_of(&t[i][k], real, ctx)?, &t[i][j], lim)?,
                    lim,
                )?;
            }
            let s = la_norm(&s, ctx)?;
            t[k][j] = tidy(&div_sqrt(&s, &d, &root, ctx)?, ctx)?;
        }
    }
    Ok(Ok(t))
}

#[allow(clippy::needless_range_loop)] // row/column indices are the algorithm
pub fn chol_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 5)?;
    let a = square_arg(&args[0], ctx)?;
    let (mut lower, mut check, mut real, mut vector) = (false, true, false, false);
    for o in &args[1..] {
        match text(o).as_deref() {
            Some("lower") => lower = true,
            Some("upper") => lower = false,
            Some("nocheck") => check = false,
            Some("real") => real = true,
            Some("vector") => vector = true,
            Some("matrix") => vector = false,
            _ => {
                return Err(invalid(
                    "Options must be 'lower', 'upper', 'vector', 'matrix', 'nocheck' or 'real'.",
                ));
            }
        }
    }
    let n = a.rows();
    let (t, p) = match chol(&a, check, real, ctx)? {
        Ok(t) => (Some(t), 0usize),
        Err(_) if nargout <= 1 => return Err(invalid(NOT_HPD)),
        Err(_) => (None, 1usize),
    };
    let ta = match t {
        Some(t) => {
            let t = if lower {
                let mut l = vec![vec![Expr::int(0); n]; n];
                for i in 0..n {
                    for j in 0..n {
                        l[j][i] = conj_of(&t[i][j], real, ctx)?;
                    }
                }
                l
            } else {
                t
            };
            to_array(&t, n, n)?
        }
        // doc: [T, p] = chol(A) for a matrix that is not positive definite gives T = [ empty sym ]
        None => SymArray::empty(0, 0),
    };
    let mut out = vec![Arg::Sym(ta)];
    if nargout >= 2 {
        out.push(Arg::scalar_f64(p as f64));
    }
    if nargout >= 3 {
        let s: Vec<usize> = (0..n).collect();
        out.push(if vector {
            double_row(&s)
        } else {
            perm_matrix(&s)
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------- expm

fn factorial(k: usize) -> Expr {
    let mut f = Expr::int(1);
    for i in 2..=k {
        f = crate::expr::mul(&f, &Expr::int(i as i64));
    }
    f
}

// Putzer's algorithm (E. J. Putzer, Amer. Math. Monthly 73 (1966) 2-7): exp(A) = sum_k
// f[l_1..l_(k+1)] * prod_(j<=k) (A - l_j*I), f = exp, confluent divided differences.
/// `expm(A)`, each entry simplified (vpa matrices return vpa decimals at the working precision).
pub fn expm(a: &SymArray, ctx: &Context) -> R<SymArray> {
    let n = a.rows();
    if n == 0 {
        return Ok(SymArray::empty(0, 0));
    }
    if is_float_matrix(a) {
        return expm_float(a, ctx);
    }
    let lim = &ctx.limits;
    let vals = eigenvalues(a, ctx)?;
    let mut nodes: Vec<(Expr, usize)> = Vec::with_capacity(n);
    for (g, (v, m)) in vals.iter().enumerate() {
        for _ in 0..*m {
            nodes.push((v.clone(), g));
        }
    }
    if nodes.len() != n {
        return Err(invalid("internal: eigenvalue count"));
    }
    // divided-difference table, row 0 only needs dd[0][k]; full triangle for the recursion
    let mut dd: Vec<Vec<Expr>> = vec![vec![Expr::int(0); n]; n];
    for len in 0..n {
        for i in 0..n - len {
            ctx.check_cancel()?;
            let j = i + len;
            dd[i][j] = if nodes[i].1 == nodes[j].1 {
                try_div(&elem::exp(&nodes[i].0, lim)?, &factorial(len), lim)?
            } else {
                let num = try_sub(&dd[i + 1][j], &dd[i][j - 1], lim)?;
                let den = try_sub(&nodes[j].0, &nodes[i].0, lim)?;
                la_norm(&try_div(&num, &den, lim)?, ctx)?
            };
        }
    }
    let rows = la_to_rows(a);
    let mut pk = eye_rows(n);
    let mut acc = vec![vec![Expr::int(0); n]; n];
    for k in 0..n {
        ctx.check_cancel()?;
        if k > 0 {
            let mut b = rows.clone();
            for (i, row) in b.iter_mut().enumerate() {
                row[i] = try_sub(&row[i], &nodes[k - 1].0, lim)?;
            }
            pk = mat_mul(&pk, &b, ctx)?;
        }
        let c = &dd[0][k];
        for i in 0..n {
            for j in 0..n {
                if pk[i][j].is_zero() {
                    continue;
                }
                acc[i][j] = try_add(&acc[i][j], &try_mul(c, &pk[i][j], lim)?, lim)?;
            }
        }
    }
    let opts = crate::simplify::SimplifyOpts::default();
    for row in acc.iter_mut() {
        for e in row.iter_mut() {
            ctx.check_cancel()?;
            let s = la_norm(e, ctx)?;
            *e = match crate::simplify::simplify_expr(&s, &opts, ctx) {
                Ok(r) => r,
                Err(SymError::Cancelled) => return Err(SymError::Cancelled),
                Err(_) => s,
            };
        }
    }
    la_from_rows(&acc)
}

/// Putzer `expm` in vpa precision so every entry comes back as a vpa decimal (not exact rational).
#[allow(clippy::needless_range_loop)]
fn expm_float(a: &SymArray, ctx: &Context) -> R<SymArray> {
    let n = a.rows();
    let digits = float_digits(a, ctx);
    let work = digits + 20;
    let lim = &ctx.limits;
    let all_real = a
        .data
        .iter()
        .all(|e| matches!(e.node(), Node::Num(num) if num.im.is_zero()));
    let vals = float_eigenvalues_prec(a, digits, 20, ctx)?;
    let mut nodes: Vec<(Expr, usize)> = Vec::with_capacity(n);
    for (g, (mut v, m)) in vals.into_iter().enumerate() {
        v.float = Some(work);
        let ev = Expr::num(v);
        for _ in 0..m {
            nodes.push((ev.clone(), g));
        }
    }
    if nodes.len() != n {
        return Err(invalid("internal: eigenvalue count"));
    }
    let mut dd: Vec<Vec<Expr>> = vec![vec![Expr::int(0); n]; n];
    for len in 0..n {
        for i in 0..n - len {
            ctx.check_cancel()?;
            let j = i + len;
            let val = if nodes[i].1 == nodes[j].1 {
                try_div(&elem::exp(&nodes[i].0, lim)?, &factorial(len), lim)?
            } else {
                let num = try_sub(&dd[i + 1][j], &dd[i][j - 1], lim)?;
                let den = try_sub(&nodes[j].0, &nodes[i].0, lim)?;
                try_div(&num, &den, lim)?
            };
            dd[i][j] = crate::float::vpa_expr(&val, work, ctx)?;
        }
    }
    let rows = la_to_rows(a);
    let mut pk = eye_rows(n);
    let mut acc = vec![vec![Expr::int(0); n]; n];
    for k in 0..n {
        ctx.check_cancel()?;
        if k > 0 {
            let mut b = rows.clone();
            for (i, row) in b.iter_mut().enumerate() {
                row[i] =
                    crate::float::vpa_expr(&try_sub(&row[i], &nodes[k - 1].0, lim)?, work, ctx)?;
            }
            let mut next = vec![vec![Expr::int(0); n]; n];
            for i in 0..n {
                for j in 0..n {
                    let mut s = Expr::int(0);
                    for l in 0..n {
                        if pk[i][l].is_zero() || b[l][j].is_zero() {
                            continue;
                        }
                        s = try_add(&s, &try_mul(&pk[i][l], &b[l][j], lim)?, lim)?;
                    }
                    next[i][j] = crate::float::vpa_expr(&s, work, ctx)?;
                }
            }
            pk = next;
        }
        let c = &dd[0][k];
        for i in 0..n {
            for j in 0..n {
                if pk[i][j].is_zero() {
                    continue;
                }
                acc[i][j] = try_add(&acc[i][j], &try_mul(c, &pk[i][j], lim)?, lim)?;
            }
        }
    }
    let clean_tol = D::from_parts(IBig::ONE, -(work as isize - 4));
    for row in acc.iter_mut() {
        for e in row.iter_mut() {
            ctx.check_cancel()?;
            let v = crate::float::vpa_expr(e, digits, ctx)?;
            *e = if let Node::Num(num) = v.node() {
                let mut r = num.clone();
                if all_real || (!r.im.is_zero() && to_d(&r.im, work as usize).abs() < clean_tol) {
                    r.im = RBig::ZERO;
                }
                Expr::num(crate::float::round_number(r, digits))
            } else {
                v
            };
        }
    }
    la_from_rows(&acc)
}

pub fn expm_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 1)?;
    let a = square_arg(&args[0], ctx)?;
    Ok(vec![Arg::Sym(expm(&a, ctx)?)])
}
