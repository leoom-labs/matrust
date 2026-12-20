//! Square `\` and `/` with a sparse coefficient matrix, without converting it
//! to full.
//!
//! Path choice for a square sparse `A` (public mldivide documentation for
//! sparse input, simplified):
//! 1. triangular pattern: substitution (own code, cancellable per column);
//! 2. numerically symmetric with a positive diagonal: sparse Cholesky with an
//!    AMD ordering (faer); a non-positive pivot falls through to 3;
//! 3. symmetric indefinite: AMD-ordered, supernodal LDL' with intranode
//!    Bunch-Kaufman pivoting. Zero-diagonal variables are paired before AMD;
//!    unusable factors or an inaccurate solve fall through to 4;
//! 4. otherwise sparse LU with a COLAMD ordering and partial pivoting (faer).
//!
//! Storage: sparse\full gives full, sparse\sparse gives sparse, also on the
//! dense path. Singular systems, stored NaN/Inf and non-finite right-hand
//! sides of a non-triangular matrix take the dense path when `n*n` fits the
//! sparse-to-full limit (same values and warnings as `full(A)\b`); above it
//! they are errors. The warnings use the dense path's
//! identifiers; RCOND is the factor diagonal ratio (squared for Cholesky,
//! absolute eigenvalues of the diagonal blocks for LDL'); LU uses the 1-norm
//! estimate.
//!
//! faer runs sequentially (`Par::Seq`, no rayon feature). Its numeric
//! factorizations cannot be interrupted, so they are bounded instead: the
//! Cholesky/LDL factor sizes are known from the symbolic step, and LU fill
//! has the George–Ng upper bound (`lu_fill_bound`). All are checked against
//! `MAX_NNZ` and charged to the evaluation budget before any numeric work;
//! cancellation is polled before and after.
use super::sparse_fns::full_limit;
use super::*;
use crate::sparse::{MAX_NNZ, SparseMatrix, SparseValues};
use faer::Side;
use faer::dyn_stack::{MemBuffer, MemStack};
use faer::linalg::solvers::Solve;
use faer::prelude::*;
use faer::sparse::linalg::LuError;
use faer::sparse::linalg::cholesky::{
    CholeskySymbolicParams, IntranodeLbltRef, LltRef, SymbolicCholesky, SymbolicCholeskyRaw,
    SymmetricOrdering, factorize_symbolic_cholesky, supernodal::SupernodalLltRef,
};
use faer::sparse::linalg::{SupernodalThreshold, SymbolicSupernodalParams, amd};
use faer::sparse::{SparseColMatRef, SymbolicSparseColMatRef};
use faer::{Conj, Par};
use nalgebra::DMatrix;

/// Right-hand-side columns solved together (bounds the dense block for sparse B).
const BLOCK: usize = 64;
/// The browser build aborts on allocation failure: refuse large LU there.
#[cfg(target_arch = "wasm32")]
const WASM_LU_NNZ: usize = 1_000_000;

enum Factor {
    Lower(Vec<f64>),
    Upper(Vec<f64>),
    Cholesky(SymbolicCholesky<usize>, Vec<f64>),
    Lblt(SparseLblt),
    Lu(faer::sparse::linalg::solvers::Lu<usize, f64>),
}

struct SparseLblt {
    symbolic: SymbolicCholesky<usize>,
    values: Vec<f64>,
    subdiag: Vec<f64>,
    pivots: faer::perm::Perm<usize>,
    rcond: f64,
}

/// Contract disjoint (nonzero diagonal, zero diagonal) pairs before AMD.
/// Plain AMD can eliminate a saddle constraint as a singleton zero pivot;
/// expanding each pair consecutively lets faer's intranode pivoting use it.
/// Matching is only an ordering heuristic: numerical checks below decide
/// whether the resulting factor can actually be used.
fn symmetric_block_order(
    engine: &mut Engine,
    s: &SparseMatrix,
    values: &[f64],
) -> Result<Option<faer::perm::Perm<usize>>> {
    let n = s.cols();
    let diagonal: Vec<_> = (0..n)
        .map(|c| {
            s.column(c)
                .find(|&k| s.rowidx()[k] == c)
                .map_or(0., |k| values[k])
        })
        .collect();
    if diagonal.iter().all(|&d| d != 0.) {
        return Ok(None);
    }
    engine.charge(s.nnz().saturating_add(n.saturating_mul(8)))?;
    let mut perm = vec![0; n];
    let mut inverse = vec![0; n];
    let mut mem = MemBuffer::try_new(amd::order_scratch::<usize>(n, s.nnz()))
        .map_err(|_| "sparse LDL analysis: out of memory".to_string())?;
    amd::order(
        &mut perm,
        &mut inverse,
        faer_ref(s, values).symbolic(),
        Default::default(),
        MemStack::new(&mut mem),
    )
    .map_err(|e| format!("sparse LDL ordering failed ({e:?})"))?;
    drop(mem);
    engine.check_cancel()?;
    let mut partner = vec![usize::MAX; n];
    for &c in &perm {
        if diagonal[c] != 0. {
            continue;
        }
        let edge = s
            .column(c)
            .filter(|&k| {
                let r = s.rowidx()[k];
                partner[r] == usize::MAX && diagonal[r] != 0.
            })
            .max_by(|&i, &j| values[i].abs().total_cmp(&values[j].abs()));
        if let Some(k) = edge {
            let r = s.rowidx()[k];
            partner[c] = r;
            partner[r] = c;
        }
    }
    let mut group = vec![usize::MAX; n];
    let mut blocks = Vec::new();
    for c in 0..n {
        if group[c] != usize::MAX {
            continue;
        }
        let p = partner[c];
        let id = blocks.len();
        group[c] = id;
        let block = if p == usize::MAX {
            (c, None)
        } else {
            group[p] = id;
            if diagonal[c] == 0. {
                (p, Some(c))
            } else {
                (c, Some(p))
            }
        };
        blocks.push(block);
    }
    let ng = blocks.len();
    let mut adjacent = vec![Vec::new(); ng];
    for c in 0..n {
        engine.check_cancel()?;
        for k in s.column(c) {
            adjacent[group[c]].push(group[s.rowidx()[k]]);
        }
    }
    let mut colptr = Vec::with_capacity(ng + 1);
    let mut rowidx = Vec::with_capacity(s.nnz());
    colptr.push(0);
    for rows in &mut adjacent {
        rows.sort_unstable();
        rows.dedup();
        rowidx.extend_from_slice(rows);
        colptr.push(rowidx.len());
    }
    drop(adjacent);
    let graph = SymbolicSparseColMatRef::new_checked(ng, ng, &colptr, None, &rowidx);
    let mut order = vec![0; ng];
    let mut order_inv = vec![0; ng];
    let mut mem = MemBuffer::try_new(amd::order_scratch::<usize>(ng, rowidx.len()))
        .map_err(|_| "sparse LDL analysis: out of memory".to_string())?;
    amd::order(
        &mut order,
        &mut order_inv,
        graph,
        Default::default(),
        MemStack::new(&mut mem),
    )
    .map_err(|e| format!("sparse LDL block ordering failed ({e:?})"))?;
    perm.clear();
    for b in order {
        perm.push(blocks[b].0);
        if let Some(p) = blocks[b].1 {
            perm.push(p);
        }
    }
    for (i, &p) in perm.iter().enumerate() {
        inverse[p] = i;
    }
    engine.check_cancel()?;
    Ok(Some(faer::perm::Perm::new_checked(
        perm.into_boxed_slice(),
        inverse.into_boxed_slice(),
        n,
    )))
}

/// Magnitudes of the eigenvalues of a real symmetric 2-by-2 pivot.
/// Scale first; recover the smaller eigenvalue from the determinant to avoid
/// cancellation in trace/2 - hypot((a-c)/2,b).
fn block_pivot_magnitudes(a: f64, b: f64, c: f64) -> [f64; 2] {
    let scale = a.abs().max(b.abs()).max(c.abs());
    if scale == 0. {
        return [0., 0.];
    }
    let (a, b, c) = (a / scale, b / scale, c / scale);
    let large = ((a + c) * 0.5).abs() + ((a - c) * 0.5).hypot(b);
    let small = if large == 0. {
        0.
    } else {
        (a * c - b * b).abs() / large
    };
    [scale * large, scale * small]
}

fn lblt_rcond(symbolic: &SymbolicCholesky<usize>, values: &[f64], subdiag: &[f64]) -> f64 {
    let SymbolicCholeskyRaw::Supernodal(raw) = symbolic.raw() else {
        unreachable!()
    };
    let view = SupernodalLltRef::new(raw, values);
    let mut magnitudes = Vec::with_capacity(symbolic.ncols());
    for s in 0..raw.n_supernodes() {
        let node = view.supernode(s).val();
        let start = raw.supernode_begin()[s];
        let mut c = 0;
        while c < node.ncols() {
            if subdiag[start + c] == 0. {
                magnitudes.push(node[(c, c)]);
                c += 1;
            } else {
                magnitudes.extend(block_pivot_magnitudes(
                    node[(c, c)],
                    subdiag[start + c],
                    node[(c + 1, c + 1)],
                ));
                c += 2;
            }
        }
    }
    diagonal_ratio(magnitudes.into_iter())
}

fn sparse_lblt_factor(
    engine: &mut Engine,
    name: &str,
    s: &SparseMatrix,
    values: &[f64],
) -> Result<Option<SparseLblt>> {
    let n = s.cols();
    let order = symmetric_block_order(engine, s, values)?;
    let ordering = order.as_ref().map_or(SymmetricOrdering::Amd, |p| {
        SymmetricOrdering::Custom(p.as_ref())
    });
    let symbolic = factorize_symbolic_cholesky(
        faer_ref(s, values).symbolic(),
        Side::Lower,
        ordering,
        CholeskySymbolicParams {
            supernodal_flop_ratio_threshold: SupernodalThreshold::FORCE_SUPERNODAL,
            // Measured on the Stokes corpus matrix: 0.60 s vs 0.72 s with
            // fundamental supernodes, 22M vs 18M values. No relaxation pays
            // for the nonzero-diagonal Maxwell matrix (2.74 s, 40M values).
            supernodal_params: SymbolicSupernodalParams {
                relax: order.as_ref().map(|_| &[(64, 1.)][..]),
            },
            ..Default::default()
        },
    )
    .map_err(|e| format!("{name}: sparse LDL analysis failed ({e:?})"))?;
    let count = symbolic.len_val().saturating_add(n);
    if count as u64 > MAX_NNZ {
        return Ok(None);
    }
    engine.charge(count)?;
    engine.check_cancel()?;
    let mut l = Vec::new();
    l.try_reserve_exact(symbolic.len_val())
        .map_err(|_| format!("{name}: out of memory for the sparse LDL factor"))?;
    l.resize(symbolic.len_val(), 0.);
    let mut subdiag = vec![0.; n];
    let (mut p, mut pi) = (vec![0; n], vec![0; n]);
    let mut mem = MemBuffer::try_new(
        symbolic.factorize_numeric_intranode_lblt_scratch::<f64>(Par::Seq, Default::default()),
    )
    .map_err(|_| format!("{name}: out of memory for the sparse LDL workspace"))?;
    symbolic.factorize_numeric_intranode_lblt(
        &mut l,
        &mut subdiag,
        &mut p,
        &mut pi,
        faer_ref(s, values),
        Side::Lower,
        Par::Seq,
        MemStack::new(&mut mem),
        Default::default(),
    );
    engine.check_cancel()?;
    if l.iter().chain(&subdiag).any(|v| !v.is_finite()) {
        return Ok(None);
    }
    let rcond = lblt_rcond(&symbolic, &l, &subdiag);
    Ok(Some(SparseLblt {
        symbolic,
        values: l,
        subdiag,
        pivots: faer::perm::Perm::new_checked(p.into_boxed_slice(), pi.into_boxed_slice(), n),
        rcond,
    }))
}

fn norm1(s: &SparseMatrix, values: &[f64]) -> f64 {
    (0..s.cols())
        .map(|c| s.column(c).map(|k| values[k].abs()).sum::<f64>())
        .fold(0., f64::max)
}

fn checked_lu_factor(
    engine: &mut Engine,
    name: &str,
    s: &SparseMatrix,
    values: &[f64],
) -> Result<std::result::Result<Factor, Fallback>> {
    #[cfg(target_arch = "wasm32")]
    if s.nnz() > WASM_LU_NNZ {
        return Err(format!(
            "{name}: sparse LU with more than {WASM_LU_NNZ} nonzeros is not supported in the browser"
        ));
    }
    let bound = check_lu_fill(engine, name, s)?;
    engine.charge(bound as usize)?;
    match faer_ref(s, values).sp_lu() {
        Ok(f) => {
            engine.check_cancel()?;
            Ok(Ok(Factor::Lu(f)))
        }
        Err(LuError::SymbolicSingular { .. }) => Ok(Err(Fallback::Dense(
            "matrix is singular to working precision (sparse LU found no pivot)",
        ))),
        Err(LuError::Generic(e)) => Err(format!("{name}: sparse LU failed ({e:?})")),
    }
}

/// Check the actual RHS against the original matrix, since intranode pivots
/// cannot be delayed into another supernode. Failure retries the ordinary LU
/// path, rather than reporting a matrix singular solely from restricted pivots.
#[allow(clippy::needless_range_loop)]
fn symmetric_residual_ok(
    engine: &Engine,
    s: &SparseMatrix,
    values: &[f64],
    x: &[f64],
    b: &[f64],
) -> Result<bool> {
    let n = s.cols();
    for (x, b) in x.chunks_exact(n).zip(b.chunks_exact(n)) {
        let mut residual = b.to_vec();
        for c in 0..n {
            if c % 1024 == 0 {
                engine.check_cancel()?;
            }
            for k in s.column(c) {
                residual[s.rowidx()[k]] -= values[k] * x[c];
            }
        }
        let scale = b.iter().fold(0f64, |a, &b| a.max(b.abs()));
        let scale = if scale == 0. { 1. } else { scale };
        let norm = |v: &[f64]| v.iter().fold(0f64, |a, &b| a.hypot(b / scale));
        let r = norm(&residual);
        if !r.is_finite() || r > 1e-10 * norm(b) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// UMFPACK's cheap RCOND rule. Preserve NaN diagnostics explicitly.
fn diagonal_ratio(diagonal: impl Iterator<Item = f64>) -> f64 {
    let (mut min, mut max) = (f64::INFINITY, 0f64);
    for d in diagonal {
        let d = d.abs();
        if d.is_nan() {
            return f64::NAN;
        }
        min = min.min(d);
        max = max.max(d);
    }
    if max == 0. { 0. } else { min / max }
}

/// CHOLMOD's rule uses the squared L diagonal ratio, for either factor layout.
fn cholesky_rcond(symbolic: &SymbolicCholesky<usize>, l: &[f64]) -> f64 {
    let ratio = match symbolic.raw() {
        SymbolicCholeskyRaw::Simplicial(symbolic) => {
            diagonal_ratio(symbolic.col_ptr()[..symbolic.ncols()].iter().map(|&k| l[k]))
        }
        SymbolicCholeskyRaw::Supernodal(symbolic) => {
            let factor = SupernodalLltRef::new(symbolic, l);
            diagonal_ratio((0..symbolic.n_supernodes()).flat_map(|s| {
                let node = factor.supernode(s).val();
                (0..node.ncols()).map(move |c| node[(c, c)])
            }))
        }
    };
    ratio * ratio
}

/// Why a sparse solve could not finish on its own.
enum Fallback {
    /// Singular (no pivot or a zero diagonal) or non-finite input.
    Dense(&'static str),
}

/// Solve both components as columns of one real system, sharing its factor.
pub(super) fn divide_complex_rhs(
    engine: &mut Engine,
    a: &Value,
    b: &Value,
    out: &mut Execution,
) -> Result<Option<Value>> {
    let (Value::Container(Array::Sparse(s)), Value::Complex(b)) = (a, b) else {
        return Ok(None);
    };
    let n = s.rows();
    if n != s.cols() || n <= 1 || b.is_nd() {
        return Ok(None);
    }
    if b.rows() != n {
        return Err("Linear system row dimensions must agree".into());
    }
    let cols = b.cols();
    crate::ComplexMatrix::checked_len(n, cols)?;
    let count = n
        .checked_mul(cols)
        .and_then(|x| x.checked_mul(2))
        .ok_or("mldivide: right-hand side dimensions overflow")?;
    Matrix::checked_len(
        n,
        cols.checked_mul(2).ok_or("mldivide: dimensions overflow")?,
    )?;
    engine.charge(count)?;
    let mut data = Vec::with_capacity(count);
    data.extend(b.data().iter().map(|z| z.re));
    data.extend(b.data().iter().map(|z| z.im));
    let rhs = Rhs::Full(Matrix::from_column_vec(
        n,
        cols.checked_mul(2).ok_or("mldivide: dimensions overflow")?,
        data,
    )?);
    match solve(engine, "mldivide", s, &rhs, out)? {
        Ok(Solved::Full(x)) => {
            let len = n * cols;
            let values = (0..len)
                .map(|i| crate::Complex64::new(x.data()[i], x.data()[i + len]))
                .collect();
            Ok(Some(Value::Complex(crate::ComplexMatrix::from_column_vec(
                n,
                cols,
                values,
                &engine.cancel,
            )?)))
        }
        Ok(Solved::Sparse(_)) => unreachable!(),
        Err(Fallback::Dense(why)) => {
            if (n as u64)
                .checked_mul(n as u64)
                .is_some_and(|v| v <= full_limit(engine) as u64)
            {
                Ok(None)
            } else {
                Err(format!("mldivide: {why}"))
            }
        }
    }
}

const SMALL_DENSE_N: usize = 32;
const SMALL_DENSE_MIN_RCOND: f64 = 1e-8;
/// A sparse right side is densified on the small dense path only up to this
/// many elements; larger sparse right sides keep the sparse solve.
const SMALL_DENSE_SPARSE_RHS_MAX: usize = SMALL_DENSE_N * 4096;

/// `a \ b` (`backslash`) or `a / b` where the divisor is sparse, square and
/// not 1-by-1, and the other operand is real (full or sparse). `None`: the
/// caller keeps its dense path.
pub fn divide(
    engine: &mut Engine,
    backslash: bool,
    a: &Value,
    b: &Value,
    out: &mut Execution,
) -> Result<Option<Value>> {
    let name = if backslash { "mldivide" } else { "mrdivide" };
    let (divisor, other) = if backslash { (a, b) } else { (b, a) };
    let Value::Container(Array::Sparse(s)) = divisor else {
        return Ok(None);
    };
    let n = s.rows();
    if n != s.cols() || n <= 1 {
        return Ok(None);
    }
    // a / b = (b' \ a')'.
    let s = if backslash { s.clone() } else { s.transpose()? };
    let rhs = match other {
        Value::Container(Array::Sparse(o)) => {
            let o = if backslash { o.clone() } else { o.transpose()? };
            Rhs::Sparse(o)
        }
        Value::Matrix(m) if !m.is_nd() => {
            Rhs::Full(if backslash { m.clone() } else { m.transpose() })
        }
        Value::Logical(m) if !m.is_nd() => {
            let m = m.to_numeric(&engine.cancel)?;
            Rhs::Full(if backslash { m } else { m.transpose() })
        }
        _ => return Ok(None),
    };
    if rhs.rows() != n {
        return Err(if backslash {
            "Linear system row dimensions must agree".into()
        } else {
            "Matrix dimensions must agree".into()
        });
    }
    if rhs.cols() == 0 {
        // n-by-0 (or 0-by-n for /), with the right-hand side's storage.
        let (r, c) = if backslash { (n, 0) } else { (0, n) };
        return Ok(Some(match rhs {
            Rhs::Sparse(_) => Value::Container(Array::Sparse(SparseMatrix::zeros(r, c, false)?)),
            Rhs::Full(_) => Value::Matrix(Matrix::from_column_vec(r, c, Vec::new())?),
        }));
    }
    let small_rhs = match &rhs {
        Rhs::Full(_) => true,
        Rhs::Sparse(o) => o
            .rows()
            .checked_mul(o.cols())
            .is_some_and(|e| e <= SMALL_DENSE_SPARSE_RHS_MAX),
    };
    let solved = if (2..=SMALL_DENSE_N).contains(&n) && small_rhs && rhs.all_finite() {
        let values = doubles(&s);
        if values.iter().all(|v| v.is_finite()) && inspect_triangular(&s, &values).is_none() {
            small_dense_solve(engine, &s, &rhs)?
        } else {
            None
        }
    } else {
        None
    };
    let result = match solved {
        Some(v) => v,
        None => {
            let limit = full_limit(engine) as u64;
            let fits = (n as u64).checked_mul(n as u64).is_some_and(|e| e <= limit);
            match solve(engine, name, &s, &rhs, out)? {
                Ok(v) => v,
                Err(Fallback::Dense(why)) => {
                    if fits {
                        return Ok(None);
                    }
                    return Err(format!("{name}: {why}"));
                }
            }
        }
    };
    Ok(Some(match result {
        Solved::Full(x) => Value::Matrix(if backslash { x } else { x.transpose() }),
        Solved::Sparse(x) => {
            let x = if backslash { x } else { x.transpose()? };
            Value::Container(Array::Sparse(x))
        }
    }))
}

fn small_dense_solve(engine: &Engine, s: &SparseMatrix, rhs: &Rhs) -> Result<Option<Solved>> {
    let a = s.to_dense(&engine.cancel)?;
    let dense_rhs;
    let b = match rhs {
        Rhs::Full(m) => m,
        Rhs::Sparse(o) => {
            dense_rhs = o.to_dense(&engine.cancel)?;
            &dense_rhs
        }
    };
    let Some(x) = engine.lax_quiet_square_solve(&a, b, SMALL_DENSE_MIN_RCOND)? else {
        return Ok(None);
    };
    Ok(Some(match rhs {
        Rhs::Full(_) => Solved::Full(x),
        Rhs::Sparse(_) => Solved::Sparse(SparseMatrix::from_dense(&x, &engine.cancel)?),
    }))
}

enum Rhs {
    Full(Matrix),
    Sparse(SparseMatrix),
}
impl Rhs {
    fn rows(&self) -> usize {
        match self {
            Self::Full(m) => m.rows(),
            Self::Sparse(s) => s.rows(),
        }
    }
    fn cols(&self) -> usize {
        match self {
            Self::Full(m) => m.cols(),
            Self::Sparse(s) => s.cols(),
        }
    }
    /// Columns `c0..c1` as a dense column-major block.
    fn block(&self, c0: usize, c1: usize) -> Vec<f64> {
        let n = self.rows();
        match self {
            Self::Full(m) => m.data()[c0 * n..c1 * n].to_vec(),
            Self::Sparse(s) => {
                let mut v = vec![0.; n * (c1 - c0)];
                for c in c0..c1 {
                    for k in s.column(c) {
                        v[(c - c0) * n + s.rowidx()[k]] = s.value(k);
                    }
                }
                v
            }
        }
    }
    fn all_finite(&self) -> bool {
        match self {
            Self::Full(m) => m.data().iter().all(|v| v.is_finite()),
            Self::Sparse(s) => (0..s.nnz()).all(|k| s.value(k).is_finite()),
        }
    }
}

enum Solved {
    Full(Matrix),
    Sparse(SparseMatrix),
}

/// Stored values as doubles (logical sparse arrays hold booleans).
fn doubles(s: &SparseMatrix) -> std::borrow::Cow<'_, [f64]> {
    match s.values() {
        SparseValues::Double(v) => std::borrow::Cow::Borrowed(v),
        SparseValues::Logical(v) => {
            std::borrow::Cow::Owned(v.iter().map(|&b| f64::from(u8::from(b))).collect())
        }
    }
}

pub fn faer_ref<'a>(s: &'a SparseMatrix, values: &'a [f64]) -> SparseColMatRef<'a, usize, f64> {
    let symbolic =
        SymbolicSparseColMatRef::new_checked(s.rows(), s.cols(), s.colptr(), None, s.rowidx());
    SparseColMatRef::new(symbolic, values)
}

/// Upper bound on nnz(L) + nnz(U) for faer's sparse LU of the square `s`
/// (its default COLAMD column order `Q`, any row pivoting). George and Ng
/// (1985): struct(U) lies in struct(R) and struct(L) in struct(R') where
/// R'R is the Cholesky factorization of (AQ)'(AQ); R's column counts come
/// from the column elimination tree without forming A'A. O(nnz(A)) memory.
pub(super) fn lu_fill_bound(s: &SparseMatrix) -> Result<u64> {
    use faer::perm::PermRef;
    use faer::sparse::linalg::{colamd, qr};
    let n = s.cols();
    let nnz = s.nnz();
    let a = SymbolicSparseColMatRef::new_checked(n, n, s.colptr(), None, s.rowidx());
    let t = s.transpose()?;
    let at = SymbolicSparseColMatRef::new_checked(n, n, t.colptr(), None, t.rowidx());
    let oom = || "sparse LU analysis: out of memory".to_string();
    let req = faer::dyn_stack::StackReq::any_of(&[
        colamd::order_scratch::<usize>(n, n, nnz),
        qr::col_etree_scratch::<usize>(n, n),
        qr::postorder_scratch::<usize>(n),
        qr::column_counts_aat_scratch::<usize>(n, n),
    ]);
    let mut mem = MemBuffer::try_new(req).map_err(|_| oom())?;
    let (mut fwd, mut inv) = (vec![0usize; n], vec![0usize; n]);
    colamd::order(
        &mut fwd,
        &mut inv,
        a,
        Default::default(),
        MemStack::new(&mut mem),
    )
    .map_err(|_| oom())?;
    let perm = PermRef::new_checked(&fwd, &inv, n);
    let mut etree = vec![0usize; n];
    let etree = qr::col_etree(a, Some(perm), &mut etree, MemStack::new(&mut mem));
    let mut post = vec![0usize; n];
    qr::postorder(&mut post, etree, MemStack::new(&mut mem));
    let (mut counts, mut min_col) = (vec![0usize; n], vec![0usize; n]);
    qr::column_counts_ata(
        &mut counts,
        &mut min_col,
        at,
        Some(perm),
        etree,
        &post,
        MemStack::new(&mut mem),
    );
    let r: u64 = counts.iter().map(|&c| c as u64).sum();
    Ok(r.saturating_mul(2))
}

/// Rejects an LU whose fill bound is above `MAX_NNZ`; returns the bound
/// (callers with a mutable engine charge it).
pub fn check_lu_fill(engine: &Engine, name: &str, s: &SparseMatrix) -> Result<u64> {
    let bound = lu_fill_bound(s)?;
    if bound > MAX_NNZ {
        return Err(format!(
            "{name}: the sparse LU factors may need up to {bound} nonzeros, more than {MAX_NNZ}"
        ));
    }
    engine.check_cancel()?;
    Ok(bound)
}

/// Single-pass triangular pattern check and diagonal extraction: `Some((true, diag))`
/// for lower, `Some((false, diag))` for upper, `None` for neither.
/// A diagonal matrix counts as lower. Relies on `SparseMatrix`'s invariant that
/// row indices are strictly increasing within each column (`src/sparse.rs:3-4`,
/// enforced in `from_parts` at `src/sparse.rs:300-303`).
fn inspect_triangular(s: &SparseMatrix, values: &[f64]) -> Option<(bool, Vec<f64>)> {
    let n = s.cols();
    let colptr = s.colptr();
    let rowidx = s.rowidx();
    let mut is_lower = true;
    let mut is_upper = true;
    let mut diag = Vec::with_capacity(n);
    for c in 0..n {
        let start = colptr[c];
        let end = colptr[c + 1];
        if start == end {
            diag.push(0.);
            continue;
        }
        let first = rowidx[start];
        let last = rowidx[end - 1];
        if is_lower && first < c {
            is_lower = false;
        }
        if is_upper && last > c {
            is_upper = false;
        }
        if !is_lower && !is_upper {
            return None;
        }
        let d = if is_lower {
            if first == c { values[start] } else { 0. }
        } else if last == c {
            values[end - 1]
        } else {
            0.
        };
        diag.push(d);
    }
    Some((is_lower, diag))
}

fn positive_diagonal(s: &SparseMatrix, values: &[f64]) -> bool {
    let colptr = s.colptr();
    let rowidx = s.rowidx();
    (0..s.cols()).all(|c| {
        let start = colptr[c];
        let end = colptr[c + 1];
        rowidx[start..end]
            .binary_search(&c)
            .is_ok_and(|offset| values[start + offset] > 0.)
    })
}

/// Equal to its transpose in both pattern and numerical values; O(nnz).
fn numerically_symmetric(s: &SparseMatrix, values: &[f64]) -> Result<bool> {
    let t = s.transpose()?;
    if t.colptr() != s.colptr() || t.rowidx() != s.rowidx() {
        return Ok(false);
    }
    Ok(doubles(&t).iter().zip(values).all(|(a, b)| a == b))
}

/// Substitution with a triangular sparse matrix, in place on `x` (n rows).
/// `transpose` solves with the transpose (an upper/lower solve read by rows).
/// Uses the pre-extracted `diag` vector and CSC slices directly.
fn substitute(
    s: &SparseMatrix,
    values: &[f64],
    diag: &[f64],
    lower: bool,
    transpose: bool,
    x: &mut [f64],
) {
    let n = s.cols();
    let colptr = s.colptr();
    let rowidx = s.rowidx();
    match (lower, transpose) {
        (true, false) => {
            // Lower, column-oriented: x(c) /= a(c,c); x(rows) -= a(rows,c) * x(c).
            for c in 0..n {
                let v = x[c] / diag[c];
                x[c] = v;
                let start = colptr[c];
                let end = colptr[c + 1];
                let off_start = if start < end && rowidx[start] == c {
                    start + 1
                } else {
                    start
                };
                for (&r, &a) in rowidx[off_start..end].iter().zip(&values[off_start..end]) {
                    x[r] -= a * v;
                }
            }
        }
        (false, false) => {
            // Upper, column-oriented: x(c) /= a(c,c); x(rows) -= a(rows,c) * x(c).
            for c in (0..n).rev() {
                let v = x[c] / diag[c];
                x[c] = v;
                let start = colptr[c];
                let end = colptr[c + 1];
                let off_end = if start < end && rowidx[end - 1] == c {
                    end - 1
                } else {
                    end
                };
                for (&r, &a) in rowidx[start..off_end].iter().zip(&values[start..off_end]) {
                    x[r] -= a * v;
                }
            }
        }
        (true, true) => {
            // A' where A is lower (so A' is upper): x(c) = (x(c) - a(:,c)' x) / a(c,c).
            for c in (0..n).rev() {
                let mut v = x[c];
                let start = colptr[c];
                let end = colptr[c + 1];
                let off_start = if start < end && rowidx[start] == c {
                    start + 1
                } else {
                    start
                };
                for (&r, &a) in rowidx[off_start..end].iter().zip(&values[off_start..end]) {
                    v -= a * x[r];
                }
                x[c] = v / diag[c];
            }
        }
        (false, true) => {
            // A' where A is upper (so A' is lower): x(c) = (x(c) - a(:,c)' x) / a(c,c).
            for c in 0..n {
                let mut v = x[c];
                let start = colptr[c];
                let end = colptr[c + 1];
                let off_end = if start < end && rowidx[end - 1] == c {
                    end - 1
                } else {
                    end
                };
                for (&r, &a) in rowidx[start..off_end].iter().zip(&values[start..off_end]) {
                    v -= a * x[r];
                }
                x[c] = v / diag[c];
            }
        }
    }
}

// Shared by division and eigs: numeric factors are constructed once.
fn factorize(
    engine: &mut Engine,
    name: &str,
    s: &SparseMatrix,
    values: &[f64],
    tri: Option<(bool, Vec<f64>)>,
    require_spd: bool,
) -> Result<std::result::Result<Factor, Fallback>> {
    let factor = match tri {
        Some((lower, diag)) => {
            if diag.contains(&0.) || (require_spd && diag.iter().any(|&d| d <= 0.)) {
                return Ok(Err(Fallback::Dense(
                    "matrix is singular to working precision (zero on the diagonal)",
                )));
            }
            if lower {
                Factor::Lower(diag)
            } else {
                Factor::Upper(diag)
            }
        }
        None => {
            let a = faer_ref(s, values);
            let mut chol = None;
            let symmetric = numerically_symmetric(s, values)?;
            if symmetric && positive_diagonal(s, values) {
                let symbolic = factorize_symbolic_cholesky(
                    a.symbolic(),
                    Side::Lower,
                    Default::default(),
                    Default::default(),
                )
                .map_err(|e| format!("{name}: sparse Cholesky analysis failed ({e:?})"))?;
                let factor_nnz = symbolic.len_val();
                if factor_nnz as u64 > MAX_NNZ {
                    return Err(format!(
                        "{name}: the sparse Cholesky factor needs {factor_nnz} nonzeros, more than {MAX_NNZ}"
                    ));
                }
                engine.charge(factor_nnz)?;
                engine.check_cancel()?;
                let mut l = Vec::new();
                l.try_reserve_exact(factor_nnz)
                    .map_err(|_| format!("{name}: out of memory for the sparse Cholesky factor"))?;
                l.resize(factor_nnz, 0.);
                let mut mem = MemBuffer::try_new(
                    symbolic.factorize_numeric_llt_scratch::<f64>(Par::Seq, Default::default()),
                )
                .map_err(|_| format!("{name}: out of memory for the sparse Cholesky workspace"))?;
                let ok = symbolic
                    .factorize_numeric_llt(
                        &mut l,
                        a,
                        Side::Lower,
                        Default::default(),
                        Par::Seq,
                        MemStack::new(&mut mem),
                        Default::default(),
                    )
                    .is_ok();
                if ok {
                    chol = Some((symbolic, l));
                }
                engine.check_cancel()?;
            }
            match chol {
                Some((symbolic, l)) => Factor::Cholesky(symbolic, l),
                None => {
                    if require_spd {
                        return Ok(Err(Fallback::Dense(
                            "B must be symmetric positive definite",
                        )));
                    }
                    if let Some(f) = if symmetric {
                        sparse_lblt_factor(engine, name, s, values)?
                    } else {
                        None
                    } {
                        Factor::Lblt(f)
                    } else {
                        match checked_lu_factor(engine, name, s, values)? {
                            Ok(f) => f,
                            Err(f) => return Ok(Err(f)),
                        }
                    }
                }
            }
        }
    };
    Ok(Ok(factor))
}

fn apply_factor(
    s: &SparseMatrix,
    values: &[f64],
    factor: &Factor,
    x: &mut [f64],
    k: usize,
    transpose: bool,
) {
    let n = s.cols();
    match factor {
        Factor::Lower(diag) | Factor::Upper(diag) => {
            let lower = matches!(factor, Factor::Lower(_));
            for c in 0..k {
                substitute(
                    s,
                    values,
                    diag,
                    lower,
                    transpose,
                    &mut x[c * n..(c + 1) * n],
                );
            }
        }
        Factor::Cholesky(symbolic, l) => {
            // Symmetric: the transpose solve is the same solve.
            let m = MatMut::from_column_major_slice_mut(x, n, k);
            let mut mem = MemBuffer::new(symbolic.solve_in_place_scratch::<f64>(k, Par::Seq));
            LltRef::new(symbolic, l).solve_in_place_with_conj(
                Conj::No,
                m,
                Par::Seq,
                MemStack::new(&mut mem),
            );
        }
        Factor::Lblt(f) => {
            let mut mem = MemBuffer::new(f.symbolic.solve_in_place_scratch::<f64>(k, Par::Seq));
            IntranodeLbltRef::new(&f.symbolic, &f.values, &f.subdiag, f.pivots.as_ref())
                .solve_in_place_with_conj(
                    Conj::No,
                    MatMut::from_column_major_slice_mut(x, n, k),
                    Par::Seq,
                    MemStack::new(&mut mem),
                );
        }
        Factor::Lu(f) => {
            let m = MatMut::from_column_major_slice_mut(x, n, k);
            if transpose {
                f.solve_transpose_in_place(m);
            } else {
                f.solve_in_place(m);
            }
        }
    }
}

/// A bounded sparse factorization reused by the iterative eigensolver.
pub(super) struct EigsFactor {
    matrix: SparseMatrix,
    factor: Factor,
}

impl EigsFactor {
    pub(super) fn new(
        engine: &mut Engine,
        s: &SparseMatrix,
        require_spd: bool,
    ) -> Result<Option<Self>> {
        let values = doubles(s);
        if values.iter().any(|x| !x.is_finite()) {
            return Err("eigs: sparse factor coefficients must be finite".into());
        }
        let tri = inspect_triangular(s, &values);
        let factor = match factorize(engine, "eigs", s, &values, tri, require_spd)? {
            Ok(f) => f,
            Err(Fallback::Dense(why)) if !require_spd => return Err(format!("eigs: {why}")),
            Err(_) => return Ok(None),
        };
        Ok(Some(Self {
            matrix: s.clone(),
            factor,
        }))
    }

    pub(super) fn solve(&mut self, engine: &mut Engine, rhs: &mut [f64]) -> Result<()> {
        engine.check_cancel()?;
        let values = doubles(&self.matrix);
        let original = matches!(self.factor, Factor::Lblt(_)).then(|| rhs.to_vec());
        apply_factor(&self.matrix, &values, &self.factor, rhs, 1, false);
        if let Some(original) = original
            && !symmetric_residual_ok(engine, &self.matrix, &values, rhs, &original)?
        {
            self.factor = match checked_lu_factor(engine, "eigs", &self.matrix, &values)? {
                Ok(f) => f,
                Err(Fallback::Dense(why)) => return Err(format!("eigs: {why}")),
            };
            rhs.copy_from_slice(&original);
            apply_factor(&self.matrix, &values, &self.factor, rhs, 1, false);
        }
        if rhs.iter().any(|x| !x.is_finite()) {
            return Err("eigs: singular or nonfinite shift-invert solve".into());
        }
        engine.check_cancel()
    }
}

fn solve(
    engine: &mut Engine,
    name: &str,
    s: &SparseMatrix,
    rhs: &Rhs,
    out: &mut Execution,
) -> Result<std::result::Result<Solved, Fallback>> {
    let n = s.cols();
    let values = doubles(s);
    if !values.iter().all(|v| v.is_finite()) {
        return Ok(Err(Fallback::Dense(
            "sparse matrices with NaN or Inf values are not supported in a solve yet",
        )));
    }
    let tri = inspect_triangular(s, &values);
    let is_triangular = tri.is_some();
    // Substitution touches only stored entries, so a NaN/Inf in the
    // right-hand side stays in the components that depend on it (as Octave).
    if !is_triangular && !rhs.all_finite() {
        return Ok(Err(Fallback::Dense(
            "right-hand sides with NaN or Inf values are not supported for sparse matrices yet",
        )));
    }
    engine.check_cancel()?;
    let mut factor = match factorize(engine, name, s, &values, tri, false)? {
        Ok(f) => f,
        Err(f) => return Ok(Err(f)),
    };
    let apply = |factor: &Factor, x: &mut [f64], k: usize, transpose: bool| {
        apply_factor(s, &values, factor, x, k, transpose)
    };
    let total = rhs.cols();
    let mut full: Vec<f64> = Vec::new();
    let mut sparse = match rhs {
        Rhs::Sparse(_) => Some(crate::sparse::Builder::new(n, total, false, 0)?),
        Rhs::Full(_) => {
            engine.charge(n.saturating_mul(total))?;
            full.reserve_exact(n * total);
            None
        }
    };
    let mut c0 = 0;
    while c0 < total {
        engine.check_cancel()?;
        let c1 = (c0 + BLOCK).min(total);
        match rhs {
            Rhs::Full(m) => {
                let b_slice = &m.data()[c0 * n..c1 * n];
                let start = full.len();
                full.extend_from_slice(b_slice);
                let x = &mut full[start..];
                apply(&factor, x, c1 - c0, false);
                if matches!(factor, Factor::Lblt(_))
                    && !symmetric_residual_ok(engine, s, &values, x, b_slice)?
                {
                    drop(factor);
                    factor = match checked_lu_factor(engine, name, s, &values)? {
                        Ok(f) => f,
                        Err(f) => return Ok(Err(f)),
                    };
                    full.clear();
                    c0 = 0;
                    continue;
                }
                if !is_triangular && x.iter().any(|v| !v.is_finite()) {
                    return Ok(Err(Fallback::Dense(
                        "matrix is singular to working precision (sparse LU found no pivot)",
                    )));
                }
            }
            Rhs::Sparse(_) => {
                let mut x = rhs.block(c0, c1);
                apply(&factor, &mut x, c1 - c0, false);
                if matches!(factor, Factor::Lblt(_))
                    && !symmetric_residual_ok(engine, s, &values, &x, &rhs.block(c0, c1))?
                {
                    drop(factor);
                    factor = match checked_lu_factor(engine, name, s, &values)? {
                        Ok(f) => f,
                        Err(f) => return Ok(Err(f)),
                    };
                    sparse = Some(crate::sparse::Builder::new(n, total, false, 0)?);
                    c0 = 0;
                    continue;
                }
                if !is_triangular && x.iter().any(|v| !v.is_finite()) {
                    return Ok(Err(Fallback::Dense(
                        "matrix is singular to working precision (sparse LU found no pivot)",
                    )));
                }
                let builder = sparse.as_mut().unwrap();
                for c in 0..c1 - c0 {
                    for (r, &v) in x[c * n..(c + 1) * n].iter().enumerate() {
                        builder.push(r, v)?;
                    }
                    builder.end_column();
                }
            }
        }
        c0 = c1;
    }
    // Diagnostics from the factors already computed; LU needs a few solves.
    let rcond = match &factor {
        Factor::Lower(diag) | Factor::Upper(diag) => Some(diagonal_ratio(diag.iter().copied())),
        Factor::Cholesky(symbolic, l) => Some(cholesky_rcond(symbolic, l)),
        Factor::Lblt(f) => Some(f.rcond),
        // Faer's LU keeps U private (its simplicial kernel exposes U but is far
        // slower on dense fill): 1-norm estimate, as the dense path.
        Factor::Lu(_) => {
            let estimate = engine.lax_inverse_norm1(n, |v: &DMatrix<f64>, transpose: bool| {
                let mut x: Vec<f64> = v.iter().copied().collect();
                apply(&factor, &mut x, 1, transpose);
                Some(DMatrix::from_column_slice(n, 1, &x))
            })?;
            engine.real_condition_warning(norm1(s, &values), estimate, out)?;
            None
        }
    };
    if let Some(rcond) = rcond {
        engine.lax_rcond_warning(rcond, out)?;
    }
    Ok(Ok(match sparse {
        Some(builder) => Solved::Sparse(builder.finish()),
        None => Solved::Full(Matrix::from_column_vec(n, total, full)?),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use faer::sparse::linalg::SupernodalThreshold;
    use faer::sparse::linalg::cholesky::{CholeskySymbolicParams, SymmetricOrdering};

    #[test]
    fn sparse_lblt_two_by_two_pivot_magnitudes_include_zero_diagonals() {
        assert_eq!(block_pivot_magnitudes(0., 1., 0.), [1., 1.]);
        assert_eq!(block_pivot_magnitudes(1., 2., 1.), [3., 1.]);
        for scale in [1e-200, 1e200] {
            let d = block_pivot_magnitudes(scale, 2. * scale, scale);
            assert!((d[0] / scale - 3.).abs() < 1e-14);
            assert!((d[1] / scale - 1.).abs() < 1e-14);
        }
    }

    #[test]
    fn sparse_lblt_residual_check_scales_large_right_hand_sides() {
        let a = SparseMatrix::from_triplets(
            4,
            4,
            &[(0, 0, 1.), (1, 1, 1.), (2, 2, 1.), (3, 3, 1.)],
            false,
            &Default::default(),
        )
        .unwrap();
        let values = doubles(&a);
        let e = Engine::default();
        let b = [1e308; 4]; // Its unscaled Euclidean norm overflows.
        assert!(symmetric_residual_ok(&e, &a, &values, &b, &b).unwrap());
        assert!(!symmetric_residual_ok(&e, &a, &values, &[0.999999e308; 4], &b).unwrap());
    }

    #[test]
    fn sparse_diagonal_ratio_preserves_scale_and_ieee_division() {
        assert_eq!(diagonal_ratio([1., -4.].into_iter()), 0.25);
        assert_eq!(diagonal_ratio([1e-320, 1.].into_iter()), 1e-320);
        assert_eq!(diagonal_ratio([1., f64::INFINITY].into_iter()), 0.);
        assert!(diagonal_ratio([1., f64::NAN].into_iter()).is_nan());
    }

    #[test]
    fn sparse_cholesky_rcond_reads_both_factor_layouts() {
        // A = L*L', L = [2 0 0; 1 3 0; 0 1 4]. The CHOLMOD
        // diagonal rule gives (2/4)^2 = 1/4, with identity ordering.
        // Faer's identity symbolic analysis expects the stored upper triangle.
        let a = SparseMatrix::from_triplets(
            3,
            3,
            &[(0, 0, 4.), (0, 1, 2.), (1, 1, 10.), (1, 2, 3.), (2, 2, 17.)],
            false,
            &Default::default(),
        )
        .unwrap();
        let values = doubles(&a);
        let a = faer_ref(&a, &values);
        for threshold in [
            SupernodalThreshold::FORCE_SIMPLICIAL,
            SupernodalThreshold::FORCE_SUPERNODAL,
        ] {
            let symbolic = factorize_symbolic_cholesky(
                a.symbolic(),
                Side::Upper,
                SymmetricOrdering::Identity,
                CholeskySymbolicParams {
                    supernodal_flop_ratio_threshold: threshold,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut l = vec![0.; symbolic.len_val()];
            let mut mem = MemBuffer::new(
                symbolic.factorize_numeric_llt_scratch::<f64>(Par::Seq, Default::default()),
            );
            symbolic
                .factorize_numeric_llt(
                    &mut l,
                    a,
                    Side::Upper,
                    Default::default(),
                    Par::Seq,
                    MemStack::new(&mut mem),
                    Default::default(),
                )
                .unwrap();
            assert_eq!(cholesky_rcond(&symbolic, &l), 0.25);
        }
    }
}
