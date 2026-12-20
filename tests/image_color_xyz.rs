//! References: independent NumPy evaluations of IEC sRGB, Adobe RGB (1998),
//! CIE Lab/illuminants, ICC PCS and Bradford. Reproduce with:
//! bash tool/ref-python.sh tool/refs/image/image_color_xyz.py
use matrust::{Engine, engine::Limits};
use serde_json::Value as Json;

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
        serde_json::from_str(include_str!("fixtures/image/image_color_xyz.json")).unwrap();
    let mut count = 0;
    for c in fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["function"] == function)
    {
        let context = c["name"].as_str().unwrap();
        assert!(!c["source"].as_str().unwrap().is_empty());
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
        close(
            e.variables["D"].data(),
            &expected,
            c["tolerance"].as_f64().unwrap(),
            context,
        );
        count += 1;
    }
    assert!(count >= 8, "{function}: only {count} reference cases");
}

#[test]
fn whitepoint_cie_icc_numpy_all_illuminants() {
    fixtures("whitepoint");
}
#[test]
fn rgb2xyz_numpy_srgb_adobe_linear_classes_lists_images() {
    fixtures("rgb2xyz");
}
#[test]
fn xyz2rgb_numpy_srgb_adobe_linear_outputtypes_lists_images() {
    fixtures("xyz2rgb");
}
#[test]
fn xyz2lab_cie_numpy_whitepoints_classes_lists_images() {
    fixtures("xyz2lab");
}
#[test]
fn lab2xyz_cie_numpy_whitepoints_classes_lists_images() {
    fixtures("lab2xyz");
}
#[test]
fn rgb2lin_iec_adobe_numpy_classes_outputtypes_signed_curves() {
    fixtures("rgb2lin");
}
#[test]
fn lin2rgb_iec_adobe_numpy_classes_outputtypes_signed_curves() {
    fixtures("lin2rgb");
}

#[test]
fn published_formula_roundtrips_to_1e10_and_shared_lab_consistency() {
    let mut e = Engine::default();
    run(
        &mut e,
        "C=[0 0 0;1 1 1;1 0 0;0 1 0;0 0 1;.2 .3 .4]; X=[0 0 0;.95 1 1.09;.3 .2 .1;.2 .5 .1;.1 .05 .8;.25 .4 .1];",
    );
    for shape in [
        "C",
        "reshape(C(3:6,:),2,2,3)",
        "reshape(repmat(C(3:6,:),2,1),2,2,3,2)",
    ] {
        run(&mut e, &format!("A={shape};"));
        for space in ["srgb", "adobe-rgb-1998", "linear-rgb"] {
            for white in [
                "'a'",
                "'c'",
                "'e'",
                "'d50'",
                "'d55'",
                "'d65'",
                "'icc'",
                "[.9 1.1 1.2]",
                "single([.9 1.1 1.2])",
            ] {
                let opts = format!(",'ColorSpace','{space}','WhitePoint',{white}");
                run(&mut e, &format!("R=xyz2rgb(rgb2xyz(A{opts}){opts});"));
                close(
                    &values(&mut e, "R-A"),
                    &vec![0.; e.variables["A"].data().len()],
                    1e-10,
                    &format!("RGB roundtrip {shape} {opts}"),
                );
            }
        }
    }
    for white in [
        "'a'",
        "'c'",
        "'e'",
        "'d50'",
        "'d55'",
        "'d65'",
        "'icc'",
        "[.9 1.1 1.2]",
    ] {
        run(
            &mut e,
            &format!("R=lab2xyz(xyz2lab(X,'WhitePoint',{white}),'WhitePoint',{white});"),
        );
        close(
            &values(&mut e, "R-X"),
            &[0.; 18],
            1e-10,
            "XYZ roundtrip: CIE inverse formulas",
        );
    }
    for space in ["srgb", "adobe-rgb-1998", "linear-rgb"] {
        run(
            &mut e,
            &format!(
                "L=xyz2lab(rgb2xyz(C,'ColorSpace','{space}')); B=rgb2lab(C,'ColorSpace','{space}');"
            ),
        );
        close(
            &values(&mut e, "L-B"),
            &[0.; 18],
            1e-10,
            "existing Lab output consistency",
        );
    }
}

#[test]
fn documented_forms_help_examples_empty_shapes_and_unclipped_gamut() {
    let mut e = Engine::default();
    run(
        &mut e,
        "A=[.2 .3 .4]; X=rgb2xyz(A,ColorSpace=\"srgb\",WhitePoint=\"d50\"); R=xyz2rgb(X,WhitePoint=\"d50\");",
    );
    close(&values(&mut e, "R-A"), &[0.; 3], 1e-10, "name=value syntax");
    assert_eq!(
        values(&mut e, "isequal(whitepoint,whitepoint('ICC'))"),
        [1.]
    );
    for fn_name in [
        "whitepoint",
        "rgb2xyz",
        "xyz2rgb",
        "xyz2lab",
        "lab2xyz",
        "rgb2lin",
        "lin2rgb",
    ] {
        // These are the same Example lines exercised by tests/help_system.rs.
        let page = e
            .execute(&format!("help {fn_name}"))
            .unwrap()
            .output
            .join("\n");
        let mut examples = 0;
        for example in page.lines().filter_map(|l| l.strip_prefix("Example: ")) {
            run(
                &mut Engine::default(),
                example.split("   %").next().unwrap(),
            );
            examples += 1;
        }
        assert!(examples > 0, "{fn_name}: missing runnable help example");
        assert_eq!(
            values(&mut e, &format!("exist('{fn_name}','builtin')")),
            [5.]
        );
    }
    for fn_name in [
        "rgb2xyz", "xyz2rgb", "xyz2lab", "lab2xyz", "rgb2lin", "lin2rgb",
    ] {
        for shape in [
            "zeros(0,3)",
            "zeros(0,2,3)",
            "zeros(2,0,3)",
            "zeros(2,2,3,0)",
        ] {
            run(&mut e, &format!("A={shape}; R={fn_name}(A);"));
            assert_eq!(
                values(&mut e, "isequal(size(A),size(R))"),
                [1.],
                "{fn_name} {shape}"
            );
        }
    }
    assert_eq!(values(&mut e, "any(xyz2rgb([.2 .5 .1])<0)"), [1.]);
    assert_eq!(
        values(&mut e, "any(xyz2rgb([.2 .5 .1],'OutputType','single')<0)"),
        [1.]
    );
    assert_eq!(values(&mut e, "lin2rgb(1.2)>1 && rgb2lin(-.2)<0"), [1.]);
}

#[test]
fn validation_errors_are_explicit() {
    for (source, message) in [
        ("whitepoint('sun')", "whitepoint: unknown illuminant 'sun'"),
        ("whitepoint(3)", "whitepoint: expected text"),
        (
            "whitepoint('a','c')",
            "whitepoint: too many input arguments",
        ),
        ("rgb2xyz()", "rgb2xyz: not enough input arguments"),
        ("xyz2rgb(ones(2))", "xyz2rgb: expected M-by-3 colour list"),
        (
            "rgb2xyz(ones(2,2,4))",
            "rgb2xyz: expected M-by-3 colour list",
        ),
        (
            "rgb2xyz(ones(2,2,3,2,2))",
            "rgb2xyz: expected M-by-3 colour list",
        ),
        (
            "rgb2xyz(int16([1 2 3]))",
            "rgb2xyz: unsupported input class",
        ),
        (
            "xyz2rgb(uint8([1 2 3]))",
            "xyz2rgb: unsupported input class",
        ),
        (
            "xyz2lab(uint16([1 2 3]))",
            "xyz2lab: unsupported input class",
        ),
        ("lab2xyz(true(1,3))", "lab2xyz: unsupported input class"),
        (
            "rgb2lin(int32([1 2 3]))",
            "rgb2lin: unsupported input class",
        ),
        ("lin2rgb([1 2 3]+1i)", "lin2rgb: unsupported input class"),
        (
            "rgb2xyz([1 2 3],'ColorSpace')",
            "rgb2xyz: expected name-value pairs",
        ),
        (
            "rgb2xyz([1 2 3],'ColorSpace','prophoto-rgb')",
            "rgb2xyz: unknown ColorSpace",
        ),
        (
            "rgb2lin([1 2 3],'ColorSpace','linear-rgb')",
            "rgb2lin: unknown ColorSpace",
        ),
        (
            "xyz2rgb([1 2 3],'OutputType','int16')",
            "xyz2rgb: unsupported OutputType",
        ),
        (
            "lin2rgb([1 2 3],'OutputType','logical')",
            "lin2rgb: unsupported OutputType",
        ),
        ("rgb2lin([1 2 3],'OutputType',5)", "rgb2lin: expected text"),
        (
            "xyz2lab([1 2 3],'WhitePoint','sun')",
            "WhitePoint: unknown illuminant 'sun'",
        ),
        (
            "lab2xyz([1 2 3],'WhitePoint',[1;1;1])",
            "WhitePoint: expected a positive finite",
        ),
        (
            "rgb2xyz([1 2 3],'WhitePoint',[1 0 1])",
            "WhitePoint: expected a positive finite",
        ),
        (
            "xyz2rgb([1 2 3],'WhitePoint',[1 NaN 1])",
            "WhitePoint: expected a positive finite",
        ),
        (
            "xyz2lab([1 2 3],'WhitePoint',uint8([1 1 1]))",
            "WhitePoint: expected a positive finite",
        ),
        (
            "rgb2xyz([1 2 3],'OutputType','single')",
            "rgb2xyz: unknown option 'outputtype'",
        ),
        (
            "xyz2lab([1 2 3],'ColorSpace','srgb')",
            "xyz2lab: unknown option 'colorspace'",
        ),
        (
            "lin2rgb([1 2 3],'WhitePoint','d50')",
            "lin2rgb: unknown option 'whitepoint'",
        ),
        (
            "[A,B]=whitepoint()",
            "whitepoint: too many output arguments",
        ),
        (
            "[A,B]=rgb2xyz([1 2 3])",
            "rgb2xyz: too many output arguments",
        ),
    ] {
        let err = Engine::default().execute(source).unwrap_err();
        assert!(err.contains(message), "{source}: {err}; expected {message}");
    }
}

#[test]
fn bounded_workspace_and_cancellation_do_not_publish_output() {
    // Bounds and cancellation are deterministic; no machine-load timing claim.
    for fn_name in [
        "rgb2xyz", "xyz2rgb", "xyz2lab", "lab2xyz", "rgb2lin", "lin2rgb",
    ] {
        let mut e = Engine::default();
        run(&mut e, "A=ones(12,3); R=17;");
        let limits = Limits {
            memory_bytes: 1024,
            ..Limits::default()
        };
        e.limits_set(limits);
        let err = e.execute(&format!("R={fn_name}(A);")).unwrap_err();
        assert!(err.contains("workspace exceeds"), "{fn_name}: {err}");
        e.limits_set(Limits::default());
        assert_eq!(values(&mut e, "R"), [17.]);
        e.cancellation()
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            e.execute(&format!("R={fn_name}(A);"))
                .unwrap_err()
                .contains("cancelled")
        );
        e.cancellation()
            .store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(values(&mut e, "R"), [17.]);
    }
}
