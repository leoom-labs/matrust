//! Stage 4 t1 tests: heaviside, dirac, kroneckerDelta, rectangularPulse, triangularPulse,
//! and piecewise (minimum 65 tests prefixed `sym4_t1_`).

use std::collections::HashMap;

use matsym::funcs::{self, Arg};
use matsym::{Context, Expr, Func, Limits, SymArray, array_rows, eval_str, to_matlab};

fn eval(src: &str) -> String {
    let mut ctx = Context::default();
    let a = eval_str(src, &mut ctx).unwrap_or_else(|e| panic!("{src}: {e}"));
    array_rows(&a).join("; ")
}

fn eval_ctx(src: &str, ctx: &mut Context) -> String {
    let a = eval_str(src, ctx).unwrap_or_else(|e| panic!("{src}: {e}"));
    array_rows(&a).join("; ")
}

fn err(src: &str) -> String {
    let mut ctx = Context::default();
    eval_str(src, &mut ctx)
        .expect_err(&format!("expected error for: {src}"))
        .to_string()
}

fn call_sym(name: &str, args: &[Arg], ctx: &mut Context) -> SymArray {
    let out = funcs::call(name, args, 1, ctx)
        .expect("known builtin")
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    match out.into_iter().next().unwrap() {
        Arg::Sym(s) => s,
        other => panic!("expected sym, got {other:?}"),
    }
}

fn s(src: &str, ctx: &mut Context) -> Arg {
    Arg::Sym(eval_str(src, ctx).unwrap_or_else(|e| panic!("{src}: {e}")))
}

fn t(text: &str) -> Arg {
    Arg::Text(text.to_string())
}

fn assume_cond(cond: &str, also: bool, ctx: &mut Context) {
    let e = eval_str(cond, ctx).unwrap_or_else(|e| panic!("{cond}: {e}"));
    matsym::assume::assume(&e.data[0], also, ctx).unwrap_or_else(|e| panic!("{cond}: {e}"));
}

fn assume_ty(var: &str, ty: &str, also: bool, ctx: &mut Context) {
    matsym::assume::assume_type(&Expr::sym(var), ty, also, ctx)
        .unwrap_or_else(|e| panic!("assume({var}, {ty}): {e}"));
}

fn double_val(src: &str) -> (f64, f64) {
    let mut ctx = Context::default();
    let a = eval_str(src, &mut ctx).unwrap_or_else(|e| panic!("{src}: {e}"));
    matsym::convert::to_complex(&a.data[0], &ctx.limits).unwrap_or_else(|e| panic!("{src}: {e}"))
}

// ============================================================================
// 1. heaviside
// ============================================================================

#[test]
fn sym4_t1_heaviside_concrete_reals() {
    assert_eq!(eval("heaviside(-5)"), "0");
    assert_eq!(eval("heaviside(-1/1000)"), "0");
    assert_eq!(eval("heaviside(0)"), "1/2");
    assert_eq!(eval("heaviside(1/1000)"), "1");
    assert_eq!(eval("heaviside(42)"), "1");
}

#[test]
fn sym4_t1_heaviside_inf_and_nan() {
    assert_eq!(eval("heaviside(Inf)"), "1");
    assert_eq!(eval("heaviside(-Inf)"), "0");
    assert_eq!(eval("heaviside(NaN)"), "NaN");
}

#[test]
fn sym4_t1_heaviside_at_origin_pref() {
    let mut ctx = Context::default();
    assert_eq!(eval_ctx("heaviside(0)", &mut ctx), "1/2");

    ctx.prefs
        .set("HeavisideAtOrigin", &Arg::scalar_f64(0.0), &ctx.clone())
        .unwrap();
    assert_eq!(eval_ctx("heaviside(0)", &mut ctx), "0");
    assert_eq!(eval_ctx("subs(heaviside(x), x, 0)", &mut ctx), "0");

    ctx.prefs
        .set("HeavisideAtOrigin", &Arg::scalar_f64(1.0), &ctx.clone())
        .unwrap();
    assert_eq!(eval_ctx("heaviside(0)", &mut ctx), "1");

    ctx.prefs
        .set(
            "HeavisideAtOrigin",
            &Arg::scalar_f64(f64::NAN),
            &ctx.clone(),
        )
        .unwrap();
    assert_eq!(eval_ctx("heaviside(0)", &mut ctx), "NaN");

    ctx.prefs
        .set("HeavisideAtOrigin", &t("default"), &ctx.clone())
        .unwrap();
    assert_eq!(eval_ctx("heaviside(0)", &mut ctx), "1/2");
}

#[test]
fn sym4_t1_heaviside_complex_errors() {
    assert!(err("heaviside(1i)").contains("complex"));
    assert!(err("heaviside(1 + 2i)").contains("complex"));
}

#[test]
fn sym4_t1_heaviside_assumptions() {
    let mut ctx = Context::default();
    assume_cond("x > 0", false, &mut ctx);
    assert_eq!(eval_ctx("heaviside(x)", &mut ctx), "1");
    assert_eq!(eval_ctx("heaviside(-x)", &mut ctx), "0");
    assume_cond("y == 0", false, &mut ctx);
    assert_eq!(eval_ctx("heaviside(y)", &mut ctx), "1/2");
    assume_ty("z", "real", false, &mut ctx);
    assert_eq!(eval_ctx("heaviside(z)", &mut ctx), "heaviside(z)");
}

#[test]
fn sym4_t1_heaviside_elementwise_array() {
    assert_eq!(eval("heaviside([-2, 0, 3])"), "[0, 1/2, 1]");
    let mut ctx = Context::default();
    let a = eval_str("heaviside([-1, 0; 2, x])", &mut ctx).unwrap();
    assert_eq!(a.dims, vec![2, 2]);
    let texts: Vec<String> = a.data.iter().map(to_matlab).collect();
    assert_eq!(texts, ["0", "1", "1/2", "heaviside(x)"]);
}

#[test]
fn sym4_t1_heaviside_constant_expressions() {
    assert_eq!(eval("heaviside(pi - 3)"), "1");
    assert_eq!(eval("heaviside(3 - pi)"), "0");
    assert_eq!(eval("heaviside(sqrt(2) - 1)"), "1");
}

#[test]
fn sym4_t1_heaviside_diff_and_int() {
    assert_eq!(eval("diff(heaviside(x), x)"), "dirac(x)");
    assert_eq!(eval("diff(heaviside(-x), x)"), "-dirac(x)");
    assert_eq!(eval("int(heaviside(x - 2), x)"), "heaviside(x - 2)*(x - 2)");
    assert_eq!(eval("int(heaviside(x), x, -2, 3)"), "3");
    assert_eq!(
        eval("int(heaviside(x - 1) - heaviside(x - 4), x, -5, 5)"),
        "3"
    );
    assert_eq!(eval("int(x^2*heaviside(x - 1), x, 0, 3)"), "26/3");
    assert_eq!(eval("int(exp(-x)*heaviside(x), x, -Inf, Inf)"), "1");
}

#[test]
fn sym4_t1_heaviside_limits() {
    let mut ctx = Context::default();
    let h = s("heaviside(x)", &mut ctx);
    let x = s("x", &mut ctx);
    let z = s("0", &mut ctx);
    assert_eq!(
        array_rows(&call_sym(
            "limit",
            &[h.clone(), x.clone(), z.clone(), t("right")],
            &mut ctx
        ))
        .join(""),
        "1"
    );
    assert_eq!(
        array_rows(&call_sym(
            "limit",
            &[h.clone(), x.clone(), z.clone(), t("left")],
            &mut ctx
        ))
        .join(""),
        "0"
    );
    assert_eq!(eval("limit(heaviside(x), x, 0)"), "NaN");
    assert_eq!(eval("limit(heaviside(x), x, Inf)"), "1");
    assert_eq!(eval("limit(heaviside(x), x, -Inf)"), "0");
    assert_eq!(eval("limit(heaviside(x^2), x, 0)"), "1");
}

// ============================================================================
// 2. dirac
// ============================================================================

#[test]
fn sym4_t1_dirac_concrete_values() {
    assert_eq!(eval("dirac(0)"), "Inf");
    assert_eq!(eval("dirac(1)"), "0");
    assert_eq!(eval("dirac(-7/3)"), "0");
    assert_eq!(eval("dirac(Inf)"), "0");
    assert_eq!(eval("dirac(-Inf)"), "0");
    assert_eq!(eval("dirac(NaN)"), "NaN");
}

#[test]
fn sym4_t1_dirac_higher_orders() {
    assert_eq!(eval("dirac(0, x)"), "dirac(x)");
    assert_eq!(eval("dirac(0, 0)"), "Inf");
    assert_eq!(eval("dirac(1, 5)"), "0");
    assert_eq!(eval("dirac(2, -3)"), "0");
    assert_eq!(eval("dirac(1, Inf)"), "0");
    assert_eq!(eval("dirac(1, NaN)"), "NaN");
    assert_eq!(eval("dirac(1, 0)"), "dirac(1, 0)");
}

#[test]
fn sym4_t1_dirac_invalid_order_errors() {
    assert!(err("dirac(-1, x)").contains("nonnegative integer"));
    assert!(err("dirac(1/2, x)").contains("nonnegative integer"));
    assert!(err("dirac(1i, x)").contains("nonnegative integer"));
    assert!(err("dirac(Inf, x)").contains("nonnegative integer"));
    assert!(err("dirac(NaN, x)").contains("nonnegative integer"));
}

#[test]
fn sym4_t1_dirac_complex_arg_error() {
    assert!(err("dirac(1i)").contains("complex"));
}

#[test]
fn sym4_t1_dirac_symmetry_and_scaling() {
    assert_eq!(eval("dirac(-x)"), "dirac(x)");
    assert_eq!(eval("dirac(1, -x)"), "-dirac(1, x)");
    assert_eq!(eval("dirac(2, -x)"), "dirac(2, x)");
    assert_eq!(eval("dirac(3, -x)"), "-dirac(3, x)");
    assert_eq!(eval("dirac(2*x)"), "dirac(x)/2");
    assert_eq!(eval("dirac(-3*x)"), "dirac(x)/3");
    assert_eq!(eval("dirac(1, 2*x)"), "dirac(1, x)/4");
}

#[test]
fn sym4_t1_dirac_scaling_with_assumptions() {
    let mut ctx = Context::default();
    assume_cond("a > 0", false, &mut ctx);
    assert_eq!(eval_ctx("dirac(a*x)", &mut ctx), "dirac(x)/a");
    assume_ty("b", "real", false, &mut ctx);
    assume_cond("b ~= 0", true, &mut ctx);
    assert_eq!(eval_ctx("dirac(b*x)", &mut ctx), "dirac(x)/abs(b)");
}

#[test]
fn sym4_t1_dirac_assumptions_nonzero() {
    let mut ctx = Context::default();
    assume_cond("x > 0", false, &mut ctx);
    assert_eq!(eval_ctx("dirac(x)", &mut ctx), "0");
    assert_eq!(eval_ctx("dirac(1, x)", &mut ctx), "0");
    assume_cond("y < 0", false, &mut ctx);
    assert_eq!(eval_ctx("dirac(y)", &mut ctx), "0");
    assume_ty("z", "real", false, &mut ctx);
    assume_cond("z ~= 0", true, &mut ctx);
    assert_eq!(eval_ctx("dirac(z)", &mut ctx), "0");
}

#[test]
fn sym4_t1_dirac_elementwise_array() {
    assert_eq!(eval("dirac([-1, 0, 2])"), "[0, Inf, 0]");
    assert_eq!(eval("dirac([0, 1], [0, 3])"), "[Inf, 0]");
}

#[test]
fn sym4_t1_dirac_sifting_integrals() {
    assert_eq!(eval("int(dirac(x - 2)*sin(x), x, -Inf, Inf)"), "sin(2)");
    assert_eq!(eval("int(dirac(x - a)*sin(x), x, -Inf, Inf)"), "sin(a)");
    assert_eq!(eval("int(dirac(x - 2)*x^2, x, 0, 5)"), "4");
    assert_eq!(eval("int(dirac(x - 2)*x^2, x, 3, 5)"), "0");
    assert_eq!(eval("int(dirac(x - 2)*sin(x), x, 5, 0)"), "-sin(2)");
    assert_eq!(eval("int(dirac(2*x - 4)*x^2, x, -Inf, Inf)"), "2");
}

#[test]
fn sym4_t1_dirac_higher_order_sifting_and_indefinite() {
    assert_eq!(eval("int(dirac(1, x - 1)*x^3, x, -Inf, Inf)"), "-3");
    assert_eq!(eval("int(dirac(2, x - 1)*x^3, x, -Inf, Inf)"), "6");
    assert_eq!(eval("int(dirac(1, x - 1)*x^3, x, 0, 2)"), "-3");
    assert_eq!(eval("int(dirac(1, x - 5)*x^3, x, 0, 2)"), "0");
    assert_eq!(eval("int(dirac(1, x), x)"), "dirac(x)");
    assert_eq!(eval("int(dirac(2, x), x)"), "dirac(1, x)");
}

#[test]
fn sym4_t1_dirac_endpoint_integral_respects_pref() {
    let mut ctx = Context::default();
    assert_eq!(eval_ctx("int(dirac(x), x, 0, 1)", &mut ctx), "1/2");
    assert_eq!(eval_ctx("int(dirac(x), x, -1, 0)", &mut ctx), "1/2");
    ctx.prefs
        .set("HeavisideAtOrigin", &Arg::scalar_f64(1.0), &ctx.clone())
        .unwrap();
    assert_eq!(eval_ctx("int(dirac(x), x, 0, 1)", &mut ctx), "0");
    assert_eq!(eval_ctx("int(dirac(x), x, -1, 0)", &mut ctx), "1");
}

// ============================================================================
// 3. kroneckerDelta
// ============================================================================

#[test]
fn sym4_t1_kronecker_delta_one_and_two_args() {
    assert_eq!(eval("kroneckerDelta(0)"), "1");
    assert_eq!(eval("kroneckerDelta(3)"), "0");
    assert_eq!(eval("kroneckerDelta(-2)"), "0");
    assert_eq!(eval("kroneckerDelta(3, 3)"), "1");
    assert_eq!(eval("kroneckerDelta(3, 4)"), "0");
    assert_eq!(eval("kroneckerDelta(x)"), "kroneckerDelta(x, 0)");
}

#[test]
fn sym4_t1_kronecker_delta_symmetry_and_algebra() {
    assert_eq!(eval("kroneckerDelta(n, m)"), "kroneckerDelta(m, n)");
    assert_eq!(eval("kroneckerDelta(m, n) - kroneckerDelta(n, m)"), "0");
    assert_eq!(eval("kroneckerDelta(x, x)"), "1");
    assert_eq!(eval("kroneckerDelta(x, x + 1)"), "0");
}

#[test]
fn sym4_t1_kronecker_delta_assumptions() {
    let mut ctx = Context::default();
    assume_cond("m == 3", false, &mut ctx);
    assert_eq!(eval_ctx("kroneckerDelta(m, 3)", &mut ctx), "1");
    assert_eq!(eval_ctx("kroneckerDelta(m, 4)", &mut ctx), "0");
    assume_cond("k > 0", false, &mut ctx);
    assert_eq!(eval_ctx("kroneckerDelta(k)", &mut ctx), "0");
}

#[test]
fn sym4_t1_kronecker_delta_elementwise_and_subs() {
    assert_eq!(eval("kroneckerDelta([1, 2, 3], 2)"), "[0, 1, 0]");
    assert_eq!(eval("kroneckerDelta([1, 2], [1, 3])"), "[1, 0]");
    assert_eq!(eval("subs(kroneckerDelta(m, n), [m, n], [5, 5])"), "1");
    assert_eq!(eval("subs(kroneckerDelta(m, n), [m, n], [5, 6])"), "0");
}

// ============================================================================
// 4. rectangularPulse
// ============================================================================

#[test]
fn sym4_t1_rectangular_pulse_one_arg() {
    assert_eq!(eval("rectangularPulse(-1)"), "0");
    assert_eq!(eval("rectangularPulse(-1/2)"), "1/2");
    assert_eq!(eval("rectangularPulse(0)"), "1");
    assert_eq!(eval("rectangularPulse(1/2)"), "1/2");
    assert_eq!(eval("rectangularPulse(1)"), "0");
    assert_eq!(eval("rectangularPulse(Inf)"), "0");
    assert_eq!(eval("rectangularPulse(-Inf)"), "0");
    assert_eq!(eval("rectangularPulse(NaN)"), "NaN");
}

#[test]
fn sym4_t1_rectangular_pulse_three_args_and_degenerate() {
    assert_eq!(eval("rectangularPulse(1, 3, 0)"), "0");
    assert_eq!(eval("rectangularPulse(1, 3, 1)"), "1/2");
    assert_eq!(eval("rectangularPulse(1, 3, 2)"), "1");
    assert_eq!(eval("rectangularPulse(1, 3, 3)"), "1/2");
    assert_eq!(eval("rectangularPulse(1, 3, 4)"), "0");
    assert_eq!(eval("rectangularPulse(2, 2, 2)"), "0");
    assert_eq!(eval("rectangularPulse(3, 1, 2)"), "0");
}

#[test]
fn sym4_t1_rectangular_pulse_errors() {
    assert!(err("rectangularPulse(1, 2)").contains("1 or 3"));
    assert!(err("rectangularPulse(1i)").contains("complex"));
}

#[test]
fn sym4_t1_rectangular_pulse_assumptions_and_subs() {
    let mut ctx = Context::default();
    assume_cond("x > 1", false, &mut ctx);
    assume_cond("x < 3", true, &mut ctx);
    assert_eq!(eval_ctx("rectangularPulse(1, 3, x)", &mut ctx), "1");
    assert_eq!(eval("subs(rectangularPulse(1, 3, x), x, 2)"), "1");
    assert_eq!(eval("subs(rectangularPulse(1, 3, x), x, 3)"), "1/2");
    assert_eq!(eval("subs(rectangularPulse(1, 3, x), x, 5)"), "0");
}

#[test]
fn sym4_t1_rectangular_pulse_rewrite() {
    let mut ctx = Context::default();
    let r = s("rectangularPulse(1, 3, x)", &mut ctx);
    let h = call_sym("rewrite", &[r.clone(), t("heaviside")], &mut ctx);
    assert_eq!(
        array_rows(&h).join(""),
        "heaviside(x - 1) - heaviside(x - 3)"
    );
    let pw = call_sym("rewrite", &[r, t("piecewise")], &mut ctx);
    let pw_s = array_rows(&pw).join("");
    assert!(pw_s.starts_with("piecewise("), "{pw_s}");
    assert_eq!(eval_ctx(&format!("subs({pw_s}, x, 0)"), &mut ctx), "0");
    assert_eq!(eval_ctx(&format!("subs({pw_s}, x, 1)"), &mut ctx), "1/2");
    assert_eq!(eval_ctx(&format!("subs({pw_s}, x, 2)"), &mut ctx), "1");
    assert_eq!(eval_ctx(&format!("subs({pw_s}, x, 3)"), &mut ctx), "1/2");
    assert_eq!(eval_ctx(&format!("subs({pw_s}, x, 4)"), &mut ctx), "0");
}

#[test]
fn sym4_t1_rectangular_pulse_diff_int_limit() {
    assert_eq!(
        eval("diff(rectangularPulse(a, b, x), x)"),
        "dirac(x - a) - dirac(x - b)"
    );
    assert_eq!(eval("int(rectangularPulse(1, 4, x), x, -5, 5)"), "3");
    assert_eq!(eval("int(rectangularPulse(1, 4, x), x, 2, 5)"), "2");
    assert_eq!(eval("int(rectangularPulse(x), x, -Inf, Inf)"), "1");
    assert_eq!(
        eval("int(rectangularPulse(1, 3, x), x)"),
        "heaviside(x - 1)*(x - 1) - heaviside(x - 3)*(x - 3)"
    );
    let mut ctx = Context::default();
    let rp = s("rectangularPulse(x)", &mut ctx);
    let x = s("x", &mut ctx);
    let half = s("1/2", &mut ctx);
    assert_eq!(
        array_rows(&call_sym(
            "limit",
            &[rp.clone(), x.clone(), half.clone(), t("left")],
            &mut ctx
        ))
        .join(""),
        "1"
    );
    assert_eq!(
        array_rows(&call_sym("limit", &[rp, x, half, t("right")], &mut ctx)).join(""),
        "0"
    );
    assert_eq!(eval("limit(rectangularPulse(x), x, 1/2)"), "NaN");
    assert_eq!(eval("limit(rectangularPulse(x), x, 0)"), "1");
}

// ============================================================================
// 5. triangularPulse
// ============================================================================

#[test]
fn sym4_t1_triangular_pulse_one_arg() {
    assert_eq!(eval("triangularPulse(-2)"), "0");
    assert_eq!(eval("triangularPulse(-1)"), "0");
    assert_eq!(eval("triangularPulse(-1/2)"), "1/2");
    assert_eq!(eval("triangularPulse(0)"), "1");
    assert_eq!(eval("triangularPulse(1/2)"), "1/2");
    assert_eq!(eval("triangularPulse(1)"), "0");
    assert_eq!(eval("triangularPulse(2)"), "0");
    assert_eq!(eval("triangularPulse(Inf)"), "0");
    assert_eq!(eval("triangularPulse(NaN)"), "NaN");
}

#[test]
fn sym4_t1_triangular_pulse_three_and_four_args() {
    assert_eq!(eval("triangularPulse(0, 2, 1)"), "1");
    assert_eq!(eval("triangularPulse(0, 2, 1/2)"), "1/2");
    assert_eq!(eval("triangularPulse(0, 2, 3/2)"), "1/2");
    assert_eq!(eval("triangularPulse(0, 1, 4, 1/2)"), "1/2");
    assert_eq!(eval("triangularPulse(0, 1, 4, 1)"), "1");
    assert_eq!(eval("triangularPulse(0, 1, 4, 2)"), "2/3");
    assert_eq!(eval("triangularPulse(0, 1, 4, 4)"), "0");
}

#[test]
fn sym4_t1_triangular_pulse_degenerate() {
    // Left-degenerate a == b < c
    assert_eq!(eval("triangularPulse(0, 0, 2, -1)"), "0");
    assert_eq!(eval("triangularPulse(0, 0, 2, 0)"), "1/2");
    assert_eq!(eval("triangularPulse(0, 0, 2, 1)"), "1/2");
    assert_eq!(eval("triangularPulse(0, 0, 2, 2)"), "0");
    // Right-degenerate a < b == c
    assert_eq!(eval("triangularPulse(0, 2, 2, 0)"), "0");
    assert_eq!(eval("triangularPulse(0, 2, 2, 1)"), "1/2");
    assert_eq!(eval("triangularPulse(0, 2, 2, 2)"), "1/2");
    assert_eq!(eval("triangularPulse(0, 2, 2, 3)"), "0");
    // All equal or invalid order
    assert_eq!(eval("triangularPulse(1, 1, 1, 1)"), "0");
    assert_eq!(eval("triangularPulse(3, 2, 1, 2)"), "0");
}

#[test]
fn sym4_t1_triangular_pulse_errors() {
    assert!(err("triangularPulse(1, 2)").contains("1, 3, or 4"));
    assert!(err("triangularPulse(1i)").contains("complex"));
}

#[test]
fn sym4_t1_triangular_pulse_rewrite() {
    let mut ctx = Context::default();
    let tr = s("triangularPulse(0, 1, 3, x)", &mut ctx);
    let h = call_sym("rewrite", &[tr.clone(), t("heaviside")], &mut ctx);
    let hs = array_rows(&h).join("");
    for (pt, expected) in [
        ("-1", "0"),
        ("0", "0"),
        ("1/2", "1/2"),
        ("1", "1"),
        ("2", "1/2"),
        ("3", "0"),
        ("4", "0"),
    ] {
        assert_eq!(
            eval_ctx(&format!("subs({hs}, x, {pt})"), &mut ctx),
            expected,
            "at {pt}"
        );
    }
    let pw = call_sym("rewrite", &[tr, t("piecewise")], &mut ctx);
    let pws = array_rows(&pw).join("");
    assert!(pws.starts_with("piecewise("), "{pws}");
    for (pt, expected) in [
        ("-1", "0"),
        ("0", "0"),
        ("1/2", "1/2"),
        ("1", "1"),
        ("2", "1/2"),
        ("3", "0"),
    ] {
        assert_eq!(
            eval_ctx(&format!("subs({pws}, x, {pt})"), &mut ctx),
            expected,
            "pw at {pt}"
        );
    }
}

#[test]
fn sym4_t1_triangular_pulse_diff() {
    let d = eval("diff(triangularPulse(x), x)");
    assert_eq!(eval(&format!("subs({d}, x, -2)")), "0");
    assert_eq!(eval(&format!("subs({d}, x, -1/2)")), "1");
    assert_eq!(eval(&format!("subs({d}, x, 1/2)")), "-1");
    assert_eq!(eval(&format!("subs({d}, x, 2)")), "0");
    let d2 = eval("diff(triangularPulse(0, 1, 4, x), x)");
    assert_eq!(eval(&format!("subs({d2}, x, 1/2)")), "1");
    assert_eq!(eval(&format!("subs({d2}, x, 2)")), "-1/3");
}

#[test]
fn sym4_t1_triangular_pulse_int() {
    assert_eq!(eval("int(triangularPulse(x), x, -Inf, Inf)"), "1");
    assert_eq!(eval("int(triangularPulse(x), x, -1, 0)"), "1/2");
    assert_eq!(eval("int(triangularPulse(0, 2, 6, x), x, -10, 10)"), "3");
    assert_eq!(eval("int(triangularPulse(0, 0, 2, x), x, -1, 3)"), "1");
    assert_eq!(eval("int(triangularPulse(0, 2, 2, x), x, -1, 3)"), "1");
    // Indefinite antiderivative matches area at endpoints
    let anti = eval("int(triangularPulse(0, 1, 3, x), x)");
    assert_eq!(eval(&format!("subs({anti}, x, -1)")), "0");
    assert_eq!(eval(&format!("subs({anti}, x, 1)")), "1/2");
    assert_eq!(eval(&format!("subs({anti}, x, 3)")), "3/2");
    assert_eq!(eval(&format!("subs({anti}, x, 5)")), "3/2");
}

#[test]
fn sym4_t1_triangular_pulse_limits() {
    assert_eq!(eval("limit(triangularPulse(x), x, 0)"), "1");
    assert_eq!(eval("limit(triangularPulse(x), x, -1)"), "0");
    assert_eq!(eval("limit(triangularPulse(x), x, 1)"), "0");
    assert_eq!(eval("limit(triangularPulse(x), x, Inf)"), "0");
    // Degenerate jump at x = 0
    let mut ctx = Context::default();
    let deg = s("triangularPulse(0, 0, 2, x)", &mut ctx);
    let x = s("x", &mut ctx);
    let z = s("0", &mut ctx);
    assert_eq!(
        array_rows(&call_sym(
            "limit",
            &[deg.clone(), x.clone(), z.clone(), t("left")],
            &mut ctx
        ))
        .join(""),
        "0"
    );
    assert_eq!(
        array_rows(&call_sym("limit", &[deg, x, z, t("right")], &mut ctx)).join(""),
        "1"
    );
    assert_eq!(eval("limit(triangularPulse(0, 0, 2, x), x, 0)"), "NaN");
}

// ============================================================================
// 6. piecewise
// ============================================================================

#[test]
fn sym4_t1_piecewise_validation_errors() {
    assert!(err("piecewise(x > 0)").contains("at least two"));
    assert!(err("piecewise(x, 1)").contains("conditions"));
    assert!(err("piecewise(5, 1, 2)").contains("conditions"));
}

#[test]
fn sym4_t1_piecewise_concrete_condition_folding() {
    assert_eq!(eval("piecewise(1 < 2, 10, 20)"), "10");
    assert_eq!(eval("piecewise(1 > 2, 10, 20)"), "20");
    assert_eq!(eval("piecewise(1 > 2, 10)"), "NaN");
    assert_eq!(eval("piecewise(symfalse, a, symtrue, b, c)"), "b");
    assert_eq!(
        eval("piecewise(x < 0, -1, symtrue, 1, x > 5, 9)"),
        "piecewise(x < 0, -1, 1)"
    );
}

#[test]
fn sym4_t1_piecewise_logical_arg_class() {
    let mut ctx = Context::default();
    let r = call_sym(
        "piecewise",
        &[
            Arg::logical(true),
            Arg::scalar_f64(7.0),
            Arg::scalar_f64(9.0),
        ],
        &mut ctx,
    );
    assert_eq!(array_rows(&r).join(""), "7");
    let r2 = call_sym(
        "piecewise",
        &[
            Arg::logical(false),
            Arg::scalar_f64(7.0),
            Arg::scalar_f64(9.0),
        ],
        &mut ctx,
    );
    assert_eq!(array_rows(&r2).join(""), "9");
}

#[test]
fn sym4_t1_piecewise_assumptions_eval() {
    let mut ctx = Context::default();
    assume_cond("x > 0", false, &mut ctx);
    assert_eq!(
        eval_ctx("piecewise(x < 0, -x, x >= 0, x^2)", &mut ctx),
        "x^2"
    );
    assert_eq!(eval_ctx("piecewise(x < 0, -1, 1)", &mut ctx), "1");
    assume_cond("y < -5", false, &mut ctx);
    assert_eq!(eval_ctx("piecewise(y < 0, -y, y >= 0, y)", &mut ctx), "-y");
}

#[test]
fn sym4_t1_piecewise_collapse_adjacent_and_trailing() {
    assert_eq!(
        eval("piecewise(x < 0, 1, x == 0, 1, x > 0, 2)"),
        "piecewise(x <= 0, 1, x > 0, 2)"
    );
    assert_eq!(eval("piecewise(x == 0, 5, x ~= 0, 5)"), "5");
    assert_eq!(eval("piecewise(x < 0, 1, 1)"), "1");
    assert_eq!(
        eval("piecewise(x < 0, 1, x > 2, 3, 3)"),
        "piecewise(x < 0, 1, 3)"
    );
}

#[test]
fn sym4_t1_piecewise_flatten_nested() {
    assert_eq!(
        eval("piecewise(x < 0, -1, piecewise(x == 0, 0, 1))"),
        "piecewise(x < 0, -1, x == 0, 0, 1)"
    );
    assert_eq!(
        eval("piecewise(x > 0, piecewise(x > 0, x^2, -x), 0)"),
        "piecewise(x > 0, x^2, 0)"
    );
}

#[test]
fn sym4_t1_piecewise_int_power_uses_func_piecewise() {
    let mut ctx = Context::default();
    let res = eval_str("int(x^t, x)", &mut ctx).unwrap();
    assert!(matches!(
        res.data[0].node(),
        matsym::Node::Fn(Func::Piecewise, _)
    ));
    assert_eq!(eval_ctx("subs(int(x^t, x), t, -1)", &mut ctx), "log(x)");
    assert_eq!(eval_ctx("subs(int(x^t, x), t, 2)", &mut ctx), "x^3/3");
    assume_cond("t > 0", false, &mut ctx);
    assert_eq!(eval_ctx("int(x^t, x)", &mut ctx), "x^(t + 1)/(t + 1)");
}

#[test]
fn sym4_t1_piecewise_subs_basic_and_lazy() {
    assert_eq!(eval("subs(piecewise(x < 0, -x, x >= 0, x), x, -3)"), "3");
    assert_eq!(eval("subs(piecewise(x < 0, -x, x >= 0, x), x, 4)"), "4");
    assert_eq!(eval("subs(piecewise(x < 0, -x, x > 0, x), x, 0)"), "NaN");
    // Dead branch sin(0)/0 = NaN is not even evaluated when x == 0 matches first
    assert_eq!(
        eval("subs(piecewise(x == 0, 1, x ~= 0, sin(x)/x), x, 0)"),
        "1"
    );
    // Dead branch heaviside(1i) would error if evaluated, but x > 0 is false for x = -1
    assert_eq!(eval("subs(piecewise(x < 0, 5, heaviside(x)), x, -1)"), "5");
}

#[test]
fn sym4_t1_piecewise_subs_array() {
    assert_eq!(
        eval("subs(piecewise(x < 0, -x, x >= 0, x^2), x, [-3, 0, 2])"),
        "[3, 0, 4]"
    );
}

#[test]
fn sym4_t1_piecewise_diff_open_intervals() {
    assert_eq!(
        eval("diff(piecewise(x < 0, -x, x >= 0, x^2), x)"),
        "piecewise(x < 0, -1, x > 0, 2*x)"
    );
    assert_eq!(
        eval("diff(piecewise(x <= 0, -x, x > 0, x), x)"),
        "piecewise(x < 0, -1, x > 0, 1)"
    );
    assert_eq!(
        eval("diff(piecewise(x < 0, -x, x == 0, 5, x > 0, x^3), x)"),
        "piecewise(x < 0, -1, x > 0, 3*x^2)"
    );
    assert_eq!(
        eval("diff(piecewise(x == 0, 5, x^2), x)"),
        "piecewise(x ~= 0, 2*x)"
    );
    assert_eq!(
        eval("diff(piecewise(x < -1, -1, -1 <= x & x <= 1, x^2, x > 1, 1), x)"),
        "piecewise(x < -1, 0, -1 < x & x < 1, 2*x, x > 1, 0)"
    );
}

#[test]
fn sym4_t1_piecewise_diff_parametric() {
    assert_eq!(
        eval("diff(piecewise(t == -1, log(x), t ~= -1, x^(t + 1)/(t + 1)), x)"),
        "piecewise(t == -1, 1/x, t ~= -1, x^t)"
    );
}

#[test]
fn sym4_t1_piecewise_int_indefinite() {
    assert_eq!(
        eval("int(piecewise(x < 0, -x, x >= 0, x^2), x)"),
        "piecewise(x < 0, -x^2/2, x >= 0, x^3/3)"
    );
    assert_eq!(
        eval("int(piecewise(x < 1, 2, x^2), x)"),
        "piecewise(x < 1, 2*x, x^3/3)"
    );
}

#[test]
fn sym4_t1_piecewise_int_definite_splitting() {
    assert_eq!(
        eval("int(piecewise(x < 0, -x, x >= 0, x^2), x, -2, 3)"),
        "11"
    );
    assert_eq!(
        eval("int(piecewise(x < 0, -x, x >= 0, x^2), x, 3, -2)"),
        "-11"
    );
    assert_eq!(
        eval("int(piecewise(x < 0, 1, 0 <= x & x < 2, x, x >= 2, 3), x, -1, 4)"),
        "9"
    );
    assert_eq!(eval("int(x*piecewise(x < 0, 1, x >= 0, 2), x, -2, 2)"), "2");
    assert_eq!(
        eval("int(piecewise(x < 0, 0, x >= 0, exp(-x)), x, -Inf, Inf)"),
        "1"
    );
}

#[test]
fn sym4_t1_piecewise_int_definite_quadratic_and_parametric() {
    assert_eq!(eval("int(piecewise(x^2 < 1, 1, 0), x, -3, 3)"), "2");
    assert_eq!(
        eval("int(piecewise(t > 0, x, x^2), x, 0, 1)"),
        "piecewise(t > 0, 1/2, 1/3)"
    );
}

#[test]
fn sym4_t1_piecewise_limits_one_sided_and_two_sided() {
    let mut ctx = Context::default();
    let pw = s("piecewise(x < 0, -1, x >= 0, 1)", &mut ctx);
    let x = s("x", &mut ctx);
    let z = s("0", &mut ctx);
    assert_eq!(
        array_rows(&call_sym(
            "limit",
            &[pw.clone(), x.clone(), z.clone(), t("left")],
            &mut ctx
        ))
        .join(""),
        "-1"
    );
    assert_eq!(
        array_rows(&call_sym(
            "limit",
            &[pw.clone(), x.clone(), z.clone(), t("right")],
            &mut ctx
        ))
        .join(""),
        "1"
    );
    assert_eq!(eval("limit(piecewise(x < 0, -1, x >= 0, 1), x, 0)"), "NaN");
    assert_eq!(eval("limit(piecewise(x < 0, -x, x >= 0, x^2), x, 0)"), "0");
    assert_eq!(eval("limit(piecewise(x == 0, 99, x ~= 0, x^2), x, 0)"), "0");
    assert_eq!(
        eval("limit(piecewise(x < 1, sin(x)/x, x >= 1, x + 1), x, 0)"),
        "1"
    );
    assert_eq!(eval("limit(piecewise(x < 0, 1/x, x >= 0, 5), x, Inf)"), "5");
    assert_eq!(
        eval("limit(piecewise(x < 0, 1/x, x >= 0, 5), x, -Inf)"),
        "0"
    );
}

#[test]
fn sym4_t1_piecewise_simplify_and_expand() {
    assert_eq!(
        eval("simplify(piecewise(x < 0, sin(x)^2 + cos(x)^2, x >= 0, (x^2 - 1)/(x - 1)))"),
        "piecewise(x < 0, 1, x >= 0, x + 1)"
    );
    assert_eq!(
        eval("simplify(piecewise(x < 0, sin(x)^2 + cos(x)^2, 1))"),
        "1"
    );
    assert_eq!(
        eval("expand(piecewise(x < (a + 1)^2, (x + 1)^2, (x - 1)^2))"),
        "piecewise(x < a^2 + 2*a + 1, x^2 + 2*x + 1, x^2 - 2*x + 1)"
    );
}

#[test]
fn sym4_t1_rewrite_abs_sign_heaviside() {
    let mut ctx = Context::default();
    let ax = s("abs(x)", &mut ctx);
    let sx = s("sign(x)", &mut ctx);
    let hx = s("heaviside(x)", &mut ctx);

    let ah = call_sym("rewrite", &[ax.clone(), t("heaviside")], &mut ctx);
    let ahs = array_rows(&ah).join("");
    for (pt, exp) in [("-3", "3"), ("0", "0"), ("4", "4")] {
        assert_eq!(eval_ctx(&format!("subs({ahs}, x, {pt})"), &mut ctx), exp);
    }

    let sh = call_sym("rewrite", &[sx.clone(), t("heaviside")], &mut ctx);
    assert_eq!(array_rows(&sh).join(""), "2*heaviside(x) - 1");

    let apw = call_sym("rewrite", &[ax, t("piecewise")], &mut ctx);
    assert_eq!(array_rows(&apw).join(""), "piecewise(x < 0, -x, x >= 0, x)");

    let spw = call_sym("rewrite", &[sx, t("piecewise")], &mut ctx);
    assert_eq!(
        array_rows(&spw).join(""),
        "piecewise(x < 0, -1, x == 0, 0, x > 0, 1)"
    );

    let hpw = call_sym("rewrite", &[hx, t("piecewise")], &mut ctx);
    assert_eq!(
        array_rows(&hpw).join(""),
        "piecewise(x < 0, 0, x == 0, 1/2, x > 0, 1)"
    );
}

#[test]
fn sym4_t1_rewrite_inside_piecewise() {
    let mut ctx = Context::default();
    let pw = s("piecewise(x < 0, sin(x)^2, x >= 0, tan(x))", &mut ctx);
    let r = call_sym("rewrite", &[pw, t("sincos")], &mut ctx);
    assert_eq!(
        array_rows(&r).join(""),
        "piecewise(x < 0, sin(x)^2, x >= 0, sin(x)/cos(x))"
    );
}

#[test]
fn sym4_t1_double_evaluation() {
    assert_eq!(double_val("heaviside(-1)"), (0.0, 0.0));
    assert_eq!(double_val("heaviside(0)"), (0.5, 0.0));
    assert_eq!(double_val("heaviside(2)"), (1.0, 0.0));
    assert_eq!(double_val("dirac(0)"), (f64::INFINITY, 0.0));
    assert_eq!(double_val("dirac(3)"), (0.0, 0.0));
    assert_eq!(double_val("kroneckerDelta(2, 2)"), (1.0, 0.0));
    assert_eq!(double_val("kroneckerDelta(2, 3)"), (0.0, 0.0));
    assert_eq!(double_val("rectangularPulse(0, 2, 1)"), (1.0, 0.0));
    assert_eq!(double_val("rectangularPulse(0, 2, 2)"), (0.5, 0.0));
    assert_eq!(double_val("triangularPulse(0, 1, 3, 2)"), (0.5, 0.0));
    // Direct unevaluated Func::Piecewise passed to convert::to_complex
    let pw = Expr::func(
        Func::Piecewise,
        vec![
            Expr::rel(matsym::RelOp::Gt, &Expr::pi(), &Expr::int(4)),
            Expr::int(10),
            Expr::rel(matsym::RelOp::Lt, &Expr::pi(), &Expr::int(4)),
            Expr::int(20),
        ],
    );
    assert_eq!(
        matsym::convert::to_complex(&pw, &Limits::default()).unwrap(),
        (20.0, 0.0)
    );
    // Unmatched piecewise -> NaN
    let pw_nan = Expr::func(
        Func::Piecewise,
        vec![
            Expr::rel(matsym::RelOp::Gt, &Expr::int(1), &Expr::int(2)),
            Expr::int(1),
        ],
    );
    assert!(
        matsym::convert::to_complex(&pw_nan, &Limits::default())
            .unwrap()
            .0
            .is_nan()
    );
}

#[test]
fn sym4_t1_vpa_evaluation() {
    assert_eq!(eval("vpa(heaviside(0), 6)"), "0.5");
    assert_eq!(eval("vpa(heaviside(pi - 3), 6)"), "1.0");
    assert_eq!(eval("vpa(kroneckerDelta(3, 3), 6)"), "1.0");
    assert_eq!(eval("vpa(rectangularPulse(0, 2, 1), 6)"), "1.0");
    assert_eq!(
        eval("vpa(triangularPulse(0, 1, 3, pi/2), 10)"),
        "0.7146018366"
    );
    assert_eq!(
        eval("vpa(piecewise(x < 0, sqrt(2), x >= 0, pi), 6)"),
        "piecewise(x < 0.0, 1.41421, x >= 0.0, 3.14159)"
    );
    // Concrete unevaluated piecewise with irrational condition
    let mut ctx = Context::default();
    let pw = Expr::func(
        Func::Piecewise,
        vec![
            Expr::rel(matsym::RelOp::Lt, &Expr::pi(), &Expr::int(4)),
            Expr::func(Func::Exp, vec![Expr::int(1)]),
            Expr::int(0),
        ],
    );
    let r = matsym::float::vpa_expr(&pw, 6, &ctx).unwrap();
    assert_eq!(to_matlab(&r), "2.71828");
    let _ = &mut ctx;
}

#[test]
fn sym4_t1_mcode_piecewise_and_pulses() {
    let mut ctx = Context::default();
    let names = HashMap::new();
    let lim = Limits::default();

    let pw_ow = eval_str("piecewise(x < 0, -x, x^2)", &mut ctx).unwrap();
    let code1 = matsym::mcode::array_code(&pw_ow, &names, &lim).unwrap();
    assert!(code1.contains("x<0.0"), "{code1}");
    assert!(code1.contains(".*"), "{code1}");
    assert!(code1.contains("x.^2"), "{code1}");
    assert!(!code1.contains("piecewise"), "{code1}");

    let pw_no_ow = eval_str("piecewise(x < 0, -1, x > 0, 1)", &mut ctx).unwrap();
    let code2 = matsym::mcode::array_code(&pw_no_ow, &names, &lim).unwrap();
    assert!(code2.contains("0.0./"), "{code2}");
    assert!(!code2.contains("NaN.*"), "{code2}");

    let h = eval_str("heaviside(x - 1)", &mut ctx).unwrap();
    let code_h = matsym::mcode::array_code(&h, &names, &lim).unwrap();
    assert!(
        code_h.contains(">0.0") && code_h.contains("0.5.*"),
        "{code_h}"
    );

    let rp = eval_str("rectangularPulse(1, 3, x)", &mut ctx).unwrap();
    let code_rp = matsym::mcode::array_code(&rp, &names, &lim).unwrap();
    assert!(code_rp.contains(">") && code_rp.contains("<"), "{code_rp}");
    assert!(!code_rp.contains("rectangularPulse"), "{code_rp}");

    let tp = eval_str("triangularPulse(0, 1, 2, x)", &mut ctx).unwrap();
    let code_tp = matsym::mcode::array_code(&tp, &names, &lim).unwrap();
    assert!(code_tp.contains("./"), "{code_tp}");
    assert!(!code_tp.contains("triangularPulse"), "{code_tp}");

    let kd = eval_str("kroneckerDelta(m, n)", &mut ctx).unwrap();
    let code_kd = matsym::mcode::array_code(&kd, &names, &lim).unwrap();
    assert!(code_kd.contains("=="), "{code_kd}");
}

#[test]
fn sym4_t1_piecewise_elementwise_array() {
    assert_eq!(
        eval("piecewise([x < 0, y > 0], [1, 2], [3, 4])"),
        "[piecewise(x < 0, 1, 3), piecewise(y > 0, 2, 4)]"
    );
}

#[test]
fn sym4_t1_symfuntype_and_func_roundtrip() {
    let mut ctx = Context::default();
    for (expr, expected) in [
        ("heaviside(x)", "heaviside"),
        ("dirac(x)", "dirac"),
        ("kroneckerDelta(m, n)", "kroneckerDelta"),
        ("rectangularPulse(1, 3, x)", "rectangularPulse"),
        ("triangularPulse(0, 1, 2, x)", "triangularPulse"),
        ("piecewise(x < 0, -1, 1)", "piecewise"),
    ] {
        let a = s(expr, &mut ctx);
        let out = funcs::call("symFunType", &[a], 1, &mut ctx)
            .unwrap()
            .unwrap();
        assert_eq!(out[0], Arg::Text(expected.to_string()), "{expr}");
        assert!(!Func::from_name(expected).is_named(), "{expected}");
    }
}

#[test]
fn sym4_t1_heaviside_double_direct_node() {
    let h = Expr::func(Func::Heaviside, vec![Expr::pi()]);
    assert_eq!(
        matsym::convert::to_complex(&h, &Limits::default()).unwrap(),
        (1.0, 0.0)
    );
    let h0 = Expr::func(Func::Heaviside, vec![Expr::int(0)]);
    assert_eq!(
        matsym::convert::to_complex(&h0, &Limits::default()).unwrap(),
        (0.5, 0.0)
    );
}

#[test]
fn sym4_t1_dirac_double_direct_node() {
    let d0 = Expr::func(Func::Dirac, vec![Expr::int(0)]);
    assert_eq!(
        matsym::convert::to_complex(&d0, &Limits::default()).unwrap(),
        (f64::INFINITY, 0.0)
    );
    let d1 = Expr::func(Func::Dirac, vec![Expr::int(1), Expr::int(2)]);
    assert_eq!(
        matsym::convert::to_complex(&d1, &Limits::default()).unwrap(),
        (0.0, 0.0)
    );
}

#[test]
fn sym4_t1_kronecker_delta_double_direct_node() {
    let k1 = Expr::func(Func::KroneckerDelta, vec![Expr::pi(), Expr::pi()]);
    assert_eq!(
        matsym::convert::to_complex(&k1, &Limits::default()).unwrap(),
        (1.0, 0.0)
    );
    let k0 = Expr::func(Func::KroneckerDelta, vec![Expr::pi(), Expr::int(3)]);
    assert_eq!(
        matsym::convert::to_complex(&k0, &Limits::default()).unwrap(),
        (0.0, 0.0)
    );
}

#[test]
fn sym4_t1_pulses_double_direct_nodes() {
    let rp = Expr::func(
        Func::RectangularPulse,
        vec![Expr::int(0), Expr::int(4), Expr::pi()],
    );
    assert_eq!(
        matsym::convert::to_complex(&rp, &Limits::default()).unwrap(),
        (1.0, 0.0)
    );
    let tp = Expr::func(
        Func::TriangularPulse,
        vec![Expr::int(0), Expr::int(2), Expr::int(4), Expr::int(1)],
    );
    assert_eq!(
        matsym::convert::to_complex(&tp, &Limits::default()).unwrap(),
        (0.5, 0.0)
    );
}

#[test]
fn sym4_t1_piecewise_and_or_conditions() {
    assert_eq!(
        eval("subs(piecewise(x > 0 & x < 5, 10, x <= 0 | x >= 5, 20), x, 3)"),
        "10"
    );
    assert_eq!(
        eval("subs(piecewise(x > 0 & x < 5, 10, x <= 0 | x >= 5, 20), x, -1)"),
        "20"
    );
    assert_eq!(
        eval("subs(piecewise(x > 0 & x < 5, 10, x <= 0 | x >= 5, 20), x, 5)"),
        "20"
    );
}

#[test]
fn sym4_t1_piecewise_not_condition() {
    assert_eq!(eval("subs(piecewise(~(x == 0), 1/x, 0), x, 2)"), "1/2");
    assert_eq!(eval("subs(piecewise(~(x == 0), 1/x, 0), x, 0)"), "0");
}

#[test]
fn sym4_t1_piecewise_in_condition_assumption() {
    let mut ctx = Context::default();
    assume_ty("n", "integer", false, &mut ctx);
    let cond = matsym::assume::in_cond(&Expr::sym("n"), "integer");
    let r = call_sym(
        "piecewise",
        &[
            Arg::Sym(SymArray::scalar(cond)),
            Arg::scalar_f64(1.0),
            Arg::scalar_f64(0.0),
        ],
        &mut ctx,
    );
    assert_eq!(array_rows(&r).join(""), "1");
}

#[test]
fn sym4_t1_dirac_sum_sifting() {
    assert_eq!(
        eval("int((dirac(x - 1) + 2*dirac(x - 3))*x^2, x, 0, 5)"),
        "19"
    );
}

#[test]
fn sym4_t1_heaviside_product_indefinite() {
    assert_eq!(eval("int(x*heaviside(x), x)"), "(x^2*heaviside(x))/2");
    assert_eq!(
        eval("int(cos(x)*heaviside(x - 1), x)"),
        "heaviside(x - 1)*(sin(x) - sin(1))"
    );
}

#[test]
fn sym4_t1_piecewise_limit_at_symbolic_point() {
    let mut ctx = Context::default();
    let h = s("heaviside(x - c)", &mut ctx);
    let x = s("x", &mut ctx);
    let c = s("c", &mut ctx);
    assert_eq!(
        array_rows(&call_sym(
            "limit",
            &[h.clone(), x.clone(), c.clone(), t("right")],
            &mut ctx
        ))
        .join(""),
        "1"
    );
    assert_eq!(
        array_rows(&call_sym("limit", &[h, x, c, t("left")], &mut ctx)).join(""),
        "0"
    );
}

#[test]
fn sym4_t1_piecewise_limit_parametric() {
    assert_eq!(eval("limit(piecewise(a > 0, sin(x)/x, cos(x)), x, 0)"), "1");
    assert_eq!(
        eval("limit(piecewise(a > 0, x + 2, x + 5), x, 0)"),
        "piecewise(a > 0, 2, 5)"
    );
}

#[test]
fn sym4_t1_piecewise_diff_chain_and_higher_order() {
    assert_eq!(
        eval("diff(piecewise(x < 0, x^3, x >= 0, x^4), x, 2)"),
        "piecewise(x < 0, 6*x, x > 0, 12*x^2)"
    );
}

#[test]
fn sym4_t1_rectangular_pulse_chain_diff() {
    assert_eq!(
        eval("diff(rectangularPulse(0, 2, 3*x), x)"),
        "3*dirac(3*x) - 3*dirac(3*x - 2)".replace("3*dirac(3*x)", "dirac(x)")
    );
}

#[test]
fn sym4_t1_triangular_pulse_degenerate_diff() {
    let d1 = eval("diff(triangularPulse(0, 0, 2, x), x)");
    assert!(d1.contains("dirac(x)"), "{d1}");
    assert_eq!(eval(&format!("subs({d1}, x, 1)")), "-1/2");
    let d2 = eval("diff(triangularPulse(0, 2, 2, x), x)");
    assert!(d2.contains("dirac(x - 2)"), "{d2}");
    assert_eq!(eval(&format!("subs({d2}, x, 1)")), "1/2");
}

#[test]
fn sym4_t1_piecewise_mcode_nan_branch() {
    let mut ctx = Context::default();
    let pw = eval_str("piecewise(x == 0, NaN, x ~= 0, 1/x)", &mut ctx).unwrap();
    let code = matsym::mcode::array_code(&pw, &HashMap::new(), &Limits::default()).unwrap();
    assert!(!code.contains(".*(NaN)"), "{code}");
    assert!(code.contains("0.0./"), "{code}");
}

#[test]
fn sym4_t1_simplify_special_funcs_under_assumptions() {
    let mut ctx = Context::default();
    assume_ty("x", "real", false, &mut ctx);
    assert_eq!(eval_ctx("simplify(heaviside(x^2 + 1))", &mut ctx), "1");
    assert_eq!(
        eval_ctx("simplify(kroneckerDelta(sin(x)^2 + cos(x)^2, 1))", &mut ctx),
        "1"
    );
}

#[test]
fn sym4_t1_piecewise_subs_renames_variable() {
    assert_eq!(
        eval("subs(piecewise(x < 0, -x, x >= 0, x^2), x, y)"),
        "piecewise(y < 0, -y, y >= 0, y^2)"
    );
}

#[test]
fn sym4_t1_piecewise_duplicate_condition_dropped() {
    assert_eq!(
        eval("piecewise(x < 0, 1, x < 0, 2, 3)"),
        "piecewise(x < 0, 1, 3)"
    );
}

#[test]
fn sym4_t1_kronecker_delta_nan() {
    assert_eq!(eval("kroneckerDelta(NaN, NaN)"), "0");
    assert_eq!(eval("kroneckerDelta(NaN, 0)"), "0");
}

#[test]
fn sym4_t1_dirac_limit_zero() {
    assert_eq!(eval("limit(dirac(x), x, 0)"), "0");
    assert_eq!(eval("limit(dirac(x), x, 3)"), "0");
    assert_eq!(eval("limit(kroneckerDelta(x, 0), x, 0)"), "0");
}

#[test]
fn sym4_t1_piecewise_int_with_symbolic_assumed_limits() {
    let mut ctx = Context::default();
    assume_cond("a > 0", false, &mut ctx);
    assert_eq!(
        eval_ctx("int(piecewise(x < 0, -x, x >= 0, x), x, -a, a)", &mut ctx),
        "a^2"
    );
}

#[test]
fn sym4_t1_piecewise_int_with_dirac_branch() {
    assert_eq!(
        eval("int(piecewise(x < 0, dirac(x + 1), x >= 0, x), x, -2, 2)"),
        "3"
    );
}

#[test]
fn sym4_t1_triangular_pulse_degenerate_rewrite() {
    let mut ctx = Context::default();
    let d1 = s("triangularPulse(0, 0, 2, x)", &mut ctx);
    let h1 = call_sym("rewrite", &[d1.clone(), t("heaviside")], &mut ctx);
    let h1s = array_rows(&h1).join("");
    assert_eq!(eval_ctx(&format!("subs({h1s}, x, 0)"), &mut ctx), "1/2");
    assert_eq!(eval_ctx(&format!("subs({h1s}, x, 1)"), &mut ctx), "1/2");
    let p1 = call_sym("rewrite", &[d1, t("piecewise")], &mut ctx);
    let p1s = array_rows(&p1).join("");
    assert_eq!(eval_ctx(&format!("subs({p1s}, x, 0)"), &mut ctx), "1/2");
    assert_eq!(eval_ctx(&format!("subs({p1s}, x, 1)"), &mut ctx), "1/2");

    let d2 = s("triangularPulse(0, 2, 2, x)", &mut ctx);
    let h2 = call_sym("rewrite", &[d2.clone(), t("heaviside")], &mut ctx);
    let h2s = array_rows(&h2).join("");
    assert_eq!(eval_ctx(&format!("subs({h2s}, x, 2)"), &mut ctx), "1/2");
    assert_eq!(eval_ctx(&format!("subs({h2s}, x, 1)"), &mut ctx), "1/2");
}

#[test]
fn sym4_t1_heaviside_arg_count_error() {
    assert!(err("heaviside(1, 2)").contains("Too many"));
}

#[test]
fn sym4_t1_dirac_arg_count_error() {
    assert!(err("dirac(1, 2, 3)").contains("Too many"));
}

#[test]
fn sym4_t1_kronecker_delta_arg_count_error() {
    assert!(err("kroneckerDelta(1, 2, 3)").contains("Too many"));
}

#[test]
fn sym4_t1_rectangular_pulse_broadcast_bounds() {
    assert_eq!(eval("rectangularPulse([0, 2], [2, 4], 1)"), "[1, 0]");
}

#[test]
fn sym4_t1_triangular_pulse_broadcast() {
    assert_eq!(eval("triangularPulse([-1, 0, 1])"), "[0, 1, 0]");
    assert_eq!(eval("triangularPulse(0, 2, [0, 1, 2])"), "[0, 1, 0]");
}

#[test]
fn sym4_t1_piecewise_subs_does_not_drop_symbolic_otherwise() {
    assert_eq!(
        eval("subs(piecewise(x < 0, a, b), x, y)"),
        "piecewise(y < 0, a, b)"
    );
}

#[test]
fn sym4_t1_piecewise_limit_left_right_pulse() {
    let mut ctx = Context::default();
    let rp = s("rectangularPulse(1, 3, x)", &mut ctx);
    let x = s("x", &mut ctx);
    let one = s("1", &mut ctx);
    assert_eq!(
        array_rows(&call_sym(
            "limit",
            &[rp.clone(), x.clone(), one.clone(), t("left")],
            &mut ctx
        ))
        .join(""),
        "0"
    );
    assert_eq!(
        array_rows(&call_sym("limit", &[rp, x, one, t("right")], &mut ctx)).join(""),
        "1"
    );
}

#[test]
fn sym4_t1_piecewise_vpa_symbolic_constant_cond() {
    assert_eq!(
        eval("vpa(piecewise(x < pi, 1/3, 2/3), 6)"),
        "piecewise(x < 3.14159, 0.333333, 0.666667)"
    );
}

#[test]
fn sym4_t1_dirac_sifting_removable_singularity() {
    assert_eq!(eval("int(dirac(x)*(sin(x)/x), x, -1, 1)"), "1");
}

#[test]
fn sym4_t1_heaviside_int_negative_slope() {
    assert_eq!(eval("int(heaviside(-x), x, -2, 3)"), "2");
}

#[test]
fn sym4_t1_piecewise_diff_point_only_returns_nan() {
    assert_eq!(eval("diff(piecewise(x == 0, x), x)"), "NaN");
}

#[test]
fn sym4_t1_piecewise_three_branches_subs() {
    let pw = "piecewise(x < -1, -1, -1 <= x & x <= 1, x, x > 1, 1)";
    assert_eq!(eval(&format!("subs({pw}, x, -5)")), "-1");
    assert_eq!(eval(&format!("subs({pw}, x, -1)")), "-1");
    assert_eq!(eval(&format!("subs({pw}, x, 1/2)")), "1/2");
    assert_eq!(eval(&format!("subs({pw}, x, 1)")), "1");
    assert_eq!(eval(&format!("subs({pw}, x, 5)")), "1");
}

#[test]
fn sym4_t1_piecewise_mcode_with_var_map() {
    let mut ctx = Context::default();
    let pw = eval_str("piecewise(x < 0, -x, x >= 0, x)", &mut ctx).unwrap();
    let mut names = HashMap::new();
    names.insert("x".to_string(), "in1(:,1)".to_string());
    let code = matsym::mcode::array_code(&pw, &names, &Limits::default()).unwrap();
    assert!(code.contains("in1(:,1)<0.0"), "{code}");
    assert!(code.contains("in1(:,1)>=0.0"), "{code}");
}
