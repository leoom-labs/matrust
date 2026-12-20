//! Stage 4 t3 tests: `laplace` and `ilaplace` (minimum 60 tests prefixed `sym4_t3_`).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use matsym::funcs::{self, Arg};
use matsym::symfun::SymFun;
use matsym::{Context, Expr, array_rows, eval_str};

fn eval(src: &str) -> String {
    let mut ctx = Context::default();
    let a = eval_str(src, &mut ctx).unwrap_or_else(|e| panic!("{src}: {e}"));
    array_rows(&a).join("; ")
}

fn eval_ctx(src: &str, ctx: &mut Context) -> String {
    let a = eval_str(src, ctx).unwrap_or_else(|e| panic!("{src}: {e}"));
    array_rows(&a).join("; ")
}

fn eval_expr(src: &str, ctx: &mut Context) -> Expr {
    let a = eval_str(src, ctx).unwrap_or_else(|e| panic!("{src}: {e}"));
    assert!(a.is_scalar(), "expected scalar for {src}");
    a.data[0].clone()
}

fn err(src: &str) -> String {
    let mut ctx = Context::default();
    eval_str(src, &mut ctx)
        .expect_err(&format!("expected error for: {src}"))
        .to_string()
}

fn assume_cond(cond: &str, also: bool, ctx: &mut Context) {
    let e = eval_str(cond, ctx).unwrap_or_else(|e| panic!("{cond}: {e}"));
    matsym::assume::assume(&e.data[0], also, ctx).unwrap_or_else(|e| panic!("{cond}: {e}"));
}

fn assume_ty(var: &str, ty: &str, also: bool, ctx: &mut Context) {
    matsym::assume::assume_type(&Expr::sym(var), ty, also, ctx)
        .unwrap_or_else(|e| panic!("assume({var}, {ty}): {e}"));
}

/// True if `e` contains any non-real numeric literal (e.g. `1i`, `2 + 3i`).
fn has_imag_unit(e: &Expr) -> bool {
    let mut stack = vec![e];
    while let Some(cur) = stack.pop() {
        if let matsym::Node::Num(n) = cur.node()
            && !n.is_real()
        {
            return true;
        }
        stack.extend(cur.node().children());
    }
    false
}

fn assert_real_form(src: &str) {
    let mut ctx = Context::default();
    let e = eval_expr(src, &mut ctx);
    assert!(
        !has_imag_unit(&e),
        "expected real form without imaginary unit for {src}, got: {}",
        matsym::to_matlab(&e)
    );
}

/// Assert two expressions are algebraically equivalent via `simplify(a - b) == 0`
/// (with optional positive assumptions for symbols like `a, w, s, t`).
fn assert_equiv_ctx(lhs: &str, rhs: &str, ctx: &mut Context) {
    let a = eval_expr(lhs, ctx);
    let b = eval_expr(rhs, ctx);
    let diff = matsym::try_sub(&a, &b, &ctx.limits).unwrap();
    let simp =
        matsym::simplify::simplify_expr(&diff, &matsym::simplify::SimplifyOpts::default(), ctx)
            .unwrap();
    if simp.is_zero() {
        return;
    }
    let sf = matsym::poly::simplify_fraction(&simp, true, ctx).unwrap();
    assert!(
        sf.is_zero(),
        "expected equivalent:\n  lhs ({lhs}) = {}\n  rhs ({rhs}) = {}\n  diff = {}",
        matsym::to_matlab(&a),
        matsym::to_matlab(&b),
        matsym::to_matlab(&sf),
    );
}

fn assert_equiv(lhs: &str, rhs: &str) {
    let mut ctx = Context::default();
    assert_equiv_ctx(lhs, rhs, &mut ctx);
}

/// Assert numerical agreement at several positive sample points for all free variables.
fn assert_num_equiv(lhs: &str, rhs: &str, vars: &[&str]) {
    let mut ctx = Context::default();
    let a = eval_expr(lhs, &mut ctx);
    let b = eval_expr(rhs, &mut ctx);
    let samples: [[f64; 4]; 3] = [
        [0.7, 1.3, 2.1, 0.9],
        [1.5, 0.8, 3.2, 1.7],
        [2.3, 1.9, 1.1, 2.5],
    ];
    for pt in &samples {
        let pairs: Vec<(Expr, Expr)> = vars
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let r = matsym::convert::exact_rational(pt[i % 4]).unwrap();
                (Expr::sym(v), Expr::num(matsym::Number::real(r)))
            })
            .collect();
        let va = matsym::subs::subs_map_ctx(&a, &pairs, &mut ctx).unwrap();
        let vb = matsym::subs::subs_map_ctx(&b, &pairs, &mut ctx).unwrap();
        let (ar, ai) = matsym::convert::to_complex(&va, &ctx.limits)
            .unwrap_or_else(|e| panic!("eval lhs {lhs} -> {}: {e}", matsym::to_matlab(&va)));
        let (br, bi) = matsym::convert::to_complex(&vb, &ctx.limits)
            .unwrap_or_else(|e| panic!("eval rhs {rhs} -> {}: {e}", matsym::to_matlab(&vb)));
        let diff = (ar - br).hypot(ai - bi);
        let scale = 1.0 + br.hypot(bi);
        assert!(
            diff <= 1e-11 * scale,
            "numeric mismatch at {pt:?}:\n  lhs ({lhs}) = {} -> ({ar}, {ai})\n  rhs ({rhs}) = {} -> ({br}, {bi})",
            matsym::to_matlab(&a),
            matsym::to_matlab(&b),
        );
    }
}

// ============================================================================
// 1. Forward Laplace: constants, powers, exponentials, linearity
// ============================================================================

#[test]
fn sym4_t3_laplace_constants_and_zero() {
    assert_eq!(eval("laplace(0)"), "0");
    assert_eq!(eval("laplace(1)"), "1/s");
    assert_eq!(eval("laplace(5)"), "5/s");
    assert_eq!(eval("laplace(-3/4)"), "-3/(4*s)");
    assert_eq!(eval("laplace(a, t, s)"), "a/s");
    assert_eq!(eval("laplace(pi, t, s)"), "pi/s");
}

#[test]
fn sym4_t3_laplace_integer_powers() {
    assert_eq!(eval("laplace(t)"), "1/s^2");
    assert_eq!(eval("laplace(t^2)"), "2/s^3");
    assert_eq!(eval("laplace(t^3)"), "6/s^4");
    assert_eq!(eval("laplace(t^5)"), "120/s^6");
    assert_equiv("laplace((t + 1)^2)", "2/s^3 + 2/s^2 + 1/s");
    assert_equiv("laplace((t - 2)^3)", "6/s^4 - 12/s^3 + 12/s^2 - 8/s");
}

#[test]
fn sym4_t3_laplace_general_and_fractional_powers() {
    assert_equiv("laplace(1/sqrt(t))", "pi^(1/2)/s^(1/2)");
    assert_equiv("laplace(sqrt(t))", "pi^(1/2)/(2*s^(3/2))");
    assert_equiv("laplace(t^(3/2))", "(3*pi^(1/2))/(4*s^(5/2))");
    assert_equiv("laplace(t^a, t, s)", "gamma(a + 1)/s^(a + 1)");
    // Negative integer powers diverge -> stay unevaluated
    assert_eq!(eval("laplace(1/t, t, s)"), "laplace(1/t, t, s)");
    assert_eq!(eval("laplace(1/t^2, t, s)"), "laplace(1/t^2, t, s)");
}

#[test]
fn sym4_t3_laplace_exponentials() {
    assert_equiv("laplace(exp(t))", "1/(s - 1)");
    assert_equiv("laplace(exp(-a*t))", "1/(s + a)");
    assert_equiv("laplace(exp(a*t + b), t, s)", "exp(b)/(s - a)");
    assert_equiv("laplace(2^t, t, s)", "1/(s - log(2))");
    assert_equiv("laplace(a^t, t, s)", "1/(s - log(a))");
}

#[test]
fn sym4_t3_laplace_linearity() {
    assert_equiv(
        "laplace(3*exp(-2*t) - 4*sin(5*t) + 7*t^2)",
        "3/(s + 2) - 20/(s^2 + 25) + 14/s^3",
    );
    assert_equiv(
        "laplace(a*cos(w*t) + b*sin(w*t), t, s)",
        "(a*s + b*w)/(s^2 + w^2)",
    );
}

// ============================================================================
// 2. Forward Laplace: trig, hyperbolic, powers, frequency shift, t-mul/div
// ============================================================================

#[test]
fn sym4_t3_laplace_trig_and_phase() {
    assert_equiv("laplace(sin(w*t), t, s)", "w/(s^2 + w^2)");
    assert_equiv("laplace(cos(w*t), t, s)", "s/(s^2 + w^2)");
    assert_equiv("laplace(sin(3*t))", "3/(s^2 + 9)");
    assert_equiv("laplace(cos(3*t))", "s/(s^2 + 9)");
    assert_equiv(
        "laplace(sin(w*t + phi), t, s)",
        "(w*cos(phi) + s*sin(phi))/(s^2 + w^2)",
    );
    assert_equiv(
        "laplace(cos(w*t + phi), t, s)",
        "(s*cos(phi) - w*sin(phi))/(s^2 + w^2)",
    );
}

#[test]
fn sym4_t3_laplace_hyperbolic() {
    assert_equiv("laplace(sinh(a*t), t, s)", "a/(s^2 - a^2)");
    assert_equiv("laplace(cosh(a*t), t, s)", "s/(s^2 - a^2)");
    assert_equiv("laplace(sinh(2*t))", "2/(s^2 - 4)");
    assert_equiv("laplace(cosh(2*t))", "s/(s^2 - 4)");
    assert_equiv(
        "laplace(sinh(a*t + b), t, s)",
        "(a*cosh(b) + s*sinh(b))/(s^2 - a^2)",
    );
}

#[test]
fn sym4_t3_laplace_trig_powers_and_products() {
    assert_equiv("laplace(sin(w*t)^2, t, s)", "(2*w^2)/(s*(s^2 + 4*w^2))");
    assert_equiv(
        "laplace(cos(w*t)^2, t, s)",
        "(s^2 + 2*w^2)/(s*(s^2 + 4*w^2))",
    );
    assert_equiv("laplace(sin(t)^3, t, s)", "6/((s^2 + 1)*(s^2 + 9))");
    assert_equiv(
        "laplace(sin(a*t)*cos(b*t), t, s)",
        "((a + b)/(s^2 + (a + b)^2) + (a - b)/(s^2 + (a - b)^2))/2",
    );
    assert_equiv("laplace(sinh(a*t)^2, t, s)", "(2*a^2)/(s*(s^2 - 4*a^2))");
}

#[test]
fn sym4_t3_laplace_frequency_shift() {
    assert_equiv("laplace(exp(-a*t)*sin(w*t), t, s)", "w/((s + a)^2 + w^2)");
    assert_equiv(
        "laplace(exp(-a*t)*cos(w*t), t, s)",
        "(s + a)/((s + a)^2 + w^2)",
    );
    assert_equiv("laplace(t*exp(-a*t), t, s)", "1/(s + a)^2");
    assert_equiv("laplace(t^3*exp(2*t))", "6/(s - 2)^4");
    assert_equiv("laplace(exp(-2*t)*sinh(3*t))", "3/((s + 2)^2 - 9)");
    assert_equiv(
        "laplace(exp(a*t)*t^2*sin(w*t), t, s)",
        "(2*w*(3*(s - a)^2 - w^2))/((s - a)^2 + w^2)^3",
    );
}

#[test]
fn sym4_t3_laplace_t_multiplication() {
    assert_equiv("laplace(t*sin(w*t), t, s)", "(2*s*w)/(s^2 + w^2)^2");
    assert_equiv("laplace(t*cos(w*t), t, s)", "(s^2 - w^2)/(s^2 + w^2)^2");
    assert_equiv(
        "laplace(t^2*sin(w*t), t, s)",
        "(2*w*(3*s^2 - w^2))/(s^2 + w^2)^3",
    );
    assert_equiv(
        "laplace(t^2*cos(w*t), t, s)",
        "(2*s*(s^2 - 3*w^2))/(s^2 + w^2)^3",
    );
    assert_equiv("laplace(t*sinh(a*t), t, s)", "(2*a*s)/(s^2 - a^2)^2");
    assert_equiv("laplace(t*cosh(a*t), t, s)", "(s^2 + a^2)/(s^2 - a^2)^2");
}

#[test]
fn sym4_t3_laplace_t_division() {
    assert_equiv("laplace(sin(a*t)/t, t, s)", "atan(a/s)");
    assert_equiv("laplace(sin(3*t)/t)", "atan(3/s)");
    assert_equiv("laplace(sinh(a*t)/t, t, s)", "log((s + a)/(s - a))/2");
    assert_equiv(
        "laplace((exp(-b*t) - exp(-a*t))/t, t, s)",
        "log((s + a)/(s + b))",
    );
    assert_equiv("laplace((1 - exp(-a*t))/t, t, s)", "log((s + a)/s)");
    assert_equiv("laplace((1 - cos(a*t))/t, t, s)", "log((s^2 + a^2)/s^2)/2");
    // Divergent: cos(t)/t does not converge at t = 0
    assert_eq!(eval("laplace(cos(t)/t, t, s)"), "laplace(cos(t)/t, t, s)");
}

#[test]
fn sym4_t3_laplace_scaling() {
    assert_eq!(eval("laplace(f(2*t), t, s)"), "laplace(f(t), t, s/2)/2");
    let mut ctx = Context::default();
    assume_ty("a", "positive", false, &mut ctx);
    assert_eq!(
        eval_ctx("laplace(f(a*t), t, s)", &mut ctx),
        "laplace(f(t), t, s/a)/a"
    );
}

// ============================================================================
// 3. Forward Laplace: dirac, heaviside, pulses, piecewise
// ============================================================================

#[test]
fn sym4_t3_laplace_dirac_basic_and_shifted() {
    assert_eq!(eval("laplace(dirac(t))"), "1");
    assert_eq!(eval("laplace(dirac(t - 2))"), "exp(-2*s)");
    assert_eq!(eval("laplace(dirac(t + 2))"), "0");
    assert_equiv("laplace(dirac(t - 3)*sin(t))", "exp(-3*s)*sin(3)");
    assert_equiv("laplace(dirac(2*t - 4))", "exp(-2*s)/2");
}

#[test]
fn sym4_t3_laplace_dirac_derivatives() {
    assert_eq!(eval("laplace(dirac(1, t))"), "s");
    assert_eq!(eval("laplace(dirac(2, t))"), "s^2");
    assert_eq!(eval("laplace(dirac(3, t - 2))"), "s^3*exp(-2*s)");
    assert_eq!(eval("laplace(dirac(1, t + 1))"), "0");
    assert_equiv("laplace(dirac(1, t)*t)", "-1");
    assert_equiv("laplace(dirac(1, t - 2)*t^2)", "4*(s - 1)*exp(-2*s)");
}

#[test]
fn sym4_t3_laplace_dirac_with_assumptions() {
    let mut ctx = Context::default();
    assume_ty("a", "positive", false, &mut ctx);
    assert_eq!(
        eval_ctx("laplace(dirac(t - a), t, s)", &mut ctx),
        "exp(-a*s)"
    );
    assert_eq!(eval_ctx("laplace(dirac(t + a), t, s)", &mut ctx), "0");
    assume_cond("a < 0", false, &mut ctx);
    assert_eq!(eval_ctx("laplace(dirac(t - a), t, s)", &mut ctx), "0");
}

#[test]
fn sym4_t3_laplace_heaviside_and_time_shift() {
    assert_eq!(eval("laplace(heaviside(t))"), "1/s");
    assert_eq!(eval("laplace(heaviside(t - 2))"), "exp(-2*s)/s");
    assert_eq!(eval("laplace(heaviside(t + 2))"), "1/s");
    assert_equiv("laplace(heaviside(t - 2)*(t - 2))", "exp(-2*s)/s^2");
    assert_equiv("laplace(heaviside(t - 2)*t)", "exp(-2*s)*(1/s^2 + 2/s)");
    assert_equiv("laplace(heaviside(t - 1)*exp(-3*t))", "exp(-3 - s)/(s + 3)");
    assert_equiv("laplace(heaviside(2 - t))", "(1 - exp(-2*s))/s");
    assert_eq!(eval("laplace(heaviside(-t - 1))"), "0");
}

#[test]
fn sym4_t3_laplace_heaviside_with_assumptions() {
    let mut ctx = Context::default();
    assume_ty("a", "positive", false, &mut ctx);
    assert_eq!(
        eval_ctx("laplace(heaviside(t - a), t, s)", &mut ctx),
        "exp(-a*s)/s"
    );
    assert_eq!(eval_ctx("laplace(heaviside(t + a), t, s)", &mut ctx), "1/s");
    assume_cond("a < 0", false, &mut ctx);
    assert_eq!(eval_ctx("laplace(heaviside(t - a), t, s)", &mut ctx), "1/s");
}

#[test]
fn sym4_t3_laplace_rectangular_pulse() {
    assert_equiv(
        "laplace(rectangularPulse(1, 3, t), t, s)",
        "(exp(-s) - exp(-3*s))/s",
    );
    assert_equiv("laplace(rectangularPulse(t), t, s)", "(1 - exp(-s/2))/s");
    assert_equiv(
        "laplace(rectangularPulse(-2, 4, t), t, s)",
        "(1 - exp(-4*s))/s",
    );
    assert_eq!(eval("laplace(rectangularPulse(-3, -1, t), t, s)"), "0");
    let mut ctx = Context::default();
    assume_ty("a", "positive", false, &mut ctx);
    assume_ty("b", "positive", false, &mut ctx);
    assert_equiv_ctx(
        "laplace(rectangularPulse(a, b, t), t, s)",
        "(exp(-a*s) - exp(-b*s))/s",
        &mut ctx,
    );
}

#[test]
fn sym4_t3_laplace_triangular_pulse() {
    assert_equiv(
        "laplace(triangularPulse(0, 1, 2, t), t, s)",
        "(1 - 2*exp(-s) + exp(-2*s))/s^2",
    );
    assert_equiv("laplace(triangularPulse(t), t, s)", "(s - 1 + exp(-s))/s^2");
}

#[test]
fn sym4_t3_laplace_piecewise() {
    assert_equiv(
        "laplace(piecewise(t < 1, 1, t >= 1, 0), t, s)",
        "(1 - exp(-s))/s",
    );
    assert_equiv(
        "laplace(piecewise(t < 2, t, t >= 2, 2), t, s)",
        "(1 - exp(-2*s))/s^2",
    );
    assert_equiv(
        "laplace(piecewise(t < 1, 0, t < 3, exp(-t), 0), t, s)",
        "(exp(-s - 1) - exp(-3*s - 3))/(s + 1)",
    );
    // Symbolic positive breakpoint
    let mut ctx = Context::default();
    assume_ty("a", "positive", false, &mut ctx);
    assert_equiv_ctx(
        "laplace(piecewise(t < a, 1, t >= a, 0), t, s)",
        "(1 - exp(-a*s))/s",
        &mut ctx,
    );
}

// ============================================================================
// 4. Forward Laplace: special functions, derivatives of unknown functions
// ============================================================================

#[test]
fn sym4_t3_laplace_erf_and_erfc() {
    assert_num_equiv(
        "laplace(erf(a*t), t, s)",
        "exp(s^2/(4*a^2))*erfc(s/(2*a))/s",
        &["a", "s"],
    );
    assert_num_equiv(
        "laplace(erfc(a*t), t, s)",
        "(1 - exp(s^2/(4*a^2))*erfc(s/(2*a)))/s",
        &["a", "s"],
    );
    assert_equiv("laplace(erf(a*sqrt(t)), t, s)", "a/(s*sqrt(s + a^2))");
    assert_equiv("laplace(erfc(a/(2*sqrt(t))), t, s)", "exp(-a*sqrt(s))/s");
    // log(t) stays unevaluated since eulergamma is not a constant in matsym
    assert_eq!(eval("laplace(log(t), t, s)"), "laplace(log(t), t, s)");
}

#[test]
fn sym4_t3_laplace_unknown_function_derivatives() {
    assert_equiv(
        "laplace(diff(y(t), t), t, s)",
        "s*laplace(y(t), t, s) - y(0)",
    );
    assert_equiv(
        "laplace(diff(y(t), t, 2), t, s)",
        "s^2*laplace(y(t), t, s) - s*y(0) - subs(diff(y(t), t), t, 0)",
    );
    assert_equiv(
        "laplace(diff(y(t), t, 3), t, s)",
        "s^3*laplace(y(t), t, s) - s^2*y(0) - s*subs(diff(y(t), t), t, 0) - subs(diff(y(t), t, 2), t, 0)",
    );
    assert!(eval("laplace(diff(y(t), t, 2), t, s)").contains("D(y)(0)"));
    assert!(eval("laplace(diff(y(t), t, 3), t, s)").contains("D(D(y))(0)"));
    // Multi-argument unknown function partial derivative w.r.t. t
    assert_equiv(
        "laplace(diff(f(t, x), t), t, s)",
        "s*laplace(f(t, x), t, s) - f(0, x)",
    );
    // Linear ODE expression
    assert_equiv(
        "laplace(diff(y(t), t, 2) + 3*diff(y(t), t) + 2*y(t), t, s)",
        "(s^2 + 3*s + 2)*laplace(y(t), t, s) - (s + 3)*y(0) - subs(diff(y(t), t), t, 0)",
    );
}

#[test]
fn sym4_t3_laplace_default_variables_and_signatures() {
    // t present -> var = t, transVar = s
    assert_equiv("laplace(exp(-a*t))", "1/(s + a)");
    // t absent -> symvar(f, 1) = x, transVar = s
    assert_equiv("laplace(exp(-a*x))", "1/(s + a)");
    // var = s -> transVar = z!
    assert_equiv("laplace(s^2)", "2/z^3");
    assert_equiv("laplace(exp(-a*s))", "1/(z + a)");
    // 2-arg: laplace(f, transVar)
    assert_equiv("laplace(t^2, w)", "2/w^3");
    assert_equiv("laplace(exp(-a*x), p)", "1/(p + a)");
    // 3-arg: laplace(f, var, transVar)
    assert_equiv("laplace(a*t^2, a, s)", "t^2/s^2");
    assert_equiv("laplace(sin(a*t), t, p)", "a/(p^2 + a^2)");
    // Non-symbol transVar (expression substitution) and colliding var == transVar
    assert_equiv("laplace(t, s + 1)", "1/(s + 1)^2");
    assert_equiv("laplace(t, t)", "1/t^2");
    assert_equiv("laplace(s*t, t, s)", "1/s");
}

#[test]
fn sym4_t3_laplace_matrices_and_broadcasting() {
    let mut ctx = Context::default();
    let got0 = eval_str("laplace([1, t; exp(-t), sin(t)])", &mut ctx).unwrap();
    let exp0 = eval_str("[1/s, 1/s^2; 1/(s + 1), 1/(s^2 + 1)]", &mut ctx).unwrap();
    assert_eq!(got0, exp0);
    // MathWorks doc matrix example with matrix vars and matrix transVars
    let res = eval("laplace([exp(x), 1; sin(y), 1i*z], [w, x; y, z], [a, b; c, d])");
    let got = eval_str(
        "laplace([exp(x), 1; sin(y), 1i*z], [w, x; y, z], [a, b; c, d])",
        &mut ctx,
    )
    .unwrap();
    let exp = eval_str("[exp(x)/a, 1/b; 1/(c^2 + 1), 1i/d^2]", &mut ctx).unwrap();
    assert_eq!(got.dims, vec![2, 2], "got: {res}");
    for k in 0..4 {
        let diff = matsym::try_sub(&got.data[k], &exp.data[k], &ctx.limits).unwrap();
        let simp = matsym::simplify::simplify_expr(
            &diff,
            &matsym::simplify::SimplifyOpts::default(),
            &ctx,
        )
        .unwrap();
        assert!(simp.is_zero(), "entry {k} mismatch: {res}");
    }
}

#[test]
fn sym4_t3_laplace_unevaluated_and_partial_sum() {
    assert_eq!(eval("laplace(y(t))"), "laplace(y(t), t, s)");
    assert_eq!(eval("laplace(exp(t^2))"), "laplace(exp(t^2), t, s)");
    assert_equiv(
        "laplace(sin(t) + y(t))",
        "1/(s^2 + 1) + laplace(y(t), t, s)",
    );
}

// ============================================================================
// 5. Inverse Laplace: constants, polynomials, rational functions
// ============================================================================

#[test]
fn sym4_t3_ilaplace_constants_and_polynomials() {
    assert_eq!(eval("ilaplace(0)"), "0");
    assert_eq!(eval("ilaplace(1)"), "dirac(t)");
    assert_eq!(eval("ilaplace(5)"), "5*dirac(t)");
    assert_eq!(eval("ilaplace(s)"), "dirac(1, t)");
    assert_eq!(eval("ilaplace(s^2)"), "dirac(2, t)");
    assert_equiv(
        "ilaplace(3*s^2 - 2*s + 4)",
        "3*dirac(2, t) - 2*dirac(1, t) + 4*dirac(t)",
    );
}

#[test]
fn sym4_t3_ilaplace_basic_rational() {
    assert_eq!(eval("ilaplace(1/s)"), "1");
    assert_eq!(eval("ilaplace(1/s^2)"), "t");
    assert_equiv("ilaplace(1/s^4)", "t^3/6");
    assert_equiv("ilaplace(1/(s - a))", "exp(a*t)");
    assert_equiv("ilaplace(1/(s + a)^3)", "(t^2*exp(-a*t))/2");
    assert_equiv("ilaplace(1/(2*s + 3))", "exp(-(3*t)/2)/2");
}

#[test]
fn sym4_t3_ilaplace_linear_partial_fractions() {
    assert_equiv("ilaplace(1/((s + 1)*(s + 2)))", "exp(-t) - exp(-2*t)");
    assert_equiv(
        "ilaplace((2*s + 3)/(s*(s + 1)^2))",
        "3 - 3*exp(-t) - t*exp(-t)",
    );
    assert_equiv(
        "ilaplace(1/((s - a)*(s - b)), s, t)",
        "(exp(a*t) - exp(b*t))/(a - b)",
    );
}

#[test]
fn sym4_t3_ilaplace_quadratic_real_form() {
    assert_eq!(eval("ilaplace(1/(s^2 + 1))"), "sin(t)");
    assert_eq!(eval("ilaplace(s/(s^2 + 1))"), "cos(t)");
    assert_equiv("ilaplace(1/(s^2 + w^2))", "sin(t*w)/w");
    assert_equiv("ilaplace(s/(s^2 + w^2))", "cos(t*w)");
    // Complex conjugate poles -> real damped trig without `i`
    assert_real_form("ilaplace((s + 1)/(s^2 + 4*s + 13))");
    assert_equiv(
        "ilaplace((s + 1)/(s^2 + 4*s + 13))",
        "exp(-2*t)*(cos(3*t) - sin(3*t)/3)",
    );
    assert_equiv("ilaplace(1/(s*(s^2 + w^2)))", "(1 - cos(t*w))/w^2");
}

#[test]
fn sym4_t3_ilaplace_hyperbolic_quadratic() {
    // Irreducible over Q with real roots (+/- sqrt(2)) -> real hyperbolic sinh/cosh
    assert_real_form("ilaplace(1/(s^2 - 2))");
    assert_equiv("ilaplace(1/(s^2 - 2))", "sinh(sqrt(2)*t)/sqrt(2)");
    assert_equiv("ilaplace(s/(s^2 - 2))", "cosh(sqrt(2)*t)");
    assert_equiv(
        "ilaplace(1/(s^2 - 2*s - 1))",
        "exp(t)*sinh(sqrt(2)*t)/sqrt(2)",
    );
}

#[test]
fn sym4_t3_ilaplace_repeated_quadratic_poles() {
    assert_real_form("ilaplace(1/(s^2 + 4)^2)");
    assert_equiv("ilaplace(1/(s^2 + 4)^2)", "sin(2*t)/16 - (t*cos(2*t))/8");
    assert_equiv("ilaplace(s/(s^2 + w^2)^2)", "(t*sin(t*w))/(2*w)");
    assert_equiv(
        "ilaplace((s + 1)/(s^2 + 4*s + 13)^2)",
        "exp(-2*t)*(9*t*sin(3*t) + 3*t*cos(3*t) - sin(3*t))/54",
    );
    // Multiplicity 3
    assert_equiv(
        "ilaplace(1/(s^2 + 1)^3)",
        "(3*sin(t) - 3*t*cos(t) - t^2*sin(t))/8",
    );
    // Repeated hyperbolic quadratic
    assert_equiv(
        "ilaplace(1/(s^2 - 2)^2)",
        "(t*cosh(sqrt(2)*t) - sinh(sqrt(2)*t)/sqrt(2))/4",
    );
}

#[test]
fn sym4_t3_ilaplace_improper_rational() {
    assert_equiv(
        "ilaplace((s^2 + 1)/(s + 1))",
        "dirac(1, t) - dirac(t) + 2*exp(-t)",
    );
    assert_equiv("ilaplace(s^3/(s^2 + 1))", "dirac(1, t) - cos(t)");
    assert_equiv(
        "ilaplace((s^2 + 2*s + 3)/(s + 2))",
        "dirac(1, t) + 3*exp(-2*t)",
    );
}

#[test]
fn sym4_t3_ilaplace_higher_degree_denominators() {
    // s^3 + 1 = (s + 1)*(s^2 - s + 1) -> exact real form
    assert_real_form("ilaplace(1/(s^3 + 1))");
    assert_num_equiv(
        "ilaplace(1/(s^3 + 1))",
        "exp(-t)/3 - exp(t/2)*(cos(sqrt(3)*t/2) - sqrt(3)*sin(sqrt(3)*t/2))/3",
        &["t"],
    );
    // s^4 - 1 = (s - 1)*(s + 1)*(s^2 + 1)
    assert_equiv("ilaplace(1/(s^4 - 1))", "exp(t)/4 - exp(-t)/4 - sin(t)/2");
    assert_num_equiv("ilaplace(1/(s^4 - 1))", "(sinh(t) - sin(t))/2", &["t"]);
    // s^4 + 1 = (s^2 - sqrt(2)*s + 1)*(s^2 + sqrt(2)*s + 1) -> real biquadratic split
    assert_real_form("ilaplace(1/(s^4 + 1))");
    assert_num_equiv(
        "ilaplace(1/(s^4 + 1))",
        "(cosh(t/sqrt(2))*sin(t/sqrt(2)) - sinh(t/sqrt(2))*cos(t/sqrt(2)))/sqrt(2)",
        &["t"],
    );
    // Irreducible cubic s^3 + s + 1 -> exact sum via root() objects
    let rc = eval("ilaplace(1/(s^3 + s + 1))");
    assert!(rc.contains("root("), "expected root() form, got: {rc}");
}

// ============================================================================
// 6. Inverse Laplace: delays, shifts, non-rational table
// ============================================================================

#[test]
fn sym4_t3_ilaplace_exponential_delay() {
    assert_eq!(eval("ilaplace(exp(-2*s))"), "dirac(t - 2)");
    assert_eq!(eval("ilaplace(exp(-2*s)/s)"), "heaviside(t - 2)");
    assert_equiv("ilaplace(exp(-2*s)/s^2)", "(t - 2)*heaviside(t - 2)");
    assert_equiv(
        "ilaplace(exp(-s)*s/(s^2 + 1))",
        "cos(t - 1)*heaviside(t - 1)",
    );
    assert_equiv("ilaplace((1 - exp(-2*s))/s)", "1 - heaviside(t - 2)");
    assert_eq!(eval("ilaplace(s*exp(-2*s))"), "dirac(1, t - 2)");
    // Non-causal positive exponential stays unevaluated
    assert_eq!(eval("ilaplace(exp(2*s)/s)"), "ilaplace(exp(2*s)/s, s, t)");
}

#[test]
fn sym4_t3_ilaplace_delay_with_assumptions() {
    let mut ctx = Context::default();
    assume_ty("a", "positive", false, &mut ctx);
    assert_eq!(
        eval_ctx("ilaplace(exp(-a*s)/s, s, t)", &mut ctx),
        "heaviside(t - a)"
    );
    assert_eq!(
        eval_ctx("ilaplace(exp(-a*s), s, t)", &mut ctx),
        "dirac(t - a)"
    );
    assume_cond("a < 0", false, &mut ctx);
    assert_eq!(
        eval_ctx("ilaplace(exp(-a*s)/s, s, t)", &mut ctx),
        "ilaplace(exp(-a*s)/s, s, t)"
    );
}

#[test]
fn sym4_t3_ilaplace_fractional_powers_and_shifts() {
    assert_equiv("ilaplace(1/s^a, s, t)", "t^(a - 1)/gamma(a)");
    assert_equiv("ilaplace(1/sqrt(s))", "1/(pi^(1/2)*t^(1/2))");
    assert_equiv("ilaplace(1/s^(3/2))", "(2*t^(1/2))/pi^(1/2)");
    assert_equiv(
        "ilaplace(1/sqrt(s + a), s, t)",
        "exp(-a*t)/(pi^(1/2)*t^(1/2))",
    );
    assert_equiv(
        "ilaplace(1/(s + 2)^(3/2))",
        "(2*t^(1/2)*exp(-2*t))/pi^(1/2)",
    );
}

#[test]
fn sym4_t3_ilaplace_atan_and_log() {
    assert_equiv("ilaplace(atan(a/s), s, t)", "sin(a*t)/t");
    assert_equiv("ilaplace(atan(2/s))", "sin(2*t)/t");
    assert_equiv("ilaplace(acot(s/a), s, t)", "sin(a*t)/t");
    assert_equiv("ilaplace(atanh(a/s), s, t)", "sinh(a*t)/t");
    assert_equiv("ilaplace(atan(a/(s + b)), s, t)", "(exp(-b*t)*sin(a*t))/t");
    assert_equiv(
        "ilaplace(log((s + a)/(s + b)), s, t)",
        "(exp(-b*t) - exp(-a*t))/t",
    );
    assert_equiv(
        "ilaplace(log(s + a) - log(s + b), s, t)",
        "(exp(-b*t) - exp(-a*t))/t",
    );
    assert_equiv("ilaplace(log(1 + a/s), s, t)", "(1 - exp(-a*t))/t");
    assert_equiv(
        "ilaplace(log((s^2 + a^2)/s^2), s, t)",
        "(2*(1 - cos(a*t)))/t",
    );
}

#[test]
fn sym4_t3_ilaplace_exp_sqrt_and_erf_family() {
    assert_equiv("ilaplace(exp(-a*sqrt(s))/s, s, t)", "erfc(a/(2*t^(1/2)))");
    assert_equiv(
        "ilaplace(exp(-a*sqrt(s)), s, t)",
        "(a*exp(-a^2/(4*t)))/(2*pi^(1/2)*t^(3/2))",
    );
    assert_equiv(
        "ilaplace(exp(-a*sqrt(s))/sqrt(s), s, t)",
        "exp(-a^2/(4*t))/(pi^(1/2)*t^(1/2))",
    );
    assert_equiv(
        "ilaplace(exp(-a*sqrt(s))/s^(3/2), s, t)",
        "(2*t^(1/2)*exp(-a^2/(4*t)))/pi^(1/2) - a*erfc(a/(2*t^(1/2)))",
    );
    assert_equiv("ilaplace(1/(s*sqrt(s + a^2)), s, t)", "erf(a*t^(1/2))/a");
    assert_equiv(
        "ilaplace(exp(s^2/(4*a^2))*erfc(s/(2*a))/s, s, t)",
        "erf(a*t)",
    );
}

#[test]
fn sym4_t3_ilaplace_default_variables_and_signatures() {
    // s present -> var = s, transVar = t
    assert_equiv("ilaplace(1/(s - a))", "exp(a*t)");
    // s absent -> symvar(F, 1) = y, transVar = t
    assert_equiv("ilaplace(1/y^2)", "t");
    // var = t -> transVar = x!
    assert_equiv("ilaplace(1/t^2)", "x");
    assert_equiv("ilaplace(1/(t^2 + 1))", "sin(x)");
    // 2-arg: ilaplace(F, transVar)
    assert_equiv("ilaplace(1/(s^2 + 1), x)", "sin(x)");
    // 3-arg: ilaplace(F, var, transVar)
    assert_equiv("ilaplace(1/(p^2 + 1), p, y)", "sin(y)");
    // Expression transVar & colliding var == transVar
    assert_equiv("ilaplace(1/s^2, t + 1)", "t + 1");
    assert_equiv("ilaplace(1/s^2, s)", "s");
}

#[test]
fn sym4_t3_ilaplace_matrices_and_unevaluated() {
    let mut ctx = Context::default();
    let got = eval_str("ilaplace([1/s, 1/s^2; 1/(s + 1), 1/(s^2 + 1)])", &mut ctx).unwrap();
    let exp = eval_str("[1, t; exp(-t), sin(t)]", &mut ctx).unwrap();
    assert_eq!(got, exp);
    assert_eq!(eval("ilaplace(F(s))"), "ilaplace(F(s), s, t)");
    assert_equiv("ilaplace(1/s + F(s))", "1 + ilaplace(F(s), s, t)");
}

// ============================================================================
// 7. ODE-via-Laplace workflows & equations
// ============================================================================

#[test]
fn sym4_t3_ode_harmonic_oscillator() {
    let mut ctx = Context::default();
    let lteqn = eval_expr("laplace(diff(y(t), t, 2) + y(t) == 0, t, s)", &mut ctx);
    let old_l = eval_expr("laplace(y(t), t, s)", &mut ctx);
    let old_y0 = eval_expr("y(0)", &mut ctx);
    let old_dy0 = eval_expr("subs(diff(y(t), t), t, 0)", &mut ctx);
    let subbed = matsym::subs::subs_map_ctx(
        &lteqn,
        &[
            (old_l, Expr::sym("Y")),
            (old_y0, Expr::int(1)),
            (old_dy0, Expr::int(0)),
        ],
        &mut ctx,
    )
    .unwrap();
    let sol_y = matsym::solve::solve_expr(&subbed, "Y", &matsym::solve::SolveOpts::default(), &ctx)
        .unwrap();
    assert_eq!(sol_y.0.len(), 1);
    let yt = matsym::laplace::ilaplace_expr(&sol_y.0[0], "s", &Expr::sym("t"), &ctx).unwrap();
    assert_eq!(matsym::to_matlab(&yt), "cos(t)");
}

#[test]
fn sym4_t3_ode_damped_driven() {
    // y'' + 3*y' + 2*y = exp(-t), y(0) = 0, y'(0) = 1
    // Solution: y(t) = t*exp(-t)
    let mut ctx = Context::default();
    let lteqn = eval_expr(
        "laplace(diff(y(t), t, 2) + 3*diff(y(t), t) + 2*y(t) == exp(-t), t, s)",
        &mut ctx,
    );
    let old_l = eval_expr("laplace(y(t), t, s)", &mut ctx);
    let old_y0 = eval_expr("y(0)", &mut ctx);
    let old_dy0 = eval_expr("subs(diff(y(t), t), t, 0)", &mut ctx);
    let subbed = matsym::subs::subs_map_ctx(
        &lteqn,
        &[
            (old_l, Expr::sym("Y")),
            (old_y0, Expr::int(0)),
            (old_dy0, Expr::int(1)),
        ],
        &mut ctx,
    )
    .unwrap();
    let sol_y = matsym::solve::solve_expr(&subbed, "Y", &matsym::solve::SolveOpts::default(), &ctx)
        .unwrap();
    assert_eq!(sol_y.0.len(), 1);
    let yt = matsym::laplace::ilaplace_expr(&sol_y.0[0], "s", &Expr::sym("t"), &ctx).unwrap();
    let expected = eval_expr("t*exp(-t)", &mut ctx);
    let diff = matsym::try_sub(&yt, &expected, &ctx.limits).unwrap();
    let simp =
        matsym::simplify::simplify_expr(&diff, &matsym::simplify::SimplifyOpts::default(), &ctx)
            .unwrap();
    assert!(simp.is_zero(), "got {}", matsym::to_matlab(&yt));
}

#[test]
fn sym4_t3_ode_step_forced() {
    // y' + 2*y = heaviside(t - 1), y(0) = 0
    // Solution: (1/2 - exp(-2*(t - 1))/2) * heaviside(t - 1)
    let mut ctx = Context::default();
    let lteqn = eval_expr(
        "laplace(diff(y(t), t) + 2*y(t) == heaviside(t - 1), t, s)",
        &mut ctx,
    );
    let old_l = eval_expr("laplace(y(t), t, s)", &mut ctx);
    let old_y0 = eval_expr("y(0)", &mut ctx);
    let subbed = matsym::subs::subs_map_ctx(
        &lteqn,
        &[(old_l, Expr::sym("Y")), (old_y0, Expr::int(0))],
        &mut ctx,
    )
    .unwrap();
    let sol_y = matsym::solve::solve_expr(&subbed, "Y", &matsym::solve::SolveOpts::default(), &ctx)
        .unwrap();
    assert_eq!(sol_y.0.len(), 1);
    let yt = matsym::laplace::ilaplace_expr(&sol_y.0[0], "s", &Expr::sym("t"), &ctx).unwrap();
    let expected = eval_expr("(1/2 - exp(2 - 2*t)/2)*heaviside(t - 1)", &mut ctx);
    let diff = matsym::try_sub(&yt, &expected, &ctx.limits).unwrap();
    let simp =
        matsym::simplify::simplify_expr(&diff, &matsym::simplify::SimplifyOpts::default(), &ctx)
            .unwrap();
    assert!(simp.is_zero(), "got {}", matsym::to_matlab(&yt));
}

#[test]
fn sym4_t3_ode_impulse_forced() {
    // y'' + y = dirac(t - pi), y(0) = 0, y'(0) = 0
    // Solution: sin(t - pi)*heaviside(t - pi) = -sin(t)*heaviside(t - pi)
    let mut ctx = Context::default();
    let lteqn = eval_expr(
        "laplace(diff(y(t), t, 2) + y(t) == dirac(t - pi), t, s)",
        &mut ctx,
    );
    let old_l = eval_expr("laplace(y(t), t, s)", &mut ctx);
    let old_y0 = eval_expr("y(0)", &mut ctx);
    let old_dy0 = eval_expr("subs(diff(y(t), t), t, 0)", &mut ctx);
    let subbed = matsym::subs::subs_map_ctx(
        &lteqn,
        &[
            (old_l, Expr::sym("Y")),
            (old_y0, Expr::int(0)),
            (old_dy0, Expr::int(0)),
        ],
        &mut ctx,
    )
    .unwrap();
    let sol_y = matsym::solve::solve_expr(&subbed, "Y", &matsym::solve::SolveOpts::default(), &ctx)
        .unwrap();
    assert_eq!(sol_y.0.len(), 1);
    let yt = matsym::laplace::ilaplace_expr(&sol_y.0[0], "s", &Expr::sym("t"), &ctx).unwrap();
    let expected = eval_expr("-sin(t)*heaviside(t - pi)", &mut ctx);
    let diff = matsym::try_sub(&yt, &expected, &ctx.limits).unwrap();
    let simp =
        matsym::simplify::simplify_expr(&diff, &matsym::simplify::SimplifyOpts::default(), &ctx)
            .unwrap();
    assert!(simp.is_zero(), "got {}", matsym::to_matlab(&yt));
}

// ============================================================================
// 8. Round-trips: ilaplace(laplace(f)) == f and laplace(ilaplace(F)) == F
// ============================================================================

#[test]
fn sym4_t3_roundtrip_polynomials_and_exponentials() {
    for f in [
        "1",
        "t",
        "t^3",
        "t^2 + 3*t + 5",
        "exp(-a*t)",
        "t^2*exp(3*t)",
    ] {
        assert_equiv(&format!("ilaplace(laplace({f}, t, s), s, t)"), f);
    }
}

#[test]
fn sym4_t3_roundtrip_trig_and_hyperbolic() {
    for f in [
        "sin(w*t)",
        "cos(w*t)",
        "sinh(a*t)",
        "cosh(a*t)",
        "exp(-a*t)*sin(w*t)",
        "exp(-a*t)*cos(w*t)",
        "t*sin(w*t)",
        "t*cos(w*t)",
        "sin(2*t)^2",
        "cos(3*t)^2",
    ] {
        assert_num_equiv(
            &format!("ilaplace(laplace({f}, t, s), s, t)"),
            f,
            &["t", "a", "w"],
        );
    }
}

#[test]
fn sym4_t3_roundtrip_distributions_and_steps() {
    assert_equiv("ilaplace(laplace(dirac(t), t, s), s, t)", "dirac(t)");
    assert_equiv(
        "ilaplace(laplace(dirac(t - 3), t, s), s, t)",
        "dirac(t - 3)",
    );
    assert_equiv(
        "ilaplace(laplace(dirac(2, t - 1), t, s), s, t)",
        "dirac(2, t - 1)",
    );
    assert_equiv(
        "ilaplace(laplace(heaviside(t - 4), t, s), s, t)",
        "heaviside(t - 4)",
    );
    assert_equiv(
        "ilaplace(laplace(heaviside(t - 2)*(t - 2), t, s), s, t)",
        "heaviside(t - 2)*(t - 2)",
    );
}

#[test]
fn sym4_t3_roundtrip_special_and_unevaluated() {
    assert_equiv("ilaplace(laplace(1/sqrt(t), t, s), s, t)", "1/sqrt(t)");
    assert_equiv("ilaplace(laplace(sin(a*t)/t, t, s), s, t)", "sin(a*t)/t");
    assert_equiv(
        "ilaplace(laplace((exp(-b*t) - exp(-a*t))/t, t, s), s, t)",
        "(exp(-b*t) - exp(-a*t))/t",
    );
    assert_equiv("ilaplace(laplace(erf(a*t), t, s), s, t)", "erf(a*t)");
    assert_equiv(
        "ilaplace(laplace(erfc(a/(2*sqrt(t))), t, s), s, t)",
        "erfc(a/(2*sqrt(t)))",
    );
    assert_eq!(eval("ilaplace(laplace(y(t), t, s), s, t)"), "y(t)");
    assert_eq!(eval("ilaplace(laplace(y(t), t, s), s, x)"), "y(x)");
}

#[test]
fn sym4_t3_roundtrip_forward_of_inverse() {
    for big_f in [
        "1/s",
        "1/(s + a)^3",
        "(s + 1)/(s^2 + 4*s + 13)",
        "1/(s*(s^2 + w^2))",
        "exp(-2*s)/s^2",
        "atan(a/s)",
        "log((s + a)/(s + b))",
        "exp(-a*sqrt(s))/s",
        "exp(-a*sqrt(s))",
        "1/sqrt(s + a)",
    ] {
        assert_num_equiv(
            &format!("laplace(ilaplace({big_f}, s, t), t, s)"),
            big_f,
            &["s", "a", "b", "w"],
        );
    }
}

// ============================================================================
// 9. Errors, SymFun, cancellation, additional edge cases (ensuring >= 60 tests)
// ============================================================================

#[test]
fn sym4_t3_errors_arity_and_invalid_inputs() {
    let mut ctx = Context::default();
    assert!(funcs::call("laplace", &[], 1, &mut ctx).unwrap().is_err());
    assert!(funcs::call("ilaplace", &[], 1, &mut ctx).unwrap().is_err());
    assert!(err("laplace(t, t, s, x)").contains("Too many"));
    assert!(err("ilaplace(1/s, s, t, x)").contains("Too many"));
    assert!(err("laplace(t, 2, s)").contains("symbolic variable"));
    assert!(err("ilaplace(1/s, 2, t)").contains("symbolic variable"));
    assert!(err("laplace(t < 1)").contains("logical"));
    assert!(err("ilaplace(s > 0)").contains("logical"));
}

#[test]
fn sym4_t3_symfun_support() {
    let mut ctx = Context::default();
    let body = eval_str("exp(-2*t)*sin(3*t)", &mut ctx).unwrap();
    let sf = SymFun::new(vec![Arc::from("t")], body)
        .unwrap()
        .into_value();
    let out = funcs::call("laplace", &[Arg::Sym(sf)], 1, &mut ctx)
        .unwrap()
        .unwrap();
    let Arg::Sym(arr) = &out[0] else {
        panic!("expected sym");
    };
    let expected = eval_expr("3/((s + 2)^2 + 9)", &mut ctx);
    let diff = matsym::try_sub(&arr.data[0], &expected, &ctx.limits).unwrap();
    assert!(
        matsym::poly::simplify_fraction(&diff, true, &ctx)
            .unwrap()
            .is_zero()
    );
}

#[test]
fn sym4_t3_cancellation_flag() {
    let mut ctx = Context {
        cancel: Arc::new(AtomicBool::new(true)),
        ..Context::default()
    };
    let r1 = eval_str("laplace(sin(t))", &mut ctx);
    assert!(r1.is_err());
    let r2 = eval_str("ilaplace(1/(s^2 + 1))", &mut ctx);
    assert!(r2.is_err());
}

#[test]
fn sym4_t3_laplace_nan_and_complex_coeff() {
    assert_eq!(eval("laplace(NaN)"), "NaN");
    assert_eq!(eval("ilaplace(NaN)"), "NaN");
    assert_equiv("laplace(1i*t)", "1i/s^2");
    assert_equiv("laplace(exp(1i*w*t), t, s)", "1/(s - 1i*w)");
    assert_equiv("ilaplace(1/(s - 1i*w), s, t)", "exp(1i*w*t)");
}

#[test]
fn sym4_t3_ilaplace_complex_pole_quadratic() {
    assert_equiv("ilaplace(1/(s - 1i))", "exp(1i*t)");
    assert_num_equiv(
        "ilaplace(1/((s - 1i)*(s - 2)))",
        "(exp(2*t) - exp(1i*t))/(2 - 1i)",
        &["t"],
    );
}

#[test]
fn sym4_t3_ilaplace_frequency_scaling() {
    assert_equiv("ilaplace(atan(a/(2*s)), s, t)", "sin(a*t/2)/t");
    assert_num_equiv(
        "ilaplace(1/sqrt(3*s + 6))",
        "exp(-2*t)/(sqrt(3*pi)*sqrt(t))",
        &["t"],
    );
}

#[test]
fn sym4_t3_ilaplace_equations() {
    assert_eq!(eval("ilaplace(1/s == 1/(s + 1))"), "1 == exp(-t)");
    assert_eq!(eval("laplace(1 == exp(-t))"), "1/s == 1/(s + 1)");
}

#[test]
fn sym4_t3_laplace_d_notation_directly() {
    let mut ctx = Context::default();
    // Build D(y)(t) directly and transform
    let dy = Expr::func(matsym::Func::Named(Arc::from("D(y)")), vec![Expr::sym("t")]);
    let res = matsym::laplace::laplace_expr(&dy, "t", &Expr::sym("s"), &ctx).unwrap();
    let expected = eval_expr("s*laplace(y(t), t, s) - y(0)", &mut ctx);
    let diff = matsym::try_sub(&res, &expected, &ctx.limits).unwrap();
    assert!(
        matsym::simplify::simplify_expr(&diff, &matsym::simplify::SimplifyOpts::default(), &ctx)
            .unwrap()
            .is_zero()
    );
}

#[test]
fn sym4_t3_laplace_combined_exp_and_heaviside() {
    assert_equiv(
        "laplace(heaviside(t - 3)*exp(-2*t)*sin(t - 3))",
        "exp(-3*s - 6)/((s + 2)^2 + 1)",
    );
}

#[test]
fn sym4_t3_laplace_combined_t_and_exp_and_trig() {
    assert_equiv(
        "laplace(t*exp(-3*t)*cos(2*t))",
        "((s + 3)^2 - 4)/((s + 3)^2 + 4)^2",
    );
    assert_equiv(
        "laplace(t*exp(-3*t)*sin(2*t))",
        "(4*(s + 3))/((s + 3)^2 + 4)^2",
    );
}

#[test]
fn sym4_t3_laplace_sin_cos_sum_product() {
    assert_equiv("laplace(sin(t)*sin(2*t))", "(s/(s^2 + 1) - s/(s^2 + 9))/2");
    assert_equiv("laplace(cos(t)*cos(2*t))", "(s/(s^2 + 1) + s/(s^2 + 9))/2");
    assert_equiv(
        "laplace(cosh(t)*sinh(2*t))",
        "(3/(s^2 - 9) + 1/(s^2 - 1))/2",
    );
}

#[test]
fn sym4_t3_ilaplace_sum_of_delayed_terms() {
    assert_equiv(
        "ilaplace((exp(-s) - exp(-3*s))/s)",
        "heaviside(t - 1) - heaviside(t - 3)",
    );
    assert_equiv(
        "ilaplace((1 - 2*exp(-s) + exp(-2*s))/s^2)",
        "t - 2*(t - 1)*heaviside(t - 1) + (t - 2)*heaviside(t - 2)",
    );
}

#[test]
fn sym4_t3_ilaplace_mixed_dirac_and_proper_delayed() {
    assert_equiv(
        "ilaplace(exp(-2*s)*(s + 1)/s)",
        "dirac(t - 2) + heaviside(t - 2)",
    );
}

#[test]
fn sym4_t3_ilaplace_cubic_factorable() {
    assert_equiv(
        "ilaplace((s^2 + 2*s + 3)/((s + 1)*(s^2 + 1)))",
        "exp(-t) + 2*sin(t)",
    );
    assert_equiv(
        "ilaplace(1/(s*(s + 1)*(s + 2)))",
        "1/2 - exp(-t) + exp(-2*t)/2",
    );
}

#[test]
fn sym4_t3_ilaplace_high_multiplicity_linear() {
    assert_equiv("ilaplace(1/(s + 1)^5)", "(t^4*exp(-t))/24");
    assert_equiv(
        "ilaplace(s/(s - 2)^4)",
        "(t^2*exp(2*t))/2 + (t^3*exp(2*t))/3",
    );
}

#[test]
fn sym4_t3_ilaplace_repeated_shifted_quadratic() {
    assert_equiv(
        "ilaplace(1/((s + 1)^2 + 1)^2)",
        "(exp(-t)*(sin(t) - t*cos(t)))/2",
    );
    assert_equiv(
        "ilaplace((s + 1)/((s + 1)^2 + 4)^2)",
        "(t*exp(-t)*sin(2*t))/4",
    );
}

#[test]
fn sym4_t3_laplace_t_squared_exp_negative() {
    assert_equiv("laplace(t^2*exp(-a*t), t, s)", "2/(s + a)^3");
    assert_equiv("laplace(t^4*exp(-2*t))", "24/(s + 2)^5");
}

#[test]
fn sym4_t3_laplace_negative_a_erf() {
    assert_num_equiv(
        "laplace(erf(-2*t), t, s)",
        "-exp(s^2/16)*erfc(s/4)/s",
        &["s"],
    );
}

#[test]
fn sym4_t3_laplace_piecewise_three_regions() {
    assert_equiv(
        "laplace(piecewise(t < 1, 1, t < 2, 2, t >= 2, 0), t, s)",
        "(1 + exp(-s) - 2*exp(-2*s))/s",
    );
}

#[test]
fn sym4_t3_laplace_piecewise_multiplied() {
    assert_equiv(
        "laplace(exp(-t)*piecewise(t < 1, 1, t >= 1, 0), t, s)",
        "(1 - exp(-s - 1))/(s + 1)",
    );
}

#[test]
fn sym4_t3_laplace_triangular_right_and_left() {
    assert_equiv(
        "laplace(triangularPulse(0, 0, 2, t), t, s)",
        "(2*s - 1 + exp(-2*s))/(2*s^2)",
    );
    assert_equiv(
        "laplace(triangularPulse(0, 2, 2, t), t, s)",
        "(1 - exp(-2*s) - 2*s*exp(-2*s))/(2*s^2)",
    );
}

#[test]
fn sym4_t3_ilaplace_log_quadratic_ratio() {
    assert_equiv(
        "ilaplace(log((s^2 + a^2)/(s^2 + b^2)), s, t)",
        "(2*(cos(b*t) - cos(a*t)))/t",
    );
    assert_equiv(
        "ilaplace(log((s + a)/(s - a)), s, t)",
        "(exp(a*t) - exp(-a*t))/t",
    );
}

#[test]
fn sym4_t3_laplace_symbolic_exp_sum_squared() {
    assert_equiv(
        "laplace((exp(-t) + exp(-2*t))^2)",
        "1/(s + 2) + 2/(s + 3) + 1/(s + 4)",
    );
}

#[test]
fn sym4_t3_ilaplace_matrix_custom_vars() {
    let mut ctx = Context::default();
    let got = eval_str("ilaplace([1/p, 1/q^2], [p, q], [u, v])", &mut ctx).unwrap();
    let exp = eval_str("[1, v]", &mut ctx).unwrap();
    assert_eq!(got, exp);
}

#[test]
fn sym4_t3_laplace_cosh_squared() {
    assert_equiv(
        "laplace(cosh(a*t)^2, t, s)",
        "(s^2 - 2*a^2)/(s*(s^2 - 4*a^2))",
    );
}

#[test]
fn sym4_t3_ilaplace_shifted_exp_sqrt() {
    assert_equiv(
        "ilaplace(exp(-2*sqrt(s + 3))/(s + 3))",
        "exp(-3*t)*erfc(1/sqrt(t))",
    );
}

#[test]
fn sym4_t3_laplace_diffusion_roundtrip_kernels() {
    assert_num_equiv(
        "laplace(a*exp(-a^2/(4*t))/(2*sqrt(pi)*t^(3/2)), t, s)",
        "exp(-a*sqrt(s))",
        &["a", "s"],
    );
    assert_num_equiv(
        "laplace(exp(-a^2/(4*t))/sqrt(pi*t), t, s)",
        "exp(-a*sqrt(s))/sqrt(s)",
        &["a", "s"],
    );
}

#[test]
fn sym4_t3_laplace_definite_fallback_bounded() {
    // Finite-support integrand where standard table doesn't directly apply
    assert_equiv(
        "laplace(heaviside(1 - t)*(t^2 + 1))",
        "1/s + 2/s^3 - exp(-s)*(2/s + 2/s^2 + 2/s^3)",
    );
}

#[test]
fn sym4_t3_ode_second_order_underdamped() {
    // y'' + 4*y' + 13*y = 0, y(0) = 1, y'(0) = -3 -> Y = (s + 1)/(s^2 + 4*s + 13)
    // y(t) = exp(-2*t)*(cos(3*t) - sin(3*t)/3)
    let mut ctx = Context::default();
    let lteqn = eval_expr(
        "laplace(diff(y(t), t, 2) + 4*diff(y(t), t) + 13*y(t) == 0)",
        &mut ctx,
    );
    let old_l = eval_expr("laplace(y(t), t, s)", &mut ctx);
    let old_y0 = eval_expr("y(0)", &mut ctx);
    let old_dy0 = eval_expr("subs(diff(y(t), t), t, 0)", &mut ctx);
    let subbed = matsym::subs::subs_map_ctx(
        &lteqn,
        &[
            (old_l, Expr::sym("Y")),
            (old_y0, Expr::int(1)),
            (old_dy0, Expr::int(-3)),
        ],
        &mut ctx,
    )
    .unwrap();
    let sol_y = matsym::solve::solve_expr(&subbed, "Y", &matsym::solve::SolveOpts::default(), &ctx)
        .unwrap();
    assert_eq!(sol_y.0.len(), 1);
    let yt = matsym::laplace::ilaplace_expr(&sol_y.0[0], "s", &Expr::sym("t"), &ctx).unwrap();
    let expected = eval_expr("exp(-2*t)*(cos(3*t) - sin(3*t)/3)", &mut ctx);
    let diff = matsym::try_sub(&yt, &expected, &ctx.limits).unwrap();
    let simp =
        matsym::simplify::simplify_expr(&diff, &matsym::simplify::SimplifyOpts::default(), &ctx)
            .unwrap();
    assert!(simp.is_zero(), "got {}", matsym::to_matlab(&yt));
}

#[test]
fn sym4_t3_laplace_t_cube_sin() {
    assert_equiv("laplace(t^3*sin(t))", "(24*s*(s^2 - 1))/(s^2 + 1)^4");
}

#[test]
fn sym4_t3_ilaplace_matrix_shape_preserved() {
    let mut ctx = Context::default();
    let a = eval_str("ilaplace([1/s; 1/s^2; 1/s^3])", &mut ctx).unwrap();
    let exp = eval_str("[1; t; t^2/2]", &mut ctx).unwrap();
    assert_eq!(a.dims, vec![3, 1]);
    assert_eq!(a, exp);
}

#[test]
fn sym4_t3_laplace_matrix_shape_preserved() {
    let mut ctx = Context::default();
    let a = eval_str("laplace([1; t; t^2])", &mut ctx).unwrap();
    let exp = eval_str("[1/s; 1/s^2; 2/s^3]", &mut ctx).unwrap();
    assert_eq!(a.dims, vec![3, 1]);
    assert_eq!(a, exp);
}
