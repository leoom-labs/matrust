//! Blocked faer square solve for n >= 64.
//! Expected solutions: tool/refs/linalg/dense_square_solve.py (NumPy linalg.solve).
use matrust::{Engine, Matrix};

const SINGULAR: &str = "Warning: Matrix is singular to working precision.";
const NONFINITE: &str = "Warning: Matrix is singular, close to singular or badly scaled. Results may be inaccurate. RCOND = NaN.";
/// Captured from the scalar triangular path on this matrix (n = 100, last
/// diagonal 1e-20). The blocked solve must keep that text.
const NEAR: &str = "Warning: Matrix is close to singular or badly scaled. Results may be inaccurate. RCOND = 1.000000e-20.";

fn xorshift64star(state: &mut u64) -> f64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    let mixed = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
    (mixed >> 11) as f64 / ((1u64 << 53) as f64)
}

fn fill(n: usize, k: usize, seed: u64, kind: &str) -> (Matrix, Matrix) {
    let mut state = seed;
    let mut a = vec![0.0; n * n];
    for j in 0..n {
        for i in 0..n {
            let value = xorshift64star(&mut state);
            let keep = match kind {
                "upper" => i <= j,
                "lower" => i >= j,
                _ => true,
            };
            if keep {
                a[j * n + i] = value;
            }
        }
        a[j * n + j] += n as f64;
    }
    let mut b = vec![0.0; n * k];
    for j in 0..k {
        for i in 0..n {
            b[j * n + i] = xorshift64star(&mut state);
        }
    }
    (
        Matrix::from_column_vec(n, n, a).unwrap(),
        Matrix::from_column_vec(n, k, b).unwrap(),
    )
}

fn column_sum(data: &[f64]) -> f64 {
    let mut sum = 0.0;
    for v in data {
        sum += *v;
    }
    sum
}

/// Largest singular value of an n-by-k matrix, k <= 3, from the Gram matrix.
fn thin_norm2(data: &[f64], rows: usize, cols: usize) -> f64 {
    assert!(cols <= 3);
    let mut g = [0.0; 9];
    for col_a in 0..cols {
        for col_b in 0..=col_a {
            let mut dot = 0.0;
            for i in 0..rows {
                dot += data[col_a * rows + i] * data[col_b * rows + i];
            }
            g[col_a * 3 + col_b] = dot;
            g[col_b * 3 + col_a] = dot;
        }
    }
    let mut v = [1.0, 0.0, 0.0];
    if cols > 1 {
        let scale = (cols as f64).sqrt();
        for vi in v.iter_mut().take(cols) {
            *vi = 1.0 / scale;
        }
    }
    for _ in 0..80 {
        let mut w = [0.0; 3];
        for i in 0..cols {
            for j in 0..cols {
                w[i] += g[i * 3 + j] * v[j];
            }
        }
        let mut nrm = 0.0;
        for wi in w.iter().take(cols) {
            nrm += wi * wi;
        }
        nrm = nrm.sqrt();
        if nrm == 0.0 {
            return 0.0;
        }
        for i in 0..cols {
            v[i] = w[i] / nrm;
        }
    }
    let mut rayleigh = 0.0;
    for i in 0..cols {
        let mut gv = 0.0;
        for j in 0..cols {
            gv += g[i * 3 + j] * v[j];
        }
        rayleigh += v[i] * gv;
    }
    rayleigh.max(0.0).sqrt()
}

fn residual(a: &[f64], x: &[f64], b: &[f64], n: usize, k: usize) -> Vec<f64> {
    let mut r = vec![0.0; n * k];
    for c in 0..k {
        for i in 0..n {
            let mut acc = 0.0;
            for j in 0..n {
                acc += a[j * n + i] * x[c * n + j];
            }
            r[c * n + i] = acc - b[c * n + i];
        }
    }
    r
}

fn solve_case(case: &serde_json::Value) -> (f64, f64) {
    let n = case["n"].as_u64().unwrap() as usize;
    let k = case["k"].as_u64().unwrap() as usize;
    let seed = case["seed"].as_u64().unwrap();
    let kind = case["kind"].as_str().unwrap();
    let (a, b) = fill(n, k, seed, kind);
    let sum = column_sum(a.data());
    let want_sum = case["sum_a"].as_f64().unwrap();
    assert!(
        sum == want_sum,
        "{kind} n={n}: generator sum {sum:.17e} != fixture {want_sum:.17e}"
    );
    let mut engine = Engine::default();
    engine.variables.insert("A".into(), a.clone());
    engine.variables.insert("B".into(), b.clone());
    let out = engine.execute("X=A\\B;").unwrap();
    assert!(out.output.is_empty(), "{kind} n={n}: {:?}", out.output);
    let x = engine.variables["X"].clone();
    assert_eq!((x.rows(), x.cols()), (n, k));
    let want: Vec<f64> = case["x"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let diff: Vec<f64> = x.data().iter().zip(&want).map(|(g, w)| g - w).collect();
    let rel = thin_norm2(&diff, n, k) / thin_norm2(&want, n, k);
    let r = residual(a.data(), x.data(), b.data(), n, k);
    let norm_a = case["norm2_a"].as_f64().unwrap();
    let backward = thin_norm2(&r, n, k) / (norm_a * thin_norm2(x.data(), n, k));
    (backward, rel)
}

#[test]
fn faer_square_solve_matches_numpy_and_residual() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/linalg/dense_square_solve.json")).unwrap();
    let mut measured = Vec::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let (backward, rel) = solve_case(case);
        assert!(backward <= 1e-14, "{name}: residual {backward:.3e}");
        assert!(rel <= 1e-11, "{name}: numpy relative {rel:.3e}");
        measured.push(format!("{name} residual {backward:.3e} numpy {rel:.3e}"));
    }
    // Printed once so the report can quote the measured errors.
    eprintln!("{}", measured.join("; "));
}

#[test]
fn faer_square_solve_inverse_residual() {
    let (a, _) = fill(200, 1, 200, "general");
    let mut engine = Engine::default();
    engine.variables.insert("A".into(), a.clone());
    let out = engine.execute("Y=inv(A);").unwrap();
    assert!(out.output.is_empty(), "{:?}", out.output);
    let y = engine.variables["Y"].clone();
    let eye = residual(a.data(), y.data(), &identity(200), 200, 200);
    // Frobenius form of norm(A*Y-I)/(norm(A)*norm(Y)). Y has 200 columns, so
    // the 2-norm helper used for the 3-column solves does not apply.
    let ratio = column_energy(&eye) / (column_energy(a.data()) * column_energy(y.data()));
    assert!(ratio <= 1e-14, "inv residual {ratio:.3e}");
    eprintln!("inv-200 residual {ratio:.3e}");
}

fn identity(n: usize) -> Vec<f64> {
    let mut e = vec![0.0; n * n];
    for i in 0..n {
        e[i * n + i] = 1.0;
    }
    e
}

fn column_energy(data: &[f64]) -> f64 {
    data.iter().map(|v| v * v).sum::<f64>().sqrt()
}

#[test]
fn faer_square_solve_singular_and_near_and_nan_keep_warnings() {
    let mut engine = Engine::default();
    let singular = engine
        .execute("A=eye(100); A(1,:)=1; A(2,:)=1; x=A\\ones(100,1);")
        .unwrap();
    assert_eq!(singular.output, [SINGULAR]);

    let near = engine
        .execute("A=eye(100); A(100,100)=1e-20; x=A\\ones(100,1);")
        .unwrap();
    assert_eq!(near.output, [NEAR]);
    let x = engine.variables["x"].data();
    assert!((x[99] - 1e20).abs() <= 1e-6 * 1e20, "x(end) {}", x[99]);
    assert!(x[..99].iter().all(|v| (*v - 1.0).abs() <= 1e-12));

    let nan = engine
        .execute("A=eye(80); A(1,2)=1; A(2,1)=NaN; x=A\\ones(80,1);")
        .unwrap();
    assert_eq!(nan.output, [NONFINITE]);
    let got = engine.variables["x"].data();
    // Same nalgebra substitution this input took before the faer branch:
    // a non-finite coefficient makes the whole solution non-finite NaN.
    assert_eq!(got.len(), 80);
    assert!(
        got.iter().all(|v| v.is_nan()),
        "NaN input produced {:?}",
        got.iter().take(8).collect::<Vec<_>>()
    );
}

/// Regression expectations captured from the pre-faer nalgebra path.
#[test]
fn faer_square_solve_zero_pivot_keeps_partial_nan_pattern() {
    let mut engine = Engine::default();
    let out = engine
        .execute("A=eye(100); A(1,:)=1; A(2,:)=1; x=A\\ones(100,1);")
        .unwrap();
    assert_eq!(out.output, [SINGULAR]);
    let x = &engine.variables["x"];
    assert_eq!((x.rows(), x.cols()), (100, 1));
    assert!(x.data()[..2].iter().all(|v| v.is_nan()));
    assert!(x.data()[2..].iter().all(|v| *v == 1.0));
}

#[test]
fn faer_square_solve_rounded_pivot_keeps_singular_warning_and_nan() {
    let mut engine = Engine::default();
    let out = engine
        .execute("A=ones(100)+eye(100); A(50,:)=A(49,:); x=A\\(1:100)';")
        .unwrap();
    assert_eq!(out.output, [SINGULAR]);
    let x = &engine.variables["x"];
    assert_eq!((x.rows(), x.cols()), (100, 1));
    assert!(x.data().iter().all(|v| v.is_nan()));
}

#[test]
fn faer_square_solve_magic_keeps_rcond_digits() {
    let mut engine = Engine::default();
    let out = engine.execute("A=magic(100); x=A\\ones(100,1);").unwrap();
    assert_eq!(
        out.output,
        [
            "Warning: Matrix is close to singular or badly scaled. Results may be inaccurate. RCOND = 2.722416e-34."
        ]
    );
}

#[test]
fn faer_square_solve_rounded_pivot_inverse_keeps_singular_warning_and_inf() {
    let mut engine = Engine::default();
    let out = engine
        .execute("A=ones(100)+eye(100); A(50,:)=A(49,:); Y=inv(A);")
        .unwrap();
    assert_eq!(out.output, [SINGULAR]);
    let y = &engine.variables["Y"];
    assert_eq!((y.rows(), y.cols()), (100, 100));
    assert!(y.data().iter().all(|v| *v == f64::INFINITY));
}

#[test]
fn faer_triangular_300_well_conditioned_upper_and_lower() {
    for (kind, seed) in [("upper", 3001u64), ("lower", 3002u64)] {
        let (a, b) = fill(300, 1, seed, kind);
        let mut engine = Engine::default();
        engine.variables.insert("A".into(), a.clone());
        engine.variables.insert("B".into(), b.clone());
        let out = engine.execute("X = A \\ B;").unwrap();
        assert!(out.output.is_empty(), "{kind} 300x300: {:?}", out.output);
        let x = &engine.variables["X"];
        assert_eq!((x.rows(), x.cols()), (300, 1));
        let r = residual(a.data(), x.data(), b.data(), 300, 1);
        let backward = column_energy(&r) / (column_energy(a.data()) * column_energy(x.data()));
        assert!(
            backward <= 1e-14,
            "{kind} 300x300 backward residual {backward:.3e}"
        );
    }
}

#[test]
fn faer_triangular_comparison_bound_explodes_but_well_conditioned() {
    // Classic Higham (sec. 8.3) example: T = triu(ones(100)) has M(T)^-1
    // exploding as 2^99 (~6.3e29) so the comparison-matrix bound warns and
    // Hager runs, yet T^-1 is unit upper bidiagonal with -1 superdiagonal
    // (||T^-1||_1 = 2, rcond = 1/200), so no warning is emitted.
    let mut engine = Engine::default();
    let out = engine
        .execute("A = triu(ones(100)); b = (1:100)'; x = A \\ b;")
        .unwrap();
    assert!(out.output.is_empty(), "triu(ones(100)): {:?}", out.output);
    let x = engine.variables["x"].data();
    assert_eq!(x.len(), 100);
    for (i, &xi) in x.iter().enumerate() {
        let want = if i < 99 { -1.0 } else { 100.0 };
        assert!((xi - want).abs() <= 1e-10, "x[{i}] = {xi} != {want}");
    }

    // Unit upper bidiagonal with -1 superdiagonal (n = 100): also well-conditioned.
    let out2 = engine
        .execute("A = eye(100) - diag(ones(99, 1), 1); b = ones(100, 1); x = A \\ b;")
        .unwrap();
    assert!(out2.output.is_empty(), "bidiagonal: {:?}", out2.output);
    let x2 = engine.variables["x"].data();
    for (i, &xi) in x2.iter().enumerate() {
        let want = (100 - i) as f64;
        assert!((xi - want).abs() <= 1e-10, "x2[{i}] = {xi} != {want}");
    }
}

#[test]
fn faer_triangular_ill_conditioned_still_warns() {
    for (label, expr) in [
        (
            "upper",
            "A = eye(100); A(1, 2) = 0.5; A(100, 100) = 1e-20; x = A \\ ones(100, 1);",
        ),
        (
            "lower",
            "A = eye(100); A(2, 1) = 0.5; A(100, 100) = 1e-20; x = A \\ ones(100, 1);",
        ),
    ] {
        let mut engine = Engine::default();
        let out = engine.execute(expr).unwrap();
        assert_eq!(out.output.len(), 1, "{label}: {:?}", out.output);
        assert!(
            out.output[0].starts_with(
                "Warning: Matrix is close to singular or badly scaled. Results may be inaccurate. RCOND = "
            ),
            "{label}: unexpected warning {:?}",
            out.output
        );
    }
}

#[test]
fn faer_triangular_tiny_scale_overflow_repro_keeps_warning_and_lastwarn() {
    let mut engine = Engine::default();
    let out = engine
        .execute(
            "A=eye(64)*1e-307; b=ones(64,1)*1e-307; lastwarn(''); x=A\\b; \
             [msg,id]=lastwarn; \
             ok_id=double(strcmp(id,'MATLAB:nearlySingularMatrix')); \
             ok_msg=double(strcmp(msg,'Matrix is close to singular or badly scaled. Results may be inaccurate. RCOND = 0.000000e+00.'));",
        )
        .unwrap();
    assert_eq!(
        out.output,
        [
            "Warning: Matrix is close to singular or badly scaled. Results may be inaccurate. RCOND = 0.000000e+00."
        ]
    );
    assert_eq!(engine.variables["ok_id"].data(), &[1.0]);
    assert_eq!(engine.variables["ok_msg"].data(), &[1.0]);
    let x = engine.variables["x"].data();
    assert_eq!(x.len(), 64);
    assert!(x.iter().all(|v| (*v - 1.0).abs() <= 1e-12));
}

#[test]
#[ignore = "timing benchmark for 2000x2000 triangular solve (bound skip vs Hager fallback)"]
fn faer_triangular_2000_timing_bound_vs_hager() {
    let n = 2000usize;
    let (a_fast, b) = fill(n, 1, 2000, "upper");
    let mut a_hager_data = vec![0.0; n * n];
    for j in 0..n {
        for i in 0..=j {
            a_hager_data[j * n + i] = 1.0;
        }
    }
    let a_hager = Matrix::from_column_vec(n, n, a_hager_data).unwrap();

    let time_solve = |a: &Matrix| -> f64 {
        let mut engine = Engine::default();
        engine.variables.insert("A".into(), a.clone());
        engine.variables.insert("b".into(), b.clone());
        // Warmup
        let out = engine.execute("x = A \\ b;").unwrap();
        assert!(out.output.is_empty(), "{:?}", out.output);
        let reps = 5;
        let t0 = std::time::Instant::now();
        for _ in 0..reps {
            let out = engine.execute("x = A \\ b;").unwrap();
            assert!(out.output.is_empty());
        }
        t0.elapsed().as_secs_f64() / (reps as f64)
    };

    let t_hager = time_solve(&a_hager);
    let t_bound = time_solve(&a_fast);
    eprintln!(
        "triangular 2000x2000 (1 rhs): hager_path={:.4}s ({:.2}ms), bound_skip={:.4}s ({:.2}ms), speedup={:.2}x",
        t_hager,
        t_hager * 1e3,
        t_bound,
        t_bound * 1e3,
        t_hager / t_bound
    );
}

/// Row permutation leaves the NumPy solution unchanged. Force pivots across
/// multiple columns and exercise a wide right-hand side.
#[test]
fn pivoted_lu_matches_numpy_with_one_and_many_rhs() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/linalg/dense_square_solve.json")).unwrap();
    let case = fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "general-600")
        .unwrap();
    let n = case["n"].as_u64().unwrap() as usize;
    let k = case["k"].as_u64().unwrap() as usize;
    let (a, b) = fill(
        n,
        k,
        case["seed"].as_u64().unwrap(),
        case["kind"].as_str().unwrap(),
    );
    let permuted = |source: &Matrix, columns: usize| {
        let mut result = Vec::with_capacity(n * columns);
        for col in 0..columns {
            let base = (col % source.cols()) * n;
            for row in 0..n {
                result.push(source.data()[base + (row * 137 + 317) % n]);
            }
        }
        Matrix::from_column_vec(n, columns, result).unwrap()
    };
    let a = permuted(&a, n);
    let expected: Vec<_> = case["x"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    for rhs in [1, 35] {
        let b = permuted(&b, rhs);
        pool.install(|| {
            let mut engine = Engine::default();
            engine.variables.insert("A".into(), a.clone());
            engine.variables.insert("B".into(), b.clone());
            let out = engine.execute(r"X=A\B;").unwrap();
            assert!(out.output.is_empty(), "{:?}", out.output);
            let x = &engine.variables["X"];
            assert_eq!((x.rows(), x.cols()), (n, rhs));
            for (got, want) in x.data().iter().zip(expected.iter().cycle()) {
                assert!((got - want).abs() < 1e-14, "{got} vs {want}");
            }
            assert!(
                residual(a.data(), x.data(), b.data(), n, rhs)
                    .into_iter()
                    .all(|v| v.abs() < 1e-13)
            );
        });
    }
}

#[test]
fn repeated_solve_rechecks_modified_inputs_warnings_and_output_budget() {
    let mut e = Engine::default();
    let out = e
        .execute(r"A=eye(96); A(1,2)=2; A(2,1)=1; b=ones(96,1); x=A\b;")
        .unwrap();
    assert!(out.output.is_empty());
    assert_eq!(&e.variables["x"].data()[..2], &[1., 0.]);
    let out = e.execute(r"B=[b 2*b]; x=A\B;").unwrap();
    assert!(out.output.is_empty());
    assert_eq!(&e.variables["x"].data()[96..98], &[2., 0.]);
    let mut limits = e.limits_active();
    limits.evaluation_units = Some(191);
    e.limits_set(limits);
    let error = e.execute(r"y=A\B;").unwrap_err();
    assert!(error.contains("evaluation budget"), "{error}");
    assert!(!e.variables.contains_key("y"));
    e.limits_set(Default::default());
    let original = e.variables["A"].data().as_ptr();
    let out = e.execute(r"A(1,2)=1; x=A\b;").unwrap();
    assert_eq!(e.variables["A"].data().as_ptr(), original);
    assert_eq!(out.output, [SINGULAR]);
    let out = e.execute(r"A(1,2)=NaN; x=A\b;").unwrap();
    assert_eq!(out.output, [NONFINITE]);
}

#[test]
fn solve_then_reshape_preserves_unique_writes_and_shared_aliases() {
    let mut e = Engine::default();
    e.execute(r"A=eye(96); A(1,2)=2; A(2,1)=1; b=ones(96,1); x=A\b;")
        .unwrap();
    let original = e.variables["A"].data().as_ptr();
    e.execute("A=reshape(A,1,96*96); A(1)=42;").unwrap();
    assert_eq!(e.variables["A"].data().as_ptr(), original);
    assert_eq!(e.variables["A"].data()[0], 42.);
    e.execute(r"A(1)=1; A=reshape(A,96,96); x=A\b; C=A; A=reshape(A,1,96*96); A(1)=42; y=C\b;")
        .unwrap();
    assert_eq!(e.variables["C"].data().as_ptr(), original);
    assert_eq!(e.variables["C"].data()[0], 1.);
    assert_eq!(e.variables["A"].data()[0], 42.);
    assert_eq!(e.variables["y"].data(), e.variables["x"].data());
}
