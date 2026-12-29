use matrust::Matrix;

#[test]
fn matrix_kernels_agree_with_compensated_reference_and_preserve_inputs() {
    let serial = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let parallel = rayon::ThreadPoolBuilder::new()
        .num_threads(8)
        .build()
        .unwrap();
    for (rows, inner, cols) in [
        (16, 16, 16),
        (64, 64, 64),
        (129, 257, 65),
        (257, 129, 511),
        (8192, 32, 64),
        (64, 512, 513),
        (8192, 16, 1),
    ] {
        let a = Matrix::from_column_vec(
            rows,
            inner,
            (0..rows * inner)
                .map(|i| ((i * 17 % 101) as f64 - 50.) / 51.)
                .collect(),
        )
        .unwrap();
        let b = Matrix::from_column_vec(
            inner,
            cols,
            (0..inner * cols)
                .map(|i| ((i * 31 % 97) as f64 - 48.) / 49.)
                .collect(),
        )
        .unwrap();
        let a_snapshot = a.data().to_vec();
        let b_snapshot = b.data().to_vec();
        let alias = a.clone();
        let one = serial.install(|| a.mul(&b)).unwrap();
        let eight = parallel.install(|| a.mul(&b)).unwrap();
        assert_eq!((eight.rows(), eight.cols()), (rows, cols));
        for (&x, &y) in one.data().iter().zip(eight.data()) {
            assert!((x - y).abs() <= 32. * f64::EPSILON * inner as f64);
        }
        for sample in 0..32 {
            let row = sample * 257 % rows;
            let col = sample * 131 % cols;
            let mut sum = 0.;
            let mut compensation = 0.;
            let mut magnitude = 0.;
            for k in 0..inner {
                let term = a.get(row, k) * b.get(k, col);
                magnitude += term.abs();
                let corrected = term - compensation;
                let next = sum + corrected;
                compensation = (next - sum) - corrected;
                sum = next;
            }
            let tolerance = 32. * f64::EPSILON * magnitude.max(1.);
            assert!(
                (eight.get(row, col) - sum).abs() <= tolerance,
                "{rows}x{inner}x{cols}: ({row},{col})"
            );
        }
        assert_eq!(a.data(), a_snapshot);
        assert_eq!(b.data(), b_snapshot);
        assert_eq!(a.data().as_ptr(), alias.data().as_ptr());
        assert_ne!(a.data().as_ptr(), eight.data().as_ptr());
    }
}

#[test]
fn matrix_kernels_preserve_nonfinite_propagation_empty_shapes_and_bounds() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(8)
        .build()
        .unwrap();
    pool.install(|| {
        let zeros = Matrix::filled(256, 256, 0.).unwrap();
        let infinity = Matrix::filled(256, 256, f64::INFINITY).unwrap();
        assert!(
            zeros
                .mul(&infinity)
                .unwrap()
                .data()
                .iter()
                .all(|x| x.is_nan())
        );
        let identity = Matrix::identity(256, 256).unwrap();
        let contaminated = identity.with_value(3, 7, f64::NAN).unwrap();
        let result = contaminated.mul(&identity).unwrap();
        for row in 0..256 {
            for col in 0..256 {
                if row == 3 {
                    assert!(result.get(row, col).is_nan());
                } else {
                    assert_eq!(result.get(row, col), if row == col { 1. } else { 0. });
                }
            }
        }
        for (rows, inner, cols) in [(0, 17, 3), (3, 0, 7), (3, 17, 0)] {
            let result = Matrix::filled(rows, inner, 1.)
                .unwrap()
                .mul(&Matrix::filled(inner, cols, 2.).unwrap())
                .unwrap();
            assert_eq!((result.rows(), result.cols()), (rows, cols));
            assert!(result.data().iter().all(|&x| x == 0.));
        }
        // 65536*769 = 50,397,184 elements, just above the 48 Mi cap. The
        // factors stay small; the product is refused before allocation.
        assert!(
            Matrix::filled(65536, 1, 1.)
                .unwrap()
                .mul(&Matrix::filled(1, 769, 1.).unwrap())
                .is_err()
        );
        assert!(
            Matrix::filled(2, 3, 1.)
                .unwrap()
                .mul(&Matrix::filled(2, 4, 1.).unwrap())
                .is_err()
        );
    });
}

#[test]
fn dense_products_write_every_entry_with_narrow_and_partial_tiles() {
    // Each dot product has k identical integer terms. Check the whole output
    // independently of GEMM, including the last rows and columns of every tile.
    for workers in [1, 8] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        for (m, k, n) in [
            (2, 2048, 64),
            (64, 2048, 2),
            (64, 64, 64),
            (450, 448, 569),
            (481, 513, 504),
            (514, 513, 577),
        ] {
            let a = Matrix::from_column_vec(m, k, (0..m * k).map(|i| (i % m + 1) as f64).collect())
                .unwrap();
            let b =
                Matrix::from_column_vec(k, n, (0..k * n).map(|i| -((i / k + 1) as f64)).collect())
                    .unwrap();
            let c = pool.install(|| a.mul(&b)).unwrap();
            assert_eq!((c.rows(), c.cols()), (m, n));
            for (i, &value) in c.data().iter().enumerate() {
                let expected = -(((i % m + 1) * k * (i / m + 1)) as f64);
                assert_eq!(value, expected, "{workers} workers, {m}×{k}×{n}, index {i}");
            }
        }
    }
}

#[test]
fn tiled_products_preserve_partial_tiles_and_nonfinite_rows() {
    let serial = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let parallel = rayon::ThreadPoolBuilder::new()
        .num_threads(8)
        .build()
        .unwrap();
    for (m, k, n) in [
        (448, 448, 448),
        (500, 500, 500),
        (511, 513, 480),
        (500, 513, 512),
        (640, 640, 640),
    ] {
        let a = Matrix::from_column_vec(m, k, (0..m * k).map(|i| (i % 119) as f64 - 60.).collect())
            .unwrap();
        let b = Matrix::from_column_vec(
            k,
            n,
            (0..k * n)
                .map(|i| ((i * 97) % 221) as f64 / 16. - 7.)
                .collect(),
        )
        .unwrap();
        let expected = serial.install(|| a.mul(&b)).unwrap();
        let actual = parallel.install(|| a.mul(&b)).unwrap();
        assert_eq!(actual.data(), expected.data());
        for (row, col) in [(0, 0), (31, 167), (32, 168), (m - 1, n - 1), (m - 3, 336)] {
            let sum = (0..k).map(|i| a.get(row, i) * b.get(i, col)).sum::<f64>();
            assert_eq!(actual.get(row, col), sum);
        }
    }
    let a = Matrix::identity(500, 500)
        .unwrap()
        .with_value(499, 7, f64::NAN)
        .unwrap();
    let b = Matrix::filled(500, 500, 1.).unwrap();
    let result = parallel.install(|| a.mul(&b)).unwrap();
    for col in result.data().as_chunks::<500>().0 {
        assert!(col[499].is_nan());
        assert!(col[..499].iter().all(|&x| x == 1.));
    }
}
