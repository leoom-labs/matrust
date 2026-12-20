//! c3 elementary functions: errors, bounds, array shapes and logical outputs. Values are in
//! tests/cases/elem.tsv (checked against SymPy by tool/refs/symbolic/check_cases.py).

use std::sync::atomic::Ordering;

use matsym::funcs::{self, Arg};
use matsym::*;

fn ctx() -> Context {
    Context::default()
}

fn sa(text: &str) -> SymArray {
    eval_str(text, &mut ctx()).unwrap()
}

/// Printed rows with the printer's column padding removed.
fn rows(text: &str) -> String {
    let t = array_rows(&sa(text)).join("; ");
    let t = t
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    t.replace("[ ", "[")
}

fn err(text: &str) -> String {
    eval_str(text, &mut ctx()).unwrap_err().to_string()
}

fn call(name: &str, args: &[Arg]) -> Result<Vec<Arg>, SymError> {
    funcs::call(name, args, 1, &mut ctx()).expect("registered")
}

fn logical(a: &Arg) -> (Vec<usize>, Vec<bool>) {
    match a {
        Arg::Logical { dims, data } => (dims.clone(), data.clone()),
        other => panic!("not logical: {other:?}"),
    }
}

#[test]
fn factorial_is_bounded() {
    let e = eval_str("factorial(sym(10^7))", &mut ctx()).unwrap_err();
    assert!(matches!(e, SymError::NumberTooLarge { .. }), "{e:?}");
    // A tighter bit limit also stops nchoosek and gamma.
    let mut c = ctx();
    c.limits.max_bits = 64;
    assert!(matches!(
        eval_str("factorial(sym(30))", &mut c),
        Err(SymError::NumberTooLarge { .. })
    ));
    assert!(matches!(
        eval_str("nchoosek(sym(200), 100)", &mut c),
        Err(SymError::NumberTooLarge { .. })
    ));
    assert!(matches!(
        eval_str("gamma(sym(101/2))", &mut c),
        Err(SymError::NumberTooLarge { .. })
    ));
    assert_eq!(rows("factorial(sym(20))"), "2432902008176640000");
}

#[test]
fn cancel_flag_stops_elementwise_work() {
    let mut c = ctx();
    let a = Arg::Sym(eval_str("[x, y, 1]", &mut c).unwrap());
    c.cancel.store(true, Ordering::Relaxed);
    let r = funcs::call("sin", &[a], 1, &mut c).unwrap();
    assert_eq!(r.unwrap_err(), SymError::Cancelled);
}

#[test]
fn shapes_follow_the_argument() {
    let s = sa("sin(sym([0, pi/2; pi, x]))");
    assert_eq!(s.dims, vec![2, 2]);
    assert_eq!(array_rows(&s).join("; "), "[0,      1]; [0, sin(x)]");
    match &call("exp", &[Arg::Sym(SymArray::empty(0, 3))]).unwrap()[0] {
        Arg::Sym(e) => assert_eq!(e.dims, vec![0, 3]),
        other => panic!("{other:?}"),
    }
    // Scalar expansion in two-argument forms, both sides.
    assert_eq!(rows("mod(sym(7), [2, 3, 4])"), "[1, 1, 3]");
    assert_eq!(rows("atan2([1; -1], sym(1))"), "[pi/4]; [-pi/4]");
    assert_eq!(rows("max(sym([1, 5; 7, 2]), [4; 3])"), "[4, 5]; [7, 3]");
    assert_eq!(
        err("mod(sym([1, 2, 3]), [1, 2])"),
        "Arrays have incompatible sizes for this operation."
    );
}

#[test]
fn reductions_and_sort() {
    assert_eq!(rows("max(sym([1, 5; 7, 2]))"), "[7, 5]");
    assert_eq!(rows("min(sym([1, 5; 7, 2]))"), "[1, 2]");
    assert_eq!(rows("max(sym([3, pi, 1]))"), "pi");
    assert_eq!(rows("sort(sym([3, 1; 2, 5]))"), "[2, 1]; [3, 5]");
    let d = call(
        "sort",
        &[Arg::Sym(sa("[2, exp(1), 3]")), Arg::Text("descend".into())],
    )
    .unwrap();
    match &d[0] {
        Arg::Sym(s) => assert_eq!(array_rows(s).join("; "), "[3, exp(1), 2]"),
        other => panic!("{other:?}"),
    }
    assert!(call("sort", &[Arg::Sym(sa("[2, 1]")), Arg::Text("up".into())]).is_err());
}

#[test]
fn comparison_errors() {
    let msg = "Input arguments must be convertible to floating-point numbers.";
    assert_eq!(err("max(x, 1)"), msg);
    assert_eq!(err("min(sym([1, x]))"), msg);
    assert_eq!(err("sort(sym([y, 1]))"), msg);
    // Constants too close to tell apart in f64 are refused, not guessed.
    assert_eq!(err("max(pi, pi + 1/10^12)"), msg);
    assert_eq!(err("max(sym(1i), 2)"), msg);
}

#[test]
fn argument_count_and_domain_errors() {
    assert_eq!(err("sin(sym(1), 2)"), "Too many input arguments.");
    assert_eq!(err("log(sym(2), 8)"), "Too many input arguments.");
    assert_eq!(err("mod(sym(1))"), "Not enough input arguments.");
    assert_eq!(
        err("nthroot(sym(8), 1/2)"),
        "Second argument must be a nonzero integer."
    );
    assert_eq!(
        err("nthroot(sym(-16), 4)"),
        "If X is negative, N must be an odd integer."
    );
    assert_eq!(
        err("nchoosek(sym(5), [1, 2])"),
        "K must be an integer scalar."
    );
}

#[test]
fn logical_outputs() {
    let a = Arg::Sym(sa("[1, Inf, NaN, x, pi]"));
    assert_eq!(
        logical(&call("isnan", std::slice::from_ref(&a)).unwrap()[0]),
        (vec![1, 5], vec![false, false, true, false, false])
    );
    assert_eq!(
        logical(&call("isinf", std::slice::from_ref(&a)).unwrap()[0]).1,
        vec![false, true, false, false, false]
    );
    assert_eq!(
        logical(&call("isfinite", &[a]).unwrap()[0]).1,
        vec![true, false, false, false, true]
    );
    let m = Arg::Sym(sa("[1, 0; 2, 3]"));
    assert_eq!(
        logical(&call("all", std::slice::from_ref(&m)).unwrap()[0]),
        (vec![1, 2], vec![true, false])
    );
    assert_eq!(logical(&call("any", &[m]).unwrap()[0]).1, vec![true, true]);
    let v = Arg::Sym(sa("[symtrue, symfalse]"));
    assert_eq!(
        logical(&call("all", std::slice::from_ref(&v)).unwrap()[0]).1,
        vec![false]
    );
    assert_eq!(logical(&call("any", &[v]).unwrap()[0]).1, vec![true]);
    assert!(call("all", &[Arg::Sym(sa("[x, 1]"))]).is_err());
}

#[test]
fn doubles_and_logicals_promote() {
    let d = Arg::Double {
        dims: vec![1, 2],
        re: vec![0.5, -1.0],
        im: None,
    };
    match &call("asin", &[d]).unwrap()[0] {
        Arg::Sym(s) => assert_eq!(array_rows(s).join("; "), "[pi/6, -pi/2]"),
        other => panic!("{other:?}"),
    }
    let l = Arg::Logical {
        dims: vec![1, 2],
        data: vec![true, false],
    };
    match &call("exp", &[l]).unwrap()[0] {
        Arg::Sym(s) => assert_eq!(array_rows(s).join("; "), "[exp(1), 1]"),
        other => panic!("{other:?}"),
    }
    assert!(call("sin", &[Arg::Text("x".into())]).is_err());
}

#[test]
fn parity_and_unevaluated_forms() {
    assert_eq!(rows("sin(-x - y)"), "-sin(x + y)");
    assert_eq!(rows("cos(-3*x)"), "cos(3*x)");
    assert_eq!(rows("sin(2/7*pi)"), "sin((2*pi)/7)");
    assert_eq!(rows("acos(-x)"), "pi - acos(x)");
    assert_eq!(rows("floor(pi + 1/10^12)"), "3");
    assert_eq!(rows("round(sym(1/2))"), "1");
    // log(exp(x)) needs assumptions (c8): it stays.
    assert_eq!(rows("log(exp(x))"), "log(exp(x))");
}

// --- c3 review fixes (rev1 F2, F5, F7, F12, F19)

#[test]
fn rounding_does_not_trust_cancelled_f64() {
    // true value 8.08...: 10^16*pi rounds away the fraction in f64, which gave 7
    let t = rows("floor(sym(10)^16*pi - 31415926535897932 + pi*sqrt(sym(6)))");
    assert!(t == "8" || t.starts_with("floor("), "{t}");
    assert_eq!(rows("floor(sym(pi))"), "3");
    assert_eq!(rows("round(sqrt(sym(2))*100)"), "141");
}

#[test]
fn class_tests_see_inf_inside_constant_sums() {
    let a = Arg::Sym(sa("[Inf + 1i, 2 - Inf*1i, 1 + 2i]"));
    assert_eq!(
        logical(&call("isinf", std::slice::from_ref(&a)).unwrap()[0]).1,
        vec![true, true, false]
    );
    assert_eq!(
        logical(&call("isfinite", &[a]).unwrap()[0]).1,
        vec![false, false, true]
    );
}

#[test]
fn nchoosek_estimate_counts_k_factorial() {
    // C(2000, 1000) has about 1994 bits
    let mut c = ctx();
    c.limits.max_bits = 2100;
    let v = eval_str("nchoosek(sym(2000), 1000)", &mut c).unwrap();
    assert!(
        array_rows(&v)[0].starts_with("2048151626989"),
        "{:?}",
        array_rows(&v)
    );
}

#[test]
fn gamma_huge_half_integer_is_an_error_not_a_panic() {
    assert!(matches!(
        eval_str("gamma(sym(-18446744073709551615)/2)", &mut ctx()),
        Err(SymError::NumberTooLarge { .. })
    ));
}

#[test]
fn all_any_of_constant_expressions() {
    assert_eq!(rows("all(-sym(Inf))"), "1");
    assert_eq!(rows("all(sqrt(sym(2)))"), "1");
}

#[test]
fn truth_of_exact_number_relations() {
    // Exact rationals: 2 == 2, 1/3 < 1/2, 3 >= 4 is false; x == 2 cannot be decided.
    let t = |s: &str| matsym::elem::truth(&sa(s).data[0]);
    assert!(t("2 == 2").unwrap());
    assert!(t("1/3 < 1/2").unwrap());
    assert!(!t("3 >= 4").unwrap());
    assert!(!t("1/3 == 1/2").unwrap());
    let err = t("x == 2").unwrap_err().to_string();
    assert!(err.contains("Unable to prove"), "{err}");
}
