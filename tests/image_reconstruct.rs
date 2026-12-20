//! Morphological reconstruction, regional extrema, H-maxima/minima,
//! extended extrema, minima imposition and connectivity definitions:
//! conndef, imreconstruct, imregionalmax, imregionalmin, imhmax, imhmin,
//! imextendedmax, imextendedmin, imimposemin.
//!
//! Expected values (no MATLAB evidence):
//! - tests/fixtures/image_reconstruct/octave.json from
//!   tool/refs/image_reconstruct/make_refs.m (GNU Octave image package).
//! - tests/fixtures/image_reconstruct/python.json from
//!   tool/refs/image_reconstruct/make_refs.py (scikit-image morphology).
//! - Hand-derived small cases (constant logical image, error texts).
use matrust::{Array, Engine};
use serde_json::Value as Json;

fn octave() -> Json {
    serde_json::from_str(include_str!("fixtures/image_reconstruct/octave.json")).unwrap()
}

fn python() -> Json {
    serde_json::from_str(include_str!("fixtures/image_reconstruct/python.json")).unwrap()
}

fn run(source: &str) -> Engine {
    let mut e = Engine::default();
    if let Err(err) = e.execute(source) {
        panic!("{source}\n{err}");
    }
    e
}

fn error(source: &str) -> String {
    Engine::default()
        .execute(source)
        .expect_err(&format!("{source} should fail"))
}

fn eval(e: &mut Engine, expr: &str) -> (Vec<usize>, Vec<f64>) {
    if let Err(err) = e.execute(&format!("tq_ = double({expr});")) {
        panic!("{expr}\n{err}");
    }
    let m = e.variables.get("tq_").expect("tq_").clone();
    (m.dims().to_vec(), m.data().to_vec())
}

fn text(e: &mut Engine, expr: &str) -> String {
    e.execute(&format!("tq_ = {expr};")).unwrap();
    match e.array("tq_") {
        Some(Array::Character(c)) => String::from_utf16_lossy(c.units()),
        other => panic!("{expr} is not text: {other:?}"),
    }
}

fn json_vec(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap()
        .iter()
        .map(|v| match v {
            Json::Null => f64::NEG_INFINITY, // Octave jsonencode encodes -Inf as null
            _ => v.as_f64().unwrap(),
        })
        .collect()
}

fn assert_close(got: &[f64], expected: &[f64], tol: f64, label: &str) {
    assert_eq!(got.len(), expected.len(), "{label}: length mismatch");
    for (i, (&a, &b)) in got.iter().zip(expected).enumerate() {
        assert!(
            (a - b).abs() <= tol,
            "{label}[{i}]: got {a}, expected {b} (tol {tol})"
        );
    }
}

const SETUP_10X10: &str = "
I10 = zeros(10, 10);
I10(2:4, 2:4) = 5;
I10(6:9, 6:9) = 10;
I10(5, 5) = 2;
marker10 = zeros(10, 10);
marker10(3, 3) = 5;
marker10(7, 7) = 8;
bw10 = false(10, 10);
bw10(2, 2) = true;
bw10(8, 8) = true;
";

#[test]
fn conndef_minimal_and_maximal() {
    let oct = octave();
    let mut e = run("");

    let (dims1, d1) = eval(&mut e, "conndef(1, 'minimal')");
    assert_eq!(dims1, vec![3, 1]);
    assert_eq!(d1, vec![1.0, 1.0, 1.0]);

    let (dims2, d2_min) = eval(&mut e, "conndef(2, 'minimal')");
    assert_eq!(dims2, vec![3, 3]);
    assert_close(
        &d2_min,
        &json_vec(&oct["conndef_2_min"]),
        0.0,
        "conndef 2 min",
    );
    assert_eq!(text(&mut e, "class(conndef(2, 'minimal'))"), "double");

    let (_, d2_max) = eval(&mut e, "conndef(2, 'maximal')");
    assert_close(
        &d2_max,
        &json_vec(&oct["conndef_2_max"]),
        0.0,
        "conndef 2 max",
    );

    let (dims3, d3_min) = eval(&mut e, "conndef(3, 'minimal')");
    assert_eq!(dims3, vec![3, 3, 3]);
    assert_close(
        &d3_min,
        &json_vec(&oct["conndef_3_min"]),
        0.0,
        "conndef 3 min",
    );

    let (dims3m, d3_max) = eval(&mut e, "conndef(3, 'maximal')");
    assert_eq!(dims3m, vec![3, 3, 3]);
    assert_close(
        &d3_max,
        &json_vec(&oct["conndef_3_max"]),
        0.0,
        "conndef 3 max",
    );

    let (dims4, d4_min) = eval(&mut e, "conndef(4, 'minimal')");
    assert_eq!(dims4, vec![3, 3, 3, 3]);
    assert_close(
        &d4_min,
        &json_vec(&oct["conndef_4_min"]),
        0.0,
        "conndef 4 min",
    );

    assert!(error("conndef(0, 'minimal')").contains("positive integer"));
    assert!(error("conndef(2, 'other')").contains("minimal"));
}

#[test]
fn imreconstruct_2d_and_3d() {
    let oct = octave();
    let py = python();
    let mut e = run(SETUP_10X10);

    let (_, r8) = eval(&mut e, "imreconstruct(marker10, I10)");
    assert_close(
        &r8,
        &json_vec(&oct["reconstruct_10_8"]),
        1e-12,
        "oct 10x10 8",
    );
    assert_close(&r8, &json_vec(&py["reconstruct_10_8"]), 1e-12, "py 10x10 8");

    let (_, r4) = eval(&mut e, "imreconstruct(marker10, I10, 4)");
    assert_close(
        &r4,
        &json_vec(&oct["reconstruct_10_4"]),
        1e-12,
        "oct 10x10 4",
    );
    assert_close(&r4, &json_vec(&py["reconstruct_10_4"]), 1e-12, "py 10x10 4");

    // 4 vs 8 connectivity on diagonal bridge
    e.execute(
        "diag_mask = [0 0 1 0; 0 1 0 0; 1 0 0 0; 0 0 0 0];
         diag_mark = [0 0 0 0; 0 0 0 0; 1 0 0 0; 0 0 0 0];",
    )
    .unwrap();
    let (_, d4) = eval(&mut e, "imreconstruct(diag_mark, diag_mask, 4)");
    let (_, d8) = eval(&mut e, "imreconstruct(diag_mark, diag_mask, 8)");
    assert_ne!(
        d4, d8,
        "4 and 8 connectivity must differ on diagonal bridge"
    );
    assert_close(&d4, &json_vec(&oct["diag_reconstruct_4"]), 0.0, "diag 4");
    assert_close(&d8, &json_vec(&oct["diag_reconstruct_8"]), 0.0, "diag 8");

    // 3-D 6 vs 26 connectivity
    e.execute(
        "vol_mask = zeros(3, 3, 3);
         vol_mask(1, 1, 1) = 10; vol_mask(2, 2, 2) = 8; vol_mask(3, 3, 3) = 6;
         vol_mark = zeros(3, 3, 3);
         vol_mark(1, 1, 1) = 10;",
    )
    .unwrap();
    let (vdims6, v6) = eval(&mut e, "imreconstruct(vol_mark, vol_mask, 6)");
    let (vdims26, v26) = eval(&mut e, "imreconstruct(vol_mark, vol_mask, 26)");
    assert_eq!(vdims6, vec![3, 3, 3]);
    assert_eq!(vdims26, vec![3, 3, 3]);
    assert_ne!(v6, v26, "6 and 26 connectivity must differ on 3-D diagonal");
    assert_close(&v6, &json_vec(&oct["vol_reconstruct_6"]), 0.0, "oct vol 6");
    assert_close(
        &v26,
        &json_vec(&oct["vol_reconstruct_26"]),
        0.0,
        "oct vol 26",
    );
    assert_close(&v6, &json_vec(&py["vol_reconstruct_6"]), 0.0, "py vol 6");
    assert_close(&v26, &json_vec(&py["vol_reconstruct_26"]), 0.0, "py vol 26");
}

#[test]
fn imreconstruct_classes_and_errors() {
    let oct = octave();
    let mut e = run("u_mask = uint8([10 50 10; 10 80 10; 10 50 10]);
         u_mark = uint8([10 20 10; 10 60 10; 10 20 10]);
         l_mask = logical([1 0 1; 0 1 0; 1 0 1]);
         l_mark = logical([1 0 0; 0 0 0; 0 0 0]);");

    assert_eq!(
        text(&mut e, "class(imreconstruct(u_mark, u_mask))"),
        "uint8"
    );
    let (_, u_out) = eval(&mut e, "imreconstruct(u_mark, u_mask)");
    assert_close(
        &u_out,
        &json_vec(&oct["u_reconstruct"]),
        0.0,
        "uint8 reconstruct",
    );

    assert_eq!(
        text(&mut e, "class(imreconstruct(l_mark, l_mask))"),
        "logical"
    );
    let (_, l4) = eval(&mut e, "imreconstruct(l_mark, l_mask, 4)");
    let (_, l8) = eval(&mut e, "imreconstruct(l_mark, l_mask, 8)");
    assert_close(&l4, &json_vec(&oct["l_reconstruct_4"]), 0.0, "logical 4");
    assert_close(&l8, &json_vec(&oct["l_reconstruct_8"]), 0.0, "logical 8");

    assert!(error("imreconstruct([1 2], [1 2 3])").contains("same size"));
    assert!(error("imreconstruct(uint8([1 2]), [1 2])").contains("same class"));
    assert!(error("imreconstruct(logical([1 0]), [1 0])").contains("same class"));
}

#[test]
fn imregionalmax_and_min_2d_3d_constant() {
    let oct = octave();
    let py = python();
    let mut e = run(SETUP_10X10);

    assert_eq!(text(&mut e, "class(imregionalmax(I10))"), "logical");
    assert_eq!(text(&mut e, "class(imregionalmin(I10))"), "logical");

    let (_, rmax8) = eval(&mut e, "imregionalmax(I10)");
    assert_close(&rmax8, &json_vec(&oct["regmax_10_8"]), 0.0, "oct regmax 8");
    assert_close(&rmax8, &json_vec(&py["regmax_10_8"]), 0.0, "py regmax 8");

    let (_, rmax4) = eval(&mut e, "imregionalmax(I10, 4)");
    assert_close(&rmax4, &json_vec(&oct["regmax_10_4"]), 0.0, "oct regmax 4");
    assert_close(&rmax4, &json_vec(&py["regmax_10_4"]), 0.0, "py regmax 4");

    let (_, rmin8) = eval(&mut e, "imregionalmin(I10)");
    assert_close(&rmin8, &json_vec(&oct["regmin_10_8"]), 0.0, "oct regmin 8");
    assert_close(&rmin8, &json_vec(&py["regmin_10_8"]), 0.0, "py regmin 8");

    // 4 vs 8 connectivity difference
    e.execute("diag_peaks = [10 1 1 1; 1 10 1 1; 1 1 5 1; 1 1 1 1];")
        .unwrap();
    let (_, dp4) = eval(&mut e, "imregionalmax(diag_peaks, 4)");
    let (_, dp8) = eval(&mut e, "imregionalmax(diag_peaks, 8)");
    assert_ne!(dp4, dp8);
    assert_close(&dp4, &json_vec(&oct["diag_regmax_4"]), 0.0, "diag regmax 4");
    assert_close(&dp8, &json_vec(&oct["diag_regmax_8"]), 0.0, "diag regmax 8");

    // 3-D 6 vs 26 connectivity
    e.execute(
        "vol_peaks = ones(3, 3, 3);
         vol_peaks(1, 1, 1) = 10;
         vol_peaks(2, 2, 2) = 5;",
    )
    .unwrap();
    let (vd6, vp6) = eval(&mut e, "imregionalmax(vol_peaks, 6)");
    let (vd26, vp26) = eval(&mut e, "imregionalmax(vol_peaks, 26)");
    assert_eq!(vd6, vec![3, 3, 3]);
    assert_eq!(vd26, vec![3, 3, 3]);
    assert_ne!(vp6, vp26);
    assert_close(&vp6, &json_vec(&oct["vol_regmax_6"]), 0.0, "vol regmax 6");
    assert_close(
        &vp26,
        &json_vec(&oct["vol_regmax_26"]),
        0.0,
        "vol regmax 26",
    );

    // Constant images (hand + Octave): all true
    let (_, cmax) = eval(&mut e, "imregionalmax(ones(4, 4) * 7)");
    let (_, cmin) = eval(&mut e, "imregionalmin(ones(4, 4) * 7)");
    assert_close(&cmax, &json_vec(&oct["const_regmax"]), 0.0, "const regmax");
    assert_close(&cmin, &json_vec(&oct["const_regmin"]), 0.0, "const regmin");
    let (_, cfalse) = eval(&mut e, "imregionalmax(false(3, 3))");
    assert_eq!(cfalse, vec![1.0; 9]);
}

#[test]
fn imhmax_and_imhmin() {
    let oct = octave();
    let mut e = run(SETUP_10X10);

    let (_, hmax6) = eval(&mut e, "imhmax(I10, 6)");
    assert_close(&hmax6, &json_vec(&oct["hmax_10_6"]), 1e-12, "imhmax 6");

    // H larger than every peak
    let (_, hmax15) = eval(&mut e, "imhmax(I10, 15)");
    assert_close(
        &hmax15,
        &json_vec(&oct["hmax_10_15"]),
        1e-12,
        "imhmax H > max",
    );

    let (_, hmin3) = eval(&mut e, "imhmin(I10, 3)");
    assert_close(&hmin3, &json_vec(&oct["hmin_10_3"]), 1e-12, "imhmin 3");

    // uint8 preservation
    e.execute("u_mask = uint8([10 50 10; 10 80 10; 10 50 10]);")
        .unwrap();
    assert_eq!(text(&mut e, "class(imhmax(u_mask, 20))"), "uint8");
    assert_eq!(text(&mut e, "class(imhmin(u_mask, 20))"), "uint8");
    let (_, uhmax) = eval(&mut e, "imhmax(u_mask, 20)");
    let (_, uhmin) = eval(&mut e, "imhmin(u_mask, 20)");
    assert_close(&uhmax, &json_vec(&oct["u_hmax"]), 0.0, "uint8 imhmax");
    assert_close(&uhmin, &json_vec(&oct["u_hmin"]), 0.0, "uint8 imhmin");

    assert!(error("imhmax([1 2; 3 4], -1)").contains("nonnegative"));
    assert!(error("imhmin([1 2; 3 4], -0.5)").contains("nonnegative"));
}

#[test]
fn imextendedmax_and_imextendedmin() {
    let oct = octave();
    let py = python();
    let mut e = run(SETUP_10X10);

    assert_eq!(text(&mut e, "class(imextendedmax(I10, 6))"), "logical");
    assert_eq!(text(&mut e, "class(imextendedmin(I10, 3))"), "logical");

    let (_, emax) = eval(&mut e, "imextendedmax(I10, 6)");
    assert_close(&emax, &json_vec(&oct["extmax_10_6"]), 0.0, "oct extmax");
    assert_close(&emax, &json_vec(&py["hmax_10_6"]), 0.0, "py h_maxima");

    let (_, emin) = eval(&mut e, "imextendedmin(I10, 3)");
    assert_close(&emin, &json_vec(&oct["extmin_10_3"]), 0.0, "oct extmin");
    // skimage.morphology.h_minima excludes index 44 (value 2) which merges into the height-3 plateau of imhmin
    let py_hmin = json_vec(&py["hmin_10_3"]);
    assert_eq!(emin[..44], py_hmin[..44]);
    assert_eq!(emin[45..], py_hmin[45..]);

    // H larger than every peak -> constant imhmax -> all true
    let (_, emax_all) = eval(&mut e, "imextendedmax(I10, 15)");
    assert_eq!(emax_all, vec![1.0; 100]);
}

#[test]
fn imimposemin_double_and_uint8() {
    let oct = octave();
    let mut e = run(SETUP_10X10);

    assert_eq!(text(&mut e, "class(imimposemin(I10, bw10))"), "double");
    assert_eq!(
        text(&mut e, "class(imimposemin(uint8(I10), bw10))"),
        "uint8"
    );

    let (_, imp_d) = eval(&mut e, "imimposemin(I10, bw10)");
    let exp_d = json_vec(&oct["imposemin_10_double"]);
    assert_eq!(imp_d.len(), exp_d.len());
    for (i, (&a, &b)) in imp_d.iter().zip(&exp_d).enumerate() {
        if b.is_infinite() {
            assert!(
                a.is_infinite() && a.is_sign_negative(),
                "idx {i}: expected -Inf, got {a}"
            );
        } else {
            assert!((a - b).abs() <= 1e-10, "idx {i}: got {a}, expected {b}");
        }
    }

    let (_, imp_u) = eval(&mut e, "imimposemin(uint8(I10), bw10)");
    assert_close(
        &imp_u,
        &json_vec(&oct["imposemin_10_uint8"]),
        0.0,
        "uint8 imposemin",
    );

    // Minima of imimposemin(I, BW) occur only at BW pixels
    let (_, min_check) = eval(&mut e, "imregionalmin(imimposemin(I10, bw10))");
    let (_, bw_vec) = eval(&mut e, "bw10");
    assert_eq!(min_check, bw_vec);

    assert!(error("imimposemin(ones(10, 10), false(3, 3))").contains("same size"));
}

#[test]
fn custom_connectivity_array_and_errors() {
    let oct = octave();
    let mut e = run("conn_h = logical([0 0 0; 1 1 1; 0 0 0]);
         c_mask = [5 5 5; 1 1 1; 5 5 5];
         c_mark = [5 0 0; 0 0 0; 0 0 0];");
    let (_, c_out) = eval(&mut e, "imreconstruct(c_mark, c_mask, conn_h)");
    assert_close(
        &c_out,
        &json_vec(&oct["custom_conn_reconstruct"]),
        0.0,
        "custom 3x3 conn",
    );

    assert!(
        error("imreconstruct(ones(3), ones(3), logical([1 1 0; 1 1 1; 0 0 1]))")
            .contains("symmetric")
    );
    assert!(
        error("imreconstruct(ones(3), ones(3), logical([0 0 0; 1 0 1; 0 0 0]))").contains("center")
    );
    assert!(error("imreconstruct(ones(3), ones(3), ones(4, 4))").contains("size 3"));
    assert!(error("imreconstruct(ones(3), ones(3), 6)").contains("4 or 8"));

    for name in [
        "conndef",
        "imreconstruct",
        "imregionalmax",
        "imregionalmin",
        "imhmax",
        "imhmin",
        "imextendedmax",
        "imextendedmin",
        "imimposemin",
    ] {
        let (_, ex) = eval(&mut e, &format!("exist('{name}')"));
        assert_eq!(ex, vec![5.0], "exist('{name}') should be 5");
    }
}
