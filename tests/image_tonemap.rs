//! References: NumPy/skimage CLAHE, SciPy sparse WLS, and exact NumPy Paris 2011.
//! Regenerate: bash tool/ref-python.sh tool/refs/image/image_tonemap.py.
use matrust::{Engine, engine::Limits};
use serde_json::Value as Json;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_tonemap.json")).unwrap()
}
fn list(v: &Json) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
fn literal(v: &[f64]) -> String {
    format!(
        "[{}]",
        v.iter()
            .map(|x| format!("{x:.17e}"))
            .collect::<Vec<_>>()
            .join(" ")
    )
}
fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}\n{err}"));
}
fn values(e: &mut Engine, expression: &str) -> Vec<f64> {
    run(e, &format!("zz__=double({expression});"));
    e.variables["zz__"].data().to_vec()
}
fn references(prefix: &str, class: &str) {
    let f = fixture();
    for case in f["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with(prefix))
    {
        let mut e = Engine::default();
        let dims = list(&case["dims"]);
        let shape = dims
            .iter()
            .map(|n| format!("{}", *n as usize))
            .collect::<Vec<_>>()
            .join(",");
        run(
            &mut e,
            &format!(
                "H=reshape({},{shape}); O={};",
                literal(&list(&case["input"])),
                case["expression"].as_str().unwrap()
            ),
        );
        let actual = values(&mut e, "O");
        let expected = list(&case["expected"]);
        assert_eq!(actual.len(), expected.len());
        let tol = case["tolerance"].as_f64().unwrap();
        for (i, (&a, &b)) in actual.iter().zip(&expected).enumerate() {
            assert!(
                (a - b).abs() <= tol,
                "{}: {} at {i}: {a} != {b} (tol {tol})",
                case["name"],
                case["source"]
            );
        }
        assert_eq!(values(&mut e, &format!("isa(O,'{class}')")), [1.]);
        assert_eq!(values(&mut e, "size(O)"), dims);
        assert!(
            actual.iter().all(|x| x.is_finite()
                && *x >= 0.
                && *x <= if class == "uint8" { 255. } else { 1. })
        );
    }
}
#[test]
fn tonemap_numpy_skimage_clahe_synthetic_hdr() {
    // skimage equalize_adapthist: kernel_size=ceil(shape/NumberOfTiles),
    // clip_limit=.01, nbins=256; output compared within 2/255.
    references("tonemap_", "uint8");
}
#[test]
fn tonemapfarbman_numpy_scipy_wls_all_options() {
    // scipy.sparse.linalg.spsolve, Farbman 2008. Internal unit test additionally
    // checks each WLS base and prequantized luminance to 1e-6.
    references("farbman_", "uint8");
}
#[test]
fn localtonemap_numpy_exact_paris_laplacian_8x8() {
    // Exact per-coefficient NumPy Paris 2011, versus sampled 128-level filtering.
    references("local_", "single");
}
#[test]
fn hdr_black_constant_grayscale_and_exposure_numpy() {
    // NumPy closed forms: absolute black maps to zero; constant positive local
    // luminance maps to 1; neutral restoration preserves equal channels.
    let mut e = Engine::default();
    for function in ["tonemap", "tonemapfarbman", "localtonemap"] {
        run(&mut e, &format!("O={function}(single(zeros(8,8,3)));"));
        assert!(values(&mut e, "O").iter().all(|x| *x == 0.));
    }
    run(&mut e, "O=localtonemap(single(ones(4,5)));");
    assert_eq!(values(&mut e, "O"), vec![1.; 20]);
    run(
        &mut e,
        "H=reshape(logspace(-2,3,64),8,8); A=tonemapfarbman(H,'Exposure',.2); B=tonemapfarbman(H,'Exposure',2);",
    );
    assert!(
        values(&mut e, "A")
            .iter()
            .zip(values(&mut e, "B"))
            .all(|(a, b)| *a <= b)
    );
    run(&mut e, "O=tonemapfarbman(cat(3,H,H,H),'Saturation',0);");
    let v = values(&mut e, "O");
    assert_eq!(&v[..64], &v[64..128]);
    assert_eq!(&v[..64], &v[128..]);
    // A row/column HDR and a one-pixel HDR remain valid for non-tiled operators.
    for shape in ["1,8", "8,1", "1,1"] {
        run(
            &mut e,
            &format!("O=localtonemap(single(ones({shape}))); P=tonemapfarbman(ones({shape}));"),
        );
        assert!(values(&mut e, "O").iter().all(|x| *x == 1.));
        assert!(values(&mut e, "P").iter().all(|x| *x == 255.));
    }
}
#[test]
fn localtonemap_range_compression_monotone_numpy() {
    // NumPy Paris reference: compression raises the lower plateau relative to
    // the upper plateau of this textured two-exposure image.
    let mut e = Engine::default();
    run(
        &mut e,
        "[X,Y]=meshgrid(1:8,1:8); H=single(exp(5*(X>4)+.15*sin(Y)));",
    );
    let mut last = 0.;
    for compression in [0., 0.25, 0.5, 0.75, 1.] {
        run(
            &mut e,
            &format!("O=localtonemap(H,'RangeCompression',{compression});"),
        );
        let v = values(&mut e, "O");
        let shadow = v[..32].iter().sum::<f64>() / 32.;
        assert!(
            shadow >= last - 1e-6,
            "RangeCompression={compression}: {shadow} < {last}"
        );
        last = shadow;
    }
}
#[test]
fn documented_errors_limits_and_cancellation() {
    // Contracts from the MathWorks function reference pages; no numerical oracle.
    let mut e = Engine::default();
    run(&mut e, "H=ones(8,8,3); G=single(H);");
    for source in [
        "tonemap()",
        "tonemap(ones(8))",
        "tonemap(uint8(H))",
        "tonemap(-H)",
        "tonemap(H*NaN)",
        "tonemap(H*Inf)",
        "tonemap(zeros(0,8,3))",
        "tonemap(complex(H,H))",
        "tonemap(ones(2,2,3,2))",
        "tonemap(H,'AdjustLightness',[.8 .1])",
        "tonemap(H,'AdjustLightness',[-.1 1])",
        "tonemap(H,'AdjustSaturation',0)",
        "tonemap(H,'NumberOfTiles',[1 2])",
        "tonemap(H,'NumberOfTiles',[2.5 2])",
        "tonemap(H,'NumberOfTiles',[9 2])",
        "tonemap(H,'NumberOfTiles',[2 2 2])",
        "tonemap(H,'bad',1)",
        "tonemap(H,'AdjustSaturation')",
        "tonemapfarbman(H,'Exposure',0)",
        "tonemapfarbman(H,'RangeCompression',2)",
        "tonemapfarbman(H,'Saturation',-1)",
        "tonemapfarbman(H,'NumberOfScales',0)",
        "tonemapfarbman(H,'NumberOfScales',17)",
        "tonemapfarbman(H,'Weights',[1 0])",
        "tonemapfarbman(H,'Weights',ones(2))",
        "tonemapfarbman(H,'NumberOfScales',2,'Weights',1)",
        "tonemapfarbman(H,'Gamma',2)",
        "tonemapfarbman(H,'RangeSigma',.5)",
        "localtonemap(H)",
        "localtonemap(G,'RangeCompression',-.1)",
        "localtonemap(G,'EnhanceContrast',1.1)",
        "localtonemap(G,'EnhanceContrast',NaN)",
        "localtonemap(G,'bad',1)",
        "[a,b]=tonemap(H)",
        "[a,b]=tonemapfarbman(H)",
        "[a,b]=localtonemap(G)",
    ] {
        assert!(e.execute(source).is_err(), "must reject {source}");
    }
    let limits = Limits {
        memory_bytes: 4096,
        ..Limits::default()
    };
    let mut small = Engine::with_limits(limits);
    run(&mut small, "H=ones(8,8,3);");
    assert!(
        small
            .execute("O=tonemap(H);")
            .unwrap_err()
            .contains("workspace")
    );
    let cancel = e.cancellation();
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(e.execute("O=tonemapfarbman(H);").is_err());
}

#[test]
#[ignore = "manual optimized gate-profile measurement; no timing assertion"]
fn gate_profile_worker_timings() {
    // Deterministic NumPy-style synthetic HDR. No nested pools and no timing
    // pass/fail threshold: the shared host can be heavily loaded.
    for workers in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        pool.install(|| {
            for side in [16, 128] {
                let mut e = Engine::default();
                run(&mut e, &format!("A=reshape(logspace(-2,3,{}),{side},{side}); H=cat(3,A,.8*A,.5*A); G=single(H);", side*side));
                for expression in ["tonemap(H)", "tonemapfarbman(H)", "localtonemap(G)"] {
                    let start = std::time::Instant::now();
                    for _ in 0..3 { run(&mut e, &format!("O={expression};")); }
                    eprintln!("tone-map benchmark: workers={workers}, side={side}, {expression}, mean_ms={:.3}", start.elapsed().as_secs_f64()*1000./3.);
                }
            }
        });
    }
}
