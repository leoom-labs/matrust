//! IPT stage 2 piece 22: colorcloud, plotChromaticity, randomAffine2d,
//! randomAffine3d.
//!
//! References (tests/fixtures/image/image_plots_misc.json, written by
//! tool/refs/image/image_plots_misc.py with tool/ref-python.sh):
//! - spectral locus: CIE 1931 2-degree colour matching functions (CIE
//!   015:2018, CVRL ciexyz31_1.csv), chromaticities computed in NumPy;
//! - colorcloud coordinates: NumPy / scikit-image (rgb2hsv) conversions of a
//!   4x4x3 uint8 image;
//! - randomAffine matrices: NumPy products of the documented elementary
//!   transforms in the order stated in the script.
use matrust::{Array, Engine, Matrix};
use serde_json::Value as Json;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_plots_misc.json")).unwrap()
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

fn run(e: &mut Engine, code: &str) {
    if let Err(error) = e.execute(code) {
        panic!("{code}\n  failed: {error}");
    }
}

fn error_has(e: &mut Engine, code: &str, part: &str) {
    match e.execute(code) {
        Ok(_) => panic!("{code}\n  succeeded; expected an error"),
        Err(message) => assert!(
            message.contains(part),
            "{code}\n  error {message:?} does not contain {part:?}"
        ),
    }
}

fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("zz_v = double({expr}); zz_v = zz_v(:)';"));
    matrix(e, "zz_v").data().to_vec()
}

fn close(got: &[f64], want: &[f64], tol: f64, what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: {got:?} vs {want:?}");
    for (g, w) in got.iter().zip(want) {
        assert!(
            (g - w).abs() <= tol * w.abs().max(1.),
            "{what}: {got:?} vs {want:?}"
        );
    }
}

fn floats(j: &Json) -> Vec<f64> {
    j.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}

fn rows(j: &Json) -> Vec<Vec<f64>> {
    j.as_array().unwrap().iter().map(floats).collect()
}

/// Column-major flattening of a row list.
fn column_major(r: &[Vec<f64>]) -> Vec<f64> {
    (0..r[0].len())
        .flat_map(|c| r.iter().map(move |row| row[c]))
        .collect()
}

fn literal(v: &[f64]) -> String {
    v.iter()
        .map(|x| format!("{x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `name` = the child of axes `ax` with Type `kind` (exactly one).
fn child_of_type(e: &mut Engine, ax: &str, kind: &str, name: &str) {
    run(
        e,
        &format!(
            "zz_c = get({ax}, 'Children'); zz_n = 0; for zz_i = 1:numel(zz_c), if strcmp(get(zz_c(zz_i), 'Type'), '{kind}'), {name} = zz_c(zz_i); zz_n = zz_n + 1; end, end; zz_count = zz_n;"
        ),
    );
    assert_eq!(values(e, "zz_count"), vec![1.], "one {kind} child in {ax}");
}

/// `name` = the child of axes `ax` whose DisplayName is `label` (exactly one).
fn named(e: &mut Engine, ax: &str, label: &str, name: &str) {
    run(
        e,
        &format!(
            "zz_c = get({ax}, 'Children'); zz_n = 0; for zz_i = 1:numel(zz_c), try, if strcmp(get(zz_c(zz_i), 'DisplayName'), '{label}'), {name} = zz_c(zz_i); zz_n = zz_n + 1; end, catch, end, end; zz_count = zz_n;"
        ),
    );
    assert_eq!(values(e, "zz_count"), vec![1.], "one child named {label}");
}

fn cloud_engine() -> Engine {
    let f = fixture();
    let mut e = Engine::default();
    run(
        &mut e,
        &format!(
            "I = uint8(reshape([{}], 4, 4, 3));",
            literal(&floats(&f["cloud"]["image"]))
        ),
    );
    e
}

#[test]
fn colorcloud_numpy_coordinates_all_spaces() {
    let f = fixture();
    let mut e = cloud_engine();
    let rgb = rows(&f["cloud"]["rgb"]);
    for (space, labels, tol) in [
        ("rgb", ["R", "G", "B"], 1e-12),
        ("hsv", ["S*V*cos(H)", "S*V*sin(H)", "V"], 1e-12),
        ("ycbcr", ["Cb", "Cr", "Y"], 1e-12),
        ("lab", ["a*", "b*", "L*"], 1e-9),
    ] {
        run(&mut e, &format!("ax = colorcloud(I, '{space}');"));
        child_of_type(&mut e, "ax", "scatter", "s");
        child_of_type(&mut e, "ax", "line", "w");
        let want = rows(&f["cloud"][space]);
        for (j, p) in ["XData", "YData", "ZData"].iter().enumerate() {
            let got = values(&mut e, &format!("get(s, '{p}')"));
            let w: Vec<f64> = want.iter().map(|r| r[j]).collect();
            close(&got, &w, tol, &format!("{space} {p}"));
        }
        let c = values(&mut e, "get(s, 'CData')");
        close(&c, &column_major(&rgb), 1e-12, "CData = pixel colours");
        for (k, l) in ["XLabel", "YLabel", "ZLabel"].iter().zip(labels) {
            run(&mut e, &format!("zz_l = get(get(ax, '{k}'), 'String');"));
            run(&mut e, &format!("assert(strcmp(zz_l, '{l}'));"));
        }
        assert_eq!(values(&mut e, "get(ax, 'View')"), vec![-37.5, 30.]);
    }
    // One new figure per call.
    assert_eq!(values(&mut e, "numel(findobj('Type', 'figure'))"), vec![4.]);
}

#[test]
fn colorcloud_unique_colours_options_and_statement() {
    let mut e = cloud_engine();
    // Repeated pixels are drawn once.
    run(&mut e, "ax = colorcloud(repmat(I, 2, 3)); ");
    child_of_type(&mut e, "ax", "scatter", "s");
    assert_eq!(values(&mut e, "numel(get(s, 'XData'))"), vec![16.]);
    // double input in [0,1] gives the same cloud.
    run(&mut e, "ax2 = colorcloud(double(I) / 255);");
    child_of_type(&mut e, "ax2", "scatter", "s2");
    close(
        &values(&mut e, "get(s2, 'XData')"),
        &values(&mut e, "get(s, 'XData')"),
        1e-15,
        "double vs uint8",
    );
    // Parent figure, BackgroundColor, WireFrameColor 'none', OrbitAxis.
    run(
        &mut e,
        "f = figure; ax3 = colorcloud(I, 'lab', 'Parent', f, 'BackgroundColor', [0 0 0], 'WireFrameColor', 'none', 'OrbitAxis', 'y');",
    );
    assert_eq!(values(&mut e, "get(ax3, 'Parent') == f"), vec![1.]);
    assert_eq!(values(&mut e, "get(ax3, 'Color')"), vec![0., 0., 0.]);
    assert_eq!(values(&mut e, "get(f, 'Color')"), vec![0., 0., 0.]);
    assert_eq!(values(&mut e, "numel(get(ax3, 'Children'))"), vec![1.]);
    run(&mut e, "ax4 = colorcloud(I, 'WireFrameColor', 'r');");
    child_of_type(&mut e, "ax4", "line", "w4");
    assert_eq!(values(&mut e, "get(w4, 'Color')"), vec![1., 0., 0.]);
    // A statement call sets no ans.
    run(
        &mut e,
        "clear ans; colorcloud(I); zz_e = exist('ans', 'var');",
    );
    assert_eq!(values(&mut e, "zz_e"), vec![0.]);
}

#[test]
fn colorcloud_errors() {
    let mut e = cloud_engine();
    error_has(&mut e, "colorcloud(I, 'cmyk')", "colorspace must be");
    error_has(&mut e, "colorcloud(I(:, :, 1))", "M-by-N-by-3");
    error_has(&mut e, "colorcloud()", "not enough input");
    error_has(
        &mut e,
        "colorcloud(I, 'Parent', 3)",
        "Parent must be a figure",
    );
    error_has(&mut e, "colorcloud(I, 'OrbitAxis', 'w')", "OrbitAxis");
    error_has(&mut e, "colorcloud(I, 'Shading', 1)", "unknown parameter");
    error_has(&mut e, "[a, b] = colorcloud(I)", "too many output");
}

#[test]
fn plot_chromaticity_cie1931_locus_limits_and_gamut() {
    let f = fixture();
    let mut e = Engine::default();
    run(&mut e, "figure; plotChromaticity; ax = gca;");
    child_of_type(&mut e, "ax", "line", "l");
    run(&mut e, "im = findobj(ax, 'Type', 'image');");
    assert_eq!(values(&mut e, "numel(im)"), vec![1.], "one image in ax");
    for (p, key) in [("XData", "x"), ("YData", "y")] {
        let mut want = floats(&f["locus"][key]);
        want.push(want[0]);
        let got = values(&mut e, &format!("get(l, '{p}')"));
        close(&got, &want, 1e-12, &format!("locus {key} vs CIE 1931"));
    }
    assert_eq!(values(&mut e, "get(ax, 'XLim')"), vec![0., 0.8]);
    assert_eq!(values(&mut e, "get(ax, 'YLim')"), vec![0., 0.9]);
    // Gamut fill: D65 white (0.3127, 0.3290) is white, a green chromaticity
    // is green-dominant, a point outside the locus is white background.
    run(
        &mut e,
        "C = get(im, 'CData'); px = @(x, y) squeeze(C(floor(y / 0.0025) + 1, floor(x / 0.0025) + 1, :))';",
    );
    close(
        &values(&mut e, "px(0.3127, 0.3290)"),
        &[1., 1., 1.],
        0.02,
        "D65 white",
    );
    let g = values(&mut e, "px(0.2, 0.7)");
    assert!(
        (g[1] - 1.).abs() < 1e-12 && g[0] < 0.5 && g[2] < 0.6,
        "green {g:?}"
    );
    assert_eq!(values(&mut e, "px(0.7, 0.8)"), vec![1., 1., 1.]);
    run(
        &mut e,
        "assert(strcmp(get(get(ax, 'XLabel'), 'String'), 'x'));",
    );
    // h = plotChromaticity has no output.
    error_has(&mut e, "h = plotChromaticity;", "does not return a value");
}

#[test]
fn plot_chromaticity_uv_points_view_parent_and_hold() {
    let f = fixture();
    let mut e = Engine::default();
    run(
        &mut e,
        "figure; ax = gca; plot(ax, 0.1, 0.1, 'r*'); hold(ax, 'on'); plotChromaticity([0.2 0.3], [0.4 0.45], 'ColorSpace', 'uv', 'View', 3, 'BrightnessThreshold', 0.5, 'Parent', ax);",
    );
    // Prior child kept under hold; the hold state is restored.
    run(&mut e, "assert(strcmp(get(ax, 'NextPlot'), 'add'));");
    assert_eq!(
        values(&mut e, "numel(findobj(ax, 'Type', 'line'))"),
        vec![3.]
    );
    named(&mut e, "ax", "Spectral locus", "l");
    named(&mut e, "ax", "Samples", "p");
    for (p, key) in [("XData", "u"), ("YData", "v")] {
        let mut want = floats(&f["locus"][key]);
        want.push(want[0]);
        close(
            &values(&mut e, &format!("get(l, '{p}')")),
            &want,
            1e-12,
            &format!("locus {key}' vs CIE 1931"),
        );
    }
    assert_eq!(values(&mut e, "get(p, 'XData')"), vec![0.2, 0.3]);
    assert_eq!(values(&mut e, "get(p, 'YData')"), vec![0.4, 0.45]);
    assert_eq!(values(&mut e, "get(ax, 'XLim')"), vec![0., 0.7]);
    assert_eq!(values(&mut e, "get(ax, 'YLim')"), vec![0., 0.7]);
    assert_eq!(values(&mut e, "get(ax, 'View')"), vec![-37.5, 30.]);
    // Without hold the axes is replaced and stays unheld.
    run(&mut e, "figure; plot(1:3); plotChromaticity; ax2 = gca;");
    run(&mut e, "assert(strcmp(get(ax2, 'NextPlot'), 'replace'));");
    assert_eq!(
        values(&mut e, "numel(findobj(ax2, 'Type', 'line'))"),
        vec![1.]
    );
}

#[test]
fn plot_chromaticity_errors() {
    let mut e = Engine::default();
    error_has(
        &mut e,
        "plotChromaticity('ColorSpace', 'lab')",
        "ColorSpace",
    );
    error_has(
        &mut e,
        "plotChromaticity('BrightnessThreshold', 2)",
        "BrightnessThreshold",
    );
    error_has(&mut e, "plotChromaticity('View', 4)", "View");
    error_has(&mut e, "plotChromaticity([1 2], 3)", "same length");
    error_has(
        &mut e,
        "plotChromaticity('Parent', 1)",
        "Parent must be an axes",
    );
    error_has(&mut e, "plotChromaticity('Bogus', 1)", "unknown parameter");
}

#[test]
fn random_affine2d_fixed_ranges_match_numpy_composition() {
    let f = fixture();
    let mut e = Engine::default();
    run(
        &mut e,
        "t = randomAffine2d('Rotation', [30 30], 'Scale', [1.5 1.5], 'XShear', [10 10], 'YShear', [-5 -5], 'XTranslation', [3 3], 'YTranslation', [-2 -2]);",
    );
    run(&mut e, "assert(isa(t, 'affinetform2d'));");
    let want = column_major(&rows(&f["affine2d"]["all"]));
    close(&values(&mut e, "t.A"), &want, 1e-12, "composed 2-D");
    run(&mut e, "t = randomAffine2d('Rotation', @() 30);");
    let want = column_major(&rows(&f["affine2d"]["rotation_only"]));
    close(&values(&mut e, "t.A"), &want, 1e-12, "rotation handle");
    run(&mut e, "t = randomAffine2d;");
    assert_eq!(
        values(&mut e, "t.A"),
        vec![1., 0., 0., 0., 1., 0., 0., 0., 1.]
    );
    // XReflection: reflected or not, never anything else; both occur.
    let flip = column_major(&rows(&f["affine2d"]["xreflect"]));
    let (mut flips, mut keeps) = (0, 0);
    run(&mut e, "rng(0);");
    for _ in 0..20 {
        run(&mut e, "t = randomAffine2d('XReflection', true);");
        let a = values(&mut e, "t.A");
        if a == flip {
            flips += 1;
        } else {
            assert_eq!(a, vec![1., 0., 0., 0., 1., 0., 0., 0., 1.]);
            keeps += 1;
        }
    }
    assert!(flips > 0 && keeps > 0, "{flips} {keeps}");
}

#[test]
fn random_affine2d_rng_ranges() {
    let mut e = Engine::default();
    // One engine rand per randomized parameter: rng(0) reproduces.
    run(&mut e, "rng(0); r = rand(1, 3);");
    let r = values(&mut e, "r");
    run(
        &mut e,
        "rng(0); t = randomAffine2d('Rotation', [-10 20], 'Scale', [0.5 2], 'XTranslation', [-4 4]);",
    );
    let a = values(&mut e, "t.A");
    let deg = (-10. + 30. * r[0]).to_radians();
    let k = 0.5 + 1.5 * r[1];
    let tx = -4. + 8. * r[2];
    close(
        &a,
        &[
            k * deg.cos(),
            k * deg.sin(),
            0.,
            -k * deg.sin(),
            k * deg.cos(),
            0.,
            tx,
            0.,
            1.,
        ],
        1e-12,
        "rng(0) draws",
    );
    run(
        &mut e,
        "rng(0); t2 = randomAffine2d('Rotation', [-10 20], 'Scale', [0.5 2], 'XTranslation', [-4 4]);",
    );
    assert_eq!(values(&mut e, "t2.A"), a);
    // Many draws stay within the ranges.
    run(&mut e, "rng(0);");
    for _ in 0..25 {
        run(
            &mut e,
            "t = randomAffine2d('Rotation', [-45 45], 'Scale', [0.8 1.2], 'XTranslation', [-3 5], 'YTranslation', [1 2]); A = t.A;",
        );
        let a = values(&mut e, "A");
        let k = a[0].hypot(a[1]);
        let deg = a[1].atan2(a[0]).to_degrees();
        assert!((0.8..=1.2).contains(&k), "scale {k}");
        assert!((-45. ..=45.).contains(&deg), "rotation {deg}");
        assert!(
            (-3. ..=5.).contains(&a[6]) && (1. ..=2.).contains(&a[7]),
            "{a:?}"
        );
    }
}

#[test]
fn random_affine3d_matches_numpy_and_random_rotation_is_proper() {
    let f = fixture();
    let mut e = Engine::default();
    run(
        &mut e,
        "t = randomAffine3d('Rotation', @() deal([0 0 1], 30), 'Scale', [2 2], 'XShear', [10 10], 'YShear', [-5 -5], 'ZShear', [20 20], 'XTranslation', [1 1], 'YTranslation', [2 2], 'ZTranslation', [3 3]);",
    );
    run(&mut e, "assert(isa(t, 'affinetform3d'));");
    let want = column_major(&rows(&f["affine3d"]["all"]));
    close(&values(&mut e, "t.A"), &want, 1e-12, "composed 3-D");
    run(
        &mut e,
        "t = randomAffine3d('Rotation', @() deal([1 1 0], 45));",
    );
    let want = column_major(&rows(&f["affine3d"]["axis_x"]));
    close(&values(&mut e, "t.A"), &want, 1e-12, "axis [1 1 0]");
    // Random axis and angle: R orthonormal, det 1, angle within the range.
    run(&mut e, "rng(0); r = rand(1, 3);");
    let r = values(&mut e, "r");
    run(
        &mut e,
        "rng(0); t = randomAffine3d('Rotation', [10 40]); R = t.A(1:3, 1:3);",
    );
    close(
        &values(&mut e, "R' * R"),
        &[1., 0., 0., 0., 1., 0., 0., 0., 1.],
        1e-12,
        "orthonormal",
    );
    close(&values(&mut e, "det(R)"), &[1.], 1e-12, "det");
    let angle = values(&mut e, "acosd((trace(R) - 1) / 2)")[0];
    close(&[angle], &[10. + 30. * r[2]], 1e-9, "angle from third draw");
    // Axis from the first two draws (uniform on the sphere).
    let z = 2. * r[0] - 1.;
    let phi = 2. * std::f64::consts::PI * r[1];
    let s = (1. - z * z).sqrt();
    let axis = [s * phi.cos(), s * phi.sin(), z];
    let v = values(&mut e, "R * [1; 0; 0]");
    let th = (10. + 30. * r[2]).to_radians();
    let dot = axis[0];
    let want: Vec<f64> = (0..3)
        .map(|i| {
            let e1 = [1., 0., 0.][i];
            let cross = [0., axis[2], -axis[1]][i];
            e1 * th.cos() + cross * th.sin() + axis[i] * dot * (1. - th.cos())
        })
        .collect();
    close(&v, &want, 1e-12, "Rodrigues about the drawn axis");
}

#[test]
fn random_affine_errors() {
    let mut e = Engine::default();
    error_has(&mut e, "randomAffine2d('Scale', [0 1])", "positive");
    error_has(&mut e, "randomAffine2d('XShear', [-90 0])", "(-90, 90)");
    error_has(
        &mut e,
        "randomAffine2d('Rotation', [10 0])",
        "nondecreasing",
    );
    error_has(&mut e, "randomAffine2d('Rotation', 5)", "2-element");
    error_has(
        &mut e,
        "randomAffine2d('ZShear', [0 1])",
        "unknown parameter",
    );
    error_has(&mut e, "randomAffine2d('XReflection', 2)", "logical scalar");
    error_has(&mut e, "randomAffine2d('Rotation')", "name-value");
    error_has(&mut e, "randomAffine2d('Scale', @() -1)", "positive");
    error_has(&mut e, "[a, b] = randomAffine2d()", "too many output");
    error_has(
        &mut e,
        "randomAffine3d('Rotation', @() deal([0 0 0], 5))",
        "rotation axis",
    );
    error_has(&mut e, "randomAffine3d('ZTranslation', [1 NaN])", "finite");
}
