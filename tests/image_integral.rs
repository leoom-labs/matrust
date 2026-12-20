//! Clean-room expected values: direct box sums (cumsum) and NumPy replicas
//! in tool/refs/image/integral.py (Crow 1984; Viola & Jones 2001; Lienhart & Maydt 2002).
use matrust::Engine;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}\n{err}"));
}

fn close(a: &[f64], b: &[f64], tol: f64) {
    assert_eq!(a.len(), b.len());
    for (i, (&x, &y)) in a.iter().zip(b).enumerate() {
        assert!(
            (x - y).abs() <= tol,
            "element {i}: {x} != {y}, tolerance {tol}"
        );
    }
}

fn matrix_data(e: &Engine, name: &str) -> Vec<f64> {
    e.variables[name].data().to_vec()
}

#[test]
fn integral_image_upright_and_rotated_vs_refs() {
    // Reference: direct 2-axis cumsum(cumsum(padded)) for double/uint8/logical/RGB/N-D;
    // NumPy replica (tool/refs/image/integral.py) for 'rotated'.
    let mut e = Engine::default();
    run(
        &mut e,
        "I = reshape(1:12, 3, 4); \
         J = integralImage(I); \
         P = zeros(4, 5); P(2:end, 2:end) = I; R = cumsum(cumsum(P, 1), 2); \
         S = size(J); C = strcmp(class(J), 'double'); \
         U = integralImage(uint8(I)); UC = strcmp(class(U), 'double'); \
         L = integralImage(I > 5); LC = strcmp(class(L), 'double'); \
         PL = zeros(4, 5); PL(2:end, 2:end) = double(I > 5); RL = cumsum(cumsum(PL, 1), 2);",
    );
    assert_eq!(matrix_data(&e, "S"), vec![4., 5.]);
    assert_eq!(e.logical_variables["C"].data(), &[1]);
    assert_eq!(e.logical_variables["UC"].data(), &[1]);
    assert_eq!(e.logical_variables["LC"].data(), &[1]);
    close(&matrix_data(&e, "J"), &matrix_data(&e, "R"), 1e-12);
    close(&matrix_data(&e, "U"), &matrix_data(&e, "R"), 1e-12);
    close(&matrix_data(&e, "L"), &matrix_data(&e, "RL"), 1e-12);

    // RGB (3-D) and 4-D upright integralImage
    run(
        &mut e,
        "RGB = reshape(1:24, 2, 4, 3); \
         Jrgb = integralImage(RGB); Srgb = size(Jrgb); \
         J1 = integralImage(RGB(:,:,1)); J2 = integralImage(RGB(:,:,2)); J3 = integralImage(RGB(:,:,3)); \
         ND = reshape(1:16, 2, 2, 2, 2); Jnd = integralImage(ND); Snd = size(Jnd);",
    );
    assert_eq!(matrix_data(&e, "Srgb"), vec![3., 5., 3.]);
    assert_eq!(matrix_data(&e, "Snd"), vec![3., 3., 2., 2.]);
    let mut expected_rgb = Vec::new();
    expected_rgb.extend(matrix_data(&e, "J1"));
    expected_rgb.extend(matrix_data(&e, "J2"));
    expected_rgb.extend(matrix_data(&e, "J3"));
    close(&matrix_data(&e, "Jrgb"), &expected_rgb, 1e-12);

    // Rotated integralImage vs NumPy replica (tests/fixtures/image/integral_rotated_4x5.txt)
    run(
        &mut e,
        "A = reshape(1:20, 4, 5); JR = integralImage(A, 'rotated'); SR = size(JR); CR = strcmp(class(JR), 'double');",
    );
    assert_eq!(matrix_data(&e, "SR"), vec![5., 6.]);
    assert_eq!(e.logical_variables["CR"].data(), &[1]);
    let expected_rot: Vec<f64> = include_str!("fixtures/image/integral_rotated_4x5.txt")
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    close(&matrix_data(&e, "JR"), &expected_rot, 1e-12);
}

#[test]
fn integral_image3_vs_3axis_cumsum_and_classes() {
    // Reference: direct 3-axis cumsum(cumsum(cumsum(padded, 1), 2), 3).
    let mut e = Engine::default();
    run(
        &mut e,
        "V = reshape(1:24, 2, 3, 4); \
         J = integralImage3(V); S = size(J); C = strcmp(class(J), 'double'); \
         P = zeros(3, 4, 5); P(2:end, 2:end, 2:end) = V; \
         R = cumsum(cumsum(cumsum(P, 1), 2), 3); \
         Ju = integralImage3(uint8(V)); Cu = strcmp(class(Ju), 'double');",
    );
    assert_eq!(matrix_data(&e, "S"), vec![3., 4., 5.]);
    assert_eq!(e.logical_variables["C"].data(), &[1]);
    assert_eq!(e.logical_variables["Cu"].data(), &[1]);
    close(&matrix_data(&e, "J"), &matrix_data(&e, "R"), 1e-12);
    close(&matrix_data(&e, "Ju"), &matrix_data(&e, "R"), 1e-12);
}

#[test]
fn integral_kernel_properties_display_and_methods() {
    // Reference: documented integralKernel properties, read-only behavior, display, rot90/transpose.
    let mut e = Engine::default();
    run(
        &mut e,
        "K = integralKernel([1 1 2 2; 1 3 2 2], [1 -1]); \
         BB = K.BoundingBoxes; W = K.Weights; CF = K.Coefficients; \
         CT = K.Center; SZ = K.Size; OR = strcmp(K.Orientation, 'upright'); \
         CLS = strcmp(class(K), 'integralKernel'); ISK = isa(K, 'integralKernel'); \
         KR = integralKernel([3 1 2 1], 2.5, 'rotated'); \
         SZR = KR.Size; ORR = strcmp(KR.Orientation, 'rotated'); \
         K90 = rot90(K); CF90 = K90.Coefficients; \
         KT = transpose(K); CFT = KT.Coefficients; \
         KT2 = K.'; CFT2 = KT2.Coefficients;",
    );
    assert_eq!(e.logical_variables["CLS"].data(), &[1]);
    assert_eq!(e.logical_variables["ISK"].data(), &[1]);
    assert_eq!(matrix_data(&e, "SZ"), vec![4., 2.]);
    assert_eq!(matrix_data(&e, "CT"), vec![2., 1.]);
    assert_eq!(matrix_data(&e, "W"), vec![1., -1.]);
    assert_eq!(e.logical_variables["OR"].data(), &[1]);
    assert_eq!(
        matrix_data(&e, "CF"),
        vec![1., 1., -1., -1., 1., 1., -1., -1.]
    );
    assert_eq!(matrix_data(&e, "SZR"), vec![3., 3.]);
    assert_eq!(e.logical_variables["ORR"].data(), &[1]);
    assert_eq!(
        matrix_data(&e, "CF90"),
        vec![1., 1., 1., 1., -1., -1., -1., -1.]
    );
    assert_eq!(
        matrix_data(&e, "CFT"),
        vec![1., 1., 1., 1., -1., -1., -1., -1.]
    );
    assert_eq!(matrix_data(&e, "CFT2"), matrix_data(&e, "CFT"));
    assert_eq!(matrix_data(&e, "BB").len(), 8);

    let disp = e.execute("disp(K)").unwrap().output.join("\n");
    assert!(disp.contains("integralKernel with properties"), "{disp}");
    for prop in [
        "BoundingBoxes",
        "Weights",
        "Coefficients",
        "Center",
        "Size",
        "Orientation",
    ] {
        assert!(disp.contains(prop), "missing {prop} in {disp}");
    }

    let ro = e.execute("K.Size = [1 1];").unwrap_err();
    assert!(ro.contains("read-only"), "{ro}");
}

#[test]
fn integral_filter_box_mean_vs_imboxfilt_and_haar_and_rotated() {
    // Reference: imboxfilt interior values for box-mean; direct box sums for Haar-like
    // two-box kernel; NumPy replica (tool/refs/image/integral.py) for rotated kernel.
    let mut e = Engine::default();
    run(
        &mut e,
        "I = reshape(1:80, 8, 10) / 80; \
         B = imboxfilt(I, [3 5]); \
         B_int = B(2:end-1, 3:end-2); \
         Kbox = integralKernel([1 1 5 3], 1/15); \
         Jbox = integralFilter(integralImage(I), Kbox); \
         Sbox = size(Jbox);",
    );
    assert_eq!(matrix_data(&e, "Sbox"), vec![6., 6.]);
    close(&matrix_data(&e, "Jbox"), &matrix_data(&e, "B_int"), 1e-13);

    // Haar-like two-box kernel on 2-D, single, and RGB
    run(
        &mut e,
        "H = reshape(1:30, 5, 6); \
         Khaar = integralKernel([1 1 3 2; 1 3 3 2], [1 -1]); \
         Jhaar = integralFilter(integralImage(H), Khaar); \
         Jsingle = integralFilter(single(integralImage(H)), Khaar); \
         Cs = isa(Jsingle, 'single'); \
         E = zeros(2, 4); \
         for r = 1:2, for c = 1:4, \
             E(r, c) = sum(sum(H(r:r+1, c:c+2))) - sum(sum(H(r+2:r+3, c:c+2))); \
         end, end; \
         RGB = reshape(1:90, 5, 6, 3); \
         Jrgb = integralFilter(integralImage(RGB), Khaar); Srgb = size(Jrgb);",
    );
    close(&matrix_data(&e, "Jhaar"), &matrix_data(&e, "E"), 1e-12);
    assert_eq!(e.logical_variables["Cs"].data(), &[1]);
    assert_eq!(matrix_data(&e, "Srgb"), vec![2., 4., 3.]);

    // Rotated kernel vs NumPy replica (tests/fixtures/image/integral_filter_rotated.txt)
    run(
        &mut e,
        "Rimg = reshape(1:42, 6, 7) * 0.5; \
         intR = integralImage(Rimg, 'rotated'); \
         Krot = integralKernel([3 1 2 1], 2.5, 'rotated'); \
         Jrot = integralFilter(intR, Krot); Srot = size(Jrot);",
    );
    assert_eq!(matrix_data(&e, "Srot"), vec![4., 5.]);
    let expected_rot: Vec<f64> = include_str!("fixtures/image/integral_filter_rotated.txt")
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    close(&matrix_data(&e, "Jrot"), &expected_rot, 1e-12);
}

#[test]
fn integral_documented_validation_and_help_examples() {
    let mut e = Engine::default();
    for (cmd, needle) in [
        ("integralImage([])", "nonempty"),
        ("integralImage(ones(2), 'diagonal')", "orientation"),
        ("integralImage([1i 2])", "complex"),
        ("integralImage3([])", "nonempty"),
        ("integralImage3(ones(2,2,2,2))", "3-D"),
        ("integralKernel([1 1 2], 1)", "N-by-4"),
        ("integralKernel([1 1 0 2], 1)", "positive"),
        ("integralKernel([1 1 2 2], [1 2])", "Weights"),
        ("integralKernel([1 1 2 2], 1, 'bad')", "orientation"),
        (
            "integralFilter(integralImage(ones(2)), integralKernel([1 1 3 3], 1))",
            "smaller",
        ),
        (
            "integralFilter(integralImage(ones(4)), [1 2])",
            "integralKernel",
        ),
    ] {
        let err = e.execute(cmd).unwrap_err();
        assert!(
            err.to_ascii_lowercase()
                .contains(&needle.to_ascii_lowercase()),
            "{cmd} -> {err} (expected {needle})"
        );
    }

    for name in [
        "integralImage",
        "integralImage3",
        "integralKernel",
        "integralFilter",
    ] {
        let page = matrust::help::page(name).unwrap();
        let mut count = 0;
        for example in page.lines().filter_map(|s| s.strip_prefix("Example: ")) {
            run(&mut Engine::default(), example);
            count += 1;
        }
        assert!(count > 0, "{name}");
    }
}

#[test]
fn integral_kernel_rejects_box_overflow() {
    let mut e = Engine::default();
    let err = e
        .execute("integralKernel([-2^63 1 1 1; 1 1 1 1],[1 1])")
        .unwrap_err()
        .to_string();
    assert!(err.contains("box overflow"), "got: {err}");
}
