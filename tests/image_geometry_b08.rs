//! B08 geometry: imresize box/triangle/lanczos2/lanczos3/custom kernels,
//! Scale/OutputSize options and the indexed form; imrotate and imtranslate
//! 'bicubic' (and imtranslate OutputView 'full', per-channel fill); impyramid.
//! References: NumPy replicas of the documented kernels and the Burt-Adelson
//! (1983) a = 0.375 pyramid kernel (no MATLAB, no Octave measurements); each
//! fixture case names its source. Reproduce:
//! tool/ref-python.sh tool/refs/image/geometry_b08.py.
use matrust::{Array, Engine, Matrix};
use serde_json::Value as Json;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}
fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(err) => err.to_string(),
    }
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
fn scalar(e: &Engine, name: &str) -> f64 {
    matrix(e, name).data()[0]
}
fn close(got: &[f64], want: &[f64], tol: f64, label: &str) {
    assert_eq!(got.len(), want.len(), "{label}");
    for (i, (&a, &b)) in got.iter().zip(want).enumerate() {
        assert!((a - b).abs() <= tol, "{label}[{i}]: {a} != {b}");
    }
}
fn fixtures(prefix: &str) {
    let json: Json =
        serde_json::from_str(include_str!("fixtures/image/geometry_b08.json")).unwrap();
    let mut tested = 0;
    for case in json["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if !name.starts_with(prefix) {
            continue;
        }
        let cls = case["cls"].as_str().unwrap();
        let mut e = Engine::default();
        run(&mut e, case["setup"].as_str().unwrap());
        run(
            &mut e,
            &format!(
                "R0={}; K=double(strcmp(class(R0),'{cls}')); R=double(R0);",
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
        let want: Vec<f64> = case["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        let label = format!("{name}: {}", case["source"]);
        assert_eq!(got.dims().as_ref(), dims.as_slice(), "{label}");
        close(
            got.data(),
            &want,
            if cls == "double" { 1e-12 } else { 0. },
            &label,
        );
        assert_eq!(scalar(&e, "K"), 1., "{name}: output class {cls}");
        tested += 1;
    }
    assert!(tested > 0, "no cases for {prefix}");
}

#[test]
fn imresize_box_kernel_numpy_replica() {
    fixtures("imresize_box_");
}
#[test]
fn imresize_triangle_kernel_numpy_replica() {
    fixtures("imresize_triangle_");
    // 'triangle' is the bilinear kernel.
    let mut e = Engine::default();
    run(
        &mut e,
        "A = magic(7) / 49; ok = double(isequal(imresize(A, 0.6, 'triangle'), imresize(A, 0.6, 'bilinear')) && isequal(imresize(A, 1.7, 'triangle'), imresize(A, 1.7, 'bilinear')));",
    );
    assert_eq!(scalar(&e, "ok"), 1.);
}
#[test]
fn imresize_lanczos_kernels_numpy_replica() {
    fixtures("imresize_lanczos2_");
    fixtures("imresize_lanczos3_");
}
#[test]
fn imresize_scale_outputsize_nan_and_custom_kernel_numpy_replica() {
    fixtures("imresize_scale_pair");
    fixtures("imresize_outputsize_nan");
    fixtures("imresize_custom_gauss");
    // A custom triangle {f, 2} equals the built-in triangle kernel.
    let mut e = Engine::default();
    run(
        &mut e,
        "A = magic(6) / 36; f = @(x) (1 - abs(x)) .* (abs(x) <= 1);
         d1 = max(max(abs(imresize(A, 1.7, {f, 2}) - imresize(A, 1.7, 'triangle'))));
         d2 = max(max(abs(imresize(A, 0.4, 'Method', {f, 2}) - imresize(A, 0.4, 'triangle'))));
         s1 = size(imresize(A, 'OutputSize', [3 NaN])); s2 = size(imresize(A, 'Scale', [2 0.5]));",
    );
    assert!(scalar(&e, "d1") < 1e-14 && scalar(&e, "d2") < 1e-14);
    assert_eq!(matrix(&e, "s1").data(), [3., 3.]);
    assert_eq!(matrix(&e, "s2").data(), [12., 3.]);
}
#[test]
fn imresize_indexed_form_numpy_replica() {
    fixtures("imresize_indexed_");
    fixtures("imresize_box_rgb");
    let mut e = Engine::default();
    run(
        &mut e,
        "X = mod((0:34) * 3, 5) + 1; X = reshape(X, 7, 5); map = [0 0 0; 1 0 0; 0 1 0; 0 0 1; 1 1 1];
         [Y, m2] = imresize(X, map, [11 8], 'nearest'); ok1 = double(isequal(m2, map) && isequal(size(Y), [11 8]));
         [Y, m3] = imresize(X, map, 0.5); n3 = size(m3, 1);
         ok3 = double(size(m3, 2) == 3 && isa(Y, 'double') && isequal(size(Y), [4 3]) && all(Y(:) >= 1) && all(Y(:) <= n3));
         [Z, m4] = imresize(uint8(X - 1), map, 2, 'bilinear', 'Colormap', 'original');
         ok4 = double(isa(Z, 'uint8') && isequal(m4, map) && isequal(size(Z), [14 10]) && max(Z(:)) <= 4);",
    );
    assert_eq!(scalar(&e, "ok1"), 1.);
    assert!(scalar(&e, "n3") <= 5.);
    assert_eq!(scalar(&e, "ok3"), 1.);
    assert_eq!(scalar(&e, "ok4"), 1.);
    assert!(
        error(&mut e, "[a, b] = imresize(magic(4), 0.5);").contains("two outputs need an indexed")
    );
    assert!(error(&mut e, "imresize(magic(4), 0.5, 'Colormap', 'best')").contains("Colormap"));
    assert!(error(&mut e, "imresize(magic(4), 0.5, {@sin})").contains("custom kernel"));
}
#[test]
fn imrotate_bicubic_numpy_replica() {
    fixtures("imrotate_bicubic_");
    let mut e = Engine::default();
    // Quarter turns stay exact; logical results are thresholded.
    run(
        &mut e,
        "A = magic(5); ok = double(isequal(imrotate(A, 90, 'bicubic'), rot90(A)));
         L = imrotate(logical(eye(5)), 20, 'bicubic'); okl = double(islogical(L));",
    );
    assert_eq!(scalar(&e, "ok"), 1.);
    assert_eq!(scalar(&e, "okl"), 1.);
    assert!(error(&mut e, "imrotate(ones(3), 30, 'lanczos3')").contains("imresize kernel"));
}
#[test]
fn imtranslate_bicubic_full_view_and_fill_numpy_replica() {
    fixtures("imtranslate_");
    let mut e = Engine::default();
    assert!(
        error(&mut e, "imtranslate(ones(3), [1 1], 'OutputView', 'wide')")
            .contains("OutputView must be 'same' or 'full'")
    );
    assert!(error(&mut e, "imtranslate(ones(3), [1 1], 'box')").contains("imresize kernel"));
}
#[test]
fn impyramid_burt_adelson_numpy_replica() {
    fixtures("impyramid_");
    let mut e = Engine::default();
    run(
        &mut e,
        "s1 = size(impyramid(zeros(7, 4), 'reduce')); s2 = size(impyramid(zeros(7, 4), 'Expand'));
         c = impyramid(5 * ones(6, 5), 'expand'); dc = max(abs(c(:) - 5));
         L = impyramid(true(4), 'reduce'); okl = double(islogical(L) && all(L(:)));
         s3 = size(impyramid(zeros(0, 3), 'reduce'));",
    );
    assert_eq!(matrix(&e, "s1").data(), [4., 2.]);
    assert_eq!(matrix(&e, "s2").data(), [13., 7.]);
    assert!(scalar(&e, "dc") < 1e-12);
    assert_eq!(scalar(&e, "okl"), 1.);
    assert_eq!(matrix(&e, "s3").data(), [0., 2.]);
    assert!(error(&mut e, "impyramid(ones(3), 'up')").contains("'reduce' or 'expand'"));
}

#[test]
fn imresize_rejects_oversized_custom_tap_workspace() {
    let mut e = Engine::with_limits(matrust::engine::Limits::local());
    let err = error(
        &mut e,
        "imresize(ones(1,2),[1 1000],{@(x) ones(size(x)),1e6},'Antialiasing',false)",
    );
    assert!(err.contains("limit") || err.contains("budget"), "{err}");
}
