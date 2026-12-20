//! Symbolic stage 5 p3: `fplot3`, `fimplicit`, `fsurf`, `fcontour`, `fmesh`,
//! `fpolarplot` (function handles, `sym`, `symfun`, symbolic equations and
//! intervals) plus parametric 2-D `fplot(xt, yt)`.
//!
//! Reference values generated with SymPy 1.14 via
//! `tool/ref-python.sh tool/refs/symbolic/sym4_p3_refs.py`.
use matrust::{
    Array, Engine, Matrix,
    plot::{Figure, PlotKind, view3d},
};
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_3, FRAC_PI_4, FRAC_PI_6, PI, TAU};
use std::sync::atomic::Ordering;

fn run(source: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}: {err}"));
    e
}

fn error_of(source: &str) -> String {
    match Engine::default().execute(source) {
        Ok(_) => panic!("{source} should fail"),
        Err(e) => e.to_string(),
    }
}

fn matrix(e: &Engine, name: &str) -> Matrix {
    match e.array(name) {
        Some(Array::Numeric(m)) => m,
        other => panic!("{name} is not numeric: {other:?}"),
    }
}

fn num(e: &Engine, name: &str) -> Vec<f64> {
    matrix(e, name).data().to_vec()
}

fn text(e: &Engine, name: &str) -> String {
    match e.array(name) {
        Some(Array::Character(c)) => c.to_utf8(&e.cancellation()).unwrap(),
        other => panic!("{name} is not text: {other:?}"),
    }
}

fn figure(e: &Engine) -> &Figure {
    e.figure.as_ref().expect("expected a figure")
}

fn close(a: f64, b: f64, tol: f64) {
    assert!((a - b).abs() < tol, "got {a}, expected {b} (tol {tol})");
}

// ===================================================================== fplot3

#[test]
fn sym4_p3_fplot3_handle_helix() {
    // SymPy ref: helix (cos(t), sin(t), t) on [0, 2*pi] with 121 points
    // hits exact multiples of pi/60 including t = 0, pi/3, pi/2, pi, 2*pi.
    let e = run(
        "h = fplot3(@(t) cos(t), @(t) sin(t), @(t) t, [0, 2*pi], 'MeshDensity', 121); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (x, y, z) = (num(&e, "X"), num(&e, "Y"), num(&e, "Z"));
    assert_eq!(x.len(), 121);
    assert_eq!(figure(&e).axes.view, view3d::VIEW_3D);
    for ((&xv, &yv), &zv) in x.iter().zip(&y).zip(&z) {
        close(xv, zv.cos(), 1e-12);
        close(yv, zv.sin(), 1e-12);
    }
    // Check exact SymPy sample points: idx 0 (0), 20 (pi/3), 30 (pi/2), 60 (pi), 120 (2*pi).
    close(x[0], 1.0, 1e-12);
    close(y[0], 0.0, 1e-12);
    close(z[0], 0.0, 1e-12);
    close(x[20], 0.5, 1e-12);
    close(y[20], 0.8660254037844386, 1e-12);
    close(z[20], FRAC_PI_3, 1e-12);
    close(x[30], 0.0, 1e-12);
    close(y[30], 1.0, 1e-12);
    close(z[30], FRAC_PI_2, 1e-12);
    close(x[60], -1.0, 1e-12);
    close(y[60], 0.0, 1e-12);
    close(z[60], PI, 1e-12);
    close(x[120], 1.0, 1e-12);
    close(y[120], 0.0, 1e-12);
    close(z[120], TAU, 1e-12);
}

#[test]
fn sym4_p3_fplot3_sym_helix() {
    let e = run(
        "syms t; h = fplot3(cos(t), sin(t), t, [0, 2*pi], 'MeshDensity', 121); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (x, y, z) = (num(&e, "X"), num(&e, "Y"), num(&e, "Z"));
    assert_eq!(x.len(), 121);
    for ((&xv, &yv), &zv) in x.iter().zip(&y).zip(&z) {
        close(xv, zv.cos(), 1e-12);
        close(yv, zv.sin(), 1e-12);
    }
    close(x[20], 0.5, 1e-12);
    close(y[20], 0.8660254037844386, 1e-12);
    close(z[20], FRAC_PI_3, 1e-12);
}

#[test]
fn sym4_p3_fplot3_sym_interval_and_default_range() {
    let e = run("syms t; h = fplot3(cos(t), sin(t), t, [0, 2*sym(pi)]); \
         Z = h.ZData; X = h.XData; Y = h.YData;");
    let (x, y, z) = (num(&e, "X"), num(&e, "Y"), num(&e, "Z"));
    assert!(z.len() >= 23 && z.len() <= 5000);
    close(z[0], 0.0, 1e-12);
    close(*z.last().unwrap(), TAU, 1e-12);
    for ((&xv, &yv), &zv) in x.iter().zip(&y).zip(&z) {
        close(xv, zv.cos(), 1e-9);
        close(yv, zv.sin(), 1e-9);
    }
    for i in 0..z.len() - 1 {
        let tm = 0.5 * (z[i] + z[i + 1]);
        close(0.5 * (x[i] + x[i + 1]), tm.cos(), 5e-3);
        close(0.5 * (y[i] + y[i + 1]), tm.sin(), 5e-3);
    }
    // Default interval [-5, 5].
    let e2 = run("syms t; h = fplot3(cos(t), sin(t), t); X = h.XData; Y = h.YData; Z = h.ZData;");
    let (x2, y2, z2) = (num(&e2, "X"), num(&e2, "Y"), num(&e2, "Z"));
    assert!(z2.len() >= 23 && z2.len() <= 5000);
    close(z2[0], -5.0, 1e-12);
    close(*z2.last().unwrap(), 5.0, 1e-12);
    for ((&xv, &yv), &zv) in x2.iter().zip(&y2).zip(&z2) {
        close(xv, zv.cos(), 1e-9);
        close(yv, zv.sin(), 1e-9);
    }
}

#[test]
fn sym4_p3_fplot3_symfun() {
    let e = run(
        "syms fx(t) fy(t) fz(t); fx(t) = cos(t); fy(t) = sin(t); fz(t) = 2*t; \
         h = fplot3(fx, fy, fz, [0, pi], 'MeshDensity', 61); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (x, y, z) = (num(&e, "X"), num(&e, "Y"), num(&e, "Z"));
    assert!(x.len() >= 61);
    for ((&xv, &yv), &zv) in x.iter().zip(&y).zip(&z) {
        let tv = 0.5 * zv;
        close(xv, tv.cos(), 1e-12);
        close(yv, tv.sin(), 1e-12);
    }
    close(*z.last().unwrap(), TAU, 1e-12);
}

#[test]
fn sym4_p3_fplot3_linespec_and_properties() {
    let e = run("syms t; h = fplot3(cos(t), sin(t), t, [0, pi], 'r--o', \
         'LineWidth', 2.5, 'DisplayName', 'helix', 'MeshDensity', 25); \
         c = h.Color; w = h.LineWidth; ls = h.LineStyle; mk = h.Marker; dn = h.DisplayName;");
    assert_eq!(num(&e, "c"), vec![1., 0., 0.]);
    assert_eq!(num(&e, "w"), vec![2.5]);
    assert_eq!(text(&e, "ls"), "--");
    assert_eq!(text(&e, "mk"), "o");
    assert_eq!(text(&e, "dn"), "helix");
}

#[test]
fn sym4_p3_fplot3_constant_component_and_nonvectorized() {
    let e = run(
        "syms t; h = fplot3(cos(t), sin(t), sym(3), [0, 2*pi], 'MeshDensity', 21); \
         Z = h.ZData;",
    );
    let z = num(&e, "Z");
    assert!(z.len() >= 21);
    assert!(z.iter().all(|&v| (v - 3.0).abs() < 1e-12));
    // Non-vectorized handle using matrix power `^`.
    let e2 = run(
        "h = fplot3(@(t) t, @(t) t^2, @(t) t^3, [-2, 2], 'MeshDensity', 5); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (x2, y2, z2) = (num(&e2, "X"), num(&e2, "Y"), num(&e2, "Z"));
    assert!(x2.len() >= 5);
    for ((&tv, &yv), &zv) in x2.iter().zip(&y2).zip(&z2) {
        close(yv, tv * tv, 1e-12);
        close(zv, tv * tv * tv, 1e-12);
    }
    for &tv in &[-2.0_f64, -1.0, 0.0, 1.0, 2.0] {
        assert!(x2.iter().any(|&xv| (xv - tv).abs() < 1e-12));
    }
}

#[test]
fn sym4_p3_fplot3_errors() {
    assert!(error_of("syms t; fplot3(cos(t), sin(t))").contains("three functions"));
    assert!(
        error_of("syms s t; fplot3(cos(t), sin(s), t)").contains("Too many symbolic variables")
    );
    assert!(error_of("syms t; fplot3(cos(t), sin(t), t, [2, 1])").contains("increasing"));
    assert!(error_of("syms t; fplot3(cos(t), sin(t), t, [1, 2, 3])").contains("[min max]"));
    assert!(
        error_of("syms t; fplot3(cos(t), sin(t), t, 'MeshDensity', 1)").contains("MeshDensity")
    );
    assert!(
        error_of("syms t; fplot3(cos(t), sin(t), t, 'MeshDensity', 9999)").contains("MeshDensity")
    );
}

#[test]
fn sym4_fxc_fplot3_narrow_peak_adaptive() {
    // Review item 17: narrow peak at t = 0.5 with MeshDensity = 2 must be detected
    // by adaptive refinement rather than drawing a flat line between the endpoints.
    let e = run(
        "h = fplot3(@(t) t, @(t) exp(-1e8*(t - 0.5).^2), @(t) 0.*t, [0, 1], 'MeshDensity', 2); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (x, y, z) = (num(&e, "X"), num(&e, "Y"), num(&e, "Z"));
    assert!(x.len() > 2 && x.len() <= 5000, "unexpected len {}", x.len());
    close(x[0], 0.0, 1e-12);
    close(*x.last().unwrap(), 1.0, 1e-12);
    let (peak_idx, &peak_y) = y
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap();
    assert!(peak_y > 0.99, "expected peak near 1.0, got {peak_y}");
    close(x[peak_idx], 0.5, 1e-4);
    for ((&xv, &yv), &zv) in x.iter().zip(&y).zip(&z) {
        let expected_y = (-1e8 * (xv - 0.5) * (xv - 0.5)).exp();
        close(yv, expected_y, 1e-12);
        close(zv, 0.0, 1e-12);
    }

    // Symbolic expression with default MeshDensity (23) also captures a narrow peak.
    let es = run(
        "syms t; h = fplot3(t, exp(-1e6*(t - 0.5)^2), sin(t), [0, 1]); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (xs, ys, zs) = (num(&es, "X"), num(&es, "Y"), num(&es, "Z"));
    let max_ys = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(max_ys > 0.99, "expected symbolic peak > 0.99, got {max_ys}");
    for ((&xv, &yv), &zv) in xs.iter().zip(&ys).zip(&zs) {
        close(yv, (-1e6 * (xv - 0.5) * (xv - 0.5)).exp(), 1e-12);
        close(zv, xv.sin(), 1e-12);
    }
}

#[test]
fn sym4_fxc_fplot3_default_density_linear_and_curved() {
    // MathWorks fplot3 doc: default MeshDensity is 23 initial evaluation points.
    // A straight 3-D line needs no refinement beyond the 23 initial points.
    let e_lin = run("h = fplot3(@(t) t, @(t) 2*t + 1, @(t) -t, [0, 1]); \
         X = h.XData; Y = h.YData; Z = h.ZData;");
    let (xl, yl, zl) = (num(&e_lin, "X"), num(&e_lin, "Y"), num(&e_lin, "Z"));
    assert_eq!(xl.len(), 23, "linear curve should keep 23 initial points");
    close(xl[0], 0.0, 1e-12);
    close(*xl.last().unwrap(), 1.0, 1e-12);
    for ((&xv, &yv), &zv) in xl.iter().zip(&yl).zip(&zl) {
        close(yv, 2.0 * xv + 1.0, 1e-12);
        close(zv, -xv, 1e-12);
    }

    // A curved helix on default [-5, 5] refines beyond 23 to stay geometrically accurate.
    let e_curv = run("syms t; h = fplot3(cos(t), sin(t), t); \
         X = h.XData; Y = h.YData; Z = h.ZData;");
    let (xc, yc, zc) = (num(&e_curv, "X"), num(&e_curv, "Y"), num(&e_curv, "Z"));
    assert!(
        xc.len() > 23 && xc.len() <= 5000,
        "expected adaptive refinement > 23 points, got {}",
        xc.len()
    );
    close(zc[0], -5.0, 1e-12);
    close(*zc.last().unwrap(), 5.0, 1e-12);
    for i in 0..zc.len() - 1 {
        let tm = 0.5 * (zc[i] + zc[i + 1]);
        let xm_lin = 0.5 * (xc[i] + xc[i + 1]);
        let ym_lin = 0.5 * (yc[i] + yc[i + 1]);
        assert!((tm.cos() - xm_lin).abs() < 5e-3);
        assert!((tm.sin() - ym_lin).abs() < 5e-3);
    }
}

// ===================================================================== fimplicit

#[test]
fn sym4_p3_fimplicit_sym_unit_circle() {
    // SymPy ref: x^2 + y^2 - 1 = 0 has radius 1.
    let e = run("syms x y; h = fimplicit(x^2 + y^2 - 1); \
         X = h.XData; Y = h.YData; xl = get(gca, 'XLim'); yl = get(gca, 'YLim');");
    let (x, y) = (num(&e, "X"), num(&e, "Y"));
    let pts: Vec<(f64, f64)> = x
        .into_iter()
        .zip(y)
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(
        pts.len() > 50,
        "expected >50 circle points, got {}",
        pts.len()
    );
    for (a, b) in &pts {
        assert!(
            (a * a + b * b - 1.0).abs() < 1e-2,
            "point ({a}, {b}) off unit circle"
        );
    }
    assert_eq!(num(&e, "xl"), vec![-5., 5.]);
    assert_eq!(num(&e, "yl"), vec![-5., 5.]);
}

#[test]
fn sym4_p3_fimplicit_sym_equation_radius_2() {
    // SymPy ref: x^2 + y^2 == 4 rewritten to x^2 + y^2 - 4 = 0.
    let e = run("syms x y; h = fimplicit(x^2 + y^2 == 4, [-3, 3]); \
         X = h.XData; Y = h.YData; xl = get(gca, 'XLim');");
    let (x, y) = (num(&e, "X"), num(&e, "Y"));
    let pts: Vec<(f64, f64)> = x
        .into_iter()
        .zip(y)
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(pts.len() > 100);
    for (a, b) in &pts {
        assert!(
            (a * a + b * b - 4.0).abs() < 1e-2,
            "point ({a}, {b}) off r=2 circle"
        );
    }
    assert_eq!(num(&e, "xl"), vec![-3., 3.]);
}

#[test]
fn sym4_p3_fimplicit_symfun_and_sym_interval() {
    let e = run("syms f(x, y); f(x, y) = x^2 + y^2 - 1; \
         h = fimplicit(f, sym([-2, 2])); X = h.XData; Y = h.YData;");
    let pts: Vec<(f64, f64)> = num(&e, "X")
        .into_iter()
        .zip(num(&e, "Y"))
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(pts.len() > 80);
    for (a, b) in &pts {
        assert!((a * a + b * b - 1.0).abs() < 1e-2);
    }
    // symfun holding an equation lhs == rhs.
    let e2 = run("syms g(x, y); g(x, y) = x^2 + y^2 == 4; \
         h = fimplicit(g, [-sym(3), sym(3)]); X = h.XData; Y = h.YData;");
    let pts2: Vec<(f64, f64)> = num(&e2, "X")
        .into_iter()
        .zip(num(&e2, "Y"))
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(pts2.len() > 80);
    for (a, b) in &pts2 {
        assert!((a * a + b * b - 4.0).abs() < 1e-2);
    }
}

#[test]
fn sym4_p3_fimplicit_single_var_x_and_y() {
    // 1-var equation x == 1 -> vertical line x = 1; y == -2 -> horizontal line y = -2.
    let e = run("syms x; h = fimplicit(x == 1, [-3 3]); X = h.XData;");
    let xs: Vec<f64> = num(&e, "X").into_iter().filter(|v| v.is_finite()).collect();
    assert!(!xs.is_empty());
    assert!(xs.iter().all(|&v| (v - 1.0).abs() < 1e-2));

    let e2 = run("syms y; h = fimplicit(y == -2, [-3 3]); Y = h.YData;");
    let ys: Vec<f64> = num(&e2, "Y")
        .into_iter()
        .filter(|v| v.is_finite())
        .collect();
    assert!(!ys.is_empty());
    assert!(ys.iter().all(|&v| (v + 2.0).abs() < 1e-2));
}

#[test]
fn sym4_p3_fimplicit_linespec_and_asymmetric_interval() {
    let e = run(
        "syms x y; h = fimplicit(y == x, [-2 4 -1 3], 'r--', 'LineWidth', 2, 'MeshDensity', 61); \
         X = h.XData; Y = h.YData; c = h.Color; ls = h.LineStyle; w = h.LineWidth; \
         xl = get(gca, 'XLim'); yl = get(gca, 'YLim');",
    );
    let pts: Vec<(f64, f64)> = num(&e, "X")
        .into_iter()
        .zip(num(&e, "Y"))
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(!pts.is_empty());
    for (a, b) in &pts {
        assert!((a - b).abs() < 1e-2);
    }
    assert_eq!(num(&e, "c"), vec![1., 0., 0.]);
    assert_eq!(text(&e, "ls"), "--");
    assert_eq!(num(&e, "w"), vec![2.]);
    assert_eq!(num(&e, "xl"), vec![-2., 4.]);
    assert_eq!(num(&e, "yl"), vec![-1., 3.]);
}

#[test]
fn sym4_p3_fimplicit_errors_and_empty_zero_set() {
    assert!(
        error_of("syms x y z; fimplicit(x + y + z == 0)").contains("Too many symbolic variables")
    );
    assert!(error_of("syms x y; fimplicit(x + y, x - y)").contains("one function"));
    assert!(error_of("syms x y; fimplicit(x^2 + y^2 - 1, [3, 1])").contains("increasing"));
    // Strictly positive expression has no zero contour, should produce NaN line without crashing.
    let e = run("syms x y; h = fimplicit(x^2 + y^2 + 10); X = h.XData;");
    assert!(num(&e, "X").iter().all(|v| v.is_nan()));
}

// ===================================================================== fsurf

#[test]
fn sym4_p3_fsurf_sym_paraboloid() {
    // SymPy ref: paraboloid z = x^2 + y^2 on [-2, 2] with MeshDensity = 5 -> grid {-2,-1,0,1,2}.
    let e = run("syms x y; h = fsurf(x^2 + y^2, [-2 2], 'MeshDensity', 5); \
         X = h.XData; Y = h.YData; Z = h.ZData;");
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    assert_eq!((zm.rows(), zm.cols()), (5, 5));
    assert_eq!(figure(&e).axes.view, view3d::VIEW_3D);
    for r in 0..5 {
        for c in 0..5 {
            let (xv, yv, zv) = (xm.get(r, c), ym.get(r, c), zm.get(r, c));
            close(zv, xv * xv + yv * yv, 1e-12);
        }
    }
    // Check specific SymPy points: (-2,-2)->8, (0,0)->0, (1,2)->5, (2,-1)->5.
    close(zm.get(0, 0), 8.0, 1e-12);
    close(zm.get(2, 2), 0.0, 1e-12);
    close(zm.get(4, 3), 5.0, 1e-12);
    close(zm.get(1, 4), 5.0, 1e-12);
}

#[test]
fn sym4_p3_fsurf_symfun_preserves_arg_order() {
    // symfun f(y, x) = x + 2*y: first grid is first arg (y), second grid is second arg (x).
    let e = run("syms f(y, x); f(y, x) = x + 2*y; \
         h = fsurf(f, [0 1 0 2], 'MeshDensity', 3); \
         X = h.XData; Y = h.YData; Z = h.ZData;");
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    for r in 0..3 {
        for c in 0..3 {
            // f(gx, gy) = gy + 2*gx because f's args are (y, x).
            close(zm.get(r, c), ym.get(r, c) + 2.0 * xm.get(r, c), 1e-12);
        }
    }
}

#[test]
fn sym4_p3_fsurf_one_var_x_and_y() {
    // MathWorks doc: 1-var sin(x) varies along x; sin(y) varies along y.
    let ex = run(
        "syms x; h = fsurf(sin(x), [-pi/2 pi/2], 'MeshDensity', 5); \
         X = h.XData; Z = h.ZData;",
    );
    let (xm, zm) = (matrix(&ex, "X"), matrix(&ex, "Z"));
    for r in 0..5 {
        for c in 0..5 {
            close(zm.get(r, c), xm.get(r, c).sin(), 1e-12);
        }
    }
    close(zm.get(0, 0), -1.0, 1e-12);
    close(zm.get(0, 2), 0.0, 1e-12);
    close(zm.get(0, 4), 1.0, 1e-12);

    let ey = run(
        "syms y; h = fsurf(sin(y), [-pi/2 pi/2], 'MeshDensity', 5); \
         Y = h.YData; Z = h.ZData;",
    );
    let (ym, zym) = (matrix(&ey, "Y"), matrix(&ey, "Z"));
    for r in 0..5 {
        for c in 0..5 {
            close(zym.get(r, c), ym.get(r, c).sin(), 1e-12);
        }
    }
    close(zym.get(0, 0), -1.0, 1e-12);
    close(zym.get(2, 0), 0.0, 1e-12);
    close(zym.get(4, 0), 1.0, 1e-12);
}

#[test]
fn sym4_p3_fsurf_constant_sym() {
    let e = run("h = fsurf(sym(3) + sym(1)/2, [-1 1], 'MeshDensity', 4); Z = h.ZData;");
    let z = num(&e, "Z");
    assert_eq!(z.len(), 16);
    assert!(z.iter().all(|&v| (v - 3.5).abs() < 1e-12));
}

#[test]
fn sym4_p3_fsurf_parametric_sphere_sym() {
    // SymPy ref: sphere (sin(u)*cos(v), sin(u)*sin(v), cos(u)) on u in [0, pi], v in [0, 2*pi].
    // MeshDensity = 13 -> u step pi/12, v step pi/6: hits (pi/4, pi/3), (pi/2, pi/2), (pi/3, pi).
    let e = run(
        "syms u v; h = fsurf(sin(u)*cos(v), sin(u)*sin(v), cos(u), [0 pi 0 2*pi], 'MeshDensity', 13); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    assert_eq!((zm.rows(), zm.cols()), (13, 13));
    for r in 0..13 {
        for c in 0..13 {
            let (xv, yv, zv) = (xm.get(r, c), ym.get(r, c), zm.get(r, c));
            close(xv * xv + yv * yv + zv * zv, 1.0, 1e-12);
        }
    }
    // (u=pi/4 -> col 3, v=pi/3 -> row 2): SymPy (sqrt(2)/4, sqrt(6)/4, sqrt(2)/2)
    close(xm.get(2, 3), 0.353_553_390_593_273_8, 1e-12);
    close(ym.get(2, 3), 0.612_372_435_695_794_5, 1e-12);
    close(zm.get(2, 3), FRAC_1_SQRT_2, 1e-12);
    // (u=pi/2 -> col 6, v=pi/2 -> row 3): SymPy (0, 1, 0)
    close(xm.get(3, 6), 0.0, 1e-12);
    close(ym.get(3, 6), 1.0, 1e-12);
    close(zm.get(3, 6), 0.0, 1e-12);
    // (u=pi/3 -> col 4, v=pi -> row 6): SymPy (-0.8660254037844386, 0, 0.5)
    close(xm.get(6, 4), -0.8660254037844386, 1e-12);
    close(ym.get(6, 4), 0.0, 1e-12);
    close(zm.get(6, 4), 0.5, 1e-12);
}

#[test]
fn sym4_p3_fsurf_parametric_shared_second_var() {
    // fy = v depends only on the second parameter; shared variable ordering [u, v] must bind v to gy.
    let e = run(
        "syms u v; h = fsurf(u, v, u^2 + v^2, [-1 1 0 2], 'MeshDensity', 5); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    for r in 0..5 {
        for c in 0..5 {
            let (xv, yv, zv) = (xm.get(r, c), ym.get(r, c), zm.get(r, c));
            close(zv, xv * xv + yv * yv, 1e-12);
        }
    }
    close(xm.get(0, 0), -1.0, 1e-12);
    close(ym.get(0, 0), 0.0, 1e-12);
    close(ym.get(4, 0), 2.0, 1e-12);
}

#[test]
fn sym4_p3_fsurf_show_contours_and_sym_interval() {
    let e_off = run(
        "syms x y; h = fsurf(x^2 + y^2, [-sym(2), sym(2)], 'ShowContours', 'off', 'MeshDensity', 11);",
    );
    assert_eq!(figure(&e_off).axes.series.len(), 1);

    let e_on = run(
        "syms x y; h = fsurf(x^2 + y^2, [-sym(2), sym(2)], 'ShowContours', 'on', 'MeshDensity', 11); \
         Z = h.ZData;",
    );
    let f = figure(&e_on);
    assert_eq!(f.axes.series.len(), 2);
    assert_eq!(f.axes.series[0].kind, PlotKind::Patch);
    assert_eq!(f.axes.series[1].kind, PlotKind::Line);
    // Contour projection lies on the z_min = 0 plane.
    let z_min = num(&e_on, "Z").into_iter().fold(f64::INFINITY, f64::min);
    assert!(
        f.axes.series[1]
            .z
            .iter()
            .filter(|v| v.is_finite())
            .all(|&z| (z - z_min).abs() < 1e-12)
    );
}

#[test]
fn sym4_p3_fsurf_errors() {
    assert!(error_of("syms x y z; fsurf(x + y + z)").contains("Too many symbolic variables"));
    assert!(error_of("syms u v; fsurf(u, v)").contains("one function"));
    assert!(error_of("syms x y; fsurf([x, y])").contains("scalar"));
    assert!(error_of("syms x y; fsurf(x + y, 'ShowContours', 'maybe')").contains("ShowContours"));
    assert!(error_of("syms x y; fsurf(x + y, [2, -2])").contains("increasing"));
}

// ===================================================================== fcontour

#[test]
fn sym4_p3_fcontour_handle_saddle() {
    // SymPy ref: saddle x^2 - y^2 -> (-2,0)->4, (0,0)->0, (0,2)->-4, (1,1)->0, (2,1)->3.
    let e = run(
        "h = fcontour(@(x,y) x.^2 - y.^2, [-2 2], 'MeshDensity', 5); \
         t = h.Type; Z = h.ZData;",
    );
    assert_eq!(text(&e, "t"), "contour");
    let zm = matrix(&e, "Z");
    assert_eq!((zm.rows(), zm.cols()), (5, 5));
    close(zm.get(2, 0), 4.0, 1e-12); // (-2, 0)
    close(zm.get(2, 2), 0.0, 1e-12); // (0, 0)
    close(zm.get(4, 2), -4.0, 1e-12); // (0, 2)
    close(zm.get(3, 3), 0.0, 1e-12); // (1, 1)
    close(zm.get(3, 4), 3.0, 1e-12); // (2, 1)
}

#[test]
fn sym4_p3_fcontour_sym_and_symfun() {
    let e = run(
        "syms x y; h = fcontour(x^2 - y^2, [-sym(2), sym(2)], 'MeshDensity', 9); \
         t = h.Type; Z = h.ZData; f = h.Fill;",
    );
    assert_eq!(text(&e, "t"), "contour");
    assert_eq!(text(&e, "f"), "off");
    assert_eq!((matrix(&e, "Z").rows(), matrix(&e, "Z").cols()), (9, 9));

    let e2 = run("syms g(x, y); g(x, y) = x^2 + y^2; \
         h = fcontour(g, [-1 1], 'MeshDensity', 5); Z = h.ZData;");
    close(matrix(&e2, "Z").get(2, 2), 0.0, 1e-12);
    close(matrix(&e2, "Z").get(0, 0), 2.0, 1e-12);
}

#[test]
fn sym4_p3_fcontour_fill_on() {
    let e = run(
        "syms x y; h = fcontour(x^2 - y^2, [-2 2], 'Fill', 'on', 'MeshDensity', 21); \
         f = h.Fill; t = h.Type;",
    );
    assert_eq!(text(&e, "t"), "contour");
    assert_eq!(text(&e, "f"), "on");
    assert!(
        figure(&e)
            .axes
            .series
            .iter()
            .any(|s| s.kind == PlotKind::Patch)
    );
}

#[test]
fn sym4_p3_fcontour_levellist_and_levelstep() {
    let e = run(
        "syms x y; h = fcontour(x^2 - y^2, [-2 2], 'LevelList', [-2 0 2]); \
         L = h.LevelList;",
    );
    assert_eq!(num(&e, "L"), vec![-2., 0., 2.]);

    let e2 = run(
        "syms x y; h = fcontour(x^2 + y^2, [-2 2], 'LevelStep', 2); \
         L = h.LevelList;",
    );
    let levels = num(&e2, "L");
    assert!(levels.len() >= 3);
    for w in levels.windows(2) {
        close(w[1] - w[0], 2.0, 1e-12);
    }

    // Sym LevelList values converted cleanly.
    let e3 = run(
        "syms x y; h = fcontour(x^2 - y^2, [-2 2], 'LevelList', [-sym(1), 0, sym(1)]); \
         L = h.LevelList;",
    );
    assert_eq!(num(&e3, "L"), vec![-1., 0., 1.]);
}

#[test]
fn sym4_p3_fcontour_one_var_and_styling() {
    let e = run(
        "syms x; h = fcontour(x^2, [-2 2], '--', 'LineWidth', 2, 'MeshDensity', 11); \
         w = h.LineWidth; ls = h.LineStyle; Z = h.ZData;",
    );
    assert_eq!(num(&e, "w"), vec![2.]);
    assert_eq!(text(&e, "ls"), "--");
    // Constant along rows (y), quadratic along columns (x).
    let zm = matrix(&e, "Z");
    for r in 0..11 {
        close(zm.get(r, 0), 4.0, 1e-12);
        close(zm.get(r, 5), 0.0, 1e-12);
        close(zm.get(r, 10), 4.0, 1e-12);
    }
}

#[test]
fn sym4_p3_fcontour_errors() {
    assert!(error_of("syms x y z; fcontour(x + y + z)").contains("Too many symbolic variables"));
    assert!(error_of("syms x y; fcontour(x + y, x - y)").contains("one function"));
    assert!(error_of("syms x y; fcontour(x^2 - y^2, 'Fill', 'invalid')").contains("Fill"));
    assert!(error_of("syms x y; fcontour(x^2 - y^2, [2 1])").contains("increasing"));
}

// ===================================================================== fmesh

#[test]
fn sym4_p3_fmesh_handle_and_sym_paraboloid() {
    let e = run("h = fmesh(@(x,y) x.^2 + y.^2, [-2 2], 'MeshDensity', 5); \
         X = h.XData; Y = h.YData; Z = h.ZData;");
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    assert_eq!(figure(&e).axes.view, view3d::VIEW_3D);
    for r in 0..5 {
        for c in 0..5 {
            close(
                zm.get(r, c),
                xm.get(r, c).powi(2) + ym.get(r, c).powi(2),
                1e-12,
            );
        }
    }

    let es =
        run("syms x y; h = fmesh(x^2 + y^2, [-sym(2), sym(2)], 'MeshDensity', 5); Z = h.ZData;");
    assert_eq!(num(&es, "Z"), num(&e, "Z"));
}

#[test]
fn sym4_p3_fmesh_parametric_sphere() {
    let e = run(
        "syms u v; h = fmesh(sin(u)*cos(v), sin(u)*sin(v), cos(u), [0 pi 0 2*pi], 'MeshDensity', 9); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    assert_eq!((zm.rows(), zm.cols()), (9, 9));
    for r in 0..9 {
        for c in 0..9 {
            let (xv, yv, zv) = (xm.get(r, c), ym.get(r, c), zm.get(r, c));
            close(xv * xv + yv * yv + zv * zv, 1.0, 1e-12);
        }
    }
}

#[test]
fn sym4_p3_fmesh_show_contours() {
    let e_off =
        run("syms x y; fmesh(x^2 + y^2, [-2 2], 'ShowContours', 'off', 'MeshDensity', 11);");
    assert_eq!(figure(&e_off).axes.series.len(), 1);

    let e_on = run("syms x y; fmesh(x^2 + y^2, [-2 2], 'ShowContours', 'on', 'MeshDensity', 11);");
    let f = figure(&e_on);
    assert_eq!(f.axes.series.len(), 2);
    assert_eq!(f.axes.series[0].kind, PlotKind::Patch);
    assert_eq!(f.axes.series[1].kind, PlotKind::Line);
}

#[test]
fn sym4_p3_fmesh_symfun_and_one_var() {
    let e = run("syms f(x, y); f(x, y) = x - y; \
         h = fmesh(f, [0 2 0 4], 'MeshDensity', 3); \
         X = h.XData; Y = h.YData; Z = h.ZData;");
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    for r in 0..3 {
        for c in 0..3 {
            close(zm.get(r, c), xm.get(r, c) - ym.get(r, c), 1e-12);
        }
    }
    let e2 = run("syms y; h = fmesh(y^2, [-1 1], 'MeshDensity', 5); Y = h.YData; Z = h.ZData;");
    let (ym2, zm2) = (matrix(&e2, "Y"), matrix(&e2, "Z"));
    for r in 0..5 {
        for c in 0..5 {
            close(zm2.get(r, c), ym2.get(r, c).powi(2), 1e-12);
        }
    }
}

#[test]
fn sym4_p3_fmesh_errors() {
    assert!(error_of("syms x y z; fmesh(x + y + z)").contains("Too many symbolic variables"));
    assert!(error_of("syms u v; fmesh(u, v)").contains("one function"));
    assert!(error_of("syms x y; fmesh(x + y, [1 1])").contains("increasing"));
}

// ===================================================================== fpolarplot

#[test]
fn sym4_p3_fpolarplot_handle_cardioid() {
    // SymPy ref: cardioid r = 1 + cos(theta), default [0, 2*pi], MeshDensity = 200.
    let e = run("h = fpolarplot(@(t) 1 + cos(t)); \
         th = h.ThetaData; r = h.RData; axt = get(gca, 'Type');");
    assert_eq!(text(&e, "axt"), "polaraxes");
    let (th, r) = (num(&e, "th"), num(&e, "r"));
    assert_eq!(th.len(), 200);
    close(th[0], 0.0, 1e-12);
    close(*th.last().unwrap(), TAU, 1e-12);
    for (&tv, &rv) in th.iter().zip(&r) {
        close(rv, 1.0 + tv.cos(), 1e-12);
    }
}

#[test]
fn sym4_p3_fpolarplot_sym_cardioid_custom_interval() {
    // SymPy ref: on [0, pi] with MeshDensity = 7 -> step pi/6:
    // 0 -> 2, pi/3 (idx 2) -> 1.5, pi/2 (idx 3) -> 1, 2*pi/3 (idx 4) -> 0.5, pi (idx 6) -> 0.
    let e = run(
        "syms t; h = fpolarplot(1 + cos(t), [0, sym(pi)], 'MeshDensity', 7); \
         th = h.ThetaData; r = h.RData;",
    );
    let (th, r) = (num(&e, "th"), num(&e, "r"));
    assert_eq!(th.len(), 7);
    for (&tv, &rv) in th.iter().zip(&r) {
        close(rv, 1.0 + tv.cos(), 1e-12);
    }
    close(r[0], 2.0, 1e-12);
    close(r[2], 1.5, 1e-12);
    close(r[3], 1.0, 1e-12);
    close(r[4], 0.5, 1e-12);
    close(r[6], 0.0, 1e-12);
}

#[test]
fn sym4_p3_fpolarplot_symfun_and_constant() {
    let e = run("syms r(t); r(t) = sin(2*t); \
         h = fpolarplot(r, [0, pi], 'MeshDensity', 13); \
         th = h.ThetaData; rv = h.RData;");
    let (th, rv) = (num(&e, "th"), num(&e, "rv"));
    assert_eq!(th.len(), 13);
    for (&t, &v) in th.iter().zip(&rv) {
        close(v, (2.0 * t).sin(), 1e-12);
    }
    let e2 = run("h = fpolarplot(sym(2), [0, pi], 'MeshDensity', 10); rv = h.RData;");
    let rv2 = num(&e2, "rv");
    assert_eq!(rv2.len(), 10);
    assert!(rv2.iter().all(|&v| (v - 2.0).abs() < 1e-12));
}

#[test]
fn sym4_p3_fpolarplot_linespec_and_nonvectorized() {
    let e = run(
        "syms t; h = fpolarplot(1 + cos(t), [0, pi], 'r--', 'LineWidth', 2, 'DisplayName', 'cardioid'); \
         c = h.Color; w = h.LineWidth; ls = h.LineStyle; dn = h.DisplayName;",
    );
    assert_eq!(num(&e, "c"), vec![1., 0., 0.]);
    assert_eq!(num(&e, "w"), vec![2.]);
    assert_eq!(text(&e, "ls"), "--");
    assert_eq!(text(&e, "dn"), "cardioid");

    // Non-vectorized handle using `^`.
    let e2 =
        run("h = fpolarplot(@(t) t^2, [0, 2], 'MeshDensity', 5); th = h.ThetaData; rv = h.RData;");
    for (&t, &v) in num(&e2, "th").iter().zip(num(&e2, "rv").iter()) {
        close(v, t * t, 1e-12);
    }
}

#[test]
fn sym4_p3_fpolarplot_errors() {
    assert!(error_of("syms x y; fpolarplot(x + y)").contains("Too many symbolic variables"));
    assert!(error_of("syms t; fpolarplot(cos(t), [2, 1])").contains("increasing"));
    assert!(error_of("syms t; fpolarplot(cos(t), 'MeshDensity', 1)").contains("MeshDensity"));
    assert!(error_of("fpolarplot(42)").contains("fpolarplot"));
}

// ===================================================================== parametric 2-D fplot

#[test]
fn sym4_p3_fplot_parametric_handle_circle() {
    let e = run("h = fplot(@(t) cos(t), @(t) sin(t), [0, 2*pi]); \
         X = h.XData; Y = h.YData; t = h.Type; tr = h.TRange;");
    assert_eq!(text(&e, "t"), "parameterizedfunctionline");
    let (x, y) = (num(&e, "X"), num(&e, "Y"));
    assert!(x.len() >= 23);
    close(num(&e, "tr")[0], 0.0, 1e-12);
    close(num(&e, "tr")[1], TAU, 1e-12);
    // Endpoints at t=0 and t=2*pi are both (1, 0), and every point lies on unit circle.
    close(x[0], 1.0, 1e-12);
    close(y[0], 0.0, 1e-12);
    close(*x.last().unwrap(), 1.0, 1e-12);
    close(*y.last().unwrap(), 0.0, 1e-12);
    for (&xv, &yv) in x.iter().zip(&y) {
        close(xv * xv + yv * yv, 1.0, 1e-12);
    }
    // XLim must NOT be clamped to tinterval [0, 2*pi]; negative x must be visible.
    assert!(figure(&e).axes.xlim.is_none());
}

#[test]
fn sym4_p3_fplot_parametric_sym_circle_and_sym_interval() {
    let e = run("syms t; h = fplot(cos(t), sin(t), [0, 2*sym(pi)]); \
         X = h.XData; Y = h.YData;");
    let (x, y) = (num(&e, "X"), num(&e, "Y"));
    assert!(x.len() >= 23);
    close(x[0], 1.0, 1e-12);
    close(y[0], 0.0, 1e-12);
    for (&xv, &yv) in x.iter().zip(&y) {
        close(xv * xv + yv * yv, 1.0, 1e-12);
    }
    // Check negative-x points exist (e.g. near t = pi).
    assert!(x.iter().any(|&v| v < -0.99));
}

#[test]
fn sym4_p3_fplot_parametric_lissajous_sym_and_symfun() {
    // SymPy ref: Lissajous (sin(2*t), cos(3*t)) on [0, pi]:
    // t=0 -> (0, 1), t=pi/6 -> (0.8660254037844386, 0), t=pi/4 -> (1, -0.70710678118654757),
    // t=pi/2 -> (0, 0), t=pi -> (0, -1).
    let e = run(
        "syms t; h = fplot(sin(2*t), cos(3*t), [0, pi], 'MeshDensity', 13); \
         X = h.XData; Y = h.YData;",
    );
    let (x, y) = (num(&e, "X"), num(&e, "Y"));
    close(x[0], 0.0, 1e-12);
    close(y[0], 1.0, 1e-12);
    close(*x.last().unwrap(), 0.0, 1e-12);
    close(*y.last().unwrap(), -1.0, 1e-12);
    // Verify intermediate SymPy sample points appear in the refined curve.
    let has_near = |tx: f64, ty: f64| {
        x.iter()
            .zip(&y)
            .any(|(&xv, &yv)| (xv - tx).abs() < 1e-12 && (yv - ty).abs() < 1e-12)
    };
    assert!(has_near((2.0 * FRAC_PI_6).sin(), (3.0 * FRAC_PI_6).cos()));
    assert!(has_near((2.0 * FRAC_PI_4).sin(), (3.0 * FRAC_PI_4).cos()));
    assert!(has_near((2.0 * FRAC_PI_2).sin(), (3.0 * FRAC_PI_2).cos()));

    // Same curve via symfun.
    let e2 = run("syms fx(t) fy(t); fx(t) = sin(2*t); fy(t) = cos(3*t); \
         h = fplot(fx, fy, [0, pi]); X = h.XData; Y = h.YData;");
    let (x2, y2) = (num(&e2, "X"), num(&e2, "Y"));
    close(x2[0], 0.0, 1e-12);
    close(y2[0], 1.0, 1e-12);
    close(*x2.last().unwrap(), 0.0, 1e-12);
    close(*y2.last().unwrap(), -1.0, 1e-12);
}

#[test]
fn sym4_p3_fplot_parametric_default_constant_and_nonvectorized() {
    // Default interval [-5, 5].
    let e = run("syms t; h = fplot(t, 2*t); tr = h.TRange; X = h.XData; Y = h.YData;");
    assert_eq!(num(&e, "tr"), vec![-5., 5.]);
    let (x, y) = (num(&e, "X"), num(&e, "Y"));
    close(x[0], -5.0, 1e-12);
    close(*x.last().unwrap(), 5.0, 1e-12);
    for (&xv, &yv) in x.iter().zip(&y) {
        close(yv, 2.0 * xv, 1e-12);
    }
    // Constant scalar sym component.
    let e2 = run("syms t; h = fplot(cos(t), sym(1), [0, pi]); Y = h.YData;");
    assert!(num(&e2, "Y").iter().all(|&v| (v - 1.0).abs() < 1e-12));
    // Non-vectorized handles using `^`.
    let e3 =
        run("h = fplot(@(t) t^2, @(t) t^3, [-1, 1], 'MeshDensity', 5); X = h.XData; Y = h.YData;");
    let (x3, y3) = (num(&e3, "X"), num(&e3, "Y"));
    close(x3[0], 1.0, 1e-12);
    close(y3[0], -1.0, 1e-12);
    close(*x3.last().unwrap(), 1.0, 1e-12);
    close(*y3.last().unwrap(), 1.0, 1e-12);
}

#[test]
fn sym4_p3_fplot_parametric_options_and_set_trange() {
    let e = run(
        "syms t; h = fplot(cos(t), sin(t), [0, pi], 'r--', 'LineWidth', 2, 'DisplayName', 'arc'); \
         c = h.Color; w = h.LineWidth; ls = h.LineStyle; dn = h.DisplayName; \
         set(h, 'TRange', [0, pi/2]); X = h.XData; Y = h.YData;",
    );
    assert_eq!(num(&e, "c"), vec![1., 0., 0.]);
    assert_eq!(num(&e, "w"), vec![2.]);
    assert_eq!(text(&e, "ls"), "--");
    assert_eq!(text(&e, "dn"), "arc");
    let (x, y) = (num(&e, "X"), num(&e, "Y"));
    close(x[0], 1.0, 1e-12);
    close(y[0], 0.0, 1e-12);
    close(*x.last().unwrap(), 0.0, 1e-12);
    close(*y.last().unwrap(), 1.0, 1e-12);
}

#[test]
fn sym4_p3_fplot_parametric_errors() {
    assert!(error_of("syms s t; fplot(cos(t), sin(s))").contains("Too many symbolic variables"));
    assert!(error_of("syms t; fplot(cos(t), sin(t), [2, 1])").contains("increasing"));
    assert!(error_of("fplot(@(t) cos(t), @(t) sin(t), [0, 1, 2])").contains("[min max]"));
}

// ===================================================================== cross-cutting

#[test]
fn sym4_p3_leading_axes_and_rollback_on_error() {
    let e = run("syms x y t; \
         subplot(1, 2, 1); a1 = gca; subplot(1, 2, 2); \
         h = fsurf(a1, x^2 + y^2, [-1 1], 'MeshDensity', 3); \
         Z = h.ZData; \
         try; fplot3(cos(t), sin(t), t, [5, 1]); catch; end; \
         ok = double(isgraphics(h));");
    assert_eq!(matrix(&e, "Z").rows(), 3);
    assert_eq!(num(&e, "ok"), vec![1.]);
}

#[test]
fn sym4_p3_cancellation_safety() {
    for cmd in [
        "fplot3(cos(t), sin(t), t, [0, 2*pi])",
        "fimplicit(x^2 + y^2 == 1)",
        "fsurf(x^2 + y^2)",
        "fcontour(x^2 - y^2)",
        "fmesh(x^2 + y^2)",
        "fpolarplot(1 + cos(t))",
        "fplot(cos(t), sin(t), [0, 2*pi])",
    ] {
        let mut e = run("syms t x y;");
        e.cancellation().store(true, Ordering::Relaxed);
        let err = e.execute(cmd).unwrap_err();
        assert!(
            err.to_string().to_ascii_lowercase().contains("cancel"),
            "{cmd}: expected cancellation error, got {err}"
        );
    }
}
