//! He, Sun, Tang (2009/2011, 2013) and Dong et al. (2011) NumPy replicas:
//! tool/ref-python.sh tool/refs/image/dehaze.py
use matrust::{Array, Engine};
use serde_json::Value;

fn check_array(
    e: &mut Engine,
    var: &str,
    want_dims: &[usize],
    want_data: &[f64],
    tol: f64,
    ctx: &str,
) {
    let m = match e.array(var) {
        Some(Array::Numeric(m)) => m.clone(),
        _ => e.variables[var].clone(),
    };
    assert_eq!(m.dims(), want_dims, "{ctx} ({var} dims)");
    for (i, (got, &want)) in m.data().iter().zip(want_data).enumerate() {
        assert!(
            (got - want).abs() <= tol,
            "{ctx} ({var}[{i}]): {got} != {want}"
        );
    }
}

fn run_fixtures(prefix: &str) {
    let json: Value = serde_json::from_str(include_str!("fixtures/image/dehaze.json")).unwrap();
    for case in json["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with(prefix))
    {
        let name = case["name"].as_str().unwrap();
        let kind = case["kind"].as_str().unwrap();
        let meta_kind = case["meta_kind"].as_str().unwrap();
        let nargout = case["nargout"].as_u64().unwrap();
        let tol = if kind == "single" { 1e-5 } else { 1e-9 };
        let meta_tol = if meta_kind == "single" { 1e-5 } else { 1e-9 };

        let mut e = Engine::default();
        e.execute(case["setup"].as_str().unwrap()).unwrap();

        let expr = case["expr"].as_str().unwrap();
        let code = if nargout == 3 {
            format!(
                "[R,T,L]={expr}; D=double(R); TD=double(T); LD=double(L); \
                 CR=double(strcmp(class(R),'{kind}')); \
                 CT=double(strcmp(class(T),'{meta_kind}')); \
                 CL=double(strcmp(class(L),'{meta_kind}'));"
            )
        } else if nargout == 2 {
            format!(
                "[R,T]={expr}; D=double(R); TD=double(T); \
                 CR=double(strcmp(class(R),'{kind}')); \
                 CT=double(strcmp(class(T),'{meta_kind}'));"
            )
        } else {
            format!("R={expr}; D=double(R); CR=double(strcmp(class(R),'{kind}'));")
        };
        e.execute(&code)
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(e.variables["CR"].data(), &[1.0], "{name} R class");

        let dims: Vec<usize> = case["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as usize)
            .collect();
        let want_data: Vec<f64> = case["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        check_array(&mut e, "D", &dims, &want_data, tol, name);

        if nargout >= 2 {
            assert_eq!(e.variables["CT"].data(), &[1.0], "{name} T class");
            let t_dims: Vec<usize> = case["t_dims"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as usize)
                .collect();
            let t_data: Vec<f64> = case["t_data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            check_array(&mut e, "TD", &t_dims, &t_data, meta_tol, name);
        }
        if nargout == 3 {
            assert_eq!(e.variables["CL"].data(), &[1.0], "{name} L class");
            let l_dims: Vec<usize> = case["l_dims"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as usize)
                .collect();
            let l_data: Vec<f64> = case["l_data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            check_array(&mut e, "LD", &l_dims, &l_data, meta_tol, name);
        }
    }
}

/// Reference: He, Sun, Tang (2009/2011, 2013) via tool/refs/image/dehaze.py.
#[test]
fn imreducehaze_he_dcp_numpy() {
    run_fixtures("haze_");
}

/// Reference: Dong et al. (2011) via tool/refs/image/dehaze.py.
#[test]
fn imlocalbrighten_dong_numpy() {
    run_fixtures("bright_");
}

/// Reference: MathWorks public doc validation rules for imreducehaze and imlocalbrighten.
#[test]
fn dehaze_and_brighten_validation_errors() {
    for (expr, expected) in [
        ("imreducehaze()", "not enough input arguments"),
        (
            "[a,b,c,d]=imreducehaze(ones(4))",
            "too many output arguments",
        ),
        ("imreducehaze(ones(4,4,2))", "grayscale or RGB"),
        ("imreducehaze(true(4))", "unsupported image class"),
        ("imreducehaze(int16(ones(4)))", "unsupported image class"),
        ("imreducehaze([NaN 0;0 1])", "finite"),
        ("imreducehaze(ones(4), 1.5)", "amount"),
        ("imreducehaze(ones(4), -0.1)", "amount"),
        ("imreducehaze(ones(4), 'Method', 'bad')", "Method"),
        (
            "imreducehaze(ones(4), 'ContrastEnhancement', 'bad')",
            "ContrastEnhancement",
        ),
        ("imreducehaze(ones(4), 'BoostAmount', 2)", "BoostAmount"),
        (
            "imreducehaze(ones(4,4,3), 'AtmosphericLight', 0.5)",
            "AtmosphericLight",
        ),
        (
            "imreducehaze(ones(4), 'AtmosphericLight', [0.5 0.5 0.5])",
            "AtmosphericLight",
        ),
        (
            "imreducehaze(ones(4), 'AtmosphericLight', 1.2)",
            "AtmosphericLight",
        ),
        ("imreducehaze(ones(4), 'UnknownOpt', 1)", "unknown option"),
        ("imlocalbrighten()", "not enough input arguments"),
        (
            "[a,b,c]=imlocalbrighten(ones(4))",
            "too many output arguments",
        ),
        ("imlocalbrighten(ones(4,4,4))", "grayscale or RGB"),
        ("imlocalbrighten(true(4))", "unsupported image class"),
        ("imlocalbrighten(ones(4), 2)", "amount"),
        ("imlocalbrighten(ones(4), 'AlphaBlend', 2)", "AlphaBlend"),
        ("imlocalbrighten(ones(4), 'Bogus', 1)", "unknown option"),
    ] {
        let err = Engine::default().execute(expr).unwrap_err();
        assert!(
            err.contains(expected),
            "{expr} -> {err} (expected {expected})"
        );
    }
}
