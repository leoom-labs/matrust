use matrust::{
    Array, Engine, files,
    plot::{LegendState, MAX_PLOT_SERIES, PlotKind, Series},
};
use std::sync::atomic::AtomicBool;
const SETUP: &str = "f=figure(1);a=gca;h=plot(a,[0 1],[1 2],[0 1],[2 3],[0 1],[3 4]);hold(a,'on');";
fn entries(e: &Engine) -> Vec<String> {
    e.figure
        .as_ref()
        .unwrap()
        .legend_entries()
        .map(|(_, s)| s.label.clone())
        .collect()
}
fn text(e: &Engine, name: &str) -> String {
    let Array::Character(c) = e.array(name).unwrap() else {
        panic!()
    };
    c.to_utf8(&AtomicBool::new(false)).unwrap()
}

#[test]
fn explicit_subset_cell_labels_aliases_and_queries_retain_order_and_shared_samples() {
    let mut e = Engine::default();
    e.execute(SETUP).unwrap();
    let before = e.figure.clone().unwrap();
    e.execute("C={h(3),h(1)};L={'third','first'};lg=legend(a,[C{:}],L,'Interpreter','none','Location','southwest','AutoUpdate','off');alias=lg;holder={lg};again=holder{1};kind=get(lg,'Type');labels=get(lg,'String');first=labels{1};").unwrap();
    assert_eq!(entries(&e), ["third", "first"]);
    assert_eq!(text(&e, "kind"), "legend");
    assert_eq!(text(&e, "first"), "third");
    for n in ["alias", "again"] {
        let (Array::Graphics(a), Array::Graphics(b)) =
            (e.array("lg").unwrap(), e.array(n).unwrap())
        else {
            panic!()
        };
        assert!(
            a.scalar_handle()
                .unwrap()
                .same_object(b.scalar_handle().unwrap())
        );
    }
    for (a, b) in before.series.iter().zip(&e.figure.as_ref().unwrap().series) {
        assert!((a.points).same_storage(&b.points));
    }
    e.execute("figure(2);set(lg,'String',{'THIRD','FIRST'},'Visible','off');visible=get(alias,'Visible');").unwrap();
    assert_eq!(e.current_figure, 2);
    assert_eq!(text(&e, "visible"), "off");
    let f = e.figures().find(|(id, _)| *id == 1).unwrap().1;
    assert_eq!(
        f.legend_entries()
            .map(|(_, s)| s.label.to_string())
            .collect::<Vec<_>>(),
        ["THIRD", "FIRST"]
    );
}

#[test]
fn legend_autoupdate_empty_labels_reorder_remove_and_hide_off_have_real_identity() {
    let mut e = Engine::default();
    e.execute(SETUP).unwrap();
    e.execute("lg=legend(a,[h(3) h(1)],{'third',''},'Interpreter','none','AutoUpdate','off');q=plot(a,[0 1],[4 5],'DisplayName','fourth');").unwrap();
    assert_eq!(entries(&e), ["third"]);
    e.execute("set(lg,'AutoUpdate','on');r=plot(a,[0 1],[5 6],'DisplayName','fifth');legend(a,'hide');alive=isgraphics(lg);").unwrap();
    assert!(!e.figure.as_ref().unwrap().legend);
    assert_eq!(e.logical_variables["alive"].data(), [1]);
    assert_eq!(entries(&e), ["third", "fifth"]);
    let f = e.figure.as_mut().unwrap();
    f.series.swap(0, 2);
    f.validate().unwrap();
    assert_eq!(
        f.legend_entries().map(|(i, _)| i).collect::<Vec<_>>(),
        [0, 4]
    );
    f.remove_series(0).unwrap();
    f.validate().unwrap();
    assert_eq!(entries(&e), ["fifth"]);
    e.execute("legend(a,'show');legend(a,'off');dead=isgraphics(lg);fresh=legend(a,'show');")
        .unwrap();
    assert_eq!(e.logical_variables["dead"].data(), [0]);
    assert!(e.execute("set(lg,'Visible','on');").is_err());
    e.execute("hold(a,'off');plot(a,[0 1],[8 9]);stale=isgraphics(fresh);")
        .unwrap();
    assert_eq!(e.logical_variables["stale"].data(), [0]);
}

#[test]
fn legend_invalid_members_properties_and_labels_fail_without_publication() {
    let mut e = Engine::default();
    e.execute(SETUP).unwrap();
    e.execute("lg=legend(a,[h(3) h(1)],{'third','first'},'Interpreter','none');figure(2);b=gca;q=plot(b,[0 1],[7 8]);").unwrap();
    let before: Vec<_> = e.figures().map(|(n, f)| (n, f.clone())).collect();
    let alias = e.array("lg").unwrap();
    for script in [
        "legend(a,[h(1) q],{'x','y'},'Interpreter','none');",
        "legend(a,[h(1) h(1)],{'x','y'},'Interpreter','none');",
        "legend(a,h(1),{1},'Interpreter','none');",
        "set(lg,'Visible','off','Interpreter','invalid');",
        "set(lg,'String',{'changed'},'Visible','off');",
        "set(lg,'Box','maybe');",
    ] {
        assert!(e.execute(script).is_err(), "{script}");
        assert_eq!(e.current_figure, 2);
        for (n, f) in &before {
            assert!(f.same_snapshot(e.figures().find(|(id, _)| id == n).unwrap().1));
        }
        assert!(alias.same_snapshot(&e.array("lg").unwrap()));
    }
}

#[test]
fn explicit_legend_native_roundtrip_svg_and_matlab_reexport_preserve_membership() {
    let mut e = Engine::default();
    e.execute(SETUP).unwrap();
    e.execute(
        "lg=legend(a,[h(3) h(1)],{'third','first'},'Interpreter','none','AutoUpdate','off');",
    )
    .unwrap();
    e.figure.as_mut().unwrap().appearance = None; // Historical native capability.
    {
        let historical = e.figure.as_mut().unwrap();
        historical.axes.palette_cycle = None; // Empty layout axes are not in all_axes_mut().
        for axes in historical.all_axes_mut() {
            axes.palette_cycle = None;
            for series in &mut axes.series {
                series.auto_palette = None;
            }
        }
    }
    let original = e.figure.as_ref().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("legend.mfig");
    files::save_figure(&path, original).unwrap();
    let loaded = files::load_figure(&path).unwrap();
    assert_eq!(&std::fs::read(&path).unwrap()[..8], b"MATRFIGJ");
    assert!(original.axes.same_metadata(&loaded.axes));
    assert_eq!(original.svg(), loaded.svg());
    assert!(
        !original
            .legend_state
            .as_ref()
            .unwrap()
            .identity
            .same_object(&loaded.legend_state.as_ref().unwrap().identity)
    );
    assert_eq!(
        loaded.legend_members().map(|(i, _)| i).collect::<Vec<_>>(),
        [2, 0]
    );
    let svg = loaded.svg();
    assert!(svg.find(">third</text>").unwrap() < svg.find(">first</text>").unwrap());
    assert!(!svg.contains(">data2</text>"));
    let script = files::matlab_plot_script(original, &AtomicBool::new(false)).unwrap();
    assert!(script.contains("mr_legend_indices = [3 1];"));
    assert!(script.contains("'AutoUpdate','off'"));
    // The actual exported legend grammar executes through normal cells/CSL and
    // runtime dispatch. This does not claim the entire exporter already runs.
    e.execute("mr_series={h(1),h(2),h(3)};mr_labels={'first','second','third'};mr_legend_indices=[3 1];legend(a,[mr_series{mr_legend_indices}],mr_labels(mr_legend_indices),'Interpreter','none','Location','northeast','Visible','on','AutoUpdate','off');").unwrap();
    assert_eq!(entries(&e), ["third", "first"]);
    assert!(
        files::save_figure(
            &directory.path().join("unsupported.fig"),
            e.figure.as_ref().unwrap()
        )
        .is_err()
    );
}

#[test]
fn legend_metadata_bounds_duplicates_and_empty_subset_are_explicit() {
    let mut e = Engine::default();
    e.execute(SETUP).unwrap();
    e.execute("lg=legend(a,[],{},'Interpreter','none','AutoUpdate','off');")
        .unwrap();
    assert!(entries(&e).is_empty());
    assert!(e.figure.as_ref().unwrap().legend_state.is_some());
    let f = e.figure.as_mut().unwrap();
    let id = f.series[0].identity.clone();
    f.legend_state = Some(LegendState {
        identity: matrust::ObjectIdentity::default(),
        members: vec![id.clone(); 65],
        auto_update: false,
    });
    assert!(f.validate().unwrap_err().contains("axes membership"));
    f.legend_state.as_mut().unwrap().members = vec![id.clone(), id];
    assert!(f.validate().unwrap_err().contains("duplicate"));
    f.legend_state.as_mut().unwrap().members = vec![matrust::ObjectIdentity::default()];
    assert!(f.validate().unwrap_err().contains("belong"));
    f.legend_state.as_mut().unwrap().members.clear();
    f.legend_state.as_mut().unwrap().identity = f.identity.clone();
    assert!(f.validate().unwrap_err().contains("identity"));
}

#[test]
fn automatic_legend_membership_is_bounded_at_maximum_and_samples_stay_shared() {
    let mut axes = matrust::plot::Axes::default();
    let base = Series::new(vec![[0., 1.]], PlotKind::Line);
    let shared = base.points.clone();
    let make = || {
        let mut s = Series::new(Vec::new(), PlotKind::Line);
        s.points = shared.clone();
        s
    };
    axes.add((1..MAX_PLOT_SERIES).map(|_| make()).collect())
        .unwrap();
    axes.legend_state = Some(LegendState {
        identity: matrust::ObjectIdentity::default(),
        members: axes.series.iter().map(|s| s.identity.clone()).collect(),
        auto_update: true,
    });
    axes.add(vec![make()]).unwrap();
    axes.validate().unwrap();
    assert_eq!(axes.legend_members().count(), MAX_PLOT_SERIES);
    assert!(axes.add(vec![base]).is_err());
    assert_eq!(axes.legend_members().count(), MAX_PLOT_SERIES);
    for s in &axes.series {
        assert!((shared).same_storage(&s.points));
    }
}

#[test]
fn subplot_legend_objects_use_advanced_envelope_and_malformed_members_reject() {
    let mut e = Engine::default();
    e.execute("subplot(1,2,1);plot([0 1],[1 2]);legend('left');subplot(1,2,2);plot([0 1],[2 1]);legend('right');").unwrap();
    e.figure.as_mut().unwrap().appearance = None; // Historical native capability.
    {
        let historical = e.figure.as_mut().unwrap();
        historical.axes.palette_cycle = None; // Empty layout axes are not in all_axes_mut().
        for axes in historical.all_axes_mut() {
            axes.palette_cycle = None;
            for series in &mut axes.series {
                series.auto_palette = None;
            }
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("subplots.mfig");
    files::save_figure(&path, e.figure.as_ref().unwrap()).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..8], b"MATRFIGK");
    let decoded = files::load_figure(&path).unwrap();
    for ((p, a), (q, b)) in e
        .figure
        .as_ref()
        .unwrap()
        .all_axes()
        .zip(decoded.all_axes())
    {
        assert_eq!(p, q);
        assert!(a.same_metadata(b));
        assert!(b.legend_state.is_some());
    }
    bytes[..8].copy_from_slice(b"MATRFIGI");
    std::fs::write(&path, bytes).unwrap();
    assert!(files::load_figure(&path).unwrap_err().contains("MFIGK"));
    e.execute("figure(5);plot([0 1],[3 4]);legend('single');")
        .unwrap();
    files::save_figure(&path, e.figure.as_ref().unwrap()).unwrap();
    let original = std::fs::read(&path).unwrap();
    let len = u32::from_le_bytes(original[8..12].try_into().unwrap()) as usize;
    for indices in [
        serde_json::json!([1]),
        serde_json::json!([0, 0]),
        serde_json::json!(vec![0; 65]),
    ] {
        let mut metadata: serde_json::Value =
            serde_json::from_slice(&original[12..12 + len]).unwrap();
        metadata["legend_state"]["members"] = indices;
        let encoded = serde_json::to_vec(&metadata).unwrap();
        let mut corrupt = original[..8].to_vec();
        corrupt.extend_from_slice(&(encoded.len() as u32).to_le_bytes());
        corrupt.extend_from_slice(&encoded);
        corrupt.extend_from_slice(&original[12 + len..]);
        std::fs::write(&path, corrupt).unwrap();
        assert!(
            files::load_figure(&path)
                .unwrap_err()
                .to_ascii_lowercase()
                .contains("legend")
        );
    }
}

#[test]
fn legend_color_names_none_and_findall_handle_arrays() {
    let mut e = Engine::default();
    // Empty findall result is a no-op for set.
    e.execute(
        "f = figure; plot(1:3, 1:3); set(findall(f, 'Type', 'legend'), 'Color', 'w', 'TextColor', [.1 .1 .1]);",
    )
    .unwrap();
    // Multiple legends across subplots styled via findall with color names, RGB, and 'none'.
    e.execute(
        "f = figure; \
         subplot(2,1,1); plot(1:3, 1:3); l1 = legend('a'); \
         subplot(2,1,2); plot(1:3, [3 2 1]); l2 = legend('b'); \
         set(findall(f, 'Type', 'legend'), 'Color', 'w', 'TextColor', [.1 .1 .1], 'EdgeColor', [.65 .65 .65]); \
         c1 = get(l1, 'Color'); tc1 = get(l1, 'TextColor'); ec2 = get(l2, 'EdgeColor');",
    )
    .unwrap();
    assert_eq!(e.variables["c1"].data(), &[1., 1., 1.]);
    assert_eq!(e.variables["tc1"].data(), &[0.1, 0.1, 0.1]);
    assert_eq!(e.variables["ec2"].data(), &[0.65, 0.65, 0.65]);
    // 'none' background color round-trips via get and renders fill="none".
    e.execute("set(l1, 'Color', 'none', 'TextColor', 'r'); cn = get(l1, 'Color'); is_none = double(strcmp(cn, 'none')); tcr = get(l1, 'TextColor');")
        .unwrap();
    assert_eq!(e.variables["is_none"].data(), &[1.]);
    assert_eq!(e.variables["tcr"].data(), &[1., 0., 0.]);
    let svg = e.figure.as_ref().unwrap().svg();
    assert!(
        svg.contains("fill=\"none\""),
        "legend none background in SVG"
    );
    // Error cases stay errors.
    assert!(e.execute("set(l1, 'Color', 'notacolor');").is_err());
    assert!(e.execute("set(l1, 'TextColor', 'none');").is_err());
}

/// Axes property Legend and findobj: a legend is a child of its figure.
#[test]
fn legend_is_found_through_its_axes_and_findobj() {
    let mut e = Engine::default();
    e.execute(
        "f = figure; a = subplot(2,1,1); plot(1:3); b = subplot(2,1,2); plot(3:-1:1); \
         none = double(isempty(b.Legend) && isempty(get(b,'Legend')) && isempty(findobj(f,'Type','legend'))); \
         m = legend(b, 'second'); l = legend(a, 'first'); \
         assert(isequal(a.Legend, l)); assert(isequal(get(b,'Legend'), m)); \
         a.Legend.Location = 'northwest'; place = l.Location; \
         both = numel(findobj(f, 'Type', 'legend')); all = numel(findobj('Type', 'legend')); \
         one = findobj(f, 'Type', 'legend', 'Location', 'northwest'); assert(isequal(one, l)); \
         flat = numel(findobj(f, '-depth', 0, 'Type', 'legend')); \
         near = numel(findobj(f, '-depth', 1, 'Type', 'legend')); \
         below = numel(findobj(a, 'Type', 'legend')); lines = numel(findobj(f, 'Type', 'line')); \
         legend(a, 'off'); gone = double(isempty(a.Legend)); left = numel(findobj(f, 'Type', 'legend'));",
    )
    .unwrap();
    assert_eq!(text(&e, "place"), "northwest");
    for (name, expected) in [
        ("none", 1.),
        ("both", 2.),
        ("all", 2.),
        ("flat", 0.),
        ("near", 2.),
        ("below", 0.),
        ("lines", 2.),
        ("gone", 1.),
        ("left", 1.),
    ] {
        assert_eq!(e.variables[name].data(), &[expected], "{name}");
    }
}

#[test]
fn legend_title_is_live_text_with_dot_syntax_style_and_rendering() {
    let mut e = Engine::default();
    e.execute("plot(1:3); h=legend('entry'); h.Title.String='Mode'; t=get(h,'Title'); set(t,'FontWeight','normal','FontSize',14,'Color',[1 0 0],'Interpreter','none','Visible','on'); label=h.Title.String; kind=t.Type; weight=t.FontWeight; size=t.FontSize; color=t.Color; interp=t.Interpreter; visible=t.Visible; assert(isequal(get(t,'Parent'),h)); assert(size==14); assert(isequal(color,[1 0 0]));").unwrap();
    assert_eq!(text(&e, "label"), "Mode");
    assert_eq!(text(&e, "kind"), "text");
    assert_eq!(text(&e, "weight"), "normal");
    assert_eq!(text(&e, "interp"), "none");
    assert_eq!(text(&e, "visible"), "on");
    let before = e.figure.clone().unwrap();
    let svg = before.svg();
    assert!(svg.contains("Mode") && svg.find("Mode").unwrap() < svg.find("entry").unwrap());
    let heading_end = svg.find("Mode").unwrap();
    let heading_start = svg[..heading_end].rfind("<text").unwrap();
    let heading = &svg[heading_start..heading_end];
    assert!(
        heading.contains("font-size=")
            && heading.contains("font-weight=\"normal\"")
            && heading.contains("fill=\"#ff0000\"")
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legend-title.mfig");
    files::save_figure(&path, &before).unwrap();
    let reopened = files::load_figure(&path).unwrap();
    assert!(
        reopened
            .extras
            .legend_title
            .as_ref()
            .is_some_and(|t| t.string == "Mode" && t.font_size == 14.)
    );
    assert!(reopened.svg().contains("Mode"));
    let error = e.execute("h.Title.FontSize=-1;").unwrap_err();
    assert!(error.contains("FontSize"), "{error}");
    assert!(e.figure.as_ref().unwrap().same_snapshot(&before));
    e.execute("t.Visible='off';").unwrap();
    assert!(!e.figure.as_ref().unwrap().svg().contains("Mode"));
    e.execute("legend off;").unwrap();
    assert!(e.execute("get(t,'String');").is_err());
}
