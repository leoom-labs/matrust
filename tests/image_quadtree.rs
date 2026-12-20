//! qtdecomp, qtgetblk and qtsetblk. References: GNU Octave image package 2.20.1
//! outputs (tool/refs/image/image_quadtree.m -> fixtures/image/image_quadtree_octave.json)
//! and an independent NumPy recursion (tool/refs/image/image_quadtree.py ->
//! fixtures/image/image_quadtree_numpy.json). No MATLAB measurements.
use matrust::{Array, Engine, Matrix};
use serde_json::Value as Json;

const OCTAVE: &str = include_str!("fixtures/image/image_quadtree_octave.json");
const NUMPY: &str = include_str!("fixtures/image/image_quadtree_numpy.json");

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
fn scalar(e: &mut Engine, code: &str) -> f64 {
    run(e, &format!("T__=double({code});"));
    mat(e, "T__").data()[0]
}
fn nums(json: &Json) -> Vec<f64> {
    json.as_array()
        .map(|a| a.iter().map(|v| v.as_f64().unwrap()).collect())
        .unwrap_or_else(|| vec![json.as_f64().unwrap()])
}
fn error_of(code: &str) -> String {
    Engine::default()
        .execute(code)
        .err()
        .unwrap_or_else(|| panic!("{code}: expected an error"))
}

/// Runs every Octave case whose name starts with `prefix`.
fn octave(prefix: &str) {
    let json: Json = serde_json::from_str(OCTAVE).unwrap();
    let mut tested = 0;
    for c in json["cases"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        if !name.starts_with(prefix) {
            continue;
        }
        let outs = c["outputs"].as_array().unwrap();
        let mut e = Engine::default();
        run(&mut e, c["setup"].as_str().unwrap());
        let targets: Vec<String> = (1..=outs.len()).map(|k| format!("R{k}")).collect();
        run(
            &mut e,
            &format!("[{}]={};", targets.join(","), c["expr"].as_str().unwrap()),
        );
        for (k, o) in outs.iter().enumerate() {
            let r = &targets[k];
            let label = format!("{name} output {}: {}", k + 1, c["source"]);
            let want = nums(&o["data"]);
            let mut dims: Vec<usize> = nums(&o["dims"]).iter().map(|&v| v as usize).collect();
            if want.is_empty() {
                assert_eq!(scalar(&mut e, &format!("isempty({r})")), 1., "{label}");
                continue;
            }
            // qtgetblk vals keep the class of I (Octave returns double); all
            // other outputs must match Octave's class exactly.
            let class = if k == 0 && name.starts_with("get") {
                "class(I)".to_owned()
            } else {
                format!("'{}'", o["class"].as_str().unwrap())
            };
            assert_eq!(
                scalar(&mut e, &format!("strcmp(class({r}),{class})")),
                1.,
                "{label}: class"
            );
            assert_eq!(
                scalar(&mut e, &format!("issparse({r})")),
                f64::from(u8::from(o["sparse"].as_bool().unwrap())),
                "{label}: sparse"
            );
            run(
                &mut e,
                &format!("D__=double({r}); if issparse(D__), D__=full(D__); end"),
            );
            let got = mat(&e, "D__");
            if dims.len() == 3 && dims[2] == 1 {
                dims.pop();
            }
            assert_eq!(got.dims().as_ref(), dims.as_slice(), "{label}: dims");
            assert_eq!(got.data(), want.as_slice(), "{label}: values");
        }
        tested += 1;
    }
    assert!(tested > 0, "missing fixture prefix {prefix}");
}

#[test]
fn qtdecomp_octave_uint8_uint16_threshold_scaling_mindim_maxdim() {
    octave("dec_u8_");
    octave("dec_u16_");
}
#[test]
fn qtdecomp_octave_double_single_logical_and_odd_sizes() {
    octave("dec_dbl_");
    octave("dec_q_");
    octave("dec_sgl_");
    octave("dec_log");
    octave("dec_odd_");
}
#[test]
fn qtdecomp_octave_function_handle_forms() {
    octave("dec_fun_");
}
#[test]
fn qtgetblk_octave_vals_rows_cols_and_linear_indices() {
    octave("get_");
    octave("getidx_");
}
#[test]
fn qtsetblk_octave_replaces_blocks_keeping_class() {
    octave("set_");
}

#[test]
fn qtdecomp_numpy_recursion_and_non_square_tiling() {
    let json: Json = serde_json::from_str(NUMPY).unwrap();
    let cases = json["cases"].as_array().unwrap();
    assert!(cases.len() >= 4);
    for c in cases {
        let name = c["name"].as_str().unwrap();
        let mut e = Engine::default();
        run(&mut e, c["setup"].as_str().unwrap());
        run(
            &mut e,
            &format!(
                "S={}; D=full(S); P=double(issparse(S));",
                c["expr"].as_str().unwrap()
            ),
        );
        assert_eq!(mat(&e, "P").data(), [1.], "{name}");
        let got = mat(&e, "D");
        let dims: Vec<usize> = nums(&c["dims"]).iter().map(|&v| v as usize).collect();
        assert_eq!(got.dims().as_ref(), dims.as_slice(), "{name}");
        assert_eq!(
            got.data(),
            nums(&c["data"]).as_slice(),
            "{name}: {}",
            c["source"]
        );
    }
}

#[test]
fn qtgetblk_qtsetblk_empty_and_round_trip() {
    let mut e = Engine::default();
    // No 8x8 blocks: vals is empty in the class of I, r and c empty.
    run(
        &mut e,
        "I=uint8(magic(8)); S=qtdecomp(I); [v,r,c]=qtgetblk(I,S,8); sv=size(v,1)*100+size(v,2)*10+size(v,3); \
         cv=double(strcmp(class(v),'uint8')); nr=numel(r)+numel(c); J=qtsetblk(I,S,8,v); same=double(isequal(J,I));",
    );
    assert_eq!(mat(&e, "sv").data(), [1.]);
    assert_eq!(mat(&e, "cv").data(), [1.]);
    assert_eq!(mat(&e, "nr").data(), [0.]);
    assert_eq!(mat(&e, "same").data(), [1.]);
    // Reading and writing back every block size reproduces I (full S works too).
    run(
        &mut e,
        "I=kron([1 2;3 4],ones(4)); I(1,1)=0; S=qtdecomp(I); J=zeros(8); \
         for d=[1 2 4 8], [v,r,c]=qtgetblk(I,full(S),d); if ~isempty(r), J=qtsetblk(J,S,d,v); end, end; \
         ok=double(isequal(J,I)); [v,idx]=qtgetblk(I,S,4); k=idx';",
    );
    assert_eq!(mat(&e, "ok").data(), [1.]);
    // find(S==4) order: column-major corners (5,1),(1,5),(5,5).
    assert_eq!(mat(&e, "k").data(), [5., 33., 37.]);
    // Empty image gives an empty sparse S of the same size.
    run(&mut e, "S=qtdecomp(zeros(0,0)); z=[issparse(S) numel(S)];");
    assert_eq!(mat(&e, "z").data(), [1., 0.]);
}

#[test]
fn qtdecomp_worst_case_corner_workspace_is_bounded() {
    let mut e = Engine::default();
    run(&mut e, "I=ones(32);");
    let mut limits = e.limits_active();
    limits.memory_bytes = 16 * 1024;
    e.limits_set(limits);
    let err = e.execute("S=qtdecomp(I);").unwrap_err();
    assert!(
        err.contains("qtdecomp: corner workspace") && err.contains("memory limit"),
        "{err}"
    );
}

#[test]
fn qtdecomp_invalid_dimension_pairs_octave_and_documented_rules() {
    // Octave image 2.20.1 rejects the first two: incompatible and unreachable limits.
    for code in [
        "qtdecomp(ones(8),0,[3 3])",
        "qtdecomp(magic(6),0,[1 2])",
        "qtdecomp(ones(12),0,[2 6])",
    ] {
        assert!(error_of(code).contains("mindim"), "{code}");
    }
    let mut e = Engine::default();
    run(&mut e, "S=qtdecomp(ones(8),0,[2 4]);");
}

#[test]
fn qtgetblk_no_match_returns_zero_by_zero_octave() {
    let mut e = Engine::default();
    run(
        &mut e,
        "I=uint8(magic(8)); S=qtdecomp(I); [v,r,c]=qtgetblk(I,S,8); [~,idx]=qtgetblk(I,S,8); d=[size(v) size(r) size(c) size(idx)];",
    );
    assert_eq!(mat(&e, "d").data(), [0.; 8]);
}

#[test]
fn quadtree_errors() {
    for (code, needle) in [
        ("qtdecomp()", "not enough input arguments"),
        ("qtdecomp(ones(4,6))", "cannot be tiled"),
        ("qtdecomp(ones(4,4,2))", "2-D"),
        ("qtdecomp(ones(4),-1)", "threshold"),
        ("qtdecomp(ones(4),0,[4 2])", "mindim"),
        ("qtdecomp(ones(4),0,1.5)", "mindim"),
        ("qtdecomp(ones(4),0,1,2)", "too many input arguments"),
        ("qtdecomp(magic(4),@(b) true)", "one element per block"),
        ("qtdecomp('abcd')", "numeric or logical"),
        ("qtdecomp(ones(4),{1})", "threshold"),
        (
            "qtgetblk(ones(4),qtdecomp(ones(4)))",
            "not enough input arguments",
        ),
        ("qtgetblk(ones(4),sparse(3,3),1)", "S must be"),
        ("qtgetblk(ones(4),qtdecomp(ones(4)),0)", "dim must be"),
        (
            "S=sparse(4,4); S(4,4)=2; qtgetblk(ones(4),S,2)",
            "extends past",
        ),
        (
            "[a,b,c,d]=qtgetblk(ones(4),qtdecomp(ones(4)),4)",
            "too many output arguments",
        ),
        (
            "qtsetblk(ones(4),qtdecomp(ones(4)),4,ones(2))",
            "4-by-4-by-1",
        ),
        (
            "qtsetblk(ones(4),qtdecomp(magic(4)),1,ones(1,1,3))",
            "1-by-1-by-16",
        ),
    ] {
        let err = error_of(code);
        assert!(err.contains(needle), "{code}: {err}");
    }
}
