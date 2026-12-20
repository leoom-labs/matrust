//! Legacy postmultiply transformation objects (affine3d, rigid2d, rigid3d,
//! projective2d), projtform2d and imwarp with them.
//! Reference: NumPy homogeneous row-vector maths (divide by the last
//! coordinate for projective maps), SciPy Rotation.from_euler,
//! scikit-image transform.warp(ProjectiveTransform, order=1) and
//! scipy.ndimage.map_coordinates(order=1) for the warps.
//! Regenerate: tool/ref-python.sh tool/refs/image/registration_legacy.py
use matrust::{Array, Engine, Matrix};
use serde_json::Value;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}

fn matrix(e: &Engine, name: &str) -> Matrix {
    match e.array(name) {
        Some(Array::Numeric(m)) => m.clone(),
        other => panic!("missing numeric {name}: {other:?}"),
    }
}

fn fixtures(prefix: &str) {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/image/registration_legacy.json")).unwrap();
    assert!(fixture["source"].as_str().unwrap().contains("NumPy"));
    let mut count = 0;
    for case in fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with(prefix))
    {
        let name = case["name"].as_str().unwrap();
        let code = format!(
            "{} actual=double({});",
            case["setup"].as_str().unwrap(),
            case["expr"].as_str().unwrap()
        );
        let mut e = Engine::default();
        e.execute(&code)
            .unwrap_or_else(|err| panic!("reference fixture {name}: {code}: {err}"));
        let got = matrix(&e, "actual");
        let dims: Vec<_> = case["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as usize)
            .collect();
        assert_eq!(got.dims(), dims, "{name}");
        let tol = case["tol"].as_f64().unwrap();
        let expected = case["data"].as_array().unwrap();
        assert_eq!(got.len(), expected.len(), "{name}");
        for (i, (got, want)) in got.data().iter().zip(expected).enumerate() {
            if want.is_null() {
                assert!(got.is_nan(), "{name} at {i}: {got} should be NaN");
            } else {
                let want = want.as_f64().unwrap();
                assert!(
                    (got - want).abs() <= tol * want.abs().max(1.),
                    "{name} at {i}: {got} != {want}"
                );
            }
        }
        count += 1;
    }
    assert!(count > 0, "no fixture cases for {prefix}");
}

fn error(code: &str, needle: &str) {
    let mut e = Engine::default();
    let err = e
        .execute(code)
        .expect_err(&format!("{code} should fail"))
        .to_string();
    assert!(err.contains(needle), "{code}: {err}");
}

fn text(e: &mut Engine, expr: &str) -> String {
    run(e, &format!("s__ = {expr};"));
    match e.array("s__") {
        Some(Array::Character(c)) => String::from_utf16_lossy(c.units()),
        other => panic!("{expr}: expected text, got {other:?}"),
    }
}

#[test]
fn rigid2d_numpy_homogeneous() {
    fixtures("rigid2d");
}

#[test]
fn rigid3d_numpy_scipy_homogeneous() {
    fixtures("rigid3d");
}

#[test]
fn affine3d_numpy_homogeneous() {
    fixtures("affine3d");
}

#[test]
fn projective2d_numpy_homogeneous_divide() {
    fixtures("projective2d");
}

#[test]
fn projtform2d_numpy_homogeneous_divide() {
    fixtures("projtform2d");
}

#[test]
fn imwarp_projective_skimage_warp_order1() {
    fixtures("imwarp_proj");
}

#[test]
fn imwarp_rigid2d_skimage_warp_order1() {
    fixtures("imwarp_rigid2d");
}

#[test]
fn imwarp_volume_scipy_map_coordinates_order1() {
    fixtures("imwarp_rigid3d");
    fixtures("imwarp_rigidtform3d");
    fixtures("imwarp_affine3d");
}

#[test]
fn classes_properties_and_methods() {
    let mut e = Engine::default();
    for (ctor, class) in [
        ("rigid2d", "rigid2d"),
        ("rigid3d", "rigid3d"),
        ("affine3d", "affine3d"),
        ("projective2d", "projective2d"),
        ("projtform2d", "projtform2d"),
    ] {
        run(&mut e, &format!("t = {ctor}();"));
        assert_eq!(text(&mut e, "class(t)"), class);
    }
    run(
        &mut e,
        "a = isprop(rigid2d, 'Rotation') && isprop(rigid2d, 'Translation') && isprop(rigid2d, 'T') && ~isprop(rigid2d, 'A'); \
         b = ismethod(affine3d, 'isRigid') && ~ismethod(rigid3d, 'isRigid') && ~ismethod(projective2d, 'isRigid'); \
         c = ismethod(projtform2d, 'isSimilarity') && isprop(projtform2d, 'A') && ~isprop(projtform2d, 'T'); \
         ok = double(a && b && c);",
    );
    assert_eq!(matrix(&e, "ok").data(), &[1.]);
    // Settable properties keep the other properties consistent.
    run(
        &mut e,
        "t = rigid2d; t.Translation = [4 5]; t.Rotation = [0 1; -1 0]; T = t.T; \
         p = transformPointsForward(t, [1 0]); \
         u = rigid3d; u.Translation = [1 2 3]; U = u.T; \
         v = projective2d; v.T = [1 0 0.5; 0 1 0; 0 0 1]; q = transformPointsForward(v, [2 0]);",
    );
    assert_eq!(
        matrix(&e, "T").data(),
        &[0., -1., 4., 1., 0., 5., 0., 0., 1.]
    );
    assert_eq!(matrix(&e, "p").data(), &[4., 6.]);
    assert_eq!(
        matrix(&e, "U").data()[3..16]
            .iter()
            .step_by(4)
            .copied()
            .collect::<Vec<_>>(),
        [1., 2., 3., 1.]
    );
    // [2 0 1] * T = [2 0 2]: divide by w = 2.
    assert_eq!(matrix(&e, "q").data(), &[1., 0.]);
}

#[test]
fn legacy_validation_errors() {
    error("t = rigid2d([1 1; 0 1], [0 0]);", "rotation matrix");
    error(
        "t = rigid2d([2 0 0; 0 1 0; 0 0 1]);",
        "not a rigid transformation",
    );
    error("t = rigid2d([1 0 1; 0 1 0; 0 0 1]);", "last column of T");
    error(
        "t = rigid3d(2*eye(3), [0 0 0]);",
        "Rotation must be a rotation matrix",
    );
    error("t = rigid3d(diag([1 1 -1]), [0 0 0]);", "rotation matrix");
    error(
        "t = affine3d([1 0 0 0; 0 1 0 0; 0 0 0 0; 0 0 0 1]);",
        "T must be invertible",
    );
    error(
        "t = affine3d([1 0 0 1; 0 1 0 0; 0 0 1 0; 0 0 0 1]);",
        "last column of T",
    );
    error("t = affine3d(eye(3));", "4-by-4");
    error(
        "t = projective2d([1 2 3; 2 4 6; 0 0 1]);",
        "T must be invertible",
    );
    error("t = projective2d(eye(4));", "3-by-3");
    error(
        "t = projtform2d([1 2 0; 2 4 0; 0 0 0]);",
        "A must be invertible",
    );
    error("t = projtform2d([1 0 0; 0 1 0]);", "3-by-3");
    error("t = rigid2d; t.A = eye(3);", "Unrecognized property");
    error("t = rigid2d; t.Rotation = [1 2; 3 4];", "rotation matrix");
    error("t = affine3d; t.Dimensionality = 2;", "read-only");
    // A projective matrix is not an affine one.
    error(
        "t = affinetform2d(projtform2d([1 0 0; 0 1 0; 0.1 0 1]));",
        "last row",
    );
}

#[test]
fn imwarp_volume_errors_and_identity() {
    let mut e = Engine::default();
    run(
        &mut e,
        "V = reshape(1:60, 3, 4, 5); B = imwarp(V, affine3d); [C, RC] = imwarp(uint8(V), rigid3d, 'nearest'); \
         same = double(isequal(B, V) && isequal(C, uint8(V)) && isequal(RC.ImageSize, [3 4 5]));",
    );
    assert_eq!(matrix(&e, "same").data(), &[1.]);
    error(
        "imwarp(ones(3,3,3), imref3d([3 3 2]), affine3d)",
        "must match the size",
    );
    error(
        "imwarp(ones(3,3,3), affine3d, 'OutputView', imref2d([3 3]))",
        "imref3d",
    );
    error(
        "imwarp(ones(3,3,3), affine3d, 'FillValues', [1 2])",
        "scalar",
    );
}

#[test]
fn imwarp_projective_horizon_has_no_bounding_box() {
    // The horizon w = 0 crosses the image: the default view is unbounded.
    error(
        "imwarp(ones(8), projtform2d([1 0 0; 0 1 0; -0.25 0 1]))",
        "no finite bounding box",
    );
    let mut e = Engine::default();
    run(
        &mut e,
        "[x, y] = outputLimits(projtform2d([1 0 0; 0 1 0; -0.25 0 1]), [0.5 8.5], [0.5 8.5]); xy = [x y];",
    );
    assert_eq!(
        matrix(&e, "xy").data(),
        &[
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY
        ]
    );
}
