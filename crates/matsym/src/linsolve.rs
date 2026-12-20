//! Square symbolic `det`, `inv`, `\` and `/`.
//!
//! `A\B` uses Cramer's rule with cofactor determinants for `n <= 3`, else fraction-free
//! Gauss-Jordan on `[A B]`. `A/B` is `(B.' \ A.')'`.
//! `inv(A)` is `A \ eye(n)`. `sin` / `cos` of symbols stay opaque generators, which
//! `poly::simplify_fraction` already treats that way.

use crate::SymError;
use crate::array::{self, BinOp, SymArray};
use crate::eval::Context;
use crate::expr::{Expr, Node, try_add, try_div, try_mul, try_sub};
use crate::float;
use crate::poly;

const MAX_DIM: usize = 12;
const INCONSISTENT: &str = "Solution does not exist because the system is inconsistent.";
const NEED_SQUARE: &str = "Matrix must be square.";
const NON_SQUARE_LEFT: &str =
    "Matrix left division with a non-square divisor is not supported yet.";
const NON_SQUARE_RIGHT: &str =
    "Matrix right division with a non-square divisor is not supported yet.";
/// `core.tsv` locks this wording for a scalar divided by a non-scalar (`x/[1, 2]`).
const NON_SCALAR_RIGHT: &str =
    "Matrix right division with a non-scalar divisor is not supported yet.";
const DIMS: &str = "Matrix dimensions must agree.";

fn invalid(m: &str) -> SymError {
    SymError::Invalid(m.to_string())
}

fn norm(e: &Expr, ctx: &Context) -> Result<Expr, SymError> {
    poly::simplify_fraction(e, false, ctx)
}

fn square_side(a: &SymArray) -> Option<usize> {
    if a.is_matrix() && a.rows() == a.cols() {
        Some(a.rows())
    } else {
        None
    }
}

fn require_square(a: &SymArray) -> Result<usize, SymError> {
    square_side(a).ok_or_else(|| invalid(NEED_SQUARE))
}

fn check_dim(n: usize) -> Result<(), SymError> {
    if n > MAX_DIM {
        return Err(invalid(&format!(
            "Symbolic matrix dimension {n} exceeds the limit of {MAX_DIM}."
        )));
    }
    Ok(())
}

/// Column-major array to rows. `0-by-k` yields no rows.
fn to_rows(a: &SymArray) -> Vec<Vec<Expr>> {
    let (r, c) = (a.rows(), a.cols());
    let mut rows = Vec::with_capacity(r);
    for i in 0..r {
        let mut row = Vec::with_capacity(c);
        for j in 0..c {
            row.push(a.data[i + j * r].clone());
        }
        rows.push(row);
    }
    rows
}

fn from_rows(rows: &[Vec<Expr>]) -> Result<SymArray, SymError> {
    let n = rows.len();
    let k = rows.first().map(Vec::len).unwrap_or(0);
    if n == 0 || k == 0 {
        return Ok(SymArray::empty(n, k));
    }
    let mut cols = vec![Vec::with_capacity(n); k];
    for row in rows {
        for (col, entry) in cols.iter_mut().zip(row.iter()) {
            col.push(entry.clone());
        }
    }
    let data: Vec<Expr> = cols.into_iter().flatten().collect();
    SymArray::from_vec(data, &[n, k])
}

fn inf_matrix(rows: usize, cols: usize) -> Result<SymArray, SymError> {
    if rows == 0 || cols == 0 {
        return Ok(SymArray::empty(rows, cols));
    }
    SymArray::from_vec(vec![Expr::inf(); rows * cols], &[rows, cols])
}

fn eye(n: usize) -> Result<SymArray, SymError> {
    if n == 0 {
        return Ok(SymArray::empty(0, 0));
    }
    let mut data = vec![Expr::int(0); n * n];
    for i in 0..n {
        data[i + i * n] = Expr::int(1);
    }
    SymArray::from_vec(data, &[n, n])
}

/// Rational function of the symbols: numbers, symbols, `+` `*`, and integer powers.
/// `sin` / `cos` / `pi` are not rational in the symbols, so `det` keeps the built form.
fn is_rational_in_symbols(e: &Expr) -> bool {
    let mut stack = vec![e.clone()];
    while let Some(e) = stack.pop() {
        match e.node() {
            Node::Num(n) => {
                if n.float.is_some() {
                    return false;
                }
            }
            Node::Sym(_) => {}
            Node::Add(v) | Node::Mul(v) => stack.extend(v.iter().cloned()),
            Node::Pow(b, x) => {
                let Some(n) = x.as_number() else {
                    return false;
                };
                if n.float.is_some() || !n.is_integer() {
                    return false;
                }
                stack.push(b.clone());
            }
            _ => return false,
        }
    }
    true
}

fn entries_rational(rows: &[Vec<Expr>]) -> bool {
    rows.iter().flatten().all(is_rational_in_symbols)
}

/// Largest pivot (in nodes) the zero test hands to `simplify`; a bigger undecided pivot counts as nonzero.
const SIMPLIFY_ZERO_MAX_NODES: usize = 2_000;

/// Zero test on a `simplify_fraction` result. Only an exact zero or a zero proven by `simplify`
/// is singular; an undecided value counts as nonzero (SymPy: `diag(exp(10^-250) - 1, 1).inv()`
/// keeps `1/d`). `simplify` runs only when a cheap check cannot show a nonzero value:
/// - a rational function of the symbols after `simplify_fraction` is zero only when it is `0`;
/// - other symbolic entries are evaluated at one fixed point in double precision, and a value
///   clearly away from zero proves a nonzero function (`sin(x)^2 + cos(x)^2 - 1` evaluates to
///   about 1e-16 there and goes on to `simplify`);
/// - a symbol-free entry is nonzero when `vpa` at 32 digits keeps a nonzero digit; `vpa`
///   returns 0 when cancellation leaves no digit at its retry cap (`log(4) - 2*log(2)`, but also
///   `exp(10^-250) - 1`), which is undecided.
fn structural_zero_value(simplified: &Expr, ctx: &Context) -> Result<bool, SymError> {
    if simplified.is_zero() {
        return Ok(true);
    }
    if has_symbol(simplified) {
        if is_rational_in_symbols(simplified) || probe_nonzero(simplified, &ctx.limits) {
            return Ok(false);
        }
    } else if float::vpa_expr(simplified, 32, ctx).is_ok_and(|v| !v.is_zero()) {
        return Ok(false);
    }
    simplify_proves_zero(simplified, ctx)
}

fn simplify_proves_zero(e: &Expr, ctx: &Context) -> Result<bool, SymError> {
    if e.size() > SIMPLIFY_ZERO_MAX_NODES {
        return Ok(false);
    }
    let opts = crate::simplify::SimplifyOpts::default();
    let r = match crate::simplify::simplify_expr(e, &opts, ctx) {
        Ok(r) => r,
        Err(SymError::Cancelled) => return Err(SymError::Cancelled),
        Err(_) => return Ok(false),
    };
    if r.is_zero() {
        return Ok(true);
    }
    // `simplify` keeps `log(4) - 2*log(2)`; the analytic log combination proves it zero.
    match crate::simplify::combine_expr(&r, "log", false, ctx) {
        Ok(c) => Ok(c.is_zero()),
        Err(SymError::Cancelled) => Err(SymError::Cancelled),
        Err(_) => Ok(false),
    }
}

/// `true` when `e` with every symbol at a fixed irrational-looking point evaluates (in double
/// precision) to a finite value clearly away from zero: a proof that `e` is not identically zero.
fn probe_nonzero(e: &Expr, lim: &crate::Limits) -> bool {
    let mut names = crate::assume::symbols(e);
    names.sort();
    names.dedup();
    let mut pairs = Vec::with_capacity(names.len());
    for (k, n) in names.iter().enumerate() {
        let v = 0.3 + ((k as f64 + 1.0) * 0.618_033_988_749_895).fract();
        let Some(r) = crate::convert::exact_rational(v) else {
            return false;
        };
        pairs.push((Expr::sym(n), Expr::num(crate::num::Number::real(r))));
    }
    let Ok(at) = crate::subs::subs_map(e, &pairs) else {
        return false;
    };
    match crate::convert::to_complex(&at, lim) {
        Ok((re, im)) => re.is_finite() && im.is_finite() && re.hypot(im) > 1e-6,
        Err(_) => false,
    }
}

fn is_structural_zero(e: &Expr, ctx: &Context) -> Result<bool, SymError> {
    structural_zero_value(&norm(e, ctx)?, ctx)
}

fn has_symbol(e: &Expr) -> bool {
    let mut stack = vec![e.clone()];
    while let Some(e) = stack.pop() {
        match e.node() {
            Node::Sym(_) => return true,
            other => stack.extend(other.children().cloned()),
        }
    }
    false
}

struct Elim {
    rows: Vec<Vec<Expr>>,
    sign: i8,
}

// Port of the one-step Bareiss update in SymPy matrices/determinant.py `_det_bareiss` (BSD-3-Clause, see notices/SYMPY-LICENSE.txt), applied to every other row (Gauss-Jordan).
/// Fraction-free Gauss-Jordan on the first `n` columns. `None` means a structurally zero pivot column.
fn eliminate(mut m: Vec<Vec<Expr>>, n: usize, ctx: &mut Context) -> Result<Option<Elim>, SymError> {
    if n == 0 {
        return Ok(Some(Elim { rows: m, sign: 1 }));
    }
    let ncols = m.first().map(Vec::len).unwrap_or(0);
    let mut prev = Expr::int(1);
    let mut sign: i8 = 1;
    for col in 0..n {
        ctx.check_cancel()?;
        let mut pivot_at: Option<usize> = None;
        for (r, row) in m.iter_mut().enumerate().skip(col) {
            ctx.check_cancel()?;
            // `simplify_fraction` first. Zero means a numeric zero with no symbols left; a
            // remaining symbol is not tested numerically.
            let simplified = norm(&row[col], ctx)?;
            let zero = structural_zero_value(&simplified, ctx)?;
            row[col] = simplified;
            if !zero {
                pivot_at = Some(r);
                break;
            }
        }
        let Some(pivot_at) = pivot_at else {
            return Ok(None);
        };
        if pivot_at != col {
            m.swap(pivot_at, col);
            sign = -sign;
        }
        let pivot = m[col][col].clone();
        let prow = m[col].clone();
        let factors: Vec<Expr> = (0..n).map(|i| m[i][col].clone()).collect();
        for i in 0..n {
            if i == col {
                continue;
            }
            ctx.check_cancel()?;
            let factor = &factors[i];
            let old = m[i].clone();
            let mut new_row = Vec::with_capacity(ncols);
            for j in 0..ncols {
                if j == col {
                    new_row.push(Expr::int(0));
                    continue;
                }
                let left = try_mul(&pivot, &old[j], &ctx.limits)?;
                let right = try_mul(factor, &prow[j], &ctx.limits)?;
                let num = try_sub(&left, &right, &ctx.limits)?;
                let q = try_div(&num, &prev, &ctx.limits)?;
                new_row.push(norm(&q, ctx)?);
            }
            m[i] = new_row;
        }
        prev = pivot;
    }
    Ok(Some(Elim { rows: m, sign }))
}

fn signed(e: &Expr, sign: i8, ctx: &Context) -> Result<Expr, SymError> {
    if sign < 0 {
        try_mul(&Expr::int(-1), e, &ctx.limits)
    } else {
        Ok(e.clone())
    }
}

fn det_cofactor(rows: &[Vec<Expr>], ctx: &Context) -> Result<Expr, SymError> {
    let lim = &ctx.limits;
    let n = rows.len();
    ctx.check_cancel()?;
    match n {
        0 => Ok(Expr::int(1)),
        1 => Ok(rows[0][0].clone()),
        2 => {
            let pos = try_mul(&rows[0][0], &rows[1][1], lim)?;
            let neg = try_mul(&rows[0][1], &rows[1][0], lim)?;
            try_sub(&pos, &neg, lim)
        }
        _ => {
            let minor = |a: &Expr, b: &Expr, c: &Expr, d: &Expr| -> Result<Expr, SymError> {
                try_sub(&try_mul(a, d, lim)?, &try_mul(b, c, lim)?, lim)
            };
            let m0 = minor(&rows[1][1], &rows[1][2], &rows[2][1], &rows[2][2])?;
            let m1 = minor(&rows[1][0], &rows[1][2], &rows[2][0], &rows[2][2])?;
            let m2 = minor(&rows[1][0], &rows[1][1], &rows[2][0], &rows[2][1])?;
            let t0 = try_mul(&rows[0][0], &m0, lim)?;
            let t1 = try_mul(&rows[0][1], &m1, lim)?;
            let t2 = try_mul(&rows[0][2], &m2, lim)?;
            try_add(&try_sub(&t0, &t1, lim)?, &t2, lim)
        }
    }
}

fn finish_det(built: Expr, rational: bool, ctx: &Context) -> Result<Expr, SymError> {
    if rational {
        norm(&built, ctx)
    } else {
        Ok(built)
    }
}

/// `det(A)` for a square matrix. `n <= 3` uses cofactor expansion; larger `n` uses Bareiss.
pub fn det(a: &SymArray, ctx: &mut Context) -> Result<SymArray, SymError> {
    let n = require_square(a)?;
    check_dim(n)?;
    let rows = to_rows(a);
    let rational = entries_rational(&rows);
    let built = if n <= 3 {
        det_cofactor(&rows, ctx)?
    } else {
        match eliminate(rows, n, ctx)? {
            None => Expr::int(0),
            Some(elim) => signed(&elim.rows[n - 1][n - 1], elim.sign, ctx)?,
        }
    };
    Ok(SymArray::scalar(finish_det(built, rational, ctx)?))
}

/// `A\B` for square `A`. A scalar divisor stays on the elementwise path.
pub fn mldivide(a: &SymArray, b: &SymArray, ctx: &mut Context) -> Result<SymArray, SymError> {
    if a.is_scalar() {
        return array::elementwise(BinOp::LDivide, a, b, &ctx.limits, Some(&ctx.cancel));
    }
    let Some(n) = square_side(a) else {
        return Err(invalid(NON_SQUARE_LEFT));
    };
    check_dim(n)?;
    if !b.is_matrix() || b.rows() != n {
        return Err(invalid(DIMS));
    }
    let k = b.cols();
    if k > MAX_DIM.saturating_mul(4) {
        return Err(invalid("Symbolic matrix division exceeds the size limit."));
    }
    if n == 0 {
        return Ok(SymArray::empty(0, k));
    }
    if n <= 3 {
        return cramer(&to_rows(a), &to_rows(b), ctx);
    }
    let mut rows = to_rows(a);
    let right = to_rows(b);
    for (i, row) in rows.iter_mut().enumerate() {
        row.extend(right[i].iter().cloned());
    }
    let Some(m) = eliminate(rows, n, ctx)?.map(|e| e.rows) else {
        ctx.warnings.push(INCONSISTENT.to_string());
        return inf_matrix(n, k);
    };
    let mut out = vec![vec![Expr::int(0); k]; n];
    for i in 0..n {
        ctx.check_cancel()?;
        let diag = &m[i][i];
        if is_structural_zero(diag, ctx)? {
            ctx.warnings.push(INCONSISTENT.to_string());
            return inf_matrix(n, k);
        }
        for c in 0..k {
            let q = try_div(&m[i][n + c], diag, &ctx.limits)?;
            out[i][c] = norm(&q, ctx)?;
        }
    }
    from_rows(&out)
}

/// Cramer's rule for `n <= 3`: `x(i,c) = det(A with column i := B(:,c)) / det(A)`, each entry
/// through one `simplify_fraction`. Bareiss' exact division by the previous pivot needs a
/// multivariate GCD per entry, which took ~150 s on a 2x2 with sin/cos entries (optimtraj
/// simpleWalker); the cofactor quotients take well under a second.
fn cramer(a: &[Vec<Expr>], b: &[Vec<Expr>], ctx: &mut Context) -> Result<SymArray, SymError> {
    let n = a.len();
    let k = b.first().map(Vec::len).unwrap_or(0);
    let d = norm(&det_cofactor(a, ctx)?, ctx)?;
    if structural_zero_value(&d, ctx)? {
        ctx.warnings.push(INCONSISTENT.to_string());
        return inf_matrix(n, k);
    }
    let mut out = vec![vec![Expr::int(0); k]; n];
    for c in 0..k {
        for i in 0..n {
            ctx.check_cancel()?;
            let mut ai = a.to_vec();
            for (r, row) in ai.iter_mut().enumerate() {
                row[i] = b[r][c].clone();
            }
            // expanded numerator, as the Bareiss path prints it
            let num = poly::simplify_fraction(&det_cofactor(&ai, ctx)?, true, ctx)?;
            let q = try_div(&num, &d, &ctx.limits)?;
            out[i][c] = norm(&q, ctx)?;
        }
    }
    from_rows(&out)
}

/// `A/B = (B.' \ A.')'`. A scalar divisor stays on the elementwise path.
pub fn mrdivide(a: &SymArray, b: &SymArray, ctx: &mut Context) -> Result<SymArray, SymError> {
    if b.is_scalar() {
        return array::elementwise(BinOp::RDivide, a, b, &ctx.limits, Some(&ctx.cancel));
    }
    if square_side(b).is_none() {
        // A scalar dividend keeps the historical message. Two matrices say non-square.
        if a.is_scalar() {
            return Err(invalid(NON_SCALAR_RIGHT));
        }
        return Err(invalid(NON_SQUARE_RIGHT));
    }
    let left = array::transpose(b)?;
    let right = array::transpose(a)?;
    let solved = mldivide(&left, &right, ctx)?;
    array::transpose(&solved)
}

/// `inv(A) = A \ eye(n)`. A singular matrix is a matrix of `Inf`.
pub fn inv(a: &SymArray, ctx: &mut Context) -> Result<SymArray, SymError> {
    let n = require_square(a)?;
    check_dim(n)?;
    let e = eye(n)?;
    mldivide(a, &e, ctx)
}

// ---- a1 stage 3: crate-internal hooks for linalg.rs (rank, rref, null, charpoly, ...)

/// Column-major array to rows (`linalg.rs`).
pub(crate) fn la_to_rows(a: &SymArray) -> Vec<Vec<Expr>> {
    to_rows(a)
}

/// Rows to a column-major array (`linalg.rs`).
pub(crate) fn la_from_rows(rows: &[Vec<Expr>]) -> Result<SymArray, SymError> {
    from_rows(rows)
}

/// `simplify_fraction` normal form, then the probe-first, exact-second zero test.
/// Returns the normal form and whether it is zero.
pub(crate) fn la_norm_zero(e: &Expr, ctx: &Context) -> Result<(Expr, bool), SymError> {
    let s = norm(e, ctx)?;
    let z = structural_zero_value(&s, ctx)?;
    Ok((s, z))
}

/// `simplify_fraction` normal form (`linalg.rs`).
pub(crate) fn la_norm(e: &Expr, ctx: &Context) -> Result<Expr, SymError> {
    norm(e, ctx)
}

/// Dimension bound shared with `det` / `inv` (`linalg.rs`).
pub(crate) fn la_check_dim(n: usize) -> Result<(), SymError> {
    check_dim(n)
}
