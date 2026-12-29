//! Narrow checked adapter to the runtime-dispatched f64 GEMM backend.
use super::Matrix;
use nalgebra::{DMatrix, DMatrixViewMut, Dyn, UninitMatrix};
use std::mem::MaybeUninit;

type Output<'a> = DMatrixViewMut<'a, MaybeUninit<f64>>;

pub(super) fn multiply(a: &Matrix, b: &Matrix, workers: usize) -> DMatrix<f64> {
    assert_eq!(a.cols(), b.rows());
    assert!(a.rows() > 1 && b.cols() > 1 && a.cols() >= 64);
    assert!(workers > 0);
    // The caller has checked the output size. Keep the storage uninitialized
    // until GEMM has overwritten every entry, including partial edge tiles.
    let mut result = UninitMatrix::<f64, _, _>::uninit(Dyn(a.rows()), Dyn(b.cols()));
    let out = result.view_mut((0, 0), (a.rows(), b.cols()));
    // On the i7-12700KF, splitting both axes lets the current pool balance
    // medium products better than one job per worker. Keep each dot product
    // in one kernel call. No packing or thread pools of our own.
    // Use a narrower panel around 512 columns to avoid leaving a tail
    // small enough to change the backend's inner blocking.
    let panel = if (505..=568).contains(&b.cols()) {
        128
    } else {
        168
    };
    if cfg!(target_arch = "x86_64")
        && (8..=20).contains(&workers)
        && [a.rows(), a.cols(), b.cols()].iter().all(|n| (448..=640).contains(n))
        // Avoid GEMV and the backend's different inner blocking for tiny tails.
        && a.rows() % 32 != 1
        && !(1..=64).contains(&(b.cols() % panel))
    {
        multiply_panels(a, b.data(), out, panel);
    } else {
        kernel(a, 0, b.data(), out, workers);
    }
    // SAFETY: each split partitions the entire view without gaps. Every leaf
    // overwrites its view with read_dst=false, and all jobs have joined. If
    // any job panics the allocation drops as MaybeUninit instead.
    unsafe { result.assume_init() }
}

fn multiply_panels(a: &Matrix, b: &[f64], mut out: Output<'_>, panel: usize) {
    let cols = out.ncols();
    if cols <= panel {
        multiply_rows(a, 0, b, out);
        return;
    }
    let cut = (cols.div_ceil(panel) / 2) * panel;
    let (left, right) = out.columns_range_pair_mut(0..cut, cut..cols);
    let (b_left, b_right) = b.split_at(cut * a.cols());
    rayon::join(
        || multiply_panels(a, b_left, left, panel),
        || multiply_panels(a, b_right, right, panel),
    );
}

fn multiply_rows(a: &Matrix, row: usize, b: &[f64], mut out: Output<'_>) {
    const ROWS: usize = 32;
    let height = out.nrows();
    if height <= ROWS {
        kernel(a, row, b, out, 1);
        return;
    }
    let cut = (height.div_ceil(ROWS) / 2) * ROWS;
    let (top, bottom) = out.rows_range_pair_mut(0..cut, cut..height);
    rayon::join(
        || multiply_rows(a, row, b, top),
        || multiply_rows(a, row + cut, b, bottom),
    );
}

fn kernel(a: &Matrix, row: usize, b: &[f64], mut out: Output<'_>, workers: usize) {
    let (m, n) = out.shape();
    let k = a.cols();
    assert!(row + m <= a.rows());
    assert_eq!(b.len(), k * n);
    let (rs, cs) = out.strides();
    let parallel = if workers > 1 {
        gemm::Parallelism::Rayon(workers)
    } else {
        gemm::Parallelism::None
    };
    // SAFETY: the checks above bound the selected rows of every column of
    // A and the full contiguous B panel. The disjoint mutable output view
    // supplies its own dimensions and strides, including for partial tiles.
    // All dimensions are bounded by MAX_ELEMENTS and fit isize. GEMM finishes
    // all work before returning and the inputs remain live and immutable.
    // MaybeUninit<f64> has the layout of f64. With read_dst=false and
    // alpha=0 GEMM initializes the full m x n tile without reading it first.
    unsafe {
        gemm::gemm(
            m,
            n,
            k,
            out.as_mut_ptr().cast::<f64>(),
            cs as isize,
            rs as isize,
            false,
            a.data()[row..].as_ptr(),
            a.rows() as isize,
            1,
            b.as_ptr(),
            k as isize,
            1,
            0.,
            1.,
            false,
            false,
            false,
            parallel,
        );
    }
}
