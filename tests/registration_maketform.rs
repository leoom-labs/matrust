//! Numerical source: NumPy (tool/refs/image/registration_maketform.py).
//! Struct contracts and validation source: MathWorks public reference text.
use matrust::{Array, Engine, Matrix};
use serde_json::Value;

fn run(e: &mut Engine, code: &str) {
    e.execute(code)
        .unwrap_or_else(|err| panic!("{code}: {err}"));
}
fn matrix(e: &Engine, name: &str) -> Matrix {
    match e.array(name) {
        Some(Array::Numeric(m)) => m,
        other => panic!("missing {name}: {other:?}"),
    }
}
fn fixtures(prefix: &str) {
    let f: Value =
        serde_json::from_str(include_str!("fixtures/image/registration_maketform.json")).unwrap();
    assert!(f["source"].as_str().unwrap().contains("NumPy"));
    let mut count = 0;
    for c in f["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"].as_str().unwrap().starts_with(prefix))
    {
        let name = c["name"].as_str().unwrap();
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "{} actual={};",
                c["setup"].as_str().unwrap(),
                c["expr"].as_str().unwrap()
            ),
        );
        let got = matrix(&e, "actual");
        let dims: Vec<_> = c["dims"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as usize)
            .collect();
        assert_eq!(got.dims().as_ref(), dims, "NumPy {name}");
        let expected = c["data"].as_array().unwrap();
        assert_eq!(got.len(), expected.len());
        for (g, w) in got.data().iter().zip(expected) {
            let w = w.as_f64().unwrap();
            assert!((g - w).abs() <= 1e-10, "NumPy {name}: {g} != {w}");
        }
        count += 1;
    }
    assert!(count > 0);
}
fn error(code: &str, needle: &str) {
    let err = Engine::default().execute(code).expect_err(code).to_string();
    assert!(err.contains(needle), "{code}: {err} (expected {needle})");
}
#[test]
fn affine_numpy_lstsq_and_roundtrip() {
    fixtures("affine");
}
#[test]
fn projective_numpy_homography_and_roundtrip() {
    fixtures("projective");
}
#[test]
fn box_numpy_corners() {
    fixtures("box");
}
#[test]
fn composite_numpy_order_and_roundtrip() {
    fixtures("composite");
}
#[test]
fn custom_numpy_anonymous_handle() {
    fixtures("custom");
}

#[test]
fn coordinates_numpy_column_and_nd_forms() {
    // Reference: same NumPy affine oracle, reshaped in Fortran/column order.
    let mut e = Engine::default();
    run(
        &mut e,
        "T=maketform('affine',[2 0;0 3;4 -1]); U=[1 2;3 4;5 6;7 8]; E=[6 5;10 11;14 17;18 23]; \
        [x,y]=tformfwd(T,U); [u,v]=tforminv(T,x,y); packed=tformfwd(T,U(:,1),U(:,2)); old=tformfwd(U,T); \
        G=reshape(U,2,2,2); H=tformfwd(T,G); [gx,gy]=tformfwd(T,G); back=tforminv(H,T); \
        ok=isequal([x y],E) && isequal([u v],U) && isequal(packed,reshape(E,4,1,2)) && isequal(old,E) && \
        isequal(H,reshape(E,2,2,2)) && isequal(size(gx),[2 2]) && isequal(gx,reshape(E(:,1),2,2)) && \
        isequal(gy,reshape(E(:,2),2,2)) && isequal(back,G); actual=double(ok);",
    );
    assert_eq!(matrix(&e, "actual").data(), &[1.]);
}

#[test]
fn struct_fields_mathworks_contract_and_shared_values() {
    // Reference: public maketform field/interface documentation; NumPy arithmetic.
    let mut e = Engine::default();
    run(
        &mut e,
        "T=maketform('affine',eye(3)); same=T; T.tdata.T(3,1)=5; \
        ok=isstruct(T) && strcmp(class(T),'struct') && isequal(fieldnames(T),{'ndims_in';'ndims_out';'forward_fcn';'inverse_fcn';'tdata'}) && \
        T.ndims_in==2 && T.ndims_out==2 && isa(T.forward_fcn,'function_handle') && isa(T.inverse_fcn,'function_handle'); \
        a=tformfwd(T,[1 2]); b=tformfwd(same,[1 2]); h=T.forward_fcn; direct=feval(h,[1 2],T); \
        actual=double(ok && isequal(a,[6 2]) && isequal(b,[1 2]) && isequal(direct,a));",
    );
    assert_eq!(matrix(&e, "actual").data(), &[1.]);
}

#[test]
fn custom_dimensions_and_composite_missing_functions_mathworks_contract() {
    // Reference: documented callback (U,T), coordinate dimensions and compositions.
    let mut e = Engine::default();
    run(
        &mut e,
        "A=maketform('custom',2,3,@(u,t) [u u(:,1)+u(:,2)],[],struct('label','kept')); \
        B=maketform('custom',3,1,@(u,t) u(:,3),[],[]); C=maketform('composite',B,A); \
        X=tformfwd(C,[1 2;3 4]); A.tdata.label='changed'; actual=double(isequal(X,[3;7]) && C.ndims_in==2 && C.ndims_out==1 && isempty(C.inverse_fcn));",
    );
    assert_eq!(matrix(&e, "actual").data(), &[1.]);
    run(
        &mut e,
        "T=maketform('custom',1,2,@(u,t) [u u.^2],[],[]); X=tformfwd(T,[1;2;3]); R=tformfwd(T,[1 2 3]); \
        actual=double(isequal(X,[1 1;2 4;3 9]) && isequal(size(R),[1 3 2]));",
    );
    assert_eq!(matrix(&e, "actual").data(), &[1.]);
    error(
        "T=maketform('custom',2,2,@(u,t) u,[],[]); tforminv(T,[1 2]);",
        "missing inverse",
    );
    error(
        "T=maketform('custom',2,2,[],@(u,t) u,[]); tformfwd(T,[1 2]);",
        "missing forward",
    );
    error(
        "T=maketform('custom',2,2,@(u,t) u(:,1),[],[]); tformfwd(T,[1 2]);",
        "wrong coordinate shape",
    );
}

#[test]
fn makeresampler_fields_mathworks_contract() {
    // Reference: documented RESAMPLER fields, pad options and kernel specification.
    let mut e = Engine::default();
    for kernel in [
        "'nearest'",
        "'linear'",
        "'cubic'",
        "{2,@(x) max(0,1-x)}",
        "{1,[1 .5 0]}",
    ] {
        for pad in ["bound", "fill", "replicate", "circular", "symmetric"] {
            run(
                &mut e,
                &format!(
                    "spec={kernel}; R=makeresampler(spec,'{pad}'); actual=double(isstruct(R) && strcmp(class(R),'struct') && \
                isequal(fieldnames(R),{{'ndims';'padmethod';'resamp_fcn';'rdata'}}) && isinf(R.ndims) && strcmp(R.padmethod,'{pad}') && \
                isa(R.resamp_fcn,'function_handle') && isequal(R.rdata.interpolant,spec));"
                ),
            );
            assert_eq!(matrix(&e, "actual").data(), &[1.]);
        }
    }
    run(
        &mut e,
        "R=makeresampler({'nearest','cubic'},'fill'); actual=R.ndims;",
    );
    assert_eq!(matrix(&e, "actual").data(), &[2.]);
}

#[test]
fn validation_mathworks_contract() {
    // Reference: documented shapes, nonsingularity, callback and option requirements.
    for (code, needle) in [
        ("maketform('affine',[1 2 0;2 4 0;0 0 1]);", "nonsingular"),
        ("maketform('affine',[1 0 1;0 1 0;0 0 1]);", "last column"),
        ("maketform('affine',ones(2,4));", "matrix must"),
        ("maketform('projective',[1 0 0;0 1 0;0 0 0]);", "nonzero"),
        (
            "maketform('projective',[1 2 0;2 4 0;0 0 1]);",
            "nonsingular",
        ),
        (
            "maketform('affine',[0 0;1 1;2 2],[0 0;1 1;2 2]);",
            "singular",
        ),
        (
            "maketform('projective',[0 0;1 1;2 2;3 3],[0 0;1 1;2 2;3 3]);",
            "singular",
        ),
        (
            "maketform('projective',ones(3,2),ones(3,2));",
            "point pairs",
        ),
        ("maketform('custom',0,2,@sin,[],[]);", "positive integers"),
        ("maketform('custom',33,2,@sin,[],[]);", "at most 32"),
        ("maketform('custom',2,2,[],[],[]);", "at least one"),
        ("maketform('custom',2,2,@sin,5,[]);", "function handle"),
        ("maketform('box',[2 3],[0 0],[1 0]);", "singular"),
        ("maketform('box',[0 3],[0 0],[1 1]);", "positive integers"),
        ("maketform('box',[0 0;0 1],[0 0;1 1]);", "singular"),
        ("maketform('box',ones(3),ones(3));", "2-by-N"),
        (
            "maketform('composite',maketform('affine',eye(3)),maketform('affine',eye(4)));",
            "incompatible",
        ),
        ("maketform('syms',eye(3));", "unsupported"),
        (
            "maketform('affine',[0 0;1 0;0 1],[0 0;1 0;2 0]);",
            "singular",
        ),
        ("maketform('affine',[1 0;NaN 1;0 0]);", "finite"),
        (
            "tformfwd(maketform('affine',eye(3)),[1 2 3]);",
            "final coordinate",
        ),
        (
            "tformfwd(maketform('affine',eye(3)),ones(2),ones(3));",
            "same size",
        ),
        (
            "[a,b,c]=tformfwd(maketform('affine',eye(3)),[1 2]);",
            "output count",
        ),
        ("[a,b]=maketform('affine',eye(3));", "Too many output"),
        ("makeresampler('spline','fill');", "unknown interpolant"),
        ("makeresampler('linear','zero');", "unknown padmethod"),
        ("makeresampler({0,@sin},'fill');", "half width"),
        ("makeresampler({2,5},'fill');", "sample vector"),
    ] {
        error(code, needle);
    }
}

#[test]
fn help_examples_and_known_names() {
    // Reference: public API names; run the examples shipped in the help pages.
    let mut e = Engine::default();
    for name in ["maketform", "tformfwd", "tforminv", "makeresampler"] {
        run(&mut e, &format!("found=exist('{name}');"));
        assert!(matrix(&e, "found").data()[0] > 0.);
        let page = matrust::help::page(name).unwrap();
        for line in page.lines().filter_map(|s| s.strip_prefix("Example: ")) {
            run(&mut e, line.split('%').next().unwrap());
        }
    }
}

#[test]
fn empty_scalar_and_chunked_numpy_arithmetic() {
    // Reference: NumPy arange/reshape with the affine formula 2*u+3.
    let mut e = Engine::default();
    run(
        &mut e,
        "T=maketform('affine',[2;3]); U=reshape(1:8200,100,82); X=tformfwd(T,U); B=tforminv(T,X); \
        E=zeros(0,2); A=maketform('affine',eye(3)); F=tformfwd(A,E); [x,y]=tformfwd(A,E); \
        actual=double(isequal(X,2*U+3) && isequal(B,U) && isequal(size(F),[0 2]) && isequal(size(x),[0 1]) && isequal(size(y),[0 1]));",
    );
    assert_eq!(matrix(&e, "actual").data(), &[1.]);
}

#[test]
fn cancellation_preserves_transform() {
    // Reference: documented value semantics; cancellation must permit retry.
    use std::sync::atomic::Ordering;
    let mut e = Engine::default();
    run(&mut e, "T=maketform('affine',eye(3));");
    let cancel = e.cancellation();
    cancel.store(true, Ordering::Relaxed);
    assert!(e.execute("X=tformfwd(T,[1 2]);").is_err());
    cancel.store(false, Ordering::Relaxed);
    run(&mut e, "X=tformfwd(T,[1 2]);");
    assert_eq!(matrix(&e, "X").data(), &[1., 2.]);
}
