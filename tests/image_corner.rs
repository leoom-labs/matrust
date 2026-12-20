//! `cornermetric`, `corner`, `gradientweight`, and `graydiffweight`.
//!
//! Reference sources (tool/refs/image/corner_refs.py):
//! - `skimage.feature.corner_harris`, `corner_shi_tomasi`, and `corner_peaks`:
//!   `skimage` computes gradients via Sobel/Gaussian derivatives and smooths the
//!   structure tensor with a Gaussian window (`sigma=1.5`, `truncate=4.0`),
//!   whereas the documented MATLAB `cornermetric` uses `[-1 0 1]` central
//!   differences with replicated borders and separable `fspecial('gaussian', [5 1], 1.5)`
//!   smoothing. Both place the 4 corner maxima of a bright square at the exact
//!   same 1-based `[x y]` coordinates (`[6 6; 15 6; 6 15; 15 15]` for Harris
//!   and `[7 7; 14 7; 7 14; 14 14]` for MinimumEigenvalue / Shi-Tomasi).
//! - Exact numeric values are cross-checked against `tool/refs/image/corner_refs.py`
//!   and hand-derived formulas.
use matrust::Engine;

fn values(e: &mut Engine, expression: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({expression});")).unwrap();
    e.variables["zz__"].data().to_vec()
}

fn run(source: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(source).unwrap();
    e
}

fn error(source: &str) -> String {
    Engine::default().execute(source).unwrap_err().to_string()
}

#[test]
fn cornermetric_constant_image_is_all_zero() {
    // Hand-derived: central difference [-1 0 1] with replicated borders is 0 everywhere.
    let mut e = run("A = 5 * ones(10, 12); B = uint8(42 * ones(8, 8));");
    assert_eq!(values(&mut e, "size(cornermetric(A))"), [10., 12.]);
    assert_eq!(values(&mut e, "all(cornermetric(A) == 0, 'all')"), [1.]);
    assert_eq!(
        values(
            &mut e,
            "all(cornermetric(A, 'MinimumEigenvalue') == 0, 'all')"
        ),
        [1.]
    );
    assert_eq!(values(&mut e, "all(cornermetric(B) == 0, 'all')"), [1.]);
}

#[test]
fn cornermetric_bright_square_peaks_at_four_corners_for_both_methods() {
    // Reference: tool/refs/image/corner_refs.py (matches skimage corner_peaks locations).
    let mut e = run("I = zeros(20, 20); I(6:15, 6:15) = 1;");
    for (method, expected_max, coords) in [
        (
            "Harris",
            0.08970784853845451,
            "C(6,6) C(6,15) C(15,6) C(15,15)",
        ),
        (
            "MinimumEigenvalue",
            0.25675609080881795,
            "C(7,7) C(7,14) C(14,7) C(14,14)",
        ),
    ] {
        e.execute(&format!("C = cornermetric(I, '{method}');"))
            .unwrap();
        let mx = values(&mut e, "max(C(:))")[0];
        assert!((mx - expected_max).abs() < 1e-12, "{method}: {mx}");
        let corners = values(&mut e, &format!("[{coords}]"));
        for v in corners {
            assert!((v - expected_max).abs() < 1e-12, "{method}: {v}");
        }
        assert_eq!(
            values(&mut e, "sum(abs(C(:) - max(C(:))) < 1e-12)"),
            [4.],
            "{method}"
        );
    }
}

#[test]
fn cornermetric_sensitivity_and_filter_coefficients_change_values() {
    // Reference: tool/refs/image/corner_refs.py (k=0.1) and custom 3-tap filter.
    let mut e = run("I = zeros(20, 20); I(6:15, 6:15) = 1;");
    let c_default = values(&mut e, "max(cornermetric(I), [], 'all')")[0];
    let c_k01 = values(
        &mut e,
        "max(cornermetric(I, 'SensitivityFactor', 0.1), [], 'all')",
    )[0];
    assert!((c_k01 - 0.06199758001088673).abs() < 1e-12, "{c_k01}");
    assert!(c_k01 < c_default);

    let c_box = values(
        &mut e,
        "max(cornermetric(I, 'FilterCoefficients', [0.25 0.5 0.25]), [], 'all')",
    )[0];
    assert!((c_box - c_default).abs() > 1e-3, "{c_box} vs {c_default}");
}

#[test]
fn corner_checkerboard_count_order_n_cap_and_quality_level() {
    // Reference: tool/refs/image/corner_refs.py on 24x24 6x6-block checkerboard
    // with row-varying intensities so peak strengths are distinct.
    let mut e = run("I = zeros(24, 24);
         for br = 0:3
             for bc = 0:3
                 if mod(br + bc, 2) == 0
                     I(br*6+1:(br+1)*6, bc*6+1:(bc+1)*6) = 0.25 + 0.25*(br + 1);
                 end
             end
         end");
    let pts = values(&mut e, "corner(I)");
    assert_eq!(values(&mut e, "size(corner(I))"), [9., 2.]);
    // Strongest peak is at (x=7, y=19) = bottom-row intersection.
    assert_eq!(pts[0], 7.);
    assert_eq!(pts[9], 19.);

    // Verify strongest-first ordering against cornermetric at returned [x y].
    e.execute(
        "P = corner(I); M = cornermetric(I);
         v = arrayfun(@(k) M(P(k,2), P(k,1)), 1:size(P,1));",
    )
    .unwrap();
    assert_eq!(values(&mut e, "all(diff(v) <= 0)"), [1.]);

    // N cap limits output rows to N and keeps the N strongest.
    let top2 = values(&mut e, "corner(I, 2)");
    assert_eq!(values(&mut e, "size(corner(I, 2))"), [2., 2.]);
    assert_eq!(top2, [pts[0], pts[1], pts[9], pts[10]]);

    // QualityLevel = 0.5 keeps only the 3 strongest peaks.
    assert_eq!(
        values(&mut e, "size(corner(I, 'QualityLevel', 0.5))"),
        [3., 2.]
    );

    // Constant image returns 0x2 empty matrix.
    assert_eq!(values(&mut e, "size(corner(ones(10, 10)))"), [0., 2.]);
}

#[test]
fn gradientweight_step_edge_sigma_and_cutoff() {
    // Reference: tool/refs/image/corner_refs.py (Gaussian derivative + RolloffFactor=3, WeightCutoff=0.25).
    let mut e = run("I = zeros(20, 20); I(:, 11:20) = 1;");
    let w1 = values(&mut e, "gradientweight(I)");
    // Far from edge (col 1, row 11) -> 1.0; on edge (col 10, row 11) -> WeightCutoff (0.25).
    assert!((w1[10] - 1.0).abs() < 1e-12, "col 1: {}", w1[10]);
    assert!(
        (w1[10 + 9 * 20] - 0.25).abs() < 1e-12,
        "col 10: {}",
        w1[10 + 9 * 20]
    );
    assert!(
        (w1[10 + 7 * 20] - 0.422689).abs() < 1e-5,
        "col 8 sigma=1.5: {}",
        w1[10 + 7 * 20]
    );

    // Larger sigma widens the low-weight band: col 8 drops to WeightCutoff (0.25).
    let w3 = values(&mut e, "gradientweight(I, 3.0)");
    assert!(
        (w3[10 + 7 * 20] - 0.25).abs() < 1e-12,
        "col 8 sigma=3.0: {}",
        w3[10 + 7 * 20]
    );

    // Higher WeightCutoff raises the minimum weight on the edge.
    let wc = values(
        &mut e,
        "min(gradientweight(I, 1.5, 'WeightCutoff', 0.6), [], 'all')",
    )[0];
    assert!((wc - 0.6).abs() < 1e-12, "{wc}");

    // Constant image has all weights = 1.
    assert_eq!(
        values(&mut e, "all(gradientweight(ones(8, 8)) == 1, 'all')"),
        [1.]
    );
}

#[test]
fn graydiffweight_scalar_mask_and_cr_forms() {
    // Reference: hand-derived / tool/refs/image/corner_refs.py on 1x5 ramp.
    let mut e = run("I = [0 0.25 0.5 0.75 1.0];");
    let expected = [
        0.0001,
        1.0 - 0.5f64.sqrt(),
        1.0,
        1.0 - 0.5f64.sqrt(),
        0.0001,
    ];

    // 1. Scalar refGrayVal
    let ws = values(&mut e, "graydiffweight(I, 0.5)");
    for (a, b) in ws.iter().zip(expected.iter()) {
        assert!((a - b).abs() < 1e-12, "{a} vs {b}");
    }

    // 2. Logical mask ref (pixel 3 has value 0.5)
    let wm = values(&mut e, "graydiffweight(I, logical([0 0 1 0 0]))");
    for (a, b) in wm.iter().zip(expected.iter()) {
        assert!((a - b).abs() < 1e-12, "{a} vs {b}");
    }

    // 3. (I, C, R) form (col=3, row=1 has value 0.5)
    let wcr = values(&mut e, "graydiffweight(I, 3, 1)");
    for (a, b) in wcr.iter().zip(expected.iter()) {
        assert!((a - b).abs() < 1e-12, "{a} vs {b}");
    }

    // 4. GrayDifferenceCutoff clips differences >= cutoff to WeightCutoff
    let wcut = values(
        &mut e,
        "graydiffweight(I, 0.5, 'GrayDifferenceCutoff', 0.25, 'WeightCutoff', 0.1)",
    );
    assert!((wcut[0] - 0.1).abs() < 1e-12);
    assert!((wcut[1] - 0.1).abs() < 1e-12);
    assert!((wcut[2] - 1.0).abs() < 1e-12);
}

#[test]
fn corner_and_weight_error_checks() {
    assert!(error("cornermetric(ones(4), 'SensitivityFactor', 0)").contains("SensitivityFactor"));
    assert!(
        error("cornermetric(ones(4), 'SensitivityFactor', 0.25)").contains("SensitivityFactor")
    );
    assert!(error("corner(ones(4), 'QualityLevel', 0)").contains("QualityLevel"));
    assert!(error("corner(ones(4), 'QualityLevel', 1)").contains("QualityLevel"));
    assert!(error("cornermetric(ones(2, 2, 2))").contains("2-D"));
    assert!(error("corner(ones(2, 2, 2))").contains("2-D"));
    assert!(error("gradientweight(ones(2, 2, 2))").contains("2-D"));
    assert!(error("graydiffweight(ones(2, 2, 2), 0)").contains("2-D"));
}
