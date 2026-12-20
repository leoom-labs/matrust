//! Indexed conversions and imtile.
//! Numeric expectations are the constants printed by
//! tool/refs/image/image_index_rest.py (NumPy, documented formulas).
//! octave-cli is not installed here. imtile checks are layout checks.
use matrust::Engine;

fn script(source: &str) -> Engine {
    let mut engine = Engine::default();
    engine
        .execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
    engine
}

fn values(engine: &mut Engine, source: &str) -> Vec<f64> {
    engine
        .execute(&format!("zz__ = double({source});"))
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
    engine.variables["zz__"].data().to_vec()
}

fn num(source: &str) -> Vec<f64> {
    values(&mut Engine::default(), source)
}

fn expect_err(source: &str, needle: &str) {
    let err = Engine::default().execute(source).unwrap_err();
    assert!(err.contains(needle), "{source}\n{err}\nmissing {needle}");
}

#[test]
fn gray2ind_numpy_classes_defaults_and_saturation() {
    // tool/refs/image/image_index_rest.py: g2_c4, map4, g2_tie, g2_default.
    let mut engine = script("[X, map] = gray2ind([0 0.5 1], 4);");
    assert_eq!(values(&mut engine, "X"), vec![0.0, 2.0, 3.0]);
    assert_eq!(values(&mut engine, "isa(X,'uint8')"), vec![1.0]);
    let third = f64::from_bits(0x3fd5_5555_5555_5555);
    let two_thirds = f64::from_bits(0x3fe5_5555_5555_5555);
    let ramp = [0.0, third, two_thirds, 1.0];
    let mut map = Vec::new();
    for _ in 0..3 {
        map.extend_from_slice(&ramp);
    }
    assert_eq!(values(&mut engine, "map"), map);
    assert_eq!(values(&mut engine, "size(map)"), vec![4.0, 3.0]);
    assert_eq!(num("gray2ind([0.25 0.75], 3)"), vec![1.0, 2.0]);
    assert_eq!(num("gray2ind([0 1])"), vec![0.0, 63.0]);
    assert_eq!(num("isa(gray2ind([0 1]),'uint8')"), vec![1.0]);

    let mut engine = script("[X, map] = gray2ind(logical([0 1]));");
    assert_eq!(values(&mut engine, "X"), vec![0.0, 1.0]);
    assert_eq!(
        values(&mut engine, "map"),
        vec![0.0, 1.0, 0.0, 1.0, 0.0, 1.0]
    );
    assert_eq!(num("gray2ind(logical([0 1]), 4)"), vec![0.0, 3.0]);

    assert_eq!(num("gray2ind(uint8([0 128 255]), 2)"), vec![0.0, 1.0, 1.0]);
    assert_eq!(num("gray2ind(uint8([0 127 255]), 2)"), vec![0.0, 0.0, 1.0]);
    assert_eq!(num("gray2ind(uint8([0 128 255]), 4)"), vec![0.0, 2.0, 3.0]);
    assert_eq!(
        num("gray2ind(uint16([0 32767 32768 65535]), 2)"),
        vec![0.0, 0.0, 1.0, 1.0]
    );
    assert_eq!(
        num("gray2ind(int16([-32768 0 32767]), 2)"),
        vec![0.0, 1.0, 1.0]
    );
    assert_eq!(
        num("gray2ind(int16([-32768 0 32767]), 4)"),
        vec![0.0, 2.0, 3.0]
    );
    assert_eq!(num("gray2ind(single([0 0.5 1]), 4)"), vec![0.0, 2.0, 3.0]);
    assert_eq!(num("isa(gray2ind(single([0 1]), 4),'uint8')"), vec![1.0]);

    let mut engine = script("[X, map] = gray2ind([0 1], 257);");
    assert_eq!(values(&mut engine, "X"), vec![0.0, 256.0]);
    assert_eq!(values(&mut engine, "isa(X,'uint16')"), vec![1.0]);
    assert_eq!(values(&mut engine, "size(map)"), vec![257.0, 3.0]);
    assert_eq!(num("gray2ind(2, 16)"), vec![30.0]);
    assert_eq!(num("gray2ind(2, 256)"), vec![255.0]);
    assert_eq!(num("gray2ind(2, 300)"), vec![598.0]);
    assert_eq!(num("isa(gray2ind(1, 300),'uint16')"), vec![1.0]);
    assert_eq!(num("gray2ind([NaN -0.2], 8)"), vec![0.0, 0.0]);
    assert_eq!(num("gray2ind([0 0.5 1], 1)"), vec![0.0, 0.0, 0.0]);

    let mut engine = script("X = gray2ind(reshape(0:7, [2 2 2]) / 7, 8);");
    assert_eq!(
        values(&mut engine, "X"),
        vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]
    );
    assert_eq!(values(&mut engine, "size(X)"), vec![2.0, 2.0, 2.0]);

    let mut engine = script("[X, map] = gray2ind(zeros(0, 3), 4);");
    assert_eq!(values(&mut engine, "size(X)"), vec![0.0, 3.0]);
    assert_eq!(values(&mut engine, "isa(X,'uint8')"), vec![1.0]);
    assert_eq!(values(&mut engine, "size(map)"), vec![4.0, 3.0]);
}

#[test]
fn grayslice_numpy_bins_thresholds_and_wide_levels() {
    // tool/refs/image/image_index_rest.py: gs_n4, gs_n10, gs_u8_*, gs_n255, gs_n256, gs_i16, gs_u16.
    assert_eq!(
        num("grayslice([0 0.1 0.5 0.9 1], 4)"),
        vec![0.0, 0.0, 2.0, 3.0, 3.0]
    );
    assert_eq!(num("isa(grayslice([0 1], 4),'uint8')"), vec![1.0]);
    assert_eq!(num("grayslice([0 0.5 1])"), vec![0.0, 5.0, 9.0]);
    assert_eq!(num("grayslice(single([0 0.5 1]))"), vec![0.0, 5.0, 9.0]);
    assert_eq!(num("grayslice(uint8([0 128 255]), 2)"), vec![0.0, 1.0, 1.0]);
    assert_eq!(
        num("grayslice(uint8([50 100 150 200 255]), [200 100])"),
        vec![0.0, 1.0, 1.0, 2.0, 2.0]
    );
    assert_eq!(
        num("grayslice(uint8([99 100]), [100; 100])"),
        vec![0.0, 2.0]
    );
    assert_eq!(num("grayslice([0 1], 255)"), vec![0.0, 254.0]);
    assert_eq!(num("isa(grayslice([0 1], 255),'uint8')"), vec![1.0]);
    assert_eq!(num("grayslice([0 1], 256)"), vec![0.0, 255.0]);
    assert_eq!(num("isa(grayslice([0 1], 256),'uint8')"), vec![1.0]);
    assert_eq!(num("grayslice([0 1], 257)"), vec![1.0, 257.0]);
    assert_eq!(num("isa(grayslice([0 1], 257),'double')"), vec![1.0]);
    assert_eq!(
        num("grayslice(int16([-32768 0 32767]), [100 32768])"),
        vec![0.0, 2.0, 2.0]
    );
    assert_eq!(
        num("grayslice(int16([-100 0 32767]), 10)"),
        vec![4.0, 5.0, 9.0]
    );
    assert_eq!(
        num("grayslice(uint16([0 32768 65535]), 10)"),
        vec![0.0, 5.0, 9.0]
    );
    assert_eq!(num("grayslice([0 0.2 1], 1)"), vec![0.0, 0.0, 0.0]);
    // 255 vs 256 threshold values: <256 -> uint8 (0-based), >=256 -> double (1-based).
    assert_eq!(
        num("grayslice([0 0.5 1], (1:255)/256)"),
        vec![0.0, 128.0, 255.0]
    );
    assert_eq!(num("isa(grayslice([0 1], (1:255)/256),'uint8')"), vec![1.0]);
    // 256 native thresholds. Script gs_len256: [2, 130, 257], class double.
    assert_eq!(
        num("grayslice([0 0.5 1], (0:255)/256)"),
        vec![2.0, 130.0, 257.0]
    );
    assert_eq!(
        num("isa(grayslice([0 1], (0:255)/256),'double')"),
        vec![1.0]
    );
    let mut engine = script("X = grayslice(zeros(0, 2), 4);");
    assert_eq!(values(&mut engine, "size(X)"), vec![0.0, 2.0]);
    assert_eq!(values(&mut engine, "isa(X,'uint8')"), vec![1.0]);
}

#[test]
fn nnz_nd_arrays() {
    assert_eq!(num("nnz(ones(2, 3, 4))"), vec![24.0]);
    assert_eq!(num("nnz(zeros(2, 3, 4))"), vec![0.0]);
    assert_eq!(num("nnz(true(2, 3, 4))"), vec![24.0]);
    assert_eq!(num("nnz(false(2, 3, 4))"), vec![0.0]);
    assert_eq!(num("nnz(int8(ones(2, 3, 4)))"), vec![24.0]);
    assert_eq!(num("isa(nnz(int8(ones(2, 3, 4))), 'double')"), vec![1.0]);
    assert_eq!(num("nnz(single(ones(2, 3, 4)))"), vec![24.0]);
    assert_eq!(num("isa(nnz(single(ones(2, 3, 4))), 'double')"), vec![1.0]);
    assert_eq!(
        num("nnz(complex(zeros(2, 3, 4), ones(2, 3, 4)))"),
        vec![24.0]
    );
    let mut engine = script("A = zeros(2, 3, 4); A(1, 2, 3) = 5; A(2, 3, 4) = -1;");
    assert_eq!(values(&mut engine, "nnz(A)"), vec![2.0]);
    let mut engine =
        script("Z = complex(zeros(2, 3, 4), zeros(2, 3, 4)); Z(1, 1, 2) = 1i; Z(2, 2, 4) = 3;");
    assert_eq!(values(&mut engine, "nnz(Z)"), vec![2.0]);
    assert_eq!(
        num("isa(nnz(complex(ones(2, 3, 4), zeros(2, 3, 4))), 'double')"),
        vec![1.0]
    );
}

#[test]
fn ind2gray_ntsc_round_trip_and_classes() {
    // tool/refs/image/image_index_rest.py: i2_double, i2_u8, i2_round, i2_u16, roundtrip.
    assert_eq!(num("ind2gray([1 2 3], eye(3))"), vec![0.299, 0.587, 0.114]);
    assert_eq!(
        num("ind2gray(uint8([0 1 2]), eye(3))"),
        vec![76.0, 150.0, 29.0]
    );
    assert_eq!(num("isa(ind2gray(uint8(0), eye(3)),'uint8')"), vec![1.0]);
    assert_eq!(num("ind2gray(uint16(0), [0.5 0.5 0.5])"), vec![32767.0]);
    assert_eq!(
        num("isa(ind2gray(uint16(0), [0.5 0.5 0.5]),'uint16')"),
        vec![1.0]
    );
    // f32 storage of 0.299+0.587+0.114 is 1 (script weight_sum cast to single).
    assert_eq!(
        num("ind2gray(single([1 2]), [0 0 0; 1 1 1])"),
        vec![0.0, 1.0]
    );
    assert_eq!(num("isa(ind2gray(single(1), [1 1 1]),'single')"), vec![1.0]);

    let mut engine = script("[X, map] = gray2ind([0 0.5 1], 3); I = ind2gray(X, map);");
    assert_eq!(values(&mut engine, "X"), vec![0.0, 1.0, 2.0]);
    assert_eq!(values(&mut engine, "I"), vec![0.0, 127.0, 255.0]);
    assert_eq!(values(&mut engine, "isa(I,'uint8')"), vec![1.0]);
    assert_eq!(values(&mut engine, "size(I)"), vec![1.0, 3.0]);

    let mut engine = script("I = ind2gray(uint8(zeros(0, 2)), [0 0 0; 1 1 1]);");
    assert_eq!(values(&mut engine, "size(I)"), vec![0.0, 2.0]);
    assert_eq!(values(&mut engine, "isa(I,'uint8')"), vec![1.0]);
}

#[test]
fn imtile_grids_border_background_and_filename() {
    let mut engine = script("out = imtile(cat(3, [1 2; 3 4], [5 6; 7 8]), 'GridSize', [1 2]);");
    assert_eq!(
        values(&mut engine, "out"),
        vec![1.0, 3.0, 2.0, 4.0, 5.0, 7.0, 6.0, 8.0]
    );
    assert_eq!(values(&mut engine, "size(out)"), vec![2.0, 4.0]);

    let mut engine = script("out = imtile(reshape(1:2, [1 1 2]));");
    assert_eq!(values(&mut engine, "size(out)"), vec![1.0, 2.0]);
    assert_eq!(values(&mut engine, "out"), vec![1.0, 2.0]);

    let mut engine = script("out = imtile(reshape(1:3, [1 1 3]));");
    assert_eq!(values(&mut engine, "size(out)"), vec![2.0, 2.0]);
    assert_eq!(values(&mut engine, "out"), vec![1.0, 3.0, 2.0, 0.0]);

    let mut engine = script("out = imtile(reshape(1:5, [1 1 5]), 'GridSize', [2 NaN]);");
    assert_eq!(values(&mut engine, "size(out)"), vec![2.0, 3.0]);
    assert_eq!(
        values(&mut engine, "out"),
        vec![1.0, 4.0, 2.0, 5.0, 3.0, 0.0]
    );
    let mut engine = script("out = imtile(reshape(1:5, [1 1 5]), 'GridSize', [NaN NaN]);");
    assert_eq!(values(&mut engine, "size(out)"), vec![2.0, 3.0]);
    let mut engine = script("out = imtile(reshape(1:8, [1 1 8]));");
    assert_eq!(values(&mut engine, "size(out)"), vec![3.0, 3.0]);
    assert_eq!(values(&mut engine, "out(1,1)"), vec![1.0]);
    assert_eq!(values(&mut engine, "out(3,2)"), vec![8.0]);
    assert_eq!(values(&mut engine, "out(3,3)"), vec![0.0]);

    let mut engine = script("out = imtile(reshape(1:3, [1 1 3]), 'GridSize', [1 1]);");
    assert_eq!(values(&mut engine, "out"), vec![1.0]);

    let mut engine = script("out = imtile(uint8(9), 'BorderSize', 1);");
    assert_eq!(values(&mut engine, "size(out)"), vec![3.0, 3.0]);
    assert_eq!(values(&mut engine, "isa(out,'uint8')"), vec![1.0]);
    assert_eq!(values(&mut engine, "out(2,2)"), vec![9.0]);
    assert_eq!(values(&mut engine, "out(1,1)"), vec![0.0]);
    assert_eq!(values(&mut engine, "ndims(out)"), vec![2.0]);

    let mut engine = script("out = imtile(uint8(9), 'BorderSize', [1 2]);");
    assert_eq!(values(&mut engine, "size(out)"), vec![3.0, 5.0]);
    assert_eq!(values(&mut engine, "out(2,3)"), vec![9.0]);
    assert_eq!(values(&mut engine, "out(1,1)"), vec![0.0]);
    assert_eq!(values(&mut engine, "out(2,5)"), vec![0.0]);

    let mut engine = script("out = imtile(uint8(9), 'BorderSize', 1, 'BackgroundColor', 0.5);");
    assert_eq!(values(&mut engine, "ndims(out)"), vec![2.0]);
    assert_eq!(values(&mut engine, "out(1,1)"), vec![128.0]);
    assert_eq!(values(&mut engine, "out(2,2)"), vec![9.0]);

    let mut engine = script("out = imtile(uint8(9), 'BackgroundColor', 'g');");
    assert_eq!(values(&mut engine, "size(out)"), vec![1.0, 1.0, 3.0]);
    assert_eq!(values(&mut engine, "squeeze(out)"), vec![9.0, 9.0, 9.0]);

    let mut engine = script("out = imtile(uint8(9), 'BorderSize', 1, 'BackgroundColor', 'g');");
    assert_eq!(values(&mut engine, "out(1,1,1)"), vec![0.0]);
    assert_eq!(values(&mut engine, "out(1,1,2)"), vec![255.0]);
    assert_eq!(values(&mut engine, "out(1,1,3)"), vec![0.0]);
    assert_eq!(values(&mut engine, "out(2,2,1)"), vec![9.0]);
    assert_eq!(values(&mut engine, "out(2,2,2)"), vec![9.0]);

    let mut engine = script(
        "out = imtile(cat(3, uint8(10), uint8(20)), 'GridSize', [1 2], 'BorderSize', 1, 'BackgroundColor', [1 0 0]);",
    );
    assert_eq!(values(&mut engine, "size(out)"), vec![3.0, 6.0, 3.0]);
    assert_eq!(
        values(&mut engine, "squeeze(out(1,1,:))"),
        vec![255.0, 0.0, 0.0]
    );
    assert_eq!(
        values(&mut engine, "squeeze(out(2,2,:))"),
        vec![10.0, 10.0, 10.0]
    );
    assert_eq!(
        values(&mut engine, "squeeze(out(2,5,:))"),
        vec![20.0, 20.0, 20.0]
    );

    let mut engine = script(
        "A = uint8([9 9; 9 9]); B = uint8([7 7 7 7; 7 7 7 7]); out = imtile({A, B}, 'ThumbnailSize', [2 4], 'GridSize', [1 2]);",
    );
    assert_eq!(values(&mut engine, "size(out)"), vec![2.0, 8.0]);
    assert_eq!(values(&mut engine, "isa(out,'uint8')"), vec![1.0]);
    assert_eq!(values(&mut engine, "out(1,1)"), vec![0.0]);
    assert_eq!(values(&mut engine, "out(1,2)"), vec![9.0]);
    assert_eq!(values(&mut engine, "out(2,3)"), vec![9.0]);
    assert_eq!(values(&mut engine, "out(1,4)"), vec![0.0]);
    assert_eq!(values(&mut engine, "out(2,5)"), vec![7.0]);
    assert_eq!(values(&mut engine, "out(1,8)"), vec![7.0]);

    let mut engine = script("out = imtile({uint8(255), 0.25}, 'GridSize', [1 2]);");
    assert_eq!(values(&mut engine, "out"), vec![1.0, 0.25]);
    assert_eq!(values(&mut engine, "isa(out,'double')"), vec![1.0]);

    let mut engine =
        script("out = imtile({uint8(9), []}, 'GridSize', [1 2], 'BackgroundColor', 'r');");
    assert_eq!(
        values(&mut engine, "squeeze(out(1,1,:))"),
        vec![9.0, 9.0, 9.0]
    );
    assert_eq!(
        values(&mut engine, "squeeze(out(1,2,:))"),
        vec![255.0, 0.0, 0.0]
    );

    let mut engine = script("out = imtile(cat(3, 1, 0, 0), 'GridSize', [1 3]);");
    assert_eq!(values(&mut engine, "size(out)"), vec![1.0, 3.0]);
    assert_eq!(values(&mut engine, "out"), vec![1.0, 0.0, 0.0]);
    let mut engine = script("rgb = cat(3, 1, 0, 0); out = imtile({rgb});");
    assert_eq!(values(&mut engine, "size(out)"), vec![1.0, 1.0, 3.0]);
    assert_eq!(values(&mut engine, "squeeze(out)"), vec![1.0, 0.0, 0.0]);

    let mut engine = script(
        "stack = cat(4, cat(3, 1, 0, 0), cat(3, 0, 1, 0)); out = imtile(stack, 'GridSize', [1 2]);",
    );
    assert_eq!(values(&mut engine, "size(out)"), vec![1.0, 2.0, 3.0]);
    assert_eq!(
        values(&mut engine, "squeeze(out(1,1,:))"),
        vec![1.0, 0.0, 0.0]
    );
    assert_eq!(
        values(&mut engine, "squeeze(out(1,2,:))"),
        vec![0.0, 1.0, 0.0]
    );

    let mut engine = script("out = imtile(uint8([0 1]), [0 0 0; 1 0 0]);");
    assert_eq!(values(&mut engine, "size(out)"), vec![1.0, 2.0, 3.0]);
    assert_eq!(
        values(&mut engine, "squeeze(out(1,1,:))"),
        vec![0.0, 0.0, 0.0]
    );
    assert_eq!(
        values(&mut engine, "squeeze(out(1,2,:))"),
        vec![1.0, 0.0, 0.0]
    );
    assert_eq!(
        num("squeeze(imtile(uint8(5), [0 0 0; 1 0 0]))"),
        vec![1.0, 0.0, 0.0]
    );

    let mut engine =
        script("out = imtile(reshape(1:5, [1 1 5]), 'Frames', [5 1 1], 'GridSize', [1 3]);");
    assert_eq!(values(&mut engine, "out"), vec![5.0, 1.0, 1.0]);
    let mut engine = script("out = imtile(reshape(1:4, [1 1 4]), 'Frames', logical([0 1 0 1]));");
    assert_eq!(values(&mut engine, "out"), vec![2.0, 4.0]);

    let mut engine = script("out = imtile(uint8([1 2; 3 4]), 'ThumbnailSize', [NaN NaN]);");
    assert_eq!(values(&mut engine, "out"), vec![1.0, 3.0, 2.0, 4.0]);
    let mut engine = script("out = imtile(uint8([1 2 3 4; 5 6 7 8]), 'ThumbnailSize', [NaN 2]);");
    assert_eq!(values(&mut engine, "size(out)"), vec![1.0, 2.0]);

    let mut engine = script("out = imtile(uint8(200 * ones(2)), 'ThumbnailSize', [4 4]);");
    assert_eq!(values(&mut engine, "size(out)"), vec![4.0, 4.0]);
    assert_eq!(values(&mut engine, "out"), vec![200.0; 16]);

    let mut engine =
        script("out = imtile(cat(3, logical(1), logical(0)), 'GridSize', [1 2], 'BorderSize', 1);");
    assert_eq!(values(&mut engine, "isa(out,'logical')"), vec![1.0]);
    assert_eq!(values(&mut engine, "out(2,2)"), vec![1.0]);
    assert_eq!(values(&mut engine, "out(2,5)"), vec![0.0]);
    assert_eq!(values(&mut engine, "out(1,1)"), vec![0.0]);

    let dir = tempfile::tempdir().unwrap();
    let filename = dir.path().join("s3tile.png");
    let filename = filename.to_str().unwrap().replace('\'', "''");
    let mut engine = Engine::default();
    engine
        .execute(&format!("imwrite(uint8([10 20; 30 40]), '{filename}');"))
        .unwrap();
    assert_eq!(
        values(&mut engine, &format!("imtile('{filename}')")),
        vec![10.0, 30.0, 20.0, 40.0]
    );
    assert_eq!(
        values(&mut engine, &format!("isa(imtile('{filename}'),'uint8')")),
        vec![1.0]
    );
    assert_eq!(
        values(&mut engine, &format!("imtile({{'{filename}'}})")),
        vec![10.0, 30.0, 20.0, 40.0]
    );
}

#[test]
fn index_rest_error_text() {
    expect_err("gray2ind()", "not enough input arguments");
    expect_err("gray2ind(1, 2, 3)", "too many input arguments");
    expect_err("[a,b,c] = gray2ind(1);", "too many output arguments");
    expect_err("gray2ind(int32(1))", "unsupported image class int32");
    expect_err("gray2ind([0 1], 0)", "positive integer");
    expect_err("gray2ind([0 1], 1.5)", "positive integer");
    expect_err("gray2ind([0 1], 65537)", "positive integer");
    expect_err("gray2ind([0 1], [2 2])", "positive integer");

    expect_err("grayslice()", "not enough input arguments");
    expect_err("[a,b] = grayslice([0 1]);", "too many output arguments");
    expect_err(
        "grayslice(logical([0 1]))",
        "unsupported image class logical",
    );
    expect_err("grayslice([0 1], 0)", "positive integer");
    expect_err("grayslice([0 1], [1 0; 0 1])", "nonempty vector");
    expect_err("grayslice([0 1], [NaN 0.5])", "finite");
    expect_err("grayslice(int32(1))", "unsupported image class int32");

    expect_err("ind2gray(1)", "not enough input arguments");
    expect_err(
        "[a,b] = ind2gray(1, [0 0 0; 1 1 1]);",
        "too many output arguments",
    );
    expect_err(
        "ind2gray(int16(1), [0 0 0; 1 1 1])",
        "unsupported image class int16",
    );
    expect_err(
        "ind2gray(logical(1), [0 0 0; 1 1 1])",
        "unsupported image class logical",
    );
    expect_err("ind2gray(1, [1 2])", "c-by-3");
    expect_err("ind2gray(1, [0 0 2])", "[0, 1]");
    expect_err("ind2gray(1.5, [0 0 0; 1 1 1])", "integer");
    expect_err("ind2gray(uint8(5), [0 0 0; 1 1 1])", "outside the colormap");
    expect_err("ind2gray(0, [0 0 0; 1 1 1])", "outside the colormap");

    expect_err("imtile()", "not enough input arguments");
    expect_err("[a,b] = imtile(1);", "too many output arguments");
    expect_err("imtile(1, 'Nope', 1)", "unknown parameter");
    expect_err("imtile(1, 'GridSize', [0 1])", "positive integers");
    expect_err("imtile(1, 'GridSize', [1 2 3])", "1-by-2");
    expect_err("imtile(1, 'GridSize')", "name-value");
    expect_err("imtile(reshape(1:3,[1 1 3]), 'Frames', 4)", "outside 1:3");
    expect_err(
        "imtile(reshape(1:3,[1 1 3]), 'Frames', logical([1 0]))",
        "one entry per frame",
    );
    expect_err(
        "imtile(reshape(1:3,[1 1 3]), 'Frames', logical([0 0 0]))",
        "selects no images",
    );
    expect_err("imtile({ones(2,2,2)})", "M-by-N");
    expect_err("imtile(zeros(0, 2))", "image is empty");
    expect_err("imtile({[], []})", "image is empty");
    expect_err("imtile(1, [1 2])", "c-by-3");
    expect_err("imtile('no-such-s3-tile.png')", "cannot read");
    expect_err(
        "imtile(1, 'BackgroundColor', 'purple')",
        "unknown BackgroundColor",
    );
    expect_err("imtile(1, 'BorderSize', -1)", "BorderSize");
    expect_err("imtile(1, 'ThumbnailSize', [0 2])", "ThumbnailSize");
    expect_err(
        "imtile(zeros(1,1,1048577))",
        "at most 1048576 frames are supported",
    );

    let mut small = Engine::with_limits(matrust::engine::Limits {
        memory_bytes: 1024 * 1024,
        ..matrust::engine::Limits::default()
    });
    let meta_err = small
        .execute("imtile(zeros(1,1,50000));")
        .unwrap_err()
        .to_string();
    assert!(meta_err.contains("memory limit"), "{meta_err}");
}

#[test]
fn help_page_examples_run() {
    script("[X, map] = gray2ind([0 0.5 1], 4);");
    script("X = grayslice([0 0.5 1], 4);");
    script("I = ind2gray([1 2], [0 0 0; 1 1 1]);");
    script("out = imtile(cat(3, [1 2; 3 4], [5 6; 7 8]), 'GridSize', [1 2]);");
}
