//! c5 factor: irreducibility of known irreducibles, integer factoring (Miller-Rabin, Pollard rho),
//! limits, cancellation, option and argument errors, and a timing guard. Printed values are in
//! tests/cases/factor.tsv (products checked against SymPy by tool/refs/symbolic/check_cases.py).
//! Primes and Swinnerton-Dyer polynomials: tool/refs/symbolic/factor_refs.py (SymPy 1.14).

use std::str::FromStr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dashu_int::UBig;
use matsym::factor::{factor_integer, is_probable_prime};
use matsym::funcs::{self, Arg};
use matsym::*;

fn ctx() -> Context {
    Context::default()
}

fn sa(text: &str) -> SymArray {
    eval_str(text, &mut ctx()).unwrap()
}

fn s(text: &str) -> Arg {
    Arg::Sym(sa(text))
}

fn t(text: &str) -> Arg {
    Arg::Text(text.to_string())
}

fn show(a: &Arg) -> String {
    match a {
        Arg::Sym(s) => array_rows(s).join("; "),
        other => format!("{other:?}"),
    }
}

fn call_n(args: Vec<Arg>, nargout: usize, c: &mut Context) -> Result<Vec<Arg>, SymError> {
    funcs::call("factor", &args, nargout, c).expect("factor is registered")
}

fn fac(text: &str) -> String {
    show(&call_n(vec![s(text)], 1, &mut ctx()).unwrap()[0])
}

fn fac_err(args: Vec<Arg>) -> String {
    call_n(args, 1, &mut ctx()).unwrap_err().to_string()
}

fn count(text: &str) -> usize {
    match &call_n(vec![s(text)], 1, &mut ctx()).unwrap()[0] {
        Arg::Sym(a) => a.data.len(),
        _ => panic!("sym output"),
    }
}

fn u(text: &str) -> UBig {
    UBig::from_str(text).unwrap()
}

fn primes_of(text: &str) -> Vec<String> {
    factor_integer(&u(text), &ctx())
        .unwrap()
        .iter()
        .map(|p| p.to_string())
        .collect()
}

/// expand(prod(factor(e)) - e) == 0
fn round_trip(text: &str) {
    let f = fac(text);
    let inner = f.trim_start_matches('[').trim_end_matches(']');
    let prod: Vec<String> = inner.split(", ").map(|x| format!("({x})")).collect();
    let check = format!("simplifyFraction({} - ({text}))", prod.join("*"));
    assert_eq!(show(&Arg::Sym(sa(&check))), "0", "{text} -> {f}");
}

// ---- irreducibility of known irreducibles

#[test]
fn swinnerton_dyer_s2_is_irreducible() {
    assert_eq!(fac("x^4 - 10*x^2 + 1"), "x^4 - 10*x^2 + 1");
}

#[test]
fn swinnerton_dyer_s3_is_irreducible() {
    let p = "x^8 - 40*x^6 + 352*x^4 - 960*x^2 + 576";
    assert_eq!(fac(p), p);
}

#[test]
fn swinnerton_dyer_s4_is_irreducible() {
    let p = "x^16 - 136*x^14 + 6476*x^12 - 141912*x^10 + 1513334*x^8 - 7453176*x^6 + 13950764*x^4 - 5596840*x^2 + 46225";
    assert_eq!(fac(p), p);
}

#[test]
fn classic_irreducibles_stay_whole() {
    for p in [
        "x^5 - x - 1",
        "x^2 + 1",
        "x^4 + 1",
        "x^2 - 2",
        "x^8 + 1",
        "x^6 + x^3 + 1",
        "x^2 + x*y + y^2",
        "x^2 + y^2",
        "x^3 + y^3 + z^3 - 3*x*y*z + 1",
    ] {
        assert_eq!(count(p), 1, "{p}");
    }
}

#[test]
fn cyclotomic_counts_match_divisor_counts() {
    // x^n - 1 = prod over d | n of Phi_d (each irreducible over Q)
    for n in 1..=30u32 {
        let d = (1..=n).filter(|k| n % k == 0).count();
        assert_eq!(count(&format!("x^{n} - 1")), d, "x^{n} - 1");
    }
}

#[test]
fn x_n_plus_one_counts() {
    // x^n + 1 = prod over d | 2n, d not dividing n, of Phi_d
    for n in 1..=24u32 {
        let d = (1..=2 * n)
            .filter(|k| (2 * n) % k == 0 && n % k != 0)
            .count();
        assert_eq!(count(&format!("x^{n} + 1")), d, "x^{n} + 1");
    }
}

#[test]
fn products_round_trip() {
    for e in [
        "x^30 - 1",
        "x^24 - 1",
        "(x^2 - 1)/(x^2 + 2*x + 1)",
        "y^6 - x^6",
        "x^2/4 - 1/9",
        "6*x^2 + 5*x + 1",
        "x*y*z + x*y + x*z + y*z + x + y + z + 1",
        "sin(x)^2 - 1",
        "(2*x^2 - 8)/(x^2 + 4*x + 4)",
    ] {
        round_trip(e);
    }
}

// ---- doc-page shapes

#[test]
fn doc_examples() {
    assert_eq!(fac("x^6 - 1"), "[x - 1, x + 1, x^2 + x + 1, x^2 - x + 1]");
    assert_eq!(
        fac("y^6 - x^6"),
        "[-1, x - y, x + y, x^2 + x*y + y^2, x^2 - x*y + y^2]"
    );
    assert_eq!(fac("sym(112/81)"), "[2, 2, 2, 2, 7, 1/3, 1/3, 1/3, 1/3]");
    assert_eq!(fac("sym(-92465)"), "[-1, 5, 18493]");
    assert_eq!(
        fac("sym(479001599)*sym(87178291199)"),
        "[479001599, 87178291199]"
    );
}

#[test]
fn vars_argument_groups_other_factors_first() {
    let r = call_n(vec![s("y^2*x^2"), s("x")], 1, &mut ctx()).unwrap();
    assert_eq!(show(&r[0]), "[y^2, x, x]");
    let r = call_n(
        vec![s("-a*b^5*c*d*(a^2 - 1)*(a*d - b*c)"), s("[b c]")],
        1,
        &mut ctx(),
    )
    .unwrap();
    assert_eq!(
        show(&r[0]),
        "[-a*d*(a - 1)*(a + 1), b, b, b, b, b, c, a*d - b*c]"
    );
}

#[test]
fn repeated_factors_repeat() {
    assert_eq!(fac("x^3"), "[x, x, x]");
    assert_eq!(fac("(x + 1)^2*(x - 2)"), "[x - 2, x + 1, x + 1]");
    assert_eq!(fac("1/(x + 1)^2"), "[1/(x + 1), 1/(x + 1)]");
}

#[test]
fn output_is_a_row_vector() {
    let r = call_n(vec![s("x^4 - 1")], 1, &mut ctx()).unwrap();
    match &r[0] {
        Arg::Sym(a) => assert_eq!(a.dims, vec![1, 3]),
        _ => panic!("sym output"),
    }
}

#[test]
fn constants_and_trivial_inputs() {
    assert_eq!(fac("sym(0)"), "0");
    assert_eq!(fac("sym(1)"), "1");
    assert_eq!(fac("sym(-1)"), "-1");
    assert_eq!(fac("x"), "x");
    assert_eq!(fac("-x"), "[-1, x]");
    assert_eq!(fac("sym(-3/4)"), "[-1, 3, 1/2, 1/2]");
}

#[test]
fn non_polynomial_generators() {
    assert_eq!(fac("sin(x)^2 - 1"), "[sin(x) - 1, sin(x) + 1]");
    assert_eq!(fac("cos(x)^3 - cos(x)"), "[cos(x), cos(x) - 1, cos(x) + 1]");
}

#[test]
fn complex_coefficients_are_left_whole() {
    assert_eq!(count("x^2 + 2i*x - 1"), 1);
}

#[test]
fn multivariate_three_variables() {
    assert_eq!(
        fac("x*y*z + x*y + x*z + y*z + x + y + z + 1"),
        "[x + 1, y + 1, z + 1]"
    );
    assert_eq!(fac("x^2 - y^2 - z^2 + 2*y*z"), "[x + y - z, x - y + z]");
}

#[test]
fn multivariate_repeated_factor() {
    assert_eq!(fac("(x + y)^3*(x - y)"), "[x - y, x + y, x + y, x + y]");
}

#[test]
fn rational_function_denominator_factors() {
    assert_eq!(fac("(x + 1)/(2*x)"), "[1/2, x + 1, 1/x]");
    assert_eq!(fac("1/(x^2 - 4)"), "[1/(x - 2), 1/(x + 2)]");
}

#[test]
fn large_root_polynomial() {
    assert_eq!(
        fac("(x - 1099511627791)*(x + 3)*(2*x + 5)"),
        "[x - 1099511627791, x + 3, 2*x + 5]"
    );
}

// ---- integers

#[test]
fn miller_rabin_known_values() {
    for p in [
        "2",
        "3",
        "97",
        "2147483647",
        "2305843009213693951",
        "1267650600228229401496703205653",
    ] {
        assert!(is_probable_prime(&u(p)), "{p} is prime");
    }
    // Carmichael numbers, spsp(2,3,5,7) 3215031751, psi_12 and psi_13 (Sorenson-Webster)
    for c in [
        "1",
        "561",
        "41041",
        "3215031751",
        "318665857834031151167461",
        "3317044064679887385961981",
        "147573952589676412927",
    ] {
        assert!(!is_probable_prime(&u(c)), "{c} is composite");
    }
}

#[test]
fn mersenne_67_cole() {
    // 2^67 - 1 = 193707721 * 761838257287 (Cole 1903)
    assert_eq!(
        primes_of("147573952589676412927"),
        ["193707721", "761838257287"]
    );
}

#[test]
fn fermat_f6() {
    // 2^64 + 1 = 274177 * 67280421310721 (Landry 1880)
    assert_eq!(
        primes_of("18446744073709551617"),
        ["274177", "67280421310721"]
    );
}

#[test]
fn three_primes_above_2_pow_40() {
    // nextprime(2^40), nextprime(2^41), nextprime(2^42) from SymPy
    let n = u("1099511627791") * u("2199023255579") * u("4398046511119");
    let got: Vec<String> = factor_integer(&n, &ctx())
        .unwrap()
        .iter()
        .map(|p| p.to_string())
        .collect();
    assert_eq!(got, ["1099511627791", "2199023255579", "4398046511119"]);
}

#[test]
fn factorial_20() {
    assert_eq!(count("factorial(sym(20))"), 36);
}

#[test]
fn perfect_power_of_a_large_prime() {
    let n = u("1099511627791").pow(3);
    assert_eq!(factor_integer(&n, &ctx()).unwrap().len(), 3);
}

// ---- limits and cancellation

#[test]
fn cancel_stops_a_200_bit_semiprime() {
    // Two random 100/101-bit primes (SymPy nextprime, tool/refs/symbolic/stage_fix_refs.py): far beyond
    // Pollard rho, and their ratio is not near a small rational, so Hart's method does not split them
    // (nextprime(2^100) * nextprime(2^101) has ratio ~2 and now factors at once).
    let n = u("989173632574273379390052911549") * u("2110329109528769060938769177777");
    let c = ctx();
    let flag = c.cancel.clone();
    let h = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        flag.store(true, Ordering::Relaxed);
    });
    let start = Instant::now();
    let r = factor_integer(&n, &c);
    h.join().unwrap();
    assert_eq!(r.unwrap_err(), SymError::Cancelled);
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn cancel_flag_stops_polynomial_factor() {
    let mut c = ctx();
    c.cancel.store(true, Ordering::Relaxed);
    let r = call_n(vec![s("x^30 - 1")], 1, &mut c);
    assert_eq!(r.unwrap_err(), SymError::Cancelled);
}

#[test]
fn integer_bit_limit() {
    let mut c = ctx();
    c.limits.max_bits = 40;
    let r = factor_integer(&u("147573952589676412927"), &c);
    assert_eq!(r.unwrap_err(), SymError::NumberTooLarge { limit_bits: 40 });
}

#[test]
fn kronecker_degree_bound_error() {
    let e = fac_err(vec![s("(x + y + z)^20 + 1")]);
    assert!(
        e.starts_with("Unable to factor: the multivariate polynomial is too large"),
        "{e}"
    );
}

// ---- options and argument errors

#[test]
fn factor_mode_other_than_rational_is_not_supported() {
    for m in ["real", "complex", "full"] {
        assert_eq!(
            fac_err(vec![s("x^3 + 2"), s("x"), t("FactorMode"), t(m)]),
            "FactorMode is not supported yet."
        );
    }
}

#[test]
fn factor_mode_rational_is_the_default() {
    let r = call_n(
        vec![s("x^2 - 1"), t("FactorMode"), t("rational")],
        1,
        &mut ctx(),
    )
    .unwrap();
    assert_eq!(show(&r[0]), "[x - 1, x + 1]");
}

#[test]
fn bad_factor_mode_and_options() {
    assert_eq!(
        fac_err(vec![s("x"), t("FactorMode"), t("bogus")]),
        "FactorMode must be 'rational', 'real', 'complex' or 'full'."
    );
    assert_eq!(fac_err(vec![s("x"), t("Mode")]), "Unknown option 'Mode'.");
}

#[test]
fn argument_count_errors() {
    assert_eq!(fac_err(vec![]), "Not enough input arguments.");
    assert_eq!(
        call_n(vec![s("x^2 - 1")], 2, &mut ctx())
            .unwrap_err()
            .to_string(),
        "Too many output arguments."
    );
    assert_eq!(
        fac_err(vec![s("x"), s("x"), s("y")]),
        "Too many input arguments."
    );
}

#[test]
fn non_scalar_input_is_rejected() {
    assert_eq!(fac_err(vec![s("[x, y]")]), "Input must be a scalar.");
}

#[test]
fn double_input_is_promoted() {
    let r = call_n(vec![Arg::scalar_f64(12.0)], 1, &mut ctx()).unwrap();
    assert_eq!(show(&r[0]), "[2, 2, 3]");
}

// ---- timing guards (gate profile)

#[test]
fn x60_minus_1_under_two_seconds() {
    let start = Instant::now();
    assert_eq!(count("x^60 - 1"), 12);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn swinnerton_dyer_s4_under_two_seconds() {
    let start = Instant::now();
    swinnerton_dyer_s4_is_irreducible();
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn homogeneous_forms_factor_fast() {
    let start = Instant::now();
    // x^20 - y^20 = prod over d | 20 of the homogenized Phi_d: 6 factors
    assert_eq!(count("x^20 - y^20"), 6);
    assert_eq!(count("x^30 - y^30"), 8);
    assert_eq!(fac("x^2*y - y^3"), "[y, x - y, x + y]");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn hard_univariate_under_two_seconds() {
    let start = Instant::now();
    assert_eq!(count("x^120 - 1"), 16);
    assert_eq!(count("x^105 - 1"), 8);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
}

// ---- coord fix round (review must-fix)

#[test]
fn degree_limit_checked_before_square_free_part() {
    let start = Instant::now();
    let e = fac_err(vec![s("x^6000 + x + 1")]);
    assert!(e.contains("degree exceeds"), "{e}");
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn factor_order_is_total_and_input_order_free() {
    // review cycle: x+2y+1 < 3y+1 < y+1 < x+2y+1 with a per-pair sign variable
    let a = fac("(x + 2*y + 1)*(3*y + 1)*(y + 1)");
    let b = fac("(y + 1)*(x + 2*y + 1)*(3*y + 1)");
    let c = fac("(3*y + 1)*(y + 1)*(x + 2*y + 1)");
    assert_eq!(a, b);
    assert_eq!(a, c);
    round_trip("(x + 2*y + 1)*(3*y + 1)*(y + 1)");
}

#[test]
fn factor_integer_zero_is_an_error() {
    assert!(factor_integer(&UBig::ZERO, &ctx()).is_err());
}
