use matrust::{Engine, engine::Limits};

// gradbasis3 indexes uint32 face columns while forming node(face(:,2),:).
const REPRO: &str = "node=[1;2]; face=ones(400000,2,'uint32'); y=pick(node,face); assert(all(y==0));\nfunction y=pick(node,face)\ny=node(face(:,2),:)-node(face(:,1),:);\nend";

#[test]
fn corpus_r3o_typed_index_uses_session_evaluation_limit() {
    let mut generous = Engine::with_limits(Limits {
        evaluation_units: Some(4 * 1024 * 1024),
        ..Limits::browser()
    });
    generous.execute_script(REPRO).unwrap();
    let mut small = Engine::with_limits(Limits {
        evaluation_units: Some(1024 * 1024),
        ..Limits::browser()
    });
    let error = small.execute_script(REPRO).unwrap_err().to_string();
    assert!(error.contains("8 MiB evaluation budget"), "{error}");
}

#[test]
fn corpus_r3o_default_typed_index_keeps_browser_limit() {
    let mut engine = Engine::default();
    engine.execute("face=ones(23000000,1,'uint32');").unwrap();
    let error = engine.execute("x=face(:);").unwrap_err().to_string();
    assert!(error.contains("256 MiB evaluation budget"), "{error}");
}

#[test]
fn corpus_r3o_cell_element_transpose_uses_session_evaluation_limit() {
    let setup = "P=cell(1,1); P{1}=repmat(eye(2048),4,1); R=cell(2,1);";
    let mut generous = Engine::with_limits(Limits {
        evaluation_units: Some(64 * 1024 * 1024),
        memory_bytes: 512 * 1024 * 1024,
        ..Limits::browser()
    });
    generous.execute(setup).unwrap();
    generous.execute("R{2}=P{1}';").unwrap();
    generous.execute("R{2}=transpose(P{1});").unwrap();

    let mut default_engine = Engine::default();
    default_engine.execute(setup).unwrap();
    let error = default_engine
        .execute("R{2}=P{1}';")
        .unwrap_err()
        .to_string();
    assert!(error.contains("256 MiB evaluation budget"), "{error}");
}

#[test]
fn corpus_r3o_sort_and_ismember_use_custom_session_limits() {
    let small_limits = Limits {
        evaluation_units: Some(1024 * 1024),
        ..Limits::browser()
    };
    let generous_limits = Limits {
        evaluation_units: Some(4 * 1024 * 1024),
        ..Limits::browser()
    };

    let mut small = Engine::with_limits(small_limits);
    small.execute("x=ones(600000,1);").unwrap();
    let err_sort = small.execute("[y,idx]=sort(x);").unwrap_err().to_string();
    assert!(err_sort.contains("8 MiB evaluation budget"), "{err_sort}");

    let mut generous = Engine::with_limits(generous_limits);
    generous.execute("x=ones(600000,1);").unwrap();
    generous.execute("[y,idx]=sort(x);").unwrap();

    let mut small = Engine::with_limits(small_limits);
    small.execute("a=ones(600000,1); b=[1;2];").unwrap();
    let err_ismember = small
        .execute("[tf,loc]=ismember(a,b);")
        .unwrap_err()
        .to_string();
    assert!(
        err_ismember.contains("8 MiB evaluation budget"),
        "{err_ismember}"
    );

    let mut generous = Engine::with_limits(generous_limits);
    generous.execute("a=ones(600000,1); b=[1;2];").unwrap();
    generous.execute("[tf,loc]=ismember(a,b);").unwrap();
}

#[test]
fn corpus_r3o_sparse_repmat() {
    let mut engine = Engine::default();
    engine.execute("S=speye(3); T=repmat(S,4,1); assert(issparse(T)); assert(isequal(full(T),repmat(full(S),4,1))); A=sparse([1 0 2;0 3 0]); B=repmat(A,[2 3]); assert(issparse(B)); assert(isequal(full(B),repmat(full(A),2,3))); assert(isequal(full(B),[1 0 2 1 0 2 1 0 2;0 3 0 0 3 0 0 3 0;1 0 2 1 0 2 1 0 2;0 3 0 0 3 0 0 3 0])); L=sparse(logical([1 0;0 1])); Q=repmat(L,2,3); assert(issparse(Q)); assert(isequal(full(Q),repmat(full(L),2,3))); E=repmat(A,0,3); assert(issparse(E)); assert(isequal(size(E),[0 9]));").unwrap();
    let error = engine.execute("repmat(S,2,2,2)").unwrap_err().to_string();
    assert!(
        error.contains("Sparse arrays must be two-dimensional"),
        "{error}"
    );
    engine
        .execute("H=repmat(speye(1000000),4,1); assert(issparse(H)); assert(nnz(H)==4000000);")
        .unwrap();
    assert!(engine.execute("full(H)").is_err());
}

#[test]
fn corpus_r3o_sparse_repmat_preflights_storage() {
    let mut engine = Engine::with_limits(Limits {
        evaluation_units: Some(100),
        ..Limits::browser()
    });
    engine.execute("S=speye(10);").unwrap();
    let error = engine.execute("T=repmat(S,10,1);").unwrap_err().to_string();
    assert!(error.contains("evaluation budget"), "{error}");
}
