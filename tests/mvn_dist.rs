//! Correctness and API tests for `mvnpdf` and `mvncdf`.
//!
//! Reference values generated with SciPy (except the mpmath trivariate orthant below) via:
//! ```sh
//! ./tool/ref-python.sh -c "
//! import numpy as np
//! from scipy.stats import multivariate_normal as mvn
//! print(mvn.pdf([0.5, -0.5], mean=[0, 0], cov=[[1, 0], [0, 1]]))
//! print(mvn.pdf([1.2, -0.7], mean=[0.5, 0.25], cov=[[2.0, 0.6], [0.6, 1.5]]))
//! print(mvn.pdf([0.3, -1.1, 2.0], mean=[1.0, -0.5, 0.2], cov=[[2.0, 0.5, -0.3], [0.5, 1.5, 0.4], [-0.3, 0.4, 3.0]]))
//! print(mvn.pdf([0.2, -0.8, 1.4], mean=[-0.5, 0.5, 0.0], cov=np.diag([1.5, 2.5, 0.5])))
//! print(mvn.pdf([[0.0, 0.0], [1.0, -1.0]], mean=[0.2, -0.3], cov=[[1.2, -0.4], [-0.4, 0.8]]))
//! for r in [-0.9, 0.0, 0.5, 0.99]:
//!     print(r, mvn.cdf([0.7, -0.4], mean=[0, 0], cov=[[1, r], [r, 1]], abseps=1e-12, releps=1e-12))
//! print(mvn.cdf([0.3, -0.2], mean=[0, 0], cov=[[1, -0.99], [-0.99, 1]], abseps=1e-12, releps=1e-12))
//! print(mvn.cdf([0.8, 0.8], mean=[0, 0], cov=[[2.2, 1.5], [1.5, 3.8]], abseps=1e-12, releps=1e-12))
//! print(mvn.cdf([-1.2, -1.2], mean=[0, 0], cov=[[1.4, 0.4], [0.4, 1.4]], abseps=1e-12, releps=1e-12))
//! print(mvn.cdf([1.2, 0.8], mean=[0.2, -0.3], cov=[[2.0, 0.9], [0.9, 1.5]], lower_limit=[-1.0, -0.5], abseps=1e-12, releps=1e-12))
//! print(mvn.cdf([1.5, 0.8, 1.2], mean=[0.2, -0.1, 0.3], cov=[[2.0, 1.2, 0.7], [1.2, 1.5, 0.9], [0.7, 0.9, 1.8]], lower_limit=[-0.8, -1.2, -0.5], abseps=1e-12, releps=1e-12))
//! R5 = [[0.6**abs(i-j) for j in range(5)] for i in range(5)]
//! print(mvn.cdf([0.5, 1.0, 0.2, -0.3, 0.8], mean=[0]*5, cov=R5, maxpts=5000000, abseps=1e-7, releps=1e-7))
//! print(mvn.cdf([1.0, 1.2, 0.8, 0.5, 1.5], mean=[0]*5, cov=R5, lower_limit=[-1.0, -0.8, -1.2, -1.5, -0.5], maxpts=5000000, abseps=1e-7, releps=1e-7))
//! "
//! ```
//!
//! Trivariate orthant reference (0.2454660149471797481), generated with mpmath:
//! ```sh
//! ./tool/ref-python.sh - <<'PY'
//! from mpmath import mp, mpf, sqrt, quad, ncdf, npdf, inf
//! mp.dps = 25
//! h = [mpf('0.5'), mpf('1.0'), mpf('-0.2')]
//! r12, r13, r23 = mpf('0.5'), mpf('-0.3'), mpf('0.4')
//! s2, s3 = sqrt(1-r12**2), sqrt(1-r13**2)
//! rho = (r23-r12*r13)/(s2*s3)
//! def bvn(x, y):
//!     return quad(lambda t: npdf(t)*ncdf((y-rho*t)/sqrt(1-rho**2)), [-inf, x])
//! print(quad(lambda z: npdf(z)*bvn((h[1]-r12*z)/s2, (h[2]-r13*z)/s3), [-inf, 0, h[0]]))
//! PY
//! ```

use matrust::{Array, Engine};

fn eval_scalar(engine: &mut Engine, expr: &str) -> f64 {
    engine
        .execute(&format!("r__ = {expr};"))
        .unwrap_or_else(|e| panic!("{expr}: {e}"));
    match engine.workspace().get("r__").expect("r__") {
        Array::Numeric(m) => m.as_scalar().unwrap(),
        other => panic!("expected scalar numeric for {expr}, got {}", other.class()),
    }
}

fn eval_vec(engine: &mut Engine, expr: &str) -> (usize, usize, Vec<f64>) {
    engine
        .execute(&format!("r__ = {expr};"))
        .unwrap_or_else(|e| panic!("{expr}: {e}"));
    match engine.workspace().get("r__").expect("r__") {
        Array::Numeric(m) => (m.rows(), m.cols(), m.data().to_vec()),
        other => panic!("expected numeric for {expr}, got {}", other.class()),
    }
}

fn eval_err(engine: &mut Engine, expr: &str) -> String {
    engine.execute(expr).unwrap_err().to_string()
}

fn assert_rel_close(got: f64, expected: f64, rel_tol: f64, label: &str) {
    let abs_err = (got - expected).abs();
    let rel_err = abs_err / expected.abs().max(1e-30);
    assert!(
        rel_err <= rel_tol,
        "{label}: got={got:.16e}, expected={expected:.16e}, rel_err={rel_err:.3e} > {rel_tol:.3e}"
    );
}

#[test]
fn mvnpdf_matches_scipy_reference() {
    let mut e = Engine::default();

    // Case 1: standard 2D (default mu and Sigma)
    let got1 = eval_scalar(&mut e, "mvnpdf([0.5 -0.5])");
    assert_rel_close(got1, 0.123_949_994_309_652_98, 1e-13, "mvnpdf standard 2D");

    // Case 2: correlated 2D with non-zero mean
    let got2 = eval_scalar(&mut e, "mvnpdf([1.2 -0.7], [0.5 0.25], [2.0 0.6; 0.6 1.5])");
    assert_rel_close(
        got2,
        0.052_054_527_986_660_02,
        1e-13,
        "mvnpdf correlated 2D",
    );

    // Case 3: correlated 3D
    let got3 = eval_scalar(
        &mut e,
        "mvnpdf([0.3 -1.1 2.0], [1.0 -0.5 0.2], [2.0 0.5 -0.3; 0.5 1.5 0.4; -0.3 0.4 3.0])",
    );
    assert_rel_close(
        got3,
        0.010_340_143_100_871_892,
        1e-13,
        "mvnpdf correlated 3D",
    );

    // Case 4: diagonal-variance row vector Sigma form (1 x d)
    let got4 = eval_scalar(
        &mut e,
        "mvnpdf([0.2 -0.8 1.4], [-0.5 0.5 0.0], [1.5 2.5 0.5])",
    );
    assert_rel_close(got4, 0.003_956_271_401_049_05, 1e-13, "mvnpdf diag row");

    // Case 5: multi-row X returns n x 1 column vector
    let (rows, cols, vals) = eval_vec(
        &mut e,
        "mvnpdf([0 0; 1 -1], [0.2 -0.3], [1.2 -0.4; -0.4 0.8])",
    );
    assert_eq!((rows, cols), (2, 1));
    assert_rel_close(
        vals[0],
        0.167_997_649_499_318_28,
        1e-13,
        "mvnpdf multi row 0",
    );
    assert_rel_close(
        vals[1],
        0.118_385_942_702_908_56,
        1e-13,
        "mvnpdf multi row 1",
    );
}

#[test]
fn mvncdf_bivariate_matches_scipy_reference() {
    let mut e = Engine::default();

    let cases = [
        (-0.9, 0.125_858_533_858_800_64),
        (0.0, 0.261_202_844_513_044_1),
        (0.5, 0.314_998_796_139_427_94),
        (0.99, 0.344_578_258_389_675_8),
    ];
    for (rho, expected) in cases {
        let got = eval_scalar(
            &mut e,
            &format!("mvncdf([0.7 -0.4], [0 0], [1 {rho}; {rho} 1])"),
        );
        assert_rel_close(got, expected, 1e-10, &format!("bvn rho={rho}"));
    }

    // Extreme negative correlation near -1
    let got_neg99 = eval_scalar(&mut e, "mvncdf([0.3 -0.2], [0 0], [1 -0.99; -0.99 1])");
    assert_rel_close(got_neg99, 0.046_381_484_824_384_68, 1e-10, "bvn rho=-0.99");

    // gpstuff lik_binomial.m:344-351 form
    e.execute("Ef = 0.8; Varf = 1.5; c1S = 0.7; c2S = 2.3;")
        .unwrap();
    let got_lb1 = eval_scalar(
        &mut e,
        "mvncdf([Ef Ef], [0 0], [Varf+c1S Varf; Varf Varf+c2S])",
    );
    assert_rel_close(got_lb1, 0.536_927_178_619_393_4, 1e-10, "lik_binomial 1");

    e.execute("Ef = -1.2; Varf = 0.4; c1S = 1.0;").unwrap();
    let got_lb2 = eval_scalar(
        &mut e,
        "mvncdf([Ef Ef], [0 0], [Varf+c1S Varf; Varf Varf+c1S])",
    );
    assert_rel_close(got_lb2, 0.042_817_241_497_700_276, 1e-10, "lik_binomial 2");

    // XL/XU bivariate rectangle form
    let got_rect = eval_scalar(
        &mut e,
        "mvncdf([-1.0 -0.5], [1.2 0.8], [0.2 -0.3], [2.0 0.9; 0.9 1.5])",
    );
    assert_rel_close(got_rect, 0.232_312_125_065_871_26, 1e-10, "bvn XL/XU rect");
}

#[test]
fn mvncdf_trivariate_matches_mpmath_and_scipy_references() {
    let mut e = Engine::default();

    // Case 1: trivariate lower orthant
    let got1 = eval_scalar(
        &mut e,
        "mvncdf([0.5 1.0 -0.2], [0 0 0], [1.0 0.5 -0.3; 0.5 1.0 0.4; -0.3 0.4 1.0])",
    );
    assert_rel_close(got1, 0.245_466_014_947_179_75, 1e-12, "tvn orthant");

    // Case 2: trivariate XL/XU rectangle with general covariance and mean
    let got2 = eval_scalar(
        &mut e,
        "mvncdf([-0.8 -1.2 -0.5], [1.5 0.8 1.2], [0.2 -0.1 0.3], [2.0 1.2 0.7; 1.2 1.5 0.9; 0.7 0.9 1.8])",
    );
    assert_rel_close(got2, 0.214_066_197_896_645_2, 1e-8, "tvn XL/XU rect");
}

#[test]
fn mvncdf_5d_qmc_deterministic_and_accurate() {
    let mut e = Engine::default();
    e.execute(
        "R5 = [1 0.6 0.36 0.216 0.1296; \
               0.6 1 0.6 0.36 0.216; \
               0.36 0.6 1 0.6 0.36; \
               0.216 0.36 0.6 1 0.6; \
               0.1296 0.216 0.36 0.6 1];",
    )
    .unwrap();

    // 5D orthant with 2 outputs [p, err]
    e.execute("rng(1); [p1, err1] = mvncdf([0.5 1.0 0.2 -0.3 0.8], zeros(1,5), R5);")
        .unwrap();
    let p1 = eval_scalar(&mut e, "p1");
    let err1 = eval_scalar(&mut e, "err1");
    assert!(
        (p1 - 0.235_002_125_273_195_03).abs() <= 1e-4,
        "5D orthant: got={p1}, err={err1}"
    );
    assert!(
        err1 <= 1e-4,
        "5D error estimate {err1} exceeded default TolFun"
    );

    // Fixed seed: changing rng() must not change output
    e.execute("rng(42); [p2, err2] = mvncdf([0.5 1.0 0.2 -0.3 0.8], zeros(1,5), R5);")
        .unwrap();
    assert_eq!(p1, eval_scalar(&mut e, "p2"));
    assert_eq!(err1, eval_scalar(&mut e, "err2"));

    // 5D XL/XU rectangle with statset options
    e.execute(
        "opts = statset('TolFun', 1e-4, 'MaxFunEvals', 1000000); \
         [pr, er] = mvncdf([-1.0 -0.8 -1.2 -1.5 -0.5], [1.0 1.2 0.8 0.5 1.5], zeros(1,5), R5, opts);",
    )
    .unwrap();
    let pr = eval_scalar(&mut e, "pr");
    let er = eval_scalar(&mut e, "er");
    assert!(
        (pr - 0.157_395_408_266_914_5).abs() <= 1e-4,
        "5D rect: got={pr}, err={er}"
    );
}

#[test]
fn mvncdf_1d_and_multirow_and_errors() {
    let mut e = Engine::default();

    // d = 1 matches normcdf
    let p1d = eval_scalar(&mut e, "mvncdf(1.25, 0.5, 4.0)");
    let n1d = eval_scalar(&mut e, "normcdf(1.25, 0.5, 2.0)");
    assert_rel_close(p1d, n1d, 1e-14, "mvncdf 1D vs normcdf");

    // Multi-row X returns n x 1
    let (r, c, vals) = eval_vec(&mut e, "mvncdf([0 0; 1 1], [0 0], [1 0.5; 0.5 1])");
    assert_eq!((r, c), (2, 1));
    assert!(vals[1] > vals[0]);

    // Non-SPD Sigma errors match published reference text
    let expected_msg = "SIGMA must be a square, symmetric, positive definite matrix.";
    for expr in [
        "mvnpdf([0 0], [0 0], [1 2; 0 1])",
        "mvnpdf([0 0], [0 0], [1 2; 2 1])",
        "mvnpdf([0 0], [0 0], [1 1; 1 1])",
        "mvncdf([0 0], [0 0], [1 2; 0 1])",
        "mvncdf([0 0], [0 0], [1 2; 2 1])",
        "mvncdf([0 0], [0 0], [1 1; 1 1])",
    ] {
        let msg = eval_err(&mut e, expr);
        assert!(
            msg.contains(expected_msg),
            "expected '{expected_msg}' in error for `{expr}`, got: {msg}"
        );
    }

    // Dimension > 25 rejected for mvncdf
    let msg26 = eval_err(&mut e, "mvncdf(zeros(1, 26))");
    assert!(
        msg26.contains("25"),
        "expected dim limit error, got: {msg26}"
    );
}

#[test]
fn mvn_reference_argument_and_extreme_regressions() {
    let mut e = Engine::default();
    // Reference: independent standard normal probabilities and densities.
    assert_rel_close(
        eval_scalar(&mut e, "mvncdf([0.5 0.5],[1 1])"),
        0.095_195_412_803_089_85,
        1e-13,
        "two arguments",
    );
    assert_eq!(eval_vec(&mut e, "mvncdf(zeros(0,2),[1 1])"), (0, 1, vec![]));
    assert_eq!(
        eval_vec(&mut e, "mvncdf(zeros(0,2),zeros(0,2),[0 0],eye(2))"),
        (0, 1, vec![])
    );
    for expr in [
        "mvncdf(zeros(0,2),[1 1], [0 0],eye(2))",
        "mvncdf([1 1],zeros(0,2),[0 0],eye(2))",
    ] {
        assert!(!eval_err(&mut e, expr).is_empty());
    }
    // Independent rectangle probability: (Phi(1) - Phi(-1))^2.
    for (expr, expected) in [
        ("mvncdf([0 0],struct())", 0.25),
        ("mvncdf([0 0],[0 0],struct())", 0.25),
        ("mvncdf([0 0],[0 0],eye(2),struct())", 0.25),
        (
            "mvncdf([-1 -1],[1 1],[0 0],eye(2),struct())",
            0.466_064_942_674_392_2,
        ),
        (
            "mvncdf([-1 -1],[1 1],[0 0],eye(2),[])",
            0.466_064_942_674_392_2,
        ),
        (
            "mvncdf([-1;-1],[1;1],[0;0],eye(2))",
            0.466_064_942_674_392_2,
        ),
        ("mvncdf([-1;-1],[1;1],[0;0],[1 1])", 0.466_064_942_674_392_2),
        ("mvncdf([-1;-1],[1;1],[],[])", 0.466_064_942_674_392_2),
        (
            "mvncdf([-1;-1],[1;1],[0;0],eye(2),[])",
            0.466_064_942_674_392_2,
        ),
        (
            "mvncdf([-1;-1],[1;1],[0;0],eye(2),struct())",
            0.466_064_942_674_392_2,
        ),
    ] {
        assert_rel_close(eval_scalar(&mut e, expr), expected, 1e-13, expr);
    }
    for expr in [
        "mvnpdf([1;2])",
        "mvnpdf([1;2],[0;0],eye(2))",
        "mvnpdf([1;2],[0;0],[1 1])",
    ] {
        assert_rel_close(
            eval_scalar(&mut e, expr),
            0.013_064_233_284_684_921,
            1e-13,
            expr,
        );
    }
    for expr in [
        "mvncdf([0.5;1])",
        "mvncdf([0.5;1],[0;0],eye(2))",
        "mvncdf([0.5;1],[0;0],[1 1])",
    ] {
        assert_rel_close(
            eval_scalar(&mut e, expr),
            0.581_758_308_896_514_3,
            1e-13,
            expr,
        );
    }
    // With the first bound effectively infinite: 1/4 + asin(0.3)/(2*pi).
    assert_rel_close(
        eval_scalar(
            &mut e,
            "mvncdf([1e200 0 0],[0 0 0],[1 .5 .2;.5 1 .3;.2 .3 1])",
        ),
        0.298_493_342_010_339_17,
        1e-13,
        "huge partial tvn",
    );
    assert_rel_close(
        eval_scalar(&mut e, "mvncdf([1e200 1e200],[0 0],[1 .5;.5 1])"),
        1.0,
        1e-15,
        "huge bvn",
    );
    assert_rel_close(
        eval_scalar(
            &mut e,
            "mvncdf([-1e200 -1e200 -1e200],[1e200 1e200 1e200],[0 0 0],[1 .5 .2;.5 1 .3;.2 .3 1])",
        ),
        1.0,
        1e-15,
        "huge tvn",
    );
}

#[test]
fn mvnrnd_shapes_reproducibility_moments_and_errors() {
    let mut e = Engine::default();

    // Exact match with MU + randn(n, d) * chol(SIGMA) for a fixed rng seed (SPD case).
    e.execute(
        "mu = [1.5 -2.0 0.5]; \
         S = [2.0 0.6 -0.3; 0.6 1.5 0.4; -0.3 0.4 3.0]; \
         rng(42); [R1, T1] = mvnrnd(mu, S, 8); \
         rng(42); Z = randn(8, 3); R2 = mu + Z * chol(S); \
         err_match = max(max(abs(R1 - R2))); \
         err_T = max(max(abs(T1' * T1 - S)));",
    )
    .unwrap();
    assert!(eval_scalar(&mut e, "err_match") < 1e-14);
    assert!(eval_scalar(&mut e, "err_T") < 1e-13);

    // Shapes: 1-by-d, d-by-1 column mean (surrogate_sls pattern), n-by-d, and d-by-d-by-n 3-D SIGMA.
    e.execute(
        "rng(7); r_row = mvnrnd([1 2], eye(2)); \
         rng(7); r_col = mvnrnd([1; 2], eye(2)); \
         r_mat = mvnrnd([1 2; 3 4; 5 6], eye(2)); \
         S3 = cat(3, [1 0; 0 1], [4 0; 0 9]); \
         r_3d = mvnrnd([10 -10], S3); \
         r_diag = mvnrnd([1 2 3], [0 4 9], 5);",
    )
    .unwrap();
    assert_eq!(eval_scalar(&mut e, "max(abs(r_row - r_col))"), 0.0);
    assert_eq!(eval_scalar(&mut e, "size(r_row, 1)"), 1.0);
    assert_eq!(eval_scalar(&mut e, "size(r_row, 2)"), 2.0);
    assert_eq!(eval_scalar(&mut e, "size(r_mat, 1)"), 3.0);
    assert_eq!(eval_scalar(&mut e, "size(r_mat, 2)"), 2.0);
    assert_eq!(eval_scalar(&mut e, "size(r_3d, 1)"), 2.0);
    assert_eq!(eval_scalar(&mut e, "size(r_3d, 2)"), 2.0);
    assert_eq!(eval_scalar(&mut e, "size(r_diag, 1)"), 5.0);
    assert_eq!(eval_scalar(&mut e, "max(abs(r_diag(:, 1) - 1))"), 0.0);

    // PSD rank-deficient fallback via eig: rank-1 covariance [1 1; 1 1] -> both columns equal.
    e.execute(
        "rng(123); [Rpsd, Tpsd] = mvnrnd([3 -1], [1 1; 1 1], 50); \
         psd_factor_err = max(max(abs(Tpsd' * Tpsd - [1 1; 1 1]))); \
         psd_diff = max(abs((Rpsd(:,1) - 3) - (Rpsd(:,2) + 1)));",
    )
    .unwrap();
    assert!(eval_scalar(&mut e, "psd_factor_err") < 1e-13);
    assert!(eval_scalar(&mut e, "psd_diff") < 1e-13);

    // Sample mean and sample covariance at N = 1e5 within 4 standard errors.
    e.execute(
        "rng(2026); \
         mu = [1.5 -0.5 2.0]; \
         S = [2.0 0.6 -0.3; 0.6 1.5 0.4; -0.3 0.4 3.0]; \
         X = mvnrnd(mu, S, 100000); \
         m_err = max(abs(mean(X, 1) - mu)); \
         c_err = max(max(abs(cov(X) - S)));",
    )
    .unwrap();
    assert!(
        eval_scalar(&mut e, "m_err") < 0.03,
        "sample mean error too large"
    );
    assert!(
        eval_scalar(&mut e, "c_err") < 0.05,
        "sample cov error too large"
    );

    // Errors: non-symmetric, non-PSD (negative eigenvalue), bad dimensions, bad N.
    for bad in [
        "mvnrnd([0 0], [1 2; 0 1])",
        "mvnrnd([0 0], [1 2; 2 1])",
        "mvnrnd([0 0], [1 0; 0 -0.1])",
        "mvnrnd([0 0 0], eye(2))",
        "mvnrnd([0 0], eye(2), -1)",
        "mvnrnd([0 0], eye(2), 1.5)",
    ] {
        assert!(e.execute(bad).is_err(), "expected error for: {bad}");
    }
}

#[test]
fn mvnrnd_zero_dimensions_do_not_panic() {
    let mut e = Engine::default();
    assert_eq!(
        eval_vec(&mut e, "mvnrnd(zeros(1,0),zeros(0,0))"),
        (1, 0, vec![])
    );
    e.execute("[R, T] = mvnrnd(zeros(1,0),zeros(0,0),3);")
        .unwrap();
    assert_eq!(eval_vec(&mut e, "R"), (3, 0, vec![]));
    assert_eq!(eval_vec(&mut e, "T"), (0, 0, vec![]));
}

#[test]
fn mvnrnd_factor_workspace_limit() {
    let mut e = Engine::default();
    let err = eval_err(&mut e, "mvnrnd(zeros(1,30000),ones(1,30000),0)");
    assert!(err.contains("limit") || err.contains("budget"), "{err}");
}

#[test]
fn mvnrnd_ill_conditioned_positive_definite_uses_cholesky() {
    let mut e = Engine::default();
    // Closed-form Cholesky of diag([1, 1e-20]) is diag([1, 1e-10]).
    e.execute(
        "rng(42); a = mvnrnd(0*[1 1], diag([1 1e-20]), 3); \
               rng(42); b = randn(3,2)*diag([1 1e-10]);",
    )
    .unwrap();
    let (_, _, a) = eval_vec(&mut e, "a");
    let (_, _, b) = eval_vec(&mut e, "b");
    assert_eq!(a, b);
}

#[test]
fn mvnrnd_rejects_oversized_output_before_sampling() {
    // Desktop/CLI limits: the memory budget alone would admit 6e7 doubles.
    let mut e = Engine::with_limits(matrust::engine::Limits::local());
    let err = eval_err(&mut e, "mvnrnd(zeros(1,10),eye(10),6e6)");
    assert!(
        err.contains("Matrix exceeds the 50331648-element limit"),
        "expected element limit error, got: {err}"
    );
}

#[test]
fn mvnrnd_respects_cancellation_in_cholesky_and_sampling() {
    use matrust::engine::Limits;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    let mut e = Engine::with_limits(Limits::local());
    let cancel = e.cancellation();
    let run = std::thread::spawn(move || {
        let result = e.execute("mvnrnd(zeros(1,3000),eye(3000),10000);");
        (result, Instant::now())
    });
    std::thread::sleep(Duration::from_millis(40));
    assert!(!run.is_finished(), "mvnrnd finished before cancel");
    let cancelled = Instant::now();
    cancel.store(true, Ordering::Relaxed);
    let (result, ended) = run.join().expect("mvnrnd worker");
    let err = result.expect_err("mvnrnd must cancel");
    assert!(err.contains("Calculation cancelled"), "{err}");
    let lag = ended.saturating_duration_since(cancelled);
    assert!(
        lag < Duration::from_millis(1000),
        "mvnrnd cancel took {lag:?}"
    );
}
