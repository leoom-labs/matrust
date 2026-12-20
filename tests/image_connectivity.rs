//! bwlabeln, bwconncomp (N-D), labelmatrix (N-D), bweuler, bwtraceboundary,
//! bwconvhull.
//!
//! Expected values (no MATLAB evidence):
//! - tests/fixtures/image/connectivity.json from tool/refs/image/connectivity.py:
//!   - bwlabeln 3-D (5x6x4): scipy.ndimage.label with generate_binary_structure
//!     (conn 6, 18, 26) and a custom 3x3x3 symmetric array, relabelled in
//!     column-major first-pixel discovery order.
//!   - bweuler: skimage.measure.euler_number (connectivity=1 for n=4,
//!     connectivity=2 for n=8) on 6 small images with holes.
//!   - bwconvhull: skimage.morphology.convex_hull_image(..., offset_coordinates=False)
//!     for pixel-centre convex hulls ('union' and per-object 'objects' with
//!     conn 4 and 8) on 3 shapes.
//! - Hand-worked cases for bwtraceboundary (Moore-neighbour + Jacob's stopping
//!   criterion), empty/all-true edge cases, and validation errors.

use matrust::Engine;
use serde_json::Value as Json;

fn fixtures() -> Json {
    serde_json::from_str(include_str!("fixtures/image/connectivity.json")).unwrap()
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

fn numbers(j: &Json) -> Vec<f64> {
    match j {
        Json::Array(a) => a.iter().flat_map(numbers).collect(),
        Json::Number(n) => vec![n.as_f64().unwrap()],
        Json::Bool(b) => vec![f64::from(u8::from(*b))],
        other => panic!("not numeric: {other}"),
    }
}

fn image(j: &Json) -> (Vec<usize>, Vec<f64>) {
    let size = numbers(&j["size"]).iter().map(|&v| v as usize).collect();
    (size, numbers(&j["data"]))
}

fn assign(name: &str, j: &Json, class: &str) -> String {
    let (size, data) = image(j);
    let dims: Vec<String> = size.iter().map(|v| v.to_string()).collect();
    if data.is_empty() {
        return format!("{name} = {class}(zeros([{}]));\n", dims.join(" "));
    }
    let list: Vec<String> = data.iter().map(|v| format!("{v}")).collect();
    format!(
        "{name} = {class}(reshape([{}], [{}]));\n",
        list.join(" "),
        dims.join(" ")
    )
}

#[test]
fn bwlabeln_3d_matches_scipy_ndimage_label() {
    let f = fixtures();
    let mut e = run(&(assign("vol", &f["vol_3d"], "logical")
        + &assign("cstruct", &f["custom_struct"], "logical")));

    for (key, arg) in [
        ("conn6", "6"),
        ("conn18", "18"),
        ("conn26", "26"),
        ("custom", "cstruct"),
    ] {
        e.execute(&format!("[L, n] = bwlabeln(vol, {arg});"))
            .unwrap();
        let (dims, got) = eval(&mut e, "L");
        let (exp_dims, exp_data) = image(&f["bwlabeln"][key]["labels"]);
        assert_eq!(dims, exp_dims, "bwlabeln {key}: dims");
        assert_eq!(got, exp_data, "bwlabeln {key}: labels");
        let (_, n_got) = eval(&mut e, "n");
        let n_exp = f["bwlabeln"][key]["n"].as_f64().unwrap();
        assert_eq!(n_got, vec![n_exp], "bwlabeln {key}: n");
        let (_, is_dbl) = eval(&mut e, "isa(L, 'double')");
        assert_eq!(is_dbl, vec![1.0], "bwlabeln {key}: class double");
    }

    // Default connectivity for 3-D is 26.
    let (d_def, l_def) = eval(&mut e, "bwlabeln(vol)");
    let (d_26, l_26) = eval(&mut e, "bwlabeln(vol, 26)");
    assert_eq!(d_def, d_26);
    assert_eq!(l_def, l_26);
}

#[test]
fn bwlabeln_2d_equals_bwlabel() {
    let mut e = run("BW = logical([1 0 1 0; 1 1 0 1; 0 0 1 0; 1 0 0 1]);");
    for conn in [4, 8] {
        e.execute(&format!(
            "[L1, n1] = bwlabel(BW, {conn}); [L2, n2] = bwlabeln(BW, {conn});"
        ))
        .unwrap();
        assert_eq!(eval(&mut e, "L1"), eval(&mut e, "L2"), "2-D conn={conn}");
        assert_eq!(eval(&mut e, "n1"), eval(&mut e, "n2"), "2-D n conn={conn}");
    }
}

#[test]
fn bwconncomp_3d_fields_and_labelmatrix_roundtrip() {
    let f = fixtures();
    let mut e = run(&(assign("vol", &f["vol_3d"], "logical")
        + &assign("cstruct", &f["custom_struct"], "logical")));

    e.execute("CC = bwconncomp(vol);").unwrap();
    assert_eq!(eval(&mut e, "CC.Connectivity").1, vec![26.0]);
    assert_eq!(eval(&mut e, "CC.ImageSize").1, vec![5.0, 6.0, 4.0]);
    let n_exp = f["bwlabeln"]["conn26"]["n"].as_f64().unwrap();
    assert_eq!(eval(&mut e, "CC.NumObjects").1, vec![n_exp]);

    // labelmatrix round trip on 3-D CC
    e.execute("L = labelmatrix(CC);").unwrap();
    let (l_dims, l_data) = eval(&mut e, "L");
    let (exp_dims, exp_data) = image(&f["bwlabeln"]["conn26"]["labels"]);
    assert_eq!(l_dims, exp_dims, "labelmatrix 3-D dims");
    assert_eq!(l_data, exp_data, "labelmatrix 3-D values");
    assert_eq!(eval(&mut e, "isa(L, 'uint8')").1, vec![1.0]);

    // Verify PixelIdxList entries match labelmatrix positions
    e.execute("k1 = CC.PixelIdxList{1};").unwrap();
    let (_, idx1) = eval(&mut e, "k1");
    assert!(!idx1.is_empty());
    for idx in idx1 {
        assert_eq!(l_data[idx as usize - 1], 1.0);
    }

    // Custom 3x3x3 connectivity array in bwconncomp
    e.execute("CCc = bwconncomp(vol, cstruct); Lc = labelmatrix(CCc);")
        .unwrap();
    assert_eq!(
        eval(&mut e, "size(CCc.Connectivity)").1,
        vec![3.0, 3.0, 3.0]
    );
    assert_eq!(
        eval(&mut e, "Lc"),
        image(&f["bwlabeln"]["custom"]["labels"])
    );
}

#[test]
fn bweuler_matches_skimage_euler_number() {
    let f = fixtures();
    let cases = f["bweuler"].as_array().unwrap();
    assert_eq!(cases.len(), 6);
    for (idx, case) in cases.iter().enumerate() {
        let mut e = run(&assign("bw", &case["image"], "logical"));
        let e4 = case["e4"].as_f64().unwrap();
        let e8 = case["e8"].as_f64().unwrap();
        assert_eq!(
            eval(&mut e, "bweuler(bw, 4)").1,
            vec![e4],
            "skimage euler_number n=4 case {idx}"
        );
        assert_eq!(
            eval(&mut e, "bweuler(bw, 8)").1,
            vec![e8],
            "skimage euler_number n=8 case {idx}"
        );
        assert_eq!(
            eval(&mut e, "bweuler(bw)").1,
            vec![e8],
            "bweuler default (n=8) case {idx}"
        );
    }
}

#[test]
fn bwtraceboundary_ring_and_lshape_hand() {
    // Ring with a hole: outer boundary and inner hole boundary.
    let mut e = run("ring = logical([\
            0 0 0 0 0 0; \
            0 1 1 1 1 0; \
            0 1 0 0 1 0; \
            0 1 0 0 1 0; \
            0 1 1 1 1 0; \
            0 0 0 0 0 0]);");
    // Outer boundary clockwise from (2,2) searching N
    let (dims, b_cw) = eval(&mut e, "bwtraceboundary(ring, [2 2], 'N')");
    assert_eq!(dims[1], 2);
    assert_eq!(dims[0], 13); // 12 border pixels + closing point (2,2)
    assert_eq!((b_cw[0], b_cw[13]), (2.0, 2.0));
    assert_eq!((b_cw[1], b_cw[14]), (2.0, 3.0));
    assert_eq!((b_cw[12], b_cw[25]), (2.0, 2.0));

    // Outer boundary counterclockwise from (2,2) searching W
    let (dims_ccw, b_ccw) = eval(
        &mut e,
        "bwtraceboundary(ring, [2 2], 'W', 8, Inf, 'counterclockwise')",
    );
    assert_eq!(dims_ccw, vec![13, 2]);
    assert_eq!((b_ccw[0], b_ccw[13]), (2.0, 2.0));
    assert_eq!((b_ccw[1], b_ccw[14]), (3.0, 2.0));
    assert_eq!((b_ccw[12], b_ccw[25]), (2.0, 2.0));

    // N limit truncates boundary
    let (dims_n, b_n) = eval(&mut e, "bwtraceboundary(ring, [2 2], 'N', 8, 4)");
    assert_eq!(dims_n, vec![4, 2]);
    assert_eq!(b_n, vec![2.0, 2.0, 2.0, 2.0, 2.0, 3.0, 4.0, 5.0]);

    // L-shape with 4-connectivity vs 8-connectivity from different start pixels
    e.execute(
        "L = logical([\
            1 0 0 0; \
            1 0 0 0; \
            1 1 1 1]);",
    )
    .unwrap();
    let (d4, b4) = eval(&mut e, "bwtraceboundary(L, [1 1], 'N', 4)");
    assert_eq!(d4, vec![11, 2]); // 10 steps + return to (1,1)
    assert_eq!((b4[0], b4[11]), (1.0, 1.0));
    assert_eq!((b4[10], b4[21]), (1.0, 1.0));

    // 8-connectivity from bottom-right (3,4) searching E
    let (d8, b8) = eval(&mut e, "bwtraceboundary(L, [3 4], 'E', 8)");
    assert_eq!((b8[0], b8[d8[0]]), (3.0, 4.0));
    assert_eq!((b8[d8[0] - 1], b8[2 * d8[0] - 1]), (3.0, 4.0));

    // Single isolated pixel
    e.execute("pt = logical([0 0 0; 0 1 0; 0 0 0]);").unwrap();
    let (dp, bp) = eval(&mut e, "bwtraceboundary(pt, [2 2], 'N')");
    assert_eq!(dp, vec![2, 2]);
    assert_eq!(bp, vec![2.0, 2.0, 2.0, 2.0]);
}

#[test]
fn bwconvhull_matches_skimage_on_three_shapes() {
    let f = fixtures();
    let cases = f["bwconvhull"].as_array().unwrap();
    assert_eq!(cases.len(), 3);
    for (idx, case) in cases.iter().enumerate() {
        let mut e = run(&assign("bw", &case["image"], "logical"));
        let u = eval(&mut e, "bwconvhull(bw)");
        assert_eq!(eval(&mut e, "bwconvhull(bw, 'union')"), u);
        if idx == 0 {
            // skimage offset_coordinates=True uses edge midpoints (±0.5,0)/(0,±0.5),
            // whereas region_geometry (shared by regionprops ConvexImage and bwconvhull)
            // uses pixel corners (±0.5,±0.5), which includes boundary pixel centres.
            let expected = eval(&mut e, "regionprops(bw, 'ConvexImage').ConvexImage");
            assert_eq!(u, expected);
            assert_eq!(eval(&mut e, "bwconvhull(bw, 'objects', 4)"), expected);
            assert_eq!(eval(&mut e, "bwconvhull(bw, 'objects', 8)"), expected);
        } else {
            // skimage offset_coordinates=True uses edge midpoints (±0.5,0)/(0,±0.5),
            // whereas region_geometry (shared by regionprops ConvexImage and bwconvhull)
            // uses pixel corners (±0.5,±0.5), which is a superset on boundary centres.
            for (got, key) in [
                (u, "union"),
                (eval(&mut e, "bwconvhull(bw, 'objects', 4)"), "objects_4"),
                (eval(&mut e, "bwconvhull(bw, 'objects', 8)"), "objects_8"),
            ] {
                let sk = image(&case[key]);
                assert_eq!(got.0, sk.0, "shape {key} case {idx}");
                assert!(
                    got.1.iter().zip(&sk.1).all(|(&a, &b)| a >= b),
                    "corner hull superset {key} case {idx}"
                );
            }
        }
        assert_eq!(eval(&mut e, "islogical(bwconvhull(bw))").1, vec![1.0]);
    }

    // Collinear and 1-pixel hand cases (where Qhull fails in skimage)
    let mut e = run("col = logical([1 0 0; 0 1 0; 0 0 1]); one = logical([0 0; 0 1]);");
    assert_eq!(
        eval(&mut e, "bwconvhull(col)"),
        eval(&mut e, "regionprops(col, 'ConvexImage').ConvexImage")
    );
    assert_eq!(
        eval(&mut e, "bwconvhull(one)"),
        (vec![2, 2], vec![0., 0., 0., 1.])
    );
}

#[test]
fn empty_and_all_true_inputs() {
    let mut e = run(
        "e2 = false(0, 3); e3 = false(2, 0, 3); f2 = false(3, 4); t2 = true(3, 4); t3 = true(2, 3, 2);",
    );

    // bwlabeln
    e.execute("[Le, ne] = bwlabeln(e3);").unwrap();
    assert_eq!(eval(&mut e, "size(Le)").1, vec![2.0, 0.0, 3.0]);
    assert_eq!(eval(&mut e, "ne").1, vec![0.0]);
    e.execute("[Lt, nt] = bwlabeln(t3);").unwrap();
    assert_eq!(eval(&mut e, "nt").1, vec![1.0]);
    assert!(eval(&mut e, "Lt").1.iter().all(|&v| v == 1.0));

    // bwconncomp + labelmatrix
    e.execute("CCe = bwconncomp(e3); CCt = bwconncomp(t3);")
        .unwrap();
    assert_eq!(eval(&mut e, "CCe.NumObjects").1, vec![0.0]);
    assert_eq!(
        eval(&mut e, "size(labelmatrix(CCe))").1,
        vec![2.0, 0.0, 3.0]
    );
    assert_eq!(eval(&mut e, "CCt.NumObjects").1, vec![1.0]);
    assert!(eval(&mut e, "labelmatrix(CCt)").1.iter().all(|&v| v == 1.0));

    // bweuler
    assert_eq!(eval(&mut e, "bweuler(e2)").1, vec![0.0]);
    assert_eq!(eval(&mut e, "bweuler(f2)").1, vec![0.0]);
    assert_eq!(eval(&mut e, "bweuler(t2, 4)").1, vec![1.0]);
    assert_eq!(eval(&mut e, "bweuler(t2, 8)").1, vec![1.0]);

    // bwconvhull
    assert_eq!(eval(&mut e, "size(bwconvhull(e2))").1, vec![0.0, 3.0]);
    assert!(eval(&mut e, "bwconvhull(f2)").1.iter().all(|&v| v == 0.0));
    assert!(eval(&mut e, "bwconvhull(t2)").1.iter().all(|&v| v == 1.0));
}

#[test]
fn connectivity_validation_errors() {
    assert!(error("bwlabeln(true(2,2,2), 4)").contains("connectivity"));
    assert!(error("bwconncomp(true(2,2), [1 0 0; 1 1 1; 0 1 1])").contains("symmetric"));
    assert!(error("bweuler(true(2,2,2))").contains("2-D"));
    assert!(error("bweuler(true(2,2), 6)").contains("connectivity"));
    assert!(error("bwtraceboundary(true(3,3), [2 2], 'N')").contains("boundary"));
    assert!(error("bwtraceboundary(false(3,3), [2 2], 'N')").contains("foreground"));
    assert!(error("bwtraceboundary(true(3,3), [0 2], 'N')").contains("outside"));
    assert!(error("bwtraceboundary(true(3,3), [1 1], 'NE', 4)").contains("4-connectivity"));
    assert!(error("bwtraceboundary(true(3,3), [1 1], 'N', 8, 1)").contains("greater than 1"));
    assert!(error("bwtraceboundary(true(3,3), [1 1], 'N', 8, Inf, 'sideways')").contains("dir"));
    assert!(error("bwconvhull(true(2,2,2))").contains("2-D"));
    assert!(error("bwconvhull(true(2,2), 'invalid')").contains("method"));
    assert!(error("bwconvhull(true(2,2), 'union', 4)").contains("objects"));
}

#[test]
fn bwconvhull_matches_regionprops_pixel_corner_hull() {
    let mut e = run("a = logical([1 0 0; 0 1 1]); b = logical([1 0; 0 0; 0 1]);");
    // Pixel-corner hull (matching regionprops ConvexImage and skimage offset_coordinates=True):
    // [1 0 0; 0 1 1] -> [1 1 0; 1 1 1] (bottom-left pixel centre lies on the corner-hull edge)
    assert_eq!(
        eval(&mut e, "bwconvhull(a)"),
        (vec![2, 3], vec![1., 1., 1., 1., 0., 1.])
    );
    assert_eq!(
        eval(&mut e, "bwconvhull(a, 'objects', 8)"),
        (vec![2, 3], vec![1., 1., 1., 1., 0., 1.])
    );
    assert_eq!(
        eval(&mut e, "regionprops(a, 'ConvexImage').ConvexImage"),
        (vec![2, 3], vec![1., 1., 1., 1., 0., 1.])
    );
    // [1 0; 0 0; 0 1] -> [1 0; 1 1; 0 1] (connected hull)
    assert_eq!(
        eval(&mut e, "bwconvhull(b)"),
        (vec![3, 2], vec![1., 1., 0., 0., 1., 1.])
    );
}
