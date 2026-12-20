use matrust::Engine;

fn run(code: &str) -> Engine {
    let mut e = Engine::default();
    let res = e.execute(code);
    assert!(res.is_ok(), "unexpected error: {res:?}");
    e
}

fn vec_f64(e: &Engine, name: &str) -> Vec<f64> {
    e.variables
        .get(name)
        .unwrap_or_else(|| panic!("missing variable {name}"))
        .data()
        .to_vec()
}

fn flag(e: &Engine, name: &str) -> bool {
    e.logical_variables
        .get(name)
        .unwrap_or_else(|| panic!("missing logical variable {name}"))
        .data()
        == [1]
}

fn scalar_f64(e: &Engine, name: &str) -> f64 {
    let v = vec_f64(e, name);
    assert_eq!(v.len(), 1, "{name} expected scalar, got len {}", v.len());
    v[0]
}

fn assert_close(actual: &[f64], expected: &[f64], tol: f64, label: &str) {
    assert_eq!(
        actual.len(),
        expected.len(),
        "{label}: len {} != {}",
        actual.len(),
        expected.len()
    );
    for (i, (&a, &b)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (a - b).abs() <= tol,
            "{label}[{i}]: actual {a} != expected {b} (tol {tol})"
        );
    }
}

/// Hand-computed magnification, visible location, and XLim/YLim formulas:
/// - Image 300x400 (H=300, W=400), default XData=[1 400], YData=[1 300]
///   -> bounds x in [0.5, 400.5], y in [0.5, 300.5], center (200.5, 150.5).
/// - Viewport [W_vp, H_vp] = [200, 100].
/// - findFitMag = min(W_vp/W_im, H_vp/H_im) = min(200/400, 100/300) = 1/3.
/// - vis_w = W_vp / mag, vis_h = H_vp / mag.
/// - XLim = [xmin, xmin + vis_w], YLim = [ymin, ymin + vis_h].
#[test]
fn imscrollpanel_magnification_location_and_limits() {
    let e = run(r#"
        f = figure;
        h = imshow(zeros(300, 400));
        set(f, 'Position', [10 10 200 100]);
        ax = get(h, 'Parent');
        p = imscrollpanel(f, h);
        api = iptgetapi(p);
        api2 = getappdata(p, 'api');
        same_struct = isstruct(api) && isstruct(api2);

        vp = api.getViewportSize();
        fit_mag = api.findFitMag();
        mag0 = api.getMagnification();
        xl0 = get(ax, 'XLim');
        yl0 = get(ax, 'YLim');

        api.setMagnification(2);
        mag2 = api.getMagnification();
        xl2 = get(ax, 'XLim');
        yl2 = get(ax, 'YLim');
        loc2 = api.getVisibleLocation();
        rect2 = api.getVisibleImageRect();

        api.setMagnificationAndCenter(4, 50.5, 40.5);
        mag4 = api.getMagnification();
        xl4 = get(ax, 'XLim');
        yl4 = get(ax, 'YLim');

        api.setVisibleLocation(10.5, 20.5);
        loc_a = api.getVisibleLocation();
        xl_a = get(ax, 'XLim');
        yl_a = get(ax, 'YLim');

        api.setVisibleLocation([30.5, 40.5]);
        loc_b = api.getVisibleLocation();
        xl_b = get(ax, 'XLim');
        yl_b = get(ax, 'YLim');
    "#);

    assert!(flag(&e, "same_struct"));
    assert_close(&vec_f64(&e, "vp"), &[200.0, 100.0], 1e-12, "vp");
    assert_close(&[scalar_f64(&e, "fit_mag")], &[1.0 / 3.0], 1e-12, "fit_mag");
    assert_close(&[scalar_f64(&e, "mag0")], &[1.0], 1e-12, "mag0");
    assert_close(&vec_f64(&e, "xl0"), &[100.5, 300.5], 1e-12, "xl0");
    assert_close(&vec_f64(&e, "yl0"), &[100.5, 200.5], 1e-12, "yl0");

    assert_close(&[scalar_f64(&e, "mag2")], &[2.0], 1e-12, "mag2");
    assert_close(&vec_f64(&e, "xl2"), &[150.5, 250.5], 1e-12, "xl2");
    assert_close(&vec_f64(&e, "yl2"), &[125.5, 175.5], 1e-12, "yl2");
    assert_close(&vec_f64(&e, "loc2"), &[150.5, 125.5], 1e-12, "loc2");
    assert_close(
        &vec_f64(&e, "rect2"),
        &[150.5, 125.5, 100.0, 50.0],
        1e-12,
        "rect2",
    );

    assert_close(&[scalar_f64(&e, "mag4")], &[4.0], 1e-12, "mag4");
    assert_close(&vec_f64(&e, "xl4"), &[25.5, 75.5], 1e-12, "xl4");
    assert_close(&vec_f64(&e, "yl4"), &[28.0, 53.0], 1e-12, "yl4");

    assert_close(&vec_f64(&e, "loc_a"), &[10.5, 20.5], 1e-12, "loc_a");
    assert_close(&vec_f64(&e, "xl_a"), &[10.5, 60.5], 1e-12, "xl_a");
    assert_close(&vec_f64(&e, "yl_a"), &[20.5, 45.5], 1e-12, "yl_a");

    assert_close(&vec_f64(&e, "loc_b"), &[30.5, 40.5], 1e-12, "loc_b");
    assert_close(&vec_f64(&e, "xl_b"), &[30.5, 80.5], 1e-12, "xl_b");
    assert_close(&vec_f64(&e, "yl_b"), &[40.5, 65.5], 1e-12, "yl_b");
}

#[test]
fn imscrollpanel_callbacks_fire_once_per_change() {
    let e = run(r#"
        f = figure('Position', [10 10 100 100]);
        h = imshow(zeros(400, 400));
        p = imscrollpanel(f, h);
        api = iptgetapi(p);

        setappdata(f, 'mag_count', 0);
        setappdata(f, 'last_mag', 0);
        setappdata(f, 'loc_count', 0);
        setappdata(f, 'last_loc', [0 0]);

        id_m = api.addNewMagnificationCallback(@(m) setappdata(f, 'mag_count', getappdata(f, 'mag_count') + 1));
        id_m2 = api.addNewMagnificationCallback(@(m) setappdata(f, 'last_mag', m));
        id_l = api.addNewLocationCallback(@(loc) setappdata(f, 'loc_count', getappdata(f, 'loc_count') + 1));
        id_l2 = api.addNewLocationCallback(@(loc) setappdata(f, 'last_loc', loc));

        % Setting same mag (1.0) should not fire mag callback
        api.setMagnification(1.0);
        mc0 = getappdata(f, 'mag_count');

        % Changing mag to 2.0 fires mag callback once (and loc callback once because center stays fixed -> xmin/ymin changes)
        api.setMagnification(2.0);
        mc1 = getappdata(f, 'mag_count');
        lm1 = getappdata(f, 'last_mag');
        lc1 = getappdata(f, 'loc_count');

        % Setting same mag 2.0 again does not fire
        api.setMagnification(2.0);
        mc2 = getappdata(f, 'mag_count');

        % Moving location fires loc callback once; repeating same location does not fire
        api.setVisibleLocation(20.5, 30.5);
        lc2 = getappdata(f, 'loc_count');
        ll2 = getappdata(f, 'last_loc');
        api.setVisibleLocation(20.5, 30.5);
        lc3 = getappdata(f, 'loc_count');

        % Removing callbacks stops further firing
        api.removeNewMagnificationCallback(id_m);
        api.removeNewLocationCallback(id_l);
        api.setMagnification(4.0);
        api.setVisibleLocation(50.5, 60.5);
        mc_after = getappdata(f, 'mag_count');
        lc_after = getappdata(f, 'loc_count');
    "#);

    assert_close(&[scalar_f64(&e, "mc0")], &[0.0], 1e-12, "mc0");
    assert_close(&[scalar_f64(&e, "mc1")], &[1.0], 1e-12, "mc1");
    assert_close(&[scalar_f64(&e, "lm1")], &[2.0], 1e-12, "lm1");
    assert_close(&[scalar_f64(&e, "lc1")], &[1.0], 1e-12, "lc1");
    assert_close(&[scalar_f64(&e, "mc2")], &[1.0], 1e-12, "mc2");
    assert_close(&[scalar_f64(&e, "lc2")], &[2.0], 1e-12, "lc2");
    assert_close(&vec_f64(&e, "ll2"), &[20.5, 30.5], 1e-12, "ll2");
    assert_close(&[scalar_f64(&e, "lc3")], &[2.0], 1e-12, "lc3");
    assert_close(&[scalar_f64(&e, "mc_after")], &[1.0], 1e-12, "mc_after");
    assert_close(&[scalar_f64(&e, "lc_after")], &[2.0], 1e-12, "lc_after");
}

#[test]
fn imoverview_and_panel_sync_with_scrollpanel() {
    let e = run(r#"
        f = figure;
        h = imshow(zeros(200, 300));
        set(f, 'Position', [10 10 100 80]);
        ax = get(h, 'Parent');
        sp = imscrollpanel(f, h);
        sp_api = iptgetapi(sp);
        sp_api.setMagnification(2);
        sp_api.setVisibleLocation(10.5, 20.5);

        ov_fig = imoverview(h);
        ov_api = iptgetapi(ov_fig);
        r0 = ov_api.getPosition();

        % Moving scroll panel updates overview rectangle
        sp_api.setVisibleLocation(40.5, 50.5);
        r1 = ov_api.getPosition();

        % Moving overview rectangle moves scroll panel and axes XLim/YLim
        ov_api.setPosition([80.5 60.5 50 40]);
        loc_after = sp_api.getVisibleLocation();
        xl_after = get(ax, 'XLim');
        yl_after = get(ax, 'YLim');

        % imoverviewpanel inside a uifigure
        uf = uifigure('Position', [20 20 200 160]);
        op = imoverviewpanel(uf, h);
        op_api = iptgetapi(op);
        r_panel = op_api.getPosition();
        op_api.setPosition([15.5 25.5 50 40]);
        loc_after_panel = sp_api.getVisibleLocation();
    "#);

    assert_close(&vec_f64(&e, "r0"), &[10.5, 20.5, 50.0, 40.0], 1e-12, "r0");
    assert_close(&vec_f64(&e, "r1"), &[40.5, 50.5, 50.0, 40.0], 1e-12, "r1");
    assert_close(&vec_f64(&e, "loc_after"), &[80.5, 60.5], 1e-12, "loc_after");
    assert_close(&vec_f64(&e, "xl_after"), &[80.5, 130.5], 1e-12, "xl_after");
    assert_close(&vec_f64(&e, "yl_after"), &[60.5, 100.5], 1e-12, "yl_after");
    assert_close(
        &vec_f64(&e, "r_panel"),
        &[80.5, 60.5, 50.0, 40.0],
        1e-12,
        "r_panel",
    );
    assert_close(
        &vec_f64(&e, "loc_after_panel"),
        &[15.5, 25.5],
        1e-12,
        "loc_after_panel",
    );
}

/// Expected values from NumPy (tool/refs/image/image_view_tools.py):
/// - u8_p1_p99 = [19.8, 240.15]
/// - u8_adj_first6 = [0, 0, 0, 0, 0, 0], u8_adj_last6 = [255, 255, 255, 255, 255, 255], u8_adj_sum = 12083
/// - f64_p1_p99 = [0.107, 0.893]
/// - f64_adj_0_25_50_75_99 = [0.0, 0.17003367003367, 0.5067340067340067, 0.8434343434343434, 1.0], f64_adj_sum = 50.0
#[test]
fn imcontrast_window_outliers_and_adjust_data_match_numpy() {
    let e = run(r#"
        % 1. uint8 image matching tool/refs/image/image_view_tools.py
        v = zeros(1, 100);
        v(1) = 0;
        v(2) = 20;
        v(3:98) = round(linspace(30, 210, 96));
        v(99) = 240;
        v(100) = 255;
        I_u8 = uint8(reshape(v, 10, 10));

        f1 = figure;
        h1 = imshow(I_u8);
        ax1 = get(h1, 'Parent');
        ct1 = imcontrast(h1);

        ed_min = findobj(ct1, 'Tag', 'MinimumEdit');
        ed_max = findobj(ct1, 'Tag', 'MaximumEdit');
        ed_w   = findobj(ct1, 'Tag', 'WidthEdit');
        ed_c   = findobj(ct1, 'Tag', 'CenterEdit');
        btn_out = findobj(ct1, 'Tag', 'EliminateOutliersButton');
        btn_adj = findobj(ct1, 'Tag', 'AdjustDataButton');

        % Window edits -> CLim
        mrUiFire(ed_min, 'type', '40');
        mrUiFire(ed_max, 'type', '200');
        clim_minmax = get(ax1, 'CLim');

        % Center/Width edits -> CLim
        mrUiFire(ed_w, 'type', '100');
        mrUiFire(ed_c, 'type', '125');
        clim_wc = get(ax1, 'CLim');

        % Eliminate outliers (default 2% -> 1st and 99th percentiles)
        mrUiFire(btn_out, 'press');
        clim_out_u8 = get(ax1, 'CLim');

        % Adjust Data with window [50, 200]
        mrUiFire(ed_min, 'type', '50');
        mrUiFire(ed_max, 'type', '200');
        mrUiFire(btn_adj, 'press');
        cd_u8 = get(h1, 'CData');
        cd_u8_class = strcmp(class(cd_u8), 'uint8');
        cd_u8_d = double(cd_u8(:));
        u8_first6 = cd_u8_d(1:6)';
        u8_last6 = cd_u8_d(95:100)';
        u8_sum = sum(cd_u8_d);
        clim_after_u8 = get(ax1, 'CLim');

        % 2. double image matching tool/refs/image/image_view_tools.py
        vf = linspace(0.1, 0.9, 100);
        vf(1) = 0.0;
        vf(100) = 1.0;
        I_f = reshape(vf, 10, 10);

        f2 = figure;
        h2 = imshow(I_f);
        ax2 = get(h2, 'Parent');
        ct2 = imcontrast(h2);
        btn_out2 = findobj(ct2, 'Tag', 'EliminateOutliersButton');
        ed_min2 = findobj(ct2, 'Tag', 'MinimumEdit');
        ed_max2 = findobj(ct2, 'Tag', 'MaximumEdit');
        btn_adj2 = findobj(ct2, 'Tag', 'AdjustDataButton');

        mrUiFire(btn_out2, 'press');
        clim_out_f = get(ax2, 'CLim');

        mrUiFire(ed_min2, 'type', '0.2');
        mrUiFire(ed_max2, 'type', '0.8');
        mrUiFire(btn_adj2, 'press');
        cd_f = get(h2, 'CData');
        cd_f_vec = cd_f(:);
        f_samples = [cd_f_vec(1), cd_f_vec(26), cd_f_vec(51), cd_f_vec(76), cd_f_vec(100)];
        f_sum = sum(cd_f_vec);
    "#);

    assert_close(
        &vec_f64(&e, "clim_minmax"),
        &[40.0, 200.0],
        1e-12,
        "clim_minmax",
    );
    assert_close(&vec_f64(&e, "clim_wc"), &[75.0, 175.0], 1e-12, "clim_wc");
    assert_close(
        &vec_f64(&e, "clim_out_u8"),
        &[19.8, 240.15],
        1e-9,
        "clim_out_u8",
    );
    assert!(flag(&e, "cd_u8_class"));
    assert_close(&vec_f64(&e, "u8_first6"), &[0.0; 6], 1e-12, "u8_first6");
    assert_close(&vec_f64(&e, "u8_last6"), &[255.0; 6], 1e-12, "u8_last6");
    assert_close(&[scalar_f64(&e, "u8_sum")], &[12083.0], 1e-12, "u8_sum");
    assert_close(
        &vec_f64(&e, "clim_after_u8"),
        &[0.0, 255.0],
        1e-12,
        "clim_after_u8",
    );

    assert_close(
        &vec_f64(&e, "clim_out_f"),
        &[0.107, 0.893],
        1e-9,
        "clim_out_f",
    );
    assert_close(
        &vec_f64(&e, "f_samples"),
        &[
            0.0,
            0.17003367003366998,
            0.5067340067340067,
            0.8434343434343434,
            1.0,
        ],
        1e-12,
        "f_samples",
    );
    assert_close(&[scalar_f64(&e, "f_sum")], &[50.0], 1e-11, "f_sum");
}

#[test]
fn imcontrast_rejects_rgb_image() {
    let mut e = Engine::default();
    let err = e
        .execute("f = figure; h = imshow(zeros(16, 16, 3)); imcontrast(h);")
        .unwrap_err();
    let lower = err.to_ascii_lowercase();
    assert!(
        lower.contains("rgb") || lower.contains("truecolor"),
        "expected RGB error, got: {err}"
    );
}

#[test]
fn imcolormaptool_selection_and_eval_set_figure_colormap() {
    let e = run(r#"
        f = figure;
        imshow(rand(12, 12));
        tool = imcolormaptool(f);
        lb = findobj(tool, 'Tag', 'ColormapList');
        ed = findobj(tool, 'Tag', 'EvaluateColormapEdit');

        mrUiFire(lb, 'choose', 'parula');
        diff_parula = max(abs(get(f, 'Colormap') - parula), [], 'all');

        mrUiFire(lb, 'choose', 'hot');
        diff_hot = max(abs(get(f, 'Colormap') - hot), [], 'all');

        mrUiFire(lb, 'choose', 'gray');
        diff_gray = max(abs(get(f, 'Colormap') - gray), [], 'all');

        mrUiFire(ed, 'type', 'hot(16)');
        cm_eval1 = get(f, 'Colormap');
        diff_eval1 = max(abs(cm_eval1 - hot(16)), [], 'all');
        rows_eval1 = size(cm_eval1, 1);

        mrUiFire(ed, 'type', 'flipud(gray(32))');
        cm_eval2 = get(f, 'Colormap');
        diff_eval2 = max(abs(cm_eval2 - flipud(gray(32))), [], 'all');
        rows_eval2 = size(cm_eval2, 1);
    "#);

    assert_close(
        &[scalar_f64(&e, "diff_parula")],
        &[0.0],
        1e-15,
        "diff_parula",
    );
    assert_close(&[scalar_f64(&e, "diff_hot")], &[0.0], 1e-15, "diff_hot");
    assert_close(&[scalar_f64(&e, "diff_gray")], &[0.0], 1e-15, "diff_gray");
    assert_close(&[scalar_f64(&e, "diff_eval1")], &[0.0], 1e-15, "diff_eval1");
    assert_close(
        &[scalar_f64(&e, "rows_eval1")],
        &[16.0],
        1e-12,
        "rows_eval1",
    );
    assert_close(&[scalar_f64(&e, "diff_eval2")], &[0.0], 1e-15, "diff_eval2");
    assert_close(
        &[scalar_f64(&e, "rows_eval2")],
        &[32.0],
        1e-12,
        "rows_eval2",
    );
}

#[test]
fn scrollpanel_and_overview_retire_on_delete_and_reject_stale_api() {
    let mut e = Engine::default();
    e.execute(
        "f = figure; h = imshow(ones(8)); \
         p = imscrollpanel(f, h); a = iptgetapi(p); delete(p);",
    )
    .expect("setup scrollpanel");
    assert!(e.execute("a.setMagnification(2);").is_err());
    assert!(e.execute("iptgetapi(p);").is_err());

    e.execute(
        "f2 = figure; h2 = imshow(ones(8)); \
         for k = 1:260; p2 = imscrollpanel(f2, h2); delete(p2); end",
    )
    .expect("deleting imscrollpanel should retire its registry slot");

    e.execute(
        "f3 = figure; h3 = imshow(ones(8)); \
         p3 = imscrollpanel(f3, h3); a3 = iptgetapi(p3); delete(get(h3, 'Parent'));",
    )
    .expect("setup target axes deletion");
    assert!(e.execute("a3.setMagnification(2);").is_err());

    e.execute(
        "f4 = figure; h4 = imshow(ones(8)); \
         o4 = imoverview(h4); b4 = iptgetapi(o4); close(f4);",
    )
    .expect("setup target figure close for imoverview");
    assert!(e.execute("b4.getPosition();").is_err());
}

#[test]
fn imoverview_roi_moved_listener_pans_target() {
    let mut e = Engine::default();
    e.execute(
        "f = figure; h = imshow(zeros(100)); \
         set(f, 'Position', [10 10 100 100]); \
         ax = get(h, 'Parent'); \
         p = imscrollpanel(f, h); a = iptgetapi(p); a.setMagnification(10); \
         o = imoverview(h); b = iptgetapi(o); r = b.getDetailRectHandle();",
    )
    .expect("setup imoverview");
    e.execute(
        "b.setPosition([5.5 6.5 10 10]); \
         xl = get(ax, 'XLim'); \
         yl = get(ax, 'YLim'); \
         loc = a.getVisibleLocation();",
    )
    .expect("setPosition pans target");
    assert_close(&vec_f64(&e, "loc"), &[5.5, 6.5], 1e-12, "loc");
    assert_close(&vec_f64(&e, "xl"), &[5.5, 15.5], 1e-12, "xl");
    assert_close(&vec_f64(&e, "yl"), &[6.5, 16.5], 1e-12, "yl");
}

/// Pointer drags emit MovingROI while moving and ROIMoved on release.
/// With a 100x100 viewport at 10x magnification, the visible span is 10x10.
#[test]
fn imoverview_roi_drag_events_pan_target_and_scroll_location() {
    use matrust::engine::{RoiAction, RoiActionKind, RoiGeometry, apply_roi_action};

    for finished in [false, true] {
        let event = if finished { "ROIMoved" } else { "MovingROI" };
        let mut e = run("f = figure; h = imshow(zeros(100)); \
             set(f, 'Position', [10 10 100 100]); \
             ax = get(h, 'Parent'); \
             p = imscrollpanel(f, h); a = iptgetapi(p); a.setMagnification(10); \
             o = imoverview(h); b = iptgetapi(o); r = b.getDetailRectHandle();");
        let overview_axes = &e.figure.as_ref().expect("overview figure").axes;
        let rect = &overview_axes.extras.rois[0];
        let initial = RoiGeometry::of(rect);
        let mut current = initial.clone();
        current.position = vec![5.5, 6.5, 10.0, 10.0];
        let action = RoiAction {
            axes: overview_axes.identity.clone(),
            object: rect.identity.clone(),
            kind: RoiActionKind::Move {
                initial,
                current,
                reshape: false,
                finished,
            },
        };
        // Use the pointer event path, without calling the overview setPosition API.
        apply_roi_action(&mut e, action, &mut Default::default())
            .unwrap_or_else(|err| panic!("{event}: {err}"));
        e.execute(
            "pos = get(r, 'Position'); \
             xl = get(ax, 'XLim'); yl = get(ax, 'YLim'); \
             loc = a.getVisibleLocation();",
        )
        .expect("read target after ROI event");
        assert_close(&vec_f64(&e, "pos"), &[5.5, 6.5, 10.0, 10.0], 1e-12, event);
        assert_close(&vec_f64(&e, "xl"), &[5.5, 15.5], 1e-12, event);
        assert_close(&vec_f64(&e, "yl"), &[6.5, 16.5], 1e-12, event);
        assert_close(&vec_f64(&e, "loc"), &[5.5, 6.5], 1e-12, event);
    }
}
