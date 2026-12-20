//! l1 limit (crates/matsym/src/limit.rs). Printed shapes from the MathWorks limit doc page; values
//! checked against SymPy's limit (tool/ref-python.sh tool/refs/symbolic/check_cases.py, which runs
//! tests/cases/limit.tsv). One-sided calls take text arguments, so they go through funcs::call
//! (eval_str has no text literals).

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

fn sym(text: &str) -> Arg {
    Arg::Sym(eval_str(text, &mut ctx()).unwrap_or_else(|e| panic!("{text}: {e}")))
}

fn text(t: &str) -> Arg {
    Arg::Text(t.to_string())
}

fn call(args: &[Arg]) -> String {
    let mut c = ctx();
    match funcs::call("limit", args, 1, &mut c) {
        Some(Ok(out)) => match &out[0] {
            Arg::Sym(s) => array_rows(s).join("; "),
            _ => "non-sym".to_string(),
        },
        Some(Err(e)) => format!("error: {e}"),
        None => "unknown".to_string(),
    }
}

/// limit(f, x, a, side) with every argument as MATLAB text.
fn side(f: &str, x: &str, a: &str, s: &str) -> String {
    call(&[sym(f), sym(x), sym(a), text(s)])
}

macro_rules! lim {
    ($($name:ident: $input:literal => $want:literal;)*) => {
        $(
            #[test]
            fn $name() {
                assert_eq!(show($input), $want, "{}", $input);
            }
        )*
    };
}

macro_rules! one_sided {
    ($($name:ident: $f:literal, $a:literal, $s:literal => $want:literal;)*) => {
        $(
            #[test]
            fn $name() {
                assert_eq!(side($f, "x", $a, $s), $want, "limit({}, x, {}, '{}')", $f, $a, $s);
            }
        )*
    };
}

// ---- doc page examples (printed as on the page)
lim! {
    doc_sin_x_over_x: "limit(sin(x)/x, x, 0)" => "1";
    doc_derivative_quotient: "limit((sin(x+h)-sin(x))/h, h, 0)" => "cos(x)";
    doc_two_sided_mismatch_nan: "limit(1/x, x, 0)" => "NaN";
    doc_vector_input: "limit([(1+a/x)^x, exp(-x)], x, Inf)" => "[exp(a), 0]";
    doc_compound_interest_sin: "limit(x*(1+a/x)^x*sin(3/x), x, Inf)" => "3*exp(a)";
}

// ---- syntax forms
lim! {
    form_default_var_at_zero: "limit(sin(x)/x)" => "1";
    form_point_only: "limit(x^2, 3)" => "9";
    form_other_symbol_kept: "limit(x^2 + y, x, 2)" => "y + 4";
    form_constant: "limit(5, x, 1)" => "5";
    form_free_variable: "limit(y^2, x, 0)" => "y^2";
    form_matrix_elementwise: "limit([sin(x)/x, 1/x^2; x, exp(-1/x^2)], x, 0)" => "[1, Inf]; [0,   0]";
}

// ---- indeterminate forms at a point
lim! {
    pt_e_limit: "limit((1+x)^(1/x), x, 0)" => "exp(1)";
    pt_e_limit_param: "limit((1+a*x)^(1/x), x, 0)" => "exp(a)";
    pt_x_log_x: "limit(x*log(x), x, 0)" => "0";
    pt_x_pow_x: "limit(x^x, x, 0)" => "1";
    pt_flat_exp: "limit(exp(-1/x^2), x, 0)" => "0";
    pt_flat_exp_over_power: "limit(exp(-1/x^2)/x^10, x, 0)" => "0";
    pt_one_minus_cos: "limit((1-cos(x))/x^2, x, 0)" => "1/2";
    pt_x_minus_sin: "limit((x - sin(x))/x^3, x, 0)" => "1/6";
    pt_tan_minus_x: "limit((tan(x) - x)/x^3, x, 0)" => "1/3";
    pt_exp_second_order: "limit((exp(x) - 1 - x)/x^2, x, 0)" => "1/2";
    pt_exponential_difference: "limit((3^x - 2^x)/x, x, 0)" => "log(3) - log(2)";
    pt_log1p: "limit(log(1+x)/x, x, 0)" => "1";
    pt_asin: "limit(asin(x)/x, x, 0)" => "1";
    pt_param_sin: "limit(sin(a*x)/x, x, 0)" => "a";
    pt_removable: "limit((x^3-8)/(x-2), x, 2)" => "12";
    pt_cos_over_sin2: "limit((cos(x) - 1)/sin(x)^2, x, 0)" => "-1/2";
    pt_even_pole: "limit(1/x^2, x, 0)" => "Inf";
    pt_even_pole_neg: "limit(-1/x^2, x, 0)" => "-Inf";
    pt_odd_pole_nan: "limit(1/(x-1), x, 1)" => "NaN";
    pt_tan_pole_nan: "limit(tan(x), x, pi/2)" => "NaN";
    pt_exp_inv_nan: "limit(exp(1/x), x, 0)" => "NaN";
    pt_abs_ratio_nan: "limit(abs(x)/x, x, 0)" => "NaN";
    pt_abs_continuous: "limit(abs(x), x, 0)" => "0";
}

// ---- growth at infinity and nested exp/log (Gruntz)
lim! {
    inf_e: "limit((1+1/x)^x, x, Inf)" => "exp(1)";
    inf_e_minus: "limit((1+1/x)^x, x, -Inf)" => "exp(1)";
    inf_e6: "limit((1+2/x)^(3*x), x, Inf)" => "exp(6)";
    inf_log_over_x: "limit(log(x)^5/x, x, Inf)" => "0";
    inf_power_vs_exp: "limit(x^100*exp(-x), x, Inf)" => "0";
    inf_exp_vs_power: "limit(exp(x)/x^10, x, Inf)" => "Inf";
    inf_gruntz_thesis_1: "limit(exp(x)*(exp(1/x - exp(-x)) - exp(1/x)), x, Inf)" => "-1";
    inf_gruntz_thesis_2: "limit(exp(exp(x))/exp(exp(x-exp(-x))), x, Inf)" => "exp(1)";
    inf_log_log: "limit(log(log(x)*x)/log(x), x, Inf)" => "1";
    inf_exp_log2: "limit(exp(log(x)^2)/x^3, x, Inf)" => "Inf";
    inf_rational: "limit((x^2+1)/(2*x^2-3), x, Inf)" => "1/2";
    inf_rational_minus: "limit((x^3+1)/(x^2-3), x, -Inf)" => "-Inf";
    inf_atan: "limit(atan(x), x, Inf)" => "pi/2";
    inf_atan_minus: "limit(atan(x), x, -Inf)" => "-pi/2";
    inf_tanh_minus: "limit(tanh(x), x, -Inf)" => "-1";
    inf_sqrt_difference: "limit(sqrt(x^2+x)-x, x, Inf)" => "1/2";
    inf_x_root_x: "limit(x^(1/x), x, Inf)" => "1";
    inf_cosh: "limit(cosh(x)/exp(x), x, Inf)" => "1/2";
    inf_exp_shift: "limit(exp(x+exp(-x)) - exp(x), x, Inf)" => "1";
    inf_log_ratio: "limit(log(x)/log(x^2+1), x, Inf)" => "1/2";
    inf_two_pow_minus: "limit(2^x, x, -Inf)" => "0";
}

// ---- oscillation
lim! {
    osc_sin_inf_nan: "limit(sin(x), x, Inf)" => "NaN";
    osc_sin_over_x_zero: "limit(sin(x)/x, x, Inf)" => "0";
    osc_x_sin_inv: "limit(x*sin(1/x), x, 0)" => "0";
    osc_sin_inv_nan: "limit(sin(1/x), x, 0)" => "NaN";
    osc_unbounded_nan: "limit(x*sin(x), x, Inf)" => "NaN";
    osc_plus_growth: "limit(x + sin(x), x, Inf)" => "Inf";
    osc_damped: "limit(exp(-x)*sin(x), x, Inf)" => "0";
}

// ---- one-sided (doc page: 'right' / 'left')
one_sided! {
    side_doc_right: "1/x", "0", "right" => "Inf";
    side_doc_left: "1/x", "0", "left" => "-Inf";
    side_exp_inv_right: "exp(1/x)", "0", "right" => "Inf";
    side_exp_inv_left: "exp(1/x)", "0", "left" => "0";
    side_abs_right: "abs(x)/x", "0", "right" => "1";
    side_abs_left: "abs(x)/x", "0", "left" => "-1";
    side_atan_inv_right: "atan(1/x)", "0", "right" => "pi/2";
    side_atan_inv_left: "atan(1/x)", "0", "left" => "-pi/2";
    side_log_right: "log(x)", "0", "right" => "-Inf";
    side_tan_left: "tan(x)", "pi/2", "left" => "Inf";
    side_tan_right: "tan(x)", "pi/2", "right" => "-Inf";
    side_cubic_pole_left: "1/(x-1)^3", "1", "left" => "-Inf";
    side_sqrt_right: "sqrt(x)*log(x)", "0", "right" => "0";
    side_case_insensitive: "1/x", "0", "Right" => "Inf";
}

#[test]
fn side_flat_exp_matches_both() {
    assert_eq!(side("exp(-1/x^2)", "x", "0", "left"), "0");
    assert_eq!(side("exp(-1/x^2)", "x", "0", "right"), "0");
}

// ---- errors and unevaluated results
#[test]
fn error_bad_direction() {
    assert!(side("1/x", "x", "0", "up").starts_with("error: Invalid argument 'up'"));
}

#[test]
fn error_variable_not_symbol() {
    let r = call(&[sym("x^2"), sym("x + 1"), sym("0")]);
    assert_eq!(r, "error: Limit variable must be a symbolic variable.");
}

#[test]
fn error_point_not_scalar() {
    assert_eq!(
        show("limit(x, x, [1 2])"),
        "error: Limit point must be a scalar."
    );
}

#[test]
fn error_too_many_inputs() {
    assert_eq!(
        call(&[sym("x"), sym("x"), sym("0"), sym("1")]),
        "error: Too many input arguments."
    );
}

#[test]
fn unevaluated_jump_function() {
    assert_eq!(show("limit(floor(x), x, 1)"), "limit(floor(x), x, 1)");
}

#[test]
fn unevaluated_undefined_function() {
    assert_eq!(show("limit(f(x), x, Inf)"), "limit(f(x), x, Inf)");
}

#[test]
fn cancel_flag_stops_limit() {
    let mut c = ctx();
    let f = eval_str("exp(x)*(exp(1/x - exp(-x)) - exp(1/x))", &mut c).unwrap();
    c.cancel.store(true, Ordering::Relaxed);
    let r = funcs::call("limit", &[Arg::Sym(f), sym("x"), sym("Inf")], 1, &mut c);
    assert!(matches!(r, Some(Err(SymError::Cancelled))));
}

#[test]
fn budget_bounds_towers() {
    // a deep exp tower: either a value or the unevaluated form, never a hang or a panic
    let r = show("limit(exp(exp(exp(exp(exp(x)))))/exp(exp(exp(exp(exp(x - 1))))), x, Inf)");
    assert!(!r.starts_with("error"), "{r}");
}

#[test]
fn endpoint_limit_api() {
    let c = ctx();
    let f = eval_str("x*log(x)", &mut ctx()).unwrap().data[0].clone();
    let v = matsym::limit::endpoint_limit(&f, "x", &Expr::int(0), 1, &c).unwrap();
    assert_eq!(to_matlab(&v), "0");
    let g = eval_str("atan(1/x)", &mut ctx()).unwrap().data[0].clone();
    let l = matsym::limit::limit_one_sided(&g, "x", &Expr::int(0), -1, &c).unwrap();
    assert_eq!(l.map(|e| to_matlab(&e)).as_deref(), Some("-pi/2"));
}

// ---- definite integrals use the one-sided limit at their endpoints
lim! {
    int_x_log_x: "int(x*log(x), 0, 1)" => "-1/4";
    int_log: "int(log(x), 0, 1)" => "-1";
    int_exp_decay: "int(x^2*exp(-x), 0, Inf)" => "2";
    int_log_over_square: "int(log(x)/x^2, 1, Inf)" => "1";
    int_whole_line: "int(1/(1+x^2), -Inf, Inf)" => "pi";
}

// ---- assumptions decide symbolic signs (doc page: assume(n > 0), limit(x^n, x, 0, 'right') = 0)
fn with(conds: &str) -> Context {
    let mut c = Context::default();
    eval_str_value(&format!("{conds}; x"), &mut c).expect("assume");
    c
}

fn call_in(c: &mut Context, args: &[Arg]) -> String {
    match funcs::call("limit", args, 1, c) {
        Some(Ok(out)) => match &out[0] {
            Arg::Sym(s) => array_rows(s).join("; "),
            _ => "non-sym".to_string(),
        },
        Some(Err(e)) => format!("error: {e}"),
        None => "unknown".to_string(),
    }
}

#[test]
fn assume_doc_power_right() {
    let mut c = with("assume(n > 0)");
    assert_eq!(
        call_in(&mut c, &[sym("x^n"), sym("x"), sym("0"), text("right")]),
        "0"
    );
}

#[test]
fn assume_negative_power_right() {
    let mut c = with("assume(n < 0)");
    assert_eq!(
        call_in(&mut c, &[sym("x^n"), sym("x"), sym("0"), text("right")]),
        "Inf"
    );
}

#[test]
fn assume_positive_slope() {
    let mut c = with("assume(a > 0)");
    assert_eq!(call_in(&mut c, &[sym("a*x"), sym("x"), sym("Inf")]), "Inf");
    let mut d = with("assume(a > 0)");
    assert_eq!(
        call_in(&mut d, &[sym("exp(-a*x)"), sym("x"), sym("Inf")]),
        "0"
    );
}

#[test]
fn unknown_sign_stays_unevaluated() {
    assert_eq!(show("limit(a*x, x, Inf)"), "limit(a*x, x, Inf)");
}

#[test]
fn simplify_retry_pythagoras() {
    assert_eq!(show("limit(sin(x)^2 + cos(x)^2, x, Inf)"), "1");
}

// ---- fix round 1 regressions (review rev1)

#[test]
fn fix_f10_gamma_pole_not_finite() {
    // gamma(0) is a pole: x*gamma(x) -> 1 (SymPy limit(x*gamma(x), x, 0) = 1)
    // and must not substitute 0*gamma(0) = 0; without a gamma Laurent series it stays undetermined
    let r = show("limit(x*gamma(x), x, 0)");
    assert!(r == "1" || r.starts_with("limit("), "{r}");
}

#[test]
fn fix_f3_acot_jump_at_zero() {
    let x = sym("x");
    let z = sym("0");
    assert_eq!(
        call(&[sym("acot(x)"), x.clone(), z.clone(), text("left")]),
        "-pi/2"
    );
    assert_eq!(
        call(&[sym("acot(x)"), x.clone(), z.clone(), text("right")]),
        "pi/2"
    );
    assert_eq!(show("limit(acot(x), x, 0)"), "NaN");
}

#[test]
fn fix_f9_reversed_infinite_bound() {
    // int(f, x, Inf, b) = -int(f, x, b, Inf): b is approached from the right
    assert_eq!(show("int(exp(-x), x, Inf, 0)"), "-1");
}

#[test]
fn fix_f13_unknown_base_order_keeps_pole() {
    // the true limit is Inf; past the series cap it must stay undetermined, never 1
    let r = show("limit(1 + exp(-x)/(exp(-30*x) + exp(-31*x)), x, Inf)");
    assert!(r == "Inf" || r.starts_with("limit("), "{r}");
}

#[test]
fn fix_f5_exp_of_log_folds_to_power() {
    assert_eq!(show("limit(exp(2*log(x))/x^2, x, Inf)"), "1");
    assert_eq!(show("limit(exp(x + 3*log(x))/(x^3*exp(x)), x, Inf)"), "1");
}

#[test]
fn fix_f14_convergent_trig_factor_kept() {
    assert_eq!(show("limit(sin(x)*sin(1/x), x, Inf)"), "0");
}

#[test]
fn fix_f11_complex_trig_not_bounded() {
    assert_eq!(show("limit(cos(1i*x)/x, x, Inf)"), "Inf");
}

#[test]
fn fix_f7_log_exp_principal_branch() {
    let r = show("limit(log(exp(1i*x))/x, x, Inf)");
    assert!(r == "0" || r.starts_with("limit("), "{r}");
    assert_eq!(show("limit(log(exp(2*x))/x, x, Inf)"), "2");
}

#[test]
fn fix_f8_unevaluated_keeps_direction() {
    let (f, x, one) = (sym("floor(x)^gamma(x)*f(x)"), sym("x"), sym("1"));
    let l = call(&[f.clone(), x.clone(), one.clone(), text("left")]);
    let r = call(&[f, x, one, text("right")]);
    assert!(l.starts_with("limit(") && l.ends_with(", Left)"), "{l}");
    assert!(r.starts_with("limit(") && r.ends_with(", Right)"), "{r}");
}
