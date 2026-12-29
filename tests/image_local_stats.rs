//! References: persisted GNU Octave image outputs and independent NumPy/SciPy
//! replicas in tool/refs/image/local_stats{.py,_octave.m}. No MATLAB measurements.
use matrust::{Array, Engine, Matrix};
use serde_json::Value as Json;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}
fn mat(e: &Engine, name: &str) -> Matrix {
    if let Some(m) = e.variables.get(name) {
        return m.clone();
    }
    match e.array(name) {
        Some(Array::Numeric(m)) => m.clone(),
        x => panic!("{name}: {x:?}"),
    }
}
fn values(json: &Json) -> Vec<f64> {
    if let Some(a) = json.as_array() {
        a.iter().map(|v| v.as_f64().unwrap_or(f64::NAN)).collect()
    } else {
        vec![json.as_f64().unwrap()]
    }
}
fn close(got: &[f64], want: &[f64], tol: f64, label: &str) {
    assert_eq!(got.len(), want.len(), "{label}: length");
    for (i, (&a, &b)) in got.iter().zip(want).enumerate() {
        assert!(
            (a - b).abs() <= tol || (a.is_nan() && b.is_nan()),
            "{label}[{i}]: {a} != {b} (tol {tol})"
        );
    }
}
fn fixtures(file: &str, prefix: &str) {
    let json: Json = serde_json::from_str(file).unwrap();
    let mut tested = 0;
    for c in json["cases"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        if !name.starts_with(prefix)
            || (name.starts_with("stdfilt_") && name.ends_with("_singleton"))
        {
            continue;
        }
        let mut e = Engine::default();
        run(&mut e, c["setup"].as_str().unwrap());
        let expr = c["expr"].as_str().unwrap();
        run(
            &mut e,
            &format!(
                "{}={expr}; C=double(strcmp(class(R),'{}')); D=double(R);",
                if c["two"].as_bool().unwrap_or(false) {
                    "[R,noise]"
                } else {
                    "R"
                },
                c["class"].as_str().unwrap()
            ),
        );
        assert_eq!(mat(&e, "C").data(), [1.], "{name}: output class");
        let got = mat(&e, "D");
        let dims: Vec<usize> = values(&c["dims"]).iter().map(|&v| v as usize).collect();
        assert_eq!(got.dims().as_ref(), dims, "{name}: dimensions");
        let class = c["class"].as_str().unwrap();
        let tol = if class == "single" {
            3e-5
        } else if ["uint32", "int32"].contains(&class) {
            1.
        } else {
            1e-9
        };
        close(
            got.data(),
            &values(&c["data"]),
            tol,
            &format!("{name}: {}", c["source"]),
        );
        if c["two"].as_bool().unwrap_or(false) {
            run(&mut e, "D=double(noise);");
            close(
                mat(&e, "D").data(),
                &values(&c["noise"]),
                if class == "single" { 2e-5 } else { 1e-11 },
                name,
            );
        }
        tested += 1;
    }
    assert!(tested > 0, "missing fixture prefix {prefix}");
}
const OCTAVE: &str = include_str!("fixtures/image/local_stats_octave.json");
const NUMPY: &str = include_str!("fixtures/image/local_stats_numpy.json");

#[test]
fn ordfilt2_octave_classes_padding_offsets_and_even_domain() {
    fixtures(OCTAVE, "ord_");
}
#[test]
fn rangefilt_octave_classes_default_and_nd_neighborhoods() {
    fixtures(OCTAVE, "rangefilt_");
}
#[test]
fn stdfilt_octave_classes_sample_normalization_and_nd_neighborhoods() {
    fixtures(OCTAVE, "stdfilt_");
    fixtures(NUMPY, "std_64_");
}
#[test]
fn wiener2_octave_classes_even_windows_and_noise_output() {
    fixtures(OCTAVE, "wiener_");
}
#[test]
fn rangefilt_numpy_asymmetric_in_bounds_border_and_signed_class() {
    fixtures(NUMPY, "range_");
    let mut e = Engine::default();
    run(
        &mut e,
        "R=rangefilt([1 7 2;4 3 9;6 8 5],[1 1 0;0 1 0;0 0 0]);",
    );
    // At the top edge only the center is selected in bounds; mirroring would
    // incorrectly produce 6 at (1,2). This assertion targets the review finding.
    assert_eq!(mat(&e, "R").data(), [0., 3., 2., 0., 6., 5., 0., 7., 6.]);
}
#[test]
fn imsharpen_numpy_gray_rgb_lab_options_and_classes() {
    fixtures(NUMPY, "sharpen_");
}

fn draw(code: &str) -> Vec<f64> {
    let mut e = Engine::default();
    run(&mut e, "rng(1729);");
    run(&mut e, code);
    run(&mut e, "D=double(R);");
    let data = mat(&e, "D").data().to_vec();
    assert_eq!(data.len(), 256 * 256, "statistics use a 256-by-256 image");
    data
}
fn moments(a: &[f64], mean: f64, variance: f64, mean_tol: f64, var_tol: f64, label: &str) {
    let m = a.iter().sum::<f64>() / a.len() as f64;
    let v = a.iter().map(|x| (x - m).powi(2)).sum::<f64>() / a.len() as f64;
    assert!(
        (m - mean).abs() < mean_tol,
        "{label}: mean {m}, expected {mean} +/- {mean_tol}"
    );
    assert!(
        (v - variance).abs() < var_tol,
        "{label}: variance {v}, expected {variance} +/- {var_tol}"
    );
}
#[test]
fn imnoise_numpy_gaussian_and_localvar_statistics_256_seeded() {
    // >=5 standard-error tolerances; clipping at 0.5 is negligible here.
    let a = draw("R=imnoise(0.5*ones(256),'gaussian',0.02,0.0025);");
    moments(&a, 0.52, 0.0025, 0.001, 0.00012, "Gaussian NumPy law");
    let a = draw("R=imnoise(0.5*ones(256),'gaussian');");
    moments(&a, 0.5, 0.01, 0.0016, 0.0004, "Gaussian defaults");
    let a = draw("R=imnoise(0.5*ones(256),'gaussian',0.01);");
    moments(&a, 0.51, 0.01, 0.0016, 0.0004, "Gaussian mean-only form");
    let a = draw(
        "V=[0.0004*ones(256,128) 0.0036*ones(256,128)]; R=imnoise(0.5*ones(256),'localvar',V);",
    );
    moments(
        &a[..32768],
        0.5,
        0.0004,
        0.0008,
        0.000025,
        "Local variance low",
    );
    moments(
        &a[32768..],
        0.5,
        0.0036,
        0.0018,
        0.00015,
        "Local variance high",
    );
    let a = draw(
        "A=[0.25*ones(256,128) 0.75*ones(256,128)]; R=imnoise(A,'localvar',[0 0.5 1],[0.0004 0.0016 0.0036]);",
    );
    moments(
        &a[..32768],
        0.25,
        0.001,
        0.0012,
        0.00006,
        "Interpolated local variance low",
    );
    moments(
        &a[32768..],
        0.75,
        0.0026,
        0.0016,
        0.00013,
        "Interpolated local variance high",
    );
}
#[test]
fn imnoise_numpy_uniform_speckle_and_salt_pepper_statistics_256_seeded() {
    let a = draw("R=imnoise(0.5*ones(256),'speckle');");
    moments(&a, 0.5, 0.0125, 0.0025, 0.0004, "Uniform speckle defaults");
    let a = draw("R=imnoise(0.5*ones(256),'speckle',0.02);");
    moments(&a, 0.5, 0.005, 0.0015, 0.0002, "Uniform speckle");
    assert!(
        a.iter()
            .all(|x| (x - 0.5).abs() <= 0.5 * (12f64 * 0.02).sqrt())
    );
    for (suffix, density) in [("", 0.05), (",0.12", 0.12)] {
        let a = draw(&format!(
            "R=imnoise(0.5*ones(256),'salt & pepper'{suffix});"
        ));
        let pepper = a.iter().filter(|&&x| x == 0.).count() as f64 / a.len() as f64;
        let salt = a.iter().filter(|&&x| x == 1.).count() as f64 / a.len() as f64;
        assert!(
            (pepper - density / 2.).abs() < 0.003 && (salt - density / 2.).abs() < 0.003,
            "salt={salt} pepper={pepper}"
        );
        assert!(a.iter().all(|x| [0., 0.5, 1.].contains(x)));
        moments(
            &a,
            0.5,
            density / 4.,
            0.003,
            0.0015,
            "Salt and pepper NumPy mixture",
        );
    }
}
#[test]
fn imnoise_numpy_poisson_statistics_all_class_scales_256_seeded() {
    for (code, scale, mean, var, mt, vt) in [
        (
            "R=imnoise(6e-12*ones(256),'poisson');",
            1e12,
            6.,
            6.,
            0.08,
            0.25,
        ),
        (
            "R=imnoise(single(6e-6*ones(256)),'poisson');",
            1e6,
            6.,
            6.,
            0.08,
            0.25,
        ),
        (
            "R=imnoise(uint8(20*ones(256)),'poisson');",
            1.,
            20.,
            20.,
            0.13,
            0.7,
        ),
        (
            "R=imnoise(uint16(1000*ones(256)),'poisson');",
            1.,
            1000.,
            1000.,
            0.7,
            35.,
        ),
    ] {
        let a: Vec<f64> = draw(code).iter().map(|x| x * scale).collect();
        moments(&a, mean, var, mt, vt, code);
        assert!(
            a.iter().all(|x| (x - x.round()).abs() < 2e-5),
            "Poisson counts are integers before scaling"
        );
    }
    let a: Vec<f64> = draw("R=imnoise(0.4*ones(256),'poisson');")
        .iter()
        .map(|x| (x - 0.4) * 1e6)
        .collect();
    moments(&a, 0., 0.4, 0.015, 0.02, "Large-mean Poisson (lambda 4e11)");
}
#[test]
fn imnoise_numpy_zero_parameters_class_clipping_and_nd_exact() {
    let mut e = Engine::default();
    for (cls, input, lo, hi) in [
        ("double", "[-1 0.25 2]", "0", "1"),
        ("single", "[-1 0.25 2]", "0", "1"),
        ("uint8", "[0 64 255]", "0", "255"),
        ("uint16", "[0 20000 65535]", "0", "65535"),
        ("int16", "[-32768 0 32767]", "-32768", "32767"),
    ] {
        run(
            &mut e,
            &format!("A={cls}({input}); B={cls}(min(max(double(A),{lo}),{hi}));"),
        );
        for expr in [
            "imnoise(A,'gaussian',0,0)",
            "imnoise(A,'speckle',0)",
            "imnoise(A,'salt & pepper',0)",
            "imnoise(A,'localvar',zeros(size(A)))",
            "imnoise(A,'localvar',[0 1],[0 0])",
        ] {
            run(
                &mut e,
                &format!("R={expr}; assert(isequal(R,B)); assert(strcmp(class(R),'{cls}'));"),
            );
        }
        // Exact, clipped deterministic Gaussian shifts in the unit scale.
        run(
            &mut e,
            &format!(
                "R=imnoise(A,'gaussian',2,0); assert(all(R(:)=={cls}({hi}))); R=imnoise(A,'gaussian',-2,0); assert(all(R(:)=={cls}({lo})));"
            ),
        );
        run(
            &mut e,
            &format!(
                "R=imnoise(A,'salt & pepper',1); assert(all((R(:)=={cls}({lo})) | (R(:)=={cls}({hi}))));"
            ),
        );
        for expr in [
            "imnoise(A,'gaussian',0,10)",
            "imnoise(A,'speckle',10)",
            "imnoise(A,'localvar',10*ones(size(A)))",
        ] {
            run(
                &mut e,
                &format!(
                    "R={expr}; assert(strcmp(class(R),'{cls}')); assert(all(double(R(:))>={lo})); assert(all(double(R(:))<={hi}));"
                ),
            );
        }
    }
    for cls in ["double", "single", "uint8", "uint16"] {
        run(
            &mut e,
            &format!(
                "A={cls}(zeros(2)); R=imnoise(A,'poisson'); assert(isequal(R,A)); A={cls}(ones(256)*1e8); R=imnoise(A,'poisson'); assert(strcmp(class(R),'{cls}'));"
            ),
        );
    }
    run(
        &mut e,
        "A=reshape(0.5*ones(8,1),[2 2 2]); R=imnoise(A,'localvar',zeros(2,2,2)); assert(isequal(R,A)); R=imnoise(A,'gaussian',0,0); assert(isequal(size(R),[2 2 2]));",
    );
    // Linear variance interpolation agrees with the direct variance-array form.
    run(
        &mut e,
        "A=[0.25 0.5 0.75]; rng(27); B=imnoise(A,'localvar',[0 0.5 1],[0.000004 0.000016 0.000036]); rng(27); R=imnoise(A,'localvar',[0.000010 0.000016 0.000026]); D=R-B;",
    );
    close(
        mat(&e, "D").data(),
        &[0.; 3],
        1e-14,
        "NumPy linear localvar interpolation",
    );
}
#[test]
fn imnoise_rng_reproducible_shared_stream_all_modes() {
    let mut e = Engine::default();
    for opts in [
        "'gaussian'",
        "'localvar',0.001*ones(8)",
        "'localvar',[0 1],[0.001 0.002]",
        "'poisson'",
        "'salt & pepper',0.5",
        "'speckle'",
    ] {
        run(
            &mut e,
            &format!(
                "A=0.5*ones(8); rng(19); X=imnoise(A,{opts}); rng(19); Y=imnoise(A,{opts}); assert(isequal(X,Y)); rng(20); Z=imnoise(A,{opts}); assert(~isequal(X,Z)); rng(19); t=rand(3); Z=imnoise(A,{opts}); assert(~isequal(X,Z));"
            ),
        );
    }
    // The normal draws are exactly the engine's global randn stream.
    run(
        &mut e,
        "rng(42); R=imnoise(0.5*ones(8),'gaussian',0,0.0001); rng(42); Z=randn(8); D=R-(0.5+0.01*Z);",
    );
    close(mat(&e, "D").data(), &[0.; 64], 1e-15, "shared randn stream");
}
#[test]
fn local_stats_documented_validation_and_workspace_errors() {
    for (code, text) in [
        ("ordfilt2()", "not enough"),
        ("ordfilt2(1,0,1)", "order must be"),
        ("ordfilt2(1,2,1)", "order must be"),
        ("ordfilt2(1,1,0)", "at least one"),
        ("ordfilt2(1,1,[1 2])", "only 0 and 1"),
        ("ordfilt2(1,1,ones(3),1)", "same size"),
        ("ordfilt2(1,1,1,'replicate')", "padopt"),
        ("ordfilt2(1,1,1,'zeros',1)", "invalid arguments"),
        ("ordfilt2(ones(2,2,2),1,1)", "2-D"),
        ("rangefilt(1,ones(2))", "and odd"),
        ("rangefilt(1,zeros(3))", "at least one"),
        ("stdfilt(1,[0 NaN 1])", "only 0 and 1"),
        ("stdfilt(1,ones(1,4097))", "bounded"),
        ("wiener2(true(2))", "I must be"),
        ("wiener2(1,[0 1])", "positive integers"),
        ("wiener2(1,[3 3],-1)", "noise must be"),
        ("wiener2(ones(2,2,2))", "2-D"),
        ("[a,b,c]=wiener2(1)", "too many output"),
        ("imnoise(1)", "not enough"),
        ("imnoise(1,'unknown')", "unknown noise type"),
        ("imnoise(true(2),'gaussian')", "I must be"),
        ("imnoise(uint32(1),'gaussian')", "I must be"),
        ("imnoise(int16(1),'poisson')", "does not support int16"),
        ("imnoise(1,'poisson',1)", "too many"),
        ("imnoise(1,'gaussian',0,-1)", "nonnegative"),
        ("imnoise(1,'gaussian',NaN)", "finite real scalar"),
        ("imnoise(1,'salt & pepper',1.1)", "density must be"),
        ("imnoise(1,'speckle',-1)", "nonnegative"),
        ("imnoise(ones(2),'localvar',1)", "same size"),
        ("imnoise(1,'localvar',-1)", "nonnegative"),
        ("imnoise(1,'localvar',[0 1],[0 1 2])", "equal-length"),
        ("imnoise(1,'localvar',[0 0 1],[1 1 1])", "increase strictly"),
        ("imnoise(1,'localvar',[0 1],[-1 0])", "nonnegative"),
        ("imnoise(NaN,'gaussian')", "finite"),
        ("imsharpen()", "not enough"),
        ("imsharpen(true(2))", "unsupported image class"),
        ("imsharpen(ones(2,2,2))", "grayscale or RGB"),
        ("imsharpen(1,'Radius')", "name-value"),
        ("imsharpen(1,'Radius',0)", "Radius must be positive"),
        ("imsharpen(1,'Amount',-1)", "Amount must be"),
        ("imsharpen(1,'Threshold',2)", "Threshold must be"),
        ("imsharpen(1,'bogus',1)", "unknown option"),
        ("imsharpen(1,'Radius',NaN)", "finite real scalar"),
        ("imsharpen(1+i)", "real numeric"),
    ] {
        let err = Engine::default().execute(code).expect_err(code);
        assert!(err.contains(text), "{code}: expected {text:?}, got {err}");
    }
    for code in [
        "R=ordfilt2(A,1,ones(3));",
        "R=rangefilt(A);",
        "R=stdfilt(A);",
        "R=wiener2(A);",
        "R=imnoise(A,'gaussian');",
        "R=imsharpen(A);",
    ] {
        let mut e = Engine::default();
        run(&mut e, "A=ones(16);");
        let limits = matrust::engine::Limits {
            memory_bytes: 4096,
            ..Default::default()
        };
        e.limits_set(limits);
        let err = e.execute(code).expect_err(code);
        assert!(err.contains("workspace"), "{code}: {err}");
    }
}
#[test]
fn local_stats_help_examples_and_known_names() {
    for name in [
        "ordfilt2",
        "rangefilt",
        "stdfilt",
        "wiener2",
        "imnoise",
        "imsharpen",
    ] {
        assert!(matrust::session::FUNCTIONS.contains(&name));
        for code in matrust::help::page(name)
            .unwrap()
            .lines()
            .filter_map(|l| l.strip_prefix("Example:"))
        {
            run(&mut Engine::default(), code.trim());
        }
    }
}
#[test]
fn local_stats_empty_tiny_radius_and_cancellation() {
    for expr in [
        "ordfilt2(A,1,ones(3))",
        "rangefilt(A)",
        "stdfilt(A)",
        "wiener2(A)",
        "imnoise(A,'gaussian')",
        "imsharpen(A)",
    ] {
        let mut e = Engine::default();
        run(&mut e, &format!("A=zeros(0,3); R={expr};"));
        assert_eq!(mat(&e, "R").dims().as_ref(), [0, 3]);
    }
    let mut e = Engine::default();
    run(
        &mut e,
        "A=[0.2 0.7;0.4 0.5]; R=imsharpen(A,'Radius',1e-200); D=R-A;",
    );
    close(
        mat(&e, "D").data(),
        &[0.; 4],
        1e-15,
        "delta Gaussian at tiny Radius",
    );
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    for code in [
        "R=ordfilt2(A,400,ones(31));",
        "R=rangefilt(A,ones(31));",
        "R=stdfilt(A,ones(31));",
        "R=wiener2(A,[31 31]);",
        "R=imnoise(A,'poisson');",
        "R=imsharpen(A,'Radius',20);",
    ] {
        let mut e = Engine::default();
        // Windows sleeps >= ~15 ms: Poisson sampling and imsharpen need a larger image to still be running
        // (1024^2 keeps imsharpen at Radius 20 under its 256M work limit).
        let setup = if code.contains("poisson") {
            "A=0.5*ones(2048);"
        } else if code.contains("imsharpen") {
            "A=0.5*ones(1024);"
        } else {
            "A=0.5*ones(256);"
        };
        run(&mut e, setup);
        let cancel = e.cancellation();
        let timer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1));
            cancel.store(true, Ordering::Relaxed);
        });
        let result = e.execute(code);
        timer.join().unwrap();
        assert!(result.expect_err(code).contains("cancelled"), "{code}");
    }
}

#[test]
#[ignore = "manual timings with the already-built optimized gate executable"]
fn local_stats_timing_one_and_four_workers() {
    use std::time::Instant;
    for workers in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap();
        pool.install(|| {
            let mut e = Engine::default();
            run(&mut e, "A=0.5+0.1*reshape(sin(1:65536),256,256);");
            for (name, expr) in [
                ("ordfilt2", "ordfilt2(A,5,ones(3))"),
                ("rangefilt", "rangefilt(A)"),
                ("stdfilt", "stdfilt(A)"),
                ("wiener2", "wiener2(A)"),
                ("imnoise", "imnoise(A,'poisson')"),
                ("imsharpen", "imsharpen(A)"),
            ] {
                let mut samples = Vec::new();
                for _ in 0..3 {
                    let start = Instant::now();
                    run(&mut e, &format!("R={expr};"));
                    samples.push(start.elapsed().as_secs_f64() * 1000.);
                }
                samples.sort_by(f64::total_cmp);
                eprintln!(
                    "B06 timing: {workers} workers, {name}, 256x256: {:0.3} ms",
                    samples[1]
                );
            }
        });
    }
}

#[test]
fn local_stats_one_tap_std_nan_range_and_ordfilt_nan_last() {
    let mut e = Engine::default();
    // (a) 1-tap neighbourhood has zero sample variance/std.
    run(&mut e, "S = stdfilt([1 2; 3 4], 1);");
    assert_eq!(mat(&e, "S").dims().as_ref(), &[2, 2]);
    assert_eq!(mat(&e, "S").data(), &[0., 0., 0., 0.]);

    // (b) rangefilt propagates NaN instead of returning -Inf.
    run(&mut e, "R = rangefilt(NaN(3, 3));");
    assert_eq!(mat(&e, "R").dims().as_ref(), &[3, 3]);
    assert!(mat(&e, "R").data().iter().all(|v| v.is_nan()));

    // (c) ordfilt2([0/0 5], 1, [1 1]):
    // Hand derivation from documented window/padding rules:
    // - domain = [1 1] (1x2) has origin at floor((size-1)/2) = (0, 0), so at
    //   column c it samples columns {c, c+1}.
    // - Default padding is 'zeros'.
    // - At (1, 1): window is [NaN, 5]; with NaN ordered last (like medfilt2),
    //   sorted values are [5, NaN], so order 1 gives 5.
    // - At (1, 2): window is [5, 0] (zero-padded); sorted values are [0, 5],
    //   so order 1 gives 0.
    run(&mut e, "O = ordfilt2([0/0 5], 1, [1 1]);");
    assert_eq!(mat(&e, "O").dims().as_ref(), &[1, 2]);
    assert_eq!(mat(&e, "O").data(), &[5., 0.]);
}

#[test]
fn large_rectangular_windows_and_disk_chords_match_scipy() {
    // tool/refs/image/performance_windows.py. The even height shifts the
    // window one row forward. The disk is wider than the image.
    let mut e = Engine::default();
    run(
        &mut e,
        "A=reshape(mod((1:296)*19,251),37,8); U=uint8(A); K=ones(10,9); S=strel('disk',8,0);
        B=stdfilt(A,ones(11,9)); C=double(ordfilt2(U,34,K,'symmetric')); D=double(ordfilt2(U,34,K));
        [W,N]=wiener2(A/256,[10 9]); L=imdilate(A,S); H=imerode(A,S);",
    );
    for (name, expected) in [
        (
            "B",
            [
                75.81655811520463,
                73.0042159274858,
                71.0785768700976,
                74.13890338030458,
                66.55563574137327,
                79.75677440372021,
                72.1694948893149,
                69.16341387617004,
            ],
        ),
        ("C", [89., 97., 82., 85., 101., 89., 97., 95.]),
        ("D", [0., 0., 0., 16., 0., 0., 0., 0.]),
        (
            "W",
            [
                0.16336805555555556,
                0.2662231868439638,
                0.1568142361111111,
                0.3119914467307902,
                0.28415798611111115,
                0.25429593663114924,
                0.2744961473478887,
                0.13437500000000002,
            ],
        ),
        ("L", [246., 249., 250., 249., 250., 247., 248., 245.]),
        ("H", [2., 2., 1., 3., 0., 2., 2., 1.]),
    ] {
        let m = mat(&e, name);
        let actual = [0, 14, 35, 53, 145, 148, 268, 295].map(|i| m.data()[i]);
        close(&actual, &expected, 1e-12, name);
    }
    close(mat(&e, "N").data(), &[0.09994141522351209], 1e-13, "noise");
}

#[test]
fn logical_disk_intervals_match_scipy_across_planes_edges_and_mask_holes() {
    let cases: Json =
        serde_json::from_str(include_str!("fixtures/image/logical_disk.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let mut e = Engine::default();
        let setup = case["setup"].as_str().unwrap();
        run(
            &mut e,
            &format!(
                "{setup}
            D=imdilate(A,S); E=imerode(~A,S); C=imclose(A,S); O=imopen(~A,S);
            Z=imdilate(A & ~A,S);
            assert(islogical(D) && islogical(E) && isequal(size(A),size(D)));
            Y=double([D(:); E(:); C(:); O(:); Z(:)]);"
            ),
        );
        let want: Vec<_> = case["bits"]
            .as_str()
            .unwrap()
            .bytes()
            .map(|b| f64::from(b - b'0'))
            .collect();
        assert_eq!(mat(&e, "Y").data(), want, "{setup}");
    }
}
