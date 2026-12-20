use matrust::Engine;
use matrust::{Execution, update_pixel_tools_for_axes};

fn run(code: &str) -> Engine {
    let mut e = Engine::default();
    let res = e.execute(code);
    assert!(res.is_ok(), "unexpected error: {res:?}");
    e
}

fn text_var(e: &mut Engine, name: &str) -> String {
    e.execute(&format!("zz_txt__ = double(char({name}));"))
        .unwrap_or_else(|err| panic!("text_var({name}): {err}"));
    e.variables["zz_txt__"]
        .data()
        .iter()
        .map(|&c| char::from_u32(c as u32).unwrap())
        .collect()
}

fn scalar_f64(e: &Engine, name: &str) -> f64 {
    let m = e
        .variables
        .get(name)
        .unwrap_or_else(|| panic!("missing variable {name}"));
    assert_eq!(m.data().len(), 1, "{name} expected scalar");
    m.data()[0]
}

fn flag(e: &Engine, name: &str) -> bool {
    e.logical_variables
        .get(name)
        .unwrap_or_else(|| panic!("missing logical variable {name}"))
        .data()
        == [1]
}

/// Exact impixelinfoval formatting across uint8 gray, double gray, RGB (uint8 & double),
/// indexed (+colormap, uint8 & double), int16 negative, logical, and outside-image placeholder.
/// Reference: MathWorks impixelinfo / impixelinfoval documentation + NumPy values
/// in tool/refs/image/image_tool_panels.py.
#[test]
fn impixelinfoval_formats_all_classes_and_outside() {
    let mut e = run(r#"
        % 1. uint8 grayscale (5x6: 10*r + c)
        [cc, rr] = meshgrid(1:6, 1:5);
        I_u8 = uint8(10 * rr + cc);
        f1 = figure;
        h1 = imshow(I_u8);
        v1 = impixelinfoval(f1, h1);
        s1_init = get(v1, 'String');
    "#);

    assert_eq!(text_var(&mut e, "s1_init"), "(X, Y) value");

    // Exercise the Rust-level internal pointer update function directly on f1's axes.
    let f1_axes_id = e.figure.as_ref().unwrap().axes.identity.clone();
    let mut out = Execution::default();
    let n = update_pixel_tools_for_axes(&mut e, &f1_axes_id, 3.0, 2.0, &mut out).unwrap();
    assert_eq!(n, 1);

    e.execute(
        r#"
        s1_in = get(v1, 'String');
        impixelinfo('__hover__', h1, 99, 99);
        s1_out = get(v1, 'String');
        impixelinfo('__hover__', h1, NaN, NaN);
        s1_nan = get(v1, 'String');

        % 2. double grayscale (4x4: (r + 2*c) / 16)
        [cc4, rr4] = meshgrid(1:4, 1:4);
        I_f64 = (rr4 + 2 * cc4) / 16;
        f2 = figure;
        h2 = imshow(I_f64);
        v2 = impixelinfoval(f2, h2);
        impixelinfo('__hover__', h2, 2, 3);
        s2_in = get(v2, 'String');

        % 3a. RGB uint8
        I_rgb8 = zeros(2, 2, 3, 'uint8');
        I_rgb8(1, 2, 1) = uint8(10);
        I_rgb8(1, 2, 2) = uint8(20);
        I_rgb8(1, 2, 3) = uint8(30);
        f3 = figure;
        h3 = imshow(I_rgb8);
        v3 = impixelinfoval(f3, h3);
        impixelinfo('__hover__', h3, 2, 1);
        s3_in = get(v3, 'String');

        % 3b. RGB double
        I_rgbf = zeros(2, 2, 3);
        I_rgbf(1, 2, 1) = 0.25;
        I_rgbf(1, 2, 2) = 0.5;
        I_rgbf(1, 2, 3) = 0.75;
        f3b = figure;
        h3b = imshow(I_rgbf);
        v3b = impixelinfoval(f3b, h3b);
        impixelinfo('__hover__', h3b, 2, 1);
        s3b_in = get(v3b, 'String');

        % 4a. Indexed double + colormap
        cmap = [0.1 0.2 0.3; 0.2 0.4 0.6; 0.9 0.8 0.7];
        X_d = [1 2; 3 1];
        f4 = figure;
        h4 = imshow(X_d, cmap);
        v4 = impixelinfoval(f4, h4);
        impixelinfo('__hover__', h4, 2, 1);
        s4_in = get(v4, 'String');

        % 4b. Indexed uint8 + colormap (0-based -> row 1)
        X_u8 = uint8([0 1; 2 0]);
        f4b = figure;
        h4b = imshow(X_u8, cmap);
        v4b = impixelinfoval(f4b, h4b);
        impixelinfo('__hover__', h4b, 1, 1);
        s4b_in = get(v4b, 'String');

        % 5. int16 negative
        I_i16 = int16([-10 -1234; 50 0]);
        f5 = figure;
        h5 = imshow(I_i16, []);
        v5 = impixelinfoval(f5, h5);
        impixelinfo('__hover__', h5, 2, 1);
        s5_in = get(v5, 'String');

        % 6. logical
        I_bw = logical([1 0; 0 1]);
        f6 = figure;
        h6 = imshow(I_bw);
        v6 = impixelinfoval(f6, h6);
        impixelinfo('__hover__', h6, 1, 1);
        s6_t = get(v6, 'String');
        impixelinfo('__hover__', h6, 2, 1);
        s6_f = get(v6, 'String');
    "#,
    )
    .unwrap();

    assert_eq!(text_var(&mut e, "s1_in"), "(3, 2) 23");
    assert_eq!(text_var(&mut e, "s1_out"), "(X, Y) value");
    assert_eq!(text_var(&mut e, "s1_nan"), "(X, Y) value");
    assert_eq!(text_var(&mut e, "s2_in"), "(2, 3) 0.44");
    assert_eq!(text_var(&mut e, "s3_in"), "(2, 1) [10 20 30]");
    assert_eq!(text_var(&mut e, "s3b_in"), "(2, 1) [0.25 0.50 0.75]");
    assert_eq!(text_var(&mut e, "s4_in"), "(2, 1) <2> [0.20 0.40 0.60]");
    assert_eq!(text_var(&mut e, "s4b_in"), "(1, 1) <0> [0.10 0.20 0.30]");
    assert_eq!(text_var(&mut e, "s5_in"), "(2, 1) -1234");
    assert_eq!(text_var(&mut e, "s6_t"), "(1, 1) 1");
    assert_eq!(text_var(&mut e, "s6_f"), "(2, 1) 0");
}

/// 3x3 neighbourhood values in impixelregionpanel vs NumPy slicing
/// (tool/refs/image/image_tool_panels.py):
/// - uint8_5x6_center_(3,2)_3x3 = [[12, 13, 14], [22, 23, 24], [32, 33, 34]]
/// - uint8_5x6_center_(5,4)_3x3 = [[34, 35, 36], [44, 45, 46], [54, 55, 56]]
/// - uint8_5x6_corner_(1,1)_3x3 = [[11, 12, 13], [21, 22, 23], [31, 32, 33]]
/// - double_4x4_center_(2,3)_3x3 = [['0.25', '0.38', '0.50'], ['0.31', '0.44', '0.56'], ['0.38', '0.50', '0.62']]
/// - int16_4x4_center_(3,2)_3x3 = [[-210, -215, -220], [-110, -115, -120], [-10, -15, -20]]
#[test]
fn impixelregionpanel_3x3_neighbourhood_matches_numpy() {
    let mut e = run(r#"
        % 1. uint8 5x6
        [cc, rr] = meshgrid(1:6, 1:5);
        I_u8 = uint8(10 * rr + cc);
        f1 = figure;
        h1 = imshow(I_u8);
        uf1 = uifigure;
        rp1 = impixelregionpanel(uf1, h1);

        impixelinfo('__hover__', h1, 3, 2);
        a11 = get(findobj(rp1, 'Tag', 'PixelRegion_1_2'), 'String');
        a12 = get(findobj(rp1, 'Tag', 'PixelRegion_1_3'), 'String');
        a13 = get(findobj(rp1, 'Tag', 'PixelRegion_1_4'), 'String');
        a21 = get(findobj(rp1, 'Tag', 'PixelRegion_2_2'), 'String');
        a22 = get(findobj(rp1, 'Tag', 'PixelRegion_2_3'), 'String');
        a23 = get(findobj(rp1, 'Tag', 'PixelRegion_2_4'), 'String');
        a31 = get(findobj(rp1, 'Tag', 'PixelRegion_3_2'), 'String');
        a32 = get(findobj(rp1, 'Tag', 'PixelRegion_3_3'), 'String');
        a33 = get(findobj(rp1, 'Tag', 'PixelRegion_3_4'), 'String');

        impixelinfo('__hover__', h1, 5, 4);
        b11 = get(findobj(rp1, 'Tag', 'PixelRegion_3_4'), 'String');
        b22 = get(findobj(rp1, 'Tag', 'PixelRegion_4_5'), 'String');
        b33 = get(findobj(rp1, 'Tag', 'PixelRegion_5_6'), 'String');

        impixelinfo('__hover__', h1, 1, 1);
        c11 = get(findobj(rp1, 'Tag', 'PixelRegion_1_1'), 'String');
        c33 = get(findobj(rp1, 'Tag', 'PixelRegion_3_3'), 'String');

        % 2. double 4x4
        [cc4, rr4] = meshgrid(1:4, 1:4);
        I_f64 = (rr4 + 2 * cc4) / 16;
        f2 = figure;
        h2 = imshow(I_f64);
        rf2 = impixelregion(h2);
        rp2 = getappdata(rf2, 'PixelRegionPanel');
        impixelinfo('__hover__', h2, 2, 3);
        d11 = get(findobj(rp2, 'Tag', 'PixelRegion_2_1'), 'String');
        d12 = get(findobj(rp2, 'Tag', 'PixelRegion_2_2'), 'String');
        d22 = get(findobj(rp2, 'Tag', 'PixelRegion_3_2'), 'String');
        d33 = get(findobj(rp2, 'Tag', 'PixelRegion_4_3'), 'String');
        rf2_name = get(rf2, 'Name');

        % 3. int16 4x4 negative
        I_i16 = int16((rr4 - 3) * 100 - cc4 * 5);
        f3 = figure;
        h3 = imshow(I_i16, []);
        rp3 = impixelregionpanel(f3, h3);
        impixelinfo('__hover__', h3, 3, 2);
        n11 = get(findobj(rp3, 'Tag', 'PixelRegion_1_2'), 'String');
        n22 = get(findobj(rp3, 'Tag', 'PixelRegion_2_3'), 'String');
        n33 = get(findobj(rp3, 'Tag', 'PixelRegion_3_4'), 'String');
    "#);

    assert_eq!(
        [
            text_var(&mut e, "a11"),
            text_var(&mut e, "a12"),
            text_var(&mut e, "a13"),
            text_var(&mut e, "a21"),
            text_var(&mut e, "a22"),
            text_var(&mut e, "a23"),
            text_var(&mut e, "a31"),
            text_var(&mut e, "a32"),
            text_var(&mut e, "a33"),
        ],
        ["12", "13", "14", "22", "23", "24", "32", "33", "34"]
    );
    assert_eq!(text_var(&mut e, "b11"), "34");
    assert_eq!(text_var(&mut e, "b22"), "45");
    assert_eq!(text_var(&mut e, "b33"), "56");
    assert_eq!(text_var(&mut e, "c11"), "11");
    assert_eq!(text_var(&mut e, "c33"), "33");

    assert_eq!(text_var(&mut e, "d11"), "0.25");
    assert_eq!(text_var(&mut e, "d12"), "0.38");
    assert_eq!(text_var(&mut e, "d22"), "0.44");
    assert_eq!(text_var(&mut e, "d33"), "0.62");
    assert_eq!(text_var(&mut e, "rf2_name"), "Pixel Region");

    assert_eq!(text_var(&mut e, "n11"), "-210");
    assert_eq!(text_var(&mut e, "n22"), "-115");
    assert_eq!(text_var(&mut e, "n33"), "-20");
}

/// immagbox set/get round-trip and bidirectional sync with imscrollpanel API.
#[test]
fn immagbox_roundtrip_and_scrollpanel_sync() {
    let mut e = run(r#"
        f = figure('Position', [10 10 200 100]);
        h = imshow(zeros(300, 400));
        sp = imscrollpanel(f, h);
        api = iptgetapi(sp);
        mb = immagbox(f, sp);

        st = get(mb, 'Style');
        s0 = get(mb, 'String');

        % Type percentage with '%'
        mrUiFire(mb, 'type', '250%');
        mag1 = api.getMagnification();
        s1 = get(mb, 'String');

        % Type percentage without '%'
        mrUiFire(mb, 'type', '50');
        mag2 = api.getMagnification();
        s2 = get(mb, 'String');

        % Invalid input reverts to current magnification
        mrUiFire(mb, 'type', 'abc');
        mag3 = api.getMagnification();
        s3 = get(mb, 'String');

        % Programmatic magnification change updates immagbox text
        api.setMagnification(1.5);
        mag4 = api.getMagnification();
        s4 = get(mb, 'String');
    "#);

    assert_eq!(text_var(&mut e, "st"), "edit");
    assert_eq!(text_var(&mut e, "s0"), "100%");
    assert!((scalar_f64(&e, "mag1") - 2.5).abs() < 1e-12);
    assert_eq!(text_var(&mut e, "s1"), "250%");
    assert!((scalar_f64(&e, "mag2") - 0.5).abs() < 1e-12);
    assert_eq!(text_var(&mut e, "s2"), "50%");
    assert!((scalar_f64(&e, "mag3") - 0.5).abs() < 1e-12);
    assert_eq!(text_var(&mut e, "s3"), "50%");
    assert!((scalar_f64(&e, "mag4") - 1.5).abs() < 1e-12);
    assert_eq!(text_var(&mut e, "s4"), "150%");
}

/// Handle parent/child relations across impixelinfo, impixelinfoval,
/// impixelregionpanel, and immagbox.
#[test]
fn panel_parent_child_relations() {
    let mut e = run(r#"
        f = figure('Position', [10 10 200 100]);
        h = imshow(uint8(reshape(1:25, 5, 5)));
        uf = uifigure;

        % impixelinfoval parent is hparent (both classic figure and uipanel)
        v_fig = impixelinfoval(f, h);
        ok_v_fig = isequal(get(v_fig, 'Parent'), f);

        up = uipanel(uf);
        v_pan = impixelinfoval(up, h);
        ok_v_pan = isequal(get(v_pan, 'Parent'), up);

        % impixelinfo panel parent is uf; children include label and value readout
        pi = impixelinfo(uf, h);
        ok_pi_parent = isequal(get(pi, 'Parent'), uf);
        pi_lbl = findobj(pi, 'Tag', 'PixelInfoLabel');
        pi_val = findobj(pi, 'Tag', 'PixelInfoValue');
        ok_pi_children = isequal(get(pi_lbl, 'Parent'), pi) && isequal(get(pi_val, 'Parent'), pi);
        lbl_str = get(pi_lbl, 'String');

        impixelinfo('__hover__', h, 2, 3);
        val_str = get(pi_val, 'String');

        % impixelregionpanel parent is uf; 9 child text uicontrols for 3x3 window
        rp = impixelregionpanel(uf, h);
        ok_rp_parent = isequal(get(rp, 'Parent'), uf);
        rp_children = get(rp, 'Children');
        rp_count = numel(rp_children);

        % immagbox parent is f (classic) and uf (UI)
        sp = imscrollpanel(f, h);
        mb_f = immagbox(f, sp);
        mb_uf = immagbox(uf, sp);
        ok_mb_f = isequal(get(mb_f, 'Parent'), f);
        ok_mb_uf = isequal(get(mb_uf, 'Parent'), uf);
    "#);

    assert!(flag(&e, "ok_v_fig"));
    assert!(flag(&e, "ok_v_pan"));
    assert!(flag(&e, "ok_pi_parent"));
    assert!(flag(&e, "ok_pi_children"));
    assert_eq!(text_var(&mut e, "lbl_str"), "Pixel info:");
    // reshape(1:25, 5, 5) at (col=2, row=3) = (2-1)*5 + 3 = 8
    assert_eq!(text_var(&mut e, "val_str"), "(2, 3) 8");
    assert!(flag(&e, "ok_rp_parent"));
    assert_eq!(scalar_f64(&e, "rp_count"), 9.0);
    assert!(flag(&e, "ok_mb_f"));
    assert!(flag(&e, "ok_mb_uf"));
}

#[test]
fn pixel_tool_panels_validate_inputs() {
    let mut e = Engine::default();
    assert!(e.execute("impixelinfoval(1, 2)").is_err());
    assert!(e.execute("impixelregionpanel(1, 2)").is_err());
    assert!(e.execute("immagbox(1, 2)").is_err());
    assert!(e.execute("f = figure; impixelinfo(f)").is_err());
}

#[test]
fn pixel_tools_retire_on_delete_and_allow_more_than_256() {
    let mut e = Engine::default();
    e.execute(
        "f = figure; h = imshow(ones(2)); \
         for k = 1:260; p = impixelinfoval(f, h); delete(p); end",
    )
    .expect("deleting impixelinfoval should retire its registry slot");

    e.execute(
        "f2 = figure; h2 = imshow(ones(4)); \
         rp = impixelregionpanel(f2, h2); a = iptgetapi(rp); delete(rp);",
    )
    .expect("setup impixelregionpanel");
    assert!(e.execute("a.getVisibleImageRect();").is_err());

    e.execute(
        "f3 = figure; h3 = imshow(ones(2)); \
         for k = 1:260; m = immagbox(f3, h3); delete(m); end",
    )
    .expect("deleting immagbox should retire its registry slot");
}
