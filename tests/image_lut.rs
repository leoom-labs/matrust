//! `makelut`, `bwlookup`, `applylut`, `bwhitmiss`, `bwpack`, `bwunpack`.
//!
//! Reference sources:
//! - tool/refs/image/lut_refs.m (Octave image package 2.20.1). Octave's bit
//!   order inside makelut/applylut differs from the documented one, so the
//!   neighbourhood values come from Octave's makelut composed with its applylut
//!   for fun(x) = 2.^(0:n^2-1) * x(:): that is the documented column-major index
//!   of each pixel's block whatever order the pair uses internally.
//! - tool/refs/image/lut_hitmiss.py (SciPy `ndimage.binary_hit_or_miss`).
//!   Border mapping: SciPy treats outside pixels as 0 in both erosions; the
//!   documented bwhitmiss = imerode(BW,SE1) & imerode(~BW,SE2) (and Octave) never
//!   lets an outside pixel rule a match out. The two agree where the 3x3 elements
//!   stay inside the image (rows 2..5, cols 2..6), which is what SciPy checks.
//! - Hand-derived tables (popcount, bit layout of bwpack).
use matrust::Engine;

const BW: &str = "BW = logical([1 0 1 1 0 0 1; 0 1 1 0 1 0 0; 1 1 0 0 1 1 0; \
                  0 0 1 1 1 0 1; 1 0 0 1 0 1 1; 0 1 1 0 0 1 0]);";

fn values(e: &mut Engine, expression: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({expression});")).unwrap();
    e.variables["zz__"].data().to_vec()
}

fn text(e: &mut Engine, expression: &str) -> String {
    e.execute(&format!("zz__ = double({expression});")).unwrap();
    e.variables["zz__"]
        .data()
        .iter()
        .map(|&c| char::from_u32(c as u32).unwrap())
        .collect()
}

fn run(source: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(source).unwrap();
    e
}

fn error(source: &str) -> String {
    Engine::default().execute(source).unwrap_err().to_string()
}

/// Row-major literal rows -> column-major vector.
fn col_major(rows: &[&[f64]]) -> Vec<f64> {
    let (m, n) = (rows.len(), rows[0].len());
    (0..n)
        .flat_map(|c| (0..m).map(move |r| (r, c)))
        .map(|(r, c)| rows[r][c])
        .collect()
}

#[test]
fn makelut_sum_tables_follow_the_popcount_formula() {
    let mut e = run("l2 = makelut(@(x) sum(x(:)), 2); l3 = makelut(@(x) sum(x(:)), 3);");
    assert_eq!(text(&mut e, "class(l2)"), "double");
    assert_eq!(values(&mut e, "size(l2)"), [16., 1.]);
    assert_eq!(values(&mut e, "size(l3)"), [512., 1.]);
    let l2 = values(&mut e, "l2");
    let l3 = values(&mut e, "l3");
    for (k, v) in l2.iter().enumerate() {
        assert_eq!(
            *v,
            f64::from((k as u32).count_ones()),
            "n=2 entry {}",
            k + 1
        );
    }
    for (k, v) in l3.iter().enumerate() {
        assert_eq!(
            *v,
            f64::from((k as u32).count_ones()),
            "n=3 entry {}",
            k + 1
        );
    }
    // Octave makelut(@(x) sum(x(:)), 2) prints the same 16 values.
    assert_eq!(
        l2,
        [
            0., 1., 1., 2., 1., 2., 2., 3., 1., 2., 2., 3., 2., 3., 3., 4.
        ]
    );
}

#[test]
fn makelut_block_bits_are_column_major_from_the_least_significant() {
    // Documented weights: element i (column-major) has weight 2^(i-1).
    let mut e = run(
        "a = makelut(@(x) 2.^(0:3) * x(:), 2); b = makelut(@(x) 2.^(0:8) * x(:), 3); \
         c = makelut(@(x) x(2,1), 2); d = makelut(@(x) x(1,2), 3);",
    );
    let idx16: Vec<f64> = (0..16).map(f64::from).collect();
    let idx512: Vec<f64> = (0..512).map(f64::from).collect();
    assert_eq!(values(&mut e, "a"), idx16);
    assert_eq!(values(&mut e, "b"), idx512);
    // x(2,1) is element 2 -> bit 1; x(1,2) of a 3x3 is element 4 -> bit 3.
    let c: Vec<f64> = (0..16).map(|k| f64::from((k >> 1) & 1)).collect();
    let d: Vec<f64> = (0..512).map(|k| f64::from((k >> 3) & 1)).collect();
    assert_eq!(values(&mut e, "c"), c);
    assert_eq!(values(&mut e, "d"), d);
    // The block passed to fun is a logical n-by-n array.
    assert_eq!(
        values(
            &mut e,
            "makelut(@(x) islogical(x) && isequal(size(x), [3 3]), 3)"
        ),
        vec![1.; 512]
    );
}

#[test]
fn makelut_passes_extra_arguments_to_fun() {
    let mut e = run("l = makelut(@(x, a, b) a * sum(x(:)) + b, 2, 10, 1);");
    let expect: Vec<f64> = (0u32..16)
        .map(|k| 10. * f64::from(k.count_ones()) + 1.)
        .collect();
    assert_eq!(values(&mut e, "l"), expect);
    let mut e = run("l = makelut(@(x, t) sum(x(:)) >= t, 3, 5);");
    let expect: Vec<f64> = (0u32..512)
        .map(|k| f64::from(u8::from(k.count_ones() >= 5)))
        .collect();
    assert_eq!(values(&mut e, "l"), expect);
}

#[test]
fn bwlookup_2x2_and_3x3_indices_match_octave() {
    let mut e = run(&format!(
        "{BW} A2 = bwlookup(BW, (0:15)'); A3 = bwlookup(BW, (0:511)'); N3 = bwlookup(2 * double(BW), (0:511)');"
    ));
    // tool/refs/image/lut_refs.m "2x2 documented index": the pixel with its
    // right/down neighbours; last row and column see zeros outside.
    let a2 = col_major(&[
        &[9., 14., 7., 9., 2., 4., 1.],
        &[14., 7., 1., 12., 11., 2., 0.],
        &[5., 9., 10., 14., 7., 9., 2.],
        &[2., 4., 13., 7., 9., 14., 3.],
        &[9., 10., 6., 1., 12., 7., 1.],
        &[4., 5., 1., 0., 4., 1., 0.],
    ]);
    // "3x3 documented index"
    let a3 = col_major(&[
        &[272., 418., 180., 278., 34., 132., 16.],
        &[424., 245., 94., 395., 305., 102., 12.],
        &[208., 346., 299., 485., 188., 279., 34.],
        &[104., 141., 401., 242., 350., 427., 53.],
        &[272., 354., 236., 93., 395., 241., 30.],
        &[136., 145., 82., 10., 193., 88., 11.],
    ]);
    assert_eq!(values(&mut e, "size(A2)"), [6., 7.]);
    assert_eq!(values(&mut e, "A2"), a2);
    assert_eq!(values(&mut e, "A3"), a3);
    assert_eq!(values(&mut e, "N3"), a3, "numeric BW: nonzero = 1");
    assert_eq!(text(&mut e, "class(A3)"), "double");
    // Hand check of A3(1,1): centre (bit 4) and (2,2) (bit 8) are on -> 16 + 256.
    assert_eq!(a3[0], 272.);
}

#[test]
fn bwlookup_output_class_follows_lut() {
    let mut e = run(&format!(
        "{BW} L = makelut(@(x) x(2,2) && sum(x(:)) >= 4, 3); \
         B = bwlookup(BW, logical(L)); U = bwlookup(BW, uint8(0:15)'); S = bwlookup(BW, single(0:511)');"
    ));
    // Octave "3x3 majority" (makelut + applylut composition).
    let majority = col_major(&[
        &[0., 0., 1., 1., 0., 0., 0.],
        &[0., 1., 1., 0., 1., 0., 0.],
        &[0., 1., 0., 0., 1., 1., 0.],
        &[0., 0., 1., 1., 1., 0., 1.],
        &[0., 0., 0., 1., 0., 1., 1.],
        &[0., 0., 0., 0., 0., 0., 0.],
    ]);
    assert_eq!(values(&mut e, "B"), majority);
    assert_eq!(text(&mut e, "class(B)"), "logical");
    assert_eq!(text(&mut e, "class(bwlookup(BW, L))"), "double");
    assert_eq!(text(&mut e, "class(U)"), "uint8");
    assert_eq!(values(&mut e, "U"), values(&mut e, "bwlookup(BW, (0:15)')"));
    assert_eq!(text(&mut e, "class(S)"), "single");
}

#[test]
fn applylut_equals_bwlookup_with_value_based_class() {
    let mut e = run(&format!(
        "{BW} L = makelut(@(x) x(2,2) && sum(x(:)) >= 4, 3); W = makelut(@(x) 3 * sum(x(:)) + 0.5, 3);"
    ));
    assert_eq!(
        values(&mut e, "applylut(BW, L)"),
        values(&mut e, "bwlookup(BW, L)")
    );
    assert_eq!(
        values(&mut e, "applylut(BW, W)"),
        values(&mut e, "bwlookup(BW, W)")
    );
    assert_eq!(
        values(&mut e, "applylut(BW, (0:15)')"),
        values(&mut e, "bwlookup(BW, (0:15)')")
    );
    // Documented applylut classes: all 0/1 -> logical, integers 0..255 -> uint8, else double.
    assert_eq!(text(&mut e, "class(applylut(BW, L))"), "logical");
    assert_eq!(text(&mut e, "class(applylut(BW, (0:15)'))"), "uint8");
    assert_eq!(text(&mut e, "class(applylut(BW, (0:511)'))"), "double");
    assert_eq!(text(&mut e, "class(applylut(BW, W))"), "double");
}

#[test]
fn bwhitmiss_se_pair_and_interval_match_octave_and_scipy() {
    let mut e = run(&format!(
        "{BW} s1 = logical([0 0 0; 0 1 1; 0 0 0]); s2 = logical([0 0 0; 1 0 0; 0 0 0]); \
         H = bwhitmiss(BW, s1, s2); \
         Hs = bwhitmiss(BW, strel('arbitrary', s1), strel('arbitrary', s2)); \
         I = bwhitmiss(BW, [0 1 0; -1 1 0; 0 0 0]);"
    ));
    // Octave "bwhitmiss right-edge" (whole image).
    let h = col_major(&[
        &[0., 0., 1., 0., 0., 0., 1.],
        &[0., 1., 0., 0., 0., 0., 0.],
        &[1., 0., 0., 0., 1., 0., 0.],
        &[0., 0., 1., 0., 0., 0., 1.],
        &[0., 0., 0., 0., 0., 1., 0.],
        &[0., 1., 0., 0., 0., 0., 0.],
    ]);
    assert_eq!(values(&mut e, "H"), h);
    assert_eq!(text(&mut e, "class(H)"), "logical");
    assert_eq!(values(&mut e, "Hs"), h, "strel objects");
    // SciPy binary_hit_or_miss, interior rows 2..5, cols 2..6.
    let scipy = col_major(&[
        &[1., 0., 0., 0., 0.],
        &[0., 0., 0., 1., 0.],
        &[0., 1., 0., 0., 0.],
        &[0., 0., 0., 0., 1.],
    ]);
    assert_eq!(values(&mut e, "H(2:5, 2:6)"), scipy);
    // Octave "bwhitmiss interval" [0 1 0; -1 1 0; 0 0 0].
    let i = col_major(&[
        &[1., 0., 1., 0., 0., 0., 1.],
        &[0., 0., 0., 0., 0., 0., 0.],
        &[0., 0., 0., 0., 1., 0., 0.],
        &[0., 0., 0., 0., 0., 0., 0.],
        &[0., 0., 0., 1., 0., 0., 0.],
        &[0., 0., 0., 0., 0., 1., 0.],
    ]);
    assert_eq!(values(&mut e, "I"), i);
    let scipy_i = col_major(&[
        &[0., 0., 0., 0., 0.],
        &[0., 0., 0., 1., 0.],
        &[0., 0., 0., 0., 0.],
        &[0., 0., 1., 0., 0.],
    ]);
    assert_eq!(values(&mut e, "I(2:5, 2:6)"), scipy_i);
    // Interval form equals the SE pair it encodes.
    assert_eq!(
        values(
            &mut e,
            "isequal(I, bwhitmiss(BW, [0 1 0; 0 1 0; 0 0 0], [0 0 0; 1 0 0; 0 0 0]))"
        ),
        [1.]
    );
}

#[test]
fn bwpack_bit_layout_and_round_trip() {
    // 33x3: hand-derived words, LSB = first row of each 32-row group.
    let mut e = run(
        "B = false(33, 3); B([1 32 33], 1) = true; B(2, 2) = true; B(:, 3) = true; P = bwpack(B);",
    );
    assert_eq!(text(&mut e, "class(P)"), "uint32");
    assert_eq!(values(&mut e, "size(P)"), [2., 3.]);
    assert_eq!(
        values(&mut e, "P"),
        [2147483649., 1., 2., 0., 4294967295., 1.]
    );
    assert_eq!(values(&mut e, "isequal(bwunpack(P, 33), B)"), [1.]);
    assert_eq!(text(&mut e, "class(bwunpack(P, 33))"), "logical");
    assert_eq!(values(&mut e, "size(bwunpack(P))"), [64., 3.]);
    assert_eq!(values(&mut e, "nnz(bwunpack(P)) - nnz(B)"), [0.]);
    // 64x2: full words and the alternating 0x55555555 pattern.
    let mut e = run("B = false(64, 2); B(:, 1) = true; B(1:2:64, 2) = true; P = bwpack(B);");
    assert_eq!(values(&mut e, "size(P)"), [2., 2.]);
    assert_eq!(
        values(&mut e, "P"),
        [4294967295., 4294967295., 1431655765., 1431655765.]
    );
    assert_eq!(values(&mut e, "isequal(bwunpack(P, 64), B)"), [1.]);
    assert_eq!(values(&mut e, "isequal(bwunpack(P), B)"), [1.]);
    // Numeric input: nonzero = 1.
    assert_eq!(values(&mut e, "bwpack([3; 0; -1])"), [5.]);
    assert_eq!(values(&mut e, "size(bwpack(zeros(0, 4)))"), [0., 4.]);
}

#[test]
fn lut_functions_reject_bad_inputs() {
    let e = error("makelut(@(x) sum(x(:)), 4)");
    assert!(e.contains("makelut: n must be 2 or 3"), "{e}");
    let e = error("makelut(@(x) x, 2)");
    assert!(e.contains("makelut: fun must return a scalar"), "{e}");
    let e = error("makelut(5, 2)");
    assert!(e.contains("makelut: fun must be a function handle"), "{e}");
    let e = error("bwlookup(true(3), zeros(10, 1))");
    assert!(
        e.contains("bwlookup: LUT must have 16 or 512 elements (got 10)"),
        "{e}"
    );
    let e = error("applylut(true(3), zeros(17, 1))");
    assert!(
        e.contains("applylut: LUT must have 16 or 512 elements (got 17)"),
        "{e}"
    );
    let e = error("bwlookup(true(3, 3, 2), zeros(16, 1))");
    assert!(e.contains("bwlookup: the image must be 2-D"), "{e}");
    let e = error("bwhitmiss(true(3), [0 2 0])");
    assert!(
        e.contains("bwhitmiss: INTERVAL must contain only 1, 0 and -1"),
        "{e}"
    );
    let e = error("bwunpack([1 2])");
    assert!(e.contains("bwunpack: BWP must be a uint32 array"), "{e}");
    let e = error("bwunpack(uint32([1 2]), 33)");
    assert!(
        e.contains("bwunpack: M must not exceed 32*size(BWP,1) = 32"),
        "{e}"
    );
    let e = error("bwpack(true(2, 2, 2))");
    assert!(e.contains("bwpack: the image must be 2-D"), "{e}");
}

#[test]
fn lut_help_examples_run() {
    for name in [
        "makelut",
        "bwlookup",
        "applylut",
        "bwhitmiss",
        "bwpack",
        "bwunpack",
    ] {
        assert!(matrust::session::FUNCTIONS.contains(&name), "{name}");
        let mut e = Engine::default();
        let help = e
            .execute(&format!("help {name}"))
            .unwrap()
            .output
            .join("\n");
        assert!(help.contains("Syntax:"), "{name}");
        let mut ran = 0;
        for example in help.lines().filter_map(|s| s.strip_prefix("Example: ")) {
            e.execute(example)
                .unwrap_or_else(|err| panic!("{name}: {example}: {err}"));
            ran += 1;
        }
        assert_eq!(ran, 2, "{name}");
    }
    // Spot-check the values the examples quote.
    let mut e = Engine::default();
    assert_eq!(
        values(&mut e, "bwlookup(true(2), (0:15)')"),
        [15., 5., 3., 1.]
    );
    assert_eq!(values(&mut e, "bwunpack(uint32(5), 3)'"), [1., 0., 1.]);
    assert_eq!(
        values(
            &mut e,
            "bwhitmiss(logical([0 0 0 0; 0 1 1 0; 0 0 0 0]), [0 0 0; -1 1 1; 0 0 0])"
        ),
        [0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0., 0.]
    );
}
