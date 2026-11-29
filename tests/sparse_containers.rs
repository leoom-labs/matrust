//! Sparse values keep their storage through struct and cell builders and
//! readers, and diag/tril/triu/num2cell of a sparse array are sparse.
//!
//! Expected behaviour is MATLAB's documented one: "sparse" reference page
//! (sparse matrices keep sparse storage when stored in variables, cells and
//! structs); "diag", "tril" and "triu" reference pages (the k-th diagonal,
//! k > 0 above and k < 0 below the main diagonal; "if A is sparse, the
//! output is sparse"); "num2cell" (C{i} holds the block of A; the class and
//! storage of A are kept). Values are hand-computed from those definitions
//! and cross-checked against the full functions on full(A).
use matrust::{Array, Engine};

fn run(e: &mut Engine, source: &str) {
    if let Err(error) = e.execute(source) {
        panic!("{source}: {error}");
    }
}
fn sparse_values(e: &Engine, name: &str) -> ((usize, usize), Vec<f64>, bool) {
    match e.array(name).unwrap_or_else(|| panic!("{name} missing")) {
        Array::Sparse(s) => (
            (s.rows(), s.cols()),
            s.to_dense(&Default::default()).unwrap().data().to_vec(),
            s.is_logical(),
        ),
        other => panic!("{name} is not sparse: {other:?}"),
    }
}
fn numbers(e: &Engine, name: &str) -> Vec<f64> {
    match e.array(name).unwrap_or_else(|| panic!("{name} missing")) {
        Array::Numeric(m) => m.data().to_vec(),
        Array::Logical(m) => m.data().iter().map(|&v| f64::from(v)).collect(),
        other => panic!("{name}: {other:?}"),
    }
}
fn truth(e: &mut Engine, expression: &str) -> bool {
    run(e, &format!("tf__ = {expression};"));
    numbers(e, "tf__") == [1.]
}
/// Column-major data of a row-major literal.
fn column_major(rows: usize, row_major: &[f64]) -> Vec<f64> {
    let cols = row_major.len() / rows;
    (0..cols)
        .flat_map(|c| (0..rows).map(move |r| row_major[r * cols + c]))
        .collect()
}

#[test]
fn struct_field_keeps_sparse_storage() {
    let mut e = Engine::default();
    run(
        &mut e,
        "A = sparse(1:3,1:3,[1 2 3]); s = struct('A',A); B = s.A; t = issparse(s.A);",
    );
    assert_eq!(numbers(&e, "t"), [1.]);
    let (shape, values, logical) = sparse_values(&e, "B");
    assert_eq!(shape, (3, 3));
    assert_eq!(values, [1., 0., 0., 0., 2., 0., 0., 0., 3.]);
    assert!(!logical);
    // Logical sparse fields stay logical sparse.
    run(&mut e, "s = struct('L', logical(A), 'n', 2); L = s.L;");
    assert!(sparse_values(&e, "L").2);
}

#[test]
fn setfield_deal_and_cells_keep_sparse_storage() {
    let mut e = Engine::default();
    run(
        &mut e,
        "A = sparse([1 2],[2 1],[4 5],2,2);
         s = setfield(struct(), 'B', A); b = s.B;
         n = setfield(struct('x', struct()), 'x', 'y', A); ny = n.x.y;
         d = deal(A); [p, q] = deal(A, 7); [r1, r2] = deal(A);
         c = {A, 1}; c1 = c{1}; c2 = cell(1,2); c2{2} = A; c22 = c2{2};
         t = cell2struct({A; 2}, {'M'; 'k'}, 1); tm = t.M;
         w = struct2cell(struct('A', A, 'z', 1)); w1 = w{1};
         g = getfield(struct('A', A), 'A');",
    );
    for name in [
        "b", "ny", "d", "p", "r1", "r2", "c1", "c22", "tm", "w1", "g",
    ] {
        let (shape, values, _) = sparse_values(&e, name);
        assert_eq!(shape, (2, 2), "{name}");
        assert_eq!(values, [0., 5., 4., 0.], "{name}");
    }
    assert_eq!(numbers(&e, "q"), [7.]);
    assert!(truth(
        &mut e,
        "issparse(s.B) && issparse(t.M) && issparse(c{1})"
    ));
}

#[test]
fn struct_with_large_sparse_matrix_is_not_converted_to_full() {
    let mut e = Engine::default();
    // Converting the 20000x20000 operator to full (4e8 elements) must not happen.
    e.set_sparse_full_limit(1000);
    run(
        &mut e,
        "n = 20000; i = [1:n, 1:n-1, 2:n]; j = [1:n, 2:n, 1:n-1];
         AD = sparse(i, j, [2*ones(1,n), -ones(1,2*n-2)], n, n);
         eqn = struct('A', AD, 'b', ones(n,1), 'name', 'tri');
         k = nnz(eqn.A); sp = issparse(eqn.A); sz = size(eqn.A);
         c = {AD}; e2 = setfield(eqn, 'M', AD); km = nnz(e2.M);
         [x1, x2] = deal(AD); kx = nnz(x2);",
    );
    assert_eq!(numbers(&e, "k"), [59998.]);
    assert_eq!(numbers(&e, "sp"), [1.]);
    assert_eq!(numbers(&e, "sz"), [20000., 20000.]);
    assert_eq!(numbers(&e, "km"), [59998.]);
    assert_eq!(numbers(&e, "kx"), [59998.]);
    let Some(Array::Sparse(ad)) = e.array("AD") else {
        panic!("AD")
    };
    // CSC values + row indices + column pointers, even inside nested containers.
    assert_eq!(ad.bytes(), 59998 * 16 + 20001 * 8);
    assert_eq!(e.array("AD").unwrap().bytes(), ad.bytes());
    run(
        &mut e,
        "nested = {struct('A', AD, 'L', logical(AD))};
        from_nested = nested{1}.A;",
    );
    let Some(Array::Sparse(nested)) = e.array("from_nested") else {
        panic!("nested")
    };
    assert!(ad.same_storage(&nested));
    // diag/tril/triu stay sparse on the same matrix (ifem amgMaxwell, mgstokesRT0).
    run(
        &mut e,
        "dd = diag(AD); kd = nnz(dd); dsz = size(dd); lo = tril(AD); kl = nnz(lo);
         up = triu(AD, 1); ku = nnz(up); sd = issparse(dd) && issparse(lo) && issparse(up);
         DD = diag(dd); kdd = nnz(DD);",
    );
    assert_eq!(numbers(&e, "kd"), [20000.]);
    assert_eq!(numbers(&e, "dsz"), [20000., 1.]);
    assert_eq!(numbers(&e, "kl"), [39999.]);
    assert_eq!(numbers(&e, "ku"), [19999.]);
    assert_eq!(numbers(&e, "kdd"), [20000.]);
    assert_eq!(numbers(&e, "sd"), [1.]);
}

/// A = [1 2 0; 8 3 4; 5 9 6; 0 7 10] (4x3, rectangular).
const RECT: &str = "A = sparse([1 2 0; 8 3 4; 5 9 6; 0 7 10]);";
const RECT_FULL: [f64; 12] = [1., 2., 0., 8., 3., 4., 5., 9., 6., 0., 7., 10.];

#[test]
fn diag_of_sparse_matrix_is_a_sparse_column() {
    let mut e = Engine::default();
    run(&mut e, RECT);
    let cases: [(&str, (usize, usize), &[f64]); 6] = [
        ("diag(A)", (3, 1), &[1., 3., 6.]),
        ("diag(A,1)", (2, 1), &[2., 4.]),
        ("diag(A,2)", (1, 1), &[0.]),
        ("diag(A,-1)", (3, 1), &[8., 9., 10.]),
        ("diag(A,-2)", (2, 1), &[5., 7.]),
        ("diag(A,5)", (0, 1), &[]),
    ];
    for (expression, shape, values) in cases {
        run(&mut e, &format!("r = {expression};"));
        assert_eq!(
            sparse_values(&e, "r"),
            (shape, values.to_vec(), false),
            "{expression}"
        );
        let full_form = expression.replace("(A", "(full(A)");
        assert!(
            truth(&mut e, &format!("isequal(full(r), {full_form})")),
            "{expression}"
        );
    }
}

#[test]
fn diag_of_sparse_vector_is_a_sparse_matrix() {
    let mut e = Engine::default();
    run(&mut e, "v = sparse([1 0 3]); w = v';");
    let mut d3 = vec![0.; 9];
    d3[0] = 1.;
    d3[8] = 3.;
    let mut up = vec![0.; 16];
    up[4] = 1.; // (1,2)
    up[14] = 3.; // (3,4)
    let mut down = vec![0.; 25];
    down[2] = 1.; // (3,1)
    down[14] = 3.; // (5,3)
    let cases: [(&str, (usize, usize), Vec<f64>); 4] = [
        ("diag(v)", (3, 3), d3.clone()),
        ("diag(w)", (3, 3), d3),
        ("diag(v,1)", (4, 4), up),
        ("diag(w,-2)", (5, 5), down),
    ];
    for (expression, shape, values) in cases {
        run(&mut e, &format!("r = {expression};"));
        assert_eq!(
            sparse_values(&e, "r"),
            (shape, values, false),
            "{expression}"
        );
        let full_form = expression
            .replace("(v", "(full(v)")
            .replace("(w", "(full(w)");
        assert!(
            truth(&mut e, &format!("isequal(full(r), {full_form})")),
            "{expression}"
        );
    }
    // 1x1 and empty vectors, and the empty 0x0 matrix.
    run(
        &mut e,
        "a = diag(sparse(4), 1); b = diag(sparse(1,0), 2); z = diag(sparse(0,0));",
    );
    assert_eq!(
        sparse_values(&e, "a"),
        ((2, 2), vec![0., 0., 4., 0.], false)
    );
    assert_eq!(sparse_values(&e, "b"), ((2, 2), vec![0.; 4], false));
    assert_eq!(sparse_values(&e, "z"), ((0, 0), vec![], false));
}

#[test]
fn tril_and_triu_of_sparse_are_sparse() {
    let mut e = Engine::default();
    run(&mut e, RECT);
    let cases: [(&str, [f64; 12]); 6] = [
        ("tril(A)", [1., 0., 0., 8., 3., 0., 5., 9., 6., 0., 7., 10.]),
        ("tril(A,1)", RECT_FULL),
        (
            "tril(A,-1)",
            [0., 0., 0., 8., 0., 0., 5., 9., 0., 0., 7., 10.],
        ),
        ("triu(A)", [1., 2., 0., 0., 3., 4., 0., 0., 6., 0., 0., 0.]),
        (
            "triu(A,1)",
            [0., 2., 0., 0., 0., 4., 0., 0., 0., 0., 0., 0.],
        ),
        (
            "triu(A,-1)",
            [1., 2., 0., 8., 3., 4., 0., 9., 6., 0., 0., 10.],
        ),
    ];
    for (expression, row_major) in cases {
        run(&mut e, &format!("r = {expression};"));
        assert_eq!(
            sparse_values(&e, "r"),
            ((4, 3), column_major(4, &row_major), false),
            "{expression}"
        );
        let full_form = expression.replace("(A", "(full(A)");
        assert!(
            truth(&mut e, &format!("isequal(full(r), {full_form})")),
            "{expression}"
        );
    }
    // Offsets past every entry keep everything or nothing.
    run(&mut e, "all_kept = tril(A, 10); none = triu(A, 3);");
    assert_eq!(sparse_values(&e, "all_kept").1, column_major(4, &RECT_FULL));
    assert_eq!(sparse_values(&e, "none").1, vec![0.; 12]);
}

#[test]
fn logical_sparse_stays_logical_through_diag_tril_triu() {
    let mut e = Engine::default();
    run(
        &mut e,
        "L = logical(sparse([1 0 1; 0 1 1; 1 0 0]));
         d = diag(L); lo = tril(L); up = triu(L, 1); dm = diag(diag(L));
         cls = strcmp(class(d), 'logical') && strcmp(class(lo), 'logical');",
    );
    assert_eq!(sparse_values(&e, "d"), ((3, 1), vec![1., 1., 0.], true));
    assert_eq!(
        sparse_values(&e, "lo"),
        (
            (3, 3),
            column_major(3, &[1., 0., 0., 0., 1., 0., 1., 0., 0.]),
            true
        )
    );
    assert_eq!(
        sparse_values(&e, "up"),
        (
            (3, 3),
            column_major(3, &[0., 0., 1., 0., 0., 1., 0., 0., 0.]),
            true
        )
    );
    assert_eq!(
        sparse_values(&e, "dm"),
        (
            (3, 3),
            column_major(3, &[1., 0., 0., 0., 1., 0., 0., 0., 0.]),
            true
        )
    );
    assert_eq!(numbers(&e, "cls"), [1.]);
}

#[test]
fn diag_tril_triu_offsets_are_checked() {
    let mut e = Engine::default();
    run(&mut e, RECT);
    for expression in ["diag(A, 1.5)", "tril(A, NaN)", "triu(A, Inf)"] {
        let message = e.execute(expression).unwrap_err();
        assert!(
            message.contains("bounded signed integer"),
            "{expression}: {message}"
        );
    }
    let message = e.execute("diag(sparse(0,0), 1)").unwrap_err();
    assert!(message.contains("offset zero"), "{message}");
}

#[test]
fn num2cell_of_sparse_gives_sparse_blocks() {
    let mut e = Engine::default();
    e.set_sparse_full_limit(2);
    run(
        &mut e,
        "S = sparse([1 3],[1 2],[5 7],3,2); c = num2cell(S,1); c1 = c{1}; c2 = c{2};
         sz = size(c); f2 = find(c{2}); cls = class(c{1});
         f = cellfun(@(x) find(x), c, 'UniformOutput', false); g1 = f{1}; g2 = f{2};
         r = num2cell(S,2); r3 = r{3}; rsz = size(r);
         s = num2cell(S); s4 = s{3}; s6 = s{6}; ssz = size(s);
         L = num2cell(logical(S),1); l2 = L{2};",
    );
    assert_eq!(numbers(&e, "sz"), [1., 2.]);
    assert_eq!(sparse_values(&e, "c1"), ((3, 1), vec![5., 0., 0.], false));
    assert_eq!(sparse_values(&e, "c2"), ((3, 1), vec![0., 0., 7.], false));
    assert_eq!(numbers(&e, "f2"), [3.]);
    assert_eq!(numbers(&e, "g1"), [1.]);
    assert_eq!(numbers(&e, "g2"), [3.]);
    assert!(truth(&mut e, "strcmp(cls, 'double') && issparse(c{1})"));
    assert_eq!(numbers(&e, "rsz"), [3., 1.]);
    assert_eq!(sparse_values(&e, "r3"), ((1, 2), vec![0., 7.], false));
    assert_eq!(numbers(&e, "ssz"), [3., 2.]);
    assert_eq!(sparse_values(&e, "s4"), ((1, 1), vec![0.], false));
    assert_eq!(sparse_values(&e, "s6"), ((1, 1), vec![7.], false));
    assert_eq!(sparse_values(&e, "l2"), ((3, 1), vec![0., 0., 1.], true));
}

#[test]
fn num2cell_of_large_sparse_columns_and_find() {
    // varFEM FeMesh2d: cellfun(@(x) find(x), num2cell(t2v,1), 'UniformOutput', false).
    let mut e = Engine::default();
    e.set_sparse_full_limit(1000);
    run(
        &mut e,
        "n = 20000; i = [1:n, 1:n-1, 2:n]; j = [1:n, 2:n, 1:n-1];
         t2v = sparse(i, j, 1, n, n); c = num2cell(t2v, 1); m = numel(c);
         f = find(c{5}); k = nnz(c{n}); sp = issparse(c{7});
         w = num2cell(t2v, [1 2]); same = nnz(w{1});",
    );
    assert_eq!(numbers(&e, "m"), [20000.]);
    assert_eq!(numbers(&e, "f"), [4., 5., 6.]);
    assert_eq!(numbers(&e, "k"), [2.]);
    assert_eq!(numbers(&e, "sp"), [1.]);
    assert_eq!(numbers(&e, "same"), [59998.]);
}
