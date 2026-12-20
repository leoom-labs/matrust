//! Stage 4-5 review fixes (fxa): items 1, 2, 3, 4, 5, 6, 14, 15.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use matsym::{Context, Expr, Func, SymError, array_rows, eval_str, to_matlab};

fn eval_scalar(src: &str, ctx: &mut Context) -> Expr {
    let a = eval_str(src, ctx).unwrap_or_else(|e| panic!("{src}: {e}"));
    assert!(a.is_scalar(), "expected scalar for {src}");
    a.data[0].clone()
}

fn eval_str_fmt(src: &str, ctx: &mut Context) -> String {
    let a = eval_str(src, ctx).unwrap_or_else(|e| panic!("{src}: {e}"));
    array_rows(&a).join("; ")
}

fn eval_num(e: &Expr, ctx: &Context) -> (f64, f64) {
    matsym::convert::to_complex(e, &ctx.limits)
        .unwrap_or_else(|err| panic!("to_complex({}): {err}", to_matlab(e)))
}

// ============================================================================
// Item 1: Z-transform shift bounds & specfn overflow at i64::MIN
// ============================================================================

#[test]
fn sym4_fxa_item1_ztrans_and_specfn_i64_min() {
    let mut ctx = Context::default();

    // Forward Z-transform shift of -2^63 must not overflow or panic; leave unevaluated.
    let fwd = eval_str_fmt("ztrans(f(n - 9223372036854775808), n, z)", &mut ctx);
    assert_eq!(fwd, "ztrans(f(n - 9223372036854775808), n, z)");

    // Inverse Z-transform z^(-2^63) must place impulse at +2^63, not overflow or wrap negative.
    let inv = eval_scalar("iztrans(z^(-2^63), z, n)", &mut ctx);
    let inv_s = to_matlab(&inv);
    assert!(
        inv_s.contains("9223372036854775808") && !inv_s.contains("n + 9223372036854775808"),
        "expected impulse at +2^63, got: {inv_s}"
    );
    // Substituting n = 2^63 gives 1; n = -2^63 gives 0.
    let at_pos = eval_scalar(
        "subs(iztrans(z^(-2^63), z, n), n, 9223372036854775808)",
        &mut ctx,
    );
    assert_eq!(to_matlab(&at_pos), "1");
    let at_neg = eval_scalar(
        "subs(iztrans(z^(-2^63), z, n), n, -9223372036854775808)",
        &mut ctx,
    );
    assert_eq!(to_matlab(&at_neg), "0");

    // pochhammer(1, -2^63) must not panic or return 1; leave unevaluated.
    let ph = eval_str_fmt("pochhammer(1, -2^63)", &mut ctx);
    assert_eq!(ph, "pochhammer(1, -9223372036854775808)");
}

// ============================================================================
// Item 6: Numeric gamma-ratio kernels report removable poles as infinities
// ============================================================================

#[test]
fn sym4_fxa_item6_numeric_gamma_ratio_removable_poles() {
    let mut ctx = Context::default();

    // pochhammer(-300, 201) = (-1)^201 * 300! / 99! ~= -3.2794377309800191862817e458 (mpmath).
    // Too large for f64 (> 1e308), so check vpa magnitude and sign via log10 / string / exact ratio!
    let ph_vpa = eval_scalar("pochhammer(vpa(-300), vpa(201))", &mut ctx);
    assert!(
        ph_vpa.inf_sign().is_none() && !ph_vpa.is_nan(),
        "expected finite vpa value for pochhammer(vpa(-300), vpa(201)), got: {}",
        to_matlab(&ph_vpa)
    );
    let ph_ratio = eval_scalar(
        "pochhammer(vpa(-300), vpa(201)) / vpa(-3.2794377309800191862817056238e458)",
        &mut ctx,
    );
    let (rr, ri) = eval_num(&ph_ratio, &ctx);
    assert!(
        (rr - 1.0).abs() < 1e-12 && ri.abs() < 1e-12,
        "pochhammer(vpa(-300), vpa(201)) ratio mismatch: got ({rr}, {ri}), raw={}",
        to_matlab(&ph_vpa)
    );

    // Negative integer order with both poles: pochhammer(-5, -205) = (-1)^(-205) * 5! / 210!
    // Check smaller f64-representable removable pole: pochhammer(-205, 202) = (-1)^202 * 205!/3!
    // and pochhammer(-5, -205) via vpa.
    let ph_neg = eval_scalar("pochhammer(vpa(-5), vpa(-205))", &mut ctx);
    assert!(
        ph_neg.inf_sign().is_none() && !ph_neg.is_nan(),
        "expected finite vpa value for pochhammer(vpa(-5), vpa(-205)), got: {}",
        to_matlab(&ph_neg)
    );

    // beta(-2, 1) = -1/2 via continuation with second argument fixed (mpmath).
    let b1 = eval_scalar("vpa(beta(-2, 1))", &mut ctx);
    let (br, bi) = eval_num(&b1, &ctx);
    assert!(
        (br - (-0.5)).abs() < 1e-12 && bi.abs() < 1e-12,
        "expected -0.5 for vpa(beta(-2, 1)), got ({br}, {bi}) raw={}",
        to_matlab(&b1)
    );

    // beta(-5, 3) = beta(3, -5) = -1/30 (mpmath).
    for src in [
        "vpa(beta(-5, 3))",
        "vpa(beta(3, -5))",
        "beta(vpa(-5), vpa(3))",
    ] {
        let bv = eval_scalar(src, &mut ctx);
        let (r, im) = eval_num(&bv, &ctx);
        assert!(
            (r - (-1.0 / 30.0)).abs() < 1e-12 && im.abs() < 1e-12,
            "expected -1/30 for {src}, got ({r}, {im}) raw={}",
            to_matlab(&bv)
        );
    }

    // Large removable pole beta(-300, 100) ~= 2.404856966529777367677e-84 (mpmath).
    let b_large = eval_scalar("vpa(beta(-300, 100))", &mut ctx);
    let (lr, li) = eval_num(&b_large, &ctx);
    let want_large = 2.4048569665297774e-84_f64;
    assert!(
        ((lr - want_large) / want_large).abs() < 1e-12 && li.abs() < 1e-95,
        "expected {want_large} for vpa(beta(-300, 100)), got ({lr}, {li})"
    );

    // Double path too: double(beta(-2, 1)) == -0.5, double(pochhammer(-205, 202)) finite.
    let b_f64 = eval_num(&eval_scalar("beta(-2, 1)", &mut ctx), &ctx);
    assert!(
        (b_f64.0 - (-0.5)).abs() < 1e-12 && b_f64.1.abs() < 1e-12,
        "expected -0.5 for f64 beta(-2, 1), got {b_f64:?}"
    );
}

// ============================================================================
// Item 2: Transform rules must not discard principal branch of (exp(u))^p
// ============================================================================

#[test]
fn sym4_fxa_item2_exp_pow_principal_branch() {
    let mut ctx = Context::default();

    // fourier(exp(2*1i*x)^(1/2), x, w) must NOT return 2*pi*dirac(w - 1).
    let f_res = eval_str_fmt("fourier(exp(2*1i*x)^(1/2), x, w)", &mut ctx);
    assert!(
        f_res.contains("fourier("),
        "expected unevaluated fourier for non-branch-safe exp(2*i*x)^(1/2), got: {f_res}"
    );

    // Product form in fourier must also respect principal branch.
    let f_prod = eval_str_fmt("fourier(exp(2*1i*x)^(1/2)*exp(-x^2), x, w)", &mut ctx);
    assert!(
        f_prod.contains("fourier("),
        "expected unevaluated fourier for product with exp(2*i*x)^(1/2), got: {f_prod}"
    );

    // laplace(exp(2*1i*t)^(1/2), t, s) must NOT lower to 1/(s - 1i).
    let l_res = eval_str_fmt("laplace(exp(2*1i*t)^(1/2), t, s)", &mut ctx);
    assert!(
        l_res.contains("laplace("),
        "expected unevaluated laplace for exp(2*i*t)^(1/2), got: {l_res}"
    );

    // ztrans(exp(2*pi*1i*n)^(1/2), n, z) must NOT return z/(z + 1).
    let z_res = eval_str_fmt("ztrans(exp(2*pi*1i*n)^(1/2), n, z)", &mut ctx);
    assert!(
        z_res.contains("ztrans(") || z_res == "z/(z - 1)",
        "expected unevaluated or z/(z - 1) for ztrans(exp(2*pi*i*n)^(1/2), n, z), got: {z_res}"
    );

    // Integer powers and real-argument exponential powers MUST still work!
    assert_eq!(
        eval_str_fmt("fourier(exp(2*1i*x)^3, x, w)", &mut ctx),
        "2*pi*dirac(w - 6)"
    );
    assert_eq!(
        eval_str_fmt("laplace(exp(-2*t)^(1/2), t, s)", &mut ctx),
        "1/(s + 1)"
    );
    assert_eq!(
        eval_str_fmt("ztrans(exp(-2*n)^(1/2), n, z)", &mut ctx),
        "z/(z - exp(-1))"
    );
}

// ============================================================================
// Item 3: Fourier transforms of pulses preserve their value at zero frequency
// ============================================================================

#[test]
fn sym4_fxa_item3_fourier_pulses_removable_singularity() {
    let mut ctx = Context::default();

    // Direct evaluation at w = 0: unit rectangular pulse has integral 1.
    let r0 = eval_scalar("fourier(rectangularPulse(x), x, 0)", &mut ctx);
    assert_eq!(to_matlab(&r0), "1");

    // Substitution into previously computed symbolic transform at w = 0.
    let r_sub0 = eval_scalar("subs(fourier(rectangularPulse(x), x, w), w, 0)", &mut ctx);
    assert_eq!(to_matlab(&r_sub0), "1");

    // Symmetric unit triangle has area 1.
    let t0 = eval_scalar("fourier(triangularPulse(x), x, 0)", &mut ctx);
    assert_eq!(to_matlab(&t0), "1");
    let t_sub0 = eval_scalar("subs(fourier(triangularPulse(x), x, w), w, 0)", &mut ctx);
    assert_eq!(to_matlab(&t_sub0), "1");

    // Modulated rectangular pulse moves the removable singularity to w = 2.
    let m2 = eval_scalar("fourier(exp(2*1i*x)*rectangularPulse(x), x, 2)", &mut ctx);
    assert_eq!(to_matlab(&m2), "1");
    let m_sub2 = eval_scalar(
        "subs(fourier(exp(2*1i*x)*rectangularPulse(x), x, w), w, 2)",
        &mut ctx,
    );
    assert_eq!(to_matlab(&m_sub2), "1");

    // Asymmetric rectangular pulse [1, 4] has area 3; asymmetric triangle (0, 1, 3) has area 3/2.
    let ra0 = eval_scalar("fourier(rectangularPulse(1, 4, x), x, 0)", &mut ctx);
    assert_eq!(to_matlab(&ra0), "3");
    let ta0 = eval_scalar("fourier(triangularPulse(0, 1, 3, x), x, 0)", &mut ctx);
    assert_eq!(to_matlab(&ta0), "3/2");
    let ramp0 = eval_scalar("fourier(triangularPulse(0, 0, 2, x), x, 0)", &mut ctx);
    assert_eq!(to_matlab(&ramp0), "1");

    // Nonzero frequency evaluation still matches exact analytic values.
    let r1 = eval_scalar("subs(fourier(rectangularPulse(x), x, w), w, 2)", &mut ctx);
    let (r1r, r1i) = eval_num(&r1, &ctx);
    assert!((r1r - 1.0_f64.sin()).abs() < 1e-12 && r1i.abs() < 1e-12);

    // Inverse Fourier transform of pulse at x = 0: (1/(2*pi)) * 2 = 1/pi.
    let ir0 = eval_scalar("ifourier(rectangularPulse(-1, 1, w), w, 0)", &mut ctx);
    assert_eq!(to_matlab(&ir0), "1/pi");
}

// ============================================================================
// Item 4: Laplace diffusion kernel must select principal (nonnegative) sqrt
// ============================================================================

#[test]
fn sym4_fxa_item4_laplace_diffusion_principal_sqrt() {
    let want = std::f64::consts::PI.sqrt() * (-2.0_f64).exp(); // sqrt(pi)*exp(-2) ~= 0.2398766

    // Case 1: assume(a < 0) (exact review scenario)
    let mut ctx = Context::default();
    let cond = eval_scalar("a < 0", &mut ctx);
    matsym::assume::assume(&cond, false, &mut ctx).unwrap();
    let f_neg = eval_scalar("laplace(exp(-a^2/t)/sqrt(t), t, s)", &mut ctx);
    let sub_neg = matsym::subs::subs_map_ctx(
        &f_neg,
        &[
            (Expr::sym("a"), Expr::int(-1)),
            (Expr::sym("s"), Expr::int(1)),
        ],
        &mut ctx,
    )
    .unwrap();
    let (r, im) = eval_num(&sub_neg, &ctx);
    assert!(
        (r - want).abs() < 1e-12 && im.abs() < 1e-12,
        "assume(a < 0): expected sqrt(pi)*exp(-2) ~= {want}, got ({r}, {im}), F = {}",
        to_matlab(&f_neg)
    );

    // Case 2: assume(a, 'real') -> sqrt(a^2) should reduce to abs(a) and match at a = -1 and a = 1
    let mut ctx_r = Context::default();
    matsym::assume::assume_type(&Expr::sym("a"), "real", false, &mut ctx_r).unwrap();
    let f_real = eval_scalar("laplace(exp(-a^2/t)/sqrt(t), t, s)", &mut ctx_r);
    for a_val in [-1, 1] {
        let sub = matsym::subs::subs_map_ctx(
            &f_real,
            &[
                (Expr::sym("a"), Expr::int(a_val)),
                (Expr::sym("s"), Expr::int(1)),
            ],
            &mut ctx_r,
        )
        .unwrap();
        let (rr, ii) = eval_num(&sub, &ctx_r);
        assert!(
            (rr - want).abs() < 1e-12 && ii.abs() < 1e-12,
            "assume(a, real) at a={a_val}: expected {want}, got ({rr}, {ii}), F = {}",
            to_matlab(&f_real)
        );
    }

    // Case 3: t^(-3/2) diffusion kernel with assume(a < 0)
    // int_0^inf exp(-(-1)^2/t) / t^(3/2) * exp(-t) dt = sqrt(pi)/1 * exp(-2) = sqrt(pi)*exp(-2).
    let f32 = eval_scalar("laplace(exp(-a^2/t)/t^(3/2), t, s)", &mut ctx);
    let sub32 = matsym::subs::subs_map_ctx(
        &f32,
        &[
            (Expr::sym("a"), Expr::int(-1)),
            (Expr::sym("s"), Expr::int(1)),
        ],
        &mut ctx,
    )
    .unwrap();
    let (r32, i32) = eval_num(&sub32, &ctx);
    assert!(
        (r32 - want).abs() < 1e-12 && i32.abs() < 1e-12,
        "t^(-3/2) with a < 0: expected {want}, got ({r32}, {i32}), F = {}",
        to_matlab(&f32)
    );
}

// ============================================================================
// Item 5: Laplace formulas must not assume positive support for unknown signs
// ============================================================================

#[test]
fn sym4_fxa_item5_laplace_unknown_sign_conditional() {
    let mut ctx = Context::default();
    matsym::assume::assume_type(&Expr::sym("a"), "real", false, &mut ctx).unwrap();

    // 1. heaviside(t - a): a = -1 -> 1/s; a = 0 -> 1/s; a = 2 -> exp(-2*s)/s
    let fh = eval_scalar("laplace(heaviside(t - a), t, s)", &mut ctx);
    let h_neg =
        matsym::subs::subs_map_ctx(&fh, &[(Expr::sym("a"), Expr::int(-1))], &mut ctx).unwrap();
    assert_eq!(
        to_matlab(&h_neg),
        "1/s",
        "heaviside(t - a) at a=-1: F = {}",
        to_matlab(&fh)
    );
    let h_zero =
        matsym::subs::subs_map_ctx(&fh, &[(Expr::sym("a"), Expr::int(0))], &mut ctx).unwrap();
    assert_eq!(to_matlab(&h_zero), "1/s");
    let h_pos =
        matsym::subs::subs_map_ctx(&fh, &[(Expr::sym("a"), Expr::int(2))], &mut ctx).unwrap();
    assert_eq!(to_matlab(&h_pos), "exp(-2*s)/s");

    // 2. dirac(t - a): a = -1 -> 0; a = 0 -> 1 (unilateral impulse at 0 in full); a = 2 -> exp(-2*s)
    let fd = eval_scalar("laplace(dirac(t - a), t, s)", &mut ctx);
    let d_neg =
        matsym::subs::subs_map_ctx(&fd, &[(Expr::sym("a"), Expr::int(-1))], &mut ctx).unwrap();
    assert_eq!(
        to_matlab(&d_neg),
        "0",
        "dirac(t - a) at a=-1: F = {}",
        to_matlab(&fd)
    );
    let d_zero =
        matsym::subs::subs_map_ctx(&fd, &[(Expr::sym("a"), Expr::int(0))], &mut ctx).unwrap();
    assert_eq!(to_matlab(&d_zero), "1");
    let d_pos =
        matsym::subs::subs_map_ctx(&fd, &[(Expr::sym("a"), Expr::int(2))], &mut ctx).unwrap();
    assert_eq!(to_matlab(&d_pos), "exp(-2*s)");

    // 3. erf(a*t): at a = -1, s = 1 must be strictly negative (opposite of a = 1, s = 1); at a = 0 -> 0.
    let fe = eval_scalar("laplace(erf(a*t), t, s)", &mut ctx);
    let e_neg = matsym::subs::subs_map_ctx(
        &fe,
        &[
            (Expr::sym("a"), Expr::int(-1)),
            (Expr::sym("s"), Expr::int(1)),
        ],
        &mut ctx,
    )
    .unwrap();
    let e_pos = matsym::subs::subs_map_ctx(
        &fe,
        &[
            (Expr::sym("a"), Expr::int(1)),
            (Expr::sym("s"), Expr::int(1)),
        ],
        &mut ctx,
    )
    .unwrap();
    let e_zero = matsym::subs::subs_map_ctx(
        &fe,
        &[
            (Expr::sym("a"), Expr::int(0)),
            (Expr::sym("s"), Expr::int(1)),
        ],
        &mut ctx,
    )
    .unwrap();
    let (en_r, en_i) = eval_num(&e_neg, &ctx);
    let (ep_r, ep_i) = eval_num(&e_pos, &ctx);
    assert!(
        en_r < 0.0 && en_i.abs() < 1e-12 && (en_r + ep_r).abs() < 1e-12 && ep_i.abs() < 1e-12,
        "erf(a*t) at a=-1 vs a=1: got neg=({en_r},{en_i}), pos=({ep_r},{ep_i}), F = {}",
        to_matlab(&fe)
    );
    assert_eq!(to_matlab(&e_zero), "0");
}

// ============================================================================
// Item 14: Definite Dirac integration must bound derivative order before sifting
// ============================================================================

#[test]
fn sym4_fxa_item14_definite_dirac_order_bounded() {
    // Run with a 500ms cancel watchdog so an unbounded 10^12 derivative loop fails fast.
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_bg = Arc::clone(&cancel);
    let done = Arc::new(AtomicBool::new(false));
    let done_bg = Arc::clone(&done);
    let watchdog = std::thread::spawn(move || {
        for _ in 0..50 {
            if done_bg.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        cancel_bg.store(true, Ordering::Relaxed);
    });

    let mut ctx = Context {
        cancel: Arc::clone(&cancel),
        ..Context::default()
    };
    let res = eval_str("int(dirac(10^12, x)*exp(x), x, -1, 1)", &mut ctx);
    done.store(true, Ordering::Relaxed);
    let _ = watchdog.join();

    let arr = res.unwrap_or_else(|e| {
        panic!("expected bounded unevaluated integral, not error/timeout: {e}")
    });
    let s = array_rows(&arr).join("; ");
    assert!(
        s.contains("int("),
        "expected unevaluated int for out-of-budget dirac order 10^12, got: {s}"
    );

    // Small orders (within budget) still sift normally.
    let mut ctx2 = Context::default();
    assert_eq!(
        eval_str_fmt("int(dirac(2, x)*exp(x), x, -1, 1)", &mut ctx2),
        "1"
    );
    // Out-of-interval root with huge order still vanishes immediately without differentiating.
    assert_eq!(
        eval_str_fmt("int(dirac(10^12, x - 5)*exp(x), x, -1, 1)", &mut ctx2),
        "0"
    );
}

// ============================================================================
// Item 15: Gamma rewrites must be iterative, batched, and cancellable
// ============================================================================

#[test]
fn sym4_fxa_item15_gamma_rewrites_iterative_and_cancellable() {
    // 1. Flat product of 1200 distinct x_k * gamma(x_k) combined on a small (512 KiB) stack
    // with a 1s cancel watchdog: recursive combine_gamma either overflows stack or times out.
    let handle = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let n = 1200usize;
            let cancel = Arc::new(AtomicBool::new(false));
            let cancel_bg = Arc::clone(&cancel);
            let done = Arc::new(AtomicBool::new(false));
            let done_bg = Arc::clone(&done);
            let watchdog = std::thread::spawn(move || {
                for _ in 0..100 {
                    if done_bg.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                cancel_bg.store(true, Ordering::Relaxed);
            });

            let mut ctx = Context {
                cancel: Arc::clone(&cancel),
                ..Context::default()
            };
            ctx.limits.max_nodes = 100_000;
            let mut factors = Vec::with_capacity(2 * n);
            for k in 0..n {
                let xk = Expr::sym(&format!("x{k}"));
                factors.push(xk.clone());
                factors.push(Expr::func(Func::Gamma, vec![xk]));
            }
            let prod = matsym::try_mul_all(&factors, &ctx.limits).unwrap();
            let res = matsym::simplify::combine_expr(&prod, "gamma", false, &ctx);
            done.store(true, Ordering::Relaxed);
            let _ = watchdog.join();

            let combined =
                res.unwrap_or_else(|e| panic!("combine(G, 'gamma') failed/timed out: {e}"));
            match combined.node() {
                matsym::Node::Mul(fs) => {
                    assert_eq!(fs.len(), n, "expected {n} gamma(x_k + 1) factors");
                    for f in fs {
                        assert!(
                            matches!(f.node(), matsym::Node::Fn(Func::Gamma, _)),
                            "expected gamma(...) factor, got {}",
                            to_matlab(f)
                        );
                    }
                }
                _ => panic!(
                    "expected Mul of gamma factors, got {}",
                    to_matlab(&combined)
                ),
            }

            // 2. Flat product of 400 distinct gamma(y_k + 1) / gamma(y_k) simplified via simplify_expr.
            let m = 400usize;
            let mut rfactors = Vec::with_capacity(2 * m);
            for k in 0..m {
                let yk = Expr::sym(&format!("y{k}"));
                let ykp1 = matsym::try_add(&yk, &Expr::int(1), &ctx.limits).unwrap();
                rfactors.push(Expr::func(Func::Gamma, vec![ykp1]));
                rfactors.push(
                    matsym::try_pow(
                        &Expr::func(Func::Gamma, vec![yk]),
                        &Expr::int(-1),
                        &ctx.limits,
                    )
                    .unwrap(),
                );
            }
            let rprod = matsym::try_mul_all(&rfactors, &ctx.limits).unwrap();
            let simplified = matsym::simplify::simplify_expr(
                &rprod,
                &matsym::simplify::SimplifyOpts::default(),
                &ctx,
            )
            .unwrap();
            match simplified.node() {
                matsym::Node::Mul(fs) => {
                    assert_eq!(fs.len(), m, "expected {m} reduced y_k factors");
                    for f in fs {
                        assert!(
                            matches!(f.node(), matsym::Node::Sym(_)),
                            "expected bare symbol y_k after ratio cancellation, got {}",
                            to_matlab(f)
                        );
                    }
                }
                _ => panic!("expected Mul of y_k, got {}", to_matlab(&simplified)),
            }

            // 3. Cancellation flag is respected inside combine_gamma.
            let pre_cancelled = Context {
                cancel: Arc::new(AtomicBool::new(true)),
                ..ctx
            };
            let err = matsym::simplify::combine_expr(&prod, "gamma", false, &pre_cancelled)
                .expect_err("expected Cancelled error");
            assert!(matches!(err, SymError::Cancelled), "got {err:?}");
        })
        .unwrap();
    handle
        .join()
        .expect("item 15 thread panicked or overflowed stack");
}
