//! 3-D, periodic-line, pair and non-flat structuring elements (`strel`,
//! `offsetstrel`) and the imdilate/imerode 'full' shape, packed images,
//! non-flat elements and 3-D elements.
//!
//! Expected values (never MATLAB):
//! - tests/fixtures/image/strel_nonflat.json from tool/refs/image/strel_nonflat.py
//!   (SciPy `ndimage.grey_dilation`/`grey_erosion` with `structure=` and
//!   `footprint=`, `binary_dilation`, scikit-image `morphology.ball`/`disk`).
//!   Mapping to the documented convention (origin floor((size+1)/2), dilation
//!   max{A(x - b) + h(b)} over the reflected element, erosion
//!   min{A(x + b) - h(b)}, outside pixels -Inf/+Inf): SciPy reflects the
//!   element itself and centres odd sizes at (s-1)/2, so with mode='constant'
//!   and cval=-inf/+inf it matches the definition; the script asserts that
//!   against a direct implementation for every case (odd elements only).
//!   uint8 results are computed in float64 and saturated to 0..255.
//!   'full' results come from the script's direct implementation (SciPy has
//!   no 'full' mode).
//! - Hand-worked cases from the doc definitions, marked "hand".
use matrust::Engine;
use serde_json::Value as Json;

fn refs() -> Json {
    serde_json::from_str(include_str!("fixtures/image/strel_nonflat.json")).unwrap()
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

/// Size and column-major data of `expr` as double.
fn eval(e: &mut Engine, expr: &str) -> (Vec<usize>, Vec<f64>) {
    if let Err(err) = e.execute(&format!("tq_ = double({expr});")) {
        panic!("{expr}\n{err}");
    }
    let m = e.variables.get("tq_").expect("tq_").clone();
    (m.dims().to_vec(), m.data().to_vec())
}

fn text(e: &mut Engine, expr: &str) -> String {
    e.execute(&format!("tq_ = double({expr});")).unwrap();
    e.variables["tq_"]
        .data()
        .iter()
        .map(|&c| char::from_u32(c as u32).unwrap())
        .collect()
}

/// Fixture array: (size, column-major data) with +-1e308 meaning +-Inf.
fn fixture(j: &Json, key: &str) -> (Vec<usize>, Vec<f64>) {
    let a = &j[key];
    let size = a["size"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as usize)
        .collect();
    let data = a["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            let x = v.as_f64().unwrap();
            if x >= 1e308 {
                f64::INFINITY
            } else if x <= -1e308 {
                f64::NEG_INFINITY
            } else {
                x
            }
        })
        .collect();
    (size, data)
}

/// `name = class(reshape([...], [size]));`
fn assign(j: &Json, key: &str, name: &str, class: &str) -> String {
    let (size, data) = fixture(j, key);
    let values: Vec<String> = data
        .iter()
        .map(|x| match *x {
            f64::INFINITY => "Inf".into(),
            f64::NEG_INFINITY => "-Inf".into(),
            x => format!("{x:?}"),
        })
        .collect();
    let dims: Vec<String> = size.iter().map(|d| d.to_string()).collect();
    format!(
        "{name} = {class}(reshape([{}], [{}]));",
        values.join(" "),
        dims.join(" ")
    )
}

fn same(e: &mut Engine, expr: &str, j: &Json, key: &str, tol: f64) {
    let (dims, v) = eval(e, expr);
    let (size, want) = fixture(j, key);
    assert_eq!(dims, size, "{expr}: size");
    for (k, (a, b)) in v.iter().zip(&want).enumerate() {
        let ok = a == b || (a - b).abs() <= tol;
        assert!(ok, "{expr}: element {k}: {a} vs {b}");
    }
}

#[test]
fn strel_3d_shapes_match_skimage_footprints() {
    // Reference: skimage.morphology.ball(r) and numpy ones (fixture).
    let j = refs();
    let mut e = run("");
    same(&mut e, "strel('sphere', 2).Neighborhood", &j, "sphere2", 0.);
    same(&mut e, "strel('sphere', 1).Neighborhood", &j, "sphere1", 0.);
    same(&mut e, "strel('cube', 3).Neighborhood", &j, "cube3", 0.);
    same(
        &mut e,
        "strel('cuboid', [2 3 4]).Neighborhood",
        &j,
        "cuboid234",
        0.,
    );
    assert_eq!(eval(&mut e, "strel('sphere', 2).Dimensionality").1, [3.]);
    assert_eq!(eval(&mut e, "strel('cube', 3).Dimensionality").1, [3.]);
    assert_eq!(
        text(&mut e, "class(strel('cube', 3).Neighborhood)"),
        "logical"
    );
    // strel(nhood) and 'arbitrary' keep a 3-D neighbourhood (hand).
    assert_eq!(
        eval(&mut e, "size(strel(true(2, 3, 2)).Neighborhood)").1,
        [2., 3., 2.]
    );
    assert_eq!(
        eval(&mut e, "strel('arbitrary', ones(3, 3, 3)).Dimensionality").1,
        [3.]
    );
    assert_eq!(eval(&mut e, "strel('square', 3).Dimensionality").1, [2.]);
}

#[test]
fn strel_periodicline_and_pair_follow_the_doc_definition() {
    // hand: 'pair' has members at the origin and at OFFSET = [row col]; the
    // neighbourhood is the smallest centred array holding both.
    let mut e = run("");
    let (dims, v) = eval(&mut e, "strel('pair', [2 2]).Neighborhood");
    assert_eq!(dims, [5, 5]);
    let on: Vec<usize> = (0..25).filter(|&k| v[k] == 1.).collect();
    assert_eq!(on, [12, 24]); // (3,3) and (5,5)
    let (dims, v) = eval(&mut e, "strel('pair', [-1 0]).Neighborhood");
    assert_eq!((dims, v), (vec![3, 1], vec![1., 1., 0.]));
    // hand: 'periodicline' has the 2P+1 members k*V, k = -P..P, V = [row col].
    let (dims, v) = eval(&mut e, "strel('periodicline', 2, [1 -2]).Neighborhood");
    assert_eq!(dims, [5, 9]);
    let on: Vec<(usize, usize)> = (0..45)
        .filter(|&k| v[k] == 1.)
        .map(|k| (k % 5 + 1, k / 5 + 1))
        .collect();
    assert_eq!(on, [(5, 1), (4, 3), (3, 5), (2, 7), (1, 9)]);
    assert_eq!(
        eval(&mut e, "strel('periodicline', 0, [3 3]).Neighborhood").1,
        [1.]
    );
}

#[test]
fn ball_heights_exact_for_n0() {
    // Reference: skimage.morphology.disk(3) domain, heights 5*sqrt(1 - r^2/9).
    let j = refs();
    let mut e = run("off = offsetstrel('ball', 3, 5, 0); se = strel('ball', 3, 5, 0);");
    same(&mut e, "off.Offset", &j, "ball_offset", 1e-12);
    same(&mut e, "se.Neighborhood", &j, "ball_disk", 0.);
    assert_eq!(text(&mut e, "class(off)"), "offsetstrel");
    assert_eq!(text(&mut e, "class(se)"), "strel");
    assert_eq!(eval(&mut e, "off.Dimensionality").1, [2.]);
    assert_eq!(eval(&mut e, "isa(off, 'offsetstrel')").1, [1.]);
    // N > 0 is built exactly too (documented approximation not reproduced).
    assert_eq!(
        eval(
            &mut e,
            "isequal(offsetstrel('ball', 3, 5).Offset, off.Offset)"
        )
        .1,
        [1.]
    );
    // offsetstrel(OFFSET) and 'arbitrary' round-trip the offsets (hand).
    assert_eq!(
        eval(
            &mut e,
            "isequal(offsetstrel(off.Offset).Offset, off.Offset)"
        )
        .1,
        [1.]
    );
    assert_eq!(
        eval(
            &mut e,
            "isequal(offsetstrel('arbitrary', off.Offset).Offset, off.Offset)"
        )
        .1,
        [1.]
    );
    let shown = e.execute("off").unwrap().output.join("");
    assert!(shown.contains("offsetstrel with properties"), "{shown}");
    assert!(shown.contains("Offset: [7x7 double]"), "{shown}");
    let shown = e.execute("se").unwrap().output.join("");
    assert!(shown.contains("strel with properties"), "{shown}");
    assert!(!shown.contains("Height"), "{shown}");
}

#[test]
fn nonflat_dilation_erosion_of_a_ramp_match_scipy() {
    // Reference: scipy grey_dilation/grey_erosion(structure=, footprint=).
    let j = refs();
    let setup = assign(&j, "ramp", "A", "double")
        + &assign(&j, "nh", "nh", "logical")
        + &assign(&j, "hh", "hh", "double")
        + "se = strel('arbitrary', nh, hh); off = hh; off(~nh) = -Inf; os = offsetstrel(off);";
    let mut e = run(&setup);
    same(&mut e, "imdilate(A, se)", &j, "ramp_dil", 0.);
    same(&mut e, "imerode(A, se)", &j, "ramp_ero", 0.);
    same(&mut e, "imdilate(A, os)", &j, "ramp_dil", 0.);
    same(&mut e, "imerode(A, os)", &j, "ramp_ero", 0.);
    same(
        &mut e,
        "imdilate(A, offsetstrel('ball', 3, 5, 0))",
        &j,
        "ramp_dil_ball",
        1e-12,
    );
    same(
        &mut e,
        "imerode(A, offsetstrel('ball', 3, 5, 0))",
        &j,
        "ramp_ero_ball",
        1e-12,
    );
    // strel ball equals offsetstrel ball on the same heights.
    same(
        &mut e,
        "imdilate(A, strel('ball', 3, 5, 0))",
        &j,
        "ramp_dil_ball",
        1e-12,
    );
    // Opening with a non-flat element = erosion then dilation (hand composition).
    assert_eq!(
        eval(
            &mut e,
            "isequal(imopen(A, os), imdilate(imerode(A, os), os))"
        )
        .1,
        [1.]
    );
}

#[test]
fn nonflat_uint8_saturates_like_scipy_clipped() {
    // Reference: SciPy in float64, clipped to 0..255.
    let j = refs();
    let setup = assign(&j, "g", "g", "uint8")
        + &assign(&j, "nh", "nh", "logical")
        + &assign(&j, "hh", "hh", "double")
        + "se = strel('arbitrary', nh, 20 * hh);";
    let mut e = run(&setup);
    same(&mut e, "imdilate(g, se)", &j, "g_dil", 0.);
    same(&mut e, "imerode(g, se)", &j, "g_ero", 0.);
    assert_eq!(text(&mut e, "class(imdilate(g, se))"), "uint8");
    // Fractional heights round half away from zero (hand: 10 + 0.5 -> 11).
    assert_eq!(
        eval(&mut e, "imdilate(uint8(10), strel('arbitrary', 1, 0.5))").1,
        [11.]
    );
}

#[test]
fn full_shape_has_size_a_plus_se_minus_one() {
    // Reference: direct definition in tool/refs/image/strel_nonflat.py.
    let j = refs();
    let setup = assign(&j, "ramp", "A", "double")
        + &assign(&j, "nh", "nh", "logical")
        + &assign(&j, "hh", "hh", "double")
        + "B = A(1:4, 1:5);";
    let mut e = run(&setup);
    same(&mut e, "imdilate(B, nh, 'full')", &j, "full_flat_dil", 0.);
    same(&mut e, "imerode(B, nh, 'full')", &j, "full_flat_ero", 0.);
    same(
        &mut e,
        "imdilate(B, strel('arbitrary', nh, hh), 'full')",
        &j,
        "full_dil",
        0.,
    );
    // hand: J(x) = max(I(x-1), I(x), I(x+1)) over x = 0..4 (1-based I).
    assert_eq!(
        eval(&mut e, "imdilate([1 5 2], [1 1 1], 'full')"),
        (vec![1, 5], vec![1., 5., 5., 5., 2.])
    );
    assert_eq!(
        eval(&mut e, "imerode(uint8([1 5 2]), [1 1 1], 'full')"),
        (vec![1, 5], vec![1., 1., 1., 2., 2.])
    );
    assert_eq!(
        eval(&mut e, "size(imdilate(ones(4, 5), ones(2, 3), 'full'))").1,
        [5., 7.]
    );
    assert_eq!(
        eval(&mut e, "isequal(imdilate(B, nh, 'same'), imdilate(B, nh))").1,
        [1.]
    );
}

#[test]
fn packed_morphology_equals_unpacked() {
    // hand: packing commutes with the binary operation (bwpack/bwunpack).
    let mut e = run(
        "BW = mod((1:40)' * (1:7) * 7, 11) > 6; se = [1 1 0; 0 1 1; 0 1 0]; \
         P = bwpack(BW); d = imdilate(P, se, 'ispacked'); r = imerode(P, se, 'ispacked', 40);",
    );
    assert_eq!(text(&mut e, "class(d)"), "uint32");
    assert_eq!(eval(&mut e, "size(d)").1, [2., 7.]);
    assert_eq!(
        eval(&mut e, "isequal(bwunpack(d, 40), imdilate(BW, se))").1,
        [1.]
    );
    assert_eq!(
        eval(&mut e, "isequal(bwunpack(r, 40), imerode(BW, se))").1,
        [1.]
    );
    assert_eq!(
        eval(
            &mut e,
            "isequal(imdilate(BW, se, 'notpacked'), imdilate(BW, se))"
        )
        .1,
        [1.]
    );
}

#[test]
fn three_d_dilation_matches_scipy() {
    // Reference: scipy binary_dilation(structure=skimage ball(1)) and
    // grey_dilation/grey_erosion(footprint=f3) of a uint8 volume.
    let j = refs();
    let setup = assign(&j, "bw3", "bw3", "logical")
        + &assign(&j, "v3", "v3", "uint8")
        + &assign(&j, "f3", "f3", "logical");
    let mut e = run(&setup);
    same(
        &mut e,
        "imdilate(bw3, strel('sphere', 1))",
        &j,
        "bw3_dil",
        0.,
    );
    same(&mut e, "imdilate(v3, f3)", &j, "v3_dil", 0.);
    same(&mut e, "imerode(v3, strel(f3))", &j, "v3_ero", 0.);
    assert_eq!(
        text(&mut e, "class(imdilate(bw3, strel('sphere', 1)))"),
        "logical"
    );
    // A 2-D image with a 3-D element reads only the element's middle plane;
    // 'full' adds the pages (hand).
    assert_eq!(
        eval(&mut e, "imdilate([0 1 0], ones(1, 1, 3))").1,
        [0., 1., 0.]
    );
    assert_eq!(
        eval(&mut e, "size(imdilate([0 1 0], ones(1, 1, 3), 'full'))").1,
        [1., 3., 3.]
    );
}

#[test]
fn errors_name_the_problem() {
    let cases = [
        (
            "imdilate(true(3), strel('ball', 1, 1))",
            "flat structuring element",
        ),
        (
            "imdilate(uint32(5), strel('ball', 1, 1), 'ispacked')",
            "flat 2-D",
        ),
        (
            "imdilate(bwpack(true(3)), ones(3), 'ispacked', 'full')",
            "'same' shape",
        ),
        ("imdilate(magic(3), ones(3), 'ispacked')", "2-D uint32"),
        (
            "imdilate(magic(3), ones(3), 'bogus')",
            "unknown option 'bogus'",
        ),
        ("imerode(magic(3), ones(3), 3)", "expected options"),
        ("imopen(ones(3), ones(3), 'full')", "expected imopen(I, SE)"),
        ("strel('sphere', 200)", "limited to"),
        ("strel('cuboid', [1 2])", "[m n p]"),
        ("strel('pair', [1.5 0])", "two-element integer vector"),
        ("strel('periodicline', 2)", "2 arguments"),
        ("strel('ball', 3, Inf)", "finite"),
        ("strel('arbitrary', [1 1], [0 NaN])", "finite"),
        ("offsetstrel('arbitrary', [1 Inf])", "Inf"),
        ("offsetstrel('ball', 3, 5, 3)", "even"),
        ("offsetstrel('disk', 3)", "unknown shape 'disk'"),
        ("imdilate(1, struct('a', 1))", "strel or offsetstrel"),
    ];
    for (src, want) in cases {
        let msg = error(src);
        assert!(msg.contains(want), "{src}: {msg}");
    }
}
