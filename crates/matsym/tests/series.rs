//! t1 taylor, series (crates/matsym/src/series.rs) and symsum, symprod (crates/matsym/src/sums.rs).
//! Printed shapes follow the MathWorks taylor / series / symsum / symprod doc pages; values are
//! checked against SymPy by tool/refs/symbolic/check_cases.py on tests/cases/series.tsv (the
//! eval-form lines below repeat cases from there). Name-value options take text arguments, so they
//! go through funcs::call (eval_str has no text literals).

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

fn num(v: f64) -> Arg {
    Arg::scalar_f64(v)
}

fn call(name: &str, args: &[Arg]) -> String {
    let mut c = ctx();
    match funcs::call(name, args, 1, &mut c) {
        Some(Ok(out)) => match &out[0] {
            Arg::Sym(s) => array_rows(s).join("; "),
            _ => "non-sym".to_string(),
        },
        Some(Err(e)) => format!("error: {e}"),
        None => "unknown".to_string(),
    }
}

macro_rules! cases {
    ($($name:ident: $input:expr => $expected:expr;)*) => {
        $(
            #[test]
            fn $name() {
                assert_eq!(show($input), $expected, "{}", $input);
            }
        )*
    };
}

cases! {
    // ---- taylor (doc page shapes: descending powers at 0, (x - a)^k kept unexpanded)
    taylor_exp: "taylor(exp(x))" => "x^5/120 + x^4/24 + x^3/6 + x^2/2 + x + 1";
    taylor_sin: "taylor(sin(x))" => "x^5/120 - x^3/6 + x";
    taylor_cos: "taylor(cos(x))" => "x^4/24 - x^2/2 + 1";
    taylor_log1p: "taylor(log(1+x))" => "x^5/5 - x^4/4 + x^3/3 - x^2/2 + x";
    taylor_geometric: "taylor(1/(1-x))" => "x^5 + x^4 + x^3 + x^2 + x + 1";
    taylor_removable: "taylor(sin(x)/x)" => "x^4/120 - x^2/6 + 1";
    taylor_tan: "taylor(tan(x))" => "(2*x^5)/15 + x^3/3 + x";
    taylor_log_at_1: "taylor(log(x), x, 1)" => "x - (x - 1)^2/2 + (x - 1)^3/3 - (x - 1)^4/4 + (x - 1)^5/5 - 1";
    taylor_sqrt: "taylor(sqrt(1+x))" => "(7*x^5)/256 - (5*x^4)/128 + x^3/16 - x^2/8 + x/2 + 1";
    taylor_atan: "taylor(atan(x))" => "x^5/5 - x^3/3 + x";
    taylor_exp_gauss: "taylor(exp(-x^2))" => "x^4/2 - x^2 + 1";
    taylor_log_cos: "taylor(log(cos(x)))" => "- x^4/12 - x^2/2";
    taylor_sin_at_half_pi: "taylor(sin(x), x, pi/2)" => "(x - pi/2)^4/24 - (x - pi/2)^2/2 + 1";
    taylor_polynomial_at_1: "taylor(x^3 + 2*x, x, 1)" => "3*(x - 1)^2 + (x - 1)^3 + 5*(x - 1) + 3";
    taylor_constant_in_var: "taylor(exp(x), y)" => "exp(x)";
    taylor_parameter: "taylor(x^2 + y, x)" => "x^2 + y";
    taylor_multivariate: "taylor(sin(x)+cos(y), [x, y])" => "x^5/120 + y^4/24 - x^3/6 - y^2/2 + x + 1";
    taylor_multivariate_product: "taylor(x*exp(y), [x, y])" => "(x*y^4)/24 + (x*y^3)/6 + (x*y^2)/2 + x*y + x";
    taylor_array: "taylor([sin(x), cos(x)])" => "[x^5/120 - x^3/6 + x, x^4/24 - x^2/2 + 1]";
    // ---- series (Order relative to the leading term)
    series_sin: "series(sin(x))" => "x^5/120 - x^3/6 + x";
    series_csc: "series(1/sin(x))" => "(7*x^3)/360 + x/6 + 1/x";
    series_cot: "series(cot(x))" => "1/x - x^3/45 - x/3";
    series_double_pole: "series(exp(x)/x^2)" => "x^3/120 + x^2/24 + x/6 + 1/x + 1/x^2 + 1/2";
    series_partial_fraction: "series(1/(x*(1-x)))" => "x^4 + x^3 + x^2 + x + 1/x + 1";
    series_at_pi: "series(cos(x), x, pi)" => "(x - pi)^2/2 - (x - pi)^4/24 - 1";
    series_puiseux_sqrt: "series(sqrt(x)*exp(x))" => "x^(11/2)/120 + x^(9/2)/24 + x^(7/2)/6 + x^(5/2)/2 + x^(3/2) + x^(1/2)";
    series_puiseux_cube_root: "series(x^(1/3)/(1+x))" => "x^(13/3) - x^(16/3) - x^(10/3) + x^(7/3) - x^(4/3) + x^(1/3)";
    series_at_inf_rational: "series(x/(x+1), x, Inf)" => "1/x^2 - 1/x - 1/x^3 + 1/x^4 - 1/x^5 + 1";
    series_at_inf_exp: "series(exp(1/x), x, Inf)" => "1/x + 1/(2*x^2) + 1/(6*x^3) + 1/(24*x^4) + 1/(120*x^5) + 1";
    series_at_inf_atan: "series(atan(x), x, Inf)" => "pi/2 - 1/x + 1/(3*x^3) - 1/(5*x^5)";
    series_log_unsupported: "series(log(x))" => "error: Unable to compute a series expansion.";
    // ---- symsum indefinite: F(k+1) - F(k) = f(k)
    symsum_k: "symsum(k)" => "k^2/2 - k/2";
    symsum_k2: "symsum(k^2)" => "k^3/3 - k^2/2 + k/6";
    symsum_pow2: "symsum(2^k)" => "2^k";
    symsum_inv_square: "symsum(1/k^2)" => "-psi(1, k)";
    symsum_harmonic: "symsum(1/k)" => "psi(k)";
    // ---- symsum definite
    symsum_doc_385: "symsum(k^2, k, 0, 10)" => "385";
    symsum_bounds_no_var: "symsum(k^2, 1, 10)" => "385";
    symsum_gauss: "symsum(k, k, 1, n)" => "(n*(n + 1))/2";
    symsum_squares: "symsum(k^2, k, 1, n)" => "(n*(n + 1)*(2*n + 1))/6";
    symsum_scaled: "symsum(a*k, k, 1, n)" => "(a*n*(n + 1))/2";
    symsum_geometric_n: "symsum(2^k, k, 0, n)" => "2^(n + 1) - 1";
    symsum_telescoping_n: "symsum(1/(k*(k+1)), k, 1, n)" => "n/(n + 1)";
    symsum_vector: "symsum([k, k^2], k, 1, 5)" => "[15, 55]";
    symsum_basel: "symsum(1/k^2, k, 1, Inf)" => "pi^2/6";
    symsum_zeta4: "symsum(1/k^4, k, 1, Inf)" => "pi^4/90";
    symsum_zeta3: "symsum(1/k^3, k, 1, Inf)" => "zeta(3)";
    symsum_basel_from_2: "symsum(1/k^2, k, 2, Inf)" => "pi^2/6 - 1";
    symsum_exp_series: "symsum(x^k/factorial(k), k, 0, Inf)" => "exp(x)";
    symsum_e: "symsum(1/factorial(k), k, 0, Inf)" => "exp(1)";
    symsum_half_powers: "symsum((1/2)^k, k, 0, Inf)" => "2";
    symsum_weighted_geometric: "symsum(k^2*(1/3)^k, k, 0, Inf)" => "3/2";
    symsum_log2: "symsum((-1)^(k+1)/k, k, 1, Inf)" => "log(2)";
    symsum_telescoping_inf: "symsum(1/(k*(k+2)), k, 1, Inf)" => "3/4";
    symsum_half_integer_shifts: "symsum(1/(4*k^2-1), k, 1, Inf)" => "1/2";
    symsum_half_integer_shifts_n: "symsum(1/(4*k^2-1), k, 1, n)" => "n/(2*n + 1)";
    symsum_three_factors: "symsum(1/(k*(k+1)*(k+2)), k, 1, Inf)" => "1/4";
    symsum_symbolic_lower_bound: "symsum(1/(k*(k+1)), k, a, Inf)" => "1/a";
    symsum_pole_in_range_unevaluated: "symsum(1/(k^2-1), k, 1, Inf)" => "symsum(1/(k^2 - 1), k, 1, Inf)";
    symsum_divergent_harmonic: "symsum(1/k, k, 1, Inf)" => "Inf";
    symsum_divergent_geometric: "symsum(3^k, k, 0, Inf)" => "Inf";
    symsum_unevaluated: "symsum(sin(k), k, 1, n)" => "symsum(sin(k), k, 1, n)";
    // ---- symprod
    symprod_indefinite: "symprod(k)" => "factorial(k)";
    symprod_factorial: "symprod(k, k, 1, n)" => "factorial(n)";
    symprod_numeric: "symprod(k, k, 1, 10)" => "3628800";
    symprod_doc_half: "symprod(1 - 1/k^2, k, 2, Inf)" => "1/2";
    symprod_doc_two: "symprod(k^2/(k^2-1), k, 2, Inf)" => "2";
    symprod_constant: "symprod(2, k, 1, n)" => "2^n";
    symprod_exponent: "symprod(2^k, k, 1, n)" => "2^((n*(n + 1))/2)";
    symprod_shifted: "symprod(k+1, k, 1, n)" => "factorial(n + 1)";
    symprod_ratio: "symprod(k/(k+1), k, 1, n)" => "1/(n + 1)";
    symprod_square: "symprod(k^2, k, 1, n)" => "factorial(n)^2";
    symprod_unevaluated: "symprod(sin(k), k, 1, n)" => "symprod(sin(k), k, 1, n)";
}

// ---- name-value options and directions (funcs::call)

#[test]
fn taylor_order_option() {
    assert_eq!(
        call(
            "taylor",
            &[sym("exp(x)"), sym("x"), text("Order"), num(3.0)]
        ),
        "x^2/2 + x + 1"
    );
}

#[test]
fn taylor_order_without_var() {
    assert_eq!(
        call("taylor", &[sym("sin(x)"), text("Order"), num(8.0)]),
        "x^5/120 - x^7/5040 - x^3/6 + x"
    );
}

#[test]
fn taylor_expansion_point_option() {
    assert_eq!(
        call(
            "taylor",
            &[
                sym("log(x)"),
                sym("x"),
                text("ExpansionPoint"),
                num(1.0),
                text("Order"),
                num(3.0)
            ]
        ),
        "x - (x - 1)^2/2 - 1"
    );
}

#[test]
fn taylor_order_zero_is_zero() {
    assert_eq!(
        call("taylor", &[sym("exp(x)"), text("Order"), num(0.0)]),
        "0"
    );
}

#[test]
fn taylor_rejects_bad_order() {
    assert!(call("taylor", &[sym("exp(x)"), text("Order"), num(2.5)]).starts_with("error:"));
    assert!(call("taylor", &[sym("exp(x)"), text("Order"), num(-1.0)]).starts_with("error:"));
    assert!(call("taylor", &[sym("exp(x)"), text("Order"), num(1e6)]).starts_with("error:"));
}

#[test]
fn taylor_rejects_unknown_option_and_odd_pairs() {
    assert!(call("taylor", &[sym("exp(x)"), text("Foo"), num(1.0)]).starts_with("error:"));
    assert!(call("taylor", &[sym("exp(x)"), text("Order")]).starts_with("error:"));
}

#[test]
fn taylor_absolute_order_mode() {
    assert_eq!(
        call(
            "taylor",
            &[
                sym("cos(x)"),
                text("Order"),
                num(4.0),
                text("OrderMode"),
                text("absolute")
            ]
        ),
        "1 - x^2/2"
    );
    assert!(
        call(
            "taylor",
            &[sym("cos(x)"), text("OrderMode"), text("sideways")]
        )
        .starts_with("error:")
    );
}

#[test]
fn taylor_relative_order_mode() {
    // relative: Order counts from the first nonzero term (x^3 here): exponents 3..5
    assert_eq!(
        call(
            "taylor",
            &[
                sym("x^3*exp(x)"),
                sym("x"),
                text("Order"),
                num(3.0),
                text("OrderMode"),
                text("relative")
            ]
        ),
        "x^5/2 + x^4 + x^3"
    );
    assert_eq!(
        call(
            "taylor",
            &[sym("x^3*exp(x)"), sym("x"), text("Order"), num(3.0)]
        ),
        "0"
    );
    assert!(
        call(
            "taylor",
            &[
                sym("x*y"),
                sym("[x, y]"),
                text("OrderMode"),
                text("relative")
            ]
        )
        .starts_with("error:")
    );
}

#[test]
fn taylor_pole_and_infinity_errors() {
    assert!(show("taylor(1/x)").starts_with("error:"));
    assert!(show("taylor(exp(x), x, Inf)").starts_with("error:"));
}

#[test]
fn taylor_multivariate_point_vector() {
    assert_eq!(
        call(
            "taylor",
            &[
                sym("exp(x*y)"),
                sym("[x, y]"),
                text("ExpansionPoint"),
                sym("[1, 0]"),
                text("Order"),
                num(3.0)
            ]
        ),
        "y^2/2 + y + y*(x - 1) + 1"
    );
}

#[test]
fn series_order_option() {
    assert_eq!(
        call(
            "series",
            &[sym("1/sin(x)"), sym("x"), text("Order"), num(3.0)]
        ),
        "x/6 + 1/x"
    );
}

#[test]
fn series_direction_left_right() {
    assert_eq!(
        call(
            "series",
            &[sym("1/x"), sym("x"), text("Direction"), text("left")]
        ),
        "1/x"
    );
    assert_eq!(
        call(
            "series",
            &[
                sym("exp(x)"),
                sym("x"),
                text("Direction"),
                text("right"),
                text("Order"),
                num(2.0)
            ]
        ),
        "x + 1"
    );
    assert_eq!(
        call(
            "series",
            &[
                sym("sin(x)"),
                sym("x"),
                text("Direction"),
                text("realAxis"),
                text("Order"),
                num(2.0)
            ]
        ),
        "x"
    );
}

#[test]
fn series_rejects_bad_direction() {
    assert!(
        call(
            "series",
            &[sym("exp(x)"), sym("x"), text("Direction"), text("up")]
        )
        .starts_with("error:")
    );
}

#[test]
fn series_expansion_point_option() {
    assert_eq!(
        call(
            "series",
            &[
                sym("exp(x)"),
                sym("x"),
                text("ExpansionPoint"),
                num(1.0),
                text("Order"),
                num(2.0)
            ]
        ),
        "exp(1) + exp(1)*(x - 1)"
    );
}

#[test]
fn series_rejects_several_variables() {
    assert!(call("series", &[sym("x*y"), sym("[x, y]")]).starts_with("error:"));
}

#[test]
fn symsum_rejects_text_and_bad_bounds() {
    assert!(call("symsum", &[sym("k"), text("k")]).starts_with("error:"));
    assert!(call("symsum", &[sym("k"), sym("k"), sym("[1, 2, 3]")]).starts_with("error:"));
    assert!(call("symsum", &[]).starts_with("error:"));
}

#[test]
fn symsum_bounds_vector() {
    assert_eq!(
        call("symsum", &[sym("k^2"), sym("k"), sym("[0, 10]")]),
        "385"
    );
    assert_eq!(call("symsum", &[sym("k"), sym("[1, 4]")]), "10");
}

#[test]
fn symsum_empty_range_is_zero() {
    assert_eq!(show("symsum(k, k, 5, 4)"), "0");
}

#[test]
fn symprod_empty_range_is_one() {
    assert_eq!(show("symprod(k, k, 5, 4)"), "1");
}

// ---- direct API

#[test]
fn api_taylor_expr_matches_builtin() {
    let c = ctx();
    let f = eval_str("cos(x)", &mut ctx()).unwrap().data[0].clone();
    let t = matsym::series::taylor_expr(&f, "x", &Expr::int(0), 3, &c).unwrap();
    assert_eq!(to_matlab(&t), "1 - x^2/2");
}

#[test]
fn api_series_expr_at_inf() {
    let c = ctx();
    let f = eval_str("1/(x-1)", &mut ctx()).unwrap().data[0].clone();
    let t = matsym::series::series_expr(&f, "x", &Expr::inf(), 3, 0, &c).unwrap();
    assert_eq!(to_matlab(&t), "1/x + 1/x^2 + 1/x^3");
}

#[test]
fn api_antidifference_polynomial_times_geometric() {
    let c = ctx();
    let f = eval_str("k*2^k", &mut ctx()).unwrap().data[0].clone();
    let a = matsym::sums::antidifference(&f, "k", &c).unwrap().unwrap();
    // F(k+1) - F(k) = k*2^k checked by value at k = 5: F(6) - F(5) = 5*32
    let k6 = subs::subs_map(&a, &[(Expr::sym("k"), Expr::int(6))]).unwrap();
    let k5 = subs::subs_map(&a, &[(Expr::sym("k"), Expr::int(5))]).unwrap();
    assert_eq!(to_matlab(&sub(&k6, &k5)), "160");
}

#[test]
fn api_sum_definite_none_for_unknown() {
    let c = ctx();
    let f = eval_str("sin(k)", &mut ctx()).unwrap().data[0].clone();
    let r = matsym::sums::sum_definite(&f, "k", &Expr::int(1), &Expr::sym("n"), &c).unwrap();
    assert!(r.is_none());
}

#[test]
fn cancel_flag_stops_taylor_and_symsum() {
    let mut c = ctx();
    c.cancel.store(true, Ordering::Relaxed);
    let r = funcs::call("taylor", &[sym("exp(x)")], 1, &mut c).unwrap();
    assert!(matches!(r, Err(SymError::Cancelled)));
    let r = funcs::call(
        "symsum",
        &[sym("k"), sym("k"), sym("1"), sym("5")],
        1,
        &mut c,
    )
    .unwrap();
    assert!(matches!(r, Err(SymError::Cancelled)));
}

#[test]
fn big_numeric_range_uses_closed_form() {
    assert_eq!(show("symsum(k, k, 1, 1000000)"), "500000500000");
    assert_eq!(show("symsum(1/2^k, k, 0, Inf)"), "2");
}

// ---- fix round 1 (reviewer F1, F4, F9, F10, F11, F13, F15, F22)
#[test]
fn series_order_zero_returns_zero() {
    assert_eq!(
        call("series", &[sym("x"), sym("x"), text("Order"), num(0.0)]),
        "0"
    );
    assert_eq!(
        call("series", &[sym("1/x"), sym("x"), text("Order"), num(0.0)]),
        "0"
    );
}

#[test]
fn leading_term_beyond_search_cap() {
    assert_eq!(show("series(x^30, x)"), "x^30");
    assert_eq!(
        call(
            "taylor",
            &[sym("x^50"), sym("x"), text("OrderMode"), text("relative")]
        ),
        "x^50"
    );
    assert_eq!(
        call(
            "taylor",
            &[
                sym("x^50"),
                sym("x"),
                text("OrderMode"),
                text("relative"),
                text("Order"),
                num(1.0)
            ]
        ),
        "x^50"
    );
}

#[test]
fn repeated_linear_factor_stays_unevaluated() {
    assert_eq!(
        show("symsum(1/(k^2*(k+1)), k)"),
        "symsum(1/(k^2*(k + 1)), k)"
    );
}

#[test]
fn telescoping_with_pole_in_range_unevaluated() {
    assert_eq!(
        show("symsum(1/(k*(k+1)), k, -2, Inf)"),
        "symsum(1/(k*(k + 1)), k, -2, Inf)"
    );
    assert_eq!(show("symsum(1/(k*(k+1)), k, 1, Inf)"), "1");
}

#[test]
fn multivariate_taylor_rejects_non_polynomial_coefficients() {
    assert_eq!(
        show("taylor(x/y, [x, y])"),
        "error: Unable to compute a Taylor expansion."
    );
    assert_eq!(
        show("taylor(exp(x)*y, [x, y])"),
        "(x^4*y)/24 + (x^3*y)/6 + (x^2*y)/2 + x*y + y"
    );
}

#[test]
fn exp_series_head_evaluates_factorials() {
    assert_eq!(show("symsum(x^k/factorial(k), k, 1, Inf)"), "exp(x) - 1");
    assert_eq!(show("symsum(1/factorial(k), k, 0, 3)"), "8/3");
}

#[test]
fn puiseux_away_from_zero_and_at_inf() {
    assert_eq!(show("series(1/sqrt(x), x, Inf)"), "1/x^(1/2)");
    assert_eq!(show("series(sqrt(x-1), x, 1)"), "(x - 1)^(1/2)");
    assert_eq!(show("series(1/sqrt(x)+1/x, x, Inf)"), "1/x^(1/2) + 1/x");
}

#[test]
fn gosper_factorial_terms() {
    assert_eq!(show("symsum(k*factorial(k), k)"), "factorial(k)");
    assert_eq!(show("symsum((k^2+k+1)*factorial(k), k)"), "k*factorial(k)");
    assert_eq!(
        show("symsum(k*factorial(k), k, 0, n)"),
        "factorial(n + 1) - 1"
    );
    assert_eq!(show("symsum(factorial(k), k)"), "symsum(factorial(k), k)");
}
