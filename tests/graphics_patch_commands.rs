use matrust::{Array, Engine, GraphicsKind, Matrix, files, plot::PlotKind};
use std::{collections::BTreeMap, sync::atomic::AtomicBool};

fn text(e: &Engine, name: &str) -> String {
    let Array::Character(value) = e.array(name).unwrap() else {
        panic!("Expected character row");
    };
    value.to_utf8(&AtomicBool::new(false)).unwrap()
}
fn same_handle(e: &Engine, left: &str, right: &str) {
    let Array::Graphics(a) = e.array(left).unwrap() else {
        panic!()
    };
    let Array::Graphics(b) = e.array(right).unwrap() else {
        panic!()
    };
    assert!(
        a.scalar_handle()
            .unwrap()
            .same_object(b.scalar_handle().unwrap())
    );
}

#[test]
fn patch_commands_retain_one_object_exact_faces_and_add_without_clearing() {
    let mut e = Engine::default();
    e.execute("f=figure(1);a=gca;line_h=plot(a,[0 1],[2 3]);X=[-0 2;1 3;1 3;-0 2];Y=[0 1;0 1;1 2;1 2];p=patch('Parent',a,'XData',X,'YData',Y,'FaceColor',[1 0 .5],'EdgeColor','none');alias=p;C={p};again=C{1};parent=get(p,'Parent');kind=get(p,'Type');set(p,'DisplayName','filled faces','Visible','off');").unwrap();
    same_handle(&e, "p", "alias");
    same_handle(&e, "p", "again");
    same_handle(&e, "a", "parent");
    let f = e.figure.as_ref().unwrap();
    assert_eq!(f.series.len(), 2);
    let s = &f.series[1];
    assert_eq!(s.kind, PlotKind::Patch);
    assert_eq!(s.patch_face_count(), 2);
    for (i, p) in s.points.iter().enumerate() {
        assert_eq!(p[0].to_bits(), e.variables["X"].data()[i].to_bits());
        assert_eq!(p[1].to_bits(), e.variables["Y"].data()[i].to_bits());
    }
    assert_eq!(s.color, [255, 0, 128]);
    assert!(!s.visible);
    assert_eq!(s.label, "filled faces");
    assert_eq!(text(&e, "kind"), "patch");
    let shared = s.points.clone();
    e.execute("figure(2);set(alias,'FaceColor',[0 1 0],'Visible','on');still=isgraphics(line_h);")
        .unwrap();
    assert_eq!(e.current_figure, 2);
    assert_eq!(e.logical_variables["still"].data(), &[1]);
    let s = &e.figures().find(|(id, _)| *id == 1).unwrap().1.series[1];
    assert!((shared).same_storage(&s.points));
    assert_eq!(s.color, [0, 255, 0]);
    assert!(s.visible);
}

#[test]
fn textbox_aliases_target_other_figures_and_survive_hold_off_replacement() {
    let mut e = Engine::default();
    e.execute("f=figure(1);a=gca;t=annotation(f,'textbox',[0 .9 1 .1],'String','literal < & text','Interpreter','none','EdgeColor','none','HorizontalAlignment','center','FontWeight','bold');alias=t;holder={t};again=holder{1};parent=get(t,'Parent');figure(2);set(again,'String','updated','Color',[0 .5 1],'FontSize',18);value=get(alias,'String');position=get(t,'Position');").unwrap();
    same_handle(&e, "t", "alias");
    same_handle(&e, "t", "again");
    same_handle(&e, "f", "parent");
    let Array::Graphics(h) = e.array("t").unwrap() else {
        panic!()
    };
    assert_eq!(h.scalar_handle().unwrap().kind(), GraphicsKind::TextBox);
    assert_eq!(e.current_figure, 2);
    assert_eq!(text(&e, "value"), "updated");
    e.execute("plot(a,[0 1],[2 3]);live=isgraphics(t);")
        .unwrap();
    assert_eq!(
        e.current_figure, 1,
        "Existing high-level targeted plotting selects its figure"
    );
    assert_eq!(e.variables["position"].data(), &[0., 0.9, 1., 0.1]);
    assert_eq!(e.logical_variables["live"].data(), &[1]);
    let f = e.figures().find(|(id, _)| *id == 1).unwrap().1;
    assert_eq!(f.textboxes.len(), 1);
    assert_eq!(f.textboxes[0].color, [0, 128, 255]);
    assert_eq!(f.textboxes[0].font_size, 18.);
    assert!(f.textboxes[0].bold);
    assert_eq!(f.series.len(), 1);
    e.execute("close(f);replacement=figure(1);stale=isgraphics(alias);")
        .unwrap();
    assert_eq!(e.logical_variables["stale"].data(), &[0]);
    assert!(e.execute("set(alias,'String','must not attach');").is_err());
    assert!(e.figure.as_ref().unwrap().textboxes.is_empty());
}

#[test]
fn invalid_patch_and_textbox_properties_leave_graph_and_aliases_unchanged() {
    let mut e = Engine::default();
    e.execute("f=figure;a=gca;p=patch(a,'XData',[0;1;0],'YData',[0;0;1],'FaceColor',[1 0 0],'EdgeColor','none');t=annotation(f,'textbox',[0 .9 1 .1],'String','kept','Interpreter','none','EdgeColor','none');").unwrap();
    let before = e.figure.clone().unwrap();
    let workspace = e.workspace();
    for command in [
        "patch(a,'XData',[0;1],'YData',[0;0],'FaceColor',[1 0 0],'EdgeColor','none');",
        "patch(a,'XData',[0;1;0],'YData',[0;0;1],'FaceColor','unknown-patch-color');",
        "patch(a,'Parent',a,'XData',[0;1;0],'YData',[0;0;1],'FaceColor',[1 0 0],'EdgeColor','none');",
        "patch(a,'XData',[0;1;0],'YData',[0;0;1],'FaceColor',[1 0 0],'EdgeColor','none','Marker','o');",
        "annotation(f,'textbox',[0 0 .5 .1],'Interpreter','none','EdgeColor','red');",
        "set(t,'String','not published','FontSize',201);",
        "set(t,'Color',[0 1 0],'Interpreter','invalid');",
        "set(p,'FaceColor',[0 1 0],'EdgeColor','unknown-patch-edge');",
        "set(p,'XData',[0;1]);",
        "set(t,'Position',[0 0 -0.2 .5]);",
    ] {
        assert!(e.execute(command).is_err(), "{command}");
        assert!(
            before.same_snapshot(e.figure.as_ref().unwrap()),
            "{command}"
        );
        for (name, value) in &workspace {
            assert!(value.same_snapshot(&e.array(name).unwrap()));
        }
    }
}

#[test]
fn patch_graph_face_limit_and_textbox_aggregate_budget_reject_atomically() {
    let mut e = Engine::default();
    let x = Matrix::from_column_vec(3, 10_000, (0..10_000).flat_map(|_| [0., 1., 0.]).collect())
        .unwrap();
    let y = Matrix::from_column_vec(3, 10_000, (0..10_000).flat_map(|_| [0., 0., 1.]).collect())
        .unwrap();
    e.merge_workspace(BTreeMap::from([
        ("X".into(), Array::from(x)),
        ("Y".into(), Array::from(y)),
    ]))
    .unwrap();
    e.execute(
        "f=figure;a=gca;p=patch(a,'XData',X,'YData',Y,'FaceColor',[1 0 0],'EdgeColor','none');",
    )
    .unwrap();
    let before = e.figure.clone().unwrap();
    assert!(
        e.execute(
            "patch(a,'XData',[0;1;0],'YData',[0;0;1],'FaceColor',[1 0 0],'EdgeColor','none');"
        )
        .unwrap_err()
        .contains("face budget")
    );
    assert!(before.same_snapshot(e.figure.as_ref().unwrap()));
    e.execute("clf;").unwrap();
    let payload = "x".repeat(4096);
    for _ in 0..4 {
        e.execute(&format!("annotation('textbox',[0 0 1 .1],'String','{payload}','Interpreter','none','EdgeColor','none');")).unwrap();
    }
    let before = e.figure.clone().unwrap();
    assert!(
        e.execute(
            "annotation('textbox',[0 0 1 .1],'String','x','Interpreter','none','EdgeColor','none');"
        )
        .is_err()
    );
    assert!(before.same_snapshot(e.figure.as_ref().unwrap()));
}

#[test]
fn created_objects_native_roundtrip_preserves_geometry_but_not_live_identity() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    e.execute("f=figure;a=gca;p=patch(a,'XData',[0;1;0],'YData',[0;0;1],'FaceColor',[1 0 0],'EdgeColor','none');t=annotation(f,'textbox',[0 .9 1 .1],'String','literal & title','Interpreter','none','EdgeColor','none');savefig(f,'scene.mfig');").unwrap();
    let before = e.figure.clone().unwrap();
    let decoded = files::load_figure(&dir.path().join("scene.mfig")).unwrap();
    assert_eq!(before.svg(), decoded.svg());
    assert_eq!(before.textboxes, decoded.textboxes);
    assert_eq!(before.series[0].points, decoded.series[0].points);
    assert!(
        !before.textboxes[0]
            .identity
            .same_object(&decoded.textboxes[0].identity)
    );
    e.execute("g=openfig('scene.mfig');old_live=isgraphics(t);close(f);old_stale=isgraphics(t);")
        .unwrap();
    assert_eq!(e.logical_variables["old_live"].data(), &[1]);
    assert_eq!(e.logical_variables["old_stale"].data(), &[0]);
    assert_eq!(
        e.figure.as_ref().unwrap().textboxes[0].text,
        "literal & title"
    );
}

fn scalar(e: &Engine, name: &str) -> f64 {
    e.variables[name].data()[0]
}

/// `fill` and `fill-opacity` of each painted patch polygon, in document order.
fn painted_fills(svg: &str) -> Vec<(String, String)> {
    let mut fills = Vec::new();
    let mut rest = svg;
    while let Some(start) = rest.find("<polygon fill=\"") {
        rest = &rest[start + "<polygon fill=\"".len()..];
        let color = rest.split('"').next().unwrap().to_owned();
        let header = rest.split("points=\"").next().unwrap();
        let opacity = header
            .split("fill-opacity=\"")
            .nth(1)
            .map(|v| v.split('"').next().unwrap().to_owned())
            .unwrap_or_else(|| "1".into());
        fills.push((color, opacity));
    }
    fills
}

fn red_polygon(svg: &str) -> String {
    let start = svg.find("<polygon fill=\"#ff0000\"").unwrap();
    let end = svg[start..].find("/>").unwrap();
    svg[start..start + end].to_owned()
}

#[test]
fn indexed_patch_face_alpha_stays_while_only_none_hides_the_fill() {
    let mut e = Engine::default();
    e.execute(
        "xlim([-1 2]); ylim([-1 2]); \
         p=patch('Faces',[1 2 3],'Vertices',[0 0 1;1 0 1;0 1 1],'FaceAlpha',.25); \
         a=p.FaceAlpha;",
    )
    .unwrap();
    assert_eq!(scalar(&e, "a"), 0.25);
    assert_eq!(
        painted_fills(&e.figure.as_ref().unwrap().svg()),
        vec![("#000000".into(), "0.25".into())]
    );
    let edge = e.figure.as_ref().unwrap().series[0].face_edge_color;
    for (color, fill) in [
        ("'r'", Some("#ff0000")),
        ("'none'", None),
        ("'b'", Some("#0000ff")),
    ] {
        e.execute(&format!("p.FaceColor={color}; a=p.FaceAlpha;"))
            .unwrap();
        assert_eq!(scalar(&e, "a"), 0.25, "{color}");
        let figure = e.figure.as_ref().unwrap();
        let series = &figure.series[0];
        assert_eq!(series.face_alpha, Some(0.25), "{color}");
        assert_eq!(series.face_edge_color, edge, "{color}");
        assert_eq!(series.edge_alpha, None, "{color}");
        let fills = painted_fills(&figure.svg());
        match fill {
            Some(hex) => assert_eq!(fills, vec![(hex.into(), "0.25".into())], "{color}"),
            None => {
                assert!(series.face_color_none, "{color}");
                assert!(fills.is_empty(), "{color}: {fills:?}");
                assert!(figure.svg().contains("stroke=\"#000000\""));
            }
        }
    }
    e.execute("p.FaceAlpha=0; p.FaceColor='g'; a=p.FaceAlpha;")
        .unwrap();
    assert_eq!(scalar(&e, "a"), 0.);
    let figure = e.figure.as_ref().unwrap();
    assert_eq!(figure.series[0].face_alpha, Some(0.));
    assert_eq!(figure.series[0].color, [0, 255, 0]);
    assert!(!figure.series[0].face_color_none);
    assert!(painted_fills(&figure.svg()).is_empty());

    e.execute(
        "figure; xlim([-1 2]); ylim([-1 2]); \
         q=patch('Faces',[1 2 3],'Vertices',[0 0 1;1 0 1;0 1 1],'FaceColor','none','FaceAlpha',0); \
         z=q.FaceAlpha;",
    )
    .unwrap();
    assert_eq!(scalar(&e, "z"), 0.);
    assert!(painted_fills(&e.figure.as_ref().unwrap().svg()).is_empty());
    e.execute("q.FaceColor='r'; z=q.FaceAlpha;").unwrap();
    assert_eq!(scalar(&e, "z"), 0.);
    assert_eq!(e.figure.as_ref().unwrap().series[0].color, [255, 0, 0]);
    assert!(painted_fills(&e.figure.as_ref().unwrap().svg()).is_empty());

    e.execute(
        "figure; xlim([-1 2]); ylim([-1 2]); \
         m=patch('Faces',[1 2 3],'Vertices',[0 0 1;1 0 1;0 1 1],'FaceColor','flat','FaceAlpha',.25); \
         mode=m.FaceColor; a=m.FaceAlpha;",
    )
    .unwrap();
    assert_eq!(text(&e, "mode"), "flat");
    assert_eq!(scalar(&e, "a"), 0.25);
    assert!(e.figure.as_ref().unwrap().series[0].face_color_none);
    assert!(painted_fills(&e.figure.as_ref().unwrap().svg()).is_empty());
    e.execute("m.FaceColor='r'; a=m.FaceAlpha;").unwrap();
    assert_eq!(scalar(&e, "a"), 0.25);
    assert_eq!(
        painted_fills(&e.figure.as_ref().unwrap().svg()),
        vec![("#ff0000".into(), "0.25".into())]
    );

    e.execute(
        "figure; xlim([-1 2]); ylim([-1 2]); \
         c=patch('Faces',[1 2 3],'Vertices',[0 0 1;1 0 1;0 1 1], \
         'FaceVertexCData',[0;1;2],'FaceColor','flat','FaceAlpha',.25,'EdgeColor','none'); \
         a=c.FaceAlpha;",
    )
    .unwrap();
    assert_eq!(scalar(&e, "a"), 0.25);
    let mapped = painted_fills(&e.figure.as_ref().unwrap().svg());
    assert_eq!(mapped.len(), 1);
    assert_eq!(mapped[0].1, "0.25");
    e.execute("c.FaceColor='none'; a=c.FaceAlpha;").unwrap();
    assert_eq!(scalar(&e, "a"), 0.25);
    assert!(painted_fills(&e.figure.as_ref().unwrap().svg()).is_empty());
    e.execute("c.FaceColor='flat'; a=c.FaceAlpha;").unwrap();
    assert_eq!(scalar(&e, "a"), 0.25);
    assert_eq!(painted_fills(&e.figure.as_ref().unwrap().svg()), mapped);
}

fn projected_paint(figure: &matrust::plot::Figure) -> Vec<([u8; 3], Option<f64>)> {
    let display = matrust::plot::view3d::display_view(&figure.axes);
    let patches: Vec<_> = display
        .series
        .iter()
        .filter(|s| s.kind == PlotKind::Patch)
        .collect();
    assert_eq!(patches.len(), 2);
    let drawn = patches
        .iter()
        .find(|s| s.patch_face_count() == 2)
        .expect("merged host");
    let separate = patches
        .iter()
        .find(|s| s.patch_face_count() == 0)
        .expect("separately drawn mesh");
    assert!(drawn.face_styles.is_some());
    let model = figure
        .series
        .iter()
        .find(|s| s.identity.same_object(&separate.identity))
        .unwrap();
    assert_eq!(separate.face_color_none, model.face_color_none);
    assert_eq!(separate.face_alpha, Some(0.25));
    assert_eq!(model.face_alpha, Some(0.25));
    let mut faces = Vec::new();
    for face in 0..drawn.patch_face_count() {
        let color = drawn.face_fill_color(face).unwrap_or(drawn.color);
        let alpha = drawn.face_style(face).alpha;
        if alpha == Some(0.25) {
            assert_eq!(color, [255, 0, 0]);
        } else {
            assert_eq!(alpha, Some(0.));
            assert_eq!(color, [0, 0, 0]);
        }
        faces.push((color, alpha));
    }
    faces.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.partial_cmp(&b.1).unwrap()));
    faces
}

#[test]
fn indexed_hidden_fill_does_not_steal_a_neighbors_quarter_alpha() {
    let hidden = "patch('Faces',[1 2 3],'Vertices',[0 0 0;1 0 0;0 1 0],'FaceColor','none','FaceAlpha',.25,'EdgeColor','none')";
    let colored = "patch('Faces',[1 2 3],'Vertices',[2 0 1;3 0 1;2 1 1],'FaceColor','r','FaceAlpha',.25,'EdgeColor','none')";
    let mut forward = None;
    let mut forward_svg = String::new();
    for (first, second) in [(hidden, colored), (colored, hidden)] {
        let mut e = Engine::default();
        e.execute(&format!(
            "h={first}; k={second}; xlim([0 3]); ylim([0 1]); zlim([0 1]); view(3); \
             ha=h.FaceAlpha; ka=k.FaceAlpha;"
        ))
        .unwrap();
        assert_eq!(scalar(&e, "ha"), 0.25);
        assert_eq!(scalar(&e, "ka"), 0.25);
        let figure = e.figure.as_ref().unwrap();
        let paint = projected_paint(figure);
        let svg = figure.svg();
        let fills = painted_fills(&svg);
        assert_eq!(fills, vec![("#ff0000".into(), "0.25".into())]);
        assert!(!svg.contains("<polygon fill=\"#000000\""));
        let polygon = red_polygon(&svg);
        match forward {
            None => {
                forward = Some(paint);
                forward_svg = polygon;
            }
            Some(ref expected) => {
                assert_eq!(&paint, expected);
                assert_eq!(polygon, forward_svg);
            }
        }
    }
}

#[test]
fn round_3_indexed_patch_takes_per_vertex_cdata_with_three_column_vertices() {
    // varFEM tool/showsolution.m: the solution as the z column and the colour.
    let mut e = Engine::default();
    e.execute(
        "node=[0 0;1 0;0 1]; elem=[1 2 3]; u=[0;1;2]; \
         h = patch('Faces',elem,'Vertices',[node u],'FaceColor','interp','CData',u); \
         fc = get(h,'FaceColor'); v = get(h,'Vertices'); c = get(h,'FaceVertexCData');",
    )
    .unwrap();
    assert_eq!(text(&e, "fc"), "interp");
    let v = &e.variables["v"];
    assert_eq!((v.rows(), v.cols()), (3, 3));
    assert_eq!(v.data()[6..], [0., 1., 2.]);
    assert_eq!(e.variables["c"].data(), [0., 1., 2.]);
    // Indexed CData retains its documented column form; malformed
    // coordinate CData remains an atomic error.
    for bad in [
        "patch([0 1 0],[0 0 1],'r','CData',[1 2 3 4])",
        "patch('Faces',[1 2 3],'Vertices',[0 0;1 0;0 1],'FaceColor','interp','CData',[1 2 3])",
    ] {
        assert!(e.execute(bad).is_err(), "{bad}");
    }
}

fn patch_same_matrix(left: &Matrix, right: &Matrix) {
    assert_eq!((left.rows(), left.cols()), (right.rows(), right.cols()));
    assert_eq!(left.data(), right.data());
}

#[test]
fn patch_polygons_shapes_padding_defaults_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = Engine::default();
    e.set_file_directory(dir.path()).unwrap();
    e.execute("F=[1 2 3 NaN NaN;1 2 3 4 5];V=[0 0;2 0;2 1;1 2;0 1];p=patch('Faces',F,'Vertices',V,'FaceColor','r');ff=get(p,'Faces');vv=get(p,'Vertices');xx=get(p,'XData');ec=get(p,'EdgeColor');").unwrap();
    assert_eq!((e.variables["ff"].rows(), e.variables["ff"].cols()), (2, 5));
    assert!(e.variables["ff"].get(0, 3).is_nan());
    patch_same_matrix(&e.variables["vv"], &e.variables["V"]);
    assert_eq!((e.variables["xx"].rows(), e.variables["xx"].cols()), (5, 2));
    assert!(e.variables["xx"].get(3, 0).is_nan());
    assert_eq!(e.variables["ec"].data(), [0.; 3]);
    let figure = e.figure.clone().unwrap();
    assert_eq!(figure.series[0].patch_face_count(), 2);
    assert_eq!(figure.svg().matches("<polygon fill=\"#ff0000\"").count(), 4);
    #[cfg(feature = "plot-export")]
    for extension in ["svg", "eps", "pdf", "png"] {
        if extension == "eps" {
            matrust::export::export_eps_with_cancel(
                &figure,
                &dir.path().join("polygons.eps"),
                matrust::plot::Canvas::default(),
                &AtomicBool::new(false),
            )
            .unwrap();
        } else {
            e.execute(&format!("exportgraphics(gcf,'polygons.{extension}');"))
                .unwrap();
        }
        assert!(
            std::fs::metadata(dir.path().join(format!("polygons.{extension}")))
                .unwrap()
                .len()
                > 100
        );
    }
    for extension in ["mfig", "fig"] {
        let path = dir.path().join(format!("polygons.{extension}"));
        files::save_figure(&path, &figure).unwrap();
        let decoded = files::load_figure(&path).unwrap();
        let m = decoded.series[0].indexed_patch.as_ref().unwrap();
        assert_eq!((m.faces.rows(), m.faces.cols()), (2, 5));
        assert!(m.faces.get(0, 3).is_nan());
        patch_same_matrix(&m.vertices, &e.variables["V"]);
        assert_eq!(decoded.svg(), figure.svg(), "{extension}");
    }
    let script = files::matlab_plot_script(&figure, &AtomicBool::new(false)).unwrap();
    let mut replay = Engine::default();
    replay.execute(&script).unwrap();
    let mesh = replay.figure.as_ref().unwrap().series[0]
        .indexed_patch
        .as_ref()
        .unwrap();
    assert!(mesh.faces.get(0, 3).is_nan());
    patch_same_matrix(&mesh.vertices, &e.variables["V"]);
    e.execute("figure; q=patch('XData',[0 2 2 1 1 0],'YData',[0 0 1 1 2 2],'FaceColor','g');x=get(q,'XData');v=get(q,'Vertices');f=get(q,'Faces');ec=get(q,'EdgeColor');").unwrap();
    assert_eq!((e.variables["x"].rows(), e.variables["x"].cols()), (6, 1));
    assert_eq!(e.variables["ec"].data(), [0.; 3]);
    assert_eq!((e.variables["v"].rows(), e.variables["v"].cols()), (6, 2));
    assert_eq!((e.variables["f"].rows(), e.variables["f"].cols()), (1, 6));
    e.execute("figure;patch([0 1 2 1],[1 0 1 2],'b');").unwrap();
    e.execute("figure;patch([0 1 2 1],[1 0 1 2],[0 0 1]);")
        .unwrap();
    assert_eq!(e.figure.as_ref().unwrap().series[0].color, [0, 0, 255]);
}

#[test]
fn patch_numeric_colors_flat_interp_clim_and_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    for (c, mode) in [
        ("2", "flat"),
        ("[0 5]", "flat"),
        ("[0;1;2;3;4]", "interp"),
        ("[0 1;1 2;2 3;3 4;4 5]", "interp"),
    ] {
        let mut e = Engine::default();
        e.execute(&format!("X=[0 3;2 5;2 5;1 4;0 3];Y=[0 0;0 0;1 1;2 2;1 1];p=patch(X,Y,{c});fc=get(p,'FaceColor');colormap([1 0 0;0 1 0;0 0 1]);caxis([0 5]);")).unwrap();
        assert_eq!(text(&e, "fc"), mode);
        let before = e.figure.clone().unwrap();
        if c == "[0 5]" {
            assert_eq!(
                before.series[0].face_colors.as_deref().unwrap(),
                [[255, 0, 0], [0, 0, 255]]
            );
        }
        assert!(!before.svg().is_empty());
        if mode == "interp" {
            let svg = before.svg();
            assert!(
                svg.matches("<polygon fill=").count() > 8,
                "Gouraud tiles must retain varying vertex colors"
            );
        }
        for extension in ["mfig", "fig"] {
            let path = dir.path().join(format!("color.{extension}"));
            files::save_figure(&path, &before).unwrap();
            let after = files::load_figure(&path).unwrap();
            patch_same_matrix(
                after.series[0]
                    .indexed_patch
                    .as_ref()
                    .unwrap()
                    .colors
                    .as_ref()
                    .unwrap(),
                before.series[0]
                    .indexed_patch
                    .as_ref()
                    .unwrap()
                    .colors
                    .as_ref()
                    .unwrap(),
            );
            assert_eq!(after.svg(), before.svg(), "{mode} {extension}");
        }
        let script = files::matlab_plot_script(&before, &AtomicBool::new(false)).unwrap();
        let mut replay = Engine::default();
        replay.execute(&script).unwrap();
        patch_same_matrix(
            replay.figure.as_ref().unwrap().series[0]
                .indexed_patch
                .as_ref()
                .unwrap()
                .colors
                .as_ref()
                .unwrap(),
            before.series[0]
                .indexed_patch
                .as_ref()
                .unwrap()
                .colors
                .as_ref()
                .unwrap(),
        );
        e.execute("caxis([-5 5]);").unwrap();
        assert_ne!(e.figure.as_ref().unwrap().svg(), before.svg());
    }
    let mut e = Engine::default();
    e.execute("p=patch([0 2 2 1 0],[0 0 1 2 1],[0 2 4 5 2],[0 1 2 3 4]);view(3);")
        .unwrap();
    let display = matrust::plot::view3d::display_view(&e.figure.as_ref().unwrap().axes);
    assert!(display.series[0].patch_corner_values(0).is_some());
    assert!(!e.figure.as_ref().unwrap().svg().is_empty());
    for extension in ["mfig", "fig"] {
        let path = dir.path().join(format!("three-d.{extension}"));
        files::save_figure(&path, e.figure.as_ref().unwrap()).unwrap();
        let after = files::load_figure(&path).unwrap();
        assert_eq!(after.series[0].z, e.figure.as_ref().unwrap().series[0].z);
        assert_eq!(after.series[0].patch.unwrap().vertices_per_face(), 5);
        assert_eq!(
            after.axes.color_limits(),
            e.figure.as_ref().unwrap().axes.color_limits()
        );
    }
    e.execute("patch([3 4 3],[0 0 1],[0 0 0],10);").unwrap();
    let mixed = matrust::plot::view3d::display_view(&e.figure.as_ref().unwrap().axes);
    assert!(
        (0..mixed.series[0].patch_face_count())
            .any(|face| mixed.series[0].patch_corner_values(face).is_some())
    );
    assert!(
        (0..mixed.series[0].patch_face_count())
            .any(|face| mixed.series[0].patch_corner_values(face).is_none())
    );
    let path = dir.path().join("mixed.fig");
    files::save_figure(&path, e.figure.as_ref().unwrap()).unwrap();
    let mixed_after = files::load_figure(&path).unwrap();
    assert_eq!(
        mixed_after.axes.color_limits(),
        e.figure.as_ref().unwrap().axes.color_limits()
    );
    assert_eq!(
        mixed_after.series[0].face_colors,
        e.figure.as_ref().unwrap().series[0].face_colors
    );
    let mut triangle = Engine::default();
    triangle
        .execute("patch([0 1 0],[0 0 1],[0;1;2]); colormap([1 0 0;0 0 1]); caxis([0 2]);")
        .unwrap();
    let svg = triangle.figure.as_ref().unwrap().svg();
    assert!(
        svg.matches("<polygon fill=").count() > 8,
        "Gouraud tiles must retain varying vertex colors"
    );
    assert!(
        e.execute("patch([0 1 0],[0 0 1],'unknown-patch-color')")
            .unwrap_err()
            .contains("Unsupported color name")
    );
}

#[test]
fn patch_interp_constructor_set_and_exchange_retain_vertex_colors_and_edges() {
    let dir = tempfile::tempdir().unwrap();
    let map = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    for create in [
        "p=patch([0;2;0],[0;0;2],[0;1;2],[0;1;2],'FaceColor','interp','EdgeColor','interp');",
        "p=patch('Faces',[1 2 3],'Vertices',[0 0 0;2 0 1;0 2 2],'FaceVertexCData',[0;1;2],'FaceColor','interp','EdgeColor','interp');",
        "p=patch('Faces',[1 2 3],'Vertices',[0 0 0;2 0 1;0 2 2]);set(p,'FaceColor','interp','EdgeColor','interp','FaceVertexCData',[0;1;2]);",
        "p=patch('XData',[0;2;0],'YData',[0;0;2],'ZData',[0;1;2],'CData',[0;1;2],'FaceColor','interp','EdgeColor','interp');",
        "p=patch([0;2;0],[0;0;2],'r');set(p,'CData',[0;1;2],'FaceColor','interp','EdgeColor','interp');",
    ] {
        let mut e = Engine::default();
        e.execute(&format!("{create}colormap([1 0 0;0 1 0;0 0 1]);caxis([0 2]);fc=get(p,'FaceColor');ec=get(p,'EdgeColor');cd=get(p,'FaceVertexCData');")).unwrap();
        assert_eq!(text(&e, "fc"), "interp");
        assert_eq!(text(&e, "ec"), "interp");
        assert_eq!(e.variables["cd"].data(), &[0., 1., 2.]);
        let figure = e.figure.clone().unwrap();
        let source = &figure.series[0];
        assert!(source.patch_gouraud(0));
        assert_eq!(
            source.patch_edge_colors(0).unwrap(),
            vec![[255, 0, 0], [0, 255, 0], [0, 0, 255]]
        );
        let display = matrust::plot::view3d::display_view(&figure.axes);
        let drawn = &display.series[0];
        assert!(drawn.patch_gouraud(0));
        assert_eq!(drawn.patch_corner_values(0).unwrap(), vec![0., 1., 2.]);
        assert_eq!(drawn.patch_edge_colors(0), source.patch_edge_colors(0));
        let svg = figure.svg();
        for hex in ["#ff0000", "#00ff00", "#0000ff"] {
            assert!(
                svg.contains(&format!("stroke=\"{hex}\"")),
                "start-vertex outline {hex}"
            );
        }
        for extension in ["fig", "mfig"] {
            let path = dir.path().join(format!("interp.{extension}"));
            files::save_figure(&path, &figure).unwrap();
            let decoded = files::load_figure(&path).unwrap();
            assert_eq!(decoded.svg(), svg, "{create}: {extension}");
            let mesh = decoded.series[0].indexed_patch.as_ref().unwrap();
            assert_eq!(mesh.edge_mapped, Some(matrust::plot::IndexedColor::Interp));
            assert!(decoded.series[0].patch_gouraud(0));
        }
        let script = files::matlab_plot_script(&figure, &AtomicBool::new(false)).unwrap();
        let mut replay = Engine::default();
        replay.execute(&script).unwrap();
        assert_eq!(
            replay.figure.as_ref().unwrap().series[0].patch_edge_colors(0),
            source.patch_edge_colors(0)
        );
        assert!(replay.figure.as_ref().unwrap().series[0].patch_gouraud(0));
        // The two color vertices flanking the viewport cut must retain their
        // interpolated RGB, not the palette row of an interpolated scalar.
        let clipped = matrust::plot::gouraud_patch_triangle(
            [[0., 0.], [2., 0.], [0., 2.]],
            [0., 1., 2.],
            [0., 1., 0., 2.],
            &map,
            [0., 2.],
        );
        assert!(
            clipped
                .iter()
                .any(|v| v.point == [1., 0.] && v.rgb == [127.5, 127.5, 0.])
        );
        let points = source.points.clone();
        e.execute("set(p,'CData',[2;1;0]);caxis([0 4]);").unwrap();
        assert!(points.same_storage(&e.figure.as_ref().unwrap().series[0].points));
        assert_ne!(
            e.figure.as_ref().unwrap().series[0].patch_edge_colors(0),
            source.patch_edge_colors(0)
        );
    }
}

#[test]
fn patch_defaults_and_rgb_rows_are_independent_of_face_dimensions() {
    let mut e = Engine::default();
    e.execute("a=gca;p=patch('XData',[0;1;0],'YData',[0;0;1]);fc=get(p,'FaceColor');ec=get(p,'EdgeColor');").unwrap();
    assert_eq!(e.variables["fc"].data(), [0.; 3]);
    assert_eq!(e.variables["ec"].data(), [0.; 3]);
    for (x, y, z) in [
        ("[0;1;0]", "[0;0;1]", "[0;0;0]"),
        ("[0 2 4;1 3 5;0 2 4]", "[0 0 0;0 0 0;1 1 1]", "zeros(3,3)"),
        ("[0;1;1;0;0]", "[0;0;1;1;0]", "zeros(5,1)"),
    ] {
        for c in ["[1 0 0]", "'r'"] {
            e.execute(&format!(
                "p=patch(a,{x},{y},{z},{c});fc=get(p,'FaceColor');"
            ))
            .unwrap();
            assert_eq!(e.variables["fc"].data(), [1., 0., 0.]);
            assert_eq!(
                e.figure.as_ref().unwrap().series.last().unwrap().color,
                [255, 0, 0]
            );
        }
    }
    let before = e.figure.clone().unwrap();
    for invalid in ["[1 0 2]", "'unknown-patch-color'"] {
        assert!(
            e.execute(&format!("patch(a,[0;1;0],[0;0;1],[0;0;0],{invalid});"))
                .is_err()
        );
        assert!(before.same_snapshot(e.figure.as_ref().unwrap()));
    }
}

#[test]
fn textbox_defaults_to_tex_and_outline() {
    let mut e = Engine::default();
    e.execute("t=annotation('textbox',[0 0 .5 .1],'String','\\alpha');i=get(t,'Interpreter');")
        .unwrap();
    let svg = e.figure.as_ref().unwrap().svg();
    assert!(svg.contains("α") && svg.contains("stroke=\"black\""));
}

#[test]
fn patch_set_xdata_ydata_zdata_rebuilds_faces_and_vertices() {
    let mut e = Engine::default();
    // Single-face row-vector update (animate_quarter_car pattern).
    e.execute(
        "ax = gca; \
         h = patch(ax, [0 1 1 0], [0 0 1 1], [0.5 0.5 0.5], 'EdgeColor', 'k'); \
         set(h, 'XData', [2 4 4 2], 'YData', [1 1 3 3]); \
         vx = get(h, 'XData'); vy = get(h, 'YData'); v = get(h, 'Vertices'); f = get(h, 'Faces');",
    )
    .unwrap();
    assert_eq!(e.variables["vx"].data(), &[2., 4., 4., 2.]);
    assert_eq!(e.variables["vy"].data(), &[1., 1., 3., 3.]);
    assert_eq!(e.variables["v"].rows(), 4);
    assert_eq!(e.variables["v"].cols(), 2);
    assert_eq!(e.variables["v"].data(), &[2., 4., 4., 2., 1., 1., 3., 3.]);
    assert_eq!(e.variables["f"].rows(), 1);
    assert_eq!(e.variables["f"].cols(), 4);
    assert_eq!(e.variables["f"].data(), &[1., 2., 3., 4.]);
    // Multi-face matrix update (columns = faces) with ZData on an indexed patch.
    e.execute(
        "p = patch('Faces', [1 2 3], 'Vertices', [0 0; 1 0; 0 1]); \
         set(p, 'XData', [0 2; 1 3; 0 2], 'YData', [0 0; 0 0; 1 1], 'ZData', [1 4; 2 5; 3 6]); \
         v2 = get(p, 'Vertices'); f2 = get(p, 'Faces');",
    )
    .unwrap();
    assert_eq!((e.variables["v2"].rows(), e.variables["v2"].cols()), (6, 3));
    assert_eq!((e.variables["f2"].rows(), e.variables["f2"].cols()), (2, 3));
    assert_eq!(e.variables["f2"].data(), &[1., 4., 2., 5., 3., 6.]);
    // Size mismatch stays an error.
    assert!(
        e.execute("set(h, 'XData', [0 1 1], 'YData', [0 0 1 1]);")
            .is_err()
    );
    assert!(
        e.execute("set(p, 'XData', [0; 1; 0], 'YData', [0; 0; 1], 'ZData', [0; 1]);")
            .is_err()
    );
}
