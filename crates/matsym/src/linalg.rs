//! Stage 3 a1: exact linear algebra on sym matrices: `rank`, `rref` (`[R, p]`), `null`,
//! `colspace`, `orth`, `adjoint`, `charpoly`, `pinv`, `norm`, `cond` and `linsolve` (`[X, R]`).
//!
//! Elimination is fraction-free Gauss-Jordan (Bareiss update, division by the previous pivot)
//! over Q(params) with column skipping; every pivot candidate goes through
//! `linsolve::la_norm_zero` (normal form, numeric probe first, `simplify` second). A symbolic
//! parameter is treated as nonzero, as the `rref` doc page says. `det` / `inv` / `\` stay in
//! linsolve.rs.

use crate::array::{self, SymArray};
use crate::elem;
use crate::eval::Context;
use crate::expr::{Expr, Node, try_add, try_div, try_mul, try_pow, try_sub};
use crate::funcs::{Arg, Out, to_sym};
use crate::linsolve::{la_check_dim, la_from_rows, la_norm, la_norm_zero, la_to_rows};
use crate::{SymError, poly};

type R<T> = Result<T, SymError>;

const NEED_SQUARE: &str = "Matrix must be square.";
const RANK_DEFICIENT: &str = "Solution is not unique because the system is rank-deficient.";
const INCONSISTENT: &str = "Solution does not exist because the system is inconsistent.";
const NEED_2D: &str = "Input must be a 2-D matrix.";
/// Columns of the augmented matrix in `linsolve` (`[A B]`).
const MAX_COLS: usize = 48;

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

fn text(a: &Arg) -> Option<String> {
    match a {
        Arg::Text(t) => Some(t.to_ascii_lowercase()),
        _ => None,
    }
}

fn zeros(r: usize, c: usize) -> R<SymArray> {
    if r == 0 || c == 0 {
        return Ok(SymArray::empty(r, c));
    }
    SymArray::from_vec(vec![Expr::int(0); r * c], &[r, c])
}

fn columns_to_array(cols: &[Vec<Expr>], rows: usize) -> R<SymArray> {
    if cols.is_empty() || rows == 0 {
        return Ok(SymArray::empty(rows, cols.len()));
    }
    let data: Vec<Expr> = cols.iter().flatten().cloned().collect();
    SymArray::from_vec(data, &[rows, cols.len()])
}

// ---------------------------------------------------------------- elimination

/// Reduced row echelon form and the pivot columns (0-based).
pub struct Echelon {
    pub rows: Vec<Vec<Expr>>,
    pub pivots: Vec<usize>,
}

// Port of the one-step Bareiss update in SymPy matrices/determinant.py `_det_bareiss` (BSD-3-Clause, see notices/SYMPY-LICENSE.txt), as Gauss-Jordan with column skipping.
/// Fraction-free Gauss-Jordan on all columns, then each pivot row divided by its pivot.
/// Rows past the rank come back as exact zeros.
#[allow(clippy::needless_range_loop)] // row/column indices are the algorithm
pub fn echelon(mut m: Vec<Vec<Expr>>, ctx: &Context) -> R<Echelon> {
    let nr = m.len();
    let nc = m.first().map(Vec::len).unwrap_or(0);
    let lim = &ctx.limits;
    let mut prev = Expr::int(1);
    let mut pivots = Vec::new();
    let mut r = 0usize;
    for c in 0..nc {
        if r == nr {
            break;
        }
        ctx.check_cancel()?;
        let mut at = None;
        for (i, row) in m.iter_mut().enumerate().skip(r) {
            ctx.check_cancel()?;
            let (s, z) = la_norm_zero(&row[c], ctx)?;
            row[c] = if z { Expr::int(0) } else { s };
            if !z {
                at = Some(i);
                break;
            }
        }
        let Some(at) = at else {
            continue;
        };
        m.swap(at, r);
        let pivot = m[r][c].clone();
        let prow = m[r].clone();
        for i in 0..nr {
            if i == r {
                continue;
            }
            ctx.check_cancel()?;
            let f = m[i][c].clone();
            let old = std::mem::take(&mut m[i]);
            let mut new_row = Vec::with_capacity(nc);
            for (j, oj) in old.iter().enumerate() {
                if j == c {
                    new_row.push(Expr::int(0));
                    continue;
                }
                let left = try_mul(&pivot, oj, lim)?;
                let right = if f.is_zero() || prow[j].is_zero() {
                    Expr::int(0)
                } else {
                    try_mul(&f, &prow[j], lim)?
                };
                let num = try_sub(&left, &right, lim)?;
                new_row.push(la_norm(&try_div(&num, &prev, lim)?, ctx)?);
            }
            m[i] = new_row;
        }
        prev = pivot;
        pivots.push(c);
        r += 1;
    }
    // divide each pivot row by its pivot; rows past the rank are zero
    for (k, &pc) in pivots.iter().enumerate() {
        ctx.check_cancel()?;
        let p = m[k][pc].clone();
        for j in 0..nc {
            m[k][j] = if j == pc {
                Expr::int(1)
            } else if j < pc {
                Expr::int(0)
            } else {
                la_norm(&try_div(&m[k][j], &p, lim)?, ctx)?
            };
        }
    }
    for row in m.iter_mut().skip(pivots.len()) {
        for e in row.iter_mut() {
            *e = Expr::int(0);
        }
    }
    Ok(Echelon { rows: m, pivots })
}

fn echelon_of(a: &SymArray, ctx: &Context) -> R<Echelon> {
    echelon(la_to_rows(a), ctx)
}

/// `rank(A)`.
pub fn rank(a: &SymArray, ctx: &Context) -> R<usize> {
    if a.rows() == 0 || a.cols() == 0 {
        return Ok(0);
    }
    Ok(echelon_of(a, ctx)?.pivots.len())
}

/// `rref(A)` and the pivot columns (0-based).
pub fn rref(a: &SymArray, ctx: &Context) -> R<(SymArray, Vec<usize>)> {
    if a.rows() == 0 || a.cols() == 0 {
        return Ok((a.clone(), Vec::new()));
    }
    let e = echelon_of(a, ctx)?;
    Ok((la_from_rows(&e.rows)?, e.pivots))
}

/// `null(A)`: one basis vector per free column, that column's entry 1 (SymPy `nullspace`);
/// `Empty sym: 1-by-0` when there is none (doc page).
pub fn null(a: &SymArray, ctx: &Context) -> R<SymArray> {
    let n = a.cols();
    if a.rows() == 0 {
        let mut cols = Vec::with_capacity(n);
        for f in 0..n {
            let mut v = vec![Expr::int(0); n];
            v[f] = Expr::int(1);
            cols.push(v);
        }
        return columns_to_array(&cols, n);
    }
    if n == 0 {
        return Ok(SymArray::empty(0, 0));
    }
    let e = echelon_of(a, ctx)?;
    let mut cols = Vec::new();
    for f in (0..n).filter(|c| !e.pivots.contains(c)) {
        let mut v = vec![Expr::int(0); n];
        v[f] = Expr::int(1);
        for (k, &pc) in e.pivots.iter().enumerate() {
            v[pc] = try_mul(&Expr::int(-1), &e.rows[k][f], &ctx.limits)?;
        }
        cols.push(v);
    }
    if cols.is_empty() {
        // doc (null(sym(hilb(3)))): a full-rank matrix gives `Empty sym: 1-by-0`
        return Ok(SymArray::empty(1, 0));
    }
    columns_to_array(&cols, n)
}

/// `colspace(A)`: the nonzero rows of `rref(A.')`, as columns.
pub fn colspace(a: &SymArray, ctx: &Context) -> R<SymArray> {
    let m = a.rows();
    if m == 0 || a.cols() == 0 {
        return Ok(SymArray::empty(m, 0));
    }
    let t = array::transpose(a)?;
    let e = echelon_of(&t, ctx)?;
    let r = e.pivots.len();
    columns_to_array(&e.rows[..r], m)
}

// ---------------------------------------------------------------- orth

fn conj_of(e: &Expr, real: bool, ctx: &Context) -> R<Expr> {
    if real {
        Ok(e.clone())
    } else {
        elem::conj_ctx(e, ctx)
    }
}

fn inner(u: &[Expr], v: &[Expr], real: bool, ctx: &Context) -> R<Expr> {
    let mut acc = Expr::int(0);
    for (x, y) in u.iter().zip(v) {
        let t = try_mul(&conj_of(x, real, ctx)?, y, &ctx.limits)?;
        acc = try_add(&acc, &t, &ctx.limits)?;
    }
    Ok(acc)
}

/// `orth(A[, 'real'][, 'skipnormalization'])`: Gram-Schmidt on the columns of `A`; a column
/// that becomes zero is dependent and dropped.
pub fn orth(a: &SymArray, real: bool, skip_norm: bool, ctx: &Context) -> R<SymArray> {
    let m = a.rows();
    let rows = la_to_rows(a);
    let lim = &ctx.limits;
    let mut basis: Vec<Vec<Expr>> = Vec::new();
    let mut sq: Vec<Expr> = Vec::new();
    for c in 0..a.cols() {
        ctx.check_cancel()?;
        let col: Vec<Expr> = rows.iter().map(|r| r[c].clone()).collect();
        let mut v = col.clone();
        for (b, bb) in basis.iter().zip(&sq) {
            let coef = try_div(&inner(b, &col, real, ctx)?, bb, lim)?;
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
                "Cannot orthogonalize with 'real': isotropic vector has zero inner product.",
            ));
        }
        basis.push(v);
        sq.push(nn);
    }
    let mut out = Vec::with_capacity(basis.len());
    for (b, bb) in basis.iter().zip(&sq) {
        if skip_norm {
            out.push(b.clone());
            continue;
        }
        let s = elem::sqrt_ctx(bb, ctx)?;
        let mut col = Vec::with_capacity(m);
        for e in b {
            col.push(la_norm(&try_div(e, &s, lim)?, ctx)?);
        }
        out.push(col);
    }
    columns_to_array(&out, m)
}

// ---------------------------------------------------------------- adjoint, charpoly

fn require_square(a: &SymArray) -> R<usize> {
    if a.is_matrix() && a.rows() == a.cols() {
        la_check_dim(a.rows())?;
        Ok(a.rows())
    } else {
        Err(invalid(NEED_SQUARE))
    }
}

/// `adjoint(A)`: transposed cofactor matrix, `adj(A)(i,j) = (-1)^(i+j) det(A without row j, column i)`.
#[allow(clippy::needless_range_loop)] // row/column indices are the algorithm
pub fn adjoint(a: &SymArray, ctx: &mut Context) -> R<SymArray> {
    let n = require_square(a)?;
    if n == 0 {
        return Ok(SymArray::empty(0, 0));
    }
    if n == 1 {
        return Ok(SymArray::scalar(Expr::int(1)));
    }
    let rows = la_to_rows(a);
    let mut out = vec![vec![Expr::int(0); n]; n];
    for i in 0..n {
        for j in 0..n {
            ctx.check_cancel()?;
            let minor: Vec<Vec<Expr>> = rows
                .iter()
                .enumerate()
                .filter(|(r, _)| *r != j)
                .map(|(_, row)| {
                    row.iter()
                        .enumerate()
                        .filter(|(c, _)| *c != i)
                        .map(|(_, e)| e.clone())
                        .collect()
                })
                .collect();
            let d = crate::linsolve::det(&la_from_rows(&minor)?, ctx)?;
            let d = d.data[0].clone();
            let signed = if (i + j) % 2 == 1 {
                try_mul(&Expr::int(-1), &d, &ctx.limits)?
            } else {
                d
            };
            out[i][j] = expand_norm(&signed, ctx)?;
        }
    }
    la_from_rows(&out)
}

fn expand_norm(e: &Expr, ctx: &Context) -> R<Expr> {
    poly::simplify_fraction(e, true, ctx)
}

// Port of SymPy matrices/determinant.py `_charpoly` / `_berkowitz_vector` (BSD-3-Clause, see notices/SYMPY-LICENSE.txt).
/// Characteristic polynomial coefficients `det(x*I - A)`, highest degree first (Berkowitz,
/// division-free).
#[allow(clippy::needless_range_loop)] // row/column indices are the algorithm
pub fn charpoly_coeffs(a: &SymArray, ctx: &Context) -> R<Vec<Expr>> {
    let n = require_square(a)?;
    if n == 0 {
        return Ok(vec![Expr::int(1)]);
    }
    let rows = la_to_rows(a);
    let lim = &ctx.limits;
    let neg = |e: &Expr| try_mul(&Expr::int(-1), e, lim);
    let mut c = vec![Expr::int(1), expand_norm(&neg(&rows[n - 1][n - 1])?, ctx)?];
    for k in (0..n - 1).rev() {
        ctx.check_cancel()?;
        let m = n - k - 1; // size of the trailing block A1
        let a00 = &rows[k][k];
        let rvec: Vec<Expr> = (k + 1..n).map(|j| rows[k][j].clone()).collect();
        let mut v: Vec<Expr> = (k + 1..n).map(|i| rows[i][k].clone()).collect();
        let mut t = Vec::with_capacity(m + 2);
        t.push(Expr::int(1));
        t.push(neg(a00)?);
        for p in 0..m {
            ctx.check_cancel()?;
            let mut dot = Expr::int(0);
            for (x, y) in rvec.iter().zip(&v) {
                dot = try_add(&dot, &try_mul(x, y, lim)?, lim)?;
            }
            t.push(expand_norm(&neg(&dot)?, ctx)?);
            if p + 1 < m {
                let mut nv = Vec::with_capacity(m);
                for i in k + 1..n {
                    let mut s = Expr::int(0);
                    for (jj, vj) in v.iter().enumerate() {
                        s = try_add(&s, &try_mul(&rows[i][k + 1 + jj], vj, lim)?, lim)?;
                    }
                    nv.push(expand_norm(&s, ctx)?);
                }
                v = nv;
            }
        }
        let mut nc = Vec::with_capacity(m + 2);
        for i in 0..m + 2 {
            let mut s = Expr::int(0);
            for (j, cj) in c.iter().enumerate().take(i.min(m) + 1) {
                s = try_add(&s, &try_mul(&t[i - j], cj, lim)?, lim)?;
            }
            nc.push(expand_norm(&s, ctx)?);
        }
        c = nc;
    }
    Ok(c)
}

/// `charpoly(A, x)`: `sum c(k) * x^(n-k)`, expanded.
pub fn charpoly_in(a: &SymArray, var: &Expr, ctx: &Context) -> R<Expr> {
    let c = charpoly_coeffs(a, ctx)?;
    let n = c.len() - 1;
    let lim = &ctx.limits;
    let mut acc = Expr::int(0);
    for (k, ck) in c.iter().enumerate() {
        let p = try_pow(var, &Expr::int((n - k) as i64), lim)?;
        acc = try_add(&acc, &try_mul(ck, &p, lim)?, lim)?;
    }
    expand_norm(&acc, ctx)
}

// ---------------------------------------------------------------- pinv

fn ctranspose_ctx(a: &SymArray, ctx: &Context) -> R<SymArray> {
    let t = array::transpose(a)?;
    t.map(|e| elem::conj_ctx(e, ctx))
}

fn mtimes(a: &SymArray, b: &SymArray, ctx: &Context) -> R<SymArray> {
    let p = array::mtimes(a, b, &ctx.limits, Some(&ctx.cancel))?;
    p.map(|e| la_norm(e, ctx))
}

/// `pinv(A)` through the full-rank factorization `A = F*G` (`F` = pivot columns of `A`,
/// `G` = nonzero rows of `rref(A)`): `pinv(A) = G'*inv(G*G')*inv(F'*F)*F'`.
pub fn pinv(a: &SymArray, ctx: &mut Context) -> R<SymArray> {
    let (m, n) = (a.rows(), a.cols());
    if m == 0 || n == 0 {
        return Ok(SymArray::empty(n, m));
    }
    let e = echelon_of(a, ctx)?;
    let r = e.pivots.len();
    if r == 0 {
        return zeros(n, m);
    }
    let rows = la_to_rows(a);
    let f_rows: Vec<Vec<Expr>> = rows
        .iter()
        .map(|row| e.pivots.iter().map(|&c| row[c].clone()).collect())
        .collect();
    let f = la_from_rows(&f_rows)?;
    let g = la_from_rows(&e.rows[..r])?;
    let fh = ctranspose_ctx(&f, ctx)?;
    let gh = ctranspose_ctx(&g, ctx)?;
    let ggh = mtimes(&g, &gh, ctx)?;
    let fhf = mtimes(&fh, &f, ctx)?;
    // inv(F'*F)*F' = (F'*F) \ F'
    let right = crate::linsolve::mldivide(&fhf, &fh, ctx)?;
    // G'*inv(G*G') = (G*G' \ G)'' conjugated: G*G' is Hermitian, so (G*G') \ G then ' gives it.
    let left_t = crate::linsolve::mldivide(&ggh, &g, ctx)?;
    let left = ctranspose_ctx(&left_t, ctx)?;
    let out = mtimes(&left, &right, ctx)?;
    out.map(|x| la_norm(x, ctx))
}

// ---------------------------------------------------------------- norm, cond

/// The `p` argument of `norm` / `cond`.
#[derive(Clone, Debug, PartialEq)]
pub enum NormP {
    Two,
    One,
    Inf,
    NegInf,
    Fro,
    Num(Expr),
}

fn norm_p(a: Option<&Arg>, ctx: &Context) -> R<NormP> {
    let Some(a) = a else {
        return Ok(NormP::Two);
    };
    if let Some(t) = text(a) {
        return match t.as_str() {
            "fro" => Ok(NormP::Fro),
            "inf" => Ok(NormP::Inf),
            _ => Err(invalid(
                "Second argument must be 1, 2, Inf, -Inf, 'fro', or a positive number.",
            )),
        };
    }
    let s = to_sym(a, ctx)?;
    if !s.is_scalar() {
        return Err(invalid("Second argument must be a scalar."));
    }
    let e = s.data[0].clone();
    if e == Expr::inf() {
        return Ok(NormP::Inf);
    }
    if let Some(n) = e.as_number() {
        if n.float.is_none() && n.is_integer() {
            if e == Expr::int(1) {
                return Ok(NormP::One);
            }
            if e == Expr::int(2) {
                return Ok(NormP::Two);
            }
        }
        // Doc range: a positive real p (plus the special values above and -Inf).
        if n.sign() != Some(1) {
            return Err(invalid(
                "Second argument must be 1, 2, Inf, -Inf, 'fro', or a positive number.",
            ));
        }
        return Ok(NormP::Num(e));
    }
    let neg = try_mul(&Expr::int(-1), &e, &ctx.limits)?;
    if neg == Expr::inf() {
        return Ok(NormP::NegInf);
    }
    Err(invalid(
        "Second argument must be 1, 2, Inf, -Inf, 'fro', or a positive number.",
    ))
}

/// `abs` with an integer power pulled out: `abs(1/a)` prints `1/abs(a)` as on the doc page.
fn abs_of(e: &Expr, ctx: &Context) -> R<Expr> {
    if let Node::Pow(b, x) = e.node()
        && let Some(n) = x.as_number()
        && n.float.is_none()
        && n.is_integer()
        && b.as_number().is_none()
    {
        let ab = elem::abs_ctx(b, ctx)?;
        return try_pow(&ab, x, &ctx.limits);
    }
    elem::abs_ctx(e, ctx)
}

fn abs_all(v: &[Expr], ctx: &Context) -> R<Vec<Expr>> {
    v.iter().map(|e| abs_of(e, ctx)).collect()
}

fn sum(v: &[Expr], ctx: &Context) -> R<Expr> {
    let mut acc = Expr::int(0);
    for e in v {
        acc = try_add(&acc, e, &ctx.limits)?;
    }
    Ok(acc)
}

/// `max(...)` / `min(...)` of norm candidates: numbers are compared exactly by value and
/// collapse to one; symbolic candidates stay as an unevaluated `max(...)` (doc:
/// `max(|Vx|, |Vy|, |Vz|)`, `max(|a|, 1)`), duplicates removed, first appearance order.
fn max_min(is_max: bool, v: Vec<Expr>, ctx: &Context) -> R<Expr> {
    let mut sym: Vec<Expr> = Vec::new();
    let mut best: Option<Expr> = None;
    for e in v {
        if e.as_number().is_some() || !has_free(&e) {
            if let Some(b) = &best {
                let arr = SymArray::from_vec(vec![b.clone(), e.clone()], &[1, 2])?;
                match elem::max_min1(is_max, &arr, ctx) {
                    Ok(r) => best = Some(r.data[0].clone()),
                    Err(_) => {
                        if !sym.contains(&e) {
                            sym.push(e);
                        }
                    }
                }
            } else {
                best = Some(e);
            }
        } else if !sym.contains(&e) {
            sym.push(e);
        }
    }
    if sym.is_empty() {
        return Ok(best.unwrap_or_else(|| Expr::int(0)));
    }
    sym.extend(best);
    if sym.len() == 1 {
        return Ok(sym.swap_remove(0));
    }
    Ok(Expr::call(if is_max { "max" } else { "min" }, sym))
}

fn has_free(e: &Expr) -> bool {
    !crate::assume::symbols(e).is_empty()
}

fn sqrt(e: &Expr, ctx: &Context) -> R<Expr> {
    elem::sqrt_ctx(e, ctx)
}

fn sum_abs_pow(v: &[Expr], p: &Expr, ctx: &Context) -> R<Expr> {
    let mut terms = Vec::with_capacity(v.len());
    for a in abs_all(v, ctx)? {
        terms.push(try_pow(&a, p, &ctx.limits)?);
    }
    sum(&terms, ctx)
}

/// Vector norm.
fn vector_norm(v: &[Expr], p: &NormP, ctx: &Context) -> R<Expr> {
    if v.is_empty() {
        return Ok(Expr::int(0));
    }
    let lim = &ctx.limits;
    match p {
        NormP::One => sum(&abs_all(v, ctx)?, ctx),
        NormP::Two | NormP::Fro => sqrt(&sum_abs_pow(v, &Expr::int(2), ctx)?, ctx),
        NormP::Inf => max_min(true, abs_all(v, ctx)?, ctx),
        NormP::NegInf => max_min(false, abs_all(v, ctx)?, ctx),
        NormP::Num(p) => {
            let s = sum_abs_pow(v, p, ctx)?;
            try_pow(&s, &try_div(&Expr::int(1), p, lim)?, lim)
        }
    }
}

/// Largest of closed-form values: decided numerically when every value is a number.
fn largest(vals: Vec<Expr>, ctx: &Context) -> R<Expr> {
    let mut best: Option<(f64, usize)> = None;
    for (k, v) in vals.iter().enumerate() {
        // a root object (irreducible cubic, degree >= 5) is evaluated first
        let at = match crate::rootof::root_value(v, 128, ctx) {
            Ok(Some(n)) => Expr::num(n),
            Err(SymError::Cancelled) => return Err(SymError::Cancelled),
            _ => v.clone(),
        };
        match crate::convert::to_complex(&at, &ctx.limits) {
            Ok((re, _)) if re.is_finite() => {
                if best.is_none_or(|(b, _)| re > b) {
                    best = Some((re, k));
                }
            }
            _ => return max_min(true, vals, ctx),
        }
    }
    match best {
        Some((_, k)) => Ok(vals[k].clone()),
        None => Ok(Expr::int(0)),
    }
}

/// Matrix 2-norm: `sqrt(max eigenvalue of A'*A)` from the roots of its characteristic polynomial.
fn matrix_two_norm(a: &SymArray, ctx: &mut Context) -> R<Expr> {
    let ah = ctranspose_ctx(a, ctx)?;
    // the smaller Gram matrix has the same nonzero eigenvalues
    let g = if a.rows() < a.cols() {
        mtimes(a, &ah, ctx)?
    } else {
        mtimes(&ah, a, ctx)?
    };
    let vals = if g.rows() == 1 {
        vec![g.data[0].clone()]
    } else if g.rows() == 2 {
        // Hermitian 2x2 Gram matrix: the larger eigenvalue is (t + sqrt(t^2 - 4*d))/2
        let d = crate::linsolve::det(&g, ctx)?.data[0].clone();
        let lim = &ctx.limits;
        let t = la_norm(&try_add(&g.data[0], &g.data[3], lim)?, ctx)?;
        let disc = expand_norm(
            &try_sub(
                &try_mul(&t, &t, lim)?,
                &try_mul(&Expr::int(4), &d, lim)?,
                lim,
            )?,
            ctx,
        )?;
        let top = try_add(&t, &sqrt(&disc, ctx)?, lim)?;
        vec![la_norm(&try_div(&top, &Expr::int(2), lim)?, ctx)?]
    } else {
        gram_eigenvalues(&g, ctx)?
    };
    if vals.is_empty() {
        return Ok(Expr::int(0));
    }
    let m = largest(vals, ctx)?;
    let s = sqrt(&m, ctx)?;
    // numeric radicals: simplify picks the doc's form (sqrt(3)/6, not (1/12)^(1/2))
    if crate::rootof::root_objects(&s).is_empty() && !has_free(&s) {
        let opts = crate::simplify::SimplifyOpts::default();
        if let Ok(r) = crate::simplify::simplify_expr(&s, &opts, ctx) {
            return Ok(r);
        }
    }
    Ok(s)
}

/// Eigenvalues of a Gram matrix: `solve` on its characteristic polynomial; when `solve`
/// gives up, the root objects `root(p, z, k)` stand for them.
fn gram_eigenvalues(g: &SymArray, ctx: &Context) -> R<Vec<Expr>> {
    let var = fresh_var(g);
    let p = charpoly_in(g, &var, ctx)?;
    let Node::Sym(name) = var.node() else {
        return Err(invalid("internal: fresh variable"));
    };
    let name = name.to_string();
    let opts = crate::solve::SolveOpts::default();
    match crate::solve::solve_expr(&p, &name, &opts, ctx) {
        Ok((sols, _, _)) if !sols.is_empty() => {
            let mut vals = Vec::with_capacity(sols.len());
            for s in sols {
                vals.push(la_norm(&s, ctx)?);
            }
            Ok(vals)
        }
        Err(SymError::Cancelled) => Err(SymError::Cancelled),
        _ => Ok((1..=g.rows())
            .map(|k| Expr::call("root", vec![p.clone(), var.clone(), Expr::int(k as i64)]))
            .collect()),
    }
}

fn fresh_var(g: &SymArray) -> Expr {
    let mut used: Vec<String> = Vec::new();
    for e in g.data.iter() {
        used.extend(crate::assume::symbols(e).iter().map(|s| s.to_string()));
    }
    let mut k = 0usize;
    loop {
        let name = if k == 0 {
            "z_la".to_string()
        } else {
            format!("z_la{k}")
        };
        if !used.contains(&name) {
            return Expr::sym(&name);
        }
        k += 1;
    }
}

/// `norm(v|A, p)`.
pub fn norm(a: &SymArray, p: &NormP, ctx: &mut Context) -> R<Expr> {
    if !a.is_matrix() {
        if *p == NormP::Fro {
            return vector_norm(&a.data, p, ctx);
        }
        return Err(invalid(NEED_2D));
    }
    let (m, n) = (a.rows(), a.cols());
    if m == 1 || n == 1 || m == 0 || n == 0 {
        return vector_norm(&a.data, p, ctx);
    }
    la_check_dim(m)?;
    la_check_dim(n)?;
    let rows = la_to_rows(a);
    match p {
        NormP::Fro => vector_norm(&a.data, p, ctx),
        NormP::One => {
            let mut sums = Vec::with_capacity(n);
            for j in 0..n {
                let col: Vec<Expr> = rows.iter().map(|r| r[j].clone()).collect();
                sums.push(sum(&abs_all(&col, ctx)?, ctx)?);
            }
            max_min(true, sums, ctx)
        }
        NormP::Inf => {
            let mut sums = Vec::with_capacity(m);
            for r in &rows {
                sums.push(sum(&abs_all(r, ctx)?, ctx)?);
            }
            max_min(true, sums, ctx)
        }
        NormP::Two => matrix_two_norm(a, ctx),
        _ => Err(invalid(
            "The only matrix norms available are 1, 2, Inf, and 'fro'.",
        )),
    }
}

/// `cond(A, p) = norm(A, p) * norm(inv(A), p)`; `Inf` for a singular matrix.
pub fn cond(a: &SymArray, p: &NormP, ctx: &mut Context) -> R<Expr> {
    let n = require_square(a)?;
    if n == 0 {
        return Ok(Expr::int(0));
    }
    if rank(a, ctx)? < n {
        return Ok(Expr::inf());
    }
    let ia = crate::linsolve::inv(a, ctx)?;
    let x = norm(a, p, ctx)?;
    let y = norm(&ia, p, ctx)?;
    let prod = try_mul(&x, &y, &ctx.limits)?;
    if *p == NormP::Two && crate::rootof::root_objects(&prod).is_empty() && !has_free(&prod) {
        let opts = crate::simplify::SimplifyOpts::default();
        if let Ok(r) = crate::simplify::simplify_expr(&prod, &opts, ctx) {
            return Ok(r);
        }
    }
    Ok(prod)
}

// ---------------------------------------------------------------- linsolve

/// `linsolve(A, B)`: `A\B` for a nonsingular square `A`; otherwise a particular solution from
/// `rref([A B])` with free unknowns 0 and the doc's rank-deficient warning, or `Inf` and the
/// inconsistent warning. The second value is `1/cond(A, 1)` for square `A`, else `rank(A)`.
///
/// `want_r` false (one output) skips the second value: its `cond` (an `inv` and more
/// elimination) must not make a valid solve fail on a limit; `Expr::int(0)` stands in.
pub fn linsolve(
    a: &SymArray,
    b: &SymArray,
    want_r: bool,
    ctx: &mut Context,
) -> R<(SymArray, Expr)> {
    if !a.is_matrix() || !b.is_matrix() {
        return Err(invalid(NEED_2D));
    }
    let (m, n, k) = (a.rows(), a.cols(), b.cols());
    if b.rows() != m {
        return Err(invalid("Matrix dimensions must agree."));
    }
    la_check_dim(m)?;
    la_check_dim(n)?;
    if n + k > MAX_COLS {
        return Err(invalid("Symbolic matrix division exceeds the size limit."));
    }
    let mut aug = la_to_rows(a);
    let br = la_to_rows(b);
    for (row, extra) in aug.iter_mut().zip(br) {
        row.extend(extra);
    }
    let e = if m == 0 {
        Echelon {
            rows: Vec::new(),
            pivots: Vec::new(),
        }
    } else {
        echelon(aug, ctx)?
    };
    let rank_a = e.pivots.iter().filter(|&&c| c < n).count();
    let square = m == n;
    let second = |ctx: &mut Context| -> R<Expr> {
        if !want_r {
            return Ok(Expr::int(0));
        }
        if !square {
            return Ok(Expr::int(rank_a as i64));
        }
        if rank_a < n {
            return Ok(Expr::int(0));
        }
        let c = cond(a, &NormP::One, ctx)?;
        try_div(&Expr::int(1), &c, &ctx.limits)
    };
    if e.pivots.iter().any(|&c| c >= n) {
        ctx.warnings.push(INCONSISTENT.to_string());
        let x = if n == 0 || k == 0 {
            SymArray::empty(n, k)
        } else {
            SymArray::from_vec(vec![Expr::inf(); n * k], &[n, k])?
        };
        let r = second(ctx)?;
        return Ok((x, r));
    }
    if square && rank_a == n {
        let x = crate::linsolve::mldivide(a, b, ctx)?;
        let r = second(ctx)?;
        return Ok((x, r));
    }
    if rank_a < n {
        ctx.warnings.push(RANK_DEFICIENT.to_string());
    }
    let mut cols = Vec::with_capacity(k);
    for c in 0..k {
        let mut x = vec![Expr::int(0); n];
        for (row, &pc) in e.pivots.iter().enumerate() {
            x[pc] = e.rows[row][n + c].clone();
        }
        cols.push(x);
    }
    let x = columns_to_array(&cols, n)?;
    let r = second(ctx)?;
    Ok((x, r))
}

// ---------------------------------------------------------------- registry entry points

fn sym1(a: SymArray) -> R<Vec<Out>> {
    Ok(vec![Arg::Sym(a)])
}

pub fn rank_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    if !a.is_matrix() {
        return Err(invalid(NEED_2D));
    }
    // rank needs no inverse: the wider `[A B]` bound applies (doc example: rank(hilb(15))).
    let big = a.rows().max(a.cols());
    if big > MAX_COLS {
        return Err(invalid(&format!(
            "Symbolic matrix dimension {big} exceeds the limit of {MAX_COLS}."
        )));
    }
    Ok(vec![Arg::scalar_f64(rank(&a, ctx)? as f64)])
}

pub fn rref_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 1)?;
    let a = matrix_arg(&args[0], ctx)?;
    let (r, p) = rref(&a, ctx)?;
    let mut out = vec![Arg::Sym(r)];
    if nargout >= 2 {
        out.push(Arg::Double {
            dims: vec![1, p.len()],
            re: p.iter().map(|&c| (c + 1) as f64).collect(),
            im: None,
        });
    }
    Ok(out)
}

pub fn null_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 1)?;
    let a = matrix_arg(&args[0], ctx)?;
    sym1(null(&a, ctx)?)
}

pub fn colspace_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 1)?;
    let a = matrix_arg(&args[0], ctx)?;
    sym1(colspace(&a, ctx)?)
}

pub fn orth_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 3)?;
    let a = matrix_arg(&args[0], ctx)?;
    let (mut real, mut skip) = (false, false);
    for o in &args[1..] {
        match text(o).as_deref() {
            Some("real") => real = true,
            Some("skipnormalization") => skip = true,
            _ => {
                return Err(invalid("Options must be 'real' or 'skipnormalization'."));
            }
        }
    }
    sym1(orth(&a, real, skip, ctx)?)
}

pub fn adjoint_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 1)?;
    let a = to_sym(&args[0], ctx)?;
    sym1(adjoint(&a, ctx)?)
}

pub fn charpoly_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    if args.len() == 2 {
        let v = to_sym(&args[1], ctx)?;
        if !v.is_scalar() {
            return Err(invalid("Second argument must be a scalar."));
        }
        return sym1(SymArray::scalar(charpoly_in(&a, &v.data[0], ctx)?));
    }
    let c = charpoly_coeffs(&a, ctx)?;
    let n = c.len();
    sym1(SymArray::from_vec(c, &[1, n])?)
}

pub fn pinv_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 1)?;
    let a = matrix_arg(&args[0], ctx)?;
    sym1(pinv(&a, ctx)?)
}

pub fn norm_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let p = norm_p(args.get(1), ctx)?;
    sym1(SymArray::scalar(norm(&a, &p, ctx)?))
}

pub fn cond_fn(args: &[Arg], ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 1, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let p = norm_p(args.get(1), ctx)?;
    if matches!(p, NormP::NegInf | NormP::Num(_)) {
        return Err(invalid(
            "The only matrix norms available are 1, 2, Inf, and 'fro'.",
        ));
    }
    sym1(SymArray::scalar(cond(&a, &p, ctx)?))
}

pub fn linsolve_fn(args: &[Arg], nargout: usize, ctx: &mut Context) -> R<Vec<Out>> {
    nargs(args, 2, 2)?;
    let a = to_sym(&args[0], ctx)?;
    let b = to_sym(&args[1], ctx)?;
    let (x, r) = linsolve(&a, &b, nargout >= 2, ctx)?;
    let mut out = vec![Arg::Sym(x)];
    if nargout >= 2 {
        out.push(Arg::Sym(SymArray::scalar(r)));
    }
    Ok(out)
}
