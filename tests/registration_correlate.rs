//! References: NumPy direct zero-padded windows; scikit-image match_template;
//! SciPy ndimage.shift and NumPy least-squares peak fitting; NumPy point indexing.
//! Regenerate with tool/ref-python.sh tool/refs/image/registration_correlate.py.
use matrust::{Array, Engine, Matrix};
use serde_json::Value as Json;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/registration_correlate.json")).unwrap()
}
fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}
fn matrix(e: &Engine, name: &str) -> Matrix {
    match e.array(name) {
        Some(Array::Numeric(m)) => m.clone(),
        other => panic!("missing double {name}: {other:?}"),
    }
}
fn numbers(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
fn close(got: &[f64], expected: &[f64], tol: f64) {
    assert_eq!(got.len(), expected.len());
    for (i, (x, y)) in got.iter().zip(expected).enumerate() {
        assert!(
            (x - y).abs() <= tol,
            "element {i}: {x} != {y} (tolerance {tol})"
        );
    }
}
fn correlations(fft: bool) {
    let f = fixture();
    assert!(f["source"].as_str().unwrap().contains("scikit-image"));
    let mut count = 0;
    for case in f["correlations"].as_array().unwrap() {
        if (case["name"] == "fft") != fft {
            continue;
        }
        let mut e = Engine::default();
        run(&mut e, case["setup"].as_str().unwrap());
        run(
            &mut e,
            "actual=normxcorr2(t,a); cls=double(isa(actual,'double'));",
        );
        let got = matrix(&e, "actual");
        let dims: Vec<usize> = case["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as usize)
            .collect();
        assert_eq!(got.dims(), dims);
        close(got.data(), &numbers(&case["direct"]), 1e-10);
        close(got.data(), &numbers(&case["skimage"]), 1e-10);
        assert!(got.data().iter().all(|x| x.abs() <= 1.));
        assert_eq!(matrix(&e, "cls").data(), &[1.]);
        count += 1;
    }
    assert_eq!(count, if fft { 1 } else { 3 });
}
#[test]
fn normxcorr2_three_pairs_numpy_direct_and_skimage_full_mapping() {
    correlations(false);
}
#[test]
fn normxcorr2_fft_numpy_direct_and_skimage_within_1e10() {
    correlations(true);
}
#[test]
fn normxcorr2_classes_constant_windows_and_extreme_scaling_numpy() {
    // Reference: the same NumPy Pearson formula is invariant under positive
    // rescaling and type conversions that preserve these integer intensities.
    let f = fixture();
    let c = &f["correlations"][0];
    for class in [
        "double", "single", "int8", "uint8", "int16", "uint16", "int32", "uint32", "int64",
        "uint64",
    ] {
        let mut e = Engine::default();
        run(&mut e, c["setup"].as_str().unwrap());
        run(
            &mut e,
            &format!("actual=normxcorr2({class}(t),{class}(a));"),
        );
        close(matrix(&e, "actual").data(), &numbers(&c["direct"]), 1e-10);
    }
    for factor in ["1e150", "1e-150"] {
        let mut e = Engine::default();
        run(&mut e, c["setup"].as_str().unwrap());
        run(
            &mut e,
            &format!("actual=normxcorr2(t*{factor},a*{factor});"),
        );
        close(matrix(&e, "actual").data(), &numbers(&c["direct"]), 1e-10);
    }
    let mut e = Engine::default();
    run(
        &mut e,
        "a=normxcorr2([1 2;3 4],zeros(6)); b=normxcorr2([1 2;3 4],3*ones(6));",
    );
    assert!(matrix(&e, "a").data().iter().all(|x| *x == 0.));
    let b = matrix(&e, "b");
    for c in 1..6 {
        for r in 1..6 {
            assert_eq!(b.data()[c * 7 + r], 0.);
        }
    }
}
#[test]
fn cpcorr_scipy_shift_subpixel_and_numpy_quadratic_fit() {
    let f = fixture();
    let case = &f["cpcorr"];
    let mut e = Engine::default();
    run(&mut e, case["setup"].as_str().unwrap());
    run(&mut e, "actual=cpcorr(mp,fp,moving,fixed);");
    close(
        matrix(&e, "actual").data(),
        &numbers(&case["fitted"]),
        1e-12,
    );
    close(
        matrix(&e, "actual").data(),
        &numbers(&case["known"]),
        0.10000000001,
    );
    // cpcorr does not mutate either point array or either image.
    run(
        &mut e,
        "again=cpcorr(mp,fp,moving,fixed); eq=double(isequal(actual,again));",
    );
    assert_eq!(matrix(&e, "eq").data(), &[1.]);
    // A rejected pair must not prevent the other pairs from being refined.
    run(
        &mut e,
        "mp=[mp;3 26]; fp=[fp;26 26]; actual=cpcorr(mp,fp,moving,fixed);",
    );
    let fitted = numbers(&case["fitted"]);
    let expected: Vec<_> = fitted[..4]
        .iter()
        .copied()
        .chain([3.])
        .chain(fitted[4..].iter().copied())
        .chain([26.])
        .collect();
    close(matrix(&e, "actual").data(), &expected, 1e-12);
}
#[test]
fn cpcorr_rejections_preserve_points_numpy_scipy_reference() {
    // References: NumPy constant/finite tests and SciPy-generated shifted
    // texture. These are the unchanged-coordinate rules in the public docs.
    let f = fixture();
    for setup in [
        "mp=[3 26]; fp=[26 26];",
        "mp=[26 26]; fp=[3 26];",
        "moving(:)=7; mp=[26 26]; fp=mp;",
        "fixed(:)=7; mp=[26 26]; fp=mp;",
        "moving(26,26)=NaN; mp=[26 26]; fp=mp;",
        "moving(26,26)=Inf; mp=[26 26]; fp=mp;",
        "fixed(26,26)=NaN; mp=[26 26]; fp=mp;",
        "fixed(26,26)=Inf; mp=[26 26]; fp=mp;",
        "mp=[33 26]; fp=[26 26];", // true correction exceeds four pixels
        "moving=reshape(sin((1:5472)*123.456),72,76); mp=[26 26]; fp=mp;",
    ] {
        let mut e = Engine::default();
        run(&mut e, f["cpcorr"]["setup"].as_str().unwrap());
        run(&mut e, setup);
        run(&mut e, "actual=cpcorr(mp,fp,moving,fixed);");
        close(matrix(&e, "actual").data(), matrix(&e, "mp").data(), 0.);
    }
    let mut e = Engine::default();
    run(
        &mut e,
        "actual=cpcorr(zeros(0,2),zeros(0,2),ones(12),ones(12));",
    );
    assert_eq!(matrix(&e, "actual").dims().as_ref(), &[0, 2]);
}
#[test]
fn cpstruct2pairs_numpy_id_matching_predictions_unmatched_and_order() {
    let f = fixture();
    let mut e = Engine::default();
    run(&mut e, f["cpstruct"]["setup"].as_str().unwrap());
    run(&mut e, "[m,f]=cpstruct2pairs(s); first=cpstruct2pairs(s);");
    close(
        matrix(&e, "m").data(),
        &numbers(&f["cpstruct"]["moving"]),
        0.,
    );
    close(
        matrix(&e, "f").data(),
        &numbers(&f["cpstruct"]["fixed"]),
        0.,
    );
    close(matrix(&e, "first").data(), matrix(&e, "m").data(), 0.);
    assert_eq!(matrix(&e, "m").dims().as_ref(), &[2, 2]);
    run(
        &mut e,
        "s.baseIdPairs=[1 99;2 7;3 0;4 42]; [m,f]=cpstruct2pairs(s);",
    );
    close(matrix(&e, "m").data(), &[11., 12.], 0.);
    run(
        &mut e,
        "s.inputBasePairs=zeros(0,2); [m,f]=cpstruct2pairs(s);",
    );
    assert_eq!(matrix(&e, "m").dims().as_ref(), &[0, 2]);
    assert_eq!(matrix(&e, "f").dims().as_ref(), &[0, 2]);
    run(
        &mut e,
        "s=struct('inputPoints',zeros(0,2),'basePoints',zeros(0,2),'inputBasePairs',zeros(0,2),'ids',[],'inputIdPairs',zeros(0,2),'baseIdPairs',zeros(0,2),'isInputPredicted',[],'isBasePredicted',[]); [m,f]=cpstruct2pairs(s);",
    );
    assert_eq!(matrix(&e, "m").dims().as_ref(), &[0, 2]);
}
#[test]
fn correlation_errors_documented_shapes_classes_and_arguments() {
    // Reference: MathWorks input contracts, no numerical expected values.
    for (code, needle) in [
        ("normxcorr2(ones(2),ones(4));", "non-constant"),
        ("normxcorr2(0.1*ones(7),ones(8));", "non-constant"),
        ("normxcorr2([1 2;3 4],ones(2));", "smaller"),
        ("normxcorr2([1 2;3 4],ones(1,4));", "smaller"),
        ("normxcorr2([],ones(4));", "nonempty"),
        ("normxcorr2([1 NaN],ones(4));", "finite"),
        ("normxcorr2([1 2],Inf*ones(4));", "finite"),
        ("normxcorr2([1 2i],ones(4));", "real 2-D"),
        ("normxcorr2(ones(2,2,2),ones(4));", "2-D"),
        ("normxcorr2('ab',ones(4));", "numeric"),
        ("normxcorr2([1 2]);", "input arguments"),
        ("[a,b]=normxcorr2([1 2],ones(4));", "output arguments"),
        ("cpcorr([1 2;3 4],[1 2],ones(30),ones(30));", "same number"),
        ("cpcorr([1 2 3],[1 2],ones(30),ones(30));", "M-by-2"),
        ("cpcorr(single([1 2]),[1 2],ones(30),ones(30));", "double"),
        ("cpcorr([1 NaN],[1 2],ones(30),ones(30));", "finite"),
        ("cpcorr([1 2],[1 2],ones(30));", "input arguments"),
        (
            "[a,b]=cpcorr([1 2],[1 2],ones(30),ones(30));",
            "output arguments",
        ),
        ("cpstruct2pairs(1);", "structure"),
        ("cpstruct2pairs(struct());", "missing field"),
        ("[a,b,c]=cpstruct2pairs(struct());", "output arguments"),
    ] {
        let err = Engine::default().execute(code).expect_err(code).to_string();
        assert!(err.contains(needle), "{code}: {err}");
    }
    let f = fixture();
    for (change, needle) in [
        ("s.inputBasePairs=[100 1];", "index"),
        ("s.inputBasePairs=[1.5 1];", "index"),
        ("s.inputIdPairs=[1 42;2 42];", "duplicate"),
        ("s.ids=[42;42];", "duplicate"),
        ("s.ids=[-1;42];", "nonnegative"),
        ("s.isInputPredicted=[0;0];", "prediction flags"),
        ("s.basePoints=[1 2 3];", "two-column"),
    ] {
        let mut e = Engine::default();
        run(&mut e, f["cpstruct"]["setup"].as_str().unwrap());
        run(&mut e, change);
        let err = e
            .execute("[m,f]=cpstruct2pairs(s);")
            .expect_err(change)
            .to_string();
        assert!(err.contains(needle), "{change}: {err}");
    }
}
#[test]
fn correlation_help_examples_and_registration() {
    // Reference: page examples use NumPy Pearson and indexing identities.
    for name in ["normxcorr2", "cpcorr", "cpstruct2pairs"] {
        let mut e = Engine::default();
        run(&mut e, &format!("found=exist('{name}','builtin');"));
        assert_eq!(matrix(&e, "found").data(), &[5.]);
        let page = e
            .execute(&format!("help {name}"))
            .unwrap()
            .output
            .join("\n");
        let mut count = 0;
        for example in page.lines().filter_map(|l| l.strip_prefix("Example: ")) {
            run(
                &mut Engine::default(),
                example.split("   %").next().unwrap(),
            );
            count += 1;
        }
        assert!(count > 0, "{name}: no runnable example");
    }
}

#[test]
fn normxcorr2_workspace_preflight_before_full_output_allocation() {
    // Reference: dimension arithmetic, (100+2-1)^2 doubles plus scratch;
    // wrapping in numel ensures the output cannot cause workspace refusal.
    let mut e = Engine::default();
    run(&mut e, "t=[1 2;3 4]; a=ones(100);");
    let mut limits = e.limits_active();
    limits.memory_bytes = e.workspace_bytes() + 180_000;
    limits.evaluation_units = None;
    e.limits_set(limits);
    let err = e
        .execute("n=numel(normxcorr2(t,a));")
        .expect_err("bounded scratch")
        .to_string();
    assert!(err.contains("normxcorr2: workspace memory limit"), "{err}");
}
