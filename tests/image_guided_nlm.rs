//! He et al. 2013 and Buades et al. 2005 NumPy replicas:
//! tool/ref-python.sh tool/refs/image/guided_nlm.py
use matrust::{Array, Engine};
use serde_json::Value;

fn fixtures(prefix: &str) {
    let json: Value = serde_json::from_str(include_str!("fixtures/image/guided_nlm.json")).unwrap();
    for case in json["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with(prefix))
    {
        let mut e = Engine::default();
        e.execute(case["setup"].as_str().unwrap()).unwrap();
        let code = format!(
            "R={}; D=double(R); C=double(strcmp(class(R),'{}'));",
            case["expr"].as_str().unwrap(),
            case["kind"].as_str().unwrap()
        );
        e.execute(&code)
            .unwrap_or_else(|err| panic!("{}: {err}", case["name"]));
        let m = match e.array("D") {
            Some(Array::Numeric(m)) => m.clone(),
            _ => e.variables["D"].clone(),
        };
        assert_eq!(e.variables["C"].data(), &[1.]);
        let dims: Vec<usize> = case["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as usize)
            .collect();
        assert_eq!(m.dims(), dims);
        for (got, want) in m.data().iter().zip(case["data"].as_array().unwrap()) {
            let want = want.as_f64().unwrap();
            assert!(
                (got - want).abs() < 1e-9,
                "{}: {got} != {want}",
                case["name"]
            );
        }
    }
}
#[test]
fn imguidedfilter_he_numpy() {
    fixtures("guided_");
}
#[test]
fn imnlmfilt_buades_numpy() {
    fixtures("nlm_");
}
#[test]
fn guided_he_constant_and_step() {
    let mut e = Engine::default();
    e.execute("A=ones(7); B=imguidedfilter(A); S=[zeros(7,3) ones(7,4)]; T=imguidedfilter(S,'DegreeOfSmoothing',0.0001);").unwrap();
    assert!(
        e.variables["B"]
            .data()
            .iter()
            .all(|x| (x - 1.).abs() < 1e-10)
    );
    let t = e.variables["T"].data();
    assert!(t[2 * 7 + 3] < 0.01 && t[3 * 7 + 3] > 0.99);
}
#[test]
fn nlm_immerkaer_estimate_and_errors() {
    let mut e = Engine::default();
    e.execute("A=[0 1 0 1 0;1 0 1 0 1;0 1 0 1 0;1 0 1 0 1;0 1 0 1 0]; [J,D]=imnlmfilt(A,'SearchWindowSize',3,'ComparisonWindowSize',1); [K,Q]=imnlmfilt(A,'SearchWindowSize',3,'ComparisonWindowSize',1,'DegreeOfSmoothing',0.25);").unwrap();
    assert!(
        (e.variables["D"].data()[0] - (std::f64::consts::PI / 2.).sqrt() * 4. / 3.).abs() < 1e-10
    );
    assert_eq!(e.variables["Q"].data(), &[0.25]);
    for (s, msg) in [
        (
            "imnlmfilt(ones(5),'SearchWindowSize',4)",
            "SearchWindowSize",
        ),
        (
            "imnlmfilt(ones(5),'SearchWindowSize',3,'ComparisonWindowSize',5)",
            "ComparisonWindowSize",
        ),
        (
            "imnlmfilt(ones(5),'SearchWindowSize',3,'ComparisonWindowSize',2)",
            "ComparisonWindowSize",
        ),
        (
            "imguidedfilter(ones(5),'NeighborhoodSize',[6 3])",
            "NeighborhoodSize",
        ),
        (
            "imguidedfilter(ones(5),'DegreeOfSmoothing',0)",
            "DegreeOfSmoothing",
        ),
    ] {
        assert!(
            Engine::default().execute(s).unwrap_err().contains(msg),
            "{s}"
        );
    }
}

#[test]
fn integer_patch_sums_match_direct_differences() {
    let mut e = Engine::default();
    for channels in [1, 3] {
        e.execute(&format!("A=reshape(mod((1:{})*13,251),11,13,{channels}); B=imnlmfilt(uint8(A),'SearchWindowSize',7,'ComparisonWindowSize',5,'DegreeOfSmoothing',37); C=imnlmfilt(A,'SearchWindowSize',7,'ComparisonWindowSize',5,'DegreeOfSmoothing',37); ok=double(isequal(B,uint8(C)));",143*channels)).unwrap();
        assert_eq!(e.variables["ok"].data(), &[1.]);
    }
}
