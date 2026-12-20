//! fitgeotform2d / fitgeotrans / cp2tform, linear types (IPT stage 2 piece 25a).
//! References: NumPy lstsq / SVD (Kabsch rigid, similarity, affine, Hartley-normalized
//! DLT projective) and the GNU Octave image package cp2tform.
//! Regenerate with tool/ref-python.sh tool/refs/image/registration_fit.py.
use matrust::{Array, Engine};
use serde_json::Value as Json;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/registration_fit.json")).unwrap()
}
fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}
fn get(e: &mut Engine, expr: &str) -> Vec<f64> {
    run(e, &format!("got__ = {expr};"));
    match e.array("got__") {
        Some(Array::Numeric(m)) => m.data().to_vec(),
        other => panic!("{expr}: not double: {other:?}"),
    }
}
fn text(e: &mut Engine, expr: &str) -> String {
    run(e, &format!("txt__ = char({expr});"));
    match e.array("txt__") {
        Some(Array::Character(c)) => String::from_utf16_lossy(c.units()),
        other => panic!("{expr}: not text: {other:?}"),
    }
}
fn numbers(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
/// Relative-absolute closeness: |x - y| <= tol * max(1, |y|).
fn close(what: &str, got: &[f64], expected: &[f64], tol: f64) {
    assert_eq!(got.len(), expected.len(), "{what}");
    for (i, (x, y)) in got.iter().zip(expected).enumerate() {
        assert!(
            (x - y).abs() <= tol * y.abs().max(1.),
            "{what} element {i}: {x} != {y} (tolerance {tol})"
        );
    }
}
/// Column-major 3-by-3 transpose.
fn transpose(a: &[f64]) -> Vec<f64> {
    (0..9).map(|k| a[(k % 3) * 3 + k / 3]).collect()
}
fn case<'a>(f: &'a Json, name: &str) -> &'a Json {
    f["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap()
}
fn load(e: &mut Engine, c: &Json) {
    let (u, xe, xn) = (
        c["moving"].as_str().unwrap(),
        c["fixed_exact"].as_str().unwrap(),
        c["fixed_noisy"].as_str().unwrap(),
    );
    run(e, &format!("u={u}; xe={xe}; xn={xn};"));
}

#[test]
fn fitgeotform2d_numpy_kabsch_lstsq_dlt_exact_noisy_round_trip() {
    let f = fixture();
    assert!(f["source"].as_str().unwrap().contains("NumPy"));
    for (case_name, ty, class) in [
        ("rigid", "rigid", "rigidtform2d"),
        ("nonreflective", "similarity", "simtform2d"),
        ("affine", "affine", "affinetform2d"),
        ("projective", "projective", "projtform2d"),
    ] {
        let c = case(&f, case_name);
        let mut e = Engine::default();
        load(&mut e, c);
        run(
            &mut e,
            &format!("t=fitgeotform2d(u,xe,'{ty}'); tn=fitgeotform2d(u,xn,\"{ty}\");"),
        );
        assert_eq!(text(&mut e, "class(t)"), class);
        assert_eq!(text(&mut e, "class(tn)"), class);
        // Noise-free points: exact recovery of the generating matrix.
        close(case_name, &get(&mut e, "t.A"), &numbers(&c["true"]), 1e-10);
        // Noisy points: the NumPy least-squares / DLT optimum.
        close(
            case_name,
            &get(&mut e, "tn.A"),
            &numbers(&c["numpy_noisy"]),
            1e-9,
        );
        // Round trip: fixed = transformPointsForward(tform, moving).
        let fwd = get(&mut e, "transformPointsForward(t,u)");
        let xe = get(&mut e, "xe");
        close(case_name, &fwd, &xe, 1e-10);
    }
    // Rigid and similarity keep their structure (angle and scale properties).
    let mut e = Engine::default();
    load(&mut e, case(&f, "nonreflective"));
    run(&mut e, "t=fitgeotform2d(u,xe,'similarity');");
    close("scale", &get(&mut e, "t.Scale"), &[1.7], 1e-12);
    close("angle", &get(&mut e, "t.RotationAngle"), &[23.5], 1e-10);
    load(&mut e, case(&f, "rigid"));
    run(&mut e, "t=fitgeotform2d(u,xe,'rigid');");
    close(
        "rigid angle",
        &get(&mut e, "t.RotationAngle"),
        &[23.5],
        1e-10,
    );
    close(
        "rigid t",
        &get(&mut e, "t.Translation"),
        &[14., -7.5],
        1e-10,
    );
}

#[test]
fn fitgeotrans_legacy_objects_numpy_and_reflection_choice() {
    let f = fixture();
    for (case_name, ty, class) in [
        ("nonreflective", "nonreflectivesimilarity", "affine2d"),
        ("nonreflective", "similarity", "affine2d"),
        ("reflective", "similarity", "affine2d"),
        ("affine", "affine", "affine2d"),
        ("projective", "projective", "projective2d"),
    ] {
        let c = case(&f, case_name);
        let mut e = Engine::default();
        load(&mut e, c);
        run(
            &mut e,
            &format!("t=fitgeotrans(u,xe,'{ty}'); tn=fitgeotrans(u,xn,'{ty}');"),
        );
        assert_eq!(text(&mut e, "class(t)"), class);
        // Legacy postmultiply T = A.'.
        close(
            case_name,
            &get(&mut e, "t.T"),
            &transpose(&numbers(&c["true"])),
            1e-10,
        );
        close(
            case_name,
            &get(&mut e, "tn.T"),
            &transpose(&numbers(&c["numpy_noisy"])),
            1e-9,
        );
        let fwd = get(&mut e, "transformPointsForward(t,u)");
        let xe = get(&mut e, "xe");
        close(case_name, &fwd, &xe, 1e-10);
    }
    // Reflected data: 'nonreflectivesimilarity' cannot reflect and matches the
    // NumPy fit without reflection; 'similarity' chose the reflection (det < 0).
    let c = case(&f, "reflective");
    let mut e = Engine::default();
    load(&mut e, c);
    run(
        &mut e,
        "t=fitgeotrans(u,xn,'nonreflectivesimilarity'); r=fitgeotrans(u,xn,'similarity');",
    );
    close(
        "nonreflective on reflected data",
        &get(&mut e, "t.T"),
        &transpose(&numbers(&c["numpy_nonreflective_noisy"])),
        1e-9,
    );
    assert!(get(&mut e, "det(r.T(1:2,1:2))")[0] < 0.);
    assert!(get(&mut e, "det(t.T(1:2,1:2))")[0] > 0.);
}

#[test]
fn cp2tform_octave_image_package_and_tformfwd_imtransform() {
    let f = fixture();
    let gap = f["octave_projective_vs_dlt_max_abs_gap"].as_f64().unwrap();
    assert!(gap > 0. && gap < 1e-3);
    for (case_name, ty) in [
        ("nonreflective", "nonreflective similarity"),
        ("nonreflective", "linear conformal"),
        ("reflective", "similarity"),
        ("affine", "affine"),
        ("projective", "projective"),
    ] {
        let c = case(&f, case_name);
        let oct = &f["octave_cp2tform"][case_name];
        let mut e = Engine::default();
        load(&mut e, c);
        run(
            &mut e,
            &format!("t=cp2tform(u,xe,'{ty}'); tn=cp2tform(u,xn,'{ty}');"),
        );
        // Noise-free: Octave cp2tform and the generating matrix.
        // The fixture stores Octave's T transposed (premultiply A = T.').
        close(
            case_name,
            &get(&mut e, "t.tdata.T"),
            &transpose(&numbers(&oct["exact"])),
            1e-10,
        );
        close(
            case_name,
            &get(&mut e, "t.tdata.T"),
            &transpose(&numbers(&c["true"])),
            1e-10,
        );
        let noisy = get(&mut e, "tn.tdata.T");
        close(
            case_name,
            &noisy,
            &transpose(&numbers(&c["numpy_noisy"])),
            1e-9,
        );
        // Octave's projective is the h33 = 1 inhomogeneous fit, not the DLT:
        // same answer to within the recorded noise-level gap.
        let tol = if case_name == "projective" {
            1e-9 + 1.01 * gap
        } else {
            1e-9
        };
        for (i, (x, y)) in noisy
            .iter()
            .zip(transpose(&numbers(&oct["noisy"])))
            .enumerate()
        {
            assert!(
                (x - y).abs() <= tol * y.abs().max(1.),
                "{case_name} vs Octave {i}: {x} {y}"
            );
        }
        let fwd = get(&mut e, "tformfwd(t,u)");
        let xe = get(&mut e, "xe");
        close(case_name, &fwd, &xe, 1e-10);
        let back = get(&mut e, "tforminv(t,xe)");
        let u = get(&mut e, "u");
        close(case_name, &back, &u, 1e-9);
        assert_eq!(get(&mut e, "t.ndims_in"), [2.]);
    }
    // The TFORM struct drives imtransform.
    let mut e = Engine::default();
    run(
        &mut e,
        "t=cp2tform([1 1;9 1;1 9],[3 2;11 2;3 10],'affine'); B=imtransform(magic(9),t); s=size(B);",
    );
    assert_eq!(get(&mut e, "s"), [9., 9.]);
}

#[test]
fn cp2tform_cpstruct_form_returns_valid_pairs() {
    let mut e = Engine::default();
    run(
        &mut e,
        "s=struct('inputPoints',[0 0;4 0;9 9;0 4],'basePoints',[1 1;1 5;100 100;5 1],'inputBasePairs',[1 1;2 4;4 2;3 3],'ids',[1;2;3;4],'inputIdPairs',[1 1;2 2;3 3;4 4],'baseIdPairs',[1 1;2 4;3 3;4 2],'isInputPredicted',[0;0;1;0],'isBasePredicted',[0;0;0;0]);",
    );
    run(
        &mut e,
        "[t,m,b]=cp2tform(s,'affine'); [m2,b2]=cpstruct2pairs(s);",
    );
    assert_eq!(get(&mut e, "double(isequal(m,m2) & isequal(b,b2))"), [1.]);
    assert_eq!(get(&mut e, "m"), [0., 4., 0., 0., 0., 4.]);
    // Pairs (0,0)->(1,1), (4,0)->(5,1), (0,4)->(1,5): translation by [1 1].
    close(
        "cpstruct affine",
        &get(&mut e, "t.tdata.T"),
        &[1., 0., 1., 0., 1., 1., 0., 0., 1.],
        1e-12,
    );
    run(
        &mut e,
        "[t2,m3,b3]=cp2tform([0 0;4 0;0 4],[1 1;5 1;1 5],'nonreflective similarity');",
    );
    assert_eq!(get(&mut e, "double(isequal(m3,m) & isequal(b3,b))"), [1.]);
}

#[test]
fn minimal_point_sets_recover_exactly() {
    let f = fixture();
    for (key, fun, ty) in [
        ("rigid2", "fitgeotform2d", "rigid"),
        ("sim2", "fitgeotform2d", "similarity"),
        ("sim2", "fitgeotrans", "nonreflectivesimilarity"),
        ("affine3", "fitgeotform2d", "affine"),
        ("affine3", "cp2tform", "affine"),
        ("proj4", "fitgeotform2d", "projective"),
        ("proj4", "fitgeotrans", "projective"),
    ] {
        let m = &f["minimal"][key];
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "t={fun}({},{},'{ty}');",
                m["moving"].as_str().unwrap(),
                m["fixed"].as_str().unwrap()
            ),
        );
        let a = numbers(&m["true"]);
        let got = match fun {
            "fitgeotform2d" => get(&mut e, "t.A"),
            "fitgeotrans" => transpose(&get(&mut e, "t.T")),
            _ => transpose(&get(&mut e, "t.tdata.T")),
        };
        close(key, &got, &a, 1e-10);
    }
}

#[test]
fn documented_errors_and_type_validation() {
    let mut e = Engine::default();
    let cases = [
        (
            "fitgeotform2d([0 0;1 1],[0 0;1 1],'affine')",
            "at least 3 point pairs",
        ),
        (
            "fitgeotform2d([0 0;1 1;2 2],[0 0;1 1;2 3],'projective')",
            "at least 4 point pairs",
        ),
        (
            "fitgeotform2d([0 0],[1 1],'rigid')",
            "at least 2 point pairs",
        ),
        (
            "fitgeotrans([0 0;1 0],[0 0;1 0],'similarity')",
            "at least 3 point pairs",
        ),
        (
            "cp2tform([0 0;1 0;0 1],[0 0;1 0;0 1],'projective')",
            "at least 4 point pairs",
        ),
        (
            "fitgeotform2d([0 0;1 1;2 2],[0 0;1 0;0 1],'affine')",
            "non-collinear",
        ),
        (
            "fitgeotrans([0 0;1 1;2 2;5 7],[0 0;1 1;2 2;3 9],'projective')",
            "non-collinear",
        ),
        (
            "cp2tform([0 0;1 1;2 2;3 3],[0 0;1 0;0 1;1 1],'affine')",
            "non-collinear",
        ),
        (
            "fitgeotform2d([1 1;1 1],[0 0;2 2],'similarity')",
            "non-collinear",
        ),
        (
            "fitgeotform2d([0 0;1 0;0 1],[2 2;2 2;2 2],'affine')",
            "non-collinear",
        ),
        (
            "fitgeotform2d([0 0;1 0;0 1;1 1],[2 5;5 12;8 19;11 26],'affine')",
            "non-collinear",
        ),
        (
            "fitgeotform2d([0 0;1 0;0 1],[1e-310 0;0 1e-310;1e-310 1e-310],'affine')",
            "non-collinear",
        ),
        (
            "fitgeotform2d([0 0;1 0;0 1],[0 0;1 0],'affine')",
            "same number of points",
        ),
        (
            "fitgeotform2d([0 0 0;1 0 0;0 1 0],[0 0 0;1 0 0;0 1 0],'affine')",
            "M-by-2",
        ),
        (
            "fitgeotform2d([0 0;1 0;0 NaN],[0 0;1 0;0 1],'affine')",
            "finite",
        ),
        (
            "fitgeotform2d([0 0;1 0;0 1],[0 0;1 0;0 1],'shear')",
            "must be one of",
        ),
        (
            "fitgeotrans([0 0;1 0;0 1],[0 0;1 0;0 1],'rigid')",
            "must be one of",
        ),
        (
            "cp2tform([0 0;1 0;0 1],[0 0;1 0;0 1],'nonreflectivesimilarity')",
            "must be one of",
        ),
        (
            "fitgeotform2d([0 0;1 0;0 1],[0 0;1 0;0 1],'polynomial',2)",
            "at least 6",
        ),
        (
            "fitgeotrans([0 0;1 0;0 1;1 1],[0 0;1 0;0 1;1 1],'lwm',4)",
            "integer in 6",
        ),
        (
            "fitgeotform2d([0 0;1 0;0 1],[0 0;1 0;0 1],'affine',3)",
            "too many input",
        ),
        ("fitgeotform2d([0 0;1 0;0 1],[0 0;1 0;0 1])", "expected"),
        (
            "[a,b]=fitgeotrans([0 0;1 0;0 1],[0 0;1 0;0 1],'affine')",
            "Too many output",
        ),
    ];
    for (code, want) in cases {
        let err = e
            .execute(code)
            .err()
            .unwrap_or_else(|| panic!("{code}: no error"));
        let msg = err.to_string();
        assert!(msg.contains(want), "{code}: {msg}");
    }
    // Case-insensitive names with unambiguous abbreviations.
    run(
        &mut e,
        "t=fitgeotform2d([0 0;1 0;0 1],[1 1;2 1;1 2],'AFF');",
    );
    close(
        "abbrev",
        &get(&mut e, "t.A"),
        &[1., 0., 0., 0., 1., 0., 1., 1., 1.],
        1e-12,
    );
}

#[test]
fn help_examples_execute() {
    let md = include_str!("../assets/help/functions.md");
    for name in ["fitgeotform2d", "fitgeotrans", "cp2tform"] {
        let start = md
            .find(&format!("\n## {name}\n"))
            .unwrap_or_else(|| panic!("{name} page"));
        let page = &md[start + 1..];
        let page = &page[..page[3..].find("\n## ").map_or(page.len(), |i| i + 3)];
        let mut ran = 0;
        for example in page.lines().filter_map(|l| l.strip_prefix("Example: ")) {
            let mut e = Engine::default();
            e.execute(example.split("   %").next().unwrap())
                .unwrap_or_else(|err| panic!("{name}: {err}"));
            ran += 1;
        }
        assert!(ran > 0, "{name}: no example");
    }
}
