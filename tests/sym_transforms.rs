//! Symbolic stage 4 engine integration (piece t6): laplace/ilaplace, fourier/ifourier
//! (+ sympref FourierParameters), ztrans/iztrans, piecewise (incl. fplot), numeric double & sym
//! overloads of stage-4 step/pulse/special functions, sym overloads of base-MATLAB gamma/erf
//! families, vpa accuracy, and symfun preservation.
//! Expected values: SymPy 1.14 / mpmath 1.3 (`tool/ref-python.sh`) and public MathWorks doc pages.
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

fn fails(src: &str, part: &str) {
    let mut e = Engine::default();
    match e.execute(src) {
        Ok(_) => panic!("{src}: expected an error containing {part:?}"),
        Err(err) => assert!(err.contains(part), "{src}: {err}"),
    }
}

fn eval_f64(src: &str, var: &str) -> f64 {
    let mut e = Engine::default();
    run(&mut e, src);
    e.variables[var].data()[0]
}

fn assert_close(actual: f64, expected: f64, rel_tol: f64, label: &str) {
    let scale = expected.abs().max(1.0);
    assert!(
        (actual - expected).abs() <= rel_tol * scale,
        "{label}: actual={actual:.16e}, expected={expected:.16e}"
    );
}

// ---- Laplace and inverse Laplace transforms

#[test]
fn sym4_t6_laplace_elementary_and_defaults() {
    // SymPy: laplace_transform(t^2, t, s) = 2/s^3, exp(-3*t) -> 1/(s+3), sin(2*t) -> 2/(s^2+4).
    ok("syms t s a; \
        assert(isequal(laplace(t^2), 2/s^3)); \
        assert(isequal(laplace(exp(-3*t), t, s), 1/(s + 3))); \
        assert(isequal(laplace(sin(2*t), t, s), 2/(s^2 + 4))); \
        assert(isequal(laplace(exp(-a*t)*cos(2*t), t, s), (a + s)/((a + s)^2 + 4)));");
}

#[test]
fn sym4_t6_laplace_pulses_and_piecewise() {
    // SymPy: L{dirac(t - 2)} = exp(-2*s), L{heaviside(t - 3)} = exp(-3*s)/s,
    // L{rectangularPulse(1, 3, t)} = (exp(-s) - exp(-3*s))/s.
    ok("syms t s; \
        assert(isequal(laplace(dirac(t - 2), t, s), exp(-2*s))); \
        assert(isequal(laplace(heaviside(t - 3), t, s), exp(-3*s)/s)); \
        r = simplify(laplace(rectangularPulse(1, 3, t), t, s) - (exp(-s) - exp(-3*s))/s); \
        assert(isequal(r, sym(0))); \
        pw = piecewise(t < 1, 1, t >= 1, 0); \
        r2 = simplify(laplace(pw, t, s) - (1 - exp(-s))/s); \
        assert(isequal(r2, sym(0)));");
}

#[test]
fn sym4_t6_ilaplace_rational_and_shifts() {
    // SymPy: inverse_laplace_transform(1/(s-3), s, t) = exp(3*t),
    // 1/(s^2+4) -> sin(2*t)/2, exp(-2*s)/s -> heaviside(t - 2).
    ok("syms s t; \
        assert(isequal(ilaplace(1/(s - 3)), exp(3*t))); \
        assert(isequal(ilaplace(1/(s^2 + 4), s, t), sin(2*t)/2)); \
        assert(isequal(ilaplace(exp(-2*s)/s, s, t), heaviside(t - 2))); \
        f = ilaplace(1/((s + 1)*(s + 2)), s, t); \
        assert(isequal(simplify(f - (exp(-t) - exp(-2*t))), sym(0)));");
}

#[test]
fn sym4_t6_laplace_ode_harmonic_oscillator() {
    // y'' + y = 0, y(0) = 1, y'(0) = 0 -> y(t) = cos(t).
    ok("syms y(t) s Y; \
        eqn = diff(y, t, 2) + y == 0; \
        L = laplace(eqn, t, s); \
        L = subs(L, [laplace(y(t), t, s), y(0), subs(diff(y(t), t), t, 0)], [Y, 1, 0]); \
        Ysol = solve(L, Y); \
        ysol = ilaplace(Ysol, s, t); \
        assert(isequal(simplify(ysol - cos(t)), sym(0)));");
}

#[test]
fn sym4_t6_laplace_ode_driven_first_order() {
    // y' + 2*y = exp(-t), y(0) = 0 -> y(t) = exp(-t) - exp(-2*t).
    ok("syms y(t) s Y; \
        eqn = diff(y, t) + 2*y == exp(-t); \
        L = laplace(eqn, t, s); \
        L = subs(L, [laplace(y(t), t, s), y(0)], [Y, 0]); \
        Ysol = solve(L, Y); \
        ysol = ilaplace(Ysol, s, t); \
        assert(isequal(simplify(ysol - (exp(-t) - exp(-2*t))), sym(0)));");
}

// ---- Fourier / inverse Fourier and sympref('FourierParameters')

#[test]
fn sym4_t6_fourier_default_convention() {
    // Default MathWorks FourierParameters = [1, -1]: F(w) = int f(x) e^{-i w x} dx.
    // F{exp(-x^2)} = sqrt(pi)*exp(-w^2/4), F{dirac(x - 2)} = exp(-2*i*w), F{1} = 2*pi*dirac(w).
    ok("syms x w; \
        assert(isequal(simplify(fourier(exp(-x^2)) - sqrt(sym(pi))*exp(-w^2/4)), sym(0))); \
        assert(isequal(simplify(fourier(dirac(x - 2), x, w) - exp(-2i*w)), sym(0))); \
        assert(isequal(simplify(fourier(sym(1), x, w) - 2*sym(pi)*dirac(w)), sym(0)));");
}

#[test]
fn sym4_t6_ifourier_default_and_roundtrip() {
    // Default [1, -1]: ifourier(exp(-w^2/4)) = exp(-x^2)/sqrt(pi),
    // ifourier(2*pi*dirac(w)) = 1, round-trip on exp(-abs(x)).
    ok("syms w x; \
        assert(isequal(simplify(ifourier(exp(-w^2/4), w, x) - exp(-x^2)/sqrt(sym(pi))), sym(0))); \
        assert(isequal(simplify(ifourier(2*sym(pi)*dirac(w), w, x) - 1), sym(0))); \
        F = fourier(exp(-abs(x)), x, w); \
        assert(isequal(simplify(F - 2/(w^2 + 1)), sym(0))); \
        f_back = ifourier(F, w, x); \
        for xv = [-2.0, -0.5, 0.7, 1.5], \
            v1 = double(subs(f_back, x, xv)); \
            v2 = exp(-abs(xv)); \
            assert(abs(v1 - v2) < 1e-12); \
        end;");
}

#[test]
fn sym4_t6_sympref_fourier_parameters_get_set_default() {
    // sympref('FourierParameters') returns a 1x2 sym vector; 'default' restores [1, -1].
    ok("fp = sympref('FourierParameters'); \
        assert(isa(fp, 'sym')); \
        assert(isequal(size(fp), [1 2])); \
        assert(isequal(fp, sym([1, -1]))); \
        s = sympref(); \
        assert(isfield(s, 'FourierParameters')); \
        assert(isequal(s.FourierParameters, sym([1, -1]))); \
        old = sympref('FourierParameters', [1/sqrt(2*sym(pi)), 1]); \
        assert(isequal(old, sym([1, -1]))); \
        assert(isequal(sympref('FourierParameters'), [1/sqrt(2*sym(pi)), sym(1)])); \
        sympref('FourierParameters', 'default'); \
        assert(isequal(sympref('FourierParameters'), sym([1, -1]))); \
        sympref('FourierParameters', [1, -2*sym(pi)]); \
        sympref('default'); \
        assert(isequal(sympref('FourierParameters'), sym([1, -1])));");
}

#[test]
fn sym4_t6_fourier_with_unitary_parameters() {
    // Unitary convention [c, s] = [1/sqrt(2*pi), 1]:
    // F{exp(-x^2/2)} = exp(-w^2/2), F{dirac(x - 1)} = exp(i*w)/sqrt(2*pi).
    ok("syms x w; \
        sympref('FourierParameters', [1/sqrt(2*sym(pi)), 1]); \
        F = fourier(exp(-x^2/2), x, w); \
        assert(isequal(simplify(F - exp(-w^2/2)), sym(0))); \
        D = fourier(dirac(x - 1), x, w); \
        for wv = [-2.0, 0.5, 3.0], \
            assert(abs(double(subs(D, w, wv)) - exp(1i*wv)/sqrt(2*pi)) < 1e-12); \
        end; \
        f_back = ifourier(F, w, x); \
        assert(isequal(simplify(f_back - exp(-x^2/2)), sym(0))); \
        sympref('FourierParameters', 'default');");
}

#[test]
fn sym4_t6_fourier_with_signal_processing_parameters() {
    // Ordinary-frequency convention [c, s] = [1, -2*pi]:
    // F{dirac(x - 1)} = exp(-2*pi*i*w), F{exp(-pi*x^2)} = exp(-pi*w^2).
    ok("syms x w; \
        sympref('FourierParameters', [1, -2*sym(pi)]); \
        assert(isequal(simplify(fourier(dirac(x - 1), x, w) - exp(-2*pi*1i*w)), sym(0))); \
        assert(isequal(simplify(fourier(exp(-pi*x^2), x, w) - exp(-pi*w^2)), sym(0))); \
        assert(isequal(simplify(ifourier(exp(-pi*w^2), w, x) - exp(-pi*x^2)), sym(0))); \
        sympref('default');");
}

#[test]
fn sym4_t6_sympref_fourier_parameters_validation() {
    fails("sympref('FourierParameters', [0, 1])", "nonzero");
    fails("sympref('FourierParameters', [1, 0])", "nonzero");
    fails("sympref('FourierParameters', [1, 1i])", "real");
    fails("sympref('FourierParameters', [1, 2, 3])", "2-element");
}

// ---- Z-transform and inverse Z-transform

#[test]
fn sym4_t6_ztrans_elementary_and_defaults() {
    // SymPy/doc: Z{2^n} = z/(z-2), Z{n} = z/(z-1)^2, Z{kroneckerDelta(n - 3, 0)} = 1/z^3.
    ok("syms n z a; \
        assert(isequal(simplify(ztrans(2^n) - z/(z - 2)), sym(0))); \
        assert(isequal(simplify(ztrans(n, n, z) - z/(z - 1)^2), sym(0))); \
        assert(isequal(simplify(ztrans(a^n, n, z) - z/(z - a)), sym(0))); \
        assert(isequal(simplify(ztrans(kroneckerDelta(n - 3, 0), n, z) - 1/z^3), sym(0)));");
}

#[test]
fn sym4_t6_iztrans_rational_and_impulses() {
    // iztrans(z/(z - 2)) = 2^n, iztrans(z/(z - 1)^2) = n, iztrans(1/z^3) = kroneckerDelta(n - 3, 0).
    ok("syms z n; \
        assert(isequal(simplify(iztrans(z/(z - 2)) - 2^n), sym(0))); \
        assert(isequal(simplify(iztrans(z/(z - 1)^2, z, n) - n), sym(0))); \
        assert(isequal(iztrans(1/z^3, z, n), kroneckerDelta(n - 3, 0)));");
}

#[test]
fn sym4_t6_ztrans_roundtrip() {
    // Round-trip on geometric + ramp + trig sequence at n = 0..5.
    ok("syms n z; \
        f = 3^n + 2*n; \
        F = ztrans(f, n, z); \
        g = iztrans(F, z, n); \
        for k = 0:5, \
            assert(abs(double(subs(g, n, k)) - double(subs(f, n, k))) < 1e-12); \
        end;");
}

#[test]
fn sym4_t6_ztrans_difference_equation_linear() {
    // p(n+2) - 3*p(n+1) + 2*p(n) = 0, p(0) = 1, p(1) = 3 -> p(n) = 2^(n+1) - 1.
    ok("syms p(n) z P; \
        eqn = p(n + 2) - 3*p(n + 1) + 2*p(n) == 0; \
        Z = ztrans(eqn, n, z); \
        Z = subs(Z, [ztrans(p(n), n, z), p(0), p(1)], [P, 1, 3]); \
        Psol = solve(Z, P); \
        psol = iztrans(Psol, z, n); \
        for k = 0:6, \
            assert(abs(double(subs(psol, n, k)) - (2^(k + 1) - 1)) < 1e-12); \
        end;");
}

#[test]
fn sym4_t6_ztrans_difference_equation_fibonacci() {
    // p(n+2) - p(n+1) - p(n) = 0, p(0) = 1, p(1) = 1 -> 1, 1, 2, 3, 5, 8, 13.
    ok("syms p(n) z P; \
        eqn = p(n + 2) - p(n + 1) - p(n) == 0; \
        Z = ztrans(eqn, n, z); \
        Z = subs(Z, [ztrans(p(n), n, z), p(0), p(1)], [P, 1, 1]); \
        Psol = solve(Z, P); \
        psol = iztrans(Psol, z, n); \
        fib = [1 1 2 3 5 8 13]; \
        for k = 0:6, \
            assert(abs(double(subs(psol, n, k)) - fib(k + 1)) < 1e-11); \
        end;");
}

// ---- Piecewise and fplot(piecewise(...))

#[test]
fn sym4_t6_piecewise_creation_and_subs() {
    ok("syms x; \
        pw = piecewise(x < 0, -1, x > 0, 1, 0); \
        assert(isa(pw, 'sym')); \
        assert(isequal(subs(pw, x, -3), sym(-1))); \
        assert(isequal(subs(pw, x, 0), sym(0))); \
        assert(isequal(subs(pw, x, 5), sym(1))); \
        pw2 = piecewise(x < 0, x^2, x > 1, x); \
        assert(isnan(double(subs(pw2, x, sym(1)/2))));");
}

#[test]
fn sym4_t6_piecewise_diff_and_int() {
    // diff(piecewise(x < 0, -x, x >= 0, x^2), x) evaluated at x=-2 -> -1, x=3 -> 6.
    // int(piecewise(x < 0, 1, x >= 0, 2), x, -2, 3) = 1*2 + 2*3 = 8.
    ok("syms x; \
        pw = piecewise(x < 0, -x, x >= 0, x^2); \
        dpw = diff(pw, x); \
        assert(isequal(subs(dpw, x, -2), sym(-1))); \
        assert(isequal(subs(dpw, x, 3), sym(6))); \
        step_pw = piecewise(x < 0, 1, x >= 0, 2); \
        assert(isequal(int(step_pw, x, -2, 3), sym(8)));");
}

#[test]
fn sym4_t6_piecewise_limit_left_and_right() {
    ok("syms x; \
        pw = piecewise(x < 0, -1, x > 0, 2, 0); \
        assert(isequal(limit(pw, x, 0, 'left'), sym(-1))); \
        assert(isequal(limit(pw, x, 0, 'right'), sym(2)));");
}

#[test]
fn sym4_t6_piecewise_fplot_with_otherwise() {
    // fplot(piecewise(...)) builds a valid handle and plots samples matching the branches.
    let mut e = Engine::default();
    run(
        &mut e,
        "syms x; pw = piecewise(x < 0, -1, x > 0, 1, 0); p = fplot(pw, [-2 2]); \
         xd = get(p, 'XData'); yd = get(p, 'YData'); \
         assert(numel(xd) > 10); \
         assert(all(abs(yd(xd < -0.1) + 1) < 1e-12)); \
         assert(all(abs(yd(xd > 0.1) - 1) < 1e-12)); \
         close all;",
    );
}

#[test]
fn sym4_t6_piecewise_fplot_without_otherwise_and_matlab_function() {
    // Unmatched region evaluates to NaN in matlabFunction / fplot.
    let mut e = Engine::default();
    run(
        &mut e,
        "syms x; pw = piecewise(x < -1, -x, x > 1, x^2); \
         h = matlabFunction(pw); \
         assert(abs(h(-2) - 2) < 1e-12); \
         assert(isnan(h(0))); \
         assert(abs(h(3) - 9) < 1e-12); \
         p = fplot(pw, [-3 3]); \
         xd = get(p, 'XData'); yd = get(p, 'YData'); \
         assert(any(isnan(yd(abs(xd) < 0.5)))); \
         close all;",
    );
}

// ---- Numeric double & sym overloads of stage-4 functions (NUMERIC_TO_DOUBLE)

#[test]
fn sym4_t6_heaviside_double_and_sym() {
    ok("y = heaviside([-2 0 3]); \
        assert(isa(y, 'double')); \
        assert(isequal(y, [0 0.5 1])); \
        assert(isnan(heaviside(NaN))); \
        assert(isequal(heaviside(sym(-2)), sym(0))); \
        assert(isequal(heaviside(sym(0)), sym(1)/2)); \
        assert(isequal(heaviside(sym(3)), sym(1)));");
}

#[test]
fn sym4_t6_heaviside_at_origin_pref_double_and_sym() {
    ok("old = sympref('HeavisideAtOrigin', 1); \
        assert(isequal(old, sym(1)/2)); \
        d = heaviside(0); \
        assert(isa(d, 'double') && d == 1); \
        s = heaviside(sym(0)); \
        assert(isa(s, 'sym') && isequal(s, sym(1))); \
        syms x; \
        assert(isequal(subs(heaviside(x), x, 0), sym(1))); \
        sympref('HeavisideAtOrigin', 'default'); \
        assert(heaviside(0) == 0.5);");
}

#[test]
fn sym4_t6_dirac_double_and_sym() {
    ok("y = dirac([-1 0 2]); \
        assert(isa(y, 'double')); \
        assert(y(1) == 0 && isinf(y(2)) && y(2) > 0 && y(3) == 0); \
        assert(isa(dirac(1, 2), 'double') && dirac(1, 2) == 0); \
        assert(isnan(dirac(1, 0))); \
        assert(isequal(dirac(sym(0)), sym(Inf))); \
        assert(isequal(dirac(sym(5)), sym(0))); \
        syms x; \
        assert(isequal(int(dirac(x - 2)*x^2, x, -Inf, Inf), sym(4)));");
}

#[test]
fn sym4_t6_kronecker_delta_double_and_sym() {
    ok("y = kroneckerDelta([1 2 3], 2); \
        assert(isa(y, 'double')); \
        assert(isequal(y, [0 1 0])); \
        assert(isa(kroneckerDelta(0), 'double') && kroneckerDelta(0) == 1); \
        assert(kroneckerDelta(5) == 0); \
        syms n; \
        assert(isequal(kroneckerDelta(n, n), sym(1))); \
        assert(isequal(kroneckerDelta(sym(3), sym(4)), sym(0)));");
}

#[test]
fn sym4_t6_rectangular_pulse_double_and_sym() {
    ok("y = rectangularPulse([-1 -0.5 0 0.5 1]); \
        assert(isa(y, 'double')); \
        assert(isequal(y, [0 0.5 1 0.5 0])); \
        y3 = rectangularPulse(1, 3, [0 1 2 3 4]); \
        assert(isa(y3, 'double') && isequal(y3, [0 0.5 1 0.5 0])); \
        assert(isequal(rectangularPulse(sym(0)), sym(1))); \
        assert(isequal(rectangularPulse(sym(1), sym(3), sym(1)), sym(1)/2)); \
        syms x; \
        assert(isequal(int(rectangularPulse(1, 3, x), x, -Inf, Inf), sym(2)));");
}

#[test]
fn sym4_t6_triangular_pulse_double_and_sym() {
    ok("y = triangularPulse([-1 -0.5 0 0.5 1]); \
        assert(isa(y, 'double')); \
        assert(isequal(y, [0 0.5 1 0.5 0])); \
        y4 = triangularPulse(0, 1, 3, [0 0.5 1 2 3]); \
        assert(isa(y4, 'double') && max(abs(y4 - [0 0.5 1 0.5 0])) < 1e-15); \
        assert(isequal(triangularPulse(sym(0)), sym(1))); \
        assert(isequal(triangularPulse(sym(0), sym(1), sym(3), sym(2)), sym(1)/2)); \
        syms x; \
        assert(isequal(int(triangularPulse(0, 1, 3, x), x, -Inf, Inf), sym(3)/2));");
}

#[test]
fn sym4_t6_igamma_double_and_sym() {
    // mpmath: gammainc(2, 1) = 0.73575888234288464..., gammainc(1.5, 2) = 0.2317165520009807...
    let v1 = eval_f64("r = igamma(2, 1); assert(isa(r, 'double'));", "r");
    assert_close(v1, 0.735_758_882_342_884_7, 1e-13, "igamma(2, 1)");
    let v2 = eval_f64("r = igamma(1.5, 2); assert(isa(r, 'double'));", "r");
    assert_close(v2, 0.231_716_552_000_980_7, 1e-12, "igamma(1.5, 2)");
    ok("syms z; \
        assert(isequal(simplify(igamma(2, z) - exp(-z)*(z + 1)), sym(0))); \
        assert(isequal(igamma(sym(3), sym(0)), sym(2)));");
}

#[test]
fn sym4_t6_pochhammer_double_and_sym() {
    // SymPy/mpmath: rf(2, 3) = 24, rf(0.5, 2.5) = 1.1283791670955126...
    let v1 = eval_f64("r = pochhammer(2, 3); assert(isa(r, 'double'));", "r");
    assert_close(v1, 24.0, 1e-14, "pochhammer(2, 3)");
    let v2 = eval_f64("r = pochhammer(0.5, 2.5); assert(isa(r, 'double'));", "r");
    assert_close(
        v2,
        std::f64::consts::FRAC_2_SQRT_PI,
        1e-12,
        "pochhammer(0.5, 2.5)",
    );
    ok("syms x; \
        assert(isequal(expand(pochhammer(x, 3) - x*(x + 1)*(x + 2)), sym(0))); \
        assert(isequal(pochhammer(sym(2), sym(3)), sym(24)));");
}

#[test]
fn sym4_t6_erfi_double_and_sym() {
    // mpmath: erfi(1) = 1.6504257587975428..., erfi(0.5) = 0.6149520946965110...
    let v1 = eval_f64("r = erfi(1); assert(isa(r, 'double'));", "r");
    assert_close(v1, 1.650_425_758_797_542_8, 1e-12, "erfi(1)");
    let v2 = eval_f64("r = erfi(0.5); assert(isa(r, 'double'));", "r");
    assert_close(v2, 0.614_952_094_696_511, 1e-12, "erfi(0.5)");
    ok("syms x; \
        assert(isequal(erfi(sym(0)), sym(0))); \
        assert(isequal(simplify(diff(erfi(x), x) - 2*exp(x^2)/sqrt(sym(pi))), sym(0)));");
}

#[test]
fn sym4_t6_dawson_double_and_sym() {
    // mpmath: dawson(1) = 0.5380795069127684..., dawson(0.5) = 0.4244363835020223...
    let v1 = eval_f64("r = dawson(1); assert(isa(r, 'double'));", "r");
    assert_close(v1, 0.538_079_506_912_768_4, 1e-12, "dawson(1)");
    let v2 = eval_f64("r = dawson(0.5); assert(isa(r, 'double'));", "r");
    assert_close(v2, 0.424_436_383_502_022_3, 1e-12, "dawson(0.5)");
    ok("syms x; \
        assert(isequal(dawson(sym(0)), sym(0))); \
        assert(isequal(simplify(diff(dawson(x), x) - (1 - 2*x*dawson(x))), sym(0)));");
}

#[test]
fn sym4_t6_numeric_overloads_preserve_class_double() {
    // All 9 NUMERIC_TO_DOUBLE stage-4 names return double on numeric inputs and sym on sym inputs.
    ok(
        "assert(isa(heaviside(1), 'double') && isa(heaviside(sym(1)), 'sym')); \
        assert(isa(dirac(1), 'double') && isa(dirac(sym(1)), 'sym')); \
        assert(isa(kroneckerDelta(1, 1), 'double') && isa(kroneckerDelta(sym(1), 1), 'sym')); \
        assert(isa(rectangularPulse(0), 'double') && isa(rectangularPulse(sym(0)), 'sym')); \
        assert(isa(triangularPulse(0), 'double') && isa(triangularPulse(sym(0)), 'sym')); \
        assert(isa(igamma(2, 1), 'double') && isa(igamma(sym(2), 1), 'sym')); \
        assert(isa(pochhammer(2, 3), 'double') && isa(pochhammer(sym(2), 3), 'sym')); \
        assert(isa(erfi(1), 'double') && isa(erfi(sym(1)), 'sym')); \
        assert(isa(dawson(1), 'double') && isa(dawson(sym(1)), 'sym'));",
    );
}

// ---- Symbolic overloads of existing base-MATLAB special functions + vpa + symfun

#[test]
fn sym4_t6_gamma_gammaln_beta_sym_and_double_unshadowed() {
    // Numeric paths stay double (base MATLAB); sym inputs route to matsym.
    ok(
        "assert(isa(gamma(5), 'double') && abs(gamma(5) - 24) < 1e-12); \
        assert(isa(gammaln(10), 'double') && abs(gammaln(10) - log(362880)) < 1e-12); \
        assert(isa(beta(2, 3), 'double') && abs(beta(2, 3) - 1/12) < 1e-14); \
        assert(isa(gamma(sym(1)/2), 'sym') && isequal(gamma(sym(1)/2), sqrt(sym(pi)))); \
        assert(isa(gammaln(sym(5)), 'sym') && isequal(gammaln(sym(5)), log(sym(24)))); \
        assert(isa(beta(sym(2), sym(3)), 'sym') && isequal(beta(sym(2), sym(3)), sym(1)/12)); \
        syms x; \
        assert(isequal(limit(x*gamma(x), x, 0), sym(1)));",
    );
}

#[test]
fn sym4_t6_erf_erfc_erfinv_erfcinv_sym_and_double_unshadowed() {
    ok(
        "assert(isa(erf(0.5), 'double') && abs(erf(0.5) - 0.5204998778130465) < 1e-12); \
        assert(isa(erfc(0.5), 'double') && abs(erfc(0.5) - 0.4795001221869535) < 1e-12); \
        assert(isa(erfinv(0.5), 'double') && abs(erfinv(0.5) - 0.4769362762044699) < 1e-12); \
        assert(isa(erfcinv(0.5), 'double') && abs(erfcinv(0.5) - 0.4769362762044699) < 1e-12); \
        syms x; \
        assert(isa(erf(x), 'sym') && isequal(erf(sym(0)), sym(0))); \
        assert(isa(erfc(x), 'sym') && isequal(erfc(sym(0)), sym(1))); \
        assert(isa(erfinv(x), 'sym') && isequal(erfinv(sym(0)), sym(0))); \
        assert(isa(erfcinv(x), 'sym') && isequal(erfcinv(sym(1)), sym(0))); \
        assert(isequal(simplify(erf(x) + erfc(x)), sym(1))); \
        assert(isequal(simplify(diff(erf(x), x) - 2*exp(-x^2)/sqrt(sym(pi))), sym(0)));",
    );
}

#[test]
fn sym4_t6_vpa_gamma_family_accuracy() {
    // mpmath 40-digit references checked at 32 digits (tolerance 1e-27):
    // gamma(1/3) = 2.6789385347077476336556929409747
    // gammaln(5/2) = 0.2846828704729191596324946696827
    // beta(1/2, 1/3) = 4.2065463159763627835250572371509
    // igamma(2, 1) = 0.73575888234288464319104754032292
    ok(
        "assert(abs(double(vpa(gamma(sym(1)/3), 32) - str2sym('2.6789385347077476336556929409747'))) < 1e-26); \
        assert(abs(double(vpa(gammaln(sym(5)/2), 32) - str2sym('0.2846828704729191596324946696827'))) < 1e-26); \
        assert(abs(double(vpa(beta(sym(1)/2, sym(1)/3), 32) - str2sym('4.2065463159763627835250572371509'))) < 1e-26); \
        assert(abs(double(vpa(igamma(sym(2), sym(1)), 32) - str2sym('0.73575888234288464319104754032292'))) < 1e-26);",
    );
}

#[test]
fn sym4_t6_vpa_erf_family_accuracy() {
    // mpmath 40-digit references checked at 32 digits (tolerance 1e-26):
    // erf(1) = 0.84270079294971486934122063508261
    // erfc(1) = 0.15729920705028513065877936491739
    // erfi(1) = 1.6504257587975428760253377295614
    // erfinv(1/2) = 0.47693627620446987338141835364313
    // dawson(1) = 0.53807950691276841913638742040756
    ok(
        "assert(abs(double(vpa(erf(sym(1)), 32) - str2sym('0.84270079294971486934122063508261'))) < 1e-26); \
        assert(abs(double(vpa(erfc(sym(1)), 32) - str2sym('0.15729920705028513065877936491739'))) < 1e-26); \
        assert(abs(double(vpa(erfi(sym(1)), 32) - str2sym('1.6504257587975428760253377295614'))) < 1e-26); \
        assert(abs(double(vpa(erfinv(sym(1)/2), 32) - str2sym('0.47693627620446987338141835364313'))) < 1e-26); \
        assert(abs(double(vpa(erfcinv(sym(1)/2), 32) - str2sym('0.47693627620446987338141835364313'))) < 1e-26); \
        assert(abs(double(vpa(dawson(sym(1)), 32) - str2sym('0.53807950691276841913638742040756'))) < 1e-26);",
    );
}

#[test]
fn sym4_t6_symfun_keep_stage4_elementwise() {
    // Stage-4 elementwise functions applied to a symfun preserve symfun class & argnames.
    ok("syms f(x); f(x) = x + 1; \
        for g = {heaviside(f), dirac(f), kroneckerDelta(f, 0), rectangularPulse(f), \
                 triangularPulse(f), gammaln(f), igamma(2, f), pochhammer(f, 2), \
                 beta(f, 2), erf(f), erfc(f), erfi(f), erfinv(f), erfcinv(f), dawson(f)}, \
            v = g{1}; \
            assert(isa(v, 'symfun')); \
            assert(isequal(argnames(v), x)); \
        end; \
        h = erf(f); \
        assert(isequal(h(-1), sym(0)));");
}

#[test]
fn sym4_t6_symbolic_factorial_and_nchoosek_via_gamma() {
    // Stage 4 t2: symbolic factorial/nchoosek rewrite/simplify via gamma.
    ok("syms n k; \
        assert(isequal(rewrite(factorial(n), 'gamma'), gamma(n + 1))); \
        assert(isequal(rewrite(nchoosek(n, k), 'gamma'), gamma(n + 1)/(gamma(k + 1)*gamma(n - k + 1)))); \
        assert(isequal(simplify(rewrite(factorial(n + 1)/factorial(n), 'gamma')), n + 1)); \
        assert(abs(double(factorial(sym(1)/2)) - sqrt(pi)/2) < 1e-13); \
        assert(isequal(nchoosek(sym(5), sym(2)), sym(10)));");
}
