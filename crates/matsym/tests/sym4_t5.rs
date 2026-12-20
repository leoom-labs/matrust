//! Stage 4 t5 tests: unilateral Z-transform (`ztrans`) and inverse Z-transform (`iztrans`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use matsym::funcs::call;
use matsym::{Arg, Context, Expr, SymError, eval_str, to_matlab};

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

fn eval_scalar(src: &str, c: &mut Context) -> Expr {
    let a = eval_str(src, c).unwrap_or_else(|e| panic!("{src}: {e}"));
    assert!(a.is_scalar(), "expected scalar for {src}");
    a.data[0].clone()
}

/// Assert two symbolic expressions agree numerically at multiple test points for all given symbols.
fn assert_equiv_at(got_src: &str, want_src: &str, vars: &[(&str, &[f64])]) {
    let mut c = ctx();
    let got = eval_scalar(got_src, &mut c);
    let want = eval_scalar(want_src, &mut c);
    let n_pts = vars.first().map(|(_, vs)| vs.len()).unwrap_or(1);
    for idx in 0..n_pts {
        let mut pairs = Vec::with_capacity(vars.len());
        for (name, vals) in vars {
            let v = vals[idx];
            let e = matsym::convert::from_f64(v, matsym::convert::Flag::R, &c.limits).unwrap();
            pairs.push((Expr::sym(name), e));
        }
        let g = matsym::subs::subs_map_ctx(&got, &pairs, &mut c).unwrap();
        let w = matsym::subs::subs_map_ctx(&want, &pairs, &mut c).unwrap();
        let (gr, gi) = matsym::convert::to_complex(&g, &c.limits)
            .unwrap_or_else(|e| panic!("eval got `{}` at pt {idx}: {e}", to_matlab(&g)));
        let (wr, wi) = matsym::convert::to_complex(&w, &c.limits)
            .unwrap_or_else(|e| panic!("eval want `{}` at pt {idx}: {e}", to_matlab(&w)));
        let err = (gr - wr).hypot(gi - wi);
        let scale = wr.hypot(wi).max(1.0);
        assert!(
            err <= 1e-11 * scale,
            "mismatch for `{got_src}` vs `{want_src}` at pt {idx}: got=({gr},{gi}) ({}), want=({wr},{wi}) ({})",
            to_matlab(&got),
            to_matlab(&want)
        );
    }
}

/// Verify that `iztrans(ztrans(f, n, z), z, n)` matches `f` at `n = 0..=7` for given parameter values.
fn assert_roundtrip_n0_7(f_src: &str, params: &[(&str, f64)]) {
    let mut c = ctx();
    let f = eval_scalar(f_src, &mut c);
    let rt = eval_scalar(&format!("iztrans(ztrans({f_src}, n, z), z, n)"), &mut c);
    for k in 0..=7i64 {
        let mut pairs = vec![(Expr::sym("n"), Expr::int(k))];
        for (name, val) in params {
            let e = matsym::convert::from_f64(*val, matsym::convert::Flag::R, &c.limits).unwrap();
            pairs.push((Expr::sym(name), e));
        }
        let fk = matsym::subs::subs_map_ctx(&f, &pairs, &mut c).unwrap();
        let rk = matsym::subs::subs_map_ctx(&rt, &pairs, &mut c).unwrap();
        let (fr, fi) = matsym::convert::to_complex(&fk, &c.limits)
            .unwrap_or_else(|e| panic!("{f_src} at n={k}: {e} ({})", to_matlab(&fk)));
        let (rr, ri) = matsym::convert::to_complex(&rk, &c.limits)
            .unwrap_or_else(|e| panic!("rt({f_src}) at n={k}: {e} ({})", to_matlab(&rk)));
        let err = (fr - rr).hypot(fi - ri);
        let scale = fr.hypot(fi).max(1.0);
        assert!(
            err <= 1e-10 * scale,
            "roundtrip mismatch for `{f_src}` at n={k}: f=({fr},{fi}), rt=({rr},{ri}), rt_expr={}",
            to_matlab(&rt)
        );
    }
}

/// Verify sequence `seq_src(n)` against expected numeric values at `n = 0..vals.len()`.
fn assert_seq_values(seq_src: &str, var: &str, params: &[(&str, f64)], vals: &[f64]) {
    let mut c = ctx();
    let seq = eval_scalar(seq_src, &mut c);
    for (k, &want) in vals.iter().enumerate() {
        let mut pairs = vec![(Expr::sym(var), Expr::int(k as i64))];
        for (name, val) in params {
            let e = matsym::convert::from_f64(*val, matsym::convert::Flag::R, &c.limits).unwrap();
            pairs.push((Expr::sym(name), e));
        }
        let sk = matsym::subs::subs_map_ctx(&seq, &pairs, &mut c).unwrap();
        let (sr, si) = matsym::convert::to_complex(&sk, &c.limits)
            .unwrap_or_else(|e| panic!("{seq_src} at {var}={k}: {e} ({})", to_matlab(&sk)));
        let err = (sr - want).hypot(si);
        let scale = want.abs().max(1.0);
        assert!(
            err <= 1e-10 * scale,
            "{seq_src} at {var}={k}: got ({sr}, {si}), want {want} (expr = {})",
            to_matlab(&seq)
        );
    }
}

// ============================================================================
// 1. Default variables, call signatures, elementwise arrays, error handling
// ============================================================================

#[test]
fn sym4_t5_ztrans_default_var_n() {
    assert_eq!(show("ztrans(a^n)"), "z/(z - a)");
}

#[test]
fn sym4_t5_ztrans_default_var_symvar() {
    assert_eq!(show("ztrans(2^k)"), "z/(z - 2)");
}

#[test]
fn sym4_t5_ztrans_default_var_z_uses_w() {
    // When independent var is z, default transVar is w.
    assert_eq!(show("ztrans(a^z)"), "w/(w - a)");
    assert_eq!(show("ztrans(z)"), "w/(w - 1)^2");
}

#[test]
fn sym4_t5_ztrans_two_and_three_args() {
    assert_eq!(show("ztrans(a^n, w)"), "w/(w - a)");
    assert_eq!(show("ztrans(a^k, k, w)"), "w/(w - a)");
    assert_eq!(show("ztrans(a^n, n, n)"), "n/(n - a)");
}

#[test]
fn sym4_t5_ztrans_compound_trans_var() {
    assert_equiv_at(
        "ztrans(a^n, n, 2*w)",
        "2*w/(2*w - a)",
        &[("a", &[0.5, 1.5]), ("w", &[3.0, 4.0])],
    );
}

#[test]
fn sym4_t5_iztrans_default_var_z() {
    assert_eq!(show("iztrans(z/(z - a))"), "a^n");
}

#[test]
fn sym4_t5_iztrans_default_var_symvar_and_n_uses_k() {
    assert_eq!(show("iztrans(w/(w - 2))"), "2^n");
    // When independent var is n, default transVar is k.
    assert_eq!(show("iztrans(n/(n - 3))"), "3^k");
}

#[test]
fn sym4_t5_iztrans_two_and_three_args() {
    assert_eq!(show("iztrans(z/(z - 2), k)"), "2^k");
    assert_eq!(show("iztrans(w/(w - 2), w, k)"), "2^k");
    assert_eq!(show("iztrans(z/(z - 2), z, z)"), "2^z");
}

#[test]
fn sym4_t5_matrix_elementwise() {
    let mut c = ctx();
    let a = eval_str("ztrans([1, a^n; n, kroneckerDelta(n - 2)])", &mut c).unwrap();
    assert_eq!(a.dims, vec![2, 2]);
    let items: Vec<String> = a.data.iter().map(to_matlab).collect();
    // Column-major: (0,0), (1,0), (0,1), (1,1)
    assert_eq!(
        items,
        vec!["z/(z - 1)", "z/(z - 1)^2", "z/(z - a)", "1/z^2"]
    );
    let b = eval_str("iztrans([1, 1/z; z/(z - 2), z/(z - 1)^2])", &mut c).unwrap();
    assert_eq!(b.dims, vec![2, 2]);
    let bitems: Vec<String> = b.data.iter().map(to_matlab).collect();
    assert_eq!(
        bitems,
        vec![
            "kroneckerDelta(n, 0)",
            "2^n",
            "kroneckerDelta(n - 1, 0)",
            "n"
        ]
    );
}

#[test]
fn sym4_t5_errors_and_cancel() {
    let mut c = ctx();
    assert!(call("ztrans", &[], 1, &mut c).unwrap().is_err());
    assert!(call("iztrans", &[], 1, &mut c).unwrap().is_err());
    let s = Arg::Sym(eval_str("n", &mut c).unwrap());
    assert!(
        call(
            "ztrans",
            &[s.clone(), s.clone(), s.clone(), s.clone()],
            1,
            &mut c
        )
        .unwrap()
        .is_err()
    );
    assert!(
        call("iztrans", &[s.clone(), s.clone(), s.clone(), s], 1, &mut c)
            .unwrap()
            .is_err()
    );
    // Non-symbol var (2nd of 3 args) is rejected.
    assert!(show("ztrans(n, 2, z)").starts_with("error:"));
    assert!(show("iztrans(1/z, 2, n)").starts_with("error:"));
    // Cancellation respected.
    let cancel = Arc::new(AtomicBool::new(true));
    let mut cc = Context {
        cancel,
        ..Context::default()
    };
    assert_eq!(eval_str("ztrans(a^n)", &mut cc), Err(SymError::Cancelled));
    assert_eq!(
        eval_str("iztrans(z/(z - a))", &mut cc),
        Err(SymError::Cancelled)
    );
    cc.cancel.store(false, Ordering::Relaxed);
    assert!(eval_str("ztrans(a^n)", &mut cc).is_ok());
}

// ============================================================================
// 2. Forward `ztrans`: constants, linearity, geometric, exponential, polynomials
// ============================================================================

#[test]
fn sym4_t5_ztrans_constants_zero_nan() {
    assert_eq!(show("ztrans(0, n, z)"), "0");
    assert_eq!(show("ztrans(1, n, z)"), "z/(z - 1)");
    assert_eq!(show("ztrans(5, n, z)"), "(5*z)/(z - 1)");
    assert_eq!(show("ztrans(c, n, z)"), "(c*z)/(z - 1)");
    assert_eq!(show("ztrans(NaN, n, z)"), "NaN");
}

#[test]
fn sym4_t5_ztrans_linearity() {
    assert_equiv_at(
        "ztrans(3*a^n - 2*b^n + 4, n, z)",
        "3*z/(z - a) - 2*z/(z - b) + 4*z/(z - 1)",
        &[("a", &[0.5, 2.0]), ("b", &[0.3, -1.0]), ("z", &[5.0, 7.0])],
    );
}

#[test]
fn sym4_t5_ztrans_geometric_and_shifted() {
    assert_eq!(show("ztrans((-1)^n, n, z)"), "z/(z + 1)");
    assert_eq!(show("ztrans(a^(n + 2), n, z)"), "(a^2*z)/(z - a)");
    assert_eq!(show("ztrans(2^(3*n), n, z)"), "z/(z - 8)");
    assert_equiv_at(
        "ztrans(a^(n + k), n, z)",
        "a^k*z/(z - a)",
        &[("a", &[2.0, 3.0]), ("k", &[1.0, 2.0]), ("z", &[5.0, 7.0])],
    );
}

#[test]
fn sym4_t5_ztrans_exponential() {
    assert_eq!(show("ztrans(exp(a*n), n, z)"), "z/(z - exp(a))");
    assert_equiv_at(
        "ztrans(exp(a*n + b), n, z)",
        "exp(b)*z/(z - exp(a))",
        &[("a", &[0.2, 0.5]), ("b", &[1.0, -0.5]), ("z", &[4.0, 5.0])],
    );
}

#[test]
fn sym4_t5_ztrans_polynomials() {
    assert_eq!(show("ztrans(n, n, z)"), "z/(z - 1)^2");
    assert_eq!(show("ztrans(n^2, n, z)"), "(z*(z + 1))/(z - 1)^3");
    assert_eq!(show("ztrans(n^3, n, z)"), "(z*(z^2 + 4*z + 1))/(z - 1)^4");
    assert_equiv_at(
        "ztrans((n + 1)^2, n, z)",
        "z*(z + 1)/(z - 1)^3 + 2*z/(z - 1)^2 + z/(z - 1)",
        &[("z", &[2.5, 4.0, 7.0])],
    );
}

#[test]
fn sym4_t5_ztrans_damped_polynomials() {
    assert_eq!(show("ztrans(n*a^n, n, z)"), "(a*z)/(z - a)^2");
    assert_eq!(show("ztrans(n^2*a^n, n, z)"), "(a*z*(a + z))/(z - a)^3");
    assert_equiv_at(
        "ztrans(n*exp(a*n), n, z)",
        "exp(a)*z/(z - exp(a))^2",
        &[("a", &[0.3, -0.4]), ("z", &[3.0, 5.0])],
    );
}

// ============================================================================
// 3. Forward `ztrans`: trig & hyperbolic (plain, phase-shifted, damped, powers)
// ============================================================================

#[test]
fn sym4_t5_ztrans_sin_cos() {
    assert_equiv_at(
        "ztrans(sin(w*n), n, z)",
        "z*sin(w)/(z^2 - 2*z*cos(w) + 1)",
        &[("w", &[0.4, 1.1, 2.3]), ("z", &[3.0, 4.5, 6.0])],
    );
    assert_equiv_at(
        "ztrans(cos(w*n), n, z)",
        "z*(z - cos(w))/(z^2 - 2*z*cos(w) + 1)",
        &[("w", &[0.4, 1.1, 2.3]), ("z", &[3.0, 4.5, 6.0])],
    );
}

#[test]
fn sym4_t5_ztrans_sin_cos_special_angles() {
    assert_eq!(show("ztrans(sin(pi*n/2), n, z)"), "z/(z^2 + 1)");
    assert_eq!(show("ztrans(cos(pi*n/2), n, z)"), "z^2/(z^2 + 1)");
    assert_eq!(show("ztrans(cos(pi*n), n, z)"), "z/(z + 1)");
}

#[test]
fn sym4_t5_ztrans_phase_shifted_trig() {
    assert_equiv_at(
        "ztrans(sin(w*n + b), n, z)",
        "z*(z*sin(b) + sin(w - b))/(z^2 - 2*z*cos(w) + 1)",
        &[("w", &[0.5, 1.2]), ("b", &[0.3, 0.8]), ("z", &[3.5, 5.0])],
    );
    assert_equiv_at(
        "ztrans(cos(w*n + b), n, z)",
        "z*(z*cos(b) - cos(w - b))/(z^2 - 2*z*cos(w) + 1)",
        &[("w", &[0.5, 1.2]), ("b", &[0.3, 0.8]), ("z", &[3.5, 5.0])],
    );
}

#[test]
fn sym4_t5_ztrans_sinh_cosh() {
    assert_equiv_at(
        "ztrans(sinh(a*n), n, z)",
        "z*sinh(a)/(z^2 - 2*z*cosh(a) + 1)",
        &[("a", &[0.3, 0.7]), ("z", &[4.0, 6.0])],
    );
    assert_equiv_at(
        "ztrans(cosh(a*n), n, z)",
        "z*(z - cosh(a))/(z^2 - 2*z*cosh(a) + 1)",
        &[("a", &[0.3, 0.7]), ("z", &[4.0, 6.0])],
    );
}

#[test]
fn sym4_t5_ztrans_damped_trig_and_hyp() {
    assert_equiv_at(
        "ztrans(a^n*sin(w*n), n, z)",
        "a*z*sin(w)/(z^2 - 2*a*z*cos(w) + a^2)",
        &[("a", &[0.5, 1.2]), ("w", &[0.4, 1.0]), ("z", &[4.0, 6.0])],
    );
    assert_equiv_at(
        "ztrans(a^n*cos(w*n), n, z)",
        "z*(z - a*cos(w))/(z^2 - 2*a*z*cos(w) + a^2)",
        &[("a", &[0.5, 1.2]), ("w", &[0.4, 1.0]), ("z", &[4.0, 6.0])],
    );
    assert_equiv_at(
        "ztrans(n*sin(w*n), n, z)",
        "z*sin(w)*(z^2 - 1)/(z^2 - 2*z*cos(w) + 1)^2",
        &[("w", &[0.4, 1.1]), ("z", &[3.0, 5.0])],
    );
}

#[test]
fn sym4_t5_ztrans_trig_powers() {
    // sin(w*n)^2 = (1 - cos(2*w*n))/2
    assert_equiv_at(
        "ztrans(sin(w*n)^2, n, z)",
        "(z/(z - 1) - z*(z - cos(2*w))/(z^2 - 2*z*cos(2*w) + 1))/2",
        &[("w", &[0.4, 0.9]), ("z", &[3.0, 5.0])],
    );
    assert_equiv_at(
        "ztrans(cos(w*n)^2, n, z)",
        "(z/(z - 1) + z*(z - cos(2*w))/(z^2 - 2*z*cos(2*w) + 1))/2",
        &[("w", &[0.4, 0.9]), ("z", &[3.0, 5.0])],
    );
}

// ============================================================================
// 4. Forward `ztrans`: kroneckerDelta & heaviside
// ============================================================================

#[test]
fn sym4_t5_ztrans_kronecker_delta() {
    assert_eq!(show("ztrans(kroneckerDelta(n), n, z)"), "1");
    assert_eq!(show("ztrans(kroneckerDelta(n, 0), n, z)"), "1");
    assert_eq!(show("ztrans(kroneckerDelta(n - 3), n, z)"), "1/z^3");
    assert_eq!(show("ztrans(kroneckerDelta(n, 4), n, z)"), "1/z^4");
    assert_eq!(show("ztrans(kroneckerDelta(n + 2), n, z)"), "0");
    assert_eq!(show("ztrans(a^n*kroneckerDelta(n - 2), n, z)"), "a^2/z^2");
}

#[test]
fn sym4_t5_ztrans_kronecker_delta_assumed_nonneg_int() {
    let mut c = ctx();
    let k_sym = Arg::Sym(eval_str("k", &mut c).unwrap());
    let ge0 = Arg::Sym(eval_str("k >= 0", &mut c).unwrap());
    call(
        "assume",
        &[k_sym, Arg::Text("integer".to_string())],
        0,
        &mut c,
    )
    .unwrap()
    .unwrap();
    call("assumeAlso", &[ge0], 0, &mut c).unwrap().unwrap();
    assert_eq!(
        show_ctx("ztrans(kroneckerDelta(n - k), n, z)", &mut c),
        "z^(-k)"
    );
}

#[test]
fn sym4_t5_ztrans_heaviside_default_and_prefs() {
    // Default heaviside(0) = 1/2 -> 1/(z - 1) + 1/2
    assert_equiv_at(
        "ztrans(heaviside(n), n, z)",
        "1/(z - 1) + 1/2",
        &[("z", &[2.0, 3.5, 5.0])],
    );
    assert_equiv_at(
        "ztrans(heaviside(n - 2), n, z)",
        "(1/(z - 1) + 1/2)/z^2",
        &[("z", &[2.0, 3.5, 5.0])],
    );
    assert_eq!(show("ztrans(heaviside(n + 2), n, z)"), "z/(z - 1)");
    // Custom sympref HeavisideAtOrigin = 1 -> z/(z - 1)
    let mut c1 = ctx();
    c1.prefs.heaviside_at_origin = Expr::int(1);
    assert_eq!(show_ctx("ztrans(heaviside(n), n, z)", &mut c1), "z/(z - 1)");
    // Custom sympref HeavisideAtOrigin = 0 -> 1/(z - 1)
    let mut c0 = ctx();
    c0.prefs.heaviside_at_origin = Expr::int(0);
    assert_eq!(show_ctx("ztrans(heaviside(n), n, z)", &mut c0), "1/(z - 1)");
}

#[test]
fn sym4_t5_ztrans_heaviside_product_and_reversed() {
    // a^n * heaviside(n): n=0 has a^0/2 = 1/2, n>=1 has a^n -> z/(z - a) - 1/2
    assert_equiv_at(
        "ztrans(a^n*heaviside(n), n, z)",
        "z/(z - a) - 1/2",
        &[("a", &[0.5, 1.5]), ("z", &[3.0, 5.0])],
    );
    // heaviside(2 - n): n=0 -> 1, n=1 -> 1, n=2 -> 1/2, n>=3 -> 0
    assert_equiv_at(
        "ztrans(heaviside(2 - n), n, z)",
        "1 + 1/z + 1/(2*z^2)",
        &[("z", &[2.0, 4.0])],
    );
}

// ============================================================================
// 5. Forward `ztrans`: factorials, gamma, binomials, pochhammer, reciprocals
// ============================================================================

#[test]
fn sym4_t5_ztrans_factorial_and_gamma() {
    assert_eq!(show("ztrans(1/factorial(n), n, z)"), "exp(1/z)");
    assert_eq!(show("ztrans(a^n/factorial(n), n, z)"), "exp(a/z)");
    assert_eq!(show("ztrans(1/gamma(n + 1), n, z)"), "exp(1/z)");
    assert_equiv_at(
        "ztrans(1/factorial(n + 1), n, z)",
        "z*(exp(1/z) - 1)",
        &[("z", &[2.0, 3.0, 5.0])],
    );
    assert_equiv_at(
        "ztrans(1/factorial(n + 2), n, z)",
        "z^2*(exp(1/z) - 1 - 1/z)",
        &[("z", &[2.0, 3.0, 5.0])],
    );
}

#[test]
fn sym4_t5_ztrans_reciprocals() {
    assert_equiv_at(
        "ztrans(1/(n + 1), n, z)",
        "-z*log(1 - 1/z)",
        &[("z", &[2.0, 3.5, 6.0])],
    );
    assert_equiv_at(
        "ztrans(a^n/(n + 1), n, z)",
        "-z*log(1 - a/z)/a",
        &[("a", &[0.5, 1.5]), ("z", &[3.0, 5.0])],
    );
    assert_equiv_at(
        "ztrans(1/(n + 2), n, z)",
        "z^2*(-log(1 - 1/z) - 1/z)",
        &[("z", &[2.0, 4.0])],
    );
}

#[test]
fn sym4_t5_ztrans_nchoosek_and_pochhammer() {
    assert_eq!(show("ztrans(nchoosek(n, 0), n, z)"), "z/(z - 1)");
    assert_eq!(show("ztrans(nchoosek(n, 1), n, z)"), "z/(z - 1)^2");
    assert_eq!(show("ztrans(nchoosek(n, 2), n, z)"), "z/(z - 1)^3");
    assert_eq!(show("ztrans(nchoosek(n, 3), n, z)"), "z/(z - 1)^4");
    assert_eq!(show("ztrans(nchoosek(n + 2, 2), n, z)"), "z^3/(z - 1)^3");
    assert_equiv_at(
        "ztrans(pochhammer(a, n)/factorial(n), n, z)",
        "(z/(z - 1))^a",
        &[("a", &[0.5, 2.0, 3.5]), ("z", &[3.0, 5.0, 7.0])],
    );
}

// ============================================================================
// 6. Forward `ztrans`: time shifts of unknown functions & difference equations
// ============================================================================

#[test]
fn sym4_t5_ztrans_forward_shift_unknown() {
    assert_eq!(
        show("ztrans(f(n + 1), n, z)"),
        "z*ztrans(f(n), n, z) - z*f(0)"
    );
    assert_eq!(
        show("ztrans(f(n + 2), n, z)"),
        "z^2*ztrans(f(n), n, z) - z^2*f(0) - z*f(1)"
    );
}

#[test]
fn sym4_t5_ztrans_backward_shift_unknown() {
    assert_eq!(
        show("ztrans(f(n - 1), n, z)"),
        "f(-1) + ztrans(f(n), n, z)/z"
    );
    // Causal shift with heaviside(n - 2): with HeavisideAtOrigin = 1 -> ztrans(f(n), n, z)/z^2
    let mut c1 = ctx();
    c1.prefs.heaviside_at_origin = Expr::int(1);
    assert_eq!(
        show_ctx("ztrans(f(n - 2)*heaviside(n - 2), n, z)", &mut c1),
        "ztrans(f(n), n, z)/z^2"
    );
    // With default HeavisideAtOrigin = 1/2 -> (ztrans(f(n), n, z) - f(0)/2)/z^2
    assert_eq!(
        show("ztrans(f(n - 2)*heaviside(n - 2), n, z)"),
        "(ztrans(f(n), n, z) - f(0)/2)/z^2"
    );
}

#[test]
fn sym4_t5_difference_equation_workflow_linear() {
    // Solve y(n+2) - 3*y(n+1) + 2*y(n) == 0 with y(0) = 0, y(1) = 1.
    // Exact solution: y(n) = 2^n - 1 -> [0, 1, 3, 7, 15, 31, 63, 127].
    let mut c = ctx();
    let eq_z = eval_scalar("ztrans(y(n + 2) - 3*y(n + 1) + 2*y(n) == 0, n, z)", &mut c);
    let zy = eval_scalar("ztrans(y(n), n, z)", &mut c);
    let y0 = eval_scalar("y(0)", &mut c);
    let y1 = eval_scalar("y(1)", &mut c);
    let y_sym = Expr::sym("Y");
    let eq_sub = matsym::subs::subs_map_ctx(
        &eq_z,
        &[(zy, y_sym.clone()), (y0, Expr::int(0)), (y1, Expr::int(1))],
        &mut c,
    )
    .unwrap();
    let sol = call(
        "solve",
        &[
            Arg::Sym(matsym::SymArray::scalar(eq_sub)),
            Arg::Sym(matsym::SymArray::scalar(y_sym)),
        ],
        1,
        &mut c,
    )
    .unwrap()
    .unwrap();
    let Arg::Sym(y_z_arr) = &sol[0] else {
        panic!("expected sym solution");
    };
    assert!(y_z_arr.is_scalar());
    let y_n = matsym::ztrans::iztrans_expr(&y_z_arr.data[0], "z", "n", &c).unwrap();
    assert_seq_values(
        &to_matlab(&y_n),
        "n",
        &[],
        &[0.0, 1.0, 3.0, 7.0, 15.0, 31.0, 63.0, 127.0],
    );
}

#[test]
fn sym4_t5_difference_equation_workflow_fibonacci() {
    // Solve p(n+2) - p(n+1) - p(n) == 0 with p(0) = 1, p(1) = 1 (Fibonacci: 1, 1, 2, 3, 5, 8, 13, 21).
    let mut c = ctx();
    let eq_z = eval_scalar("ztrans(p(n + 2) - p(n + 1) - p(n) == 0, n, z)", &mut c);
    let zp = eval_scalar("ztrans(p(n), n, z)", &mut c);
    let p0 = eval_scalar("p(0)", &mut c);
    let p1 = eval_scalar("p(1)", &mut c);
    let p_sym = Expr::sym("P");
    let eq_sub = matsym::subs::subs_map_ctx(
        &eq_z,
        &[(zp, p_sym.clone()), (p0, Expr::int(1)), (p1, Expr::int(1))],
        &mut c,
    )
    .unwrap();
    let sol = call(
        "solve",
        &[
            Arg::Sym(matsym::SymArray::scalar(eq_sub)),
            Arg::Sym(matsym::SymArray::scalar(p_sym)),
        ],
        1,
        &mut c,
    )
    .unwrap()
    .unwrap();
    let Arg::Sym(p_z_arr) = &sol[0] else {
        panic!("expected sym solution");
    };
    let p_n = matsym::ztrans::iztrans_expr(&p_z_arr.data[0], "z", "n", &c).unwrap();
    assert_seq_values(
        &to_matlab(&p_n),
        "n",
        &[],
        &[1.0, 1.0, 2.0, 3.0, 5.0, 8.0, 13.0, 21.0],
    );
}

// ============================================================================
// 7. Inverse `iztrans`: constants, negative powers, rational poles
// ============================================================================

#[test]
fn sym4_t5_iztrans_constants_zero_nan() {
    assert_eq!(show("iztrans(0, z, n)"), "0");
    assert_eq!(show("iztrans(1, z, n)"), "kroneckerDelta(n, 0)");
    assert_eq!(show("iztrans(5, z, n)"), "5*kroneckerDelta(n, 0)");
    assert_eq!(show("iztrans(c, z, n)"), "c*kroneckerDelta(n, 0)");
    assert_eq!(show("iztrans(NaN, z, n)"), "NaN");
}

#[test]
fn sym4_t5_iztrans_negative_powers() {
    assert_eq!(show("iztrans(1/z, z, n)"), "kroneckerDelta(n - 1, 0)");
    assert_eq!(show("iztrans(z^(-3), z, n)"), "kroneckerDelta(n - 3, 0)");
    assert_eq!(show("iztrans(1/(a*z), z, n)"), "kroneckerDelta(n - 1, 0)/a");
    assert_seq_values(
        "iztrans((z^3 + 3*z^2)/z^5, z, n)",
        "n",
        &[],
        &[0.0, 0.0, 1.0, 3.0, 0.0, 0.0, 0.0, 0.0],
    );
}

#[test]
fn sym4_t5_iztrans_simple_poles() {
    assert_eq!(show("iztrans(z/(z - 1), z, n)"), "1");
    assert_eq!(show("iztrans(z/(z - a), z, n)"), "a^n");
    assert_eq!(show("iztrans(z/(z + 1), z, n)"), "(-1)^n");
    assert_eq!(show("iztrans(1/(z - 1), z, n)"), "1 - kroneckerDelta(n, 0)");
    assert_eq!(
        show("iztrans(1/(z - a), z, n)"),
        "a^(n - 1) - kroneckerDelta(n, 0)/a"
    );
}

#[test]
fn sym4_t5_iztrans_multiple_distinct_poles() {
    assert_seq_values(
        "iztrans(z/((z - 1)*(z - 2)), z, n)",
        "n",
        &[],
        &[0.0, 1.0, 3.0, 7.0, 15.0, 31.0, 63.0, 127.0],
    );
    assert_seq_values(
        "iztrans(1/((z - 2)*(z - 3)), z, n)",
        "n",
        &[],
        &[0.0, 0.0, 1.0, 5.0, 19.0, 65.0, 211.0, 665.0],
    );
    assert_seq_values(
        "iztrans((3*z^2 - 5*z)/((z - 1)*(z - 2)), z, n)",
        "n",
        &[],
        &[3.0, 4.0, 6.0, 10.0, 18.0, 34.0, 66.0, 130.0],
    );
}

#[test]
fn sym4_t5_iztrans_repeated_poles() {
    assert_eq!(show("iztrans(z/(z - 1)^2, z, n)"), "n");
    assert_eq!(show("iztrans(2*z/(z - 2)^2, z, n)"), "n*2^n");
    assert_eq!(show("iztrans(a*z/(z - a)^2, z, n)"), "a^n*n");
    assert_eq!(show("iztrans(z*(z + 1)/(z - 1)^3, z, n)"), "n^2");
    assert_seq_values(
        "iztrans(z/(z - 3)^3, z, n)",
        "n",
        &[],
        &[0.0, 0.0, 1.0, 9.0, 54.0, 270.0, 1215.0, 5103.0],
    );
    assert_seq_values(
        "iztrans(1/(z - 2)^2, z, n)",
        "n",
        &[],
        &[0.0, 0.0, 1.0, 4.0, 12.0, 32.0, 80.0, 192.0],
    );
    assert_seq_values(
        "iztrans(1/(z - a)^2, z, n)",
        "n",
        &[("a", 3.0)],
        &[0.0, 0.0, 1.0, 6.0, 27.0, 108.0, 405.0, 1458.0],
    );
}

#[test]
fn sym4_t5_iztrans_poles_at_zero_and_nonzero() {
    // 1/(z^2*(z - 1)) = u^3/(1 - u) = u^3 + u^4 + u^5 + ...
    assert_seq_values(
        "iztrans(1/(z^2*(z - 1)), z, n)",
        "n",
        &[],
        &[0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0],
    );
    // (z + 1)/(z^2*(z - 2)) = (u^2 + u^3)/(1 - 2*u) = u^2 + 3*u^3 + 6*u^4 + 12*u^5 + ...
    assert_seq_values(
        "iztrans((z + 1)/(z^2*(z - 2)), z, n)",
        "n",
        &[],
        &[0.0, 0.0, 1.0, 3.0, 6.0, 12.0, 24.0, 48.0],
    );
}

// ============================================================================
// 8. Inverse `iztrans`: quadratic & higher-degree poles
// ============================================================================

#[test]
fn sym4_t5_iztrans_quadratic_pure_imag_poles() {
    assert_eq!(show("iztrans(z/(z^2 + 1), z, n)"), "sin((pi*n)/2)");
    assert_eq!(show("iztrans(z^2/(z^2 + 1), z, n)"), "cos((pi*n)/2)");
    assert_eq!(
        show("iztrans(z/(z^2 + a^2), z, n)"),
        "a^(n - 1)*sin((pi*n)/2)"
    );
    assert_eq!(show("iztrans(z^2/(z^2 + a^2), z, n)"), "a^n*cos((pi*n)/2)");
    assert_seq_values(
        "iztrans(1/(z^2 + a^2), z, n)",
        "n",
        &[("a", 2.0)],
        &[0.0, 0.0, 1.0, 0.0, -4.0, 0.0, 16.0, 0.0],
    );
}

#[test]
fn sym4_t5_iztrans_quadratic_symbolic_trig_hyp() {
    assert_eq!(
        show("iztrans(z*sin(w)/(z^2 - 2*z*cos(w) + 1), z, n)"),
        "sin(n*w)"
    );
    assert_eq!(
        show("iztrans(z*(z - cos(w))/(z^2 - 2*z*cos(w) + 1), z, n)"),
        "cos(n*w)"
    );
    assert_eq!(
        show("iztrans(a*z*sin(w)/(z^2 - 2*a*z*cos(w) + a^2), z, n)"),
        "a^n*sin(n*w)"
    );
    assert_eq!(
        show("iztrans(z*(z - a*cos(w))/(z^2 - 2*a*z*cos(w) + a^2), z, n)"),
        "a^n*cos(n*w)"
    );
    assert_eq!(
        show("iztrans(z*sinh(a)/(z^2 - 2*z*cosh(a) + 1), z, n)"),
        "sinh(a*n)"
    );
    assert_eq!(
        show("iztrans(z*(z - cosh(a))/(z^2 - 2*z*cosh(a) + 1), z, n)"),
        "cosh(a*n)"
    );
}

#[test]
fn sym4_t5_iztrans_quadratic_numeric_complex_poles() {
    // z/(z^2 - 2*z + 2) = u/(1 - 2*u + 2*u^2) = u + 2*u^2 + 2*u^3 + 0*u^4 - 4*u^5 - 8*u^6 - 8*u^7
    assert_seq_values(
        "iztrans(z/(z^2 - 2*z + 2), z, n)",
        "n",
        &[],
        &[0.0, 1.0, 2.0, 2.0, 0.0, -4.0, -8.0, -8.0],
    );
    // z/(z^2 - z + 1) = u/(1 - u + u^2) = u + u^2 + 0 - u^4 - u^5 + 0 + u^7
    assert_seq_values(
        "iztrans(z/(z^2 - z + 1), z, n)",
        "n",
        &[],
        &[0.0, 1.0, 1.0, 0.0, -1.0, -1.0, 0.0, 1.0],
    );
    // (2*z^2 + z)/(z^2 - 2*z + 5): u -> (2 + u)/(1 - 2*u + 5*u^2)
    // c0=2, c1=5, c2=0, c3=-25, c4=-50, c5=25, c6=300, c7=475
    assert_seq_values(
        "iztrans((2*z^2 + z)/(z^2 - 2*z + 5), z, n)",
        "n",
        &[],
        &[2.0, 5.0, 0.0, -25.0, -50.0, 25.0, 300.0, 475.0],
    );
}

#[test]
fn sym4_t5_iztrans_quadratic_repeated_complex_poles() {
    // z/(z^2 + 1)^2 = u^3/(1 + u^2)^2 = u^3 - 2*u^5 + 3*u^7
    assert_seq_values(
        "iztrans(z/(z^2 + 1)^2, z, n)",
        "n",
        &[],
        &[0.0, 0.0, 0.0, 1.0, 0.0, -2.0, 0.0, 3.0],
    );
    // z*sin(w)*(z^2 - 1)/(z^2 - 2*z*cos(w) + 1)^2 -> n*sin(w*n)
    let w = 0.7f64;
    let expected: Vec<f64> = (0..8).map(|k| (k as f64) * (w * k as f64).sin()).collect();
    assert_seq_values(
        "iztrans(z*sin(w)*(z^2 - 1)/(z^2 - 2*z*cos(w) + 1)^2, z, n)",
        "n",
        &[("w", w)],
        &expected,
    );
}

#[test]
fn sym4_t5_iztrans_quadratic_real_irrational_poles() {
    // z^2/(z^2 - 2) = 1/(1 - 2*u^2) = 1 + 2*u^2 + 4*u^4 + 8*u^6
    assert_seq_values(
        "iztrans(z^2/(z^2 - 2), z, n)",
        "n",
        &[],
        &[1.0, 0.0, 2.0, 0.0, 4.0, 0.0, 8.0, 0.0],
    );
}

#[test]
fn sym4_t5_iztrans_cubic_irreducible_root_objects() {
    // z/(z^3 - 2) = u^2/(1 - 2*u^3) = u^2 + 2*u^5 + 4*u^8
    // Uses root() objects evaluated via `double(...)`!
    let mut c = ctx();
    let seq = eval_scalar("iztrans(z/(z^3 - 2), z, n)", &mut c);
    let expected = [0.0, 0.0, 1.0, 0.0, 0.0, 2.0, 0.0, 0.0];
    for (k, &want) in expected.iter().enumerate() {
        let sk = matsym::subs::subs_map_ctx(&seq, &[(Expr::sym("n"), Expr::int(k as i64))], &mut c)
            .unwrap();
        let out = call(
            "double",
            &[Arg::Sym(matsym::SymArray::scalar(sk))],
            1,
            &mut c,
        )
        .unwrap()
        .unwrap();
        let Arg::Double { re, im, .. } = &out[0] else {
            panic!("expected double");
        };
        let sr = re[0];
        let si = im.as_ref().map(|v| v[0]).unwrap_or(0.0);
        assert!(
            (sr - want).hypot(si) <= 1e-9,
            "cubic at n={k}: got ({sr}, {si}), want {want} (expr = {})",
            to_matlab(&seq)
        );
    }
}

// ============================================================================
// 9. Inverse `iztrans`: non-rational table (exp, log, binomial, delay, uneval)
// ============================================================================

#[test]
fn sym4_t5_iztrans_exp_inv_z() {
    assert_eq!(show("iztrans(exp(1/z), z, n)"), "1/factorial(n)");
    assert_eq!(show("iztrans(exp(a/z), z, n)"), "a^n/factorial(n)");
    assert_seq_values(
        "iztrans(exp(2/z + 1), z, n)",
        "n",
        &[],
        &[
            1.0_f64.exp(),
            2.0 * 1.0_f64.exp(),
            2.0 * 1.0_f64.exp(),
            (4.0 / 3.0) * 1.0_f64.exp(),
            (2.0 / 3.0) * 1.0_f64.exp(),
        ],
    );
}

#[test]
fn sym4_t5_iztrans_log_forms() {
    // log(1 - a/z) -> 0 at n=0, -a^n/n for n >= 1
    assert_seq_values(
        "iztrans(log(1 - a/z), z, n)",
        "n",
        &[("a", 2.0)],
        &[0.0, -2.0, -2.0, -8.0 / 3.0, -4.0, -32.0 / 5.0, -64.0 / 6.0],
    );
    // log(z/(z - a)) -> 0 at n=0, a^n/n for n >= 1
    assert_seq_values(
        "iztrans(log(z/(z - a)), z, n)",
        "n",
        &[("a", 2.0)],
        &[0.0, 2.0, 2.0, 8.0 / 3.0, 4.0, 32.0 / 5.0, 64.0 / 6.0],
    );
    // log((z - a)/(z - b)) -> 0 at n=0, (b^n - a^n)/n for n >= 1
    assert_seq_values(
        "iztrans(log((z - 1)/(z - 2)), z, n)",
        "n",
        &[],
        &[0.0, 1.0, 1.5, 7.0 / 3.0, 15.0 / 4.0, 31.0 / 5.0],
    );
}

#[test]
fn sym4_t5_iztrans_z_times_log() {
    assert_eq!(show("iztrans(-z*log(1 - 1/z), z, n)"), "1/(n + 1)");
    assert_eq!(show("iztrans(-z*log(1 - a/z)/a, z, n)"), "a^n/(n + 1)");
    assert_eq!(show("iztrans(z*log(z/(z - a)), z, n)"), "a^(n + 1)/(n + 1)");
}

#[test]
fn sym4_t5_iztrans_binomial_power() {
    // (z/(z - a))^p -> pochhammer(p, n)*a^n/factorial(n)
    assert_seq_values(
        "iztrans((z/(z - 2))^(1/2), z, n)",
        "n",
        &[],
        &[1.0, 1.0, 1.5, 2.5, 35.0 / 8.0, 63.0 / 8.0],
    );
    // (1 - a/z)^(-p)
    assert_seq_values(
        "iztrans((1 - 1/z)^(1/2), z, n)",
        "n",
        &[],
        &[1.0, -0.5, -0.125, -0.0625, -5.0 / 128.0, -7.0 / 256.0],
    );
}

#[test]
fn sym4_t5_iztrans_delay_nonrational() {
    // z^(-2) * exp(2/z): n=0: 0, n=1: 0, n=2: 1, n=3: 2, n=4: 2, n=5: 4/3, n=6: 2/3
    assert_seq_values(
        "iztrans(z^(-2)*exp(2/z), z, n)",
        "n",
        &[],
        &[0.0, 0.0, 1.0, 2.0, 2.0, 4.0 / 3.0, 2.0 / 3.0],
    );
}

#[test]
fn sym4_t5_unevaluated_and_inverse_identities() {
    assert_eq!(show("ztrans(f(n), n, z)"), "ztrans(f(n), n, z)");
    assert_eq!(show("iztrans(F(z), z, n)"), "iztrans(F(z), z, n)");
    assert_eq!(show("iztrans(z, z, n)"), "iztrans(z, z, n)");
    assert_eq!(show("iztrans(ztrans(f(n), n, z), z, n)"), "f(n)");
    assert_eq!(show("iztrans(ztrans(f(k), k, w), w, n)"), "f(n)");
    assert_eq!(show("ztrans(iztrans(F(z), z, n), n, z)"), "F(z)");
    assert_eq!(show("ztrans(iztrans(F(w), w, k), k, z)"), "F(z)");
}

#[test]
fn sym4_t5_iztrans_cancel_improper_sum() {
    // z - z^2/(z + 1) = z/(z + 1) -> (-1)^n
    assert_eq!(show("iztrans(z - z^2/(z + 1), z, n)"), "(-1)^n");
}

// ============================================================================
// 10. Round-trips `iztrans(ztrans(f)) == f` verified at `n = 0..7`
// ============================================================================

#[test]
fn sym4_t5_roundtrip_constant() {
    assert_roundtrip_n0_7("7", &[]);
}

#[test]
fn sym4_t5_roundtrip_geometric() {
    assert_roundtrip_n0_7("a^n", &[("a", 2.5)]);
}

#[test]
fn sym4_t5_roundtrip_shifted_geometric() {
    assert_roundtrip_n0_7("a^(n + 2)", &[("a", 1.5)]);
}

#[test]
fn sym4_t5_roundtrip_exp() {
    assert_roundtrip_n0_7("exp(a*n)", &[("a", 0.4)]);
}

#[test]
fn sym4_t5_roundtrip_poly_linear() {
    assert_roundtrip_n0_7("n", &[]);
}

#[test]
fn sym4_t5_roundtrip_poly_quadratic() {
    assert_roundtrip_n0_7("n^2", &[]);
}

#[test]
fn sym4_t5_roundtrip_poly_cubic() {
    assert_roundtrip_n0_7("n^3", &[]);
}

#[test]
fn sym4_t5_roundtrip_damped_linear() {
    assert_roundtrip_n0_7("n*a^n", &[("a", 2.0)]);
}

#[test]
fn sym4_t5_roundtrip_damped_quadratic() {
    assert_roundtrip_n0_7("n^2*a^n", &[("a", 1.5)]);
}

#[test]
fn sym4_t5_roundtrip_sin() {
    assert_roundtrip_n0_7("sin(w*n)", &[("w", 0.6)]);
}

#[test]
fn sym4_t5_roundtrip_cos() {
    assert_roundtrip_n0_7("cos(w*n)", &[("w", 0.6)]);
}

#[test]
fn sym4_t5_roundtrip_damped_sin() {
    assert_roundtrip_n0_7("a^n*sin(w*n)", &[("a", 0.8), ("w", 0.5)]);
}

#[test]
fn sym4_t5_roundtrip_damped_cos() {
    assert_roundtrip_n0_7("a^n*cos(w*n)", &[("a", 0.8), ("w", 0.5)]);
}

#[test]
fn sym4_t5_roundtrip_sinh() {
    assert_roundtrip_n0_7("sinh(a*n)", &[("a", 0.4)]);
}

#[test]
fn sym4_t5_roundtrip_cosh() {
    assert_roundtrip_n0_7("cosh(a*n)", &[("a", 0.4)]);
}

#[test]
fn sym4_t5_roundtrip_kronecker_delta() {
    assert_roundtrip_n0_7("kroneckerDelta(n - 3)", &[]);
}

#[test]
fn sym4_t5_roundtrip_heaviside() {
    assert_roundtrip_n0_7("heaviside(n)", &[]);
    assert_roundtrip_n0_7("heaviside(n - 2)", &[]);
}

#[test]
fn sym4_t5_roundtrip_inv_factorial() {
    assert_roundtrip_n0_7("a^n/factorial(n)", &[("a", 1.5)]);
}

#[test]
fn sym4_t5_roundtrip_inv_linear() {
    assert_roundtrip_n0_7("1/(n + 1)", &[]);
    assert_roundtrip_n0_7("a^n/(n + 1)", &[("a", 2.0)]);
}

#[test]
fn sym4_t5_roundtrip_nchoosek() {
    assert_roundtrip_n0_7("nchoosek(n, 2)", &[]);
    assert_roundtrip_n0_7("nchoosek(n, 3)", &[]);
}

#[test]
fn sym4_t5_roundtrip_n_sin() {
    assert_roundtrip_n0_7("n*sin(w*n)", &[("w", 0.7)]);
}

#[test]
fn sym4_t5_roundtrip_linear_combination() {
    assert_roundtrip_n0_7(
        "2*3^n - 5*n + cos(w*n) + kroneckerDelta(n - 2)",
        &[("w", 0.5)],
    );
}
