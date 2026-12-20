//! Pointer protocol tests. Behaviour reference: MathWorks ginput and
//! waitforbuttonpress documentation; supplied coordinates are protocol fixtures.
use matrust::engine::{DialogReply, DialogRequest, FigurePointerMode};
use matrust::{Engine, HostIo};
use std::sync::{Arc, Mutex};
struct Host {
    requests: Arc<Mutex<Vec<DialogRequest>>>,
    reply: DialogReply,
}
impl HostIo for Host {
    fn read_line(&mut self, _: &str) -> Option<String> {
        None
    }
    fn dialog(&mut self, request: DialogRequest) -> DialogReply {
        self.requests.lock().unwrap().push(request);
        self.reply.clone()
    }
}
fn host(reply: DialogReply) -> (Engine, Arc<Mutex<Vec<DialogRequest>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let mut e = Engine::default();
    e.set_host_io(Some(Box::new(Host {
        requests: requests.clone(),
        reply,
    })));
    (e, requests)
}
#[test]
fn headless_and_browser_style_hosts_explain_interactive_requirement() {
    for mut e in [Engine::default(), host(DialogReply::Unsupported).0] {
        for code in ["ginput(1)", "waitforbuttonpress"] {
            let err = e.execute(code).unwrap_err();
            assert!(
                err.contains("interactive input needs the desktop figure"),
                "{err}"
            );
            assert!(err.contains("browser"), "{err}");
        }
    }
}
#[test]
fn request_has_current_axes_count_and_outputs_are_columns() {
    let (mut e, requests) = host(DialogReply::FigurePoints(vec![[2., 4., 1.], [3., 8., 97.]]));
    e.execute("figure(7);image([10 30],[100 200],zeros(2));[x,y,b]=ginput(2);")
        .unwrap();
    assert_eq!(e.variables["x"].data(), &[2., 3.]);
    assert_eq!(e.variables["y"].data(), &[4., 8.]);
    assert_eq!(e.variables["b"].data(), &[1., 97.]);
    assert_eq!(e.variables["x"].rows(), 2);
    assert_eq!(e.variables["x"].cols(), 1);
    let requests = requests.lock().unwrap();
    let DialogRequest::FigurePointer(req) = &requests[0] else {
        panic!()
    };
    assert_eq!(req.figure, 7);
    assert!(
        req.axes
            .same_object(&e.figure.as_ref().unwrap().axes.identity)
    );
    assert_eq!(req.mode, FigurePointerMode::Points { count: Some(2) });
    assert!(requests[0].blocks());
}
#[test]
fn empty_early_return_validation_and_waitforbuttonpress() {
    let (mut e, requests) = host(DialogReply::Cancelled);
    e.execute("[x,y,b]=ginput(0);").unwrap();
    assert!(requests.lock().unwrap().is_empty());
    assert!(e.variables["x"].data().is_empty());
    e.execute("[x,y,b]=ginput;").unwrap();
    assert!(e.variables["b"].data().is_empty());
    for bad in [
        "ginput(-1)",
        "ginput(1.5)",
        "ginput(100001)",
        "ginput([1 2])",
        "waitforbuttonpress(2)",
    ] {
        assert!(e.execute(bad).is_err(), "{bad}");
    }
    for code in [0., 1.] {
        let (mut e, r) = host(DialogReply::FigurePoints(vec![[0., 0., code]]));
        e.execute("k=waitforbuttonpress;").unwrap();
        assert_eq!(e.variables["k"].data(), &[code]);
        assert!(
            matches!(&r.lock().unwrap()[0], DialogRequest::FigurePointer(p) if p.mode == FigurePointerMode::ButtonPress)
        );
    }
    let (mut e, r) = host(DialogReply::Cancelled);
    e.execute("plot3([1 2],[1 2],[1 2]);").unwrap();
    assert!(e.execute("ginput(1)").unwrap_err().contains("3-D axes"));
    assert!(r.lock().unwrap().is_empty());
}
#[test]
fn draw_request_uses_shape_and_cancel_does_not_create_roi() {
    let (mut e, r) = host(DialogReply::FigurePoints(vec![[2., 3., 1.], [8., 9., 1.]]));
    e.execute("image(zeros(10));r=drawrectangle;p=r.Position;")
        .unwrap();
    assert_eq!(e.variables["p"].data(), &[2., 3., 6., 6.]);
    assert!(
        matches!(&r.lock().unwrap()[0], DialogRequest::FigurePointer(p) if p.mode == FigurePointerMode::Draw { shape: matrust::plot::RoiShape::Rectangle })
    );
    let (mut e, _) = host(DialogReply::Cancelled);
    e.execute("image(zeros(10));").unwrap();
    assert!(
        e.execute("r=drawrectangle;")
            .unwrap_err()
            .contains("cancelled")
    );
    assert!(e.figure.as_ref().unwrap().axes.extras.rois.is_empty());
}
#[test]
fn draw_geometry_matches_numpy_fixture() {
    let reference: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/image/figure_pointer.json")).unwrap();
    for (name, query, expected) in [
        ("drawrectangle", "r.Position", "rectangle"),
        ("drawline", "r.Position", "line_column_major"),
        ("drawcircle", "[r.Center r.Radius]", "circle"),
        ("drawellipse", "[r.Center r.SemiAxes]", "ellipse"),
    ] {
        let (mut e, _) = host(DialogReply::FigurePoints(vec![[2., 3., 1.], [8., 9., 1.]]));
        e.execute(&format!("image(zeros(10));r={name};p={query};"))
            .unwrap();
        let expected: Vec<_> = reference[expected]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        for (a, b) in e.variables["p"].data().iter().zip(expected) {
            assert!((a - b).abs() < 1e-12, "{name}: {a} != {b}");
        }
    }
}
#[test]
fn browser_style_draw_and_oversized_reply_are_rejected() {
    let (mut e, _) = host(DialogReply::Unsupported);
    e.execute("image(zeros(10));").unwrap();
    let err = e.execute("drawrectangle").unwrap_err();
    assert!(
        err.contains("interactive ROI drawing needs the desktop figure"),
        "{err}"
    );
    assert!(err.contains("browser"), "{err}");
    let (mut e, _) = host(DialogReply::FigurePoints(vec![[0., 0., 1.]; 100_001]));
    assert!(e.execute("ginput").unwrap_err().contains("oversized"));
}

#[test]
fn roi_move_event_data_and_headless_wait() {
    use matrust::engine::{RoiAction, RoiActionKind, RoiGeometry, apply_roi_action};
    let mut e = Engine::default();
    e.execute("r=drawrectangle('Position',[2 3 6 8]);addlistener(r,'ROIMoved',@(s,ev)assignin('base','event',ev));").unwrap();
    let ax = &e.figure.as_ref().unwrap().axes;
    let r = &ax.extras.rois[0];
    let initial = RoiGeometry::of(r);
    let mut current = initial.clone();
    current.position = vec![5., 5., 6., 8.];
    let action = RoiAction {
        axes: ax.identity.clone(),
        object: r.identity.clone(),
        kind: RoiActionKind::Move {
            initial,
            current,
            reshape: false,
            finished: true,
        },
    };
    apply_roi_action(&mut e, action, &mut Default::default()).unwrap();
    e.execute("before=event.PreviousPosition;after=event.CurrentPosition;assert(isequal(event.Source,r));assert(strcmp(event.EventName,'ROIMoved'));").unwrap();
    assert_eq!(e.variables["before"].data(), &[2., 3., 6., 8.]);
    assert_eq!(e.variables["after"].data(), &[5., 5., 6., 8.]);
    for mut e in [Engine::default(), host(DialogReply::Unsupported).0] {
        e.execute("r=drawrectangle('Position',[1 1 2 2]);").unwrap();
        let err = e.execute("wait(r)").unwrap_err();
        assert!(
            err.contains("interactive") && err.contains("needs the desktop figure"),
            "{err}"
        );
    }
}
#[test]
fn roi_geometry_constraints_and_shapes_match_numpy() {
    use matrust::engine::{RoiGeometry, RoiPart, roi_drag};
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/image/figure_pointer.json")).unwrap();
    for (code, part, start, end, key) in [
        (
            "r=drawrectangle('Position',[2 3 6 8]);",
            RoiPart::Body,
            [5., 7.],
            [8., 9.],
            "moved_rectangle",
        ),
        (
            "r=drawpolygon('Position',[2 2;8 2;5 8]);",
            RoiPart::Vertex(1),
            [8., 2.],
            [10., 4.],
            "reshaped_polygon",
        ),
        (
            "r=drawrectangle('Position',[2 3 6 8],'FixedAspectRatio',true);",
            RoiPart::Vertex(2),
            [8., 11.],
            [11., 15.],
            "fixed_rectangle",
        ),
        (
            "r=drawrectangle('Position',[2 3 6 8],'DrawingArea',[0 0 10 12]);",
            RoiPart::Body,
            [5., 7.],
            [50., 50.],
            "clamped_rectangle",
        ),
        (
            "r=drawrectangle('Position',[2 3 6 8],'DrawingArea','unlimited');",
            RoiPart::Body,
            [5., 7.],
            [50., 50.],
            "unlimited_rectangle",
        ),
        (
            "r=drawline('Position',[2 3;8 9]);",
            RoiPart::Vertex(1),
            [8., 9.],
            [10., 11.],
            "reshaped_line",
        ),
        (
            "r=drawpoint('Position',[2 3]);",
            RoiPart::Body,
            [2., 3.],
            [5., 7.],
            "moved_point",
        ),
    ] {
        let mut e = Engine::default();
        e.execute(code).unwrap();
        let r = &e.figure.as_ref().unwrap().axes.extras.rois[0];
        let actual = roi_drag(r, part, start, end, [[0., 20.], [0., 20.]]).unwrap();
        let expected = fixture[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(actual.position, expected, "{key}");
    }
    for mode in ["none", "reshape", "translate"] {
        let mut e = Engine::default();
        e.execute(&format!(
            "r=drawpolygon('Position',[2 2;8 2;5 8],'InteractionsAllowed','{mode}');"
        ))
        .unwrap();
        let r = &e.figure.as_ref().unwrap().axes.extras.rois[0];
        let p = roi_drag(r, RoiPart::Body, [5., 4.], [6., 5.], [[0., 20.], [0., 20.]]);
        assert_eq!(p.is_none(), mode != "translate");
        assert!(RoiGeometry::of(r).position.len() == 6);
    }
}
#[test]
fn roi_delete_fires_with_live_source_once_even_for_recursive_callback() {
    let mut e = Engine::default();
    e.execute("r=drawrectangle('Position',[1 1 2 2],'Deletable',false);addlistener(r,'DeletingROI',@(s,ev)assignin('base','deleted',ev));delete(r);assert(~isvalid(r));assert(strcmp(deleted.EventName,'DeletingROI'));").unwrap();
    // Deletable controls interactive deletion, not the explicit delete method.
    e.execute("r=drawpoint('Position',[2 2]);addlistener(r,'DeletingROI',@(s,ev)delete(s));delete(r);assert(~isvalid(r));").unwrap();
}

#[test]
fn roi_shape_specific_events_and_click_selection_fields() {
    use matrust::engine::{RoiAction, RoiActionKind, RoiGeometry, apply_roi_action};
    for (create, checks) in [
        (
            "r=drawcircle('Center',[4 5],'Radius',2);",
            "assert(isequal(ev.PreviousCenter,[4 5]));assert(isequal(ev.CurrentCenter,[7 8]));assert(ev.PreviousRadius==2);assert(ev.CurrentRadius==3);",
        ),
        (
            "r=drawellipse('Center',[4 5],'SemiAxes',[2 1],'RotationAngle',30);",
            "assert(isequal(ev.PreviousCenter,[4 5]));assert(isequal(ev.CurrentCenter,[7 8]));assert(isequal(ev.PreviousSemiAxes,[2 1]));assert(isequal(ev.CurrentSemiAxes,[3 2]));assert(ev.PreviousRotationAngle==30);assert(ev.CurrentRotationAngle==30);",
        ),
    ] {
        let mut e = Engine::default();
        e.execute(&format!(
            "{create}addlistener(r,'ROIMoved',@(s,event)assignin('base','ev',event));"
        ))
        .unwrap();
        let ax = &e.figure.as_ref().unwrap().axes;
        let r = &ax.extras.rois[0];
        let initial = RoiGeometry::of(r);
        let mut current = initial.clone();
        current.center = Some([7., 8.]);
        if current.radius.is_some() {
            current.radius = Some(3.);
        } else {
            current.semi_axes = Some([3., 2.]);
        }
        let action = RoiAction {
            axes: ax.identity.clone(),
            object: r.identity.clone(),
            kind: RoiActionKind::Move {
                initial,
                current,
                reshape: true,
                finished: true,
            },
        };
        apply_roi_action(&mut e, action, &mut Default::default()).unwrap();
        e.execute(checks).unwrap();
        e.execute(
            "r.Selected=false;addlistener(r,'ROIClicked',@(s,event)assignin('base','ev',event));",
        )
        .unwrap();
        let ax = &e.figure.as_ref().unwrap().axes;
        let r = &ax.extras.rois[0];
        let mut action = RoiAction {
            axes: ax.identity.clone(),
            object: r.identity.clone(),
            kind: RoiActionKind::Click {
                selection: "left".into(),
                part: "face".into(),
            },
        };
        apply_roi_action(&mut e, action.clone(), &mut Default::default()).unwrap();
        e.execute("assert(~ev.PreviousSelected);assert(ev.CurrentSelected);assert(strcmp(ev.SelectionType,'left'));assert(strcmp(ev.SelectedPart,'face'));assert(isequal(ev.Source,r));").unwrap();
        action.kind = RoiActionKind::Click {
            selection: "ctrl".into(),
            part: "marker".into(),
        };
        apply_roi_action(&mut e, action, &mut Default::default()).unwrap();
        e.execute("assert(ev.PreviousSelected);assert(~ev.CurrentSelected);assert(~r.Selected);")
            .unwrap();
    }
}

#[test]
fn roi_wait_figure_close_reply_closes_only_target() {
    let (mut e, requests) = host(DialogReply::RoiFigureClosed);
    e.execute("figure(1);r=drawrectangle('Position',[1 1 2 2]);figure(2);plot([1 2]);wait(r);assert(~isvalid(r));after_wait=1;").unwrap();
    assert_eq!(e.variables["after_wait"].data(), &[1.]);
    assert!(e.figures().any(|(id, _)| id == 2));
    let requests = requests.lock().unwrap();
    assert!(
        matches!(&requests[0],DialogRequest::FigurePointer(p) if p.figure==1 && matches!(p.mode,FigurePointerMode::Wait{..}))
    );
}

fn pointer_fixture(key: &str) -> Vec<f64> {
    let f: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/image/figure_pointer.json")).unwrap();
    f[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect()
}

#[test]
fn interactive_image_queries_headless_and_browser_errors() {
    for mut e in [Engine::default(), host(DialogReply::Unsupported).0] {
        for code in [
            "impixel()",
            "roipoly()",
            "impixel(zeros(2))",
            "impixel(ones(2),[1 0 0])",
            "roipoly(zeros(2))",
            "roipoly([10 20],[30 40],zeros(2))",
        ] {
            let err = e.execute(code).unwrap_err();
            assert!(err.contains("needs the desktop figure"), "{code}: {err}");
        }
    }
}

#[test]
fn impixel_synthetic_answers_match_numpy_and_preserve_noninteractive_world_forms() {
    let (mut e, req) = host(DialogReply::FigurePoints(vec![
        [10., 100., 1.],
        [30., 200., 1.],
    ]));
    e.execute("I=reshape(uint8(1:18),2,3,3);image([10 30],[100 200],I);[c,r,P]=impixel();[xi,yi,Q]=impixel([10 30],[100 200],I,[10 30],[100 200]);assert(isequal(P,Q));assert(isequal(xi,[10;30]));").unwrap();
    assert_eq!(e.variables["P"].data(), pointer_fixture("pixel_rgb"));
    assert_eq!(e.variables["P"].dims().as_ref(), &[2, 3]);
    assert_eq!(e.variables["c"].data(), &[1., 3.]);
    assert_eq!(e.variables["r"].data(), &[1., 2.]);
    assert!(
        matches!(&req.lock().unwrap()[0], DialogRequest::FigurePointer(p) if p.mode==FigurePointerMode::Pixels)
    );

    let (mut e, _) = host(DialogReply::FigurePoints(vec![[1., 1., 1.], [2., 1., 1.]]));
    e.execute("[c,r,P]=impixel(uint8([0 1;1 0]),[1 0 .25;0 .5 1]);")
        .unwrap();
    assert_eq!(e.variables["P"].data(), pointer_fixture("pixel_indexed"));
    // Current indexed image retains its colormap; scaled grayscale repeats data.
    e.execute("Q=impixel();assert(isequal(P,Q));P=impixel(uint16([7 8;9 10]));")
        .unwrap();
    assert_eq!(e.variables["P"].data(), &[7., 8., 7., 8., 7., 8.]);

    let (mut e, _) = host(DialogReply::FigurePoints(vec![[0., 1., 1.], [10., 1., 1.]]));
    e.execute("P=impixel(ones(2));assert(all(isnan(P(:))));")
        .unwrap();
}

#[test]
fn roipoly_synthetic_answers_closed_outputs_match_numpy() {
    let points = vec![[1., 1., 1.], [4., 1., 1.], [4., 4., 1.], [1., 4., 1.]];
    let (mut e, _) = host(DialogReply::FigurePoints(points));
    e.execute(
        "[x,y,BW,xi,yi]=roipoly(zeros(5));assert(isequal(BW,poly2mask(xi,yi,5,5)));D=double(BW);",
    )
    .unwrap();
    assert_eq!(e.variables["D"].data(), pointer_fixture("polygon_mask"));
    assert_eq!(e.variables["xi"].data(), pointer_fixture("polygon_x"));
    assert_eq!(e.variables["yi"].data(), pointer_fixture("polygon_y"));
    assert_eq!(e.variables["x"].data(), &[1., 5.]);
    assert_eq!(e.variables["y"].data(), &[1., 5.]);
    let (mut e, _) = host(DialogReply::FigurePoints(vec![
        [10., 100., 1.],
        [40., 100., 1.],
        [40., 400., 1.],
        [10., 400., 1.],
    ]));
    e.execute("[x,y,BW,xi,yi]=roipoly([10 50],[100 500],zeros(5));D=double(BW);assert(isequal(x,[10 50]));assert(isequal(y,[100 500]));assert(isequal(xi,[10;40;40;10;10]));").unwrap();
    assert_eq!(e.variables["D"].data(), pointer_fixture("polygon_mask"));
    e.execute("[BW,xi,yi]=roipoly;assert(isequal(xi,[10;40;40;10;10]));")
        .unwrap();
}

#[test]
fn cancelled_image_queries_have_empty_output_shapes() {
    let (mut e, _) = host(DialogReply::Cancelled);
    e.execute("[c,r,P]=impixel(zeros(2));assert(isequal(size(P),[0 3]));assert(isequal(size(c),[0 1]));[x,y,BW,xi,yi]=roipoly(zeros(2));assert(isempty(x)&&isempty(y)&&isempty(BW)&&isempty(xi)&&isempty(yi));").unwrap();
}

#[test]
fn interactive_image_help_examples_execute() {
    let text = include_str!("../assets/help/functions.md");
    for name in ["impixel", "roipoly"] {
        let page = text
            .split(&format!("## {name}\n"))
            .nth(1)
            .unwrap()
            .split("\n## ")
            .next()
            .unwrap();
        assert!(page.contains(&format!(
            "Syntax: {} = {name}()",
            if name == "impixel" { "P" } else { "BW" }
        )));
        let mut n = 0;
        for example in page.lines().filter_map(|l| l.strip_prefix("Example: ")) {
            Engine::default()
                .execute(example)
                .unwrap_or_else(|err| panic!("{name}: {err}"));
            n += 1;
        }
        assert_eq!(n, 2);
    }
}

#[test]
fn impixel_single_pixel_and_reversed_world_extents() {
    let (mut e, _) = host(DialogReply::FigurePoints(vec![[0.4, 5., 1.], [2., 5., 1.]]));
    e.execute("I=cat(3,[1 2 3],[4 5 6],[7 8 9]);image([2 0],[5 5],I);[c,r,P]=impixel;")
        .unwrap();
    assert_eq!(e.variables["P"].data(), pointer_fixture("pixel_reversed"));
    assert_eq!(e.variables["c"].data(), &[3., 1.]);
    assert_eq!(e.variables["r"].data(), &[1., 1.]);
}

#[test]
fn figure_button_properties_defaults_and_round_trip() {
    // Reference: task's figure/axes property contract (MathWorks property text),
    // no numerical kernel and no MATLAB-generated expected values.
    let mut e = Engine::default();
    e.execute("f=figure; a=gca; assert(isequal(get(f,'CurrentPoint'),[0 0])); assert(strcmp(get(f,'SelectionType'),'normal')); assert(isequal(get(a,'CurrentPoint'),zeros(2,3))); set(f,'CurrentPoint',[12 34],'SelectionType','alt'); set(a,'CurrentPoint',[2 3 0;2 3 0]); assert(isequal(get(f,'CurrentPoint'),[12 34])); assert(strcmp(get(f,'SelectionType'),'alt')); assert(isequal(get(a,'CurrentPoint'),[2 3 0;2 3 0]));").unwrap();
    for prop in [
        "WindowButtonDownFcn",
        "WindowButtonUpFcn",
        "WindowButtonMotionFcn",
    ] {
        e.execute(&format!("assert(isempty(get(f,'{prop}'))); set(f,'{prop}','never_run=1;'); assert(strcmp(get(f,'{prop}'),'never_run=1;')); set(f,'{prop}',@(s,e)disp(s)); assert(isa(get(f,'{prop}'),'function_handle')); set(f,'{prop}',{{@(s,e,x)disp(x),42}}); assert(iscell(get(f,'{prop}'))); set(f,'{prop}',[]); assert(isempty(get(f,'{prop}')));")).unwrap();
    }
    for create in [
        "h=gca;",
        "h=image(zeros(2));",
        "h=plot([1 2],[3 4]);",
        "h=fill([0 1 0],[0 0 1],'r');",
        "h=surf([1 2;3 4]);",
        "h=text(1,1,'note');",
    ] {
        e.execute(create).unwrap();
        e.execute("assert(isempty(get(h,'ButtonDownFcn'))); assert(strcmp(get(h,'HitTest'),'on')); assert(strcmp(get(h,'PickableParts'),'visible')); set(h,'HitTest','off','PickableParts','none','ButtonDownFcn','never_run=1;'); assert(strcmp(get(h,'HitTest'),'off')); assert(strcmp(get(h,'PickableParts'),'none')); assert(strcmp(get(h,'ButtonDownFcn'),'never_run=1;')); set(h,'ButtonDownFcn',@(s,e)disp(s),'PickableParts','all'); assert(isa(get(h,'ButtonDownFcn'),'function_handle')); set(h,'ButtonDownFcn',{@(s,e,x)disp(x),42}); assert(iscell(get(h,'ButtonDownFcn'))); set(h,'ButtonDownFcn',[]); assert(isempty(get(h,'ButtonDownFcn')));").unwrap();
    }
    assert!(!e.workspace().contains_key("never_run"));
    for bad in [
        "set(f,'CurrentPoint',[1 2 3])",
        "set(a,'CurrentPoint',[1 2])",
        "set(a,'HitTest','invalid')",
        "set(a,'PickableParts','invalid')",
        "set(f,'SelectionType','invalid')",
        "set(a,'ButtonDownFcn',42)",
    ] {
        assert!(e.execute(bad).is_err(), "{bad}");
    }
}

#[test]
fn button_properties_bulk_set_preserves_unrelated_figures_and_atomicity() {
    let mut e = Engine::default();
    // Reference: task's property round-trip contract and existing atomic set semantics.
    e.execute("f=figure(1);a=gca;h=image(zeros(2));set(h,'ButtonDownFcn','first=1;');g=figure(2);b=gca;j=image(zeros(2));set([a b],'ButtonDownFcn','axes_hit=1;','HitTest','off');assert(strcmp(get(h,'ButtonDownFcn'),'first=1;'));assert(strcmp(get(a,'HitTest'),'off'));assert(strcmp(get(b,'HitTest'),'off'));set(j,'PickableParts','none');assert(strcmp(get(a,'ButtonDownFcn'),'axes_hit=1;'));").unwrap();
    assert!(
        e.execute("set(h,'HitTest','off','PickableParts','invalid');")
            .is_err()
    );
    e.execute("assert(strcmp(get(h,'HitTest'),'on'));delete(a);h=image(zeros(2));assert(isempty(get(h,'ButtonDownFcn')));").unwrap();
}
