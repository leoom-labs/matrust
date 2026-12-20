//! Expected values from NumPy: tool/refs/image_clahe_decorr/make_refs.py.
//! CLAHE uses a clean-room Zuiderveld-style replica; decorrelation uses eigh.
use matrust::{Array, Engine, Matrix};
use serde_json::Value;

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
        x => panic!("{name}: {x:?}"),
    }
}
fn literal(v: &Value) -> String {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}
fn compare(e: &mut Engine, expr: &str, expected: &Value, tol: f64) {
    run(e, &format!("z=double({expr}); z=z(:)';"));
    let got = matrix(e, "z");
    let want = expected.as_array().unwrap();
    assert_eq!(got.data().len(), want.len());
    for (i, (a, b)) in got.data().iter().zip(want).enumerate() {
        let b = b.as_f64().unwrap();
        assert!((a - b).abs() <= tol, "{expr} at {i}: {a} != {b}");
    }
}
fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/image_clahe_decorr/refs.json")).unwrap()
}

#[test]
fn adapthisteq_numpy_zuiderveld_fixtures() {
    let f = fixture();
    let mut e = Engine::default();
    run(
        &mut e,
        &format!("a=reshape(uint8([{}]),64,64);", literal(&f["input"])),
    );
    compare(&mut e, "adapthisteq(a)", &f["default"], 0.);
    for d in ["uniform", "rayleigh", "exponential"] {
        compare(
            &mut e,
            &format!("adapthisteq(a,'NumTiles',[4 4],'ClipLimit',0.02,'Distribution','{d}')"),
            &f[d],
            0.,
        );
    }
    compare(
        &mut e,
        "adapthisteq(a,'NumTiles',[4 4],'ClipLimit',0.02,'Range','original')",
        &f["original"],
        0.,
    );
    compare(
        &mut e,
        "adapthisteq(double(a)/255,'NumTiles',[4 4],'ClipLimit',0.02,'Distribution','exponential')",
        &f["double"],
        1e-12,
    );
    for cls in ["uint8", "uint16", "int16", "single", "double"] {
        run(
            &mut e,
            &format!("assert(strcmp(class(adapthisteq({cls}(a))),'{cls}'));"),
        );
    }
}
#[test]
fn decorrstretch_numpy_eigh_fixtures() {
    let f = fixture();
    let mut e = Engine::default();
    run(
        &mut e,
        &format!("a=reshape([{}],2,3,3);", literal(&f["bands"])),
    );
    for mode in ["correlation", "covariance"] {
        compare(
            &mut e,
            &format!("decorrstretch(a,'Mode','{mode}')"),
            &f[mode],
            1e-10,
        );
    }
    compare(
        &mut e,
        "decorrstretch(a,'TargetMean',0.5,'TargetSigma',0.2)",
        &f["target"],
        1e-10,
    );
    run(
        &mut e,
        "b=uint8(255*a); assert(strcmp(class(decorrstretch(b)),'uint8')); s=decorrstretch(a,'SampleSubs',{[1 2 1 2],[1 1 2 3]}); assert(isequal(size(s),size(a)));",
    );
    for mode in ["correlation", "covariance"] {
        compare(
            &mut e,
            &format!("decorrstretch(b,'Mode','{mode}')"),
            &f[format!("uint8_{mode}")],
            0.,
        );
    }
    compare(&mut e, "decorrstretch(a,'Tol',0.01)", &f["tol"], 1e-10);
}
#[test]
fn option_errors() {
    let mut e = Engine::default();
    for (code, msg) in [
        ("adapthisteq(zeros(8,8,3))", "2-D"),
        ("adapthisteq(zeros(16),'ClipLimit',2)", "ClipLimit"),
        ("adapthisteq(zeros(16),'NumTiles',[1 2])", "NumTiles"),
        (
            "adapthisteq(zeros(16),'Distribution','bad')",
            "Distribution",
        ),
        ("decorrstretch(zeros(2,2,3),'Mode','bad')", "Mode"),
        (
            "decorrstretch(zeros(2,2,3),'SampleSubs',{[1],[4]})",
            "SampleSubs",
        ),
    ] {
        let err = e.execute(code).expect_err(code);
        assert!(err.contains(msg), "{err}");
    }
}
