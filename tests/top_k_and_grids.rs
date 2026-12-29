//! maxk and mink; numgrid and delsq.
//! Expected values: the worked examples of the published descriptions, and
//! NumPy/SciPy for the counts (Kronecker sum of two second differences, cut
//! down to the points of the region).
use matrust::{Array, Engine};

fn run(code: &str) -> Engine {
    let mut engine = Engine::default();
    engine
        .execute(code)
        .unwrap_or_else(|error| panic!("{code}: {error}"));
    engine
}

fn error(code: &str) -> String {
    match Engine::default().execute(code) {
        Ok(_) => panic!("{code}: expected an error"),
        Err(error) => error,
    }
}

/// Every statement is a comparison that has to hold.
fn all_true(setup: &str, checks: &[&str]) {
    let mut engine = run(setup);
    for check in checks {
        engine
            .execute(&format!("ok = double({check});"))
            .unwrap_or_else(|error| panic!("{check}: {error}"));
        assert_eq!(engine.variables["ok"].data(), &[1.], "{check}");
    }
}

#[test]
fn largest_and_smallest_elements_of_numbers() {
    all_true(
        "A = [2 8 4;7 3 9]; m = magic(5); [b,i] = maxk([3 9 1 9 5],3); [s,j] = mink([3 9 1 9 5],2);\
         [c,k] = maxk(A,2,2);",
        &[
            "isequal(maxk(1:10,3),[10 9 8])",
            "isequal(mink(1:10,3),[1 2 3])",
            "isequal(maxk(m,3,2),[24 17 15;23 16 14;22 20 13;21 19 12;25 18 11])",
            // Equal elements keep their order.
            "isequal(b,[9 9 5]) && isequal(i,[2 4 5])",
            "isequal(s,[1 3]) && isequal(j,[3 1])",
            "isequal(c,[8 4;9 7]) && isequal(k,[2 3;3 1])",
            // Down the columns unless a dimension is given; k may be too large.
            "isequal(maxk(A,1),[7 8 9])",
            "isequal(mink(A,5),[2 3 4;7 8 9])",
            "isequal(size(maxk(A,0)),[0 3])",
            "isequal(maxk(A,2,3),A)",
            "isequal(maxk(reshape(1:8,2,2,2),1,3),[5 7;6 8])",
            "isequaln(maxk(cat(3,[1 NaN],[NaN 4]),1,3),[1 4])",
            "isempty(maxk([],2))",
            // Numbers are taken before missing values.
            "isequaln(maxk([NaN 1 3],2),[3 1]) && isequaln(maxk([NaN 1 3],3),[3 1 NaN])",
            "isequaln(mink([NaN 1 3],3),[1 3 NaN])",
        ],
    );
}

#[test]
fn largest_elements_of_other_classes() {
    all_true(
        "z = [2-2i 5+1i -7-3i -1+1i]; [y,p] = maxk(z,2,'ComparisonMethod','abs');\
         d = datetime(2026,1,[5 9 2]); [t,j] = maxk(d,2); n = [d NaT];\
         c = categorical([1 3 2],1:3,{'low','mid','high'},'Ordinal',true);",
        &[
            "isequal(y,[-7-3i 5+1i]) && isequal(p,[3 2])",
            "isequal(maxk(z,2),[-7-3i 5+1i])",
            "isequal(maxk(z,2,'ComparisonMethod','real'),[5+1i 2-2i])",
            "isequal(mink([1+2i 1-1i 0],3,'ComparisonMethod','real'),[0 1-1i 1+2i])",
            "isequal(maxk([-4 3 1],2,'ComparisonMethod','abs'),[-4 3])",
            "isequal(mink(int8([-4 3 1]),2,'ComparisonMethod',\"abs\"),int8([1 3]))",
            "isequal(maxk(uint8([7 200 9]),2),uint8([200 9]))",
            "isequal(class(maxk(single([1 2]),1)),'single')",
            "isequal(maxk(single(reshape([-4:-1 0 1 5 3],2,2,2)),1,3,'ComparisonMethod','abs'),single([-4 5;-3 3]))",
            "isequal(maxk([true false true],2),[true true])",
            "isequal(maxk('bad',2),'db')",
            "isequal(t,d([2 1])) && isequal(j,[2 1])",
            "isequal(maxk(n,1),d(2))",
            "isequal(mink(seconds([5 2 9]),2),seconds([2 5]))",
            "isequal(cellstr(maxk(c,2)),{'high','mid'})",
        ],
    );
}

#[test]
fn maxk_refuses_what_has_no_order() {
    for (code, needle) in [
        ("maxk([1 2])", "Not enough input arguments"),
        ("maxk([1 2],-1)", "zero or more"),
        ("maxk([1 2],1.5)", "zero or more"),
        ("mink([1 2],1,0)", "positive whole number"),
        ("maxk([1 2],1,1,1)", "Too many input arguments"),
        ("maxk({1,2},1)", "first input must be"),
        ("maxk([\"a\" \"b\"],1)", "maxk"),
        ("maxk(categorical({'a','b'}),1)", "no order"),
        ("maxk([1 2],1,'ComparisonMethod','odd')", "'odd'"),
        ("maxk([1 2],1,'Other','abs')", "'Other'"),
        ("[a,b,c] = maxk([1 2],1);", "output"),
    ] {
        let message = error(code);
        assert!(message.contains(needle), "{code}: {message}");
    }
}

#[test]
fn grids_are_numbered_down_the_columns() {
    all_true(
        "S = numgrid('S',5); L = numgrid('L',10); k = numgrid(\"L\",11); D = numgrid('D',7);",
        &[
            "isequal(S,[0 0 0 0 0;0 1 4 7 0;0 2 5 8 0;0 3 6 9 0;0 0 0 0 0])",
            "isequal(L(2:5,2:5),reshape(1:16,4,4)) && nnz(L(6:9,2:5)) == 0",
            "isequal(L(2:9,6:9),reshape(17:48,8,4)) && nnz(L) == 48",
            // The published 11-by-11 example has 56 points.
            "max(k(:)) == 56 && nnz(k) == 56",
            "nnz(D) == 25 && nnz(numgrid('D',10)) == 60 && nnz(numgrid('D',11)) == 69",
            "isequal(numgrid('S',1),0) && isequal(numgrid('S',2),zeros(2))",
        ],
    );
}

#[test]
fn laplacian_of_a_grid() {
    let engine = run("A = delsq(numgrid('S',4)); B = delsq(numgrid('L',32));");
    assert!(matches!(engine.array("A"), Some(Array::Sparse(_))));
    all_true(
        "A = delsq(numgrid('S',4)); B = delsq(numgrid('L',32)); G = numgrid('S',6); C = delsq(G);\
         T = 2*eye(4) - diag(ones(3,1),1) - diag(ones(3,1),-1);",
        &[
            "isequal(full(A),[4 -1 -1 0;-1 4 0 -1;-1 0 4 -1;0 -1 -1 4])",
            "isequal(size(B),[675 675]) && nnz(B) == 3255 && isequal(B,B')",
            "isequal(full(C),kron(eye(4),T) + kron(T,eye(4)))",
            // Points on the edge of the array have no neighbour outside it.
            "isequal(full(delsq([1 3;2 4])),full(A))",
            "isequal(size(delsq(zeros(3))),[0 0])",
        ],
    );
}

#[test]
fn grids_refuse_unknown_regions_and_numbers() {
    for (code, needle) in [
        ("numgrid('S')", "Not enough input arguments"),
        ("numgrid('S',2.5)", "whole number"),
        ("numgrid('S',1e6)", "too large"),
        ("numgrid('B',10)", "not implemented"),
        ("numgrid('Q',10)", "unknown region"),
        ("delsq([1 1;0 2])", "numbered 1, 2, 3"),
        ("delsq([1 5])", "numbered 1, 2, 3"),
        ("delsq()", "Not enough input arguments"),
    ] {
        let message = error(code);
        assert!(message.contains(needle), "{code}: {message}");
    }
}
