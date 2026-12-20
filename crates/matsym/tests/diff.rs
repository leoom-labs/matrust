//! d1 diff and vector calculus (crates/matsym/src/diff.rs). Printed shapes from the MathWorks doc
//! pages (diff, jacobian, hessian, gradient, curl, divergence, laplacian, heaviside, dirac); the
//! remaining values are SymPy-checked in tests/cases/diff.tsv. Functions SymPy cannot check there
//! (piecewise constant, real/imag/conj, nthroot, angle) are checked here by central differences at
//! real points.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use matsym::convert::{self, Flag};
use matsym::funcs::{self, Arg};
use matsym::symfun::SymFun;
use matsym::*;

fn ctx() -> Context {
    Context::default()
}

fn sa(text: &str) -> SymArray {
    eval_str(text, &mut ctx()).unwrap_or_else(|e| panic!("{text}: {e}"))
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

fn s(text: &str) -> Arg {
    Arg::Sym(sa(text))
}

fn one(out: Result<Vec<Arg>, SymError>) -> SymArray {
    match out.unwrap().remove(0) {
        Arg::Sym(s) => s,
        other => panic!("not sym: {other:?}"),
    }
}

/// Real value of `text` with the variables replaced by the given doubles.
fn value_at(e: &Expr, pts: &[(&str, f64)]) -> f64 {
    let lim = Limits::default();
    let pairs: Vec<(Expr, Expr)> = pts
        .iter()
        .map(|(n, v)| (Expr::sym(n), convert::from_f64(*v, Flag::F, &lim).unwrap()))
        .collect();
    let r = matsym::subs::subs_map(e, &pairs).unwrap();
    // Re-parse so functions kept as calls (atan2, nthroot) evaluate on the numbers.
    let text = to_matlab(&r);
    let r = eval_str(&text, &mut ctx()).unwrap().data[0].clone();
    let (re, im) = convert::to_complex(&r, &lim).unwrap_or_else(|e| panic!("{text}: {e}"));
    assert!(im.abs() < 1e-12, "complex value {re} + {im}i");
    re
}

/// diff(f, x) at real points against a central difference of f.
fn fd_check(f: &str, x: &str, pts: &[f64]) {
    let fe = sa(f).data[0].clone();
    let de = sa(&format!("diff({f}, {x})")).data[0].clone();
    for &p in pts {
        let h = 1e-6;
        let fd = (value_at(&fe, &[(x, p + h)]) - value_at(&fe, &[(x, p - h)])) / (2.0 * h);
        let dv = value_at(&de, &[(x, p)]);
        assert!(
            (fd - dv).abs() <= 1e-6 * (1.0 + dv.abs()),
            "{f} at {p}: diff {dv} vs central difference {fd}"
        );
    }
}

macro_rules! shape {
    ($($name:ident: $input:expr => $want:expr;)*) => {
        $(
            #[test]
            fn $name() {
                assert_eq!(rows($input), $want, "{}", $input);
            }
        )*
    };
}

// ---- diff doc page examples (exact printed shape)
shape! {
    doc_sin_squared: "diff(sin(x)^2)" => "2*cos(x)*sin(x)";
    doc_sin_5x: "diff(sin(5*x))" => "5*cos(5*x)";
    doc_exp_cos: "diff(exp(x)*cos(x))" => "cos(x)*exp(x) - exp(x)*sin(x)";
    doc_exp_cos_second: "diff(exp(x)*cos(x), 2)" => "-2*exp(x)*sin(x)";
    doc_default_var_closest_to_x: "diff(sin(x*t^2))" => "t^2*cos(t^2*x)";
    doc_explicit_var: "diff(sin(x*t^2), t)" => "2*t*x*cos(t^2*x)";
    doc_sixth_derivative: "diff(t^6, 6)" => "720";
    doc_fourth_derivative: "diff(t^6, 4)" => "360*t^2";
    doc_var_then_order: "diff(x*cos(x*y), y, 2)" => "-x^3*cos(x*y)";
    doc_mixed_zero: "diff(sin(x)^2 + cos(y)^2, y, x)" => "0";
    doc_matrix: "diff([cos(a*x), sin(a*x); -sin(a*x), cos(a*x)])"
        => "[-a*sin(a*x), a*cos(a*x)]; [-a*cos(a*x), -a*sin(a*x)]";
    doc_sqrt: "diff(sqrt(x))" => "1/(2*x^(1/2))";
    doc_tan: "diff(tan(x))" => "tan(x)^2 + 1";
    doc_heaviside: "diff(heaviside(x))" => "dirac(x)";
    doc_dirac: "diff(dirac(x))" => "dirac(1, x)";
    doc_abs: "diff(abs(x))" => "sign(x)";
}

// ---- vector calculus doc pages
shape! {
    jacobian_doc_vector: "jacobian([x*y*z, y^2, x + z], [x, y, z])"
        => "[y*z, x*z, x*y]; [0, 2*y, 0]; [1, 0, 1]";
    jacobian_doc_scalar_row: "jacobian(x + z, [x, y, z])" => "[1, 0, 1]";
    jacobian_doc_polar: "jacobian([r*cos(t), r*sin(t)], [r, t])"
        => "[cos(t), -r*sin(t)]; [sin(t), r*cos(t)]";
    jacobian_column_vars: "jacobian([x; y], [x; y])" => "[1, 0]; [0, 1]";
    jacobian_default_symvar: "jacobian([x*y, x + y])" => "[y, x]; [1, 1]";
    hessian_doc: "hessian(x*y + 2*z*x, [x, y, z])" => "[0, 1, 2]; [1, 0, 0]; [2, 0, 0]";
    hessian_default_symvar: "hessian(x^2*y)" => "[2*y, 2*x]; [2*x, 0]";
    hessian_scalar_var: "hessian(x^3, x)" => "6*x";
    gradient_column: "gradient(x^2 + y^2)" => "[2*x]; [2*y]";
    gradient_scalar_var: "gradient(x*y, x)" => "y";
    curl_doc: "curl([x^3*y^2*z, y^3*z^2*x, z^3*x^2*y], [x, y, z])"
        => "[x^2*z^3 - 2*x*y^3*z]; [x^3*y^2 - 2*x*y*z^3]; [y^3*z^2 - 2*x^3*y*z]";
    curl_default_vars: "curl([y*z, -x*z, x*y])" => "[2*x]; [0]; [-2*z]";
    curl_of_gradient_is_zero: "curl(gradient(x^2*y*z + sin(y)*z, [x, y, z]), [x, y, z])"
        => "[0]; [0]; [0]";
    divergence_doc: "divergence([x^2, 2*y, z], [x, y, z])" => "2*x + 3";
    divergence_default_vars: "divergence([x, y, z])" => "3";
    divergence_of_curl_is_zero: "divergence(curl([x*y^2, y*z^3, x^2*z], [x, y, z]), [x, y, z])"
        => "0";
    laplacian_default: "laplacian(x^2 + y^2 + z^2)" => "6";
    laplacian_scalar_var: "laplacian(x^4*y, x)" => "12*x^2*y";
    laplacian_harmonic: "laplacian(x^2 - y^2 + exp(x)*sin(y), [x, y])" => "0";
}

// ---- chain rule shapes (values are SymPy-checked in cases/diff.tsv)
shape! {
    chain_nested: "diff(sin(cos(tan(x))))" => "-cos(cos(tan(x)))*sin(tan(x))*(tan(x)^2 + 1)";
    chain_cot: "diff(cot(x))" => "- cot(x)^2 - 1";
    chain_asin: "diff(asin(x))" => "1/(1 - x^2)^(1/2)";
    chain_acosh: "diff(acosh(x))" => "1/((x - 1)^(1/2)*(x + 1)^(1/2))";
    chain_log2: "diff(log2(x))" => "1/(x*log(2))";
    chain_sign: "diff(sign(x))" => "2*dirac(x)";
    chain_dirac_order: "diff(dirac(2, x))" => "dirac(3, x)";
    chain_dirac_inner: "diff(dirac(x^2))" => "2*x*dirac(1, x^2)";
    chain_heaviside_inner: "diff(heaviside(3*x - 1))" => "3*dirac(3*x - 1)";
    chain_gamma: "diff(gamma(x))" => "gamma(x)*psi(x)";
    chain_factorial: "diff(factorial(x))" => "factorial(x)*psi(x + 1)";
    chain_nthroot: "diff(nthroot(x, 3))" => "1/(3*nthroot(x, 3)^2)";
    chain_atan2: "diff(atan2(y, x), x)" => "-y/(x^2 + y^2)";
    power_symbolic_exponent: "diff(x^n, x)" => "n*x^(n - 1)";
    power_wrt_exponent: "diff(x^n, n)" => "x^n*log(x)";
    power_tower: "diff(x^x)" => "x^x*(log(x) + 1)";
    power_shifted: "diff((x + 1)^5)" => "5*(x + 1)^4";
    third_of_reciprocal: "diff(1/x, 3)" => "-6/x^4";
    order_zero_is_identity: "diff(sin(x), 0)" => "sin(x)";
    fourth_of_sin: "diff(sin(x), 4)" => "sin(x)";
    beyond_degree_is_zero: "diff(x^3, 5)" => "0";
    mixed_order_independent: "diff(x^3*y^2, y, x)" => "6*x^2*y";
    mixed_three_vars: "diff(exp(x*y), x, y, x)" => "x*y^2*exp(x*y) + 2*y*exp(x*y)";
    order_then_var: "diff(x^2*y^3*z, 2, x)" => "2*y^3*z";
    constant_is_zero: "diff(sym(5))" => "0";
    single_other_var: "diff(y)" => "1";
    coefficient_var: "diff(a*x^2 + b*x + c, a)" => "x^2";
    equation_both_sides: "diff(x^2 == y, x)" => "2*x == 0";
    array_elementwise: "diff([x; x^2; x^3], 2)" => "[0]; [2]; [6*x]";
    undefined_function: "diff(f(x), x)" => "diff(f(x), x)";
    undefined_function_second: "diff(f(x), x, 2)" => "diff(f(x), x, x)";
    undefined_function_mixed: "diff(f(x, y), x, y)" => "diff(f(x, y), x, y)";
    undefined_function_other_var: "diff(f(x), y)" => "0";
    undefined_function_chain: "diff(f(x^2))" => "2*x*D(f)(x^2)";
    undefined_function_outer: "diff(sin(f(x)))" => "cos(f(x))*diff(f(x), x)";
}

// ---- corpus shapes (optimtraj Derive, varfem pdedata)
shape! {
    optimtraj_chain_rule: "jacobian([x + l*sin(q); -l*cos(q)], [x; q; dx; dq])*[dx; dq; ddx; ddq]"
        => "[dq*l*cos(q) + dx]; [dq*l*sin(q)]";
    optimtraj_momentum: "jacobian(m2*(dx + l*cos(q)*dq), [q, dq])"
        => "[-dq*l*m2*sin(q), l*m2*cos(q)]";
    optimtraj_gradient_column: "gradient(m1*dx^2/2 + m2*g*l*cos(q), [q; dx])"
        => "[-g*l*m2*sin(q)]; [dx*m1]";
    varfem_poisson_rhs: "-laplacian(sin(pi*x)*sin(pi*y), [x, y])"
        => "2*sin(pi*x)*sin(pi*y)*pi^2";
}

// ---- errors (doc pages: n must be a nonnegative integer; vector arguments of the right kind)
#[test]
fn errors_bad_order() {
    for t in ["diff(x, 1.5)", "diff(x, -1)", "diff(x^2, x, 1i)"] {
        assert_eq!(
            err(t),
            "Number of derivatives must be a nonnegative integer.",
            "{t}"
        );
    }
}

#[test]
fn errors_order_twice_and_vars_with_order() {
    assert_eq!(
        err("diff(x, 2, 3)"),
        "Specify the number of derivatives at most once."
    );
    assert!(err("diff(x*y, x, y, 2)").starts_with("Specify either several variables"));
}

#[test]
fn errors_inequality_and_logic() {
    assert!(err("diff(x < 1)").starts_with("Unable to differentiate an inequality."));
    assert!(err("diff(symtrue)").starts_with("Unable to differentiate a logical expression."));
    assert!(err("diff(x > 1 & x < 2)").starts_with("Unable to differentiate a logical"));
}

#[test]
fn errors_variable_not_scalar_symbol() {
    assert!(err("diff(x, [x, y])").starts_with("Variable must be a scalar symbolic variable."));
    assert!(err("diff(x^2, x + 1)").starts_with("Variable must be a vector of symbolic"));
    let e = call("diff", &[s("x^2"), Arg::Text("x".into())]).unwrap_err();
    assert!(e.to_string().starts_with("Second and later arguments"));
}

#[test]
fn errors_jacobian_shapes() {
    assert_eq!(
        err("jacobian([x, y; y, x], [x, y])"),
        "First argument must be a scalar or a vector."
    );
    assert_eq!(
        err("jacobian(x, [x + 1, y])"),
        "Second argument must be a vector of symbolic variables."
    );
    assert_eq!(
        err("jacobian(x, [x, y; y, x])"),
        "Second argument must be a vector of symbolic variables."
    );
}

#[test]
fn errors_scalar_only_functions() {
    for t in [
        "hessian([x, y], [x, y])",
        "gradient([x, y], [x, y])",
        "laplacian([x, y])",
    ] {
        assert_eq!(err(t), "First argument must be a scalar.", "{t}");
    }
}

#[test]
fn errors_curl_divergence_sizes() {
    assert!(err("curl([x, y], [x, y])").starts_with("Curl is defined only"));
    assert!(err("curl([x, y, z], [x, y])").starts_with("Curl is defined only"));
    assert!(err("curl([x*y, y])").starts_with("Curl is defined only"));
    assert!(err("divergence([x, y], [x, y, z])").starts_with("The vector field and the vector"));
}

#[test]
fn errors_argument_counts() {
    assert_eq!(
        call("diff", &[]).unwrap_err().to_string(),
        "Not enough input arguments."
    );
    for name in [
        "jacobian",
        "hessian",
        "gradient",
        "curl",
        "divergence",
        "laplacian",
    ] {
        let e = call(name, &[s("x"), s("x"), s("x")]).unwrap_err();
        assert_eq!(e.to_string(), "Too many input arguments.", "{name}");
        let e = call(name, &[]).unwrap_err();
        assert_eq!(e.to_string(), "Not enough input arguments.", "{name}");
    }
}

#[test]
fn errors_order_too_large() {
    let e = call("diff", &[s("x"), Arg::scalar_f64(1e6)]).unwrap_err();
    assert!(
        e.to_string()
            .starts_with("Number of derivatives is too large.")
    );
}

#[test]
fn diff_piecewise_basic() {
    assert_eq!(
        rows("diff(piecewise(x > 0, x, 0))"),
        "piecewise(x > 0, 1, x < 0, 0)"
    );
}

#[test]
fn errors_dirac_order_variable() {
    assert!(err("diff(dirac(x, x))").starts_with("Unable to differentiate dirac(n, x)"));
}

// ---- argument classes through funcs::call (the interpreter passes doubles and logicals)
#[test]
fn double_order_argument() {
    let r = one(call("diff", &[s("x^3"), Arg::scalar_f64(2.0)]));
    assert_eq!(array_rows(&r).join("; "), "6*x");
}

#[test]
fn order_before_variable_argument() {
    let r = one(call("diff", &[s("x^3*y^3"), Arg::scalar_f64(2.0), s("y")]));
    assert_eq!(array_rows(&r).join("; "), "6*x^3*y");
}

#[test]
fn logical_order_argument() {
    let r = one(call("diff", &[s("x^3"), Arg::logical(true)]));
    assert_eq!(array_rows(&r).join("; "), "3*x^2");
}

#[test]
fn double_function_argument_is_constant() {
    let r = one(call("diff", &[Arg::scalar_f64(5.0), s("x")]));
    assert_eq!(array_rows(&r).join("; "), "0");
}

#[test]
fn no_variables_defaults_to_x() {
    assert_eq!(rows("diff(sym(pi)*2)"), "0");
    assert_eq!(sa("jacobian([sym(1), sym(2)])").dims, vec![2, 0]);
}

#[test]
fn empty_array_keeps_shape() {
    let r = one(call("diff", &[Arg::Sym(SymArray::empty(0, 0))]));
    assert_eq!(r.dims, vec![0, 0]);
}

#[test]
fn matrix_dims_preserved() {
    let r = sa("diff([x, x^2, x^3; 1, y, x*y])");
    assert_eq!(r.dims, vec![2, 3]);
    assert_eq!(
        rows("diff([x, x^2, x^3; 1, y, x*y])"),
        "[1, 2*x, 3*x^2]; [0, 0, y]"
    );
}

#[test]
fn jacobian_dims() {
    assert_eq!(sa("jacobian([x, y, z], [x, y])").dims, vec![3, 2]);
    assert_eq!(sa("jacobian(x*y, [x; y])").dims, vec![1, 2]);
    assert_eq!(sa("gradient(x*y*z, [x, y, z])").dims, vec![3, 1]);
    assert_eq!(sa("hessian(x*y*z, [x, y, z])").dims, vec![3, 3]);
    assert_eq!(sa("curl([x, y, z], [x, y, z])").dims, vec![3, 1]);
}

#[test]
fn hessian_is_jacobian_of_gradient() {
    let f = "x^3*y + sin(x*z) + y*z^2";
    let h = sa(&format!("hessian({f}, [x, y, z])"));
    let j = sa(&format!("jacobian(gradient({f}, [x, y, z]), [x, y, z])"));
    assert_eq!(h, j);
    let ht = matsym::array::transpose(&h).unwrap();
    assert_eq!(h, ht, "symmetric");
}

#[test]
fn laplacian_is_divergence_of_gradient() {
    let f = "x^2*exp(y)*z + log(x)*y^3";
    assert_eq!(
        sa(&format!("laplacian({f}, [x, y, z])")),
        sa(&format!("divergence(gradient({f}, [x, y, z]), [x, y, z])"))
    );
}

// ---- symbolic functions keep their arguments (diff doc: df(x) = 2*x*cos(x^2))
#[test]
fn symfun_result_is_symfun() {
    let body = sa("sin(x^2)");
    let f = SymFun::new(vec![Arc::from("x")], body)
        .unwrap()
        .into_value();
    let r = one(call("diff", &[Arg::Sym(f)]));
    let sf = SymFun::of(&r).expect("symfun");
    assert_eq!(sf.args, vec![Arc::<str>::from("x")]);
    assert_eq!(array_rows(&r).join("; "), "2*x*cos(x^2)");
}

#[test]
fn symfun_default_var_is_first_argument() {
    // f(y, x) = x*y^2: the default variable is the first argument y, not the x closest to x.
    let f = SymFun::new(vec![Arc::from("y"), Arc::from("x")], sa("x*y^2"))
        .unwrap()
        .into_value();
    let r = one(call("diff", &[Arg::Sym(f)]));
    assert_eq!(array_rows(&r).join("; "), "2*x*y");
}

// ---- assumptions reach the chain rule (abs -> sign of a positive variable is 1)
#[test]
fn assumption_positive_abs() {
    let mut c = ctx();
    funcs::call("assume", &[s("x > 0")], 0, &mut c)
        .unwrap()
        .unwrap();
    let r = funcs::call("diff", &[s("abs(x)")], 1, &mut c)
        .unwrap()
        .unwrap();
    assert_eq!(r[0], Arg::Sym(SymArray::scalar(Expr::int(1))));
}

// ---- functions SymPy cannot check in the cases file: central differences at real points
#[test]
fn fd_piecewise_constant() {
    for f in ["floor(x)", "ceil(x)", "round(x)", "fix(x)"] {
        assert_eq!(rows(&format!("diff({f})")), "0", "{f}");
        fd_check(f, "x", &[0.3, 1.7, -2.4]);
    }
}

#[test]
fn fd_mod_rem() {
    fd_check("mod(x^2, 3)", "x", &[0.5, 1.3, 2.1]);
    fd_check("rem(x^2, 3)", "x", &[0.5, 1.3, 2.1]);
    fd_check("mod(7, x)", "x", &[2.3, 3.4]);
    fd_check("rem(x^3, x + 2)", "x", &[1.5, 2.7]);
}

#[test]
fn fd_real_imag_conj() {
    fd_check("real(x^2 + 3*x)", "x", &[0.4, 1.9]);
    fd_check("conj(sin(x))", "x", &[0.4, 1.9]);
    let r = sa("diff(imag(x^2))").data[0].clone();
    assert_eq!(value_at(&r, &[("x", 1.3)]), 0.0);
}

#[test]
fn fd_nthroot_angle() {
    fd_check("nthroot(x, 3)", "x", &[0.7, 2.5, -1.8]);
    fd_check("nthroot(x^2 + 1, 5)", "x", &[0.7, -1.2]);
    let r = sa("diff(angle(x))").data[0].clone();
    assert_eq!(value_at(&r, &[("x", 1.3)]), 0.0);
}

#[test]
fn fd_corpus_shapes() {
    // varfem Poissondatavar u(x, y) at y = 3/4; optimtraj pendulum energy in q.
    fd_check(
        "sin(2*x + 1/2)*cos(3/4 + 3/10) + log2(3 + x*3/4)",
        "x",
        &[0.2, 0.9, 1.6],
    );
    fd_check(
        "((1 + 2*cos(q))^2 + (2*sin(q))^2)/2 - 9*2*cos(q)",
        "q",
        &[0.2, 0.9],
    );
}

#[test]
fn fd_sinc_atan2() {
    // sinc of a non-integer stays a call; compare with the derivative of its definition.
    let a = sa("diff(sinc(x))").data[0].clone();
    let b = sa("diff(sin(pi*x)/(pi*x))").data[0].clone();
    for p in [0.3, 1.4, -2.2] {
        let (va, vb) = (value_at(&a, &[("x", p)]), value_at(&b, &[("x", p)]));
        assert!((va - vb).abs() <= 1e-12 * (1.0 + vb.abs()), "{va} vs {vb}");
    }
    // atan2(y, x) = atan(y/x) for x > 0 (atan2 of rationals stays a call).
    let a = sa("diff(atan2(x^2, x + 3))").data[0].clone();
    let b = sa("diff(atan(x^2/(x + 3)))").data[0].clone();
    for p in [0.3, 1.4] {
        let (va, vb) = (value_at(&a, &[("x", p)]), value_at(&b, &[("x", p)]));
        assert!((va - vb).abs() <= 1e-12 * (1.0 + vb.abs()), "{va} vs {vb}");
    }
}

// ---- limits and cancellation
#[test]
fn deep_expression_is_an_error_not_a_crash() {
    let mut e = Expr::sym("x");
    for _ in 0..400 {
        e = Expr::func(Func::Sin, vec![e]);
    }
    let r = call("diff", &[Arg::Sym(SymArray::scalar(e))]);
    assert!(matches!(r, Err(SymError::TooDeep { .. })), "{r:?}");
}

#[test]
fn high_order_stops_at_zero() {
    let r = one(call("diff", &[s("x^3"), Arg::scalar_f64(100000.0)]));
    assert_eq!(array_rows(&r).join("; "), "0");
}

#[test]
fn cancel_flag_stops_diff() {
    let mut c = ctx();
    c.cancel.store(true, Ordering::Relaxed);
    let r = funcs::call("diff", &[s("sin(x)")], 1, &mut c).unwrap();
    assert_eq!(r.unwrap_err(), SymError::Cancelled);
}

#[test]
fn node_limit_is_reported() {
    let mut c = ctx();
    c.limits.max_nodes = 40;
    let r = funcs::call(
        "diff",
        &[s("exp(x)*sin(x)*cos(x)*tan(x)*log(x)")],
        1,
        &mut c,
    )
    .unwrap();
    assert!(matches!(r, Err(SymError::TooManyNodes { .. })), "{r:?}");
}

// ---- fix round 1 (review rev1)

fn dbl(v: f64) -> Arg {
    Arg::Double {
        re: vec![v],
        im: None,
        dims: vec![1, 1],
    }
}

/// Item 1: `syms f(x); d = diff(f, x); d(2)` is D(f)(2), not 0; a symbolic point keeps f.
#[test]
fn dfix_undefined_derivative_at_point() {
    let f = SymFun::new(vec![Arc::from("x")], sa("f(x)"))
        .unwrap()
        .into_value();
    let d = one(call("diff", &[Arg::Sym(f), s("x")]));
    let sf = SymFun::of(&d).expect("symfun");
    let at2 = sf.call(&[dbl(2.0)], &mut ctx()).unwrap();
    assert_eq!(array_rows(&at2).join("; "), "D(f)(2)");
    let aty = sf.call(&[s("y")], &mut ctx()).unwrap();
    assert_eq!(array_rows(&aty).join("; "), "diff(f(y), y)");
    let att = sf.call(&[s("t^2")], &mut ctx()).unwrap();
    assert_eq!(array_rows(&att).join("; "), "D(f)(t^2)");
    // subs form, second derivative, and a partial of a two-argument f
    assert_eq!(rows("subs(diff(f(x), x), x, 2)"), "D(f)(2)");
    assert_eq!(rows("subs(diff(f(x), x, 2), x, 3)"), "D(D(f))(3)");
    assert_eq!(rows("subs(diff(f(x, y), x), x, 2)"), "D([1], f)(2, y)");
    assert_eq!(
        rows("subs(diff(f(x, y), x, y), [x, y], [2, 3])"),
        "D([1, 2], f)(2, 3)"
    );
    // a double count is still a count: the second derivative of the constant f(2) is 0
    let r = one(call("diff", &[s("f(2)"), dbl(2.0)]));
    assert_eq!(array_rows(&r).join("; "), "0");
}

/// Item 2: curl/divergence without X use all of symvar(V), alphabetical.
#[test]
fn dfix_field_default_vars_all_symvar() {
    assert_eq!(rows("divergence([a, x])"), "2");
    assert_eq!(rows("curl([b, c, a])"), "[-1]; [-1]; [-1]");
    assert_eq!(rows("divergence([a*x, x*y, y])"), "x + y + 1");
    assert!(err("divergence([a*x, x*y])").starts_with("The vector field and the vector"));
}

/// Item 3: mixed partials of an undefined function commute.
#[test]
fn dfix_mixed_partials_commute() {
    assert_eq!(
        rows("diff(diff(f(x, y), y), x)"),
        rows("diff(diff(f(x, y), x), y)")
    );
    assert_eq!(rows("diff(f(x, y), y, x)"), "diff(f(x, y), x, y)");
    assert_eq!(
        rows("curl(gradient(f(x, y, z), [x, y, z]), [x, y, z])"),
        "[0]; [0]; [0]"
    );
    assert_eq!(
        rows("hessian(f(x, y), [x, y])"),
        rows("transpose(hessian(f(x, y), [x, y]))")
    );
}

/// Item 4: jacobian/hessian sizes are checked before anything is reserved.
#[test]
fn dfix_result_size_checked() {
    use matsym::diff::checked_elems;
    assert_eq!(checked_elems(3, 4).unwrap(), 12);
    assert!(checked_elems(usize::MAX / 2, 3).is_err());
    assert!(checked_elems(10_001, 10_001).is_err());
    let names: Vec<String> = (0..10_001).map(|k| format!("v{k}")).collect();
    let v = format!("[{}]", names.join(", "));
    let e = funcs::call("hessian", &[s("v0"), s(&v)], 1, &mut ctx())
        .unwrap()
        .unwrap_err();
    assert!(e.to_string().contains("maximum size"), "{e}");
    let e = funcs::call("jacobian", &[s(&v), s(&v)], 1, &mut ctx())
        .unwrap()
        .unwrap_err();
    assert!(e.to_string().contains("maximum size"), "{e}");
}
