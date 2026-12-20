//! References: independent NumPy evaluation of CIE Lab/LCh, IEC sRGB +
//! Bradford, published NTSC YIQ matrix and ICC.1:2001-4 v2 encodings.
//! Reproduce: bash tool/ref-python.sh tool/refs/image/image_color_lch.py
use matrust::{Engine, engine::Limits};
use serde_json::Value as Json;

const NAMES: &[&str] = &[
    "lab2lch",
    "lch2lab",
    "rgb2lch",
    "lch2rgb",
    "rgb2lightness",
    "rgb2ntsc",
    "ntsc2rgb",
    "lab2double",
    "lab2uint8",
    "lab2uint16",
    "xyz2double",
    "xyz2uint16",
];
fn run(e: &mut Engine, source: &str) {
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
}
fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("zz__=double({expr});"));
    e.variables["zz__"].data().to_vec()
}
fn close(got: &[f64], want: &[f64], tol: f64, context: &str) {
    assert_eq!(got.len(), want.len(), "{context}");
    for (i, (&a, &b)) in got.iter().zip(want).enumerate() {
        assert!(
            (a - b).abs() <= tol,
            "{context}[{i}]: {a:.17} != {b:.17}, tolerance {tol}"
        );
    }
}
fn fixtures(function: &str) {
    let fixture: Json =
        serde_json::from_str(include_str!("fixtures/image/image_color_lch.json")).unwrap();
    let mut shapes = [false; 2];
    for c in fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["function"] == function)
    {
        let context = c["name"].as_str().unwrap();
        assert!(c["source"].as_str().unwrap().starts_with("NumPy"));
        let mut e = Engine::default();
        run(&mut e, c["setup"].as_str().unwrap());
        run(
            &mut e,
            &format!("R={}; D=double(R);", c["expr"].as_str().unwrap()),
        );
        let dims: Vec<usize> = c["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_u64().unwrap() as usize)
            .collect();
        assert_eq!(e.variables["D"].dims().as_ref(), dims, "{context}");
        assert_eq!(
            values(&mut e, &format!("isa(R,'{}')", c["kind"].as_str().unwrap())),
            [1.],
            "{context}"
        );
        let expected: Vec<f64> = c["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        let got = e.variables["D"].data();
        assert_eq!(got.len(), expected.len());
        for (i, (&a, &b)) in got.iter().zip(&expected).enumerate() {
            let tol = c["tolerances"]
                .get(i)
                .and_then(Json::as_f64)
                .unwrap_or_else(|| c["tolerance"].as_f64().unwrap());
            close(&[a], &[b], tol, &format!("{context}[{i}]"));
        }
        shapes[0] |= context.contains("/list/");
        shapes[1] |= context.contains("/image/");
    }
    assert_eq!(
        shapes, [true; 2],
        "{function}: six-colour list and 2x2x3 reference required"
    );
}

macro_rules! reference_test {
    ($test:ident, $fn:literal) => {
        #[test]
        fn $test() {
            fixtures($fn);
        }
    };
}
reference_test!(lab2lch_cie_numpy_lists_images, "lab2lch");
reference_test!(lch2lab_cie_numpy_lists_images, "lch2lab");
reference_test!(rgb2lch_cie_srgb_numpy_classes_lists_images, "rgb2lch");
reference_test!(lch2rgb_cie_srgb_numpy_outputtypes_lists_images, "lch2rgb");
reference_test!(
    rgb2lightness_cie_srgb_numpy_classes_lists_images,
    "rgb2lightness"
);
reference_test!(
    rgb2ntsc_published_matrix_numpy_classes_lists_images,
    "rgb2ntsc"
);
reference_test!(
    ntsc2rgb_numpy_solve_normalization_classes_lists_images,
    "ntsc2rgb"
);
reference_test!(lab2double_icc_v2_numpy_lists_images, "lab2double");
reference_test!(lab2uint8_icc_v2_numpy_lists_images, "lab2uint8");
reference_test!(lab2uint16_icc_v2_numpy_lists_images, "lab2uint16");
reference_test!(xyz2double_icc_v2_numpy_lists_images, "xyz2double");
reference_test!(xyz2uint16_icc_v2_numpy_lists_images, "xyz2uint16");

#[test]
fn cie_numpy_formula_roundtrips_to_1e10_hue_edges_and_shared_lab() {
    // CIE polar and rectangular formulas; round-trip tolerance from task.
    let mut e = Engine::default();
    run(
        &mut e,
        "C=[0 0 0;1 1 1;1 0 0;0 1 0;0 0 1;.2 .3 .4]; L=[50 40 0;50 40 360;50 0 0;50 0 360;50 20 90;50 30 270];",
    );
    for shape in [
        "C",
        "reshape(C(3:6,:),2,2,3)",
        "reshape(repmat(C(3:6,:),2,1),2,2,3,2)",
    ] {
        run(&mut e, &format!("A={shape}; R=lch2rgb(rgb2lch(A));"));
        let len = e.variables["A"].data().len();
        close(
            &values(&mut e, "R-A"),
            &vec![0.; len],
            1e-10,
            "sRGB NumPy inverse formula",
        );
        run(&mut e, "B=lch2lab(rgb2lch(A)); X=xyz2lab(rgb2xyz(A));");
        close(
            &values(&mut e, "B-X"),
            &vec![0.; len],
            1e-10,
            "shared CIE XYZ/Lab kernel",
        );
    }
    run(&mut e, "A=lch2lab(L); B=lch2lab(lab2lch(A));");
    close(
        &values(&mut e, "B-A"),
        &[0.; 18],
        1e-10,
        "CIE polar inverse",
    );
    close(
        &values(&mut e, "A(1,:)-A(2,:)"),
        &[0.; 3],
        0.,
        "0 and 360 degrees",
    );
    close(
        &values(&mut e, "lab2lch([50 0 0;50 40 0;50 -40 0;50 0 -40])"),
        &[50., 50., 50., 50., 0., 40., 40., 40., 0., 0., 180., 270.],
        0.,
        "CIE cardinal/achromatic hues",
    );
    run(&mut e, "R=lch2lab(lab2lch(C));");
    close(
        &values(&mut e, "R-C"),
        &[0.; 18],
        1e-10,
        "CIE rectangular roundtrip",
    );
    for wp in ["'d65'", "'d50'", "'d55'", "'icc'", "[.9 1.1 1.2]"] {
        run(
            &mut e,
            &format!("R=lch2rgb(rgb2lch(C,'WhitePoint',{wp}),'WhitePoint',{wp});"),
        );
        close(
            &values(&mut e, "R-C"),
            &[0.; 18],
            1e-10,
            "whitepoint adaptation roundtrip",
        );
    }
    run(
        &mut e,
        "X=lab2lch(rgb2lab(C)); R=rgb2lch(C); B=rgb2lightness(C);",
    );
    close(
        &values(&mut e, "X-R"),
        &[0.; 18],
        1e-10,
        "existing rgb2lab output unchanged",
    );
    close(
        &values(&mut e, "B-X(:,1)"),
        &[0.; 6],
        1e-10,
        "L* of existing rgb2lab",
    );
    run(&mut e, "R=ntsc2rgb(rgb2ntsc(C));");
    close(
        &values(&mut e, "R-C"),
        &[0.; 18],
        1e-10,
        "published forward matrix NumPy solve",
    );
    run(
        &mut e,
        "A=reshape(C(3:6,:),2,2,3); R=ntsc2rgb(rgb2ntsc(A));",
    );
    close(
        &values(&mut e, "R-A"),
        &[0.; 12],
        1e-10,
        "YIQ image roundtrip",
    );
}

#[test]
fn icc_v2_numpy_encoding_all_integer_codes_roundtrip_exactly() {
    // ICC v2 affine encoding: test every code, including super-white Lab16.
    let mut e = Engine::default();
    for (kind, top, encode, decode) in [
        ("uint8", 255, "lab2uint8", "lab2double"),
        ("uint16", 65535, "lab2uint16", "lab2double"),
        ("uint16", 65535, "xyz2uint16", "xyz2double"),
    ] {
        run(
            &mut e,
            &format!("A=repmat({kind}((0:{top})'),1,3); R={encode}({decode}(A));"),
        );
        assert_eq!(
            values(&mut e, "isequal(R,A)"),
            [1.],
            "ICC exact {encode}/{decode}"
        );
    }
    run(
        &mut e,
        "A=repmat(uint8((0:255)'),1,3); R=lab2uint8(lab2uint16(A));",
    );
    assert_eq!(values(&mut e, "isequal(R,A)"), [1.]);
    close(
        &values(&mut e, "lab2double(uint16([65535 65535 0]))"),
        &[65535. * 100. / 65280., 127. + 255. / 256., -128.],
        1e-10,
        "ICC v2 maximum codes",
    );
}

#[test]
fn documented_options_help_examples_registration_and_empty_shapes() {
    let mut e = Engine::default();
    run(
        &mut e,
        "C=[.2 .3 .4]; R=lch2rgb(rgb2lch(C,WhitePoint=\"d50\"),WhitePoint=\"d50\",OutputType=\"double\");",
    );
    close(&values(&mut e, "R-C"), &[0.; 3], 1e-10, "Name=Value form");
    run(
        &mut e,
        "R=lch2rgb([50 40 0],ColorSpace=\"linear-rgb\"); B=lab2rgb([50 40 0],ColorSpace=\"linear-rgb\");",
    );
    close(
        &values(&mut e, "R-B"),
        &[0.; 3],
        1e-10,
        "shared linear RGB kernel",
    );
    for name in NAMES {
        let page = e
            .execute(&format!("help {name}"))
            .unwrap()
            .output
            .join("\n");
        let mut count = 0;
        for ex in page.lines().filter_map(|l| l.strip_prefix("Example: ")) {
            run(&mut Engine::default(), ex.split("   %").next().unwrap());
            count += 1;
        }
        assert!(count > 0, "{name}: missing runnable help");
        assert_eq!(values(&mut e, &format!("exist('{name}','builtin')")), [5.]);
        let cast = match *name {
            "lab2double" => "uint8",
            "xyz2double" => "uint16",
            _ => "double",
        };
        for shape in ["zeros(0,3)", "zeros(0,2,3)", "zeros(2,0,3)"] {
            run(&mut e, &format!("A={cast}({shape}); R={name}(A);"));
            if *name != "rgb2lightness" {
                assert_eq!(
                    values(&mut e, "isequal(size(A),size(R))"),
                    [1.],
                    "{name} {shape}"
                );
            }
        }
    }
    assert_eq!(values(&mut e, "any(lch2rgb([50 200 180])<0)"), [1.]);
}

#[test]
fn documented_class_arity_shape_option_errors() {
    for name in NAMES {
        let bad_classes: &[&str] = match *name {
            "lab2double" => &["double", "single", "int16", "int32", "logical"],
            "lab2uint8" => &["single", "uint8", "int16", "logical"],
            "lab2uint16" => &["single", "uint16", "int16", "logical"],
            "xyz2double" => &["double", "single", "uint8", "int16", "logical"],
            "xyz2uint16" => &["single", "uint8", "uint16", "logical"],
            "lab2lch" | "lch2lab" | "lch2rgb" => &["uint8", "uint16", "int16", "logical"],
            "rgb2ntsc" | "ntsc2rgb" => &["int32", "logical"],
            _ => &["int16", "int32", "logical"],
        };
        for class in bad_classes {
            let expr = format!("{name}({class}([1 2 3]))");
            let err = Engine::default().execute(&expr).unwrap_err();
            assert!(err.contains("unsupported input class"), "{expr}: {err}");
        }
        for (args, expected) in [
            ("", "not enough input arguments"),
            ("ones(2)", "expected M-by-3"),
            ("[1 2 3]+1i", "unsupported input class"),
        ] {
            let expr = format!("{name}({args})");
            let err = Engine::default().execute(&expr).unwrap_err();
            assert!(err.contains(expected), "{expr}: {err}");
        }
        let err = Engine::default()
            .execute(&format!("[A,B]={name}([1 2 3])"))
            .unwrap_err();
        assert!(err.contains("too many output arguments"), "{name}: {err}");
    }
    for (expr, message) in [
        ("rgb2lch([1 2 3],'WhitePoint')", "expected name-value pairs"),
        (
            "lch2rgb([1 2 3],'OutputType','int16')",
            "unsupported OutputType",
        ),
        (
            "rgb2lch([1 2 3],'ColorSpace','bogus')",
            "unknown ColorSpace",
        ),
        ("lch2rgb([1 2 3],'WhitePoint',[1 0 1])", "positive finite"),
        ("rgb2lch([1 2 3],'OutputType','double')", "unknown option"),
        ("lab2lch([1 2 3],0)", "too many input arguments"),
        ("xyz2uint16(zeros(2,2,3,2))", "expected M-by-3"),
    ] {
        let err = Engine::default().execute(expr).unwrap_err();
        assert!(err.contains(message), "{expr}: {err}");
    }
}

#[test]
fn bounded_workspace_and_cancellation_do_not_publish_partial_results() {
    for name in NAMES {
        let cast = match *name {
            "lab2double" => "uint8",
            "xyz2double" => "uint16",
            _ => "double",
        };
        let mut e = Engine::default();
        run(&mut e, &format!("A={cast}(ones(12,3)); R=17;"));
        let limits = Limits {
            memory_bytes: 1024,
            ..Limits::default()
        };
        e.limits_set(limits);
        let err = e.execute(&format!("R={name}(A);")).unwrap_err();
        assert!(err.contains("workspace exceeds"), "{name}: {err}");
        e.limits_set(Limits::default());
        assert_eq!(values(&mut e, "R"), [17.]);
        e.cancellation()
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            e.execute(&format!("R={name}(A);"))
                .unwrap_err()
                .contains("cancelled")
        );
        e.cancellation()
            .store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(values(&mut e, "R"), [17.]);
    }
}

#[test]
#[ignore = "manual timing; run alone with --ignored --nocapture after correctness gate"]
fn numerical_paths_timing_one_and_four_workers() {
    // Task forbids release builds. Record gate-profile measurements, with no
    // timing assertion: host load must not become a correctness failure.
    for workers in [1, 4] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
            .install(|| {
                for pixels in [6, 4096, 65536] {
                    let mut e = Engine::default();
                    run(
                        &mut e,
                        &format!(
                            "A=repmat([.2 .3 .4],{pixels},1); U8=uint8(A*255); U16=uint16(A*65535);"
                        ),
                    );
                    for name in NAMES {
                        let input = match *name {
                            "lab2double" => "U8",
                            "xyz2double" => "U16",
                            _ => "A",
                        };
                        let statement = format!("R={name}({input});");
                        run(&mut e, &statement);
                        let start = std::time::Instant::now();
                        for _ in 0..3 {
                            run(&mut e, &statement);
                        }
                        eprintln!(
                            "{name} pixels={pixels} workers={workers} mean-us={:.1}",
                            start.elapsed().as_secs_f64() * 1e6 / 3.
                        );
                    }
                }
            });
    }
}
