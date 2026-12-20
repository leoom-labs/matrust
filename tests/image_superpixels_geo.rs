//! `superpixels` and `imseggeodesic`.
//!
//! Reference sources (tool/refs/image/superpixels_geo.py):
//! - Superpixels: synthetic piecewise-constant images with a known region map
//!   (labels must never straddle a rectangle edge), and scikit-image
//!   `segmentation.slic` (Lab, n_segments=48, compactness=10) on the same
//!   60x80 four-rectangle image: 35 segments, 0 straddling (SLIC) and 48
//!   segments, 1 straddling (slic_zero); all 4-connected.  On the stripe image
//!   skimage gives mean perimeter^2/area 21.09 (compactness 1) vs 16.02 (100).
//! - Geodesic segmentation: known region maps of synthetic 2- and 3-colour
//!   images, and a hand-written Bai & Sapiro geodesic-distance segmentation
//!   (skimage `color.rgb2lab`, same likelihood model) that reproduces both maps
//!   with 0 mismatching pixels.
use matrust::Engine;
use std::collections::HashMap;

/// The 60x80 four-rectangle RGB image A and its region map R (1..4).
const RECTANGLES: &str = "A = zeros(60, 80, 3); \
    cols = [0.9 0.1 0.1; 0.1 0.8 0.2; 0.2 0.2 0.9; 0.9 0.9 0.2]; \
    [c, r] = meshgrid(1:80, 1:60); R = (r > 25) * 2 + (c > 35) + 1; \
    for ch = 1:3, P = zeros(60, 80); for k = 1:4, P(R == k) = cols(k, ch); end, A(:, :, ch) = P; end";

/// 40x60 two-colour image with a diagonal boundary, region map T, scribbles BW1, BW2.
const TWO: &str = "[c, r] = meshgrid(1:60, 1:40); T = 1 + (c >= 25 + r / 2); \
    t = 0.05 * sin(0.9 * r) .* cos(1.3 * c); C = [0.8 0.2 0.2; 0.2 0.3 0.8]; \
    RGB = zeros(40, 60, 3); for ch = 1:3, RGB(:, :, ch) = (T == 1) * C(1, ch) + (T == 2) * C(2, ch) + t; end; \
    BW1 = false(40, 60); BW1(10:30, 5) = true; BW2 = false(40, 60); BW2(10:30, 55) = true;";

/// 45x60 three-colour image: background, disk and rectangle; scribbles BW1..BW3.
const THREE: &str = "[c, r] = meshgrid(1:60, 1:45); T = ones(45, 60); \
    T((r - 15).^2 + (c - 20).^2 <= 100) = 2; T(r >= 28 & r <= 42 & c >= 35 & c <= 55) = 3; \
    t = 0.05 * sin(0.9 * r) .* cos(1.3 * c); C = [0.2 0.7 0.3; 0.85 0.15 0.1; 0.15 0.2 0.85]; \
    RGB = zeros(45, 60, 3); for ch = 1:3, P = t; for k = 1:3, P(T == k) = P(T == k) + C(k, ch); end, RGB(:, :, ch) = P; end; \
    BW1 = false(45, 60); BW1(44, 2:12) = true; BW2 = false(45, 60); BW2(15, 16:24) = true; \
    BW3 = false(45, 60); BW3(35, 40:50) = true;";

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

/// Checks a column-major rows x cols label map: labels 1..count, all used,
/// every label one 4-connected piece. Returns the number of labels.
fn check_labels(l: &[f64], rows: usize, cols: usize) -> usize {
    assert_eq!(l.len(), rows * cols);
    let count = l.iter().copied().fold(0., f64::max) as usize;
    let mut size = vec![0usize; count + 1];
    for &v in l {
        assert!(
            v >= 1. && v.fract() == 0.,
            "label {v} is not a positive integer"
        );
        size[v as usize] += 1;
    }
    assert!(
        size[1..].iter().all(|&s| s > 0),
        "labels 1..{count} not all used"
    );
    let mut seen = vec![false; l.len()];
    let mut pieces = 0;
    for start in 0..l.len() {
        if seen[start] {
            continue;
        }
        pieces += 1;
        seen[start] = true;
        let mut stack = vec![start];
        while let Some(p) = stack.pop() {
            let (r, c) = (p % rows, p / rows);
            let near = [
                (r > 0).then(|| p - 1),
                (r + 1 < rows).then(|| p + 1),
                (c > 0).then(|| p - rows),
                (c + 1 < cols).then(|| p + rows),
            ];
            for q in near.into_iter().flatten() {
                if !seen[q] && l[q] == l[start] {
                    seen[q] = true;
                    stack.push(q);
                }
            }
        }
    }
    assert_eq!(pieces, count, "some label is not 4-connected");
    count
}

/// Labels whose pixels cover more than one region of the map.
fn straddling(l: &[f64], region: &[f64]) -> usize {
    let mut first: HashMap<u64, f64> = HashMap::new();
    let mut bad = std::collections::HashSet::new();
    for (&v, &g) in l.iter().zip(region) {
        let e = first.entry(v as u64).or_insert(g);
        if *e != g {
            bad.insert(v as u64);
        }
    }
    bad.len()
}

/// Mean perimeter^2 / area over labels (perimeter = pixel edges facing
/// another label or the border).
fn shape_index(l: &[f64], rows: usize, cols: usize) -> f64 {
    let mut perim: HashMap<u64, f64> = HashMap::new();
    let mut area: HashMap<u64, f64> = HashMap::new();
    for p in 0..l.len() {
        let (r, c) = (p % rows, p / rows);
        let k = l[p] as u64;
        *area.entry(k).or_default() += 1.;
        let near = [
            (r > 0).then(|| p - 1),
            (r + 1 < rows).then(|| p + 1),
            (c > 0).then(|| p - rows),
            (c + 1 < cols).then(|| p + rows),
        ];
        let edges = near
            .iter()
            .filter(|q| q.is_none_or(|q| l[q] != l[p]))
            .count();
        *perim.entry(k).or_default() += edges as f64;
    }
    area.iter().map(|(k, a)| perim[k].powi(2) / a).sum::<f64>() / area.len() as f64
}

#[test]
fn superpixels_rectangles_connected_and_edge_adherent() {
    // Known region map; skimage slic: 35 (SLIC) / 48 (SLICO) segments, 0 / 1 straddling.
    let mut e = run(RECTANGLES);
    let region = values(&mut e, "R");
    for method in ["slic0", "slic"] {
        e.execute(&format!(
            "[L, NumLabels] = superpixels(A, 48, 'Method', '{method}');"
        ))
        .unwrap();
        assert_eq!(values(&mut e, "size(L)"), [60., 80.]);
        assert_eq!(values(&mut e, "isa(L, 'double')"), [1.]);
        let l = values(&mut e, "L");
        let count = check_labels(&l, 60, 80);
        assert_eq!(values(&mut e, "NumLabels"), [count as f64]);
        assert!(
            (34..=62).contains(&count),
            "{method}: {count} labels, want 48 +- 30 % (skimage: 35 / 48)"
        );
        assert_eq!(
            straddling(&l, &region),
            0,
            "{method}: a label straddles a rectangle edge (skimage: <= 1)"
        );
    }
    // Default method is slic0.
    e.execute("L0 = superpixels(A, 48); L1 = superpixels(A, 48, 'Method', 'slic0');")
        .unwrap();
    assert_eq!(values(&mut e, "isequal(L0, L1)"), [1.]);
}

#[test]
fn superpixels_compactness_controls_regularity() {
    // Stripes: skimage mean perimeter^2/area 21.09 (compactness 1) vs 16.02 (100).
    let mut e = run("[c, r] = meshgrid(1:80, 1:60); I = 0.5 + 0.4 * sin(0.25 * (c + 2 * r));");
    e.execute("[L1, n1] = superpixels(I, 48, 'Method', 'slic', 'Compactness', 1);")
        .unwrap();
    e.execute("[L2, n2] = superpixels(I, 48, 'Method', 'slic', 'Compactness', 100);")
        .unwrap();
    let (l1, l2) = (values(&mut e, "L1"), values(&mut e, "L2"));
    check_labels(&l1, 60, 80);
    let n2 = check_labels(&l2, 60, 80);
    assert!(
        (40..=56).contains(&n2),
        "near the 6 x 8 seed grid at high compactness: {n2}"
    );
    let (low, high) = (shape_index(&l1, 60, 80), shape_index(&l2, 60, 80));
    assert!(
        (high - 16.).abs() < 3.,
        "compact labels are near squares (16): {high}"
    );
    assert!(
        low > high + 1.,
        "low compactness is less regular: {low} vs {high}"
    );
}

#[test]
fn superpixels_input_forms() {
    // IsInputLab with rgb2lab(A) gives the same labels as RGB A; uint8 grayscale
    // and NumIterations run; N = 1 gives a single seed.
    let mut e = run(RECTANGLES);
    e.execute("La = superpixels(A, 48); Lb = superpixels(rgb2lab(A), 48, 'IsInputLab', true);")
        .unwrap();
    assert_eq!(values(&mut e, "isequal(La, Lb)"), [1.]);
    e.execute("G = uint8(R * 50); [Lg, ng] = superpixels(G, 12, 'NumIterations', 3);")
        .unwrap();
    let region = values(&mut e, "R");
    let lg = values(&mut e, "Lg");
    let n = check_labels(&lg, 60, 80);
    assert_eq!(values(&mut e, "ng"), [n as f64]);
    assert_eq!(straddling(&lg, &region), 0);
    e.execute("[L1, n1] = superpixels(A, 1);").unwrap();
    // One seed covers the whole image: one connected label (at most one per rectangle).
    let one = values(&mut e, "n1")[0];
    assert!((1. ..=4.).contains(&one), "{one}");
}

#[test]
fn superpixels_errors() {
    let base = format!("{RECTANGLES}; ");
    for (call, text) in [
        ("superpixels(A, 0)", "N must be a positive integer"),
        ("superpixels(A, 2.5)", "N must be a positive integer"),
        (
            "superpixels(A, 4801)",
            "N must not exceed the number of pixels (4800)",
        ),
        (
            "superpixels(A, 10, 'Method', 'quick')",
            "Method must be 'slic0' or 'slic'",
        ),
        (
            "superpixels(A, 10, 'Compactness', -1)",
            "Compactness must be a positive finite scalar",
        ),
        (
            "superpixels(A, 10, 'NumIterations', 0)",
            "NumIterations must be a positive integer",
        ),
        ("superpixels(A, 10, 'Bogus', 1)", "unknown option 'Bogus'"),
        (
            "superpixels(A, 10, 'Method')",
            "name-value arguments must come in pairs",
        ),
        (
            "superpixels(A(:, :, 1:2), 10)",
            "A must be a 2-D grayscale or M-by-N-by-3 RGB image",
        ),
        ("superpixels(A)", "expected superpixels(A, N"),
    ] {
        let message = error(&format!("{base} {call}"));
        assert!(
            message.contains("superpixels: ") && message.contains(text),
            "{call}: {message}"
        );
    }
}

/// Fraction of pixels where L differs from the region map T.
fn mismatch(e: &mut Engine) -> f64 {
    values(e, "nnz(L ~= T) / numel(T)")[0]
}

fn check_probabilities(e: &mut Engine, rows: f64, cols: f64, k: f64) {
    assert_eq!(values(e, "size(P)"), [rows, cols, k]);
    assert_eq!(values(e, "all(P(:) >= 0 & P(:) <= 1)"), [1.]);
    assert_eq!(values(e, "max(max(abs(sum(P, 3) - 1))) < 1e-12"), [1.]);
}

#[test]
fn imseggeodesic_two_colours() {
    // Known map; the Python geodesic reference reproduces it with 0 mismatches.
    let mut e = run(TWO);
    e.execute("[L, P] = imseggeodesic(RGB, BW1, BW2);").unwrap();
    assert_eq!(values(&mut e, "size(L)"), [40., 60.]);
    assert_eq!(values(&mut e, "isa(L, 'double')"), [1.]);
    let m = mismatch(&mut e);
    assert!(m <= 0.02, "mismatch {m}");
    check_probabilities(&mut e, 40., 60., 2.);
    // Scribble pixels are certain; L agrees with the larger probability.
    e.execute("P1 = P(:, :, 1); P2 = P(:, :, 2);").unwrap();
    assert_eq!(
        values(&mut e, "all(P1(BW1) == 1) && all(P2(BW2) == 1)"),
        [1.]
    );
    assert_eq!(
        values(&mut e, "isequal(L, 1 + (P(:, :, 2) > P(:, :, 1)))"),
        [1.]
    );
    // uint8 input and adaptive channel weighting give the same map.
    e.execute("L8 = imseggeodesic(uint8(round(RGB * 255)), BW1, BW2); La = imseggeodesic(RGB, BW1, BW2, 'AdaptiveChannelWeighting', true);")
        .unwrap();
    assert!(values(&mut e, "nnz(L8 ~= T) / numel(T)")[0] <= 0.02);
    assert!(values(&mut e, "nnz(La ~= T) / numel(T)")[0] <= 0.02);
    // Threshold 1: only the certain (scribble) pixels keep a label, the rest are 0.
    e.execute("Lt = imseggeodesic(RGB, BW1, BW2, 'Threshold', 1);")
        .unwrap();
    assert_eq!(values(&mut e, "isequal(Lt ~= 0, BW1 | BW2)"), [1.]);
    assert_eq!(
        values(&mut e, "all(Lt(BW1) == 1) && all(Lt(BW2) == 2)"),
        [1.]
    );
}

#[test]
fn imseggeodesic_three_colours() {
    // Known map (background, disk, rectangle); Python reference: 0 mismatches.
    let mut e = run(THREE);
    e.execute("[L, P] = imseggeodesic(RGB, BW1, BW2, BW3);")
        .unwrap();
    let m = mismatch(&mut e);
    assert!(m <= 0.02, "mismatch {m}");
    assert_eq!(values(&mut e, "unique(L)'"), [1., 2., 3.]);
    check_probabilities(&mut e, 45., 60., 3.);
    e.execute("La = imseggeodesic(RGB, BW1, BW2, BW3, 'AdaptiveChannelWeighting', true);")
        .unwrap();
    assert!(values(&mut e, "nnz(La ~= T) / numel(T)")[0] <= 0.02);
}

#[test]
fn imseggeodesic_errors() {
    let base = format!("{TWO} ");
    for (call, text) in [
        (
            "imseggeodesic(RGB, BW1, BW1)",
            "BW1 and BW2 must not overlap",
        ),
        (
            "imseggeodesic(RGB, BW1, false(40, 60))",
            "BW2 must mark at least one pixel",
        ),
        (
            "imseggeodesic(RGB, BW1, false(40, 61))",
            "BW2 must be a 2-D mask of size 40-by-60",
        ),
        (
            "imseggeodesic(RGB(:, :, 1), BW1, BW2)",
            "RGB must be an M-by-N-by-3 truecolor image",
        ),
        (
            "imseggeodesic(RGB, BW1)",
            "expected imseggeodesic(RGB, BW1, BW2)",
        ),
        (
            "imseggeodesic(RGB, BW1, BW2, 'Threshold', 2)",
            "Threshold must be a scalar in [0, 1]",
        ),
        (
            "imseggeodesic(RGB, BW1, BW2, 'Bogus', 1)",
            "unknown option 'Bogus'",
        ),
    ] {
        let message = error(&format!("{base} {call}"));
        assert!(
            message.contains("imseggeodesic: ") && message.contains(text),
            "{call}: {message}"
        );
    }
}
