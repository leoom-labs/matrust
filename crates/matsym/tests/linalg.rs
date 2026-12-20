//! a1 stage 3: rank, rref ([R, p]), null, colspace, orth, adjoint, charpoly, pinv, norm, cond,
//! linsolve ([X, R]). Behaviour and shapes follow the MathWorks doc pages; expected values from
//! SymPy Matrix (rank, rref, nullspace, columnspace, adjugate, charpoly, pinv, norm,
//! condition_number), as checked for tests/cases/linalg.tsv by tool/refs/symbolic/check_cases.py.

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

fn text(s: &str) -> Arg {
    Arg::Text(s.to_string())
}

fn out_str(a: &Arg) -> String {
    match a {
        Arg::Sym(s) => plain(s),
        Arg::Double { dims, re, .. } => format!("double {dims:?} {re:?}"),
        other => format!("{other:?}"),
    }
}

/// `name(args...)` with `nargout` outputs, each rendered.
fn call(ctx: &mut Context, name: &str, args: &[Arg], nargout: usize) -> Vec<String> {
    match funcs::call(name, args, nargout, ctx) {
        Some(Ok(v)) => v.iter().map(out_str).collect(),
        Some(Err(e)) => vec![format!("error: {e}")],
        None => vec!["error: unknown".to_string()],
    }
}

const MAGIC4: &str = "[16, 2, 3, 13; 5, 11, 10, 8; 9, 7, 6, 12; 4, 14, 15, 1]";
const INV_MAGIC3: &str = "inv([8, 1, 6; 3, 5, 7; 4, 9, 2])";

macro_rules! case {
    ($name:ident, $input:expr, $expected:expr) => {
        #[test]
        fn $name() {
            assert_eq!(show(&$input), $expected, "{}", $input);
        }
    };
}

// ---- rank (SymPy Matrix.rank)
case!(rank_params_generic, "rank([a, b; c, d])", "2");
case!(rank_magic4, format!("rank({MAGIC4})"), "3");
case!(rank_ones, "rank([1, 1; 1, 1])", "1");
case!(rank_dependent_symbolic, "rank([x, x^2; 1, x])", "1");
case!(rank_fractions, "rank([1/2, 1/3; 1/4, 1/5])", "2");
case!(rank_tall, "rank([1, 2; 2, 4; 3, 6])", "1");
case!(rank_zero_matrix, "rank([0, 0; 0, 0])", "0");
case!(rank_scalar_symbol, "rank(x)", "1");
case!(rank_zero_scalar, "rank(sym(0))", "0");
// sin(x)^2 + cos(x)^2 - 1 is zero only through simplify: the probe-then-simplify zero test
case!(
    rank_trig_identity,
    "rank([sin(x)^2 + cos(x)^2, 1; 1, 1])",
    "1"
);

// ---- rref
case!(
    rref_magic4_doc,
    format!("rref({MAGIC4})"),
    "1, 0, 0, 1; 0, 1, 0, 3; 0, 0, 1, -3; 0, 0, 0, 0"
);
case!(
    rref_symbolic_doc,
    "rref([a, b, c; b, c, a; a + b, b + c, c + a])",
    "1, 0, (c^2 - a*b)/(a*c - b^2); 0, 1, (a^2 - b*c)/(a*c - b^2); 0, 0, 0"
);
case!(
    rref_rank2,
    "rref([1, 2, 3; 4, 5, 6; 7, 8, 9])",
    "1, 0, -1; 0, 1, 2; 0, 0, 0"
);
case!(rref_fractions, "rref([1/2, 1/3; 1/4, 1/5])", "1, 0; 0, 1");
case!(
    rref_skips_column,
    "rref([1, 2, 1, 3; 2, 4, 0, 2; 1, 2, 3, 7])",
    "1, 2, 0, 1; 0, 0, 1, 2; 0, 0, 0, 0"
);
case!(
    rref_row_swap,
    "rref([0, 0, 1; 0, 1, 0])",
    "0, 1, 0; 0, 0, 1"
);
case!(rref_row_vector, "rref([2, 4, x])", "1, 2, x/2");
case!(rref_zero, "rref([0, 0; 0, 0])", "0, 0; 0, 0");

#[test]
fn rref_second_output_pivots() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[1, 2, 1, 3; 2, 4, 0, 2; 1, 2, 3, 7]");
    let out = call(&mut ctx, "rref", &[a], 2);
    assert_eq!(out[0], "1, 2, 0, 1; 0, 0, 1, 2; 0, 0, 0, 0");
    assert_eq!(out[1], "double [1, 2] [1.0, 3.0]");
}

#[test]
fn rref_empty() {
    let mut ctx = Context::default();
    let a = Arg::Sym(SymArray::empty(0, 3));
    assert_eq!(call(&mut ctx, "rref", &[a], 1), vec!["Empty sym: 0-by-3"]);
}

// ---- null (SymPy nullspace: free column entry 1)
case!(null_magic4_doc, format!("null({MAGIC4})"), "-1; -3; 3; 1");
case!(null_rank2, "null([1, 2, 3; 4, 5, 6; 7, 8, 9])", "1; -2; 1");
case!(
    null_two_vectors,
    "null([1, 2, 1, 3; 2, 4, 0, 2])",
    "-2, -1; 1, 0; 0, -2; 0, 1"
);
case!(null_params, "null([a, b; 2*a, 2*b])", "-b/a; 1");
case!(null_full_rank, "null([1, 0; 0, 1])", "Empty sym: 1-by-0");
case!(null_zero_matrix, "null([0, 0])", "1, 0; 0, 1");
case!(null_powers, "null([1, x, x^2])", "-x, -x^2; 1, 0; 0, 1");

// ---- colspace (doc basis: nonzero rows of rref(A.'))
case!(
    colspace_magic4_doc,
    format!("colspace({MAGIC4})"),
    "1, 0, 0; 0, 1, 0; 0, 0, 1; 1, 3, -3"
);
case!(
    colspace_tall_doc,
    "colspace([2, 0; 3, 4; 0, 5])",
    "1, 0; 0, 1; -15/8, 5/4"
);
case!(colspace_params, "colspace([a, 2*a; b, 2*b])", "1; b/a");
case!(colspace_zero, "colspace([0, 0; 0, 0])", "Empty sym: 2-by-0");

// ---- orth
case!(
    orth_doc_symbolic,
    "orth([2, -3, -1; 1, 1, -1; 0, 1, -1])",
    "(2*5^(1/2))/5, -6^(1/2)/6, -30^(1/2)/30; 5^(1/2)/5, 6^(1/2)/3, 30^(1/2)/15; 0, 6^(1/2)/6, -30^(1/2)/6"
);
case!(orth_drops_dependent, "orth([3, 6; 4, 8])", "3/5; 4/5");

#[test]
fn orth_skipnormalization_doc() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[a, 1; 1, a]");
    let out = call(&mut ctx, "orth", &[a, text("skipnormalization")], 1);
    // doc: [a, -(a^2 - 1)/(a*conj(a) + 1)]; [1, -(conj(a) - a^2*conj(a))/(a*conj(a) + 1)]
    let mut c2 = Context::default();
    let want = eval_str(
        "[a, -(a^2 - 1)/(a*conj(a) + 1); 1, -(conj(a) - a^2*conj(a))/(a*conj(a) + 1)]",
        &mut c2,
    )
    .unwrap();
    let got = eval_str(&format!("[{}]", out[0]), &mut c2).unwrap();
    for (g, w) in got.data.iter().zip(want.data.iter()) {
        let d = matsym::poly::simplify_fraction(&sub(g, w), true, &c2).unwrap();
        assert!(d.is_zero(), "{} vs {}", to_matlab(g), to_matlab(w));
    }
}

#[test]
fn orth_real_skipnormalization_doc() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[a, 1; 1, a]");
    let out = call(
        &mut ctx,
        "orth",
        &[a, text("skipnormalization"), text("real")],
        1,
    );
    // doc: [a, -(a^2 - 1)/(a^2 + 1)]; [1, (a*(a^2 - 1))/(a^2 + 1)] (same value)
    assert_eq!(out[0], "a, (1 - a^2)/(a^2 + 1); 1, (a*(a^2 - 1))/(a^2 + 1)");
}

#[test]
fn orth_bad_option() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[1, 0; 0, 1]");
    let out = call(&mut ctx, "orth", &[a, text("fast")], 1);
    assert!(out[0].starts_with("error: Options must be"), "{out:?}");
}

// ---- adjoint (SymPy adjugate)
case!(
    adjoint_doc,
    "adjoint([x, y, z; 2, 1, 0; 1, 0, 2])",
    "2, -2*y, -z; -4, 2*x - z, 2*z; -1, y, x - 2*y"
);
case!(adjoint_2x2, "adjoint([a, b; c, d])", "d, -b; -c, a");
case!(
    adjoint_singular,
    "adjoint([1, 2, 3; 4, 5, 6; 7, 8, 9])",
    "-3, 6, -3; 6, -12, 6; -3, 6, -3"
);
case!(
    adjoint_fractions,
    "adjoint([1/2, 1/3; 1/4, 1/5])",
    "1/5, -1/3; -1/4, 1/2"
);
case!(adjoint_scalar, "adjoint(x)", "1");
case!(
    adjoint_non_square,
    "adjoint([1, 2])",
    "error: Matrix must be square."
);

// ---- charpoly (SymPy charpoly)
case!(
    charpoly_doc_coeffs,
    "charpoly([1, 1, 0; 0, 1, 0; 0, 0, 1])",
    "1, -3, 3, -1"
);
case!(
    charpoly_doc_poly,
    "charpoly([1, 1, 0; 0, 1, 0; 0, 0, 1], x)",
    "x^3 - 3*x^2 + 3*x - 1"
);
case!(
    charpoly_params,
    "charpoly([a, b; c, d])",
    "1, - a - d, a*d - b*c"
);
case!(
    charpoly_3x3,
    "charpoly([1, 2, 3; 4, 5, 6; 7, 8, 10], x)",
    "x^3 - 16*x^2 - 12*x + 3"
);
case!(
    charpoly_fractions,
    "charpoly([1/2, 1/3; 1/4, 1/5])",
    "1, -7/10, 1/60"
);
case!(
    charpoly_companion,
    "charpoly([0, 1, 0, 0, 0; 0, 0, 1, 0, 0; 0, 0, 0, 1, 0; 0, 0, 0, 0, 1; a, b, c, d, e], t)",
    "t^5 - e*t^4 - d*t^3 - c*t^2 - b*t - a"
);
// Berkowitz needs no pivot: a zero (0,0) entry is fine
case!(charpoly_zero_corner, "charpoly([0, 1; 1, 0])", "1, 0, -1");
case!(charpoly_scalar, "charpoly(7)", "1, -7");
case!(
    charpoly_non_square,
    "charpoly([1, 2, 3])",
    "error: Matrix must be square."
);

// ---- pinv (SymPy pinv)
case!(
    pinv_doc_complex,
    "pinv([1, 1i, 3; 1, 3, 2])",
    "7/96 + 1i/32, 1/24 - 1i/32; -7/32 - 5i/96, 5/16 + 7i/96; 7/24 + 1i/16, 1/96 - 3i/32"
);
case!(pinv_square, "pinv([1, 2; 3, 4])", "-2, 1; 3/2, -1/2");
case!(pinv_rank1, "pinv([1, 2; 2, 4])", "1/25, 2/25; 2/25, 4/25");
case!(
    pinv_wide,
    "pinv([1, 2, 3; 4, 5, 6])",
    "-17/18, 4/9; -1/9, 1/9; 13/18, -2/9"
);
case!(pinv_column, "pinv([1; 2; 3])", "1/14, 1/7, 3/14");
case!(pinv_zero, "pinv([0, 0, 0; 0, 0, 0])", "0, 0; 0, 0; 0, 0");

#[test]
fn pinv_doc_real_param() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "a");
    call(&mut ctx, "assume", &[a, text("real")], 0);
    let m = sym(&mut ctx, "[1, a; -a, 1]");
    let out = call(&mut ctx, "pinv", &[m], 1);
    assert_eq!(
        out[0],
        "1/(a^2 + 1), -a/(a^2 + 1); a/(a^2 + 1), 1/(a^2 + 1)"
    );
}

// ---- norm (SymPy Matrix.norm)
case!(
    norm_doc_vector,
    "norm([x, y, z])",
    "(abs(x)^2 + abs(y)^2 + abs(z)^2)^(1/2)"
);
case!(
    norm_doc_matrix_2,
    format!("norm({INV_MAGIC3})"),
    "3^(1/2)/6"
);
case!(norm_doc_matrix_1, format!("norm({INV_MAGIC3}, 1)"), "16/45");
case!(
    norm_doc_matrix_inf,
    format!("norm({INV_MAGIC3}, Inf)"),
    "16/45"
);
case!(
    norm_doc_vector_1,
    "norm([Vx; Vy; Vz], 1)",
    "abs(Vx) + abs(Vy) + abs(Vz)"
);
case!(
    norm_doc_vector_3,
    "norm([Vx; Vy; Vz], 3)",
    "(abs(Vx)^3 + abs(Vy)^3 + abs(Vz)^3)^(1/3)"
);
case!(
    norm_doc_vector_inf,
    "norm([Vx; Vy; Vz], Inf)",
    "max(abs(Vx), abs(Vy), abs(Vz))"
);
case!(
    norm_doc_vector_neg_inf,
    "norm([Vx; Vy; Vz], -Inf)",
    "min(abs(Vx), abs(Vy), abs(Vz))"
);
case!(
    norm_matrix_2_radical,
    "norm([1, 2; 3, 4])",
    "(221^(1/2) + 15)^(1/2)"
);
case!(norm_pythagoras, "norm([3; 4])", "5");
case!(norm_symmetric, "norm([1, 2; 2, 1])", "3");
case!(
    norm_matrix_bad_p,
    "norm([1, 2; 3, 4], 3)",
    "error: The only matrix norms available are 1, 2, Inf, and 'fro'."
);
case!(norm_empty, "norm([])", "0");

#[test]
fn norm_doc_fro() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, INV_MAGIC3);
    // doc normf; SymPy Matrix.norm('fro') = sqrt(3519)/180
    assert_eq!(
        call(&mut ctx, "norm", &[a, text("fro")], 1),
        vec!["391^(1/2)/60"]
    );
}

#[test]
fn norm_bad_text() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[1, 2]");
    let out = call(&mut ctx, "norm", &[a, text("max")], 1);
    assert!(out[0].starts_with("error: Second argument"), "{out:?}");
}

#[test]
fn norm_real_assumption_doc() {
    let mut ctx = Context::default();
    let xy = sym(&mut ctx, "[x, y]");
    call(&mut ctx, "assume", &[xy.clone(), text("real")], 0);

    let Some(Ok(v)) = funcs::call("norm", &[xy], 1, &mut ctx) else {
        panic!("norm");
    };

    let out = call(&mut ctx, "simplify", &v, 1);
    // doc after assume(real) + simplify: (x^2 + y^2)^(1/2). Our simplify keeps abs(x)^2 for
    // real x (simplify leftover, see the a1 report); the value is the same.
    assert_eq!(out[0], "(abs(x)^2 + abs(y)^2)^(1/2)");
}

// ---- cond
case!(cond_one, "cond([1, 2; 3, 4], 1)", "21");
case!(cond_inf, "cond([1, 2; 3, 4], Inf)", "21");
case!(cond_diag, "cond([2, 0; 0, 3])", "3/2");
case!(cond_singular, "cond([1, 2; 2, 4])", "Inf");
case!(cond_fractions, "cond([1/2, 1/3; 1/4, 1/5], 1)", "75/2");

#[test]
fn cond_two_value() {
    // SymPy condition_number: (15 + sqrt(221))/2 = 14.933...
    let mut ctx = Context::default();
    let c = eval_str("cond([1, 2; 3, 4])", &mut ctx).unwrap();
    let v = matsym::convert::to_complex(&c.data[0], &ctx.limits).unwrap();
    assert!((v.0 - (15.0 + 221f64.sqrt()) / 2.0).abs() < 1e-12, "{v:?}");
}

#[test]
fn cond_fro() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[2, 0; 0, 3]");
    // norm(A, 'fro') * norm(inv(A), 'fro') = sqrt(13) * sqrt(13)/6
    assert_eq!(call(&mut ctx, "cond", &[a, text("fro")], 1), vec!["13/6"]);
}

// ---- linsolve
case!(
    linsolve_doc_numeric,
    "linsolve([2, 1, 1; -1, 1, -1; 1, 2, 3], [2; 3; -10])",
    "3; 1; -5"
);
case!(
    linsolve_doc_params,
    "linsolve([a, 0, 0; 0, a, 0; 0, 0, 1], [x; y; z])",
    "x/a; y/a; z"
);
case!(
    linsolve_general_2x2,
    "linsolve([a, b; c, d], [x; y])",
    "(d*x - b*y)/(a*d - b*c); (a*y - c*x)/(a*d - b*c)"
);
case!(
    linsolve_overdetermined,
    "linsolve([1, 1; 1, -1; 2, 1], [2; 0; 3])",
    "1; 1"
);
case!(
    linsolve_multi_rhs,
    "linsolve([1, 2; 3, 4], [1, 0; 0, 1])",
    "-2, 1; 3/2, -1/2"
);
case!(
    linsolve_dims,
    "linsolve([1, 2; 3, 4], [1; 2; 3])",
    "error: Matrix dimensions must agree."
);

#[test]
fn linsolve_doc_rcond() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[a, 0, 0; 0, a, 0; 0, 0, 1]");
    let b = sym(&mut ctx, "[x; y; z]");
    let out = call(&mut ctx, "linsolve", &[a, b], 2);
    assert_eq!(out[0], "x/a; y/a; z");
    // doc: R = 1/(max(abs(a), 1)*max(1/abs(a), 1))
    assert_eq!(out[1], "1/(max(abs(a), 1)*max(1/abs(a), 1))");
    assert!(ctx.warnings.is_empty(), "{:?}", ctx.warnings);
}

#[test]
fn linsolve_doc_rank_deficient() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[a, 0, 1; 1, b, 0]");
    let b = sym(&mut ctx, "[x; y]");
    let out = call(&mut ctx, "linsolve", &[a, b], 2);
    assert_eq!(out[0], "x/a; (a*y - x)/(a*b); 0");
    assert_eq!(out[1], "2");
    assert_eq!(
        ctx.warnings,
        vec!["Solution is not unique because the system is rank-deficient."]
    );
}

#[test]
fn linsolve_square_singular_consistent() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[1, 2; 2, 4]");
    let b = sym(&mut ctx, "[1; 2]");
    let out = call(&mut ctx, "linsolve", &[a, b], 2);
    assert_eq!(out, vec!["1; 0", "0"]);
    assert_eq!(
        ctx.warnings,
        vec!["Solution is not unique because the system is rank-deficient."]
    );
}

#[test]
fn linsolve_inconsistent() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[1, 2; 2, 4]");
    let b = sym(&mut ctx, "[1; 3]");
    let out = call(&mut ctx, "linsolve", &[a, b], 1);
    assert_eq!(out, vec!["Inf; Inf"]);
    assert_eq!(
        ctx.warnings,
        vec!["Solution does not exist because the system is inconsistent."]
    );
}

#[test]
fn linsolve_rcond_numeric() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, "[1, 2; 3, 4]");
    let b = sym(&mut ctx, "[5; 6]");
    let out = call(&mut ctx, "linsolve", &[a, b], 2);
    assert_eq!(out, vec!["-4; 9/2", "1/21"]);
}

// ---- det / inv edge inputs (linsolve.rs)
case!(det_one_by_one, "det([x])", "x");
case!(inv_one_by_one, "inv([x])", "1/x");
case!(inv_singular, "inv([0, 0; 0, 0])", "Inf, Inf; Inf, Inf");
case!(inv_param, "inv([1, a; 0, 1])", "1, -a; 0, 1");
case!(det_singular_param, "det([a, a; b, b])", "0");

#[test]
fn det_inv_empty() {
    let mut ctx = Context::default();
    let e = Arg::Sym(SymArray::empty(0, 0));
    assert_eq!(
        call(&mut ctx, "det", std::slice::from_ref(&e), 1),
        vec!["1"]
    );
    assert_eq!(call(&mut ctx, "inv", &[e], 1), vec!["Empty sym: 0-by-0"]);
}

// ---- limits and cancellation
#[test]
fn rank_dimension_limit() {
    let mut ctx = Context::default();
    let big = Arg::Sym(SymArray::from_vec(vec![Expr::int(1); 49 * 49], &[49, 49]).unwrap());
    let out = call(&mut ctx, "rank", &[big], 1);
    assert!(out[0].contains("exceeds the limit"), "{out:?}");
}

#[test]
fn rref_cancelled() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, MAGIC4);
    ctx.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let out = call(&mut ctx, "rref", &[a], 1);
    assert_eq!(out, vec!["error: Operation terminated by user."]);
}

#[test]
fn null_times_matrix_is_zero() {
    let mut ctx = Context::default();
    let r = eval_str(
        "[1, x, 2; x, 1, 3; 1 + x, 1 + x, 5] * null([1, x, 2; x, 1, 3; 1 + x, 1 + x, 5])",
        &mut ctx,
    )
    .unwrap();
    for e in r.data.iter() {
        let s = matsym::poly::simplify_fraction(e, true, &ctx).unwrap();
        assert!(s.is_zero(), "{}", to_matlab(e));
    }
}

fn value(text: &str) -> f64 {
    let mut ctx = Context::default();
    let a = eval_str(text, &mut ctx).unwrap_or_else(|e| panic!("{text}: {e}"));
    // `double` evaluates root objects (r1)
    match funcs::call("double", &[Arg::Sym(a)], 1, &mut ctx) {
        Some(Ok(v)) => match &v[0] {
            Arg::Double { re, im, .. } => {
                assert!(im.as_ref().is_none_or(|i| i[0].abs() < 1e-9), "{text}");
                re[0]
            }
            other => panic!("{text}: {other:?}"),
        },
        other => panic!("{text}: {other:?}"),
    }
}

// irreducible cubic: the largest root object, `root(...)^(1/2)`
case!(
    norm_hilbert3_root_object,
    "norm([1, 1/2, 1/3; 1/2, 1/3, 1/4; 1/3, 1/4, 1/5])",
    "root(4665600*z^3 - 9323424*z^2 + 138537*z - 1, z, 3)^(1/2)"
);

#[test]
fn norm_hilbert3_cubic_roots() {
    // NumPy np.linalg.norm(hilbert(3), 2) (tool/refs/symbolic/linalg_refs.py)
    let v = value("norm([1, 1/2, 1/3; 1/2, 1/3, 1/4; 1/3, 1/4, 1/5])");
    assert!((v - 1.408318927123654).abs() < 1e-12, "{v}");
}

#[test]
fn cond_hilbert4_two_norm() {
    // NumPy np.linalg.cond(hilbert(4)) (tool/refs/symbolic/linalg_refs.py)
    let v = value(
        "cond([1, 1/2, 1/3, 1/4; 1/2, 1/3, 1/4, 1/5; 1/3, 1/4, 1/5, 1/6; 1/4, 1/5, 1/6, 1/7])",
    );
    assert!((v / 15513.73873892996 - 1.0).abs() < 1e-9, "{v}");
}

// 3x3 through solve on charpoly(A'*A): eigenvalues 1, 9, 25 (SymPy singular_values)
case!(
    norm_3x3_solve_path,
    "norm([2, 1, 0; 1, 2, 0; 0, 0, 5])",
    "5"
);

#[test]
fn norm_symbolic_2x2_closed_form() {
    // the 2x2 Gram closed form at a, b, c, d = 1, 2, 3, 4 is sqrt(15 + sqrt(221)) (SymPy)
    let v = value("subs(norm([a, b; c, d]), [a, b, c, d], [1, 2, 3, 4])");
    assert!((v - (15.0 + 221f64.sqrt()).sqrt()).abs() < 1e-12, "{v}");
}

#[test]
fn cond_doc_fro() {
    let mut ctx = Context::default();
    let a = sym(&mut ctx, INV_MAGIC3);
    // doc: condNf = (285^(1/2)*391^(1/2))/60 = 5.5636468855119361...
    let out = call(&mut ctx, "cond", &[a, text("fro")], 1);
    let v = value(&out[0]);
    assert!((v - 5.563_646_885_511_936).abs() < 1e-12, "{out:?}");
}

#[test]
fn cond_doc_hilbert3() {
    // doc: vpa(cond(hilb(sym(3)))) = 524.05677758606270799646154046059
    let v = value("cond([1, 1/2, 1/3; 1/2, 1/3, 1/4; 1/3, 1/4, 1/5])");
    assert!((v / 524.056_777_586_062_7 - 1.0).abs() < 1e-12, "{v}");
}

// ---- fix round 1

/// F1: symbolic `norm(v, Inf)` prints a 3-argument `max(...)`; `subs` must evaluate it.
#[test]
fn fix_f1_max_min_variadic() {
    let mut ctx = Context::default();
    assert_eq!(show("norm([x, y, z], Inf)"), "max(abs(x), abs(y), abs(z))");
    assert_eq!(
        show("subs(norm([x, y, z], Inf), [x, y, z], [1, 2, 3])"),
        "3"
    );
    assert_eq!(
        show("subs(norm([x, y, z], -Inf), [x, y, z], [1, -2, 3])"),
        "1"
    );
    assert_eq!(show("max(1, 5, 3)"), "5");
    assert_eq!(show("min(1/2, 1/3, 1, 2)"), "1/3");
    let one = sym(&mut ctx, "1");
    let v = sym(&mut ctx, "[1, 2]");
    let three = sym(&mut ctx, "3");
    let out = call(&mut ctx, "max", &[one, v, three], 1);
    assert!(out[0].contains("scalar arguments"), "{out:?}");
}

/// F2: rank is not capped at the det/inv dimension 12 (doc: rank(sym(hilb(15))) = 15).
#[test]
fn fix_f2_rank_hilb15() {
    let mut ctx = Context::default();
    let mut data = Vec::new();
    for j in 0..15i64 {
        for i in 0..15i64 {
            data.push(Expr::rational(1, i + j + 1));
        }
    }
    let h = Arg::Sym(SymArray::from_vec(data, &[15, 15]).unwrap());
    assert_eq!(
        call(&mut ctx, "rank", &[h], 1),
        vec!["double [1, 1] [15.0]"]
    );
}

/// F3: one-output linsolve does not compute R, so a limit hit inside cond does not fail it.
#[test]
fn fix_f3_linsolve_r_only_when_asked() {
    let mut found = false;
    for nodes in (20..4000).step_by(20) {
        let mut ctx = Context::default();
        ctx.limits.max_nodes = nodes;
        let a = sym(&mut Context::default(), "[a, b, c; d, e, f; g, h, k]");
        let b = sym(&mut Context::default(), "[x; y; z]");
        let one = call(&mut ctx, "linsolve", &[a.clone(), b.clone()], 1);
        if one[0].starts_with("error") {
            continue;
        }
        let mut ctx2 = Context::default();
        ctx2.limits.max_nodes = nodes;
        let two = call(&mut ctx2, "linsolve", &[a, b], 2);
        assert!(two[0].starts_with("error"), "{nodes}: {two:?}");
        found = true;
        break;
    }
    assert!(found);
}

/// F4: numeric p must be a positive real number (or -Inf).
#[test]
fn fix_f4_norm_p_range() {
    let msg = "error: Second argument must be 1, 2, Inf, -Inf, 'fro', or a positive number.";
    assert_eq!(show("norm([1, 2], 0)"), msg);
    assert_eq!(show("norm([1, 2], -1)"), msg);
    assert_eq!(show("norm([1, 2], 1i)"), msg);
    assert_eq!(show("norm([1, 2], 3)"), "9^(1/3)");
    assert_eq!(show("norm([1, 2], 1/2)"), "(2^(1/2) + 1)^2");
    assert_eq!(show("norm([1, -2], -Inf)"), "1");
}

#[test]
fn f1_s21_orth_qr_isotropic_real_errors() {
    let mut ctx = Context::default();
    let v = sym(&mut ctx, "[1; 1i]");
    let out = call(&mut ctx, "orth", &[v.clone(), text("real")], 1);
    assert!(out[0].starts_with("error:"), "expected error, got {out:?}");
    let m = sym(&mut ctx, "[1, 0; 1i, 1]");
    let out2 = call(&mut ctx, "qr", &[m, text("real")], 2);
    assert!(
        out2[0].starts_with("error:"),
        "expected error, got {out2:?}"
    );
}
