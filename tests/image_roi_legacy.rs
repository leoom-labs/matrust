//! Legacy ROI tools: imrect, imellipse, impoly, imline, impoint, imfreehand,
//! imdistline, and makeConstrainToRectFcn.
//!
//! References (never MATLAB):
//! - createMask fixtures: scikit-image skimage.draw (rectangle, polygon,
//!   ellipse, line), tool/refs/image/image_roi_legacy.py ->
//!   tests/fixtures/image/image_roi_legacy.json;
//! - poly2mask comparison: MatRust poly2mask (verified against scikit-image
//!   in tests/image_roi_math.rs);
//! - imdistline geometry: Euclidean distance sqrt((x2-x1)^2 + (y2-y1)^2) and
//!   angle from horizontal mod(atan2d(y2-y1, x2-x1), 180) in [0, 180);
//! - class names, constructor forms, and method names: public MathWorks
//!   reference pages for imrect, imellipse, impoly, imline, impoint,
//!   imfreehand, imdistline, and makeConstrainToRectFcn.
use matrust::Engine;
use serde_json::Value as Json;

fn run(source: &str) -> Engine {
    let mut e = Engine::default();
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
    e
}

fn values(e: &mut Engine, source: &str) -> Vec<f64> {
    e.execute(&format!("zz__ = double({source});"))
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
    e.variables["zz__"].data().to_vec()
}

fn check(e: &mut Engine, expressions: &[&str]) {
    for expression in expressions {
        let v = values(e, expression);
        assert!(
            !v.is_empty() && v.iter().all(|x| *x != 0.),
            "not true: {expression} -> {v:?}"
        );
    }
}

fn error(source: &str) -> String {
    Engine::default().execute(source).unwrap_err()
}

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_roi_legacy.json")).unwrap()
}

#[test]
fn construct_all_seven_classes_and_round_trip_position() {
    let cases = [
        ("imrect", "[10 20 30 40]", "[10 20 30 40]"),
        ("imellipse", "[5 8 20 12]", "[5 8 20 12]"),
        ("impoly", "[1 1; 6 1; 6 5; 1 5]", "[1 1; 6 1; 6 5; 1 5]"),
        ("imline", "[2 3; 9 11]", "[2 3; 9 11]"),
        ("impoint", "[7 9]", "[7 9]"),
        ("imfreehand", "[2 2; 8 2; 8 7; 2 7]", "[2 2; 8 2; 8 7; 2 7]"),
        ("imdistline", "[1 2; 4 6]", "[1 2; 4 6]"),
    ];
    for &(cls, pos, expected) in &cases {
        let mut e = run(&format!("ax = gca; h = {cls}(ax, {pos});"));
        check(
            &mut e,
            &[
                &format!("strcmp(class(h), '{cls}')"),
                &format!("isa(h, '{cls}') && isa(h, 'imroi') && isa(h, 'handle')"),
                "isvalid(h)",
                "h.Parent == ax",
                &format!("isequal(getPosition(h), {expected})"),
                &format!("isequal(h.getPosition(), {expected})"),
                "ismethod(h, 'getPosition') && ismethod(h, 'setPosition')",
                "any(strcmp(methods(h), 'addNewPositionCallback'))",
            ],
        );
    }
    // 2-coordinate constructor forms: impoint(ax, x, y), imline(ax, x, y), imdistline(ax, x, y).
    let mut e = run("ax = gca; \
         p = impoint(ax, 3, 4); \
         l = imline(ax, [1 5], [2 6]); \
         d = imdistline(ax, [0 3], [0 4]);");
    check(
        &mut e,
        &[
            "isequal(getPosition(p), [3 4])",
            "isequal(getPosition(l), [1 2; 5 6])",
            "isequal(getPosition(d), [0 0; 3 4])",
            "isa(d, 'imline') && isa(d, 'imdistline')",
        ],
    );
}

#[test]
fn set_position_fires_callbacks_in_order_and_remove_stops_them() {
    let mut e = run("global log1 log2 order_log; \
         log1 = []; log2 = []; order_log = []; \
         function rec1(p), global log1 order_log; log1 = [log1; p]; order_log(end+1) = 1; end; \
         function rec2(p), global log2 order_log; log2 = [log2; p]; order_log(end+1) = 2; end; \
         ax = gca; \
         h = imrect(ax, [1 2 3 4]); \
         id1 = addNewPositionCallback(h, @rec1); \
         id2 = addNewPositionCallback(h, @rec2); \
         setPosition(h, [10 20 30 40]); \
         removeNewPositionCallback(h, id1); \
         h.setPosition([5 6 7 8]);");
    check(
        &mut e,
        &[
            "id1 ~= id2",
            "isequal(getPosition(h), [5 6 7 8])",
            "isequal(log1, [10 20 30 40])",
            "isequal(log2, [10 20 30 40; 5 6 7 8])",
            "isequal(order_log, [1 2 2])",
        ],
    );
}

#[test]
fn position_constraint_fcn_and_make_constrain_to_rect_fcn() {
    // Rectangle clamping: negative origin, overflow past xmax/ymax, oversized rect.
    let mut e = run("global seen; seen = []; \
         function capture(p), global seen; seen = [seen; p]; end; \
         ax = gca; \
         fcn = makeConstrainToRectFcn('imrect', [0 10], [0 10]); \
         h = imrect(ax, [1 1 4 4], 'PositionConstraintFcn', fcn); \
         addNewPositionCallback(h, @capture); \
         setConstrainedPosition(h, [-3 2 4 4]); \
         p1 = getPosition(h); \
         setConstrainedPosition(h, [8 9 4 4]); \
         p2 = getPosition(h); \
         setConstrainedPosition(h, [-2 -2 20 20]); \
         p3 = getPosition(h); \
         got_fcn = getPositionConstraintFcn(h); \
         p_direct = got_fcn([9 9 3 3]);");
    check(
        &mut e,
        &[
            "isequal(p1, [0 2 4 4])",
            "isequal(p2, [6 6 4 4])",
            "isequal(p3, [0 0 10 10])",
            "isequal(p_direct, [7 7 3 3])",
            "isequal(seen, [0 2 4 4; 6 6 4 4; 0 0 10 10])",
        ],
    );

    // Point, ellipse, line, and polygon constraints.
    let mut e = run("ax = gca; \
         hp = impoint(ax, [5 5]); \
         setPositionConstraintFcn(hp, makeConstrainToRectFcn('impoint', [0 10], [2 8])); \
         setConstrainedPosition(hp, [-5 20]); \
         he = imellipse(ax, [1 1 2 2]); \
         setPositionConstraintFcn(he, makeConstrainToRectFcn('imellipse', [0 10], [0 10])); \
         setConstrainedPosition(he, [9 8 4 5]); \
         hl = imline(ax, [1 1; 3 3]); \
         setPositionConstraintFcn(hl, makeConstrainToRectFcn('imline', [0 10], [0 10])); \
         setConstrainedPosition(hl, [8 2; 12 4]); \
         hpoly = impoly(ax, [1 1; 4 1; 4 4]); \
         setPositionConstraintFcn(hpoly, makeConstrainToRectFcn('impoly', [0 10], [0 10])); \
         setConstrainedPosition(hpoly, [-2 -1; 1 -1; 1 2]);");
    check(
        &mut e,
        &[
            "isequal(getPosition(hp), [0 8])",
            "isequal(getPosition(he), [6 5 4 5])",
            "isequal(getPosition(hl), [6 2; 10 4])",
            "isequal(getPosition(hpoly), [0 0; 3 0; 3 3])",
        ],
    );

    // Default constraint function is identity.
    let mut e = run("h = imrect(gca, [1 2 3 4]); f = getPositionConstraintFcn(h);");
    check(&mut e, &["isequal(f([9 8 7 6]), [9 8 7 6])"]);
}

#[test]
fn color_resizable_aspect_vertices_closed_and_delete() {
    let mut e = run("ax = gca; \
         r = imrect(ax, [2 3 4 5]); \
         setColor(r, 'r'); \
         setResizable(r, false); \
         setFixedAspectRatioMode(r, true); \
         el = imellipse(ax, [10 20 8 4]); \
         v = getVertices(el); \
         poly = impoly(ax, [1 1; 5 1; 5 5], 'Closed', false); \
         c0 = getClosed(poly); \
         setClosed(poly, true); \
         c1 = getClosed(poly); \
         delete(r);");
    check(
        &mut e,
        &[
            "~isvalid(r)",
            "isvalid(el) && isvalid(poly)",
            "size(v, 1) >= 20 && size(v, 2) == 2",
            "abs(min(v(:,1)) - 10) < 1e-12 && abs(max(v(:,1)) - 18) < 1e-12",
            "abs(min(v(:,2)) - 20) < 1e-12 && abs(max(v(:,2)) - 24) < 1e-12",
            "~c0 && c1",
        ],
    );

    // getColor round-trip before deletion.
    let mut e = run("h = imrect(gca, [1 1 2 2]); setColor(h, [0.2 0.4 0.6]); c = getColor(h);");
    check(&mut e, &["isequal(c, [0.2 0.4 0.6])"]);
}

#[test]
fn create_mask_matches_scikit_image_and_poly2mask_references() {
    // Reference: scikit-image skimage.draw via tool/refs/image/image_roi_legacy.py.
    let data = fixture();
    for case in data["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let ctor = case["ctor"].as_str().unwrap();
        let pos = case["pos"].as_str().unwrap();
        let m = case["m"].as_u64().unwrap() as usize;
        let n = case["n"].as_u64().unwrap() as usize;
        let want: Vec<f64> = (0..n)
            .flat_map(|c| {
                (0..m).map(move |r| {
                    let row = case["mask"][r].as_str().unwrap().as_bytes();
                    if row[c] == b'1' { 1. } else { 0. }
                })
            })
            .collect();

        let mut e = run(&format!(
            "im = imshow(zeros({m}, {n})); \
             h = {ctor}(gca, {pos}); \
             bw1 = createMask(h); \
             bw2 = createMask(h, im); \
             bw3 = createMask(h, {m}, {n});"
        ));
        let got = values(&mut e, "bw1");
        assert_eq!(got, want, "mask mismatch for {name}");
        check(
            &mut e,
            &["isequal(bw1, bw2)", "isequal(bw1, bw3)", "islogical(bw1)"],
        );
    }

    // Direct agreement with poly2mask for impoly.
    let mut e = run("pts = [2.3 2.4; 11.7 3.2; 9.5 10.2; 3.1 8.8]; \
         im = imshow(zeros(12, 14)); \
         h = impoly(gca, pts); \
         bw_roi = createMask(h, im); \
         bw_p2m = poly2mask(pts(:,1), pts(:,2), 12, 14);");
    check(&mut e, &["isequal(bw_roi, bw_p2m)"]);

    // impoint does not define createMask.
    let err = error("imshow(zeros(10,10)); h = impoint(gca, [3 4]); createMask(h);");
    assert!(
        err.contains("createMask is not defined for impoint"),
        "unexpected error: {err}"
    );
}

#[test]
fn imdistline_distance_angle_and_label_handle() {
    // Formulas:
    //   distance = hypot(x2 - x1, y2 - y1)
    //   angle    = mod(atan2d(y2 - y1, x2 - x1), 180) in [0, 180)
    // Hand-computed exact values:
    //   (0,0)->(3,4): dist = 5, angle = atan2d(4, 3) = 53.13010235415598 deg
    //   (1,2)->(6,2): dist = 5, angle = 0 deg (horizontal)
    //   (6,2)->(1,2): dist = 5, angle = 0 deg (horizontal reversed)
    //   (2,1)->(2,6): dist = 5, angle = 90 deg (vertical)
    //   (0,0)->(4,4): dist = 4*sqrt(2), angle = 45 deg
    //   (0,4)->(4,0): dist = 4*sqrt(2), angle = 135 deg
    let mut e = run("ax = gca; \
         d1 = imdistline(ax, [0 3], [0 4]); \
         d2 = imdistline(ax, [1 6], [2 2]); \
         d3 = imdistline(ax, [6 1], [2 2]); \
         d4 = imdistline(ax, [2 2], [1 6]); \
         d5 = imdistline(ax, [0 4], [0 4]); \
         d6 = imdistline(ax, [0 4], [4 0]);");
    check(
        &mut e,
        &[
            "abs(getDistance(d1) - 5) < 1e-12",
            "abs(getAngleFromHorizontal(d1) - atan2d(4, 3)) < 1e-12",
            "abs(getDistance(d2) - 5) < 1e-12 && abs(getAngleFromHorizontal(d2)) < 1e-12",
            "abs(getDistance(d3) - 5) < 1e-12 && abs(getAngleFromHorizontal(d3)) < 1e-12",
            "abs(getDistance(d4) - 5) < 1e-12 && abs(getAngleFromHorizontal(d4) - 90) < 1e-12",
            "abs(getDistance(d5) - 4*sqrt(2)) < 1e-12 && abs(getAngleFromHorizontal(d5) - 45) < 1e-12",
            "abs(getDistance(d6) - 4*sqrt(2)) < 1e-12 && abs(getAngleFromHorizontal(d6) - 135) < 1e-12",
        ],
    );

    // Label handle, formatter, visibility, live update on setPosition, and cleanup on delete.
    let mut e = run("ax = gca; \
         d = imdistline(ax, [0 3], [0 4]); \
         lbl = getLabelHandle(d); \
         s0 = get(lbl, 'String'); \
         setLabelTextFormatter(d, '%02.0f px'); \
         s1 = get(lbl, 'String'); \
         setPosition(d, [0 6], [0 8]); \
         s2 = get(lbl, 'String'); \
         setLabelVisible(d, false); \
         v0 = get(lbl, 'Visible'); \
         setLabelVisible(d, true); \
         v1 = get(lbl, 'Visible'); \
         delete(d);");
    check(
        &mut e,
        &[
            "strcmp(s0, '5.00')",
            "strcmp(s1, '05 px')",
            "strcmp(s2, '10 px')",
            "strcmp(v0, 'off')",
            "strcmp(v1, 'on')",
            "~isvalid(d) && ~isvalid(lbl)",
        ],
    );
}

#[test]
fn interactive_forms_error_clearly_in_headless_host() {
    for ctor in [
        "imrect",
        "imellipse",
        "impoly",
        "imline",
        "impoint",
        "imfreehand",
        "imdistline",
    ] {
        let err = error(&format!("{ctor}()"));
        assert!(
            err.contains("interactive ROI drawing needs the desktop figure"),
            "{ctor}(): unexpected error: {err}"
        );
        let err_ax = error(&format!("ax = gca; {ctor}(ax)"));
        assert!(
            err_ax.contains("interactive ROI drawing needs the desktop figure"),
            "{ctor}(ax): unexpected error: {err_ax}"
        );
    }
    let wait_err = error("h = imrect(gca, [1 2 3 4]); wait(h);");
    assert!(
        wait_err.contains("interactive ROI drawing needs the desktop figure"),
        "wait(h): unexpected error: {wait_err}"
    );
}

// Pointer actions use the same headless protocol as tests/figure_pointer.rs.
// Reference: task's interaction contract; translation coordinates also match
// tool/refs/image/figure_pointer.py (NumPy). No numerical kernel is added.
fn pointer_move(
    e: &mut Engine,
    initial: &matrust::plot::RoiObject,
    part: matrust::engine::RoiPart,
    start: [f64; 2],
    end: [f64; 2],
    finished: bool,
) -> matrust::Result<()> {
    use matrust::engine::{
        RoiAction, RoiActionKind, RoiGeometry, RoiPart, apply_roi_action, roi_drag,
    };
    let axes = e.figure.as_ref().unwrap().axes.identity.clone();
    let current = roi_drag(initial, part, start, end, [[0., 100.], [0., 100.]]).unwrap();
    let mut out = Default::default();
    let result = apply_roi_action(
        e,
        RoiAction {
            axes,
            object: initial.identity.clone(),
            kind: RoiActionKind::Move {
                initial: RoiGeometry::of(initial),
                current,
                reshape: part != RoiPart::Body,
                finished,
            },
        },
        &mut out,
    );
    assert!(
        out.output.is_empty(),
        "pointer callback diagnostics: {:?}",
        out.output
    );
    result
}

#[test]
fn pointer_imrect_callbacks_once_per_changed_position_during_drag_and_release() {
    use matrust::engine::RoiPart;
    let mut e = run("h=imrect(gca,[2 3 6 8]);positions=zeros(0,4); \
         addNewPositionCallback(h,@(p)assignin('base','positions',[evalin('base','positions');p]));");
    let initial = e.figure.as_ref().unwrap().axes.extras.rois[0].clone();
    pointer_move(&mut e, &initial, RoiPart::Body, [5., 7.], [6., 8.], false).unwrap();
    check(
        &mut e,
        &[
            "isequal(positions,[3 4 6 8])",
            "isequal(getPosition(h),positions)",
        ],
    );
    pointer_move(&mut e, &initial, RoiPart::Body, [5., 7.], [8., 9.], true).unwrap();
    // The end action can repeat the last preview. It must not notify twice.
    pointer_move(&mut e, &initial, RoiPart::Body, [5., 7.], [8., 9.], true).unwrap();
    check(
        &mut e,
        &[
            "isequal(positions,[3 4 6 8;5 5 6 8])",
            "isequal(getPosition(h),[5 5 6 8])",
            "h.Selected",
        ],
    );
}

#[test]
fn pointer_imrect_constraint_clamps_before_callbacks_and_deduplicates_release() {
    use matrust::engine::RoiPart;
    let mut e = run("h=imrect(gca,[2 3 4 4]);positions=zeros(0,4); \
         setPositionConstraintFcn(h,makeConstrainToRectFcn('imrect',[0 10],[0 10])); \
         addNewPositionCallback(h,@(p)assignin('base','positions',[evalin('base','positions');p]));");
    let initial = e.figure.as_ref().unwrap().axes.extras.rois[0].clone();
    pointer_move(&mut e, &initial, RoiPart::Body, [4., 5.], [20., 20.], false).unwrap();
    check(
        &mut e,
        &[
            "isequal(getPosition(h),[6 6 4 4])",
            "isequal(positions,[6 6 4 4])",
        ],
    );
    pointer_move(&mut e, &initial, RoiPart::Body, [4., 5.], [25., 25.], true).unwrap();
    check(
        &mut e,
        &[
            "isequal(getPosition(h),[6 6 4 4])",
            "isequal(positions,[6 6 4 4])",
        ],
    );
}

#[test]
fn pointer_legacy_shapes_use_get_position_coordinates_for_move_and_reshape() {
    use matrust::engine::RoiPart;
    // Reference: existing legacy getPosition protocol and rectangle/point/path
    // coordinates in the NumPy figure_pointer fixture. Each final action repeats
    // a preview and must deliver exactly one callback, with the stored position.
    for (class, position, part, start, end, expected) in [
        (
            "imellipse",
            "[2 3 6 8]",
            RoiPart::Body,
            [5., 7.],
            [8., 9.],
            "[5 5 6 8]",
        ),
        (
            "impoly",
            "[2 2;8 2;5 8]",
            RoiPart::Vertex(1),
            [8., 2.],
            [10., 4.],
            "[2 2;10 4;5 8]",
        ),
        (
            "imline",
            "[2 3;8 9]",
            RoiPart::Vertex(1),
            [8., 9.],
            [10., 11.],
            "[2 3;10 11]",
        ),
        (
            "imfreehand",
            "[2 2;8 2;5 8]",
            RoiPart::Body,
            [5., 4.],
            [8., 6.],
            "[5 4;11 4;8 10]",
        ),
        (
            "impoint",
            "[2 3]",
            RoiPart::Body,
            [2., 3.],
            [5., 7.],
            "[5 7]",
        ),
        (
            "imrect",
            "[2 3 6 8]",
            RoiPart::Edge(1),
            [8., 7.],
            [10., 7.],
            "[2 3 8 8]",
        ),
    ] {
        let mut e = run(&format!(
            "h={class}(gca,{position});received=zeros(0,size(getPosition(h),2)); \
             addNewPositionCallback(h,@(p)assignin('base','received',[evalin('base','received');p]));"
        ));
        let initial = e.figure.as_ref().unwrap().axes.extras.rois[0].clone();
        pointer_move(&mut e, &initial, part, start, end, false).unwrap();
        pointer_move(&mut e, &initial, part, start, end, true).unwrap();
        check(
            &mut e,
            &[
                "size(received,1)==size(getPosition(h),1)",
                &format!("isequal(getPosition(h),{expected})"),
                &format!("isequal(received,{expected})"),
            ],
        );
    }
}

#[test]
fn pointer_legacy_edge_resize_is_constrained_before_notification() {
    use matrust::engine::RoiPart;
    let mut e = run("h=imrect(gca,[2 3 6 4]);positions=zeros(0,4); \
         setPositionConstraintFcn(h,makeConstrainToRectFcn('imrect',[0 10],[0 10])); \
         addNewPositionCallback(h,@(p)assignin('base','positions',[evalin('base','positions');p]));");
    let initial = e.figure.as_ref().unwrap().axes.extras.rois[0].clone();
    pointer_move(
        &mut e,
        &initial,
        RoiPart::Edge(1),
        [8., 5.],
        [20., 5.],
        true,
    )
    .unwrap();
    // makeConstrainToRectFcn shrinks an oversized width to 10 and shifts x to 0.
    check(
        &mut e,
        &[
            "isequal(getPosition(h),[0 3 10 4])",
            "isequal(positions,[0 3 10 4])",
        ],
    );
}

#[test]
fn pointer_imdistline_endpoint_constraint_refreshes_distance_and_label() {
    use matrust::engine::RoiPart;
    // Reference: the 3-4-5 triangle from the existing imdistline test scaled by
    // two, plus its midpoint formula. Labels use sprintf formatting.
    let mut e = run(
        "h=imdistline(gca,[0 0;3 4]);setLabelTextFormatter(h,'%.1f px'); \
         setPositionConstraintFcn(h,makeConstrainToRectFcn('imline',[0 6],[0 8])); \
         received=zeros(0,2); \
         addNewPositionCallback(h,@(p)assignin('base','received',[evalin('base','received');p]));",
    );
    let initial = e.figure.as_ref().unwrap().axes.extras.rois[0].clone();
    pointer_move(
        &mut e,
        &initial,
        RoiPart::Vertex(1),
        [3., 4.],
        [6., 8.],
        false,
    )
    .unwrap();
    check(
        &mut e,
        &[
            "getDistance(h)==10",
            "strcmp(get(getLabelHandle(h),'String'),'10.0 px')",
            "isequal(get(getLabelHandle(h),'Position'),[3 4 0])",
        ],
    );
    pointer_move(
        &mut e,
        &initial,
        RoiPart::Vertex(1),
        [3., 4.],
        [9., 12.],
        true,
    )
    .unwrap();
    check(
        &mut e,
        &[
            "size(received,1)==2",
            "isequal(received,[0 0;6 8])",
            "isequal(getPosition(h),received)",
            "getDistance(h)==10",
            "strcmp(get(getLabelHandle(h),'String'),'10.0 px')",
            "isequal(get(getLabelHandle(h),'Position'),[3 4 0])",
        ],
    );
}

#[test]
fn pointer_invalid_legacy_constraint_leaves_geometry_and_callbacks_untouched() {
    use matrust::engine::RoiPart;
    let mut e = run(
        "h=imrect(gca,[2 3 6 8]);called=0;setPositionConstraintFcn(h,@(p)[NaN 0 1 1]); \
         addNewPositionCallback(h,@(p)assignin('base','called',1));",
    );
    let initial = e.figure.as_ref().unwrap().axes.extras.rois[0].clone();
    assert!(pointer_move(&mut e, &initial, RoiPart::Body, [5., 7.], [8., 9.], true).is_err());
    check(&mut e, &["isequal(getPosition(h),[2 3 6 8])", "called==0"]);
}

#[test]
fn pointer_images_roi_rectangle_keeps_moving_and_moved_events() {
    use matrust::engine::RoiPart;
    let mut e = run(
        "h=images.roi.Rectangle(gca,'Position',[2 3 6 8]);moving=zeros(0,8);moved=zeros(0,8); \
         addlistener(h,'MovingROI',@(s,ev)assignin('base','moving',[evalin('base','moving');ev.PreviousPosition ev.CurrentPosition])); \
         addlistener(h,'ROIMoved',@(s,ev)assignin('base','moved',[evalin('base','moved');ev.PreviousPosition ev.CurrentPosition]));",
    );
    let initial = e.figure.as_ref().unwrap().axes.extras.rois[0].clone();
    pointer_move(&mut e, &initial, RoiPart::Body, [5., 7.], [8., 9.], false).unwrap();
    check(
        &mut e,
        &["isequal(moving,[2 3 6 8 5 5 6 8])", "isempty(moved)"],
    );
    pointer_move(&mut e, &initial, RoiPart::Body, [5., 7.], [8., 9.], true).unwrap();
    check(
        &mut e,
        &[
            "isequal(h.Position,[5 5 6 8])",
            "isequal(moving,[2 3 6 8 5 5 6 8])",
            "isequal(moved,[2 3 6 8 5 5 6 8])",
        ],
    );
}

#[test]
fn pointer_imoverview_detail_rectangle_drag_pans_target_during_move_and_release() {
    use matrust::engine::RoiPart;
    // Reference: task's interactive overview contract. Translation preserves a
    // 20-by-20 viewport; axes limits equal [origin, origin + extent].
    let mut e = run(
        "f=figure;img=imshow(zeros(100));target=gca;set(target,'XLim',[10 30],'YLim',[20 40]); \
         ov=imoverview(img);api=iptgetapi(ov);h=api.getDetailRectHandle();",
    );
    let initial = e.figure.as_ref().unwrap().axes.extras.rois[0].clone();
    pointer_move(
        &mut e,
        &initial,
        RoiPart::Body,
        [20., 30.],
        [25., 37.],
        false,
    )
    .unwrap();
    check(
        &mut e,
        &[
            "isequal(get(target,'XLim'),[15 35])",
            "isequal(get(target,'YLim'),[27 47])",
        ],
    );
    pointer_move(
        &mut e,
        &initial,
        RoiPart::Body,
        [20., 30.],
        [28., 40.],
        true,
    )
    .unwrap();
    check(
        &mut e,
        &[
            "isequal(h.Position,[18 30 20 20])",
            "isequal(get(target,'XLim'),[18 38])",
            "isequal(get(target,'YLim'),[30 50])",
        ],
    );
}
