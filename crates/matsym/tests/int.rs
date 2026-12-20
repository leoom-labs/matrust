//! i1 int and vpaintegral (crates/matsym/src/integrate.rs). Printed shapes from the MathWorks int and
//! vpaintegral doc pages; antiderivatives are checked by diff(int(f)) - f at 3 real points, definite
//! values against mpmath (30 digits, tool/ref-python.sh; the generating checker is
//! tool/refs/symbolic/check_cases.py). Name-value arguments go through funcs::call (eval_str has no
//! text literals).

use std::sync::atomic::Ordering;

use matsym::funcs::{self, Arg};
use matsym::*;

fn ctx() -> Context {
    Context::default()
}

fn show(text: &str) -> String {
    match eval_str(text, &mut ctx()) {
        Ok(a) => array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

fn sa(text: &str) -> SymArray {
    eval_str(text, &mut ctx()).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn sym(text: &str) -> Arg {
    Arg::Sym(sa(text))
}

fn text(t: &str) -> Arg {
    Arg::Text(t.to_string())
}

fn call(name: &str, args: &[Arg]) -> Result<String, SymError> {
    let out = funcs::call(name, args, 1, &mut ctx()).expect("registered")?;
    match &out[0] {
        Arg::Sym(s) => Ok(array_rows(s).join("; ")),
        other => Ok(format!("{other:?}")),
    }
}

fn value(text: &str) -> (f64, f64) {
    let s = sa(text);
    convert::to_complex(&s.data[0], &Limits::default()).unwrap_or_else(|e| panic!("{text}: {e}"))
}

/// `e` at x = p in doubles (sec, acoth, ... rewritten through exp and log first).
fn at(e: &Expr, p: i64) -> (f64, f64) {
    let c = ctx();
    let r = simplify::rewrite_expr(e, "exp", &c).unwrap();
    let r = simplify::rewrite_expr(&r, "log", &c).unwrap();
    let v = subs::subs_map(&r, &[(Expr::sym("x"), Expr::rational(p, 100))]).unwrap();
    convert::to_complex(&v, &Limits::default()).unwrap_or_else(|e| panic!("{v:?}: {e}"))
}

/// diff(int(f, x), x) - f vanishes at three real points.
fn check_anti(f: &str) {
    let r = show(&format!("int({f})"));
    assert!(
        !r.starts_with("int(") && !r.starts_with("error"),
        "{f}: {r}"
    );
    let res = sa(&format!("diff(int({f}), x) - ({f})")).data[0].clone();
    let fe = sa(f).data[0].clone();
    for p in [55, 70, 85] {
        let (re, im) = at(&res, p);
        let (fr, fi) = at(&fe, p);
        let scale = 1.0 + fr.hypot(fi);
        assert!(
            re.hypot(im) < 1e-10 * scale,
            "{f} at {p}/100: residual {re} {im}"
        );
    }
}

fn close(text: &str, want: f64, tol: f64) {
    let (re, im) = value(text);
    assert!(
        (re - want).abs() <= tol * want.abs().max(1.0) && im.abs() <= tol,
        "{text}: {re} {im}, want {want}"
    );
}

macro_rules! shape {
    ($($name:ident: $input:expr => $want:expr;)*) => {$(
        #[test]
        fn $name() {
            assert_eq!(show($input), $want, "{}", $input);
        }
    )*};
}

macro_rules! anti {
    ($($name:ident: $f:expr;)*) => {$(
        #[test]
        fn $name() {
            check_anti($f);
        }
    )*};
}

// ---- doc-page shapes (int, vpaintegral)
shape! {
    doc_indefinite_rational: "int(-2*x/(1+x^2)^2)" => "1/(x^2 + 1)";
    doc_other_variable: "int(x/(1+z^2), z)" => "x*atan(z)";
    doc_definite_parts: "int(x*log(1+x), 0, 1)" => "1/4";
    doc_vector_limits: "int(2*x, [sin(t), 1])" => "cos(t)^2";
    doc_matrix_elementwise: "int([exp(t), exp(a*t)])" => "[exp(t), exp(a*t)/a]";
    doc_unevaluated: "int(sin(sinh(x)))" => "int(sin(sinh(x)), x)";
    doc_piecewise_power: "int(x^t, x)" => "piecewise(t == -1, log(x), t ~= -1, x^(t + 1)/(t + 1))";
    doc_pole_nan: "int(1/x, -1, 1)" => "NaN";
    doc_vpaintegral: "vpaintegral(x^2, 0, 1)" => "0.333333";
    table_sin: "int(sin(x))" => "-cos(x)";
    table_linear_arg: "int(cos(2*x+1))" => "sin(2*x + 1)/2";
    table_tan: "int(tan(x))" => "-log(cos(x))";
    table_log: "int(log(x))" => "x*log(x) - x";
    table_atan: "int(atan(x))" => "x*atan(x) - log(x^2 + 1)/2";
    table_exp_scaled: "int(exp(3*x))" => "exp(3*x)/3";
    table_pow_const_base: "int(2^x)" => "2^x/log(2)";
    table_dirac: "int(dirac(x))" => "heaviside(x)";
    power_rule: "int(x^2)" => "x^3/3";
    power_reciprocal: "int(1/x)" => "log(x)";
    power_linear_base: "int((x+1)^5)" => "(x + 1)^6/6";
    rational_atan: "int(1/(1+x^2))" => "atan(x)";
    rational_double_root: "int(x/(x+1)^2)" => "log(x + 1) + 1/(x + 1)";
    rational_log_derivative: "int(x^2/(1+x^3))" => "log(x^3 + 1)/3";
    sqrt_asin: "int(1/sqrt(1-x^2))" => "asin(x)";
    sqrt_asinh: "int(1/sqrt(x^2+1))" => "asinh(x)";
    parts_x_exp: "int(x*exp(x))" => "x*exp(x) - exp(x)";
    exp_sin: "int(exp(x)*sin(x))" => "(exp(x)*(sin(x) - cos(x)))/2";
    trig_sec_sq: "int(sec(x)^2)" => "tan(x)";
    subst_exp_square: "int(x*exp(x^2))" => "exp(x^2)/2";
    subst_log_log: "int(1/(x*log(x)))" => "log(log(x))";
    undefined_function: "int(f(x))" => "int(f(x), x)";
    constant_integrand: "int(sym(5))" => "5*x";
    constant_symbol_var: "int(a, x)" => "a*x";
    definite_sin: "int(sin(x), 0, pi)" => "2";
    definite_inf_exp: "int(exp(-x), 0, Inf)" => "1";
    definite_both_inf: "int(1/(1+x^2), -Inf, Inf)" => "pi";
    definite_endpoint_log: "int(log(x), 0, 1)" => "-1";
    definite_endpoint_sqrt: "int(1/sqrt(x), 0, 1)" => "2";
    definite_oscillating_decay: "int(exp(-x)*sin(x), 0, Inf)" => "1/2";
    definite_symbolic_limits: "int(t^2, t, 0, a)" => "a^3/3";
    definite_equal_limits: "int(exp(x^3), 2, 2)" => "0";
    definite_pole_inf: "int(1/x^2, -1, 1)" => "Inf";
    definite_endpoint_pole: "int(1/x, 0, 1)" => "Inf";
    definite_tan_pole: "int(tan(x), 0, 2)" => "NaN";
    definite_unevaluated: "int(sin(sinh(x)), 0, 1)" => "int(sin(sinh(x)), x, 0, 1)";
    definite_matrix: "int([x, x^2], 0, 1)" => "[1/2, 1/3]";
    error_logical: "int(x > 1)" => "error: Unable to integrate a logical expression. Use a symbolic expression or function.";
    error_too_many: "int(x, x, 0, 1, 2)" => "error: Too many input arguments.";
    error_limit_vector: "int(x, [0, 1, 2])" => "error: Integration limits must be a vector with two elements.";
    error_vpaintegral_no_limits: "vpaintegral(x^2)" => "error: vpaintegral needs integration limits: vpaintegral(f, a, b) or vpaintegral(f, x, a, b).";
    error_vpaintegral_symbolic: "vpaintegral(a*x, 0, 1)" => "error: Unable to evaluate the integrand numerically: it must depend only on the integration variable.";
}

// ---- antiderivatives: diff(int(f)) == f at three points
anti! {
    anti_cot: "cot(x)";
    anti_sec: "sec(x)";
    anti_csc: "csc(x)";
    anti_asin: "asin(x)";
    anti_acos: "acos(x)";
    anti_acot: "acot(x)";
    anti_sinh: "sinh(2*x)";
    anti_tanh: "tanh(x)";
    anti_coth: "coth(x)";
    anti_sech: "sech(x)";
    anti_csch: "csch(x)";
    anti_asinh: "asinh(x)";
    anti_acosh: "acosh(x + 2)";
    anti_atanh: "atanh(x/2)";
    anti_acoth: "acoth(x + 2)";
    anti_abs: "abs(x)";
    anti_poly_trig: "x^2*sin(x)";
    anti_poly_exp: "x^3*exp(2*x)";
    anti_poly_cosh: "x^2*cosh(x)";
    anti_x_log: "x^2*log(x)";
    anti_log_square: "log(x)^2";
    anti_x_atan: "x*atan(x)";
    anti_x_acot: "x*acot(x)";
    anti_atan_over_x2: "atan(x)/x^2";
    anti_exp_cos: "exp(2*x)*cos(3*x)";
    anti_sin_power_even: "sin(x)^4";
    anti_cos_power_odd: "cos(x)^5";
    anti_sin_cos_mixed: "sin(x)^2*cos(x)^2";
    anti_sin_cos_odd: "sin(x)^3*cos(x)^2";
    anti_tan_power: "tan(x)^4";
    anti_sec_power: "sec(x)^5";
    anti_tan_sec: "tan(x)^2*sec(x)^3";
    anti_tan_odd_sec: "tan(x)^3*sec(x)^2";
    anti_quadratic_complex_roots: "1/(x^2+2*x+5)";
    anti_quadratic_real_roots: "(2*x+1)/(x^2-3*x+2)";
    anti_partial_fractions_cubic: "1/(x^3+1)";
    anti_partial_fractions_quartic: "x/(x^4+5*x^2+4)";
    anti_polynomial_division: "x^4/(x^2+1)";
    anti_sqrt_quadratic: "sqrt(x^2+2*x+3)";
    anti_sqrt_negative_lead: "sqrt(3-2*x-x^2)";
    anti_inv_sqrt_shifted: "1/sqrt(x^2+4*x+8)";
    anti_subst_trig: "cos(x)*exp(sin(x))";
    anti_subst_radical: "x/sqrt(1-x^2)";
    anti_subst_exp: "exp(x)/(1+exp(x))";
    anti_merged_exp: "exp(x)*exp(2*x)*x";
    anti_expand_product: "(x+1)*(x^2-2)";
}

// ---- definite values against mpmath (30 digits)
#[test]
fn definite_atan_value() {
    // mpmath.quad(1/(x^2+4), [0, 2]) = 0.39269908169872415480783042291 = pi/8
    assert_eq!(show("int(1/(x^2+4), 0, 2)"), "pi/8");
    close("int(1/(x^2+4), 0, 2)", std::f64::consts::FRAC_PI_8, 1e-14);
}

#[test]
fn definite_x_log_value() {
    // mpmath.quad(x*log(x), [1, e]) = 2.09726402473266255680760686514
    close("int(x*log(x), 1, exp(1))", 2.097_264_024_732_663, 1e-14);
}

#[test]
fn definite_log_ratio_value() {
    // mpmath.quad(1/(x^2-1), [2, 3]) = 0.202732554054082190989006557732
    close("int(1/(x^2-1), 2, 3)", 0.202_732_554_054_082_2, 1e-14);
}

#[test]
fn definite_gamma_like_value() {
    assert_eq!(show("int(x^2*exp(-x), 0, Inf)"), "2");
}

#[test]
fn definite_reversed_limits_negate() {
    assert_eq!(show("int(x^2, 3, 0)"), "-9");
}

#[test]
fn definite_reversed_pole_sign() {
    assert_eq!(show("int(1/x^2, 1, -1)"), "-Inf");
}

#[test]
fn definite_negative_side_log() {
    // int(1/(x - 2), 0, 1) = -log(2)
    close("int(1/(x-2), 0, 1)", -std::f64::consts::LN_2, 1e-14);
}

#[test]
fn definite_crossing_pole_nan() {
    assert_eq!(show("int(1/(x-2), 1, 3)"), "NaN");
}

#[test]
fn definite_half_line_power() {
    assert_eq!(show("int(1/x^3, 1, Inf)"), "1/2");
    assert_eq!(show("int(log(x)/x^2, 1, Inf)"), "1");
}

#[test]
fn definite_symbolic_variable_limit() {
    assert_eq!(show("int(sin(x), x, 0, t)"), "1 - cos(t)");
}

// ---- name-value arguments
#[test]
fn hold_keeps_unevaluated() {
    let r = call("int", &[sym("sin(x)"), text("Hold"), Arg::logical(true)]).unwrap();
    assert_eq!(r, "int(sin(x), x)");
    let r = call(
        "int",
        &[
            sym("x^2"),
            sym("x"),
            sym("0"),
            sym("1"),
            text("Hold"),
            Arg::logical(true),
        ],
    )
    .unwrap();
    assert_eq!(r, "int(x^2, x, 0, 1)");
}

#[test]
fn hold_false_evaluates() {
    let r = call("int", &[sym("sin(x)"), text("hold"), Arg::logical(false)]).unwrap();
    assert_eq!(r, "-cos(x)");
}

#[test]
fn ignore_analytic_constraints_power() {
    let r = call(
        "int",
        &[
            sym("x^t"),
            sym("x"),
            text("IgnoreAnalyticConstraints"),
            Arg::logical(true),
        ],
    )
    .unwrap();
    assert_eq!(r, "x^(t + 1)/(t + 1)");
}

#[test]
fn ignore_special_cases_accepted() {
    let r = call(
        "int",
        &[sym("x"), text("IgnoreSpecialCases"), Arg::logical(true)],
    )
    .unwrap();
    assert_eq!(r, "x^2/2");
}

#[test]
fn principal_value_not_supported() {
    let e = call(
        "int",
        &[
            sym("1/x"),
            sym("-1"),
            sym("1"),
            text("PrincipalValue"),
            Arg::logical(true),
        ],
    )
    .unwrap_err();
    assert_eq!(e.to_string(), "'PrincipalValue' is not supported yet.");
    let r = call(
        "int",
        &[
            sym("x"),
            sym("0"),
            sym("1"),
            text("PrincipalValue"),
            Arg::logical(false),
        ],
    )
    .unwrap();
    assert_eq!(r, "1/2");
}

#[test]
fn unknown_option_error() {
    let e = call("int", &[sym("x"), text("Steps"), Arg::scalar_f64(3.0)]).unwrap_err();
    assert_eq!(
        e.to_string(),
        "'Steps' is not a valid name-value argument of int."
    );
    let e = call("int", &[sym("x"), text("Hold")]).unwrap_err();
    assert_eq!(e.to_string(), "Name-value argument 'Hold' needs a value.");
}

#[test]
fn double_arguments_promote() {
    let r = call(
        "int",
        &[sym("x^2"), Arg::scalar_f64(0.0), Arg::scalar_f64(3.0)],
    )
    .unwrap();
    assert_eq!(r, "9");
    assert_eq!(call("int", &[Arg::scalar_f64(2.0)]).unwrap(), "2*x");
}

// ---- vpaintegral (values from mpmath.quad)
#[test]
fn vpaintegral_gaussian() {
    // mpmath.quad(exp(-x^2), [-inf, inf]) = 1.77245385090551602729816748334
    assert_eq!(show("vpaintegral(exp(-x^2), -Inf, Inf)"), "1.77245");
    close(
        "vpaintegral(exp(-x^2), -Inf, Inf)",
        1.772_453_850_905_516,
        1e-6,
    );
}

#[test]
fn vpaintegral_sinc_like() {
    // mpmath.quad(sin(x)/x, [1, 2]) = 0.659329906435511833635366834375
    close("vpaintegral(sin(x)/x, 1, 2)", 0.659_329_906_435_511_8, 1e-6);
}

#[test]
fn vpaintegral_reltol() {
    let r = call(
        "vpaintegral",
        &[
            sym("exp(-x)*cos(x)"),
            sym("x"),
            sym("0"),
            sym("Inf"),
            text("RelTol"),
            Arg::scalar_f64(1e-10),
        ],
    )
    .unwrap();
    assert_eq!(r, "0.5");
    let r = call(
        "vpaintegral",
        &[
            sym("x^3"),
            sym("0"),
            sym("1"),
            text("AbsTol"),
            Arg::scalar_f64(1e-12),
        ],
    )
    .unwrap();
    assert_eq!(r, "0.25");
}

#[test]
fn vpaintegral_reversed_and_half_line() {
    close("vpaintegral(x^2, 1, 0)", -1.0 / 3.0, 1e-6);
    // mpmath.quad(1/(1+x^2), [-inf, 0]) = pi/2
    close(
        "vpaintegral(1/(1+x^2), -Inf, 0)",
        std::f64::consts::FRAC_PI_2,
        1e-6,
    );
}

#[test]
fn vpaintegral_rewritten_functions() {
    // mpmath.quad(sec(x), [0, 1]) = 1.22619117088351707081306096479
    close("vpaintegral(sec(x), 0, 1)", 1.226_191_170_883_517, 1e-6);
}

#[test]
fn vpaintegral_complex_integrand() {
    let (re, im) = value("vpaintegral(exp(1i*x), 0, pi)");
    assert!(re.abs() < 1e-6 && (im - 2.0).abs() < 1e-6, "{re} {im}");
}

#[test]
fn vpaintegral_max_evaluations() {
    let e = call(
        "vpaintegral",
        &[
            sym("sin(1/x)"),
            sym("0.001"),
            sym("1"),
            text("MaxFunctionEvaluations"),
            Arg::scalar_f64(30.0),
        ],
    )
    .unwrap_err();
    assert!(
        e.to_string()
            .starts_with("Unable to reach the requested tolerance"),
        "{e}"
    );
}

// ---- bounds and cancellation
#[test]
fn cancel_flag_stops() {
    let mut c = ctx();
    c.cancel.store(true, Ordering::Relaxed);
    let e = funcs::call("int", &[sym("x*exp(x)")], 1, &mut c)
        .unwrap()
        .unwrap_err();
    assert_eq!(e, SymError::Cancelled);
}

#[test]
fn deep_integrand_no_overflow() {
    let mut t = "x".to_string();
    for _ in 0..100 {
        t = format!("sin({t})");
    }
    let r = show(&format!("int({t})"));
    assert!(
        r.starts_with("int(") || r.starts_with("error"),
        "{}",
        &r[..40.min(r.len())]
    );
}

#[test]
fn large_power_bounded() {
    let r = show("int(x^100*exp(x))");
    assert!(!r.starts_with("error"), "{r}");
    let r = show("int((x^2+1)^200)");
    assert!(!r.is_empty());
}

// ---- symbolic functions stay symbolic functions; default variable = first argument
#[test]
fn symfun_result_is_symfun() {
    let f = symfun::SymFun::new(vec![std::sync::Arc::from("x")], sa("x^2"))
        .unwrap()
        .into_value();
    let out = funcs::call("int", &[Arg::Sym(f)], 1, &mut ctx())
        .unwrap()
        .unwrap();
    let Arg::Sym(r) = &out[0] else { panic!("sym") };
    let sf = symfun::SymFun::of(r).expect("symfun");
    assert_eq!(sf.args, vec![std::sync::Arc::<str>::from("x")]);
    assert_eq!(array_rows(r).join("; "), "x^3/3");
}

#[test]
fn symfun_default_var_is_first_argument() {
    let f = symfun::SymFun::new(
        vec![std::sync::Arc::from("y"), std::sync::Arc::from("x")],
        sa("x*y"),
    )
    .unwrap()
    .into_value();
    let out = funcs::call("int", &[Arg::Sym(f)], 1, &mut ctx())
        .unwrap()
        .unwrap();
    let Arg::Sym(r) = &out[0] else { panic!("sym") };
    assert_eq!(array_rows(r).join("; "), "(x*y^2)/2");
}

#[test]
fn budget_bounds_hard_integrand() {
    // no rule fits: the search stops within the rule budget and returns the unevaluated form
    let t = std::time::Instant::now();
    let r = show("int(exp(x^2)*sin(x^3)/(x^5 + x + 1))");
    assert!(r.starts_with("int("), "{r}");
    assert!(t.elapsed().as_secs() < 20);
}

// ---- fix round 1 (review rev1): poles, endpoint sides, removable log zeros, real-only rules
fn not_finite(r: &str) -> bool {
    r == "Inf" || r == "-Inf" || r == "NaN" || r.starts_with("int(")
}

#[test]
fn fix_f17_pole_beyond_sample_range_half_line() {
    // pole at 1000 on [0, Inf): the integral diverges to +Inf
    assert_eq!(show("int(1/(x-1000)^2, 0, Inf)"), "Inf");
    assert_eq!(show("int(1/(x^2-2000*x+1000000), 0, Inf)"), "Inf");
}

#[test]
fn fix_f6_unevaluable_pole_is_not_finite() {
    let r = show("int(1/(x-asinh(1))^2, 0, 1)");
    assert!(not_finite(&r), "{r}");
}

#[test]
fn fix_f7_endpoint_pole_side() {
    assert_eq!(show("int(1/x^2, -1, 0)"), "Inf");
    assert_eq!(show("int(1/x^2, 0, 1)"), "Inf");
    assert_eq!(show("int(1/x^2, 0, -1)"), "-Inf");
}

#[test]
fn fix_f10_sign_near_pole() {
    assert_eq!(show("int(1/x^2 - 2, -1, 1)"), "Inf");
    assert_eq!(show("int(1/x, -1, 1)"), "NaN");
}

#[test]
fn fix_f8_removable_log_zero() {
    // mpmath: quad(log(x^2), [-1, 0, 1]) = -4
    assert_eq!(show("int(log(x^2), -1, 1)"), "-4");
}

#[test]
fn fix_f5_abs_complex_shift_not_by_real_rule() {
    let r = show("int(abs(x+1i), x, 0, 1)");
    if !r.starts_with("int(") {
        // mpmath: quad(sqrt(x^2+1), [0, 1]) = 1.14779357469631903...
        close(&r, 1.147_793_574_696_319, 1e-12);
    }
    let r = show("int(abs(x+1i), x)");
    assert!(!r.contains("abs(x + 1i)*(x + 1i)"), "{r}");
}

#[test]
fn fix_f1_degenerate_quadratic_sqrt() {
    let r = show("int(1/sqrt(x^2), -2, -1)");
    if !r.starts_with("int(") {
        close(&r, std::f64::consts::LN_2, 1e-12);
    }
}

#[test]
fn fix_f9_empty_tolerance_errors() {
    let r = call(
        "vpaintegral",
        &[
            sym("x"),
            sym("0"),
            sym("1"),
            text("RelTol"),
            Arg::Sym(sa("sym([])")),
        ],
    );
    assert!(r.is_err(), "{r:?}");
}

anti! {
    anti_fix_asech: "asech(x)";
    anti_fix_asec_shift: "asec(x + 2)";
    anti_fix_acsc_shift: "acsc(x + 2)";
    anti_fix_acsch: "acsch(2*x)";
}

#[test]
fn fix_f11_asech_shape() {
    // differentiates back to asech on x < 0 too (mpmath at -2, -3, -4; stage-2 review)
    assert_eq!(
        show("int(asech(x))"),
        "x*asech(x) - atan((1/x - 1)^(1/2)*(1/x + 1)^(1/2))"
    );
}
