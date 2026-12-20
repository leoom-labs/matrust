//! Square `det` / `inv` / `\` / `/`. Every nonsingular solve is checked two ways:
//! `simplifyFraction(A*(A\B) - B)` is zero, and 3 rational points agree with
//! `numpy.linalg.solve` / `det` / `inv` (rel 1e-12) through `tool/ref-python.sh`.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::Ordering;

use matsym::array::{self, BinOp};
use matsym::funcs::{self, Arg};
use matsym::*;

fn show(text: &str) -> String {
    let mut ctx = Context::default();
    match eval_str(text, &mut ctx) {
        Ok(a) => array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

fn sym_call(name: &str, args: Vec<Arg>, ctx: &mut Context) -> Result<SymArray, SymError> {
    let v = funcs::call(name, &args, 1, ctx)
        .expect("registered")?
        .into_iter()
        .next()
        .expect("one output");
    match v {
        Arg::Sym(s) => Ok(s),
        other => panic!("expected sym, got {other:?}"),
    }
}

fn eval(text: &str, ctx: &mut Context) -> SymArray {
    eval_str(text, ctx).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn residual_zero(a: &SymArray, x: &SymArray, b: &SymArray) {
    let ctx = Context::default();
    let ax = array::mtimes(a, x, &ctx.limits, Some(&ctx.cancel)).expect("mtimes");
    let d = array::elementwise(BinOp::Minus, &ax, b, &ctx.limits, Some(&ctx.cancel)).expect("sub");
    for e in d.data.iter() {
        let s = poly::simplify_fraction(e, true, &ctx).expect("simplify");
        assert!(s.is_zero(), "residual {}", to_matlab(&s));
    }
}

fn symbol_names(mats: &[&SymArray]) -> Vec<String> {
    let mut names = Vec::new();
    for m in mats {
        for e in m.data.iter() {
            for s in assume::symbols(e) {
                let n = s.to_string();
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
    }
    names.sort();
    names
}

fn point(names: &[String], trial: u64) -> Vec<(Expr, Expr)> {
    names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            // A distinct value per symbol in each trial: prime numerators (an arithmetic
            // progression would make [a b c; d e f; g h k] singular), one denominator.
            const PRIMES: [u64; 16] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53];
            let num = PRIMES[i % PRIMES.len()] + trial + 59 * (i / PRIMES.len()) as u64;
            let den = trial + 2;
            (Expr::sym(n), Expr::rational(num as i64, den as i64))
        })
        .collect()
}

fn eval_f64(a: &SymArray, pairs: &[(Expr, Expr)]) -> Vec<Vec<f64>> {
    let r = a.rows();
    let mut ctx = Context::default();
    let mut out = vec![vec![0.0; a.cols()]; r];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            let e = subs::subs_map_ctx(&a.data[i + j * r], pairs, &mut ctx).expect("subs");
            let (re, im) = convert::to_complex(&e, &ctx.limits)
                .unwrap_or_else(|err| panic!("double {}: {err}", to_matlab(&e)));
            assert!(im.abs() < 1e-8, "imaginary {}", to_matlab(&e));
            *cell = re;
        }
    }
    out
}

fn py_mat(m: &[Vec<f64>]) -> String {
    let rows: Vec<String> = m
        .iter()
        .map(|r| {
            let xs: Vec<String> = r.iter().map(|v| format!("{v:.17e}")).collect();
            format!("[{}]", xs.join(","))
        })
        .collect();
    format!("[{}]", rows.join(","))
}

fn ref_python() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tool/ref-python.sh")
}

type NumMat = Vec<Vec<f64>>;
type NumTriple = (NumMat, NumMat, NumMat);

/// One `numpy.linalg` batch. Each line is `skip` or a relative error.
fn numpy_batch(kind: &str, triples: &[NumTriple]) -> Vec<String> {
    let mut body = String::from("cases = [\n");
    for (a, b, x) in triples {
        body.push_str(&format!(
            " ({}, {}, {}),\n",
            py_mat(a),
            py_mat(b),
            py_mat(x)
        ));
    }
    body.push_str("]\n");
    let code = format!(
        r#"
import numpy as np
inf = float("inf"); nan = float("nan")
{body}
def rel(s, y):
    return float(np.max(np.abs(s - y) / np.maximum(1.0, np.abs(s))))
for A, B, X in cases:
    A = np.array(A, dtype=float)
    B = np.array(B, dtype=float)
    X = np.array(X, dtype=float)
    try:
        if abs(np.linalg.det(A)) < 1e-8 or np.linalg.cond(A) > 1e8:
            print("skip")
            continue
        if {kind:?} == "solve":
            print(rel(np.linalg.solve(A, B), X))
        elif {kind:?} == "det":
            d = float(np.linalg.det(A))
            print(abs(d - float(np.squeeze(X))) / max(1.0, abs(d)))
        else:
            print(rel(np.linalg.inv(A), X))
    except np.linalg.LinAlgError:
        print("skip")
"#
    );
    let out = Command::new(ref_python())
        .arg("-c")
        .arg(&code)
        .output()
        .unwrap_or_else(|e| panic!("ref-python: {e}"));
    assert!(
        out.status.success(),
        "numpy failed\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("utf8")
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn numeric_ok(kind: &str, a: &SymArray, b: &SymArray, x: &SymArray) {
    // NumPy runs through tool/ref-python.sh (bash + the Linux dev box's conda env). The Windows gate has
    // neither, so there only the exact residual check (`residual_zero`) runs; Linux keeps both.
    if cfg!(windows) {
        return;
    }
    let names = symbol_names(&[a, b, x]);
    let mut triples = Vec::new();
    for trial in 0..8 {
        let pairs = point(&names, trial);
        triples.push((
            eval_f64(a, &pairs),
            eval_f64(b, &pairs),
            eval_f64(x, &pairs),
        ));
    }
    let lines = numpy_batch(kind, &triples);
    assert_eq!(lines.len(), triples.len(), "{lines:?}");
    let mut hits = 0;
    for (i, line) in lines.iter().enumerate() {
        if line == "skip" {
            continue;
        }
        let err: f64 = line
            .parse()
            .unwrap_or_else(|_| panic!("bad numpy line {line}"));
        assert!(err < 1e-12, "{kind} rel {err} at batch {i}");
        hits += 1;
    }
    assert!(hits >= 3, "{kind} usable points {hits} of {}", lines.len());
}

fn check_solve(a_src: &str, b_src: &str) -> SymArray {
    let mut ctx = Context::default();
    let a = eval(a_src, &mut ctx);
    let b = eval(b_src, &mut ctx);
    let x = sym_call(
        "mldivide",
        vec![Arg::Sym(a.clone()), Arg::Sym(b.clone())],
        &mut ctx,
    )
    .unwrap_or_else(|e| panic!("{a_src} \\ {b_src}: {e}"));
    assert!(ctx.warnings.is_empty(), "{:?}", ctx.warnings);
    residual_zero(&a, &x, &b);
    numeric_ok("solve", &a, &b, &x);
    x
}

fn entries(a: &SymArray) -> Vec<String> {
    a.data.iter().map(to_matlab).collect()
}

#[test]
fn inv_2x2_exact_fractions() {
    let got = show("inv([1, 2; 3, 4])");
    let mut ctx = Context::default();
    let a = eval("[1, 2; 3, 4]", &mut ctx);
    let x = sym_call("inv", vec![Arg::Sym(a.clone())], &mut ctx).unwrap();
    assert_eq!(entries(&x), ["-2", "3/2", "1", "-1/2"]);
    let eye = eval("[1, 0; 0, 1]", &mut ctx);
    residual_zero(&a, &x, &eye);
    numeric_ok("inv", &a, &eye, &x);
    assert!(got.contains("-2") && got.contains("3/2") && got.contains("-1/2"));
}

#[test]
fn solve_2x2_integer_vector() {
    let x = check_solve("[1, 2; 3, 4]", "[5; 6]");
    assert_eq!(entries(&x), ["-4", "9/2"]);
}

#[test]
fn solve_2x2_two_columns() {
    let x = check_solve("[2, -7; -1, 4]", "[-21, 3; 12, -2]");
    assert_eq!(entries(&x), ["0", "3", "-2", "-1"]);
}

#[test]
fn solve_3x3_numeric() {
    let x = check_solve("[1, 2, 3; 0, 1, 4; 5, 6, 0]", "[1; 2; 3]");
    assert_eq!(x.rows(), 3);
    assert_eq!(x.cols(), 1);
}

#[test]
fn solve_3x3_symbols() {
    // `i` is the imaginary unit, so the last symbol is `k`.
    let x = check_solve("[a, b, c; d, e, f; g, h, k]", "[1; 0; 0]");
    assert_eq!(x.rows(), 3);
}

#[test]
fn solve_4x4_numeric_rational() {
    let x = check_solve(
        "[1, 1/2, 0, 0; 0, 1/3, 1/4, 0; 0, 0, 1/5, 1/6; 0, 0, 0, 1/7]",
        "[1; 0; 0; 1]",
    );
    assert_eq!(x.rows(), 4);
    assert_eq!(x.cols(), 1);
}

#[test]
fn solve_cartpole_mass_matrix() {
    let x = check_solve(
        "[cos(q)*m1*l, m1 + m2; m1*l^2, m1*l*cos(q)]",
        "[m1*l*dq^2*sin(q) + u; -g*m1*l*sin(q)]",
    );
    assert_eq!((x.rows(), x.cols()), (2, 1));
    let text = entries(&x).join(";");
    assert!(text.contains("sin(q)") || text.contains("cos(q)"), "{text}");
}

#[test]
fn solve_needs_row_swap() {
    let x = check_solve("[0, 1, 0; 0, 0, 1; 1, 0, 0]", "[1; 2; 3]");
    assert_eq!(entries(&x), ["3", "1", "2"]);
}

#[test]
fn solve_rotation_block_opaque_trig() {
    // cos and sin stay independent generators: the inverse still has cos^2 + sin^2.
    let x = check_solve("[cos(q), -sin(q); sin(q), cos(q)]", "[1; 0]");
    let text = entries(&x).join(";");
    assert!(text.contains("cos(q)") && text.contains("sin(q)"), "{text}");
    assert!(!text.split(';').all(|e| e == "1" || e == "0"));
}

#[test]
fn solve_mixed_double_rhs() {
    let mut ctx = Context::default();
    let a = Arg::Sym(eval("[x, 1; 0, 2]", &mut ctx));
    let b = Arg::Double {
        dims: vec![2, 1],
        re: vec![4.0, 6.0],
        im: None,
    };
    let a_s = eval("[x, 1; 0, 2]", &mut ctx);
    let b_s = eval("[4; 6]", &mut ctx);
    let x = sym_call("mldivide", vec![a, b], &mut ctx).unwrap();
    assert_eq!(entries(&x), ["1/x", "3"]);
    residual_zero(&a_s, &x, &b_s);
    numeric_ok("solve", &a_s, &b_s, &x);
}

#[test]
fn solve_mixed_double_lhs() {
    let mut ctx = Context::default();
    // column-major [1, 2; 3, 4]
    let a = Arg::Double {
        dims: vec![2, 2],
        re: vec![1.0, 3.0, 2.0, 4.0],
        im: None,
    };
    let b = Arg::Sym(eval("[1; 0]", &mut ctx));
    let x = sym_call("mldivide", vec![a, b], &mut ctx).unwrap();
    assert_eq!(entries(&x), ["-2", "3/2"]);
    let a_s = eval("[1, 2; 3, 4]", &mut ctx);
    let b_s = eval("[1; 0]", &mut ctx);
    residual_zero(&a_s, &x, &b_s);
    numeric_ok("solve", &a_s, &b_s, &x);
}

#[test]
fn solve_symbol_on_diagonal() {
    let x = check_solve("[x, 0; 0, y]", "[1; 1]");
    assert_eq!(entries(&x), ["1/x", "1/y"]);
}

#[test]
fn mrdivide_eye_over_matrix_is_inv() {
    let mut ctx = Context::default();
    let eye = eval("[1, 0; 0, 1]", &mut ctx);
    let a = eval("[1, 2; 3, 4]", &mut ctx);
    let x = sym_call(
        "mrdivide",
        vec![Arg::Sym(eye.clone()), Arg::Sym(a.clone())],
        &mut ctx,
    )
    .unwrap();
    assert_eq!(entries(&x), ["-2", "3/2", "1", "-1/2"]);
    numeric_ok("inv", &a, &eye, &x);
}

#[test]
fn mrdivide_wide_dividend() {
    // X * [1, 2; 3, 4] = [5, 6], so X is 1-by-2.
    let mut ctx = Context::default();
    let a = eval("[5, 6]", &mut ctx);
    let b = eval("[1, 2; 3, 4]", &mut ctx);
    let x = sym_call(
        "mrdivide",
        vec![Arg::Sym(a.clone()), Arg::Sym(b.clone())],
        &mut ctx,
    )
    .unwrap();
    assert_eq!(x.dims, vec![1, 2]);
    let xt = array::transpose(&x).unwrap();
    let bt = array::transpose(&b).unwrap();
    let at = array::transpose(&a).unwrap();
    residual_zero(&bt, &xt, &at);
    numeric_ok("solve", &bt, &at, &xt);
}

#[test]
fn det_2x2_polynomial() {
    assert_eq!(show("det([a, b; c, d])"), "a*d - b*c");
    let mut ctx = Context::default();
    let a = eval("[a, b; c, d]", &mut ctx);
    let d = sym_call("det", vec![Arg::Sym(a.clone())], &mut ctx).unwrap();
    numeric_ok("det", &a, &a, &d);
}

#[test]
fn det_3x3_symbolic() {
    let got = show("det([a, b, c; d, e, f; g, h, k])");
    let diff = show(
        "simplifyFraction(det([a, b, c; d, e, f; g, h, k]) - (a*e*k - a*f*h - b*d*k + b*f*g + c*d*h - c*e*g))",
    );
    assert_eq!(diff, "0", "{got}");
    let mut ctx = Context::default();
    let a = eval("[a, b, c; d, e, f; g, h, k]", &mut ctx);
    let d = sym_call("det", vec![Arg::Sym(a.clone())], &mut ctx).unwrap();
    numeric_ok("det", &a, &a, &d);
}

#[test]
fn det_4x4_triangular() {
    let src = "[1, 2, 3, 4; 0, 5, 6, 7; 0, 0, 8, 9; 0, 0, 0, 10]";
    assert_eq!(show(&format!("det({src})")), "400");
    let mut ctx = Context::default();
    let a = eval(src, &mut ctx);
    let d = sym_call("det", vec![Arg::Sym(a.clone())], &mut ctx).unwrap();
    numeric_ok("det", &a, &a, &d);
}

#[test]
fn det_4x4_permutation_sign() {
    // 4-cycle, odd permutation: det = -1. n > 3 takes the Bareiss path.
    assert_eq!(
        show("det([0, 1, 0, 0; 0, 0, 1, 0; 0, 0, 0, 1; 1, 0, 0, 0])"),
        "-1"
    );
}

#[test]
fn det_rational_function_cancels() {
    let got = show("det([(x^2 - 1)/(x - 1), 0; 0, 2])");
    assert_eq!(got, "2*x + 2", "{got}");
}

#[test]
fn det_trig_stays_built() {
    let got = show("det([cos(q), sin(q); -sin(q), cos(q)])");
    assert_ne!(got, "1");
    assert!(got.contains("cos(q)") && got.contains("sin(q)"), "{got}");
}

#[test]
fn det_1x1_symbol() {
    assert_eq!(show("det(x)"), "x");
    assert_eq!(show("det([x])"), "x");
}

#[test]
fn det_singular_is_zero() {
    assert_eq!(show("det([1, 2; 2, 4])"), "0");
    assert_eq!(show("det([1, 2, 3; 2, 4, 6; 0, 0, 0])"), "0");
    assert_eq!(show("det([x, x; x, x])"), "0");
}

#[test]
fn inv_singular_all_inf() {
    assert_eq!(show("inv([1, 2; 2, 4])"), "[Inf, Inf]; [Inf, Inf]");
    let mut ctx = Context::default();
    let _ = eval("inv([1, 2; 2, 4])", &mut ctx);
    assert_eq!(
        ctx.warnings,
        vec!["Solution does not exist because the system is inconsistent.".to_string()]
    );
}

#[test]
fn inv_numeric_zero_pivot_is_singular() {
    // log(4) - 2*log(2) is exactly 0 (SymPy: simplify -> 0), so the matrix is singular.
    assert_eq!(
        show("inv([log(4) - 2*log(2), 0; 0, 1])"),
        "[Inf, Inf]; [Inf, Inf]"
    );
}

#[test]
fn mldivide_singular_warns() {
    let mut ctx = Context::default();
    let got = eval_str("[1, 2; 2, 4]\\[1; 0]", &mut ctx).unwrap();
    assert!(got.data.iter().all(|e| e.is_const(expr::Const::Inf)));
    assert_eq!(
        ctx.warnings,
        vec!["Solution does not exist because the system is inconsistent.".to_string()]
    );
}

#[test]
fn mldivide_consistent_singular_is_inf() {
    // Structurally singular, even when a real solution exists: Inf, with the doc warning.
    let mut ctx = Context::default();
    let got = eval_str("[1, 2; 2, 4]\\[1; 2]", &mut ctx).unwrap();
    assert!(got.data.iter().all(|e| e.is_const(expr::Const::Inf)));
    assert_eq!(ctx.warnings.len(), 1);
}

#[test]
fn mldivide_non_square_error() {
    assert_eq!(
        show("[1, 2, 3; 4, 5, 6]\\[1; 2]"),
        "error: Matrix left division with a non-square divisor is not supported yet."
    );
}

#[test]
fn mrdivide_non_square_error() {
    assert_eq!(
        show("[1, 2]/[1, 2, 3; 4, 5, 6]"),
        "error: Matrix right division with a non-square divisor is not supported yet."
    );
}

#[test]
fn scalar_over_row_keeps_non_scalar_error() {
    // core.tsv locks this wording. A matrix dividend uses the non-square message.
    assert_eq!(
        show("x/[1, 2]"),
        "error: Matrix right division with a non-scalar divisor is not supported yet."
    );
}

#[test]
fn inv_non_square_error() {
    assert_eq!(
        show("inv([1, 2, 3; 4, 5, 6])"),
        "error: Matrix must be square."
    );
}

#[test]
fn det_non_square_error() {
    assert_eq!(show("det([1, 2, 3])"), "error: Matrix must be square.");
}

#[test]
fn dimension_mismatch() {
    assert_eq!(
        show("[1, 2; 3, 4]\\[1; 2; 3]"),
        "error: Matrix dimensions must agree."
    );
}

#[test]
fn scalar_left_division_unchanged() {
    assert_eq!(show("x\\2"), "2/x");
    assert_eq!(show("2\\[x, y]"), "[x/2, y/2]");
}

#[test]
fn scalar_right_division_unchanged() {
    assert_eq!(show("x/2"), "x/2");
    assert_eq!(show("mrdivide(x, 2)"), "x/2");
    assert_eq!(show("[x, y]/2"), "[x/2, y/2]");
}

#[test]
fn solve_respects_cancel() {
    let mut ctx = Context::default();
    ctx.cancel.store(true, Ordering::Relaxed);
    let err = eval_str("[1, 2; 3, 4]\\[5; 6]", &mut ctx).unwrap_err();
    assert_eq!(err, SymError::Cancelled);
}

#[test]
fn solve_respects_node_limit() {
    let mut ctx = Context::default();
    let a = eval("[a, b; c, d]", &mut ctx);
    let b = eval("[e; f]", &mut ctx);
    ctx.limits.max_nodes = 2;
    let err = sym_call("mldivide", vec![Arg::Sym(a), Arg::Sym(b)], &mut ctx).unwrap_err();
    assert!(
        matches!(
            err,
            SymError::TooManyNodes { .. }
                | SymError::TooDeep { .. }
                | SymError::NumberTooLarge { .. }
                | SymError::ExponentTooLarge { .. }
        ),
        "{err}"
    );
}

#[test]
fn inv_of_diagonal() {
    let x = check_solve("[a, 0, 0; 0, b, 0; 0, 0, c]", "[1, 0, 0; 0, 1, 0; 0, 0, 1]");
    assert_eq!(
        entries(&x),
        ["1/a", "0", "0", "0", "1/b", "0", "0", "0", "1/c"]
    );
}

#[test]
fn det_matches_product_of_diagonal() {
    assert_eq!(show("det([p, 1, 0; 0, q, 1; 0, 0, r])"), "p*q*r");
}

#[test]
fn solve_upper_triangular_symbols() {
    let x = check_solve("[a, b; 0, c]", "[1; 1]");
    assert_eq!(entries(&x), ["(c - b)/(a*c)", "1/c"]);
}

/// optimtraj simpleWalker `MM\ff` (2x2, sin/cos): Bareiss took ~150 s, Cramer well under 5 s.
#[test]
fn solve_simple_walker_mass_matrix_fast() {
    const MM: &str = "[2*d*l*m*cos(q1)^2 - d^2*m*cos(q1)^2 - d^2*m*sin(q1)^2 + 2*d*l*m*sin(q1)^2 + d*l*m*cos(q1)*cos(q2) + d*l*m*sin(q1)*sin(q2) - 2*l^2*m*cos(q1)^2 - 2*l^2*m*sin(q1)^2 - I, d*l*m*cos(q1)*cos(q2) - d^2*m*cos(q2)^2 - d^2*m*sin(q2)^2 + d*l*m*sin(q1)*sin(q2) - I; d*l*m*cos(q1)*cos(q2) + d*l*m*sin(q1)*sin(q2), - d^2*m*cos(q2)^2 - d^2*m*sin(q2)^2 - I]";
    const FF: &str = "[-(d*dq1^2*l*m*cos(q1)*sin(q2) - d*dq1^2*l*m*cos(q2)*sin(q1) - d*dq2^2*l*m*cos(q1)*sin(q2) + d*dq2^2*l*m*cos(q2)*sin(q1) - d*g*m*sin(q1) - d*g*m*sin(q2) + 2*g*l*m*sin(q1)); -(d*dq1^2*l*m*cos(q1)*sin(q2) - d*dq1^2*l*m*cos(q2)*sin(q1) - d*g*m*sin(q2) + u)]";
    let mut ctx = Context::default();
    let (a, b) = (eval(MM, &mut ctx), eval(FF, &mut ctx));
    let start = std::time::Instant::now();
    sym_call("mldivide", vec![Arg::Sym(a), Arg::Sym(b)], &mut ctx).unwrap();
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    let x = check_solve(MM, FF);
    assert_eq!((x.rows(), x.cols()), (2, 1));
}

/// optimtraj simpleWalker heel-strike `AA\bb` (2x2, sin/cos): hung > 1500 s.
#[test]
fn solve_simple_walker_heel_strike_fast() {
    const AA: &str = "[2*d*l*m*cos(q2)^2 - d^2*m*cos(q2)^2 - d^2*m*sin(q2)^2 + 2*d*l*m*sin(q2)^2 + d*l*m*cos(q1)*cos(q2) + d*l*m*sin(q1)*sin(q2) - 2*l^2*m*cos(q2)^2 - 2*l^2*m*sin(q2)^2 - I, d*l*m*cos(q1)*cos(q2) - d^2*m*cos(q1)^2 - d^2*m*sin(q1)^2 + d*l*m*sin(q1)*sin(q2) - I; d*l*m*cos(q1)*cos(q2) + d*l*m*sin(q1)*sin(q2), - d^2*m*cos(q1)^2 - d^2*m*sin(q1)^2 - I]";
    const BB: &str = "[-(d^2*dq1*m*cos(q1)^2 + d^2*dq1*m*sin(q1)^2 + d^2*dq2*m*cos(q2)^2 + d^2*dq2*m*sin(q2)^2 - d*dq1*l*m*cos(q1)^2 - d*dq1*l*m*sin(q1)^2 - 2*d*dq1*l*m*cos(q1)*cos(q2) - 2*d*dq1*l*m*sin(q1)*sin(q2) - d*dq2*l*m*cos(q2)^2 - d*dq2*l*m*sin(q2)^2 + 2*dq1*l^2*m*cos(q1)*cos(q2) + 2*dq1*l^2*m*sin(q1)*sin(q2) + I*dq1 + I*dq2); -(d^2*dq1*m*cos(q1)^2 + d^2*dq1*m*sin(q1)^2 - d*dq1*l*m*cos(q1)^2 - d*dq1*l*m*sin(q1)^2 + I*dq1)]";
    let mut ctx = Context::default();
    let (a, b) = (eval(AA, &mut ctx), eval(BB, &mut ctx));
    let start = std::time::Instant::now();
    sym_call("mldivide", vec![Arg::Sym(a), Arg::Sym(b)], &mut ctx).unwrap();
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    let x = check_solve(AA, BB);
    assert_eq!((x.rows(), x.cols()), (2, 1));
}
