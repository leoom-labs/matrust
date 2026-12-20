//! 3-D volume segmentation: `imsegkmeans3` and `superpixels3`.
//!
//! Reference sources (`tool/refs/image/volume_seg.py`, run with `tool/ref-python.sh`):
//! - `imsegkmeans3`: scikit-learn `KMeans(n_clusters=3, n_init=10, random_state=0)`
//!   on the synthetic 8x10x6 uint8 3-cluster volume gives sorted centers
//!   `[20.0, 120.0, 230.0]`, and on the 6x6x6x2 single 4-D volume gives sorted
//!   centers `[[10.0, 90.0], [50.0, 50.0], [90.0, 10.0]]`.
//! - `superpixels3`: scikit-image `segmentation.slic(channel_axis=None, start_label=1,
//!   enforce_connectivity=True)` on the 16x16x16 8-octant volume (`N=8`) yields
//!   8 labels for both `slic` and `slic_zero`; on the 16x16x16 sinusoidal stripe
//!   volume (`N=27`), increasing compactness monotonically lowers mean
//!   `surface_area^1.5 / volume` (37.50 -> 19.03 -> 14.96 at 0.1, 0.5, 1.0).
use matrust::Engine;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn run(source: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(source).unwrap();
    e
}

fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({expr});")).unwrap();
    e.variables["zz__"].data().to_vec()
}

fn close(actual: &[f64], expected: &[f64], tol: f64) {
    assert_eq!(actual.len(), expected.len(), "length mismatch");
    for (i, (&a, &b)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (a - b).abs() <= tol,
            "index {i}: actual={a}, expected={b}, tol={tol}"
        );
    }
}

/// Checks a column-major rows x cols x depth label volume:
/// labels are 1..count, all used, every label is one 6-connected component.
fn check_labels_3d(l: &[f64], rows: usize, cols: usize, depth: usize) -> usize {
    let plane = rows * cols;
    let n = plane * depth;
    assert_eq!(l.len(), n);
    let count = l.iter().copied().fold(0.0, f64::max) as usize;
    assert!(count >= 1, "must have at least 1 label");
    let mut sizes = vec![0usize; count + 1];
    for &v in l {
        assert!(
            v >= 1.0 && v.fract() == 0.0,
            "label {v} is not a positive integer"
        );
        sizes[v as usize] += 1;
    }
    assert!(
        sizes[1..].iter().all(|&s| s > 0),
        "labels 1..{count} not all used"
    );
    let mut seen = vec![false; n];
    let mut pieces = 0usize;
    for start in 0..n {
        if seen[start] {
            continue;
        }
        pieces += 1;
        seen[start] = true;
        let mut stack = vec![start];
        while let Some(p) = stack.pop() {
            let z = p / plane;
            let rem = p % plane;
            let c = rem / rows;
            let r = rem % rows;
            let nbrs = [
                (r > 0).then(|| p - 1),
                (r + 1 < rows).then(|| p + 1),
                (c > 0).then(|| p - rows),
                (c + 1 < cols).then(|| p + rows),
                (z > 0).then(|| p - plane),
                (z + 1 < depth).then(|| p + plane),
            ];
            for q in nbrs.into_iter().flatten() {
                if !seen[q] && l[q] == l[start] {
                    seen[q] = true;
                    stack.push(q);
                }
            }
        }
    }
    assert_eq!(pieces, count, "some label is not 6-connected");
    count
}

/// Mean surface_area^1.5 / volume over 3-D labels (6-connected faces).
/// Lower values correspond to more compact / regular supervoxels.
fn surface_volume_index(l: &[f64], rows: usize, cols: usize, depth: usize) -> f64 {
    let plane = rows * cols;
    let mut vol: HashMap<u64, f64> = HashMap::new();
    let mut surf: HashMap<u64, f64> = HashMap::new();
    for p in 0..l.len() {
        let z = p / plane;
        let rem = p % plane;
        let c = rem / rows;
        let r = rem % rows;
        let k = l[p] as u64;
        *vol.entry(k).or_default() += 1.0;
        let nbrs = [
            (r > 0).then(|| p - 1),
            (r + 1 < rows).then(|| p + 1),
            (c > 0).then(|| p - rows),
            (c + 1 < cols).then(|| p + rows),
            (z > 0).then(|| p - plane),
            (z + 1 < depth).then(|| p + plane),
        ];
        let exposed = nbrs
            .iter()
            .filter(|q| q.is_none_or(|q| l[q] != l[p]))
            .count();
        *surf.entry(k).or_default() += exposed as f64;
    }
    let total: f64 = vol.keys().map(|k| surf[k].powf(1.5) / vol[k]).sum();
    total / vol.len() as f64
}

fn straddling_3d(l: &[f64], region: &[f64]) -> usize {
    let mut first: HashMap<u64, f64> = HashMap::new();
    let mut bad: HashSet<u64> = HashSet::new();
    for (&v, &g) in l.iter().zip(region) {
        let e = first.entry(v as u64).or_insert(g);
        if *e != g {
            bad.insert(v as u64);
        }
    }
    bad.len()
}

#[test]
fn imsegkmeans3_three_cluster_volume_and_multichannel() {
    // Reference: tool/refs/image/volume_seg.py (scikit-learn KMeans)
    let mut e = run("V = zeros(8, 10, 6); \
         V(:, :, 1:2) = 20; V(:, :, 3:4) = 120; V(:, :, 5:6) = 230; \
         [rr, cc, zz] = ndgrid(0:7, 0:9, 0:5); \
         noise = mod(rr + 2*cc + 3*zz, 5) - 2; \
         V = uint8(V + noise); \
         rng(11); [L, C] = imsegkmeans3(V, 3);");
    assert_eq!(values(&mut e, "size(L)"), [8.0, 10.0, 6.0]);
    assert_eq!(values(&mut e, "size(C)"), [3.0, 1.0]);
    assert_eq!(
        values(&mut e, "[isa(L, 'uint8') isa(C, 'uint8')]"),
        [1.0, 1.0]
    );
    // Centers match scikit-learn KMeans: [20, 120, 230]
    assert_eq!(values(&mut e, "sort(C)'"), [20.0, 120.0, 230.0]);
    // Labels match ground-truth slabs up to permutation
    let l1 = values(&mut e, "L(:, :, 1:2)");
    let l2 = values(&mut e, "L(:, :, 3:4)");
    let l3 = values(&mut e, "L(:, :, 5:6)");
    assert!(l1.iter().all(|&x| x == l1[0]));
    assert!(l2.iter().all(|&x| x == l2[0]));
    assert!(l3.iter().all(|&x| x == l3[0]));
    let distinct: HashSet<u64> = [l1[0] as u64, l2[0] as u64, l3[0] as u64]
        .into_iter()
        .collect();
    assert_eq!(distinct.len(), 3);

    // 4-D multichannel 6x6x6x2 single volume (sklearn KMeans centers: [10,90], [50,50], [90,10])
    e.execute(
        "V4 = zeros(6, 6, 6, 2); \
         V4(:, :, 1:2, 1) = 10; V4(:, :, 1:2, 2) = 90; \
         V4(:, :, 3:4, 1) = 50; V4(:, :, 3:4, 2) = 50; \
         V4(:, :, 5:6, 1) = 90; V4(:, :, 5:6, 2) = 10; \
         V4 = single(V4); \
         rng(5); [L4, C4] = imsegkmeans3(V4, 3, 'NumAttempts', 5, 'MaxIterations', 50, 'Threshold', 1e-5);",
    )
    .unwrap();
    assert_eq!(values(&mut e, "size(L4)"), [6.0, 6.0, 6.0]);
    assert_eq!(values(&mut e, "size(C4)"), [3.0, 2.0]);
    assert_eq!(
        values(&mut e, "[isa(L4, 'uint8') isa(C4, 'single')]"),
        [1.0, 1.0]
    );
    e.execute("[~, ord] = sort(C4(:, 1)); C4s = C4(ord, :);")
        .unwrap();
    close(
        &values(&mut e, "C4s"),
        &[10.0, 50.0, 90.0, 90.0, 50.0, 10.0],
        1e-4,
    );
}

#[test]
fn imsegkmeans3_classes_options_and_determinism() {
    let mut e = run(
        "V = uint8(cat(3, 15*ones(4,4,2), 115*ones(4,4,2), 215*ones(4,4,2))); \
         rng(42); [L1, C1] = imsegkmeans3(V, 3); \
         rng(42); [L2, C2] = imsegkmeans3(V, 3); \
         rng(42); Lonly = imsegkmeans3(V, 3);",
    );
    assert_eq!(
        values(
            &mut e,
            "[isequal(L1, L2) isequal(C1, C2) isequal(L1, Lonly)]"
        ),
        [1.0, 1.0, 1.0]
    );

    // int8, int16, uint16, single with NormalizeInput=false
    e.execute(
        "[Li8, Ci8] = imsegkmeans3(int8(cat(3, -50*ones(3,3,2), 50*ones(3,3,2))), 2, 'NormalizeInput', false); \
         [Li16, Ci16] = imsegkmeans3(int16(cat(3, -1000*ones(3,3,2), 1000*ones(3,3,2))), 2); \
         [Lu16, Cu16] = imsegkmeans3(uint16(cat(3, 100*ones(3,3,2), 50000*ones(3,3,2))), 2);",
    )
    .unwrap();
    assert_eq!(
        values(
            &mut e,
            "[isa(Ci8, 'int8') isa(Ci16, 'int16') isa(Cu16, 'uint16')]"
        ),
        [1.0, 1.0, 1.0]
    );
    assert_eq!(values(&mut e, "sort(Ci8)'"), [-50.0, 50.0]);
    assert_eq!(values(&mut e, "sort(Ci16)'"), [-1000.0, 1000.0]);
    assert_eq!(values(&mut e, "sort(Cu16)'"), [100.0, 50000.0]);

    // k > 255 promotes label output class to uint16
    e.execute(
        "Vbig = single(reshape(1:300, 10, 10, 3)); \
         rng(1); [Lbig, Cbig] = imsegkmeans3(Vbig, 256, 'NumAttempts', 1, 'MaxIterations', 5);",
    )
    .unwrap();
    assert_eq!(
        values(&mut e, "[isa(Lbig, 'uint16') isa(Cbig, 'single')]"),
        [1.0, 1.0]
    );
    assert_eq!(values(&mut e, "size(Lbig)"), [10.0, 10.0, 3.0]);
    assert_eq!(values(&mut e, "size(Cbig)"), [256.0, 1.0]);

    // 256x256x21 k=3 (4.1M voxels*k > 2M) succeeds without artificial voxel*k cap
    e.execute(
        "Vmri = uint8(cat(3, 20*ones(256,256,7), 120*ones(256,256,7), 220*ones(256,256,7))); \
         rng(1); [Lmri, Cmri] = imsegkmeans3(Vmri, 3);",
    )
    .unwrap();
    assert_eq!(values(&mut e, "size(Lmri)"), [256.0, 256.0, 21.0]);
    assert_eq!(values(&mut e, "sort(Cmri)'"), [20.0, 120.0, 220.0]);
}

#[test]
fn superpixels3_octants_connectivity_and_skimage_reference() {
    // Reference: tool/refs/image/volume_seg.py (skimage slic(channel_axis=None): 8 labels)
    let mut e = run("[rr, cc, zz] = ndgrid(0:15, 0:15, 0:15); \
         oct = (rr >= 8) * 4 + (cc >= 8) * 2 + (zz >= 8) + 1; \
         vals = [0.05 0.2 0.35 0.5 0.65 0.8 0.9 1.0]; \
         A = vals(oct); \
         [L0, N0] = superpixels3(A, 8); \
         [Ls, Ns] = superpixels3(A, 8, 'Method', 'slic', 'Compactness', 0.05, 'NumIterations', 10); \
         Lonly = superpixels3(A, 8);");
    assert_eq!(values(&mut e, "size(L0)"), [16.0, 16.0, 16.0]);
    assert_eq!(values(&mut e, "isa(L0, 'double')"), [1.0]);
    assert_eq!(values(&mut e, "isequal(L0, Lonly)"), [1.0]);

    let l0 = values(&mut e, "L0");
    let ls = values(&mut e, "Ls");
    let oct = values(&mut e, "oct");
    let n0 = values(&mut e, "N0")[0] as usize;
    let ns = values(&mut e, "Ns")[0] as usize;

    assert_eq!(check_labels_3d(&l0, 16, 16, 16), n0);
    assert_eq!(check_labels_3d(&ls, 16, 16, 16), ns);
    // Label count matches skimage reference (8) within doc tolerance
    assert_eq!(n0, 8);
    assert_eq!(ns, 8);
    assert_eq!(straddling_3d(&l0, &oct), 0);
    assert_eq!(straddling_3d(&ls, &oct), 0);
}

#[test]
fn superpixels3_compactness_monotonic_and_classes() {
    // Reference: tool/refs/image/volume_seg.py, scikit-image 0.26.0 slic with
    // enforce_connectivity=True and min_size_factor=0.5 gives 22, 27, 27 labels
    // on this exact stripe volume at compactness 0.1, 0.5, 1.0 (mean S^1.5/V:
    // 37.50 -> 19.03 -> 14.96). Allow 27 +/- 9 labels for different seed
    // placement; increasing compactness monotonically decreases mean S^1.5 / V.
    let mut e = run("[rr, cc, zz] = ndgrid(0:15, 0:15, 0:15); \
         A = 0.5 + 0.4 * sin(0.6 * rr + 0.3 * cc) .* cos(0.5 * zz); \
         [L1, N1] = superpixels3(A, 27, 'Method', 'slic', 'Compactness', 0.1); \
         [L2, N2] = superpixels3(A, 27, 'Method', 'slic', 'Compactness', 0.5); \
         [L3, N3] = superpixels3(A, 27, 'Method', 'slic', 'Compactness', 1.0);");
    let l1 = values(&mut e, "L1");
    let l2 = values(&mut e, "L2");
    let l3 = values(&mut e, "L3");
    let n1 = values(&mut e, "N1")[0] as usize;
    let n2 = values(&mut e, "N2")[0] as usize;
    let n3 = values(&mut e, "N3")[0] as usize;
    assert_eq!(check_labels_3d(&l1, 16, 16, 16), n1);
    assert_eq!(check_labels_3d(&l2, 16, 16, 16), n2);
    assert_eq!(check_labels_3d(&l3, 16, 16, 16), n3);
    assert!((18..=36).contains(&n1), "unexpected N1={n1}");
    assert!((18..=36).contains(&n2), "unexpected N2={n2}");
    assert!((18..=36).contains(&n3), "unexpected N3={n3}");

    // The reference minimum is floor(0.5 * 16^3 / 27) = 75 voxels on this
    // 27-seed grid. Merging two small pieces must retain their outer neighbours
    // so the aggregate cannot remain stranded below this minimum.
    for (l, n) in [(&l1, n1), (&l2, n2), (&l3, n3)] {
        let mut sizes = vec![0usize; n];
        for &v in l {
            sizes[v as usize - 1] += 1;
        }
        assert!(sizes.iter().all(|&s| s >= 75), "small fragments: {sizes:?}");
    }

    let idx1 = surface_volume_index(&l1, 16, 16, 16);
    let idx2 = surface_volume_index(&l2, 16, 16, 16);
    let idx3 = surface_volume_index(&l3, 16, 16, 16);
    assert!(
        idx1 > idx2 && idx2 > idx3,
        "expected monotonic compactness effect: idx1={idx1:.4}, idx2={idx2:.4}, idx3={idx3:.4}"
    );

    // Integer and logical classes all produce valid 6-connected double labels
    for expr in [
        "superpixels3(uint8(A * 255), 8)",
        "superpixels3(uint16(A * 65535), 8)",
        "superpixels3(int16((A - 0.5) * 60000), 8)",
        "superpixels3(single(A), 8)",
        "superpixels3(A > 0.5, 8)",
    ] {
        e.execute(&format!("Lc = {expr};")).unwrap();
        let lc = values(&mut e, "Lc");
        assert_eq!(values(&mut e, "isa(Lc, 'double')"), [1.0], "{expr}");
        let cnt = check_labels_3d(&lc, 16, 16, 16);
        assert!((4..=12).contains(&cnt), "{expr}: cnt={cnt}");
    }

    // Thin volume redistributes seeds instead of over-segmenting
    e.execute("[Lthin, Nthin] = superpixels3(zeros(64, 64, 2), 16);")
        .unwrap();
    let nthin = values(&mut e, "Nthin")[0] as usize;
    assert!((12..=20).contains(&nthin), "unexpected Nthin={nthin}");
}

#[test]
fn superpixels3_floating_dynamic_range() {
    // Reference: the public superpixels3 dynamic-range contract and the
    // scikit-image rescaling checks in tool/refs/image/volume_seg.py.
    // Quantize to binary fractions so scaling and shifting are exact in both
    // single and double, avoiding rounding changes in tied seed gradients.
    let mut e = run("[rr, cc, zz] = ndgrid(0:15, 0:15, 0:15); \
         A = 0.5 + 0.4 * sin(0.6 * rr + 0.3 * cc) .* cos(0.5 * zz); \
         A = round(256*A)/256;");
    for class in ["double", "single"] {
        for method in ["slic", "slic0"] {
            e.execute(&format!(
                "[Lbase, Nbase] = superpixels3({class}(A), 27, 'Method', '{method}', 'Compactness', 0.1); \
                 [Lscaled, Nscaled] = superpixels3({class}(10*A), 27, 'Method', '{method}', 'Compactness', 0.1); \
                 Lshifted = superpixels3({class}(7+10*A), 27, 'Method', '{method}', 'Compactness', 0.1);"
            ))
            .unwrap();
            assert_eq!(
                values(
                    &mut e,
                    "[isequal(Lbase,Lscaled) Nbase==Nscaled isequal(Lbase,Lshifted)]"
                ),
                [1., 1., 1.],
                "{class}, {method}"
            );
        }
    }
    // Constant inputs have zero dynamic range; opposite finite extremes can
    // have an overflowing range. Both must still yield finite features.
    e.execute(
        "Lzero = superpixels3(zeros(8,8,8), 8); \
         Lconstant = superpixels3(-7*ones(8,8,8), 8); \
         B = cat(3, -ones(8,8,4), ones(8,8,4)); \
         Lunit = superpixels3(B, 8); \
         Lhuge = superpixels3(1.7e308*B, 8); \
         Ltiny = superpixels3(1e-300*B, 8);",
    )
    .unwrap();
    assert_eq!(
        values(
            &mut e,
            "[isequal(Lzero,Lconstant) isequal(Lunit,Lhuge) isequal(Lunit,Ltiny)]"
        ),
        [1., 1., 1.]
    );
}

#[test]
fn volume_seg_cancellation() {
    // Use an input that runs well over 100 ms uncancelled (48^3 = 110,592 voxels, 60 iters).
    let mut e = run("[rr, cc, zz] = ndgrid(1:48, 1:48, 1:48); \
         A = 0.5 + 0.4 * sin(0.3 * rr) .* cos(0.25 * cc) .* sin(0.2 * zz);");
    let cancel = e.cancellation();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        cancel.store(true, Ordering::Relaxed);
    });
    let begin = Instant::now();
    let err = e
        .execute("L = superpixels3(A, 64, 'NumIterations', 60);")
        .unwrap_err();
    timer.join().unwrap();
    assert!(err.to_string().contains("cancelled"), "{err}");
    assert!(begin.elapsed() < Duration::from_secs(5));
    e.cancellation().store(false, Ordering::Relaxed);
    // Engine remains usable after cancel reset.
    e.execute("L = superpixels3(ones(4, 4, 4), 2);").unwrap();

    // Regression: 256^3 seeds spend several seconds in gradient perturbation
    // without polling, before the first clustering iteration can check cancel.
    e.limits_set(matrust::engine::Limits::local());
    e.execute("Aseed = zeros(256,256,256); Lseed = 42;")
        .unwrap();
    let cancel = e.cancellation();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(750));
        let cancelled_at = Instant::now();
        cancel.store(true, Ordering::Relaxed);
        cancelled_at
    });
    let err = e
        .execute("Lseed = superpixels3(Aseed, numel(Aseed), 'NumIterations', 1);")
        .unwrap_err();
    let finished_at = Instant::now();
    let cancelled_at = timer.join().unwrap();
    let latency = finished_at.duration_since(cancelled_at);
    assert!(err.contains("cancelled"), "{err}");
    assert!(
        latency < Duration::from_secs(2),
        "seed cancellation: {latency:?}"
    );
    eprintln!("256^3 seed cancellation latency: {latency:?}");
    e.cancellation().store(false, Ordering::Relaxed);
    assert_eq!(values(&mut e, "Lseed"), [42.]);
    e.execute("L = superpixels3(ones(4,4,4), 2);").unwrap();
}

#[test]
fn volume_seg_errors_and_help_examples() {
    let cases = [
        ("imsegkmeans3(uint8(ones(4,4,4)))", "not enough input"),
        (
            "[a,b,c] = imsegkmeans3(uint8(ones(4,4,4)), 2)",
            "too many output",
        ),
        ("imsegkmeans3(ones(4,4,4), 2)", "im2single"),
        ("imsegkmeans3(uint8(ones(4,4)), 2)", "3-D"),
        ("imsegkmeans3(uint8(ones(2,2,2,2,2)), 2)", "3-D"),
        (
            "imsegkmeans3(single(cat(3, ones(2,2), [1 NaN; 2 3])), 2)",
            "finite",
        ),
        ("imsegkmeans3(uint8(ones(2,2,2)), 9)", "exceed"),
        ("imsegkmeans3(uint8(ones(2,2,2)), 0)", "positive integer"),
        (
            "imsegkmeans3(uint8(ones(2,2,2)), 2, 'Threshold', 0)",
            "Threshold",
        ),
        (
            "imsegkmeans3(uint8(ones(2,2,2)), 2, 'NormalizeInput', 2)",
            "NormalizeInput",
        ),
        (
            "imsegkmeans3(uint8(ones(2,2,2)), 2, 'BadOpt', 1)",
            "unknown option",
        ),
        (
            "imsegkmeans3(uint8(ones(2,2,2)), 2, 'NumAttempts')",
            "pairs",
        ),
        ("superpixels3(ones(4,4,4))", "not enough input"),
        ("[a,b,c] = superpixels3(ones(4,4,4), 2)", "too many output"),
        ("superpixels3(ones(4,4), 2)", "3-D"),
        ("superpixels3(ones(4,4,4,2), 2)", "3-D"),
        (
            "superpixels3(cat(3, ones(2,2), [1 Inf; 2 3]), 2)",
            "NaN or Inf",
        ),
        ("superpixels3(ones(2,2,2), 9)", "exceed"),
        ("superpixels3(ones(2,2,2), 0)", "positive integer"),
        (
            "superpixels3(ones(4,4,4), 2, 'Compactness', -1)",
            "Compactness",
        ),
        ("superpixels3(ones(4,4,4), 2, 'Method', 'other')", "Method"),
        (
            "superpixels3(ones(4,4,4), 2, 'NumIterations', 0)",
            "NumIterations",
        ),
        (
            "superpixels3(ones(4,4,4), 2, 'MaxIterations', 5)",
            "unknown option",
        ),
        ("superpixels3(ones(4,4,4), 2, 'Compactness')", "pairs"),
    ];
    for (src, needle) in cases {
        let err = Engine::default()
            .execute(src)
            .expect_err(&format!("expected error for: {src}"))
            .to_string();
        assert!(
            err.to_ascii_lowercase()
                .contains(&needle.to_ascii_lowercase()),
            "{src}: expected '{needle}' in '{err}'"
        );
    }

    for name in ["imsegkmeans3", "superpixels3"] {
        assert!(matrust::session::FUNCTIONS.contains(&name), "{name}");
        let mut e = Engine::default();
        let help = e
            .execute(&format!("help {name}"))
            .unwrap()
            .output
            .join("\n");
        assert!(help.contains("Syntax:"), "{name}");
        for example in help.lines().filter_map(|s| s.strip_prefix("Example: ")) {
            e.execute(example)
                .unwrap_or_else(|err| panic!("{name}: {example}: {err}"));
        }
    }
}
