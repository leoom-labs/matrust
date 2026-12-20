//! `lazysnapping` and its s-t min-cut solver.
//!
//! Reference sources (tool/refs/image/lazysnapping.py):
//! - Max-flow: SciPy `scipy.sparse.csgraph.maximum_flow` (edmonds_karp and dinic)
//!   flow value, and the residual-reachable source side, on three graphs; graph 1
//!   is Cormen et al., "Introduction to Algorithms" 3rd ed., fig. 26.6 (flow 23).
//! - lazysnapping: synthetic images with a known foreground (a 16x16 square in a
//!   40x40 image, a 4x4x4 cube in an 8x8x8 volume).  The same energy solved with
//!   SciPy maximum_flow in the script reproduces the known foreground exactly
//!   (0 pixels differ) for every case here, and gives the forced-seed answer.
use matrust::Engine;
use matrust::graphcut_st_min_cut;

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

/// Two-colour 40x40 image, 10x10 grid of 4x4 label blocks, seeds, known truth.
const SCENE: &str = "A = 0.2 * ones(40); A(13:28, 13:28) = 0.8; \
    [c, r] = meshgrid(1:40); L = floor((r - 1) / 4) + 10 * floor((c - 1) / 4) + 1; \
    F = false(40); F(20, 20) = true; B = false(40); B(2, 2) = true; B(39, 39) = true; \
    truth = A > 0.5;";

/// The noisy version of the scene (deterministic noise in [-0.15, 0.15]).
const NOISE: &str = "An = A + 0.3 * reshape(mod((0:1599) * 7919, 101) / 100 - 0.5, 40, 40);";

fn side(bits: &[u8]) -> Vec<bool> {
    bits.iter().map(|&b| b == 1).collect()
}

#[test]
fn max_flow_matches_scipy_on_three_graphs() {
    // SciPy maximum_flow: clrs flow 23 side [1 1 0 1]; grid flow 7 side
    // [1 0 0 0 0 0]; mixed flow 22 side [0 0 0 1 0 0 0 0].
    let (s, f) = graphcut_st_min_cut(
        &[16., 13., 0., 0.],
        &[0., 0., 20., 4.],
        &[
            (0, 2, 12., 0.),
            (1, 0, 4., 0.),
            (1, 3, 14., 0.),
            (2, 1, 9., 0.),
            (3, 2, 7., 0.),
        ],
    )
    .unwrap();
    assert_eq!((s, f), (side(&[1, 1, 0, 1]), 23.));

    let (s, f) = graphcut_st_min_cut(
        &[5., 3., 0., 0., 1., 0.],
        &[0., 0., 2., 4., 0., 6.],
        &[
            (0, 1, 2., 2.),
            (1, 2, 3., 3.),
            (3, 4, 2., 2.),
            (4, 5, 1., 1.),
            (0, 3, 1., 1.),
            (1, 4, 4., 4.),
            (2, 5, 2., 2.),
        ],
    )
    .unwrap();
    assert_eq!((s, f), (side(&[1, 0, 0, 0, 0, 0]), 7.));

    let (s, f) = graphcut_st_min_cut(
        &[9., 0., 6., 8., 0., 2., 0., 1.],
        &[0., 4., 3., 0., 6., 0., 9., 5.],
        &[
            (0, 1, 3., 1.),
            (1, 2, 2., 2.),
            (2, 3, 5., 0.),
            (3, 4, 4., 2.),
            (4, 5, 1., 1.),
            (5, 6, 6., 3.),
            (6, 7, 2., 2.),
            (7, 0, 1., 4.),
            (0, 4, 2., 0.),
            (2, 6, 3., 3.),
            (1, 5, 0., 2.),
        ],
    )
    .unwrap();
    assert_eq!((s, f), (side(&[0, 0, 0, 1, 0, 0, 0, 0]), 22.));

    // Bad input is an error, not a panic.
    assert!(graphcut_st_min_cut(&[1.], &[-1.], &[]).is_err());
    assert!(graphcut_st_min_cut(&[1.], &[1.], &[(0, 3, 1., 1.)]).is_err());
}

#[test]
fn lazysnapping_two_colour_grid_labels() {
    // Known foreground (the square); SciPy replica: 0 pixels differ.
    let mut e = run(SCENE);
    e.execute("BW = lazysnapping(A, L, F, B);").unwrap();
    assert_eq!(values(&mut e, "islogical(BW)"), [1.]);
    assert_eq!(values(&mut e, "size(BW)"), [40., 40.]);
    assert_eq!(values(&mut e, "isequal(BW, truth)"), [1.]);
    // 4- and 8-connectivity both run and give the square.
    for conn in [4, 8] {
        let got = values(
            &mut e,
            &format!("isequal(lazysnapping(A, L, F, B, 'Connectivity', {conn}), truth)"),
        );
        assert_eq!(got, [1.], "Connectivity {conn}");
    }
    // RGB uint8: red square on blue (SciPy replica: 0 pixels differ).
    let got = values(
        &mut e,
        "isequal(lazysnapping(uint8(cat(3, 220 * truth, zeros(40), 200 - 170 * truth)), L, F, B), truth)",
    );
    assert_eq!(got, [1.]);
}

#[test]
fn lazysnapping_noisy_image_within_two_percent() {
    // Known foreground; SciPy replica: 0 pixels differ for both connectivities.
    let mut e = run(SCENE);
    e.execute(NOISE).unwrap();
    for conn in [4, 8] {
        let wrong = values(
            &mut e,
            &format!("nnz(lazysnapping(An, L, F, B, 'Connectivity', {conn}) ~= truth)"),
        );
        assert!(
            wrong[0] <= 32.,
            "Connectivity {conn}: {} pixels differ",
            wrong[0]
        );
    }
    // A small scale factor keeps the result; it is a documented name-value.
    let wrong = values(
        &mut e,
        "nnz(lazysnapping(An, L, F, B, 'EdgeWeightScaleFactor', 5) ~= truth)",
    );
    assert!(wrong[0] <= 32., "{} pixels differ", wrong[0]);
}

#[test]
fn lazysnapping_seeds_are_hard_constraints() {
    // A foreground seed on a background-coloured block and a background seed
    // inside the square: both colour models then hold both colours, data terms
    // tie, and the cheapest cut isolates the three background-seed blocks
    // (SciPy replica): 1600 - 3 * 16 = 1552 foreground pixels.
    let mut e = run(SCENE);
    e.execute(
        "F(5, 35) = true; B(25, 25) = true; BW = lazysnapping(A, L, F, B); \
         want = true(40); want(1:4, 1:4) = false; want(37:40, 37:40) = false; \
         want(25:28, 25:28) = false;",
    )
    .unwrap();
    assert_eq!(values(&mut e, "all(BW(F))"), [1.]);
    assert_eq!(values(&mut e, "any(BW(B))"), [0.]);
    assert_eq!(values(&mut e, "nnz(BW)"), [1552.]);
    assert_eq!(values(&mut e, "isequal(BW, want)"), [1.]);
}

#[test]
fn lazysnapping_index_seeds_equal_mask_seeds() {
    let mut e = run(SCENE);
    e.execute(NOISE).unwrap();
    e.execute(
        "B1 = lazysnapping(An, L, F, B); B2 = lazysnapping(An, L, find(F), find(B)); \
         B3 = lazysnapping(An, L, double(F), double(B));",
    )
    .unwrap();
    assert_eq!(values(&mut e, "isequal(B1, B2)"), [1.]);
    assert_eq!(values(&mut e, "isequal(B1, B3)"), [1.]);
    // Row-vector indices work too.
    assert_eq!(
        values(
            &mut e,
            "isequal(lazysnapping(An, L, find(F)', find(B)'), B1)"
        ),
        [1.]
    );
}

#[test]
fn lazysnapping_volume() {
    // 8x8x8 volume, bright 4x4x4 cube, one label per voxel; known cube
    // (SciPy replica: 0 voxels differ for 26 and 6).
    let mut e = run(
        "V = 0.1 * ones(8, 8, 8); V(3:6, 3:6, 3:6) = 0.9; L3 = reshape(1:512, 8, 8, 8); \
         F3 = false(8, 8, 8); F3(4, 4, 4) = true; B3 = false(8, 8, 8); B3(1, 1, 1) = true;",
    );
    e.execute("BW = lazysnapping(V, L3, F3, B3);").unwrap();
    assert_eq!(values(&mut e, "size(BW)"), [8., 8., 8.]);
    assert_eq!(values(&mut e, "isequal(BW, V > 0.5)"), [1.]);
    for conn in [6, 18, 26] {
        let got = values(
            &mut e,
            &format!("isequal(lazysnapping(V, L3, F3, B3, 'Connectivity', {conn}), V > 0.5)"),
        );
        assert_eq!(got, [1.], "Connectivity {conn}");
    }
}

#[test]
fn lazysnapping_errors() {
    let cases = [
        (
            "F(1, 1) = true; lazysnapping(A, L, F, B)",
            "foreground and background seeds overlap in label 1",
        ),
        (
            "lazysnapping(A, L, false(40), B)",
            "no foreground seeds given",
        ),
        ("lazysnapping(A, L, F, [])", "no background seeds given"),
        (
            "lazysnapping(A, L(1:39, :), F, B)",
            "L must be the same size as the first 2 dimensions of A",
        ),
        (
            "lazysnapping(A, L + 0.5, F, B)",
            "L must contain nonnegative integer labels",
        ),
        (
            "lazysnapping(A, L, false(10), B)",
            "the foreground mask must be the same size as L",
        ),
        (
            "lazysnapping(A, L, F, 1601)",
            "background seed indices must be integers from 1 to 1600",
        ),
        (
            "lazysnapping(A, L, F, B, 'Connectivity', 6)",
            "Connectivity must be 4 or 8 for a 2-D image",
        ),
        (
            "lazysnapping(A, L, F, B, 'EdgeWeightScaleFactor', 0)",
            "EdgeWeightScaleFactor must be a positive finite scalar",
        ),
        (
            "lazysnapping(A, L, F, B, 'Bogus', 1)",
            "unknown parameter 'Bogus'",
        ),
        (
            "lazysnapping(A, L, F)",
            "expected lazysnapping(A, L, foremask, backmask)",
        ),
    ];
    for (source, want) in cases {
        let got = error(&format!("{SCENE} {source}"));
        assert!(got.contains(want), "{source}: got {got:?}, want {want:?}");
    }
}
