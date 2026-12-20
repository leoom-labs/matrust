//! g2 array builtins (arrayfns.rs). Expected values: SymPy 1.14 Matrix operations named in each
//! comment, or the MATLAB doc page of the double function for shapes and error texts.

use matsym::funcs::{self, Arg};
use matsym::*;

fn sa(text: &str) -> SymArray {
    eval_str(text, &mut Context::default()).unwrap()
}

fn call(name: &str, args: &[Arg]) -> Result<Vec<Arg>, SymError> {
    funcs::call(name, args, 1, &mut Context::default()).expect("registered")
}

fn s(text: &str) -> Arg {
    Arg::Sym(sa(text))
}

fn d(v: f64) -> Arg {
    Arg::scalar_f64(v)
}

fn sym1(name: &str, args: &[Arg]) -> SymArray {
    match call(name, args).unwrap().remove(0) {
        Arg::Sym(a) => a,
        o => panic!("{name}: not sym: {o:?}"),
    }
}

/// Result equals the sym text (same dims and printed elements).
fn same(name: &str, args: &[Arg], want: &str) {
    let got = sym1(name, args);
    let want = sa(want);
    assert_eq!(got.dims, want.dims, "{name}: dims");
    let g: Vec<String> = got.data.iter().map(to_matlab).collect();
    let w: Vec<String> = want.data.iter().map(to_matlab).collect();
    assert_eq!(g, w, "{name}");
}

fn err(name: &str, args: &[Arg], part: &str) {
    match call(name, args) {
        Ok(v) => panic!("{name}: expected error {part:?}, got {v:?}"),
        Err(e) => assert!(e.to_string().contains(part), "{name}: {e}"),
    }
}

#[test]
fn sum_columns_rows_all_and_empty() {
    // SymPy: Matrix([[x, 1], [y, 2]]) column sums [x + y, 3], row sums [x + 1, y + 2].
    same("sum", &[s("[x, 1; y, 2]")], "[x + y, 3]");
    same("sum", &[s("[x, 1; y, 2]"), d(2.0)], "[x + 1; y + 2]");
    same("sum", &[s("[x, y, z]")], "x + y + z");
    same(
        "sum",
        &[s("[x, 1; y, 2]"), Arg::Text("all".into())],
        "x + y + 3",
    );
    // MATLAB sum doc page: sum of a 0-by-0 array is 0.
    same("sum", &[Arg::Sym(SymArray::empty(0, 0))], "0");
    err("sum", &[s("[x, y]"), d(0.0)], "Dimension argument");
}

#[test]
fn prod_columns_and_dim() {
    // SymPy: prod of Matrix([[x, 2], [y, 3]]) columns: [x*y, 6].
    same("prod", &[s("[x, 2; y, 3]")], "[x*y, 6]");
    same("prod", &[s("[x, 2; y, 3]"), d(2.0)], "[2*x; 3*y]");
    same("prod", &[Arg::Sym(SymArray::empty(0, 0))], "1");
    err("prod", &[s("[x, y]"), d(1.5)], "Dimension argument");
}

#[test]
fn cumsum_cumprod_with_dim() {
    // SymPy: cumulative sums of [x, y, z] = [x, x + y, x + y + z].
    same("cumsum", &[s("[x, y, z]")], "[x, x + y, x + y + z]");
    same("cumsum", &[s("[1, 2; 3, 4]")], "[1, 2; 4, 6]");
    same("cumsum", &[s("[1, 2; 3, 4]"), d(2.0)], "[1, 3; 3, 7]");
    same("cumprod", &[s("[x, y, z]")], "[x, x*y, x*y*z]");
    same("cumprod", &[s("[1, 2; 3, 4]"), d(1.0)], "[1, 2; 3, 8]");
    err("cumsum", &[s("[x, y]"), d(-1.0)], "Dimension argument");
}

#[test]
fn dot_cross_kron() {
    // dot doc page: dot(A, B) = sum(conj(A).*B); SymPy for real values: 1*4 + 2*5 + 3*6 = 32.
    same("dot", &[s("[1, 2, 3]"), s("[4; 5; 6]")], "32");
    same("dot", &[s("[x, 1]"), s("[y, 2]")], "y*conj(x) + 2");
    err(
        "dot",
        &[s("[1, 2]"), s("[1, 2, 3]")],
        "Sizes of A and B must match.",
    );
    // SymPy: Matrix([a1, a2, a3]).cross(Matrix([b1, b2, b3])).
    same(
        "cross",
        &[s("[a1, a2, a3]"), s("[b1, b2, b3]")],
        "[a2*b3 - a3*b2, a3*b1 - a1*b3, a1*b2 - a2*b1]",
    );
    same("cross", &[s("[1, 0, 0]"), s("[0, 1, 0]")], "[0, 0, 1]");
    err("cross", &[s("[1, 2]"), s("[3, 4]")], "length 3");
    // SymPy: kronecker_product(Matrix([[1, 2]]), Matrix([[x], [y]])) = [[x, 2*x], [y, 2*y]].
    same("kron", &[s("[1, 2]"), s("[x; y]")], "[x, 2*x; y, 2*y]");
}

#[test]
fn diag_tril_triu_trace() {
    // SymPy: diag(x, y) = [[x, 0], [0, y]]; Matrix.diagonal().
    same("diag", &[s("[x, y]")], "[x, 0; 0, y]");
    same(
        "diag",
        &[s("[x, y]"), d(1.0)],
        "[0, x, 0; 0, 0, y; 0, 0, 0]",
    );
    same("diag", &[s("[a, b; c, w]")], "[a; w]");
    same("diag", &[s("[a, b; c, w]"), d(-1.0)], "c");
    err("diag", &[s("[x, y]"), d(0.5)], "K-th diagonal");
    // SymPy: Matrix([[a, b], [c, w]]).lower_triangular() / upper_triangular().
    same("tril", &[s("[a, b; c, w]")], "[a, 0; c, w]");
    same("triu", &[s("[a, b; c, w]")], "[a, b; 0, w]");
    same("triu", &[s("[a, b; c, w]"), d(1.0)], "[0, b; 0, 0]");
    same("tril", &[s("[a, b; c, w]"), d(-1.0)], "[0, 0; c, 0]");
    // SymPy: Matrix([[a, b], [c, w]]).trace() = a + w.
    same("trace", &[s("[a, b; c, w]")], "a + w");
    err("trace", &[s("[a, b]")], "Matrix must be square.");
}

#[test]
fn repmat_flip_circshift() {
    same("repmat", &[s("[x, y]"), d(2.0), d(1.0)], "[x, y; x, y]");
    same(
        "repmat",
        &[
            s("x"),
            Arg::Double {
                dims: vec![1, 2],
                re: vec![1.0, 3.0],
                im: None,
            },
        ],
        "[x, x, x]",
    );
    same("repmat", &[s("x"), d(2.0)], "[x, x; x, x]");
    err(
        "repmat",
        &[s("x"), Arg::Text("a".into())],
        "Replication factors",
    );
    same("flip", &[s("[x, y, z]")], "[z, y, x]");
    same("flip", &[s("[a, b; c, w]")], "[c, w; a, b]");
    same("fliplr", &[s("[a, b; c, w]")], "[b, a; w, c]");
    same("flipud", &[s("[a, b; c, w]")], "[c, w; a, b]");
    same("circshift", &[s("[x, y, z]"), d(1.0)], "[z, x, y]");
    same("circshift", &[s("[x, y, z]"), d(-1.0)], "[y, z, x]");
    same(
        "circshift",
        &[s("[a, b; c, w]"), d(1.0), d(2.0)],
        "[b, a; w, c]",
    );
    err("circshift", &[s("[x, y]"), d(0.5)], "Shift amount");
}

#[test]
fn permute_squeeze_cat() {
    // permute([a, b; c, w], [2 1]) is the transpose.
    let order = Arg::Double {
        dims: vec![1, 2],
        re: vec![2.0, 1.0],
        im: None,
    };
    same("permute", &[s("[a, b; c, w]"), order], "[a, c; b, w]");
    let bad = Arg::Double {
        dims: vec![1, 2],
        re: vec![1.0, 1.0],
        im: None,
    };
    err("permute", &[s("[a, b]"), bad], "ORDER");
    // cat(3, x, y) is 1x1x2; squeeze gives the 2x1 column; permute to [3 1 2] is 2x1.
    let c = sym1("cat", &[d(3.0), s("x"), s("y")]);
    assert_eq!(c.dims, vec![1, 1, 2]);
    same("squeeze", &[Arg::Sym(c.clone())], "[x; y]");
    let p3 = Arg::Double {
        dims: vec![1, 3],
        re: vec![3.0, 1.0, 2.0],
        im: None,
    };
    assert_eq!(sym1("permute", &[Arg::Sym(c), p3]).dims, vec![2, 1]);
    same("squeeze", &[s("[x, y]")], "[x, y]");
    same("cat", &[d(1.0), s("[x, y]"), s("[1, 2]")], "[x, y; 1, 2]");
    same("cat", &[d(2.0), s("x"), d(2.0)], "[x, 2]");
    err(
        "cat",
        &[d(1.0), s("[x, y]"), s("[1, 2, 3]")],
        "not consistent",
    );
}

#[test]
fn colon_numeric_and_symbolic_endpoints() {
    // MATLAB colon doc page: 1:3 = [1 2 3], 1:2:6 = [1 3 5], 3:1 is 1-by-0.
    same("colon", &[s("1"), d(3.0)], "[1, 2, 3]");
    same("colon", &[s("1"), d(2.0), d(6.0)], "[1, 3, 5]");
    same("colon", &[s("1/2"), d(2.0)], "[1/2, 3/2]");
    // A numeric step count with symbolic endpoints: x:x+2 = [x, x + 1, x + 2] (SymPy x + k).
    same("colon", &[s("x"), s("x + 2")], "[x, x + 1, x + 2]");
    assert_eq!(sym1("colon", &[s("3"), d(1.0)]).dims, vec![1, 0]);
    assert_eq!(sym1("colon", &[s("1"), d(0.0), d(3.0)]).dims, vec![1, 0]);
    err(
        "colon",
        &[s("x"), d(3.0)],
        "Unable to compute number of steps from x to 3 by 1.",
    );
}

#[test]
fn shape_predicates() {
    let row = s("[x, y]");
    let col = s("[x; y]");
    let b = |name: &str, a: &Arg| match call(name, std::slice::from_ref(a)).unwrap().remove(0) {
        Arg::Logical { data, .. } => data[0],
        Arg::Double { re, .. } => re[0] != 0.0,
        o => panic!("{o:?}"),
    };
    let n = |name: &str, a: &Arg| match call(name, std::slice::from_ref(a)).unwrap().remove(0) {
        Arg::Double { re, .. } => re[0],
        o => panic!("{o:?}"),
    };
    assert!(b("isrow", &row) && !b("isrow", &col));
    assert!(b("iscolumn", &col) && !b("iscolumn", &row));
    assert!(b("isvector", &row) && !b("isvector", &s("[a, b; c, w]")));
    assert!(b("isscalar", &s("x")) && !b("isscalar", &row));
    assert!(b("ismatrix", &row));
    let empty = Arg::Sym(SymArray::empty(0, 3));
    assert!(b("isempty", &empty) && !b("isempty", &row));
    assert_eq!(n("length", &s("[a, b, c; d, w, f]")), 3.0);
    assert_eq!(n("length", &empty), 0.0);
    assert_eq!(n("ndims", &row), 2.0);
    err("isrow", &[], "Not enough input arguments.");
    err("isrow", &[row.clone(), row], "Too many input arguments.");
}
