//! ROI model B. Polygon reference: S4-01's exact-fraction 5x5 lattice fixtures
//! (tool/refs/image/image_roi_math.py). Open paths: skimage.draw.line.
//! Cuboid: hand-computed axis-aligned grid and SciPy Euler rotation.
use matrust::Engine;
use serde_json::Value as Json;

fn run(e: &mut Engine, source: &str) {
    e.execute(source)
        .unwrap_or_else(|err| panic!("{source}\n{err}"));
}
fn values(e: &mut Engine, source: &str) -> Vec<f64> {
    run(e, &format!("zz__ = double({source});"));
    e.variables["zz__"].data().to_vec()
}
fn check(e: &mut Engine, source: &str) {
    assert_eq!(values(e, source), [1.], "{source}");
}
fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/image/image_roi_b.json")).unwrap()
}
const CLASSES: &[(&str, &str, &str)] = &[
    ("Polygon", "drawpolygon", "[2 2; 8 2; 7 7; 2 8]"),
    ("Polyline", "drawpolyline", "[2 2; 8 2; 7 7; 2 8]"),
    ("Freehand", "drawfreehand", "[2 2; 8 2; 7 7; 2 8]"),
    ("AssistedFreehand", "drawassisted", "[2 2; 8 2; 7 7; 2 8]"),
    ("Cuboid", "drawcuboid", "[1 2 3 4 5 6]"),
];

#[test]
fn image_roi_b_classes_properties_identity_children_and_delete() {
    for &(class, draw, pos) in CLASSES {
        for constructor in [format!("images.roi.{class}"), draw.into()] {
            let mut e = Engine::default();
            run(
                &mut e,
                &format!(
                    "im = imshow(zeros(12,12)); ax = gca; p = {pos}; r = {constructor}(ax,'Position',p,'Color',[0.2 0.3 0.4],'Label','roi','Tag','test'); s = r; r.Label = 'changed'; set(r,'LineWidth',3,'UserData',struct('n',42)); kids = get(ax,'Children');"
                ),
            );
            check(&mut e, &format!("strcmp(class(r),'images.roi.{class}')"));
            for expr in [
                "isequal(r.Position,p)",
                "isequal(get(r,'Position'),p)",
                "strcmp(s.Label,'changed')",
                "s == r",
                "kids(1) == r",
                "r.Parent == ax",
                "r.UserData.n == 42",
                "r.LineWidth == 3",
                "isequal(get(r,'Color'),[0.2 0.3 0.4])",
                "isvalid(r)",
            ] {
                check(&mut e, expr);
            }
            run(&mut e, "set(r,'Position',p); r.Position = p; delete(r);");
            check(
                &mut e,
                "~isvalid(r) && ~isvalid(s) && isequal(get(ax,'Children'),im)",
            );
            assert!(
                e.execute("r.Position")
                    .unwrap_err()
                    .contains("Invalid or deleted object")
            );
        }
    }
}

#[test]
fn image_roi_b_freehand_flags_waypoints_and_open_path() {
    for class in ["Freehand", "AssistedFreehand"] {
        let mut e = Engine::default();
        run(
            &mut e,
            &format!(
                "im = imshow(zeros(10,12)); p = [2 2;9 5;3 7]; r = images.roi.{class}('Position',p);"
            ),
        );
        check(
            &mut e,
            "r.Closed && r.Smoothing == 1 && ~r.Multiclick && isempty(r.Waypoints)",
        );
        run(
            &mut e,
            "set(r,'Waypoints',logical([1;0;1]),'Smoothing',2.5,'Multiclick',true,'Closed',false); q = drawpolyline('Position',p);",
        );
        check(
            &mut e,
            "isequal(r.Waypoints,logical([1;0;1])) && ~r.Closed && r.Smoothing == 2.5 && r.Multiclick",
        );
        check(
            &mut e,
            "isequal(createMask(r),createMask(q)) && isequal(r.Position,p)",
        );
        check(
            &mut e,
            "isequal(inROI(r,[2 5.5 4],[2 3.5 5]),logical([1;1;0]))",
        );
        let series = e.figure.as_ref().unwrap().axes.roi_series(None);
        assert_eq!(series[0].kind, matrust::plot::PlotKind::Line);
        run(&mut e, "r.Closed = true; r.Waypoints = logical([0;1;0]);");
        check(
            &mut e,
            "r.Closed && isequal(get(r,'Waypoints'),logical([0;1;0]))",
        );
        assert!(
            e.execute("r.Position = [1 1;2 2]")
                .unwrap_err()
                .contains("Waypoints")
        );
        check(&mut e, "isequal(r.Position,p)");
    }
}

#[test]
fn image_roi_b_polygon_masks_match_s4_01_exact_fraction_reference() {
    use std::collections::HashMap;
    let fixtures: HashMap<_, _> = include_str!("fixtures/image/image_roi_math.txt")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let mut t = l.split_whitespace();
            let key = t.next().unwrap();
            let r = t.next().unwrap().parse::<usize>().unwrap();
            let c = t.next().unwrap().parse::<usize>().unwrap();
            (
                key,
                (
                    r,
                    c,
                    t.map(|v| v.parse::<f64>().unwrap()).collect::<Vec<_>>(),
                ),
            )
        })
        .collect();
    for key in [
        "p_square_int",
        "p_square_half",
        "p_triangle",
        "p_bowtie",
        "p_outside",
        "p_concave",
        "p_closed_diamond",
        "p_random",
    ] {
        let (m, n, want) = &fixtures[key];
        let x = &fixtures[format!("{key}_x").as_str()].2;
        let y = &fixtures[format!("{key}_y").as_str()].2;
        let position = x
            .iter()
            .zip(y)
            .map(|(x, y)| format!("{x:?} {y:?}"))
            .collect::<Vec<_>>()
            .join(";");
        for class in ["Polygon", "Freehand", "AssistedFreehand"] {
            let mut e = Engine::default();
            run(
                &mut e,
                &format!(
                    "imshow(zeros({m},{n})); p=[{position}]; r=images.roi.{class}('Position',p); bw=createMask(r);"
                ),
            );
            assert_eq!(values(&mut e, "bw"), *want, "{key} {class}");
            check(
                &mut e,
                &format!("isequal(bw,poly2mask(p(:,1),p(:,2),{m},{n}))"),
            );
        }
    }
}

#[test]
fn image_roi_b_polyline_mask_matches_skimage_bresenham() {
    for case in fixture()["lines"].as_array().unwrap() {
        let position = case["position"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| format!("{} {}", p[0], p[1]))
            .collect::<Vec<_>>()
            .join(";");
        let mut e = Engine::default();
        run(
            &mut e,
            &format!("r=drawpolyline('Position',[{position}]); bw=createMask(r,10,12);"),
        );
        let want: Vec<f64> = case["mask"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        assert_eq!(values(&mut e, "bw"), want);
    }
}

#[test]
fn image_roi_b_polygon_inroi_boundary_and_scaled_image_masks() {
    let mut e = Engine::default();
    run(&mut e, "r=drawpolygon('Position',[2 2;6 2;6 6;4 4;2 6]);");
    // Hand-computed concave polygon; boundary included, NaN/Inf excluded.
    check(
        &mut e,
        "isequal(inROI(r,[2 4 4 6 1 NaN Inf],[2 3 5 6 4 3 3]),logical([1;1;0;1;0;0;0]))",
    );
    run(
        &mut e,
        "im=image([10 32],[100 127],zeros(10,12)); r=drawpolygon('Position',[12 103;24 103;24 118;12 118]); bw=createMask(r); expected=poly2mask([2 8 8 2],[2 2 7 7],10,12);",
    );
    check(
        &mut e,
        "isequal(bw,expected) && isequal(createMask(r,im),expected)",
    );
    run(
        &mut e,
        "large=createMask(r,13,15); small=createMask(r,5,6);",
    );
    check(
        &mut e,
        "isequal(large(1:10,1:12),bw) && nnz(large(11:13,:)) == 0 && nnz(large(:,13:15)) == 0 && isequal(small,bw(1:5,1:6))",
    );
}

#[test]
fn image_roi_b_assisted_requires_and_stores_a_live_image() {
    let mut e = Engine::default();
    assert!(
        e.execute("drawassisted('Position',[1 1;3 1;2 4])")
            .unwrap_err()
            .contains("needs an Image")
    );
    run(
        &mut e,
        "im=imshow(zeros(8,8)); p=[1 1;3 1;2 4]; a=drawassisted('Image',im,'Position',p); b=images.roi.AssistedFreehand(im,'Position',p); c=drawassisted('Position',p);",
    );
    check(
        &mut e,
        "a.Image == im && b.Image == im && c.Image == im && isequal(a.Position,p)",
    );
    run(&mut e, "set(a,'Image',im); a.Image=im;");
    assert!(e.execute("a.Image = 1").unwrap_err().contains("Image"));
    run(&mut e, "close all;");
    assert!(
        e.execute("drawassisted('Image',im,'Position',p)")
            .unwrap_err()
            .contains("live Image")
    );
}

#[test]
fn image_roi_b_cuboid_grid_rotation_and_six_patch_faces() {
    let mut e = Engine::default();
    run(
        &mut e,
        "plot3([0 8],[0 10],[0 14]); r=drawcuboid('Position',[1 2 3 4 6 8],'FaceAlpha',0.4); [x,y,z]=ndgrid([0 1 3 5 6],[1 2 5 8 9],[2 3 7 11 12]); tf=inROI(r,x,y,z);",
    );
    let want: Vec<f64> = (0..125)
        .map(|i| {
            f64::from(
                (1..=3).contains(&(i % 5))
                    && (1..=3).contains(&(i / 5 % 5))
                    && (1..=3).contains(&(i / 25)),
            )
        })
        .collect();
    assert_eq!(values(&mut e, "tf"), want);
    check(
        &mut e,
        "isequal(size(r.Vertices),[8 3]) && isequal(r.RotationAngle,[0 0 0])",
    );
    run(
        &mut e,
        "r.RotationAngle=[20 30 60]; set(r,'Rotatable','all','DrawingArea',[0 0 0 8 10 14]);",
    );
    let want: Vec<f64> = fixture()["rotated_vertices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    for (a, b) in values(&mut e, "r.Vertices").iter().zip(want) {
        assert!((a - b).abs() < 1e-12, "{a} != {b}");
    }
    check(
        &mut e,
        "strcmp(r.Rotatable,'all') && isequal(get(r,'RotationAngle'),[20 30 60]) && inROI(r,3,5,7)",
    );
    run(
        &mut e,
        "v=r.Vertices; inside=inROI(r,v(:,1),v(:,2),v(:,3));",
    );
    check(&mut e, "all(inside)");
    run(&mut e, "r.RotationAngle=[0 0 90];");
    check(
        &mut e,
        "isequal(inROI(r,[0 3 6 6.1],[5 7 5 5],[7 7 7 7]),logical([1;1;1;0]))",
    );
    let axes = &e.figure.as_ref().unwrap().axes;
    assert!(axes.is_3d());
    let series = axes.roi_series(None);
    assert_eq!(series.len(), 6);
    assert!(
        series
            .iter()
            .all(|s| s.kind == matrust::plot::PlotKind::Patch
                && s.patch_face_count() == 1
                && s.z.len() == 4
                && s.face_alpha == Some(0.4))
    );
    assert!(
        e.figure
            .as_ref()
            .unwrap()
            .svg()
            .contains("fill-opacity=\"0.4\"")
    );
    assert!(
        e.execute("createMask(r,4,4)")
            .unwrap_err()
            .contains("not defined for images.roi.Cuboid")
    );
    assert!(
        e.execute("inROI(r,1,2)")
            .unwrap_err()
            .contains("needs x, y and z")
    );
}

#[test]
fn image_roi_b_interactive_and_invalid_forms_are_explicit() {
    for &(class, draw, _) in CLASSES {
        for source in [
            draw.to_owned(),
            format!("{draw}('Color','r')"),
            format!("images.roi.{class}"),
        ] {
            let err = Engine::default().execute(&source).unwrap_err();
            assert!(
                err.contains("interactive ROI drawing needs the desktop figure"),
                "{source}: {err}"
            );
        }
    }
    for (source, expected) in [
        ("drawpolygon('Position',[1 2 3;4 5 6])", "N-by-2"),
        ("drawpolygon('Position',[1 2;3 4])", "at least three"),
        ("drawpolyline('Position',[1 2;NaN 3])", "finite"),
        (
            "drawfreehand('Position',[1 2;3 4],'Smoothing',-1)",
            "Smoothing",
        ),
        (
            "drawfreehand('Position',[1 2;3 4],'Waypoints',[1;0])",
            "logical N-by-1",
        ),
        (
            "drawfreehand('Position',[1 2;3 4],'Waypoints',logical([1;0;1]))",
            "matching Position",
        ),
        ("drawcuboid('Position',[0 0 0 -1 2 3])", "nonnegative"),
        (
            "drawcuboid('Position',[0 0 0 1 2 3],'RotationAngle',1)",
            "1-by-3",
        ),
        (
            "createMask(drawpolygon('Position',[1e14 1;2 2;3 1]),4,4)",
            "1e12",
        ),
    ] {
        let err = Engine::default().execute(source).unwrap_err();
        assert!(err.contains(expected), "{source}: {err}");
    }
}

#[test]
fn image_roi_b_resource_limits_are_bounded() {
    let mut e = Engine::default();
    run(&mut e, "r=drawpolygon('Position',[1 1;2 1;2 2]);");
    assert!(
        e.execute("createMask(r,1000000000,1000000000)")
            .unwrap_err()
            .contains("workspace")
    );
    assert!(
        e.execute("drawpolyline('Position',zeros(65537,2))")
            .is_err()
    );
    run(
        &mut e,
        "p=drawpolyline('Position',[1 1;10000000 1;1 1;10000000 1]);",
    );
    assert!(
        e.execute("createMask(p,1,1)")
            .unwrap_err()
            .contains("work limit")
    );
    run(
        &mut e,
        "r=drawpolygon('Position',ones(50001,2)); x=ones(1,1000);",
    );
    assert!(
        e.execute("inROI(r,x,x)")
            .unwrap_err()
            .contains("edge-test work limit")
    );
}

#[test]
fn image_roi_b_help_examples_execute() {
    let source = include_str!("../assets/help/functions.md");
    for &(class, draw, _) in CLASSES {
        for name in [format!("images.roi.{class}"), draw.into()] {
            let header = format!("## {name}\n");
            let page = source
                .split(&header)
                .nth(1)
                .unwrap()
                .split("\n## ")
                .next()
                .unwrap();
            let mut e = Engine::default();
            let mut count = 0;
            for example in page.lines().filter_map(|l| l.strip_prefix("Example: ")) {
                run(&mut e, example);
                count += 1;
            }
            assert!(count > 0, "{name}");
        }
    }
}

#[test]
#[ignore = "manual gate-profile timing with 1 and N workers"]
fn image_roi_b_benchmark() {
    use std::time::Instant;
    let workers = std::env::var("MATRUST_ROI_B_WORKERS")
        .unwrap_or("1".into())
        .parse()
        .unwrap();
    matrust::initialize_worker_pool(workers).unwrap();
    eprintln!(
        "workers={workers}; gate profile inherits release; ROI kernels serial; bounded 1024x1024 masks / 100000 points"
    );
    let mut e = Engine::default();
    run(
        &mut e,
        "p=drawpolygon('Position',[20 20;900 30;850 900;30 850]); l=drawpolyline('Position',[1 1;1024 1024;1 1024]); c=drawcuboid('Position',[0 0 0 1 1 1]); x=linspace(-1,2,100000);",
    );
    for (name, code) in [
        ("polygon1024", "b=createMask(p,1024,1024);"),
        ("polyline1024", "b=createMask(l,1024,1024);"),
        ("cuboid100k", "b=inROI(c,x,x,x);"),
        ("polygon_inroi100k", "b=inROI(p,x,x);"),
    ] {
        let start = Instant::now();
        for _ in 0..20 {
            run(&mut e, code);
        }
        eprintln!("{name}: {:?} / 20 calls", start.elapsed());
    }
}
