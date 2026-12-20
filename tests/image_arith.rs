//! IPT B13 image arithmetic. Expected values: NumPy, bash tool/ref-python.sh
//! tool/refs/image/image_arith.py -> tests/fixtures/image/image_arith.tsv
//! (integer and logical results exact; floating results to 1 ulp-ish).
use matrust::Engine;

const FIXTURE: &str = include_str!("fixtures/image/image_arith.tsv");

fn parse(v: &str) -> f64 {
    match v {
        "Inf" => f64::INFINITY,
        "-Inf" => f64::NEG_INFINITY,
        "NaN" => f64::NAN,
        _ => v.parse().unwrap(),
    }
}

fn error(source: &str) -> String {
    Engine::default()
        .execute(source)
        .expect_err(&format!("expected an error from {source}"))
}

/// Runs every fixture row whose name starts with `prefix`; returns the count.
fn check(prefix: &str) -> usize {
    let mut e = Engine::default();
    let mut n = 0;
    for line in FIXTURE.lines().filter(|l| l.starts_with(prefix)) {
        let f: Vec<&str> = line.split('\t').collect();
        let (name, expr, class, dims) = (f[0], f[1], f[2], f[3]);
        let source = format!(
            "zz__ = {expr}; ok__ = double(strcmp(class(zz__),'{class}')); sz__ = size(zz__); v__ = double(zz__(:))';"
        );
        e.execute(&source)
            .unwrap_or_else(|err| panic!("{name}: {expr}\n{err}"));
        assert_eq!(
            e.variables["ok__"].data(),
            [1.],
            "{name}: class is not {class}"
        );
        let want_dims: Vec<f64> = dims.split(' ').map(parse).collect();
        assert_eq!(e.variables["sz__"].data(), want_dims, "{name}: size");
        let want: Vec<f64> = f[4].split(' ').map(parse).collect();
        let got = e.variables["v__"].data();
        assert_eq!(got.len(), want.len(), "{name}");
        let exact = !matches!(class, "double" | "single");
        for (i, (&x, &y)) in got.iter().zip(&want).enumerate() {
            let same = if exact || y.is_nan() || y.is_infinite() {
                x == y || (x.is_nan() && y.is_nan())
            } else {
                (x - y).abs() <= 1e-12 * y.abs().max(1.)
            };
            assert!(same, "{name} at {i}: got {x:?}, expected {y:?}\n{expr}");
        }
        n += 1;
    }
    assert!(n > 0, "no fixture rows for {prefix}");
    n
}

#[test]
fn imadd_imsubtract_classes_saturation_and_rounding() {
    assert!(check("imadd_") >= 10);
    assert!(check("imsubtract_") >= 12);
}

#[test]
fn immultiply_imdivide_imabsdiff_classes_and_logical_rules() {
    assert!(check("immultiply_") >= 16);
    assert!(check("imdivide_") >= 13);
    assert!(check("imabsdiff_") >= 7);
}

#[test]
fn imlincomb_one_rounding_offset_and_output_class() {
    assert!(check("imlincomb_") >= 25);
}

#[test]
fn imapplymatrix_channels_offset_and_output_type() {
    assert!(check("imapplymatrix_") >= 9);
}

#[test]
fn intlut_all_classes_including_signed_offsets() {
    assert_eq!(check("intlut_"), 8);
}

#[test]
fn documented_examples_and_chained_vs_single_rounding() {
    assert_eq!(check("doc_"), 6);
}

#[test]
fn shared_operands_are_not_modified() {
    let mut e = Engine::default();
    e.execute("a = uint8([250 3]); b = a; c = imadd(a, a); d = imlincomb(2, a);")
        .unwrap();
    e.execute("ok = double(isequal(b, uint8([250 3])) && isequal(c, uint8([255 6])) && isequal(d, uint8([255 6])));")
        .unwrap();
    assert_eq!(e.variables["ok"].data(), [1.]);
}

#[test]
fn error_texts() {
    let mismatch = "X and Y must have the same size and class, or Y must be a double scalar";
    for source in [
        "imadd(uint8([1 2]), uint16([1 2]))",
        "imadd(uint8([1 2]), uint8([1 2 3]))",
        "imsubtract(uint8([1 2]), single(2))",
        "imdivide(uint8([1 2]), uint8(2))",
        "immultiply(true(1,2), uint8([1 2 3]))",
        "imadd([1 2], int8(1))",
    ] {
        assert!(
            error(source).contains(mismatch),
            "{source}: {}",
            error(source)
        );
    }
    assert!(
        error("imabsdiff(uint8([1 2]), 2)")
            .contains("imabsdiff: X and Y must have the same size and class")
    );
    assert!(error("imadd([1 2], [1+2i 3])").contains("imadd: Y must be real"));
    assert!(error("imadd({1}, 2)").contains("imadd: X must be a numeric or logical array"));
    assert!(error("imadd(1, 2, 'foo')").contains("not 'foo'"));
    assert!(error("imsubtract(1, 2, 'double')").contains("imsubtract: too many input arguments"));
    assert!(error("imadd(1)").contains("imadd: not enough input arguments"));
    assert!(error("imlincomb(2)").contains("imlincomb: not enough input arguments"));
    assert!(
        error("imlincomb(uint8(2), [1 2])")
            .contains("imlincomb: coefficient K1 must be a real double scalar")
    );
    assert!(error("imlincomb(1, [1 2], [1 2], [1 2])").contains("K2 must be a real double scalar"));
    assert!(
        error("imlincomb(1, [1 2], 1, single([1 2]))")
            .contains("all images must have the same size and class")
    );
    assert!(
        error("imlincomb(1, [1 2], 1, [1 2 3])")
            .contains("all images must have the same size and class")
    );
    assert!(error("imlincomb(1, [1 2], [3 4])").contains("offset K must be a real double scalar"));
    assert!(
        error("imlincomb(1, [1 2], 'logical')").contains("imlincomb: the output class must be")
    );
    assert!(
        error("imapplymatrix([1 2], uint8(ones(2,2,3)))")
            .contains("M must have size(X,3) = 3 columns, not 2")
    );
    assert!(
        error("imapplymatrix([1 2 3], ones(2,2,3), [1 2])")
            .contains("C must be a numeric vector with size(M,1) = 1 elements")
    );
    assert!(error("imapplymatrix([1 2 3], ones(2,2,3), 'int64')").contains("output type must be"));
    assert!(
        error("imapplymatrix([1 2 3], ones(2,2,3,2))").contains("X must be an M-by-N-by-P array")
    );
    assert!(error("imapplymatrix(1)").contains("imapplymatrix: not enough input arguments"));
    assert!(
        error("intlut([1 2], 1:256)")
            .contains("intlut: A must be of class int8, uint8, int16 or uint16, not double")
    );
    assert!(error("intlut(int32(1), int32(1:256))").contains("not int32"));
    assert!(
        error("intlut(uint8(1), uint16(0:255))")
            .contains("LUT must be of the same class as A (uint8), not uint16")
    );
    assert!(
        error("intlut(uint8(1), uint8(0:254))")
            .contains("LUT must be a vector with 256 elements for uint8 A")
    );
    assert!(
        error("intlut(int16(1), int16(zeros(256,256)))")
            .contains("LUT must be a vector with 65536 elements")
    );
    assert!(error("[a, b] = imadd(1, 2)").contains("imadd does not support 2 outputs"));
}

#[test]
fn function_handles_reach_the_builtins() {
    let mut e = Engine::default();
    e.execute("f = @imadd; z = f(uint8(250), 10); g = @(a) imapplymatrix([1 1 1], a); y = g(ones(2,2,3));")
        .unwrap();
    e.execute("ok = double(isequal(z, uint8(255)) && isequal(y, 3*ones(2)));")
        .unwrap();
    assert_eq!(e.variables["ok"].data(), [1.]);
}

#[test]
fn wide_integer_arithmetic_is_exact_and_saturates() {
    let mut e = Engine::default();
    e.execute("a=bitshift(uint64(1),53)+uint64(1); b=bitshift(uint64(1),53); ok=double(isequal(imadd(a,0),a) && isequal(imsubtract(a,b),uint64(1)) && isequal(immultiply(a,1),a) && isequal(imdivide(a,1),a) && isequal(imlincomb(1,a),a) && isequal(imapplymatrix(1,a),a) && isequal(imabsdiff(a,b),uint64(1)) && isequal(imadd(intmax('uint64'),1),intmax('uint64')));").unwrap();
    assert_eq!(e.variables["ok"].data(), &[1.]);
}

#[test]
fn wide_integer_mask_is_read_per_element() {
    let mut e = Engine::default();
    e.execute("a=immultiply(int64([5 7]),logical([1 0])); b=bitshift(uint64(1),53)+uint64(1); c=immultiply([b b],logical([0 1])); ok=double(isequal(a,int64([5 0])) && isequal(c,[uint64(0) b]));").unwrap();
    assert_eq!(e.variables["ok"].data(), &[1.]);
}

#[test]
fn wide_integer_fractional_or_nonfinite_scalars_use_double_math() {
    let mut e = Engine::default();
    for (source, want) in [
        ("imadd(int64(5),0.5)", "int64(6)"),
        ("imadd(int64(5),Inf)", "intmax('int64')"),
        ("immultiply(uint64([3 4 5]),0.5)", "uint64([2 2 3])"),
        ("immultiply(uint64([3 0]),NaN)", "uint64([0 0])"),
        ("imlincomb(0.5,int64([3 -3 4]))", "int64([2 -2 2])"),
        ("imlincomb(1,int64([3 -3]),0.5)", "int64([4 -3])"),
        (
            "imlincomb(Inf,int64([1 -1 0]))",
            "[intmax('int64') intmin('int64') 0]",
        ),
        ("imapplymatrix(0.5,int64([3 -3]))", "int64([2 -2])"),
    ] {
        e.execute(&format!("ok=double(isequal({source},{want}));"))
            .unwrap_or_else(|err| panic!("{source}: {err}"));
        assert_eq!(e.variables["ok"].data(), &[1.], "{source} != {want}");
    }
}
