//! c8: subs/compose/children/symvar through `eval_str` (values beyond the cases file).

use matsym::{Context, array_rows, eval_str};

fn ev(s: &str) -> String {
    let mut ctx = Context::default();
    match eval_str(s, &mut ctx) {
        Ok(a) => array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

#[test]
fn subs_reevaluates_functions() {
    assert_eq!(ev("subs(sin(x) + exp(y), [x, y], [pi, 0])"), "1");
}
#[test]
fn subs_array_values_into_two_variables() {
    assert_eq!(ev("subs(x + y, x, [1, 2])"), "[y + 1, y + 2]");
}
#[test]
fn subs_symbolic_array_in_array_out() {
    assert_eq!(ev("subs([x, y; x*y, 1], x, 2)"), "[  2, y]; [2*y, 1]");
}
#[test]
fn subs_default_variable_closest_to_x() {
    assert_eq!(ev("subs(a + w, 1)"), "a + 1");
}
#[test]
fn subs_no_variables() {
    assert_eq!(ev("subs(sym(5), 2)"), "5");
}
#[test]
fn subs_bad_count() {
    assert!(ev("subs(x, [x, y], [1, 2, 3])").starts_with("error: Inputs 2 and 3"));
}
#[test]
fn compose_default_variables() {
    assert_eq!(ev("compose(1/(1 + x^2), sin(y))"), "1/(sin(y)^2 + 1)");
}
#[test]
fn children_sum_printed_order() {
    assert_eq!(ev("children(y + x^2 - 3)"), "[x^2, y, -3]");
}
#[test]
fn symvar_n_more_than_available() {
    assert_eq!(ev("symvar(x + y, 5)"), "[x, y]");
}
#[test]
fn symvar_n_zero() {
    assert_eq!(ev("size(symvar(x + y, 0))"), "[1, 0]");
}
#[test]
fn compose_doc_examples() {
    // Doc compose page: f = 1/(1 + x^2), g = sin(y), h = x^t, p = exp(-y/u).
    assert_eq!(ev("compose(1/(1 + x^2), sin(y), t)"), "1/(sin(t)^2 + 1)");
    assert_eq!(ev("compose(x^t, sin(y), x, z)"), "sin(z)^t");
    assert_eq!(ev("compose(x^t, sin(y), t, z)"), "x^sin(z)");
    assert_eq!(ev("compose(x^t, exp(-y/u), x, y, z)"), "exp(-z/u)^t");
    assert_eq!(ev("compose(x^t, exp(-y/u), t, u, z)"), "x^exp(-y/z)");
}
#[test]
fn subs_reevaluates_named_builtins() {
    // sinc(0) = 1 (SymPy sinc(0)); nthroot(-8, 3) = -2 (real root).
    assert_eq!(ev("subs(sinc(x), x, 0)"), "1");
    assert_eq!(ev("subs(nthroot(x, 3), x, -8)"), "-2");
    assert_eq!(ev("subs(f(x) + sinc(x), x, 0)"), "f(0) + 1");
}
#[test]
fn subs_and_has_sub_sums_and_products() {
    // SymPy: (x + y + z).subs(x + z, t) = t + y; (x*y*z).subs(x*z, t) = t*y.
    assert_eq!(ev("subs(x + y + z, x + z, t)"), "t + y");
    assert_eq!(ev("subs(x*y*z, x*z, t)"), "t*y");
    assert_eq!(ev("subs(sin(x + y + z), y + z, 1)"), "sin(x + 1)");
    assert_eq!(ev("has(x + y + z, x + z)"), "1");
    assert_eq!(ev("has(x*y*z, y*z)"), "1");
    assert_eq!(ev("has(x + y, x + z)"), "0");
    assert_eq!(ev("has(x*y, x*y*z)"), "0");
}
