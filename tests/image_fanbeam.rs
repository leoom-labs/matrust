//! References: Kak & Slaney (1988), ch. 3; analytic disk/ellipse chord lengths;
//! NumPy projection/rebin replica and independent SciPy CubicSpline/PCHIP.
//! Recreate fixtures: tool/ref-python.sh tool/refs/image/fanbeam.py. Never MATLAB.
use matrust::{Engine, Matrix, engine::Limits};
use serde_json::Value as Json;
use std::sync::atomic::Ordering;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}
fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/fanbeam.json")).unwrap()
}
fn values(v: &Json) -> Vec<f64> {
    v["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}
fn close(got: &[f64], want: &[f64], tol: f64, source: &str) {
    assert_eq!(got.len(), want.len(), "{source}");
    for (i, (&a, &b)) in got.iter().zip(want).enumerate() {
        assert!(
            (a - b).abs() <= tol,
            "{source}[{i}]: {a} != {b}, tolerance {tol}"
        );
    }
}
fn replicas(prefix: &str) {
    let f = fixture();
    let mut count = 0;
    for case in f["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if !name.starts_with(prefix) {
            continue;
        }
        let mut e = Engine::default();
        run(&mut e, case["setup"].as_str().unwrap());
        let expr = case["expr"].as_str().unwrap();
        run(&mut e, &format!("[P,x,a]={expr};"));
        for (key, expected) in ["P", "x", "a"]
            .iter()
            .zip(case["outputs"].as_array().unwrap())
        {
            let m = &e.variables[*key];
            let dims: Vec<usize> = expected["dims"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_u64().unwrap() as usize)
                .collect();
            assert_eq!(m.dims().as_ref(), dims, "{name}: {key}");
            close(
                m.data(),
                &values(expected),
                1e-10,
                &format!("{name}: {key}: {}", case["source"]),
            );
        }
        // Exercise single/two-output dispatch and verify assignments share storage.
        run(&mut e, &format!("Q={expr};[R,y]={expr};S=P;"));
        close(e.variables["Q"].data(), e.variables["P"].data(), 0., name);
        close(e.variables["R"].data(), e.variables["P"].data(), 0., name);
        close(e.variables["y"].data(), e.variables["x"].data(), 0., name);
        assert_eq!(
            e.variables["S"].data().as_ptr(),
            e.variables["P"].data().as_ptr()
        );
        count += 1;
    }
    assert!(count > 0);
}
#[test]
fn fanbeam_asymmetric_numpy_kak_slaney_arc_line() {
    replicas("fanbeam_");
}
#[test]
fn fan2para_all_interpolations_scipy_numpy_arc_line_even_sensors() {
    replicas("fan2para_arc_");
    replicas("fan2para_line_");
}
#[test]
fn fan2para_minimal_shifted_ellipse_scipy_kak_slaney() {
    replicas("fan2para_minimal_");
    let f = fixture();
    let case = f["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "fan2para_minimal_ellipse")
        .unwrap();
    let mut e = Engine::default();
    run(&mut e, case["setup"].as_str().unwrap());
    run(
        &mut e,
        &format!("[P,x,a]={};", case["expr"].as_str().unwrap()),
    );
    let (p, x, a) = (&e.variables["P"], &e.variables["x"], &e.variables["a"]);
    for (j, &angle) in a.data().iter().enumerate() {
        let (s, c) = angle.to_radians().sin_cos();
        let width = (14. * c).hypot(10. * s);
        for (i, &t) in x.data().iter().enumerate() {
            if t.abs() > 5. {
                continue;
            }
            let expected = 280. / width * (1. - ((t - (2. * c - 1.5 * s)) / width).powi(2)).sqrt();
            assert!(
                (p.data()[j * x.len() + i] / expected - 1.).abs() < 0.03,
                "Kak-Slaney analytic shifted ellipse: {angle} degrees, t={t}"
            );
        }
    }
}
fn disk() -> Engine {
    let mut e = Engine::default();
    let f = fixture();
    e.variables.insert(
        "I".into(),
        Matrix::from_column_vec(65, 65, values(&f["disk"])).unwrap(),
    );
    e
}
#[test]
fn fanbeam_uniform_disk_analytic_chords_two_percent_all_views() {
    // The uniform disk is integrated over pixels with independent SciPy quad,
    // radius 20, centre (33,33). Binary rasterisation alone can exceed 2%.
    for (geom, ds) in [("arc", 0.5), ("line", 1.)] {
        let mut e = disk();
        run(
            &mut e,
            &format!("[F,x,a]=fanbeam(I,80,'FanSensorGeometry','{geom}','FanSensorSpacing',{ds});"),
        );
        let (f, x, a) = (&e.variables["F"], &e.variables["x"], &e.variables["a"]);
        assert_eq!(a.dims().as_ref(), [1, 360]);
        assert_eq!(x.dims().as_ref(), [x.len(), 1]);
        assert_eq!(f.dims().as_ref(), [x.len(), 360]);
        close(
            a.data(),
            &(0..360).map(f64::from).collect::<Vec<_>>(),
            0.,
            "MathWorks rotation defaults",
        );
        let radius = 32.5_f64.hypot(32.5);
        let extent = if geom == "arc" {
            (radius / 80.).asin().to_degrees()
        } else {
            80. * (radius / 80.).asin().tan()
        };
        let half = (extent / ds).ceil() as usize;
        assert_eq!(x.len(), 2 * half + 1);
        close(
            x.data(),
            &(0..x.len())
                .map(|i| (i as f64 - half as f64) * ds)
                .collect::<Vec<_>>(),
            0.,
            "documented ascending sensor spacing, symmetric support rounding",
        );
        for (i, &pos) in x.data().iter().enumerate() {
            let gamma = if geom == "arc" {
                pos.to_radians()
            } else {
                (pos / 80.).atan()
            };
            let t = 80. * gamma.sin();
            if t.abs() > 15. {
                continue;
            }
            let expected = 2. * (400. - t * t).sqrt();
            for j in 0..360 {
                assert!(
                    (f.data()[j * x.len() + i] / expected - 1.).abs() <= 0.02,
                    "analytic disk chord: {geom}, t={t}, view={j}, got={}, want={expected}",
                    f.data()[j * x.len() + i]
                );
            }
        }
    }
}
#[test]
fn fan2para_uniform_disk_analytic_three_percent_cycle_minimal_all_methods() {
    for geom in ["arc", "line"] {
        let mut e = disk();
        let ds = 0.5;
        run(
            &mut e,
            &format!(
                "[F,s,a]=fanbeam(I,80,'FanSensorGeometry','{geom}','FanSensorSpacing',{ds},'FanRotationIncrement',5);"
            ),
        );
        for method in ["nearest", "linear", "spline", "pchip", "v5cubic"] {
            for minimal in [false, true] {
                let coverage = if minimal { "minimal" } else { "cycle" };
                let source = if minimal {
                    let pos = e.variables["s"].data();
                    let g = if geom == "arc" {
                        pos[pos.len() - 1]
                    } else {
                        (pos[pos.len() - 1] / 80.).atan().to_degrees()
                    };
                    format!("F(:,1:{})", ((180. + 2. * g) / 5.).ceil() as usize + 1)
                } else {
                    "F".to_owned()
                };
                run(
                    &mut e,
                    &format!(
                        "[P,x,a]=fan2para({source},80,'FanCoverage','{coverage}','FanSensorGeometry','{geom}','FanSensorSpacing',{ds},'FanRotationIncrement',5,'ParallelSensorSpacing',1,'ParallelCoverage','cycle','Interpolation','{method}');"
                    ),
                );
                let (p, x, a) = (&e.variables["P"], &e.variables["x"], &e.variables["a"]);
                assert_eq!(a.len(), 72);
                for (i, &t) in x.data().iter().enumerate() {
                    if t.abs() > 15. {
                        continue;
                    }
                    let expected = 2. * (400. - t * t).sqrt();
                    for j in 0..a.len() {
                        assert!(
                            (p.data()[j * x.len() + i] / expected - 1.).abs() <= 0.03,
                            "analytic disk: {geom}, {method}, {coverage}, t={t}, view={j}"
                        );
                    }
                }
            }
        }
    }
}
#[test]
fn fanbeam_fan2para_documented_defaults_types_and_angles() {
    let mut e = Engine::default();
    run(
        &mut e,
        "[F,x,a]=fanbeam(ones(3),10);[P,t,b]=fan2para(F,10);",
    );
    assert_eq!(e.variables["F"].dims().as_ref(), [27, 360]);
    assert_eq!(e.variables["x"].data()[0], -13.);
    assert_eq!(e.variables["x"].data()[26], 13.);
    assert_eq!(e.variables["b"].dims().as_ref(), [1, 180]);
    assert_eq!(e.variables["b"].data()[179], 179.);
    let t = e.variables["t"].data();
    let expected_spacing = 10. * ((-12_f64).to_radians().sin() - (-13_f64).to_radians().sin());
    assert!((t[1] - t[0] - expected_spacing).abs() < 1e-13);
    for class in ["logical", "single", "uint8", "int16", "double"] {
        run(&mut e, &format!("G=fanbeam({class}(ones(3)),10);R=G-F;"));
        close(
            e.variables["R"].data(),
            &vec![0.; e.variables["R"].len()],
            0.,
            "documented numeric/logical image classes",
        );
    }
    run(
        &mut e,
        "[G,z,c]=fanbeam(ones(3),10,'FanRotationIncrement',45);[Q,t,b]=fan2para(single(G),10,'FanRotationIncrement',45);",
    );
    assert_eq!(
        e.variables["c"].data(),
        [0., 45., 90., 135., 180., 225., 270., 315.]
    );
    assert_eq!(e.variables["b"].data(), [0., 45., 90., 135.]);
    run(
        &mut e,
        "[H,z,c]=fanbeam(ones(3),10,'FanRotationIncrement',7);",
    );
    assert_eq!(e.variables["c"].data().last(), Some(&350.));
    // Explicitly check no interpolation/double projection scales intensities.
    run(&mut e, "Q=fanbeam(uint8(2*ones(3)),10);R=Q-2*F;");
    close(
        e.variables["R"].data(),
        &vec![0.; e.variables["R"].len()],
        1e-13,
        "unscaled integer intensity",
    );
}
#[test]
fn fanbeam_fan2para_errors_and_bounded_workspace() {
    for (code, expected) in [
        ("fanbeam(1)", "not enough input"),
        ("fanbeam(ones(5),1)", "D is too small"),
        ("fanbeam(1,0)", "D must be a positive finite scalar"),
        ("fanbeam(1,[1 2])", "D must be a positive finite scalar"),
        ("fanbeam(ones(2,2,2),10)", "nonempty 2-D"),
        ("fanbeam([],10)", "nonempty 2-D"),
        ("fanbeam(1+i,10)", "complex images"),
        ("fanbeam(NaN,10)", "samples must be finite"),
        ("fanbeam(1,10,'bad',1)", "unknown option"),
        ("fanbeam(1,10,'FanSensorSpacing')", "name-value pairs"),
        (
            "fanbeam(1,10,'FanSensorSpacing',0)",
            "positive finite scalar",
        ),
        ("fanbeam(1,10,'FanSensorGeometry','flat')", "arc or line"),
        ("fanbeam(1,10,'FanRotationIncrement',361)", "at most 360"),
        ("fanbeam(1,10,'FanRotationIncrement',1e-12)", "axis limit"),
        ("fanbeam(1,10,'FanSensorSpacing',90)", "at or beyond 90"),
        ("[a,b,c,d]=fanbeam(1,10)", "at most three"),
        ("fan2para(ones(3,4),10)", "cycle coverage columns"),
        (
            "fan2para(ones(3,360),10,'ParallelRotationIncrement',7)",
            "divide 180",
        ),
        (
            "fan2para(ones(3,360),10,'FanCoverage','short')",
            "cycle or minimal",
        ),
        (
            "fan2para(ones(3,360),10,'Interpolation','cubic')",
            "nearest or linear or spline or pchip or v5cubic",
        ),
        (
            "fan2para(ones(3,20),10,'FanCoverage','minimal')",
            "minimal coverage must span",
        ),
        (
            "fan2para(ones(3,360),10,'FanSensorSpacing',90)",
            "strictly between -90 and 90",
        ),
        (
            "fan2para(ones(3,360),10,'ParallelSensorSpacing',1e-12)",
            "axis limit",
        ),
        ("fan2para(uint8(ones(3,360)),10)", "double or single"),
        (
            "fan2para(NaN(3,360),10)",
            "projection samples must be finite",
        ),
        ("fan2para(ones(1,360),10)", "at least two sensors"),
        ("fanbeam(ones(600),500)", "work limit"),
    ] {
        let error = Engine::default().execute(code).unwrap_err();
        assert!(error.contains(expected), "{code}: {error}; want {expected}");
    }
    let mut e = disk();
    let limits = Limits {
        memory_bytes: 64 * 1024,
        ..Default::default()
    };
    e.limits_set(limits);
    let err = e.execute("F=fanbeam(I,80);").unwrap_err();
    assert!(err.contains("memory"), "{err}");
}
#[test]
fn fanbeam_cancellable_kak_slaney_projector() {
    let mut e = Engine::default();
    e.variables.insert(
        "I".into(),
        Matrix::from_column_vec(500, 500, vec![1.; 250000]).unwrap(),
    );
    let flag = e.cancellation();
    let worker = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(2));
        flag.store(true, Ordering::Relaxed);
    });
    let result = e.execute("F=fanbeam(I,500);");
    worker.join().unwrap();
    assert!(result.unwrap_err().to_ascii_lowercase().contains("cancel"));
    assert!(!e.variables.contains_key("F"));
}
#[test]
fn fanbeam_fan2para_help_examples_run() {
    let help = include_str!("../assets/help/functions.md");
    for name in ["fanbeam", "fan2para"] {
        let body = help
            .split(&format!("## {name}\n"))
            .nth(1)
            .unwrap()
            .split("\n## ")
            .next()
            .unwrap();
        let examples: Vec<&str> = body
            .lines()
            .filter_map(|line| line.strip_prefix("Example: "))
            .collect();
        assert!(!examples.is_empty());
        for example in examples {
            run(
                &mut Engine::default(),
                example.split("   %").next().unwrap(),
            );
        }
    }
}
