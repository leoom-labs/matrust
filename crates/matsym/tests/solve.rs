//! s1 stage 3: solve (one equation), isolate, finverse. Expected values: MathWorks doc pages
//! (sym.solve, sym.isolate, sym.finverse; behaviour and printed shapes) and SymPy 1.14
//! (`sp.solve`, `sp.solveset`, `sp.nsolve`; expression named in each comment).

use std::sync::atomic::Ordering;

use matsym::funcs::{self, Arg};
use matsym::symfun::SymFun;
use matsym::{Context, SymArray, SymError, array_rows, convert, eval_str};

fn sym(ctx: &mut Context, t: &str) -> Arg {
    Arg::Sym(eval_str(t, ctx).unwrap_or_else(|e| panic!("{t}: {e}")))
}

fn text(t: &str) -> Arg {
    Arg::Text(t.to_string())
}

fn show(a: &Arg) -> String {
    match a {
        Arg::Sym(s) => array_rows(s).join("; "),
        other => format!("{other:?}"),
    }
}

/// `name(args...)` where text items starting with `'` are name/value texts and `true`/`false`
/// are logicals; everything else is a sym expression.
fn args_of(ctx: &mut Context, items: &[&str]) -> Vec<Arg> {
    items
        .iter()
        .map(|t| match *t {
            "true" => Arg::logical(true),
            "false" => Arg::logical(false),
            _ if t.starts_with('\'') => text(t.trim_matches('\'')),
            _ => sym(ctx, t),
        })
        .collect()
}

fn call_in(
    ctx: &mut Context,
    name: &str,
    items: &[&str],
    nargout: usize,
) -> Result<Vec<Arg>, SymError> {
    let args = args_of(ctx, items);
    funcs::call(name, &args, nargout, ctx).expect("known builtin")
}

fn call(name: &str, items: &[&str], nargout: usize) -> Result<Vec<Arg>, SymError> {
    call_in(&mut Context::default(), name, items, nargout)
}

fn solve(items: &[&str]) -> String {
    match call("solve", items, 1) {
        Ok(v) => show(&v[0]),
        Err(e) => format!("error: {e}"),
    }
}

fn err(name: &str, items: &[&str], nargout: usize) -> String {
    match call(name, items, nargout) {
        Ok(v) => panic!("{name}{items:?}: expected an error, got {}", show(&v[0])),
        Err(e) => e.to_string(),
    }
}

fn values(a: &Arg) -> Vec<(f64, f64)> {
    let Arg::Sym(s) = a else { panic!("not sym") };
    let lim = matsym::Limits::default();
    s.data
        .iter()
        .map(|e| convert::to_complex(e, &lim).expect("numeric"))
        .collect()
}

fn rc(items: &[&str]) -> (String, String, String) {
    let mut v: Vec<&str> = items.to_vec();
    v.extend(["'ReturnConditions'", "true"]);
    let out = call("solve", &v, 3).expect("solve");
    assert_eq!(out.len(), 3);
    (show(&out[0]), show(&out[1]), show(&out[2]))
}

// ---- doc examples (sym.solve)

#[test]
fn doc_quadratic() {
    // doc: S = -(b + (b^2 - 4*a*c)^(1/2))/(2*a); -(b - (b^2 - 4*a*c)^(1/2))/(2*a)
    assert_eq!(
        solve(&["a*x^2 + b*x + c == 0"]),
        "[-(b + (b^2 - 4*a*c)^(1/2))/(2*a)]; [ ((b^2 - 4*a*c)^(1/2) - b)/(2*a)]"
    );
}

#[test]
fn doc_quadratic_for_a() {
    // doc: Sa = -(c + b*x)/x^2
    assert_eq!(solve(&["a*x^2 + b*x + c == 0", "a"]), "-(b*x + c)/x^2");
}

#[test]
fn doc_real_true() {
    // doc: S = solve(x^5 == 3125, x, 'Real', true) -> 5
    assert_eq!(solve(&["x^5 == 3125", "x", "'Real'", "true"]), "5");
}

#[test]
fn doc_principal_value() {
    // doc: solve(sin(x) + cos(2*x) == 1, x, 'PrincipalValue', true) -> 0
    assert_eq!(
        solve(&["sin(x) + cos(2*x) == 1", "x", "'PrincipalValue'", "true"]),
        "0"
    );
    // all solutions on the principal branches (SymPy solveset on [0, pi): 0, pi/6, 5*pi/6)
    assert_eq!(
        solve(&["sin(x) + cos(2*x) == 1", "x"]),
        "[       0]; [    pi/6]; [(5*pi)/6]"
    );
}

#[test]
fn doc_return_conditions_sin() {
    // doc: solx = pi*k, parameters = k, conditions = in(k, 'integer')
    let (s, p, c) = rc(&["sin(x) == 0", "x"]);
    assert_eq!(s, "pi*k");
    assert_eq!(p, "k");
    assert_eq!(c, "in(k, 'integer')");
}

#[test]
fn doc_empty_solution_prints_0_by_1() {
    let v = call("solve", &["1/x == 0"], 1).unwrap();
    let Arg::Sym(s) = &v[0] else { panic!() };
    assert_eq!(s.dims, vec![0, 1]);
    assert_eq!(show(&v[0]), "Empty sym: 0-by-1");
}

// ---- polynomials

#[test]
fn linear() {
    assert_eq!(solve(&["2*x + 3 == 7"]), "2");
}

#[test]
fn expression_means_equal_zero() {
    // SymPy solve(x**2 - 5*x + 6) = [2, 3]
    assert_eq!(solve(&["x^2 - 5*x + 6"]), "[2]; [3]");
}

#[test]
fn quartic_rational_roots_sorted() {
    assert_eq!(solve(&["x^4 - 5*x^2 + 4 == 0"]), "[-2]; [-1]; [ 1]; [ 2]");
}

#[test]
fn repeated_root_once() {
    // SymPy solveset((x-1)**2*(x+2)) = {-2, 1}
    assert_eq!(solve(&["(x - 1)^2*(x + 2) == 0"]), "[-2]; [ 1]");
}

#[test]
fn complex_pair() {
    assert_eq!(solve(&["x^2 + 2*x + 5 == 0"]), "[-1 - 2i]; [-1 + 2i]");
}

#[test]
fn unit_roots_real_first() {
    assert_eq!(solve(&["x^4 == 1"]), "[ -1]; [  1]; [-1i]; [ 1i]");
}

#[test]
fn cube_roots_of_8() {
    // SymPy roots(x**3 - 8): 2, -1 - sqrt(3)*I, -1 + sqrt(3)*I
    assert_eq!(
        solve(&["x^3 == 8"]),
        "[               2]; [- 3^(1/2)*1i - 1]; [  3^(1/2)*1i - 1]"
    );
}

#[test]
fn surd_roots() {
    assert_eq!(solve(&["x^2 - 2 == 0"]), "[-2^(1/2)]; [ 2^(1/2)]");
    assert_eq!(
        solve(&["x^2 + x - 1 == 0"]),
        "[-(5^(1/2) + 1)/2]; [ (5^(1/2) - 1)/2]"
    );
}

#[test]
fn cubic_default_gives_root_objects() {
    assert_eq!(
        solve(&["x^3 - 2*x - 5 == 0"]),
        "[root(z^3 - 2*z - 5, z, 1)]; [root(z^3 - 2*z - 5, z, 2)]; [root(z^3 - 2*z - 5, z, 3)]"
    );
}

#[test]
fn cubic_max_degree_3_radicals() {
    // SymPy nsolve(x**3 - 2*x - 5, 2) = 2.0945514815423265 (Wallis' cubic); complex pair
    // -1.0472757407711633 +- 1.1359398890889475i (sp.Poly.nroots).
    let v = call("solve", &["x^3 - 2*x - 5 == 0", "x", "'MaxDegree'", "3"], 1).unwrap();
    let mut vals = values(&v[0]);
    assert_eq!(vals.len(), 3);
    vals.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
    let want = [
        (-1.0472757407711633, -1.1359398890889475),
        (2.0945514815423265, 0.0),
        (-1.0472757407711633, 1.1359398890889475),
    ];
    for (g, w) in vals.iter().zip(want) {
        assert!(
            (g.0 - w.0).abs() < 1e-12 && (g.1 - w.1).abs() < 1e-12,
            "{vals:?}"
        );
    }
    assert!(!show(&v[0]).contains("root("));
}

#[test]
fn max_degree_bad_value() {
    let e = err("solve", &["x^3 == 2", "x", "'MaxDegree'", "7"], 1);
    assert!(e.contains("MaxDegree"), "{e}");
}

#[test]
fn quartic_max_degree_4_keeps_root_objects() {
    // MaxDegree 4: Ferrari radicals (SymPy roots_quartic); default MaxDegree 2: root objects.
    let s = solve(&["x^4 + x + 1 == 0", "x", "'MaxDegree'", "4"]);
    assert!(!s.contains("root("), "{s}");
    let s = solve(&["x^4 + x + 1 == 0", "x"]);
    assert_eq!(s.matches("root(z^4 + z + 1, z, ").count(), 4, "{s}");
}

#[test]
fn fix_f20_quartic_radicals() {
    // SymPy nroots(x**4 + x + 1): -0.7271 -+ 0.4300i, 0.7271 -+ 0.9340i
    let mut ctx = Context::default();
    let v = call_in(
        &mut ctx,
        "solve",
        &["x^4 + x + 1 == 0", "x", "'MaxDegree'", "4"],
        1,
    )
    .unwrap();
    assert!(!show(&v[0]).contains("root("), "{}", show(&v[0]));
    let mut vals = values(&v[0]);
    let key = |v: &(f64, f64)| ((v.0 * 1e6).round(), v.1);
    vals.sort_by(|a, b| key(a).partial_cmp(&key(b)).unwrap());
    let want = [
        (-0.727136084491197, -0.430014288329715),
        (-0.727136084491197, 0.430014288329715),
        (0.727136084491197, -0.934099289460529),
        (0.727136084491197, 0.934099289460529),
    ];
    assert_eq!(vals.len(), 4, "{vals:?}");
    for (g, w) in vals.iter().zip(want) {
        assert!(
            (g.0 - w.0).abs() < 1e-9 && (g.1 - w.1).abs() < 1e-9,
            "{vals:?}"
        );
    }
    // biquadratic x^4 + 2 and the (c/a)^2 = d case x^4 + x^3 + 3*x^2 + x + 1
    for p in [
        "x^4 + 2",
        "x^4 + x^3 + 3*x^2 + x + 1",
        "x^4 - 4*x^2 + 2*x + 7",
    ] {
        let v = call("solve", &[p, "x", "'MaxDegree'", "4"], 1).unwrap();
        let s = show(&v[0]);
        assert!(!s.contains("root(") && values(&v[0]).len() == 4, "{p}: {s}");
    }
}

#[test]
fn quintic_root_objects() {
    let s = solve(&["x^5 + x + 3 == 0"]);
    assert!(s.starts_with("[root(z^5 + z + 3, z, 1)]"), "{s}");
    assert_eq!(s.matches("root(").count(), 5);
}

#[test]
fn real_filters_root_objects() {
    // x^5 + x + 3 has one real root (SymPy real_roots: CRootOf(x**5 + x + 3, 0) ~ -1.1330)
    assert_eq!(
        solve(&["x^5 + x + 3 == 0", "x", "'Real'", "true"]),
        "root(z^5 + z + 3, z, 1)"
    );
}

#[test]
fn real_filters_complex() {
    assert_eq!(
        solve(&["x^2 + 1 == 0", "x", "'Real'", "true"]),
        "Empty sym: 0-by-1"
    );
    assert_eq!(solve(&["x^3 == 8", "x", "'Real'", "true"]), "2");
}

#[test]
fn symbolic_binomial() {
    // SymPy roots(x**3 - a, x): a**(1/3) times the cube roots of unity
    let s = solve(&["x^3 == a", "x"]);
    assert!(s.starts_with("[                         a^(1/3)]"), "{s}");
    assert_eq!(s.matches("a^(1/3)").count(), 3, "{s}");
}

#[test]
fn symbolic_square() {
    assert_eq!(solve(&["x^2 - y == 0", "x"]), "[-y^(1/2)]; [ y^(1/2)]");
    assert_eq!(
        solve(&["x^2 + y^2 == 1", "y"]),
        "[-(1 - x^2)^(1/2)]; [ (1 - x^2)^(1/2)]"
    );
}

#[test]
fn symbolic_linear() {
    assert_eq!(solve(&["a*x == b", "x"]), "b/a");
    assert_eq!(solve(&["a*x + b == c*x", "x"]), "-b/(a - c)");
}

#[test]
fn double_symbolic_root() {
    assert_eq!(solve(&["x^2 - 2*a*x + a^2 == 0", "x"]), "a");
}

#[test]
fn identity_gives_variable() {
    assert_eq!(solve(&["x == x"]), "x");
}

#[test]
fn contradiction_is_empty() {
    assert_eq!(solve(&["x + 1 == x"]), "Empty sym: 0-by-1");
}

// ---- rational equations

#[test]
fn rational_drops_pole() {
    // (x^2 - 1)/(x - 1) = 0: x = 1 zeroes the denominator
    assert_eq!(solve(&["(x^2 - 1)/(x - 1) == 0"]), "-1");
    assert_eq!(solve(&["(x - 2)/(x^2 - 4) == 0"]), "Empty sym: 0-by-1");
}

#[test]
fn rational_simple() {
    assert_eq!(solve(&["1/x == 2"]), "1/2");
    assert_eq!(solve(&["1/x + 1/(x - 1) == 0"]), "1/2");
    assert_eq!(solve(&["x/(x + 1) == 3"]), "-3/2");
}

// ---- inverse-function isolation

#[test]
fn exp_log() {
    assert_eq!(solve(&["exp(x) == 2"]), "log(2)");
    assert_eq!(solve(&["exp(x - 1) == 5"]), "log(5) + 1");
    assert_eq!(solve(&["log(x) == 3"]), "exp(3)");
    assert_eq!(solve(&["log(x + 1) == 2"]), "exp(2) - 1");
}

#[test]
fn exp_zero_has_no_solution() {
    assert_eq!(solve(&["exp(x) == 0"]), "Empty sym: 0-by-1");
}

#[test]
fn exp_quadratic() {
    // SymPy solve(exp(2*x) - 3*exp(x) + 2) = [0, log(2)]
    assert_eq!(
        solve(&["exp(2*x) - 3*exp(x) + 2 == 0"]),
        "[     0]; [log(2)]"
    );
}

#[test]
fn exp_reciprocal() {
    // SymPy solve(exp(x) + exp(-x) - 3) = [log(3/2 - sqrt(5)/2), log(sqrt(5)/2 + 3/2)]
    let v = call("solve", &["exp(x) + exp(-x) == 3"], 1).unwrap();
    let mut vals = values(&v[0]);
    vals.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let w = 0.9624236501192069; // acosh(3/2)
    assert!(
        (vals[0].0 + w).abs() < 1e-12 && (vals[1].0 - w).abs() < 1e-12,
        "{vals:?}"
    );
}

#[test]
fn log_quadratic() {
    assert_eq!(
        solve(&["log(x)^2 - 3*log(x) + 2 == 0"]),
        "[exp(1)]; [exp(2)]"
    );
}

#[test]
fn power_of_constant_base() {
    assert_eq!(solve(&["2^x == 8"]), "3");
    assert_eq!(solve(&["3^x == 5"]), "log(5)/log(3)");
}

#[test]
fn sqrt_branch_check() {
    assert_eq!(solve(&["sqrt(x) == 3"]), "9");
    assert_eq!(solve(&["sqrt(x) == -3"]), "Empty sym: 0-by-1");
}

#[test]
fn ignore_analytic_constraints_keeps_candidate() {
    assert_eq!(
        solve(&["sqrt(x) == -3", "x", "'IgnoreAnalyticConstraints'", "true"]),
        "9"
    );
}

#[test]
fn radical_by_substitution() {
    // SymPy solve(x + sqrt(x) - 2) = [1]
    assert_eq!(solve(&["x + sqrt(x) == 2"]), "1");
    // SymPy solve(sqrt(x + 1) - x + 1) = [3]
    assert_eq!(solve(&["sqrt(x + 1) == x - 1"]), "3");
}

#[test]
fn rational_powers() {
    assert_eq!(solve(&["x^(1/3) == 2"]), "8");
    assert_eq!(solve(&["x^(3/2) == 8"]), "4");
}

#[test]
fn sin_two_principal_values() {
    assert_eq!(solve(&["sin(x) == 1/2"]), "[    pi/6]; [(5*pi)/6]");
    assert_eq!(solve(&["sin(x) == 1"]), "pi/2");
}

#[test]
fn cos_values() {
    assert_eq!(solve(&["cos(x) == 1/2"]), "[ pi/3]; [-pi/3]");
    assert_eq!(solve(&["cos(x) == 0"]), "pi/2");
    assert_eq!(solve(&["cos(x) == -1"]), "pi");
}

#[test]
fn tan_values() {
    assert_eq!(solve(&["tan(x) == 1"]), "pi/4");
    assert_eq!(solve(&["tan(x) == 0"]), "0");
}

#[test]
fn sin_cos_homogeneous() {
    assert_eq!(solve(&["cos(x) == -sin(x)"]), "-pi/4");
    assert_eq!(solve(&["sin(x) == cos(x)"]), "pi/4");
}

#[test]
fn trig_of_multiple() {
    assert_eq!(solve(&["sin(2*x) == 1"]), "pi/4");
}

#[test]
fn trig_polynomial() {
    assert_eq!(
        solve(&["sin(x)^2 == 1/4"]),
        "[   -pi/6]; [(7*pi)/6]; [    pi/6]; [(5*pi)/6]"
    );
    assert_eq!(
        solve(&["2*cos(x)^2 - cos(x) == 1"]),
        "[ (2*pi)/3]; [-(2*pi)/3]; [        0]"
    );
}

#[test]
fn reciprocal_trig() {
    assert_eq!(solve(&["cot(x) == 1"]), "pi/4");
    assert_eq!(solve(&["sec(x) == 2"]), "[ pi/3]; [-pi/3]");
}

#[test]
fn inverse_trig() {
    assert_eq!(solve(&["asin(x) == pi/6"]), "1/2");
    assert_eq!(solve(&["atan(x) == pi/4"]), "1");
    assert_eq!(solve(&["acos(x) == pi/3"]), "1/2");
}

#[test]
fn abs_two_signs() {
    assert_eq!(solve(&["abs(x) == 2"]), "[ 2]; [-2]");
}

#[test]
fn hyperbolic() {
    assert_eq!(solve(&["sinh(x) == 1"]), "asinh(1)");
    assert_eq!(solve(&["cosh(x) == 2"]), "[ acosh(2)]; [-acosh(2)]");
    assert_eq!(solve(&["tanh(x) == 1/2"]), "atanh(1/2)");
}

#[test]
fn symbolic_right_side() {
    assert_eq!(solve(&["exp(x) == a", "x"]), "log(a)");
    assert_eq!(solve(&["log(x) == a", "x"]), "exp(a)");
    assert_eq!(
        solve(&["sin(x) == a", "x"]),
        "[     asin(a)]; [pi - asin(a)]"
    );
}

#[test]
fn lambert_equation_unsupported() {
    let e = err("solve", &["x*exp(x) == 1"], 1);
    assert!(e.contains("Unable to find explicit solution"), "{e}");
}

// ---- ReturnConditions

#[test]
fn rc_polynomial_has_no_parameters() {
    let (s, p, c) = rc(&["x^2 == 4", "x"]);
    assert_eq!(s, "[-2]; [ 2]");
    assert_eq!(p, "Empty sym: 1-by-0");
    assert_eq!(c, "[symtrue]; [symtrue]");
}

#[test]
fn rc_exp_family() {
    let (s, p, c) = rc(&["exp(x) == 2", "x"]);
    assert_eq!(s, "pi*k*2i + log(2)");
    assert_eq!(p, "k");
    assert_eq!(c, "in(k, 'integer')");
}

#[test]
fn rc_cos_two_families() {
    let (s, p, c) = rc(&["cos(x) == 1/2", "x"]);
    assert_eq!(s, "[2*pi*k + pi/3]; [2*pi*k - pi/3]");
    assert_eq!(p, "k");
    assert_eq!(c, "[in(k, 'integer')]; [in(k, 'integer')]");
}

#[test]
fn rc_tan_family() {
    let (s, _, _) = rc(&["tan(x) == 1", "x"]);
    assert_eq!(s, "pi*k + pi/4");
}

#[test]
fn rc_linear_coefficient_condition() {
    let (s, p, c) = rc(&["a*x == 1", "x"]);
    assert_eq!(s, "1/a");
    assert_eq!(p, "Empty sym: 1-by-0");
    assert_eq!(c, "a ~= 0");
}

#[test]
fn rc_parameter_avoids_used_name() {
    let (s, p, _) = rc(&["sin(x) == k", "x"]);
    assert!(s.contains("k1"), "{s}");
    assert_eq!(p, "k1");
}

#[test]
fn nargout_two_without_return_conditions_errors() {
    let e = err("solve", &["x^2 == 4", "x"], 2);
    assert!(e.contains("output"), "{e}");
}

// ---- assumptions

#[test]
fn assume_positive_filters() {
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x > 0"], 0).unwrap();
    let v = call_in(&mut ctx, "solve", &["x^2 == 4", "x"], 1).unwrap();
    assert_eq!(show(&v[0]), "2");
}

#[test]
fn assume_integer_filters() {
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x", "'integer'"], 0).unwrap();
    let v = call_in(&mut ctx, "solve", &["(2*x - 1)*(x - 3) == 0", "x"], 1).unwrap();
    assert_eq!(show(&v[0]), "3");
}

#[test]
fn assume_real_filters() {
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x", "'real'"], 0).unwrap();
    let v = call_in(&mut ctx, "solve", &["x^3 == 8", "x"], 1).unwrap();
    assert_eq!(show(&v[0]), "2");
}

#[test]
fn doc_isolate_assumption() {
    // isolate doc: assume(x < 0); isolate(x^4 == 1, x) -> x == -1
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x < 0"], 0).unwrap();
    let v = call_in(&mut ctx, "isolate", &["x^4 == 1", "x"], 1).unwrap();
    assert_eq!(show(&v[0]), "x == -1");
}

// ---- arguments and outputs

#[test]
fn default_variable_by_symvar() {
    assert_eq!(solve(&["a*x + b"]), "-b/a");
    // symvar order: y is closest to x
    assert_eq!(solve(&["y^2 - z"]), "[-z^(1/2)]; [ z^(1/2)]");
}

#[test]
fn struct_output_for_two_variables() {
    let v = call("solve", &["x + y == 1", "[x y]"], 1).unwrap();
    let Arg::Struct(f) = &v[0] else {
        panic!("{:?}", v[0])
    };
    let names: Vec<&str> = f.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["x", "y"]);
    assert_eq!(show(&f[0].1), "1 - y");
    assert_eq!(show(&f[1].1), "y");
}

#[test]
fn separate_outputs_for_two_variables() {
    let v = call("solve", &["x + y == 1", "[x y]"], 2).unwrap();
    assert_eq!(v.len(), 2);
    assert_eq!(show(&v[0]), "1 - y");
    assert_eq!(show(&v[1]), "y");
}

#[test]
fn struct_with_return_conditions() {
    let v = call(
        "solve",
        &["x + y == 1", "[x y]", "'ReturnConditions'", "true"],
        1,
    )
    .unwrap();
    let Arg::Struct(f) = &v[0] else { panic!() };
    let names: Vec<&str> = f.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["x", "y", "parameters", "conditions"]);
}

#[test]
fn struct_argument_is_rejected() {
    let ctx = Context::default();
    let e = funcs::to_sym(&Arg::Struct(vec![]), &ctx).unwrap_err();
    assert_eq!(e.to_string(), "Unable to convert a struct value to sym");
}

#[test]
fn bad_option_name() {
    let e = err("solve", &["x == 1", "x", "'Foo'", "true"], 1);
    assert!(e.contains("Invalid argument 'Foo'"), "{e}");
}

#[test]
fn bad_option_value() {
    let e = err("solve", &["x == 1", "x", "'Real'", "x"], 1);
    assert!(e.contains("true or false"), "{e}");
}

#[test]
fn inequality_not_supported() {
    let e = err("solve", &["x > 1", "x"], 1);
    assert!(e.contains("inequalities"), "{e}");
}

#[test]
fn systems_not_in_this_piece() {
    // s2: systems are solved now (tests/solve_sys.rs); two outputs x = y = 1/2
    let v = call("solve", &["[x + y == 1, x - y == 0]", "[x y]"], 2).unwrap();
    assert_eq!(show(&v[0]), "1/2");
    assert_eq!(show(&v[1]), "1/2");
}

#[test]
fn variable_must_be_symbol() {
    let e = err("solve", &["x == 1", "x + 1"], 1);
    assert!(e.contains("symbolic variables"), "{e}");
}

#[test]
fn cancel_flag_stops() {
    let mut ctx = Context::default();
    let args = args_of(&mut ctx, &["x^2 == 4", "x"]);
    ctx.cancel.store(true, Ordering::SeqCst);
    let r = funcs::call("solve", &args, 1, &mut ctx).unwrap();
    assert_eq!(r.unwrap_err(), SymError::Cancelled);
}

// ---- isolate

#[test]
fn doc_isolate_quadratic() {
    // doc: x == -(b + (b^2 - 4*a*c)^(1/2))/(2*a)
    let v = call("isolate", &["a*x^2 + b*x + c == 0", "x"], 1).unwrap();
    assert_eq!(show(&v[0]), "x == -(b + (b^2 - 4*a*c)^(1/2))/(2*a)");
}

#[test]
fn doc_isolate_function_call() {
    // doc: y(t) == ((-b)^(1/2)*c^(1/2))/a^(1/2) (equal principal root for positive a, b, c)
    let v = call("isolate", &["a*y(t)^2 + b*c == 0", "y(t)"], 1).unwrap();
    assert_eq!(show(&v[0]), "y(t) == (-(b*c)/a)^(1/2)");
}

#[test]
fn doc_isolate_simplest() {
    let v = call("isolate", &["sin(x) == 0", "x"], 1).unwrap();
    assert_eq!(show(&v[0]), "x == 0");
    let v = call("isolate", &["x^4 == 1", "x"], 1).unwrap();
    assert_eq!(show(&v[0]), "x == 1");
}

#[test]
fn isolate_other_forms() {
    let v = call("isolate", &["x + y == 1", "y"], 1).unwrap();
    assert_eq!(show(&v[0]), "y == 1 - x");
    let v = call("isolate", &["log(x) == y", "x"], 1).unwrap();
    assert_eq!(show(&v[0]), "x == exp(y)");
}

#[test]
fn isolate_no_solution_errors() {
    let e = err("isolate", &["exp(x) == 0", "x"], 1);
    assert!(e.contains("Unable to isolate 'x'"), "{e}");
}

#[test]
fn isolate_argument_count() {
    let e = err("isolate", &["x == 1"], 1);
    assert!(e.contains("Not enough"), "{e}");
}

// ---- finverse

#[test]
fn doc_finverse_symfun() {
    // doc: f(x) = 1/tan(x); g = finverse(f) -> g(x) = atan(1/x)
    let mut ctx = Context::default();
    let body = eval_str("1/tan(x)", &mut ctx).unwrap();
    let f = SymFun::new(vec!["x".into()], body).unwrap().into_value();
    let v = funcs::call("finverse", &[Arg::Sym(f)], 1, &mut ctx)
        .unwrap()
        .unwrap();
    let Arg::Sym(g) = &v[0] else { panic!() };
    assert_eq!(array_rows(g).join("; "), "atan(1/x)");
    let fun = SymFun::of(g).expect("symfun result");
    assert_eq!(fun.args.len(), 1);
    assert_eq!(&*fun.args[0], "x");
}

#[test]
fn doc_finverse_two_vars() {
    // doc: finverse(exp(u - 2*v), u) -> 2*v + log(u)
    let v = call("finverse", &["exp(u - 2*v)", "u"], 1).unwrap();
    assert_eq!(show(&v[0]), "2*v + log(u)");
}

#[test]
fn finverse_powers() {
    // doc: no warning when the inverse is not unique; the principal branch is returned
    let mut ctx = Context::default();
    let v = call_in(&mut ctx, "finverse", &["x^2"], 1).unwrap();
    assert_eq!(show(&v[0]), "x^(1/2)");
    assert!(ctx.warnings.is_empty());
    let v = call("finverse", &["x^3"], 1).unwrap();
    assert_eq!(show(&v[0]), "x^(1/3)");
}

#[test]
fn finverse_elementary() {
    assert_eq!(
        show(&call("finverse", &["2*x + 3"], 1).unwrap()[0]),
        "(x - 3)/2"
    );
    assert_eq!(
        show(&call("finverse", &["exp(x)"], 1).unwrap()[0]),
        "log(x)"
    );
    assert_eq!(
        show(&call("finverse", &["log(x)"], 1).unwrap()[0]),
        "exp(x)"
    );
    assert_eq!(
        show(&call("finverse", &["sin(x)"], 1).unwrap()[0]),
        "asin(x)"
    );
    assert_eq!(
        show(&call("finverse", &["sqrt(x - 1)"], 1).unwrap()[0]),
        "x^2 + 1"
    );
}

#[test]
fn finverse_self_inverse() {
    let v = call("finverse", &["(x + 1)/(x - 1)"], 1).unwrap();
    assert_eq!(show(&v[0]), "(x + 1)/(x - 1)");
}

#[test]
fn finverse_unable_warns() {
    let mut ctx = Context::default();
    let v = call_in(&mut ctx, "finverse", &["x*exp(x)"], 1).unwrap();
    assert_eq!(show(&v[0]), "Empty sym: 0-by-0");
    assert_eq!(
        ctx.warnings,
        vec!["Unable to find functional inverse.".to_string()]
    );
}

#[test]
fn finverse_array_elementwise() {
    let v = call("finverse", &["[2*x, exp(x)]"], 1).unwrap();
    assert_eq!(show(&v[0]), "[x/2, log(x)]");
    let Arg::Sym(s) = &v[0] else { panic!() };
    assert_eq!(s.dims, vec![1, 2]);
}

#[test]
fn equation_object_from_eq() {
    // `==` builds a Rel; solve takes it directly
    let mut ctx = Context::default();
    let e = eval_str("x^2 == 9", &mut ctx).unwrap();
    let v = funcs::call("solve", &[Arg::Sym(e)], 1, &mut ctx)
        .unwrap()
        .unwrap();
    assert_eq!(show(&v[0]), "[-3]; [ 3]");
}

#[test]
fn empty_sym_shape() {
    let e = SymArray::empty(0, 1);
    assert_eq!(array_rows(&e).join("; "), "Empty sym: 0-by-1");
}

// ---- s1b fix round (codex review items F5-F30)

fn solve_in(ctx: &mut Context, items: &[&str]) -> String {
    match call_in(ctx, "solve", items, 1) {
        Ok(v) => show(&v[0]),
        Err(e) => format!("error: {e}"),
    }
}

#[test]
fn fix_f24_exponent_overflow_is_unable() {
    // gcd(i64::MIN, -1) and p*l/q used to overflow (panic) before the bound checks.
    let e = err("solve", &["exp(-9223372036854775808*x) + exp(-x) == 3"], 1);
    assert_eq!(e, "Unable to find explicit solution.");
    let e = err("solve", &["x^(9223372036854775807/2) + x^(1/3) == 2"], 1);
    assert_eq!(e, "Unable to find explicit solution.");
}

#[test]
fn fix_f26_cancelled_pole_is_rejected() {
    // SymPy solve((x**2 - 2*x + 1)/(x - 1), x) = []
    assert_eq!(
        solve(&["(x^2 - 2*x + 1)/(x - 1) == 0"]),
        "Empty sym: 0-by-1"
    );
    // SymPy solve((x**2 - 1)/(x - 1) - 2, x) = []
    assert_eq!(solve(&["(x^2 - 1)/(x - 1) == 2"]), "Empty sym: 0-by-1");
}

#[test]
fn fix_f23_tiny_root_kept() {
    // SymPy solve(x**2 + 10**8*x + 1): -50000000 -+ sqrt(2499999999999999); nsolve ~ -1e-8, -1e8
    let mut ctx = Context::default();
    let v = call_in(&mut ctx, "solve", &["x^2 + 100000000*x + 1 == 0"], 1).unwrap();
    let d = Arg::Double {
        re: vec![30.0],
        im: None,
        dims: vec![1, 1],
    };
    let n = funcs::call("vpa", &[v[0].clone(), d], 1, &mut ctx)
        .unwrap()
        .unwrap();
    let vals = values(&n[0]);
    assert_eq!(vals.len(), 2, "{}", show(&v[0]));
    assert!(
        vals.iter().any(|(a, _)| (a + 1.0e8).abs() < 1.0),
        "{vals:?}"
    );
    assert!(
        vals.iter().any(|(a, _)| (a + 1.0e-8).abs() < 1e-20),
        "{vals:?}"
    );
}

#[test]
fn fix_f23_spurious_root_rejected() {
    // SymPy solveset(sqrt(x) + 1/10**12, x) = EmptySet
    assert_eq!(solve(&["sqrt(x) == -1/10^12"]), "Empty sym: 0-by-1");
}

#[test]
fn fix_f28_family_pole_excluded_per_member() {
    // SymPy solveset(sin(x)/x, x) = ImageSet(pi*k) \ {0}
    let (s, p, c) = rc(&["sin(x)/x == 0", "x"]);
    assert_eq!((s.as_str(), p.as_str()), ("pi*k", "k"));
    assert_eq!(c, "in(k, 'integer') & k ~= 0");
    // SymPy solveset(sin(x)/(x - pi), x) = ImageSet(pi*k) \ {pi}
    let (s, _, c) = rc(&["sin(x)/(x - pi) == 0", "x"]);
    assert_eq!(s, "pi*k");
    assert_eq!(c, "in(k, 'integer') & k ~= 1");
}

#[test]
fn fix_f15_inverse_function_ranges() {
    // acosh has Re >= 0, asin has |Re| <= pi/2, atanh(+-1) is infinite: no solutions.
    assert_eq!(solve(&["acosh(x) == -2"]), "Empty sym: 0-by-1");
    assert_eq!(solve(&["asin(x) == 2"]), "Empty sym: 0-by-1");
    assert_eq!(solve(&["acos(x) == -1"]), "Empty sym: 0-by-1");
    assert_eq!(solve(&["tanh(x) == 1"]), "Empty sym: 0-by-1");
    assert_eq!(solve(&["tan(x) == 1i"]), "Empty sym: 0-by-1");
    // in range: unchanged
    assert_eq!(solve(&["asin(x) == 1"]), "sin(1)");
    assert_eq!(solve(&["acosh(x) == 2"]), "cosh(2)");
}

#[test]
fn fix_f18_cot_coth_families() {
    // cot(x) = 0: x = pi/2 + pi*k; coth(x) = 0: x = (pi/2 + pi*k)*1i
    let (s, p, c) = rc(&["cot(x) == 0", "x"]);
    assert_eq!((s.as_str(), p.as_str()), ("pi*k + pi/2", "k"));
    assert_eq!(c, "in(k, 'integer')");
    let (s, p, _) = rc(&["coth(x) == 0", "x"]);
    assert_eq!((s.as_str(), p.as_str()), ("(pi*k + pi/2)*1i", "k"));
}

#[test]
fn fix_f21_rational_power_branches() {
    // x^(5/2) = exp(5/2*log(x)) = 1: x = 1, exp(-+4*pi*1i/5) (SymPy: check by substitution)
    let v = call("solve", &["x^(5/2) == 1"], 1).unwrap();
    let mut vals = values(&v[0]);
    vals.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
    assert_eq!(vals.len(), 3, "{}", show(&v[0]));
    let a = 4.0 * std::f64::consts::PI / 5.0;
    let want = [(a.cos(), -a.sin()), (1.0, 0.0), (a.cos(), a.sin())];
    for (g, w) in vals.iter().zip(want) {
        assert!(
            (g.0 - w.0).abs() < 1e-12 && (g.1 - w.1).abs() < 1e-12,
            "{vals:?}"
        );
    }
}

#[test]
fn fix_f29_one_variable_conditions_struct() {
    // doc: S = solve(eqn, x, 'ReturnConditions', true) is a structure with x, parameters,
    // conditions; two outputs are an error.
    let items = ["sin(x) == 0", "x", "'ReturnConditions'", "true"];
    let v = call("solve", &items, 1).unwrap();
    let Arg::Struct(f) = &v[0] else {
        panic!("not a struct")
    };
    let names: Vec<&str> = f.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["x", "parameters", "conditions"]);
    assert_eq!(show(&f[0].1), "pi*k");
    let e = err("solve", &items, 2);
    assert!(e.contains("Number of output arguments"), "{e}");
}

#[test]
fn fix_f30_relation_assumption_on_root_objects() {
    // x^3 + x + 1: one real root ~ -0.6823 (SymPy nsolve), two complex roots.
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x > 0"], 0).unwrap();
    assert_eq!(
        solve_in(&mut ctx, &["x^3 + x + 1 == 0", "x"]),
        "Empty sym: 0-by-1"
    );
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x < 0"], 0).unwrap();
    assert_eq!(
        solve_in(&mut ctx, &["x^3 + x + 1 == 0", "x"]),
        "root(z^3 + z + 1, z, 1)"
    );
}

#[test]
fn fix_f6_exact_number_properties() {
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x", "'integer'"], 0).unwrap();
    assert_eq!(
        solve_in(&mut ctx, &["x == 1/10^12", "x"]),
        "Empty sym: 0-by-1"
    );
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x", "'real'"], 0).unwrap();
    assert_eq!(
        solve_in(&mut ctx, &["x == 1 + 1i/10^14", "x"]),
        "Empty sym: 0-by-1"
    );
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x", "'positive'"], 0).unwrap();
    assert_eq!(
        solve_in(&mut ctx, &["x == -1/10^14", "x"]),
        "Empty sym: 0-by-1"
    );
    assert_eq!(
        solve(&["x == 1 + 1i/10^14", "x", "'Real'", "true"]),
        "Empty sym: 0-by-1"
    );
}

#[test]
fn fix_f8_root_objects_use_z() {
    // doc (root): root(p, z, k) in a fresh variable z
    let s = solve(&["x^3 + x + 1 == 0"]);
    assert!(s.starts_with("[root(z^3 + z + 1, z, 1)]"), "{s}");
    let mut ctx = Context::default();
    let v = call_in(&mut ctx, "solve", &["x^3 + x + 1", "x"], 1).unwrap();
    let a = funcs::call(
        "subs",
        &[v[0].clone(), sym(&mut ctx, "x"), sym(&mut ctx, "2")],
        1,
        &mut ctx,
    )
    .unwrap()
    .unwrap();
    assert_eq!(show(&a[0]), show(&v[0]));
    // z taken: z1
    let s = solve(&["x^3 + z*x + 1 == 0", "x"]);
    assert!(s.starts_with("[root(z1^3 + z*z1 + 1, z1, 1)]"), "{s}");
}

#[test]
fn fix_f19_ignore_properties() {
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x > 0"], 0).unwrap();
    let s = solve_in(&mut ctx, &["x^2 == 4", "x", "'IgnoreProperties'", "true"]);
    assert_eq!(s, "[-2]; [ 2]");
    assert_eq!(
        solve_in(&mut ctx, &["x^2 == 4", "x", "'IgnoreProperties'", "false"]),
        "2"
    );
}

#[test]
fn fix_f5_non_polynomial_lists_are_distinct() {
    // SymPy solveset: exp(x) = 2 -> {log(2) + 2*pi*k*1i}; principal: log(2), one value.
    assert_eq!(solve(&["exp(x) == 2"]), "log(2)");
    // sin(x) = 1/2: pi/6, 5*pi/6 (no duplicate pi/6)
    assert_eq!(solve(&["sin(x) == 1/2"]), "[    pi/6]; [(5*pi)/6]");
}

#[test]
fn fix_f10_isolate_product_inside_power() {
    // doc: isolate(a*y(t)^2 + b*c == 0, a*y(t)) -> a*y(t) == (-a*b*c)^(1/2)
    let v = call("isolate", &["a*y(t)^2 + b*c == 0", "a*y(t)"], 1).unwrap();
    assert_eq!(show(&v[0]), "a*y(t) == (-a*b*c)^(1/2)");
}

#[test]
fn f1_m1_root_zero_converges() {
    // SymPy CRootOf(x*(x**7 + x + 1), 0) = -0.796544354128..., CRootOf(..., 1) = 0
    let mut ctx = Context::default();
    let r1 = call_in(&mut ctx, "root", &["x*(x^7 + x + 1)", "x", "1"], 1).unwrap();
    let v1 = funcs::call("vpa", &[r1[0].clone(), Arg::scalar_f64(10.0)], 1, &mut ctx)
        .unwrap()
        .unwrap();
    assert_eq!(show(&v1[0]), "-0.7965443541");
    let r2 = call_in(&mut ctx, "root", &["x*(x^7 + x + 1)", "x", "2"], 1).unwrap();
    let v2 = funcs::call("vpa", &[r2[0].clone(), Arg::scalar_f64(10.0)], 1, &mut ctx)
        .unwrap()
        .unwrap();
    assert_eq!(show(&v2[0]), "0.0");
}

#[test]
fn f1_m4_neg_one_power_principal() {
    // Principal solution: (-1)^0 = 1, (-1)^1 = -1 (log(v)/log(-1))
    assert_eq!(solve(&["(-1)^x == 1", "x"]), "0");
    assert_eq!(solve(&["(-1)^x == -1", "x"]), "1");
}

#[test]
fn f1_m2_vpa_root_digits_limit() {
    let t0 = std::time::Instant::now();
    let mut ctx = Context::default();
    let r = call_in(&mut ctx, "root", &["x^2 - 2", "x", "1"], 1).unwrap();
    let err = funcs::call(
        "vpa",
        &[r[0].clone(), Arg::scalar_f64(500_000.0)],
        1,
        &mut ctx,
    )
    .unwrap();
    assert!(err.is_err(), "expected digit limit error, got {err:?}");
    assert!(t0.elapsed().as_secs_f64() < 1.0);
}

#[test]
fn f1_m3_high_degree_fast_bounds() {
    let t0 = std::time::Instant::now();
    let mut ctx = Context::default();
    let err = call_in(&mut ctx, "vpasolve", &["x^800 + x + 1 == 0", "x"], 1);
    assert!(err.is_err(), "expected degree limit error, got {err:?}");
    // (x + 1)^5000 == 0 resolves trivially without expanding; + 1 errors fast
    assert_eq!(solve(&["(x + 1)^5000 == 0", "x"]), "-1");
    let err2 = call_in(&mut ctx, "solve", &["(x + 1)^5000 + x == 0", "x"], 1);
    assert!(err2.is_err(), "expected degree limit error, got {err2:?}");
    assert!(t0.elapsed().as_secs_f64() < 1.0);
}

#[test]
fn f1_m7_return_conditions_real_and_assume() {
    let (s, _, _) = rc(&["exp(x) == -1", "x", "'Real'", "true"]);
    assert_eq!(s, "Empty sym: 0-by-1");
    let mut ctx = Context::default();
    call_in(&mut ctx, "assume", &["x", "'real'"], 0).unwrap();
    let v = call_in(
        &mut ctx,
        "solve",
        &["exp(x) == -1", "x", "'ReturnConditions'", "true"],
        3,
    )
    .unwrap();
    assert_eq!(show(&v[0]), "Empty sym: 0-by-1");
    // exp(x) == 2 with Real and ReturnConditions: unique real solution log(2), no free param
    let (s2, p2, _) = rc(&["exp(x) == 2", "x", "'Real'", "true"]);
    assert_eq!(s2, "log(2)");
    assert_eq!(p2, "Empty sym: 1-by-0");
}

#[test]
fn f1_n24_return_conditions_poles_abs_cosh() {
    // Identity with removable singularity excludes the pole.
    let (s, _, c) = rc(&["(x^2 - 1)/(x - 1) == x + 1", "x"]);
    assert_eq!(s, "x");
    assert_eq!(c, "x ~= 1");
    // abs(x) == a carries a >= 0 under ReturnConditions.
    let (s, _, c) = rc(&["abs(x) == a", "x"]);
    assert_eq!(s, "[ a]; [-a]");
    assert_eq!(c, "[a >= 0]; [a >= 0]");
    // cosh(x) == -1 and cosh(x) == 1 produce one periodic family, not two equivalent ones.
    let (s, p, c) = rc(&["cosh(x) == -1", "x"]);
    assert!(!s.contains(';'), "expected single family, got {s}");
    assert_eq!(p, "k");
    assert_eq!(c, "in(k, 'integer')");
    let (s1, p1, c1) = rc(&["cosh(x) == 1", "x"]);
    assert!(!s1.contains(';'), "expected single family, got {s1}");
    assert_eq!(p1, "k");
    assert_eq!(c1, "in(k, 'integer')");
}
