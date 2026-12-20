//! `grabcut`: iterative GMM graph-cut foreground/background segmentation.
//!
//! Reference sources (tool/refs/image/grabcut.py):
//! - Rother, Kolmogorov & Blake, "GrabCut: Interactive Foreground Extraction
//!   using Iterated Graph Cuts", ACM SIGGRAPH 2004.
//! - Synthetic images with known foreground (16x16 square in a 40x40 image,
//!   4x4x4 cube in an 8x8x8 volume) verified by our NumPy/SciPy/scikit-learn
//!   replica (`scipy.sparse.csgraph.maximum_flow` for exact min-cut and
//!   `sklearn.mixture.GaussianMixture` log-likelihood cross-check to 7.1e-15).
use matrust::Engine;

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

/// Two-colour 40x40 image, 10x10 grid of 4x4 label blocks, 24x24 ROI around
/// the 16x16 foreground square, and known ground truth.
const SCENE: &str = "A = 0.2 * ones(40); A(13:28, 13:28) = 0.8; \
    [c, r] = meshgrid(1:40); L = floor((r - 1) / 4) + 10 * floor((c - 1) / 4) + 1; \
    ROI = false(40); ROI(9:32, 9:32) = true; \
    truth = A > 0.5;";

/// Deterministic noisy version of the scene (noise in [-0.15, 0.15]).
const NOISE: &str = "An = A + 0.3 * reshape(mod((0:1599) * 7919, 101) / 100 - 0.5, 40, 40);";

#[test]
fn grabcut_two_colour_grid_labels() {
    // Reference: synthetic ground truth + tool/refs/image/grabcut.py (SciPy maximum_flow
    // replica gives 0 pixels differing for 4- and 8-connectivity and RGB uint8).
    let mut e = run(SCENE);
    e.execute("BW = grabcut(A, L, ROI);").unwrap();
    assert_eq!(values(&mut e, "islogical(BW)"), [1.]);
    assert_eq!(values(&mut e, "size(BW)"), [40., 40.]);
    assert_eq!(values(&mut e, "isequal(BW, truth)"), [1.]);
    for conn in [4, 8] {
        let got = values(
            &mut e,
            &format!("isequal(grabcut(A, L, ROI, 'Connectivity', {conn}), truth)"),
        );
        assert_eq!(got, [1.], "Connectivity {conn}");
    }
    // RGB uint8: red square on blue (reference: 0 pixels differ).
    let got = values(
        &mut e,
        "isequal(grabcut(uint8(cat(3, 220 * truth, zeros(40), 200 - 170 * truth)), L, ROI), truth)",
    );
    assert_eq!(got, [1.]);
}

#[test]
fn grabcut_noisy_image_and_max_iterations() {
    // Reference: synthetic ground truth + tool/refs/image/grabcut.py (0 pixels differ
    // for 4/8-connectivity and MaximumIterations 1 and 5; requirement <= 2% = 32 px).
    let mut e = run(SCENE);
    e.execute(NOISE).unwrap();
    for conn in [4, 8] {
        let wrong = values(
            &mut e,
            &format!("nnz(grabcut(An, L, ROI, 'Connectivity', {conn}) ~= truth)"),
        );
        assert!(
            wrong[0] <= 32.,
            "Connectivity {conn}: {} pixels differ",
            wrong[0]
        );
    }
    let wrong_1 = values(
        &mut e,
        "nnz(grabcut(An, L, ROI, 'MaximumIterations', 1) ~= truth)",
    )[0];
    let wrong_5 = values(
        &mut e,
        "nnz(grabcut(An, L, ROI, 'MaximumIterations', 5) ~= truth)",
    )[0];
    assert!(
        wrong_1 <= 32.,
        "MaximumIterations 1: {wrong_1} pixels differ"
    );
    assert!(
        wrong_5 <= 32.,
        "MaximumIterations 5: {wrong_5} pixels differ"
    );
    assert!(
        wrong_5 <= wrong_1,
        "MaximumIterations 5 ({wrong_5}) worse than 1 ({wrong_1})"
    );
}

#[test]
fn grabcut_seeds_are_hard_constraints() {
    // Reference: tool/refs/image/grabcut.py (consistent seeds -> exact truth;
    // conflicting seeds F(10,10) in background block and B(26,26) in foreground
    // block force both seed labels while keeping the rest of the square, nnz = 256).
    let mut e = run(SCENE);
    e.execute(
        "F0 = false(40); F0(20, 20) = true; B0 = false(40); B0(10, 10) = true; \
         BW0 = grabcut(A, L, ROI, F0, B0);",
    )
    .unwrap();
    assert_eq!(values(&mut e, "isequal(BW0, truth)"), [1.]);

    e.execute(
        "F = false(40); F(10, 10) = true; B = false(40); B(26, 26) = true; \
         BW = grabcut(A, L, ROI, F, B);",
    )
    .unwrap();
    assert_eq!(values(&mut e, "all(BW(F))"), [1.]);
    assert_eq!(values(&mut e, "any(BW(B))"), [0.]);
    assert_eq!(values(&mut e, "nnz(BW)"), [256.]);
}

#[test]
fn grabcut_index_seeds_equal_mask_seeds() {
    // Reference: documented equivalence of mask-seed and linear-index-seed forms.
    let mut e = run(SCENE);
    e.execute(NOISE).unwrap();
    e.execute(
        "F = false(40); F(20, 20) = true; F(10, 10) = true; \
         B = false(40); B(26, 26) = true; B(30, 30) = true; \
         B1 = grabcut(An, L, ROI, F, B); \
         B2 = grabcut(An, L, ROI, find(F), find(B)); \
         B3 = grabcut(An, L, ROI, find(F)', find(B)'); \
         B4 = grabcut(An, L, ROI, F, B, 'Connectivity', 4, 'MaximumIterations', 3); \
         B5 = grabcut(An, L, ROI, find(F), find(B), 'Connectivity', 4, 'MaximumIterations', 3);",
    )
    .unwrap();
    assert_eq!(values(&mut e, "isequal(B1, B2)"), [1.]);
    assert_eq!(values(&mut e, "isequal(B1, B3)"), [1.]);
    assert_eq!(values(&mut e, "isequal(B4, B5)"), [1.]);
    // Empty seed mask / [] is allowed when only one seed side is supplied.
    assert_eq!(
        values(
            &mut e,
            "isequal(grabcut(A, L, ROI, F, false(40)), grabcut(A, L, ROI, find(F), []))"
        ),
        [1.]
    );
}

#[test]
fn grabcut_labels_outside_roi_always_false() {
    // Reference: documented ROI constraint + tool/refs/image/grabcut.py (bright
    // foreground-coloured distractor outside ROI stays false, 0 diff from truth).
    let mut e = run(SCENE);
    e.execute("Ad = A; Ad(1:8, 1:8) = 0.8; BW = grabcut(Ad, L, ROI);")
        .unwrap();
    assert_eq!(values(&mut e, "any(BW(~ROI))"), [0.]);
    assert_eq!(values(&mut e, "isequal(BW, truth)"), [1.]);
    // Straddling ROI also keeps every pixel outside ROI false.
    e.execute("ROI2 = false(40); ROI2(10:31, 10:31) = true; BW2 = grabcut(Ad, L, ROI2);")
        .unwrap();
    assert_eq!(values(&mut e, "any(BW2(~ROI2))"), [0.]);
}

#[test]
fn grabcut_volume() {
    // Reference: synthetic 8x8x8 volume with bright 4x4x4 cube + tool/refs/image/grabcut.py
    // (0 voxels differ for 6, 18, and 26 connectivity; outside ROI always false).
    let mut e = run(
        "V = 0.1 * ones(8, 8, 8); V(3:6, 3:6, 3:6) = 0.9; L3 = reshape(1:512, 8, 8, 8); \
         ROI3 = false(8, 8, 8); ROI3(2:7, 2:7, 2:7) = true;",
    );
    e.execute("BW = grabcut(V, L3, ROI3);").unwrap();
    assert_eq!(values(&mut e, "islogical(BW)"), [1.]);
    assert_eq!(values(&mut e, "size(BW)"), [8., 8., 8.]);
    assert_eq!(values(&mut e, "isequal(BW, V > 0.5)"), [1.]);
    assert_eq!(values(&mut e, "any(BW(~ROI3))"), [0.]);
    for conn in [6, 18, 26] {
        let got = values(
            &mut e,
            &format!("isequal(grabcut(V, L3, ROI3, 'Connectivity', {conn}), V > 0.5)"),
        );
        assert_eq!(got, [1.], "Connectivity {conn}");
    }
}

#[test]
fn grabcut_errors() {
    // Reference: documented error conditions for grabcut.
    let cases = [
        ("grabcut(A, L, false(10))", "ROI must be the same size as L"),
        ("grabcut(A, L, false(40))", "ROI must not be empty"),
        (
            "F = false(40); F(13, 13) = true; B = false(40); B(14, 14) = true; grabcut(A, L, ROI, F, B)",
            "foreground and background seeds overlap in label",
        ),
        (
            "grabcut(A, L + 0.5, ROI)",
            "L must contain nonnegative integer labels",
        ),
        (
            "grabcut(A, L(1:39, :), ROI)",
            "L must be the same size as the first 2 dimensions of A",
        ),
        (
            "grabcut(A, L, ROI, 'Connectivity', 6)",
            "Connectivity must be 4 or 8 for a 2-D image",
        ),
        (
            "grabcut(A, L, ROI, 'MaximumIterations', 0)",
            "MaximumIterations must be a positive integer scalar",
        ),
        (
            "grabcut(A, L, ROI, 'MaximumIterations', 2.5)",
            "MaximumIterations must be a positive integer scalar",
        ),
        (
            "grabcut(A, L, ROI, 'Bogus', 1)",
            "unknown parameter 'Bogus'",
        ),
        ("grabcut(A, L)", "expected grabcut(A, L, ROI)"),
        (
            "grabcut(A, L, ROI, false(10), false(40))",
            "the foreground mask must be the same size as L",
        ),
        (
            "grabcut(A, L, ROI, 1601, [])",
            "foreground seed indices must be integers from 1 to 1600",
        ),
    ];
    for (source, want) in cases {
        let got = error(&format!("{SCENE} {source}"));
        assert!(got.contains(want), "{source}: got {got:?}, want {want:?}");
    }
    // 3-D invalid connectivity error.
    let got3 = error(
        "V = ones(4, 4, 4); L3 = reshape(1:64, 4, 4, 4); R3 = true(4, 4, 4); \
         grabcut(V, L3, R3, 'Connectivity', 8)",
    );
    assert!(
        got3.contains("Connectivity must be 6, 18 or 26 for a volume"),
        "got {got3:?}"
    );
}
