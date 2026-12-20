//! Stage 4 t4 tests: `fourier`, `ifourier`, and `sympref('FourierParameters', [c, s])`
//! (minimum 60 tests prefixed `sym4_t4_`).

use matsym::funcs::Arg;
use matsym::symfun::Prefs;
use matsym::{Context, Expr, SymArray, array_rows, eval_str, to_matlab};

fn eval(src: &str) -> String {
    let mut ctx = Context::default();
    let a = eval_str(src, &mut ctx).unwrap_or_else(|e| panic!("{src}: {e}"));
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

fn set_fp(ctx: &mut Context, params_src: &str) -> Arg {
    let arr = eval_str(params_src, ctx).unwrap_or_else(|e| panic!("{params_src}: {e}"));
    let snap = ctx.clone();
    ctx.prefs
        .set("FourierParameters", &Arg::Sym(arr), &snap)
        .unwrap_or_else(|e| panic!("set FourierParameters {params_src}: {e}"))
}

fn assert_sym_eq(lhs_src: &str, rhs_src: &str, ctx: &mut Context) {
    let l = eval_expr(lhs_src, ctx);
    let r = eval_expr(rhs_src, ctx);
    if l == r {
        return;
    }
    let diff = matsym::try_sub(&l, &r, &ctx.limits).unwrap();
    let opts = matsym::simplify::SimplifyOpts {
        ignore_analytic: true,
        ..matsym::simplify::SimplifyOpts::default()
    };
    let simp = matsym::simplify::simplify_expr(&diff, &opts, ctx).unwrap();
    assert!(
        simp.is_zero(),
        "expected {lhs_src} == {rhs_src}\n  got:      {}\n  expected: {}\n  diff:     {}",
        to_matlab(&l),
        to_matlab(&r),
        to_matlab(&simp),
    );
}

fn eval_num_at(expr: &Expr, subs_pairs: &[(&str, f64)], ctx: &mut Context) -> (f64, f64) {
    let pairs: Vec<(Expr, Expr)> = subs_pairs
        .iter()
        .map(|(k, v)| {
            let r = matsym::convert::exact_rational(*v).unwrap();
            (Expr::sym(k), Expr::num(matsym::Number::real(r)))
        })
        .collect();
    let sub = matsym::subs::subs_map_ctx(expr, &pairs, ctx)
        .unwrap_or_else(|e| panic!("subs on {}: {e}", to_matlab(expr)));
    matsym::convert::to_complex(&sub, &ctx.limits)
        .unwrap_or_else(|e| panic!("to_complex on {}: {e}", to_matlab(&sub)))
}

fn assert_num_eq(lhs_src: &str, rhs_src: &str, var: &str, pts: &[f64], ctx: &mut Context) {
    let l = eval_expr(lhs_src, ctx);
    let r = eval_expr(rhs_src, ctx);
    for &p in pts {
        let (lr, li) = eval_num_at(&l, &[(var, p)], ctx);
        let (rr, ri) = eval_num_at(&r, &[(var, p)], ctx);
        let err_mag = (lr - rr).hypot(li - ri);
        let scale = 1.0 + rr.hypot(ri);
        assert!(
            err_mag <= 1e-11 * scale,
            "mismatch at {var}={p} for {lhs_src} vs {rhs_src}:\n  got:      {} = ({lr}, {li})\n  expected: {} = ({rr}, {ri})",
            to_matlab(&l),
            to_matlab(&r),
        );
    }
}

// ============================================================================
// 1. sympref('FourierParameters', [c, s])
// ============================================================================

#[test]
fn sym4_t4_pref_default_and_get() {
    let p = Prefs::default();
    assert_eq!(p.fourier_parameters, [Expr::int(1), Expr::int(-1)]);
    assert_eq!(
        p.get("FourierParameters").unwrap(),
        Arg::Sym(SymArray::row(vec![Expr::int(1), Expr::int(-1)]))
    );
    assert_eq!(
        p.get("fourierparameters").unwrap(),
        Arg::Sym(SymArray::row(vec![Expr::int(1), Expr::int(-1)]))
    );
}

#[test]
fn sym4_t4_pref_entries_includes_fourier_parameters() {
    let p = Prefs::default();
    let names: Vec<&str> = p.entries().into_iter().map(|(n, _)| n).collect();
    assert!(names.contains(&"FourierParameters"));
}

#[test]
fn sym4_t4_pref_set_and_restore_default() {
    let mut ctx = Context::default();
    let old = set_fp(&mut ctx, "[1/sqrt(2*pi), 1]");
    assert_eq!(
        old,
        Arg::Sym(SymArray::row(vec![Expr::int(1), Expr::int(-1)]))
    );
    let cur = ctx.prefs.get("FourierParameters").unwrap();
    let expected_unitary = Arg::Sym(eval_str("[1/sqrt(2*pi), 1]", &mut ctx).unwrap());
    assert_eq!(cur, expected_unitary);

    let snap = ctx.clone();
    let prev = ctx
        .prefs
        .set("FourierParameters", &Arg::Text("default".into()), &snap)
        .unwrap();
    assert_eq!(prev, expected_unitary);
    assert_eq!(ctx.prefs.fourier_parameters, [Expr::int(1), Expr::int(-1)]);
}

#[test]
fn sym4_t4_pref_accepts_double_and_symbolic_vectors() {
    let mut ctx = Context::default();
    let dbl = Arg::Double {
        dims: vec![1, 2],
        re: vec![1.0, 1.0],
        im: None,
    };
    let snap = ctx.clone();
    ctx.prefs.set("FourierParameters", &dbl, &snap).unwrap();
    assert_eq!(ctx.prefs.fourier_parameters, [Expr::int(1), Expr::int(1)]);

    // Column 2x1 vector also accepted
    set_fp(&mut ctx, "[1; -2*pi]");
    assert_eq!(to_matlab(&ctx.prefs.fourier_parameters[0]), "1");
    assert_eq!(to_matlab(&ctx.prefs.fourier_parameters[1]), "-2*pi");

    // Symbolic [c, s] accepted
    set_fp(&mut ctx, "[c, s]");
    assert_eq!(to_matlab(&ctx.prefs.fourier_parameters[0]), "c");
    assert_eq!(to_matlab(&ctx.prefs.fourier_parameters[1]), "s");
}

#[test]
fn sym4_t4_pref_rejects_invalid_values() {
    let mut ctx = Context::default();
    let bad_inputs = [
        "[0, 1]",
        "[0, -1]",
        "[0, -2*pi]",
        "[1, 0]",
        "[0, 0]",
        "[1, 1i]",
        "[1, 2 + 3i]",
        "[1, NaN]",
        "[1, Inf]",
        "[NaN, 1]",
        "1",
        "[1, 2, 3]",
        "[1, 2; 3, 4]",
    ];
    for src in bad_inputs {
        let arr = eval_str(src, &mut ctx).unwrap();
        let snap = ctx.clone();
        assert!(
            ctx.prefs
                .set("FourierParameters", &Arg::Sym(arr), &snap)
                .is_err(),
            "expected error for FourierParameters = {src}"
        );
    }
    // Non-default text rejected
    let snap = ctx.clone();
    assert!(
        ctx.prefs
            .set("FourierParameters", &Arg::Text("bogus".into()), &snap)
            .is_err()
    );
    // Double with s == 0 rejected
    let dbl_s_zero = Arg::Double {
        dims: vec![1, 2],
        re: vec![1.0, 0.0],
        im: None,
    };
    assert!(
        ctx.prefs
            .set("FourierParameters", &dbl_s_zero, &snap)
            .is_err()
    );
    // Double with c == 0 rejected
    let dbl_c_zero = Arg::Double {
        dims: vec![1, 2],
        re: vec![0.0, 1.0],
        im: None,
    };
    assert!(
        ctx.prefs
            .set("FourierParameters", &dbl_c_zero, &snap)
            .is_err()
    );
}

// ============================================================================
// 2. Call signatures, default variables, and error handling
// ============================================================================

#[test]
fn sym4_t4_default_vars_fourier() {
    let mut ctx = Context::default();
    // Default var x -> w
    assert_sym_eq("fourier(exp(-x^2))", "pi^(1/2)*exp(-w^2/4)", &mut ctx);
    // Default var symvar(f, 1) = t -> w
    assert_sym_eq("fourier(exp(-t^2))", "pi^(1/2)*exp(-w^2/4)", &mut ctx);
    // When var == w, default transVar is v
    assert_sym_eq("fourier(exp(-w^2))", "pi^(1/2)*exp(-v^2/4)", &mut ctx);
    // Constant -> default transVar w
    assert_eq!(eval("fourier(1)"), "2*pi*dirac(w)");
}

#[test]
fn sym4_t4_two_and_three_arg_fourier() {
    let mut ctx = Context::default();
    // 2 args: transVar specified
    assert_sym_eq("fourier(exp(-x^2), u)", "pi^(1/2)*exp(-u^2/4)", &mut ctx);
    assert_sym_eq("fourier(1, y)", "2*pi*dirac(y)", &mut ctx);
    // 3 args: var and transVar specified
    assert_sym_eq(
        "fourier(exp(-t^2 - a^2), t, y)",
        "pi^(1/2)*exp(-a^2)*exp(-y^2/4)",
        &mut ctx,
    );
    // Compound expression as transVar
    assert_sym_eq("fourier(exp(-x^2), x, 2*w)", "pi^(1/2)*exp(-w^2)", &mut ctx);
    assert_sym_eq("fourier(exp(-x^2), x, 0)", "pi^(1/2)", &mut ctx);
}

#[test]
fn sym4_t4_default_vars_ifourier() {
    let mut ctx = Context::default();
    // MathWorks doc example: ifourier(exp(-w^2/4)) -> exp(-x^2)/pi^(1/2)
    assert_sym_eq("ifourier(exp(-w^2/4))", "exp(-x^2)/pi^(1/2)", &mut ctx);
    // MathWorks doc example: ifourier(exp(-w^2 - a^2)) -> exp(-a^2 - x^2/4)/(2*pi^(1/2))
    assert_sym_eq(
        "ifourier(exp(-w^2 - a^2))",
        "exp(-a^2)*exp(-x^2/4)/(2*pi^(1/2))",
        &mut ctx,
    );
    // MathWorks doc example: ifourier(exp(-w^2 - a^2), t)
    assert_sym_eq(
        "ifourier(exp(-w^2 - a^2), t)",
        "exp(-a^2)*exp(-t^2/4)/(2*pi^(1/2))",
        &mut ctx,
    );
    // When var == x, default transVar is t
    assert_sym_eq("ifourier(exp(-x^2/4))", "exp(-t^2)/pi^(1/2)", &mut ctx);
    // Constant -> default transVar x
    assert_eq!(eval("ifourier(1)"), "dirac(x)");
}

#[test]
fn sym4_t4_arg_validation_errors() {
    assert!(err("fourier()").contains("Not enough"));
    assert!(err("ifourier()").contains("Not enough"));
    assert!(err("fourier(x, x, w, z)").contains("Too many"));
    assert!(err("ifourier(w, w, x, z)").contains("Too many"));
    assert!(err("fourier(x, 2, w)").contains("symbolic variable"));
    assert!(err("ifourier(w, w + 1, x)").contains("symbolic variable"));
}

// ============================================================================
// 3. Linearity, constants, and polynomials
// ============================================================================

#[test]
fn sym4_t4_zero_and_constants() {
    assert_eq!(eval("fourier(0, x, w)"), "0");
    assert_eq!(eval("fourier(1, x, w)"), "2*pi*dirac(w)");
    assert_eq!(eval("fourier(5, x, w)"), "10*pi*dirac(w)");
    assert_eq!(eval("fourier(a, x, w)"), "2*pi*a*dirac(w)");
    assert_eq!(eval("ifourier(0, w, x)"), "0");
    assert_eq!(eval("ifourier(1, w, x)"), "dirac(x)");
    assert_eq!(eval("ifourier(a, w, x)"), "a*dirac(x)");
}

#[test]
fn sym4_t4_powers_of_x() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(x, x, w)", "2*pi*i*dirac(1, w)", &mut ctx);
    assert_sym_eq("fourier(x^2, x, w)", "-2*pi*dirac(2, w)", &mut ctx);
    assert_sym_eq("fourier(x^3, x, w)", "-2*pi*i*dirac(3, w)", &mut ctx);
    assert_sym_eq("fourier(x^4, x, w)", "2*pi*dirac(4, w)", &mut ctx);
}

#[test]
fn sym4_t4_polynomial_and_linearity() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(3*x^2 - 2*x + 5, x, w)",
        "-6*pi*dirac(2, w) - 4*pi*i*dirac(1, w) + 10*pi*dirac(w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier((x + 1)^2, x, w)",
        "-2*pi*dirac(2, w) + 4*pi*i*dirac(1, w) + 2*pi*dirac(w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(2*exp(-x^2) + 3*dirac(x), x, w)",
        "2*pi^(1/2)*exp(-w^2/4) + 3",
        &mut ctx,
    );
}

// ============================================================================
// 4. Complex exponentials, shifts, and scaling
// ============================================================================

#[test]
fn sym4_t4_complex_exponential() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(exp(i*a*x), x, w)", "2*pi*dirac(w - a)", &mut ctx);
    assert_sym_eq("fourier(exp(-3*i*x), x, w)", "2*pi*dirac(w + 3)", &mut ctx);
    assert_sym_eq(
        "fourier(exp(i*2*x + 5), x, w)",
        "2*pi*exp(5)*dirac(w - 2)",
        &mut ctx,
    );
    // Real exponential exp(2*x) diverges -> stays unevaluated
    assert_eq!(eval("fourier(exp(2*x), x, w)"), "fourier(exp(2*x), x, w)");
}

#[test]
fn sym4_t4_frequency_shift() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(exp(i*a*x)*exp(-x^2), x, w)",
        "pi^(1/2)*exp(-(w - a)^2/4)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(exp(2*i*x)*rectangularPulse(x), x, w)",
        "piecewise(w - 2 == 0, 1, 2*sin((w - 2)/2)/(w - 2))",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(exp(i*3*x)*exp(-2*abs(x)), x, w)",
        "4/(4 + (w - 3)^2)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_time_shift_and_scaling() {
    let mut ctx = Context::default();
    assert_num_eq(
        "fourier(exp(-(x - 3)^2), x, w)",
        "pi^(1/2)*exp(-3*i*w - w^2/4)",
        "w",
        &[-2.0, 0.5, 1.7],
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(exp(-2*abs(x - 1)), x, w)",
        "4*exp(-i*w)/(w^2 + 4)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sinc(2*x), x, w)",
        "rectangularPulse(-2*pi, 2*pi, w)/2",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sinc(2*x - 1), x, w)",
        "exp(-i*w/2)*rectangularPulse(-2*pi, 2*pi, w)/2",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_abstract_function_shift_scale_freq_shift() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(f(x - a), x, w)",
        "exp(-i*a*w)*fourier(f(x), x, w)",
        &mut ctx,
    );
    assert_sym_eq("fourier(f(2*x), x, w)", "fourier(f(x), x, w/2)/2", &mut ctx);
    assert_sym_eq(
        "fourier(exp(i*a*x)*f(x), x, w)",
        "fourier(f(x), x, w - a)",
        &mut ctx,
    );
}

// ============================================================================
// 5. x^n * g(x) and diff(g(x), x, n)
// ============================================================================

#[test]
fn sym4_t4_mul_by_x_power() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(x*exp(-x^2), x, w)",
        "-i*pi^(1/2)*w*exp(-w^2/4)/2",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(x^2*exp(-x^2), x, w)",
        "pi^(1/2)*(2 - w^2)*exp(-w^2/4)/4",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(x*exp(-2*abs(x)), x, w)",
        "-8*i*w/(w^2 + 4)^2",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_x_pow_times_one_sided_exp() {
    let mut ctx = Context::default();
    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq(
        "fourier(x*exp(-a*x)*heaviside(x), x, w)",
        "1/(a + i*w)^2",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(x^2*exp(-a*x)*heaviside(x), x, w)",
        "2/(a + i*w)^3",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_diff_rule_fourier_and_ifourier() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(diff(f(x), x), x, w)",
        "i*w*fourier(f(x), x, w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(diff(f(x), x, 2), x, w)",
        "-w^2*fourier(f(x), x, w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(diff(f(x), x, 3), x, w)",
        "-i*w^3*fourier(f(x), x, w)",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(diff(F(w), w), w, x)",
        "-i*x*ifourier(F(w), w, x)",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(diff(F(w), w, 2), w, x)",
        "-x^2*ifourier(F(w), w, x)",
        &mut ctx,
    );
}

// ============================================================================
// 6. Gaussian, two-sided exponential, Lorentzian, one-sided exponential
// ============================================================================

#[test]
fn sym4_t4_gaussian_concrete_and_assumed() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(exp(-x^2), x, w)", "pi^(1/2)*exp(-w^2/4)", &mut ctx);
    assert_sym_eq(
        "fourier(exp(-3*x^2), x, w)",
        "pi^(1/2)*exp(-w^2/12)/3^(1/2)",
        &mut ctx,
    );
    // Unassumed parameter stays unevaluated; negative exponent stays unevaluated
    assert_eq!(
        eval("fourier(exp(-a*x^2), x, w)"),
        "fourier(exp(-a*x^2), x, w)"
    );
    assert_eq!(eval("fourier(exp(x^2), x, w)"), "fourier(exp(x^2), x, w)");

    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq(
        "fourier(exp(-a*x^2), x, w)",
        "(pi/a)^(1/2)*exp(-w^2/(4*a))",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_two_sided_exponential() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(exp(-abs(x)), x, w)", "2/(w^2 + 1)", &mut ctx);
    assert_sym_eq("fourier(exp(-3*abs(x)), x, w)", "6/(w^2 + 9)", &mut ctx);
    assert_eq!(
        eval("fourier(exp(abs(x)), x, w)"),
        "fourier(exp(abs(x)), x, w)"
    );

    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq("fourier(exp(-a*abs(x)), x, w)", "2*a/(a^2 + w^2)", &mut ctx);
    assert_sym_eq(
        "fourier(sign(x)*exp(-a*abs(x)), x, w)",
        "-2*i*w/(a^2 + w^2)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_lorentzian_and_rational_fourier() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(1/(x^2 + 1), x, w)", "pi*exp(-abs(w))", &mut ctx);
    assert_sym_eq(
        "fourier(1/(x^2 + 4), x, w)",
        "pi*exp(-2*abs(w))/2",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(x/(x^2 + 4), x, w)",
        "-i*pi*sign(w)*exp(-2*abs(w))",
        &mut ctx,
    );
    assert_num_eq(
        "fourier(1/(x^2 + 1)^2, x, w)",
        "pi*(1 + abs(w))*exp(-abs(w))/2",
        "w",
        &[-2.5, -0.4, 0.7, 3.1],
        &mut ctx,
    );

    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq(
        "fourier(1/(x^2 + a^2), x, w)",
        "pi*exp(-a*abs(w))/a",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_one_sided_exponential() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(exp(-2*x)*heaviside(x), x, w)",
        "1/(2 + i*w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(exp(2*x)*heaviside(-x), x, w)",
        "1/(2 - i*w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(exp(-2*x)*heaviside(x - 1), x, w)",
        "exp(-(2 + i*w))/(2 + i*w)",
        &mut ctx,
    );
    // Divergent stays unevaluated
    assert_eq!(
        eval("fourier(exp(2*x)*heaviside(x), x, w)"),
        "fourier(exp(2*x)*heaviside(x), x, w)"
    );

    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq(
        "fourier(exp(-a*x)*heaviside(x), x, w)",
        "1/(a + i*w)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_damped_trig_one_sided() {
    let mut ctx = Context::default();
    assert_num_eq(
        "fourier(exp(-2*x)*cos(3*x)*heaviside(x), x, w)",
        "(2 + i*w)/((2 + i*w)^2 + 9)",
        "w",
        &[-2.0, 0.5, 4.0],
        &mut ctx,
    );
    assert_num_eq(
        "fourier(exp(-2*x)*sin(3*x)*heaviside(x), x, w)",
        "3/((2 + i*w)^2 + 9)",
        "w",
        &[-2.0, 0.5, 4.0],
        &mut ctx,
    );
}

// ============================================================================
// 7. Impulses, steps, sign, 1/x, abs(x)
// ============================================================================

#[test]
fn sym4_t4_dirac_transforms() {
    let mut ctx = Context::default();
    assert_eq!(eval("fourier(dirac(x), x, w)"), "1");
    assert_sym_eq("fourier(dirac(x - a), x, w)", "exp(-i*a*w)", &mut ctx);
    assert_sym_eq("fourier(dirac(x + 3), x, w)", "exp(3*i*w)", &mut ctx);
    assert_sym_eq("fourier(dirac(2*x - 4), x, w)", "exp(-2*i*w)/2", &mut ctx);
    assert_sym_eq("fourier(dirac(1, x), x, w)", "i*w", &mut ctx);
    assert_sym_eq(
        "fourier(dirac(2, x - a), x, w)",
        "-w^2*exp(-i*a*w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sin(x)*dirac(x - pi/2), x, w)",
        "exp(-i*pi*w/2)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_heaviside_sign_reciprocal_abs() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(heaviside(x), x, w)", "pi*dirac(w) - i/w", &mut ctx);
    assert_sym_eq(
        "fourier(heaviside(-x), x, w)",
        "pi*dirac(w) + i/w",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(heaviside(x - 2), x, w)",
        "pi*dirac(w) - i*exp(-2*i*w)/w",
        &mut ctx,
    );
    assert_sym_eq("fourier(sign(x), x, w)", "-2*i/w", &mut ctx);
    assert_sym_eq("fourier(1/x, x, w)", "-i*pi*sign(w)", &mut ctx);
    assert_sym_eq(
        "fourier(1/(x - 2), x, w)",
        "-i*pi*exp(-2*i*w)*sign(w)",
        &mut ctx,
    );
    assert_sym_eq("fourier(1/x^2, x, w)", "-pi*abs(w)", &mut ctx);
    assert_sym_eq("fourier(abs(x), x, w)", "-2/w^2", &mut ctx);
}

// ============================================================================
// 8. Trig & sinc
// ============================================================================

#[test]
fn sym4_t4_cos_and_sin() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(cos(a*x), x, w)",
        "pi*(dirac(w - a) + dirac(w + a))",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sin(a*x), x, w)",
        "i*pi*(dirac(w + a) - dirac(w - a))",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(cos(x)^2, x, w)",
        "pi*(dirac(w - 2)/2 + dirac(w) + dirac(w + 2)/2)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sin(x)^2, x, w)",
        "pi*(-dirac(w - 2)/2 + dirac(w) - dirac(w + 2)/2)",
        &mut ctx,
    );
    assert_num_eq(
        "fourier(cos(2*x)*exp(-x^2), x, w)",
        "pi^(1/2)*(exp(-(w - 2)^2/4) + exp(-(w + 2)^2/4))/2",
        "w",
        &[-1.5, 0.2, 2.3],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_sin_over_x_and_sinc() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(sin(3*x)/x, x, w)",
        "pi*rectangularPulse(-3, 3, w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sin(-2*x)/x, x, w)",
        "-pi*rectangularPulse(-2, 2, w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sinc(x), x, w)",
        "rectangularPulse(-pi, pi, w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sinc(x)^2, x, w)",
        "triangularPulse(-2*pi, 0, 2*pi, w)",
        &mut ctx,
    );

    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq(
        "fourier(sin(a*x)/x, x, w)",
        "pi*rectangularPulse(-a, a, w)",
        &mut ctx,
    );
}

// ============================================================================
// 9. Pulses & finite-support piecewise
// ============================================================================

#[test]
fn sym4_t4_rectangular_pulse() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(rectangularPulse(x), x, w)",
        "piecewise(w == 0, 1, 2*sin(w/2)/w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(rectangularPulse(-2, 2, x), x, w)",
        "piecewise(w == 0, 4, 2*sin(2*w)/w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(rectangularPulse(a, b, x), x, w)",
        "piecewise(w == 0, b - a, (exp(-i*a*w) - exp(-i*b*w))/(i*w))",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(rectangularPulse(0, 1, x), x, w)",
        "piecewise(w == 0, 1, (1 - exp(-i*w))/(i*w))",
        &mut ctx,
    );
    assert_num_eq(
        "fourier(x*rectangularPulse(0, 1, x), x, w)",
        "((i*w + 1)*exp(-i*w) - 1)/w^2",
        "w",
        &[-2.1, 0.7, 3.3],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_triangular_pulse() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(triangularPulse(x), x, w)",
        "piecewise(w == 0, 1, (2*sin(w/2)/w)^2)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(triangularPulse(-1, 0, 1, x), x, w)",
        "piecewise(w == 0, 1, 4*sin(w/2)^2/w^2)",
        &mut ctx,
    );
    assert_num_eq(
        "fourier(triangularPulse(0, 1, 2, x), x, w)",
        "exp(-i*w)*4*sin(w/2)^2/w^2",
        "w",
        &[-2.3, 0.8, 3.1],
        &mut ctx,
    );
    assert_num_eq(
        "fourier(triangularPulse(0, 1, 3, x), x, w)",
        "((exp(-i*w) - 1) - (exp(-3*i*w) - exp(-i*w))/2)/w^2",
        "w",
        &[-1.9, 0.6, 2.4],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_piecewise_finite_and_semi_infinite() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(piecewise(-1 <= x & x <= 1, 1, 0), x, w)",
        "piecewise(w == 0, 2, 2*sin(w)/w)",
        &mut ctx,
    );
    assert_num_eq(
        "fourier(piecewise(0 <= x & x <= 1, x, 0), x, w)",
        "((i*w + 1)*exp(-i*w) - 1)/w^2",
        "w",
        &[-2.0, 0.9, 2.7],
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(piecewise(x < 0, 0, x >= 0, exp(-2*x)), x, w)",
        "1/(2 + i*w)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(piecewise(x < 0, exp(2*x), x >= 0, exp(-2*x)), x, w)",
        "4/(w^2 + 4)",
        &mut ctx,
    );
    assert_num_eq(
        "fourier(piecewise(abs(x) < 1, 1 - x^2, 0), x, w)",
        "4*(sin(w) - w*cos(w))/w^3",
        "w",
        &[-2.5, 0.8, 3.2],
        &mut ctx,
    );
}

// ============================================================================
// 10. ifourier table, rational residues, and cancellation
// ============================================================================

#[test]
fn sym4_t4_ifourier_dirac_and_powers() {
    let mut ctx = Context::default();
    assert_sym_eq("ifourier(dirac(w), w, t)", "1/(2*pi)", &mut ctx);
    assert_sym_eq(
        "ifourier(dirac(w - a), w, x)",
        "exp(i*a*x)/(2*pi)",
        &mut ctx,
    );
    assert_sym_eq("ifourier(dirac(1, w), w, x)", "-i*x/(2*pi)", &mut ctx);
    assert_sym_eq("ifourier(dirac(2, w), w, x)", "-x^2/(2*pi)", &mut ctx);
    assert_sym_eq("ifourier(w, w, x)", "-i*dirac(1, x)", &mut ctx);
    assert_sym_eq("ifourier(w^2, w, x)", "-dirac(2, x)", &mut ctx);
}

#[test]
fn sym4_t4_ifourier_steps_sign_reciprocal() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "ifourier(heaviside(w), w, x)",
        "dirac(x)/2 + i/(2*pi*x)",
        &mut ctx,
    );
    assert_sym_eq("ifourier(sign(w), w, x)", "i/(pi*x)", &mut ctx);
    assert_sym_eq("ifourier(1/w, w, x)", "i*sign(x)/2", &mut ctx);
}

#[test]
fn sym4_t4_ifourier_gaussian_and_two_sided_exp() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "ifourier(exp(-w^2), w, x)",
        "exp(-x^2/4)/(2*pi^(1/2))",
        &mut ctx,
    );
    assert_sym_eq("ifourier(exp(-abs(w)), w, x)", "1/(pi*(x^2 + 1))", &mut ctx);
    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq(
        "ifourier(exp(-a*abs(w)), w, x)",
        "a/(pi*(a^2 + x^2))",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_ifourier_rational_poles_uhp_lhp() {
    let mut ctx = Context::default();
    // Single UHP pole: 1/(a + i*w) -> exp(-a*x)*heaviside(x)
    assert_sym_eq(
        "ifourier(1/(2 + i*w), w, x)",
        "exp(-2*x)*heaviside(x)",
        &mut ctx,
    );
    // Double UHP pole: 1/(2 + i*w)^2 -> x*exp(-2*x)*heaviside(x)
    assert_sym_eq(
        "ifourier(1/(2 + i*w)^2, w, x)",
        "x*exp(-2*x)*heaviside(x)",
        &mut ctx,
    );
    // Single LHP pole: 1/(3 - i*w) -> exp(3*x)*heaviside(-x)
    assert_sym_eq(
        "ifourier(1/(3 - i*w), w, x)",
        "exp(3*x)*heaviside(-x)",
        &mut ctx,
    );
    // Symmetric poles: 1/(w^2 + 1) -> exp(-abs(x))/2
    assert_sym_eq("ifourier(1/(w^2 + 1), w, x)", "exp(-abs(x))/2", &mut ctx);
    // Double symmetric poles: 1/(w^2 + 1)^2 -> (1 + abs(x))*exp(-abs(x))/4
    assert_num_eq(
        "ifourier(1/(w^2 + 1)^2, w, x)",
        "(1 + abs(x))*exp(-abs(x))/4",
        "x",
        &[-2.2, -0.5, 0.8, 3.0],
        &mut ctx,
    );
    // Two distinct quadratic factors: 1/((w^2 + 1)*(w^2 + 4))
    assert_num_eq(
        "ifourier(1/((w^2 + 1)*(w^2 + 4)), w, x)",
        "(exp(-abs(x)) - exp(-2*abs(x))/2)/6",
        "x",
        &[-2.0, -0.3, 0.9, 2.5],
        &mut ctx,
    );
    // Asymmetric UHP (w = i) and LHP (w = -2i) poles: 1/((w - i)*(w + 2*i))
    // Partial fractions: (1/(3*i))/(w - i) - (1/(3*i))/(w + 2*i)
    // UHP (x > 0): i * (1/(3*i)) * exp(-x) = exp(-x)/3
    // LHP (x < 0): -i * (-1/(3*i)) * exp(2*x) = exp(2*x)/3
    assert_num_eq(
        "ifourier(1/((w - i)*(w + 2*i)), w, x)",
        "exp(-x)*heaviside(x)/3 + exp(2*x)*heaviside(-x)/3",
        "x",
        &[-1.5, -0.4, 0.6, 2.1],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_ifourier_pulses_and_trig() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "ifourier(rectangularPulse(-1, 1, w), w, x)",
        "piecewise(x == 0, 1/pi, sin(x)/(pi*x))",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(triangularPulse(w), w, x)",
        "piecewise(x == 0, 1/(2*pi), 2*sin(x/2)^2/(pi*x^2))",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(cos(a*w), w, x)",
        "(dirac(x + a) + dirac(x - a))/2",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(sin(a*w), w, x)",
        "i*(dirac(x - a) - dirac(x + a))/2",
        &mut ctx,
    );
    assert_sym_eq("ifourier(exp(i*a*w), w, x)", "dirac(x + a)", &mut ctx);
}

#[test]
fn sym4_t4_unevaluated_and_cancellation() {
    let mut ctx = Context::default();
    assert_eq!(eval("fourier(f(x), x, w)"), "fourier(f(x), x, w)");
    assert_eq!(eval("ifourier(F(w), w, x)"), "ifourier(F(w), w, x)");
    assert_eq!(eval("ifourier(fourier(f(x), x, w), w, x)"), "f(x)");
    assert_eq!(eval("ifourier(fourier(f(x), x, w), w, t)"), "f(t)");
    assert_eq!(eval("fourier(ifourier(F(w), w, x), x, w)"), "F(w)");
    assert_eq!(eval("fourier(ifourier(F(w), w, x), x, u)"), "F(u)");
    assert_sym_eq(
        "ifourier(3*fourier(f(x), x, w) + dirac(w), w, x)",
        "3*f(x) + 1/(2*pi)",
        &mut ctx,
    );
}

// ============================================================================
// 11. Matrix / array elementwise transforms
// ============================================================================

#[test]
fn sym4_t4_matrix_fourier_and_ifourier() {
    let mut ctx = Context::default();
    let m = eval_str(
        "fourier([1, exp(-x^2); dirac(x), exp(-abs(x))], x, w)",
        &mut ctx,
    )
    .unwrap();
    assert_eq!(m.dims, vec![2, 2]);
    assert_eq!(to_matlab(&m.data[0]), "2*pi*dirac(w)");
    assert_eq!(to_matlab(&m.data[1]), "1");
    assert_sym_eq(&to_matlab(&m.data[2]), "pi^(1/2)*exp(-w^2/4)", &mut ctx);
    assert_sym_eq(&to_matlab(&m.data[3]), "2/(w^2 + 1)", &mut ctx);

    let inv = eval_str("ifourier([dirac(w), exp(-w^2/4)], w, x)", &mut ctx).unwrap();
    assert_eq!(inv.dims, vec![1, 2]);
    assert_sym_eq(&to_matlab(&inv.data[0]), "1/(2*pi)", &mut ctx);
    assert_sym_eq(&to_matlab(&inv.data[1]), "exp(-x^2)/pi^(1/2)", &mut ctx);
}

#[test]
fn sym4_t4_matrix_transvar_broadcast() {
    let mut ctx = Context::default();
    let m = eval_str("fourier(exp(-x^2), x, [w1, w2])", &mut ctx).unwrap();
    assert_eq!(m.dims, vec![1, 2]);
    assert_sym_eq(&to_matlab(&m.data[0]), "pi^(1/2)*exp(-w1^2/4)", &mut ctx);
    assert_sym_eq(&to_matlab(&m.data[1]), "pi^(1/2)*exp(-w2^2/4)", &mut ctx);
}

// ============================================================================
// 12. FourierParameters conventions (MathWorks definition):
//     F(w) = c * int f(x)*exp(i*s*w*x) dx
//     f(x) = (|s| / (2*pi*c)) * int F(w)*exp(-i*s*w*x) dw
// ============================================================================

#[test]
fn sym4_t4_params_default_1_neg1() {
    let mut ctx = Context::default();
    assert_eq!(ctx.prefs.fourier_parameters, [Expr::int(1), Expr::int(-1)]);
    // F(w) = int f(x)*exp(-i*w*x) dx, f(x) = (1/(2*pi)) * int F(w)*exp(i*w*x) dw
    assert_sym_eq("fourier(exp(-x^2), x, w)", "pi^(1/2)*exp(-w^2/4)", &mut ctx);
    assert_sym_eq("fourier(1, x, w)", "2*pi*dirac(w)", &mut ctx);
    assert_sym_eq("fourier(dirac(x), x, w)", "1", &mut ctx);
    assert_sym_eq("fourier(exp(-abs(x)), x, w)", "2/(w^2 + 1)", &mut ctx);
    assert_sym_eq(
        "fourier(exp(-2*x)*heaviside(x), x, w)",
        "1/(2 + i*w)",
        &mut ctx,
    );
    assert_sym_eq("ifourier(1, w, x)", "dirac(x)", &mut ctx);
    assert_sym_eq("ifourier(dirac(w), w, x)", "1/(2*pi)", &mut ctx);
    assert_sym_eq(
        "ifourier(exp(-w^2/4), w, x)",
        "exp(-x^2)/pi^(1/2)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_params_unitary_1_over_sqrt_2pi_1() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[1/sqrt(2*pi), 1]");
    // F(w) = (1/sqrt(2*pi)) * int f(x)*exp(i*w*x) dx
    // f(x) = (1/sqrt(2*pi)) * int F(w)*exp(-i*w*x) dw
    assert_sym_eq("fourier(exp(-x^2), x, w)", "exp(-w^2/4)/2^(1/2)", &mut ctx);
    assert_sym_eq("fourier(1, x, w)", "(2*pi)^(1/2)*dirac(w)", &mut ctx);
    assert_sym_eq("fourier(dirac(x), x, w)", "1/(2*pi)^(1/2)", &mut ctx);
    assert_sym_eq(
        "fourier(exp(-abs(x)), x, w)",
        "2^(1/2)/(pi^(1/2)*(w^2 + 1))",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(exp(-2*x)*heaviside(x), x, w)",
        "1/((2*pi)^(1/2)*(2 - i*w))",
        &mut ctx,
    );
    // Unitary self-duality: exp(-x^2/2) is an eigenfunction of [1/sqrt(2*pi), 1] Fourier transform
    assert_sym_eq("fourier(exp(-x^2/2), x, w)", "exp(-w^2/2)", &mut ctx);
    assert_sym_eq("ifourier(exp(-w^2/2), w, x)", "exp(-x^2/2)", &mut ctx);
    assert_sym_eq("ifourier(dirac(w), w, x)", "1/(2*pi)^(1/2)", &mut ctx);
}

#[test]
fn sym4_t4_params_unitary_1_over_sqrt_2pi_neg1() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[1/sqrt(2*pi), -1]");
    // F(w) = (1/sqrt(2*pi)) * int f(x)*exp(-i*w*x) dx
    // f(x) = (1/sqrt(2*pi)) * int F(w)*exp(i*w*x) dw
    assert_sym_eq("fourier(exp(-x^2), x, w)", "exp(-w^2/4)/2^(1/2)", &mut ctx);
    assert_sym_eq("fourier(exp(-x^2/2), x, w)", "exp(-w^2/2)", &mut ctx);
    assert_sym_eq("ifourier(exp(-w^2/2), w, x)", "exp(-x^2/2)", &mut ctx);
    assert_sym_eq(
        "fourier(exp(-2*x)*heaviside(x), x, w)",
        "1/((2*pi)^(1/2)*(2 + i*w))",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(fourier(exp(-2*x)*heaviside(x), x, w), w, x)",
        "exp(-2*x)*heaviside(x)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_params_1_neg2pi() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[1, -2*pi]");
    // F(w) = int f(x)*exp(-2*pi*i*w*x) dx, f(x) = int F(w)*exp(2*pi*i*w*x) dw
    assert_sym_eq(
        "fourier(exp(-x^2), x, w)",
        "pi^(1/2)*exp(-pi^2*w^2)",
        &mut ctx,
    );
    assert_sym_eq("fourier(exp(-pi*x^2), x, w)", "exp(-pi*w^2)", &mut ctx);
    assert_sym_eq("fourier(1, x, w)", "dirac(w)", &mut ctx);
    assert_sym_eq("fourier(dirac(x), x, w)", "1", &mut ctx);
    assert_sym_eq(
        "fourier(cos(2*pi*x), x, w)",
        "(dirac(w - 1) + dirac(w + 1))/2",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sinc(x), x, w)",
        "rectangularPulse(-1/2, 1/2, w)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_params_1_neg2pi_roundtrip_and_inv() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[1, -2*pi]");
    // Inverse prefactor is |-2*pi| / (2*pi*1) = 1
    assert_sym_eq("ifourier(1, w, x)", "dirac(x)", &mut ctx);
    assert_sym_eq("ifourier(dirac(w), w, x)", "1", &mut ctx);
    assert_sym_eq("ifourier(exp(-pi*w^2), w, x)", "exp(-pi*x^2)", &mut ctx);
    assert_sym_eq(
        "fourier(exp(-abs(x)), x, w)",
        "2/(4*pi^2*w^2 + 1)",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(fourier(exp(-abs(x)), x, w), w, x)",
        "exp(-abs(x))",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_params_1_1() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[1, 1]");
    // F(w) = int f(x)*exp(i*w*x) dx, f(x) = (1/(2*pi)) * int F(w)*exp(-i*w*x) dw
    assert_sym_eq("fourier(exp(-x^2), x, w)", "pi^(1/2)*exp(-w^2/4)", &mut ctx);
    assert_sym_eq(
        "fourier(x*exp(-x^2), x, w)",
        "i*pi^(1/2)*w*exp(-w^2/4)/2",
        &mut ctx,
    );
    assert_sym_eq("fourier(heaviside(x), x, w)", "pi*dirac(w) + i/w", &mut ctx);
    assert_sym_eq("fourier(sign(x), x, w)", "2*i/w", &mut ctx);
    assert_sym_eq(
        "fourier(exp(-2*x)*heaviside(x), x, w)",
        "1/(2 - i*w)",
        &mut ctx,
    );
    // MathWorks doc example: ifourier(-i*sqrt(pi)*w*exp(-w^2/4)/2, w, t) under [1, 1] -> -t*exp(-t^2)
    assert_sym_eq(
        "ifourier(-i*pi^(1/2)*w*exp(-w^2/4)/2, w, t)",
        "-t*exp(-t^2)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_params_2_3_values_and_roundtrip() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[2, 3]");
    // F(w) = 2 * int f(x)*exp(3*i*w*x) dx
    // f(x) = (3/(4*pi)) * int F(w)*exp(-3*i*w*x) dw
    assert_sym_eq(
        "fourier(exp(-x^2), x, w)",
        "2*pi^(1/2)*exp(-9*w^2/4)",
        &mut ctx,
    );
    assert_sym_eq("fourier(1, x, w)", "4*pi*dirac(w)/3", &mut ctx);
    assert_sym_eq("fourier(dirac(x), x, w)", "2", &mut ctx);
    assert_sym_eq("fourier(exp(-abs(x)), x, w)", "4/(9*w^2 + 1)", &mut ctx);
    assert_sym_eq(
        "fourier(exp(-2*x)*heaviside(x), x, w)",
        "2/(2 - 3*i*w)",
        &mut ctx,
    );
    assert_sym_eq("ifourier(1, w, x)", "dirac(x)/2", &mut ctx);
    assert_sym_eq("ifourier(dirac(w), w, x)", "3/(4*pi)", &mut ctx);

    // Round-trips fourier -> ifourier and ifourier -> fourier
    assert_sym_eq(
        "ifourier(fourier(exp(-x^2), x, w), w, x)",
        "exp(-x^2)",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(fourier(exp(-abs(x)), x, w), w, x)",
        "exp(-abs(x))",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(fourier(exp(-2*x)*heaviside(x), x, w), w, x)",
        "exp(-2*x)*heaviside(x)",
        &mut ctx,
    );
    assert_sym_eq("ifourier(fourier(1, x, w), w, x)", "1", &mut ctx);
    assert_sym_eq(
        "ifourier(fourier(dirac(x), x, w), w, x)",
        "dirac(x)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(ifourier(exp(-w^2), w, x), x, w)",
        "exp(-w^2)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_params_inv_unit_1_over_2pi_1() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[1/(2*pi), 1]");
    // F(w) = (1/(2*pi)) * int f(x)*exp(i*w*x) dx
    // f(x) = int F(w)*exp(-i*w*x) dw  (inverse prefactor = 1)
    assert_sym_eq("fourier(1, x, w)", "dirac(w)", &mut ctx);
    assert_sym_eq("fourier(dirac(x), x, w)", "1/(2*pi)", &mut ctx);
    assert_sym_eq("ifourier(1, w, x)", "2*pi*dirac(x)", &mut ctx);
    assert_sym_eq("ifourier(dirac(w), w, x)", "1", &mut ctx);
    assert_sym_eq(
        "ifourier(fourier(exp(-x^2), x, w), w, x)",
        "exp(-x^2)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_params_rejects_c_zero() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[2, 3]");

    for src in ["[0, 1]", "[0, -1]", "[0, -2*pi]", "[0, 0]"] {
        let arr = eval_str(src, &mut ctx).unwrap();
        let snap = ctx.clone();
        let err = ctx
            .prefs
            .set("FourierParameters", &Arg::Sym(arr), &snap)
            .expect_err(&format!("expected error for FourierParameters = {src}"));
        assert!(
            err.to_string().contains("nonzero"),
            "unexpected error for {src}: {err}"
        );
    }

    // Double vector with c == 0
    let snap = ctx.clone();
    let dbl = Arg::Double {
        dims: vec![1, 2],
        re: vec![0.0, -1.0],
        im: None,
    };
    let err = ctx
        .prefs
        .set("FourierParameters", &dbl, &snap)
        .expect_err("expected error for double [0, -1]");
    assert!(err.to_string().contains("nonzero"));

    // Symbolic c assumed to be zero
    assume_cond("c == 0", false, &mut ctx);
    let sym_zero = eval_str("[c, 1]", &mut ctx).unwrap();
    let snap = ctx.clone();
    assert!(
        ctx.prefs
            .set("FourierParameters", &Arg::Sym(sym_zero), &snap)
            .is_err()
    );

    // Failed sets must leave the active preference untouched
    assert_eq!(ctx.prefs.fourier_parameters, [Expr::int(2), Expr::int(3)]);
}

#[test]
fn sym4_t4_params_get_and_reset_default() {
    let mut ctx = Context::default();
    // Initial default is [1, -1]
    assert_eq!(
        ctx.prefs.get("FourierParameters").unwrap(),
        Arg::Sym(SymArray::row(vec![Expr::int(1), Expr::int(-1)]))
    );
    assert_sym_eq("fourier(dirac(x), x, w)", "1", &mut ctx);

    // Switch to [2, 3] and verify get + transform
    let prev1 = set_fp(&mut ctx, "[2, 3]");
    assert_eq!(
        prev1,
        Arg::Sym(SymArray::row(vec![Expr::int(1), Expr::int(-1)]))
    );
    assert_eq!(
        ctx.prefs.get("FourierParameters").unwrap(),
        Arg::Sym(SymArray::row(vec![Expr::int(2), Expr::int(3)]))
    );
    assert_sym_eq("fourier(dirac(x), x, w)", "2", &mut ctx);

    // Reset via sympref('FourierParameters', 'default') and verify get + transform
    let snap = ctx.clone();
    let prev2 = ctx
        .prefs
        .set("FourierParameters", &Arg::Text("default".into()), &snap)
        .unwrap();
    assert_eq!(
        prev2,
        Arg::Sym(SymArray::row(vec![Expr::int(2), Expr::int(3)]))
    );
    assert_eq!(
        ctx.prefs.get("FourierParameters").unwrap(),
        Arg::Sym(SymArray::row(vec![Expr::int(1), Expr::int(-1)]))
    );
    assert_sym_eq("fourier(dirac(x), x, w)", "1", &mut ctx);
    assert_sym_eq("fourier(1, x, w)", "2*pi*dirac(w)", &mut ctx);
}

#[test]
fn sym4_t4_params_symbolic_c_s() {
    let mut ctx = Context::default();
    assume_ty("c", "real", false, &mut ctx);
    assume_cond("s > 0", false, &mut ctx);
    set_fp(&mut ctx, "[c, s]");
    assert_sym_eq(
        "fourier(exp(-x^2), x, w)",
        "c*pi^(1/2)*exp(-s^2*w^2/4)",
        &mut ctx,
    );
    assert_sym_eq("fourier(dirac(x), x, w)", "c", &mut ctx);
    assert_sym_eq("fourier(1, x, w)", "2*pi*c*dirac(w)/s", &mut ctx);
    // Round-trip under symbolic [c, s]
    assert_sym_eq(
        "ifourier(fourier(exp(-x^2), x, w), w, x)",
        "exp(-x^2)",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(fourier(dirac(x), x, w), w, x)",
        "dirac(x)",
        &mut ctx,
    );
    assert_sym_eq("ifourier(fourier(1, x, w), w, x)", "1", &mut ctx);
}

// ============================================================================
// 13. Round-trips: ifourier(fourier(f, x, w), w, x) == f across FourierParameters
// ============================================================================

#[test]
fn sym4_t4_roundtrip_gaussian_all_params() {
    for params in [
        "[1, -1]",
        "[1/sqrt(2*pi), 1]",
        "[1/sqrt(2*pi), -1]",
        "[1, -2*pi]",
        "[1, 1]",
        "[2, 3]",
    ] {
        let mut ctx = Context::default();
        set_fp(&mut ctx, params);
        assert_sym_eq(
            "ifourier(fourier(exp(-x^2), x, w), w, x)",
            "exp(-x^2)",
            &mut ctx,
        );
        assert_sym_eq(
            "ifourier(fourier(exp(-3*x^2), x, w), w, x)",
            "exp(-3*x^2)",
            &mut ctx,
        );
    }
}

#[test]
fn sym4_t4_roundtrip_two_sided_exp_and_lorentzian_all_params() {
    for params in [
        "[1, -1]",
        "[1/sqrt(2*pi), 1]",
        "[1, -2*pi]",
        "[1, 1]",
        "[2, 3]",
    ] {
        let mut ctx = Context::default();
        set_fp(&mut ctx, params);
        assert_sym_eq(
            "ifourier(fourier(exp(-2*abs(x)), x, w), w, x)",
            "exp(-2*abs(x))",
            &mut ctx,
        );
        assert_sym_eq(
            "ifourier(fourier(1/(x^2 + 4), x, w), w, x)",
            "1/(x^2 + 4)",
            &mut ctx,
        );
    }
}

#[test]
fn sym4_t4_roundtrip_one_sided_exp_all_params() {
    for params in [
        "[1, -1]",
        "[1/sqrt(2*pi), 1]",
        "[1, -2*pi]",
        "[1, 1]",
        "[2, 3]",
    ] {
        let mut ctx = Context::default();
        set_fp(&mut ctx, params);
        assert_sym_eq(
            "ifourier(fourier(exp(-3*x)*heaviside(x), x, w), w, x)",
            "exp(-3*x)*heaviside(x)",
            &mut ctx,
        );
        assert_sym_eq(
            "ifourier(fourier(exp(2*x)*heaviside(-x), x, w), w, x)",
            "exp(2*x)*heaviside(-x)",
            &mut ctx,
        );
    }
}

#[test]
fn sym4_t4_roundtrip_distributions_all_params() {
    for params in [
        "[1, -1]",
        "[1/sqrt(2*pi), 1]",
        "[1, -2*pi]",
        "[1, 1]",
        "[2, 3]",
    ] {
        let mut ctx = Context::default();
        set_fp(&mut ctx, params);
        assert_sym_eq("ifourier(fourier(1, x, w), w, x)", "1", &mut ctx);
        assert_sym_eq("ifourier(fourier(x, x, w), w, x)", "x", &mut ctx);
        assert_sym_eq("ifourier(fourier(x^2, x, w), w, x)", "x^2", &mut ctx);
        assert_sym_eq(
            "ifourier(fourier(dirac(x), x, w), w, x)",
            "dirac(x)",
            &mut ctx,
        );
        assert_sym_eq(
            "ifourier(fourier(dirac(x - 2), x, w), w, x)",
            "dirac(x - 2)",
            &mut ctx,
        );
        assert_sym_eq(
            "ifourier(fourier(dirac(1, x), x, w), w, x)",
            "dirac(1, x)",
            &mut ctx,
        );
        assert_sym_eq(
            "ifourier(fourier(dirac(2, x), x, w), w, x)",
            "dirac(2, x)",
            &mut ctx,
        );
    }
}

#[test]
fn sym4_t4_roundtrip_trig_sign_reciprocal_all_params() {
    for params in [
        "[1, -1]",
        "[1/sqrt(2*pi), 1]",
        "[1, -2*pi]",
        "[1, 1]",
        "[2, 3]",
    ] {
        let mut ctx = Context::default();
        set_fp(&mut ctx, params);
        assert_sym_eq(
            "ifourier(fourier(cos(2*x), x, w), w, x)",
            "cos(2*x)",
            &mut ctx,
        );
        assert_sym_eq(
            "ifourier(fourier(sin(3*x), x, w), w, x)",
            "sin(3*x)",
            &mut ctx,
        );
        assert_sym_eq(
            "ifourier(fourier(sign(x), x, w), w, x)",
            "sign(x)",
            &mut ctx,
        );
        assert_sym_eq("ifourier(fourier(1/x, x, w), w, x)", "1/x", &mut ctx);
        assert_sym_eq("ifourier(fourier(abs(x), x, w), w, x)", "abs(x)", &mut ctx);
    }
}

#[test]
fn sym4_t4_roundtrip_pulses_and_sinc_all_params() {
    for params in [
        "[1, -1]",
        "[1/sqrt(2*pi), 1]",
        "[1, -2*pi]",
        "[1, 1]",
        "[2, 3]",
    ] {
        let mut ctx = Context::default();
        set_fp(&mut ctx, params);
        assert_sym_eq(
            "ifourier(fourier(rectangularPulse(x), x, w), w, x)",
            "rectangularPulse(-1/2, 1/2, x)",
            &mut ctx,
        );
        assert_sym_eq(
            "ifourier(fourier(triangularPulse(x), x, w), w, x)",
            "triangularPulse(-1, 0, 1, x)",
            &mut ctx,
        );
        assert_num_eq(
            "ifourier(fourier(sinc(x), x, w), w, x)",
            "sin(pi*x)/(pi*x)",
            "x",
            &[-2.3, -0.4, 0.7, 1.8],
            &mut ctx,
        );
        assert_num_eq(
            "ifourier(fourier(sin(3*x)/x, x, w), w, x)",
            "sin(3*x)/x",
            "x",
            &[-1.9, -0.5, 0.8, 2.2],
            &mut ctx,
        );
    }
}

#[test]
fn sym4_t4_roundtrip_heaviside_numeric() {
    for params in [
        "[1, -1]",
        "[1/sqrt(2*pi), 1]",
        "[1, -2*pi]",
        "[1, 1]",
        "[2, 3]",
    ] {
        let mut ctx = Context::default();
        set_fp(&mut ctx, params);
        assert_num_eq(
            "ifourier(fourier(heaviside(x), x, w), w, x)",
            "heaviside(x)",
            "x",
            &[-2.5, -0.1, 0.0, 0.3, 4.0],
            &mut ctx,
        );
    }
}

#[test]
fn sym4_t4_roundtrip_x_exp_gauss() {
    for params in ["[1, -1]", "[1/sqrt(2*pi), 1]", "[1, 1]", "[2, 3]"] {
        let mut ctx = Context::default();
        set_fp(&mut ctx, params);
        assert_sym_eq(
            "ifourier(fourier(x*exp(-x^2), x, w), w, x)",
            "x*exp(-x^2)",
            &mut ctx,
        );
        assert_sym_eq(
            "ifourier(fourier(x^2*exp(-x^2), x, w), w, x)",
            "x^2*exp(-x^2)",
            &mut ctx,
        );
    }
}

#[test]
fn sym4_t4_roundtrip_fourier_of_ifourier() {
    for params in [
        "[1, -1]",
        "[1/sqrt(2*pi), 1]",
        "[1, -2*pi]",
        "[1, 1]",
        "[2, 3]",
    ] {
        let mut ctx = Context::default();
        set_fp(&mut ctx, params);
        assert_sym_eq(
            "fourier(ifourier(exp(-w^2), w, x), x, w)",
            "exp(-w^2)",
            &mut ctx,
        );
        assert_sym_eq(
            "fourier(ifourier(1/(2 + i*w), w, x), x, w)",
            "1/(2 + i*w)",
            &mut ctx,
        );
        assert_sym_eq(
            "fourier(ifourier(1/(w^2 + 9), w, x), x, w)",
            "1/(w^2 + 9)",
            &mut ctx,
        );
    }
}

// ============================================================================
// 14. Additional focused unit tests (bringing count cleanly >= 65)
// ============================================================================

#[test]
fn sym4_t4_fourier_exp_neg_a_x2_symbolic_roundtrip() {
    let mut ctx = Context::default();
    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq(
        "ifourier(fourier(exp(-a*x^2), x, w), w, x)",
        "exp(-a*x^2)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_exp_neg_a_abs_x_symbolic_roundtrip() {
    let mut ctx = Context::default();
    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq(
        "ifourier(fourier(exp(-a*abs(x)), x, w), w, x)",
        "exp(-a*abs(x))",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_lorentzian_symbolic_roundtrip() {
    let mut ctx = Context::default();
    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq(
        "ifourier(fourier(1/(x^2 + a^2), x, w), w, x)",
        "1/(x^2 + a^2)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_one_sided_exp_symbolic_roundtrip() {
    let mut ctx = Context::default();
    assume_cond("a > 0", false, &mut ctx);
    assert_sym_eq(
        "ifourier(fourier(exp(-a*x)*heaviside(x), x, w), w, x)",
        "exp(-a*x)*heaviside(x)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_shifted_cos_and_sin() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(cos(2*x + pi/3), x, w)",
        "pi*(exp(i*pi/3)*dirac(w - 2) + exp(-i*pi/3)*dirac(w + 2))",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sin(2*x + pi/4), x, w)",
        "i*pi*(exp(-i*pi/4)*dirac(w + 2) - exp(i*pi/4)*dirac(w - 2))",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_trig_product_sin_cos() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(sin(2*x)*cos(3*x), x, w)",
        "i*pi*(dirac(w + 5) - dirac(w - 5) - dirac(w + 1) + dirac(w - 1))/2",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_rational_improper() {
    let mut ctx = Context::default();
    // x^2/(x^2 + 1) = 1 - 1/(x^2 + 1) -> 2*pi*dirac(w) - pi*exp(-abs(w))
    assert_sym_eq(
        "fourier(x^2/(x^2 + 1), x, w)",
        "2*pi*dirac(w) - pi*exp(-abs(w))",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_rational_real_poles() {
    let mut ctx = Context::default();
    // 1/(x^2 - 1) = 1/(2*(x - 1)) - 1/(2*(x + 1)) -> -i*pi*sign(w)*(exp(-i*w) - exp(i*w))/2 = -pi*sign(w)*sin(w)
    assert_num_eq(
        "fourier(1/(x^2 - 1), x, w)",
        "-pi*sign(w)*sin(w)",
        "w",
        &[-2.1, -0.6, 0.8, 2.4],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_complex_gaussian() {
    let mut ctx = Context::default();
    assert_num_eq(
        "fourier(exp(-2*x^2 + 3*x - 1), x, w)",
        "(pi/2)^(1/2)*exp(-1 + (3 - i*w)^2/8)",
        "w",
        &[-1.5, 0.0, 2.2],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_shifted_sign_and_abs() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(sign(x - 3), x, w)", "-2*i*exp(-3*i*w)/w", &mut ctx);
    assert_sym_eq("fourier(abs(x + 2), x, w)", "-2*exp(2*i*w)/w^2", &mut ctx);
}

#[test]
fn sym4_t4_fourier_dirac_scaling_negative() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(dirac(-x), x, w)", "1", &mut ctx);
    assert_sym_eq("fourier(dirac(-3*x + 6), x, w)", "exp(-2*i*w)/3", &mut ctx);
    assert_sym_eq("fourier(dirac(1, -x), x, w)", "-i*w", &mut ctx);
}

#[test]
fn sym4_t4_fourier_x_times_cos_and_sin() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(x*cos(2*x), x, w)",
        "i*pi*(dirac(1, w - 2) + dirac(1, w + 2))",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(x*sin(2*x), x, w)",
        "pi*(dirac(1, w - 2) - dirac(1, w + 2))",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_triangular_pulse_degenerate_ramps() {
    let mut ctx = Context::default();
    // Right-leaning ramp on [0, 2]
    assert_num_eq(
        "fourier(triangularPulse(0, 0, 2, x), x, w)",
        "1/(i*w) - (exp(-2*i*w) - 1)/(2*w^2)",
        "w",
        &[-2.2, 0.5, 1.9],
        &mut ctx,
    );
    // Left-leaning ramp on [0, 2]
    assert_num_eq(
        "fourier(triangularPulse(0, 2, 2, x), x, w)",
        "-exp(-2*i*w)/(i*w) + (exp(-2*i*w) - 1)/(2*w^2)",
        "w",
        &[-2.2, 0.5, 1.9],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_piecewise_multi_interval() {
    let mut ctx = Context::default();
    // 1 on [0, 1], 2 on [1, 2], 0 elsewhere
    assert_num_eq(
        "fourier(piecewise(x < 0, 0, x < 1, 1, x < 2, 2, 0), x, w)",
        "(1 - exp(-i*w))/(i*w) + 2*(exp(-i*w) - exp(-2*i*w))/(i*w)",
        "w",
        &[-1.8, 0.7, 2.9],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_nan_propagation() {
    assert_eq!(eval("fourier(NaN, x, w)"), "NaN");
    assert_eq!(eval("ifourier(NaN, w, x)"), "NaN");
}

#[test]
fn sym4_t4_fourier_same_var_and_tvar() {
    let mut ctx = Context::default();
    // fourier(exp(-x^2), x, x) -> pi^(1/2)*exp(-x^2/4)
    assert_sym_eq("fourier(exp(-x^2), x, x)", "pi^(1/2)*exp(-x^2/4)", &mut ctx);
    // ifourier(exp(-w^2/4), w, w) -> exp(-w^2)/pi^(1/2)
    assert_sym_eq(
        "ifourier(exp(-w^2/4), w, w)",
        "exp(-w^2)/pi^(1/2)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_tvar_appears_in_f() {
    let mut ctx = Context::default();
    // f = w*exp(-x^2) with var = x, tvar = w: w is a constant in x!
    assert_sym_eq(
        "fourier(w*exp(-x^2), x, w)",
        "pi^(1/2)*w*exp(-w^2/4)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_ifourier_shifted_lorentzian() {
    let mut ctx = Context::default();
    // 1/((w - 2)^2 + 1) -> exp(2*i*x)*exp(-abs(x))/2
    assert_num_eq(
        "ifourier(1/((w - 2)^2 + 1), w, x)",
        "exp(2*i*x)*exp(-abs(x))/2",
        "x",
        &[-2.1, -0.5, 0.7, 1.9],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_ifourier_one_sided_exp_higher_order() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "ifourier(2/(3 + i*w)^3, w, x)",
        "x^2*exp(-3*x)*heaviside(x)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_ifourier_damped_cos_and_sin() {
    let mut ctx = Context::default();
    // (2 + i*w)/((2 + i*w)^2 + 9) -> exp(-2*x)*cos(3*x)*heaviside(x)
    assert_num_eq(
        "ifourier((2 + i*w)/((2 + i*w)^2 + 9), w, x)",
        "exp(-2*x)*cos(3*x)*heaviside(x)",
        "x",
        &[-1.5, -0.3, 0.4, 1.7],
        &mut ctx,
    );
    // 3/((2 + i*w)^2 + 9) -> exp(-2*x)*sin(3*x)*heaviside(x)
    assert_num_eq(
        "ifourier(3/((2 + i*w)^2 + 9), w, x)",
        "exp(-2*x)*sin(3*x)*heaviside(x)",
        "x",
        &[-1.5, -0.3, 0.4, 1.7],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_exp_times_abs_scaling() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(exp(-abs(2*x)), x, w)", "4/(w^2 + 4)", &mut ctx);
    assert_sym_eq(
        "fourier(exp(-abs(2*x - 4)), x, w)",
        "4*exp(-2*i*w)/(w^2 + 4)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_rectangular_pulse_scaled_and_shifted() {
    let mut ctx = Context::default();
    assert_num_eq(
        "fourier(rectangularPulse(-1, 1, 2*x), x, w)",
        "2*sin(w/2)/w",
        "w",
        &[-2.4, 0.7, 3.1],
        &mut ctx,
    );
    assert_num_eq(
        "fourier(rectangularPulse(0, 2, x - 1), x, w)",
        "(exp(-i*w) - exp(-3*i*w))/(i*w)",
        "w",
        &[-2.1, 0.5, 2.3],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_piecewise_weighted_product() {
    let mut ctx = Context::default();
    assert_num_eq(
        "fourier(exp(-x)*piecewise(0 <= x & x <= 1, 1, 0), x, w)",
        "(1 - exp(-(1 + i*w)))/(1 + i*w)",
        "w",
        &[-2.0, 0.6, 2.5],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_poly_times_gaussian() {
    let mut ctx = Context::default();
    assert_num_eq(
        "fourier((x + 1)*exp(-x^2), x, w)",
        "pi^(1/2)*(1 - i*w/2)*exp(-w^2/4)",
        "w",
        &[-2.0, 0.5, 1.8],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_cancellation_flag_respected() {
    let mut ctx = Context::default();
    ctx.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let r = eval_str("fourier(exp(-x^2), x, w)", &mut ctx);
    assert!(matches!(r, Err(matsym::SymError::Cancelled)));
}

#[test]
fn sym4_t4_ifourier_dirac_derivative_shifted() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "ifourier(dirac(1, w - 2), w, x)",
        "-i*x*exp(2*i*x)/(2*pi)",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(dirac(2, w + 3), w, x)",
        "-x^2*exp(-3*i*x)/(2*pi)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_dirac_times_poly() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(x*dirac(x - 3), x, w)", "3*exp(-3*i*w)", &mut ctx);
    assert_sym_eq("fourier(x*dirac(1, x), x, w)", "-1", &mut ctx);
}

#[test]
fn sym4_t4_fourier_sin_over_x_shifted() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(sin(2*(x - 1))/(x - 1), x, w)",
        "pi*exp(-i*w)*rectangularPulse(-2, 2, w)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_params_unitary_diff_rule() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[1/sqrt(2*pi), 1]");
    // Under [1/sqrt(2*pi), 1]: F(w) = (1/sqrt(2*pi)) * int f(x)*exp(i*w*x) dx
    // So fourier(diff(f(x), x), x, w) = -i*w*fourier(f(x), x, w)
    assert_sym_eq(
        "fourier(diff(f(x), x), x, w)",
        "-i*w*fourier(f(x), x, w)",
        &mut ctx,
    );
    assert_sym_eq(
        "ifourier(diff(F(w), w), w, x)",
        "i*x*ifourier(F(w), w, x)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_params_1_neg2pi_diff_rule() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[1, -2*pi]");
    assert_sym_eq(
        "fourier(diff(f(x), x), x, w)",
        "2*pi*i*w*fourier(f(x), x, w)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_params_unitary_shift_and_trig() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[1/sqrt(2*pi), 1]");
    assert_sym_eq(
        "fourier(dirac(x - a), x, w)",
        "exp(i*a*w)/(2*pi)^(1/2)",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(cos(a*x), x, w)",
        "(pi/2)^(1/2)*(dirac(w - a) + dirac(w + a))",
        &mut ctx,
    );
    assert_sym_eq(
        "fourier(sin(a*x), x, w)",
        "i*(pi/2)^(1/2)*(dirac(w - a) - dirac(w + a))",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_params_1_neg2pi_shift_and_heaviside() {
    let mut ctx = Context::default();
    set_fp(&mut ctx, "[1, -2*pi]");
    // Under MathWorks [1, -2*pi], forward prefactor is 1
    assert_sym_eq("fourier(dirac(x - 1), x, w)", "exp(-2*pi*i*w)", &mut ctx);
    assert_sym_eq(
        "fourier(heaviside(x), x, w)",
        "dirac(w)/2 - i/(2*pi*w)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_one_over_x_cubed() {
    let mut ctx = Context::default();
    assert_sym_eq("fourier(1/x^3, x, w)", "i*pi*w^2*sign(w)/2", &mut ctx);
}

#[test]
fn sym4_t4_fourier_cos_over_lorentzian() {
    let mut ctx = Context::default();
    assert_num_eq(
        "fourier(cos(2*x)/(x^2 + 1), x, w)",
        "pi*(exp(-abs(w - 2)) + exp(-abs(w + 2)))/2",
        "w",
        &[-3.5, -0.8, 0.5, 2.7],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_fourier_sin_over_lorentzian() {
    let mut ctx = Context::default();
    assert_num_eq(
        "fourier(sin(2*x)/(x^2 + 1), x, w)",
        "i*pi*(exp(-abs(w + 2)) - exp(-abs(w - 2)))/2",
        "w",
        &[-3.5, -0.8, 0.5, 2.7],
        &mut ctx,
    );
}

#[test]
fn sym4_t4_ifourier_shifted_exp_dirac() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "ifourier(exp(-2*i*w)*dirac(w - 3), w, x)",
        "exp(3*i*(x - 2))/(2*pi)",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_ifourier_poly_plus_proper_rational() {
    let mut ctx = Context::default();
    // w^2/(w^2 + 1) = 1 - 1/(w^2 + 1) -> dirac(x) - exp(-abs(x))/2
    assert_sym_eq(
        "ifourier(w^2/(w^2 + 1), w, x)",
        "dirac(x) - exp(-abs(x))/2",
        &mut ctx,
    );
}

#[test]
fn sym4_t4_ifourier_matrix_2x2() {
    let mut ctx = Context::default();
    let m = eval_str(
        "ifourier([1, dirac(w); 1/(w^2 + 1), exp(-w^2/4)], w, x)",
        &mut ctx,
    )
    .unwrap();
    assert_eq!(m.dims, vec![2, 2]);
    assert_eq!(to_matlab(&m.data[0]), "dirac(x)");
    assert_sym_eq(&to_matlab(&m.data[1]), "exp(-abs(x))/2", &mut ctx);
    assert_sym_eq(&to_matlab(&m.data[2]), "1/(2*pi)", &mut ctx);
    assert_sym_eq(&to_matlab(&m.data[3]), "exp(-x^2)/pi^(1/2)", &mut ctx);
}

#[test]
fn sym4_t4_fourier_partial_linearity_with_unknown() {
    let mut ctx = Context::default();
    assert_sym_eq(
        "fourier(exp(-x^2) + g(x), x, w)",
        "pi^(1/2)*exp(-w^2/4) + fourier(g(x), x, w)",
        &mut ctx,
    );
}
