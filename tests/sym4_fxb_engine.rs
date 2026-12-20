//! Stage 4-5 review fix engine integration tests (piece fxb): items 7, 9, 10, 11, 12, 13 of
//! `docs/ref/sym4/review.md`.

use matrust::Engine;

fn run(e: &mut Engine, src: &str) -> String {
    match e.execute(src) {
        Ok(x) => x.output.concat(),
        Err(err) => panic!("{src}: {err}"),
    }
}

fn ok(src: &str) {
    let mut e = Engine::default();
    run(&mut e, src);
}

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let base = std::env::var_os("CARGO_TARGET_TMPDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let d = base.join(format!("sym4_fxb_engine_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn quoted(p: &std::path::Path) -> String {
    p.display().to_string().replace('\'', "''")
}

#[test]
fn sym4_fxb_engine_heaviside_at_origin_handle_and_file() {
    let d = tmp_dir("heaviside_origin");
    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quoted(&d)));

    // Preference = 1: handle, optimized file, and unoptimized file all give 1 at x = 0.
    run(
        &mut e,
        "syms x; \
         sympref('HeavisideAtOrigin', 1); \
         F = matlabFunction(heaviside(x)); \
         assert(F(0) == 1); \
         assert(F(-1) == 0); \
         assert(F(2) == 1); \
         assert(isnan(F(NaN))); \
         Fopt = matlabFunction(heaviside(x), 'File', 'hv_opt1', 'Optimize', true); \
         assert(Fopt(0) == 1 && Fopt(-1) == 0 && Fopt(2) == 1 && isnan(Fopt(NaN))); \
         Funopt = matlabFunction(heaviside(x), 'File', 'hv_unopt1', 'Optimize', false); \
         assert(Funopt(0) == 1 && Funopt(-1) == 0 && Funopt(2) == 1 && isnan(Funopt(NaN)));",
    );

    // Preference = 0 and NaN: handle and file match active preference.
    run(
        &mut e,
        "sympref('HeavisideAtOrigin', 0); \
         F0 = matlabFunction(heaviside(x)); \
         assert(F0(0) == 0 && F0(-1) == 0 && F0(2) == 1 && isnan(F0(NaN))); \
         F0f = matlabFunction(heaviside(x), 'File', 'hv_opt0', 'Optimize', true); \
         assert(F0f(0) == 0 && F0f(2) == 1); \
         sympref('HeavisideAtOrigin', NaN); \
         Fnan = matlabFunction(heaviside(x)); \
         assert(isnan(Fnan(0)) && Fnan(-1) == 0 && Fnan(2) == 1 && isnan(Fnan(NaN)));",
    );

    // Restore default
    run(&mut e, "sympref('HeavisideAtOrigin', 'default');");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn sym4_fxb_engine_optimize_does_not_shadow_callable_t2() {
    let d = tmp_dir("cse_callable_t2");
    std::fs::write(d.join("t2.m"), "function y = t2(x)\ny = x + 1;\nend\n").unwrap();

    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quoted(&d)));
    run(
        &mut e,
        "syms x; \
         matlabFunction(sin(x), str2sym('t2(x)') + sin(x), 'File', 'gen_opt', 'Optimize', true); \
         matlabFunction(sin(x), str2sym('t2(x)') + sin(x), 'File', 'gen_unopt', 'Optimize', false); \
         [a1, b1] = gen_opt(0); \
         [a2, b2] = gen_unopt(0); \
         assert(abs(a1) < 1e-12 && abs(b1 - 1) < 1e-12); \
         assert(abs(a2) < 1e-12 && abs(b2 - 1) < 1e-12); \
         [a3, b3] = gen_opt(1.5); \
         [a4, b4] = gen_unopt(1.5); \
         assert(abs(a3 - sin(1.5)) < 1e-12); \
         assert(abs(b3 - (2.5 + sin(1.5))) < 1e-12); \
         assert(abs(a3 - a4) < 1e-12 && abs(b3 - b4) < 1e-12);",
    );

    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn sym4_fxb_engine_piecewise_nan_and_overflow_const() {
    let d = tmp_dir("pw_nan_overflow");
    let mut e = Engine::default();
    run(&mut e, &format!("cd('{}');", quoted(&d)));

    // Item 7: piecewise(x < 0, 1, x > 0, 1, 5) at NaN must return 5 in both subs and matlabFunction.
    run(
        &mut e,
        "syms x; \
         P = piecewise(x < 0, sym(1), x > 0, sym(1), sym(5)); \
         assert(double(subs(P, x, sym(NaN))) == 5); \
         F = matlabFunction(P); \
         assert(F(NaN) == 5 && F(0) == 5 && F(-2) == 1 && F(3) == 1);",
    );

    // Item 8: diff(piecewise) must not expose lower-priority branch at kink x = 0.
    run(
        &mut e,
        "Pk = piecewise(x <= 0, -x, x < 1, x, 2*x); \
         dPk = diff(Pk, x); \
         assert(isnan(double(subs(dPk, x, 0)))); \
         assert(isnan(double(subs(dPk, x, 1)))); \
         assert(double(subs(dPk, x, -2)) == -1); \
         assert(double(subs(dPk, x, 0.5)) == 1); \
         assert(double(subs(dPk, x, 2)) == 2);",
    );

    // Item 11: piecewise(x > 0, sym(10)^400, 7) at x = -1 must return 7 (not NaN from 0*Inf).
    run(
        &mut e,
        "Q = piecewise(x > 0, sym(10)^400, 7); \
         Fq = matlabFunction(Q); \
         assert(Fq(-1) == 7); \
         assert(isinf(Fq(1)) && Fq(1) > 0); \
         Fqf = matlabFunction(Q, 'File', 'pw_big', 'Optimize', true); \
         assert(Fqf(-1) == 7 && isinf(Fqf(1)) && Fqf(1) > 0);",
    );

    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn sym4_fxb_engine_pulse_degenerate_bounds_and_nan() {
    ok("syms a b c x; \
        Ft = matlabFunction(triangularPulse(a, b, c, x), 'Vars', [a b c x]); \
        assert(abs(Ft(0, 0, 2, 1) - 0.5) < 1e-12); \
        assert(abs(Ft(0, 0, 2, 0) - 0.5) < 1e-12); \
        assert(abs(Ft(0, 2, 2, 1) - 0.5) < 1e-12); \
        assert(abs(Ft(0, 2, 2, 2) - 0.5) < 1e-12); \
        assert(Ft(1, 1, 1, 1) == 0); \
        assert(isnan(Ft(0, 1, 2, NaN))); \
        assert(Ft(0, 1, 2, Inf) == 0); \
        vt = Ft(0, 0, 2, [-1, 0, 1, 2, NaN]); \
        assert(vt(1) == 0 && abs(vt(2) - 0.5) < 1e-12 && abs(vt(3) - 0.5) < 1e-12 && vt(4) == 0 && isnan(vt(5))); \
        Fr = matlabFunction(rectangularPulse(x)); \
        assert(isnan(Fr(NaN))); \
        assert(Fr(0) == 1 && Fr(0.5) == 0.5 && Fr(2) == 0);");
}

#[test]
fn sym4_fxb_engine_nested_heaviside_20_levels() {
    ok("syms x; \
        g = x; \
        for k = 1:20, g = heaviside(g); end; \
        F = matlabFunction(g); \
        assert(F(1) == 1); \
        assert(F(-1) == 1); \
        assert(isnan(F(NaN)));");
}
