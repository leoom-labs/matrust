//! poly2mask, roipoly, roicolor, roifilt2, regionfill and axes2pix.
//! Fixtures: bash tool/ref-python.sh tool/refs/image/image_roi_math.py (the documented 5-by-5 subpixel
//! rule built as an explicit lattice path in exact fractions; SciPy sparse spsolve for regionfill;
//! scipy.signal.correlate2d for roifilt2). Small cases are worked by hand from the doc formulas.
use matrust::Engine;
use std::collections::HashMap;

const FIXTURE: &str = include_str!("fixtures/image/image_roi_math.txt");

fn fixture() -> HashMap<&'static str, (usize, usize, Vec<f64>)> {
    FIXTURE
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let mut t = l.split_whitespace();
            let key = t.next().unwrap();
            let r = t.next().unwrap().parse().unwrap();
            let c = t.next().unwrap().parse().unwrap();
            (key, (r, c, t.map(|v| v.parse().unwrap()).collect()))
        })
        .collect()
}

/// MATLAB literal of a fixture array.
fn lit(f: &HashMap<&str, (usize, usize, Vec<f64>)>, key: &str) -> String {
    let (r, c, v) = &f[key];
    let body: Vec<String> = v.iter().map(|x| format!("{x:?}")).collect();
    format!("reshape([{}],{r},{c})", body.join(" "))
}

fn run(e: &mut Engine, source: &str) {
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
}
fn values(e: &mut Engine, source: &str) -> Vec<f64> {
    run(e, &format!("zz__ = double({source});"));
    e.variables["zz__"].data().to_vec()
}
fn text(e: &mut Engine, source: &str) -> String {
    values(e, source)
        .iter()
        .map(|&c| char::from(c as u8))
        .collect()
}
fn close(actual: &[f64], expected: &[f64], tolerance: f64) {
    assert_eq!(actual.len(), expected.len());
    for (i, (&x, &y)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (x - y).abs() <= tolerance || (x.is_nan() && y.is_nan()),
            "at {i}: got {x:.17}, expected {y:.17}, tolerance {tolerance}"
        );
    }
}
fn error(source: &str) -> String {
    Engine::default().execute(source).unwrap_err()
}

const POLYS: &[(&str, usize, usize)] = &[
    ("p_square_int", 4, 4),
    ("p_square_half", 5, 5),
    ("p_triangle", 9, 8),
    ("p_bowtie", 9, 9),
    ("p_outside", 10, 7),
    ("p_concave", 20, 16),
    ("p_closed_diamond", 11, 10),
    ("p_random", 18, 24),
];

#[test]
fn poly2mask_matches_the_subpixel_rule_reference() {
    let f = fixture();
    let mut e = Engine::default();
    for &(key, m, n) in POLYS {
        let x = lit(&f, &format!("{key}_x"));
        let y = lit(&f, &format!("{key}_y"));
        run(&mut e, &format!("BW = poly2mask({x}, {y}, {m}, {n});"));
        assert_eq!(text(&mut e, "class(BW)"), "logical", "{key}");
        assert_eq!(
            values(&mut e, "size(BW)"),
            vec![m as f64, n as f64],
            "{key}"
        );
        assert_eq!(values(&mut e, "BW"), f[key].2, "{key}");
        // Column vectors give the same mask.
        run(&mut e, &format!("B2 = poly2mask({x}', {y}', {m}, {n});"));
        assert_eq!(values(&mut e, "B2"), f[key].2, "{key} columns");
        // Single coordinates that are exact in single precision too.
        if key.starts_with("p_square") || key == "p_bowtie" {
            run(
                &mut e,
                &format!("B3 = poly2mask(single({x}), single({y}), {m}, {n});"),
            );
            assert_eq!(values(&mut e, "B3"), f[key].2, "{key} single");
        }
    }
}

#[test]
fn poly2mask_edge_pixels_and_degenerate_polygons() {
    let mut e = Engine::default();
    // Doc tip: edges on the outer pixel borders cover exactly those pixels.
    run(
        &mut e,
        "BW = poly2mask([1.5 4.5 4.5 1.5], [0.5 0.5 2.5 2.5], 3, 5);",
    );
    assert_eq!(
        values(&mut e, "BW"),
        vec![0., 0., 0., 1., 1., 0., 1., 1., 0., 1., 1., 0., 0., 0., 0.]
    );
    // Pixel centres on the edges: halfway ties go to the upper grid line, so
    // the right/bottom edge pixels are inside and the left/top ones outside
    // (matches Octave image poly2mask and the MathWorks poly2mask Tips example).
    assert_eq!(
        values(&mut e, "poly2mask([2 4 4 2], [1 1 3 3], 3, 4)"),
        vec![0., 0., 0., 0., 0., 0., 0., 1., 1., 0., 1., 1.]
    );
    // Within a fifth of a pixel the vertices snap to the same grid points.
    assert_eq!(
        values(
            &mut e,
            "poly2mask([1.45 3.45 3.45 1.45], [1.05 1.05 3.05 3.05], 4, 4)"
        ),
        values(
            &mut e,
            "poly2mask([1.5 3.5 3.5 1.5], [1.1 1.1 3.1 3.1], 4, 4)"
        )
    );
    for source in [
        "poly2mask([], [], 3, 4)",
        "poly2mask(zeros(1,0), zeros(1,0), 3, 4)",
        "poly2mask([1 3], [1 3], 3, 4)",
        "poly2mask([1 2 3 4], [1 2 3 4], 3, 4)",
        "poly2mask([1 4 4 1], [2 2 2 2], 3, 4)",
        "poly2mask([2 2 2], [2 2 2], 3, 4)",
        "poly2mask([10 20 20], [10 10 20], 3, 4)",
    ] {
        assert_eq!(values(&mut e, source), vec![0.; 12], "{source}");
        assert_eq!(values(&mut e, &format!("size({source})")), vec![3., 4.]);
    }
    assert_eq!(
        values(&mut e, "size(poly2mask([1 3 3], [1 1 3], 0, 5))"),
        vec![0., 5.]
    );
    assert_eq!(
        values(&mut e, "size(poly2mask([1 3 3], [1 1 3], 2, 0))"),
        vec![2., 0.]
    );
    // A polygon covering the whole image.
    assert_eq!(
        values(&mut e, "poly2mask([-1 9 9 -1], [-1 -1 9 9], 2, 3)"),
        vec![1.; 6]
    );
    // Integer-class sizes.
    assert_eq!(
        values(
            &mut e,
            "size(poly2mask([1 3 3], [1 1 3], uint8(4), int16(2)))"
        ),
        vec![4., 2.]
    );
}

#[test]
fn poly2mask_roipoly_and_createmask_match_octave_boundary_ties() {
    // Expected masks generated directly from Octave image package poly2mask
    // via tool/ref-octave.sh in tool/refs/image/image_roi_math.py.
    let f = fixture();
    let mut e = Engine::default();
    for &(key, m, n) in &[
        ("oct_square", 4usize, 4usize),
        ("oct_nonint", 6, 6),
        ("oct_triangle", 7, 7),
        ("oct_concave", 7, 8),
    ] {
        let x = lit(&f, &format!("{key}_x"));
        let y = lit(&f, &format!("{key}_y"));
        let want = &f[key].2;
        assert_eq!(
            values(&mut e, &format!("poly2mask({x}, {y}, {m}, {n})")),
            *want,
            "{key} poly2mask"
        );
        assert_eq!(
            values(&mut e, &format!("roipoly({m}, {n}, {x}, {y})")),
            *want,
            "{key} roipoly"
        );
        run(
            &mut e,
            &format!("px__ = {x}; py__ = {y}; pos = [px__(:), py__(:)];"),
        );
        for class in ["Polygon", "Freehand"] {
            assert_eq!(
                values(
                    &mut e,
                    &format!("createMask(images.roi.{class}('Position', pos), {m}, {n})")
                ),
                *want,
                "{key} {class}"
            );
        }
    }
    // Square [1 3 3 1], [1 1 3 3] in 4x4: rows 2:3, cols 2:3 across all ROI mask paths.
    assert_eq!(
        values(
            &mut e,
            "createMask(images.roi.Rectangle('Position', [1 1 2 2]), 4, 4)"
        ),
        f["oct_square"].2,
        "oct_square Rectangle"
    );
}

#[test]
fn poly2mask_errors() {
    assert!(error("poly2mask([1 NaN 3], [1 2 3], 4, 4)").contains("finite"));
    assert!(error("poly2mask([1 Inf 3], [1 2 3], 4, 4)").contains("finite"));
    assert!(error("poly2mask([1 2 3], [1 2], 4, 4)").contains("same length"));
    assert!(error("poly2mask([1 2; 3 4], [1 2; 3 4], 4, 4)").contains("vector"));
    assert!(error("poly2mask([1 2 3], [1 2 3], -1, 4)").contains("nonnegative integer"));
    assert!(error("poly2mask([1 2 3], [1 2 3], 4, 2.5)").contains("nonnegative integer"));
    assert!(error("poly2mask([1 2 3], [1 2 3], 4)").contains("not enough"));
    assert!(error("poly2mask('abc', [1 2 3], 4, 4)").contains("vector"));
    assert!(error("poly2mask([1 2 3], [1 2 3], 1e6, 1e6)").contains("limit"));
}

#[test]
fn roipoly_coordinate_forms_and_outputs() {
    let mut e = Engine::default();
    run(
        &mut e,
        "x = [1.2 6.4 5.1 2.2]; y = [0.8 1.9 5.7 4.6]; ref = poly2mask(x, y, 6, 7);",
    );
    for (source, class) in [
        ("roipoly(zeros(6,7), x, y)", "double"),
        ("roipoly(uint8(zeros(6,7,3)), x, y)", "uint8"),
        ("roipoly(true(6,7), x, y)", "logical"),
        ("roipoly(6, 7, x, y)", "double"),
        // World limits: column centres 10:10:70, row centres 5:5:30.
        (
            "roipoly([10 70], [5 30], zeros(6,7), 10 + 10*(x-1), 5 + 5*(y-1))",
            "double",
        ),
        // Reversed world limits flip the axes back.
        (
            "roipoly([70 10], [30 5], zeros(6,7), 70 - 10*(x-1), 30 - 5*(y-1))",
            "double",
        ),
    ] {
        let _ = class;
        run(&mut e, &format!("BW = {source};"));
        assert_eq!(text(&mut e, "class(BW)"), "logical", "{source}");
        assert_eq!(values(&mut e, "isequal(BW, ref)"), vec![1.], "{source}");
    }
    // [BW, xi, yi]: closed column vectors in the coordinates given.
    run(&mut e, "[BW, xi, yi] = roipoly(zeros(6,7), x, y);");
    assert_eq!(values(&mut e, "isequal(BW, ref)"), vec![1.]);
    assert_eq!(values(&mut e, "xi"), vec![1.2, 6.4, 5.1, 2.2, 1.2]);
    assert_eq!(values(&mut e, "size(yi)"), vec![5., 1.]);
    assert_eq!(values(&mut e, "yi"), vec![0.8, 1.9, 5.7, 4.6, 0.8]);
    // An already closed polygon keeps its length.
    run(&mut e, "[~, xi, yi] = roipoly(6, 7, [x 1.2], [y 0.8]);");
    assert_eq!(values(&mut e, "numel(xi)"), vec![5.]);
    // [xref, yref, BW, xi, yi].
    run(&mut e, "[xr, yr, BW, xi, yi] = roipoly(zeros(6,7), x, y);");
    assert_eq!(values(&mut e, "xr"), vec![1., 7.]);
    assert_eq!(values(&mut e, "yr"), vec![1., 6.]);
    assert_eq!(values(&mut e, "isequal(BW, ref)"), vec![1.]);
    run(
        &mut e,
        "[xr, yr, BW, xi] = roipoly([10 70], [5 30], zeros(6,7), 10 + 10*(x-1), 5 + 5*(y-1));",
    );
    assert_eq!(values(&mut e, "[xr yr]"), vec![10., 70., 5., 30.]);
    close(&values(&mut e, "xi'"), &[12., 64., 51., 22., 12.], 1e-12);
    // Empty and degenerate polygons.
    assert_eq!(values(&mut e, "nnz(roipoly(zeros(6,7), [], []))"), vec![0.]);
    run(&mut e, "[BW, xi] = roipoly(zeros(3,3), [], []);");
    assert_eq!(values(&mut e, "numel(xi)"), vec![0.]);
}

#[test]
fn roipoly_interactive_forms_and_errors() {
    for source in [
        "BW = roipoly",
        "BW = roipoly(zeros(6,7))",
        "BW = roipoly([1 7], [1 6], zeros(6,7))",
    ] {
        let message = error(source);
        assert!(message.contains("interactive"), "{source}: {message}");
        assert!(message.contains("desktop figure"), "{source}: {message}");
    }
    assert!(error("roipoly(zeros(3), [1 2])").contains("roipoly(I, xi, yi)"));
    assert!(error("roipoly(zeros(3), [1 2 3], [1 2])").contains("interactive"));
    assert!(error("roipoly(zeros(3), [1 NaN 3], [1 2 3])").contains("finite"));
    assert!(error("roipoly([1 2 3], [1 2], zeros(3), [1 2 3], [1 2 3])").contains("2-element"));
    assert!(error("roipoly(zeros(3,3,3,2), [1 2 3], [1 2 3])").contains("image"));
    assert!(
        error("[a,b,c,d,f,g] = roipoly(zeros(3), [1 2 3], [1 2 3])").contains("too many output")
    );
    assert!(error("roipoly([5 5], [1 3], zeros(3), [1 2 3], [1 2 3])").contains("pixel range"));
}

#[test]
fn roicolor_range_and_value_forms() {
    let mut e = Engine::default();
    run(&mut e, "A = [0 10 20; 30 40 50; 60 70 80];");
    for class in ["double", "uint8", "int16", "single"] {
        run(&mut e, &format!("B = {class}(A);"));
        run(&mut e, "BW = roicolor(B, 20, 60);");
        assert_eq!(text(&mut e, "class(BW)"), "logical");
        // Column-major: 0 30 60 10 40 70 20 50 80.
        assert_eq!(
            values(&mut e, "BW"),
            vec![0., 1., 1., 0., 1., 0., 1., 1., 0.],
            "{class}"
        );
        assert_eq!(
            values(&mut e, "roicolor(B, [10 80 55 40])"),
            vec![0., 0., 0., 1., 1., 0., 0., 0., 1.],
            "{class}"
        );
    }
    assert_eq!(values(&mut e, "roicolor(A, 60, 20)"), vec![0.; 9]);
    assert_eq!(values(&mut e, "roicolor(A, [])"), vec![0.; 9]);
    assert_eq!(
        values(&mut e, "roicolor(logical([1 0; 0 1]), 1)"),
        vec![1., 0., 0., 1.]
    );
    assert_eq!(
        values(&mut e, "roicolor(logical([1 0; 0 1]), 0, 0)"),
        vec![0., 1., 1., 0.]
    );
    // ismember: NaN matches nothing; -0 equals 0.
    assert_eq!(
        values(&mut e, "roicolor([NaN 0 -0 2], [NaN 0])"),
        vec![0., 1., 1., 0.]
    );
    assert_eq!(
        values(&mut e, "roicolor([NaN 0 2], -Inf, Inf)"),
        vec![0., 1., 1.]
    );
    assert_eq!(
        values(&mut e, "size(roicolor(zeros(2,3,2), 0))"),
        vec![2., 3., 2.]
    );
    assert!(error("roicolor([1 2 3])").contains("not enough"));
    assert!(error("roicolor([1 2 3], [1 2], 3)").contains("scalar"));
    assert!(error("roicolor([1 2 3], [1 2; 3 4])").contains("vector"));
    assert!(error("roicolor({1}, 1)").contains("numeric"));
}

#[test]
fn roifilt2_filter_form_matches_scipy() {
    let f = fixture();
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "I = {}; M = logical({}); h3 = {}; h24 = {};",
            lit(&f, "ff_img"),
            lit(&f, "ff_mask"),
            lit(&f, "ff_h3"),
            lit(&f, "ff_h24")
        ),
    );
    for (h, key) in [("h3", "ff_out3"), ("h24", "ff_out24")] {
        run(&mut e, &format!("J = roifilt2({h}, I, M);"));
        assert_eq!(text(&mut e, "class(J)"), "double");
        close(&values(&mut e, "J"), &f[&*format!("{key}_double")].2, 1e-12);
        run(&mut e, &format!("J = roifilt2({h}, uint8(I), double(M));"));
        assert_eq!(text(&mut e, "class(J)"), "uint8");
        assert_eq!(values(&mut e, "J"), f[&*format!("{key}_uint8")].2, "{key}");
    }
    // Mask all false leaves I; all true is imfilter.
    assert_eq!(
        values(&mut e, "isequal(roifilt2(h3, I, false(7,8)), I)"),
        vec![1.]
    );
    close(
        &values(&mut e, "roifilt2(h3, I, true(7,8)) - imfilter(I, h3)"),
        &[0.; 56],
        1e-12,
    );
    // Logical image keeps its class.
    assert_eq!(
        text(&mut e, "class(roifilt2(ones(3), I > 128, M))"),
        "logical"
    );
}

#[test]
fn roifilt2_function_form() {
    let mut e = Engine::default();
    run(&mut e, "I = uint8(magic(4)); M = logical(eye(4));");
    run(&mut e, "J = roifilt2(I, M, @(x) x * 3);");
    assert_eq!(text(&mut e, "class(J)"), "uint8");
    assert_eq!(values(&mut e, "J"), values(&mut e, "I + uint8(M) .* I * 2"));
    // J takes the class of fun's output.
    run(&mut e, "J = roifilt2(I, M, @(x) double(x) / 2);");
    assert_eq!(text(&mut e, "class(J)"), "double");
    assert_eq!(
        values(&mut e, "J"),
        values(&mut e, "double(I) .* (1 - M/2)")
    );
    assert_eq!(
        text(&mut e, "class(roifilt2(magic(4), M, @(x) uint8(x)))"),
        "uint8"
    );
    assert!(error("roifilt2(magic(4), eye(4), @(x) x(1:2,:))").contains("same size"));
    assert!(error("roifilt2(magic(4), eye(4), 'sqrt')").contains("function handle"));
    assert!(error("roifilt2(ones(3), magic(4), eye(3))").contains("same size"));
    assert!(error("roifilt2(ones(3), ones(4,4,3), true(4))").contains("2-D"));
    assert!(error("roifilt2([], magic(4), true(4))").contains("empty"));
    assert!(error("roifilt2(ones(3), magic(4))").contains("not enough"));
}

#[test]
fn regionfill_matches_scipy_laplace_solve() {
    let f = fixture();
    let mut e = Engine::default();
    for key in ["rf", "rf2"] {
        run(
            &mut e,
            &format!(
                "I = {}; M = {};",
                lit(&f, &format!("{key}_img")),
                lit(&f, &format!("{key}_mask"))
            ),
        );
        run(&mut e, "J = regionfill(I, M);");
        assert_eq!(text(&mut e, "class(J)"), "double");
        close(&values(&mut e, "J"), &f[&*format!("{key}_out")].2, 1e-10);
        run(&mut e, "J = regionfill(single(I), logical(M));");
        assert_eq!(text(&mut e, "class(J)"), "single");
        close(&values(&mut e, "J"), &f[&*format!("{key}_out")].2, 1e-5);
    }
    // Polygon form on uint8.
    run(
        &mut e,
        &format!(
            "I = uint8({}); J = regionfill(I, {}, {});",
            lit(&f, "rf3_img"),
            lit(&f, "rf3_x"),
            lit(&f, "rf3_y")
        ),
    );
    assert_eq!(text(&mut e, "class(J)"), "uint8");
    assert_eq!(values(&mut e, "J"), f["rf3_out"].2);
}

#[test]
fn regionfill_edge_cases_and_errors() {
    let mut e = Engine::default();
    run(&mut e, "I = magic(5);");
    assert_eq!(
        values(&mut e, "isequal(regionfill(I, false(5)), I)"),
        vec![1.]
    );
    // No unmasked pixel: there is no boundary, so I comes back unchanged.
    assert_eq!(
        values(&mut e, "isequal(regionfill(I, true(5)), I)"),
        vec![1.]
    );
    // One pixel: the mean of its 4 neighbours; a corner pixel has two.
    run(
        &mut e,
        "J = regionfill(I, [0 0 0 0 0; 0 0 0 0 0; 0 0 1 0 0; 0 0 0 0 0; 0 0 0 0 0]);",
    );
    close(
        &values(&mut e, "J(3,3)"),
        &[(7. + 19. + 6. + 20.) / 4.],
        1e-12,
    );
    run(&mut e, "J = regionfill(I, [1 0 0 0 0; zeros(4,5)]);");
    close(&values(&mut e, "J(1,1)"), &[(23. + 24.) / 2.], 1e-12);
    // A linear ramp is harmonic away from the image border: filled exactly.
    run(
        &mut e,
        "[X, Y] = meshgrid(1:9, 1:8); R = 2*X - 3*Y; M = false(8,9); M(3:6,3:7) = true;",
    );
    close(&values(&mut e, "regionfill(R, M) - R"), &[0.; 72], 1e-12);
    // Empty polygon: nothing to fill.
    assert_eq!(
        values(&mut e, "isequal(regionfill(I, [], []), I)"),
        vec![1.]
    );
    assert!(error("regionfill(true(3), true(3))").contains("I must be"));
    assert!(error("regionfill(int64(magic(3)), true(3))").contains("I must be"));
    assert!(error("regionfill(ones(3,3,3), true(3))").contains("I must be"));
    assert!(error("regionfill(magic(3), true(4))").contains("same size"));
    assert!(error("regionfill(magic(3), [1 2 3], [1 2])").contains("same length"));
    assert!(error("regionfill(magic(3), [1 NaN 3], [1 2 3])").contains("finite"));
    assert!(error("regionfill(magic(3))").contains("not enough"));
}

#[test]
fn axes2pix_formula_reversed_and_scalar_extents() {
    let mut e = Engine::default();
    // pix = (v - first) * (n - 1) / (last - first) + 1.
    assert_eq!(
        values(&mut e, "axes2pix(10, [1 10], [1 4.5 10])"),
        vec![1., 4.5, 10.]
    );
    assert_eq!(values(&mut e, "axes2pix(10, [10 100], 30)"), vec![3.]);
    assert_eq!(values(&mut e, "axes2pix(10, [100 10], 30)"), vec![8.]);
    // Extrapolation is allowed (no range checks per the doc tips).
    assert_eq!(
        values(&mut e, "axes2pix(10, [10 100], [0 120])"),
        vec![0., 12.]
    );
    // A scalar extent is the first pixel centre with unit spacing; one pixel too.
    assert_eq!(values(&mut e, "axes2pix(10, 5, 7)"), vec![3.]);
    assert_eq!(values(&mut e, "axes2pix(1, [4 9], 6)"), vec![3.]);
    assert_eq!(
        values(&mut e, "size(axes2pix(5, [0 1], zeros(2,3)))"),
        vec![2., 3.]
    );
    assert_eq!(
        text(
            &mut e,
            "class(axes2pix(single(5), single([0 1]), single(0.5)))"
        ),
        "single"
    );
    assert_eq!(
        text(&mut e, "class(axes2pix(5, single([0 1]), single(0.5)))"),
        "double"
    );
    assert_eq!(values(&mut e, "axes2pix(5, [0 1], 0.5)"), vec![3.]);
    assert_eq!(values(&mut e, "axes2pix(uint8(5), [0 1], 0.25)"), vec![2.]);
    assert!(error("axes2pix(0, [0 1], 1)").contains("positive integer"));
    assert!(error("axes2pix(2.5, [0 1], 1)").contains("positive integer"));
    assert!(error("axes2pix(5, [], 1)").contains("extent"));
    assert!(error("axes2pix(5, [0 1])").contains("not enough"));
    assert!(error("[a, b] = axes2pix(5, [0 1], 1)").contains("too many output"));
}

#[test]
fn improfile_nearest_bilinear_bicubic_and_world_limits_match_numpy() {
    let f = fixture();
    let mut e = Engine::default();
    let ramp = lit(&f, "ip_ramp");
    let xi = lit(&f, "ip_xi2");
    let yi = lit(&f, "ip_yi2");
    run(&mut e, &format!("I = {ramp}; xi = {xi}; yi = {yi};"));

    // Nearest (default) and explicit 'nearest', 'bilinear', 'bicubic' on 6x7 ramp, 2 segments, n=8.
    run(&mut e, "c_def = improfile(I, xi, yi, 8);");
    run(
        &mut e,
        "[cx, cy, c_near, ox, oy] = improfile(I, xi, yi, 8, 'nearest');",
    );
    assert_eq!(values(&mut e, "size(c_def)"), vec![8., 1.]);
    close(&values(&mut e, "c_def"), &f["ip_2seg_nearest_c"].2, 1e-12);
    close(&values(&mut e, "c_near"), &f["ip_2seg_nearest_c"].2, 1e-12);
    close(&values(&mut e, "cx"), &f["ip_2seg_nearest_cx"].2, 1e-12);
    close(&values(&mut e, "cy"), &f["ip_2seg_nearest_cy"].2, 1e-12);
    close(&values(&mut e, "ox"), &[1.2, 4.7, 6.3], 1e-12);
    close(&values(&mut e, "oy"), &[1.5, 5.1, 2.2], 1e-12);

    run(&mut e, "c_lin = improfile(I, xi, yi, 8, 'bilinear');");
    close(&values(&mut e, "c_lin"), &f["ip_2seg_bilinear_c"].2, 1e-12);

    run(&mut e, "c_cub = improfile(I, xi, yi, 8, 'bicubic');");
    close(&values(&mut e, "c_cub"), &f["ip_2seg_bicubic_c"].2, 1e-12);

    // Bicubic on a non-linear 2-D quadratic surface (Keys a = -0.5).
    run(&mut e, &format!("Q = {};", lit(&f, "ip_quad")));
    run(
        &mut e,
        "cq = improfile(Q, [1.2 6.6], [1.4 5.8], 7, 'bicubic');",
    );
    close(&values(&mut e, "cq"), &f["ip_quad_bicubic"].2, 1e-12);

    // World limits (x, y).
    run(
        &mut e,
        "cw = improfile([10 70], [0 50], I, [10 50 70], [0 40 10], 6, 'bilinear');",
    );
    close(&values(&mut e, "cw"), &f["ip_world_c"].2, 1e-12);
}

#[test]
fn improfile_default_n_rgb_outside_nan_and_plotting() {
    let mut e = Engine::default();
    run(&mut e, "I = reshape(1:42, 6, 7);");

    // Default n on a 1-segment path: ceil(hypot(3.5, 2.5)) + 1 = ceil(4.301) + 1 = 6.
    run(&mut e, "[cx, cy, c] = improfile(I, [1 4.5], [2 4.5]);");
    assert_eq!(values(&mut e, "size(c)"), vec![6., 1.]);
    assert_eq!(values(&mut e, "cx(1)"), vec![1.]);
    assert_eq!(values(&mut e, "cx(end)"), vec![4.5]);
    assert_eq!(values(&mut e, "cy(1)"), vec![2.]);
    assert_eq!(values(&mut e, "cy(end)"), vec![4.5]);

    // RGB uint8 -> n x 1 x 3 double.
    run(
        &mut e,
        "RGB = cat(3, uint8(I), uint8(I + 10), uint8(I + 20));",
    );
    run(
        &mut e,
        "crgb = improfile(RGB, [1 7], [1 6], 5, 'bilinear');",
    );
    assert_eq!(text(&mut e, "class(crgb)"), "double");
    assert_eq!(values(&mut e, "size(crgb)"), vec![5., 1., 3.]);
    close(
        &values(&mut e, "crgb(:,1,2) - crgb(:,1,1)"),
        &[10.; 5],
        1e-12,
    );
    close(
        &values(&mut e, "crgb(:,1,3) - crgb(:,1,1)"),
        &[20.; 5],
        1e-12,
    );

    // Path leaving the image -> NaN rows (1, 4.333, 7.667, 11 on 6x7 image).
    run(&mut e, "cout = improfile(I, [1 11], [1 1], 4);");
    let cout = values(&mut e, "cout");
    assert_eq!(cout[0], 1.);
    assert!(cout[1].is_finite());
    assert!(cout[2].is_nan());
    assert!(cout[3].is_nan());
}

#[test]
fn improfile_headless_and_validation_errors() {
    assert!(error("improfile()").contains("needs the desktop figure"));
    assert!(error("improfile(5)").contains("needs the desktop figure"));
    assert!(error("improfile(ones(4))").contains("needs the desktop figure"));
    assert!(error("improfile([0 1], [0 1], ones(4))").contains("needs the desktop figure"));
    assert!(error("improfile(ones(4), 1, 1)").contains("at least two vertices"));
    assert!(error("improfile(ones(4), [1 2], [1 2 3])").contains("same length"));
    assert!(error("improfile(ones(4), [1 2], [1 2], 0)").contains("positive integer"));
    assert!(error("improfile(ones(4), [1 2], [1 2], 'cubic_bad')").contains("method must be"));
}

#[test]
fn improfile_explicit_n_checks_element_and_workspace_limits() {
    // Even with a 4 GiB workspace, explicit n exceeding MAX_ELEMENTS must fail before allocating.
    let mut e = Engine::default();
    let mut limits = e.limits_active();
    limits.memory_bytes = 4 * 1024 * 1024 * 1024;
    e.limits_set(limits);
    let err = e
        .execute("c = improfile(1, [1 1], [1 1], 2e8);")
        .unwrap_err();
    assert!(err.contains("element limit"), "{err}");

    // Under a 1 MiB workspace, n=30000 grayscale needs 5 simultaneous f64 buffers
    // (cx, cy, px, py, c_data = 1.2 MB > 1 MiB) and must be rejected before allocating.
    let mut e = Engine::default();
    let mut limits = e.limits_active();
    limits.memory_bytes = 1024 * 1024;
    e.limits_set(limits);
    let err = e
        .execute("c = improfile(1, [1 1], [1 1], 30000);")
        .unwrap_err();
    assert!(err.contains("workspace exceeds"), "{err}");
    // Same check for RGB (4 + 3 = 7 simultaneous buffers: 20000 * 7 * 8 = 1.12 MB > 1 MiB).
    let err = e
        .execute("c = improfile(ones(2, 2, 3), [1 2], [1 2], 20000);")
        .unwrap_err();
    assert!(err.contains("workspace exceeds"), "{err}");
}

#[test]
fn roifilt2_work_limit_and_cancellation() {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    // Excessive filter work must be rejected before running.
    let err = error("roifilt2(ones(500), ones(500), true(500))");
    assert!(err.contains("work limit"), "{err}");

    // Input under the 200M work limit (~193M MACs) cancels inside the filtering loop.
    let mut e = Engine::default();
    run(
        &mut e,
        "h = ones(401, 401); I = ones(401, 401); M = false(401, 401); M(:, 1:3) = true;",
    );
    let cancel = e.cancellation();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5));
        cancel.store(true, Ordering::Relaxed);
    });
    let result = e.execute("J = roifilt2(h, I, M);");
    handle.join().unwrap();
    let err = result.unwrap_err();
    assert!(err.to_ascii_lowercase().contains("cancel"), "{err}");
    assert!(!e.variables.contains_key("J"));
    e.cancellation().store(false, Ordering::Relaxed);
}
