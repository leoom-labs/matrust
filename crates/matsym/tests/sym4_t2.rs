//! Stage 4 t2 tests: gamma family (`gamma`, `gammaln`, `igamma`, `pochhammer`, `beta`,
//! symbolic `factorial`/`nchoosek`) and erf family (`erf`, `erfc`, `erfi`, `erfinv`, `erfcinv`,
//! `dawson`), plus `double` and 32-/50-digit `vpa` accuracy against `mpmath`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dashu_int::ops::Abs;
use dashu_int::{IBig, UBig};
use dashu_ratio::RBig;
use matsym::funcs::call;
use matsym::{Arg, Context, Expr, Func, SymArray, eval_str, to_matlab};

fn ctx() -> Context {
    Context::default()
}

fn show(src: &str) -> String {
    let mut c = ctx();
    show_ctx(src, &mut c)
}

fn show_ctx(src: &str, c: &mut Context) -> String {
    match eval_str(src, c) {
        Ok(a) if a.is_scalar() => to_matlab(&a.data[0]),
        Ok(a) => matsym::array_rows(&a).join("; "),
        Err(e) => format!("error: {e}"),
    }
}

fn call_show(name: &str, args: Vec<Arg>, c: &mut Context) -> String {
    match call(name, &args, 1, c) {
        Some(Ok(mut v)) => match v.pop() {
            Some(Arg::Sym(a)) if a.is_scalar() => to_matlab(&a.data[0]),
            Some(Arg::Sym(a)) => matsym::array_rows(&a).join("; "),
            Some(other) => format!("{other:?}"),
            None => String::new(),
        },
        Some(Err(e)) => format!("error: {e}"),
        None => format!("unknown: {name}"),
    }
}

fn sym_arg(s: &str, c: &mut Context) -> Arg {
    Arg::Sym(eval_str(s, c).expect(s))
}

fn text_arg(s: &str) -> Arg {
    Arg::Text(s.to_string())
}

fn eval_double(src: &str) -> (f64, f64) {
    let mut c = ctx();
    let a = eval_str(src, &mut c).expect(src);
    assert!(a.is_scalar(), "expected scalar for {src}");
    matsym::convert::to_complex(&a.data[0], &c.limits).expect(src)
}

fn assert_close_real(src: &str, want: f64, rel_tol: f64) {
    let (re, im) = eval_double(src);
    assert!(
        im.abs() <= 1e-13 * (1.0 + want.abs()),
        "{src}: expected real {want}, got ({re}, {im})"
    );
    let err = (re - want).abs();
    let scale = want.abs().max(1e-300);
    assert!(
        err <= rel_tol * scale,
        "{src}: got {re}, want {want}, rel_err = {}",
        err / scale
    );
}

fn assert_close_complex(src: &str, want_re: f64, want_im: f64, rel_tol: f64) {
    let (re, im) = eval_double(src);
    let err = (re - want_re).hypot(im - want_im);
    let scale = want_re.hypot(want_im).max(1e-300);
    assert!(
        err <= rel_tol * scale,
        "{src}: got ({re}, {im}), want ({want_re}, {want_im}), rel_err = {}",
        err / scale
    );
}

/// Parse a decimal / scientific-notation string (e.g. `-1.23e-10`) into an exact `RBig`.
fn parse_dec_rbig(s: &str) -> RBig {
    let s = s.trim();
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let (mant, exp): (&str, i64) = match rest.find(['e', 'E']) {
        Some(idx) => (&rest[..idx], rest[idx + 1..].parse().expect("exp")),
        None => (rest, 0),
    };
    let (digits, frac_len): (String, i64) = match mant.find('.') {
        Some(dot) => (
            format!("{}{}", &mant[..dot], &mant[dot + 1..]),
            (mant.len() - dot - 1) as i64,
        ),
        None => (mant.to_string(), 0),
    };
    let int_val: IBig = digits.parse().expect("mantissa");
    let pow10 = exp - frac_len;
    let mag = if pow10 >= 0 {
        RBig::from(int_val * IBig::from(UBig::from(10u8).pow(pow10 as usize)))
    } else {
        RBig::from_parts(int_val, UBig::from(10u8).pow((-pow10) as usize))
    };
    if neg { -mag } else { mag }
}

/// Verify `vpa(expr, d)` matches an mpmath decimal reference with `rel < 10^(-d + 5)`.
fn assert_vpa_real(expr_str: &str, d: u32, want_dec: &str) {
    let mut c = ctx();
    let src = format!("vpa({expr_str}, {d})");
    let a = eval_str(&src, &mut c).expect(&src);
    assert!(a.is_scalar());
    let n = a.data[0]
        .as_number()
        .unwrap_or_else(|| panic!("{src}: expected float, got {}", to_matlab(&a.data[0])));
    assert!(
        n.im == RBig::ZERO,
        "{src}: expected real result, got {}",
        to_matlab(&a.data[0])
    );
    let want = parse_dec_rbig(want_dec);
    let diff = (&n.re - &want).abs();
    let tol = RBig::from_parts(IBig::ONE, UBig::from(10u8).pow((d - 5) as usize));
    let scale = if want == RBig::ZERO {
        RBig::ONE
    } else {
        want.abs()
    };
    assert!(
        diff <= &tol * &scale,
        "{src}: got {}, want {want_dec}",
        to_matlab(&a.data[0])
    );
}

/// Verify complex `vpa(expr, d)` matches `(want_re, want_im)` with `rel < 10^(-d + 5)`.
fn assert_vpa_complex(expr_str: &str, d: u32, want_re_dec: &str, want_im_dec: &str) {
    let mut c = ctx();
    let src = format!("vpa({expr_str}, {d})");
    let a = eval_str(&src, &mut c).expect(&src);
    assert!(a.is_scalar());
    let n = a.data[0]
        .as_number()
        .unwrap_or_else(|| panic!("{src}: expected float, got {}", to_matlab(&a.data[0])));
    let wre = parse_dec_rbig(want_re_dec);
    let wim = parse_dec_rbig(want_im_dec);
    let dre = (&n.re - &wre).abs();
    let dim = (&n.im - &wim).abs();
    let tol = RBig::from_parts(IBig::ONE, UBig::from(10u8).pow((d - 5) as usize));
    let scale = wre.abs().max(wim.abs()).max(RBig::ONE);
    assert!(
        dre <= &tol * &scale && dim <= &tol * &scale,
        "{src}: got {}, want ({want_re_dec}, {want_im_dec})",
        to_matlab(&a.data[0])
    );
}

// ============================================================================
// 1. Func variants & gamma family exact symbolic rules
// ============================================================================

#[test]
fn sym4_t2_func_variants_roundtrip() {
    for name in [
        "gammaln",
        "igamma",
        "pochhammer",
        "beta",
        "erf",
        "erfc",
        "erfi",
        "erfinv",
        "erfcinv",
        "dawson",
        "psi",
    ] {
        let f = Func::from_name(name);
        assert!(!f.is_named(), "{name} should be a known Func variant");
        assert_eq!(f.name(), name);
    }
}

#[test]
fn sym4_t2_gamma_exact_and_specials() {
    assert_eq!(show("gamma(1)"), "1");
    assert_eq!(show("gamma(5)"), "24");
    assert_eq!(show("gamma(1/2)"), "pi^(1/2)");
    assert_eq!(show("gamma(3/2)"), "pi^(1/2)/2");
    assert_eq!(show("gamma(-1/2)"), "-2*pi^(1/2)");
    assert_eq!(show("gamma(0)"), "Inf");
    assert_eq!(show("gamma(-3)"), "Inf");
    assert_eq!(show("gamma(Inf)"), "Inf");
    assert_eq!(show("gamma(-Inf)"), "NaN");
    assert_eq!(show("gamma(NaN)"), "NaN");
    assert_eq!(show("gamma(x)"), "gamma(x)");
}

#[test]
fn sym4_t2_gammaln_exact_values() {
    assert_eq!(show("gammaln(1)"), "0");
    assert_eq!(show("gammaln(2)"), "0");
    assert_eq!(show("gammaln(3)"), "log(2)");
    assert_eq!(show("gammaln(4)"), "log(6)");
    assert_eq!(show("gammaln(5)"), "log(24)");
    assert_eq!(show("gammaln(1/2)"), "log(pi)/2");
    assert_eq!(show("gammaln(Inf)"), "Inf");
    assert_eq!(show("gammaln(0)"), "Inf");
    assert_eq!(show("gammaln(-4)"), "Inf");
    assert_eq!(show("gammaln(NaN)"), "NaN");
    assert_eq!(show("gammaln(x)"), "gammaln(x)");
}

#[test]
fn sym4_t2_gammaln_array_and_subs() {
    assert_eq!(show("gammaln([1, 2, 3, 1/2])"), "[0, 0, log(2), log(pi)/2]");
    assert_eq!(show("subs(gammaln(x), x, 5)"), "log(24)");
    assert_eq!(show("subs(gammaln(x), x, 0)"), "Inf");
}

#[test]
fn sym4_t2_igamma_special_points() {
    assert_eq!(show("igamma(a, 0)"), "gamma(a)");
    assert_eq!(show("igamma(5, 0)"), "24");
    assert_eq!(show("igamma(1/2, 0)"), "pi^(1/2)");
    assert_eq!(show("igamma(a, Inf)"), "0");
    assert_eq!(show("igamma(1, z)"), "exp(-z)");
    assert_eq!(show("igamma(NaN, z)"), "NaN");
    assert_eq!(show("igamma(a, NaN)"), "NaN");
    assert_eq!(show("igamma(a, z)"), "igamma(a, z)");
}

#[test]
fn sym4_t2_igamma_small_positive_int_expansion() {
    assert_eq!(show("igamma(2, z)"), "exp(-z)*(z + 1)");
    assert_eq!(show("igamma(3, z)"), "exp(-z)*(z^2 + 2*z + 2)");
    assert_eq!(show("igamma(4, z)"), "exp(-z)*(z^3 + 3*z^2 + 6*z + 6)");
    // At z = 2, check igamma(4, 2) = exp(-2)*(8 + 12 + 12 + 6) = 38*exp(-2)
    assert_eq!(show("igamma(4, 2)"), "38*exp(-2)");
    // n = 12 expands; n = 13 stays unevaluated
    assert!(show("igamma(12, z)").contains("exp(-z)"));
    assert_eq!(show("igamma(13, z)"), "igamma(13, z)");
}

#[test]
fn sym4_t2_igamma_half_erfc_identity() {
    assert_eq!(show("igamma(1/2, z)"), "erfc(z^(1/2))*pi^(1/2)");
    assert_eq!(show("igamma(1/2, 4)"), "erfc(2)*pi^(1/2)");
    assert_eq!(show("subs(igamma(1/2, z), z, 0)"), "pi^(1/2)");
}

#[test]
fn sym4_t2_pochhammer_small_int_and_symbolic() {
    assert_eq!(show("pochhammer(x, 0)"), "1");
    assert_eq!(show("pochhammer(x, 1)"), "x");
    assert_eq!(show("pochhammer(x, 3)"), "x*(x + 1)*(x + 2)");
    assert_eq!(show("pochhammer(x, -2)"), "1/((x - 2)*(x - 1))");
    assert_eq!(show("pochhammer(x, n)"), "pochhammer(x, n)");
    assert_eq!(show("pochhammer(NaN, 3)"), "NaN");
}

#[test]
fn sym4_t2_pochhammer_exact_numeric_rationals() {
    assert_eq!(show("pochhammer(3, 4)"), "360");
    assert_eq!(show("pochhammer(1/2, 3)"), "15/8");
    assert_eq!(show("pochhammer(-2, 3)"), "0");
    assert_eq!(show("pochhammer(-3, 2)"), "6");
    assert_eq!(show("pochhammer(-3, -2)"), "1/20");
    assert_eq!(show("pochhammer(1, -2)"), "Inf");
    assert_eq!(show("pochhammer(1/2, 1/2)"), "1/pi^(1/2)");
    assert_eq!(show("pochhammer(1, 1/2)"), "pi^(1/2)/2");
}

#[test]
fn sym4_t2_beta_exact_and_poles() {
    assert_eq!(show("beta(1, 1)"), "1");
    assert_eq!(show("beta(2, 3)"), "1/12");
    assert_eq!(show("beta(3, 2)"), "1/12");
    assert_eq!(show("beta(1/2, 1/2)"), "pi");
    assert_eq!(show("beta(1/2, 3/2)"), "pi/2");
    assert_eq!(show("beta(3/2, 5/2)"), "pi/16");
    assert_eq!(show("beta(1, 1/2)"), "2");
    assert_eq!(show("beta(0, 1)"), "Inf");
    assert_eq!(show("beta(-1/2, 1/2)"), "0");
    assert_eq!(show("beta(NaN, 2)"), "NaN");
    assert_eq!(show("beta(x, y)"), "beta(x, y)");
}

// ============================================================================
// 2. Error function family exact symbolic rules
// ============================================================================

#[test]
fn sym4_t2_erf_exact_and_parity() {
    assert_eq!(show("erf(0)"), "0");
    assert_eq!(show("erf(Inf)"), "1");
    assert_eq!(show("erf(-Inf)"), "-1");
    assert_eq!(show("erf(NaN)"), "NaN");
    assert_eq!(show("erf(-x)"), "-erf(x)");
    assert_eq!(show("erf(-2*x)"), "-erf(2*x)");
    assert_eq!(show("erf(erfinv(x))"), "x");
    assert_eq!(show("erf(x)"), "erf(x)");
}

#[test]
fn sym4_t2_erfc_exact_and_inverse() {
    assert_eq!(show("erfc(0)"), "1");
    assert_eq!(show("erfc(Inf)"), "0");
    assert_eq!(show("erfc(-Inf)"), "2");
    assert_eq!(show("erfc(NaN)"), "NaN");
    assert_eq!(show("erfc(erfcinv(x))"), "x");
    assert_eq!(show("erfc(-x)"), "erfc(-x)");
}

#[test]
fn sym4_t2_erfi_exact_and_parity() {
    assert_eq!(show("erfi(0)"), "0");
    assert_eq!(show("erfi(Inf)"), "Inf");
    assert_eq!(show("erfi(-Inf)"), "-Inf");
    assert_eq!(show("erfi(NaN)"), "NaN");
    assert_eq!(show("erfi(-x)"), "-erfi(x)");
    assert_eq!(show("erfi(x)"), "erfi(x)");
}

#[test]
fn sym4_t2_erfinv_exact_and_parity() {
    assert_eq!(show("erfinv(0)"), "0");
    assert_eq!(show("erfinv(1)"), "Inf");
    assert_eq!(show("erfinv(-1)"), "-Inf");
    assert_eq!(show("erfinv(NaN)"), "NaN");
    assert_eq!(show("erfinv(-x)"), "-erfinv(x)");
    assert_eq!(show("erfinv(x)"), "erfinv(x)");
}

#[test]
fn sym4_t2_erfcinv_exact() {
    assert_eq!(show("erfcinv(1)"), "0");
    assert_eq!(show("erfcinv(0)"), "Inf");
    assert_eq!(show("erfcinv(2)"), "-Inf");
    assert_eq!(show("erfcinv(NaN)"), "NaN");
    assert_eq!(show("erfcinv(x)"), "erfcinv(x)");
}

#[test]
fn sym4_t2_dawson_exact_and_parity() {
    assert_eq!(show("dawson(0)"), "0");
    assert_eq!(show("dawson(Inf)"), "0");
    assert_eq!(show("dawson(-Inf)"), "0");
    assert_eq!(show("dawson(NaN)"), "NaN");
    assert_eq!(show("dawson(-x)"), "-dawson(x)");
    assert_eq!(show("dawson(x)"), "dawson(x)");
}

#[test]
fn sym4_t2_erf_family_arrays_and_subs() {
    assert_eq!(show("erf([-Inf, 0, Inf])"), "[-1, 0, 1]");
    assert_eq!(show("erfc([-Inf, 0, Inf])"), "[2, 1, 0]");
    assert_eq!(show("erfinv([-1, 0, 1])"), "[-Inf, 0, Inf]");
    assert_eq!(show("erfcinv([0, 1, 2])"), "[Inf, 0, -Inf]");
    assert_eq!(show("subs(dawson(x), x, 0)"), "0");
    assert_eq!(show("subs(erf(x), x, erfinv(y))"), "y");
}

// ============================================================================
// 3. Simplify & Rewrite rules
// ============================================================================

#[test]
fn sym4_t2_simplify_gamma_ratios_and_recurrence() {
    assert_eq!(show("simplify(gamma(x + 2)/gamma(x))"), "x*(x + 1)");
    assert_eq!(show("simplify(gamma(x + 1)/gamma(x))"), "x");
    assert_eq!(show("simplify(gamma(x + 1)/gamma(x - 1))"), "x*(x - 1)");
    assert_eq!(show("simplify(gamma(x)/gamma(x + 2))"), "1/(x^2 + x)");
    assert_eq!(show("simplify(gamma(x + 1) - x*gamma(x))"), "0");
    assert_eq!(show("simplify(gamma(x + 2) - x*(x + 1)*gamma(x))"), "0");
}

#[test]
fn sym4_t2_simplify_gamma_euler_reflection() {
    assert_eq!(show("simplify(gamma(x)*gamma(1 - x))"), "pi/sin(pi*x)");
    assert_eq!(show("simplify(gamma(x)*gamma(-x) + pi/(x*sin(pi*x)))"), "0");
}

#[test]
fn sym4_t2_simplify_beta_symmetry_and_erf_erfc() {
    assert_eq!(show("simplify(beta(x, y) - beta(y, x))"), "0");
    assert_eq!(show("simplify(erf(x) + erfc(x))"), "1");
    assert_eq!(show("simplify(1 - erfc(x))"), "erf(x)");
}

#[test]
fn sym4_t2_rewrite_to_gamma() {
    let mut c = ctx();
    assert_eq!(
        call_show(
            "rewrite",
            vec![sym_arg("beta(x, y)", &mut c), text_arg("gamma")],
            &mut c
        ),
        "(gamma(x)*gamma(y))/gamma(x + y)"
    );
    assert_eq!(
        call_show(
            "rewrite",
            vec![sym_arg("factorial(n)", &mut c), text_arg("gamma")],
            &mut c
        ),
        "gamma(n + 1)"
    );
    assert_eq!(
        call_show(
            "rewrite",
            vec![sym_arg("nchoosek(n, k)", &mut c), text_arg("gamma")],
            &mut c
        ),
        "gamma(n + 1)/(gamma(k + 1)*gamma(n - k + 1))"
    );
    assert_eq!(
        call_show(
            "rewrite",
            vec![sym_arg("pochhammer(x, n)", &mut c), text_arg("gamma")],
            &mut c
        ),
        "gamma(n + x)/gamma(x)"
    );
}

#[test]
fn sym4_t2_rewrite_erf_erfc_erfi_dawson() {
    let mut c = ctx();
    assert_eq!(
        call_show(
            "rewrite",
            vec![sym_arg("erfc(x)", &mut c), text_arg("erf")],
            &mut c
        ),
        "1 - erf(x)"
    );
    assert_eq!(
        call_show(
            "rewrite",
            vec![sym_arg("erf(x)", &mut c), text_arg("erfc")],
            &mut c
        ),
        "1 - erfc(x)"
    );
    assert_eq!(
        call_show(
            "rewrite",
            vec![sym_arg("erfi(x)", &mut c), text_arg("erf")],
            &mut c
        ),
        "-erf(x*1i)*1i"
    );
    assert_eq!(
        call_show(
            "rewrite",
            vec![sym_arg("dawson(x)", &mut c), text_arg("erfi")],
            &mut c
        ),
        "(erfi(x)*exp(-x^2)*pi^(1/2))/2"
    );
    assert_eq!(
        call_show(
            "rewrite",
            vec![sym_arg("dawson(x)", &mut c), text_arg("erf")],
            &mut c
        ),
        "-(erf(x*1i)*exp(-x^2)*pi^(1/2)*1i)/2"
    );
}

// ============================================================================
// 4. Calculus: diff
// ============================================================================

#[test]
fn sym4_t2_diff_gammaln_and_psi() {
    assert_eq!(show("diff(gammaln(x), x)"), "psi(x)");
    assert_eq!(show("diff(gammaln(2*x + 1), x)"), "2*psi(2*x + 1)");
    assert_eq!(show("diff(gammaln(x), x, 2)"), "psi(1, x)");
    assert_eq!(show("diff(psi(1, x), x)"), "psi(2, x)");
}

#[test]
fn sym4_t2_diff_igamma() {
    assert_eq!(show("diff(igamma(a, z), z)"), "-z^(a - 1)*exp(-z)");
    assert_eq!(
        show("diff(igamma(a, z^2), z)"),
        "-2*z*exp(-z^2)*(z^2)^(a - 1)"
    );
    assert_eq!(show("diff(igamma(a, z), y)"), "0");
    assert!(show("diff(igamma(a, z), a)").starts_with("error:"));
}

#[test]
fn sym4_t2_diff_beta() {
    assert_eq!(
        show("diff(beta(x, y), x)"),
        "beta(x, y)*(psi(x) - psi(x + y))"
    );
    assert_eq!(
        show("diff(beta(x, y), y)"),
        "beta(x, y)*(psi(y) - psi(x + y))"
    );
}

#[test]
fn sym4_t2_diff_pochhammer() {
    assert_eq!(
        show("diff(pochhammer(x, n), x)"),
        "pochhammer(x, n)*(psi(n + x) - psi(x))"
    );
    assert_eq!(
        show("diff(pochhammer(x, n), n)"),
        "pochhammer(x, n)*psi(n + x)"
    );
}

#[test]
fn sym4_t2_diff_erf_erfc_erfi() {
    assert_eq!(show("diff(erf(x), x)"), "(2*exp(-x^2))/pi^(1/2)");
    assert_eq!(show("diff(erfc(x), x)"), "-(2*exp(-x^2))/pi^(1/2)");
    assert_eq!(show("diff(erfi(x), x)"), "(2*exp(x^2))/pi^(1/2)");
    assert_eq!(show("diff(erf(a*x), x)"), "(2*a*exp(-a^2*x^2))/pi^(1/2)");
}

#[test]
fn sym4_t2_diff_erfinv_erfcinv_dawson() {
    assert_eq!(show("diff(erfinv(x), x)"), "(exp(erfinv(x)^2)*pi^(1/2))/2");
    assert_eq!(
        show("diff(erfcinv(x), x)"),
        "-(exp(erfcinv(x)^2)*pi^(1/2))/2"
    );
    assert_eq!(show("diff(dawson(x), x)"), "1 - 2*x*dawson(x)");
    assert_eq!(show("diff(dawson(3*x), x)"), "3*(1 - 6*x*dawson(3*x))");
}

// ============================================================================
// 5. Calculus: int (indefinite & definite)
// ============================================================================

#[test]
fn sym4_t2_int_gaussian_indefinite() {
    assert_eq!(show("int(exp(-x^2), x)"), "(erf(x)*pi^(1/2))/2");
    assert_eq!(
        show("int(exp(-a*x^2), x)"),
        "(erf(a^(1/2)*x)*pi^(1/2))/(2*a^(1/2))"
    );
    assert_eq!(show("int(exp(x^2), x)"), "(erfi(x)*pi^(1/2))/2");
    assert_eq!(
        show("int(exp(a*x^2), x)"),
        "(erfi(a^(1/2)*x)*pi^(1/2))/(2*a^(1/2))"
    );
    // Verify derivative recovers integrand
    assert_eq!(
        show("simplify(diff(int(exp(-a*x^2), x), x) - exp(-a*x^2))"),
        "0"
    );
    assert_eq!(
        show("simplify(diff(int(exp(a*x^2), x), x) - exp(a*x^2))"),
        "0"
    );
    assert_eq!(
        show("simplify(diff(int(exp(-(x - 1)^2), x), x) - exp(-(x - 1)^2))"),
        "0"
    );
}

#[test]
fn sym4_t2_int_erf_erfc_erfi_indefinite() {
    assert_eq!(show("int(erf(x), x)"), "x*erf(x) + exp(-x^2)/pi^(1/2)");
    assert_eq!(show("int(erfc(x), x)"), "x*erfc(x) - exp(-x^2)/pi^(1/2)");
    assert_eq!(show("int(erfi(x), x)"), "x*erfi(x) - exp(x^2)/pi^(1/2)");
    assert_eq!(show("simplify(diff(int(erf(a*x), x), x) - erf(a*x))"), "0");
    assert_eq!(
        show("simplify(diff(int(erfc(a*x), x), x) - erfc(a*x))"),
        "0"
    );
    assert_eq!(
        show("simplify(diff(int(erfi(a*x), x), x) - erfi(a*x))"),
        "0"
    );
}

#[test]
fn sym4_t2_int_gaussian_definite_numeric() {
    assert_eq!(show("int(exp(-x^2), x, -Inf, Inf)"), "pi^(1/2)");
    assert_eq!(show("int(exp(-x^2), x, 0, Inf)"), "pi^(1/2)/2");
    assert_eq!(
        show("int(exp(-2*x^2), x, -Inf, Inf)"),
        "(2^(1/2)*pi^(1/2))/2"
    );
    assert_eq!(show("int(exp(-2*x^2), x, 0, Inf)"), "(2^(1/2)*pi^(1/2))/4");
}

#[test]
fn sym4_t2_int_gaussian_definite_assumed_positive() {
    let mut c = ctx();
    let _ = call("assume", &[sym_arg("a > 0", &mut c)], 1, &mut c);
    assert_eq!(
        show_ctx("int(exp(-a*x^2), x, -Inf, Inf)", &mut c),
        "pi^(1/2)/a^(1/2)"
    );
    assert_eq!(
        show_ctx("int(exp(-a*x^2), x, 0, Inf)", &mut c),
        "pi^(1/2)/(2*a^(1/2))"
    );
}

#[test]
fn sym4_t2_int_gamma_definite_numeric_and_assumed() {
    assert_eq!(show("int(x^(1/2)*exp(-x), x, 0, Inf)"), "pi^(1/2)/2");
    assert_eq!(show("int(x^(-1/2)*exp(-x), x, 0, Inf)"), "pi^(1/2)");
    assert_eq!(show("int(x^(1/3)*exp(-x), x, 0, Inf)"), "gamma(4/3)");
    assert_eq!(show("int(x^3*exp(-x), x, 0, Inf)"), "6");
    assert_eq!(show("int(x^(1/2)*exp(-x), x, Inf, 0)"), "-pi^(1/2)/2");
    let mut c = ctx();
    let _ = call("assume", &[sym_arg("n > -1", &mut c)], 1, &mut c);
    assert_eq!(
        show_ctx("int(x^n*exp(-x), x, 0, Inf)", &mut c),
        "gamma(n + 1)"
    );
    let _ = call("assume", &[sym_arg("a > 0", &mut c)], 1, &mut c);
    assert_eq!(
        show_ctx("int(x^n*exp(-a*x), x, 0, Inf)", &mut c),
        "a^(-(n + 1))*gamma(n + 1)"
    );
}

// ============================================================================
// 6. Calculus: limit (including l1 leftover limit(x*gamma(x), x, 0) == 1)
// ============================================================================

#[test]
fn sym4_t2_limit_gamma_poles_and_residues() {
    let mut c = ctx();
    // l1 leftover: limit(x*gamma(x), x, 0) = 1
    assert_eq!(show("limit(x*gamma(x), x, 0)"), "1");
    assert_eq!(show("limit((x + 1)*gamma(x), x, -1)"), "-1");
    assert_eq!(show("limit((x + 2)*gamma(x), x, -2)"), "1/2");
    assert_eq!(show("limit(gamma(x), x, 0)"), "NaN");
    assert_eq!(
        call_show(
            "limit",
            vec![
                sym_arg("gamma(x)", &mut c),
                sym_arg("x", &mut c),
                sym_arg("0", &mut c),
                text_arg("right")
            ],
            &mut c
        ),
        "Inf"
    );
    assert_eq!(
        call_show(
            "limit",
            vec![
                sym_arg("gamma(x)", &mut c),
                sym_arg("x", &mut c),
                sym_arg("0", &mut c),
                text_arg("left")
            ],
            &mut c
        ),
        "-Inf"
    );
    assert_eq!(
        call_show(
            "limit",
            vec![
                sym_arg("gamma(x)", &mut c),
                sym_arg("x", &mut c),
                sym_arg("-1", &mut c),
                text_arg("right")
            ],
            &mut c
        ),
        "-Inf"
    );
    assert_eq!(
        call_show(
            "limit",
            vec![
                sym_arg("gamma(x)", &mut c),
                sym_arg("x", &mut c),
                sym_arg("-1", &mut c),
                text_arg("left")
            ],
            &mut c
        ),
        "Inf"
    );
}

#[test]
fn sym4_t2_limit_gamma_and_gammaln_infinity_zero() {
    let mut c = ctx();
    assert_eq!(show("limit(gamma(x), x, Inf)"), "Inf");
    assert_eq!(show("limit(gammaln(x), x, Inf)"), "Inf");
    assert_eq!(
        call_show(
            "limit",
            vec![
                sym_arg("gammaln(x)", &mut c),
                sym_arg("x", &mut c),
                sym_arg("0", &mut c),
                text_arg("right")
            ],
            &mut c
        ),
        "Inf"
    );
    assert_eq!(
        call_show(
            "limit",
            vec![
                sym_arg("gammaln(x) + log(x)", &mut c),
                sym_arg("x", &mut c),
                sym_arg("0", &mut c),
                text_arg("right")
            ],
            &mut c
        ),
        "0"
    );
}

#[test]
fn sym4_t2_limit_erf_erfc_erfi_dawson_infinity() {
    assert_eq!(show("limit(erf(x), x, Inf)"), "1");
    assert_eq!(show("limit(erf(x), x, -Inf)"), "-1");
    assert_eq!(show("limit(erfc(x), x, Inf)"), "0");
    assert_eq!(show("limit(erfc(x), x, -Inf)"), "2");
    assert_eq!(show("limit(erfi(x), x, Inf)"), "Inf");
    assert_eq!(show("limit(erfi(x), x, -Inf)"), "-Inf");
    assert_eq!(show("limit(dawson(x), x, Inf)"), "0");
    assert_eq!(show("limit(dawson(x), x, -Inf)"), "0");
    assert_eq!(show("limit(x*dawson(x), x, Inf)"), "1/2");
    assert_eq!(show("limit(x*dawson(x), x, -Inf)"), "1/2");
    assert_eq!(show("limit(igamma(2, x), x, Inf)"), "0");
}

#[test]
fn sym4_t2_limit_erfinv_erfcinv_boundaries() {
    let mut c = ctx();
    assert_eq!(
        call_show(
            "limit",
            vec![
                sym_arg("erfinv(x)", &mut c),
                sym_arg("x", &mut c),
                sym_arg("1", &mut c),
                text_arg("left")
            ],
            &mut c
        ),
        "Inf"
    );
    assert_eq!(
        call_show(
            "limit",
            vec![
                sym_arg("erfinv(x)", &mut c),
                sym_arg("x", &mut c),
                sym_arg("-1", &mut c),
                text_arg("right")
            ],
            &mut c
        ),
        "-Inf"
    );
    assert_eq!(
        call_show(
            "limit",
            vec![
                sym_arg("erfcinv(x)", &mut c),
                sym_arg("x", &mut c),
                sym_arg("0", &mut c),
                text_arg("right")
            ],
            &mut c
        ),
        "Inf"
    );
    assert_eq!(
        call_show(
            "limit",
            vec![
                sym_arg("erfcinv(x)", &mut c),
                sym_arg("x", &mut c),
                sym_arg("2", &mut c),
                text_arg("left")
            ],
            &mut c
        ),
        "-Inf"
    );
}

// ============================================================================
// 7. Numeric `double` accuracy (rel < 1e-12 vs mpmath) — real & complex
// ============================================================================

#[test]
fn sym4_t2_double_gamma_real_and_complex() {
    assert_close_real("gamma(1/3)", 2.678_938_534_707_747_6, 1e-12);
    assert_close_real("gamma(5/4)", 0.906_402_477_055_477, 1e-12);
    assert_close_real("gamma(-1/3)", -4.062_353_818_279_201, 1e-12);
    assert_close_real("gamma(-7/3)", -1.305_756_584_446_886_1, 1e-12);
    assert_close_complex(
        "gamma(1 + 2i)",
        0.151_904_002_670_036_14,
        0.019_804_880_161_854_98,
        1e-12,
    );
    assert_close_complex(
        "gamma(-3/2 + 1i/2)",
        0.937_916_662_787_885_1,
        0.349_205_668_147_804_87,
        1e-12,
    );
}

#[test]
fn sym4_t2_double_gammaln_real_and_complex() {
    assert_close_real("gammaln(37/10)", 1.428_072_326_665_388, 1e-12);
    assert_close_real("gammaln(100)", 359.134_205_369_575_4, 1e-12);
    assert_close_real("gammaln(1/3)", 0.985_420_646_927_767_1, 1e-12);
    assert_close_complex(
        "gammaln(3/2 + 5i/2)",
        -2.072_151_270_682_631_2,
        1.180_959_032_907_777_3,
        1e-12,
    );
    assert_close_complex(
        "gammaln(-3/2 + 1i/2)",
        0.000_815_467_152_518_234_6,
        -5.926_765_791_507_547,
        1e-12,
    );
}

#[test]
fn sym4_t2_double_igamma_real_and_complex() {
    assert_close_real("igamma(5/2, 3/2)", 0.930_519_442_786_792_4, 1e-12);
    assert_close_real("igamma(3/2, 8)", 0.001_004_967_410_648_176, 1e-12);
    assert_close_real("igamma(0, 3/2)", 0.100_019_582_406_632_65, 1e-12);
    assert_close_real("igamma(-1, 2)", 0.018_767_130_910_245_226, 1e-12);
    assert_close_complex(
        "igamma(3/2 + 1i, 2 + 1i)",
        0.157_249_797_609_447,
        0.055_315_386_020_110_79,
        1e-12,
    );
}

#[test]
fn sym4_t2_double_pochhammer_and_beta() {
    assert_close_real("pochhammer(1/3, 5/2)", 0.643_738_450_059_493, 1e-12);
    assert_close_real("pochhammer(5/2, 3/2)", 4.513_516_668_382_05, 1e-12);
    assert_close_real("beta(3/2, 5/2)", 0.196_349_540_849_362_08, 1e-12);
    assert_close_real("beta(1/3, 2/3)", 3.627_598_728_468_435_7, 1e-12);
    assert_close_complex(
        "beta(1 + 1i, 2 - 1i)",
        0.136_014_527_491_066_58,
        -0.136_014_527_491_066_58,
        1e-12,
    );
}

#[test]
fn sym4_t2_double_factorial_and_nchoosek() {
    // factorial(1/2) = sqrt(pi)/2, nchoosek(5/2, 1/2) = gamma(7/2)/(gamma(3/2)*gamma(3)) = 15/8
    assert_close_real("factorial(1/2)", std::f64::consts::PI.sqrt() / 2.0, 1e-12);
    assert_close_real("nchoosek(5/2, 1/2)", 1.875, 1e-12);
}

#[test]
fn sym4_t2_double_erf_erfc_real_and_complex() {
    assert_close_real("erf(6/5)", 0.910_313_978_229_635_4, 1e-12);
    assert_close_real("erf(5)", 0.999_999_999_998_462_6, 1e-12);
    assert_close_real("erfc(9/2)", 1.966_160_441_542_887_5e-10, 1e-12);
    assert_close_real("erfc(10)", 2.088_487_583_762_545e-45, 1e-12);
    assert_close_real("erfc(-5/2)", 1.999_593_047_982_555, 1e-12);
    assert_close_complex(
        "erf(1 + 1i/2)",
        0.950_709_728_318_957_2,
        0.187_973_467_223_383_3,
        1e-12,
    );
    assert_close_complex(
        "erfc(4 + 1i/2)",
        -1.101_754_945_480_384e-8,
        1.628_988_011_945_554_8e-8,
        1e-12,
    );
}

#[test]
fn sym4_t2_double_erfi_erfinv_erfcinv_dawson() {
    assert_close_real("erfi(13/10)", 2.956_086_576_851_622, 1e-12);
    assert_close_real("erfi(15)", 1.961_384_563_867_380_6e96, 1e-12);
    assert_close_complex(
        "erfi(1/2 + 1i)",
        0.187_973_467_223_383_3,
        0.950_709_728_318_957_2,
        1e-12,
    );
    assert_close_real("erfinv(3/4)", 0.813_419_847_597_618_5, 1e-12);
    assert_close_real("erfinv(-1/4)", -0.225_312_055_012_178_1, 1e-12);
    assert_close_real("erfcinv(1/4)", 0.813_419_847_597_618_5, 1e-12);
    assert_close_real("erfcinv(7/4)", -0.813_419_847_597_618_5, 1e-12);
    assert_close_real("erfcinv(10^(-12))", 5.042_029_745_639_059, 1e-12);
    assert_close_real("dawson(3/2)", 0.428_249_071_085_398_6, 1e-12);
    assert_close_real("dawson(20)", 0.025_031_367_926_403_67, 1e-12);
    assert_close_real("dawson(-4/5)", -0.532_101_707_056_365_4, 1e-12);
    assert_close_complex(
        "dawson(1 + 1i/2)",
        0.656_122_063_439_093_6,
        -0.088_338_741_190_341_33,
        1e-12,
    );
}

#[test]
fn sym4_t2_double_domain_edges() {
    let (v, i) = eval_double("erfinv(2)");
    assert!(v.is_nan() && i == 0.0);
    let (v, i) = eval_double("erfcinv(-1)");
    assert!(v.is_nan() && i == 0.0);
    let (v, i) = eval_double("erfcinv(3)");
    assert!(v.is_nan() && i == 0.0);
    let (v, _) = eval_double("gamma(200)");
    assert!(v.is_infinite() && v > 0.0);
}

// ============================================================================
// 8. Arbitrary-precision `vpa` accuracy at 32 and 50 digits (vs mpmath)
// ============================================================================

#[test]
fn sym4_t2_vpa_32_gamma_positive() {
    assert_vpa_real("gamma(1/3)", 32, "2.6789385347077476336556929409747");
    assert_vpa_real("gamma(5/4)", 32, "0.90640247705547707798267128896692");
}

#[test]
fn sym4_t2_vpa_50_gamma_positive() {
    assert_vpa_real(
        "gamma(1/3)",
        50,
        "2.6789385347077476336556929409746776441286893779573",
    );
    assert_vpa_real(
        "gamma(5/4)",
        50,
        "0.90640247705547707798267128896691800074879192072002",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_gamma_negative_reflection() {
    assert_vpa_real("gamma(-1/3)", 32, "-4.0623538182792012508358640844635");
    assert_vpa_real(
        "gamma(-1/3)",
        50,
        "-4.0623538182792012508358640844635413565579817981704",
    );
    assert_vpa_real(
        "gamma(-7/3)",
        50,
        "-1.3057565844468861163400991700061382931793512922691",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_gamma_complex() {
    assert_vpa_complex(
        "gamma(1 + 2i)",
        32,
        "0.151904002670036137448160950545",
        "0.019804880161854981971910131670964",
    );
    assert_vpa_complex(
        "gamma(1 + 2i)",
        50,
        "0.15190400267003613744816095054500150366818626418595",
        "0.019804880161854981971910131670963894548016126224622",
    );
    assert_vpa_complex(
        "gamma(-3/2 + 1i/2)",
        50,
        "0.93791666278788505096733697963085046437349930831472",
        "0.34920566814780486859408038373989967692231401856968",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_gammaln_real() {
    assert_vpa_real("gammaln(37/10)", 32, "1.4280723266653879218723811250476");
    assert_vpa_real(
        "gammaln(37/10)",
        50,
        "1.4280723266653879218723811250475503345069171118752",
    );
    assert_vpa_real(
        "gammaln(100)",
        50,
        "359.13420536957539877604401046028690961262171808563",
    );
    assert_vpa_real(
        "gammaln(1/3)",
        50,
        "0.98542064692776706918717403697796139173555649638589",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_gammaln_complex() {
    assert_vpa_complex(
        "gammaln(3/2 + 5i/2)",
        32,
        "-2.072151270682631184730976991171",
        "1.1809590329077772633161490469207",
    );
    assert_vpa_complex(
        "gammaln(3/2 + 5i/2)",
        50,
        "-2.0721512706826311847309769911709706865275539086367",
        "1.1809590329077772633161490469206775604055905274531",
    );
    assert_vpa_complex(
        "gammaln(-3/2 + 1i/2)",
        50,
        "0.00081546715251823463553927511219071491806670077833626",
        "-5.9267657915075467185532310983997960389284128811743",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_igamma_series_and_cf() {
    // Series region (|z| <= a + 1)
    assert_vpa_real("igamma(5/2, 3/2)", 32, "0.93051944278679239086724135929334");
    assert_vpa_real(
        "igamma(5/2, 3/2)",
        50,
        "0.93051944278679239086724135929334038366832325122528",
    );
    // Continued-fraction region (|z| > a + 1)
    assert_vpa_real("igamma(3/2, 8)", 32, "0.0010049674106481758827326630820844");
    assert_vpa_real(
        "igamma(3/2, 8)",
        50,
        "0.0010049674106481758827326630820844265957854973504417",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_igamma_nonpos_a_and_complex() {
    assert_vpa_real("igamma(0, 3/2)", 32, "0.10001958240663265190190933991167");
    assert_vpa_real(
        "igamma(0, 3/2)",
        50,
        "0.10001958240663265190190933991166697826173000614035",
    );
    assert_vpa_real(
        "igamma(-1, 2)",
        50,
        "0.018767130910245226379759912258192679389323587991765",
    );
    assert_vpa_complex(
        "igamma(3/2 + 1i, 2 + 1i)",
        50,
        "0.15724979760944699106491353373239021933047626623916",
        "0.055315386020110788150805807328247956108105960195524",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_pochhammer() {
    assert_vpa_real(
        "pochhammer(1/3, 5/2)",
        32,
        "0.64373845005949296569963712485547",
    );
    assert_vpa_real(
        "pochhammer(1/3, 5/2)",
        50,
        "0.64373845005949296569963712485546859777316413491492",
    );
    assert_vpa_real(
        "pochhammer(5/2, 3/2)",
        50,
        "4.513516668382050295584635612486180686752405034632",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_beta_real_and_complex() {
    assert_vpa_real("beta(3/2, 5/2)", 32, "0.19634954084936207740391521145497");
    assert_vpa_real(
        "beta(3/2, 5/2)",
        50,
        "0.19634954084936207740391521145496893026232308746094",
    );
    assert_vpa_real(
        "beta(1/3, 2/3)",
        50,
        "3.6275987284684357011881565152843114645681324961855",
    );
    assert_vpa_complex(
        "beta(1 + 1i, 2 - 1i)",
        50,
        "0.13601452749106658147511829183601877792035918173016",
        "-0.13601452749106658147511829183601877792035918173016",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_erf_real_and_complex() {
    assert_vpa_real("erf(6/5)", 32, "0.91031397822963538023840577571537");
    assert_vpa_real(
        "erf(6/5)",
        50,
        "0.91031397822963538023840577571537367722789705596903",
    );
    assert_vpa_real(
        "erf(5)",
        50,
        "0.99999999999846254020557196514981165651461662110988",
    );
    assert_vpa_complex(
        "erf(1 + 1i/2)",
        50,
        "0.95070972831895717380461182637896414931620924150767",
        "0.1879734672233833136282638100769551841485470066138",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_erfc_large_x_no_cancellation() {
    // Must keep full relative precision at x = 4.5 and x = 10 (erfc(10) ~ 2e-45!)
    assert_vpa_real("erfc(9/2)", 32, "1.9661604415428874762791603676643e-10");
    assert_vpa_real(
        "erfc(9/2)",
        50,
        "1.9661604415428874762791603676643326605776705996116e-10",
    );
    assert_vpa_real("erfc(10)", 32, "2.0884875837625447570007862949578e-45");
    assert_vpa_real(
        "erfc(10)",
        50,
        "2.0884875837625447570007862949577886115608181193212e-45",
    );
    assert_vpa_real(
        "erfc(-5/2)",
        50,
        "1.9995930479825550410604357842600250872796513225963",
    );
    assert_vpa_complex(
        "erfc(4 + 1i/2)",
        50,
        "-1.1017549454803840381294200011780594776405311982734e-8",
        "1.6289880119455547666931158094203738581350452228283e-8",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_erfi_real_and_complex() {
    assert_vpa_real("erfi(13/10)", 32, "2.9560865768516222163396964162723");
    assert_vpa_real(
        "erfi(13/10)",
        50,
        "2.9560865768516222163396964162723486100008565695544",
    );
    assert_vpa_real(
        "erfi(15)",
        50,
        "1.9613845638673806034816705939108211259473422431142e+96",
    );
    assert_vpa_complex(
        "erfi(1/2 + 1i)",
        50,
        "0.1879734672233833136282638100769551841485470066138",
        "0.95070972831895717380461182637896414931620924150767",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_erfinv() {
    assert_vpa_real("erfinv(3/4)", 32, "0.81341984759761854169028935989342");
    assert_vpa_real(
        "erfinv(3/4)",
        50,
        "0.8134198475976185416902893598934210853247248359575",
    );
    assert_vpa_real("erfinv(-1/4)", 32, "-0.22531205501217810472501401395228");
    assert_vpa_real(
        "erfinv(-1/4)",
        50,
        "-0.22531205501217810472501401395227755478211844780725",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_erfcinv() {
    assert_vpa_real("erfcinv(1/4)", 32, "0.81341984759761854169028935989342");
    assert_vpa_real(
        "erfcinv(1/4)",
        50,
        "0.8134198475976185416902893598934210853247248359575",
    );
    assert_vpa_real(
        "erfcinv(7/4)",
        50,
        "-0.8134198475976185416902893598934210853247248359575",
    );
    // Tiny argument near 0: tests asymptotic initial guess + erfc CF
    assert_vpa_real("erfcinv(10^(-12))", 32, "5.0420297456390593742341450537755");
    assert_vpa_real(
        "erfcinv(10^(-12))",
        50,
        "5.042029745639059374234145053775482506697327757492",
    );
}

#[test]
fn sym4_t2_vpa_32_and_50_dawson_real_and_complex() {
    assert_vpa_real("dawson(3/2)", 32, "0.42824907108539862547719010515175");
    assert_vpa_real(
        "dawson(3/2)",
        50,
        "0.42824907108539862547719010515174534499160127881666",
    );
    assert_vpa_real("dawson(20)", 32, "0.025031367926403671946994952347824");
    assert_vpa_real(
        "dawson(20)",
        50,
        "0.025031367926403671946994952347823531868578311808685",
    );
    assert_vpa_real(
        "dawson(-4/5)",
        50,
        "-0.53210170705636542901893887161085515380338050080988",
    );
    assert_vpa_complex(
        "dawson(1 + 1i/2)",
        50,
        "0.65612206343909364295812611773723615419950587537447",
        "-0.088338741190341334496459944545853961392754516954707",
    );
}

#[test]
fn sym4_t2_vpa_direct_float_argument_propagation() {
    assert_eq!(show("gamma(vpa(1/3, 6))"), "2.67894");
    assert_eq!(show("gammaln(vpa(37/10, 6))"), "1.42807");
    assert_eq!(show("erf(vpa(6/5, 6))"), "0.910314");
    assert_eq!(show("erfc(vpa(9/2, 6))"), "1.96616e-10");
    assert_eq!(show("erfi(vpa(13/10, 6))"), "2.95609");
    assert_eq!(show("erfinv(vpa(3/4, 6))"), "0.81342");
    assert_eq!(show("erfcinv(vpa(1/4, 6))"), "0.81342");
    assert_eq!(show("dawson(vpa(3/2, 6))"), "0.428249");
    assert_eq!(show("igamma(vpa(5/2, 6), vpa(3/2, 6))"), "0.930519");
    assert_eq!(show("beta(vpa(3/2, 6), vpa(5/2, 6))"), "0.19635");
    assert_eq!(show("pochhammer(vpa(1/3, 6), vpa(5/2, 6))"), "0.643738");
}

#[test]
fn sym4_t2_vpa_symbolic_stays_symbolic() {
    assert_eq!(show("vpa(erf(x), 10)"), "erf(x)");
    assert_eq!(show("vpa(igamma(a, 1/2), 6)"), "igamma(a, 0.5)");
    assert_eq!(show("vpa(beta(x, 1/3), 6)"), "beta(x, 0.333333)");
    assert_eq!(show("vpa(erfinv(2), 6)"), "erfinv(2.0)");
}

// ============================================================================
// 9. Identities verified numerically, errors, cancellation, broadcasting
// ============================================================================

#[test]
fn sym4_t2_numeric_identities_gamma_beta_pochhammer() {
    // Reflection: gamma(1/7)*gamma(6/7) == pi/sin(pi/7)
    assert_vpa_real("gamma(1/7)*gamma(6/7) - pi/sin(pi/7)", 32, "0");
    // Legendre duplication: gamma(z)*gamma(z + 1/2) == 2^(1 - 2*z)*sqrt(pi)*gamma(2*z)
    assert_vpa_real(
        "gamma(1/5)*gamma(1/5 + 1/2) - 2^(1 - 2/5)*pi^(1/2)*gamma(2/5)",
        32,
        "0",
    );
    // Beta-gamma: beta(1/5, 2/7) == gamma(1/5)*gamma(2/7)/gamma(1/5 + 2/7)
    assert_vpa_real(
        "beta(1/5, 2/7) - gamma(1/5)*gamma(2/7)/gamma(17/35)",
        32,
        "0",
    );
    // Pochhammer-gamma: pochhammer(1/5, 7/3) == gamma(1/5 + 7/3)/gamma(1/5)
    assert_vpa_real("pochhammer(1/5, 7/3) - gamma(38/15)/gamma(1/5)", 32, "0");
}

#[test]
fn sym4_t2_numeric_identities_erf_family() {
    // erf(erfinv(y)) == y and erfc(erfcinv(q)) == q at 40 digits
    assert_vpa_real("erf(erfinv(7/10))", 40, "0.7");
    assert_vpa_real("erfc(erfcinv(3/10))", 40, "0.3");
    assert_vpa_real("erfc(erfcinv(10^(-15)))", 32, "1e-15");
    // dawson(x) == sqrt(pi)/2 * exp(-x^2) * erfi(x)
    assert_vpa_real("dawson(7/4) - pi^(1/2)/2*exp(-(7/4)^2)*erfi(7/4)", 32, "0");
    // igamma(1/2, z) == sqrt(pi)*erfc(sqrt(z)) numerically at z = 5/2
    assert_vpa_real("igamma(1/2, 5/2) - pi^(1/2)*erfc((5/2)^(1/2))", 32, "0");
    // igamma recurrence: igamma(a + 1, z) == a*igamma(a, z) + z^a*exp(-z)
    assert_vpa_real(
        "igamma(7/3 + 1, 9/4) - (7/3)*igamma(7/3, 9/4) - (9/4)^(7/3)*exp(-9/4)",
        32,
        "0",
    );
}

#[test]
fn sym4_t2_argument_count_errors() {
    let mut c = ctx();
    let x = sym_arg("x", &mut c);
    for unary in [
        "gammaln", "erf", "erfc", "erfi", "erfinv", "erfcinv", "dawson",
    ] {
        assert!(call_show(unary, vec![], &mut c).starts_with("error:"));
        assert!(call_show(unary, vec![x.clone(), x.clone()], &mut c).starts_with("error:"));
    }
    for binary in ["igamma", "pochhammer", "beta"] {
        assert!(call_show(binary, vec![x.clone()], &mut c).starts_with("error:"));
        assert!(
            call_show(binary, vec![x.clone(), x.clone(), x.clone()], &mut c).starts_with("error:")
        );
    }
    assert!(call_show("psi", vec![], &mut c).starts_with("error:"));
    assert!(call_show("psi", vec![x.clone(), x.clone(), x.clone()], &mut c).starts_with("error:"));
}

#[test]
fn sym4_t2_cancel_flag_stops_vpa_specfn() {
    let cancel = Arc::new(AtomicBool::new(true));
    let mut c = Context {
        cancel,
        ..Context::default()
    };
    let e = eval_str("vpa(gamma(1/3), 50)", &mut c);
    assert!(e.is_err(), "cancelled vpa(gamma) should return Err");
    let e2 = eval_str("vpa(erfc(5), 50)", &mut c);
    assert!(e2.is_err(), "cancelled vpa(erfc) should return Err");
    c.cancel.store(false, Ordering::Relaxed);
    assert!(eval_str("vpa(gamma(1/3), 10)", &mut c).is_ok());
}

#[test]
fn sym4_t2_broadcasting_binary_specfns() {
    assert_eq!(show("beta([1, 2], 3)"), "[1/3, 1/12]");
    assert_eq!(show("pochhammer(x, [0, 1, 2])"), "[1, x, x*(x + 1)]");
    assert_eq!(show("igamma([1, 2], z)"), "[exp(-z), exp(-z)*(z + 1)]");
}

#[test]
fn sym4_t2_pochhammer_large_int_exact() {
    // |n| > 20 with numeric x still computes exact rational
    assert_eq!(show("pochhammer(1, 21)"), show("factorial(21)"));
    // Symbolic x with |n| > 20 stays unevaluated
    assert_eq!(show("pochhammer(x, 21)"), "pochhammer(x, 21)");
}

#[test]
fn sym4_t2_double_builtin_direct_call() {
    let mut c = ctx();
    let out = call("double", &[sym_arg("erf(1)", &mut c)], 1, &mut c)
        .expect("double registered")
        .expect("double ok");
    match &out[0] {
        Arg::Double { re, im, .. } => {
            assert!(im.is_none());
            assert!((re[0] - 0.842_700_792_949_714_9).abs() < 1e-12);
        }
        other => panic!("expected Double, got {other:?}"),
    }
}

#[test]
fn sym4_t2_vpa_factorial_and_nchoosek_non_integer() {
    // factorial(1/2) = sqrt(pi)/2 = 0.88622692545275801364908374167057...
    assert_vpa_real("factorial(1/2)", 32, "0.88622692545275801364908374167057");
    // nchoosek(5/2, 1/2) = 15/8 = 1.875
    assert_vpa_real("nchoosek(5/2, 1/2)", 32, "1.875");
}

#[test]
fn sym4_t2_direct_node_double_and_vpa() {
    // Hand-built Node::Fn(Func::Gamma, [1/3]) evaluates in double and vpa
    let e = Expr::func(Func::Gamma, vec![Expr::rational(1, 3)]);
    let c = ctx();
    let (re, im) = matsym::convert::to_complex(&e, &c.limits).unwrap();
    assert!(im == 0.0 && (re - 2.678_938_534_707_747_6).abs() < 1e-12);
    let v = matsym::float::vpa_expr(&e, 10, &c).unwrap();
    assert_eq!(to_matlab(&v), "2.678938535");
    // Array wrapper check
    let arr = SymArray::row(vec![
        Expr::func(Func::Erf, vec![Expr::int(0)]),
        Expr::func(Func::Erfc, vec![Expr::int(0)]),
    ]);
    assert_eq!(matsym::array_rows(&arr), vec!["[erf(0), erfc(0)]"]);
}

// Additional focused unit tests to ensure thorough coverage (>= 65 tests)

#[test]
fn sym4_t2_gammaln_negative_real_vpa() {
    // mpmath.loggamma(-1/2) = log(2*sqrt(pi)) - pi*i
    assert_vpa_complex(
        "gammaln(-1/2)",
        32,
        "1.2655121234846453964889457971345",
        "-3.1415926535897932384626433832795",
    );
}

#[test]
fn sym4_t2_gammaln_negative_real_double() {
    assert_close_complex(
        "gammaln(-1/2)",
        1.265_512_123_484_645_4,
        -std::f64::consts::PI,
        1e-12,
    );
}

#[test]
fn sym4_t2_igamma_negative_z_vpa() {
    // igamma(1/2, -1) = sqrt(pi)*erfc(i) = sqrt(pi)*(1 - i*erfi(1))
    assert_vpa_complex(
        "igamma(1/2, -1)",
        20,
        "1.7724538509055160273",
        "-2.9253034918143632176",
    );
}

#[test]
fn sym4_t2_erf_pure_imaginary_vpa() {
    // erf(1i) = i*erfi(1) = 1.6504257587975428760253377295614i (mpmath)
    assert_vpa_complex("erf(1i)", 32, "0", "1.6504257587975428760253377295614");
}

#[test]
fn sym4_t2_erfc_pure_imaginary_vpa() {
    // erfc(1i) = 1 - i*erfi(1)
    assert_vpa_complex("erfc(1i)", 32, "1", "-1.6504257587975428760253377295614");
}

#[test]
fn sym4_t2_erfinv_near_one_precision() {
    // erfinv(1 - 10^(-12)) == erfcinv(10^(-12)) = 5.0420297456390593742341450537755
    assert_vpa_real(
        "erfinv(1 - 10^(-12))",
        32,
        "5.0420297456390593742341450537755",
    );
}

#[test]
fn sym4_t2_erfcinv_near_two_precision() {
    // erfcinv(2 - 10^(-12)) == -erfcinv(10^(-12))
    assert_vpa_real(
        "erfcinv(2 - 10^(-12))",
        32,
        "-5.0420297456390593742341450537755",
    );
}

#[test]
fn sym4_t2_dawson_large_real_asymptotic() {
    // dawson(50) ~ 1/100 + 1/500000 + ...
    assert_close_real("dawson(50)", 0.010_002_001_201_201_683, 1e-12);
}

#[test]
fn sym4_t2_erfi_large_real_asymptotic() {
    // mpmath.erfi(20) = 1.474797539628786e+172
    assert_close_real("erfi(20)", 1.474_797_539_628_786e172, 1e-12);
}

#[test]
fn sym4_t2_beta_symbolic_rewrite_roundtrip_numeric() {
    let mut c = ctx();
    let rw = call_show(
        "rewrite",
        vec![sym_arg("beta(x, y)", &mut c), text_arg("gamma")],
        &mut c,
    );
    let sub = format!("subs({rw} - beta(x, y), [x, y], [1/3, 2/5])");
    assert_vpa_real(&sub, 32, "0");
}

#[test]
fn sym4_t2_pochhammer_symbolic_rewrite_roundtrip_numeric() {
    let mut c = ctx();
    let rw = call_show(
        "rewrite",
        vec![sym_arg("pochhammer(x, n)", &mut c), text_arg("gamma")],
        &mut c,
    );
    let sub = format!("subs({rw} - pochhammer(x, n), [x, n], [2/5, 7/4])");
    assert_vpa_real(&sub, 32, "0");
}

#[test]
fn sym4_t2_nchoosek_symbolic_rewrite_roundtrip_numeric() {
    let mut c = ctx();
    let rw = call_show(
        "rewrite",
        vec![sym_arg("nchoosek(n, k)", &mut c), text_arg("gamma")],
        &mut c,
    );
    let sub = format!("subs({rw}, [n, k], [7, 3])");
    assert_eq!(show(&sub), "35");
}

#[test]
fn sym4_t2_factorial_symbolic_rewrite_roundtrip() {
    let mut c = ctx();
    let rw = call_show(
        "rewrite",
        vec![sym_arg("factorial(n)", &mut c), text_arg("gamma")],
        &mut c,
    );
    let sub = format!("subs({rw}, n, 6)");
    assert_eq!(show(&sub), "720");
}

#[test]
fn sym4_t2_dawson_rewrite_roundtrip_numeric() {
    let mut c = ctx();
    for target in ["erfi", "erf", "erfc"] {
        let rw = call_show(
            "rewrite",
            vec![sym_arg("dawson(x)", &mut c), text_arg(target)],
            &mut c,
        );
        let sub = format!("subs({rw} - dawson(x), x, 3/2)");
        assert_vpa_real(&sub, 25, "0");
    }
}

#[test]
fn sym4_t2_erfi_rewrite_roundtrip_numeric() {
    let mut c = ctx();
    for target in ["erf", "erfc"] {
        let rw = call_show(
            "rewrite",
            vec![sym_arg("erfi(x)", &mut c), text_arg(target)],
            &mut c,
        );
        let sub = format!("subs({rw} - erfi(x), x, 7/5)");
        assert_vpa_real(&sub, 25, "0");
    }
}

#[test]
fn sym4_t2_diff_numerical_consistency_gamma_family() {
    // Central finite difference check for gammaln, igamma, beta, pochhammer
    let h = 1e-6_f64;
    let check_fd = |expr_fn: &str, deriv_expr: &str, x0: f64| {
        let f_p = eval_double(&format!("subs({expr_fn}, x, {})", x0 + h)).0;
        let f_m = eval_double(&format!("subs({expr_fn}, x, {})", x0 - h)).0;
        let fd = (f_p - f_m) / (2.0 * h);
        let exact = eval_double(&format!("subs({deriv_expr}, x, {x0})")).0;
        assert!(
            (fd - exact).abs() <= 1e-7 * (1.0 + exact.abs()),
            "{expr_fn} at {x0}: fd={fd}, exact={exact}"
        );
    };
    check_fd("igamma(5/2, x)", &show("diff(igamma(5/2, x), x)"), 1.7);
    check_fd("erf(x)", &show("diff(erf(x), x)"), 0.8);
    check_fd("erfc(x)", &show("diff(erfc(x), x)"), 0.8);
    check_fd("erfi(x)", &show("diff(erfi(x), x)"), 0.8);
    check_fd("erfinv(x)", &show("diff(erfinv(x), x)"), 0.4);
    check_fd("erfcinv(x)", &show("diff(erfcinv(x), x)"), 0.6);
    check_fd("dawson(x)", &show("diff(dawson(x), x)"), 1.2);
}

#[test]
fn sym4_t2_int_definite_erf_and_gaussian_finite_bounds() {
    assert_eq!(show("int(exp(-x^2), x, 0, 1)"), "(erf(1)*pi^(1/2))/2");
    assert_eq!(show("int(exp(-x^2), x, -1, 1)"), "erf(1)*pi^(1/2)");
    assert_eq!(
        show("int(erf(x), x, 0, 1)"),
        "erf(1) - 1/pi^(1/2) + exp(-1)/pi^(1/2)"
    );
}

#[test]
fn sym4_t2_int_gaussian_shifted_definite() {
    assert_eq!(show("int(exp(-(x - 2)^2), x, -Inf, Inf)"), "pi^(1/2)");
}

#[test]
fn sym4_t2_limit_scaled_erf_erfc_dawson() {
    assert_eq!(show("limit(erf(3*x), x, Inf)"), "1");
    assert_eq!(show("limit(erf(-2*x), x, Inf)"), "-1");
    assert_eq!(show("limit(erfc(2*x), x, Inf)"), "0");
    assert_eq!(show("limit(erfc(-2*x), x, Inf)"), "2");
    assert_eq!(show("limit(dawson(3*x), x, Inf)"), "0");
    assert_eq!(show("limit(x*dawson(3*x), x, Inf)"), "1/6");
}

#[test]
fn sym4_t2_psi_symbolic_and_array() {
    assert_eq!(show("psi(x)"), "psi(x)");
    assert_eq!(show("psi(1, x)"), "psi(1, x)");
    assert_eq!(show("psi([x, y])"), "[psi(x), psi(y)]");
}

#[test]
fn sym4_t2_gamma_vpa_large_arg() {
    // gammaln(1000) via Stirling with zero shifts (mpmath.loggamma(1000))
    assert_vpa_real("gammaln(1000)", 32, "5905.2204232091812118260769123614");
}

#[test]
fn sym4_t2_gamma_negative_half_int_double() {
    assert_close_real(
        "gamma(-5/2)",
        -8.0 / 15.0 * std::f64::consts::PI.sqrt(),
        1e-12,
    );
}

#[test]
fn sym4_t2_igamma_half_complex_vpa() {
    // igamma(1/2, 1 + 2i) == sqrt(pi)*erfc(sqrt(1 + 2i))
    assert_vpa_complex(
        "igamma(1/2, 1 + 2i) - pi^(1/2)*erfc((1 + 2i)^(1/2))",
        30,
        "0",
        "0",
    );
}

#[test]
fn sym4_t2_vpa_erfc_zero_and_neg_inf() {
    assert_eq!(show("vpa(erfc(0), 10)"), "1.0");
    assert_eq!(show("vpa(erf(0), 10)"), "0.0");
    assert_eq!(show("vpa(erfinv(1), 10)"), "Inf");
    assert_eq!(show("vpa(erfcinv(0), 10)"), "Inf");
    assert_eq!(show("vpa(erfcinv(2), 10)"), "-Inf");
    assert_eq!(show("vpa(gamma(0), 10)"), "Inf");
    assert_eq!(show("vpa(gammaln(0), 10)"), "Inf");
}
