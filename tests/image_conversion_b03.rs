//! References: NumPy constructions, the Floyd–Steinberg replica and the
//! minimum-variance / median-cut quantizers in tool/refs/image/b03_conversion.py;
//! rgb2ind also compares equivalent input forms.
use matrust::Engine;
fn values(e: &mut Engine, expr: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({expr});")).unwrap();
    e.variables["zz__"].data().to_vec()
}
fn fixture(s: &str) -> Vec<f64> {
    s.split_whitespace().map(|x| x.parse().unwrap()).collect()
}
fn close(actual: Vec<f64>, expected: Vec<f64>) {
    assert_eq!(actual.len(), expected.len());
    for (a, b) in actual.iter().zip(expected) {
        assert!((a - b).abs() < 1e-12, "{a} != {b}");
    }
}
#[test]
fn checkerboard_numpy_defaults_and_rectangular() {
    let mut e = Engine::default();
    close(
        values(&mut e, "checkerboard()"),
        fixture(include_str!("fixtures/image/b03/board_default.txt")),
    );
    close(
        values(&mut e, "checkerboard(2,2,3)"),
        fixture(include_str!("fixtures/image/b03/board_rect.txt")),
    );
    assert_eq!(values(&mut e, "size(checkerboard(2))"), [16., 16.]);
}
#[test]
fn cmap2gray_numpy_colormaps() {
    let mut e = Engine::default();
    for (expr, expected) in [
        ("eye(3)", include_str!("fixtures/image/b03/map0.txt")),
        ("[0 0 0;1 1 1]", include_str!("fixtures/image/b03/map1.txt")),
        (
            "[.1 .2 .3;.9 .4 .2]",
            include_str!("fixtures/image/b03/map2.txt"),
        ),
    ] {
        close(
            values(&mut e, &format!("cmap2gray({expr})")),
            fixture(expected),
        );
    }
}
#[test]
fn dither_numpy_floyd_steinberg_ramp_and_image() {
    let mut e = Engine::default();
    close(
        values(&mut e, "dither(repmat((0:7)/7,4,1))"),
        fixture(include_str!("fixtures/image/b03/dither_ramp.txt")),
    );
    close(
        values(&mut e, "dither([.1 .4 .8 .3;.7 .2 .6 .9;.3 .5 .1 .8])"),
        fixture(include_str!("fixtures/image/b03/dither_image.txt")),
    );
    assert_eq!(values(&mut e, "islogical(dither([0 1]))"), [1.]);
}
#[test]
fn rgb2ind_separate_channels_equal_cat() {
    let mut e = Engine::default();
    e.execute("R=uint8([0 255;128 10]); G=uint8([1 2;3 4]); B=uint8([30 40;50 60]); [x,m]=rgb2ind(R,G,B,4); [y,n]=rgb2ind(cat(3,R,G,B),4);").unwrap();
    assert_eq!(values(&mut e, "isequal(x,y) && isequal(m,n)"), [1.]);
    e.execute("[x,m]=rgb2ind(R,G,B,[0 0 0;1 1 1],'nodither'); [y,n]=rgb2ind(cat(3,R,G,B),[0 0 0;1 1 1],'nodither');").unwrap();
    assert_eq!(values(&mut e, "isequal(x,y) && isequal(m,n)"), [1.]);
}
#[test]
fn validation_messages() {
    for (expr, expected) in [
        ("checkerboard(0)", "positive integer"),
        ("cmap2gray([1 2 3])", "colormap"),
        ("dither([-1 0])", "[0, 1]"),
        ("rgb2ind(zeros(2),zeros(3),zeros(2),4)", "same-size"),
    ] {
        let err = Engine::default().execute(expr).unwrap_err().to_string();
        assert!(err.contains(expected), "{err}");
    }
}
#[test]
fn truecolor_gif_is_rejected_as_documented() {
    // MathWorks imwrite doc: RGB data cannot be written to GIF; convert with rgb2ind first.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rgb.gif");
    let code = format!(
        "imwrite(uint8(cat(3,[255 0],[0 255],[0 0])), '{}')",
        file.display()
    );
    let err = Engine::default().execute(&code).unwrap_err().to_string();
    assert!(err.contains("rgb2ind"), "{err}");
}
#[test]
fn indexed_dither_numpy_inverse_cube_and_bits() {
    let mut e = Engine::default();
    e.execute("R=[.2 .8 .6;.9 .3 .1]; G=[.4 .3 .7;.2 .5 .8]; B=[.8 .1 .3;.6 .4 .9]; RGB=cat(3,R,G,B); map=[0 0 0;1 0 0;0 1 0;1 1 1];").unwrap();
    e.execute("map16=[0 0 0;0 0 1;0 1/3 0;0 1/3 1;0 2/3 0;0 2/3 1;0 1 0;0 1 1;1 0 0;1 0 1;1 1/3 0;1 1/3 1;1 2/3 0;1 2/3 1;1 1 0;1 1 1];").unwrap();
    close(
        values(&mut e, "dither(RGB,map16)"),
        fixture(include_str!("fixtures/image/b03/indexed16.txt")),
    );
    for (expr, reference) in [
        (
            "dither(RGB,map)",
            include_str!("fixtures/image/b03/indexed4.txt"),
        ),
        (
            "dither(RGB,map,3,6)",
            include_str!("fixtures/image/b03/indexed4_bits.txt"),
        ),
        (
            "dither(RGB,map,6,3)",
            include_str!("fixtures/image/b03/indexed4_nodiffuse.txt"),
        ),
    ] {
        close(values(&mut e, expr), fixture(reference));
    }
}

fn literal(v: &[f64]) -> String {
    v.iter()
        .map(|x| format!("{x:?}"))
        .collect::<Vec<_>>()
        .join(" ")
}
#[test]
fn rgb2ind_minimum_variance_numpy_three_images() {
    // Reference: NumPy greedy minimum-variance cut (Wu, Graphics Gems II) and the
    // replaced median cut, tool/refs/image/b03_conversion.py (mv_*).
    for (img, map, x, xd, info) in [
        (
            include_str!("fixtures/image/b03/mv_a_img.txt"),
            include_str!("fixtures/image/b03/mv_a_map.txt"),
            include_str!("fixtures/image/b03/mv_a_x.txt"),
            include_str!("fixtures/image/b03/mv_a_xd.txt"),
            include_str!("fixtures/image/b03/mv_a_info.txt"),
        ),
        (
            include_str!("fixtures/image/b03/mv_b_img.txt"),
            include_str!("fixtures/image/b03/mv_b_map.txt"),
            include_str!("fixtures/image/b03/mv_b_x.txt"),
            include_str!("fixtures/image/b03/mv_b_xd.txt"),
            include_str!("fixtures/image/b03/mv_b_info.txt"),
        ),
        (
            include_str!("fixtures/image/b03/mv_c_img.txt"),
            include_str!("fixtures/image/b03/mv_c_map.txt"),
            include_str!("fixtures/image/b03/mv_c_x.txt"),
            include_str!("fixtures/image/b03/mv_c_xd.txt"),
            include_str!("fixtures/image/b03/mv_c_info.txt"),
        ),
    ] {
        let info = fixture(info);
        let (n, h, w, median_cut_error, integer) = (info[0], info[1], info[2], info[4], info[5]);
        let mut e = Engine::default();
        let class = if integer == 1. { "uint8" } else { "double" };
        e.execute(&format!(
            "RGB = {class}(reshape([{}], {h}, {w}, 3)); [X, map] = rgb2ind(RGB, {n}, 'nodither'); \
             [Xd, mapd] = rgb2ind(RGB, {n}); [Xe, mape] = rgb2ind(RGB, {n}, 'dither');",
            literal(&fixture(img))
        ))
        .unwrap();
        let got_map = values(&mut e, "map");
        let k = got_map.len() / 3;
        assert!(k as f64 <= n, "{k} entries > {n}");
        close(got_map.clone(), fixture(map));
        close(values(&mut e, "X"), fixture(x));
        // Default and 'dither' both diffuse error with the same map.
        close(values(&mut e, "Xd"), fixture(xd));
        close(values(&mut e, "Xe"), fixture(xd));
        assert_eq!(values(&mut e, "isequal(map, mapd, mape)"), [1.]);
        // Every pixel takes its nearest map entry; error beats median cut.
        let rgb = values(&mut e, "im2double(RGB)");
        let xs = values(&mut e, "X");
        let px = xs.len();
        let mut error = 0.;
        for i in 0..px {
            let c = [rgb[i], rgb[px + i], rgb[2 * px + i]];
            let d =
                |j: usize| -> f64 { (0..3).map(|ch| (c[ch] - got_map[ch * k + j]).powi(2)).sum() };
            let mine = d(xs[i] as usize);
            assert!((0..k).all(|j| mine <= d(j)), "pixel {i} is not nearest");
            error += mine;
        }
        assert!(
            error <= median_cut_error,
            "{error} > median cut {median_cut_error}"
        );
        close(vec![error], vec![info[3]]);
    }
}
#[test]
fn dither_inverse_cube_boundaries_and_large_bit_counts() {
    // Reference: NumPy replica tool/refs/image/b03_conversion.py (dither_edge_*,
    // dither_q20). Assumed rounding: cell floor(v*2^Qm), v = 1 in the last cell,
    // nearest entry to the cell center; Qm/Qe have no upper bound in the doc.
    let mut e = Engine::default();
    e.execute("E = cat(3, [.5 1 .25; 0 .49 .74], [.5 1 .75; 0 .51 .76], [.5 1 .5; 0 .5 .26]); M = [0 0 0; .75 .75 .75; .25 .25 .25; 1 1 1; .25 .75 .5];").unwrap();
    close(
        values(&mut e, "dither(E, M, 1, 8)"),
        fixture(include_str!("fixtures/image/b03/dither_edge_q1.txt")),
    );
    close(
        values(&mut e, "dither(E, M, 2, 2)"),
        fixture(include_str!("fixtures/image/b03/dither_edge_q2.txt")),
    );
    e.execute(
        "R=[.2 .8 .6;.9 .3 .1]; G=[.4 .3 .7;.2 .5 .8]; B=[.8 .1 .3;.6 .4 .9]; RGB=cat(3,R,G,B);",
    )
    .unwrap();
    e.execute("map16=[0 0 0;0 0 1;0 1/3 0;0 1/3 1;0 2/3 0;0 2/3 1;0 1 0;0 1 1;1 0 0;1 0 1;1 1/3 0;1 1/3 1;1 2/3 0;1 2/3 1;1 1 0;1 1 1];").unwrap();
    close(
        values(&mut e, "dither(RGB, map16, 20, 24)"),
        fixture(include_str!("fixtures/image/b03/dither_q20.txt")),
    );
    assert_eq!(
        values(
            &mut e,
            "isequal(dither(RGB, map16, 60, 64), dither(RGB, map16, 52, 52))"
        ),
        [1.]
    );
    for bad in [
        "dither(RGB, map16, 0, 8)",
        "dither(RGB, map16, 2.5, 8)",
        "dither(RGB, map16, 5, Inf)",
    ] {
        let err = e.execute(bad).unwrap_err().to_string();
        assert!(err.contains("positive integers"), "{bad}: {err}");
    }
}
