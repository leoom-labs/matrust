//! NumPy references: tool/ref-python.sh tool/refs/image/smooth_filters.py.
use matrust::{Array, Engine};
use serde_json::Value;

fn fixtures(prefix: &str) {
    let json: Value =
        serde_json::from_str(include_str!("fixtures/image/smooth_filters.json")).unwrap();
    for c in json["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with(prefix))
    {
        let mut e = Engine::default();
        let setup = c["setup"].as_str().unwrap();
        e.execute(setup).unwrap();
        let code = format!(
            "R={}; D=double(R); C=double(strcmp(class(R),'{}'));",
            c["expr"].as_str().unwrap(),
            c["kind"].as_str().unwrap()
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
        for (a, b) in m.data().iter().zip(want) {
            let b = b.as_f64().unwrap();
            assert!(
                (a - b).abs() <= if c["kind"] == "uint8" { 0. } else { 1e-10 },
                "{}: {a} != {b}",
                c["name"]
            );
        }
    }
}
#[test]
fn imbilatfilt_numpy() {
    fixtures("imbilatfilt");
}
#[test]
fn imdiffusefilt_numpy() {
    fixtures("imdiffusefilt");
}
#[test]
fn imflatfield_numpy() {
    fixtures("imflatfield");
}
#[test]
fn imdiffuseest_numpy_rule() {
    fixtures("imdiffuseest");
    let mut e = Engine::default();
    e.execute("[T,N]=imdiffuseest([1 1;1 1],'Connectivity','minimal','ConductionMethod','quadratic'); D=double(T);").unwrap();
    assert_eq!(e.variables["N"].data(), &[5.]);
    assert_eq!(e.variables["D"].data(), &[0., 0., 0., 0., 0.]);
    e.execute("[T,N]=imdiffuseest(uint8([1 1;1 1])); D=double(T);")
        .unwrap();
    assert_eq!(e.variables["D"].data(), &[0., 0., 0., 0., 0.]);
}
#[test]
fn smooth_errors() {
    for (s, msg) in [
        (
            "imbilatfilt(ones(2),'NeighborhoodSize',4)",
            "NeighborhoodSize",
        ),
        (
            "imdiffusefilt(ones(2),'Connectivity','bad')",
            "Connectivity",
        ),
        (
            "imdiffuseest(ones(2),'ConductionMethod','bad')",
            "ConductionMethod",
        ),
        ("imflatfield(ones(2),0)", "sigma"),
    ] {
        assert!(
            Engine::default().execute(s).unwrap_err().contains(msg),
            "{s}"
        );
    }
}

#[test]
fn imboxfilt_nonfinite_and_gaussian_tiny_sigma() {
    let mut e = Engine::default();
    e.execute("A = imboxfilt([NaN 1 1 1 1], [1 3]); B = imboxfilt([Inf 0 0 0 0], [1 3]);")
        .unwrap();
    let a = e.variables["A"].data();
    assert!(a[0].is_nan() && a[1].is_nan());
    assert_eq!(&a[2..], &[1., 1., 1.]);
    let b = e.variables["B"].data();
    assert_eq!(b, &[f64::INFINITY, f64::INFINITY, 0., 0., 0.]);

    e.execute(
        "G1 = imgaussfilt([1 2; 3 4], 1e-200); \
         K = fspecial('gaussian', 3, 1e-200); \
         G2 = imbilatfilt([1 2; 3 4], 0.01, 1e-200);",
    )
    .unwrap();
    assert_eq!(e.variables["G1"].data(), &[1., 3., 2., 4.]);
    assert_eq!(
        e.variables["K"].data(),
        &[0., 0., 0., 0., 1., 0., 0., 0., 0.]
    );
    assert_eq!(e.variables["G2"].data(), &[1., 3., 2., 4.]);
}
