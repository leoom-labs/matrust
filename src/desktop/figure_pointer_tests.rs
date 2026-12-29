//! Inject real egui events while the desktop worker is blocked on figure input.
use super::*;
use egui_plot::{PlotPoint, PlotTransform};
fn frame_viewport(
    app: &mut Workspace,
    ctx: &egui::Context,
    target: egui::ViewportId,
    events: Vec<egui::Event>,
    close_target: bool,
) -> egui::FullOutput {
    let mut root_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440., 900.),
        )),
        events: if target == egui::ViewportId::ROOT {
            events.clone()
        } else {
            Vec::new()
        },
        ..Default::default()
    };
    if close_target && target == egui::ViewportId::ROOT {
        root_input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events = vec![egui::ViewportEvent::Close];
    }
    let output = crate::headless::run(ctx, root_input, |ui| app.ui(ui));
    for (id, child) in &output.viewport_output {
        if let Some(callback) = &child.viewport_ui_cb {
            let mut input = egui::RawInput {
                viewport_id: *id,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440., 900.),
                )),
                events: if *id == target {
                    events.clone()
                } else {
                    Vec::new()
                },
                ..Default::default()
            };
            let info = input.viewports.entry(*id).or_default();
            info.parent = Some(egui::ViewportId::ROOT);
            if close_target && *id == target {
                info.events = vec![egui::ViewportEvent::Close];
            }
            crate::headless::run(ctx, input, |ui| callback(ui));
        }
    }
    output
}

fn frame(app: &mut Workspace, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    frame_viewport(app, ctx, egui::ViewportId::ROOT, events, false)
}
fn start(code: &str) -> (Workspace, egui::Context, tempfile::TempDir) {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = Workspace::with_context(ctx.clone(), true);
    app.folder = dir.path().into();
    app.run(code.into());
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        frame(&mut app, &ctx, vec![]);
        if ctx
            .data(|d| d.get_temp::<PlotTransform>(egui::Id::new("figure_pointer_transform")))
            .is_some()
        {
            break;
        }
        assert!(
            app.busy,
            "worker ended before pointer request: {:?}",
            app.console
        );
        assert!(
            Instant::now() < deadline,
            "pointer request not painted: {:?}",
            app.console
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
    }
    (app, ctx, dir)
}
fn transform(ctx: &egui::Context) -> PlotTransform {
    ctx.data(|d| d.get_temp(egui::Id::new("figure_pointer_transform")))
        .unwrap()
}
fn click(app: &mut Workspace, ctx: &egui::Context, xy: [f64; 2], button: egui::PointerButton) {
    let pos = transform(ctx).position_from_point(&PlotPoint::new(xy[0], xy[1]));
    for pressed in [true, false] {
        frame(
            app,
            ctx,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}
fn key(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}
fn finish(app: &mut Workspace, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while app.busy && Instant::now() < deadline {
        frame(app, ctx, vec![]);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!app.busy, "worker did not finish: {:?}", app.console);
}
fn near(app: &Workspace, name: &str, expected: &[f64]) {
    let actual = app
        .variables
        .get(name)
        .unwrap_or_else(|| panic!("{name}: {:?}", app.console));
    assert_eq!(
        actual.as_numeric().unwrap().data().len(),
        expected.len(),
        "{name}: {:?}",
        app.console
    );
    for (a, b) in actual.as_numeric().unwrap().data().iter().zip(expected) {
        assert!((a - b).abs() < 1e-4, "{name}: {a} != {b}");
    }
}
#[test]
fn ginput_three_clicks_image_world_coordinates_and_buttons() {
    // Linear pixel/world mapping and reversed image YDir, independent expected coordinates.
    let (mut app, ctx, _dir) = start("image([10 30],[100 200],zeros(2));[x,y,b]=ginput(3);");
    for (point, button) in [
        ([15., 125.], egui::PointerButton::Primary),
        ([20., 150.], egui::PointerButton::Middle),
        ([25., 175.], egui::PointerButton::Secondary),
    ] {
        click(&mut app, &ctx, point, button);
    }
    finish(&mut app, &ctx);
    near(&app, "x", &[15., 20., 25.]);
    near(&app, "y", &[125., 150., 175.]);
    near(&app, "b", &[1., 2., 3.]);
}
#[test]
fn ginput_escape_cancels_and_enter_ends_early() {
    let (mut app, ctx, _dir) = start("image(zeros(2));[x,y,b]=ginput(3);");
    click(&mut app, &ctx, [1., 1.], egui::PointerButton::Primary);
    frame(&mut app, &ctx, vec![key(egui::Key::Escape)]);
    finish(&mut app, &ctx);
    near(&app, "x", &[]);
    near(&app, "y", &[]);
    near(&app, "b", &[]);
    let (mut app, ctx, _dir) = start("image(zeros(2));[x,y,b]=ginput;");
    click(&mut app, &ctx, [1.5, 1.5], egui::PointerButton::Primary);
    frame(&mut app, &ctx, vec![key(egui::Key::Enter)]);
    finish(&mut app, &ctx);
    near(&app, "x", &[1.5]);
    near(&app, "b", &[1.]);
}
#[test]
fn ginput_text_uses_char_code_and_log_axis_inverse() {
    let (mut app, ctx, _dir) = start("semilogx([1 100],[0 10]);[x,y,b]=ginput(1);");
    let pos = transform(&ctx).position_from_point(&PlotPoint::new(1., 5.));
    frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::PointerMoved(pos),
            key(egui::Key::A),
            egui::Event::Text("A".into()),
        ],
    );
    finish(&mut app, &ctx);
    near(&app, "x", &[10.]);
    near(&app, "y", &[5.]);
    near(&app, "b", &[65.]);
}
#[test]
fn waitforbuttonpress_distinguishes_mouse_and_keyboard() {
    let (mut app, ctx, _dir) = start("image(zeros(2));k=waitforbuttonpress;");
    click(&mut app, &ctx, [1.5, 1.5], egui::PointerButton::Secondary);
    finish(&mut app, &ctx);
    near(&app, "k", &[0.]);
    let (mut app, ctx, _dir) = start("image(zeros(2));k=waitforbuttonpress;");
    let pos = transform(&ctx).position_from_point(&PlotPoint::new(1.5, 1.5));
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(pos), key(egui::Key::Enter)],
    );
    finish(&mut app, &ctx);
    near(&app, "k", &[1.]);
}

fn drag(app: &mut Workspace, ctx: &egui::Context, a: [f64; 2], b: [f64; 2]) {
    let t = transform(ctx);
    let a = t.position_from_point(&PlotPoint::new(a[0], a[1]));
    let b = t.position_from_point(&PlotPoint::new(b[0], b[1]));
    frame(
        app,
        ctx,
        vec![
            egui::Event::PointerMoved(a),
            egui::Event::PointerButton {
                pos: a,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    frame(app, ctx, vec![egui::Event::PointerMoved(a.lerp(b, 0.5))]);
    frame(
        app,
        ctx,
        vec![
            egui::Event::PointerMoved(b),
            egui::Event::PointerButton {
                pos: b,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
}
#[test]
fn drawrectangle_drag_returns_position_without_panning() {
    let (mut app, ctx, _dir) =
        start("image([0 10],[0 10],zeros(2));r=drawrectangle; p=r.Position;");
    drag(&mut app, &ctx, [2., 3.], [7., 9.]);
    finish(&mut app, &ctx);
    near(&app, "p", &[2., 3., 5., 6.]);
}
#[test]
fn polygon_clicks_enter_and_freehand_drag() {
    let (mut app, ctx, _dir) = start("image([0 10],[0 10],zeros(2));r=drawpolygon; p=r.Position;");
    for xy in [[2., 2.], [8., 2.], [5., 8.]] {
        click(&mut app, &ctx, xy, egui::PointerButton::Primary);
    }
    frame(&mut app, &ctx, vec![key(egui::Key::Enter)]);
    finish(&mut app, &ctx);
    near(&app, "p", &[2., 8., 5., 2., 2., 8.]);
    let (mut app, ctx, _dir) = start("image([0 10],[0 10],zeros(2));r=drawfreehand; p=r.Position;");
    drag(&mut app, &ctx, [2., 3.], [8., 9.]);
    finish(&mut app, &ctx);
    let p = app.variables["p"].as_numeric().unwrap().data();
    assert!(p.len() >= 6);
    assert!((p[0] - 2.).abs() < 1e-4);
    assert!((p[p.len() - 1] - 9.).abs() < 1e-4);
}
#[test]
fn point_crosshair_line_circle_ellipse_and_assisted_are_drawable() {
    for name in ["drawpoint", "drawcrosshair"] {
        let (mut app, ctx, _dir) = start(&format!(
            "image([0 10],[0 10],zeros(2));r={name};p=r.Position;"
        ));
        click(&mut app, &ctx, [3., 4.], egui::PointerButton::Primary);
        finish(&mut app, &ctx);
        near(&app, "p", &[3., 4.]);
    }
    for (name, query, expected) in [
        ("drawline", "r.Position", vec![2., 8., 3., 9.]),
        (
            "drawcircle",
            "[r.Center r.Radius]",
            vec![2., 3., 72_f64.sqrt()],
        ),
        ("drawellipse", "[r.Center r.SemiAxes]", vec![5., 6., 3., 3.]),
    ] {
        let (mut app, ctx, _dir) = start(&format!(
            "image([0 10],[0 10],zeros(2));r={name};p={query};"
        ));
        drag(&mut app, &ctx, [2., 3.], [8., 9.]);
        finish(&mut app, &ctx);
        near(&app, "p", &expected);
    }
    let (mut app, ctx, _dir) = start("image([0 10],[0 10],zeros(2));r=drawassisted;p=r.Position;");
    drag(&mut app, &ctx, [2., 3.], [8., 9.]);
    finish(&mut app, &ctx);
    assert!(app.variables["p"].as_numeric().unwrap().data().len() >= 6);
}

#[test]
fn polyline_double_click_finishes_without_duplicate_vertex() {
    let (mut app, ctx, _dir) = start("image([0 10],[0 10],zeros(2));r=drawpolyline;p=r.Position;");
    click(&mut app, &ctx, [2., 2.], egui::PointerButton::Primary);
    click(&mut app, &ctx, [8., 8.], egui::PointerButton::Primary);
    click(&mut app, &ctx, [8., 8.], egui::PointerButton::Primary);
    finish(&mut app, &ctx);
    near(&app, "p", &[2., 8., 2., 8.]);
}
#[test]
fn draw_on_explicit_other_figure_reveals_requested_axes() {
    let (mut app, ctx, _dir) = start(
        "figure(1);image([0 10],[0 10],zeros(2));a=gca;figure(2);image(zeros(2));r=drawrectangle(a);p=r.Position;",
    );
    assert_eq!(app.current_figure, 1);
    drag(&mut app, &ctx, [2., 3.], [8., 9.]);
    finish(&mut app, &ctx);
    near(&app, "p", &[2., 3., 6., 6.]);
    assert_eq!(app.all_figures[&1].axes.extras.rois.len(), 1);
    assert!(app.all_figures[&2].axes.extras.rois.is_empty());
}
#[test]
fn stop_cancels_blocked_worker_and_discards_pointer_request() {
    let (mut app, ctx, _dir) = start("image(zeros(2));[x,y,b]=ginput(3);after_pick=1;");
    app.stop_work();
    finish(&mut app, &ctx);
    assert!(!app.variables.contains_key("after_pick"));
    assert!(!figure_pointer::active(
        &ctx,
        &app.figure.as_ref().unwrap().axes
    ));
}

fn idle(code: &str) -> (Workspace, egui::Context, tempfile::TempDir) {
    idle_in_context(code, egui::Context::default())
}
fn idle_in_context(
    code: &str,
    ctx: egui::Context,
) -> (Workspace, egui::Context, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut app = Workspace::with_context(ctx.clone(), true);
    app.folder = dir.path().into();
    app.run(code.into());
    finish(&mut app, &ctx);
    for _ in 0..4 {
        frame(&mut app, &ctx, vec![]);
    }
    (app, ctx, dir)
}
fn settle(app: &mut Workspace, ctx: &egui::Context) {
    for _ in 0..4 {
        frame(app, ctx, vec![]);
        finish(app, ctx);
    }
}
#[test]
fn roi_idle_rectangle_drag_is_worker_owned_and_moved_event_fires_once() {
    // Expected translation is the same NumPy vector arithmetic fixture as engine tests.
    let (mut app, ctx, _dir) = idle(
        "image([0 20],[0 20],zeros(2));r=drawrectangle('Position',[2 3 6 8]);moves=zeros(0,8);addlistener(r,'ROIMoved',@(s,e)assignin('base','moves',[evalin('base','moves');e.PreviousPosition e.CurrentPosition]));",
    );
    drag(&mut app, &ctx, [5., 7.], [8., 9.]);
    settle(&mut app, &ctx);
    app.run(
        "p=r.Position;move_count=size(moves,1);previous=moves(1,1:4);current=moves(1,5:8);".into(),
    );
    finish(&mut app, &ctx);
    near(&app, "p", &[5., 5., 6., 8.]);
    near(&app, "move_count", &[1.]);
    near(&app, "previous", &[2., 3., 6., 8.]);
    near(&app, "current", &[5., 5., 6., 8.]);
}
#[test]
fn roi_polygon_vertex_reshape_and_none_blocks_drag() {
    for mode in ["all", "none"] {
        let (mut app, ctx, _dir) = idle(&format!(
            "image([0 20],[0 20],zeros(2));r=drawpolygon('Position',[2 2;8 2;5 8],'InteractionsAllowed','{mode}');"
        ));
        drag(&mut app, &ctx, [8., 2.], [10., 4.]);
        settle(&mut app, &ctx);
        app.run("p=r.Position;".into());
        finish(&mut app, &ctx);
        near(
            &app,
            "p",
            if mode == "all" {
                &[2., 10., 5., 2., 4., 8.]
            } else {
                &[2., 8., 5., 2., 2., 8.]
            },
        );
    }
}
#[test]
fn roi_wait_double_click_and_delete_callbacks() {
    let (mut app, ctx, _dir) = start(
        "image([0 20],[0 20],zeros(2));r=drawrectangle('Position',[2 3 6 8]);wait(r);after_wait=1;",
    );
    click(&mut app, &ctx, [5., 7.], egui::PointerButton::Primary);
    for _ in 0..12 {
        frame(&mut app, &ctx, vec![]);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(app.busy);
    click(&mut app, &ctx, [5., 7.], egui::PointerButton::Primary);
    finish(&mut app, &ctx);
    near(&app, "after_wait", &[1.]);
    let (mut app, ctx, _dir) = idle(
        "image([0 20],[0 20],zeros(2));r=drawrectangle('Position',[2 3 6 8]);addlistener(r,'DeletingROI',@(s,e)disp(e.EventName));r.Selected=true;",
    );
    click(&mut app, &ctx, [5., 7.], egui::PointerButton::Primary);
    settle(&mut app, &ctx);
    frame(&mut app, &ctx, vec![key(egui::Key::Delete)]);
    settle(&mut app, &ctx);
    assert!(app.figure.as_ref().unwrap().axes.extras.rois.is_empty());
    assert_eq!(
        app.console
            .iter()
            .filter(|s| s.trim() == "DeletingROI")
            .count(),
        1,
        "{:?}",
        app.console
    );
}
#[test]
fn roi_begin_drawing_from_point_preserves_anchor() {
    let (mut app, ctx, _dir) = start(
        "image([0 20],[0 20],zeros(2));r=images.roi.Rectangle;beginDrawingFromPoint(r,[2 3]);p=r.Position;",
    );
    drag(&mut app, &ctx, [5., 6.], [8., 9.]);
    finish(&mut app, &ctx);
    near(&app, "p", &[2., 3., 6., 6.]);
}

#[test]
fn roi_shape_handles_and_interactive_deletion_restriction() {
    // Coordinates derived with the independent NumPy fixture generator.
    for (create, a, b, query, expected) in [
        (
            "r=drawrectangle('Position',[2 3 6 8]);",
            [8., 7.],
            [10., 7.],
            "r.Position",
            vec![2., 3., 8., 8.],
        ),
        (
            "r=drawcircle('Center',[5 5],'Radius',2);",
            [7., 5.],
            [9., 5.],
            "[r.Center r.Radius]",
            vec![5., 5., 4.],
        ),
        (
            "r=drawellipse('Center',[5 5],'SemiAxes',[2 1]);",
            [7., 5.],
            [9., 5.],
            "[r.Center r.SemiAxes]",
            vec![5., 5., 4., 1.],
        ),
        (
            "r=drawline('Position',[2 3;8 9]);",
            [8., 9.],
            [10., 11.],
            "r.Position",
            vec![2., 10., 3., 11.],
        ),
        (
            "r=drawpoint('Position',[2 3]);",
            [2., 3.],
            [5., 7.],
            "r.Position",
            vec![5., 7.],
        ),
    ] {
        let (mut app, ctx, _dir) = idle(&format!("image([0 20],[0 20],zeros(2));{create}"));
        drag(&mut app, &ctx, a, b);
        settle(&mut app, &ctx);
        app.run(format!("p={query};"));
        finish(&mut app, &ctx);
        near(&app, "p", &expected);
    }
    let (mut app, ctx, _dir) = idle(
        "image([0 20],[0 20],zeros(2));r=drawrectangle('Position',[2 3 6 8],'Deletable',false,'Selected',true);",
    );
    click(&mut app, &ctx, [5., 7.], egui::PointerButton::Primary);
    settle(&mut app, &ctx);
    frame(&mut app, &ctx, vec![key(egui::Key::Delete)]);
    settle(&mut app, &ctx);
    assert_eq!(app.figure.as_ref().unwrap().axes.extras.rois.len(), 1);
    app.run("delete(r);".into());
    finish(&mut app, &ctx);
    assert!(app.figure.as_ref().unwrap().axes.extras.rois.is_empty());
}
#[test]
fn roi_wait_allows_drag_then_returns_on_deletion() {
    let (mut app, ctx, _dir) = start(
        "image([0 20],[0 20],zeros(2));r=drawrectangle('Position',[2 3 6 8]);addlistener(r,'ROIMoved',@(s,e)assignin('base','moved',e));addlistener(r,'DeletingROI',@(s,e)disp(e.EventName));wait(r);finished=1;",
    );
    drag(&mut app, &ctx, [5., 7.], [8., 9.]);
    for _ in 0..15 {
        frame(&mut app, &ctx, vec![]);
        std::thread::sleep(Duration::from_millis(2));
    }
    frame(&mut app, &ctx, vec![key(egui::Key::Delete)]);
    finish(&mut app, &ctx);
    near(&app, "finished", &[1.]);
    assert!(app.figure.as_ref().unwrap().axes.extras.rois.is_empty());
    assert!(app.variables.contains_key("moved"));
    assert_eq!(
        app.console
            .iter()
            .filter(|s| s.trim() == "DeletingROI")
            .count(),
        1
    );
}

#[test]
fn roi_context_menu_delete_fires_deleting_event() {
    let (mut app, ctx, _dir) = idle(
        "image([0 20],[0 20],zeros(2));r=drawrectangle('Position',[2 3 6 8]);addlistener(r,'DeletingROI',@(s,e)disp(e.EventName));",
    );
    click(&mut app, &ctx, [5., 7.], egui::PointerButton::Secondary);
    settle(&mut app, &ctx);
    let rect = ctx
        .data(|d| d.get_temp::<egui::Rect>(egui::Id::new("roi_delete_button")))
        .unwrap();
    for pressed in [true, false] {
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(rect.center()),
                egui::Event::PointerButton {
                    pos: rect.center(),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    settle(&mut app, &ctx);
    assert!(app.figure.as_ref().unwrap().axes.extras.rois.is_empty());
    assert_eq!(
        app.console
            .iter()
            .filter(|s| s.trim() == "DeletingROI")
            .count(),
        1,
        "{:?}",
        app.console
    );
}

#[test]
fn impixel_rgb_world_image_two_clicks_enter() {
    // Expected values independently generated by NumPy figure_pointer.py.
    let (mut app, ctx, _dir) =
        start("I=reshape(uint8(1:18),2,3,3);image([10 30],[100 200],I);[c,r,P]=impixel;");
    click(&mut app, &ctx, [10., 100.], egui::PointerButton::Primary);
    click(&mut app, &ctx, [30., 200.], egui::PointerButton::Primary);
    frame(&mut app, &ctx, vec![key(egui::Key::Enter)]);
    finish(&mut app, &ctx);
    near(&app, "P", &[1., 6., 7., 12., 13., 18.]);
    near(&app, "c", &[1., 3.]);
    near(&app, "r", &[1., 2.]);
}

#[test]
fn impixel_indexed_backspace_and_double_click() {
    let (mut app, ctx, _dir) = start("[c,r,P]=impixel(uint8([0 1;1 0]),[1 0 .25;0 .5 1]);");
    click(&mut app, &ctx, [1., 1.], egui::PointerButton::Primary);
    click(&mut app, &ctx, [2., 2.], egui::PointerButton::Primary);
    frame(&mut app, &ctx, vec![key(egui::Key::Backspace)]);
    click(&mut app, &ctx, [2., 1.], egui::PointerButton::Primary);
    click(&mut app, &ctx, [2., 1.], egui::PointerButton::Primary);
    finish(&mut app, &ctx);
    near(&app, "P", &[1., 0., 0., 0.5, 0.25, 1.]);
    near(&app, "c", &[1., 2.]);
}

#[test]
fn roipoly_four_clicks_double_click_closed_mask_and_escape() {
    let (mut app, ctx, _dir) = start(
        "[BW,xi,yi]=roipoly(zeros(5));assert(isequal(BW,poly2mask(xi,yi,5,5)));D=double(BW);",
    );
    for p in [[1.5, 1.5], [4.5, 1.5], [4.5, 4.5], [1.5, 4.5], [1.5, 4.5]] {
        click(&mut app, &ctx, p, egui::PointerButton::Primary);
    }
    finish(&mut app, &ctx);
    near(&app, "xi", &[1.5, 4.5, 4.5, 1.5, 1.5]);
    near(&app, "yi", &[1.5, 1.5, 4.5, 4.5, 1.5]);
    // Half-integer edges avoid subpixel tie sensitivity to egui's f32 positions.
    // Expected mask is independently generated by NumPy figure_pointer.py.
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/image/figure_pointer.json"
    ))
    .unwrap();
    let expected: Vec<_> = fixture["polygon_desktop_mask"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    near(&app, "D", &expected);
    let (mut app, ctx, _dir) = start("[x,y,BW,xi,yi]=roipoly(zeros(5));");
    click(&mut app, &ctx, [2., 2.], egui::PointerButton::Primary);
    frame(&mut app, &ctx, vec![key(egui::Key::Escape)]);
    finish(&mut app, &ctx);
    for v in ["x", "y", "BW", "xi", "yi"] {
        near(&app, v, &[]);
    }
}

#[test]
fn impixel_escape_clears_samples() {
    let (mut app, ctx, _dir) = start("[c,r,P]=impixel(ones(2));sz=size(P);");
    click(&mut app, &ctx, [1., 1.], egui::PointerButton::Primary);
    frame(&mut app, &ctx, vec![key(egui::Key::Escape)]);
    finish(&mut app, &ctx);
    near(&app, "P", &[]);
    near(&app, "c", &[]);
    near(&app, "r", &[]);
    near(&app, "sz", &[0., 3.]);
}

#[test]
fn button_down_fcn_fires_on_image_click() {
    // Reference: specified property/event contract; linear world coordinates.
    let (mut app, ctx, _dir) = idle(
        "f=figure;h=image([10 30],[100 200],zeros(2));a=gca;n=0;set(h,'ButtonDownFcn',@(s,e)assignin('base','n',evalin('base','n')+1));",
    );
    click(&mut app, &ctx, [20., 150.], egui::PointerButton::Primary);
    settle(&mut app, &ctx);
    app.run("cp=get(a,'CurrentPoint');normal=double(strcmp(get(f,'SelectionType'),'normal'));fp=get(f,'CurrentPoint');".into());
    finish(&mut app, &ctx);
    near(&app, "n", &[1.]);
    near(&app, "cp", &[20., 20., 150., 150., 0., 0.]);
    near(&app, "normal", &[1.]);
    assert!(
        app.variables["fp"]
            .as_numeric()
            .unwrap()
            .data()
            .iter()
            .all(|v| *v > 0.)
    );
}
#[test]
fn button_hittest_off_and_pickable_none_reach_axes() {
    for property in ["'HitTest','off'", "'PickableParts','none'"] {
        let (mut app, ctx, _dir) = idle(&format!(
            "h=image([10 30],[100 200],zeros(2));a=gca;image_hits=0;axes_hits=0;set(h,{property},'ButtonDownFcn','image_hits=image_hits+1;');set(a,'ButtonDownFcn','axes_hits=axes_hits+1;');"
        ));
        click(&mut app, &ctx, [20., 150.], egui::PointerButton::Primary);
        settle(&mut app, &ctx);
        near(&app, "image_hits", &[0.]);
        near(&app, "axes_hits", &[1.]);
    }
}
#[test]
fn button_window_precedes_object_and_release_uses_cell_callback() {
    let (mut app, ctx, _dir) = idle(
        "f=figure;h=image([10 30],[100 200],zeros(2));order=[];set(f,'WindowButtonDownFcn','order=[order 1];','WindowButtonUpFcn',{@(s,e,k)assignin('base','order',[evalin('base','order') k e.Button e.IntersectionPoint]),3});set(h,'ButtonDownFcn',{@(s,e,k)assignin('base','order',[evalin('base','order') k]),2});",
    );
    click(&mut app, &ctx, [20., 150.], egui::PointerButton::Primary);
    settle(&mut app, &ctx);
    near(&app, "order", &[1., 2., 3., 1., 20., 150., 0.]);
}
#[test]
fn button_right_click_selection_and_event() {
    let (mut app, ctx, _dir) = idle(
        "f=figure;h=image([10 30],[100 200],zeros(2));set(h,'ButtonDownFcn',@(s,e)assignin('base','event',e));",
    );
    click(&mut app, &ctx, [20., 150.], egui::PointerButton::Secondary);
    settle(&mut app, &ctx);
    app.run("alt=double(strcmp(get(f,'SelectionType'),'alt'));button=event.Button;point=event.IntersectionPoint;same=double(isequal(event.Source,h));".into());
    finish(&mut app, &ctx);
    near(&app, "alt", &[1.]);
    near(&app, "button", &[3.]);
    near(&app, "point", &[20., 150., 0.]);
    near(&app, "same", &[1.]);
}
#[test]
fn button_roi_hit_wins_over_underlying_image() {
    let (mut app, ctx, _dir) = idle(
        "f=figure;h=image([0 20],[0 20],zeros(2));r=drawrectangle('Position',[2 3 6 8]);image_hits=0;window_hits=0;set(h,'ButtonDownFcn','image_hits=image_hits+1;');set(f,'WindowButtonDownFcn','window_hits=window_hits+1;');",
    );
    click(&mut app, &ctx, [5., 7.], egui::PointerButton::Primary);
    settle(&mut app, &ctx);
    near(&app, "image_hits", &[0.]);
    near(&app, "window_hits", &[1.]);
}
#[test]
fn button_blocked_ginput_receives_click_without_callbacks() {
    let (mut app, ctx, _dir) = start(
        "f=figure;h=image([10 30],[100 200],zeros(2));n=0;set(h,'ButtonDownFcn','n=n+1;');set(f,'WindowButtonDownFcn','n=n+1;','WindowButtonUpFcn','n=n+1;');[x,y,b]=ginput(1);",
    );
    click(&mut app, &ctx, [20., 150.], egui::PointerButton::Primary);
    settle(&mut app, &ctx);
    near(&app, "n", &[0.]);
    near(&app, "x", &[20.]);
    near(&app, "y", &[150.]);
}
#[test]
fn button_motion_coalesces_multiple_moves_per_repaint() {
    let (mut app, ctx, _dir) = idle(
        "f=figure;image([10 30],[100 200],zeros(2));n=0;set(f,'WindowButtonMotionFcn',@(s,e)assignin('base','n',evalin('base','n')+1));",
    );
    let t = transform(&ctx);
    frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::PointerMoved(t.position_from_point(&PlotPoint::new(15., 125.))),
            egui::Event::PointerMoved(t.position_from_point(&PlotPoint::new(20., 150.))),
        ],
    );
    settle(&mut app, &ctx);
    near(&app, "n", &[1.]);
    app.run("set(f,'WindowButtonMotionFcn',[]);".into());
    finish(&mut app, &ctx);
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(
            t.position_from_point(&PlotPoint::new(25., 175.)),
        )],
    );
    settle(&mut app, &ctx);
    near(&app, "n", &[1.]);
}

#[test]
fn button_hits_line_patch_surface_and_text_in_2d() {
    // Reference: task's hit-object contract, with explicit simple geometry.
    for create in [
        "h=plot([2 8],[2 8]);",
        "h=fill([2 8 8 2],[2 2 8 8],'r');",
        "h=surf([2 8],[2 8],ones(2));view(2);",
        "h=text(5,5,'target');",
    ] {
        let (mut app, ctx, _dir) = idle(&format!(
            "image([0 10],[0 10],zeros(2));hold on;{create}n=0;set(h,'ButtonDownFcn','n=n+1;');"
        ));
        click(&mut app, &ctx, [5., 5.], egui::PointerButton::Primary);
        settle(&mut app, &ctx);
        near(&app, "n", &[1.]);
    }
}
#[test]
fn button_axes_hittest_off_passes_to_figure_and_deleted_target_is_skipped() {
    let (mut app, ctx, _dir) = idle(
        "f=figure;h=image([0 10],[0 10],zeros(2));a=gca;set(h,'HitTest','off');set(a,'HitTest','off');n=0;set(f,'ButtonDownFcn','n=n+1;');",
    );
    click(&mut app, &ctx, [5., 5.], egui::PointerButton::Primary);
    settle(&mut app, &ctx);
    near(&app, "n", &[1.]);
    let (mut app, ctx, _dir) = idle(
        "f=figure;image([0 10],[0 10],zeros(2));hold on;h=plot([2 8],[2 8]);n=0;set(h,'ButtonDownFcn','n=n+1;');set(f,'WindowButtonDownFcn','delete(h);');",
    );
    click(&mut app, &ctx, [5., 5.], egui::PointerButton::Primary);
    settle(&mut app, &ctx);
    near(&app, "n", &[0.]);
}

#[test]
fn button_modifiers_and_double_click_selection() {
    for (button, modifiers, expected) in [
        (
            egui::PointerButton::Primary,
            egui::Modifiers::SHIFT,
            "extend",
        ),
        (egui::PointerButton::Primary, egui::Modifiers::CTRL, "alt"),
        (egui::PointerButton::Middle, egui::Modifiers::NONE, "extend"),
    ] {
        let (mut app, ctx, _dir) = idle("f=figure;image([0 10],[0 10],zeros(2));");
        let pos = transform(&ctx).position_from_point(&PlotPoint::new(5., 5.));
        for pressed in [true, false] {
            frame(
                &mut app,
                &ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers,
                    },
                ],
            );
        }
        settle(&mut app, &ctx);
        app.run(format!(
            "ok=double(strcmp(get(f,'SelectionType'),'{expected}'));"
        ));
        finish(&mut app, &ctx);
        near(&app, "ok", &[1.]);
    }
    let (mut app, ctx, _dir) = idle("f=figure;image([0 10],[0 10],zeros(2));");
    click(&mut app, &ctx, [5., 5.], egui::PointerButton::Primary);
    click(&mut app, &ctx, [5., 5.], egui::PointerButton::Primary);
    settle(&mut app, &ctx);
    app.run("ok=double(strcmp(get(f,'SelectionType'),'open'));".into());
    finish(&mut app, &ctx);
    near(&app, "ok", &[1.]);
}
#[test]
fn button_pickable_all_includes_invisible_image() {
    for (parts, expected) in [("visible", 0.), ("all", 1.)] {
        let (mut app, ctx, _dir) = idle(&format!(
            "h=image([0 10],[0 10],zeros(2));set(h,'Visible','off','PickableParts','{parts}','ButtonDownFcn','n=n+1;');n=0;axis([0 10 0 10]);"
        ));
        click(&mut app, &ctx, [5., 5.], egui::PointerButton::Primary);
        settle(&mut app, &ctx);
        near(&app, "n", &[expected]);
    }
}

#[test]
fn button_window_receives_click_in_figure_margin() {
    let (mut app, ctx, _dir) = idle(
        "f=figure; a=axes('Position',[.3 .3 .4 .4]); n=0; set(f,'WindowButtonDownFcn','n=n+1;');",
    );
    let canvas = ctx
        .data(|d| d.get_temp::<egui::Rect>(egui::Id::new("figure_pointer_canvas")))
        .unwrap();
    let pos = canvas.left_top() + egui::vec2(4., 4.);
    assert!(!transform(&ctx).frame().contains(pos));
    for pressed in [true, false] {
        frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    settle(&mut app, &ctx);
    near(&app, "n", &[1.]);
}

#[test]
fn improfile_three_clicks_enter_and_escape() {
    let (mut app, ctx, _dir) =
        start("I=reshape(1:25,5,5);[cx,cy,c,xi,yi]=improfile(I);c_ref=improfile(I,xi,yi);");
    for p in [[1.5, 1.5], [4.5, 1.5], [4.5, 4.5]] {
        click(&mut app, &ctx, p, egui::PointerButton::Primary);
    }
    frame(&mut app, &ctx, vec![key(egui::Key::Enter)]);
    finish(&mut app, &ctx);
    near(&app, "xi", &[1.5, 4.5, 4.5]);
    near(&app, "yi", &[1.5, 1.5, 4.5]);
    let c_got = app.variables["c"].as_numeric().unwrap().data().to_vec();
    let c_ref = app.variables["c_ref"].as_numeric().unwrap().data().to_vec();
    assert!(!c_got.is_empty());
    assert_eq!(c_got, c_ref);

    let (mut app, ctx, _dir) = start("[cx,cy,c,xi,yi]=improfile(ones(5));");
    click(&mut app, &ctx, [2., 2.], egui::PointerButton::Primary);
    frame(&mut app, &ctx, vec![key(egui::Key::Escape)]);
    finish(&mut app, &ctx);
    for v in ["cx", "cy", "c", "xi", "yi"] {
        near(&app, v, &[]);
    }
}

fn wait_cpselect_ready(app: &mut Workspace, ctx: &egui::Context, picks: usize) -> egui::ViewportId {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        // Require both transforms from the live child, painted after the worker
        // published the preceding picks. Root and child have different layouts.
        let before = app.detached.viewport_of(app.current_figure);
        if let Some(viewport) = before {
            ctx.data_mut(|d| {
                for side in [0u8, 1] {
                    d.remove::<PlotTransform>(egui::Id::new(("cpselect", viewport, side)));
                }
            });
        }
        frame(app, ctx, vec![]);
        if let Some(viewport) = before
            && app.detached.viewport_of(app.current_figure) == Some(viewport)
            && ctx.data(|d| {
                [0u8, 1].into_iter().all(|side| {
                    d.get_temp::<PlotTransform>(egui::Id::new(("cpselect", viewport, side)))
                        .is_some()
                })
            })
        {
            let count = app.all_figures[&app.current_figure]
                .all_axes()
                .map(|(_, axes)| axes.extras.rois.len())
                .sum::<usize>();
            assert_eq!(count, picks);
            return viewport;
        }
        assert!(app.busy, "cpselect worker ended early: {:?}", app.console);
        assert!(
            Instant::now() < deadline,
            "cpselect pointer request not painted after {picks} picks: {:?}",
            app.console
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn cpselect_pairs(batched: bool) {
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let dir = tempfile::tempdir().unwrap();
    let mut app = Workspace::with_context(ctx.clone(), true);
    app.folder = dir.path().into();
    app.run(
        "m = zeros(20, 20); f = zeros(20, 20); [mp, fp] = cpselect(m, f, 'Wait', true);".into(),
    );
    let mut target = wait_cpselect_ready(&mut app, &ctx, 0);
    let mut events = Vec::new();
    let mut picks = [
        (0u8, [4., 5.]),
        (1, [14., 15.]),
        (0, [8., 12.]),
        (1, [18., 6.]),
    ];
    if batched {
        // Fixed image first, opposite to paint order.
        picks.swap(0, 1);
        picks.swap(2, 3);
    }
    for (index, (side, xy)) in picks.into_iter().enumerate() {
        let t: PlotTransform = ctx
            .data(|d| d.get_temp(egui::Id::new(("cpselect", target, side))))
            .unwrap();
        let pos = t.position_from_point(&PlotPoint::new(xy[0], xy[1]));
        events.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            if !batched {
                frame_viewport(&mut app, &ctx, target, std::mem::take(&mut events), false);
            }
        }
        if !batched {
            target = wait_cpselect_ready(&mut app, &ctx, index + 1);
        }
    }
    if batched {
        frame_viewport(&mut app, &ctx, target, events, false);
        target = wait_cpselect_ready(&mut app, &ctx, picks.len());
    }

    frame_viewport(&mut app, &ctx, target, vec![], true);
    finish(&mut app, &ctx);

    // Column-major 2x2: rows [4, 5; 8, 12] and [14, 15; 18, 6]
    near(&app, "mp", &[4.0, 8.0, 5.0, 12.0]);
    near(&app, "fp", &[14.0, 18.0, 15.0, 6.0]);
}

#[test]
fn cpselect_two_click_pairs_and_close_returns_exact_coords() {
    cpselect_pairs(false);
}

#[test]
fn cpselect_four_clicks_in_one_frame_return_both_pairs() {
    cpselect_pairs(true);
}

fn close_pointer_viewport(app: &mut Workspace, ctx: &egui::Context) {
    crate::headless::run(
        ctx,
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440., 900.),
            )),
            viewports: std::iter::once((
                egui::ViewportId::ROOT,
                egui::ViewportInfo {
                    events: vec![egui::ViewportEvent::Close],
                    ..Default::default()
                },
            ))
            .collect(),
            ..Default::default()
        },
        |ui| app.ui(ui),
    );
}

#[test]
fn regression_pointer_viewport_close_completes_ginput_button_and_drag() {
    // Close follows the existing Escape contract: empty input or cancelled drawing.
    for code in [
        "[x,y,b]=ginput(1);",
        "x=waitforbuttonpress;",
        "r=drawrectangle;",
    ] {
        let (mut app, ctx, _dir) = start(&format!("image(zeros(20));{code}"));
        if code.contains("drawrectangle") {
            let pos = transform(&ctx).position_from_point(&PlotPoint::new(4., 5.));
            frame(
                &mut app,
                &ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        close_pointer_viewport(&mut app, &ctx);
        finish(&mut app, &ctx);
        if code.contains("drawrectangle") {
            assert!(!app.variables.contains_key("r"));
            assert!(
                app.console.iter().any(|s| s.contains("cancelled")),
                "{:?}",
                app.console
            );
        } else {
            near(&app, "x", &[]);
        }
    }
}

#[test]
fn regression_engine_close_frame_completes_pending_ginput() {
    let (mut app, ctx, _dir) = start("image(zeros(20));[x,y,b]=ginput(1);");
    // Use a real engine close on the published graphics snapshot, then deliver
    // its frame through the same mailbox as drawnow/engine-side updates.
    let mut engine = matrust::Engine::default();
    engine
        .restore_figures(
            app.current_figure,
            app.all_figures
                .iter()
                .map(|(&id, f)| (id, f.clone()))
                .collect(),
        )
        .unwrap();
    engine.execute("close(gcf);").unwrap();
    *app.worker.frames.lock().unwrap() = Some(matrust::engine::GraphicsFrame {
        figures: engine.figures().map(|(id, f)| (id, f.clone())).collect(),
        figure: engine.figure.clone(),
        current: engine.current_figure,
        ui: Default::default(),
    });
    frame(&mut app, &ctx, vec![egui::Event::PointerGone]);
    finish(&mut app, &ctx);
    near(&app, "x", &[]);
}

#[test]
fn regression_button_callbacks_interrupt_drawnow_and_pause() {
    for pump in ["drawnow", "pause(.001)"] {
        for callback in [
            "set(gcf,'WindowButtonDownFcn','done=true;');",
            "set(h,'ButtonDownFcn','done=true;');",
        ] {
            let (mut app, ctx, _dir) = idle(&format!("h=plot(1:2);{callback}"));
            app.run(format!("done=false;while ~done,{pump};end;finished=1;"));
            frame(&mut app, &ctx, vec![]);
            click(&mut app, &ctx, [1.5, 1.5], egui::PointerButton::Primary);
            finish(&mut app, &ctx); // 15-second deadline; Worker::drop cancels failures
            near(&app, "finished", &[1.]);
        }
    }
}

#[test]
fn regression_marker_only_line_skips_segments_and_unmarked_points() {
    for marker in ["o", "none"] {
        let (mut app, ctx, _dir) = idle(&format!(
            "h=plot([0 10],[0 10],'LineStyle','none','Marker','{marker}');axis([-1 11 -1 11]);line_hits=0;axes_hits=0;set(h,'ButtonDownFcn','line_hits=line_hits+1;');set(gca,'ButtonDownFcn','axes_hits=axes_hits+1;');"
        ));
        click(&mut app, &ctx, [5., 5.], egui::PointerButton::Primary);
        settle(&mut app, &ctx);
        near(&app, "line_hits", &[0.]);
        near(&app, "axes_hits", &[1.]);
        click(&mut app, &ctx, [0., 0.], egui::PointerButton::Primary);
        settle(&mut app, &ctx);
        near(&app, "line_hits", &[if marker == "o" { 1. } else { 0. }]);
    }
}

#[test]
fn regression_cpselect_default_mouse_pairs_export_and_return() {
    for preload in ["", ",[2 3],[4 5]"] {
        let ctx = egui::Context::default();
        // Exercise the native deferred callback. Embedded mode reports the
        // child unavailable, docking and recreating it between pointer frames.
        ctx.set_embed_viewports(false);
        let (mut app, ctx, _dir) =
            idle_in_context(&format!("h=cpselect(zeros(20),zeros(20){preload});"), ctx);
        // Both images must fit in the visible canvas before injecting clicks.
        app.set_mode(modes::Mode::Figures);
        settle(&mut app, &ctx);
        let target = app
            .detached
            .viewport_of(app.current_figure)
            .expect("cpselect should have a detached viewport");
        for (column, xy) in [(0, [8., 9.]), (1, [14., 15.])] {
            let axes = app
                .figure
                .as_ref()
                .unwrap()
                .all_axes()
                .find(|(pos, _)| pos.left == column)
                .unwrap()
                .1;
            let axes_id = axes.identity.clone();
            // A worker publication may replace the scene while a detached
            // viewport is preparing it. The previous transform can still be
            // on screen even when the current frame has no interactive plot.
            // Wait for two fresh paints at the same position before clicking.
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440., 900.));
            let deadline = Instant::now() + Duration::from_secs(15);
            let key = egui::Id::new("figure_pointer_axes");
            type AxisTransforms = Vec<(matrust::ObjectIdentity, PlotTransform)>;
            let mut last = None;
            let pos = loop {
                ctx.data_mut(|d| d.remove::<AxisTransforms>(key));
                frame_viewport(&mut app, &ctx, target, vec![], false);
                let pos = ctx
                    .data(|d| d.get_temp::<AxisTransforms>(key))
                    .and_then(|ts| ts.into_iter().find(|(id, _)| id.same_object(&axes_id)))
                    .map(|(_, t)| t.position_from_point(&PlotPoint::new(xy[0], xy[1])))
                    .filter(|p| screen.contains(*p) && !app.busy && app.detached.capture_ready());
                if let Some(p) = pos
                    && last == Some(p)
                {
                    break p;
                }
                assert!(
                    Instant::now() < deadline,
                    "click target did not settle: {pos:?}"
                );
                last = pos;
                std::thread::sleep(Duration::from_millis(5));
            };
            for pressed in [true, false] {
                frame_viewport(
                    &mut app,
                    &ctx,
                    target,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    false,
                );
            }
            settle(&mut app, &ctx);
        }
        app.run("api=getappdata(h,'api');mp=api.getMovingPoints();fp=api.getFixedPoints();api.exportPoints();".into());
        finish(&mut app, &ctx);
        let (mp, fp): (&[f64], &[f64]) = if preload.is_empty() {
            (&[8., 9.], &[14., 15.])
        } else {
            (&[2., 8., 3., 9.], &[4., 14., 5., 15.])
        };
        near(&app, "mp", mp);
        near(&app, "fp", fp);
        near(&app, "movingPoints", mp);
        near(&app, "fixedPoints", fp);
    }
}

#[test]
fn legacy_imrect_drag_constrains_and_notifies_once_for_clamped_geometry() {
    // Reference: task's pointer contract and makeConstrainToRectFcn. Both the
    // midpoint and the release candidate clamp to [6 6 4 4]. The release and
    // coalesced previews must not duplicate the position callback.
    let (mut app, ctx, _dir) = idle(
        "image([0 20],[0 20],zeros(2));h=imrect(gca,[2 3 4 4]);positions=zeros(0,4); \
         setPositionConstraintFcn(h,makeConstrainToRectFcn('imrect',[0 10],[0 10])); \
         addNewPositionCallback(h,@(p)assignin('base','positions',[evalin('base','positions');p]));",
    );
    drag(&mut app, &ctx, [4., 5.], [16., 17.]);
    settle(&mut app, &ctx);
    app.run("p=getPosition(h);count=size(positions,1);received=positions;".into());
    finish(&mut app, &ctx);
    near(&app, "p", &[6., 6., 4., 4.]);
    near(&app, "count", &[1.]);
    near(&app, "received", &[6., 6., 4., 4.]);
}
