use matrust::Engine;

// Corpus round 3 J: accumarray with complex VAL (ifem equation/Maxwell.m:438
// `bdb = accumarray(idx(:),bt(:),[Ndof 1])`, idx uint32 from elem2dof, bt complex)
// and blkdiag of sparse input (ifem equation/StokesP2P0.m:90).
//
// Expected values are hand computed from MATLAB's documented accumarray behaviour:
// A(i) = fun(VAL(SUBS == i)) with fun = @sum by default, unfilled positions = fillval
// (0 by default), and max/min of complex values ordered by abs, then angle.

fn run(source: &str) {
    let mut e = Engine::default();
    if let Err(err) = e.execute(source) {
        panic!("{source}\n=> {err}");
    }
}

fn error(source: &str) -> String {
    let mut e = Engine::default();
    e.execute(source).unwrap_err().to_string()
}

#[test]
fn accumarray_complex_sums_repeated_subscripts() {
    // subs 1 gets 1+2i and 2i: 1+4i; subs 2 gets 3-1i; subs 3 gets 4.
    run("v=[1+2i;3-1i;2i;4]; s=[1;2;1;3];
         a=accumarray(s,v); assert(isequal(a,[1+4i;3-1i;4]));
         b=accumarray(s,v,[5 1]); assert(isequal(b,[1+4i;3-1i;4;0;0]));
         c=accumarray(uint32(s),v,[4 1]); assert(isequal(c,[1+4i;3-1i;4;0]));
         d=accumarray(s,2i); assert(isequal(d,[4i;2i;2i]));
         e=accumarray([1;1],[1i;-1i]); assert(isequal(e,0));");
}

#[test]
fn accumarray_complex_two_dimensional_subscripts() {
    // (1,1): 1i+3; (2,2): 2; (1,2): 4-1i; (2,1) empty -> 0.
    run("a=accumarray([1 1;2 2;1 1;1 2],[1i;2;3;4-1i]);
         assert(isequal(a,[3+1i 4-1i;0 2]));
         b=accumarray([1 1;2 2],[1i;2],[3 3]);
         assert(isequal(b,[1i 0 0;0 2 0;0 0 0]));");
}

#[test]
fn accumarray_complex_fill_and_functions() {
    run(
        "a=accumarray([1;3],[1i;2i],[4 1],[],-1); assert(isequal(a,[1i;-1;2i;-1]));
         b=accumarray([1;3],[1i;2i],[3 1],@sum,1+1i); assert(isequal(b,[1i;1+1i;2i]));
         % (1+1i)(1-1i) = 2; 2i alone
         c=accumarray([1;1;2],[1+1i;1-1i;2i],[],@prod); assert(isequal(c,[2;2i]));
         d=accumarray([1;1;2],[1+1i;1-1i;2i],[],'prod'); assert(isequal(d,[2;2i]));
         % abs 3, 4, 3: max is -4, min is the first of 3 and 3i by angle (0 < pi/2)
         m=accumarray([1;1;1],[3;-4;3i],[],@max); assert(isequal(m,-4));
         n=accumarray([1;1;1],[3i;-4;3],[],@min); assert(isequal(n,3));
         % equal abs: angle(1i)=pi/2 < angle(-1)=pi
         p=accumarray([1;1],[1i;-1],[],@max); assert(isequal(p,-1));
         q=accumarray([1;1],[1i;-1],[],@min); assert(isequal(q,1i));",
    );
}

#[test]
fn accumarray_function_handles_and_cells() {
    run("c=accumarray([1;2;1],[1i;2;3],[],@(x){x});
         assert(iscell(c) && isequal(size(c),[2 1]));
         assert(isequal(c{1},[1i;3]) && isequal(c{2},2));
         r=accumarray([1;3;1],[10;20;30],[],@(x){x});
         assert(isequal(r{1},[10;30]) && isempty(r{2}) && isequal(r{3},20));
         d=accumarray([1;2;1],[1;2;5],[],@(x) max(x)-min(x)); assert(isequal(d,[4;0]));
         e=accumarray([1;2;1],[1;2;5],[3 1],@(x) numel(x),-1); assert(isequal(e,[2;1;-1]));
         f=accumarray([1;2;1],[1i;2;3],[],@(x) sum(abs(x))); assert(isequal(f,[4;2]));
         g=accumarray([1;3;1],[10;20;30],[],@max); assert(isequal(g,[30;0;20]));");
}

#[test]
fn accumarray_sparse_flag() {
    run("s=accumarray([1;3;1],[1;2;3],[4 1],[],0,true);
         assert(issparse(s) && isequal(full(s),[4;0;2;0]) && nnz(s)==2);
         t=accumarray([1 1;2 3;1 1],[1;2;-1],[2 3],@sum,[],true);
         assert(issparse(t) && nnz(t)==1 && isequal(full(t),[0 0 0;0 0 2]));
         u=accumarray([2;2],[3;4],[3 1],@max,0,true); assert(issparse(u) && isequal(full(u),[0;4;0]));
         w=accumarray([1;2;1],[1;2;5],[],[],[],false); assert(~issparse(w) && isequal(w,[6;2]));");
    assert!(
        error("x=accumarray([1;2],[1i;2],[],[],0,true);").contains("complex sparse"),
        "complex sparse"
    );
    assert!(error("x=accumarray([1;2],[1;2],[],[],7,true);").contains("fill value 0"));
}

#[test]
fn accumarray_real_path_unchanged() {
    run(
        "assert(isequal(accumarray([1;2;4;2;4],101:105),[101;206;0;208]));
         assert(isequal(accumarray([1 1;2 2;1 1],[10;20;30]),[40 0;0 20]));
         assert(isequal(accumarray([1;3;1],[5;6;7],[4 1],'max',-1),[7;-1;6;-1]));
         assert(isequal(accumarray([1;1],[NaN;2],[],'max'),2));
         assert(isequal(accumarray(uint32([1;2;1]),[1;2;3]),[4;2]));
         x=accumarray([1;2;1],[10;20;30],[],@min); assert(isequal(x,[10;20]));",
    );
    assert!(error("x = accumarray([1;2],[1;2],[],'mean');").contains("sum, max, min and prod"));
}

#[test]
fn blkdiag_sparse_small_matches_full() {
    // blkdiag(A,B) = [A 0; 0 B]
    run("A=sparse([1 2;0 3]); B=sparse(4);
         C=blkdiag(A,B); assert(issparse(C));
         assert(isequal(full(C),[1 2 0;0 3 0;0 0 4]));
         assert(isequal(full(C),blkdiag(full(A),full(B))));
         D=blkdiag(A,[5 6]); assert(issparse(D) && isequal(size(D),[3 4]));
         assert(isequal(full(D),blkdiag(full(A),[5 6])));
         E=blkdiag([7;8],A,sparse(zeros(1,0)),true);
         assert(issparse(E) && isequal(full(E),blkdiag([7;8],full(A),zeros(1,0),true)));
         F=blkdiag(A); assert(issparse(F) && isequal(F,A));
         G=blkdiag(sparse(zeros(2,0)),1); assert(isequal(full(G),[0;0;1]));");
    assert!(error("x=blkdiag(sparse(1),1i);").contains("only double and logical"));
}

#[test]
fn blkdiag_large_sparse_stays_sparse() {
    // 30000x30000 tridiagonal: 3*30000-2 = 89998 stored entries per block.
    run("n=30000; i=[1:n, 2:n, 1:n-1]; j=[1:n, 1:n-1, 2:n];
         S=sparse(i,j,[2*ones(1,n), -ones(1,2*n-2)],n,n);
         B=blkdiag(S,S); assert(issparse(B) && isequal(size(B),[2*n 2*n]));
         assert(nnz(B)==2*(3*n-2));
         assert(B(n+1,n+1)==2 && B(n+2,n+1)==-1 && B(n,n+1)==0);
         M=blkdiag(S,ones(2)); assert(issparse(M) && nnz(M)==3*n-2+4 && M(n+2,n+1)==1);");
}

#[test]
fn accumarray_nd_reference_and_errors() {
    // NumPy add.at on shape (2,3,2), flattened in Fortran order.
    run(
        "s=[1 1 2;2 3 1;1 1 2;1 2 1]; v=[2;3;4;5]; a=accumarray(s,v,[2 3 2]); assert(isequal(size(a),[2 3 2])); assert(isequal(a(:)',[0 0 5 0 0 3 6 0 0 0 0 0])); b=accumarray(s,v,[2 3 2],@(x) sum(x)*2,-1); assert(b(1,1,2)==12 && b(2,1,1)==-1); c=accumarray(s,v,[],@max); assert(c(1,1,2)==4);",
    );
    assert!(error("accumarray([1 1 2],1,[2 2 2],[],0,true)").contains("sparse"));
    assert!(!error("accumarray([1 1 3],1,[2 2 2])").is_empty());
}

#[test]
fn accumarray_trailing_singleton_subscripts_stay_two_dimensional() {
    // A third subscript column of all 1s gives a 2 x 2 result (hand), so cell and sparse output work.
    run("s=[1 1 1;2 2 1]; c=accumarray(s,[1;2],[],@(x){x}); assert(iscell(c) && isequal(size(c),[2 2]));
         assert(c{1,1}==1 && c{2,2}==2 && isempty(c{1,2}));
         p=accumarray(s,[1;2],[],[],0,true); assert(issparse(p) && isequal(full(p),[1 0;0 2]));
         q=accumarray(s,[1;2],[2 2 1],[],0,true); assert(issparse(q) && nnz(q)==2);");
}
