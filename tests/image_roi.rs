//! images.roi model A: Point, Line, Rectangle, Circle, Ellipse, Crosshair,
//! their draw* functions, createMask and inROI.
//!
//! References (never MATLAB):
//! - masks: scikit-image skimage.draw (rectangle, polygon, disk, ellipse,
//!   line), tool/refs/image/image_roi.py -> tests/fixtures/image/image_roi.json;
//! - boundary pixels of createMask: the worked example in the Tips of the
//!   poly2mask reference page (a square through pixel centres 4 and 10 of a
//!   12-by-12 image leaves out row 4 and column 4; edges at 3.5 and 10.5
//!   include them);
//! - inROI: the example of the inROI reference page (rectangle
//!   [190 308 682 276]; points (335,200), (335,400), (190,308) -> 0, 1, 1);
//! - property names and defaults: the images.roi.* reference pages.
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
/// Every listed expression is true.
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
fn error_in(e: &mut Engine, source: &str) -> String {
    e.execute(source).unwrap_err()
}
fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_roi.json")).unwrap()
}

/// (class, draw function, geometry arguments, the property that is empty by default)
const CLASSES: &[(&str, &str, &str, &str)] = &[
    ("Point", "drawpoint", "'Position',[3 4]", "Position"),
    ("Line", "drawline", "'Position',[1 2; 5 6]", "Position"),
    (
        "Rectangle",
        "drawrectangle",
        "'Position',[2 3 4 5]",
        "Position",
    ),
    (
        "Circle",
        "drawcircle",
        "'Center',[5 6],'Radius',2",
        "Radius",
    ),
    (
        "Ellipse",
        "drawellipse",
        "'Center',[5 6],'SemiAxes',[3 2]",
        "SemiAxes",
    ),
    ("Crosshair", "drawcrosshair", "'Position',[7 8]", "Position"),
];

#[test]
fn construct_both_ways_with_class_names_and_parents() {
    for &(class, draw, args, empty) in CLASSES {
        let mut e = run(&format!(
            "ax = gca; a = images.roi.{class}(ax,{args}); b = {draw}({args}); c = images.roi.{class}; \
             d = {draw}(ax,{args}); g = images.roi.{class}('Parent',ax,{args});"
        ));
        let name = format!("strcmp(class(a),'images.roi.{class}')");
        let drawn = format!("strcmp(class(b),'images.roi.{class}')");
        let bare = format!("strcmp(class(c),'images.roi.{class}')");
        let is = format!("isa(a,'images.roi.{class}') && isa(b,'handle')");
        let unset = format!("isempty(c.{empty})");
        check(
            &mut e,
            &[
                &name,
                &drawn,
                &bare,
                &is,
                "~isa(a,'images.roi.Polygon') && ~isa(a,'double')",
                "isvalid(a) && isvalid(b) && isvalid(c) && isvalid(d) && isvalid(g)",
                "a.Parent == ax && b.Parent == ax && d.Parent == ax && g.Parent == ax",
                &unset,
                "numel(get(ax,'Children')) == 5",
                "~(a == b)",
            ],
        );
    }
    // Name=Value syntax, string values, a second axes as the target.
    let mut e = run("f = figure; ax1 = subplot(1,2,1); ax2 = subplot(1,2,2); \
         r = drawrectangle(ax1, Position=[1 2 3 4], Color=\"r\", Label=\"box\"); \
         c = images.roi.Circle(ax1, Center=[2 2], Radius=1);");
    check(
        &mut e,
        &[
            "r.Parent == ax1 && c.Parent == ax1",
            "isequal(r.Color,[1 0 0]) && strcmp(r.Label,'box')",
            "numel(get(ax1,'Children')) == 2 && isempty(get(ax2,'Children'))",
            "gca == ax2",
        ],
    );
    // Statement forms without an output: the new ROI is `ans`.
    let mut e = run(
        "images.roi.Circle('Center',[1 2],'Radius',3); a = ans; images.roi.Point; b = ans; \
         drawline('Position',[1 1; 2 2]); c = ans; k = {images.roi.Crosshair};",
    );
    check(
        &mut e,
        &[
            "strcmp(class(a),'images.roi.Circle') && a.Radius == 3",
            "strcmp(class(b),'images.roi.Point') && strcmp(class(c),'images.roi.Line')",
            "strcmp(class(k{1}),'images.roi.Crosshair')",
            "numel(get(gca,'Children')) == 4",
        ],
    );
}

#[test]
fn properties_round_trip_by_name_value_set_and_dot() {
    let mut e = run(
        "r = images.roi.Rectangle('Position',[2 3 4 5],'Color','r','FaceAlpha',0.5,'LineWidth',4,\
         'Label','box','Tag','t1','UserData',{1,'a'},'StripeColor',[0 1 0],'Selected',true,\
         'Visible','off','Deletable',false,'InteractionsAllowed','translate','FixedAspectRatio',true,\
         'Rotatable',true,'RotationAngle',30,'MarkerSize',10,'LabelVisible','inside',\
         'DrawingArea',[0 0 10 10],'LabelTextColor','w','LabelAlpha',0.5,'SelectedColor','#00FF00',\
         'FaceSelectable',false,'HandleVisibility','off');",
    );
    check(
        &mut e,
        &[
            "isequal(r.Position,[2 3 4 5]) && isequal(get(r,'Position'),[2 3 4 5])",
            "isequal(r.Color,[1 0 0]) && r.FaceAlpha == 0.5 && r.LineWidth == 4",
            "strcmp(r.Label,'box') && strcmp(r.Tag,'t1') && isequal(r.UserData,{1,'a'})",
            "isequal(r.StripeColor,[0 1 0]) && isequal(r.SelectedColor,[0 1 0])",
            "islogical(r.Selected) && r.Selected && strcmp(r.Visible,'off')",
            "islogical(r.Deletable) && ~r.Deletable && ~r.FaceSelectable",
            "strcmp(r.InteractionsAllowed,'translate') && r.FixedAspectRatio && r.Rotatable",
            "r.RotationAngle == 30 && r.MarkerSize == 10 && strcmp(r.LabelVisible,'inside')",
            "isequal(r.DrawingArea,[0 0 10 10]) && isequal(r.LabelTextColor,[1 1 1])",
            "r.LabelAlpha == 0.5 && strcmp(r.HandleVisibility,'off')",
            "isequal(get(r,'position'),[2 3 4 5]) && isequal(r.POSITION,[2 3 4 5])",
        ],
    );
    // set, dot assignment, indexed assignment and string values.
    e.execute(
        "set(r,'Position',[1 1 2 2],'Color',[0 0 1]); r.Label = \"x\"; r.Position(3) = 9; \
         r.Visible = true; r.Selected = 'off'; r.StripeColor = 'none'; r.UserData = struct('k',3); \
         r.DrawingArea = 'unlimited'; r.LineWidth = 1.5;",
    )
    .unwrap();
    check(
        &mut e,
        &[
            "isequal(r.Position,[1 1 9 2]) && isequal(r.Color,[0 0 1]) && strcmp(r.Label,'x')",
            "strcmp(r.Visible,'on') && ~r.Selected && strcmp(r.StripeColor,'none')",
            "r.UserData.k == 3 && strcmp(r.DrawingArea,'unlimited') && r.LineWidth == 1.5",
        ],
    );
    // Documented defaults of a new object.
    let mut e = run(
        "r = images.roi.Rectangle; c = images.roi.Circle; l = images.roi.Line; \
         p = images.roi.Point; x = images.roi.Crosshair; el = images.roi.Ellipse;",
    );
    check(
        &mut e,
        &[
            "isequal(r.Color,[0 0.447 0.741]) && r.FaceAlpha == 0.2 && r.LineWidth == 2.25",
            "r.MarkerSize == 6 && strcmp(r.StripeColor,'none') && strcmp(r.SelectedColor,'none')",
            "isempty(r.Label) && strcmp(r.LabelVisible,'on') && r.LabelAlpha == 1",
            "isequal(r.LabelTextColor,[0 0 0]) && ~r.Selected && strcmp(r.Visible,'on')",
            "r.Deletable && r.FaceSelectable && ~r.FixedAspectRatio && ~r.Rotatable",
            "strcmp(r.InteractionsAllowed,'all') && strcmp(r.DrawingArea,'auto')",
            "r.RotationAngle == 0 && r.AspectRatio == 1 && isempty(r.Position)",
            "isempty(r.ContextMenu) && isempty(r.UserData) && isempty(r.Tag)",
            "strcmp(r.HandleVisibility,'on') && isequal(size(r.Vertices),[0 2])",
            "isempty(c.Center) && isempty(c.Radius) && isempty(l.Position) && isempty(p.Position)",
            "isempty(x.Position) && isempty(el.Center) && isempty(el.SemiAxes)",
            "abs(el.AspectRatio - (1+sqrt(5))/2) < 1e-15 && el.RotationAngle == 0",
        ],
    );
    // Property lists per class.
    check(
        &mut e,
        &[
            "isprop(r,'Position') && isprop(r,'Rotatable') && ~isprop(r,'Center')",
            "isprop(c,'Center') && isprop(c,'Radius') && ~isprop(c,'Position')",
            "isprop(el,'SemiAxes') && isprop(el,'RotationAngle') && ~isprop(el,'Radius')",
            "isprop(l,'MarkerSize') && ~isprop(l,'FaceAlpha') && ~isprop(x,'MarkerSize')",
            "any(strcmp(properties(r),'Position')) && any(strcmp(fieldnames(c),'Radius'))",
            "~any(strcmp(properties(c),'Position')) && ~any(strcmp(properties(p),'FaceAlpha'))",
            "isstruct(get(r)) && isfield(get(r),'Position') && isfield(get(c),'Center')",
            "ismethod(r,'createMask') && ismethod(r,'inROI') && ~ismethod(p,'createMask')",
            "ismethod(l,'createMask') && ~ismethod(l,'inROI') && ismethod(x,'bringToFront')",
            "any(strcmp(methods(c),'inROI')) && ~any(strcmp(methods(x),'inROI'))",
        ],
    );
    for (source, expected) in [
        (
            "c.Position",
            "Unrecognized property 'Position' for class 'images.roi.Circle'.",
        ),
        (
            "set(p,'FaceAlpha',0.5)",
            "Unrecognized property 'FaceAlpha' for class 'images.roi.Point'.",
        ),
        ("r.Vertices = [1 2]", "Vertices is read-only"),
        (
            "x.InteractionsAllowed = 'translate'",
            "must be one of: all, none",
        ),
        (
            "c.LabelVisible = 'inside'",
            "must be one of: on, off, hover",
        ),
    ] {
        let message = error_in(&mut e, source);
        assert!(message.contains(expected), "{source}: {message}");
    }
}

#[test]
fn geometry_properties_vertices_and_aspect_ratio() {
    let mut e = run(
        "r = images.roi.Rectangle('Position',[1 1 4 2]); q = images.roi.Rectangle('Position',[1 1 4 2],'RotationAngle',90); \
         c = images.roi.Circle('Center',[5 6],'Radius',2.5); \
         el = images.roi.Ellipse('Center',[8 6],'SemiAxes',[5 3],'RotationAngle',30); \
         l = images.roi.Line('Position',[1 2; 5 6]); p = images.roi.Point('Position',[3 4]);",
    );
    check(
        &mut e,
        &[
            // Corners from the upper left, in the direction of the rotation.
            "isequal(r.Vertices,[1 1; 5 1; 5 3; 1 3]) && r.AspectRatio == 0.5",
            // A quarter turn about the centre (3,2): exact.
            "isequal(q.Vertices,[4 0; 4 4; 2 4; 2 0]) && isequal(q.Position,[1 1 4 2])",
            "isequal(size(c.Vertices),[100 2])",
            "max(abs(hypot(c.Vertices(:,1)-5, c.Vertices(:,2)-6) - 2.5)) < 1e-12",
            "isequal(c.Vertices(1,:),[7.5 6])",
            "isequal(size(el.Vertices),[100 2]) && abs(el.AspectRatio - 0.6) < 1e-15",
            // Semiaxis 1 points along the rotation angle from +x towards +y.
            "max(abs(el.Vertices(1,:) - [8+5*cosd(30), 6+5*sind(30)])) < 1e-12",
            "isequal(l.Position,[1 2; 5 6]) && isequal(size(l.Position),[2 2])",
            "isequal(p.Position,[3 4])",
        ],
    );
    // Every ellipse vertex satisfies the rotated conic.
    let v = values(
        &mut e,
        "max(abs((((el.Vertices(:,1)-8)*cosd(30)+(el.Vertices(:,2)-6)*sind(30))/5).^2 + \
         ((-(el.Vertices(:,1)-8)*sind(30)+(el.Vertices(:,2)-6)*cosd(30))/3).^2 - 1))",
    );
    assert!(v[0] < 1e-12, "{v:?}");
    // Geometry updates through the handle.
    e.execute("c.Radius = 1; c.Center = [0 0]; el.SemiAxes = [2 4]; r.RotationAngle = 180;")
        .unwrap();
    check(
        &mut e,
        &[
            "max(abs(hypot(c.Vertices(:,1), c.Vertices(:,2)) - 1)) < 1e-12",
            "el.AspectRatio == 2",
            "isequal(r.Vertices,[5 3; 1 3; 1 1; 5 1])",
        ],
    );
}

#[test]
fn create_mask_matches_scikit_image_draw() {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() >= 16);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let class = case["class"].as_str().unwrap();
        let args = case["args"].as_str().unwrap();
        let (m, n) = (
            case["m"].as_u64().unwrap() as usize,
            case["n"].as_u64().unwrap() as usize,
        );
        let expected: Vec<Vec<u8>> = case["mask"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row.as_str().unwrap().bytes().map(|b| b - b'0').collect())
            .collect();
        let mut e = run(&format!(
            "r = images.roi.{class}({args}); bw = createMask(r,{m},{n});"
        ));
        let got = values(&mut e, "bw");
        assert_eq!(got.len(), m * n, "{name}");
        for r in 0..m {
            for c in 0..n {
                assert_eq!(
                    got[r + c * m],
                    f64::from(expected[r][c]),
                    "{name}: pixel ({}, {})",
                    r + 1,
                    c + 1
                );
            }
        }
        let count = format!("nnz(bw) == {}", case["count"]);
        let sized = format!("isequal(createMask(r, zeros({m},{n},3,'uint8')), bw)");
        check(&mut e, &["islogical(bw)", &count, &sized]);
        // The draw* form on an image of that size gives the same mask. imshow
        // replaces the children of the axes, so `r` is deleted by it.
        e.execute(&format!(
            "imshow(zeros({m},{n})); d = draw{}({args});",
            class.to_lowercase()
        ))
        .unwrap_or_else(|err| panic!("{name}: {err}"));
        check(&mut e, &["isequal(createMask(d), bw)", "~isvalid(r)"]);
    }
}

#[test]
fn create_mask_boundary_pixels_follow_the_poly2mask_page_example() {
    let mut e = run(
        "a = createMask(images.roi.Rectangle('Position',[4 4 6 6]),12,12); \
         b = createMask(images.roi.Rectangle('Position',[3.5 3.5 7 7]),12,12); \
         want_a = false(12); want_a(5:10,5:10) = true; \
         want_b = false(12); want_b(4:10,4:10) = true; \
         c = createMask(images.roi.Circle('Center',[5 5],'Radius',3),9,9); \
         q = createMask(images.roi.Rectangle('Position',[4 4 6 6],'RotationAngle',90),12,12); \
         el = createMask(images.roi.Ellipse('Center',[5 5],'SemiAxes',[3 2]),9,9); \
         p2m = poly2mask([4 10 10 4],[4 4 10 10],12,12); \
         pg = createMask(images.roi.Polygon('Position',[4 4;10 4;10 10;4 10]),12,12); \
         fh = createMask(images.roi.Freehand('Position',[4 4;10 4;10 10;4 10]),12,12);",
    );
    check(
        &mut e,
        &[
            // Corners at pixel centres: row 4 and column 4 are left out.
            "isequal(a, want_a)",
            // poly2mask, Polygon, and Freehand agree with Rectangle and Octave.
            "isequal(p2m, want_a)",
            "isequal(pg, want_a)",
            "isequal(fh, want_a)",
            // Edges between pixels: rows and columns 4 to 10 are in.
            "isequal(b, want_b)",
            // The same rule on a circle through pixel centres: the right and
            // the bottom boundary pixels are in, the left and the top are not.
            "c(5,8) && c(8,5) && ~c(5,2) && ~c(2,5) && nnz(c) == 27",
            // The rule is stated in axes coordinates, so a quarter turn keeps it.
            "isequal(q, want_a)",
            "el(5,8) && ~el(5,2) && el(7,5) && ~el(3,5)",
        ],
    );
}

#[test]
fn create_mask_sizes_from_the_parent_image_arguments_and_image_handle() {
    let mut e = run(
        "imshow(zeros(20,30)); r = drawrectangle('Position',[5 4 10 8]); full = createMask(r); \
         im = findobj(gca,'Type','image');",
    );
    check(
        &mut e,
        &[
            "isequal(size(full),[20 30]) && nnz(full) == 80",
            "isequal(find(any(full,2))', 5:12) && isequal(find(any(full,1)), 6:15)",
            // A smaller size crops, a larger one pads with false.
            "isequal(createMask(r,10,12), full(1:10,1:12))",
            "isequal(size(createMask(r,25,40)),[25 40])",
            "isequal(createMask(r,25,40), [full false(20,10); false(5,40)])",
            "isequal(createMask(r, zeros(20,30,3)), full)",
            "isequal(createMask(r, im), full)",
        ],
    );
    // Without an image the size must be given.
    let message = error("r = images.roi.Rectangle('Position',[1 1 2 2]); createMask(r)");
    assert!(message.contains("shows no image"), "{message}");
    // An image with XData/YData: pixel centres at x = 10:20, y = 100:10:200.
    let mut e = run(
        "image([10 20],[100 200],zeros(11,11)); r = drawrectangle('Position',[12.5 115 4 40]); \
         bw = createMask(r); want = false(11); want(3:6,4:7) = true;",
    );
    check(&mut e, &["isequal(bw, want)"]);
    // A line: Bresenham between the rounded end points (clipped).
    let mut e = run("l = images.roi.Line('Position',[1 1; 5 3]); bw = createMask(l,4,6);");
    check(
        &mut e,
        &["isequal(bw, logical([1 0 0 0 0 0; 0 1 1 0 0 0; 0 0 0 1 1 0; 0 0 0 0 0 0]))"],
    );
}

#[test]
fn in_roi_counts_boundary_points_and_rotation() {
    let mut e = run("r = images.roi.Rectangle('Position',[190 308 682 276]); \
         tf = inROI(r,[335 335 190],[200 400 308]); \
         c = images.roi.Circle('Center',[5 5],'Radius',3); \
         q = images.roi.Rectangle('Position',[0 0 4 2],'RotationAngle',90); \
         el = images.roi.Ellipse('Center',[0 0],'SemiAxes',[4 1],'RotationAngle',90);");
    check(
        &mut e,
        &[
            // The reference page example, as a column whatever the input shape.
            "islogical(tf) && isequal(size(tf),[3 1]) && isequal(tf,[false; true; true])",
            "isequal(inROI(r,[190 872 872 873]',[584 584 585 400]'),[true; true; false; false])",
            "isequal(inROI(c,[5 8 9 2 5],[5 5 5 5 8.0001]),[true; true; false; true; false])",
            // [0 0 4 2] turned a quarter about (2,1) covers x in 1..3, y in -1..3.
            "isequal(inROI(q,[1 3 0.9 2 2 2],[-1 3 1 3.1 -1.1 1]),[true; true; false; false; false; true])",
            // Semiaxis 1 (length 4) points along y after the quarter turn.
            "isequal(inROI(el,[0 0 2 1],[4 -3.9 0 0]),[true; true; false; true])",
            "isequal(inROI(c,[NaN 5],[5 NaN]),[false; false])",
            "isequal(size(inROI(c,[],[])),[0 1])",
            "isequal(inROI(c,[5 6; 7 20],[5 5; 5 5]),[true; true; true; false])",
        ],
    );
    for (source, expected) in [
        ("inROI(c,[1 2],[1 2 3])", "same number of elements"),
        ("inROI(c,1,2,3)", "images.roi.Cuboid"),
        ("inROI(c,'a',1)", "real numeric"),
        (
            "inROI(images.roi.Line('Position',[1 1; 2 2]),1,1)",
            "inROI is not defined for images.roi.Line objects",
        ),
        (
            "inROI(images.roi.Point('Position',[1 1]),1,1)",
            "inROI is not defined for images.roi.Point objects",
        ),
        ("inROI(images.roi.Circle,1,1)", "no position yet"),
        ("inROI(5,1,1)", "must be an images.roi object"),
    ] {
        let message = error_in(&mut e, source);
        assert!(message.contains(expected), "{source}: {message}");
    }
}

#[test]
fn handles_share_identity_delete_isvalid_children_and_findobj() {
    let mut e = run(
        "imshow(zeros(10,10)); r = drawrectangle('Position',[1 2 3 4],'Tag','box'); s = r; \
         s.Label = 'L'; c = drawcircle('Center',[5 5],'Radius',2); kids = get(gca,'Children');",
    );
    check(
        &mut e,
        &[
            "strcmp(r.Label,'L') && r == s && ~(r == c)",
            // Front first: the circle was created last.
            "numel(kids) == 3 && kids(1) == c && kids(2) == r",
            "isequal(size(findobj(gca,'Type','images.roi.rectangle')),[1 1])",
            "findobj(gca,'Type','images.roi.rectangle') == r",
            "findobj(gca,'Type','images.roi.Circle') == c",
            "findobj(gcf,'Tag','box') == r",
            "isempty(findobj(gca,'Type','images.roi.ellipse'))",
            "strcmp(get(r,'Type'),'images.roi.rectangle')",
            "numel(findobj(gca,'Type','image')) == 1",
            "isvalid(r) && isvalid(s) && isvalid(c)",
        ],
    );
    e.execute("delete(r);").unwrap();
    check(
        &mut e,
        &[
            "~isvalid(r) && ~isvalid(s) && isvalid(c)",
            "numel(get(gca,'Children')) == 2",
            "strcmp(class(r),'images.roi.Rectangle')",
            "isempty(findobj(gca,'Type','images.roi.rectangle'))",
        ],
    );
    for source in [
        "r.Position",
        "r.Label = 'x'",
        "createMask(r,4,4)",
        "set(s,'Tag','t')",
    ] {
        let message = error_in(&mut e, source);
        assert!(
            message.contains("Invalid or deleted object"),
            "{source}: {message}"
        );
    }
    // An array of ROIs, a hidden handle, and cla.
    e.execute(
        "a = drawpoint('Position',[1 1]); b = drawline('Position',[1 1; 2 2]); \
         h = drawcrosshair('Position',[3 3],'HandleVisibility','off'); n = numel(get(gca,'Children')); \
         both = [a b]; delete(both);",
    )
    .unwrap();
    check(
        &mut e,
        &[
            "n == 4",
            "~isvalid(a) && ~isvalid(b) && isvalid(c) && isvalid(h)",
            "isequal(isvalid(both),[false false])",
        ],
    );
    e.execute("cla;").unwrap();
    check(&mut e, &["~isvalid(c) && ~isvalid(h)"]);
}

#[test]
fn bring_to_front_reorders_and_listeners_are_stored() {
    let mut e = run(
        "a = images.roi.Circle('Center',[5 5],'Radius',3); b = images.roi.Circle('Center',[6 5],'Radius',3); \
         c = images.roi.Rectangle('Position',[1 1 2 2]); k0 = get(gca,'Children'); bringToFront(a); \
         k1 = get(gca,'Children'); \
         el = addlistener(a,'ROIMoved',@(src,evt) disp(evt)); addlistener(a,'MovingROI',@(src,evt) 1); \
         addlistener(c,'DeletingROI',@(src,evt) 1); addlistener(c,'roiclicked',@(src,evt) 1);",
    );
    check(
        &mut e,
        &[
            "k0(1) == c && k0(2) == b && k0(3) == a",
            "k1(1) == a && k1(2) == c && k1(3) == b",
            "strcmp(el.EventName,'ROIMoved') && el.Source == a && el.Enabled",
            "isa(el.Callback,'function_handle')",
        ],
    );
    let figure = e.figure.as_ref().unwrap();
    let rois = &figure.axes.extras.rois;
    // Back to front: b, c, a.
    let events =
        |i: usize| -> Vec<&str> { rois[i].listeners.iter().map(|l| l.0.as_str()).collect() };
    assert_eq!(rois.len(), 3);
    assert!(events(0).is_empty());
    assert_eq!(events(1), ["DeletingROI", "ROIClicked"]);
    assert_eq!(events(2), ["ROIMoved", "MovingROI"]);
    for (source, expected) in [
        (
            "addlistener(a,'NoSuchEvent',@(s,e) 1)",
            "is not an event of images.roi.Circle",
        ),
        ("addlistener(a,'ROIMoved',5)", "must be a function handle"),
        ("addlistener(a,'ROIMoved')", "not enough input arguments"),
        ("bringToFront(a,1)", "too many input arguments"),
        ("bringToFront(5)", "must be an images.roi object"),
    ] {
        let message = error_in(&mut e, source);
        assert!(message.contains(expected), "{source}: {message}");
    }
}

#[test]
fn interactive_forms_and_invalid_arguments_error_clearly() {
    const INTERACTIVE: &str = "interactive ROI drawing needs the desktop figure";
    for source in [
        "drawrectangle",
        "r = drawrectangle();",
        "drawrectangle('Color','r')",
        "drawpoint",
        "drawline(gca)",
        "drawcircle('Center',[1 1])",
        "drawcircle('Radius',2)",
        "drawellipse('Center',[1 1])",
        "drawcrosshair('Label','x')",
        "r = images.roi.Rectangle('Position',[1 1 2 2]); wait(r)",
        "r = images.roi.Rectangle; draw(r)",
        "r = images.roi.Rectangle; beginDrawingFromPoint(r,[1 2])",
    ] {
        let message = error(source);
        assert!(message.contains(INTERACTIVE), "{source}: {message}");
    }
    // A failed draw* call leaves no object behind.
    let mut e = run("imshow(zeros(4,4));");
    assert!(error_in(&mut e, "drawcircle('Center',[1 1])").contains(INTERACTIVE));
    check(&mut e, &["numel(get(gca,'Children')) == 1"]);
    for (source, expected) in [
        ("drawrectangle('Position',[1 2 3])", "1-by-4 numeric vector"),
        ("drawrectangle('Position',[1 2 -3 4])", "nonnegative"),
        (
            "drawrectangle('Position',[1 2 Inf 4])",
            "1-by-4 numeric vector",
        ),
        ("drawrectangle('Position','abc')", "1-by-4 numeric vector"),
        ("drawline('Position',[1 2 3 4])", "2-by-2 numeric matrix"),
        ("drawpoint('Position',[1 2 3])", "1-by-2 numeric vector"),
        ("drawcircle('Center',[1 1],'Radius',-1)", "nonnegative"),
        (
            "drawellipse('Center',[1 1],'SemiAxes',[2 -1])",
            "nonnegative",
        ),
        (
            "drawrectangle('Position',[1 2 3 4],'FaceAlpha',2)",
            "range [0, 1]",
        ),
        (
            "drawrectangle('Position',[1 2 3 4],'Color','nocolor')",
            "RGB triplet",
        ),
        (
            "drawrectangle('Position',[1 2 3 4],'LineWidth',0)",
            "LineWidth",
        ),
        (
            "drawrectangle('Position',[1 2 3 4],'Foo',1)",
            "Unrecognized property 'Foo' for class 'images.roi.Rectangle'.",
        ),
        (
            "drawcircle('Position',[1 2 3 4])",
            "Unrecognized property 'Position' for class 'images.roi.Circle'.",
        ),
        ("drawrectangle('Position')", "name-value arguments"),
        (
            "drawrectangle(gcf,'Position',[1 2 3 4])",
            "must be an axes handle",
        ),
        (
            "drawrectangle('Position',[1 2 3 4],'Parent',5)",
            "Parent must be an axes handle",
        ),
        (
            "drawrectangle(gca,'Position',[1 2 3 4],'Parent',gca)",
            "not both",
        ),
        (
            "drawrectangle('Position',[1 2 3 4],'Selected','maybe')",
            "Selected",
        ),
        (
            "drawrectangle('Position',[1 2 3 4],'Deletable','yes')",
            "true or false",
        ),
        (
            "drawrectangle('Position',[1 2 3 4],'DrawingArea','nowhere')",
            "DrawingArea",
        ),
        (
            "[a,b] = drawpoint('Position',[1 2]);",
            "too many output arguments",
        ),
        ("createMask(5)", "must be an images.roi object"),
        ("createMask()", "not enough input arguments"),
        (
            "createMask(images.roi.Point('Position',[1 1]),4,4)",
            "createMask is not defined for images.roi.Point objects",
        ),
        (
            "createMask(images.roi.Crosshair('Position',[1 1]),4,4)",
            "createMask is not defined for images.roi.Crosshair objects",
        ),
        ("createMask(images.roi.Circle,4,4)", "no position yet"),
        (
            "createMask(images.roi.Circle('Center',[1 1],'Radius',1),0,4)",
            "positive integer",
        ),
        (
            "createMask(images.roi.Circle('Center',[1 1],'Radius',1),4.5,4)",
            "positive integer",
        ),
        (
            "createMask(images.roi.Circle('Center',[1 1],'Radius',1),'abc')",
            "createMask(roi,m,n)",
        ),
        ("r = images.roi.Rectangle; r.Parent = gca;", "not supported"),
    ] {
        let message = error(source);
        assert!(message.contains(expected), "{source}: {message}");
    }
    // A variable named images still wins over the package.
    let mut e = run("images = struct('roi', struct('Rectangle', 7)); v = images.roi.Rectangle;");
    check(&mut e, &["v == 7"]);
}

#[test]
fn rois_draw_as_patch_and_line_series_and_keep_the_axes_limits() {
    let mut e = run("plot([0 1],[0 1]); x0 = xlim; y0 = ylim; \
         r = drawrectangle('Position',[5 5 3 3],'StripeColor','r','Label','far'); \
         c = drawcircle('Center',[0.5 0.5],'Radius',0.2,'FaceAlpha',0.35,'Color',[0 1 0]); \
         l = drawline('Position',[0 0; 1 1]); p = drawpoint('Position',[0.25 0.75]); \
         x = drawcrosshair('Position',[0.5 0.25]);");
    check(&mut e, &["isequal(xlim, x0) && isequal(ylim, y0)"]);
    let figure = e.figure.as_ref().unwrap();
    let axes = &figure.axes;
    assert_eq!(axes.series.len(), 1, "ROIs are not plotted series");
    let series = axes.roi_series(None);
    use matrust::plot::{LinePattern, PlotKind};
    let kinds: Vec<_> = series.iter().map(|s| (s.kind, s.pattern)).collect();
    assert_eq!(
        kinds,
        [
            // rectangle: face + edge, then its stripe
            (PlotKind::Patch, LinePattern::Solid),
            (PlotKind::Line, LinePattern::Dashed),
            // circle
            (PlotKind::Patch, LinePattern::Solid),
            // line with end markers
            (PlotKind::Line, LinePattern::Solid),
            // point: marker only
            (PlotKind::Line, LinePattern::None),
            // crosshair: two lines across the axes
            (PlotKind::Line, LinePattern::Solid),
            (PlotKind::Line, LinePattern::Solid),
        ]
    );
    assert_eq!(series[2].face_alpha, Some(0.35));
    assert_eq!(series[2].color, [0, 255, 0]);
    assert_eq!(series[2].face_edge_color, Some([0, 255, 0]));
    assert_eq!(series[2].points.len(), 100);
    assert_eq!(series[0].line_width, Some(2.25));
    assert!(series[3].markers && series[4].markers && !series[5].markers);
    assert_eq!(series[1].color, [255, 0, 0]);
    let cross: Vec<Vec<[f64; 2]>> = series[5..]
        .iter()
        .map(|s| s.points.iter().collect())
        .collect();
    assert!(cross.contains(&vec![[0., 0.25], [1., 0.25]]), "{cross:?}");
    assert!(cross.contains(&vec![[0.5, 0.], [0.5, 1.]]), "{cross:?}");
    assert!(series.iter().all(|s| s.legend_hidden));
    // The exported picture holds the translucent circle face and its edge,
    // and differs from the picture without ROIs.
    let with = figure.svg();
    assert!(
        with.contains("fill-opacity=\"0.35\""),
        "no translucent face"
    );
    assert!(with.contains("#00ff00"), "no circle colour");
    e.execute("set([r c l p x],'Visible','off');").unwrap();
    let hidden = e.figure.as_ref().unwrap();
    assert!(hidden.axes.roi_series(None).is_empty());
    let without = hidden.svg();
    assert!(!without.contains("fill-opacity=\"0.35\""));
    assert_ne!(with, without);
}

/// The x and y ranges of the coordinate pairs in the `attribute` of the
/// first SVG element that contains `marker`.
fn extent(svg: &str, marker: &str, attribute: &str) -> ([f64; 2], [f64; 2]) {
    let at = svg
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker} in the picture"));
    let start = svg[..at].rfind('<').unwrap();
    let element = &svg[start..start + svg[start..].find('>').unwrap()];
    let key = format!(" {attribute}=\"");
    let from = element.find(&key).unwrap() + key.len();
    let text = &element[from..from + element[from..].find('"').unwrap()];
    let mut x = [f64::INFINITY, f64::NEG_INFINITY];
    let mut y = x;
    for pair in text.split_whitespace() {
        let Some((a, b)) = pair.trim_start_matches(['M', 'L']).split_once(',') else {
            continue;
        };
        let (a, b): (f64, f64) = (a.parse().unwrap(), b.parse().unwrap());
        x = [x[0].min(a), x[1].max(a)];
        y = [y[0].min(b), y[1].max(b)];
    }
    (x, y)
}

#[test]
fn roi_faces_follow_reversed_axes_as_on_an_image() {
    // The face (patch path) and the stripe (line path) of one rectangle
    // cover the same box. On an image the y axis points down: rows 4 to 12
    // of 20 are in the upper part of the picture.
    for (setup, upper) in [
        ("imshow(zeros(20,30));", true),
        ("plot([0 30],[0 20]); set(gca,'XDir','reverse');", false),
        (
            "plot([0 30],[0 20]); set(gca,'XDir','reverse','YDir','reverse');",
            true,
        ),
        ("plot([0 30],[0 20]);", false),
    ] {
        let e = run(&format!(
            "{setup} r = drawrectangle('Position',[5 4 10 8],'Color',[0 1 0],'StripeColor','r');"
        ));
        let svg = e.figure.as_ref().unwrap().svg();
        let (face_x, face_y) = extent(&svg, "fill-opacity=\"0.2\"", "points");
        let (edge_x, edge_y) = extent(&svg, "stroke=\"#00ff00\"", "d");
        let (stripe_x, stripe_y) = extent(&svg, "stroke=\"#ff0000\"", "d");
        for (got, want) in [
            (face_x, stripe_x),
            (face_y, stripe_y),
            (edge_x, stripe_x),
            (edge_y, stripe_y),
        ] {
            assert!(
                (got[0] - want[0]).abs() < 0.02 && (got[1] - want[1]).abs() < 0.02,
                "{setup}: {got:?} != {want:?}"
            );
        }
        assert!(face_x[1] - face_x[0] > 10. && face_y[1] - face_y[0] > 10.);
        // y = 4..12 of 0..20 is above the middle of the axes box when y
        // points down and below it otherwise.
        let clip = &svg[svg.find("<clipPath").expect("axes clip")..];
        let number = |key: &str| -> f64 {
            let from = clip.find(key).unwrap() + key.len();
            clip[from..from + clip[from..].find('"').unwrap()]
                .parse()
                .unwrap()
        };
        let box_middle = number(" y=\"") + number(" height=\"") / 2.;
        let face_middle = (face_y[0] + face_y[1]) / 2.;
        assert_eq!(
            face_middle < box_middle,
            upper,
            "{setup}: face at y {face_y:?}, box middle {box_middle}"
        );
    }
}
