//! References: SciPy orthonormal DCT, NumPy histograms, skimage rank entropy
//! on explicitly symmetric-padded images, SciPy circle/pixel quadrature and
//! the public fspecial segment-distance formula. No MATLAB measurements.
//! Reproduce: tool/ref-python.sh tool/refs/image/dct_entropy.py.
use matrust::{Array, Engine, Matrix};
use serde_json::Value as Json;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}
fn matrix(e: &Engine, name: &str) -> Matrix {
    if let Some(m) = e.variables.get(name) {
        return m.clone();
    }
    match e.array(name) {
        Some(Array::Numeric(m)) => m.clone(),
        other => panic!("{name}: {other:?}"),
    }
}
fn close(got: &[f64], want: &[f64], tol: f64, label: &str) {
    assert_eq!(got.len(), want.len(), "{label}");
    for (i, (&a, &b)) in got.iter().zip(want).enumerate() {
        assert!((a - b).abs() <= tol, "{label}[{i}]: {a} != {b}");
    }
}
fn fixtures(prefix: &str) {
    let json: Json = serde_json::from_str(include_str!("fixtures/image/dct_entropy.json")).unwrap();
    let mut tested = 0;
    for case in json["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if !name.starts_with(prefix) {
            continue;
        }
        let mut e = Engine::default();
        run(&mut e, case["setup"].as_str().unwrap());
        run(
            &mut e,
            &format!(
                "R={}; C=strcmp(class(R),'double');",
                case["expr"].as_str().unwrap()
            ),
        );
        let got = matrix(&e, "R");
        let dims: Vec<usize> = case["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as usize)
            .collect();
        let want: Vec<f64> = case["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        assert_eq!(got.dims(), dims, "{name}");
        close(
            got.data(),
            &want,
            1e-12,
            &format!("{name}: {}", case["source"]),
        );
        // Logical results are kept outside variables, so explicitly convert.
        run(&mut e, "C=double(C);");
        assert_eq!(matrix(&e, "C").data(), [1.], "{name}: output class");
        tested += 1;
    }
    assert!(tested > 0, "no cases for {prefix}");
}
fn zeros(e: &mut Engine, code: &str, expr: &str, tol: f64) {
    run(e, code);
    run(e, &format!("R={expr};"));
    let m = matrix(e, "R");
    close(m.data(), &vec![0.; m.data().len()], tol, expr);
}

#[test]
fn dct2_scipy_ortho_4x4_5x3_pad_crop() {
    fixtures("dct2_");
}
#[test]
fn idct2_scipy_ortho_4x4_5x3_pad_crop() {
    fixtures("idct2_");
}
#[test]
fn dct2_idct2_scipy_roundtrip_and_vector_axes() {
    let mut e = Engine::default();
    for (h, w) in [(4, 4), (5, 3), (1, 7), (7, 1), (1, 1)] {
        let code = format!("A=reshape(sin(1:{}),{h},{w});", h * w);
        zeros(&mut e, &code, "idct2(dct2(A))-A", 1e-12);
        zeros(&mut e, "", "dct2(idct2(A))-A", 1e-12);
    }
    zeros(
        &mut e,
        "A=uint8([0 20;30 255]);",
        "idct2(dct2(A))-double(A)",
        1e-12,
    );
    zeros(
        &mut e,
        "A=single([1 2;3 4]);",
        "idct2(dct2(A))-double(A)",
        1e-12,
    );
    run(&mut e, "R=dct2(zeros(0,3));");
    assert_eq!(matrix(&e, "R").dims().as_ref(), [0, 3]);
    run(&mut e, "R=idct2(zeros(2,0));");
    assert_eq!(matrix(&e, "R").dims().as_ref(), [2, 0]);
}
#[test]
fn dctmtx_scipy_basis_and_two_sided_transform() {
    fixtures("dctmtx_");
    let mut e = Engine::default();
    zeros(
        &mut e,
        "D=dctmtx(8);A=reshape(sin(1:64),8,8);",
        "D*A*D'-dct2(A)",
        1e-12,
    );
    zeros(&mut e, "", "D'*D-eye(8)", 1e-12);
    zeros(&mut e, "", "D'*dct2(A)*D-A", 1e-12);
}
#[test]
fn entropyfilt_numpy_skimage_symmetric_borders_uint8_logical() {
    fixtures("entropy_uint8_");
    fixtures("entropy_logical_");
}
#[test]
fn entropyfilt_numpy_quantization_and_independent_planes() {
    fixtures("entropy_uint16_");
    fixtures("entropy_uint32_");
    fixtures("entropy_double_");
    let mut e = Engine::default();
    zeros(
        &mut e,
        "I=reshape(uint8(0:23),[2 3 2 2]);J=entropyfilt(I,ones(3));K=reshape(I,[2 3 4]);J=reshape(J,[2 3 4]);",
        "J(:,:,3)-entropyfilt(K(:,:,3),ones(3))",
        1e-12,
    );
    run(&mut e, "R=entropyfilt(zeros(0,3));");
    assert_eq!(matrix(&e, "R").dims().as_ref(), [0, 3]);
}
#[test]
fn fspecial_disk_scipy_area_quadrature_octave_definition() {
    fixtures("disk_");
}
#[test]
fn fspecial_motion_numpy_documented_segment_distance() {
    fixtures("motion_");
}
#[test]
fn imhist_map_numpy_indexed_counts_and_draw() {
    fixtures("imhist_");
    let mut e = Engine::default();
    run(
        &mut e,
        "map=[0 0 0;1 0 0;0 1 0;0 0 1];[c,R]=imhist([1 4 2],map);",
    );
    assert_eq!(matrix(&e, "R").data(), [1., 2., 3., 4.]);
    run(&mut e, "[c,R]=imhist(uint8([0 3 1]),map);");
    assert_eq!(matrix(&e, "R").data(), [0., 1., 2., 3.]);
    run(
        &mut e,
        "figure; imhist(uint8([0 3 1]),map); figure; imhist(1,[1 0 0]);",
    );
    // The new indexed path accepts N-D X as documented, without changing
    // the existing grayscale dimensionality rule.
    run(&mut e, "R=imhist(reshape([1 2 1 2],[1 2 2]),map);");
    assert_eq!(matrix(&e, "R").data(), [2., 2., 0., 0.]);
    // Existing class-scaled histograms: NumPy documented-edge hand fixtures.
    run(&mut e, "R=imhist(uint8([0 1 2 255 128]),3);");
    assert_eq!(matrix(&e, "R").data(), [3., 1., 1.]);
    run(&mut e, "R=imhist(logical([1 0 1 1]));");
    assert_eq!(matrix(&e, "R").data(), [1., 3.]);
    run(&mut e, "R=imhist([0 0.25 0.5 0.75 1 NaN -1 2],5);");
    assert_eq!(matrix(&e, "R").data(), [2., 1., 1., 1., 2.]);
}
#[test]
fn documented_validation_and_workspace_errors() {
    for (code, text) in [
        ("dct2()", "not enough"),
        ("idct2()", "not enough"),
        ("dctmtx()", "not enough"),
        ("dct2(1,2,3,4)", "too many"),
        ("idct2(1,[2])", "two-element vector"),
        ("dct2(ones(2,2,2))", "2-D"),
        ("dct2(true(2))", "not logical"),
        ("dct2(1+i)", "complex"),
        ("dct2('x')", "numeric"),
        ("dct2(1,[0 2])", "positive integers"),
        ("idct2(1,2.5,3)", "positive integers"),
        ("dct2(1,524289,1)", "positive integers"),
        ("dctmtx(0)", "positive integers"),
        ("dctmtx([2 3])", "scalar"),
        ("dctmtx(100000)", "limit"),
        ("entropyfilt()", "not enough"),
        ("entropyfilt(1,1,1)", "too many"),
        ("entropyfilt(int16(1))", "I must be"),
        ("entropyfilt(int8(1))", "I must be"),
        ("entropyfilt(single(1))", "I must be"),
        ("entropyfilt(uint64(1))", "I must be"),
        ("entropyfilt(2)", "in [0, 1]"),
        ("entropyfilt(NaN)", "finite"),
        ("entropyfilt(1,ones(2))", "odd positive"),
        ("entropyfilt(1,[0 2 0])", "only 0 and 1"),
        ("entropyfilt(1,zeros(3))", "at least one"),
        ("entropyfilt(1,ones(1,4097))", "odd positive"),
        ("entropyfilt(1,ones(3,3,3))", "2-D"),
        ("entropyfilt(zeros(512),ones(1,1023))", "work limit"),
        ("fspecial('disk',0)", "radius must be positive"),
        ("fspecial('disk',Inf)", "finite real scalar"),
        ("fspecial('disk',5,1)", "too many"),
        ("fspecial('motion',0)", "len must be"),
        ("fspecial('motion',9,NaN)", "finite real scalar"),
        ("fspecial('motion',5000)", "len must be"),
        ("imhist([0 1],[0 0 0;1 1 1])", "within the colormap"),
        ("imhist(3,[0 0 0;1 1 1])", "within the colormap"),
        ("imhist(1,[0 0 2])", "in [0, 1]"),
        ("imhist(1,uint8([0 0 0]))", "double N-by-3"),
        ("imhist(int16(1),[0 0 0])", "indexed X"),
        ("imhist(1,[0 0;1 1])", "N-by-3"),
    ] {
        let err = Engine::default().execute(code).expect_err(code);
        assert!(err.contains(text), "{code}: expected {text:?}, got {err}");
    }
    let mut e = Engine::default();
    let limits = matrust::engine::Limits {
        memory_bytes: 4096,
        ..Default::default()
    };
    e.limits_set(limits);
    let err = e.execute("R=dct2(1,[32 32]);").unwrap_err();
    assert!(err.contains("workspace"), "{err}");
}
#[test]
fn new_help_examples_run_and_names_are_registered() {
    for name in [
        "dct2",
        "idct2",
        "dctmtx",
        "entropyfilt",
        "fspecial",
        "imhist",
    ] {
        assert!(matrust::session::FUNCTIONS.contains(&name));
        let page = matrust::help::page(name).unwrap();
        for code in page.lines().filter_map(|l| l.strip_prefix("Example:")) {
            run(
                &mut Engine::default(),
                code.split("   %").next().unwrap().trim(),
            );
        }
    }
}

/// Run the already-built gate executable with --ignored --nocapture. No
/// release build is needed; keep pool creation outside each measured sample.
#[test]
#[ignore = "manual timing after the single gate compilation"]
fn numerical_paths_timing_one_and_four_workers() {
    use std::time::Instant;
    for workers in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        pool.install(|| {
            let mut e=Engine::default();
            run(&mut e,"A=reshape(sin(1:262144),512,512);I=uint8(255*reshape(mod(1:65536,17)/16,256,256));");
            for (name,code) in [("dct2/idct2 512x512","R=idct2(dct2(A));"),
                ("dctmtx 256","R=dctmtx(256);"),("entropyfilt uint8 256x256 9x9","R=entropyfilt(I);"),
                ("disk radius 32","R=fspecial('disk',32);"),("motion len 65 theta 45","R=fspecial('motion',65,45);") ,
                ("indexed imhist 256x256","R=imhist(I,gray(256));")] {
                let mut samples=Vec::new();
                for _ in 0..3 { let start=Instant::now();run(&mut e,code);samples.push(start.elapsed().as_secs_f64()*1000.); }
                samples.sort_by(f64::total_cmp);
                eprintln!("B04 timing: {workers} workers, {name}: median {:.3} ms",samples[1]);
            }
        });
    }
}

#[test]
fn long_new_paths_are_cancellable() {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    for code in [
        "R=dct2(A);",
        "R=idct2(A);",
        "R=entropyfilt(I);",
        "R=fspecial('disk',900);",
    ] {
        let mut e = Engine::default();
        run(&mut e, "A=ones(1024);I=uint8(ones(512));");
        let cancel = e.cancellation();
        let start = Instant::now();
        let timer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(2));
            cancel.store(true, Ordering::Relaxed);
        });
        let result = e.execute(code);
        timer.join().unwrap();
        assert!(result.unwrap_err().contains("cancelled"), "{code}");
        assert!(start.elapsed() < Duration::from_secs(10), "{code}");
    }
}
