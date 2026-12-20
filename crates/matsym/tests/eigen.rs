//! a2 stage 3: eig (`e`, `[V, D]`, `[V, D, p]`, vpa), lu (`[L, U]`, `[L, U, P]`, `'vector'`),
//! qr (`R`, `[Q, R]`, `'econ'` / `0`, `'real'`, `[C, R] = qr(A, B)`), chol (`T`, `[T, p]`,
//! `[T, p, S]`, `'lower'`, `'nocheck'`, `'real'`) and expm. Shapes follow the MathWorks doc pages;
//! expected values from SymPy Matrix (eigenvals, eigenvects, LUdecomposition, QRdecomposition,
//! cholesky, exp), as checked for tests/cases/eigen.tsv by tool/refs/symbolic/check_cases.py.
//! Identities (A*V = V*D(p,p), P*A = L*U, Q*R = A, Q'*Q = I, T'*T = A) are checked by
//! evaluating `simplify(...)` of the difference.

use matsym::funcs::{self, Arg};
use matsym::*;

/// Array rows without the display brackets and column padding.
fn plain(a: &SymArray) -> String {
    array_rows(a)
        .iter()
        .map(
            |r| match r.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                Some(inner) => inner
                    .split(", ")
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join(", "),
                None => r.clone(),
            },
        )
        .collect::<Vec<_>>()
        .join("; ")
}

fn out_str(a: &Arg) -> String {
    match a {
        Arg::Sym(s) if s.data.is_empty() => format!("Empty sym: {}-by-{}", s.rows(), s.cols()),
        Arg::Sym(s) => plain(s),
        Arg::Double { dims, re, .. } => format!("double {dims:?} {re:?}"),
        other => format!("{other:?}"),
    }
}

fn show(text: &str) -> String {
    let mut ctx = Context::default();
    match eval_str(text, &mut ctx) {
        Ok(a) => plain(&a),
        Err(e) => format!("error: {e}"),
    }
}

fn sym(ctx: &mut Context, s: &str) -> Arg {
    Arg::Sym(eval_str(s, ctx).unwrap_or_else(|e| panic!("{s}: {e}")))
}

/// `name(A, opts...)` with `nargout` outputs, each rendered.
fn call(name: &str, a: &str, opts: &[&str], nargout: usize) -> Vec<String> {
    let mut ctx = Context::default();
    call_in(&mut ctx, name, a, opts, nargout)
}

fn call_in(ctx: &mut Context, name: &str, a: &str, opts: &[&str], nargout: usize) -> Vec<String> {
    let mut args = vec![sym(ctx, a)];
    args.extend(opts.iter().map(|s| Arg::Text(s.to_string())));
    match funcs::call(name, &args, nargout, ctx) {
        Some(Ok(v)) => v.iter().map(out_str).collect(),
        Some(Err(e)) => vec![format!("error: {e}")],
        None => vec!["error: unknown".to_string()],
    }
}

fn err(name: &str, a: &str, opts: &[&str], nargout: usize) -> String {
    call(name, a, opts, nargout).join(" | ")
}

/// Matrix literal of a rendered output (`a, b; c, d` -> `[a, b; c, d]`).
fn m(s: &str) -> String {
    format!("[{s}]")
}

/// `double [r, c] [col-major]` -> MATLAB literal.
fn dm(s: &str) -> String {
    let body = s.strip_prefix("double ").unwrap();
    let (dims, vals) = body.split_once("] [").unwrap();
    let dims: Vec<usize> = dims
        .trim_start_matches('[')
        .split(", ")
        .map(|x| x.parse().unwrap())
        .collect();
    let vals: Vec<f64> = vals
        .trim_end_matches(']')
        .split(", ")
        .map(|x| x.parse().unwrap())
        .collect();
    let (r, c) = (dims[0], dims[1]);
    let rows: Vec<String> = (0..r)
        .map(|i| {
            (0..c)
                .map(|j| format!("{}", vals[j * r + i]))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect();
    format!("[{}]", rows.join("; "))
}

/// `simplify(expr)` is all zeros.
fn zero(expr: &str) -> bool {
    let s = show(&format!("simplify({expr})"));
    s.split([';', ','])
        .all(|t| t.trim() == "0" || t.trim().is_empty())
        || {
            eprintln!("{expr} -> {s}");
            false
        }
}

const MAGIC5: &str =
    "[17, 24, 1, 8, 15; 23, 5, 7, 14, 16; 4, 6, 13, 20, 22; 10, 12, 19, 21, 3; 11, 18, 25, 2, 9]";
const M6_5: &str =
    "[35, 1, 6, 26, 19; 3, 32, 7, 21, 23; 31, 9, 2, 22, 27; 8, 28, 33, 17, 10; 30, 5, 34, 12, 14]";
const GALLERY5: &str = "[-9, 11, -21, 63, -252; 70, -69, 141, -421, 1684; -575, 575, -1149, 3451, -13801; 3891, -3891, 7782, -23345, 93365; 1024, -1024, 2048, -6144, 24572]";
const DOC_C: &str = "[c, 1, 0, 0; 0, c, 0, 0; 0, 0, 3*c, 0; 0, 0, 0, 3*c]";
const PASCAL3: &str = "[1, 1, 1; 1, 2, 3; 1, 3, 6]";
const HILB3: &str = "[1, 1/2, 1/3; 1/2, 1/3, 1/4; 1/3, 1/4, 1/5]";
const INVHILB3: &str = "[9, -36, 30; -36, 192, -180; 30, -180, 180]";
const LU_DOC: &str = "[2, -3, -1; 1/2, 1, -1; 0, 1, -1]";

/// `A*V == V*D(p,p)` for `[V, D, p] = eig(A)`.
fn eig_identity(a: &str) -> bool {
    let o = call("eig", a, &[], 3);
    assert_eq!(o.len(), 3, "{o:?}");
    let (v, d) = (m(&o[0]), m(&o[1]));
    let p = dm(&o[2]);
    let dp = format!("{d}({p}, {p})");
    // D(p, p) by index: built from the diagonal entries
    let diag: Vec<String> = o[1]
        .split("; ")
        .enumerate()
        .map(|(i, r)| r.split(", ").nth(i).unwrap().to_string())
        .collect();
    let idx: Vec<usize> = p
        .trim_matches(['[', ']'])
        .split(", ")
        .map(|x| x.parse::<usize>().unwrap() - 1)
        .collect();
    let k = idx.len();
    let rows: Vec<String> = (0..k)
        .map(|i| {
            (0..k)
                .map(|j| {
                    if i == j {
                        diag[idx[i]].clone()
                    } else {
                        "0".into()
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect();
    let _ = dp;
    let dpp = format!("[{}]", rows.join("; "));
    zero(&format!("{a}*{v} - {v}*{dpp}"))
}

// ---------------------------------------------------------------- eig: doc examples

#[test]
fn eig_doc_magic5_closed_form() {
    assert_eq!(
        call("eig", MAGIC5, &[], 1)[0],
        "65; ((625 - 5*3145^(1/2))/2)^(1/2); ((5*3145^(1/2) + 625)/2)^(1/2); -((625 - 5*3145^(1/2))/2)^(1/2); -((5*3145^(1/2) + 625)/2)^(1/2)"
    );
}

#[test]
fn eig_doc_vpa_magic5_digits() {
    // doc: 65.0, 21.276765471473795530626426697974, 13.126280930709218802525643085949, ...
    assert_eq!(
        call("eig", &format!("vpa({MAGIC5})"), &[], 1)[0],
        "65.0; 21.276765471473795530626426697974; 13.126280930709218802525643085949; -13.126280930709218802525643085949; -21.276765471473795530626426697974"
    );
}

#[test]
fn eig_doc_root_objects() {
    let p = "z^5 - 100*z^4 + 134*z^3 + 66537*z^2 - 450198*z - 1294704";
    let want: Vec<String> = (1..=5).map(|k| format!("root({p}, z, {k})")).collect();
    assert_eq!(call("eig", M6_5, &[], 1)[0], want.join("; "));
}

#[test]
fn eig_doc_root_objects_vpa() {
    // doc lambdaVpa: -2.18..., 9.83..., -25.13..., 26.34..., 91.13... (as a set)
    let s = show(&format!("vpa(eig({M6_5}))"));
    for v in [
        "-2.181032364984695108354692701065",
        "9.8395828502812312578803604206392",
        "-25.131641669799891607267584639192",
        "26.341617610275869035465716505806",
        "91.131473574227486422276200413812",
    ] {
        assert!(s.split("; ").any(|t| t == v), "{v} not in {s}");
    }
}

#[test]
fn eig_doc_defective_gallery5() {
    let o = call("eig", GALLERY5, &[], 2);
    assert_eq!(o[0], "0; 21/256; -71/128; 973/256; 1");
    assert_eq!(o[1], ["0, 0, 0, 0, 0"; 5].join("; "));
}

#[test]
fn eig_doc_index_vector() {
    let o = call("eig", DOC_C, &[], 3);
    assert_eq!(o[0], "1, 0, 0; 0, 0, 0; 0, 1, 0; 0, 0, 1");
    assert_eq!(o[1], "c, 0, 0, 0; 0, c, 0, 0; 0, 0, 3*c, 0; 0, 0, 0, 3*c");
    assert_eq!(o[2], "double [1, 3] [1.0, 3.0, 4.0]");
}

#[test]
fn eig_doc_index_identity() {
    assert!(eig_identity(DOC_C));
}

// ---------------------------------------------------------------- eig: SymPy eigenvals / eigenvects

#[test]
fn eig_values_column() {
    assert_eq!(
        call("eig", "[1, 2; 3, 4]", &[], 1)[0],
        "-(33^(1/2) - 5)/2; (33^(1/2) + 5)/2"
    );
}

#[test]
fn eig_identity_2x2_radicals() {
    assert!(eig_identity("[1, 2; 3, 4]"));
}

#[test]
fn eig_identity_sympy_4x4() {
    // SymPy eigenvals: {1: 1, 2: 1, 4: 2}; eigenvects: one vector for 4
    let o = call(
        "eig",
        "[5, 4, 2, 1; 0, 1, -1, -1; -1, -1, 3, 0; 1, 1, -1, 2]",
        &[],
        3,
    );
    assert_eq!(o[2], "double [1, 3] [1.0, 3.0, 4.0]");
    assert!(eig_identity(
        "[5, 4, 2, 1; 0, 1, -1, -1; -1, -1, 3, 0; 1, 1, -1, 2]"
    ));
}

#[test]
fn eig_identity_symmetric_3x3() {
    assert!(eig_identity("[2, 0, 0; 0, 3, 4; 0, 4, 9]"));
}

#[test]
fn eig_identity_symbolic() {
    assert!(eig_identity("[a, b; b, a]"));
}

#[test]
fn eig_identity_complex() {
    assert!(eig_identity("[0, 1; -1, 0]"));
}

#[test]
fn eig_vd_inverse_reconstructs() {
    let o = call("eig", "[2, 1; 1, 2]", &[], 2);
    let (v, d) = (m(&o[0]), m(&o[1]));
    assert!(zero(&format!("{v}*{d}*inv({v}) - [2, 1; 1, 2]")));
}

#[test]
fn eig_sympy_eigenvects_2x2() {
    // SymPy [2 1; 1 2].eigenvects(): (1, [-1; 1]), (3, [1; 1])
    let o = call("eig", "[2, 1; 1, 2]", &[], 2);
    let (v, d) = (m(&o[0]), m(&o[1]));
    assert!(zero(&format!("[2, 1; 1, 2]*{v} - {v}*{d}")));
    let rows: Vec<Vec<&str>> = o[0].split("; ").map(|r| r.split(", ").collect()).collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].len(), 2);
    assert_eq!(rows[1].len(), 2);
    let (v1, v3) = match o[1].as_str() {
        "1, 0; 0, 3" => ((rows[0][0], rows[1][0]), (rows[0][1], rows[1][1])),
        "3, 0; 0, 1" => ((rows[0][1], rows[1][1]), (rows[0][0], rows[1][0])),
        other => panic!("unexpected eigenvalues: {other}"),
    };
    // Eigenvector for 1 is nonzero and proportional to [-1; 1] (v1_0 + v1_1 == 0).
    assert!(!zero(v1.0) || !zero(v1.1), "zero eigenvector for 1: {v1:?}");
    assert!(
        zero(&format!("({}) + ({})", v1.0, v1.1)),
        "eigenvector for 1 not proportional to [-1; 1]: {v1:?}"
    );
    // Eigenvector for 3 is nonzero and proportional to [1; 1] (v3_0 - v3_1 == 0).
    assert!(!zero(v3.0) || !zero(v3.1), "zero eigenvector for 3: {v3:?}");
    assert!(
        zero(&format!("({}) - ({})", v3.0, v3.1)),
        "eigenvector for 3 not proportional to [1; 1]: {v3:?}"
    );
}

#[test]
fn eig_jordan_block_one_vector() {
    let o = call("eig", "[2, 1, 0; 0, 2, 1; 0, 0, 2]", &[], 3);
    assert_eq!(o[0], "1; 0; 0");
    assert_eq!(o[1], "2, 0, 0; 0, 2, 0; 0, 0, 2");
    assert_eq!(o[2], "double [1, 1] [1.0]");
}

#[test]
fn eig_full_eigenspace() {
    let o = call("eig", "[3, 0; 0, 3]", &[], 3);
    assert_eq!(o[0], "1, 0; 0, 1");
    assert_eq!(o[1], "3, 0; 0, 3");
    assert_eq!(o[2], "double [1, 2] [1.0, 2.0]");
}

#[test]
fn eig_symbolic_diagonal() {
    let o = call("eig", "[x, 0; 0, y]", &[], 2);
    assert_eq!(o[1], "x, 0; 0, y");
    assert_eq!(o[0], "1, 0; 0, 1");
}

#[test]
fn eig_triangular_symbolic() {
    assert_eq!(call("eig", "[a, 1; 0, b]", &[], 1)[0], "a; b");
}

#[test]
fn eig_complex_pair() {
    assert_eq!(call("eig", "[1, -1; 1, 1]", &[], 1)[0], "1 - 1i; 1 + 1i");
}

#[test]
fn eig_scalar() {
    assert_eq!(call("eig", "x", &[], 1)[0], "x");
}

#[test]
fn eig_empty() {
    assert_eq!(call("eig", "[]", &[], 1)[0], "Empty sym: 0-by-1");
}

#[test]
fn eig_nonsquare_error() {
    assert_eq!(
        err("eig", "[1, 2, 3; 4, 5, 6]", &[], 1),
        "error: Matrix must be square."
    );
}

#[test]
fn eig_balance_option_ignored() {
    assert_eq!(
        call("eig", "[2, 0; 0, 3]", &["nobalance"], 1),
        call("eig", "[2, 0; 0, 3]", &[], 1)
    );
}

#[test]
fn eig_generalized_rejected() {
    let mut ctx = Context::default();
    let args = [sym(&mut ctx, "[1, 0; 0, 1]"), sym(&mut ctx, "[2, 0; 0, 2]")];
    let r = funcs::call("eig", &args, 1, &mut ctx).unwrap();
    assert!(r.is_err());
}

#[test]
fn eig_vpa_vectors_2x2() {
    let mut ctx = Context::default();
    let args = [sym(&mut ctx, "vpa([1, 2; 3, 4])")];
    let o = funcs::call("eig", &args, 2, &mut ctx).unwrap().unwrap();
    assert_eq!(o.len(), 2);
    let (Arg::Sym(v), Arg::Sym(d)) = (&o[0], &o[1]) else {
        panic!("expected sym outputs");
    };
    assert_eq!(v.dims, vec![2, 2]);
    assert_eq!(d.dims, vec![2, 2]);
    for e in v.data.iter() {
        assert!(
            matches!(e.node(), Node::Num(n) if n.float.is_some()),
            "{}",
            to_matlab(e)
        );
    }
}

#[test]
fn eig_vpa_complex() {
    assert_eq!(call("eig", "vpa([0, 1; -1, 0])", &[], 1)[0], "-1.0i; 1.0i");
}

// ---------------------------------------------------------------- lu

#[test]
fn lu_doc_example() {
    let o = call("lu", LU_DOC, &[], 2);
    assert_eq!(o[0], "1, 0, 0; 1/4, 1, 0; 0, 4/7, 1");
    assert_eq!(o[1], "2, -3, -1; 0, 7/4, -3/4; 0, 0, -4/7");
}

#[test]
fn lu_doc_identity() {
    let o = call("lu", LU_DOC, &[], 2);
    assert!(zero(&format!("{}*{} - {LU_DOC}", m(&o[0]), m(&o[1]))));
}

#[test]
fn lu_permutation_matrix() {
    let o = call("lu", "[0, 1; 2, 3]", &[], 3);
    assert_eq!(o[0], "1, 0; 0, 1");
    assert_eq!(o[1], "2, 3; 0, 1");
    assert_eq!(o[2], "double [2, 2] [0.0, 1.0, 1.0, 0.0]");
}

#[test]
fn lu_pa_equals_lu() {
    let a = "[1, 2, 3; 0, 0, 1; 2, 1, 1]";
    let o = call("lu", a, &[], 3);
    assert!(zero(&format!(
        "{}*{a} - {}*{}",
        dm(&o[2]),
        m(&o[0]),
        m(&o[1])
    )));
}

#[test]
fn lu_vector_option() {
    let o = call("lu", "[0, 1; 2, 3]", &["vector"], 3);
    assert_eq!(o[2], "double [1, 2] [2.0, 1.0]");
}

#[test]
fn lu_two_outputs_permuted_l() {
    let o = call("lu", "[0, 1; 2, 3]", &[], 2);
    assert_eq!(o[0], "0, 1; 1, 0");
    assert!(zero(&format!("{}*{} - [0, 1; 2, 3]", m(&o[0]), m(&o[1]))));
}

#[test]
fn lu_one_output_combined() {
    assert_eq!(
        call("lu", LU_DOC, &[], 1)[0],
        "2, -3, -1; 1/4, 7/4, -3/4; 0, 4/7, -4/7"
    );
}

#[test]
fn lu_wide() {
    let a = "[1, 2, 3; 4, 5, 6]";
    let o = call("lu", a, &[], 2);
    assert_eq!(o[0], "1, 0; 4, 1");
    assert_eq!(o[1], "1, 2, 3; 0, -3, -6");
}

#[test]
fn lu_tall() {
    let a = "[1, 2; 3, 4; 5, 6]";
    let o = call("lu", a, &[], 2);
    assert_eq!(o[0], "1, 0, 0; 3, 1, 0; 5, 2, 1");
    assert_eq!(o[1], "1, 2; 0, -2; 0, 0");
    assert!(zero(&format!("{}*{} - {a}", m(&o[0]), m(&o[1]))));
}

#[test]
fn lu_tall_4x2_doc_shape() {
    // Public sym/lu doc: for m-by-n matrix A, L is m-by-m and U is m-by-n.
    let a = "[1, 1; 1, 2; 1, 3; 1, 4]";
    let o2 = call("lu", a, &[], 2);
    assert_eq!(o2[0], "1, 0, 0, 0; 1, 1, 0, 0; 1, 2, 1, 0; 1, 3, 0, 1");
    assert_eq!(o2[1], "1, 1; 0, 1; 0, 0; 0, 0");
    assert!(zero(&format!("{}*{} - {a}", m(&o2[0]), m(&o2[1]))));
    let o3 = call("lu", a, &[], 3);
    assert_eq!(o3[0], o2[0]);
    assert_eq!(o3[1], o2[1]);
    assert!(zero(&format!(
        "{}*{a} - {}*{}",
        dm(&o3[2]),
        m(&o3[0]),
        m(&o3[1])
    )));
}

#[test]
fn lu_symbolic() {
    let o = call("lu", "[a, b; c, d]", &[], 2);
    assert_eq!(o[0], "1, 0; c/a, 1");
    assert_eq!(o[1], "a, b; 0, (a*d - b*c)/a");
}

#[test]
fn lu_singular() {
    let o = call("lu", "[1, 1; 1, 1]", &[], 2);
    assert_eq!(o[1], "1, 1; 0, 0");
}

#[test]
fn lu_zero_column() {
    let o = call("lu", "[0, 1; 0, 2]", &[], 3);
    assert!(zero(&format!(
        "{}*[0, 1; 0, 2] - {}*{}",
        dm(&o[2]),
        m(&o[0]),
        m(&o[1])
    )));
}

#[test]
fn lu_bad_option() {
    assert!(err("lu", "[1, 2; 3, 4]", &["rows"], 2).starts_with("error:"));
}

#[test]
fn lu_five_outputs() {
    let o = call("lu", "[0, 1; 2, 3]", &[], 5);
    assert_eq!(o.len(), 5);
    assert_eq!(o[3], "double [2, 2] [1.0, 0.0, 0.0, 1.0]");
    assert_eq!(o[4], "double [2, 2] [1.0, 0.0, 0.0, 1.0]");
}

// ---------------------------------------------------------------- qr

#[test]
fn qr_doc_pascal3() {
    let o = call("qr", PASCAL3, &[], 2);
    assert_eq!(
        o[0],
        "3^(1/2)/3, -2^(1/2)/2, 6^(1/2)/6; 3^(1/2)/3, 0, -6^(1/2)/3; 3^(1/2)/3, 2^(1/2)/2, 6^(1/2)/6"
    );
    assert_eq!(
        o[1],
        "3^(1/2), 2*3^(1/2), (10*3^(1/2))/3; 0, 2^(1/2), (5*2^(1/2))/2; 0, 0, 6^(1/2)/6"
    );
}

#[test]
fn qr_doc_pascal3_identity() {
    let o = call("qr", PASCAL3, &[], 2);
    assert!(zero(&format!("{}*{} - {PASCAL3}", m(&o[0]), m(&o[1]))));
}

#[test]
fn qr_doc_econ() {
    let o = call("qr", "[1, 1; 1, 2; 1, 3; 1, 4]", &["econ"], 2);
    assert_eq!(
        o[0],
        "1/2, -(3*5^(1/2))/10; 1/2, -5^(1/2)/10; 1/2, 5^(1/2)/10; 1/2, (3*5^(1/2))/10"
    );
    assert_eq!(o[1], "2, 5; 0, 5^(1/2)");
}

#[test]
fn qr_full_tall_orthonormal() {
    let o = call("qr", "[1, 1; 1, 2; 1, 3; 1, 4]", &[], 2);
    let q = m(&o[0]);
    assert!(zero(&format!(
        "{q}'*{q} - [1, 0, 0, 0; 0, 1, 0, 0; 0, 0, 1, 0; 0, 0, 0, 1]"
    )));
    assert!(zero(&format!(
        "{q}*{} - [1, 1; 1, 2; 1, 3; 1, 4]",
        m(&o[1])
    )));
}

#[test]
fn qr_doc_real_option() {
    let o = call("qr", "[1, 2; 3, x]", &["real"], 2);
    assert!(!o[0].contains("conj"), "{}", o[0]);
    assert!(zero(&format!("{}*{} - [1, 2; 3, x]", m(&o[0]), m(&o[1]))));
}

#[test]
fn qr_doc_wilkinson4_r() {
    let o = call(
        "qr",
        "[3/2, 1, 0, 0; 1, 1/2, 1, 0; 0, 1, 1/2, 1; 0, 0, 1, 3/2]",
        &[],
        1,
    );
    assert!(o[0].starts_with("13^(1/2)/2, (4*13^(1/2))/13"), "{}", o[0]);
}

#[test]
fn qr_three_outputs() {
    let o = call("qr", "[1, 2; 3, 4]", &[], 3);
    assert_eq!(o[2], "double [2, 2] [1.0, 0.0, 0.0, 1.0]");
    let v = call("qr", "[1, 2; 3, 4]", &["vector"], 3);
    assert_eq!(v[2], "double [1, 2] [1.0, 2.0]");
}

#[test]
fn qr_c_r_solves() {
    let mut ctx = Context::default();
    let args = [sym(&mut ctx, "[1, 2; 3, 4]"), sym(&mut ctx, "[5; 6]")];
    let r = funcs::call("qr", &args, 2, &mut ctx).unwrap().unwrap();
    let (c, rr) = (m(&out_str(&r[0])), m(&out_str(&r[1])));
    // X = R\C solves A*X = b: x = [-4; 9/2]
    assert_eq!(show(&format!("simplify({rr}\\{c})")), "-4; 9/2");
}

#[test]
fn qr_rank_deficient() {
    let o = call("qr", "[1, 1; 1, 1]", &[], 2);
    assert!(zero(&format!("{}*{} - [1, 1; 1, 1]", m(&o[0]), m(&o[1]))));
    assert!(o[1].ends_with("0, 0"), "{}", o[1]);
}

#[test]
fn qr_sympy_classic() {
    assert_eq!(
        call("qr", "[12, -51, 4; 6, 167, -68; -4, 24, -41]", &[], 1)[0],
        "14, 21, -14; 0, 175, -70; 0, 0, 35"
    );
}

#[test]
fn qr_complex_unitary() {
    // Q'*Q = I with conj of radicals is not simplified by the engine; Q*R = A and R upper
    let o = call("qr", "[1, 1i; 1i, 2]", &[], 2);
    let q = m(&o[0]);
    assert!(zero(&format!("{q}*{} - [1, 1i; 1i, 2]", m(&o[1]))));
    assert!(o[1].contains("; 0, "), "{}", o[1]);
    assert!(!o[1].contains("conj"), "{}", o[1]);
}

// ---------------------------------------------------------------- chol

#[test]
fn chol_doc_hilb3() {
    assert_eq!(
        call("chol", HILB3, &[], 1)[0],
        "1, 1/2, 1/3; 0, 3^(1/2)/6, 3^(1/2)/6; 0, 0, 5^(1/2)/30"
    );
}

#[test]
fn chol_doc_pascal_lower() {
    assert_eq!(
        call("chol", PASCAL3, &["lower"], 1)[0],
        "1, 0, 0; 1, 1, 0; 1, 2, 1"
    );
}

#[test]
fn chol_doc_not_positive_definite() {
    assert_eq!(
        err("chol", "[1, 1, 1; 1, 2, 3; 1, 3, 5]", &[], 1),
        "error: Cannot prove that input matrix is Hermitian positive definite."
    );
}

#[test]
fn chol_doc_flag_output() {
    let o = call("chol", "[1, 1, 1; 1, 2, 3; 1, 3, 5]", &[], 2);
    assert_eq!(
        o,
        vec![
            "Empty sym: 0-by-0".to_string(),
            "double [1, 1] [1.0]".to_string()
        ]
    );
}

#[test]
fn chol_doc_invhilb_tps() {
    let o = call("chol", INVHILB3, &[], 3);
    assert_eq!(o[0], "3, -12, 10; 0, 4*3^(1/2), -5*3^(1/2); 0, 0, 5^(1/2)");
    assert_eq!(o[1], "double [1, 1] [0.0]");
    assert_eq!(
        o[2],
        "double [3, 3] [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]"
    );
}

#[test]
fn chol_doc_nocheck() {
    assert_eq!(
        call("chol", "[a, 0; 0, a]", &["nocheck"], 1)[0],
        "a^(1/2), 0; 0, a^(1/2)"
    );
}

#[test]
fn chol_doc_nocheck_real() {
    assert_eq!(
        call("chol", "[a, b; b, a]", &["nocheck", "real"], 1)[0],
        "a^(1/2), b/a^(1/2); 0, ((a^2 - b^2)/a)^(1/2)"
    );
}

#[test]
fn chol_identity() {
    let a = "[4, 12, -16; 12, 37, -43; -16, -43, 98]";
    let o = call("chol", a, &[], 1);
    assert_eq!(o[0], "2, 6, -8; 0, 1, 5; 0, 0, 3");
    assert!(zero(&format!("{}'*{} - {a}", m(&o[0]), m(&o[0]))));
}

#[test]
fn chol_identity_radicals() {
    let a = "[2, -1, 0; -1, 2, -1; 0, -1, 2]";
    let t = m(&call("chol", a, &[], 1)[0]);
    assert!(zero(&format!("{t}'*{t} - {a}")));
}

#[test]
fn chol_not_hermitian() {
    assert!(err("chol", "[1, 2; 3, 4]", &[], 1).contains("Hermitian positive definite"));
}

#[test]
fn chol_symbolic_needs_assumption() {
    assert!(err("chol", "[a, 0; 0, a]", &[], 1).contains("Hermitian positive definite"));
}

#[test]
fn chol_positive_assumption() {
    let mut ctx = Context::default();
    let cond = eval_str("a > 0", &mut ctx).unwrap();
    matsym::assume::assume(&cond.data[0], false, &mut ctx).unwrap();
    let o = call_in(&mut ctx, "chol", "[a, 0; 0, a]", &[], 1);
    assert_eq!(o[0], "a^(1/2), 0; 0, a^(1/2)");
}

#[test]
fn chol_vector_option() {
    let o = call("chol", INVHILB3, &["vector"], 3);
    assert_eq!(o[2], "double [1, 3] [1.0, 2.0, 3.0]");
}

#[test]
fn chol_nonsquare() {
    assert_eq!(
        err("chol", "[1, 2, 3]", &[], 1),
        "error: Matrix must be square."
    );
}

#[test]
fn chol_complex_hermitian() {
    // SymPy cholesky(hermitian=True): L = [2^(1/2), 0; -1i/2^(1/2), 6^(1/2)/2], T = L'
    let a = "[2, 1i; -1i, 2]";
    let t = call("chol", a, &[], 1);
    assert_eq!(t[0], "2^(1/2), (2^(1/2)*1i)/2; 0, 6^(1/2)/2");
    let th = "[2^(1/2), 0; -(2^(1/2)*1i)/2, 6^(1/2)/2]";
    assert!(zero(&format!("{th}*{} - {a}", m(&t[0]))));
}

// ---------------------------------------------------------------- expm

#[test]
fn expm_doc_rotation() {
    assert_eq!(
        call("expm", "[0, x; -x, 0]", &[], 1)[0],
        "cos(x), sin(x); -sin(x), cos(x)"
    );
}

#[test]
fn expm_nilpotent() {
    assert_eq!(
        call("expm", "[0, 1, 0; 0, 0, 1; 0, 0, 0]", &[], 1)[0],
        "1, 1, 1/2; 0, 1, 1; 0, 0, 1"
    );
}

#[test]
fn expm_jordan_block() {
    assert_eq!(
        call("expm", "[2, 1, 0; 0, 2, 1; 0, 0, 2]", &[], 1)[0],
        "exp(2), exp(2), exp(2)/2; 0, exp(2), exp(2); 0, 0, exp(2)"
    );
}

#[test]
fn expm_state_space() {
    assert_eq!(
        call("expm", "[0, 1; -2, -3]*t", &[], 1)[0],
        "2*exp(-t) - exp(-2*t), exp(-t) - exp(-2*t); 2*exp(-2*t) - 2*exp(-t), 2*exp(-2*t) - exp(-t)"
    );
}

#[test]
fn expm_scalar() {
    assert_eq!(call("expm", "x", &[], 1)[0], "exp(x)");
}

#[test]
fn expm_nonsquare() {
    assert_eq!(
        err("expm", "[1, 2, 3]", &[], 1),
        "error: Matrix must be square."
    );
}

#[test]
fn expm_symbolic_jordan() {
    assert_eq!(
        call("expm", "[x, 1; 0, x]", &[], 1)[0],
        "exp(x), exp(x); 0, exp(x)"
    );
}

#[test]
fn expm_inverse_identity() {
    // expm(2*A) = expm(A)^2
    let e1 = m(&call("expm", "[0, 1; -2, -3]*t", &[], 1)[0]);
    let e2 = m(&call("expm", "[0, 1; -2, -3]*2*t", &[], 1)[0]);
    assert!(zero(&format!("expand({e1}*{e1} - {e2})")));
}

#[test]
fn expm_derivative_identity() {
    // d/dt expm(A*t) = A*expm(A*t)
    let e = m(&call("expm", "[0, 1; -2, -3]*t", &[], 1)[0]);
    assert!(zero(&format!("diff({e}, t) - [0, 1; -2, -3]*{e}")));
}

#[test]
fn expm_zero() {
    assert_eq!(call("expm", "[0, 0; 0, 0]", &[], 1)[0], "1, 0; 0, 1");
}

// review must-fix (rev1 F-confirmed 1-5)

#[test]
fn eig_unpaired_square_root_kept() {
    // sqrt(-x^2) -> x*1i is only safe for a +- pair; alone it is wrong for x < 0
    let v = call("eig", "[(-x^2)^(1/2), 0; 0, 1]", &[], 1)[0].clone();
    assert!(!v.contains("x*1i"), "{v}");
}

#[test]
fn eig_vpa_tiny_value_not_rounded_to_zero() {
    let v = call("eig", "vpa(10^(-100))", &[], 1)[0].clone();
    assert!(v.contains("e-100"), "{v}");
}

#[test]
fn eig_vpa_repeated_root_has_multiplicity() {
    let v = call("eig", "vpa([1, 1; 0, 1])", &[], 1)[0].clone();
    assert_eq!(v, "1.0; 1.0");
    let e = call("expm", "vpa([1, 1; 0, 1])", &[], 1)[0].clone();
    // mpmath.expm([[1, 1], [0, 1]]) at 32 digits:
    let ev = "2.7182818284590452353602874713527";
    assert_eq!(e, format!("{ev}, {ev}; 0.0, {ev}"));
}

#[test]
fn expm_vpa_returns_decimals() {
    // expm(vpa([0, 1; -1, 0])) = [cos(1), sin(1); -sin(1), cos(1)] at 32 digits
    let e = call("expm", "vpa([0, 1; -1, 0])", &[], 1)[0].clone();
    assert!(!e.contains('/'), "expected vpa decimals, got {e}");
    let c1 = show("vpa(cos(1))");
    let s1 = show("vpa(sin(1))");
    assert_eq!(e, format!("{c1}, {s1}; -{s1}, {c1}"));
}

/// Residual max|A*V - V*D| in f64 from exact rational numbers at `digits` (checked via high-prec vpa).
fn check_vpa_eig(mat: &str, digits: u32, want_eigs: &[&str]) {
    let mut ctx = Context {
        digits,
        ..Context::default()
    };
    let a_arg = sym(&mut ctx, &format!("vpa({mat}, {digits})"));
    let Arg::Sym(a) = &a_arg else {
        unreachable!();
    };
    let o = funcs::call("eig", std::slice::from_ref(&a_arg), 3, &mut ctx)
        .unwrap()
        .unwrap();
    let (Arg::Sym(v), Arg::Sym(d)) = (&o[0], &o[1]) else {
        panic!("expected sym V, D");
    };
    let n = a.rows();
    assert_eq!(v.dims, vec![n, n], "V dims for {mat}");
    assert_eq!(d.dims, vec![n, n], "D dims for {mat}");
    // Check eigenvalues on diagonal of D match mpmath reference prefixes
    for (i, want) in want_eigs.iter().enumerate() {
        let diag_str = to_matlab(&d.data[i * n + i]);
        assert!(
            diag_str.starts_with(want),
            "{mat} D({i},{i}) = {diag_str}, want prefix {want}"
        );
    }
    // Every column of V is normalized to unit 2-norm
    for j in 0..n {
        let mut s = Expr::int(0);
        for i in 0..n {
            let x = &v.data[j * n + i];
            assert!(
                matches!(x.node(), Node::Num(num) if num.float == Some(digits)),
                "V({i},{j}) not vpa({digits}): {}",
                to_matlab(x)
            );
            let xconj = matsym::elem::conj_ctx(x, &ctx).unwrap();
            let term = matsym::try_mul(&xconj, x, &ctx.limits).unwrap();
            s = matsym::try_add(&s, &term, &ctx.limits).unwrap();
        }
        let nrm = matsym::float::vpa_expr(
            &matsym::try_sub(&s, &Expr::int(1), &ctx.limits).unwrap(),
            digits + 10,
            &ctx,
        )
        .unwrap();
        let (re, im) = matsym::convert::to_complex(&nrm, &ctx.limits).unwrap();
        let err = re.hypot(im);
        let tol = 10f64.powi(-(digits as i32) + 5);
        assert!(err < tol, "{mat} col {j} norm^2 - 1 = {err:e} >= {tol:e}");
    }
    // Check residual norm_fro(A*V - V*D) < 10^(-digits + 5)
    let mut res_sq = 0.0f64;
    for i in 0..n {
        for j in 0..n {
            let mut av = Expr::int(0);
            for k in 0..n {
                let prod =
                    matsym::try_mul(&a.data[k * n + i], &v.data[j * n + k], &ctx.limits).unwrap();
                av = matsym::try_add(&av, &prod, &ctx.limits).unwrap();
            }
            let vd = matsym::try_mul(&v.data[j * n + i], &d.data[j * n + j], &ctx.limits).unwrap();
            let diff = matsym::try_sub(&av, &vd, &ctx.limits).unwrap();
            let diff_v = matsym::float::vpa_expr(&diff, digits + 10, &ctx).unwrap();
            let (re, im) = matsym::convert::to_complex(&diff_v, &ctx.limits).unwrap();
            res_sq += re * re + im * im;
        }
    }
    let res = res_sq.sqrt();
    let tol = 10f64.powi(-(digits as i32) + 5);
    assert!(res < tol, "{mat} residual {res:e} >= {tol:e}");
}

#[test]
fn eig_vpa_vectors_symmetric() {
    // mpmath.eig([[2, 1, 0], [1, 3, 1], [0, 1, 4]]) (desc real order)
    check_vpa_eig(
        "[2, 1, 0; 1, 3, 1; 0, 1, 4]",
        32,
        &[
            "4.73205080756887729352744634150",
            "3.0",
            "1.26794919243112270647255365849",
        ],
    );
    check_vpa_eig(
        "[2, 1, 0; 1, 3, 1; 0, 1, 4]",
        50,
        &[
            "4.7320508075688772935274463415058723",
            "3.0",
            "1.2679491924311227064725536584941276",
        ],
    );
}

#[test]
fn eig_vpa_vectors_nonsym_real() {
    // mpmath.eig([[1, 2, 3], [0, 4, 5], [1, 0, 6]])
    check_vpa_eig(
        "[1, 2, 3; 0, 4, 5; 1, 0, 6]",
        32,
        &[
            "7.04096459487746442458195875633",
            "2.87053871919756003665313261441",
            "1.08849668592497553876490862925",
        ],
    );
}

#[test]
fn eig_vpa_vectors_complex_eigenvalues() {
    // mpmath.eig([[1, -2, 1], [2, 1, 0], [0, 1, 3]]) (real first, then complex pair)
    check_vpa_eig(
        "[1, -2, 1; 2, 1, 0; 0, 1, 3]",
        32,
        &[
            "3.22360330419398114760793952596",
            "0.888198347903009426196030237019",
            "0.888198347903009426196030237019",
        ],
    );
}

#[test]
fn eig_vpa_vectors_defective_and_repeated() {
    // Defective Jordan block: 1 eigenvector, p = [1]
    let o = call("eig", "vpa([1, 1; 0, 1])", &[], 3);
    assert_eq!(o[0], "1.0; 0.0");
    assert_eq!(o[1], "1.0, 0.0; 0.0, 1.0");
    assert_eq!(o[2], "double [1, 1] [1.0]");
    // Repeated full eigenspace: 2 orthonormal eigenvectors
    let o = call("eig", "vpa([3, 0; 0, 3])", &[], 3);
    assert_eq!(o[0], "1.0, 0.0; 0.0, 1.0");
    assert_eq!(o[1], "3.0, 0.0; 0.0, 3.0");
    assert_eq!(o[2], "double [1, 2] [1.0, 2.0]");
}

#[test]
fn qr_vpa_permutation_refused() {
    let s = err("qr", "vpa([1, 2; 3, 4])", &[], 3);
    assert!(
        s.starts_with("error: [Q, R, P] = qr(A) with column pivoting"),
        "{s}"
    );
}

#[test]
fn f1_m8_eig_root_object_eigenvectors() {
    // Companion matrix [0 1 0; 0 0 1; 2 0 0]: charpoly z^3 - 2, SymPy eigenvects [r/2; r^2/2; 1].
    let mut ctx = Context::default();
    let a1 = eval_str("[0, 1, 0; 0, 0, 1; 2, 0, 0]", &mut ctx).unwrap();
    let out1 = funcs::call("eig", &[Arg::Sym(a1.clone())], 2, &mut ctx)
        .unwrap()
        .unwrap();
    let (Arg::Sym(v1), Arg::Sym(d1)) = (&out1[0], &out1[1]) else {
        panic!("expected sym matrices");
    };
    assert_eq!(v1.dims, vec![3, 3]);
    assert_eq!(d1.dims, vec![3, 3]);
    // Verify A*V = V*D numerically via vpa at 20 digits and match SymPy's [r/2; r^2/2; 1]
    let av = funcs::call("mtimes", &[Arg::Sym(a1), Arg::Sym(v1.clone())], 1, &mut ctx)
        .unwrap()
        .unwrap();
    let vd = funcs::call(
        "mtimes",
        &[Arg::Sym(v1.clone()), Arg::Sym(d1.clone())],
        1,
        &mut ctx,
    )
    .unwrap()
    .unwrap();
    let diff1 = funcs::call("minus", &[av[0].clone(), vd[0].clone()], 1, &mut ctx)
        .unwrap()
        .unwrap();
    let num1 = funcs::call(
        "vpa",
        &[diff1[0].clone(), Arg::scalar_f64(20.0)],
        1,
        &mut ctx,
    )
    .unwrap()
    .unwrap();
    let Arg::Sym(res1) = &num1[0] else { panic!() };
    for e in res1.data.iter() {
        let (re, im) = matsym::convert::to_complex(e, &ctx.limits).unwrap();
        assert!(re.hypot(im) < 1e-14, "companion A*V - V*D = ({re}, {im})");
    }
    // Check ratios v[0]/v[2] == r/2 and v[1]/v[2] == r^2/2
    for col in 0..3 {
        let r = &d1.data[col * 3 + col];
        let v0 = &v1.data[col * 3];
        let v1e = &v1.data[col * 3 + 1];
        let v2 = &v1.data[col * 3 + 2];
        let (rr, ri) = matsym::convert::to_complex(
            &matsym::float::vpa_expr(
                &matsym::expr::try_sub(
                    &matsym::expr::try_div(v0, v2, &ctx.limits).unwrap(),
                    &matsym::expr::try_div(r, &matsym::Expr::int(2), &ctx.limits).unwrap(),
                    &ctx.limits,
                )
                .unwrap(),
                20,
                &ctx,
            )
            .unwrap(),
            &ctx.limits,
        )
        .unwrap();
        assert!(rr.hypot(ri) < 1e-14, "col {col} v0/v2 mismatch");
        let r2 = matsym::expr::try_mul(r, r, &ctx.limits).unwrap();
        let (rr2, ri2) = matsym::convert::to_complex(
            &matsym::float::vpa_expr(
                &matsym::expr::try_sub(
                    &matsym::expr::try_div(v1e, v2, &ctx.limits).unwrap(),
                    &matsym::expr::try_div(&r2, &matsym::Expr::int(2), &ctx.limits).unwrap(),
                    &ctx.limits,
                )
                .unwrap(),
                20,
                &ctx,
            )
            .unwrap(),
            &ctx.limits,
        )
        .unwrap();
        assert!(rr2.hypot(ri2) < 1e-14, "col {col} v1/v2 mismatch");
    }

    // hilb(3): irreducible cubic charpoly; verify A*V = V*D and nonzero columns
    let h3 = eval_str("[1, 1/2, 1/3; 1/2, 1/3, 1/4; 1/3, 1/4, 1/5]", &mut ctx).unwrap();
    let out2 = funcs::call("eig", &[Arg::Sym(h3.clone())], 2, &mut ctx)
        .unwrap()
        .unwrap();
    let (Arg::Sym(v2), Arg::Sym(d2)) = (&out2[0], &out2[1]) else {
        panic!("expected sym matrices");
    };
    assert_eq!(v2.dims, vec![3, 3]);
    assert_eq!(d2.dims, vec![3, 3]);
    let hv = funcs::call("mtimes", &[Arg::Sym(h3), Arg::Sym(v2.clone())], 1, &mut ctx)
        .unwrap()
        .unwrap();
    let vd2 = funcs::call(
        "mtimes",
        &[Arg::Sym(v2.clone()), Arg::Sym(d2.clone())],
        1,
        &mut ctx,
    )
    .unwrap()
    .unwrap();
    let diff2 = funcs::call("minus", &[hv[0].clone(), vd2[0].clone()], 1, &mut ctx)
        .unwrap()
        .unwrap();
    let num2 = funcs::call(
        "vpa",
        &[diff2[0].clone(), Arg::scalar_f64(20.0)],
        1,
        &mut ctx,
    )
    .unwrap()
    .unwrap();
    let Arg::Sym(res2) = &num2[0] else { panic!() };
    for e in res2.data.iter() {
        let (re, im) = matsym::convert::to_complex(e, &ctx.limits).unwrap();
        assert!(re.hypot(im) < 1e-14, "hilb(3) A*V - V*D = ({re}, {im})");
    }
    // Verify columns are linearly independent (det(vpa(V)) != 0)
    let v2_vpa = funcs::call(
        "vpa",
        &[Arg::Sym(v2.clone()), Arg::scalar_f64(20.0)],
        1,
        &mut ctx,
    )
    .unwrap()
    .unwrap();
    let det_v = funcs::call("det", &v2_vpa, 1, &mut ctx).unwrap().unwrap();
    let Arg::Sym(det_arr) = &det_v[0] else {
        panic!()
    };
    let (dr, di) = matsym::convert::to_complex(&det_arr.data[0], &ctx.limits).unwrap();
    assert!(
        dr.hypot(di) > 1e-6,
        "hilb(3) V nearly singular: ({dr}, {di})"
    );
}

#[test]
fn f1_m9_eig_matrix_and_vector_options() {
    // eig(A, 'matrix') returns diagonal matrix D
    let o1 = call("eig", "[2, 1; 1, 2]", &["matrix"], 1);
    assert!(
        o1[0] == "1, 0; 0, 3" || o1[0] == "3, 0; 0, 1",
        "eig(A, 'matrix') = {}",
        o1[0]
    );
    // [V, D] = eig(A, 'vector') returns D as a column vector
    let o2 = call("eig", "[2, 1; 1, 2]", &["vector"], 2);
    assert!(
        o2[1] == "1; 3" || o2[1] == "3; 1",
        "[V, D] = eig(A, 'vector') D = {}",
        o2[1]
    );
}
