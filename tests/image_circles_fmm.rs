//! `imfindcircles` and `imsegfmm`.
//!
//! Reference sources (tool/refs/image/circles_fmm.py):
//! - Circles: a synthetic scene with known centres and radii (drawn disks), and
//!   scikit-image `transform.hough_circle` + `hough_circle_peaks` on Canny edges,
//!   which finds the same three centres [30 35] r=18, [75 22] r=12, [72 70] r=10.
//! - Fast marching: an independent first-order FMM (Sethian 1996) in Python for
//!   exact grid values, plus exact Euclidean and geometric path lengths.
use matrust::Engine;

/// The circle scene of tool/refs/image/circles_fmm.py.
const SCENE: &str = "[x, y] = meshgrid(1:100); A = 0.4 * ones(100); \
    A((x - 30).^2 + (y - 35).^2 <= 18^2) = 1; \
    A((x - 72).^2 + (y - 70).^2 <= 10^2) = 0.7; \
    A((x - 75).^2 + (y - 22).^2 <= 12^2) = 0;";

fn values(e: &mut Engine, expression: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({expression});")).unwrap();
    e.variables["zz__"].data().to_vec()
}

fn run(source: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(source).unwrap();
    e
}

fn error(source: &str) -> String {
    Engine::default().execute(source).unwrap_err().to_string()
}

/// Asserts circle k (0-based) of the K-by-2 centres `c` and radii `r`.
fn assert_circle(c: &[f64], r: &[f64], k: usize, x: f64, y: f64, radius: f64) {
    let n = r.len();
    assert!(
        (c[k] - x).abs() <= 1. && (c[n + k] - y).abs() <= 1.,
        "centre {k}: got [{} {}], want [{x} {y}]",
        c[k],
        c[n + k]
    );
    assert!(
        (r[k] - radius).abs() <= 1.,
        "radius {k}: got {}, want {radius}",
        r[k]
    );
}

#[test]
fn imfindcircles_bright_and_dark_disks() {
    // Known geometry (drawn disks); skimage hough_circle_peaks gives the same centres.
    let mut e = run(SCENE);
    e.execute("[c, r, m] = imfindcircles(A, [8 20]);").unwrap();
    let (c, r, m) = (
        values(&mut e, "c"),
        values(&mut e, "r"),
        values(&mut e, "m"),
    );
    assert_eq!(values(&mut e, "size(c)"), [2., 2.]);
    assert_eq!(values(&mut e, "size(r)"), [2., 1.]);
    assert_eq!(values(&mut e, "size(m)"), [2., 1.]);
    assert_circle(&c, &r, 0, 30., 35., 18.);
    assert_circle(&c, &r, 1, 72., 70., 10.);
    assert!(m[0] >= m[1], "metric sorted descending: {m:?}");
    assert!(
        m[0] > 0.8 && m[0] < 1.2,
        "full high-contrast circle ~1: {m:?}"
    );
    assert!(
        m[1] > 0.3 && m[1] < 0.6,
        "weak circle (half contrast): {m:?}"
    );

    e.execute("[c, r, m] = imfindcircles(A, [8 20], 'ObjectPolarity', 'dark');")
        .unwrap();
    let (c, r) = (values(&mut e, "c"), values(&mut e, "r"));
    assert_eq!(r.len(), 1, "only the dark disk: {c:?} {r:?}");
    assert_circle(&c, &r, 0, 75., 22., 12.);

    // Lower sensitivity (threshold 1 - 0.4 = 0.6) drops the weak circle.
    e.execute("[c, r] = imfindcircles(A, [8 20], 'Sensitivity', 0.4);")
        .unwrap();
    let (c, r) = (values(&mut e, "c"), values(&mut e, "r"));
    assert_eq!(r.len(), 1, "{c:?} {r:?}");
    assert_circle(&c, &r, 0, 30., 35., 18.);
}

#[test]
fn imfindcircles_twostage_rgb_uint8_and_single_radius() {
    // Known geometry: the same drawn disks in other input classes and methods.
    let mut e = run(SCENE);
    e.execute("[c1, r1, m1] = imfindcircles(A, [8 20]);")
        .unwrap();
    e.execute("[c2, r2, m2] = imfindcircles(A, [8 20], 'Method', 'TwoStage');")
        .unwrap();
    let (c, r) = (values(&mut e, "c2"), values(&mut e, "r2"));
    assert_eq!(r.len(), 2);
    assert_circle(&c, &r, 0, 30., 35., 18.);
    assert_circle(&c, &r, 1, 72., 70., 10.);
    // TwoStage shares the centres and metrics; its radius comes from a radial histogram.
    assert_eq!(values(&mut e, "max(abs(c1(:) - c2(:)))"), [0.]);
    assert_eq!(values(&mut e, "max(abs(m1 - m2))"), [0.]);

    e.execute("[c3, r3] = imfindcircles(cat(3, A, A, A), [8 20]);")
        .unwrap();
    assert!(values(&mut e, "max(abs([c1(:); r1] - [c3(:); r3]))")[0] < 1e-6);
    e.execute("[c4, r4] = imfindcircles(im2uint8(A), [8 20]);")
        .unwrap();
    let (c, r) = (values(&mut e, "c4"), values(&mut e, "r4"));
    assert_eq!(r.len(), 2);
    assert_circle(&c, &r, 0, 30., 35., 18.);

    // Scalar radius: radii equal it exactly.
    e.execute("[c5, r5] = imfindcircles(A, 18);").unwrap();
    let (c, r) = (values(&mut e, "c5"), values(&mut e, "r5"));
    assert!(!r.is_empty());
    assert_circle(&c, &r, 0, 30., 35., 18.);
    assert!(r.iter().all(|&v| v == 18.), "{r:?}");

    // Logical input: a single disk.
    e.execute("B = (x - 50).^2 + (y - 45).^2 <= 15^2; [c6, r6] = imfindcircles(B, [10 20]);")
        .unwrap();
    let (c, r) = (values(&mut e, "c6"), values(&mut e, "r6"));
    assert_eq!(r.len(), 1);
    assert_circle(&c, &r, 0, 50., 45., 15.);
}

#[test]
fn imfindcircles_empty_results_and_warnings() {
    // Hand-derived: a constant image has no edges.
    let mut e = run("[c, r, m] = imfindcircles(zeros(50), [5 10]);");
    assert_eq!(values(&mut e, "size(c)"), [0., 2.]);
    assert_eq!(values(&mut e, "size(r)"), [0., 1.]);
    assert_eq!(values(&mut e, "size(m)"), [0., 1.]);
    e.execute(SCENE).unwrap();
    e.execute("[c, r, m] = imfindcircles(A, [40 45]);").unwrap();
    assert_eq!(values(&mut e, "size(c)"), [0., 2.]);
    assert_eq!(values(&mut e, "size(m)"), [0., 1.]);

    e.execute("lastwarn(''); imfindcircles(A, [1 2]); w = lastwarn;")
        .unwrap();
    assert_eq!(values(&mut e, "contains(w, 'below 3')"), [1.]);
    e.execute("lastwarn(''); imfindcircles(A, [5 20]); w = lastwarn;")
        .unwrap();
    assert_eq!(values(&mut e, "contains(w, 'rmax > 3*rmin')"), [1.]);
    e.execute("lastwarn(''); imfindcircles(A, [8 20]); w = lastwarn;")
        .unwrap();
    assert_eq!(values(&mut e, "isempty(w)"), [1.]);
}

#[test]
fn imfindcircles_errors() {
    assert!(error("imfindcircles(ones(10), 0)").contains("positive integers"));
    assert!(error("imfindcircles(ones(10), 2.5)").contains("positive integers"));
    assert!(error("imfindcircles(ones(10), [10 5])").contains("rmin <= rmax"));
    assert!(error("imfindcircles(ones(10), [1 2 3])").contains("2-element"));
    assert!(error("imfindcircles(ones(10), [5 8], 'Sensitivity', 1.5)").contains("[0, 1]"));
    assert!(error("imfindcircles(ones(10), [5 8], 'EdgeThreshold', -1)").contains("[0, 1]"));
    assert!(error("imfindcircles(ones(10), [5 8], 'ObjectPolarity', 'grey')").contains("'bright'"));
    assert!(error("imfindcircles(ones(10), [5 8], 'Method', 'x')").contains("PhaseCode"));
    assert!(error("imfindcircles(ones(10), [5 8], 'Bogus', 1)").contains("unknown parameter"));
    assert!(error("imfindcircles(ones(10, 10, 2), [5 8])").contains("RGB"));
    assert!(error("imfindcircles(ones(10))").contains("radiusRange"));
    assert!(error("[a, b, c, d] = imfindcircles(ones(10), 5)").contains("too many output"));
}

#[test]
fn imsegfmm_uniform_weight_is_euclidean_within_fmm_error() {
    // Python FMM: max T = 29.309059629326963 at the corners; first-order FMM error
    // vs Euclidean distance is <= 20.71 % everywhere and <= 6.97 % at distance >= 10,
    // never below the Euclidean distance. Axis distances are exact.
    let mut e = run("[BW, D] = imsegfmm(ones(41), 21, 21, 0.5);");
    let tmax = 29.309059629326963;
    let d = values(&mut e, "D");
    let bw = values(&mut e, "BW");
    assert_eq!(values(&mut e, "class(BW)"), values(&mut e, "class(true)"));
    for col in 0..41 {
        for row in 0..41 {
            let i = row + 41 * col;
            let euclid = ((row as f64 - 20.).powi(2) + (col as f64 - 20.).powi(2)).sqrt();
            let t = d[i] * tmax;
            assert!(t >= euclid - 1e-9, "({row},{col}) {t} < {euclid}");
            if euclid > 0. {
                let rel = (t - euclid) / euclid;
                assert!(rel <= 0.2072, "({row},{col}) rel {rel}");
                if euclid >= 10. {
                    assert!(rel <= 0.0697, "({row},{col}) rel {rel}");
                }
            }
            assert_eq!(bw[i], f64::from(u8::from(d[i] <= 0.5)));
        }
    }
    assert!((d[20 + 41 * 40] - 20. / tmax).abs() < 1e-12);
    assert_eq!(d[40 + 41 * 40], 1.);
    assert_eq!(d[20 + 41 * 20], 0.);
}

#[test]
fn imsegfmm_path_goes_around_a_wall() {
    // Python FMM: T(10,25) = 49.04841597325763, max finite T = 59.42901067662669;
    // the geometric path around the wall is 2*hypot(21,10) = 46.52 (Euclidean 20).
    let mut e = run(
        "W = ones(40, 30); W(1:30, 15) = 0; seed = false(40, 30); seed(10, 5) = true; \
         [BW, D] = imsegfmm(W, seed, 0.5);",
    );
    let t = values(&mut e, "D(10, 25)")[0] * 59.42901067662669;
    assert!((t - 49.04841597325763).abs() < 1e-9, "{t}");
    assert!(t > 46.5 && t < 46.52 * 1.06, "{t}");
    assert_eq!(values(&mut e, "all(isinf(D(1:30, 15)))"), [1.]);
    assert_eq!(values(&mut e, "any(BW(1:30, 15))"), [0.]);
    assert_eq!(values(&mut e, "max(D(isfinite(D)))"), [1.]);
    assert_eq!(values(&mut e, "BW(10, 25)"), [0.]);
    assert_eq!(values(&mut e, "BW(10, 6)"), [1.]);
}

#[test]
fn imsegfmm_seed_forms_agree_with_reference() {
    // Python FMM D = T / max(T) for 5x6, seeds (row 2, col 3) and (row 5, col 6).
    let expected = [
        0.636867587435179,
        0.5004206576787,
        0.636867587435179,
        0.813793007680399,
        1.,
        0.42713574908457,
        0.25021032883935,
        0.42713574908457,
        0.636867587435179,
        0.832870814430322,
        0.25021032883935,
        0.,
        0.25021032883935,
        0.5004206576787,
        0.67734607792392,
        0.42713574908457,
        0.25021032883935,
        0.42713574908457,
        0.60406116932979,
        0.5004206576787,
        0.636867587435179,
        0.5004206576787,
        0.60406116932979,
        0.42713574908457,
        0.25021032883935,
        0.832870814430322,
        0.67734607792392,
        0.5004206576787,
        0.25021032883935,
        0.,
    ];
    let mut e = run("mask = false(5, 6); mask(2, 3) = true; mask(5, 6) = true; \
         [B1, D1] = imsegfmm(ones(5, 6), mask, 0.3); \
         [B2, D2] = imsegfmm(ones(5, 6), [3 6], [2 5], 0.3); \
         [B3, D3] = imsegfmm(ones(5, 6), [3; 6], [2; 5], [1; 1], 0.3);");
    for k in 1..=3 {
        let d = values(&mut e, &format!("D{k}"));
        assert_eq!(d.len(), 30);
        for (i, (a, b)) in d.iter().zip(expected).enumerate() {
            assert!((a - b).abs() < 1e-12, "D{k}[{i}] {a} vs {b}");
        }
        let bw = values(&mut e, &format!("B{k}"));
        assert_eq!(bw.iter().sum::<f64>(), 8.);
    }
    // 1-D speeds 2 then 0.5: T = 0 .5 1 1.5 2 4 6 8 10 12 (Python FMM, exact).
    let mut e = run("[BW, D] = imsegfmm([2 2 2 2 2 0.5 0.5 0.5 0.5 0.5], 1, 1, 0.2);");
    let d = values(&mut e, "D * 12");
    for (a, b) in d.iter().zip([0., 0.5, 1., 1.5, 2., 4., 6., 8., 10., 12.]) {
        assert!((a - b).abs() < 1e-12, "{d:?}");
    }
    assert_eq!(
        values(&mut e, "BW"),
        [1., 1., 1., 1., 1., 0., 0., 0., 0., 0.]
    );
}

#[test]
fn imsegfmm_three_dimensional() {
    // Python FMM on 7x7x7 from (4,4,4): T(4,4,7) = 3, T(7,7,7) = 6.126799873052435 (max),
    // T(4,7,7) = 4.755149829934991.
    let mut e = run("[BW, D] = imsegfmm(ones(7, 7, 7), 4, 4, 4, 0.5); \
         m = false(7, 7, 7); m(4, 4, 4) = true; [BW2, D2] = imsegfmm(ones(7, 7, 7), m, 0.5);");
    assert_eq!(values(&mut e, "size(D)"), [7., 7., 7.]);
    assert_eq!(values(&mut e, "size(BW)"), [7., 7., 7.]);
    let tmax = 6.126799873052435;
    assert!((values(&mut e, "D(4, 4, 7)")[0] - 3. / tmax).abs() < 1e-12);
    assert!((values(&mut e, "D(4, 7, 7)")[0] - 4.755149829934991 / tmax).abs() < 1e-12);
    assert_eq!(values(&mut e, "D(7, 7, 7)"), [1.]);
    assert_eq!(values(&mut e, "D(4, 4, 4)"), [0.]);
    assert_eq!(values(&mut e, "isequal(D, D2) && isequal(BW, BW2)"), [1.]);
    assert_eq!(values(&mut e, "isequal(BW, D <= 0.5)"), [1.]);
}

#[test]
fn imsegfmm_errors() {
    assert!(error("imsegfmm([1 -1], 1, 1, 0.5)").contains("non-negative"));
    assert!(error("imsegfmm([1 NaN], 1, 1, 0.5)").contains("NaN"));
    assert!(error("imsegfmm(ones(3), 1, 1, 1.5)").contains("[0, 1]"));
    assert!(error("imsegfmm(ones(3), true(2), 0.5)").contains("same size"));
    assert!(error("imsegfmm(ones(3), false(3), 0.5)").contains("at least one seed"));
    assert!(error("imsegfmm(ones(3, 3, 3), 1, 1, 0.5)").contains("C, R and P"));
    assert!(error("imsegfmm(ones(3), 4, 1, 0.5)").contains("from 1 to 3"));
    assert!(error("imsegfmm(ones(3), [1 2], 1, 0.5)").contains("same length"));
    assert!(error("imsegfmm(ones(3), 0.5)").contains("expected imsegfmm"));
    assert!(error("[a, b, c] = imsegfmm(ones(3), 1, 1, 0.5)").contains("too many output"));
    let mut e = run("x = exist('imsegfmm'); y = exist('imfindcircles');");
    assert_eq!(values(&mut e, "[x y]"), [5., 5.]);
}

#[test]
fn imfindcircles_and_hough_reject_huge_sizes_without_overflow() {
    assert!(error("imfindcircles([0 1;0 1],[1 1e9])").contains("limit"));
    assert!(error("hough(true(2,2),'RhoResolution',sqrt(2)/2^63)").contains("limit"));
    assert!(error("hough(true(2,2),'RhoResolution',1e-300)").contains("limit"));
    assert!(error("houghpeaks(ones(3,3),1,'NHoodSize',[1e9+1 1e9+1])").contains("size(H)"));
    assert!(error("houghpeaks(ones(3,3),1,'NHoodSize',[1e30 1e30])").contains("odd"));
    assert!(error("houghpeaks(ones(3,3),1,'NHoodSize',[5 3])").contains("size(H)"));
    assert!(error("houghpeaks(ones(3,3),1,'NHoodSize',[2 3])").contains("odd"));
    assert!(error("houghpeaks(ones(3,3),1,'NHoodSize',[0 3])").contains("odd"));
}
