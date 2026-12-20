//! imresize3, imrotate3 and imcrop3.
//! References: tool/refs/image/image_volume_geom.py writes
//! tests/fixtures/image/image_volume_geom.json. It holds a NumPy separable
//! resampler built from the published kernels (Keys 1981 cubic, triangle, box,
//! Lanczos 2/3), scipy.ndimage.rotate and affine_transform (order 0/1), and a
//! NumPy Keys tricubic sampler at interior voxels. Quarter turns are checked
//! exactly against rot90, flip and permute; imcrop3 against plain indexing.
use matrust::Engine;

fn fixture() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/image/image_volume_geom.json")).unwrap()
}

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}

fn vals(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("zz__ = double({expr});"));
    e.variables["zz__"].data().to_vec()
}

fn yes(e: &mut Engine, expr: &str) {
    assert_eq!(vals(e, expr), vec![1.0], "{expr}");
}

fn nums(v: &serde_json::Value) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}

fn list(v: &[f64]) -> String {
    v.iter()
        .map(|x| format!("{x:?}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn close(got: &[f64], want: &[f64], tol: f64, label: &str) {
    assert_eq!(got.len(), want.len(), "{label}: length");
    for (i, (&a, &b)) in got.iter().zip(want).enumerate() {
        assert!(
            (a - b).abs() <= tol * b.abs().max(1.),
            "{label}[{i}]: {a} != {b} (tol {tol})"
        );
    }
}

fn expect_err(e: &mut Engine, code: &str, needle: &str) {
    let err = e.execute(code).unwrap_err();
    assert!(err.contains(needle), "{code}\n{err}\nmissing {needle}");
}

/// U (8x9x10 uint8), V = double(U)/255, U2 (4x5x3 uint8), S = double(U2)/255, L = U > 128.
fn resize_engine(json: &serde_json::Value) -> Engine {
    let mut e = Engine::default();
    let u = list(&nums(&json["resize"]["U"]));
    let u2 = list(&nums(&json["resize"]["U2"]));
    run(
        &mut e,
        &format!(
            "U = reshape(uint8([{u}]), [8 9 10]); V = double(U)/255; U2 = reshape(uint8([{u2}]), [4 5 3]); S = double(U2)/255; L = U > 128;"
        ),
    );
    e
}

fn check_case(e: &mut Engine, case: &serde_json::Value, tol: f64, source: &str) {
    let expr = case["expr"].as_str().unwrap();
    run(e, &format!("B = {expr};"));
    let dims = nums(&case["dims"]);
    let mut size = vals(e, "size(B)");
    size.resize(3, 1.0);
    assert_eq!(size, dims, "{expr}: size");
    close(
        &vals(e, "B"),
        &nums(&case["want"]),
        tol,
        &format!("{expr} ({source})"),
    );
}

#[test]
fn imresize3_numpy_all_methods_shrink_upscale_and_nan() {
    let json = fixture();
    let source = json["source"].as_str().unwrap();
    let mut e = resize_engine(&json);
    // 8x9x10 -> 5x6x7 and 4x5x3 x1.6 for all seven methods, NaN size entries,
    // per-axis Scale, OutputSize, Antialiasing off, nearest with Antialiasing on.
    let cases = json["resize"]["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 20);
    for case in cases {
        check_case(&mut e, case, 1e-12, source);
        yes(&mut e, "strcmp(class(B), 'double')");
    }
}

#[test]
fn imresize3_classes_uint8_logical_single() {
    let json = fixture();
    let source = json["source"].as_str().unwrap();
    let mut e = resize_engine(&json);
    let classes = json["resize"]["classes"].as_array().unwrap();
    // uint8 rounds half away from zero and saturates; logical thresholds at 0.5;
    // single stores the double result as float32.
    for (case, (class, tol)) in classes.iter().zip([
        ("uint8", 0.),
        ("uint8", 0.),
        ("logical", 0.),
        ("single", 1e-6),
    ]) {
        check_case(&mut e, case, tol, source);
        yes(&mut e, &format!("strcmp(class(B), '{class}')"));
    }
    // A cubic upscale of a step overshoots both ends: uint8 saturates at 0 and 255
    // (the double result rounded half away from zero, as uint8() converts).
    run(
        &mut e,
        "W = zeros(4,4,4); W(:,3:4,:) = 255; D = imresize3(W, 2); B = imresize3(uint8(W), 2);",
    );
    yes(&mut e, "max(D(:)) > 255 && min(D(:)) < 0");
    yes(
        &mut e,
        "isequal(B, uint8(D)) && max(B(:)) == 255 && min(B(:)) == 0 && isa(B, 'uint8')",
    );
}

#[test]
fn imresize3_matches_2d_imresize_and_keeps_identity() {
    let json = fixture();
    let mut e = resize_engine(&json);
    // The same kernels as imresize: one plane, and a plane axis left alone.
    for method in [
        "nearest", "bilinear", "bicubic", "box", "lanczos2", "lanczos3",
    ] {
        let m3 = match method {
            "bilinear" => "linear",
            "bicubic" => "cubic",
            other => other,
        };
        let a = vals(&mut e, &format!("imresize3(V(:,:,3), 0.5, '{m3}')"));
        let b = vals(&mut e, &format!("imresize(V(:,:,3), 0.5, '{method}')"));
        close(&a, &b, 1e-12, &format!("one plane {method}"));
        let a = vals(&mut e, &format!("imresize3(V, [4 6 10], '{m3}')"));
        let b = vals(&mut e, &format!("imresize(V, [4 6], '{method}')"));
        close(&a, &b, 1e-12, &format!("planes kept {method}"));
    }
    // Scale 1 and the input size return V unchanged, in its class.
    yes(
        &mut e,
        "isequal(imresize3(U, 1), U) && isa(imresize3(U, 1), 'uint8')",
    );
    yes(
        &mut e,
        "isequal(imresize3(L, [8 9 10]), L) && islogical(imresize3(L, [8 9 10]))",
    );
    // Name matching ignores case.
    yes(
        &mut e,
        "isequal(imresize3(V, 'OUTPUTSIZE', [5 6 7], 'method', 'Linear'), imresize3(V, [5 6 7], 'linear'))",
    );
    // Two NaN entries: the given entry sets the ratio for both.
    assert_eq!(
        vals(&mut e, "size(imresize3(V, [4 NaN NaN]))"),
        vec![4.0, 5.0, 5.0]
    );
}

#[test]
fn imresize3_error_texts() {
    let mut e = Engine::default();
    run(&mut e, "V = rand(4,5,6);");
    for (code, needle) in [
        ("imresize3(V)", "imresize3: not enough input arguments"),
        (
            "imresize3(V, [1 2])",
            "imresize3: the second argument must be a scale or a [rows cols planes] size",
        ),
        (
            "imresize3(V, [NaN NaN NaN])",
            "imresize3: at least one entry of the output size must be a number",
        ),
        (
            "imresize3(V, [2.5 3 4])",
            "imresize3: the output size must hold positive integers",
        ),
        (
            "imresize3(V, [0 3 4])",
            "imresize3: the output size must hold positive integers",
        ),
        (
            "imresize3(V, -1)",
            "imresize3: the scale must be a positive finite number",
        ),
        (
            "imresize3(V, 2, 'bicubic')",
            "imresize3: unknown method or option 'bicubic'",
        ),
        (
            "imresize3(V, 2, 'Method')",
            "imresize3: the option 'Method' needs a value",
        ),
        (
            "imresize3(V, 2, 'Method', 'spline')",
            "imresize3: unknown method 'spline'",
        ),
        (
            "imresize3(V, 2, 'Antialiasing', [1 0])",
            "imresize3: Antialiasing must be true or false",
        ),
        (
            "imresize3(V, 2, 'Antialiasing', 2)",
            "imresize3: Antialiasing must be true or false",
        ),
        (
            "imresize3(V, 'Scale', [1 2])",
            "imresize3: Scale must be a positive number or a 3-element vector",
        ),
        (
            "imresize3(V, 'OutputSize', [1 2])",
            "imresize3: the output size must be a [rows cols planes] vector",
        ),
        (
            "imresize3(V, 'Method', 'linear')",
            "imresize3: give a scale or an output size",
        ),
        (
            "imresize3(V, 2, 3)",
            "imresize3: options must be method names or name-value pairs",
        ),
        (
            "imresize3(zeros(0,3,3), 2)",
            "imresize3: the volume must not be empty",
        ),
        (
            "imresize3(ones(2,2,2,2), 2)",
            "imresize3: V must be a 3-D volume, not a 4-D array",
        ),
        (
            "imresize3(complex(V, 1), 2)",
            "imresize3: complex volumes are not supported",
        ),
        (
            "imresize3({1}, 2)",
            "imresize3: V must be a numeric or logical volume",
        ),
        ("imresize3(V, 1e9)", "imresize3: the output exceeds the"),
        ("imresize3(V, [5000 5000 5000])", "exceeds the"),
        (
            "imresize3(V, 'Scale', 1e-9)",
            "imresize3: the scale is too small to antialias",
        ),
        ("[a, b] = imresize3(V, 2)", ""),
    ] {
        expect_err(&mut e, code, needle);
    }
}

#[test]
fn imrotate3_quarter_turns_exact_about_each_axis() {
    let mut e = Engine::default();
    run(
        &mut e,
        "V = reshape(mod((1:360)*37, 101), [8 9 5]) / 7; R1 = zeros(9,8,5); R2 = zeros(8,9,5); R3 = zeros(9,8,5); \
         for k = 1:5, R1(:,:,k) = rot90(V(:,:,k)); R2(:,:,k) = rot90(V(:,:,k), 2); R3(:,:,k) = rot90(V(:,:,k), 3); end; \
         Q = V(1:8,1:8,:); RQ = zeros(8,8,5); for k = 1:5, RQ(:,:,k) = rot90(Q(:,:,k)); end",
    );
    // A turn about [0 0 1] is rot90 of every plane, for every method.
    for method in ["nearest", "linear", "cubic"] {
        yes(
            &mut e,
            &format!("isequal(imrotate3(V, 90, [0 0 1], '{method}'), R1)"),
        );
        yes(
            &mut e,
            &format!("isequal(imrotate3(V, 180, [0 0 1], '{method}'), R2)"),
        );
        yes(
            &mut e,
            &format!("isequal(imrotate3(V, 270, [0 0 1], '{method}'), R3)"),
        );
        yes(
            &mut e,
            &format!("isequal(imrotate3(V, -90, [0 0 1], '{method}'), R3)"),
        );
    }
    yes(&mut e, "isequal(imrotate3(V, 450, [0 0 5]), R1)");
    yes(&mut e, "isequal(imrotate3(V, 90, [0 0 1e300]), R1)");
    yes(&mut e, "isequal(imrotate3(V, 90, [0 0 1e-300]), R1)");
    yes(&mut e, "isequal(imrotate3(V, 90, [0 0 -1]), R3)");
    yes(&mut e, "isequal(imrotate3(V, 0, [1 2 3]), V)");
    // About x (columns) and y (rows): out(y,x,z) = V(H+1-z, x, y) and V(y, z, D+1-x).
    yes(
        &mut e,
        "isequal(imrotate3(V, 90, [1 0 0]), permute(V(end:-1:1, :, :), [3 2 1]))",
    );
    yes(
        &mut e,
        "isequal(imrotate3(V, 90, [0 1 0]), permute(V(:, :, end:-1:1), [1 3 2]))",
    );
    yes(
        &mut e,
        "isequal(imrotate3(V, 90, [0 1 0], 'linear', 'loose'), permute(V(:, :, end:-1:1), [1 3 2]))",
    );
    // 'crop' on square planes keeps the turn exact.
    yes(&mut e, "isequal(imrotate3(Q, 90, [0 0 1], 'crop'), RQ)");
    // Classes are kept.
    yes(
        &mut e,
        "isequal(imrotate3(uint8(V*30), 90, [0 0 1]), uint8(R1*30)) && isa(imrotate3(uint8(V*30), 90, [0 0 1]), 'uint8')",
    );
    yes(
        &mut e,
        "isequal(imrotate3(V > 7, 90, [0 0 1], 'linear'), R1 > 7) && islogical(imrotate3(V > 7, 90, [0 0 1], 'linear'))",
    );
    yes(
        &mut e,
        "isequal(imrotate3(single(V), 90, [0 0 1], 'cubic'), single(R1)) && isa(imrotate3(single(V), 90, [0 0 1]), 'single')",
    );
}

#[test]
fn imrotate3_scipy_45_crop_and_oblique_loose() {
    let json = fixture();
    let source = json["source"].as_str().unwrap();
    let rot = &json["rotate"];
    let mut e = Engine::default();
    let v = list(&nums(&rot["V"]));
    run(&mut e, &format!("V = reshape([{v}], [9 11 7]);"));
    let cases = rot["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 10);
    for case in cases {
        let expr = case["expr"].as_str().unwrap();
        run(&mut e, &format!("B = {expr};"));
        assert_eq!(vals(&mut e, "size(B)"), nums(&case["dims"]), "{expr}: size");
        let b = vals(&mut e, "B");
        let picks = case["picks"].as_array().unwrap();
        assert!(picks.len() > 150, "{expr}: too few interior voxels");
        let tol = if expr.contains("cubic") { 1e-11 } else { 1e-12 };
        for p in picks {
            let p = nums(p);
            let got = b[p[0] as usize - 1];
            assert!(
                (got - p[1]).abs() <= tol,
                "{expr} ({source}) at {}: {got} != {}",
                p[0],
                p[1]
            );
        }
    }
}

#[test]
fn imrotate3_fill_values_classes_and_errors() {
    let mut e = Engine::default();
    run(
        &mut e,
        "U = uint8(200*ones(8,9,10)); B = imrotate3(U, 45, [0 0 1], 'FillValues', 7);",
    );
    // The loose box of a 45-degree turn: ceil(9 sin 45 + 8 cos 45) = 13.
    assert_eq!(vals(&mut e, "size(B)"), vec![13.0, 13.0, 10.0]);
    assert_eq!(
        vals(&mut e, "[B(1,1,1) B(7,7,5) B(13,13,10)]"),
        vec![7.0, 200.0, 7.0]
    );
    yes(&mut e, "isa(B, 'uint8')");
    // The fill value is cast to the class first (300 saturates to 255).
    run(
        &mut e,
        "B = imrotate3(U, 45, [0 0 1], 'linear', 'FillValues', 300);",
    );
    assert_eq!(vals(&mut e, "B(1,1,1)"), vec![255.0]);
    run(&mut e, "B = imrotate3(true(5,5,5), 45, [0 0 1], 'linear');");
    assert_eq!(vals(&mut e, "size(B)"), vec![8.0, 8.0, 5.0]);
    assert_eq!(vals(&mut e, "[B(1,1,1) B(4,4,3)]"), vec![0.0, 1.0]);
    yes(&mut e, "islogical(B)");
    yes(
        &mut e,
        "isa(imrotate3(single(ones(4,4,4)), 30, [1 1 1], 'cubic'), 'single')",
    );
    // A constant volume stays constant inside (Keys weights sum to one).
    run(
        &mut e,
        "C = imrotate3(5*ones(9,9,9), 30, [1 2 2], 'cubic', 'crop');",
    );
    assert!(vals(&mut e, "max(max(max(abs(C(4:6,4:6,4:6) - 5))))")[0] < 1e-12);
    // NaN fill for double volumes.
    run(
        &mut e,
        "B = imrotate3(ones(4,4,4), 45, [0 0 1], 'FillValues', NaN);",
    );
    yes(&mut e, "isnan(B(1,1,1)) && B(3,3,2) == 1");
    run(&mut e, "V = rand(4,4,4);");
    for (code, needle) in [
        ("imrotate3(V, 45)", "imrotate3: not enough input arguments"),
        (
            "imrotate3(V, [1 2], [0 0 1])",
            "imrotate3: the angle must be a finite real scalar",
        ),
        (
            "imrotate3(V, Inf, [0 0 1])",
            "imrotate3: the angle must be a finite real scalar",
        ),
        (
            "imrotate3(V, 45, [0 0 0])",
            "imrotate3: the rotation axis w must be a nonzero finite 3-element vector",
        ),
        (
            "imrotate3(V, 45, [1 0])",
            "imrotate3: the rotation axis w must be a nonzero finite 3-element vector",
        ),
        (
            "imrotate3(V, 45, [0 0 1], 'bicubic')",
            "imrotate3: unknown option 'bicubic'",
        ),
        (
            "imrotate3(V, 45, [0 0 1], 'FillValues')",
            "imrotate3: the option 'FillValues' needs a value",
        ),
        (
            "imrotate3(V, 45, [0 0 1], 'FillValues', [1 2])",
            "imrotate3: FillValues must be a numeric scalar",
        ),
        (
            "imrotate3(V, 45, [0 0 1], 3)",
            "imrotate3: options must be text",
        ),
        (
            "imrotate3(zeros(0,2,2), 45, [0 0 1])",
            "imrotate3: the volume must not be empty",
        ),
        (
            "imrotate3(ones(2,2,2,2), 45, [0 0 1])",
            "imrotate3: V must be a 3-D volume, not a 4-D array",
        ),
        (
            "imrotate3(complex(V, 1), 45, [0 0 1])",
            "imrotate3: complex volumes are not supported",
        ),
        (
            "imrotate3('abc', 45, [0 0 1])",
            "imrotate3: V must be a numeric or logical volume",
        ),
    ] {
        expect_err(&mut e, code, needle);
    }
}

#[test]
fn imcrop3_exact_sizes_fractional_clipping_and_classes() {
    let mut e = Engine::default();
    run(&mut e, "V = reshape(1:693, [9 11 7]);");
    // Integer cuboid [x y z w h d]: rows y..y+h, columns x..x+w, planes z..z+d.
    yes(
        &mut e,
        "isequal(imcrop3(V, [2 3 1 3 2 4]), V(3:5, 2:5, 1:5))",
    );
    assert_eq!(
        vals(&mut e, "size(imcrop3(V, [2 3 1 3 2 4]))"),
        vec![3.0, 4.0, 5.0]
    );
    // Fractional: every voxel the cuboid overlaps (voxel k spans k-0.5..k+0.5).
    yes(
        &mut e,
        "isequal(imcrop3(V, [1.6 2.4 2.5 2.2 1.1 0.9]), V(2:3, 2:4, 3))",
    );
    // Touching a voxel edge does not include that voxel.
    yes(
        &mut e,
        "isequal(imcrop3(V, [0.5 0.5 0.5 2 2 2]), V(1:2, 1:2, 1:2))",
    );
    yes(&mut e, "isequal(imcrop3(V, [3 3 3 0 0 0]), V(3, 3, 3))");
    // Clipped to the volume; a cuboid outside gives an empty axis.
    yes(
        &mut e,
        "isequal(imcrop3(V, [-2 -1 0 100 3 100]), V(1:2, :, :))",
    );
    assert_eq!(
        vals(&mut e, "size(imcrop3(V, [20 1 1 2 2 2]))"),
        vec![3.0, 0.0, 3.0]
    );
    // 2-D input is one plane.
    yes(
        &mut e,
        "isequal(imcrop3(magic(5), [2 2 1 1 1 0]), [5 7; 6 13])",
    );
    // Classes are copied exactly (no double round trip).
    run(
        &mut e,
        "I = intmax('int64') - int64(V); C = imcrop3(I, [2 3 1 3 2 4]); tf = isequal(C, I(3:5, 2:5, 1:5)) && isa(C, 'int64');",
    );
    yes(&mut e, "tf");
    run(
        &mut e,
        "C = imcrop3(uint8(V), [1 1 1 1 1 1]); tf = isequal(C, uint8(V(1:2,1:2,1:2))) && isa(C, 'uint8');",
    );
    yes(&mut e, "tf");
    run(
        &mut e,
        "C = imcrop3(V > 300, [2 2 2 3 3 3]); tf = isequal(C, V(2:5,2:5,2:5) > 300) && islogical(C);",
    );
    yes(&mut e, "tf");
    run(
        &mut e,
        "C = imcrop3(single(V), [2 2 2 3 3 3]); tf = isequal(C, single(V(2:5,2:5,2:5))) && isa(C, 'single');",
    );
    yes(&mut e, "tf");
    for (code, needle) in [
        ("imcrop3(V)", "imcrop3: use imcrop3(V, cuboid)"),
        (
            "imcrop3(V, [1 2 3])",
            "imcrop3: the crop window must be a 6-element numeric vector",
        ),
        (
            "imcrop3(V, [1 1 1 Inf 2 2])",
            "imcrop3: the crop window must be a 6-element numeric vector",
        ),
        (
            "imcrop3(V, [1 1 1 -1 2 2])",
            "imcrop3: the cuboid width, height and depth must not be negative",
        ),
        (
            "s.Position = [1 1 1 2 2 2]; imcrop3(V, s)",
            "images.roi.Cuboid objects are not supported",
        ),
        (
            "imcrop3(ones(2,2,2,2), [1 1 1 1 1 1])",
            "imcrop3: V must be a 3-D volume, not a 4-D array",
        ),
        (
            "imcrop3(complex(ones(2,2,2), 1), [1 1 1 1 1 1])",
            "imcrop3: complex volumes are not supported",
        ),
    ] {
        expect_err(&mut e, code, needle);
    }
}

#[test]
fn imresize3_imrotate3_nearest_int64_uint64_exact_bits() {
    // Exact voxel copies (no f64 round trip) for int64/uint64 values above 2^53.
    let mut e = Engine::default();
    run(
        &mut e,
        "a = int64(2^53) + int64(1); b = intmax('int64') - int64(1); \
         V = repmat(a, [2 3 2]); V(2, 2, 1) = b; \
         R = imresize3(V, [4 6 4], 'nearest'); \
         ok_r = isa(R, 'int64') && all(R(:) == a | R(:) == b) && any(R(:) == b) && any(R(:) == a); \
         Rdown = imresize3(V, [1 2 1], 'nearest'); \
         ok_rd = isa(Rdown, 'int64') && all(Rdown(:) == a | Rdown(:) == b); \
         Rot = imrotate3(V, 90, [0 0 1], 'nearest', 'loose'); \
         ok_rot = isa(Rot, 'int64') && all(Rot(:) == a | Rot(:) == b) && sum(Rot(:) == b) == 1; \
         RotF = imrotate3(V, 45, [0 0 1], 'nearest', 'crop', 'FillValues', b); \
         ok_rotf = isa(RotF, 'int64') && all(RotF(:) == a | RotF(:) == b);",
    );
    yes(&mut e, "ok_r");
    yes(&mut e, "ok_rd");
    yes(&mut e, "ok_rot");
    yes(&mut e, "ok_rotf");

    run(
        &mut e,
        "u1 = intmax('uint64') - uint64(3); u2 = intmax('uint64') - uint64(1); \
         U = repmat(u1, [2 2 2]); U(1, 2, 2) = u2; \
         RU = imresize3(U, 2, 'nearest'); \
         ok_ru = isa(RU, 'uint64') && all(RU(:) == u1 | RU(:) == u2) && any(RU(:) == u2); \
         RotU = imrotate3(U, 90, [0 0 1], 'nearest', 'crop'); \
         ok_rotu = isa(RotU, 'uint64') && all(RotU(:) == u1 | RotU(:) == u2) && sum(RotU(:) == u2) == 1;",
    );
    yes(&mut e, "ok_ru");
    yes(&mut e, "ok_rotu");
}
