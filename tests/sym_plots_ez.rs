//! Symbolic stage 5 p4: `fimplicit3` and the legacy `ez*` plot family
//! (`ezplot`, `ezplot3`, `ezpolar`, `ezsurf`, `ezmesh`, `ezcontour`,
//! `ezcontourf`, `ezmeshc`, `ezsurfc`).
//!
//! Expected analytical geometry and curve values verified via SymPy 1.14
//! (`tool/ref-python.sh`) and public MathWorks doc pages.
use matrust::{
    Array, Engine, Matrix,
    plot::{Figure, PlotKind, view3d},
};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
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

fn vertices_rows(m: &Matrix) -> Vec<[f64; 3]> {
    assert_eq!(m.cols(), 3);
    (0..m.rows())
        .map(|r| [m.get(r, 0), m.get(r, 1), m.get(r, 2)])
        .collect()
}

// ===================================================================== fimplicit3

#[test]
fn sym4_p4_fimplicit3_plane_sym_eq_exact() {
    // Analytical / SymPy ref: plane x + y + z == 1 has linear-interpolation residual 0.
    let e = run(
        "syms x y z; h = fimplicit3(x + y + z == 1, [-2 2], 'MeshDensity', 15); \
         F = h.Faces; V = h.Vertices; xl = get(gca, 'XLim'); yl = get(gca, 'YLim'); zl = get(gca, 'ZLim');",
    );
    let (fm, vm) = (matrix(&e, "F"), matrix(&e, "V"));
    assert!(fm.rows() > 100, "expected >100 faces, got {}", fm.rows());
    assert!(vm.rows() > 50, "expected >50 vertices, got {}", vm.rows());
    assert_eq!(figure(&e).axes.view, view3d::VIEW_3D);
    assert_eq!(num(&e, "xl"), vec![-2., 2.]);
    assert_eq!(num(&e, "yl"), vec![-2., 2.]);
    assert_eq!(num(&e, "zl"), vec![-2., 2.]);
    for [vx, vy, vz] in vertices_rows(&vm) {
        let res = (vx + vy + vz - 1.0).abs();
        assert!(res < 1e-10, "vertex ({vx}, {vy}, {vz}) residual {res}");
    }
}

#[test]
fn sym4_p4_fimplicit3_plane_handle_exact() {
    // Analytical ref: linear plane handle on asymmetric 6-element interval.
    let e = run(
        "h = fimplicit3(@(x,y,z) x + y + z - 1, [-1 2 -2 1 -1 3], 'MeshDensity', 12); \
         F = h.Faces; V = h.Vertices; xl = get(gca, 'XLim'); yl = get(gca, 'YLim'); zl = get(gca, 'ZLim');",
    );
    let (fm, vm) = (matrix(&e, "F"), matrix(&e, "V"));
    assert!(fm.rows() > 20);
    assert_eq!(num(&e, "xl"), vec![-1., 2.]);
    assert_eq!(num(&e, "yl"), vec![-2., 1.]);
    assert_eq!(num(&e, "zl"), vec![-1., 3.]);
    for [vx, vy, vz] in vertices_rows(&vm) {
        let res = (vx + vy + vz - 1.0).abs();
        assert!(res < 1e-10, "vertex ({vx}, {vy}, {vz}) residual {res}");
        assert!((-1.0 - 1e-10..=2.0 + 1e-10).contains(&vx));
        assert!((-2.0 - 1e-10..=1.0 + 1e-10).contains(&vy));
        assert!((-1.0 - 1e-10..=3.0 + 1e-10).contains(&vz));
    }
}

#[test]
fn sym4_p4_fimplicit3_sphere_sym_and_eq() {
    // SymPy ref: sphere x^2 + y^2 + z^2 == 4 (r = 2) on [-3, 3] at default MeshDensity = 35.
    let e = run(
        "syms x y z; h = fimplicit3(x^2 + y^2 + z^2 - 4, [-3 3]); F = h.Faces; V = h.Vertices;",
    );
    let (fm, vm) = (matrix(&e, "F"), matrix(&e, "V"));
    assert!(fm.rows() > 500, "expected >500 faces, got {}", fm.rows());
    assert!(vm.rows() > 250);
    for [vx, vy, vz] in vertices_rows(&vm) {
        let res = (vx * vx + vy * vy + vz * vz - 4.0).abs();
        assert!(res < 0.05, "vertex ({vx}, {vy}, {vz}) residual {res}");
    }

    let e2 = run("syms x y z; h = fimplicit3(x^2 + y^2 + z^2 == 4, [-3 3]); V = h.Vertices;");
    let vm2 = matrix(&e2, "V");
    assert_eq!(vm2.rows(), vm.rows());
    for [vx, vy, vz] in vertices_rows(&vm2) {
        assert!((vx * vx + vy * vy + vz * vz - 4.0).abs() < 0.05);
    }
}

#[test]
fn sym4_p4_fimplicit3_sphere_higher_density_tighter() {
    let max_res = |density: usize| -> f64 {
        let e = run(&format!(
            "syms x y z; h = fimplicit3(x^2 + y^2 + z^2 - 4, [-3 3], 'MeshDensity', {density}); V = h.Vertices;"
        ));
        let vm = matrix(&e, "V");
        assert!(vm.rows() > 20);
        vertices_rows(&vm)
            .into_iter()
            .map(|[vx, vy, vz]| (vx * vx + vy * vy + vz * vz - 4.0).abs())
            .fold(0.0_f64, f64::max)
    };
    let coarse = max_res(11);
    let fine = max_res(35);
    assert!(
        fine < coarse,
        "expected finer mesh residual ({fine}) < coarse ({coarse})"
    );
    assert!(fine < 0.02, "expected fine residual < 0.02, got {fine}");
}

#[test]
fn sym4_p4_fimplicit3_sphere_symfun_and_sym_interval() {
    let e = run("syms f(x, y, z); f(x, y, z) = x^2 + y^2 + z^2 - 4; \
         h = fimplicit3(f, [-sym(3), sym(3)], 'MeshDensity', 25); F = h.Faces; V = h.Vertices;");
    let (fm, vm) = (matrix(&e, "F"), matrix(&e, "V"));
    assert!(fm.rows() > 200);
    for [vx, vy, vz] in vertices_rows(&vm) {
        assert!((vx * vx + vy * vy + vz * vz - 4.0).abs() < 0.05);
    }
}

#[test]
fn sym4_p4_fimplicit3_sphere_handle_6elem() {
    let e = run(
        "h = fimplicit3(@(x,y,z) x.^2 + y.^2 + z.^2 - 4, [-3 3 -2.5 2.5 -3 3], 'MeshDensity', 25); \
         F = h.Faces; V = h.Vertices; yl = get(gca, 'YLim');",
    );
    let (fm, vm) = (matrix(&e, "F"), matrix(&e, "V"));
    assert!(fm.rows() > 200);
    assert_eq!(num(&e, "yl"), vec![-2.5, 2.5]);
    for [vx, vy, vz] in vertices_rows(&vm) {
        assert!((vx * vx + vy * vy + vz * vz - 4.0).abs() < 0.05);
        assert!(vy.abs() <= 2.5 + 1e-10);
    }
}

#[test]
fn sym4_p4_fimplicit3_cone_and_hyperboloid() {
    // Cone: x^2 + y^2 - z^2 = 0 on [-2, 2].
    let ec = run(
        "syms x y z; h = fimplicit3(x^2 + y^2 - z^2, [-2 2], 'MeshDensity', 25); F = h.Faces; V = h.Vertices;",
    );
    assert!(matrix(&ec, "F").rows() > 100);
    for [vx, vy, vz] in vertices_rows(&matrix(&ec, "V")) {
        assert!((vx * vx + vy * vy - vz * vz).abs() < 0.05);
    }

    // One-sheet hyperboloid: x^2 + y^2 - z^2 == 1 on [-3, 3].
    let eh = run(
        "syms x y z; h = fimplicit3(x^2 + y^2 - z^2 == 1, [-3 3], 'MeshDensity', 25); F = h.Faces; V = h.Vertices;",
    );
    assert!(matrix(&eh, "F").rows() > 200);
    for [vx, vy, vz] in vertices_rows(&matrix(&eh, "V")) {
        assert!((vx * vx + vy * vy - vz * vz - 1.0).abs() < 0.05);
    }
}

#[test]
fn sym4_p4_fimplicit3_two_var_cylinder() {
    // 2-variable equation x^2 + y^2 == 1 extrudes into a cylinder along z.
    let e =
        run("syms x y; h = fimplicit3(x^2 + y^2 == 1, [-2 2], 'MeshDensity', 21); V = h.Vertices;");
    let verts = vertices_rows(&matrix(&e, "V"));
    assert!(verts.len() > 100);
    let mut z_min = f64::INFINITY;
    let mut z_max = f64::NEG_INFINITY;
    for [vx, vy, vz] in verts {
        assert!((vx * vx + vy * vy - 1.0).abs() < 0.05);
        z_min = z_min.min(vz);
        z_max = z_max.max(vz);
    }
    close(z_min, -2.0, 1e-10);
    close(z_max, 2.0, 1e-10);
}

#[test]
fn sym4_p4_fimplicit3_empty_isosurface() {
    // Strictly positive expression has no zero level set; must not crash or panic.
    let e = run(
        "syms x y z; h = fimplicit3(x^2 + y^2 + z^2 + 1 == 0, [-2 2], 'MeshDensity', 11); \
         F = h.Faces; V = h.Vertices; t = h.Type; xl = get(gca, 'XLim');",
    );
    assert_eq!(text(&e, "t"), "patch");
    assert_eq!(matrix(&e, "F").rows(), 0);
    assert_eq!(matrix(&e, "V").rows(), 0);
    assert_eq!(num(&e, "xl"), vec![-2., 2.]);
    assert_eq!(figure(&e).axes.view, view3d::VIEW_3D);
}

#[test]
fn sym4_p4_fimplicit3_patch_options() {
    let e = run(
        "syms x y z; h = fimplicit3(x^2 + y^2 + z^2 - 4, [-3 3], 'MeshDensity', 15, \
         'FaceAlpha', 0.4, 'EdgeColor', 'k', 'FaceColor', 'r', 'DisplayName', 'sphere'); \
         t = h.Type; fa = h.FaceAlpha; ec = h.EdgeColor; fc = h.FaceColor; dn = h.DisplayName;",
    );
    assert_eq!(text(&e, "t"), "patch");
    close(num(&e, "fa")[0], 0.4, 1e-6);
    assert_eq!(num(&e, "ec"), vec![0., 0., 0.]);
    assert_eq!(num(&e, "fc"), vec![1., 0., 0.]);
    assert_eq!(text(&e, "dn"), "sphere");
}

#[test]
fn sym4_p4_fimplicit3_nonvectorized_handle() {
    // Non-vectorized handle using matrix power `^` triggers scalar fallback cleanly.
    let e = run(
        "h = fimplicit3(@(x,y,z) x^2 + y^2 + z^2 - 1, [-1.5 1.5], 'MeshDensity', 9); \
         F = h.Faces; V = h.Vertices;",
    );
    assert!(matrix(&e, "F").rows() > 10);
    for [vx, vy, vz] in vertices_rows(&matrix(&e, "V")) {
        assert!((vx * vx + vy * vy + vz * vz - 1.0).abs() < 0.15);
    }
}

#[test]
fn sym4_p4_fimplicit3_hold_and_replace() {
    let e_rep = run("syms x y z; \
         fimplicit3(x + y + z == 0, [-1 1], 'MeshDensity', 7); \
         fimplicit3(x + y + z == 1, [-1 1], 'MeshDensity', 7);");
    assert_eq!(figure(&e_rep).axes.series.len(), 1);

    let e_hold = run("syms x y z; \
         fimplicit3(x + y + z == 0, [-1 1], 'MeshDensity', 7); \
         hold on; \
         fimplicit3(x + y + z == 1, [-1 1], 'MeshDensity', 7);");
    assert_eq!(figure(&e_hold).axes.series.len(), 2);
}

#[test]
fn sym4_p4_fimplicit3_cancellation() {
    let mut e = Engine::default();
    e.cancellation().store(true, Ordering::Relaxed);
    let err = e
        .execute("fimplicit3(@(x,y,z) x.^2 + y.^2 + z.^2 - 1)")
        .unwrap_err();
    assert!(!err.is_empty());
}

#[test]
fn sym4_p4_fimplicit3_errors() {
    assert!(
        error_of("syms x y z; fimplicit3(x + y + z, 'MeshDensity', 101)").contains("MeshDensity")
    );
    assert!(
        error_of("syms x y z; fimplicit3(x + y + z, 'MeshDensity', 1)").contains("MeshDensity")
    );
    assert!(
        error_of("syms x y z; fimplicit3(x + y + z, 'MeshDensity', 5.5)").contains("MeshDensity")
    );
    assert!(error_of("syms x y z; fimplicit3(x + y + z, [3 1])").contains("increasing"));
    assert!(error_of("syms x y z; fimplicit3(x + y + z, [0 1 2 1 0 1])").contains("increasing"));
    assert!(error_of("syms x y z; fimplicit3(x + y + z, [1 2 3])").contains("interval"));
    assert!(
        error_of("syms w x y z; fimplicit3(w + x + y + z)").contains("Too many symbolic variables")
    );
    assert!(error_of("syms x y z; fimplicit3(x + y + z, 'FaceAlpha')").contains("Name,Value"));
    assert!(error_of("fimplicit3(42)").contains("fimplicit3"));
}

// ===================================================================== ezplot

#[test]
fn sym4_p4_ezplot_1var_sym_default_domain() {
    // MathWorks doc: ezplot default domain is [-2*pi, 2*pi].
    let e = run("syms x; h = ezplot(sin(x)); X = h.XData; Y = h.YData; xl = get(gca, 'XLim');");
    let (x, y) = (num(&e, "X"), num(&e, "Y"));
    assert!(x.len() > 20);
    close(num(&e, "xl")[0], -TAU, 1e-12);
    close(num(&e, "xl")[1], TAU, 1e-12);
    for (&xv, &yv) in x.iter().zip(&y) {
        close(yv, xv.sin(), 1e-10);
    }
    let fig = figure(&e);
    assert_eq!(fig.axes.title, "sin(x)");
    assert_eq!(fig.axes.xlabel, "x");
}

#[test]
fn sym4_p4_ezplot_1var_string_and_custom_domain() {
    let e = run("h = ezplot('cos(x)', [0, pi]); X = h.XData; Y = h.YData; xl = get(gca, 'XLim');");
    let (x, y) = (num(&e, "X"), num(&e, "Y"));
    assert!(x.len() > 20);
    close(num(&e, "xl")[0], 0.0, 1e-12);
    close(num(&e, "xl")[1], PI, 1e-12);
    for (&xv, &yv) in x.iter().zip(&y) {
        close(yv, xv.cos(), 1e-10);
    }
    assert_eq!(figure(&e).axes.title, "cos(x)");
    assert_eq!(figure(&e).axes.xlabel, "x");

    // Non-x free variable name propagates to xlabel.
    let et = run("h = ezplot('sin(t)', [-pi, pi]);");
    assert_eq!(figure(&et).axes.title, "sin(t)");
    assert_eq!(figure(&et).axes.xlabel, "t");
}

#[test]
fn sym4_p4_ezplot_1var_handle_and_symfun() {
    let e = run("h = ezplot(@(x) x.^2, [-2 2]); X = h.XData; Y = h.YData;");
    for (&xv, &yv) in num(&e, "X").iter().zip(num(&e, "Y").iter()) {
        close(yv, xv * xv, 1e-10);
    }
    assert!(!figure(&e).axes.title.is_empty());
    assert_eq!(figure(&e).axes.xlabel, "x");

    let en = run("h = ezplot(@sin, [0 pi]); X = h.XData; Y = h.YData;");
    for (&xv, &yv) in num(&en, "X").iter().zip(num(&en, "Y").iter()) {
        close(yv, xv.sin(), 1e-10);
    }
    assert_eq!(figure(&en).axes.title, "sin");

    let es = run("syms f(t); f(t) = t^2 - 1; h = ezplot(f, [-2 2]); X = h.XData; Y = h.YData;");
    for (&xv, &yv) in num(&es, "X").iter().zip(num(&es, "Y").iter()) {
        close(yv, xv * xv - 1.0, 1e-10);
    }
    assert_eq!(figure(&es).axes.xlabel, "t");
}

#[test]
fn sym4_p4_ezplot_2var_implicit_sym_and_eq() {
    let e = run("syms x y; h = ezplot(x^2 + y^2 - 1); \
         X = h.XData; Y = h.YData; xl = get(gca, 'XLim'); yl = get(gca, 'YLim');");
    close(num(&e, "xl")[0], -TAU, 1e-12);
    close(num(&e, "xl")[1], TAU, 1e-12);
    close(num(&e, "yl")[0], -TAU, 1e-12);
    close(num(&e, "yl")[1], TAU, 1e-12);
    let pts: Vec<(f64, f64)> = num(&e, "X")
        .into_iter()
        .zip(num(&e, "Y"))
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(pts.len() > 30);
    for (a, b) in pts {
        assert!((a * a + b * b - 1.0).abs() < 0.05);
    }
    assert!(!figure(&e).axes.title.is_empty());
    assert_eq!(figure(&e).axes.xlabel, "x");
    assert_eq!(figure(&e).axes.ylabel, "y");

    let e2 = run("syms x y; h = ezplot(x^2 + y^2 == 4, [-3 3]); X = h.XData; Y = h.YData;");
    let pts2: Vec<(f64, f64)> = num(&e2, "X")
        .into_iter()
        .zip(num(&e2, "Y"))
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(pts2.len() > 50);
    for (a, b) in pts2 {
        assert!((a * a + b * b - 4.0).abs() < 0.05);
    }
}

#[test]
fn sym4_p4_ezplot_2var_implicit_string_and_handle() {
    // Expression string without `=`.
    let e = run("h = ezplot('x^2 + y^2 - 1', [-2 2]); X = h.XData; Y = h.YData;");
    let pts: Vec<(f64, f64)> = num(&e, "X")
        .into_iter()
        .zip(num(&e, "Y"))
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(pts.len() > 50);
    for (a, b) in pts {
        assert!((a * a + b * b - 1.0).abs() < 0.05);
    }
    assert_eq!(figure(&e).axes.title, "x^2 + y^2 - 1");
    assert_eq!(figure(&e).axes.xlabel, "x");
    assert_eq!(figure(&e).axes.ylabel, "y");

    // Legacy single-`=` equation string.
    let e_eq = run("h = ezplot('x^2 + y^2 = 1', [-2 2]); X = h.XData; Y = h.YData;");
    let pts_eq: Vec<(f64, f64)> = num(&e_eq, "X")
        .into_iter()
        .zip(num(&e_eq, "Y"))
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(pts_eq.len() > 50);
    for (a, b) in pts_eq {
        assert!((a * a + b * b - 1.0).abs() < 0.05);
    }
    assert_eq!(figure(&e_eq).axes.title, "x^2 + y^2 = 1");

    // 2-argument anonymous handle auto-detected as implicit.
    let e_h = run("h = ezplot(@(x,y) x.^2 + y.^2 - 1, [-2 2]); X = h.XData; Y = h.YData;");
    let pts_h: Vec<(f64, f64)> = num(&e_h, "X")
        .into_iter()
        .zip(num(&e_h, "Y"))
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(pts_h.len() > 50);
    for (a, b) in pts_h {
        assert!((a * a + b * b - 1.0).abs() < 0.05);
    }
}

#[test]
fn sym4_p4_ezplot_parametric_sym_string_handle() {
    // Parametric default domain is [0, 2*pi].
    let e = run("syms t; h = ezplot(cos(t), sin(t)); X = h.XData; Y = h.YData; tr = h.TRange;");
    close(num(&e, "tr")[0], 0.0, 1e-12);
    close(num(&e, "tr")[1], TAU, 1e-12);
    for (&xv, &yv) in num(&e, "X").iter().zip(num(&e, "Y").iter()) {
        close(xv * xv + yv * yv, 1.0, 1e-10);
    }
    assert!(figure(&e).axes.title.contains("cos(t)"));
    assert!(figure(&e).axes.title.contains("sin(t)"));
    assert_eq!(figure(&e).axes.xlabel, "x");
    assert_eq!(figure(&e).axes.ylabel, "y");

    let es = run("h = ezplot('cos(t)', 'sin(t)', [0, pi]); X = h.XData; Y = h.YData;");
    let ys = num(&es, "Y");
    assert!(ys.iter().all(|&v| v >= -1e-10));
    for (&xv, &yv) in num(&es, "X").iter().zip(&ys) {
        close(xv * xv + yv * yv, 1.0, 1e-10);
    }

    let eh = run("h = ezplot(@(t) cos(t), @(t) sin(t)); X = h.XData; Y = h.YData;");
    for (&xv, &yv) in num(&eh, "X").iter().zip(num(&eh, "Y").iter()) {
        close(xv * xv + yv * yv, 1.0, 1e-10);
    }
}

#[test]
fn sym4_p4_ezplot_4elem_explicit_and_errors() {
    let e = run("ezplot('sin(x)', [-pi pi -2 2]); xl = get(gca, 'XLim'); yl = get(gca, 'YLim');");
    close(num(&e, "xl")[0], -PI, 1e-12);
    close(num(&e, "xl")[1], PI, 1e-12);
    assert_eq!(num(&e, "yl"), vec![-2., 2.]);

    assert!(error_of("syms x y z; ezplot(x + y + z)").contains("Too many symbolic variables"));
    assert!(error_of("ezplot('sin(x)', [2 1])").contains("increasing"));
    assert!(error_of("ezplot('')").contains("empty"));
    assert!(error_of("ezplot('sin(x)', [0 1], [0 1], [0 1])").contains("at most"));
}

// ===================================================================== ezplot3

#[test]
fn sym4_p4_ezplot3_sym_helix_default_domain() {
    // SymPy ref: helix (cos(t), sin(t), t) on default [0, 2*pi].
    let e = run("syms t; h = ezplot3(cos(t), sin(t), t); \
         X = h.XData; Y = h.YData; Z = h.ZData; zl = get(get(gca, 'ZLabel'), 'String');");
    let (x, y, z) = (num(&e, "X"), num(&e, "Y"), num(&e, "Z"));
    assert!(x.len() >= 100);
    close(z[0], 0.0, 1e-12);
    close(*z.last().unwrap(), TAU, 1e-12);
    for ((&xv, &yv), &zv) in x.iter().zip(&y).zip(&z) {
        close(xv, zv.cos(), 1e-10);
        close(yv, zv.sin(), 1e-10);
    }
    assert_eq!(figure(&e).axes.view, view3d::VIEW_3D);
    assert!(figure(&e).axes.title.contains("cos(t)"));
    assert_eq!(figure(&e).axes.xlabel, "x");
    assert_eq!(figure(&e).axes.ylabel, "y");
    assert_eq!(text(&e, "zl"), "z");
}

#[test]
fn sym4_p4_ezplot3_string_and_handle_custom_domain() {
    let es = run(
        "h = ezplot3('cos(t)', 'sin(t)', 't', [0, 4*pi]); X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (x, y, z) = (num(&es, "X"), num(&es, "Y"), num(&es, "Z"));
    close(z[0], 0.0, 1e-12);
    close(*z.last().unwrap(), 2.0 * TAU, 1e-12);
    for ((&xv, &yv), &zv) in x.iter().zip(&y).zip(&z) {
        close(xv, zv.cos(), 1e-10);
        close(yv, zv.sin(), 1e-10);
    }
    assert_eq!(figure(&es).axes.title, "x = cos(t), y = sin(t), z = t");

    let eh = run("h = ezplot3(@(t) cos(t), @(t) sin(t), @(t) t, [0, pi]); Z = h.ZData;");
    close(*num(&eh, "Z").last().unwrap(), PI, 1e-12);
}

#[test]
fn sym4_p4_ezplot3_animate_noop_and_errors() {
    // 'animate' must run headlessly without blocking or opening windows.
    let e1 = run("syms t; h = ezplot3(cos(t), sin(t), t, [0, 2*pi], 'animate'); Z = h.ZData;");
    assert!(num(&e1, "Z").len() >= 100);
    let e2 = run("h = ezplot3('cos(t)', 'sin(t)', 't', 'animate'); Z = h.ZData;");
    assert!(num(&e2, "Z").len() >= 100);

    assert!(error_of("syms t; ezplot3(cos(t), sin(t))").contains("three functions"));
    assert!(error_of("syms t; ezplot3(cos(t), sin(t), t, 'bogus')").contains("unexpected"));
    assert!(error_of("syms t; ezplot3(cos(t), sin(t), t, [2 1])").contains("increasing"));
}

// ===================================================================== ezpolar

#[test]
fn sym4_p4_ezpolar_sym_cardioid() {
    // SymPy ref: cardioid r = 1 + cos(t) on [0, 2*pi]: r(0)=2, r(pi)=0, r(2*pi)=2.
    let e = run(
        "syms t; h = ezpolar(1 + cos(t)); th = h.ThetaData; r = h.RData; axt = get(gca, 'Type');",
    );
    assert_eq!(text(&e, "axt"), "polaraxes");
    let (th, r) = (num(&e, "th"), num(&e, "r"));
    assert!(th.len() >= 100);
    close(th[0], 0.0, 1e-12);
    close(*th.last().unwrap(), TAU, 1e-12);
    close(r[0], 2.0, 1e-12);
    close(*r.last().unwrap(), 2.0, 1e-12);
    for (&tv, &rv) in th.iter().zip(&r) {
        close(rv, 1.0 + tv.cos(), 1e-10);
    }
    assert!(!figure(&e).axes.title.is_empty());
}

#[test]
fn sym4_p4_ezpolar_string_and_handle_custom_domain() {
    let es = run("h = ezpolar('1 + cos(t)', [0, pi]); th = h.ThetaData; r = h.RData;");
    let (th, r) = (num(&es, "th"), num(&es, "r"));
    close(th[0], 0.0, 1e-12);
    close(*th.last().unwrap(), PI, 1e-12);
    close(r[0], 2.0, 1e-12);
    close(*r.last().unwrap(), 0.0, 1e-12);
    for (&tv, &rv) in th.iter().zip(&r) {
        close(rv, 1.0 + tv.cos(), 1e-10);
    }
    assert_eq!(figure(&es).axes.title, "1 + cos(t)");

    let eh = run("h = ezpolar(@(t) sin(2*t), [0, pi/2]); th = h.ThetaData; r = h.RData;");
    close(*num(&eh, "th").last().unwrap(), FRAC_PI_2, 1e-12);
    for (&tv, &rv) in num(&eh, "th").iter().zip(num(&eh, "r").iter()) {
        close(rv, (2.0 * tv).sin(), 1e-10);
    }
}

#[test]
fn sym4_p4_ezpolar_errors() {
    assert!(error_of("syms x y; ezpolar(x + y)").contains("Too many symbolic variables"));
    assert!(error_of("ezpolar('1 + cos(t)', [2 1])").contains("increasing"));
    assert!(error_of("ezpolar()").contains("ezpolar"));
}

// ===================================================================== ezsurf & ezmesh

#[test]
fn sym4_p4_ezsurf_sym_and_string() {
    // SymPy ref: paraboloid z = x^2 + y^2 on [-2, 2].
    let e = run("syms x y; h = ezsurf(x^2 + y^2, [-2 2]); \
         X = h.XData; Y = h.YData; Z = h.ZData; zl = get(get(gca, 'ZLabel'), 'String');");
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    assert!(!figure(&e).axes.series.is_empty());
    assert_eq!(figure(&e).axes.view, view3d::VIEW_3D);
    for r in 0..zm.rows() {
        for c in 0..zm.cols() {
            close(
                zm.get(r, c),
                xm.get(r, c).powi(2) + ym.get(r, c).powi(2),
                1e-10,
            );
        }
    }
    assert!(!figure(&e).axes.title.is_empty());
    assert_eq!(figure(&e).axes.xlabel, "x");
    assert_eq!(figure(&e).axes.ylabel, "y");
    assert_eq!(text(&e, "zl"), "z");

    let es = run("h = ezsurf('x^2 + y^2', [-2 2]); X = h.XData; Y = h.YData; Z = h.ZData;");
    assert_eq!(figure(&es).axes.title, "x^2 + y^2");
    assert_eq!(num(&es, "Z"), num(&e, "Z"));
}

#[test]
fn sym4_p4_ezsurf_handle_default_domain_and_circ() {
    // Default domain [-2*pi, 2*pi].
    let e = run("h = ezsurf(@(x,y) x.^2 - y.^2); X = h.XData; Y = h.YData; Z = h.ZData;");
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    close(xm.get(0, 0), -TAU, 1e-12);
    close(xm.get(0, xm.cols() - 1), TAU, 1e-12);
    for r in 0..zm.rows() {
        for c in 0..zm.cols() {
            close(
                zm.get(r, c),
                xm.get(r, c).powi(2) - ym.get(r, c).powi(2),
                1e-10,
            );
        }
    }
    assert!(!figure(&e).axes.title.is_empty());

    // Circular disk domain 'circ' on [-2, 2]: every (x, y) lies inside disk r <= 2.
    let ec = run("h = ezsurf('x^2 + y^2', [-2 2], 'circ'); X = h.XData; Y = h.YData; Z = h.ZData;");
    let (cx, cy, cz) = (matrix(&ec, "X"), matrix(&ec, "Y"), matrix(&ec, "Z"));
    for r in 0..cz.rows() {
        for c in 0..cz.cols() {
            let (xv, yv, zv) = (cx.get(r, c), cy.get(r, c), cz.get(r, c));
            assert!(xv * xv + yv * yv <= 4.0 + 1e-9, "({xv}, {yv}) outside disk");
            close(zv, xv * xv + yv * yv, 1e-10);
        }
    }
    assert_eq!(figure(&ec).axes.title, "x^2 + y^2");
}

#[test]
fn sym4_p4_ezsurf_parametric_sym_and_string() {
    // Unit sphere parametric surface.
    let e = run(
        "syms u v; h = ezsurf(sin(u)*cos(v), sin(u)*sin(v), cos(u), [0 pi 0 2*pi]); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    for r in 0..zm.rows() {
        for c in 0..zm.cols() {
            let (xv, yv, zv) = (xm.get(r, c), ym.get(r, c), zm.get(r, c));
            close(xv * xv + yv * yv + zv * zv, 1.0, 1e-10);
        }
    }
    assert!(figure(&e).axes.title.contains("cos(u)"));
    assert_eq!(figure(&e).axes.xlabel, "x");
    assert_eq!(figure(&e).axes.ylabel, "y");

    let es = run(
        "h = ezsurf('sin(u)*cos(v)', 'sin(u)*sin(v)', 'cos(u)', [0 pi 0 2*pi]); \
         X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (xm2, ym2, zm2) = (matrix(&es, "X"), matrix(&es, "Y"), matrix(&es, "Z"));
    for r in 0..zm2.rows() {
        for c in 0..zm2.cols() {
            let (xv, yv, zv) = (xm2.get(r, c), ym2.get(r, c), zm2.get(r, c));
            close(xv * xv + yv * yv + zv * zv, 1.0, 1e-10);
        }
    }
}

#[test]
fn sym4_p4_ezmesh_sym_and_string() {
    let e = run("syms x y; h = ezmesh(x^2 + y^2, [-2 2]); X = h.XData; Y = h.YData; Z = h.ZData;");
    let (xm, ym, zm) = (matrix(&e, "X"), matrix(&e, "Y"), matrix(&e, "Z"));
    assert!(!figure(&e).axes.series.is_empty());
    assert_eq!(figure(&e).axes.view, view3d::VIEW_3D);
    for r in 0..zm.rows() {
        for c in 0..zm.cols() {
            close(
                zm.get(r, c),
                xm.get(r, c).powi(2) + ym.get(r, c).powi(2),
                1e-10,
            );
        }
    }
    assert!(!figure(&e).axes.title.is_empty());
    assert_eq!(figure(&e).axes.xlabel, "x");
    assert_eq!(figure(&e).axes.ylabel, "y");

    let es = run("h = ezmesh('sin(x)*cos(y)', [-pi pi]); X = h.XData; Y = h.YData; Z = h.ZData;");
    let (xm2, ym2, zm2) = (matrix(&es, "X"), matrix(&es, "Y"), matrix(&es, "Z"));
    for r in 0..zm2.rows() {
        for c in 0..zm2.cols() {
            close(
                zm2.get(r, c),
                xm2.get(r, c).sin() * ym2.get(r, c).cos(),
                1e-10,
            );
        }
    }
    assert_eq!(figure(&es).axes.title, "sin(x)*cos(y)");
}

#[test]
fn sym4_p4_ezmesh_handle_parametric_and_circ() {
    let ec = run(
        "h = ezmesh(@(x,y) x.^2 + y.^2, [-2 2], 'circ'); X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (xm, ym, zm) = (matrix(&ec, "X"), matrix(&ec, "Y"), matrix(&ec, "Z"));
    for r in 0..zm.rows() {
        for c in 0..zm.cols() {
            let (xv, yv, zv) = (xm.get(r, c), ym.get(r, c), zm.get(r, c));
            assert!(xv * xv + yv * yv <= 4.0 + 1e-9);
            close(zv, xv * xv + yv * yv, 1e-10);
        }
    }

    let ep = run(
        "h = ezmesh('sin(u)*cos(v)', 'sin(u)*sin(v)', 'cos(u)', [0 pi 0 2*pi]); X = h.XData; Y = h.YData; Z = h.ZData;",
    );
    let (xp, yp, zp) = (matrix(&ep, "X"), matrix(&ep, "Y"), matrix(&ep, "Z"));
    for r in 0..zp.rows() {
        for c in 0..zp.cols() {
            close(
                xp.get(r, c).powi(2) + yp.get(r, c).powi(2) + zp.get(r, c).powi(2),
                1.0,
                1e-10,
            );
        }
    }
}

#[test]
fn sym4_p4_ezsurf_ezmesh_grid_n_and_errors() {
    let e = run("h = ezsurf('x^2 + y^2', [-2 2], 9); Z = h.ZData;");
    assert_eq!((matrix(&e, "Z").rows(), matrix(&e, "Z").cols()), (9, 9));

    assert!(error_of("syms x y z; ezsurf(x + y + z)").contains("Too many symbolic variables"));
    assert!(error_of("ezsurf('x^2 + y^2', [2 1])").contains("increasing"));
    assert!(error_of("ezmesh('x^2 + y^2', 'badopt')").contains("unexpected"));
}

// ===================================================================== ezcontour & ezcontourf

#[test]
fn sym4_p4_ezcontour_sym_and_string() {
    let e = run("syms x y; h = ezcontour(x^2 - y^2, [-2 2]); t = h.Type; f = h.Fill; Z = h.ZData;");
    assert_eq!(text(&e, "t"), "contour");
    assert_eq!(text(&e, "f"), "off");
    assert!(!figure(&e).axes.series.is_empty());
    assert!(!figure(&e).axes.title.is_empty());
    assert_eq!(figure(&e).axes.xlabel, "x");
    assert_eq!(figure(&e).axes.ylabel, "y");
    let zm = matrix(&e, "Z");
    assert!(zm.rows() > 10 && zm.cols() > 10);

    let es = run("h = ezcontour('x^2 - y^2', [-2 2]); f = h.Fill; Z = h.ZData;");
    assert_eq!(text(&es, "f"), "off");
    assert_eq!(figure(&es).axes.title, "x^2 - y^2");
    assert_eq!(num(&es, "Z"), num(&e, "Z"));
}

#[test]
fn sym4_p4_ezcontour_handle_default_domain() {
    let e = run("h = ezcontour(@(x,y) x.^2 + y.^2); f = h.Fill; X = h.XData;");
    assert_eq!(text(&e, "f"), "off");
    let xs = num(&e, "X");
    close(xs[0], -TAU, 1e-12);
    close(*xs.last().unwrap(), TAU, 1e-12);
    assert!(!figure(&e).axes.title.is_empty());
}

#[test]
fn sym4_p4_ezcontourf_sym_string_and_handle() {
    let e = run("syms x y; h = ezcontourf(x^2 - y^2, [-2 2]); t = h.Type; f = h.Fill;");
    assert_eq!(text(&e, "t"), "contour");
    assert_eq!(text(&e, "f"), "on");
    assert!(
        figure(&e)
            .axes
            .series
            .iter()
            .any(|s| s.kind == PlotKind::Patch)
    );
    assert!(!figure(&e).axes.title.is_empty());
    assert_eq!(figure(&e).axes.xlabel, "x");
    assert_eq!(figure(&e).axes.ylabel, "y");

    let es = run("h = ezcontourf('x^2 + y^2', [-2 2]); f = h.Fill;");
    assert_eq!(text(&es, "f"), "on");
    assert_eq!(figure(&es).axes.title, "x^2 + y^2");

    let eh = run("h = ezcontourf(@(x,y) x.^2 - y.^2, [-2 2]); f = h.Fill;");
    assert_eq!(text(&eh, "f"), "on");
    assert!(!figure(&eh).axes.title.is_empty());
}

#[test]
fn sym4_p4_ezcontour_errors() {
    assert!(error_of("syms x y z; ezcontour(x + y + z)").contains("Too many symbolic variables"));
    assert!(error_of("ezcontourf('x^2 + y^2', [2 1])").contains("increasing"));
    assert!(error_of("ezcontour('x^2 + y^2', 'circ')").contains("unexpected"));
}

// ===================================================================== ezmeshc & ezsurfc

#[test]
fn sym4_p4_ezmeshc_sym_string_and_handle() {
    let e = run("syms x y; h = ezmeshc(x^2 + y^2, [-2 2]); Z = h.ZData;");
    let fig = figure(&e);
    assert_eq!(fig.axes.view, view3d::VIEW_3D);
    assert_eq!(fig.axes.series.len(), 2);
    assert_eq!(fig.axes.series[0].kind, PlotKind::Patch);
    assert_eq!(fig.axes.series[1].kind, PlotKind::Line);
    let z_min = num(&e, "Z").into_iter().fold(f64::INFINITY, f64::min);
    assert!(
        fig.axes.series[1]
            .z
            .iter()
            .filter(|v| v.is_finite())
            .all(|&z| (z - z_min).abs() < 1e-12)
    );
    assert!(!fig.axes.title.is_empty());
    assert_eq!(fig.axes.xlabel, "x");
    assert_eq!(fig.axes.ylabel, "y");

    let es = run("h = ezmeshc('x^2 + y^2', [-2 2]);");
    assert_eq!(figure(&es).axes.series.len(), 2);
    assert_eq!(figure(&es).axes.title, "x^2 + y^2");

    let eh = run("h = ezmeshc(@(x,y) x.^2 + y.^2, [-2 2]);");
    assert_eq!(figure(&eh).axes.series.len(), 2);
    assert!(!figure(&eh).axes.title.is_empty());
}

#[test]
fn sym4_p4_ezsurfc_sym_string_and_handle() {
    let e = run("syms x y; h = ezsurfc(x^2 + y^2, [-2 2]); Z = h.ZData;");
    let fig = figure(&e);
    assert_eq!(fig.axes.view, view3d::VIEW_3D);
    assert_eq!(fig.axes.series.len(), 2);
    assert_eq!(fig.axes.series[0].kind, PlotKind::Patch);
    assert_eq!(fig.axes.series[1].kind, PlotKind::Line);
    let z_min = num(&e, "Z").into_iter().fold(f64::INFINITY, f64::min);
    assert!(
        fig.axes.series[1]
            .z
            .iter()
            .filter(|v| v.is_finite())
            .all(|&z| (z - z_min).abs() < 1e-12)
    );
    assert!(!fig.axes.title.is_empty());
    assert_eq!(fig.axes.xlabel, "x");
    assert_eq!(fig.axes.ylabel, "y");

    let es = run("h = ezsurfc('x^2 + y^2', [-2 2]);");
    assert_eq!(figure(&es).axes.series.len(), 2);
    assert_eq!(figure(&es).axes.title, "x^2 + y^2");

    let eh = run("h = ezsurfc(@(x,y) x.^2 + y.^2, [-2 2]);");
    assert_eq!(figure(&eh).axes.series.len(), 2);
    assert!(!figure(&eh).axes.title.is_empty());
}

#[test]
fn sym4_p4_ezsurfc_circ_and_leading_axes_target() {
    let ec = run("h = ezsurfc('x^2 + y^2', [-2 2], 'circ');");
    assert_eq!(figure(&ec).axes.series.len(), 2);
    assert_eq!(figure(&ec).axes.series[0].kind, PlotKind::Patch);
    assert_eq!(figure(&ec).axes.series[1].kind, PlotKind::Line);

    let ea = run("ax = gca; ezplot(ax, 'sin(x)', [0 pi]);");
    assert_eq!(figure(&ea).axes.title, "sin(x)");

    let ei = run(
        "syms x y z; ax = gca; h = fimplicit3(ax, x + y + z == 1, [-1 1], 'MeshDensity', 7); V = h.Vertices;",
    );
    assert!(matrix(&ei, "V").rows() > 0);
}

#[test]
fn sym4_fxc_ezplot_named_handle_mfile() {
    // Review item 18: two-argument named handle on path must route through implicit ezplot
    // and produce the same circle contour as the equivalent anonymous handle.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("circlefun.m"),
        "function z = circlefun(x, y)\nz = x.^2 + y.^2 - 1;\nend\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("parabolafun.m"),
        "function y = parabolafun(x)\ny = x.^2 - 1;\nend\n",
    )
    .unwrap();
    let folder = dir.path().to_string_lossy().replace('\'', "''");

    let e_named = run(&format!(
        "addpath('{folder}'); h = ezplot(@circlefun, [-2 2]); X = h.XData; Y = h.YData;"
    ));
    let e_anon = run("h = ezplot(@(x,y) x.^2 + y.^2 - 1, [-2 2]); X = h.XData; Y = h.YData;");

    let (xn, yn) = (num(&e_named, "X"), num(&e_named, "Y"));
    let (xa, ya) = (num(&e_anon, "X"), num(&e_anon, "Y"));
    assert_eq!(
        xn.len(),
        xa.len(),
        "named and anonymous contours should match"
    );
    let pts: Vec<(f64, f64)> = xn
        .iter()
        .copied()
        .zip(yn.iter().copied())
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .collect();
    assert!(
        pts.len() > 50,
        "expected >50 circle points, got {}",
        pts.len()
    );
    for (a, b) in pts {
        assert!(
            (a * a + b * b - 1.0).abs() < 0.05,
            "point ({a}, {b}) off circle"
        );
    }
    for (&a, &b) in xn.iter().zip(&xa) {
        if a.is_finite() && b.is_finite() {
            close(a, b, 1e-12);
        } else {
            assert!(a.is_nan() && b.is_nan());
        }
    }
    for (&a, &b) in yn.iter().zip(&ya) {
        if a.is_finite() && b.is_finite() {
            close(a, b, 1e-12);
        } else {
            assert!(a.is_nan() && b.is_nan());
        }
    }
    assert_eq!(figure(&e_named).axes.title, "circlefun");
    assert_eq!(figure(&e_named).axes.xlabel, "x");
    assert_eq!(figure(&e_named).axes.ylabel, "y");

    // 1-argument named handle on path stays on the explicit fplot route.
    let e_1d = run(&format!(
        "addpath('{folder}'); h = ezplot(@parabolafun, [-2 2]); X = h.XData; Y = h.YData;"
    ));
    let (x1, y1) = (num(&e_1d, "X"), num(&e_1d, "Y"));
    assert!(x1.len() > 20);
    for (&xv, &yv) in x1.iter().zip(&y1) {
        close(yv, xv * xv - 1.0, 1e-10);
    }
    assert_eq!(figure(&e_1d).axes.title, "parabolafun");
    assert_eq!(figure(&e_1d).axes.xlabel, "x");
}

#[test]
fn sym4_fxc_ezplot_named_handle_local_function() {
    // Review item 18: local 2-argument function handle inside a file (and returned from it)
    // must also resolve arity 2 and route through implicit ezplot.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("local_ez_driver.m"),
        "function [X, Y, f_out] = local_ez_driver()\n\
         h = ezplot(@local_ellipse, [-3 3]);\n\
         X = h.XData;\n\
         Y = h.YData;\n\
         f_out = @local_ellipse;\n\
         end\n\
         function z = local_ellipse(x, y)\n\
         z = (x./2).^2 + y.^2 - 1;\n\
         end\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("three_arg_fun.m"),
        "function w = three_arg_fun(x, y, z)\nw = x + y + z;\nend\n",
    )
    .unwrap();
    let folder = dir.path().to_string_lossy().replace('\'', "''");

    let e = run(&format!(
        "addpath('{folder}'); [X, Y, f_out] = local_ez_driver(); \
         h2 = ezplot(f_out, [-3 3]); X2 = h2.XData; Y2 = h2.YData;"
    ));
    for (x_name, y_name) in [("X", "Y"), ("X2", "Y2")] {
        let pts: Vec<(f64, f64)> = num(&e, x_name)
            .into_iter()
            .zip(num(&e, y_name))
            .filter(|(a, b)| a.is_finite() && b.is_finite())
            .collect();
        assert!(
            pts.len() > 50,
            "expected >50 ellipse points for {x_name}, got {}",
            pts.len()
        );
        for (a, b) in pts {
            assert!(
                ((a / 2.0).powi(2) + b * b - 1.0).abs() < 0.05,
                "point ({a}, {b}) off ellipse"
            );
        }
    }
    assert_eq!(figure(&e).axes.xlabel, "x");
    assert_eq!(figure(&e).axes.ylabel, "y");

    // 3-argument named handle must be rejected cleanly by ezplot.
    let err = error_of(&format!("addpath('{folder}'); ezplot(@three_arg_fun);"));
    assert!(err.contains("at most 2"), "unexpected error: {err}");
}
