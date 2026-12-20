//! lu, qr, chol, pinv, null, orth, expm, logm, sqrtm, mldivide, mrdivide, cond and norm. Real double inputs only (logical accepted); complex inputs are rejected explicitly.
//! Dense kernels: nalgebra LU/SVD/Schur; Householder QR and Cholesky follow the LAPACK
//! conventions (dlarfg signs, dlaqp2 column-norm pivoting) so Q/R signs agree with MATLAB.
//! Also the `decomposition(A, 'banded')` value object and its `D\B` solve (end of file).
use super::{Engine, Execution, Value};
use crate::{
    Array, CharacterRow, ComplexMatrix, LogicalMatrix, Matrix, NumericClass, Result, StructArray,
    TypedArray, syntax::Token, typed_array::TypedData,
};
use nalgebra::{Complex, DMatrix, linalg::SVD};
use std::sync::Arc;

type C64 = Complex<f64>;

const NAMES: &[&str] = &[
    "lu",
    "qr",
    "chol",
    "pinv",
    "null",
    "orth",
    "expm",
    "logm",
    "sqrtm",
    "mldivide",
    "mrdivide",
    "cond",
    "norm",
    "vecnorm",
    "lsqminnorm",
    "givens",
    "eps",
    "decomposition",
];
/// Bound on m*n*min(m,n): about a 1600-square factorization.
const MAX_WORK: f64 = 4.3e9;
/// chol runs blocked (faer) on its success path: n^3 up to about a 4100-square matrix (~1-2 s).
const CHOL_MAX_WORK: f64 = 6.9e10;

pub(super) fn handles(name: &str) -> bool {
    NAMES.contains(&name)
}

fn dm(m: &Matrix) -> DMatrix<f64> {
    DMatrix::from_column_slice(m.rows(), m.cols(), m.data())
}
fn mx(d: &DMatrix<f64>) -> Result<Matrix> {
    Matrix::from_column_vec(d.nrows(), d.ncols(), d.as_slice().to_vec())
}
fn val(d: &DMatrix<f64>) -> Result<Value> {
    Ok(Value::Matrix(mx(d)?))
}
fn norm1(d: &DMatrix<f64>) -> f64 {
    d.column_iter()
        .map(|c| c.iter().map(|x| x.abs()).sum::<f64>())
        .fold(0.0, |a, b| if b.is_nan() || b > a { b } else { a })
}
fn square(m: &Matrix) -> Result<usize> {
    if m.rows() == m.cols() {
        Ok(m.rows())
    } else {
        Err("Matrix must be square.".into())
    }
}
fn finite(m: &Matrix) -> bool {
    m.data().iter().all(|v| v.is_finite())
}
/// Minimum matrix order for the task-parallel dense Cholesky.
const CHOL_PAR_MIN: usize = 256;
/// Diagonal block order of the task-parallel Cholesky. Measured 2026-12-01 (20 workers,
/// n = 300..2000): 96, 128 and 192 tie, 64 is slower throughout and 256 up to n = 1000. 128 is
/// also faer's own block size, so the tasks repeat the block steps of the sequential call.
const CHOL_PAR_BLOCK: usize = 128;
/// Trailing update tiles: edge bounds, and tasks aimed at per worker so a busy worker holds
/// little of a step. Edges below 64 or one task per worker measured no faster.
const CHOL_PAR_TILE_MIN: usize = 64;
const CHOL_PAR_TILE_MAX: usize = 256;
const CHOL_PAR_TASKS_PER_WORKER: usize = 3;
/// Fewest panel rows per triangular-solve task.
const CHOL_PAR_PANEL_ROWS: usize = 64;

/// One sequential faer Cholesky of the lower triangle of `a`, in place. None when a pivot is
/// not positive.
fn faer_chol_seq(a: faer::MatMut<'_, f64>) -> Option<()> {
    use faer::Par;
    use faer::dyn_stack::{MemBuffer, MemStack};
    use faer::linalg::cholesky::llt::factor::{cholesky_in_place, cholesky_in_place_scratch};

    let req = cholesky_in_place_scratch::<f64>(a.nrows(), Par::Seq, Default::default());
    let mut mem = MemBuffer::new(req);
    cholesky_in_place(
        a,
        Default::default(),
        Par::Seq,
        MemStack::new(&mut mem),
        Default::default(),
    )
    .ok()?;
    Some(())
}

/// Blocked right-looking Cholesky of the lower triangle of the column-major order-`n` `buf`,
/// in place, on the current rayon pool. faer is built without its `rayon` feature: that pulls a
/// second thread pool (spindle, with loom and generator) into every program, and the Windows
/// PDF worker crashed on start with it. So faer itself always runs sequentially: each step
/// factors one diagonal block, then splits the panel solve L10 = A10 * L00^-T over row blocks
/// and the update of the trailing lower triangle A11 -= L10 * L10' over square tiles. Every
/// task calls one faer kernel with `Par::Seq` on a block no other task touches; square tiles
/// keep the rows of L10 a task packs proportional to its work. None when a pivot is not
/// positive, as the sequential call reports it.
fn chol_blocked_parallel(buf: &mut [f64], n: usize, threads: usize) -> Option<()> {
    use faer::linalg::matmul::matmul;
    use faer::linalg::matmul::triangular::{self, BlockStructure};
    use faer::linalg::triangular_solve::solve_lower_triangular_in_place;
    use faer::prelude::{Reborrow, ReborrowMut};
    use faer::{Accum, MatMut, Par};

    let threads = threads.max(1);
    let mut a = MatMut::from_column_major_slice_mut(buf, n, n);
    let mut j = 0;
    while j < n {
        let bs = CHOL_PAR_BLOCK.min(n - j);
        let (mut a00, _, mut a10, mut a11) = a.rb_mut().get_mut(j.., j..).split_at_mut(bs, bs);
        faer_chol_seq(a00.rb_mut())?;
        let m = n - j - bs;
        if m == 0 {
            break;
        }
        let l00 = a00.rb();
        let rows = m.div_ceil(threads).max(CHOL_PAR_PANEL_ROWS);
        rayon::scope(|s| {
            let mut rest = a10.rb_mut();
            while rest.nrows() > 0 {
                let take = rows.min(rest.nrows());
                let (head, tail) = rest.split_at_row_mut(take);
                rest = tail;
                // L00 * X = A10' for this row block of A10 (the columns of its transpose).
                s.spawn(move |_| {
                    solve_lower_triangular_in_place(l00, head.transpose_mut(), Par::Seq)
                });
            }
        });
        let l10 = a10.rb();
        let per_side = ((2 * threads * CHOL_PAR_TASKS_PER_WORKER) as f64)
            .sqrt()
            .ceil() as usize;
        let tile = (m / per_side).clamp(CHOL_PAR_TILE_MIN, CHOL_PAR_TILE_MAX);
        let count = m.div_ceil(tile);
        let edge = |k: usize| k * m / count;
        rayon::scope(|s| {
            let mut rest = a11.rb_mut();
            for cj in 0..count {
                let (c0, c1) = (edge(cj), edge(cj + 1));
                let (head, tail) = rest.split_at_col_mut(c1 - c0);
                rest = tail;
                // Rows above c0 of these columns are the upper triangle: never touched.
                let (_, mut col) = head.split_at_row_mut(c0);
                let lw = l10.get(c0..c1, ..);
                for ri in cj..count {
                    let (r0, r1) = (edge(ri), edge(ri + 1));
                    let (block, below) = col.split_at_row_mut(r1 - r0);
                    col = below;
                    if ri == cj {
                        s.spawn(move |_| {
                            triangular::matmul(
                                block,
                                BlockStructure::TriangularLower,
                                Accum::Add,
                                lw,
                                BlockStructure::Rectangular,
                                lw.transpose(),
                                BlockStructure::Rectangular,
                                -1.0,
                                Par::Seq,
                            )
                        });
                    } else {
                        s.spawn(move |_| {
                            matmul(
                                block,
                                Accum::Add,
                                l10.get(r0..r1, ..),
                                lw.transpose(),
                                -1.0,
                                Par::Seq,
                            )
                        });
                    }
                }
            }
        });
        j += bs;
    }
    Some(())
}

fn faer_dense_chol(data: &[f64], n: usize, lower: bool) -> Option<Matrix> {
    let mut buf = vec![0.0; n * n];
    if lower {
        for j in 0..n {
            let col = j * n;
            for i in j..n {
                let v = data[col + i];
                if !v.is_finite() {
                    return None;
                }
                buf[col + i] = v;
            }
        }
    } else {
        for j in 0..n {
            let col = j * n;
            for i in 0..=j {
                let v = data[col + i];
                if !v.is_finite() {
                    return None;
                }
                buf[i * n + j] = v;
            }
        }
    }
    let threads = rayon::current_num_threads();
    if n >= CHOL_PAR_MIN && threads > 1 {
        chol_blocked_parallel(&mut buf, n, threads)?;
    } else {
        faer_chol_seq(faer::MatMut::from_column_major_slice_mut(&mut buf, n, n))?;
    }
    let out = if lower {
        for j in 1..n {
            buf[j * n..j * n + j].fill(0.0);
        }
        buf
    } else {
        let mut r = vec![0.0; n * n];
        for j in 0..n {
            let col = j * n;
            for i in 0..=j {
                r[col + i] = buf[i * n + j];
            }
        }
        r
    };
    Matrix::from_column_vec(n, n, out).ok()
}

impl Engine {
    /// Division needs the execution output for numerical warnings; the other
    /// factorizations remain usable by immutable internal callers.
    pub fn linalg2_call_with_output(
        &mut self,
        name: &str,
        args: &[Value],
        outputs: usize,
        out: &mut Execution,
    ) -> Result<Option<Vec<Value>>> {
        if !matches!(name, "mldivide" | "mrdivide") {
            return self.linalg2_call(name, args, outputs);
        }
        self.check_cancel()?;
        if outputs > 1 {
            return Err("Too many output arguments.".into());
        }
        if args.len() != 2 {
            return Err(if args.len() < 2 {
                "Not enough input arguments."
            } else {
                "Too many input arguments."
            }
            .into());
        }
        // mldivide(D, B) is `D\B`; the object dispatches on its stored type.
        if args.iter().any(is_decomposition) {
            let op = if name == "mldivide" {
                Token::Backslash
            } else {
                Token::Slash
            };
            return decomposition_binary(self, &op, &args[0], &args[1], out).map(|x| Some(vec![x]));
        }
        let a = self.linalg2_real(name, &args[0])?;
        let b = self.linalg2_real(name, &args[1])?;
        self.linalg2_reserve(&[(a.rows(), a.cols()), (b.rows(), b.cols())])?;
        Ok(Some(vec![Value::Matrix(self.real_divide(
            name == "mldivide",
            &a,
            &b,
            out,
        )?)]))
    }

    /// `outputs` is the requested count (at least 1). Returns None for names of other families.
    pub fn linalg2_call(
        &self,
        name: &str,
        args: &[Value],
        outputs: usize,
    ) -> Result<Option<Vec<Value>>> {
        if !handles(name) {
            return Ok(None);
        }
        self.check_cancel()?;
        // Double `eps(X)` lives here so rank/pinv and the builtin share one gap.
        // Other call forms (no input, a class name, single) stay on their paths.
        if name == "eps" {
            if outputs > 1 {
                return Err("Too many output arguments.".into());
            }
            return self.linalg2_eps(args);
        }
        if name == "decomposition" {
            if outputs > 1 {
                return Err("Too many output arguments.".into());
            }
            return decomposition_new(self, args).map(|d| Some(vec![d]));
        }
        let max_outputs = match name {
            "lu" | "qr" => 3,
            "chol" | "givens" => 2,
            _ => 1,
        };
        if outputs > max_outputs {
            return Err("Too many output arguments.".into());
        }
        let (min_args, max_args) = match name {
            "lu" | "pinv" | "cond" | "norm" | "chol" | "qr" => (1, 2),
            "vecnorm" => (1, 3),
            "null" | "orth" | "expm" | "logm" | "sqrtm" => (1, 1),
            "lsqminnorm" => (2, 4),
            _ => (2, 2),
        };
        if args.len() < min_args {
            return Err("Not enough input arguments.".into());
        }
        if args.len() > max_args {
            return Err("Too many input arguments.".into());
        }
        if name == "lu" && matches!(args[0], Value::Complex(_)) {
            let mut out = self.cxl_lu(args, outputs)?;
            if super::complex_values::is_single_value(&args[0]) {
                for v in out.iter_mut().take(2) {
                    *v = super::complex_values::cast_single_value(
                        &self.cancel,
                        std::mem::replace(v, Value::Void),
                    )?;
                }
            }
            return Ok(Some(out));
        }
        if matches!(name, "qr" | "chol") && matches!(args[0], Value::Complex(_)) {
            let mut out = self.cxl_factor_call(name, args, outputs)?;
            if super::complex_values::is_single_value(&args[0]) {
                let keep = if name == "chol" { 1 } else { 2 };
                for v in out.iter_mut().take(keep) {
                    *v = super::complex_values::cast_single_value(
                        &self.cancel,
                        std::mem::replace(v, Value::Void),
                    )?;
                }
            }
            return Ok(Some(out));
        }
        if matches!(name, "pinv" | "null" | "orth" | "expm" | "cond" | "norm")
            && matches!(args[0], Value::Complex(_))
        {
            let value = self.cxl_linalg2_call(name, args)?;
            let value = if super::complex_values::is_single_value(&args[0]) {
                super::complex_values::cast_single_value(&self.cancel, value)?
            } else {
                value
            };
            return Ok(Some(vec![value]));
        }
        if name == "vecnorm" {
            return Ok(Some(vec![self.linalg2_vecnorm(args)?]));
        }
        if name == "givens" {
            return self.linalg2_givens(args, outputs).map(Some);
        }
        if name == "lsqminnorm" {
            return self.linalg2_lsqminnorm(args).map(Some);
        }
        let first = self.linalg2_real(name, &args[0])?;
        let mut inputs = vec![first];
        if matches!(name, "mldivide" | "mrdivide") {
            for v in &args[1..] {
                let m = self.linalg2_real(name, v)?;
                inputs.push(m);
            }
        }
        // Inputs were charged when evaluated; only new work buffers are checked here.
        // Outputs of the other functions are reserved in their own routines.
        let (ar, ac) = (inputs[0].rows(), inputs[0].cols());
        match name {
            "expm" => self.linalg2_reserve(&[(ar, ac); 8])?,
            "logm" | "sqrtm" => self.linalg2_reserve(&[(ar, ac); 5])?,
            "mldivide" => {
                self.linalg2_reserve(&[(ar, ac), (inputs[1].rows(), inputs[1].cols())])?
            }
            "mrdivide" => {
                self.linalg2_reserve(&[(ar, ac), (inputs[1].rows(), inputs[1].cols())])?
            }
            _ => {}
        }
        let a = &inputs[0];
        let option = |i: usize| -> Result<Option<String>> {
            args.get(i).map(|v| self.linalg2_text(name, v)).transpose()
        };
        let one = |v: Value| Ok(Some(vec![v]));
        match name {
            "lu" => {
                let vector = match option(1)? {
                    Some(s) if s == "vector" => true,
                    Some(s) if s == "matrix" => false,
                    Some(_) => return Err("Unknown lu option: use 'matrix' or 'vector'.".into()),
                    None if args.len() == 2 => {
                        return Err("Unknown lu option: use 'matrix' or 'vector'.".into());
                    }
                    None => false,
                };
                self.linalg2_lu(a, outputs, vector).map(Some)
            }
            "qr" => {
                let (economy, vector) = match args.get(1) {
                    None => (false, false),
                    Some(
                        v @ (Value::Text(_)
                        | Value::QuotedString(_)
                        | Value::Container(Array::Character(_))),
                    ) => match self.linalg2_text(name, v)?.as_str() {
                        "vector" => (false, true),
                        "matrix" => (false, false),
                        _ => return Err("Unknown qr option: use 'matrix' or 'vector'.".into()),
                    },
                    Some(v) => {
                        let z = self.linalg2_real(name, v)?;
                        if z.len() != 1 || z.data()[0] != 0.0 {
                            return Err("Second argument must be 0 (economy-size).".into());
                        }
                        (true, true)
                    }
                };
                self.linalg2_qr(a, outputs, economy, vector).map(Some)
            }
            "chol" => {
                let lower = match option(1)? {
                    None => false,
                    Some(s) if s.eq_ignore_ascii_case("lower") => true,
                    Some(s) if s.eq_ignore_ascii_case("upper") => false,
                    Some(_) => return Err("Unknown option: use 'lower' or 'upper'.".into()),
                };
                self.linalg2_chol(a, outputs, lower).map(Some)
            }
            "pinv" => {
                let tol = match args.get(1) {
                    None => None,
                    Some(v) => {
                        let t = self.linalg2_real(name, v)?;
                        if t.len() != 1 {
                            return Err("Tolerance must be a scalar.".into());
                        }
                        Some(t.data()[0])
                    }
                };
                one(Value::Matrix(self.linalg2_pinv(a, tol)?))
            }
            "null" | "orth" => one(Value::Matrix(self.linalg2_basis(a, name == "null")?)),
            "expm" => one(Value::Matrix(self.linalg2_expm(a)?)),
            "sqrtm" | "logm" => one(self.linalg2_schur_function(a, name == "logm")?),
            "mldivide" => one(Value::Matrix(inputs[0].solve(&inputs[1])?)),
            "mrdivide" => {
                let (a, b) = (&inputs[0], &inputs[1]);
                one(Value::Matrix(if b.len() == 1 {
                    a.map(|x| x / b.data()[0])
                } else {
                    b.transpose().solve(&a.transpose())?.transpose()
                }))
            }
            "cond" => {
                let p = self.linalg2_norm_kind(args.get(1), name)?;
                one(Value::Matrix(Matrix::scalar(self.linalg2_cond(a, p)?)))
            }
            _ => {
                let p = self.linalg2_norm_kind(args.get(1), name)?;
                one(Value::Matrix(Matrix::scalar(self.linalg2_norm(a, p)?)))
            }
        }
    }

    /// Elementwise double `eps(X)`. One numeric or logical argument only;
    /// every other form returns None so the existing error stays.
    fn linalg2_eps(&self, args: &[Value]) -> Result<Option<Vec<Value>>> {
        let [v] = args else {
            return Ok(None);
        };
        let m = match v {
            Value::Matrix(m) => m.clone(),
            Value::Logical(m) => m.to_numeric(&self.cancel)?,
            _ => return Ok(None),
        };
        self.preflight_elements(m.len())?;
        Ok(Some(vec![Value::Matrix(
            m.map(super::linear_algebra::eps_of),
        )]))
    }

    fn linalg2_real(&self, name: &str, v: &Value) -> Result<Matrix> {
        match v {
            Value::Matrix(m) => Ok(m.clone()),
            Value::Logical(m) => m.to_numeric(&self.cancel),
            Value::Complex(_) => Err(format!("{name}: complex inputs are not supported yet")),
            Value::Text(_) | Value::QuotedString(_) | Value::Container(Array::Character(_)) => Err(
                format!("Undefined function '{name}' for input arguments of type 'char'."),
            ),
            _ => Err(format!(
                "Undefined function '{name}' for input arguments of this type."
            )),
        }
    }
    fn linalg2_text(&self, name: &str, v: &Value) -> Result<String> {
        match v {
            Value::Text(s) | Value::QuotedString(s) => Ok(s.clone()),
            Value::Container(Array::Character(a)) => a.to_utf8(&self.cancel),
            _ => Err(format!("{name}: the option must be a character vector")),
        }
    }
    fn linalg2_work(&self, m: usize, n: usize) -> Result<()> {
        let work = (m as f64) * (n as f64) * (m.min(n) as f64);
        if work > MAX_WORK {
            return Err("The factorization exceeds the dense work limit of this version".into());
        }
        Ok(())
    }
    /// Checks result shapes against the Matrix element limit and the statement budget before
    /// anything of that size is allocated.
    fn linalg2_reserve(&self, shapes: &[(usize, usize)]) -> Result<()> {
        let mut units = 0usize;
        for &(rows, cols) in shapes {
            units = units.saturating_add(Matrix::checked_len(rows, cols)?);
        }
        self.preflight_elements(units)
    }

    // ---- lu -------------------------------------------------------------
    fn linalg2_lu(&self, a: &Matrix, outputs: usize, vector: bool) -> Result<Vec<Value>> {
        let (m, n) = (a.rows(), a.cols());
        let k = m.min(n);
        self.linalg2_work(m, n)?;
        let p_shape = if vector { (1, m) } else { (m, m) };
        self.linalg2_reserve(&match outputs {
            1 => vec![(m, n)],
            2 => vec![(m, k), (k, n)],
            _ => vec![(m, k), (k, n), p_shape],
        })?;
        if k == 0 {
            let l = DMatrix::zeros(m, k);
            let u = DMatrix::zeros(k, n);
            return Ok(match outputs {
                1 => vec![val(&DMatrix::zeros(m, n))?],
                2 => vec![val(&l)?, val(&u)?],
                _ => vec![val(&l)?, val(&u)?, self.linalg2_perm(m, &[], vector)?],
            });
        }
        let lu = dm(a).lu();
        let (mut l, u) = (lu.l(), lu.u());
        // order[i] = original row now at row i, so that P*A = L*U with P = I(order,:)
        let mut idx = DMatrix::from_fn(m, 1, |i, _| i as f64);
        lu.p().permute_rows(&mut idx);
        let order: Vec<usize> = idx.iter().map(|&v| v as usize).collect();
        Ok(match outputs {
            1 => {
                let y = DMatrix::from_fn(m, n, |i, j| if i <= j { u[(i, j)] } else { l[(i, j)] });
                vec![val(&y)?]
            }
            2 => {
                lu.p().inv_permute_rows(&mut l);
                vec![val(&l)?, val(&u)?]
            }
            _ => vec![val(&l)?, val(&u)?, self.linalg2_perm(m, &order, vector)?],
        })
    }
    fn linalg2_perm(&self, m: usize, order: &[usize], vector: bool) -> Result<Value> {
        let order: Vec<usize> = if order.is_empty() {
            (0..m).collect()
        } else {
            order.to_vec()
        };
        if vector {
            let v: Vec<f64> = order.iter().map(|&i| i as f64 + 1.0).collect();
            return Ok(Value::Matrix(Matrix::from_column_vec(1, m, v)?));
        }
        let mut p = DMatrix::zeros(m, m);
        for (i, &j) in order.iter().enumerate() {
            p[(i, j)] = 1.0;
        }
        val(&p)
    }

    // ---- qr -------------------------------------------------------------
    fn linalg2_qr(
        &self,
        a: &Matrix,
        outputs: usize,
        economy: bool,
        vector: bool,
    ) -> Result<Vec<Value>> {
        let (m, n) = (a.rows(), a.cols());
        self.linalg2_work(m, n.max(1))?;
        let pivot = outputs == 3;
        let k = m.min(n);
        let (r_rows, qc) = if economy { (k, k) } else { (m, m) };
        let e_shape = if vector { (1, n) } else { (n, n) };
        self.linalg2_reserve(&match outputs {
            1 => vec![(m, n)],
            2 => vec![(r_rows, n), (m, qc)],
            _ => vec![(r_rows, n), (m, qc), e_shape],
        })?;
        let mut h = a.data().to_vec();
        let mut tau = vec![0.0; k];
        let mut jpvt: Vec<usize> = (0..n).collect();
        let mut vn1: Vec<f64> = (0..n).map(|j| nrm2(&h[j * m..(j + 1) * m])).collect();
        let mut vn2 = vn1.clone();
        let tol3z = f64::EPSILON.sqrt();
        for i in 0..k {
            self.check_cancel()?;
            if pivot {
                let mut best = i;
                for j in i + 1..n {
                    if vn1[j] > vn1[best] {
                        best = j;
                    }
                }
                if best != i {
                    for r in 0..m {
                        h.swap(best * m + r, i * m + r);
                    }
                    jpvt.swap(best, i);
                    vn1[best] = vn1[i];
                    vn2[best] = vn2[i];
                }
            }
            tau[i] = larfg(&mut h[i * m + i..(i + 1) * m]);
            if tau[i] != 0.0 {
                for j in i + 1..n {
                    apply_reflector(&mut h, m, i, tau[i], j);
                }
            }
            if pivot {
                for j in i + 1..n {
                    if vn1[j] != 0.0 {
                        let t = (h[j * m + i].abs() / vn1[j]).powi(2);
                        let t = (1.0 - t).max(0.0);
                        let t2 = t * (vn1[j] / vn2[j]).powi(2);
                        if t2 <= tol3z {
                            vn1[j] = nrm2(&h[j * m + i + 1..(j + 1) * m]);
                            vn2[j] = vn1[j];
                        } else {
                            vn1[j] *= t.sqrt();
                        }
                    }
                }
            }
        }
        // One output retains the packed DGEQRF form, including the Householder vectors,
        // even for qr(A,0). Move the existing buffer instead of allocating a triangle.
        if outputs == 1 {
            return Ok(vec![Value::Matrix(Matrix::from_column_vec(m, n, h)?)]);
        }
        // R: upper triangle of h, economy trims to k rows.
        let r = DMatrix::from_fn(r_rows, n, |i, j| if i <= j { h[j * m + i] } else { 0.0 });
        let mut q = DMatrix::from_fn(m, qc, |i, j| if i == j { 1.0 } else { 0.0 });
        {
            let qs = q.as_mut_slice();
            for i in (0..k).rev() {
                self.check_cancel()?;
                if tau[i] == 0.0 {
                    continue;
                }
                let v: Vec<f64> = std::iter::once(1.0)
                    .chain(h[i * m + i + 1..(i + 1) * m].iter().copied())
                    .collect();
                for j in i..qc {
                    let col = &mut qs[j * m + i..(j + 1) * m];
                    let w: f64 = col.iter().zip(&v).map(|(c, x)| c * x).sum::<f64>() * tau[i];
                    for (c, x) in col.iter_mut().zip(&v) {
                        *c -= w * x;
                    }
                }
            }
        }
        let mut out = vec![val(&q)?, val(&r)?];
        if pivot {
            out.push(if vector {
                let v: Vec<f64> = jpvt.iter().map(|&j| j as f64 + 1.0).collect();
                Value::Matrix(Matrix::from_column_vec(1, n, v)?)
            } else {
                let mut e = DMatrix::zeros(n, n);
                for (c, &j) in jpvt.iter().enumerate() {
                    e[(j, c)] = 1.0;
                }
                val(&e)?
            });
        }
        Ok(out)
    }

    // ---- chol -----------------------------------------------------------
    fn linalg2_chol(&self, a: &Matrix, outputs: usize, lower: bool) -> Result<Vec<Value>> {
        let n = square(a)?;
        if (n as f64).powi(3) > CHOL_MAX_WORK {
            return Err("The factorization exceeds the dense work limit of this version".into());
        }
        self.linalg2_reserve(&[(n, n)])?;
        if n > 16 {
            self.check_cancel()?;
            if let Some(m) = faer_dense_chol(a.data(), n, lower) {
                self.check_cancel()?;
                let mut v = vec![Value::Matrix(m)];
                if outputs == 2 {
                    v.push(Value::Matrix(Matrix::scalar(0.0)));
                }
                return Ok(v);
            }
            self.check_cancel()?;
        }
        // Upper factor of the triangle MATLAB reads: upper for 'upper', transposed lower for 'lower'.
        let src = if lower { a.transpose() } else { a.clone() };
        let s = src.data();
        let mut r = vec![0.0; n * n];
        let mut fail = 0usize;
        'cols: for j in 0..n {
            self.check_cancel()?;
            for i in 0..j {
                let dot: f64 = (0..i).map(|k| r[i * n + k] * r[j * n + k]).sum();
                r[j * n + i] = (s[j * n + i] - dot) / r[i * n + i];
            }
            let d = s[j * n + j] - (0..j).map(|k| r[j * n + k].powi(2)).sum::<f64>();
            if d.is_nan() || d <= 0.0 {
                fail = j + 1;
                break 'cols;
            }
            r[j * n + j] = d.sqrt();
        }
        if fail > 0 && outputs < 2 {
            return Err("Matrix must be positive definite.".into());
        }
        let size = if fail > 0 { fail - 1 } else { n };
        let mut out = DMatrix::from_fn(size, size, |i, j| if i <= j { r[j * n + i] } else { 0.0 });
        if lower {
            out = out.transpose();
        }
        let mut v = vec![val(&out)?];
        if outputs == 2 {
            v.push(Value::Matrix(Matrix::scalar(fail as f64)));
        }
        Ok(v)
    }

    // ---- SVD based ------------------------------------------------------
    fn linalg2_svd(
        &self,
        a: &DMatrix<f64>,
        vectors: bool,
    ) -> Result<SVD<f64, nalgebra::Dyn, nalgebra::Dyn>> {
        if a.iter().any(|v| !v.is_finite()) {
            return Err("Input to SVD must not contain NaN or Inf.".into());
        }
        self.linalg2_work(a.nrows(), a.ncols())?;
        self.check_cancel()?;
        let mut svd = SVD::try_new(a.clone(), vectors, vectors, f64::EPSILON, 0)
            .ok_or("SVD did not converge.")?;
        svd.sort_by_singular_values();
        self.check_cancel()?;
        Ok(svd)
    }
    /// Plane rotation G = [c s; -s c] with G * [x; y] = [r; 0], c >= 0
    /// (the sign of x moves into r), as GNU Octave's givens returns it.
    fn linalg2_givens(&self, args: &[Value], outputs: usize) -> Result<Vec<Value>> {
        let mut xy = [0.; 2];
        for (slot, v) in xy.iter_mut().zip(args) {
            let m = self.linalg2_real("givens", v)?;
            if m.len() != 1 {
                return Err("givens: x and y must be scalars".into());
            }
            *slot = m.data()[0];
        }
        let [x, y] = xy;
        let r = x.hypot(y);
        let (c, s) = if r == 0. {
            (1., 0.)
        } else {
            let sign = if x < 0. { -1. } else { 1. };
            (x.abs() / r, sign * y / r)
        };
        Ok(if outputs > 1 {
            vec![
                Value::Matrix(Matrix::scalar(c)),
                Value::Matrix(Matrix::scalar(s)),
            ]
        } else {
            vec![Value::Matrix(Matrix::from_column_vec(
                2,
                2,
                vec![c, -s, s, c],
            )?)]
        })
    }
    /// Minimum-norm least-squares solution pinv(A, tol) * B; rank-deficient
    /// systems keep only singular values above tol (default max(m, n) * eps(norm(A))).
    fn linalg2_lsqminnorm(&self, args: &[Value]) -> Result<Vec<Value>> {
        let a = self.linalg2_real("lsqminnorm", &args[0])?;
        let b = self.linalg2_real("lsqminnorm", &args[1])?;
        if a.rows() != b.rows() {
            return Err("lsqminnorm: A and B must have the same number of rows".into());
        }
        let mut tol = None;
        for (i, v) in args[2..].iter().enumerate() {
            if v.is_character() || matches!(v, Value::QuotedString(_)) {
                let flag = self.linalg2_text("lsqminnorm", v)?.to_ascii_lowercase();
                if flag != "warn" && flag != "nowarn" {
                    return Err("lsqminnorm: the option must be 'warn' or 'nowarn'".into());
                }
            } else if i == 0 {
                let t = self.linalg2_real("lsqminnorm", v)?;
                if t.len() > 1 || t.data().first().is_some_and(|t| t.is_nan() || *t < 0.) {
                    return Err("lsqminnorm: tol must be a nonnegative scalar".into());
                }
                tol = t.data().first().copied();
            } else {
                return Err("lsqminnorm: expected lsqminnorm(A, B, tol, 'warn' | 'nowarn')".into());
            }
        }
        if !finite(&a) || !finite(&b) {
            return Err("lsqminnorm: A and B must be finite".into());
        }
        let p = self.linalg2_pinv(&a, tol)?;
        if p.cols() == 0 || b.cols() == 0 {
            return Ok(vec![Value::Matrix(Matrix::filled(a.cols(), b.cols(), 0.)?)]);
        }
        self.linalg2_reserve(&[(a.cols(), b.cols())])?;
        Ok(vec![val(&self.linalg2_gemm(&dm(&p), &dm(&b))?)?])
    }
    fn linalg2_pinv(&self, a: &Matrix, tol: Option<f64>) -> Result<Matrix> {
        let (m, n) = (a.rows(), a.cols());
        if m == 0 || n == 0 {
            return Matrix::filled(n, m, 0.0);
        }
        self.linalg2_reserve(&[(m, n), (n, m)])?;
        let svd = self.linalg2_svd(&dm(a), true)?;
        let s = &svd.singular_values;
        let smax = s.iter().copied().fold(0.0, f64::max);
        let tol = tol.unwrap_or(m.max(n) as f64 * super::linear_algebra::eps_of(smax));
        let (u, vt) = (svd.u.as_ref().unwrap(), svd.v_t.as_ref().unwrap());
        let r = s.iter().filter(|&&x| x > tol).count();
        if r == 0 {
            return Matrix::filled(n, m, 0.0);
        }
        let vs = DMatrix::from_fn(n, r, |i, j| vt[(j, i)] / s[j]);
        mx(&(vs * u.columns(0, r).transpose()))
    }
    fn linalg2_basis(&self, a: &Matrix, null: bool) -> Result<Matrix> {
        let (m, n) = (a.rows(), a.cols());
        if m == 0 || n == 0 {
            return if null {
                Matrix::identity(n, n)
            } else {
                Matrix::filled(if n == 0 { m } else { 0 }, 0, 0.0)
            };
        }
        // Pad wide matrices with zero rows so that V is the full n-by-n factor. Bound the padded
        // copy, its U and V and the basis before any of them is allocated.
        let rows = m.max(n);
        self.linalg2_work(rows, n)?;
        self.linalg2_reserve(&[(rows, n), (rows, n), (n, n), (n, n)])?;
        let mut padded = dm(a);
        if m < n {
            padded = padded.insert_rows(m, n - m, 0.0);
        }
        let svd = self.linalg2_svd(&padded, true)?;
        let s = &svd.singular_values;
        let smax = s.iter().copied().fold(0.0, f64::max);
        let tol = rows as f64 * smax * f64::EPSILON;
        let r = s.iter().filter(|&&x| x > tol).count();
        if null {
            let vt = svd.v_t.as_ref().unwrap();
            let z = DMatrix::from_fn(n, n - r, |i, j| {
                let x = vt[(r + j, i)];
                if x.abs() < f64::EPSILON { 0.0 } else { x }
            });
            mx(&z)
        } else {
            let u = svd.u.as_ref().unwrap();
            mx(&u.columns(0, r).into_owned().resize_vertically(m, 0.0))
        }
    }
    fn linalg2_cond(&self, a: &Matrix, p: NormKind) -> Result<f64> {
        if a.is_empty() {
            return Ok(0.0);
        }
        if let NormKind::P(x) = p
            && x == 2.0
        {
            if a.data().iter().any(|v| !v.is_finite()) {
                return Err("Input to SVD must not contain NaN or Inf.".into());
            }
            let svd = self.linalg2_svd(&dm(a), false)?;
            let s = &svd.singular_values;
            let (hi, lo) = (
                s.iter().copied().fold(0.0, f64::max),
                s.iter().copied().fold(f64::INFINITY, f64::min),
            );
            return Ok(if lo == 0.0 { f64::INFINITY } else { hi / lo });
        }
        if let NormKind::P(x) = p
            && !(x == 1.0 || x == f64::INFINITY)
        {
            return Err("The only matrix norms available are 1, 2, inf, and 'fro'.".into());
        }
        if a.rows() != a.cols() {
            return Err("A is rectangular.  Use the 2 norm.".into());
        }
        if !finite(a) {
            return Ok(f64::NAN);
        }
        // norm(A,p)*norm(inv(A),p); the inverse comes from an LU solve against the identity.
        self.linalg2_reserve(&[(a.rows(), a.rows()), (a.rows(), a.rows())])?;
        let inverse = match dm(a).lu().solve(&DMatrix::identity(a.rows(), a.rows())) {
            Some(i) => i,
            None => return Ok(f64::INFINITY),
        };
        let inv = mx(&inverse)?;
        Ok(self.linalg2_norm(a, p)? * self.linalg2_norm(&inv, p)?)
    }

    // ---- norm -----------------------------------------------------------
    fn linalg2_norm_kind(&self, v: Option<&Value>, name: &str) -> Result<NormKind> {
        let Some(v) = v else {
            return Ok(NormKind::P(2.0));
        };
        if let Ok(s) = self.linalg2_text(name, v) {
            return match s.to_ascii_lowercase().as_str() {
                "fro" => Ok(NormKind::Fro),
                "inf" => Ok(NormKind::P(f64::INFINITY)),
                _ => Err("The only matrix norms available are 1, 2, inf, and 'fro'.".into()),
            };
        }
        let p = self.linalg2_real(name, v)?;
        if p.len() != 1 {
            return Err("Unknown norm option: p must be a scalar.".into());
        }
        Ok(NormKind::P(p.data()[0]))
    }

    // ---- vecnorm --------------------------------------------------------
    fn linalg2_vecnorm(&self, args: &[Value]) -> Result<Value> {
        let input = &args[0];
        let single = match input {
            Value::Matrix(_) | Value::Logical(_) => false,
            Value::Complex(z) => z.is_single(),
            Value::Container(Array::Typed(t)) => t.class() == NumericClass::Single,
            _ => return Err("vecnorm: input must be numeric or logical.".into()),
        };
        let magnitude = |i: usize| match input {
            Value::Matrix(m) => m.data()[i].abs(),
            Value::Complex(m) => {
                let z = m.data()[i];
                if z.re.is_nan() || z.im.is_nan() {
                    f64::NAN
                } else {
                    z.re.hypot(z.im)
                }
            }
            Value::Logical(m) => f64::from(u8::from(m.data()[i] != 0)),
            Value::Container(Array::Typed(t)) => t.real(i).abs(),
            _ => unreachable!(),
        };
        let scalar = |value: &Value, error: &str| -> Result<Option<f64>> {
            match value {
                Value::Matrix(m) if m.len() <= 1 => Ok(m.data().first().copied()),
                Value::Logical(m) if m.len() <= 1 => {
                    Ok(m.data().first().map(|&b| f64::from(u8::from(b != 0))))
                }
                Value::Container(Array::Typed(t)) if t.len() <= 1 => {
                    Ok((!t.is_empty()).then(|| t.real(0)))
                }
                _ => Err(error.into()),
            }
        };
        const P_ERROR: &str = "vecnorm: p must be a positive scalar or Inf.";
        const DIM_ERROR: &str = "vecnorm: dim must be a positive integer scalar.";
        let p = match args.get(1) {
            None => 2.0,
            Some(v) => scalar(v, P_ERROR)?.unwrap_or(2.0),
        };
        if p.is_nan() || p <= 0.0 {
            return Err(P_ERROR.into());
        }
        let mut dims = input.dims().into_owned();
        let axis = match args.get(2) {
            None => dims.iter().position(|&d| d != 1).unwrap_or(0),
            Some(v) => {
                let d = scalar(v, DIM_ERROR)?.ok_or(DIM_ERROR)?;
                if !d.is_finite() || d < 1.0 || d.fract() != 0.0 || d > usize::MAX as f64 {
                    return Err(DIM_ERROR.into());
                }
                d as usize - 1
            }
        };
        let extent = dims.get_mut(axis).map_or(1, |d| std::mem::replace(d, 1));
        let rows = dims[0];
        let cols = super::nd::shape_product(&dims[1..])?;
        let out_len = rows
            .checked_mul(cols)
            .ok_or("vecnorm: output size overflow")?;
        let out_units = if single { out_len.div_ceil(2) } else { out_len };
        let scratch = if out_len == 0 || extent == 1 {
            0
        } else {
            extent
        };
        self.preflight_elements(out_units.saturating_add(scratch))?;
        Matrix::checked_len(rows, cols)?;

        let (inner, outer) = if out_len == 0 {
            (0, 0)
        } else {
            let inner = super::nd::shape_product(&dims[..axis.min(dims.len())])?;
            (inner, out_len / inner)
        };
        let mut out_data = Vec::with_capacity(if single { 0 } else { out_len });
        let mut single_data = Vec::with_capacity(if single { out_len } else { 0 });
        let mut fiber = vec![0.0; scratch];
        for o in 0..outer {
            let base = o * inner * extent;
            for i in 0..inner {
                if (o * inner + i).is_multiple_of(1024) {
                    self.check_cancel()?;
                }
                for (chunk_index, chunk) in fiber.chunks_mut(8192).enumerate() {
                    if chunk_index != 0 {
                        self.check_cancel()?;
                    }
                    for (offset, value) in chunk.iter_mut().enumerate() {
                        let s = chunk_index * 8192 + offset;
                        *value = magnitude(base + i + s * inner);
                    }
                }
                let val = if extent == 0 {
                    0.0
                } else if extent == 1 {
                    magnitude(base + i)
                } else if p == 2.0 {
                    nrm2(&fiber)
                } else if p == 1.0 {
                    fiber.iter().sum()
                } else if p == f64::INFINITY {
                    if fiber.iter().any(|v| v.is_nan()) {
                        f64::NAN
                    } else {
                        fiber.iter().copied().fold(0.0, f64::max)
                    }
                } else {
                    scaled_p_norm(&fiber, p)
                };
                if single {
                    single_data.push(val as f32);
                } else {
                    out_data.push(val);
                }
            }
        }
        if single {
            let data = TypedData::Single(single_data.into());
            Ok(Value::Container(
                TypedArray::checked(rows, cols, data)?
                    .with_dims(&dims)?
                    .into(),
            ))
        } else {
            Ok(Value::Matrix(
                Matrix::from_column_vec(rows, cols, out_data)?.with_dims(&dims)?,
            ))
        }
    }
    fn linalg2_norm(&self, a: &Matrix, p: NormKind) -> Result<f64> {
        if a.is_empty() {
            return Ok(0.0);
        }
        let d = a.data();
        let vector = a.rows() == 1 || a.cols() == 1;
        let two = |d: &[f64]| nrm2(d);
        if vector {
            return Ok(match p {
                NormKind::Fro | NormKind::P(2.0) => two(d),
                // f64::max/min drop a NaN operand, so any NaN decides the result first.
                NormKind::P(x) if x.is_infinite() && d.iter().any(|v| v.is_nan()) => f64::NAN,
                NormKind::P(x) if x == f64::INFINITY => {
                    d.iter().fold(0.0, |m, v| f64::max(m, v.abs()))
                }
                NormKind::P(x) if x == f64::NEG_INFINITY => {
                    d.iter().fold(f64::INFINITY, |m, v| f64::min(m, v.abs()))
                }
                NormKind::P(1.0) => d.iter().map(|v| v.abs()).sum(),
                // Any other real p, zero and negative included: norm([3 4],0) is Inf.
                NormKind::P(x) => scaled_p_norm(d, x),
            });
        }
        if d.iter().any(|v| v.is_nan()) {
            return Ok(f64::NAN);
        }
        Ok(match p {
            NormKind::Fro => two(d),
            NormKind::P(1.0) => (0..a.cols())
                .map(|c| {
                    d[c * a.rows()..(c + 1) * a.rows()]
                        .iter()
                        .map(|v| v.abs())
                        .sum::<f64>()
                })
                .fold(0.0, f64::max),
            NormKind::P(x) if x == f64::INFINITY => (0..a.rows())
                .map(|r| {
                    (0..a.cols())
                        .map(|c| d[c * a.rows() + r].abs())
                        .sum::<f64>()
                })
                .fold(0.0, f64::max),
            NormKind::P(2.0) => {
                if d.iter().any(|v| v.is_infinite()) {
                    return Ok(f64::INFINITY);
                }
                let svd = self.linalg2_svd(&dm(a), false)?;
                svd.singular_values.iter().copied().fold(0.0, f64::max)
            }
            NormKind::P(_) => {
                return Err("The only matrix norms available are 1, 2, inf, and 'fro'.".into());
            }
        })
    }

    // ---- matrix functions -----------------------------------------------
    fn linalg2_gemm(&self, a: &DMatrix<f64>, b: &DMatrix<f64>) -> Result<DMatrix<f64>> {
        self.check_cancel()?;
        Ok(dm(&mx(a)?.mul(&mx(b)?)?))
    }
    fn linalg2_expm(&self, a: &Matrix) -> Result<Matrix> {
        let n = square(a)?;
        if n == 0 {
            return Ok(a.clone());
        }
        if n == 1 {
            return Ok(Matrix::scalar(a.data()[0].exp()));
        }
        self.linalg2_work(n, n)?;
        let a = dm(a);
        let nrm = norm1(&a);
        if !nrm.is_finite() {
            return Matrix::filled(n, n, f64::NAN);
        }
        const THETA: [(usize, f64); 5] = [
            (3, 1.495585217958292e-2),
            (5, 2.53939833006323e-1),
            (7, 9.504178996162932e-1),
            (9, 2.097847961257068e0),
            (13, 5.371920351148152e0),
        ];
        let (order, scale) = match THETA.iter().find(|(_, t)| nrm <= *t) {
            Some((m, _)) => (*m, 0),
            None => (13, ((nrm / THETA[4].1).log2().ceil() as i32).clamp(0, 1100)),
        };
        let a = if scale > 0 { &a / 2f64.powi(scale) } else { a };
        let id = DMatrix::<f64>::identity(n, n);
        let (u, v) = if order == 13 {
            const B: [f64; 14] = [
                64764752532480000.,
                32382376266240000.,
                7771770303897600.,
                1187353796428800.,
                129060195264000.,
                10559470521600.,
                670442572800.,
                33522128640.,
                1323241920.,
                40840800.,
                960960.,
                16380.,
                182.,
                1.,
            ];
            let a2 = self.linalg2_gemm(&a, &a)?;
            let a4 = self.linalg2_gemm(&a2, &a2)?;
            let a6 = self.linalg2_gemm(&a2, &a4)?;
            let t1 = &a6 * B[13] + &a4 * B[11] + &a2 * B[9];
            let u0 =
                self.linalg2_gemm(&a6, &t1)? + &a6 * B[7] + &a4 * B[5] + &a2 * B[3] + &id * B[1];
            let u = self.linalg2_gemm(&a, &u0)?;
            let t2 = &a6 * B[12] + &a4 * B[10] + &a2 * B[8];
            let v =
                self.linalg2_gemm(&a6, &t2)? + &a6 * B[6] + &a4 * B[4] + &a2 * B[2] + &id * B[0];
            (u, v)
        } else {
            let b: &[f64] = match order {
                3 => &[120., 60., 12., 1.],
                5 => &[30240., 15120., 3360., 420., 30., 1.],
                7 => &[
                    17297280., 8648640., 1995840., 277200., 25200., 1512., 56., 1.,
                ],
                _ => &[
                    17643225600.,
                    8821612800.,
                    2075673600.,
                    302702400.,
                    30270240.,
                    2162160.,
                    110880.,
                    3960.,
                    90.,
                    1.,
                ],
            };
            let a2 = self.linalg2_gemm(&a, &a)?;
            let mut pows = vec![id.clone(), a2.clone()];
            for _ in 2..=order / 2 {
                let next = self.linalg2_gemm(pows.last().unwrap(), &a2)?;
                pows.push(next);
            }
            let mut u0 = DMatrix::zeros(n, n);
            let mut v = DMatrix::zeros(n, n);
            for (j, p) in pows.iter().enumerate() {
                v += p * b[2 * j];
                if 2 * j + 1 < b.len() {
                    u0 += p * b[2 * j + 1];
                }
            }
            (self.linalg2_gemm(&a, &u0)?, v)
        };
        let mut r = (&v - &u)
            .lu()
            .solve(&(&v + &u))
            .ok_or("expm: Pade denominator is singular")?;
        for _ in 0..scale {
            r = self.linalg2_gemm(&r, &r)?;
        }
        mx(&r)
    }

    /// sqrtm / logm through the complex Schur form A = Q T Q^H.
    fn linalg2_schur_function(&self, a: &Matrix, log: bool) -> Result<Value> {
        let n = square(a)?;
        if n == 0 {
            return Ok(Value::Matrix(a.clone()));
        }
        self.linalg2_work(n, n)?;
        let cancel = &self.cancel;
        if !finite(a) {
            return Ok(Value::Matrix(Matrix::filled(n, n, f64::NAN)?));
        }
        let ac = dm(a).map(|x| C64::new(x, 0.0));
        let anorm = norm1(&dm(a));
        // An upper triangular A is its own Schur form (Q = I), as in MATLAB; skipping Q also keeps
        // Inf entries of a singular sqrtm out of a Q*F*Q' product that would turn them into NaN.
        let upper = (0..n).all(|j| (j + 1..n).all(|i| a.get(i, j) == 0.0));
        let (q, mut t) = if upper {
            (None, ac)
        } else {
            let schur = nalgebra::linalg::Schur::try_new(ac, f64::EPSILON, 1000 * n + 10000)
                .ok_or("Schur decomposition did not converge.")?;
            self.check_cancel()?;
            let (q, t) = schur.unpack();
            (Some(q), t)
        };
        // A is real: snap numerically real eigenvalues exactly onto the real axis, as real Schur does.
        let snap = 100.0 * f64::EPSILON * anorm.max(f64::MIN_POSITIVE);
        let mut complex_result = false;
        for i in 0..n {
            if t[(i, i)].im.abs() <= snap {
                t[(i, i)].im = 0.0;
                if t[(i, i)].re < 0.0 {
                    complex_result = true;
                }
            }
        }
        for j in 0..n {
            for i in j + 1..n {
                t[(i, j)] = C64::new(0.0, 0.0);
            }
        }
        let f = if log {
            if (0..n).any(|i| t[(i, i)].norm() == 0.0) {
                return Err(
                    "logm: the principal logarithm is not defined for a singular matrix.".into(),
                );
            }
            self.linalg2_tri_log(&t)?
        } else {
            self.linalg2_tri_sqrt(&t)?
        };
        let x = match &q {
            Some(q) => q * f * q.adjoint(),
            None => f,
        };
        if complex_result {
            let data: Vec<C64> = x.as_slice().to_vec();
            return Ok(Value::Complex(ComplexMatrix::from_column_vec(
                n, n, data, cancel,
            )?));
        }
        let re: Vec<f64> = x.iter().map(|z| z.re).collect();
        Ok(Value::Matrix(Matrix::from_column_vec(n, n, re)?))
    }
    fn linalg2_tri_sqrt(&self, t: &DMatrix<C64>) -> Result<DMatrix<C64>> {
        let n = t.nrows();
        let diagonal = (0..n).all(|j| (0..j).all(|i| t[(i, j)] == C64::new(0.0, 0.0)));
        let mut r = DMatrix::from_element(n, n, C64::new(0.0, 0.0));
        for j in 0..n {
            self.check_cancel()?;
            r[(j, j)] = t[(j, j)].sqrt();
            // MATLAB handles diagonal matrices directly, including zeros(n).
            if diagonal {
                continue;
            }
            for i in (0..j).rev() {
                let mut s = t[(i, j)];
                for k in i + 1..j {
                    s -= r[(i, k)] * r[(k, j)];
                }
                let d = r[(i, i)] + r[(j, j)];
                // For a nondiagonal real triangular matrix retain IEEE division:
                // 0/0 is NaN and nonzero/0 is Inf, as in the reference recurrence.
                r[(i, j)] = if d.re == 0.0 && d.im == 0.0 && s.im == 0.0 {
                    C64::new(s.re / d.re, 0.0)
                } else {
                    s / d
                };
            }
        }
        Ok(r)
    }
    /// Inverse scaling and squaring with a [7/7] Pade (Gauss-Legendre) log of a triangular matrix.
    fn linalg2_tri_log(&self, t: &DMatrix<C64>) -> Result<DMatrix<C64>> {
        let n = t.nrows();
        let id = DMatrix::<C64>::identity(n, n);
        let mut s = t.clone();
        let mut k = 0;
        let cnorm1 = |m: &DMatrix<C64>| {
            m.column_iter()
                .map(|c| c.iter().map(|z| z.norm()).sum::<f64>())
                .fold(0.0, f64::max)
        };
        while cnorm1(&(&s - &id)) > 0.25 && k < 64 {
            s = self.linalg2_tri_sqrt(&s)?;
            k += 1;
        }
        let x = &s - &id;
        const NODES: [(f64, f64); 7] = [
            (0.0, 0.4179591836734694),
            (0.4058451513773972, 0.3818300505051189),
            (-0.4058451513773972, 0.3818300505051189),
            (0.7415311855993945, 0.27970539148927664),
            (-0.7415311855993945, 0.27970539148927664),
            (0.9491079123427585, 0.1294849661688697),
            (-0.9491079123427585, 0.1294849661688697),
        ];
        let mut sum = DMatrix::from_element(n, n, C64::new(0.0, 0.0));
        for (node, weight) in NODES {
            self.check_cancel()?;
            let denominator = &id + &x * C64::new((1.0 + node) / 2.0, 0.0);
            let y = denominator
                .solve_upper_triangular(&x)
                .ok_or("logm: triangular solve failed")?;
            sum += y * C64::new(weight / 2.0, 0.0);
        }
        let mut l = sum * C64::new(2f64.powi(k), 0.0);
        for i in 0..n {
            l[(i, i)] = t[(i, i)].ln();
        }
        Ok(l)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum NormKind {
    P(f64),
    Fro,
}

fn nrm2(d: &[f64]) -> f64 {
    let scale = d.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    if scale == 0.0 || !scale.is_finite() {
        return if d.iter().any(|v| v.is_nan()) {
            f64::NAN
        } else {
            scale
        };
    }
    scale * d.iter().map(|v| (v / scale).powi(2)).sum::<f64>().sqrt()
}

/// Normalize before powering so representable results do not overflow or
/// underflow in the intermediate sum. Negative p uses the smallest magnitude
/// instead: its normalized powers must also be at most one.
fn scaled_p_norm(d: &[f64], p: f64) -> f64 {
    if p == 0.0 {
        return (d.len() as f64).powf(1.0 / p);
    }
    if p.is_nan() || d.iter().any(|v| v.is_nan()) {
        return f64::NAN;
    }
    let scale = if p < 0.0 {
        d.iter().fold(f64::INFINITY, |m, v| m.min(v.abs()))
    } else {
        d.iter().fold(0.0_f64, |m, v| m.max(v.abs()))
    };
    if scale == 0.0 || scale.is_infinite() {
        return scale;
    }
    let sum = d.iter().map(|v| (v.abs() / scale).powf(p)).sum::<f64>();
    let factor = sum.powf(1.0 / p);
    if factor.is_finite() && factor > 0.0 {
        scale * factor
    } else {
        (scale.ln() + sum.ln() / p).exp()
    }
}

/// LAPACK dlarfg on x = [alpha, rest]: stores beta in x[0], v (v0 = 1 implied) in rest; returns tau.
/// beta comes from a scaled norm and hypot; a beta below safmin is rescaled as dlarfg does, and
/// where |alpha - beta| = |alpha| + |beta| overflows, tau and v are formed from alpha/beta.
fn larfg(x: &mut [f64]) -> f64 {
    let mut alpha = x[0];
    let mut xnorm = nrm2(&x[1..]);
    if xnorm == 0.0 {
        return 0.0;
    }
    let mut beta = -alpha.hypot(xnorm).copysign(alpha);
    let safmin = f64::MIN_POSITIVE / (f64::EPSILON / 2.0);
    let mut knt = 0;
    if beta.abs() < safmin {
        let rsafmn = 1.0 / safmin;
        while beta.abs() < safmin && knt < 20 {
            knt += 1;
            for v in &mut x[1..] {
                *v *= rsafmn;
            }
            beta *= rsafmn;
            alpha *= rsafmn;
        }
        xnorm = nrm2(&x[1..]);
        beta = -alpha.hypot(xnorm).copysign(alpha);
    }
    let tau = if (alpha - beta).is_finite() {
        let scale = 1.0 / (alpha - beta);
        for v in &mut x[1..] {
            *v *= scale;
        }
        (beta - alpha) / beta
    } else {
        // alpha and beta have opposite signs, so ratio is in [-1, 0] and ratio - 1 in [-2, -1].
        let ratio = alpha / beta;
        for v in &mut x[1..] {
            *v = (*v / beta) / (ratio - 1.0);
        }
        1.0 - ratio
    };
    for _ in 0..knt {
        beta *= safmin;
    }
    x[0] = beta;
    tau
}

/// Apply H = I - tau v v' (v stored below the diagonal of column i, v0 = 1) to column j.
fn apply_reflector(h: &mut [f64], m: usize, i: usize, tau: f64, j: usize) {
    let (left, right) = h.split_at_mut(j * m);
    let v = &left[i * m + i + 1..(i + 1) * m];
    let col = &mut right[i..m];
    let w = (col[0] + v.iter().zip(&col[1..]).map(|(a, b)| a * b).sum::<f64>()) * tau;
    col[0] -= w;
    for (c, a) in col[1..].iter_mut().zip(v) {
        *c -= w * a;
    }
}

// ---- decomposition ----------------------------------------------------
// `decomposition(A, 'banded')` is a value object: a language-object struct
// (lang_more's tag field) that keeps the matrix it was built from, sharing its
// storage, together with the declared type. class, isa, disp and the read-only
// properties come from that facade; the matrix slot is private. A later change
// of the caller's variable does not reach the object.
//
// `D\B` dispatches on the stored type. The banded type runs the checked square
// solve of `A\B` on the stored matrix: LU with partial pivoting (substitution
// when the matrix is triangular) and the same singular and RCOND warnings.
// That is the pivoting of a band LU carried out on dense storage, so the cost
// is the dense one; no band-limited operation count is implemented or claimed,
// and the factors are not kept between solves.

/// Value of the language-object tag field (named by lang_more::lng_tag).
pub(super) const DECOMPOSITION_TAG: f64 = 68.;
/// Private slot of the stored matrix: hidden from fieldnames, disp and dot reads.
pub(super) const DECOMPOSITION_MATRIX: &str = "MatRustDecompositionMatrix";
/// Types of the reference that are recognized here but not implemented.
const DECOMPOSITION_OTHER_TYPES: &[&str] = &[
    "auto",
    "qr",
    "cod",
    "lu",
    "ldl",
    "chol",
    "triangular",
    "permutedtriangular",
    "hessenberg",
    "diagonal",
];
const DECOMPOSITION_INVALID: &str = "decomposition: invalid decomposition object";

/// The implemented types. The solve matches on this, so a new type cannot
/// reach another type's solver unnoticed.
#[derive(Clone, Copy)]
enum DecompositionType {
    Banded,
}
impl DecompositionType {
    fn name(self) -> &'static str {
        match self {
            Self::Banded => "banded",
        }
    }
    /// The type a stored (already lowercase) name stands for.
    fn stored(name: &str) -> Option<Self> {
        (name == "banded").then_some(Self::Banded)
    }
}
struct Decomposition {
    kind: DecompositionType,
    matrix: Matrix,
}

pub(super) fn is_decomposition_array(a: &Array) -> bool {
    let Array::Struct(s) = a else { return false };
    s.len() == 1
        && s.field_index(super::lang_more::TAG)
            .and_then(|f| s.get(f, 0).ok())
            .is_some_and(
                |v| matches!(v.as_ref(), Array::Numeric(m) if m.data() == [DECOMPOSITION_TAG]),
            )
}
pub(super) fn is_decomposition(v: &Value) -> bool {
    matches!(v, Value::Container(a) if is_decomposition_array(a))
}
/// True for the slots of a decomposition object that dot indexing must not read.
pub(super) fn decomposition_private_field(a: &Array, name: &str) -> bool {
    matches!(name, DECOMPOSITION_MATRIX | super::lang_more::TAG) && is_decomposition_array(a)
}

fn decomposition_type(v: &Value) -> Result<DecompositionType> {
    let text = match v {
        Value::Text(s) | Value::QuotedString(s) => s.clone(),
        Value::Container(Array::Character(c)) if c.rows() <= 1 => {
            String::from_utf16_lossy(c.units())
        }
        Value::Container(Array::Str(s)) if s.len() == 1 => s.data()[0]
            .as_deref()
            .map(str::to_owned)
            .ok_or("decomposition: the type must be a character vector or string scalar")?,
        _ => {
            return Err(
                "decomposition: the type must be a character vector or string scalar".into(),
            );
        }
    };
    let lower = text.to_ascii_lowercase();
    if let Some(kind) = DecompositionType::stored(&lower) {
        return Ok(kind);
    }
    Err(if DECOMPOSITION_OTHER_TYPES.contains(&lower.as_str()) {
        format!("decomposition: the '{text}' type is not supported yet; only 'banded' is")
    } else {
        format!("decomposition: unknown type '{text}'; only 'banded' is supported")
    })
}

/// `decomposition(A, 'banded')` for a real double square A.
fn decomposition_new(e: &Engine, args: &[Value]) -> Result<Value> {
    let kind = match args {
        [] => return Err("Not enough input arguments.".into()),
        [_] => {
            return Err(
                "decomposition: automatic type selection is not supported yet; use decomposition(A, 'banded')"
                    .into(),
            );
        }
        [_, kind] => decomposition_type(kind)?,
        _ => return Err("decomposition: options after the type are not supported yet".into()),
    };
    let a = match &args[0] {
        Value::Matrix(m) if !m.is_nd() => m,
        Value::Complex(_) => {
            return Err("decomposition: complex matrices are not supported yet".into());
        }
        Value::Container(Array::Sparse(_)) => {
            return Err("decomposition: sparse matrices are not supported yet".into());
        }
        Value::Container(Array::Typed(_)) => {
            return Err("decomposition: single and integer matrices are not supported yet".into());
        }
        _ => return Err("decomposition: the matrix must be a real double 2-D matrix".into()),
    };
    let n = a.rows();
    if a.cols() != n {
        return Err(format!(
            "decomposition: the '{}' type needs a square matrix, not {n}-by-{}",
            kind.name(),
            a.cols()
        ));
    }
    let chars = |s: &str| -> Result<Arc<Array>> {
        Ok(Arc::new(CharacterRow::from_text(s, &e.cancel)?.into()))
    };
    let number = |m: Matrix| Arc::new(Array::Numeric(m));
    let flag = |b: bool| Arc::new(Array::Logical(LogicalMatrix::scalar(b)));
    let fields = [
        (
            "MatrixSize",
            number(Matrix::from_column_slice(1, 2, &[n as f64, n as f64])?),
        ),
        ("Type", chars(kind.name())?),
        ("CheckCondition", flag(true)),
        ("Datatype", chars("double")?),
        ("IsConjugateTransposed", flag(false)),
        ("IsReal", flag(true)),
        ("IsSparse", flag(false)),
        ("ScaleFactor", number(Matrix::scalar(1.))),
        // Shares the caller's column-major storage: no copy of the matrix.
        (DECOMPOSITION_MATRIX, number(a.clone())),
        (
            super::lang_more::TAG,
            number(Matrix::scalar(DECOMPOSITION_TAG)),
        ),
    ];
    let (names, slots) = fields.into_iter().map(|(n, a)| (n.to_string(), a)).unzip();
    Ok(Value::Container(Array::Struct(StructArray::from_slots(
        1, 1, names, slots, &e.cancel,
    )?)))
}

/// The stored type and matrix, checked again on every use.
fn decomposition_decode(v: &Value) -> Result<Decomposition> {
    let Value::Container(a @ Array::Struct(s)) = v else {
        return Err(DECOMPOSITION_INVALID.into());
    };
    if !is_decomposition_array(a) {
        return Err(DECOMPOSITION_INVALID.into());
    }
    let slot = |name: &str| s.field_index(name).and_then(|f| s.get(f, 0).ok());
    let kind = match slot("Type").map(AsRef::as_ref) {
        Some(Array::Character(c)) => {
            DecompositionType::stored(&String::from_utf16_lossy(c.units()))
        }
        _ => None,
    };
    let matrix = match slot(DECOMPOSITION_MATRIX).map(AsRef::as_ref) {
        Some(Array::Numeric(m)) if !m.is_nd() && m.rows() == m.cols() => Some(m.clone()),
        _ => None,
    };
    match (kind, matrix) {
        (Some(kind), Some(matrix)) => Ok(Decomposition { kind, matrix }),
        _ => Err(DECOMPOSITION_INVALID.into()),
    }
}

/// A binary operator with a decomposition operand. Only `D\B` is defined;
/// every other form is rejected by name.
pub(super) fn decomposition_binary(
    e: &mut Engine,
    op: &Token,
    a: &Value,
    b: &Value,
    out: &mut Execution,
) -> Result<Value> {
    match op {
        Token::Backslash if is_decomposition(a) && !is_decomposition(b) => {
            decomposition_solve(e, a, b, out)
        }
        Token::Slash if is_decomposition(b) && !is_decomposition(a) => {
            Err("decomposition: B/D is not supported yet; only D\\B is".into())
        }
        _ => Err("decomposition: only D\\B is supported for a decomposition object".into()),
    }
}

/// `D\B` by the solver of the stored type.
fn decomposition_solve(e: &mut Engine, d: &Value, b: &Value, out: &mut Execution) -> Result<Value> {
    let d = decomposition_decode(d)?;
    let n = d.matrix.rows();
    let rhs = match b {
        Value::Matrix(m) if !m.is_nd() => m.clone(),
        Value::Logical(m) if !m.is_nd() => m.to_numeric(&e.cancel)?,
        Value::Complex(_) => {
            return Err("decomposition: complex right-hand sides are not supported yet".into());
        }
        _ => {
            return Err(
                "decomposition: the right-hand side must be a real double 2-D matrix".into(),
            );
        }
    };
    // No scalar expansion: B needs one row per row of the stored matrix.
    if rhs.rows() != n {
        return Err(format!(
            "decomposition: size(B, 1) is {} but the stored matrix is {n}-by-{n}",
            rhs.rows()
        ));
    }
    e.linalg2_reserve(&[(n, n), (rhs.rows(), rhs.cols())])?;
    let x = match d.kind {
        DecompositionType::Banded => e.real_divide(true, &d.matrix, &rhs, out)?,
    };
    Ok(Value::Matrix(x))
}

/// `Engine::eval_outputs` branch (src/engine.rs), entry `linear_algebra2` of
/// `family_registry::OUTPUTS_RUN_7`: today's guards and order; `Ok(None)` falls through.
pub fn eval_outputs_branch(
    engine: &mut super::Engine,
    expression: &super::Expr,
    targets: &[Option<String>],
    out: &mut super::Execution,
) -> crate::Result<Option<Vec<super::Value>>> {
    use super::{Expr, linear_algebra2, profiler, string_class};
    let count = targets.len();
    if let Expr::Call(name, args) = expression
        && count > 1
        && linear_algebra2::handles(name)
        && !engine.contains_array(name)
    {
        let values = string_class::arguments(engine, name, args, out)?;
        let outputs = profiler::dispatch(engine, name, |engine| {
            engine.linalg2_call_with_output(name, &values, count, out)
        })?
        .unwrap_or_default();
        engine.charge_function_outputs(&outputs)?;
        engine.check_cancel()?;
        return Ok(Some(outputs));
    }
    Ok(None)
}
