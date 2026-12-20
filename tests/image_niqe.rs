//! References: independent NumPy/SciPy paper equations and bundled LIVE model.
//! Reproduce fixtures: bash tool/ref-python.sh tool/refs/image/image_niqe.py.
use matrust::{Engine, Matrix, engine::Limits};
use serde_json::Value;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn reference() -> Value {
    serde_json::from_str(include_str!("fixtures/image/image_niqe/reference.json")).unwrap()
}
fn image(name: &str) -> String {
    format!(
        "imread('{}/tests/fixtures/image/image_niqe/{name}.pgm')",
        env!("CARGO_MANIFEST_DIR")
            .replace('\\', "/")
            .replace('\'', "''")
    )
}
fn run(e: &mut Engine, s: &str) {
    e.execute(s).unwrap_or_else(|err| panic!("{s}\n{err}"));
}
fn numbers(e: &mut Engine, s: &str) -> Vec<f64> {
    run(e, &format!("zz__=double({s});"));
    e.variables["zz__"].data().to_vec()
}
fn close(actual: &[f64], expected: &[f64], tolerance: f64) {
    assert_eq!(actual.len(), expected.len());
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (a - b).abs() <= tolerance,
            "at {i}: {a:.17} != {b:.17}, tolerance {tolerance}"
        );
    }
}
fn vector(v: &Value) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}
fn covariance(v: &Value) -> Vec<f64> {
    let lower = vector(v);
    assert_eq!(lower.len(), 666);
    let mut matrix = vec![0.; 36 * 36];
    let mut i = 0;
    for c in 0..36 {
        for r in c..36 {
            matrix[r + c * 36] = lower[i];
            matrix[c + r * 36] = lower[i];
            i += 1;
        }
    }
    matrix
}
// The oracle stores one bit per 16x16 block; expand through the cropped edges
// so equality still checks all pixels of the returned column-major masks.
fn expand_mask(v: &Value, h: usize, w: usize) -> Vec<f64> {
    let blocks = vector(v);
    (0..w)
        .flat_map(|c| {
            let blocks = &blocks;
            (0..h).map(move |r| blocks[r / 16 + (c / 16) * h.div_ceil(16)])
        })
        .collect()
}
fn error(s: &str, expected: &str) {
    let actual = Engine::default().execute(s).unwrap_err();
    assert!(
        actual.contains(expected),
        "{s}: expected {expected:?}, got {actual:?}"
    );
}

#[test]
fn niqe_features_and_default_score_numpy_paper() {
    let r = reference();
    let mut e = Engine::default();
    run(
        &mut e,
        &format!("I={}; m=fitniqe({{I,I}});", image("one_block")),
    );
    // Duplicating one patch exposes each of the 36 features as the model mean.
    close(
        &numbers(&mut e, "m.Mean"),
        &vector(&r["one_feature"]),
        2e-10,
    );
    close(&numbers(&mut e, "m.Covariance"), &[0.; 1296], 1e-25);
    run(
        &mut e,
        &format!("I={}; m=fitniqe({{I}}); s=niqe(I);", image("texture")),
    );
    close(
        &numbers(&mut e, "m.Mean"),
        &vector(&r["texture_mean"]),
        2e-10,
    );
    close(
        &numbers(&mut e, "m.Covariance"),
        &covariance(&r["texture_cov_lower"]),
        2e-10,
    );
    close(
        &numbers(&mut e, "s"),
        &[r["texture_score"].as_f64().unwrap()],
        2e-7,
    );
    run(
        &mut e,
        "d=niqeModel; s2=niqe(I,d); same=isequal(d,niqeModel); C=d.Covariance; mu=d.Mean;",
    );
    close(
        &numbers(&mut e, "s2"),
        &numbers(
            &mut Engine::default(),
            &format!("niqe({})", image("texture")),
        ),
        1e-10,
    );
    assert_eq!(numbers(&mut e, "same"), [1.]);
    // Pin the actual original pristine model, rather than a substitute fit.
    close(
        &numbers(&mut e, "mu(1:4)"),
        &[
            2.6013136801541448,
            0.9057027215337194,
            0.8120477842003849,
            0.09042670962815831,
        ],
        1e-12,
    );
    assert_eq!(numbers(&mut e, "d.BlockSize"), [96., 96.]);
    assert_eq!(numbers(&mut e, "d.SharpnessThreshold"), [0.]);
}

#[test]
fn niqe_fit_synthetic_numpy_and_blur_ordering() {
    let r = reference();
    let mut e = Engine::default();
    let imgs = (0..3)
        .map(|k| image(&format!("train{k}")))
        .collect::<Vec<_>>()
        .join(",");
    run(
        &mut e,
        &format!(
            "images={{{imgs}}}; model=fitniqe(images); sharp={}; blur={}; s=niqe(sharp,model); b=niqe(blur,model);",
            image("sharp"),
            image("blur")
        ),
    );
    close(
        &numbers(&mut e, "s"),
        &[r["sharp_score"].as_f64().unwrap()],
        3e-6,
    );
    close(
        &numbers(&mut e, "b"),
        &[r["blur_score"].as_f64().unwrap()],
        2e-3,
    );
    assert!(numbers(&mut e, "b")[0] > numbers(&mut e, "s")[0]);
    run(
        &mut e,
        "selected=fitniqe(images,'BlockSize',[48 96],'SharpnessThreshold',.95);",
    );
    assert_eq!(r["selected_blocks"].as_u64(), Some(21));
    close(
        &numbers(&mut e, "selected.Mean"),
        &vector(&r["fit_mean"]),
        3e-10,
    );
    close(
        &numbers(&mut e, "selected.Covariance"),
        &covariance(&r["fit_cov_lower"]),
        3e-10,
    );
    // Threshold is a training selection setting; the paper keeps all test patches.
    run(
        &mut e,
        "copy=selected; copy.SharpnessThreshold=1; a=niqe(sharp,selected); b=niqe(sharp,copy);",
    );
    close(&numbers(&mut e, "a"), &numbers(&mut e, "b"), 1e-10);
}

#[test]
fn niqe_model_constructor_properties_value_semantics_and_singular_solve() {
    let mut e = Engine::default();
    run(
        &mut e,
        "m=niqeModel(zeros(1,36),eye(36),[48 96],.4); n=m; n.Mean(2)=3; n.Covariance(1,1)=2; n.BlockSize=[24 48]; n.SharpnessThreshold=.5; a=m.Mean; b=n.Mean; p=properties(m); cls=class(m); ok=isa(m,'niqeModel');",
    );
    assert_eq!(numbers(&mut e, "a(2)"), [0.]);
    assert_eq!(numbers(&mut e, "b(2)"), [3.]);
    assert_eq!(numbers(&mut e, "m.Covariance(1,1)"), [1.]);
    assert_eq!(numbers(&mut e, "n.Covariance(1,1)"), [2.]);
    assert_eq!(numbers(&mut e, "m.BlockSize"), [48., 96.]);
    assert_eq!(numbers(&mut e, "n.BlockSize"), [24., 48.]);
    assert_eq!(numbers(&mut e, "numel(p)"), [4.]);
    assert_eq!(numbers(&mut e, "ok"), [1.]);
    assert_eq!(numbers(&mut e, "isa(m,'handle')"), [0.]);
    assert_eq!(
        numbers(&mut e, "isprop(m,'Mean') && ~isprop(m,'Bogus')"),
        [1.]
    );
    run(
        &mut e,
        "s=struct('model',m); c={m}; s.model.Mean(1)=7; c{1}.Mean(1)=8;",
    );
    assert_eq!(numbers(&mut e, "s.model.Mean(1)"), [7.]);
    assert_eq!(numbers(&mut e, "c{1}.Mean(1)"), [8.]);
    assert_eq!(numbers(&mut e, "m.Mean(1)"), [0.]);
    run(
        &mut e,
        &format!(
            "I={}; exact=fitniqe({{I,I}}); z=niqe(I,exact);",
            image("one_block")
        ),
    );
    close(&numbers(&mut e, "z"), &[0.], 1e-12);
    // Bounded degenerate feature convention and pseudoinverse distance stay finite.
    run(
        &mut e,
        "z=niqe(zeros(96),niqeModel(zeros(1,36),eye(36),[96 96],0));",
    );
    close(
        &numbers(&mut e, "z"),
        &[(10_f64 * 0.2 * 0.2 * 2.).sqrt()],
        1e-12,
    );
    run(
        &mut e,
        "big=niqeModel(zeros(1,36),eye(36)*1e308,[96 96],0); z=niqe(zeros(96),big);",
    );
    let tiny = numbers(&mut e, "z")[0];
    assert!(tiny.is_finite() && tiny > 0. && tiny < 1e-150);
}

#[test]
fn fitniqe_datastore_and_filename_cells() {
    let mut e = Engine::default();
    let folder = format!(
        "{}/tests/fixtures/image/image_niqe",
        env!("CARGO_MANIFEST_DIR")
            .replace('\\', "/")
            .replace('\'', "''")
    );
    let files = (0..3)
        .map(|k| format!("'{folder}/train{k}.pgm'"))
        .collect::<Vec<_>>()
        .join(",");
    run(
        &mut e,
        &format!(
            "d=imageDatastore({{{files}}}); m=fitniqe(d); n=fitniqe({{{files}}}); same=isequal(m,n); p=d.Files; ok=isa(d,'matlab.io.datastore.ImageDatastore');"
        ),
    );
    assert_eq!(numbers(&mut e, "same"), [1.]);
    assert_eq!(numbers(&mut e, "numel(p)"), [3.]);
    assert_eq!(
        numbers(&mut e, "isprop(d,'Files') && ~isprop(d,'Bogus')"),
        [1.]
    );
    assert_eq!(numbers(&mut e, "ok"), [1.]);
    run(
        &mut e,
        &format!(
            "d=imageDatastore('{folder}','FileExtensions','.pgm','IncludeSubfolders',true); count=numel(d.Files);"
        ),
    );
    assert!(numbers(&mut e, "count")[0] >= 8.);
}

#[test]
fn piqe_scores_and_full_masks_numpy_three_images() {
    let r = reference();
    let mut e = Engine::default();
    for (name, h, w) in [("blocky", 64, 64), ("noise", 64, 64), ("odd", 53, 67)] {
        run(
            &mut e,
            &format!("I={}; [s,a,b,n]=piqe(I);", image(&format!("piqe_{name}"))),
        );
        let expected = &r["piqe"][name];
        close(
            &numbers(&mut e, "s"),
            &[expected["score"].as_f64().unwrap()],
            2e-8,
        );
        for (mask, index) in [("a", 0), ("b", 1), ("n", 2)] {
            assert_eq!(
                numbers(&mut e, &format!("size({mask})")),
                [h as f64, w as f64]
            );
            assert_eq!(numbers(&mut e, &format!("islogical({mask})")), [1.]);
            close(
                &numbers(&mut e, mask),
                &expand_mask(&expected["block_masks"][index], h, w),
                0.,
            );
        }
        assert_eq!(numbers(&mut e, "nnz(b & ~a)+nnz(n & ~a)"), [0.]);
        let s = numbers(&mut e, "s")[0];
        assert!((0. ..=100.).contains(&s));
        // Partial output lists follow the documented activity/artifact/noise order.
        run(&mut e, "[s2,a2]=piqe(I); [s3,a3,b3]=piqe(I);");
        assert_eq!(
            numbers(&mut e, "isequal(a,a2)&&isequal(a,a3)&&isequal(b,b3)"),
            [1.]
        );
    }
    run(
        &mut e,
        "[s,a,b,n]=piqe(zeros(16)); v=[s,nnz(a),nnz(b),nnz(n)];",
    );
    assert_eq!(numbers(&mut e, "v"), [100., 0., 0., 0.]);
}

#[test]
fn niqe_piqe_image_classes_and_rgb() {
    let mut e = Engine::default();
    run(
        &mut e,
        &format!("I={}; s=niqe(I); p=piqe(I);", image("texture")),
    );
    let s = numbers(&mut e, "s");
    let p = numbers(&mut e, "p");
    for input in [
        "im2double(I)",
        "im2single(I)",
        "uint16(I)*uint16(257)",
        "im2int16(I)",
        "cat(3,I,I,I)",
    ] {
        close(&numbers(&mut e, &format!("niqe({input})")), &s, 1e-5);
        close(&numbers(&mut e, &format!("piqe({input})")), &p, 2e-8);
    }
    // RGB luminance weights checked independently against the documented
    // BT.601/NTSC coefficients, rather than another engine conversion.
    run(
        &mut e,
        "R=im2double(I); RGB=cat(3,R,R/2,R/4); L=(.298936021293775+.587043074451121/2+.114020904255103/4)*R; d=niqe(RGB)-niqe(L); q=piqe(RGB)-piqe(L);",
    );
    close(&numbers(&mut e, "d"), &[0.], 1e-8);
    close(&numbers(&mut e, "q"), &[0.], 1e-8);
}

#[test]
fn niqe_piqe_validation_errors_and_limits() {
    for (source, text) in [
        ("niqe()", "not enough input"),
        ("niqe(zeros(96),1)", "model must be a niqeModel"),
        ("niqe(zeros(95))", "at least 96-by-96"),
        ("piqe(zeros(15))", "at least 16-by-16"),
        ("niqe(true(96))", "image class"),
        ("piqe(uint32(ones(16)))", "image class"),
        ("niqe(zeros(96)+NaN)", "only finite"),
        ("piqe(zeros(16)+Inf)", "only finite"),
        ("niqe(zeros(96)+2)", "must be in [0,1]"),
        ("piqe(ones(16)*1i)", "complex images"),
        ("niqe(zeros(96,96,2))", "grayscale or RGB"),
        ("piqe([])", "nonempty"),
        ("niqeModel(1)", "expected zero inputs"),
        ("niqeModel(zeros(36,1),eye(36),[96 96],0)", "Mean must be"),
        (
            "niqeModel(zeros(1,36),eye(35),[96 96],0)",
            "Covariance must be",
        ),
        (
            "niqeModel(zeros(1,36),-eye(36),[96 96],0)",
            "positive semidefinite",
        ),
        ("niqeModel(zeros(1,36),eye(36),[95 96],0)", "positive even"),
        (
            "niqeModel(zeros(1,36),eye(36),[96 96],1.1)",
            "SharpnessThreshold",
        ),
        ("fitniqe(zeros(96))", "expected an ImageDatastore"),
        ("fitniqe({})", "must not be empty"),
        ("fitniqe({zeros(96)})", "no blocks pass"),
        (
            "fitniqe({ones(96)},'SharpnessThreshold',1)",
            "no blocks pass",
        ),
        ("fitniqe({ones(96)},'Bogus',1)", "unknown option"),
        ("fitniqe({ones(96)},'BlockSize')", "name-value pairs"),
        ("[a,b]=niqe(zeros(96))", "too many output"),
        ("[a,b,c,d,e]=piqe(zeros(16))", "too many output"),
        ("imageDatastore('missing-niqe-folder')", "does not exist"),
        ("niqeModel(true(1,36),eye(36),[96 96],0)", "Mean must be"),
        ("fitniqe(repmat({zeros(1)},1,4097))", "at most 4096"),
        (
            "imageDatastore('missing-niqe-folder','IncludeSubfolders',2)",
            "logical scalar",
        ),
        (
            "imageDatastore('missing-niqe-folder','ReadFcn',1)",
            "not supported",
        ),
    ] {
        error(source, text);
    }
    let mut e = Engine::with_limits(Limits {
        memory_bytes: 128 * 1024,
        ..Limits::default()
    });
    e.variables
        .insert("I".into(), Matrix::filled(96, 96, 0.).unwrap());
    assert!(e.execute("niqe(I);").unwrap_err().contains("memory limit"));
    let mut e = Engine::with_limits(Limits::local());
    e.variables
        .insert("I".into(), Matrix::filled(2049, 2049, 0.).unwrap());
    assert!(e.execute("niqe(I);").unwrap_err().contains("work limit"));
    error("m=niqeModel; m.Mean=1;", "Mean must be");
    error(
        "m=niqeModel; m.Covariance(1,2)=100;",
        "positive semidefinite",
    );
}

#[test]
fn niqe_long_work_cancels_and_recovers() {
    let mut e = Engine::default();
    run(&mut e, "I=reshape(mod((0:2985983)*37,256),1728,1728)/255;");
    let start = Instant::now();
    run(&mut e, "for k=1:3; s=niqe(I); end;");
    assert!(
        start.elapsed() >= Duration::from_millis(100),
        "cancellation workload must run for at least 100ms"
    );
    let flag = e.cancellation();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        flag.store(true, Ordering::Relaxed);
    });
    let result = e.execute("for k=1:3; s=niqe(I); end;");
    t.join().unwrap();
    let error = result.expect_err("long NIQE ignored cancellation");
    assert!(error.contains("cancelled"), "unexpected error: {error}");
    // The engine caller resets this persistent flag before the next job.
    e.cancellation().store(false, Ordering::Relaxed);
    run(&mut e, "p=piqe(zeros(16));");
    assert_eq!(numbers(&mut e, "p"), [100.]);
}

#[test]
fn niqe_piqe_gate_worker_timings() {
    // gate inherits release optimization; serial kernels intentionally do not
    // create pools. Exercise them under 1 and N ambient Rayon workers.
    for workers in [1, 4] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
            .install(|| {
                let mut e = Engine::default();
                run(&mut e, &format!("I={};", image("sharp")));
                for (name, source) in [
                    ("niqe", "s=niqe(I);"),
                    ("piqe", "p=piqe(I);"),
                    ("fitniqe", "m=fitniqe({I,I});"),
                ] {
                    run(&mut e, source); // Warm lazy tables/model in both settings.
                    let start = Instant::now();
                    for _ in 0..5 {
                        run(&mut e, source);
                    }
                    eprintln!(
                        "{name} 192x192, workers={workers}, mean of 5 warm calls: {:?}",
                        start.elapsed() / 5
                    );
                }
            });
    }
}
