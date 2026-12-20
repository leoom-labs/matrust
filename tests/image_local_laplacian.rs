//! NumPy references: Paris et al. (SIGGRAPH 2011) and Aubry et al. (ACM TOG 2014)
//! via tool/ref-python.sh tool/refs/image/local_laplacian.py -> tests/fixtures/image/local_laplacian.json.
use matrust::{Array, Engine};
use serde_json::Value;

fn fixtures(prefix: &str) {
    let json: Value =
        serde_json::from_str(include_str!("fixtures/image/local_laplacian.json")).unwrap();
    for c in json["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with(prefix))
    {
        let mut e = Engine::default();
        let setup = c["setup"].as_str().unwrap();
        e.execute(setup).unwrap();
        let kind = c["kind"].as_str().unwrap();
        let code = format!(
            "R={}; D=double(R); C=double(strcmp(class(R),'{}'));",
            c["expr"].as_str().unwrap(),
            kind
        );
        e.execute(&code)
            .unwrap_or_else(|err| panic!("{code}: {err}"));
        let m = match e.array("D") {
            Some(Array::Numeric(m)) => m.clone(),
            _ => e.variables.get("D").unwrap().clone(),
        };
        assert_eq!(e.variables["C"].data(), &[1.], "class: {}", c["name"]);
        let dims: Vec<usize> = c["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as usize)
            .collect();
        assert_eq!(m.dims(), dims, "shape: {}", c["name"]);
        let want = c["data"].as_array().unwrap();
        assert_eq!(m.data().len(), want.len());
        let tol = match kind {
            "uint8" | "uint16" | "int16" => 0.0,
            "single" => 1e-6,
            _ => 1e-10,
        };
        for (a, b) in m.data().iter().zip(want) {
            let b = b.as_f64().unwrap();
            assert!(
                (a - b).abs() <= tol,
                "{}: {a} != {b} (tol {tol})",
                c["name"]
            );
        }
    }
}

#[test]
fn locallapfilt_numpy() {
    // Reference: Paris et al. (SIGGRAPH 2011) & Aubry et al. (ACM TOG 2014) via local_laplacian.py
    fixtures("locallapfilt_");
}

#[test]
fn localcontrast_numpy() {
    // Reference: Paris et al. (SIGGRAPH 2011) & Aubry et al. (ACM TOG 2014) via local_laplacian.py
    fixtures("localcontrast_");
}

#[test]
fn locallapfilt_properties() {
    // Reference: Paris et al. (SIGGRAPH 2011) & Aubry et al. (ACM TOG 2014) identity and constant-image properties
    let mut e = Engine::default();
    // Constant image unchanged (grayscale and RGB, double and uint8)
    e.execute("C = ones(8, 10) * 0.42; B = locallapfilt(C, 0.3, 0.4, 0.7); err_const = max(abs(B(:) - C(:)));")
        .unwrap();
    assert!(e.variables["err_const"].data()[0] <= 1e-14);

    e.execute("CU = uint8(ones(6, 6, 3) * 120); BU = locallapfilt(CU, 0.3, 0.5); err_u8 = max(abs(double(BU(:)) - double(CU(:))));")
        .unwrap();
    assert_eq!(e.variables["err_u8"].data()[0], 0.0);

    // alpha = 1, beta = 1 returns input up to round-off
    e.execute("X = reshape(sin(1:64) * 0.4 + 0.5, 8, 8); Y = locallapfilt(X, 0.3, 1, 1); err_id = max(abs(Y(:) - X(:)));")
        .unwrap();
    assert!(e.variables["err_id"].data()[0] <= 1e-12);

    // localcontrast with edgeThreshold=0 or amount=0 returns input unchanged
    e.execute("LC0 = localcontrast(X, 0, 0.8); LC1 = localcontrast(X, 0.4, 0); err_lc = max(max(abs(LC0(:) - X(:))), max(abs(LC1(:) - X(:))));")
        .unwrap();
    assert_eq!(e.variables["err_lc"].data()[0], 0.0);
}

#[test]
fn locallapfilt_and_localcontrast_errors() {
    // Reference: MathWorks locallapfilt / localcontrast validation rules
    for (s, msg) in [
        ("locallapfilt(ones(4))", "not enough input arguments"),
        (
            "locallapfilt(ones(4), 0, 0.5)",
            "sigma and alpha must be positive",
        ),
        (
            "locallapfilt(ones(4), 0.3, -1)",
            "sigma and alpha must be positive",
        ),
        (
            "locallapfilt(ones(4), 0.3, 0.5, -0.1)",
            "beta must be non-negative",
        ),
        (
            "locallapfilt(ones(4), 0.3, 0.5, 'ColorMode', 'bad')",
            "ColorMode",
        ),
        (
            "locallapfilt(ones(4), 0.3, 0.5, 'NumIntensityLevels', 0)",
            "NumIntensityLevels",
        ),
        (
            "locallapfilt(ones(4), 0.3, 0.5, 'NumIntensityLevels', 2.5)",
            "NumIntensityLevels",
        ),
        (
            "locallapfilt(ones(4), 0.3, 0.5, 'UnknownOpt', 1)",
            "unknown option",
        ),
        (
            "locallapfilt(true(4), 0.3, 0.5)",
            "expected double, single, uint8, uint16, or int16",
        ),
        ("locallapfilt(ones(4, 4, 2), 0.3, 0.5)", "grayscale or RGB"),
        ("localcontrast(ones(4), -0.1)", "edgeThreshold"),
        ("localcontrast(ones(4), 1.1)", "edgeThreshold"),
        ("localcontrast(ones(4), 0.4, -1.5)", "amount"),
        ("localcontrast(ones(4), 0.4, 1.5)", "amount"),
        (
            "localcontrast(ones(4), 0.4, 0.5, 1)",
            "too many input arguments",
        ),
    ] {
        let err = Engine::default().execute(s).unwrap_err();
        assert!(err.contains(msg), "{s}: got '{err}', expected '{msg}'");
    }
}
