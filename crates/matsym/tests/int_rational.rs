//! i2 int on rational functions and height-1 exp/log towers (crates/matsym/src/integrate_rat.rs).
//! Antiderivatives are checked by diff(int(f)) - f at 3 real points; definite values against
//! mpmath.quad at 30 digits (tool/ref-python.sh tool/refs/symbolic/int_rational_refs.py); printed
//! shapes for a few results; the lines in tests/cases/int_rational.tsv are checked by
//! tool/refs/symbolic/check_cases.py.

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

fn value(text: &str) -> (f64, f64) {
    let s = sa(text);
    convert::to_complex(&s.data[0], &Limits::default()).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn at(e: &Expr, p: i64) -> (f64, f64) {
    let v = subs::subs_map(e, &[(Expr::sym("x"), Expr::rational(p, 100))]).unwrap();
    convert::to_complex(&v, &Limits::default()).unwrap_or_else(|e| panic!("{v:?}: {e}"))
}

/// diff(int(f, x), x) - f vanishes at three real points (x > 2 keeps the logs real).
fn check_anti(f: &str) {
    let r = show(&format!("int({f})"));
    assert!(
        !r.starts_with("int(") && !r.starts_with("error"),
        "{f}: {r}"
    );
    let res = sa(&format!("diff(int({f}), x) - ({f})")).data[0].clone();
    let fe = sa(f).data[0].clone();
    for p in [255, 370, 485] {
        let (re, im) = at(&res, p);
        let (fr, fi) = at(&fe, p);
        let scale = 1.0 + fr.hypot(fi);
        assert!(
            re.hypot(im) < 1e-9 * scale,
            "{f} at {p}/100: residual {re} {im}"
        );
    }
}

fn close(text: &str, want: f64) {
    let (re, im) = value(text);
    assert!(
        (re - want).abs() <= 1e-12 * want.abs().max(1.0) && im.abs() <= 1e-12,
        "{text}: {re} {im}, want {want}"
    );
}

macro_rules! anti {
    ($($name:ident: $f:expr;)*) => {$(
        #[test]
        fn $name() {
            check_anti($f);
        }
    )*};
}

macro_rules! definite {
    ($($name:ident: $args:expr => $want:expr;)*) => {$(
        #[test]
        fn $name() {
            close(&format!("int({})", $args), $want);
        }
    )*};
}

macro_rules! shape {
    ($($name:ident: $input:expr => $want:expr;)*) => {$(
        #[test]
        fn $name() {
            assert_eq!(show($input), $want, "{}", $input);
        }
    )*};
}

anti! {
    anti_00: "1/(x^2+1)^2";
    anti_01: "1/(x^2+1)^3";
    anti_02: "x/(x^2+1)^2";
    anti_03: "x^2/(x^2+1)^2";
    anti_04: "x^3/(x^2+1)^2";
    anti_05: "x^4/(x^2+1)^2";
    anti_06: "x^5/(x^2+1)^3";
    anti_07: "1/(x-1)^2/(x+1)";
    anti_08: "1/(x^2*(x+1))";
    anti_09: "1/(x^3*(x-1))";
    anti_10: "1/((x-1)^2*(x-2)^2)";
    anti_11: "(x+2)/(x-1)^3";
    anti_12: "1/(x^2+2*x+2)^2";
    anti_13: "1/(x^2+x+1)^2";
    anti_14: "1/(x^2+4)^2";
    anti_15: "1/(2*x+1)^2/(x^2+x+1)";
    anti_16: "x/((x+1)^2*(x^2+1))";
    anti_17: "1/(x*(x^2+1)^2)";
    anti_18: "(3*x^2+1)/(x^3+x+1)";
    anti_19: "(4*x^3+2)/(x^4+2*x+5)";
    anti_20: "(x^2+1)/(x^4+x^2+1)";
    anti_21: "(x^4+1)/(x^2+1)^2";
    anti_22: "(x^6+x+1)/(x^2+1)^2";
    anti_23: "1/(x^2+1)^4";
    anti_24: "1/(x^4-1)^2";
    anti_25: "1/(1+exp(x))";
    anti_26: "exp(x)/(exp(2*x)+1)";
    anti_27: "exp(2*x)/(exp(x)-1)";
    anti_28: "exp(x)/(exp(x)+1)^2";
    anti_29: "1/(exp(x)+exp(-x))";
    anti_30: "exp(3*x)/(exp(2*x)+1)";
    anti_31: "1/(1+exp(2*x))";
    anti_32: "exp(x/2)/(1+exp(x))";
    anti_33: "1/(exp(x)-1)^2";
    anti_34: "1/(x*log(x))";
    anti_35: "1/(x*(log(x)^2+1))";
    anti_36: "log(x)^3/x";
    anti_37: "1/(x*log(x)*(log(x)+1))";
    anti_38: "1/(x*log(x)^2)";
    anti_39: "(log(x)+1)/(x*(log(x)^2+2*log(x)+2))";
    anti_40: "1/(x*(log(x)-1)^2)";
    anti_41: "log(x)/(x*(log(x)^2+1)^2)";
}

// mpmath.quad, 30 digits (int_rational_refs.py)
definite! {
    def_00: "1/(x^2+1)^2, 0, 1" => 0.6426990816987241;
    def_01: "1/(x^2+1)^3, -Inf, Inf" => 1.1780972450961724;
    def_02: "1/(1+exp(x)), 0, 1" => 0.3798854930417225;
    def_03: "x^2/(x^2+1)^2, 0, Inf" => std::f64::consts::FRAC_PI_4;
    def_04: "1/(x-2)^2/(x+1), 3, 4" => 0.11444404119491827;
    def_05: "1/(x^2+x+1)^2, 0, 1" => 0.40306652538538174;
    def_06: "(3*x^2+1)/(x^3+x+1), 0, 1" => 1.0986122886681098;
    def_07: "1/(x^2*(x+1)), 1, 2" => 0.21231792754821907;
    def_08: "1/(x^4-1)^2, 2, 3" => 0.0011450210396139829;
    def_09: "1/(x*(log(x)^2+1)), 1, exp(1)" => std::f64::consts::FRAC_PI_4;
    def_10: "1/(x*log(x)^2), exp(1), Inf" => 1.0;
    def_11: "1/(exp(x)+exp(-x)), 0, Inf" => std::f64::consts::FRAC_PI_4;
    def_12: "x^5/(x^2+1)^3, 0, 2" => 0.2447189562170502;
    def_13: "1/(x^2+1)^4, 0, 1" => 0.4746035927283693;
    def_14: "exp(x)/(exp(x)+1)^2, -1, 1" => 0.46211715726000974;
    def_15: "1/(exp(x)-1)^2, 1, 2" => 0.11219737660143794;
}

// root(...) would be needed (stage 3): stays unevaluated
shape! {
    uneval_00: "int((5*x^4)/(x^5+x+1))" => "int((5*x^4)/(x^5 + x + 1), x)";
    uneval_01: "int(1/(x^3+x+1))" => "int(1/(x^3 + x + 1), x)";
    uneval_02: "int(1/(x^4+1))" => "int(1/(x^4 + 1), x)";
    uneval_03: "int(1/(x^4+1), 0, 1)" => "int(1/(x^4 + 1), x, 0, 1)";
    shape_hermite: "int(1/(x^2+1)^2)" => "x/(2*(x^2 + 1)) + atan(x)/2";
    shape_hermite_cubed: "int(1/(x^2+1)^3)" => "(3*atan(x))/8 + (3*x^3 + 5*x)/(8*(x^2 + 1)^2)";
    shape_rt_rational_root: "int((3*x^2+1)/(x^3+x+1))" => "log(x^3 + x + 1)";
    shape_exp_tower: "int(exp(x)/(exp(2*x)+1))" => "atan(exp(x))";
    shape_log_tower: "int(1/(x*(log(x)^2+1)))" => "atan(log(x))";
    shape_log_tower_pole: "int(1/(x*log(x)^2))" => "-1/log(x)";
}

#[test]
fn exact_tail_log_tower() {
    // int(1/(x*log(x)^2), e, Inf) = [-1/log(x)] = 1
    assert_eq!(show("int(1/(x*log(x)^2), exp(1), Inf)"), "1");
}

#[test]
fn cancel_flag_is_honoured() {
    let mut c = ctx();
    c.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let r = eval_str("int(1/(x^2+1)^3)", &mut c);
    assert!(r.is_err() || array_rows(&r.unwrap())[0].starts_with("int("));
}

// Lazard-Rioboo-Trager with Gaussian-rational resultant roots: the published continuous form
// (Bronstein, Symbolic Integration I, 2nd ed., example in section 2.8)
anti! {
    lrt_bronstein: "(x^4-3*x^2+6)/(x^6-5*x^4+5*x^2+4)";
    lrt_atan_poly: "(3*x^2+1)/(x^6+2*x^4+x^2+1)";
    lrt_log_and_atan: "(6*x^5+8*x^3+2*x+3*x^2+1)/(x^6+2*x^4+x^2+1)";
}

shape! {
    lrt_bronstein_shape: "int((x^4-3*x^2+6)/(x^6-5*x^4+5*x^2+4))" =>
        "atan(x) + atan(x^3) + atan(x^5/2 - (3*x^3)/2 + x/2)";
    lrt_irrational_roots_unevaluated: "int(1/(x^3-2))" => "int(1/(x^3 - 2), x)";
}

// mpmath.quad, 30 digits (int_rational_refs.py): no jump across the atan branches
definite! {
    lrt_def_bronstein: "(x^4-3*x^2+6)/(x^6-5*x^4+5*x^2+4), 0, 1" => 1.107_148_717_794_090_5;
    lrt_def_atan_poly: "(3*x^2+1)/(x^6+2*x^4+x^2+1), 0, 2" => 1.471_127_674_303_734_6;
}

// polynomials in log(x) with rational coefficients (parts from the top power)
anti! {
    logpoly_over_square: "log(x)/(x+1)^2";
    logpoly_sq_over_x2: "log(x)^2/x^2";
    logpoly_poly_coeff: "(x^2+1)*log(x)^2";
    logpoly_cube: "log(x)^3/x^3";
    logpoly_mixed: "log(x)*(2*x+1)/(x^2+x)^2";
}

shape! {
    logpoly_shape: "int(log(x)/(x+1)^2)" => "log(x) - log(x + 1) - log(x)/(x + 1)";
    // dilog would be needed: non-elementary, stays unevaluated
    logpoly_dilog_unevaluated: "int(log(x)/(x^2+1))" => "int(log(x)/(x^2 + 1), x)";
    logpoly_exact_tail: "int(log(x)^2/x^2, 1, Inf)" => "2";
}

// mpmath.quad, 30 digits (int_rational_refs.py)
definite! {
    logpoly_def_12: "log(x)/(x+1)^2, 1, 2" => 0.056_633_012_265_132_49;
}

// fix round 1
anti! {
    fix_f4_const_den: "(x^5+x^4+x+1)/(x^4+1)";
    fix_f2_logx_residue: "log(x)*(x^2+3*x+1)/(x*(x+1)^2)";
    fix_f2_logx_simple: "log(x)*(1+1/x)";
    fix_6_mixed_sum: "exp(x) + 1/(x^3+1)";
    fix_6_mixed_sum2: "x*sin(x) + 1/(x^2+1)^2";
}

definite! {
    // -atanh(1/sqrt(2))/sqrt(2), mpmath
    fix_f3_atanh_no_pole: "1/(x^2-2), 0, 1" => -0.623_225_240_140_230_5;
}

shape! {
    fix_f4_shape: "int((x^5+x^4+x+1)/(x^4+1))" => "x^2/2 + x";
    // i1's degree-2 rule answers first (log form)
    fix_f3_i1_quadratic: "int(1/(x^2-2))" => "(2^(1/2)*(log(x - 2^(1/2)) - log(x + 2^(1/2))))/4";
    fix_f3_log_shape: "int(exp(x)/(exp(2*x)-2))" => "(2^(1/2)*(log(exp(x) - 2^(1/2)) - log(exp(x) + 2^(1/2))))/4";
    fix_f3_pole_inside: "int(1/(x^2-2), x, 0, 2)" => "NaN";
    fix_f3_pole_inside_exp: "int(exp(x)/(exp(2*x)-2), x, 0, 1)" => "NaN";
    fix_f3_i1_ref: "int(1/x, x, -1, 1)" => "NaN";
    fix_6_mixed_unevaluated: "int(exp(x)/x + 1/(x^2+1))" => "int(1/(x^2 + 1) + exp(x)/x, x)";
}

#[test]
fn fix_f2_shape_logx() {
    let r = show("int(log(x)*(1+1/x))");
    assert!(r.contains("log(x)^2/2") && !r.starts_with("int("), "{r}");
}

#[test]
fn fix_f8_ratint_degree_limit() {
    // pub ratint past the squarefree degree limit is an error, not a partial result
    let x = Expr::sym("x");
    let c = Context::default();
    let one = dashu_ratio::RBig::ONE;
    let mut d = vec![one.clone()];
    for _ in 0..90 {
        d = matsym::integrate_rat::dmul(&d, &[-one.clone(), one.clone()]);
    }
    let r = matsym::integrate_rat::ratint(std::slice::from_ref(&one), &d, &x, &c);
    assert!(r.is_err() || r.unwrap().is_none());
}

// item 4: polynomial in exp(x) with Q(x) coefficients (Risch DE b' + k*g*b = a_k)
anti! {
    fix_f7_exp_over_x2: "(x-1)*exp(x)/x^2";
    fix_f7_exp2: "(2*x^2+2*x-1)*exp(2*x)/x^2 + 1/(x^2+1)";
    fix_f7_negexp: "-(x+2)*exp(-x)/(x+1)^2";
}

shape! {
    fix_f7_shape: "int((x-1)*exp(x)/x^2)" => "exp(x)/x";
    fix_f7_ei_unevaluated: "int(exp(x)/x)" => "int(exp(x)/x, x)";
}

definite! {
    // mpmath.quad, 30 digits
    fix_f3_exp_no_pole: "exp(x)/(exp(2*x)-2), 0, 1/4" => -0.448_527_291_163_370_8;
}
