use crate::Result;
use nalgebra::{DMatrix, DMatrixView, DMatrixViewMut};
use rayon::prelude::*;
use std::{borrow::Cow, fmt, sync::Arc};
mod calculus;
pub mod coordinate_proof;
pub(crate) mod coordinates;
mod elementwise;
pub use elementwise::kernel;
mod median;
mod product;
pub use median::MedianAxis;
pub use median::MedianScratch;
mod reductions;
pub use reductions::{
    Extreme, complex_pair_picks_second, find_nonzero, find_nonzero_complex, find_shape,
    truth_along, truth_along_complex,
};
mod statistics;
pub use statistics::dispersion_lane;
pub use statistics::{Dispersion, StatisticsAxis};
mod transform;

/// Element bound per dense result of any class: 48 Mi native (a 16 MP RGB image),
/// 16 Mi on wasm. The engine's `Limits` also bound memory per statement and workspace.
#[cfg(not(target_arch = "wasm32"))]
pub const MAX_ELEMENTS: usize = 48 * 1024 * 1024;
#[cfg(target_arch = "wasm32")]
pub const MAX_ELEMENTS: usize = 16 * 1024 * 1024;
const PAR_ELEMENTS: usize = 64 * 1024;
const PAR_GEMM_WORK: usize = 8 * 1024 * 1024;
const FAST_GEMM_WORK: usize = 64 * 64 * 64;

pub const INCOMPATIBLE_SIZES: &str = "Arrays have incompatible sizes for this operation.";

/// The result extent is the non-singleton extent, including zero.
pub fn expansion_extent(a: usize, b: usize) -> Result<usize> {
    if a == b || b == 1 {
        Ok(a)
    } else if a == 1 {
        Ok(b)
    } else {
        Err(INCOMPATIBLE_SIZES.into())
    }
}

pub fn expansion_shape(a: (usize, usize), b: (usize, usize)) -> Result<(usize, usize)> {
    Ok((expansion_extent(a.0, b.0)?, expansion_extent(a.1, b.1)?))
}

/// A dense matrix with one scalar per column. Keep the column traversal
/// outside the arithmetic loop so LLVM can vectorize the contiguous load.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn broadcast_row_avx2(
    matrix: &Matrix,
    row: &Matrix,
    f: impl Fn(f64, f64) -> f64 + Sync,
    check: impl Fn() -> Result<()>,
) -> Result<Matrix> {
    let rows = matrix.rows();
    let len = matrix.len();
    // The public storage handles may have been replaced by a Rust caller.
    if rows.checked_mul(matrix.cols()) != Some(len) || row.len() != matrix.cols() {
        return Err("Data does not match matrix dimensions".into());
    }
    let mut data = Vec::with_capacity(len);
    // The caller restricts this path to columns no longer than one chunk.
    let columns = 8192 / rows;
    let groups = matrix
        .data()
        .chunks(columns * rows)
        .zip(row.data().chunks(columns));
    // Memory bandwidth levels off around eight participants on a 12700KF.
    let workers = if len >= 512 * 1024 {
        crate::parallel::current_worker_count().min(8)
    } else {
        1
    };
    if workers <= 1 {
        for (values, scalars) in groups {
            for (column, &scalar) in values.chunks_exact(rows).zip(scalars) {
                data.extend(column.iter().map(|&x| f(x, scalar)));
            }
            check()?;
        }
        return Matrix::from_column_vec(rows, matrix.cols(), data);
    }

    // Only claiming a group takes the lock. Each participant then owns
    // disjoint whole columns, including the final short group.
    let dest = &mut data.spare_capacity_mut()[..len];
    let pending = std::sync::Mutex::new(Some(groups.zip(dest.chunks_mut(columns * rows))));
    let fill_next = || {
        let next = pending.lock().unwrap().as_mut().and_then(Iterator::next);
        let Some(((values, scalars), out)) = next else {
            return false;
        };
        for ((column, &scalar), dst) in values
            .chunks_exact(rows)
            .zip(scalars)
            .zip(out.chunks_exact_mut(rows))
        {
            for (&x, slot) in column.iter().zip(dst) {
                slot.write(f(x, scalar));
            }
        }
        true
    };
    // The cancellation callback need not be Sync. Keep polling on the
    // caller and stop handing out work as soon as it returns an error.
    fill_next();
    check()?;
    rayon::in_place_scope(|scope| {
        for _ in 1..workers {
            scope.spawn(|_| while fill_next() {});
        }
        while fill_next() {
            if let Err(err) = check() {
                *pending.lock().unwrap() = None;
                return Err(err);
            }
        }
        Ok(())
    })?;
    check()?;
    // SAFETY: validated lengths give one scalar per whole column and
    // equal input/output groups. Success joins every write before set_len.
    unsafe { data.set_len(len) };
    Matrix::from_column_vec(rows, matrix.cols(), data)
}

/// Maps a column-major result index back to a compatible operand.
pub fn expanded_2d_index(i: usize, output: (usize, usize), input: (usize, usize)) -> usize {
    match input {
        _ if input == output => i,
        (1, 1) => 0,
        (1, _) => i / output.0,
        _ => i % output.0,
    }
}

/// Uniform-scalar fill value and `gpuArray` provenance packed into a 16-byte
/// enum with niches so `Matrix` and `Array` stay 56 bytes on 64-bit targets.
#[derive(Clone, Copy, Debug, Default)]
enum UniformAndGpu {
    #[default]
    NoneCpu,
    NoneGpu,
    SomeCpu(f64),
    SomeGpu(f64),
}

impl UniformAndGpu {
    fn uniform(self) -> Option<f64> {
        match self {
            Self::SomeCpu(v) | Self::SomeGpu(v) => Some(v),
            Self::NoneCpu | Self::NoneGpu => None,
        }
    }

    fn set_uniform(&mut self, value: f64) {
        *self = if self.is_gpu() {
            Self::SomeGpu(value)
        } else {
            Self::SomeCpu(value)
        };
    }

    fn clear_uniform(&mut self) {
        *self = if self.is_gpu() {
            Self::NoneGpu
        } else {
            Self::NoneCpu
        };
    }

    fn is_gpu(self) -> bool {
        matches!(self, Self::NoneGpu | Self::SomeGpu(_))
    }

    fn set_gpu(&mut self, on: bool) {
        *self = match (self.uniform(), on) {
            (Some(v), true) => Self::SomeGpu(v),
            (Some(v), false) => Self::SomeCpu(v),
            (None, true) => Self::NoneGpu,
            (None, false) => Self::NoneCpu,
        };
    }
}

/// Immutable, shared, column-major f64 storage. Assignment and lookup are O(1).
#[derive(Clone, Debug)]
pub struct Matrix {
    // The allocation's original shape is private: every kernel uses view() or
    // data() with the logical dimensions below. Reshape only changes metadata.
    pub storage: Arc<DMatrix<f64>>,
    rows: usize,
    cols: usize,
    nd: Option<Arc<Vec<usize>>>,
    coordinates: Option<Arc<coordinate_proof::CoordinateProof>>,
    /// Uniform fill value and `gpuArray` provenance. MatRust has no GPU; the
    /// gpu bit only selects MATLAB's GPU `arrayfun` size rule. It does not
    /// change numbers, equality, hashing, printing or serialisation.
    meta: UniformAndGpu,
}

impl Matrix {
    fn from_owned(matrix: DMatrix<f64>) -> Self {
        Self {
            rows: matrix.nrows(),
            cols: matrix.ncols(),
            nd: None,
            storage: Arc::new(matrix),
            coordinates: None,
            meta: UniformAndGpu::default(),
        }
    }
    /// Internal immutable backing view for native/script export. No proof or
    /// uniform claim survives; the original column-major allocation is shared.
    pub(crate) fn from_shared_coordinate_storage(storage: Arc<DMatrix<f64>>) -> Result<Self> {
        Self::checked_len(storage.len(), 1)?;
        Ok(Self {
            rows: storage.len(),
            cols: 1,
            nd: None,
            storage,
            coordinates: None,
            meta: UniformAndGpu::default(),
        })
    }
    /// The caller's ordinary repetition kernel copied a single scalar exactly.
    /// No arithmetic is substituted, including for NaN payloads and signed zero.
    pub(crate) fn inherit_scalar_repetition(&mut self, input: &Self) {
        if input.len() == 1 {
            self.coordinates = None;
            self.meta.set_uniform(input.data()[0]);
        }
    }
    /// The caller completed an exact scalar fill of every element and its final
    /// cancellation check. This records that fact without allocation or a scan;
    /// arbitrary data constructors must not call this method.
    pub fn inherit_completed_uniform_fill(&mut self, value: f64) {
        self.coordinates = None;
        self.meta.set_uniform(value);
    }
    fn view(&self) -> DMatrixView<'_, f64> {
        DMatrixView::from_slice(self.data(), self.rows(), self.cols())
    }
    pub fn checked_len(rows: usize, cols: usize) -> Result<usize> {
        let n = rows.checked_mul(cols).ok_or("Matrix dimensions overflow")?;
        if n > MAX_ELEMENTS || rows > MAX_ELEMENTS || cols > MAX_ELEMENTS {
            return Err(format!("Matrix exceeds the {MAX_ELEMENTS}-element limit"));
        }
        Ok(n)
    }
    pub fn from_column_slice(rows: usize, cols: usize, data: &[f64]) -> Result<Self> {
        if Self::checked_len(rows, cols)? != data.len() {
            return Err("Data does not match matrix dimensions".into());
        }
        Ok(Self::from_owned(DMatrix::from_column_slice(
            rows, cols, data,
        )))
    }
    /// Takes ownership of a column-major buffer, avoiding a second result allocation/copy.
    pub fn from_column_vec(rows: usize, cols: usize, data: Vec<f64>) -> Result<Self> {
        if Self::checked_len(rows, cols)? != data.len() {
            return Err("Data does not match matrix dimensions".into());
        }
        Ok(Self::from_owned(DMatrix::from_vec(rows, cols, data)))
    }
    pub fn filled(rows: usize, cols: usize, value: f64) -> Result<Self> {
        Self::checked_len(rows, cols)?;
        let mut result = Self::from_owned(DMatrix::from_element(rows, cols, value));
        result.meta.set_uniform(value);
        Ok(result)
    }
    pub fn scalar(value: f64) -> Self {
        Self::from_owned(DMatrix::from_element(1, 1, value))
    }
    pub fn rows(&self) -> usize {
        self.rows
    }
    pub fn cols(&self) -> usize {
        self.cols
    }
    pub fn dims(&self) -> Cow<'_, [usize]> {
        self.nd.as_deref().map_or_else(
            || Cow::Owned(vec![self.rows, self.cols]),
            |dims| Cow::Borrowed(dims.as_slice()),
        )
    }
    pub fn ndims(&self) -> usize {
        self.nd.as_ref().map_or(2, |dims| dims.len())
    }
    pub fn is_nd(&self) -> bool {
        self.nd.is_some()
    }
    /// Whether `gpuArray` marked this dense real double. Not a device array.
    pub fn is_gpu(&self) -> bool {
        self.meta.is_gpu()
    }
    /// Set the `gpuArray` provenance bit. Stored numbers are unchanged.
    pub fn with_gpu(mut self, on: bool) -> Self {
        self.meta.set_gpu(on);
        self
    }
    /// Reshape only the metadata while retaining immutable shared storage.
    pub fn with_dims(&self, dims: &[usize]) -> Result<Self> {
        let dims = crate::array::normalize_dims(dims)?;
        if dims[0] != self.rows
            || dims[1..].iter().try_fold(1usize, |n, &d| n.checked_mul(d)) != Some(self.cols)
        {
            return Err("reshape dimensions do not match folded matrix storage".into());
        }
        let mut result = self.clone();
        result.nd = (dims.len() > 2).then(|| Arc::new(dims));
        Ok(result)
    }
    pub fn len(&self) -> usize {
        self.storage.len()
    }
    pub fn is_empty(&self) -> bool {
        self.storage.is_empty()
    }
    pub fn data(&self) -> &[f64] {
        self.storage.as_slice()
    }
    pub fn get(&self, row: usize, col: usize) -> f64 {
        self.view()[(row, col)]
    }
    pub fn with_value(&self, row: usize, col: usize, value: f64) -> Result<Self> {
        if row >= self.rows() || col >= self.cols() {
            return Err("Cell is outside the matrix dimensions".into());
        }
        let mut data = self.data().to_vec();
        data[col * self.rows() + row] = value;
        Self::from_column_vec(self.rows(), self.cols(), data)
    }
    /// Whether `write_unique` would write in place (storage not shared).
    pub fn owns_storage(&mut self) -> bool {
        Arc::get_mut(&mut self.storage).is_some()
    }
    /// A bounded, already-validated commit. Shared allocations are never mutated.
    pub fn write_unique(&mut self, changes: &[(usize, f64)]) -> bool {
        assert!(changes.len() <= 8192);
        assert!(changes.iter().all(|(i, _)| *i < self.len()));
        if let Some(storage) = Arc::get_mut(&mut self.storage) {
            for &(i, value) in changes {
                storage.as_mut_slice()[i] = value;
            }
            self.coordinates = None;
            self.meta.clear_uniform();
            true
        } else {
            false
        }
    }
    /// Update bounded contiguous regions without copying the complete matrix.
    /// Capture every original value first, so overlaps also roll back correctly.
    pub fn write_unique_regions(
        &mut self,
        regions: &[std::ops::Range<usize>],
        values: &[f64],
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<bool> {
        let Some(storage) = Arc::get_mut(&mut self.storage) else {
            return Ok(false);
        };
        let count: usize = regions.iter().map(|r| r.len()).sum();
        assert!(regions.len() <= 1024 && count <= 2 * 1024 * 1024);
        assert!(
            regions
                .iter()
                .all(|r| r.start <= r.end && r.end <= storage.len())
        );
        assert!(values.len() == 1 || values.len() == count);
        let data = storage.as_mut_slice();
        let mut undo = Vec::with_capacity(count);
        for region in regions {
            for chunk in data[region.clone()].chunks(8192) {
                check()?;
                undo.extend_from_slice(chunk);
            }
        }
        let result = (|| -> Result<()> {
            let mut source = 0;
            for region in regions {
                for chunk in data[region.clone()].chunks_mut(8192) {
                    check()?;
                    if values.len() == 1 {
                        chunk.fill(values[0]);
                    } else {
                        chunk.copy_from_slice(&values[source..source + chunk.len()]);
                    }
                    source += chunk.len();
                }
            }
            check()
        })();
        if result.is_err() {
            // Rollback is bounded by 16 MiB and cannot itself be cancelled.
            // Duplicate/overlapping regions all captured the same original data.
            let mut source = 0;
            for region in regions {
                data[region.clone()].copy_from_slice(&undo[source..source + region.len()]);
                source += region.len();
            }
        }
        if result.is_ok() {
            self.coordinates = None;
            self.meta.clear_uniform();
        }
        result.map(|_| true)
    }
    /// Reserve amortized capacity for growing a uniquely owned vector to `new_len`,
    /// capping spare elements to at most `max(new_len, 1024)` and `MAX_ELEMENTS`.
    fn reserve_growth(vec: &mut Vec<f64>, new_len: usize) -> Result<()> {
        if new_len <= vec.capacity() {
            return Ok(());
        }
        let max_cap = new_len.saturating_add(new_len.max(1024)).min(MAX_ELEMENTS);
        let target = vec
            .capacity()
            .saturating_mul(2)
            .max(new_len)
            .max(8)
            .min(max_cap);
        vec.try_reserve_exact(target - vec.len())
            .map_err(|_| "Cannot allocate grown vector".into())
    }
    /// Grow a uniquely owned 1-D vector (or empty/scalar becoming a vector) in place
    /// to `shape`, zero-filling any gap and applying bounded `changes`.
    /// Returns `Ok(false)` when storage is shared (copy-on-write required).
    pub fn grow_unique_linear(
        &mut self,
        shape: (usize, usize),
        changes: &[(usize, f64)],
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<bool> {
        let new_len = shape.0 * shape.1;
        assert!(shape.0 == 1 || shape.1 == 1);
        assert!(new_len > self.len() && new_len <= MAX_ELEMENTS);
        assert!(changes.len() <= 8192);
        assert!(changes.iter().all(|(i, _)| *i < new_len));
        let Some(storage) = Arc::get_mut(&mut self.storage) else {
            return Ok(false);
        };
        let old_len = storage.len();
        let (old_rows, old_cols) = (storage.nrows(), storage.ncols());
        let old_dmat = std::mem::replace(storage, DMatrix::zeros(0, 0));
        let mut vec: Vec<f64> = old_dmat.data.into();
        let old_cap = vec.capacity();
        if let Err(err) = Self::reserve_growth(&mut vec, new_len) {
            *storage = DMatrix::from_vec(old_rows, old_cols, vec);
            return Err(err);
        }
        if new_len == old_len + 1 && changes.len() == 1 && changes[0].0 == old_len {
            vec.push(changes[0].1);
        } else {
            while vec.len() < new_len {
                if let Err(err) = check() {
                    vec.truncate(old_len);
                    vec.shrink_to(old_cap); // drop the reserve this growth added (budget counts old_len)
                    *storage = DMatrix::from_vec(old_rows, old_cols, vec);
                    return Err(err);
                }
                let next = (vec.len() + 8192).min(new_len);
                vec.resize(next, 0.0);
            }
            if let Err(err) = check() {
                vec.truncate(old_len);
                vec.shrink_to(old_cap); // drop the reserve this growth added (budget counts old_len)
                *storage = DMatrix::from_vec(old_rows, old_cols, vec);
                return Err(err);
            }
            for &(i, value) in changes {
                vec[i] = value;
            }
        }
        *storage = DMatrix::from_vec(shape.0, shape.1, vec);
        self.rows = shape.0;
        self.cols = shape.1;
        self.nd = None;
        self.coordinates = None;
        self.meta.clear_uniform();
        Ok(true)
    }
    /// Grow a uniquely owned vector in place to `shape` and write a contiguous slice
    /// starting at `start >= self.len()` (pure append or gap-append, any length).
    /// Returns `Ok(false)` when storage is shared (copy-on-write required).
    pub fn grow_unique_linear_slice(
        &mut self,
        shape: (usize, usize),
        start: usize,
        count: usize,
        values: &[f64],
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<bool> {
        let new_len = shape.0 * shape.1;
        assert!(shape.0 == 1 || shape.1 == 1);
        assert!(new_len > self.len() && new_len <= MAX_ELEMENTS);
        assert!(start >= self.len() && start + count <= new_len);
        assert!(values.len() == 1 || values.len() == count);
        let Some(storage) = Arc::get_mut(&mut self.storage) else {
            return Ok(false);
        };
        let old_len = storage.len();
        let (old_rows, old_cols) = (storage.nrows(), storage.ncols());
        let old_dmat = std::mem::replace(storage, DMatrix::zeros(0, 0));
        let mut vec: Vec<f64> = old_dmat.data.into();
        let old_cap = vec.capacity();
        if let Err(err) = Self::reserve_growth(&mut vec, new_len) {
            *storage = DMatrix::from_vec(old_rows, old_cols, vec);
            return Err(err);
        }
        let result = (|| -> Result<()> {
            while vec.len() < start {
                check()?;
                let next = (vec.len() + 8192).min(start);
                vec.resize(next, 0.0);
            }
            let mut written = 0;
            while written < count {
                check()?;
                let step = (count - written).min(8192);
                if values.len() == 1 {
                    vec.resize(vec.len() + step, values[0]);
                } else {
                    vec.extend_from_slice(&values[written..written + step]);
                }
                written += step;
            }
            while vec.len() < new_len {
                check()?;
                let next = (vec.len() + 8192).min(new_len);
                vec.resize(next, 0.0);
            }
            check()
        })();
        if let Err(err) = result {
            vec.truncate(old_len);
            vec.shrink_to(old_cap); // drop the reserve this growth added (budget counts old_len)
            *storage = DMatrix::from_vec(old_rows, old_cols, vec);
            return Err(err);
        }
        *storage = DMatrix::from_vec(shape.0, shape.1, vec);
        self.rows = shape.0;
        self.cols = shape.1;
        self.nd = None;
        self.coordinates = None;
        self.meta.clear_uniform();
        Ok(true)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn storage_capacity(&self) -> usize {
        self.storage.data.as_vec().capacity()
    }
    pub fn as_scalar(&self) -> Result<f64> {
        if self.len() == 1 {
            Ok(self.data()[0])
        } else {
            Err("Expected a scalar".into())
        }
    }
    pub fn identity(rows: usize, cols: usize) -> Result<Self> {
        Self::checked_len(rows, cols)?;
        Ok(Self::from_owned(DMatrix::identity(rows, cols)))
    }
    pub fn map(&self, f: impl Fn(f64) -> f64 + Sync + Send) -> Self {
        self.chunk_map(f, PAR_ELEMENTS)
    }
    pub fn zip(&self, rhs: &Self, f: impl Fn(f64, f64) -> f64 + Sync + Send) -> Result<Self> {
        self.zip_checked(rhs, f, || Ok(()))
    }
    pub fn zip_checked(
        &self,
        rhs: &Self,
        f: impl Fn(f64, f64) -> f64 + Sync + Send,
        check: impl Fn() -> Result<()>,
    ) -> Result<Self> {
        if self.len() == 1 {
            let a = self.data()[0];
            return Ok(rhs.map(|b| f(a, b)));
        }
        if rhs.len() == 1 {
            let b = rhs.data()[0];
            return Ok(self.map(|a| f(a, b)));
        }
        if (self.rows(), self.cols()) != (rhs.rows(), rhs.cols()) {
            let (rows, cols) =
                expansion_shape((self.rows(), self.cols()), (rhs.rows(), rhs.cols()))?;
            let count = Self::checked_len(rows, cols)?;
            check()?;
            #[cfg(target_arch = "x86_64")]
            if (64..=8192).contains(&rows)
                && count >= 8192
                && self.cols() == rhs.cols()
                && is_x86_feature_detected!("avx2")
            {
                // Equal column counts and mismatched shapes imply exactly
                // one row operand. Preserve argument order for subtraction.
                // SAFETY: AVX2 was detected above.
                return unsafe {
                    if rhs.rows() == 1 {
                        broadcast_row_avx2(self, rhs, f, check)
                    } else {
                        broadcast_row_avx2(rhs, self, |x, y| f(y, x), check)
                    }
                };
            }
            let mut data = Vec::with_capacity(count);
            if count != 0 {
                let (left, right) = (self.data(), rhs.data());
                let (a_col, b_col) = (
                    if self.cols() == 1 { 0 } else { self.rows() },
                    if rhs.cols() == 1 { 0 } else { rhs.rows() },
                );
                let mut next_check = 8192;
                for col in 0..cols {
                    let (a, b) = (col * a_col, col * b_col);
                    for first in (0..rows).step_by(8192) {
                        // Broadcast one scalar per output column, or zip
                        // contiguous slices. No stride math in the inner loop.
                        let end = (first + 8192).min(rows);
                        if self.rows() == 1 {
                            let x = left[a];
                            data.extend(right[b + first..b + end].iter().map(|&y| f(x, y)));
                        } else if rhs.rows() == 1 {
                            let y = right[b];
                            data.extend(left[a + first..a + end].iter().map(|&x| f(x, y)));
                        } else {
                            let x = &left[a + first..a + end];
                            let y = &right[b + first..b + end];
                            data.extend(x.iter().zip(y).map(|(&x, &y)| f(x, y)));
                        }
                        if data.len() >= next_check {
                            check()?;
                            next_check = data.len() + 8192;
                        }
                    }
                }
                check()?;
            }
            return Self::from_column_vec(rows, cols, data);
        }
        let mut out = DMatrix::zeros(self.rows(), self.cols());
        if self.len() >= PAR_ELEMENTS {
            out.as_mut_slice()
                .par_iter_mut()
                .zip(self.data().par_iter().zip(rhs.data().par_iter()))
                .for_each(|(o, (&a, &b))| *o = f(a, b));
        } else {
            for ((o, &a), &b) in out
                .as_mut_slice()
                .iter_mut()
                .zip(self.data())
                .zip(rhs.data())
            {
                *o = f(a, b);
            }
        }
        Ok(Self::from_owned(out))
    }
    pub fn mul(&self, rhs: &Self) -> Result<Self> {
        if self.len() == 1 || rhs.len() == 1 {
            return self.coordinate_multiply(rhs);
        }
        if self.cols() != rhs.rows() {
            return Err(format!(
                "Cannot multiply {}x{} by {}x{}",
                self.rows(),
                self.cols(),
                rhs.rows(),
                rhs.cols()
            ));
        }
        Self::checked_len(self.rows(), rhs.cols())?;
        let work = self
            .rows()
            .saturating_mul(self.cols())
            .saturating_mul(rhs.cols());
        if work == 0 {
            return Ok(Self::from_owned(DMatrix::zeros(self.rows(), rhs.cols())));
        }
        let workers = rayon::current_num_threads();
        let parallel = work >= PAR_GEMM_WORK && workers > 1;
        // Tiny/vector and shallow-inner cases retain the existing kernel: packing
        // can cost more than it saves there. Larger products use GEMM's scheduling.
        if work >= FAST_GEMM_WORK && self.rows() > 1 && rhs.cols() > 1 && self.cols() >= 64 {
            return Ok(Self::from_owned(product::multiply(
                self,
                rhs,
                if parallel { workers } else { 1 },
            )));
        }
        let mut out = DMatrix::zeros(self.rows(), rhs.cols());
        if parallel && rhs.cols() >= 32 {
            // Each worker owns contiguous output columns; no locks or partial-sum reductions.
            let columns = rhs.cols().div_ceil(rayon::current_num_threads()).max(32);
            out.as_mut_slice()
                .par_chunks_mut(self.rows() * columns)
                .enumerate()
                .for_each(|(i, chunk)| {
                    let count = chunk.len() / self.rows();
                    let rhs_view = rhs.view();
                    let b = rhs_view.columns(i * columns, count);
                    let mut c = DMatrixViewMut::from_slice(chunk, self.rows(), count);
                    c.gemm(1.0, &self.view(), &b, 0.0);
                });
        } else {
            out.gemm(1.0, &self.view(), &rhs.view(), 0.0);
        }
        Ok(Self::from_owned(out))
    }
    pub fn transpose(&self) -> Self {
        let mut result = Self::from_owned(self.view().transpose());
        result.coordinates = self.transpose_proof();
        if let Some(value) = self.meta.uniform() {
            result.meta.set_uniform(value);
        }
        result
    }
    pub fn solve(&self, rhs: &Self) -> Result<Self> {
        if self.len() == 1 {
            return Ok(rhs.map(|v| v / self.data()[0]));
        }
        if self.rows() != self.cols() {
            return Err("This version supports square linear systems only".into());
        }
        if rhs.rows() != self.rows() {
            return Err("Linear system row dimensions must agree".into());
        }
        self.require_finite()?;
        rhs.require_finite()?;
        self.view()
            .into_owned()
            .lu()
            .solve(&rhs.view())
            .map(Self::from_owned)
            .ok_or_else(|| "Matrix is singular; no unique solution".into())
    }
    pub fn inverse(&self) -> Result<Self> {
        self.solve(&Self::identity(self.rows(), self.cols())?)
    }
    pub fn det(&self) -> Result<Self> {
        if self.rows() != self.cols() {
            return Err("det requires a square matrix".into());
        }
        self.require_finite()?;
        Ok(Self::scalar(self.view().into_owned().lu().determinant()))
    }
    fn require_finite(&self) -> Result<()> {
        if self.data().iter().any(|v| !v.is_finite()) {
            Err("Factorization requires finite values".into())
        } else {
            Ok(())
        }
    }
    pub fn power(&self, exponent: f64) -> Result<Self> {
        if self.len() == 1 {
            return Ok(Self::scalar(self.data()[0].powf(exponent)));
        }
        if self.rows() != self.cols()
            || !exponent.is_finite()
            || exponent.fract() != 0.0
            || exponent.abs() > 1_000_000.0
        {
            return Err("Matrix power requires a square matrix and an integer exponent of magnitude <= 1000000".into());
        }
        let mut base = if exponent < 0.0 {
            self.inverse()?
        } else {
            self.clone()
        };
        let mut result = Self::identity(self.rows(), self.cols())?;
        let mut n = exponent.abs() as u64;
        while n > 0 {
            if n & 1 == 1 {
                result = result.mul(&base)?;
            }
            n >>= 1;
            if n > 0 {
                base = base.mul(&base)?;
            }
        }
        Ok(result)
    }
    pub fn reduce(&self, mean: bool) -> Result<Self> {
        // MATLAB reduces along the first nonsingleton dimension.
        if self.rows() == 0 && self.cols() == 0 {
            return Ok(Self::scalar(if mean { f64::NAN } else { 0.0 }));
        }
        if self.rows() == 1 {
            let sum: f64 = self.data().iter().sum();
            return Ok(Self::scalar(if mean {
                sum / self.cols() as f64
            } else {
                sum
            }));
        }
        let values: Vec<_> = (0..self.cols())
            .map(|c| {
                let sum: f64 = self.view().column(c).iter().sum();
                if mean { sum / self.rows() as f64 } else { sum }
            })
            .collect();
        Self::from_column_slice(1, self.cols(), &values)
    }
    pub fn reshape(&self, rows: usize, cols: usize) -> Result<Self> {
        if Self::checked_len(rows, cols)? != self.len() {
            return Err("reshape must preserve the number of elements".into());
        }
        Ok(Self {
            storage: self.storage.clone(),
            coordinates: self.coordinates.clone(),
            meta: self.meta,
            rows,
            cols,
            nd: None,
        })
    }
    pub fn concatenate(mut blocks: Vec<Vec<Self>>) -> Result<Self> {
        // MATLAB ignores 0x0 operands, including rows made entirely of [].
        // Retain moves only shared matrix handles; it never copies payloads.
        for row in &mut blocks {
            row.retain(|block| (block.rows(), block.cols()) != (0, 0));
        }
        blocks.retain(|row| !row.is_empty());
        if blocks.is_empty() {
            return Self::filled(0, 0, 0.0);
        }
        let mut row_heights = Vec::new();
        let mut columns = None;
        let mut rows = 0usize;
        for row in &blocks {
            let height = row.first().ok_or("Empty matrix row")?.rows();
            let mut width = 0usize;
            for block in row {
                if block.rows() != height {
                    return Err("Horizontal concatenation requires matching row counts".into());
                }
                width = width
                    .checked_add(block.cols())
                    .ok_or("Dimension overflow")?;
            }
            if columns.is_some_and(|c| c != width) {
                return Err("Matrix rows must have matching widths".into());
            }
            columns = Some(width);
            row_heights.push(height);
            rows = rows.checked_add(height).ok_or("Dimension overflow")?;
        }
        let cols = columns.unwrap_or(0);
        Self::checked_len(rows, cols)?;
        let coordinates = coordinate_proof::CoordinateProof::concatenate(&blocks);
        let mut out = DMatrix::zeros(rows, cols);
        let mut r = 0;
        for (blocks, height) in blocks.into_iter().zip(row_heights) {
            let mut c = 0;
            for block in blocks {
                out.view_mut((r, c), (block.rows(), block.cols()))
                    .copy_from(&block.view());
                c += block.cols();
            }
            r += height;
        }
        let mut result = Self::from_owned(out);
        result.coordinates = coordinates;
        Ok(result)
    }
    pub fn preview(&self, limit: usize) -> String {
        let mut s = String::new();
        use std::fmt::Write;
        if self.is_empty() {
            return format!("[] ({}x{})", self.rows(), self.cols());
        }
        if self.rows() == 1 && self.cols() == 1 {
            return format_preview_cell(self.get(0, 0));
        }
        for r in 0..self.rows().min(limit) {
            for c in 0..self.cols().min(limit) {
                let _ = write!(s, "{:>12} ", format_preview_cell(self.get(r, c)));
            }
            if self.cols() > limit {
                s.push_str("...");
            }
            s.push('\n');
        }
        if self.rows() > limit {
            s.push_str("...\n");
        }
        s.trim_end().to_owned()
    }
}
fn format_preview_cell(v: f64) -> String {
    if v.is_finite() && v == v.trunc() && v.abs() < 1e9 {
        format!("{}", v as i64)
    } else {
        format!("{v:.6}")
    }
}
impl fmt::Display for Matrix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.preview(8))
    }
}

#[cfg(test)]
mod indexed_write_tests {
    use super::*;

    #[test]
    fn overlapping_regions_roll_back_on_mid_write_and_final_cancellation() {
        for fail_at in [1, 5, 6, 7, 8, 9] {
            let original: Vec<_> = (0..32768).map(|i| i as f64).collect();
            let mut matrix = Matrix::from_column_vec(32768, 1, original.clone()).unwrap();
            let pointer = matrix.data().as_ptr();
            // Four backup chunks, four write chunks, then the final check.
            let mut checks = 0;
            let result = matrix.write_unique_regions(&[0..16384, 8192..24576], &[7.], || {
                checks += 1;
                if checks == fail_at {
                    Err("cancelled test".into())
                } else {
                    Ok(())
                }
            });
            assert!(result.is_err());
            assert_eq!(matrix.data().as_ptr(), pointer);
            assert_eq!(matrix.data(), original);
        }
        let mut matrix = Matrix::filled(32768, 1, 0.).unwrap();
        let alias = matrix.clone();
        assert!(
            !matrix
                .write_unique_regions(std::slice::from_ref(&(0..16384)), &[7.], || panic!(
                    "shared storage must not be touched"
                ))
                .unwrap()
        );
        assert_eq!(matrix.data().as_ptr(), alias.data().as_ptr());
    }

    #[test]
    fn preview_formats_whole_doubles_without_trailing_zeros_and_keeps_fractions() {
        let whole = Matrix::scalar(724.);
        let frac = Matrix::scalar(724.5);
        let row = Matrix::from_column_vec(1, 2, vec![724., 1.5]).unwrap();
        let s = crate::StructArray::from_slots(
            1,
            1,
            vec!["n".into(), "f".into(), "row".into()],
            vec![
                std::sync::Arc::new(whole.into()),
                std::sync::Arc::new(frac.into()),
                std::sync::Arc::new(row.into()),
            ],
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(s.get(0, 0).unwrap().preview(32), "724");
        assert_eq!(s.get(1, 0).unwrap().preview(32), "724.500000");
        assert_eq!(
            s.get(2, 0).unwrap().preview(32),
            "         724     1.500000"
        );
        assert_eq!(Matrix::scalar(-0.).preview(32), "0");
    }

    #[test]
    fn gpu_marked_uniform_scalar_keeps_uniform_and_gpu_through_clone_and_with_gpu() {
        let marked = Matrix::filled(1, 1, 3.5).unwrap().with_gpu(true);
        assert_eq!(marked.meta.uniform(), Some(3.5));
        assert!(marked.is_gpu());

        let cloned = marked.clone();
        assert_eq!(cloned.meta.uniform(), Some(3.5));
        assert!(cloned.is_gpu());

        let cleared = cloned.with_gpu(false);
        assert_eq!(cleared.meta.uniform(), Some(3.5));
        assert!(!cleared.is_gpu());

        let remarked = cleared.with_gpu(true);
        assert_eq!(remarked.meta.uniform(), Some(3.5));
        assert!(remarked.is_gpu());
    }
}
