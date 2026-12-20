//! Stage-1 whole-stage review fixes (sfix_*): parser depth, BPSW factor, subs sum patterns,
//! isinf/isfinite on exact values, vpa cancellation. Expected values: SymPy/mpmath (tool/ref-python.sh).

use matsym::{Context, array_rows, eval_str};

fn ev(s: &str) -> String {
    let mut ctx = Context::default();
    match eval_str(s, &mut ctx) {
        Ok(a) => array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

#[test]
fn sfix_parse_postfix_power_chain_is_bounded() {
    // `1^1.'^1.'...` nests one Chain/Postfix per step; the depth cap applies (was a stack overflow).
    let text = format!("1{}", "^1.'".repeat(12000));
    let r = ev(&text);
    assert!(r.contains("deep") || r.contains("depth"), "{r}");
    // Short chains still parse: ((2^3)')^2 = 64.
    assert_eq!(ev("2^3'^2"), "64");
    assert_eq!(ev("x^2.'"), "x^2");
}

#[test]
fn sfix_factor_bpsw_large_strong_pseudoprime() {
    // SymPy factorint(1543267864443420616877677640751301) = {27778299663977101: 1, 55556599327954201: 1}
    assert_eq!(
        ev("factor(1543267864443420616877677640751301)"),
        "[27778299663977101, 55556599327954201]"
    );
    // SymPy isprime(2**89 - 1) = True, isprime(2**127 - 1) = True
    assert_eq!(
        ev("factor(618970019642690137449562111)"),
        "618970019642690137449562111"
    );
    assert_eq!(
        ev("factor(170141183460469231731687303715884105727)"),
        "170141183460469231731687303715884105727"
    );
}

#[test]
fn sfix_subs_several_sum_patterns() {
    // SymPy: (x+y+z+w).subs({x+y: 1, z+w: 2}) = 3
    assert_eq!(ev("subs(x+y+z+w,[x+y,z+w],[1,2])"), "3");
    // SymPy: (x*y*z*w).subs({x*y: 2, z*w: 3}) = 6
    assert_eq!(ev("subs(x*y*z*w,[x*y,z*w],[2,3])"), "6");
    // One pattern still keeps the rest: (x+y+z).subs(x+y, 1) = z + 1
    assert_eq!(ev("subs(x+y+z,x+y,1)"), "z + 1");
    // SymPy: (x+y+z+w+v).subs({x+y: a, z+w: b}) = a + b + v
    assert_eq!(ev("subs(x+y+z+w+v,[x+y,z+w],[a,b])"), "a + b + v");
}

#[test]
fn sfix_isinf_isfinite_exact_big_values() {
    // 10^400 is an exact integer: finite (f64 overflow must not decide).
    assert_eq!(ev("isinf(sym(10)^400)"), "0");
    assert_eq!(ev("isfinite(sym(10)^400)"), "1");
    assert_eq!(ev("isnan(sym(10)^400 - sym(10)^399)"), "0");
    assert_eq!(ev("isfinite(pi*sym(10)^400)"), "1");
    // Real infinities stay infinite.
    assert_eq!(ev("isinf(sym(Inf))"), "1");
    assert_eq!(ev("isinf(-sym(Inf))"), "1");
    assert_eq!(ev("isinf(sym(Inf) + 1i)"), "1");
    assert_eq!(ev("isfinite(sym(Inf))"), "0");
    assert_eq!(ev("isnan(sym(NaN))"), "1");
}

#[test]
fn sfix_vpa_cancellation_reevaluates() {
    // mpmath (tool/refs/symbolic/stage_fix_refs.py, dps 200), 20 digits:
    assert_eq!(
        ev("vpa(acos(1 - sym(10)^-80), 20)"),
        "1.4142135623730950488e-40"
    );
    assert_eq!(ev("vpa(sqrt(sym(10)^60 + 1) - sym(10)^30, 20)"), "5.0e-31");
    assert_eq!(ev("vpa(sym(10)^30 - sqrt(sym(10)^60 + 1), 20)"), "-5.0e-31");
    assert_eq!(
        ev("vpa(asin(-1 + sym(10)^-60) + pi/2, 20)"),
        "1.4142135623730950488e-30"
    );
    assert_eq!(
        ev("vpa(acosh(1 + sym(10)^-50), 20)"),
        "1.4142135623730950488e-25"
    );
    // Past the cap (4*20 + 31 digits) the 10^-91 difference is not resolved: 0, never a wrong sign.
    assert_eq!(
        ev("vpa(sqrt(sym(10)^60 + 1) - sym(10)^30 - sym(10)^-30/2, 20)"),
        "0.0"
    );
    // No cancellation: one pass, unchanged results.
    assert_eq!(ev("vpa(pi, 20)"), "3.1415926535897932385");
    assert_eq!(ev("vpa(sqrt(sym(2)) + 1, 10)"), "2.414213562");
}
