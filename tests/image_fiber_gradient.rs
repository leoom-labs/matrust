//! References: SciPy ndimage Sobel/Prewitt/uniform_filter, NumPy differences,
//! and NumPy Frangi 1998 Hessian eigenvalue replica (never MATLAB).
//! Generate: tool/ref-python.sh tool/refs/image/fiber_gradient.py.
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
    let json: Json =
        serde_json::from_str(include_str!("fixtures/image/fiber_gradient.json")).unwrap();
    let mut tested = 0;
    for case in json["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if !name.starts_with(prefix) {
            continue;
        }
        let mut e = Engine::default();
        run(&mut e, case["setup"].as_str().unwrap());
        let call = case["call"].as_str().unwrap();
        run(&mut e, call);
        let names: &[&str] = if prefix == "gradientxy_" {
            &["X", "Y"]
        } else if prefix == "gradient_" {
            &["M", "D"]
        } else {
            &["B"]
        };
        for (i, variable) in names.iter().enumerate() {
            let class = case["classes"][i].as_str().unwrap();
            run(
                &mut e,
                &format!("C=double(strcmp(class({variable}),'{class}')); R=double({variable});"),
            );
            assert_eq!(matrix(&e, "C").data(), [1.], "{name}: {variable} class");
            let got = matrix(&e, "R");
            let dims: Vec<usize> = case["dims"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as usize)
                .collect();
            assert_eq!(got.dims().as_ref(), dims.as_slice(), "{name}: size");
            let want: Vec<f64> = case["outputs"][i]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            close(
                got.data(),
                &want,
                case["tol"].as_f64().unwrap(),
                &format!("{name}/{variable}: {}", case["source"]),
            );
        }
        tested += 1;
    }
    assert!(tested > 0, "no cases for {prefix}");
}

#[test]
fn imgradientxy_scipy_all_methods_double_uint8_single() {
    fixtures("gradientxy_");
}
#[test]
fn imgradient_scipy_numpy_all_methods_double_uint8_single() {
    fixtures("gradient_");
}
#[test]
fn imboxfilt_scipy_padding_sizes_normalization_and_rounding() {
    fixtures("box_");
}
#[test]
fn fibermetric_numpy_frangi_lines_polarity_scales_and_classes() {
    fixtures("fiber_");
}

#[test]
fn gradients_numpy_ramp_signs_component_form_defaults_and_degeneracies() {
    let mut e = Engine::default();
    // Hand/NumPy ramp: I(row,col) = col + 2*row, y grows down.
    run(&mut e, "I=repmat(1:7,6,1)+2*repmat((1:6)',1,7);");
    for (method, scale) in [
        ("sobel", 8.),
        ("prewitt", 6.),
        ("central", 1.),
        ("intermediate", 1.),
    ] {
        run(
            &mut e,
            &format!(
                "[X,Y]=imgradientxy(I,'{method}'); [M,D]=imgradient(I,'{method}'); [M2,D2]=imgradient(X,Y); R=[X(3,3) Y(3,3) M(3,3) D(3,3)]; E=[M(:)-M2(:); D(:)-D2(:)];"
            ),
        );
        close(
            matrix(&e, "R").data(),
            &[
                scale,
                2. * scale,
                5_f64.sqrt() * scale,
                -2_f64.atan().to_degrees(),
            ],
            1e-12,
            "NumPy ramp",
        );
        close(matrix(&e, "E").data(), &[0.; 84], 1e-12, "component form");
    }
    run(&mut e, "[M,D]=imgradient(I,'roberts'); R=[M(3,3) D(3,3)];");
    close(
        matrix(&e, "R").data(),
        &[10_f64.sqrt(), -2_f64.atan().to_degrees()],
        1e-12,
        "NumPy Roberts ramp",
    );
    run(
        &mut e,
        "[X,Y]=imgradientxy(I); [X2,Y2]=imgradientxy(I,'sobel'); [M,D]=imgradient(I); [M2,D2]=imgradient(I,'sobel'); R=[X(:)-X2(:);Y(:)-Y2(:);M(:)-M2(:);D(:)-D2(:)];",
    );
    close(matrix(&e, "R").data(), &[0.; 168], 0., "default Sobel");
    run(
        &mut e,
        "[M,D]=imgradient([1 0 -1 0 0],[0 1 0 -1 0]); R=[M;D];",
    );
    close(
        matrix(&e, "R").data(),
        &[1., 0., 1., -90., 1., -180., 1., 90., 0., 0.],
        0.,
        "counterclockwise degrees",
    );
    for method in ["sobel", "prewitt", "central", "intermediate", "roberts"] {
        run(&mut e, &format!("[M,D]=imgradient(7,'{method}'); R=[M D];"));
        close(matrix(&e, "R").data(), &[0., 0.], 0., "replicate singleton");
    }
    run(&mut e, "[X,Y]=imgradientxy(true(2)); R=[X(:);Y(:)];");
    close(matrix(&e, "R").data(), &[0.; 8], 0., "binary constant");
    run(
        &mut e,
        "X=imgradientxy([1 2 3],'intermediate'); M=imgradient([1 2 3],'intermediate'); R=[X;M];",
    );
    close(
        matrix(&e, "R").data(),
        &[1., 1., 1., 1., 0., 0.],
        0.,
        "single-output forms",
    );
    run(
        &mut e,
        "[X,Y]=imgradientxy(zeros(0,3)); R=double(isempty(X)&&isempty(Y));",
    );
    assert_eq!(matrix(&e, "R").data(), [1.]);
}

#[test]
fn imboxfilt_numpy_nd_planes_default_empty_and_singletons() {
    let mut e = Engine::default();
    run(
        &mut e,
        "A=reshape(1:120,[3 5 2 4]); B=imboxfilt(A,[3 5],'Padding',2); R=zeros(3,5,2,4); for k=1:4; for j=1:2; R(:,:,j,k)=imboxfilt(A(:,:,j,k),[3 5],'Padding',2); end; end; E=B(:)-R(:); D=size(B);",
    );
    assert_eq!(matrix(&e, "D").data(), [3., 5., 2., 4.]);
    close(matrix(&e, "E").data(), &[0.; 120], 0., "independent planes");
    run(
        &mut e,
        "A=reshape(1:42,6,7); R=imboxfilt(A)-imboxfilt(A,3); R=R(:); B=imboxfilt(zeros(0,3)); C=double(isempty(B));",
    );
    close(
        matrix(&e, "R").data(),
        &[0.; 42],
        0.,
        "default size/padding",
    );
    assert_eq!(matrix(&e, "C").data(), [1.]);
    for padding in ["'replicate'", "'symmetric'", "'circular'"] {
        run(
            &mut e,
            &format!("R=imboxfilt(2,[3 5],'Padding',{padding});"),
        );
        close(matrix(&e, "R").data(), &[2.], 1e-15, "constant singleton");
    }
    run(&mut e, "R=imboxfilt(2,[3 5],'Padding',1);");
    close(
        matrix(&e, "R").data(),
        &[16. / 15.],
        1e-15,
        "NumPy constant singleton",
    );
}

#[test]
fn fibermetric_numpy_constant_zero_and_scale_maximum() {
    let mut e = Engine::default();
    run(
        &mut e,
        "A=.5*ones(64); A(:,15:18)=1; A(:,47:50)=0; B=fibermetric(A,[2 4 8]); C=max(max(fibermetric(A,2),fibermetric(A,4)),fibermetric(A,8)); R=B(:)-C(:); P=[B(32,16) B(32,48)];",
    );
    close(
        matrix(&e, "R").data(),
        &[0.; 4096],
        0.,
        "maximum over scales",
    );
    let p = matrix(&e, "P");
    assert!(p.data()[0] > 0.8 && p.data()[0] > p.data()[1]);
    run(&mut e, "R=fibermetric(zeros(5)); R=R(:);");
    close(matrix(&e, "R").data(), &[0.; 25], 0., "zero Hessian");
    run(&mut e, "R=fibermetric(ones(5)); R=R(:);");
    close(matrix(&e, "R").data(), &[0.; 25], 1e-20, "zero-DC Hessian");
    run(&mut e, "R=fibermetric(zeros(0,3)); C=double(isempty(R));");
    assert_eq!(matrix(&e, "C").data(), [1.]);
}

#[test]
fn documented_errors_and_workspace_limits() {
    let mut e = Engine::default();
    for (code, text) in [
        ("imgradientxy();", "not enough input"),
        ("imgradientxy(1,'roberts');", "unknown gradient method"),
        ("imgradientxy(1,2);", "method must be text"),
        ("imgradient(ones(2),ones(3));", "same size"),
        ("imgradient(true(2),true(2));", "must be numeric"),
        ("imgradient(ones(2,2,2));", "2-D"),
        ("imgradientxy(1i);", "complex"),
        ("[a,b,c]=imgradient(1);", "at most two"),
        ("[a,b,c]=imgradientxy(1);", "at most two"),
        ("imgradient(1,'sobel',2);", "too many"),
        ("fibermetric();", "not enough input"),
        ("fibermetric(ones(2,2,2));", "3-D volumes are not supported"),
        ("fibermetric(1,[]);", "thickness"),
        ("fibermetric(1,[1 2;3 4]);", "vector"),
        ("fibermetric(1,2.5);", "positive integers"),
        ("fibermetric(1,0);", "positive integers"),
        ("fibermetric(1,513);", "up to 512"),
        (
            "fibermetric(1,'StructureSensitivity',0);",
            "positive finite scalar",
        ),
        (
            "fibermetric(1,'ObjectPolarity','red');",
            "'bright' or 'dark'",
        ),
        ("fibermetric(1,'other',1);", "unknown option"),
        ("fibermetric(1,'ObjectPolarity');", "name-value pairs"),
        ("fibermetric(true(2));", "unsupported image class"),
        ("fibermetric([1 NaN]);", "finite values"),
        ("imboxfilt();", "not enough input"),
        ("imboxfilt(1,2);", "odd positive integers"),
        ("imboxfilt(1,[3 4]);", "odd positive integers"),
        ("imboxfilt(1,4097);", "4095"),
        ("imboxfilt(1,0);", "odd positive integers"),
        ("imboxfilt(1,[1 3 5]);", "scalar or [rows cols]"),
        ("imboxfilt(1,'Padding','zero');", "unknown padding"),
        ("imboxfilt(1,'Padding',[1 2]);", "numeric scalar"),
        (
            "imboxfilt(1,'NormalizationFactor',[1 2]);",
            "numeric scalar",
        ),
        (
            "imboxfilt(1,'NormalizationFactor',Inf);",
            "finite numeric scalar",
        ),
        ("imboxfilt(1,'Padding');", "name-value pairs"),
        ("imboxfilt(1,'other',1);", "unknown option"),
        ("imboxfilt(true(2));", "unsupported image class"),
    ] {
        let err = e.execute(code).unwrap_err();
        assert!(err.contains(text), "{code}: expected {text:?}, got {err}");
    }
    run(&mut e, "A=ones(10);");
    let mut limits = e.limits_active();
    limits.memory_bytes = 4096;
    e.limits_set(limits);
    for code in ["imgradient(A);", "imgradientxy(A);", "fibermetric(A);"] {
        assert!(e.execute(code).unwrap_err().contains("workspace"), "{code}");
    }
    limits.memory_bytes = 2048;
    e.limits_set(limits);
    assert!(
        e.execute("imboxfilt(A);")
            .unwrap_err()
            .contains("workspace")
    );
}

#[test]
fn new_help_examples_and_registered_names() {
    for name in ["fibermetric", "imgradient", "imgradientxy", "imboxfilt"] {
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

#[test]
fn new_filters_are_cancellable() {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    for code in [
        "R=imgradient(A);",
        "[X,Y]=imgradientxy(A);",
        "R=imboxfilt(A,101);",
        "R=fibermetric(F,32);",
    ] {
        let mut e = Engine::default();
        // Each call runs >= ~80 ms uncancelled; the 10 ms timer (~16 ms on Windows) fires well before.
        run(&mut e, "A=ones(2048); F=ones(512);");
        let cancel = e.cancellation();
        let start = Instant::now();
        let timer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            cancel.store(true, Ordering::Relaxed);
        });
        let result = e.execute(code);
        timer.join().unwrap();
        assert!(result.unwrap_err().contains("cancelled"), "{code}");
        assert!(start.elapsed() < Duration::from_secs(10), "{code}");
    }
}

/// Reuse the gate executable; no additional release build. New paths remain
/// serial until measurements justify introducing a parallel threshold.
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
            let mut e = Engine::default();
            run(
                &mut e,
                "A=reshape(sin(1:262144),512,512); F=reshape(sin(1:4096),64,64);",
            );
            for (name, code) in [
                ("imgradientxy 512x512", "[X,Y]=imgradientxy(A);"),
                ("imgradient 512x512", "[M,D]=imgradient(A);"),
                ("imboxfilt 512x512 31x31", "R=imboxfilt(A,31);"),
                ("fibermetric 64x64 default scales", "R=fibermetric(F);"),
            ] {
                let mut samples = Vec::new();
                for _ in 0..3 {
                    let start = Instant::now();
                    run(&mut e, code);
                    samples.push(start.elapsed().as_secs_f64() * 1000.);
                }
                samples.sort_by(f64::total_cmp);
                eprintln!(
                    "B04/B05 timing: {workers} workers, {name}: median {:.3} ms",
                    samples[1]
                );
            }
        });
    }
}
