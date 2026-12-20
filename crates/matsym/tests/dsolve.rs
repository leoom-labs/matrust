//! Unit tests for o1 stage 3: `dsolve` and `odeToVectorField`.
//! Every ODE solution is verified by substituting back into the ODE and conditions (residual 0)
//! as well as checking form/constants/warnings/errors.

use std::sync::atomic::Ordering;

use matsym::diff::derivative_n;
use matsym::dsolve::NO_SOLUTION;
use matsym::funcs::{self, Arg};
use matsym::simplify::{SimplifyOpts, simplify_expr};
use matsym::subs::subs_map;
use matsym::{Context, Expr, Node, RelOp, SymArray, array_rows, eval_str, to_matlab};

fn call_dsolve(
    args: &[Arg],
    nargout: usize,
    ctx: &mut Context,
) -> Result<Vec<Arg>, matsym::SymError> {
    funcs::call("dsolve", args, nargout, ctx).expect("dsolve registered")
}

fn call_vf(args: &[Arg], nargout: usize, ctx: &mut Context) -> Result<Vec<Arg>, matsym::SymError> {
    funcs::call("odeToVectorField", args, nargout, ctx).expect("odeToVectorField registered")
}

fn sym_arg(s: &str, ctx: &mut Context) -> Arg {
    Arg::Sym(eval_str(s, ctx).unwrap_or_else(|e| panic!("eval_str({s}): {e}")))
}

fn dsolve1(ode: &str) -> Expr {
    let mut ctx = Context::default();
    let a = sym_arg(ode, &mut ctx);
    let out = call_dsolve(&[a], 1, &mut ctx).unwrap_or_else(|e| panic!("dsolve({ode}): {e}"));
    assert!(
        ctx.warnings.is_empty(),
        "unexpected warnings for {ode}: {:?}",
        ctx.warnings
    );
    let Arg::Sym(arr) = &out[0] else {
        panic!("expected sym for {ode}");
    };
    assert_eq!(
        arr.numel(),
        1,
        "expected 1 solution for {ode}, got {}",
        array_rows(arr).join("; ")
    );
    arr.data[0].clone()
}

fn dsolve_ic(ode: &str, cond: &str) -> Expr {
    let mut ctx = Context::default();
    let a = sym_arg(ode, &mut ctx);
    let c = sym_arg(cond, &mut ctx);
    let out =
        call_dsolve(&[a, c], 1, &mut ctx).unwrap_or_else(|e| panic!("dsolve({ode}, {cond}): {e}"));
    assert!(
        ctx.warnings.is_empty(),
        "unexpected warnings for {ode}, {cond}: {:?}",
        ctx.warnings
    );
    let Arg::Sym(arr) = &out[0] else {
        panic!("expected sym");
    };
    assert_eq!(
        arr.numel(),
        1,
        "expected 1 solution for {ode} with {cond}, got {}",
        array_rows(arr).join("; ")
    );
    arr.data[0].clone()
}

/// Check that `sol(var)` satisfies `ode_text` by substituting `y(var)` and its derivatives.
fn check_ode_residual(ode_text: &str, dep: &str, var: &str, sol: &Expr) {
    let mut ctx = Context::default();
    let arr = eval_str(ode_text, &mut ctx).unwrap();
    let eq = &arr.data[0];
    let expr = match eq.node() {
        Node::Rel(RelOp::Eq, a, b) => matsym::sub(a, b),
        _ => eq.clone(),
    };
    let mut pairs = Vec::new();
    let base = Expr::call(dep, vec![Expr::sym(var)]);
    pairs.push((base.clone(), sol.clone()));
    for k in 1..=6usize {
        let mut args = vec![base.clone()];
        for _ in 0..k {
            args.push(Expr::sym(var));
        }
        let dk_sym = Expr::call("diff", args);
        let dk_val = derivative_n(sol, var, k as u64, &ctx).unwrap();
        pairs.push((dk_sym, dk_val));
    }
    // Replace higher derivatives first so base replacement doesn't corrupt diff(y(t), t)
    pairs.reverse();
    let res = subs_map(&expr, &pairs).unwrap();
    let opts = SimplifyOpts {
        ignore_analytic: true,
        ..SimplifyOpts::default()
    };
    let s = simplify_expr(&res, &opts, &ctx).unwrap();
    let s = if s.is_zero() {
        s
    } else {
        let rw = matsym::simplify::rewrite_expr(&s, "exp", &ctx).unwrap_or(s);
        simplify_expr(&rw, &opts, &ctx).unwrap()
    };
    assert!(
        s.is_zero(),
        "ODE {ode_text} not satisfied by {}:\n  residual = {}",
        to_matlab(sol),
        to_matlab(&s)
    );
}

fn check_val_at(sol: &Expr, var: &str, ord: u64, pt: &str, expected: &str) {
    let mut ctx = Context::default();
    let d = derivative_n(sol, var, ord, &ctx).unwrap();
    let pt_e = eval_str(pt, &mut ctx).unwrap().data[0].clone();
    let exp_e = eval_str(expected, &mut ctx).unwrap().data[0].clone();
    let got = subs_map(&d, &[(Expr::sym(var), pt_e)]).unwrap();
    let diff = matsym::sub(&got, &exp_e);
    let opts = SimplifyOpts {
        ignore_analytic: true,
        ..SimplifyOpts::default()
    };
    let s = simplify_expr(&diff, &opts, &ctx).unwrap();
    assert!(
        s.is_zero(),
        "D^{ord}({}) at {var}={pt}: expected {expected}, got {} (diff {})",
        to_matlab(sol),
        to_matlab(&got),
        to_matlab(&s)
    );
}

fn check_equiv(got: &Expr, want: &str) {
    let mut ctx = Context::default();
    let w = eval_str(want, &mut ctx).unwrap().data[0].clone();
    let diff = matsym::sub(got, &w);
    let opts = SimplifyOpts {
        ignore_analytic: true,
        ..SimplifyOpts::default()
    };
    let s = simplify_expr(&diff, &opts, &ctx).unwrap();
    assert!(
        s.is_zero(),
        "expected {want}, got {} (diff {})",
        to_matlab(got),
        to_matlab(&s)
    );
}

fn check_sys_residual(odes_text: &str, deps: &[&str], var: &str, sols: &[Expr]) {
    let mut ctx = Context::default();
    let arr = eval_str(odes_text, &mut ctx).unwrap();
    let mut pairs = Vec::new();
    for (dep, sol) in deps.iter().zip(sols) {
        let base = Expr::call(dep, vec![Expr::sym(var)]);
        for k in (1..=4usize).rev() {
            let mut args = vec![base.clone()];
            for _ in 0..k {
                args.push(Expr::sym(var));
            }
            let dk_val = derivative_n(sol, var, k as u64, &ctx).unwrap();
            pairs.push((Expr::call("diff", args), dk_val));
        }
        pairs.push((base, sol.clone()));
    }
    let opts = SimplifyOpts {
        ignore_analytic: true,
        ..SimplifyOpts::default()
    };
    for eq in arr.data.iter() {
        let expr = match eq.node() {
            Node::Rel(RelOp::Eq, a, b) => matsym::sub(a, b),
            _ => eq.clone(),
        };
        let res = subs_map(&expr, &pairs).unwrap();
        let s = simplify_expr(&res, &opts, &ctx).unwrap();
        assert!(
            s.is_zero(),
            "system ODE {} not satisfied:\n  residual = {}",
            to_matlab(eq),
            to_matlab(&s)
        );
    }
}

// ---- 1. MathWorks doc examples

#[test]
fn doc_first_order_ty() {
    let sol = dsolve1("diff(y(t), t) == t*y(t)");
    check_ode_residual("diff(y(t), t) == t*y(t)", "y", "t", &sol);
    assert!(to_matlab(&sol).contains("C1"), "got {}", to_matlab(&sol));
}

#[test]
fn doc_first_order_ty_ic() {
    let sol = dsolve_ic("diff(y(t), t) == t*y(t)", "y(0) == 2");
    check_equiv(&sol, "2*exp(t^2/2)");
}

#[test]
fn doc_second_order_ay() {
    let sol = dsolve1("diff(y(t), t, 2) == a*y(t)");
    check_ode_residual("diff(y(t), t, 2) == a*y(t)", "y", "t", &sol);
    let txt = to_matlab(&sol);
    assert!(txt.contains("C1") && txt.contains("C2"), "{txt}");
}

#[test]
fn doc_second_order_cos2t_ic() {
    let sol = dsolve_ic(
        "diff(y(t), t, 2) == cos(2*t) - y(t)",
        "[y(0) == 1, subs(diff(y(t), t), t, 0) == 0]",
    );
    check_ode_residual("diff(y(t), t, 2) == cos(2*t) - y(t)", "y", "t", &sol);
    check_val_at(&sol, "t", 0, "0", "1");
    check_val_at(&sol, "t", 1, "0", "0");
    check_equiv(&sol, "(4*cos(t))/3 - cos(2*t)/3");
}

#[test]
fn doc_cauchy_euler_example() {
    let ode = "2*x^2*diff(y(x), x, 2) + 3*x*diff(y(x), x) - y(x) == 0";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "x", &sol);
    let txt = to_matlab(&sol);
    assert!(txt.contains("C1") && txt.contains("C2"), "{txt}");
}

#[test]
fn doc_system_complex_eigenvalues_struct() {
    let mut ctx = Context::default();
    let odes = sym_arg(
        "[diff(u(t), t) == 3*u(t) + 4*v(t); diff(v(t), t) == -4*u(t) + 3*v(t)]",
        &mut ctx,
    );
    let out = call_dsolve(&[odes], 1, &mut ctx).unwrap();
    let Arg::Struct(fields) = &out[0] else {
        panic!("expected struct");
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].0, "u");
    assert_eq!(fields[1].0, "v");
    let Arg::Sym(u) = &fields[0].1 else { panic!() };
    let Arg::Sym(v) = &fields[1].1 else { panic!() };
    check_sys_residual(
        "[diff(u(t), t) == 3*u(t) + 4*v(t); diff(v(t), t) == -4*u(t) + 3*v(t)]",
        &["u", "v"],
        "t",
        &[u.data[0].clone(), v.data[0].clone()],
    );
    // Must be real exp*sin/cos form (no 1i)
    let ut = to_matlab(&u.data[0]);
    let vt = to_matlab(&v.data[0]);
    assert!(
        !ut.contains('i') || ut.contains("sin"),
        "u should be real trig: {ut}"
    );
    assert!(
        !ut.contains("1i") && !vt.contains("1i"),
        "complex i leaked: u={ut}, v={vt}"
    );
}

#[test]
fn doc_system_complex_eigenvalues_ic() {
    let mut ctx = Context::default();
    let odes = sym_arg(
        "[diff(u(t), t) == 3*u(t) + 4*v(t); diff(v(t), t) == -4*u(t) + 3*v(t)]",
        &mut ctx,
    );
    let conds = sym_arg("[u(0) == 0, v(0) == 1]", &mut ctx);
    let out = call_dsolve(&[odes, conds], 2, &mut ctx).unwrap();
    let Arg::Sym(u) = &out[0] else { panic!() };
    let Arg::Sym(v) = &out[1] else { panic!() };
    check_equiv(&u.data[0], "exp(3*t)*sin(4*t)");
    check_equiv(&v.data[0], "exp(3*t)*cos(4*t)");
}

// ---- 2. Pure integration and bare expressions (= 0)

#[test]
fn pure_integration_first_order() {
    let sol = dsolve1("diff(y(t), t) == sin(t)");
    check_ode_residual("diff(y(t), t) == sin(t)", "y", "t", &sol);
}

#[test]
fn pure_integration_second_order_ic() {
    let sol = dsolve_ic(
        "diff(y(t), t, 2) == 6*t",
        "[y(0) == 1, subs(diff(y(t), t), t, 0) == 2]",
    );
    check_equiv(&sol, "t^3 + 2*t + 1");
}

#[test]
fn pure_integration_third_order() {
    let sol = dsolve_ic(
        "diff(y(t), t, 3) == 6",
        "[y(0) == 1, subs(diff(y(t), t), t, 0) == 2, subs(diff(y(t), t, 2), t, 0) == 4]",
    );
    check_equiv(&sol, "t^3 + 2*t^2 + 2*t + 1");
}

#[test]
fn bare_expression_equals_zero() {
    let sol = dsolve_ic("diff(y(t), t) - 3*y(t)", "y(0) == 5");
    check_equiv(&sol, "5*exp(3*t)");
}

// ---- 3. First-order separable ODEs

#[test]
fn separable_exponential_growth() {
    let sol = dsolve_ic("diff(y(t), t) == k*y(t)", "y(0) == y0");
    check_equiv(&sol, "y0*exp(k*t)");
}

#[test]
fn separable_quadratic_ic_nonzero() {
    let sol = dsolve_ic("diff(y(t), t) == y(t)^2", "y(0) == 1");
    check_equiv(&sol, "-1/(t - 1)");
}

#[test]
fn separable_quadratic_ic_equilibrium_zero() {
    let sol = dsolve_ic("diff(y(t), t) == y(t)^2", "y(0) == 0");
    check_equiv(&sol, "0");
}

#[test]
fn separable_product_ty() {
    let ode = "diff(y(x), x) == (x + 1)*(y(x) + 1)";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "x", &sol);
}

#[test]
fn separable_expanded_factorable() {
    let ode = "diff(y(x), x) == x*y(x) + x + y(x) + 1";
    let sol = dsolve_ic(ode, "y(0) == 1");
    check_ode_residual(ode, "y", "x", &sol);
    check_val_at(&sol, "x", 0, "0", "1");
}

#[test]
fn separable_circle_two_branches() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(x), x) == -x/y(x)", &mut ctx);
    let out = call_dsolve(&[ode], 1, &mut ctx).unwrap();
    let Arg::Sym(arr) = &out[0] else { panic!() };
    assert!(!arr.is_empty());
    for s in arr.data.iter() {
        check_ode_residual("diff(y(x), x) == -x/y(x)", "y", "x", s);
    }
}

#[test]
fn separable_circle_ic_positive() {
    let sol = dsolve_ic("diff(y(x), x) == -x/y(x)", "y(0) == 3");
    check_equiv(&sol, "sqrt(9 - x^2)");
}

#[test]
fn separable_atan_tan() {
    let sol = dsolve_ic("diff(y(x), x) == 1 + y(x)^2", "y(0) == 0");
    check_ode_residual("diff(y(x), x) == 1 + y(x)^2", "y", "x", &sol);
    check_val_at(&sol, "x", 0, "0", "0");
}

#[test]
fn separable_exp_sum() {
    let sol = dsolve_ic("diff(y(t), t) == exp(t - y(t))", "y(0) == 0");
    check_ode_residual("diff(y(t), t) == exp(t - y(t))", "y", "t", &sol);
    check_val_at(&sol, "t", 0, "0", "0");
}

#[test]
fn separable_logistic() {
    let sol = dsolve_ic("diff(y(t), t) == y(t)*(1 - y(t))", "y(0) == 1/2");
    check_ode_residual("diff(y(t), t) == y(t)*(1 - y(t))", "y", "t", &sol);
    check_val_at(&sol, "t", 0, "0", "1/2");
}

// ---- 4. First-order linear ODEs (integrating factor)

#[test]
fn linear_first_order_const() {
    let sol = dsolve_ic("diff(y(t), t) + 2*y(t) == exp(-t)", "y(0) == 1");
    check_equiv(&sol, "exp(-t)");
}

#[test]
fn linear_first_order_variable_coeff() {
    let sol = dsolve_ic("t*diff(y(t), t) + y(t) == t^2", "y(1) == 1");
    check_equiv(&sol, "t^2/3 + 2/(3*t)");
}

#[test]
fn linear_first_order_trig_coeff() {
    let ode = "diff(y(x), x) + y(x)/x == sin(x)/x";
    let sol = dsolve_ic(ode, "y(pi) == 0");
    check_ode_residual(ode, "y", "x", &sol);
    check_val_at(&sol, "x", 0, "pi", "0");
}

#[test]
fn linear_first_order_exp_coeff() {
    let ode = "diff(y(t), t) + 2*t*y(t) == t";
    let sol = dsolve_ic(ode, "y(0) == 1");
    check_equiv(&sol, "1/2 + exp(-t^2)/2");
}

// ---- 5. Bernoulli ODEs

#[test]
fn bernoulli_const_coeff() {
    let ode = "diff(y(t), t) + y(t) == y(t)^2";
    let sol = dsolve_ic(ode, "y(0) == 1/2");
    check_ode_residual(ode, "y", "t", &sol);
    check_val_at(&sol, "t", 0, "0", "1/2");
}

#[test]
fn bernoulli_variable_coeff() {
    let ode = "diff(y(x), x) - y(x)/x == x*y(x)^2";
    let sol = dsolve_ic(ode, "y(1) == 1");
    check_ode_residual(ode, "y", "x", &sol);
    check_val_at(&sol, "x", 0, "1", "1");
}

#[test]
fn bernoulli_cube() {
    let ode = "diff(y(t), t) + y(t) == t*y(t)^3";
    let mut ctx = Context::default();
    let a = sym_arg(ode, &mut ctx);
    let out = call_dsolve(&[a], 1, &mut ctx).unwrap();
    let Arg::Sym(arr) = &out[0] else { panic!() };
    assert!(!arr.is_empty());
    for s in arr.data.iter() {
        check_ode_residual(ode, "y", "t", s);
    }
}

#[test]
fn bernoulli_negative_exponent() {
    let ode = "diff(y(x), x) + y(x) == exp(x)/y(x)";
    let sol = dsolve_ic(ode, "y(0) == 1");
    check_ode_residual(ode, "y", "x", &sol);
    check_val_at(&sol, "x", 0, "0", "1");
}

// ---- 6. Exact ODEs (and integrating factors)

#[test]
fn exact_polynomial() {
    let ode = "2*x*y(x) + 1 + (x^2 + 2*y(x))*diff(y(x), x) == 0";
    let sol = dsolve_ic(ode, "y(0) == 1");
    check_ode_residual(ode, "y", "x", &sol);
    check_val_at(&sol, "x", 0, "0", "1");
}

#[test]
fn exact_trig_linear_in_y() {
    let ode = "cos(x)*y(x) + 2*x + sin(x)*diff(y(x), x) == 0";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "x", &sol);
}

#[test]
fn exact_with_integrating_factor_t() {
    // (2*x*y + y^2) + (x^2 + 2*x*y)*y' = 0 is already exact;
    // multiply by 1/x: (2*y + y^2/x) + (x + 2*y)*y' = 0 needs mu(x) = x!
    let ode = "(2*y(x) + y(x)^2/x) + (x + 2*y(x))*diff(y(x), x) == 0";
    let sol = dsolve_ic(ode, "y(1) == 1");
    check_ode_residual(ode, "y", "x", &sol);
    check_val_at(&sol, "x", 0, "1", "1");
}

#[test]
fn exact_with_integrating_factor_y() {
    // M = y, N = 2*x - y => (N_x - M_y)/M = (2 - 1)/y = 1/y => mu(y) = y => M = y^2, N = 2*x*y - y^2
    // Psi = x*y^2 - y^3/3 = C1 (implicit test!)
    let mut ctx = Context::default();
    let ode = sym_arg("y(x) + (2*x - y(x))*diff(y(x), x) == 0", &mut ctx);
    let out = call_dsolve(
        &[ode, Arg::Text("Implicit".into()), Arg::logical(true)],
        1,
        &mut ctx,
    )
    .unwrap();
    let Arg::Sym(arr) = &out[0] else { panic!() };
    assert_eq!(arr.numel(), 1);
    let txt = to_matlab(&arr.data[0]);
    assert!(txt.contains("=="), "expected implicit equation, got {txt}");
}

// ---- 7. Homogeneous 1st-order ODEs

#[test]
fn homogeneous_simple_ratio() {
    let ode = "diff(y(x), x) == (x + y(x))/x";
    let sol = dsolve_ic(ode, "y(1) == 2");
    check_equiv(&sol, "x*(log(x) + 2)");
}

#[test]
fn homogeneous_exp_ratio() {
    let ode = "x*diff(y(x), x) == y(x) + x*exp(-y(x)/x)";
    let sol = dsolve_ic(ode, "y(1) == 0");
    check_ode_residual(ode, "y", "x", &sol);
    check_val_at(&sol, "x", 0, "1", "0");
}

#[test]
fn homogeneous_quadratic() {
    let ode = "diff(y(x), x) == (x^2 + y(x)^2)/(x*y(x))";
    let sol = dsolve_ic(ode, "y(1) == 2");
    check_ode_residual(ode, "y", "x", &sol);
    check_val_at(&sol, "x", 0, "1", "2");
}

#[test]
fn homogeneous_y_over_x() {
    let sol = dsolve_ic("diff(y(x), x) == y(x)/x", "y(2) == 6");
    check_equiv(&sol, "3*x");
}

// ---- 8. Constant-coefficient linear ODEs (any order)

#[test]
fn const_coeff_2nd_distinct_real() {
    let ode = "diff(y(t), t, 2) - 3*diff(y(t), t) + 2*y(t) == 0";
    let sol = dsolve_ic(ode, "[y(0) == 1, subs(diff(y(t), t), t, 0) == 0]");
    check_equiv(&sol, "2*exp(t) - exp(2*t)");
}

#[test]
fn const_coeff_2nd_repeated_real() {
    let ode = "diff(y(t), t, 2) - 2*diff(y(t), t) + y(t) == 0";
    let sol = dsolve_ic(ode, "[y(0) == 1, subs(diff(y(t), t), t, 0) == 3]");
    check_equiv(&sol, "exp(t) + 2*t*exp(t)");
}

#[test]
fn const_coeff_2nd_pure_imag_real_trig_form() {
    let ode = "diff(y(t), t, 2) + 4*y(t) == 0";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "t", &sol);
    let txt = to_matlab(&sol);
    assert!(
        txt.contains("cos(2*t)") && txt.contains("sin(2*t)"),
        "{txt}"
    );
    assert!(!txt.contains("1i"), "{txt}");
}

#[test]
fn const_coeff_2nd_damped_complex_real_form() {
    let ode = "diff(y(t), t, 2) + 2*diff(y(t), t) + 5*y(t) == 0";
    let sol = dsolve_ic(ode, "[y(0) == 1, subs(diff(y(t), t), t, 0) == 1]");
    check_equiv(&sol, "exp(-t)*(cos(2*t) + sin(2*t))");
}

#[test]
fn const_coeff_2nd_symbolic_omega() {
    let ode = "diff(y(t), t, 2) + w^2*y(t) == 0";
    let sol = dsolve_ic(ode, "[y(0) == 1, subs(diff(y(t), t), t, 0) == 0]");
    check_equiv(&sol, "cos(w*t)");
}

#[test]
fn const_coeff_3rd_distinct_roots() {
    let ode = "diff(y(t), t, 3) - 6*diff(y(t), t, 2) + 11*diff(y(t), t) - 6*y(t) == 0";
    let sol = dsolve_ic(
        ode,
        "[y(0) == 1, subs(diff(y(t), t), t, 0) == 2, subs(diff(y(t), t, 2), t, 0) == 5]",
    );
    check_ode_residual(ode, "y", "t", &sol);
    check_val_at(&sol, "t", 0, "0", "1");
    check_val_at(&sol, "t", 1, "0", "2");
    check_val_at(&sol, "t", 2, "0", "5");
}

#[test]
fn const_coeff_3rd_triple_root() {
    let ode = "diff(y(t), t, 3) - 3*diff(y(t), t, 2) + 3*diff(y(t), t) - y(t) == 0";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "t", &sol);
    let txt = to_matlab(&sol);
    assert!(
        txt.contains("C1") && txt.contains("C2") && txt.contains("C3"),
        "{txt}"
    );
}

#[test]
fn const_coeff_4th_repeated_complex() {
    let ode = "diff(y(t), t, 4) + 2*diff(y(t), t, 2) + y(t) == 0";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "t", &sol);
    let txt = to_matlab(&sol);
    assert!(
        txt.contains("cos(t)") && txt.contains("sin(t)") && !txt.contains("1i"),
        "{txt}"
    );
}

// ---- 9. Undetermined coefficients & Variation of parameters

#[test]
fn uc_polynomial_rhs() {
    let ode = "diff(y(t), t, 2) + y(t) == t^2 + 1";
    let sol = dsolve_ic(ode, "[y(0) == 0, subs(diff(y(t), t), t, 0) == 0]");
    check_equiv(&sol, "t^2 - 1 + cos(t)");
}

#[test]
fn uc_resonant_exponential() {
    let ode = "diff(y(t), t, 2) - y(t) == exp(t)";
    let sol = dsolve_ic(ode, "[y(0) == 0, subs(diff(y(t), t), t, 0) == 0]");
    check_ode_residual(ode, "y", "t", &sol);
    check_val_at(&sol, "t", 0, "0", "0");
    check_val_at(&sol, "t", 1, "0", "0");
}

#[test]
fn uc_resonant_trig() {
    let ode = "diff(y(t), t, 2) + y(t) == cos(t)";
    let sol = dsolve_ic(ode, "[y(0) == 0, subs(diff(y(t), t), t, 0) == 0]");
    check_equiv(&sol, "(t*sin(t))/2");
}

#[test]
fn uc_damped_exp_trig_rhs() {
    let ode = "diff(y(t), t, 2) + 4*y(t) == exp(-t)*sin(t)";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "t", &sol);
}

#[test]
fn uc_hyperbolic_rhs() {
    let ode = "diff(y(t), t, 2) - 4*y(t) == sinh(t)";
    let sol = dsolve_ic(ode, "[y(0) == 0, subs(diff(y(t), t), t, 0) == 0]");
    check_ode_residual(ode, "y", "t", &sol);
    check_val_at(&sol, "t", 0, "0", "0");
    check_val_at(&sol, "t", 1, "0", "0");
}

#[test]
fn uc_sum_of_forcings() {
    let ode = "diff(y(t), t, 2) - y(t) == t + exp(2*t) + sin(t)";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "t", &sol);
}

#[test]
fn vop_secant_rhs() {
    let ode = "diff(y(t), t, 2) + y(t) == sec(t)";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "t", &sol);
}

#[test]
fn vop_exp_over_t_rhs() {
    let ode = "diff(y(t), t, 2) - 2*diff(y(t), t) + y(t) == exp(t)/t";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "t", &sol);
}

// ---- 10. Boundary value problems & mixed/underdetermined/overdetermined conditions

#[test]
fn bvp_sine_two_point() {
    let ode = "diff(y(x), x, 2) + y(x) == 0";
    let sol = dsolve_ic(ode, "[y(0) == 0, y(pi/2) == 1]");
    check_equiv(&sol, "sin(x)");
}

#[test]
fn bvp_robin_condition() {
    let ode = "diff(y(t), t, 2) - y(t) == 0";
    let sol = dsolve_ic(
        ode,
        "[y(0) + subs(diff(y(t), t), t, 0) == 2, y(0) - subs(diff(y(t), t), t, 0) == 0]",
    );
    check_equiv(&sol, "exp(t)");
}

#[test]
fn underdetermined_single_ic_second_order() {
    let ode = "diff(y(t), t, 2) + y(t) == 0";
    let sol = dsolve_ic(ode, "y(0) == 3");
    check_ode_residual(ode, "y", "t", &sol);
    check_val_at(&sol, "t", 0, "0", "3");
}

#[test]
fn overdetermined_consistent_ic() {
    let ode = "diff(y(t), t) == 0";
    let sol = dsolve_ic(ode, "[y(0) == 5, y(1) == 5]");
    check_equiv(&sol, "5");
}

#[test]
fn overdetermined_inconsistent_ic_warns_empty() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == 0", &mut ctx);
    let conds = sym_arg("[y(0) == 5, y(1) == 6]", &mut ctx);
    let out = call_dsolve(&[ode, conds], 1, &mut ctx).unwrap();
    let Arg::Sym(arr) = &out[0] else { panic!() };
    assert!(arr.is_empty());
    assert_eq!(arr.dims, vec![0, 1]);
    assert!(ctx.warnings.iter().any(|w| w == NO_SOLUTION));
}

// ---- 11. Cauchy-Euler ODEs

#[test]
fn cauchy_euler_distinct_real_ic() {
    let ode = "x^2*diff(y(x), x, 2) - 2*x*diff(y(x), x) + 2*y(x) == 0";
    let sol = dsolve_ic(ode, "[y(1) == 3, subs(diff(y(x), x), x, 1) == 4]");
    check_equiv(&sol, "x^2 + 2*x");
}

#[test]
fn cauchy_euler_repeated_root() {
    let ode = "x^2*diff(y(x), x, 2) + 3*x*diff(y(x), x) + y(x) == 0";
    let sol = dsolve_ic(ode, "[y(1) == 1, subs(diff(y(x), x), x, 1) == 0]");
    check_equiv(&sol, "(log(x) + 1)/x");
}

#[test]
fn cauchy_euler_complex_roots() {
    let ode = "x^2*diff(y(x), x, 2) + x*diff(y(x), x) + y(x) == 0";
    let sol = dsolve_ic(ode, "[y(1) == 1, subs(diff(y(x), x), x, 1) == 0]");
    check_equiv(&sol, "cos(log(x))");
}

#[test]
fn cauchy_euler_inhomogeneous() {
    let ode = "x^2*diff(y(x), x, 2) - 2*x*diff(y(x), x) + 2*y(x) == x^3";
    let sol = dsolve_ic(ode, "[y(1) == 0, subs(diff(y(x), x), x, 1) == 0]");
    check_ode_residual(ode, "y", "x", &sol);
    check_val_at(&sol, "x", 0, "1", "0");
    check_val_at(&sol, "x", 1, "1", "0");
}

#[test]
fn cauchy_euler_third_order() {
    let ode = "x^3*diff(y(x), x, 3) + 3*x^2*diff(y(x), x, 2) + x*diff(y(x), x) == 0";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "x", &sol);
}

// ---- 12. Reducible 2nd-order ODE

#[test]
fn reducible_second_order_missing_y() {
    let ode = "diff(y(t), t, 2) == diff(y(t), t)^2";
    let sol = dsolve1(ode);
    check_ode_residual(ode, "y", "t", &sol);
}

#[test]
fn reducible_second_order_missing_y_integrable() {
    let ode = "t*diff(y(t), t, 2) + diff(y(t), t) == 0";
    let sol = dsolve_ic(ode, "[y(1) == 2, subs(diff(y(t), t), t, 1) == 3]");
    check_equiv(&sol, "3*log(t) + 2");
}

// ---- 13. Systems of ODEs

#[test]
fn system_2x2_real_distinct_ic() {
    let mut ctx = Context::default();
    let odes = sym_arg(
        "[diff(u(t), t) == u(t) + 2*v(t); diff(v(t), t) == 3*u(t) + 2*v(t)]",
        &mut ctx,
    );
    let conds = sym_arg("[u(0) == 1, v(0) == 0]", &mut ctx);
    let out = call_dsolve(&[odes, conds], 2, &mut ctx).unwrap();
    let Arg::Sym(u) = &out[0] else { panic!() };
    let Arg::Sym(v) = &out[1] else { panic!() };
    check_sys_residual(
        "[diff(u(t), t) == u(t) + 2*v(t); diff(v(t), t) == 3*u(t) + 2*v(t)]",
        &["u", "v"],
        "t",
        &[u.data[0].clone(), v.data[0].clone()],
    );
    check_val_at(&u.data[0], "t", 0, "0", "1");
    check_val_at(&v.data[0], "t", 0, "0", "0");
}

#[test]
fn system_2x2_defective_jordan_block() {
    let mut ctx = Context::default();
    let odes = sym_arg(
        "[diff(u(t), t) == 2*u(t) + v(t); diff(v(t), t) == 2*v(t)]",
        &mut ctx,
    );
    let conds = sym_arg("[u(0) == 1, v(0) == 3]", &mut ctx);
    let out = call_dsolve(&[odes, conds], 2, &mut ctx).unwrap();
    let Arg::Sym(u) = &out[0] else { panic!() };
    let Arg::Sym(v) = &out[1] else { panic!() };
    check_equiv(&u.data[0], "exp(2*t)*(3*t + 1)");
    check_equiv(&v.data[0], "3*exp(2*t)");
}

#[test]
fn system_2x2_inhomogeneous() {
    let mut ctx = Context::default();
    let odes = sym_arg(
        "[diff(u(t), t) == v(t); diff(v(t), t) == -u(t) + 1]",
        &mut ctx,
    );
    let conds = sym_arg("[u(0) == 0, v(0) == 0]", &mut ctx);
    let out = call_dsolve(&[odes, conds], 2, &mut ctx).unwrap();
    let Arg::Sym(u) = &out[0] else { panic!() };
    let Arg::Sym(v) = &out[1] else { panic!() };
    check_equiv(&u.data[0], "1 - cos(t)");
    check_equiv(&v.data[0], "sin(t)");
}

#[test]
fn system_3x3_linear() {
    let mut ctx = Context::default();
    let odes = sym_arg(
        "[diff(x(t), t) == x(t); diff(y(t), t) == x(t) + 2*y(t); diff(z(t), t) == y(t) + 3*z(t)]",
        &mut ctx,
    );
    let conds = sym_arg("[x(0) == 1, y(0) == 0, z(0) == 0]", &mut ctx);
    let out = call_dsolve(&[odes, conds], 3, &mut ctx).unwrap();
    let Arg::Sym(x) = &out[0] else { panic!() };
    let Arg::Sym(y) = &out[1] else { panic!() };
    let Arg::Sym(z) = &out[2] else { panic!() };
    check_sys_residual(
        "[diff(x(t), t) == x(t); diff(y(t), t) == x(t) + 2*y(t); diff(z(t), t) == y(t) + 3*z(t)]",
        &["x", "y", "z"],
        "t",
        &[x.data[0].clone(), y.data[0].clone(), z.data[0].clone()],
    );
    check_val_at(&x.data[0], "t", 0, "0", "1");
    check_val_at(&y.data[0], "t", 0, "0", "0");
    check_val_at(&z.data[0], "t", 0, "0", "0");
}

#[test]
fn system_higher_order_coupled() {
    let mut ctx = Context::default();
    let odes = sym_arg(
        "[diff(u(t), t, 2) == -u(t); diff(v(t), t) == u(t)]",
        &mut ctx,
    );
    let conds = sym_arg(
        "[u(0) == 0, subs(diff(u(t), t), t, 0) == 1, v(0) == 0]",
        &mut ctx,
    );
    let out = call_dsolve(&[odes, conds], 2, &mut ctx).unwrap();
    let Arg::Sym(u) = &out[0] else { panic!() };
    let Arg::Sym(v) = &out[1] else { panic!() };
    check_equiv(&u.data[0], "sin(t)");
    check_equiv(&v.data[0], "1 - cos(t)");
}

#[test]
fn system_triangular_variable_coeff() {
    let mut ctx = Context::default();
    let odes = sym_arg(
        "[diff(u(t), t) == t*u(t); diff(v(t), t) == v(t) + 1]",
        &mut ctx,
    );
    let conds = sym_arg("[u(0) == 2, v(0) == 0]", &mut ctx);
    let out = call_dsolve(&[odes, conds], 2, &mut ctx).unwrap();
    let Arg::Sym(u) = &out[0] else { panic!() };
    let Arg::Sym(v) = &out[1] else { panic!() };
    check_equiv(&u.data[0], "2*exp(t^2/2)");
    check_equiv(&v.data[0], "exp(t) - 1");
}

#[test]
fn system_separate_equation_arguments() {
    let mut ctx = Context::default();
    let eq1 = sym_arg("diff(u(t), t) == u(t)", &mut ctx);
    let eq2 = sym_arg("diff(v(t), t) == 2*v(t)", &mut ctx);
    let c1 = sym_arg("u(0) == 3", &mut ctx);
    let c2 = sym_arg("v(0) == 4", &mut ctx);
    let out = call_dsolve(&[eq1, eq2, c1, c2], 2, &mut ctx).unwrap();
    let Arg::Sym(u) = &out[0] else { panic!() };
    let Arg::Sym(v) = &out[1] else { panic!() };
    check_equiv(&u.data[0], "3*exp(t)");
    check_equiv(&v.data[0], "4*exp(2*t)");
}

// ---- 14. Options, warnings, errors, constant collisions, cancellation

#[test]
fn option_implicit_doc_example() {
    let mut ctx = Context::default();
    let ode = sym_arg(
        "diff(y(x), x) == (x - exp(-x))/(y(x) + exp(y(x)))",
        &mut ctx,
    );
    let out = call_dsolve(
        &[ode, Arg::Text("Implicit".into()), Arg::logical(true)],
        1,
        &mut ctx,
    )
    .unwrap();
    let Arg::Sym(arr) = &out[0] else { panic!() };
    assert_eq!(arr.numel(), 1);
    let txt = to_matlab(&arr.data[0]);
    assert!(
        txt.contains("==") && txt.contains("exp(y(x))") && txt.contains("C1"),
        "{txt}"
    );
}

#[test]
fn option_implicit_with_ic() {
    let mut ctx = Context::default();
    let ode = sym_arg(
        "diff(y(x), x) == (x - exp(-x))/(y(x) + exp(y(x)))",
        &mut ctx,
    );
    let cond = sym_arg("y(0) == 0", &mut ctx);
    let out = call_dsolve(
        &[ode, cond, Arg::Text("Implicit".into()), Arg::logical(true)],
        1,
        &mut ctx,
    )
    .unwrap();
    let Arg::Sym(arr) = &out[0] else { panic!() };
    assert_eq!(arr.numel(), 1);
    let txt = to_matlab(&arr.data[0]);
    assert!(txt.contains("==") && !txt.contains("C1"), "{txt}");
}

#[test]
fn option_implicit_on_system_errors() {
    let mut ctx = Context::default();
    let odes = sym_arg("[diff(u(t), t) == v(t); diff(v(t), t) == -u(t)]", &mut ctx);
    let err = call_dsolve(
        &[odes, Arg::Text("Implicit".into()), Arg::logical(true)],
        1,
        &mut ctx,
    )
    .unwrap_err();
    assert!(err.to_string().contains("Implicit"), "{err}");
}

#[test]
fn option_expansion_point_errors() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == y(t)", &mut ctx);
    let err = call_dsolve(
        &[
            ode,
            Arg::Text("ExpansionPoint".into()),
            Arg::scalar_f64(0.0),
        ],
        1,
        &mut ctx,
    )
    .unwrap_err();
    assert!(err.to_string().contains("ExpansionPoint"), "{err}");
}

#[test]
fn option_max_degree_cubic() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t, 3) == 2*y(t)", &mut ctx);
    // MaxDegree = 2 -> root(...) objects in exponentials
    let out2 = call_dsolve(
        &[
            ode.clone(),
            Arg::Text("MaxDegree".into()),
            Arg::scalar_f64(2.0),
        ],
        1,
        &mut ctx,
    )
    .unwrap();
    let Arg::Sym(a2) = &out2[0] else { panic!() };
    assert!(
        to_matlab(&a2.data[0]).contains("root("),
        "{}",
        to_matlab(&a2.data[0])
    );

    // MaxDegree = 3 -> explicit radical cube roots, no root(...)
    let out3 = call_dsolve(
        &[ode, Arg::Text("MaxDegree".into()), Arg::scalar_f64(3.0)],
        1,
        &mut ctx,
    )
    .unwrap();
    let Arg::Sym(a3) = &out3[0] else { panic!() };
    let t3 = to_matlab(&a3.data[0]);
    assert!(!t3.contains("root("), "{t3}");
    check_ode_residual("diff(y(t), t, 3) == 2*y(t)", "y", "t", &a3.data[0]);
}

#[test]
fn option_ignore_analytic_constraints() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == t*y(t)", &mut ctx);
    let out = call_dsolve(
        &[
            ode,
            Arg::Text("IgnoreAnalyticConstraints".into()),
            Arg::logical(true),
        ],
        1,
        &mut ctx,
    )
    .unwrap();
    let Arg::Sym(a) = &out[0] else { panic!() };
    check_ode_residual("diff(y(t), t) == t*y(t)", "y", "t", &a.data[0]);
}

#[test]
fn option_invalid_name_errors() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == y(t)", &mut ctx);
    let err = call_dsolve(
        &[ode, Arg::Text("BogusOpt".into()), Arg::logical(true)],
        1,
        &mut ctx,
    )
    .unwrap_err();
    assert!(err.to_string().contains("Invalid option"), "{err}");
}

#[test]
fn unsolvable_ode_warns_and_returns_empty() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == sin(t*y(t)) + y(t)^5", &mut ctx);
    let out = call_dsolve(&[ode], 1, &mut ctx).unwrap();
    let Arg::Sym(arr) = &out[0] else { panic!() };
    assert!(arr.is_empty());
    assert_eq!(arr.dims, vec![0, 1]);
    assert!(
        ctx.warnings.iter().any(|w| w == NO_SOLUTION),
        "warnings: {:?}",
        ctx.warnings
    );
}

#[test]
fn pde_rejected_explicitly() {
    let mut ctx = Context::default();
    let pde = sym_arg("diff(u(x, y), x) == diff(u(x, y), y)", &mut ctx);
    let err = call_dsolve(&[pde], 1, &mut ctx).unwrap_err();
    assert!(err.to_string().contains("Partial differential"), "{err}");
}

#[test]
fn non_ode_rejected_explicitly() {
    let mut ctx = Context::default();
    let a = sym_arg("x^2 + 1 == 0", &mut ctx);
    let err = call_dsolve(&[a], 1, &mut ctx).unwrap_err();
    assert!(
        err.to_string().contains("No differential equation"),
        "{err}"
    );
}

#[test]
fn user_c1_parameter_not_clobbered() {
    let ode = "diff(y(t), t) == C1*y(t)";
    let sol = dsolve1(ode);
    let txt = to_matlab(&sol);
    assert!(txt.contains("C2") && txt.contains("exp(C1*t)"), "{txt}");
    check_ode_residual(ode, "y", "t", &sol);
}

#[test]
fn cancel_flag_aborts_dsolve() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == y(t)", &mut ctx);
    ctx.cancel.store(true, Ordering::Relaxed);
    let err = call_dsolve(&[ode], 1, &mut ctx).unwrap_err();
    assert_eq!(err, matsym::SymError::Cancelled);
}

// ---- 15. odeToVectorField

#[test]
fn vf_van_der_pol_doc_example() {
    let mut ctx = Context::default();
    let ode = sym_arg(
        "diff(y(t), t, 2) == (1 - y(t)^2)*diff(y(t), t) - y(t)",
        &mut ctx,
    );
    let out = call_vf(&[ode], 2, &mut ctx).unwrap();
    let Arg::Sym(v) = &out[0] else { panic!() };
    let Arg::Sym(s) = &out[1] else { panic!() };
    assert_eq!(v.dims, vec![2, 1]);
    assert_eq!(s.dims, vec![2, 1]);
    assert_eq!(to_matlab(&v.data[0]), "Y[2]");
    assert_eq!(to_matlab(&s.data[0]), "y(t)");
    assert_eq!(to_matlab(&s.data[1]), "diff(y(t), t)");
    // Check V[2] == (1 - Y[1]^2)*Y[2] - Y[1]
    let y1 = Expr::sym("Y[1]");
    let y2 = Expr::sym("Y[2]");
    let want = matsym::sub(
        &matsym::mul(
            &matsym::sub(&Expr::int(1), &matsym::pow(&y1, &Expr::int(2))),
            &y2,
        ),
        &y1,
    );
    let diff = simplify_expr(
        &matsym::sub(&v.data[1], &want),
        &SimplifyOpts::default(),
        &ctx,
    )
    .unwrap();
    assert!(diff.is_zero(), "got V[2] = {}", to_matlab(&v.data[1]));
}

#[test]
fn vf_second_order_doc_t_y2() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t, 2) + y(t)^2*t == 3*t", &mut ctx);
    let out = call_vf(&[ode], 2, &mut ctx).unwrap();
    let Arg::Sym(v) = &out[0] else { panic!() };
    assert_eq!(v.dims, vec![2, 1]);
    assert_eq!(to_matlab(&v.data[0]), "Y[2]");
    let y1 = Expr::sym("Y[1]");
    let t = Expr::sym("t");
    let want = matsym::sub(
        &matsym::mul(&Expr::int(3), &t),
        &matsym::mul(&t, &matsym::pow(&y1, &Expr::int(2))),
    );
    let diff = simplify_expr(
        &matsym::sub(&v.data[1], &want),
        &SimplifyOpts::default(),
        &ctx,
    )
    .unwrap();
    assert!(diff.is_zero(), "got V[2] = {}", to_matlab(&v.data[1]));
}

#[test]
fn vf_third_order_ode() {
    let mut ctx = Context::default();
    let ode = sym_arg(
        "diff(y(t), t, 3) - 2*diff(y(t), t, 2) + y(t) == sin(t)",
        &mut ctx,
    );
    let out = call_vf(&[ode], 2, &mut ctx).unwrap();
    let Arg::Sym(v) = &out[0] else { panic!() };
    let Arg::Sym(s) = &out[1] else { panic!() };
    assert_eq!(v.dims, vec![3, 1]);
    assert_eq!(s.dims, vec![3, 1]);
    assert_eq!(to_matlab(&v.data[0]), "Y[2]");
    assert_eq!(to_matlab(&v.data[1]), "Y[3]");
    assert_eq!(to_matlab(&s.data[0]), "y(t)");
    assert_eq!(to_matlab(&s.data[1]), "diff(y(t), t)");
    assert_eq!(to_matlab(&s.data[2]), "diff(y(t), t, t)");
}

#[test]
fn vf_coupled_system_doc_example() {
    let mut ctx = Context::default();
    let eq1 = sym_arg("diff(g(t), t) == g(t) - f(t)", &mut ctx);
    let eq2 = sym_arg("diff(f(t), t, 2) == g(t) + f(t)", &mut ctx);
    let out = call_vf(&[eq1, eq2], 2, &mut ctx).unwrap();
    let Arg::Sym(v) = &out[0] else { panic!() };
    let Arg::Sym(s) = &out[1] else { panic!() };
    assert_eq!(v.dims, vec![3, 1]);
    assert_eq!(s.dims, vec![3, 1]);
    // Alphabetical: f (order 2: Y[1]=f, Y[2]=f'), g (order 1: Y[3]=g)
    assert_eq!(to_matlab(&s.data[0]), "f(t)");
    assert_eq!(to_matlab(&s.data[1]), "diff(f(t), t)");
    assert_eq!(to_matlab(&s.data[2]), "g(t)");
    assert_eq!(to_matlab(&v.data[0]), "Y[2]");
    // V[2] = f + g = Y[1] + Y[3], V[3] = g - f = Y[3] - Y[1]
    let y1 = Expr::sym("Y[1]");
    let y3 = Expr::sym("Y[3]");
    assert!(
        simplify_expr(
            &matsym::sub(&v.data[1], &matsym::add(&y1, &y3)),
            &SimplifyOpts::default(),
            &ctx
        )
        .unwrap()
        .is_zero()
    );
    assert!(
        simplify_expr(
            &matsym::sub(&v.data[2], &matsym::sub(&y3, &y1)),
            &SimplifyOpts::default(),
            &ctx
        )
        .unwrap()
        .is_zero()
    );
}

#[test]
fn vf_coupled_vector_input() {
    let mut ctx = Context::default();
    let eqs = sym_arg(
        "[diff(x(t), t, 2) == -x(t) + y(t); diff(y(t), t, 2) == x(t) - 2*y(t)]",
        &mut ctx,
    );
    let out = call_vf(&[eqs], 2, &mut ctx).unwrap();
    let Arg::Sym(v) = &out[0] else { panic!() };
    let Arg::Sym(s) = &out[1] else { panic!() };
    assert_eq!(v.dims, vec![4, 1]);
    assert_eq!(s.dims, vec![4, 1]);
    assert_eq!(to_matlab(&v.data[0]), "Y[2]");
    assert_eq!(to_matlab(&v.data[2]), "Y[4]");
}

#[test]
fn vf_first_order_single_ode() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == -2*y(t) + t", &mut ctx);
    let out = call_vf(&[ode], 1, &mut ctx).unwrap();
    let Arg::Sym(v) = &out[0] else { panic!() };
    assert_eq!(v.dims, vec![1, 1]);
    let want = matsym::sub(
        &Expr::sym("t"),
        &matsym::mul(&Expr::int(2), &Expr::sym("Y[1]")),
    );
    assert!(
        simplify_expr(
            &matsym::sub(&v.data[0], &want),
            &SimplifyOpts::default(),
            &ctx
        )
        .unwrap()
        .is_zero()
    );
}

#[test]
fn vf_dae_rejected() {
    let mut ctx = Context::default();
    let dae = sym_arg("[diff(x(t), t) == y(t); x(t) + y(t) == 1]", &mut ctx);
    let err = call_vf(&[dae], 1, &mut ctx).unwrap_err();
    assert!(err.to_string().contains("differential algebraic"), "{err}");
}

#[test]
fn vf_too_many_outputs_errors() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == y(t)", &mut ctx);
    let err = call_vf(&[ode], 3, &mut ctx).unwrap_err();
    assert!(err.to_string().contains("Too many output"), "{err}");
}

#[test]
fn vf_equation_count_mismatch_errors() {
    let mut ctx = Context::default();
    let eqs = sym_arg(
        "[diff(x(t), t) == y(t); diff(y(t), t) == x(t); diff(x(t), t) == 0]",
        &mut ctx,
    );
    let err = call_vf(&[eqs], 1, &mut ctx).unwrap_err();
    assert!(err.to_string().contains("number of equations"), "{err}");
}

#[test]
fn dsolve_too_many_outputs_single_ode_errors() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == y(t)", &mut ctx);
    let err = call_dsolve(&[ode], 2, &mut ctx).unwrap_err();
    assert!(err.to_string().contains("Too many output"), "{err}");
}

#[test]
fn dsolve_mismatched_outputs_system_errors() {
    let mut ctx = Context::default();
    let odes = sym_arg("[diff(u(t), t) == v(t); diff(v(t), t) == u(t)]", &mut ctx);
    let err = call_dsolve(&[odes], 3, &mut ctx).unwrap_err();
    assert!(err.to_string().contains("Number of outputs"), "{err}");
}

#[test]
fn dsolve_symarray_single_output_is_scalar_not_struct() {
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == 2*y(t)", &mut ctx);
    let out = call_dsolve(&[ode], 1, &mut ctx).unwrap();
    assert!(matches!(&out[0], Arg::Sym(SymArray { dims, .. }) if dims == &[1, 1]));
}

#[test]
fn f1_m10_symbolic_point_derivative_condition() {
    // SymPy dsolve(y'' + y = 0, ics={y(a): 1, y'(a): 0}) -> cos(a - t)
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t, 2) + y(t) == 0", &mut ctx);
    let ics = sym_arg("[y(a) == 1, diff(y(a), a) == 0]", &mut ctx);
    let out = call_dsolve(&[ode, ics], 1, &mut ctx).unwrap();
    let Arg::Sym(arr) = &out[0] else { panic!() };
    assert_eq!(arr.data.len(), 1);
    let sol = &arr.data[0];
    let diff_expr = matsym::expr::try_sub(
        sol,
        &eval_str("cos(a - t)", &mut ctx).unwrap().data[0],
        &ctx.limits,
    )
    .unwrap();
    let simp = matsym::simplify::simplify_expr(&diff_expr, &Default::default(), &ctx).unwrap();
    assert!(
        simp.is_zero(),
        "expected cos(a - t), got {}",
        to_matlab(sol)
    );
}

#[test]
fn f1_m11_single_root_preserves_sqrt_neg_square() {
    // SymPy dsolve(diff(y(t), t) - sqrt(-a^2)*y(t)) -> C1*exp(t*sqrt(-a^2))
    let sol = dsolve1("diff(y(t), t) == (-a^2)^(1/2)*y(t)");
    // At a = -2, sqrt(-(-2)^2) = sqrt(-4) = +2i (NOT -2i)
    let mut ctx = Context::default();
    let at_neg = matsym::subs::subs_map(
        &sol,
        &[
            (matsym::Expr::sym("a"), matsym::Expr::int(-2)),
            (matsym::Expr::sym("C1"), matsym::Expr::int(1)),
            (matsym::Expr::sym("t"), matsym::Expr::int(1)),
        ],
    )
    .unwrap();
    let want = eval_str("exp(2i)", &mut ctx).unwrap().data[0].clone();
    let diff = matsym::expr::try_sub(&at_neg, &want, &ctx.limits).unwrap();
    let (re, im) = matsym::convert::to_complex(&diff, &ctx.limits).unwrap();
    assert!(
        re.hypot(im) < 1e-12,
        "at a = -2 expected exp(2i), got {} (sol = {})",
        to_matlab(&at_neg),
        to_matlab(&sol)
    );
}

#[test]
fn f1_m12_ic_branches_rechecked_against_ode() {
    // diff(y, t) == sqrt(y), y(0) == 1: only (t + 2)^2/4 satisfies y'(0) = +1 = sqrt(1)
    let mut ctx = Context::default();
    let ode = sym_arg("diff(y(t), t) == y(t)^(1/2)", &mut ctx);
    let ic = sym_arg("y(0) == 1", &mut ctx);
    let out = call_dsolve(&[ode, ic], 1, &mut ctx).unwrap();
    let Arg::Sym(arr) = &out[0] else { panic!() };
    assert_eq!(
        arr.data.len(),
        1,
        "got {:?}",
        arr.data.iter().map(to_matlab).collect::<Vec<_>>()
    );
    let diff = matsym::expr::try_sub(
        &arr.data[0],
        &eval_str("(t + 2)^2 / 4", &mut ctx).unwrap().data[0],
        &ctx.limits,
    )
    .unwrap();
    let simp = matsym::simplify::simplify_expr(&diff, &Default::default(), &ctx).unwrap();
    assert!(simp.is_zero(), "got {}", to_matlab(&arr.data[0]));
}

#[test]
fn f1_s18_dsolve_complex_resonance_and_reducible_equilibria() {
    // 18a: y' + 1i*y == cos(t): resonant at -1i (not +1i)
    let ode1 = "diff(y(t), t) + 1i*y(t) == cos(t)";
    let sol1 = dsolve1(ode1);
    check_ode_residual(ode1, "y", "t", &sol1);
    // 18b: y'' == (y')^2, y(0) == 1, Dy(0) == 0 -> equilibrium y = 1
    let mut ctx = Context::default();
    let ode2 = sym_arg("diff(y(t), t, 2) == diff(y(t), t)^2", &mut ctx);
    let ics = sym_arg("[y(0) == 1, diff(y(0), 0) == 0]", &mut ctx);
    let out = call_dsolve(&[ode2, ics], 1, &mut ctx).unwrap();
    let Arg::Sym(arr) = &out[0] else { panic!() };
    assert_eq!(
        arr.data.len(),
        1,
        "got {:?}",
        arr.data.iter().map(to_matlab).collect::<Vec<_>>()
    );
    assert_eq!(to_matlab(&arr.data[0]), "1");
}
