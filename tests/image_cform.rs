//! Reference sources are named per fixture: independent NumPy CIE/IEC/ICC
//! evaluation in tool/refs/image/image_cform.py, never MATLAB.
use matrust::{Engine, Matrix};
use serde_json::Value as Json;
use std::path::Path;
use std::sync::atomic::Ordering;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}\n{err}"));
}
fn engine() -> Engine {
    let mut e = Engine::default();
    e.set_file_directory(Path::new(env!("CARGO_MANIFEST_DIR")))
        .unwrap();
    e
}
fn check(prefix: &str) {
    let refs: Json = serde_json::from_str(include_str!("fixtures/image/image_cform.json")).unwrap();
    let mut count = 0;
    for c in refs["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with(prefix))
    {
        let name = c["name"].as_str().unwrap();
        let source = c["source"].as_str().unwrap();
        assert!(source.contains("NumPy"), "{name}: reference source missing");
        let mut e = engine();
        run(&mut e, c["setup"].as_str().unwrap());
        run(
            &mut e,
            &format!(
                "B={}; D=double(B); K=double(isa(B,'{}'));",
                c["expr"].as_str().unwrap(),
                c["kind"].as_str().unwrap()
            ),
        );
        let mut dims: Vec<usize> = c["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap() as usize)
            .collect();
        while dims.len() > 2 && dims.last() == Some(&1) {
            dims.pop();
        }
        assert_eq!(e.variables["D"].dims().as_ref(), dims, "{name}: {source}");
        assert_eq!(e.variables["K"].data(), &[1.], "{name}: wrong class");
        let expected: Vec<f64> = c["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_f64().unwrap())
            .collect();
        assert_eq!(e.variables["D"].data().len(), expected.len(), "{name}");
        let tol = c["tolerance"].as_f64().unwrap();
        for (i, (actual, wanted)) in e.variables["D"].data().iter().zip(expected).enumerate() {
            assert!(
                (actual - wanted).abs() <= tol,
                "{name} [{i}]: {actual} != {wanted}, tol {tol}; {source}"
            );
        }
        count += 1;
    }
    assert!(count > 0, "no reference cases for {prefix}");
}

#[test]
fn srgb2lab_numpy_cie_d50_d65_lists_images_classes() {
    check("srgb2lab");
}
#[test]
fn lab2srgb_numpy_cie_d50_d65_lists_images_classes() {
    check("lab2srgb");
}
#[test]
fn srgb2xyz_numpy_iec_bradford_lists_images_classes() {
    check("srgb2xyz");
}
#[test]
fn xyz2srgb_numpy_iec_bradford_lists_images_classes() {
    check("xyz2srgb");
}
#[test]
fn xyz2lab_numpy_cie_whitepoints_lists_images_classes() {
    check("xyz2lab");
}
#[test]
fn lab2xyz_numpy_cie_whitepoints_lists_images_classes() {
    check("lab2xyz");
}
#[test]
fn xyz2xyl_numpy_cie1931_lists_images_classes() {
    check("xyz2xyl");
}
#[test]
fn xyl2xyz_numpy_cie1931_lists_images() {
    check("xyl2xyz");
}
#[test]
fn xyz2uvl_numpy_cie1960_lists_images_classes() {
    check("xyz2uvl");
}
#[test]
fn uvl2xyz_numpy_cie1960_lists_images() {
    check("uvl2xyz");
}
#[test]
fn xyz2upvpl_numpy_cie1976_lists_images_classes() {
    check("xyz2upvpl");
}
#[test]
fn upvpl2xyz_numpy_cie1976_lists_images() {
    check("upvpl2xyz");
}
#[test]
fn lab2lch_numpy_cie1976_lists_images_classes() {
    check("lab2lch");
}
#[test]
fn lch2lab_numpy_cie1976_lists_images() {
    check("lch2lab");
}
#[test]
fn adapt_numpy_bradford_vonkries_both_whitepoint_syntaxes() {
    check("adapt_");
}
#[test]
fn mattrc_numpy_v2_v4_profiles_curves_inverse_absolute() {
    check("mattrc_");
}
#[test]
fn icc_numpy_v2_v4_matrix_roundtrip_all_intents() {
    check("icc_matrix");
}
#[test]
fn graytrc_numpy_gamma_xyz_lab_forward_inverse() {
    check("graytrc_");
}
#[test]
fn clut_numpy_tetrahedral_mft1_mft2_mab_mba_all_stages_classes() {
    check("clut_");
}
#[test]
fn icc_numpy_tiny_mft2_composition() {
    check("icc_clut");
}

#[test]
fn makecform_doc_struct_fields_and_copy_semantics() {
    // Reference: MathWorks documented struct interface; CIE fixture tests above
    // independently establish the numerical meaning of the transform.
    let mut e = engine();
    run(
        &mut e,
        "C=makecform('srgb2lab'); F=fieldnames(C); N=numel(F); K=double(isa(C,'struct') & isa(C.c_func,'function_handle') & isa(C.cdata,'struct') & strcmp(C.ctype,'srgb2lab') & strcmp(C.encoding,'double') & strcmp(C.ColorSpace_in,'rgb') & strcmp(C.ColorSpace_out,'lab'));",
    );
    assert_eq!(e.variables["K"].data(), &[1.]);
    assert_eq!(e.variables["N"].data(), &[6.]);
    run(
        &mut e,
        "A=[.2 .4 .8]; D=C; B=applycform(A,D); D.ctype='xyz2lab'; R=applycform(A,C); same=double(isequal(R,B)); unchanged=double(isequal(A,[.2 .4 .8]));",
    );
    assert_eq!(e.variables["same"].data(), &[1.]);
    assert_eq!(e.variables["unchanged"].data(), &[1.]);
    assert!(
        e.execute("applycform(A,D)")
            .unwrap_err()
            .contains("inconsistent")
    );
}

#[test]
fn makecform_applycform_doc_errors_bad_types_shapes_options() {
    // Reference: allowed types, arities and options on MathWorks function pages.
    let mut e = engine();
    for (code, part) in [
        ("makecform()", "not enough"),
        ("makecform(1)", "expected text"),
        ("makecform('uifigure')", "unsupported conversion type"),
        (
            "makecform('srgb2lab','Direction','inverse')",
            "unsupported option",
        ),
        (
            "makecform('xyz2lab','WhitePoint',[1 0 1])",
            "positive finite",
        ),
        (
            "makecform('xyz2lab','WhitePoint',[1 2 1])",
            "Y must equal 1",
        ),
        (
            "makecform('xyz2lab','WhitePoint',[1 1 1],'WhitePoint',[1 1 1])",
            "duplicate",
        ),
        ("makecform('adapt')", "requires WhiteStart"),
        (
            "makecform('adapt','WhiteStart',[1 1 1])",
            "requires WhiteEnd",
        ),
        (
            "makecform('adapt','WhiteStart',[1 1 1],'WhiteEnd',[1 1 1],'AdaptModel','bad')",
            "AdaptModel",
        ),
        ("makecform('mattrc')", "not enough"),
        ("makecform('mattrc',struct())", "missing field"),
        (
            "makecform('mattrc',struct(),'Direction','bad')",
            "Direction",
        ),
        (
            "makecform('graytrc',struct(),'RenderingIntent','Perceptual')",
            "TRC RenderingIntent",
        ),
        (
            "makecform('icc',struct(),struct(),'DestRenderingIntent','bad')",
            "rendering intent",
        ),
        ("makecform('clut',struct(),'bad')", "LUTtype"),
        ("applycform(zeros(2,2),makecform('xyz2lab'))", "P-by-3"),
        ("applycform(zeros(2,2,4),makecform('xyz2lab'))", "P-by-3"),
        ("applycform(zeros(2,2,3,2),makecform('xyz2lab'))", "P-by-3"),
        (
            "applycform(single([0 0 0]),makecform('srgb2lab'))",
            "uint8, uint16 or double",
        ),
        (
            "applycform(uint32([0 0 0]),makecform('srgb2lab'))",
            "uint8, uint16 or double",
        ),
        (
            "applycform([true false true],makecform('srgb2lab'))",
            "uint8, uint16 or double",
        ),
        (
            "applycform([1i 0 0],makecform('srgb2lab'))",
            "uint8, uint16 or double",
        ),
        (
            "applycform(uint8([1 2 3]),makecform('xyz2lab'))",
            "no encoding",
        ),
        (
            "applycform(uint8([1 2 3]),makecform('lch2lab'))",
            "no encoding",
        ),
        ("applycform([NaN 0 0],makecform('srgb2lab'))", "finite"),
        ("applycform([0 0 0],struct())", "missing field"),
        ("[a,b]=makecform('xyz2lab')", "too many output"),
        (
            "[a,b]=applycform([0 0 0],makecform('xyz2lab'))",
            "too many output",
        ),
    ] {
        let err = e.execute(code).unwrap_err();
        assert!(err.contains(part), "{code}: {err}; wanted {part}");
    }
}

#[test]
fn icc_doc_validation_missing_tags_singular_and_nonmonotone_models() {
    // Reference: ICC.1 matrix, curve and LUT structural constraints.
    let mut e = engine();
    run(&mut e, "P=iccread('tests/fixtures/image/icc/v2.icc');");
    for (code, part) in [
        ("makecform('clut',P,'AToB3')", "missing field AToB3"),
        (
            "Q=P; Q.Header.ColorSpace='CMYK'; makecform('mattrc',Q)",
            "compatible",
        ),
        (
            "Q=P; Q.AToB0.InputChannels=4; makecform('clut',Q,'AToB0')",
            "disagree",
        ),
        (
            "Q=P; Q.AToB0.GridPoints=255; makecform('clut',Q,'AToB0')",
            "shape",
        ),
        (
            "Q=P; Q.MatTRC.RedColorant=[0 0 0]; makecform('mattrc',Q,'Direction','inverse')",
            "singular",
        ),
        ("Q=P; Q.MatTRC.RedTRC=-1; makecform('mattrc',Q)", "gamma"),
        (
            "Q=P; Q.MatTRC.BlueTRC=uint16([0;65535;1]); makecform('mattrc',Q)",
            "monotone",
        ),
        (
            "makecform('mattrc',P.MatTRC,'RenderingIntent','AbsoluteColorimetric')",
            "requires an ICC profile",
        ),
    ] {
        let err = e.execute(code).unwrap_err();
        assert!(err.contains(part), "{code}: {err}");
    }
}

#[test]
fn cform_empty_inputs_limits_and_cancellation() {
    // Reference: documented shape preservation and the engine's resource policy.
    let mut e = engine();
    run(
        &mut e,
        "C=makecform('xyz2lab'); B=applycform(zeros(0,3),C); D=size(B);",
    );
    assert_eq!(e.variables["D"].data(), &[0., 3.]);
    e.variables
        .insert("A".into(), Matrix::filled(2000, 3, 0.).unwrap());
    let mut limits = e.limits_active();
    limits.memory_bytes = 1024;
    e.limits_set(limits);
    assert!(
        e.execute("B=applycform(A,C);")
            .unwrap_err()
            .contains("workspace")
    );
    let mut e = engine();
    e.cancellation().store(true, Ordering::Relaxed);
    assert!(e.execute("makecform('srgb2lab')").is_err());
}

#[test]
fn swop_missing_profile_has_clear_error_or_installed_profile_runs() {
    // Reference: MathWorks names the default SWOP profile; no algebraic CMYK
    // approximation is a valid replacement. This host normally has no profile.
    let mut e = engine();
    for typ in ["srgb2cmyk", "cmyk2srgb"] {
        let code = format!("makecform('{typ}')");
        match e.execute(&code) {
            Ok(_) => {
                let input = if typ == "srgb2cmyk" {
                    "[.2 .4 .6]"
                } else {
                    "[.2 .4 .6 .1]"
                };
                run(
                    &mut e,
                    &format!("B=applycform({input},makecform('{typ}'));"),
                );
            }
            Err(err) => assert!(
                err.contains("default SWOP ICC profile is not available"),
                "{err}"
            ),
        }
    }
}

#[test]
fn cform_help_examples_execute() {
    // Reference: both published help examples below use black, whose XYZ/Lab
    // value is zero by the independent CIE fixture cases.
    for name in ["makecform", "applycform"] {
        let mut e = engine();
        run(&mut e, &format!("help {name}"));
        let text = include_str!("../assets/help/functions.md");
        let body = text
            .split(&format!("## {name}\n"))
            .nth(1)
            .unwrap()
            .split("\n## ")
            .next()
            .unwrap();
        let examples: Vec<_> = body
            .lines()
            .filter_map(|l| l.strip_prefix("Example: "))
            .collect();
        assert!(!examples.is_empty());
        for code in examples {
            run(&mut engine(), code);
        }
    }
}
