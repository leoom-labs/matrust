//! im2col, col2im, colfilt, nlfilter, bestblk and blockproc.
//! Independent fixtures: bash tool/ref-python.sh tool/refs/image/image_blocks.py
//! (NumPy slicing/reshape/pad and SciPy ndimage.generic_filter, mode constant).
//! bestblk cases: the doc example ([640 800], 72 -> [64 50]) and the doc rule.
use matrust::Engine;

const A45: &str = "[3 8 1 6 2;7 4 9 5 0;2 6 3 8 4;9 1 7 2 5]";
const A66: &str =
    "[0 19 15 11 7 3;7 3 22 18 14 10;14 10 6 2 21 17;21 17 13 9 5 1;5 1 20 16 12 8;12 8 4 0 19 15]";

fn engine() -> Engine {
    let mut e = Engine::default();
    e.execute(&format!("A = {A45}; C = {A66};")).unwrap();
    e
}
fn values(e: &mut Engine, source: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({source});"))
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
    e.variables["zz__"].data().to_vec()
}
fn eval(e: &mut Engine, source: &str) -> Vec<f64> {
    values(e, source)
}
fn size(e: &mut Engine, source: &str) -> Vec<f64> {
    values(e, &format!("size({source})"))
}
fn text(e: &mut Engine, source: &str) -> String {
    e.execute(&format!("zz__ = {source};"))
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
    e.execute("zz__ = double(zz__);").unwrap();
    e.variables["zz__"]
        .data()
        .iter()
        .map(|&c| char::from_u32(c as u32).unwrap())
        .collect()
}
fn close(actual: &[f64], expected: &[f64], tolerance: f64) {
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (i, (&x, &y)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (x - y).abs() <= tolerance,
            "at {i}: got {x:.17}, expected {y:.17}"
        );
    }
}
fn error(source: &str) -> String {
    let mut e = engine();
    e.execute(source).unwrap_err()
}

#[test]
fn im2col_sliding_and_distinct_match_numpy_block_order() {
    let mut e = engine();
    assert_eq!(size(&mut e, "im2col(A,[2 3])"), [6., 9.]);
    close(&eval(&mut e, "im2col(A,[2 3])"), IM2COL_45_SLIDING_2X3, 0.);
    close(
        &eval(&mut e, "im2col(A,[2 3],'sliding')"),
        IM2COL_45_SLIDING_2X3,
        0.,
    );
    assert_eq!(size(&mut e, "im2col(A,[2 3],'distinct')"), [6., 4.]);
    close(
        &eval(&mut e, "im2col(A,[2 3],'distinct')"),
        IM2COL_45_DISTINCT_2X3,
        0.,
    );
    assert_eq!(size(&mut e, "im2col(C,[3 2])"), [6., 20.]);
    close(
        &eval(&mut e, "im2col(C,[3 2],'sliding')"),
        IM2COL_66_SLIDING_3X2,
        0.,
    );
    assert_eq!(size(&mut e, "im2col(C,[4 4],'distinct')"), [16., 4.]);
    close(
        &eval(&mut e, "im2col(C,[4 4],'distinct')"),
        IM2COL_66_DISTINCT_4X4,
        0.,
    );
    // Indexed double images pad with 1; uint8 indexed images pad with 0.
    close(
        &eval(&mut e, "im2col(A,'indexed',[3 3],'distinct')"),
        IM2COL_45_INDEXED_3X3,
        0.,
    );
    let zero_pad: Vec<f64> = IM2COL_45_INDEXED_3X3
        .iter()
        .zip(eval(&mut e, "im2col(A,[3 3],'distinct')"))
        .map(|(_, y)| y)
        .collect();
    close(
        &eval(&mut e, "im2col(uint8(A),'indexed',[3 3],'distinct')"),
        &zero_pad,
        0.,
    );
    assert!(zero_pad.contains(&0.) && zero_pad.iter().filter(|&&v| v == 0.).count() > 1);
    // Class kept; a block bigger than the image gives no sliding columns.
    assert_eq!(text(&mut e, "class(im2col(uint8(A),[2 2]))"), "uint8");
    assert_eq!(
        text(&mut e, "class(im2col(A>4,[2 2],'distinct'))"),
        "logical"
    );
    assert_eq!(size(&mut e, "im2col(A,[5 2])"), [10., 0.]);
}

#[test]
fn col2im_inverts_distinct_and_reshapes_sliding() {
    let mut e = engine();
    close(
        &eval(
            &mut e,
            "col2im(im2col(A,[2 3],'distinct'),[2 3],[4 5],'distinct')",
        ),
        &eval(&mut e, "A"),
        0.,
    );
    close(
        &eval(
            &mut e,
            "col2im(im2col(C,[4 4],'distinct'),[4 4],[6 6],'distinct')",
        ),
        &eval(&mut e, "C"),
        0.,
    );
    assert_eq!(
        size(&mut e, "col2im(sum(im2col(A,[2 2])),[2 2],[4 5])"),
        [3., 4.]
    );
    close(
        &eval(&mut e, "col2im(sum(im2col(A,[2 2])),[2 2],[4 5],'sliding')"),
        COL2IM_45_SLIDING_SUMS,
        0.,
    );
    assert_eq!(
        text(
            &mut e,
            "class(col2im(im2col(int16(C),[3 3],'distinct'),[3 3],[6 6],'distinct'))"
        ),
        "int16"
    );
    assert!(error("col2im(ones(6,3),[2 3],[4 5],'distinct')").contains("6-by-4"));
    assert!(error("col2im(ones(1,5),[2 2],[4 5])").contains("12 elements"));
}

#[test]
fn colfilt_matches_scipy_generic_filter() {
    let mut e = engine();
    close(
        &eval(&mut e, "colfilt(C,[3 3],'sliding',@max)"),
        COLFILT_66_MAX_3X3,
        0.,
    );
    close(
        &eval(&mut e, "colfilt(A,[2 3],'sliding',@median)"),
        COLFILT_45_MEDIAN_2X3,
        1e-12,
    );
    // Extra arguments follow the column matrix; the [mblock nblock] form gives the same result.
    close(
        &eval(&mut e, "colfilt(C,[2 2],'sliding',@(x,k) sum(x)+k,10)"),
        COLFILT_66_SUM_2X2_PLUS_K,
        0.,
    );
    close(
        &eval(
            &mut e,
            "colfilt(C,[2 2],[3 3],'sliding',@(x,k) sum(x)+k,10)",
        ),
        COLFILT_66_SUM_2X2_PLUS_K,
        0.,
    );
    close(
        &eval(
            &mut e,
            "colfilt(A,[3 2],'distinct',@(x) repmat(mean(x),size(x,1),1))",
        ),
        COLFILT_45_DISTINCT_MEAN_3X2,
        1e-12,
    );
    assert_eq!(size(&mut e, "colfilt(A,[3 3],'sliding',@sum)"), [4., 5.]);
    assert!(error("colfilt(A,[3 3],'sliding',@(x) x)").contains("one value per column"));
    assert!(error("colfilt(A,[3 3],'diagonal',@max)").contains("'distinct' or 'sliding'"));
}

#[test]
fn nlfilter_matches_scipy_and_keeps_class() {
    let mut e = engine();
    close(
        &eval(&mut e, "nlfilter(C,[3 3],@(x) median(x(:)))"),
        NLFILTER_66_MEDIAN_3X3,
        0.,
    );
    close(
        &eval(&mut e, "nlfilter(A,[2 2],@(x) max(x(:))-min(x(:)))"),
        NLFILTER_45_MAXMIN_2X2,
        0.,
    );
    close(
        &eval(&mut e, "nlfilter(A,'indexed',[3 3],@(x) min(x(:)))"),
        NLFILTER_45_INDEXED_MIN_3X3,
        0.,
    );
    // Extra arguments; uint8 output rounds the double means (SciPy mean, round half up).
    close(
        &eval(&mut e, "nlfilter(uint8(A*25),[3 3],@(x,s) s*mean(x(:)),1)"),
        NLFILTER_45_UINT8_MEAN_3X3,
        0.,
    );
    assert_eq!(
        text(&mut e, "class(nlfilter(uint8(A*25),[3 3],@(x) mean(x(:))))"),
        "uint8"
    );
    assert_eq!(text(&mut e, "class(nlfilter(A,[3 3],@(x) 2))"), "double");
    assert!(error("nlfilter(A,[3 3],@(x) x)").contains("scalar"));
}

#[test]
fn bestblk_follows_documented_rule() {
    let mut e = engine();
    assert_eq!(eval(&mut e, "bestblk([640 800],72)"), [64., 50.]);
    assert_eq!(eval(&mut e, "bestblk([50 60])"), [50., 60.]);
    assert_eq!(eval(&mut e, "bestblk([1000 1001])"), [100., 91.]);
    assert_eq!(eval(&mut e, "bestblk([257 999],64)"), [43., 37.]);
    assert_eq!(eval(&mut e, "bestblk([7 300],13)"), [7., 12.]);
    e.execute("[mb, nb] = bestblk([640 800],72);").unwrap();
    assert_eq!(eval(&mut e, "[mb nb]"), [64., 50.]);
    assert!(error("bestblk([1 2 3])").contains("two-element"));
}

#[test]
fn blockproc_blocks_borders_and_padding() {
    let mut e = engine();
    close(
        &eval(&mut e, "blockproc(C,[2 3],@(b) mean(b.data(:)))"),
        BLOCKPROC_66_MEAN_2X3,
        1e-12,
    );
    // Partial blocks are smaller unless padded.
    close(
        &eval(&mut e, "blockproc(A,[3 3],@(b) sum(b.data(:)))"),
        BLOCKPROC_45_PARTIAL_SUM_3X3,
        0.,
    );
    close(
        &eval(
            &mut e,
            "blockproc(A,[3 3],@(b) mean(b.data(:)),'PadPartialBlocks',true,'PadMethod','replicate')",
        ),
        BLOCKPROC_45_PAD_REPLICATE_MEAN_3X3,
        1e-12,
    );
    close(
        &eval(
            &mut e,
            "blockproc(A,[3 3],@(b) max(b.data(:)),'PadPartialBlocks',true,'PadMethod','symmetric')",
        ),
        BLOCKPROC_45_PAD_SYMMETRIC_MAX_3X3,
        0.,
    );
    close(
        &eval(
            &mut e,
            "blockproc(A,[3 3],@(b) sum(b.data(:)),'PadPartialBlocks',true,'PadMethod',7)",
        ),
        BLOCKPROC_45_PAD_7_SUM_3X3,
        0.,
    );
    assert_eq!(
        size(
            &mut e,
            "blockproc(A,[3 3],@(b) b.data,'PadPartialBlocks',true)"
        ),
        [6., 6.]
    );
    // Borders: untrimmed outputs concatenate; trimmed box sums equal a zero-padded 3x3 filter.
    assert_eq!(
        size(
            &mut e,
            "blockproc(A,[2 2],@(b) b.data,'BorderSize',[1 1],'TrimBorder',false)"
        ),
        [8., 11.]
    );
    close(
        &eval(
            &mut e,
            "blockproc(A,[2 2],@(b) b.data,'BorderSize',[1 1],'TrimBorder',false)",
        ),
        BLOCKPROC_45_BORDER_UNTRIMMED,
        0.,
    );
    close(
        &eval(
            &mut e,
            "blockproc(A,[2 2],@(b) conv2(b.data,ones(3),'same'),'BorderSize',[1 1])",
        ),
        BLOCKPROC_45_BORDER_BOXSUM,
        1e-12,
    );
    // Block struct fields, outputs bigger than the block, empty outputs.
    close(
        &eval(
            &mut e,
            "blockproc(A,[3 3],@(b) [b.location b.blockSize b.border b.imageSize],'UseParallel',true,'DisplayWaitbar',false)",
        ),
        // 2-by-16: per block [location blockSize border imageSize], grid rows stacked.
        &[
            1., 4., 1., 1., 3., 1., 3., 3., 0., 0., 0., 0., 4., 4., 5., 5., 1., 4., 4., 4., 3., 1.,
            2., 2., 0., 0., 0., 0., 4., 4., 5., 5.,
        ],
        0.,
    );
    assert_eq!(
        size(&mut e, "blockproc(A,[2 2],@(b) repmat(b.data,2,2))"),
        [8., 10.]
    );
    close(
        &eval(&mut e, "blockproc(A,[2 5],@(b) repmat(b.data,2,1))"),
        &eval(&mut e, "[A(1:2,:);A(1:2,:);A(3:4,:);A(3:4,:)]"),
        0.,
    );
    assert_eq!(size(&mut e, "blockproc(A,[2 2],@(b) [])"), [0., 0.]);
    // uint8 input: blocks are uint8 and integer outputs saturate.
    assert_eq!(
        text(&mut e, "class(blockproc(uint8(A*30),[2 2],@(b) b.data*2))"),
        "uint8"
    );
    close(
        &eval(&mut e, "blockproc(uint8(A*30),[2 2],@(b) b.data*2)"),
        &eval(&mut e, "min(A*60,255)"),
        0.,
    );
    assert_eq!(
        text(
            &mut e,
            "class(blockproc(uint8(A),[2 2],@(b) class(b.data)=='u'))"
        ),
        "logical"
    );
    // RGB blocks keep their channels.
    assert_eq!(
        size(&mut e, "blockproc(cat(3,A,A,A),[2 2],@(b) b.data)"),
        [4., 5., 3.]
    );
}

#[test]
fn blockproc_errors_are_clear() {
    assert!(
        error("blockproc('peppers.png',[2 2],@(b) b.data)")
            .contains("image file inputs are not supported")
    );
    assert!(
        error("blockproc(A,[2 2],@(b) b.data,'Destination','out.tif')")
            .contains("'Destination' option")
    );
    assert!(error("blockproc(A,[2 2],@(b) b.data,'Bogus',1)").contains("unknown option"));
    assert!(error("blockproc(A,[2 2],@(b) b.data,'PadMethod','circular')").contains("PadMethod"));
    assert!(error("blockproc(A,[0 2],@(b) b.data)").contains("positive integers"));
    assert!(error("blockproc(A,[2 2],@(b) 1,'BorderSize',[1 1])").contains("TrimBorder"));
    assert!(error("blockproc(A,[2 2],@(b) b.data(:))").contains("cannot be concatenated"));
}

const IM2COL_45_SLIDING_2X3: &[f64] = &[
    3.0, 7.0, 8.0, 4.0, 1.0, 9.0, 7.0, 2.0, 4.0, 6.0, 9.0, 3.0, 2.0, 9.0, 6.0, 1.0, 3.0, 7.0, 8.0,
    4.0, 1.0, 9.0, 6.0, 5.0, 4.0, 6.0, 9.0, 3.0, 5.0, 8.0, 6.0, 1.0, 3.0, 7.0, 8.0, 2.0, 1.0, 9.0,
    6.0, 5.0, 2.0, 0.0, 9.0, 3.0, 5.0, 8.0, 0.0, 4.0, 3.0, 7.0, 8.0, 2.0, 4.0, 5.0,
];
const IM2COL_45_DISTINCT_2X3: &[f64] = &[
    3.0, 7.0, 8.0, 4.0, 1.0, 9.0, 2.0, 9.0, 6.0, 1.0, 3.0, 7.0, 6.0, 5.0, 2.0, 0.0, 0.0, 0.0, 8.0,
    2.0, 4.0, 5.0, 0.0, 0.0,
];
const IM2COL_66_SLIDING_3X2: &[f64] = &[
    0.0, 7.0, 14.0, 19.0, 3.0, 10.0, 7.0, 14.0, 21.0, 3.0, 10.0, 17.0, 14.0, 21.0, 5.0, 10.0, 17.0,
    1.0, 21.0, 5.0, 12.0, 17.0, 1.0, 8.0, 19.0, 3.0, 10.0, 15.0, 22.0, 6.0, 3.0, 10.0, 17.0, 22.0,
    6.0, 13.0, 10.0, 17.0, 1.0, 6.0, 13.0, 20.0, 17.0, 1.0, 8.0, 13.0, 20.0, 4.0, 15.0, 22.0, 6.0,
    11.0, 18.0, 2.0, 22.0, 6.0, 13.0, 18.0, 2.0, 9.0, 6.0, 13.0, 20.0, 2.0, 9.0, 16.0, 13.0, 20.0,
    4.0, 9.0, 16.0, 0.0, 11.0, 18.0, 2.0, 7.0, 14.0, 21.0, 18.0, 2.0, 9.0, 14.0, 21.0, 5.0, 2.0,
    9.0, 16.0, 21.0, 5.0, 12.0, 9.0, 16.0, 0.0, 5.0, 12.0, 19.0, 7.0, 14.0, 21.0, 3.0, 10.0, 17.0,
    14.0, 21.0, 5.0, 10.0, 17.0, 1.0, 21.0, 5.0, 12.0, 17.0, 1.0, 8.0, 5.0, 12.0, 19.0, 1.0, 8.0,
    15.0,
];
const IM2COL_66_DISTINCT_4X4: &[f64] = &[
    0.0, 7.0, 14.0, 21.0, 19.0, 3.0, 10.0, 17.0, 15.0, 22.0, 6.0, 13.0, 11.0, 18.0, 2.0, 9.0, 5.0,
    12.0, 0.0, 0.0, 1.0, 8.0, 0.0, 0.0, 20.0, 4.0, 0.0, 0.0, 16.0, 0.0, 0.0, 0.0, 7.0, 14.0, 21.0,
    5.0, 3.0, 10.0, 17.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 12.0, 19.0, 0.0, 0.0, 8.0,
    15.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
];
const IM2COL_45_INDEXED_3X3: &[f64] = &[
    3.0, 7.0, 2.0, 8.0, 4.0, 6.0, 1.0, 9.0, 3.0, 9.0, 1.0, 1.0, 1.0, 1.0, 1.0, 7.0, 1.0, 1.0, 6.0,
    5.0, 8.0, 2.0, 0.0, 4.0, 1.0, 1.0, 1.0, 2.0, 1.0, 1.0, 5.0, 1.0, 1.0, 1.0, 1.0, 1.0,
];
const COL2IM_45_SLIDING_SUMS: &[f64] = &[
    22.0, 19.0, 18.0, 22.0, 22.0, 17.0, 21.0, 25.0, 20.0, 13.0, 17.0, 19.0,
];
const COLFILT_66_MAX_3X3: &[f64] = &[
    19.0, 19.0, 21.0, 21.0, 21.0, 12.0, 22.0, 22.0, 22.0, 21.0, 21.0, 20.0, 22.0, 22.0, 22.0, 20.0,
    20.0, 20.0, 22.0, 22.0, 22.0, 21.0, 20.0, 20.0, 18.0, 21.0, 21.0, 21.0, 19.0, 19.0, 14.0, 21.0,
    21.0, 21.0, 19.0, 19.0,
];
const COLFILT_45_MEDIAN_2X3: &[f64] = &[
    3.5, 3.0, 1.5, 0.0, 5.5, 5.0, 4.5, 0.5, 5.5, 5.5, 4.5, 0.5, 3.5, 4.5, 4.5, 1.0, 1.0, 2.0, 3.0,
    0.0,
];
const COLFILT_66_SUM_2X2_PLUS_K: &[f64] = &[
    39.0, 44.0, 72.0, 54.0, 36.0, 30.0, 69.0, 51.0, 56.0, 61.0, 43.0, 22.0, 76.0, 58.0, 40.0, 68.0,
    50.0, 14.0, 60.0, 65.0, 47.0, 52.0, 57.0, 29.0, 44.0, 72.0, 54.0, 36.0, 64.0, 44.0, 23.0, 37.0,
    28.0, 19.0, 33.0, 25.0,
];
const COLFILT_45_DISTINCT_MEAN_3X2: &[f64] = &[
    5.0,
    5.0,
    5.0,
    1.6666666666666667,
    5.0,
    5.0,
    5.0,
    1.6666666666666667,
    5.333333333333333,
    5.333333333333333,
    5.333333333333333,
    1.5,
    5.333333333333333,
    5.333333333333333,
    5.333333333333333,
    1.5,
    1.0,
    1.0,
    1.0,
    0.8333333333333334,
];
const NLFILTER_66_MEDIAN_3X3: &[f64] = &[
    0.0, 3.0, 7.0, 5.0, 5.0, 0.0, 3.0, 10.0, 13.0, 13.0, 12.0, 4.0, 11.0, 11.0, 10.0, 10.0, 9.0,
    1.0, 11.0, 14.0, 13.0, 12.0, 12.0, 4.0, 7.0, 11.0, 10.0, 9.0, 9.0, 8.0, 0.0, 7.0, 5.0, 5.0,
    5.0, 0.0,
];
const NLFILTER_45_MAXMIN_2X2: &[f64] = &[
    5.0, 5.0, 8.0, 9.0, 8.0, 6.0, 6.0, 7.0, 8.0, 6.0, 6.0, 7.0, 6.0, 8.0, 6.0, 5.0, 2.0, 4.0, 5.0,
    5.0,
];
const NLFILTER_45_INDEXED_MIN_3X3: &[f64] = &[
    1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
    1.0,
];
const NLFILTER_45_UINT8_MEAN_3X3: &[f64] = &[
    61.0, 83.0, 81.0, 50.0, 89.0, 119.0, 133.0, 78.0, 92.0, 139.0, 125.0, 75.0, 64.0, 106.0, 119.0,
    81.0, 36.0, 69.0, 67.0, 53.0,
];
const BLOCKPROC_66_MEAN_2X3: &[f64] = &[
    11.0,
    13.5,
    8.333333333333334,
    10.5,
    9.166666666666666,
    11.666666666666666,
];
const BLOCKPROC_45_PARTIAL_SUM_3X3: &[f64] = &[43.0, 17.0, 25.0, 7.0];
const BLOCKPROC_45_PAD_REPLICATE_MEAN_3X3: &[f64] = &[
    4.777777777777778,
    5.666666666666667,
    3.4444444444444446,
    4.0,
];
const BLOCKPROC_45_PAD_SYMMETRIC_MAX_3X3: &[f64] = &[9.0, 9.0, 8.0, 8.0];
const BLOCKPROC_45_PAD_7_SUM_3X3: &[f64] = &[43.0, 59.0, 46.0, 56.0];
const BLOCKPROC_45_BORDER_UNTRIMMED: &[f64] = &[
    0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 3.0, 7.0, 2.0, 7.0, 2.0, 9.0, 0.0, 0.0, 8.0, 4.0,
    6.0, 4.0, 6.0, 1.0, 0.0, 0.0, 1.0, 9.0, 3.0, 9.0, 3.0, 7.0, 0.0, 0.0, 8.0, 4.0, 6.0, 4.0, 6.0,
    1.0, 0.0, 0.0, 1.0, 9.0, 3.0, 9.0, 3.0, 7.0, 0.0, 0.0, 6.0, 5.0, 8.0, 5.0, 8.0, 2.0, 0.0, 0.0,
    2.0, 0.0, 4.0, 0.0, 4.0, 5.0, 0.0, 0.0, 6.0, 5.0, 8.0, 5.0, 8.0, 2.0, 0.0, 0.0, 2.0, 0.0, 4.0,
    0.0, 4.0, 5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
];
const BLOCKPROC_45_BORDER_BOXSUM: &[f64] = &[
    22.0, 30.0, 29.0, 18.0, 32.0, 43.0, 48.0, 28.0, 33.0, 50.0, 45.0, 27.0, 23.0, 38.0, 43.0, 29.0,
    13.0, 25.0, 24.0, 19.0,
];

#[test]
fn blockproc_rejects_cumulative_callback_outputs() {
    let mut limits = matrust::engine::Limits {
        memory_bytes: 65536,
        ..matrust::engine::Limits::default()
    };
    limits.evaluation_units = None;
    let mut e = Engine::with_limits(limits);
    let err = e
        .execute("blockproc(zeros(1,3),[1 1],@(s) ones(64))")
        .unwrap_err();
    assert!(err.contains("exceed"), "{err}");
}
