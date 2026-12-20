//! Reference: NumPy/SciPy implementation of Thirion (1998), eq. 4, and
//! Vercauteren et al. (2009), Algorithm 1, generated with
//! tool/ref-python.sh tool/refs/image/registration_demons.py.
use matrust::{Array, Engine, Matrix, engine::Limits};
use serde_json::Value;
use std::{sync::atomic::Ordering, time::Instant};

const REFERENCE: &str = "NumPy/SciPy Thirion 1998 / Vercauteren 2009";

fn fixture() -> Value {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/image/registration_demons.json")).unwrap();
    let source = f["source"].as_str().unwrap();
    assert!(source.contains("NumPy") && source.contains("SciPy") && source.contains("Thirion"));
    f
}

fn values(a: &Value) -> Vec<f64> {
    a["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}

fn dimensions(a: &Value) -> Vec<usize> {
    a["dims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as usize)
        .collect()
}

fn put(e: &mut Engine, name: &str, a: &Value) {
    let dims = dimensions(a);
    e.variables.insert(
        name.into(),
        Matrix::from_column_vec(dims[0], dims[1..].iter().product(), values(a))
            .unwrap()
            .with_dims(&dims)
            .unwrap(),
    );
}

fn setup(f: &Value) -> Engine {
    let mut e = Engine::default();
    put(&mut e, "M", &f["moving"]);
    put(&mut e, "F", &f["fixed"]);
    e
}

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|error| panic!("{code}: {error}"));
}

fn matrix(e: &Engine, name: &str) -> Matrix {
    match e.array(name) {
        Some(Array::Numeric(m)) => m,
        other => panic!("{name}: {other:?}"),
    }
}

fn close(got: &[f64], expected: &[f64], tolerance: f64) -> f64 {
    assert_eq!(got.len(), expected.len(), "{REFERENCE}");
    let mut max_error: f64 = 0.;
    for (i, (&g, &w)) in got.iter().zip(expected).enumerate() {
        assert!(
            g.is_finite() && (g - w).abs() <= tolerance,
            "{REFERENCE} at {i}: {g} != {w}, tolerance {tolerance}"
        );
        max_error = max_error.max((g - w).abs());
    }
    max_error
}

fn expected(e: &Engine, name: &str, a: &Value, tolerance: f64) -> f64 {
    let got = matrix(e, name);
    assert_eq!(got.dims(), dimensions(a));
    close(got.data(), &values(a), tolerance)
}

fn mse(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f64>() / a.len() as f64
}

fn warp_equals_registered(e: &mut Engine) {
    run(e, "W=double(imwarp(M,D)); Rdouble=double(R);");
    assert_eq!(matrix(e, "W").dims(), matrix(e, "Rdouble").dims());
    close(matrix(e, "W").data(), matrix(e, "Rdouble").data(), 0.);
}

#[test]
fn single_level_20_numpy_thirion_field_and_registered() {
    // Reference: NumPy/SciPy Thirion force on a smooth 32-by-32 image
    // analytically warped by the known smooth field in the generating script.
    let f = fixture();
    let mut e = setup(&f);
    run(
        &mut e,
        "[D,R]=imregdemons(M,F,20,'PyramidLevels',1,'DisplayWaitbar',false);",
    );
    let case = &f["cases"][0];
    let d_error = expected(&e, "D", &case["d"], 1e-9);
    let r_error = expected(&e, "R", &case["registered"], 1e-9);
    warp_equals_registered(&mut e);
    eprintln!(
        "imregdemons 32x32, 1 level x 20: max |D-NumPy|={d_error:.3e}, max |R-NumPy|={r_error:.3e}"
    );
}

#[test]
fn multilevel_numpy_reduces_mse_by_eighty_percent() {
    // Reference: NumPy/SciPy three-level pyramid, scalar 30 per level.
    let f = fixture();
    let mut e = setup(&f);
    run(&mut e, "[D,R]=imregdemons(M,F,30,'DisplayWaitbar',true);");
    let case = &f["cases"][1];
    expected(&e, "D", &case["d"], 1e-9);
    expected(&e, "R", &case["registered"], 1e-9);
    let before = mse(matrix(&e, "M").data(), matrix(&e, "F").data());
    let after = mse(matrix(&e, "R").data(), matrix(&e, "F").data());
    assert!(
        after <= 0.2 * before,
        "{REFERENCE}: MSE {before} -> {after}"
    );
    eprintln!("imregdemons multilevel MSE {before:.12e} -> {after:.12e}");
    warp_equals_registered(&mut e);
}

#[test]
fn per_level_vector_and_smoothing_numpy() {
    // Reference: NumPy/SciPy [12,7] iterations, sigma 1.5, coarse level first.
    let f = fixture();
    let case = &f["cases"][2];
    let mut e = setup(&f);
    for options in [
        "'AccumulatedFieldSmoothing',1.5,'DisplayWaitbar',0",
        "PyramidLevels=2,AccumulatedFieldSmoothing=1.5,DisplayWaitbar=1",
        "'pyr',2,'acc',1.5,'disp',false",
    ] {
        run(&mut e, &format!("[D,R]=imregdemons(M,F,[12;7],{options});"));
        expected(&e, "D", &case["d"], 1e-9);
        expected(&e, "R", &case["registered"], 1e-9);
    }
    warp_equals_registered(&mut e);
}

#[test]
fn volume_16x16x12_numpy_mse_warp_and_worker_timings() {
    // Reference: NumPy/SciPy 16-by-16-by-12 smooth volume, [15,10,5]
    // iterations. Both worker counts compare every component and voxel.
    let f = fixture();
    let volume = &f["volume"];
    for workers in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        pool.install(|| {
            let mut e = setup(volume);
            let start = Instant::now();
            run(&mut e, "[D,R]=imregdemons(M,F,[15 10 5],'PyramidLevels',3,'DisplayWaitbar',false);");
            let elapsed = start.elapsed();
            expected(&e, "D", &volume["d"], 1e-9);
            expected(&e, "R", &volume["registered"], 1e-9);
            let before = mse(matrix(&e, "M").data(), matrix(&e, "F").data());
            let after = mse(matrix(&e, "R").data(), matrix(&e, "F").data());
            assert!(after < 0.5 * before, "{REFERENCE}: MSE {before} -> {after}");
            warp_equals_registered(&mut e);
            eprintln!("imregdemons 16x16x12 [15,10,5], workers={workers}: {:.3} ms; MSE {before:.12e} -> {after:.12e}", elapsed.as_secs_f64() * 1000.);
        });
    }
}

#[test]
fn bright_border_numpy_zero_fill_and_imwarp_equality() {
    // Reference: NumPy/SciPy sampling mask; 60 displaced pixels leave the
    // centre hull. The zero fill can increase full-image MSE at bright edges.
    let f = fixture();
    let bright = &f["bright"];
    let mut e = setup(bright);
    run(&mut e, "[D,R]=imregdemons(M,F,20,'PyramidLevels',1);");
    expected(&e, "D", &bright["d"], 1e-9);
    expected(&e, "R", &bright["registered"], 1e-9);
    assert_eq!(
        matrix(&e, "R").data().iter().filter(|&&v| v == 0.).count(),
        bright["outside"].as_u64().unwrap() as usize
    );
    warp_equals_registered(&mut e);
}

#[test]
fn uint8_numpy_field_rounding_and_output_class() {
    // Reference: NumPy/SciPy raw 0..255 intensities and floor(x+0.5)
    // integer output; no intensity normalisation.
    let f = fixture();
    let case = &f["uint8"];
    let mut e = setup(case);
    run(
        &mut e,
        "M=uint8(M); F=uint8(F); [D,R]=imregdemons(M,F,[10 10]); actual=double(R); ok=double(isa(R,'uint8') && isa(D,'double'));",
    );
    expected(&e, "D", &case["d"], 1e-9);
    expected(&e, "actual", &case["registered"], 0.);
    assert_eq!(matrix(&e, "ok").data(), &[1.]);
    warp_equals_registered(&mut e);
}

#[test]
fn documented_classes_and_defaults_numpy_identity() {
    // Reference: NumPy Thirion force is exactly zero when fixed=moving;
    // MathWorks public imregdemons class list and defaults (100, 3, 1).
    for class in [
        "double", "single", "int8", "int16", "int32", "uint8", "uint16", "uint32", "logical",
    ] {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "M={class}(reshape(mod(0:71,7),8,9)); [D,R]=imregdemons(M,M); ok=double(isa(D,'double') && isa(R,'{class}') && isequal(R,M) && isequal(size(D),[8 9 2]));"
            ),
        );
        assert_eq!(matrix(&e, "ok").data(), &[1.], "{class}");
        assert!(matrix(&e, "D").data().iter().all(|&v| v == 0.));
        run(
            &mut e,
            "D1=imregdemons(M,M,1,'PyramidLevels',1); [D2,R]=imregdemons(M,M,[1 1 1],'DisplayWaitbar',1); ok=double(isequal(D1,D2));",
        );
        assert_eq!(matrix(&e, "ok").data(), &[1.]);
        warp_equals_registered(&mut e);
    }
}

#[test]
fn volume_field_interpolation_options_numpy_identity() {
    // Reference: NumPy/SciPy interpolation reproduces integer-grid samples
    // for an identity field, for nearest, linear and cubic interpolation.
    let mut e = Engine::default();
    run(
        &mut e,
        "M=reshape(1:192,8,8,3); [D,R]=imregdemons(M,M,1,'PyramidLevels',1);",
    );
    for option in [
        "'nearest'",
        "'linear'",
        "'cubic'",
        "InterpolationMethod='linear',FillValues=7,SmoothEdges=true",
    ] {
        run(
            &mut e,
            &format!("W=imwarp(M,D,{option}); ok=double(isequal(W,M));"),
        );
        assert_eq!(matrix(&e, "ok").data(), &[1.], "{option}");
    }
    for code in [
        "[a,b]=imwarp(M,D)",
        "imwarp(M,D,'OutputView',imref3d([8 8 3]))",
        "imwarp(M,D,'bad',1)",
        "imwarp(M,D,'FillValues',[1 2])",
    ] {
        assert!(e.execute(code).is_err(), "{code}");
    }
}

#[test]
fn size_class_and_option_errors_documented_contract() {
    // Reference: MathWorks public imregdemons argument forms/classes;
    // task requires size/class mismatches to be rejected explicitly.
    let mut e = Engine::default();
    for (code, needle) in [
        ("imregdemons(ones(8))", "not enough input"),
        ("imregdemons(ones(8),ones(9))", "same size"),
        ("imregdemons(ones(8,8,2),ones(8))", "same size"),
        ("imregdemons(single(ones(8)),ones(8))", "same class"),
        ("imregdemons(ones(8),uint8(ones(8)))", "same class"),
        ("imregdemons(uint64(ones(8)),ones(8))", "uint64"),
        ("imregdemons(ones(8),int64(ones(8)))", "int64"),
        ("imregdemons(complex(ones(8)),ones(8))", "complex"),
        ("imregdemons([],ones(8))", "empty"),
        ("imregdemons(ones(2,2,2,2),ones(2,2,2,2))", "2-D or 3-D"),
        ("imregdemons('image',ones(8))", "grayscale"),
        ("imregdemons([1 NaN;2 3],ones(2))", "finite"),
        ("imregdemons(ones(2),[1 Inf;2 3])", "finite"),
        ("imregdemons(ones(8),ones(8),0)", "positive integer"),
        ("imregdemons(ones(8),ones(8),1.5)", "positive integer"),
        ("imregdemons(ones(8),ones(8),Inf)", "positive integer"),
        ("imregdemons(ones(8),ones(8),[1 2;3 4])", "positive integer"),
        (
            "imregdemons(ones(8),ones(8),[1 2],'PyramidLevels',3)",
            "one iteration count",
        ),
        (
            "imregdemons(ones(8),ones(8),1,'PyramidLevels',0)",
            "positive integer",
        ),
        (
            "imregdemons(ones(8),ones(8),1,'PyramidLevels',NaN)",
            "positive integer",
        ),
        ("imregdemons(ones(2),ones(2),1)", "too small"),
        (
            "imregdemons(ones(1,8),ones(1,8),1,'PyramidLevels',1)",
            "at least 2",
        ),
        (
            "imregdemons(ones(8),ones(8),1,'AccumulatedFieldSmoothing',0)",
            "positive number",
        ),
        (
            "imregdemons(ones(8),ones(8),1,'AccumulatedFieldSmoothing',Inf)",
            "positive number",
        ),
        (
            "imregdemons(ones(8),ones(8),1,'DisplayWaitbar',2)",
            "logical scalar",
        ),
        (
            "imregdemons(ones(8),ones(8),1,'DisplayWaitbar',[true false])",
            "logical scalar",
        ),
        (
            "imregdemons(ones(8),ones(8),1,'PyramidLevels')",
            "needs a value",
        ),
        (
            "imregdemons(ones(8),ones(8),1,'Unknown',1)",
            "unknown parameter",
        ),
        ("[a,b,c]=imregdemons(ones(8),ones(8))", "Too many output"),
    ] {
        let error = e.execute(code).expect_err(code);
        assert!(
            error.contains(needle),
            "{code}: {error} (expected {needle})"
        );
    }
}

#[test]
fn workspace_bound_and_cancellation_documented_contract() {
    // Reference: public call form; engine admission/cancellation contract.
    // Input arrays fit individually; the complete demons workspace does not.
    let f = fixture();
    let limits = Limits {
        memory_bytes: 64 * 1024,
        ..Limits::default()
    };
    let mut e = Engine::with_limits(limits);
    put(&mut e, "M", &f["moving"]);
    put(&mut e, "F", &f["fixed"]);
    let error = e
        .execute("imregdemons(M,F,20,'PyramidLevels',1);")
        .unwrap_err();
    assert!(error.contains("memory limit"), "{error}");
    let mut e = setup(&f);
    let cancel = e.cancellation();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(10));
        cancel.store(true, Ordering::Relaxed);
    });
    let result = e.execute("imregdemons(M,F,1000000,'PyramidLevels',1);");
    thread.join().unwrap();
    let error = result.unwrap_err();
    assert!(error.to_lowercase().contains("cancel"), "{error}");
}
