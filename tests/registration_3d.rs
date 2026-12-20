//! imregtform/imregister on 3-D grayscale volumes (IPT stage 2 piece 23).
//!
//! Reference: SciPy ndimage.affine_transform (tool/refs/image/registration_3d.py,
//! fixture tests/fixtures/image/registration_3d.json). The fixed volume is a
//! sum of three anisotropic Gaussian blobs (24x26x20); each moving volume is
//! fixed(G(w)) for a known world map G (cubic spline, SciPy), so the
//! registration must return T = G. Recovery is measured at the 8 world
//! corners of the volume: the largest distance between T and G there.
//! imregister's output is compared with the SciPy linear warp of the moving
//! volume by the true G onto the fixed grid. Behaviour (forms, classes,
//! same dimensionality, imref3d referencing) from the public MathWorks
//! imregister/imregtform pages. Never MATLAB.
//! Regenerate: tool/ref-python.sh tool/refs/image/registration_3d.py
use matrust::{Array, Engine, Matrix};
use serde_json::Value;

/// Recovery tolerances (largest corner distance, voxels).
const MEAN_SQUARES_TOL: f64 = 0.25;
const MATTES_TOL: f64 = 0.5;
/// imregister vs the SciPy warp at the true answer (blob peak about 1).
const REGISTERED_TOL: f64 = 0.03;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/image/registration_3d.json")).unwrap()
}

fn matrix(e: &Engine, name: &str) -> Matrix {
    if let Some(m) = e.variables.get(name) {
        return m.clone();
    }
    match e.array(name) {
        Some(Array::Numeric(m)) => m.clone(),
        other => panic!("missing numeric {name}: {other:?}"),
    }
}

fn run(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(out) => out.output.join("\n"),
        Err(error) => panic!("{code}\n  failed: {error}"),
    }
}

fn error(e: &mut Engine, code: &str) -> String {
    match e.execute(code) {
        Ok(_) => panic!("{code}\n  succeeded; expected an error"),
        Err(error) => error,
    }
}

fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("zz_v = double({expr}); zz_v = zz_v(:)';"));
    matrix(e, "zz_v").data().to_vec()
}

fn text(e: &mut Engine, expr: &str) -> String {
    run(e, &format!("zz_c = double({expr});"));
    matrix(e, "zz_c")
        .data()
        .iter()
        .map(|&c| char::from_u32(c as u32).unwrap())
        .collect()
}

fn numbers(v: &Value) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}

/// An engine with `fixed` built from the blob formula (checked against the
/// fixture's probe values), the configurations, and `M_<type>` moving
/// volumes from the fixture.
fn setup() -> (Engine, Value) {
    let f = fixture();
    assert!(f["source"].as_str().unwrap().contains("SciPy"));
    let mut e = Engine::default();
    let blobs: Vec<String> = f["blobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            numbers(b)
                .iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    run(
        &mut e,
        &format!(
            "[x, y, z] = meshgrid(1:26, 1:24, 1:20); fixed = zeros(24, 26, 20); B = [{}]; \
             for k = 1:3, fixed = fixed + B(k, 7)*exp(-((x - B(k, 1)).^2/(2*B(k, 4)^2) + (y - B(k, 2)).^2/(2*B(k, 5)^2) + (z - B(k, 3)).^2/(2*B(k, 6)^2))); end; \
             [optimizer, metric] = imregconfig('monomodal'); [evolution, mattes] = imregconfig('multimodal');",
            blobs.join("; ")
        ),
    );
    let data = values(&mut e, "fixed");
    for probe in f["fixed_probe"].as_array().unwrap() {
        let p = numbers(probe);
        let got = data[p[0] as usize - 1];
        assert!((got - p[1]).abs() <= 1e-12, "fixed probe {p:?}: {got}");
    }
    for case in f["cases"].as_array().unwrap() {
        let name = format!("M_{}", case["type"].as_str().unwrap());
        let m = Matrix::from_column_vec(24, 26 * 20, numbers(&case["moving"]))
            .unwrap()
            .with_dims(&[24, 26, 20])
            .unwrap();
        e.variables.insert(name, m);
    }
    (e, f)
}

/// The true moving-to-fixed matrix G (4x4, column-major) of a case.
fn truth(f: &Value, ty: &str) -> Vec<f64> {
    let case = f["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["type"] == ty)
        .unwrap();
    numbers(&case["A"])
}

/// Largest distance between two 4x4 column-major affine maps over the 8
/// corners of the box `limits` (x, y, z).
fn corner_error(a: &[f64], b: &[f64], limits: [[f64; 2]; 3]) -> f64 {
    let mut worst: f64 = 0.;
    for corner in 0..8 {
        let p: [f64; 3] = std::array::from_fn(|j| limits[j][(corner >> j) & 1]);
        let mut d2 = 0.;
        for r in 0..3 {
            let map = |m: &[f64]| m[12 + r] + (0..3).map(|c| m[c * 4 + r] * p[c]).sum::<f64>();
            d2 += (map(a) - map(b)).powi(2);
        }
        worst = worst.max(d2.sqrt());
    }
    worst
}

const BOX: [[f64; 2]; 3] = [[0.5, 26.5], [0.5, 24.5], [0.5, 20.5]];

const CLASSES: [(&str, &str); 4] = [
    ("translation", "transltform3d"),
    ("rigid", "rigidtform3d"),
    ("similarity", "simtform3d"),
    ("affine", "affinetform3d"),
];

/// SciPy fixture: every transformType with MeanSquares and regular step
/// gradient descent recovers G within MEAN_SQUARES_TOL voxels at the corners.
/// The volumes are scaled to 0-255: GradientMagnitudeTolerance is absolute
/// (as documented), so on [0, 1] volumes the search stops a voxel short
/// (measured 0.78 voxel for rigid), as the 2-D help page explains. Affine
/// (12 parameters) gets MaximumIterations 300.
#[test]
fn mean_squares_recovers_scipy_warps_each_type() {
    let (mut e, f) = setup();
    run(&mut e, "long = optimizer; long.MaximumIterations = 300;");
    for (ty, class) in CLASSES {
        let o = if ty == "affine" { "long" } else { "optimizer" };
        run(
            &mut e,
            &format!("T = imregtform(255*M_{ty}, 255*fixed, '{ty}', {o}, metric);"),
        );
        assert_eq!(text(&mut e, "class(T)"), class);
        assert_eq!(values(&mut e, "T.Dimensionality"), [3.]);
        let err = corner_error(&values(&mut e, "T.A"), &truth(&f, ty), BOX);
        eprintln!("MeanSquares {ty}: corner error {err:.4}");
        assert!(err <= MEAN_SQUARES_TOL, "{ty}: corner error {err}");
    }
}

/// SciPy fixture: Mattes mutual information registers the inverted moving
/// volume (1 - moving, multimodal) with the regular step gradient descent
/// optimizer. Translation and rigid are recovered within MATTES_TOL. With a
/// scale parameter the Mattes optimum itself lies off the truth on this
/// mostly-background volume (scale about 1.11-1.15 instead of 1.06): an
/// independent NumPy Mattes (cubic B-spline Parzen window, 50 bins) scores
/// that point 0.925 against 0.870 at the truth, and the gradient-free
/// one-plus-one search drifts there too; so similarity and affine are only
/// checked for class and a 3-voxel bound.
#[test]
fn mattes_recovers_inverted_scipy_warps_each_type() {
    let (mut e, f) = setup();
    for (ty, class) in CLASSES {
        run(
            &mut e,
            &format!("T = imregtform(1 - M_{ty}, fixed, '{ty}', optimizer, mattes);"),
        );
        assert_eq!(text(&mut e, "class(T)"), class);
        let err = corner_error(&values(&mut e, "T.A"), &truth(&f, ty), BOX);
        eprintln!("Mattes {ty}: corner error {err:.4}");
        let tol = if matches!(ty, "translation" | "rigid") {
            MATTES_TOL
        } else {
            3.
        };
        assert!(err <= tol, "{ty}: corner error {err}");
    }
}

/// SciPy fixture: the one-plus-one evolutionary optimizer with both metrics.
#[test]
fn one_plus_one_evolutionary_both_metrics() {
    let (mut e, f) = setup();
    // 300 iterations as in MATLAB's multimodal example; 32 histogram bins
    // (the 12480-voxel volume is coarse for 50: with 50 bins the search ends
    // 0.44 voxel off, measured).
    run(
        &mut e,
        "evolution.MaximumIterations = 300; mattes.NumberOfHistogramBins = 32;",
    );
    for (code, ty, tol) in [
        (
            "T = imregtform(255*M_translation, 255*fixed, 'translation', evolution, metric);",
            "translation",
            MEAN_SQUARES_TOL,
        ),
        (
            "T = imregtform(1 - M_rigid, fixed, 'rigid', evolution, mattes);",
            "rigid",
            MATTES_TOL,
        ),
    ] {
        run(&mut e, code);
        let err = corner_error(&values(&mut e, "T.A"), &truth(&f, ty), BOX);
        eprintln!("OnePlusOne {ty}: corner error {err:.4}");
        assert!(err <= tol, "{code}: corner error {err}");
    }
}

/// SciPy fixture: imregister's output on the fixed grid matches the SciPy
/// linear warp at the true answer; outputs and class per the reference page.
#[test]
fn imregister_matches_scipy_linear_warp() {
    let (mut e, f) = setup();
    run(
        &mut e,
        "long = optimizer; long.MaximumIterations = 300; \
         [R, Rr] = imregister(255*M_affine, 255*fixed, 'affine', long, metric); R = R/255;",
    );
    assert_eq!(values(&mut e, "size(R)"), [24., 26., 20.]);
    assert_eq!(text(&mut e, "class(Rr)"), "imref3d");
    assert_eq!(values(&mut e, "Rr.ImageSize"), [24., 26., 20.]);
    assert_eq!(text(&mut e, "class(R)"), "double");
    let got = values(&mut e, "R");
    let want = numbers(&f["registered"]);
    let worst = got
        .iter()
        .zip(&want)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f64::max);
    eprintln!("imregister vs SciPy: max abs difference {worst:.4}");
    assert!(worst <= REGISTERED_TOL, "max abs difference {worst}");
    // Integer classes are kept.
    run(
        &mut e,
        "R8 = imregister(uint8(255*M_translation), uint8(255*fixed), 'translation', optimizer, metric);",
    );
    assert_eq!(text(&mut e, "class(R8)"), "uint8");
    assert_eq!(values(&mut e, "size(R8)"), [24., 26., 20.]);
}

/// imref3d referencing: voxel extents [0.8 0.8 1.6] scale the world, so the
/// recovered translation is D t (SciPy fixture t, D = the extents); the
/// referenced imregister returns Rfixed.
#[test]
fn imref3d_spatial_referencing() {
    let (mut e, f) = setup();
    let g = truth(&f, "translation");
    run(
        &mut e,
        "Rm = imref3d(size(fixed), 0.8, 0.8, 1.6); Rf = imref3d(size(fixed), 0.8, 0.8, 1.6); \
         T = imregtform(M_translation, Rm, fixed, Rf, 'translation', optimizer, metric); \
         [R, Rr] = imregister(M_translation, Rm, fixed, Rf, 'translation', optimizer, metric);",
    );
    assert_eq!(text(&mut e, "class(T)"), "transltform3d");
    let t = values(&mut e, "T.Translation");
    let want = [0.8 * g[12], 0.8 * g[13], 1.6 * g[14]];
    for (a, b) in t.iter().zip(want) {
        assert!((a - b).abs() <= 0.2, "translation {t:?} vs {want:?}");
    }
    let z = values(&mut e, "Rr.ZWorldLimits");
    assert!(
        (z[0] - 0.8).abs() < 1e-12 && (z[1] - 32.8).abs() < 1e-12,
        "{z:?}"
    );
    assert_eq!(values(&mut e, "size(R)"), [24., 26., 20.]);
}

/// InitialTransformation (the true answer: the search stays there),
/// PyramidLevels (1, 2; 4 needs 32 voxels per dimension) and the 3-D object
/// checks.
#[test]
fn initial_transformation_and_pyramid_levels() {
    let (mut e, f) = setup();
    let g = truth(&f, "rigid");
    let literal = |m: &[f64]| {
        (0..4)
            .map(|r| {
                (0..4)
                    .map(|c| format!("{:.17}", m[c * 4 + r]))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    run(
        &mut e,
        &format!(
            "G = rigidtform3d([{}]); T = imregtform(M_rigid, fixed, 'rigid', optimizer, metric, 'InitialTransformation', G, 'PyramidLevels', 1);",
            literal(&g)
        ),
    );
    let err = corner_error(&values(&mut e, "T.A"), &g, BOX);
    assert!(err <= 0.1, "from the true start: corner error {err}");
    run(
        &mut e,
        "T = imregtform(255*M_rigid, 255*fixed, 'rigid', optimizer, metric, 'PyramidLevels', 2);",
    );
    let err = corner_error(&values(&mut e, "T.A"), &g, BOX);
    assert!(
        err <= MEAN_SQUARES_TOL,
        "PyramidLevels 2: corner error {err}"
    );
    let m = error(
        &mut e,
        "imregtform(M_rigid, fixed, 'rigid', optimizer, metric, 'PyramidLevels', 4)",
    );
    assert!(m.contains("at least 32 voxels"), "{m}");
    let m = error(
        &mut e,
        "imregtform(M_rigid, fixed, 'rigid', optimizer, metric, 'InitialTransformation', rigidtform2d(3, [1 2]))",
    );
    assert!(m.contains("3-D geometric transformation object"), "{m}");
    let m = error(
        &mut e,
        "imregtform(M_rigid, fixed, 'rigid', optimizer, metric, 'InitialTransformation', affinetform3d([1 0.2 0 0; 0 1 0 0; 0 0 1 0; 0 0 0 1]))",
    );
    assert!(m.contains("must be a rigidtform3d transformation"), "{m}");
}

/// DisplayOptimization prints each pyramid level (3-D size) and its stop.
#[test]
fn display_optimization_prints_levels() {
    let (mut e, _) = setup();
    let out = run(
        &mut e,
        "T = imregtform(M_translation, fixed, 'translation', optimizer, metric, 'DisplayOptimization', true, 'PyramidLevels', 2);",
    );
    assert!(
        out.contains("Pyramid level 1 of 2 (12-by-13-by-10 fixed volume):"),
        "{out}"
    );
    assert!(
        out.contains("Pyramid level 2 of 2 (24-by-26-by-20 fixed volume):"),
        "{out}"
    );
    assert!(out.contains("  iteration    1  metric "), "{out}");
    assert!(out.contains("  stopped after "), "{out}");
    let quiet = run(
        &mut e,
        "T = imregtform(M_translation, fixed, 'translation', optimizer, metric, 'PyramidLevels', 1);",
    );
    assert!(quiet.is_empty(), "{quiet}");
}

/// Errors: mismatched dimensionality, ImageSize mismatch, 4-D arrays, and
/// the documented grayscale-only inputs (no "yet").
#[test]
fn errors_for_mismatched_and_rgb_inputs() {
    let (mut e, _) = setup();
    for code in [
        "imregtform(M_rigid, fixed(:, :, 1), 'rigid', optimizer, metric)",
        "imregister(fixed(:, :, 1), M_rigid, 'rigid', optimizer, metric)",
    ] {
        let m = error(&mut e, code);
        assert!(m.contains("same dimensionality"), "{code}: {m}");
    }
    let m = error(
        &mut e,
        "imregtform(M_rigid, imref3d([24 26 19]), fixed, imref3d(size(fixed)), 'rigid', optimizer, metric)",
    );
    assert!(m.contains("Rmoving.ImageSize [24 26 19]"), "{m}");
    let m = error(
        &mut e,
        "imregtform(M_rigid, imref3d(size(fixed)), fixed, imref2d([24 26]), 'rigid', optimizer, metric)",
    );
    assert!(m.contains("Rfixed must be an imref3d object"), "{m}");
    let m = error(
        &mut e,
        "imregtform(zeros(4, 4, 4, 2), fixed, 'rigid', optimizer, metric)",
    );
    assert!(m.contains("not a 4-D array"), "{m}");
    // An RGB image with imref2d referencing: documented grayscale-only.
    run(&mut e, "rgb = repmat(fixed(:, :, 10), 1, 1, 3);");
    let m = error(
        &mut e,
        "imregtform(rgb, imref2d([24 26]), rgb(:, :, 1), imref2d([24 26]), 'rigid', optimizer, metric)",
    );
    assert!(m.contains("RGB images are not accepted"), "{m}");
    assert!(!m.contains("yet"), "{m}");
    // Without referencing an M-by-N-by-3 array is a 3-plane volume.
    let m = error(&mut e, "imregtform(rgb, rgb, 'rigid', optimizer, metric)");
    assert!(m.contains("3-D volume of 3 planes"), "{m}");
    assert!(!m.contains("yet"), "{m}");
    let m = error(
        &mut e,
        "imregtform(M_rigid, fixed, 'rigid', optimizer, metric, 'PyramidLevels', 0)",
    );
    assert!(
        m.contains("PyramidLevels must be a positive integer"),
        "{m}"
    );
}
