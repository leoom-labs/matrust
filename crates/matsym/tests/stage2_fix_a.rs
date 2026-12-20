//! Stage-2 whole-stage review, calculus fixes (s2fa_*): diff, int, vpaintegral, limit, series,
//! symsum/symprod. Expected values: SymPy/mpmath through tool/ref-python.sh
//! (tool/refs/symbolic/stage2_fix_a.py prints every reference used here). `syms x real`.

use matsym::funcs::{self, Arg};
use matsym::*;

fn ctx() -> Context {
    let mut c = Context::default();
    assume::assume_type(&Expr::sym("x"), "real", false, &mut c).expect("assume x real");
    c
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

/// double(...) of an expression text as (re, im).
fn val(text: &str) -> (f64, f64) {
    let s = eval_str(text, &mut ctx()).unwrap_or_else(|e| panic!("{text}: {e}"));
    convert::to_complex(&s.data[0], &Limits::default()).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn close(got: (f64, f64), want: (f64, f64), tol: f64, what: &str) {
    let d = (got.0 - want.0).hypot(got.1 - want.1);
    let s = 1.0 + want.0.hypot(want.1);
    assert!(d <= tol * s, "{what}: got {got:?}, want {want:?}");
}

#[test]
fn s2fa_diff_abs_complex_argument() {
    // SymPy (x real): diff(Abs(x + I), x) = x/sqrt(x**2 + 1); 0 at x = 0
    let d = show("diff(abs(x+1i),x)");
    assert!(!d.contains("sign"), "{d}");
    close(val(&format!("subs({d},x,0)")), (0.0, 0.0), 1e-14, "x = 0");
    let want = 2.0 / 5f64.sqrt();
    close(val(&format!("subs({d},x,2)")), (want, 0.0), 1e-14, "x = 2");
    // real argument keeps sign(u)*u'
    assert_eq!(show("diff(abs(x+1),x)"), "sign(x + 1)");
}

#[test]
fn s2fa_diff_asech_on_cut() {
    // mpmath: diff(asech, -2) = +0.288675134594813i
    let d = show("diff(asech(x),x)");
    close(
        val(&format!("subs({d},x,-2)")),
        (0.0, 0.288_675_134_594_812_9),
        1e-13,
        "x = -2",
    );
    // 0 < x < 1: -1/(x*sqrt(1 - x^2)); x = 1/2 gives -4/sqrt(3)
    let want = -4.0 / 3f64.sqrt();
    close(
        val(&format!("subs({d},x,1/2)")),
        (want, 0.0),
        1e-13,
        "x = 1/2",
    );
}

#[test]
fn s2fa_int_asech_differentiates_back() {
    // mpmath: diff(t*asech(t) - atan(sqrt(1/t - 1)*sqrt(1/t + 1))) - asech(t) = 0 at -2, -3, -4
    let f = show("int(asech(x),x)");
    assert!(!f.starts_with("int("), "{f}");
    let g = show(&format!("diff({f},x) - asech(x)"));
    for p in ["-2", "-3", "-4", "1/2", "3"] {
        close(val(&format!("subs({g},x,{p})")), (0.0, 0.0), 1e-12, p);
    }
}

#[test]
fn s2fa_int_offset_pole_outside() {
    // mpmath quad(1/(t + 1e-12), [0, 1]) = log(10^12 + 1) = 27.6310211159295...
    let r = show("int(1/(x+sym(10)^(-12)),x,0,1)");
    close(val(&r), (27.631_021_115_929_55, 0.0), 1e-13, &r);
}

#[test]
fn s2fa_int_scaled_pole_is_nan() {
    // SymPy: limit(log(x)/10**9, x, 0, '+') = -oo; both halves diverge with opposite signs
    assert_eq!(show("int(1/(10^9*x),x,-1,1)"), "NaN");
    assert_eq!(show("int(1/(10^9*x),x,0,1)"), "Inf");
}

#[test]
fn s2fa_int_sec2_periodic_poles() {
    // SymPy: limit(tan(x), x, pi/2, '-') = oo; sec(x)^2 >= 0 on [0, 2048*pi]
    assert_eq!(show("int(sec(x)^2,x,0,2048*sym(pi))"), "Inf");
    assert_eq!(show("int(tan(x),x,0,1)"), "-log(cos(1))");
}

#[test]
fn s2fa_int_log_cut_crossing() {
    // mpmath quad(1j/(1j*t - 1), [-1, 1]) = -pi*1i/2
    let r = show("int(1i/(1i*x-1),x,-1,1)");
    close(val(&r), (0.0, -std::f64::consts::FRAC_PI_2), 1e-14, &r);
    // reversed limits flip the sign
    let r = show("int(1i/(1i*x-1),x,1,-1)");
    close(val(&r), (0.0, std::f64::consts::FRAC_PI_2), 1e-14, &r);
}

#[test]
fn s2fa_vpaintegral_huge_scale() {
    // mpmath quad(10**200*t**1000, [0, 1]) = 9.99000999000999e196
    let r = call(
        "vpaintegral",
        &[sym("sym(10)^200*x^1000"), sym("x"), sym("0"), sym("1")],
    );
    let v = val(&r);
    assert!((v.0 / 9.990_009_990_009_99e196 - 1.0).abs() < 1e-6, "{r}");
}

#[test]
fn s2fa_limit_branch_cut_side() {
    // SymPy: limit(sqrt(-1 - I*x), x, 0, '+') = -I; from the left the principal value I
    let r = call(
        "limit",
        &[sym("sqrt(-1-1i*x)"), sym("x"), sym("0"), text("right")],
    );
    assert_eq!(r, "-1i");
    let l = call(
        "limit",
        &[sym("sqrt(-1-1i*x)"), sym("x"), sym("0"), text("left")],
    );
    assert_eq!(l, "1i");
    let r = call(
        "limit",
        &[sym("log(-1-1i*x)"), sym("x"), sym("0"), text("right")],
    );
    close(val(&r), (0.0, -std::f64::consts::PI), 1e-14, &r);
}

#[test]
fn s2fa_limit_unbounded_oscillation() {
    // mpmath: exp(-t)/sin(t) -> 1 along a = 2*pi*n + exp(-a), -> 0 along 2*pi*n + pi/2: no limit
    assert_eq!(show("limit(exp(-x)/sin(x),x,Inf)"), "NaN");
    // bounded denominators still go to 0
    assert_eq!(show("limit(exp(-x)/(2+sin(x)),x,Inf)"), "0");
}

#[test]
fn s2fa_limit_cancelling_oscillations() {
    // SymPy: limit(sin(x + pi) + sin(x), x, oo) = 0
    assert_eq!(show("limit(sin(x+sym(pi))+sin(x),x,Inf)"), "0");
    assert_eq!(show("limit(sin(x),x,Inf)"), "NaN");
}

#[test]
fn s2fa_series_direction_abs() {
    // SymPy: series(1 + Abs(x), x, 0, 2, dir='+') = 1 + x
    let r = call(
        "series",
        &[
            sym("1+abs(x)"),
            sym("x"),
            sym("0"),
            text("Order"),
            sym("2"),
            text("Direction"),
            text("right"),
        ],
    );
    assert_eq!(r, "x + 1");
    let l = call(
        "series",
        &[
            sym("1+abs(x)"),
            sym("x"),
            sym("0"),
            text("Order"),
            sym("2"),
            text("Direction"),
            text("left"),
        ],
    );
    assert_eq!(l, "1 - x");
}

#[test]
fn s2fa_series_high_valuation() {
    // SymPy: series(x**201, x, 0, 207) = x**201 (relative order from the leading term)
    assert_eq!(show("series(x^201,x)"), "x^201");
    let r = call(
        "taylor",
        &[sym("x^201"), sym("x"), text("OrderMode"), text("relative")],
    );
    assert_eq!(r, "x^201");
    // absolute Order 6: x^201 is zero through x^5
    assert_eq!(show("taylor(x^201,x)"), "0");
}

#[test]
fn s2fa_symsum_floor_unevaluated() {
    // SymPy: summation(floor(k/2)/(k*(k - 1)), (k, 2, 2)) = 1/2, (k, 2, 3) = 2/3
    let r = show("symsum(floor(k/2)/(k*(k-1)),k)");
    assert!(r.starts_with("symsum("), "{r}");
    assert_eq!(show("symsum(floor(k/2)/(k*(k-1)),k,2,2)"), "1/2");
    assert_eq!(show("symsum(floor(k/2)/(k*(k-1)),k,2,3)"), "2/3");
}

#[test]
fn s2fa_symprod_negative_range() {
    // SymPy: product(k, (k, -1001, -1)) = -factorial(1001)
    assert_eq!(show("symprod(k,k,-1001,-1) + factorial(sym(1001))"), "0");
    // SymPy: product(k, (k, -1001, 5)) = 0; product(k + 2000, (k, -1001, -1)) = 1999!/998!
    assert_eq!(show("symprod(k,k,-1001,5)"), "0");
    assert_eq!(
        show("symprod(k+2000,k,-1001,-1) - factorial(sym(1999))/factorial(sym(998))"),
        "0"
    );
}

#[test]
fn s2fa_symsum_huge_zeta_order() {
    // mpmath zeta(2**60) = 1.0: no closed form, no panic
    let r = show("symsum(k^(-(sym(2)^60)),k,1,Inf)");
    assert!(!r.starts_with("error"), "{r}");
    assert!(r.contains("zeta") || r.starts_with("symsum("), "{r}");
    // the indefinite sum has no psi(2^60 - 1, k) closed form within bounds: unevaluated, no hang
    let r = show("symsum(k^(-(sym(2)^60)),k)");
    assert!(r.starts_with("symsum("), "{r}");
    // small orders keep the closed form: zeta(2) = pi^2/6
    assert_eq!(show("symsum(1/k^2,k,1,Inf)"), "pi^2/6");
}

#[test]
fn s2fa_symsum_far_tail_no_prefix() {
    // mpmath zeta(2, 10**12) = 1.0000000000005e-12 (= psi(1, 10^12))
    let t = std::time::Instant::now();
    let r = show("symsum(k^(-2),k,10^12,Inf)");
    assert!(t.elapsed().as_secs() < 10, "took {:?}", t.elapsed());
    assert!(r.contains("psi"), "{r}");
    // short tails keep the exact form: zeta(2) - 1 - 1/4 = pi^2/6 - 5/4
    assert_eq!(show("symsum(k^(-2),k,3,Inf)"), "pi^2/6 - 5/4");
}
