//! Two-dimensional compressed sparse column (CSC) storage.
//!
//! Column pointers and row indices are `usize`; row indices are strictly
//! increasing inside each column and explicit zeros are never stored. Values
//! are `f64` for double sparse arrays and `bool` for logical ones. The storage
//! sits behind an `Arc`: assignment and workspace inspection share it, and
//! shared writes build new storage. Small value-only changes may reuse a
//! uniquely owned allocation without changing the CSC structure.
use crate::{Complex64, ComplexMatrix, LogicalMatrix, Matrix, Result};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Most stored entries in one sparse array.
pub const MAX_NNZ: u64 = 100_000_000;
/// Most column pointers (columns + 1) in one sparse array.
pub const MAX_COLUMN_POINTERS: u64 = 100_000_000;
const CHUNK: usize = 8192;

/// Stored values: doubles, or booleans for logical sparse arrays.
#[derive(Clone, Debug, PartialEq)]
pub enum SparseValues {
    Double(Vec<f64>),
    Logical(Vec<bool>),
}
impl SparseValues {
    fn len(&self) -> usize {
        match self {
            Self::Double(v) => v.len(),
            Self::Logical(v) => v.len(),
        }
    }
    fn get(&self, k: usize) -> f64 {
        match self {
            Self::Double(v) => v[k],
            Self::Logical(v) => f64::from(u8::from(v[k])),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Csc {
    rows: usize,
    cols: usize,
    colptr: Vec<usize>,
    rowidx: Vec<usize>,
    values: SparseValues,
}

/// Immutable shared CSC matrix.
#[derive(Clone, Debug)]
pub struct SparseMatrix {
    data: Arc<Csc>,
}

fn cancelled(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err("Execution cancelled".into())
    } else {
        Ok(())
    }
}

fn complex_scalar_product(
    s: &SparseMatrix,
    f: &ComplexMatrix,
    cancel: &AtomicBool,
) -> Option<Result<ComplexMatrix>> {
    if f.len() != 1 && s.numel() != 1 {
        return None;
    }
    Some((|| {
        cancelled(cancel)?;
        let (m, n) = if s.numel() == 1 {
            (f.rows(), f.cols())
        } else {
            (s.rows(), s.cols())
        };
        let mut out = vec![Complex64::new(0., 0.); ComplexMatrix::checked_len(m, n)?];
        if s.numel() == 1 {
            let scale = s.get(0, 0);
            for (k, (y, &x)) in out.iter_mut().zip(f.data()).enumerate() {
                if k.is_multiple_of(CHUNK) {
                    cancelled(cancel)?;
                }
                *y = x * scale;
            }
        } else {
            for (k, (r, c, x)) in s.entries().enumerate() {
                if k.is_multiple_of(CHUNK) {
                    cancelled(cancel)?;
                }
                out[c * m + r] = f.data()[0] * x;
            }
        }
        ComplexMatrix::from_column_vec(m, n, out, cancel)
    })())
}

/// Checked size rules shared by every producer, applied before allocating.
pub fn check_shape(rows: usize, cols: usize, nnz: u64) -> Result<()> {
    let pointers = (cols as u64)
        .checked_add(1)
        .ok_or("sparse: too many columns")?;
    if pointers > MAX_COLUMN_POINTERS {
        return Err(format!(
            "sparse: {cols} columns exceed the limit of {} columns",
            MAX_COLUMN_POINTERS - 1
        ));
    }
    if nnz > MAX_NNZ {
        return Err(format!(
            "sparse: {nnz} nonzeros exceed the limit of {MAX_NNZ}"
        ));
    }
    if (rows as u64).checked_mul(cols as u64).is_none() || rows > i64::MAX as usize {
        return Err("sparse: dimensions overflow the addressable element count".into());
    }
    Ok(())
}

/// Builder for one column at a time, in column order.
pub struct Builder {
    rows: usize,
    cols: usize,
    logical: bool,
    colptr: Vec<usize>,
    rowidx: Vec<usize>,
    values: Vec<f64>,
}
impl Builder {
    pub fn new(rows: usize, cols: usize, logical: bool, capacity: usize) -> Result<Self> {
        check_shape(rows, cols, capacity as u64)?;
        let mut colptr = Vec::with_capacity(cols + 1);
        colptr.push(0);
        Ok(Self {
            rows,
            cols,
            logical,
            colptr,
            rowidx: Vec::with_capacity(capacity),
            values: Vec::with_capacity(capacity),
        })
    }
    /// Push one entry of the current column; rows must increase. Zeros are dropped.
    pub fn push(&mut self, row: usize, value: f64) -> Result<()> {
        if value != 0. {
            if self.rowidx.len() as u64 >= MAX_NNZ {
                return Err(format!(
                    "sparse: more than {MAX_NNZ} nonzeros are not supported"
                ));
            }
            debug_assert!(row < self.rows);
            self.rowidx.push(row);
            self.values.push(value);
        }
        Ok(())
    }
    pub fn end_column(&mut self) {
        self.colptr.push(self.rowidx.len());
    }
    pub fn finish(mut self) -> SparseMatrix {
        while self.colptr.len() < self.cols + 1 {
            self.colptr.push(self.rowidx.len());
        }
        let values = if self.logical {
            SparseValues::Logical(self.values.iter().map(|&v| v != 0.).collect())
        } else {
            SparseValues::Double(self.values)
        };
        SparseMatrix {
            data: Arc::new(Csc {
                rows: self.rows,
                cols: self.cols,
                colptr: self.colptr,
                rowidx: self.rowidx,
                values,
            }),
        }
    }
}

/// Zero-based row positions for `select` and `delete_rows`. Ranges (`:`,
/// `a:b`, `a:s:b`) stay ranges, so a huge row count costs nothing.
#[derive(Clone, Copy, Debug)]
pub enum Rows<'a> {
    /// Every row of the source.
    All,
    /// `start, start+step, ...`: `len` positions, `step` may be negative or 0.
    Range {
        start: usize,
        step: isize,
        len: usize,
    },
    /// Explicit positions, in output order.
    List(&'a [usize]),
}
impl Rows<'_> {
    fn len(&self, all: usize) -> usize {
        match self {
            Self::All => all,
            Self::Range { len, .. } => *len,
            Self::List(list) => list.len(),
        }
    }
}

/// The distinct rows of a deletion as an ascending range or sorted list.
enum DeletedRows {
    Range {
        start: usize,
        step: usize,
        len: usize,
    },
    List(Vec<usize>),
}
impl DeletedRows {
    fn new(rows: Rows<'_>, all: usize) -> Self {
        match rows {
            Rows::All => Self::Range {
                start: 0,
                step: 1,
                len: all,
            },
            Rows::Range { len: 0, .. } => Self::List(Vec::new()),
            Rows::Range { start, step: 0, .. } => Self::List(vec![start]),
            Rows::Range { start, step, len } if step > 0 => Self::Range {
                start,
                step: step as usize,
                len,
            },
            Rows::Range { start, step, len } => Self::Range {
                start: start - step.unsigned_abs() * (len - 1),
                step: step.unsigned_abs(),
                len,
            },
            Rows::List(list) => {
                let mut rows = list.to_vec();
                rows.sort_unstable();
                rows.dedup();
                Self::List(rows)
            }
        }
    }
    fn count(&self) -> usize {
        match self {
            Self::Range { len, .. } => *len,
            Self::List(rows) => rows.len(),
        }
    }
    fn contains(&self, r: usize) -> bool {
        match self {
            Self::Range { start, step, len } => {
                r >= *start && (r - start).is_multiple_of(*step) && (r - start) / step < *len
            }
            Self::List(rows) => rows.binary_search(&r).is_ok(),
        }
    }
    /// Deleted rows below `r`.
    fn below(&self, r: usize) -> usize {
        match self {
            Self::Range { start, step, len } => {
                if r <= *start {
                    0
                } else {
                    (r - start).div_ceil(*step).min(*len)
                }
            }
            Self::List(rows) => rows.partition_point(|&x| x < r),
        }
    }
}

impl SparseMatrix {
    /// All-zero sparse array.
    pub fn zeros(rows: usize, cols: usize, logical: bool) -> Result<Self> {
        Ok(Builder::new(rows, cols, logical, 0)?.finish())
    }
    /// Validated construction from raw CSC parts (MAT files).
    pub fn from_parts(
        rows: usize,
        cols: usize,
        colptr: Vec<usize>,
        rowidx: Vec<usize>,
        values: SparseValues,
    ) -> Result<Self> {
        check_shape(rows, cols, rowidx.len() as u64)?;
        if colptr.len() != cols + 1
            || colptr[0] != 0
            || colptr[cols] != rowidx.len()
            || values.len() != rowidx.len()
        {
            return Err("sparse: column pointers do not match the stored entries".into());
        }
        for c in 0..cols {
            let (a, b) = (colptr[c], colptr[c + 1]);
            if a > b || b > rowidx.len() {
                return Err("sparse: column pointers must not decrease".into());
            }
            for k in a..b {
                if rowidx[k] >= rows || (k > a && rowidx[k] <= rowidx[k - 1]) {
                    return Err("sparse: row indices must increase within each column".into());
                }
            }
        }
        let mut s = Self {
            data: Arc::new(Csc {
                rows,
                cols,
                colptr,
                rowidx,
                values,
            }),
        };
        if (0..s.nnz()).any(|k| s.value(k) == 0.) {
            // Drop explicit zeros so the storage invariant holds.
            s = s.map(|v| v, s.is_logical());
        }
        Ok(s)
    }
    pub fn from_dense(m: &Matrix, cancel: &AtomicBool) -> Result<Self> {
        Self::from_column_major(m.rows(), m.cols(), false, cancel, |i| m.data()[i])
    }
    pub fn from_logical(m: &LogicalMatrix, cancel: &AtomicBool) -> Result<Self> {
        Self::from_column_major(m.rows(), m.cols(), true, cancel, |i| f64::from(m.data()[i]))
    }
    fn from_column_major(
        rows: usize,
        cols: usize,
        logical: bool,
        cancel: &AtomicBool,
        at: impl Fn(usize) -> f64,
    ) -> Result<Self> {
        let len = rows * cols;
        let mut count = 0u64;
        for first in (0..len).step_by(CHUNK) {
            cancelled(cancel)?;
            count += (first..(first + CHUNK).min(len))
                .filter(|&i| at(i) != 0.)
                .count() as u64;
        }
        let mut b = Builder::new(rows, cols, logical, count as usize)?;
        for c in 0..cols {
            if c % 64 == 0 {
                cancelled(cancel)?;
            }
            for r in 0..rows {
                b.push(r, at(c * rows + r))?;
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// `speye(m,n)`.
    pub fn identity(rows: usize, cols: usize) -> Result<Self> {
        let n = rows.min(cols);
        let mut b = Builder::new(rows, cols, false, n)?;
        for c in 0..cols {
            if c < n {
                b.push(c, 1.)?;
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// Triplets in input order: duplicates are summed in that order (logical: OR)
    /// and sums of zero are not stored.
    pub fn from_triplets(
        rows: usize,
        cols: usize,
        entries: &[(usize, usize, f64)],
        logical: bool,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        check_shape(rows, cols, entries.len() as u64)?;
        let mut order: Vec<u32> = Vec::new();
        let mut order64: Vec<usize> = Vec::new();
        let small = entries.len() <= u32::MAX as usize;
        if small {
            order = (0..entries.len() as u32).collect();
            order.sort_by_key(|&k| (entries[k as usize].1, entries[k as usize].0));
        } else {
            order64 = (0..entries.len()).collect();
            order64.sort_by_key(|&k| (entries[k].1, entries[k].0));
        }
        let at = |i: usize| {
            if small { order[i] as usize } else { order64[i] }
        };
        cancelled(cancel)?;
        let mut b = Builder::new(rows, cols, logical, entries.len())?;
        let mut i = 0;
        let mut column = 0;
        while i < entries.len() {
            if i % CHUNK == 0 {
                cancelled(cancel)?;
            }
            let (r, c, _) = entries[at(i)];
            while column < c {
                b.end_column();
                column += 1;
            }
            let mut sum = 0.;
            let mut any = false;
            while i < entries.len() && entries[at(i)].0 == r && entries[at(i)].1 == c {
                let v = entries[at(i)].2;
                if logical {
                    any |= v != 0.;
                } else {
                    sum += v;
                }
                i += 1;
            }
            b.push(
                r,
                if logical {
                    f64::from(u8::from(any))
                } else {
                    sum
                },
            )?;
        }
        while column < cols {
            b.end_column();
            column += 1;
        }
        Ok(b.finish())
    }

    pub fn rows(&self) -> usize {
        self.data.rows
    }
    pub fn cols(&self) -> usize {
        self.data.cols
    }
    pub fn nnz(&self) -> usize {
        self.data.rowidx.len()
    }
    /// Element count as u64: a sparse array may hold more elements than memory.
    pub fn numel(&self) -> u64 {
        self.rows() as u64 * self.cols() as u64
    }
    pub fn is_logical(&self) -> bool {
        matches!(self.data.values, SparseValues::Logical(_))
    }
    pub fn is_empty(&self) -> bool {
        self.rows() == 0 || self.cols() == 0
    }
    pub fn colptr(&self) -> &[usize] {
        &self.data.colptr
    }
    pub fn rowidx(&self) -> &[usize] {
        &self.data.rowidx
    }
    pub fn values(&self) -> &SparseValues {
        &self.data.values
    }
    pub fn value(&self, k: usize) -> f64 {
        self.data.values.get(k)
    }
    /// Stored range of column `c`.
    pub fn column(&self, c: usize) -> std::ops::Range<usize> {
        self.data.colptr[c]..self.data.colptr[c + 1]
    }
    pub fn same_storage(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }
    /// MatRust's byte count: 16 per double entry (value + row index) or 9 per
    /// logical entry, plus 8 per column pointer.
    pub fn bytes(&self) -> usize {
        let per = if self.is_logical() { 9 } else { 16 };
        per * self.nnz() + 8 * (self.cols() + 1)
    }
    pub fn get(&self, r: usize, c: usize) -> f64 {
        let range = self.column(c);
        match self.data.rowidx[range.clone()].binary_search(&r) {
            Ok(k) => self.value(range.start + k),
            Err(_) => 0.,
        }
    }
    /// Every stored entry `(row, col, value)` in column order.
    pub fn entries(&self) -> impl Iterator<Item = (usize, usize, f64)> + '_ {
        (0..self.cols()).flat_map(move |c| {
            self.column(c)
                .map(move |k| (self.data.rowidx[k], c, self.value(k)))
        })
    }
    /// Dense column-major values; the caller has bounded `numel`.
    pub fn dense_values(&self, cancel: &AtomicBool) -> Result<Vec<f64>> {
        let len = Matrix::checked_len(self.rows(), self.cols())?;
        let mut data = vec![0.; len];
        for c in 0..self.cols() {
            if c % 256 == 0 {
                cancelled(cancel)?;
            }
            for k in self.column(c) {
                data[c * self.rows() + self.data.rowidx[k]] = self.value(k);
            }
        }
        Ok(data)
    }
    pub fn to_dense(&self, cancel: &AtomicBool) -> Result<Matrix> {
        Matrix::from_column_vec(self.rows(), self.cols(), self.dense_values(cancel)?)
    }
    pub fn to_dense_logical(&self, cancel: &AtomicBool) -> Result<LogicalMatrix> {
        let len = Matrix::checked_len(self.rows(), self.cols())?;
        let mut data = vec![0u8; len];
        for c in 0..self.cols() {
            if c % 256 == 0 {
                cancelled(cancel)?;
            }
            for k in self.column(c) {
                let v = self.value(k);
                if v.is_nan() {
                    return Err(NAN_TO_LOGICAL.into());
                }
                data[c * self.rows() + self.data.rowidx[k]] = 1;
            }
        }
        LogicalMatrix::from_column_vec(self.rows(), self.cols(), data, cancel)
    }
    /// Apply `f` to every stored value (f(0) is taken as 0); results equal to 0 are dropped.
    pub fn map(&self, f: impl Fn(f64) -> f64, logical: bool) -> Self {
        let mut colptr = Vec::with_capacity(self.cols() + 1);
        colptr.push(0);
        let mut rowidx = Vec::with_capacity(self.nnz());
        let mut values = Vec::with_capacity(self.nnz());
        for c in 0..self.cols() {
            for k in self.column(c) {
                let v = f(self.value(k));
                if v != 0. {
                    rowidx.push(self.data.rowidx[k]);
                    values.push(v);
                }
            }
            colptr.push(rowidx.len());
        }
        let values = if logical {
            SparseValues::Logical(values.iter().map(|&v| v != 0.).collect())
        } else {
            SparseValues::Double(values)
        };
        Self {
            data: Arc::new(Csc {
                rows: self.rows(),
                cols: self.cols(),
                colptr,
                rowidx,
                values,
            }),
        }
    }
    /// Same pattern and values as double.
    pub fn to_double(&self) -> Self {
        if self.is_logical() {
            self.map(|v| v, false)
        } else {
            self.clone()
        }
    }
    /// Logical conversion; NaN fails like the dense conversion.
    pub fn to_logical(&self) -> Result<Self> {
        if self.is_logical() {
            return Ok(self.clone());
        }
        if (0..self.nnz()).any(|k| self.value(k).is_nan()) {
            return Err(NAN_TO_LOGICAL.into());
        }
        Ok(self.map(|v| f64::from(u8::from(v != 0.)), true))
    }
    /// `S.'`. The result's column pointers (one per source row) are bounded
    /// before anything is allocated.
    pub fn transpose(&self) -> Result<Self> {
        let (m, n) = (self.rows(), self.cols());
        check_shape(n, m, self.nnz() as u64)?;
        let mut counts = vec![0usize; m + 1];
        for &r in self.rowidx() {
            counts[r + 1] += 1;
        }
        for r in 0..m {
            counts[r + 1] += counts[r];
        }
        let colptr = counts.clone();
        let mut next = counts;
        let mut rowidx = vec![0; self.nnz()];
        let mut values = vec![0.; self.nnz()];
        for c in 0..n {
            for k in self.column(c) {
                let r = self.data.rowidx[k];
                let p = next[r];
                next[r] += 1;
                rowidx[p] = c;
                values[p] = self.value(k);
            }
        }
        let values = if self.is_logical() {
            SparseValues::Logical(values.iter().map(|&v| v != 0.).collect())
        } else {
            SparseValues::Double(values)
        };
        Ok(Self {
            data: Arc::new(Csc {
                rows: n,
                cols: m,
                colptr,
                rowidx,
                values,
            }),
        })
    }
    /// Column-major reshape; the storage order is kept.
    pub fn reshape(&self, rows: usize, cols: usize) -> Result<Self> {
        if rows as u64 * cols as u64 != self.numel() {
            return Err("reshape: the number of elements must not change".into());
        }
        let mut b = Builder::new(rows, cols, self.is_logical(), self.nnz())?;
        let mut column = 0;
        for (r, c, v) in self.entries() {
            let linear = c as u64 * self.rows() as u64 + r as u64;
            let (nr, nc) = (
                (linear % rows as u64) as usize,
                (linear / rows as u64) as usize,
            );
            while column < nc {
                b.end_column();
                column += 1;
            }
            b.push(nr, v)?;
        }
        Ok(b.finish())
    }
    /// S + sign*T for equal shapes.
    pub fn add(&self, other: &Self, sign: f64) -> Result<Self> {
        if (self.rows(), self.cols()) != (other.rows(), other.cols()) {
            return Err("Matrix dimensions must agree".into());
        }
        let mut b = Builder::new(
            self.rows(),
            self.cols(),
            false,
            (self.nnz() + other.nnz()).min(MAX_NNZ as usize),
        )?;
        for c in 0..self.cols() {
            let (mut i, ie) = (self.column(c).start, self.column(c).end);
            let (mut j, je) = (other.column(c).start, other.column(c).end);
            while i < ie || j < je {
                let ri = if i < ie { self.rowidx()[i] } else { usize::MAX };
                let rj = if j < je {
                    other.rowidx()[j]
                } else {
                    usize::MAX
                };
                if ri < rj {
                    b.push(ri, self.value(i))?;
                    i += 1;
                } else if rj < ri {
                    b.push(rj, sign * other.value(j))?;
                    j += 1;
                } else {
                    b.push(ri, self.value(i) + sign * other.value(j))?;
                    i += 1;
                    j += 1;
                }
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// Elementwise product with another sparse array of the same shape.
    pub fn times_sparse(&self, other: &Self) -> Result<Self> {
        if (self.rows(), self.cols()) != (other.rows(), other.cols()) {
            return Err("Matrix dimensions must agree".into());
        }
        let mut b = Builder::new(self.rows(), self.cols(), false, self.nnz().min(other.nnz()))?;
        for c in 0..self.cols() {
            let (mut i, ie) = (self.column(c).start, self.column(c).end);
            let (mut j, je) = (other.column(c).start, other.column(c).end);
            while i < ie && j < je {
                let (ri, rj) = (self.rowidx()[i], other.rowidx()[j]);
                if ri < rj {
                    i += 1;
                } else if rj < ri {
                    j += 1;
                } else {
                    b.push(ri, self.value(i) * other.value(j))?;
                    i += 1;
                    j += 1;
                }
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// Elementwise product with a full array of the same shape. A non-finite
    /// full value at a structural zero gives NaN (IEEE 0*Inf), as in Octave.
    pub fn times_dense(&self, f: &Matrix, cancel: &AtomicBool) -> Result<Self> {
        if (self.rows(), self.cols()) != (f.rows(), f.cols()) {
            return Err("Matrix dimensions must agree".into());
        }
        let m = self.rows();
        let mut b = Builder::new(m, self.cols(), false, self.nnz())?;
        for c in 0..self.cols() {
            if c % 64 == 0 {
                cancelled(cancel)?;
            }
            let column = &f.data()[c * m..(c + 1) * m];
            let mut k = self.column(c).start;
            let end = self.column(c).end;
            for (r, &x) in column.iter().enumerate() {
                if k < end && self.rowidx()[k] == r {
                    b.push(r, self.value(k) * x)?;
                    k += 1;
                } else if !x.is_finite() {
                    b.push(r, f64::NAN)?;
                }
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// Sparse matrix product (column-by-column accumulation).
    pub fn matmul(&self, other: &Self, cancel: &AtomicBool) -> Result<Self> {
        self.matmul_with_budget(other, None, cancel)
    }
    /// Sparse matrix product with an optional workspace memory budget in bytes.
    pub fn matmul_with_budget(
        &self,
        other: &Self,
        budget_bytes: Option<usize>,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        if self.cols() != other.rows() {
            return Err("Inner matrix dimensions must agree".into());
        }
        cancelled(cancel)?;
        let m = self.rows();
        let colptr_bytes = other
            .cols()
            .saturating_add(1)
            .saturating_mul(std::mem::size_of::<usize>());
        if self.nnz() == 0 || other.nnz() == 0 {
            if let Some(limit) = budget_bytes
                && colptr_bytes > limit
            {
                return Err(format!(
                    "Statement exceeds the {} MiB memory limit",
                    limit / (1024 * 1024)
                ));
            }
            let mut b = Builder::new(m, other.cols(), false, 0)?;
            for j in 0..other.cols() {
                if j.is_multiple_of(CHUNK) {
                    cancelled(cancel)?;
                }
                b.end_column();
            }
            return Ok(b.finish());
        }
        let mut total_flops = 0u64;
        let mut max_col_flops = 0u64;
        for j in 0..other.cols() {
            if j.is_multiple_of(CHUNK) {
                cancelled(cancel)?;
            }
            let mut col_flops = 0u64;
            for kb in other.column(j) {
                let k = other.rowidx()[kb];
                col_flops = col_flops.saturating_add(self.column(k).len() as u64);
                if col_flops > MAX_NNZ {
                    return Err(format!(
                        "mtimes: sparse product needs more than {MAX_NNZ} intermediate entries"
                    ));
                }
            }
            total_flops = total_flops.saturating_add(col_flops);
            max_col_flops = max_col_flops.max(col_flops);
        }
        let mut use_dense =
            total_flops > 0 && m as u64 <= MAX_NNZ && m as u64 <= total_flops.saturating_mul(4);
        if let Some(limit) = budget_bytes {
            // values, marker and the touched-row list, one slot each per row of A.
            let dense_bytes =
                m.saturating_mul(std::mem::size_of::<f64>() + 2 * std::mem::size_of::<usize>());
            let sorted_bytes =
                (max_col_flops as usize).saturating_mul(std::mem::size_of::<(usize, f64)>());
            // A dense workspace over the budget falls back to the sorted accumulator.
            if use_dense && colptr_bytes.saturating_add(dense_bytes) > limit {
                use_dense = false;
            }
            let workspace_bytes = if total_flops == 0 {
                0
            } else if use_dense {
                dense_bytes
            } else {
                sorted_bytes
            };
            if colptr_bytes.saturating_add(workspace_bytes) > limit {
                return Err(format!(
                    "Statement exceeds the {} MiB memory limit",
                    limit / (1024 * 1024)
                ));
            }
        }
        if total_flops == 0 {
            let mut b = Builder::new(m, other.cols(), false, 0)?;
            for j in 0..other.cols() {
                if j.is_multiple_of(CHUNK) {
                    cancelled(cancel)?;
                }
                b.end_column();
            }
            return Ok(b.finish());
        }
        if use_dense {
            sparse_matmul_accumulate(self, other, cancel)
        } else {
            sparse_matmul_sorted(self, other, cancel, max_col_flops as usize)
        }
    }
    // Original stable-sort algorithm, retained only for bitwise regression tests.
    #[cfg(test)]
    fn matmul_sort_reference(&self, other: &Self, cancel: &AtomicBool) -> Result<Self> {
        if self.cols() != other.rows() {
            return Err("Inner matrix dimensions must agree".into());
        }
        let m = self.rows();
        let mut b = Builder::new(m, other.cols(), false, 0)?;
        let mut pairs: Vec<(usize, f64)> = Vec::new();
        for j in 0..other.cols() {
            cancelled(cancel)?;
            pairs.clear();
            for kb in other.column(j) {
                let (k, x) = (other.rowidx()[kb], other.value(kb));
                for ka in self.column(k) {
                    pairs.push((self.rowidx()[ka], self.value(ka) * x));
                    if pairs.len() as u64 > MAX_NNZ {
                        return Err(format!(
                            "mtimes: sparse product needs more than {MAX_NNZ} intermediate entries"
                        ));
                    }
                }
            }
            pairs.sort_by_key(|p| p.0);
            let mut i = 0;
            while i < pairs.len() {
                let r = pairs[i].0;
                let mut sum = 0.;
                while i < pairs.len() && pairs[i].0 == r {
                    sum += pairs[i].1;
                    i += 1;
                }
                b.push(r, sum)?;
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// S*F with a full F: full result. Structural zeros do not take part.
    pub fn matmul_dense(&self, f: &Matrix, cancel: &AtomicBool) -> Result<Matrix> {
        if self.cols() != f.rows() {
            return Err("Inner matrix dimensions must agree".into());
        }
        let (m, n, p) = (self.rows(), self.cols(), f.cols());
        let mut out = vec![0.; Matrix::checked_len(m, p)?];
        let colptr = self.colptr();
        let rowidx = self.rowidx();
        let fdata = f.data();
        match self.values() {
            SparseValues::Double(vals) => {
                for j in 0..p {
                    cancelled(cancel)?;
                    let y = &mut out[j * m..(j + 1) * m];
                    let fcol = &fdata[j * n..(j + 1) * n];
                    for (&x, w) in fcol.iter().zip(colptr.windows(2)) {
                        let range = w[0]..w[1];
                        for (&r, &a) in rowidx[range.clone()].iter().zip(&vals[range]) {
                            y[r] += a * x;
                        }
                    }
                }
            }
            SparseValues::Logical(vals) => {
                for j in 0..p {
                    cancelled(cancel)?;
                    let y = &mut out[j * m..(j + 1) * m];
                    let fcol = &fdata[j * n..(j + 1) * n];
                    for (&x, w) in fcol.iter().zip(colptr.windows(2)) {
                        let range = w[0]..w[1];
                        for (&r, &b) in rowidx[range.clone()].iter().zip(&vals[range]) {
                            y[r] += f64::from(u8::from(b)) * x;
                        }
                    }
                }
            }
        }
        Matrix::from_column_vec(m, p, out)
    }
    /// F*S with a full F: full result.
    pub fn dense_matmul(f: &Matrix, s: &Self, cancel: &AtomicBool) -> Result<Matrix> {
        if f.cols() != s.rows() {
            return Err("Inner matrix dimensions must agree".into());
        }
        let (m, n) = (f.rows(), s.cols());
        let mut out = vec![0.; Matrix::checked_len(m, n)?];
        let colptr = s.colptr();
        let rowidx = s.rowidx();
        let fdata = f.data();
        match s.values() {
            SparseValues::Double(vals) => {
                for j in 0..n {
                    cancelled(cancel)?;
                    let y = &mut out[j * m..(j + 1) * m];
                    let range = colptr[j]..colptr[j + 1];
                    for (&k, &x) in rowidx[range.clone()].iter().zip(&vals[range]) {
                        let column = &fdata[k * m..(k + 1) * m];
                        for (yi, &a) in y.iter_mut().zip(column) {
                            *yi += a * x;
                        }
                    }
                }
            }
            SparseValues::Logical(vals) => {
                for j in 0..n {
                    cancelled(cancel)?;
                    let y = &mut out[j * m..(j + 1) * m];
                    let range = colptr[j]..colptr[j + 1];
                    for (&k, &b) in rowidx[range.clone()].iter().zip(&vals[range]) {
                        let x = f64::from(u8::from(b));
                        let column = &fdata[k * m..(k + 1) * m];
                        for (yi, &a) in y.iter_mut().zip(column) {
                            *yi += a * x;
                        }
                    }
                }
            }
        }
        Matrix::from_column_vec(m, n, out)
    }
    /// Real CSC times complex full storage. Only stored entries participate;
    /// the sparse operand is never expanded, including for vector products.
    pub fn matmul_complex(&self, f: &ComplexMatrix, cancel: &AtomicBool) -> Result<ComplexMatrix> {
        if let Some(result) = complex_scalar_product(self, f, cancel) {
            return result;
        }
        if self.cols() != f.rows() {
            return Err("Inner matrix dimensions must agree".into());
        }
        cancelled(cancel)?;
        let (m, n, p) = (self.rows(), self.cols(), f.cols());
        let mut out = vec![Complex64::new(0., 0.); ComplexMatrix::checked_len(m, p)?];
        let colptr = self.colptr();
        let rowidx = self.rowidx();
        let fdata = f.data();
        match self.values() {
            SparseValues::Double(vals) => {
                for j in 0..p {
                    let y = &mut out[j * m..(j + 1) * m];
                    let fcol = &fdata[j * n..(j + 1) * n];
                    for (c, (&x, w)) in fcol.iter().zip(colptr.windows(2)).enumerate() {
                        if c.is_multiple_of(256) {
                            cancelled(cancel)?;
                        }
                        let (start, end) = (w[0], w[1]);
                        for (offset, (&r, &a)) in
                            rowidx[start..end].iter().zip(&vals[start..end]).enumerate()
                        {
                            if (start + offset).is_multiple_of(CHUNK) {
                                cancelled(cancel)?;
                            }
                            y[r] += x * a;
                        }
                    }
                }
            }
            SparseValues::Logical(vals) => {
                for j in 0..p {
                    let y = &mut out[j * m..(j + 1) * m];
                    let fcol = &fdata[j * n..(j + 1) * n];
                    for (c, (&x, w)) in fcol.iter().zip(colptr.windows(2)).enumerate() {
                        if c.is_multiple_of(256) {
                            cancelled(cancel)?;
                        }
                        let (start, end) = (w[0], w[1]);
                        for (offset, (&r, &b)) in
                            rowidx[start..end].iter().zip(&vals[start..end]).enumerate()
                        {
                            if (start + offset).is_multiple_of(CHUNK) {
                                cancelled(cancel)?;
                            }
                            y[r] += x * f64::from(u8::from(b));
                        }
                    }
                }
            }
        }
        ComplexMatrix::from_column_vec(m, p, out, cancel)
    }
    /// Complex full storage times real CSC, with dense complex output.
    pub fn complex_matmul(
        f: &ComplexMatrix,
        s: &Self,
        cancel: &AtomicBool,
    ) -> Result<ComplexMatrix> {
        if let Some(result) = complex_scalar_product(s, f, cancel) {
            return result;
        }
        if f.cols() != s.rows() {
            return Err("Inner matrix dimensions must agree".into());
        }
        cancelled(cancel)?;
        let (m, n) = (f.rows(), s.cols());
        let mut out = vec![Complex64::new(0., 0.); ComplexMatrix::checked_len(m, n)?];
        let colptr = s.colptr();
        let rowidx = s.rowidx();
        let fdata = f.data();
        match s.values() {
            SparseValues::Double(vals) => {
                for j in 0..n {
                    cancelled(cancel)?;
                    let y = &mut out[j * m..(j + 1) * m];
                    let range = colptr[j]..colptr[j + 1];
                    for (&c, &x) in rowidx[range.clone()].iter().zip(&vals[range]) {
                        for (r, (yi, &a)) in
                            y.iter_mut().zip(&fdata[c * m..(c + 1) * m]).enumerate()
                        {
                            if r.is_multiple_of(CHUNK) {
                                cancelled(cancel)?;
                            }
                            *yi += a * x;
                        }
                    }
                }
            }
            SparseValues::Logical(vals) => {
                for j in 0..n {
                    cancelled(cancel)?;
                    let y = &mut out[j * m..(j + 1) * m];
                    let range = colptr[j]..colptr[j + 1];
                    for (&c, &b) in rowidx[range.clone()].iter().zip(&vals[range]) {
                        let x = f64::from(u8::from(b));
                        for (r, (yi, &a)) in
                            y.iter_mut().zip(&fdata[c * m..(c + 1) * m]).enumerate()
                        {
                            if r.is_multiple_of(CHUNK) {
                                cancelled(cancel)?;
                            }
                            *yi += a * x;
                        }
                    }
                }
            }
        }
        ComplexMatrix::from_column_vec(m, n, out, cancel)
    }
    /// Logical AND with another array value given by `at(r,c)`; `pattern`
    /// limits the candidates to this array's stored entries.
    pub fn and_with(&self, at: impl Fn(usize, usize) -> f64) -> Result<Self> {
        let mut b = Builder::new(self.rows(), self.cols(), true, self.nnz())?;
        for c in 0..self.cols() {
            for k in self.column(c) {
                let r = self.rowidx()[k];
                let (x, y) = (self.value(k), at(r, c));
                if x.is_nan() || y.is_nan() {
                    return Err(NAN_TO_LOGICAL.into());
                }
                b.push(r, f64::from(u8::from(y != 0.)))?;
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// Rows/columns selection: `rows` in output order, `cols` zero-based.
    /// Work is O(stored entries of the selected columns + columns); a row range
    /// never becomes a per-row list.
    pub fn select(&self, rows: Rows<'_>, cols: &[usize], cancel: &AtomicBool) -> Result<Self> {
        let out_rows = rows.len(self.rows());
        // Source row -> output rows for an explicit list, sorted by source row.
        let mut map: Vec<(usize, usize)> = Vec::new();
        if let Rows::List(list) = rows {
            map = list.iter().enumerate().map(|(o, &r)| (r, o)).collect();
            map.sort_unstable();
        }
        let mut b = Builder::new(out_rows, cols.len(), self.is_logical(), 0)?;
        let mut pending: Vec<(usize, f64)> = Vec::new();
        for (j, &c) in cols.iter().enumerate() {
            if j % 64 == 0 {
                cancelled(cancel)?;
            }
            if let Rows::All = rows {
                for k in self.column(c) {
                    b.push(self.rowidx()[k], self.value(k))?;
                }
                b.end_column();
                continue;
            }
            pending.clear();
            for k in self.column(c) {
                let (r, v) = (self.rowidx()[k], self.value(k));
                match rows {
                    Rows::All => unreachable!("handled above"),
                    Rows::Range {
                        start,
                        step: 0,
                        len,
                    } => {
                        if r == start {
                            pending.extend((0..len).map(|o| (o, v)));
                        }
                    }
                    Rows::Range { start, step, len } => {
                        let offset = r as i128 - start as i128;
                        let step = step as i128;
                        if offset % step == 0 && (0..len as i128).contains(&(offset / step)) {
                            pending.push(((offset / step) as usize, v));
                        }
                    }
                    Rows::List(_) => {
                        let first = map.partition_point(|p| p.0 < r);
                        for &(_, o) in map[first..].iter().take_while(|p| p.0 == r) {
                            pending.push((o, v));
                        }
                    }
                }
            }
            pending.sort_unstable_by_key(|p| p.0);
            for &(o, v) in &pending {
                b.push(o, v)?;
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// Values at zero-based linear indices, laid out column-major in an
    /// `out_rows x out_cols` result.
    pub fn select_linear(
        &self,
        indices: impl Iterator<Item = u64>,
        out_rows: usize,
        out_cols: usize,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        let mut b = Builder::new(out_rows, out_cols, self.is_logical(), 0)?;
        let m = self.rows().max(1) as u64;
        let mut column = 0;
        for (p, linear) in indices.enumerate() {
            if p % CHUNK == 0 {
                cancelled(cancel)?;
            }
            let (oc, or) = (p / out_rows.max(1), p % out_rows.max(1));
            while column < oc {
                b.end_column();
                column += 1;
            }
            let v = self.get((linear % m) as usize, (linear / m) as usize);
            b.push(or, v)?;
        }
        Ok(b.finish())
    }
    /// Try a bounded, value-only commit. On false, the caller must use the
    /// usual merge for aliases, structural changes or larger batches.
    pub fn write_unique_nonzeros(
        &mut self,
        writes: &[(usize, usize, f64)],
        cancel: &AtomicBool,
    ) -> Result<bool> {
        if writes.is_empty() || writes.len() > CHUNK {
            return Ok(false);
        }
        let Some(data) = Arc::get_mut(&mut self.data) else {
            return Ok(false);
        };
        cancelled(cancel)?;
        let position = |r: usize, c: usize| {
            if c >= data.cols {
                return None;
            }
            let start = data.colptr[c];
            data.rowidx[start..data.colptr[c + 1]]
                .binary_search(&r)
                .ok()
                .map(|k| start + k)
        };
        // Validate the entire batch first. Searching again in the bounded
        // commit keeps scratch space constant and preserves last-write order.
        let logical = matches!(data.values, SparseValues::Logical(_));
        for &(r, c, v) in writes {
            if v == 0. || (logical && v.is_nan()) || position(r, c).is_none() {
                return Ok(false);
            }
        }
        cancelled(cancel)?;
        if let SparseValues::Double(values) = &mut data.values {
            for &(r, c, v) in writes {
                values[position(r, c).expect("validated CSC entry")] = v;
            }
        }
        // Stored logical entries are already true.
        Ok(true)
    }

    /// Apply writes `(row, col, value)` (last wins; zero deletes) to a matrix
    /// of the (possibly grown) shape `rows x cols`.
    pub fn with_writes(
        &self,
        rows: usize,
        cols: usize,
        writes: &mut [(usize, usize, f64)],
        cancel: &AtomicBool,
    ) -> Result<Self> {
        self.with_filtered_writes(rows, cols, writes, |_, _| true, cancel)
    }
    /// Merge writes while retaining only selected old entries. This lets a
    /// block assignment erase implicit RHS zeros without enumerating the block.
    pub fn with_filtered_writes(
        &self,
        rows: usize,
        cols: usize,
        writes: &mut [(usize, usize, f64)],
        keep: impl Fn(usize, usize) -> bool,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        check_shape(rows, cols, 0)?;
        cancelled(cancel)?;
        // Stable sort: equal positions keep their order, the last one wins.
        writes.sort_by_key(|w| (w.1, w.0));
        cancelled(cancel)?;
        let mut b = Builder::new(rows, cols, self.is_logical(), 0)?;
        let mut w = 0;
        let mut visited = 0usize;
        for c in 0..cols {
            if c % 256 == 0 {
                cancelled(cancel)?;
            }
            let range = if c < self.cols() {
                self.column(c)
            } else {
                0..0
            };
            let mut k = range.start;
            loop {
                if visited.is_multiple_of(CHUNK) {
                    cancelled(cancel)?;
                }
                visited += 1;
                let rk = if k < range.end {
                    self.rowidx()[k]
                } else {
                    usize::MAX
                };
                let rw = if w < writes.len() && writes[w].1 == c {
                    writes[w].0
                } else {
                    usize::MAX
                };
                if rk == usize::MAX && rw == usize::MAX {
                    break;
                }
                if rk < rw {
                    if keep(rk, c) {
                        b.push(rk, self.value(k))?;
                    }
                    k += 1;
                } else {
                    let mut v = writes[w].2;
                    while w + 1 < writes.len() && writes[w + 1].1 == c && writes[w + 1].0 == rw {
                        w += 1;
                        v = writes[w].2;
                    }
                    w += 1;
                    if rk == rw {
                        k += 1;
                    }
                    b.push(
                        rw,
                        if self.is_logical() {
                            f64::from(u8::from(v != 0.))
                        } else {
                            v
                        },
                    )?;
                }
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// Delete a set of rows (positions may repeat). Work is O(stored entries
    /// x log(deleted rows)): rows are renumbered by counting the deleted rows
    /// below them, never through a per-row table.
    pub fn delete_rows(&self, rows: Rows<'_>, cancel: &AtomicBool) -> Result<Self> {
        let set = DeletedRows::new(rows, self.rows());
        let mut b = Builder::new(
            self.rows() - set.count(),
            self.cols(),
            self.is_logical(),
            self.nnz(),
        )?;
        for c in 0..self.cols() {
            if c % 256 == 0 {
                cancelled(cancel)?;
            }
            for k in self.column(c) {
                let r = self.rowidx()[k];
                if !set.contains(r) {
                    b.push(r - set.below(r), self.value(k))?;
                }
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// Delete a set of zero-based columns (positions may repeat).
    pub fn delete_columns(&self, cols: &[usize], cancel: &AtomicBool) -> Result<Self> {
        let mut deleted = cols.to_vec();
        deleted.sort_unstable();
        deleted.dedup();
        let mut b = Builder::new(
            self.rows(),
            self.cols() - deleted.len(),
            self.is_logical(),
            self.nnz(),
        )?;
        let mut next = 0;
        for c in 0..self.cols() {
            if c % 256 == 0 {
                cancelled(cancel)?;
            }
            if deleted.get(next) == Some(&c) {
                next += 1;
                continue;
            }
            for k in self.column(c) {
                b.push(self.rowidx()[k], self.value(k))?;
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// Horizontal concatenation of blocks with equal row counts.
    pub fn hcat(blocks: &[Self]) -> Result<Self> {
        let rows = blocks.first().map_or(0, Self::rows);
        if blocks.iter().any(|b| b.rows() != rows) {
            return Err("Horizontal concatenation requires matching row counts".into());
        }
        let cols = blocks
            .iter()
            .try_fold(0usize, |n, b| n.checked_add(b.cols()));
        let nnz = blocks.iter().map(|b| b.nnz() as u64).sum::<u64>();
        let logical = !blocks.is_empty() && blocks.iter().all(Self::is_logical);
        let mut out = Builder::new(rows, cols.ok_or("sparse: too many columns")?, logical, 0)?;
        check_shape(rows, out.cols, nnz)?;
        for block in blocks {
            for c in 0..block.cols() {
                for k in block.column(c) {
                    out.push(block.rowidx()[k], block.value(k))?;
                }
                out.end_column();
            }
        }
        Ok(out.finish())
    }
    /// Vertical concatenation of blocks with equal column counts.
    pub fn vcat(blocks: &[Self]) -> Result<Self> {
        let cols = blocks.first().map_or(0, Self::cols);
        if blocks.iter().any(|b| b.cols() != cols) {
            return Err("Vertical concatenation requires matching column counts".into());
        }
        let rows = blocks
            .iter()
            .try_fold(0usize, |n, b| n.checked_add(b.rows()))
            .ok_or("sparse: too many rows")?;
        let nnz = blocks.iter().map(|b| b.nnz() as u64).sum::<u64>();
        check_shape(rows, cols, nnz)?;
        let logical = !blocks.is_empty() && blocks.iter().all(Self::is_logical);
        let mut out = Builder::new(rows, cols, logical, nnz as usize)?;
        for c in 0..cols {
            let mut offset = 0;
            for block in blocks {
                for k in block.column(c) {
                    out.push(offset + block.rowidx()[k], block.value(k))?;
                }
                offset += block.rows();
            }
            out.end_column();
        }
        Ok(out.finish())
    }
    /// `diag(S,k)` from the stored entries. A vector (one row or one column,
    /// empty ones included) becomes a square matrix holding it on diagonal
    /// `k`; any other matrix gives its k-th diagonal as a column. Class
    /// (double or logical) is kept. `k` is bounded by the caller.
    pub fn diagonal(&self, k: i64, cancel: &AtomicBool) -> Result<Self> {
        let (m, n) = (self.rows(), self.cols());
        let shift =
            usize::try_from(k.unsigned_abs()).map_err(|_| "Diagonal dimensions overflow")?;
        let logical = self.is_logical();
        if m == 0 && n == 0 {
            if k != 0 {
                return Err("diag of a 0-by-0 input currently supports only offset zero".into());
            }
            return Ok(self.clone());
        }
        let (row0, col0) = if k >= 0 { (0, shift) } else { (shift, 0) };
        if m == 1 || n == 1 {
            let len = if m == 1 { n } else { m };
            let side = len
                .checked_add(shift)
                .ok_or("Diagonal dimensions overflow")?;
            let mut b = Builder::new(side, side, logical, self.nnz())?;
            let mut column = 0;
            for (step, (r, c, v)) in self.entries().enumerate() {
                if step % CHUNK == 0 {
                    cancelled(cancel)?;
                }
                // Position along the vector; stored order is vector order.
                let i = if m == 1 { c } else { r };
                while column < col0 + i {
                    b.end_column();
                    column += 1;
                }
                b.push(row0 + i, v)?;
            }
            cancelled(cancel)?;
            return Ok(b.finish());
        }
        let count = m.saturating_sub(row0).min(n.saturating_sub(col0));
        let mut b = Builder::new(count, 1, logical, 0)?;
        for step in 0..count {
            if step % CHUNK == 0 {
                cancelled(cancel)?;
            }
            b.push(step, self.get(row0 + step, col0 + step))?;
        }
        b.end_column();
        Ok(b.finish())
    }
    /// `tril(S,k)` (`upper == false`: keep entries with col - row <= k) or
    /// `triu(S,k)` (keep col - row >= k). Rows are sorted inside a column, so
    /// each column keeps one contiguous run of its stored entries.
    pub fn triangular(&self, k: i64, upper: bool, cancel: &AtomicBool) -> Result<Self> {
        let k = i128::from(k);
        let kept = |c: usize| {
            let range = self.column(c);
            let rows = &self.data.rowidx[range.clone()];
            // Boundary row: col - row <= k  <=>  row >= col - k.
            let bound = c as i128 - k;
            let split = if upper {
                rows.partition_point(|&r| (r as i128) <= bound)
            } else {
                rows.partition_point(|&r| (r as i128) < bound)
            };
            if upper {
                range.start..range.start + split
            } else {
                range.start + split..range.end
            }
        };
        let mut total = 0usize;
        for c in 0..self.cols() {
            if c % CHUNK == 0 {
                cancelled(cancel)?;
            }
            total += kept(c).len();
        }
        let mut b = Builder::new(self.rows(), self.cols(), self.is_logical(), total)?;
        for c in 0..self.cols() {
            if c % CHUNK == 0 {
                cancelled(cancel)?;
            }
            for i in kept(c) {
                b.push(self.data.rowidx[i], self.value(i))?;
            }
            b.end_column();
        }
        Ok(b.finish())
    }
    /// Structure and values equal (NaN equal to NaN when `nan_equal`).
    pub fn equals(&self, other: &Self, nan_equal: bool) -> bool {
        (self.rows(), self.cols()) == (other.rows(), other.cols())
            && self.colptr() == other.colptr()
            && self.rowidx() == other.rowidx()
            && (0..self.nnz()).all(|k| {
                let (a, b) = (self.value(k), other.value(k));
                a == b || (nan_equal && a.is_nan() && b.is_nan())
            })
    }
    /// Compare with a dense column-major array of the same shape.
    pub fn equals_dense(&self, data: &[f64], nan_equal: bool) -> bool {
        let m = self.rows();
        if data.len() != m * self.cols() {
            return false;
        }
        for c in 0..self.cols() {
            let mut k = self.column(c).start;
            for (r, &d) in data[c * m..(c + 1) * m].iter().enumerate() {
                let s = if k < self.column(c).end && self.rowidx()[k] == r {
                    k += 1;
                    self.value(k - 1)
                } else {
                    0.
                };
                if !(s == d || (nan_equal && s.is_nan() && d.is_nan())) {
                    return false;
                }
            }
        }
        true
    }
}

// Gustavson column-by-column dense accumulator for products whose work is
// commensurate with rows(A). Only touched entries are reset between columns.
fn sparse_matmul_accumulate(
    a: &SparseMatrix,
    other: &SparseMatrix,
    cancel: &AtomicBool,
) -> Result<SparseMatrix> {
    let m = a.rows();
    let mut b = Builder::new(m, other.cols(), false, 0)?;
    cancelled(cancel)?;
    let mut values = Vec::new();
    let mut marker = Vec::new();
    values
        .try_reserve_exact(m)
        .map_err(|_| "mtimes: out of memory for the sparse accumulator")?;
    marker
        .try_reserve_exact(m)
        .map_err(|_| "mtimes: out of memory for the sparse accumulator markers")?;
    values.resize(m, 0.);
    marker.resize(m, usize::MAX);
    let mut touched = Vec::new();
    touched
        .try_reserve_exact(m)
        .map_err(|_| "mtimes: out of memory for the sparse accumulator rows")?;
    for j in 0..other.cols() {
        cancelled(cancel)?;
        touched.clear();
        let mut products = 0u64;
        for kb in other.column(j) {
            let (k, x) = (other.rowidx()[kb], other.value(kb));
            for ka in a.column(k) {
                products += 1;
                if products > MAX_NNZ {
                    return Err(format!(
                        "mtimes: sparse product needs more than {MAX_NNZ} intermediate entries"
                    ));
                }
                let r = a.rowidx()[ka];
                if marker[r] != j {
                    marker[r] = j;
                    values[r] = 0.;
                    touched.push(r);
                }
                // The stable sort previously kept this B-then-A product
                // order for each row. Start at +0 as that sum did, too.
                values[r] += a.value(ka) * x;
            }
        }
        touched.sort_unstable();
        for &r in &touched {
            b.push(r, values[r])?;
        }
        b.end_column();
    }
    Ok(b.finish())
}

// Column-wise stable-sort accumulator for tall/hypersparse products where
// rows(A) >> flop count, avoiding a rows(A)-sized workspace.
fn sparse_matmul_sorted(
    a: &SparseMatrix,
    other: &SparseMatrix,
    cancel: &AtomicBool,
    max_col_flops: usize,
) -> Result<SparseMatrix> {
    let m = a.rows();
    let mut b = Builder::new(m, other.cols(), false, 0)?;
    cancelled(cancel)?;
    let mut pairs: Vec<(usize, f64)> = Vec::new();
    pairs
        .try_reserve_exact(max_col_flops)
        .map_err(|_| "mtimes: out of memory for the sparse accumulator")?;
    for j in 0..other.cols() {
        if j.is_multiple_of(CHUNK) {
            cancelled(cancel)?;
        }
        pairs.clear();
        for kb in other.column(j) {
            let (k, x) = (other.rowidx()[kb], other.value(kb));
            for ka in a.column(k) {
                pairs.push((a.rowidx()[ka], a.value(ka) * x));
                if pairs.len() as u64 > MAX_NNZ {
                    return Err(format!(
                        "mtimes: sparse product needs more than {MAX_NNZ} intermediate entries"
                    ));
                }
            }
        }
        pairs.sort_by_key(|p| p.0);
        let mut i = 0;
        while i < pairs.len() {
            let r = pairs[i].0;
            let mut sum = 0.;
            while i < pairs.len() && pairs[i].0 == r {
                sum += pairs[i].1;
                i += 1;
            }
            b.push(r, sum)?;
        }
        b.end_column();
    }
    Ok(b.finish())
}

/// Dense logical conversion message for NaN (same as the dense path).
pub const NAN_TO_LOGICAL: &str = "NaN cannot be converted to logical";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_overwrite_prevalidates_sparse_batches_and_respects_aliases() {
        let mut s = SparseMatrix::identity(3, 3).unwrap();
        let cancel = AtomicBool::new(false);
        let alias = s.clone();
        assert!(!s.write_unique_nonzeros(&[(0, 0, 2.)], &cancel).unwrap());
        assert_eq!(alias.get(0, 0), 1.);
        drop(alias);
        for invalid in [(0, 1, 3.), (1, 1, 0.), (3, 3, 4.)] {
            assert!(
                !s.write_unique_nonzeros(&[(0, 0, 2.), invalid], &cancel)
                    .unwrap()
            );
            assert_eq!(s.get(0, 0), 1.);
        }
        cancel.store(true, Ordering::Relaxed);
        assert!(s.write_unique_nonzeros(&[(0, 0, 2.)], &cancel).is_err());
        assert_eq!(s.get(0, 0), 1.);
        cancel.store(false, Ordering::Relaxed);
        assert!(
            s.write_unique_nonzeros(&[(0, 0, 2.), (0, 0, 3.)], &cancel)
                .unwrap()
        );
        assert_eq!(s.get(0, 0), 3.);
    }

    #[test]
    fn dense_accumulator_budget_counts_the_touched_rows() {
        // A (m x 2, both columns full) * ones(2,1): dense path needs 24 B/row (values,
        // marker, touched), sorted path 32 B/row. A 20 B/row budget must reject both.
        let m = 1000;
        let ones = |rows: usize, cols: usize| {
            let mut b = Builder::new(rows, cols, false, 0).unwrap();
            for _ in 0..cols {
                for r in 0..rows {
                    b.push(r, 1.0).unwrap();
                }
                b.end_column();
            }
            b.finish()
        };
        let (a, b) = (ones(m, 2), ones(2, 1));
        let cancel = AtomicBool::new(false);
        let limit = 2 * std::mem::size_of::<usize>() + 20 * m;
        let err = a.matmul_with_budget(&b, Some(limit), &cancel).unwrap_err();
        assert!(err.to_string().contains("memory limit"), "{err}");
        let roomy = 2 * std::mem::size_of::<usize>() + 24 * m;
        assert_eq!(
            a.matmul_with_budget(&b, Some(roomy), &cancel)
                .unwrap()
                .nnz(),
            m
        );
    }

    fn assert_product_bits(a: &SparseMatrix, b: &SparseMatrix) -> SparseMatrix {
        let cancel = AtomicBool::new(false);
        let actual = a.matmul(b, &cancel).unwrap();
        let expected = a.matmul_sort_reference(b, &cancel).unwrap();
        assert_eq!(
            (actual.rows(), actual.cols()),
            (expected.rows(), expected.cols())
        );
        assert_eq!(actual.colptr(), expected.colptr());
        assert_eq!(actual.rowidx(), expected.rowidx());
        for k in 0..actual.nnz() {
            assert_eq!(
                actual.value(k).to_bits(),
                expected.value(k).to_bits(),
                "entry {k}"
            );
        }
        actual
    }

    // Fixed seed, duplicate triplets, empty columns and a wide exponent range.
    fn random_sparse(rows: usize, cols: usize, seed: &mut u64) -> SparseMatrix {
        let mut entries = Vec::new();
        for c in 0..cols {
            if c % 13 == 0 && cols > 1 {
                continue;
            }
            for r in 0..rows {
                *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                if !(*seed).is_multiple_of(17) {
                    continue;
                }
                let scale = 2f64.powi([-53, -17, 0, 17, 53][(*seed >> 32) as usize % 5]);
                let value = ((*seed >> 16) % 15) as f64 - 7.;
                entries.push((r, c, value * scale));
                if (*seed).is_multiple_of(3) {
                    entries.push((r, c, scale));
                    entries.push((r, c, -scale));
                }
            }
        }
        SparseMatrix::from_triplets(rows, cols, &entries, false, &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn sparse_matmul_random_is_bit_identical_to_stable_sort() {
        for mut seed in [1, 7, 12345, u64::MAX] {
            let a = random_sparse(200, 150, &mut seed);
            let b = random_sparse(150, 180, &mut seed);
            assert_product_bits(&a, &b);
        }
    }

    #[test]
    fn sparse_matmul_cancellation_and_empty_columns_match_stable_sort() {
        let cancel = AtomicBool::new(false);
        let a = SparseMatrix::from_triplets(
            200,
            150,
            &[
                (0, 0, 1e16),
                (0, 1, 1.),
                (0, 2, -1e16),
                (1, 0, 2.),
                (1, 0, -1.),
                (1, 1, -1.),
                (2, 3, 4.),
                (2, 3, -4.),
                (199, 149, 2.),
            ],
            false,
            &cancel,
        )
        .unwrap();
        let b = SparseMatrix::from_triplets(
            150,
            180,
            &[
                (0, 0, 1.),
                (1, 0, 1.),
                (2, 0, 1.),
                (0, 2, 1.),
                (1, 2, 1.),
                (149, 179, 3.),
            ],
            false,
            &cancel,
        )
        .unwrap();
        let product = assert_product_bits(&a, &b);
        // Addition order is (1e16 + 1) - 1e16 == 0, and 1 - 1 == 0.
        assert!(product.column(0).is_empty());
        assert!(product.column(1).is_empty());
        assert_eq!(product.get(199, 179), 6.);
        assert_eq!(product.get(1, 2), 0.);
    }

    #[test]
    fn sparse_matmul_vectors_empty_shapes_and_logical_match_stable_sort() {
        let mut seed = 987;
        for (m, k, n) in [
            (1, 150, 180),
            (200, 150, 1),
            (1, 150, 1),
            (200, 1, 180),
            (0, 3, 4),
            (3, 0, 4),
            (3, 4, 0),
        ] {
            assert_product_bits(
                &random_sparse(m, k, &mut seed),
                &random_sparse(k, n, &mut seed),
            );
        }
        let cancel = AtomicBool::new(false);
        let a =
            SparseMatrix::from_triplets(2, 2, &[(0, 0, 1.), (0, 0, 1.), (1, 1, 1.)], true, &cancel)
                .unwrap();
        assert_product_bits(&a, &a);
    }

    #[test]
    fn sparse_matmul_nonfinite_products_match_stable_sort() {
        let cancel = AtomicBool::new(false);
        let a = SparseMatrix::from_triplets(
            3,
            3,
            &[
                (0, 0, f64::INFINITY),
                (0, 1, f64::NEG_INFINITY),
                (1, 0, f64::NAN),
                (2, 2, -f64::MIN_POSITIVE),
            ],
            false,
            &cancel,
        )
        .unwrap();
        let b = SparseMatrix::from_triplets(
            3,
            3,
            &[(0, 0, 1.), (1, 0, 1.), (2, 2, f64::MIN_POSITIVE)],
            false,
            &cancel,
        )
        .unwrap();
        assert_product_bits(&a, &b);
    }

    #[test]
    fn sparse_matmul_huge_shapes_are_bounded_and_cancellable() {
        let cancel = AtomicBool::new(false);
        let huge = MAX_NNZ as usize + 1;
        let empty = SparseMatrix::zeros(huge, 1, false).unwrap();
        let one = SparseMatrix::identity(1, 1).unwrap();
        assert_eq!(empty.matmul(&one, &cancel).unwrap().nnz(), 0);
        let a = SparseMatrix::from_triplets(huge, 1, &[(huge - 1, 0, 1.)], false, &cancel).unwrap();
        let product = assert_product_bits(&a, &one);
        assert_eq!(product.rowidx(), &[huge - 1]);
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(
            one.matmul(&one, &cancel).unwrap_err(),
            "Execution cancelled"
        );
    }
}
