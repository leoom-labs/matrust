//! r1 stage 3: quorem, partfrac (FactorMode), root objects, poles.
//! Behaviour follows the MathWorks doc pages; expected values from SymPy (sp.div, sp.apart,
//! sp.CRootOf at 30 digits, sp.residue) as recorded in tests/cases/ratfun.tsv and below.

use matsym::funcs::{self, Arg};
use matsym::*;

/// Array rows without the display brackets and column padding.
fn plain(a: &SymArray) -> String {
    array_rows(a)
        .iter()
        .map(
            |r| match r.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                Some(inner) => inner
                    .split(", ")
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join(", "),
                None => r.clone(),
            },
        )
        .collect::<Vec<_>>()
        .join("; ")
}

fn show(text: &str) -> String {
    let mut ctx = Context::default();
    match eval_str(text, &mut ctx) {
        Ok(a) => plain(&a),
        Err(e) => format!("error: {e}"),
    }
}

fn sym(ctx: &mut Context, s: &str) -> Arg {
    Arg::Sym(eval_str(s, ctx).unwrap_or_else(|e| panic!("{s}: {e}")))
}

fn text(s: &str) -> Arg {
    Arg::Text(s.to_string())
}

fn rows(a: &Arg) -> String {
    match a {
        Arg::Sym(s) => plain(s),
        Arg::Double { re, .. } => re
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("; "),
        other => format!("{other:?}"),
    }
}

fn call_n(name: &str, args: &[Arg], nargout: usize, ctx: &mut Context) -> Result<Vec<Arg>, String> {
    funcs::call(name, args, nargout, ctx)
        .expect("registered")
        .map_err(|e| e.to_string())
}

fn outs(name: &str, args: &[&str], nargout: usize) -> Vec<String> {
    let mut ctx = Context::default();
    let a: Vec<Arg> = args.iter().map(|s| sym(&mut ctx, s)).collect();
    call_n(name, &a, nargout, &mut ctx)
        .unwrap_or_else(|e| panic!("{name}: {e}"))
        .iter()
        .map(rows)
        .collect()
}

fn partfrac_mode(f: &str, mode: &str) -> Result<SymArray, String> {
    let mut ctx = Context::default();
    let args = [
        sym(&mut ctx, f),
        sym(&mut ctx, "x"),
        text("FactorMode"),
        text(mode),
    ];
    match call_n("partfrac", &args, 1, &mut ctx)?.remove(0) {
        Arg::Sym(s) => Ok(s),
        other => panic!("not sym: {other:?}"),
    }
}

/// Complex value of a scalar sym after x -> t.
fn value_at(e: &SymArray, t: f64) -> (f64, f64) {
    let mut ctx = Context::default();
    let args = [
        Arg::Sym(e.clone()),
        sym(&mut ctx, "x"),
        Arg::Double {
            dims: vec![1, 1],
            re: vec![t],
            im: None,
        },
    ];
    let s = call_n("subs", &args, 1, &mut ctx).expect("subs").remove(0);
    match call_n("double", &[s], 1, &mut ctx)
        .expect("double")
        .remove(0)
    {
        Arg::Double { re, im, .. } => (re[0], im.map(|v| v[0]).unwrap_or(0.0)),
        other => panic!("not double: {other:?}"),
    }
}

fn same_values(a: &SymArray, f: impl Fn(f64) -> f64) {
    for t in [0.3, 1.7, -2.4] {
        let (re, im) = value_at(a, t);
        let want = f(t);
        assert!(
            (re - want).abs() < 1e-12 * want.abs().max(1.0),
            "at {t}: {re} vs {want}"
        );
        assert!(im.abs() < 1e-12, "at {t}: imaginary part {im}");
    }
}

// ---------------------------------------------------------------- quorem

#[test]
fn quorem_doc_bivariate_in_y() {
    let o = outs("quorem", &["x^3*y^4 - 2*x*y + 5*x + 1", "x*y", "y"], 2);
    assert_eq!(o, ["x^2*y^3 - 2", "5*x + 1"]);
}

#[test]
fn quorem_doc_univariate() {
    let o = outs("quorem", &["x^5", "x^3 - 2*x + 5"], 2);
    assert_eq!(o[0], "x^2 + 2");
    assert_eq!(
        show("expand(x^5 - quorem(x^5, x^3 - 2*x + 5)*(x^3 - 2*x + 5))"),
        "4*x - 5*x^2 - 10"
    );
}

#[test]
fn quorem_doc_integers() {
    assert_eq!(
        outs("quorem", &["sym(10)^5", "sym(985)"], 2),
        ["101", "515"]
    );
}

#[test]
fn quorem_integer_small() {
    assert_eq!(outs("quorem", &["sym(17)", "sym(5)"], 2), ["3", "2"]);
}

#[test]
fn quorem_exact_division() {
    assert_eq!(
        outs("quorem", &["x^4 - 1", "x - 1"], 2),
        ["x^3 + x^2 + x + 1", "0"]
    );
}

#[test]
fn quorem_rational_coefficients() {
    assert_eq!(
        outs("quorem", &["2*x^3 + 3", "2*x + 1"], 2),
        ["x^2 - x/2 + 1/4", "11/4"]
    );
}

#[test]
fn quorem_lower_degree_numerator() {
    assert_eq!(outs("quorem", &["x^2", "x^3"], 2), ["0", "x^2"]);
}

#[test]
fn quorem_parameter_field() {
    // sp.div(x**2 + a*x, a*x + 1, x)
    let o = outs("quorem", &["x^2 + a*x", "a*x + 1"], 2);
    assert_eq!(o[0], "x/a + (a^2 - 1)/a^2");
    assert_eq!(
        show("simplify(x^2 + a*x - quorem(x^2 + a*x, a*x + 1)*(a*x + 1) - (1 - a^2)/a^2)"),
        "0"
    );
}

#[test]
fn quorem_elementwise_array() {
    assert_eq!(
        outs("quorem", &["[x^2, x^3]", "x + 1"], 2),
        ["x - 1, x^2 - x + 1", "1, -1"]
    );
}

#[test]
fn quorem_constant_divisor() {
    assert_eq!(
        outs("quorem", &["x^3 + 1", "sym(2)"], 2),
        ["x^3/2 + 1/2", "0"]
    );
}

#[test]
fn quorem_explicit_var_x() {
    assert_eq!(show("quorem(x^3*y + y^2, x + y, x)"), "x^2*y - x*y^2 + y^3");
}

#[test]
fn quorem_remainder_degree() {
    assert_eq!(
        outs("quorem", &["x^6 + x + 1", "x^2 + 1"], 2),
        ["x^4 - x^2 + 1", "x"]
    );
}

#[test]
fn quorem_division_by_zero_errors() {
    assert!(show("quorem(x^2, sym(0))").starts_with("error:"));
}

// ---------------------------------------------------------------- partfrac

#[test]
fn partfrac_doc_repeated_factor() {
    assert_eq!(
        show("partfrac(x^2/(x^3 - 3*x + 2), x)"),
        "1/(3*(x - 1)^2) + 5/(9*(x - 1)) + 4/(9*(x + 2))"
    );
}

#[test]
fn partfrac_doc_parameter() {
    assert_eq!(
        show("partfrac(a^2/(a^2 - b^2), a)"),
        "b/(2*(a - b)) - b/(2*(a + b)) + 1"
    );
}

#[test]
fn partfrac_doc_rational_mode_irreducible() {
    assert_eq!(show("partfrac(1/(x^3 + 2), x)"), "1/(x^3 + 2)");
    let r = partfrac_mode("1/(x^3 + 2)", "rational").expect("rational");
    assert_eq!(array_rows(&r).join("; "), "1/(x^3 + 2)");
}

#[test]
fn partfrac_doc_real_mode() {
    let r = partfrac_mode("1/(x^3 + 2)", "real").expect("real");
    let s = array_rows(&r).join("; ");
    // SymPy: real root -2^(1/3) = -1.2599210498948731647672106072782, residue 1/(3*2^(2/3))
    assert!(s.contains("1.259921049894873164767210607278"), "{s}");
    assert!(s.contains("0.209986841649145527461201767879"), "{s}");
    assert!(!s.contains('i'), "{s}");
    same_values(&r, |t| 1.0 / (t * t * t + 2.0));
}

#[test]
fn partfrac_doc_complex_mode() {
    let r = partfrac_mode("1/(x^3 + 2)", "complex").expect("complex");
    let s = array_rows(&r).join("; ");
    // complex roots 2^(1/3)*(1/2 +- sqrt(3)/2 i) = 0.62996052494743658238360530363911 +- 1.0911236359717214035600726141898i
    assert!(s.contains("0.6299605249474365823836053036391"), "{s}");
    assert!(s.contains("1.091123635971721403560072614189"), "{s}");
    same_values(&r, |t| 1.0 / (t * t * t + 2.0));
}

#[test]
fn partfrac_doc_full_mode_root_objects() {
    let r = partfrac_mode("1/(x^3 + 2)", "full").expect("full");
    let s = array_rows(&r).join("; ");
    assert!(s.contains("root("), "{s}");
    same_values(&r, |t| 1.0 / (t * t * t + 2.0));
}

#[test]
fn partfrac_full_mode_quadratic_exact() {
    let r = partfrac_mode("1/(x^2 - 2)", "full").expect("full");
    let s = array_rows(&r).join("; ");
    assert!(s.contains("2^(1/2)") && !s.contains("root("), "{s}");
    same_values(&r, |t| 1.0 / (t * t - 2.0));
}

#[test]
fn partfrac_full_mode_complex_quadratic() {
    let r = partfrac_mode("1/(x*(x^2 + 1))", "full").expect("full");
    let s = array_rows(&r).join("; ");
    assert!(s.contains("1i"), "{s}");
    same_values(&r, |t| 1.0 / (t * (t * t + 1.0)));
}

#[test]
fn partfrac_real_mode_keeps_quadratic() {
    let r = partfrac_mode("1/(x^4 + 1)", "real").expect("real");
    let s = array_rows(&r).join("; ");
    assert!(!s.contains('i'), "{s}");
    same_values(&r, |t| 1.0 / (t.powi(4) + 1.0));
}

#[test]
fn partfrac_complex_mode_linear_factors() {
    let r = partfrac_mode("1/(x^2 + 1)", "complex").expect("complex");
    let s = array_rows(&r).join("; ");
    assert!(s.contains("i"), "{s}");
    same_values(&r, |t| 1.0 / (t * t + 1.0));
}

#[test]
fn partfrac_mode_bad_value_errors() {
    assert!(partfrac_mode("1/(x^2 + 1)", "bogus").is_err());
}

#[test]
fn partfrac_mode_bad_name_errors() {
    let mut ctx = Context::default();
    let args = [
        sym(&mut ctx, "1/(x^2+1)"),
        sym(&mut ctx, "x"),
        text("Mode"),
        text("real"),
    ];
    assert!(call_n("partfrac", &args, 1, &mut ctx).is_err());
}

#[test]
fn partfrac_simple_two_poles() {
    assert_eq!(
        show("partfrac(1/(x^2 - 1))"),
        "1/(2*(x - 1)) - 1/(2*(x + 1))"
    );
}

#[test]
fn partfrac_improper_polynomial_part_first() {
    assert_eq!(
        show("partfrac((x^4 + 1)/(x^2 - 1))"),
        "x^2 + 1/(x - 1) - 1/(x + 1) + 1"
    );
}

#[test]
fn partfrac_quadratic_factor_rational() {
    assert_eq!(show("partfrac(1/(x*(x^2 + 1)))"), "1/x - x/(x^2 + 1)");
}

#[test]
fn partfrac_cubed_factor() {
    assert_eq!(
        show("partfrac((3*x + 5)/(x + 1)^3)"),
        "2/(x + 1)^3 + 3/(x + 1)^2"
    );
}

#[test]
fn partfrac_two_symbolic_poles() {
    assert_eq!(
        show("partfrac(1/((x - a)*(x - b)), x)"),
        "1/((a - b)*(x - a)) + 1/((b - a)*(x - b))"
    );
}

#[test]
fn partfrac_polynomial_unchanged() {
    assert_eq!(show("partfrac(x^2)"), "x^2");
}

#[test]
fn partfrac_constant_unchanged() {
    assert_eq!(show("partfrac(sym(3)/4)"), "3/4");
}

#[test]
fn partfrac_quartic_mixed() {
    assert_eq!(
        show("partfrac(1/(x^4 - 1))"),
        "1/(4*(x - 1)) - 1/(4*(x + 1)) - 1/(2*(x^2 + 1))"
    );
}

#[test]
fn partfrac_elementwise() {
    assert_eq!(
        show("partfrac([1/(x^2 - 1), x/(x + 1)])"),
        "1/(2*(x - 1)) - 1/(2*(x + 1)), 1 - 1/(x + 1)"
    );
}

#[test]
fn partfrac_repeated_quadratic() {
    assert_eq!(
        show("partfrac((x^3 + 2*x)/(x^2 + 1)^2)"),
        "x/(x^2 + 1)^2 + x/(x^2 + 1)"
    );
}

#[test]
fn partfrac_symbolic_improper() {
    assert_eq!(
        show("partfrac(x^3/(x - a)^2, x)"),
        "a^3/(x - a)^2 + (3*a^2)/(x - a) + 2*a + x"
    );
}

#[test]
fn partfrac_irrational_split_stays_rational() {
    assert_eq!(show("partfrac(1/(x^2 - 2))"), "1/(x^2 - 2)");
}

// ---------------------------------------------------------------- root

#[test]
fn root_doc_column_of_objects() {
    assert_eq!(
        show("root(x^3 + 1, x)"),
        "root(x^3 + 1, x, 1); root(x^3 + 1, x, 2); root(x^3 + 1, x, 3)"
    );
}

#[test]
fn root_doc_golden_vpa() {
    assert_eq!(
        show("vpa(root(x^2 - x - 1, x))"),
        "-0.61803398874989484820458683436564; 1.6180339887498948482045868343656"
    );
}

#[test]
fn root_doc_cubic_vpa_order() {
    // order: real roots ascending, then complex by real part, then imaginary part
    let s = show("vpa(root(x^3 + 3*x - 16, x))");
    let r: Vec<&str> = s.split("; ").map(str::trim).collect();
    assert_eq!(r[0], "2.1267693318103912337456401562601");
    assert!(
        r[1].ends_with("- 2.5283118563671914055545884653776i"),
        "{s}"
    );
    assert!(
        r[2].ends_with("+ 2.5283118563671914055545884653776i"),
        "{s}"
    );
}

#[test]
fn root_doc_simplify_identity() {
    assert_eq!(
        show("simplify(sin(root(x^6 + x, x, 1))^2 + cos(root(x^6 + x, x, 1))^2)"),
        "1"
    );
}

#[test]
fn root_doc_subs_parameter() {
    assert_eq!(
        show("subs(root(x^2 + b*x, x, 1), b, 5)"),
        "root(x^2 + 5*x, x, 1)"
    );
}

#[test]
fn root_kth_prints_unevaluated() {
    assert_eq!(show("root(x^2 - 2, x, 2)"), "root(x^2 - 2, x, 2)");
}

#[test]
fn root_quintic_vpa() {
    // sp.CRootOf(x**5 - x - 1, 0).evalf(32)
    assert_eq!(
        show("vpa(root(x^5 - x - 1, x, 1))"),
        "1.1673039782614186842560458998548"
    );
}

#[test]
fn root_vpa_digits_argument() {
    assert_eq!(show("vpa(root(x^3 - 2, x, 1), 10)"), "1.25992105");
}

#[test]
fn root_simplify_quadratic_exact() {
    assert_eq!(
        show("simplify(root(x^2 - x - 1, x, 1))"),
        "-(5^(1/2) - 1)/2"
    );
    assert_eq!(show("expand(root(x^2 - 2, x, 2))"), "2^(1/2)");
}

#[test]
fn root_simplify_rational_root() {
    assert_eq!(show("simplify(root(x^3 - 1, x, 1))"), "1");
}

#[test]
fn root_simplify_irreducible_quintic_stays() {
    assert_eq!(
        show("simplify(root(x^5 - x - 1, x, 1))"),
        "root(x^5 - x - 1, x, 1)"
    );
}

#[test]
fn root_repeated_roots_listed() {
    assert_eq!(show("vpa(root((x - 1)^2*(x + 2), x))"), "-2.0; 1.0; 1.0");
}

#[test]
fn root_pure_imaginary() {
    assert_eq!(show("vpa(root(x^2 + 1, x))"), "-1.0i; 1.0i");
}

#[test]
fn root_double_value() {
    let mut ctx = Context::default();
    let r = sym(&mut ctx, "root(x^5 - x - 1, x, 1)");
    match call_n("double", &[r], 1, &mut ctx)
        .expect("double")
        .remove(0)
    {
        Arg::Double { re, .. } => assert!((re[0] - 1.1673039782614187).abs() < 1e-15),
        other => panic!("{other:?}"),
    }
}

#[test]
fn root_index_out_of_range_errors() {
    assert!(show("root(x^2 - 2, x, 3)").starts_with("error:"));
}

#[test]
fn root_constant_polynomial_is_empty() {
    assert!(show("root(sym(5), x)").contains("Empty") || show("root(sym(5), x)").is_empty());
}

// ---------------------------------------------------------------- poles

#[test]
fn poles_doc_complex_pole() {
    assert_eq!(show("poles(1/(x - 1i))"), "1i");
}

#[test]
fn poles_doc_ignores_entire_numerator() {
    assert_eq!(show("poles(sin(x)/(x - 1))"), "1");
}

#[test]
fn poles_doc_variable_choice() {
    assert_eq!(show("poles(1/((x - 1)*(a - 2)))"), "1");
    assert_eq!(show("poles(1/((x - 1)*(a - 2)), a)"), "2");
}

#[test]
fn poles_doc_tan_interval() {
    assert_eq!(show("poles(tan(x), x, -pi, pi)"), "-pi/2; pi/2");
}

#[test]
fn poles_doc_orders_and_residues() {
    // sp.residue(tan(x)/(x-1)**3, x, pi/2) = -1/(pi/2 - 1)**3 ; at 1: order 3, residue from series
    let o = outs("poles", &["tan(x)/(x - 1)^3", "x", "-pi", "pi"], 3);
    assert_eq!(o[1], "1; 1; 3");
    // sp.residue(tan(x)/(x - 1)**3, x, pi/2) = -1/(pi/2 - 1)**3 = -5.3772...
    let r: Vec<&str> = o[2].split("; ").collect();
    assert_eq!(r.len(), 3, "{}", o[2]);
    let v = show(&format!("vpa({}, 20)", r[1]));
    let want = -1.0 / (std::f64::consts::FRAC_PI_2 - 1.0_f64).powi(3);
    assert!(
        (v.parse::<f64>().unwrap_or(f64::NAN) - want).abs() < 1e-9,
        "{v} vs {want}"
    );
}

#[test]
fn poles_doc_order_two_at_zero() {
    let o = outs("poles", &["a/(x^2*(x - 1))", "x"], 3);
    assert_eq!(o[0], "1; 0");
    assert_eq!(o[1], "1; 2");
    // sp.residue(a/(x**2*(x-1)), x, 1) = a ; at 0: -a
    assert_eq!(o[2], "a; -a");
}

#[test]
fn poles_doc_tan_no_interval_unable() {
    let mut ctx = Context::default();
    let s = eval_str("poles(tan(x))", &mut ctx).expect("poles");
    assert!(s.data.is_empty());
    assert!(
        ctx.warnings.iter().any(|w| w.contains("Unable")),
        "{:?}",
        ctx.warnings
    );
}

#[test]
fn poles_quadratic_residues() {
    // sp.residue(1/(x**2+1), x, +-I) = -+I/2
    let o = outs("poles", &["1/(x^2 + 1)"], 3);
    assert_eq!(o[0], "-1i; 1i");
    assert_eq!(o[1], "1; 1");
    assert_eq!(o[2], "1i/2; -1i/2");
}

#[test]
fn poles_cancelled_factor_removed() {
    assert_eq!(show("poles((x - 1)/(x^2 - 1))"), "-1");
}

#[test]
fn poles_polynomial_empty() {
    assert_eq!(show("size(poles(x^2 + 1))"), "0, 1");
}

#[test]
fn poles_csc_interval() {
    assert_eq!(show("poles(1/sin(x), x, -4, 4)"), "-pi; 0; pi");
}

#[test]
fn poles_double_pole_order() {
    let o = outs("poles", &["exp(x)/(x - 2)^2"], 3);
    assert_eq!(o[0], "2");
    assert_eq!(o[1], "2");
    // sp.residue(exp(x)/(x-2)**2, x, 2) = exp(2)
    assert_eq!(o[2], "exp(2)");
}

#[test]
fn poles_sec_interval() {
    assert_eq!(show("poles(sec(x), x, 0, 4)"), "pi/2");
}

#[test]
fn poles_cot_interval() {
    assert_eq!(show("poles(cot(2*x), x, -2, 2)"), "-pi/2; 0; pi/2");
}

#[test]
fn poles_simple_residue_rational() {
    // sp.residue(1/(x**2 - 4), x, 2) = 1/4
    let o = outs("poles", &["1/(x^2 - 4)"], 3);
    assert_eq!(o[0], "-2; 2");
    assert_eq!(o[2], "-1/4; 1/4");
}

#[test]
fn poles_nonscalar_errors() {
    assert!(show("poles([1/x, 1/(x - 1)])").starts_with("error:"));
}

// ---------------------------------------------------------------- fix round 1 regressions

fn num_of(s: &str) -> f64 {
    show(&format!("vpa({s}, 30)"))
        .parse::<f64>()
        .unwrap_or(f64::NAN)
}

/// simplify(a - b) is 0, else a and b agree at x = 0.37 and x = -1.21.
fn same_fn(a: &str, b: &str) -> bool {
    if show(&format!("simplify(({a}) - ({b}))")) == "0" {
        return true;
    }
    [0.37, -1.21].iter().all(|t| {
        let va = show(&format!("double(subs({a}, x, {t}))"));
        let vb = show(&format!("double(subs({b}, x, {t}))"));
        va == vb || {
            let pa = va.replace(' ', "");
            let pb = vb.replace(' ', "");
            pa == pb
        }
    })
}

#[test]
fn fix_f25_tan_huge_interval_terminates() {
    // used to loop forever (f64 k += 1 stalls near 1e18)
    let s = show("poles(tan(x), x, 1e18, 1e18 + 1024)");
    // 1024/pi = 325.9: 325 or 326 poles k*pi + pi/2 in the interval
    let n = s.split("; ").count();
    assert!(n == 325 || n == 326, "{n}");
    // f64 bounds at 1e15 are exact to 1/8: one or two poles in (1e15, 1e15 + 4)
    let n = show("poles(tan(x), x, 1e15, 1e15 + 4)").split("; ").count();
    assert!(n == 1 || n == 2, "{n}");
}

#[test]
fn fix_f7_residue_sin_over_x2() {
    // sp.residue(sin(x)/x**2, x, 0) = 1, order 1
    let o = outs("poles", &["sin(x)/x^2"], 3);
    assert_eq!(o, ["0", "1", "1"]);
}

#[test]
fn fix_f7_residue_partial_cancel_order_three() {
    // sp.residue(sin(x)/x**3, x, 0) = 0 (order 2); sp.residue(x*cos(x)/x**3,x,0) = 0
    let o = outs("poles", &["(1 - cos(x))/x^4"], 3);
    // (1-cos x)/x^4 = 1/(2x^2) - 1/24 + ...: order 2, residue 0
    assert_eq!(o, ["0", "2", "0"]);
}

#[test]
fn fix_f3_exp_denominator_interval() {
    // sp.residue(1/(exp(x)-1), x, 0) = 1
    let o = outs("poles", &["1/(exp(x) - 1)", "x", "-1", "1"], 3);
    assert_eq!(o, ["0", "1", "1"]);
}

#[test]
fn fix_f3_exp_shifted_pole() {
    // 1/(exp(2*x) - 3): pole at log(3)/2, residue sp.residue = 1/6
    let o = outs("poles", &["1/(exp(2*x) - 3)", "x", "0", "2"], 3);
    assert!((num_of(&o[0]) - 3f64.ln() / 2.0).abs() < 1e-12, "{}", o[0]);
    assert_eq!(o[1], "1");
    assert!((num_of(&o[2]) - 1.0 / 6.0).abs() < 1e-12, "{}", o[2]);
}

#[test]
fn fix_f3_exp_without_interval_warns() {
    let mut ctx = Context::default();
    let s = eval_str("poles(1/(exp(x) - 1))", &mut ctx).expect("poles");
    assert!(s.data.is_empty());
    assert!(
        ctx.warnings.iter().any(|w| w.contains("Unable")),
        "{:?}",
        ctx.warnings
    );
}

#[test]
fn fix_f22_root_object_pole_in_interval() {
    // sp.real_roots(x**3 - 2) = [2**(1/3)] = 1.259921...; residue 1/(3*2**(2/3))
    let o = outs("poles", &["1/(x^3 - 2)", "x", "1", "2"], 3);
    assert!(!o[0].contains(';'), "{}", o[0]);
    assert!((num_of(&o[0]) - 2f64.cbrt()).abs() < 1e-12, "{}", o[0]);
    assert_eq!(o[1], "1");
    assert!(
        (num_of(&o[2]) - 1.0 / (3.0 * 2f64.cbrt().powi(2))).abs() < 1e-12,
        "{}",
        o[2]
    );
    // the interval (2, 3) holds none
    assert_eq!(show("poles(1/(x^3 - 2), x, 2, 3)"), "Empty sym: 0-by-1");
}

#[test]
fn fix_f1_symbolic_coefficient_tan() {
    // a*tan(x): poles +-pi/2 of order 1, residue -a (sp.residue(a*tan(x), x, pi/2) = -a)
    let o = outs("poles", &["a*tan(x)", "x", "-2", "2"], 3);
    assert_eq!(o, ["-pi/2; pi/2", "1; 1", "-a; -a"]);
}

#[test]
fn fix_f4_full_mode_repeated_quadratic() {
    // sp.apart(1/(x**2+1)**2, full=True).doit():
    // -1/(4*(x+I)**2) - 1/(4*(x-I)**2) + I/(4*(x+I)) - I/(4*(x-I))
    let p = partfrac_mode("1/(x^2 + 1)^2", "full").expect("full");
    let s = plain(&p);
    assert!(s.contains("1i"), "{s}");
    assert!(!s.contains("x^2 + 1"), "{s}");
    let want = "-1/(4*(x + 1i)^2) - 1/(4*(x - 1i)^2) + 1i/(4*(x + 1i)) - 1i/(4*(x - 1i))";
    assert!(same_fn(&s, want), "{s}");
    assert!(same_fn(&s, "1/(x^2 + 1)^2"), "{s}");
}

#[test]
fn fix_f4_full_mode_repeated_mixed() {
    // x/((x - 1)*(x^2 + 2)^2), sp.apart(full=True) principal parts at 1, +-sqrt(2)*I
    let f = "x/((x - 1)*(x^2 + 2)^2)";
    let s = plain(&partfrac_mode(f, "full").expect("full"));
    assert!(!s.contains("x^2 + 2"), "{s}");
    assert!(same_fn(&s, f), "{s}");
}

#[test]
fn fix_f16_real_mode_unpaired_complex_root() {
    // 1/(x + 1i) has no conjugate root: stays 1/(x + 1i) (sp.apart gives itself)
    let s = plain(&partfrac_mode("1/(x + 1i)", "real").expect("real"));
    assert_ne!(s, "0");
    assert!(same_fn(&s, "1/(x + 1i)"), "{s}");
}

#[test]
fn fix_f26_tiny_root_kept() {
    // root of 10^80*z - 1 is 1e-80, not 0
    let v = num_of("vpa(root(10^80*z - 1, z, 1))");
    assert!((v / 1e-80 - 1.0).abs() < 1e-12, "{v}");
    let v = num_of("vpa(root(10^80*z^2 - 1, z, 2))");
    assert!((v / 1e-40 - 1.0).abs() < 1e-12, "{v}");
}

#[test]
fn fix_f9_converged_roots_only() {
    // sp.CRootOf(z**12 - 3, 0) = -3**(1/12); well conditioned, must converge
    let v = num_of("vpa(root(z^12 - 3, z, 1))");
    assert!((v + 3f64.powf(1.0 / 12.0)).abs() < 1e-12, "{v}");
}

#[test]
fn fix_f9_complex_coeff_repeated_roots() {
    // (z - 1i)^2 = z^2 - 2i*z - 1: double root at 1i
    assert_eq!(show("vpa(root(z^2 - 2i*z - 1, z, 1))"), "1.0i");
    assert_eq!(show("vpa(root(z^2 - 2i*z - 1, z, 2))"), "1.0i");
    // (z - (1 + 2i))^2 * (z - 3i) = z^3 - (2 + 7i)*z^2 - (15 - 10i)*z + 12 + 9i
    // CRootOf order: 3i (re=0), then 1 + 2i twice (re=1)
    let p = "z^3 - (2 + 7i)*z^2 - (15 - 10i)*z + 12 + 9i";
    assert_eq!(show(&format!("vpa(root({p}, z, 1))")), "3.0i");
    assert_eq!(show(&format!("vpa(root({p}, z, 2))")), "1.0 + 2.0i");
    assert_eq!(show(&format!("vpa(root({p}, z, 3))")), "1.0 + 2.0i");
}

#[test]
fn f1_m13_poles_branch_and_essential_empty() {
    // log(x)/x has a branch point at 0; exp(1/x)/x has an essential singularity at 0: neither is a pole.
    let o1 = outs("poles", &["log(x)/x", "x"], 3);
    assert_eq!(o1[0], "Empty sym: 0-by-1");
    assert_eq!(o1[1], "Empty sym: 0-by-1");
    assert_eq!(o1[2], "Empty sym: 0-by-1");
    let o2 = outs("poles", &["exp(1/x)/x", "x"], 3);
    assert_eq!(o2[0], "Empty sym: 0-by-1");
    assert_eq!(o2[1], "Empty sym: 0-by-1");
    assert_eq!(o2[2], "Empty sym: 0-by-1");
}

#[test]
fn f1_s17_root_value_irrational_coeffs() {
    // SymPy Poly(x**5 + pi*x + 1, x).nroots()[0] = -0.317286341023074...
    let mut ctx = Context::default();
    let r = matsym::eval_str("root(x^5 + pi*x + 1, x, 1)", &mut ctx).unwrap();
    let d = funcs::call("double", &[Arg::Sym(r)], 1, &mut ctx)
        .unwrap()
        .unwrap();
    let Arg::Double { re, .. } = &d[0] else {
        panic!("expected double, got {:?}", d[0]);
    };
    assert!(
        (re[0] - (-0.317_286_341_023_074)).abs() < 1e-10,
        "got {}",
        re[0]
    );
}
