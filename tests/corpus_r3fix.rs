use matrust::Engine;

fn budget_error(source: &str) {
    let error = Engine::default().execute(source).unwrap_err().to_string();
    assert!(
        error.contains("evaluation") || error.contains("memory limit"),
        "{source}: {error}"
    );
}

#[test]
fn reviewer_large_allocations_are_preflighted() {
    budget_error("accumarray(1,1i,[16777216 1]);");
    budget_error("accumarray([1 1],1,[1 40000000],[],0,true);");
    budget_error("diag(sparse(1),40000000);");
    let mut engine = Engine::default();
    engine.execute("S=speye(6000000);").unwrap();
    let error = engine.execute("B=blkdiag(S,S);").unwrap_err().to_string();
    assert!(
        error.contains("evaluation") || error.contains("memory limit"),
        "{error}"
    );
}

#[test]
fn handle_outputs_are_preflighted() {
    budget_error("accumarray(1,1i,[16777216 1],@(x) sum(x)+1i);");
    budget_error("accumarray([1 1],1,[1 40000000],@(x) sum(x)+1,0,true);");
}

#[test]
fn small_results_remain_correct() {
    // Direct calculations: sums by subscript and diagonal block placement.
    Engine::default()
        .execute(
            "a=accumarray([1;1;2],[1i;2;3]); assert(isequal(a,[2+1i;3]));
        h=accumarray([1;2],[1;2],[],@(x) sum(x)+1i); assert(isequal(h,[1+1i;2+1i]));
        s=accumarray([1 1;1 2],[2;3],[1 2],[],0,true); assert(isequal(full(s),[2 3]));
        t=accumarray([1 1;1 2],[2;3],[1 2],@(x) sum(x)+1,0,true); assert(isequal(full(t),[3 4]));
        assert(isequal(full(diag(sparse([2;3]),1)),[0 2 0;0 0 3;0 0 0]));
        assert(isequal(full(blkdiag(sparse(2),sparse(3))),[2 0;0 3]));",
        )
        .unwrap();
}
