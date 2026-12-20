//! References: NumPy (mean, std ddof=1, corrcoef, bincount), scikit-image
//! (shannon_entropy, graycomatrix, graycoprops), Haralick et al. (IEEE SMC
//! 1973), and documented MathWorks formulas. No MATLAB measurements.
//! Reproduce: tool/ref-python.sh tool/refs/image/texture_stats.py.
use matrust::{Array, Engine, Matrix};
use serde_json::Value as Json;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}

fn matrix(e: &Engine, name: &str) -> Matrix {
    if let Some(m) = e.variables.get(name) {
        return m.clone();
    }
    match e.array(name) {
        Some(Array::Numeric(m)) => m.clone(),
        other => panic!("{name}: {other:?}"),
    }
}

fn close_with_nan(got: &[f64], want: &[Option<f64>], tol: f64, label: &str) {
    assert_eq!(got.len(), want.len(), "{label}");
    for (i, (&a, b)) in got.iter().zip(want).enumerate() {
        match b {
            None => assert!(a.is_nan(), "{label}[{i}]: expected NaN, got {a}"),
            Some(w) => assert!((a - w).abs() <= tol, "{label}[{i}]: {a} != {w}"),
        }
    }
}

fn fixtures(prefix: &str) {
    let json: Json =
        serde_json::from_str(include_str!("fixtures/image/texture_stats.json")).unwrap();
    let mut tested = 0;
    for case in json["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if !name.starts_with(prefix) {
            continue;
        }
        let mut e = Engine::default();
        run(&mut e, case["setup"].as_str().unwrap());
        run(
            &mut e,
            &format!(
                "R={}; C=double(strcmp(class(R),'double'));",
                case["expr"].as_str().unwrap()
            ),
        );
        let got = matrix(&e, "R");
        let dims: Vec<usize> = case["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as usize)
            .collect();
        let want: Vec<Option<f64>> = case["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64())
            .collect();
        assert_eq!(got.dims(), dims, "{name}");
        close_with_nan(
            got.data(),
            &want,
            1e-12,
            &format!("{name}: {}", case["source"]),
        );
        assert_eq!(matrix(&e, "C").data(), [1.], "{name}: output class");
        tested += 1;
    }
    assert!(tested > 0, "no cases for {prefix}");
}

#[test]
fn mean2_std2_corr2_numpy_classes_and_nd() {
    fixtures("mean2_");
    fixtures("std2_");
    fixtures("corr2_");

    // Single inputs preserve single output class; mixed single/double corr2 returns double.
    let mut e = Engine::default();
    run(
        &mut e,
        "A=single([1 2;3 4]); B=single([2 4;6 8]); D=[2 4;6 8]; \
         m_s=strcmp(class(mean2(A)),'single'); s_s=strcmp(class(std2(A)),'single'); \
         c_ss=strcmp(class(corr2(A,B)),'single'); c_sd=strcmp(class(corr2(A,D)),'double'); \
         out=double([m_s s_s c_ss c_sd]);",
    );
    assert_eq!(matrix(&e, "out").data(), [1., 1., 1., 1.]);
}

#[test]
fn entropy_numpy_skimage_four_classes() {
    fixtures("entropy_");
}

#[test]
fn graycomatrix_replica_and_skimage_options_si_nan() {
    fixtures("glcm_");

    // Logical input defaults to NumLevels=2, GrayLimits=[0 1].
    let mut e = Engine::default();
    run(
        &mut e,
        "B=logical([0 1 1;1 0 1]); [G,SI]=graycomatrix(B); \
         ok=double(isequal(size(G),[2 2]) && isequal(SI,[1 2 2;2 1 2]));",
    );
    assert_eq!(matrix(&e, "ok").data(), [1.]);
}

#[test]
fn graycoprops_haralick_all_properties_and_const_nan() {
    fixtures("graycoprops_");

    // Cell array and space-separated property forms agree with 'all'.
    let mut e = Engine::default();
    run(
        &mut e,
        "G=cat(3,[1 2;0 3],[4 0;1 5]); \
         S1=graycoprops(G,'Contrast Energy'); \
         S2=graycoprops(G,{'Contrast','Energy'}); \
         S3=graycoprops(G); \
         ok=double(isequal(fieldnames(S1),{'Contrast';'Energy'}) && \
                   isequal(fieldnames(S2),{'Contrast';'Energy'}) && \
                   isequal(fieldnames(S3),{'Contrast';'Correlation';'Energy';'Homogeneity'}) && \
                   abs(S1.Contrast(1)-S3.Contrast(1))<1e-14 && \
                   abs(S2.Energy(2)-S3.Energy(2))<1e-14);",
    );
    assert_eq!(matrix(&e, "ok").data(), [1.]);
}

#[test]
fn texture_stats_validation_errors() {
    let mut e = Engine::default();
    for (code, needle) in [
        ("mean2()", "not enough"),
        ("mean2(1+2i)", "complex"),
        ("std2('abc')", "numeric or logical"),
        ("corr2([1 2],[1;2])", "same size"),
        ("entropy(int16(1))", "double, uint8, uint16, or logical"),
        ("graycomatrix(ones(2,2,2))", "2-d"),
        ("graycomatrix(ones(2,2),'NumLevels',0)", "positive integer"),
        ("graycomatrix(ones(2,2),'GrayLimits',[1 0])", "low <= high"),
        ("graycomatrix(ones(2,2),'Offset',[0 1 2])", "p-by-2"),
        ("graycomatrix(ones(2,2),'Symmetric',2)", "logical scalar"),
        ("graycomatrix(ones(2,2),'Bogus',1)", "unknown parameter"),
        ("graycoprops([-1 0;0 1])", "nonnegative"),
        ("graycoprops([1 0;0 1],'Bogus')", "unknown property"),
    ] {
        let err = e.execute(code).unwrap_err();
        assert!(
            err.to_lowercase().contains(needle),
            "{code}: expected {needle:?} in {err:?}"
        );
    }
}
