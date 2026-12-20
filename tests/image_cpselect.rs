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

/// Preload forms (`cpselect(m, f)`, `cpselect(m, f, mp, fp)`, and file-name form)
/// build tool state and point ROIs matching the exact input coordinates (reference:
/// MathWorks `cpselect` doc contract; exact coordinate preservation).
#[test]
fn cpselect_preload_points_and_filename_forms() {
    let dir = tempfile::tempdir().unwrap();
    let m_path = dir.path().join("moving.png");
    let f_path = dir.path().join("fixed.png");
    let m_str = m_path.to_str().unwrap().replace('\\', "/");
    let f_str = f_path.to_str().unwrap().replace('\\', "/");

    let code = format!(
        r#"
        M = uint8(reshape(mod(0:255, 256), 16, 16));
        F = uint8(reshape(mod(10:265, 256), 16, 16));
        imwrite(M, '{m_str}');
        imwrite(F, '{f_str}');

        % Basic form without preloaded points
        h0 = cpselect(M, F);
        ok0 = isgraphics(h0);
        api0 = getappdata(h0, 'api');
        sz0 = size(api0.getMovingPoints());

        % Preload movingPoints and fixedPoints
        mp_in = [3.5 4.25; 10.0 12.75; 14.5 2.0];
        fp_in = [5.0 6.5; 11.25 13.0; 15.0 3.75];
        h1 = cpselect(M, F, mp_in, fp_in);
        ok1 = isgraphics(h1);
        api1 = iptgetapi(h1);
        pts1 = api1.getPoints();
        mp1 = pts1.movingPoints;
        fp1 = pts1.fixedPoints;
        ax1 = api1.getAxes();
        has_axes = isgraphics(ax1.moving) && isgraphics(ax1.fixed);

        % File-name form with preloaded points
        h2 = cpselect('{m_str}', '{f_str}', mp_in, fp_in);
        api2 = getappdata(h2, 'api');
        mp2 = api2.getMovingPoints();
        fp2 = api2.getFixedPoints();

        % RGB uint8 image form
        RGB = cat(3, M, F, M);
        h3 = cpselect(RGB, RGB, [2 3], [4 5]);
        api3 = getappdata(h3, 'api');
        mp3 = api3.getMovingPoints();
        fp3 = api3.getFixedPoints();
    "#
    );

    let e = run(&code);
    assert!(flag(&e, "ok0"));
    assert!(flag(&e, "ok1"));
    assert!(flag(&e, "has_axes"));
    assert_close(&vec_f64(&e, "sz0"), &[0.0, 2.0], 0.0, "sz0");
    let expected_mp = [3.5, 10.0, 14.5, 4.25, 12.75, 2.0];
    let expected_fp = [5.0, 11.25, 15.0, 6.5, 13.0, 3.75];
    assert_close(&vec_f64(&e, "mp1"), &expected_mp, 1e-12, "mp1");
    assert_close(&vec_f64(&e, "fp1"), &expected_fp, 1e-12, "fp1");
    assert_close(&vec_f64(&e, "mp2"), &expected_mp, 1e-12, "mp2");
    assert_close(&vec_f64(&e, "fp2"), &expected_fp, 1e-12, "fp2");
    assert_close(&vec_f64(&e, "mp3"), &[2.0, 3.0], 1e-12, "mp3");
    assert_close(&vec_f64(&e, "fp3"), &[4.0, 5.0], 1e-12, "fp3");
}

/// `cpstruct` preload and `cpstruct2pairs` round-trip, including unmatched
/// points and predicted flags (reference: `tool/refs/image/registration_correlate.py`
/// ID-matching specification).
#[test]
fn cpselect_cpstruct_roundtrip_via_cpstruct2pairs() {
    let e = run(r#"
        M = zeros(20, 20);
        F = zeros(20, 20);

        % 1. Preload pairs -> getCpStruct -> cpstruct2pairs round-trip
        mp_in = [2.5 3.5; 9.0 11.0; 15.25 4.75];
        fp_in = [3.0 4.0; 10.5 12.25; 16.0 5.5];
        h1 = cpselect(M, F, mp_in, fp_in);
        api1 = getappdata(h1, 'api');
        cps1 = api1.getCpStruct();
        [m_rt1, f_rt1] = cpstruct2pairs(cps1);

        % 2. Hand-built cpstruct with unmatched + predicted points -> cpselect -> cpstruct2pairs
        cps_in = struct( ...
            'inputPoints', [1 2; 3 4; 5 6; 7 8], ...
            'basePoints', [10 20; 30 40; 50 60], ...
            'inputBasePairs', [1 1; 2 0; 3 2; 4 3], ...
            'ids', [10 20 30 40], ...
            'inputIdPairs', [1 10; 2 20; 3 30; 4 40], ...
            'baseIdPairs', [1 10; 2 30; 3 40], ...
            'isInputPredicted', [0; 0; 1; 0], ...
            'isBasePredicted', [0; 0; 0]);
        [m_ref, f_ref] = cpstruct2pairs(cps_in);

        h2 = cpselect(M, F, cps_in);
        api2 = getappdata(h2, 'api');
        cps_out = api2.getCpStruct();
        [m_rt2, f_rt2] = cpstruct2pairs(cps_out);
        m_api2 = api2.getMovingPoints();
        f_api2 = api2.getFixedPoints();
    "#);

    assert_close(
        &vec_f64(&e, "m_rt1"),
        &[2.5, 9.0, 15.25, 3.5, 11.0, 4.75],
        1e-12,
        "m_rt1",
    );
    assert_close(
        &vec_f64(&e, "f_rt1"),
        &[3.0, 10.5, 16.0, 4.0, 12.25, 5.5],
        1e-12,
        "f_rt1",
    );
    // Only pairs (1,1) -> [1 2]/[10 20] and (4,3) -> [7 8]/[50 60] are matched & non-predicted.
    let exp_m = [1.0, 7.0, 2.0, 8.0];
    let exp_f = [10.0, 50.0, 20.0, 60.0];
    assert_close(&vec_f64(&e, "m_ref"), &exp_m, 1e-12, "m_ref");
    assert_close(&vec_f64(&e, "f_ref"), &exp_f, 1e-12, "f_ref");
    assert_close(&vec_f64(&e, "m_rt2"), &exp_m, 1e-12, "m_rt2");
    assert_close(&vec_f64(&e, "f_rt2"), &exp_f, 1e-12, "f_rt2");
    assert_close(&vec_f64(&e, "m_api2"), &exp_m, 1e-12, "m_api2");
    assert_close(&vec_f64(&e, "f_api2"), &exp_f, 1e-12, "f_api2");
}

/// Export to workspace (via UI button and API) assigns exact `movingPoints`,
/// `fixedPoints`, and optional `cpstruct` in the base workspace.
#[test]
fn cpselect_export_assigns_base_workspace_arrays() {
    let e = run(r#"
        M = zeros(20, 20);
        F = zeros(20, 20);
        mp_in = [3 4; 10 12];
        fp_in = [5 6; 11 13];
        h = cpselect(M, F, mp_in, fp_in);

        % Export via UI pushbutton (default movingPoints/fixedPoints only)
        btn = findobj(h, 'Tag', 'ExportPointsButton');
        chk = findobj(h, 'Tag', 'ExportCpstructCheck');
        mrUiFire(btn, 'press');
        has_cps_before = exist('cpstruct', 'var') == 1;

        % Enable Include cpstruct checkbox and export again
        set(chk, 'Value', 1);
        mrUiFire(btn, 'press');
        has_cps_after = exist('cpstruct', 'var') == 1;
        [m_from_cps, f_from_cps] = cpstruct2pairs(cpstruct);

        % Export with custom names via API
        api = getappdata(h, 'api');
        api.exportPoints('customM', 'customF', 'customCps');
        [mc, fc] = cpstruct2pairs(customCps);
    "#);

    assert!(!flag(&e, "has_cps_before"));
    assert!(flag(&e, "has_cps_after"));
    let exp_m = [3.0, 10.0, 4.0, 12.0];
    let exp_f = [5.0, 11.0, 6.0, 13.0];
    assert_close(&vec_f64(&e, "movingPoints"), &exp_m, 1e-12, "movingPoints");
    assert_close(&vec_f64(&e, "fixedPoints"), &exp_f, 1e-12, "fixedPoints");
    assert_close(&vec_f64(&e, "m_from_cps"), &exp_m, 1e-12, "m_from_cps");
    assert_close(&vec_f64(&e, "f_from_cps"), &exp_f, 1e-12, "f_from_cps");
    assert_close(&vec_f64(&e, "customM"), &exp_m, 1e-12, "customM");
    assert_close(&vec_f64(&e, "customF"), &exp_f, 1e-12, "customF");
    assert_close(&vec_f64(&e, "mc"), &exp_m, 1e-12, "mc");
    assert_close(&vec_f64(&e, "fc"), &exp_f, 1e-12, "fc");
}

/// Picking pairs (in either axes order), moving a point ROI, deleting a point ROI,
/// and rejecting malformed sizes/options per doc.
#[test]
fn cpselect_picking_move_delete_and_errors() {
    let e = run(r#"
        M = zeros(20, 20);
        F = zeros(20, 20);
        h = cpselect(M, F);
        api = getappdata(h, 'api');

        % Pair 1: moving then fixed; Pair 2: fixed then moving; plus 1 unmatched moving point
        api.addPoint('moving', [2 3]);
        api.addPoint('fixed', [4 5]);
        api.addPoint('fixed', [8 9]);
        api.addPoint('moving', [6 7]);
        api.addPoint('moving', [15 16]);

        m_after_pick = api.getMovingPoints();
        f_after_pick = api.getFixedPoints();

        % Move ROI 1 on moving axes -> state updates automatically
        ax = api.getAxes();
        rois_m = findobj(ax.moving, 'Type', 'images.roi.point');
        % Find the ROI at [2 3] and move it to [2.5 3.5]
        for k = 1:numel(rois_m)
            p = get(rois_m(k), 'Position');
            if abs(p(1) - 2) < 1e-9 && abs(p(2) - 3) < 1e-9
                set(rois_m(k), 'Position', [2.5 3.5]);
            end
        end
        m_after_move = api.getMovingPoints();

        % Delete pair 2 via API -> only pair 1 remains
        api.deletePair(2);
        m_after_del = api.getMovingPoints();
        f_after_del = api.getFixedPoints();
    "#);

    assert_close(
        &vec_f64(&e, "m_after_pick"),
        &[2.0, 6.0, 3.0, 7.0],
        1e-12,
        "m_after_pick",
    );
    assert_close(
        &vec_f64(&e, "f_after_pick"),
        &[4.0, 8.0, 5.0, 9.0],
        1e-12,
        "f_after_pick",
    );
    assert_close(
        &vec_f64(&e, "m_after_move"),
        &[2.5, 6.0, 3.5, 7.0],
        1e-12,
        "m_after_move",
    );
    assert_close(
        &vec_f64(&e, "m_after_del"),
        &[2.5, 3.5],
        1e-12,
        "m_after_del",
    );
    assert_close(
        &vec_f64(&e, "f_after_del"),
        &[4.0, 5.0],
        1e-12,
        "f_after_del",
    );

    let err_cases = [
        "cpselect(zeros(8))",
        "cpselect(zeros(8), zeros(8), [1 2 3], [1 2 3])",
        "cpselect(zeros(8), zeros(8), [1 2; 3 4], [5 6])",
        "cpselect(zeros(8), zeros(8), [1 NaN], [2 3])",
        "cpselect(zeros(8), zeros(8), [1 2])",
        "cpselect(zeros(8), zeros(8), struct('a', 1))",
        "[a, b] = cpselect(zeros(8), zeros(8))",
        "cpselect(zeros(8), zeros(8), 'UnknownOpt', 1)",
        "cpselect(zeros(8), zeros(8), 'Wait', 2)",
    ];
    for code in err_cases {
        let mut eng = Engine::default();
        let res = eng.execute(code);
        assert!(res.is_err(), "expected error for `{code}`, got Ok");
    }
}

/// In headless / browser hosts, `'Wait', true` returns a clear error stating
/// that interactive control point selection needs the desktop figure.
#[test]
fn cpselect_headless_wait_errors_clearly() {
    let mut e = Engine::default();
    let err = e
        .execute("[mp, fp] = cpselect(zeros(16), zeros(16), 'Wait', true);")
        .unwrap_err();
    let msg = err.to_lowercase();
    assert!(
        msg.contains("interactive") && msg.contains("needs the desktop figure"),
        "unexpected headless Wait error: {err}"
    );
}

#[test]
fn cpselect_default_image_callbacks_add_matched_pairs() {
    // Reference: cpselect picking/export contract, exact supplied event coordinates.
    for preload in ["", ",[2 3],[4 5]"] {
        let e = run(&format!(
            r#"
            h=cpselect(zeros(20),zeros(20){preload});api=getappdata(h,'api');ax=api.getAxes();
            mi=findobj(ax.moving,'Type','image');fi=findobj(ax.fixed,'Type','image');
            mc=get(mi,'ButtonDownFcn');fc=get(fi,'ButtonDownFcn');
            feval(mc,mi,struct('Button',3,'IntersectionPoint',[1 1 0]));
            feval(fc,fi,struct('Button',1,'IntersectionPoint',[14 15 0]));
            feval(mc,mi,struct('Button',1,'IntersectionPoint',[8 9 0]));
            mp=api.getMovingPoints();fp=api.getFixedPoints();api.exportPoints();
        "#
        ));
        let (mp, fp): (&[f64], &[f64]) = if preload.is_empty() {
            (&[8., 9.], &[14., 15.])
        } else {
            (&[2., 8., 3., 9.], &[4., 14., 5., 15.])
        };
        assert_close(&vec_f64(&e, "mp"), mp, 0., "mp");
        assert_close(&vec_f64(&e, "fp"), fp, 0., "fp");
        assert_close(&vec_f64(&e, "movingPoints"), mp, 0., "export moving");
        assert_close(&vec_f64(&e, "fixedPoints"), fp, 0., "export fixed");
    }
}

#[test]
fn marker_only_line_hit_testing_respects_visible_geometry() {
    use matrust::engine::{
        FigureButtonEvent, FigureButtonPhase, FigurePointerPick, apply_figure_button_event,
    };
    for (marker, indices) in [("o", ""), ("none", ""), ("o", ",'MarkerIndices',2")] {
        let mut e = run(&format!(
            "h=plot([0 10],[0 10],'LineStyle','none','Marker','{marker}'{indices});line_hits=0;axes_hits=0;set(h,'ButtonDownFcn','line_hits=line_hits+1;');set(gca,'ButtonDownFcn','axes_hits=axes_hits+1;');"
        ));
        for point in [[5., 5.], [0., 0.], [10., 10.]] {
            let fig = e.figure.as_ref().unwrap();
            let event = FigureButtonEvent {
                axes: fig.axes.identity.clone(),
                pick: Some(FigurePointerPick {
                    transforms: fig.axis_transforms(),
                    pointer: point,
                    scale: [20., 20.],
                    text_hits: vec![],
                }),
                phase: FigureButtonPhase::Down,
                button: 1,
                selection: "normal".into(),
                pixels: point,
                point: [point[0], point[1], 0.],
                roi: false,
            };
            apply_figure_button_event(&mut e, event, &mut Default::default()).unwrap();
            let expected = if marker == "none" || point == [5., 5.] {
                0.
            } else if point == [0., 0.] {
                f64::from(indices.is_empty())
            } else if indices.is_empty() {
                2.
            } else {
                1.
            };
            assert_eq!(vec_f64(&e, "line_hits"), [expected]);
        }
    }
}

#[test]
fn figure_close_reply_finishes_input_and_closes_its_figure() {
    struct CloseHost;
    impl matrust::HostIo for CloseHost {
        fn read_line(&mut self, _: &str) -> Option<String> {
            None
        }
        fn dialog(&mut self, _: matrust::engine::DialogRequest) -> matrust::engine::DialogReply {
            matrust::engine::DialogReply::RoiFigureClosed
        }
    }
    for input in ["[x,y,b]=ginput(1)", "x=waitforbuttonpress"] {
        let mut e = Engine::default();
        e.set_host_io(Some(Box::new(CloseHost)));
        e.execute(&format!(
            "f=figure;image(zeros(20));{input};closed=~isgraphics(f);"
        ))
        .unwrap();
        assert!(flag(&e, "closed"));
        assert!(vec_f64(&e, "x").is_empty());
    }
}
