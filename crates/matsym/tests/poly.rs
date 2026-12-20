//! c4 polynomial algebra: multi-output calls, options, errors, limits, cancellation and the
//! equivalence checks for shapes the doc pages do not pin. Printed values are in
//! tests/cases/poly.tsv (checked against SymPy by tool/refs/symbolic/check_cases.py).

use matsym::funcs::{self, Arg};
use matsym::poly::{self, Gens, Poly};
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

fn yes() -> Arg {
    Arg::logical(true)
}

fn tidy(rows: Vec<String>) -> String {
    let t = rows.join("; ");
    let t = t
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    t.replace("[ ", "[")
}

fn show(a: &Arg) -> String {
    match a {
        Arg::Sym(s) => tidy(array_rows(s)),
        other => format!("{other:?}"),
    }
}

fn call_n(name: &str, args: Vec<Arg>, nargout: usize) -> Result<Vec<Arg>, SymError> {
    funcs::call(name, &args, nargout, &mut ctx()).expect("registered name")
}

fn call1(name: &str, args: Vec<Arg>) -> String {
    show(&call_n(name, args, 1).unwrap()[0])
}

fn call_err(name: &str, args: Vec<Arg>) -> String {
    call_n(name, args, 1).unwrap_err().to_string()
}

fn rows(text: &str) -> String {
    tidy(array_rows(&sa(text)))
}

fn err(text: &str) -> String {
    eval_str(text, &mut ctx()).unwrap_err().to_string()
}

/// `a` and `b` are equal as expressions: expand(a - b) is 0 elementwise.
fn same(a: &str, b: &str) -> bool {
    let d = sa(&format!("expand(simplifyFraction(({a}) - ({b})))"));
    d.data.iter().all(|e| e.is_zero())
}

// ---- Limits and cancellation

#[test]
fn expand_huge_power_hits_limits() {
    assert_eq!(
        err("expand((x + y)^100000)"),
        "Expression is too large. The maximum size is 1000000 nodes."
    );
}

#[test]
fn expand_exponent_over_limit() {
    assert_eq!(
        err("expand((x + y)^200000)"),
        "Exponent is too large. The maximum exponent is 100000."
    );
}

#[test]
fn expand_with_small_node_limit() {
    let mut c = ctx();
    c.limits.max_nodes = 1000;
    let r = eval_str("expand((x + y)^200)", &mut c);
    assert!(matches!(r, Err(SymError::TooManyNodes { .. })), "{r:?}");
}

#[test]
fn expand_bits_limit() {
    let mut c = ctx();
    c.limits.max_bits = 1000;
    let r = eval_str("expand((x + 3)^2000)", &mut c);
    assert!(matches!(r, Err(SymError::NumberTooLarge { .. })), "{r:?}");
}

#[test]
fn cancel_flag_stops_expand() {
    let mut c = ctx();
    let arg = Arg::Sym(eval_str("(x + y + z)^30", &mut c).unwrap());
    c.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let r = funcs::call("expand", &[arg], 1, &mut c).unwrap();
    assert_eq!(r.unwrap_err(), SymError::Cancelled);
}

#[test]
fn cancel_flag_stops_gcd() {
    let mut c = ctx();
    let a = Arg::Sym(eval_str("x^20 - 1", &mut c).unwrap());
    let b = Arg::Sym(eval_str("x^15 - 1", &mut c).unwrap());
    c.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let r = funcs::call("gcd", &[a, b], 1, &mut c).unwrap();
    assert_eq!(r.unwrap_err(), SymError::Cancelled);
}

#[test]
fn cancel_flag_from_another_thread() {
    let mut c = ctx();
    let arg = Arg::Sym(eval_str("(x + y + z + w)^60", &mut c).unwrap());
    let flag = c.cancel.clone();
    let h = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(5));
        flag.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let r = funcs::call("expand", &[arg], 1, &mut c).unwrap();
    h.join().unwrap();
    // either finished before the flag or stopped by it, never a panic or another error
    assert!(r.is_ok() || r == Err(SymError::Cancelled), "{r:?}");
}

// ---- expand options

#[test]
fn expand_arithmetic_only() {
    let out = call1(
        "expand",
        vec![s("(sin(3*x) + 1)^2"), t("ArithmeticOnly"), yes()],
    );
    // doc text sin(3*x)^2 + 2*sin(3*x) + 1, in the canonical term order of the printer
    assert_eq!(out, rows("sin(3*x)^2 + 2*sin(3*x) + 1"));
    assert_eq!(
        call1("expand", vec![s("sin(5*x)"), t("ArithmeticOnly"), yes()]),
        "sin(5*x)"
    );
}

#[test]
fn expand_log_needs_ignore_analytic_constraints() {
    assert_eq!(rows("expand(log(x*y))"), "log(x*y)");
    let out = call1(
        "expand",
        vec![s("log(x*y)"), t("IgnoreAnalyticConstraints"), yes()],
    );
    assert_eq!(out, "log(x) + log(y)");
    let out = call1(
        "expand",
        vec![s("log(x^2*y)"), t("IgnoreAnalyticConstraints"), yes()],
    );
    assert!(same(&out, "2*log(x) + log(y)"), "{out}");
}

#[test]
fn expand_bad_option() {
    assert_eq!(
        call_err("expand", vec![s("x"), t("Trig"), yes()]),
        "Invalid option 'Trig'."
    );
    assert_eq!(
        call_err("expand", vec![s("x"), t("ArithmeticOnly")]),
        "Option 'ArithmeticOnly' needs a value."
    );
}

#[test]
fn expand_keeps_shape_and_is_idempotent() {
    let a = sa("expand([(x + 1)^2; (x - y)^3])");
    assert_eq!(a.dims, vec![2, 1]);
    for e in [
        "(x + 1)^5",
        "(a + b)*(c + d)*(e + 1)",
        "sin(x + y)^2",
        "(x + 1/x)^3",
    ] {
        let once = rows(&format!("expand({e})"));
        let twice = rows(&format!("expand(expand({e}))"));
        assert_eq!(once, twice, "{e}");
    }
}

#[test]
fn expand_trig_multiples_bounded() {
    assert_eq!(rows("expand(sin(65*x))"), "sin(65*x)");
    assert!(same("expand(cos(4*x))", "8*cos(x)^4 - 8*cos(x)^2 + 1"));
}

#[test]
fn expand_tan_multiple_equivalent() {
    // tan(3x) = (3t - t^3)/(1 - 3t^2); printed shape not pinned by the doc page.
    let out = rows("expand(tan(3*x))");
    assert!(out.contains("tan(x)"), "{out}");
    assert!(
        same(&out, "(3*tan(x) - tan(x)^3)/(1 - 3*tan(x)^2)"),
        "{out}"
    );
}

#[test]
fn expand_text_argument_rejected() {
    assert_eq!(
        call_err("expand", vec![t("x + 1")]),
        "Invalid option 'x + 1'."
    );
    let e = call_err("collect", vec![t("x + 1")]);
    assert!(e.starts_with("Text arguments are not valid here."), "{e}");
}

#[test]
fn expand_doc_option_examples() {
    let out = call1(
        "expand",
        vec![s("(sin(3*x) - 1)^2"), t("ArithmeticOnly"), yes()],
    );
    assert_eq!(out, rows("sin(3*x)^2 - 2*sin(3*x) + 1"));
    let out = call1(
        "expand",
        vec![s("log((a*b/c)^2)"), t("IgnoreAnalyticConstraints"), yes()],
    );
    assert_eq!(out, rows("2*log(a) + 2*log(b) - 2*log(c)"));
}

// ---- collect (doc shape with a parenthesized coefficient first is not pinned: equivalence)

#[test]
fn collect_equivalences() {
    assert!(same("collect((x - a)*(x - b))", "x^2 + (-a - b)*x + a*b"));
    assert!(same(
        "collect(x^2*y + y*x - x^2 - 2*x, [x y])",
        "x^2*y + y*x - x^2 - 2*x"
    ));
    assert!(same("collect((x + 1)*(y + 1), y)", "(x + 1)*y + x + 1"));
}

#[test]
fn collect_function_call_variable() {
    assert_eq!(
        rows("collect(exp(x)*y + exp(x)*z + x, exp(x))"),
        "x + exp(x)*(y + z)"
    );
}

#[test]
fn collect_bad_variable() {
    assert_eq!(
        err("collect(x^2 + x, x + 1)"),
        "Variables must be symbolic variables or function calls."
    );
}

// ---- coeffs

#[test]
fn coeffs_two_outputs_descending() {
    let r = call_n("coeffs", vec![s("16*x^2 + 19*x + 11")], 2).unwrap();
    assert_eq!(show(&r[0]), "[16, 19, 11]");
    assert_eq!(show(&r[1]), "[x^2, x, 1]");
}

#[test]
fn coeffs_all_option() {
    assert_eq!(call1("coeffs", vec![s("3*x^2"), t("All")]), "[3, 0, 0]");
    let r = call_n("coeffs", vec![s("x^3 - 2*x"), s("x"), t("All")], 2).unwrap();
    assert_eq!(show(&r[0]), "[1, 0, -2, 0]");
    assert_eq!(show(&r[1]), "[x^3, x^2, x, 1]");
    assert_eq!(call1("coeffs", vec![s("sym(5)"), t("All")]), "5");
}

#[test]
fn coeffs_multivariate_terms() {
    let r = call_n(
        "coeffs",
        vec![s("x^3 + 2*x^2*y + 3*x*y^2 + 4*y^3"), s("[x y]")],
        2,
    )
    .unwrap();
    assert_eq!(show(&r[0]), "[1, 2, 3, 4]");
    assert_eq!(show(&r[1]), "[x^3, x^2*y, x*y^2, y^3]");
    let r = call_n("coeffs", vec![s("a*x^2 + b*x*y + c"), s("[x y]")], 2).unwrap();
    assert_eq!(show(&r[0]), "[a, b, c]");
    assert_eq!(show(&r[1]), "[x^2, x*y, 1]");
}

#[test]
fn coeffs_function_variable_two_outputs() {
    let r = call_n("coeffs", vec![s("exp(x)^2*y + 3*exp(x)"), s("exp(x)")], 2).unwrap();
    assert_eq!(show(&r[0]), "[y, 3]");
    assert_eq!(show(&r[1]), "[exp(x)^2, exp(x)]");
}

#[test]
fn coeffs_errors() {
    assert_eq!(
        call_err("coeffs", vec![s("x"), t("Bogus")]),
        "Invalid option 'Bogus'."
    );
    assert_eq!(
        err("coeffs(sin(x) + x, x)"),
        "Unable to compute coefficients: input must be a polynomial in the specified variables."
    );
    assert_eq!(err("coeffs([x, y])"), "Input must be a scalar polynomial.");
}

#[test]
fn coeffs_zero_is_empty() {
    let a = sa("coeffs(sym(0))");
    assert_eq!(a.dims, vec![1, 0]);
}

// ---- numden

#[test]
fn numden_two_outputs() {
    let cases = [
        ("x/y + y/x", "x^2 + y^2", "x*y"),
        ("sym(4/5)", "4", "5"),
        ("x/2 + 1/3", "3*x + 2", "6"),
        ("-1/(1 - x)", "1", "x - 1"),
        ("(x^2 - 1)/(x + 1)", "x - 1", "1"),
        ("sym(0)", "0", "1"),
        ("3/(4*x)", "3", "4*x"),
        ("1/x + 1/(x + 1)", "2*x + 1", "x^2 + x"),
        ("sym(1/2 + 1i/3)", "3 + 2i", "6"),
        ("x/(2 + 2i)", "x*(1 - 1i)", "4"),
    ];
    for (e, n, d) in cases {
        let r = call_n("numden", vec![s(e)], 2).unwrap();
        assert_eq!(show(&r[0]), n, "{e}");
        assert_eq!(show(&r[1]), d, "{e}");
    }
}

#[test]
fn numden_matrix() {
    let r = call_n("numden", vec![s("[1/x, 3/4; x/(x + 1), 2]")], 2).unwrap();
    assert_eq!(show(&r[0]), "[1, 3]; [x, 2]");
    assert_eq!(show(&r[1]), "[x, 4]; [x + 1, 1]");
}

// ---- horner, poly2sym, sym2poly, polynomialDegree

#[test]
fn horner_forms() {
    assert_eq!(
        rows("horner(x^3 - 6*x^2 + 11*x - 6)"),
        "x*(x*(x - 6) + 11) - 6"
    );
    assert!(same(
        "horner(x^2*y + x*y^2 + y + 1, [x y])",
        "x^2*y + x*y^2 + y + 1"
    ));
    assert_eq!(rows("horner(sin(x) + x)"), "x + sin(x)");
}

#[test]
fn poly2sym_double_and_variable() {
    let c = Arg::Double {
        dims: vec![1, 3],
        re: vec![1.0, -2.0, 0.5],
        im: None,
    };
    assert_eq!(call1("poly2sym", vec![c.clone()]), "x^2 - 2*x + 1/2");
    assert_eq!(call1("poly2sym", vec![c, s("t")]), "t^2 - 2*t + 1/2");
    assert_eq!(
        err("poly2sym([1 2; 3 4])"),
        "Coefficients must be a vector."
    );
    assert_eq!(err("poly2sym([1 2], [x y])"), "Variable must be a scalar.");
}

#[test]
fn sym2poly_returns_double() {
    let r = call_n("sym2poly", vec![s("x^3 - 2*x - 5")], 1).unwrap();
    assert_eq!(
        r[0],
        Arg::Double {
            dims: vec![1, 4],
            re: vec![1.0, 0.0, -2.0, -5.0],
            im: None
        }
    );
    let r = call_n("sym2poly", vec![s("x^2 + 1i")], 1).unwrap();
    assert_eq!(
        r[0],
        Arg::Double {
            dims: vec![1, 3],
            re: vec![1.0, 0.0, 0.0],
            im: Some(vec![0.0, 0.0, 1.0])
        }
    );
    let r = call_n("sym2poly", vec![s("sym(0)")], 1).unwrap();
    assert_eq!(r[0], Arg::scalar_f64(0.0));
}

#[test]
fn sym2poly_errors() {
    assert_eq!(err("sym2poly(sin(x))"), "Not a polynomial.");
    assert_eq!(err("sym2poly(x^(1/2) + 1)"), "Not a polynomial.");
    assert_eq!(err("sym2poly(1/x)"), "Not a polynomial.");
    assert_eq!(
        err("sym2poly(x*y + 1)"),
        "Input has more than one symbolic variable."
    );
    assert_eq!(
        err("sym2poly([x, x^2])"),
        "Input must be a scalar polynomial."
    );
}

#[test]
fn polynomial_degree_double_output() {
    let r = call_n("polynomialDegree", vec![s("[x^2, x*y^3; 1, x + 1]")], 1).unwrap();
    assert_eq!(
        r[0],
        Arg::Double {
            dims: vec![2, 2],
            re: vec![2.0, 0.0, 4.0, 1.0],
            im: None
        }
    );
    assert_eq!(
        err("polynomialDegree(sin(x)*x, x)"),
        "Input must be a polynomial in the specified variables."
    );
}

// ---- gcd / lcm

#[test]
fn gcd_of_four_polynomials() {
    assert_eq!(rows("gcd(x^4 - 1, x^6 - 1, x^2 - 1, x^3 - x)"), "x^2 - 1");
}

#[test]
fn lcm_of_four_numbers_and_polys() {
    assert_eq!(rows("lcm(sym(2), sym(3), sym(4), sym(5))"), "60");
    assert!(same("lcm(x, x + 1, x - 1, x^2)", "x^2*(x + 1)*(x - 1)"));
}

#[test]
fn gcd_scalar_expansion_and_sizes() {
    assert_eq!(rows("gcd(sym([4 6 9]), sym(6))"), "[2, 6, 3]");
    assert_eq!(rows("gcd([x^2 - 1; x^2 + x], x + 1)"), "[x + 1]; [x + 1]");
    let e = err("gcd(sym([1 2]), sym([1 2 3]))");
    assert!(!e.is_empty());
    assert_eq!(rows("gcd(-x - 1)"), "x + 1");
    assert_eq!(err("gcd()"), "Not enough input arguments.");
    assert_eq!(
        call_n("gcd", vec![s("sym([64 44])")], 2)
            .unwrap_err()
            .to_string(),
        "gcd and lcm with more than one output (Bezout coefficients) are not supported yet."
    );
}

#[test]
fn gcd_high_degree() {
    let g = rows("gcd((x + 1)^20*(x - 2), (x + 1)^15*(x + 3))");
    assert_eq!(g, rows("expand((x + 1)^15)"));
}

#[test]
fn gcd_three_variables() {
    let g = rows("gcd(expand((x + y*z)*(x - z)^2*(y + 1)), expand((x + y*z)*(y + 1)^2*(z + 2)))");
    assert!(same(&g, "(x + y*z)*(y + 1)"), "{g}");
}

#[test]
fn gcd_coprime_many_variables_is_fast() {
    // coprime by construction; the PRS alone took minutes on inputs of this shape
    let start = std::time::Instant::now();
    let g = rows(
        "gcd(expand((a*c1 + b*s1 - d)^3*(c2*m + s2*l - 1)^2), expand((a*s2 - b*c1 + m)^3*(l*c1 - d*s1 + 2)^2))",
    );
    assert_eq!(g, "1");
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

#[test]
fn gcd_common_factor_many_variables_still_found() {
    let g = rows(
        "gcd(expand((a*c1 + b*s1 - d)*(c2*m + s2*l - 1)^2), expand((a*c1 + b*s1 - d)*(l*c1 - d*s1 + 2)))",
    );
    assert!(
        same(&g, "a*c1 + b*s1 - d") || same(&g, "d - a*c1 - b*s1"),
        "{g}"
    );
}

#[test]
fn gcd_rational_and_complex() {
    assert_eq!(rows("gcd(sym([1/2 2/3]), sym(1/4))"), "[1/4, 1/12]");
    assert_eq!(rows("gcd(x^2 + 1, x - 1i)"), "x - 1i");
    assert_eq!(rows("lcm(sym(0), sym(0))"), "0");
    assert_eq!(rows("lcm(6, 2*x + 4)"), "6*x + 12");
}

#[test]
fn gcd_non_polynomial_generators() {
    assert_eq!(rows("gcd(exp(x)^2 - 1, exp(x) + 1)"), "exp(x) + 1");
    assert_eq!(rows("gcd(x^(1/2)*y, y^2)"), "y");
}

// ---- simplifyFraction

#[test]
fn simplify_fraction_expand_option() {
    let e = "((y + 1)^3*x)/((x^3 - x*(x + 1)*(x - 1))*y)";
    assert_eq!(rows(&format!("simplifyFraction({e})")), "(y + 1)^3/y");
    assert_eq!(
        call1("simplifyFraction", vec![s(e), t("Expand"), yes()]),
        "(y^3 + 3*y^2 + 3*y + 1)/y"
    );
    assert_eq!(
        call_err("simplifyFraction", vec![s(e), t("Factor"), yes()]),
        "Invalid option 'Factor'."
    );
}

#[test]
fn simplify_fraction_equivalences() {
    for e in [
        "(x^3 - y^3)/(x^2 - y^2)",
        "(a*x + a*y)/(b*x + b*y)",
        "1/(x - 1) - 1/(x + 1)",
        "(x^2 + x)/(x^3 + 2*x^2 + x)",
    ] {
        let out = rows(&format!("simplifyFraction({e})"));
        assert!(same(&out, e), "{e} -> {out}");
    }
    assert_eq!(
        rows("simplifyFraction((x^3 - y^3)/(x^2 - y^2))"),
        "(x^2 + x*y + y^2)/(x + y)"
    );
}

// ---- Poly API

#[test]
fn poly_round_trip_and_division() {
    let c = ctx();
    let e = sa("(x + 2*y)^3*sin(z)").data[0].clone();
    let mut gens = Gens::new();
    let p = poly::to_poly(&e, &mut gens, &c).unwrap();
    assert_eq!(p.terms.len(), 4);
    assert_eq!(gens.list.len(), 3);
    let back = poly::from_poly(&p, &gens, &c).unwrap();
    assert_eq!(to_matlab(&back), rows("expand((x + 2*y)^3*sin(z))"));
    let q = poly::to_poly(&sa("x + 2*y").data[0], &mut gens, &c).unwrap();
    let d = p.div_exact(&q, &c).unwrap().unwrap();
    assert_eq!(d.terms.len(), 3);
    let r = poly::to_poly(&sa("x + 3").data[0], &mut gens, &c).unwrap();
    assert!(p.div_exact(&r, &c).unwrap().is_none());
}

#[test]
fn poly_zero_and_constants() {
    let c = ctx();
    let z = Poly::zero();
    assert!(z.is_zero());
    assert_eq!(z.pow(0, &c).unwrap(), Poly::one());
    let two = Poly::constant(Number::int(2));
    assert_eq!(two.pow(10, &c).unwrap(), Poly::constant(Number::int(1024)));
    let g = poly::poly_gcd(&z, &z, &c).unwrap();
    assert!(g.is_zero());
    assert_eq!(
        poly::poly_gcd(&two, &Poly::generator(0, 1), &c).unwrap(),
        Poly::one()
    );
}

#[test]
fn poly_gcd_exact_division_property() {
    let c = ctx();
    let mut gens = Gens::new();
    let a = poly::to_poly(&sa("(x - y)^3*(x + y + 1)*(z + 2)").data[0], &mut gens, &c).unwrap();
    let b = poly::to_poly(&sa("(x - y)^2*(z + 2)^2*(x - 1)").data[0], &mut gens, &c).unwrap();
    let g = poly::poly_gcd(&a, &b, &c).unwrap();
    assert!(a.div_exact(&g, &c).unwrap().is_some());
    assert!(b.div_exact(&g, &c).unwrap().is_some());
    let want = poly::to_poly(&sa("(x - y)^2*(z + 2)").data[0], &mut gens, &c).unwrap();
    let ratio = g.div_exact(&want, &c).unwrap().unwrap();
    assert!(ratio.is_constant());
}

#[test]
fn expand_relation_and_numbers() {
    assert_eq!(rows("expand((x + 1)^2 == 0)"), "x^2 + 2*x + 1 == 0");
    assert_eq!(rows("expand(sym(7))"), "7");
    assert_eq!(rows("expand(pi*(x + 1))"), rows("pi*x + pi"));
}

/// Timings for the report: `cargo test -p matsym --profile gate --test poly -- --ignored --nocapture`.
#[test]
#[ignore]
fn bench_poly() {
    for e in [
        "expand((x + y + z)^30)",
        "expand((x + 1)^1000)",
        "gcd(expand((x + 1)^40*(x - 2)), expand((x + 1)^30*(x + 3)))",
        "gcd(expand((x + y + z)^6*(x - y)), expand((x + y + z)^4*(x + y)))",
        "simplifyFraction(expand((x + y)^8*(x - 1))/expand((x + y)^5*(x + 1)))",
    ] {
        let t0 = std::time::Instant::now();
        let r = sa(e);
        println!(
            "{:>8.1} ms  {e} ({} chars)",
            t0.elapsed().as_secs_f64() * 1e3,
            to_matlab(&r.data[0]).len()
        );
    }
}

#[test]
fn coeffs_all_two_variables_doc_example() {
    // MATLAB coeffs doc: [c,t] = coeffs(a*x^2 + b*y, [y x], 'All').
    let r = call_n("coeffs", vec![s("a*x^2 + b*y"), s("[y x]"), t("All")], 2).unwrap();
    assert_eq!(show(&r[0]), "[0, 0, b]; [a, 0, 0]");
    assert_eq!(show(&r[1]), "[x^2*y, x*y, y]; [x^2, x, 1]");
}

#[test]
fn fix_round_bounds_and_shapes() {
    // i64::MIN exponent and trig multiple must not overflow or loop.
    let a = sa("expand((x + 1)^(-9223372036854775808))");
    assert_eq!(a.numel(), 1);
    let _ = call_n("expand", vec![s("sin(-9223372036854775808*x)")], 1);
    // tan pole: tan(x + pi/2) = -1/tan(x) (SymPy: -cot(x)).
    let shown = rows("expand(tan(x + pi/2))");
    assert!(!shown.contains("Inf"), "{shown}");
    assert_eq!(shown, rows("-1/tan(x)"));
    // Repeated variables count once.
    assert_eq!(rows("collect(x + y, [x x])"), rows("collect(x + y, x)"));
    // gcd sizes: scalar or equal sizes only.
    assert_eq!(
        call_err("gcd", vec![s("[2 3]"), s("[4; 6]")]),
        "Input arguments must be scalars or arrays of the same size."
    );
    assert_eq!(rows("gcd([4 6], 2)"), "[2, 2]");
}
